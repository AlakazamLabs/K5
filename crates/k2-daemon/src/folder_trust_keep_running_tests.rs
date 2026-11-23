//! Sessions that were running before this daemon started, in a folder the
//! previous daemon trusted and a stricter rule now holds (a product
//! update, a server move or a Mac switch): the watcher's first look holds
//! the folder but leaves those sessions running until the owner decides.
//! Everything else about a held folder stays: no new start, "Don't trust"
//! and a change seen while running stop them, sessions this daemon started
//! stop, and a folder that wasn't trusted before stops as before.

use super::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use k2_core::cli_folder_trust::gate::{self, Door, Outcome};
use k2_core::terminal::DaemonPtySession;

struct Env {
    home: PathBuf,
    _t: k2_core::test_env::TempHome,
}

fn env() -> Env {
    let t = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    install();
    let home = dunce::canonicalize(t.path()).unwrap();
    Env { home, _t: t }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .args(["-c", "user.email=k2@test", "-c", "user.name=k2", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("run git")
        .success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

fn register(path: &Path) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name) VALUES (?1, ?2, ?3)",
        rusqlite::params![id, s(path), format!("ftk-{}", &id[..8])],
    )
    .unwrap();
    id
}

fn row(scope: &str) -> Option<gate::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    gate::load_row(&conn, scope).expect("read the folder_trust row")
}

/// A git workspace that is clean under every rule (`.claude/` ignored).
fn clean_repo(home: &Path, name: &str) -> PathBuf {
    let ws = home.join(name);
    std::fs::create_dir_all(&ws).unwrap();
    let ws = dunce::canonicalize(&ws).unwrap();
    git(&ws, &["init", "-q"]);
    std::fs::write(ws.join(".gitignore"), ".claude/\n").unwrap();
    git(&ws, &["add", ".gitignore"]);
    git(&ws, &["commit", "-q", "-m", "init"]);
    ws
}

/// A workspace the previous daemon trusted as clean: K2's grants on, no
/// decision (what the boot sweep of the older rule leaves).
fn trusted_before(home: &Path, name: &str) -> PathBuf {
    let ws = clean_repo(home, name);
    match gate::ensure(&s(&ws), Door::Sweep, &Actor::by("sweep"), None) {
        Outcome::Granted { clean: true, .. } => {}
        other => panic!("fixture: a clean folder is granted, got {other:?}"),
    }
    let r = row(&s(&ws)).expect("fixture: a row for the granted folder");
    assert!(r.k2_granted, "fixture: K2's grants are on");
    assert_eq!(r.decision, None, "fixture: no person's decision");
    ws
}

/// What the stricter rule holds and the older one didn't: a worktree
/// copied from another computer (its `.git` points at a path that isn't
/// here, so its index can't be read and its local settings count as
/// committed) with MCP approvals in `.claude/settings.local.json`.
fn add_copied_worktree(ws: &Path, servers: &str) {
    let wt = ws.join(".claude/worktrees/agent-copied");
    std::fs::create_dir_all(wt.join(".claude")).unwrap();
    std::fs::write(wt.join(".git"), "gitdir: /nonexistent/elsewhere/.git/worktrees/agent-copied\n").unwrap();
    std::fs::write(wt.join(".claude/settings.local.json"), format!(r#"{{"enabledMcpjsonServers":[{servers}]}}"#)).unwrap();
}

/// The boot sweep of this daemon (the stricter rule): held, K2's grants off.
fn sweep_holds(ws: &Path) {
    let eval = gate::evaluate(&s(ws)).expect("evaluate");
    assert!(eval.findings.iter().any(|f| f.what == "enabledMcpjsonServers"), "fixture: the copied worktree's approvals are a finding: {:?}", eval.findings);
    match gate::ensure(&s(ws), Door::Sweep, &Actor::by("sweep"), None) {
        Outcome::Held(_) => {}
        other => panic!("the sweep holds the folder, got {other:?}"),
    }
    let r = row(&s(ws)).expect("the row stays");
    assert!(!r.k2_granted, "grants come off on hold");
    assert_eq!(r.decision, None, "nothing is decided for the owner");
}

/// A live gated session in `cwd` under a fresh key (a harmless `cat`).
fn live(cwd: &Path, tag: &str) -> (String, Arc<DaemonPtySession>) {
    let key = format!("tab-ftk-{tag}-{}", uuid::Uuid::new_v4().simple());
    let session = DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: k2_core::session::SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
        pane: None,
    })
    .expect("spawn a live session");
    assert!(session_is_gated(&key, session.program.as_deref(), &session.args), "fixture: the session is gated");
    crate::v2_session_map::register(key.clone(), session.clone());
    (key, session)
}

fn running(key: &str) -> bool {
    crate::v2_session_map::lookup_by_agent_name(key).is_some_and(|s| s.is_child_alive())
}

fn end(sessions: &[&(String, Arc<DaemonPtySession>)]) {
    for (key, s) in sessions {
        crate::v2_session_map::unregister(key);
        s.kill();
    }
}

/// The fault: an adopted session in a folder the previous daemon trusted
/// and this one holds is not stopped at the watcher's first look; one this
/// daemon started there is; the folder stays held (new starts and
/// heartbeats refused, status and card say what keeps running); a risky
/// change seen while it runs then stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_session_keeps_running_in_a_folder_held_at_boot() {
    let e = env();
    let ws = trusted_before(&e.home, "kept");
    let pid = register(&ws);
    assert!(gate::remember_trust_at_boot() >= 1, "the boot note reads the previous daemon's trust");
    assert!(gate::trusted_at_boot(&s(&ws)));
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);

    let adopted = live(&ws, "adopted");
    mark_adopted_for_tests(&adopted.0);
    let started_here = live(&ws, "new");
    assert_eq!(running_before_boot_in(&s(&ws)), 1);

    let fp = crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(fp.is_some(), "risky: a fingerprint");
    assert!(running(&adopted.0), "the adopted session is not stopped at the first look");
    assert!(crate::v2_session_map::lookup_by_agent_name(&started_here.0).is_none(), "a session this daemon started there is stopped");

    // Held all the same, with nothing decided for the owner.
    let st = gate::status(&s(&ws)).unwrap();
    assert!(st.state == "pending" || st.state == "undecided", "{}", st.state);
    assert_eq!(st.decision, None);
    assert!(st.trusted_by.is_empty(), "no grant: {:?}", st.trusted_by);
    let r = gate_spawn(Some("claude"), &[], &HashMap::new(), &s(&ws), None, Some(&pid), "test").expect_err("a new start there is refused");
    assert_eq!(r.error, gate::PENDING);
    assert!(heartbeat_hold_for(&s(&ws), &pid, "claude").is_some(), "heartbeats are held");

    // The status and the card say what keeps running.
    assert_eq!(kept_running_in(&s(&ws)), 1);
    let v = status_json(&pid, &st);
    assert_eq!(v["kept_running"], 1, "{v}");
    let eval = gate::evaluate(&s(&ws)).unwrap();
    let words = card_prompt("An agent", &eval, &Actor { kept_running: 2, tool: Some("claude".into()), ..Default::default() }, &[]);
    assert!(words.contains("2 sessions that were running there before") && words.contains("Don't trust stops them"), "{words}");

    // The same fingerprint again: still running.
    assert_eq!(crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid)), fp);
    assert!(running(&adopted.0));

    // A risky change seen while it runs stops it (A-M1 unchanged).
    add_copied_worktree(&ws, r#""k2","other""#);
    let now = crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid));
    assert_ne!(now, fp);
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none(), "a change seen while running stops the adopted session");
    assert_eq!(kept_running_in(&s(&ws)), 0);
    end(&[&adopted, &started_here]);
}

/// "Don't trust" stops the adopted session too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dont_trust_stops_an_adopted_session() {
    let e = env();
    let ws = trusted_before(&e.home, "kept-deny");
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);
    let adopted = live(&ws, "adopted-deny");
    mark_adopted_for_tests(&adopted.0);
    crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(running(&adopted.0), "kept at the first look");

    let d = gate::decide(&s(&ws), Decision::Deny, "owner", None).expect("the owner decides");
    assert_eq!(after_decision(&d.scope, Decision::Deny, d.granted), 1, "Don't trust stops it");
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none());
    assert!(!gate::trusted_at_boot(&s(&ws)), "the owner's decision replaces the boot note");
    end(&[&adopted]);
}

/// A folder the previous daemon had NOT trusted: the adopted session
/// stops at the first look, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_adopted_session_stops_where_the_folder_was_not_trusted_before() {
    let e = env();
    let ws = clean_repo(&e.home, "not-trusted-before");
    let pid = register(&ws);
    add_copied_worktree(&ws, r#""k2""#);
    assert!(row(&s(&ws)).is_none(), "fixture: no trust recorded before");
    gate::remember_trust_at_boot();
    assert!(!gate::trusted_at_boot(&s(&ws)));
    let adopted = live(&ws, "adopted-untrusted");
    mark_adopted_for_tests(&adopted.0);
    assert_eq!(running_before_boot_in(&s(&ws)), 0);
    crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert!(crate::v2_session_map::lookup_by_agent_name(&adopted.0).is_none(), "stopped as before");
    end(&[&adopted]);
}

/// A session started after boot in a trusted folder that then becomes
/// risky while the watcher follows it is stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_started_after_boot_stops_when_its_folder_becomes_held() {
    let e = env();
    let ws = trusted_before(&e.home, "becomes-held");
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    let started_here = live(&ws, "after-boot");
    let fp = crate::folder_trust_watch::recheck_path(&ws, None, Some(&pid));
    assert_eq!(fp, None, "clean: no fingerprint");
    assert!(running(&started_here.0), "a clean folder keeps it");
    add_copied_worktree(&ws, r#""k2""#);
    crate::folder_trust_watch::recheck_path(&ws, Some(&fp), Some(&pid));
    assert!(crate::v2_session_map::lookup_by_agent_name(&started_here.0).is_none(), "stopped when the folder became held");
    end(&[&started_here]);
}

/// The status's line agrees with its count.
#[test]
fn the_kept_running_note_agrees_with_its_count() {
    let p = k2_core::brand::PRODUCT_NAME;
    assert_eq!(
        kept_running_note(1),
        format!("1 session that was running before {p} started keeps running here until you decide; Don't trust stops it.")
    );
    assert_eq!(
        kept_running_note(2),
        format!("2 sessions that were running before {p} started keep running here until you decide; Don't trust stops them.")
    );
}

/// A live gated session (`/bin/cat`) in `cwd` registered under `key`.
fn live_under(cwd: &Path, key: &str) -> (String, Arc<DaemonPtySession>) {
    let session = DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: k2_core::session::SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
        pane: None,
    })
    .expect("spawn a live session");
    crate::v2_session_map::register(key.to_string(), session.clone());
    (key.to_string(), session)
}

/// A held folder (trusted by the previous daemon, held by this one's
/// sweep) with the workspace's own agent running under its canonical key
/// since before this daemon started.
fn held_with_kept_agent(home: &Path, name: &str) -> (PathBuf, String, (String, Arc<DaemonPtySession>)) {
    let ws = trusted_before(home, name);
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);
    let kept = live_under(&ws, &crate::canonical_session::canonical_key_for(&pid));
    mark_adopted_for_tests(&kept.0);
    (ws, pid, kept)
}

fn launch(ws: &Path, pid: &str, command: &str, canonical_key: Option<String>) -> crate::spawn::SpawnWorkspaceSessionRequest {
    crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: format!("ftk-{}", &pid[..8]),
        project_id: Some(pid.to_string()),
        cwd: s(ws),
        command: Some(command.to_string()),
        args: Some(Vec::new()),
        cols: 80,
        rows: 24,
        canonical_key,
        ..Default::default()
    }
}

/// The find-or-spawn door (`workspace launch`, the pinned chat, a wake):
/// the kept agent is attached to, never stopped; a new start there is
/// refused, and so is a start that would replace it (another program, a
/// forced restart), with the agent still running. A session this daemon
/// started under the same key in a held folder is stopped as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_attaches_to_a_kept_session_and_refuses_only_a_new_start() {
    let e = env();
    let (ws, pid, kept) = held_with_kept_agent(&e.home, "launch-kept");

    let out = crate::spawn::spawn_agent_session_v2_blocking(launch(&ws, &pid, "cat", None)).expect("the kept agent is reused");
    assert!(out.reused, "attached, not started");
    assert_eq!(out.session_id, kept.1.session_id, "the same session");
    assert!(running(&kept.0), "the kept agent keeps running");

    let new_key = format!("tab-ftk-launch-new-{}", uuid::Uuid::new_v4().simple());
    let err = crate::spawn::spawn_agent_session_v2_blocking(launch(&ws, &pid, "cat", Some(new_key.clone()))).expect_err("a new start there is refused");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&new_key).is_none(), "nothing new started");

    let err = crate::spawn::spawn_agent_session_v2_blocking(launch(&ws, &pid, "claude", None)).expect_err("another program in its place is refused");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(running(&kept.0), "the kept agent is not stopped for a start the folder refuses");
    let err = crate::spawn::spawn_agent_session_v2_with(launch(&ws, &pid, "cat", None), crate::spawn::SpawnOpts { replace: true, ..Default::default() })
        .expect_err("a forced restart is refused");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(running(&kept.0), "the kept agent is not stopped for a forced restart the folder refuses");

    // "Don't trust" stops it, and nothing reuses it after.
    let d = gate::decide(&s(&ws), Decision::Deny, "owner", None).expect("the owner decides");
    after_decision(&d.scope, Decision::Deny, d.granted);
    assert!(crate::v2_session_map::lookup_by_agent_name(&kept.0).is_none(), "Don't trust stops it");
    end(&[&kept]);

    // A session this daemon started under the canonical key of a held
    // folder is not reused: stopped, the start refused (as in 0.47.6).
    let (ws2, pid2, _) = {
        let ws2 = trusted_before(&e.home, "launch-started-here");
        let pid2 = register(&ws2);
        gate::remember_trust_at_boot();
        add_copied_worktree(&ws2, r#""k2""#);
        sweep_holds(&ws2);
        (ws2, pid2, ())
    };
    let here = live_under(&ws2, &crate::canonical_session::canonical_key_for(&pid2));
    let err = crate::spawn::spawn_agent_session_v2_blocking(launch(&ws2, &pid2, "cat", None)).expect_err("refused");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&here.0).is_none(), "a session started here is stopped");
    end(&[&here]);
}

/// The desktop app's agent tab: `/cli/sessions/v2/spawn` with the
/// workspace's canonical key, its folder, the preset's command and no
/// attach_only. It attaches to the kept agent; asking for another program
/// there is refused and the agent keeps running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_apps_agent_tab_attaches_to_a_kept_session() {
    let e = env();
    let (ws, pid, kept) = held_with_kept_agent(&e.home, "tab-kept");
    let open = |command: &str| {
        let body = serde_json::json!({
            "agent_name": pid,
            "cwd": s(&ws),
            "command": command,
            "args": [],
            "cols": 120,
            "rows": 40,
            "label": "Agent",
            "label_locked": true,
        });
        crate::v2_spawn::handle_v2_spawn_person(body.to_string().as_bytes(), true, true)
    };
    let r = open("cat");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["reused"], true, "{v}");
    assert_eq!(v["sessionId"].as_str(), Some(kept.1.session_id.to_string().as_str()), "{v}");
    assert!(running(&kept.0), "the kept agent keeps running");

    let r = open("claude");
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains(gate::PENDING), "{}", r.body);
    assert!(running(&kept.0), "the kept agent is not stopped for a start the folder refuses");
    end(&[&kept]);
}

/// The status names each finding's file and rule, never the setting's
/// value (here an MCP server's name).
#[test]
fn the_status_names_the_file_and_rule_never_the_value() {
    let e = env();
    let ws = clean_repo(&e.home, "status-values");
    let pid = register(&ws);
    add_copied_worktree(&ws, r#""k2-private-server-name""#);
    let st = gate::status(&s(&ws)).unwrap();
    assert!(
        st.findings.iter().any(|f| f.detail.contains("k2-private-server-name")),
        "fixture: the scan's own finding carries the value: {:?}",
        st.findings
    );
    let v = status_json(&pid, &st);
    assert!(!v.to_string().contains("k2-private-server-name"), "{v}");
    let findings = v["findings"].as_array().expect("findings");
    assert!(!findings.is_empty(), "{v}");
    for f in findings {
        assert!(f["file"].as_str().is_some_and(|x| x.ends_with(".claude/settings.local.json")), "{f}");
        assert_eq!(f["detail"], f["what"], "{f}");
    }
}

/// A spawn door's refusal names each finding's file and rule, never the
/// setting's value: the 409 body (findings and message) and the
/// find-or-spawn error text alike. The card shows the owner what runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spawn_refusal_names_the_file_and_rule_never_the_value() {
    let e = env();
    let ws = clean_repo(&e.home, "refusal-values");
    let pid = register(&ws);
    add_copied_worktree(&ws, r#""k2-private-server-name""#);
    let no_value = |what: &str, text: &str| {
        assert!(!text.contains("k2-private-server-name"), "{what} names the value: {text}");
        assert!(text.contains(".claude/settings.local.json (enabledMcpjsonServers)"), "{what} names the file and rule: {text}");
    };

    // The app's tab door.
    let tab = format!("tab-ftv-{}", uuid::Uuid::new_v4().simple());
    let body = serde_json::json!({ "agent_name": tab, "cwd": s(&ws), "command": "cat", "args": [] });
    let r = crate::v2_spawn::handle_v2_spawn_person(body.to_string().as_bytes(), true, true);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    no_value("the 409 body", &r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    let findings = v["findings"].as_array().expect("findings");
    assert!(!findings.is_empty(), "{v}");
    for f in findings {
        assert_eq!(f["detail"], f["what"], "{f}");
    }

    // The find-or-spawn door, and the 409 a route makes of its error.
    let err = crate::spawn::spawn_agent_session_v2_blocking(launch(&ws, &pid, "cat", Some(format!("tab-ftv2-{}", uuid::Uuid::new_v4().simple()))))
        .expect_err("held");
    no_value("the error text", &err);
    let r = crate::folder_trust::spawn_failed_response(&err);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    no_value("the route's 409", &r.body);
}

/// The workspace's preset is the login shell with no arguments or env (a
/// start from it is still gated, P1-4).
fn plain_shell_preset_for(pid: &str) -> String {
    let login = k2_core::terminal::detect_shell();
    let shell = Path::new(&login).file_name().and_then(|n| n.to_str()).expect("the login shell's name").to_string();
    let preset_id = format!("ftk-shell-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let preset = serde_json::json!({ "id": preset_id, "label": "Plain shell preset", "command": shell });
    let r = crate::db_routes::dispatch_preset_write("/cli/presets/create", preset.to_string().as_bytes(), Some("owner"));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET default_agent = ?1 WHERE id = ?2", rusqlite::params![preset_id, pid]).expect("pick the preset");
    shell
}

/// A start that would replace a kept session with the workspace's preset
/// (another program, a forced restart of the main chat) is judged as that
/// start's own gate judges it: a preset's plain shell is gated, so the
/// folder refuses it and the kept session keeps running. The find-or-spawn
/// door, the main chat's force-restart and the app's main chat alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preset_start_in_place_of_a_kept_session_is_judged_as_gated() {
    let e = env();
    let (ws, pid, kept) = held_with_kept_agent(&e.home, "replace-preset");
    let shell = plain_shell_preset_for(&pid);

    let mut req = launch(&ws, &pid, &shell, None);
    req.env_owner_set = true;
    let err = crate::spawn::spawn_agent_session_v2_blocking(req).expect_err("the preset's start is refused here");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(running(&kept.0), "find-or-spawn: the kept session keeps running");

    let err = crate::pinned_chat::ensure_pinned_chat(&s(&ws), true, false).expect_err("a forced restart on the preset is refused here");
    assert!(err.contains(gate::PENDING), "{err}");
    assert!(running(&kept.0), "the main chat's force-restart: the kept session keeps running");

    let body = serde_json::json!({ "agent_name": pid, "cwd": s(&ws), "cols": 80, "rows": 24 });
    let r = crate::v2_spawn::handle_v2_spawn_person(body.to_string().as_bytes(), true, true);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains(gate::PENDING), "{}", r.body);
    assert!(running(&kept.0), "the app's main chat: the kept session keeps running");
    end(&[&kept]);
}

/// A sidecar refresh of a kept session in its held folder: the restart is
/// refused there, and the kept session keeps running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refresh_of_a_kept_session_is_refused_and_it_keeps_running() {
    let e = env();
    let ws = trusted_before(&e.home, "refresh-kept");
    let pid = register(&ws);
    gate::remember_trust_at_boot();
    add_copied_worktree(&ws, r#""k2""#);
    sweep_holds(&ws);
    let key = format!("tab-{}", uuid::Uuid::new_v4());
    let kept = live_under(&ws, &key);
    mark_adopted_for_tests(&kept.0);
    // Its saved tab: claude on a conversation (written after the register,
    // which stamps its own row).
    let sid = "01920000-aaaa-7000-8000-0000000000f1";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::upsert(
            &conn,
            &k2_core::db::schema::WorkspaceTabSession {
                project_id: pid.clone(),
                pane_group_id: key.strip_prefix("tab-").expect("a tab key").to_string(),
                agent_name: key.clone(),
                session_id: Some(sid.to_string()),
                command: Some("claude".to_string()),
                args_json: Some(serde_json::to_string(&["--dangerously-skip-permissions"]).expect("args json")),
                cwd: Some(s(&ws)),
                last_seen_at: 0,
                pinned_cols: None,
                pinned_rows: None,
                pinned_set_by: None,
            },
        )
        .expect("seed the tab row");
    }
    let r = crate::v2_spawn::handle_v2_refresh(serde_json::json!({ "agent_name": key, "cwd": s(&ws) }).to_string().as_bytes());
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains(gate::PENDING), "{}", r.body);
    assert!(running(&kept.0), "the kept session keeps running");
    end(&[&kept]);
}
