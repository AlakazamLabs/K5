//! Tells the admin agent, once, when an agent's or a sidecar's terminal
//! needs somebody.
//!
//! The rows of the activity store say that a session waits on a person
//! ([`waits_now`] is called for each change): "Needs you". Only a terminal's
//! row does; a card, a Thread question or a ticket never makes one. When
//! one comes on, the admin agent that answers (its second switch on) is sent
//! one line with that session's address; when it goes off, nothing more.
//! The person sees "Needs you" all the same, at once.
//!
//! One thread, only while an agent has the switch: once a second while a
//! session needs somebody, else asleep until woken.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::admin_agent as core;
use k2_core::log_debug;
use k2_core::session::SessionId;

use super::{book, told};

const LOOK_EVERY: Duration = Duration::from_secs(1);
const IDLE_EVERY: Duration = Duration::from_secs(30);

/// Unix milliseconds that never go back while the daemon runs, whatever is
/// done to the computer's clock: every limit here is measured with it.
pub(crate) fn now_ms() -> i64 {
    #[cfg(test)]
    if let Some(t) = clock::get() {
        return t;
    }
    static START: OnceLock<(Instant, i64)> = OnceLock::new();
    let (at, unix) = START.get_or_init(|| (Instant::now(), chrono::Utc::now().timestamp_millis()));
    unix + i64::try_from(at.elapsed().as_millis()).unwrap_or(i64::MAX / 2)
}

/// Tests: the time this thread reads.
#[cfg(test)]
pub(crate) mod clock {
    use std::cell::Cell;

    thread_local! {
        static NOW: Cell<Option<i64>> = const { Cell::new(None) };
    }

    pub fn get() -> Option<i64> {
        NOW.with(Cell::get)
    }

    pub fn set(t: Option<i64>) {
        NOW.with(|n| n.set(t));
    }
}

/// What a look needs of the server (faked in tests).
pub(crate) trait World {
    /// The sessions whose "Needs you" is on, and when each asked.
    fn waiting(&self) -> Vec<(String, Option<i64>)>;
    /// The admin agent that answers now.
    fn admin(&self) -> Option<String>;
    /// The agent whose main chat or sidecar `session` is.
    fn workspace_of(&self, session: &str) -> Option<String>;
    fn may_answer(&self, admin: &str, workspace: &str) -> bool;
    /// Did a person type there just now? They go first, and are not told on.
    fn person_types(&self, session: &str) -> bool;
    /// What the session asks for, if only a person gives it.
    fn persons(&self, workspace: &str, session: &str) -> Option<&'static str>;
    /// Send the message about `who` (the sessions `sessions`); `then`: did
    /// it reach the admin agent?
    fn tell(&self, admin: &str, who: Vec<told::Who>, then: Box<dyn FnOnce(bool) + Send>);
}

/// One look. True while somebody is needed.
pub(crate) fn pass(world: &dyn World) -> bool {
    let waiting = world.waiting();
    let Some(admin) = world.admin() else { return false };
    // Only the sessions it answers for; one it doesn't is never told of.
    let ours: Vec<(String, Option<i64>, String)> = waiting.iter().filter_map(|(s, at)| world.workspace_of(s).filter(|w| world.may_answer(&admin, w)).map(|w| (s.clone(), *at, w))).collect();
    let sessions: Vec<(String, Option<i64>)> = ours.iter().map(|(s, at, _)| (s.clone(), *at)).collect();
    let new = book::not_told_yet(&admin, &sessions, &|s| world.person_types(s), now_ms());
    let who: Vec<told::Who> = ours
        .iter()
        .filter_map(|(s, _, w)| {
            let due = new.iter().find(|d| d.session == *s)?;
            let persons = world.persons(w, s);
            // Of a person's own the admin agent is told, and not reminded.
            (persons.is_none() || !due.again).then(|| told::Who { persons, again: due.again, ..told::who(w, s) })
        })
        .collect();
    if !who.is_empty() {
        // Told only once the message is in: else at the next look again.
        let me = admin.clone();
        world.tell(&admin, who, Box::new(move |reached| book::delivered(&me, &new, reached, now_ms())));
    }
    !ours.is_empty()
}

pub(crate) struct Live;

/// The agent that answers other agents' questions: the server's own when its
/// switch is on, else the one that has been an admin agent the longest.
pub(crate) fn chosen() -> Option<String> {
    if !core::questions::ready() {
        return None;
    }
    let db = k2_core::db::try_shared()?;
    let conn = db.lock();
    core::who_answers(&conn).map(|(id, _)| id)
}

impl World for Live {
    fn waiting(&self) -> Vec<(String, Option<i64>)> {
        crate::activity_store::asked_sessions()
    }

    fn admin(&self) -> Option<String> {
        chosen()
    }

    fn workspace_of(&self, session: &str) -> Option<String> {
        super::agent_of(&SessionId::parse(session)?)
    }

    fn may_answer(&self, admin: &str, workspace: &str) -> bool {
        super::may_be_answered_by(admin, workspace)
    }

    fn person_types(&self, session: &str) -> bool {
        super::person_types(session)
    }

    fn persons(&self, workspace: &str, session: &str) -> Option<&'static str> {
        super::hands::persons(workspace, session)
    }

    fn tell(&self, admin: &str, who: Vec<told::Who>, then: Box<dyn FnOnce(bool) + Send>) {
        told::send(admin, told::message(&who), then);
    }
}

#[derive(Default)]
struct Loop {
    running: bool,
    woken: bool,
}

fn cell() -> &'static (Mutex<Loop>, Condvar) {
    static C: OnceLock<(Mutex<Loop>, Condvar)> = OnceLock::new();
    C.get_or_init(Default::default)
}

/// A session waits on somebody, an agent got the switch or lost it, or the
/// daemon started: look now. Costs nothing in a build without the switch.
/// Never called with the activity store or the database locked.
pub(crate) fn waits_now() {
    if !core::questions::ready() || cfg!(test) {
        return;
    }
    let (state, cv) = cell();
    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
    st.woken = true;
    if st.running {
        cv.notify_one();
        return;
    }
    // In the daemon's runtime: a message to an agent needs it.
    match crate::rt::spawn("admin-agent-questions", run) {
        Ok(_) => st.running = true,
        Err(e) => log_debug!("ERROR [admin-agent] questions aren't watched: {e}"),
    }
}

fn run() {
    loop {
        let open = catch_unwind(AssertUnwindSafe(|| pass(&Live))).unwrap_or_else(|_| {
            log_debug!("ERROR [admin-agent] a look at who needs somebody failed");
            false
        });
        let admin = chosen();
        let (state, cv) = cell();
        let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
        if admin.is_none() && !st.woken {
            st.running = false;
            return;
        }
        if !st.woken {
            let wait = if open { LOOK_EVERY } else { IDLE_EVERY };
            st = cv.wait_timeout_while(st, wait, |s| !s.woken).unwrap_or_else(|p| p.into_inner()).0;
        }
        st.woken = false;
    }
}
