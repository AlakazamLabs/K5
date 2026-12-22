//! A kessel-term session on K5's terminal host across k2-ptyd replacing its
//! own binary in place: the session's stream drops at the exec, the owner
//! reconnects (same instance) and the session attaches again at its next
//! unread byte. Nothing is lost or repeated, and the program still takes
//! input.
//!
//! Needs k2-ptyd: `K2_PTYD_BIN`, else the test builds it. Its own process
//! (it upgrades the process-wide k2-ptyd client), a temp `HOME`; never
//! touches the real `~/.k2` or a running daemon.
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::terminal::ptyd::client;
use k2_core::terminal::ptyd::kessel_host::K5HostBackend;
use kessel_term::{PtyBackend, Session, SessionId, SessionOptions, SpawnSpec};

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

/// Ends this test's k2-ptyd (and its sessions) and removes its temp home,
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

/// Every `n=<i>` line on the screen and in its scrollback, in order.
fn counts(s: &Session) -> Vec<u64> {
    s.scan_rows(6000).into_iter().filter_map(|r| r.text.trim().strip_prefix("n=").and_then(|n| n.parse().ok())).collect()
}

#[test]
fn an_in_place_upgrade_of_the_host_loses_and_repeats_nothing() {
    let ptyd_bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    std::env::remove_var("INVOCATION_ID");
    let home = k2_core::test_env::short_tmp(format!("k2ku-{}", std::process::id()));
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
        .expect("launch k2-ptyd");
    assert!(st.success(), "launch: {st}");
    let ptyd = client::global();
    wait_for("k2-ptyd's lock", Duration::from_secs(10), || ptyd.ptyd_pid());
    let owner = ptyd.owner().expect("owner");
    assert_eq!(owner.version(), "0.0.1", "connected to the prelaunched k2-ptyd");
    let gen = owner.generation();

    // Counts while it runs, and echoes what it reads after `go`.
    let script = "i=0; while [ $i -lt 200 ]; do printf 'n=%d\\n' $i; i=$((i+1)); sleep 0.01; done; read l; printf 'after:%s\\n' \"$l\"; sleep 60";
    let id = SessionId::new(k2_core::session::SessionId::new().to_string()).unwrap();
    let spec = SpawnSpec {
        argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        cwd: Some(home.clone()),
        cols: 80,
        rows: 24,
        meta: serde_json::json!({"key": "kessel-host-upgrade"}),
    };
    let backend: Arc<dyn PtyBackend> = Arc::new(K5HostBackend::new(Arc::clone(&owner)));
    let s = Session::spawn(id, spec, backend, SessionOptions::default()).expect("spawn");
    wait_for("the count under way", Duration::from_secs(10), || counts(&s).last().filter(|n| **n >= 20).map(|_| ()));

    let exe = client::run_location(&k2).expect("run location");
    ptyd.upgrade_now(&exe).expect("upgrade");
    assert_eq!(owner.generation(), gen + 1, "the owner reconnected in place");

    wait_for("the whole count", Duration::from_secs(20), || counts(&s).last().filter(|n| **n == 199).map(|_| ()));
    assert_eq!(counts(&s), (0..200).collect::<Vec<u64>>(), "every line once, in order, across the upgrade");
    s.write(b"typed\n").unwrap();
    wait_for("input after the upgrade", Duration::from_secs(10), || s.visible_text_rows().iter().any(|r| r.contains("after:typed")).then_some(()));
    assert!(s.is_child_alive());
    assert!(!owner.is_dead());
    s.kill().expect("kill");
}
