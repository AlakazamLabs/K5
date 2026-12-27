//! What a session read last (the Steward's condition a, 12-04): a K5 Admin
//! Agent loosens another agent's access only on its own person's words or
//! its accepted policy, never on content it reads (mail, tickets, App
//! guests, web pages, files, other agents' messages, other servers).
//!
//! A line counts as its person's only when the Thread's compose arm marks
//! it so ([`as_person`]; S2): the person's own post from the compose bar
//! (unbound, no widget origin) by the agent's own person
//! ([`is_agents_person`]). Card answers, Members' `/cli/thread` posts,
//! widgets, guests and K2's own lines never are, whatever any env switch
//! says. Every other line, and every untrusted one, is reader content.
//!
//! How the record stays true:
//!
//! - Each session has a generation that moves with every write into it.
//!   A [`Delivery`] records `Reader` and moves the generation before any of
//!   its bytes go in; every other write into the session
//!   (`LiveSession::write`, a /v1 sandbox's prompt, a stop key, a pane's
//!   command: [`wrote`]) does the same. A person's own keys in an open pane
//!   (the grid socket) are not reader content and leave the record alone.
//! - The delivery's own later writes (its Returns) keep its generation.
//! - `Person{msg}` is set only when that delivery's text step is accepted
//!   ([`Delivery::text_in`]), only for the post it carries, and only while
//!   the generation is still the one it took: anything else that went in
//!   meanwhile leaves `Reader`.
//! - A retry that types no text (its Returns only: [`Delivery::resume`])
//!   keeps `Person{msg}` only when that is still its own post's record with
//!   nothing since; else it records `Reader`. It never sets `Person`.
//!
//! [`person_line`] gives that post's Thread message id for the record.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

/// What a session read last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// Its person's own words on its Thread (that post's id).
    Person { msg: String },
    /// Anything else.
    Reader,
}

/// What a session read last, with the Thread post the delivery carried
/// (`None` for a line no post carried) and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub input: Input,
    pub post: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone)]
struct Last {
    record: Record,
    /// Moves with every write into the session but its open delivery's own.
    gen: u64,
}

thread_local! {
    static PERSON: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The delivery this thread is typing now: its session and generation.
    static OPEN: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
}

static LAST: Mutex<Option<HashMap<String, Last>>> = Mutex::new(None);

fn with_last<R>(f: impl FnOnce(&mut HashMap<String, Last>) -> R) -> R {
    let mut g = LAST.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(HashMap::new))
}

/// Is `author` workspace `ws`'s own person, at the right role? Its
/// principal login when one is set; else the owner (the owner token or an
/// Owner login). Never a guest, an Admin or Member who isn't its person,
/// or an agent. Never anyone's watch (pair.child.v1), its principal's or the
/// owner's included: it reads and writes as a Member.
pub(crate) fn is_agents_person(ws: &str, author: Option<&k2_core::overlay::doc::PostAuthor>) -> bool {
    let Some(a) = author else { return false };
    if k2_core::terminal::write_floor::as_watch() {
        return false;
    }
    // K2's own lines (`kind: system`, login `k2`: a delivery notice, the
    // bypass stop notice, a reminder) are never a person's words, whatever
    // login an agent's principal names (the Steward, 12-05).
    if a.kind == k2_core::overlay::doc::AUTHOR_SYSTEM {
        return false;
    }
    let principal: Option<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT principal_login FROM projects WHERE id = ?1", [ws], |r| r.get::<_, Option<String>>(0)).ok().flatten()
    };
    let principal = principal.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    match a.kind.as_str() {
        k2_core::overlay::doc::AUTHOR_OWNER => principal.is_none(),
        k2_core::overlay::doc::AUTHOR_USER => match principal {
            Some(p) => p == a.login,
            None => k2_core::connect_users::role_for_user(&a.login) == Some(k2_core::connect_users::Role::Owner),
        },
        _ => false,
    }
}

/// Run `f` (the compose arm's delivery of the person's own post `msg`)
/// with the lines it types in marked as the person's.
pub(crate) fn as_person<R>(msg: &str, f: impl FnOnce() -> R) -> R {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            let before = self.0.take();
            PERSON.with(|p| *p.borrow_mut() = before);
        }
    }
    let _reset = Reset(PERSON.with(|p| p.borrow_mut().replace(msg.to_string())));
    f()
}

/// The post the current work types in for its person ([`as_person`]): a
/// held line keeps it, and is typed in under it later.
pub(crate) fn current_person() -> Option<String> {
    PERSON.with(|p| p.borrow().clone())
}

/// One delivery into a session, open while its steps are typed in.
pub(crate) struct Delivery {
    session: String,
    gen: u64,
    /// The post whose words its text step carries, when they are its
    /// person's (never for an untrusted line).
    person: Option<String>,
    before: Option<(String, u64)>,
}

impl Delivery {
    /// A delivery that types its text: `Reader` is recorded, and the
    /// session's generation moves, before any of its bytes go in.
    pub(crate) fn begin(session: &str, untrusted: bool) -> Delivery {
        let person = if untrusted { None } else { current_person() };
        // The Thread post this send carries (a held one's own, on release).
        let post = crate::held_messages::thread_now().map(|t| t.doc_id).or_else(|| person.clone());
        let gen = with_last(|m| {
            let e = m.entry(session.to_string()).or_insert_with(|| Last { record: Record { input: Input::Reader, post: None, at: 0 }, gen: 0 });
            e.gen += 1;
            e.record = Record { input: Input::Reader, post, at: now() };
            e.gen
        });
        Delivery::open(session, gen, person)
    }

    /// A retry that types no text (the Returns its text still owes): what
    /// its own delivery left stays only while it is still its own post's
    /// `Person` record with nothing written since; else `Reader`, as for
    /// any delivery. It never sets `Person`.
    pub(crate) fn resume(session: &str, untrusted: bool) -> Delivery {
        let person = if untrusted { None } else { current_person() };
        let kept = with_last(|m| match (m.get(session), person.as_deref()) {
            (Some(l), Some(msg)) if matches!(&l.record.input, Input::Person { msg: own } if own == msg) => Some(l.gen),
            _ => None,
        });
        match kept {
            Some(gen) => Delivery::open(session, gen, None),
            None => Delivery::begin(session, true),
        }
    }

    fn open(session: &str, gen: u64, person: Option<String>) -> Delivery {
        let before = OPEN.with(|o| o.borrow_mut().replace((session.to_string(), gen)));
        Delivery { session: session.to_string(), gen, person, before }
    }

    /// Its text step was accepted: its person's words, if they are, and
    /// only while nothing else went into the session since it began.
    pub(crate) fn text_in(&self) {
        let Some(msg) = self.person.clone() else { return };
        with_last(|m| {
            if let Some(l) = m.get_mut(&self.session).filter(|l| l.gen == self.gen) {
                l.record.input = Input::Person { msg };
                l.record.at = now();
            }
        });
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        let before = self.before.take();
        OPEN.with(|o| *o.borrow_mut() = before);
    }
}

/// Bytes are about to go into `session` (any writer but a person's own
/// keys in an open pane): unless they are the open delivery's own, the
/// session read reader content, and its generation moves.
pub(crate) fn wrote(session: &str) {
    let open = OPEN.with(|o| o.borrow().clone());
    with_last(|m| {
        let Some(e) = m.get_mut(session) else { return };
        if open.as_ref().is_some_and(|(s, g)| s == session && *g == e.gen) {
            return;
        }
        e.gen += 1;
        e.record = Record { input: Input::Reader, post: None, at: now() };
    });
}

/// `session` is given content from elsewhere that no delivery types in
/// (another agent's screen, an answer to its question): reader content, also
/// for a session nothing was typed into yet.
pub(crate) fn reads_elsewhere(session: &str) {
    drop(Delivery::begin(session, true));
}

/// What `session` read last, and when; `None` when nothing was typed in.
pub fn last(session: &str) -> Option<(Input, i64)> {
    record(session).map(|r| (r.input, r.at))
}

/// [`last`] with the Thread post its delivery carried.
pub fn record(session: &str) -> Option<Record> {
    with_last(|m| m.get(session).map(|l| l.record.clone()))
}

/// The post id when the last thing `session` read is its person's own
/// words from the compose bar; else `None`.
pub fn person_line(session: &str) -> Option<String> {
    match record(session)?.input {
        Input::Person { msg } => Some(msg),
        Input::Reader => None,
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Tests: set what `session` read last.
#[cfg(test)]
pub(crate) fn set_for_tests(session: &str, input: Input) {
    with_last(|m| {
        let e = m.entry(session.to_string()).or_insert_with(|| Last { record: Record { input: Input::Reader, post: None, at: 0 }, gen: 0 });
        e.gen += 1;
        e.record = Record { input, post: None, at: now() };
    });
}

#[cfg(test)]
#[path = "provenance_tests.rs"]
mod tests;
