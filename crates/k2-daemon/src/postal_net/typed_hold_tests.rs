//! A Postal message typed at a prompt (its text went into the agent's
//! input box, then a prompt opened before its Enter) is never lost and
//! never typed again: its row is `held_at_prompt` and its stored file stays
//! its text until the Enter (the landing ends, no inbox item) or a give-up
//! (the inbox, once). A restart is the settle rule's (`held_boot_tests`).
//! The upgrade path: a landing 0.47.6 left marked `typedHeld` goes to the
//! inbox once, saying it may already be typed in the terminal, and is
//! never typed again.
//!
//! Each test runs the real landing against a fake agent CLI in a live
//! terminal (`held_messages_tests::rig`), on the agent's delivery lane.

use std::path::Path;
use std::time::{Duration, Instant};

use k2_core::postal::files::{self, Inbound};
use k2_core::postal::route::{Plan, Target};
use serde_json::Value;

use super::receive::tests::{setup, Box1};
use super::receive::{land_now, land_waiting};
use crate::held_messages::testing;
use crate::held_messages_tests::rig::Rig;

const FROM: &str = "alice::bravo.postal.bot";
const TEXT: &str = "TYPED-HOLD-BODY-7f3a please rebase";
/// K2's words in the inbox item a restart writes (`msg_hold::MAY_ALREADY_BE_TYPED`).
const MAY_BE_TYPED: &str = "may already be typed into the agent's terminal";

fn db<T>(f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let shared = k2_core::db::shared();
    let conn = shared.lock();
    f(&conn)
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The receiving workspace's agent: a fake Claude in a live terminal, its
/// workspace's active terminal.
fn agent(b: &Box1) -> Rig {
    let project_id: String = db(|c| c.query_row("SELECT id FROM projects WHERE path = ?1", [b.ws_path.to_string_lossy().into_owned()], |r| r.get(0)).expect("the project"));
    let rig = Rig::start_in("claude", &format!("postal-held-{}", uuid::Uuid::new_v4().simple()), Some(b.ws_path.clone()));
    db(|c| {
        k2_core::db::schema::WorkspaceSession::upsert(c, &format!("ws-{project_id}"), &project_id, None, None, "claude", "system", "running").expect("its chat");
        c.execute("UPDATE workspace_sessions SET active_terminal_id = ?1 WHERE project_id = ?2", rusqlite::params![rig.id(), project_id]).expect("its terminal");
    });
    rig
}

/// A received message planned for the terminal: its delivery row and its
/// stored file, as `receive::deliver` leaves them.
fn received(b: &Box1) -> String {
    received_for(b, vec![Target::Terminal])
}

/// [`received`], planned for `targets`.
fn received_for(b: &Box1, targets: Vec<Target>) -> String {
    let id = k2_core::hire::deliveries::new_id();
    let plan = Plan { targets, wake: false, adjusted: vec![] };
    let workspace_id = db(|c| {
        let ws = k2_core::postal::store::handle(c, &b.handle_id).expect("the handle").workspace_id;
        let row = k2_core::hire::deliveries::Delivery {
            id: id.clone(),
            via: "postal".into(),
            target_workspace_id: Some(ws.clone()),
            target: b.ws_path.to_string_lossy().into_owned(),
            postal_msg_id: Some(k2_core::postal::new_id()),
            sender_address: Some(FROM.into()),
            landed: Some(serde_json::json!({ "plan": plan, "done": [] }).to_string()),
            ..Default::default()
        };
        k2_core::hire::deliveries::record(c, &row).expect("the row");
        ws
    });
    let i = Inbound {
        delivery_id: id.clone(),
        message_id: k2_core::postal::new_id(),
        workspace_id,
        to: b.scout_addr.clone(),
        from: FROM.into(),
        badge: "p_0123456789abcdef0123".into(),
        content_type: "text/plain; charset=utf-8".into(),
        body_b64: Inbound::encode_body(TEXT.as_bytes()),
        files: vec![],
        held: false,
        plan,
        tries: 0,
        next_at: 0,
    };
    files::save_inbound(&i).expect("the stored file");
    id
}

fn row(id: &str) -> k2_core::hire::deliveries::Delivery {
    db(|c| k2_core::hire::deliveries::get(c, id)).expect("the row")
}

fn landing(id: &str) -> Value {
    row(id).landed.as_deref().and_then(|l| serde_json::from_str(l).ok()).unwrap_or(Value::Null)
}

fn stored(id: &str) -> Option<Inbound> {
    files::inbound().into_iter().find(|i| i.delivery_id == id)
}

/// The Postal inbox items in the workspace, and every word written there.
fn inbox(ws: &Path) -> (usize, String) {
    let n = k2_core::inbox::search(ws, &format!("Postal from {FROM}")).len();
    let mut words = String::new();
    let mut stack = vec![ws.join(".k2")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(s) = std::fs::read_to_string(&p) {
                words.push_str(&s);
            }
        }
    }
    (n, words)
}

/// What the agent submitted that carries the message.
fn submitted(rig: &Rig) -> Vec<String> {
    rig.received().into_iter().filter(|t| t.contains(TEXT)).collect()
}

/// Its text in the input box, a prompt open, its Enter held: the row says
/// so and the stored file stays. Returns the message's id.
fn typed_at_a_prompt(b: &Box1, rig: &mut Rig) -> String {
    rig.scene("trap");
    let id = received(b);
    land_now(&id);
    let seen = |rig: &Rig| format!("landing {}; row {:?}; inbox items {}; events {:?}; screen:\n{}", landing(&id), row(&id).state, inbox(&b.ws_path).0, rig.events(), rig.screen());
    // The case itself: its text went in, a prompt opened, its Enter waits.
    assert_eq!(testing::count(&rig.id()), 1, "its Enter waits for the prompt: {}", seen(&*rig));
    assert!(stored(&id).is_some(), "its stored file is its text while its Enter is held: {}", seen(&*rig));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "the row holds it at the prompt: {}", seen(&*rig));
    let l = landing(&id);
    assert!(l["terminalStarted"].as_bool() == Some(true) && !l["done"].as_array().is_some_and(|d| d.iter().any(|t| t == "terminal")), "{l}");
    assert!(!row(&id).delivered, "not landed yet");
    assert_eq!(inbox(&b.ws_path).0, 0, "no inbox item while its Enter is held");
    assert!(submitted(rig).is_empty(), "nothing sent while the prompt is open");
    // Looks at the stored file meanwhile leave it as it is.
    land_now(&id);
    assert!(stored(&id).is_some(), "still kept: {}", seen(&*rig));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "still held");
    assert_eq!(inbox(&b.ws_path).0, 0, "still no inbox item");
    id
}

/// (b) The prompt is answered: its Enter goes in once, the landing ends,
/// the file goes, and there is no inbox item.
#[test]
fn a_typed_postal_message_whose_enter_goes_in_lands_once_and_its_file_goes() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    rig.scene("idle");
    wait_for("the stored file goes", || stored(&id).is_none());
    wait_for("its Enter", || !submitted(&rig).is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(submitted(&rig).len(), 1, "typed in once: {:?}", rig.events());
    let d = row(&id);
    assert!(d.delivered, "the landing is final: {d:?}");
    assert_ne!(d.state.as_deref(), Some("held_at_prompt"), "not held: {d:?}");
    assert_eq!(inbox(&b.ws_path).0, 0, "no inbox item");
    land_waiting();
    assert_eq!((submitted(&rig).len(), inbox(&b.ws_path).0), (1, 0), "nothing more");
}

/// (c) Given up (24 hours, or its session ended): the inbox, once, from the
/// stored file, which goes. Nothing is typed.
#[test]
fn a_typed_postal_message_given_up_goes_to_the_inbox_once() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    let events = rig.events();
    testing::age(&rig.id(), k2_core::msg_hold::HELD_MAX_AGE_MS);
    wait_for("the stored file goes", || stored(&id).is_none());
    let (n, words) = inbox(&b.ws_path);
    assert_eq!(n, 1, "exactly one inbox item");
    assert!(words.contains(TEXT), "{words}");
    assert_ne!(row(&id).state.as_deref(), Some("held_at_prompt"), "not held: {:?}", row(&id));
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
    land_waiting();
    assert_eq!(inbox(&b.ws_path).0, 1, "still one");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.events(), events, "nothing typed");
}

/// The upgrade path: 0.47.6 held a typed message's Enter in its memory and
/// marked its landing `typedHeld` (its row untouched); the restart into
/// this version lost the hold. Its next landing puts it in the inbox once,
/// with the words that it may already be typed, removes the file, and
/// types nothing (no pointer either), even once the prompt is answered.
#[test]
fn a_typed_held_landing_from_0_47_6_goes_to_the_inbox_once_and_is_never_typed() {
    let b = setup();
    let mut rig = agent(&b);
    rig.scene("trap");
    let id = received(&b);
    let plan = Plan { targets: vec![Target::Terminal], wake: false, adjusted: vec![] };
    let left = serde_json::json!({ "plan": plan, "done": [], "terminalStarted": true, "typedHeld": true });
    db(|c| k2_core::postal::seen::set_landed_json(c, &id, &left.to_string())).expect("as 0.47.6 left it");
    let events = rig.events();
    land_waiting();
    wait_for("the stored file goes", || stored(&id).is_none());
    let (n, words) = inbox(&b.ws_path);
    assert_eq!(n, 1, "exactly one inbox item");
    assert!(words.contains(MAY_BE_TYPED) && words.contains(TEXT), "the item says it may already be typed, with the text: {words}");
    assert_eq!(landing(&id)["typedHeld"].as_bool(), Some(false));
    land_waiting();
    land_now(&id);
    assert_eq!(inbox(&b.ws_path).0, 1, "still one");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.events(), events, "nothing typed, not even an Enter or a pointer");
    assert!(submitted(&rig).is_empty());
}

/// The receiving workspace retired (only its row, as the retire writes it
/// first): its id.
fn retire(b: &Box1) -> String {
    use k2_core::agent_retirement as ar;
    db(|c| {
        let id: String = c.query_row("SELECT id FROM projects WHERE path = ?1", [b.ws_path.to_string_lossy().into_owned()], |r| r.get(0)).expect("the project");
        let row = ar::Retirement { project_id: id.clone(), retired_at: 1, retired_by: "t".into(), door: "login".into(), note: "ask ops".into(), successor: String::new() };
        ar::set(c, &row, &[]).expect("retire");
        id
    })
}

/// A typed Postal message whose agent is retired: its row says
/// what the retire answers (`agent_retired`, with who to ask), never that it
/// reached nowhere, and the landing keeps it in the retired agent's inbox,
/// once. Nothing is typed. Bite: `finish_held(.., Landed::Nowhere)` in
/// `end_retired`.
#[test]
fn a_typed_postal_message_to_a_retired_agent_is_answered_and_kept_in_its_inbox() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    let events = rig.events();
    let ws = retire(&b);
    let ended = crate::held_messages::end_for_retired(&ws);
    assert_eq!(ended.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), vec![id.as_str()]);
    wait_for("the stored file goes", || stored(&id).is_none());
    let d = row(&id);
    assert_eq!((d.state.as_deref(), d.delivered, d.reason.as_deref()), (Some("failed"), false, Some("agent_retired")), "{d:?}");
    assert!(d.hint.as_deref().is_some_and(|h| h.contains("ask ops")), "who to ask: {d:?}");
    let (n, words) = inbox(&b.ws_path);
    assert_eq!(n, 1, "kept in the retired agent's inbox, once");
    assert!(words.contains(TEXT), "{words}");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.events(), events, "nothing typed");
}

/// A typed Postal message given up: its row says the inbox has
/// it, as the landing makes true. Bite: `Landed::Nowhere` in `give_up`.
#[test]
fn a_typed_postal_message_given_up_says_the_inbox_has_it() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    testing::age(&rig.id(), k2_core::msg_hold::HELD_MAX_AGE_MS);
    wait_for("the stored file goes", || stored(&id).is_none());
    assert_eq!(inbox(&b.ws_path).0, 1, "in the inbox");
    let d = row(&id);
    assert_eq!(d.state.as_deref(), Some("failed"), "{d:?}");
    assert!(d.reason.as_deref().is_some_and(|r| r.contains("is in the recipient's inbox")), "the row says where it is: {d:?}");
}

/// A stored Postal message whose landing comes after its agent's
/// retire is kept in the inbox only: never a Thread line (counted as the
/// retire's refusal). Bite: drop the retired check on `Target::Thread` in
/// `notify`.
#[test]
fn a_postal_landing_after_the_retire_posts_no_thread_line() {
    let b = setup();
    let id = received_for(&b, vec![Target::Thread("owner".into())]);
    let ws = retire(&b);
    land_now(&id);
    wait_for("the stored file goes", || stored(&id).is_none());
    assert_eq!(inbox(&b.ws_path).0, 1, "kept in the inbox");
    let refused = db(|c| k2_core::agent_retirement::refusals(c, &ws));
    assert!(refused.iter().any(|r| r.sender == FROM && r.path == "postal"), "the Thread line was refused: {refused:?}");
}
