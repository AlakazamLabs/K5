//! kessel-term: the new terminal engine switch on a real headless
//! daemon (the `k2-daemon` binary under a temp HOME, no client), over
//! plain HTTP as curl sends it. Pins:
//!   - `GET /cli/terminal/engine` says off by default, and the settings
//!     file holds no `kesselTerm` while it is off;
//!   - `POST /cli/terminal/engine/set?on=true|false` (the owner token, an
//!     Admin login) saves it and answers the switch; GET on it is 405;
//!   - a bad word is a 400 and changes nothing;
//!   - a Member login reads it (`canChange: false`) but its change is 403
//!     `role_required` at the route table; no token is 403;
//!   - a plain settings write of `kesselTerm` is refused, even the owner's.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct Daemon {
    child: std::process::Child,
    home: PathBuf,
    port: u16,
    owner: String,
    /// Own TMPDIR / XDG_RUNTIME_DIR under the temp HOME (never the real
    /// runtime dir with the production frpc.toml); reaps this daemon's
    /// frpc after the child is killed (fields drop after `Drop::drop`).
    _rt: k2_core::test_env::DaemonRuntime,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn read_trimmed(path: &Path) -> Option<String> {
    let t = std::fs::read_to_string(path).ok()?.trim().to_string();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

struct Resp {
    status: u16,
    body: String,
}

fn try_http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Option<Resp> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    let body = body.unwrap_or("");
    let req = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Some(Resp { status, body })
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    try_http(port, method, path_and_query, body)
        .unwrap_or_else(|| panic!("{method} {path_and_query} on :{port} got no HTTP response"))
}

fn json(r: &Resp) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

fn spawn_daemon() -> Daemon {
    let home = std::env::temp_dir().join(format!(
        "k2-terminal-engine-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).expect("temp HOME");
    let shim_dir = home.join("agent-shim-empty");
    std::fs::create_dir_all(&shim_dir).expect("shim dir");
    let rt = k2_core::test_env::DaemonRuntime::new(&home);
    let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
        .env("HOME", &home)
        .envs(rt.envs())
        .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
        .env("K2_TEST_AGENT_SHIM_DIR", &shim_dir)
        .env("K2SO_WATCHDOG_DISABLED", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn k2-daemon");
    let port_file = k2_core::paths::home_in_use(&home).join("daemon.port");
    let token_file = k2_core::paths::home_in_use(&home).join("daemon.token");
    let deadline = Instant::now() + Duration::from_secs(20);
    let (port, owner) = loop {
        let port = read_trimmed(&port_file).and_then(|p| p.parse::<u16>().ok());
        if let (Some(port), Some(owner)) = (port, read_trimmed(&token_file)) {
            break (port, owner);
        }
        assert!(Instant::now() < deadline, "daemon never published daemon.port + daemon.token");
        std::thread::sleep(Duration::from_millis(50));
    };
    let d = Daemon { child, home, port, owner, _rt: rt };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(r) = try_http(d.port, "GET", "/boot-status", None) {
            if r.status == 200 && json(&r)["phase"] == "ready" {
                break;
            }
        }
        assert!(Instant::now() < deadline, "daemon never reached phase ready");
        std::thread::sleep(Duration::from_millis(100));
    }
    d
}

fn settings(d: &Daemon) -> serde_json::Value {
    let raw = std::fs::read_to_string(k2_core::paths::home_in_use(&d.home).join("settings.json")).unwrap_or_else(|_| "{}".into());
    serde_json::from_str(&raw).expect("settings JSON")
}

fn set(d: &Daemon, token: &str, word: &str) -> Resp {
    http(d.port, "POST", &format!("/cli/terminal/engine/set?token={token}&on={word}"), None)
}

#[test]
fn the_engine_switch_on_a_headless_daemon() {
    let d = spawn_daemon();
    let owner = d.owner.clone();

    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={owner}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = json(&r);
    assert_eq!(v["on"], false, "off by default: {v}");
    assert_eq!(v["canChange"], true, "the owner token may change it");
    assert_eq!(v["note"], "New terminals use the new engine; running ones keep theirs.");
    assert!(settings(&d).get("kesselTerm").is_none(), "never written while off");

    let r = set(&d, &owner, "true");
    assert_eq!(r.status, 200, "{}", r.body);
    let v = json(&r);
    assert_eq!((v["on"].clone(), v["changed"].clone()), (serde_json::json!(true), serde_json::json!(true)), "{v}");
    assert_eq!(settings(&d)["kesselTerm"], true);
    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={owner}"), None);
    assert_eq!(json(&r)["on"], true);

    // POST-only.
    let r = http(d.port, "GET", &format!("/cli/terminal/engine/set?token={owner}&on=false"), None);
    assert_eq!(r.status, 405, "{}", r.body);
    assert_eq!(settings(&d)["kesselTerm"], true, "a GET changed nothing");

    // A bad word: 400, nothing changed.
    for bad in ["yes", "", "1"] {
        let r = set(&d, &owner, bad);
        assert_eq!(r.status, 400, "{bad:?}: {}", r.body);
    }
    assert_eq!(settings(&d)["kesselTerm"], true);

    // No token: refused, both ways.
    assert_eq!(http(d.port, "GET", "/cli/terminal/engine", None).status, 403);
    assert_eq!(http(d.port, "POST", "/cli/terminal/engine/set?on=false", None).status, 403);
    assert_eq!(settings(&d)["kesselTerm"], true);

    // A plain settings write never changes it, the owner's either.
    let r = http(d.port, "POST", &format!("/cli/settings/update?token={owner}"), Some(r#"{"kesselTerm": false}"#));
    assert_eq!(r.status, 403, "{}", r.body);
    assert!(r.body.contains("/cli/terminal/engine/set"), "{}", r.body);
    assert_eq!(settings(&d)["kesselTerm"], true);

    // A Member reads it and may not change it.
    let member = login_as(&d, "anna", None);
    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={member}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json(&r)["canChange"], false, "{}", r.body);
    let r = set(&d, &member, "false");
    assert_eq!(r.status, 403, "{}", r.body);
    let v = json(&r);
    assert_eq!(v["error"], "role_required", "{v}");
    assert_eq!(v["required"], "admin", "{v}");
    assert_eq!(settings(&d)["kesselTerm"], true, "a refused Member change saved nothing");

    // An Admin login may.
    let admin = login_as(&d, "bea", Some("admin"));
    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={admin}"), None);
    assert_eq!(json(&r)["canChange"], true, "{}", r.body);
    let r = set(&d, &admin, "false");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json(&r)["on"], false);
    assert!(settings(&d).get("kesselTerm").is_none(), "off is unwritten again");
}

/// Add `username` (a Member), give it `role` when set, and log in.
fn login_as(d: &Daemon, username: &str, role: Option<&str>) -> String {
    let owner = &d.owner;
    let r = http(
        d.port,
        "POST",
        &format!("/cli/users/add?token={owner}"),
        Some(&serde_json::json!({ "username": username, "password": "correct horse 6", "mustChangePassword": false }).to_string()),
    );
    assert_eq!(r.status, 200, "users/add {username}: {}", r.body);
    if let Some(role) = role {
        let r = http(
            d.port,
            "POST",
            &format!("/cli/users/set-role?token={owner}"),
            Some(&serde_json::json!({ "username": username, "role": role }).to_string()),
        );
        assert_eq!(r.status, 200, "users/set-role {username}: {}", r.body);
    }
    let r = http(
        d.port,
        "POST",
        "/cli/auth/login",
        Some(&serde_json::json!({ "username": username, "password": "correct horse 6" }).to_string()),
    );
    assert_eq!(r.status, 200, "login {username}: {}", r.body);
    json(&r)["token"].as_str().expect("login token").to_string()
}
