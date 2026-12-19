//! The terminal says when a prompt is over (0.47.7).
//!
//! Claude Code's hooks say when it asks, never when a person answers: the
//! next one comes when the approved command has ended. So while a session's
//! activity row waits on a person, its screen is looked at as often as for
//! the messages held at that prompt, by the same reading
//! ([`crate::prompt_gate::shows`]), and the row is told ([`Evidence::Prompt`]):
//! that no prompt is open once the input box has been there as long as held
//! messages need it ([`CLEAR_FOR`]), which prompt is open on the second look
//! that shows it. The row is the one truth: the list's
//! triangle and the Thread's strip draw it, and it lets go when the held
//! messages go in.
//!
//! A screen K2 can't read changes nothing. Then a wait ends on something
//! whoever asked can't do while its own prompt is open ([`moved_on`]).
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

/// A prompt caught half drawn is another one on the next look.
const SECOND_LOOK_MS: i64 = TICK.as_millis() as i64 / 2;

static RUNNING: Mutex<bool> = Mutex::new(false);

/// What a session's screen has shown without a break, and since when (ms).
#[derive(Default)]
pub(crate) struct Looks(HashMap<String, (Shows, i64)>);

impl Looks {
    /// One look: what to tell the row, once the screen has said the same
    /// for long enough. A CLI with several requests closes one prompt and
    /// opens the next, so no prompt takes longer than a prompt.
    pub(crate) fn look(&mut self, session: &str, shows: Shows, now: i64) -> Option<Evidence<'static>> {
        let (last, since) = self.0.entry(session.to_string()).or_insert((shows, now));
        if *last != shows {
            (*last, *since) = (shows, now);
        }
        let stood = now - *since;
        match shows {
            Shows::Prompt(key) => (stood >= SECOND_LOOK_MS).then_some(Evidence::Prompt(Some(key))),
            Shows::Nothing => (stood >= CLEAR_FOR.as_millis() as i64).then_some(Evidence::Prompt(None)),
            Shows::CantTell => None,
        }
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
                return;
            }
            continue;
        }
        looks.0.retain(|s, _| sessions.contains(s));
        for s in &sessions {
            let Some(shown) = shown_by(s) else { continue };
            if let Some(says) = looks.look(s, shown, chrono::Utc::now().timestamp_millis()) {
                activity_store::apply(s, says);
            }
        }
    }
}

fn shown_by(session: &str) -> Option<Shows> {
    let live = crate::session_lookup::lookup_by_session_id(&SessionId::parse(session)?)?;
    live.is_child_alive().then(|| shows(&live))
}

/// The lead or a subagent that waits starts another call than the one it
/// asked about: it may have moved on. Called after the row took the event.
pub(crate) fn on_call(env: &HookEnvelope) {
    if env.from_descendant || env.event != "PreToolUse" {
        return;
    }
    let who = env.agent_id.as_deref();
    let other = |row: &Row| row.asked(who).is_some_and(|(_, calls)| !calls.iter().any(|c| Some(*c) == env.tool_use_id.as_deref()));
    if activity_store::with_row(&env.pane, other).unwrap_or(false) {
        moved_on(&env.pane, who);
    }
}

/// The lead of `session` (`None`) or a subagent of it did something it
/// can't do while its own prompt is open: a later tool call, a Thread post.
/// The screen is asked first: while a prompt is on it nobody's wait ends
/// (a subagent posts under the same name).
pub(crate) fn moved_on(session: &str, who: Option<&str>) {
    let Some(since) = activity_store::with_row(session, |row| row.asked(who).map(|(at, _)| at)).flatten() else { return };
    // The request's own hook comes before its prompt is drawn, and the
    // other calls of its step start around it.
    if matches!(shown_by(session), Some(Shows::Prompt(_))) || chrono::Utc::now().timestamp_millis() - since < ROW_GRACE_MS {
        return;
    }
    activity_store::apply(session, Evidence::MovedOn(who));
}

/// A message held at a prompt was typed in: the agent takes messages again.
/// With several requests open the next prompt may only not be drawn yet.
pub(crate) fn message_typed(session: &str) {
    if activity_store::with_row(session, |row| row.open_requests() <= 1).unwrap_or(false) {
        moved_on(session, None);
    }
}

#[cfg(all(test, unix))]
#[path = "prompt_watch_tests.rs"]
mod tests;
