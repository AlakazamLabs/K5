//! `_retired_render` (`cli/src/agent-retire.sh`): what `msg` and `thread`
//! print when the daemon answers that the agent is retired
//! (`agent_retired`: since when, the note, who to ask instead), that a name
//! means more than one agent (`ambiguous_name`: the full addresses), or that
//! it means one agent on another server (`resolved_remote`: the address; the
//! caller sends there). Any other answer prints nothing.

use crate::out::json::{Text, Value};
use crate::out::py::{isprintable, str_of, truthy};
use k2_client::brand::CLI_NAME;

/// What the caller does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// The answer is none of these: go on.
    GoOn,
    /// Refused: exit 3.
    Refused,
    /// Send to this address on another server.
    Remote(String),
}

/// The answer's reason for a retired agent.
pub const REASON: &str = "agent_retired";

type Pairs = [(Text, Value)];

fn field<'a>(d: &'a Pairs, key: &str) -> Option<&'a Value> {
    crate::families::get(d, key).filter(|v| truthy(v))
}

fn object<'a>(d: &'a Pairs, key: &str) -> &'a Pairs {
    match crate::families::get(d, key) {
        Some(Value::Object(p)) => p,
        _ => &[],
    }
}

/// A value as one line of plain text: printable characters only, at most
/// 300 of them. Never markup or a link.
fn clean(v: Option<&Value>) -> String {
    v.map(str_of).unwrap_or_default().chars().filter(|c| isprintable(*c)).take(300).collect()
}

/// `YYYY-MM-DD` (UTC) of unix ms, or `earlier`.
fn day(at: Option<&Value>) -> String {
    at.and_then(|v| str_of(v).parse::<i64>().ok())
        .filter(|ms| *ms > 0)
        .and_then(|ms| crate::families::remote_session::civil(ms.div_euclid(1000)))
        .map(|s| s.chars().take(10).collect())
        .unwrap_or_else(|| "earlier".to_string())
}

/// The lines for stderr, and what the caller does next.
pub fn render(raw: &[u8]) -> (String, Next) {
    let Some(Value::Object(d)) = crate::families::msg::py::loads(raw) else {
        return (String::new(), Next::GoOn);
    };
    let err = object(&d, "error");
    let reason = field(&d, "reason").or_else(|| field(err, "code")).map(str_of).unwrap_or_default();
    match reason.as_str() {
        "resolved_remote" if field(&d, "addr").is_some() => {
            let addr = clean(field(&d, "addr"));
            (format!("\"{}\" -> {addr}\n", clean(field(&d, "name"))), Next::Remote(addr))
        }
        "ambiguous_name" => {
            let hint = clean(field(err, "hint").or_else(|| field(&d, "hint")));
            let mut out = if hint.is_empty() { "that name means more than one agent\n".to_string() } else { format!("{hint}\n") };
            if let Some(Value::Array(list)) = field(&d, "candidates") {
                for c in list {
                    out.push_str(&format!("  {}\n", clean(Some(c).filter(|v| truthy(v)))));
                }
            }
            out.push_str("Send to one of these full addresses.\n");
            (out, Next::Refused)
        }
        REASON => (retired(object(&d, "retired")), Next::Refused),
        _ => (String::new(), Next::GoOn),
    }
}

fn retired(r: &Pairs) -> String {
    let agent = field(r, "agent").map_or_else(|| "that agent".to_string(), |a| clean(Some(a)));
    let mut out = format!("{agent} no longer works here (retired {}).\n", day(crate::families::get(r, "at")));
    if let Some(note) = field(r, "note") {
        out.push_str(&format!("Note: {}\n", clean(Some(note))));
    }
    let successor = clean(field(r, "successor"));
    if !successor.is_empty() {
        if field(r, "successorConnected").is_some() {
            out.push_str(&format!("Successor: {successor} (you are connected: {CLI_NAME} msg {successor} \"...\")\n"));
        } else if let Some(ask) = field(r, "ask") {
            out.push_str(&format!("Successor: {successor} (not connected). To ask for a connection: {}\n", clean(Some(ask))));
        } else {
            out.push_str(&format!("Successor: {successor} (not connected). Ask your person to connect you ({CLI_NAME} tickets ask ...).\n"));
        }
        out.push_str("A successor is a suggestion: check a new address with your owner or coordinator before you send anything sensitive.\n");
    }
    if let Some(host) = field(r, "reportedBy") {
        out.push_str(&format!("reported by {}\n", clean(Some(host))));
    }
    out
}
