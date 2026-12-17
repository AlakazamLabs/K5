//! The source-neutral report on the daemon's real store, with no pane: a
//! session that declared its own turn source, and one that did not.

use k2_core::activity::{ProtocolOutcome, ProtocolSignal};

use super::*;
use crate::activity_store::{self, SessionFacts};

fn register(sid: &str, program: &str) {
    activity_store::register(SessionFacts { session_id: sid.into(), agent_name: format!("tab-{sid}"), cwd: None, program: Some(program.into()) });
}

fn row(sid: &str) -> serde_json::Value {
    activity_store::row_json(sid).expect("a row")
}

/// A declared turn source makes a row that reports its own turns, decided
/// at registration: muted to everything else, its silence window set, and
/// its turns from [`report`]. A session with no turn source (a custom
/// model that names none) keeps the plain row, and a declaration after
/// registration changes nothing.
#[test]
fn a_declared_turn_source_reports_its_own_turns_and_nothing_else_does() {
    let _db = k2_core::db::init_for_tests();
    let window = k2_core::app_settings::load().pane_silence_window_ms();
    let sid = uuid::Uuid::new_v4().to_string();
    assert!(declare(&sid));
    register(&sid, "custom-model");
    assert!(activity_store::is_protocol(&sid), "a declared turn source: a protocol row");
    assert!(!crate::activity_transcript::is_tracked(&sid), "no transcript follower or screen scan");
    assert_eq!(activity_store::with_row(&sid, |r| r.facts.silence_window_ms).flatten(), Some(window), "its silence window from registration");
    let t0 = chrono::Utc::now().timestamp_millis() + 60_000;
    report(&sid, ProtocolSignal::TurnStarted { turn_id: "t1" }, &Step::TurnStarted { turn_id: "t1", delivery_id: None }, None, t0);
    let r = row(&sid);
    assert_eq!((r["display"].as_str(), r["evidenceSource"].as_str(), r["turnSeq"].as_u64()), (Some("working"), Some("protocol"), Some(1)), "{r}");
    report(&sid, ProtocolSignal::TurnEnded { turn_id: "t1", outcome: ProtocolOutcome::Ok }, &Step::TurnEnded { turn_id: "t1", delivery_id: None }, Some(TurnUsage { input: 5, ..TurnUsage::default() }), t0 + 10);
    assert_eq!(row(&sid)["display"], "idle", "its turn ended (usage for a session the ledger can't name is dropped, never fails)");
    activity_store::unregister(&sid);

    let plain = uuid::Uuid::new_v4().to_string();
    register(&plain, "custom-model");
    assert!(!activity_store::is_protocol(&plain), "no turn source: a plain row");
    assert!(!declare(&plain), "too late: decided at registration");
    assert!(!activity_store::is_protocol(&plain), "still a plain row");
    activity_store::unregister(&plain);
}

/// A declared source that starts a turn and then sends nothing never
/// leaves the row on `working`: it shows `unverifiable`, reason
/// `stale_no_evidence`, at the silence window after its last report.
#[test]
fn a_silent_declared_turn_decays_at_the_silence_window_with_its_reason() {
    let _db = k2_core::db::init_for_tests();
    let window = k2_core::app_settings::load().pane_silence_window_ms();
    let sid = uuid::Uuid::new_v4().to_string();
    assert!(declare(&sid));
    register(&sid, "custom-model");
    let t0 = chrono::Utc::now().timestamp_millis() + 60_000;
    report(&sid, ProtocolSignal::TurnStarted { turn_id: "t1" }, &Step::TurnStarted { turn_id: "t1", delivery_id: None }, None, t0);
    activity_store::tick_all(t0 + window - 1);
    assert_eq!(row(&sid)["display"], "working", "inside the window");
    activity_store::tick_all(t0 + window + 1);
    let r = row(&sid);
    assert_eq!((r["display"].as_str(), r["reason"].as_str()), (Some("unverifiable"), Some("stale_no_evidence")), "past the window, with its reason: {r}");
    activity_store::unregister(&sid);
}

/// Through the one report, for a source that is not a pane: each turn binds
/// only the Thread line whose delivery id it carries. Two Threads' lines
/// wait on one session; a heartbeat's turn (no Thread line) shows on
/// neither; Thread A's own turn shows on A only, with its tool, and guests
/// of A see it; B still shows nothing.
#[test]
fn the_report_binds_each_turn_to_its_own_thread_only() {
    let _db = k2_core::db::init_for_tests();
    crate::thread_activity::clear_for_tests();
    let sid = uuid::Uuid::new_v4().to_string();
    assert!(declare(&sid));
    register(&sid, "custom-model");
    let now = chrono::Utc::now().timestamp_millis();
    let line = |addr: &str| (format!("conv-{addr}-{sid}"), format!("turn-{addr}-{sid}"));
    let ((conv_a, turn_a), (conv_b, turn_b)) = (line("a"), line("b"));
    let id_a = crate::overlay_routes::thread_tag("a-ws", Some(&turn_a), false).delivery_id;
    crate::thread_activity::start_turn(&conv_a, "a-ws", &turn_a, now);
    crate::thread_activity::delivered(&conv_a, &turn_a, Some(&sid), None);
    crate::thread_activity::start_turn(&conv_b, "b-ws", &turn_b, now);
    crate::thread_activity::delivered(&conv_b, &turn_b, Some(&sid), None);
    let tool = |turn_id: &'static str, id: &'static str, line: &str| Step::Tool { id, turn_id, line: line.to_owned(), in_progress: true };
    let tool_signal = |id: &'static str| ProtocolSignal::Tool { id, tool: "execute", command: true, in_progress: true };
    // A heartbeat's turn: its delivery id names no Thread turn.
    report(&sid, ProtocolSignal::TurnStarted { turn_id: "hb" }, &Step::TurnStarted { turn_id: "hb", delivery_id: Some("m_abcdefghij") }, None, now + 10);
    report(&sid, tool_signal("c1"), &tool("hb", "c1", "Running `make secret-target`"), None, now + 20);
    assert!(crate::thread_activity::current_turn(&conv_a).is_none(), "A shows nothing of the heartbeat's turn");
    assert!(crate::thread_activity::current_turn(&conv_b).is_none(), "nor does B");
    report(&sid, ProtocolSignal::TurnEnded { turn_id: "hb", outcome: ProtocolOutcome::Ok }, &Step::TurnEnded { turn_id: "hb", delivery_id: None }, None, now + 30);
    // A's own turn.
    report(&sid, ProtocolSignal::TurnStarted { turn_id: "pa" }, &Step::TurnStarted { turn_id: "pa", delivery_id: Some(id_a.as_str()) }, None, now + 40);
    report(&sid, tool_signal("c2"), &tool("pa", "c2", "Running `cargo test`"), None, now + 50);
    let a = crate::thread_activity::current_turn(&conv_a).expect("A shows its own turn");
    assert!(a["line"].as_str().is_some_and(|l| l.contains("cargo test")), "{a}");
    assert!(crate::thread_activity::current_turn_guest(&conv_a).is_some(), "A's guests see A's own turn");
    assert!(crate::thread_activity::current_turn(&conv_b).is_none(), "B never shows A's turn");
    report(&sid, ProtocolSignal::TurnEnded { turn_id: "pa", outcome: ProtocolOutcome::Ok }, &Step::TurnEnded { turn_id: "pa", delivery_id: Some(id_a.as_str()) }, None, now + 60);
    assert!(crate::thread_activity::current_turn(&conv_a).is_none(), "A's turn ended with its own turn");
    activity_store::unregister(&sid);
}
