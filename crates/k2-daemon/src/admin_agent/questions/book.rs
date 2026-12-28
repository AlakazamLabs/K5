//! What is kept between looks: which sessions an admin agent was told of
//! while they need somebody (once, and once more when nothing came of it), and
//! the one brake against a loop (typing into
//! one terminal in an hour, counted from the record).

use std::collections::HashMap;
use std::sync::LazyLock;

use k2_core::admin_agent as core;
use parking_lot::Mutex;

/// Typing into one terminal in an hour: past this, its person has it.
pub(crate) const TYPED_PER_TERMINAL_HOUR: u32 = 60;
/// After a message that didn't arrive, the next try waits this long.
const RETRY_MS: i64 = 30_000;

#[derive(Clone, Copy)]
struct Told {
    /// When the question it was told of came, where known.
    asked_at: Option<i64>,
    /// The message is on its way.
    pending: bool,
    /// It didn't arrive: not again before then.
    retry_at: Option<i64>,
    /// It arrived then; `None` from the reminder on.
    since: Option<i64>,
}

/// How long the same question stands after the message before one reminder.
pub(crate) const REMIND_MS: i64 = 10 * 60_000;

/// A session to tell of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Due {
    pub session: String,
    /// It was told of this question before.
    pub again: bool,
}

/// What an admin agent was told of, by (admin agent, session).
static TOLD: LazyLock<Mutex<HashMap<(String, String), Told>>> = LazyLock::new(Default::default);

/// Of `waiting` (the sessions that need somebody now, and when each asked),
/// those `admin` wasn't told of yet, or of an earlier question there, or
/// whose message didn't arrive and may be tried again: now on their way.
/// And once more, one it was told of [`REMIND_MS`] ago that still stands.
/// One that needs nobody any more is forgotten, so that its next question is
/// told again. `not_now`: a person types there; it is told when they stopped.
pub(crate) fn not_told_yet(admin: &str, waiting: &[(String, Option<i64>)], not_now: &dyn Fn(&str) -> bool, now: i64) -> Vec<Due> {
    let mut told = TOLD.lock();
    told.retain(|(a, s), _| a != admin || waiting.iter().any(|(w, _)| w == s));
    waiting
        .iter()
        .filter(|(s, _)| !not_now(s))
        .filter_map(|(s, at)| {
            let key = (admin.to_string(), s.clone());
            let before = told.get(&key).copied().filter(|t| t.asked_at == *at);
            let retry = before.is_some_and(|t| !t.pending && t.retry_at.is_some_and(|r| now >= r));
            let remind = before.is_some_and(|t| t.since.is_some_and(|a| now - a >= REMIND_MS));
            if before.is_some() && !retry && !remind {
                return None;
            }
            told.insert(key, Told { asked_at: *at, pending: true, retry_at: None, since: None });
            Some(Due { session: s.clone(), again: remind })
        })
        .collect()
}

/// The message about `sessions` reached `admin` (`reached`), or didn't: then
/// it is tried again, not before [`RETRY_MS`].
pub(crate) fn delivered(admin: &str, sessions: &[Due], reached: bool, now: i64) {
    let mut told = TOLD.lock();
    for due in sessions {
        if let Some(t) = told.get_mut(&(admin.to_string(), due.session.clone())) {
            t.pending = false;
            // A reminder is sent once, arrived or not.
            t.retry_at = (!reached && !due.again).then_some(now + RETRY_MS);
            t.since = (reached && !due.again).then_some(now);
        }
    }
}

/// `admin`'s answer into `session` was held back for a person who typed there:
/// when they stopped and the question still stands, it is told again.
pub(crate) fn tell_again(admin: &str, session: &str) {
    TOLD.lock().remove(&(admin.to_string(), session.to_string()));
}

/// Tests: forget who was told.
#[cfg(test)]
pub(crate) fn forget_for_tests() {
    TOLD.lock().clear();
}

/// Has `admin` typed into the terminal at `address` as often as it may in
/// an hour? What can't be read counts as too often.
pub(crate) fn braked(admin: &str, address: &str) -> bool {
    let Some(db) = k2_core::db::try_shared() else { return true };
    let conn = db.lock();
    let since = chrono::Utc::now().timestamp() - 3600;
    core::count_detail_since(&conn, admin, core::kind::REPLY, None, since, "address", address).unwrap_or(u32::MAX) >= TYPED_PER_TERMINAL_HOUR
}
