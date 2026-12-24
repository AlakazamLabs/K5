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

// ── Recorded with agy 1.6.1 (texts, paths and ids stripped) ─────────────

const TURN_DONE: &str = include_str!("fixtures/agy-1.6.1/turn-done.jsonl");
const ESC_DURING_COMMAND: &str = include_str!("fixtures/agy-1.6.1/esc-during-command.jsonl");
const ESC_THEN_LATE_TOOL: &str = include_str!("fixtures/agy-1.6.1/esc-during-answer-then-late-tool.jsonl");

/// Each recorded event, one every 100 ms from `from`.
fn replay(r: &mut Row, records: &str, from: i64) -> i64 {
    let mut at = from;
    for line in records.lines().filter(|l| !l.trim().is_empty()) {
        agy(r, line, at);
        at += 100;
    }
    at
}

/// A recorded turn: `SessionStart` (with the first prompt), model calls, a
/// shell command, `Stop` `NO_TOOL_CALL`.
#[test]
fn a_recorded_turn_works_and_ends_done() {
    let mut r = row();
    let mut at = 100;
    for (i, line) in TURN_DONE.lines().enumerate() {
        agy(&mut r, line, at);
        at += 100;
        if (1..7).contains(&i) {
            assert_eq!(r.display, Display::Working, "after record {i}");
        }
    }
    assert_eq!(r.display, Display::Idle);
    assert_eq!((r.lead.outcome, r.lead.end_reason), (Outcome::Success, Some(Reason::TurnDone)));
    assert_eq!((r.turn_counts().tools, r.turn_counts().commands), (1, 1));
}

/// Esc while a command runs: agy's last word is a model call, no `Stop`.
/// It stays working until its screen says it: the busy footer gone with
/// "Interrupted" there (the daemon's scan sends `false` only then).
#[test]
fn esc_ends_the_turn_interrupted_by_its_screen() {
    let mut r = row();
    let at = replay(&mut r, ESC_DURING_COMMAND, 100);
    assert_eq!(r.display, Display::Working, "no Stop came");
    r.apply(Evidence::Screen(true), at);
    assert_eq!(r.display, Display::Working, "its busy footer changes nothing while hooks drive");
    r.apply(Evidence::Screen(false), at + 3_000);
    assert_eq!(r.display, Display::Idle);
    assert_eq!((r.lead.outcome, r.lead.end_reason), (Outcome::Cancelled, Some(Reason::Interrupted)));
}

/// Esc during the answer, then the command it had sent to the background
/// reports its `PostToolUse` 45 s later: an interrupted session stays idle.
#[test]
fn a_late_tool_report_never_wakes_an_idle_session() {
    let mut r = row();
    let records: Vec<&str> = ESC_THEN_LATE_TOOL.lines().collect();
    agy(&mut r, records[0], 100);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Screen(false), 3_100);
    assert_eq!((r.display, r.lead.end_reason), (Display::Idle, Some(Reason::Interrupted)));
    agy(&mut r, records[1], 45_000);
    assert_eq!(r.display, Display::Idle, "the background command's late PostToolUse");
    assert_eq!(r.turn_counts().tools, 0, "nor counts as this turn's call");
    // A done turn too: only a model call starts work.
    let mut r = row();
    replay(&mut r, TURN_DONE, 100);
    for line in [tool("PostToolUse", "t-9", "run_command"), tool("PreToolUse", "t-9", "run_command"), r#"{"hookEventName":"PostInvocation","invocationNum":2}"#.to_string()] {
        agy(&mut r, &line, 50_000);
        assert_eq!(r.display, Display::Idle, "{line}");
    }
}

/// The footer gone while agy waits on a person (its prompt may hide it) is
/// no interrupt: the wait stands.
#[test]
fn a_hidden_footer_during_a_wait_is_no_interrupt() {
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    agy(&mut r, &tool("PreToolUse", "t-1", "run_command"), 200);
    r.apply(Evidence::Prompt(Some(7)), 300);
    assert_eq!(r.display, Display::Waiting);
    r.apply(Evidence::Screen(false), 3_300);
    assert_eq!(r.display, Display::Waiting);
}

/// A payload over 1 MiB comes as its event's name alone (`notify.sh`):
/// a cut `Stop` still ends the turn, a cut tool call keeps it working.
#[test]
fn a_cut_payload_still_counts_by_its_name() {
    let cut = |event: &str| {
        envelope::parse(
            &HookHeaders {
                pane: "s".into(),
                agent_pid: Some(100),
                source: HookSource::Agy,
                hook_version: Some(2),
                cli_version: None,
                truncated: true,
                event_hint: Some(event.into()),
            },
            b"",
        )
        .expect("a name-only envelope")
    };
    let mut r = row();
    agy(&mut r, &invocation(0), 100);
    r.apply(Evidence::Hook(&cut("PreToolUse")), 200);
    assert_eq!(r.display, Display::Working);
    r.apply(Evidence::Hook(&cut("Stop")), 300);
    assert_eq!((r.display, r.lead.end_reason), (Display::Idle, Some(Reason::TurnDone)));
}

/// The backstop when every signal above is lost: the agent process gone
/// (`OwnerReleased`) or its PTY (`PtyExited`) ends the turn; before that, a
/// turn no evidence has confirmed for `STALE_AFTER_MS` reads unverifiable,
/// never done.
#[test]
fn the_backstop_is_the_process_and_the_stale_time() {
    for end in [Evidence::OwnerReleased, Evidence::PtyExited] {
        let mut r = row();
        agy(&mut r, &invocation(0), 100);
        r.tick(100 + STALE_AFTER_MS - 1);
        assert_eq!(r.display, Display::Working, "{end:?}: not yet stale");
        r.tick(100 + STALE_AFTER_MS);
        assert_eq!(r.display, Display::Unverifiable, "{end:?}");
        r.apply(end, 100 + STALE_AFTER_MS + 1);
        assert_eq!(r.display, Display::Idle, "{end:?}");
    }
}
