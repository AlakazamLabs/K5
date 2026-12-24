//! Real sessions, real records: what a workspace's own process may have
//! typed where, at the moment it is sent and at the moment it goes in. And
//! the list of every place that types into a session, with what it asks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::terminal::{DaemonPtyConfig, SandboxSpec};
use serde_json::Value;

use super::*;
use crate::session_token::HookPrincipal;

const OWN: &str = "7b1c0000-0000-4000-8000-000000000001";
const PEER: &str = "7b1c0000-0000-4000-8000-000000000002";
const ELSE: &str = "7b1c0000-0000-4000-8000-000000000003";
const OWN_TAB: &str = "tab-tr-own";
const PEER_TAB: &str = "tab-tr-peer";
const ELSE_TAB: &str = "tab-tr-else";

/// Registering a session starts watchers on the daemon's runtime.
static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
    std::sync::LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"));

struct Fx {
    sessions: Vec<(String, Arc<DaemonPtySession>)>,
    dir: PathBuf,
    _runtime: tokio::runtime::EnterGuard<'static>,
    _db: k2_core::db::TestDbGuard,
    _home: k2_core::test_env::TempHome,
}

impl Drop for Fx {
    fn drop(&mut self) {
        for (key, s) in &self.sessions {
            crate::v2_session_map::unregister(key);
            s.kill();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// Three workspaces, OWN and PEER connected, each with a main session
    /// (`cat`: what is typed shows) and a person's shell tab (`sh`).
    fn new() -> Fx {
        let home = k2_core::test_env::TempHome::new();
        let db = k2_core::db::scoped_for_test();
        let dir = k2_core::test_env::unique_temp_path("typing-rights");
        let mut f = Fx { sessions: vec![], dir, _runtime: RUNTIME.enter(), _db: db, _home: home };
        for (id, handle, tab) in [(OWN, "tr-own", OWN_TAB), (PEER, "tr-peer", PEER_TAB), (ELSE, "tr-else", ELSE_TAB)] {
            let path = f.path(handle);
            std::fs::create_dir_all(&path).expect("workspace");
            f.sql(
                "INSERT INTO projects (id, name, path, handle, agent_enabled) VALUES (?1, ?2, ?3, ?2, 1)",
                rusqlite::params![id, handle, path],
            );
            f.start(id, handle, "cat", SessionOrigin::Agent);
            f.start(tab, handle, "sh", SessionOrigin::PersonShellTab);
        }
        f.sql(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES ('tr-rel', ?1, ?2, 'collaborator')",
            rusqlite::params![OWN, PEER],
        );
        f
    }

    fn path(&self, handle: &str) -> String {
        self.dir.join(handle).to_string_lossy().into_owned()
    }

    fn sql(&self, q: &str, p: impl rusqlite::Params) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(q, p).unwrap_or_else(|e| panic!("{q}: {e}"));
    }

    /// The main session of `ws` is the live one: a message that names the
    /// workspace finds it. Without this the workspace counts as asleep.
    fn awake(&self, ws: &str) {
        self.sql(
            "INSERT INTO workspace_sessions (id, project_id, active_terminal_id, harness, owner, status, created_at) VALUES (?1, ?1, ?2, 'claude', 'user', 'running', unixepoch())",
            rusqlite::params![ws, self.sid(ws)],
        );
    }

    fn start(&mut self, key: &str, handle: &str, program: &str, origin: SessionOrigin) {
        self.start_with(key, handle, program, &[], origin);
    }

    fn start_with(&mut self, key: &str, handle: &str, program: &str, args: &[&str], origin: SessionOrigin) {
        // The temp-HOME belt refuses any program outside the system bin dirs;
        // these are the test's own.
        let allow = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1");
        let s = k2_core::test_env::spawn_plain_pty(DaemonPtyConfig {
            session_id: SessionId::new(),
            cwd: Some(self.dir.join(handle)),
            program: Some(program.into()),
            args: args.iter().map(|a| a.to_string()).collect(),
            sandbox: SandboxSpec::Passthrough,
            ..Default::default()
        })
        .expect("start a session");
        drop(allow);
        crate::session_origin::record(s.session_id, origin);
        crate::v2_session_map::register(key.to_string(), s.clone());
        self.sessions.push((key.to_string(), s));
    }

    fn session(&self, key: &str) -> &DaemonPtySession {
        &self.sessions.iter().find(|(k, _)| k == key).unwrap_or_else(|| panic!("no session {key}")).1
    }

    fn sid(&self, key: &str) -> String {
        self.session(key).session_id.to_string()
    }

    fn screen(&self, key: &str) -> String {
        self.session(key).visible_text_rows().join("\n")
    }

    fn shows(&self, key: &str, mark: &str) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if self.screen(key).contains(mark) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// The screens `mark` is on, once typing had its time.
    fn on_screens(&self, mark: &str) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(600));
        self.sessions.iter().filter(|(k, _)| self.screen(k).contains(mark)).map(|(k, _)| k.clone()).collect()
    }

    /// `msg` as workspace OWN's own process sends it (`None`: the owner).
    fn msg(&self, by: Option<&str>, to: &str, text: &str, command: &str) -> Value {
        let mut params: HashMap<String, String> =
            [("workspace", to), ("text", text), ("command", command), ("wake", "false")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        params.retain(|_, v| !v.is_empty());
        let who = by.map(|w| HookPrincipal { workspace_uuid: w.into(), agent_address: "tr".into() });
        let r = crate::caller_workspace::with_request_principal(who, || crate::cli::dispatch("/cli/workspace/msg", &params));
        serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{} {e}: {}", r.status, r.body))
    }
}

fn mark() -> String {
    format!("M{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

#[test]
fn a_message_to_a_session_by_its_id_goes_only_where_the_sender_may_type() {
    let f = Fx::new();
    for (to, want) in [
        (OWN, None),
        (PEER, None),
        (ELSE, Some("workspace_not_found")),
        (OWN_TAB, Some("shell_tab")),
        (PEER_TAB, Some("workspace_not_found")),
        (ELSE_TAB, Some("workspace_not_found")),
    ] {
        let m = mark();
        let v = f.msg(Some(OWN), &f.sid(to), &m, "");
        assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(want.is_none()), want), "{to}: {v}");
        if want.is_none() {
            assert!(f.shows(to, &m), "{to}: {}", f.screen(to));
            assert_eq!(f.on_screens(&m), [to], "nowhere else");
        } else {
            assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{to}");
        }
    }
    // What isn't reachable and what doesn't exist answer the same.
    let nobody = f.msg(Some(OWN), &uuid::Uuid::new_v4().to_string(), "x", "");
    let foreign = f.msg(Some(OWN), &f.sid(ELSE), "x", "");
    assert_eq!((&nobody["reason"], &nobody["hint"]), (&foreign["reason"], &foreign["hint"]));
}

/// What `cat` is typed shows, but it is no AI program: another workspace's
/// session takes a command only when it runs one (the ones that do are in
/// `held_messages_tests.rs`).
#[test]
fn a_command_crosses_only_into_an_ai_program_and_only_the_four() {
    let f = Fx::new();
    f.awake(PEER);
    for to in [PEER.to_string(), f.sid(PEER), "tr-peer".to_string()] {
        for (command, text, want) in [
            ("/compact", "go on", "command_target"),
            ("/resume", "go on", "command_not_allowed"),
            ("/compact now", "go on", "command_not_allowed"),
            ("/compactx", "go on", "command_not_allowed"),
            ("compact", "go on", "command_not_allowed"),
            ("/Clear", "go on", "command_not_allowed"),
            ("!ls", "go on", "command_not_allowed"),
            ("/clear\n", "go on", "command_not_allowed"),
            ("/clear", "go on\nand on", "command_not_allowed"),
            ("/clear", "go\u{1b}on", "command_not_allowed"),
            ("/clear", "go\u{2028}on", "command_not_allowed"),
        ] {
            let m = mark();
            let v = f.msg(Some(OWN), &to, &format!("{m} {text}"), command);
            assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some(want)), "{to} {command:?} {text:?}: {v}");
            assert!(v["hint"].as_str().is_some_and(|h| h.contains("send the message without --command")), "says what to do instead: {v}");
            assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{to} {command:?}");
        }
    }
    for (to, want) in [(ELSE, "workspace_not_found"), (PEER_TAB, "workspace_not_found"), (OWN_TAB, "shell_tab")] {
        let v = f.msg(Some(OWN), &f.sid(to), "go on", "/compact");
        assert_eq!(v["reason"], want, "{to}: {v}");
    }
    // The own workspace: any command.
    let m = mark();
    let v = f.msg(Some(OWN), &f.sid(OWN), "go on", &format!("/{m}"));
    assert_eq!(v["success"], true, "{v}");
    assert!(f.shows(OWN, &m), "{}", f.screen(OWN));
}

#[test]
fn which_commands_cross() {
    for c in ["/compact", "/clear", "/new", "/loop"] {
        assert!(command_may_cross(c, "one line", "sales"), "{c}");
        assert!(!command_may_cross(c, "a last line break\n", "sales"), "{c}");
        assert!(!command_may_cross(c, "one line", "sa\nles"), "{c}");
    }
    for c in ["", "/", "/compact ", " /compact", "/compact /clear", "/loop\n", "/resume", "/exit", "!", "/news"] {
        assert!(!command_may_cross(c, "one line", "sales"), "{c:?}");
    }
}

/// A K5 Admin Agent is asked as any agent is, its switch on or off: it
/// reaches the agents it is connected to, and no others.
#[test]
fn an_admin_agent_types_where_any_agent_may() {
    let f = Fx::new();
    let _rules = k2_core::admin_agent::prereqs::forced::set(true);
    for on in [true, false] {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::admin_agent::set_server(&conn, true, "test", 1).expect("server switch");
            k2_core::admin_agent::set_agent(&conn, OWN, on, "test", 1, &[]).expect("agent switch");
        }
        assert_eq!(k2_core::admin_agent::actor_is_admin(OWN), on);
        for (to, want) in [(OWN, true), (PEER, true), (ELSE, false), (OWN_TAB, false), (PEER_TAB, false)] {
            let m = mark();
            let v = f.msg(Some(OWN), &f.sid(to), &m, "");
            assert_eq!(v["success"].as_bool(), Some(want), "switch {on}, {to}: {v}");
            assert_eq!(f.on_screens(&m).len(), usize::from(want), "switch {on}, {to}");
        }
        let v = f.msg(Some(OWN), "tr-else", "by its name", "");
        assert_ne!(v["success"].as_bool(), Some(true), "switch {on}: {v}");
    }
}

/// A pass whose workspace is empty is an agent's all the same: it reaches
/// nothing, by a session's id, by a name, or by the write itself.
#[test]
fn a_pass_with_an_empty_workspace_reaches_nothing() {
    let f = Fx::new();
    for blank in ["", "  "] {
        for to in [OWN, PEER, ELSE, OWN_TAB, ELSE_TAB] {
            let m = mark();
            let v = f.msg(Some(blank), &f.sid(to), &m, "");
            assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some("workspace_not_found")), "{blank:?} to {to}: {v}");
            assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{blank:?} to {to}");
        }
        let m = mark();
        let v = f.msg(Some(blank), "tr-own", &m, "");
        assert_ne!(v["success"].as_bool(), Some(true), "{blank:?} by name: {v}");
        assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{blank:?} by name");
        let theirs = live(&f.sid(OWN)).expect("live");
        assert!(for_workspace(Some(blank), || theirs.write(b"x")).is_err(), "{blank:?}: the write");
    }
}

/// Another workspace's heartbeat run and API session run an AI program too,
/// and take no command from here; its sidecar does.
#[test]
fn a_command_goes_into_no_heartbeats_run_and_no_api_session() {
    let mut f = Fx::new();
    let claude = f.dir.join("claude");
    k2_core::test_env::write_executable(&claude, "#!/bin/sh\nexec cat\n");
    let claude = claude.to_string_lossy().into_owned();
    let run = format!("{PEER}:hb:daily");
    for (key, takes) in [(run.as_str(), false), ("api-tr-1", false), ("tab-tr-side", true)] {
        f.start(key, "tr-peer", &claude, SessionOrigin::Agent);
        let asked = for_workspace(Some(OWN), || {
            let _command = as_command();
            may_type_now(f.session(key))
        });
        assert_eq!(asked, if takes { Ok(()) } else { Err(No::Command) }, "{key}");
        assert_eq!(for_workspace(Some(OWN), || may_type_now(f.session(key))), Ok(()), "{key}: a message without one");
        if takes {
            continue;
        }
        let m = mark();
        let v = f.msg(Some(OWN), &f.sid(key), &m, "/compact");
        assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some("command_target")), "{key}: {v}");
        assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{key}");
    }
}

/// Two CLIs keep the conversations of every folder in one place: whose one
/// is, their own record of the folder says.
#[test]
fn a_conversation_in_a_shared_store_is_its_folders() {
    let f = Fx::new();
    let (own, theirs) = (f.path("tr-own"), f.path("tr-else"));
    let below = format!("{own}/src");
    std::fs::create_dir_all(&below).expect("a folder below");
    let cases = [(own.as_str(), true), (below.as_str(), true), (theirs.as_str(), false), ("/nowhere/tr", false), ("", false)];

    let hermes = f._home.path().join(".hermes");
    std::fs::create_dir_all(&hermes).expect("folder");
    let db = rusqlite::Connection::open(hermes.join("state.db")).expect("its store");
    db.execute_batch("CREATE TABLE sessions (id TEXT PRIMARY KEY, cwd TEXT)").expect("table");
    let agy = f._home.path().join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(agy.join("conversations")).expect("folder");
    let list = rusqlite::Connection::open(agy.join("conversation_summaries.db")).expect("its list");
    list.execute_batch("CREATE TABLE conversation_summaries (conversation_id TEXT, workspace_uris TEXT, parent_conversation_id TEXT)").expect("table");

    for (folder, is_own) in cases {
        let id = uuid::Uuid::new_v4().to_string();
        db.execute("INSERT INTO sessions VALUES (?1, ?2)", [id.as_str(), folder]).expect("a session");
        assert_eq!(conversation_is_own(OWN, &id), is_own, "hermes, {folder:?}");

        let id = uuid::Uuid::new_v4().to_string();
        std::fs::write(agy.join("conversations").join(format!("{id}.db")), "").expect("its file");
        let uris = if folder.is_empty() { "[]".to_string() } else { format!("[\"file://{folder}\"]") };
        list.execute("INSERT INTO conversation_summaries VALUES (?1, ?2, '')", [id.as_str(), uris.as_str()]).expect("a conversation");
        assert_eq!(conversation_is_own(OWN, &id), is_own, "agy, {folder:?}");
    }
}

// ── No record of who sent it ─────────────────────────────────────────

fn no_records(f: &Fx) {
    f.sql("CREATE TRIGGER tr_no_rows BEFORE INSERT ON msg_deliveries BEGIN SELECT RAISE(FAIL, 'not now'); END", []);
}

#[test]
fn an_agents_message_that_cannot_be_recorded_is_refused_and_it_is_told() {
    let f = Fx::new();
    no_records(&f);
    for to in [f.sid(PEER), f.sid(OWN)] {
        let m = mark();
        let v = f.msg(Some(OWN), &to, &m, "");
        assert_eq!((v["success"].as_bool(), v["reason"].as_str(), v["hint"].as_str()), (Some(false), Some("not_recorded"), Some(NOT_RECORDED)), "{v}");
        assert_eq!(f.on_screens(&m), Vec::<String>::new());
    }
}

#[test]
fn a_persons_and_the_servers_message_go_in_without_a_record() {
    let f = Fx::new();
    no_records(&f);
    let (person, server) = (mark(), mark());
    let v = f.msg(None, &f.sid(ELSE), &person, "");
    assert_eq!(v["success"], true, "{v}");
    assert!(f.shows(ELSE, &person), "{}", f.screen(ELSE));
    let r = crate::workspace_msg::deliver_live(&f.sid(ELSE), &server, "k5", "", false, Duration::from_secs(5));
    assert!(r.success, "{r:?}");
    assert!(f.shows(ELSE, &server), "{}", f.screen(ELSE));
}

#[test]
fn a_queued_message_whose_record_is_gone_does_not_go_in() {
    use k2_core::pane::origin::Origin;
    let f = Fx::new();
    let sent = |by: Option<&str>| {
        let v = f.msg(by, &f.sid(PEER), &mark(), "");
        v["deliveryId"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
    };
    let (agents, owners) = (sent(Some(OWN)), sent(None));
    assert_eq!(sent_by(&owners), SentBy::Others);
    assert_eq!(queued_may_go(&owners, &f.sid(PEER)), Ok(()));
    f.sql("UPDATE msg_deliveries SET sender_workspace_id = NULL WHERE id = ?1", [&agents]);
    assert_eq!(sent_by(&agents), SentBy::NotKnown, "an agent's, without its workspace");
    f.sql("DELETE FROM msg_deliveries WHERE id = ?1", [&agents]);
    assert_eq!(sent_by(&agents), SentBy::NotKnown);
    assert_eq!(queued_may_go(&agents, &f.sid(PEER)), Err(NOT_RECORDED));
    // The server's own never have one.
    for id in [Origin::Ci.new_id(), Origin::Signals.new_id(), Origin::Heartbeat { heartbeat: "w/daily".into() }.new_id()] {
        assert_eq!(queued_may_go(&id, &f.sid(PEER)), Ok(()), "{id}");
    }
}

// ── On another thread ────────────────────────────────────────────────

#[test]
fn a_thread_is_the_senders_once_it_is_handed_over() {
    let f = Fx::new();
    let theirs = live(&f.sid(ELSE)).expect("live");
    let types = |l: LiveSession, m: String| move || l.write(m.as_bytes()).is_ok();
    let m = mark();
    let over = for_workspace(Some(OWN), || hand_over(types(theirs.clone(), m.clone())));
    assert!(!std::thread::spawn(over).join().expect("thread"));
    let over = for_workspace(Some(OWN), || crate::rt::carry_acting(types(theirs.clone(), m.clone())));
    assert!(!std::thread::spawn(over).join().expect("thread"), "with the login it carries");
    assert_eq!(f.on_screens(&m), Vec::<String>::new());
    // Nobody's work stays nobody's, whichever thread runs it.
    let nobodys = hand_over(sender);
    assert_eq!(for_workspace(Some(OWN), nobodys), None);
}

#[test]
fn the_owner_reaches_every_agent_by_a_session_id() {
    let f = Fx::new();
    for to in [OWN, PEER, ELSE] {
        let m = mark();
        let v = f.msg(None, &f.sid(to), "go on", &format!("/{m}"));
        assert_eq!(v["success"], true, "{to}: {v}");
        assert!(f.shows(to, &m), "{to}: {}", f.screen(to));
    }
}

/// Under every way in: the write itself asks.
#[test]
fn the_write_itself_asks() {
    let f = Fx::new();
    for (key, ok) in [(OWN, true), (PEER, true), (ELSE, false), (OWN_TAB, false), (PEER_TAB, false)] {
        let live = live(&f.sid(key)).expect("live");
        let m = mark();
        let r = for_workspace(Some(OWN), || live.write(m.as_bytes()));
        assert_eq!(r.is_ok(), ok, "{key}: {r:?}");
        assert_eq!(!f.on_screens(&m).is_empty(), ok, "{key}: {}", f.screen(key));
        assert!(may_type_now(&live.0).is_ok(), "{key}: outside it nothing is asked");
    }
    // A plain shell nobody's record calls a shell tab.
    let mut f = f;
    f.start("tr-loose-shell", "tr-own", &k2_core::terminal::detect_shell(), SessionOrigin::Agent);
    assert_eq!(may_type(OWN, f.session("tr-loose-shell")), Err(No::ShellTab));
}

/// A tab is a person's terminal unless it is known to run an AI program,
/// also when nothing says who opened it (after a restart).
#[test]
fn a_tab_that_runs_no_ai_program_is_a_shell_tab() {
    let mut f = Fx::new();
    // `cat` stands for `tmux`, or a shell with arguments of its own: no
    // plain login shell, and nobody recorded as its opener.
    f.start("tab-tr-loose", "tr-own", "cat", SessionOrigin::Agent);
    crate::session_origin::forget(&f.session("tab-tr-loose").session_id);
    let m = mark();
    let v = f.msg(Some(OWN), &f.sid("tab-tr-loose"), &m, "");
    assert_eq!(v["reason"], "shell_tab", "a loose tab: {v}");
    assert_eq!(f.on_screens(&m), Vec::<String>::new());
    // A custom model's tab is a sidecar.
    k2_core::models::engine::set_agent_tab("tab-tr-loose", true);
    let v = f.msg(Some(OWN), &f.sid("tab-tr-loose"), &m, "");
    k2_core::models::engine::set_agent_tab("tab-tr-loose", false);
    assert_eq!(v["success"], true, "{v}");
}

/// The row of tab `tab-<pane>` as its start writes it; opened as a sidecar,
/// also what `sidecar new` adds.
fn tab_row(ws: &str, pane: &str, sidecar: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = k2_core::db::schema::WorkspaceTabSession {
        project_id: ws.into(),
        pane_group_id: pane.into(),
        agent_name: format!("tab-{pane}"),
        session_id: None,
        command: Some("sh".into()),
        args_json: None,
        cwd: None,
        last_seen_at: 0,
        pinned_cols: None,
        pinned_rows: None,
        pinned_set_by: None,
    };
    k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).expect("row");
    if sidecar {
        let model = k2_core::models::store::TabModel { preset_id: "wrapped-cli".into(), profile_revision: None, agent: false };
        k2_core::models::store::stamp_tab(&conn, ws, pane, Some(&model)).expect("what it runs");
        k2_core::sidecar::stamp_meta(&conn, ws, pane, Some("owner"), None, None).expect("who opened it");
    }
}

/// What a daemon restart loses: the origin, and the tab's mark in memory.
/// The rows stay.
fn forget_what_is_in_memory(f: &Fx, key: &str) {
    crate::session_origin::forget(&f.session(key).session_id);
    k2_core::models::engine::set_agent_tab(key, false);
}

#[test]
fn a_sidecar_started_through_a_wrapper_gets_messages_also_after_a_restart() {
    let mut f = Fx::new();
    let npx = f.dir.join("npx");
    k2_core::test_env::write_executable(&npx, "#!/bin/sh\nexec cat\n");
    for (ws, handle, pane) in [(OWN, "tr-own", "tr-wrap-own"), (PEER, "tr-peer", "tr-wrap-peer")] {
        let key = format!("tab-{pane}");
        f.start_with(&key, handle, &npx.to_string_lossy(), &["some-cli"], SessionOrigin::Agent);
        tab_row(ws, pane, true);
        for restarted in [false, true] {
            if restarted {
                forget_what_is_in_memory(&f, &key);
            }
            let m = mark();
            let v = f.msg(Some(OWN), &f.sid(&key), &m, "");
            assert_eq!(v["success"], true, "{ws}, restarted {restarted}: {v}");
            assert!(f.shows(&key, &m), "{}", f.screen(&key));
        }
        // The same tab, started again as something that is no harness.
        let db = k2_core::db::shared();
        k2_core::models::store::stamp_tab(&db.lock(), ws, pane, None).expect("a shell now");
        assert!(is_shell_tab(f.session(&key)), "{ws}: who opened it isn't enough");
    }
}

/// The AI program ends and its wrapper leaves a shell at the prompt: nothing
/// is typed there, whatever the row says. Nor while the program still runs:
/// which of the two reads isn't known.
#[test]
fn a_sidecar_in_a_shell_gets_none_and_the_shell_left_behind_runs_nothing() {
    let mut f = Fx::new();
    let claude = f.dir.join("claude");
    k2_core::test_env::write_executable(&claude, "#!/bin/sh\necho AGENTREADY\nread line\necho AGENTGONE\n");
    let key = "tab-tr-left";
    let line = format!("{}; exec sh", claude.to_string_lossy());
    f.start_with(key, "tr-own", "sh", &["-c", &line], SessionOrigin::Agent);
    tab_row(OWN, "tr-left", true);
    assert!(f.shows(key, "AGENTREADY"), "{}", f.screen(key));
    let ran = f.dir.join("ran");
    let command = format!("x; touch {}", ran.to_string_lossy());
    let refused = |what: &str| {
        for command in ["", command.as_str()] {
            let m = mark();
            let v = f.msg(Some(OWN), &f.sid(key), &m, command);
            assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some("shell_tab")), "{what}: {v}");
            assert_eq!(f.on_screens(&m), Vec::<String>::new(), "{what}");
        }
    };
    refused("while it runs");
    f.session(key).try_write(b"\r".to_vec()).expect("end it");
    assert!(f.shows(key, "AGENTGONE"), "{}", f.screen(key));
    refused("the shell left behind");
    // That shell really takes what is typed: a person's keys run there.
    let alive = f.dir.join("alive");
    f.session(key).try_write(format!("touch {}\r", alive.to_string_lossy()).into_bytes()).expect("a person's keys");
    let end = Instant::now() + Duration::from_secs(5);
    while !alive.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(alive.exists(), "a shell is there: {}", f.screen(key));
    assert!(!ran.exists(), "nothing of the messages ran");
}

#[test]
fn which_programs_wrap_a_shell() {
    let wraps = |p: &str, a: &[&str]| wraps_a_shell(Some(p), &a.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    let shells: [(&str, &[&str]); 9] = [
        ("bash", &["-c", "claude; exec bash"]),
        ("/usr/bin/zsh", &["-lc", "claude"]),
        ("cmd.exe", &["/k", "claude"]),
        ("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe", &["-NoExit", "claude"]),
        ("tmux", &["new", "claude"]),
        ("env", &["A=1", "bash", "-c", "claude"]),
        ("/usr/bin/nohup", &["/bin/sh"]),
        ("npx", &["-c", "claude; exec bash"]),
        ("script", &["-c", "/bin/bash", "/dev/null"]),
    ];
    for (p, a) in shells {
        assert!(wraps(p, a), "{p} {a:?}");
    }
    let others: [(&str, &[&str]); 5] = [
        ("npx", &["-y", "some-cli"]),
        ("claude", &["--append-system-prompt", "use bash"]),
        ("npx", &["some-cli", "--append-system-prompt", "never use bash; ask"]),
        ("my-harness", &["--shell", "bash"]),
        ("env", &["A=1", "some-cli"]),
    ];
    for (p, a) in others {
        assert!(!wraps(p, a), "{p} {a:?}");
    }
    assert!(wraps_a_shell(None, &[]), "no program is the login shell");
}

#[test]
fn a_shell_tab_with_an_ai_program_in_it_gets_none_also_after_a_restart() {
    let mut f = Fx::new();
    let claude = f.dir.join("claude");
    k2_core::test_env::write_executable(&claude, "#!/bin/sh\nexec cat\n");
    let key = "tab-tr-shell";
    let inside = format!("{}; :", claude.to_string_lossy());
    f.start_with(key, "tr-own", "sh", &["-c", &inside], SessionOrigin::PersonShellTab);
    tab_row(OWN, "tr-shell", false);
    for restarted in [false, true] {
        if restarted {
            forget_what_is_in_memory(&f, key);
        }
        let m = mark();
        let v = f.msg(Some(OWN), &f.sid(key), &m, "");
        assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some("shell_tab")), "restarted {restarted}: {v}");
        assert_eq!(f.on_screens(&m), Vec::<String>::new());
    }
}

/// The two columns that make a tab a sidecar.
fn marks_of(key: &str) -> (Option<String>, Option<String>) {
    k2_core::db::read(|c| {
        c.query_row("SELECT created_by, preset_id FROM workspace_tab_sessions WHERE agent_name = ?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).expect("the tab's row")
    })
}

/// An agent asks every verb it has that names a tab, and the doors it
/// hasn't, to make a person's shell tab a sidecar: the row stays as it was,
/// and nothing is typed there.
#[test]
fn an_agent_cannot_turn_a_persons_shell_tab_into_a_sidecar() {
    let mut f = Fx::new();
    let (pane, key) = ("tr-shell", "tab-tr-shell");
    // `cat` stands for `tmux`: no plain login shell, so the row decides.
    f.start(key, "tr-own", "cat", SessionOrigin::Agent);
    tab_row(OWN, pane, false);
    f.sql("UPDATE projects SET agents_can_manage_agents = 1 WHERE id = ?1", [OWN]);
    let (sid, path) = (f.sid(key), f.path("tr-own"));
    let agents = f.sid(OWN);
    crate::session_origin::record(f.session(OWN).session_id, SessionOrigin::Agent);
    let who = HookPrincipal { workspace_uuid: OWN.into(), agent_address: "tr-own".into() };
    let all = serde_json::json!({
        "workspace": OWN, "project": path, "projectId": OWN, "project_path": path, "cwd": path,
        "id": sid, "session": sid, "sessionId": sid, "session_id": sid, "name": pane, "handle": pane, "address": format!("tr-own/{pane}"),
        "agent_name": key, "agentName": key, "tabId": pane, "paneGroupId": pane, "pane_group_id": pane, "canonical_key": key,
        "label": "a sidecar", "title": "a sidecar", "clientLabel": "a sidecar", "client_label": "a sidecar", "created_by": "owner", "createdBy": "owner",
        "preset_id": "wrapped-cli", "presetId": "wrapped-cli", "harness": "claude", "cli": "claude", "command": "claude", "force": true,
    });
    let params: HashMap<String, String> =
        all.as_object().expect("fields").iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect();
    let mut answers = vec![];
    for verb in [
        "/cli/sessions/label",
        "/cli/workspace/set-tab-title",
        "/cli/workspace/set-chat-session",
        "/cli/workspace/ensure-canonical-session",
        "/cli/sidecar/new",
        "/cli/sidecar/land",
        "/cli/sidecar/retire",
        "/cli/sessions/open",
        "/cli/sessions/v2/spawn",
        "/cli/terminal/spawn",
        "/cli/agent/update",
        "/cli/agents/save-session-id",
    ] {
        let (status, out) = crate::cell_server::cell_verb_with_params_for_test("POST", verb, &params, all.to_string().as_bytes(), &who, &agents);
        assert_eq!(marks_of(key), (None, None), "{verb}: {status} {out}");
        answers.push((verb, status));
    }
    // The verbs it has were really reached.
    assert_eq!(answers[0].1, "200 OK", "{answers:?}");
    assert!(answers[1..4].iter().all(|a| !a.1.starts_with("404")), "{answers:?}");
    let m = mark();
    let v = f.msg(Some(OWN), &sid, &m, "");
    assert_eq!(v["reason"], "shell_tab", "{v}");
    assert_eq!(f.on_screens(&m), Vec::<String>::new());
}

/// Even with both columns filled in, a tab recorded as a person's shell and
/// a plain login shell stay shells.
#[test]
fn a_shell_stays_a_shell_whatever_its_row_says() {
    let mut f = Fx::new();
    tab_row(OWN, "tr-own", true);
    assert_eq!(marks_of(OWN_TAB), (Some("owner".into()), Some("wrapped-cli".into())));
    assert_eq!(f.msg(Some(OWN), &f.sid(OWN_TAB), "x", "")["reason"], "shell_tab", "recorded as a person's shell");
    // After a restart that lost the origin: the login shell itself.
    f.start("tab-tr-login", "tr-own", &k2_core::terminal::detect_shell(), SessionOrigin::Agent);
    tab_row(OWN, "tr-login", true);
    forget_what_is_in_memory(&f, "tab-tr-login");
    assert_eq!(f.msg(Some(OWN), &f.sid("tab-tr-login"), "x", "")["reason"], "shell_tab", "a plain login shell");
}

/// The two columns have one writer each. A second one is red here: it must
/// not be a way for an agent to mark a tab it didn't open.
#[test]
fn the_sidecar_marks_have_one_writer_each() {
    let core = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-core/src");
    let mut files = vec![];
    sources(&core, &mut files);
    sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut writers = vec![];
    for p in files.iter().filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().contains("test"))) {
        let src = code(&std::fs::read_to_string(p).expect("a source file"));
        for start in ["UPDATE workspace_tab_sessions", "INTO workspace_tab_sessions"] {
            for (i, _) in src.match_indices(start) {
                let sql = &src[i..];
                let sql = &sql[..sql.find('"').unwrap_or(sql.len())];
                let set = sql.split(" WHERE ").next().unwrap_or("");
                if set.contains("created_by") || set.contains("preset_id") {
                    writers.push(p.file_name().expect("a name").to_string_lossy().into_owned());
                }
            }
        }
    }
    writers.sort();
    assert_eq!(writers, ["sidecar.rs", "store.rs"]);
}

/// A session that isn't live is judged by its rows; with none: no.
#[test]
fn a_session_that_is_not_live_is_judged_by_its_rows() {
    let f = Fx::new();
    let ids = [OWN, PEER, ELSE].map(|ws| {
        let id = uuid::Uuid::new_v4().to_string();
        conversation(&f, ws, &id);
        id
    });
    let asked = |id: &str| for_workspace(Some(OWN), || may_reach_now(id));
    assert_eq!(ids.each_ref().map(|id| asked(id)), [Ok(()), Ok(()), Err(No::Unknown)]);
    assert_eq!(asked(&uuid::Uuid::new_v4().to_string()), Err(No::Unknown), "nobody's");
    assert_eq!(may_reach_now(&ids[2]), Ok(()), "outside it nothing is asked");
    // Handled, and nothing written: not typed, not queued, not filed.
    let theirs = for_workspace(Some(OWN), || crate::pane_deliveries::deliver_bypassing(&ids[2], "TOTHEINBOX"));
    assert!(theirs);
    assert!(k2_core::inbox::search(&f.dir.join("tr-else"), "TOTHEINBOX").is_empty());
}

/// The rule every caller is held to in the other tests (a poll's, in
/// `pane_link/tests.rs`).
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "holds the database lock")]
fn a_question_under_the_database_lock_stops_the_test() {
    let f = Fx::new();
    let live = live(&f.sid(OWN)).expect("live");
    let db = k2_core::db::shared();
    let _conn = db.lock();
    let _ = for_workspace(Some(OWN), || may_type_now(&live.0));
}

/// A queued message names its sender's workspace on its record.
#[test]
fn a_queued_message_is_asked_about_again_before_it_goes() {
    let f = Fx::new();
    let v = f.msg(Some(OWN), &f.sid(PEER), &mark(), "");
    let id = v["deliveryId"].as_str().unwrap_or_else(|| panic!("{v}")).to_string();
    assert_eq!(sent_by(&id), SentBy::Workspace(OWN.into()));
    assert_eq!(queued_may_go(&id, &f.sid(PEER)), Ok(()));
    f.sql("DELETE FROM workspace_relations WHERE id = 'tr-rel'", []);
    assert!(queued_may_go(&id, &f.sid(PEER)).is_err(), "not connected now");
    assert_eq!(queued_may_go(&id, &f.sid(OWN)), Ok(()));
}

fn conversation(f: &Fx, ws: &str, id: &str) {
    f.sql(
        "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) VALUES (?1, ?2, ?3, 'claude', 'user', 'running', unixepoch())",
        rusqlite::params![format!("tr-{ws}"), ws, id],
    );
}

fn heartbeat(f: &Fx) {
    let rel = ".k2/heartbeats/daily/WAKEUP.md";
    let file = f.dir.join("tr-own").join(rel);
    std::fs::create_dir_all(file.parent().expect("folder")).expect("heartbeat folder");
    std::fs::write(&file, "WAKETEXT\n").expect("wakeup");
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::AgentHeartbeat::insert(&conn, "tr-hb", OWN, "daily", "hourly", "{}", rel, true).expect("heartbeat");
}

#[test]
fn a_heartbeat_is_not_set_to_another_workspaces_conversation() {
    let f = Fx::new();
    heartbeat(&f);
    let theirs = uuid::Uuid::new_v4().to_string();
    for (ws, id) in [(ELSE, theirs.clone()), (PEER, uuid::Uuid::new_v4().to_string())] {
        conversation(&f, ws, &id);
        let params: HashMap<String, String> =
            [("name", "daily"), ("mode", "session"), ("session_id", id.as_str()), ("provider", "claude")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let e = crate::heartbeat_routes::dispatch_get("/cli/heartbeat/set-session", &f.path("tr-own"), &params).expect_err("refused");
        assert!(e.contains("only in one of its own conversations"), "{ws}: {e}");
    }
    assert!(!conversation_is_own(OWN, &theirs));
    assert!(conversation_is_own(ELSE, &theirs));
    assert!(conversation_is_own(OWN, &uuid::Uuid::new_v4().to_string()), "one nobody has heard of is each caller's to look up");
}

/// A stored conversation belonging to another workspace does not fire; the
/// run records why and writes nothing.
#[test]
fn a_heartbeat_with_another_workspaces_conversation_does_not_fire() {
    let f = Fx::new();
    heartbeat(&f);
    for ws in [ELSE, PEER] {
        let id = uuid::Uuid::new_v4().to_string();
        conversation(&f, ws, &id);
        f.sql(
            "UPDATE workspace_heartbeats SET use_workspace_session = 0, last_session_id = ?1, session_provider = 'claude', active_terminal_id = ?2, in_flight_started_at = NULL WHERE id = 'tr-hb'",
            rusqlite::params![id, f.sid(ws)],
        );
        let v = crate::heartbeat_launch::smart_launch(&f.path("tr-own"), "daily");
        assert_eq!((v["success"].as_bool(), v["reason"].as_str()), (Some(false), Some(crate::heartbeat_launch::OTHERS_CONVERSATION)), "{ws}: {v}");
        assert_eq!(f.on_screens("WAKETEXT"), Vec::<String>::new(), "{ws}");
        let told: i64 = k2_core::db::read(|c| {
            c.query_row("SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = ?1 AND reason LIKE '%this workspace''s, so nothing was sent%'", [OWN], |r| r.get(0))
                .expect("the runs")
        });
        assert!(told > 0, "{ws}: its history says why");
    }
}

// ── Every place that types ───────────────────────────────────────────

/// Who asks, for one place that types into a session.
enum Asks {
    /// This module, in that file: the words there that say so.
    Here(&'static str),
    /// Nobody asks it: whose words these are, and why that is right.
    Why(&'static str),
}
use Asks::{Here, Why};

/// The ways to type into a session. Everything else goes through these.
const CALLS: &[&str] = &[
    "deliver_live(",
    "deliver_live_with_via(",
    "deliver_live_with_receipt(",
    "deliver_live_tagged(",
    "deliver_recorded(",
    "deliver_recorded_with_summary(",
    "deliver_recorded_postal(",
    "deliver_recorded_federated(",
    "inject_notice(",
    "inject_cli_command(",
    "type_signal(",
    "type_message(",
    "message_to_pane(",
    "type_first_turn(",
    "deliver_heartbeat_wake(",
    "deliver_heartbeat_body(",
    "deliver_bypassing(",
    "session.write(",
    "live.write(",
    ".try_write(",
];

const OWN_TARGET: &str = "the server's own line to the workspace the event belongs to, never one a request names";
const PENDING: &str = "signals kept for this very session; their target was asked about when they were sent";
const FIRST_TURN: &str = "the first turn of a session this call just started";
const PERSON: &str = "a person's own keys or sign-in";
const PASSED_ON: &str = "passes the caller's work on; the caller's file is listed";

const PLACES: &[(&str, &str, usize, Asks)] = &[
    ("agent_wake.rs", "deliver_live_tagged(", 1, Why(OWN_TARGET)),
    ("approve/card.rs", "deliver_live_with_via(", 1, Why(OWN_TARGET)),
    ("apps/alerts.rs", "deliver_live(", 1, Why(OWN_TARGET)),
    ("chat_routes.rs", "inject_notice(", 1, Why("the server's notice to the chat a rename is about")),
    ("ci_engine.rs", "deliver_live_tagged(", 1, Why(OWN_TARGET)),
    ("clone_proposal_routes.rs", "deliver_live(", 1, Why(OWN_TARGET)),
    ("compute_admin.rs", "deliver_live_tagged(", 2, Why(OWN_TARGET)),
    ("compute_ws.rs", "deliver_live_tagged(", 1, Why(OWN_TARGET)),
    ("federation_routes.rs", "deliver_recorded_federated(", 2, Why("another server's agent, let in by its pairing")),
    ("first_run_routes.rs", "deliver_recorded(", 1, Why(OWN_TARGET)),
    ("git_notes_routes.rs", "deliver_recorded(", 1, Why("a review note to the workspace whose code it is about; the route decides who may review")),
    ("heartbeat_launch.rs", "deliver_heartbeat_body(", 2, Here("typing_rights::for_workspace(Some(project_id)")),
    ("heartbeat_launch.rs", "deliver_live_tagged(", 2, Why("a heartbeat to its own workspace's main session")),
    ("hire_routes.rs", "deliver_live_with_receipt(", 3, Why(PASSED_ON)),
    ("hire_routes.rs", "deliver_recorded(", 1, Why("the first brief to an agent this call just hired")),
    ("hire_routes.rs", "deliver_recorded_with_summary(", 1, Why(PASSED_ON)),
    ("inbox_routes.rs", "deliver_live_tagged(", 1, Why("the wake of an inbox item; the route asks its own connection check first")),
    ("llm_accounts_runtime.rs", ".try_write(", 1, Why(PERSON)),
    ("mail/drafts.rs", "deliver_live_with_via(", 1, Why(OWN_TARGET)),
    ("overlay_routes/thread_delivery.rs", "deliver_live_tagged(", 1, Why("a Thread message, to that Thread's own agent")),
    ("pane_deliveries/mod.rs", "deliver_live_tagged(", 1, Why("the sender's own fallback, sent again with its record")),
    ("permission/inject.rs", "deliver_live_with_via(", 1, Why(OWN_TARGET)),
    ("person_wallet_runtime.rs", ".try_write(", 1, Why(PERSON)),
    ("postal_net/receive.rs", "deliver_live_with_receipt(", 1, Why("a Postal message, let in by the address's own rules")),
    ("postal_net/receive.rs", "deliver_live_with_via(", 1, Why("a Postal message, let in by the address's own rules")),
    ("project_group_routes.rs", "deliver_live_tagged(", 1, Why("the group's own rules decide who may write to it (project_group_routes)")),
    ("providers.rs", "deliver_bypassing(", 1, Why("a signal: signal_target pins an agent's to its own main session and runs it inside for_workspace")),
    ("providers.rs", "type_signal(", 1, Why("a signal: signal_target pins an agent's to its own main session and runs it inside for_workspace")),
    ("ptyd_adopt.rs", "deliver_bypassing(", 1, Why(PENDING)),
    ("ptyd_adopt.rs", "type_signal(", 1, Why(PENDING)),
    ("session_lookup.rs", ".try_write(", 1, Here("typing_rights::may_type_now(&self.0)")),
    ("session_model.rs", "inject_cli_command(", 1, Why("a model change in the caller's own session (own_session)")),
    ("sessions_grid_ws.rs", ".try_write(", 1, Why(PERSON)),
    ("sew_chat/hub.rs", "deliver_live_with_via(", 1, Why("a Space's messages, to the agents that are in it")),
    ("sidecar_routes.rs", "type_first_turn(", 1, Here("typing_rights::hand_over(")),
    ("sidecar_worktree.rs", ".try_write(", 2, Why("the server's stop key and notice, to a sidecar it is ending")),
    ("sidecar_worktree.rs", "inject_notice(", 1, Why("the server's stop key and notice, to a sidecar it is ending")),
    ("spawn.rs", "deliver_bypassing(", 1, Why(PENDING)),
    ("spawn.rs", "type_first_turn(", 1, Here("typing_rights::hand_over(")),
    ("spawn.rs", "type_signal(", 1, Why(PENDING)),
    ("template_hello.rs", "deliver_recorded(", 1, Why(OWN_TARGET)),
    ("terminal_routes.rs", "message_to_pane(", 1, Why("terminal write is the owner's, a login's or a grant's; the route takes no agent")),
    ("terminal_routes.rs", "session.write(", 2, Why("terminal write is the owner's, a login's or a grant's; the route takes no agent")),
    ("terminal_routes.rs", "type_message(", 1, Why("terminal write is the owner's, a login's or a grant's; the route takes no agent")),
    ("v1_host_sessions.rs", "type_first_turn(", 1, Why(FIRST_TURN)),
    ("v1_sandboxes.rs", ".try_write(", 1, Why("an API key's own sandbox")),
    ("v1_ws_message.rs", "deliver_recorded(", 1, Why("an API key or a guest, held to the workspace its key names")),
    ("v1_ws_postal.rs", "deliver_recorded_postal(", 1, Why("a Postal message, let in by the address's own rules")),
    ("v2_spawn.rs", "deliver_bypassing(", 1, Why(PENDING)),
    ("v2_spawn.rs", "type_first_turn(", 1, Here("typing_rights::hand_over(")),
    ("v2_spawn.rs", "type_signal(", 1, Why(PENDING)),
    ("vault_handoff_routes.rs", "deliver_recorded(", 3, Why("a hand-over between two agents; the route asks accept-from and the connection")),
    ("wake_headless.rs", "deliver_heartbeat_body(", 1, Why("a heartbeat to the session it just started")),
    ("wake_headless.rs", "deliver_heartbeat_wake(", 1, Why("a heartbeat to the session it just started")),
    ("watchdog.rs", "session.write(", 1, Why("the server's own interrupt of a run that went quiet")),
    ("workspace_msg.rs", "deliver_heartbeat_body(", 1, Here("typing_rights::may_type_now(&live.0)")),
    ("workspace_msg.rs", "deliver_live_with_via(", 1, Here("typing_rights::may_type_now(&live.0)")),
    ("workspace_msg.rs", "live.write(", 4, Here("typing_rights::may_type_now(&live.0)")),
    ("workspace_msg/pane.rs", "type_message(", 1, Here("if let Some(stop) = retired_stop(live)")),
    ("workspace_routes.rs", "deliver_recorded_with_summary(", 1, Here("typing_rights::for_workspace(principal.as_ref()")),
    ("workspace_sessions_routes.rs", "type_first_turn(", 1, Here("typing_rights::hand_over(")),
];

/// The lines outside comments and test modules.
fn code(src: &str) -> String {
    let mut out = String::new();
    let mut lines = src.lines().peekable();
    while let Some(l) = lines.next() {
        if l.trim() == "#[cfg(test)]" || l.trim().starts_with("#[cfg(all(test") {
            while lines.peek().is_some_and(|n| n.trim_start().starts_with("#[") || n.trim_start().starts_with("//")) {
                lines.next();
            }
            let next = lines.peek().map(|n| n.trim()).unwrap_or("");
            if ["mod ", "pub mod ", "pub(crate) mod ", "pub(super) mod "].iter().any(|m| next.starts_with(m)) {
                let one_line = next.ends_with(';') || next.ends_with('}');
                lines.next();
                if !one_line {
                    let close = format!("{}}}", &l[..l.len() - l.trim_start().len()]);
                    assert!(lines.any(|n| n == close), "a test module that doesn't end");
                }
                continue;
            }
        }
        if !l.trim_start().starts_with("//") {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// How often `src` calls `call` (not its definition, not a longer name).
fn calls(src: &str, call: &str) -> usize {
    src.match_indices(call)
        .filter(|(i, _)| {
            let before = &src[..*i];
            call.starts_with('.') || !(before.ends_with(|c: char| c.is_alphanumeric() || c == '_') || before.ends_with("fn "))
        })
        .count()
}

fn sources(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("a source folder").flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !name.ends_with("tests") {
                sources(&p, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "tests.rs" {
            out.push(p);
        }
    }
}

/// A new way to type into a session is red here until it is listed with who
/// asks. When a request chooses the session and an agent can send it, wrap
/// it in `typing_rights::for_workspace`.
#[test]
fn every_place_that_types_into_a_session_is_listed_with_who_asks() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    sources(&root, &mut files);
    let mut wrong = vec![];
    let mut seen = 0;
    for p in &files {
        let name = p.strip_prefix(&root).expect("under src").to_string_lossy().replace('\\', "/");
        if name.starts_with("test_") {
            continue;
        }
        let src = code(&std::fs::read_to_string(p).expect("a source file"));
        for call in CALLS {
            let n = calls(&src, call);
            let listed = PLACES.iter().find(|x| x.0 == name && x.1 == *call);
            seen += usize::from(n > 0);
            if n != listed.map_or(0, |x| x.2) {
                wrong.push(format!("{name}: `{call}` {n} time(s), {} listed", listed.map_or(0, |x| x.2)));
            }
            if let Some((_, _, _, Here(words))) = listed {
                if !src.contains(words) {
                    wrong.push(format!("{name}: `{call}` without `{words}`"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "a place that types into a session isn't listed as it is now:\n{}", wrong.join("\n"));
    assert_eq!(seen, PLACES.len(), "a listed place is gone, or listed twice");
    for (file, call, _, asks) in PLACES {
        if let Why(why) = asks {
            assert!(why.len() > 15, "{file}: `{call}` says why");
        }
    }
}

// ── Every thread start beside them ───────────────────────────────────

const STARTS: [&str; 6] = ["thread::spawn(", "thread::Builder", "spawn_blocking(", "tokio::spawn(", "rt::spawn(", "thread::scope("];

/// Files on a message's way that don't type themselves.
const ON_THE_WAY: [&str; 8] = [
    "awareness_ws.rs",
    "held_messages.rs",
    "pane_deliveries/waiter.rs",
    "pane_deliveries/worker.rs",
    "pane_link/routes.rs",
    "rt.rs",
    "session_preset.rs",
    "signal_target.rs",
];

/// How many threads and tasks each of those files, and each in [`PLACES`],
/// starts: how the sender gets there, or why none is needed.
const THREADS: &[(&str, usize, Asks)] = &[
    ("approve/card.rs", 1, Why(OWN_TARGET)),
    ("apps/alerts.rs", 1, Why(OWN_TARGET)),
    ("chat_routes.rs", 1, Here("rt::carry_acting(")),
    ("ci_engine.rs", 5, Why(OWN_TARGET)),
    ("clone_proposal_routes.rs", 1, Why(OWN_TARGET)),
    ("compute_admin.rs", 4, Why(OWN_TARGET)),
    ("compute_ws.rs", 15, Why(OWN_TARGET)),
    ("federation_routes.rs", 1, Why("another server's agent, let in by its pairing")),
    ("first_run_routes.rs", 1, Why(OWN_TARGET)),
    ("held_messages.rs", 3, Here("for_workspace(ws.as_deref()")),
    ("hire_routes.rs", 2, Why("the first brief of agents a hire just made")),
    ("llm_accounts_runtime.rs", 5, Why(PERSON)),
    ("pane_deliveries/worker.rs", 5, Why("types a kept text through type_kept_text, which asks sent_by; the others settle records")),
    ("pane_link/routes.rs", 1, Why("reads and settles the queue; a message is asked about by queued_may_go")),
    ("permission/inject.rs", 1, Why(OWN_TARGET)),
    ("person_wallet_runtime.rs", 2, Why(PERSON)),
    ("ptyd_adopt.rs", 2, Why(PENDING)),
    ("rt.rs", 2, Here("typing_rights::hand_over(f)")),
    ("sew_chat/hub.rs", 2, Why("a Space's messages, to the agents that are in it")),
    ("sidecar_routes.rs", 2, Here("std::thread::spawn(crate::typing_rights::hand_over(")),
    ("sidecar_worktree.rs", 1, Why("the server's stop key and notice, to a sidecar it is ending")),
    ("spawn.rs", 1, Here("std::thread::spawn(crate::typing_rights::hand_over(")),
    ("template_hello.rs", 2, Here("rt::carry_acting(")),
    ("v1_host_sessions.rs", 2, Why(FIRST_TURN)),
    ("v2_spawn.rs", 2, Here("std::thread::spawn(crate::typing_rights::hand_over(")),
    ("wake_headless.rs", 2, Why("a heartbeat's own run, in the session it just started")),
    ("watchdog.rs", 1, Why("the server's own interrupt of a run that went quiet")),
    ("workspace_sessions_routes.rs", 1, Here("std::thread::spawn(crate::typing_rights::hand_over(")),
];

/// Work on another thread is nobody's until it is handed over, so a new
/// thread start on a message's way is red here until it is listed. When an
/// agent's work goes on there, wrap it in `typing_rights::hand_over`.
#[test]
fn every_thread_start_on_a_messages_way_is_listed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files: std::collections::BTreeSet<&str> = PLACES.iter().map(|p| p.0).chain(ON_THE_WAY).collect();
    let mut wrong = vec![];
    for name in &files {
        let src = code(&std::fs::read_to_string(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")));
        let n: usize = STARTS.iter().map(|s| src.matches(s).count()).sum();
        let listed = THREADS.iter().find(|t| t.0 == *name);
        if n != listed.map_or(0, |t| t.1) {
            wrong.push(format!("{name}: {n} thread start(s), {} listed", listed.map_or(0, |t| t.1)));
        }
        match listed.map(|t| &t.2) {
            Some(Here(words)) if !src.contains(words) => wrong.push(format!("{name}: without `{words}`")),
            Some(Why(why)) if why.len() <= 15 => wrong.push(format!("{name}: say why")),
            _ => {}
        }
    }
    for t in THREADS {
        if !files.contains(t.0) {
            wrong.push(format!("{}: listed, but not on a message's way", t.0));
        }
    }
    assert!(wrong.is_empty(), "a thread start on a message's way isn't listed as it is now:\n{}", wrong.join("\n"));
}
