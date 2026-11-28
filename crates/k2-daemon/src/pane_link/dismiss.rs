//! A person's dismiss of an agent pane session (§6.3a; S5b).
//!
//! Only the automatic need clock is barred from reaping a working pane
//! session; a person's explicit dismiss wins. But a working turn must end
//! as `interrupted`, never simply vanish, so a dismiss of a session with a
//! turn in flight:
//!
//! 1. queues the protocol's interrupt (`pane_deliveries::interrupt`, the
//!    same command Esc and the stop route send);
//! 2. waits, up to the launch's cancel grace (`cancel_grace_secs`, default
//!    10 s, never more than [`MAX_CANCEL_GRACE`]) and a small margin, for
//!    the turn to end; the pane reports it as `interrupted`;
//! 3. then ends the session on purpose (`end_session(dismissed)`): the
//!    pane is told and ends its agent.
//!
//! An idle session, or one whose link can't carry the interrupt, is ended
//! at once (after the grace at most). This is blocking: the Active reaper
//! runs it on its own task, so one dismiss never stalls its pass. The
//! client asks the person first when the agent is mid-task; the rule here
//! holds whatever the client did.

use std::time::{Duration, Instant};

use k2_core::log_debug;
use k2_core::pane::sessions::{self, reason, PaneState};

use super::death::{end_session, EndFailed};

/// The cancel grace when the launch named none (the LaunchSpec's default).
pub const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(10);

/// The longest cancel grace a dismiss waits for: a LaunchSpec naming more
/// is held to this, so a dismiss always ends.
pub const MAX_CANCEL_GRACE: Duration = Duration::from_secs(60);

/// Waited beyond the cancel grace: the pane's own grace starts
/// when it takes the interrupt, so its `turn_ended(interrupted)` can come a
/// little after ours. One that comes later still is harmless: the session
/// has ended, and the link answers its pane `ended`.
pub const GRACE_MARGIN: Duration = Duration::from_secs(2);

/// How often the turn's end is looked for (memory only).
const TURN_END_POLL: Duration = Duration::from_millis(50);

/// Dismiss `session_id`: interrupt a working turn and wait for it to end,
/// then end the session `dismissed`. What [`end_session`] answers.
pub fn end_dismissed(session_id: &str) -> Result<bool, EndFailed> {
    if in_a_turn(session_id) {
        let grace = cancel_grace(session_id);
        let deadline = deadline_after(Instant::now(), grace);
        // The interrupt waits for its ack on its own thread; what this
        // waits for is the turn's end. Ending the session settles the
        // interrupt if it is still open, so that thread ends too.
        let id = session_id.to_owned();
        let interrupting = std::thread::Builder::new().name("pane-dismiss".into()).spawn(move || {
            let answer = crate::pane_deliveries::interrupt(&id, grace);
            log_debug!("[pane-link] session={id}: dismissed mid-turn; the interrupt answered {answer:?}");
        });
        if let Err(e) = interrupting {
            log_debug!("[pane-link] session={session_id}: could not start the dismiss's interrupt: {e}");
        }
        while Instant::now() < deadline && in_a_turn(session_id) {
            std::thread::sleep(TURN_END_POLL);
        }
        if in_a_turn(session_id) {
            log_debug!("[pane-link] session={session_id}: the turn did not end within the cancel grace; ending the session anyway");
        }
    }
    end_session(session_id, reason::DISMISSED)
}

/// A turn in flight on a session whose link is up (live or stalled).
fn in_a_turn(session_id: &str) -> bool {
    sessions::pty_cache::entry(session_id)
        .is_some_and(|e| e.turn_in_flight && matches!(e.state, Some(PaneState::Live) | Some(PaneState::Stalled)))
}

/// The launch's cancel grace, from its stored LaunchSpec, held to
/// [`MAX_CANCEL_GRACE`].
fn cancel_grace(session_id: &str) -> Duration {
    let Some(db) = k2_core::db::try_shared() else { return DEFAULT_CANCEL_GRACE };
    let row = sessions::get(&db.lock(), session_id).ok().flatten();
    row.and_then(|r| r.launch_spec())
        .and_then(Result::ok)
        .map_or(DEFAULT_CANCEL_GRACE, |s| grace_of(s.profile.cancel_grace_secs))
}

/// A LaunchSpec's `cancel_grace_secs` as the dismiss's wait.
pub(crate) fn grace_of(secs: u64) -> Duration {
    Duration::from_secs(secs).min(MAX_CANCEL_GRACE)
}

/// When a dismiss stops waiting for the turn's end: `grace` and the
/// margin after `now`, or `now` itself if that can't be told (never a
/// panic).
pub(crate) fn deadline_after(now: Instant, grace: Duration) -> Instant {
    grace.checked_add(GRACE_MARGIN).and_then(|d| now.checked_add(d)).unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A LaunchSpec's huge cancel grace is held to a minute, and the
    /// deadline after it never overflows; a grace past what the clock can
    /// hold ends the wait at once instead of panicking.
    #[test]
    fn a_huge_cancel_grace_is_held_to_a_minute_and_never_overflows() {
        assert_eq!(grace_of(u64::MAX), MAX_CANCEL_GRACE);
        assert_eq!(grace_of(61), MAX_CANCEL_GRACE);
        assert_eq!(grace_of(60), Duration::from_secs(60));
        assert_eq!(grace_of(10), DEFAULT_CANCEL_GRACE);
        let now = Instant::now();
        assert_eq!(deadline_after(now, grace_of(u64::MAX)), now + MAX_CANCEL_GRACE + GRACE_MARGIN);
        assert_eq!(deadline_after(now, Duration::MAX), now, "no panic: the wait ends at once");
    }
}
