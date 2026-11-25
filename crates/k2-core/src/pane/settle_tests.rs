//! S4a: the settle function, its forward-only moves in the SQL, the
//! delivery row it writes, the first state at queueing, the sinks' mark,
//! the 24 h rule, the kept text, the per-session lookup and the Postal
//! replay rule. Then a property test: no sequence of acks and turn
//! events on a command (repeated, reordered, a restart between any two)
//! leaves it unserved or moves it backwards.

use std::path::PathBuf;

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState};
use rusqlite::{params, Connection};

use super::commands::{self, AckRecorded, KeptWhy, Move, Settled, Target};
use super::origin::Origin;
use super::sessions;
use crate::hire::deliveries;

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 60 * 60 * 1000;
const RAW: &str = k5_agent_link::RAW_OPEN_REASON;

fn deliver(id: &str, text: &str) -> Command {
    Command::Deliver { delivery_id: id.into(), text: text.into(), source: DeliverySource::Msg }
}

/// A live session whose agent is ready, spoken to by a contract `contract`
/// pane.
fn live(conn: &Connection, sid: &str, contract: u32) {
    sessions::mint_claim_in(conn, sid, NOW).unwrap();
    conn.execute(
        "UPDATE pane_sessions SET state = 'live', contract_version = ?2, agent_ready_at = ?3 WHERE session_id = ?1",
        params![sid, contract, NOW],
    )
    .unwrap();
}

fn delivery_row(conn: &Connection, id: &str) {
    deliveries::record(
        conn,
        &deliveries::Delivery { id: id.into(), via: "passport".into(), target: "alice".into(), at: 1, ..Default::default() },
    )
    .unwrap();
}

fn row(conn: &Connection, id: &str) -> deliveries::Delivery {
    deliveries::get(conn, id).expect("the delivery row")
}

fn st(conn: &Connection, sid: &str, seq: u64) -> commands::CommandState {
    commands::get(conn, sid, seq).unwrap().expect("the command")
}

fn sent(conn: &Connection, sid: &str) {
    commands::take_unsent(conn, sid, 1, "r1", NOW).unwrap();
}

// ── the moves ────────────────────────────────────────────────────────

/// Every pair of states, through the settle function's SQL: a move is
/// made exactly when [`commands::allowed_from`] names its state, and
/// nothing else ever changes the row.
#[test]
fn every_pair_of_states_moves_only_where_the_rule_allows() {
    use DeliveryState::*;
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-p", 3);
    let all = DeliveryState::all();
    let mut seq = 0u64;
    for &from in all {
        for &to in all {
            for failed_turn in [false, true] {
                seq += 1;
                let id = format!("m_pair{seq:06}");
                delivery_row(&conn, &id);
                let got = commands::queue_in(&conn, "s-p", &deliver(&id, "x"), NOW).unwrap();
                assert_eq!(got.seq, seq);
                conn.execute(
                    "UPDATE pane_commands SET state = ?3, sent_at = ?4 WHERE session_id = ?1 AND seq = ?2",
                    params!["s-p", seq as i64, from.as_str(), NOW],
                )
                .unwrap();
                // The row the command's state implies (a pane row follows its
                // newest command; delivered from acceptance).
                conn.execute(
                    "UPDATE msg_deliveries SET state = ?2, delivered = ?3 WHERE id = ?1",
                    params![id, commands::delivery_row_state(from), matches!(from, Accepted | TurnStarted) as i64],
                )
                .unwrap();
                let mut mv = Move::to(to);
                mv.failed_turn = failed_turn;
                let out = commands::settle(&conn, Target::Seq { session_id: "s-p", seq }, &mv, NOW).unwrap();
                let allowed = commands::allowed_from(to, failed_turn).contains(&from);
                let now = st(&conn, "s-p", seq).state;
                if allowed {
                    assert!(matches!(out, Settled::Moved { from: f, to: t, .. } if f == from && t == to), "{from}->{to}: {out:?}");
                    assert_eq!(now, to, "{from}->{to}");
                    assert_eq!(row(&conn, &id).state.as_deref(), Some(commands::delivery_row_state(to)));
                } else {
                    assert!(matches!(out, Settled::NotAllowed { current, .. } if current == from), "{from}->{to}: {out:?}");
                    assert_eq!(now, from, "{from}->{to} changed nothing");
                }
            }
        }
    }
    // The rule itself: nothing moves back to queued, nothing leaves refused
    // or failed, and only a failed turn passes acceptance.
    for &to in all {
        for ft in [false, true] {
            let from = commands::allowed_from(to, ft);
            assert!(!from.contains(&Refused) && !from.contains(&Failed), "{to}");
            if !(to == Failed && ft) && to != TurnStarted {
                assert!(!from.contains(&Accepted), "{to}");
            }
        }
    }
    assert!(commands::allowed_from(Queued, false).is_empty());
    assert_eq!(commands::allowed_from(Failed, false), &[Queued, Starting, WaitingInTurn]);
    assert_eq!(commands::allowed_from(Failed, true), &[Queued, Starting, WaitingInTurn, Accepted, TurnStarted]);
}

// ── the delivery row ─────────────────────────────────────────────────

/// The row's state, reason and turn id are written with the command's;
/// `delivered` becomes 1 at the first of accepted or turn_started, and a
/// turn that fails after acceptance leaves it 1 with `state = failed`.
#[test]
fn the_delivery_row_follows_the_command_and_delivered_never_goes_back() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-d", 3);
    delivery_row(&conn, "m_dlv0000001");
    commands::queue_in(&conn, "s-d", &deliver("m_dlv0000001", "x"), NOW).unwrap();
    assert_eq!((row(&conn, "m_dlv0000001").state.as_deref(), row(&conn, "m_dlv0000001").delivered), (Some("held_in_pane"), false));
    sent(&conn, "s-d");
    commands::record_ack(&conn, "s-d", 1, &AckResult::WaitingInTurn, NOW).unwrap();
    assert_eq!((row(&conn, "m_dlv0000001").state.as_deref(), row(&conn, "m_dlv0000001").delivered), (Some("waiting_in_turn"), false));
    commands::record_ack(&conn, "s-d", 1, &AckResult::Accepted { turn_id: Some("t-1".into()) }, NOW).unwrap();
    let r = row(&conn, "m_dlv0000001");
    assert_eq!((r.state.as_deref(), r.delivered, r.turn_id.as_deref()), (Some("accepted"), true, Some("t-1")));
    let failed = commands::record_turn_failed(&conn, "s-d", None, "t-1", Some("the model refused"), NOW).unwrap();
    assert!(matches!(failed, Settled::Moved { to: DeliveryState::Failed, .. }), "{failed:?}");
    let r = row(&conn, "m_dlv0000001");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("failed"), true), "delivered stays 1");
    assert_eq!(r.reason.as_deref(), Some("the model refused"));
    // The typed path's write is refused on a pane delivery's row.
    assert!(deliveries::finish(&conn, "m_dlv0000001", deliveries::rule::Writer::TypedFinish, &deliveries::Outcome::default()).is_err());
    assert_eq!((row(&conn, "m_dlv0000001").state.as_deref(), row(&conn, "m_dlv0000001").delivered), (Some("failed"), true));

    // A refusal: state and reason, delivered 0.
    delivery_row(&conn, "m_dlv0000002");
    commands::queue_in(&conn, "s-d", &deliver("m_dlv0000002", "x"), NOW).unwrap();
    sent(&conn, "s-d");
    commands::record_ack(&conn, "s-d", 2, &AckResult::Refused { reason: "busy".into(), error_kind: None }, NOW).unwrap();
    let r = row(&conn, "m_dlv0000002");
    assert_eq!((r.state.as_deref(), r.reason.as_deref(), r.delivered), (Some("refused"), Some("busy"), false));
}

/// The ACP order: `turn_started` reaches the daemon before the `accepted`
/// ack. `delivered` is 1 and the turn id is stored from the event; the late
/// ack changes nothing and is answered `Repeated`.
#[test]
fn turn_started_before_the_accepted_ack_delivers_and_stores_the_turn() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-t", 3);
    delivery_row(&conn, "m_turn000001");
    commands::queue_in(&conn, "s-t", &deliver("m_turn000001", "x"), NOW).unwrap();
    sent(&conn, "s-t");
    let ev = commands::record_turn_started(&conn, "s-t", "m_turn000001", "t-9", NOW).unwrap();
    assert!(matches!(ev, Settled::Moved { delivered_now: true, to: DeliveryState::TurnStarted, .. }), "{ev:?}");
    let r = row(&conn, "m_turn000001");
    assert_eq!((r.state.as_deref(), r.delivered, r.turn_id.as_deref()), (Some("accepted"), true, Some("t-9")));
    assert_eq!(st(&conn, "s-t", 1).turn_id.as_deref(), Some("t-9"));
    let late = commands::record_ack(&conn, "s-t", 1, &AckResult::Accepted { turn_id: Some("t-9".into()) }, NOW).unwrap();
    assert_eq!(late, AckRecorded::Repeated);
    assert_eq!(st(&conn, "s-t", 1).state, DeliveryState::TurnStarted, "never back to accepted");
    assert!(row(&conn, "m_turn000001").delivered);
}

// ── the first state ──────────────────────────────────────────────────

/// `enqueue` takes the first state: `starting` while the agent has never
/// been ready, else `queued`, on the command and the delivery row at once.
/// An ack that lands right after the queueing is never overwritten.
#[test]
fn the_first_state_is_written_at_the_queueing_and_never_after() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    sessions::mint_claim_in(&conn, "s-f", NOW).unwrap();
    delivery_row(&conn, "m_first00001");
    let q = commands::queue_in(&conn, "s-f", &deliver("m_first00001", "x"), NOW).unwrap();
    assert_eq!(q.state, DeliveryState::Starting, "the agent was never ready");
    assert_eq!(st(&conn, "s-f", 1).state, DeliveryState::Starting);
    assert_eq!(row(&conn, "m_first00001").state.as_deref(), Some("held_in_pane"));
    let i = commands::queue_in(&conn, "s-f", &Command::Interrupt, NOW).unwrap();
    assert_eq!(i.state, DeliveryState::Queued, "only a message waits as starting");
    sessions::note_session_event(&conn, "s-f", None, NOW + 1).unwrap();
    delivery_row(&conn, "m_first00002");
    let q = commands::queue_in(&conn, "s-f", &deliver("m_first00002", "x"), NOW).unwrap();
    assert_eq!(q.state, DeliveryState::Queued);
    // Served and acked at once: a late `starting` can't write over it.
    sent(&conn, "s-f");
    commands::record_ack(&conn, "s-f", 3, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    let late = commands::settle(&conn, Target::Seq { session_id: "s-f", seq: 3 }, &Move::to(DeliveryState::Starting), NOW).unwrap();
    assert!(matches!(late, Settled::NotAllowed { current: DeliveryState::Accepted, .. }), "{late:?}");
    assert_eq!(row(&conn, "m_first00002").state.as_deref(), Some("accepted"));
}

// ── the sinks' mark and the reconcile query ──────────────────────────

/// A settle leaves its sinks untold until they mark it; the reconcile
/// finds exactly those. A mark for a state the command has since left is
/// refused, so a later move is never lost.
#[test]
fn the_reconcile_finds_settles_whose_sinks_were_never_told() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-r", 3);
    for id in ["m_rec0000001", "m_rec0000002"] {
        commands::queue_in(&conn, "s-r", &deliver(id, "x"), NOW).unwrap();
    }
    assert!(commands::untold(&conn).unwrap().is_empty(), "a queued row has nothing to tell");
    sent(&conn, "s-r");
    commands::record_ack(&conn, "s-r", 1, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    commands::record_ack(&conn, "s-r", 2, &AckResult::WaitingInTurn, NOW).unwrap();
    let untold: Vec<u64> = commands::untold(&conn).unwrap().iter().map(|c| c.seq).collect();
    assert_eq!(untold, vec![1, 2]);
    assert!(commands::mark_told(&conn, "s-r", 1, DeliveryState::Accepted).unwrap());
    // 2 moves on before its sinks finish with `waiting_in_turn`.
    commands::record_ack(&conn, "s-r", 2, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    assert!(!commands::mark_told(&conn, "s-r", 2, DeliveryState::WaitingInTurn).unwrap(), "a stale mark is refused");
    let untold: Vec<u64> = commands::untold(&conn).unwrap().iter().map(|c| c.seq).collect();
    assert_eq!(untold, vec![2], "told rows are not found; the later move still is");
    assert!(commands::mark_told(&conn, "s-r", 2, DeliveryState::Accepted).unwrap());
    assert!(commands::untold(&conn).unwrap().is_empty());
    // A repeated ack doesn't untell a told row.
    assert_eq!(
        commands::record_ack(&conn, "s-r", 1, &AckResult::Accepted { turn_id: None }, NOW).unwrap(),
        AckRecorded::Repeated
    );
    assert!(commands::untold(&conn).unwrap().is_empty());
}

// ── 24 hours ─────────────────────────────────────────────────────────

/// A command the daemon held over a day is failed through the settle
/// function, with a reason that says so, and returned for the sinks. A
/// message the pane holds for its turn's end is not.
#[test]
fn the_sweep_fails_a_row_held_over_a_day_and_returns_it() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-h", 3);
    delivery_row(&conn, "m_held000001");
    commands::queue_in(&conn, "s-h", &deliver("m_held000001", "x"), NOW - 25 * HOUR).unwrap();
    commands::queue_in(&conn, "s-h", &deliver("m_held000002", "x"), NOW - 25 * HOUR).unwrap();
    commands::take_unsent(&conn, "s-h", 2, "r1", NOW).unwrap();
    commands::record_ack(&conn, "s-h", 2, &AckResult::WaitingInTurn, NOW).unwrap();
    commands::queue_in(&conn, "s-h", &deliver("m_held000003", "x"), NOW - 23 * HOUR).unwrap();
    let swept = commands::sweep(&conn, NOW).unwrap();
    assert_eq!(swept.failed, vec![("s-h".to_owned(), 1)]);
    let c = st(&conn, "s-h", 1);
    assert_eq!((c.state, c.state_reason.as_deref(), c.sinks_told), (DeliveryState::Failed, Some(commands::HELD_TOO_LONG), false));
    // Never sent: the table's PaneSettle takes the row to failed_unsent.
    assert_eq!(row(&conn, "m_held000001").state.as_deref(), Some("failed_unsent"));
    assert_eq!(st(&conn, "s-h", 2).state, DeliveryState::WaitingInTurn, "the pane holds it");
    assert_eq!(st(&conn, "s-h", 3).state, DeliveryState::Queued, "23 hours is not a day");
    // Failed once: a later sweep neither fails it again nor moves its row;
    // only the same delivery queued again (PaneQueue) may retry it.
    let again = commands::sweep(&conn, NOW + 2 * HOUR).unwrap();
    assert!(!again.failed.iter().any(|(s, q)| s == "s-h" && *q == 1), "swept once: {:?}", again.failed);
    assert_eq!(row(&conn, "m_held000001").state.as_deref(), Some("failed_unsent"), "unchanged");
}

/// The poll's "unreadable command row" goes through the settle function
/// and is reported.
#[test]
fn an_unreadable_row_is_failed_through_the_settle_function_and_reported() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-u", 3);
    delivery_row(&conn, "m_unread0001");
    commands::queue_in(&conn, "s-u", &deliver("m_unread0001", "x"), NOW).unwrap();
    conn.execute("UPDATE pane_commands SET body = 'not json' WHERE session_id = 's-u'", []).unwrap();
    let (served, failed) = commands::take_unsent_reporting(&conn, "s-u", 1, "r1", NOW).unwrap();
    assert!(served.is_empty());
    assert_eq!(failed, vec![1]);
    let c = st(&conn, "s-u", 1);
    assert_eq!((c.state, c.state_reason.as_deref(), c.sinks_told), (DeliveryState::Failed, Some(commands::UNREADABLE_ROW), false));
    // Never sent: the table's PaneSettle takes the row to failed_unsent.
    assert_eq!(row(&conn, "m_unread0001").state.as_deref(), Some("failed_unsent"));
    // Failed once: the next poll serves and fails nothing again.
    let (served, failed) = commands::take_unsent_reporting(&conn, "s-u", 1, "r1", NOW + 1).unwrap();
    assert!(served.is_empty() && failed.is_empty(), "{served:?} {failed:?}");
    assert_eq!(row(&conn, "m_unread0001").state.as_deref(), Some("failed_unsent"), "unchanged");
}

// ── the kept text ────────────────────────────────────────────────────

const KEY: &str = "vault-value-5e6f7a8b9c0d";

fn install_redactor() {
    crate::redaction::install_for_tests();
}

/// Kept for a raw refusal (from a contract 3 pane) and for a fallback
/// source's failure before acceptance; for nothing else. Redacted with
/// the inbox store's redactor, with its count.
#[test]
fn the_text_is_kept_for_the_raw_refusal_and_the_fallback_sources_only() {
    install_redactor();
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-k", 3);
    live(&conn, "s-old", 2);
    let text = format!("deploy with {KEY} and {KEY} now");
    let ci = Origin::Ci.new_id();
    let thread = Origin::Thread { addr: "alice".into(), turn: "t1".into() }.new_id();
    let ci_late = Origin::Ci.new_id();
    let cases: Vec<(&str, String, AckResult)> = vec![
        ("s-k", "m_kept000001".into(), AckResult::Refused { reason: RAW.into(), error_kind: None }),
        ("s-k", "m_kept000002".into(), AckResult::Refused { reason: "busy".into(), error_kind: None }),
        ("s-k", "m_kept000003".into(), AckResult::Failed { reason: "no".into(), error_kind: None }),
        ("s-k", ci.clone(), AckResult::Failed { reason: "no".into(), error_kind: None }),
        ("s-k", thread.clone(), AckResult::Failed { reason: "no".into(), error_kind: None }),
        ("s-old", "m_kept000004".into(), AckResult::Refused { reason: RAW.into(), error_kind: None }),
    ];
    for (sid, id, _) in &cases {
        commands::queue_in(&conn, sid, &deliver(id, &text), NOW).unwrap();
    }
    sent(&conn, "s-k");
    sent(&conn, "s-old");
    for (sid, id, ack) in &cases {
        let seq = commands::state_on(&conn, sid, id).unwrap().unwrap().seq;
        commands::record_ack(&conn, sid, seq, ack, NOW).unwrap();
    }
    // A fallback source accepted, then its turn failed: not kept.
    commands::queue_in(&conn, "s-k", &deliver(&ci_late, &text), NOW).unwrap();
    sent(&conn, "s-k");
    let seq = commands::state_on(&conn, "s-k", &ci_late).unwrap().unwrap().seq;
    commands::record_ack(&conn, "s-k", seq, &AckResult::Accepted { turn_id: Some("t-late".into()) }, NOW).unwrap();
    commands::record_turn_failed(&conn, "s-k", Some(&ci_late), "t-late", None, NOW).unwrap();

    let kept = commands::kept_texts(&conn).unwrap();
    let ids: Vec<(&str, KeptWhy)> = kept.iter().map(|k| (k.delivery_id.as_deref().unwrap(), k.why)).collect();
    assert_eq!(ids, vec![("m_kept000001", KeptWhy::RawRefused), (ci.as_str(), KeptWhy::FallbackFailed)]);
    for k in &kept {
        assert_eq!(k.text, "deploy with [k2v:TEST_KEY] and [k2v:TEST_KEY] now");
        assert_eq!(k.redacted, 2, "the redactor's own count");
        assert_eq!(k.kept_at, NOW);
        let dbg = format!("{k:?}");
        assert!(!dbg.contains("deploy") && dbg.contains("sha256"), "Debug prints a hash only: {dbg}");
    }
    // Every other terminal row has no body; no row holds the value.
    for (sid, id, _) in &cases {
        let c = commands::state_on(&conn, sid, id).unwrap().unwrap();
        let expect = id == "m_kept000001" || *id == ci;
        assert_eq!(c.has_body, expect, "{id}");
    }
    let all: String = conn
        .query_row("SELECT group_concat(COALESCE(body, ''), '|') FROM pane_commands", [], |r| r.get(0))
        .unwrap();
    assert!(!all.contains(KEY), "no value is stored");
}

fn temp_db(name: &str) -> (PathBuf, Connection) {
    let path = std::env::temp_dir().join(format!("k2-s4a-{name}-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).unwrap();
    crate::db::run_migrations(&conn).unwrap();
    (path, conn)
}

/// A kept text survives the database being closed and opened again (a
/// daemon restart), and the boot scan finds it; it is gone after 24 hours
/// (its own check, and the sweep's backstop), and purged when typed.
#[test]
fn a_kept_text_survives_a_reopen_and_is_gone_after_24_hours() {
    let (path, conn) = temp_db("kept");
    live(&conn, "s-k2", 3);
    for id in ["m_reopen0001", "m_reopen0002", "m_reopen0003"] {
        commands::queue_in(&conn, "s-k2", &deliver(id, "type me"), NOW).unwrap();
    }
    sent(&conn, "s-k2");
    for seq in 1..=3 {
        commands::record_ack(&conn, "s-k2", seq, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW + seq as i64).unwrap();
    }
    drop(conn);
    let conn = Connection::open(&path).unwrap();
    let kept = commands::kept_texts(&conn).unwrap();
    assert_eq!(kept.len(), 3, "the boot scan finds all three after the reopen");
    assert_eq!(kept[0].text, "type me");
    // Typed: purged at once.
    assert!(commands::purge_kept(&conn, "s-k2", 1).unwrap());
    assert!(commands::kept_text(&conn, "s-k2", 1).unwrap().is_none());
    // The expiry's own check: 2 is past 24 h from its refusal.
    let gone = commands::expire_kept(&conn, NOW + 2 + commands::KEPT_MAX_AGE_MS + 1).unwrap();
    assert_eq!(gone.iter().map(|k| k.seq).collect::<Vec<_>>(), vec![2]);
    assert!(commands::kept_text(&conn, "s-k2", 3).unwrap().is_some(), "3 is a millisecond younger");
    // The sweep spares a young kept text and clears an old one.
    commands::sweep(&conn, NOW + 10).unwrap();
    assert!(commands::kept_text(&conn, "s-k2", 3).unwrap().is_some());
    commands::sweep(&conn, NOW + 3 + commands::KEPT_MAX_AGE_MS + 1).unwrap();
    assert!(commands::kept_text(&conn, "s-k2", 3).unwrap().is_none());
    drop(conn);
    let _ = std::fs::remove_file(&path);
}

/// The session dies: a fallback source's open message fails and keeps its
/// text for its fallback; a raw refusal's kept text is handed back to the
/// sinks (untold) to say it was never typed. Both are purged once the
/// late-failure function has had them.
#[test]
fn a_death_hands_kept_texts_to_the_sinks_and_then_they_are_purged() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-x", 3);
    let compute = Origin::Compute.new_id();
    commands::queue_in(&conn, "s-x", &deliver("m_death00001", "type me"), NOW).unwrap();
    sent(&conn, "s-x");
    commands::record_ack(&conn, "s-x", 1, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW).unwrap();
    commands::mark_told(&conn, "s-x", 1, DeliveryState::Refused).unwrap();
    commands::queue_in(&conn, "s-x", &deliver(&compute, "a compute note"), NOW).unwrap();
    commands::queue_in(&conn, "s-x", &deliver("m_death00002", "plain"), NOW).unwrap();
    assert!(sessions::mark_dead(&conn, "s-x", sessions::reason::PTY_EXITED, NOW).unwrap());
    let kept = commands::kept_texts(&conn).unwrap();
    assert_eq!(kept.iter().map(|k| (k.seq, k.why, k.session_dead)).collect::<Vec<_>>(), vec![
        (1, KeptWhy::RawRefused, true),
        (2, KeptWhy::FallbackFailed, true)
    ]);
    let untold: Vec<u64> = commands::untold(&conn).unwrap().iter().map(|c| c.seq).collect();
    assert_eq!(untold, vec![1, 2, 3], "the sinks hear of each");
    assert!(!st(&conn, "s-x", 3).has_body, "a plain message's text never outlives its session");
    for seq in [1, 2] {
        assert!(commands::purge_kept(&conn, "s-x", seq).unwrap());
    }
    assert!(commands::kept_texts(&conn).unwrap().is_empty());
}

// ── lookups and the Postal rule ──────────────────────────────────────

/// The per-session lookup: the same id on another session (a new pane
/// after a death) is that session's own command.
#[test]
fn the_per_session_lookup_answers_for_its_own_session_only() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-a", 3);
    live(&conn, "s-b", 3);
    commands::queue_in(&conn, "s-a", &deliver("m_same000001", "x"), NOW).unwrap();
    assert!(commands::state_on(&conn, "s-a", "m_same000001").unwrap().is_some());
    assert!(commands::state_on(&conn, "s-b", "m_same000001").unwrap().is_none(), "never queued on s-b");
    commands::queue_in(&conn, "s-b", &deliver("m_same000001", "x"), NOW + 1).unwrap();
    assert_eq!(commands::state_on(&conn, "s-b", "m_same000001").unwrap().unwrap().session_id, "s-b");
    assert_eq!(commands::state_in(&conn, "m_same000001").unwrap().unwrap().session_id, "s-b", "the newest on any session");
}

/// A held row is not released; a failed one, a non-raw refusal
/// and a typed try that failed are; a raw refusal (about to be typed) is
/// not; a delivered one is a duplicate.
/// A plain K2 row (0355 gives every new row a state, `pending` first) is
/// never read as a pane delivery: the typed path's write reaches it, and a
/// Postal replay of it is released. A pane's row is told apart by the
/// `pane_commands` row that owns it, not by its state.
#[test]
fn a_plain_k2_row_in_pending_is_never_a_pane_row() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    delivery_row(&conn, "m_plaink2001");
    assert_eq!(row(&conn, "m_plaink2001").state.as_deref(), Some("pending"));
    assert!(!deliveries::pane_owned(&conn, "m_plaink2001"));
    assert_eq!(deliveries::postal_replay(&row(&conn, "m_plaink2001")), deliveries::PostalReplay::Undelivered, "a plain pending row is released");
    let typed = deliveries::Outcome { delivered: true, ..Default::default() };
    deliveries::finish(&conn, "m_plaink2001", deliveries::rule::Writer::TypedFinish, &typed).unwrap();
    let r = row(&conn, "m_plaink2001");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("typed_in"), true), "the typed path writes a plain row in pending");
}

#[test]
fn the_postal_rule_releases_only_rows_that_never_reached_the_agent() {
    use deliveries::PostalReplay::*;
    let d = |delivered: bool, state: Option<&str>, reason: Option<&str>| deliveries::Delivery {
        delivered,
        state: state.map(str::to_owned),
        reason: reason.map(str::to_owned),
        ..Default::default()
    };
    assert_eq!(deliveries::postal_replay(&d(false, None, None)), Undelivered, "a typed try that failed");
    for held in ["held_in_pane", "waiting_in_turn"] {
        assert_eq!(deliveries::postal_replay(&d(false, Some(held), None)), InFlight { state: held.into() });
    }
    assert_eq!(deliveries::postal_replay(&d(false, Some("failed"), Some("process_exited"))), Undelivered);
    assert_eq!(deliveries::postal_replay(&d(false, Some("refused"), Some("busy"))), Undelivered);
    assert_eq!(deliveries::postal_replay(&d(false, Some("refused"), Some(RAW))), InFlight { state: "refused".into() });
    assert_eq!(deliveries::postal_replay(&d(true, Some("accepted"), None)), Delivered);
    assert_eq!(deliveries::postal_replay(&d(true, Some("failed"), None)), Delivered, "a failed turn after acceptance");
    assert_eq!(deliveries::postal_replay(&d(true, None, None)), Delivered);
    assert_eq!(deliveries::postal_replay(&d(false, Some("landed"), None)), Delivered, "landed in the inbox or on a Thread: it arrived once");
    assert_eq!(deliveries::postal_replay(&d(false, Some("failed_unsent"), None)), Undelivered, "nothing was typed");
}

/// The typed fallback's hand-back (the settle table's HandBack): the row
/// leaves the raw refusal for the typed outcome and owner typed; an
/// accepted row is never handed back.
#[test]
fn a_typed_fallback_hands_the_row_back() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-y", 3);
    delivery_row(&conn, "m_typed00001");
    commands::queue_in(&conn, "s-y", &deliver("m_typed00001", "x"), NOW).unwrap();
    sent(&conn, "s-y");
    commands::record_ack(&conn, "s-y", 1, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW).unwrap();
    assert!(commands::mark_typing(&conn, "s-y", 1).unwrap());
    let back = commands::HandBack { to: Some(deliveries::State::TypedIn), ..Default::default() };
    commands::hand_back(&conn, "m_typed00001", None, &back).expect("found by its typing mark");
    let r = row(&conn, "m_typed00001");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("typed_in"), true), "a typed delivery");
    assert!(!deliveries::pane_owned(&conn, "m_typed00001"));
    assert!(commands::kept_text(&conn, "s-y", 1).unwrap().is_none(), "its kept text is purged with it");
    delivery_row(&conn, "m_typed00002");
    commands::queue_in(&conn, "s-y", &deliver("m_typed00002", "x"), NOW).unwrap();
    sent(&conn, "s-y");
    commands::record_ack(&conn, "s-y", 2, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    let failed = commands::HandBack { to: Some(deliveries::State::Failed), ..Default::default() };
    assert!(commands::hand_back(&conn, "m_typed00002", Some(("s-y", 2)), &failed).is_err());
    assert_eq!((row(&conn, "m_typed00002").state.as_deref(), row(&conn, "m_typed00002").delivered), (Some("accepted"), true));
}

/// The property test's seed 8 on its own: the turn started before any send
/// (turn_started needs no sent_at), then failed. The row was accepted
/// (delivered 1), so the settle table's PaneTurnFailed takes it to
/// `failed`, delivered stays 1: never `failed_unsent` (the agent took it).
#[test]
fn a_turn_that_started_before_its_send_and_failed_fails_its_accepted_row() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-t", 3);
    delivery_row(&conn, "m_turnf00001");
    commands::queue_in(&conn, "s-t", &deliver("m_turnf00001", "x"), NOW).unwrap();
    commands::record_turn_started(&conn, "s-t", "m_turnf00001", "t-1", NOW).unwrap();
    let r = row(&conn, "m_turnf00001");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("accepted"), true), "turn_started before the send");
    commands::record_turn_failed(&conn, "s-t", Some("m_turnf00001"), "t-1", None, NOW + 1).unwrap();
    let r = row(&conn, "m_turnf00001");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("failed"), true), "PaneTurnFailed: accepted to failed, delivered stays 1");
}

// ── the property test ───────────────────────────────────────────────

/// A small deterministic generator (xorshift64*): the sequences are
/// generated, not hand-picked, and a failure prints its seed.
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[derive(Debug, Clone)]
enum Step {
    Poll,
    Ack(AckResult),
    TurnStarted,
    TurnFailed,
    Restart,
    Death,
    Sweep,
    Reconcile,
}

fn step(g: &mut Gen) -> Step {
    match g.below(13) {
        0 | 1 => Step::Poll,
        2 => Step::Ack(AckResult::WaitingInTurn),
        3 | 4 => Step::Ack(AckResult::Accepted { turn_id: Some("t-p".into()) }),
        5 => Step::Ack(AckResult::Refused { reason: RAW.into(), error_kind: None }),
        6 => Step::Ack(AckResult::Refused { reason: "busy".into(), error_kind: None }),
        7 => Step::Ack(AckResult::Failed { reason: "no_response".into(), error_kind: None }),
        8 => Step::TurnStarted,
        9 => Step::TurnFailed,
        10 => Step::Restart,
        11 => {
            if g.below(4) == 0 {
                Step::Death
            } else {
                Step::Sweep
            }
        }
        _ => Step::Reconcile,
    }
}

/// Forward order: a move may only go up; `refused` and `failed` are ends.
fn rank(s: DeliveryState) -> u8 {
    use DeliveryState::*;
    match s {
        Queued => 0,
        Starting => 1,
        WaitingInTurn => 2,
        Accepted => 3,
        TurnStarted => 4,
        Refused | Failed => 5,
    }
}

/// What the poll would serve from this run at `from = 1`, read without
/// taking anything (take_unsent's own WHERE).
fn would_serve(conn: &Connection, sid: &str, seq: u64) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM pane_commands
         WHERE session_id = ?1 AND seq = ?2 AND state IN ('queued', 'starting') AND acked_at IS NULL
           AND (sent_at IS NULL OR sent_run_id = 'r1')",
        params![sid, seq as i64],
        |r| r.get::<_, i64>(0),
    )
    .unwrap()
        == 1
}

#[test]
fn no_sequence_of_acks_and_turn_events_leaves_a_row_unserved_or_moves_it_back() {
    let (path, mut conn) = temp_db("prop");
    let mut seen_states = std::collections::BTreeSet::new();
    for seed in 1..=4000u64 {
        let mut g = Gen(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        conn.execute_batch("DELETE FROM pane_commands; DELETE FROM pane_sessions; DELETE FROM msg_deliveries;").unwrap();
        let sid = "s-prop";
        sessions::mint_claim_in(&conn, sid, NOW).unwrap();
        let ready = g.below(2) == 0;
        conn.execute(
            "UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1",
            params![sid, ready.then_some(NOW)],
        )
        .unwrap();
        let id = if g.below(3) == 0 { Origin::Ci.new_id() } else { format!("m_prop{:06}", seed % 1_000_000) };
        delivery_row(&conn, &id);
        let q = commands::queue_in(&conn, sid, &deliver(&id, "the text"), NOW).unwrap();
        let mut prev = q.state;
        let mut ever_delivered = false;
        let mut dead = false;
        let len = 1 + g.below(14);
        let mut trail: Vec<Step> = Vec::new();
        for _ in 0..len {
            let s = step(&mut g);
            trail.push(s.clone());
            let fail = |why: &str| panic!("seed {seed}: {why}; steps {trail:?}");
            match &s {
                Step::Poll => {
                    commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
                }
                Step::Ack(a) => {
                    let out = commands::record_ack(&conn, sid, q.seq, a, NOW).unwrap();
                    if out == AckRecorded::Unknown {
                        fail("the command vanished");
                    }
                }
                Step::TurnStarted => {
                    commands::record_turn_started(&conn, sid, &id, "t-p", NOW).unwrap();
                }
                Step::TurnFailed => {
                    commands::record_turn_failed(&conn, sid, Some(&id), "t-p", None, NOW).unwrap();
                }
                Step::Restart => {
                    drop(conn);
                    conn = Connection::open(&path).unwrap();
                    // Boot: the reconcile reads what its sinks never heard.
                    for c in commands::untold(&conn).unwrap() {
                        commands::mark_told(&conn, &c.session_id, c.seq, c.state).unwrap();
                    }
                }
                Step::Death => {
                    sessions::mark_dead(&conn, sid, sessions::reason::PTY_EXITED, NOW).unwrap();
                    dead = true;
                }
                Step::Sweep => {
                    commands::sweep(&conn, NOW + 25 * HOUR).unwrap();
                }
                Step::Reconcile => {
                    for c in commands::untold(&conn).unwrap() {
                        commands::mark_told(&conn, &c.session_id, c.seq, c.state).unwrap();
                    }
                    if !commands::untold(&conn).unwrap().is_empty() {
                        fail("the reconcile left a row untold");
                    }
                }
            }
            let Some(c) = commands::get(&conn, sid, q.seq).unwrap() else {
                // Only the 30-day sweep deletes, and no step runs it.
                fail("the row is gone");
                unreachable!()
            };
            seen_states.insert(c.state.as_str());
            // Never backwards; nothing leaves an end.
            if rank(c.state) < rank(prev) || (matches!(prev, DeliveryState::Refused | DeliveryState::Failed) && c.state != prev) {
                fail(&format!("moved back: {prev} -> {}", c.state));
            }
            if c.state != prev && c.sinks_told && !matches!(s, Step::Restart | Step::Reconcile) {
                fail("a move left its sinks marked told");
            }
            prev = c.state;
            // Never unserved: a row the daemon holds is one the poll serves.
            if matches!(c.state, DeliveryState::Queued | DeliveryState::Starting) && !would_serve(&conn, sid, q.seq) {
                fail(&format!("unserved in {}", c.state));
            }
            if dead && !commands::is_terminal(c.state) && c.state != DeliveryState::WaitingInTurn {
                fail("open after its session died");
            }
            if dead && c.state == DeliveryState::WaitingInTurn {
                fail("a death leaves nothing waiting");
            }
            // The delivery row: the same state; delivered from the first
            // accepted or turn_started, never back to 0.
            let r = deliveries::get(&conn, &id);
            if let Some(r) = r {
                ever_delivered |= matches!(c.state, DeliveryState::Accepted | DeliveryState::TurnStarted);
                // A command failed before it was ever sent or taken:
                // failed_unsent; a turn that started and failed is failed
                // (PaneTurnFailed), delivered stays 1.
                let want = if c.state == DeliveryState::Failed && c.sent_at.is_none() && !ever_delivered { "failed_unsent" } else { commands::delivery_row_state(c.state) };
                if r.state.as_deref() != Some(want) {
                    fail(&format!("the delivery row says {:?}, the command {}", r.state, c.state));
                }
                if r.delivered != ever_delivered {
                    fail(&format!("delivered {} after {}", r.delivered, c.state));
                }
            }
            // A body: while the daemon or the pane holds it, or kept for a
            // raw refusal / a fallback source's early failure only.
            if c.has_body && commands::is_terminal(c.state) && commands::kept_text(&conn, sid, q.seq).unwrap().is_none() {
                fail("a terminal row kept a body that is not a kept text");
            }
        }
    }
    for s in ["queued", "starting", "waiting_in_turn", "accepted", "turn_started", "refused", "failed"] {
        assert!(seen_states.contains(s), "the generator never reached {s}: {seen_states:?}");
    }
    drop(conn);
    let _ = std::fs::remove_file(&path);
}

/// The two moves that let a row go back if their `WHERE state IN (…)` were
/// dropped are both refused in the SQL, which the property test leans on.
#[test]
fn a_disallowed_move_writes_nothing_not_even_the_body_or_the_mark() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-w", 3);
    commands::queue_in(&conn, "s-w", &deliver("m_where00001", "x"), NOW).unwrap();
    sent(&conn, "s-w");
    commands::record_ack(&conn, "s-w", 1, &AckResult::WaitingInTurn, NOW).unwrap();
    commands::mark_told(&conn, "s-w", 1, DeliveryState::WaitingInTurn).unwrap();
    let before = st(&conn, "s-w", 1);
    for to in [DeliveryState::Queued, DeliveryState::Starting, DeliveryState::WaitingInTurn] {
        let out = commands::settle(&conn, Target::Seq { session_id: "s-w", seq: 1 }, &Move::to(to), NOW + 9).unwrap();
        assert!(matches!(out, Settled::NotAllowed { .. }), "{to}: {out:?}");
    }
    assert_eq!(st(&conn, "s-w", 1), before, "the row is exactly as it was");
}

// ── a message waiting for its turn's end ────────────────────────

fn waiting(conn: &Connection, sid: &str, id: &str, text: &str, at: i64) -> u64 {
    let seq = commands::queue_in(conn, sid, &deliver(id, text), at).unwrap().seq;
    commands::take_unsent(conn, sid, 1, "r1", at).unwrap();
    commands::record_ack(conn, sid, seq, &AckResult::WaitingInTurn, at).unwrap();
    seq
}

fn body_of(conn: &Connection, sid: &str, seq: u64) -> Option<String> {
    conn.query_row("SELECT body FROM pane_commands WHERE session_id = ?1 AND seq = ?2", params![sid, seq as i64], |r| r.get(0))
        .unwrap()
}

/// A waiting message keeps its text, redacted, past a day and until it
/// settles; accepted, the text is purged. A raw refusal of it keeps the
/// redaction count it already had.
#[test]
fn a_waiting_message_keeps_its_redacted_text_until_it_settles_then_it_is_purged() {
    install_redactor();
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-wt", 3);
    let text = format!("ship it with {KEY}");
    let a = waiting(&conn, "s-wt", "m_wait000001", &text, NOW);
    let b = waiting(&conn, "s-wt", "m_wait000002", &text, NOW);
    for seq in [a, b] {
        let body = body_of(&conn, "s-wt", seq).expect("kept while owed");
        assert!(!body.contains(KEY) && body.contains("[k2v:TEST_KEY]"), "redacted: {body}");
    }
    // Past a day (and six): still owed, still kept, nothing failed.
    let swept = commands::sweep(&conn, NOW + 6 * 24 * HOUR).unwrap();
    assert!(swept.failed.is_empty());
    assert!(body_of(&conn, "s-wt", a).is_some(), "no 24 h clearing for a waiting message");
    // It settles: accepted, and the text is purged.
    commands::record_ack(&conn, "s-wt", a, &AckResult::Accepted { turn_id: Some("t".into()) }, NOW + 1).unwrap();
    assert!(body_of(&conn, "s-wt", a).is_none(), "purged at acceptance");
    // The raw CLI opens and refuses the other: its kept text carries the
    // count from when it began to wait.
    commands::record_ack(&conn, "s-wt", b, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW + 2).unwrap();
    let k = commands::kept_text(&conn, "s-wt", b).unwrap().expect("kept for the typed fallback");
    assert_eq!((k.text.as_str(), k.redacted), ("ship it with [k2v:TEST_KEY]", 1));
}

/// Its session ends first: it fails (through the settle function, untold,
/// so the late-failure function tells its sender) and its text is purged.
#[test]
fn a_waiting_message_whose_session_ends_fails_to_its_sender_and_is_purged() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-wd", 3);
    delivery_row(&conn, "m_waitdead01");
    let seq = waiting(&conn, "s-wd", "m_waitdead01", "owed text", NOW);
    assert!(sessions::mark_dead(&conn, "s-wd", sessions::reason::PTY_EXITED, NOW + 1).unwrap());
    let c = st(&conn, "s-wd", seq);
    assert_eq!((c.state, c.error_kind.as_deref(), c.sinks_told), (DeliveryState::Failed, Some(commands::PROCESS_EXITED), false));
    assert!(body_of(&conn, "s-wd", seq).is_none(), "purged");
    assert_eq!(row_state(&conn, "m_waitdead01"), Some("failed".to_owned()));
}

/// Past the 7-day ceiling: it fails with `turn_never_ended`, visibly
/// (returned for the sinks, untold), and its text is purged.
#[test]
fn a_waiting_message_past_seven_days_fails_with_turn_never_ended_and_is_purged() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-w7", 3);
    delivery_row(&conn, "m_wait7day01");
    let seq = waiting(&conn, "s-w7", "m_wait7day01", "owed text", NOW);
    let early = commands::sweep(&conn, NOW + commands::WAITING_MAX_AGE_MS - 1).unwrap();
    assert!(early.failed.is_empty(), "not yet");
    let swept = commands::sweep(&conn, NOW + commands::WAITING_MAX_AGE_MS + 1).unwrap();
    assert_eq!(swept.failed, vec![("s-w7".to_owned(), seq)]);
    let c = st(&conn, "s-w7", seq);
    assert_eq!(
        (c.state, c.state_reason.as_deref(), c.error_kind.as_deref(), c.sinks_told),
        (DeliveryState::Failed, Some(commands::TURN_NEVER_ENDED), Some(commands::TURN_NEVER_ENDED), false)
    );
    assert!(body_of(&conn, "s-w7", seq).is_none(), "purged");
    assert_eq!(row_state(&conn, "m_wait7day01"), Some("failed".to_owned()));
}

fn row_state(conn: &Connection, id: &str) -> Option<String> {
    deliveries::get(conn, id).and_then(|d| d.state)
}

/// The store's reasons and error kinds, pinned in one list (the daemon's
/// answer codes are pinned beside them in `pane_deliveries::tests`).
#[test]
fn the_stores_reasons_and_error_kinds_are_pinned() {
    assert_eq!(
        [
            commands::PROCESS_EXITED,
            commands::UNREADABLE_ROW,
            commands::HELD_TOO_LONG,
            commands::HELD_TOO_LONG_KIND,
            commands::TURN_NEVER_ENDED,
            commands::TURN_FAILED,
            k5_agent_link::RAW_OPEN_REASON,
            k5_agent_link::SIGN_IN_REASON,
        ],
        [
            "process_exited",
            "unreadable command row",
            "held over 24 hours and never taken by the agent",
            "held_too_long",
            "turn_never_ended",
            "turn_failed",
            "the raw CLI is open",
            "the agent is signing in",
        ]
    );
}

// ── the queueing's facts and typed settles ─────────────────────────────────────────────

/// Typing is at most once. The intent mark is set once; a restart finds it
/// (the boot scan never types it again).
#[test]
fn the_typing_intent_is_set_once_and_survives_a_restart() {
    let (path, conn) = temp_db("typing");
    live(&conn, "s-ty", 3);
    commands::queue_in(&conn, "s-ty", &deliver("m_typing0001", "type me"), NOW).unwrap();
    sent(&conn, "s-ty");
    commands::record_ack(&conn, "s-ty", 1, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW).unwrap();
    assert!(!commands::kept_text(&conn, "s-ty", 1).unwrap().unwrap().typing);
    assert!(commands::mark_typing(&conn, "s-ty", 1).unwrap(), "the intent, before typing");
    assert!(!commands::mark_typing(&conn, "s-ty", 1).unwrap(), "never twice");
    drop(conn);
    // The crash between intent and done: the mark is still there.
    let conn = Connection::open(&path).unwrap();
    let k = commands::kept_text(&conn, "s-ty", 1).unwrap().expect("kept");
    assert!(k.typing, "the boot scan sees an interrupted typing");
    assert_eq!(k.text, "type me", "the text is unchanged by the mark");
    drop(conn);
    let _ = std::fs::remove_file(&path);
}

/// The workspace and the sender's type are stored at the
/// queueing and carried into the kept text, so a late failure needs no
/// live session.
#[test]
fn the_queueing_facts_reach_the_kept_text() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-qf", 3);
    let ci = Origin::Ci.new_id();
    let facts = commands::QueueFacts { workspace: Some("/w/alice".into()), untrusted: true, sidecar: Some("alice/scientist".into()), typed_form: None };
    commands::queue_in_for(&conn, "s-qf", &deliver(&ci, "a note"), &facts, NOW).unwrap();
    let served = commands::take_unsent(&conn, "s-qf", 1, "r1", NOW).unwrap();
    assert_eq!(served[0].body, deliver(&ci, "a note"), "the pane never sees the facts");
    sessions::mark_dead(&conn, "s-qf", sessions::reason::PTY_EXITED, NOW).unwrap();
    let k = commands::kept_text(&conn, "s-qf", 1).unwrap().expect("kept for its fallback");
    assert_eq!((k.workspace.as_deref(), k.untrusted, k.sidecar.as_deref()), (Some("/w/alice"), true, Some("alice/scientist")));
}

/// S4b: a heartbeat's whole body goes to the pane with its
/// pointer as the typed form. A raw refusal keeps (and so the typed
/// fallback types) the pointer, never the body; the pane is served the
/// body alone.
#[test]
fn a_raw_refusal_keeps_the_typed_form_never_the_whole_body() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-tf", 3);
    let body = format!("STEP 0: the head of the wake instructions.\n{}", "x".repeat(20 * 1024));
    let pointer = "K2 heartbeat `daily` fired. Read your wake instructions at `/w/WAKEUP.md`.";
    let id = Origin::heartbeat_occurrence_id("p-1", "daily", "2026-11-25T10:00:00+00:00");
    let facts = commands::QueueFacts { typed_form: Some(pointer.into()), ..Default::default() };
    commands::queue_in_for(&conn, "s-tf", &deliver(&id, &body), &facts, NOW).unwrap();
    let served = commands::take_unsent(&conn, "s-tf", 1, "r1", NOW).unwrap();
    assert_eq!(served[0].body, deliver(&id, &body), "the pane gets the whole body, and never the typed form");
    commands::record_ack(&conn, "s-tf", 1, &AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }, NOW + 1).unwrap();
    let k = commands::kept_text(&conn, "s-tf", 1).unwrap().expect("kept for the typed fallback");
    assert_eq!(k.why, commands::KeptWhy::RawRefused);
    assert_eq!(k.text, pointer, "the pointer is what the raw CLI gets");
    assert!(!k.text.contains("STEP 0"), "never the body");
}

/// A delivered row never goes back to 0 through the typed form, and a later
/// command for a delivered id doesn't overwrite it.
#[test]
fn a_delivered_row_is_kept_by_the_typed_form_and_by_a_later_command() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-g1", 3);
    live(&conn, "s-g2", 3);
    delivery_row(&conn, "m_guard00001");
    commands::queue_in(&conn, "s-g1", &deliver("m_guard00001", "x"), NOW).unwrap();
    sent(&conn, "s-g1");
    commands::record_ack(&conn, "s-g1", 1, &AckResult::Accepted { turn_id: None }, NOW).unwrap();
    commands::record_turn_failed(&conn, "s-g1", Some("m_guard00001"), "t", None, NOW).unwrap();
    assert_eq!((row(&conn, "m_guard00001").state.as_deref(), row(&conn, "m_guard00001").delivered), (Some("failed"), true));
    let back = commands::HandBack { to: Some(deliveries::State::Failed), ..Default::default() };
    assert!(commands::hand_back(&conn, "m_guard00001", Some(("s-g1", 1)), &back).is_err());
    assert!(row(&conn, "m_guard00001").delivered, "never back to 0");
    // A later command for a delivered id is refused at the queueing,
    // and the command's INSERT rolls back with it.
    let again = commands::queue_in(&conn, "s-g2", &deliver("m_guard00001", "x"), NOW + 1);
    assert!(matches!(again, Err(commands::EnqueueError::NotAllowed(_))), "{again:?}");
    assert!(commands::get(&conn, "s-g2", 1).unwrap().is_none(), "nothing queued");
    assert_eq!((row(&conn, "m_guard00001").state.as_deref(), row(&conn, "m_guard00001").delivered), (Some("failed"), true));
}

/// The property across a takeover: generated acks on a command the old
/// run held, then a promotion: nothing is left unserved, nothing moves
/// back, and what the old run held ends failed.
#[test]
fn the_property_holds_across_a_takeover() {
    for seed in 1..=300u64 {
        let g = crate::db::scoped_for_test();
        let db = g.handle();
        let conn = db.lock();
        let mut gen = Gen(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let sid = "s-ptk";
        let claim = sessions::mint_claim_in(&conn, sid, NOW).unwrap();
        sessions::record_pty_in(&conn, sid, crate::agent_hooks::owner::ProcKey { pid: 900, start_time: 1 }, NOW).unwrap();
        sessions::redeem(&conn, sid, Some(claim.as_str()), &"a".repeat(64), &k5_agent_link::PaneRunId::new("r-old").unwrap(), 3, NOW).unwrap();
        conn.execute("UPDATE pane_sessions SET agent_ready_at = ?2 WHERE session_id = ?1", params![sid, NOW]).unwrap();
        let q = commands::queue_in(&conn, sid, &deliver("m_ptk0000001", "x"), NOW).unwrap();
        for _ in 0..gen.below(4) {
            match gen.below(3) {
                0 => {
                    commands::take_unsent(&conn, sid, 1, "r-old", NOW).unwrap();
                }
                1 => {
                    let _ = commands::record_ack(&conn, sid, q.seq, &AckResult::WaitingInTurn, NOW);
                }
                _ => {
                    let _ = commands::record_ack(&conn, sid, q.seq, &AckResult::Accepted { turn_id: None }, NOW);
                }
            }
        }
        let before = st(&conn, sid, q.seq);
        let claim = sessions::mint_claim_in(&conn, sid, NOW + 1).unwrap();
        sessions::record_pty_in(&conn, sid, crate::agent_hooks::owner::ProcKey { pid: 901, start_time: 2 }, NOW + 1).unwrap();
        sessions::redeem_hello(&conn, sid, sessions::Role::Next, Some(claim.as_str()), &"b".repeat(64), &k5_agent_link::PaneRunId::new("r-new").unwrap(), 3, NOW + 2).unwrap();
        sessions::promote_next(&conn, sid, NOW + 3).unwrap().expect("promoted");
        let after = st(&conn, sid, q.seq);
        assert!(rank(after.state) >= rank(before.state), "seed {seed}: moved back {} -> {}", before.state, after.state);
        let unserved = matches!(after.state, DeliveryState::Queued | DeliveryState::Starting)
            && after.sent_at.is_some()
            && after.sent_run_id.as_deref() == Some("r-old");
        assert!(!unserved, "seed {seed}: sent to the old run and never served again");
        assert_ne!(after.state, DeliveryState::WaitingInTurn, "seed {seed}: held by a run that is gone");
        if after.state != before.state {
            assert!(!after.sinks_told, "seed {seed}: its sender is told");
        }
    }
}

// ── the settle table's retry and hand-back (tests C and D) ───────────

/// Test C (K2-1): a command that failed before it was sent leaves the row
/// `failed_unsent`; the same delivery queued on another session is taken
/// and accepted (delivered 1), or finished by the call's typed outcome. A
/// command that was sent and then failed is terminal: both are refused.
#[test]
fn c_a_delivery_that_failed_unsent_may_be_tried_again_and_a_sent_failure_may_not() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-c1", 3);
    live(&conn, "s-c2", 3);
    let fail = Move::to(DeliveryState::Failed).reason("the pane ended");
    // Never sent: failed_unsent, still the pane's.
    delivery_row(&conn, "m_retry00001");
    commands::queue_in(&conn, "s-c1", &deliver("m_retry00001", "x"), NOW).unwrap();
    commands::settle(&conn, Target::Seq { session_id: "s-c1", seq: 1 }, &fail, NOW).unwrap();
    assert_eq!((row(&conn, "m_retry00001").state.as_deref(), row(&conn, "m_retry00001").delivered), (Some("failed_unsent"), false));
    // The same id on s-c2: queued, accepted, delivered.
    let q = commands::queue_in(&conn, "s-c2", &deliver("m_retry00001", "x"), NOW + 1).unwrap();
    assert_eq!(row(&conn, "m_retry00001").state.as_deref(), Some("held_in_pane"));
    commands::take_unsent(&conn, "s-c2", 1, "r2", NOW + 1).unwrap();
    commands::record_ack(&conn, "s-c2", q.seq, &AckResult::Accepted { turn_id: None }, NOW + 2).unwrap();
    assert_eq!((row(&conn, "m_retry00001").state.as_deref(), row(&conn, "m_retry00001").delivered), (Some("accepted"), true));
    // The older command's late word never speaks for it.
    assert_eq!(row(&conn, "m_retry00001").state.as_deref(), Some("accepted"));

    // Variant: the call types it after the pane failed unsent.
    delivery_row(&conn, "m_retry00002");
    let q = commands::queue_in(&conn, "s-c1", &deliver("m_retry00002", "x"), NOW).unwrap();
    commands::settle(&conn, Target::Seq { session_id: "s-c1", seq: q.seq }, &fail, NOW).unwrap();
    let typed = deliveries::Outcome { delivered: true, ..Default::default() };
    deliveries::finish(&conn, "m_retry00002", deliveries::rule::Writer::TypedFinish, &typed).unwrap();
    let r = row(&conn, "m_retry00002");
    assert_eq!((r.state.as_deref(), r.delivered), (Some("typed_in"), true));
    assert!(!deliveries::pane_owned(&conn, "m_retry00002"));

    // Sent, then failed: terminal.
    delivery_row(&conn, "m_retry00003");
    let q = commands::queue_in(&conn, "s-c1", &deliver("m_retry00003", "x"), NOW).unwrap();
    commands::take_unsent(&conn, "s-c1", 1, "r1", NOW).unwrap();
    commands::record_ack(&conn, "s-c1", q.seq, &AckResult::Failed { reason: "the agent errored".into(), error_kind: None }, NOW).unwrap();
    assert_eq!(row(&conn, "m_retry00003").state.as_deref(), Some("failed"));
    assert!(matches!(commands::queue_in(&conn, "s-c2", &deliver("m_retry00003", "x"), NOW + 1), Err(commands::EnqueueError::NotAllowed(_))));
    assert!(deliveries::finish(&conn, "m_retry00003", deliveries::rule::Writer::TypedFinish, &typed).is_err());
    assert_eq!((row(&conn, "m_retry00003").state.as_deref(), row(&conn, "m_retry00003").delivered), (Some("failed"), false));
}

/// A raw refusal's text typed at a prompt is handed back to the typed path
/// as held (with its session and attempts), and the hold's release then
/// finishes it `typed_in`, delivered. A stale command's hand-back is
/// refused once a newer command was queued for the delivery.
#[test]
fn d_a_raw_refusal_typed_at_a_prompt_is_handed_back_held_and_released_typed() {
    let g = crate::db::scoped_for_test();
    let db = g.handle();
    let conn = db.lock();
    live(&conn, "s-d1", 3);
    live(&conn, "s-d2", 3);
    let raw = |id: &str, sid: &str| {
        delivery_row(&conn, id);
        let q = commands::queue_in(&conn, sid, &deliver(id, "x"), NOW).unwrap();
        commands::take_unsent(&conn, sid, 1, "r1", NOW).unwrap();
        commands::record_ack(&conn, sid, q.seq, &AckResult::Refused { reason: RAW.into(), error_kind: None }, NOW).unwrap();
        assert_eq!(row(&conn, id).reason.as_deref(), Some(RAW), "a kept raw refusal");
        q.seq
    };
    let seq = raw("m_handd00001", "s-d1");
    assert!(commands::mark_typing(&conn, "s-d1", seq).unwrap());
    let held = commands::HandBack {
        to: Some(deliveries::State::HeldAtPrompt),
        attempts: Some(1),
        target_session_id: Some("sess-typed"),
        reason: Some(crate::msg_hold::HELD_AT_PROMPT),
        ..Default::default()
    };
    commands::hand_back(&conn, "m_handd00001", None, &held).unwrap();
    let r = row(&conn, "m_handd00001");
    assert_eq!((r.state.as_deref(), r.delivered, r.target_session_id.as_deref(), r.finished_at_ms), (Some("held_at_prompt"), false, Some("sess-typed"), None));
    assert!(!deliveries::pane_owned(&conn, "m_handd00001"));
    // The Enter goes in: the release.
    let release = deliveries::Outcome {
        delivered: true,
        state: Some(deliveries::State::TypedIn),
        attempts: Some(1),
        target_session_id: Some("sess-typed".into()),
        ..Default::default()
    };
    deliveries::finish(&conn, "m_handd00001", deliveries::rule::Writer::ReleaseTyped, &release).unwrap();
    let r = row(&conn, "m_handd00001");
    assert_eq!((r.state.as_deref(), r.delivered, r.target_session_id.as_deref()), (Some("typed_in"), true, Some("sess-typed")));
    assert!(r.finished_at_ms.is_some());

    // Stale: the raw CLI closed and the text went back in as a newer
    // command; the old typing's hand-back is refused.
    let old = raw("m_handd00002", "s-d1");
    let newer = commands::queue_in(&conn, "s-d2", &deliver("m_handd00002", "x"), NOW + 1).unwrap();
    assert_eq!(row(&conn, "m_handd00002").state.as_deref(), Some("held_in_pane"));
    let typed = commands::HandBack { to: Some(deliveries::State::TypedIn), ..Default::default() };
    assert!(commands::hand_back(&conn, "m_handd00002", Some(("s-d1", old)), &typed).is_err());
    assert_eq!(row(&conn, "m_handd00002").state.as_deref(), Some("held_in_pane"));
    let _ = newer;
}
