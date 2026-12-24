//! What Antigravity's (`agy`) own hooks do to its row: its payloads are
//! camelCase, its event names its own (`PreInvocation`, `Stop` with a
//! `terminationReason`), and it never says it asks.

use super::super::row::{Outcome, Reason, Row, RowFacts, STALE_AFTER_MS};
use super::super::{Display, Evidence};
use crate::agent_hooks::envelope::{self, HookHeaders, HookSource};

fn row() -> Row {
    Row::new(RowFacts { session_id: "s".into(), harness: "agy".into(), ..Default::default() }, 0)
}

fn agy(r: &mut Row, body: &str, at: i64) {
    let env = envelope::parse(
        &HookHeaders {
            pane: "s".into(),
            agent_pid: Some(100),
            source: HookSource::Agy,
            hook_version: Some(2),
            cli_version: None,
            truncated: false,
            event_hint: None,
        },
        body.as_bytes(),
    )
    .expect("an agy payload parses");
    r.apply(Evidence::Hook(&env), at);
}

fn invocation(n: u32) -> String {
    format!(r#"{{"hookEventName":"PreInvocation","conversationId":"c-1","invocationNum":{n},"initialNumSteps":3}}"#)
}

fn tool(event: &str, id: &str, name: &str) -> String {
    format!(r#"{{"hookEventName":"{event}","conversationId":"c-1","toolCall":{{"id":"{id}","name":"{name}","args":{{}}}},"stepIdx":4}}"#)
}

fn stop(reason: &str) -> String {
    format!(r#"{{"hookEventName":"Stop","conversationId":"c-1","executionNum":0,"terminationReason":"{reason}","fullyIdle":true}}"#)
}

/// A turn: its first model call says it works, its tool calls keep it
/// working (a shell call counted as a command), its `Stop` ends it.
#[test]
fn a_turn_works_counts_its_shell_calls_and_ends_on_stop() {
    let mut r = row();
    agy(&mut r, r#"{"hookEventName":"SessionStart","conversationId":"c-1"}"#, 50);
    assert_ne!(r.display, Display::Working, "a session that starts isn't at work");
    agy(&mut r, &invocation(0), 100);
    assert_eq!(r.display, Display::Working);
    agy(&mut r, &tool("PreToolUse", "t-1", "run_command"), 200);
    agy(&mut r, &tool("PostToolUse", "t-1", "run_command"), 300);
    agy(&mut r, &tool("PreToolUse", "t-2", "view_file"), 400);
    agy(&mut r, &tool("PostToolUse", "t-2", "view_file"), 450);
    agy(&mut r, &invocation(1), 500);
    assert_eq!(r.display, Display::Working);
    let counts = r.turn_counts();
    assert_eq!((counts.tools, counts.commands), (2, 1), "each call once, the shell one a command");
    agy(&mut r, &stop("NO_TOOL_CALL"), 600);
    assert_eq!(r.display, Display::Idle);
    assert_eq!((r.lead.outcome, r.lead.end_reason), (Outcome::Success, Some(Reason::TurnDone)));
}

/// Esc: agy's `Stop` says `USER_CANCELED`, and the turn ends interrupted;
/// an error ends it failed.
#[test]
fn a_canceled_turn_is_interrupted_and_an_error_failed() {
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    agy(&mut r, &tool("PreToolUse", "t-1", "run_command"), 200);
    agy(&mut r, &stop("USER_CANCELED"), 300);
    assert_eq!(r.display, Display::Idle);
    assert_eq!((r.lead.outcome, r.lead.end_reason), (Outcome::Cancelled, Some(Reason::Interrupted)));
    agy(&mut r, &invocation(0), 400);
    agy(&mut r, &stop("ERROR"), 500);
    assert_eq!((r.lead.outcome, r.lead.end_reason), (Outcome::Failure, Some(Reason::TurnFailed)));
}

/// agy never says it asks: a tool call may bring up its approval prompt,
/// and only the screen shows it (as Cursor's bar). The prompt is a wait on
/// a person; when it goes, agy works again.
#[test]
fn its_approval_prompt_on_the_screen_is_a_wait_on_a_person() {
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    agy(&mut r, &tool("PreToolUse", "t-1", "run_command"), 200);
    assert_eq!(r.display, Display::Working, "a call alone isn't a question");
    assert!(r.watch_screen(), "its prompt may come up");
    r.apply(Evidence::Prompt(Some(7)), 300);
    let w = r.waits_on_person().expect("the prompt is there");
    assert_eq!((w.by(), w.on()), ("lead", "permission"));
    assert_eq!(r.display, Display::Waiting);
    agy(&mut r, &tool("PostToolUse", "t-1", "run_command"), 5_000);
    assert_eq!(r.display, Display::Working, "answered: the call ran");
    agy(&mut r, &stop("NO_TOOL_CALL"), 6_000);
    assert_eq!((r.display, r.watch_screen()), (Display::Idle, false));
}

/// No `Stop` came (the program was killed): time never says done. The row
/// decays to unverifiable, and the program's exit ends it.
#[test]
fn a_lost_stop_never_reads_as_done() {
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    r.tick(100 + STALE_AFTER_MS);
    assert_eq!(r.display, Display::Unverifiable);
    r.apply(Evidence::PtyExited, 100 + STALE_AFTER_MS + 1);
    assert_eq!(r.display, Display::Idle);
}

/// Another process's `Stop` (a descendant) never ends the lead's turn.
#[test]
fn a_descendants_stop_does_not_end_the_turn() {
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    let mut env = envelope::parse(
        &HookHeaders {
            pane: "s".into(),
            agent_pid: Some(101),
            source: HookSource::Agy,
            hook_version: Some(2),
            cli_version: None,
            truncated: false,
            event_hint: None,
        },
        stop("NO_TOOL_CALL").as_bytes(),
    )
    .expect("parses");
    env.from_descendant = true;
    r.apply(Evidence::Hook(&env), 200);
    assert_eq!(r.display, Display::Working);
}

/// The envelope reads agy's camelCase names: the event, its conversation,
/// the tool call, why it stopped. A call's arguments are never kept.
#[test]
fn the_envelope_reads_agys_names_and_keeps_no_arguments() {
    let headers = HookHeaders {
        pane: "s".into(),
        agent_pid: Some(100),
        source: HookSource::parse("agy"),
        hook_version: Some(2),
        cli_version: None,
        truncated: false,
        event_hint: None,
    };
    assert_eq!(headers.source, HookSource::Agy);
    assert_eq!(HookSource::Agy.as_str(), "agy");
    let body = r#"{"hookEventName":"PreToolUse","conversationId":"c-9","cwd":"/w","toolCall":{"id":"t-3","name":"run_command","args":{"CommandLine":"echo secret-arg"}},"stepIdx":2,"lastUserInput":"private words"}"#;
    let env = envelope::parse(&headers, body.as_bytes()).expect("parses");
    assert_eq!(env.event, "PreToolUse");
    assert_eq!(env.session_id.as_deref(), Some("c-9"));
    assert_eq!((env.tool_name.as_deref(), env.tool_use_id.as_deref()), (Some("run_command"), Some("t-3")));
    assert_eq!(env.tool_line, None, "no line built from the arguments");
    assert!(!format!("{env:?}").contains("secret-arg") && !format!("{env:?}").contains("private words"));
    let env = envelope::parse(&headers, stop("USER_CANCELED").as_bytes()).expect("parses");
    assert_eq!((env.is_interrupt, env.source_field.as_deref()), (Some(true), Some("USER_CANCELED")));
    let env = envelope::parse(&headers, stop("NO_TOOL_CALL").as_bytes()).expect("parses");
    assert_eq!((env.is_interrupt, env.source_field.as_deref()), (Some(false), Some("NO_TOOL_CALL")));
}
