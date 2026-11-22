//! The exact state of one delivery to a pane session (§6.1), stored as TEXT
//! on the `pane_commands` table (§13 S1). `msg_deliveries` keeps
//! the delivery log's own `state` (migration 0355), not this one.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Where one delivery to a pane session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    /// The daemon holds it; the pane has not taken it.
    Queued,
    /// Held because the agent is still starting (before initialize and
    /// session setup finish). The `no_response` timeout has not begun.
    ///
    /// No wire message carries it: the daemon sets it itself while the
    /// session's `pane_sessions.state` is `starting`, and the agent counts
    /// as ready when the pane's `session` event arrives.
    Starting,
    /// The agent showed it took the prompt. `delivered` means this.
    Accepted,
    /// The agent began working on it (from the `turn_started` event).
    TurnStarted,
    /// A turn is running and this agent cannot steer; it goes in when the
    /// turn ends.
    WaitingInTurn,
    /// The agent refused it.
    Refused,
    /// The pane or the agent is gone, the agent never answered, or the turn
    /// failed.
    Failed,
}

impl DeliveryState {
    /// Every state, in order.
    pub fn all() -> &'static [DeliveryState] {
        &[
            DeliveryState::Queued,
            DeliveryState::Starting,
            DeliveryState::Accepted,
            DeliveryState::TurnStarted,
            DeliveryState::WaitingInTurn,
            DeliveryState::Refused,
            DeliveryState::Failed,
        ]
    }

    /// The state as stored in a TEXT column, the same string as on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryState::Queued => "queued",
            DeliveryState::Starting => "starting",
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
        DeliveryState::all()
            .iter()
            .copied()
            .find(|state| state.as_str() == s)
            .ok_or_else(|| ParseDeliveryStateError(s.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails to compile when a state is added, so `all()` is looked at again.
    fn position(state: DeliveryState) -> usize {
        match state {
            DeliveryState::Queued => 0,
            DeliveryState::Starting => 1,
            DeliveryState::Accepted => 2,
            DeliveryState::TurnStarted => 3,
            DeliveryState::WaitingInTurn => 4,
            DeliveryState::Refused => 5,
            DeliveryState::Failed => 6,
        }
    }

    #[test]
    fn all_lists_every_state_once() {
        assert_eq!(DeliveryState::all().len(), 7);
        for (i, &state) in DeliveryState::all().iter().enumerate() {
            assert_eq!(position(state), i, "{state:?} out of place in all()");
        }
    }

    #[test]
    fn every_state_round_trips_through_its_string() {
        for &state in DeliveryState::all() {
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
