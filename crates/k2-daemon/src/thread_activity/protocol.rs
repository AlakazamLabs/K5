//! The Thread strip for an agent pane session (§6.2, §9; S5a). A pane has
//! no hooks and no transcript the strip may read: its steps and its binding
//! come from the pane's own events, after the activity row has taken them
//! (`crate::pane_activity`).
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
//!   session's end or A24.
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
use k2_core::pane::origin::Origin;
use k5_agent_proto::{Event, ItemBody, ItemStatus, ToolCall};
use serde_json::{json, Value};

use super::{run, snap_of, BindKind, EndReason, Out, Snaps, Stage, Tracker};

/// Tool item ids remembered per session for the tally.
const TALLIED_CAP: usize = 256;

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
pub(super) fn tool_line_of(c: &ToolCall) -> String {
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
    /// One pane event for session `sid` at `at`, after its row took it.
    pub(super) fn protocol(&mut self, sid: &str, event: &Event, at: i64, snaps: Snaps, now: i64) -> Vec<Out> {
        let mut out = Vec::new();
        let steps = self.steps.entry(sid.to_string()).or_default();
        let mut counted: Option<(String, String)> = None;
        match event {
            Event::TurnStarted(t) => {
                steps.tool = None;
                steps.thinking_since = None;
                steps.last_step_at = Some(at);
                if let Some(turn) = t.delivery_id.as_deref().and_then(thread_turn_of) {
                    self.bind_delivery(sid, &turn, &t.turn_id, at, snaps);
                }
            }
            Event::TurnEnded(t) => {
                steps.tool = None;
                steps.thinking_since = None;
                steps.last_step_at = None;
                if let Some(turn) = t.delivery_id.as_deref().and_then(thread_turn_of) {
                    out.extend(self.settle_unbound(sid, &turn, EndReason::DeliveryFailed, snaps, now));
                }
            }
            Event::Item(i) => match &i.item.body {
                ItemBody::ToolCall(c) => {
                    let line = tool_line_of(c);
                    if i.item.status == ItemStatus::InProgress {
                        let fresh = !steps.tallied.iter().any(|t| t == &i.item.id);
                        if fresh {
                            if steps.tallied.len() >= TALLIED_CAP {
                                steps.tallied.pop_front();
                            }
                            steps.tallied.push_back(i.item.id.clone());
                            counted = Some((i.turn_id.clone(), line.clone()));
                        }
                        steps.tool = Some((Some(i.item.id.clone()), line, at));
                        steps.thinking_since = None;
                    } else {
                        if steps.tool.as_ref().is_some_and(|(id, _, _)| id.as_deref() == Some(i.item.id.as_str())) {
                            steps.tool = None;
                        }
                        steps.last_step_at = Some(at);
                    }
                }
                ItemBody::Reasoning(_) if i.item.status == ItemStatus::InProgress => {
                    steps.thinking_since.get_or_insert(at);
                }
                ItemBody::Reasoning(_) | ItemBody::AgentMessage(_) => {
                    steps.thinking_since = None;
                    steps.last_step_at = Some(at);
                }
                _ => {}
            },
            _ => {}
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
    /// nonce) to the pane turn session `sid` just started: queued while the
    /// line is still being delivered, at once once it is live.
    fn bind_delivery(&mut self, sid: &str, thread_turn: &str, pane_turn: &str, at: i64, snaps: Snaps) {
        for turn in self.turns.values_mut().filter(|t| t.compose_id == thread_turn) {
            if turn.session.as_deref().is_none_or(|s| s == sid) {
                turn.pane_turn = Some(pane_turn.to_owned());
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
                        turn.bind(BindKind::Delivery, &snap);
                    }
                }
            }
        }
    }

    /// End the Thread turn whose message is `thread_turn` with `reason`,
    /// when no pane turn ever took it: still unbound, and with no pending
    /// bind from a `turn_started` that carried its id (that one binds at
    /// delivery). Used by a pane's `turn_ended` for a message
    /// whose turn never started, and by the worker when it settles the
    /// line as not taken, or typed it into the raw CLI.
    pub(super) fn settle_unbound(&mut self, sid: &str, thread_turn: &str, reason: EndReason, snaps: Snaps, now: i64) -> Vec<Out> {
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

/// One pane event the activity store just applied (`crate::pane_activity`).
pub fn on_protocol(session_id: &str, event: &Event, at: i64) {
    let relevant = matches!(event, Event::TurnStarted(_) | Event::TurnEnded(_) | Event::Item(_));
    if !relevant {
        return;
    }
    run(|t, now| t.protocol(session_id, event, at, &snap_of, now));
}

/// The worker settled pane delivery `delivery_id` on `session_id` as not
/// taken (withdrawn, `pane_replaced`, `handed_over`, swept, the pane
/// ended, refused): its Thread turn, if no pane turn took it, ends
/// `delivery_failed` beside K2's "not delivered" note. Any
/// other delivery id names no Thread turn and changes nothing.
pub fn delivery_not_taken(session_id: &str, delivery_id: &str) {
    let Some(turn) = thread_turn_of(delivery_id) else { return };
    run(|t, now| t.settle_unbound(session_id, &turn, EndReason::DeliveryFailed, &snap_of, now));
}

/// The worker's typed fallback typed pane delivery `delivery_id` into the
/// raw CLI: no pane turn will carry its id, and the row is muted while
/// raw, so its Thread turn ends at delivery, `done`.
pub fn delivery_typed(session_id: &str, delivery_id: &str) {
    let Some(turn) = thread_turn_of(delivery_id) else { return };
    run(|t, now| t.settle_unbound(session_id, &turn, EndReason::Done, &snap_of, now));
}

/// The pane link of `session_id` stalled at `since`, or is live again.
pub fn link_stalled(session_id: &str, since: Option<i64>) {
    run(|t, now| t.set_link_stalled(session_id, since, &snap_of, now));
}

/// Tests: the stalled line's "since" for `session_id`, if it shows.
#[cfg(test)]
pub(crate) fn link_stalled_since_for_tests(session_id: &str) -> Option<i64> {
    super::tracker().lock().steps.get(session_id).and_then(|s| s.link_stalled_since)
}

#[cfg(test)]
mod tests;
