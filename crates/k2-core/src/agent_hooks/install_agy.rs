//! Antigravity (`agy`): its `hooks.json`, a file of named hooks.
//!
//! `~/.gemini/config/hooks.json` maps a hook's name to its events: the tool
//! events take matcher groups (`[{matcher, hooks: [{type, command,
//! timeout}]}]`), the others a flat list of handlers. agy parses the file
//! strictly, so only documented events go in. This build's entry is one
//! named hook ([`entry_name`]); a handler is this build's when its command
//! runs this build's `notify.sh` ([`Owner::owns_command`]), wherever it
//! stands. Every other name, and every other handler in a mixed entry, is
//! kept as it is.
//!
//! agy waits for each hook and reads its output as JSON: before 1.5.30 a
//! `PreToolUse` that printed `{}` refused the tool, and before 1.4.3 a
//! `PostToolUse` that printed nothing marked the tool failed. So this build
//! installs from [`FLOOR`] on only, and its command prints `{}` after
//! `notify.sh` (which prints nothing): agy goes on as if no hook were there.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{hook_command, parse_version, EditError, Owner};
use crate::agent_hooks::envelope::HookSource;

/// The events this build registers: model calls and tool calls say agy
/// works, `Stop` that its turn is over (and why).
pub const EVENTS: &[&str] = &["PreInvocation", "PreToolUse", "PostToolUse", "Stop"];

/// The tool events, which take matcher groups.
const TOOL_EVENTS: &[&str] = &["PreToolUse", "PostToolUse"];

/// The first agy whose hooks never turn this build's `{}` into a refusal.
pub const FLOOR: (u32, u32, u32) = (1, 5, 30);

/// Seconds agy gives the hook (its default is 30; it waits for it).
pub const TIMEOUT_SECS: u64 = 5;

/// `~/.gemini/config/hooks.json`, the user's own (the one `/hooks` writes).
pub fn hooks_path(home: &Path) -> PathBuf {
    home.join(".gemini").join("config").join("hooks.json")
}

/// The name of this build's entry: its home folder's (`.k5` → `k5-activity`).
pub fn entry_name(owner: &Owner) -> String {
    format!("{}-activity", owner.home_dir.trim_start_matches('.'))
}

/// Why this build installs no Antigravity hook here, if it doesn't: on
/// Windows agy runs hook commands with `cmd.exe`, where the `{}` wrapper's
/// shell words don't run; none until that is proven.
pub fn unsupported_here() -> Option<&'static str> {
    cfg!(windows).then_some("not installed on Windows yet")
}

/// Whether `version` (`agy --version`) is one this build installs into.
pub fn supported(version: Option<&str>) -> Option<bool> {
    version.and_then(parse_version).map(|v| v >= FLOOR)
}

/// The command agy runs: `notify.sh` as for the other CLIs, then `{}`.
pub fn command(script: &Path) -> String {
    format!("{}; printf '{{}}'", hook_command(script, HookSource::Agy, None))
}

/// This build's entry, with `command` on every event.
pub fn entry(command: &str) -> Value {
    let handler = json!({ "type": "command", "command": command, "timeout": TIMEOUT_SECS });
    let mut spec = Map::new();
    for event in EVENTS {
        let list = if TOOL_EVENTS.contains(event) {
            json!([{ "matcher": "*", "hooks": [handler.clone()] }])
        } else {
            json!([handler.clone()])
        };
        spec.insert(event.to_string(), list);
    }
    Value::Object(spec)
}

/// Make the file hold exactly this build's `entry` under `name` (none:
/// uninstall), in place. Returns how many extra copies of this build's
/// handlers were dropped (more than one per event).
pub(super) fn apply(root: &mut Map<String, Value>, name: &str, entry: Option<&Value>, owner: &Owner) -> Result<usize, EditError> {
    // A person who switched this build's hook off (`/hooks`) keeps it off.
    let off = root.get(name).and_then(|v| v.get("enabled")).and_then(Value::as_bool) == Some(false);
    let mut found: Map<String, Value> = Map::new();
    let names: Vec<String> = root.keys().cloned().collect();
    for key in names {
        let Some(spec) = root.get_mut(&key).and_then(Value::as_object_mut) else { continue };
        let mut had = false;
        let events: Vec<String> = spec.keys().filter(|e| *e != "enabled").cloned().collect();
        for event in events {
            let Some(list) = spec.get_mut(&event).and_then(Value::as_array_mut) else { continue };
            let n = strip(list, owner);
            if n > 0 {
                had = true;
                let seen = found.get(&event).and_then(Value::as_u64).unwrap_or(0);
                found.insert(event.clone(), json!(seen + n as u64));
                if list.is_empty() {
                    spec.remove(&event);
                }
            }
        }
        // A hook left with nothing but its switch was this build's.
        if had && spec.keys().all(|e| e == "enabled") {
            root.remove(&key);
        }
    }
    if let Some(entry) = entry {
        // Somebody else's hook under this build's name: not ours to replace.
        if root.contains_key(name) {
            return Err(EditError::Unreadable);
        }
        let mut entry = entry.clone();
        if off {
            entry["enabled"] = Value::Bool(false);
        }
        root.insert(name.to_string(), entry);
    }
    Ok(found.values().filter_map(Value::as_u64).map(|n| n.saturating_sub(1) as usize).sum())
}

/// Drop this build's handlers from one event's list: flat handlers, or
/// handlers in matcher groups (a group left empty goes). How many went.
fn strip(list: &mut Vec<Value>, owner: &Owner) -> usize {
    let ours = |h: &Value| h.get("command").and_then(Value::as_str).is_some_and(|c| owner.owns_command(c));
    let mut gone = 0;
    list.retain_mut(|item| {
        if let Some(hooks) = item.get_mut("hooks").and_then(Value::as_array_mut) {
            let before = hooks.len();
            hooks.retain(|h| !ours(h));
            gone += before - hooks.len();
            return before == hooks.len() || !hooks.is_empty();
        }
        if ours(item) {
            gone += 1;
            return false;
        }
        true
    });
    gone
}

/// The events that hold one of this build's handlers, sorted.
pub(super) fn events(root: &Value, owner: &Owner) -> Vec<String> {
    let ours = |h: &Value| h.get("command").and_then(Value::as_str).is_some_and(|c| owner.owns_command(c));
    let mut out: Vec<String> = Vec::new();
    for spec in root.as_object().into_iter().flat_map(|m| m.values()).filter_map(Value::as_object) {
        for (event, list) in spec {
            let has = list.as_array().is_some_and(|l| {
                l.iter().any(|item| match item.get("hooks").and_then(Value::as_array) {
                    Some(hooks) => hooks.iter().any(ours),
                    None => ours(item),
                })
            });
            if has && !out.contains(event) {
                out.push(event.clone());
            }
        }
    }
    out.sort();
    out
}
