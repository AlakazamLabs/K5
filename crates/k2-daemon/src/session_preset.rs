//! Which agent preset a session was started from.
//!
//! Two presets may run the same program (`npx`, `python3`, a built-in's CLI
//! with other settings), so a live session's program doesn't say which one
//! it is. Both spawn doors record the preset the caller resolved, and
//! whatever is the preset's own (its message keys, its ready rule) is looked
//! up by it.
//!
//! The k2-ptyd meta carries it over a daemon restart ([`META_KEY`]). A
//! session with no record (an explicit command, an older daemon's session)
//! is looked up by its program, as before.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::inject_flow::InjectStep;
use k2_core::session::SessionId;
use k2_core::workspace::provider_resume::{resolve_injection_profile, InjectionProfile};

use crate::awareness_ws::HandlerResult;
use crate::session_lookup::LiveSession;
use crate::v2_spawn::SpawnRequest;

/// The k2-ptyd meta key an adopted session's preset is read back from.
pub const META_KEY: &str = "preset_id";

static PRESETS: Mutex<Option<HashMap<SessionId, String>>> = Mutex::new(None);

/// Record that session `id` started from `preset` (`None`: nothing known).
pub fn record(id: SessionId, preset: Option<&str>) {
    let Some(preset) = preset.filter(|p| !p.is_empty()) else { return };
    let mut g = PRESETS.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(id, preset.to_string());
}

/// The preset session `id` started from, when K2 knows.
pub fn of(id: &SessionId) -> Option<String> {
    let g = PRESETS.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).cloned())
}

/// The session ended (`v2_session_map::unregister`).
pub fn forget(id: &SessionId) {
    let mut g = PRESETS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
}

/// The preset in an adopted session's k2-ptyd meta.
pub fn from_meta(meta: &serde_json::Value) -> Option<&str> {
    meta.get(META_KEY).and_then(serde_json::Value::as_str)
}

/// The keys that send a message to `live`: its own preset's when it is a
/// custom one, else its program's.
pub fn message_keys(live: &LiveSession) -> Result<Vec<InjectStep>, String> {
    k2_core::db_ops::resolve_inject_flow_for_session(of(&live.session_id()).as_deref(), live.command().as_deref())
}

/// When `live` (running `provider`, `""` for one K2 doesn't know) is ready
/// to be typed into: what its own preset declares when it is a custom one,
/// else the provider's.
pub fn ready_profile(live: &LiveSession, provider: &str) -> InjectionProfile {
    let declared = of(&live.session_id()).and_then(|id| match k2_core::db_ops::presets_get(&id) {
        Ok(p) => p.filter(|p| p.is_built_in == 0).and_then(|p| p.readiness),
        Err(e) => {
            k2_core::log_debug!("[session-preset] {id} can't be read ({e}); using the program's ready rule");
            None
        }
    });
    resolve_injection_profile(declared.as_deref(), provider)
}

/// `code` of the refusal when a tab names a preset that isn't here any more.
pub const PRESET_GONE: &str = "preset_gone";

fn gone(id: &str) -> HandlerResult {
    HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({
            "error": PRESET_GONE,
            "message": "This model was removed from this server, so nothing was started. Choose another one.",
            "preset": id,
        })
        .to_string(),
    }
}

/// A person opens a tab from a preset ([`SpawnRequest::preset_id`]): give
/// the start what that preset's row says. This is the one place a preset's
/// environment enters a tab.
///
/// A custom preset's row decides, not the client's copy of it: a command
/// that isn't the row's any more is replaced by the row's. Arguments a client added after
/// the preset's own (a resume, a prompt) stay. The row's environment is an
/// Owner's or Admin's, as it is in the workspace's main chat: it reaches the
/// program whoever opened the tab, and its `k2v://` references resolve,
/// unless an agent made the request. A value the request itself sets wins.
///
/// With no command the tab reattaches or comes back by its saved row, so the
/// preset is left out.
pub(crate) fn give_tab(req: &mut SpawnRequest) -> Result<(), HandlerResult> {
    let id = req.preset_id.take().map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let asked = req.command.as_deref().map(str::trim).filter(|c| !c.is_empty());
    let (Some(id), Some(asked)) = (id, asked) else { return Ok(()) };
    let row = match k2_core::db_ops::presets_get(&id) {
        Ok(Some(row)) => row,
        Ok(None) => return Err(gone(&id)),
        Err(e) => {
            return Err(HandlerResult {
                status: "500 Internal Server Error",
                body: serde_json::json!({ "error": format!("the model {id} can't be read: {e}") }).to_string(),
            })
        }
    };
    let (program, args) = k2_core::workspace::agent_resolve::parse_command_string(&row.command);
    if row.is_built_in != 0 {
        // A built-in starts exactly as the client asks; only the
        // environment a person gave it is added, to its own program.
        if asked == program {
            req.preset_id = Some(id);
            set_env(req, &row);
        }
        return Ok(());
    }
    let same = asked == program && req.args.as_deref().unwrap_or(&[]).starts_with(&args);
    if !same {
        k2_core::log_debug!("[session-preset] {}: the client's copy of preset {id} is old; starting it as it is now", req.agent_name);
        req.command = Some(program);
        req.args = Some(args);
    }
    req.preset_id = Some(id);
    set_env(req, &row);
    Ok(())
}

/// The environment of the preset a tab already started from, for the start
/// that replaces it (a refresh). A preset that is gone gives none.
pub(crate) fn keep_env(req: &mut SpawnRequest) {
    let Some(id) = req.preset_id.clone() else { return };
    match k2_core::db_ops::presets_get(&id) {
        Ok(Some(row)) => set_env(req, &row),
        Ok(None) => k2_core::log_debug!("[session-preset] {}: preset {id} is gone; no environment from it", req.agent_name),
        Err(e) => k2_core::log_debug!("[session-preset] {}: preset {id} can't be read ({e}); no environment from it", req.agent_name),
    }
}

/// Values are never logged.
fn set_env(req: &mut SpawnRequest, row: &k2_core::db::schema::AgentPreset) {
    let Some(preset) = k2_core::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id) else { return };
    let preset: HashMap<String, String> = preset.into_iter().collect();
    let by_agent = crate::agent_runtime_choice::by_agent_now();
    let env = req.env.get_or_insert_with(HashMap::new);
    for (k, v) in &preset {
        if env.contains_key(k) {
            continue;
        }
        env.insert(k.clone(), v.clone());
        if !by_agent {
            req.owner_env.insert(k.clone(), v.clone());
        }
    }
    req.preset_env = Some(preset);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sessions_preset_is_kept_until_it_ends_and_read_back_from_the_meta() {
        let (a, b) = (SessionId::new(), SessionId::new());
        record(a, Some("qwen"));
        record(b, None);
        assert_eq!(of(&a).as_deref(), Some("qwen"));
        assert_eq!(of(&b), None, "an explicit command has none");
        forget(&a);
        assert_eq!(of(&a), None);
        assert_eq!(from_meta(&serde_json::json!({ META_KEY: "qwen" })), Some("qwen"));
        assert_eq!(from_meta(&serde_json::json!({})), None, "an older daemon's session");
    }
}
