//! The k5-agent pane's provider profiles as data: one JSON file per agent
//! CLI under `profiles/`, compiled in. The daemon reads them (S8) to build
//! a pane's launch; the ACP adapter's tests read them to drive the fake the
//! way the real CLI is driven. No vendor code path lives here or in the
//! adapter: a profile is data.

use k5_agent_link::ProfileRules;
use serde::{Deserialize, Serialize};

/// One provider's profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// The harness, as K2 names its presets.
    pub harness: String,
    /// The protocol the pane speaks to it (`acp`).
    pub protocol: String,
    /// The CLI in protocol mode, without skip-approval flags.
    pub protocol_argv: Vec<String>,
    /// Non-secret variables to set for the CLI.
    #[serde(default)]
    pub env_set: Vec<(String, String)>,
    /// Variables to remove from the CLI's environment.
    #[serde(default)]
    pub env_remove: Vec<String>,
    /// The sign-in command for when the agent offers no terminal method.
    #[serde(default)]
    pub login_argv: Option<Vec<String>>,
    /// The rules the driver applies.
    pub rules: ProfileRules,
    /// Quirks and caveats, for people.
    #[serde(default)]
    pub notes: Vec<String>,
}

const FILES: &[(&str, &str)] = &[("grok", include_str!("../profiles/grok.json"))];

/// Every profile, parsed. Panics only when a compiled-in file is broken,
/// which this crate's tests rule out.
pub fn all() -> Vec<Profile> {
    FILES
        .iter()
        .map(|(name, text)| serde_json::from_str(text).unwrap_or_else(|e| panic!("profiles/{name}.json: {e}")))
        .collect()
}

/// The profile for `harness`, if there is one.
pub fn for_harness(harness: &str) -> Option<Profile> {
    all().into_iter().find(|p| p.harness == harness)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_profile_parses_and_names_its_file() {
        let all = all();
        assert_eq!(all.len(), FILES.len());
        for (p, (name, _)) in all.iter().zip(FILES) {
            assert_eq!(&p.harness, name);
            assert!(!p.protocol_argv.is_empty());
        }
    }

    #[test]
    fn grok_is_grok_agent_stdio_with_its_quirks_as_data() {
        let g = for_harness("grok").expect("grok");
        assert_eq!(g.protocol_argv, ["grok", "agent", "stdio"]);
        assert_eq!(g.env_set, [("GROK_DISABLE_AUTOUPDATER".to_owned(), "1".to_owned())]);
        assert_eq!(g.login_argv.as_deref(), Some(&["grok".to_owned(), "login".to_owned(), "--device-auth".to_owned()][..]));
        assert_eq!(g.rules.tested_min.as_deref(), Some("1.0.92"));
        assert_eq!(g.rules.tested_max, None, "1.0.92 and later");
        assert_eq!(g.rules.never_ask_argv.as_deref(), Some(&["grok".to_owned(), "agent".to_owned(), "--always-approve".to_owned(), "stdio".to_owned()][..]));
        assert!(g.rules.extensions.iter().any(|e| e == "_meta.modelState"));
        assert!(g.notes.iter().any(|n| n.contains("session folder")));
    }
}
