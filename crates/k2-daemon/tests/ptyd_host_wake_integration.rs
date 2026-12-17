//! 0.47.6 (second review P1): a wake of a workspace while a host restart brings its
//! main agent back. The restart lets spawns go once the new host is ready,
//! before step 6; a wake then (holding the workspace's spawn lock) must not
//! wait on the restart's gate while the restart waits on that lock. The
//! restart is held at step 6 (debug knob `K2_PTYD_TEST_PAUSE_AT`), the wake
//! runs then and returns at once, and the restart finishes with the agent
//! the wake started (reused).
#![cfg(unix)]

use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_while_main_agents_come_back_neither_waits_on_the_other() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hwk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("hwk-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();
    // The daemon installs its runtime at boot; the restart's thread uses it.
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let ws = home.join("hwk-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: hwkbot\ntype: custom\nlaunch:\n  command: hwk-agent\n---\n# hwkbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hwk-ws', ?1, 'hwk-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    assert!(k2_core::terminal::ptyd::client::global().ptyd_pid().is_some(), "ptyd launched");

    std::env::set_var("K2_PTYD_TEST_PAUSE_AT", "resuming:4000");
    k2_daemon::ptyd_host::start(0, "owner".into()).expect("started");
    let t = Instant::now();
    while !(k2_daemon::ptyd_host::last_run().is_some_and(|r| r.state == "resuming") && !k2_core::terminal::ptyd::host_restarting()) {
        assert!(t.elapsed() < Duration::from_secs(60), "never reached step 6 with spawns let go: {:?}", k2_daemon::ptyd_host::last_run());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let path = ws.to_string_lossy().into_owned();
    let rt = tokio::runtime::Handle::current();
    let woke = std::thread::spawn(move || {
        let _rt = rt.enter();
        let t = Instant::now();
        let r = ensure_canonical_session(&path);
        (r.map(|o| o.session_id), t.elapsed())
    })
    .join()
    .expect("the wake's thread");
    assert!(woke.0.is_ok(), "the wake: {:?}", woke.0);
    assert!(woke.1 < Duration::from_secs(15), "the wake waited {:?} on the restart", woke.1);
    let t = Instant::now();
    let run = loop {
        if let Some(r) = k2_daemon::ptyd_host::last_run().filter(|r| r.finished_ms.is_some()) {
            break r;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the run never ended: {:?}", k2_daemon::ptyd_host::last_run());
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(run.state, "done", "{run:?}");
    assert_eq!(run.resumed, vec!["hwk-ws".to_string()], "{run:?}");
    let s = v2_session_map::lookup_by_agent_name("hwk-ws").expect("one main agent");
    assert_eq!(s.session_id.to_string(), woke.0.unwrap(), "the restart reused the agent the wake started");
    s.kill();
    let owner = k2_core::terminal::ptyd::client::global().current_owner().expect("connected");
    let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
