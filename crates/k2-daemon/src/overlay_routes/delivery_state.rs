//! thread-delivery-state-v1 (0.47.5): a person's Thread message says while
//! it waits for the agent.
//!
//! The doc carries `delivery: {state, since, reason?, label}`
//! ([`overlay::doc::DocDelivery`]; `label` its finished line)
//! and every change sends the message's own frame again, with the same seq
//! and id, so an open Thread updates by itself and a client that replaces a
//! row by its id needs nothing new. No push, and never counted as unread.
//! Written only here, by [`crate::held_messages`] (a prompt hold) and by
//! the agent pane's deliveries (`held_in_turn` while the pane holds it,
//! then the settle: gone at acceptance, else `failed`).

use super::*;

/// `/boot-status` feature key.
pub(crate) const FEATURE_THREAD_DELIVERY_STATE: &str = "thread-delivery-state-v1";

/// Show `state` on the message `doc_id` of `addr`'s Thread; `None` takes
/// the field away (it is in the agent's terminal). `reason`: a plain
/// sentence for a final state, in the product's words, never the message's.
/// The doc carries the finished `label` with the agent's name.
pub(crate) fn set_delivery_state(addr: &str, doc_id: &str, state: Option<&str>, reason: Option<&str>) -> Result<(), String> {
    let resolved = resolve_addr(addr).map_err(|e| e.body)?;
    write(&resolved, doc_id, state, reason, None)
}

/// The agent pane holds the message `doc_id` (`held_in_turn`) under its
/// delivery `delivery_id`, which its settle finds it by ([`settle_pane_delivery`]).
pub(crate) fn set_pane_held(addr: &str, doc_id: &str, delivery_id: &str) -> Result<(), String> {
    let resolved = resolve_addr(addr).map_err(|e| e.body)?;
    write(&resolved, doc_id, Some(overlay::doc::DELIVERY_HELD_IN_TURN), None, Some(delivery_id))
}

/// The agent pane's delivery `delivery_id` settled: its Thread message (if
/// one says the pane holds it) loses its line when the agent took it
/// (`failed` `None`), or says `failed` with that sentence. False when no
/// message of `addr`'s Thread names it.
pub(crate) fn settle_pane_delivery(addr: &str, delivery_id: &str, failed: Option<&str>) -> Result<bool, String> {
    let resolved = resolve_addr(addr).map_err(|e| e.body)?;
    let Some(doc_id) = overlay::find_delivery_doc(&resolved.conversation_id, delivery_id)? else { return Ok(false) };
    let state = failed.map(|_| overlay::doc::DELIVERY_FAILED);
    write(&resolved, &doc_id, state, failed, None)?;
    Ok(true)
}

fn write(resolved: &ResolvedOverlay, doc_id: &str, state: Option<&str>, reason: Option<&str>, delivery_id: Option<&str>) -> Result<(), String> {
    // Published while the shared DB lock is held, as every Thread write is:
    // two changes of one message reach the clients in the order they were made.
    let db = k2_core::db::shared();
    let conn = db.lock();
    let agent = agent_name(&conn, resolved);
    let delivery = state.map(|s| {
        let mut d = overlay::doc::DocDelivery::now_for(s, reason, agent.as_deref());
        d.delivery_id = delivery_id.map(str::to_owned);
        d
    });
    let changed = overlay::set_delivery(&resolved.conversation_id, doc_id, delivery)?;
    if let Some(item) = changed {
        crate::overlay_ws::publish(OverlayFrame {
            rev: 0,
            collection: "thread".to_string(),
            seq: item.seq,
            id: item.id.clone(),
            doc: Some(item.doc),
            activity: None,
            conversation_id: Some(resolved.conversation_id.clone()),
        });
    }
    drop(conn);
    Ok(())
}

/// The name the Thread's header shows for its agent: a sidecar's full
/// address (`sales/reviewer`, as its header reads), else the workspace
/// agent's display name
/// ([`k2_core::workspace::display::agent_display_name`]: AGENT.md's
/// `display_name`, then its `name`, then `projects.name`). `None` only when
/// the workspace's row can't be read (the label then says "the agent").
fn agent_name(conn: &rusqlite::Connection, resolved: &ResolvedOverlay) -> Option<String> {
    if !resolved.canonical_alias && resolved.addr.contains('/') {
        return Some(resolved.addr.clone()).filter(|a| !a.trim().is_empty());
    }
    // The lock is held here: hand the row's name over rather than have the
    // lookup read it again (same cache, same answer).
    let (path, name) = conn
        .query_row("SELECT path, name FROM projects WHERE id = ?1", [&resolved.project_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .ok()?;
    Some(k2_core::workspace::display::agent_display_name_with_name(&path, name.as_deref().unwrap_or_default()))
        .filter(|n| !n.trim().is_empty())
}
