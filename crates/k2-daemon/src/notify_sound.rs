//! The desktop sound half of `/cli/notify/prefs` (0.47.7): each person's own
//! choices, per agent and for the whole server (`k2_core::notify_sound`). No
//! route of its own: `notify_routes` reads and writes these beside the phone
//! pushes, on the caller's own record only.
//!
//! - `GET /cli/notify/prefs` adds `sound` (the person's server-wide choices,
//!   null = not chosen, and the shared `default` they then follow) and, per
//!   workspace, `sound` (does it make a sound for me) with `soundSource`
//!   (`user` | `all` | `default`).
//! - `POST /cli/notify/prefs` takes `workspace.sound` and `sound: {all, when,
//!   tone, volume}`.
//! - `GET /cli/notify/admin` adds the shared default (`soundDefault`, and
//!   `sound` per workspace default). It never shows another person's choices.
//!
//! The shared default keeps its own writers: `POST /cli/workspace/set
//! {completion_sound_enabled}` and the `completionSound*` settings, both
//! Admin or Owner. From a Member, that workspace write is an older app's bell
//! ([`member_write`]): it becomes their own choice for that agent.

use crate::cli_response::CliResponse;
use k2_core::connect_users::Role;
use k2_core::notify_sound::{self, Shared, SoundPrefs, When};
use rusqlite::Connection;

/// The shared server settings an unset choice follows, as
/// `POST /cli/settings/update` names them.
pub const SHARED_KEYS: &[&str] = &["completionSoundEnabled", "completionSound", "completionSoundVolume"];

/// The workspace's shared switch, as `POST /cli/workspace/set` names it.
pub const SHARED_FIELD: &str = "completion_sound_enabled";

/// The server's shared sound settings (read before the database is locked).
pub fn shared() -> Shared {
    Shared::of(&k2_core::app_settings::load())
}

pub fn shared_json(s: &Shared) -> serde_json::Value {
    serde_json::json!({ "on": s.on, "when": When::DEFAULT.as_wire(), "tone": s.tone, "volume": s.volume })
}

/// The person's `sound` block.
pub fn own_json(p: &SoundPrefs, s: &Shared) -> serde_json::Value {
    serde_json::json!({
        "all": p.all,
        "when": p.when.map(When::as_wire),
        "tone": p.tone,
        "volume": p.volume,
        "default": shared_json(s),
    })
}

/// Add one workspace's effective sound to its row.
pub fn add_to_row(row: &mut serde_json::Value, p: &SoundPrefs, s: &Shared, project_id: &str, workspace_on: bool) {
    let (on, source) = p.effective(project_id, s, workspace_on);
    row["sound"] = serde_json::json!(on);
    row["soundSource"] = serde_json::json!(source.as_wire());
}

/// The words of a write for the audit line.
pub fn audit_words(c: &notify_sound::ServerChange) -> String {
    fn word<T>(v: &Option<Option<T>>, name: &str, show: impl Fn(&T) -> String) -> Option<String> {
        v.as_ref().map(|v| format!("sound.{name}={}", v.as_ref().map_or_else(|| "reset".into(), show)))
    }
    [
        word(&c.all, "all", |b| if *b { "on".into() } else { "off".into() }),
        word(&c.when, "when", |w| w.as_wire().to_string()),
        word(&c.tone, "tone", String::clone),
        word(&c.volume, "volume", u8::to_string),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

/// The answer to a Member login's `POST /cli/workspace/set` that names a
/// switch they can't change (`field`). An app from before 0.47.7 sends its
/// bell there, meaning "for me": that one write is kept as their own choice.
/// Anything else is the usual 403, with nothing written.
///
/// Route, shape and role tell it apart: the bell sends that one field alone,
/// and a newer app sends a Member's choice to `/cli/notify/prefs`. An Admin's
/// or the Owner's never comes here: it changes the default, from any app.
pub async fn member_write(query: &str, body: &[u8], field: &str, role: Role) -> CliResponse {
    let login = crate::routes::http::extract_token(query).and_then(k2_core::connect_users::validate_session);
    if let (Role::Member, Some(login)) = (role, login) {
        let body = body.to_vec();
        match crate::rt::spawn_blocking(move || older_apps_bell(&login, &body)).await {
            Ok(Some(r)) => return r,
            Ok(None) => {}
            Err(e) => {
                return CliResponse {
                    status: "500 Internal Server Error",
                    content_type: "application/json",
                    body: serde_json::json!({ "error": format!("worker join: {e}") }).to_string(),
                }
            }
        }
    }
    crate::workspace_routes::agent_switch_role_required(field, role)
}

/// `None`: not the bell's write (another field beside it, no workspace).
fn older_apps_bell(login: &str, body: &[u8]) -> Option<CliResponse> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let fields = v.get("fields")?.as_object().filter(|f| f.len() == 1)?;
    let sent = fields.get(SHARED_FIELD)?;
    let on = match sent {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(s) if s == "1" => true,
        serde_json::Value::String(s) if s == "0" => false,
        _ => return Some(CliResponse::bad_request(format!("{SHARED_FIELD} must be '0' or '1', got {sent}"))),
    };
    let path = crate::workspace_msg::resolve_workspace(v.get("project")?.as_str()?)?;
    let id = crate::agent_runtime_choice::id_of_path(&path)?;
    // The caller's own record, checked and audited as the newer app's write.
    let own = serde_json::json!({ "workspace": { "projectId": id, "sound": on } }).to_string();
    let r = crate::notify_routes::handle(true, crate::notify_routes::PREFS_PATH, own.as_bytes(), &crate::notify_routes::Actor::login(login));
    if r.status != "200 OK" {
        return Some(r);
    }
    Some(CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "changed": true,
            "path": path,
            "ownChoice": true,
            "actions": [{ "field": SHARED_FIELD, "status": "done", "value": if on { "1" } else { "0" }, "reason": "kept as your own choice" }],
        })
        .to_string(),
    ))
}

/// Migration 0365 ran (the `notify-sound-v1` feature).
pub fn ready(conn: &Connection) -> bool {
    notify_sound::tables_exist(conn)
}

#[cfg(test)]
#[path = "notify_sound_tests.rs"]
mod tests;
