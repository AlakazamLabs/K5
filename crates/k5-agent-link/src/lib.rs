//! The private link between the k5-agent pane and `k2-daemon`
//! (§3.3, §6, §9). Internal for good: the agent-facing model lives in
//! `k5-agent-proto`; this crate is the glue between our two binaries.
//!
//! | Route | Request | Reply |
//! |---|---|---|
//! | `POST /pane/hello` | [`HelloRequest`] | [`HelloResponse`] |
//! | `POST /pane/events` | [`EventsRequest`] | [`EventsResponse`] |
//! | `GET /pane/commands?`[`CommandsQuery`] | (query only) | [`CommandsResponse`] |
//! | `POST /pane/ack` | [`AckRequest`] | (empty) |
//!
//! A refused request answers with a non-2xx status and a [`LinkError`]
//! body ([`LinkErrorKind`]): 409 `stale_pane`, 403 `claim_spent`,
//! `peer_refused` or `ended`, 413 `too_large`, 503 `not_ready` (retry
//! after `retry_after_ms`).
//!
//! # Credentials
//!
//! - At spawn the daemon puts a random single-use claim in the pane's
//!   environment ([`CLAIM_ENV`]). The pane redeems it in its first hello,
//!   together with a `link_secret` it generated itself, and strips the
//!   variable before it starts the vendor CLI.
//! - The daemon binds the secret's hash on first use. A retried hello with
//!   the same secret succeeds; a different secret fails the session.
//! - Every later request carries the secret in the [`LINK_SECRET_HEADER`]
//!   header, never in a body or a query string. (Hello's own body carries
//!   `link_secret`, the one time it travels in a body.)
//! - **The pane never starts the vendor CLI until hello has been answered
//!   and the secret is bound.**
//!
//! # Numbering and cursors
//!
//! - Events are numbered by the pane, per session, from 1, rising. A
//!   restarted pane (a new [`PaneRunId`]) continues after the
//!   `last_stored_seq` hello returns.
//! - **Gaps are legal.** The pane keeps only the newest whole object per
//!   item id in its buffer, so numbers may skip; after an overflow it sends
//!   a [`LinkItem::Gap`] and re-reads the turn by protocol. `stored_through` is
//!   the highest number stored, not a contiguous run.
//! - Commands are numbered by the daemon, per session, from 1. Hello returns
//!   `next_command_seq`, the next command never sent, for a new pane run to
//!   poll from. **A sent command is served again only to the same pane run,
//!   and only when that run polls with `from` at or below its number** (its
//!   reply was lost); never to another run. On a later hello (after a
//!   daemon restart) the pane keeps its own cursor. The pane drops any
//!   command number it has already received.
//! - Every request carries the pane run id. Once a newer run has said
//!   hello, the daemon refuses the older one with 409 `stale_pane`.
//!
//! # Version skew
//!
//! A pane outlives a daemon restart, so an old pane may talk to a new
//! daemon (or the reverse after a rollback). [`CONTRACT_VERSION`] is sent in
//! hello; the reply says which version the daemon will speak, and may ask
//! the pane to finish its turn and exit (`restart_requested`). The rules:
//!
//! 1. Only add; never remove or rename a field, variant or value.
//! 2. Every field added after version 1 has a serde default.
//! 3. The daemon never sends a command kind or enum value newer than the
//!    pane's `contract_version`. A launch that needs a newer version than
//!    the pane speaks is refused at hello ([`LaunchSpec::needs_contract`]),
//!    and a pane uses no launch field newer than the version the daemon
//!    answers with ([`LaunchSpec::for_contract`]).
//! 4. Batches are decoded element by element ([`decode_batch`]). An event
//!    the daemon cannot read is reported in `rejected` and counts as
//!    handled, so the pane never retries it. A command the pane cannot read
//!    is acked `refused` with `error_kind: unsupported`, never dropped.
//!
//! # Sizes
//!
//! The session socket refuses bodies over 4 MiB, so the limits below are
//! on the JSON-encoded size ([`encoded_len`]). A field that would not fit
//! travels as `item_delta` events; the daemon reassembles each field and
//! scrubs it whole before any store, bus or log, then cuts it.
//!
//! An approval's `detail` is cut by the pane to 4 KiB at a UTF-8 boundary
//! (`detail_cut`); the whole content is on the linked item. **Before it
//! stores a cut detail, the daemon drops any trailing fragment that is a
//! prefix of a vault value**, so a cut never leaves half a secret
//! that the scrub cannot recognise.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod command;
pub mod delivery;
pub mod launch;

use std::fmt;

use k5_agent_proto::Event;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use command::{AckResult, Command, DeliverySource};
pub use delivery::{DeliveryState, ParseDeliveryStateError};
pub use launch::{vendor_session_id_ok, LaunchArgs, LaunchArgsError, LaunchSpec, ProfileRules};
/// The contract types a LaunchSpec holds, for a host that doesn't link
/// `k5-agent-proto` itself (the daemon).
pub use k5_agent_proto::{ApprovalMode, IdentityBrief, RawPurpose};

/// The link's contract version, sent in hello.
///
/// - 1: the first version.
/// - 2: [`LaunchSpec::identity_brief`] and [`ProfileRules::sign_in_argv`].
///   The daemon refuses the hello of a pane below 2 when the stored launch
///   needs them ([`LaunchSpec::needs_contract`]), never clamping: that pane
///   would start its agent without its identity brief, or print the brief.
/// - 3: `raw_open` says what the raw run is for (the raw CLI, or sign-in:
///   `k5_agent_proto::RawPurpose`), and a pane at 3 never refuses a
///   message with [`RAW_OPEN_REASON`] while signing in: it holds it, acks
///   nothing, and takes it once the agent is open again. So a daemon types
///   a refused message into the raw CLI only for a pane at 3 or later
///   ([`RAW_PURPOSE_SINCE`]); from an older pane the same refusal may come
///   from a login command, and nothing is typed.
pub const CONTRACT_VERSION: u32 = 3;

/// The first contract version whose `raw_open` carries a purpose and whose
/// [`RAW_OPEN_REASON`] always means the raw CLI (never sign-in).
pub const RAW_PURPOSE_SINCE: u32 = 3;

/// The reason a pane refuses a message with while the vendor's own app has
/// the PTY ("open the raw CLI here", or the fallback after a failed first
/// handshake). The daemon then types the message into the raw CLI
/// (PRD §5.5 step 2); a refusal with any other reason stays a refusal.
pub const RAW_OPEN_REASON: &str = "the raw CLI is open";

/// The reason a pane refuses with while the vendor's login command has the
/// PTY, in the few cases it must refuse rather than hold (it is exiting,
/// or the command is not a message). The daemon never types on it.
pub const SIGN_IN_REASON: &str = "the agent is signing in";

/// The reason a pane refuses a held message with once the daemon withdrew
/// it (`Command::Withdraw`, contract 3).
pub const WITHDRAWN_REASON: &str = "withdrawn: the agent's turn never ended";

/// The path of the hello route.
pub const ROUTE_HELLO: &str = "/pane/hello";
/// The path of the events route.
pub const ROUTE_EVENTS: &str = "/pane/events";
/// The path of the commands long poll.
pub const ROUTE_COMMANDS: &str = "/pane/commands";
/// The path of the ack route.
pub const ROUTE_ACK: &str = "/pane/ack";

/// The environment variable holding the pane's start-up claim. The daemon
/// puts a random single-use claim there at spawn; the pane redeems it in
/// its first hello and strips the variable before it starts the vendor
/// CLI. Until it is spent, the claim is readable from the pane's start-up
/// environment by same-uid processes; the daemon's peer check (pid and
/// process start time) is what protects it.
///
/// This is the default name; the daemon writes the brand's name from
/// `k2_client::env_names::PANE_CLAIM`, and the pane reads and removes every
/// name in that entry.
pub const CLAIM_ENV: &str = "K2_PANE_CLAIM";

/// The header that carries the link secret on every request after hello.
/// After the first hello (whose body carries it once, to be bound), the
/// secret never goes in a body or a query string.
pub const LINK_SECRET_HEADER: &str = "X-K2-Pane-Link";

/// How long the commands long poll waits for a command before it returns an
/// empty batch, in seconds.
pub const POLL_WAIT_SECS: u64 = 20;

/// The daemon marks a pane dead after this long with no poll, in seconds:
/// 25 s of room past a [`POLL_WAIT_SECS`] wait to reconnect on a busy
/// daemon.
pub const PANE_DEAD_AFTER_SECS: u64 = 45;

/// The most elements in one events batch, and in one commands reply.
pub const MAX_BATCH_LEN: usize = 256;

/// The most bytes one batch's JSON body may hold (the socket's own limit is
/// 4 MiB).
pub const MAX_BATCH_BYTES: usize = 3 * 1024 * 1024;

/// The most bytes one event's JSON may hold. Text that would not fit goes
/// as `item_delta` events.
pub const MAX_EVENT_BYTES: usize = 1024 * 1024;

/// The most bytes of one `deliver` command's JSON encoding (not of its raw
/// text: escaping can make the encoding several times longer). The daemon
/// refuses a bigger message with `too_large` when it is sent. The pane's
/// `user_message` echo of a large delivery streams as `text` deltas.
pub const MAX_DELIVER_BYTES: usize = 2 * 1024 * 1024;

/// The most bytes one streamed field (an item's `text`, `output`, `diff`,
/// ...) may grow to across all its `item_delta` events, 64 MiB. Past it the
/// pane stops sending deltas for that field and sends the item whole with
/// its true `size`; the daemon keeps what it has and marks the field cut.
///
/// Error text and plan entries do not stream: the pane cuts each at
/// [`k5_agent_proto::FIELD_MAX_BYTES`] (64 KiB) on a UTF-8 boundary and
/// sets the item's cut flag. As with an approval's `detail`, the daemon
/// drops any trailing fragment of a cut field that is a prefix of a vault
/// value before it stores it. A snippet edit whose event would pass
/// [`MAX_EVENT_BYTES`] is sent as a unified diff instead, which streams (a
/// driver rule).
pub const MAX_STREAMED_FIELD_BYTES: u64 = 64 * 1024 * 1024;

/// Room for a batch's own JSON around one element: its keys, two `u64`
/// numbers and brackets. A test measures the real envelope against this.
pub const BATCH_ENVELOPE_BYTES: usize = 1024;

/// The most events the pane keeps in memory while the daemon is away (§9).
/// Past this, or past [`PANE_BUFFER_MAX_BYTES`], it sends a
/// [`LinkItem::Gap`] and
/// reads the turn back from the vendor.
pub const PANE_BUFFER_MAX_EVENTS: usize = 20_000;

/// The most bytes of event JSON the pane keeps in memory while the daemon
/// is away. It keeps only the newest whole object per item id.
pub const PANE_BUFFER_MAX_BYTES: usize = 16 * 1024 * 1024;

// The limits fit the session socket's 4 MiB body cap and each other.
const _: () = assert!(MAX_BATCH_BYTES < 4 * 1024 * 1024);
const _: () = assert!(MAX_EVENT_BYTES <= MAX_BATCH_BYTES);
const _: () = assert!(MAX_DELIVER_BYTES + BATCH_ENVELOPE_BYTES <= MAX_BATCH_BYTES);
const _: () = assert!(PANE_DEAD_AFTER_SECS > POLL_WAIT_SECS + 20);

/// One element with its place in the session's numbering and the sender's
/// clock.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Numbered<T> {
    /// The number; rising, never reused in a session, gaps allowed.
    pub seq: u64,
    /// When the sender made it: its wall clock, in Unix milliseconds. After
    /// a daemon restart this, not the time of receipt, dates the event.
    pub at_ms: u64,
    /// The event or command itself.
    pub body: T,
}

/// One pane process: 1 to 64 characters of `A-Z a-z 0-9 . _ -`, so it goes
/// in a query string as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PaneRunId(String);

impl PaneRunId {
    /// A run id, when `id` is 1 to 64 characters of `A-Z a-z 0-9 . _ -`.
    pub fn new(id: impl Into<String>) -> Option<PaneRunId> {
        let id = id.into();
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        ok.then_some(PaneRunId(id))
    }

    /// The id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PaneRunId {
    type Error = String;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        PaneRunId::new(id.clone()).ok_or_else(|| format!("not a pane run id: {id:?}"))
    }
}

impl From<PaneRunId> for String {
    fn from(id: PaneRunId) -> String {
        id.0
    }
}

impl fmt::Display for PaneRunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The body of `POST /pane/hello`. Everything in it is known at first
/// contact, before the vendor CLI starts; what the handshake learns arrives
/// in the `session` event.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloRequest {
    /// The contract version the pane speaks ([`CONTRACT_VERSION`]).
    pub contract_version: u32,
    /// The k5-agent binary's version.
    pub pane_version: String,
    /// This pane process.
    pub pane_run_id: PaneRunId,
    /// The last event number this pane assigned; absent when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_seq: Option<u64>,
    /// The start-up claim from [`CLAIM_ENV`], on the first hello of a pane
    /// process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<String>,
    /// The secret the pane generated (32 random bytes, hex). The daemon
    /// binds its hash on first use; later requests carry it in
    /// [`LINK_SECRET_HEADER`].
    pub link_secret: String,
}

/// Never prints the claim or the secret.
impl fmt::Debug for HelloRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HelloRequest")
            .field("contract_version", &self.contract_version)
            .field("pane_version", &self.pane_version)
            .field("pane_run_id", &self.pane_run_id)
            .field("last_event_seq", &self.last_event_seq)
            .field("claim", &self.claim.as_ref().map(|_| "<redacted>"))
            .field("link_secret", &"<redacted>")
            .finish()
    }
}

/// The reply to hello.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HelloResponse {
    /// The contract version the daemon will speak: at most the pane's.
    pub contract_version: u32,
    /// The pane is too old for this daemon: it finishes the turn in flight,
    /// then exits, so the next wake starts a new pane.
    #[serde(default)]
    pub restart_requested: bool,
    /// The highest event number the daemon has stored for this session; 0
    /// when it has none. A restarted pane numbers on from here.
    pub last_stored_seq: u64,
    /// The cursor to poll commands from: the number of the next command
    /// this pane will be served.
    pub next_command_seq: u64,
    /// The session's settings.
    pub settings: SessionSettings,
    /// How to start the vendor CLI, as the daemon read the launch.
    pub launch: LaunchSpec,
}

/// The settings the daemon hands the pane in hello.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSettings {
    /// Whether the daemon keeps a trace for this session (§6.4).
    pub trace_enabled: bool,
}

/// The body of `POST /pane/events`. The pane sends typed elements
/// (`EventsRequest`); the daemon reads `EventsRequest<serde_json::Value>`
/// and decodes the elements one by one with [`decode_batch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventsRequest<T = Numbered<LinkItem>> {
    /// The sending pane process.
    pub pane_run_id: PaneRunId,
    /// The events, at most [`MAX_BATCH_LEN`], numbers rising.
    pub events: Vec<T>,
}

/// The reply to `POST /pane/events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventsResponse {
    /// The highest event number stored (gaps are legal).
    pub stored_through: u64,
    /// Elements the daemon could not read. Each counts as handled: the
    /// pane never sends it again.
    #[serde(default)]
    pub rejected: Vec<Rejected>,
}

/// One element of a batch the receiver could not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rejected {
    /// The element's number.
    pub seq: u64,
    /// Why, in plain words.
    pub reason: String,
}

/// The query of `GET /pane/commands`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandsQuery {
    /// The polling pane process.
    pub pane_run_id: PaneRunId,
    /// Serve commands numbered from this one on (inclusive):
    /// `next_command_seq` from hello, then one past the last command
    /// received. The poll cursor (§6.1) is this `from`.
    pub from: u64,
    /// How long to wait for a command, in seconds ([`POLL_WAIT_SECS`]).
    pub wait: u64,
}

impl CommandsQuery {
    /// The query string, without the `?`.
    pub fn to_query(&self) -> String {
        format!(
            "pane_run_id={}&from={}&wait={}",
            self.pane_run_id, self.from, self.wait
        )
    }
}

/// The reply to `GET /pane/commands`: the commands from `from` on, possibly
/// none when the wait ran out. The daemon sends typed commands; the pane
/// reads `CommandsResponse<serde_json::Value>` and decodes the elements one
/// by one with [`decode_batch`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandsResponse<T = Numbered<Command>> {
    /// The commands, at most [`MAX_BATCH_LEN`], numbers rising.
    pub commands: Vec<T>,
}

/// The body of `POST /pane/ack`: what became of one command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AckRequest {
    /// The acking pane process.
    pub pane_run_id: PaneRunId,
    /// The number of the command this answers.
    pub command_seq: u64,
    /// The delivery the command carried, for a `deliver` command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// What happened.
    pub result: AckResult,
}

/// One element of an events batch: an agent event, a gap marker, one of
/// the driver's log lines, or an audit record.
///
/// On the wire all are objects tagged with `kind`; `gap`, `log` and `audit`
/// are the link's own kinds, and `k5-agent-proto` must never add an event
/// kind of those names. A daemon older than `log` and `audit` rejects that
/// one element and stores the rest (per-element decoding).
// Nearly every element is an event and a gap is rare, so boxing the event
// would cost an allocation per element to save space on the rare one.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum LinkItem {
    /// An event from the agent.
    Event(Event),
    /// Events were lost (the pane's buffer overflowed); the pane re-reads
    /// the turn from the vendor after this.
    Gap(Gap),
    /// One of the driver's log lines (content-free by the driver's rule;
    /// the daemon still treats it as untrusted text).
    Log(LinkLog),
    /// A typed audit record: a never-ask answer, or a refused request.
    Audit(LinkAudit),
}

/// The most bytes of a [`LinkLog`] line the daemon keeps.
pub const MAX_LOG_LINE_BYTES: usize = 512;

/// A driver's log line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkLog {
    /// How much it matters.
    #[serde(default)]
    pub level: LogLevel,
    /// The line: ids, kinds, methods and counts. Untrusted on the daemon's
    /// side: capped at [`MAX_LOG_LINE_BYTES`], one line, never parsed.
    pub line: String,
}

/// A log line's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    /// Worth a line.
    #[default]
    Info,
    /// Something refused or late.
    Warn,
}

/// A typed audit record, with no content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkAudit {
    /// What happened (`audit` on the wire: `kind` is the element's tag).
    #[serde(rename = "audit")]
    pub kind: AuditKind,
    /// The vendor's session id (empty before a session existed).
    pub session_id: String,
    /// The protocol method concerned.
    pub method: String,
    /// When, in milliseconds since the Unix epoch, by the pane's clock (the
    /// newest, when `count` is over one).
    pub at_ms: u64,
    /// How many of these (same kind and method) this record stands for: the
    /// pane folds repeats within a minute into one.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub count: u32,
}

/// The most bytes of an audit record's `method` and `session_id`.
pub const MAX_AUDIT_FIELD_BYTES: usize = 128;

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

/// What an audit record is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKind {
    /// The driver answered a permission request itself (never-ask mode).
    AutoAnswer,
    /// The driver refused a request it does not serve (a file system or
    /// terminal request).
    RefusedRequest,
}

/// The events numbered `from_seq` through `to_seq` were lost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gap {
    /// The first lost number.
    pub from_seq: u64,
    /// The last lost number.
    pub to_seq: u64,
    /// Why, in plain words.
    pub reason: String,
}

/// The wire form of a gap marker, a log line or an audit record: the body
/// with its `kind`.
#[derive(Serialize)]
struct Tagged<'a, T: Serialize> {
    kind: &'static str,
    #[serde(flatten)]
    body: &'a T,
}

impl Serialize for LinkItem {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            LinkItem::Event(event) => event.serialize(serializer),
            LinkItem::Gap(gap) => Tagged { kind: "gap", body: gap }.serialize(serializer),
            LinkItem::Log(log) => Tagged { kind: "log", body: log }.serialize(serializer),
            LinkItem::Audit(audit) => Tagged { kind: "audit", body: audit }.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for LinkItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let kind = value.get("kind").and_then(serde_json::Value::as_str);
        if kind == Some("gap") {
            serde_json::from_value(value)
                .map(LinkItem::Gap)
                .map_err(D::Error::custom)
        } else if kind == Some("log") {
            serde_json::from_value(value).map(LinkItem::Log).map_err(D::Error::custom)
        } else if kind == Some("audit") {
            serde_json::from_value(value).map(LinkItem::Audit).map_err(D::Error::custom)
        } else {
            serde_json::from_value(value)
                .map(LinkItem::Event)
                .map_err(D::Error::custom)
        }
    }
}

/// Why a `/pane/*` request was refused, or why the pane cannot reach its
/// daemon. These are the link's own errors, apart from the agent's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkErrorKind {
    /// A newer pane process has said hello for this session; this one's
    /// requests are refused (409).
    StalePane,
    /// The start-up claim was already used or is unknown; the pane cannot
    /// join its session (403).
    ClaimSpent,
    /// The daemon refused the calling process: not the process it started,
    /// by pid and start time (403).
    PeerRefused,
    /// A body over the link's limits (413).
    TooLarge,
    /// The daemon is not ready for this pane yet (it has not recorded the
    /// PTY child it started): retry after [`LinkError::retry_after_ms`]
    /// (503). Never a refusal for good.
    NotReady,
    /// The pane could not reach its daemon after its retries (the pane's
    /// own state; the daemon never sends it).
    DaemonUnreachable,
    /// The session was ended on purpose (403): the owner stopped it, its
    /// workspace was removed, or its claim was voided deliberately. The
    /// one refusal that makes a pane end its agent: it acks what it holds
    /// `refused`, ends the vendor CLI and exits cleanly. Every other
    /// refusal after hello leaves the agent running (the pane detaches).
    Ended,
}

/// The body of a refused `/pane/*` request, hello included, so the pane can
/// say plainly why it cannot go on.
///
/// The HTTP status is what the pane acts on (503: retry; 409, 403, 413: do
/// not); the body is for the message, and a pane that cannot read a newer
/// `error_kind` still acts on the status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkError {
    /// Which error.
    pub error_kind: LinkErrorKind,
    /// Plain words for a person.
    pub message: String,
    /// For [`LinkErrorKind::NotReady`]: how long to wait before retrying,
    /// in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

/// The length of `value`'s JSON encoding, the size every limit here is
/// measured in.
pub fn encoded_len<T: Serialize>(value: &T) -> Result<usize, serde_json::Error> {
    serde_json::to_vec(value).map(|bytes| bytes.len())
}

/// One batch element that did not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementError {
    /// The element's `seq`, when it had a readable one. Without it the
    /// element cannot be rejected or acked, and the whole request is
    /// refused.
    pub seq: Option<u64>,
    /// Why, in plain words.
    pub reason: String,
}

/// Decodes a batch element by element, so one element a receiver cannot
/// read (a newer kind, a newer enum value) never loses the others.
///
/// **A reason never quotes the element.** serde's own message names the
/// offending value (an unknown kind, a whole wrong-typed string), and a
/// rejected element's reason is logged and sent back before any scrub. So
/// the reason is built from the element's index in the batch, serde's
/// error category and the position only: `element 3: data error at line 1
/// column 42`.
pub fn decode_batch<T: DeserializeOwned>(
    elements: Vec<serde_json::Value>,
) -> Vec<Result<T, ElementError>> {
    elements
        .into_iter()
        .enumerate()
        .map(|(index, element)| {
            let seq = element.get("seq").and_then(serde_json::Value::as_u64);
            serde_json::from_value(element).map_err(|e| ElementError {
                seq,
                reason: element_reason(index, &e),
            })
        })
        .collect()
}

/// A rejected element's reason: its index, serde's category and the
/// position, never serde's message (which quotes the input).
fn element_reason(index: usize, e: &serde_json::Error) -> String {
    let category = match e.classify() {
        serde_json::error::Category::Io => "read error",
        serde_json::error::Category::Syntax => "syntax error",
        serde_json::error::Category::Data => "data error (an unknown kind or value, a missing field, or a wrong type)",
        serde_json::error::Category::Eof => "unexpected end",
    };
    if e.line() == 0 {
        format!("element {index}: {category}")
    } else {
        format!("element {index}: {category} at line {} column {}", e.line(), e.column())
    }
}
