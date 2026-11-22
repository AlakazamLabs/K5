//! The link between the pane and the daemon (§3.3): four short routes over
//! the session's socket, one request per connection, and the limits both
//! sides hold to.
//!
//! | Route | Request | Reply |
//! |---|---|---|
//! | `POST /pane/hello` | [`HelloRequest`] | [`HelloResponse`] |
//! | `POST /pane/events` | [`EventsRequest`] | [`EventsResponse`] |
//! | `GET /pane/commands?after=N&wait=20` | (query only) | [`CommandsResponse`] |
//! | `POST /pane/ack` | [`AckRequest`] | (empty) |
//!
//! **Numbering.** Events are numbered by the pane, per session, from 1.
//! Commands are numbered by the daemon, per session, from 1. A number is
//! never reused, so a repeat is harmless: the receiver keeps what it has.

use serde::{Deserialize, Serialize};

use crate::command::{AckResult, Command};
use crate::event::{Capabilities, Event};
use crate::launch::LaunchSpec;

/// The path of the hello route.
pub const ROUTE_HELLO: &str = "/pane/hello";
/// The path of the events route.
pub const ROUTE_EVENTS: &str = "/pane/events";
/// The path of the commands long poll.
pub const ROUTE_COMMANDS: &str = "/pane/commands";
/// The path of the ack route.
pub const ROUTE_ACK: &str = "/pane/ack";

/// How long the commands long poll waits for a command before it returns an
/// empty batch, in seconds (the `wait` query value).
pub const POLL_WAIT_SECS: u64 = 20;

/// The daemon marks a pane dead after this long with no poll, in seconds.
/// It leaves room to reconnect on a busy daemon: 25 s past the end of a
/// [`POLL_WAIT_SECS`] wait.
pub const PANE_DEAD_AFTER_SECS: u64 = 45;

/// The environment variable that holds the number of the file descriptor
/// the pane reads its link credential from: only the number, never the
/// credential itself. The pane reads the fd once at start, closes it, and
/// removes this variable before it spawns the vendor CLI, so the agent
/// below never inherits the credential.
pub const LINK_FD_ENV: &str = "K5_AGENT_LINK_FD";

/// The most events in one `POST /pane/events`, and the most commands in one
/// poll reply. A sender with more sends them in further batches.
pub const MAX_BATCH_LEN: usize = 256;

/// The most bytes one batch's JSON body may hold. One event at
/// [`MAX_EVENT_BYTES`] always fits in a batch of its own.
pub const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

/// The most bytes one event's JSON may hold. The pane reports a bigger one
/// as an `error` event of kind `too_large` instead; the daemon cuts big text
/// to the trace's field limits itself (§6.4).
pub const MAX_EVENT_BYTES: usize = 8 * 1024 * 1024;

/// The most events the pane keeps in memory while the daemon is away (§9).
/// Past this, or past [`PANE_BUFFER_MAX_BYTES`], it reports
/// `buffer_overflow` and reads the turn back from the vendor.
pub const PANE_BUFFER_MAX_EVENTS: usize = 20_000;

/// The most bytes of event JSON the pane keeps in memory while the daemon
/// is away (§9).
pub const PANE_BUFFER_MAX_BYTES: usize = 16 * 1024 * 1024;

/// One event or command with its place in the session's numbering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Numbered<T> {
    /// The number: 1 for the first, rising by one, never reused in a session.
    pub seq: u64,
    /// The event or command itself.
    pub body: T,
}

/// One pane process. A restarted pane gets a new id and continues the
/// session's event numbering after the `last_stored_seq` the daemon returns
/// in hello.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaneRunId(pub String);

/// The body of `POST /pane/hello`: the pane says who it is and how far its
/// numbering has gone. Sent at start and again after every daemon restart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloRequest {
    /// The harness, as K2 names its presets (`grok`, `agy`, `claude`, ...).
    pub harness: String,
    /// The vendor CLI's version, as it reported it.
    pub cli_version: String,
    /// The protocol the pane speaks to the CLI (`acp`, `codex-app-server`, ...).
    pub protocol_name: String,
    /// That protocol's version, as the CLI agreed it in the handshake.
    pub protocol_version: String,
    /// What the agent reported it can do.
    pub capabilities: Capabilities,
    /// The vendor's session id, once the agent has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_session_id: Option<String>,
    /// This pane process.
    pub pane_run_id: PaneRunId,
    /// The last event number the pane has assigned; 0 when it has none.
    pub last_event_seq: u64,
    /// The k5-agent binary's version.
    pub pane_version: String,
}

/// The reply to hello: where the daemon's store ends, and how this session
/// is to run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloResponse {
    /// The last event number the daemon has stored for this session; 0 when
    /// it has none. The pane sends everything after it.
    pub last_stored_seq: u64,
    /// The session's settings.
    pub settings: SessionSettings,
    /// How to start the vendor CLI, as the daemon read the launch.
    pub launch: LaunchSpec,
}

/// The settings the daemon hands the pane in hello.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionSettings {
    /// Whether the pane answers vendor approval requests itself (§7).
    pub approval_mode: ApprovalMode,
    /// How long a turn may go without an event before it reads as possibly
    /// stuck, in seconds (§6.3a; default 2 h).
    pub silence_window_secs: u64,
    /// Whether the daemon keeps a trace for this session (§6.4).
    pub trace_enabled: bool,
    /// The pane runs with no client attached (§5.3): a heartbeat or wake
    /// launch.
    pub headless: bool,
}

/// The workspace's approval mode (§7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// The default: the pane answers each request "allow" at once and
    /// records it. True stops still become cards.
    Never,
    /// A person chose it: each request becomes a "waiting on this" card.
    Ask,
}

/// The body of `POST /pane/events`: a batch of numbered events, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventsRequest {
    /// The events, at most [`MAX_BATCH_LEN`], numbers rising.
    pub events: Vec<Numbered<Event>>,
}

/// The reply to `POST /pane/events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventsResponse {
    /// The daemon has stored every event up to and including this number.
    pub stored_through: u64,
}

/// The reply to `GET /pane/commands`: the commands after `after`, possibly
/// none when the wait ran out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandsResponse {
    /// The commands, at most [`MAX_BATCH_LEN`], numbers rising.
    pub commands: Vec<Numbered<Command>>,
}

/// The body of `POST /pane/ack`: what became of one command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AckRequest {
    /// The number of the command this answers.
    pub command_seq: u64,
    /// The delivery the command carried, for a `deliver` command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// What happened.
    pub result: AckResult,
}
