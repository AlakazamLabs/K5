//! 0.47.6 (review P1-4, second review P1): a planned terminal host restart never
//! reports done while the old host is still the one running. The old host
//! refuses its shutdown after its sessions ended (debug knob
//! `K2_PTYD_TEST_HOST_KEEPS_RUNNING`: the sessions end, the shutdown is
//! skipped, as when a held terminal keeps ptyd up), and its lock file is
//! gone (no pid to wait on). The restart must fail, the same old ptyd (same
//! boot id) must still be the one connected, and the main agent it ended is
//! brought back (never stranded) and recorded.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`; kills only its own ptyd.
#![cfg(unix)]

use std::time::Duration;

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_host_that_keeps_running_is_never_reported_restarted() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    std::env::set_var("K2_PTYD_TEST_HOST_ORIGIN", "before_switch");
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("stuck-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();

    let ws = home.join("hs-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: stuckbot\ntype: custom\nlaunch:\n  command: stuck-agent\n---\n# stuckbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hs-ws', ?1, 'hs-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    let ptyd = k2_core::terminal::ptyd::client::global();
    let pid = ptyd.ptyd_pid().expect("ptyd launched");
    let boot = ptyd.current_owner().expect("owner").boot_id.clone();

    // The host will keep running, and there is no lock file to wait on.
    std::env::set_var("K2_PTYD_TEST_HOST_KEEPS_RUNNING", "1");
    std::fs::remove_file(&ptyd.paths().lock).expect("remove the lock file");
    let before = v2_session_map::lookup_by_agent_name("hs-ws").expect("registered").child_pid().unwrap();
    let r = k2_daemon::ptyd_host::restart(Duration::ZERO);
    std::env::remove_var("K2_PTYD_TEST_HOST_KEEPS_RUNNING");
    assert!(r.is_err(), "a restart whose old host kept running reported success");
    assert!(k2_core::terminal::ptyd::host_origin::pid_alive(pid), "the old host still runs");
    let now = ptyd.current_owner().expect("still connected");
    assert_eq!(now.boot_id, boot, "the same old host");
    // Second review P1: its sessions ended, so its main agent is brought back (on the
    // old host, the only one), never stranded, and the record says so.
    let back = v2_session_map::lookup_by_agent_name("hs-ws").expect("the main agent is back, not stranded");
    assert_ne!(back.child_pid().unwrap(), before, "a new process");
    let rec = k2_daemon::ptyd_host::read_record(&k2).expect("record");
    assert_eq!(rec.resumed, vec!["hs-ws".to_string()], "{rec:?}");
    assert_eq!(rec.phase, "failed", "{rec:?}");
    back.kill();

    assert_eq!(now.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
