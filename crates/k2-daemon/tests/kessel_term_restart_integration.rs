//! A terminal on the new engine (kessel-term) survives a daemon restart,
//! through K5's own terminal host (k2-ptyd), as one on the classic path
//! does.
//!
//! The REAL daemon binary, headless, with k2-ptyd on (`K2_PTYD=1`), in a
//! scratch HOME, stopped with SIGTERM (no stop intent: it keeps its agents
//! for the next daemon) and started again:
//!
//! - switch on: a survive session starts on kessel-term on the host (its
//!   meta has kessel-term's object and K5's identity); the daemon lets go
//!   of it at the stop (the same program keeps running, its screen is
//!   saved, its cell socket is held by the host); the next daemon takes it
//!   back on kessel-term with its screen, label and pin, and it still takes
//!   input; closing it removes its saved screen;
//! - switch turned off before the restart: the same session is taken back
//!   on the classic path, with the label and pin it had;
//! - a program that exits while no daemon runs: its saved screen goes at
//!   the next boot.
//!
//! Needs k2-ptyd: `K2_PTYD_BIN`, else the test builds it. Never touches the
//! real `~/.k2`, a running daemon or its k2-ptyd: everything lives under
//! the scratch HOME and only pids this test started are killed.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `K2_PTYD_BIN`, read once before the harness clears every `K2_*`.
fn ptyd_bin() -> PathBuf {
    static BIN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BIN.get_or_init(|| {
        let p = std::env::var_os("K2_PTYD_BIN").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| k2_core::test_env::built_workspace_bin("k2-ptyd", "k2-ptyd"));
        assert!(p.is_file(), "k2-ptyd {} is not a file", p.display());
        p
    })
    .clone()
}

fn alive(pid: i32) -> bool {
    // SAFETY: existence probe only.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One HTTP/1.1 request to the daemon; (status, body).
fn http(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return (0, String::new()) };
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

struct Harness {
    home: PathBuf,
    k2: PathBuf,
    daemon: Option<Child>,
    boots: usize,
    pids: Vec<i32>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for b in 1..=self.boots {
                let p = self.home.join(format!("daemon-{b}.log"));
                let s = std::fs::read_to_string(&p).unwrap_or_default();
                let lines: Vec<&str> = s.lines().collect();
                eprintln!("──── {} ────\n{}", p.display(), lines[lines.len().saturating_sub(80)..].join("\n"));
            }
        }
        if let Some(c) = self.daemon.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        if let Ok(mut c) = k2_ptyd::client::Client::connect_owner(&k2_ptyd::paths::Paths::from_home(&self.k2, &k2_ptyd::NAMES), "test-cleanup", true) {
            let _ = c.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        for p in &self.pids {
            // SAFETY: programs this test started.
            unsafe { libc::kill(*p, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

impl Harness {
    fn new(tag: &str) -> Harness {
        // Once for the whole binary, before any test starts a daemon: the
        // tests run in parallel and read the environment.
        static CLEAR: std::sync::Once = std::sync::Once::new();
        CLEAR.call_once(|| {
            let _ = ptyd_bin();
            for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
                std::env::remove_var(k);
            }
        });
        let home = k2_core::test_env::short_tmp(format!("k2kr{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for d in ["ws", "xdg", "tmp", "shims"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let k2 = k2_core::paths::home_in_use(&home);
        std::fs::create_dir_all(&k2).unwrap();
        // The test daemon finds a program only in its shim folder.
        std::os::unix::fs::symlink("/bin/sh", home.join("shims").join("sh")).unwrap();
        Harness { home, k2, daemon: None, boots: 0, pids: Vec::new() }
    }

    fn log(&self) -> String {
        let p = self.home.join(format!("daemon-{}.log", self.boots));
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    fn start(&mut self) -> u16 {
        self.boots += 1;
        let _ = std::fs::remove_file(self.k2.join("daemon.port"));
        let log = std::fs::File::create(self.home.join(format!("daemon-{}.log", self.boots))).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
            .env("K2_PTYD_BIN", ptyd_bin())
            .env("K2_PTYD", "1")
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", self.home.join("xdg"))
            .env("TMPDIR", self.home.join("tmp"))
            .env("K2_TEST_AGENT_SHIM_DIR", self.home.join("shims"))
            .env("K2_TUNNEL_LEASE", "off")
            .env("K2_CONNECT_BASE", "http://127.0.0.1:1")
            .env("K2_CERT_BROKER_URL", "http://127.0.0.1:1")
            .env("K2_HANDOFF_DROPIN", "off")
            .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
            .env("K2_LLM_ACCOUNTS_LOOP", "0")
            .env("K2SO_WATCHDOG_DISABLED", "1")
            .env_remove("INVOCATION_ID")
            .env_remove("NOTIFY_SOCKET")
            .env_remove("XPC_SERVICE_NAME")
            .env_remove("K2_AIRGAP")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawn k2-daemon");
        self.daemon = Some(child);
        let port = wait_for("daemon.port", Duration::from_secs(30), || std::fs::read_to_string(self.k2.join("daemon.port")).ok()?.trim().parse::<u16>().ok());
        wait_for("/boot-status ready", Duration::from_secs(60), || {
            if let Some(Ok(Some(st))) = self.daemon.as_mut().map(Child::try_wait) {
                panic!("daemon boot {} exited early: {st}", self.boots);
            }
            let (s, b) = http(port, "GET", "/boot-status", "");
            (s == 200 && b.contains("\"ready\"")).then_some(())
        });
        port
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.k2.join("daemon.token")).expect("daemon.token").trim().to_string()
    }

    /// SIGTERM with no stop intent (the agents stay for the next daemon),
    /// and its exit.
    fn stop(&mut self) {
        let mut c = self.daemon.take().expect("a daemon");
        // SAFETY: the daemon this test started.
        unsafe { libc::kill(c.id() as i32, libc::SIGTERM) };
        let t = Instant::now();
        while c.try_wait().expect("try_wait").is_none() {
            if t.elapsed() > Duration::from_secs(30) {
                let _ = c.kill();
                let _ = c.wait();
                panic!("the daemon did not stop within 30 s");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn switch(&self, port: u16, on: bool) {
        let (s, b) = http(port, "POST", &format!("/cli/terminal/engine/set?token={}&on={on}", self.token()), "");
        assert_eq!(s, 200, "engine switch: {b}");
    }

    /// The host's record of `sid`, read while no daemon runs (an owner
    /// connection of the test's own).
    fn hosted(&self, sid: &str) -> Option<k2_ptyd::proto::SessionInfo> {
        assert!(self.daemon.is_none(), "only while no daemon runs");
        let paths = k2_ptyd::paths::Paths::from_home(&self.k2, &k2_ptyd::NAMES);
        let mut c = wait_for("an owner connection to k2-ptyd", Duration::from_secs(10), || k2_ptyd::client::Client::connect_owner(&paths, "test-reader", true).ok());
        let k2_ptyd::proto::Reply::Sessions { sessions } = c.request(k2_ptyd::proto::Request::List).expect("list") else { panic!("list") };
        sessions.into_iter().find(|s| s.sid == sid)
    }

    fn saved_screen(&self, sid: &str) -> PathBuf {
        self.k2.join("run").join("term").join(format!("{sid}.ktsnap"))
    }
}

/// Start `script` the way a tab opens: a survive session.
fn spawn(h: &Harness, port: u16, name: &str, script: &str) -> String {
    let body = serde_json::json!({
        "agent_name": name,
        "cwd": h.home.join("ws").to_string_lossy(),
        "command": "/bin/sh",
        "args": ["-c", script],
        "cols": 80,
        "rows": 24,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={}", h.token()), &body);
    assert_eq!(s, 200, "v2 spawn: {resp}");
    serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string()
}

fn screen(h: &Harness, port: u16, sid: &str) -> Vec<String> {
    let (s, body) = http(port, "GET", &format!("/cli/terminal/read?token={}&id={sid}&lines=500", h.token()), "");
    assert_eq!(s, 200, "terminal read: {body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    v["lines"].as_array().expect("lines").iter().map(|l| l.as_str().unwrap_or_else(|| panic!("a line that isn't text: {l}")).to_string()).collect()
}

fn wait_screen(h: &Harness, port: u16, sid: &str, needle: &str) {
    wait_for(&format!("{needle:?} on the screen"), Duration::from_secs(15), || screen(h, port, sid).iter().any(|l| l.contains(needle)).then_some(()));
}

fn type_line(h: &Harness, port: u16, sid: &str, text: &str) {
    let (s, b) = http(port, "POST", &format!("/cli/terminal/write?token={}", h.token()), &serde_json::json!({"id": sid, "message": text}).to_string());
    assert_eq!(s, 200, "terminal write: {b}");
}

fn rename_and_pin(h: &Harness, port: u16, sid: &str) {
    let (s, b) = http(port, "POST", &format!("/cli/sessions/label?token={}", h.token()), &serde_json::json!({"id": sid, "label": "Renamed", "lock": "true"}).to_string());
    assert_eq!(s, 200, "label: {b}");
    let (s, b) = http(port, "POST", &format!("/cli/terminal/pin-size?token={}", h.token()), &serde_json::json!({"session": sid, "cols": 100, "rows": 30}).to_string());
    assert_eq!(s, 200, "pin: {b}");
}

/// The label and pin a grid socket's attach reports.
fn label_and_pin(h: &Harness, port: u16, sid: &str) -> (String, serde_json::Value) {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let url = format!("ws://127.0.0.1:{port}/cli/sessions/grid?session={sid}&token={}", h.token());
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.expect("grid socket");
        let (mut label, mut pin) = (None, None);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while label.is_none() || pin.is_none() {
            let m = match tokio::time::timeout_at(deadline, ws.next()).await {
                Ok(Some(Ok(m))) => m,
                other => panic!("the grid socket's label and pin: {other:?} (label {label:?}, pin {pin:?})"),
            };
            let Message::Text(t) = m else { continue };
            let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_else(|e| panic!("a grid frame that isn't JSON ({e}): {t}"));
            match v["event"].as_str() {
                Some("label_initial") => label = Some(v["payload"]["label"].as_str().map(str::to_string).unwrap_or_else(|| v["payload"].to_string())),
                Some("pin_initial") => pin = Some(v["payload"].clone()),
                _ => {}
            }
        }
        (label.unwrap(), pin.unwrap())
    })
}

/// The adoption log line for `sid` on the current boot, if any.
fn adopted_line(h: &Harness, sid: &str) -> Option<String> {
    h.log().lines().find(|l| l.contains("[ptyd] adopted session=") && l.contains(sid)).map(str::to_string)
}

const ECHO: &str = "stty -echo; printf '%s' $$ > pid; printf '%s' \"$K2_HOOK_SOCK\" > sock; printf 'MARK-BEFORE\\n'; while read l; do printf 'got:%s\\n' \"$l\"; done";

#[test]
fn a_session_on_the_new_engine_survives_a_restart_with_its_screen_label_and_pin() {
    let mut h = Harness::new("a");
    let port = h.start();
    h.switch(port, true);
    let ws = h.home.join("ws");
    let sid = spawn(&h, port, "tab-kt-survive", ECHO);
    let pid: i32 = wait_for("the program's pid", Duration::from_secs(15), || std::fs::read_to_string(ws.join("pid")).ok()?.trim().parse().ok());
    h.pids.push(pid);
    wait_screen(&h, port, &sid, "MARK-BEFORE");
    rename_and_pin(&h, port, &sid);
    type_line(&h, port, &sid, "hello");
    wait_screen(&h, port, &sid, "got:hello");
    let before: Vec<String> = screen(&h, port, &sid).into_iter().filter(|l| !l.trim().is_empty()).collect();

    h.stop();
    assert!(alive(pid), "the program outlives the daemon");
    assert!(h.saved_screen(&sid).is_file(), "the screen was saved at the stop");
    let sock = PathBuf::from(std::fs::read_to_string(ws.join("sock")).expect("the cell socket's path"));
    assert!(!sock.as_os_str().is_empty(), "the program got a cell socket");
    std::os::unix::net::UnixStream::connect(&sock).expect("the host holds the cell socket while no daemon runs");
    let info = h.hosted(&sid).expect("the host keeps the session");
    let kt = &info.meta["kessel_term"];
    assert!(kt.is_object(), "started on kessel-term: {}", info.meta);
    assert_eq!(kt["label"], "Renamed");
    assert_eq!(kt["pin"]["cols"], 100);
    assert_eq!(info.meta["key"], "tab-kt-survive", "K5's identity kept through the meta updates: {}", info.meta);
    assert_eq!(info.meta["label"], "Renamed", "the classic path's label too");
    assert_eq!(info.meta["label_source"], "Locked");
    assert_eq!(info.meta["pin"]["cols"], 100, "the classic path's pin too");

    let port = h.start();
    let line = wait_for("the adoption", Duration::from_secs(15), || adopted_line(&h, &sid));
    assert!(line.contains("engine=kessel-term"), "taken back on kessel-term: {line}");
    wait_screen(&h, port, &sid, "got:hello");
    let after: Vec<String> = screen(&h, port, &sid).into_iter().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(after, before, "the screen from before the restart");
    let (label, pin) = label_and_pin(&h, port, &sid);
    assert_eq!(label, "Renamed");
    assert_eq!((pin["cols"].as_u64(), pin["rows"].as_u64()), (Some(100), Some(30)), "{pin}");
    type_line(&h, port, &sid, "again");
    wait_screen(&h, port, &sid, "got:again");
    assert!(alive(pid), "the same program");

    let (s, b) = http(port, "POST", &format!("/cli/sessions/v2/close?token={}", h.token()), &serde_json::json!({"agent_name": "tab-kt-survive", "force": true, "clear_index": true}).to_string());
    assert_eq!(s, 200, "close: {b}");
    wait_for("the program's end", Duration::from_secs(15), || (!alive(pid)).then_some(()));
    wait_for("its saved screen removed", Duration::from_secs(15), || (!h.saved_screen(&sid).exists()).then_some(()));
    h.stop();
}

#[test]
fn with_the_switch_turned_off_the_session_comes_back_on_the_classic_path_with_its_label_and_pin() {
    let mut h = Harness::new("b");
    let port = h.start();
    h.switch(port, true);
    let ws = h.home.join("ws");
    let sid = spawn(&h, port, "tab-kt-rollback", ECHO);
    let pid: i32 = wait_for("the program's pid", Duration::from_secs(15), || std::fs::read_to_string(ws.join("pid")).ok()?.trim().parse().ok());
    h.pids.push(pid);
    wait_screen(&h, port, &sid, "MARK-BEFORE");
    rename_and_pin(&h, port, &sid);
    h.switch(port, false);
    h.stop();
    let meta = h.hosted(&sid).expect("kept").meta;
    assert!(meta["kessel_term"].is_object(), "it ran on kessel-term: {meta}");
    // Where the classic path reads them.
    assert_eq!(meta["label"], "Renamed", "{meta}");
    assert_eq!(meta["label_source"], "Locked", "{meta}");
    assert_eq!((meta["pin"]["cols"].as_u64(), meta["pin"]["rows"].as_u64()), (Some(100), Some(30)), "{meta}");

    let port = h.start();
    let line = wait_for("the adoption", Duration::from_secs(15), || adopted_line(&h, &sid));
    assert!(!line.contains("engine=kessel-term"), "the switch is off: the classic path: {line}");
    wait_screen(&h, port, &sid, "MARK-BEFORE");
    let (label, pin) = label_and_pin(&h, port, &sid);
    assert_eq!(label, "Renamed", "the label it had");
    assert_eq!((pin["cols"].as_u64(), pin["rows"].as_u64()), (Some(100), Some(30)), "the pin it had: {pin}");
    type_line(&h, port, &sid, "classic");
    wait_screen(&h, port, &sid, "got:classic");
    assert!(alive(pid), "the same program");

    // Taken back on the classic path, it stays there: with the switch on
    // again, a later restart neither brings back kessel-term's label, pin
    // or screen nor moves it back to kessel-term.
    let (s, b) = http(port, "POST", &format!("/cli/sessions/label?token={}", h.token()), &serde_json::json!({"id": sid, "label": "Classic name", "lock": "true"}).to_string());
    assert_eq!(s, 200, "label: {b}");
    h.switch(port, true);
    h.stop();
    let meta = h.hosted(&sid).expect("kept").meta;
    assert!(meta.get("kessel_term").is_none(), "kessel-term's state dropped at the classic adoption: {meta}");
    assert!(!h.saved_screen(&sid).exists(), "kessel-term's saved screen dropped at the classic adoption");
    let port = h.start();
    let line = wait_for("the third adoption", Duration::from_secs(15), || adopted_line(&h, &sid));
    assert!(!line.contains("engine=kessel-term"), "still on the classic path: {line}");
    let (label, _) = label_and_pin(&h, port, &sid);
    assert_eq!(label, "Classic name", "the label it got on the classic path");
    type_line(&h, port, &sid, "third");
    wait_screen(&h, port, &sid, "got:third");
    assert!(alive(pid), "the same program");
    h.stop();
}

#[test]
fn a_program_that_exits_while_no_daemon_runs_loses_its_saved_screen_at_the_next_boot() {
    let mut h = Harness::new("c");
    let port = h.start();
    h.switch(port, true);
    let ws = h.home.join("ws");
    let script = "printf '%s' $$ > pid; printf 'BYE-SOON\\n'; while [ ! -e go ]; do sleep 0.05; done; exit 7";
    let sid = spawn(&h, port, "tab-kt-exits", script);
    let pid: i32 = wait_for("the program's pid", Duration::from_secs(15), || std::fs::read_to_string(ws.join("pid")).ok()?.trim().parse().ok());
    h.pids.push(pid);
    wait_screen(&h, port, &sid, "BYE-SOON");
    h.stop();
    assert!(h.saved_screen(&sid).is_file(), "saved at the stop");
    std::fs::write(ws.join("go"), "1").unwrap();
    wait_for("the program's exit", Duration::from_secs(15), || (!alive(pid)).then_some(()));

    let _port = h.start();
    wait_for("its saved screen removed", Duration::from_secs(15), || (!h.saved_screen(&sid).exists()).then_some(()));
    h.stop();
    assert!(h.hosted(&sid).is_none(), "the host's record of it is dropped");
}

