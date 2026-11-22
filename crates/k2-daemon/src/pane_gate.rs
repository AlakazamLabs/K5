//! `pane_gate::check`: the one function every turn in and every event out
//! of a pane session passes (§6.3).
//!
//! There are two checks:
//! 1. **Sizes are bounded**: an event at most `MAX_EVENT_BYTES` of JSON, a
//!    `deliver` command at most `MAX_DELIVER_BYTES`, any other command at
//!    most `MAX_EVENT_BYTES`.
//! 2. **A session reports only for itself**: the session the request
//!    authenticated as (the row whose secret matched) is the session whose
//!    socket it arrived on. This holds by construction: the route loads the
//!    row by the socket's session, so the check cannot fail; it is kept as
//!    the place a cross-session path would be caught. The control that
//!    matters is the credential and the peer check.
//!
//! The cgroup identity (where isolation is on) is not checked here, and
//! content is not judged. The caller check itself is the pane-link
//! credential (`pane_link::auth`).

use k5_agent_link::{MAX_DELIVER_BYTES, MAX_EVENT_BYTES};

/// Which way an item travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// A command, daemon to pane.
    TurnIn {
        /// The command is a `deliver`.
        deliver: bool,
    },
    /// An event (or gap marker), pane to daemon.
    EventOut,
}

/// The session a request is for.
#[derive(Debug, Clone, Copy)]
pub struct GateSession<'a> {
    /// The session whose socket the request arrived on.
    pub socket_session: &'a str,
    /// The session whose credential the request presented.
    pub credential_session: &'a str,
}

/// Why an item was refused. Plain words with no item content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Over the size limit for its direction.
    TooLarge,
    /// The credential belongs to another session.
    OtherSession,
}

impl Refusal {
    /// The words for a `rejected` reason or a log line.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::TooLarge => "over the link's size limit",
            Refusal::OtherSession => "another session's credential",
        }
    }
}

/// Check one item of `encoded_len` JSON bytes.
pub fn check(session: GateSession<'_>, direction: Direction, encoded_len: usize) -> Result<(), Refusal> {
    if session.socket_session != session.credential_session {
        return Err(Refusal::OtherSession);
    }
    let limit = match direction {
        Direction::TurnIn { deliver: true } => MAX_DELIVER_BYTES,
        Direction::TurnIn { deliver: false } | Direction::EventOut => MAX_EVENT_BYTES,
    };
    if encoded_len > limit {
        return Err(Refusal::TooLarge);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(s: &str) -> GateSession<'_> {
        GateSession { socket_session: s, credential_session: s }
    }

    #[test]
    fn sizes_are_bounded_per_direction() {
        assert_eq!(check(own("s"), Direction::EventOut, MAX_EVENT_BYTES), Ok(()));
        assert_eq!(check(own("s"), Direction::EventOut, MAX_EVENT_BYTES + 1), Err(Refusal::TooLarge));
        assert_eq!(check(own("s"), Direction::TurnIn { deliver: true }, MAX_DELIVER_BYTES), Ok(()));
        assert_eq!(check(own("s"), Direction::TurnIn { deliver: true }, MAX_DELIVER_BYTES + 1), Err(Refusal::TooLarge));
        assert_eq!(check(own("s"), Direction::TurnIn { deliver: false }, MAX_EVENT_BYTES + 1), Err(Refusal::TooLarge));
    }

    /// At the gate: a credential for session A is refused for
    /// session B, whatever the item.
    #[test]
    fn a_session_cannot_report_for_another_session() {
        let other = GateSession { socket_session: "session-b", credential_session: "session-a" };
        assert_eq!(check(other, Direction::EventOut, 10), Err(Refusal::OtherSession));
        assert_eq!(check(other, Direction::TurnIn { deliver: true }, 10), Err(Refusal::OtherSession));
    }
}
