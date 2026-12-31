//! A published `--cmd` service that asks the daemon for its database's
//! address at its start (`GET /cli/db/dsn` on loopback, owner token) gets
//! the whole one, password included, when it asks for the
//! workspace it was published from. Another workspace's, a test database's
//! and the migrator's it gets as everyone does; a process outside the
//! publish layer, the owner's terminal and an agent's passport get none at
//! all. Linux: that is where a call is traced to its service.
//!
//! The daemon is the test harness's, the service a real child of the
//! publish layer. Without Postgres the service compares what it got with
//! the password K2 keeps. With REALPG_SERVICE_DSN=1 and a server's binaries
//! (`REALPG_BIN`) it also logs in with it, on a throwaway server this test
//! makes (run it on 16 and on 17):
//!
//! `REALPG_SERVICE_DSN=1 REALPG_BIN=… cargo test -p k2-daemon --test it_apps real_pg_a_service_logs_in -- --ignored --nocapture`
//!
//! Each test runs itself in a child process, so everything the daemon logged
//! is at hand: the password is never in it.

use crate::support::app_fixture;

use app_fixture::*;
use k2_daemon::sql::{cluster, ops, secrets::FileSecretStore, sysops::SystemOps};
use serde_json::{json, Value};

const PG_PORT: u16 = 5475;
const CHILD: &str = "SERVICE_DSN_CHILD";

/// The service: asks for its address before anything else, as a BFF reading
/// `~/.k2/daemon.token` does, then serves. `/first` is that first answer,
/// with the pid of the process that asked;
/// `/ask?<query>` asks again with `<query>`, `/as?<token>` with another
/// credential, `/call?<a request as JSON>` sends any other, `/of?<workspace>` asks for another workspace, `/proxied` and
/// `/cookie` with a proxy's header and with the token in a cookie. Every answer says whether it logged in, when there is a
/// `psql` to try with.
const BFF: &str = r#"import http.server, json, os, subprocess, urllib.error, urllib.parse, urllib.request
D = os.path.dirname(os.path.abspath(__file__))
CFG = json.load(open(os.path.join(D, "cfg.json")))
def call(method, path, body=None, headers=None, plain=True):
    url = "http://127.0.0.1:%s%s" % (CFG["daemon"], path)
    if plain:
        url += "%stoken=%s" % ("&" if "?" in path else "?", CFG["owner"])
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method, headers=dict({"Content-Type": "application/json"}, **(headers or {})))
    try:
        r = urllib.request.urlopen(req)
        return {"status": r.status, "body": json.loads(r.read())}
    except urllib.error.HTTPError as e:
        return {"status": e.code, "body": json.loads(e.read())}
def ask(query="", token=None, headers=None, project=None, plain=True):
    token = token or CFG["owner"]
    url = "http://127.0.0.1:%s/cli/db/dsn?project=%s" % (CFG["daemon"], project or CFG["project"])
    if plain:
        url += "&token=" + token
    if query:
        url += "&" + query
    req = urllib.request.Request(url, headers=headers or {})
    try:
        r = urllib.request.urlopen(req)
        out = {"status": r.status, "body": json.loads(r.read())}
    except urllib.error.HTTPError as e:
        out = {"status": e.code, "body": json.loads(e.read())}
    if CFG["psql"] and "dsn" in out["body"]:
        env = {"PATH": os.environ.get("PATH", ""), "LD_LIBRARY_PATH": CFG["lib"], "PSQLRC": "/dev/null"}
        p = subprocess.run([CFG["psql"], "-X", "-w", "-tA", out["body"]["dsn"], "-c", "select current_user"], env=env, capture_output=True, text=True)
        out["login"] = p.stdout.strip() if p.returncode == 0 else "failed: " + p.stderr.strip()
    return out
FIRST = ask()
FIRST["pid"] = os.getpid()
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        path, _, q = self.path.partition("?")
        if path == "/first": out = FIRST
        elif path == "/ask": out = ask(q)
        elif path == "/header": out = ask(headers={"Authorization": "Bearer " + CFG["owner"]}, plain=False)
        elif path == "/proxied": out = ask(q, headers={"X-Forwarded-For": "127.0.0.1"})
        elif path == "/cookie": out = ask(q, headers={"Cookie": "k2_session=" + CFG["owner"]}, plain=False)
        elif path == "/of": out = ask(project=q)
        elif path == "/call": out = call(**json.loads(urllib.parse.unquote(q)))
        elif path == "/as": out = ask(token=q)
        else: out = {}
        body = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
http.server.HTTPServer(("127.0.0.1", int(CFG["port"])), H).serve_forever()
"#;

/// Runs the test named `name` again in a child and checks what it said; the
/// child leaves the password in the file it is told, for that check alone.
fn in_a_child(name: &str, ignored: bool) {
    let dir = std::env::temp_dir().join(format!("k2-svcdsn-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let kept = dir.join("password");
    let this = format!("{}::{name}", module_path!().split_once("::").expect("a module of this binary").1);
    let mut cmd = std::process::Command::new(std::env::current_exe().expect("test exe"));
    cmd.args(["--exact", &this, "--nocapture", "--test-threads=1"]);
    if ignored {
        cmd.arg("--ignored");
    }
    let out = cmd.env(CHILD, &kept).output().expect("run the child");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    println!("{said}");
    assert!(out.status.success(), "the child failed: see above");
    assert!(said.contains("1 passed"), "the child ran its one test");
    let pw = std::fs::read_to_string(&kept).expect("the child kept the password");
    assert!(pw.len() >= 16, "a real password");
    assert!(said.contains("[apps] owner token used by published service"), "the daemon's own log is in what the child said");
    assert!(!said.contains(&pw), "the password is in the daemon's log");
    let _ = std::fs::remove_dir_all(dir);
}

async fn service_says(port: u16, path: &str) -> Value {
    let p = path.to_string();
    let (_, body) = tokio::task::spawn_blocking(move || http_get(port, &p)).await.unwrap().unwrap_or_else(|| panic!("the service answers {path}"));
    serde_json::from_str(&body).expect("JSON from the service")
}

/// The same question from a process in a session of its own, outside the
/// publish layer.
async fn stranger_asks(daemon: u16, project: &str) -> Value {
    let url = format!("http://127.0.0.1:{daemon}/cli/db/dsn?project={project}&token={}", enc(OWNER));
    let out = tokio::task::spawn_blocking(move || {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new(k2_core::test_env::PYTHON);
        c.args(["-c", "import sys,urllib.request; print(urllib.request.urlopen(sys.argv[1]).read().decode())", &url]);
        // SAFETY: setsid only, between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        c.output().expect("python3")
    })
    .await
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("JSON")
}

/// The harness's daemon with a database for workspace `dsnws` on it.
struct Rig {
    env: Env,
    d: k2_daemon::test_harness::TestDaemon,
    ws: Ws,
    /// Its name, and its address with the password.
    db: String,
    whole: String,
    password: String,
}

async fn rig(pg: &'static dyn SystemOps, pg_port: u16, major: u32) -> Rig {
    require_python3();
    let env = setup(&[("K2_PUBLISH_PROBE_MS", "15000")]);
    let d = k2_daemon::test_harness::start(OWNER).await;
    k2_daemon::vault::boot(&k2_core::paths::k2_home());
    let ws = seed_ws(&env, "dsnws");
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute(
            "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', ?1, 'localhost', 1)",
            [major as i64],
        )
        .unwrap();
        let mut c = cluster::Cluster::layout(major, pg_port, "created");
        c.role = "k2".into();
        c.state = "online".into();
        cluster::record_in(&conn, &c, true).unwrap();
    }
    // The route's own first answer installs the SQL host the create needs.
    let r = get(d.port, "/cli/db/list", OWNER, &format!("project={}", ws.id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let pid = ws.id.clone();
    let made = tokio::task::spawn_blocking(move || ops::create_database(pg, &FileSecretStore::default(), &pid, 1, None, None))
        .await
        .unwrap()
        .expect("create the database");
    let whole = made["dsn"].as_str().expect("K2's own answer has the address").to_string();
    let db = made["name"].as_str().unwrap().to_string();
    let password = whole.split_once("://").and_then(|(_, r)| r.split_once('@')).and_then(|(c, _)| c.split_once(':')).expect("user:password").1.to_string();
    std::fs::write(std::env::var_os(CHILD).expect("in the child"), &password).unwrap();
    Rig { env, d, ws, db, whole, password }
}

/// Service `name`'s own folder and settings in `of`, listening on `port`.
fn folder(daemon: u16, of: &Ws, name: &str, port: u16, psql: &str) -> std::path::PathBuf {
    let dir = of.path.join("bff").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bff.py"), BFF).unwrap();
    let cfg = json!({ "owner": OWNER, "daemon": daemon, "project": of.id, "port": port, "psql": psql, "lib": std::env::var("LD_LIBRARY_PATH").unwrap_or_default() });
    std::fs::write(dir.join("cfg.json"), cfg.to_string()).unwrap();
    dir
}

fn command() -> String {
    let python = String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v python3"]).output().unwrap().stdout).unwrap();
    format!("exec {} bff.py", python.trim())
}

/// The pid K5 records for service `name` of `of`.
fn live_pid(of: &Ws, name: &str) -> Option<i64> {
    let h = k2_core::db::shared();
    let conn = h.lock();
    k2_core::published_services::get_by_project_name(&conn, &of.id, name).ok().flatten().and_then(|r| r.pid)
}

async fn publish(daemon: u16, name: &str, of: &Ws, port: u16, psql: &str) {
    let dir = folder(daemon, of, name, port, psql);
    let r = post(daemon, "/cli/publish/run", OWNER, json!({"name": name, "project": of.id, "cmd": command(), "cwd": dir, "port": port, "noTunnel": true})).await;
    assert_eq!(r.status, 200, "publish run {name}");
}

/// Any request, sent by the service itself.
async fn service_calls(port: u16, method: &str, path: &str, body: Option<Value>) -> Value {
    service_says(port, &format!("/call?{}", enc(&json!({ "method": method, "path": path, "body": body }).to_string()))).await
}

/// [`service_calls`] with these `headers`, and the owner token in the query
/// only when `plain`.
async fn service_calls_with(port: u16, method: &str, path: &str, body: Value, headers: Value, plain: bool) -> Value {
    let call = json!({ "method": method, "path": path, "body": body, "headers": headers, "plain": plain });
    service_says(port, &format!("/call?{}", enc(&call.to_string()))).await
}

async fn scenario(pg: &'static dyn SystemOps, pg_port: u16, major: u32, psql: &str) {
    let Rig { env, d, ws, db, whole, password } = rig(pg, pg_port, major).await;
    let user = format!("{db}_agent");
    // Another workspace with no database of its own: the first one's is
    // shared with it. And a third, with nothing.
    let guest = seed_ws(&env, "guestws");
    let third = seed_ws(&env, "thirdws");
    let (of, with) = (db.clone(), guest.id.clone());
    tokio::task::spawn_blocking(move || ops::grant_access(pg, &FileSecretStore::default(), None, &of, &with, "read", false, &[]))
        .await
        .unwrap()
        .expect("share the database");

    let port = k2_core::test_env::loopback_test_port();
    // The answers below hold addresses: say which check failed, never the value.
    publish(d.port, "dsnbff", &ws, port, psql).await;
    let got_it = |v: &Value, what: &str| {
        assert_eq!(v["status"], 200, "{what}: status");
        assert_eq!(v["body"]["dsnHasPassword"], true, "{what}: the whole address");
        assert!(v["body"]["dsn"] == whole.as_str(), "{what}: the address K2 keeps");
        assert!(v["body"].get("dsnHint").is_none(), "{what}: no hint");
        if !psql.is_empty() {
            assert_eq!(v["login"], user.as_str(), "{what}: logged in");
        }
    };
    let hidden = |v: &Value, what: &str| {
        assert_eq!(v["dsnHasPassword"], false, "{what}");
        assert!(!v.to_string().contains(&password), "{what}: no password anywhere");
        assert!(v["dsnHint"].as_str().is_some_and(|h| h.contains("--reveal")), "{what}: and how to get it");
    };

    // The service: at its start, again later, and with the token in a header.
    got_it(&service_says(port, "/first").await, "at its start");
    got_it(&service_says(port, "/ask").await, "again");
    got_it(&service_says(port, "/header").await, "with the token in a header");
    got_it(&service_says(port, "/ask?reveal=1").await, "with reveal, as anyone");
    // What the request says itself stands.
    hidden(&service_says(port, "/ask?reveal=0").await["body"], "reveal=0 on purpose");
    // Its own agent's passport is an agent's, from inside the service too.
    let agent = passport(&ws);
    hidden(&service_says(port, &format!("/as?{}", enc(&agent))).await["body"], "a passport from inside the service");
    // A call relayed for someone else.
    hidden(&service_says(port, "/proxied").await["body"], "with a proxy's header");
    // A token in a browser's cookie is none.
    let nothing = |v: &Value, what: &str| {
        assert!([401, 403].contains(&v["status"].as_i64().unwrap_or(0)), "{what}: status {}", v["status"]);
        assert!(v["body"].get("dsn").is_none() && !v.to_string().contains(&password), "{what}: no address");
    };
    nothing(&service_says(port, "/cookie").await, "with the token in a cookie");
    // Another workspace's: as everyone gets it.
    let v = service_says(port, &format!("/of?{}", guest.id)).await;
    assert_eq!((&v["status"], &v["body"]["dsnHasPassword"]), (&json!(200), &json!(false)), "another workspace's address");
    assert_eq!(service_says(port, &format!("/of?{}", third.id)).await["status"], 404, "a workspace with no database");
    // The migrator's and the test database's answers are everyone's.
    for q in ["test=1", "test=1&actor=migrator", "actor=migrator"] {
        let theirs = get(d.port, "/cli/db/dsn", OWNER, &format!("project={}&{q}", ws.id)).await;
        let v = service_says(port, &format!("/ask?{q}")).await;
        assert!(v["status"] == theirs.status && v["body"] == theirs.json(), "{q}: the same answer as the owner's terminal");
    }

    // A database shared with the service's workspace: its own login on it.
    let gport = k2_core::test_env::loopback_test_port();
    publish(d.port, "guestbff", &guest, gport, psql).await;
    let v = service_says(gport, "/first").await;
    assert_eq!(v["body"]["dsnHasPassword"], true, "a shared database: the whole address");
    let login = ops::default_agent_role(&guest.id);
    assert!(v["body"]["dsn"].as_str().is_some_and(|d| d.starts_with(&format!("postgres://{login}:")) && !d.contains(&password)), "with its own login");
    if !psql.is_empty() {
        assert_eq!(v["login"], login.as_str(), "a shared database: logged in");
    }

    // The third workspace's own database, made as the rig made the first:
    // a create on this box's cluster needs the root helper, which the rig
    // has none of.
    let tid = third.id.clone();
    tokio::task::spawn_blocking(move || ops::create_database(pg, &FileSecretStore::default(), &tid, 1, None, None))
        .await
        .unwrap()
        .expect("the third workspace's database");

    // The create says the database there is, with its address: the same rule.
    let created = |v: &Value| (v["status"].clone(), v["body"]["existing"].clone(), v["body"]["dsnHasPassword"].clone(), v["body"]["dsn"] == whole.as_str());
    let v = service_calls(port, "POST", "/cli/db/create", Some(json!({"project": ws.id}))).await;
    assert_eq!(created(&v), (json!(200), json!(true), json!(true), true), "its own create");
    // The answer everyone gets: no password in the address it has.
    let bare = |status: &Value, v: &Value, what: &str| {
        assert_eq!(status, &json!(200), "{what}: status");
        assert_eq!(v["dsnHasPassword"], false, "{what}");
        let dsn = v["dsn"].as_str().unwrap_or_else(|| panic!("{what}: an address"));
        assert!(dsn.split_once("://").and_then(|(_, r)| r.rsplit_once('@')).is_some_and(|(c, _)| !c.contains(':')), "{what}: no password in the address");
        assert!(!v.to_string().contains(&password), "{what}: no password anywhere");
    };
    // What a create's body says is never the daemon's word.
    for (what, body) in [
        ("another workspace's", json!({"project": third.id})),
        ("another workspace's, reveal true", json!({"project": third.id, "reveal": true})),
        ("reveal false on purpose", json!({"project": ws.id, "reveal": false})),
        ("its own, reveal true", json!({"project": ws.id, "reveal": true})),
    ] {
        let v = service_calls(port, "POST", "/cli/db/create", Some(body)).await;
        bare(&v["status"], &v["body"], what);
    }
    for body in [json!({"project": ws.id}), json!({"project": ws.id, "reveal": true})] {
        let v = service_calls_with(port, "POST", "/cli/db/create", body.clone(), json!({"X-Forwarded-For": "127.0.0.1"}), true).await;
        bare(&v["status"], &v["body"], &format!("with a proxy's header: {body}"));
        let v = service_calls_with(port, "POST", "/cli/db/create", body.clone(), json!({"Cookie": format!("k2_session={OWNER}")}), false).await;
        assert!(v["body"]["dsnHasPassword"] != true && !v.to_string().contains(&password), "with the token in a cookie: {body}: {}", v["status"]);
        let r = post(d.port, "/cli/db/create", OWNER, body.clone()).await;
        bare(&json!(r.status), &r.json(), &format!("the owner's terminal: {body}"));
    }
    let plain = post(d.port, "/cli/db/create", &agent, json!({"project": ws.id})).await;
    let said = post(d.port, "/cli/db/create", &agent, json!({"project": ws.id, "reveal": true})).await;
    assert_eq!(said.status, plain.status, "an agent's passport: reveal changes nothing");
    for r in [&plain, &said] {
        assert!(r.json()["dsnHasPassword"] != true && !r.body.contains(&password), "an agent's passport: no password ({})", r.status);
    }

    // Everyone else, while the services run.
    let q = format!("project={}", ws.id);
    hidden(&get(d.port, "/cli/db/dsn", &agent, &q).await.json(), "an agent's passport");
    hidden(&get(d.port, "/cli/db/dsn", OWNER, &q).await.json(), "the owner's terminal");
    hidden(&stranger_asks(d.port, &ws.id).await, "a process outside the publish layer");

    // Clean mode refuses the owner token, however it comes.
    let r = post(d.port, "/cli/app/clean-mode", OWNER, json!({"app": "dsnbff", "on": true, "restart": true})).await;
    assert_eq!(r.status, 200, "clean mode on");
    for path in ["/first", "/ask", "/ask?reveal=1", "/header", "/proxied", "/proxied?reveal=1"] {
        let v = service_says(port, path).await;
        assert_eq!((&v["status"], &v["body"]["error"]["code"]), (&json!(403), &json!("owner_token_from_app")), "{path}");
    }
    for path in ["/cookie", "/cookie?reveal=1"] {
        nothing(&service_says(port, path).await, path);
    }
    for (name, of) in [("dsnbff", &ws), ("guestbff", &guest)] {
        assert_eq!(post(d.port, "/cli/publish/rm", OWNER, json!({"name": name, "project": of.id})).await.status, 200, "rm {name}");
    }

    // A service from before this daemon's start: its process runs since
    // then, the row says its pid and when it was started. The daemon takes
    // it up again, and it is known; after the computer's next start it
    // starts anew and gets its address. One whose start time no longer
    // matches (a clock set since) is taken up by its port. A row whose pid
    // is now another process, begun at another time and listening nowhere,
    // starts anew, and that process is left alone.
    let from_before = |name: &'static str, started: i64| {
        let port = k2_core::test_env::loopback_test_port();
        let (dir, cmd) = (folder(d.port, &ws, name, port, psql), command());
        let child = {
            use std::os::unix::process::CommandExt;
            use std::process::Stdio;
            let mut c = std::process::Command::new("sh");
            c.args(["-c", &cmd]).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            // SAFETY: setsid only, between fork and exec.
            unsafe {
                c.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
            KillOnDrop(c.spawn().expect("the service from before"))
        };
        let h = k2_core::db::shared();
        let conn = h.lock();
        k2_core::published_services::insert(&conn, &ws.id, name, &cmd, &dir.to_string_lossy(), port, "local", "running", "cmd", "").unwrap();
        k2_core::published_services::set_runtime(&conn, &ws.id, name, Some(i64::from(child.0.id())), None, Some(k2_core::deploy::now() + started)).unwrap();
        (child, port)
    };
    let (mut before, oport) = from_before("oldbff", 0);
    let (stepped, tport) = from_before("steppedbff", -3600);
    let sport = k2_core::test_env::loopback_test_port();
    let mut stranger = {
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("sleep");
        c.arg("300").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // SAFETY: setsid only, between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        KillOnDrop(c.spawn().expect("another process"))
    };
    {
        let (dir, cmd) = (folder(d.port, &ws, "strangebff", sport, psql), command());
        let h = k2_core::db::shared();
        let conn = h.lock();
        k2_core::published_services::insert(&conn, &ws.id, "strangebff", &cmd, &dir.to_string_lossy(), sport, "local", "running", "cmd", "").unwrap();
        k2_core::published_services::set_runtime(&conn, &ws.id, "strangebff", Some(i64::from(stranger.0.id())), None, Some(k2_core::deploy::now() - 3600)).unwrap();
    }
    for (what, port) in [("the service from before", oport), ("the one with a clock set since", tport)] {
        wait_until(what, 20, || http_get(port, "/").is_some()).await;
    }
    hidden(&service_says(oport, "/ask").await["body"], "not taken up yet: no service of ours");
    tokio::task::spawn_blocking(k2_daemon::publish_runtime::boot_desired_running).await.unwrap();
    got_it(&service_says(oport, "/ask").await, "taken up again by the daemon's start");
    got_it(&service_says(tport, "/ask").await, "a clock set since: taken up by its port");
    wait_until("the one whose pid is another process started anew", 20, || http_get(sport, "/").is_some()).await;
    got_it(&service_says(sport, "/first").await, "started anew");
    assert!(stranger.0.try_wait().expect("the other process").is_none(), "the other process is left alone");
    drop(stranger);
    for name in ["strangebff", "steppedbff"] {
        assert_eq!(post(d.port, "/cli/publish/rm", OWNER, json!({"name": name, "project": ws.id})).await.status, 200, "rm {name}");
    }
    drop(stepped);
    before.0.kill().expect("the computer goes down");
    before.0.wait().unwrap();
    wait_until("its port is free", 20, || http_get(oport, "/").is_none()).await;
    // Just spawned, a process can be missing from /proc for a few ms: its
    // start time reads only on the third try here, and the service is
    // still known as itself when it first asks.
    k2_core::after_spawn::miss_next_for_tests(2);
    tokio::task::spawn_blocking(k2_daemon::publish_runtime::boot_desired_running).await.unwrap();
    wait_until("it started anew", 20, || http_get(oport, "/").is_some()).await;
    let first = service_says(oport, "/first").await;
    let started = live_pid(&ws, "oldbff");
    println!("at its next real start: /first answered by pid {}, the started service is pid {started:?}", first["pid"]);
    got_it(&first, "at its next real start");
    let _ = post(d.port, "/cli/publish/rm", OWNER, json!({"name": "oldbff", "project": ws.id})).await;
}

/// A process the test started itself: killed and reaped however the test
/// ends, so nothing it started holds the test's output open.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Is a field of an answer what it was?
type Is = fn(&Value) -> bool;

/// What services written for older versions read in these answers. They run
/// for months and ask again only at their next start, so a field that goes
/// or changes breaks them then. Change a line here only with a way for the
/// services that are out there.
async fn older_services_read(pg: &'static dyn SystemOps) {
    let Rig { env: _env, d, ws, whole, .. } = rig(pg, 5432, 16).await;
    let port = k2_core::test_env::loopback_test_port();
    publish(d.port, "older", &ws, port, "").await;
    // The workspace's pinned chat, which its Thread hangs on.
    let chat = uuid::Uuid::new_v4().to_string();
    k2_core::db::schema::WorkspaceSession::upsert(&k2_core::db::shared().lock(), &format!("ws-{chat}"), &ws.id, None, Some(&chat), "claude", "system", "running").expect("a pinned chat");
    let ok = |v: &Value, route: &str, fields: &[(&str, Is)]| {
        assert_eq!(v["status"], 200, "{route}: {}", v["body"]["error"]);
        for (field, is) in fields {
            assert!(v["body"].pointer(field).is_some_and(is), "{route}: {field}");
        }
    };
    let (text, int, yes, list): (Is, Is, Is, Is) =
        (|v| v.as_str().is_some_and(|s| !s.is_empty()), Value::is_i64, |v| v == true, Value::is_array);

    let v = service_calls(port, "GET", &format!("/cli/db/dsn?project={}", ws.id), None).await;
    ok(&v, "GET /cli/db/dsn", &[("/ok", yes), ("/name", text), ("/dsn", text), ("/existing", yes)]);
    assert!(v["body"]["dsn"] == whole.as_str(), "GET /cli/db/dsn: the whole address");
    let v = service_calls(port, "POST", "/cli/db/create", Some(json!({"project": ws.id}))).await;
    ok(&v, "POST /cli/db/create", &[("/ok", yes), ("/name", text), ("/dsn", text), ("/existing", yes)]);
    assert!(v["body"]["dsn"] == whole.as_str(), "POST /cli/db/create: the whole address");

    let v = service_calls(port, "POST", "/cli/thread/post", Some(json!({"addr": ws.handle, "text": "from the service"}))).await;
    ok(&v, "POST /cli/thread/post", &[("/ok", yes), ("/id", text), ("/seq", int)]);
    let v = service_calls(port, "GET", &format!("/cli/thread?addr={}", ws.handle), None).await;
    ok(&v, "GET /cli/thread", &[("/ok", yes), ("/collection", text), ("/items", list), ("/items/0/id", text), ("/items/0/seq", int)]);

    let v = service_calls(port, "POST", "/cli/skin/users", Some(json!({"username": "visitor"}))).await;
    ok(&v, "POST /cli/skin/users", &[("/id", text), ("/username", text), ("/createdAt", int), ("/defaultRooms", list)]);
    let v = service_calls(port, "POST", "/cli/skin/users/rooms", Some(json!({"username": "visitor", "rooms": [ws.handle]}))).await;
    ok(&v, "POST /cli/skin/users/rooms", &[("/id", text), ("/defaultRooms/0", text)]);
    let v = service_calls(port, "POST", "/cli/skin-tokens", Some(json!({"name": "site", "caps": ["thread:read"], "rooms": [ws.handle]}))).await;
    ok(&v, "POST /cli/skin-tokens", &[("/id", text), ("/token", text), ("/name", text)]);

    // A write by GET is refused, and says how it goes now.
    let v = service_calls(port, "GET", &format!("/cli/workspace/msg?project={}&message=x", ws.id), None).await;
    assert_eq!((&v["status"], &v["body"]["error"]), (&json!(405), &json!("POST required")), "GET /cli/workspace/msg");
    assert!(v["body"]["hint"].as_str().is_some_and(|h| h.contains("as POST") && h.contains("query string")), "and how: {v}");
    let _ = post(d.port, "/cli/publish/rm", OWNER, json!({"name": "older", "project": ws.id})).await;
}

#[test]
fn the_answers_older_services_rely_on_stay() {
    if std::env::var_os(CHILD).is_none() {
        return in_a_child("the_answers_older_services_rely_on_stay", false);
    }
    let pg: &'static k2_sql::sysops::FakeSystemOps = Box::leak(Box::new(k2_sql::sysops::FakeSystemOps::baked()));
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap().block_on(older_services_read(pg));
}

#[test]
fn a_service_gets_its_whole_database_address_and_nobody_else_does() {
    if std::env::var_os(CHILD).is_none() {
        return in_a_child("a_service_gets_its_whole_database_address_and_nobody_else_does", false);
    }
    let pg: &'static k2_sql::sysops::FakeSystemOps = Box::leak(Box::new(k2_sql::sysops::FakeSystemOps::baked()));
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap().block_on(scenario(pg, 5432, 16, ""));
}

#[test]
#[ignore = "needs REALPG_SERVICE_DSN=1 and a Postgres server's binaries (REALPG_BIN); makes its own throwaway server"]
fn real_pg_a_service_logs_in_with_the_address_it_asked_for() {
    assert_eq!(std::env::var("REALPG_SERVICE_DSN").as_deref(), Ok("1"), "REALPG_SERVICE_DSN=1 marks the throwaway job");
    if std::env::var_os(CHILD).is_none() {
        return in_a_child("real_pg_a_service_logs_in_with_the_address_it_asked_for", true);
    }
    let (srv, _stop) = k2_sql::test_pg::Server::start(PG_PORT, "svcdsn");
    let major = srv.major();
    eprintln!("server: Postgres {major}");
    if let Ok(want) = std::env::var("REALPG_MAJOR") {
        assert_eq!(want, major.to_string(), "the server the job asked for");
    }
    let psql = format!("{}/psql", k2_sql::test_pg::bin());
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap().block_on(scenario(srv, PG_PORT, major, &psql));
}
