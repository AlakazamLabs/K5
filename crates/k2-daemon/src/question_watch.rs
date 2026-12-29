//! "Needs you" for a question that no event told of.
//!
//! Claude Code says by a hook when it asks at work, and
//! [`crate::prompt_watch`] watches the end of that. Codex, Gemini, Grok and
//! Hermes say nothing, no CLI does before its start (sign in, trust this
//! folder), and a word can get lost, or come while the daemon was away. Those
//! questions stand on the screen, so an agent's screen is looked at within
//! [`LOOK_EVERY`] of a change, with the reading that holds messages back.
//!
//! - A question counts once the same one has stood for [`STANDS_MS`]. The row
//!   then says that somebody is needed ([`Evidence::ScreenAsks`]).
//! - It is over once it wasn't there on two looks in a row. This holds for a
//!   CLI whose input box K5 can't read, too.
//! - Only what the CLI asks itself: a picture of a question in the transcript
//!   calls nobody ([`prompt_screen::asks_in_place`]).
//! - Whoever typed there shortly before it came, or since, has seen it, and may
//!   have opened it (a menu). It counts once they have left it alone for
//!   [`LEFT_MS`]. Not who only sent a prompt: that turn has begun, and what is
//!   asked in it is news.
//! - Codex, Gemini and Grok say it by their terminal's title as well, whatever
//!   their screen looks like.
//! - Not a shell or another program ([`prompt_screen::reads_questions`]), nor
//!   an agent pane's session, which has its own word for it.
//!
//! Only text K5 has already: nothing is asked of the terminal, nothing of the
//! screen is kept or logged.
//!
//! **Idle costs nothing.** A screen that hasn't changed isn't read again, and
//! the thread sleeps without a clock until some terminal prints or a row
//! changes ([`ring`]); a question that has yet to stand for its time is all it
//! wakes up for by itself.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use k2_core::activity::{prompt_screen, Evidence};
use k2_core::log_debug;
use k2_core::session::SessionId;

use crate::activity_store;

pub(crate) const LOOK_EVERY: Duration = Duration::from_secs(2);

/// How long the same question stands before the row says so.
pub(crate) const STANDS_MS: i64 = 5_000;

/// The same for a question that the row lost while it stands: the first, the
/// second and the third time. After that the row isn't told of it again, so
/// that nothing can make one question ring for ever.
const AGAIN_MS: [i64; 3] = [STANDS_MS, 60_000, 10 * 60_000];

/// The same where a person has typed around it, from their last key on.
pub(crate) const LEFT_MS: i64 = 60_000;

/// Typed this shortly before it was first seen: it may be theirs. Two looks.
const TYPED_BEFORE_MS: i64 = 2 * LOOK_EVERY.as_millis() as i64;

/// The key of a question that only the title tells of.
const BY_TITLE: u64 = 1;

/// An output is noted at most once a second: the last of it can be this much
/// later than its note.
const NOTED_LATE_MS: i64 = 1_200;

#[derive(Default)]
struct Bell {
    running: bool,
    rung: bool,
}

static BELL: Mutex<Bell> = Mutex::new(Bell { running: false, rung: false });
static RINGS: Condvar = Condvar::new();

/// An agent's session, as the look needs it ([`activity_store::to_look_at`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Agent {
    pub session: String,
    pub harness: String,
    /// When a person last typed there.
    pub typed_at: Option<i64>,
    /// Its title says that it asks.
    pub title_asks: bool,
    /// Its row waits on somebody...
    pub waits: bool,
    /// ... and only the screen said so.
    pub by_screen: bool,
    /// When its terminal last printed something.
    pub output_at: Option<i64>,
}

struct Seen {
    key: u64,
    since: i64,
    /// The row was told of it.
    told: bool,
    /// Not there on the last look.
    gone: bool,
    /// How long it has to stand from `since` on.
    stands: i64,
    /// How often the row lost it.
    lost: usize,
}

impl Seen {
    fn new(key: u64, since: i64, told: bool) -> Seen {
        Seen { key, since, told, gone: false, stands: STANDS_MS, lost: 0 }
    }
}

/// What the row is to hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    Asks(i64),
    Over,
}

#[derive(Default)]
struct Looks(HashMap<String, Seen>);

impl Looks {
    /// One look at agent `a`; `shown`: the question on its screen, by its key.
    fn look(&mut self, a: &Agent, shown: Option<u64>, now: i64) -> Option<Says> {
        let Some(key) = shown else {
            // One look may fall between two pictures.
            let known = || Seen::new(0, now, false);
            match self.0.get_mut(&a.session) {
                Some(seen) if !seen.gone => seen.gone = true,
                None if a.by_screen => self.0.entry(a.session.clone()).or_insert_with(known).gone = true,
                _ => {
                    self.0.remove(&a.session);
                    return a.by_screen.then_some(Says::Over);
                }
            }
            return None;
        };
        // A row that waits already when it is first seen waits for this one: a
        // message was held at it, or it was asked before a restart.
        let first = || Seen::new(key, now, a.waits);
        let seen = self.0.entry(a.session.clone()).or_insert_with(first);
        if seen.key != key {
            *seen = Seen::new(key, now, false);
        }
        seen.gone = false;
        // It still stands and the row waits no more: something older was read
        // late (a transcript that is found only now), or somebody else's work
        // counted. It is told again, once it has stood for its time from here.
        if seen.told && !a.waits {
            let Some(stands) = AGAIN_MS.get(seen.lost) else { return None };
            (seen.since, seen.told, seen.stands) = (now, false, *stands);
            seen.lost += 1;
        }
        // An event told of it: that row knows better than this look.
        if a.waits && !a.by_screen {
            seen.told = true;
        }
        if seen.told || now < stands_at(seen, a.typed_at) {
            return None;
        }
        seen.told = true;
        Some(Says::Asks(seen.since))
    }
}

impl Looks {
    /// When the question of `a` needs another look with nothing new on its
    /// screen; `None`: it doesn't.
    fn due(&self, a: &Agent) -> Option<i64> {
        let seen = self.0.get(&a.session)?;
        if seen.gone {
            return Some(0);
        }
        (!seen.told).then(|| stands_at(seen, a.typed_at))
    }
}

/// From when on the question `seen` counts.
fn stands_at(seen: &Seen, typed_at: Option<i64>) -> i64 {
    let since = seen.since;
    let around = typed_at.filter(|t| *t >= since - TYPED_BEFORE_MS);
    around.map_or(since + seen.stands, |t| t.max(since) + seen.stands.max(LEFT_MS))
}

/// There is an agent, a terminal printed something, or a row changed. Costs a
/// lock. Never called with the activity store locked.
pub(crate) fn ring() {
    // Tests look by themselves.
    if cfg!(test) {
        return;
    }
    let mut bell = BELL.lock().unwrap_or_else(|p| p.into_inner());
    bell.rung = true;
    if bell.running {
        RINGS.notify_one();
        return;
    }
    match std::thread::Builder::new().name("question-watch".into()).spawn(run) {
        Ok(_) => bell.running = true,
        Err(e) => log_debug!("[question-watch] did not start: {e}"),
    }
}

fn run() {
    let mut watch = Watch::default();
    loop {
        // What rang comes with more of the same: one look for all of it.
        std::thread::sleep(LOOK_EVERY);
        BELL.lock().unwrap_or_else(|p| p.into_inner()).rung = false;
        let next = watch.round(&activity_store::to_look_at(), now_ms());
        let bell = BELL.lock().unwrap_or_else(|p| p.into_inner());
        match next.map(|at| Duration::from_millis(u64::try_from(at - now_ms()).unwrap_or(0))) {
            None => drop(RINGS.wait_while(bell, |b| !b.rung)),
            Some(wait) if wait > LOOK_EVERY => drop(RINGS.wait_timeout_while(bell, wait - LOOK_EVERY, |b| !b.rung)),
            Some(_) => {}
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What the thread keeps from one round to the next.
#[derive(Default)]
struct Watch {
    looks: Looks,
    /// When each screen was last read, and the question on it then.
    read: HashMap<String, (i64, Option<u64>)>,
    /// Tests: how many screens were read.
    reads: usize,
}

impl Watch {
    /// One round over `agents`. When the next one is due, if nothing rings:
    /// `None`: never.
    fn round(&mut self, agents: &[Agent], now: i64) -> Option<i64> {
        self.looks.0.retain(|s, _| agents.iter().any(|a| a.session == *s));
        self.read.retain(|s, _| agents.iter().any(|a| a.session == *s));
        let mut next: Option<i64> = None;
        for a in agents {
            let printed_until = a.output_at.map(|t| t + NOTED_LATE_MS);
            let known = self.read.get(&a.session).copied().filter(|(at, _)| printed_until.is_none_or(|p| *at > p));
            let shown = match known {
                Some((_, shown)) => shown.filter(|k| *k != BY_TITLE).or_else(|| by_title(a)),
                None => {
                    self.reads += 1;
                    let shown = question_on(a);
                    self.read.insert(a.session.clone(), (now, shown));
                    shown
                }
            };
            pass(&mut self.looks, a, shown, now);
            // Read while it may still have been printing: once more.
            let again = printed_until.filter(|p| now <= *p);
            next = next.into_iter().chain(again).chain(self.looks.due(a)).min();
        }
        next
    }
}

fn pass(looks: &mut Looks, a: &Agent, shown: Option<u64>, now: i64) {
    match looks.look(a, shown, now) {
        Some(Says::Asks(since)) => {
            log_debug!("[question-watch] session={} a question has stood on its screen for {} s and no event told of it", a.session, (now - since) / 1000);
            activity_store::apply(&a.session, Evidence::ScreenAsks(since));
        }
        Some(Says::Over) => activity_store::apply(&a.session, Evidence::Prompt(None)),
        None => {}
    }
}

/// The question `a`'s CLI asks now, by its key.
fn question_on(a: &Agent) -> Option<u64> {
    let live = crate::session_lookup::lookup_by_session_id(&SessionId::parse(&a.session)?)?;
    if !live.is_child_alive() {
        return None;
    }
    let rows = crate::workspace_msg::screen_as_last_drawn(&live);
    if prompt_screen::asks_in_place(&a.harness, &rows) {
        return Some(prompt_screen::prompt_key(&rows));
    }
    by_title(a)
}

fn by_title(a: &Agent) -> Option<u64> {
    a.title_asks.then_some(BY_TITLE)
}

#[cfg(all(test, unix))]
#[path = "question_watch_tests.rs"]
mod tests;
