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
//! Admin or Owner.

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

/// Migration 0365 ran (the `notify-sound-v1` feature).
pub fn ready(conn: &Connection) -> bool {
    notify_sound::tables_exist(conn)
}

#[cfg(test)]
#[path = "notify_sound_tests.rs"]
mod tests;
