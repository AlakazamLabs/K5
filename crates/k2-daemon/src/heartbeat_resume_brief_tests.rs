//! A Claude heartbeat's resume fire (`run_resume_and_fire`) with its
//! identity brief. The wakeup prompt stays the last argument, after the
//! brief, even when the preset's args hold a `--`; and the tab row's args
//! (`workspace_tab_sessions.args_json`) keep neither the prompt nor the
//! brief. The "claude" is the shell stub of `heartbeat_identity_tests`.

use super::*;
use crate::cell_identity::IDENTITY_BRIEF_MARKER;
use crate::heartbeat_identity_tests::{recorded, write_claude_stub, Reap, StubHome};
use k2_core::workspace::agent_resolve::{ResolvedAgentCommand, ResolvedAgentSource};

/// One resume fire of heartbeat `name` (preset args `preset`): the stub's
/// argv, the wakeup prompt it was given and the tab row's args.
fn fire(pid: &str, cwd: &str, agent: &str, name: &str, preset: &[&str]) -> (Vec<String>, String, Vec<String>, Reap) {
    let rel = format!(".k2/heartbeats/{name}/WAKEUP.md");
    let wakeup = Path::new(cwd).join(&rel);
    std::fs::create_dir_all(wakeup.parent().expect("dir")).expect("heartbeat dir");
    std::fs::write(&wakeup, "Check the queue.\n").expect("wakeup");
    let hb = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), pid, name, "daily", r#"{"time":"09:00"}"#, &rel, true)
            .expect("insert heartbeat");
        AgentHeartbeat::get_by_name(&conn, pid, name).expect("query").expect("row")
    };
    let stub = write_claude_stub();
    let key = format!("{pid}:hb:{name}");
    let reap = Reap(key.clone(), stub.parent().expect("dir").to_path_buf());
    let resolved = ResolvedAgentCommand {
        command: stub.to_string_lossy().into_owned(),
        args: preset.iter().map(|s| s.to_string()).collect(),
        preset_id: None,
        source: ResolvedAgentSource::FallbackClaude,
        danger_flags: None,
        env: None,
        readiness: None,
    };
    assert!(resolved.is_claude(), "the stub is claude by its name");
    let prompt = wake::compose_wake_delivery_from_path(&wakeup, name).expect("a wakeup").prompt;
    let out = run_resume_and_fire(cwd, pid, agent, &hb, &wakeup, "SAVED-SID", &resolved, None);
    assert_eq!(out["success"], true, "{out}");
    assert_eq!(out["branch"], "resume_and_fire", "{out}");
    let (argv, _) = recorded(&stub);
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, pid, &key).expect("query").expect("the run's tab row")
    };
    let stored: Vec<String> = serde_json::from_str(row.args_json.as_deref().expect("args_json")).expect("args_json is a list");
    (argv, prompt.trim().to_string(), stored, reap)
}

fn pos(argv: &[String], word: &str) -> usize {
    argv.iter().position(|a| a == word).unwrap_or_else(|| panic!("no {word}: {argv:?}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_heartbeats_resume_keeps_the_prompt_last_and_out_of_its_stored_args() {
    k2_core::db::init_for_tests();
    let home = crate::test_support::stub_home_dir("hb-resume-brief");
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("create stub HOME");
    let _home = StubHome { home: home.clone(), _home_var: k2_core::test_env::EnvVar::set("HOME", &home) };
    let pid = uuid::Uuid::new_v4().to_string();
    let agent = "hb-resume-ws";
    let cwd = home.join("ws").to_string_lossy().into_owned();
    std::fs::create_dir_all(&cwd).expect("workspace dir");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, path, name) VALUES (?1, ?2, ?3)", rusqlite::params![pid, cwd, agent])
            .expect("seed project");
    }

    for (name, preset) in [("plain", &["--dangerously-skip-permissions"][..]), ("dashed", &["--model", "opus", "--"][..])] {
        let (argv, prompt, stored, _reap) = fire(&pid, &cwd, agent, name, preset);
        // The prompt is last, after the brief; every flag is before a `--`.
        assert_eq!(argv.last(), Some(&prompt), "{name}: the wakeup is the last argument: {argv:?}");
        let brief_flag = pos(&argv, "--append-system-prompt");
        assert!(argv[brief_flag + 1].starts_with(IDENTITY_BRIEF_MARKER), "{name}: the brief follows its flag");
        assert!(argv[brief_flag + 1].contains("role:      canonical"), "{name}");
        assert_eq!(argv.iter().filter(|a| *a == &prompt).count(), 1, "{name}: once: {argv:?}");
        for flag in ["--dangerously-skip-permissions", "--print", "--resume"] {
            assert!(pos(&argv, flag) < brief_flag, "{name}: {flag} before the brief: {argv:?}");
        }
        assert_eq!(argv[pos(&argv, "--resume") + 1], "SAVED-SID", "{name}");
        if let Some(dd) = argv.iter().position(|a| a == "--") {
            assert!(brief_flag < dd, "{name}: the brief's flag before the `--`: {argv:?}");
            assert_eq!(dd, argv.len() - 2, "{name}: only the prompt after the `--`: {argv:?}");
        } else {
            assert_eq!(brief_flag, argv.len() - 3, "{name}: the brief, then the prompt: {argv:?}");
        }
        // The tab row keeps the resume, never the wakeup or the brief.
        let joined = stored.join("\n");
        assert!(!joined.contains(&prompt), "{name}: no wakeup in args_json: {stored:?}");
        assert!(!joined.contains(IDENTITY_BRIEF_MARKER), "{name}: no brief in args_json: {stored:?}");
        assert!(!stored.iter().any(|a| a == "--append-system-prompt"), "{name}: {stored:?}");
        assert_eq!(stored[pos(&stored, "--resume") + 1], "SAVED-SID", "{name}");
    }
}
