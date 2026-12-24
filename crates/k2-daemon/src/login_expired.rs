//! A Claude session whose login is gone: it takes every message and answers
//! each with "Please run /login", so nobody notices.
//!
//! The transcript follower looks at the file of the conversation K2 bound to
//! the pane ([`look`]) and only notices: when the last answer of its main
//! thread is one of Claude's own login errors ([`ERRORS`], word for word, on
//! a line Claude marked as an API error), a message to that session gets a
//! [`hint`], and the rest is the [`Desk`]'s, on a thread of its own. The
//! desk puts one line on the agent's Thread and pushes it to the server's
//! Owners and Admins. The next normal answer ends it.
//!
//! One line per agent until it answers again, not one per failed message;
//! once more when a message still fails a day later. Agents often share a
//! login: one push an hour for the whole server, counted only when it
//! reached somebody. All of it in memory: a restart may say it again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::Value;

use k2_core::connect_users::Role;
use k2_core::log_debug;
use k2_core::notify_prefs::People;
use k2_core::overlay::SystemNotice;

use crate::llm_out_notice::{LiveWorld, World};
use crate::transcript_tail::{self, Stamp};

/// How a login is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    Expired,
    SignedOut,
}

/// What Claude Code answers without a login, exactly.
const ERRORS: &[(&str, Gone)] = &[
    ("Login expired · Please run /login", Gone::Expired),
    ("OAuth token has expired. Please obtain a new token or refresh your existing token.", Gone::Expired),
    ("Not logged in · Please run /login", Gone::SignedOut),
    ("OAuth token revoked · Please run /login", Gone::SignedOut),
    ("Invalid API key · Please run /login", Gone::SignedOut),
];

/// The notice's code on the Thread. App guests never see an `llm.*` line.
const CODE: &str = "llm.login_expired";
/// Told again when a message still fails this long after.
const AGAIN_AFTER_MS: i64 = 24 * 60 * 60 * 1000;
/// One push for the whole server in this long, whichever agent it is about.
const PUSH_EVERY: Duration = Duration::from_secs(60 * 60);

/// What a session's transcript last said, and the file it was read from.
struct Seen {
    path: PathBuf,
    /// `None`: look again, the desk hasn't got its word yet.
    stamp: Option<Stamp>,
    since: i64,
    gone: Option<Gone>,
}

static SEEN: LazyLock<Mutex<HashMap<String, Seen>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn seen() -> MutexGuard<'static, HashMap<String, Seen>> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// The last answer of the conversation's main thread, and when (ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Failed(Gone, i64),
    Normal(i64),
}

/// What the desk hears about a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Word {
    session: String,
    project: Option<String>,
    answer: Answer,
}

/// The follower's look at a live Claude session's transcript (`None`: it
/// follows none now). An answer from before `since` (ms) isn't this run's:
/// an old error in a conversation that was opened again says nothing. The
/// file is read only when its size or time changed; nothing else is touched
/// here but memory. Call it with no lock held.
pub(crate) fn look(session: &str, path: Option<&Path>, since: i64, project: Option<&str>) {
    let Some(path) = path else {
        seen().remove(session);
        return;
    };
    let now = transcript_tail::stamp(path);
    if seen().get(session).is_some_and(|s| s.path == path && s.stamp.is_some() && s.stamp == now && s.since == since) {
        return;
    }
    // One that couldn't be read says nothing, and is looked at again.
    let Some((stamp, answer)) = now.and_then(|_| last_answer(path).ok()) else {
        seen().remove(session);
        return;
    };
    let answer = answer.filter(|a| !matches!(a, Answer::Failed(_, at) if *at < since));
    let gone = match answer {
        Some(Answer::Failed(gone, _)) => Some(gone),
        _ => None,
    };
    seen().insert(session.to_string(), Seen { path: path.to_path_buf(), stamp: Some(stamp), since, gone });
    let Some(answer) = answer else { return };
    // From the first failure on, every session's normal answers go to the
    // desk: an agent may answer again in a new session.
    let news = ever_failed(|failed| match gone {
        Some(_) => {
            failed.store(true, Ordering::SeqCst);
            true
        }
        None => failed.load(Ordering::SeqCst),
    });
    if news && !to_desk(Word { session: session.to_string(), project: project.map(str::to_string), answer }) {
        if let Some(s) = seen().get_mut(session) {
            s.stamp = None;
        }
    }
}

/// For the sender, on this server, of a message `session` just took.
pub(crate) fn hint(session: &str) -> Option<String> {
    Some(
        match seen().get(session)?.gone? {
            Gone::Expired => "delivered, but its login has expired, so it can't answer",
            Gone::SignedOut => "delivered, but Claude isn't signed in there, so it can't answer",
        }
        .to_string(),
    )
}

// ── The desk ────────────────────────────────────────────────────────

/// Has any session failed since this daemon started? Never false again, so
/// no answer after a failure is lost.
#[cfg(not(test))]
fn ever_failed<R>(f: impl FnOnce(&AtomicBool) -> R) -> R {
    static FAILED: AtomicBool = AtomicBool::new(false);
    f(&FAILED)
}

/// Every word to the desk, one after the other. A word it panics on is lost,
/// not the ones after it.
fn serve(words: impl IntoIterator<Item = Word>, mut hear: impl FnMut(&Word)) {
    for word in words {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hear(&word))).is_err() {
            log_debug!("[login-expired] a word about session {} failed", word.session);
        }
    }
}

/// The desk's own thread: the follower only drops a word in its box. False
/// when the box is full: say it again later.
#[cfg(not(test))]
fn to_desk(word: Word) -> bool {
    use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
    static BOX: LazyLock<Mutex<Option<SyncSender<Word>>>> = LazyLock::new(|| {
        let (tx, rx) = sync_channel::<Word>(256);
        let desk = move || {
            let mut desk = Desk::default();
            serve(rx, |word| desk.hear(word, Instant::now()));
        };
        let started = std::thread::Builder::new().name("login-expired".into()).spawn(desk);
        if let Err(e) = &started {
            log_debug!("[login-expired] no thread, nobody is told: {e}");
        }
        Mutex::new(started.ok().map(|_| tx))
    });
    let full = match BOX.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        Some(tx) => matches!(tx.try_send(word), Err(TrySendError::Full(_))),
        None => false,
    };
    if full {
        log_debug!("[login-expired] the box is full; said again at the next look");
    }
    !full
}

#[cfg(test)]
thread_local! {
    static FAILED: AtomicBool = const { AtomicBool::new(false) };
    /// What this test's looks said, for a desk of its own.
    static WORDS: std::cell::RefCell<Vec<Word>> = const { std::cell::RefCell::new(Vec::new()) };
    static FULL: AtomicBool = const { AtomicBool::new(false) };
}

/// Tests may share a thread: every one that looks starts with this.
#[cfg(test)]
pub(crate) fn reset_for_tests() {
    FAILED.with(|f| f.store(false, Ordering::SeqCst));
    FULL.with(|f| f.store(false, Ordering::SeqCst));
    take_words();
}

#[cfg(test)]
fn ever_failed<R>(f: impl FnOnce(&AtomicBool) -> R) -> R {
    FAILED.with(f)
}

#[cfg(test)]
fn to_desk(word: Word) -> bool {
    let room = !FULL.with(|f| f.load(Ordering::SeqCst));
    if room {
        WORDS.with(|w| w.borrow_mut().push(word));
    }
    room
}

/// What the looks on this thread said since the last call.
#[cfg(test)]
pub(crate) fn take_words() -> Vec<Word> {
    WORDS.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

/// An agent whose people were told, and by which session's failure.
#[derive(Debug, Clone)]
struct Told {
    session: String,
    /// When the message failed (ms).
    at: i64,
    /// When they were told.
    told: Instant,
}

/// Tells an agent's people, one word after the other. It alone writes on
/// Threads and pushes, and what it remembers is its own.
#[derive(Debug, Default)]
pub(crate) struct Desk {
    /// By the agent's address.
    told: HashMap<String, Told>,
    /// The last push that reached somebody.
    pushed: Option<Instant>,
}

impl Desk {
    pub(crate) fn hear(&mut self, word: &Word, now: Instant) {
        // Older ones keep nobody quiet any more, whether or not their agent
        // is still there.
        self.told.retain(|_, t| now.saturating_duration_since(t.told) < Duration::from_millis(AGAIN_AFTER_MS as u64));
        if self.told.is_empty() && matches!(word.answer, Answer::Normal(_)) {
            return;
        }
        let Some(place) = LiveWorld.place(&word.session, word.project.as_deref()) else {
            log_debug!("[login-expired] session {} belongs to no agent", word.session);
            return;
        };
        match word.answer {
            Answer::Failed(gone, at) => self.failed(&place.addr, &word.session, gone, at, now),
            Answer::Normal(at) => self.answered(&place.addr, &word.session, at),
        }
    }

    #[cfg(test)]
    pub(crate) fn remembers(&self) -> usize {
        self.told.len()
    }

    /// One line per agent, unless its people know, and one push an hour.
    fn failed(&mut self, addr: &str, session: &str, gone: Gone, at: i64, now: Instant) {
        if self.told.get(addr).is_some_and(|t| at < t.at + AGAIN_AFTER_MS) {
            return;
        }
        let notice = SystemNotice::action(CODE).with_open_terminal(addr);
        let doc = match crate::overlay_routes::post_workspace_notice(addr, &notice_text(gone, &server_name()), notice) {
            Ok(doc) => doc,
            Err(e) => {
                log_debug!("[login-expired] couldn't tell {addr}'s Thread: {e}");
                return;
            }
        };
        self.told.insert(addr.to_string(), Told { session: session.to_string(), at, told: now });
        if self.pushed.is_some_and(|last| now.saturating_duration_since(last) < PUSH_EVERY) {
            return;
        }
        match push_to_admins(addr, &doc) {
            Ok(0) => log_debug!("[login-expired] {addr}: nobody to push to"),
            Ok(_) => self.pushed = Some(now),
            Err(e) => log_debug!("[login-expired] no push for {addr}: {e}"),
        }
    }

    /// The agent answered: its next failure is news. Not for an answer from
    /// before the failure, nor from another session of the agent while the
    /// failing one is still there.
    fn answered(&mut self, addr: &str, session: &str, at: i64) {
        let ends = |t: &Told| at > t.at && (t.session == session || !crate::activity_transcript::is_tracked(&t.session));
        if self.told.get(addr).is_some_and(ends) {
            self.told.remove(addr);
        }
    }
}

/// Signing in is for the people who run the server.
fn push_to_admins(addr: &str, doc: &str) -> Result<usize, String> {
    let people = People::load()?;
    let runs_it = |person: &str| people.role_of(person).is_some_and(|r| r >= Role::Admin);
    crate::overlay_routes::push_system_notice_to(addr, doc, &runs_it)
}

/// A push already carries the agent's name; the words add the machine.
fn notice_text(gone: Gone, server: &str) -> String {
    let server = k2_core::llm_accounts::out_of_usage::plain(server);
    match gone {
        Gone::Expired => format!("Its Claude login on {server} has expired. Open it and type /login."),
        Gone::SignedOut => format!("Claude isn't signed in on {server}. Open it and type /login."),
    }
}

/// This server's Connect name, else the computer's name.
fn server_name() -> String {
    k2_core::tunnel::config::load()
        .map(|c| k2_core::federation::pairing::own_pairing_name(&c))
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| crate::connect_device_routes::server_display_name(None))
}

// ── The transcript ──────────────────────────────────────────────────

/// The last answer near the end of a transcript, and the stamp of the file
/// it was read from.
fn last_answer(path: &Path) -> std::io::Result<(Stamp, Option<Answer>)> {
    let (stamp, tail) = transcript_tail::read(path)?;
    let conversation = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    Ok((stamp, tail.rsplit(|b| *b == b'\n').find_map(|line| answer(line, conversation))))
}

/// One line, if it is an answer of this conversation's main thread that says
/// whether the login works. Not a subagent's or side conversation's, not
/// another API error (a busy server says nothing about the login), not a
/// line Claude made up itself (`<synthetic>`).
fn answer(line: &[u8], conversation: &str) -> Option<Answer> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let flag = |k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
    let text = |k: &str| v.get(k).and_then(Value::as_str);
    if text("type") != Some("assistant")
        || text("sessionId").is_some_and(|s| s != conversation)
        || flag("isSidechain")
        || v.get("agentId").is_some_and(|a| !a.is_null())
    {
        return None;
    }
    let at = chrono::DateTime::parse_from_rfc3339(text("timestamp")?).ok()?.timestamp_millis();
    if flag("isApiErrorMessage") {
        return login_error(v.pointer("/message/content")?).map(|gone| Answer::Failed(gone, at));
    }
    (v.pointer("/message/model").and_then(Value::as_str) != Some("<synthetic>")).then_some(Answer::Normal(at))
}

/// Exactly one of Claude's login errors and nothing beside it.
fn login_error(content: &Value) -> Option<Gone> {
    let text = match content {
        Value::String(s) => s.as_str(),
        Value::Array(blocks) => match blocks.as_slice() {
            [b] if b["type"] == "text" => b["text"].as_str()?,
            _ => return None,
        },
        _ => return None,
    };
    ERRORS.iter().find(|(known, _)| *known == text).map(|(_, gone)| *gone)
}

/// One transcript line, for the tests here and beside the Thread.
#[cfg(test)]
pub(crate) fn line_for_tests(conversation: &str, text: &str, error: bool, at_ms: i64) -> Value {
    serde_json::json!({
        "type": "assistant",
        "sessionId": conversation,
        "isSidechain": false,
        "isApiErrorMessage": error,
        "timestamp": chrono::DateTime::from_timestamp_millis(at_ms).expect("time").to_rfc3339(),
        "message": { "model": if error { "<synthetic>" } else { "a-model" }, "content": [{ "type": "text", "text": text }] },
    })
}

#[cfg(test)]
#[path = "login_expired_tests.rs"]
mod tests;
