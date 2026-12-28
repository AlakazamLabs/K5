//! Design notes in a Thread: who sends them, the post and its redelivery.
//! Moved out of overlay_routes.rs as it was (ratchet).

use super::*;

/// The outcome of a Design-notes post or redelivery (D-A10).
#[derive(Debug, Clone)]
pub(crate) struct DesignDelivery {
    pub thread_item_id: String,
    /// None when a retried item now sits in an earlier conversation.
    pub seq: Option<i64>,
    pub delivered: bool,
    pub target_session_id: Option<String>,
    pub addr: String,
    pub conversation_id: String,
    pub from: String,
}

/// `(from, author, via)` of a Design-notes post.
type DesignSender = (String, Option<overlay::PostAuthor>, &'static str);

/// Who a Design-notes post is from, from the credential: a bound agent's
/// stamp (author `agent`, 0.46.13), else the session (owner display name or
/// Connect login). Never the body.
fn design_sender(
    params: &HashMap<String, String>,
    resolved: &ResolvedOverlay,
    session_author: &str,
) -> DesignSender {
    if principal_is_bound(params) {
        let from = overlay_sender_from(params, resolved);
        let author = (!from.trim().is_empty()).then(|| overlay::PostAuthor::agent(&from));
        (from, author, "thread")
    } else {
        (
            compose_from_for_session(session_author),
            Some(compose_author_for_session(session_author)),
            "compose",
        )
    }
}

/// One audit line per Design-notes post or redelivery (`design.note.post`
/// / `design.note.redeliver`), like a Garden widget's: who, where, which
/// page, how many notes, how long. Never the text.
fn audit_design(event: &str, origin: &overlay::DesignOrigin, from: &str, addr: &str, text: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        event,
        from,
        format!(
            "to={addr} url={} notes={} item={} chars={}",
            origin.url,
            origin.notes,
            origin.item_id.as_deref().unwrap_or("-"),
            text.chars().count()
        ),
        "-",
        "-",
        "cli",
    ));
}

/// May this caller send Design notes to the Thread at `addr`? What
/// `POST /cli/browser/notes` asks before it writes the details file.
pub(crate) fn design_allowed(params: &HashMap<String, String>, addr: &str, session_author: &str) -> Result<(), CliResponse> {
    design_writer(params, addr, session_author).map(drop)
}

/// The Thread at `addr` and who writes there: an agent only in its own
/// workspace, an app pass nowhere.
fn design_writer(params: &HashMap<String, String>, addr: &str, session_author: &str) -> Result<(ResolvedOverlay, DesignSender), CliResponse> {
    if request_skin().is_some() {
        return Err(forbidden("app passes cannot send design notes"));
    }
    let resolved = resolve_addr(addr)?;
    let sender = design_sender(params, &resolved, session_author);
    authorize_write(crate::caller_workspace::principal_from_params(params).as_ref(), &resolved, &sender.0)?;
    Ok((resolved, sender))
}

/// `POST /cli/browser/notes` core (prd-browser-design-mode-v1 D-A9/D-A10):
/// ONE Thread item with a `design` origin, then the same wake + inject a
/// person's Thread post gets (`[from <name>] [thread:<addr>] …` into the
/// pinned Chat, a Thread turn for the activity strip). Never send-message,
/// never a second item, never compose history. `text` is already clamped
/// and formatted (`k2_core::browser_notes`). App passes are refused.
pub(crate) fn design_post(
    params: &HashMap<String, String>,
    addr: &str,
    text: &str,
    origin: overlay::DesignOrigin,
    session_author: &str,
) -> Result<DesignDelivery, CliResponse> {
    let received_at = chrono::Utc::now().timestamp_millis();
    if text.trim().is_empty() {
        return Err(usage("missing text"));
    }
    let (resolved, (from, author, via)) = design_writer(params, addr, session_author)?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (item, links) = overlay::post_thread_design(
        &conn,
        &resolved.conversation_id,
        &resolved.project_id,
        &from,
        &resolved.addr,
        text,
        via,
        origin.clone(),
        author,
    )
    .map_err(|e| error_json("500 Internal Server Error", "store", e))?;
    crate::read_routes::note_own_thread_read(&conn, item.doc.author.as_ref(), &resolved.conversation_id, item.seq);
    crate::overlay_ws::emit_links(&links, &item.doc);
    drop(conn);
    audit_design("design.note.post", &origin, &from, &resolved.addr, text);
    let delivery = deliver_design(&resolved, &item.id, &from, via, text, received_at);
    Ok(DesignDelivery {
        thread_item_id: item.id,
        seq: Some(item.seq),
        delivered: delivery.delivered(),
        target_session_id: delivery.target_session_id,
        addr: resolved.addr.clone(),
        conversation_id: resolved.conversation_id.clone(),
        from,
    })
}

fn deliver_design(
    resolved: &ResolvedOverlay,
    item_id: &str,
    from: &str,
    via: &str,
    text: &str,
    started_at: i64,
) -> ThreadDelivery {
    record_test_inject(&format_thread_compose_pty_line(from, &resolved.addr, text));
    // The answer carries `delivered`, so this one waits, in its place on
    // the agent's lane (never ahead of a person's queued post).
    deliver_thread_in_order(ThreadDeliveryJob::new(
        resolved,
        format!("[thread:{}] {text}", resolved.addr),
        from,
        via,
        "",
        Some(ThreadTurn::new(resolved, item_id, started_at)),
    ))
}

/// `POST /cli/browser/notes/redeliver` core (D-A10 Retry): deliver an
/// already-stored Design-notes item again. Never posts a second item. The
/// caller must be allowed to write this Thread and be the item's sender
/// (the owner token may retry anyone's).
pub(crate) fn design_redeliver(
    params: &HashMap<String, String>,
    addr: &str,
    thread_item_id: &str,
    session_author: &str,
) -> Result<DesignDelivery, CliResponse> {
    let started_at = chrono::Utc::now().timestamp_millis();
    let id = thread_item_id.trim();
    if id.is_empty() {
        return Err(usage("missing threadItemId"));
    }
    let (resolved, (caller_from, _, _)) = design_writer(params, addr, session_author)?;
    let missing = || not_found(format!("no Thread item {id} in {}", resolved.addr));
    let (doc, seq) = match overlay::find_thread_item(&resolved.conversation_id, id)
        .map_err(|e| error_json("500 Internal Server Error", "store", e))?
    {
        Some(item) => (item.doc, Some(item.seq)),
        // A wake can re-pin the agent's Chat to a new conversation, and the
        // stored item stays in the one it was posted to. Find it by id and
        // check it is a Design post addressed to THIS workspace.
        None => {
            let doc = overlay::get_doc(id)
                .map_err(|e| error_json("500 Internal Server Error", "store", e))?
                .filter(|d| d.kind == "text" && d.design.is_some())
                .ok_or_else(missing)?;
            let same_room = doc.to.as_deref().is_some_and(|to| {
                to == resolved.addr || resolve_addr(to).is_ok_and(|r| r.project_id == resolved.project_id)
            });
            if !same_room {
                return Err(missing());
            }
            (doc, None)
        }
    };
    let Some(origin) = doc.design.clone() else {
        return Err(usage("only a design-notes post can be redelivered"));
    };
    let owner_token = !principal_is_bound(params)
        && (session_author.trim().is_empty() || session_author.trim().eq_ignore_ascii_case("owner"));
    if !owner_token && doc.from != caller_from {
        return Err(forbidden("only the sender can redeliver these notes"));
    }
    let text = doc.body.clone().unwrap_or_default();
    let via = doc.via.clone().unwrap_or_else(|| "compose".to_string());
    audit_design("design.note.redeliver", &origin, &caller_from, &resolved.addr, &text);
    let delivery = deliver_design(&resolved, &doc.id, &doc.from, &via, &text, started_at);
    Ok(DesignDelivery {
        thread_item_id: doc.id,
        seq,
        delivered: delivery.delivered(),
        target_session_id: delivery.target_session_id,
        addr: resolved.addr.clone(),
        conversation_id: resolved.conversation_id.clone(),
        from: doc.from,
    })
}
