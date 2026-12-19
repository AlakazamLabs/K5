//! `GET|POST /cli/mail/spam-filter` (0.47.1): the per-server
//! "Self-learning filter" switch. The daemon owns it; the CLI (`k2 hostmail spam
//! filter`), Settings and the `mail.spam-filter` card only call it.
//!
//! - `GET` → the mode, whether a person chose it, what people have marked
//!   (counts only, never an address), and whether `on` is allowed.
//! - `POST {"mode": "off"|"learning"|"on"|"before"|"start-over"}` → records the
//!   choice in `mail_server.outbound_json` and runs the defaults reconcile,
//!   which applies it to Stalwart (one settings reload, no restart). `on`
//!   is refused until people have marked enough of both kinds
//!   ([`defaults::on_allowed`]); `before` goes back to how a server that
//!   had a trained filter ran; `start-over` owes one model reset.
//!
//! Owner/admin only on both methods (`is_owner_level_mutation`), never the
//! "agents manage hosted mail" toggle: an agent is refused `owner_only`
//! and asks with the `mail.spam-filter` card. The rule checks (DKIM, SPF,
//! DMARC, lists, links) are never touched in any mode.

use serde_json::{json, Value};

use super::defaults::{self, FilterMode, Markers, SampleCounts};
use crate::cli_response::CliResponse;

pub const ROUTE: &str = "/cli/mail/spam-filter";

/// What a POST asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Mode(FilterMode),
    StartOver,
}

impl Change {
    pub fn as_str(self) -> &'static str {
        match self {
            Change::Mode(m) => m.as_str(),
            Change::StartOver => "start-over",
        }
    }
}

/// `"off"` | `"learning"` | `"on"` | `"before"` | `"start-over"` (pure).
pub fn parse_change(word: &str) -> Result<Change, String> {
    match word.trim().to_ascii_lowercase().as_str() {
        "start-over" => Ok(Change::StartOver),
        w => FilterMode::parse(w)
            .map(Change::Mode)
            .ok_or_else(|| format!("mode must be off, learning, on, before or start-over, not '{}'", word.trim())),
    }
}

/// One line per mode, for the CLI and Settings.
pub fn mode_words(mode: FilterMode) -> &'static str {
    match mode {
        FilterMode::Before => {
            "before: the mail server's own filter works as it did before these modes came; it can send a message to Junk on its own"
        }
        FilterMode::Off => "off: the self-learning filter neither learns nor scores; the rule checks still run",
        FilterMode::Learning => {
            "learning: it learns from what people mark (Junk / Not junk, replies, contacts) and never moves mail; the rule checks decide"
        }
        FilterMode::On => {
            "on: its verdict counts, capped so it never sends a message to Junk on its own; the rule checks still run"
        }
    }
}

/// The GET body (pure). `counts` is what Stalwart holds (or why K2
/// couldn't count it).
pub fn status_json(m: &Markers, counts: &Result<SampleCounts, String>) -> Value {
    let mark = m.spam_classifier.as_ref();
    let mode = defaults::effective_mode(mark);
    let on = match counts {
        Ok(c) => defaults::on_allowed(c),
        Err(e) => Err(format!("{} could not count the filter's examples: {e}", k2_core::brand::PRODUCT_NAME)),
    };
    json!({
        "ok": true,
        "mode": mode.as_str(),
        "chosen": mark.and_then(|c| c.mode).is_some(),
        "default": defaults::DEFAULT_FILTER_MODE.as_str(),
        "canGoBack": mark.is_some_and(|c| c.kept),
        "words": mode_words(mode),
        "ruleChecks": "always on",
        "counts": counts.as_ref().ok(),
        "countsError": counts.as_ref().err(),
        "floor": defaults::CLASSIFIER_MIN_SAMPLES,
        "maxRatio": defaults::CLASSIFIER_MAX_RATIO,
        "onAllowed": on.is_ok(),
        "onWhy": on.err(),
        "resetTask": mark.and_then(|c| c.reset_task.clone()),
        "resetDue": mark.is_some_and(|c| c.reset_due),
    })
}

/// Record a change in the markers (pure): `on` needs `counts` that pass
/// [`defaults::on_allowed`]. `Ok(changed)`.
pub fn plan_change(m: &mut Markers, change: Change, counts: Option<&SampleCounts>, now: i64) -> Result<bool, String> {
    match change {
        Change::Mode(mode) => defaults::choose_mode(m, mode, counts, now),
        Change::StartOver => {
            defaults::start_over(m, now);
            Ok(true)
        }
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn err(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    super::hosted::err_json(status, code, hint.into())
}

#[cfg(test)]
thread_local! {
    static TEST_COUNTS: std::cell::RefCell<Option<Result<SampleCounts, String>>> = const { std::cell::RefCell::new(None) };
}

/// Tests: what Stalwart's sample count answers on this thread (`None`:
/// "no mail server").
#[cfg(test)]
pub(crate) fn set_test_counts(c: Option<Result<SampleCounts, String>>) {
    TEST_COUNTS.with(|t| *t.borrow_mut() = c);
}

/// What people have marked, read from Stalwart (import-trained samples
/// apart, [`defaults::count_samples`]).
fn live_counts(m: &Markers) -> Result<SampleCounts, String> {
    #[cfg(test)]
    {
        let _ = m;
        TEST_COUNTS.with(|t| t.borrow().clone()).unwrap_or_else(|| Err("tests: no mail server".into()))
    }
    #[cfg(not(test))]
    {
        let (client, _) = super::domains::engine_from_db()?;
        let hold = defaults::hold_ms(&client.spam_classifier_get()?)?;
        client.spam_sample_counts(&defaults::CountCtx { hold_ms: hold, windows: &m.spam_import_windows })
    }
}

/// `GET /cli/mail/spam-filter`.
pub fn handle_get(_params: &std::collections::HashMap<String, String>) -> CliResponse {
    if super::supervisor::current_status().is_none() {
        return err("409 Conflict", "not_ready", concat!("this server has no hosted mail (", k2_core::cli_name!(), " hostmail enable)"));
    }
    let m = match defaults::load_markers() {
        Ok(m) => m,
        Err(e) => return err("500 Internal Server Error", "state", e),
    };
    CliResponse::ok_json(status_json(&m, &live_counts(&m)).to_string())
}

/// Apply one change as `actor` (the route, or the card's answerer): under
/// the mail server's lock, record it, then let the reconcile apply it.
pub(crate) fn apply_change(change: Change, actor: &str) -> CliResponse {
    if super::supervisor::current_status().is_none() {
        return err("409 Conflict", "not_ready", concat!("this server has no hosted mail (", k2_core::cli_name!(), " hostmail enable)"));
    }
    if !super::supervisor::try_begin_enable() {
        return err(
            "409 Conflict",
            "busy",
            "an enable, upgrade or settings pass holds the mail server; try again in a minute",
        );
    }
    let result = (|| -> Result<(bool, Markers), CliResponse> {
        let mut m = defaults::load_markers().map_err(|e| err("500 Internal Server Error", "state", e))?;
        let counts = match change {
            Change::Mode(FilterMode::On) => Some(live_counts(&m)),
            _ => None,
        };
        let counts = match counts {
            Some(Ok(c)) => Some(c),
            Some(Err(e)) => return Err(err("409 Conflict", "not_counted", format!("{} could not count the filter's examples, so it can't turn it on yet: {e}", k2_core::brand::PRODUCT_NAME))),
            None => None,
        };
        let changed = plan_change(&mut m, change, counts.as_ref(), now_secs())
            .map_err(|e| {
                let code = if change == Change::Mode(FilterMode::Before) { "nothing_before" } else { "not_enough_marks" };
                err("409 Conflict", code, e)
            })?;
        if changed {
            defaults::save_markers(&m).map_err(|e| err("500 Internal Server Error", "state", e))?;
        }
        Ok((changed, m))
    })();
    super::supervisor::end_enable();
    let (changed, m) = match result {
        Ok(r) => r,
        Err(r) => return r,
    };
    if changed {
        crate::email_notify::audit_line("mail-spam-filter", actor, change.as_str());
        defaults::spawn_after("spam-filter");
    }
    let mode = defaults::effective_mode(m.spam_classifier.as_ref());
    let hint = match (change, changed) {
        (Change::StartOver, _) => {
            format!("the self-learning filter starts over: {} drops its trained model within a minute (what people marked stays)", k2_core::brand::PRODUCT_NAME)
        }
        (Change::Mode(_), false) => format!("already {}; nothing changed", mode.as_str()),
        (Change::Mode(_), true) => format!("{}. {} applies it to the mail server within a minute (no restart)", mode_words(mode), k2_core::brand::PRODUCT_NAME),
    };
    CliResponse::ok_json(json!({ "ok": true, "mode": mode.as_str(), "changed": changed, "hint": hint }).to_string())
}

/// `POST /cli/mail/spam-filter` `{mode}`.
pub fn handle_post(body: &[u8]) -> CliResponse {
    let v: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("invalid JSON body: {e}")),
    };
    let Some(word) = v.get("mode").and_then(Value::as_str) else {
        return err("400 Bad Request", "usage", "send {\"mode\": \"off\"|\"learning\"|\"on\"|\"before\"|\"start-over\"}");
    };
    match parse_change(word) {
        Ok(c) => apply_change(c, "owner"),
        Err(e) => err("400 Bad Request", "usage", e),
    }
}

#[cfg(test)]
#[path = "spam_filter_tests.rs"]
mod tests;
