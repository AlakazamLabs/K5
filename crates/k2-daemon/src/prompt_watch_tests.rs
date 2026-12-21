//! The three places that say "needs you" agree with the terminal: the
//! list's row, the Thread's strip and the messages held at the prompt.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::*;
use crate::thread_activity as turns;
use crate::held_messages_tests::rig::Rig;
use k2_core::agent_hooks::envelope::{self, HookHeaders, HookSource};

fn hook(rig: &Rig, body: &str) {
    hook_at(rig, body, chrono::Utc::now().timestamp_millis());
}

fn hook_at(rig: &Rig, body: &str, now: i64) {
    hook_of(HookSource::Claude, rig, body, now);
}

fn hook_of(source: HookSource, rig: &Rig, body: &str, now: i64) {
    let headers = HookHeaders {
        pane: rig.id(),
        agent_pid: Some(100),
        source,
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

/// Cursor says it calls a tool, never that it asks: its question on the
/// screen does, and the row says so until its next word.
#[test]
fn cursors_question_about_a_tool_needs_you() {
    let _db = k2_core::db::scoped_for_test();
    for (event, scene) in [("beforeMCPExecution", "tool"), ("beforeShellExecution", "sandbox")] {
        let mut rig = Rig::start("cursor-agent");
        let says = |rig: &Rig, event: &str| hook_of(HookSource::Cursor, rig, &format!(r#"{{"hook_event_name":"{event}"}}"#), chrono::Utc::now().timestamp_millis());
        let display = |rig: &Rig| row(rig)["display"].clone();
        says(&rig, "beforeSubmitPrompt");
        says(&rig, event);
        std::thread::sleep(Duration::from_millis(1_500));
        assert_eq!(display(&rig), "working", "{event}: it runs, and asks nothing");
        says(&rig, event);
        rig.scene(scene);
        wait_until(&rig, "its question never showed", |r| display(r) == "waiting");
        assert_eq!(row(&rig)["waitsOnPerson"]["on"], "permission", "{event}");
        rig.scene("idle");
        says(&rig, "stop");
        assert_eq!(display(&rig), "idle", "{event}");
    }
}

/// A question read from Cursor's screen right after it reported a command
/// makes the row wait, and the row waits until Cursor's next word: so does a
/// message, whatever the screen shows meanwhile.
#[test]
fn a_message_held_by_cursors_row_goes_in_at_its_next_word() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("cursor-agent");
    let says = |rig: &Rig, event: &str| hook_of(HookSource::Cursor, rig, &format!(r#"{{"hook_event_name":"{event}"}}"#), chrono::Utc::now().timestamp_millis());
    says(&rig, "beforeSubmitPrompt");
    says(&rig, "beforeShellExecution");
    rig.scene("sandbox");
    wait_until(&rig, "its question never showed", |r| row(r)["display"] == "waiting");
    let answer = crate::workspace_msg::deliver_live(&rig.id(), "good morning", "sales", "", false, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
    assert_eq!(serde_json::to_value(&answer).expect("answer")["state"], "held_at_prompt");
    rig.scene("quoted");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(rig.received(), Vec::<String>::new(), "the row still waits");
    says(&rig, "stop");
    assert_eq!(rig.wait_received(1), vec!["[from sales] good morning".to_string()]);
}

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
    moved_on(&rig.id(), None, true);
    hook(&rig, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Read","tool_use_id":"tu-2","tool_input":{}}"#);
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "another call of the same step, or a subagent's post");
    rig.scene("idle");
    wait_until(&rig, "the answered prompt never ended", |r| both(r) == ("working".into(), "working".into()));
}

/// On a view K2 can't read only the lead's own post in the Thread ends its
/// wait: neither time nor a post that may be a subagent's.
#[test]
fn only_the_leads_post_ends_its_wait_when_the_screen_cannot_tell() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("other");
    // Its own command first, as Claude sends it.
    hook(&rig, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-a","tool_input":{"command":"make clean"}}"#);
    hook(&rig, LEAD_ASKS);
    let conv = format!("conv-{}", rig.id());
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 500));
    let post = |by: &str| {
        let cli = k2_core::brand::CLI_NAME;
        format!(r#"{{"hook_event_name":"PreToolUse",{by},"tool_name":"Bash","tool_input":{{"command":"{}"}}}}"#, [cli, "thread demo hello"].join(" "))
    };
    hook(&rig, &post(r#""agent_id":"a-1","tool_use_id":"tu-s""#));
    turns::note_reply(&conv);
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "a subagent posted under the same name");
    hook(&rig, &post(r#""prompt_id":"p1","tool_use_id":"tu-l""#));
    turns::note_reply(&conv);
    wait_until(&rig, "the lead's post never ended its wait", |r| both(r) == ("working".into(), "working".into()));
}

/// The screen can't be read from the question to the end: the row clears
/// with the answered command, or with the subagent if it was refused, in the
/// same moment the event comes.
#[test]
fn a_subagents_wait_ends_on_a_screen_nobody_can_read() {
    let _db = k2_core::db::scoped_for_test();
    let ends = [
        r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}}"#,
        r#"{"hook_event_name":"SubagentStop","agent_id":"a-1"}"#,
    ];
    for end in ends {
        let mut rig = at_work();
        rig.scene("other");
        hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{"command":"make clean"}}"#);
        hook(&rig, SUBAGENT_ASKS);
        std::thread::sleep(Duration::from_secs(5));
        assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "time ends nothing");
        hook(&rig, end);
        assert_eq!(both(&rig), ("working".into(), "working".into()), "{end}");
        std::thread::sleep(Duration::from_millis(1_500));
        assert_eq!(both(&rig), ("working".into(), "working".into()), "and stays so");
    }
}

/// The lead asks about its own Thread post on a screen nobody can read, and
/// a subagent posts meanwhile: the lead's question stays.
#[test]
fn a_subagents_post_ends_no_prompt_about_the_leads_own_post() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("other");
    let command = [k2_core::brand::CLI_NAME, "thread demo hello"].join(" ");
    hook(&rig, &format!(r#"{{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-1","tool_input":{{"command":"{command}"}}}}"#));
    hook(&rig, &format!(r#"{{"hook_event_name":"PermissionRequest","prompt_id":"p1","tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#));
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 500));
    turns::note_reply(&format!("conv-{}", rig.id()));
    std::thread::sleep(Duration::from_millis(2_500));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "its own post hasn't run");
}

/// A wait of 31 minutes ago, the lead's or a subagent's, that nothing
/// confirms any more.
fn an_old_wait(asks: &str, scene: &str) -> Rig {
    let mut rig = at_work();
    rig.scene(scene);
    hook_at(&rig, asks, now_ms() - 31 * 60_000);
    // The store's timer runs only in a daemon.
    activity_store::tick_all(now_ms());
    rig
}

/// No time limit lets anything type where a question may still be open: on
/// a screen nobody can read not one byte goes in, however old the wait is.
/// Each sender is told why, the row says how many wait, and when the wait
/// ends all of them go in, in order.
#[test]
fn nothing_is_typed_while_a_question_may_still_be_open() {
    use crate::held_messages::testing;
    use crate::workspace_msg::{deliver_heartbeat_wake, deliver_live, inject_cli_command, Reached, DEFAULT_WAKE_TIMEOUT};
    let _db = k2_core::db::scoped_for_test();
    let why = k2_core::msg_hold::cant_tell("the agent");
    let ends = [
        (SUBAGENT_ASKS, r#"{"hook_event_name":"SubagentStop","agent_id":"a-1"}"#),
        (LEAD_ASKS, r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p2","prompt":"go on"}"#),
    ];
    for (asks, end) in ends {
        let rig = an_old_wait(asks, "other");
        wait_until(&rig, "never unconfirmed", |r| row(r)["waitsOnPerson"]["confirmed"] == false);
        let send = |text: &str, from: &str, wake: bool| serde_json::to_value(deliver_live(&rig.id(), text, from, "", wake, DEFAULT_WAKE_TIMEOUT)).expect("answer");
        let answers = [send("hello", "sales", false), send("new mail", "inbox", true)];
        let wake = crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake);
        let heartbeats = [0, 1].map(|_| deliver_heartbeat_wake(&rig.live, "Check the queue.", None, &wake));
        let command = inject_cli_command(&rig.live.session_id(), "/model opus");
        std::thread::sleep(Duration::from_millis(1_500));
        assert_eq!(rig.bytes(), "", "{asks}: not one byte; the screen:\n{}", rig.screen());
        for said in &answers {
            assert_eq!((said["state"].as_str(), said["state_reason"].as_str()), (Some("held_at_prompt"), Some(why.as_str())), "{said}");
            assert!(said["hint"].as_str().is_some_and(|h| h.starts_with(&why)), "{said}");
        }
        assert_eq!(heartbeats, [Ok(Reached::Delivered), Ok(Reached::Delivered)]);
        assert_eq!(command, Err("hitl_gate_open"), "refused, and its caller is told");
        assert_eq!(row(&rig)["messagesHeld"], Value::Null, "not for half an hour yet");
        testing::age(&rig.id(), k2_core::msg_hold::ROW_SAYS_HELD_AFTER_MS);
        wait_until(&rig, "the row never said how many wait", |r| row(r)["messagesHeld"]["count"] == 3);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(rig.bytes(), "", "{asks}: not one byte; the screen:\n{}", rig.screen());
        assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "still shown");

        // A person's own key goes through, and is theirs alone.
        rig.live.write(b"\r").expect("the person's Enter");
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(rig.bytes(), "0d", "nothing of ours follows it");

        hook(&rig, end);
        assert_eq!(rig.wait_received(3), ["[from sales] hello", "[from inbox] new mail", "Check the queue."], "once each, in order");
        wait_until(&rig, "the row still says messages wait", |r| row(r)["messagesHeld"].is_null());
    }
}

/// The same old wait with the input box on the screen: it goes in at once.
#[test]
fn a_readable_input_box_lets_a_message_in_at_once() {
    let _db = k2_core::db::scoped_for_test();
    for asks in [SUBAGENT_ASKS, LEAD_ASKS] {
        let rig = an_old_wait(asks, "idle");
        let said = crate::workspace_msg::deliver_live(&rig.id(), "hello", "sales", "", false, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
        assert!(said.delivered(), "{said:?}");
        assert_eq!(rig.wait_received(1), ["[from sales] hello"]);
    }
}

/// Unreadable while messages wait, then the input box is there: they go in
/// within a moment, with no event of the agent's.
#[test]
fn the_input_box_coming_back_lets_the_messages_in() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = an_old_wait(SUBAGENT_ASKS, "other");
    let said = crate::workspace_msg::deliver_live(&rig.id(), "hello", "sales", "", false, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT);
    assert!(said.held(), "{said:?}");
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(rig.bytes(), "");
    rig.scene("idle");
    let since = Instant::now();
    wait_until(&rig, "the message never went in", |r| !r.received().is_empty());
    assert!(since.elapsed() < Duration::from_secs(4), "{:?}", since.elapsed());
}

/// The input box flashes between two prompts, and another call of the step
/// ends right then: nothing is over.
#[test]
fn a_flash_of_the_input_box_ends_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = at_work();
    rig.scene("rm");
    hook(&rig, SUBAGENT_ASKS);
    std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 500));
    rig.scene("idle");
    hook(&rig, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-r","tool_input":{},"tool_response":{}}"#);
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()));
    rig.scene("rm");
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "the next prompt");
}

/// A subagent's next call ends its wait once the input box is there: never
/// on a screen K2 can't read, where it may be another call of the step that
/// asks.
#[test]
fn a_subagents_next_call_ends_its_wait_only_with_the_input_box() {
    let _db = k2_core::db::scoped_for_test();
    for (scene, ends) in [("other", false), ("idle", true)] {
        let mut rig = at_work();
        rig.scene(scene);
        hook(&rig, SUBAGENT_ASKS);
        hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{"command":"make clean"}}"#);
        hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-a2","tool_input":{}}"#);
        std::thread::sleep(Duration::from_millis(ROW_GRACE_MS as u64 + 500));
        assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "{scene}: the rest of its step ends nothing");
        hook(&rig, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Read","tool_use_id":"tu-a3","tool_input":{}}"#);
        assert_eq!(both(&rig).0, "waiting", "{scene}: not at once");
        std::thread::sleep(Duration::from_millis(2_500));
        let want = if ends { ("working".into(), "working".into()) } else { ("waiting".into(), "needs-you".into()) };
        assert_eq!(both(&rig), want, "{scene}");
    }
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

/// Two prompts in a row, with the input box for a good while in between: a
/// lead's and its subagent's, either way round, two subagents', and two
/// calls of one step. The second request is never lost, in either place;
/// both are over with the second answer, while both commands run on.
#[test]
fn two_prompts_in_a_row_are_both_waited_on() {
    let _db = k2_core::db::scoped_for_test();
    for (first, second) in [("", "a-1"), ("a-1", ""), ("a-1", "a-2"), ("", ""), ("a-1", "a-1")] {
        let mut rig = at_work();
        hook(&rig, r#"{"hook_event_name":"SubagentStart","agent_id":"a-2","agent_type":"general-purpose"}"#);
        rig.scene("rm");
        for (who, id) in [(first, "tu-x"), (second, "tu-y")] {
            let by = if who.is_empty() { r#""prompt_id":"p1""#.to_string() } else { format!(r#""agent_id":"{who}""#) };
            hook(&rig, &format!(r#"{{"hook_event_name":"PreToolUse",{by},"tool_name":"Bash","tool_use_id":"{id}","tool_input":{{"command":"make"}}}}"#));
            hook(&rig, &format!(r#"{{"hook_event_name":"PermissionRequest",{by},"tool_name":"Bash","tool_input":{{"command":"make"}}}}"#));
        }
        let open = |rig: &Rig| activity_store::with_row(&rig.id(), Row::open_requests).expect("a live row");
        std::thread::sleep(Duration::from_millis(2_000));
        assert_eq!(open(&rig), 2, "{first:?} then {second:?}");
        rig.live.write(b"\r").expect("the person's Enter");
        wait_until(&rig, "the first prompt never ended", |r| open(r) == 1);
        // Longer than the box has to be there for a wait to end.
        std::thread::sleep(Duration::from_millis(2_500));
        assert_eq!((both(&rig), open(&rig)), (("waiting".into(), "needs-you".into()), 1), "{first:?} then {second:?}: the second isn't drawn yet");
        rig.scene("rm2");
        std::thread::sleep(Duration::from_millis(2_000));
        assert_eq!(both(&rig), ("waiting".into(), "needs-you".into()), "{first:?} then {second:?}");
        rig.live.write(b"\r").expect("the person's Enter");
        wait_until(&rig, "the second prompt never ended", |r| both(r) == ("working".into(), "working".into()));
    }
}

/// A screen says something once it has said it for a while: a prompt on the
/// second look, no prompt after as long as a held message waits.
#[test]
fn a_screen_counts_only_once_it_has_said_the_same_for_a_while() {
    let (long, tick) = (CLEAR_FOR_MS, TICK.as_millis() as i64);
    let mut l = Looks::default();
    let mut look = |s: &str, shows: Shows, at: i64| said(l.look(s, shows, (1, 0), at));
    assert_eq!(look("s", Shows::Nothing, 0), None);
    assert_eq!(look("s", Shows::Prompt(1), long), None, "perhaps half drawn");
    assert_eq!(look("s", Shows::Prompt(2), long + tick), None, "another one");
    assert_eq!(look("s", Shows::Prompt(2), long + 2 * tick), Some(Some(2)));
    let t = long + 3 * tick;
    assert_eq!(look("s", Shows::Nothing, t), None);
    assert_eq!(look("s", Shows::CantTell, t + 100), None);
    assert_eq!(look("s", Shows::Nothing, t + 200), None, "from the start again");
    assert_eq!(look("s", Shows::Nothing, t + 199 + long), None);
    assert_eq!(look("s", Shows::Nothing, t + 200 + long), Some(None));
    assert_eq!(look("other", Shows::Prompt(2), t + 200 + long), None, "each session has its own");
}

fn said(e: Option<Evidence<'_>>) -> Option<Option<u64>> {
    e.map(|e| match e {
        Evidence::Prompt(p) => p,
        other => panic!("{other:?}"),
    })
}

/// A prompt that stands there for an hour tells its row once, and once a
/// minute that it still does. Another request hears it at once.
#[test]
fn a_look_that_changes_nothing_says_nothing() {
    let tick = TICK.as_millis() as i64;
    for shows in [Shows::Prompt(7), Shows::Nothing] {
        let mut l = Looks::default();
        let hour = 3_600_000 / tick;
        let told = (0..hour).filter(|n| l.look("s", shows, (1, 0), n * tick).is_some()).count();
        assert!((59..=60).contains(&told), "{shows:?}: {told} times in an hour");
        assert!(l.look("s", shows, (1, 0), hour * tick).is_none());
        assert!(l.look("s", shows, (2, 5), (hour + 1) * tick).is_some(), "another request");
    }
}

/// Whoever goes on ends a wait only after as long without a prompt as any
/// other way takes: the box between two prompts is not enough.
#[test]
fn going_on_takes_as_long_as_every_other_end() {
    let tick = TICK.as_millis() as i64;
    let moved = |proof: bool, at: i64| vec![Move { session: "s".into(), who: None, proof, at }];
    // The box flashes between two prompts.
    let mut l = Looks::default();
    l.look("s", Shows::Prompt(1), (1, 0), 0);
    l.look("s", Shows::Nothing, (1, 0), tick);
    let mut moves = moved(true, tick);
    assert_eq!(l.moves(&mut moves, tick), vec![]);
    assert_eq!(moves.len(), 1, "kept until the screen agrees");
    l.look("s", Shows::Prompt(2), (1, 0), 2 * tick);
    assert_eq!(l.moves(&mut moves, 2 * tick), vec![]);
    assert_eq!(moves.len(), 0, "a prompt is open: nobody went on");
    // No prompt: after the whole time, counted from the event too.
    for (shows, proof, counts) in [(Shows::Nothing, false, true), (Shows::Nothing, true, true), (Shows::CantTell, true, true), (Shows::CantTell, false, false)] {
        let mut l = Looks::default();
        l.look("s", shows, (1, 0), 0);
        let mut moves = moved(proof, 5_000);
        l.look("s", shows, (1, 0), 5_000 + CLEAR_FOR_MS - 1);
        assert_eq!(l.moves(&mut moves, 5_000 + CLEAR_FOR_MS - 1), vec![]);
        assert_eq!(l.moves(&mut moves, 5_000 + CLEAR_FOR_MS).len(), usize::from(counts), "{shows:?}, proof {proof}");
        assert!(moves.is_empty());
    }
}

/// What 50 agents at a prompt cost this process. Run alone, by name: it
/// prints the processor time with nobody waiting and with everybody.
#[test]
#[ignore = "a measurement"]
fn the_cost_of_fifty_agents_at_a_prompt() {
    let _db = k2_core::db::scoped_for_test();
    let mut rigs: Vec<Rig> = (0..50).map(|_| at_work()).collect();
    rigs.iter_mut().for_each(|r| r.scene("rm"));
    let cpu = || {
        // SAFETY: getrusage fills the struct it is given.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) }, 0);
        let ms = |t: libc::timeval| t.tv_sec as f64 * 1e3 + t.tv_usec as f64 / 1e3;
        ms(u.ru_utime) + ms(u.ru_stime)
    };
    let over = |secs: u64| {
        let before = cpu();
        std::thread::sleep(Duration::from_secs(secs));
        (cpu() - before) / secs as f64
    };
    std::thread::sleep(Duration::from_secs(5));
    let quiet = over(30);
    rigs.iter().for_each(|r| hook(r, SUBAGENT_ASKS));
    std::thread::sleep(Duration::from_secs(5));
    let waiting = over(30);
    println!("CPU ms per second: nobody waits {quiet:.1}, 50 wait {waiting:.1}");
    rigs.iter().for_each(|r| assert_eq!(row(r)["display"], "waiting"));
    // Each entered the runtime: out in the reverse order.
    while rigs.pop().is_some() {}
}
