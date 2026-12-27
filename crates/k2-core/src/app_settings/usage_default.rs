//! The usage switches' defaults, beside [`super`]'s other one-time default
//! passes: the 0.47.5 move to "one usage record per token by default"
//! (`usageSingleRecord`), and the 0.47.7 move to "Show Antigravity limits"
//! on by default on macOS too (`usageAntigravityLimits`).
//!
//! Why one record per token is on: the daemon tests prove a woken pane's
//! replayed snapshot, two panes taking turns on one token, and a session
//! that started before a switch can't move the number; a real reset still
//! reads 0; and a vendor check that overlapped a switch is never stored
//! (`usage_store_tests`, `usage_live_single_tests`, `usage_refresh_tests`).
//! Off = the old path (the shared file plus the per-token row), still
//! served and tested with the switch off; it retires one release after
//! this default ships.
//!
//! "Show Antigravity limits" (`usageAntigravityLimits`, research-antigravity-usage-v1
//! §4A): the daemon runs the person's own `agy usage --json` (agy 1.5.22+)
//! at most every 15 minutes, as the person, with their own sign-in, and
//! shows the 5-hour and weekly limits in the usage bar. Never Google's
//! endpoints, never agy's token. On by default everywhere, as T3 Code does
//! ([`default_antigravity_limits`]); the Owner turns it on or off. Air-gap
//! still wins. "Read Antigravity token history" (`usageAntigravityTokens`,
//! §4B): the token ledger reads agy's per-conversation SQLite files on this
//! computer (read-only) for the tokens page. Off by default; the Owner
//! turns it on (an agent asks with an Admin card).
//!
//! Each pass has its own key (`usageSingleRecordDefaultApplied`,
//! `usageAntigravityLimitsDefaultApplied`). While it is true, nothing but
//! a person changes that switch again, so an owner's off sticks.

use std::fs;

use super::{settings_file, settings_lock, write_settings_file};

/// "Show Antigravity limits" starts on everywhere, as T3 Code does
/// (macOS too from 0.47.7; it was off there from 0.47.4 to 0.47.6).
pub fn default_antigravity_limits() -> bool {
    true
}

/// The settings key that records the 0.47.5 one-usage-record pass.
pub const USAGE_SINGLE_RECORD_DEFAULT_KEY: &str = "usageSingleRecordDefaultApplied";

/// The settings key that records the 0.47.7 Antigravity limits pass.
pub const ANTIGRAVITY_LIMITS_DEFAULT_KEY: &str = "usageAntigravityLimitsDefaultApplied";

/// What a one-time "on by default" pass found and did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageDefaultPass {
    /// No settings file (or one that isn't a JSON object): on by the
    /// default. Nothing written.
    NoFile,
    /// The pass ran before, or a person set the switch: nothing touched.
    AlreadyApplied,
    /// Stored on already, or not stored (it reads the default, on): marked.
    KeptOn,
    /// Stored off where only a person could have stored it: kept, marked.
    KeptOff,
    /// Stored off where a save wrote the old default: turned on, once.
    TurnedOn,
}

/// The 0.47.5 pass's name for [`UsageDefaultPass`].
pub type UsageSingleRecordDefault = UsageDefaultPass;

/// The 0.47.5 one-time move to "one usage record per token by default"
/// for a server that already has a settings file. Called at daemon boot,
/// before the setting is synced into the gate. Every save before 0.47.5
/// wrote `usageSingleRecord: false` (the old default), and no audit line
/// records a person's choice, so a stored off can't be told from "never
/// touched": it turns on, once; [`USAGE_SINGLE_RECORD_DEFAULT_KEY`] is
/// written in the same write, and while it is true this does nothing
/// again, so a later off from the owner sticks. Every other key is left
/// as it was.
pub fn apply_usage_single_record_default() -> Result<UsageDefaultPass, String> {
    turn_on_once("usageSingleRecord", USAGE_SINGLE_RECORD_DEFAULT_KEY, true)
}

/// The 0.47.7 one-time move to "Show Antigravity limits" on by default on
/// macOS too, for a server that already has a settings file. Called at
/// daemon boot, before the switch is synced into the poller.
///
/// On a Mac, every settings save from 0.47.4 to 0.47.6 wrote
/// `usageAntigravityLimits: false` (the Mac default then), and nothing
/// records whether a person chose it, so a stored off can't be told from
/// "never touched": as the 0.47.5 one-usage-record pass did, it turns on,
/// once. Elsewhere the default was always on, so a stored off is a
/// person's and stays. [`ANTIGRAVITY_LIMITS_DEFAULT_KEY`] is written in the
/// same write; while it is true this does nothing again, so a later off
/// from the owner sticks. Air-gap and `K2_SUBSCRIPTION_PROBE=deny` still
/// keep agy from running whatever the switch says.
pub fn apply_antigravity_limits_default() -> Result<UsageDefaultPass, String> {
    apply_antigravity_limits_default_for(cfg!(target_os = "macos"))
}

/// [`apply_antigravity_limits_default`] as on a Mac (`mac`) or elsewhere.
pub(super) fn apply_antigravity_limits_default_for(mac: bool) -> Result<UsageDefaultPass, String> {
    turn_on_once("usageAntigravityLimits", ANTIGRAVITY_LIMITS_DEFAULT_KEY, mac)
}

/// Turn `setting` on once and mark `marker`, unless `marker` is true. A
/// stored off turns on only when `off_was_a_default` (a save wrote it).
fn turn_on_once(setting: &str, marker: &str, off_was_a_default: bool) -> Result<UsageDefaultPass, String> {
    let _guard = settings_lock().lock();
    let file = settings_file();
    let raw = match fs::read_to_string(&file) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(UsageDefaultPass::NoFile),
        Err(e) => return Err(format!("read {file:?}: {e}")),
    };
    let Ok(serde_json::Value::Object(mut obj)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(UsageDefaultPass::NoFile);
    };
    if obj.get(marker) == Some(&serde_json::Value::Bool(true)) {
        return Ok(UsageDefaultPass::AlreadyApplied);
    }
    super::on_disk::switch_reads(&obj, setting)?;
    let outcome = match obj.get(setting).and_then(serde_json::Value::as_bool) {
        Some(true) => UsageDefaultPass::KeptOn,
        Some(false) if !off_was_a_default => UsageDefaultPass::KeptOff,
        // Not stored: the serde default is on, so it reads on already.
        None if !off_was_a_default => UsageDefaultPass::KeptOn,
        _ => UsageDefaultPass::TurnedOn,
    };
    if outcome != UsageDefaultPass::KeptOff {
        obj.insert(setting.to_string(), serde_json::Value::Bool(true));
    }
    obj.insert(marker.to_string(), serde_json::Value::Bool(true));
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj)).map_err(|e| format!("serialize settings: {e}"))?;
    write_settings_file(&json)?;
    Ok(outcome)
}

/// A person who sets either switch in a settings write has chosen: its
/// pass never touches it again.
pub(super) fn mark_a_persons_choice(partial: &mut serde_json::Value) {
    for (setting, marker) in [("usageSingleRecord", USAGE_SINGLE_RECORD_DEFAULT_KEY), ("usageAntigravityLimits", ANTIGRAVITY_LIMITS_DEFAULT_KEY)] {
        if partial.get(setting).is_some() {
            if let Some(obj) = partial.as_object_mut() {
                obj.insert(marker.to_string(), serde_json::Value::Bool(true));
            }
        }
    }
}
