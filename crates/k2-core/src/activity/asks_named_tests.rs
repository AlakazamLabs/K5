//! What asks names a request, and every way Claude Code 2.1.358 ends one.
//! The hooks' order and times (ms after the `PermissionRequest`) are from a
//! real run of it, and so are the screens.

use super::*;
use crate::activity::prompt_screen::{self, ScreenSays};
use crate::activity::row::RowFacts;
use crate::agent_hooks::envelope::{self, HookHeaders};

const QUESTION: &str = "AskUserQuestion";
const QUESTION_OPEN: &str = include_str!("fixtures/asks-2.1.358/claude-2.1.358-question.txt");
const COMMAND_OPEN: &str = include_str!("fixtures/asks-2.1.358/claude-2.1.358-command.txt");
const DISMISSED: &str = include_str!("fixtures/asks-2.1.358/claude-2.1.358-after-esc.txt");

/// When the request comes.
const T: i64 = 100_000;

fn send(r: &mut Row, source: HookSource, body: &str, at: i64) {
    let headers = HookHeaders {
        pane: "s".into(),
        agent_pid: Some(100),
        source,
        hook_version: Some(2),
        cli_version: Some("2.1.358".into()),
        truncated: false,
        event_hint: None,
    };
    let env = envelope::parse(&headers, body.as_bytes()).expect("the hook parses");
    r.apply(Evidence::Hook(&env), at);
}

/// `who` (empty: the lead) reports `event` of `tool`; `id` as Claude sends
/// it: none in a `PermissionRequest`.
fn hook(r: &mut Row, event: &str, who: &str, tool: &str, id: &str, at: i64) {
    let mut body = serde_json::json!({ "hook_event_name": event, "prompt_id": "p1", "permission_mode": "bypassPermissions" });
    if !who.is_empty() {
        body["agent_id"] = who.into();
        body["agent_type"] = "general-purpose".into();
    }
    if !tool.is_empty() {
        body["tool_name"] = tool.into();
        body["tool_input"] = serde_json::json!({});
    }
    if !id.is_empty() && event != "PermissionRequest" {
        body["tool_use_id"] = id.into();
    }
    send(r, HookSource::Claude, &body.to_string(), at);
}

/// The lead at work, with subagent `a-1`.
fn at_work() -> Row {
    let mut r = Row::new(RowFacts { session_id: "s".into(), harness: "claude".into(), ..Default::default() }, 0);
    hook(&mut r, "UserPromptSubmit", "", "", "", T - 200);
    hook(&mut r, "SubagentStart", "a-1", "", "", T - 190);
    r
}

/// `who` asks with `tool`, as 2.1.358 says it.
fn asking(who: &str, tool: &str) -> Row {
    let mut r = at_work();
    hook(&mut r, "PreToolUse", who, tool, "tu-1", T - 40);
    hook(&mut r, "PermissionRequest", who, tool, "", T);
    r
}

fn look(r: &mut Row, screen: &str, at: i64) {
    let rows: Vec<String> = screen.lines().map(str::to_string).collect();
    let open = match prompt_screen::read("claude", &rows) {
        ScreenSays::Prompt => Some(prompt_screen::prompt_key(&rows)),
        ScreenSays::InputBox { .. } => None,
        ScreenSays::Unknown => panic!("a captured screen can't be read:\n{screen}"),
    };
    r.apply(Evidence::Prompt(open), at);
}

/// Who asks, for what, with which tool, in how many requests.
fn named(r: &Row) -> Option<(&'static str, &'static str, Option<&str>, usize)> {
    r.waits_on_person().map(|w| (w.by(), w.on(), r.asking_tool(), r.open_requests()))
}

const ASKERS: [(&str, &str); 2] = [("", "lead"), ("a-1", "subagent")];
const TOOLS: [(&str, &str); 4] = [(QUESTION, "question"), ("Bash", "permission"), ("Write", "permission"), ("ExitPlanMode", "permission")];

#[test]
fn the_tool_names_the_request_whichever_hook_comes_first() {
    let orders: [&[&str]; 3] = [&["PreToolUse", "PermissionRequest"], &["PermissionRequest", "PreToolUse"], &["PermissionRequest"]];
    for (who, by) in ASKERS {
        for (tool, on) in TOOLS {
            for order in orders {
                let mut r = at_work();
                for (i, event) in order.iter().enumerate() {
                    hook(&mut r, event, who, tool, "tu-1", T + 40 * i as i64);
                }
                assert_eq!(named(&r), Some((by, on, Some(tool), 1)), "{by}, {tool}, {order:?}");
            }
        }
        // An older Claude Code, or a lost hook: the question's own call says it.
        let mut r = at_work();
        hook(&mut r, "PreToolUse", who, QUESTION, "tu-1", T);
        assert_eq!(named(&r), Some((by, "question", Some(QUESTION), 1)), "{by}");
    }
}

/// Each ending that was measured, without a look at the screen where a hook
/// says it, and with one where none does.
#[test]
fn every_ending_ends_the_wait() {
    for (who, by) in ASKERS {
        for (tool, _) in TOOLS {
            for (end, after) in [("PostToolUse", 2_535), ("PostToolUseFailure", 2_917), ("PostToolUse", 60_000)] {
                let mut r = asking(who, tool);
                hook(&mut r, end, who, tool, "tu-1", T + after);
                assert_eq!(named(&r), None, "{by}, {tool}: yes, then {end} after {after}");
            }
            // Esc: no hook at all.
            let mut r = asking(who, tool);
            look(&mut r, if tool == QUESTION { QUESTION_OPEN } else { COMMAND_OPEN }, T + 1_000);
            assert!(named(&r).is_some(), "{by}, {tool}: it is on the screen");
            look(&mut r, DISMISSED, T + 4_000);
            assert_eq!(named(&r), None, "{by}, {tool}: Esc");
        }
        // The next prompt, or the end of whoever asked, before anybody
        // looked at the screen.
        for (tool, _) in TOOLS {
            let ends: &[(&str, i64)] = if who.is_empty() { &[("UserPromptSubmit", 14_664), ("Stop", 120_480), ("StopFailure", 120_480)] } else { &[("SubagentStop", 2_446)] };
            for (end, after) in ends {
                let mut r = asking(who, tool);
                hook(&mut r, end, who, "", "", T + after);
                assert_eq!(named(&r), None, "{by}, {tool}: {end}");
            }
        }
    }
}

/// A question that was dismissed is over at once. Booked as two requests, its
/// second one was never seen on the screen, and stayed for two minutes as a
/// permission nobody had asked for.
#[test]
fn a_dismissed_question_does_not_stay_for_two_minutes() {
    for (who, by) in ASKERS {
        let mut r = asking(who, QUESTION);
        look(&mut r, QUESTION_OPEN, T + 1_000);
        let mut stayed = Vec::new();
        for after in [4_000, 60_000, 120_000] {
            look(&mut r, DISMISSED, T + after);
            stayed.extend(named(&r).map(|n| (after, n.1)));
        }
        assert_eq!(stayed, [], "{by}: still waited on, at (ms) and as");
    }
}

/// A command and a question in one step: each keeps its own name and its own
/// end.
#[test]
fn a_question_beside_a_command_is_named_too() {
    for (who, by) in ASKERS {
        let mut r = asking(who, "Bash");
        hook(&mut r, "PreToolUse", who, QUESTION, "tu-2", T + 100);
        assert_eq!(r.open_requests(), 2, "{by}: the question's call alone says it");
        hook(&mut r, "PermissionRequest", who, QUESTION, "", T + 140);
        assert_eq!(named(&r), Some((by, "permission", Some("Bash"), 2)));
        hook(&mut r, "PostToolUse", who, "Bash", "tu-1", T + 5_000);
        assert_eq!(named(&r), Some((by, "question", Some(QUESTION), 1)));
        hook(&mut r, "PostToolUse", who, QUESTION, "tu-2", T + 9_000);
        assert_eq!(named(&r), None, "{by}");
    }
}

/// Claude gave up on a command by itself and the turn went on: no hook ever
/// ends that call. The next command's yes still ends the next wait.
#[test]
fn a_call_given_up_on_is_not_the_next_requests() {
    for (who, by) in ASKERS {
        let mut r = asking(who, "Bash");
        look(&mut r, COMMAND_OPEN, T + 1_000);
        look(&mut r, DISMISSED, T + 123_000);
        assert_eq!(named(&r), None, "{by}: its time ran out");
        hook(&mut r, "PreToolUse", who, "Bash", "tu-2", T + 125_000);
        hook(&mut r, "PermissionRequest", who, "Bash", "", T + 125_040);
        assert_eq!(named(&r), Some((by, "permission", Some("Bash"), 1)));
        hook(&mut r, "PostToolUse", who, "Bash", "tu-2", T + 130_000);
        assert_eq!(named(&r), None, "{by}");
    }
}

/// A custom program that said it waits, then asks a question with a tool.
#[test]
fn a_question_after_a_bare_notification_is_a_question() {
    let mut r = at_work();
    send(&mut r, HookSource::Custom, r#"{"hook_event_name":"Notification"}"#, T);
    assert_eq!(named(&r), Some(("lead", "permission", None, 1)));
    send(&mut r, HookSource::Custom, r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_use_id":"tu-1","tool_input":{}}"#, T + 5_000);
    assert_eq!(named(&r), Some(("lead", "question", Some(QUESTION), 1)));
}
