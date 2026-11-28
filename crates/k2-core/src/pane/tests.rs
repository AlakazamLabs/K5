//! The pane stores against a fresh, migrated database per test.

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState, PaneRunId};
use rusqlite::Connection;

use super::commands::{self, AckRecorded, EnqueueError};
use super::sessions::{self, PaneState, RecordPtyError, Redeemed, RedeemRefusal, Role, TurnChange};
use crate::agent_hooks::owner::{ProcInfo, ProcKey, ProcessTable};

const NOW: i64 = 1_800_000_000_000;
/// The silence window the reaper's tests pass (the setting's default).
const WINDOW_MS: i64 = 2 * 60 * 60 * 1000;
const WINDOW: std::time::Duration = std::time::Duration::from_millis(WINDOW_MS as u64);
const SECRET_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn run(id: &str) -> PaneRunId {
    PaneRunId::new(id).expect("run id")
}

fn deliver(id: &str, text: &str) -> Command {
    Command::Deliver { delivery_id: id.into(), text: text.into(), source: DeliverySource::Msg }
}

fn all_text(conn: &Connection) -> String {
    let mut out = String::new();
    for table in ["pane_sessions", "pane_commands"] {
        let mut stmt = conn.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let n = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            for i in 0..n {
                let v: rusqlite::types::Value = r.get(i).unwrap();
                out.push_str(&format!("{v:?}|"));
            }
        }
    }
    out
}

#[test]
fn a_claim_binds_a_secret_once_and_a_retry_with_the_same_secret_succeeds() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, "s-1", NOW).unwrap();
    assert_eq!(format!("{claim:?}"), "Claim(<redacted>)");
    let row = sessions::get(&conn, "s-1").unwrap().expect("row");
    assert_eq!(row.state, PaneState::Starting);
    assert!(row.claim_live() && !row.secret_bound());
    assert!(!all_text(&conn).contains(claim.as_str()), "only the claim's hash is stored");

    let first = sessions::redeem(&conn, "s-1", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW + 1).unwrap();
    assert_eq!(first, Redeemed::Bound { first: true });
    let row = sessions::get(&conn, "s-1").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Live);
    assert!(!row.claim_live(), "the claim is void once redeemed");
    assert_eq!(row.claim_voided_at, Some(NOW + 1));
    assert!(row.secret_matches(SECRET_A) && !row.secret_matches(SECRET_B));
    assert!(row.is_current_run(&run("r1")));
    assert!(!all_text(&conn).contains(SECRET_A), "only the secret's hash is stored");
    let dbg = format!("{row:?}");
    assert!(!dbg.contains(SECRET_A) && !dbg.contains("hash"), "{dbg}");

    // The reply was lost: the same claim and secret again.
    let retry = sessions::redeem(&conn, "s-1", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW + 2).unwrap();
    assert_eq!(retry, Redeemed::Bound { first: false });
    // After a daemon restart the pane says hello with no claim.
    let again = sessions::redeem(&conn, "s-1", None, SECRET_A, &run("r1"), 1, NOW + 3).unwrap();
    assert_eq!(again, Redeemed::Bound { first: false });
    assert_eq!(sessions::get(&conn, "s-1").unwrap().unwrap().state, PaneState::Live);
}

#[test]
fn a_second_redemption_with_a_different_secret_fails_the_session() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, "s-2", NOW).unwrap();
    sessions::redeem(&conn, "s-2", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW).unwrap();
    let thief = sessions::redeem(&conn, "s-2", Some(claim.as_str()), SECRET_B, &run("r9"), 1, NOW + 5).unwrap();
    assert_eq!(thief, Redeemed::Refused(RedeemRefusal::SecretMismatch));
    let row = sessions::get(&conn, "s-2").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Dead);
    assert_eq!(row.state_reason.as_deref(), Some(sessions::reason::CLAIM_SPENT));
    assert!(row.is_current_run(&run("r1")), "the refused run never became current");
    // Even the right secret is refused now.
    let late = sessions::redeem(&conn, "s-2", None, SECRET_A, &run("r1"), 1, NOW + 6).unwrap();
    assert_eq!(late, Redeemed::Refused(RedeemRefusal::Dead));
}

#[test]
fn hello_without_the_right_claim_binds_nothing() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, "s-3", NOW).unwrap();
    for bad in [None, Some("not-the-claim"), Some("")] {
        let r = sessions::redeem(&conn, "s-3", bad, SECRET_A, &run("r1"), 1, NOW).unwrap();
        assert_eq!(r, Redeemed::Refused(RedeemRefusal::BadClaim), "{bad:?}");
    }
    assert_eq!(
        sessions::redeem(&conn, "s-3", Some(claim.as_str()), "short", &run("r1"), 1, NOW).unwrap(),
        Redeemed::Refused(RedeemRefusal::BadSecret)
    );
    assert_eq!(
        sessions::redeem(&conn, "nope", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW).unwrap(),
        Redeemed::Refused(RedeemRefusal::NoSession)
    );
    let row = sessions::get(&conn, "s-3").unwrap().unwrap();
    assert!(row.claim_live() && !row.secret_bound() && row.state == PaneState::Starting);

    // A claim voided by the PTY's exit can't be redeemed.
    sessions::mark_dead(&conn, "s-3", sessions::reason::PTY_EXITED, NOW + 1).unwrap();
    assert_eq!(
        sessions::redeem(&conn, "s-3", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW + 2).unwrap(),
        Redeemed::Refused(RedeemRefusal::Dead)
    );
    assert!(!sessions::get(&conn, "s-3").unwrap().unwrap().claim_live());
    assert!(!sessions::mark_dead(&conn, "s-3", sessions::reason::NO_POLL, NOW + 3).unwrap(), "death is reported once");
}

struct Table(Vec<ProcInfo>);
impl ProcessTable for Table {
    fn info(&self, pid: i32) -> Option<ProcInfo> {
        self.0.iter().copied().find(|p| p.pid == pid)
    }
}

#[test]
fn the_pty_child_is_recorded_with_its_start_time() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, "s-4", NOW).unwrap();
    let table = Table(vec![ProcInfo { pid: 4242, ppid: 1, start_time: 777 }]);
    let key = sessions::record_pty_child_in(&conn, &table, "s-4", claim.as_str(), 4242, NOW).unwrap();
    assert_eq!(key, ProcKey { pid: 4242, start_time: 777 });
    assert_eq!(sessions::get(&conn, "s-4").unwrap().unwrap().pty, Some(key));
    assert!(matches!(sessions::record_pty_child_in(&conn, &table, "s-4", claim.as_str(), 99, NOW), Err(RecordPtyError::NotRunning(99))));
    assert!(matches!(sessions::record_pty_child_in(&conn, &table, "nope", claim.as_str(), 4242, NOW), Err(RecordPtyError::NoSession)));
}

#[test]
fn commands_are_numbered_and_a_sent_one_goes_again_only_to_the_same_run() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    assert!(matches!(commands::enqueue_in(&conn, "s-5", &Command::Stop, NOW), Err(EnqueueError::NoSession)));
    sessions::mint_claim_in(&conn, "s-5", NOW).unwrap();
    assert_eq!(commands::enqueue_in(&conn, "s-5", &deliver("m_1", "hello"), NOW).unwrap(), 1);
    assert_eq!(commands::enqueue_in(&conn, "s-5", &Command::Interrupt, NOW + 1).unwrap(), 2);
    assert_eq!(commands::poll_cursor(&conn, "s-5").unwrap(), 1);

    let served = commands::take_unsent(&conn, "s-5", 1, "r1", NOW + 10).unwrap();
    assert_eq!(served.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(served[0].at_ms, NOW as u64);
    assert_eq!(served[0].body, deliver("m_1", "hello"));
    assert_eq!(commands::get(&conn, "s-5", 1).unwrap().unwrap().sent_run_id.as_deref(), Some("r1"));

    // The run that received them polls past them: nothing again.
    assert!(commands::take_unsent(&conn, "s-5", 3, "r1", NOW + 11).unwrap().is_empty());
    // Another run never gets a sent command, whatever its cursor.
    for from in [0, 1, 2, 3] {
        assert!(commands::take_unsent(&conn, "s-5", from, "r2", NOW + 11).unwrap().is_empty(), "from={from}");
    }
    assert_eq!(commands::poll_cursor(&conn, "s-5").unwrap(), 3, "hello's cursor is past what was sent, for any run");
    // The same run polling at 2 never received 2 (its reply was lost):
    // served to it again; the pane dedups by number.
    let again = commands::take_unsent(&conn, "s-5", 2, "r1", NOW + 12).unwrap();
    assert_eq!(again.iter().map(|c| c.seq).collect::<Vec<_>>(), [2]);
    let unacked = commands::sent_unacked(&conn, "s-5").unwrap();
    assert_eq!(unacked.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2]);

    // A reply that could not be written: unmarked, so any run gets it.
    assert_eq!(commands::unmark_sent(&conn, "s-5", &[1]).unwrap(), 1);
    let r2 = commands::take_unsent(&conn, "s-5", 1, "r2", NOW + 13).unwrap();
    assert_eq!(r2.iter().map(|c| c.seq).collect::<Vec<_>>(), [1]);
    // An acked command is never served again, to anyone.
    commands::record_ack(&conn, "s-5", 1, &AckResult::Accepted { turn_id: None }, NOW + 14).unwrap();
    assert!(commands::take_unsent(&conn, "s-5", 1, "r2", NOW + 15).unwrap().is_empty());
    assert_eq!(commands::unmark_sent(&conn, "s-5", &[1]).unwrap(), 0, "an acked row stays sent");

    // `from` narrows: a third command below the cursor is not served.
    assert_eq!(commands::enqueue_in(&conn, "s-5", &Command::Stop, NOW + 16).unwrap(), 3);
    assert!(commands::take_unsent(&conn, "s-5", 4, "r2", NOW + 17).unwrap().is_empty());
    assert_eq!(commands::take_unsent(&conn, "s-5", 3, "r2", NOW + 17).unwrap().len(), 1);
}

#[test]
fn an_ack_records_the_state_and_a_terminal_state_clears_the_body() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-6", NOW).unwrap();
    commands::enqueue_in(&conn, "s-6", &deliver("m_6", "secret plan"), NOW).unwrap();
    commands::enqueue_in(&conn, "s-6", &deliver("m_7", "second"), NOW).unwrap();
    commands::enqueue_in(&conn, "s-6", &deliver("m_8", "third"), NOW).unwrap();
    assert_eq!(
        commands::record_ack(&conn, "s-6", 1, &AckResult::Accepted { turn_id: None }, NOW).unwrap(),
        AckRecorded::NotSent
    );
    commands::take_unsent(&conn, "s-6", 1, "r1", NOW + 1).unwrap();

    // waiting_in_turn keeps the body; then accepted clears it.
    let r = commands::record_ack(&conn, "s-6", 1, &AckResult::WaitingInTurn, NOW + 2).unwrap();
    assert!(matches!(r, AckRecorded::Recorded { state: DeliveryState::WaitingInTurn, .. }));
    assert!(commands::get(&conn, "s-6", 1).unwrap().unwrap().has_body);
    let r = commands::record_ack(&conn, "s-6", 1, &AckResult::Accepted { turn_id: Some("t-1".into()) }, NOW + 3).unwrap();
    assert_eq!(
        r,
        AckRecorded::Recorded { kind: "deliver".into(), delivery_id: Some("m_6".into()), state: DeliveryState::Accepted }
    );
    let st = commands::state_in(&conn, "m_6").unwrap().unwrap();
    assert_eq!(st.state, DeliveryState::Accepted);
    assert_eq!(st.turn_id.as_deref(), Some("t-1"));
    assert_eq!(st.acked_at, Some(NOW + 3));
    assert!(!st.has_body, "message text does not stay once accepted");
    assert!(!all_text(&conn).contains("secret plan"));
    // A repeat changes nothing.
    assert_eq!(
        commands::record_ack(&conn, "s-6", 1, &AckResult::Failed { reason: "x".into(), error_kind: None }, NOW + 4).unwrap(),
        AckRecorded::Repeated
    );
    assert_eq!(commands::state_in(&conn, "m_6").unwrap().unwrap().state, DeliveryState::Accepted);

    let refused: AckResult =
        serde_json::from_value(serde_json::json!({"kind": "refused", "reason": "busy", "error_kind": "unsupported"}))
            .expect("a refused ack");
    commands::record_ack(&conn, "s-6", 2, &refused, NOW + 5).unwrap();
    let st = commands::state_in(&conn, "m_7").unwrap().unwrap();
    assert_eq!((st.state, st.state_reason.as_deref(), st.error_kind.as_deref()), (DeliveryState::Refused, Some("busy"), Some("unsupported")));
    assert!(!st.has_body);
    commands::record_ack(&conn, "s-6", 3, &AckResult::Failed { reason: "gone".into(), error_kind: None }, NOW + 5).unwrap();
    assert!(!commands::get(&conn, "s-6", 3).unwrap().unwrap().has_body);
    assert_eq!(commands::record_ack(&conn, "s-6", 99, &AckResult::WaitingInTurn, NOW).unwrap(), AckRecorded::Unknown);
}

#[test]
fn a_dead_session_takes_no_command_and_a_large_deliver_is_refused() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-7", NOW).unwrap();
    let big = deliver("m_big", &"\"".repeat(k5_agent_link::MAX_DELIVER_BYTES / 2 + 10));
    assert!(matches!(commands::enqueue_in(&conn, "s-7", &big, NOW), Err(EnqueueError::TooLarge)));
    // Every other command is held to the event limit.
    let answer = Command::Answer { request_id: "q".into(), option_id: None, text: Some("x".repeat(k5_agent_link::MAX_EVENT_BYTES)), answered_by: None };
    assert!(matches!(commands::enqueue_in(&conn, "s-7", &answer, NOW), Err(EnqueueError::TooLarge)));
    sessions::mark_dead(&conn, "s-7", sessions::reason::PTY_EXITED, NOW).unwrap();
    assert!(matches!(commands::enqueue_in(&conn, "s-7", &Command::Stop, NOW), Err(EnqueueError::Dead)));
}

#[test]
fn the_sweep_deletes_terminal_rows_past_30_days_and_keeps_the_rest() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let day = 24 * 60 * 60 * 1000;
    let old = NOW - 31 * day;
    sessions::mint_claim_in(&conn, "s-8", old).unwrap();
    for (i, id) in ["m_old_acked", "m_old_waiting", "m_new_acked"].iter().enumerate() {
        commands::enqueue_in(&conn, "s-8", &deliver(id, "text"), if i == 2 { NOW - 29 * day } else { old }).unwrap();
    }
    commands::take_unsent(&conn, "s-8", 1, "r1", old).unwrap();
    commands::record_ack(&conn, "s-8", 1, &AckResult::Accepted { turn_id: None }, old).unwrap();
    commands::record_ack(&conn, "s-8", 2, &AckResult::WaitingInTurn, old).unwrap();
    commands::record_ack(&conn, "s-8", 3, &AckResult::Accepted { turn_id: None }, NOW - 29 * day).unwrap();
    // A body left on a terminal row (an older build) is cleared too.
    conn.execute("UPDATE pane_commands SET body = 'left over' WHERE seq = 3", []).unwrap();

    // The sinks were told of the old accepted row's move.
    commands::mark_told(&conn, "s-8", 1, DeliveryState::Accepted).unwrap();
    commands::mark_told(&conn, "s-8", 3, DeliveryState::Accepted).unwrap();
    let n = commands::sweep(&conn, NOW).unwrap();
    assert_eq!(n.deleted, 1, "only the old terminal row goes");
    // A message waiting for its turn's end past 7 days fails visibly,
    // and stays until its sinks are told.
    assert_eq!(n.failed, vec![("s-8".to_owned(), 2)]);
    assert!(commands::state_in(&conn, "m_old_acked").unwrap().is_none());
    let w = commands::state_in(&conn, "m_old_waiting").unwrap().expect("kept until its sender is told");
    assert_eq!((w.state, w.state_reason.as_deref()), (DeliveryState::Failed, Some(commands::TURN_NEVER_ENDED)));
    let kept = commands::state_in(&conn, "m_new_acked").unwrap().unwrap();
    assert!(!kept.has_body);

    // Once the session is dead and old, its rows and the session go.
    conn.execute("UPDATE pane_sessions SET state = 'dead', updated_at = ?1 WHERE session_id = 's-8'", [old]).unwrap();
    commands::sweep(&conn, NOW + 2 * day).unwrap();
    assert!(commands::state_in(&conn, "m_old_waiting").unwrap().is_none());
    commands::sweep(&conn, NOW + 40 * day).unwrap();
    assert!(sessions::get(&conn, "s-8").unwrap().is_none());
}

#[test]
fn events_move_the_stored_cursor_time_and_turn() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-9", NOW).unwrap();
    // Received at NOW + 10 (an event's own time is never later than receipt).
    sessions::note_events(&conn, "s-9", 5, Some(NOW + 5), &TurnChange::Started("t-1".into()), NOW + 10).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.last_event_at_ms, row.turn_in_flight.as_deref()), (5, Some(NOW + 5), Some("t-1")));
    // A replayed, older batch moves nothing back.
    sessions::note_events(&conn, "s-9", 3, Some(NOW + 1), &TurnChange::Keep, NOW + 10).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.last_event_at_ms, row.turn_in_flight.as_deref()), (5, Some(NOW + 5), Some("t-1")));
    sessions::note_events(&conn, "s-9", 9, None, &TurnChange::Ended, NOW).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.turn_in_flight), (9, None));
    // raw and back; never out of dead.
    assert!(!sessions::set_raw(&conn, "s-9", Some(sessions::RawFor::RawCli), NOW).unwrap(), "a starting session is not raw");
    conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = 's-9'", []).unwrap();
    assert!(sessions::set_raw(&conn, "s-9", Some(sessions::RawFor::RawCli), NOW).unwrap());
    assert_eq!(sessions::get(&conn, "s-9").unwrap().unwrap().state, PaneState::Raw);
    sessions::mark_dead(&conn, "s-9", sessions::reason::PTY_EXITED, NOW).unwrap();
    assert!(!sessions::set_raw(&conn, "s-9", None, NOW).unwrap());
}

/// A pane that dies mid-turn never sends `turn_ended`: death and the next
/// mint end the turn, so the reaper never sees one that cannot end.
#[test]
fn death_and_a_new_claim_end_the_turn_in_flight() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-10", NOW).unwrap();
    sessions::set_launch_spec_in(&conn, "s-10", &launch(), NOW).unwrap();
    sessions::note_session_event(&conn, "s-10", Some(GROK_VENDOR), NOW + 1).unwrap();
    sessions::note_events(&conn, "s-10", 7, Some(NOW + 2), &TurnChange::Started("t-9".into()), NOW + 3).unwrap();
    conn.execute(
        "UPDATE pane_sessions SET stuck_noted_since = 7, last_out_of_turn_at_ms = 8 WHERE session_id = 's-10'",
        [],
    )
    .unwrap();
    assert!(sessions::mark_dead(&conn, "s-10", sessions::reason::NO_POLL, NOW + 4).unwrap());
    let row = sessions::get(&conn, "s-10").unwrap().unwrap();
    assert_eq!((row.turn_in_flight, row.stuck_noted_since, row.last_out_of_turn_at_ms), (None, None, None));
    assert_eq!(row.launch_spec_json, None, "a dead row keeps no LaunchSpec (its env_set, its brief)");

    // The next spawn's claim: the turn and the old launch are gone; the
    // numbering and the vendor session (for resume) stay.
    sessions::note_events(&conn, "s-10", 7, None, &TurnChange::Started("t-9".into()), NOW + 5).unwrap();
    sessions::mint_claim_in(&conn, "s-10", NOW + 6).unwrap();
    let row = sessions::get(&conn, "s-10").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Starting);
    assert_eq!((row.turn_in_flight, row.launch_spec_json, row.agent_ready_at), (None, None, None));
    assert_eq!(row.last_event_seq, 7);
    assert_eq!(row.vendor_session_id.as_deref(), Some(GROK_VENDOR));
}

/// A Grok vendor session id (a UUID, as the shape rule wants for grok).
const GROK_VENDOR: &str = "3e4f5a6b-7c8d-4e9f-a0b1-c2d3e4f5a6b7";

#[test]
fn the_session_event_records_the_vendor_session_and_readiness_once() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-11", NOW).unwrap();
    assert_eq!(sessions::get(&conn, "s-11").unwrap().unwrap().agent_ready_at, None);
    sessions::note_session_event(&conn, "s-11", None, NOW + 1).unwrap();
    sessions::note_session_event(&conn, "s-11", Some("vendor-2"), NOW + 2).unwrap();
    let row = sessions::get(&conn, "s-11").unwrap().unwrap();
    assert_eq!(row.agent_ready_at, Some(NOW + 1), "the first session event");
    assert_eq!(row.vendor_session_id.as_deref(), Some("vendor-2"));
    // A pane clock that runs ahead is held to the daemon's.
    sessions::note_events(&conn, "s-11", 1, Some(NOW + 999_999), &TurnChange::Keep, NOW + 3).unwrap();
    assert_eq!(sessions::get(&conn, "s-11").unwrap().unwrap().last_event_at_ms, Some(NOW + 3));
}

#[test]
fn an_ack_reason_is_redacted_whole_then_cut_to_1_kib() {
    const KEY: &str = "vault-value-0a1b2c3d4e5f";
    crate::redaction::install_for_tests();
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-12", NOW).unwrap();
    for id in ["m_12a", "m_12b"] {
        commands::enqueue_in(&conn, "s-12", &deliver(id, "x"), NOW).unwrap();
    }
    commands::take_unsent(&conn, "s-12", 1, "r1", NOW).unwrap();

    // A value inside the first KiB, and long multi-byte text after it.
    let reason = format!("the key {KEY} was refused {}", "\u{e9}".repeat(2000));
    commands::record_ack(&conn, "s-12", 1, &AckResult::Failed { reason, error_kind: None }, NOW).unwrap();
    let stored = commands::state_in(&conn, "m_12a").unwrap().unwrap().state_reason.expect("a reason");
    assert!(stored.starts_with("the key [k2v:TEST_KEY] was refused"), "{stored}");
    assert!(stored.len() <= commands::ACK_REASON_MAX_BYTES, "{}", stored.len());

    // A value across the 1 KiB cut: redacted whole, never half kept.
    let pad = "p".repeat(commands::ACK_REASON_MAX_BYTES - KEY.len() / 2);
    let reason = format!("{pad}{KEY} and more");
    commands::record_ack(&conn, "s-12", 2, &AckResult::Failed { reason, error_kind: None }, NOW).unwrap();
    let stored = commands::state_in(&conn, "m_12b").unwrap().unwrap().state_reason.expect("a reason");
    assert!(stored.len() <= commands::ACK_REASON_MAX_BYTES, "{}", stored.len());
    assert!(!stored.contains(&KEY[..KEY.len() / 2]), "the first half of the value survived the cut");
    assert!(!stored.contains("vault-value"), "{}", &stored[stored.len().saturating_sub(40)..]);
}

/// A LaunchSpec told apart by its raw line.
fn launch_named(raw: &str) -> k5_agent_link::LaunchSpec {
    let mut l = launch();
    l.raw_argv = vec![raw.to_owned()];
    l
}

fn raw_of(spec: Option<Result<k5_agent_link::LaunchSpec, serde_json::Error>>) -> Option<String> {
    spec.map(|s| s.expect("parses").raw_argv[0].clone())
}

/// A spawn stores its LaunchSpec under its own claim. A
/// takeover's waits in its own slot (hello hands it to the run taking over)
/// and becomes the session's only at the hand-over; a cancelled takeover
/// leaves the current run's as it was; a spawn whose claim was superseded
/// writes nothing; a dead row keeps none.
#[test]
fn a_takeovers_launch_spec_waits_in_its_own_slot_and_a_superseded_spawn_writes_none() {
    use sessions::SpecStored;
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let sid = "s-spec";
    // A slow first spawn whose claim was re-minted writes nothing.
    let slow = sessions::mint_claim_in(&conn, sid, NOW).unwrap();
    let c1 = sessions::mint_claim_in(&conn, sid, NOW + 1).unwrap();
    assert_eq!(sessions::store_launch_spec_in(&conn, sid, slow.as_str(), &launch_named("slow"), NOW + 2).unwrap(), SpecStored::Superseded);
    assert_eq!(sessions::store_launch_spec_in(&conn, sid, c1.as_str(), &launch_named("current"), NOW + 2).unwrap(), SpecStored::Current);
    sessions::record_pty_in(&conn, sid, ProcKey { pid: 4242, start_time: 7 }, NOW + 3).unwrap();
    assert!(matches!(sessions::redeem(&conn, sid, Some(c1.as_str()), SECRET_A, &run("run-a"), 2, NOW + 4).unwrap(), Redeemed::Bound { .. }));
    // A takeover: its spec in its own slot; the current run's unchanged.
    let c2 = sessions::mint_claim_in(&conn, sid, NOW + 5).unwrap();
    assert!(c2.takeover());
    assert_eq!(sessions::store_launch_spec_in(&conn, sid, c2.as_str(), &launch_named("next"), NOW + 6).unwrap(), SpecStored::Next);
    let row = sessions::get(&conn, sid).unwrap().unwrap();
    assert_eq!(raw_of(row.launch_spec_for(Role::Current)).as_deref(), Some("current"));
    assert_eq!(raw_of(row.launch_spec_for(Role::Next)).as_deref(), Some("next"));
    assert_eq!(raw_of(row.launch_spec()).as_deref(), Some("current"), "the takeover never writes the current run's");
    // Cancelled: the current run's stays, the takeover's is gone.
    assert!(sessions::cancel_next(&conn, sid, NOW + 7).unwrap().cancelled);
    let row = sessions::get(&conn, sid).unwrap().unwrap();
    assert_eq!((raw_of(row.launch_spec()).as_deref(), row.next_launch_spec_json.as_deref()), (Some("current"), None));
    assert_eq!(sessions::store_launch_spec_in(&conn, sid, c2.as_str(), &launch_named("late"), NOW + 8).unwrap(), SpecStored::Superseded, "a cancelled takeover's late store");
    // Another takeover, handed over: its spec becomes the session's.
    let c3 = sessions::mint_claim_in(&conn, sid, NOW + 9).unwrap();
    assert_eq!(sessions::store_launch_spec_in(&conn, sid, c3.as_str(), &launch_named("handed"), NOW + 10).unwrap(), SpecStored::Next);
    conn.execute("UPDATE pane_sessions SET next_secret_hash = 'bound' WHERE session_id = ?1", [sid]).unwrap();
    assert!(sessions::promote_next(&conn, sid, NOW + 11).unwrap().is_some());
    let row = sessions::get(&conn, sid).unwrap().unwrap();
    assert_eq!((raw_of(row.launch_spec()).as_deref(), row.next_launch_spec_json.as_deref()), (Some("handed"), None));
    // Dead: no LaunchSpec is kept.
    assert!(sessions::mark_dead(&conn, sid, sessions::reason::PTY_EXITED, NOW + 12).unwrap());
    let row = sessions::get(&conn, sid).unwrap().unwrap();
    assert_eq!((row.launch_spec_json, row.next_launch_spec_json), (None, None));
}

fn launch() -> k5_agent_link::LaunchSpec {
    serde_json::from_value(serde_json::json!({
        "harness": "grok", "protocol_argv": ["grok"], "raw_argv": ["grok"],
        "approval_mode": "never", "profile": { "no_response_timeout_secs": 120 }
    }))
    .expect("launch")
}

/// The claim variable: the contract's default is the registry's name for
/// this brand, the one the daemon writes.
#[test]
fn the_claim_variable_is_the_registry_name_the_daemon_writes() {
    assert_eq!(sessions::claim_env_name(), k5_agent_link::CLAIM_ENV);
    assert!(k2_client::env_names::PANE_CLAIM.contains(&k5_agent_link::CLAIM_ENV));
}

/// A late exit of an old PTY child never kills a re-minted session.
#[test]
fn an_old_childs_exit_leaves_a_re_minted_session_alone() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let old = ProcKey { pid: 4242, start_time: 777 };
    sessions::mint_claim_in(&conn, "s-13", NOW).unwrap();
    sessions::record_pty_in(&conn, "s-13", old, NOW).unwrap();
    // Re-minted (a new spawn under the same id): no child recorded yet.
    sessions::mint_claim_in(&conn, "s-13", NOW + 1).unwrap();
    assert!(!sessions::mark_dead_if_child(&conn, "s-13", Some(old), sessions::reason::PTY_EXITED, NOW + 2).unwrap());
    assert_eq!(sessions::get(&conn, "s-13").unwrap().unwrap().state, PaneState::Starting);
    // The new child recorded; the old one's exit changes nothing.
    let new = ProcKey { pid: 4243, start_time: 778 };
    sessions::record_pty_in(&conn, "s-13", new, NOW + 3).unwrap();
    assert!(!sessions::mark_dead_if_child(&conn, "s-13", Some(old), sessions::reason::PTY_EXITED, NOW + 4).unwrap());
    assert_eq!(sessions::get(&conn, "s-13").unwrap().unwrap().state, PaneState::Starting);
    // The new child's exit ends it.
    assert!(sessions::mark_dead_if_child(&conn, "s-13", Some(new), sessions::reason::PTY_EXITED, NOW + 5).unwrap());
    assert_eq!(sessions::get(&conn, "s-13").unwrap().unwrap().state, PaneState::Dead);
}

/// No body outlives the session. Death fails every open command; a
/// re-mint fails what the last pane was sent and never acked; the sweep
/// clears any open body older than a day.
#[test]
fn death_and_re_mint_fail_open_commands_and_clear_their_bodies() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-14", NOW).unwrap();
    for id in ["m_acked", "m_waiting", "m_sent", "m_sent2"] {
        commands::enqueue_in(&conn, "s-14", &deliver(id, "secret text"), NOW).unwrap();
    }
    commands::take_unsent(&conn, "s-14", 1, "r1", NOW).unwrap();
    commands::enqueue_in(&conn, "s-14", &deliver("m_later", "secret text"), NOW).unwrap();
    commands::record_ack(&conn, "s-14", 1, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    commands::record_ack(&conn, "s-14", 2, &AckResult::WaitingInTurn, NOW).unwrap();
    // seq 3 sent, unacked; seq 4 sent, unacked; seq 5 queued.
    // A re-mint: sent-unacked rows fail; the waiting and queued ones stay.
    sessions::mint_claim_in(&conn, "s-14", NOW + 1).unwrap();
    for id in ["m_sent", "m_sent2"] {
        let st = commands::state_in(&conn, id).unwrap().unwrap();
        assert_eq!((st.state, st.state_reason.as_deref(), st.has_body), (DeliveryState::Failed, Some("process_exited"), false), "{id}");
    }
    assert_eq!(commands::state_in(&conn, "m_waiting").unwrap().unwrap().state, DeliveryState::WaitingInTurn);
    assert!(commands::state_in(&conn, "m_later").unwrap().unwrap().has_body);
    // Death: every open row fails; the terminal one keeps its own state.
    assert!(sessions::mark_dead(&conn, "s-14", sessions::reason::NO_POLL, NOW + 2).unwrap());
    for id in ["m_waiting", "m_later"] {
        let st = commands::state_in(&conn, id).unwrap().unwrap();
        assert_eq!((st.state, st.error_kind.as_deref(), st.has_body), (DeliveryState::Failed, Some("process_exited"), false), "{id}");
    }
    assert_eq!(commands::state_in(&conn, "m_acked").unwrap().unwrap().state, DeliveryState::Accepted);
    assert!(!all_text(&conn).contains("secret text"), "no body outlives the session");

    // The sweep's backstop: an open body a day old is cleared.
    sessions::mint_claim_in(&conn, "s-15", NOW).unwrap();
    commands::enqueue_in(&conn, "s-15", &deliver("m_old_open", "old text"), NOW - 2 * commands::OPEN_BODY_MAX_AGE_MS).unwrap();
    commands::enqueue_in(&conn, "s-15", &deliver("m_new_open", "new text"), NOW).unwrap();
    commands::sweep(&conn, NOW).unwrap();
    assert!(!commands::state_in(&conn, "m_old_open").unwrap().unwrap().has_body);
    assert!(commands::state_in(&conn, "m_new_open").unwrap().unwrap().has_body);
}

/// A spawn that never recorded its PTY child is found and ended once.
#[test]
fn an_unspawned_session_is_found_once_and_ended() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-16", NOW).unwrap();
    sessions::mint_claim_in(&conn, "s-17", NOW).unwrap();
    sessions::record_pty_in(&conn, "s-17", ProcKey { pid: 9, start_time: 9 }, NOW).unwrap();
    let five_min = 5 * 60 * 1000;
    assert!(sessions::unspawned_before(&conn, NOW).unwrap().is_empty(), "not older than the grace yet");
    assert_eq!(sessions::unspawned_before(&conn, NOW + five_min).unwrap(), ["s-16"]);
    assert!(sessions::mark_dead_if_child(&conn, "s-16", None, sessions::reason::SPAWN_FAILED, NOW + five_min).unwrap());
    assert!(sessions::unspawned_before(&conn, NOW + 2 * five_min).unwrap().is_empty(), "never read again");
    assert!(!sessions::not_dead(&conn).unwrap().iter().any(|r| r.session_id == "s-16"));
    assert_eq!(sessions::get(&conn, "s-16").unwrap().unwrap().state_reason.as_deref(), Some("spawn_failed"));
}

/// Hello's reply facts come from the redemption's own transaction.
#[test]
fn redeem_hello_reads_its_reply_in_the_same_transaction() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let claim = sessions::mint_claim_in(&conn, "s-18", NOW).unwrap();
    sessions::note_events(&conn, "s-18", 4, None, &TurnChange::Keep, NOW).unwrap();
    commands::enqueue_in(&conn, "s-18", &Command::Stop, NOW).unwrap();
    commands::take_unsent(&conn, "s-18", 1, "r0", NOW).unwrap();
    let h = sessions::redeem_hello(&conn, "s-18", Role::Current, Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW).unwrap();
    assert_eq!(h, sessions::HelloRedeemed { redeemed: Redeemed::Bound { first: true }, last_stored_seq: 4, next_command_seq: 2 });
    let h = sessions::redeem_hello(&conn, "s-18", Role::Current, None, SECRET_B, &run("r1"), 1, NOW).unwrap();
    assert_eq!(h.redeemed, Redeemed::Refused(RedeemRefusal::SecretMismatch));
}

/// The in-memory cache follows the store: filled when the child is
/// recorded, kept when the session dies (its pane is told it ended),
/// forgotten when the child is gone or the claim is re-minted, and loaded
/// at daemon start with dead sessions included.
#[test]
fn the_pty_cache_follows_record_death_child_exit_and_re_mint() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let key = ProcKey { pid: 31337, start_time: 5 };
    sessions::mint_claim_in(&conn, "s-19", NOW).unwrap();
    assert_eq!(sessions::pty_cache::get("s-19"), None);
    sessions::record_pty_in(&conn, "s-19", key, NOW).unwrap();
    assert_eq!(sessions::pty_cache::get("s-19"), Some(key));
    sessions::mint_claim_in(&conn, "s-19", NOW + 1).unwrap();
    assert_eq!(sessions::pty_cache::get("s-19"), None, "a re-mint clears it");
    sessions::record_pty_in(&conn, "s-19", key, NOW + 2).unwrap();
    assert!(sessions::mark_dead(&conn, "s-19", sessions::reason::NO_POLL, NOW + 3).unwrap());
    let e = sessions::pty_cache::entry("s-19").expect("kept");
    assert_eq!((e.current, e.state), (Some(key), Some(PaneState::Dead)), "death keeps the child: its pane is told it ended");
    sessions::pty_cache::forget_child("s-19", key);
    assert_eq!(sessions::pty_cache::get("s-19"), None, "the child gone, it is forgotten");

    // Daemon start: every session with a child, dead ones included.
    sessions::mint_claim_in(&conn, "s-20", NOW).unwrap();
    sessions::record_pty_in(&conn, "s-20", key, NOW).unwrap();
    sessions::pty_cache::reset("s-20");
    assert!(sessions::load_pty_cache(&conn).unwrap() >= 2);
    assert_eq!(sessions::pty_cache::get("s-20"), Some(key));
    assert_eq!(sessions::pty_cache::entry("s-19").and_then(|e| e.state), Some(PaneState::Dead));
    // A process table with nothing alive forgets them all.
    struct Nothing;
    impl ProcessTable for Nothing {
        fn info(&self, _pid: i32) -> Option<ProcInfo> {
            None
        }
    }
    assert!(sessions::pty_cache::forget_gone(&Nothing) >= 2);
    assert_eq!(sessions::pty_cache::get("s-20"), None);
}

fn live_session(conn: &rusqlite::Connection, sid: &str, child: ProcKey) {
    let claim = sessions::mint_claim_in(conn, sid, NOW).unwrap();
    sessions::record_pty_in(conn, sid, child, NOW).unwrap();
    let r = sessions::redeem(conn, sid, Some(claim.as_str()), SECRET_A, &run("r-old"), 1, NOW).unwrap();
    assert_eq!(r, Redeemed::Bound { first: true });
}

/// A new spawn while the current run is live is a takeover: the current
/// run stays current until the new run's agent is ready, then hands over.
#[test]
fn a_takeover_keeps_the_current_run_until_the_new_one_is_ready() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 700, start_time: 1 }, ProcKey { pid: 701, start_time: 2 });
    live_session(&conn, "s-21", old);
    sessions::note_events(&conn, "s-21", 9, None, &TurnChange::Keep, NOW).unwrap();
    commands::enqueue_in(&conn, "s-21", &Command::Stop, NOW).unwrap();

    let claim = sessions::mint_claim_in(&conn, "s-21", NOW + 1).unwrap();
    let row = sessions::get(&conn, "s-21").unwrap().unwrap();
    assert!(row.takeover_pending());
    assert_eq!((row.state, row.pty), (PaneState::Live, Some(old)), "the current run is untouched");
    assert!(row.secret_matches(SECRET_A));
    assert!(commands::get(&conn, "s-21", 1).unwrap().unwrap().has_body, "its queue is untouched");
    sessions::record_pty_in(&conn, "s-21", new, NOW + 2).unwrap();
    let row = sessions::get(&conn, "s-21").unwrap().unwrap();
    assert_eq!((row.pty, row.next_pty), (Some(old), Some(new)));
    assert_eq!((row.role_of(old), row.role_of(new)), (Some(Role::Current), Some(Role::Next)));
    assert_eq!(sessions::pty_cache::children("s-21"), [old, new]);

    let h = sessions::redeem_hello(&conn, "s-21", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-new"), 1, NOW + 3).unwrap();
    assert_eq!(h.redeemed, Redeemed::Bound { first: true });
    assert_eq!(h.last_stored_seq, 9 + sessions::TAKEOVER_SEQ_GAP, "the new run numbers far past the old");
    let row = sessions::get(&conn, "s-21").unwrap().unwrap();
    assert!(row.is_current_run(&run("r-old")), "still the old run's until the new agent is ready");
    assert!(row.secret_matches_for(Role::Next, SECRET_B));

    sessions::note_next_events(&conn, "s-21", 9 + sessions::TAKEOVER_SEQ_GAP + 1, NOW + 4).unwrap();
    let hand = sessions::promote_next(&conn, "s-21", NOW + 5).unwrap().expect("a hand-over");
    assert_eq!((hand.old_pty, hand.new_pty), (Some(old), Some(new)));
    assert_eq!((hand.old_run_id.as_deref(), hand.new_run_id.as_deref()), (Some("r-old"), Some("r-new")));
    let row = sessions::get(&conn, "s-21").unwrap().unwrap();
    assert!(!row.takeover_pending());
    assert!(row.is_current_run(&run("r-new")));
    assert_eq!((row.role_of(new), row.role_of(old)), (Some(Role::Current), Some(Role::Previous)));
    assert!(row.secret_matches(SECRET_B) && row.secret_matches_for(Role::Previous, SECRET_A));
    assert_eq!(row.last_event_seq, 9 + sessions::TAKEOVER_SEQ_GAP + 1);
    assert!(row.agent_ready_at.is_some());
    assert!(sessions::promote_next(&conn, "s-21", NOW + 6).unwrap().is_none(), "once");
}

/// A takeover's batch promotes only the run it was read for. A takeover
/// replaced since (another run is taking over now) promotes nothing, and
/// the session stays as it was.
#[test]
fn a_takeovers_hand_over_promotes_only_the_run_it_was_read_for() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 710, start_time: 1 }, ProcKey { pid: 711, start_time: 2 });
    live_session(&conn, "s-r3p2", old);
    let claim = sessions::mint_claim_in(&conn, "s-r3p2", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-r3p2", new, NOW + 2).unwrap();
    sessions::redeem_hello(&conn, "s-r3p2", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-new"), 1, NOW + 3).unwrap();
    assert!(sessions::promote_next_of(&conn, "s-r3p2", Some("r-other"), NOW + 4).unwrap().is_none(), "another run's batch promotes nothing");
    let row = sessions::get(&conn, "s-r3p2").unwrap().unwrap();
    assert!(row.takeover_pending(), "the takeover still pending");
    assert!(row.is_current_run(&run("r-old")), "the current run unchanged");
    let hand = sessions::promote_next_of(&conn, "s-r3p2", Some("r-new"), NOW + 5).unwrap().expect("its own run's batch hands over");
    assert_eq!(hand.new_run_id.as_deref(), Some("r-new"));
}

/// The new run dies before it is ready: the takeover is cancelled and the
/// old run keeps going; if the old run's child had gone too, the session
/// is dead.
#[test]
fn a_cancelled_takeover_leaves_the_current_run() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 710, start_time: 1 }, ProcKey { pid: 711, start_time: 2 });
    live_session(&conn, "s-22", old);
    sessions::mint_claim_in(&conn, "s-22", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-22", new, NOW + 1).unwrap();
    let c = sessions::cancel_next(&conn, "s-22", NOW + 2).unwrap();
    assert_eq!(c, sessions::Cancelled { cancelled: true, dead: false });
    let row = sessions::get(&conn, "s-22").unwrap().unwrap();
    assert!(!row.takeover_pending());
    assert_eq!((row.state, row.pty), (PaneState::Live, Some(old)));
    assert!(row.secret_matches(SECRET_A) && row.is_current_run(&run("r-old")));
    assert_eq!(sessions::pty_cache::children("s-22"), [old]);
    assert_eq!(sessions::cancel_next(&conn, "s-22", NOW + 3).unwrap().cancelled, false);

    // The old child exits while a takeover is pending: not dead (the new
    // run is starting) until the takeover fails too.
    sessions::mint_claim_in(&conn, "s-22", NOW + 4).unwrap();
    sessions::record_pty_in(&conn, "s-22", new, NOW + 4).unwrap();
    assert!(sessions::note_current_exited(&conn, "s-22", old, NOW + 5).unwrap());
    assert_ne!(sessions::get(&conn, "s-22").unwrap().unwrap().state, PaneState::Dead);
    let c = sessions::cancel_next(&conn, "s-22", NOW + 6).unwrap();
    assert_eq!(c, sessions::Cancelled { cancelled: true, dead: true });
    assert_eq!(sessions::get(&conn, "s-22").unwrap().unwrap().state, PaneState::Dead);
}

/// A cancelled takeover's event numbers are never given again. The
/// next takeover numbers past every number an earlier one was given, after
/// a cancel and after a pending one is replaced by a new mint.
#[test]
fn a_cancelled_takeovers_numbers_are_never_reused() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 730, start_time: 1 }, ProcKey { pid: 731, start_time: 2 });
    live_session(&conn, "s-hw", old);
    sessions::note_events(&conn, "s-hw", 9, None, &TurnChange::Keep, NOW).unwrap();
    let bind = |at: i64, secret: &str, id: &str| {
        let claim = sessions::mint_claim_in(&conn, "s-hw", at).unwrap();
        sessions::record_pty_in(&conn, "s-hw", new, at).unwrap();
        let h = sessions::redeem_hello(&conn, "s-hw", Role::Next, Some(claim.as_str()), secret, &run(id), 1, at).unwrap();
        assert_eq!(h.redeemed, Redeemed::Bound { first: true }, "{id}");
        h.last_stored_seq
    };
    let first = bind(NOW + 1, SECRET_B, "r-t1");
    assert_eq!(first, 9 + sessions::TAKEOVER_SEQ_GAP);
    // The first takeover's run sends five events (they reach the sinks),
    // then dies before its agent is ready.
    sessions::note_next_events(&conn, "s-hw", first + 5, NOW + 2).unwrap();
    assert!(sessions::cancel_next(&conn, "s-hw", NOW + 3).unwrap().cancelled);
    let row = sessions::get(&conn, "s-hw").unwrap().unwrap();
    assert_eq!(row.takeover_seq_high, first + 5, "the cancel keeps the high-water mark");
    // The current run sent little meanwhile: the next takeover still
    // numbers past the first one's last number.
    sessions::note_events(&conn, "s-hw", 10, None, &TurnChange::Keep, NOW + 4).unwrap();
    let second = bind(NOW + 5, SECRET_A, "r-t2");
    assert_eq!(second, first + 5, "numbered from the first takeover's last number, never below it");
    // Replacing a pending takeover with a new mint keeps its numbers too.
    sessions::note_next_events(&conn, "s-hw", second + 3, NOW + 6).unwrap();
    let third = bind(NOW + 7, SECRET_B, "r-t3");
    assert_eq!(third, second + 3);
    // A death keeps the mark as well.
    sessions::note_next_events(&conn, "s-hw", third + 2, NOW + 8).unwrap();
    assert!(sessions::mark_dead(&conn, "s-hw", sessions::reason::STOPPED, NOW + 9).unwrap());
    assert_eq!(sessions::get(&conn, "s-hw").unwrap().unwrap().takeover_seq_high, third + 2);
}

/// Ending a session with a takeover pending keeps the incoming
/// run's child known (in the row and in the cache), so its pane is told
/// the session ended too.
#[test]
fn ending_a_session_keeps_a_pending_takeovers_child_known() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 740, start_time: 1 }, ProcKey { pid: 741, start_time: 2 });
    live_session(&conn, "s-endtk", old);
    let claim = sessions::mint_claim_in(&conn, "s-endtk", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-endtk", new, NOW + 1).unwrap();
    sessions::redeem_hello(&conn, "s-endtk", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-new"), 1, NOW + 2).unwrap();
    assert!(sessions::mark_dead(&conn, "s-endtk", sessions::reason::STOPPED, NOW + 3).unwrap());
    let row = sessions::get(&conn, "s-endtk").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Dead);
    assert!(!row.takeover_pending(), "the takeover is over");
    assert!(!row.secret_matches_for(Role::Next, SECRET_B), "its secret is gone");
    assert_eq!(row.role_of(new), Some(Role::Next), "its child is still known: it is told the session ended");
    assert_eq!(sessions::pty_cache::children("s-endtk"), [old, new]);
    // A daemon start loads it the same way, into an empty cache.
    sessions::pty_cache::reset("s-endtk");
    assert_eq!(sessions::pty_cache::children("s-endtk"), []);
    sessions::load_pty_cache(&conn).unwrap();
    assert_eq!(sessions::pty_cache::children("s-endtk"), [old, new]);
    // A re-mint forgets it.
    sessions::mint_claim_in(&conn, "s-endtk", NOW + 4).unwrap();
    let row = sessions::get(&conn, "s-endtk").unwrap().unwrap();
    assert_eq!((row.next_pty, row.role_of(new)), (None, None));
}

/// PRD §6.3a, from memory: working is live or stalled, a turn in flight,
/// and the newest event within the silence window. The values follow the
/// events batch with no store read. The silence runs on the monotonic
/// clock from this daemon's receipt of the last batch (a sleep is never an
/// agent's silence); after a daemon start, until the first batch, the
/// stored wall-clock time stands in.
#[test]
fn the_cache_knows_a_working_session_from_memory() {
    use std::time::{Duration, Instant};
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 750, start_time: 1 };
    live_session(&conn, "s-work", child);
    let now = NOW + 10_000;
    let e = || sessions::pty_cache::entry("s-work").expect("cached");
    assert!(!e().working_at(now, Instant::now(), WINDOW), "idle: no turn");
    sessions::note_events(&conn, "s-work", 1, Some(now - 1000), &TurnChange::Started("t-1".into()), now).unwrap();
    let received = e().last_event_received.expect("the batch's receipt, on the monotonic clock");
    assert!(e().turn_in_flight && e().working_at(now, Instant::now(), WINDOW), "a turn in flight, an event just received");
    assert!(e().working_at(now, received + WINDOW, WINDOW), "at the window's edge");
    assert!(!e().working_at(now, received + WINDOW + Duration::from_secs(1), WINDOW), "silent past the window: possibly stuck");
    assert!(e().working_at(now + 3 * WINDOW_MS, received, WINDOW), "the wall clock jumped (a sleep): the receipt rules");
    assert!(sessions::mark_stalled(&conn, "s-work", child, now).unwrap());
    assert!(e().working_at(now, Instant::now(), WINDOW), "a stalled link changes nothing by itself");
    sessions::note_events(&conn, "s-work", 2, Some(now), &TurnChange::Ended, now).unwrap();
    assert!(!e().turn_in_flight && !e().working_at(now, Instant::now(), WINDOW), "the turn ended: idle");

    // A daemon start: an empty cache, loaded from the row. No batch yet, so
    // the stored wall-clock time of the last event stands in.
    sessions::note_events(&conn, "s-work", 3, Some(now), &TurnChange::Started("t-2".into()), now).unwrap();
    sessions::pty_cache::reset("s-work");
    sessions::load_pty_cache(&conn).unwrap();
    assert_eq!(e().last_event_received, None, "nothing received since the start");
    assert!(e().turn_in_flight, "the loaded turn");
    assert!(e().working_at(now + 60_000, Instant::now(), WINDOW), "the loaded last event a minute old: working");
    assert!(!e().working_at(now + WINDOW_MS + 1, Instant::now(), WINDOW), "the loaded last event past the window: not working");
    // The first batch after the start: its receipt rules from then on.
    sessions::note_events(&conn, "s-work", 4, Some(now), &TurnChange::Keep, now).unwrap();
    assert!(e().last_event_received.is_some());
    assert!(sessions::mark_dead(&conn, "s-work", sessions::reason::STOPPED, now).unwrap());
    assert!(!e().working_at(now, Instant::now(), WINDOW), "dead");
}

/// Sleep: a receipt one minute ago with a wall-clock event
/// three hours old is working: the machine slept, the agent did not fall
/// silent.
#[test]
fn a_receipt_a_minute_ago_is_working_whatever_the_wall_clock_says() {
    use std::time::{Duration, Instant};
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 751, start_time: 1 };
    live_session(&conn, "s-sleep", child);
    let now = NOW + 10_000;
    let three_hours = 3 * 60 * 60 * 1000;
    sessions::note_events(&conn, "s-sleep", 1, Some(now - three_hours), &TurnChange::Started("t-1".into()), now).unwrap();
    // The receipt is this instant; the monotonic clock is read a minute on,
    // never a minute back, so the test needs no uptime.
    let received = Instant::now();
    sessions::pty_cache::set_last_event_received_for_tests("s-sleep", received);
    let e = sessions::pty_cache::entry("s-sleep").expect("cached");
    assert_eq!(e.last_event_at_ms, Some(now - three_hours));
    assert!(e.working_at(now, received + Duration::from_secs(60), WINDOW), "received a minute ago: working");
    assert!(!e.working_at(now, received + WINDOW + Duration::from_secs(1), WINDOW), "silent past the window since the receipt: not working");
}

/// PRD §6.3a's events outside a turn (S5b): with no turn in flight, an
/// event that arrives outside a turn keeps the session working while it
/// is within the window, measured from the newest one; past the window it
/// is idle. An event before the batch's `turn_ended` never counts, and a
/// turn that starts clears what came before it.
#[test]
fn events_outside_a_turn_keep_a_session_working_within_the_window() {
    use std::time::{Duration, Instant};
    use sessions::OutOfTurn;
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 752, start_time: 1 };
    live_session(&conn, "s-oot", child);
    let now = NOW + 10_000;
    let e = || sessions::pty_cache::entry("s-oot").expect("cached");
    let out = |at: i64| {
        let mut o = OutOfTurn::default();
        o.event(at);
        o
    };
    assert!(!e().working_at(now, Instant::now(), WINDOW), "nothing yet: idle");

    // A `session_item` with no turn: working, from its receipt.
    sessions::note_events_with(&conn, "s-oot", 1, Some(now), &TurnChange::Keep, &out(now), now).unwrap();
    let received = e().last_out_of_turn_received.expect("its receipt, on the monotonic clock");
    assert_eq!(e().last_out_of_turn_at_ms, Some(now));
    assert!(!e().turn_in_flight && e().working_at(now, received + Duration::from_secs(60), WINDOW), "out of turn a minute ago: working");
    assert!(e().working_at(now, received + WINDOW, WINDOW), "at the window's edge");
    assert!(!e().working_at(now, received + WINDOW + Duration::from_secs(1), WINDOW), "silent past the window: idle");
    let row = sessions::get(&conn, "s-oot").unwrap().unwrap();
    assert_eq!(row.last_out_of_turn_at_ms, Some(now), "stored, for a restart");

    // A restart: the stored wall-clock time stands in until a receipt.
    sessions::pty_cache::reset("s-oot");
    sessions::load_pty_cache(&conn).unwrap();
    assert_eq!(e().last_out_of_turn_received, None);
    assert!(e().working_at(now + 60_000, Instant::now(), WINDOW), "the loaded time a minute old: working");
    assert!(!e().working_at(now + WINDOW_MS + 1, Instant::now(), WINDOW), "the loaded time past the window: idle");

    // A turn starts: what came before it doesn't count; when it ends with
    // nothing after, the session is idle at once.
    let mut started = OutOfTurn::default();
    started.turn_started();
    sessions::note_events_with(&conn, "s-oot", 2, Some(now + 1), &TurnChange::Started("t-1".into()), &started, now + 1).unwrap();
    assert_eq!((e().last_out_of_turn_at_ms, e().last_out_of_turn_received), (None, None), "a start clears it");
    sessions::note_events_with(&conn, "s-oot", 3, Some(now + 2), &TurnChange::Ended, &OutOfTurn::default(), now + 2).unwrap();
    assert!(!e().working_at(now + 2, Instant::now(), WINDOW), "the turn ended, nothing after it: idle");

    // A start, an end and an event after it in one batch: only that event.
    let mut walk = OutOfTurn::default();
    walk.turn_started();
    walk.event(now + 5);
    sessions::note_events_with(&conn, "s-oot", 6, Some(now + 5), &TurnChange::Ended, &walk, now + 5).unwrap();
    assert_eq!(e().last_out_of_turn_at_ms, Some(now + 5));
    assert!(e().working_at(now + 5, Instant::now(), WINDOW), "an event after the turn ended counts");

    // The time is never later than now (a pane clock that runs ahead).
    sessions::note_events_with(&conn, "s-oot", 7, Some(now + 6), &TurnChange::Keep, &out(now + 99_999_999), now + 6).unwrap();
    assert_eq!(e().last_out_of_turn_at_ms, Some(now + 6));

    // Dead: never working, and the mark is gone.
    assert!(sessions::mark_dead(&conn, "s-oot", sessions::reason::STOPPED, now + 7).unwrap());
    assert!(!e().working_at(now + 7, Instant::now(), WINDOW), "dead");
    assert_eq!(sessions::get(&conn, "s-oot").unwrap().unwrap().last_out_of_turn_at_ms, None);
}

/// §6.3a: possibly stuck is the twin of working on the same
/// clocks (a turn in flight, silent past the window), and the stored mark
/// notes each silent spell once: the same spell never twice (a restart
/// included), a new event starts a new spell with its own note.
#[test]
fn possibly_stuck_is_noted_once_per_silent_spell() {
    use std::time::{Duration, Instant};
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 753, start_time: 1 };
    live_session(&conn, "s-stuck", child);
    let now = NOW + 10_000;
    let e = || sessions::pty_cache::entry("s-stuck").expect("cached");
    sessions::note_events(&conn, "s-stuck", 1, Some(now), &TurnChange::Started("t-1".into()), now).unwrap();
    let received = e().last_event_received.unwrap();
    let late = received + WINDOW + Duration::from_secs(1);
    assert!(!e().possibly_stuck_at(now, received + WINDOW, WINDOW), "at the window's edge: working");
    assert!(e().possibly_stuck_at(now, late, WINDOW) && !e().working_at(now, late, WINDOW), "past it: possibly stuck, not working");

    assert!(sessions::mark_stuck_noted(&conn, "s-stuck", now, now + 1).unwrap(), "the spell's one note");
    assert!(!sessions::mark_stuck_noted(&conn, "s-stuck", now, now + 2).unwrap(), "never twice for one spell");
    sessions::pty_cache::reset("s-stuck");
    sessions::load_pty_cache(&conn).unwrap();
    assert!(!sessions::mark_stuck_noted(&conn, "s-stuck", now, now + 3).unwrap(), "nor after a restart");
    assert_eq!(sessions::get(&conn, "s-stuck").unwrap().unwrap().stuck_noted_since, Some(now));

    // An event ends the spell; the next silence is a new spell.
    sessions::note_events(&conn, "s-stuck", 2, Some(now + 50), &TurnChange::Keep, now + 50).unwrap();
    assert!(!e().possibly_stuck_at(now + 50, Instant::now(), WINDOW), "an event: working again");
    assert!(!sessions::mark_stuck_noted(&conn, "s-stuck", now, now + 51).unwrap(), "the old spell is over");
    assert!(sessions::mark_stuck_noted(&conn, "s-stuck", now + 50, now + 52).unwrap(), "a second spell, its own note");

    // A later turn's silence is another spell.
    sessions::note_events(&conn, "s-stuck", 3, Some(now + 60), &TurnChange::Ended, now + 60).unwrap();
    assert!(!e().possibly_stuck_at(now + 60 + WINDOW_MS * 2, Instant::now() + WINDOW * 2, WINDOW), "idle is never stuck");
    assert!(!sessions::mark_stuck_noted(&conn, "s-stuck", now + 60, now + 61).unwrap(), "no turn: no note");
    sessions::note_events(&conn, "s-stuck", 4, Some(now + 70), &TurnChange::Started("t-2".into()), now + 70).unwrap();
    assert!(sessions::mark_stuck_noted(&conn, "s-stuck", now + 70, now + 71).unwrap(), "the later turn's spell");
    assert!(sessions::mark_dead(&conn, "s-stuck", sessions::reason::STOPPED, now + 72).unwrap());
    assert!(!e().possibly_stuck_at(now, late, WINDOW), "dead is never stuck");
}

/// The claim-blind record exists only in test builds, so no real spawn can
/// overwrite a newer run's child through it.
#[test]
fn the_claim_blind_record_is_for_tests_only() {
    let src = include_str!("sessions.rs");
    let at = src.find("pub fn record_pty_in(").expect("the claim-blind record");
    let before: Vec<&str> = src[..at].lines().rev().take(1).collect();
    assert_eq!(before, [r#"#[cfg(any(test, feature = "test-util"))]"#], "record_pty_in is gated to test builds");
    let callers = include_str!("../terminal/daemon_pty.rs");
    assert!(!callers.contains("record_pty_in("), "the choke point never calls it");
}

/// A cancel and the death it makes are one transaction. When the
/// death's write fails, the cancel is rolled back with it: the takeover is
/// still pending, child and all, and the session is not dead; a cancel
/// that can write both does both.
#[test]
fn a_cancel_whose_death_fails_cancels_nothing() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 790, start_time: 1 }, ProcKey { pid: 791, start_time: 2 });
    live_session(&conn, "s-l4", old);
    sessions::mint_claim_in(&conn, "s-l4", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-l4", new, NOW + 1).unwrap();
    assert!(sessions::note_current_exited(&conn, "s-l4", old, NOW + 2).unwrap(), "the current run exited while the takeover waits");
    conn.execute_batch(
        "CREATE TEMP TRIGGER k5_test_refuse_death BEFORE UPDATE OF state ON pane_sessions \
         WHEN NEW.session_id = 's-l4' AND NEW.state = 'dead' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
    )
    .unwrap();
    assert!(sessions::cancel_next(&conn, "s-l4", NOW + 3).is_err(), "the death's write fails");
    let row = sessions::get(&conn, "s-l4").unwrap().unwrap();
    assert!(row.takeover_pending() && row.next_pty == Some(new), "the cancel was rolled back with it");
    assert_ne!(row.state, PaneState::Dead);
    conn.execute_batch("DROP TRIGGER k5_test_refuse_death;").unwrap();
    assert_eq!(sessions::cancel_next(&conn, "s-l4", NOW + 4).unwrap(), sessions::Cancelled { cancelled: true, dead: true });
}

/// A read that fails keeps the cache entry as it was (a live
/// pane keeps its peer check through a busy store); only a missing row
/// removes it.
#[test]
fn a_cache_sync_whose_read_fails_keeps_the_entry() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 795, start_time: 1 };
    live_session(&conn, "s-l6", child);
    assert_eq!(sessions::pty_cache::get("s-l6"), Some(child));
    conn.execute_batch("ALTER TABLE pane_sessions RENAME TO k5_test_pane_sessions_away;").unwrap();
    sessions::pty_cache::sync(&conn, "s-l6");
    assert_eq!(sessions::pty_cache::get("s-l6"), Some(child), "the read failed: kept as it was");
    conn.execute_batch("ALTER TABLE k5_test_pane_sessions_away RENAME TO pane_sessions;").unwrap();
    conn.execute("DELETE FROM pane_sessions WHERE session_id = 's-l6'", []).unwrap();
    sessions::pty_cache::sync(&conn, "s-l6");
    assert_eq!(sessions::pty_cache::entry("s-l6"), None, "no row: removed");
}

/// A record names the claim it is for. A late record for a
/// takeover that was cancelled is refused (`Superseded`), and the current
/// run's child, start time and secret are unchanged; a record for the
/// current claim fills an empty slot only, and repeats are harmless.
#[test]
fn a_record_for_a_superseded_claim_changes_nothing() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, late) = (ProcKey { pid: 760, start_time: 1 }, ProcKey { pid: 761, start_time: 2 });
    live_session(&conn, "s-h1", old);
    let claim = sessions::mint_claim_in(&conn, "s-h1", NOW + 1).unwrap();
    assert!(claim.takeover());
    assert!(sessions::cancel_next(&conn, "s-h1", NOW + 2).unwrap().cancelled);
    let late_record = sessions::record_pty_for_claim_in(&conn, "s-h1", claim.as_str(), late, NOW + 3);
    assert!(matches!(late_record, Err(RecordPtyError::Superseded)), "{late_record:?}");
    let row = sessions::get(&conn, "s-h1").unwrap().unwrap();
    assert_eq!((row.pty, row.next_pty, row.state), (Some(old), None, PaneState::Live), "the current run is untouched");
    assert!(row.secret_matches(SECRET_A));
    assert_eq!(sessions::pty_cache::children("s-h1"), [old]);
    // A replacement mint: the first claim's record is refused, the second's lands.
    let first = sessions::mint_claim_in(&conn, "s-h1", NOW + 4).unwrap();
    let second = sessions::mint_claim_in(&conn, "s-h1", NOW + 5).unwrap();
    assert!(matches!(sessions::record_pty_for_claim_in(&conn, "s-h1", first.as_str(), late, NOW + 6), Err(RecordPtyError::Superseded)));
    sessions::record_pty_for_claim_in(&conn, "s-h1", second.as_str(), late, NOW + 6).expect("the pending takeover's own record");
    sessions::record_pty_for_claim_in(&conn, "s-h1", second.as_str(), late, NOW + 7).expect("the same child again");
    let row = sessions::get(&conn, "s-h1").unwrap().unwrap();
    assert_eq!((row.pty, row.next_pty), (Some(old), Some(late)));
    // A fresh mint's claim fills the current slot once.
    let fresh = sessions::mint_claim_in(&conn, "s-h1b", NOW).unwrap();
    assert!(!fresh.takeover());
    sessions::record_pty_for_claim_in(&conn, "s-h1b", fresh.as_str(), old, NOW).expect("the fresh spawn's record");
    assert!(matches!(sessions::record_pty_for_claim_in(&conn, "s-h1b", fresh.as_str(), late, NOW), Err(RecordPtyError::Superseded)), "never over another child");
    assert!(matches!(sessions::record_pty_for_claim_in(&conn, "s-h1b", first.as_str(), late, NOW), Err(RecordPtyError::Superseded)), "never with another claim");
    assert_eq!(sessions::get(&conn, "s-h1b").unwrap().unwrap().pty, Some(old));
}

/// The boot-grace cancel is conditional in its own UPDATE. A
/// record that lands after the caller judged the takeover unspawned keeps
/// it, child and all.
#[test]
fn the_unspawned_cancel_never_cancels_a_takeover_that_just_recorded_its_child() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 770, start_time: 1 }, ProcKey { pid: 771, start_time: 2 });
    live_session(&conn, "s-l1", old);
    sessions::mint_claim_in(&conn, "s-l1", NOW + 1).unwrap();
    // The watchdog reads the row: pending, no child.
    let judged = sessions::get(&conn, "s-l1").unwrap().unwrap();
    assert!(judged.takeover_pending() && judged.next_pty.is_none());
    let minted_at = judged.next_minted_at.expect("minted");
    // The record lands before the cancel.
    sessions::record_pty_in(&conn, "s-l1", new, NOW + 2).unwrap();
    let c = sessions::cancel_next_if(&conn, "s-l1", sessions::CancelIf::Unspawned { minted_at }, NOW + 3).unwrap();
    assert_eq!(c, sessions::Cancelled { cancelled: false, dead: false });
    let row = sessions::get(&conn, "s-l1").unwrap().unwrap();
    assert!(row.takeover_pending() && row.next_pty == Some(new), "kept, with its child");
    assert_eq!(sessions::pty_cache::children("s-l1"), [old, new]);
    // A replacement mint since the judgement is not cancelled either.
    sessions::mint_claim_in(&conn, "s-l1", NOW + 4).unwrap();
    let c = sessions::cancel_next_if(&conn, "s-l1", sessions::CancelIf::Unspawned { minted_at }, NOW + 5).unwrap();
    assert!(!c.cancelled, "another takeover's mint time");
    // Still unspawned and the same mint: cancelled.
    let minted_at = sessions::get(&conn, "s-l1").unwrap().unwrap().next_minted_at.unwrap();
    let c = sessions::cancel_next_if(&conn, "s-l1", sessions::CancelIf::Unspawned { minted_at }, NOW + 6).unwrap();
    assert!(c.cancelled);
}

/// The batch's highest number reaches the high-water mark before
/// the sinks, whatever happens to the takeover after. Bound, `base+9`
/// handed on, then the session ends: after a re-mint and a second
/// takeover, the base is at least `base+9`.
#[test]
fn the_high_water_mark_takes_a_batch_before_the_takeover_ends() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 780, start_time: 1 }, ProcKey { pid: 781, start_time: 2 });
    live_session(&conn, "s-m2", old);
    let claim = sessions::mint_claim_in(&conn, "s-m2", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-m2", new, NOW + 1).unwrap();
    let base = sessions::redeem_hello(&conn, "s-m2", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-t1"), 1, NOW + 2)
        .unwrap()
        .last_stored_seq;
    // The route raises the mark, then hands the events on; then the
    // session ends before `note_next_events` writes them.
    sessions::raise_takeover_seq_high(&conn, "s-m2", base + 9).unwrap();
    assert!(sessions::mark_dead(&conn, "s-m2", sessions::reason::DISMISSED, NOW + 3).unwrap());
    // A fresh spawn, live again, and a second takeover.
    let fresh = sessions::mint_claim_in(&conn, "s-m2", NOW + 4).unwrap();
    sessions::record_pty_in(&conn, "s-m2", old, NOW + 4).unwrap();
    assert_eq!(
        sessions::redeem(&conn, "s-m2", Some(fresh.as_str()), SECRET_A, &run("r-2"), 1, NOW + 5).unwrap(),
        Redeemed::Bound { first: true }
    );
    let claim = sessions::mint_claim_in(&conn, "s-m2", NOW + 6).unwrap();
    assert!(claim.takeover());
    sessions::record_pty_in(&conn, "s-m2", new, NOW + 6).unwrap();
    let second = sessions::redeem_hello(&conn, "s-m2", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-t2"), 1, NOW + 7)
        .unwrap()
        .last_stored_seq;
    assert!(second >= base + 9, "the second takeover numbers past every number the sinks saw: {second} < {}", base + 9);
}

/// A batch from a run that is not the current one changes nothing,
/// in the store or in memory.
#[test]
fn a_late_batch_from_an_old_run_never_changes_the_new_runs_turn() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 790, start_time: 1 };
    live_session(&conn, "s-l2", child);
    assert!(sessions::note_events_for_run(&conn, "s-l2", "r-old", 1, Some(NOW), &TurnChange::Started("t-new".into()), &sessions::OutOfTurn::default(), NOW).unwrap());
    let applied = sessions::note_events_for_run(&conn, "s-l2", "r-gone", 2, Some(NOW), &TurnChange::Ended, &sessions::OutOfTurn::default(), NOW).unwrap();
    assert!(!applied, "another run's batch is refused");
    let row = sessions::get(&conn, "s-l2").unwrap().unwrap();
    assert_eq!((row.turn_in_flight.as_deref(), row.last_event_seq), (Some("t-new"), 1), "the store is unchanged");
    assert!(sessions::pty_cache::entry("s-l2").unwrap().turn_in_flight, "and so is memory");
}

/// A quiet link stalls the session; nothing is failed, voided or forgotten,
/// and the pane's next call revives it.
#[test]
fn a_stalled_session_keeps_everything_and_revives() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 720, start_time: 1 };
    live_session(&conn, "s-23", child);
    commands::enqueue_in(&conn, "s-23", &deliver("m_s23", "still here"), NOW).unwrap();
    assert!(!sessions::mark_stalled(&conn, "s-23", ProcKey { pid: 720, start_time: 9 }, NOW).unwrap(), "only for its own child");
    assert!(sessions::mark_stalled(&conn, "s-23", child, NOW).unwrap());
    let row = sessions::get(&conn, "s-23").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Stalled);
    assert!(row.secret_matches(SECRET_A), "the secret stays valid");
    let st = commands::state_in(&conn, "m_s23").unwrap().unwrap();
    // S4a: its agent was never ready, so the message waits as `starting`.
    assert_eq!((st.state, st.has_body), (DeliveryState::Starting, true), "nothing failed");
    assert_eq!(sessions::pty_cache::entry("s-23").unwrap().state, Some(PaneState::Stalled));
    assert!(sessions::revive(&conn, "s-23", NOW + 1).unwrap());
    assert_eq!(sessions::get(&conn, "s-23").unwrap().unwrap().state, PaneState::Live);
    assert!(!sessions::revive(&conn, "s-23", NOW + 2).unwrap(), "only from stalled");
}

/// S4a: at the promotion the old run's sent, never-acked commands and its
/// held messages fail (untold, for the sinks), what was never sent stays
/// for the new run, and the new run's contract version becomes the
/// session's. The two are told apart. A sent, never-acked one is
/// `handed_over` with its own words (it may have been acted on); a held one
/// is `pane_replaced` (never reached the agent). Both are failed, never
/// refused.
#[test]
fn a_takeover_fails_what_the_old_run_held_and_takes_the_new_runs_version() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let (old, new) = (ProcKey { pid: 710, start_time: 1 }, ProcKey { pid: 711, start_time: 2 });
    live_session(&conn, "s-tk", old);
    for id in ["m_tksent001", "m_tkwait001", "m_tklate001"] {
        commands::enqueue_in(&conn, "s-tk", &deliver(id, "x"), NOW).unwrap();
    }
    commands::take_unsent(&conn, "s-tk", 1, "r-old", NOW).unwrap();
    commands::record_ack(&conn, "s-tk", 2, &AckResult::WaitingInTurn, NOW).unwrap();
    commands::enqueue_in(&conn, "s-tk", &deliver("m_tknew0001", "x"), NOW).unwrap();
    let claim = sessions::mint_claim_in(&conn, "s-tk", NOW + 1).unwrap();
    sessions::record_pty_in(&conn, "s-tk", new, NOW + 2).unwrap();
    sessions::redeem_hello(&conn, "s-tk", Role::Next, Some(claim.as_str()), SECRET_B, &run("r-new"), 3, NOW + 3).unwrap();
    sessions::promote_next(&conn, "s-tk", NOW + 4).unwrap().expect("a hand-over");
    for (id, kind, reason) in [
        ("m_tksent001", commands::HANDED_OVER, commands::HANDED_OVER_REASON),
        ("m_tkwait001", commands::PANE_REPLACED, commands::PANE_REPLACED),
        ("m_tklate001", commands::HANDED_OVER, commands::HANDED_OVER_REASON),
    ] {
        let st = commands::state_in(&conn, id).unwrap().unwrap();
        assert_eq!(
            (st.state, st.error_kind.as_deref(), st.state_reason.as_deref(), st.sinks_told),
            (DeliveryState::Failed, Some(kind), Some(reason), false),
            "{id}"
        );
    }
    assert_eq!(
        commands::HANDED_OVER_REASON,
        "handed over to a new pane before the agent confirmed it; it may or may not have been acted on"
    );
    let fresh = commands::state_in(&conn, "m_tknew0001").unwrap().unwrap();
    assert!(matches!(fresh.state, DeliveryState::Queued | DeliveryState::Starting), "never sent: the new run takes it ({})", fresh.state);
    assert_eq!(commands::take_unsent(&conn, "s-tk", 1, "r-new", NOW + 5).unwrap().len(), 1, "served to the new run");
    assert_eq!(sessions::get(&conn, "s-tk").unwrap().unwrap().contract_version, Some(3), "the incoming run's version");
}

/// S4a: after a daemon restart a raw session reads as unknown (never typed
/// into) until its pane's next raw event.
#[test]
fn a_raw_sessions_purpose_is_unknown_after_a_restart_until_its_next_raw_event() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let child = ProcKey { pid: 712, start_time: 1 };
    live_session(&conn, "s-rb", child);
    sessions::set_raw(&conn, "s-rb", Some(sessions::RawFor::RawCli), NOW).unwrap();
    assert_eq!(sessions::pty_cache::entry("s-rb").unwrap().raw_for, Some(sessions::RawFor::RawCli));
    sessions::load_pty_cache(&conn).unwrap();
    assert_eq!(sessions::pty_cache::entry("s-rb").unwrap().raw_for, Some(sessions::RawFor::Unknown), "boot: unknown");
    sessions::set_raw(&conn, "s-rb", Some(sessions::RawFor::SignIn), NOW + 1).unwrap();
    assert_eq!(sessions::pty_cache::entry("s-rb").unwrap().raw_for, Some(sessions::RawFor::SignIn), "the pane's word again");
}

/// S4b: `raw_open`, for the raw CLI or for sign-in, clears
/// `agent_ready_at`, so a message queued while the vendor's own app has the
/// PTY (or during the reopen after it closes) is `starting`, not `queued`.
/// The next `session` event sets it again.
#[test]
fn raw_open_clears_agent_ready_at_and_the_next_session_event_sets_it() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    for (sid, purpose) in [("s-ready-raw", sessions::RawFor::RawCli), ("s-ready-sign", sessions::RawFor::SignIn)] {
        sessions::mint_claim_in(&conn, sid, NOW).unwrap();
        conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = ?1", [sid]).unwrap();
        sessions::note_session_event(&conn, sid, Some("vendor-1"), NOW + 1).unwrap();
        assert_eq!(sessions::get(&conn, sid).unwrap().unwrap().agent_ready_at, Some(NOW + 1), "{sid}: ready");
        let before = commands::queue_in(&conn, sid, &deliver(&format!("{sid}-d1"), "one"), NOW + 2).unwrap();
        assert_eq!(before.state, DeliveryState::Queued, "{sid}: ready, so queued");
        assert!(sessions::set_raw(&conn, sid, Some(purpose), NOW + 3).unwrap());
        assert_eq!(sessions::get(&conn, sid).unwrap().unwrap().agent_ready_at, None, "{sid}: cleared at raw_open");
        let during = commands::queue_in(&conn, sid, &deliver(&format!("{sid}-d2"), "two"), NOW + 4).unwrap();
        assert_eq!(during.state, DeliveryState::Starting, "{sid}: held while the agent is not open");
        assert!(sessions::set_raw(&conn, sid, None, NOW + 5).unwrap());
        assert_eq!(sessions::get(&conn, sid).unwrap().unwrap().agent_ready_at, None, "{sid}: still not ready while it reopens");
        let reopening = commands::queue_in(&conn, sid, &deliver(&format!("{sid}-d3"), "three"), NOW + 6).unwrap();
        assert_eq!(reopening.state, DeliveryState::Starting, "{sid}: starting during the reopen");
        sessions::note_session_event(&conn, sid, None, NOW + 7).unwrap();
        assert_eq!(sessions::get(&conn, sid).unwrap().unwrap().agent_ready_at, Some(NOW + 7), "{sid}: set again by the next session event");
    }
}

/// A store whose 0340 lacks columns is named at start, with the columns it
/// lacks. A current store lacks none.
#[test]
fn a_store_from_an_earlier_0340_is_named_by_its_missing_columns() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    assert!(sessions::missing_columns(&conn).is_empty(), "a new store is current");
    conn.execute_batch(
        "DROP TRIGGER workspace_sessions_pane_mark_follows_the_pin; ALTER TABLE pane_sessions DROP COLUMN last_out_of_turn_at_ms; \
         ALTER TABLE pane_sessions DROP COLUMN turn_ended_at_ms; ALTER TABLE workspace_sessions DROP COLUMN pane_session_id;",
    )
    .unwrap();
    assert_eq!(
        sessions::missing_columns(&conn),
        ["last_out_of_turn_at_ms", "turn_ended_at_ms", "workspace_sessions.pane_session_id", "trigger workspace_sessions_pane_mark_follows_the_pin"]
    );
}

/// A batch that only re-announces (a re-hello's snapshot: the turn already
/// in flight, stamped now) is no evidence of work: it moves neither the
/// newest event's time nor its receipt, so a noted silence stays noted (no
/// second note) and the silence goes on; a batch with real work starts a
/// new spell.
#[test]
fn a_re_announced_turn_moves_no_clock_and_keeps_the_noted_spell() {
    use sessions::OutOfTurn;
    use std::time::{Duration, Instant};
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live_session(&conn, "s-m1", ProcKey { pid: 754, start_time: 1 });
    let now = NOW + 10_000;
    sessions::note_events(&conn, "s-m1", 1, Some(now), &TurnChange::Started("t-1".into()), now).unwrap();
    assert!(sessions::mark_stuck_noted(&conn, "s-m1", now, now + 1).unwrap());
    let long_ago = Instant::now() - Duration::from_secs(1);
    sessions::pty_cache::set_last_event_received_for_tests("s-m1", long_ago);
    let snapshot = OutOfTurn { re_announced: true, ..OutOfTurn::default() };
    sessions::note_events_with(&conn, "s-m1", 2, Some(now + 500), &TurnChange::Started("t-1".into()), &snapshot, now + 500).unwrap();
    let row = sessions::get(&conn, "s-m1").unwrap().unwrap();
    assert_eq!((row.last_event_at_ms, row.stuck_noted_since), (Some(now), Some(now)), "neither the time nor the mark moved");
    assert_eq!(row.last_event_seq, 2, "the numbers still move");
    let e = sessions::pty_cache::entry("s-m1").unwrap();
    assert_eq!((e.last_event_at_ms, e.stuck_noted_since, e.last_event_received), (Some(now), Some(now), Some(long_ago)), "nor in memory: no receipt");
    assert!(!sessions::mark_stuck_noted(&conn, "s-m1", now, now + 501).unwrap(), "no second note for that silence");
    // Real work: a new spell.
    sessions::note_events(&conn, "s-m1", 3, Some(now + 900), &TurnChange::Keep, now + 900).unwrap();
    assert_eq!(sessions::get(&conn, "s-m1").unwrap().unwrap().last_event_at_ms, Some(now + 900));
    assert!(sessions::pty_cache::entry("s-m1").unwrap().last_event_received > Some(long_ago), "real work is received");
    assert!(sessions::mark_stuck_noted(&conn, "s-m1", now + 900, now + 901).unwrap(), "its own note");
}
