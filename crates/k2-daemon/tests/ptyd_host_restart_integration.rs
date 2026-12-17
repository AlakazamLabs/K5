//! 0.47.6: the planned terminal host restart (`k2_daemon::ptyd_host`).
//!
//! A real k2-ptyd hosts two main agents (canonical sessions) and a
//! heartbeat terminal. The detection is injected (debug builds:
//! `K2_PTYD_TEST_HOST_ORIGIN=before_switch`, as a Mac switched from K2
//! reports), then `restart` runs and the test asserts:
//! - the old ptyd is gone and a NEW ptyd (another pid and boot id) hosts
//!   agents, with a launch record naming this app and its boot id;
//! - each main agent is back under its workspace key, a new process whose
//!   parent is the new ptyd; the `claude` one was started with
//!   `--resume <its conversation>` (the conversation it had, on disk), the
//!   custom one keeps its pinned conversation id;
//! - the heartbeat terminal was ended and not started again;
//! - the detection then says nothing is needed (the facts: this app's
//!   launch record names the running ptyd).
//!
//! Needs the `k2-ptyd` binary: `K2_PTYD_BIN`, else the test builds it.
//! Temp `HOME`, every `K2_*` / `K2SO_*` var removed; it never touches the
//! real `~/.k2` or a running daemon's ptyd, and kills only its own ptyd.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::canonical_session::ensure_canonical_session;
use k2_daemon::v2_session_map;

fn ptyd_bin() -> PathBuf {
    k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd")
}

#[cfg(target_os = "macos")]
fn parent_pid(pid: i32) -> i32 {
    k2_core::mac_proc::bsd_info(pid).unwrap_or_else(|| panic!("ppid of {pid}: no bsd info")).ppid
}

#[cfg(not(target_os = "macos"))]
fn parent_pid(pid: i32) -> i32 {
    let out = std::process::Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or_else(|_| panic!("ppid of {pid}: {:?}", out))
}

fn alive(pid: i32) -> bool {
    k2_core::terminal::ptyd::host_origin::pid_alive(pid)
}

fn register_project(workspace_id: &str, root: &Path) -> PathBuf {
    let project = root.join(workspace_id);
    std::fs::create_dir_all(&project).unwrap();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled) VALUES (?1, ?2, ?3, 'custom', 1)",
        rusqlite::params![workspace_id, project.to_string_lossy().as_ref(), workspace_id],
    )
    .unwrap();
    project
}

/// AGENT.md; `launch` adds a launch block running that command.
fn write_agent_md(project: &Path, name: &str, launch: Option<&str>) {
    let dir = project.join(".k2so/agent");
    std::fs::create_dir_all(&dir).unwrap();
    let launch = launch.map(|c| format!("launch:\n  command: {c}\n")).unwrap_or_default();
    std::fs::write(dir.join("AGENT.md"), format!("---\nname: {name}\ntype: custom\n{launch}---\n# {name}\n")).unwrap();
}

fn session_for(key: &str) -> std::sync::Arc<k2_core::terminal::daemon_pty::DaemonPtySession> {
    let t = Instant::now();
    loop {
        if let Some(s) = v2_session_map::lookup_by_agent_name(key) {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "no live session registered under {key}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn saved_conversation(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::get(&conn, project_id).unwrap().and_then(|r| r.session_id)
}

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_planned_host_restart_brings_main_agents_back_under_a_fresh_host() {
    let bin = ptyd_bin();
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    let home = k2_core::test_env::short_tmp(format!("k2hr-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let k2 = k2_core::paths::home_in_use(&home);
    std::fs::create_dir_all(&k2).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_PTYD_BIN", &bin);
    std::env::set_var("K2SO_WAKE_HEADLESS_TEST_COMMAND", "custom-agent");
    // The detection a Mac switched from K2 gives (debug builds only).
    std::env::set_var("K2_PTYD_TEST_HOST_ORIGIN", "before_switch");
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    // `claude` is a shim that notes its words, then waits.
    let argv_log = home.join("claude-argv.log");
    // Its words, joined by spaces (the system prompt among them holds newlines).
    let _shim = k2_core::test_env::AgentShim::with_body(&format!("printf '%s\\n' \"$*\" >> '{}'\nexec cat", argv_log.display()));
    // The custom agent's program, a shim too (only shims run in tests).
    let custom_agent = _shim.dir().join("custom-agent");
    std::fs::write(&custom_agent, "#!/bin/sh\nexec cat\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&custom_agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    init_for_tests();
    v2_session_map::clear_for_tests();
    let ptyd = k2_core::terminal::ptyd::client::global();

    // Two main agents: a custom one (`cat`) and a claude one.
    let custom = register_project("hr-custom", &home);
    write_agent_md(&custom, "custombot", Some("custom-agent"));
    let claude = register_project("hr-claude", &home);
    write_agent_md(&claude, "claudebot", None);
    let custom_path = custom.to_string_lossy().into_owned();
    let claude_path = claude.to_string_lossy().into_owned();
    ensure_canonical_session(&custom_path).expect("custom main agent");
    ensure_canonical_session(&claude_path).expect("claude main agent");
    let c0 = session_for("hr-custom");
    let q0 = session_for("hr-claude");
    assert_eq!((c0.backend_name(), q0.backend_name()), ("ptyd", "ptyd"));
    // A heartbeat terminal: ended by the restart, never started again by it.
    k2_daemon::wake_headless::spawn_wake_headless("custombot", &custom_path, "hb prompt", Some("hrhb")).expect("heartbeat spawn");
    let h0 = session_for("hr-custom:hb:hrhb");
    assert_eq!(h0.backend_name(), "ptyd");

    let old_ptyd = ptyd.ptyd_pid().expect("ptyd launched");
    let old_boot = ptyd.current_owner().expect("owner").boot_id.clone();
    let (c0_pid, q0_pid, h0_pid) = (c0.child_pid().unwrap(), q0.child_pid().unwrap(), h0.child_pid().unwrap());
    for p in [c0_pid, q0_pid, h0_pid] {
        assert_eq!(parent_pid(p), old_ptyd);
    }

    // The claude conversation is on disk (it ran), so it must be resumed.
    let conv = wait_for("claude's pinned conversation", Duration::from_secs(5), || saved_conversation("hr-claude"));
    let first = wait_for("the claude shim's words", Duration::from_secs(10), || std::fs::read_to_string(&argv_log).ok().filter(|s| !s.is_empty()));
    assert!(first.contains(&format!("--session-id {conv}")), "the first spawn names the conversation {conv}: {first}");
    assert!(!first.contains("--resume"), "{first}");
    let hash = k2_core::chat_history::claude_project_hash(k2_core::chat_history::resolve_root_project_path(&claude_path));
    let transcripts = home.join(".claude").join("projects").join(hash);
    std::fs::create_dir_all(&transcripts).unwrap();
    std::fs::write(transcripts.join(format!("{conv}.jsonl")), b"{\"cwd\":\"/x\"}\n").unwrap();
    let custom_conv = saved_conversation("hr-custom");

    // Detection (injected), then the restart.
    let d = k2_daemon::ptyd_host::detection();
    assert!(d.needed, "{d:?}");
    assert_eq!(d.origin, "before_switch");
    assert_eq!(d.ptyd_pid, Some(old_ptyd));
    k2_daemon::ptyd_host::restart(Duration::ZERO).expect("the restart");

    // The old host and every session it held are gone.
    wait_for("the old ptyd to exit", Duration::from_secs(10), || (!alive(old_ptyd)).then_some(()));
    for p in [c0_pid, q0_pid, h0_pid] {
        wait_for(&format!("old session pid {p} to end"), Duration::from_secs(10), || (!alive(p)).then_some(()));
    }
    // A new host, launched by this process, with its launch record.
    let new_ptyd = ptyd.ptyd_pid().expect("a new ptyd");
    assert_ne!(new_ptyd, old_ptyd);
    assert!(alive(new_ptyd));
    let owner = ptyd.current_owner().expect("connected to the new ptyd");
    assert_ne!(owner.boot_id, old_boot, "another ptyd instance");
    let rec = k2_core::terminal::ptyd::host_origin::read_launch_record(&k2).expect("launch record");
    assert_eq!(rec.boot_id, owner.boot_id);
    assert_eq!(rec.app_id, k2_core::brand::ids::DAEMON);
    assert_eq!(rec.pid as u32, std::process::id());

    // Both main agents are back, under the new host; the heartbeat isn't.
    let c1 = session_for("hr-custom");
    let q1 = session_for("hr-claude");
    for (s, was) in [(&c1, c0_pid), (&q1, q0_pid)] {
        assert_eq!(s.backend_name(), "ptyd");
        let pid = s.child_pid().unwrap();
        assert_ne!(pid, was, "a new process");
        assert_eq!(parent_pid(pid), new_ptyd, "its parent is the new host");
    }
    assert!(v2_session_map::lookup_by_agent_name("hr-custom:hb:hrhb").is_none(), "the heartbeat waits for its next fire");
    let words = wait_for("the resumed claude's words", Duration::from_secs(10), || {
        std::fs::read_to_string(&argv_log).ok().filter(|log| log.contains("--resume"))
    });
    assert!(words.contains(&format!("--resume {conv}")), "claude resumed its conversation {conv}: {words}");
    assert_eq!(saved_conversation("hr-custom"), custom_conv, "the custom agent keeps its pinned conversation");

    // The report and the detection after.
    let run = k2_daemon::ptyd_host::last_run();
    assert!(run.is_none() || run.as_ref().is_some_and(|r| r.state != "failed"), "{run:?}");
    let after = k2_core::terminal::ptyd::host_origin::gather(&k2, ptyd.ptyd_pid(), Some(owner.boot_id.clone()));
    assert_eq!(k2_core::terminal::ptyd::host_origin::classify(&after), k2_core::terminal::ptyd::host_origin::HostOrigin::Same);
    assert!(!k2_daemon::ptyd_host::detection().needed);

    c1.kill();
    q1.kill();
    assert_eq!(owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true }).expect("shutdown"), k2_ptyd::proto::Reply::Ok);
    let _ = std::fs::remove_dir_all(&home);
}
