//! A plain daemon restart and a terminal host restart, in either order: the
//! second is refused with a word that says why, and nothing is cut. A host
//! restart under way refuses the daemon restart (409
//! `host_restart_running`); a daemon restart once accepted refuses a host
//! restart (`daemon_busy`), from its answer on, never only from its
//! shutdown.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`; kills only its own ptyd.
#![cfg(unix)]

use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_daemon_restart_and_a_host_restart_never_overlap_in_either_order() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hro-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("hro-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();
    // The daemon installs its runtime at boot; the restart's thread uses it.
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let ws = home.join("hro-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: hrobot\ntype: custom\nlaunch:\n  command: hro-agent\n---\n# hrobot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hro-ws', ?1, 'hro-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    let pid = || v2_session_map::lookup_by_agent_name("hro-ws").and_then(|s| s.child_pid());
    assert!(pid().is_some(), "the main agent runs");

    // A host restart under way: the daemon restart is refused.
    std::env::set_var("K2_PTYD_TEST_PAUSE_AT", "starting:3000");
    k2_daemon::ptyd_host::start(0, "owner".into()).expect("the host restart starts");
    let r = k2_daemon::ptyd_host::claim_daemon_restart().expect_err("refused while the host restart runs");
    assert!(r.status.starts_with("409") && r.body.contains("host_restart_running"), "{} {}", r.status, r.body);
    let t = Instant::now();
    let run = loop {
        if let Some(r) = k2_daemon::ptyd_host::last_run().filter(|r| r.finished_ms.is_some()) {
            break r;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the run never ended: {:?}", k2_daemon::ptyd_host::last_run());
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    std::env::remove_var("K2_PTYD_TEST_PAUSE_AT");
    assert_eq!(run.state, "done", "{run:?}");
    let back = pid().expect("the main agent is back");

    // The other order: a daemon restart accepted, its shutdown still to
    // come. A host restart is refused from that moment on.
    k2_daemon::ptyd_host::claim_daemon_restart().expect("the daemon restart is accepted");
    let e = k2_daemon::ptyd_host::start(0, "owner".into()).expect_err("refused once a daemon restart was accepted");
    assert_eq!(e, "daemon_busy");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(k2_daemon::ptyd_host::last_run().is_some_and(|r| r.finished_ms.is_some()), "no second run");
    assert_eq!(pid(), Some(back), "nothing was cut");

    let ptyd = k2_core::terminal::ptyd::client::global();
    let owner = ptyd.current_owner().expect("connected");
    assert_eq!(owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
