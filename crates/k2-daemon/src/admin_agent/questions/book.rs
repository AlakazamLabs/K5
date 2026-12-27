//! What is kept between looks: which sessions an admin agent was told of
//! while they need somebody, and the one brake against a loop (typing into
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
}

/// What an admin agent was told of, by (admin agent, session).
static TOLD: LazyLock<Mutex<HashMap<(String, String), Told>>> = LazyLock::new(Default::default);

/// Of `waiting` (the sessions that need somebody now, and when each asked),
/// those `admin` wasn't told of yet, or of an earlier question there, or
/// whose message didn't arrive and may be tried again: now on their way.
/// One that needs nobody any more is forgotten, so that its next question is
/// told again.
pub(crate) fn not_told_yet(admin: &str, waiting: &[(String, Option<i64>)], now: i64) -> Vec<String> {
    let mut told = TOLD.lock();
    told.retain(|(a, s), _| a != admin || waiting.iter().any(|(w, _)| w == s));
    waiting
        .iter()
        .filter(|(s, at)| {
            let key = (admin.to_string(), s.clone());
            let again = match told.get(&key) {
                None => true,
                Some(t) if t.asked_at != *at => true,
                Some(t) => !t.pending && t.retry_at.is_some_and(|r| now >= r),
            };
            if again {
                told.insert(key, Told { asked_at: *at, pending: true, retry_at: None });
            }
            again
        })
        .map(|(s, _)| s.clone())
        .collect()
}

/// The message about `sessions` reached `admin` (`reached`), or didn't: then
/// it is tried again, not before [`RETRY_MS`].
pub(crate) fn delivered(admin: &str, sessions: &[String], reached: bool, now: i64) {
    let mut told = TOLD.lock();
    for s in sessions {
        if let Some(t) = told.get_mut(&(admin.to_string(), s.clone())) {
            t.pending = false;
            t.retry_at = (!reached).then_some(now + RETRY_MS);
        }
    }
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
