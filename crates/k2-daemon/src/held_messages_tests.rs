//! A message never answers an open prompt: with a
//! permission prompt or a question on the agent's screen nothing at all is
//! typed, and the message goes in once, in order, when it is answered.

pub(crate) mod rig;
mod provenance;
mod raw_fallback;
mod retire_cascade;
mod starting;

use std::time::Duration;

use rig::{Event, Rig};

use std::time::Instant;

use k2_core::delivery_journal as journal;
use k2_core::hire::deliveries::{self, Delivery};
use k2_core::msg_hold;

use crate::held_messages::{self, testing};
use crate::workspace_msg::{self, deliver_live, DEFAULT_WAKE_TIMEOUT};

/// A `k2 msg` to the rig's session, as its JSON answer.
fn send(rig: &Rig, text: &str) -> serde_json::Value {
    let r = deliver_live(&rig.id(), text, "sales", "", false, DEFAULT_WAKE_TIMEOUT);
    serde_json::to_value(&r).expect("answer")
}

fn assert_held(answer: &serde_json::Value) {
    assert_eq!(
        (answer["success"].as_bool(), answer["state"].as_str()),
        (Some(true), Some("held_at_prompt")),
        "held, and the sender is told so: {answer}"
    );
}

/// Nothing reached the terminal: no text, no Enter, not even a space
/// (Claude's prompt denies by itself after two minutes, and any key stops
/// that countdown).
fn assert_untouched(rig: &Rig, why: &str) {
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(rig.events(), Vec::new(), "{why}: nothing may be typed; the screen:\n{}", rig.screen());
}

/// One scene: the message waits while `scene` is open and goes in once
/// when it is answered.
fn holds_then_delivers_once(kind: &str, scene: &str) {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start(kind);
    rig.scene(scene);
    let answer = send(&rig, "please rebase your branch");
    assert_untouched(&rig, "a prompt is open");
    assert_held(&answer);
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] please rebase your branch".to_string()], "delivered once, after the answer");
    assert!(!rig.events().contains(&Event::Answered), "no Enter of ours answered a prompt");
}

#[test]
fn claudes_rm_prompt_is_never_answered_by_a_message() {
    holds_then_delivers_once("claude", "rm");
}

#[test]
fn claudes_question_menu_is_never_answered_by_a_message() {
    holds_then_delivers_once("claude", "question");
}

#[test]
fn codexs_approval_prompt_is_never_answered_by_a_message() {
    holds_then_delivers_once("codex", "rm");
}

/// Enter picks Cursor's highlighted choice, and it is the one that runs the
/// tool or leaves the sandbox.
#[test]
fn cursors_questions_are_never_answered_by_a_message() {
    for scene in ["tool", "sandbox"] {
        holds_then_delivers_once("cursor-agent", scene);
    }
}

/// A hold ends with the screen that shows no question, whether one was open
/// or an agent's text only looked like one: the list is transcript by then,
/// over the input box, and the message goes in within moments.
#[test]
fn a_hold_on_cursor_ends_with_the_next_screen() {
    let _db = k2_core::db::scoped_for_test();
    for first in ["tool", "lookalike"] {
        let mut rig = Rig::start("cursor-agent");
        rig.scene(first);
        assert_held(&send(&rig, "good morning"));
        assert_untouched(&rig, first);
        rig.scene("quoted");
        let since = std::time::Instant::now();
        assert_eq!(rig.wait_received(1), vec!["[from sales] good morning".to_string()], "{first}");
        assert!(since.elapsed() < Duration::from_secs(15), "{first}: it waited {:?} for a screen that asks nothing", since.elapsed());
        // The next one isn't held at all.
        let next = send(&rig, "and another");
        assert_eq!((next["success"].as_bool(), next.get("state")), (Some(true), None), "{first}: {next}");
    }
}

#[test]
fn two_held_messages_keep_their_order() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let answers = [send(&rig, "first"), send(&rig, "second")];
    assert_untouched(&rig, "a prompt is open");
    answers.iter().for_each(assert_held);
    rig.scene("idle");
    assert_eq!(rig.wait_received(2), vec!["[from sales] first".to_string(), "[from sales] second".to_string()]);
}

/// The prompt opens after the text went into the input box and before its
/// Enter: no Enter is sent, and the message still arrives once.
#[test]
fn a_prompt_that_opens_before_enter_is_not_answered() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let answer = send(&rig, "run the tests please");
    assert_untouched(&rig, "the prompt opened before Enter");
    assert_held(&answer);
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] run the tests please".to_string()]);
}

/// A transcript that quotes a prompt, above an idle input box, holds
/// nothing.
#[test]
fn a_quoted_prompt_in_the_transcript_does_not_hold() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("quoted");
    let answer = send(&rig, "good morning");
    assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{answer}");
    assert_eq!(rig.wait_received(1), vec!["[from sales] good morning".to_string()]);
}

/// A person's own keystrokes are never held: what they type at the prompt
/// reaches it.
#[test]
fn a_person_typing_at_the_prompt_is_not_held() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    rig.live.write(b"\r").expect("the person's Enter");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !rig.events().contains(&Event::Answered) {
        assert!(std::time::Instant::now() < deadline, "the person's Enter never arrived: {:?}", rig.events());
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ── Kept, and where it ends ──────────────────────────────────────────

/// A registered workspace in a temp folder, and a rig whose agent runs in
/// it.
fn workspace_rig(kind: &str) -> (Rig, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("k2-held-ws-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("workspace folder");
    let path = dir.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("held-{id}"), path]).expect("project");
    }
    let rig = Rig::start_in(kind, &format!("held-{id}"), Some(dir.clone()));
    (rig, dir)
}

/// A recorded send (`k2 msg`) to the rig: its answer and its row's id.
fn send_recorded(rig: &Rig, text: &str) -> (serde_json::Value, String) {
    let sender = crate::hire_routes::Sender { workspace_id: None, via: "owner", actor: "owner-token".into(), on_behalf_of: None };
    let (r, id) = crate::hire_routes::deliver_recorded(&rig.id(), text, "sales", "", false, DEFAULT_WAKE_TIMEOUT, "msg", &sender);
    (serde_json::to_value(&r).expect("answer"), id.expect("recorded"))
}

fn row(id: &str) -> Delivery {
    let db = k2_core::db::shared();
    let conn = db.lock();
    deliveries::get(&conn, id).expect("delivery row")
}

fn kept(id: &str) -> Option<journal::JournalRow> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    journal::get(&conn, id).expect("journal")
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What a stopped daemon leaves, and its next boot.
fn restart(rig: &Rig) -> usize {
    testing::stop(&rig.id());
    let db = k2_core::db::shared();
    let rows = {
        let conn = db.lock();
        journal::pending(&conn).expect("pending")
    };
    held_messages::restore(&db, rows)
}

/// The row says held and why while it waits, and typed in afterwards; its
/// text is kept exactly that long.
#[test]
fn a_held_messages_row_says_held_then_delivered() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered, r.reason.as_deref(), r.finished_at_ms, r.target_session_id.as_deref()),
        (Some("held_at_prompt"), false, Some(msg_hold::HELD_AT_PROMPT), None, Some(rig.id().as_str()))
    );
    assert!(kept(&id).is_some_and(|j| j.body.contains("please rebase")), "the whole text is kept");
    rig.scene("idle");
    let got = rig.wait_received(1);
    assert_eq!(got, vec![format!("[from sales · {id}] please rebase")]);
    wait_for("the outcome", || row(&id).delivered);
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.reason.as_deref()), (Some("typed_in"), None));
    assert!(r.finished_at_ms.is_some());
    assert_eq!(kept(&id), None, "the text goes with the outcome");
}

/// A connected agent's `/compact`, `/clear`, `/new` and `/loop` go into
/// another workspace's AI program, at once and after a wait at a prompt; the
/// rest of the line is the message.
#[test]
fn a_connected_agents_command_goes_into_an_ai_program() {
    for (command, waits) in [("/compact", false), ("/clear", false), ("/new", false), ("/loop", true)] {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (mut rig, dir) = workspace_rig("claude");
        let ws = uuid::Uuid::new_v4().to_string();
        connected_sender(&ws, &dir);
        rig.scene(if waits { "rm" } else { "idle" });
        let sender = crate::hire_routes::Sender { workspace_id: Some(ws.clone()), via: "passport", actor: "agent".into(), on_behalf_of: None };
        let (r, id) = crate::typing_rights::for_workspace(Some(&ws), || {
            crate::hire_routes::deliver_recorded(&rig.id(), "carry on", "sales", command, false, DEFAULT_WAKE_TIMEOUT, "msg", &sender)
        });
        assert!(r.success, "{command}: {r:?}");
        if waits {
            rig.scene("idle");
        }
        let id = id.expect("recorded");
        assert_eq!(rig.wait_received(1), vec![format!("{command} [from sales · {id}] carry on")], "{command}");
    }
}

/// A message held as a command is asked about as one when it goes in: here
/// its session is one that takes none from another workspace. The same text
/// held as a message goes in.
#[test]
fn a_held_command_is_still_a_command_when_it_goes_in() {
    for command in [true, false] {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        // Dropped after `rig`: each holds the runtime it entered.
        let (_first, dir) = workspace_rig("claude");
        let mut rig = Rig::start_in("claude", &format!("api-held-{}", uuid::Uuid::new_v4()), Some(dir.clone()));
        let ws = uuid::Uuid::new_v4().to_string();
        connected_sender(&ws, &dir);
        rig.scene("rm");
        let id = rig.id();
        let held = crate::typing_rights::for_workspace(Some(&ws), || {
            let _command = command.then(crate::typing_rights::as_command);
            held_messages::hold(held_messages::Hold {
                session: &id,
                payload: "/compact carry on",
                untrusted: false,
                typed: false,
                submit_only: false,
                submit_from: 0,
                address: None,
                wake: false,
                from: "sales",
                via: "msg",
                delivery_id: None,
                attempts: None,
                asks: true,
                why: None,
                known: false,
            })
        });
        assert!(held.is_some(), "command={command}: held");
        assert_untouched(&rig, "a prompt is open");
        rig.scene("idle");
        if command {
            wait_for("the held command ends", || {
                let db = k2_core::db::shared();
                let conn = db.lock();
                journal::pending(&conn).expect("pending").is_empty()
            });
            assert_untouched(&rig, "a command for a session that takes none");
        } else {
            assert_eq!(rig.wait_received(1), vec!["/compact carry on".to_string()], "as a message it goes in");
        }
    }
}

/// Workspace `ws`, connected to the one in folder `dir`.
fn connected_sender(ws: &str, dir: &std::path::Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![ws, format!("/nowhere/{ws}")]).expect("sender");
    conn.execute(
        "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) SELECT 'held-rel', ?1, id, 'collaborator' FROM projects WHERE path = ?2",
        rusqlite::params![ws, dir.to_string_lossy()],
    )
    .expect("connected");
}

/// A message that waits is asked about again when it goes in: its sender may
/// not reach the agent by then. Then nothing is typed, nothing goes to the
/// inbox, and the row says so; a restart keeps who sent it.
#[test]
fn a_held_message_goes_in_only_while_its_sender_may_type_there() {
    for (connected, restarts) in [(true, false), (false, false), (true, true), (false, true)] {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (mut rig, dir) = workspace_rig("claude");
        let sender_ws = uuid::Uuid::new_v4().to_string();
        connected_sender(&sender_ws, &dir);
        rig.scene("rm");
        let sender = crate::hire_routes::Sender { workspace_id: Some(sender_ws.clone()), via: "passport", actor: "agent".into(), on_behalf_of: None };
        let (r, id) = crate::typing_rights::for_workspace(Some(&sender_ws), || {
            crate::hire_routes::deliver_recorded(&rig.id(), "please rebase", "sales", "", false, DEFAULT_WAKE_TIMEOUT, "msg", &sender)
        });
        let id = id.expect("recorded");
        assert_held(&serde_json::to_value(&r).expect("answer"));
        if restarts {
            restart(&rig);
        }
        if !connected {
            let db = k2_core::db::shared();
            db.lock().execute("DELETE FROM workspace_relations WHERE id = 'held-rel'", []).expect("disconnected");
        }
        rig.scene("idle");
        let what = format!("connected={connected} restarts={restarts}");
        if connected {
            assert_eq!(rig.wait_received(1).len(), 1, "{what}");
        } else {
            wait_for("the message ends", || kept(&id).is_none());
            assert_untouched(&rig, &what);
            let d = row(&id);
            assert!(!d.delivered, "{what}: {d:?}");
            assert!(k2_core::inbox::search(&dir, "please rebase").is_empty(), "{what}: not in the inbox either");
        }
    }
}

/// A held message's JSON in `delivery_journal` without an inline sender field:
/// the delivery's record supplies the sender.
const HELD_WITHOUT_SENDER: &str = r#"{"session":"SESSION","payload":"[from sales · DELIVERY] please rebase","untrusted":false,"typed":false,"submit_only":false,"submit_from":0,"address":"ADDRESS","wake":true,"workspace":"FOLDER","from":"sales · DELIVERY","via":"msg","delivery_id":"DELIVERY","acting":null,"person":null,"thread":null,"once":null,"gave_up":null}"#;

/// The same for a login's Thread message: it has no record.
const THREAD_HELD_WITHOUT_SENDER: &str = r#"{"session":"SESSION","payload":"[from ben] [thread:ADDRESS] good morning","untrusted":false,"typed":false,"submit_only":false,"submit_from":0,"address":"ADDRESS","wake":true,"workspace":"FOLDER","from":"ben","via":"compose","delivery_id":null,"acting":"ben","person":null,"thread":{"addr":"ADDRESS","doc_id":"70f1233f-97a7-442a-a4ec-1725b94c7926"},"once":null,"gave_up":null}"#;

/// Put `body`, sent to `address`, into the journal under `id`, for the next
/// start to find.
fn insert_journal_entry(rig: &Rig, dir: &std::path::Path, address: &str, id: &str, body: &str) {
    let body = body.replace("SESSION", &rig.id()).replace("ADDRESS", address).replace("FOLDER", &dir.to_string_lossy()).replace("DELIVERY", id);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO delivery_journal (id, lane, kind, body, queued_at) VALUES (?1, ?2, 'project', ?3, ?4)",
        rusqlite::params![id, format!("held:{}", rig.id()), body, chrono::Utc::now().timestamp_millis()],
    )
    .expect("the kept text");
}

/// The delivery record of a message agent `sender_ws` sent to `target` while
/// a question was open in the rig's session.
fn insert_held_record(rig: &Rig, sender_ws: &str, target: &str, target_ws: Option<&str>, id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO msg_deliveries (id, sender_workspace_id, sender_label, via, actor, target_workspace_id, target, delivered, summary, state, attempts, target_session_id, reason) \
         VALUES (?1, ?2, 'sales', 'passport', 'agent:sales', ?3, ?4, 0, 'please rebase', 'held_at_prompt', 1, ?5, 'waiting for a permission prompt to be answered')",
        rusqlite::params![id, sender_ws, target_ws, target, rig.id()],
    )
    .expect("the record");
}

/// The id and the name of the workspace in folder `dir`.
fn workspace_in(dir: &std::path::Path) -> (String, String) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT id, name FROM projects WHERE path = ?1", [dir.to_string_lossy()], |r| Ok((r.get(0)?, r.get(1)?))).expect("workspace")
}

fn disconnect() {
    let db = k2_core::db::shared();
    assert_eq!(db.lock().execute("DELETE FROM workspace_relations WHERE id = 'held-rel'", []).expect("not connected"), 1);
}

/// A held entry without an inline sender field reads its sender from the
/// delivery record: it goes in when the two workspaces are connected;
/// otherwise nothing is typed, and the record says it failed.
#[test]
fn a_held_entry_without_sender_field_is_judged_by_its_record() {
    for (connected, by_name) in [(true, true), (true, false), (false, true), (false, false)] {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (mut rig, dir) = workspace_rig("claude");
        let (ws, name) = workspace_in(&dir);
        let sender_ws = uuid::Uuid::new_v4().to_string();
        connected_sender(&sender_ws, &dir);
        if !connected {
            disconnect();
        }
        rig.scene("rm");
        let id = deliveries::new_id();
        let (address, target_ws) = if by_name { (name, Some(ws.as_str())) } else { (rig.id(), None) };
        insert_held_record(&rig, &sender_ws, &address, target_ws, &id);
        insert_journal_entry(&rig, &dir, &address, &id, HELD_WITHOUT_SENDER);
        assert_eq!(restart(&rig), 1, "connected={connected} by_name={by_name}: it waits again");
        assert_untouched(&rig, "a prompt is open");
        rig.scene("idle");
        if connected {
            assert_eq!(rig.wait_received(1), vec![format!("[from sales · {id}] please rebase")]);
            wait_for("the outcome", || row(&id).delivered);
            assert_eq!(row(&id).state.as_deref(), Some("typed_in"));
        } else {
            wait_for("the message ends", || kept(&id).is_none());
            assert_untouched(&rig, "not connected");
            let d = row(&id);
            assert_eq!((d.state.as_deref(), d.delivered), (Some("failed"), false), "{d:?}");
            assert!(d.reason.as_deref().is_some_and(|r| !r.trim().is_empty()), "it says why: {d:?}");
            assert!(k2_core::inbox::search(&dir, "please rebase").is_empty(), "not in the inbox either");
        }
    }
}

/// One held without a record, a login's Thread message, goes in.
#[test]
fn a_thread_entry_without_sender_field_goes_in() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    // A login writes only to the program that is found under its name.
    let _path = k2_core::test_env::EnvVar::set("PATH", k2_core::test_env::path_list_prepend(&rig.dir, std::env::var_os("PATH").unwrap_or_default()));
    let id = uuid::Uuid::new_v4().to_string();
    let (_, name) = workspace_in(&dir);
    insert_journal_entry(&rig, &dir, &name, &id, THREAD_HELD_WITHOUT_SENDER);
    assert_eq!(restart(&rig), 1, "it waits again");
    assert_untouched(&rig, "a prompt is open");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![format!("[from ben] [thread:{name}] good morning")]);
    wait_for("its text goes", || kept(&id).is_none());
}

/// `program` is what a woken agent runs here: it notes each start in
/// `starts` and each line it gets in `got`.
fn wake_program(dir: &std::path::Path, program: &str) -> [k2_core::test_env::EnvVar; 2] {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("folder");
    let script = format!("#!/bin/sh\necho start >> '{0}/starts'\nexec /usr/bin/tee -a '{0}/got'\n", dir.display());
    k2_core::test_env::write_executable(&bin.join(program), &script);
    [k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &bin), k2_core::test_env::EnvVar::set("K5_WAKE_HEADLESS_TEST_COMMAND", program)]
}

fn lines_of(dir: &std::path::Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect()
}

/// The receiver's session has ended by the next start. Sent to it by name, a
/// connected agent's message and a login's Thread message wake it and arrive
/// once; an agent's that isn't connected starts and types nothing, its
/// record says it failed, and the inbox stays empty.
#[test]
fn an_entry_without_sender_field_goes_to_the_name_once_its_session_ended() {
    #[derive(Debug, PartialEq)]
    enum From {
        Connected,
        Stranger,
        Login,
    }
    for from in [From::Connected, From::Stranger, From::Login] {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (rig, dir) = workspace_rig("claude");
        // A login writes only to an AI program known by its name.
        let _program = wake_program(&rig.dir, if from == From::Login { "claude" } else { "cat" });
        let (ws, name) = workspace_in(&dir);
        {
            let db = k2_core::db::shared();
            db.lock().execute("UPDATE projects SET agent_mode = 'manager', agent_enabled = 1 WHERE id = ?1", [&ws]).expect("it has an agent");
        }
        let (id, body, text) = if from == From::Login {
            (uuid::Uuid::new_v4().to_string(), THREAD_HELD_WITHOUT_SENDER, format!("[from ben] [thread:{name}] good morning"))
        } else {
            let sender_ws = uuid::Uuid::new_v4().to_string();
            connected_sender(&sender_ws, &dir);
            if from == From::Stranger {
                disconnect();
            }
            let id = deliveries::new_id();
            insert_held_record(&rig, &sender_ws, &name, Some(&ws), &id);
            let text = format!("[from sales · {id}] please rebase");
            (id, HELD_WITHOUT_SENDER, text)
        };
        insert_journal_entry(&rig, &dir, &name, &id, body);
        crate::v2_session_map::unregister(&rig.key);
        rig.live.0.kill();
        assert_eq!(restart(&rig), 1, "{from:?}: it waits again");
        wait_for("the message ends", || kept(&id).is_none());
        let woken = crate::session_lookup::lookup_any(&ws);
        std::thread::sleep(Duration::from_millis(1500));
        let (starts, got) = (lines_of(&rig.dir, "starts").len(), lines_of(&rig.dir, "got"));
        if let Some(l) = &woken {
            crate::v2_session_map::unregister(&ws);
            l.0.kill();
        }
        if from == From::Stranger {
            assert_eq!((woken.is_some(), starts, got), (false, 0, vec![]), "nobody is woken");
            let d = row(&id);
            assert_eq!((d.state.as_deref(), d.delivered), (Some("failed"), false), "{d:?}");
            assert!(!deliveries::in_inbox(&d), "{d:?}");
        } else {
            assert_eq!((woken.is_some(), starts, got), (true, 1, vec![text]), "{from:?}: it arrives once");
        }
        if from == From::Connected {
            let d = row(&id);
            assert_eq!((d.state.as_deref(), d.delivered, d.woke), (Some("typed_in"), true, Some(true)), "{d:?}");
        }
        assert!(k2_core::inbox::search(&dir, "from").is_empty(), "{from:?}: nothing in the inbox");
    }
}

/// Sent by the session's id: an ended session's id names nobody, so a
/// connected agent's message is kept in the receiver's inbox.
#[test]
fn an_entry_without_sender_field_goes_to_the_inbox_when_its_address_ended() {
    let _home = k2_core::test_env::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (rig, dir) = workspace_rig("claude");
    let _program = wake_program(&rig.dir, "cat");
    let sender_ws = uuid::Uuid::new_v4().to_string();
    connected_sender(&sender_ws, &dir);
    let id = deliveries::new_id();
    insert_held_record(&rig, &sender_ws, &rig.id(), None, &id);
    insert_journal_entry(&rig, &dir, &rig.id(), &id, HELD_WITHOUT_SENDER);
    crate::v2_session_map::unregister(&rig.key);
    rig.live.0.kill();
    assert_eq!(restart(&rig), 1, "it waits again");
    wait_for("the message ends", || kept(&id).is_none());
    assert!(deliveries::in_inbox(&row(&id)), "{:?}", row(&id));
    assert_eq!(k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).len(), 1);
    assert_eq!(lines_of(&rig.dir, "starts"), Vec::<String>::new(), "nobody is woken");
}

#[test]
fn a_restart_while_held_still_delivers_once_and_in_order() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, a) = send_recorded(&rig, "first");
    let (_, b) = send_recorded(&rig, "second");
    assert_eq!(restart(&rig), 2, "both wait again");
    assert_untouched(&rig, "still open after the restart");
    rig.scene("idle");
    assert_eq!(rig.wait_received(2), vec![format!("[from sales · {a}] first"), format!("[from sales · {b}] second")]);
    wait_for("both outcomes", || row(&a).delivered && row(&b).delivered);
}

/// The daemon was away, and the agent's question can still stand there. On
/// a screen nobody can read not one byte goes in, for what waited and for
/// what comes; with the input box each goes in once. However long it was
/// away; whether it could save the activity row (a crash can't); for a
/// question the row knew of, or only the screen showed; and also when no
/// message waited.
#[test]
fn a_restart_of_any_length_forgets_no_open_question() {
    struct Case {
        minutes: i64,
        saved: bool,
        on_the_row: bool,
        held_before: bool,
    }
    let all = Case { minutes: 11, saved: true, on_the_row: true, held_before: true };
    let cases = [
        Case { saved: false, ..all },
        Case { held_before: false, ..all },
        Case { on_the_row: false, ..all },
        Case { on_the_row: false, minutes: 1, ..all },
        Case { minutes: 1, ..all },
        all,
    ];
    for Case { minutes, saved, on_the_row, held_before } in cases {
        let what = format!("away {minutes} min, saved {saved}, on the row {on_the_row}, held before {held_before}");
        let _db = k2_core::db::scoped_for_test();
        let (mut rig, _dir) = workspace_rig("claude");
        wait_for("the agent was ready once", || {
            crate::prompt_gate::look(&rig.live);
            crate::prompt_gate::proven(&rig.live)
        });
        if on_the_row {
            rig.scene("other");
            crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook("permission"));
        } else {
            rig.scene("rm");
        }
        let mut want = Vec::new();
        if held_before {
            let (answer, id) = send_recorded(&rig, "first");
            assert_held(&answer);
            let db = k2_core::db::shared();
            db.lock().execute("UPDATE delivery_journal SET queued_at = queued_at - ?2 WHERE id = ?1", rusqlite::params![id, minutes * 60_000]).expect("the clock goes on");
            want.push(format!("[from sales · {id}] first"));
        }
        testing::stop(&rig.id());
        if !on_the_row {
            rig.scene("other");
        }
        crate::activity_store::away_for_tests(&rig.id(), minutes * 60_000, saved);
        assert_eq!(restart(&rig), usize::from(held_before), "{what}");

        assert!(crate::prompt_gate::proven(&rig.live), "{what}: not held for being new");
        let row = crate::activity_store::row_json(&rig.id()).expect("row");
        assert_eq!(row["display"], "waiting", "{what}: {row}");
        let (answer, id) = send_recorded(&rig, "second");
        assert_held(&answer);
        want.push(format!("[from sales · {id}] second"));
        std::thread::sleep(Duration::from_millis(2_500));
        assert_eq!(rig.bytes(), "", "{what}: not one byte; the screen:\n{}", rig.screen());

        rig.scene("idle");
        assert_eq!(rig.wait_received(want.len()), want, "{what}: once each, in order");
        wait_for("the row to end its wait", || crate::activity_store::row_json(&rig.id()).expect("row")["display"] != "waiting");
    }
}

/// After a restart the agent can still be running in k2-ptyd and not be
/// adopted yet. Its held message waits for that: it isn't given up, and it
/// wakes no second session.
#[cfg(unix)]
#[test]
fn a_session_not_adopted_yet_is_waited_for() {
    use k2_core::terminal::ptyd::adopt;
    let _scan = crate::session_liveness::SCAN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "still there?");
    // The new daemon: ptyd reports the session, the map doesn't have it.
    testing::stop(&rig.id());
    crate::v2_session_map::forget_for_tests(&rig.key);
    adopt::set_scan_for_tests(adopt::Scan {
        running: vec![k2_ptyd::proto::SessionInfo {
            sid: rig.id(),
            pid: 1,
            state: k2_ptyd::proto::SessionState::Running,
            cols: 100,
            rows: 30,
            ring_start: 0,
            ring_end: 0,
            started_at: 0,
            meta: serde_json::Value::Null,
        }],
        exited: vec![],
        skipped: None,
    });
    assert_eq!(restart(&rig), 1);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "it waits for the adoption");
    assert!(k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty(), "not given up");
    // Adopted, late: the same session, its prompt answered meanwhile.
    crate::v2_session_map::register(rig.key.clone(), rig.live.0.clone());
    adopt::mark_settled(&rig.id());
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![format!("[from sales · {id}] still there?")]);
    adopt::reset_for_tests();
}

/// A restart in the middle of the typing: it may have arrived, so it is
/// never typed again; the inbox has it and says so.
#[test]
fn a_restart_while_typing_goes_to_the_inbox_not_the_terminal() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "half typed");
    testing::stop(&rig.id());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(journal::mark_started(&conn, &id, 1).expect("mark"));
    }
    assert_eq!(restart(&rig), 1);
    rig.scene("idle");
    wait_for("the inbox item", || !k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty());
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(r.state.as_deref(), Some("failed"));
    assert!(r.reason.as_deref().is_some_and(|w| w.contains("restarted while it was being typed in")), "{:?}", r.reason);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(rig.received(), Vec::<String>::new(), "never typed");
}

#[test]
fn after_24_hours_it_is_in_the_inbox_and_the_row_says_so() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "nobody answered");
    let marker = format!("delivery-id: {id}");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS - 60_000);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "inside its 24 hours");
    testing::age(&rig.id(), 120_000);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered, r.reason.as_deref(), deliveries::in_inbox(&r)),
        (Some("failed"), false, Some(msg_hold::Landed::Inbox.reason(msg_hold::HELD_TOO_LONG).as_str()), true)
    );
    let items = k2_core::inbox::search(&dir, &marker);
    assert_eq!(items.len(), 1, "one item: {items:?}");
    assert_eq!(items[0].title, "Message from sales");
    assert!(!k2_core::inbox::search(&dir, "nobody answered").is_empty(), "with its whole text");
    assert_eq!(kept(&id), None);
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.received(), Vec::<String>::new(), "the inbox has it: never typed as well");
}

/// Two from one sender whose 24 hours end together: the inbox has both, each
/// with its own text, as both rows say.
#[test]
fn two_from_one_sender_given_up_together_are_both_in_the_inbox() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let sent: Vec<(String, String)> = ["the first text", "the second text"].iter().map(|t| (send_recorded(&rig, t).1, t.to_string())).collect();
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    for (id, text) in &sent {
        wait_for("the outcome", || row(id).finished_at_ms.is_some());
        let r = row(id);
        assert!(deliveries::in_inbox(&r), "{:?}", r.reason);
        let items = k2_core::inbox::search(&dir, &format!("delivery-id: {id}"));
        assert_eq!(items.len(), 1, "{id} is in the inbox, as its row says: {:?}", r.reason);
        let cover = std::fs::read_to_string(k2_core::inbox::inbox_root(&dir).join(&items[0].filename)).expect("its cover");
        assert!(cover.contains(text.as_str()), "{cover}");
    }
    assert_eq!(k2_core::inbox::list_root(&dir).len(), 2);
}

/// A crash between the inbox item and the outcome: the next boot finds its
/// own item by the delivery id and writes the outcome, with no second item.
#[test]
fn a_crash_after_the_inbox_item_leaves_one_item() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "once only");
    let marker = format!("delivery-id: {id}");
    k2_core::inbox::compose(&dir, "Message from sales", &format!("once only\n\n<!-- {marker} -->"), None, Some("msg"), Some("sales")).expect("its item");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    assert_eq!(k2_core::inbox::search(&dir, &marker).len(), 1);
    assert!(deliveries::in_inbox(&row(&id)));
}

/// No workspace to write in: it reached nowhere, and the row says to send
/// it again.
#[test]
fn with_no_inbox_either_the_row_says_send_it_again() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "to nobody");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(r.reason.as_deref(), Some(msg_hold::Landed::Nowhere.reason(msg_hold::HELD_TOO_LONG).as_str()));
    assert!(!deliveries::in_inbox(&r));
}

/// An inbox that can't be written is tried again: nothing is final, and
/// the text stays, until it can or 24 hours more have passed.
#[test]
fn an_inbox_that_cannot_be_written_is_tried_again_before_anything_is_final() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "the disk is full");
    // The workspace is registered and its folder is away.
    let away = dir.with_extension("away");
    std::fs::rename(&dir, &away).expect("move the folder away");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the move to the inbox to begin", || row(&id).reason.as_deref() == Some(msg_hold::MOVING_REASON));
    std::thread::sleep(Duration::from_millis(1200));
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.finished_at_ms), (Some("held_at_prompt"), None), "nothing is final yet");
    assert!(kept(&id).is_some(), "the text is still kept");
    std::fs::rename(&away, &dir).expect("the folder is back");
    testing::age(&rig.id(), 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    assert!(deliveries::in_inbox(&row(&id)));
}

/// The session ended with the prompt open: nothing is typed anywhere, and
/// the message is in the inbox.
#[test]
fn a_session_that_ends_sends_its_messages_to_the_inbox() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "are you there");
    crate::v2_session_map::unregister(&rig.key);
    rig.live.0.kill();
    wait_for("the inbox item", || !k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty());
}

// ── Every path, and the ones that don't wait ─────────────────────────

/// What fires again and again waits once.
#[test]
fn a_heartbeat_that_fires_all_night_waits_once() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    for _ in 0..4 {
        let tag = crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
        assert_eq!(workspace_msg::deliver_heartbeat_wake(&rig.live, "Check the queue.", None, &tag), Ok(workspace_msg::Reached::Waits));
    }
    assert_eq!(testing::count(&rig.id()), 1);
    assert_untouched(&rig, "a prompt is open");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["Check the queue.".to_string()]);
}

/// Notices and signals from the awareness bus take the same road.
#[test]
fn notices_and_signals_wait_too() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let notice = format!("[{}] This chat's address is now sales/reviewer", k2_core::brand::CLI_NAME);
    assert!(workspace_msg::inject_notice(&rig.live, &notice));
    assert_eq!(workspace_msg::type_signal(&rig.live, "[ops] [status] deployed"), Ok(()));
    let said = workspace_msg::send_message_to_session(&rig.id(), "owner", "the handoff");
    assert!(said.success && said.held(), "{said:?}");
    assert_untouched(&rig, "a prompt is open");
    rig.scene("idle");
    assert_eq!(
        rig.wait_received(3),
        vec![notice, "[ops] [status] deployed".to_string(), "[from owner] the handoff".to_string()]
    );
}

/// So do the signals queued for an agent that had no session: its CLI may
/// ask something as it starts.
#[test]
fn queued_signals_wait_for_a_question_at_the_start() {
    use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let root = rig.dir.join("pending");
    let _old = k2_core::test_env::EnvVar::remove("K2SO_PENDING_LIVE_ROOT");
    let _root = k2_core::test_env::EnvVar::set("K5_PENDING_LIVE_ROOT", &root);
    let agent = |name: &str| AgentAddress::Agent { workspace: WorkspaceId("ws-1".into()), name: name.into() };
    let signal = AgentSignal::new(agent("ops"), agent("sales"), SignalKind::Msg { text: "deployed".into() });
    crate::pending_live::enqueue(&signal, &rig.key).expect("queue the signal");
    assert_eq!(crate::spawn::type_queued_signals(&rig.live, &rig.key), 1);
    assert_untouched(&rig, "a question is open");
    assert_eq!(rig.bytes(), "", "not one byte");
    rig.scene("idle");
    let got = rig.wait_received(1);
    assert!(got.len() == 1 && got[0].contains("deployed"), "{got:?}");
}

/// The compose box, a CLI command and an API prompt are refused, as they
/// were for the prompts K2 knew: the person still has their words.
#[test]
fn the_compose_box_is_refused_and_keeps_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let r = workspace_msg::send_message_to_session_with_command(&rig.id(), "owner", "yes do it", "").expect("no command");
    assert_eq!((r.success, r.reason.as_deref(), r.held()), (false, Some("hitl_gate_open"), false));
    assert_eq!(workspace_msg::inject_cli_command(&rig.live.session_id(), "/model opus"), Err("hitl_gate_open"));
    assert!(!workspace_msg::inject_raw_into_session(&rig.live.session_id(), "a prompt", Duration::ZERO));
    let r = held_messages::refusing(|| deliver_live(&rig.id(), "space chat", "chat", "", false, DEFAULT_WAKE_TIMEOUT));
    assert_eq!((r.success, r.reason.as_deref()), (false, Some("hitl_gate_open")));
    assert_untouched(&rig, "a prompt is open");
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
}

/// Its text is in the input box when the prompt opens: its Enter follows
/// the answer, for a send that otherwise never waits too.
#[test]
fn a_refused_kind_of_send_still_gets_its_enter_once_its_text_is_in() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let r = workspace_msg::send_message_to_session_with_command(&rig.id(), "owner", "run the tests", "").expect("no command");
    assert!(r.success, "{r:?}");
    assert_untouched(&rig, "the prompt opened before Enter");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from owner] run the tests".to_string()]);
}

/// A new session shows neither a question nor the input box: it may ask
/// something K2 doesn't know, so nothing is typed on a guess. The message
/// goes in when the input box comes.
#[test]
fn a_new_sessions_unknown_screen_is_never_typed_into() {
    for kind in ["claude", "codex"] {
        holds_then_delivers_once(kind, "other");
    }
}

/// An agent that has run a turn gets its messages whatever its screen looks
/// like: its CLI may have redrawn its input box in an update.
#[test]
fn an_agent_with_a_past_turn_gets_its_message_on_an_unknown_screen() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    for hook in ["start", "stop"] {
        crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook(hook));
    }
    let answer = send(&rig, "hello");
    assert_eq!((answer["success"].as_bool(), answer["state"].as_str() == Some("held_at_prompt")), (Some(true), false), "{answer}");
    assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()]);
    // A question K2 knows still holds.
    rig.scene("rm");
    assert_held(&send(&rig, "and this"));
    // It isn't over because the screen can't be read any more; with the
    // input box, or the agent's next turn, it is.
    for over in ["box", "turn"] {
        rig.scene("other");
        std::thread::sleep(Duration::from_millis(2_500));
        assert_eq!(rig.received().len(), if over == "box" { 1 } else { 2 }, "{over}: the question may still be open");
        if over == "box" {
            rig.scene("idle");
            assert_eq!(rig.wait_received(2).len(), 2, "{over}");
            rig.scene("rm");
            assert_held(&send(&rig, "and that"));
        } else {
            crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook("stop"));
            assert_eq!(rig.wait_received(3).len(), 3, "{over}");
        }
    }
}

/// A new version of the CLI draws its input box another way (Codex: the row
/// under it), and K2 doesn't recognize it any more. An agent at work gets its
/// messages while nobody is asked; one that asked gets them once
/// its own events say that is over.
#[test]
fn a_changed_input_box_stops_no_messages() {
    use k2_core::activity::{prompt_screen::ScreenSays, Evidence};
    let _db = k2_core::db::scoped_for_test();
    for kind in ["claude", "codex"] {
        let mut rig = Rig::start(kind);
        for hook in ["start", "stop"] {
            crate::activity_store::apply(&rig.id(), Evidence::LegacyHook(hook));
        }
        rig.scene("newbox");
        let look = crate::prompt_gate::look(&rig.live);
        assert_eq!((look.says, look.open), (ScreenSays::Unknown, None), "{kind}: not recognized; the screen:\n{}", rig.screen());
        let answer = send(&rig, "hello");
        assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{kind}: {answer}");
        assert_eq!(rig.wait_received(1), ["[from sales] hello"], "{kind}");

        crate::activity_store::apply(&rig.id(), Evidence::LegacyHook("permission"));
        assert_held(&send(&rig, "and this"));
        crate::activity_store::apply(&rig.id(), Evidence::LegacyHook("stop"));
        assert_eq!(rig.wait_received(2)[1], "[from sales] and this", "{kind}");
    }
}

/// Claude's input box with a person's own status line under it that reads
/// like a question, all the way from the terminal (which cuts off spaces at
/// a row's end, the no-break one too): it is seen empty and with a draft in
/// it, and the message goes in though the row still says somebody waits.
#[test]
fn a_status_line_that_reads_like_a_question_holds_nothing() {
    use k2_core::activity::{prompt_screen::ScreenSays, Evidence};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("status");
    let sees_box = |rig: &Rig| matches!(crate::prompt_gate::look(&rig.live).says, ScreenSays::InputBox { .. });
    assert!(sees_box(&rig), "empty; the screen:\n{}", rig.screen());
    // The row says somebody waits; the box says nobody is asked.
    crate::activity_store::apply(&rig.id(), Evidence::LegacyHook("permission"));
    assert!(send(&rig, "hello")["success"].as_bool().expect("success"));
    assert_eq!(rig.wait_received(1), ["[from sales] hello"]);
    rig.live.write(b"a draft").expect("a person types");
    wait_for("the draft", || rig.screen().contains("❯\u{a0}a draft"));
    assert!(sees_box(&rig), "with a draft; the screen:\n{}", rig.screen());
}

/// A spinner in the title (a CLI that checks for updates or signs in) is no
/// sign of life: nothing is typed into what it shows next.
#[test]
fn a_title_is_no_proof_that_an_agent_has_started() {
    use k2_core::activity::{Evidence, TitleSignal};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    for t in [TitleSignal::Working, TitleSignal::Idle] {
        crate::activity_store::apply(&rig.id(), Evidence::Title(t));
    }
    assert_held(&send(&rig, "hello"));
    assert_untouched(&rig, "only a title so far");
}

/// An input box seen for one look proves nothing: a menu can look like one
/// while it is drawn.
#[test]
fn an_input_box_counts_on_the_second_look() {
    let mut rig = Rig::start("codex");
    rig.scene("idle");
    let seen = crate::prompt_gate::look(&rig.live);
    assert!(seen.unclear && !crate::prompt_gate::proven(&rig.live), "once");
    rig.scene("other");
    crate::prompt_gate::look(&rig.live);
    rig.scene("idle");
    assert!(crate::prompt_gate::look(&rig.live).unclear, "not in a row");
    std::thread::sleep(Duration::from_millis(400));
    assert!(!crate::prompt_gate::look(&rig.live).unclear && crate::prompt_gate::proven(&rig.live), "twice in a row");
}

/// So does one whose input box was recognized once.
#[test]
fn an_agent_seen_ready_once_gets_its_message_on_an_unknown_screen() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("codex");
    send(&rig, "one");
    assert_eq!(rig.wait_received(1).len(), 1);
    rig.scene("other");
    send(&rig, "two");
    assert_eq!(rig.wait_received(2), vec!["[from sales] one".to_string(), "[from sales] two".to_string()]);
}

/// Any sign of life lets a waiting message go, with the screen as it was.
#[test]
fn a_hook_lets_a_new_sessions_message_go() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    assert_held(&send(&rig, "hello"));
    assert_untouched(&rig, "nothing known yet");
    crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook("stop"));
    assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()]);
}

const REASON: &str = "state_reason";

/// A CLI K2 knows whose start screen it doesn't (a newer version, a wrapper
/// by its name): where nothing is asked, its message goes in after a short wait,
/// text and Enter as ever, and its sender was told why it waited.
#[test]
fn an_unknown_start_screen_holds_only_for_its_start() {
    let _db = k2_core::db::scoped_for_test();
    for scene in ["other", "prose"] {
        let mut rig = Rig::start("claude");
        rig.scene(scene);
        let answer = send(&rig, "hello");
        assert_held(&answer);
        assert_eq!(answer[REASON], msg_hold::HELD_WHILE_STARTING, "{scene}: {answer}");
        assert_untouched(&rig, "inside its wait");
        crate::prompt_gate::quiet_longer(&rig.live, crate::prompt_gate::STARTS_WITHIN);
        assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()], "{scene}");
        assert!(send(&rig, "and this").get("state").is_none(), "{scene}: the next one waits for nothing");
        assert_eq!(rig.wait_received(2).len(), 2, "{scene}");
    }
}

/// While a menu is on the screen, also one K2 doesn't know, messages wait
/// without a limit. All say the same reason, and another one once the menu is
/// gone: then its wait starts.
#[test]
fn an_unknown_menu_holds_while_it_shows_and_the_wait_starts_after_it() {
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("menu");
    let (first, a) = send_recorded(&rig, "first");
    let (second, b) = send_recorded(&rig, "second");
    assert_eq!((&first[REASON], &second[REASON]), (&msg_hold::HELD_AT_PROMPT.into(), &msg_hold::HELD_AT_PROMPT.into()));
    crate::prompt_gate::quiet_longer(&rig.live, crate::prompt_gate::STARTS_WITHIN * 10);
    assert_untouched(&rig, "the menu still shows");
    rig.scene("other");
    let starting = |id: &str| row(id).reason.as_deref() == Some(msg_hold::HELD_WHILE_STARTING);
    wait_for("both to say what they wait for now", || starting(&a) && starting(&b));
    assert_eq!(send_recorded(&rig, "third").0[REASON], msg_hold::HELD_WHILE_STARTING);
    assert_untouched(&rig, "its wait has only begun");
    crate::prompt_gate::quiet_longer(&rig.live, crate::prompt_gate::STARTS_WITHIN);
    let got = rig.wait_received(3);
    assert!(got.len() == 3 && got[0].ends_with("first") && got[1].ends_with("second") && got[2].ends_with("third"), "once each, in order: {got:?}");
}

/// A message held behind another one waits for the same thing: its sender is
/// told the first one's reason, whatever the screen shows in between (the
/// first waits a moment more for its turn).
#[test]
fn a_message_behind_another_says_the_first_ones_reason() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    assert_eq!(send(&rig, "first")[REASON], msg_hold::HELD_WHILE_STARTING);
    let id = rig.id();
    let behind = |asks: bool| {
        held_messages::hold(held_messages::Hold {
            session: &id,
            payload: "second",
            untrusted: false,
            typed: false,
            submit_only: false,
            submit_from: 0,
            address: None,
            wake: false,
            from: "sales",
            via: "msg",
            delivery_id: None,
            attempts: None,
            asks,
            why: None,
            known: false,
        })
    };
    assert_eq!(behind(true), Some(false), "behind one that waits for the start");
    crate::prompt_gate::quiet_longer(&rig.live, crate::prompt_gate::STARTS_WITHIN);
    assert_eq!(rig.wait_received(2).len(), 2);
}

/// A program K2 has no screen rules for (a person's own script, another CLI)
/// is never held for its start.
#[test]
fn a_program_without_screen_rules_gets_its_message_at_once() {
    let _db = k2_core::db::scoped_for_test();
    for kind in ["my-agent", "opencode"] {
        let mut rig = Rig::start(kind);
        rig.scene("other");
        let answer = send(&rig, "hello");
        assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{kind}: {answer}");
        assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()], "{kind}");
    }
}

/// Under a caller that refuses holds, a typed hold (its text was already in
/// the box when the prompt opened) keeps its delivery id, since it still
/// owns the row: the row says held, its text is journaled, and the release
/// finishes it `typed_in`, delivered.
#[test]
fn v5_a_typed_hold_under_a_refusing_caller_keeps_its_row() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("trap");
    let (_, id) = held_messages::refusing(|| send_recorded(&rig, "run the tests"));
    assert_untouched(&rig, "the prompt opened before Enter");
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.delivered), (Some("held_at_prompt"), false), "held, on its own row");
    assert!(kept(&id).is_some(), "journaled (not a Postal message with a stored file)");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1, "its Enter, once");
    wait_for("the release's outcome", || row(&id).delivered);
    assert_eq!(row(&id).state.as_deref(), Some("typed_in"));
    assert_eq!(kept(&id), None);
}

/// The activity row alone holds: the agent waits on a person, on a screen
/// K2 can't read as its prompt or its input box.
#[test]
fn a_waiting_row_holds_on_a_screen_nothing_recognises() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook("permission"));
    assert_held(&send(&rig, "hello"));
    assert_untouched(&rig, "the row says it waits on a person");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()], "the input box wins over a row that missed its end");
}

// ── 0357: the workspace's switch ("Messages wait while the agent asks something") ──
// These run on the process-wide test database: the held queue's own thread
// reads the switch there.

fn set_hold(dir: &std::path::Path, on: bool) {
    let body = serde_json::json!({ "project": dir.to_string_lossy(), "fields": { "hold_messages_at_prompt": if on { "1" } else { "0" } } });
    let r = crate::workspace_routes::handle_workspace_set(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

/// Off: every message goes straight in, as before 0.47.5. At Claude's rm
/// prompt its text and Enter go in (and answer the prompt, the fault the
/// hold exists for), nothing waits and no state says held.
#[test]
fn with_the_hold_off_a_message_goes_straight_in_as_before() {
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, false);
    rig.scene("rm");
    let answer = send(&rig, "please rebase");
    assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{answer}");
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
    wait_for("the Enter at the prompt", || rig.events().contains(&Event::Answered));
}

/// On, the default: the same message waits.
#[test]
fn with_the_hold_on_by_default_a_message_waits() {
    let (mut rig, dir) = workspace_rig("claude");
    let project = crate::activity_store::project_for_cwd(&dir.to_string_lossy()).expect("registered").0;
    assert!(k2_core::workspace::settings::hold_messages_at_prompt(&project), "on by default");
    rig.scene("rm");
    assert_held(&send(&rig, "please rebase"));
    assert_untouched(&rig, "a prompt is open");
}

/// Turned off while messages wait: they go in now, in order, the old way
/// (the first answers the prompt, the second is a message), and the log
/// says why.
#[test]
fn turning_the_hold_off_sends_what_waits_in_order_the_old_way() {
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (a, first) = send_recorded(&rig, "first");
    let (b, second) = send_recorded(&rig, "second");
    assert_held(&a);
    assert_held(&b);
    assert_untouched(&rig, "a prompt is open");
    set_hold(&dir, false);
    wait_for("both outcomes", || row(&first).delivered && row(&second).delivered);
    assert_eq!(rig.wait_received(1), vec![format!("[from sales · {second}] second")], "the second as a message");
    let ev = rig.events();
    let answered = ev.iter().position(|e| *e == Event::Answered).expect("the first answered the prompt, as before 0.47.5");
    assert!(ev[..answered].iter().any(|e| matches!(e, Event::Key(h) if h.contains(&hex("first")))), "the first went in first: {ev:?}");
    for id in [&first, &second] {
        let r = row(id);
        assert_eq!((r.state.as_deref(), r.branch.as_deref()), (Some("typed_in"), Some(held_messages::BRANCH_TURNED_OFF)), "{id}");
    }
    assert_eq!(testing::count(&rig.id()), 0);
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// A view attaching at another size resizes the agent's terminal, and the
/// daemon clears its screen for the repaint. A CLI that repaints only on its
/// next input (this fake one) leaves it blank, while its prompt is still
/// open: the hold judges the picture from before the resize, so the prompt
/// still holds, and an idle prompt still lets the message go.
#[test]
fn a_resize_that_blanks_the_screen_never_hides_an_open_prompt() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    settled(&rig);
    // Fewer rows than the rig's 30: a taller screen would pull the fake's
    // earlier frames back out of the scrollback.
    rig.live.0.resize(39, 20);
    assert!(
        rig.live.visible_text_rows().iter().all(|r| r.trim().is_empty()),
        "the resize cleared the screen; the fake CLI hasn't repainted. The screen ({} resize(s), events {:?}):\n{}",
        rig.live.0.resize_generation(),
        rig.events(),
        rig.screen()
    );
    assert_eq!(crate::prompt_gate::open_prompt_in(&rig.live), Some(crate::prompt_gate::OpenPrompt::Screen), "the prompt from before the resize is still open");
    let answer = send(&rig, "please rebase");
    assert_untouched(&rig, "the prompt is still open behind a blank screen");
    assert_held(&answer);
    rig.live.0.kill();

    let mut idle = Rig::start("claude");
    idle.scene("idle");
    settled(&idle);
    idle.live.0.resize(39, 20);
    assert_eq!(crate::prompt_gate::open_prompt_in(&idle.live), None, "an idle prompt before the resize is not a prompt");
}

/// Wait until the rig's whole scene is on the screen and nothing more comes
/// (`Rig::scene` waits for its first row only): a resize after this clears
/// a finished picture, and the fake CLI never draws again by itself.
fn settled(rig: &Rig) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last = rig.screen();
    let mut still_since = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let now = rig.screen();
        if now != last {
            last = now;
            still_since = Instant::now();
        } else if still_since.elapsed() >= Duration::from_millis(400) && !now.trim().is_empty() {
            return;
        }
        assert!(Instant::now() < deadline, "the fake CLI never settled:\n{last}");
    }
}

// ── The agent is retired while messages wait ─────────────────────────

fn agent(name: &str) -> (String, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("k2-held-from-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("folder");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, name, dir.to_string_lossy()]).expect("project");
    (id, dir)
}

/// The id of the workspace at `dir`, retired: only its row, as if the rest of
/// the retire hadn't come yet.
fn retire_row(dir: &std::path::Path) -> String {
    use k2_core::agent_retirement as ar;
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id: String = conn.query_row("SELECT id FROM projects WHERE path = ?1", [dir.to_string_lossy()], |r| r.get(0)).expect("its id");
    let row = ar::Retirement { project_id: id.clone(), retired_at: 1, retired_by: "t".into(), door: "login".into(), note: "ask ops".into(), successor: String::new() };
    ar::set(&conn, &row, &[]).expect("retire");
    id
}

fn send_from(rig: &Rig, sender: &str, text: &str) -> String {
    let from = crate::hire_routes::Sender { workspace_id: Some(sender.to_string()), via: "passport", actor: "agent:sales".into(), on_behalf_of: None };
    let (r, id) = crate::hire_routes::deliver_recorded(&rig.id(), text, "sales", "", true, DEFAULT_WAKE_TIMEOUT, "msg", &from);
    assert_held(&serde_json::to_value(&r).expect("answer"));
    id.expect("recorded")
}

fn assert_answered(rig: &mut Rig, dir: &std::path::Path, from: &std::path::Path, id: &str) {
    wait_for("the outcome", || row(id).state.as_deref() == Some("failed"));
    let r = row(id);
    assert_eq!((r.delivered, r.reason.as_deref()), (false, Some("agent_retired")));
    assert!(r.hint.as_deref().is_some_and(|h| h.contains("no longer works here") && h.contains("ask ops")), "{r:?}");
    assert!(kept(id).is_none(), "nothing waits any more");
    wait_for("the sender's note", || k2_core::inbox::list_root(from).iter().any(|i| i.source == "agent-retired"));
    assert_eq!(k2_core::inbox::list_root(from).iter().filter(|i| i.source == "agent-retired").count(), 1, "told once");
    assert!(!k2_core::inbox::search(dir, &format!("delivery-id: {id}")).is_empty(), "its words stay in the retired agent's inbox");
    // The prompt is answered now: still nothing.
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.received(), Vec::<String>::new(), "a retired agent is never typed into");
}

/// prd-retire-agent-v1 S1: a message held for a prompt when its agent is
/// retired is answered by the retire itself: its sender gets one note, its
/// row says agent_retired, and it is never typed. Bite: drop the note or the
/// outcome in `end_retired` (that the retire calls it: t8).
#[test]
fn retiring_answers_what_waits_for_a_prompt() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (from_id, from_dir) = agent("sales");
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let id = send_from(&rig, &from_id, "please rebase");
    let ws = retire_row(&dir);
    let ended = held_messages::end_for_retired(&ws);
    assert_eq!(ended.iter().map(|e| (e.id.as_str(), e.told)).collect::<Vec<_>>(), vec![(id.as_str(), true)]);
    assert_answered(&mut rig, &dir, &from_dir, &id);
}

/// The same when the retire didn't get to it (it was being looked at, or a
/// restart came between): the release meets the retirement and answers.
/// Bite: remove the check in `workspace_msg::type_held`.
#[test]
fn a_held_message_released_after_a_retire_is_answered_not_typed() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (from_id, from_dir) = agent("sales");
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let id = send_from(&rig, &from_id, "please rebase");
    retire_row(&dir);
    rig.scene("idle");
    assert_answered(&mut rig, &dir, &from_dir, &id);
}

/// One owner per message: a message to an agent pane session is
/// the pane's from the start. With a prompt open on the screen, the pane
/// route still decides first: nothing is typed, the pane's command queue
/// has it, and K2's hold keeps nothing for it (no waiting entry and no held
/// row in the delivery journal).
#[test]
fn a_pane_routed_message_leaves_no_held_entry() {
    let g = k2_core::db::scoped_for_test();
    let db = g.handle();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let sid = rig.id();
    {
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        k2_core::pane::sessions::mint_claim_in(&conn, &sid, now).expect("claim");
        conn.execute(
            "UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1",
            rusqlite::params![sid, now],
        )
        .expect("live");
        k2_core::pane::sessions::pty_cache::sync(&conn, &sid);
    }
    let r = deliver_live(&sid, "please rebase your branch", "sales", "", false, Duration::from_secs(1));
    assert!(r.pane.is_some(), "the pane route answered: {r:?}");
    assert!(!r.held(), "never K2's held state: {r:?}");
    assert_untouched(&rig, "a pane session is never typed into");
    assert_eq!(testing::count(&sid), 0, "nothing waits in K2's hold");
    let conn = db.lock();
    let lane = format!("{}{sid}", journal::HELD_LANE);
    let held: Vec<_> = journal::pending(&conn).expect("pending").into_iter().filter(|r| journal::is_held(r) && r.lane == lane).collect();
    assert!(held.is_empty(), "no held row in the delivery journal: {held:?}");
    let queued: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
    assert_eq!(queued, 1, "the pane's queue has it, once");
}

/// The rig's session as a live agent pane (no link: what it is sent waits
/// in its queue).
fn claim_pane(sid: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp_millis();
    k2_core::pane::sessions::mint_claim_in(&conn, sid, now).expect("claim");
    conn.execute(
        "UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1",
        rusqlite::params![sid, now],
    )
    .expect("live");
    k2_core::pane::sessions::pty_cache::sync(&conn, sid);
}

/// `talk --session <id>` as a message (the route's `as=message` with the
/// hold on): a pane session gets a `deliver` command, never keys typed
/// into its screen.
#[test]
fn talk_as_a_message_to_a_pane_session_is_a_deliver_and_types_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let r = workspace_msg::type_message(&rig.live, "please rebase your branch");
    assert!(r.pane.is_some(), "the pane route answered: {r:?}");
    assert!(!r.held(), "never K2's held state: {r:?}");
    assert_untouched(&rig, "a pane session is never typed into");
    assert_eq!(testing::count(&sid), 0, "nothing waits in K2's hold");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let queued: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
    assert_eq!(queued, 1, "the pane's queue has it, once");
}

/// A held message sent again to its address (its session gone) that
/// reaches a pane session goes under its own delivery row's id, and that
/// row takes the pane's state: `msg verify` follows it.
#[test]
fn a_held_message_sent_again_to_a_pane_session_settles_its_own_row() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    claim_pane(&sid);
    workspace_msg::send_held(&sid, "please rebase", false, false, Some(&id));
    assert_untouched(&rig, "a pane session is never typed into");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND delivery_id = ?2", [&sid, &id], |r| r.get(0))
            .expect("count");
        assert_eq!(n, 1, "the pane's queue has it under its own row's id");
    }
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered),
        (Some(k2_core::hire::deliveries::State::HeldInPane.as_str()), false),
        "the row says where it waits"
    );
}

/// The rig's session as a pane session in `state` (`stalled`: a delivery
/// answers at once, held; `dead`: refused at once, nothing queued).
fn pane_in_state(sid: &str, state: &str) {
    claim_pane(sid);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE pane_sessions SET state = ?2 WHERE session_id = ?1", rusqlite::params![sid, state]).expect("state");
    k2_core::pane::sessions::pty_cache::sync(&conn, sid);
}

/// Through the route itself: `talk --session <id>` as a message to a pane
/// session is a `deliver` even with the workspace's hold switch off; no key
/// reaches its terminal.
#[test]
fn talk_as_a_message_to_a_pane_session_with_the_hold_off_types_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, false);
    rig.scene("idle");
    let sid = rig.id();
    assert!(!workspace_msg::hold_on(&rig.live), "the hold is off here");
    pane_in_state(&sid, "stalled");
    let params: std::collections::HashMap<String, String> =
        [("id", sid.as_str()), ("message", "please rebase your branch"), ("as", "message")].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let r = crate::terminal_routes::handle_write(&params);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let answer: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(answer["state"].as_str(), Some("queued"), "the pane's answer: {answer}");
    assert_untouched(&rig, "a pane session is never typed into");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let queued: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
    assert_eq!(queued, 1, "the pane's queue has it, once");
}

/// `as=message` goes to a pane ahead of the trust-dialog check only where
/// the pane takes it itself. Here the raw CLI opens (its folder trust
/// dialog up) while the route waits for the pane, which refuses with the
/// raw reason: nothing is typed into the dialog, with the hold switch on or
/// off, and the route refuses as it does for any raw CLI that shows one.
fn talk_into_a_trust_dialog_after_the_raw_cli_opens(hold: bool) {
    use k2_core::pane::{commands, sessions};
    let g = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, hold);
    rig.scene("trust");
    let sid = rig.id();
    claim_pane(&sid);
    let pane = {
        let (sid, db) = (sid.clone(), g.handle());
        std::thread::spawn(move || {
            k2_core::db::with_scoped_handle(db, || {
                let deadline = Instant::now() + Duration::from_secs(10);
                loop {
                    {
                        let db = k2_core::db::shared();
                        let conn = db.lock();
                        let n: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
                        if n == 1 {
                            let now = chrono::Utc::now().timestamp_millis();
                            commands::take_unsent(&conn, &sid, 1, "r1", now).expect("sent");
                            assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now).expect("raw"), "the raw CLI has the PTY");
                            let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
                            commands::record_ack(&conn, &sid, 1, &refused, now + 1).expect("refused");
                            break;
                        }
                    }
                    assert!(Instant::now() < deadline, "the route never queued the message");
                    std::thread::sleep(Duration::from_millis(20));
                }
                crate::pane_deliveries::waiter::bump_session(&sid);
            })
        })
    };
    let params: std::collections::HashMap<String, String> =
        [("id", sid.as_str()), ("message", "please rebase your branch"), ("as", "message")].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let r = crate::terminal_routes::handle_write(&params);
    pane.join().expect("the pane's side");
    assert_untouched(&rig, "a trust dialog is never typed into");
    assert_eq!(r.status, "409 Conflict", "the trust-dialog refusal: {}", r.body);
    assert!(r.body.contains("trust_prompt_person_only"), "{}", r.body);
    assert_eq!(testing::count(&sid), 0, "nothing waits in the hold to be typed later");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(commands::kept_text(&conn, &sid, 1).expect("kept").is_none(), "the refusal's kept text is gone: never typed later");
}

/// The plain case: a pane session whose raw CLI is open, its folder trust
/// dialog up, and `as=message`: the trust-dialog check comes first, with
/// the hold switch on or off. Nothing typed, 409, nothing queued.
fn talk_to_a_raw_cli_showing_a_trust_dialog(hold: bool) {
    use k2_core::pane::sessions;
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, hold);
    rig.scene("trust");
    let sid = rig.id();
    claim_pane(&sid);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), chrono::Utc::now().timestamp_millis()).expect("raw"), "the raw CLI has the PTY");
    }
    let params: std::collections::HashMap<String, String> =
        [("id", sid.as_str()), ("message", "please rebase your branch"), ("as", "message")].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let r = crate::terminal_routes::handle_write(&params);
    assert_untouched(&rig, "a trust dialog is never typed into");
    assert_eq!(r.status, "409 Conflict", "the trust-dialog refusal: {}", r.body);
    assert!(r.body.contains("trust_prompt_person_only"), "{}", r.body);
    assert_eq!(testing::count(&sid), 0, "nothing waits in the hold");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let queued: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
    assert_eq!(queued, 0, "nothing queued for the pane");
}

/// The pane's refusal (the raw CLI opened) reaches the daemon before the
/// raw state does. `as=message` waits for the raw state before it hands the
/// message to the typed path, so that path sees the raw CLI and types it
/// once: never a second `deliver` queued to a pane that already gave the
/// screen to the raw CLI.
#[test]
fn talk_as_a_message_refused_before_the_raw_state_arrives_is_typed_once_and_queued_once() {
    use k2_core::pane::{commands, sessions};
    let g = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, true);
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let pane = {
        let (sid, db) = (sid.clone(), g.handle());
        std::thread::spawn(move || {
            k2_core::db::with_scoped_handle(db, || {
                let count = || -> i64 {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count")
                };
                let refuse = |seq: u64| {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    let now = chrono::Utc::now().timestamp_millis();
                    commands::take_unsent(&conn, &sid, seq, "r1", now).expect("sent");
                    let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
                    commands::record_ack(&conn, &sid, seq, &refused, now + 1).expect("refused");
                };
                let deadline = Instant::now() + Duration::from_secs(10);
                while count() < 1 {
                    assert!(Instant::now() < deadline, "the route never queued the message");
                    std::thread::sleep(Duration::from_millis(20));
                }
                // The refusal first; the raw state 300 ms later.
                refuse(1);
                crate::pane_deliveries::waiter::bump_session(&sid);
                std::thread::sleep(Duration::from_millis(300));
                {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), chrono::Utc::now().timestamp_millis()).expect("raw"), "the raw CLI has the PTY");
                }
                // A real pane refuses anything queued to it now; so does this
                // one, so a second command can't hang the route.
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until {
                    if count() >= 2 {
                        refuse(2);
                        crate::pane_deliveries::waiter::bump_session(&sid);
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        })
    };
    let params: std::collections::HashMap<String, String> =
        [("id", sid.as_str()), ("message", "please rebase your branch"), ("as", "message")].into_iter().map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let r = crate::terminal_routes::handle_write(&params);
    pane.join().expect("the pane's side");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let got = rig.wait_received(1);
    assert_eq!(got.len(), 1, "typed once: {got:?}");
    assert!(got[0].contains("please rebase your branch"), "{got:?}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let queued: i64 = conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1", [&sid], |r| r.get(0)).expect("count");
    assert_eq!(queued, 1, "one deliver only: the typed path saw the raw CLI");
}

#[test]
fn talk_to_a_raw_cli_showing_a_trust_dialog_types_nothing_with_the_hold_on() {
    talk_to_a_raw_cli_showing_a_trust_dialog(true);
}

#[test]
fn talk_to_a_raw_cli_showing_a_trust_dialog_types_nothing_with_the_hold_off() {
    talk_to_a_raw_cli_showing_a_trust_dialog(false);
}

#[test]
fn talk_into_a_trust_dialog_after_the_raw_cli_opens_types_nothing_with_the_hold_on() {
    talk_into_a_trust_dialog_after_the_raw_cli_opens(true);
}

#[test]
fn talk_into_a_trust_dialog_after_the_raw_cli_opens_types_nothing_with_the_hold_off() {
    talk_into_a_trust_dialog_after_the_raw_cli_opens(false);
}

fn pane_commands_for(id: &str) -> i64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE delivery_id = ?1", [id], |r| r.get(0)).expect("count")
}

/// Through the hold's own release: a held message sent again to its address
/// that a pane session holds is the pane's from then on. Its row says held
/// in the pane, never typed in, and a later failure in the pane still
/// settles it.
#[test]
fn a_held_message_the_pane_holds_on_release_stays_the_panes() {
    use k2_core::pane::commands::{self, Move, Settled, Target};
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    pane_in_state(&sid, "stalled");
    let gone = testing::orphan(&sid);
    wait_for("the release", || kept(&id).is_none() && testing::count(&gone) == 0);
    assert_untouched(&rig, "a pane session is never typed into");
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered, r.finished_at_ms),
        (Some(deliveries::State::HeldInPane.as_str()), false, None),
        "held in the pane, not typed in"
    );
    assert_eq!(pane_commands_for(&id), 1);
    // The pane fails it before the agent took it, never sent (the pane
    // stalled): the row says failed_unsent (the table's PaneSettle).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mv = Move::to(k5_agent_link::DeliveryState::Failed).reason("the agent's pane has ended");
        let out = commands::settle(&conn, Target::Delivery { session_id: &sid, delivery_id: &id }, &mv, chrono::Utc::now().timestamp_millis()).expect("settle");
        assert!(matches!(out, Settled::Moved { .. }), "{out:?}");
    }
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.reason.as_deref(), r.delivered), (Some("failed_unsent"), Some("the agent's pane has ended"), false));
}

/// A held message the pane refuses on the hold's own release is never tried
/// again. The hold keeps its promise (one inbox item, the sender told)
/// while the row keeps the pane's refusal and its reason; a crash that runs
/// it all again writes no second item.
#[test]
fn a_held_message_the_pane_refuses_goes_to_the_inbox_once_and_the_row_keeps_the_refusal() {
    use k2_core::pane::commands::{self, Move, Target};
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    let again = testing::snapshot(&sid);
    claim_pane(&sid);
    {
        // The pane has it already and refused it (not for the raw CLI).
        let cmd = k5_agent_link::Command::Deliver { delivery_id: id.clone(), text: "please rebase".into(), source: k5_agent_link::DeliverySource::Msg };
        commands::queue_for(&sid, &cmd, &commands::QueueFacts::default()).expect("queued");
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mv = Move::to(k5_agent_link::DeliveryState::Refused).reason("the agent declined");
        commands::settle(&conn, Target::Delivery { session_id: &sid, delivery_id: &id }, &mv, chrono::Utc::now().timestamp_millis()).expect("settle");
    }
    let gone = testing::orphan(&sid);
    let marker = format!("delivery-id: {id}");
    wait_for("the inbox item", || !k2_core::inbox::search(&dir, &marker).is_empty());
    wait_for("the hold to finish", || kept(&id).is_none() && testing::count(&gone) == 0);
    let pane_row = |r: &Delivery| (r.state.clone(), r.reason.clone(), r.delivered);
    let refused = (Some("refused".to_owned()), Some("the agent declined".to_owned()), false);
    assert_eq!(pane_row(&row(&id)), refused, "the row keeps the pane's refusal");
    assert_eq!(k2_core::inbox::search(&dir, &marker).len(), 1, "one inbox item");
    // A crash before the outcome was written: it all runs again.
    testing::put_back(again, &gone);
    wait_for("the second run", || testing::count(&gone) == 0);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(k2_core::inbox::search(&dir, &marker).len(), 1, "no second inbox item");
    assert_eq!(pane_row(&row(&id)), refused, "still the pane's refusal");
    assert_eq!(pane_commands_for(&id), 1, "never queued again");
    assert_untouched(&rig, "a pane session is never typed into");
}

/// A pane failure with nothing queued (the pane session has ended) is
/// the hold's to retry: no pane command, nothing final, no inbox item
/// yet, and the message still waits.
#[test]
fn a_pane_failure_with_nothing_queued_is_tried_again() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    pane_in_state(&sid, "dead");
    let gone = testing::orphan(&sid);
    std::thread::sleep(Duration::from_millis(3000));
    assert_eq!(pane_commands_for(&id), 0, "nothing queued");
    assert_eq!(testing::count(&gone), 1, "it still waits");
    assert!(kept(&id).is_some(), "its text is still kept");
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.finished_at_ms), (Some("held_at_prompt"), None), "nothing final");
    assert!(k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty(), "not in the inbox yet");
    assert_untouched(&rig, "a pane session is never typed into");
}

/// A message held at a prompt on a session that becomes an agent
/// pane before the prompt is answered (its raw CLI closed) is never typed
/// into the pane's screen: the release finds the route is the pane's, under
/// the inject lock, and the pane's queue takes it under its own row's id.
#[test]
fn a_held_message_whose_session_became_a_pane_is_queued_never_typed() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let sid = rig.id();
    claim_pane(&sid);
    rig.scene("idle");
    wait_for("the release", || testing::count(&sid) == 0);
    assert_untouched(&rig, "a pane session is never typed into");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let n: i64 =
        conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND delivery_id = ?2", [&sid, &id], |r| r.get(0)).expect("count");
    assert_eq!(n, 1, "the pane's queue has it under its own row's id");
    let r = deliveries::get(&conn, &id).expect("row");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("held_in_pane"), false), "the row is the pane's now");
}
/// A launch's first prompt that the raw CLI refused, its text kept, is
/// typed by the call; a prompt that opens before its Enter holds it for
/// that Enter, as a live typed message is held. Never "failed" while its
/// text sits typed.
#[test]
fn a_kept_first_prompt_that_lands_typed_at_prompt_is_held_not_failed() {
    use crate::pane_deliveries::{PaneAnswer, Tag};
    use k2_core::pane::{commands, sessions};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] run the tests please";
    let seq = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        let cmd = k5_agent_link::Command::Deliver { delivery_id: tag.delivery_id.clone(), text: text.to_owned(), source: tag.source };
        let q = commands::queue_in(&conn, &sid, &cmd, now).expect("queued");
        commands::take_unsent(&conn, &sid, q.seq, "r1", now).expect("sent");
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
        commands::record_ack(&conn, &sid, q.seq, &refused, now + 1).expect("refused");
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now + 2).expect("raw"), "the raw CLI has the PTY");
        assert!(commands::kept_text(&conn, &sid, q.seq).expect("kept").is_some(), "the refusal kept its text");
        q.seq
    };
    let a = PaneAnswer {
        session_id: sid.clone(),
        seq: Some(seq),
        state: k5_agent_link::DeliveryState::Refused,
        reason: Some(k5_agent_link::RAW_OPEN_REASON.to_owned()),
        sent: true,
        type_it: true,
    };
    let out = crate::spawn::SpawnWorkspaceSessionOutcome {
        session_id: k2_core::session::SessionId::parse(&sid).expect("session id"),
        agent_name: "held-first-prompt".into(),
        pending_drained: 0,
        reused: false,
        first_prompt: crate::spawn::FirstPrompt::Failed(a),
    };
    let r = workspace_msg::first_prompt_answer(&out, "fresh_fire", &tag, DEFAULT_WAKE_TIMEOUT, Instant::now(), "").expect("an answer for the kept prompt");
    // The answer says a prompt stopped it (at_prompt) and holds nothing
    // itself; the caller holds it with its own address, sender and row, as
    // it holds a live call's.
    let p = r.at_prompt.as_deref().expect("a prompt stopped it: the caller's to hold");
    assert!(!r.success && p.typed && !p.submit_only, "typed, only its Enter owed");
    assert_eq!(p.payload, text, "the text as it was typed");
    assert_eq!(testing::count(&sid), 0, "the answer holds nothing itself");
    let r = r.or_held(Some("ws-first-prompt"), true, "owner", "fresh_fire", Some(tag.delivery_id.as_str()));
    assert_held(&serde_json::to_value(&r).expect("answer"));
    assert_eq!(testing::held(&sid), vec![(text.to_string(), Some("ws-first-prompt".to_string()), "owner".to_string())], "held with the caller's address and sender");
    assert_untouched(&rig, "the prompt opened before Enter");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![text.to_string()], "its Enter, once the prompt is answered");
}

/// The deliveries worker's typed fallback (the call had already
/// returned) types a kept text, and a prompt opens before its Enter. No
/// call waits to hold it, so the worker holds it: nothing is told failed
/// while it sits typed, and it gets its Enter, once, when the prompt is
/// answered. (The delivery row's end waits for the settle rule.)
#[test]
fn the_workers_typed_fallback_that_lands_typed_at_a_prompt_is_held_for_its_enter() {
    use crate::pane_deliveries::Tag;
    use k2_core::pane::{commands, sessions};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] check the build please";
    let seq = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let now = chrono::Utc::now().timestamp_millis();
        let cmd = k5_agent_link::Command::Deliver { delivery_id: tag.delivery_id.clone(), text: text.to_owned(), source: tag.source };
        let q = commands::queue_in(&conn, &sid, &cmd, now).expect("queued");
        commands::take_unsent(&conn, &sid, q.seq, "r1", now).expect("sent");
        let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
        commands::record_ack(&conn, &sid, q.seq, &refused, now + 1).expect("refused");
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), now + 2).expect("raw"), "the raw CLI has the PTY");
        assert!(commands::kept_text(&conn, &sid, q.seq).expect("kept").is_some(), "the refusal kept its text");
        q.seq
    };
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(testing::count(&sid), 1, "held for its Enter, not failed");
    assert_untouched(&rig, "the prompt opened before Enter");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![text.to_string()], "its Enter, once the prompt is answered");
}

/// A raw refusal's kept text, queued, sent and refused with the raw reason
/// while the vendor's app has the PTY: the state both typed fallbacks start
/// from. Its sequence number.
fn kept_raw_refusal(sid: &str, tag: &crate::pane_deliveries::Tag, text: &str) -> u64 {
    use k2_core::pane::{commands, sessions};
    let db = k2_core::db::shared();
    let conn = db.lock();
    let now = chrono::Utc::now().timestamp_millis();
    let cmd = k5_agent_link::Command::Deliver { delivery_id: tag.delivery_id.clone(), text: text.to_owned(), source: tag.source };
    let q = commands::queue_in(&conn, sid, &cmd, now).expect("queued");
    commands::take_unsent(&conn, sid, q.seq, "r1", now).expect("sent");
    let refused = k5_agent_link::AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.to_owned(), error_kind: None };
    commands::record_ack(&conn, sid, q.seq, &refused, now + 1).expect("refused");
    assert!(sessions::set_raw(&conn, sid, Some(sessions::RawFor::RawCli), now + 2).expect("raw"), "the raw CLI has the PTY");
    assert!(commands::kept_text(&conn, sid, q.seq).expect("kept").is_some(), "the refusal kept its text");
    q.seq
}

/// The deliveries worker's typed fallback types a kept text and its Return
/// is refused (the program isn't reading: `TypedStalled`). The text is in,
/// so the worker holds it for its Return alone: never told failed while its
/// text sits typed, never typed again, and it gets exactly one Return.
#[test]
fn the_workers_typed_fallback_whose_return_is_refused_is_held_for_the_return_alone() {
    use crate::pane_deliveries::Tag;
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] update the changelog please";
    let seq = kept_raw_refusal(&sid, &tag, text);
    workspace_msg::refused_enter::once(&sid);
    crate::pane_deliveries::worker::handle(&sid, seq);
    assert_eq!(testing::count(&sid), 1, "held for its Return, not failed");
    assert_eq!(rig.wait_received(1), vec![text.to_string()], "its text once, then exactly one Return");
    assert_eq!(rig.events().iter().filter(|e| matches!(e, Event::Submit(_))).count(), 1, "one Return: {:?}", rig.events());
}

/// The same for a launch's first prompt the raw CLI refused, typed
/// by the call: its Return refused after its text went in, it is held
/// (the sender is told it waits) and gets its Return alone, once.
#[test]
fn a_kept_first_prompt_whose_return_is_refused_is_held_for_the_return_alone() {
    use crate::pane_deliveries::{PaneAnswer, Tag};
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("idle");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] run the linter please";
    let seq = kept_raw_refusal(&sid, &tag, text);
    let a = PaneAnswer {
        session_id: sid.clone(),
        seq: Some(seq),
        state: k5_agent_link::DeliveryState::Refused,
        reason: Some(k5_agent_link::RAW_OPEN_REASON.to_owned()),
        sent: true,
        type_it: true,
    };
    let out = crate::spawn::SpawnWorkspaceSessionOutcome {
        session_id: k2_core::session::SessionId::parse(&sid).expect("session id"),
        agent_name: "stalled-first-prompt".into(),
        pending_drained: 0,
        reused: false,
        first_prompt: crate::spawn::FirstPrompt::Failed(a),
    };
    workspace_msg::refused_enter::once(&sid);
    let r = workspace_msg::first_prompt_answer(&out, "fresh_fire", &tag, DEFAULT_WAKE_TIMEOUT, Instant::now(), "").expect("an answer for the kept prompt");
    // The caller holds it: only its Return is owed.
    let p = r.at_prompt.as_deref().expect("its Return refused: the caller's to hold");
    assert!(!r.success && p.typed && p.submit_only, "typed, only its Return owed");
    let r = r.or_held(Some("ws-first-prompt"), true, "owner", "fresh_fire", Some(tag.delivery_id.as_str()));
    assert_held(&serde_json::to_value(&r).expect("answer"));
    assert_eq!(rig.wait_received(1), vec![text.to_string()], "its text once, then exactly one Return");
    assert_eq!(rig.events().iter().filter(|e| matches!(e, Event::Submit(_))).count(), 1, "one Return: {:?}", rig.events());
}

/// A launch's first prompt the raw CLI refused, as `first_prompt_answer`
/// answers it once its kept text is typed.
fn kept_first_prompt_answer(sid: &str, tag: &crate::pane_deliveries::Tag, seq: u64) -> workspace_msg::MsgResponse {
    let a = crate::pane_deliveries::PaneAnswer {
        session_id: sid.to_owned(),
        seq: Some(seq),
        state: k5_agent_link::DeliveryState::Refused,
        reason: Some(k5_agent_link::RAW_OPEN_REASON.to_owned()),
        sent: true,
        type_it: true,
    };
    let out = crate::spawn::SpawnWorkspaceSessionOutcome {
        session_id: k2_core::session::SessionId::parse(sid).expect("session id"),
        agent_name: "kept-first-prompt".into(),
        pending_drained: 0,
        reused: false,
        first_prompt: crate::spawn::FirstPrompt::Failed(a),
    };
    workspace_msg::first_prompt_answer(&out, "fresh_fire", tag, DEFAULT_WAKE_TIMEOUT, Instant::now(), "").expect("an answer for the kept prompt")
}

/// A kept first prompt whose text lost values to the redactor is typed with
/// the line that says so, and a prompt that stops it leaves the caller that
/// same text to hold, never the bare one.
#[test]
fn a_kept_first_prompt_with_redacted_values_is_held_as_it_was_typed() {
    use crate::pane_deliveries::Tag;
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] deploy with the two keys";
    let seq = kept_raw_refusal(&sid, &tag, text);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n = conn
            .execute("UPDATE pane_commands SET body = json_set(body, '$.kept.redacted', 2) WHERE session_id = ?1 AND seq = ?2", rusqlite::params![sid, seq as i64])
            .expect("two values redacted");
        assert_eq!(n, 1, "the kept text's command");
    }
    let r = kept_first_prompt_answer(&sid, &tag, seq);
    let p = r.at_prompt.as_deref().expect("a prompt stopped it: the caller's to hold");
    assert_eq!(p.payload, workspace_msg::announce_redacted(text, 2), "held as it was typed: the redaction line first");
    assert!(p.payload.starts_with("[from owner] (2 values redacted)\n"), "{}", p.payload);
}

/// A kept first prompt that finds a prompt already open
/// (nothing typed) is the caller's to hold, as a live call's is: never the
/// plain refusal. Held, nothing typed into the open prompt, and typed in
/// full once it is answered.
#[test]
fn a_kept_first_prompt_that_finds_a_prompt_open_is_held_not_refused() {
    use crate::pane_deliveries::Tag;
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let sid = rig.id();
    claim_pane(&sid);
    let tag = Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
    let text = "[from owner] run the build please";
    let seq = kept_raw_refusal(&sid, &tag, text);
    let r = kept_first_prompt_answer(&sid, &tag, seq);
    let p = r.at_prompt.as_deref().expect("a prompt was open: the caller's to hold, never refused");
    assert!(!p.typed, "nothing typed into the open prompt");
    assert_eq!(p.payload, text);
    let r = r.or_held(Some("ws-first-prompt"), true, "owner", "fresh_fire", Some(tag.delivery_id.as_str()));
    assert_held(&serde_json::to_value(&r).expect("answer"));
    assert_untouched(&rig, "a prompt was open");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![text.to_string()], "typed in full once the prompt is answered");
}

/// A message held at a prompt on an agent pane whose raw CLI has the PTY,
/// and the raw CLI closes before the prompt is answered. The release reads
/// the route under the inject lock, so a held message is never typed into a
/// session that became a pane: the pane's queue takes it under its own
/// row's id, and nothing is typed into the pane's screen.
#[test]
fn a_held_message_on_a_pane_whose_raw_cli_closes_is_queued_never_typed() {
    use k2_core::pane::sessions;
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let sid = rig.id();
    claim_pane(&sid);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(sessions::set_raw(&conn, &sid, Some(sessions::RawFor::RawCli), chrono::Utc::now().timestamp_millis()).expect("raw"), "the raw CLI has the PTY");
    }
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(sessions::set_raw(&conn, &sid, None, chrono::Utc::now().timestamp_millis()).expect("raw closed"), "the raw CLI closed");
    }
    rig.scene("idle");
    wait_for("the release", || testing::count(&sid) == 0);
    assert_untouched(&rig, "a pane session is never typed into");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let n: i64 =
        conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND delivery_id = ?2", [&sid, &id], |r| r.get(0)).expect("count");
    assert_eq!(n, 1, "the pane's queue has it under its own row's id");
    let r = deliveries::get(&conn, &id).expect("row");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("held_in_pane"), false), "the row is the pane's now");
}

/// A message of several lines goes in as one paste (the agent turned
/// bracketed paste on), its Enter keys only after the paste closes: the
/// agent's box gets every line, and it submits once. On either terminal engine (a run with
/// `K5_TEST_TERMINAL_ENGINE=kessel-term` starts the rig there). Bite: send
/// the lines with no paste around them.
#[test]
fn a_message_of_several_lines_goes_in_as_one_paste_then_its_enter() {
    let _db = k2_core::db::scoped_for_test();
    let rig = Rig::start("claude");
    let answer = send(&rig, "first line\nsecond line\nthird line");
    assert_eq!(answer["success"].as_bool(), Some(true), "{answer}");
    assert_eq!(rig.wait_received(1), vec!["[from sales] first line\nsecond line\nthird line".to_string()], "one submit, every line");
    let hex = rig.bytes();
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex")).collect();
    let find = |needle: &[u8]| bytes.windows(needle.len()).position(|w| w == needle);
    let start = find(b"\x1b[200~").expect("a paste opens");
    let end = find(b"\x1b[201~").expect("and closes");
    assert!(start < end, "{bytes:?}");
    let inside = &bytes[start + 6..end];
    assert!(inside.contains(&b'\n'), "the newlines are inside the paste: {bytes:?}");
    assert!(!inside.contains(&b'\r'), "no Enter inside the paste: {bytes:?}");
    assert!(!bytes[..start].contains(&b'\r'), "no Enter before it: {bytes:?}");
    let after = &bytes[end + 6..];
    assert!(!after.is_empty() && after.iter().all(|b| *b == b'\r'), "only the message's Enter keys after the paste: {bytes:?}");
}
