//! Tells the Owners, once for each App, which of its logins come in with a trusted
//! issuer's token though they are tied to another workspace than the App's. Our own
//! sign-in refuses them, and the next big version refuses them here too.
//!
//! The notice names the logins, the App's record their ids; neither an address.

use std::collections::HashSet;
use std::sync::Mutex;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::deploy::audit;
use k2_core::skin;
use serde_json::json;

/// The line in the App's record.
const TOLD: &str = "app_user_logins_tied_told";
const TITLE: &str = "Logins of an App that the next big version will refuse";

/// The Apps told of, or looked up as told, since the start: a token comes with
/// every request.
static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Tell of this App's tied logins, if that never happened. Keeps nobody from signing
/// in: what couldn't be told is tried again with the next such token.
pub(super) fn tell(app_id: &str, service_id: &str, now: i64) {
    // Marked before it is told and unmarked if that fails: nobody waits for a notice
    // that somebody else is filing.
    if !SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(app_id.to_string()) {
        return;
    }
    if let Err(e) = file(app_id, service_id, now) {
        SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(app_id);
        k2_core::log_debug!("[compat] {app_id}: notice of tied logins: {e}");
    }
}

fn file(app_id: &str, service_id: &str, now: i64) -> Result<(), String> {
    let db = k2_core::db::shared();
    if audit::has_event(&db.lock(), audit::SUBJECT_APP, app_id, TOLD).map_err(|e| e.to_string())? {
        return Ok(());
    }
    let logins = skin::tied_elsewhere(service_id, now)?;
    if logins.is_empty() {
        return Err("none is left".into());
    }
    let names: Vec<&str> = logins.iter().map(|(_, name)| name.as_str()).collect();
    crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], super::super::runtime_notes::AGENT_NAME, TITLE, &body(app_id, &names))?;
    let ids: Vec<&str> = logins.iter().map(|(id, _)| id.as_str()).collect();
    audit::append(&db.lock(), audit::SUBJECT_APP, app_id, TOLD, "system", None, &json!({ "logins": ids })).map_err(|e| e.to_string())?;
    Ok(())
}

fn body(app_id: &str, names: &[&str]) -> String {
    let list: String = names.iter().map(|n| format!("- **{n}**\n")).collect();
    format!(
        "These logins of **{app_id}** come in with an outside sign-in, though they are tied to another workspace than the App's:\n\n{list}\n\
         For now that goes on. From the next big version of {PRODUCT_NAME} on they are refused. If somebody should stay, give them a login of their own \
         on this App (`{CLI_NAME} app guest list {app_id}` lists its logins)."
    )
}

/// As after a restart (tests).
#[cfg(test)]
pub(super) fn forget_said() {
    *SAID.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
