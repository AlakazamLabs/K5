//! The terminal says when a prompt is over (0.47.7).
//!
//! Claude Code's hooks say when it asks, never when a person answers: the
//! next one comes when the approved command has ended. So while a session's
//! activity row waits on a person, its screen is looked at as often as for
//! the messages held at that prompt, by the same reading
//! ([`crate::prompt_gate::shows`]), and the row is told ([`Evidence::Prompt`]).
//! The row is the one truth: the list's triangle and the Thread's strip draw
//! it, and it lets go when the held messages go in.
//!
//! - Every way to an end of a wait takes [`CLEAR_FOR`] without a prompt on
//!   the screen: a CLI with several requests closes one and opens the next.
//! - A prompt counts on the second look that shows it: one caught half drawn
//!   is another one.
//! - The row is told once. While nothing changes it hears the same only
//!   every [`REFRESH_MS`], so a prompt that stands there costs a look at the
//!   screen and nothing else.
//!
//! Whoever asked can also move on ([`moved_on`]). On a screen K2 can't read
//! only the lead's own post or a message it takes says so: the calls of one
//! step start one after the other, with a prompt open.
//!
//! The thread runs only while some row has something to look for.

use std::collections::HashMap;

use parking_lot::Mutex;

use k2_core::activity::{Evidence, Row};
use k2_core::agent_hooks::envelope::HookEnvelope;
use k2_core::log_debug;
use k2_core::session::SessionId;

use crate::activity_store;
use crate::held_messages::{CLEAR_FOR, TICK};
use crate::prompt_gate::{shows, Shows, ROW_GRACE_MS};

/// A prompt seen on one look and the next.
const SECOND_LOOK_MS: i64 = TICK.as_millis() as i64 / 2;

const CLEAR_FOR_MS: i64 = CLEAR_FOR.as_millis() as i64;

/// How often a row hears again what hasn't changed: well inside the half
/// hour after which a wait counts as unconfirmed.
const REFRESH_MS: i64 = 60_000;

static RUNNING: Mutex<bool> = Mutex::new(false);

/// Whoever asked went on with something else, until the screen agrees.
static MOVES: Mutex<Vec<Move>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Move {
    session: String,
    who: Option<String>,
    /// It counts also on a screen that can't be read.
    proof: bool,
    at: i64,
}

/// What a session's screen has shown, and what its row was told.
struct Seen {
    shows: Shows,
    since: i64,
    /// Since when no prompt is on it.
    clear_since: Option<i64>,
    told: Option<(Shows, (usize, i64), i64)>,
}

#[derive(Default)]
pub(crate) struct Looks(HashMap<String, Seen>);

impl Looks {
    /// One look: what to tell the row, once the screen has said it for long
    /// enough. `mark` ([`Row::watch_mark`]): another request hears it anew.
    pub(crate) fn look(&mut self, session: &str, shows: Shows, mark: (usize, i64), now: i64) -> Option<Evidence<'static>> {
        let seen = self.0.entry(session.to_string()).or_insert(Seen { shows, since: now, clear_since: None, told: None });
        if seen.shows != shows {
            (seen.shows, seen.since) = (shows, now);
        }
        let prompt = matches!(shows, Shows::Prompt(_));
        seen.clear_since = if prompt { None } else { seen.clear_since.or(Some(now)) };
        let stood = now - seen.since;
        let says = match shows {
            Shows::Prompt(key) if stood >= SECOND_LOOK_MS => Evidence::Prompt(Some(key)),
            Shows::Nothing if stood >= CLEAR_FOR_MS => Evidence::Prompt(None),
            _ => return None,
        };
        if seen.told.is_some_and(|(s, m, at)| s == shows && m == mark && now - at < REFRESH_MS) {
            return None;
        }
        seen.told = Some((shows, mark, now));
        Some(says)
    }

    /// Whoever went on, once no prompt was on the screen for long enough
    /// since. A prompt that is there says nobody did.
    pub(crate) fn moves(&self, moves: &mut Vec<Move>, now: i64) -> Vec<Move> {
        let mut over = Vec::new();
        moves.retain(|m| {
            let Some(seen) = self.0.get(&m.session) else { return false };
            let Some(clear) = seen.clear_since else { return false };
            if now - clear.max(m.at) < CLEAR_FOR_MS {
                return true;
            }
            if m.proof || seen.shows == Shows::Nothing {
                over.push(m.clone());
            }
            false
        });
        over
    }
}

/// A row may have something to look for: start looking, if nobody does.
/// Never called with the activity store locked.
pub(crate) fn start() {
    let mut running = RUNNING.lock();
    if *running {
        return;
    }
    match std::thread::Builder::new().name("prompt-watch".into()).spawn(run) {
        Ok(_) => *running = true,
        Err(e) => log_debug!("[prompt-watch] did not start: {e}"),
    }
}

fn run() {
    let mut looks = Looks::default();
    loop {
        std::thread::sleep(TICK);
        let sessions = activity_store::to_watch();
        if sessions.is_empty() {
            let mut running = RUNNING.lock();
            if activity_store::to_watch().is_empty() {
                *running = false;
                MOVES.lock().clear();
                return;
            }
            continue;
        }
        looks.0.retain(|s, _| sessions.iter().any(|(w, _)| w == s));
        for (s, mark) in &sessions {
            let Some(shown) = shown_by(s) else { continue };
            if let Some(says) = looks.look(s, shown, *mark, now_ms()) {
                activity_store::apply(s, says);
            }
        }
        let moved = looks.moves(&mut MOVES.lock(), now_ms());
        for m in moved {
            activity_store::apply(&m.session, Evidence::MovedOn(m.who.as_deref()));
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn shown_by(session: &str) -> Option<Shows> {
    let live = crate::session_lookup::lookup_by_session_id(&SessionId::parse(session)?)?;
    live.is_child_alive().then(|| shows(&live))
}

/// The lead or a subagent that waits starts another call than the one it
/// asked about. Called after the row took the event.
pub(crate) fn on_call(env: &HookEnvelope) {
    if env.from_descendant || env.event != "PreToolUse" {
        return;
    }
    let who = env.agent_id.as_deref();
    let other = |row: &Row| row.asked(who).is_some_and(|(_, calls)| !calls.iter().any(|c| Some(*c) == env.tool_use_id.as_deref()));
    if activity_store::with_row(&env.pane, other).unwrap_or(false) {
        moved_on(&env.pane, who, false);
    }
}

/// The lead of `session` (`None`) or a subagent of it went on with something
/// else, so its own prompt is over, if the screen shows none for as long as
/// any wait needs to end. `proof`: also where the screen can't be read.
pub(crate) fn moved_on(session: &str, who: Option<&str>, proof: bool) {
    let Some(since) = activity_store::with_row(session, |row| row.asked(who).map(|(at, _)| at)).flatten() else { return };
    let at = now_ms();
    // The request's own hook comes before its prompt is drawn, and the
    // other calls of its step start around it.
    if at - since < ROW_GRACE_MS {
        return;
    }
    MOVES.lock().push(Move { session: session.to_string(), who: who.map(str::to_string), proof, at });
    start();
}

/// A message held at a prompt was typed in: the agent takes messages again.
/// With several requests open the next prompt may only not be drawn yet.
pub(crate) fn message_typed(session: &str) {
    if activity_store::with_row(session, |row| row.open_requests() <= 1).unwrap_or(false) {
        moved_on(session, None, true);
    }
}

#[cfg(all(test, unix))]
#[path = "prompt_watch_tests.rs"]
mod tests;
