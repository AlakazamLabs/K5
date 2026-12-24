//! kessel-term: the new terminal engine switch on a real headless
//! daemon (the `k2-daemon` binary under a temp HOME, no client), over
//! plain HTTP as curl sends it. kessel-term runs sessions in this build
//! (`terminal_engine::AVAILABLE`). Pins:
//!   - `GET /cli/terminal/engine` says `available: true`, off by default,
//!     and whether the caller may change it; the settings file holds no
//!     `kesselTerm` while it is off;
//!   - `POST /cli/terminal/engine/set` by the owner token or an Admin login
//!     turns it on and off (saved; off is unwritten again); GET on it is
//!     405; no token is 403; a word other than true or false is 400;
//!   - a Member login reads it, and its change is 403 `role_required` at
//!     the route table (Admin floor);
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
        .env(k2_core::agent_cgroup::ENV_SWITCH, "0")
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
    let note = format!("New terminals use the new engine; running ones keep theirs. {} Agent sessions keep the current engine for now.", k2_core::brand::PRODUCT_NAME); running ones keep theirs. K5 Agent sessions keep the current engine for now.";
    // The daemon runs with the agents' identity off (K2_AGENT_CGROUP_IDENTITY=0).
    let state = |on: bool, can: bool| serde_json::json!({ "on": on, "available": true, "canChange": can, "note": note, "identityNote": null });

    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={owner}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json(&r), state(false, true));
    assert!(settings(&d).get("kesselTerm").is_none(), "off is unwritten");

    // The owner turns it on and off again.
    let r = set(&d, &owner, "true");
    assert_eq!(r.status, 200, "{}", r.body);
    let mut want = state(true, true);
    want["changed"] = serde_json::json!(true);
    assert_eq!(json(&r), want);
    assert_eq!(settings(&d)["kesselTerm"], serde_json::json!(true));
    let r = set(&d, &owner, "false");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json(&r)["on"], serde_json::json!(false));
    assert!(settings(&d).get("kesselTerm").is_none(), "off is unwritten again");
    let r = set(&d, &owner, "yes");
    assert_eq!(r.status, 400, "{}", r.body);

    // POST-only, and no token is refused both ways.
    let r = http(d.port, "GET", &format!("/cli/terminal/engine/set?token={owner}&on=true"), None);
    assert_eq!(r.status, 405, "{}", r.body);
    assert_eq!(http(d.port, "GET", "/cli/terminal/engine", None).status, 403);
    assert_eq!(http(d.port, "POST", "/cli/terminal/engine/set?on=true", None).status, 403);

    // A plain settings write never changes it, the owner's either.
    let r = http(d.port, "POST", &format!("/cli/settings/update?token={owner}"), Some(r#"{"kesselTerm": true}"#));
    assert_eq!(r.status, 403, "{}", r.body);
    assert!(r.body.contains("/cli/terminal/engine/set"), "{}", r.body);
    assert!(settings(&d).get("kesselTerm").is_none());

    // A Member reads it; its change stops at the route table (Admin floor).
    let member = login_as(&d, "anna", None);
    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={member}"), None);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(json(&r), state(false, false));
    let r = set(&d, &member, "true");
    assert_eq!(r.status, 403, "{}", r.body);
    let v = json(&r);
    assert_eq!((v["error"].clone(), v["required"].clone()), (serde_json::json!("role_required"), serde_json::json!("admin")), "{v}");
    assert!(settings(&d).get("kesselTerm").is_none());

    // An Admin login reads it and changes it like the owner.
    let admin = login_as(&d, "bea", Some("admin"));
    let r = http(d.port, "GET", &format!("/cli/terminal/engine?token={admin}"), None);
    assert_eq!(json(&r), state(false, true));
    let r = set(&d, &admin, "true");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(settings(&d)["kesselTerm"], serde_json::json!(true));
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
