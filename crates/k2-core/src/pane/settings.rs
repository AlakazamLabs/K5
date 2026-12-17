//! The agent pane's two settings in `settings.json` (S5a, S8a): the
//! silence window's getters and limits, and the read path for
//! `useAgentPane`. The fields themselves are on
//! [`crate::app_settings::AppSettings`]; this file holds their code.
//!
//! `use_agent_pane` (S8a, §8, wire `useAgentPane`): which providers use the
//! agent pane on this server, keyed by the pane's provider id (`grok`,
//! `agy`, `claude`, `codex`; [`crate::pane::toggle::PROVIDERS`]). Only
//! `true` is kept: a missing key is off, the default for all. Changed only
//! by `POST /cli/pane/provider` (the generic settings write refuses the
//! key); [`crate::app_settings::update`] refuses an unknown provider and
//! `true` for one the pane can't run yet. On disk, anything but `true` reads
//! as off ([`de_use_agent_pane`]).
//!
//! `pane_silence_window_hours` (S5a; PRD §6.3a): a pane session that sends
//! nothing for this long while working shows as possibly stuck. At least 1
//! ([`AppSettings::pane_silence_window_ms`]). Shown beside the idle-hours
//! row. Defaults to 2 for old snapshots.

use crate::app_settings::AppSettings;
use serde::Deserialize;

/// The agent pane's silence window (§6.3a): two hours.
pub(crate) fn default_pane_silence_window_hours() -> u32 {
    2
}

/// Read path for `useAgentPane`: an object's `true` values only; anything
/// else (a hand-edited file, a newer version's shape) reads as off.
pub(crate) fn de_use_agent_pane<'de, D>(d: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_object()
        .map(|o| o.iter().filter(|(_, on)| on.as_bool() == Some(true)).map(|(k, _)| (k.clone(), true)).collect())
        .unwrap_or_default())
}

impl AppSettings {
    /// The agent pane's silence window in ms, at least one hour.
    pub fn pane_silence_window_ms(&self) -> i64 {
        i64::from(self.pane_silence_window_hours.max(1)) * 60 * 60 * 1000
    }
}

#[cfg(test)]
mod pane_silence_window_tests {
    use super::*;

    /// S5a: two hours by default (PRD §6.3a), an old settings file reads
    /// as the default, and below one hour reads as one.
    #[test]
    fn the_silence_window_defaults_to_two_hours_and_is_at_least_one() {
        let d = AppSettings::default();
        assert_eq!((d.pane_silence_window_hours, d.pane_silence_window_ms()), (2, 2 * 3_600_000));
        assert_eq!(d.pane_silence_window_ms(), crate::activity::row::DEFAULT_SILENCE_WINDOW_MS);
        let mut v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["paneSilenceWindowHours"], 2, "camelCase on the wire");
        v.as_object_mut().unwrap().remove("paneSilenceWindowHours");
        let old: AppSettings = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(old.pane_silence_window_hours, 2, "an older file: the default");
        v["paneSilenceWindowHours"] = serde_json::json!(0);
        let zero: AppSettings = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(zero.pane_silence_window_ms(), 3_600_000, "at least one hour");
        v["paneSilenceWindowHours"] = serde_json::json!(5);
        let five: AppSettings = serde_json::from_value(v).unwrap();
        assert_eq!(five.pane_silence_window_ms(), 5 * 3_600_000);
    }
}
