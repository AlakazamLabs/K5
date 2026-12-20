//! A step taken once per server, marked in the settings file.

use std::fs;

use super::{settings_file, settings_lock, write_settings_file};

/// Mark a one-time step done in the settings file, under `key`. `Ok(true)`:
/// this call marked it, so the step is the caller's to take now. `Ok(false)`:
/// it was marked before, or there is no settings file to mark (a server that
/// never saved a setting); nothing was written then. Every other key stays.
pub fn mark_once(key: &str) -> Result<bool, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(false);
    };
    if obj.get(key) == Some(&serde_json::Value::Bool(true)) {
        return Ok(false);
    }
    obj.insert(key.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(true)
}
