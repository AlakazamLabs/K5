//! 0.47.6 (review round 2, P0): a planned host restart started the way the
//! route starts it (`ptyd_host::start`, its own std thread), with the
//! daemon's runtime installed (`rt::install`) as the daemon does at boot.
//! The restart brings a main agent back, and that spawn needs the Tokio
//! runtime (the cell socket's listener, the exit observer): a thread that
//! doesn't enter it panics "there is no reactor running" and the run fails.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`; kills only its own ptyd.
#![cfg(unix)]

use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_started_like_the_route_brings_the_main_agent_back() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hst-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("hst-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();
    // The daemon installs its runtime at boot; the restart's thread uses it.
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let ws = home.join("hst-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: hstbot\ntype: custom\nlaunch:\n  command: hst-agent\n---\n# hstbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hst-ws', ?1, 'hst-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    let before = v2_session_map::lookup_by_agent_name("hst-ws").expect("registered").child_pid().unwrap();
    let ptyd = k2_core::terminal::ptyd::client::global();
    let old_ptyd = ptyd.ptyd_pid().expect("ptyd launched");

    k2_daemon::ptyd_host::start(0, "owner".into()).expect("started");
    let t = Instant::now();
    let run = loop {
        if let Some(r) = k2_daemon::ptyd_host::last_run().filter(|r| r.finished_ms.is_some()) {
            break r;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the run never ended: {:?}", k2_daemon::ptyd_host::last_run());
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(run.state, "done", "{run:?}");
    assert_eq!(run.resumed, vec!["hst-ws".to_string()], "{run:?}");
    let after = v2_session_map::lookup_by_agent_name("hst-ws").expect("the main agent is back").child_pid().unwrap();
    assert_ne!(after, before);
    let new_ptyd = ptyd.ptyd_pid().expect("a new ptyd");
    assert_ne!(new_ptyd, old_ptyd);

    let owner = ptyd.current_owner().expect("connected");
    assert_eq!(owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
