//! Pane death (§9) and the link's daily sweep.
//!
//! - **A live pane is dead** after `PANE_DEAD_AFTER_SECS` (45 s) with no
//!   poll, or when its PTY exits.
//! - **After a daemon start the clock waits**: it does not run for a
//!   session until that session's pane has polled (or said hello) since the
//!   start, or until [`BOOT_GRACE`] (5 minutes) has passed, so no pane dies
//!   across a daemon restart.
//! - **A raw session has no poll clock**: it is dead only when its PTY
//!   exits. A starting session (no hello yet) is the same.
//! - **On death**: `state = dead`, the claim is voided, every sink hears
//!   `on_pane_dead` once, and any held poll is woken. Failing queued
//!   deliveries is their sink's.
//!
//! The PTY exit arrives two ways: the daemon's child-exit observer
//! ([`on_pty_exit`], from `v2_spawn::spawn_child_exit_observer`), and the
//! watchdog, which also sees a recorded PTY child that is gone or whose pid
//! was reused (it exited while no daemon was running).
//!
//! The last-seen times are in memory: a new daemon has seen nobody, which
//! is what the boot grace is for.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::agent_hooks::owner::{ProcKey, ProcessTable};
use k2_core::log_debug;
use k2_core::pane::sessions::{self, reason, PaneSession, PaneState};

use super::sink::{self, PaneSessionRef};

/// After a daemon start, a session whose pane has not polled yet is judged
/// only once this has passed (§9 step 5).
pub const BOOT_GRACE: Duration = Duration::from_secs(5 * 60);

/// No poll for this long: dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(k5_agent_link::PANE_DEAD_AFTER_SECS);

/// How often the watchdog looks.
const WATCH_EVERY: Duration = Duration::from_secs(5);

/// The daily sweep of the command queue.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const SWEEP_FIRST_AFTER: Duration = Duration::from_secs(10 * 60);

fn boot_at() -> Instant {
    static BOOT: OnceLock<Instant> = OnceLock::new();
    *BOOT.get_or_init(Instant::now)
}

fn seen() -> &'static Mutex<HashMap<String, Instant>> {
    static SEEN: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The pane polled or said hello now.
pub fn note_seen(session_id: &str) {
    note_seen_at(session_id, Instant::now());
}

/// The pane polled or said hello at `at` (tests set the clock this way).
pub fn note_seen_at(session_id: &str, at: Instant) {
    seen().lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_owned(), at);
}

/// Forget the pane's last poll, as a newly started daemon has (tests).
pub fn forget_seen(session_id: &str) {
    seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
}

fn last_seen(session_id: &str) -> Option<Instant> {
    seen().lock().unwrap_or_else(|e| e.into_inner()).get(session_id).copied()
}

/// Is a session in `state` dead by the poll clock at `now`? `boot` is when
/// this daemon started; `last_seen` the pane's last poll or hello since.
pub fn poll_clock_expired(state: PaneState, now: Instant, boot: Instant, last_seen: Option<Instant>) -> bool {
    if state != PaneState::Live {
        return false;
    }
    match last_seen {
        Some(at) => now.saturating_duration_since(at) > DEAD_AFTER,
        None => now.saturating_duration_since(boot) > BOOT_GRACE,
    }
}

/// The recorded PTY child is gone (or its pid names another process).
/// "Can't read the process" counts as gone: right while the pane runs as
/// the daemon's user. An isolation mode that runs it as another user (whose
/// process macOS will not describe) must change this first.
fn pty_gone(row: &PaneSession, table: &dyn ProcessTable) -> bool {
    match row.pty {
        Some(key) => table.info(key.pid).is_none_or(|info| info.start_time != key.start_time),
        None => false,
    }
}

/// Judge one session at `now` (with this daemon's start at `boot`). Marks
/// it dead and reports the death when it is due; returns the reason.
pub fn check_session(session_id: &str, now: Instant, boot: Instant, table: &dyn ProcessTable) -> Option<&'static str> {
    let db = k2_core::db::try_shared()?;
    let row = {
        let conn = db.lock();
        sessions::get(&conn, session_id).ok().flatten()?
    };
    if row.state == PaneState::Dead {
        return None;
    }
    let why = if pty_gone(&row, table) {
        reason::PTY_EXITED
    } else if poll_clock_expired(row.state, now, boot, last_seen(session_id)) {
        reason::NO_POLL
    } else {
        return None;
    };
    // Only while the row still has the PTY child it was judged by: a
    // re-mint between the read and the write is left alone.
    report_death(session_id, why, Which::Child(row.pty)).then_some(why)
}

/// Which session [`report_death`] may mark dead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// The session, whatever its PTY child (a spawn that failed, a stop).
    Any,
    /// The session only while its recorded PTY child is still this one: an
    /// old child's exit never kills a re-minted session.
    Child(Option<ProcKey>),
}

/// Mark the session dead (voiding its claim and failing its open
/// commands) and, if this call made the death, tell every sink, wake its
/// poll and forget its clock. True when this call made the death.
pub fn report_death(session_id: &str, why: &str, which: Which) -> bool {
    let Some(db) = k2_core::db::try_shared() else { return false };
    let run = {
        let conn = db.lock();
        let now = k2_core::pane::now_ms();
        let changed = match which {
            Which::Any => sessions::mark_dead(&conn, session_id, why, now),
            Which::Child(child) => sessions::mark_dead_if_child(&conn, session_id, child, why, now),
        };
        match changed {
            Ok(true) => {}
            // Nothing changed: no read, no report.
            Ok(false) => return false,
            Err(e) => {
                log_debug!("[pane-link] session={session_id}: could not mark the pane dead ({why}): {e}");
                return false;
            }
        }
        sessions::get(&conn, session_id).ok().flatten().and_then(|r| r.pane_run_id)
    };
    log_debug!("[pane-link] session={session_id}: pane dead ({why}); claim void, open commands failed");
    let session = PaneSessionRef { session_id, pane_run_id: run.as_deref() };
    sink::each("on_pane_dead", session_id, |s| s.on_pane_dead(&session, why));
    k2_core::pane::notify::forget(session_id);
    seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    true
}

/// The spawn of `session_id`'s pane failed (S8): dead, `spawn_failed`, and
/// the sinks hear it. k2-core's `sessions::mark_spawn_failed` is the
/// same without the sinks, for a caller that cannot reach the daemon.
pub fn report_spawn_failed(session_id: &str) -> bool {
    report_death(session_id, reason::SPAWN_FAILED, Which::Any)
}

/// The PTY child `child` of `session_id` exited (the daemon's child-exit
/// observer, which read the child's pid and start time at spawn). Only a
/// session whose recorded PTY child is still that one dies; a session
/// that is not a pane session is untouched. With no child known, nothing
/// is done here: the watchdog sees a recorded child that is gone.
pub fn on_pty_exit(session_id: String, child: Option<ProcKey>) {
    if child.is_none() || k2_core::db::try_shared().is_none() {
        return;
    }
    let work = move || {
        report_death(&session_id, reason::PTY_EXITED, Which::Child(child));
    };
    match tokio::runtime::Handle::try_current() {
        Ok(h) => {
            h.spawn_blocking(work);
        }
        Err(_) => work(),
    }
}

/// Sessions `starting` or `raw` with no PTY child recorded, untouched since
/// before `now_ms - BOOT_GRACE`: their spawn never finished. Each is dead
/// (`spawn_failed`), so it is not read again on every pass. Returns
/// the sessions it ended.
pub fn check_unspawned(now_ms: i64) -> Vec<String> {
    let Some(db) = k2_core::db::try_shared() else { return Vec::new() };
    let stale = {
        let conn = db.lock();
        sessions::unspawned_before(&conn, now_ms - BOOT_GRACE.as_millis() as i64).unwrap_or_default()
    };
    stale.into_iter().filter(|sid| report_death(sid, reason::SPAWN_FAILED, Which::Child(None))).collect()
}

/// One watchdog pass over every session that is not dead.
pub fn check_all(now: Instant, boot: Instant, table: &dyn ProcessTable) -> usize {
    let Some(db) = k2_core::db::try_shared() else { return 0 };
    let unspawned = check_unspawned(k2_core::pane::now_ms()).len();
    let rows = {
        let conn = db.lock();
        sessions::not_dead(&conn).unwrap_or_default()
    };
    unspawned + rows.iter().filter(|r| check_session(&r.session_id, now, boot, table).is_some()).count()
}

/// Daemon boot: fix the start time, register the sinks, and start the
/// watchdog and the daily sweep.
pub fn start() {
    let boot = boot_at();
    sink::register_all();
    // Panes outlive a daemon restart: their recorded children into memory
    // before any session socket accepts (the peer check reads only that).
    if let Some(db) = k2_core::db::try_shared() {
        match sessions::load_pty_cache(&db.lock()) {
            Ok(n) => log_debug!("[pane-link] {n} pane session(s) with a recorded PTY child"),
            Err(e) => log_debug!("[pane-link] could not load the pane sessions' PTY children: {e}"),
        }
    }
    if let Ok(h) = tokio::runtime::Handle::try_current() {
        h.spawn(async move {
            let mut tick = tokio::time::interval(WATCH_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let _ = tokio::task::spawn_blocking(move || {
                    check_all(Instant::now(), boot, &k2_core::proc_ancestry::LiveProcessTable)
                })
                .await;
            }
        });
    }
    let spawned = std::thread::Builder::new().name("pane-commands-sweep".into()).spawn(|| {
        std::thread::sleep(SWEEP_FIRST_AFTER);
        loop {
            if let Some(db) = k2_core::db::try_shared() {
                let conn = db.lock();
                match k2_core::pane::commands::sweep(&conn, k2_core::pane::now_ms()) {
                    Ok(0) => {}
                    Ok(n) => log_debug!("[pane-link] sweep: {n} row(s) past 30 days removed"),
                    Err(e) => log_debug!("[pane-link] sweep failed: {e}"),
                }
            }
            std::thread::sleep(SWEEP_EVERY);
        }
    });
    if let Err(e) = spawned {
        log_debug!("[pane-link] could not start the command sweep: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_poll_clock_runs_only_for_live_sessions() {
        let boot = Instant::now();
        let later = boot + Duration::from_secs(3600);
        for state in [PaneState::Starting, PaneState::Raw, PaneState::Dead] {
            assert!(!poll_clock_expired(state, later, boot, None), "{state:?}");
            assert!(!poll_clock_expired(state, later, boot, Some(boot)), "{state:?}");
        }
        assert!(poll_clock_expired(PaneState::Live, later, boot, Some(later - Duration::from_secs(46))));
        assert!(!poll_clock_expired(PaneState::Live, later, boot, Some(later - Duration::from_secs(44))));
    }

    #[test]
    fn after_a_daemon_start_the_clock_waits_for_a_poll_or_five_minutes() {
        let boot = Instant::now();
        // No poll yet: alive through the grace, dead after it.
        assert!(!poll_clock_expired(PaneState::Live, boot + Duration::from_secs(60), boot, None));
        assert!(!poll_clock_expired(PaneState::Live, boot + Duration::from_secs(299), boot, None));
        assert!(poll_clock_expired(PaneState::Live, boot + Duration::from_secs(301), boot, None));
        // A poll inside the grace starts the 45 s clock from that poll.
        let poll = boot + Duration::from_secs(200);
        assert!(!poll_clock_expired(PaneState::Live, boot + Duration::from_secs(320), boot, Some(poll + Duration::from_secs(100))));
    }
}
