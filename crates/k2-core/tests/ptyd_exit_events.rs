//! A ptyd session's end reaches its event subscribers exactly once: one
//! `ChildExit` for a natural exit (with the real exit code, even when the
//! daemon then calls `kill()`, as its exit observer does), one for a kill,
//! and one for a kill that races the child's own exit.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else this test builds it
//! (`k2_core::test_env::workspace_bin`). Its own process, temp `HOME` and
//! ptyd; never the real `~/.k2`.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{AlacEvent, DaemonPtyConfig, DaemonPtySession};
use k2_core::terminal::ptyd::client;
use tokio::sync::broadcast::{error::TryRecvError, Receiver};

/// Ends this test's ptyd (and its sessions) and removes its temp home,
/// also when the test panics.
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(owner) = client::global().current_owner() {
            let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup() -> Cleanup {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K5_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    // Not the daemon's systemd unit (see ptyd_backend.rs `setup`).
    std::env::remove_var("INVOCATION_ID");
    let home = k2_core::test_env::short_tmp(format!("k2pe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let cleanup = Cleanup(home.clone());
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD", "1");
    std::env::set_var("K2_PTYD_BIN", &bin);
    client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
    cleanup
}

fn spawn(home: &Path, script: &str) -> Arc<DaemonPtySession> {
    let s = DaemonPtySession::spawn(DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), script.into()],
        cwd: Some(home.to_path_buf()),
        survive: true,
        ..DaemonPtyConfig::default()
    })
    .expect("spawn");
    assert_eq!(s.backend_name(), "ptyd");
    s
}

fn on_screen(s: &DaemonPtySession, needle: &str) -> bool {
    s.visible_text_rows().iter().any(|r| r.contains(needle))
}

fn wait_screen(s: &DaemonPtySession, needle: &str) {
    let t = Instant::now();
    while !on_screen(s, needle) {
        assert!(t.elapsed() < Duration::from_secs(10), "{needle:?} never reached the screen: {:?}", s.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Every `ChildExit` seen within `within`, in order.
fn exits_within(rx: &mut Receiver<AlacEvent>, within: Duration) -> Vec<std::process::ExitStatus> {
    let mut out = Vec::new();
    let t = Instant::now();
    while t.elapsed() < within {
        match rx.try_recv() {
            Ok(AlacEvent::ChildExit(st)) => out.push(st),
            Ok(_) => {}
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
            Err(TryRecvError::Lagged(n)) => panic!("the test's receiver lagged by {n}: an exit may be lost"),
            Err(TryRecvError::Closed) => break,
        }
    }
    out
}

/// Wait until the first `ChildExit`, then keep counting for `settle`.
fn exits_after_first(rx: &mut Receiver<AlacEvent>, settle: Duration) -> Vec<std::process::ExitStatus> {
    let t = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(AlacEvent::ChildExit(st)) => {
                let mut out = vec![st];
                out.extend(exits_within(rx, settle));
                return out;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("event channel: {e:?}"),
        }
        assert!(t.elapsed() < Duration::from_secs(10), "no ChildExit within 10 s");
    }
}

#[test]
fn a_ptyd_session_reports_its_end_exactly_once() {
    let cleanup = setup();
    let home = cleanup.0.clone();
    let settle = Duration::from_millis(800);

    // A natural exit, then kill() (what the daemon's exit observer does on
    // the exit): one exit, with the program's own code.
    let s = spawn(&home, "printf ready; read a; exit 3");
    let mut rx = s.subscribe_events();
    wait_screen(&s, "ready");
    s.write(b"\n".to_vec());
    let first = exits_after_first(&mut rx, Duration::from_millis(100));
    assert_eq!(first.len(), 1, "one exit before the kill: {first:?}");
    assert_eq!(first[0].code(), Some(3), "the real exit code: {first:?}");
    s.kill();
    let more = exits_within(&mut rx, settle);
    assert!(more.is_empty(), "a natural exit is reported once, not again by kill(): {more:?}");

    // A kill of a running program: one exit.
    let s = spawn(&home, "printf ready; exec cat");
    let mut rx = s.subscribe_events();
    wait_screen(&s, "ready");
    s.kill();
    let exits = exits_after_first(&mut rx, settle);
    assert_eq!(exits.len(), 1, "a kill is reported once: {exits:?}");

    // A kill racing the program's own exit: one exit, whichever wins.
    for round in 0..10 {
        let s = spawn(&home, "printf ready; read a; exit 5");
        let mut rx = s.subscribe_events();
        wait_screen(&s, "ready");
        s.write(b"\n".to_vec());
        if round % 2 == 1 {
            std::thread::sleep(Duration::from_millis(5));
        }
        s.kill();
        let exits = exits_after_first(&mut rx, settle);
        assert_eq!(exits.len(), 1, "round {round}: a kill racing an exit is reported once: {exits:?}");
    }
}
