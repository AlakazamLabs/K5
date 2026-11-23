//! A [`k5_agent_proto::Driver`] for AI coding agents that speak the Agent
//! Client Protocol (ACP, <https://agentclientprotocol.com>) over stdio, on
//! the official `agent-client-protocol` crate. The vendor's CLI stays the
//! harness: its model calls, its tools, its sign-in. This driver starts it
//! in protocol mode, sends turns, and reports what it says.
//!
//! ```no_run
//! use k5_agent_acp::AcpDriver;
//! use k5_agent_proto::{ApprovalMode, Driver, DriverProfile, Event, EventSink, OpenParams};
//!
//! struct Print;
//! impl EventSink for Print {
//!     fn emit(&mut self, e: Event) {
//!         println!("{}", serde_json::to_string(&e).unwrap());
//!     }
//! }
//!
//! # async fn run() -> Result<(), k5_agent_proto::DriverError> {
//! let mut d = AcpDriver::new("example");
//! let params = OpenParams {
//!     argv: vec!["example-agent".into(), "acp".into()],
//!     cwd: "/tmp".into(),
//!     env_remove: vec![],
//!     env_set: vec![],
//!     approval_mode: ApprovalMode::Ask,
//!     model: None,
//!     profile: DriverProfile::default(),
//! };
//! d.open(params, Box::new(Print)).await?;
//! d.new_session().await?;
//! let turn = d.start_turn("Say hello".into(), None).await?;
//! println!("accepted as {turn}");
//! d.close().await
//! # }
//! ```
//!
//! # What it does, in the contract's terms
//!
//! - **Start-up.** The driver spawns `argv` itself (in `cwd`, with
//!   `env_remove` removed and `env_set` set, in a process group of its
//!   own) and hands the crate the pipes. It sends `initialize` with its own
//!   client name ([`CLIENT_NAME`]), advertises a terminal sign-in method as
//!   welcome, and **no file system and no terminal**: any `fs/*` or
//!   `terminal/*` request is refused ("method not found") and logged. It
//!   sends `mcpServers: []`.
//! - **Sign-in.** `session/new` refused with `-32000` is
//!   `sign_in_required`. The driver never calls `authenticate`. The agent's
//!   terminal sign-in method, when it lists one, is
//!   [`Driver::sign_in_command`](k5_agent_proto::Driver::sign_in_command).
//! - **Accepted.** `start_turn` resolves on the first update of a turn kind
//!   (a message or thought chunk, a tool call or its update, a plan, or a
//!   permission request) after the prompt was sent, or on the prompt's
//!   result if that comes first; never on bytes written. Other updates
//!   prove nothing. With no evidence within the profile's
//!   `no_response_timeout` (default [`Deadlines::default_no_response`]),
//!   counted from the call, it fails with `no_response`.
//! - **Deadlines.** Every request but `session/prompt` has one
//!   ([`Deadlines`]); one that passes sends `$/cancel_request` and fails
//!   with `request_timeout`.
//! - **Steer.** ACP v1 has none: [`Driver::steer`](k5_agent_proto::Driver::steer)
//!   fails with `steer_unsupported`, so the host holds the message.
//! - **Resume.** `session/resume` when advertised, else `session/load`,
//!   whose replay is never reported. Any error is `resume_failed`.
//! - **Approvals.** In never-ask mode the driver starts the profile's
//!   `never_ask_argv` (when set) instead of `argv`, and answers each
//!   permission request with its first
//!   allow-once option (else allow-always), reports `approval_asked` and
//!   `approval_closed` (answered by `auto`), and logs it: the session, the
//!   request kind and the option, never the content. In ask mode it never
//!   answers by itself.
//! - **Unknown update kinds** emit nothing; each kind is logged once (its
//!   name, never the content) and counted, and never ends the connection.
//! - **Vendor extensions** are used only when the profile lists them:
//!   [`EXT_MODEL_STATE`] (a model list in `initialize`) and
//!   [`EXT_AGENT_VERSION`] (the CLI's version in `initialize`).
//! - **The raw `initialize` reply is never kept or forwarded**: only the
//!   capabilities, the version and the models reach an event.
//! - **Close** asks for `session/close` (when advertised), closes stdin,
//!   waits 1 s, sends TERM to the group and KILL after 2 s more. Dropping
//!   the driver kills the group at once.
//!
//! The adapter's shape follows T3 Code's provider adapters (MIT, see
//! `NOTICE`); no code was copied.

#![deny(missing_docs)]

mod core;
mod diff;
mod driver;
mod ids;
mod items;
mod process;
mod tail;

use std::sync::Arc;
use std::time::Duration;

pub use driver::AcpDriver;
pub use items::{DELTA_MAX_BYTES, SNIPPET_MAX_BYTES};
pub use tail::{STDERR_KEEP_BYTES, STDERR_SHOW_BYTES};

/// The client name sent in `initialize`: always this one, never another
/// product's.
pub const CLIENT_NAME: &str = "k5-agent";

/// The profile extension name for a model list in `initialize`'s
/// `_meta.modelState` (`currentModelId`, `availableModels[].modelId|name`).
pub const EXT_MODEL_STATE: &str = "_meta.modelState";

/// The profile extension name for the CLI's version in `initialize`'s
/// `_meta.agentVersion`, for an agent that sends no `agentInfo`.
pub const EXT_AGENT_VERSION: &str = "_meta.agentVersion";

/// Where the driver writes its log lines (an auto-answered approval, a
/// refused request, a deadline that passed). One line each, no secrets and
/// no content.
pub type LogFn = Arc<dyn Fn(&str) + Send + Sync>;

/// How long each request may go unanswered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadlines {
    /// `initialize`: 30 s.
    pub initialize: Duration,
    /// `session/new`: 60 s (an agent may start a language server per
    /// session).
    pub new_session: Duration,
    /// `session/resume`: 30 s.
    pub resume: Duration,
    /// `session/load`: 30 s **of silence**, started again by each replayed
    /// update.
    pub load_silence: Duration,
    /// `session/set_config_option` (a model switch): 10 s.
    pub config: Duration,
    /// `session/close`: 5 s, then the process ends anyway.
    pub close_session: Duration,
    /// The no-response timeout when the profile names none: 120 s.
    pub default_no_response: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Deadlines {
            initialize: Duration::from_secs(30),
            new_session: Duration::from_secs(60),
            resume: Duration::from_secs(30),
            load_silence: Duration::from_secs(30),
            config: Duration::from_secs(10),
            close_session: Duration::from_secs(5),
            default_no_response: Duration::from_secs(120),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deadline_table() {
        let d = Deadlines::default();
        let secs = |d: Duration| d.as_secs();
        assert_eq!(
            [secs(d.initialize), secs(d.new_session), secs(d.resume), secs(d.load_silence), secs(d.config), secs(d.close_session)],
            [30, 60, 30, 30, 10, 5]
        );
    }
}
