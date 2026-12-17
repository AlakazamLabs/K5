//! 0.47.6 (review round 2, P0): the boot sweep (`ptyd_host::boot_sweep`)
//! runs on the watch's plain std thread, with the daemon's runtime
//! installed (`rt::install`). A record left unfinished by a daemon that died
//! mid-restart lists a main agent; the sweep brings it back and finishes the
//! record. Without entering the runtime the spawn panics ("there is no
//! reactor running") and the thread dies with the record unfinished.
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`; kills only its own ptyd.
#![cfg(unix)]

use k2_core::db::init_for_tests;
use k2_daemon::ptyd_host::{read_record, write_record, Record};
use k2_daemon::v2_session_map;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_boot_sweep_brings_main_agents_back_on_a_plain_thread() {
    let bin = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hbs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    let shim = k2_core::test_env::AgentShim::install();
    let agent = shim.dir().join("hbs-agent");
    std::fs::write(&agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    init_for_tests();
    v2_session_map::clear_for_tests();
    k2_daemon::rt::install(tokio::runtime::Handle::current());

    let ws = home.join("hbs-ws");
    std::fs::create_dir_all(ws.join(".k2so/agent")).unwrap();
    std::fs::write(ws.join(".k2so/agent/AGENT.md"), "---\nname: hbsbot\ntype: custom\nlaunch:\n  command: hbs-agent\n---\n# hbsbot\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES ('hbs-ws', ?1, 'hbs-ws', 'custom', 1)",
            rusqlite::params![ws.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let rec = Record { phase: "starting".into(), started_ms: now, updated_ms: now, resume: vec!["hbs-ws".into()], ..Record::default() };
    write_record(&k2, &rec).unwrap();

    // The watch's thread: plain std, no runtime of its own.
    let joined = std::thread::spawn(k2_daemon::ptyd_host::boot_sweep).join();
    assert!(joined.is_ok(), "the boot sweep's thread panicked");
    let s = v2_session_map::lookup_by_agent_name("hbs-ws").expect("the main agent is back");
    let after = read_record(&k2).expect("record");
    assert_eq!(after.phase, "done", "{after:?}");
    assert_eq!(after.resumed, vec!["hbs-ws".to_string()]);

    s.kill();
    if let Some(owner) = k2_core::terminal::ptyd::client::global().current_owner() {
        let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
    }
    drop(shim);
    let _ = std::fs::remove_dir_all(&home);
}
