//! The S4 sink.
//!
//! **What a sink may do.** `on_pane_dead` can run on the spawning thread
//! while a door holds its spawn lock and a wake holds the wake lock;
//! `on_ack` and `on_event` run inline and delay the pane's reply. So every
//! method here only writes rows (through the settle function) and wakes
//! waiters, then hands the command to the [`super::worker`] thread. It
//! never spawns, wakes, calls `deliver_live*`, types into a PTY, posts a
//! Thread notice, writes an inbox item, or takes a spawn, wake or inject
//! lock. Every method is safe to call twice for the same command: a second
//! settle is refused by the forward-only rule, and the worker dedups by the
//! row's `sinks_told` mark.

use k2_core::log_debug;
use k2_core::pane::commands::{self, Settled};
use k5_agent_link::{AckRequest, Numbered};
use k5_agent_proto::{Event, TurnOutcome};

use super::waiter::{self, Key};
use super::worker;
use crate::pane_link::sink::{HandOverInfo, HelloInfo, PaneEventSink, PaneSessionRef};

/// The deliveries sink.
pub struct Sink;

/// Wake whoever waits on command `seq` (by number, and by its stored
/// delivery id), and hand it to the worker.
pub(crate) fn moved(session_id: &str, seq: u64) {
    let delivery_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::get(&conn, session_id, seq).ok().flatten().and_then(|c| c.delivery_id)
    };
    waiter::bump(&Key::Seq { session_id: session_id.to_owned(), seq });
    if let Some(d) = delivery_id {
        waiter::bump(&Key::Delivery { session_id: session_id.to_owned(), delivery_id: d });
    }
    worker::settled(session_id, seq);
}

/// Wake every waiter on the session and hand each command its sinks were
/// never told of to the worker.
fn tell_untold(sid: &str, why: &str) {
    let untold: Vec<u64> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::untold(&conn).unwrap_or_default().into_iter().filter(|c| c.session_id == sid).map(|c| c.seq).collect()
    };
    log_debug!("[pane-deliver] session={sid}: {why}; {} command(s) to settle with their senders", untold.len());
    waiter::bump_session(sid);
    for seq in untold {
        moved(sid, seq);
    }
}

impl PaneEventSink for Sink {
    fn name(&self) -> &'static str {
        "deliveries"
    }

    fn on_ack(&self, session: &PaneSessionRef<'_>, ack: &AckRequest) {
        moved(session.session_id, ack.command_seq);
    }

    fn on_ack_repeated(&self, session: &PaneSessionRef<'_>, seq: u64) {
        // Nothing changed; but a daemon that died between the ack's commit
        // and its sinks left them untold: finish now.
        let untold = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::get(&conn, session.session_id, seq).ok().flatten().is_some_and(|c| !c.sinks_told)
        };
        if untold {
            moved(session.session_id, seq);
        }
    }

    fn on_event(&self, session: &PaneSessionRef<'_>, event: &Numbered<Event>) {
        let sid = session.session_id;
        let now = k2_core::pane::now_ms();
        let settled = match &event.body {
            // The ACP driver emits `turn_started` before it answers the
            // start call, so this can come before the `accepted` ack: it
            // writes `delivered = 1` and the turn id itself.
            Event::TurnStarted(t) => match t.delivery_id.as_deref() {
                Some(d) => {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    commands::record_turn_started(&conn, sid, d, &t.turn_id, now).ok()
                }
                None => None,
            },
            // A turn that ends failed fails its delivery, even after
            // acceptance (`delivered` stays 1).
            Event::TurnEnded(t) if t.outcome == TurnOutcome::Failed => {
                let db = k2_core::db::shared();
                let conn = db.lock();
                commands::record_turn_failed(&conn, sid, t.delivery_id.as_deref(), &t.turn_id, t.stop_reason.as_deref(), now).ok()
            }
            _ => None,
        };
        if let Some(Settled::Moved { seq, to, .. }) = settled {
            log_debug!("[pane-deliver] session={sid}: command {seq} is {to} (event {})", event.seq);
            moved(sid, seq);
        }
    }

    fn on_pane_dead(&self, session: &PaneSessionRef<'_>, reason: &str) {
        // The death already failed every open command through the settle
        // function, with its delivery row, in the death's transaction.
        // Wake each waiter and hand each to its late-failure function.
        // Nothing is re-sent, and nothing is carried to the next pane.
        tell_untold(session.session_id, reason);
    }

    fn on_hello(&self, session: &PaneSessionRef<'_>, hello: &HelloInfo) {
        // A re-mint that was not a takeover failed the last
        // run's sent, never-acked commands in k2-core; the new run's hello
        // is the first moment a sink hears of the session again.
        if hello.first && !hello.taking_over {
            tell_untold(session.session_id, "re-mint");
        }
    }

    fn on_hand_over(&self, session: &PaneSessionRef<'_>, _hand: &HandOverInfo) {
        // The promotion failed what the old run held, in its transaction;
        // tell their senders as a death does.
        tell_untold(session.session_id, "takeover");
    }

    fn on_stalled(&self, session: &PaneSessionRef<'_>) {
        // Nothing fails; a waiting call answers "agent link stalled".
        waiter::bump_session(session.session_id);
    }

    fn on_settled(&self, session: &PaneSessionRef<'_>, seq: u64) {
        moved(session.session_id, seq);
    }
}
