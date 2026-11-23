//! The adapter interface: one [`Driver`] per protocol (ACP, Codex
//! app-server, Pi RPC, Claude's stream mode). The shape is re-expressed
//! from T3 Code's provider adapter (MIT, Copyright (c) 2026 T3 Tools Inc.;
//! see `NOTICE`); no code was copied.
//!
//! A driver starts the vendor CLI in its protocol mode, sends turns, and
//! turns everything the CLI says into [`Event`]s on the [`EventSink`] it was
//! given. It keeps no durable state. Methods return plain `Send` futures, so
//! the crate names no async runtime.
//!
//! **Approvals.** A driver decides an approval by itself **only** when the
//! host put the session in never-ask mode ([`ApprovalMode::Never`]): then it
//! may answer a vendor's permission request "allow" at once (the first
//! allow-once option, else allow-always), reports `approval_asked` and
//! `approval_closed` (answered by `auto`), and logs that it did. A request
//! with no allow option, and every request in any other mode, is reported
//! and waits for [`Driver::respond`].
//!
//! # Rules every driver follows
//!
//! - **No call stays pending for a whole turn.** [`Driver::start_turn`]
//!   resolves once the agent has accepted the prompt, and the turn runs on
//!   in the driver's own task; its end arrives as a `turn_ended` event.
//!   Otherwise `interrupt` could never be called.
//! - **Accepted means evidence from the agent**, never bytes written. For
//!   ACP: the agent's first `session/update` for that prompt, or the
//!   prompt's reply if that comes first. With no evidence within
//!   [`DriverProfile::no_response_timeout`], counted from when the agent
//!   was ready (after initialize and session setup), the call fails with
//!   `no_response`.
//! - **The profile's failure rule is the driver's to apply.** When an agent
//!   message contains one of [`DriverProfile::failure_patterns`] and the
//!   vendor then reports a normal stop, the driver ends the turn `failed`
//!   with `outcome_source: profile`.
//! - **Dropping a returned future abandons that request locally.** It
//!   never interrupts the turn or the agent; only `interrupt` does.
//! - **Replayed history is never reported as new events.** After a resume
//!   by load ([`ResumeKind::Loaded`]) the agent replays the past; the driver
//!   does not emit it (the host may draw it locally).
//! - **Item ids are unique within the session.** When the vendor gives
//!   none, the driver mints `<turn_id>:<n>`.
//! - **Every open item is settled before `turn_ended`:** an item still
//!   `in_progress` becomes `cancelled` (interrupted) or `failed`.
//! - **Whole objects for state, deltas for large text** (see the crate
//!   docs). A field that does not stream (a tool call's `error`, a plan
//!   entry) is cut with [`crate::cut_field`] and its cut flag set. A
//!   snippet edit too large for one event is reported as a unified diff,
//!   which streams.
//!
//! # Not object-safe, by design
//!
//! The methods return `impl Future`, so `dyn Driver` is not possible. A
//! host is generic over its driver or dispatches through an enum of them.
//!
//! # Growing the trait
//!
//! Every method added after this version gets a default body (the matching
//! `*_unsupported` error, or "none" for a question), so existing drivers
//! keep compiling.

use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use crate::brief::{ArgvSummary, IdentityBrief, OptArgvSummary};
use crate::error::ErrorKind;
use crate::event::{ApprovalMode, Event, SessionInfo};

/// Where a driver sends the events it reports. Synchronous and infallible:
/// there is no back-pressure, so the host bounds its own buffer.
pub trait EventSink: Send {
    /// Report one event.
    fn emit(&mut self, event: Event);
}

/// How to start the vendor CLI, handed to [`Driver::open`].
///
/// Its `Debug` prints each command line as its program and argument count
/// only ([`ArgvSummary`]) and the brief as its size: a command line may
/// carry the identity brief (the vendor's own flag).
#[derive(Clone, PartialEq, Eq)]
pub struct OpenParams {
    /// The CLI and its arguments in protocol mode (`["agy", "acp"]`),
    /// without the vendor's skip-approval flags; the driver adds what
    /// `approval_mode` needs.
    pub argv: Vec<String>,
    /// The folder the CLI runs in.
    pub cwd: PathBuf,
    /// Variables to strip from the CLI's environment.
    pub env_remove: Vec<String>,
    /// Variables to set in the CLI's environment (non-secret only).
    pub env_set: Vec<(String, String)>,
    /// Whether the agent may act without asking.
    pub approval_mode: ApprovalMode,
    /// The model to ask for, when the launch named one.
    pub model: Option<String>,
    /// The provider's profile: its failure rule, the vendor extensions to
    /// use, the `no_response` timeout and the cancel grace.
    pub profile: DriverProfile,
    /// The identity brief, to send in the protocol's own system-prompt slot
    /// (ACP: `systemPrompt`, mode `append`, on every session it creates,
    /// loads or resumes). `None`: the host sends none this way (it has none,
    /// or it wrote it into the command line with the vendor's own flag).
    /// When it is set and the agent doesn't offer the slot, `open` fails
    /// with [`ErrorKind::HandshakeFailed`] and nothing is sent: a session
    /// never starts without the brief it was given.
    pub identity_brief: Option<IdentityBrief>,
}

impl fmt::Debug for OpenParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenParams")
            .field("argv", &ArgvSummary(&self.argv))
            .field("cwd", &self.cwd)
            .field("env_remove", &self.env_remove)
            .field("env_set", &self.env_set.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>())
            .field("approval_mode", &self.approval_mode)
            .field("model", &self.model)
            .field("profile", &self.profile)
            .field("identity_brief", &self.identity_brief)
            .finish()
    }
}

/// One provider's profile, as the driver applies it. The host owns the
/// profiles and hands the driver the one for this CLI. Its `Debug` prints
/// the never-ask command line as its program and argument count only.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct DriverProfile {
    /// Plain substrings of an agent message that mark a turn failed (with
    /// `outcome_source: profile`) when the vendor reports a failure as an
    /// ordinary message and a normal stop.
    pub failure_patterns: Vec<String>,
    /// The vendor protocol extensions the driver may use, by name. A
    /// driver uses no extension that is not listed.
    pub extensions: Vec<String>,
    /// How long `start_turn` waits for evidence that the agent took the
    /// prompt before it fails with `no_response`, counted from when the
    /// agent was ready. `None`: the host set none, and the driver uses its
    /// own default for the protocol.
    pub no_response_timeout: Option<Duration>,
    /// How long the host waits after a cancel (`interrupt`) before it ends
    /// the vendor process itself and resumes the session. `None`: the host
    /// set none (hosts default to 10 s).
    pub cancel_grace: Option<Duration>,
    /// The whole start command for never-ask mode: when `approval_mode` is
    /// [`ApprovalMode::Never`] and this is set, the driver starts it instead
    /// of [`OpenParams::argv`] (Grok: `grok agent --always-approve stdio`;
    /// a vendor's flag may have to sit before a subcommand, so nothing is
    /// appended). `None`: the vendor has no such mode, and the driver's own
    /// never-ask answers are the only ones.
    pub never_ask_argv: Option<Vec<String>>,
    /// The command the agent's own terminal sign-in method runs under (its
    /// arguments appended): set when the protocol line carries something the
    /// sign-in command must not, such as the identity brief on the vendor's
    /// own flag. `None`: the protocol line ([`OpenParams::argv`]).
    pub sign_in_argv: Option<Vec<String>>,
}

impl fmt::Debug for DriverProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriverProfile")
            .field("failure_patterns", &self.failure_patterns)
            .field("extensions", &self.extensions)
            .field("no_response_timeout", &self.no_response_timeout)
            .field("cancel_grace", &self.cancel_grace)
            .field("never_ask_argv", &OptArgvSummary(self.never_ask_argv.as_deref()))
            .field("sign_in_argv", &OptArgvSummary(self.sign_in_argv.as_deref()))
            .finish()
    }
}

/// The agent's own sign-in command, run raw in the terminal by the host's
/// sign-in key: the CLI's protocol command with the arguments the agent
/// named appended, and the variables it named set (ACP's terminal sign-in
/// method). The host prefers it over its own profile's login command. After
/// it exits with 0, the host opens the driver again (a new process and a new
/// handshake).
///
/// Its `Debug` prints the command line as its program and argument count,
/// and the variables by name.
#[derive(Clone, PartialEq, Eq)]
pub struct SignInCommand {
    /// The whole command line.
    pub argv: Vec<String>,
    /// Variables to set for it, on top of the launch's environment changes.
    pub env: Vec<(String, String)>,
}

impl fmt::Debug for SignInCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInCommand")
            .field("argv", &ArgvSummary(&self.argv))
            .field("env", &self.env.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>())
            .finish()
    }
}

/// What a resume did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResumeKind {
    /// The agent loaded the session and replayed its history (not reported
    /// as events).
    Loaded,
    /// The agent resumed the session without a replay.
    Resumed,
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
/// The order of calls is `open`, then `new_session` or `resume`, then any
/// mix of the rest, then `close`.
pub trait Driver: Send {
    /// Start the CLI in protocol mode and complete the handshake. The events
    /// of the whole session go to `sink`. Returns the session as the agent
    /// reported it, with no vendor session id yet.
    fn open(
        &mut self,
        params: OpenParams,
        sink: Box<dyn EventSink>,
    ) -> impl Future<Output = Result<SessionInfo, DriverError>> + Send;

    /// Open a new vendor session, so its id exists before the first turn.
    /// Emits a `session` event with the id and returns the same.
    fn new_session(&mut self) -> impl Future<Output = Result<SessionInfo, DriverError>> + Send;

    /// Continue the vendor session `vendor_session_id`. Emits a `session`
    /// event, and says whether the agent loaded (replayed) or resumed it.
    /// Fails with `resume_unsupported` when the agent reported neither load
    /// nor resume, and `resume_failed` when the agent could not.
    fn resume(
        &mut self,
        vendor_session_id: String,
    ) -> impl Future<Output = Result<ResumeKind, DriverError>> + Send;

    /// Start a turn with `text`. `delivery_id` is the host's id for the
    /// message; the driver copies it into `turn_started` and `turn_ended`.
    /// Resolves with the turn's id once the agent has accepted the prompt
    /// (see the module rules), not when the turn ends.
    fn start_turn(
        &mut self,
        text: String,
        delivery_id: Option<String>,
    ) -> impl Future<Output = Result<String, DriverError>> + Send;

    /// Send `text` into the running turn. Fails with `steer_unsupported`
    /// when the agent did not report steer; the host then holds the message
    /// for the turn's end.
    fn steer(&mut self, text: String) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// Ask the agent to stop the running turn. Resolves once the request
    /// is sent (a protocol whose cancel has no reply, such as ACP's
    /// `session/cancel`, resolves when it is written); the turn's end then
    /// arrives as `turn_ended`. The host enforces
    /// [`DriverProfile::cancel_grace`] itself.
    fn interrupt(&mut self) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// Answer the open request `request_id`: with `option_id`, with a typed
    /// answer in `text` (a question), or both.
    fn respond(
        &mut self,
        request_id: String,
        option_id: Option<String>,
        text: Option<String>,
    ) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// Switch the agent's model. Emits a `session` event with the new model.
    fn set_model(&mut self, model: String) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// The events that state the session as it is now, whole: the session,
    /// the turn in flight, its open items and each open approval request
    /// under its own id. The host re-sends them after its link restarts.
    fn snapshot(&mut self) -> impl Future<Output = Result<Vec<Event>, DriverError>> + Send;

    /// Close the session and end the CLI.
    fn close(&mut self) -> impl Future<Output = Result<(), DriverError>> + Send;

    /// The sign-in command the agent offered, if it offered one (see
    /// [`SignInCommand`]). Added after the first version: the default says
    /// the driver has none.
    fn sign_in_command(&self) -> Option<SignInCommand> {
        None
    }
}
