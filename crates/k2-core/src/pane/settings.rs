//! The agent pane's two settings in `settings.json` (S5a, S8a):
//! [`PaneSettings`], flattened into [`AppSettings`] (its keys sit at the
//! top of the file), with the silence window's getters and
//! limits and the read path for `useAgentPane`.

use crate::app_settings::AppSettings;
use serde::{Deserialize, Serialize};

/// The agent pane's fields of [`AppSettings`] (`#[serde(flatten)]`: the
/// wire names are `useAgentPane` and `paneSilenceWindowHours`, at the top
/// level).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PaneSettings {
    /// S8a (§8): which providers use the agent pane on this server, keyed by
    /// the pane's provider id (`grok`, `agy`, `claude`, `codex`;
    /// [`crate::pane::toggle::PROVIDERS`]). Only `true` is kept: a missing
    /// key is off, the default for all. Changed only by `POST
    /// /cli/pane/provider` (the generic settings write refuses the key);
    /// [`crate::app_settings::update`] refuses an unknown provider and
    /// `true` for one the pane can't run yet. On disk, anything but `true`
    /// reads as off ([`de_use_agent_pane`]). Wire name `useAgentPane`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "de_use_agent_pane")]
    pub use_agent_pane: std::collections::BTreeMap<String, bool>,
    /// S5a (PRD §6.3a): a pane session that sends nothing for this long
    /// while working shows as possibly stuck. At least 1
    /// ([`AppSettings::pane_silence_window_ms`]). Shown beside the
    /// idle-hours row. Defaults to 2 for old snapshots.
    #[serde(default = "default_pane_silence_window_hours")]
    pub pane_silence_window_hours: u32,
}

impl Default for PaneSettings {
    fn default() -> Self {
        PaneSettings { use_agent_pane: std::collections::BTreeMap::new(), pane_silence_window_hours: default_pane_silence_window_hours() }
    }
}

/// A settings write's pane part, checked before anything is merged
/// (`app_settings::update`'s one pane line): `useAgentPane` must name known
/// providers, never on for one the pane can't run under the write's gates
/// ([`crate::pane::toggle::validate_partial`]). What it saves keeps only
/// the `true` values ([`de_use_agent_pane`] on the merged read).
pub(crate) fn check_update(partial: &mut serde_json::Value) -> Result<(), String> {
    crate::pane::toggle::validate_partial(partial)
}

/// The agent pane's silence window (§6.3a): two hours.
fn default_pane_silence_window_hours() -> u32 {
    2
}

/// Read path for `useAgentPane`: an object's `true` values only; anything
/// else (a hand-edited file, a newer version's shape) reads as off.
fn de_use_agent_pane<'de, D>(d: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_object()
        .map(|o| o.iter().filter(|(_, on)| on.as_bool() == Some(true)).map(|(k, _)| (k.clone(), true)).collect())
        .unwrap_or_default())
}

impl AppSettings {
    /// The agent pane's silence window in whole hours, as the getters read
    /// it: at least one hour and at most [`PANE_SILENCE_WINDOW_MAX_HOURS`],
    /// whatever the settings file says.
    pub fn pane_silence_window_hours_held(&self) -> u32 {
        self.pane.pane_silence_window_hours.clamp(1, PANE_SILENCE_WINDOW_MAX_HOURS)
    }

    /// The agent pane's silence window in ms (one hour to seven days).
    pub fn pane_silence_window_ms(&self) -> i64 {
        i64::from(self.pane_silence_window_hours_held()).checked_mul(60 * 60 * 1000).unwrap_or(PANE_SILENCE_WINDOW_MAX_MS)
    }

    /// [`AppSettings::pane_silence_window_ms`] as a duration: the reaper's
    /// and the possibly-stuck note's window (PRD §6.3a).
    pub fn pane_silence_window(&self) -> std::time::Duration {
        u64::from(self.pane_silence_window_hours_held())
            .checked_mul(60 * 60)
            .map_or(std::time::Duration::from_millis(PANE_SILENCE_WINDOW_MAX_MS as u64), std::time::Duration::from_secs)
    }
}

/// The longest silence window the pane's getters give: seven days.
pub const PANE_SILENCE_WINDOW_MAX_HOURS: u32 = 7 * 24;

const PANE_SILENCE_WINDOW_MAX_MS: i64 = PANE_SILENCE_WINDOW_MAX_HOURS as i64 * 60 * 60 * 1000;

#[cfg(test)]
mod pane_silence_window_tests {
    use super::*;

    /// S5a: two hours by default (PRD §6.3a), an old settings file reads
    /// as the default, and below one hour reads as one.
    #[test]
    fn the_silence_window_defaults_to_two_hours_and_is_at_least_one() {
        let d = AppSettings::default();
        assert_eq!((d.pane.pane_silence_window_hours, d.pane_silence_window_ms()), (2, 2 * 3_600_000));
        assert_eq!(d.pane_silence_window_ms(), crate::activity::row::DEFAULT_SILENCE_WINDOW_MS);
        let mut v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["paneSilenceWindowHours"], 2, "camelCase on the wire");
        v.as_object_mut().unwrap().remove("paneSilenceWindowHours");
        let old: AppSettings = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(old.pane.pane_silence_window_hours, 2, "an older file: the default");
        v["paneSilenceWindowHours"] = serde_json::json!(0);
        let zero: AppSettings = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(zero.pane_silence_window_ms(), 3_600_000, "at least one hour");
        v["paneSilenceWindowHours"] = serde_json::json!(5);
        let five: AppSettings = serde_json::from_value(v).unwrap();
        assert_eq!(five.pane_silence_window_ms(), 5 * 3_600_000);
    }

    /// The getters themselves hold the window to one hour at least and
    /// seven days at most, whatever the file says, with no overflow at the
    /// largest value.
    #[test]
    fn the_silence_window_getters_hold_it_to_an_hour_and_seven_days() {
        let week = std::time::Duration::from_secs(7 * 24 * 3600);
        for (hours, want) in [(0u32, 3600u64), (1, 3600), (168, 7 * 24 * 3600), (169, 7 * 24 * 3600), (10_000, 7 * 24 * 3600), (u32::MAX, 7 * 24 * 3600)] {
            let s = AppSettings { pane: PaneSettings { pane_silence_window_hours: hours, ..PaneSettings::default() }, ..AppSettings::default() };
            assert_eq!(s.pane_silence_window(), std::time::Duration::from_secs(want), "{hours} h");
            assert_eq!(s.pane_silence_window_ms(), want as i64 * 1000, "{hours} h in ms");
            assert!(s.pane_silence_window() <= week && s.pane_silence_window_hours_held() >= 1);
        }
    }
}

#[cfg(test)]
mod older_file_tests {
    use crate::app_settings::AppSettings;

    /// Across an upgrade and a step back: a settings.json as 0.47.6 writes
    /// it has neither pane key. It reads here with every one of its keys
    /// as it was, and what this build saves holds them unchanged, with the
    /// pane's keys at the top beside them (`#[serde(flatten)]`, never a
    /// nested object), so a 0.47.6 reader, which ignores keys it doesn't
    /// know, reads everything else. A file that lost the pane's
    /// keys (0.47.6 drops unknown keys when it saves) reads here as the
    /// pane off for every provider and a two-hour window.
    #[test]
    fn a_settings_file_from_0_47_6_reads_and_saves_back_whole() {
        let _home = crate::test_env::TempHome::new();
        let mut old = serde_json::to_value(AppSettings::default()).unwrap();
        let obj = old.as_object_mut().unwrap();
        assert!(obj.remove("paneSilenceWindowHours").is_some(), "the window is a top-level key: {:?}", obj.keys().collect::<Vec<_>>());
        assert!(!obj.contains_key("useAgentPane") && !obj.contains_key("pane"), "no pane object, and no switch while all are off");
        obj.insert("airgap".into(), serde_json::json!(true));
        obj.insert("activeWindowHours".into(), serde_json::json!(7));
        let file = crate::app_settings::settings_file();
        std::fs::write(&file, serde_json::to_string_pretty(&old).unwrap()).unwrap();
        let s = crate::app_settings::load();
        assert!(s.pane.use_agent_pane.is_empty(), "off for every provider");
        assert_eq!(s.pane.pane_silence_window_hours, 2, "the default window");
        assert!(s.airgap && s.active_window_hours == 7, "the file's own values");
        let saved = serde_json::to_value(&s).unwrap();
        for (k, v) in old.as_object().unwrap() {
            assert_eq!(saved.get(k), Some(v), "{k} is kept as 0.47.6 wrote it");
        }
        let added: Vec<&String> = saved.as_object().unwrap().keys().filter(|k| !old.as_object().unwrap().contains_key(*k)).collect();
        assert_eq!(added, ["paneSilenceWindowHours"], "the one key this build adds");

        // A switch on and a window set: two plain top-level keys, the rest unchanged.
        let mut on = saved.clone();
        on["useAgentPane"] = serde_json::json!({ "grok": true });
        on["paneSilenceWindowHours"] = serde_json::json!(5);
        std::fs::write(&file, serde_json::to_string_pretty(&on).unwrap()).unwrap();
        let s = crate::app_settings::load();
        assert_eq!((s.pane.use_agent_pane.get("grok"), s.pane.pane_silence_window_hours), (Some(&true), 5));
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back, on, "saved back as read");
    }
}
