//! The whole way against a stand-in CLI (`fake_question_cli.py`) that draws
//! Claude Code 2.1.358's recorded screens on a real terminal, with no window
//! attached: who the admin agent is told of, what `k5 read` shows it, and
//! exactly which keys the other agent's program got.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_core::admin_agent::{self as core, kind};
use k2_core::agent_hooks::envelope::{self, HookHeaders};
use k2_core::session::SessionId;
use serde_json::{json, Value};

use super::{book, told, watch};
use crate::admin_agent::fixture_tests::*;
use crate::admin_agent::identity_box;
use crate::session_lookup::LiveSession;

const PROGRAM: &str = include_str!("fake_question_cli.py");

/// Registering a session starts watchers on the daemon's runtime.
static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
    std::sync::LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"));

/// One agent CLI on a terminal of its own.
struct Term {
    live: LiveSession,
    key: String,
    dir: PathBuf,
    _runtime: tokio::runtime::EnterGuard<'static>,
}

impl Term {
    /// `key`: its session map key (the workspace for a main chat, `tab-…`
    /// for a sidecar).
    fn start(key: &str, cwd: &str, scenes: Value) -> Term {
        let dir = std::env::temp_dir().join(format!("k2-ask-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("rig dir");
        std::fs::write(dir.join("scenes"), json!({ "n": 1, "scenes": scenes }).to_string()).expect("scenes");
        // Named as Claude's program is: its screen is read as Claude's.
        let program = dir.join("claude");
        k2_core::test_env::write_executable(&program, PROGRAM);
        let args = ["scenes", "log"].iter().map(|f| dir.join(f).to_string_lossy().into_owned()).collect();
        Term::run(key, cwd, &program.to_string_lossy(), args, Default::default(), dir)
    }

    /// `program` with `args` and `env` on a terminal of its own.
    fn run(key: &str, cwd: &str, program: &str, args: Vec<String>, env: std::collections::HashMap<String, String>, dir: PathBuf) -> Term {
        use k2_core::terminal::{DaemonPtyConfig, LabelSource, SandboxSpec};
        let cfg = DaemonPtyConfig {
            session_id: SessionId::new(),
            cols: 100,
            rows: 40,
            cwd: Some(cwd.into()),
            program: Some(program.to_string()),
            args,
            durable_args: None,
            env,
            drain_on_exit: true,
            label: String::new(),
            label_source: LabelSource::Pty,
            sandbox: SandboxSpec::Passthrough,
            cell_uid: None,
            overlay: None,
            survive: false,
            ptyd_meta: None,
            isolation: None,
            pane: None,
        };
        let runtime = RUNTIME.enter();
        let session = {
            let _allow = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1");
            k2_core::test_env::spawn_plain_pty(cfg).expect("spawn the stand-in")
        };
        crate::v2_session_map::register(key, session.clone());
        let t = Term { live: LiveSession(session), key: key.into(), dir, _runtime: runtime };
        t.wait("its first screen", || t.live.visible_text_rows().iter().any(|r| !r.trim().is_empty()));
        t
    }

    fn sid(&self) -> String {
        self.live.session_id().to_string()
    }

    fn screen(&self) -> String {
        self.live.visible_text_rows().join("\n")
    }

    fn wait(&self, what: &str, ok: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < until, "never: {what}; the screen:\n{}", self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(60));
    }

    fn shows(&self, text: &str) {
        self.wait(text, || self.screen().contains(text));
    }

    fn log(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.dir.join("log")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("log line {l:?}: {e}"))).collect()
    }

    /// Every byte it was sent (hex), once nothing more comes.
    fn keys(&self) -> String {
        std::thread::sleep(Duration::from_millis(300));
        self.log().iter().filter(|e| e["ev"] == "key").map(|e| e["hex"].as_str().expect("hex").to_string()).collect()
    }

    /// One of Claude's own hooks, as the daemon's ingest hands it on.
    fn hook(&self, body: Value) {
        let headers = HookHeaders { pane: self.sid(), agent_pid: Some(100), source: envelope::HookSource::Claude, hook_version: Some(2), cli_version: None, truncated: false, event_hint: None };
        let body = body.to_string();
        let env = envelope::parse(&headers, body.as_bytes()).expect("a hook");
        let now = chrono::Utc::now().timestamp_millis();
        crate::activity_store::apply_ingest(&crate::hook_ingest::IngestEvent::Envelope { envelope: Arc::new(env), received_at_ms: now, claimed_now: false, conversation_changed: None });
    }

    /// Claude 2.1.358 asks before a command: the turn, the call, the request
    /// (which has no call id); "Needs you" comes on. `agent`: a subagent's.
    fn asks(&self, command: &str, agent: Option<&str>) {
        self.hook(json!({ "hook_event_name": "UserPromptSubmit", "session_id": "c", "prompt_id": "p1", "prompt": "go" }));
        let mut call = json!({ "hook_event_name": "PreToolUse", "session_id": "c", "prompt_id": "p1", "tool_name": "Bash", "tool_use_id": "toolu_1", "tool_input": { "command": command, "description": "Clean up" } });
        let mut req = json!({ "hook_event_name": "PermissionRequest", "session_id": "c", "prompt_id": "p1", "tool_name": "Bash", "tool_input": { "command": command, "description": "Clean up" }, "permission_suggestions": [] });
        if let Some(a) = agent {
            for v in [&mut call, &mut req] {
                v["agent_id"] = json!(a);
                v["agent_type"] = json!("general-purpose");
            }
        }
        self.hook(call);
        self.hook(req);
        assert!(super::needs_you(&self.sid()), "Needs you is on");
    }

    /// The turn is over: "Needs you" goes off.
    fn done(&self) {
        self.hook(json!({ "hook_event_name": "Stop", "session_id": "c", "prompt_id": "p1" }));
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        crate::v2_session_map::unregister(&self.key);
        self.live.0.kill();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ── the agents ───────────────────────────────────────────────────────

/// An admin agent ("kes", both switches on, a live main chat) and an agent
/// it manages ("bee").
struct Office {
    /// The runtime kes's own socket is served on (by [`Office::k5`]): its
    /// threads see this office's database and switches, as the test's own
    /// thread does.
    cell_rt: std::cell::OnceCell<tokio::runtime::Runtime>,
    kes: String,
    bee: String,
    bee_dir: String,
    _me: Term,
    _on: core::prereqs::forced::Guard,
    _ready: core::questions::forced::Guard,
    _fence: crate::admin_agent::fence_box::Guard,
    _identity: identity_box::Guard,
    /// This computer gives agents an identity, and whether kes's chat was
    /// started bound to its own.
    identity: bool,
    bound: std::cell::Cell<bool>,
    /// Last: everything above leaves its files in this home as it goes.
    _e: Env,
}

fn answers(ws: &str, on: bool) {
    let db = k2_core::db::shared();
    core::set_answers_questions(&db.lock(), ws, on).expect("switch");
}

fn office() -> Office {
    office_on(false)
}

/// `identity`: this computer gives agents an identity.
fn office_on(identity: bool) -> Office {
    // A short home: an agent's socket path must fit a Unix socket's.
    let e = {
        let db = k2_core::db::scoped_for_test();
        #[cfg(unix)]
        let home = crate::test_support::TempHome::short();
        #[cfg(not(unix))]
        let home = crate::test_support::TempHome::new();
        k2_core::db::init_for_tests();
        Env { _db: db, home }
    };
    let on = core::prereqs::forced::set(true);
    let ready = core::questions::forced::set(true);
    let fence = crate::admin_agent::fence_box::set(false);
    let on_this_box = identity_box::set(identity);
    let (kes, kes_dir) = seed(&e, "kes");
    let (bee, bee_dir) = seed(&e, "bee");
    server(true);
    flag(&kes, true);
    answers(&kes, true);
    let me = Term::start(&kes, &kes_dir, json!([]));
    told::SENT.lock().clear();
    book::forget_for_tests();
    Office { cell_rt: std::cell::OnceCell::new(), _e: e, kes, bee, bee_dir, _me: me, _on: on, _ready: ready, _fence: fence, _identity: on_this_box, identity, bound: std::cell::Cell::new(false) }
}

impl Drop for Office {
    fn drop(&mut self) {
        // Without waiting on its threads, wherever the test's thread is.
        if let Some(rt) = self.cell_rt.take() {
            rt.shutdown_background();
        }
    }
}

impl Office {
    /// The managed agent's main chat, with these scenes.
    fn bee(&self, scenes: Value) -> Term {
        Term::start(&self.bee, &self.bee_dir, scenes)
    }

    /// One of bee's sidecars, in its main folder: its `tab-` session and its
    /// tab row, and the address it gets (`bee/<n>`).
    fn sidecar(&self, scenes: Value) -> (Term, String) {
        self.sidecar_with(|key| Term::start(key, &self.bee_dir, scenes))
    }

    /// A sidecar whose terminal `start` starts under its session key.
    fn sidecar_with(&self, start: impl FnOnce(&str) -> Term) -> (Term, String) {
        let pane = uuid::Uuid::new_v4().to_string();
        let conv = uuid::Uuid::new_v4().to_string();
        let key = format!("tab-{pane}");
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::db::schema::WorkspaceTabSession::upsert(
                &conn,
                &k2_core::db::schema::WorkspaceTabSession {
                    project_id: self.bee.clone(),
                    pane_group_id: pane.clone(),
                    agent_name: key.clone(),
                    session_id: Some(conv.clone()),
                    command: Some("claude".to_string()),
                    args_json: Some(json!(["--dangerously-skip-permissions"]).to_string()),
                    cwd: Some(self.bee_dir.clone()),
                    last_seen_at: 0,
                    pinned_cols: None,
                    pinned_rows: None,
                    pinned_set_by: None,
                },
            )
            .expect("its tab row");
            k2_core::workspace_session_handles::ensure_sidecar_handle(&conn, &self.bee, &key, Some("claude"), Some(&conv), &pane).expect("handle").expect("a sidecar");
        }
        let t = start(&key);
        let address = crate::cell_identity::sidecar_thread_addr(&self.bee, &t.sid()).expect("a sidecar's address");
        (t, address)
    }

    fn handle(&self) -> String {
        crate::caller_who::ws_handle(&self.bee)
    }

    /// `k5 read <address>` as kes's passport sends it.
    fn read(&self, address: &str) -> (u16, Value) {
        let mut p = std::collections::HashMap::new();
        p.insert("workspace".to_string(), address.to_string());
        p.insert(crate::caller_workspace::PRINCIPAL_BOUND_KEY.to_string(), "1".to_string());
        p.insert("project_id".to_string(), self.kes.clone());
        let r = super::identified(Some(&self.kes), || crate::terminal_routes::handle_read(&p));
        (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json: {}", r.body)))
    }

    /// It reads the terminal, then [`Office::write_unread`].
    fn write(&self, address: &str, text: &str, submit: bool) -> (u16, Value) {
        let _ = self.read(address);
        self.write_unread(address, text, submit)
    }

    /// `k5 terminal write <address> "text"` as kes's passport sends it.
    fn write_unread(&self, address: &str, text: &str, submit: bool) -> (u16, Value) {
        let mut p = std::collections::HashMap::new();
        p.insert("workspace".to_string(), address.to_string());
        p.insert("message".to_string(), text.to_string());
        p.insert("why".to_string(), "it belongs to its task".to_string());
        if !submit {
            p.insert("no_submit".to_string(), "true".to_string());
        }
        let r = super::identified(Some(&self.kes), || crate::typing_rights::for_workspace(Some(&self.kes), || crate::terminal_routes::handle_write(&p)));
        (r.status[..3].parse().expect("status"), serde_json::from_str(&r.body).unwrap_or_else(|_| panic!("json: {}", r.body)))
    }

    /// `k5 <args>` as the CLI runs in kes's own session: its passport, its
    /// socket, nothing of the owner's. (exit code, stdout, stderr)
    #[cfg(unix)]
    fn k5(&self, args: &[&str]) -> (i32, String, String) {
        let sid = self._me.live.session_id();
        let principal = crate::session_token::HookPrincipal { workspace_uuid: self.kes.clone(), agent_address: String::new() };
        let mut env = crate::session_token::cell_env_pairs(&sid, &sid.to_string(), principal, Default::default(), Default::default(), None).expect("its passport");
        if self.bound.get() {
            assert!(crate::session_token::bind_agent_cgroup(&sid, &self.kes, true, false), "bound, as its start does");
        }
        if !env.iter().any(|(k, _)| k == "K2_PORT") {
            env.push(("K2_PORT".to_string(), "1".to_string()));
        }
        if !crate::cell_uds::cell_socket_path(&sid).exists() {
            let rt = self.cell_rt.get_or_init(|| {
                let db = k2_core::db::scoped_handle_for_test().expect("the office's own database");
                let identity = self.identity;
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .on_thread_start(move || {
                        // These threads end with the runtime: nothing to put back.
                        k2_core::db::set_thread_scoped_handle_for_test(db.clone());
                        std::mem::forget(core::prereqs::forced::set(true));
                        std::mem::forget(core::questions::forced::set(true));
                        std::mem::forget(crate::admin_agent::fence_box::set(false));
                        std::mem::forget(identity_box::set(identity));
                    })
                    .build()
                    .expect("the socket's runtime")
            });
            let listener = crate::cell_uds::bind_cell_socket(&sid).expect("its socket");
            let _rt = rt.enter();
            crate::cell_server::serve_cell(sid, listener, None);
        }
        let cli = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2");
        let out = std::process::Command::new(k2_core::test_env::bash_program())
            .arg(&cli)
            .args(args)
            .env_clear()
            .envs(k2_core::test_env::cli_base_env())
            .env("HOME", self._e.home.path())
            .env("PATH", k2_core::test_env::cli_path("/usr/bin:/bin:/usr/sbin:/sbin"))
            .envs(env)
            .output()
            .expect("run the CLI");
        (out.status.code().expect("an exit code"), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    fn records(&self) -> Vec<core::Action> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::actions_of(&conn, &self.kes, None, 100).expect("rows")
    }

    /// The watcher looks once.
    fn watched(&self) -> Vec<String> {
        told::SENT.lock().clear();
        watch::pass(&watch::Live);
        told::SENT.lock().iter().map(|(to, text)| {
            assert_eq!(to, &self.kes, "only the admin agent is told");
            text.clone()
        }).collect()
    }
}

fn code_of(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_else(|| panic!("an error code: {v}"))
}

/// A question as the stand-in draws it: a frame, its rows, two numbered
/// choices a digit takes.
fn yes_no() -> Value {
    let rule = "─".repeat(100);
    json!({ "rows": [rule, " Bash command", " rm -rf build", " Do you want to proceed?", " @1 1. Yes", " @2 2. No", "", " tab to amend · esc to cancel"], "takes": "digits" })
}

// ── being told ───────────────────────────────────────────────────────

/// One message per "Needs you", the main chat and a sidecar under their own
/// addresses; counted as told only once it arrived, tried again after a
/// while when it didn't (not at every look). Bite: mark as told before the
/// message is in (`book::delivered` a no-op for `reached: false`).
#[test]
fn the_admin_agent_is_told_once_it_arrived() {
    let o = office();
    let main = o.bee(json!([yes_no()]));
    let (side, addr) = o.sidecar(json!([yes_no()]));
    main.asks("rm -rf build", None);
    side.asks("rm -rf build", None);
    told::REACHES.store(false, std::sync::atomic::Ordering::SeqCst);
    let said = o.watched();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains(&format!("- {} needs you", o.handle())) && said[0].contains(&format!("- {addr} needs you")), "{}", said[0]);
    assert!(o.watched().is_empty(), "not again at once");
    watch::clock::set(Some(watch::now_ms() + 31_000));
    told::REACHES.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(o.watched().len(), 1, "again once its time came");
    watch::clock::set(Some(watch::now_ms() + 31_000));
    assert!(o.watched().is_empty(), "it arrived: told");
    side.done();
    side.asks("rm -rf dist", None);
    let again = o.watched();
    assert!(again.len() == 1 && again[0].contains(&format!("- {addr} needs you")), "a new question, a new message: {again:?}");
    watch::clock::set(None);
}

/// The second switch off: nobody is told, nothing is read or typed.
#[test]
fn with_the_switch_off_nothing_is_told_read_or_typed() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    t.asks("rm -rf build", None);
    answers(&o.kes, false);
    assert!(o.watched().is_empty());
    let (s, v) = o.read(&o.handle());
    assert_eq!((s, code_of(&v)), (403, core::codes::NO_TERMINAL_READ), "{v}");
    let (s, _) = o.write(&o.handle(), "1", false);
    assert_ne!(s, 200);
    assert_eq!(t.keys(), "");
}

/// A card alone, an open permission card of that agent, tells nobody.
#[test]
fn an_open_card_alone_tells_nobody() {
    let o = office();
    let _t = o.bee(json!([]));
    {
        let db = k2_core::db::shared();
        let conv = uuid::Uuid::new_v4().to_string();
        k2_core::db::schema::WorkspaceSession::upsert(&db.lock(), &format!("ws-{conv}"), &o.bee, None, Some(&conv), "claude", "system", "running").expect("its Thread");
    }
    let mut body = serde_json::Map::new();
    body.insert("action".into(), json!("gardens.manage"));
    body.insert("why".into(), json!("it runs a Garden"));
    let r = crate::permission::routes::request_for(&o.bee, "", &body);
    assert!(r.status.starts_with("200"), "{}", r.body);
    assert!(o.watched().is_empty(), "a card is no terminal's question");
}

// ── reading and typing ───────────────────────────────────────────────

/// With the switch on it reads the main chat and a sidecar, types into each
/// what it chose (a digit, keys, a sentence), and each write is one row:
/// who, where, the screen's last lines, what was typed, why. Bite: write the
/// row after the keys (or not at all) in `questions::typed`.
#[test]
fn it_reads_and_types_and_each_write_is_a_row() {
    let o = office();
    let main = o.bee(json!([yes_no()]));
    let (side, addr) = o.sidecar(json!([yes_no()]));
    for (t, a) in [(&main, o.handle()), (&side, addr.clone())] {
        t.shows("Do you want to proceed?");
        let (s, v) = o.read(&a);
        assert_eq!(s, 200, "{a}: {v}");
        assert!(v["lines"].to_string().contains("Do you want to proceed?"), "{v}");
        let (s, v) = o.write(&a, "1", false);
        assert_eq!(s, 200, "{a}: {v}");
        assert_eq!(t.keys(), "31", "{a}: what was typed, as it was");
    }
    let rows = o.records();
    let typed: Vec<_> = rows.iter().filter(|r| r.kind == kind::REPLY && r.outcome == "applied").collect();
    assert_eq!(typed.len(), 2, "{rows:?}");
    let d = typed[0].detail.as_deref().expect("its detail");
    assert!(d.contains(&addr) && d.contains("Do you want to proceed?") && d.contains("\"typed\":\"1\""), "{d}");
    assert_eq!(typed[0].why, "it belongs to its task");
}

/// A person typed there in the last 5 seconds: nothing goes in, and that
/// is in the record too. Bite: drop `person_types` from `questions::typed`.
#[test]
fn a_person_who_typed_goes_first() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    crate::activity_store::note_person_wrote(&t.sid());
    let (s, v) = o.write(&o.handle(), "1", false);
    assert_eq!((s, code_of(&v)), (409, "person_typing"), "{v}");
    assert_eq!(t.keys(), "");
    watch::clock::set(Some(watch::now_ms() + 6_000));
    let (s, v) = o.write(&o.handle(), "1", false);
    assert_eq!(s, 200, "after a while: {v}");
    assert_eq!(t.keys(), "31");
    watch::clock::set(None);
}

/// A person gives a task and leaves; seconds later the agent asks. The admin
/// agent hears of it when their time is over, not while they may still be
/// there; one that a key of theirs held back is told again, as often as that
/// happens, and in the end the question is answered. Bites: tell it at once;
/// or don't tell it again.
#[test]
fn a_question_right_after_a_persons_task_is_not_left_standing() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    let from = watch::now_ms();
    let at = |ms: i64| watch::clock::set(Some(from + ms));
    crate::activity_store::note_person_wrote(&t.sid());
    at(2_000);
    t.asks("rm -rf build", None);
    assert!(o.watched().is_empty(), "they may still be there");
    at(5_100);
    let said = o.watched();
    assert!(said.len() == 1 && said[0].contains("needs you"), "{said:?}");
    for round in 1..=2 {
        // They press a key before it answers.
        at(round * 10_000);
        crate::activity_store::note_person_wrote(&t.sid());
        at(round * 10_000 + 1_500);
        let (s, v) = o.write(&o.handle(), "1", false);
        assert_eq!((s, code_of(&v)), (409, "person_typing"), "{v}");
        assert!(v.to_string().contains("in 4 seconds"), "{v}");
        assert!(o.watched().is_empty(), "their time isn't over");
        at(round * 10_000 + 5_100);
        assert_eq!(o.watched().len(), 1, "it still asks: told again");
        assert!(o.watched().is_empty(), "once");
    }
    assert_eq!(o.write(&o.handle(), "1", false).0, 200);
    assert_eq!(t.keys(), "31");
    watch::clock::set(None);
}

/// Its own typing is no person's: two answers in a row both go in.
#[test]
fn its_own_typing_holds_nothing_back() {
    let o = office();
    let t = o.bee(json!([{ "rows": ["What should the file be called?", "@box"], "takes": "text" }]));
    t.shows("What should the file be called?");
    assert_eq!(o.write(&o.handle(), "notes", true).0, 200);
    assert_eq!(o.write(&o.handle(), "again", true).0, 200);
}

/// The record can't be written: nothing is typed. Bite: type first, then
/// write the row.
#[test]
fn no_row_no_typing() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    super::record::NOT_WRITTEN.with(|n| n.set(true));
    let (s, v) = o.write(&o.handle(), "1", false);
    assert_eq!((s, code_of(&v)), (500, "not_recorded"), "{v}");
    super::record::NOT_WRITTEN.with(|n| n.set(false));
    assert_eq!(t.keys(), "");
}

/// A Member's agent is neither read nor typed into.
#[test]
fn a_members_agent_is_never_read_or_typed_into() {
    let o = office();
    let _member = login("memb", k2_core::connect_users::Role::Member);
    hire("user:memb", &o.bee);
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    t.asks("rm -rf build", None);
    assert!(o.watched().is_empty(), "not told");
    let (s, _) = o.read(&o.handle());
    assert_eq!(s, 403);
    assert_ne!(o.write(&o.handle(), "1", false).0, 200);
    assert_eq!(t.keys(), "");
}

/// The real way: `k5 terminal write <address> --keys 1 --why "…"`, the CLI
/// in the admin agent's own session, through its socket; and the same
/// from another session of its workspace is refused. Bite: serve the write
/// on the cell socket for any passport of the workspace.
#[cfg(unix)]
#[test]
fn the_cli_in_its_own_session_types_and_writes_the_row() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    // Refused: said on stderr, and no exit 0 that reads like "typed".
    let (rc, out, err) = o.k5(&["terminal", "write", &o.handle(), "--keys", "1", "--why", "x"]);
    assert!(rc == 1 && err.contains("read it (") && !out.contains("success"), "{rc} {out} {err}");
    assert_eq!(o.k5(&["terminal", "read", &o.handle()]).0, 0);
    let (rc, out, err) = o.k5(&["terminal", "write", &o.handle(), "--keys", "1", "--why", "it belongs to its task"]);
    assert_eq!(rc, 0, "{out} {err}");
    assert!(out.contains("\"success\":true"), "{out} {err}");
    assert_eq!(t.keys(), "31");
    let rows = o.records();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].detail.as_deref().expect("its detail").contains("\"typed\":\"1\""), "{rows:?}");
    // A reason after the text is read as one too.
    assert_eq!(o.k5(&["terminal", "read", &o.handle()]).0, 0);
    let (rc, out, err) = o.k5(&["terminal", "write", &o.handle(), "y", "--no-submit", "--why", "it belongs to its task"]);
    assert_eq!(rc, 0, "{out} {err}");
    assert!(out.contains("\"success\":true"), "{out} {err}");
    assert_eq!(o.records().len(), 2);
}

/// An answer that did not go in says why, and the command doesn't end with
/// 0: the agent asleep, no such agent, a person typing there. Bite: print
/// the server's answer without looking at it.
#[cfg(unix)]
#[test]
fn the_cli_says_when_nothing_went_in() {
    let o = office();
    let mut wrong = Vec::new();
    let mut look = |what: &str, address: &str, says: &str| {
        let (rc, out, err) = o.k5(&["terminal", "write", address, "--keys", "1", "--why", "it belongs to its task"]);
        eprintln!("REFUSED {what}: rc={rc} out={out:?} err={err:?}");
        if rc == 0 || !format!("{out}{err}").contains(says) {
            wrong.push(format!("{what}: rc={rc} out={out:?} err={err:?}"));
        }
    };
    look("asleep", &o.handle(), "no live session");
    look("asleep, by its id", &o.bee, "no live session");
    // Whether an agent it doesn't look after is there is not said.
    look("no such agent", "nobody-here", "isn't one of an agent you look after");
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    assert_eq!(o.read(&o.handle()).0, 200);
    crate::activity_store::note_person_wrote(&t.sid());
    look("a person types", &o.handle(), "a person typed there just now");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(t.keys(), "", "nothing went in");
}

/// On a computer that gives agents an identity: from a chat started bound to
/// its own, it reads and types as elsewhere; from one started before that, or
/// bound to another agent, nothing is read, typed or written down. Bites: let
/// `identify` refuse a bound chat too; or leave its identity rule out.
#[cfg(unix)]
#[test]
fn where_agents_have_an_identity_its_bound_chat_reads_and_types() {
    let o = office_on(true);
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    let bee = o.handle();
    let read = ["terminal", "read", bee.as_str()];
    let write = ["terminal", "write", bee.as_str(), "--keys", "1", "--why", "it belongs to its task"];
    let refresh = || crate::admin_agent::about(&o.kes)["refreshNeeded"].clone();
    let nothing = |what: &str| {
        for args in [&read[..], &write[..]] {
            let (rc, out, err) = o.k5(args);
            assert_ne!(rc, 0, "{what}: {args:?}: {out} {err}");
            assert!(!out.contains("Do you want to proceed?"), "{what}: {out}");
        }
        assert_eq!(t.keys(), "", "{what}");
        assert!(o.records().is_empty(), "{what}");
    };
    nothing("not bound");
    assert_eq!(refresh(), json!(true), "and a person is told its chat needs a refresh");
    let sid = o._me.live.session_id();
    assert!(crate::session_token::bind_agent_cgroup(&sid, &o.bee, true, false), "bound to another agent");
    let (s, v) = call(crate::admin_agent::act::AGENTS, crate::sidecar_routes::caller_from_session(&sid.to_string(), &crate::session_token::HookPrincipal { workspace_uuid: o.kes.clone(), agent_address: String::new() }), false, Value::Null);
    assert_eq!((s, code_of(&v)), (403, core::codes::NEEDS_IDENTITY), "another agent's: {v}");

    o.bound.set(true);
    let (rc, out, err) = o.k5(&read);
    assert!(rc == 0 && out.contains("Do you want to proceed?"), "{rc} {out} {err}");
    let (rc, out, err) = o.k5(&write);
    assert!(rc == 0 && out.contains("\"success\":true"), "{rc} {out} {err}");
    assert_eq!(t.keys(), "31");
    let rows = o.records();
    assert!(rows.len() == 1 && rows[0].kind == kind::REPLY && rows[0].outcome == "applied", "{rows:?}");
    assert_eq!(refresh(), json!(false));
}

/// Keys are kept as people name them, and a write whose keys didn't go in
/// isn't "applied". Bite: record the raw bytes.
#[test]
fn keys_are_written_down_readably() {
    assert_eq!(super::record::readable("\x1b[B\x1b[B\r"), "<down><down><enter>");
    assert_eq!(super::record::readable("\x1b"), "<esc>");
    assert_eq!(super::record::readable("a\tb\x7f\x03"), "a<tab>b<backspace><0x03>");
    let o = office();
    let t = o.bee(json!([{ "rows": ["Pick one", " @1 1. build", " @2 2. scratch"], "takes": "arrows" }]));
    t.shows("Pick one");
    assert_eq!(o.write(&o.handle(), "\x1b[B\r", false).0, 200);
    let rows = o.records();
    assert!(rows[0].detail.as_deref().expect("its detail").contains("\"typed\":\"<down><enter>\""), "{rows:?}");
    let db = k2_core::db::shared();
    assert!(core::typing_failed(&db.lock(), rows[0].id).expect("mark"));
    drop(db);
    assert!(o.records()[0].outcome.starts_with("refused:"), "a failed write isn't applied");
}

/// Only its own live main session is the admin agent: the same passport's
/// workspace in another request (not identified) reads and types nothing
/// there. Bite: drop the identified check from `may_manage`.
#[test]
fn only_its_own_session_is_let_in() {
    let o = office();
    let t = o.bee(json!([yes_no()]));
    t.shows("Do you want to proceed?");
    let mut p = std::collections::HashMap::new();
    p.insert("workspace".to_string(), o.handle());
    p.insert("message".to_string(), "1".to_string());
    p.insert("why".to_string(), "x".to_string());
    p.insert("no_submit".to_string(), "true".to_string());
    let r = crate::typing_rights::for_workspace(Some(&o.kes), || crate::terminal_routes::handle_write(&p));
    assert!(!r.status.starts_with("200"), "{}", r.body);
    assert_eq!(t.keys(), "");
    assert!(o.records().is_empty());
}

#[path = "hands_tests.rs"]
mod hands_tests;

#[cfg(unix)]
#[path = "real_claude_tests.rs"]
mod real_claude;
