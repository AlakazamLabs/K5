//! The closed list of error kinds. There is no catch-all: a new kind of
//! failure gets a new name here, on both sides at once.

use serde::{Deserialize, Serialize};

/// What went wrong, for an `error` event or a [`crate::DriverError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// The CLI started but the protocol handshake did not complete.
    HandshakeFailed,
    /// The agent did not report a capability the pane needed for what it
    /// was asked to do.
    CapabilityMissing,
    /// The CLI's version is below the profile's lowest tested version.
    CliTooOld,
    /// The CLI needs the person to sign in; the pane points to the sign-in
    /// key and never handles the login itself.
    SignInRequired,
    /// The vendor CLI's process exited.
    ProcessExited,
    /// The CLI sent something its protocol does not allow.
    ProtocolViolation,
    /// A request to the CLI got no answer within the pane's own deadline.
    RequestTimeout,
    /// A message arrived mid-turn and this protocol cannot steer.
    SteerUnsupported,
    /// An interrupt was sent and the turn did not stop within the deadline.
    InterruptTimeout,
    /// A resume was asked of an agent that cannot resume or load.
    ResumeUnsupported,
    /// The agent could not resume the session (its store is gone, or it
    /// refused).
    ResumeFailed,
    /// The vendor said the person's plan is rate limited.
    RateLimited,
    /// The vendor reported an error of its own (an API failure, a refusal
    /// the profile recognised).
    VendorError,
    /// An event or message is bigger than the link allows.
    TooLarge,
    /// The pane could not reach the daemon after its retries.
    DaemonUnreachable,
    /// The pane's buffer filled while the daemon was away; events were
    /// dropped and the turn is read back from the vendor with a gap marker.
    BufferOverflow,
}

impl ErrorKind {
    /// Every kind, in order.
    pub const ALL: [ErrorKind; 16] = [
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
    ];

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

    /// Fails to compile when a kind is added, so `ALL` is looked at again.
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
        }
    }

    #[test]
    fn as_str_is_the_wire_name_for_every_kind() {
        for (i, kind) in ErrorKind::ALL.into_iter().enumerate() {
            assert_eq!(position(kind), i, "{kind:?} out of place in ALL");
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
