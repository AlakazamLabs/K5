//! S1: the pane-link claim and secret and the peer check against REAL
//! processes, with the pane hosted by k2-ptyd.
//!
//! The pane is this test binary itself, started by k2-ptyd as the PTY's
//! direct child (`K5_TEST_PANE_ROLE=pane`, running only the
//! `pane_child_process` entry). It talks to the session socket the real
//! cell server serves and writes what each request answered to files the
//! test reads. Checked here:
//!
//! - hello before the daemon has recorded the PTY child: 503 `not_ready`;
//! - the first hello binds; a retried hello with the same secret succeeds;
//! - a child of the pane, holding the pane's secret, is refused (with the
//!   one answer every caller gets before the peer check);
//! - a same-uid sibling (this test process, and a process it starts)
//!   holding the secret is refused;
//! - a second redemption with a different secret fails the session;
//! - the PTY's exit (seen by the daemon's real child-exit observer) voids
//!   the claim and marks the session dead.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else this test builds it
//! (`k2_core::test_env::workspace_bin`); a failed build fails loudly. A
//! temp `HOME` for this process only; never the real `~/.k2`.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::pane::sessions::{self, PaneState, Redeemed, RedeemRefusal};
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::{cell_server, cell_uds, v2_session_map, v2_spawn};
use serde_json::{json, Value};

const ROLE: &str = "K5_TEST_PANE_ROLE";

// ── the child side (runs only under K5_TEST_PANE_ROLE) ─────────────────

fn send(sock: &Path, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> (u16, String) {
    let mut s = UnixStream::connect(sock).expect("connect the session socket");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    s.write_all(head.as_bytes()).expect("write head");
    s.write_all(body).expect("write body");
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    (status, body)
}

fn put(dir: &Path, name: &str, text: &str) {
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, text).expect("write");
    std::fs::rename(&tmp, dir.join(name)).expect("rename");
}

fn wait_file(dir: &Path, name: &str, within: Duration) -> String {
    let t = Instant::now();
    loop {
        if let Ok(s) = std::fs::read_to_string(dir.join(name)) {
            return s;
        }
        assert!(t.elapsed() < within, "{name} never written in {}", dir.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn hello_body(claim: Option<&str>, secret: &str, run: &str) -> Vec<u8> {
    let mut b = json!({"contract_version": 1, "pane_version": "0.0.0-test", "pane_run_id": run, "link_secret": secret});
    if let Some(c) = claim {
        b["claim"] = json!(c);
    }
    b.to_string().into_bytes()
}

fn events_as(sock: &Path, secret: &str, run: &str) -> (u16, String) {
    let body = json!({"pane_run_id": run, "events": [
        {"seq": 1, "at_ms": 1u64, "body": {"kind": "turn_started", "turn_id": "forged"}}
    ]});
    send(sock, "POST", "/pane/events", &[(k5_agent_link::LINK_SECRET_HEADER, secret)], body.to_string().as_bytes())
}

const SECRET: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";
const OTHER_SECRET: &str = "a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5";
const RUN: &str = "run-ptyd-pane";

fn self_exe_args() -> Vec<String> {
    ["pane_child_process", "--exact", "--nocapture", "--test-threads", "1"].iter().map(|s| s.to_string()).collect()
}

/// The entry the pane and its helpers run in their own processes. Run by
/// the test harness with no role (as every test binary entry is), it has
/// nothing to do.
#[test]
fn pane_child_process() {
    let Ok(role) = std::env::var(ROLE) else { return };
    let sock = PathBuf::from(std::env::var("K5_TEST_SOCK").expect("K5_TEST_SOCK"));
    let out = PathBuf::from(std::env::var("K5_TEST_OUT").expect("K5_TEST_OUT"));
    match role.as_str() {
        "pane" => {
            put(&out, "pid", &std::process::id().to_string());
            let claim = std::env::var(k5_agent_link::CLAIM_ENV).expect("the claim in the pane's env");
            // 1. Before the daemon recorded us.
            let (s, b) = send(&sock, "POST", "/pane/hello", &[], &hello_body(Some(&claim), SECRET, RUN));
            put(&out, "hello0", &format!("{s}\n{b}"));
            wait_file(&out, "go", Duration::from_secs(60));
            // 2. The first hello, then a retry with the same secret.
            let (s, b) = send(&sock, "POST", "/pane/hello", &[], &hello_body(Some(&claim), SECRET, RUN));
            put(&out, "hello1", &format!("{s}\n{b}"));
            let (s, b) = send(&sock, "POST", "/pane/hello", &[], &hello_body(Some(&claim), SECRET, RUN));
            put(&out, "hello2", &format!("{s}\n{b}"));
            // 3. Our own child, holding our secret.
            let status = std::process::Command::new(std::env::current_exe().expect("exe"))
                .args(self_exe_args())
                .env(ROLE, "child")
                .env("K5_TEST_NAME", "child")
                .status()
                .expect("start the pane's child");
            put(&out, "child_exit", &status.success().to_string());
            // 4. Our own events, which pass.
            let (s, b) = events_as(&sock, SECRET, RUN);
            put(&out, "own_events", &format!("{s}\n{b}"));
            put(&out, "ready", "1");
            wait_file(&out, "go2", Duration::from_secs(60));
            // 5. The claim again, with another secret.
            let (s, b) = send(&sock, "POST", "/pane/hello", &[], &hello_body(Some(&claim), OTHER_SECRET, RUN));
            put(&out, "hello3", &format!("{s}\n{b}"));
            wait_file(&out, "exit", Duration::from_secs(60));
        }
        "child" => {
            let name = std::env::var("K5_TEST_NAME").expect("K5_TEST_NAME");
            let (s, b) = events_as(&sock, SECRET, RUN);
            put(&out, &name, &format!("{s}\n{b}"));
        }
        other => panic!("unknown role {other}"),
    }
}

// ── the test side ──────────────────────────────────────────────────────

fn status_of(text: &str) -> (u16, Value) {
    let (s, b) = text.split_once('\n').unwrap_or((text, ""));
    (s.parse().unwrap_or_else(|_| panic!("status in {text:?}")), serde_json::from_str(b).unwrap_or(Value::Null))
}

fn row(sid: &str) -> sessions::PaneSession {
    let db = k2_core::db::shared();
    let conn = db.lock();
    sessions::get(&conn, sid).unwrap().expect("row")
}

fn launch() -> k5_agent_link::LaunchSpec {
    serde_json::from_value(json!({
        "harness": "grok", "protocol_argv": ["grok", "agent", "stdio"], "raw_argv": ["grok"],
        "approval_mode": "never", "profile": { "no_response_timeout_secs": 120 }
    }))
    .expect("launch")
}

/// What a `kill(pid, 0)` probe says: alive (`rc == 0`), gone (ESRCH), or
/// it cannot tell (any other refusal, as in a sandbox that will not
/// answer), which is an error, never "gone".
fn probe_verdict(rc: i32, errno: Option<i32>) -> Result<bool, String> {
    if rc == 0 {
        return Ok(true);
    }
    match errno {
        Some(libc::ESRCH) => Ok(false),
        other => Err(format!("the probe was refused (errno {other:?})")),
    }
}

/// Does `pid` live? A probe (`kill(pid, 0)`): only "no such process" is
/// gone. A probe that cannot tell fails the test loudly rather than reading
/// as gone, so the leftover check below can never pass blind. k2-ptyd's
/// pid comes from its own pid file (`ptyd_pid`, its lock), never a process
/// list.
fn alive(pid: i32) -> bool {
    // SAFETY: a probe only, no signal sent.
    let rc = unsafe { libc::kill(pid, 0) };
    let errno = if rc == 0 { None } else { std::io::Error::last_os_error().raw_os_error() };
    probe_verdict(rc, errno).unwrap_or_else(|why| panic!("cannot tell whether pid {pid} lives: {why}"))
}

/// The leftover check's probe bites: this process lives, a reaped child is
/// gone, and a refused probe (EPERM, or no errno at all) is an error, never
/// read as gone. The refusal is fed in, as no process here is sure to be
/// refused on every node.
#[test]
fn the_liveness_probe_never_reads_a_refusal_as_gone() {
    assert!(alive(std::process::id() as i32));
    let (prog, args) = k2_core::test_env::sleep_command(0);
    let mut child = std::process::Command::new(prog).args(args).spawn().expect("a child");
    let pid = child.id() as i32;
    child.wait().expect("reap it");
    assert!(!alive(pid), "a reaped child is gone");
    assert_eq!(probe_verdict(0, None), Ok(true));
    assert_eq!(probe_verdict(-1, Some(libc::ESRCH)), Ok(false));
    assert!(probe_verdict(-1, Some(libc::EPERM)).is_err(), "a refused probe must fail, never read as gone");
    assert!(probe_verdict(-1, None).is_err(), "no errno: cannot tell");
}

/// Stops the k2-ptyd this test started, as its sibling tests do: ask it to
/// shut down and end its sessions. The test asserts it went before anything
/// is killed; the `Drop` (on a failed assertion too) then kills one that
/// didn't, so no `k2-ptyd --launch` outlives the test.
struct StopPtyd {
    stopped: bool,
}

impl StopPtyd {
    /// Ask it to shut down and wait up to 5 s for it to go. Never kills:
    /// its pid (from its own pid file) and whether it is gone.
    fn shut_down(&self) -> Option<(i32, bool)> {
        let ptyd = k2_core::terminal::ptyd::client::global();
        let pid = ptyd.ptyd_pid()?;
        if let Some(owner) = ptyd.current_owner() {
            let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        let t = Instant::now();
        while alive(pid) && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        Some((pid, !alive(pid)))
    }
}

/// Set to `1` by the job script's own check: leave this test's k2-ptyd
/// running, so the script can prove its leftover check finds one.
const LEAVE_PTYD: &str = "K5_TEST_LEAVE_PTYD";

fn leave_ptyd() -> bool {
    std::env::var(LEAVE_PTYD).as_deref() == Ok("1")
}

impl Drop for StopPtyd {
    fn drop(&mut self) {
        if self.stopped || leave_ptyd() {
            return;
        }
        if let Some((pid, false)) = self.shut_down() {
            // SAFETY: the k2-ptyd this test launched, which ignored Shutdown.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_claim_secret_and_peer_check_hold_under_k2_ptyd() {
    // Both before HOME moves: a build here needs cargo's real homes.
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    let home = k2_core::test_env::short_tmp(format!("k5pp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("temp home");
    // Not under the CI runner's systemd unit: see k2-core's ptyd_backend.
    std::env::remove_var("INVOCATION_ID");
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD", "1");
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
    let mut ptyd_guard = StopPtyd { stopped: false };
    // The spawn guard refuses any program outside its shim dirs under a
    // temp HOME. The pane here is this test binary (not a vendor CLI), and
    // the second session runs the system `sleep`: those are the shim dirs.
    let exe_dir = std::env::current_exe().expect("exe").parent().expect("exe dir").to_path_buf();
    std::env::set_var(
        k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV,
        k2_core::test_env::path_list_prepend(&exe_dir, "/bin:/usr/bin"),
    );
    k2_core::test_isolation::assert_isolated_from_prod();
    let _ = k2_core::db::init_for_tests();
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let out = home.join("out");
    std::fs::create_dir_all(&out).unwrap();

    // The session: socket, claim and launch before the pane starts.
    let id = SessionId::new();
    let sid = id.to_string();
    let listener = cell_uds::bind_cell_socket(&id).expect("bind");
    cell_server::serve_cell(id, listener, None);
    let sock = cell_uds::cell_socket_path(&id);
    let claim = sessions::mint_claim(&sid).expect("mint");
    sessions::set_launch_spec(&sid, &launch()).unwrap();

    let mut env = std::collections::HashMap::new();
    env.insert(ROLE.to_owned(), "pane".to_owned());
    env.insert("K5_TEST_SOCK".to_owned(), sock.display().to_string());
    env.insert("K5_TEST_OUT".to_owned(), out.display().to_string());
    env.insert(k5_agent_link::CLAIM_ENV.to_owned(), claim.as_str().to_owned());
    let session = tokio::task::block_in_place(|| {
        DaemonPtySession::spawn(DaemonPtyConfig {
            session_id: id,
            program: Some(std::env::current_exe().expect("exe").display().to_string()),
            args: self_exe_args(),
            cwd: Some(home.clone()),
            env,
            survive: true,
            ..DaemonPtyConfig::default()
        })
    })
    .expect("spawn the pane under k2-ptyd");
    assert_eq!(session.backend_name(), "ptyd", "the pane must be hosted by k2-ptyd");
    v2_session_map::register("tab-pane-ptyd".to_string(), Arc::clone(&session));
    v2_spawn::spawn_child_exit_observer("tab-pane-ptyd".into(), Arc::clone(&session), None, None, None, None, None);
    let pane_pid = session.child_pid().expect("the PTY child's pid");

    let block = |name: &'static str| {
        let out = out.clone();
        tokio::task::block_in_place(move || wait_file(&out, name, Duration::from_secs(60)))
    };

    // The pane is the PTY's direct child: the pid it reports is ptyd's.
    let reported: i32 = block("pid").trim().parse().expect("pid");
    assert_eq!(reported, pane_pid, "the pane is the PTY child itself (no wrapper between)");

    // 1. Hello before the daemon recorded the PTY child: retry.
    let (s, b) = status_of(&block("hello0"));
    assert_eq!((s, b["error_kind"].as_str()), (503, Some("not_ready")), "{b}");
    assert!(row(&sid).claim_live());

    // Record it as the spawn does, then let the pane go on.
    let key = sessions::record_pty_child(&sid, claim.as_str(), pane_pid).expect("record the PTY child");
    assert_eq!(key.pid, pane_pid);
    put(&out, "go", "1");

    // 2. The first hello binds; the retry succeeds.
    let (s, b) = status_of(&block("hello1"));
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["launch"]["harness"], "grok");
    let (s, b) = status_of(&block("hello2"));
    assert_eq!(s, 200, "a retried hello with the same secret: {b}");
    let r = row(&sid);
    assert!(r.secret_bound() && !r.claim_live());
    assert_eq!(r.state, PaneState::Live);

    // 3. The pane's own child, holding the secret, is refused.
    assert_eq!(block("child_exit").trim(), "true");
    let (s, b) = status_of(&block("child"));
    // Refused with the one answer every caller gets before the peer check:
    // "not ready", the same as for no pane session at all.
    assert_eq!((s, b["error_kind"].as_str()), (503, Some("not_ready")), "a child of the pane: {b}");
    // The pane's own events pass.
    let (s, b) = status_of(&block("own_events"));
    assert_eq!(s, 200, "{b}");
    block("ready");

    // 4. Same-uid siblings holding the secret: this process, and one it starts.
    let (s, b) = tokio::task::block_in_place(|| events_as(&sock, SECRET, RUN));
    assert_eq!(s, 503, "this test process: {b}");
    assert!(b.contains("not_ready"), "{b}");
    let st = tokio::task::block_in_place(|| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(self_exe_args())
            .env(ROLE, "child")
            .env("K5_TEST_SOCK", &sock)
            .env("K5_TEST_OUT", &out)
            .env("K5_TEST_NAME", "sibling")
            .status()
            .expect("start a sibling")
    });
    assert!(st.success());
    let (s, b) = status_of(&block("sibling"));
    assert_eq!((s, b["error_kind"].as_str()), (503, Some("not_ready")), "a sibling: {b}");
    assert_eq!(row(&sid).last_event_seq, 1, "only the pane's own event was stored");

    // 5. The claim again with another secret fails the session.
    put(&out, "go2", "1");
    let (s, b) = status_of(&block("hello3"));
    // The session is failed and the pane told it ended (it ends its agent).
    assert_eq!((s, b["error_kind"].as_str()), (403, Some("ended")), "{b}");
    let r = row(&sid);
    assert_eq!((r.state, r.state_reason.as_deref()), (PaneState::Dead, Some("claim_spent")));

    // 6. A second pane session whose PTY exits before hello: the daemon's
    //    child-exit observer voids its claim and marks it dead.
    let id2 = SessionId::new();
    let sid2 = id2.to_string();
    let claim2 = sessions::mint_claim(&sid2).expect("mint 2");
    sessions::set_launch_spec(&sid2, &launch()).unwrap();
    let (prog, args) = k2_core::test_env::sleep_command(3);
    let s2 = tokio::task::block_in_place(|| {
        DaemonPtySession::spawn(DaemonPtyConfig {
            session_id: id2,
            program: Some(prog),
            args,
            cwd: Some(home.clone()),
            survive: true,
            ..DaemonPtyConfig::default()
        })
    })
    .expect("spawn the second session");
    assert_eq!(s2.backend_name(), "ptyd");
    v2_session_map::register("tab-pane-ptyd-2".to_string(), Arc::clone(&s2));
    v2_spawn::spawn_child_exit_observer("tab-pane-ptyd-2".into(), Arc::clone(&s2), None, None, None, None, None);
    sessions::record_pty_child(&sid2, claim2.as_str(), s2.child_pid().expect("pid 2")).expect("record 2");
    let t = Instant::now();
    while row(&sid2).state != PaneState::Dead {
        assert!(t.elapsed() < Duration::from_secs(30), "the PTY exit never reached the pane session");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let r2 = row(&sid2);
    assert_eq!(r2.state_reason.as_deref(), Some("pty_exited"));
    assert!(r2.claim_voided_at.is_some() && !r2.claim_live());
    // The claim is dead, whoever presents it.
    let db = k2_core::db::shared();
    let refused = sessions::redeem(
        &db.lock(),
        &sid2,
        Some(claim2.as_str()),
        SECRET,
        &k5_agent_link::PaneRunId::new("run-late").unwrap(),
        1,
        k2_core::pane::now_ms(),
    )
    .unwrap();
    assert_eq!(refused, Redeemed::Refused(RedeemRefusal::Dead));

    put(&out, "exit", "1");
    drop(v2_session_map::unregister("tab-pane-ptyd"));
    drop(v2_session_map::unregister("tab-pane-ptyd-2"));
    session.kill();
    drop(session);
    drop(s2);

    // No k2-ptyd is left behind (unless the job script asked to check its
    // own leftover check).
    if leave_ptyd() {
        ptyd_guard.stopped = true;
        return;
    }
    // Asserted before anything is killed: a k2-ptyd that ignored Shutdown
    // fails here, and the guard's `Drop` then cleans it up.
    let (ptyd_pid, gone) = tokio::task::block_in_place(|| ptyd_guard.shut_down()).expect("this test ran a k2-ptyd (its pid file)");
    assert!(gone, "k2-ptyd {ptyd_pid} (k2-ptyd --launch) ignored Shutdown and outlived the test");
    ptyd_guard.stopped = true;
    let t = Instant::now();
    while alive(pane_pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "the pane outlived its k2-ptyd");
        std::thread::sleep(Duration::from_millis(20));
    }
}
