//! The S5a sink (§6.2): an agent pane's events out to the activity row, the
//! Thread strip and the usage ledger. This is the pane's adapter: each
//! event is mapped to the source-neutral report of `crate::turn_activity`,
//! which does the rest.
//!
//! - **The row.** Each event becomes `Evidence::Protocol` on the session's
//!   activity row, on the daemon's receipt clock. The row was made a
//!   protocol row at registration, from the store, so its hooks,
//!   transcript, title, keys and screen are muted
//!   (`k2_core::activity::protocol`). The pane's death ends its lead.
//! - **The strip.** The same events reach the Thread strip
//!   (`thread_activity::protocol`) after the row took them: a turn binds
//!   to its Thread line by delivery id (or by the ack of a line steered
//!   into the running turn), its steps come from its items, and a stalled
//!   link shows on the owner's frames.
//! - **Usage per turn.** A `turn_ended` that carries usage lands one
//!   ledger row (idempotent), except for a harness the ledger's scan
//!   already reads. The ACP adapter reports none.
//!
//! - **A hand-over or lost events**. A new run taking over ends the old
//!   run's open turn and wait at once, end unknown; after a gap, a turn the
//!   pane's snapshot does not re-declare is lost at the resync grace
//!   (`k2_core::activity::protocol::RESYNC_GRACE_MS`).
//!
//! **A re-hello's snapshot resets the silence clock.** After every hello
//! the pane re-sends its session, the turn in flight and its items as whole
//! objects. Each is a new event to this sink, so it is fresh evidence: a row
//! (and S5b's "possibly stuck" note) that had gone quiet counts its silence
//! again from the re-hello, and the note can come at most one window late.
//! Telling a replay apart needs a mark in the contract; S6a's trace must
//! tell them apart anyway, so it is revisited there. The turn-id dedupe
//! keeps the replay from starting a new turn.
//!
//! Like every sink (`pane_link::sink`'s rules): idempotent by turn id and
//! item id, nothing logged with a body, and only row writes here: the strip
//! and the ledger take their own locks.

use k2_core::activity::protocol::{self, ProtocolOutcome, ProtocolSignal};
use k2_core::activity::Evidence;
use k5_agent_link::{AckRequest, AckResult, Gap, Numbered};
use k5_agent_proto::{Event, ItemBody, ItemStatus, TurnOutcome};

use crate::pane_link::sink::{HandOverInfo, PaneEventSink, PaneSessionRef};
use crate::turn_activity::{self, Delivery, Step, TurnUsage};

#[cfg(test)]
mod tests;

/// The activity sink.
pub struct Sink;

/// One pane event as the row reads it.
pub fn signal_of(event: &Event) -> ProtocolSignal<'_> {
    match event {
        Event::TurnStarted(t) => ProtocolSignal::TurnStarted { turn_id: &t.turn_id },
        Event::TurnEnded(t) => ProtocolSignal::TurnEnded { turn_id: &t.turn_id, outcome: outcome_of(t.outcome) },
        Event::Item(i) => match &i.item.body {
            ItemBody::ToolCall(c) => ProtocolSignal::Tool {
                id: &i.item.id,
                tool: &c.tool,
                command: protocol::is_command(&c.tool),
                in_progress: i.item.status == ItemStatus::InProgress,
            },
            _ => ProtocolSignal::Other,
        },
        // Only a true stop waits on a person: a pane session never asks
        // before acting (an asking launch keeps typed keys), so
        // any other request is answered by the pane at once and is no
        // wait (no "needs you" flash). A question answered in words has no
        // options.
        Event::ApprovalAsked(a) if a.true_stop => ProtocolSignal::Waiting { question: a.options.is_empty() },
        Event::ApprovalClosed(_) => ProtocolSignal::WaitingClosed,
        _ => ProtocolSignal::Other,
    }
}

fn outcome_of(o: TurnOutcome) -> ProtocolOutcome {
    match o {
        TurnOutcome::Ok => ProtocolOutcome::Ok,
        TurnOutcome::Failed => ProtocolOutcome::Failed,
        TurnOutcome::Interrupted => ProtocolOutcome::Interrupted,
        TurnOutcome::Refused => ProtocolOutcome::Refused,
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// One pane event as the Thread strip reads it.
pub fn step_of(event: &Event) -> Step<'_> {
    match event {
        Event::TurnStarted(t) => Step::TurnStarted { turn_id: &t.turn_id, delivery_id: t.delivery_id.as_deref() },
        Event::TurnEnded(t) => Step::TurnEnded { turn_id: &t.turn_id, delivery_id: t.delivery_id.as_deref() },
        Event::Item(i) => match &i.item.body {
            ItemBody::ToolCall(c) => Step::Tool {
                id: &i.item.id,
                turn_id: &i.turn_id,
                line: crate::thread_activity::tool_line_of(c),
                in_progress: i.item.status == ItemStatus::InProgress,
            },
            ItemBody::Reasoning(_) if i.item.status == ItemStatus::InProgress => Step::Thinking,
            ItemBody::Reasoning(_) | ItemBody::AgentMessage(_) => Step::Said,
            _ => Step::Item,
        },
        _ => Step::Nothing,
    }
}

/// A `turn_ended`'s usage, in the report's words.
pub fn usage_of(event: &Event) -> Option<TurnUsage> {
    let Event::TurnEnded(t) = event else { return None };
    t.usage.map(|u| TurnUsage {
        input: u.input_tokens,
        output: u.output_tokens,
        cache_read: u.cache_read_tokens,
        cache_write: u.cache_write_tokens,
        reasoning: u.reasoning_tokens,
    })
}

/// One event, at the daemon's `now`: the pane's adapter to the
/// source-neutral report (`crate::turn_activity`): the row, then the
/// strip, then usage.
pub fn apply_event(session_id: &str, event: &Event, now: i64) {
    turn_activity::report(session_id, signal_of(event), &step_of(event), usage_of(event), now);
}

impl PaneEventSink for Sink {
    fn name(&self) -> &'static str {
        "activity"
    }

    fn on_event(&self, session: &PaneSessionRef<'_>, event: &Numbered<Event>) {
        apply_event(session.session_id, &event.body, now_ms());
    }

    fn on_ack(&self, session: &PaneSessionRef<'_>, ack: &AckRequest) {
        // The agent took a line into a turn: a steer names the turn already
        // running, and no `turn_started` will carry its id.
        if let (Some(id), AckResult::Accepted { turn_id }) = (ack.delivery_id.as_deref(), &ack.result) {
            turn_activity::delivery(session.session_id, id, Delivery::Took { turn_id: turn_id.as_deref() }, now_ms());
        }
    }

    fn on_gap(&self, session: &PaneSessionRef<'_>, _seq: u64, _gap: &Gap) {
        // Lost events: the pane re-reads its session and
        // re-sends what is open; a turn it doesn't re-declare is lost at the
        // resync grace, never left working for the silence window.
        turn_activity::report(session.session_id, ProtocolSignal::Resync, &Step::Nothing, None, now_ms());
    }

    fn on_hand_over(&self, session: &PaneSessionRef<'_>, _hand: &HandOverInfo) {
        // A new run took over: the old run can't end its turn or its wait,
        // so both are over now, their end unknown. The new run's own events
        // come after this (`pane_link::routes`).
        turn_activity::report(session.session_id, ProtocolSignal::Lost, &Step::Lost, None, now_ms());
        // The run now current speaks: no stalled line.
        crate::thread_activity::link_stalled(session.session_id, None);
    }

    fn on_hello(&self, session: &PaneSessionRef<'_>, hello: &crate::pane_link::sink::HelloInfo) {
        // A hello (a retry, after a restart): the link speaks again, so no
        // stalled line. A takeover's new run is not the run
        // that stalled: its line stands until the hand-over (or, if the
        // takeover is cancelled, until the current run speaks).
        if !hello.taking_over {
            crate::thread_activity::link_stalled(session.session_id, None);
        }
    }

    fn on_pane_dead(&self, session: &PaneSessionRef<'_>, reason: &str) {
        let ev = if reason == k2_core::pane::sessions::reason::PTY_EXITED { Evidence::PtyExited } else { Evidence::OwnerReleased };
        crate::activity_store::apply_at(session.session_id, ev, now_ms());
        crate::thread_activity::link_stalled(session.session_id, None);
    }

    fn on_stalled(&self, session: &PaneSessionRef<'_>) {
        // "Since" is when the link went quiet: its last poll, not when the
        // watchdog noticed.
        let now = now_ms();
        // A busy store answers "now" rather than panic in a sink.
        let last_poll = k2_core::db::try_shared().and_then(|db| {
            let conn = db.lock();
            k2_core::pane::sessions::get(&conn, session.session_id).ok().flatten().and_then(|r| r.last_poll_at_ms)
        });
        crate::thread_activity::link_stalled(session.session_id, Some(last_poll.map_or(now, |p| p.min(now))));
    }

    fn on_resumed(&self, session: &PaneSessionRef<'_>) {
        crate::thread_activity::link_stalled(session.session_id, None);
    }
}
