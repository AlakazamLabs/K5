//! A first attach that lands while k2-ptyd upgrades itself in place is
//! refused as `stale_owner` (ptyd already gave the reconnecting owner a new
//! epoch; the owner hasn't learned it yet). That refusal passes on its own:
//! the attach waits for the reconnect and tries again, and the spawn
//! succeeds.
//!
//! A live in-place upgrade, as in ptyd_upgrade_osc.rs. Debug-only knobs
//! make the race certain: `K2_PTYD_TEST_EPOCH_GAP_MS` holds the reconnect
//! in that gap, and `K2_PTYD_TEST_FIRST_ATTACH_IN_EPOCH_GAP` starts the
//! spawn's first attach inside it.
//!
//! Needs k2-ptyd: `K2_PTYD_BIN`, else the test builds it. Its own process
//! (it upgrades the process-wide ptyd client) and temp `HOME`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{DaemonPtyConfig, DaemonPtySession};
use k2_core::terminal::ptyd::client;
use k2_ptyd::proto::{Reply, Request, SessionState};

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Ends this test's ptyd (and its sessions) and removes its temp home,
/// also when the test panics.
struct Cleanup(PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(owner) = client::global().current_owner() {
            let _ = owner.request(Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cfg(home: &Path, script: &str) -> DaemonPtyConfig {
    DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), script.into()],
        cwd: Some(home.to_path_buf()),
        survive: true,
        ..DaemonPtyConfig::default()
    }
}

#[test]
fn a_first_attach_refused_as_stale_owner_during_an_upgrade_waits_for_the_reconnect() {
    let ptyd_bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K5_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    std::env::remove_var("INVOCATION_ID");
    let home = k2_core::test_env::short_tmp(format!("k2us-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let _cleanup = Cleanup(home.clone());
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::create_dir_all(home.join("tmp")).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &ptyd_bin);
    std::env::set_var("K2_PTYD", "1");
    // The first owner connection must not upgrade on its own.
    std::env::set_var("K2_PTYD_TEST_MIN_VERSION", "0.0.1");
    client::set_home_for_tests(&k2);

    let st = std::process::Command::new(&ptyd_bin)
        .arg("--launch")
        .env_clear()
        .env("K2_HOME", &k2)
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", home.join("tmp"))
        .env("K2_PTYD_TEST_VERSION", "0.0.1")
        .status()
        .expect("launch ptyd");
    assert!(st.success(), "launch: {st}");
    let ptyd = client::global();
    wait_for("ptyd lock", Duration::from_secs(10), || ptyd.ptyd_pid());

    // A first session: the owner connects to the prelaunched ptyd.
    let first = DaemonPtySession::spawn(cfg(&home, "exec cat")).expect("first spawn");
    assert_eq!(first.backend_name(), "ptyd");
    let owner = ptyd.current_owner().expect("owner");
    assert_eq!(owner.version(), "0.0.1", "connected to the prelaunched ptyd");
    let gen = owner.generation();
    let running = || match owner.request(Request::List) {
        Ok(Reply::Sessions { sessions }) => sessions.iter().filter(|s| matches!(s.state, SessionState::Running)).count(),
        other => panic!("list: {other:?}"),
    };
    assert_eq!(running(), 1);

    // The second spawn is started by ptyd, then holds its first attach until
    // the upgrade's reconnect is in the epoch gap.
    std::env::set_var("K2_PTYD_TEST_EPOCH_GAP_MS", "1500");
    std::env::set_var("K2_PTYD_TEST_FIRST_ATTACH_IN_EPOCH_GAP", "1");
    let h = {
        let home = home.clone();
        std::thread::spawn(move || DaemonPtySession::spawn(cfg(&home, "printf ready-after-upgrade; exec cat")))
    };
    wait_for("the second program started by ptyd", Duration::from_secs(10), || (running() == 2).then_some(()));

    let exe = client::run_location(&k2).expect("run location");
    let now = ptyd.upgrade_now(&exe).expect("upgrade");
    assert_ne!(now, "0.0.1", "ptyd upgraded in place");
    assert_eq!(owner.generation(), gen + 1, "the owner reconnected in place");

    let second: Result<Arc<DaemonPtySession>, std::io::Error> = h.join().expect("spawn thread");
    std::env::remove_var("K2_PTYD_TEST_EPOCH_GAP_MS");
    std::env::remove_var("K2_PTYD_TEST_FIRST_ATTACH_IN_EPOCH_GAP");
    assert_eq!(client::first_attaches_in_gap_for_tests(), 1, "the first attach started inside the epoch gap");
    let second = second.unwrap_or_else(|e| panic!("a stale_owner refusal during an upgrade failed the spawn: {e}"));
    assert!(second.is_child_alive(), "the second program runs");
    wait_for("the second session's screen", Duration::from_secs(10), || {
        second.visible_text_rows().iter().any(|r| r.contains("ready-after-upgrade")).then_some(())
    });
    assert!(first.is_child_alive(), "the first session is untouched");
    second.kill();
    first.kill();
}
