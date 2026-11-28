//! A Thread line's delivery to its agent's session: typed keys, or the
//! agent pane's queue (S4a), and what the Thread is told about each.

use super::*;

/// Feedback / Projects Chat / `k2 talk`: `deliver_live(..., wake=true)`.
/// Overlay unit tests have no Tokio reactor; skip the live wake there
/// ([`DeliverySink::Test`]). Runs on the agent's delivery lane
/// ([`deliver_thread_later`]), not on the request.
///
/// With `turn`, the inject starts a Thread turn (TW1): `delivering` until
/// delivery returns, then it follows the v2 session that took the inject
/// (`target_session_id`), or ends `delivery_failed`.
///
/// 0.46.9: every delivery logs one `[thread-delivery]` line, delivered or
/// not ([`thread_delivery_log_line`]).
#[allow(clippy::too_many_arguments)]
pub(super) fn deliver_thread_to_pty(
    sink: DeliverySink,
    addr: &str,
    target: Option<&str>,
    payload: &str,
    from: workspace_msg::Sender<'_>,
    via: &str,
    command: &str,
    turn: Option<ThreadTurn<'_>>,
    retry: bool,
    card: bool,
) -> ThreadDelivery {
    if sink == DeliverySink::Test {
        if let Some(t) = &turn {
            crate::shared_routes::turn_started(t.conversation_id);
        }
        return test_delivery(addr, payload);
    }
    if let Some(t) = turn {
        crate::thread_activity::start_turn(t.conversation_id, addr, t.turn_id, t.started_at);
        // A Voice & Chat only post's hold ends here: the turn keeps the
        // conversation busy from now on (re-review M3).
        crate::shared_routes::turn_started(t.conversation_id);
    }
    let t0 = std::time::Instant::now();
    let payload = &crate::session_preset::with_answer_line(addr, target.unwrap_or(addr), payload);
    // S4a: a pane delivery's id is the Thread turn's (the same line tried
    // again keeps it), and names this Thread, where a late failure is shown.
    let tag = thread_tag(addr, turn.as_ref().map(|t| t.turn_id), card);
    let delivery_id = tag.delivery_id.clone();
    let resp = crate::workspace_msg::deliver_live_tagged(
        target.unwrap_or(addr),
        payload,
        from,
        command,
        true,
        crate::workspace_msg::DEFAULT_WAKE_TIMEOUT,
        via,
        tag,
    );
    k2_core::log_debug!("{}", thread_delivery_log_line(addr, via, &resp, t0.elapsed().as_millis(), retry));
    // Typed-in text wakes no title or keystroke, so wake the transcript reader.
    crate::activity_transcript::note_delivered(resp.success, resp.target_session_id.as_deref());
    if let Some(t) = turn {
        let target = resp.target_session_id.as_deref().filter(|_| resp.success);
        // A wake can re-pin the agent's Chat to a new conversation; the
        // strip follows the Thread the clients now read.
        let now_conversation = resolve_addr(addr).ok().map(|r| r.conversation_id);
        crate::thread_activity::delivered(t.conversation_id, t.turn_id, target, now_conversation.as_deref());
        // Typed into a pane session's raw CLI (no pane answer):
        // no pane turn will carry its id and the row is muted while raw,
        // so the strip ends at delivery.
        if let Some(sid) = target.filter(|sid| resp.pane.is_none() && crate::activity_store::is_pane_session_in_store(sid)) {
            crate::turn_activity::delivery(sid, &delivery_id, crate::turn_activity::Delivery::Typed, k2_core::pane::now_ms());
        }
    }
    // A held line isn't in the terminal yet: the take check must not look
    // for it (and type it again).
    let typed = resp.delivered();
    ThreadDelivery {
        success: resp.success,
        target_session_id: resp.target_session_id.clone().filter(|_| typed),
        state: resp.state.clone(),
    }
}

/// A K2 line in the Thread at `addr`, at most once per `marker` (S4a: a late
/// failure's notice is at least once and deduplicated by its delivery id).
/// Ok(false) when a line with the marker is already there.
pub(crate) fn post_k2_note_once(addr: &str, body: &str, via: &str, notice: overlay::SystemNotice, marker: &str) -> Result<bool, String> {
    let resolved = resolve_addr(addr).map_err(|r| r.body)?;
    let items = overlay::read_thread(&resolved.conversation_id, 0)?;
    if items.iter().any(|i| i.doc.body.as_deref().is_some_and(|b| b.contains(marker))) {
        return Ok(false);
    }
    post_k2_note(addr, body, via, notice).map(|_| true)
}

/// Tests: the text of every item in the Thread at `addr`, oldest first.
#[cfg(test)]
pub(crate) fn thread_bodies_for_tests(addr: &str) -> Vec<String> {
    let resolved = resolve_addr(addr).unwrap_or_else(|r| panic!("{addr} resolves: {}", r.body));
    overlay::read_thread(&resolved.conversation_id, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect()
}

/// A Thread line's pane delivery tag (S4a): its id is the Thread turn's,
/// so a retry is never queued twice, and the boot journal finds it.
pub(crate) fn thread_tag(addr: &str, turn_id: Option<&str>, card: bool) -> crate::pane_deliveries::Tag {
    let turn = turn_id.unwrap_or("").to_owned();
    let (origin, source) = if card {
        (k2_core::pane::origin::Origin::CardAnswer { addr: addr.to_owned(), card: turn.clone() }, k5_agent_link::DeliverySource::CardAnswer)
    } else {
        (k2_core::pane::origin::Origin::Thread { addr: addr.to_owned(), turn: turn.clone() }, k5_agent_link::DeliverySource::Thread)
    };
    let delivery_id = if turn.is_empty() { origin.new_id() } else { origin.id_with(&turn) };
    crate::pane_deliveries::Tag { delivery_id, source, workspace: None, sidecar: None, whole: None }
}

/// What [`deliver_thread_to_pty`] did: whether the wake + inject reached a
/// live session, and which one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ThreadDelivery {
    pub success: bool,
    pub target_session_id: Option<String>,
    /// A pane delivery's state (S4a): `success` holds for a held one, and
    /// `delivered` only at acceptance.
    pub state: Option<String>,
}

impl ThreadDelivery {
    /// Delivered: typed, or accepted by a pane session's agent (never a
    /// held one).
    pub(crate) fn delivered(&self) -> bool {
        // K2's message hold keeps a held line too: not typed in yet.
        self.success
            && !matches!(self.state.as_deref(), Some("queued" | "starting" | "waiting_in_turn"))
            && self.state.as_deref() != Some(crate::held_messages::STATE)
    }
}
