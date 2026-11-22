//! What the pane reports (§6.2). Each event carries the whole current
//! object, not a change to it, so a replay after a restart is safe.

use serde::{Deserialize, Serialize};

use crate::error::ErrorKind;
use crate::item::Item;

/// One thing the pane reports to the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// The session as it stands: harness, versions, vendor session id,
    /// model and capabilities. Sent again whenever any of them changes.
    Session(SessionInfo),
    /// The agent began a turn.
    TurnStarted {
        /// The turn's id.
        turn_id: String,
        /// The delivery that caused the turn, when one did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_id: Option<String>,
    },
    /// A turn ended, with its outcome.
    TurnEnded(TurnEnded),
    /// One item inside a turn, as it stands now.
    Item {
        /// The turn the item belongs to.
        turn_id: String,
        /// The item.
        item: Item,
    },
    /// One item that arrived with no turn in flight (a background command
    /// reporting, a wake inside the vendor's CLI). Stored against the
    /// session with no turn.
    SessionItem {
        /// The item.
        item: Item,
    },
    /// The vendor asked for an approval.
    ApprovalAsked(ApprovalAsked),
    /// An approval request closed: answered, or withdrawn by the vendor.
    ApprovalClosed(ApprovalClosed),
    /// The person opened the raw CLI in this terminal (§5.5).
    RawOpen,
    /// The raw CLI closed and the pane is back.
    RawClosed,
    /// Something went wrong.
    Error {
        /// Which of the closed list of errors this is.
        error_kind: ErrorKind,
        /// Plain words for a person.
        message: String,
    },
}

/// What the agent reported it can do (§4). Never assumed: a capability the
/// agent did not report is false.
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

/// The session as the agent reported it: the body of the `session` event
/// and what a [`crate::Driver`] returns when it opens or resumes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// The harness, as K2 names its presets.
    pub harness: String,
    /// The vendor CLI's version.
    pub cli_version: String,
    /// The protocol the pane speaks to the CLI.
    pub protocol_name: String,
    /// That protocol's version, as agreed in the handshake.
    pub protocol_version: String,
    /// The vendor's session id, once there is a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_session_id: Option<String>,
    /// The model in use, as the agent names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What the agent reported it can do.
    pub capabilities: Capabilities,
}

/// The body of the `turn_ended` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnEnded {
    /// The turn's id.
    pub turn_id: String,
    /// The delivery that caused the turn, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    /// How the turn ended. The delivery state, the activity row and the
    /// Thread all read this, so a failed turn never shows as done.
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
    /// The adapter's profile said so: the vendor reported a failure as an
    /// ordinary message and a normal stop.
    Profile,
}

/// Token use for one turn, in the units of the usage ledger's `turns`
/// table. A count the agent did not report is 0.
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

/// The body of the `approval_asked` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalAsked {
    /// The request's id. The same id is re-announced after a restart, so an
    /// answer given meanwhile still lands.
    pub request_id: String,
    /// The turn it was asked in; absent when no turn was in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// What the vendor is asking, in its words.
    pub title: String,
    /// The answers the vendor offers.
    pub options: Vec<ApprovalOption>,
    /// A true stop: a question, an expired login or a choice with no safe
    /// default. It is never auto-answered and always becomes a card.
    pub true_stop: bool,
}

/// One answer a vendor offers to an approval request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalOption {
    /// The option's id, sent back in an `answer` command.
    pub id: String,
    /// The option's label, in the vendor's words.
    pub label: String,
}

/// The body of the `approval_closed` event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalClosed {
    /// The request's id.
    pub request_id: String,
    /// The turn it was asked in; absent when no turn was in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// The option chosen; absent when the vendor withdrew the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_id: Option<String>,
    /// Who answered; absent when the vendor withdrew the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<Answerer>,
}

/// Who answered an approval request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answerer {
    /// The pane, in never-ask mode.
    Auto,
    /// A person, on a card.
    Person,
    /// Another agent, on a card.
    Agent,
}
