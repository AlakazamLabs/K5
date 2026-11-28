//! How a pane is started (§3.4). The daemon rewrites a vendor launch at the
//! spawn choke point into a short [`LaunchArgs`] command line, and hands
//! the pane everything else in hello as a [`LaunchSpec`]. The daemon parses
//! the vendor's original command line with k2-core's tables; the pane never
//! parses a vendor command line and never links k2-core.
//!
//! Nothing but the harness, the session id and the headless switch rides on
//! the pane's argv: no prompt, no token, no vendor arguments.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use k5_agent_proto::{ApprovalMode, ArgvSummary, DriverProfile, IdentityBrief, OpenParams, OptArgvSummary};
use serde::{Deserialize, Serialize};

/// The placeholder in [`LaunchSpec::raw_resume_argv`] that the pane replaces
/// with the vendor session id.
pub const SESSION_ID_PLACEHOLDER: &str = "{session_id}";

/// The harnesses whose vendor session ids are UUIDs (agy's are the v4 UUIDs
/// its conversation store keys, as K2's agy history reader holds them).
pub const UUID_SESSION_HARNESSES: &[&str] = &["claude", "grok", "codex", "agy"];

/// The longest vendor session id K2 carries.
pub const MAX_VENDOR_SESSION_ID: usize = 256;

/// Is `id` a vendor session id K2 may store, trust or put on any command
/// line for `harness`? One to [`MAX_VENDOR_SESSION_ID`] characters: an
/// ASCII letter or digit first, then ASCII letters, digits, `.`, `_`, `:`
/// or `-`. For a harness in [`UUID_SESSION_HARNESSES`], only a UUID in its
/// hyphenated form. The write-back, the stored `session` event, the plan,
/// the resolver's trusted pin and the pane's raw CLI all check it: an id
/// that fails is refused, never passed on.
pub fn vendor_session_id_ok(harness: &str, id: &str) -> bool {
    let b = id.as_bytes();
    let plain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-');
    let shaped = !b.is_empty() && b.len() <= MAX_VENDOR_SESSION_ID && b[0].is_ascii_alphanumeric() && b.iter().all(|c| plain(*c));
    shaped && (!UUID_SESSION_HARNESSES.contains(&harness) || is_uuid(b))
}

/// `8-4-4-4-12` hex digits.
fn is_uuid(b: &[u8]) -> bool {
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The daemon's reading of a vendor launch, handed to the pane in hello.
/// The daemon owns the profiles and sends them here; the pane holds none
/// of its own.
///
/// Every command line starts with the vendor CLI's absolute path, which
/// the daemon resolved: the pane never looks a vendor CLI up on `PATH`.
/// Its `Debug` prints each command line as its program and argument count
/// only: a line may carry the identity brief (the vendor's own flag).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchSpec {
    /// The harness, as K2 names its presets.
    pub harness: String,
    /// The vendor CLI in protocol mode, e.g. `["grok", "agent", "stdio"]`.
    pub protocol_argv: Vec<String>,
    /// The vendor's own terminal app, for "open the raw CLI here" and the
    /// fallback when the protocol handshake fails, on a new session.
    pub raw_argv: Vec<String>,
    /// The raw CLI resuming a session: a template in which each
    /// [`SESSION_ID_PLACEHOLDER`] becomes the vendor session id; absent when
    /// the CLI cannot resume. See [`LaunchSpec::raw_resume_argv_for`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_resume_argv: Option<Vec<String>>,
    /// The vendor's own login command, run raw in the terminal by the
    /// "sign in" key (`["agy", "acp", "--login"]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_argv: Option<Vec<String>>,
    /// The model the launch named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The vendor session to resume, when the launch named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_vendor_session_id: Option<String>,
    /// True: the first prompt arrives as a `deliver` command, never on argv.
    #[serde(default)]
    pub first_prompt_held: bool,
    /// The workspace's approval mode (§7). The one place it is set.
    pub approval_mode: ApprovalMode,
    /// Variables to strip from the vendor CLI's environment (ambient API
    /// keys, so the person's own sign-in is the one used).
    #[serde(default)]
    pub env_remove: Vec<String>,
    /// Variables to set in the vendor CLI's environment, non-secret only
    /// (turning off its self-update, say). Secrets never ride here.
    #[serde(default)]
    pub env_set: Vec<(String, String)>,
    /// One line of help shown with the provider's switch (Antigravity's
    /// terms line); absent for every other provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_note: Option<String>,
    /// The provider's profile rules.
    pub profile: ProfileRules,
    /// The identity brief, when the provider's profile sends it in the
    /// protocol's own system-prompt slot (route a). Absent when the brief
    /// rides the vendor's own flag in the command lines (route c), or there
    /// is none. Added after version 1, with a default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_brief: Option<IdentityBrief>,
}

impl fmt::Debug for LaunchSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaunchSpec")
            .field("harness", &self.harness)
            .field("protocol_argv", &ArgvSummary(&self.protocol_argv))
            .field("raw_argv", &ArgvSummary(&self.raw_argv))
            .field("raw_resume_argv", &OptArgvSummary(self.raw_resume_argv.as_deref()))
            .field("login_argv", &OptArgvSummary(self.login_argv.as_deref()))
            .field("model", &self.model)
            .field("resume_vendor_session_id", &self.resume_vendor_session_id)
            .field("first_prompt_held", &self.first_prompt_held)
            .field("approval_mode", &self.approval_mode)
            .field("env_remove", &self.env_remove)
            .field("env_set", &self.env_set.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>())
            .field("help_note", &self.help_note)
            .field("profile", &self.profile)
            .field("identity_brief", &self.identity_brief)
            .finish()
    }
}

impl LaunchSpec {
    /// The raw CLI resuming `vendor_session_id`: the template with each
    /// argument that is exactly [`SESSION_ID_PLACEHOLDER`] filled in. An
    /// argument that only contains it (an identity brief quoting it, say)
    /// is left as it is. `None` when the CLI cannot resume.
    pub fn raw_resume_argv_for(&self, vendor_session_id: &str) -> Option<Vec<String>> {
        let template = self.raw_resume_argv.as_ref()?;
        Some(
            template
                .iter()
                .map(|arg| if arg == SESSION_ID_PLACEHOLDER { vendor_session_id.to_owned() } else { arg.clone() })
                .collect(),
        )
    }

    /// The lowest contract version a pane must speak to run this launch as
    /// stored: 2 when it carries the identity brief in its own field (route
    /// a) or a sign-in line kept apart from a protocol line that carries
    /// the brief (route c); else 1. A pane below it would start its agent
    /// without the brief, or show the brief, so the daemon refuses its
    /// hello instead (`pane_too_old`).
    pub fn needs_contract(&self) -> u32 {
        if self.identity_brief.is_some() || self.profile.sign_in_argv.is_some() {
            2
        } else {
            1
        }
    }

    /// The launch as a pane uses it under the contract version the daemon
    /// said it speaks: a field newer than that version is never used, even
    /// if present (the pane's side of the version rule).
    pub fn for_contract(mut self, version: u32) -> LaunchSpec {
        if version < 2 {
            self.identity_brief = None;
            self.profile.sign_in_argv = None;
        }
        self
    }

    /// What the pane hands its driver's `open`: the protocol command line,
    /// the environment changes, the approval mode, the model and the
    /// profile (failure rule, extensions, `no_response` timeout).
    pub fn open_params(&self, cwd: PathBuf) -> OpenParams {
        OpenParams {
            argv: self.protocol_argv.clone(),
            cwd,
            env_remove: self.env_remove.clone(),
            env_set: self.env_set.clone(),
            approval_mode: self.approval_mode,
            model: self.model.clone(),
            profile: self.profile.driver_profile(),
            identity_brief: self.identity_brief.clone(),
        }
    }
}

/// One provider's profile, as the daemon holds it: the tested range, the
/// failure rule and the vendor extensions to use. Its `Debug` prints the
/// never-ask command line as its program and argument count only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRules {
    /// The lowest CLI version tested; absent when none is pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_min: Option<String>,
    /// The highest CLI version tested; absent when none is pinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_max: Option<String>,
    /// Plain substrings of an agent message that mark a turn failed (with
    /// `outcome_source: profile`) when the vendor reports a failure as an
    /// ordinary message and a normal stop.
    #[serde(default)]
    pub failure_patterns: Vec<String>,
    /// The vendor protocol extensions the driver uses, by name.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// How long the agent may show no sign of taking a prompt before the
    /// delivery fails with `no_response`, in seconds. **Counted from when
    /// the agent is ready** (after initialize and session setup), never
    /// from spawn: a slow start is not a refused message.
    pub no_response_timeout_secs: u64,
    /// After the person's cancel (the first Esc), how long the agent has to
    /// stop the turn before the pane ends the vendor process and resumes
    /// the same session, in seconds. A second Esc (or the stop key) ends it
    /// at once. Default [`DEFAULT_CANCEL_GRACE_SECS`].
    #[serde(default = "default_cancel_grace_secs")]
    pub cancel_grace_secs: u64,
    /// The whole protocol command for never-ask mode, used instead of
    /// `protocol_argv` when the approval mode is never (Grok:
    /// `["grok", "agent", "--always-approve", "stdio"]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub never_ask_argv: Option<Vec<String>>,
    /// The command an agent's own terminal sign-in method runs under (its
    /// arguments appended), when the protocol line must not be used for it:
    /// the daemon sets it when it wrote the identity brief into the
    /// protocol lines (route c). Absent: the protocol line. Contract 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_argv: Option<Vec<String>>,
}

impl fmt::Debug for ProfileRules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProfileRules")
            .field("tested_min", &self.tested_min)
            .field("tested_max", &self.tested_max)
            .field("failure_patterns", &self.failure_patterns)
            .field("extensions", &self.extensions)
            .field("no_response_timeout_secs", &self.no_response_timeout_secs)
            .field("cancel_grace_secs", &self.cancel_grace_secs)
            .field("never_ask_argv", &OptArgvSummary(self.never_ask_argv.as_deref()))
            .field("sign_in_argv", &OptArgvSummary(self.sign_in_argv.as_deref()))
            .finish()
    }
}

/// The cancel grace when a profile names none: 10 s.
pub const DEFAULT_CANCEL_GRACE_SECS: u64 = 10;

fn default_cancel_grace_secs() -> u64 {
    DEFAULT_CANCEL_GRACE_SECS
}

impl ProfileRules {
    /// The part of the profile the driver applies.
    pub fn driver_profile(&self) -> DriverProfile {
        DriverProfile {
            failure_patterns: self.failure_patterns.clone(),
            extensions: self.extensions.clone(),
            no_response_timeout: Some(Duration::from_secs(self.no_response_timeout_secs)),
            cancel_grace: Some(Duration::from_secs(self.cancel_grace_secs)),
            never_ask_argv: self.never_ask_argv.clone(),
            sign_in_argv: self.sign_in_argv.clone(),
        }
    }
}

/// The `k5-agent run` command line:
/// `k5-agent run --harness <h> --session <session-id> [--headless]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchArgs {
    /// The harness, as K2 names its presets.
    pub harness: String,
    /// The K2 session the pane belongs to; its hello names this session.
    pub session: String,
    /// The pane runs with no client attached (a heartbeat or wake launch).
    /// The one place this is set.
    pub headless: bool,
}

/// Why a `k5-agent run` command line was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchArgsError {
    /// The first argument is not `run`.
    NotRun,
    /// An argument that is not one of the known flags.
    UnknownArgument(String),
    /// A flag that takes a value was last, or its value was empty or
    /// looked like a flag.
    MissingValue(&'static str),
    /// A flag was given twice.
    Repeated(&'static str),
    /// A required flag was not given.
    Missing(&'static str),
}

impl fmt::Display for LaunchArgsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaunchArgsError::NotRun => f.write_str("expected `run` as the first argument"),
            LaunchArgsError::UnknownArgument(a) => write!(f, "unknown argument {a:?}"),
            LaunchArgsError::MissingValue(flag) => write!(f, "{flag} needs a value"),
            LaunchArgsError::Repeated(flag) => write!(f, "{flag} given twice"),
            LaunchArgsError::Missing(flag) => write!(f, "{flag} is required"),
        }
    }
}

impl std::error::Error for LaunchArgsError {}

impl LaunchArgs {
    /// The subcommand.
    pub const RUN: &'static str = "run";
    /// The harness flag.
    pub const HARNESS: &'static str = "--harness";
    /// The session flag.
    pub const SESSION: &'static str = "--session";
    /// The headless switch.
    pub const HEADLESS: &'static str = "--headless";

    /// The arguments after the program name, in their one fixed order.
    pub fn to_argv(&self) -> Vec<String> {
        let mut argv = vec![
            Self::RUN.to_owned(),
            Self::HARNESS.to_owned(),
            self.harness.clone(),
            Self::SESSION.to_owned(),
            self.session.clone(),
        ];
        if self.headless {
            argv.push(Self::HEADLESS.to_owned());
        }
        argv
    }

    /// Reads the arguments after the program name. Flags may come in any
    /// order; anything else (an unknown flag, `--flag=value`, a stray word,
    /// a repeat) is refused. A value may not be empty or start with `-`.
    pub fn from_argv<S: AsRef<str>>(args: &[S]) -> Result<LaunchArgs, LaunchArgsError> {
        let mut it = args.iter().map(AsRef::as_ref);
        if it.next() != Some(Self::RUN) {
            return Err(LaunchArgsError::NotRun);
        }
        let mut harness: Option<String> = None;
        let mut session: Option<String> = None;
        let mut headless = false;
        while let Some(arg) = it.next() {
            let (slot, flag) = match arg {
                Self::HARNESS => (&mut harness, Self::HARNESS),
                Self::SESSION => (&mut session, Self::SESSION),
                Self::HEADLESS => {
                    if headless {
                        return Err(LaunchArgsError::Repeated(Self::HEADLESS));
                    }
                    headless = true;
                    continue;
                }
                other => return Err(LaunchArgsError::UnknownArgument(other.to_owned())),
            };
            if slot.is_some() {
                return Err(LaunchArgsError::Repeated(flag));
            }
            match it.next() {
                Some(v) if !v.is_empty() && !v.starts_with('-') => *slot = Some(v.to_owned()),
                _ => return Err(LaunchArgsError::MissingValue(flag)),
            }
        }
        Ok(LaunchArgs {
            harness: harness.ok_or(LaunchArgsError::Missing(Self::HARNESS))?,
            session: session.ok_or(LaunchArgsError::Missing(Self::SESSION))?,
            headless,
        })
    }
}
