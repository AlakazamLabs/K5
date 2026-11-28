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
    /// What the daemon may find on the vendor's own command line, and what
    /// each means (S8b). Any other token sends the launch to typed keys.
    #[serde(default)]
    pub vendor_line: VendorLine,
    /// How a pane-launched agent gets its identity brief, the facts typed
    /// keys splices onto the vendor's own line. One route or none;
    /// never a turn. `None`: no route, and a provider that gets a brief
    /// then keeps typed keys (`no_identity_route`).
    #[serde(default)]
    pub identity_route: Option<IdentityRoute>,
    /// Quirks and caveats, for people.
    #[serde(default)]
    pub notes: Vec<String>,
}

/// The tokens of a vendor's own command line the daemon accounts for when
/// it turns the launch into a pane launch. Each takes the value after it
/// (but the skip-approval flags).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorLine {
    /// The model flags (`--model`, `-m`); `--model=<m>` counts as
    /// `--model`. The value becomes the LaunchSpec's model.
    #[serde(default)]
    pub model_flags: Vec<String>,
    /// The flag K2 passes a pre-minted session id with (`--session-id`):
    /// dropped, since over the protocol the vendor names the session.
    #[serde(default)]
    pub premint_flag: Option<String>,
    /// The vendor's skip-approval flags: one on the line means never-ask.
    #[serde(default)]
    pub skip_approval_flags: Vec<String>,
    /// The flag typed keys passes the identity brief with (`--rules`):
    /// dropped, with its value, when the value is the launch's brief.
    #[serde(default)]
    pub identity_flag: Option<String>,
    /// The flag a resume launch names the vendor's session with
    /// (`--resume <id>`, the provider's own resume grammar, S5b): dropped,
    /// with its id, which becomes the LaunchSpec's
    /// `resume_vendor_session_id` (the pane loads it by protocol). `None`:
    /// a resume line keeps typed keys (`resume`).
    #[serde(default)]
    pub resume_flag: Option<String>,
}

/// Where the identity brief goes for a pane launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum IdentityRoute {
    /// Route (a): the protocol's own system-prompt slot (ACP `systemPrompt`)
    /// in this mode; the driver refuses the open when the agent doesn't
    /// offer it. `{"acp_system_prompt": "append"}`.
    AcpSystemPrompt(SystemPromptMode),
    /// Route (c): the vendor's own flag and the brief, inserted just before
    /// the first `before` token of every protocol command line.
    /// `{"flag": {"name": "--rules", "before": "agent"}}`.
    Flag {
        /// The flag.
        name: String,
        /// The protocol line's token the flag goes before.
        before: String,
    },
}

/// The system-prompt modes a profile may name: `append` only (every agent
/// that offers the slot supports it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemPromptMode {
    /// Add the brief to the agent's own instructions.
    Append,
}

/// `argv` with `flag` and `value` inserted just before the first `before`
/// token (never the program itself). `None` when no argument is `before`.
pub fn insert_flag_before(argv: &[String], flag: &str, value: &str, before: &str) -> Option<Vec<String>> {
    let at = argv.iter().skip(1).position(|a| a == before)? + 1;
    let mut out = Vec::with_capacity(argv.len() + 2);
    out.extend_from_slice(&argv[..at]);
    out.push(flag.to_owned());
    out.push(value.to_owned());
    out.extend_from_slice(&argv[at..]);
    Some(out)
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

    /// No profile sets one of K5's own names on the vendor's child, or a
    /// name it also removes.
    #[test]
    fn no_profile_sets_our_names_or_one_it_removes() {
        for p in all() {
            for (k, _) in &p.env_set {
                let upper = k.to_ascii_uppercase();
                assert!(!["K2_", "K5_", "K2SO_"].iter().any(|b| upper.starts_with(b)), "{}: {k}", p.harness);
                assert!(!p.env_remove.iter().any(|r| r.eq_ignore_ascii_case(k)), "{}: {k} is set and removed", p.harness);
            }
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

    /// Grok's route is `grok --rules <brief> agent stdio` (it parses only
    /// before the subcommand). No session has been shown to use it, so
    /// there is no route.
    #[test]
    fn grok_names_no_identity_route_until_the_sitting() {
        let g = for_harness("grok").expect("grok");
        assert_eq!(g.identity_route, None);
        assert_eq!(
            g.vendor_line,
            VendorLine {
                model_flags: vec!["--model".into(), "-m".into()],
                premint_flag: Some("--session-id".into()),
                skip_approval_flags: vec!["--always-approve".into()],
                identity_flag: Some("--rules".into()),
                resume_flag: Some("--resume".into()),
            }
        );
    }

    /// A flag route's `before` token sits exactly once in each protocol
    /// line the profile has, so the flag lands in one place in both.
    #[test]
    fn a_flag_routes_token_appears_once_in_every_protocol_line() {
        for p in all() {
            let Some(IdentityRoute::Flag { name, before }) = &p.identity_route else { continue };
            assert!(name.starts_with('-'), "{}: {name}", p.harness);
            let mut lines = vec![&p.protocol_argv];
            lines.extend(p.rules.never_ask_argv.as_ref());
            for line in lines {
                let n = line.iter().skip(1).filter(|a| *a == before).count();
                assert_eq!(n, 1, "{}: {before:?} in {line:?}", p.harness);
            }
        }
    }

    #[test]
    fn a_flag_goes_just_before_its_token() {
        let line: Vec<String> = ["grok", "agent", "--always-approve", "stdio"].map(String::from).to_vec();
        assert_eq!(
            insert_flag_before(&line, "--rules", "B", "agent").unwrap(),
            ["grok", "--rules", "B", "agent", "--always-approve", "stdio"]
        );
        assert_eq!(insert_flag_before(&line, "--rules", "B", "nope"), None);
        let prog: Vec<String> = ["agent", "stdio"].map(String::from).to_vec();
        assert_eq!(insert_flag_before(&prog, "--rules", "B", "agent"), None, "never before the program");
    }

    #[test]
    fn a_route_reads_in_both_shapes_and_nothing_else() {
        let a: IdentityRoute = serde_json::from_str(r#"{"acp_system_prompt": "append"}"#).unwrap();
        assert_eq!(a, IdentityRoute::AcpSystemPrompt(SystemPromptMode::Append));
        let c: IdentityRoute = serde_json::from_str(r#"{"flag": {"name": "--rules", "before": "agent"}}"#).unwrap();
        assert_eq!(c, IdentityRoute::Flag { name: "--rules".into(), before: "agent".into() });
        assert!(serde_json::from_str::<IdentityRoute>(r#"{"acp_system_prompt": "override"}"#).is_err(), "append only");
        assert!(serde_json::from_str::<IdentityRoute>(r#"{"flag": {"name": "--rules"}}"#).is_err());
        assert!(serde_json::from_str::<IdentityRoute>(r#"{"context_file": "x"}"#).is_err());
    }
}
