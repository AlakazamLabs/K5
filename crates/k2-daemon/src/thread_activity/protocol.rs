//! The Thread strip for an agent pane session (§6.2, §9; S5a). A pane has
//! no hooks and no transcript the strip may read: its steps and its binding
//! come from the pane's own events, after the activity row has taken them
//! (`crate::pane_activity`), as the source-neutral steps of
//! `crate::turn_activity`.
//!
//! - **Bound by delivery id.** A Thread line to a pane is a `deliver`
//!   command whose id names its Thread turn (`thread_tag`:
//!   `Origin::Thread { turn }` or `Origin::CardAnswer { card }`). The
//!   pane's `turn_started` carries the id of the message that caused it,
//!   so it binds exactly that Thread turn ([`BindKind::Delivery`]: that pane
//!   turn, even one that ended before the delivery returned), even
//!   while the line is still being delivered. A line held while another
//!   turn runs (`waiting_in_turn`) binds the turn that later starts with
//!   its id: an unbound pane turn never ends on the lead's idle
//!   (`eval_live`), only on its own turn's end, a failed start, the
//!   session's end or A24. A line steered into the running turn binds it
//!   by the pane's ack, which names that turn.
//! - **Only its own turn shows**. A Thread turn opens on its own pane turn,
//!   shows only that turn's steps, and ends when it is over; a line held
//!   while another turn runs shows nothing of it. Any turn no Thread line
//!   started (a heartbeat, the owner's own prompt, another Thread's line)
//!   holds every other Thread turn on the session for guests until its own
//!   turn binds. Unknown is hidden.
//! - **A message that joins a running turn** keeps that turn: the turn
//!   ends with its pane turn once the pane says the message went into it
//!   (a steer), or binds the next turn when the pane held it; a joined
//!   message that is not taken ends nothing.
//! - **A failed start.** A `turn_ended` for a Thread turn that never bound
//!   (the agent never took the message) ends it `delivery_failed`.
//! - **Settled by the worker**. A line the worker settles as
//!   not taken (withdrawn, `pane_replaced`, `handed_over`, swept, the pane
//!   ended, refused) ends `delivery_failed` beside K2's note; one typed
//!   into the raw CLI ends `done` at delivery. A turn a pane turn took (or
//!   has a pending bind from) is left to that turn's end.
//! - **Phases and lines.** A tool call in progress is the `tool` phase,
//!   its line built with the hook path's redaction
//!   (`k2_core::agent_hooks::tool_line`); reasoning in progress is
//!   `thinking`; the turn's end is `done`, `failed` or `interrupted` from
//!   the row's own end reason.
//! - **The stalled line.** While the pane's link is stalled, owner
//!   frames carry `linkStalledSince`; the client draws the line
//!   ("Reconnecting to this agent. It’s still working.", with "…since"
//!   after a minute) in the warning style. Guests' closed vocabulary is
//!   unchanged: their frames never carry it.

use k2_core::agent_hooks::tool_line;
use k2_core::log_debug;
use k2_core::pane::origin::Origin;
use k5_agent_proto::ToolCall;
use serde_json::{json, Value};

use k2_core::activity::LeadState;

use super::{explicit_end, run, snap_of, BindKind, EndReason, Out, Snaps, Stage, Tracker};
use crate::turn_activity::{Delivery, Step};

/// Tool item ids remembered per session for the tally.
const TALLIED_CAP: usize = 256;

/// Ended turn ids remembered per session: a Thread turn bound to one of
/// them is over.
const ENDED_CAP: usize = 32;

/// The Thread turn id a pane delivery id names (a Thread line or a card's
/// answer), if it is one.
pub(super) fn thread_turn_of(delivery_id: &str) -> Option<String> {
    match Origin::of(delivery_id) {
        Origin::Thread { turn, .. } if !turn.is_empty() => Some(turn),
        Origin::CardAnswer { card, .. } if !card.is_empty() => Some(card),
        _ => None,
    }
}

/// The TW8 line for a pane tool call, in the hook path's vocabulary and
/// with its redaction. ACP names a tool by its kind (`execute`, `read`,
/// `edit`, `search`, `fetch`, ...); another adapter may name the vendor's
/// tool. Never the call's output.
pub(crate) fn tool_line_of(c: &ToolCall) -> String {
    let field = |k: &str| c.input.get(k).and_then(Value::as_str).map(str::to_owned);
    let path = || field("path").or_else(|| field("file_path")).or_else(|| c.paths.first().cloned()).unwrap_or_default();
    match c.tool.trim() {
        k if k2_core::activity::protocol::is_command(k) => {
            let command = field("command").unwrap_or_else(|| c.title.clone());
            tool_line::describe("Bash", &json!({ "command": command }))
        }
        "read" => tool_line::describe("Read", &json!({ "file_path": path() })),
        "edit" | "delete" | "move" => tool_line::describe("Edit", &json!({ "file_path": path() })),
        "search" => tool_line::describe("Grep", &json!({ "pattern": field("pattern").or_else(|| field("query")).unwrap_or_default() })),
        "fetch" => tool_line::describe("WebFetch", &json!({ "url": field("url").unwrap_or_default() })),
        // `think`, `other`, a vendor's own name: "Using <name>", cleaned.
        other => tool_line::describe(other, &Value::Null),
    }
}

impl Tracker {
    /// One pane event for session `sid` at `at` (tests: through the pane's
    /// mapping, as `crate::pane_activity` reports it).
    #[cfg(test)]
    pub(super) fn protocol(&mut self, sid: &str, event: &k5_agent_proto::Event, at: i64, snaps: Snaps, now: i64) -> Vec<Out> {
        self.step(sid, &crate::pane_activity::step_of(event), at, snaps, now)
    }

    /// One reported step for session `sid` at `at`, after its row took it.
    pub(super) fn step(&mut self, sid: &str, step: &Step<'_>, at: i64, snaps: Snaps, now: i64) -> Vec<Out> {
        let mut out = Vec::new();
        let steps = self.steps.entry(sid.to_string()).or_default();
        let mut counted: Option<(String, String)> = None;
        match step {
            Step::TurnStarted { turn_id, delivery_id } => {
                steps.tool = None;
                steps.thinking_since = None;
                steps.last_step_at = Some(at);
                steps.pane_turn = Some((*turn_id).to_owned());
                let mut matched = match delivery_id.and_then(thread_turn_of) {
                    Some(turn) => self.bind_delivery(sid, &turn, turn_id, at, snaps),
                    None => Vec::new(),
                };
                // A turn a Thread turn already owns, declared again (a
                // reconnect's snapshot, after a follow-up joined it): still
                // that Thread turn's, never another's.
                for t in self.turns.values().filter(|t| t.session.as_deref() == Some(sid) && t.pane_turn.as_deref() == Some(*turn_id)) {
                    if !matched.contains(&t.conversation_id) {
                        matched.push(t.conversation_id.clone());
                    }
                }
                // A reported turn's hold: a turn no Thread line started (a
                // heartbeat, the owner's own prompt, another Thread's line)
                // holds every other Thread turn on this session for guests
                // until its own turn binds.
                self.hold_unstamped(sid, &matched, at);
            }
            Step::TurnEnded { turn_id, delivery_id } => {
                // Its own end, as the row took it: a row that is not idle
                // took no end of this turn, so its end is unknown.
                let reason = match snaps(sid) {
                    Some(s) if s.lead == LeadState::Idle => explicit_end(s.lead_end_reason).unwrap_or(EndReason::Done),
                    Some(_) => EndReason::Stale,
                    None => EndReason::SessionGone,
                };
                steps.tool = None;
                steps.thinking_since = None;
                steps.last_step_at = None;
                if steps.pane_turn.as_deref() == Some(*turn_id) {
                    steps.pane_turn = None;
                }
                note_ended(&mut steps.ended_turns, turn_id, reason);
                if let Some(turn) = delivery_id.and_then(thread_turn_of) {
                    out.extend(self.settle_unbound(sid, &turn, EndReason::DeliveryFailed, snaps, now));
                }
            }
            Step::Lost => {
                // The source can't report its open turn (a
                // hand-over, lost events): that turn is over.
                steps.tool = None;
                steps.thinking_since = None;
                steps.last_step_at = None;
                if let Some(p) = steps.pane_turn.take() {
                    note_ended(&mut steps.ended_turns, &p, EndReason::Stale);
                }
            }
            Step::Tool { id, turn_id, line, in_progress } => {
                // Counted once by its id, as the row counts it: a tool that
                // finished before its first report counts too.
                if !steps.tallied.iter().any(|t| t == id) {
                    if steps.tallied.len() >= TALLIED_CAP {
                        steps.tallied.pop_front();
                    }
                    steps.tallied.push_back((*id).to_owned());
                    counted = Some(((*turn_id).to_owned(), line.clone()));
                }
                if *in_progress {
                    steps.tool = Some((Some((*id).to_owned()), line.clone(), at));
                    steps.thinking_since = None;
                } else {
                    if steps.tool.as_ref().is_some_and(|(t, _, _)| t.as_deref() == Some(*id)) {
                        steps.tool = None;
                    }
                    steps.last_step_at = Some(at);
                }
            }
            Step::Thinking => {
                steps.thinking_since.get_or_insert(at);
            }
            Step::Said => {
                steps.thinking_since = None;
                steps.last_step_at = Some(at);
            }
            Step::Item | Step::Nothing => {}
        }
        // Only into the Thread turn its pane turn belongs to: a held line's
        // turn never counts another turn's tools.
        if let Some((pane_turn, line)) = counted {
            self.count_tool_where(sid, &line, |t| t.pane_turn.as_deref() == Some(pane_turn.as_str()));
        }
        out.extend(self.eval_session(sid, snaps, now));
        out
    }

    /// Bind the Thread turn whose message is `thread_turn` (a delivery id's
    /// nonce) to the pane turn session `sid` started with it (or steered it
    /// into): queued while the line is still being delivered, at once once
    /// it is live. Returns the conversations it matched.
    fn bind_delivery(&mut self, sid: &str, thread_turn: &str, pane_turn: &str, at: i64, snaps: Snaps) -> Vec<String> {
        let mut matched = Vec::new();
        // A pane turn already over (a late steer ack) says nothing of what
        // the pane runs now: a guest hold stays.
        let over = self.pane_turn_end(sid, Some(pane_turn)).is_some();
        for turn in self.turns.values_mut().filter(|t| t.compose_id == thread_turn) {
            if turn.session.as_deref().is_none_or(|s| s == sid) {
                turn.pane_turn = Some(pane_turn.to_owned());
                turn.next_waits = false;
                matched.push(turn.conversation_id.clone());
            }
            match turn.stage {
                Stage::Delivering => {
                    match turn.pending_binds.iter_mut().find(|(s, k, _)| s == sid && *k == BindKind::Delivery) {
                        Some(p) => p.2 = p.2.max(at),
                        None => turn.pending_binds.push((sid.to_string(), BindKind::Delivery, at)),
                    }
                }
                Stage::Live | Stage::Children => {
                    if turn.session.as_deref() != Some(sid) {
                        continue;
                    }
                    if let Some(snap) = snaps(sid) {
                        let held = turn.guest_hold;
                        turn.bind(BindKind::Delivery, &snap);
                        turn.guest_hold |= held && over;
                    }
                }
            }
        }
        matched
    }

    /// The pane took delivery `thread_turn` into pane turn `pane_turn`
    /// (its ack; a steer names the turn already running): bound to it as
    /// a `turn_started` with its id would bind it.
    pub(super) fn took(&mut self, sid: &str, thread_turn: &str, pane_turn: &str, at: i64, snaps: Snaps, now: i64) -> Vec<Out> {
        self.bind_delivery(sid, thread_turn, pane_turn, at, snaps);
        self.eval_session(sid, snaps, now)
    }

    /// The pane took delivery `thread_turn` and named no turn: an older
    /// pane's steer ack whose turn ended (or whose next turn started)
    /// while the steer was in flight. Only a steer is acked so, so a
    /// message that joined a running turn went into it: that pane turn's
    /// end ends it, never left on "Working" until A24.
    pub(super) fn took_unnamed(&mut self, sid: &str, thread_turn: &str, snaps: Snaps, now: i64) -> Vec<Out> {
        let mut joined = false;
        for t in self.turns.values_mut().filter(|t| {
            t.compose_id == thread_turn && t.pane_turn.is_some() && t.next_waits && t.session.as_deref().is_none_or(|s| s == sid)
        }) {
            t.next_waits = false;
            joined = true;
        }
        if !joined {
            return Vec::new();
        }
        self.eval_session(sid, snaps, now)
    }

    /// What became of delivery `thread_turn` on `sid` ([`delivery`]).
    pub(super) fn delivery(&mut self, sid: &str, thread_turn: &str, what: &Delivery<'_>, at: i64, snaps: Snaps, now: i64) -> Vec<Out> {
        match what {
            Delivery::Took { turn_id: Some(pane_turn) } => self.took(sid, thread_turn, pane_turn, at, snaps, now),
            Delivery::Took { turn_id: None } => self.took_unnamed(sid, thread_turn, snaps, now),
            Delivery::NotTaken => self.settle_unbound(sid, thread_turn, EndReason::DeliveryFailed, snaps, now),
            Delivery::Typed => self.settle_unbound(sid, thread_turn, EndReason::Done, snaps, now),
        }
    }

    /// End the Thread turn whose message is `thread_turn` with `reason`,
    /// when no pane turn ever took it: still unbound, with no pane turn of
    /// its own, and with no pending bind from a `turn_started` that carried
    /// its id (that one binds at delivery). Used by a pane's
    /// `turn_ended` for a message whose turn never started, and by the
    /// worker when it settles the line as not taken, or typed it into the
    /// raw CLI.
    ///
    /// A message that joined a running turn and was not taken ends nothing:
    /// the turn it joined is still its pane turn's, and ends
    /// with it.
    pub(super) fn settle_unbound(&mut self, sid: &str, thread_turn: &str, reason: EndReason, snaps: Snaps, now: i64) -> Vec<Out> {
        let mut joined = false;
        for t in self.turns.values_mut().filter(|t| t.compose_id == thread_turn && t.pane_turn.is_some() && t.session.as_deref().is_none_or(|s| s == sid)) {
            log_debug!("[thread-activity] message {thread_turn} for turn {} was not taken: the turn goes on", t.id);
            t.next_waits = false;
            joined = true;
        }
        if joined {
            return self.eval_session(sid, snaps, now);
        }
        let conv = self
            .turns
            .values()
            .find(|t| {
                t.compose_id == thread_turn
                    && t.bound.is_none()
                    && t.session.as_deref().is_none_or(|s| s == sid)
                    && !t.pending_binds.iter().any(|(s, k, _)| s == sid && *k == BindKind::Delivery)
            })
            .map(|t| t.conversation_id.clone());
        let Some(conv) = conv else { return Vec::new() };
        let Some(mut turn) = self.turns.remove(&conv) else { return Vec::new() };
        let snap = snaps(sid);
        self.end(&mut turn, reason, None, snap.as_ref(), now).into_iter().collect()
    }

    /// The pane's link for `sid` stalled at `since`, or (`None`) is live
    /// again: owner frames say so, and say nothing once it is back.
    pub(super) fn set_link_stalled(&mut self, sid: &str, since: Option<i64>, snaps: Snaps, now: i64) -> Vec<Out> {
        if since.is_none() && !self.steps.contains_key(sid) {
            return Vec::new();
        }
        let steps = self.steps.entry(sid.to_string()).or_default();
        if steps.link_stalled_since.is_some() == since.is_some() {
            return Vec::new();
        }
        steps.link_stalled_since = since;
        self.eval_session(sid, snaps, now)
    }
}

/// One reported step the activity store just applied
/// (`crate::turn_activity::report`).
pub fn on_step(session_id: &str, step: &Step<'_>, at: i64) {
    if matches!(step, Step::Nothing) {
        return;
    }
    run(|t, now| t.step(session_id, step, at, &snap_of, now));
}

/// What became of delivery `delivery_id` on `session_id`
/// (`crate::turn_activity::delivery`). Any delivery id that names no Thread
/// turn changes nothing.
///
/// - **Took** a pane turn (the pane's ack): bound to that turn, as its
///   `turn_started` would bind it; a steer names the turn already running.
/// - **Not taken** (withdrawn, `pane_replaced`, `handed_over`, swept, the
///   pane ended, refused): its Thread turn, if no pane turn took it, ends
///   `delivery_failed` beside K2's "not delivered" note.
/// - **Typed** into the raw CLI by the typed fallback: no pane turn will
///   carry its id, and the row is muted while raw, so its Thread turn ends
///   at delivery, `done`.
pub(crate) fn delivery(session_id: &str, delivery_id: &str, what: &Delivery<'_>, at: i64) {
    let Some(turn) = thread_turn_of(delivery_id) else { return };
    run(|t, now| t.delivery(session_id, &turn, what, at, &snap_of, now));
}

/// The pane link of `session_id` stalled at `since`, or is live again.
pub fn link_stalled(session_id: &str, since: Option<i64>) {
    run(|t, now| t.set_link_stalled(session_id, since, &snap_of, now));
}

/// Tests: the tracker still has a turn for `conversation_id` (shown or not).
#[cfg(test)]
pub(crate) fn has_turn_for_tests(conversation_id: &str) -> bool {
    super::tracker().lock().turns.contains_key(conversation_id)
}

/// Remember that reported turn `turn_id` ended, and how (once, newest
/// last).
fn note_ended(ended: &mut std::collections::VecDeque<(String, EndReason)>, turn_id: &str, reason: EndReason) {
    if ended.iter().any(|(t, _)| t == turn_id) {
        return;
    }
    if ended.len() >= ENDED_CAP {
        ended.pop_front();
    }
    ended.push_back((turn_id.to_owned(), reason));
}

/// Tests: the stalled line's "since" for `session_id`, if it shows.
#[cfg(test)]
pub(crate) fn link_stalled_since_for_tests(session_id: &str) -> Option<i64> {
    super::tracker().lock().steps.get(session_id).and_then(|s| s.link_stalled_since)
}

#[cfg(test)]
mod tests;
