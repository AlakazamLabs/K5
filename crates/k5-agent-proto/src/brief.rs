//! The identity brief, and command lines that may carry it, kept out of
//! every `Debug` and `Display`.
//!
//! The host tells the agent who it is (its workspace, its address) in a
//! short brief. Either the driver sends it in the protocol's own
//! system-prompt slot ([`crate::OpenParams::identity_brief`]), or the host
//! has already written it into the command line with the vendor's own flag.
//! Either way the text must never reach a log, an error or a debug print:
//! [`IdentityBrief`] prints its size only, and [`ArgvSummary`] prints a
//! command line as its program and how many arguments follow.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The identity brief's text. On the wire it is a plain string; its
/// `Debug` and `Display` print only its size, never the text. Read it with
/// [`IdentityBrief::expose`], only where it is sent to the agent.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdentityBrief(String);

impl IdentityBrief {
    /// Hold `text` as a brief.
    pub fn new(text: impl Into<String>) -> IdentityBrief {
        IdentityBrief(text.into())
    }

    /// The text, for the one place it is sent to the agent.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Its size in bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether it is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for IdentityBrief {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IdentityBrief(<{} bytes>)", self.0.len())
    }
}

impl fmt::Display for IdentityBrief {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<identity brief, {} bytes>", self.0.len())
    }
}

/// A command line as a debug print shows it: the program and the number of
/// arguments after it (`"grok" +3 args`), never the arguments, which may
/// carry the identity brief.
#[derive(Clone, Copy)]
pub struct ArgvSummary<'a>(pub &'a [String]);

impl fmt::Debug for ArgvSummary<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.split_first() {
            None => f.write_str("<empty>"),
            Some((program, rest)) => write!(f, "{program:?} +{} args", rest.len()),
        }
    }
}

/// An optional command line, summarised like [`ArgvSummary`].
#[derive(Clone, Copy)]
pub struct OptArgvSummary<'a>(pub Option<&'a [String]>);

impl fmt::Debug for OptArgvSummary<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            None => f.write_str("None"),
            Some(a) => write!(f, "Some({:?})", ArgvSummary(a)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_prints_its_size_never_its_text() {
        let b = IdentityBrief::new("address: sales-team");
        assert_eq!(format!("{b:?}"), "IdentityBrief(<19 bytes>)");
        assert_eq!(format!("{b}"), "<identity brief, 19 bytes>");
        assert_eq!(b.expose(), "address: sales-team");
        assert_eq!(serde_json::to_value(&b).unwrap(), serde_json::json!("address: sales-team"));
        let back: IdentityBrief = serde_json::from_str("\"x\"").unwrap();
        assert_eq!(back.expose(), "x");
    }

    #[test]
    fn a_command_line_prints_its_program_and_count() {
        let argv: Vec<String> = ["grok", "--rules", "secret words", "agent", "stdio"].map(String::from).to_vec();
        let s = format!("{:?}", ArgvSummary(&argv));
        assert_eq!(s, "\"grok\" +4 args");
        assert!(!s.contains("secret"));
        assert_eq!(format!("{:?}", ArgvSummary(&[])), "<empty>");
        assert_eq!(format!("{:?}", OptArgvSummary(None)), "None");
        assert_eq!(format!("{:?}", OptArgvSummary(Some(&argv))), "Some(\"grok\" +4 args)");
    }
}
