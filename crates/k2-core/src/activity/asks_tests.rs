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
    r.apply(Evidence::Prompt(true), 11_000);
    assert_eq!(r.display, Display::Waiting, "still open");
    assert_eq!(r.evidence_at, Some(10_000), "a prompt standing there is none");
    let c = r.apply(Evidence::Prompt(false), 400_000);
    assert!(c.changed);
    assert_eq!((r.display, r.lead.state), (Display::Working, LeadState::Working));
    assert_eq!(r.counts().waiting, 0);
    assert_eq!((r.counts().subagents, r.waits_on_person()), (2, None), "it runs on");
    assert_eq!(r.to_json()["waitsOnPerson"], serde_json::Value::Null);
    assert_eq!(r.evidence_at, Some(400_000), "leaving its prompt is a sign of life");
    assert!(!r.watch_screen(), "its end is certain: it was seen open, then gone");
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}}"#, 460_000);
    assert_eq!(r.display, Display::Working);
}

#[test]
fn the_leads_answered_prompt_is_over_before_its_command_ends() {
    let mut r = the_lead_asks();
    let w = r.waits_on_person().expect("the lead waits");
    assert_eq!((w.by(), w.on(), w.since), ("lead", "permission", 10_000));
    assert_eq!(r.to_json()["waitsOnPerson"], serde_json::json!({ "by": "lead", "on": "permission", "since": 10_000, "confirmed": true }));
    r.apply(Evidence::Prompt(true), 11_000);
    r.apply(Evidence::Prompt(false), 20_000);
    assert_eq!((r.display, r.lead.state, r.reason), (Display::Working, LeadState::Working, Reason::ToolRunning));
    assert!(!r.watch_screen());
    hook(&mut r, r#"{"hook_event_name":"Stop","prompt_id":"p1","stop_hook_active":false,"background_tasks":[],"session_crons":[]}"#, 90_000);
    assert_eq!(r.display, Display::Idle);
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
        r.apply(Evidence::Prompt(true), t);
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
        r.apply(Evidence::Prompt(true), due + 21 * STALE_AFTER_MS);
        assert!(r.waits_on_person().expect("waits").confirmed);
        r.apply(Evidence::Prompt(false), due + 21 * STALE_AFTER_MS + 5);
        assert_eq!(r.display, Display::Working);
    }
    let mut r = the_lead_asks();
    r.tick(10_000 + STALE_AFTER_MS);
    assert_eq!(crate::activity::lock::status_target(&r), Some("sleeping"));
}

/// The input box was there because somebody was typing (Claude holds the
/// prompt back meanwhile): found open after all, it is waited on again.
#[test]
fn a_prompt_held_back_while_somebody_types_comes_back() {
    let mut r = a_subagent_asks();
    r.apply(Evidence::Prompt(false), 14_000);
    assert_eq!(r.display, Display::Working);
    assert!(r.watch_screen(), "its prompt was never seen: the end isn't certain");
    r.apply(Evidence::Prompt(true), 20_000);
    let w = r.waits_on_person().expect("waits again");
    assert_eq!((w.by(), w.since), ("subagent", 10_000));
    r.apply(Evidence::Prompt(false), 30_000);
    assert!(!r.watch_screen());

    let mut r = the_lead_asks();
    r.apply(Evidence::Prompt(false), 14_000);
    assert_eq!(r.lead.state, LeadState::Working);
    r.apply(Evidence::Prompt(true), 20_000);
    assert_eq!(r.waits_on_person().map(|w| w.by()), Some("lead"));
    // The call it was about ends as it always did.
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","prompt_id":"p1","tool_name":"Bash","tool_use_id":"tu-1","tool_input":{},"tool_response":{}}"#, 25_000);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Prompt(false), 26_000);
    assert!(!r.watch_screen());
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
        assert_eq!(r.asked(who), Some((300, Some("tu-1"))));
        hook(&mut r, &call("PostToolUse", "tu-1"), 1_000);
        assert_eq!(r.display, Display::Working, "{who:?}");
    }
}

/// With no name in the request, the guess can be the wrong one of several
/// calls: its end lets go, and the prompt still on the screen is waited on
/// again.
#[test]
fn a_wrong_guess_does_not_hide_a_real_prompt() {
    let mut r = a_subagent_asks();
    r.apply(Evidence::Prompt(true), 11_000);
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}}"#, 11_100);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Prompt(true), 11_500);
    assert_eq!(r.display, Display::Waiting);
    // Its own end (no call is known to be open any more), and the screen
    // agrees.
    hook(&mut r, r#"{"hook_event_name":"PostToolUse","agent_id":"a-1","tool_name":"Bash","tool_use_id":"tu-a1","tool_input":{},"tool_response":{}}"#, 12_000);
    r.apply(Evidence::Prompt(false), 13_000);
    assert!(!r.watch_screen());
    // A menu somebody opens later is nobody's prompt.
    r.apply(Evidence::Prompt(true), 60_000);
    assert_eq!(r.display, Display::Working);
}

/// A menu on the screen with nothing asked moves nothing.
#[test]
fn a_menu_is_not_a_prompt() {
    let mut r = row();
    hook(&mut r, PROMPT, 100);
    assert!(!r.watch_screen());
    assert!(!r.apply(Evidence::Prompt(true), 5_000).changed);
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
        r.apply(Evidence::Prompt(true), 30_000);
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
    r.apply(Evidence::Prompt(true), 21_000);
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
    o.remove("prompt_seen_at").expect("saved");
    o.remove("wait_confirmed").expect("saved");
    let mut r: Row = serde_json::from_value(saved).expect("an older saved row");
    assert!(r.watch_screen());
    assert_eq!(r.asked_at(), Some(200), "only the subagent's own start is known");
    r.apply(Evidence::Prompt(false), 20_000);
    assert_eq!((r.display, r.watch_screen()), (Display::Working, false));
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
        Evidence::Prompt(true),
        Evidence::Prompt(false),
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
