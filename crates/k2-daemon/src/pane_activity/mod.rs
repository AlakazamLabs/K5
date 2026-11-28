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
//! - **The vendor session id (S5b).** A `session` event's id is written
//!   back where K2 resumes from ([`write_back_vendor_id`]).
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
//! again from the re-hello, and the note can come at most one window late:
//! telling a replay apart needs a mark the contract doesn't have. The
//! turn-id dedupe keeps the replay from starting a new turn. The reaper and
//! S5b's "possibly stuck" note don't count it: the link marks a batch that
//! only re-announces, and it moves none of their clocks.
//!
//! Like every sink (`pane_link::sink`'s rules): idempotent by turn id and
//! item id, nothing logged with a body, and only row writes here: the strip
//! and the ledger take their own locks.

use k2_core::activity::protocol::{self, ProtocolOutcome, ProtocolSignal};
use k2_core::activity::Evidence;
use k2_core::log_debug;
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

/// The workspace a pane session belongs to, from the session itself:
/// its map key names it (the canonical key is the project id, a heartbeat
/// lane is `<id>:hb:<name>`, a tab's row names its project), else its
/// folder. A sidecar working in a K2 worktree resolves through its tab row,
/// never by matching the worktree's path.
pub fn project_of_session(conn: &rusqlite::Connection, session_id: &str) -> Option<(String, String)> {
    let id = k2_core::session::SessionId::parse(session_id)?;
    let agent = crate::v2_session_map::agent_name_for_session_id(&id)?;
    let by_key: Option<String> = if let Some((pid, _)) = agent.split_once(":hb:") {
        Some(pid.to_owned())
    } else if k2_core::workspace_session_handles::is_tab_agent_name(&agent) {
        conn.query_row("SELECT project_id FROM workspace_tab_sessions WHERE agent_name = ?1 LIMIT 1", [&agent], |r| r.get(0)).ok()
    } else {
        conn.query_row("SELECT id FROM projects WHERE id = ?1", [&agent], |r| r.get(0)).ok()
    };
    let project = by_key.or_else(|| {
        let session = crate::v2_session_map::lookup_by_session_id(&id)?;
        let cwd = session.cwd.as_ref()?.to_string_lossy().into_owned();
        k2_core::workspace::agent_identity::resolve_project_id(conn, &cwd)
    })?;
    Some((project, agent))
}

/// S5b: the pane's `session` event names the vendor's own
/// session: it is written back where K2 resumes from
/// (`k2_core::pane::write_back`): the pinned chat re-pins and its Thread
/// moves (the move listener tells open Thread clients), a tab is stamped,
/// which is also the tab adoption, since the transcript follower is muted
/// for a pane session. The session's workspace and key are read under the
/// held lock, so a session the map has just moved writes nothing stale.
/// Logs ids only.
///
/// The link runs it (`pane_link::routes`), under the store's lock it holds
/// for the batch, after the run is checked current and before the `session`
/// event is stored; a failure answers the batch 503 with nothing recorded,
/// so the pane sends it again and the write-back runs again. Never from a
/// sink.
pub fn write_back_vendor_id_in(conn: &rusqlite::Connection, session_id: &str, vendor_id: &str) -> Result<(), String> {
    let Some((project_id, agent)) = project_of_session(conn, session_id) else { return Ok(()) };
    match k2_core::pane::write_back::write_back(conn, &project_id, &agent, session_id, vendor_id) {
        Ok(k2_core::pane::write_back::WriteBack::Unchanged) => Ok(()),
        Ok(done) => {
            log_debug!("[pane-activity] session={session_id}: vendor session id written back ({done:?})");
            Ok(())
        }
        Err(e) => {
            log_debug!("[pane-activity] session={session_id}: the vendor session id was not written back: {e}; the batch is not acknowledged and will be sent again");
            Err(e)
        }
    }
}

/// [`write_back_vendor_id_in`] on the shared store (tests).
#[doc(hidden)]
pub fn write_back_vendor_id(session_id: &str, vendor_id: &str) -> Result<(), String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    write_back_vendor_id_in(&conn, session_id, vendor_id)
}

/// The pane reported that the agent can't resume the session its launch
/// named. That pin isn't trusted with no disk read, so the next launch
/// takes the resolver's missing-chat path (its guidance says what to do)
/// rather than failing the same way every time.
pub fn distrust_failed_resume(session_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(row) = k2_core::pane::sessions::get(&conn, session_id).ok().flatten() else { return };
    let resumed = row.launch_spec().and_then(Result::ok).and_then(|s| s.resume_vendor_session_id);
    let Some(vendor) = resumed else { return };
    let harness = row.harness.clone().unwrap_or_default();
    // From the store alone: the pane may have exited, and its
    // session left the map, before this event was handled.
    match k2_core::pane::write_back::distrust_pin(&conn, &vendor, &harness) {
        Ok(true) => log_debug!("[pane-activity] session={session_id}: its resume failed; the pin is no longer resumed blind"),
        Ok(false) => {}
        Err(e) => log_debug!("[pane-activity] session={session_id}: could not clear the pin's mark: {e}"),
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
    // A `session` event's vendor id is written back by the link itself,
    // before the batch is acknowledged, never here.
    if let Event::Error(e) = event {
        if matches!(e.error_kind, k5_agent_proto::ErrorKind::ResumeUnsupported | k5_agent_proto::ErrorKind::ResumeFailed) {
            distrust_failed_resume(session_id);
        }
    }
}

/// Daemon start (S5a's note, S5b): a session whose stored state is
/// `stalled` shows the owner's stalled line from the store at once, since
/// its last poll, not only once its link stalls again. A hello or its
/// death clears it as usual. Returns how many it restored.
pub fn restore_stalled_from_store() -> usize {
    let stalled: Vec<(String, Option<i64>)> = {
        let Some(db) = k2_core::db::try_shared() else { return 0 };
        let conn = db.lock();
        match k2_core::pane::sessions::not_dead(&conn) {
            Ok(rows) => rows
                .into_iter()
                .filter(|r| r.state == k2_core::pane::sessions::PaneState::Stalled)
                .map(|r| (r.session_id, r.last_poll_at_ms))
                .collect(),
            Err(e) => {
                log_debug!("[pane-activity] could not read the stalled pane sessions at start: {e}");
                return 0;
            }
        }
    };
    // Off the store's lock: the strip takes its own.
    let now = now_ms();
    for (sid, last_poll) in &stalled {
        crate::thread_activity::link_stalled(sid, Some(last_poll.map_or(now, |p| p.min(now))));
    }
    stalled.len()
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
