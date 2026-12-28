//! What leaves for an App guest: one view and one list.
//!
//! A guest reads its Thread through [`super::thread_items_view`]. An answer
//! that carries a line back (a closed card, a card that changed since it was
//! drawn) carries that same view of it ([`line`]), so nothing a page leaves
//! out comes back another way. Which lines are for guests is
//! [`overlay::OverlayDoc::guest_sees`]; which of them a guest may name to
//! answer or close, [`overlay::OverlayDoc::is_guest_card`].

use super::*;

/// `doc` as an App guest's page shows it; null when its page doesn't.
fn line(pass: &SkinPass, project_id: &str, doc: &overlay::OverlayDoc, seen: &crate::permission::view::Seen) -> serde_json::Value {
    let item = overlay::OverlayItem { collection: "thread".to_string(), seq: 0, id: doc.id.clone(), doc: doc.clone(), conversation_id: None };
    thread_items_view(std::slice::from_ref(&item), project_id, Some(pass), seen).get_mut(0).map(|i| i["doc"].take()).unwrap_or_default()
}

/// The line an answer carries back, as the App guest asking is given it.
/// `None`: the caller is no guest. `thread`: the workspace of the Thread
/// it is in; not known, the guest gets none.
pub(crate) fn given_back(doc: Option<&overlay::OverlayDoc>, thread: Option<&str>, seen: &crate::permission::view::Seen) -> Option<serde_json::Value> {
    let pass = request_skin()?;
    Some(match (doc, thread) {
        (Some(d), Some(t)) => line(&pass, t, d, seen),
        _ => serde_json::Value::Null,
    })
}

/// An App guest named `card_id` to answer or close it: `Some` is the answer
/// when that is no card of this Thread to a guest, the same whether the line
/// is another kind or isn't there at all.
pub(super) fn not_a_guests_card(resolved: &ResolvedOverlay, card_id: &str) -> Option<CliResponse> {
    request_skin()?;
    match overlay::get_thread_doc(&resolved.conversation_id, card_id) {
        Ok(Some(doc)) if doc.is_guest_card() => None,
        Ok(_) => Some(card_error(overlay::CardError::Refused(format!("card not found: {card_id}")))),
        Err(e) => Some(card_error(overlay::CardError::Store(e))),
    }
}

/// The lines that left a Thread, for this reader: a guest isn't told of one
/// it was never shown.
pub(super) fn removed(pass: Option<&SkinPass>, mut rows: Vec<(i64, String)>) -> Vec<(i64, String)> {
    if pass.is_some() {
        rows.retain(|(_, id)| !matches!(overlay::get_doc(id), Ok(Some(d)) if !d.guest_sees(true)));
    }
    rows
}

/// What a guest is answered, with no folder of this computer in it.
pub(super) fn scrub(guest: bool, project_id: &str, body: &mut serde_json::Value) {
    if guest {
        crate::guest_paths::GuestScrub::for_room(project_id).doc(body);
    }
}

/// `guest Dana Smith`: an App guest by the name on record here (their
/// profile's, else the full name given with the login), or `guest dana`, the
/// login, where there is none. Never a name the request brings, and always
/// with the mark: for a board and a phone, not for an agent's terminal
/// ([`super::guest_stamp`]).
pub(crate) fn guest_shown_name(pass: &SkinPass) -> String {
    let on_record = pass.principal_id.as_deref().and_then(|p| k2_core::skin::app_push::principal_chat_name(p).ok().flatten());
    let name = on_record.and_then(|n| k2_core::skin::profile::clean_name(&workspace_msg::clean_inline(&n), 60));
    workspace_msg::guest_label(&name.unwrap_or_else(|| skin_from_stamp(pass)))
}
