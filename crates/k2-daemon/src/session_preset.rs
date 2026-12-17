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

use crate::session_lookup::LiveSession;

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
