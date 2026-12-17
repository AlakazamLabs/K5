//! One source-neutral report for turn states. A session whose turns are
//! reported by their own source (an agent pane, `crate::pane_activity`, or
//! one that declares itself) reports each one here, in words that belong to
//! no protocol: the activity row's [`ProtocolSignal`], the Thread strip's
//! [`Step`] and a turn's [`TurnUsage`].
//!
//! - **Registration decides the row, once.** Which evidence a row listens
//!   to is fixed when it registers ([`source_at_register`], read by
//!   `activity_store::register`): an agent pane session (from the store) or
//!   a session that [`declare`]d its own turn source beforehand gets a row
//!   that reports its own turns (a protocol row: hooks, transcript, title,
//!   keys and screen muted). Anything else, a custom model with no turn
//!   source among them, keeps the plain row.
//! - **Silence.** Such a row decays to `unverifiable` (`stale_no_evidence`)
//!   at the silence window after its last report, counted from its
//!   registration before any: a source that goes quiet in a turn never
//!   leaves the row on `working`.
//! - **One report, in order:** the row, then the strip, then usage.
//! - **The report owns the binding and the hold**, for every source: a turn
//!   binds its Thread line by the delivery id its [`Step::TurnStarted`]
//!   carries (or that a [`delivery`] took it into), and nothing else binds
//!   it. A live step shows only on the Thread its own turn belongs to; a
//!   turn no Thread line started (a heartbeat, the owner's own prompt,
//!   another Thread's line) shows on no other Thread and holds every other
//!   Thread's guests; unknown is hidden.
//! - **Delivery outcomes** come in through [`delivery`]: the source took
//!   a line into a turn (a steer names the turn already running), or the
//!   line was not taken, or was typed into the raw CLI.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use k2_core::activity::protocol::ProtocolSignal;
use k2_core::activity::Evidence;
use k2_core::log_debug;

#[cfg(test)]
mod tests;

/// Who reports a session's turns, decided once at registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnSource {
    /// An agent pane session: decided from the pane store at registration.
    Pane,
    /// A session that declared its own turn source before it registered.
    Declared,
}

fn declared() -> &'static Mutex<HashSet<String>> {
    static IDS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    IDS.get_or_init(Default::default)
}

/// Declare, before `session_id` registers, that its turns are reported by
/// its own source through [`report`]. `false` (and nothing changes) when
/// its row already exists: a row's evidence is decided once, at
/// registration.
pub fn declare(session_id: &str) -> bool {
    if crate::activity_store::with_row(session_id, |_| ()).is_some() {
        log_debug!("[turn-activity] session={session_id}: a turn source declared after registration is ignored");
        return false;
    }
    declared().lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_owned());
    true
}

/// The turn source of a session registering now (taking any declaration
/// made for it): [`TurnSource::Pane`] for a live agent pane session in the
/// store, else [`TurnSource::Declared`] if one was declared, else `None`
/// (a plain row).
pub fn source_at_register(session_id: &str) -> Option<TurnSource> {
    let was_declared = declared().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    if crate::activity_store::is_pane_session_in_store(session_id) {
        Some(TurnSource::Pane)
    } else if was_declared {
        Some(TurnSource::Declared)
    } else {
        None
    }
}

/// What the Thread strip reads from one report (`thread_activity`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<'a> {
    /// A turn started; `delivery_id` is the id of the message that caused
    /// it, which binds its Thread turn.
    TurnStarted { turn_id: &'a str, delivery_id: Option<&'a str> },
    /// A turn ended; with the message's id when it carried one.
    TurnEnded { turn_id: &'a str, delivery_id: Option<&'a str> },
    /// A tool call in turn `turn_id`: its line already in the hook path's
    /// words and redaction, never its output.
    Tool { id: &'a str, turn_id: &'a str, line: String, in_progress: bool },
    /// Reasoning in progress.
    Thinking,
    /// A step finished: an answer, or reasoning done.
    Said,
    /// Any other item in a turn: nothing to draw, the strip looks again.
    Item,
    /// The source can't report its open turn (a hand-over to a new run,
    /// lost events): that turn is over, its end unknown.
    Lost,
    /// Nothing for the strip.
    Nothing,
}

/// What became of one delivery to a session that reports its own turns
/// ([`delivery`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery<'a> {
    /// The source took it into turn `turn_id` (a steer names the turn
    /// already running), when it said which.
    Took { turn_id: Option<&'a str> },
    /// Not taken: withdrawn, replaced, handed over, swept, the session
    /// ended, refused.
    NotTaken,
    /// Typed into the raw CLI instead: no turn will carry its id.
    Typed,
}

/// A turn's token usage, as the source counts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
}

/// One report at the daemon's `now`: the row takes `signal`, the strip
/// `step`, and a turn's end with `usage` lands one ledger row.
pub fn report(session_id: &str, signal: ProtocolSignal<'_>, step: &Step<'_>, usage: Option<TurnUsage>, now: i64) {
    if matches!(signal, ProtocolSignal::TurnStarted { .. }) {
        // The setting is read again once a turn, so a changed window
        // reaches a running session.
        crate::activity_store::set_silence_window(session_id, k2_core::app_settings::load().pane_silence_window_ms());
    }
    let ended = match signal {
        ProtocolSignal::TurnEnded { turn_id, .. } => Some(turn_id),
        _ => None,
    };
    crate::activity_store::apply_at(session_id, Evidence::Protocol(signal), now);
    crate::thread_activity::on_step(session_id, step, now);
    if let (Some(turn_id), Some(u)) = (ended, usage) {
        record_usage(session_id, turn_id, &u, now);
    }
}

/// What became of delivery `delivery_id` to `session_id`, at the daemon's
/// `now`: the Thread line it carries binds the turn it went into, or ends
/// when it was not taken (or typed). Never touches the row.
pub fn delivery(session_id: &str, delivery_id: &str, what: Delivery<'_>, now: i64) {
    crate::thread_activity::delivery(session_id, delivery_id, &what, now);
}

/// Usage per turn: one ledger row, for a session the ledger can name
/// (an agent pane's), skipped for a harness the scan reads. Never fails
/// the report.
fn record_usage(session_id: &str, turn_id: &str, u: &TurnUsage, now: i64) {
    let (harness, vendor, model) = {
        let Some(db) = k2_core::db::try_shared() else {
            log_debug!("[pane-activity] session={session_id}: usage for turn {turn_id} not recorded: the store is busy");
            return;
        };
        let conn = db.lock();
        match k2_core::pane::sessions::get(&conn, session_id).ok().flatten() {
            Some(r) => {
                let model = r.launch_spec().and_then(Result::ok).and_then(|s| s.model);
                (r.harness.unwrap_or_default(), r.vendor_session_id.unwrap_or_default(), model.unwrap_or_default())
            }
            None => return,
        }
    };
    let workspace = crate::activity_store::with_row(session_id, |r| r.facts.workspace_path.clone()).flatten().unwrap_or_default();
    let usage = k2_core::token_usage::PaneTurnUsage {
        workspace,
        harness,
        model,
        k2_session: session_id.to_string(),
        vendor_session: vendor,
        turn_id: turn_id.to_string(),
        input: u.input,
        output: u.output,
        cache_read: u.cache_read,
        cache_write: u.cache_write,
        reasoning: u.reasoning,
        at_ms: now,
    };
    match k2_core::token_usage::record_pane_turn_host(&usage) {
        Ok(true) => log_debug!("[pane-activity] session={session_id}: usage for turn {turn_id} recorded"),
        Ok(false) => {}
        Err(e) => log_debug!("[pane-activity] session={session_id}: usage for turn {turn_id} not recorded: {e}"),
    }
}
