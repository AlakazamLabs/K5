//! What a driver reports. Each event carries the whole current object, not
//! a change to it, so a replay is safe; the one exception is
//! [`ItemDelta`], which carries a slice of a large text field.

use serde::{Deserialize, Serialize};

use crate::error::ErrorKind;
use crate::is_false;
use crate::item::Item;

/// One thing a driver reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// The session as it stands: harness, versions, vendor session id,
    /// model and capabilities. Sent after the handshake, and again whenever
    /// any of them changes.
    Session(SessionInfo),
    /// The agent began a turn.
    TurnStarted(TurnStarted),
    /// A turn ended, with its outcome. Every open item of the turn is
    /// settled before this is sent.
    ///
    /// **A `turn_ended` with no `turn_started` before it** (a turn id never
    /// heard of) means a start that failed before the agent took the
    /// message, reported this way because the caller of `start_turn` had
    /// stopped waiting. It carries the message's `delivery_id`; `outcome` is
    /// `failed` or `interrupted`, and the ACP driver puts the error in
    /// `stop_reason` as `<error_kind>: <words>`. It is not a turn: a
    /// consumer settles the message as failed and opens no turn for it.
    TurnEnded(TurnEnded),
    /// One item inside a turn, as it stands now.
    Item(TurnItem),
    /// One item that arrived with no turn in flight (a background command
    /// reporting, a wake inside the vendor's CLI).
    SessionItem(SessionItem),
    /// A slice of a streaming text field of one item.
    ItemDelta(ItemDelta),
    /// The vendor asked for an approval, or asked a question.
    ApprovalAsked(ApprovalAsked),
    /// An approval request closed: answered, or withdrawn by the vendor.
    ApprovalClosed(ApprovalClosed),
    /// The raw CLI took over the terminal: the person opened it, or the
    /// protocol handshake failed and the host fell back to it.
    RawOpen(RawOpen),
    /// The raw CLI closed and the protocol view is back.
    RawClosed,
    /// Something went wrong.
    Error(ErrorReport),
}

/// What the agent reported it can do. Never assumed: a capability the agent
/// did not report is false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    /// It can load a past session and replay it.
    pub load: bool,
    /// It can resume a past session without replaying it.
    pub resume: bool,
    /// It takes a message in the middle of a turn.
    pub steer: bool,
    /// It can fork a session.
    pub fork: bool,
    /// It takes images in a prompt.
    pub images: bool,
    /// It asks for approvals by protocol.
    pub approvals: bool,
    /// It reports its reasoning.
    pub reasoning: bool,
}

/// The session as the agent reported it: the body of the `session` event,
/// and what [`crate::Driver::open`] and [`crate::Driver::new_session`]
/// return.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// The host's name for the agent (`grok`, `agy`, `claude`, ...).
    pub harness: String,
    /// The vendor CLI's version, as it reported it.
    pub cli_version: String,
    /// The protocol spoken to the CLI (`acp`, `codex-app-server`, ...).
    pub protocol_name: String,
    /// That protocol's version, as agreed in the handshake.
    pub protocol_version: String,
    /// The vendor's session id, once there is a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_session_id: Option<String>,
    /// The model in use, as the agent names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The models the agent offers, as it listed them; empty when it listed
    /// none (or not yet: some agents list models only after sign-in).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<ModelInfo>,
    /// What the agent reported it can do.
    pub capabilities: Capabilities,
}

/// One model an agent offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// The model's id, as the agent takes it back ([`crate::Driver::set_model`]).
    pub id: String,
    /// The model's name for a person, when the agent gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The body of the `turn_started` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnStarted {
    /// The turn's id: unique within the K2 session, across pane runs (a
    /// re-mint or a takeover never reuses one); the host keys a turn by it.
    pub turn_id: String,
    /// The host's id for the message that caused the turn, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
}

/// The body of the `turn_ended` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnEnded {
    /// The turn's id.
    pub turn_id: String,
    /// The host's id for the message that caused the turn, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// How the turn ended. A failed turn must never show as done.
    pub outcome: TurnOutcome,
    /// Who decided the outcome.
    pub outcome_source: OutcomeSource,
    /// The vendor's own stop reason, as it gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// The turn's token use, when the agent reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    /// The agent finished the turn.
    Ok,
    /// The turn failed.
    Failed,
    /// The turn was interrupted.
    Interrupted,
    /// The agent refused the turn.
    Refused,
}

/// Who decided a turn's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutcomeSource {
    /// The vendor's protocol said so.
    Protocol,
    /// The driver's profile said so: an agent message matched one of
    /// [`crate::DriverProfile::failure_patterns`] and the vendor then
    /// reported a normal stop.
    Profile,
}

/// Token use for one turn. A count the agent did not report is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// Input tokens not read from a cache.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Input tokens read from a cache.
    pub cache_read_tokens: u64,
    /// Input tokens written to a cache.
    pub cache_write_tokens: u64,
    /// Reasoning tokens.
    pub reasoning_tokens: u64,
}

/// The body of the `item` event: one item of a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnItem {
    /// The turn the item belongs to.
    pub turn_id: String,
    /// The item, whole.
    pub item: Item,
}

/// The body of the `session_item` event: one item with no turn in flight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionItem {
    /// The item, whole.
    pub item: Item,
}

/// The body of the `item_delta` event: a slice of one streaming text field.
///
/// The item itself is sent whole with that field empty, `streamed: true`
/// and, once known, `size`. The receiver reassembles the field from the
/// deltas by offset; a repeated delta writes the same bytes again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemDelta {
    /// The item the text belongs to.
    pub item_id: String,
    /// The turn, when the item belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// Which field the text belongs to.
    pub field: ItemDeltaField,
    /// Where the slice starts in the field, in bytes of UTF-8.
    pub offset: u64,
    /// The slice.
    pub text: String,
}

/// Which text field an [`ItemDelta`] writes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemDeltaField {
    /// The `text` of a `user_message` or `agent_message`.
    Text,
    /// The `text` of a `reasoning` item.
    Reasoning,
    /// The `output` of a `tool_call` or `command_output`.
    Output,
    /// The `diff` of a `file_edit` whose change is a `unified_diff`.
    Diff,
    /// The `input` of a `tool_call`: the deltas carry the input's JSON
    /// encoding, which the receiver parses once it is whole.
    Input,
}

/// The workspace's approval mode, as the host set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    /// The default: the driver sets the vendor's never-ask mode, or the host
    /// answers each request "allow" at once and records it. True stops
    /// still go to a person.
    Never,
    /// A person chose it: each request goes to a person.
    Ask,
}

/// The body of the `approval_asked` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalAsked {
    /// The request's id. The same id is re-announced after a restart, so an
    /// answer given meanwhile still lands.
    pub request_id: String,
    /// The turn it was asked in; absent when no turn was in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// The item (usually a tool call) the request is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// What the vendor is asking, in its words.
    pub title: String,
    /// What is being approved, in brief: the command, or the diff. At most
    /// [`DETAIL_MAX_BYTES`]; see [`cut_detail`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `detail` was cut to [`DETAIL_MAX_BYTES`]; the whole content is on
    /// the linked item (`item_id`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub detail_cut: bool,
    /// The answers the vendor offers; empty for a question answered in
    /// words.
    pub options: Vec<ApprovalOption>,
    /// A true stop: a question, an expired login or a choice with no safe
    /// default. It is never auto-answered.
    #[serde(default)]
    pub true_stop: bool,
}

/// The most bytes of an approval's `detail`.
pub const DETAIL_MAX_BYTES: usize = 4096;

/// Cuts `text` to at most [`DETAIL_MAX_BYTES`] at a UTF-8 boundary.
/// Returns the text and whether it was cut (for `detail_cut`).
pub fn cut_detail(text: &str) -> (String, bool) {
    cut_at(text, DETAIL_MAX_BYTES)
}

/// The most bytes of a text field that does not stream: a tool call's
/// `error` and each plan entry's `content`, 64 KiB.
pub const FIELD_MAX_BYTES: usize = 64 * 1024;

/// Cuts `text` to at most [`FIELD_MAX_BYTES`] at a UTF-8 boundary.
/// Returns the text and whether it was cut (for `error_cut` and
/// `content_cut`).
pub fn cut_field(text: &str) -> (String, bool) {
    cut_at(text, FIELD_MAX_BYTES)
}

fn cut_at(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

/// One answer a vendor offers to an approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    /// The option's id, sent back with the answer.
    pub id: String,
    /// The option's label, in the vendor's words.
    pub label: String,
    /// What choosing it does.
    pub kind: ApprovalOptionKind,
}

/// What choosing an approval option does (ACP's option kinds).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalOptionKind {
    /// Allow this once.
    AllowOnce,
    /// Allow this and its like from now on.
    AllowAlways,
    /// Refuse this once.
    RejectOnce,
    /// Refuse this and its like from now on.
    RejectAlways,
    /// Anything else (a choice between branches, say).
    Other,
}

/// The body of the `approval_closed` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalClosed {
    /// The request's id.
    pub request_id: String,
    /// The turn it was asked in; absent when no turn was in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// The option chosen, when one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    /// The typed answer to a question, when one was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Who answered; absent when the vendor withdrew the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<Answerer>,
}

/// Who answered an approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answerer {
    /// The host, in never-ask mode.
    Auto,
    /// A person.
    Person,
    /// Another agent.
    Agent,
}

/// The body of the `raw_open` event.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawOpen {
    /// Why the host fell back to the raw CLI; absent when a person opened
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<ErrorKind>,
    /// Plain words for a person, with the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// What the vendor's app runs for. Absent means the raw CLI, which is
    /// what every `raw_open` meant before the field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<RawPurpose>,
}

impl RawOpen {
    /// The purpose, with an absent one read as the raw CLI.
    pub fn purpose(&self) -> RawPurpose {
        self.purpose.unwrap_or(RawPurpose::RawCli)
    }
}

/// What a raw run of the vendor's own app is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawPurpose {
    /// The vendor's own terminal app ("open the raw CLI here", or the
    /// fallback after a failed first handshake): messages sent meanwhile
    /// may be typed into it.
    #[default]
    RawCli,
    /// The vendor's login command: nothing is ever typed into it, and a
    /// host holds messages until the agent is open again.
    SignIn,
}

/// The body of the `error` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorReport {
    /// Which of the closed list of errors this is.
    pub error_kind: ErrorKind,
    /// Plain words for a person.
    pub message: String,
}
