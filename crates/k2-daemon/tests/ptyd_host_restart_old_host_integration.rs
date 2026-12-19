//! A planned terminal host restart whose NEW host turns out to be the old
//! one: the old host looked gone (its connection lost, no lock file, so no
//! pid to wait on), but it still listens, and step 5 connects to it again
//! (debug knob `K2_PTYD_TEST_HOST_KEEPS_RUNNING=unseen`). The restart must
//! fail, and the main agent it ended must be back, on the only host there is:
//! a "failed" record keeps the next start from bringing it back.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`; kills only its own ptyd.
#![cfg(unix)]

use std::time::Duration;

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_agents_come_back_when_the_new_host_turns_out_to_be_the_old_one() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2ho-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    std::env::set_var("K2_PTYD_TEST_HOST_ORIGIN", "before_switch");
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("still-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();

    let ws = home.join("ho-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: stillbot\ntype: custom\nlaunch:\n  command: still-agent\n---\n# stillbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('ho-ws', ?1, 'ho-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    let ptyd = k2_core::terminal::ptyd::client::global();
    let pid = ptyd.ptyd_pid().expect("ptyd launched");
    let boot = ptyd.current_owner().expect("owner").boot_id.clone();

    // The host will keep running, unseen: no lock file to wait on, and the
    // connection to it lost, so the wait for it to go ends at once.
    std::env::set_var("K2_PTYD_TEST_HOST_KEEPS_RUNNING", "unseen");
    std::fs::remove_file(&ptyd.paths().lock).expect("remove the lock file");
    let before = v2_session_map::lookup_by_agent_name("ho-ws").expect("registered").child_pid().unwrap();
    let r = k2_daemon::ptyd_host::restart(Duration::ZERO);
    std::env::remove_var("K2_PTYD_TEST_HOST_KEEPS_RUNNING");
    let why = r.expect_err("a restart that got the old host again reported success");
    assert!(why.contains("the old terminal host answered again"), "it failed at step 5, not before: {why}");
    assert!(k2_core::terminal::ptyd::host_origin::pid_alive(pid), "the old host still runs");
    let now = ptyd.current_owner().expect("connected again");
    assert_eq!(now.boot_id, boot, "the same old host");
    // Its sessions ended, so its main agent is brought back on it.
    let back = v2_session_map::lookup_by_agent_name("ho-ws").expect("the main agent is back, not stranded");
    assert_ne!(back.child_pid().unwrap(), before, "a new process");
    let rec = k2_daemon::ptyd_host::read_record(&k2).expect("record");
    assert_eq!(rec.resumed, vec!["ho-ws".to_string()], "{rec:?}");
    assert_eq!(rec.phase, "failed", "nothing left for the next start: {rec:?}");
    assert!(!k2_core::terminal::ptyd::host_restarting(), "spawns may go on");
    back.kill();

    assert_eq!(now.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
