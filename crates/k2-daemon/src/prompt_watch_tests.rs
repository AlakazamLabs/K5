//! The three places that say "needs you" agree with the terminal: the
//! list's row, the Thread's strip and the messages held at the prompt.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::*;
use crate::thread_activity as turns;
use crate::held_messages_tests::rig::Rig;
use k2_core::agent_hooks::envelope::{self, HookHeaders, HookSource};

fn hook(rig: &Rig, body: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    let headers = HookHeaders {
        pane: rig.id(),
        agent_pid: Some(100),
        source: HookSource::Claude,
        hook_version: Some(2),
        cli_version: None,
        truncated: false,
        event_hint: None,
    };
    let env = envelope::parse(&headers, body.as_bytes()).expect("synthetic hook parses");
    activity_store::apply_ingest(&crate::hook_ingest::IngestEvent::Envelope {
        envelope: std::sync::Arc::new(env),
        received_at_ms: now,
        claimed_now: false,
        conversation_changed: None,
    });
}

/// What the activity snapshot says of the session.
fn row(rig: &Rig) -> Value {
    activity_store::row_json(&rig.id()).expect("a live row")
}

/// The Thread's strip for a turn that runs in the session.
fn strip(rig: &Rig) -> Value {
    turns::current_turn(&format!("conv-{}", rig.id())).expect("a live turn")
}

fn both(rig: &Rig) -> (String, String) {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_else(|| panic!("{k} in {v}")).to_string();
    (s(&row(rig), "display"), s(&strip(rig), "state"))
}

fn wait_until(rig: &Rig, what: &str, ok: impl Fn(&Rig) -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !ok(rig) {
        assert!(Instant::now() < until, "{what}; the row {}; the screen:\n{}", row(rig), rig.screen());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The lead works on a Thread message with a subagent running.
fn at_work() -> Rig {
    let rig = Rig::start("claude");
    let (conv, now) = (format!("conv-{}", rig.id()), chrono::Utc::now().timestamp_millis());
    hook(&rig, r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p1","prompt":"go"}"#);
    turns::start_turn(&conv, "demo", "turn-1", now);
    turns::delivered(&conv, "turn-1", Some(&rig.id()), None);
    hook(&rig, r#"{"hook_event_name":"SubagentStart","agent_id":"a-1","agent_type":"general-purpose"}"#);
    assert_eq!(both(&rig), ("working".into(), "working".into()));
    rig
}

const SUBAGENT_ASKS: &str = r#"{"hook_event_name":"PermissionRequest","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"make clean"}}"#;
const LEAD_ASKS: &str = r#"{"hook_event_name":"PermissionRequest","prompt_id":"p1","tool_name":"Bash","tool_input":{"command":"make clean"}}"#;

/// The field case. A subagent's prompt is answered in the terminal and its
/// command runs on: no hook comes. The held message goes in, and the row
/// and the strip say the agent works, all within a moment.
#[test]
fn a_subagents_prompt_answered_in_the_terminal_ends_in_every_place() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("rm");
    hook(&rig, SUBAGENT_ASKS);
    let sent = crate::workspace_msg::deliver_live(&rig.id(), "hello", "sales", "", false, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
    assert_eq!(serde_json::to_value(&sent).expect("answer")["state"], "held_at_prompt");
    // Open for longer than any look needs, with the lead at work.
    hook(&rig, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Read","tool_use_id":"tu-9","tool_input":{}}"#);
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "a real prompt stays");
    assert_eq!(strip(&rig)["waitingBy"], "subagent", "and says whose it is");
    assert_eq!(row(&rig)["waitsOnPerson"]["by"], "subagent");
    assert_eq!(strip(&rig)["phaseSince"], row(&rig)["waitsOnPerson"]["since"], "one time in both");
    assert_eq!(row(&rig)["lead"]["state"], "working");
    assert!(rig.received().is_empty(), "held");
    rig.live.write(b"\r").expect("the person's Enter");
    wait_until(&rig, "the answered prompt never ended", |r| both(r) == ("working".into(), "working".into()));
    assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()]);
    assert_eq!(strip(&rig)["waitingBy"], Value::Null);
}

#[test]
fn the_leads_prompt_answered_in_the_terminal_ends_in_every_place() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("rm");
    hook(&rig, LEAD_ASKS);
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "a real prompt stays");
    assert_eq!(strip(&rig)["waitingBy"], "lead");
    // It can't have moved on: the prompt is on the screen.
    moved_on(&rig.id(), None);
    hook(&rig, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Read","tool_use_id":"tu-2","tool_input":{}}"#);
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "another call of the same step, or a subagent's post");
    rig.scene("idle");
    wait_until(&rig, "the answered prompt never ended", |r| both(r) == ("working".into(), "working".into()));
}

/// On a view K2 can't read, only the lead going on ends its wait: here its
/// post in the Thread.
#[test]
fn a_thread_post_ends_the_leads_wait_when_the_screen_cannot_tell() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("other");
    hook(&rig, LEAD_ASKS);
    let conv = format!("conv-{}", rig.id());
    turns::note_reply(&conv);
    assert_eq!(both(&rig).0, "waiting", "the prompt may not be drawn yet");
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 1_500));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "time alone ends nothing");
    turns::note_reply(&conv);
    assert_eq!(both(&rig), ("working".into(), "working".into()));
}

/// The same for a subagent's next call; another call of the step it asked
/// in starts with it and ends nothing.
#[test]
fn a_subagents_next_call_ends_its_wait_when_the_screen_cannot_tell() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("other");
    hook(&rig, SUBAGENT_ASKS);
    hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{"command":"make clean"}}"#);
    hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-a2","tool_input":{}}"#);
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 500));
    hook(&rig, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-a2","tool_input":{},"tool_response":{}}"#);
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "the rest of its step ends nothing");
    hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-a3","tool_input":{}}"#);
    assert_eq!(both(&rig), ("working".into(), "working".into()));
}

/// A request's hook comes before its prompt is drawn. A message held off by
/// the row in that moment goes by when it was asked, not by when the
/// subagent began.
#[test]
fn a_prompt_not_drawn_yet_holds_also_for_an_old_subagent() {
    let _db = k2_core::db::scoped_for_test();
    let rig = at_work();
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 200));
    hook(&rig, SUBAGENT_ASKS);
    assert_eq!(crate::prompt_gate::open_prompt_in(&rig.live), Some(crate::prompt_gate::OpenPrompt::Row), "{}", rig.screen());
}

#[test]
fn a_screen_counts_only_once_it_has_said_the_same_for_a_while() {
    let long = CLEAR_FOR.as_millis() as i64;
    let mut l = Looks::default();
    assert_eq!(l.look("s", Shows::Nothing, 0), None);
    assert_eq!(l.look("s", Shows::Prompt, long), None, "the next prompt opened");
    assert_eq!(l.look("s", Shows::Nothing, long + 100), None);
    assert_eq!(l.look("s", Shows::CantTell, long + 200), None);
    assert_eq!(l.look("s", Shows::Nothing, long + 300), None, "from the start again");
    assert_eq!(l.look("s", Shows::Nothing, 2 * long + 299), None);
    assert_eq!(l.look("s", Shows::Nothing, 2 * long + 300), Some(false));
    assert_eq!(l.look("other", Shows::Prompt, 2 * long + 300), None, "each session has its own");
}
