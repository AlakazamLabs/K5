//! The S5a sink (§6.2): an agent pane's events out to the activity row, the
//! Thread strip and the usage ledger.
//!
//! - **The row.** Each event becomes `Evidence::Protocol` on the session's
//!   activity row, on the daemon's receipt clock. The row was made a
//!   protocol row at registration, from the store, so its hooks,
//!   transcript, title, keys and screen are muted
//!   (`k2_core::activity::protocol`). The pane's death ends its lead.
//! - **The strip.** The same events reach the Thread strip
//!   (`thread_activity::protocol`) after the row took them: a turn binds
//!   to its Thread line by delivery id, its steps come from its items, and
//!   a stalled link shows on the owner's frames.
//! - **Usage per turn.** A `turn_ended` that carries usage lands one
//!   ledger row (idempotent), except for a harness the ledger's scan
//!   already reads. The ACP adapter reports none.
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
use k2_core::log_debug;
use k5_agent_link::Numbered;
use k5_agent_proto::{Event, ItemBody, ItemStatus, TurnOutcome};

use crate::pane_link::sink::{PaneEventSink, PaneSessionRef};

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

/// One event, at the daemon's `now`: the row, then the strip, then usage.
pub fn apply_event(session_id: &str, event: &Event, now: i64) {
    if matches!(event, Event::TurnStarted(_)) {
        // The setting is read again once a turn, so a changed window
        // reaches a running session.
        crate::activity_store::set_silence_window(session_id, k2_core::app_settings::load().pane_silence_window_ms());
    }
    crate::activity_store::apply_at(session_id, Evidence::Protocol(signal_of(event)), now);
    crate::thread_activity::on_protocol(session_id, event, now);
    if let Event::TurnEnded(t) = event {
        if let Some(u) = t.usage {
            record_usage(session_id, &t.turn_id, &u, now);
        }
    }
}

/// Usage per turn: one ledger row, skipped for a harness the scan
/// reads. Never fails the event.
fn record_usage(session_id: &str, turn_id: &str, u: &k5_agent_proto::Usage, now: i64) {
    let (harness, vendor, model) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::pane::sessions::get(&conn, session_id).ok().flatten() {
            Some(r) => {
                let model = r.launch_spec().and_then(Result::ok).and_then(|s| s.model);
                (r.harness.unwrap_or_default(), r.vendor_session_id.unwrap_or_default(), model.unwrap_or_default())
            }
            None => return,
        }
    };
    let workspace = crate::activity_store::with_row(session_id, |r| r.facts.workspace_path.clone()).flatten().unwrap_or_default();
    let usage = k2_core::token_usage::PaneTurnUsage {
        workspace,
        harness,
        model,
        k2_session: session_id.to_string(),
        vendor_session: vendor,
        turn_id: turn_id.to_string(),
        input: u.input_tokens,
        output: u.output_tokens,
        cache_read: u.cache_read_tokens,
        cache_write: u.cache_write_tokens,
        reasoning: u.reasoning_tokens,
        at_ms: now,
    };
    match k2_core::token_usage::record_pane_turn_host(&usage) {
        Ok(true) => log_debug!("[pane-activity] session={session_id}: usage for turn {turn_id} recorded"),
        Ok(false) => {}
        Err(e) => log_debug!("[pane-activity] session={session_id}: usage for turn {turn_id} not recorded: {e}"),
    }
}

impl PaneEventSink for Sink {
    fn name(&self) -> &'static str {
        "activity"
    }

    fn on_event(&self, session: &PaneSessionRef<'_>, event: &Numbered<Event>) {
        apply_event(session.session_id, &event.body, now_ms());
    }

    fn on_hello(&self, session: &PaneSessionRef<'_>, _hello: &crate::pane_link::sink::HelloInfo) {
        // A hello (a retry, a takeover's new run, after a restart): the
        // link speaks again, so no stalled line.
        crate::thread_activity::link_stalled(session.session_id, None);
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
        let last_poll = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::get(&conn, session.session_id).ok().flatten().and_then(|r| r.last_poll_at_ms)
        };
        crate::thread_activity::link_stalled(session.session_id, Some(last_poll.map_or(now, |p| p.min(now))));
    }

    fn on_resumed(&self, session: &PaneSessionRef<'_>) {
        crate::thread_activity::link_stalled(session.session_id, None);
    }
}
