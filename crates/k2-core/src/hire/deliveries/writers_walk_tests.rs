//! The writers walk: `rule_tests` walks [`update`]; this walks **the real
//! writer functions** the daemon calls (`finish`, `fill`, `hold_at_prompt`,
//! `finish_held`, `fail_held`, `queue_in_for`, `postal_sent`,
//! `postal_landed`, `settle_in`, `hand_back`, `settle_raw_untyped`) over
//! every row a writer could meet (15 state values × reason × delivered ×
//! owner × newest command or not). Each must do exactly what the table says:
//! an allowed move lands in its target with the owner and `delivered` after;
//! anything else leaves the row as it was (and a writer that answers says it
//! refused).
//!
//! The adapters (one per writer) sit in [`adapters`] at the end, apart from
//! the walk.

use super::*;
use rusqlite::params;

const ID: &str = "m_walkreal01";
const NOW: i64 = 1_800_000_000_000;
/// The live session a PaneQueue adapter queues on.
const QSESSION: &str = "s-queue";

fn conn() -> Connection {
    let c = Connection::open_in_memory().expect("memory");
    crate::db::run_migrations(&c).expect("migrate");
    crate::pane::sessions::mint_claim_in(&c, QSESSION, NOW).expect("session");
    c.execute("UPDATE pane_sessions SET state = 'live', contract_version = 3, agent_ready_at = ?2 WHERE session_id = ?1", params![QSESSION, NOW])
        .expect("live");
    c
}

fn states() -> Vec<Option<State>> {
    let mut v = vec![None];
    v.extend(
        [
            Pending, TypedIn, TypedInBusy, Failed, FailedUnsent, SentRemote, QueuedRemote, DeclinedRemote, HeldInPane, WaitingInTurn, Accepted, Refused,
            HeldAtPrompt, Landed,
        ]
        .into_iter()
        .map(Some),
    );
    v
}

#[derive(Debug, Clone)]
pub(super) struct Seed {
    pub facts: Facts,
    /// The writer speaks for the delivery's newest command (else an older one).
    pub newest: bool,
}

fn seeds() -> Vec<Seed> {
    let mut out = Vec::new();
    for state in states() {
        for reason in [None, Some(k5_agent_link::RAW_OPEN_REASON.to_owned()), Some("other".to_owned())] {
            for delivered in [false, true] {
                for owner in [None, Some("typed".to_owned()), Some("pane".to_owned())] {
                    for newest in [true, false] {
                        out.push(Seed { facts: Facts { state, owner: owner.clone(), reason: reason.clone(), delivered }, newest });
                    }
                }
            }
        }
    }
    out
}

/// The row as `s` says, with two commands for it: `(s-old, 1)` older and
/// `(s-new, 2)` newest, both queued and unsent.
fn put(c: &Connection, s: &Seed) {
    c.execute("DELETE FROM msg_deliveries", []).unwrap();
    c.execute("DELETE FROM pane_commands", []).unwrap();
    c.execute(
        "INSERT INTO msg_deliveries (id, via, target, delivered, state, owner, reason) VALUES (?1, 'owner', 't', ?2, ?3, ?4, ?5)",
        params![ID, s.facts.delivered as i64, s.facts.state.map(State::as_str), s.facts.owner, s.facts.reason],
    )
    .unwrap();
    c.execute(
        "INSERT INTO pane_commands (session_id, seq, kind, delivery_id, state, queued_at) VALUES ('s-old', 1, 'deliver', ?1, 'queued', 10), ('s-new', 2, 'deliver', ?1, 'queued', 20)",
        [ID],
    )
    .unwrap();
}

pub(super) fn cmd(s: &Seed) -> (&'static str, u64) {
    if s.newest {
        ("s-new", 2)
    } else {
        ("s-old", 1)
    }
}

fn commands_for(c: &Connection) -> i64 {
    c.query_row("SELECT COUNT(*) FROM pane_commands WHERE delivery_id = ?1", [ID], |r| r.get(0)).unwrap()
}

/// The table's answer. PaneQueue's writer always speaks for the command it
/// queues, which is then the newest.
fn model(writer: Writer, to: State, s: &Seed) -> bool {
    let newest = writer == Writer::PaneQueue || s.newest;
    rules(writer, to).any(|r| r.matches(&s.facts, to, newest))
}

#[test]
fn the_writers_walk_every_real_writer_does_exactly_what_the_table_says() {
    let c = conn();
    let seeds = seeds();
    let mut moves = 0usize;
    let mut refusals = 0usize;
    let mut wrong: Vec<String> = Vec::new();
    for writer in Writer::ALL.into_iter().filter(|w| *w != Writer::Record) {
        for to in targets(writer) {
            for s in &seeds {
                put(&c, s);
                let before_cmds = commands_for(&c);
                let said = adapters::apply(&c, writer, to, s);
                let after = facts(&c, ID).unwrap().expect("row");
                let case = format!("{writer:?} -> {} from {s:?}", to.as_str());
                if model(writer, to, s) {
                    moves += 1;
                    let owner_want = owner_after(writer, to).unwrap();
                    let ok = matches!(said, None | Some(Ok(())))
                        && after.state == Some(to)
                        && Owner::of(after.owner.as_deref()) == owner_want
                        && after.delivered == (s.facts.delivered || delivers(to));
                    if !ok {
                        wrong.push(format!("{case}: allowed; said {said:?}, row now {after:?}"));
                    }
                } else {
                    refusals += 1;
                    let ok = !matches!(said, Some(Ok(()))) && after == s.facts && (writer != Writer::PaneQueue || commands_for(&c) == before_cmds);
                    if !ok {
                        wrong.push(format!("{case}: refused by the table; said {said:?}, row now {after:?}, commands {} -> {}", before_cmds, commands_for(&c)));
                    }
                }
                // `delivered` never goes back, whatever the table said.
                if s.facts.delivered && !after.delivered {
                    wrong.push(format!("{case}: delivered went back to 0"));
                }
                if !s.facts.delivered && after.delivered && !delivers(to) {
                    wrong.push(format!("{case}: delivered without a delivering state"));
                }
                // No writer leaves a NULL state on a row that had one.
                if s.facts.state.is_some() && after.state.is_none() {
                    wrong.push(format!("{case}: a NULL state"));
                }
            }
        }
    }
    let n = wrong.len();
    wrong.truncate(40);
    assert!(n == 0, "{n} moves the table doesn't make (first 40):\n{}", wrong.join("\n"));
    assert!(moves > 0 && refusals > moves, "walked {moves} moves and {refusals} refusals");
}

/// Record (the INSERT): never a NULL state (none given is `pending`), owner
/// typed, and `delivered` only with a state that delivers.
#[test]
fn the_writers_walk_record_starts_a_row_as_the_table_says() {
    let c = conn();
    let mut starts: Vec<Option<State>> = vec![None];
    starts.extend(RECORD_STATES.iter().copied().map(Some));
    for (i, start) in starts.into_iter().enumerate() {
        for delivered in [false, true] {
            let id = format!("m_walkrec{i:02}{}", delivered as u8);
            let d = super::super::Delivery {
                id: id.clone(),
                via: "passport".into(),
                target: "t".into(),
                delivered,
                state: start.map(|s| s.as_str().to_owned()),
                ..Default::default()
            };
            super::super::record(&c, &d).unwrap_or_else(|e| panic!("{start:?}: {e}"));
            let f = facts(&c, &id).unwrap().expect("row");
            let want = start.unwrap_or(Pending);
            assert_eq!(f.state, Some(want), "{start:?}");
            assert_eq!(Owner::of(f.owner.as_deref()), Owner::Typed, "{start:?}");
            assert_eq!(f.delivered, delivered && delivers(want), "{start:?} delivered {delivered}");
        }
    }
}

/// The real writers, one per [`Writer`]. `Some(result)` when the function
/// answers for the row; `None` when it doesn't (the settle function answers
/// for the command, and only logs a row it couldn't move).
mod adapters {
    use super::super::super::{self as d, Outcome};
    use super::super::*;
    use super::{cmd, Seed, ID, NOW, QSESSION};
    use crate::pane::commands::{self, Move, Target};
    use k5_agent_link::{Command, DeliverySource, DeliveryState};

    fn outcome(to: State) -> Outcome {
        Outcome { delivered: delivers(to), state: Some(to), attempts: Some(1), target_session_id: Some("sess-walk".into()), ..Default::default() }
    }

    fn said<E: std::fmt::Display>(r: Result<(), E>) -> Option<Result<(), String>> {
        Some(r.map_err(|e| e.to_string()))
    }

    /// The settle function on command `cmd(s)`, set up so its delivery row
    /// moves to `to` through `writer` (PaneSettle from a queued command;
    /// PaneTurnFailed from an accepted one; sent unless the target is
    /// `failed_unsent`).
    fn settle(c: &Connection, writer: Writer, to: State, s: &Seed) -> Option<Result<(), String>> {
        let (sid, seq) = cmd(s);
        let sent = to != FailedUnsent;
        let cmd_state = if writer == Writer::PaneTurnFailed { "accepted" } else { "queued" };
        c.execute(
            "UPDATE pane_commands SET state = ?3, sent_at = CASE WHEN ?4 = 1 THEN 1 ELSE NULL END WHERE session_id = ?1 AND seq = ?2",
            rusqlite::params![sid, seq as i64, cmd_state, sent as i64],
        )
        .unwrap();
        let mut mv = match to {
            WaitingInTurn => Move::to(DeliveryState::WaitingInTurn),
            Accepted => Move::to(DeliveryState::Accepted),
            Refused => Move::to(DeliveryState::Refused).reason("the agent said no"),
            Failed | FailedUnsent => Move::to(DeliveryState::Failed).reason("the pane ended"),
            other => panic!("no settle to {other:?}"),
        };
        mv.failed_turn = writer == Writer::PaneTurnFailed;
        let r = commands::settle_in(c, Target::Seq { session_id: sid, seq }, &mv, NOW).expect("settle_in");
        assert!(matches!(r, commands::Settled::Moved { .. }), "the command itself moves: {r:?}");
        None
    }

    pub(super) fn apply(c: &Connection, writer: Writer, to: State, s: &Seed) -> Option<Result<(), String>> {
        let (sid, seq) = cmd(s);
        match writer {
            Writer::Record => unreachable!("Record is walked on its own"),
            Writer::TypedFinish => said(d::finish(c, ID, Writer::TypedFinish, &outcome(to))),
            Writer::FinishFill => said(d::fill(c, ID, &outcome(to))),
            Writer::Hold => said(d::hold_at_prompt(c, ID, Writer::Hold, Some("sess-walk"), crate::msg_hold::HELD_AT_PROMPT, Some(1))),
            Writer::HoldWhy => said(d::hold_at_prompt(c, ID, Writer::HoldWhy, None, crate::msg_hold::HELD_WHILE_STARTING, None)),
            Writer::ReleaseTyped => said(d::finish(c, ID, Writer::ReleaseTyped, &outcome(to))),
            Writer::GiveUpMoving => said(d::hold_at_prompt(c, ID, Writer::GiveUpMoving, None, crate::msg_hold::MOVING_REASON, None)),
            Writer::FinishHeld => said(d::finish_held(c, ID, "gave up", crate::msg_hold::Landed::Inbox)),
            Writer::BootFailHeld => said(d::fail_held(c, ID, d::RESTARTED_WHILE_HELD)),
            Writer::PaneQueue => {
                let command = Command::Deliver { delivery_id: ID.into(), text: "x".into(), source: DeliverySource::Msg };
                said(commands::queue_in_for(c, QSESSION, &command, &commands::QueueFacts::default(), NOW).map(|_| ()))
            }
            Writer::PostalSent => said(crate::postal::seen::postal_sent(c, ID, "{}", Some(to))),
            Writer::PostalLanded => said(crate::postal::seen::postal_landed(c, ID, "{}", to)),
            Writer::PaneSettle | Writer::PaneTurnFailed => settle(c, writer, to, s),
            Writer::HandBack => {
                let h = commands::HandBack { to: Some(to), attempts: Some(1), target_session_id: Some("sess-walk"), ..Default::default() };
                said(commands::hand_back(c, ID, Some((sid, seq)), &h))
            }
            Writer::RawUntyped => said(commands::settle_raw_untyped(c, ID, (sid, seq), "never typed")),
        }
    }
}
