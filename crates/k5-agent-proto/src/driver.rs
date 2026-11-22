//! The pane's adapter interface (§3.2, §4): one [`Driver`] per protocol
//! (ACP, Codex app-server, Pi RPC, Claude stream mode). The shape is
//! re-expressed from T3 Code's provider adapter (MIT, Copyright (c) 2026 T3
//! Tools Inc.; see `NOTICE.md`); no code was copied.
//!
//! A driver starts the vendor CLI in its protocol mode, sends turns, and
//! turns everything the CLI says into whole-object [`Event`]s on the
//! [`EventSink`] it was given. It never decides an approval by itself and
//! never keeps durable state. Methods return plain `Send` futures, so the
//! crate names no async runtime.
//!
//! Fork and rollback are deliberately absent.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;

use crate::error::ErrorKind;
use crate::event::{Event, SessionInfo};
use crate::link::ApprovalMode;

/// Where a driver sends the events it reports. The pane numbers them and
/// sends them on to the daemon.
pub trait EventSink: Send {
    /// Report one event, whole.
    fn emit(&mut self, event: Event);
}

/// Collects events in order: for tests and for buffering.
impl EventSink for Vec<Event> {
    fn emit(&mut self, event: Event) {
        self.push(event);
    }
}

/// How to start the vendor CLI, handed to [`Driver::open`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenParams {
    /// The CLI and its arguments in protocol mode (`agy acp`, ...), without
    /// the vendor's skip-approval flags; the driver adds what
    /// `approval_mode` needs.
    pub command: Vec<String>,
    /// The workspace folder the CLI runs in.
    pub cwd: PathBuf,
    /// The model to ask for, when the launch named one.
    pub model: Option<String>,
    /// The workspace's approval mode (§7).
    pub approval_mode: ApprovalMode,
}

/// Why a driver call failed: one of the closed list of kinds plus words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverError {
    /// Which error this is.
    pub kind: ErrorKind,
    /// Plain words for a person.
    pub message: String,
}

impl DriverError {
    /// A new error of `kind`.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        DriverError {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}

impl std::error::Error for DriverError {}

/// One adapter: drives one vendor CLI over its own protocol.
///
/// The order of calls is `open`, then `resume` (to continue a vendor
/// session) or straight to `start_turn` (which opens a new one), then any
/// mix of the rest, then `close`.
pub trait Driver: Send {
    /// Start the CLI in protocol mode and complete the handshake. The events
    /// of the whole session go to `sink`. Returns the session as the agent
    /// reported it; `vendor_session_id` stays absent until a session exists.
    fn open(
        &mut self,
        params: OpenParams,
        sink: Box<dyn EventSink>,
    ) -> impl Future<Output = Result<SessionInfo, DriverError>> + Send;

    /// Continue the vendor session `vendor_session_id`, before the first
    /// turn. Fails with `resume_unsupported` when the agent reported neither
    /// load nor resume, and `resume_failed` when the agent could not.
    fn resume(
        &mut self,
        vendor_session_id: String,
    ) -> impl Future<Output = Result<SessionInfo, DriverError>> + Send;

    /// Start a turn with `text`. Resolves with the turn's id once the agent
    /// has taken the prompt, not when the turn ends; the end arrives as a
    /// `turn_ended` event.
    fn start_turn(
        &mut self,
        text: String,
    ) -> impl Future<Output = Result<String, DriverError>> + Send;

    /// Send `text` into the running turn. Fails with `steer_unsupported`
    /// when the agent did not report steer; the pane then holds the message
    /// for the turn's end.
    fn steer(&mut self, text: String) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// Interrupt the running turn. Fails with `interrupt_timeout` when the
    /// turn did not stop in time.
    fn interrupt(&mut self) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// Answer the open approval request `request_id` with `option_id`.
    fn respond(
        &mut self,
        request_id: String,
        option_id: String,
    ) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// The events that state the session as it is now, whole: the session,
    /// the turn in flight, and each open approval request under its own id.
    /// The pane re-sends them after a daemon restart (§9).
    fn snapshot(&mut self) -> impl Future<Output = Result<Vec<Event>, DriverError>> + Send;

    /// Close the session and end the CLI.
    fn close(&mut self) -> impl Future<Output = Result<(), DriverError>> + Send;
}
