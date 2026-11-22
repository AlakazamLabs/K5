//! How a pane is started (§3.4). The daemon rewrites a vendor launch at the
//! spawn choke point into a short [`LaunchArgs`] command line, and hands
//! the pane everything else in hello as a [`LaunchSpec`]. The daemon parses
//! the vendor's original command line with k2-core's tables; the pane never
//! parses a vendor command line and never links k2-core.
//!
//! Nothing but the harness, the session id and the headless switch rides on
//! the pane's argv: no prompt, no token, no vendor arguments.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::link::ApprovalMode;

/// The daemon's reading of a vendor launch, handed to the pane in hello.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchSpec {
    /// The harness, as K2 names its presets.
    pub harness: String,
    /// The vendor CLI in protocol mode, e.g. `["grok", "agent", "stdio"]`.
    pub protocol_argv: Vec<String>,
    /// The vendor's own terminal app, for "open the raw CLI here" and the
    /// fallback when the protocol handshake fails.
    pub raw_argv: Vec<String>,
    /// The model the launch named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The vendor session to resume, when the launch named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_vendor_session_id: Option<String>,
    /// True: the first prompt arrives as a `deliver` command, never on argv.
    pub first_prompt_held: bool,
    /// The workspace's approval mode (§7).
    pub approval_mode: ApprovalMode,
    /// Variables to strip from the vendor CLI's environment (ambient API
    /// keys, so the person's own sign-in is the one used).
    pub env_remove: Vec<String>,
    /// Variables to set in the vendor CLI's environment, non-secret only
    /// (turning off its self-update, say). Secrets never ride here.
    pub env_set: Vec<(String, String)>,
    /// One line of help shown with the provider's switch (Antigravity's
    /// terms line); absent for every other provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_note: Option<String>,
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
