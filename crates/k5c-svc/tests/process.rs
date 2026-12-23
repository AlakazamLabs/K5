//! The binary itself, as its own process: the admin commands, a crash in
//! the middle of runs, the kill switch over a restart, and the search for
//! secrets in everything it wrote.
#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use k5c_svc::config::Config;
use k5c_svc::store::Store;
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_k5c-svc");

/// A running service: its output, and its address from its first lines.
struct Proc {
    child: Child,
    log: Arc<Mutex<Vec<u8>>>,
}

impl Proc {
    fn new(config: &Path) -> Proc {
        let mut child = Command::new(BIN).args(["serve", "--config"]).arg(config).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let (mut out, err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (a, b) = (log.clone(), log.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(err).split(b'\n').map_while(Result::ok) {
                let mut l = a.lock().unwrap();
                l.extend_from_slice(&line);
                l.push(b'\n');
            }
        });
        std::thread::spawn(move || {
            let mut v = vec![];
            let _ = out.read_to_end(&mut v);
            b.lock().unwrap().extend(v);
        });
        Proc { child, log }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.log.lock().unwrap()).into_owned()
    }

    fn listening(&self) {
        wait_for("it listens", || self.text().contains("listening on"));
    }

    /// SIGKILL, this child only.
    fn crash(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A setup whose service listens on a port this test knows.
fn fixed(tag: &str, vms: u64) -> (Setup, Client) {
    let s = setup(tag, vms, "");
    // Free a moment ago; nothing else on the box picks it in between.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let text = std::fs::read_to_string(&s.config).unwrap().replace("127.0.0.1:0", &format!("127.0.0.1:{port}"));
    write_0600(&s.config, &text);
    let c = Client { addr: ([127, 0, 0, 1], port).into(), token: String::new() };
    (s, c)
}

fn admin(s: &Setup, words: &[&str]) -> Output {
    Command::new(BIN).args(["admin", "--config"]).arg(&s.config).args(words).output().unwrap()
}

fn ok(s: &Setup, words: &[&str]) -> String {
    let o = admin(s, words);
    assert!(o.status.success(), "{words:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

/// A run whose VM ended early, and whose VM root is slow to stop, is
/// counted up to its VM's end: a restart in between finds it ended early, not
/// past its time limit, and it is free.
#[test]
fn a_restart_while_a_vm_is_being_stopped_counts_the_run_to_its_end() {
    let (s, mut c) = fixed("proc-slowstop", 1);
    ok(&s, &["open"]);
    let acct = ok(&s, &["account", "add", "--issuer", "k5.dev", "--id", "u1"]).trim().to_string();
    c.token = ok(&s, &["token", "mint", "--account", &acct]).trim().to_string();
    let mut p = Proc::new(&s.config);
    p.listening();
    s.root.st().stop_delay = Duration::from_secs(25);
    let r = c.post(&json!({ "argv": ["die"], "size": "s", "timeout_secs": 1 }));
    assert_eq!(r.status, 201, "{r:?}");
    let id = r.json()["id"].as_str().unwrap().to_string();
    // Asked how its VM ended; the stop comes next, and takes its time.
    wait_for("root is asked about its VM", || s.root.st().ops.iter().any(|o| o.starts_with("VmStatus")));
    // Two heartbeats (5 s apart) while the stop goes on, then SIGKILL.
    std::thread::sleep(Duration::from_secs(12));
    assert!(!s.root.st().ops.iter().any(|o| o.starts_with("VmStop")), "the stop is still under way");
    assert_eq!(c.see(&id)["state"], "running", "its end isn't written yet");
    p.crash();
    s.root.st().stop_delay = Duration::ZERO;
    let p = Proc::new(&s.config);
    p.listening();
    let e = c.ended(&id);
    assert_eq!((&e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("failed"), &json!("service_restarted"), &json!(0)), "{e}");
}

#[test]
fn a_crash_ends_open_runs_releases_their_vms_and_closes_the_ledger() {
    let (s, mut c) = fixed("proc-crash", 2);
    ok(&s, &["open"]);
    let acct = ok(&s, &["account", "add", "--issuer", "k5.dev", "--id", "u1"]).trim().to_string();
    c.token = ok(&s, &["token", "mint", "--account", &acct]).trim().to_string();
    let mut p = Proc::new(&s.config);
    p.listening();
    let done = c.run(&["print", "kept\n"]);
    c.ended(&done);
    wait_for("its VM is gone", || s.root.st().vms.is_empty());
    let a = c.run(&["hang"]);
    c.until_state(&a, "running");
    let b = c.run(&["hang"]);
    c.until_state(&b, "running");
    let queued = c.run(&["exit", "0"]);
    let waits = c.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    let with_src = c.post(&json!({ "argv": ["source"], "size": "s", "source": true })).json()["id"].as_str().unwrap().to_string();
    assert_eq!(c.call("PUT", &format!("/v1/runs/{with_src}/source"), b"abc").status, 200);
    assert!(s.dir.join(format!("data/src/{with_src}.tar")).exists(), "queued with its source");
    // Two heartbeats (5 s apart), then SIGKILL.
    std::thread::sleep(Duration::from_secs(11));
    p.crash();
    // Root still holds both VMs, and takes its time to let them go.
    let keys: Vec<String> = {
        let mut st = s.root.st();
        assert_eq!(st.vms.len(), 2);
        st.ops.clear();
        st.vms.values_mut().for_each(|v| v.stopping = 3);
        st.vms.keys().cloned().collect()
    };

    std::fs::write(s.dir.join("data/logs/r_ffffffffffffffff"), b"nobody's").unwrap();
    let p = Proc::new(&s.config);
    p.listening();
    assert!(!s.dir.join("data/logs/r_ffffffffffffffff").exists(), "a log no run has");
    assert_eq!(c.logs(&done)["out"], "kept\n", "an ended run's log stays");
    // No run is open: no source or half upload is kept.
    assert_eq!(std::fs::read_dir(s.dir.join("data/src")).unwrap().count(), 0);
    // It works again at once, but the old VMs keep their room until root let
    // them go.
    let again = c.run(&["exit", "7"]);
    assert_eq!(c.ended(&again)["exit_code"], 7);
    assert_eq!(s.root.st().max_vms, 2);
    for id in [&a, &b, &queued, &waits, &with_src] {
        let e = c.see(id);
        assert_eq!((&e["state"], &e["outcome"], &e["reason"], &e["billed_secs"]), (&json!("ended"), &json!("failed"), &json!("service_restarted"), &json!(0)), "{id}");
    }
    wait_for("root let both go", || s.root.st().vms.is_empty());
    {
        let st = s.root.st();
        for k in &keys {
            assert!(st.ops.contains(&format!("VmStop {k}")) && st.ops.contains(&format!("VmRelease {k}")), "{k}: {:?}", st.ops);
        }
    }
    // The ledger: each running one's start and end, the end at the last
    // heartbeat before the crash.
    let store = Store::open(&s.dir.join("data/k5c.sqlite")).unwrap();
    type Entry = (String, String, i64, Option<i64>, Option<i64>);
    let rows: Vec<Entry> = store.raw(|x| x.prepare("SELECT run_id, kind, at, ran_ms, billed_secs FROM ledger WHERE seq BETWEEN 3 AND 6 ORDER BY run_id, seq")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect()).unwrap();
    assert_eq!(rows.len(), 4, "{rows:?}");
    for pair in rows.chunks(2) {
        let ((_, k1, t0, ..), (_, k2, t1, ran, billed)) = (&pair[0], &pair[1]);
        assert_eq!((k1.as_str(), k2.as_str(), *billed), ("start", "end", Some(0)));
        let ran = ran.unwrap();
        assert!((5_000..=12_000).contains(&ran), "within 10 s of the crash: {ran} ms");
        assert_eq!(t1 - t0, ran / 1000, "closed at the last moment it's known to have run");
    }
}

#[test]
fn the_switch_survives_a_restart_and_a_new_service_is_closed() {
    let (s, mut c) = fixed("proc-switch", 1);
    let acct = ok(&s, &["account", "add", "--issuer", "k5.dev", "--id", "u1"]).trim().to_string();
    c.token = ok(&s, &["token", "mint", "--account", &acct]).trim().to_string();
    let ask = json!({ "argv": ["hang"], "size": "s" });
    let mut p = Proc::new(&s.config);
    p.listening();
    assert_eq!(c.post(&ask).code(), (503, "closed".into()), "never opened");
    assert!(ok(&s, &["open"]).contains("service: open"));
    let id = c.run(&["hang"]);
    c.until_state(&id, "running");
    assert!(ok(&s, &["status"]).contains("runs running: 1"));
    assert!(ok(&s, &["close", "--now"]).contains("every VM stopped"));
    assert_eq!(c.ended(&id)["reason"], "service_closed");
    p.crash();
    let mut p = Proc::new(&s.config);
    p.listening();
    assert_eq!(c.post(&ask).code(), (503, "closed".into()));
    // One service per data dir.
    let second = Command::new(BIN).args(["serve", "--config"]).arg(&s.config).output().unwrap();
    assert_eq!(second.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&second.stderr).contains("another k5c-svc"));
    p.crash();
}

/// The kill switch needs no database. A broken one doesn't keep `close --now`
/// from working; `status` says what it can and fails.
#[test]
fn the_switch_needs_no_database() {
    let s = setup("proc-switch-nodb", 1, "");
    ok(&s, &["open"]);
    let data = s.dir.join("data");
    for f in ["k5c.sqlite-wal", "k5c.sqlite-shm"] {
        let _ = std::fs::remove_file(data.join(f));
    }
    std::fs::write(data.join("k5c.sqlite"), vec![0x55; 4096]).unwrap();
    let o = admin(&s, &["close", "--now"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(std::fs::read(data.join("switch")).unwrap(), b"closed now\n");
    assert!(String::from_utf8_lossy(&o.stdout).contains("every VM stopped"));
    let o = admin(&s, &["status"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("every VM stopped"), "the switch first");
}

#[test]
fn the_admin_commands() {
    let (s, mut c) = fixed("proc-admin", 1);
    let add = ["account", "add", "--issuer", "k5.dev", "--id", "u1"];
    let acct = ok(&s, &add).trim().to_string();
    assert!(acct.starts_with("acct_"));
    assert_eq!(admin(&s, &add).status.code(), Some(1), "once");
    ok(&s, &["open"]);
    let mut p = Proc::new(&s.config);
    p.listening();
    c.token = ok(&s, &["token", "mint", "--account", &acct, "--scopes", "run,read", "--expires-days", "never", "--cap-microusd", "5", "--max-size", "m"]).trim().to_string();
    let me = c.get("/v1/me").json();
    assert_eq!(me["token"], json!({ "id": me["token"]["id"], "scopes": ["run", "read"], "expires_at": null, "max_size": "m", "cap_microusd": 5 }));
    let token_id = me["token"]["id"].as_str().unwrap();
    let list = ok(&s, &["token", "list"]);
    assert!(list.contains(token_id) && !list.contains(c.token.rsplit('_').next().unwrap()), "{list}");
    // Each takes effect at the next request.
    ok(&s, &["account", "hold", &acct]);
    assert_eq!(c.post(&json!({ "argv": ["x"], "size": "s" })).code().1, "account_held");
    assert!(ok(&s, &["account", "list"]).contains("held"));
    ok(&s, &["account", "unhold", &acct]);
    assert!(ok(&s, &["account", "list"]).contains("retention normal"));
    ok(&s, &["account", "set", &acct, "--zero-retention", "on"]);
    assert!(ok(&s, &["account", "list"]).contains("retention zero"));
    ok(&s, &["account", "set", &acct, "--zero-retention", "off"]);
    assert!(ok(&s, &["account", "list"]).contains("retention normal"));
    let id = c.run(&["exit", "0"]);
    c.ended(&id);
    assert!(ok(&s, &["usage"]).contains("runs 1  s 60"));
    ok(&s, &["token", "revoke", token_id]);
    assert_eq!(c.get("/v1/me").status, 401);
    assert!(ok(&s, &["token", "list"]).contains("revoked"));
    for (words, code) in [
        (&["token", "revoke", "nope"][..], 1),
        (&["account", "hold", "nope"], 1),
        (&["account", "set", "nope", "--zero-retention", "on"], 1),
        (&["account", "set", &acct, "--zero-retention", "yes"], 1),
        (&["account", "set", &acct], 2),
        (&["account", "set", &acct, "--held", "on"], 2),
        (&["token", "mint", "--account", "nope"], 1),
        (&["token", "mint", "--account", &acct, "--scopes", "root"], 1),
        (&["token", "mint", "--account", &acct, "--expires-days", "0"], 1),
        (&["token", "mint", "--account", &acct, "--max-size", "xxl"], 1),
        (&["token", "mint", "--account", &acct, "--cap-microusd", "1000000000001"], 1),
        (&["usage", "--month", "x"], 1),
        (&["token", "mint"], 2),
        (&["close", "--later"], 2),
        (&["status", "--now"], 2),
        (&["reboot"], 2),
        (&[], 2),
    ] {
        let o = admin(&s, words);
        assert_eq!((o.status.code(), o.stdout.len()), (Some(code), 0), "{words:?}");
    }
    // Past 32 bits, and each scope once.
    ok(&s, &["token", "mint", "--account", &acct, "--scopes", "read,run,read", "--cap-microusd", "5000000000"]);
    let list = ok(&s, &["token", "list"]);
    assert!(list.contains("scopes read,run  ") && list.contains("cap 5000000000"), "{list}");
    // SIGTERM ends it cleanly.
    Command::new("kill").arg(p.child.id().to_string()).status().unwrap();
    assert_eq!(p.child.wait().unwrap().code(), Some(0));
    // Unsafe settings never start.
    let text = std::fs::read_to_string(&s.config).unwrap();
    write_0600(&s.config, &text.replace("127.0.0.1", "0.0.0.0"));
    assert!(String::from_utf8_lossy(&admin(&s, &["status"]).stderr).contains("loopback"));
    write_0600(&s.config, &text);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(s.dir.join("grant.pem"), std::fs::Permissions::from_mode(0o640)).unwrap();
    let o = Command::new(BIN).args(["serve", "--config"]).arg(&s.config).output().unwrap();
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("600"));
}

/// A request refused for its account's rate is logged with its token's id.
#[test]
fn a_refusal_for_the_rate_names_its_token_in_the_log() {
    let (s, mut c) = fixed("proc-rate", 1);
    let text = std::fs::read_to_string(&s.config).unwrap().replace("requests_per_min = 100000\n", "requests_per_min = 1\n");
    write_0600(&s.config, &text);
    let acct = ok(&s, &["account", "add", "--issuer", "k5.dev", "--id", "u1"]).trim().to_string();
    c.token = ok(&s, &["token", "mint", "--account", &acct]).trim().to_string();
    let id = c.token.split('_').nth(1).unwrap().to_string();
    let p = Proc::new(&s.config);
    p.listening();
    // Three, in case a minute turns in between.
    assert!((0..3).any(|_| c.get("/v1/me").status == 429));
    wait_for("its log line", || p.text().contains(&format!("me 429 token {id} ")));
}

#[test]
fn it_listens_on_a_unix_socket() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let s = setup("proc-unix", 1, "");
    let sock = s.root.sock.with_extension("svc");
    let text = std::fs::read_to_string(&s.config).unwrap().replace("127.0.0.1:0", &format!("unix:{}", sock.display()));
    write_0600(&s.config, &text);
    let mut p = Proc::new(&s.config);
    p.listening();
    assert_eq!(std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777, 0o660);
    let mut c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    c.write_all(b"GET /v1/me HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n").unwrap();
    let mut raw = vec![];
    c.read_to_end(&mut raw).unwrap();
    assert_eq!(split(&raw).unwrap().code(), (401, "token_bad".into()));
    Command::new("kill").arg(p.child.id().to_string()).status().unwrap();
    assert_eq!(p.child.wait().unwrap().code(), Some(0));
    assert!(!sock.exists(), "its socket goes with it");
}

/// Every byte the service wrote, anywhere, against every secret it had.
#[test]
fn no_secret_is_ever_written_down() {
    let (s, mut c) = fixed("proc-secrets", 2);
    ok(&s, &["open"]);
    let acct = ok(&s, &["account", "add", "--issuer", "k5.dev", "--id", "u1"]).trim().to_string();
    c.token = ok(&s, &["token", "mint", "--account", &acct]).trim().to_string();
    let mut p = Proc::new(&s.config);
    p.listening();
    let env_secret = "hunter2-env-value-5f1c";
    let source_secret = "source-bytes-77aa";
    let mut said: Vec<u8> = vec![];
    let mut keep = |r: Resp| {
        said.extend_from_slice(r.head.as_bytes());
        said.extend_from_slice(&r.body);
        r
    };
    let env = json!({ "API_KEY": env_secret });
    let id = keep(c.post(&json!({ "argv": ["env", "API_KEY"], "size": "s", "env": env, "source": true }))).json()["id"].as_str().unwrap().to_string();
    keep(c.call("PUT", &format!("/v1/runs/{id}/source"), source_secret.as_bytes()));
    c.ended(&id);
    assert_eq!(c.logs(&id)["out"], format!("{} bytes", env_secret.len()), "the guest got it");
    keep(c.get(&format!("/v1/runs/{id}/logs?follow=1")));
    // Refusals and failures, each with the secret in reach.
    for bad in [json!({ "argv": ["x"], "env": { "A": [env_secret] } }), json!({ "argv": ["x"], "env": env_secret }), json!({ "argv": ["x"], "env": { env_secret: "=" }, "cwd": "/" }), json!({ "argv": ["x"], "env": { "A": format!("{env_secret}\u{0}") } })] {
        assert_eq!(keep(c.post(&bad)).status, 400);
    }
    s.root.st().refuse = Some("grant_bad_signature");
    let failed = c.post(&json!({ "argv": ["x"], "size": "s", "env": env })).json()["id"].as_str().unwrap().to_string();
    c.ended(&failed);
    keep(c.get("/v1/runs"));
    let wrong = format!("{}zz", &c.token[..c.token.len() - 2]);
    keep(Client { token: wrong, ..c.clone() }.get("/v1/me"));
    keep(c.get(&format!("/v1/me?token={}", c.token)));
    // One left running when it crashes.
    s.root.st().refuse = None;
    let open = c.post(&json!({ "argv": ["hang"], "size": "s", "env": env })).json()["id"].as_str().unwrap().to_string();
    c.until_state(&open, "running");
    p.crash();

    let mut files = vec![];
    let mut dirs = vec![s.dir.join("data")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap().map(Result::unwrap) {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else {
                files.push((e.path().display().to_string(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    assert!(files.iter().any(|(n, _)| n.ends_with("k5c.sqlite-wal")), "everything is here: {:?}", files.iter().map(|f| &f.0).collect::<Vec<_>>());
    // The VM had the source: it went then.
    assert!(!files.iter().any(|(n, _)| n.ends_with(".tar")), "a source outlived its send");
    files.push(("its output".into(), p.log.lock().unwrap().clone()));
    files.push(("its answers".into(), said));
    let pem_line = s.key_pem.lines().nth(1).unwrap().to_string();
    let der = k2_node_proto::crypto::pem_decode("PRIVATE KEY", &s.key_pem).unwrap();
    let token_secret = c.token.rsplit('_').next().unwrap().to_string();
    let secrets: Vec<(&str, Vec<u8>)> = vec![
        ("the token's secret", token_secret.into_bytes()),
        ("the pepper", s.pepper.clone().into_bytes()),
        ("the grant key's PEM", pem_line.into_bytes()),
        ("the grant key", der[36..68].to_vec()),
        ("the env value", env_secret.into()),
    ];
    for (name, bytes) in &files {
        for (what, secret) in &secrets {
            assert!(!bytes.windows(secret.len()).any(|w| w == &secret[..]), "{what} is in {name}");
        }
        assert!(!bytes.windows(source_secret.len()).any(|w| w == source_secret.as_bytes()), "source bytes in {name}");
    }
    // The search finds what is there: the run's output in its log.
    let out = format!("{} bytes", env_secret.len());
    assert!(files.iter().any(|(n, b)| n.contains("/logs/") && b.windows(out.len()).any(|w| w == out.as_bytes())));
    let cfg = Config::load(&s.config).unwrap();
    assert_eq!(cfg.pepper().ok().map(|_| ()), Some(()));
}
