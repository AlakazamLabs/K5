//! `GET|POST /cli/mail/spam-filter` (0.47.7): the per-server "Self-learning
//! filter" switch.
//! The daemon owns it; the CLI (`hostmail spam filter`) and the
//! `mail.spam-filter` card only call it.
//!
//! - `GET` → the mode, whether a person chose it, what people have marked
//!   (counts only, never an address), and whether `on` is allowed.
//! - `POST {"mode": "off"|"learning"|"on"|"before"|"start-over"}` → records the
//!   choice and has [`super::self_learning`] put it on the mail server. `on`
//!   is refused until people have marked enough of both kinds; `before` goes
//!   back to how a server that had a trained filter ran; `start-over` drops
//!   what it learned by itself, and its model. That takes a restart of the
//!   mail server, so it needs `"yes": true`, is done while the caller waits,
//!   and says how long mail was away.
//!
//! Owner/admin only on both methods (`is_owner_level_mutation`), never the
//! "agents manage hosted mail" toggle: an agent is refused `owner_only`
//! and asks with the `mail.spam-filter` card. The rule checks (DKIM, SPF,
//! DMARC, lists, links) are never touched in any mode.

use serde_json::{json, Value};

use super::self_learning::{self as filter, FilterMode, Record, SampleCounts};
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

/// One line per mode, for the CLI and the card.
pub fn mode_words(mode: FilterMode) -> &'static str {
    match mode {
        FilterMode::Before => {
            "before: the mail server's own filter works as it did before these modes came; it can send a message to Junk on its own"
        }
        FilterMode::Off => "off: the self-learning filter neither learns nor scores; the rule checks still run",
        FilterMode::Learning => {
            "learning: it learns from what people mark (Junk / Not junk) and never moves mail; the rule checks decide"
        }
        FilterMode::On => {
            "on: its verdict counts, kept below this server's spam line so it never sends a message to Junk on its own; the rule checks still run"
        }
    }
}

/// What a start-over costs, said before it is done.
pub const START_OVER_COSTS: &str = "start-over restarts the mail server: mail can't be reached for some seconds";

/// What a start-over can't drop.
const START_OVER_KEEPS: &str = "What people marked stays, and with it what replies and saved contacts taught it before it learned from marks only: the mail server can't tell those apart";

/// The answer to a start-over that is done.
fn started_over(away: Option<std::time::Duration>) -> String {
    let restart = match away {
        Some(t) => format!("The mail server restarted for it: mail couldn't be reached for {:.1} seconds", t.as_secs_f64()),
        None => "The classifier is off, so the mail server didn't need to restart".to_string(),
    };
    format!("the self-learning filter started over: its model and the examples nobody marked are gone. {restart}. {START_OVER_KEEPS}")
}

/// The GET body (pure). `counts` is what the mail server holds (or why it
/// couldn't be counted).
pub fn status_json(r: &Record, counts: &Result<SampleCounts, String>) -> Value {
    let mode = filter::mode_of(r);
    let on = match counts {
        Ok(c) => filter::on_allowed(r, c),
        Err(e) => Err(format!("{} could not count the filter's examples: {e}", k2_core::brand::PRODUCT_NAME)),
    };
    json!({
        "ok": true,
        "mode": mode.as_str(),
        "chosen": r.mode.is_some(),
        "default": filter::DEFAULT_FILTER_MODE.as_str(),
        "canGoBack": r.kept,
        "words": mode_words(mode),
        "ruleChecks": "always on",
        // Still to be put on the mail server, all or in part.
        "unfinished": r.looked && r.unfinished(),
        // Set by hand on the mail server: left alone in every mode.
        "setByHand": r.theirs,
        "counts": counts.as_ref().ok(),
        "countsError": counts.as_ref().err(),
        "marksSince": r.marks_since,
        "floor": filter::MIN_SAMPLES,
        "maxRatio": filter::MAX_RATIO,
        "onAllowed": on.is_ok(),
        "onWhy": on.err(),
        "startingOver": r.start_over.is_some(),
        // The old model works on until the mail server restarts.
        "awaitsRestart": r.awaits_restart(),
    })
}

/// Record a change (pure). `Ok(changed)`.
pub fn plan_change(r: &mut Record, change: Change, counts: Option<&SampleCounts>) -> Result<bool, String> {
    match change {
        Change::Mode(mode) => filter::choose(r, mode, counts),
        Change::StartOver => {
            filter::start_over(r);
            Ok(true)
        }
    }
}

fn err(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    super::hosted::err_json(status, code, hint.into())
}

#[cfg(test)]
type TestCounts = Box<dyn Fn() -> Result<SampleCounts, String>>;
#[cfg(test)]
thread_local! {
    static TEST_COUNTS: std::cell::RefCell<Option<TestCounts>> = const { std::cell::RefCell::new(None) };
}

/// Tests: what the mail server's count answers on this thread (`None`:
/// "no mail server").
#[cfg(test)]
pub(crate) fn set_test_counts(c: Option<Result<SampleCounts, String>>) {
    set_test_count(c.map(|c| -> TestCounts { Box::new(move || c.clone()) }));
}
#[cfg(test)]
pub(crate) fn set_test_count(f: Option<TestCounts>) {
    TEST_COUNTS.with(|t| *t.borrow_mut() = f);
}

/// Count what the mail server behind `client` holds.
pub(crate) fn count(client: &super::jmap::StalwartClient, r: &Record) -> Result<SampleCounts, String> {
    let hold = filter::hold_ms(&client.spam_classifier_get()?)?;
    let samples = filter::FilterApi::samples(client).map_err(|e| e.to_string())?;
    filter::count_samples(&samples, hold, &filter::windows()?, r.marks_since)
}

fn live_counts(r: &Record) -> Result<SampleCounts, String> {
    #[cfg(test)]
    {
        let _ = r;
        TEST_COUNTS.with(|t| t.borrow().as_ref().map(|f| f())).unwrap_or_else(|| Err("tests: no mail server".into()))
    }
    #[cfg(not(test))]
    {
        let (client, _) = super::domains::engine_from_db()?;
        count(&client, r)
    }
}

#[cfg(test)]
type StartedOver = Result<Option<std::time::Duration>, String>;
#[cfg(test)]
thread_local! {
    static TEST_START_OVER: std::cell::RefCell<Option<StartedOver>> = const { std::cell::RefCell::new(None) };
}

/// Tests: how a start-over ends on this thread (`None`: really do it).
#[cfg(test)]
pub(crate) fn set_test_start_over(end: Option<StartedOver>) {
    TEST_START_OVER.with(|t| *t.borrow_mut() = end);
}

fn start_over_now() -> Result<Option<std::time::Duration>, String> {
    #[cfg(test)]
    if let Some(end) = TEST_START_OVER.with(|t| t.borrow().clone()) {
        return end;
    }
    filter::start_over_now()
}

fn no_mail() -> CliResponse {
    err("409 Conflict", "not_ready", concat!("this server has no hosted mail (", k2_core::cli_name!(), " hostmail enable)"))
}

/// `GET /cli/mail/spam-filter`.
pub fn handle_get(_params: &std::collections::HashMap<String, String>) -> CliResponse {
    if super::supervisor::current_status().is_none() {
        return no_mail();
    }
    match filter::load() {
        Ok(r) => CliResponse::ok_json(status_json(&r, &live_counts(&r)).to_string()),
        Err(e) => err("500 Internal Server Error", "state", e),
    }
}

/// Apply one change as `actor` (the login, or the card's answerer): alone at
/// the mail server, record it, then have it put there.
pub(crate) fn apply_change(change: Change, actor: &str) -> CliResponse {
    if super::supervisor::current_status().is_none() {
        return no_mail();
    }
    if !filter::confirmed() {
        return err(
            "409 Conflict",
            "update_not_confirmed",
            "this server was just updated, and the version before it could still come back by itself; try again in five minutes",
        );
    }
    // Let go on every way out, a panic too.
    let Some(busy) = filter::busy() else {
        return err(
            "409 Conflict",
            "busy",
            "an enable, upgrade or settings pass holds the mail server; try again in a minute",
        );
    };
    let mut r = match filter::load() {
        Ok(r) => r,
        Err(e) => return err("500 Internal Server Error", "state", e),
    };
    let counts = match change {
        Change::Mode(FilterMode::On) => match live_counts(&r) {
            Ok(c) => Some(c),
            Err(e) => return err("409 Conflict", "not_counted", format!("{} could not count the filter's examples, so it can't turn it on yet: {e}", k2_core::brand::PRODUCT_NAME)),
        },
        _ => None,
    };
    let changed = match plan_change(&mut r, change, counts.as_ref()) {
        Ok(c) => c,
        Err(e) => return err("409 Conflict", if change == Change::Mode(FilterMode::Before) { "nothing_before" } else { "not_enough_marks" }, e),
    };
    if changed {
        if let Err(e) = filter::save(&r) {
            return err("500 Internal Server Error", "state", e);
        }
        crate::email_notify::audit_line("mail-spam-filter", actor, change.as_str());
    }
    drop(busy);
    let mode = filter::mode_of(&r);
    if change == Change::StartOver {
        // Here and now, as it is the only thing that restarts the mail server.
        return match start_over_now() {
            Ok(away) => {
                let ms = away.map(|t| t.as_millis() as u64);
                CliResponse::ok_json(json!({ "ok": true, "mode": mode.as_str(), "changed": true, "awayMs": ms, "hint": started_over(away) }).to_string())
            }
            Err(e) => {
                filter::spawn("a start-over");
                err("502 Bad Gateway", "not_finished", format!("the start-over isn't finished: {e}. What is done stays done; the mail server won't be restarted without you, so run it again"))
            }
        };
    }
    if changed || r.unfinished() {
        filter::spawn("a person's change");
    }
    let hint = if changed {
        format!("{}. {} applies it to the mail server within a minute (no restart)", mode_words(mode), k2_core::brand::PRODUCT_NAME)
    } else {
        format!("already {}; nothing changed", mode.as_str())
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
        return err("400 Bad Request", "usage", "send {\"mode\": \"off\"|\"learning\"|\"on\"|\"before\"|\"start-over\"} (start-over with \"yes\": true)");
    };
    match parse_change(word) {
        Ok(Change::StartOver) if v.get("yes") != Some(&Value::Bool(true)) => {
            err("409 Conflict", "restart_needs_yes", format!("{START_OVER_COSTS}. Run it again with --yes"))
        }
        Ok(c) => {
            // The login that asked; the owner token's own calls have none.
            let actor = super::mailbox_guard::viewer_info().map_or_else(|| "owner".into(), |v| v.actor);
            apply_change(c, &actor)
        }
        Err(e) => err("400 Bad Request", "usage", e),
    }
}

#[cfg(test)]
#[path = "spam_filter_tests.rs"]
mod tests;
