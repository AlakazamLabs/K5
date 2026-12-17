//! What a custom program's own reports (`hooks emit`) do to its row.

use super::super::row::{Outcome, Row, RowFacts};
use super::super::{Display, Evidence};
use crate::agent_hooks::envelope::{self, HookHeaders, HookSource};

fn row() -> Row {
    Row::new(RowFacts { session_id: "s".into(), harness: "my-agent".into(), ..Default::default() }, 0)
}

fn emit_as(source: HookSource, r: &mut Row, body: &str, at: i64) {
    let env = envelope::parse(
        &HookHeaders {
            pane: "s".into(),
            agent_pid: Some(100),
            source,
            hook_version: Some(2),
            cli_version: None,
            truncated: false,
            event_hint: None,
        },
        body.as_bytes(),
    )
    .expect("synthetic hook parses");
    r.apply(Evidence::Hook(&env), at);
}

fn emit(r: &mut Row, body: &str, at: i64) {
    emit_as(HookSource::Custom, r, body, at);
}

#[test]
fn a_bare_notification_says_waiting_with_no_tool_call_open() {
    for body in [r#"{"hook_event_name":"Notification"}"#, r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#] {
        let mut r = row();
        emit(&mut r, r#"{"hook_event_name":"UserPromptSubmit"}"#, 100);
        assert_eq!(r.display, Display::Working);
        emit(&mut r, body, 200);
        assert_eq!(r.display, Display::Waiting, "{body}");
        // The program carries on: its next tool event, or the next turn.
        emit(&mut r, r#"{"hook_event_name":"PostToolUse","tool_name":"save","tool_use_id":"t1"}"#, 300);
        assert_eq!(r.display, Display::Working, "{body}: answered");
        emit(&mut r, r#"{"hook_event_name":"Stop"}"#, 400);
        assert_eq!(r.display, Display::Idle);
    }
}

/// A program that reports nothing else (a sign-in question before its
/// first turn) can still say it waits.
#[test]
fn a_notification_before_the_first_turn_waits_and_one_after_stop_does_not() {
    let mut r = row();
    emit(&mut r, r#"{"hook_event_name":"SessionStart","source":"startup"}"#, 100);
    emit(&mut r, r#"{"hook_event_name":"Notification"}"#, 200);
    assert_eq!(r.display, Display::Waiting);
    emit(&mut r, r#"{"hook_event_name":"PreToolUse","tool_name":"save","tool_use_id":"t1"}"#, 300);
    assert_eq!(r.display, Display::Working, "its next tool call says the person answered");
    emit(&mut r, r#"{"hook_event_name":"Stop"}"#, 400);
    emit(&mut r, r#"{"hook_event_name":"Notification"}"#, 500);
    assert_eq!(r.display, Display::Idle, "a done program isn't waiting");
    emit(&mut r, r#"{"hook_event_name":"UserPromptSubmit"}"#, 600);
    emit(&mut r, r#"{"hook_event_name":"Notification"}"#, 700);
    assert_eq!(r.display, Display::Waiting, "the next turn may wait again");
}

#[test]
fn a_permission_request_waits_until_it_is_answered_either_way() {
    let mut r = row();
    emit(&mut r, r#"{"hook_event_name":"UserPromptSubmit"}"#, 100);
    emit(&mut r, r#"{"hook_event_name":"PreToolUse","tool_name":"shell","tool_use_id":"t1"}"#, 200);
    emit(&mut r, r#"{"hook_event_name":"PermissionRequest","tool_name":"shell"}"#, 300);
    assert_eq!(r.display, Display::Waiting);
    emit(&mut r, r#"{"hook_event_name":"PermissionDenied","tool_name":"shell","tool_use_id":"t1"}"#, 400);
    assert_eq!(r.display, Display::Working);
    emit(&mut r, r#"{"hook_event_name":"PreToolUse","tool_name":"shell","tool_use_id":"t2"}"#, 500);
    emit(&mut r, r#"{"hook_event_name":"PermissionRequest","tool_name":"shell"}"#, 600);
    assert_eq!(r.display, Display::Waiting);
    emit(&mut r, r#"{"hook_event_name":"PostToolUseFailure","tool_name":"shell","tool_use_id":"t2"}"#, 700);
    assert_eq!(r.display, Display::Working, "a failed call was still answered");
}

#[test]
fn a_stop_failure_ends_the_turn_as_failed() {
    let mut r = row();
    emit(&mut r, r#"{"hook_event_name":"UserPromptSubmit"}"#, 100);
    emit(&mut r, r#"{"hook_event_name":"StopFailure"}"#, 200);
    assert_eq!(r.display, Display::Idle);
    assert_eq!(r.lead.outcome, Outcome::Failure);
}

/// Claude's own `Notification` keeps its rule: with no tool call open it
/// says nothing about waiting.
#[test]
fn claudes_notification_is_unchanged() {
    for body in [r#"{"hook_event_name":"Notification"}"#, r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#] {
        let mut r = row();
        emit_as(HookSource::Claude, &mut r, r#"{"hook_event_name":"UserPromptSubmit","prompt_id":"p1"}"#, 100);
        emit_as(HookSource::Claude, &mut r, body, 200);
        assert_eq!(r.display, Display::Working, "{body}");
    }
}
