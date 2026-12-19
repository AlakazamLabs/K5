//! A first attach that can't reach ptyd's control socket is not an overrun.
//!
//! ptyd keeps running and the daemon's owner connection stays up, but the
//! control socket a data stream connects to is gone (unlinked) or dead (a
//! stale socket file nothing listens on). A spawn then fails at once, with
//! an error that names the socket and the cause, and its program is
//! stopped; it is never retried as an overrun nor reported as one.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else this test builds it
//! (`k2_core::test_env::workspace_bin`). Its own process, temp `HOME` and
//! ptyd: it breaks that ptyd's socket on purpose.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{DaemonPtyConfig, DaemonPtySession};
use k2_ptyd::proto::{Reply, Request, SessionState};

/// The most a spawn that can't attach may take: well under the old 20
/// overrun tries (about 2.1 s of back-off).
const FAIL_FAST: Duration = Duration::from_millis(500);

/// Ends this test's ptyd (and its sessions) and removes its temp home,
/// also when the test panics, so no ptyd or folder is left behind.
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(o) = k2_core::terminal::ptyd::client::global().current_owner() {
            let _ = o.request(Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup() -> Cleanup {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    let home = PathBuf::from(format!("/tmp/k2pa-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let cleanup = Cleanup(home.clone());
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).unwrap();
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K5_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    // Not the daemon's systemd unit (see ptyd_backend.rs `setup`).
    std::env::remove_var("INVOCATION_ID");
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD", "1");
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
    cleanup
}

fn cat_cfg(home: &Path) -> DaemonPtyConfig {
    DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "exec cat".into()],
        cwd: Some(home.to_path_buf()),
        survive: true,
        ..DaemonPtyConfig::default()
    }
}

fn running_sessions() -> usize {
    let owner = k2_core::terminal::ptyd::client::global().current_owner().expect("owner connection");
    match owner.request(Request::List) {
        Ok(Reply::Sessions { sessions }) => sessions.iter().filter(|s| matches!(s.state, SessionState::Running)).count(),
        other => panic!("list: {other:?}"),
    }
}

/// Spawn while the socket is broken: it must fail fast, name `sock` and
/// `cause`, never say "overran", and leave no program running.
fn spawn_fails_fast(home: &Path, sock: &Path, cause: &str, running_before: usize) {
    let t = Instant::now();
    let r = DaemonPtySession::spawn(cat_cfg(home));
    let took = t.elapsed();
    let err = match r {
        Ok(s) => panic!("spawned {} although ptyd's control socket is broken", s.session_id),
        Err(e) => e.to_string(),
    };
    eprintln!("broken socket ({cause}): spawn failed in {took:?}: {err}");
    assert!(!err.contains("overran"), "not an overrun: {err}");
    assert!(err.contains(&sock.display().to_string()), "the error names the socket {}: {err}", sock.display());
    assert!(err.contains(cause), "the error names the cause ({cause}): {err}");
    assert!(took < FAIL_FAST, "a broken socket fails fast: took {took:?} ({err})");
    let t = Instant::now();
    while running_sessions() > running_before {
        assert!(t.elapsed() < Duration::from_secs(5), "the program of the spawn that failed is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_first_attach_to_a_missing_or_dead_socket_fails_fast_and_says_why() {
    let cleanup = setup();
    let home = cleanup.0.clone();
    // A first session: ptyd is up, the owner connected, attaches work.
    let first = DaemonPtySession::spawn(cat_cfg(&home)).expect("first spawn");
    assert_eq!(first.backend_name(), "ptyd");
    let sock = k2_core::terminal::ptyd::client::global().paths().client_sock();
    assert!(sock.exists(), "{} is there while ptyd runs", sock.display());
    let running = running_sessions();
    assert_eq!(running, 1, "only the first session runs");

    // Missing: unlinked under the running ptyd.
    std::fs::remove_file(&sock).expect("unlink the control socket");
    spawn_fails_fast(&home, &sock, "No such file or directory", running);

    // Dead: a stale socket file at the path that nothing listens on.
    drop(std::os::unix::net::UnixListener::bind(&sock).expect("bind a stand-in"));
    assert!(sock.exists());
    spawn_fails_fast(&home, &sock, "Connection refused", running);

    assert!(first.is_child_alive(), "the first session is untouched");
    first.kill();
}
