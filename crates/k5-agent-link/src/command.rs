//! What the daemon asks of the pane (§6.1, §7), and the pane's answer.

use k5_agent_proto::ErrorKind;
use serde::{Deserialize, Serialize};

use crate::delivery::DeliveryState;

/// One thing the daemon asks the pane to do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    /// Give the agent a message: a new turn, or a steer into the running
    /// one where the agent can steer.
    Deliver {
        /// The source's delivery id, where the source has one: for
        /// `k2 msg` it is the `msg_deliveries` row's id; other sources
        /// name their own (a Thread journal row, a heartbeat fire).
        delivery_id: String,
        /// The message. The whole command's JSON encoding is at most
        /// [`crate::MAX_DELIVER_BYTES`].
        text: String,
        /// Where the message came from.
        source: DeliverySource,
    },
    /// Answer an open approval request by protocol: with an option, a typed
    /// answer to a question, or both.
    Answer {
        /// The request's id, from `approval_asked`.
        request_id: String,
        /// The chosen option's id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        option_id: Option<String>,
        /// The typed answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Who answered, as a display name from the card;
        /// absent when unknown. The pane prints it: "Answered: Allow once
        /// (<name>, in the Thread)".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_by: Option<String>,
    },
    /// Interrupt the running turn.
    Interrupt,
    /// Switch the agent's model.
    SetModel {
        /// The model, as the agent names it.
        model: String,
    },
    /// Close the session and end the pane.
    Stop,
    /// Contract 3 (S4a): drop a message the pane holds for its turn's end,
    /// never started (the daemon gave up on it: K2's 7-day ceiling). The
    /// pane acks the held message `refused` with
    /// [`crate::WITHDRAWN_REASON`], and this command `accepted`; `refused`
    /// when it holds no such message. Never sent to a pane below 3.
    Withdraw {
        /// The held message's delivery id.
        delivery_id: String,
    },
}

/// Where a delivered message came from (§6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliverySource {
    /// `k2 msg` from another agent or a person.
    Msg,
    /// An inbox wake.
    InboxWake,
    /// A heartbeat wake-up prompt.
    Heartbeat,
    /// A Thread message.
    Thread,
    /// A ticket's answer.
    TicketAnswer,
    /// A card's answer.
    CardAnswer,
    /// The compose box.
    Compose,
    /// A wake's body, held until the pane said hello.
    Wake,
}

/// What became of one command. `turn_started` is not here: it comes only
/// from the `turn_started` event, which carries the delivery id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AckResult {
    /// The agent showed it took the prompt: for ACP, its first
    /// `session/update` for that prompt, or the prompt's reply if that came
    /// first. Never sent on bytes written.
    Accepted {
        /// The turn it went into, when already known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
    },
    /// A turn is running and this agent cannot steer; the message goes in
    /// when the turn ends.
    WaitingInTurn,
    /// The agent refused it, or the pane could not read the command
    /// (`error_kind: unsupported`).
    Refused {
        /// Why, in plain words.
        reason: String,
        /// Which error, when one of the closed list fits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_kind: Option<ErrorKind>,
    },
    /// The pane or the agent could not carry it out.
    Failed {
        /// Why, in plain words.
        reason: String,
        /// Which error, when one of the closed list fits (`no_response`,
        /// `sign_in_required`, ...).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_kind: Option<ErrorKind>,
    },
}

impl AckResult {
    /// The ack for a command element the pane could not read.
    pub fn unsupported(reason: impl Into<String>) -> AckResult {
        AckResult::Refused {
            reason: reason.into(),
            error_kind: Some(ErrorKind::Unsupported),
        }
    }

    /// The delivery state this result puts a delivery in.
    pub fn delivery_state(&self) -> DeliveryState {
        match self {
            AckResult::Accepted { .. } => DeliveryState::Accepted,
            AckResult::WaitingInTurn => DeliveryState::WaitingInTurn,
            AckResult::Refused { .. } => DeliveryState::Refused,
            AckResult::Failed { .. } => DeliveryState::Failed,
        }
    }
}
