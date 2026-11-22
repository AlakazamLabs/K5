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
    let answer = Command::Answer { request_id: "q".into(), option_id: None, text: Some("x".repeat(k5_agent_link::MAX_EVENT_BYTES)) };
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
    assert!(!sessions::set_raw(&conn, "s-9", true, NOW).unwrap(), "a starting session is not raw");
    conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = 's-9'", []).unwrap();
    assert!(sessions::set_raw(&conn, "s-9", true, NOW).unwrap());
    assert_eq!(sessions::get(&conn, "s-9").unwrap().unwrap().state, PaneState::Raw);
    sessions::mark_dead(&conn, "s-9", sessions::reason::PTY_EXITED, NOW).unwrap();
    assert!(!sessions::set_raw(&conn, "s-9", false, NOW).unwrap());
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
    sessions::note_session_event(&conn, "s-10", Some("vendor-1"), NOW + 1).unwrap();
    sessions::note_events(&conn, "s-10", 7, Some(NOW + 2), &TurnChange::Started("t-9".into()), NOW + 3).unwrap();
    conn.execute("UPDATE pane_sessions SET stuck_noted_turn = 't-9' WHERE session_id = 's-10'", []).unwrap();
    assert!(sessions::mark_dead(&conn, "s-10", sessions::reason::NO_POLL, NOW + 4).unwrap());
    let row = sessions::get(&conn, "s-10").unwrap().unwrap();
    assert_eq!((row.turn_in_flight, row.stuck_noted_turn), (None, None));

    // The next spawn's claim: the turn and the old launch are gone; the
    // numbering and the vendor session (for resume) stay.
    sessions::note_events(&conn, "s-10", 7, None, &TurnChange::Started("t-9".into()), NOW + 5).unwrap();
    sessions::mint_claim_in(&conn, "s-10", NOW + 6).unwrap();
    let row = sessions::get(&conn, "s-10").unwrap().unwrap();
    assert_eq!(row.state, PaneState::Starting);
    assert_eq!((row.turn_in_flight, row.launch_spec_json, row.agent_ready_at), (None, None, None));
    assert_eq!(row.last_event_seq, 7);
    assert_eq!(row.vendor_session_id.as_deref(), Some("vendor-1"));
}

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
    assert!(crate::redaction::install(Box::new(|s: &str| s.replace(KEY, "[k2v:TEST_KEY]"))));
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
    let h = sessions::redeem_hello(&conn, "s-18", Some(claim.as_str()), SECRET_A, &run("r1"), 1, NOW).unwrap();
    assert_eq!(h, sessions::HelloRedeemed { redeemed: Redeemed::Bound { first: true }, last_stored_seq: 4, next_command_seq: 2 });
    let h = sessions::redeem_hello(&conn, "s-18", None, SECRET_B, &run("r1"), 1, NOW).unwrap();
    assert_eq!(h.redeemed, Redeemed::Refused(RedeemRefusal::SecretMismatch));
}

/// The in-memory PTY cache follows the store: filled when the child is
/// recorded and at daemon start, cleared on death and on a re-mint.
#[test]
fn the_pty_cache_follows_record_death_and_re_mint() {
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
    assert_eq!(sessions::pty_cache::get("s-19"), None, "death clears it");

    // Daemon start: what the store holds for sessions not dead.
    sessions::mint_claim_in(&conn, "s-20", NOW).unwrap();
    sessions::record_pty_in(&conn, "s-20", key, NOW).unwrap();
    sessions::pty_cache::clear("s-20");
    assert!(sessions::load_pty_cache(&conn).unwrap() >= 1);
    assert_eq!(sessions::pty_cache::get("s-20"), Some(key));
    assert_eq!(sessions::pty_cache::get("s-19"), None, "a dead session is not loaded");
}
