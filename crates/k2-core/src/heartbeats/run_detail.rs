//! The values a run log row's words need (S5a: the agent pane's outcomes),
//! in one place for the writer and the reader.
//!
//! `heartbeat_fires` has no structured column, and adding one needs a
//! migration, so the values ride the row's reason as fixed clauses. This
//! module is the only one that writes those clauses ([`coalesced_reason`],
//! [`unrecorded_reason`]) and the only one that reads them back
//! ([`parse`]): the fires list hands the renderer a structured `detail`
//! object, never the prose to parse. A clause that is missing or malformed
//! reads as no value, and the renderer says its words without one.
//!
//! - **Coalesced:** `coalesced: the hold outlasted the interval (held since
//!   <lease start>; its <slot> time passed; restarts from <now>)`, each an
//!   RFC 3339 time: "It waited <12 min> for the agent, and its <9:00> time
//!   passed meanwhile, so that one was skipped. The schedule restarts from
//!   <9:07>."
//! - **Unrecorded** (`error`, no stamp won): the fire's own words, then
//!   `…, so no run is recorded for this wake`, then `; <n> mail notice(s)
//!   stay pending` when a mail digest's notices stay for the next fire.
//! - **The agent pane didn't take it** (`pane_failed`, or a counted
//!   `error` that starts with [`PANE_FAILED_LEAD`]): the worker's words,
//!   then `; pane failure: <kind>` ([`PaneFailure`]), so the run's words
//!   never come from reading the vendor's or the daemon's prose.

use serde::Serialize;

/// The coalesced row's reason, before its values.
pub const COALESCED_REASON: &str = "coalesced: the hold outlasted the interval";

/// The words that mark an unrecorded fire's `error` row.
pub const UNRECORDED_MARK: &str = "so no run is recorded for this wake";

/// The lead of a counted failure of a wake the agent pane held.
pub const PANE_FAILED_LEAD: &str = "the agent pane did not take the wake prompt";

/// The clause that names a pane failure's kind.
pub const PANE_FAILURE_MARK: &str = "; pane failure: ";

/// Why the agent pane didn't take a held wake, as far as its run's words
/// need: the next step differs for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneFailure {
    /// The pane refused it while the vendor's login command had the PTY.
    SignIn,
    /// The pane never started (its spawn failed, or it was too old).
    NotStarted,
    /// The pane ended before the agent took it.
    Closed,
    /// Anything else (a takeover, a withdraw, a refusal).
    Other,
}

impl PaneFailure {
    pub fn as_str(self) -> &'static str {
        match self {
            PaneFailure::SignIn => "sign_in",
            PaneFailure::NotStarted => "not_started",
            PaneFailure::Closed => "closed",
            PaneFailure::Other => "other",
        }
    }

    fn of(s: &str) -> Option<PaneFailure> {
        [PaneFailure::SignIn, PaneFailure::NotStarted, PaneFailure::Closed, PaneFailure::Other].into_iter().find(|k| k.as_str() == s)
    }
}

/// A run row's values, as the fires list sends them (`detail`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDetail {
    /// Coalesced: when the agent pane began holding the wake (RFC 3339).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_since: Option<String>,
    /// Coalesced: the time that passed meanwhile and was skipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    /// Coalesced: when the schedule restarts from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restarts_at: Option<String>,
    /// Unrecorded: the mail notices that stay pending (0 when none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_notices: Option<u64>,
    /// The row is an unrecorded fire.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unrecorded: bool,
    /// The agent pane didn't take it: why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane_failure: Option<PaneFailure>,
}

/// A pane failure's reason: the worker's words, then its kind.
pub fn pane_failed_reason(words: &str, kind: PaneFailure) -> String {
    format!("{words}{PANE_FAILURE_MARK}{}", kind.as_str())
}

/// The coalesced row's reason. `slot` is `None` when the schedule gives no
/// next time (the clause then says `unknown`, read back as no value).
pub fn coalesced_reason(held_since: &str, slot: Option<&str>, restarts_at: &str) -> String {
    format!("{COALESCED_REASON} (held since {held_since}; its {} time passed; restarts from {restarts_at})", slot.unwrap_or("unknown"))
}

/// The unrecorded fire's reason: the fire's own words, why no run is
/// recorded, and how many mail notices stay pending when there are any.
pub fn unrecorded_reason(base_reason: &str, mail: usize) -> String {
    let mut out = format!("{base_reason}; its lease was released or taken before it could be stamped, {UNRECORDED_MARK}");
    if mail > 0 {
        out.push_str(&format!("; {mail} mail {} stay pending", if mail == 1 { "notice" } else { "notices" }));
    }
    out
}

fn rfc3339(s: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|_| s.to_owned())
}

/// The values in a run row's reason, or `None` for a row that carries none.
pub fn parse(decision: &str, reason: Option<&str>) -> Option<RunDetail> {
    let reason = reason?;
    if decision == "coalesced" {
        let inner = reason.strip_prefix(COALESCED_REASON)?.trim().strip_prefix('(')?.strip_suffix(')')?;
        let mut d = RunDetail::default();
        for part in inner.split("; ") {
            if let Some(v) = part.strip_prefix("held since ") {
                d.held_since = rfc3339(v);
            } else if let Some(v) = part.strip_prefix("its ").and_then(|p| p.strip_suffix(" time passed")) {
                d.slot = rfc3339(v);
            } else if let Some(v) = part.strip_prefix("restarts from ") {
                d.restarts_at = rfc3339(v);
            }
        }
        return Some(d);
    }
    if decision == "pane_failed" || (decision == "error" && reason.starts_with(PANE_FAILED_LEAD)) {
        let kind = reason.rsplit_once(PANE_FAILURE_MARK).and_then(|(_, k)| PaneFailure::of(k.trim()));
        return kind.map(|k| RunDetail { pane_failure: Some(k), ..RunDetail::default() });
    }
    if decision == "error" && reason.contains(UNRECORDED_MARK) {
        let after = reason.split(UNRECORDED_MARK).nth(1).unwrap_or("");
        let pending = after
            .strip_prefix("; ")
            .and_then(|p| p.split(' ').next())
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|_| after.contains(" mail notice"))
            .unwrap_or(0);
        return Some(RunDetail { pending_notices: Some(pending), unrecorded: true, ..RunDetail::default() });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer and the reader agree: every clause written reads back as
    /// its value; a missing or malformed one reads as no value.
    #[test]
    fn the_clauses_round_trip() {
        let (held, slot, now) = ("2026-11-26T08:55:00+00:00", "2026-11-26T09:00:00+00:00", "2026-11-26T09:07:00+00:00");
        let d = parse("coalesced", Some(&coalesced_reason(held, Some(slot), now))).expect("a detail");
        assert_eq!((d.held_since.as_deref(), d.slot.as_deref(), d.restarts_at.as_deref()), (Some(held), Some(slot), Some(now)));
        let none = parse("coalesced", Some(&coalesced_reason(held, None, now))).expect("a detail");
        assert_eq!((none.slot, none.held_since.as_deref()), (None, Some(held)), "no next time: no slot");
        assert_eq!(parse("coalesced", Some(COALESCED_REASON)), None, "an older row: no values");
        let bad = parse("coalesced", Some(&format!("{COALESCED_REASON} (held since yesterday; its 9 time passed; restarts from now)"))).expect("a detail");
        assert_eq!(bad, RunDetail::default(), "malformed times are no values");
        for (mail, want) in [(0, 0), (1, 1), (3, 3)] {
            let r = unrecorded_reason("smart_launch: delivered", mail);
            assert_eq!(parse("error", Some(&r)), Some(RunDetail { pending_notices: Some(want), unrecorded: true, ..RunDetail::default() }), "{r}");
        }
        assert_eq!(unrecorded_reason("x", 1), format!("{}; 1 mail notice stay pending", unrecorded_reason("x", 0)));
        assert_eq!(parse("error", Some("WAKEUP.md not found")), None, "another error");
        assert_eq!(parse("fired", Some(&unrecorded_reason("x", 2))), None, "only an error row is unrecorded");
        assert_eq!(parse("coalesced", None), None);
        for k in [PaneFailure::SignIn, PaneFailure::NotStarted, PaneFailure::Closed, PaneFailure::Other] {
            let words = "The agent's pane ended (could not tell it from a sign-in; closed)";
            let held = parse("pane_failed", Some(&pane_failed_reason(words, k))).expect("a detail");
            assert_eq!(held.pane_failure, Some(k), "the clause decides, never the words");
            let counted = parse("error", Some(&format!("{PANE_FAILED_LEAD}: {}", pane_failed_reason(words, k)))).expect("a detail");
            assert_eq!(counted.pane_failure, Some(k));
        }
        assert_eq!(parse("pane_failed", Some("an older row, signing in")), None, "no clause: no kind");
        assert_eq!(parse("pane_failed", Some(&format!("x{PANE_FAILURE_MARK}bogus"))), None, "an unknown kind: no value");
        let j = serde_json::to_value(parse("pane_failed", Some(&pane_failed_reason("x", PaneFailure::SignIn))).unwrap()).unwrap();
        assert_eq!(j, serde_json::json!({"paneFailure": "sign_in"}));
        let j = serde_json::to_value(parse("coalesced", Some(&coalesced_reason(held, Some(slot), now))).unwrap()).unwrap();
        assert_eq!(j, serde_json::json!({"heldSince": held, "slot": slot, "restartsAt": now}));
    }
}
