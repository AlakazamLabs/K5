//! A published `--cmd` service that asks the daemon for its database's
//! address at its start (`GET /cli/db/dsn` on loopback, owner token) gets
//! the whole one, password included; a process outside
//! the publish layer, the owner's terminal and an agent's passport still
//! get none. Linux: that is where a call is traced to its service.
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
/// `~/.k2/daemon.token` does, then serves. `/first` is that first answer;
/// `/ask?<query>` asks again with `<query>`, `/as?<token>` with another
/// credential. Every answer says whether it logged in, when there is a
/// `psql` to try with.
const BFF: &str = r#"import http.server, json, os, subprocess, urllib.error, urllib.request
D = os.path.dirname(os.path.abspath(__file__))
CFG = json.load(open(os.path.join(D, "cfg.json")))
def ask(query="", token=None, header=False):
    token = token or CFG["owner"]
    url = "http://127.0.0.1:%s/cli/db/dsn?project=%s" % (CFG["daemon"], CFG["project"])
    if not header:
        url += "&token=" + token
    if query:
        url += "&" + query
    req = urllib.request.Request(url, headers={"Authorization": "Bearer " + token} if header else {})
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
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        path, _, q = self.path.partition("?")
        if path == "/first": out = FIRST
        elif path == "/ask": out = ask(q)
        elif path == "/header": out = ask(header=True)
        elif path == "/as": out = ask(token=q)
        else: out = {}
        body = json.dumps(out).encode()
        self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
http.server.HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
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

async fn scenario(pg: &'static dyn SystemOps, pg_port: u16, major: u32, psql: &str) {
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
    let user = format!("{}_agent", made["name"].as_str().unwrap());
    let password = whole.split_once("://").and_then(|(_, r)| r.split_once('@')).and_then(|(c, _)| c.split_once(':')).expect("user:password").1.to_string();
    std::fs::write(std::env::var_os(CHILD).expect("in the child"), &password).unwrap();

    let dir = ws.path.join("bff");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bff.py"), BFF).unwrap();
    std::fs::write(
        dir.join("cfg.json"),
        json!({ "owner": OWNER, "daemon": d.port, "project": ws.id, "psql": psql, "lib": std::env::var("LD_LIBRARY_PATH").unwrap_or_default() }).to_string(),
    )
    .unwrap();
    let python = String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v python3"]).output().unwrap().stdout).unwrap();
    let port = k2_core::test_env::loopback_test_port();
    let r = post(
        d.port,
        "/cli/publish/run",
        OWNER,
        json!({"name": "dsnbff", "project": ws.id, "cmd": format!("exec {} bff.py", python.trim()), "cwd": dir, "port": port, "noTunnel": true}),
    )
    .await;
    // The answers below hold addresses: say which check failed, never the value.
    assert_eq!(r.status, 200, "publish run");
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

    // Everyone else, while the service runs.
    let q = format!("project={}", ws.id);
    hidden(&get(d.port, "/cli/db/dsn", &agent, &q).await.json(), "an agent's passport");
    hidden(&get(d.port, "/cli/db/dsn", OWNER, &q).await.json(), "the owner's terminal");
    hidden(&stranger_asks(d.port, &ws.id).await, "a process outside the publish layer");

    // Clean mode refuses the owner token.
    let r = post(d.port, "/cli/app/clean-mode", OWNER, json!({"app": "dsnbff", "on": true, "restart": true})).await;
    assert_eq!(r.status, 200, "clean mode on");
    let v = service_says(port, "/ask").await;
    assert_eq!((&v["status"], &v["body"]["error"]["code"]), (&json!(403), &json!("owner_token_from_app")));
    let _ = post(d.port, "/cli/publish/rm", OWNER, json!({"name": "dsnbff", "project": ws.id})).await;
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
