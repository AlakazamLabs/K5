//! The pane stores against a fresh, migrated database per test.

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState, PaneRunId};
use rusqlite::Connection;

use super::commands::{self, AckRecorded, EnqueueError};
use super::sessions::{self, PaneState, RecordPtyError, Redeemed, RedeemRefusal, TurnChange};
use crate::agent_hooks::owner::{ProcInfo, ProcKey, ProcessTable};

const NOW: i64 = 1_800_000_000_000;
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
    sessions::mint_claim_in(&conn, "s-4", NOW).unwrap();
    let table = Table(vec![ProcInfo { pid: 4242, ppid: 1, start_time: 777 }]);
    let key = sessions::record_pty_child_in(&conn, &table, "s-4", 4242, NOW).unwrap();
    assert_eq!(key, ProcKey { pid: 4242, start_time: 777 });
    assert_eq!(sessions::get(&conn, "s-4").unwrap().unwrap().pty, Some(key));
    assert!(matches!(sessions::record_pty_child_in(&conn, &table, "s-4", 99, NOW), Err(RecordPtyError::NotRunning(99))));
    assert!(matches!(sessions::record_pty_child_in(&conn, &table, "nope", 4242, NOW), Err(RecordPtyError::NoSession)));
}

#[test]
fn commands_are_numbered_served_once_and_never_again() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    assert!(matches!(commands::enqueue_in(&conn, "s-5", &Command::Stop, NOW), Err(EnqueueError::NoSession)));
    sessions::mint_claim_in(&conn, "s-5", NOW).unwrap();
    assert_eq!(commands::enqueue_in(&conn, "s-5", &deliver("m_1", "hello"), NOW).unwrap(), 1);
    assert_eq!(commands::enqueue_in(&conn, "s-5", &Command::Interrupt, NOW + 1).unwrap(), 2);
    assert_eq!(commands::poll_cursor(&conn, "s-5").unwrap(), 1);

    let served = commands::take_unsent(&conn, "s-5", 1, NOW + 10).unwrap();
    assert_eq!(served.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(served[0].at_ms, NOW as u64);
    assert_eq!(served[0].body, deliver("m_1", "hello"));
    assert_eq!(commands::poll_cursor(&conn, "s-5").unwrap(), 3);
    // Sent rows are never served again, whatever the cursor says.
    assert!(commands::take_unsent(&conn, "s-5", 0, NOW + 11).unwrap().is_empty());
    assert!(commands::take_unsent(&conn, "s-5", 1, NOW + 11).unwrap().is_empty());
    let unacked = commands::sent_unacked(&conn, "s-5").unwrap();
    assert_eq!(unacked.iter().map(|c| c.seq).collect::<Vec<_>>(), [1, 2]);

    // `from` narrows: a third command below the cursor is not served.
    assert_eq!(commands::enqueue_in(&conn, "s-5", &Command::Stop, NOW + 12).unwrap(), 3);
    assert!(commands::take_unsent(&conn, "s-5", 4, NOW + 13).unwrap().is_empty());
    assert_eq!(commands::take_unsent(&conn, "s-5", 3, NOW + 13).unwrap().len(), 1);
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
    commands::take_unsent(&conn, "s-6", 1, NOW + 1).unwrap();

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
    commands::take_unsent(&conn, "s-8", 1, old).unwrap();
    commands::record_ack(&conn, "s-8", 1, &AckResult::Accepted { turn_id: None }, old).unwrap();
    commands::record_ack(&conn, "s-8", 2, &AckResult::WaitingInTurn, old).unwrap();
    commands::record_ack(&conn, "s-8", 3, &AckResult::Accepted { turn_id: None }, NOW - 29 * day).unwrap();
    // A body left on a terminal row (an older build) is cleared too.
    conn.execute("UPDATE pane_commands SET body = 'left over' WHERE seq = 3", []).unwrap();

    let n = commands::sweep(&conn, NOW).unwrap();
    assert_eq!(n, 1, "only the old terminal row goes");
    assert!(commands::state_in(&conn, "m_old_acked").unwrap().is_none());
    assert!(commands::state_in(&conn, "m_old_waiting").unwrap().is_some(), "a live session's waiting row stays");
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
    sessions::note_events(&conn, "s-9", 5, Some(NOW + 5), &TurnChange::Started("t-1".into()), NOW).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.last_event_at_ms, row.turn_in_flight.as_deref()), (5, Some(NOW + 5), Some("t-1")));
    // A replayed, older batch moves nothing back.
    sessions::note_events(&conn, "s-9", 3, Some(NOW + 1), &TurnChange::Keep, NOW).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.last_event_at_ms, row.turn_in_flight.as_deref()), (5, Some(NOW + 5), Some("t-1")));
    sessions::note_events(&conn, "s-9", 9, None, &TurnChange::Ended, NOW).unwrap();
    let row = sessions::get(&conn, "s-9").unwrap().unwrap();
    assert_eq!((row.last_event_seq, row.turn_in_flight), (9, None));
    // raw and back; never out of dead.
    assert!(!sessions::set_raw(&conn, "s-9", true, NOW).unwrap(), "a starting session is not raw");
    conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = 's-9'", []).unwrap();
    assert!(sessions::set_raw(&conn, "s-9", true, NOW).unwrap());
    assert_eq!(sessions::get(&conn, "s-9").unwrap().unwrap().state, PaneState::Raw);
    sessions::mark_dead(&conn, "s-9", sessions::reason::PTY_EXITED, NOW).unwrap();
    assert!(!sessions::set_raw(&conn, "s-9", false, NOW).unwrap());
}
