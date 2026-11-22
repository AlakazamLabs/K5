//! The closed list of error kinds. There is no catch-all: a new kind of
//! failure gets a new name here. The enum is `#[non_exhaustive]` so that
//! adding a name is not a breaking change for the Rust API.

use serde::{Deserialize, Serialize};

/// What went wrong, for an `error` event, a `raw_open` fallback or a
/// [`crate::DriverError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorKind {
    /// The CLI started but the protocol handshake did not complete.
    HandshakeFailed,
    /// The agent did not report a capability needed for what it was asked
    /// to do.
    CapabilityMissing,
    /// The CLI's version is below the lowest tested version.
    CliTooOld,
    /// The CLI needs the person to sign in. The host points to the vendor's
    /// own login command and never handles the login itself.
    SignInRequired,
    /// The vendor CLI's process exited.
    ProcessExited,
    /// The CLI sent something its protocol does not allow.
    ProtocolViolation,
    /// A request to the CLI got no answer within the driver's own deadline.
    RequestTimeout,
    /// A message arrived mid-turn and this agent cannot steer.
    SteerUnsupported,
    /// An interrupt was sent and the turn did not stop within the deadline.
    InterruptTimeout,
    /// A resume was asked of an agent that can neither resume nor load.
    ResumeUnsupported,
    /// The agent could not resume the session (its store is gone, or it
    /// refused).
    ResumeFailed,
    /// The vendor said the person's plan is rate limited.
    RateLimited,
    /// The vendor reported an error of its own (an API failure, a refusal
    /// the profile recognised).
    VendorError,
    /// A message is bigger than the receiver accepts.
    TooLarge,
    /// The host could not reach its daemon after its retries.
    DaemonUnreachable,
    /// The host's event buffer filled; a `gap` event marks what was lost.
    BufferOverflow,
    /// A newer host process has taken over this session; requests from
    /// this one are refused.
    StalePane,
    /// The receiver does not know this kind of request or value (it is
    /// older than the sender).
    Unsupported,
    /// The agent showed no sign of taking a prompt within the profile's
    /// timeout, counted from when the agent was ready.
    NoResponse,
    /// The host's one-time start-up claim was already used or is unknown;
    /// it cannot join its session.
    ClaimSpent,
    /// The host's daemon refused the calling process (not the process it
    /// started, by pid and start time).
    PeerRefused,
}

impl ErrorKind {
    /// Every kind, in order.
    pub fn all() -> &'static [ErrorKind] {
        &[
            ErrorKind::HandshakeFailed,
            ErrorKind::CapabilityMissing,
            ErrorKind::CliTooOld,
            ErrorKind::SignInRequired,
            ErrorKind::ProcessExited,
            ErrorKind::ProtocolViolation,
            ErrorKind::RequestTimeout,
            ErrorKind::SteerUnsupported,
            ErrorKind::InterruptTimeout,
            ErrorKind::ResumeUnsupported,
            ErrorKind::ResumeFailed,
            ErrorKind::RateLimited,
            ErrorKind::VendorError,
            ErrorKind::TooLarge,
            ErrorKind::DaemonUnreachable,
            ErrorKind::BufferOverflow,
            ErrorKind::StalePane,
            ErrorKind::Unsupported,
            ErrorKind::NoResponse,
            ErrorKind::ClaimSpent,
            ErrorKind::PeerRefused,
        ]
    }

    /// The kind's name, the same string as on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::HandshakeFailed => "handshake_failed",
            ErrorKind::CapabilityMissing => "capability_missing",
            ErrorKind::CliTooOld => "cli_too_old",
            ErrorKind::SignInRequired => "sign_in_required",
            ErrorKind::ProcessExited => "process_exited",
            ErrorKind::ProtocolViolation => "protocol_violation",
            ErrorKind::RequestTimeout => "request_timeout",
            ErrorKind::SteerUnsupported => "steer_unsupported",
            ErrorKind::InterruptTimeout => "interrupt_timeout",
            ErrorKind::ResumeUnsupported => "resume_unsupported",
            ErrorKind::ResumeFailed => "resume_failed",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::VendorError => "vendor_error",
            ErrorKind::TooLarge => "too_large",
            ErrorKind::DaemonUnreachable => "daemon_unreachable",
            ErrorKind::BufferOverflow => "buffer_overflow",
            ErrorKind::StalePane => "stale_pane",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::NoResponse => "no_response",
            ErrorKind::ClaimSpent => "claim_spent",
            ErrorKind::PeerRefused => "peer_refused",
        }
    }
}

impl std::fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fails to compile when a kind is added (inside this crate a match is
    /// exhaustive), so `all()` is looked at again.
    fn position(kind: ErrorKind) -> usize {
        match kind {
            ErrorKind::HandshakeFailed => 0,
            ErrorKind::CapabilityMissing => 1,
            ErrorKind::CliTooOld => 2,
            ErrorKind::SignInRequired => 3,
            ErrorKind::ProcessExited => 4,
            ErrorKind::ProtocolViolation => 5,
            ErrorKind::RequestTimeout => 6,
            ErrorKind::SteerUnsupported => 7,
            ErrorKind::InterruptTimeout => 8,
            ErrorKind::ResumeUnsupported => 9,
            ErrorKind::ResumeFailed => 10,
            ErrorKind::RateLimited => 11,
            ErrorKind::VendorError => 12,
            ErrorKind::TooLarge => 13,
            ErrorKind::DaemonUnreachable => 14,
            ErrorKind::BufferOverflow => 15,
            ErrorKind::StalePane => 16,
            ErrorKind::Unsupported => 17,
            ErrorKind::NoResponse => 18,
            ErrorKind::ClaimSpent => 19,
            ErrorKind::PeerRefused => 20,
        }
    }

    #[test]
    fn all_lists_every_kind_once_and_as_str_is_the_wire_name() {
        assert_eq!(ErrorKind::all().len(), 21);
        for (i, &kind) in ErrorKind::all().iter().enumerate() {
            assert_eq!(position(kind), i, "{kind:?} out of place in all()");
            let wire = serde_json::to_value(kind).expect("serialises");
            assert_eq!(wire, serde_json::Value::String(kind.as_str().to_owned()));
            let back: ErrorKind = serde_json::from_value(wire).expect("deserialises");
            assert_eq!(back, kind);
        }
    }

    #[test]
    fn there_is_no_catch_all() {
        let err = serde_json::from_str::<ErrorKind>("\"unknown\"");
        assert!(err.is_err(), "\"unknown\" must not parse: {err:?}");
    }
}
