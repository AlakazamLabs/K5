//! What the settle table keeps, one test each, through the writers the
//! daemon calls: V1 (a hand-back that is held, then released or given up),
//! V2 (a hand-back from a state that isn't the raw refusal, or for a stale
//! command), V3 (a failed typing), V8 (a queueing onto a row with an
//! outcome) and V9 (a Postal receive's row). V5 (a typed hold under a
//! caller that refuses holds) is the daemon's (`held_messages_tests`).
//!
//! The writers sit behind [`a`] at the end, apart from the cases.

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState};
use postal_sdk::replay::{SeenEntry, SeenStore};
use rusqlite::{params, Connection};

use super::commands::{self, Move, Target};
use super::sessions;
use crate::hire::deliveries;

const NOW: i64 = 1_800_000_000_000;
const RAW: &str = k5_agent_link::RAW_OPEN_REASON;

fn deliver(id: &str) -> Command {
    Command::Deliver { delivery_id: id.into(), text: "hello".into(), source: DeliverySource::Msg }
}

fn live(conn: &Connection, sid: &str) {
    sessions::mint_claim_in(conn, sid, NOW).unwrap();
    conn.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1", params![sid, NOW])
        .unwrap();
}

fn recorded(conn: &Connection, id: &str) {
    deliveries::record(conn, &deliveries::Delivery { id: id.into(), via: "passport".into(), target: "t".into(), at: 1, ..Default::default() }).unwrap();
}

/// `(state, delivered, owner)` of row `id`.
fn row(conn: &Connection, id: &str) -> (Option<String>, bool, Option<String>) {
    conn.query_row("SELECT state, delivered, owner FROM msg_deliveries WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?)))
        .unwrap()
}

fn state(conn: &Connection, id: &str) -> Option<String> {
    row(conn, id).0
}

/// A delivery the pane refused because the raw CLI is open, its text kept,
/// marked for typing: its command.
fn raw_refused(conn: &Connection, id: &str, sid: &str) -> (String, u64) {
    recorded(conn, id);
    let q = commands::queue_in(conn, sid, &deliver(id), NOW).unwrap();
    commands::take_unsent(conn, sid, 1, "r1", NOW).unwrap();
    commands::record_ack(conn, sid, q.seq, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW).unwrap();
    assert_eq!(state(conn, id).as_deref(), Some("refused"));
    assert!(commands::mark_typing(conn, sid, q.seq).unwrap());
    (sid.to_owned(), q.seq)
}

/// V1: the text typed at a prompt is handed back held (in one transaction
/// with the hold, `keep`), and then the release's Enter finishes it
/// `typed_in`, delivered; a hold that gives up instead finishes it
/// `failed`. Neither is skipped as if the pane still owned the row.
#[test]
fn v1_a_handed_back_hold_is_released_typed_or_given_up_failed() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-v1");
    let c = raw_refused(&conn, "m_vcasev1001", "s-v1");
    a::hand_back_held(&conn, "m_vcasev1001", (&c.0, c.1));
    assert_eq!(row(&conn, "m_vcasev1001"), (Some("held_at_prompt".into()), false, Some("typed".into())), "held, and the typed path's");
    assert!(!deliveries::pane_owned(&conn, "m_vcasev1001"));
    a::release_typed(&conn, "m_vcasev1001");
    assert_eq!(row(&conn, "m_vcasev1001"), (Some("typed_in".into()), true, Some("typed".into())), "the Enter went in");

    let c = raw_refused(&conn, "m_vcasev1002", "s-v1");
    a::hand_back_held(&conn, "m_vcasev1002", (&c.0, c.1));
    a::give_up(&conn, "m_vcasev1002");
    assert_eq!(row(&conn, "m_vcasev1002"), (Some("failed".into()), false, Some("typed".into())), "given up");
}

/// V2: a hand-back moves the row only from the raw refusal whose text is
/// kept, and only for the delivery's newest command. A newer command's
/// `held_in_pane`, a sent failure and a typed outcome all keep their state.
#[test]
fn v2_a_hand_back_moves_only_the_kept_raw_refusal_of_the_newest_command() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-v2a");
    live(&conn, "s-v2b");
    // The raw CLI closed and the text went back in as a newer command.
    let old = raw_refused(&conn, "m_vcasev2001", "s-v2a");
    commands::queue_in(&conn, "s-v2b", &deliver("m_vcasev2001"), NOW + 1).unwrap();
    assert_eq!(state(&conn, "m_vcasev2001").as_deref(), Some("held_in_pane"));
    assert!(!a::hand_back_typed(&conn, "m_vcasev2001", (&old.0, old.1)));
    assert_eq!(row(&conn, "m_vcasev2001"), (Some("held_in_pane".into()), false, Some("pane".into())));

    // A sent command that failed: terminal.
    recorded(&conn, "m_vcasev2002");
    let q = commands::queue_in(&conn, "s-v2a", &deliver("m_vcasev2002"), NOW).unwrap();
    commands::take_unsent(&conn, "s-v2a", 1, "r1", NOW).unwrap();
    commands::settle(&conn, Target::Seq { session_id: "s-v2a", seq: q.seq }, &Move::to(DeliveryState::Failed).reason("the agent errored"), NOW).unwrap();
    assert_eq!(state(&conn, "m_vcasev2002").as_deref(), Some("failed"));
    assert!(!a::hand_back_typed(&conn, "m_vcasev2002", ("s-v2a", q.seq)));
    assert_eq!(row(&conn, "m_vcasev2002"), (Some("failed".into()), false, Some("pane".into())));

    // A typed outcome (the hand-back already happened): once.
    let c = raw_refused(&conn, "m_vcasev2003", "s-v2a");
    assert!(a::hand_back_typed(&conn, "m_vcasev2003", (&c.0, c.1)));
    assert_eq!(row(&conn, "m_vcasev2003"), (Some("typed_in".into()), true, Some("typed".into())));
    assert!(!a::hand_back_typed(&conn, "m_vcasev2003", (&c.0, c.1)), "a second hand-back is refused");
}

/// V3: a typing that failed leaves the row `failed` (an outcome), never a
/// NULL state with delivered 0 that nothing settles.
#[test]
fn v3_a_failed_typing_leaves_the_row_failed() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-v3");
    let c = raw_refused(&conn, "m_vcasev3001", "s-v3");
    a::hand_back_failed(&conn, "m_vcasev3001", (&c.0, c.1));
    assert_eq!(row(&conn, "m_vcasev3001"), (Some("failed".into()), false, Some("typed".into())));
}

/// V8: a queueing claims only a pending or held row, a pane row that failed
/// unsent, or a kept raw refusal. A typed outcome, a sent failure and a
/// refusal that isn't the raw CLI's are refused, and the command's INSERT
/// rolls back with it.
#[test]
fn v8_a_queueing_never_claims_a_row_with_an_outcome() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-v8a");
    live(&conn, "s-v8b");
    let commands_for = |id: &str| -> i64 { conn.query_row("SELECT COUNT(*) FROM pane_commands WHERE delivery_id = ?1", [id], |r| r.get(0)).unwrap() };
    // Typed and failed.
    recorded(&conn, "m_vcasev8001");
    a::typed_finish_failed(&conn, "m_vcasev8001");
    assert_eq!(state(&conn, "m_vcasev8001").as_deref(), Some("failed"));
    assert!(commands::queue_in(&conn, "s-v8a", &deliver("m_vcasev8001"), NOW).is_err());
    assert_eq!((state(&conn, "m_vcasev8001").as_deref(), commands_for("m_vcasev8001")), (Some("failed"), 0));
    // The pane refused (not the raw CLI).
    recorded(&conn, "m_vcasev8002");
    let q = commands::queue_in(&conn, "s-v8a", &deliver("m_vcasev8002"), NOW).unwrap();
    commands::take_unsent(&conn, "s-v8a", 1, "r1", NOW).unwrap();
    commands::record_ack(&conn, "s-v8a", q.seq, &AckResult::Refused { reason: "busy".into(), error_kind: None }, NOW).unwrap();
    assert!(commands::queue_in(&conn, "s-v8b", &deliver("m_vcasev8002"), NOW + 1).is_err());
    assert_eq!((state(&conn, "m_vcasev8002").as_deref(), commands_for("m_vcasev8002")), (Some("refused"), 1));
    // Sent, then failed.
    recorded(&conn, "m_vcasev8003");
    let q = commands::queue_in(&conn, "s-v8a", &deliver("m_vcasev8003"), NOW).unwrap();
    commands::take_unsent(&conn, "s-v8a", 1, "r1", NOW).unwrap();
    commands::record_ack(&conn, "s-v8a", q.seq, &AckResult::Failed { reason: "the agent errored".into(), error_kind: None }, NOW).unwrap();
    assert!(commands::queue_in(&conn, "s-v8b", &deliver("m_vcasev8003"), NOW + 1).is_err());
    assert_eq!((state(&conn, "m_vcasev8003").as_deref(), commands_for("m_vcasev8003")), (Some("failed"), 1));
    // Allowed: pending, and a kept raw refusal queued again (the raw CLI closed).
    recorded(&conn, "m_vcasev8004");
    assert!(commands::queue_in(&conn, "s-v8a", &deliver("m_vcasev8004"), NOW).is_ok());
    assert_eq!(state(&conn, "m_vcasev8004").as_deref(), Some("held_in_pane"));
    raw_refused(&conn, "m_vcasev8005", "s-v8a");
    assert!(commands::queue_in(&conn, "s-v8b", &deliver("m_vcasev8005"), NOW + 1).is_ok());
    assert_eq!(state(&conn, "m_vcasev8005").as_deref(), Some("held_in_pane"));
}

/// V9: a received Postal message's row starts `pending`, owner typed (never
/// a NULL state), so its landing settles it through the table.
#[test]
fn v9_a_postal_receive_row_starts_pending() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    let tx = conn.unchecked_transaction().unwrap();
    let mut s = crate::postal::seen::TxSeen::new(
        &tx,
        crate::postal::seen::Pending { delivery_id: "m_vcasev9001".into(), target_workspace_id: "ws-1".into(), target: "ops".into() },
    );
    assert!(s.insert_new(&SeenEntry::new("alice::example.postal.bot", "01ARZ3NDEKTSV4RRFFQ69G5FB1", 1_800_000_000)).unwrap());
    tx.commit().unwrap();
    assert_eq!(row(&conn, "m_vcasev9001"), (Some("pending".into()), false, Some("typed".into())));
}

/// The writers under test.
mod a {
    use super::*;

    /// The typing's outcome: typed, its Enter held at a prompt (the hold's
    /// `keep`).
    pub fn hand_back_held(conn: &Connection, id: &str, cmd: (&str, u64)) {
        let h = commands::HandBack {
            to: Some(deliveries::State::HeldAtPrompt),
            attempts: Some(1),
            target_session_id: Some("sess-typed"),
            reason: Some(crate::msg_hold::HELD_AT_PROMPT),
            ..Default::default()
        };
        commands::hand_back(conn, id, Some(cmd), &h).expect("hand back held");
    }

    /// The hold's release typed the Enter.
    pub fn release_typed(conn: &Connection, id: &str) {
        let o = deliveries::Outcome { delivered: true, state: Some(deliveries::State::TypedIn), attempts: Some(1), ..Default::default() };
        if let Err(e) = deliveries::finish(conn, id, deliveries::rule::Writer::ReleaseTyped, &o) {
            crate::log_debug!("[v1] release: {e}");
        }
    }

    /// The hold gave up.
    pub fn give_up(conn: &Connection, id: &str) {
        if let Err(e) = deliveries::finish_held(conn, id, "gave up", crate::msg_hold::Landed::Inbox) {
            crate::log_debug!("[v1] give up: {e}");
        }
    }

    /// The typing's outcome: typed with Enter. Did the row move?
    pub fn hand_back_typed(conn: &Connection, id: &str, cmd: (&str, u64)) -> bool {
        let h = commands::HandBack { to: Some(deliveries::State::TypedIn), attempts: Some(1), ..Default::default() };
        commands::hand_back(conn, id, Some(cmd), &h).is_ok()
    }

    /// The call's own outcome on its pending row: not typed.
    pub fn typed_finish_failed(conn: &Connection, id: &str) {
        deliveries::finish(conn, id, deliveries::rule::Writer::TypedFinish, &deliveries::Outcome { delivered: false, ..Default::default() }).expect("finish");
    }

    /// The typing's outcome: not typed.
    pub fn hand_back_failed(conn: &Connection, id: &str, cmd: (&str, u64)) {
        let h = commands::HandBack { to: Some(deliveries::State::Failed), reason: Some("the raw CLI went away"), ..Default::default() };
        commands::hand_back(conn, id, Some(cmd), &h).expect("hand back failed");
    }
}
