//! The exact state of one delivery (§6.1), recorded on its row in the
//! delivery journal as TEXT.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Where one delivery to a pane session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// The daemon holds it; the pane has not taken it.
    Queued,
    /// The vendor agent took the prompt call. `delivered` means this.
    Accepted,
    /// The agent began working on it.
    TurnStarted,
    /// A turn is running and this protocol cannot steer; it goes in when the
    /// turn ends.
    WaitingInTurn,
    /// The agent refused it.
    Refused,
    /// The pane or the agent is gone, or the turn failed.
    Failed,
}

impl DeliveryState {
    /// Every state, in order.
    pub const ALL: [DeliveryState; 6] = [
        DeliveryState::Queued,
        DeliveryState::Accepted,
        DeliveryState::TurnStarted,
        DeliveryState::WaitingInTurn,
        DeliveryState::Refused,
        DeliveryState::Failed,
    ];

    /// The state as stored in the journal's TEXT column, the same string as
    /// on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryState::Queued => "queued",
            DeliveryState::Accepted => "accepted",
            DeliveryState::TurnStarted => "turn_started",
            DeliveryState::WaitingInTurn => "waiting_in_turn",
            DeliveryState::Refused => "refused",
            DeliveryState::Failed => "failed",
        }
    }
}

impl fmt::Display for DeliveryState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A stored string that names no delivery state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseDeliveryStateError(pub String);

impl fmt::Display for ParseDeliveryStateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a delivery state: {:?}", self.0)
    }
}

impl std::error::Error for ParseDeliveryStateError {}

impl FromStr for DeliveryState {
    type Err = ParseDeliveryStateError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        DeliveryState::ALL
            .into_iter()
            .find(|state| state.as_str() == s)
            .ok_or_else(|| ParseDeliveryStateError(s.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails to compile when a state is added, so `ALL` is looked at again.
    fn position(state: DeliveryState) -> usize {
        match state {
            DeliveryState::Queued => 0,
            DeliveryState::Accepted => 1,
            DeliveryState::TurnStarted => 2,
            DeliveryState::WaitingInTurn => 3,
            DeliveryState::Refused => 4,
            DeliveryState::Failed => 5,
        }
    }

    #[test]
    fn all_lists_every_state_once() {
        for (i, state) in DeliveryState::ALL.into_iter().enumerate() {
            assert_eq!(position(state), i, "{state:?} out of place in ALL");
        }
    }

    #[test]
    fn every_state_round_trips_through_its_string() {
        for state in DeliveryState::ALL {
            let text = state.as_str();
            let parsed: DeliveryState = text.parse().expect("as_str output parses");
            assert_eq!(parsed, state);
            assert_eq!(state.to_string(), text);
            let wire = serde_json::to_value(state).expect("serialises");
            assert_eq!(
                wire,
                serde_json::Value::String(text.to_owned()),
                "wire == column"
            );
        }
    }

    #[test]
    fn unknown_string_is_refused() {
        let err = "delivered"
            .parse::<DeliveryState>()
            .expect_err("not a state");
        assert_eq!(err, ParseDeliveryStateError("delivered".to_owned()));
        assert!("Queued".parse::<DeliveryState>().is_err(), "case matters");
        assert!("".parse::<DeliveryState>().is_err());
    }
}
