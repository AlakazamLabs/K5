//! Tells the Owners that logins of one App have one address in letters of
//! another case: to most eyes that is one person, and here it is two logins.
//! Found when a trusted issuer's token names the address, and told once for each
//! state of these logins: one of them may be switched off later. Beside a sign-in it
//! is looked for every ten minutes, so a state may be told that much later.
//!
//! The notice names the logins, the App's record their ids; neither the address.

use std::collections::HashSet;
use std::sync::Mutex;

use k2_core::brand::CLI_NAME;
use k2_core::deploy::audit;
use k2_core::skin::{self, compat::AppUser, NoSignIn};
use serde_json::{json, Value};

/// The line in the App's record.
const TOLD: &str = "app_user_logins_alike_told";
const TITLE: &str = "Two logins of an App differ only in how their address is written";

/// What was told since the start: a token comes with every request.
static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Tell of these logins if there is more than one. Never keeps anybody from
/// signing in: what couldn't be told is tried again with the next token.
pub(super) fn tell<'a>(app_id: &str, service_id: &str, logins: impl IntoIterator<Item = &'a AppUser>, now: i64) {
    let mut logins: Vec<&AppUser> = logins.into_iter().collect();
    if logins.len() < 2 {
        return;
    }
    logins.sort_by(|a, b| a.id.cmp(&b.id));
    if let Err(e) = told(app_id, service_id, &logins, now) {
        k2_core::log_debug!("[compat] {app_id}: notice of logins alike: {e}");
    }
}

fn told(app_id: &str, service_id: &str, logins: &[&AppUser], now: i64) -> Result<(), String> {
    let states: Vec<&str> = logins.iter().map(|u| state(service_id, u, now)).collect();
    let key = json!({ "logins": logins.iter().zip(&states).map(|(u, s)| json!({ "id": u.id, "state": s })).collect::<Vec<Value>>() });
    // Marked before it is told and unmarked if that fails: nobody waits for a
    // notice that somebody else is filing.
    let mine = format!("{app_id} {key}");
    if !SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(mine.clone()) {
        return Ok(());
    }
    let done = file(app_id, logins, &states, &key);
    if done.is_err() {
        SAID.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).remove(&mine);
    }
    done
}

fn file(app_id: &str, logins: &[&AppUser], states: &[&str], key: &Value) -> Result<(), String> {
    let recorded = {
        let h = k2_core::db::shared();
        let c = h.lock();
        audit::list_for(&c, audit::SUBJECT_APP, app_id, i64::MAX as usize).map_err(|e| e.to_string())?.iter().any(|r| r.event == TOLD && r.payload == *key)
    };
    if !recorded {
        let names: Vec<(&str, &str)> = logins.iter().map(|u| u.username.as_str()).zip(states.iter().copied()).collect();
        crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], super::super::runtime_notes::AGENT_NAME, TITLE, &body(app_id, &names))?;
        let h = k2_core::db::shared();
        let c = h.lock();
        audit::append(&c, audit::SUBJECT_APP, app_id, TOLD, "system", None, key).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Can this login sign in to the App at `now`? As the token's sign-in asks it, and
/// where that has no answer, nothing is said that may be false.
fn state(service_id: &str, u: &AppUser, now: i64) -> &'static str {
    match skin::vouched_sign_in(&u.id, service_id, now) {
        Ok(Ok(_) | Err(NoSignIn::Tied(_))) => "can sign in",
        Ok(Err(NoSignIn::NoLogin)) => "is switched off",
        Ok(Err(NoSignIn::TestGuest(_))) => "can't sign in: a test guest past its end, or another App's",
        Ok(Err(NoSignIn::RoleGone)) => "can't sign in: its role on the App no longer exists",
        Err(_) => "is there too; whether it can sign in couldn't be read",
    }
}

fn body(app_id: &str, logins: &[(&str, &str)]) -> String {
    let list: String = logins.iter().map(|(name, state)| format!("- **{name}** {state}\n")).collect();
    format!(
        "The addresses of these logins of **{app_id}** differ only in capital and small letters:\n\n{list}\n\
         Each is a login of its own: switching one off leaves the other as it is. If they are one person, keep one and remove the other \
         (`{CLI_NAME} app guest list {app_id}` lists them)."
    )
}
