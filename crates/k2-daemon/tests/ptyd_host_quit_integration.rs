//! 0.47.6 (review round 2 P1-1, second review P1): a quit in the middle of a host
//! restart. The restart has ended the old host and is held before starting
//! the new one (debug knob `K2_PTYD_TEST_PAUSE_AT=starting`); then the
//! daemon quits for real (`daemon_stop::request_quit`, then
//! `daemon_stop::on_shutdown`, with no ptyd owner left). The restart must
//! stop there: no new host, no agent after the quit, the run failed, and the
//! record finished so the next start (its boot sweep) brings nothing back.
#![cfg(unix)]

use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quit_mid_restart_starts_no_host_or_agent_and_nothing_comes_back() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hqt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("hqt-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();
    // The daemon installs its runtime at boot; the restart's thread uses it.
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let ws = home.join("hqt-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: hqtbot\ntype: custom\nlaunch:\n  command: hqt-agent\n---\n# hqtbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hqt-ws', ?1, 'hqt-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    ensure_canonical_session(&ws.to_string_lossy()).expect("main agent");
    let ptyd = k2_core::terminal::ptyd::client::global();
    let old_ptyd = ptyd.ptyd_pid().expect("ptyd launched");

    std::env::set_var("K2_PTYD_TEST_PAUSE_AT", "starting:30000");
    k2_daemon::ptyd_host::start(0, "owner".into()).expect("started");
    let t = Instant::now();
    while !k2_daemon::ptyd_host::read_record(&k2).is_some_and(|r| r.phase == "starting") {
        assert!(t.elapsed() < Duration::from_secs(60), "never reached the new host's start: {:?}", k2_daemon::ptyd_host::last_run());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!k2_core::terminal::ptyd::host_origin::pid_alive(old_ptyd), "the old host is gone");

    // The quit, for real: `POST /cli/daemon/stop` asks for it, then the
    // daemon's shutdown runs (`on_shutdown`, EndAgents). No ptyd owner is
    // left at this point (the old host is gone, no new one started).
    let quit_at = Instant::now();
    k2_daemon::daemon_stop::request_quit();
    k2_daemon::daemon_stop::on_shutdown();
    let run = k2_daemon::ptyd_host::last_run().expect("a run");
    assert!(run.finished_ms.is_some(), "the restart stopped within the quit's wait: {run:?}");
    assert!(quit_at.elapsed() < Duration::from_secs(5), "{:?}", quit_at.elapsed());
    assert_eq!(run.state, "failed", "{run:?}");
    assert!(run.resumed.is_empty(), "{run:?}");

    // Nothing after the quit: no new host, no agent.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ptyd = k2_core::terminal::ptyd::client::global();
    assert!(ptyd.current_owner().is_none(), "no new host after the quit");
    assert!(ptyd.ptyd_pid().map_or(true, |p| !k2_core::terminal::ptyd::host_origin::pid_alive(p)), "no ptyd runs");
    assert!(v2_session_map::lookup_by_agent_name("hqt-ws").is_none(), "no agent after the quit");
    let rec = k2_daemon::ptyd_host::read_record(&k2).expect("record");
    assert_eq!(rec.phase, "failed", "a quit finishes the record: {rec:?}");
    assert!(!rec.unfinished());

    // The next start's boot sweep (a new daemon: not leaving) brings
    // nothing back.
    k2_daemon::ptyd_host::reset_leaving_for_tests();
    std::thread::spawn(k2_daemon::ptyd_host::boot_sweep).join().expect("sweep");
    assert!(v2_session_map::lookup_by_agent_name("hqt-ws").is_none(), "the boot sweep honoured the quit");
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
