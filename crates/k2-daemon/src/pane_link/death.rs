//! Pane death and the stalled link (§9) and the link's daily sweep.
//!
//! - **A quiet link is not a dead agent.** A live pane with no poll for
//!   `PANE_DEAD_AFTER_SECS` (45 s) while its PTY child is alive is
//!   **stalled**: nothing is failed, the claim stays, the cache entry stays.
//!   The pane's next authenticated call makes it live again.
//! - **After a daemon start the clock waits**: it does not run for a
//!   session until that session's pane has polled (or said hello) since the
//!   start, or until [`BOOT_GRACE`] (5 minutes) has passed.
//! - **A raw session has no poll clock.** A starting session is the same,
//!   but one whose PTY child is recorded and whose pane never says hello
//!   has its own clock ([`NO_HELLO_AFTER`], S4b): it ends `spawn_failed`,
//!   its open commands (a held first prompt) fail loudly, and its PTY child
//!   is killed, so the heartbeat lane and the canonical slot free up.
//! - **A session is dead only when its PTY child exits, or when it is
//!   ended on purpose** through [`end_session`] (a dismiss, a stop, a
//!   misused credential, a spawn that failed): `state = dead`, the claim
//!   void, open commands failed, every sink hears `on_pane_dead` once, any
//!   held poll woken. The cache entry stays while the child lives, so the
//!   pane's next call is answered 403 `ended` and it ends its agent.
//! - **A takeover** (a new pane run spawned while the current one lives):
//!   the new run's child exiting cancels it; the current run's child
//!   exiting meanwhile leaves the session waiting for the new run.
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
use k2_core::pane::sessions::{self, reason, CancelIf, PaneSession, PaneState, Role};

use super::sink::{self, PaneSessionRef};

/// After a daemon start, a session whose pane has not polled yet is judged
/// only once this has passed (§9 step 5).
pub const BOOT_GRACE: Duration = Duration::from_secs(5 * 60);

/// No poll for this long: dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(k5_agent_link::PANE_DEAD_AFTER_SECS);

/// A session `starting` with its PTY child recorded and no hello for this
/// long (from when the watchdog first saw it so: a new daemon counts from
/// its own start, so a restart waits at least the boot grace) ends
/// `spawn_failed`, and its child is killed (S4b).
pub const NO_HELLO_AFTER: Duration = Duration::from_secs(5 * 60);

fn starting_seen() -> &'static Mutex<HashMap<String, Instant>> {
    static SEEN: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The watchdog first saw `session_id` starting with its child recorded at
/// `at` (tests set the clock this way).
pub fn note_starting_at(session_id: &str, at: Instant) {
    starting_seen().lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_owned(), at);
}

/// Has a starting session with its child recorded waited past
/// [`NO_HELLO_AFTER`] at `now`? The first look starts its clock.
fn never_said_hello(session_id: &str, now: Instant) -> bool {
    let mut seen = starting_seen().lock().unwrap_or_else(|e| e.into_inner());
    let since = *seen.entry(session_id.to_owned()).or_insert(now);
    now.saturating_duration_since(since) > NO_HELLO_AFTER
}

/// End a pane that never said hello: `spawn_failed` (open commands fail,
/// every sink hears it), then kill its PTY child, which a dead session
/// would otherwise keep (every delivery fails at once, and no wake
/// replaces a live child). True when this ended it.
fn end_never_hello(session_id: &str, child: Option<ProcKey>, table: &dyn ProcessTable) -> bool {
    // Only while it is still starting: a hello that landed after
    // the watchdog read the row keeps the session, and its child is spared.
    if report_death(session_id, reason::SPAWN_FAILED, Which::StartingChild(child)) != Ok(true) {
        return false;
    }
    log_debug!("[pane-link] session={session_id}: the pane never said hello within {}s; ended spawn_failed, its child is stopped", NO_HELLO_AFTER.as_secs());
    let live = k2_core::session::SessionId::parse(session_id).and_then(|sid| crate::v2_session_map::lookup_by_session_id(&sid));
    match (live, child) {
        (Some(s), _) => s.kill(),
        // Not in the live map (a restart that never adopted it): the
        // recorded child itself, only while it is still that process.
        (None, Some(k)) if k.pid > 0 && table.info(k.pid).is_some_and(|i| i.start_time == k.start_time) => kill_recorded(session_id, k),
        _ => {}
    }
    true
}

/// Stop a recorded PTY child that is not in the live map, by pid (its pid
/// and start time just checked).
#[cfg(unix)]
fn kill_recorded(_session_id: &str, k: ProcKey) {
    // SAFETY: a plain signal to a positive pid just checked to be the
    // recorded child (pid and start time).
    unsafe {
        libc::kill(k.pid, libc::SIGKILL);
    }
}

/// Windows: no pane session runs there (the pane is macOS and Linux only);
/// a recorded child outside the live map is left to its own end.
#[cfg(not(unix))]
fn kill_recorded(session_id: &str, k: ProcKey) {
    log_debug!("[pane-link] session={session_id}: its recorded child {} is not in the live map; not stopped on this platform", k.pid);
}

/// How often the watchdog looks.
const WATCH_EVERY: Duration = Duration::from_secs(5);

/// The daily sweep of the command queue.
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const SWEEP_FIRST_AFTER: Duration = Duration::from_secs(10 * 60);

pub fn boot_at() -> Instant {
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

/// Forget the pane's last poll and its stored events, as a newly started
/// daemon has (tests).
pub fn forget_seen(session_id: &str) {
    seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    heard().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
}

fn heard() -> &'static Mutex<std::collections::HashSet<String>> {
    static HEARD: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    HEARD.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// A batch of the pane's events (its current run's) reached the
/// store since this boot. Only this ends the boot grace: a hello or a
/// command poll comes before the pane flushes what it buffered while the
/// daemon was down, so its silence can't be judged on them.
pub fn note_events_stored(session_id: &str) {
    heard().lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_owned());
}

fn events_heard(session_id: &str) -> bool {
    heard().lock().unwrap_or_else(|e| e.into_inner()).contains(session_id)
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
    // A dead session's mark goes too, before its early return.
    if row.state != PaneState::Starting {
        starting_seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    }
    if row.state == PaneState::Dead {
        return None;
    }
    let gone = |k: Option<ProcKey>| k.is_some_and(|k| table.info(k.pid).is_none_or(|i| i.start_time != k.start_time));
    // The run taking over died before it was ready: cancel the takeover.
    if let Some(next) = row.next_pty.filter(|_| row.takeover_pending() && gone(row.next_pty)) {
        return cancel_takeover_if(session_id, CancelIf::NextChild(next), "the new run ended before it was ready")
            .then_some(reason::TAKEOVER_CANCELLED);
    }
    // A takeover that never recorded its PTY child within the boot grace
    // (its spawn never finished) is cancelled; with the current run gone
    // too, the session ends. Only while it still has no child: a record
    // that lands after this read keeps it.
    if let Some(minted_at) = row.next_minted_at.filter(|_| takeover_never_spawned(&row, k2_core::pane::now_ms())) {
        return cancel_takeover_if(session_id, CancelIf::Unspawned { minted_at }, "it never recorded its PTY child within the boot grace")
            .then_some(reason::TAKEOVER_CANCELLED);
    }
    if pty_gone(&row, table) {
        if row.takeover_pending() {
            // The new run is starting: the session waits for it.
            if let (Some(db), Some(child)) = (k2_core::db::try_shared(), row.pty) {
                let _ = sessions::note_current_exited(&db.lock(), session_id, child, k2_core::pane::now_ms());
            }
            return None;
        }
        // Only while the row still has the PTY child it was judged by.
        return (report_death(session_id, reason::PTY_EXITED, Which::Child(row.pty)) == Ok(true)).then_some(reason::PTY_EXITED);
    }
    // S4b: a pane whose child runs and that never says hello.
    if row.state == PaneState::Starting && row.pty.is_some() && !row.takeover_pending() && never_said_hello(session_id, now) {
        return end_never_hello(session_id, row.pty, table).then_some(reason::SPAWN_FAILED);
    }
    if poll_clock_expired(row.state, now, boot, last_seen(session_id)) {
        let child = row.pty?;
        let stalled = {
            let conn = db.lock();
            sessions::mark_stalled(&conn, session_id, child, k2_core::pane::now_ms()).unwrap_or(false)
        };
        if stalled {
            log_debug!("[pane-link] session={session_id}: no poll; the link is stalled (the PTY child lives; nothing failed)");
            let session = PaneSessionRef { session_id, pane_run_id: row.pane_run_id.as_deref() };
            sink::each("on_stalled", session_id, |s| s.on_stalled(&session));
            return Some(reason::STALLED);
        }
    }
    None
}

/// A takeover is pending, no PTY child was ever recorded for it, and it was
/// minted more than [`BOOT_GRACE`] before `now_ms`.
pub fn takeover_never_spawned(row: &PaneSession, now_ms: i64) -> bool {
    row.takeover_pending()
        && row.next_pty.is_none()
        && row.next_minted_at.is_some_and(|at| now_ms.saturating_sub(at) > BOOT_GRACE.as_millis() as i64)
}

/// The takeover pending on `session_id` is cancelled (its new run died or
/// failed before it was ready). True when one was. If the current run's
/// child had already exited, the session is dead and reported.
pub fn cancel_takeover(session_id: &str) -> bool {
    cancel_takeover_if(session_id, CancelIf::Any, "the new run ended before it was ready")
}

/// [`cancel_takeover`], only while `cond` holds (`sessions::CancelIf`).
/// `why` is the log's reason. A cancel the store refuses is logged
/// (session id and reason only), and a death it should have made, the
/// current run's child already gone, is still reported.
pub fn cancel_takeover_if(session_id: &str, cond: CancelIf<'_>, why: &str) -> bool {
    let Some(db) = k2_core::db::try_shared() else {
        log_debug!("[pane-link] session={session_id}: could not cancel the takeover ({why}): no store");
        return false;
    };
    let (out, row) = {
        let conn = db.lock();
        let out = sessions::cancel_next_if(&conn, session_id, cond, k2_core::pane::now_ms());
        (out, sessions::get(&conn, session_id).ok().flatten())
    };
    let run = row.as_ref().and_then(|r| r.pane_run_id.clone());
    let cancelled = match out {
        Ok(c) => c,
        Err(e) => {
            log_debug!("[pane-link] session={session_id}: could not cancel the takeover ({why}): {e}");
            if row.as_ref().is_some_and(|r| r.current_exited_at.is_some()) {
                // `report_death` logs its own failure.
                let _ended = report_death(session_id, reason::PTY_EXITED, Which::Any);
            }
            return false;
        }
    };
    if !cancelled.cancelled {
        return false;
    }
    log_debug!("[pane-link] session={session_id}: takeover cancelled ({why})");
    let session = PaneSessionRef { session_id, pane_run_id: run.as_deref() };
    sink::each("on_takeover_cancelled", session_id, |s| s.on_takeover_cancelled(&session));
    if cancelled.dead {
        tell_dead(session_id, run.as_deref(), reason::PTY_EXITED);
    }
    true
}

/// Which session [`report_death`] may mark dead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// The session, whatever its PTY child (a deliberate end).
    Any,
    /// The session only while its recorded PTY child is still this one: an
    /// old child's exit never kills a re-minted session.
    Child(Option<ProcKey>),
    /// [`Which::Child`], only while the session is still `starting` (the
    /// no-hello clock, S4b).
    StartingChild(Option<ProcKey>),
}

/// Why a session could not be ended: the store was not there or refused.
/// Its pane was not told it ended. Carries no content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndFailed {
    /// The daemon has no store (yet).
    NoStore,
    /// The store refused the write.
    Store(String),
}

impl std::fmt::Display for EndFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EndFailed::NoStore => f.write_str("no store"),
            EndFailed::Store(e) => write!(f, "the store refused: {e}"),
        }
    }
}

/// Mark the session dead (voiding its claim and failing its open
/// commands) and, if this call made the death, tell every sink, wake its
/// poll and forget its clock. `Ok(true)` when this call made the death,
/// `Ok(false)` when there was nothing to end (dead already, not a pane
/// session, or another child). A failure is logged here, with the session
/// id and the reason only, so a pane that was never told it ended shows
/// in the daemon's log.
pub fn report_death(session_id: &str, why: &str, which: Which) -> Result<bool, EndFailed> {
    let out = mark_and_tell(session_id, why, which);
    if let Err(e) = &out {
        log_debug!("[pane-link] session={session_id}: could not end the pane session ({why}): {e}; its pane was not told it ended");
    }
    out
}

fn mark_and_tell(session_id: &str, why: &str, which: Which) -> Result<bool, EndFailed> {
    let db = k2_core::db::try_shared().ok_or(EndFailed::NoStore)?;
    let run = {
        let conn = db.lock();
        let now = k2_core::pane::now_ms();
        let changed = match which {
            Which::Any => sessions::mark_dead(&conn, session_id, why, now),
            Which::Child(child) => sessions::mark_dead_if_child(&conn, session_id, child, why, now),
            Which::StartingChild(child) => sessions::mark_dead_if_starting(&conn, session_id, child, why, now),
        };
        match changed {
            Ok(true) => {}
            // Nothing changed: no read, no report.
            Ok(false) => return Ok(false),
            Err(e) => return Err(EndFailed::Store(e.to_string())),
        }
        sessions::get(&conn, session_id).ok().flatten().and_then(|r| r.pane_run_id)
    };
    tell_dead(session_id, run.as_deref(), why);
    Ok(true)
}

/// A death the store already recorded: the log line, every sink, the
/// held poll woken, the clock forgotten.
pub(crate) fn tell_dead(session_id: &str, run: Option<&str>, why: &str) {
    log_debug!("[pane-link] session={session_id}: pane session ended ({why}); claim void, open commands failed");
    let session = PaneSessionRef { session_id, pane_run_id: run };
    sink::each("on_pane_dead", session_id, |s| s.on_pane_dead(&session, why));
    k2_core::pane::notify::forget(session_id);
    seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    starting_seen().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    // Nor is a dead session kept as heard.
    heard().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
}

/// **The one deliberate end of a pane session** (PRD §9): the owner stops
/// it, a person dismisses it, its workspace is removed, its claim is voided
/// on purpose. It voids the claim, fails open commands and records
/// `reason`; the pane's next call is answered 403 `ended`, and the pane
/// ends its agent; so does a pane taking over at that moment (its child
/// stays known). `Ok(true)` when this call ended it; `Ok(false)` when there
/// was nothing to end (a session that is not a pane session is untouched).
/// A failure is logged (session id and reason, never content).
pub fn end_session(session_id: &str, reason: &str) -> Result<bool, EndFailed> {
    report_death(session_id, reason, Which::Any)
}

/// The spawn of `session_id`'s pane failed (S8): ended, `spawn_failed`, and
/// the sinks hear it. k2-core's `sessions::mark_spawn_failed` is the
/// same without the sinks, for a caller that cannot reach the daemon. True
/// when this call ended it (a failure is logged by [`report_death`]).
pub fn report_spawn_failed(session_id: &str) -> bool {
    end_session(session_id, reason::SPAWN_FAILED) == Ok(true)
}

/// The PTY child `child` of `session_id` exited (the daemon's child-exit
/// observer, which read the child's pid and start time at spawn). The
/// current run's child ends the session (only while it is still the
/// recorded one), unless a takeover is pending; a run taking over that
/// exits cancels the takeover; a run handed over from is only forgotten.
/// A session that is not a pane session is untouched. With no child known,
/// nothing is done here: the watchdog sees a recorded child that is gone.
pub fn on_pty_exit(session_id: String, child: Option<ProcKey>) {
    let Some(child) = child else { return };
    if k2_core::db::try_shared().is_none() {
        return;
    }
    let work = move || {
        pty_exited(&session_id, child);
    };
    match tokio::runtime::Handle::try_current() {
        Ok(h) => {
            h.spawn_blocking(work);
        }
        Err(_) => work(),
    }
}

fn pty_exited(session_id: &str, child: ProcKey) {
    let Some(db) = k2_core::db::try_shared() else { return };
    let row = sessions::get(&db.lock(), session_id).ok().flatten();
    match row.as_ref().and_then(|r| r.role_of(child)) {
        Some(Role::Next) => {
            cancel_takeover_if(session_id, CancelIf::NextChild(child), "the new run ended before it was ready");
        }
        Some(Role::Current) if row.as_ref().is_some_and(|r| r.takeover_pending()) => {
            let _ = sessions::note_current_exited(&db.lock(), session_id, child, k2_core::pane::now_ms());
            log_debug!("[pane-link] session={session_id}: the current run's child exited; waiting for the run taking over");
        }
        Some(Role::Current) => {
            // A failure is logged by `report_death`; the watchdog tries again.
            let _ended = report_death(session_id, reason::PTY_EXITED, Which::Child(Some(child)));
        }
        Some(Role::Previous) | None => {}
    }
    sessions::pty_cache::forget_child(session_id, child);
}

/// The reaper's pane check (PRD §6.3a, §9): the need clock spares a pane
/// session only while it is **working** at `now_ms`: a turn in flight with
/// its newest event within `window` (the silence-window setting), or no
/// turn and an event outside a turn within `window`, and its current PTY
/// child alive (`pty_cache::Entry::working_at`, then the process table).
/// An idle pane session, a stalled one with nothing recent, and one silent
/// past the window go through the need clock. Reads only memory
/// and the process table, never the store; the process table only for a
/// working entry.
///
/// **After a daemon start** (PRD §9 step 5) a pane session with a live
/// child is spared until its pane has stored events since this boot
/// ([`note_events_stored`]), or [`BOOT_GRACE`] has passed: the events it
/// buffered while the daemon was down are not stored yet.
///
/// The one entry, production's and the tests': the Active reaper passes
/// its own monotonic `now` and this daemon's start ([`boot_at`]); the
/// clocks are arguments so a test can move them.
pub fn spared_from_need_clock_at(
    session_id: &str,
    table: &dyn ProcessTable,
    now_ms: i64,
    now: Instant,
    boot: Instant,
    window: Duration,
) -> bool {
    let Some(entry) = sessions::pty_cache::entry(session_id) else { return false };
    let waiting_for_its_pane = entry.state.is_some_and(|s| s != PaneState::Dead) && in_boot_grace(session_id, now, boot);
    (waiting_for_its_pane || entry.working_at(now_ms, now, window))
        && entry.current.is_some_and(|k| table.info(k.pid).is_some_and(|i| i.start_time == k.start_time))
}

/// §9 step 5, for the reaper and the possibly-stuck note alike: a
/// session whose pane has stored no events since this daemon's start
/// ([`note_events_stored`]; a hello or a poll is not enough),
/// while the boot grace lasts. Its pane's buffered events are not stored
/// yet, so its silence can't be judged.
pub fn in_boot_grace(session_id: &str, now: Instant, boot: Instant) -> bool {
    !events_heard(session_id) && now.saturating_duration_since(boot) <= BOOT_GRACE
}

/// Is `session_id` a pane session the daemon knows in memory (the reaper
/// ends a dismissed one through [`end_session`])?
pub fn is_pane_session(session_id: &str) -> bool {
    sessions::pty_cache::entry(session_id).is_some()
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
    stale.into_iter().filter(|sid| report_death(sid, reason::SPAWN_FAILED, Which::Child(None)) == Ok(true)).collect()
}

/// One watchdog pass over every session that is not dead.
pub fn check_all(now: Instant, boot: Instant, table: &dyn ProcessTable) -> usize {
    let Some(db) = k2_core::db::try_shared() else { return 0 };
    let unspawned = check_unspawned(k2_core::pane::now_ms()).len();
    // Children that are gone are never a peer again (the cache keeps a
    // dead session's child only while it lives).
    sessions::pty_cache::forget_gone(table);
    let rows = {
        let conn = db.lock();
        sessions::not_dead(&conn).unwrap_or_default()
    };
    unspawned + rows.iter().filter(|r| check_session(&r.session_id, now, boot, table).is_some()).count()
}

/// Daemon boot, **before `ready`**: memory only, so it can neither fail nor
/// wait. Fix the link's start time (the pane-death clock waits
/// [`BOOT_GRACE`] after it) and register the sinks, so no early spawn's pane
/// reaches `/pane/hello` before they hear it. Everything that reads the
/// store is in [`after_ready`].
pub fn register_at_boot() {
    let _ = boot_at();
    sink::register_all();
}

/// What [`after_ready`] started, for a test to wait on. The daemon drops it:
/// nothing on the boot path ever waits for this work.
#[derive(Debug, Default)]
pub struct AfterReady {
    /// The PTY-child reload, then the watchdog's start.
    pub reload: Option<tokio::task::JoinHandle<()>>,
    /// The upgrade audit ([`k2_core::pane::announce::run_at_boot_on`]).
    pub audit: Option<tokio::task::JoinHandle<usize>>,
}

/// Daemon boot, **after `ready`**, spawned and never awaited (nothing
/// before `ready` may fail or delay boot): the reload of the panes'
/// recorded PTY children (one query under the store's lock, the process
/// table read with the lock dropped), then the watchdog; the daily sweep
/// of the command queue; and the upgrade audit (S8b). A store
/// that is locked, damaged or missing delays or fails only these, each
/// logged; a reload that fails is tried again on each watchdog tick, and
/// is done only once it succeeds. Until then a surviving pane is answered 503
/// `not_ready` (it retries), and the Active reaper waits for it
/// ([`wait_for_reload`]).
pub fn after_ready() -> AfterReady {
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        log_debug!("[pane-link] no runtime after ready: no reload, watchdog, sweep or upgrade audit");
        reload_done();
        return AfterReady::default();
    };
    // Carried to the blocking threads: the store this boot reads (in a
    // test, the test's own).
    let db = k2_core::db::try_shared();
    let audit_db = db.clone();
    let boot = boot_at();
    let reload = rt.spawn(async move {
        // Marked done only once a reload succeeds: a failed one (a locked or
        // damaged store, a panic) is tried again on every tick, and until
        // then the surviving panes are answered 503 `not_ready` and the
        // reaper skips them (`awaiting_reload`), never reaping on what it
        // doesn't know.
        let mut loaded = reload_attempt(db.clone()).await;
        // The first look one interval after the start, not at once.
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + WATCH_EVERY, WATCH_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if !loaded {
                loaded = reload_attempt(db.clone()).await;
                if !loaded {
                    continue;
                }
            }
            let _ = tokio::task::spawn_blocking(move || {
                let table = k2_core::proc_ancestry::LiveProcessTable;
                check_all(Instant::now(), boot, &table);
                // PRD §6.3a: one "possibly stuck" note per silent spell,
                // on the window the reaper reads.
                let window = k2_core::app_settings::load().pane_silence_window();
                super::stuck::note_all(k2_core::pane::now_ms(), Instant::now(), window, &table, boot);
            })
            .await;
        }
    });
    let audit = rt.spawn_blocking(move || k2_core::pane::announce::run_at_boot_on(audit_db));
    let spawned = std::thread::Builder::new().name("pane-commands-sweep".into()).spawn(|| {
        std::thread::sleep(SWEEP_FIRST_AFTER);
        loop {
            if let Some(db) = k2_core::db::try_shared() {
                let swept = {
                    let conn = db.lock();
                    k2_core::pane::commands::sweep(&conn, k2_core::pane::now_ms())
                };
                match swept {
                    Ok(swept) => {
                        if swept.deleted > 0 {
                            log_debug!("[pane-link] sweep: {} row(s) past 30 days removed", swept.deleted);
                        }
                        if !swept.failed.is_empty() {
                            log_debug!("[pane-link] sweep: {} command(s) held over 24 h failed", swept.failed.len());
                        }
                        // With the store's guard dropped: the sinks tell
                        // each sender (S4a).
                        for (sid, seq) in &swept.failed {
                            // A message given up at the 7-day ceiling is
                            // withdrawn from a pane that still holds it
                            // (contract 3), never started.
                            withdraw_if_held(sid, *seq);
                        }
                        for (sid, seq) in swept.failed {
                            let session = super::sink::PaneSessionRef { session_id: &sid, pane_run_id: None };
                            super::sink::each("on_settled", &sid, |s| s.on_settled(&session, seq));
                        }
                    }
                    Err(e) => log_debug!("[pane-link] sweep failed: {e}"),
                }
            }
            std::thread::sleep(SWEEP_EVERY);
        }
    });
    if let Err(e) = spawned {
        log_debug!("[pane-link] could not start the command sweep: {e}");
    }
    AfterReady { reload: Some(reload), audit: Some(audit) }
}

/// One reload on a blocking thread; marks the reload done when it
/// succeeded. A failure or a panic is counted and logged, never done.
async fn reload_attempt(db: Option<std::sync::Arc<k2_core::db::DbLock>>) -> bool {
    let ok = match tokio::task::spawn_blocking(move || {
        // S5b: a session stored as stalled shows its owner's stalled line
        // now, from the store, not only once its link stalls again. Before
        // the load, while no pane that outlived the restart can pass the
        // peer check (its child is not in memory yet), so a pane that polls
        // once loaded revives its session and clears the line after this,
        // never before it.
        crate::pane_activity::restore_stalled_from_store();
        reload_pty_cache(db.as_deref(), &k2_core::proc_ancestry::LiveProcessTable)
    })
    .await
    {
        Ok(ok) => ok,
        Err(e) => {
            log_debug!("[pane-link] the reload of the pane sessions' PTY children did not finish ({e}); it is tried again");
            false
        }
    };
    if ok {
        // S4a: the deliveries' worker, once the cache is loaded (its boot
        // reconcile and kept-text scan read it), before the reload is done.
        crate::pane_deliveries::worker::start();
        reload_done();
    } else {
        RELOAD_FAILURES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    ok
}

/// Reloads that failed since this daemon started.
static RELOAD_FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many reloads have failed (tests).
#[doc(hidden)]
pub fn reload_failures() -> usize {
    RELOAD_FAILURES.load(std::sync::atomic::Ordering::SeqCst)
}

/// Panes outlive a daemon restart: their recorded children back into
/// memory (the peer check and the reaper read only that). One query and
/// the memory writes under the store's lock; the children that are gone
/// are forgotten with it dropped. True when the children were loaded.
fn reload_pty_cache(db: Option<&k2_core::db::DbLock>, table: &dyn ProcessTable) -> bool {
    let Some(db) = db else {
        log_debug!("[pane-link] no database after ready: the pane sessions' PTY children were not loaded; tried again");
        return false;
    };
    // A store whose migration 0340 ran without its newer columns lacks
    // them, and every pane-session read fails on it. Say so at once.
    let missing = sessions::missing_columns(&db.lock());
    if !missing.is_empty() {
        let line = format!(
            "[pane-link] ALARM this store ran an earlier build of migration 0340 and lacks {}: reset this test store (its 0340 rows and record) before using the agent pane",
            missing.join(", ")
        );
        log_debug!("{line}");
        eprintln!("{line}");
    }
    let loaded = sessions::load_pty_cache(&db.lock());
    match loaded {
        Ok(n) => {
            let gone = sessions::pty_cache::forget_gone(table);
            log_debug!("[pane-link] {n} pane session(s) with a recorded PTY child ({gone} child(ren) gone)");
            true
        }
        Err(e) => {
            log_debug!("[pane-link] could not load the pane sessions' PTY children: {e}; tried again on the next tick");
            false
        }
    }
}

fn reload_flag() -> &'static (std::sync::atomic::AtomicBool, tokio::sync::Notify) {
    static FLAG: OnceLock<(std::sync::atomic::AtomicBool, tokio::sync::Notify)> = OnceLock::new();
    FLAG.get_or_init(|| (std::sync::atomic::AtomicBool::new(false), tokio::sync::Notify::new()))
}

fn reload_done() {
    let (done, notify) = reload_flag();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    notify.notify_waiters();
}

/// Has the reload of the panes' recorded PTY children finished?
pub fn reload_finished() -> bool {
    reload_flag().0.load(std::sync::atomic::Ordering::SeqCst)
}

/// Is `session_id` a pane session the reload has not answered for yet?
/// Only while the reload is unfinished: a session with a row that is not
/// dead and no entry in memory (this daemon did not record it itself, so it
/// outlived the restart). The Active reaper skips such a session and looks
/// again on its next tick; it never judges it as dead from what it does not
/// know yet. A store that cannot answer counts as one (skipped, never
/// reaped). `conn` is the store the reaper's snapshot already holds.
pub fn awaiting_reload(conn: &rusqlite::Connection, session_id: &str) -> bool {
    if reload_finished() || sessions::pty_cache::entry(session_id).is_some() {
        return false;
    }
    match sessions::get(conn, session_id) {
        Ok(row) => row.is_some_and(|r| r.state != PaneState::Dead),
        Err(e) => {
            log_debug!("[pane-link] session={session_id}: could not read whether it is a pane session before the reload: {e}; the reaper skips it");
            true
        }
    }
}

/// The reload as [`after_ready`] runs it (one query, then the children that
/// are gone forgotten), without the watchdog after it: a test's restart.
#[doc(hidden)]
pub fn reload_for_tests() {
    if reload_pty_cache(k2_core::db::try_shared().as_deref(), &k2_core::proc_ancestry::LiveProcessTable) {
        reload_done();
    }
}

/// The Active reaper's first pass waits for the reload, at most `max`, so it
/// never judges a pane session that outlived the restart before the cache
/// holds it (the order boot had when the reload ran before the reaper
/// started). True when the reload finished.
pub async fn wait_for_reload(max: Duration) -> bool {
    let (done, notify) = reload_flag();
    wait_for_flag(done, notify, max).await
}

/// Wait, at most `max`, for `done`, which its setter sets before it calls
/// `notify.notify_waiters()`. True when it was set.
async fn wait_for_flag(done: &std::sync::atomic::AtomicBool, notify: &tokio::sync::Notify, max: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + max;
    loop {
        // Registered before the check (the long poll's
        // pattern): a `notify_waiters` after the check still wakes it.
        // Tokio's `notified()` already counts from its creation; the
        // `enable` says so in the code rather than in tokio's docs.
        let woken = notify.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if done.load(std::sync::atomic::Ordering::SeqCst) {
            return true;
        }
        if tokio::time::timeout_at(deadline, woken).await.is_err() {
            return done.load(std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// Queue a `withdraw` for a message the sweep failed at the 7-day ceiling,
/// when its pane speaks contract 3 (an older pane never gets one).
fn withdraw_if_held(session_id: &str, seq: u64) {
    let (cmd, contract) = {
        let Some(db) = k2_core::db::try_shared() else { return };
        let conn = db.lock();
        let cmd = k2_core::pane::commands::get(&conn, session_id, seq).ok().flatten();
        let contract = sessions::get(&conn, session_id).ok().flatten().and_then(|s| s.contract_version).unwrap_or(0);
        (cmd, contract)
    };
    let Some(c) = cmd else { return };
    if c.error_kind.as_deref() != Some(k2_core::pane::commands::TURN_NEVER_ENDED) || contract < k5_agent_link::RAW_PURPOSE_SINCE {
        return;
    }
    if let Some(d) = c.delivery_id {
        let _ = k2_core::pane::commands::enqueue(session_id, &k5_agent_link::Command::Withdraw { delivery_id: d });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real child process and its key (pid and start time), as the PTY
    /// child would be recorded.
    #[cfg(unix)]
    fn child() -> (std::process::Child, ProcKey) {
        let c = std::process::Command::new("/bin/sleep").arg("30").spawn().expect("a child");
        let pid = c.id() as i32;
        let info = k2_core::proc_ancestry::LiveProcessTable.info(pid).expect("its process info");
        (c, ProcKey { pid, start_time: info.start_time })
    }

    /// A starting pane session in the store with `key` recorded as its PTY
    /// child, and no live-map entry (a restart that never adopted it).
    #[cfg(unix)]
    fn starting_with(sid: &str, key: ProcKey) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let claim = sessions::mint_claim_in(&conn, sid, k2_core::pane::now_ms()).unwrap();
        sessions::record_pty_for_claim_in(&conn, sid, claim.as_str(), key, k2_core::pane::now_ms()).unwrap();
    }

    /// The no-hello kill's fallback. A session not in the live
    /// map has its recorded child killed by pid, after the start-time check.
    #[cfg(unix)]
    #[test]
    fn the_no_hello_kill_reaches_a_child_outside_the_live_map() {
        use std::os::unix::process::ExitStatusExt;
        let _db = k2_core::db::scoped_for_test();
        let (mut c, key) = child();
        let sid = format!("s-nohello-{}", key.pid);
        starting_with(&sid, key);
        let now = Instant::now();
        note_starting_at(&sid, now - NO_HELLO_AFTER - Duration::from_secs(1));
        assert_eq!(check_session(&sid, now, boot_at(), &k2_core::proc_ancestry::LiveProcessTable), Some(reason::SPAWN_FAILED));
        let status = c.wait().expect("it ends");
        assert_eq!(status.signal(), Some(libc::SIGKILL), "killed by the clock, not run to its end: {status:?}");
    }

    /// A hello that lands between the watchdog's read and the
    /// end keeps the session: it is live, so nothing is ended or killed.
    #[cfg(unix)]
    #[test]
    fn the_no_hello_end_spares_a_session_whose_hello_just_landed() {
        let _db = k2_core::db::scoped_for_test();
        let (mut c, key) = child();
        let sid = format!("s-hellojust-{}", key.pid);
        starting_with(&sid, key);
        k2_core::db::shared().lock().execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = ?1", [&sid]).unwrap();
        assert!(!end_never_hello(&sid, Some(key), &k2_core::proc_ancestry::LiveProcessTable), "a live session is not ended");
        let state: String = k2_core::db::shared().lock().query_row("SELECT state FROM pane_sessions WHERE session_id = ?1", [&sid], |r| r.get(0)).unwrap();
        assert_eq!(state, "live");
        assert!(c.try_wait().expect("try_wait").is_none(), "its child still runs");
        let _ = c.kill();
        let _ = c.wait();
    }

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

    /// The reaper's wait for the reload ends when the reload says it is
    /// done, never at its deadline (tokio's `notified()` counts
    /// `notify_waiters` from its creation).
    #[test]
    fn the_wait_for_the_reload_ends_when_it_is_done_not_at_the_deadline() {
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static NOTIFY: tokio::sync::Notify = tokio::sync::Notify::const_new();
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let setter = std::thread::spawn(|| {
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(1));
                NOTIFY.notify_waiters();
            }
            DONE.store(true, std::sync::atomic::Ordering::SeqCst);
            NOTIFY.notify_waiters();
        });
        let started = std::time::Instant::now();
        assert!(rt.block_on(wait_for_flag(&DONE, &NOTIFY, Duration::from_secs(60))), "done");
        assert!(started.elapsed() < Duration::from_secs(10), "woken by the reload, not the deadline: {:?}", started.elapsed());
        setter.join().unwrap();
    }

    /// A session's end forgets that its events were heard, so the set never
    /// keeps dead sessions.
    #[test]
    fn a_dead_session_is_no_longer_kept_as_heard() {
        let sid = format!("s-r3heard-{}", std::process::id());
        note_events_stored(&sid);
        assert!(events_heard(&sid));
        tell_dead(&sid, None, "a test");
        assert!(!events_heard(&sid), "forgotten at its end");
    }
}
