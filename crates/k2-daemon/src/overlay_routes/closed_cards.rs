//! What a card that is no longer waiting says about itself: who decided
//! what and when ("Already answered: … by … at …", "This card expired at
//! …"), and the 409s that carry those words.

use super::*;

/// "2026-11-05 15:12 UTC" for a card's `answeredAt` (the person may be in
/// any time zone, so the server says UTC).
pub(crate) fn card_time_words(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0).map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_else(|| at.to_string())
}

/// Who a card's `answeredBy` names, for a sentence: the owner's display
/// name (else "the owner"), a login's username.
pub(crate) fn card_author_words(a: Option<&overlay::PostAuthor>) -> String {
    match a {
        Some(a) if a.kind == k2_core::overlay::doc::AUTHOR_OWNER => {
            a.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "the owner".to_string())
        }
        Some(a) => a.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| a.login.clone()),
        None => "K2".to_string(),
    }
}

/// What a closed card says about itself: "Already answered: “Always trust
/// this folder” by bixby at 2026-11-05 15:12 UTC. Always trusted. …".
pub(crate) fn closed_card_words(doc: &overlay::OverlayDoc) -> String {
    closed_card_words_as_shown(doc, doc)
}

/// [`closed_card_words`] with the result line `shown` carries: the card as
/// the asking person may see it. Who decided what and when come from the
/// stored card; a view without a choice (the waiting text) adds no result.
fn closed_card_words_as_shown(doc: &overlay::OverlayDoc, shown: &overlay::OverlayDoc) -> String {
    let Some(c) = doc.choice.as_ref() else {
        return "this card is no longer waiting for an answer".to_string();
    };
    let at = c.answered_at.map(|t| format!(" at {}", card_time_words(t))).unwrap_or_default();
    let who = card_author_words(c.answered_by.as_ref());
    let result = shown
        .choice
        .as_ref()
        .and_then(|c| c.action.as_ref())
        .and_then(|a| a.result.as_ref())
        .and_then(|r| r["message"].as_str())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| format!(" {m}"))
        .unwrap_or_default();
    match c.status.as_str() {
        "answered" => format!("Already answered: “{}” by {who}{at}.{result}", c.answer.as_deref().unwrap_or("")),
        "voided" => format!("This card was closed by {who}{at}."),
        "expired" => format!("This card expired{at}."),
        other => format!("This card is {other}."),
    }
}

/// Who asks, as their Thread draws a card: an App guest, an agent's
/// passport or a terminal cell (the waiting text), the owner token, or a
/// Connect login with its role. An author that names no login is nobody
/// (the waiting text). A POST carries no `cards`, so a person gets the
/// `cards=2` view their Thread list draws; a request that names `cards`
/// gets that.
pub(crate) fn reader_seen(params: &HashMap<String, String>, session_author: &str) -> crate::permission::view::Seen {
    use crate::permission::view;
    use k2_core::permission::card::Viewer;
    let viewer = if request_skin().is_some() {
        Viewer::Guest { app: None }
    } else if let Some(p) = crate::caller_workspace::principal_from_params(params) {
        Viewer::Passport { workspace_id: p.workspace_uuid }
    } else if principal_is_bound(params) || params.contains_key("cell_session_id") {
        view::unknown()
    } else if crate::session_author::is_owner_token(session_author) {
        Viewer::OwnerToken
    } else if !k2_core::connect_users::is_reserved_username(session_author)
        && k2_core::connect_users::role_for_user(session_author).is_some()
    {
        view::viewer_of_login(session_author)
    } else {
        view::unknown()
    };
    let asked = if params.contains_key("cards") { view::cards_param(params) } else { k2_core::permission::CARDS_CONTRACT };
    view::Seen::new(viewer, asked)
}

/// The 409 for a tap on a card that is no longer waiting (another viewer,
/// the CLI or Settings decided first; a view that missed the frame): it
/// says who decided what and when, and carries the card as it is now, as
/// the asking person may see it (`params` and `session_author` name them),
/// so the client updates it in place. Never silent.
pub(super) fn card_not_pending_response(
    params: &HashMap<String, String>,
    session_author: &str,
    resolved: &ResolvedOverlay,
    card_id: &str,
) -> CliResponse {
    let conversation_id = resolved.conversation_id.as_str();
    let stored = overlay::get_thread_doc(conversation_id, card_id).ok().flatten();
    let seq = k2_core::overlay::store::thread_seq_of(conversation_id, card_id).ok().flatten();
    let reader = reader_seen(params, session_author);
    let doc = stored.as_ref().map(|d| reader.doc(d).into_owned());
    let given = guest_lines::given_back(stored.as_ref(), Some(&resolved.project_id), &reader);
    let hint = match (stored.as_ref(), doc.as_ref()) {
        (Some(s), Some(d)) => closed_card_words_as_shown(s, d),
        _ => "this card was already answered or dismissed".to_string(),
    };
    let guest = given.is_some();
    let mut body = serde_json::json!({
        "ok": false,
        "error": { "code": "card_not_pending", "hint": hint },
        "id": card_id,
        "seq": seq,
        "conversation_id": conversation_id,
        "doc": given.unwrap_or_else(|| serde_json::json!(doc)),
    });
    guest_lines::scrub(guest, &resolved.project_id, &mut body);
    CliResponse { status: "409 Conflict", content_type: "application/json", body: body.to_string() }
}

/// The 409 for an answer to a plain card that is no longer pending. A card
/// whose time ran out (the expiry sweep closed it before this answer, so
/// check-on-touch found nothing due) says so, "This card expired at …", as
/// an action card does; any other close keeps the generic words.
pub(super) fn expired_or_not_pending(conversation_id: &str, card_id: &str) -> CliResponse {
    match overlay::get_thread_doc(conversation_id, card_id) {
        Ok(Some(doc)) if doc.choice.as_ref().is_some_and(|c| c.status == "expired") => {
            error_json("409 Conflict", "card_not_pending", closed_card_words(&doc))
        }
        _ => card_error(overlay::CardError::refused(overlay::CARD_NOT_PENDING)),
    }
}
