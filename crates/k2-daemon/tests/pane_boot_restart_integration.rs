//! The agent pane's boot across a real restart (`pane_link::death::after_ready`):
//! a message to a pane session that settled while no deliveries worker ran
//! (the daemon down, then its reload) is told to its sender exactly once
//! after `ready`, and a later restart never tells it again.
//!
//! The REAL daemon binary, headless, in a scratch HOME (its own `k2.db`),
//! restarted twice:
//! 1. the first boot makes the store; the daemon stops;
//! 2. a message is queued to a pane session, served and failed by the
//!    pane, with nobody told (the state a settle with no worker leaves);
//!    the second boot tells its sender once (one inbox item);
//! 3. a second message settles the same way; the third boot tells that one
//!    (so its boot reconcile ran) and the first is still told once.
//!
//! The direct form (the worker's boot reconcile, and `after_ready`'s order)
//! is `pane_deliveries::tests::a_message_settled_during_the_reload_is_told_once_after_it`.
//!
//! Spawn guards: scratch HOME, private XDG_RUNTIME_DIR, `SHELL=/bin/false`,
//! an empty agent shim dir, every control endpoint on a dead local port,
//! no real `~/.k2`.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use k2_core::pane::commands;
use k2_core::pane::origin::Origin;
use k2_core::pane::sessions;
use k5_agent_link::{AckResult, Command as PaneCommand, DeliverySource};
use rusqlite::Connection;

const DEAD: &str = "http://127.0.0.1:1";

/// The scratch HOME, removed when the test ends, a panic included. Made
/// before the daemon and so dropped after it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Daemon {
    child: Child,
    home: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    fn k2(&self) -> PathBuf {
        k2_core::paths::home_in_use(&self.home)
    }
    fn log_tail(&self) -> String {
        log_tail(&self.home)
    }
    /// SIGTERM, and wait for the exit (a kill after 30 s).
    fn stop(mut self) {
        unsafe { libc::kill(self.child.id() as i32, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if self.child.try_wait().expect("the daemon's status").is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn log_tail(home: &Path) -> String {
    let t = std::fs::read_to_string(home.join("daemon.log")).unwrap_or_default();
    let lines: Vec<&str> = t.lines().rev().take(60).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

fn get_status(port: u16, path: &str) -> u16 {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return 0 };
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    if write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_err() {
        return 0;
    }
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    String::from_utf8_lossy(&raw).split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

fn wait_until(secs: u64, what: &str, log: impl Fn() -> String, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}\n--- daemon log ---\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn scratch() -> Scratch {
    let home = k2_core::test_env::short_tmp(format!("k2pb-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).unwrap();
    for d in ["run", "tmp", "agent-shim-empty", "ws/.k2"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    Scratch(home)
}

/// Start the daemon and wait for `ready` (the handoff status answers).
fn boot(home: &Path) -> Daemon {
    let k2 = k2_core::paths::home_in_use(home);
    // A restart writes them again: the old ones must not pass the wait.
    let _ = std::fs::remove_file(k2.join("daemon.port"));
    let _ = std::fs::remove_file(k2.join("daemon.token"));
    let log = std::fs::OpenOptions::new().create(true).append(true).open(home.join("daemon.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap())
        .env("SHELL", "/bin/false")
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("TMPDIR", home.join("tmp"))
        .env("K2_TUNNEL_LEASE", "off")
        .env("K2_CONNECT_BASE", DEAD)
        .env("K2_RELAY_LIST_URL", DEAD)
        .env("K2_CERT_BROKER_URL", DEAD)
        .env("K2_TEST_AGENT_SHIM_DIR", home.join("agent-shim-empty"))
        .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
        .env("K2SO_WATCHDOG_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .expect("spawn daemon");
    let d = Daemon { child, home: home.to_path_buf() };
    wait_until(60, "daemon.port + daemon.token", || d.log_tail(), || k2.join("daemon.port").exists() && k2.join("daemon.token").exists());
    let port: u16 = std::fs::read_to_string(d.k2().join("daemon.port")).unwrap().trim().parse().unwrap();
    let token = std::fs::read_to_string(d.k2().join("daemon.token")).unwrap().trim().to_string();
    wait_until(60, "boot ready", || d.log_tail(), || get_status(port, &format!("/cli/daemon/handoff/status?token={token}")) == 200);
    d
}

fn store(home: &Path) -> Connection {
    let c = Connection::open(k2_core::paths::home_in_use(home).join("k2.db")).expect("open k2.db");
    c.busy_timeout(Duration::from_secs(10)).unwrap();
    c
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// A live pane session `sid` (the daemon down): a message from CI queued
/// for it with `ws`'s facts, served to run `r1` and failed by the pane, its
/// sender never told. Its delivery id.
fn settled_untold(home: &Path, sid: &str, seq: u64, ws: &Path) -> String {
    let conn = store(home);
    let now = now_ms();
    if sessions::get(&conn, sid).expect("read the session").is_none() {
        sessions::mint_claim_in(&conn, sid, now).expect("mint");
        conn.execute(
            "UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1",
            rusqlite::params![sid, now],
        )
        .unwrap();
    }
    let id = Origin::Ci.new_id();
    let facts = commands::QueueFacts { workspace: Some(ws.display().to_string()), untrusted: false, sidecar: None, typed_form: None };
    let cmd = PaneCommand::Deliver { delivery_id: id.clone(), text: "ci: red across a restart".into(), source: DeliverySource::Msg };
    let q = commands::queue_in_for(&conn, sid, &cmd, &facts, now).expect("queued");
    assert_eq!(q.seq, seq);
    commands::take_unsent(&conn, sid, seq, "r1", now).expect("served");
    commands::record_ack(&conn, sid, seq, &AckResult::Failed { reason: "no".into(), error_kind: None }, now).expect("failed");
    assert!(!commands::get(&conn, sid, seq).unwrap().expect("the command").sinks_told, "nobody told yet");
    id
}

fn told(home: &Path, sid: &str, seq: u64) -> bool {
    commands::get(&store(home), sid, seq).ok().flatten().is_some_and(|c| c.sinks_told)
}

fn inbox_hits(ws: &Path, id: &str) -> usize {
    k2_core::inbox::search(ws, id).len()
}

#[test]
fn a_message_settled_while_no_worker_ran_is_told_once_after_ready_across_restarts() {
    let home = scratch();
    let h = home.0.clone();
    let ws = h.join("ws");
    let sid = uuid::Uuid::new_v4().to_string();

    // 1. The store, made by a first boot.
    boot(&h).stop();

    // 2. Settled with the daemon down; the next boot's reload, then its
    // worker's reconcile, tells it once.
    let first = settled_untold(&h, &sid, 1, &ws);
    let d = boot(&h);
    wait_until(60, "the first message told after ready", || d.log_tail(), || inbox_hits(&ws, &first) >= 1);
    wait_until(30, "its told mark", || d.log_tail(), || told(&h, &sid, 1));
    assert_eq!(inbox_hits(&ws, &first), 1, "told once\n{}", d.log_tail());
    d.stop();

    // 3. Another restart, with a second message settled the same way: its
    // tell shows this boot's reconcile ran; the first is not told again.
    let second = settled_untold(&h, &sid, 2, &ws);
    let d = boot(&h);
    wait_until(60, "the second message told after ready", || d.log_tail(), || inbox_hits(&ws, &second) >= 1 && told(&h, &sid, 2));
    assert_eq!(inbox_hits(&ws, &second), 1, "the second, once\n{}", d.log_tail());
    assert_eq!(inbox_hits(&ws, &first), 1, "the first, still once after a restart\n{}", d.log_tail());
    d.stop();
}
