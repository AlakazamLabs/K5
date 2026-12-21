use super::*;
use crate::activity::row::{Display, Reason, RowFacts, STALE_AFTER_MS};
use crate::activity::{fold, Evidence};
use crate::agent_hooks::envelope::{self, HookHeaders, HookSource};

fn row() -> Row {
    Row::new(RowFacts { session_id: "s".into(), harness: "claude".into(), ..Default::default() }, 0)
}

fn hook(r: &mut Row, body: &str, at: i64) {
    let headers = HookHeaders {
        pane: "s".into(),
        agent_pid: Some(100),
        source: HookSource::Claude,
        hook_version: Some(2),
        cli_version: Some("2.1.353".into()),
        truncated: false,
        event_hint: None,
    };
    let env = envelope::parse(&headers, body.as_bytes()).expect("synthetic hook parses");
    r.apply(Evidence::Hook(&env), at);
}

/// The keys of three prompts, and of a menu a person opened.
const FIRST: u64 = 11;
const SECOND: u64 = 22;
const THIRD: u64 = 33;
const MENU: u64 = 99;

const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p1","prompt":"go"}"#;

/// The lead at work with subagents `a-1` and `a-2`, and `a-1`'s command
/// asks at 10_000.
fn a_subagent_asks() -> Row {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    hook(&mut r, r#"{"hook_event_name":"SubagentStart","agent_id":"a-1","agent_type":"general-purpose"}"#, 200);
    hook(&mut r, r#"{"hook_event_name":"SubagentStart","agent_id":"a-2","agent_type":"general-purpose"}"#, 210);
    hook(&mut r, r#"{"hook_event_name":"PreToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{"command":"make"}}"#, 9_900);
    hook(&mut r, r#"{"hook_event_name":"PermissionRequest","agent_id":"a-1","tool_name":"Bash","tool_input":{"command":"make"}}"#, 10_000);
    r
}

/// The lead's own command asks at 10_000.
fn the_lead_asks() -> Row {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    hook(&mut r, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-1","tool_input":{"command":"make"}}"#, 9_900);
    hook(&mut r, r#"{"hook_event_name":"PermissionRequest","prompt_id":"p1","tool_name":"Bash","tool_input":{"command":"make"}}"#, 10_000);
    r
}

/// The field case: a subagent's prompt, answered in the terminal, and its
/// command runs for another minute. No hook says it was answered; the
/// screen does, and the lead is at work again for everybody.
#[test]
fn a_subagents_answered_prompt_is_over_before_its_command_ends() {
    let mut r = a_subagent_asks();
    assert_eq!(r.display, Display::Waiting);
    let w = r.waits_on_person().expect("somebody waits");
    assert_eq!((w.by(), w.on(), w.since), ("subagent", "permission", 10_000), "the subagent's, since it asked, not since it began");
    assert_eq!(r.lead.state, LeadState::Working, "the lead is at work meanwhile");
    r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
    assert_eq!(r.display, Display::Waiting, "still open");
    assert_eq!(r.evidence_at, Some(10_000), "a prompt standing there is none");
    let c = r.apply(Evidence::Prompt(None), 400_000);
    assert!(c.changed);
    assert_eq!((r.display, r.lead.state), (Display::Working, LeadState::Working));
    assert_eq!(r.counts().waiting, 0);
    assert_eq!((r.counts().subagents, r.waits_on_person()), (2, None), "it runs on");
    assert_eq!(r.to_json()["waitsOnPerson"], serde_json::Value::Null);
    assert_eq!(r.evidence_at, Some(400_000), "leaving its prompt is a sign of life");
    r.apply(Evidence::Prompt(Some(MENU)), 450_000);
    assert_eq!(r.display, Display::Working, "a menu somebody opens meanwhile is nobody's prompt");
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}}"#, 460_000);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Prompt(None), 460_000 + DOUBT_MS);
    assert!(!r.watch_screen(), "its call has ended");
}

#[test]
fn the_leads_answered_prompt_is_over_before_its_command_ends() {
    let mut r = the_lead_asks();
    let w = r.waits_on_person().expect("the lead waits");
    assert_eq!((w.by(), w.on(), w.since), ("lead", "permission", 10_000));
    assert_eq!(r.to_json()["waitsOnPerson"], serde_json::json!({ "by": "lead", "on": "permission", "since": 10_000, "confirmed": true }));
    r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
    r.apply(Evidence::Prompt(None), 20_000);
    assert_eq!((r.display, r.lead.state, r.reason), (Display::Working, LeadState::Working, Reason::ToolRunning));
    hook(&mut r, r#"{"hook_event_name":"Stop","prompt_id":"p1","stop_hook_active":false,"background_tasks":[],"session_crons":[]}"#, 90_000);
    assert_eq!((r.display, r.watch_screen()), (Display::Idle, false));
}

/// Nothing but time, the lead's own work, and the other subagent's: the
/// prompt is real and stays, for as long as it is on the screen.
#[test]
fn a_real_prompt_stays_however_long_nobody_answers() {
    let mut r = a_subagent_asks();
    hook(&mut r, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Read","tool_use_id":"tu-9","tool_input":{}}"#, 11_000);
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","prompt_id":"p1","tool_name":"Read","tool_use_id":"tu-9","tool_input":{},"tool_response":{}}"#, 11_100);
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-2","tool_name":"Read","tool_use_id":"tu-b","tool_input":{},"tool_response":{}}"#, 11_200);
    hook(&mut r, r#"{"hook_event_name":"Stop","prompt_id":"p1","stop_hook_active":false,"background_tasks":[{"id":"a-1","type":"subagent","status":"running"}],"session_crons":[]}"#, 12_000);
    assert_eq!((r.display, r.lead.state), (Display::Waiting, LeadState::Idle), "the lead is done, its subagent still asks");
    let hours = 3 * 3_600_000;
    let mut t = 12_000;
    while t < hours {
        t += STALE_AFTER_MS / 2;
        r.apply(Evidence::Prompt(Some(FIRST)), t);
        r.tick(t + 1);
        assert_eq!(r.display, Display::Waiting, "at {t}");
    }
    assert!(r.next_deadline().is_some_and(|d| d > t), "no timer is overdue");
    assert!(!fold::holds_awake(&r, t, 2 * 3_600_000), "but it doesn't keep a Mac awake for good");
    assert!(r.waits_on_person().expect("waits").confirmed);
}

/// Nothing can be read off the screen: the wait stays, never "no update",
/// and says that nothing confirms it. It holds neither the session's lock
/// nor a timer for good.
#[test]
fn an_unconfirmed_wait_says_so_and_stays() {
    for mut r in [a_subagent_asks(), the_lead_asks()] {
        hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-9","tool_name":"Read","tool_use_id":"tu-b","tool_input":{},"tool_response":{}}"#, 900_000);
        let due = 10_000 + STALE_AFTER_MS;
        assert_eq!(r.next_deadline(), Some(due), "other work confirms nothing");
        assert!(!r.tick(due - 1).changed);
        let c = r.tick(due);
        assert!(c.changed, "clients hear it");
        let w = r.waits_on_person().expect("still waits");
        assert_eq!((r.display, w.confirmed, w.since), (Display::Waiting, false, 10_000));
        assert_eq!(r.to_json()["waitsOnPerson"]["confirmed"], false);
        assert_eq!(r.next_deadline(), None, "no timer runs on");
        r.tick(due + 20 * STALE_AFTER_MS);
        assert_eq!((r.display, r.stale_since), (Display::Waiting, Some(due)), "unconfirmed since then");
        // The prompt on the screen settles it, either way.
        r.apply(Evidence::Prompt(Some(FIRST)), due + 21 * STALE_AFTER_MS);
        assert!(r.waits_on_person().expect("waits").confirmed);
        r.apply(Evidence::Prompt(None), due + 21 * STALE_AFTER_MS + 5);
        assert_eq!(r.display, Display::Working);
    }
    let mut r = the_lead_asks();
    r.tick(10_000 + STALE_AFTER_MS);
    assert_eq!(crate::activity::lock::status_target(&r), Some("sleeping"));
}

/// The input box is there, and the prompt was never seen: somebody may be
/// typing, which holds it back. It goes on waiting until it was seen and is
/// gone, or its call ends.
#[test]
fn a_prompt_never_seen_goes_on_waiting() {
    for mut r in [a_subagent_asks(), the_lead_asks()] {
        for t in [14_000, 60_000] {
            r.apply(Evidence::Prompt(None), t);
            assert_eq!(r.display, Display::Waiting);
        }
        r.apply(Evidence::Prompt(Some(FIRST)), 70_000);
        assert_eq!(r.waits_on_person().expect("waits").since, 10_000);
        r.apply(Evidence::Prompt(None), 80_000);
        assert_eq!(r.display, Display::Working);
        // Another view hid it for a moment: the same prompt is there again.
        r.apply(Evidence::Prompt(Some(FIRST)), 90_000);
        assert_eq!(r.display, Display::Waiting);
    }
    let mut r = the_lead_asks();
    r.apply(Evidence::Prompt(None), 14_000);
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-1","tool_input":{},"tool_response":{}}"#, 25_000);
    assert_eq!(r.display, Display::Working);
}

/// `who` (empty: the lead) runs `id`.
fn call(event: &str, who: &str, tool: &str, id: &str) -> String {
    let by = if who.is_empty() { r#""prompt_id":"p1","#.to_string() } else { format!(r#""agent_id":"{who}","#) };
    let id = if id.is_empty() { String::new() } else { format!(r#""tool_use_id":"{id}","#) };
    format!(r#"{{"hook_event_name":"{event}",{by}"tool_name":"{tool}",{id}"tool_input":{{}},"tool_response":{{}}}}"#)
}

/// Two requests, then the two prompts one after the other.
fn two_ask(first: &str, second: &str) -> Row {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    for (who, id, at) in [(first, "tu-x", 10_000), (second, "tu-y", 10_100)] {
        hook(&mut r, &call("PreToolUse", who, "Bash", id), at);
        hook(&mut r, &call("PermissionRequest", who, "Bash", ""), at + 50);
    }
    r
}

/// Who can ask twice: two subagents, the lead and a subagent, either way
/// round, and one agent in one step with the same tool.
const PAIRS: [(&str, &str); 5] = [("a-1", "a-2"), ("", "a-1"), ("a-1", ""), ("", ""), ("a-1", "a-1")];

/// Two prompts in a row, with the input box for seconds in between: the
/// second is waited on all along, and its answer ends it.
#[test]
fn the_second_of_two_prompts_waits_through_the_input_box() {
    for (first, second) in PAIRS {
        let at = format!("{first:?} then {second:?}");
        let mut r = two_ask(first, second);
        assert_eq!(r.open_requests(), 2, "{at}");
        r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
        for t in [12_000, 13_000, 60_000] {
            r.apply(Evidence::Prompt(None), t);
            assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1), "{at}: the second isn't drawn yet, {t}");
        }
        r.apply(Evidence::Prompt(Some(SECOND)), 61_000);
        assert_eq!(r.display, Display::Waiting, "{at}");
        // The first one's command ends while the second prompt is open.
        hook(&mut r, &call("PostToolUse", first, "Bash", "tu-x"), 62_000);
        r.apply(Evidence::Prompt(Some(SECOND)), 62_400);
        assert_eq!(r.display, Display::Waiting, "{at}: not its end");
        r.apply(Evidence::Prompt(None), 63_000);
        assert_eq!((r.display, r.open_requests()), (Display::Working, 0), "{at}: both answered, the second still runs");
    }
}

/// The same with the second prompt in the first one's place at once, as the
/// CLI does it: answered, it is over too, not when its command ends.
#[test]
fn the_second_of_two_prompts_ends_with_its_answer() {
    for (first, second) in PAIRS {
        let at = format!("{first:?} then {second:?}");
        let mut r = two_ask(first, second);
        for (key, t) in [(FIRST, 11_000), (FIRST, 12_000), (SECOND, 13_000), (SECOND, 14_000)] {
            r.apply(Evidence::Prompt(Some(key)), t);
            assert_eq!(r.display, Display::Waiting, "{at}");
        }
        assert_eq!(r.open_requests(), 1, "{at}");
        r.apply(Evidence::Prompt(None), 15_000);
        assert_eq!(r.display, Display::Working, "{at}");
    }
}

/// The CLI drew them in the other order, so each prompt was taken for the
/// other request's. The second one's command ends first: its prompt is gone
/// for sure, and the other is still waited on once it is drawn.
#[test]
fn prompts_drawn_in_another_order_are_both_waited_on() {
    for (first, second) in PAIRS {
        let at = format!("{first:?} then {second:?}");
        let mut r = two_ask(first, second);
        r.apply(Evidence::Prompt(Some(SECOND)), 11_000);
        r.apply(Evidence::Prompt(None), 12_000);
        assert_eq!(r.display, Display::Waiting, "{at}");
        hook(&mut r, &call("PostToolUse", second, "Bash", "tu-y"), 12_500);
        r.apply(Evidence::Prompt(Some(FIRST)), 13_000);
        assert_eq!(r.display, Display::Waiting, "{at}: the first one's prompt is on the screen");
        r.apply(Evidence::Prompt(None), 14_000);
        assert_eq!(r.display, Display::Working, "{at}");
    }
}

/// Three calls of one tool in one step, the first allowed by a rule. The
/// requests name no call: as many wait as can still be open.
#[test]
fn parallel_calls_of_one_tool_keep_their_requests_apart() {
    for who in ["", "a-1"] {
        let mut r = row();
        hook(&mut r, PROMPT, 100);
        for (id, at) in [("tu-1", 200), ("tu-2", 210), ("tu-3", 220)] {
            hook(&mut r, &call("PreToolUse", who, "Bash", id), at);
        }
        hook(&mut r, &call("PermissionRequest", who, "Bash", ""), 300);
        hook(&mut r, &call("PermissionRequest", who, "Bash", ""), 310);
        assert_eq!(r.open_requests(), 2, "{who:?}");
        // The allowed one ends: both requests can still be open.
        hook(&mut r, &call("PostToolUse", who, "Bash", "tu-1"), 5_000);
        assert_eq!((r.display, r.open_requests()), (Display::Waiting, 2), "{who:?}");
        // Nothing was ever seen of them: one call left, one request left.
        hook(&mut r, &call("PostToolUse", who, "Bash", "tu-3"), 6_000);
        assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1), "{who:?}");
        hook(&mut r, &call("PostToolUse", who, "Bash", "tu-2"), 7_000);
        assert_eq!((r.display, r.open_requests()), (Display::Working, 0), "{who:?}");
    }
}

/// A question's next page, with another request behind it: the page isn't
/// the end of the question, nor is the question's end the other's.
#[test]
fn a_question_of_several_pages_hides_no_other_request() {
    let mut r = two_ask("a-1", "a-2");
    for (key, t) in [(FIRST, 11_000), (SECOND, 12_000)] {
        r.apply(Evidence::Prompt(Some(key)), t);
        assert_eq!(r.display, Display::Waiting);
    }
    r.apply(Evidence::Prompt(None), 13_000);
    r.apply(Evidence::Prompt(Some(THIRD)), 15_000);
    assert_eq!(r.display, Display::Waiting, "the other request's prompt");
    r.apply(Evidence::Prompt(None), 16_000);
    assert_eq!(r.display, Display::Working);
    // One request alone stays itself, whatever its pages.
    let mut r = a_subagent_asks();
    for (key, t) in [(FIRST, 11_000), (SECOND, 12_000), (THIRD, 13_000)] {
        r.apply(Evidence::Prompt(Some(key)), t);
        assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1));
    }
}

/// Doubt doesn't last: a menu opened long after is nobody's prompt.
#[test]
fn a_menu_opened_later_is_not_taken_for_a_prompt_in_doubt() {
    let mut r = a_subagent_asks();
    r.apply(Evidence::MovedOn(Some("a-1")), 20_000);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Prompt(Some(MENU)), 20_000 + DOUBT_MS);
    assert_eq!(r.display, Display::Working);
}

/// A subagent asks and is never heard of again, with another one at work
/// all along: the row keeps it, its request doesn't stay for ever.
#[test]
fn a_vanished_subagents_request_does_not_stay() {
    let still_running = r#"{"hook_event_name":"Stop","prompt_id":"p1","stop_hook_active":false,"background_tasks":[{"id":"a-2","type":"subagent","status":"running"}],"session_crons":[]}"#;
    // Its prompt was on the screen: it ends with the prompt.
    let mut r = a_subagent_asks();
    r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
    hook(&mut r, still_running, 12_000);
    assert_eq!(r.display, Display::Waiting);
    r.apply(Evidence::Prompt(None), 13_000);
    assert_eq!((r.display, r.open_requests()), (Display::Working, 0), "the other one works on");

    // It vanished before its prompt was drawn.
    let mut r = a_subagent_asks();
    hook(&mut r, still_running, 12_000);
    r.apply(Evidence::Prompt(None), 13_000);
    r.apply(Evidence::Prompt(None), 13_000 + NOTHING_ASKED_MS - 1);
    assert_eq!(r.display, Display::Waiting, "it may still be drawn");
    r.apply(Evidence::Prompt(None), 13_000 + NOTHING_ASKED_MS);
    assert_eq!((r.display, r.open_requests()), (Display::Working, 0));
    // Alive after all: its prompt comes up, however late.
    r.apply(Evidence::Prompt(Some(FIRST)), 3_600_000);
    assert_eq!(r.display, Display::Waiting);

    // Another prompt on the screen: the box starts over, and it waits.
    let mut r = two_ask("a-1", "a-2");
    r.apply(Evidence::Prompt(None), 11_000);
    r.apply(Evidence::Prompt(Some(FIRST)), 100_000);
    r.apply(Evidence::Prompt(None), 101_000);
    r.apply(Evidence::Prompt(None), 101_000 + NOTHING_ASKED_MS - 1);
    assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1));

    // With it the last subagent went, the CLI was killed, or the session was
    // resumed: nothing of it is left.
    let none_running = r#"{"hook_event_name":"Stop","prompt_id":"p1","stop_hook_active":false,"background_tasks":[],"session_crons":[]}"#;
    let resumed = r#"{"hook_event_name":"SessionStart","source":"resume"}"#;
    for end in [none_running, resumed, "killed"] {
        for asks in [a_subagent_asks, the_lead_asks] {
            let mut r = asks();
            if end == "killed" {
                r.apply(Evidence::OwnerReleased, 20_000);
            } else {
                hook(&mut r, end, 20_000);
            }
            assert_eq!((r.display, r.open_requests(), r.watch_screen()), (Display::Idle, 0, false), "{end}");
        }
    }
}

/// A call that has finished never asks again: not for a prompt that comes up
/// before its own request does, not on a screen that said nothing meanwhile.
#[test]
fn a_finished_call_never_comes_back() {
    for who in ["", "a-1"] {
        // Answered and done at once, before anybody looked; and after a while.
        for done in [10_500, 14_000] {
            let mut r = row();
            hook(&mut r, PROMPT, 100);
            hook(&mut r, &call("PreToolUse", who, "Bash", "tu-1"), 9_900);
            hook(&mut r, &call("PermissionRequest", who, "Bash", ""), 10_000);
            hook(&mut r, &call("PostToolUse", who, "Bash", "tu-1"), done);
            assert_eq!(r.display, Display::Working, "{who:?} {done}");
            r.apply(Evidence::Prompt(Some(SECOND)), done + 400);
            assert_eq!(r.display, Display::Working, "{who:?} {done}: somebody else's prompt");
            r.apply(Evidence::Prompt(Some(SECOND)), done + 4_000);
            assert!(!r.watch_screen(), "{who:?} {done}: nothing is kept of it");
        }
        // The next call of the same tool asks at once: one request, its own.
        let mut r = row();
        hook(&mut r, PROMPT, 100);
        for (event, id, at) in [("PreToolUse", "tu-1", 9_900), ("PermissionRequest", "", 10_000), ("PostToolUse", "tu-1", 10_500), ("PreToolUse", "tu-2", 10_600), ("PermissionRequest", "", 10_700)] {
            hook(&mut r, &call(event, who, "Bash", id), at);
        }
        assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1), "{who:?}");
        r.apply(Evidence::Prompt(Some(SECOND)), 11_500);
        r.apply(Evidence::Prompt(None), 13_000);
        assert_eq!((r.display, r.open_requests()), (Display::Working, 0), "{who:?}");
    }
}

/// A subagent's question is a question, for the lead's and for everybody's
/// words.
#[test]
fn a_subagents_question_says_so() {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    hook(&mut r, &call("PreToolUse", "a-1", "AskUserQuestion", "tu-q"), 200);
    let w = r.waits_on_person().expect("waits");
    assert_eq!((w.by(), w.on(), r.reason), ("subagent", "question", Reason::WaitingQuestion));
    hook(&mut r, &call("PostToolUse", "a-1", "AskUserQuestion", "tu-q"), 9_000);
    assert_eq!(r.display, Display::Working);
}

/// Of several, the time shown is the oldest one's, until one is on the
/// screen; a request just made is the newest's.
#[test]
fn the_oldest_request_is_the_one_shown() {
    let mut r = two_ask("a-1", "a-2");
    assert_eq!(r.waits_on_person().expect("waits").since, 10_050);
    assert_eq!(r.asked_at(), Some(10_150));
    r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
    r.apply(Evidence::Prompt(Some(SECOND)), 12_000);
    assert_eq!(r.waits_on_person().expect("waits").since, 10_150, "the one on the screen");
}

/// Cursor says when it runs a command, never that it asks: it works, and it
/// waits only with its approval bar on the screen.
#[test]
fn a_cursor_command_is_not_a_question() {
    let cursor = |r: &mut Row, event: &str, at: i64| {
        let headers = HookHeaders {
            pane: "s".into(),
            agent_pid: Some(100),
            source: HookSource::Cursor,
            hook_version: Some(2),
            cli_version: None,
            truncated: false,
            event_hint: None,
        };
        let env = envelope::parse(&headers, format!(r#"{{"hook_event_name":"{event}","command":"make"}}"#).as_bytes()).expect("parses");
        r.apply(Evidence::Hook(&env), at);
    };
    for event in ["beforeShellExecution", "beforeMCPExecution", "preToolUse"] {
        let mut r = Row::new(RowFacts { session_id: "s".into(), harness: "cursor".into(), ..Default::default() }, 0);
        cursor(&mut r, "beforeSubmitPrompt", 100);
        cursor(&mut r, event, 200);
        assert_eq!(r.display, Display::Working, "{event}");
        r.tick(200 + STALE_AFTER_MS);
        assert_eq!(r.display, Display::Unverifiable, "{event}: skipped, and nothing more was heard");
    }
    let mut r = Row::new(RowFacts { session_id: "s".into(), harness: "cursor".into(), ..Default::default() }, 0);
    cursor(&mut r, "beforeSubmitPrompt", 100);
    cursor(&mut r, "beforeMCPExecution", 150);
    assert!(r.watch_screen(), "its bar may come up for a tool too");
    r.apply(Evidence::Prompt(Some(SECOND)), 180);
    assert_eq!(r.waits_on_person().map(|w| (w.by(), w.on())), Some(("lead", "permission")));
    cursor(&mut r, "beforeShellExecution", 200);
    assert!(r.watch_screen(), "its bar may come up");
    r.apply(Evidence::Prompt(Some(FIRST)), 900);
    let w = r.waits_on_person().expect("the bar is there");
    assert_eq!((w.by(), w.on()), ("lead", "permission"));
    cursor(&mut r, "beforeShellExecution", 9_000);
    assert_eq!(r.display, Display::Working, "it went on");
    cursor(&mut r, "stop", 9_500);
    assert_eq!((r.display, r.watch_screen()), (Display::Idle, false));
}

/// Nobody can read the screen, all the while: what ends a subagent's wait
/// then, with another one at work and the lead too.
#[test]
fn what_ends_a_subagents_wait_without_a_screen() {
    let body = |event: &str, more: &str| format!(r#"{{"hook_event_name":"{event}"{more}}}"#);
    let own = r#","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}"#;
    let turn_end = |running: &str| body("Stop", &format!(r#","prompt_id":"p1","background_tasks":[{running}],"session_crons":[]"#));
    let other = r#"{"id":"a-2","type":"subagent","status":"running"}"#;
    let ends = [
        ("answered, and its command ended", body("PostToolUse", own)),
        ("answered, and its command failed", body("PostToolUseFailure", own)),
        ("refused, and the CLI says so", body("PermissionDenied", own)),
        ("it finished", body("SubagentStop", r#","agent_id":"a-1""#)),
        ("it failed", body("StopFailure", r#","agent_id":"a-1""#)),
        ("the lead stopped it", body("PostToolUse", r#","prompt_id":"p1","tool_name":"TaskStop","tool_use_id":"tu-t","tool_input":{"task_id":"a-1"},"tool_response":{}"#)),
        ("the lead's turn ended with no subagent left", turn_end("")),
        ("the session was resumed", body("SessionStart", r#","source":"resume""#)),
        ("the session ended", body("SessionEnd", r#","reason":"clear""#)),
    ];
    for (what, event) in &ends {
        let mut r = a_subagent_asks();
        hook(&mut r, event, 60_000);
        assert_eq!((r.is_waiting(Some("a-1")), r.waits_on_person()), (false, None), "{what}: at once");
    }
    for end in [Evidence::OwnerReleased, Evidence::PtyExited] {
        let mut r = a_subagent_asks();
        r.apply(end, 60_000);
        assert_eq!(r.waits_on_person(), None, "{end:?}");
    }

    // What doesn't: its next call (it may be one of the step that asks),
    // another agent's work, the end of the lead's turn while another
    // subagent runs, and time. It is unconfirmed after half an hour.
    let goes_on = [
        call("PreToolUse", "a-1", "Read", "tu-n"),
        call("PostToolUse", "a-1", "Read", "tu-n"),
        call("PostToolUse", "a-2", "Bash", "tu-o"),
        call("PostToolUse", "", "Bash", "tu-l"),
        turn_end(other),
    ];
    let mut r = a_subagent_asks();
    for (n, event) in (0i64..).zip(&goes_on) {
        hook(&mut r, event, 20_000 + n * 10_000);
        assert!(r.is_waiting(Some("a-1")), "{event}");
    }
    r.tick(10_000 + STALE_AFTER_MS);
    let w = r.waits_on_person().expect("still shown");
    assert_eq!((w.by(), w.confirmed), ("subagent", false));
    assert_eq!(r.work_display(), Display::Working, "the other subagent works");
    hook(&mut r, &body("SubagentStop", r#","agent_id":"a-2""#), 10_000 + STALE_AFTER_MS + 1);
    r.tick(10_000 + 2 * STALE_AFTER_MS);
    assert!(!r.waits_on_person().expect("still shown").confirmed);
}

/// A wait nothing confirms makes nobody busy by itself; the turn and the
/// subagents beside it do.
#[test]
fn an_unconfirmed_wait_hides_no_work() {
    let mut lead_works = a_subagent_asks();
    let mut alone = a_subagent_asks();
    hook(&mut alone, r#"{"hook_event_name":"SubagentStop","agent_id":"a-2"}"#, 11_000);
    alone.lead.state = LeadState::Idle;
    let mut lead_asks = the_lead_asks();
    for (r, want) in [(&mut lead_works, Display::Working), (&mut alone, Display::Unverifiable), (&mut lead_asks, Display::Unverifiable)] {
        r.tick(20_000);
        assert_eq!(r.work_display(), Display::Waiting, "confirmed: as it shows");
        r.tick(10_000 + STALE_AFTER_MS);
        assert_eq!((r.display, r.work_display()), (Display::Waiting, want));
    }
}

/// The daemon was away and lost the row: a question of before is waited for,
/// by nobody in particular, until the screen or the session says it is over.
#[test]
fn a_question_of_before_the_daemon_was_away() {
    let lost = || {
        let mut r = row();
        r.apply(Evidence::AskedBefore(1_000), 700_000);
        r
    };
    let mut r = lost();
    assert_eq!(r.asked_at(), Some(1_000), "nothing is typed");
    let w = r.waits_on_person().expect("shown");
    assert_eq!((w.by(), w.on(), w.since, w.confirmed), ("lead", "permission", 1_000, true));
    assert!(r.watch_screen());
    r.tick(1_000 + STALE_AFTER_MS);
    assert!(!r.waits_on_person().expect("no time limit").confirmed);
    r.apply(Evidence::Prompt(Some(7)), 2_000_000);
    assert!(r.waits_on_person().expect("it is there").confirmed);
    r.apply(Evidence::Prompt(None), 2_001_000);
    assert_eq!((r.waits_on_person(), r.asked_at()), (None, None), "the input box");

    let stop = |tasks: &str| format!(r#"{{"hook_event_name":"Stop","prompt_id":"p1","background_tasks":[{tasks}],"session_crons":[]}}"#);
    let cases = [
        (PROMPT.to_string(), true),
        (stop(""), true),
        (stop(r#"{"id":"b-1","type":"shell","status":"running"}"#), true),
        (r#"{"hook_event_name":"SessionStart","source":"resume"}"#.into(), true),
        (r#"{"hook_event_name":"SessionStart","source":"clear"}"#.into(), true),
        (r#"{"hook_event_name":"SessionEnd","reason":"other"}"#.into(), true),
        // All of this goes on beside a subagent's open question.
        (stop(r#"{"id":"a-1","type":"subagent","status":"running"}"#), false),
        (stop(r#"{"id":"a-1","type":"teammate","status":"pending"}"#), false),
        (stop(r#"{"id":"a-1","type":"subagent","status":"completed"}"#), true),
        (r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p2","prompt":"<task-notification><task-id>b-1</task-id><status>completed</status></task-notification>"}"#.into(), false),
        (r#"{"hook_event_name":"SessionStart","source":"compact"}"#.into(), false),
        (call("PreToolUse", "", "Read", "tu-1"), false),
        (call("PostToolUse", "", "Read", "tu-1"), false),
        (call("PostToolUse", "a-2", "Read", "tu-2"), false),
        (r#"{"hook_event_name":"SubagentStop","agent_id":"a-2"}"#.into(), false),
    ];
    for (event, over) in &cases {
        let mut r = lost();
        hook(&mut r, event, 710_000);
        assert_eq!(r.asked_at().is_none(), *over, "{event}");
        assert_eq!(r.display == Display::Waiting, !*over, "{event}");
    }
    for ev in [Evidence::OwnerReleased, Evidence::PtyExited] {
        let mut r = lost();
        r.apply(ev, 710_000);
        assert_eq!(r.waits_on_person(), None, "{ev:?}");
    }
}

/// Cursor's hooks name their own events: one whose body says none is known
/// by that name, and a command it runs asks nothing by itself.
#[test]
fn a_cursor_hook_without_its_name_asks_nothing() {
    use crate::agent_hooks::install::CURSOR_EVENTS;
    for (event, arg) in CURSOR_EVENTS.iter().filter(|(e, _)| e.starts_with("before") && *e != "beforeSubmitPrompt") {
        let headers = HookHeaders {
            pane: "s".into(),
            agent_pid: Some(100),
            source: HookSource::Cursor,
            hook_version: Some(2),
            cli_version: None,
            truncated: false,
            event_hint: Some(arg.to_string()),
        };
        let env = envelope::parse(&headers, br#"{"conversation_id":"c"}"#).expect("parses");
        assert_eq!(env.event, *event, "the hint is the event's own name");
        let mut r = row();
        r.apply(Evidence::Hook(&env), 1_000);
        assert_ne!(r.display, Display::Waiting, "{event}");
    }
}

/// A question recalled after a restart stays while a subagent runs and the
/// person interrupts the lead: the question may be the subagent's.
#[test]
fn an_interrupted_lead_ends_no_recalled_question_while_a_subagent_runs() {
    for ev in [Evidence::TranscriptInterrupt] {
        let mut r = row();
        r.apply(Evidence::AskedBefore(1_000), 700_000);
        hook(&mut r, r#"{"hook_event_name":"SubagentStart","agent_id":"a-1","agent_type":"general-purpose"}"#, 700_100);
        r.apply(ev, 700_200);
        assert_eq!(r.asked_at(), Some(1_000), "a subagent runs");
        hook(&mut r, r#"{"hook_event_name":"SubagentStop","agent_id":"a-1"}"#, 700_300);
        r.apply(Evidence::TranscriptInterrupt, 700_400);
        assert_eq!(r.asked_at(), None, "none runs");
    }
}

/// The second prompt is drawn first and approved; the first, still on the
/// screen, outlasts the other command by more than the doubt.
#[test]
fn a_prompt_drawn_out_of_order_outlasts_the_other_command() {
    let mut r = two_ask("a-1", "a-2");
    r.apply(Evidence::Prompt(Some(SECOND)), 11_000);
    r.apply(Evidence::Prompt(Some(FIRST)), 12_000);
    assert_eq!(r.display, Display::Waiting);
    let late = 12_000 + DOUBT_MS + 10_000;
    hook(&mut r, &call("PostToolUse", "a-2", "Bash", "tu-y"), late);
    r.apply(Evidence::Prompt(Some(FIRST)), late + 1_000);
    assert_eq!(r.display, Display::Waiting, "the first prompt still stands");
    hook(&mut r, &call("PostToolUse", "a-1", "Bash", "tu-x"), late + 2_000);
    r.apply(Evidence::Prompt(None), late + 3_000);
    assert_ne!(r.display, Display::Waiting);
}

/// Requests survive a restart one by one.
#[test]
fn two_requests_come_back_after_a_restart() {
    let mut r = two_ask("a-1", "a-2");
    r.apply(Evidence::Prompt(Some(FIRST)), 11_000);
    let saved = serde_json::to_vec(&r).expect("save");
    let mut r: Row = serde_json::from_slice(&saved).expect("restore");
    r.apply(Evidence::Prompt(None), 12_000);
    assert_eq!((r.display, r.open_requests()), (Display::Waiting, 1), "the first was answered meanwhile");
    r.apply(Evidence::Prompt(Some(SECOND)), 13_000);
    r.apply(Evidence::Prompt(None), 14_000);
    assert_eq!(r.display, Display::Working);
}

/// Calls of one step overlap: another one's start or end is not the end
/// of the prompt, for the lead and for a subagent.
#[test]
fn another_call_of_the_step_ends_no_prompt() {
    let call = |event: &str, who: &str, tool: &str, id: &str| {
        format!(r#"{{"hook_event_name":"{event}",{who}"tool_name":"{tool}","tool_use_id":"{id}","tool_input":{{}},"tool_response":{{}}}}"#)
    };
    for (mut r, who) in [(a_subagent_asks(), r#""agent_id":"a-1","#), (the_lead_asks(), r#""prompt_id":"p1","#)] {
        for (event, at) in [("PreToolUse", 10_100), ("PostToolUse", 15_000)] {
            hook(&mut r, &call(event, who, "Read", "tu-other"), at);
            assert_eq!(r.display, Display::Waiting, "{who} {event}");
        }
        // Its own call is the latest of its tool when it asked, also when
        // another of the same tool starts after it.
        hook(&mut r, &call("PreToolUse", who, "Bash", "tu-later"), 15_100);
        hook(&mut r, &call("PostToolUse", who, "Bash", "tu-later"), 15_200);
        assert_eq!(r.display, Display::Waiting, "{who}");
        let own = if who.contains("agent_id") { "tu-a1" } else { "tu-1" };
        hook(&mut r, &call("PostToolUse", who, "Bash", own), 16_000);
        assert_eq!(r.display, Display::Working, "{who}");
    }
}

/// A request that names its call is tied to that one, not to the latest.
#[test]
fn a_request_is_tied_to_the_call_it_names() {
    for who in [Some("a-1"), None] {
        let by = who.map_or(String::new(), |a| format!(r#""agent_id":"{a}","#));
        let call = |event: &str, id: &str| format!(r#"{{"hook_event_name":"{event}",{by}"tool_name":"WebFetch","tool_use_id":"{id}","tool_input":{{}}}}"#);
        let mut r = row();
        hook(&mut r, PROMPT, 100);
        for (event, id, at) in [("PreToolUse", "tu-1", 200), ("PreToolUse", "tu-2", 210), ("PermissionRequest", "tu-1", 300), ("PostToolUse", "tu-2", 900)] {
            hook(&mut r, &call(event, id), at);
        }
        assert_eq!(r.asked(who), Some((300, vec!["tu-1"])));
        hook(&mut r, &call("PostToolUse", "tu-1"), 1_000);
        assert_eq!(r.display, Display::Working, "{who:?}");
    }
}

/// The last call's `PostToolUse` (async) lands after the next one asked,
/// and that one's `PreToolUse` isn't here yet: the prompt on the screen is
/// waited on.
#[test]
fn a_late_end_of_the_call_before_does_not_hide_a_prompt() {
    for who in ["", "a-1"] {
        let mut r = row();
        hook(&mut r, PROMPT, 100);
        hook(&mut r, &call("PreToolUse", who, "Bash", "tu-0"), 200);
        hook(&mut r, &call("PermissionRequest", who, "Bash", ""), 1_000);
        hook(&mut r, &call("PostToolUse", who, "Bash", "tu-0"), 1_010);
        hook(&mut r, &call("PreToolUse", who, "Bash", "tu-1"), 1_020);
        r.apply(Evidence::Prompt(Some(FIRST)), 1_500);
        assert_eq!(r.display, Display::Waiting, "{who:?}");
        r.apply(Evidence::Prompt(None), 4_000);
        assert_eq!(r.display, Display::Working, "{who:?}");
    }
}

/// A menu on the screen with nothing asked moves nothing.
#[test]
fn a_menu_is_not_a_prompt() {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    assert!(!r.watch_screen());
    assert!(!r.apply(Evidence::Prompt(Some(FIRST)), 5_000).changed);
    assert_eq!(r.display, Display::Working);
}

#[test]
fn a_subagents_prompt_ends_with_the_subagent() {
    for end in [
        r#"{"hook_event_name":"SubagentStop","agent_id":"a-1","stop_hook_active":false}"#,
        r#"{"hook_event_name":"StopFailure","agent_id":"a-1"}"#,
        r#"{"hook_event_name":"PostToolUse","prompt_id":"p1","tool_name":"TaskStop","tool_use_id":"tu-s","tool_input":{"task_id":"a-1"},"tool_response":{"task_id":"a-1"}}"#,
        r#"{"hook_event_name":"SessionEnd","reason":"clear"}"#,
    ] {
        let mut r = a_subagent_asks();
        hook(&mut r, end, 20_000);
        assert_eq!((r.waits_on_person(), r.watch_screen()), (None, false), "{end}");
        r.apply(Evidence::Prompt(Some(FIRST)), 30_000);
        assert_ne!(r.display, Display::Waiting, "{end}");
    }
}

/// The one signal left when the screen can't be read: it ends the wait of
/// whoever went on, and nobody else's.
#[test]
fn moving_on_ends_ones_own_wait_only() {
    let mut r = a_subagent_asks();
    hook(&mut r, r#"{"hook_event_name":"PermissionRequest","agent_id":"a-2","tool_name":"Bash","tool_input":{"command":"make"}}"#, 10_500);
    r.apply(Evidence::MovedOn(Some("a-2")), 19_000);
    assert_eq!((r.is_waiting(Some("a-1")), r.is_waiting(Some("a-2"))), (true, false));
    r.apply(Evidence::MovedOn(None), 20_000);
    assert_eq!(r.display, Display::Waiting, "the subagent still asks");
    let mut r = the_lead_asks();
    r.apply(Evidence::MovedOn(None), 20_000);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Prompt(Some(FIRST)), 21_000);
    assert_eq!(r.display, Display::Waiting, "its prompt is on the screen after all");
    hook(&mut r, r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p2","prompt":"next"}"#, 22_000);
    assert_eq!((r.display, r.watch_screen()), (Display::Working, false), "a new turn waits on nothing");
}

/// Claude's own "somebody is waiting" notice names nobody: while a
/// subagent asks it is about that prompt, not about the lead's tool.
#[test]
fn the_notice_about_a_subagents_prompt_is_not_the_leads() {
    let mut r = a_subagent_asks();
    hook(&mut r, r#"{"hook_event_name":"PreToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-9","tool_input":{"command":"make"}}"#, 12_000);
    hook(&mut r, r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#, 16_000);
    assert_eq!((r.lead.state, r.waits_on_person().map(|w| w.by())), (LeadState::Working, Some("subagent")));
}

/// A row saved before this release comes back (its wait, with no ask kept,
/// ends on the screen too).
#[test]
fn a_row_saved_without_asks_comes_back_and_lets_go() {
    let mut saved = serde_json::to_value(a_subagent_asks()).expect("save");
    let o = saved.as_object_mut().expect("object");
    o.remove("asks").expect("asks are saved");
    o.remove("child_calls").expect("saved");
    o.remove("prompt_seen_at").expect("saved");
    o.remove("wait_confirmed").expect("saved");
    let mut r: Row = serde_json::from_value(saved).expect("an older saved row");
    assert!(r.watch_screen());
    assert_eq!(r.asked_at(), Some(200), "only the subagent's own start is known");
    r.apply(Evidence::Prompt(None), 20_000);
    assert_eq!(r.display, Display::Working);
}

/// `display` is `waiting` exactly when `waitsOnPerson` is there.
fn one_word(at: &str, r: &Row) {
    let j = r.to_json();
    assert_eq!(j["display"] == "waiting", !j["waitsOnPerson"].is_null(), "{at}: {j}");
}

/// Every step of every replay, and from each of them every other thing that
/// can happen next.
#[test]
fn a_row_says_waiting_exactly_when_it_says_who_waits() {
    use crate::activity::{replay, TitleSignal};
    let next = [
        Evidence::Prompt(Some(FIRST)),
        Evidence::Prompt(Some(MENU)),
        Evidence::Prompt(None),
        Evidence::MovedOn(None),
        Evidence::MovedOn(Some("a-1")),
        Evidence::LegacyHook("permission"),
        Evidence::LegacyHook("stop"),
        Evidence::Title(TitleSignal::Permission),
        Evidence::TranscriptInterrupt,
        Evidence::OwnerReleased,
        Evidence::PtyExited,
    ];
    let (mut waiting, mut silent) = (0, 0);
    for f in replay::claude_fixtures() {
        let steps = replay::replay(&f).steps;
        assert!(!steps.is_empty(), "{}", f.name);
        for (at, r) in &steps {
            one_word(at, r);
            if r.display == Display::Waiting { waiting += 1 } else { silent += 1 }
            let now = r.evidence_at.unwrap_or(0) + 1_000;
            for ev in next {
                let mut r = r.clone();
                r.apply(ev, now);
                one_word(&format!("{at}, then {ev:?}"), &r);
                r.tick(now + 2 * STALE_AFTER_MS);
                one_word(&format!("{at}, then {ev:?} and an hour"), &r);
                r.apply(Evidence::PtyExited, now + 3 * STALE_AFTER_MS);
                assert_eq!((r.display, r.waits_on_person(), r.watch_screen()), (Display::Idle, None, false), "{at}, {ev:?}: a dead session waits for nobody");
            }
        }
    }
    assert!(waiting > 0 && silent > 0, "both sides are walked: {waiting} waiting, {silent} not");
}

/// The two that no replay reaches: a row nothing has confirmed reads idle
/// whatever its books say, and `waiting` with no request in them still
/// says who.
#[test]
fn the_display_decides_whether_somebody_waits() {
    let mut r = the_lead_asks();
    r.confirmed = false;
    r.tick(20_000);
    assert_eq!((r.display, r.waits_on_person()), (Display::Idle, None));
    let mut r = row();
    (r.display, r.reason) = (Display::Waiting, Reason::WaitingQuestion);
    let w = r.waits_on_person().expect("somebody");
    assert_eq!((w.by(), w.on(), w.confirmed), ("lead", "question", true));
}
