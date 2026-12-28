//! An admin agent types in the terminal of an agent it looks after, at any
//! time and whatever it finds there. What holds it is not when, but what:
//!
//! 1. **The terminal it read.** The same session with the same program in
//!    front, read within [`READ_LASTS`], and what is asked there now is what
//!    was asked then: another question, one that came since, or one that is
//!    gone means reading again.
//! 2. **Why**, in the record before the first key.
//! 3. **Not what is a person's** ([`super::theirs`]).
//! 4. **Nobody's half-written text**: no key while a person types there, and no
//!    text into an input box that holds what a person began.
//!
//! One write answers one question: keys that only move, then one that takes;
//! or a text, which is pasted where a question stands, so that no letter of it
//! is a key there. Before its Enter the screen is looked at again.
//!
//! Rights come first, before anything is said about the terminal
//! ([`its_terminal`]).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use k2_core::activity::prompt_screen::{self, ScreenSays};
use k2_core::brand::CLI_NAME;
use k2_core::session::SessionId;
use parking_lot::Mutex;

use super::theirs::{self, Whose};
use super::{may_be_answered_by, may_manage};
use crate::admin_agent::Refusal;
use crate::cli_response::CliResponse;
use crate::session_lookup::LiveSession;

/// How long a read lasts for typing.
pub(crate) const READ_LASTS: Duration = Duration::from_secs(10 * 60);
/// Reads kept, at most.
const READS: usize = 512;

/// What stood in a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stands {
    /// The process group in front, where the system says it.
    front: Option<i32>,
    /// The question that is asked: by its key, else by when it was asked.
    question: Option<Question>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Screen(u64),
    /// Only its row knows of it.
    Row(i64),
}

static READ: Mutex<Option<HashMap<(String, SessionId), (Stands, Instant)>>> = Mutex::new(None);

fn stands(live: &LiveSession, harness: &str, rows: &[String]) -> Stands {
    let on_screen = (prompt_screen::read(harness, rows) == ScreenSays::Prompt).then(|| Question::Screen(prompt_screen::prompt_key(rows)));
    let by_row = || crate::activity_store::with_row(&live.session_id().to_string(), |r| r.asked_at()).flatten().map(Question::Row);
    Stands { front: crate::terminal_front::group(&live.0), question: on_screen.or_else(by_row) }
}

fn harness_of(live: &LiveSession) -> String {
    crate::activity_store::harness_for(live.command().as_deref())
}

/// Admin agent `me` is about to read `live`: what stands there. Before the
/// lines are taken, so that what comes in between counts as unread.
pub(crate) fn reads(me: &str, live: &LiveSession) {
    let now = stands(live, &harness_of(live), &crate::workspace_msg::screen_as_last_drawn(live));
    let mut read = READ.lock();
    let read = read.get_or_insert_with(HashMap::new);
    read.retain(|_, (_, at)| at.elapsed() < READ_LASTS);
    let key = (me.to_string(), live.session_id());
    if read.len() < READS || read.contains_key(&key) {
        read.insert(key, (now, Instant::now()));
    }
}

/// The terminal `params` name, if admin agent `me` may work in it, and its
/// agent. One it may not is refused in the same words whether there is one or
/// not.
pub(crate) fn its_terminal(me: &str, params: &HashMap<String, String>) -> Result<(String, LiveSession), CliResponse> {
    let not_its = || Refusal::new(403, "not_manageable", "that terminal isn't one of an agent you look after").response();
    let given = |k: &str| params.get(k).map(String::as_str).filter(|s| !s.is_empty());
    let Some(named) = given("id").or(given("workspace")) else { return Err(CliResponse::bad_request("missing id param")) };
    let by_id = given("id").and_then(SessionId::parse).and_then(|id| crate::session_lookup::lookup_by_session_id(&id));
    let session = match by_id {
        Some(session) => session,
        // An address, or a workspace's id. Whether somebody is there is said
        // of an agent it looks after only.
        None => {
            let only = HashMap::from([("workspace".to_string(), named.to_string())]);
            if !crate::terminal_routes::address_workspace(&only).is_some_and(|ws| may_be_answered_by(me, &ws)) {
                return Err(not_its());
            }
            crate::terminal_routes::live_for_address(named).map(LiveSession).ok_or_else(|| crate::terminal_routes::nobody_there(&only))?
        }
    };
    let id = session.session_id();
    let there = crate::typing_rights::workspace_of(&session.0).filter(|t| may_manage(me, t, &id)).ok_or_else(not_its)?;
    match crate::terminal_routes::gate_remote_io_if_bound(&id.to_string(), params) {
        Some(refused) => Err(refused),
        None => Ok((there, session)),
    }
}

/// One write, looked at before its first key and again before its Enter.
pub(crate) struct Hand {
    me: String,
    folder: Option<String>,
    harness: String,
    before: Stands,
    /// It is keys, not words.
    keys: bool,
}

/// What becomes of the Enter after a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Enter {
    Follows,
    /// The key alone closed the question: there is nothing to enter.
    NotNeeded,
}

impl Hand {
    /// May `me` type `text` (`submit`: with an Enter after it) into `live`, a
    /// terminal of agent `there`, now?
    pub fn may(me: &str, there: &str, live: &LiveSession, text: &str, submit: bool) -> Result<Hand, Refusal> {
        let again = |why: &str| Refusal::new(409, "read_first", format!("{why}: read it ({CLI_NAME} terminal read), then type"));
        let read = READ.lock().as_ref().and_then(|r| r.get(&(me.to_string(), live.session_id())).copied()).filter(|(_, at)| at.elapsed() < READ_LASTS);
        let Some((was, _)) = read else { return Err(again("you haven't read that terminal in the last 10 minutes")) };
        super::may_type_now(me, there, live).map_err(|(status, code, hint)| Refusal::new(status, code, hint))?;
        let (harness, rows) = (harness_of(live), crate::workspace_msg::screen_as_last_drawn(live));
        let before = stands(live, &harness, &rows);
        if before.front != was.front {
            return Err(again("another program has that terminal now"));
        }
        if before.question != was.question {
            return Err(again("something else is asked there now than when you read it"));
        }
        let hand = Hand { me: me.to_string(), folder: folder_of(there), harness, before, keys: is_keys(text) };
        hand.not_a_persons(live, &rows, text == "\x1b" && !submit)?;
        fits(text, submit, before.question.is_some(), live.bracketed_paste_active())?;
        if before.question.is_none() && hand.a_persons_draft(live, &rows) {
            return Err(Refusal::new(409, "a_persons_draft", "a person began to write there, so nothing was typed: leave it to them, or send a message"));
        }
        Ok(hand)
    }

    fn not_a_persons(&self, live: &LiveSession, rows: &[String], only_esc: bool) -> Result<(), Refusal> {
        match theirs::whose(&self.harness, rows, self.folder.as_deref(), theirs::held_back(&live.session_id().to_string())) {
            Whose::Anybodys => Ok(()),
            Whose::HeldBack if only_esc => Ok(()),
            Whose::HeldBack => Err(Refusal::new(403, "held_back", "Claude itself held that back, and only a person says yes to it: tell yours, or close the question with --keys esc and say what to do instead")),
            Whose::Persons(what) => Err(Refusal::new(403, "is_a_persons", format!("that asks for {what}, which only a person gives: tell yours"))),
        }
    }

    /// Does the input box hold what a person began to write?
    fn a_persons_draft(&self, live: &LiveSession, rows: &[String]) -> bool {
        let ScreenSays::InputBox { from, to } = prompt_screen::read(&self.harness, rows) else { return false };
        let said = rows[from..to.min(rows.len())].join(" ");
        let written = said.contains(char::is_alphanumeric) && !EMPTY_SAYS.iter().any(|e| said.contains(e));
        written && crate::activity_store::typed_since_its_turn(&live.session_id().to_string())
    }

    /// `text` as it goes in: pasted, where a question stands or it has lines,
    /// so that nothing in it is a key.
    pub fn bytes(&self, live: &LiveSession, text: &str) -> Vec<u8> {
        if !self.keys && live.bracketed_paste_active() && (self.before.question.is_some() || text.contains('\n')) {
            return format!("\x1b[200~{text}\x1b[201~").into_bytes();
        }
        text.as_bytes().to_vec()
    }

    /// Right before the Enter after the text: does the very same stand there?
    /// A question that is gone takes no Enter: it would go into what came
    /// after it.
    pub fn may_enter(&self, live: &LiveSession) -> Result<Enter, Refusal> {
        let rows = crate::workspace_msg::screen_as_last_drawn(live);
        let now = stands(live, &self.harness, &rows);
        let sid = live.session_id().to_string();
        // Its row may hear of an answer later than the screen shows it.
        let gone = match self.before.question {
            Some(Question::Screen(_)) => !matches!(now.question, Some(Question::Screen(_))),
            Some(Question::Row(_)) => now.question.is_none(),
            None => false,
        };
        if gone && self.keys && now.front == self.before.front {
            return Ok(Enter::NotNeeded);
        }
        if now.question != self.before.question || now.front != self.before.front || super::person_types(&sid) || !k2_core::admin_agent::answers_questions(&self.me) {
            super::book::tell_again(&self.me, &sid);
            return Err(Refusal::new(409, "typed_without_enter", "the text went in, but something changed there, so no Enter followed: read it again"));
        }
        self.not_a_persons(live, &rows, false).map(|()| Enter::Follows)
    }
}

/// Is `text` keys, and no words to paste?
fn is_keys(text: &str) -> bool {
    text.chars().count() == 1 || text.contains(['\x1b', '\r'])
}

/// What the CLIs write into an empty input box.
const EMPTY_SAYS: &[&str] = &["Ask Codex to do anything", "Type your message", "Try \""];

/// Keys of `text` that only move, by their bytes.
const MOVES: &[&str] = &["\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D", "\t", " ", "\x7f"];

/// Is it one answer? Moves, then one key that takes; or a text without a
/// control character, which `submit` ends. A text at a question has to be
/// pasted, and lines have to be, too.
fn fits(text: &str, submit: bool, question: bool, pastes: bool) -> Result<(), Refusal> {
    let mut rest = text;
    while let Some(after) = MOVES.iter().find_map(|m| rest.strip_prefix(m)) {
        rest = after;
    }
    let last = matches!(rest, "" | "\r" | "\x1b") || rest.chars().count() == 1 && !rest.contains(char::is_control);
    if last && (text.contains(char::is_control) || text.chars().count() == 1) {
        let twice = submit && matches!(rest, "\r" | "\x1b");
        return if twice { Err(Refusal::new(400, "one_answer", "one answer at a time: these keys end by themselves (--no-submit)")) } else { Ok(()) };
    }
    if text.contains(|c: char| c.is_control() && c != '\n') {
        return Err(Refusal::new(400, "one_answer", "one answer at a time: keys that move, then one that takes; read it again before the next"));
    }
    if (question || text.contains('\n')) && !pastes {
        return Err(Refusal::new(409, "takes_no_text", "that terminal would read each letter as a key: answer with --keys, or send a message"));
    }
    Ok(())
}

/// The folder agent `ws` is registered with.
fn folder_of(ws: &str) -> Option<String> {
    let db = k2_core::db::try_shared()?;
    let conn = db.lock();
    conn.query_row("SELECT path FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0)).ok()
}

/// What stands on `session`'s screen for agent `ws`, if it is a person's.
pub(crate) fn persons(ws: &str, session: &str) -> Option<&'static str> {
    let live = crate::session_lookup::lookup_by_session_id(&SessionId::parse(session)?)?;
    let rows = crate::workspace_msg::screen_as_last_drawn(&live);
    match theirs::whose(&harness_of(&live), &rows, folder_of(ws).as_deref(), theirs::held_back(session)) {
        Whose::Persons(what) => Some(what),
        Whose::HeldBack => Some("a yes to something that Claude itself held back"),
        Whose::Anybodys => None,
    }
}

/// Tests: every read was longer ago than one lasts.
#[cfg(test)]
pub(crate) fn age_reads_for_tests() {
    let long_ago = Instant::now().checked_sub(READ_LASTS);
    if let (Some(read), Some(then)) = (READ.lock().as_mut(), long_ago) {
        read.values_mut().for_each(|(_, at)| *at = then);
    }
}
