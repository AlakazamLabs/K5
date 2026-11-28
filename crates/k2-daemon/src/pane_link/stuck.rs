//! The "possibly stuck" note (§6.3a; S5b).
//!
//! A pane session with a turn in flight whose newest event is older than
//! the silence window (the person's setting, at least an hour) is possibly
//! stuck: not working, so the need clock applies to it again. The pane
//! watchdog's pass (every 5 s, after `death::check_all`) posts one note in
//! the session's Thread for each silent spell:
//!
//! - **The rule** is [`sessions::pty_cache::Entry::possibly_stuck_at`], the
//!   twin of the reaper's `working_at` on the same clocks, so the note and
//!   the reaper never disagree. It reads memory; the PTY child must still
//!   be alive.
//! - **Once per spell.** A spell is named by its start, the newest event's
//!   stored time. The Thread is resolved first; a session whose Thread
//!   can't be found yet is tried again next pass. Then the store's mark
//!   (`stuck_noted_since`) is set by a compare-and-set, so a spell is
//!   noted at most once, a restart never notes it again, and a new event
//!   starts a new spell with its own note. A post that fails clears the
//!   mark, so the next pass tries again; a daemon that stops between the
//!   mark and the post loses that note (at most once). A re-hello's
//!   snapshot moves no clock (`routes` marks a batch that only
//!   re-announces), so one silence is never noted twice and a pane that
//!   keeps re-sending its hello still gets its note one window after its
//!   last real event.
//! - **After a start** the pass waits, as the reaper does, until the
//!   session's pane has said hello since this boot or the boot grace has
//!   passed: the events it buffered while the daemon was down are not
//!   stored yet.
//! - **The address** is the session's own Thread, decided here from the
//!   session (its workspace from its key or tab row), never by the agent:
//!   a tab's (a sidecar's) own pane-keyed Thread, else the workspace's
//!   pinned one (the pinned chat, a heartbeat's lane).
//! - **Never to App guests.** Guests may read a room's pinned Thread, and
//!   a K2 note there has no audience of its own, so a note bound for the
//!   pinned Thread of a room any guest can read (`thread:read`, by a token
//!   or a grant) is not posted: its spell is marked noted, so it isn't
//!   tried again, and the person still sees the possibly-stuck line in the
//!   pane and the strip. A tab's own Thread is never a guest's.
//! - **The words** are fixed: from the system, the time the silence
//!   started, never edited. Recovery posts nothing.
//!
//! The watchdog (`watchdog.rs`) skips pane sessions, so this note is the
//! only cover for an accepted turn that goes silent.

use std::time::{Duration, Instant};

use k2_core::agent_hooks::owner::ProcessTable;
use k2_core::log_debug;
use k2_core::pane::sessions;

/// The note's system notice code.
pub const NOTICE_CODE: &str = "pane.possibly_stuck";

/// One pass: every possibly stuck pane session whose spell is not noted
/// yet gets its note. `boot`: this daemon's start (the boot grace).
/// Returns the sessions noted.
pub fn note_all(now_ms: i64, now: Instant, window: Duration, table: &dyn ProcessTable, boot: Instant) -> Vec<String> {
    let mut noted = Vec::new();
    backoff().prune(|sid| sessions::pty_cache::entry(sid).is_some());
    for (sid, entry) in sessions::pty_cache::possibly_stuck_unnoted(now_ms, now, window) {
        if super::death::in_boot_grace(&sid, now, boot) || backoff().waiting(&sid, now) {
            continue;
        }
        let alive = entry.current.is_some_and(|k| table.info(k.pid).is_some_and(|i| i.start_time == k.start_time));
        let Some(since) = entry.last_event_at_ms.filter(|_| alive) else { continue };
        // The Thread first: nothing is marked for a note that can't be
        // posted yet; the next pass tries again.
        let addr = match note_to(&sid) {
            NoteTo::Thread(addr) => Some(addr),
            NoteTo::Skip(_) => None,
            NoteTo::NotYet => {
                log_debug!("[pane-link] session={sid}: possibly stuck, but its Thread is not known yet; tried again next pass");
                continue;
            }
        };
        let Some(db) = k2_core::db::try_shared() else { break };
        let marked = {
            let conn = db.lock();
            sessions::mark_stuck_noted(&conn, &sid, since, now_ms)
        };
        match marked {
            Ok(true) => {}
            Ok(false) => {
                // Noted before (a restart), or the spell just ended.
                sessions::pty_cache::note_stuck_noted(&sid, since);
                continue;
            }
            Err(e) => {
                log_debug!("[pane-link] session={sid}: could not mark the possibly-stuck spell: {e}; tried again next pass");
                continue;
            }
        }
        let Some(addr) = addr else {
            // Marked, never posted: App guests can read that Thread.
            sessions::pty_cache::note_stuck_noted(&sid, since);
            log_debug!("[pane-link] session={sid}: possibly stuck; no note, since App guests can read its workspace's Thread");
            continue;
        };
        // Off the store's lock.
        let notice = k2_core::overlay::SystemNotice::info(NOTICE_CODE);
        match crate::overlay_routes::post_k2_note(&addr, &words(since, now_ms), "thread", notice) {
            Ok(_) => {
                backoff().clear(&sid);
                sessions::pty_cache::note_stuck_noted(&sid, since);
                log_debug!("[pane-link] session={sid}: possibly stuck; its one note for this spell is posted");
                noted.push(sid);
            }
            Err(e) => {
                // Not posted: the mark goes, so it is tried again, after a
                // wait that doubles with each failure.
                let cleared = sessions::clear_stuck_noted(&db.lock(), &sid, since);
                let wait = backoff().failed(&sid, now);
                log_debug!("[pane-link] session={sid}: the possibly-stuck note was not posted: {e}; tried again in {}s ({cleared:?})", wait.as_secs());
            }
        }
    }
    noted
}

/// The first wait after a note that could not be posted; each further
/// failure doubles it, up to [`BACKOFF_MAX`].
pub const BACKOFF_FIRST: Duration = Duration::from_secs(10);
/// The longest wait between tries.
pub const BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);

/// When each session's failed note may be tried again (memory only).
#[derive(Default)]
pub struct Backoff {
    next: std::collections::HashMap<String, (Instant, Duration)>,
}

impl Backoff {
    /// A failure at `now`: the wait until the next try (doubled each time).
    pub fn failed(&mut self, sid: &str, now: Instant) -> Duration {
        let wait = self.next.get(sid).map_or(BACKOFF_FIRST, |(_, w)| (*w * 2).min(BACKOFF_MAX));
        self.next.insert(sid.to_owned(), (now + wait, wait));
        wait
    }

    /// Still waiting at `now`?
    pub fn waiting(&self, sid: &str, now: Instant) -> bool {
        self.next.get(sid).is_some_and(|(at, _)| now < *at)
    }

    /// Posted: no more waiting.
    pub fn clear(&mut self, sid: &str) {
        self.next.remove(sid);
    }

    /// Forget every session `known` says is gone, so the map
    /// never keeps a dead session's wait.
    pub fn prune(&mut self, known: impl Fn(&str) -> bool) {
        self.next.retain(|sid, _| known(sid));
    }

    /// Tests: how many sessions it holds a wait for.
    pub fn len(&self) -> usize {
        self.next.len()
    }

    /// Tests: does it hold none?
    pub fn is_empty(&self) -> bool {
        self.next.is_empty()
    }
}

fn backoff() -> std::sync::MutexGuard<'static, Backoff> {
    static B: std::sync::OnceLock<std::sync::Mutex<Backoff>> = std::sync::OnceLock::new();
    B.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Where a session's note goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteTo {
    /// The Thread at this address.
    Thread(String),
    /// Nowhere, and why: the note is the owner's business alone.
    Skip(&'static str),
    /// Not known yet: tried again next pass.
    NotYet,
}

/// The session's own Thread: a tab's (a sidecar's) own pane-keyed Thread,
/// from its tab row, never the workspace's pinned one; else (the pinned
/// chat, a heartbeat's lane, a session classified as neither) its
/// workspace's pinned Thread, unless an App guest can read that room's
/// Thread.
pub fn note_to(session_id: &str) -> NoteTo {
    use k2_core::workspace_session_handles as h;
    let Some(db) = k2_core::db::try_shared() else { return NoteTo::NotYet };
    let (project_id, tab) = {
        let conn = db.lock();
        let Some((project_id, agent)) = crate::pane_activity::project_of_session(&conn, session_id) else { return NoteTo::NotYet };
        if h::is_tab_agent_name(&agent) {
            let addr = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, &agent).ok().flatten().and_then(|t| {
                let key = h::conversation_key_for(t.session_id.as_deref(), &t.pane_group_id);
                let handle = h::handle_for_session(&conn, &project_id, &key, t.session_id.as_deref()).ok()?;
                let name = h::workspace_address_name(&conn, &project_id).ok()?;
                Some(h::format_address(&name, Some(&handle)))
            });
            (project_id, Some(addr))
        } else {
            (project_id, None)
        }
    };
    match tab {
        Some(Some(addr)) => return NoteTo::Thread(addr),
        Some(None) => return NoteTo::NotYet,
        None => {}
    }
    if let Some(addr) = crate::cell_identity::sidecar_thread_addr(&project_id, session_id) {
        return NoteTo::Thread(addr);
    }
    match k2_core::skin::room_thread_readable_by_guests(&project_id) {
        Ok(false) => NoteTo::Thread(crate::caller_who::ws_handle(&project_id)),
        Ok(true) => NoteTo::Skip("App guests can read the workspace's Thread"),
        Err(e) => {
            log_debug!("[pane-link] session={session_id}: could not tell whether App guests read its workspace's Thread: {e}");
            NoteTo::NotYet
        }
    }
}

/// The note, with the time the silence started on this server's clock (the
/// day too when it began on another day).
pub fn words(since_ms: i64, now_ms: i64) -> String {
    format!(
        "This agent hasn’t sent anything since {}, so it may be stuck. It’s still running, and nothing will stop it for being quiet. Open its pane to check on it.",
        clock(since_ms, now_ms)
    )
}

fn clock(since_ms: i64, now_ms: i64) -> String {
    use chrono::TimeZone;
    let local = |ms: i64| chrono::Local.timestamp_millis_opt(ms).single();
    match (local(since_ms), local(now_ms)) {
        (Some(s), Some(n)) if s.date_naive() == n.date_naive() => s.format("%-H:%M").to_string(),
        (Some(s), _) => s.format("%a %-H:%M").to_string(),
        (None, _) => "a while ago".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A note that keeps failing waits longer each time, up to five minutes,
    /// and a post that works ends the wait.
    #[test]
    fn a_failing_note_backs_off_doubling_to_a_cap() {
        let mut b = Backoff::default();
        let t0 = Instant::now();
        assert!(!b.waiting("s", t0));
        let waits: Vec<u64> = (0..7).map(|_| b.failed("s", t0).as_secs()).collect();
        assert_eq!(waits, [10, 20, 40, 80, 160, 300, 300]);
        assert!(b.waiting("s", t0 + Duration::from_secs(299)) && !b.waiting("s", t0 + Duration::from_secs(300)));
        b.clear("s");
        assert!(!b.waiting("s", t0));
        assert_eq!(b.failed("s", t0), BACKOFF_FIRST, "a new run of failures starts short");
    }

    /// A session that is gone loses its wait; a known one keeps
    /// it.
    #[test]
    fn a_gone_sessions_wait_is_pruned() {
        let mut b = Backoff::default();
        let t0 = Instant::now();
        b.failed("gone", t0);
        b.failed("here", t0);
        b.prune(|sid| sid == "here");
        assert_eq!(b.len(), 1);
        assert!(b.waiting("here", t0) && !b.waiting("gone", t0));
        b.prune(|_| false);
        assert!(b.is_empty());
    }
}
