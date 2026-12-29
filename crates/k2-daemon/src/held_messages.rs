//! Messages that wait for a prompt on the agent's screen to be answered
//! (0.47.5).
//!
//! A message never answers an open prompt: while [`crate::prompt_gate`]
//! names one, `workspace_msg` types nothing at all and the message comes
//! here. Its sender is told it is held. When the prompt is answered it is
//! typed in, in the order it was sent, once.
//!
//! - **Kept.** The whole text is in the delivery journal (SQLite, a row
//!   whose lane starts with `held:`), written in one transaction with its
//!   delivery row's `held_at_prompt` (`k2 msg log`, `k2 msg show`), so a
//!   restart keeps it ([`restore`]).
//! - **Order.** While one waits for a session, the next one to that
//!   session waits behind it ([`queue_behind`]), prompt or not.
//! - **Never twice.** The row is marked just before the text is typed. One
//!   found marked at boot may have arrived: it goes to the inbox, which
//!   says so, never to the terminal. A message whose text went in before a
//!   prompt opened, with its Enter held back, is finished with Enter alone
//!   when its text is still in the input box (`workspace_msg`).
//! - **Seen.** After half an hour the agent's activity row says how many
//!   wait (`messagesHeld`, [`tell_rows`]).
//! - **24 hours** ([`k2_core::msg_hold`]), counted from the send: then the
//!   recipient's inbox. The order there: the row says it is being moved,
//!   the inbox item is written (once: it carries the delivery id), and one
//!   transaction writes the outcome and drops the text. An item that can't
//!   be written is tried every 5 minutes for another 24 hours.
//! - **A Thread message** carries `delivery` on its doc meanwhile
//!   (`thread-delivery-state-v1`), and every change sends its frame.
//! - A caller that has its own way to try again (Space chat, whose text
//!   never goes on disk; a Postal message, which goes to the inbox at
//!   once; the compose box, which keeps the words) says so with
//!   [`refusing`]: it is refused as before. Only a text already in the
//!   input box is then held, in memory, for its Enter.
//!
//! One daemon thread looks at the waiting sessions every [`TICK`], only
//! while there are some. It reads screens; it writes nothing to a terminal
//! that has a prompt open.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::DbLock;
use k2_core::delivery_journal as journal;
use k2_core::hire::deliveries;
use k2_core::log_debug;
use k2_core::msg_hold::{self, Landed};
use k2_core::overlay::doc;
use k2_core::session::SessionId;

use crate::workspace_msg;

/// `state` of a held message's answer and delivery row.
pub(crate) const STATE: &str = "held_at_prompt";

pub(crate) const TICK: Duration = Duration::from_millis(400);

/// How long a session's screen must have had no prompt before its messages
/// go in: a CLI with several requests closes one prompt and opens the next.
pub(crate) const CLEAR_FOR: Duration = Duration::from_millis(900);

/// How long between two tries for a session that isn't running.
const GONE_RETRY: Duration = Duration::from_secs(10);

/// How long a retire waits for a look at its agent's messages to end.
const LOOK_ENDS: Duration = Duration::from_secs(15);

/// Why a message is given up when its session ended and nothing else
/// answers at that address.
const SESSION_ENDED: &str = "the agent's session ended before the prompt was answered";

/// Why a message found half typed at boot isn't typed again.
const CUT_OFF: &str = concat!(
    k2_core::product_name!(),
    " restarted while it was being typed in, so it may have reached the agent too"
);

// The same for the person who reads the Thread (`delivery.reason`): whole
// sentences, never any of the message's text.
const SAY_TOO_LONG: &str = "The agent didn't take it within 24 hours.";
const SAY_SESSION_ENDED: &str = "The agent's session ended before its question was answered.";
const SAY_CUT_OFF: &str = concat!(k2_core::product_name!(), " restarted while typing it in, so the agent may have it too.");
/// Its text was typed, and then the program ended ([`msg_hold::ENDED_AFTER_TYPING`]).
pub(crate) const SAY_ENDED: &str = "The agent's AI program ended after it was typed in, so the agent may have read it.";
/// The agent it was sent to can't be reached ([`Tried::Never`]).
pub(crate) const SAY_UNREACHABLE: &str = "The agent can't be reached.";
/// ... by this login.
pub(crate) const SAY_NOT_ALLOWED: &str = "This login may not type into that agent's terminal.";
/// The agent's pane refused it or failed it ([`Tried::Never`]).
pub(crate) const SAY_PANE_REFUSED: &str = "The agent's pane didn't take it.";
const SAY_UNREADABLE: &str = concat!(k2_core::product_name!(), " restarted and couldn't read it back.");
// Why it isn't in the inbox either.
const SAY_NO_WORKSPACE: &str = "Its workspace isn't on this server any more.";
const SAY_UNWRITABLE: &str = "Its folder can't be written.";

// ── What a caller says about its send ─────────────────────────────────

/// A Thread message's doc, which shows that it waits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ThreadDoc {
    pub addr: String,
    pub doc_id: String,
}

#[derive(Debug, Clone, Default)]
struct Context {
    refuse: bool,
    releasing: bool,
    thread: Option<ThreadDoc>,
    once: Option<String>,
}

thread_local! {
    static CONTEXT: RefCell<Context> = RefCell::new(Context::default());
}

fn in_context<R>(change: impl FnOnce(&mut Context), f: impl FnOnce() -> R) -> R {
    struct Restore(Context);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = std::mem::take(&mut self.0);
            CONTEXT.with(|c| *c.borrow_mut() = before);
        }
    }
    let before = CONTEXT.with(|c| c.borrow().clone());
    let _restore = Restore(before.clone());
    let mut now = before;
    change(&mut now);
    CONTEXT.with(|c| *c.borrow_mut() = now);
    f()
}

/// Run `f` (a send) without holding: an open prompt refuses it, nothing is
/// typed and nothing is kept.
pub(crate) fn refusing<R>(f: impl FnOnce() -> R) -> R {
    in_context(|c| c.refuse = true, f)
}

/// Is the send on this thread a held message's release (its own try)?
pub(crate) fn releasing() -> bool {
    CONTEXT.with(|c| c.borrow().releasing)
}

/// Would [`hold`] keep a message a prompt stopped in this thread's send?
/// Typed (its text in the box): always, even for a caller that refuses
/// holds. Nothing typed: not for one that refuses. Never on a
/// release, which keeps its own.
pub(crate) fn holds(typed: bool) -> bool {
    let ctx = CONTEXT.with(|c| c.borrow().clone());
    !ctx.releasing && !refuses(&ctx, typed)
}

/// [`hold`]'s first answer: a caller that refuses holds gets none for a
/// message whose text isn't in the box.
fn refuses(ctx: &Context, typed: bool) -> bool {
    ctx.refuse && !typed
}

/// Run `f` (a person's Thread message on its way to the agent) so that the
/// message's doc says when it waits. `doc_id` is `None` for a line that no
/// doc carries.
pub(crate) fn for_thread<R>(addr: &str, doc_id: Option<&str>, f: impl FnOnce() -> R) -> R {
    let thread = doc_id.map(|d| ThreadDoc { addr: addr.to_string(), doc_id: d.to_string() });
    in_context(|c| c.thread = thread, f)
}

/// The Thread message the send on this thread is for, if any (an agent
/// pane that holds it says so on its doc: `pane_deliveries::thread_state`).
pub(crate) fn thread_now() -> Option<ThreadDoc> {
    CONTEXT.with(|c| c.borrow().thread.clone())
}

/// Run `f` (something that fires again and again, a heartbeat) so that the
/// same `text` waits at most once for a session: a prompt left open all
/// night must not end in a hundred copies. Not an occurrence of a schedule or
/// reminder ([`an_occurrence`]), however alike their texts are.
pub(crate) fn once<R>(text: &str, f: impl FnOnce() -> R) -> R {
    let key = deliveries::body_sha256(text);
    in_context(|c| c.once = Some(key), f)
}

/// Is `delivery_id` a schedule's or reminder's occurrence? It holds a lease,
/// and what ends that lease goes by a message that waits under this very id:
/// taken for another one's copy it would wait nowhere, and fire again. The
/// same one never waits twice: a fire that finds its occurrence held is
/// skipped before it sends (`AgentHeartbeat::occurrence_held`).
fn an_occurrence(delivery_id: Option<&str>) -> bool {
    use k2_core::pane::origin::Origin;
    delivery_id.is_some_and(|id| matches!(Origin::of(id), Origin::Heartbeat { .. }))
}

// ── The store ─────────────────────────────────────────────────────────

/// Given up on the agent: why, and since when its inbox item is owed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct GaveUp {
    why: String,
    /// The same as a sentence for the Thread.
    #[serde(default)]
    say: String,
    at: i64,
}

/// One held message, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Item {
    session: String,
    /// What is typed: stamped and cleaned already.
    payload: String,
    #[serde(default)]
    untrusted: bool,
    /// The text went in before the prompt opened; its Enter didn't.
    #[serde(default)]
    typed: bool,
    /// The text was accepted and only the steps after it are owed (one was
    /// refused: the program wasn't reading). Retried with those steps only,
    /// never decided from the screen.
    #[serde(default)]
    submit_only: bool,
    /// How many steps after the text went in already (a custom flow's
    /// Space or Esc is never sent twice).
    #[serde(default)]
    submit_from: u32,
    /// The address it was sent to, for a session that has ended since.
    #[serde(default)]
    address: Option<String>,
    /// It may wake the agent.
    #[serde(default)]
    wake: bool,
    /// The recipient's folder (its inbox).
    #[serde(default)]
    workspace: Option<String>,
    from: String,
    via: String,
    #[serde(default)]
    delivery_id: Option<String>,
    /// The workspace whose own process sent it ([`crate::typing_rights`]);
    /// asked about again when it goes in.
    #[serde(default)]
    sender: Option<String>,
    /// `sender` says it all: with none, it is a person's or the server's.
    /// Unset: the delivery's record is asked.
    #[serde(default)]
    sender_known: bool,
    /// It starts with a command for another workspace's agent
    /// ([`crate::typing_rights::as_command`]).
    #[serde(default)]
    command: bool,
    #[serde(default)]
    acting: Option<String>,
    /// The agent's own person's post (`admin_agent::provenance`).
    #[serde(default)]
    person: Option<String>,
    #[serde(default)]
    thread: Option<ThreadDoc>,
    #[serde(default)]
    once: Option<String>,
    #[serde(default)]
    gave_up: Option<GaveUp>,
    /// A question is open there; otherwise the agent is still starting
    /// ([`msg_hold::why_held`]). Before 0.47.7 only questions held.
    #[serde(default = "yes")]
    asks: bool,
    /// A question K5 knows was open there, in an agent that had shown it was
    /// ready (not a new one, and not just something that looks like a menu):
    /// a daemon that was away, however long, waits for its answer too
    /// ([`recall_question`]).
    #[serde(default)]
    known: bool,
    /// Its agent started with its first message on its command line and that
    /// turn hadn't begun ([`crate::prompt_gate`]): a daemon that was away waits
    /// for it too.
    #[serde(default)]
    first: bool,
    /// Its row says that the agent is slow to start
    /// ([`msg_hold::HELD_NOT_STARTED`]).
    #[serde(default)]
    late: bool,
    /// The agent's AI program isn't running, and its row says so
    /// ([`msg_hold::HELD_NO_PROGRAM`]).
    #[serde(default)]
    no_program: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone)]
struct Entry {
    id: String,
    sent_at: i64,
    item: Item,
    db: Arc<DbLock>,
    /// Never on disk ([`refusing`]).
    memory_only: bool,
    /// Not before this (a session that isn't running, an inbox retry).
    not_before: Option<Instant>,
}

impl Entry {
    /// Write what changed, and whether its typing has begun.
    fn save(&self, started_at: Option<i64>) {
        if self.memory_only {
            return;
        }
        let Ok(body) = serde_json::to_string(&self.item) else { return };
        let conn = self.db.lock();
        if let Err(e) = journal::update_held(&conn, &self.id, &body, started_at) {
            log_debug!("[held] {}: not saved: {e}", self.id);
        }
    }

    /// One transaction: `f` writes the outcome, and the kept text goes.
    fn finish(&self, f: impl FnOnce(&rusqlite::Connection, &str) -> rusqlite::Result<()>) {
        let conn = self.db.lock();
        let done = conn.unchecked_transaction().and_then(|tx| {
            if let Some(id) = self.item.delivery_id.as_deref() {
                f(&tx, id)?;
            }
            journal::finish(&tx, &self.id)?;
            tx.commit()
        });
        if let Err(e) = done {
            log_debug!("[held] {}: outcome not written: {e}", self.id);
        }
    }

    /// A heartbeat's wake prompt has stopped waiting: typed in, or never
    /// (`missed`: why). Nothing for any other message.
    fn fire_over(&self, missed: Option<&str>) {
        let Some(id) = self.item.delivery_id.as_deref() else { return };
        self.on_its_db(|| match missed {
            None => crate::heartbeat_launch::waiting_fire_typed(id),
            Some(why) => crate::heartbeat_launch::waiting_fire_missed(id, why),
        });
    }

    /// Run `f` on this message's database (a test's own, on another thread).
    fn on_its_db<R>(&self, f: impl FnOnce() -> R) -> R {
        #[cfg(test)]
        {
            k2_core::db::with_scoped_handle(self.db.clone(), f)
        }
        #[cfg(not(test))]
        f()
    }

    /// Land a Postal message's stored file again (`row`), on its own
    /// thread, on this message's database.
    fn land_again(&self, row: String) {
        let db = self.db.clone();
        std::thread::spawn(move || {
            #[cfg(test)]
            k2_core::db::with_scoped_handle(db, || crate::postal_net::receive::land_now(&row));
            #[cfg(not(test))]
            {
                drop(db);
                crate::postal_net::receive::land_now(&row);
            }
        });
    }
}

#[derive(Default)]
struct Waiting {
    entries: Vec<Entry>,
    /// Sessions whose messages are being typed in now, and items on their
    /// way to the inbox.
    busy: HashSet<String>,
    clear_since: HashMap<String, Instant>,
    /// For what waits for a program: the group that has the terminal, since
    /// when, and whether that is a program ([`runs_again`]).
    front: HashMap<String, (Option<i32>, Instant, bool)>,
    /// What each session's activity row was told ([`tell_rows`]).
    on_rows: HashMap<String, (usize, i64)>,
    running: bool,
}

static WAITING: LazyLock<Mutex<Waiting>> = LazyLock::new(|| Mutex::new(Waiting::default()));

fn waiting() -> MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ── Holding ───────────────────────────────────────────────────────────

/// Does this run's hold have message `id` (waiting, or on its way to the
/// inbox)?
pub(crate) fn waits(id: &str) -> bool {
    waiting().entries.iter().any(|e| e.id == id)
}

/// A message for `session` must wait behind one that already waits there.
/// Never for a send that is refused instead ([`refusing`]), nor for the one
/// being typed in.
pub(crate) fn queue_behind(session: &SessionId) -> bool {
    let skip = CONTEXT.with(|c| {
        let c = c.borrow();
        c.refuse || c.releasing
    });
    if skip {
        return false;
    }
    let sid = session.to_string();
    waiting().entries.iter().any(|e| e.item.session == sid && e.item.gave_up.is_none())
}

/// One message to hold.
pub(crate) struct Hold<'a> {
    pub session: &'a str,
    pub payload: &'a str,
    pub untrusted: bool,
    /// Its text is in the input box already.
    pub typed: bool,
    /// Its text was accepted; only the steps after it are owed, from
    /// `submit_from` on.
    pub submit_only: bool,
    pub submit_from: u32,
    /// The address it was sent to, when it has one besides the session.
    pub address: Option<&'a str>,
    pub wake: bool,
    pub from: &'a str,
    pub via: &'a str,
    pub delivery_id: Option<&'a str>,
    pub attempts: Option<i64>,
    /// A question is open there; otherwise the agent is still starting.
    pub asks: bool,
    /// What its row, its Thread message and its sender say instead of
    /// [`msg_hold::why_held`]: that nobody can tell whether a question is still
    /// open ([`msg_hold::cant_tell`]).
    pub why: Option<&'a str>,
    /// A question K5 knows is open there.
    pub known: bool,
}

/// Hold a message; why it waits, as `asks`: behind others, for the same reason
/// as they do. `None`: it isn't held (the caller [`refusing`]s, or it couldn't
/// be kept), so its sender must not be told it is.
pub(crate) fn hold(h: Hold<'_>) -> Option<bool> {
    let ctx = CONTEXT.with(|c| c.borrow().clone());
    let no_program = [msg_hold::HELD_NO_PROGRAM, msg_hold::ENDED_AFTER_TYPING].iter().any(|w| h.why == Some(*w));
    // Its caller keeps the words: with the program gone, no Enter is owed.
    if refuses(&ctx, h.typed && !no_program) {
        return None;
    }
    let first = waiting().entries.iter().find(|e| e.item.session == h.session && e.item.gave_up.is_none()).map(|e| e.item.asks);
    let asks = first.filter(|_| !h.typed).unwrap_or(h.asks);
    let once = ctx.once.filter(|_| !an_occurrence(h.delivery_id));
    if let Some(key) = once.as_deref().filter(|_| !h.typed) {
        let twice = waiting().entries.iter().any(|e| e.item.session == h.session && e.item.once.as_deref() == Some(key) && e.item.gave_up.is_none());
        if twice {
            log_debug!("[held] session={} the same text already waits; not held twice via={}", h.session, h.via);
            return Some(asks);
        }
    }
    let db = k2_core::db::try_shared()?;
    let postal_stored = h.delivery_id.is_some_and(crate::postal_net::receive::has_stored_file);
    let entry = Entry {
        id: h.delivery_id.map(str::to_string).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        sent_at: now_ms(),
        item: Item {
            session: h.session.to_string(),
            payload: h.payload.to_string(),
            untrusted: h.untrusted,
            typed: h.typed,
            submit_only: h.submit_only,
            submit_from: h.submit_from,
            address: h.address.map(str::to_string),
            wake: h.wake,
            workspace: workspace_of(h.session, h.address),
            from: h.from.to_string(),
            via: h.via.to_string(),
            // A typed hold keeps its id (it still owns the row), even
            // for a caller that refuses holds.
            delivery_id: h.delivery_id.map(str::to_string).filter(|_| !ctx.refuse || h.typed),
            sender: crate::typing_rights::sender(),
            sender_known: true,
            command: crate::typing_rights::is_command(),
            acting: k2_core::terminal::write_floor::acting(),
            person: crate::admin_agent::provenance::current_person(),
            thread: ctx.thread,
            once,
            gave_up: None,
            asks,
            known: h.known,
            first: SessionId::parse(h.session).is_some_and(|s| crate::prompt_gate::waits_for_its_first_turn(&s)),
            late: false,
            no_program,
        },
        db,
        // One text, one home: a Postal message's stored file is its
        // text, so its hold is never journaled. A caller that refuses holds
        // keeps its text off the disk (Space chat), but for a typed hold
        // with a delivery row to keep.
        memory_only: postal_stored || (ctx.refuse && !(h.typed && h.delivery_id.is_some())),
        not_before: None,
    };
    if entry.memory_only && postal_stored {
        // The row still says held at the prompt, with no journal row.
        if let Some(id) = entry.item.delivery_id.as_deref() {
            let conn = entry.db.lock();
            if let Err(e) = hold_row(&conn, id, &entry.item, h.why, h.attempts) {
                log_debug!("[held] {id}: its row isn't held ({e})");
            }
        }
    }
    if !entry.memory_only {
        if let Err(e) = keep(&entry, h.attempts, h.why, true) {
            log_debug!("[held] session={} couldn't be kept ({e}); {}", h.session, if h.typed { "in memory only" } else { "not held" });
            if !h.typed {
                return None;
            }
        }
    }
    if h.known {
        // Only the screen may have said it: should that become unreadable,
        // the row still knows.
        crate::activity_store::asked_before(h.session, entry.sent_at);
    }
    log_debug!(
        "[held] {} waits ({}): session={} via={} typed={} kept={}",
        entry.id,
        msg_hold::why_held(asks).0,
        h.session,
        h.via,
        h.typed,
        !entry.memory_only
    );
    let (id, thread) = (entry.id.clone(), entry.item.thread.clone());
    {
        let mut w = waiting();
        w.clear_since.remove(h.session);
        if no_program {
            w.front.remove(h.session);
        }
        // A text already in the input box is ahead of everything.
        let at = match h.typed {
            true => w.entries.iter().position(|e| e.item.session == h.session).unwrap_or(w.entries.len()),
            false => w.entries.len(),
        };
        w.entries.insert(at, entry);
    }
    // Only while it still waits: it can be typed in before this line.
    if let Some(t) = thread.as_ref() {
        show_on_thread(t, Some(STATE), Some(h.why.unwrap_or(msg_hold::why_held(asks).0)));
        if !waiting().entries.iter().any(|e| e.id == id) {
            show_on_thread(t, None, None);
        }
    }
    start();
    Some(asks)
}

/// What the messages for `session` wait for has changed: each one's record and
/// Thread message say so. Not while one is being typed in.
fn note_asks(session: &str, asks: bool) {
    let changed: Vec<Entry> = {
        let mut w = waiting();
        if w.busy.contains(session) {
            return;
        }
        let due = |e: &&mut Entry| e.item.session == session && (e.item.asks != asks || e.item.no_program) && e.item.gave_up.is_none();
        w.entries
            .iter_mut()
            .filter(due)
            .map(|e| {
                e.item.asks = asks;
                e.item.late = false;
                e.item.no_program = false;
                e.clone()
            })
            .collect()
    };
    changed.iter().for_each(|e| say_why(e, msg_hold::why_held(asks).0));
}

/// The agent is slow to start: what waits there says so, and goes on waiting.
fn note_late(session: &str) {
    let changed: Vec<Entry> = {
        let mut w = waiting();
        if w.busy.contains(session) {
            return;
        }
        let due = |e: &&mut Entry| e.item.session == session && !e.item.late && e.item.gave_up.is_none();
        w.entries
            .iter_mut()
            .filter(due)
            .map(|e| {
                e.item.late = true;
                e.clone()
            })
            .collect()
    };
    changed.iter().for_each(|e| say_why(e, msg_hold::HELD_NOT_STARTED));
}

/// The agent's AI program has ended: what waits there says so, and goes on
/// waiting ([`runs_again`]).
fn note_no_program(session: &str) {
    // The wait for a program begins with its own look.
    waiting().front.remove(session);
    let mut changed: Vec<Entry> = vec![];
    for e in waiting().entries.iter_mut().filter(|e| e.item.session == session && e.item.gave_up.is_none()) {
        if !std::mem::replace(&mut e.item.no_program, true) {
            changed.push(e.clone());
        }
    }
    changed.iter().for_each(|e| say_why(e, msg_hold::HELD_NO_PROGRAM));
}

/// Message `e`'s record and Thread message say `why` it waits.
fn say_why(e: &Entry, why: &str) {
    e.save(None);
    if let Some(id) = e.item.delivery_id.as_deref() {
        if let Err(err) = deliveries::hold_at_prompt(&e.db.lock(), id, deliveries::rule::Writer::HoldWhy, None, why, None) {
            log_debug!("[held] {id}: its row doesn't say why: {err}");
        }
    }
    if let Some(t) = e.item.thread.as_ref() {
        e.on_its_db(|| show_on_thread(t, Some(STATE), Some(why)));
    }
}

/// The journal row (unless `journal` is false: a Postal message whose
/// stored file is its text, K2's "one text, one home") and the delivery
/// row's `held_at_prompt`, together. A row the pane's raw refusal still
/// holds while its text was typed at the prompt is handed back to the
/// typed path here (the settle table's HandBack); any other row
/// moves from pending (Hold).
fn keep(e: &Entry, attempts: Option<i64>, why: Option<&str>, journal: bool) -> Result<(), String> {
    let body = serde_json::to_string(&e.item).map_err(|e| e.to_string())?;
    let conn = e.db.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if journal {
        journal::record_held(&tx, &e.id, &e.item.session, &body, e.sent_at).map_err(|e| e.to_string())?;
    }
    if let Some(id) = e.item.delivery_id.as_deref() {
        hold_row(&tx, id, &e.item, why, attempts)?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// The row half of [`keep`]: HandBack when the pane's raw refusal still
/// holds it, else Hold. Its reason is `why`, else what `item` waits for.
fn hold_row(conn: &rusqlite::Connection, id: &str, item: &Item, why: Option<&str>, attempts: Option<i64>) -> Result<(), String> {
    use deliveries::rule::{Owner, WriteError, Writer};
    let why = why.unwrap_or(msg_hold::why_held(item.asks).0);
    let pane = deliveries::rule::facts(conn, id).map_err(|e| e.to_string())?.is_some_and(|f| Owner::of(f.owner.as_deref()) == Owner::Pane);
    let r = if pane {
        let back = k2_core::pane::commands::HandBack {
            to: Some(deliveries::State::HeldAtPrompt),
            attempts,
            target_session_id: Some(&item.session),
            reason: Some(why),
            ..Default::default()
        };
        k2_core::pane::commands::hand_back(conn, id, None, &back)
    } else {
        deliveries::hold_at_prompt(conn, id, Writer::Hold, Some(&item.session), why, attempts)
    };
    match r {
        Ok(()) | Err(WriteError::NoRow) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// The recipient's folder: the address's workspace, else the registered
/// workspace the session runs in.
fn workspace_of(session: &str, address: Option<&str>) -> Option<String> {
    use workspace_msg::MsgTarget;
    if let Some(MsgTarget::WorkspaceCanonical { path } | MsgTarget::Sidecar { path, .. }) = address.and_then(workspace_msg::resolve_msg_target) {
        return Some(path);
    }
    let live = SessionId::parse(session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s))?;
    crate::activity_store::project_for_cwd(&live.cwd()).map(|(_, path)| path)
}

// ── The look ──────────────────────────────────────────────────────────

fn start() {
    if std::mem::replace(&mut waiting().running, true) {
        return;
    }
    if let Err(e) = crate::rt::spawn("k2-held", run) {
        log_debug!("[held] the look at waiting sessions did not start: {e}");
        waiting().running = false;
    }
}

fn run() {
    loop {
        std::thread::sleep(TICK);
        tell_rows(now_ms());
        {
            let mut w = waiting();
            if w.entries.is_empty() && w.on_rows.is_empty() {
                w.running = false;
                w.clear_since.clear();
                w.front.clear();
                return;
            }
        }
        pass(now_ms());
    }
}

/// Messages that have waited for [`msg_hold::ROW_SAYS_HELD_AFTER_MS`] show
/// on the agent's activity row: how many wait, and since when the oldest
/// does.
fn tell_rows(now: i64) {
    let (want, before) = {
        let w = waiting();
        let mut want: HashMap<String, (usize, i64)> = HashMap::new();
        for e in w.entries.iter().filter(|e| e.item.gave_up.is_none()) {
            let (n, since) = want.entry(e.item.session.clone()).or_insert((0, e.sent_at));
            (*n, *since) = (*n + 1, e.sent_at.min(*since));
        }
        want.retain(|_, (_, since)| now - *since >= msg_hold::ROW_SAYS_HELD_AFTER_MS);
        (want, w.on_rows.clone())
    };
    if want == before {
        return;
    }
    let gone = before.keys().filter(|s| !want.contains_key(*s)).map(|s| (s, None));
    let mut told = HashMap::new();
    for (session, held) in gone.chain(want.iter().map(|(s, h)| (s, Some(*h)))) {
        // No row (its session isn't adopted yet): told at a later look.
        if crate::activity_store::set_held(session, held) {
            if let Some(h) = held {
                told.insert(session.clone(), h);
            }
        }
    }
    waiting().on_rows = told;
}

/// One look at everything that waits.
fn pass(now: i64) {
    let entries: Vec<Entry> = waiting().entries.clone();
    let mut seen: HashSet<&str> = HashSet::new();
    for e in &entries {
        if e.item.gave_up.is_some() || now - e.sent_at >= msg_hold::HELD_MAX_AGE_MS {
            if e.not_before.is_none_or(|t| Instant::now() >= t) {
                let id = e.id.clone();
                spawn_once(&e.id, move || give_up(&id, now));
            }
            continue;
        }
        if seen.insert(&e.item.session) && may_go(e) {
            let session = e.item.session.clone();
            spawn_once(&e.item.session, move || release(&session));
        }
    }
}

/// A question K5 knows is open in `session`: kept with what waits there.
fn note_known(session: &str) {
    let changed: Vec<Entry> = {
        let mut w = waiting();
        let due = |e: &&mut Entry| e.item.session == session && !e.item.known && e.item.gave_up.is_none();
        w.entries
            .iter_mut()
            .filter(due)
            .map(|e| {
                e.item.known = true;
                e.clone()
            })
            .collect()
    };
    changed.iter().for_each(|e| e.save(None));
}

/// The daemon was away, and `session` (adopted again, or not yet) has
/// messages that waited because a question may be open there: its row waits
/// for that answer again.
pub(crate) fn recall_question(session: &str) {
    let since = waiting().entries.iter().filter(|e| e.item.session == session && e.item.known && e.item.gave_up.is_none()).map(|e| e.sent_at).min();
    if let Some(since) = since {
        crate::activity_store::asked_before(session, since);
    }
}

/// Run `f` on its own thread unless one already runs for `key`.
fn spawn_once(key: &str, f: impl FnOnce() + Send + 'static) {
    if !waiting().busy.insert(key.to_string()) {
        return;
    }
    let done = key.to_string();
    let spawned = crate::rt::spawn("k2-held-out", move || {
        struct Done(String);
        impl Drop for Done {
            fn drop(&mut self) {
                waiting().busy.remove(&self.0);
            }
        }
        let _done = Done(done);
        f();
    });
    if let Err(e) = spawned {
        log_debug!("[held] not started: {e}");
        waiting().busy.remove(key);
    }
}

/// May the first message waiting for this session be tried now?
fn may_go(e: &Entry) -> bool {
    if e.not_before.is_some_and(|t| Instant::now() < t) {
        return false;
    }
    let session = &e.item.session;
    let known = SessionId::parse(session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s));
    // Not in the map, yet alive: ptyd kept it through the restart and it
    // isn't adopted yet. Sending to its address now could wake a second
    // session for an agent that is running; it is adopted in a moment.
    if known.is_none() && crate::session_liveness::is_live(session) {
        return false;
    }
    let Some(live) = known.filter(|l| l.is_child_alive()) else { return true };
    if e.item.no_program {
        // Typed already: it is answered, not typed ([`type_in`]).
        if e.item.typed || e.item.submit_only {
            return true;
        }
        // What its pane takes doesn't wait for the terminal.
        if crate::pane_deliveries::route(session) == crate::pane_deliveries::Route::Typed && !runs_again(session, &live) {
            return false;
        }
    }
    // 0357 off: what waits goes in now, in order, as before 0.47.5.
    if !crate::workspace_msg::hold_on(&live) {
        return true;
    }
    let look = crate::prompt_gate::look(&live);
    if look.holds().is_some() {
        waiting().clear_since.remove(session);
        // Its input box seen once, right after a question: it is about to go
        // in, not to wait for the start.
        if look.asks || !matches!(look.says, k2_core::activity::prompt_screen::ScreenSays::InputBox { .. }) {
            note_asks(session, look.asks);
        }
        if look.late {
            note_late(session);
        }
        // Should only the screen have shown it, and that can't be read any
        // more, the row still knows. Only a question K5 knows, of an agent
        // that has shown it is ready: what only looks like a menu, or a new
        // agent's screen, says only what it shows now.
        if look.open.is_some() && crate::prompt_gate::proven(&live) {
            note_known(session);
            crate::activity_store::asked_before(session, now_ms());
        }
        return false;
    }
    let since = *waiting().clear_since.entry(session.clone()).or_insert_with(Instant::now);
    since.elapsed() >= CLEAR_FOR
}

/// The agent's AI program had ended in `live`: is one there again, and ready?
/// It has had the terminal for [`crate::prompt_gate::STARTS_WITHIN`] without a
/// break, and asks nothing. Nothing is written for the look. The process list
/// is read when the terminal changes hands, and after that once in that time.
fn runs_again(session: &str, live: &crate::session_lookup::LiveSession) -> bool {
    use crate::terminal_front::{group, look, Front};
    let (now, has_it) = (Instant::now(), group(&live.0));
    let before = waiting().front.get(session).copied().filter(|b| b.0 == has_it);
    if before.is_some_and(|b| now.duration_since(b.1) < crate::prompt_gate::STARTS_WITHIN) {
        return false;
    }
    let runs = look(&live.0) != Front::Prompt;
    let screen = crate::prompt_gate::look(live);
    let asks = screen.holds().is_some() || k2_core::activity::prompt_screen::menu_at_the_bottom(&screen.rows);
    if runs && !asks && before.is_some_and(|b| b.2) {
        return true;
    }
    waiting().front.insert(session.to_string(), (has_it, now, runs));
    false
}

// ── Typing it in ──────────────────────────────────────────────────────

/// How one try ended.
/// How far a message got in one session: its text in (`typed`), and when
/// it was accepted with steps owed, how many of those went in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Progress {
    pub typed: bool,
    pub submit_only: bool,
    pub submit_from: u32,
}

impl Item {
    fn progress(&self) -> Progress {
        Progress { typed: self.typed, submit_only: self.submit_only, submit_from: self.submit_from }
    }

    fn set_progress(&mut self, p: Progress) {
        self.typed = p.typed;
        self.submit_only = p.submit_only;
        self.submit_from = p.submit_from;
    }
}

/// The progress after a try in the same session (`moved` false): what went
/// in there before stays, with what this try added. In another session
/// (`moved`): that session's own progress only, nothing of the old one's.
pub(crate) fn next_progress(before: Progress, now: Progress, moved: bool) -> Progress {
    if moved {
        return now;
    }
    if now.submit_only {
        return now;
    }
    Progress { typed: before.typed || now.typed, ..before }
}

pub(crate) enum Tried {
    /// In the terminal, with its Enter. `busy`: the agent was mid-turn.
    Typed { session: String, busy: Option<bool>, woke: bool, wake_ms: Option<u64> },
    /// A pane session has it, held or accepted: the pane owns its delivery
    /// row from here (one owner per message), and nothing was typed.
    /// `delivered`: accepted already.
    Pane { session: String, delivered: bool },
    /// A prompt is open (again) in `session`. `progress`: how far the
    /// message got there.
    Open { session: Option<String>, progress: Progress },
    /// Not now (the terminal is busy, the agent isn't running).
    Later(&'static str),
    /// Not now: the agent's AI program isn't running in its terminal.
    NoProgram,
    /// Not now, but its text went in (a step after it was refused): the
    /// next try sends the owed steps only.
    LaterSubmitOnly(&'static str, Progress),
    /// Never: the agent isn't there any more. Why, and the same as a
    /// sentence for the person who sent it.
    Never(String, &'static str),
    /// Never: the agent (this workspace) was retired. Its sender is told.
    Retired(String),
    /// Never, and nothing of it goes to the recipient's inbox: its sender's
    /// workspace may not type there ([`crate::typing_rights`]). Why.
    NotAllowed(&'static str),
}

/// Type in what waits for `session`, in order, until a prompt opens.
fn release(session: &str) {
    loop {
        let next = waiting().entries.iter().find(|e| e.item.session == session && e.item.gave_up.is_none()).cloned();
        let Some(mut e) = next else { return };
        if e.item.thread.as_ref().is_some_and(doc_deleted) {
            log_debug!("[held] {}: its person deleted it; not typed", e.id);
            e.finish(|_, _| Ok(()));
            forget(&e.id);
            continue;
        }
        e.save(Some(now_ms()));
        let tried = e.on_its_db(|| {
            in_context(
                // Its Thread message, if any: a pane that takes it says so there.
                |c| *c = Context { releasing: true, thread: e.item.thread.clone(), ..Context::default() },
                || {
                    use crate::typing_rights::{as_command, for_workspace, SentBy, NOT_RECORDED};
                    let ws = match sent_by(&e.item) {
                        SentBy::NotKnown => return Tried::NotAllowed(NOT_RECORDED),
                        SentBy::Workspace(ws) => Some(ws),
                        SentBy::Others => None,
                    };
                    for_workspace(ws.as_deref(), || {
                        let _command = e.item.command.then(as_command);
                        k2_core::terminal::write_floor::with_acting(e.item.acting.clone(), || match e.item.person.as_deref() {
                            Some(msg) => crate::admin_agent::provenance::as_person(msg, || type_in(&e.item)),
                            None => type_in(&e.item),
                        })
                    })
                },
            )
        });
        // Back in the hold (a pane's raw refusal typed at a prompt, or not
        // now): its line says it waits at the prompt again, not the
        // `held_in_turn` its pane's queueing wrote.
        if let (Tried::Open { .. } | Tried::Later(_) | Tried::LaterSubmitOnly(..), Some(t)) = (&tried, e.item.thread.as_ref()) {
            e.on_its_db(|| show_on_thread(t, Some(STATE), Some(msg_hold::why_held(e.item.asks).0)));
        }
        match tried {
            Tried::Typed { session, busy, woke, wake_ms } => {
                log_debug!("[held] {} typed in: session={session} after {} s", e.id, (now_ms() - e.sent_at) / 1000);
                let off = turned_off(&session);
                if !off {
                    crate::prompt_watch::message_typed(&session);
                }
                let branch = if off { BRANCH_TURNED_OFF } else { "after_a_prompt" };
                let outcome = deliveries::Outcome {
                    delivered: true,
                    state: Some(if busy == Some(true) { deliveries::State::TypedInBusy } else { deliveries::State::TypedIn }),
                    attempts: Some(1),
                    woke,
                    wake_ms: wake_ms.map(|ms| ms as i64),
                    target_session_id: Some(session),
                    reason: None,
                    hint: None,
                    branch: Some(branch.into()),
                    recipient_busy: busy,
                    chatter_doc_id: None,
                };
                // Before its text goes: a lease with nothing behind it would let
                // the same slot fire again.
                e.fire_over(None);
                e.finish(|conn, id| {
                    if let Err(why) = deliveries::finish(conn, id, deliveries::rule::Writer::ReleaseTyped, &outcome) {
                        log_debug!("[held] {why}");
                    }
                    Ok(())
                });
                // A Postal message: its stored file goes now it is typed.
                if let Some(row) = e.item.delivery_id.clone().filter(|r| crate::postal_net::receive::has_stored_file(r)) {
                    e.land_again(row);
                }
                forget(&e.id);
                if let Some(t) = e.item.thread.as_ref() {
                    e.on_its_db(|| show_on_thread(t, None, None));
                }
            }
            Tried::Pane { session, delivered } => {
                log_debug!("[held] {} went to the agent's pane: session={session} delivered={delivered}", e.id);
                // The journal entry ends; the delivery row is the pane's. Its
                // Thread message: in the agent's turn now, or held by the pane
                // (`held_in_turn`, written by the pane's answer, then its
                // settle).
                e.finish(|_, _| Ok(()));
                forget(&e.id);
                if let Some(t) = e.item.thread.as_ref().filter(|_| delivered) {
                    e.on_its_db(|| show_on_thread(t, None, None));
                }
            }
            Tried::Open { session: at, progress } => {
                let moved = at.filter(|s| s != session);
                let mut w = waiting();
                w.clear_since.remove(session);
                for x in w.entries.iter_mut().filter(|x| x.item.session == session) {
                    if x.id == e.id {
                        let p = next_progress(x.item.progress(), progress, moved.is_some());
                        x.item.set_progress(p);
                        e.item.set_progress(p);
                        // A program runs where it went in: one that had ended
                        // before says nothing of it any more.
                        (x.item.no_program, e.item.no_program) = (false, false);
                    } else if moved.is_some() {
                        x.item.no_program = false;
                        // Nothing of the others went into the new session.
                        x.item.set_progress(Progress::default());
                    }
                }
                if let Some(to) = moved.as_deref() {
                    // The agent runs in a new session: all that waited for
                    // the old one waits for this one, in the same order.
                    for x in w.entries.iter_mut().filter(|x| x.item.session == session) {
                        x.item.session = to.to_string();
                    }
                    e.item.session = to.to_string();
                }
                drop(w);
                e.save(None);
                return;
            }
            Tried::Later(why) => {
                log_debug!("[held] {} waits on: {why}", e.id);
                e.save(None);
                put_off(&e.id, GONE_RETRY);
                return;
            }
            Tried::NoProgram => {
                e.save(None);
                put_off(&e.id, GONE_RETRY);
                note_no_program(session);
                return;
            }
            Tried::LaterSubmitOnly(why, progress) => {
                log_debug!("[held] {} is typed, its Return waits on: {why}", e.id);
                if let Some(x) = waiting().entries.iter_mut().find(|x| x.id == e.id) {
                    x.item.set_progress(progress);
                    x.item.no_program = false;
                }
                e.item.set_progress(progress);
                e.item.no_program = false;
                e.save(None);
                put_off(&e.id, GONE_RETRY);
                return;
            }
            Tried::Never(why, say) => {
                // Saved with its `gave_up`: a crash from here on
                // takes it to the inbox and never sends it again.
                let now = now_ms();
                mark_given_up(&mut waiting(), &e.id, &why, say, now);
                e.item.gave_up.get_or_insert_with(|| GaveUp { why: why.to_string(), say: say.to_string(), at: now });
                e.save(None);
            }
            Tried::Retired(workspace) => {
                end_retired(&e, &workspace);
            }
            Tried::NotAllowed(why) => {
                log_debug!("[held] {}: its sender may not type there; dropped", e.id);
                e.fire_over(Some(why));
                e.finish(|conn, id| {
                    if let Err(err) = deliveries::finish_held(conn, id, why, Landed::Nowhere) {
                        log_debug!("[held] {id}: {err}");
                    }
                    Ok(())
                });
                forget(&e.id);
                e.on_its_db(|| {
                    if let Some(t) = e.item.thread.as_ref() {
                        show_on_thread(t, Some(doc::DELIVERY_FAILED), Some(SAY_UNREACHABLE));
                    }
                    tell_sender(&e, Landed::Nowhere);
                });
            }
        }
    }
}

/// Who sent a held message.
fn sent_by(item: &Item) -> crate::typing_rights::SentBy {
    use crate::typing_rights::SentBy;
    match (&item.sender, item.delivery_id.as_deref()) {
        (Some(ws), _) => SentBy::Workspace(ws.clone()),
        (None, Some(id)) if !item.sender_known => crate::typing_rights::sent_by(id),
        (None, _) => SentBy::Others,
    }
}

/// One try: the session it was held for, else the address it was sent to.
fn type_in(item: &Item) -> Tried {
    // Read by the program that has ended, or gone with it: nobody can tell.
    let ended = item.no_program && (item.typed || item.submit_only);
    let live = SessionId::parse(&item.session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s)).filter(|l| l.is_child_alive());
    match (live, item.address.as_deref()) {
        (Some(live), _) if ended => workspace_msg::held_stop(&live).unwrap_or_else(ended_after_typing),
        (None, Some(to)) if ended => workspace_msg::held_target(to).map_or_else(|stop| stop, |_| ended_after_typing()),
        (None, None) if ended => ended_after_typing(),
        (Some(live), _) => workspace_msg::type_held(&live, &item.payload, item.untrusted, item.progress(), item.delivery_id.as_deref()),
        (None, Some(to)) => workspace_msg::send_held(to, &item.payload, item.untrusted, item.wake, item.delivery_id.as_deref()),
        (None, None) => Tried::Never(SESSION_ENDED.to_string(), SAY_SESSION_ENDED),
    }
}

/// A held message's text went into `live`, and something stopped its Enter: a
/// prompt, or the end of its program. Then nobody can tell whether it was read.
pub(crate) fn stopped_after_text(live: &crate::session_lookup::LiveSession, progress: Progress) -> Tried {
    if crate::typing_rights::no_program(&live.0) {
        return ended_after_typing();
    }
    Tried::Open { session: Some(live.session_id().to_string()), progress }
}

/// The program ended after the text was typed: never typed again.
pub(crate) fn ended_after_typing() -> Tried {
    Tried::Never(msg_hold::ENDED_AFTER_TYPING.to_string(), SAY_ENDED)
}

/// What became of a message that waited for an agent when it was retired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ended {
    pub id: String,
    pub sender: String,
    /// Its sender got a note in its own inbox. False: a person, or an agent
    /// that isn't on this server.
    pub told: bool,
}

/// Retired workspace `project_id`: every message that still waits for it is
/// answered, never typed. One whose session is being looked at in this
/// moment is waited for, at most [`LOOK_ENDS`] for all of them: the look is
/// short, and it may have read the retirement or not. (Past that, the next
/// look meets the same check and answers it.)
pub(crate) fn end_for_retired(project_id: &str) -> Vec<Ended> {
    let all: Vec<Entry> = waiting().entries.clone();
    let until = Instant::now() + LOOK_ENDS;
    all.iter()
        .filter(|e| {
            let of = crate::retire_guard::Subject {
                cwd: e.item.workspace.as_deref(),
                session_id: Some(e.item.session.as_str()),
                ..Default::default()
            };
            e.on_its_db(|| crate::retire_guard::retired_of(of)).as_deref() == Some(project_id)
        })
        .filter_map(|e| {
            // A give-up runs under the message's own id.
            while {
                let w = waiting();
                w.busy.contains(&e.item.session) || w.busy.contains(&e.id)
            } {
                if Instant::now() >= until {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            end_retired(e, project_id)
        })
        .collect()
}

/// Message `e` waited for an agent that is retired now: it is kept in that
/// agent's inbox (its folder stays), its delivery row and its Thread message
/// say it was not delivered and why, and its sender is told once. `None`:
/// someone else ended it first, or is ending it now.
///
/// Claimed under its own id (a give-up's key), so one ender
/// acts; it stays in the hold ([`waits`]) until its row is settled, so a
/// Postal landing never takes its stored file for one a restart left.
fn end_retired(e: &Entry, project_id: &str) -> Option<Ended> {
    {
        let mut w = waiting();
        if !w.entries.iter().any(|x| x.id == e.id) || !w.busy.insert(e.id.clone()) {
            return None;
        }
    }
    struct Claim(String);
    impl Drop for Claim {
        fn drop(&mut self) {
            let mut w = waiting();
            w.entries.retain(|x| x.id != self.0);
            w.busy.remove(&self.0);
        }
    }
    let _claim = Claim(e.id.clone());
    let reason = k2_core::agent_retirement::REASON;
    let row = e.item.delivery_id.as_deref().and_then(|id| deliveries::get(&e.db.lock(), id));
    let sender_ws = row.as_ref().and_then(|d| d.sender_workspace_id.clone());
    let sender = row
        .and_then(|d| d.sender_label)
        .unwrap_or_else(|| e.item.from.split(" · ").next().unwrap_or("").trim().to_string());
    log_debug!("[held] {}: its agent was retired; not typed", e.id);
    let (agent, hint) = e.on_its_db(|| crate::agent_retirement_routes::told(project_id, sender_ws.as_deref()));
    let outcome = deliveries::Outcome {
        delivered: false,
        state: Some(deliveries::State::Failed),
        reason: Some(reason.to_string()),
        hint: Some(hint.clone()),
        ..Default::default()
    };
    #[cfg(all(test, unix))]
    testing::at_retire_settle(&e.id);
    e.fire_over(Some(reason));
    if e.memory_only {
        // A Postal message held typed at a prompt: its row says what the
        // retire answers (as below, never "reached nowhere"),
        // then its stored file lands again: the retired agent's inbox, once
        // (its folder stays), and no Thread line.
        if let Some(row) = e.item.delivery_id.as_deref().filter(|r| crate::postal_net::receive::has_stored_file(r)) {
            {
                let conn = e.db.lock();
                if let Err(err) = deliveries::finish(&conn, row, deliveries::rule::Writer::FinishHeld, &outcome) {
                    log_debug!("[held] {row}: {err}");
                }
            }
            e.land_again(row.to_owned());
        }
        // Any other sender keeps its own copy and was told it wasn't held.
        return Some(Ended { id: e.id.clone(), sender, told: false });
    }
    if !matches!(e.on_its_db(|| to_inbox(e, &hint)), InInbox::Yes) {
        log_debug!("[held] {}: not kept in the retired agent's inbox", e.id);
    }
    e.finish(|conn, id| {
        if let Err(why) = deliveries::finish(conn, id, deliveries::rule::Writer::FinishHeld, &outcome) {
            log_debug!("[held] {why}");
        }
        Ok(())
    });
    if let Some(t) = e.item.thread.as_ref() {
        e.on_its_db(|| show_on_thread(t, Some(doc::DELIVERY_FAILED), Some(&hint)));
    }
    let told = e.on_its_db(|| crate::agent_retirement_routes::tell_workspace(sender_ws.as_deref(), &agent, "message", &e.id, &hint));
    Some(Ended { id: e.id.clone(), sender, told })
}

fn forget(id: &str) {
    waiting().entries.retain(|e| e.id != id);
}

fn put_off(id: &str, by: Duration) {
    if let Some(e) = waiting().entries.iter_mut().find(|e| e.id == id) {
        e.not_before = Some(Instant::now() + by);
    }
}

// ── The inbox ─────────────────────────────────────────────────────────

/// Message `id` is never typed from here on; `pass` takes it to the inbox.
fn mark_given_up(w: &mut Waiting, id: &str, why: &str, say: &str, now: i64) {
    if let Some(e) = w.entries.iter_mut().find(|e| e.id == id) {
        e.not_before = None;
        e.item.gave_up.get_or_insert_with(|| GaveUp { why: why.to_string(), say: say.to_string(), at: now });
    }
}

/// The agent never took it: the recipient's inbox, then the outcome.
fn give_up(id: &str, now: i64) {
    let e = {
        let mut w = waiting();
        let Some(session) = w.entries.iter().find(|e| e.id == id).map(|e| e.item.session.clone()) else { return };
        if w.busy.contains(&session) {
            // It may be going in this moment; the next look decides.
            return;
        }
        mark_given_up(&mut w, id, msg_hold::HELD_TOO_LONG, SAY_TOO_LONG, now);
        w.entries.iter().find(|e| e.id == id).cloned()
    };
    let Some(e) = e else { return };
    let Some(owed) = e.item.gave_up.clone() else { return };
    if e.memory_only {
        // A Postal message held typed at a prompt: its row fails, and its
        // stored file lands again (the inbox item, once). The
        // row says the inbox has it (the landing writes the item from the
        // stored file; the landing's own record is kept).
        if let Some(row) = e.item.delivery_id.as_deref().filter(|r| crate::postal_net::receive::has_stored_file(r)) {
            {
                let conn = e.db.lock();
                let failed = deliveries::Outcome {
                    delivered: false,
                    state: Some(deliveries::State::Failed),
                    reason: Some(Landed::Inbox.reason(&owed.why)),
                    ..Default::default()
                };
                if let Err(err) = deliveries::finish(&conn, row, deliveries::rule::Writer::FinishHeld, &failed) {
                    log_debug!("[held] {row}: {err}");
                }
            }
            e.land_again(row.to_owned());
        }
        log_debug!("[held] {id}: given up ({}); its sender keeps its own copy", owed.why);
        e.fire_over(Some(&owed.why));
        forget(id);
        return;
    }
    // Why it failed is kept first: a crash from here on never types it.
    e.save(None);
    if let Some(row) = e.item.delivery_id.as_deref() {
        let conn = e.db.lock();
        if let Err(err) = deliveries::hold_at_prompt(&conn, row, deliveries::rule::Writer::GiveUpMoving, None, msg_hold::MOVING_REASON, None) {
            log_debug!("[held] {row}: {err}");
        }
    }
    let (landed, also) = match e.on_its_db(|| to_inbox(&e, &owed.why)) {
        InInbox::Yes => (Landed::Inbox, ""),
        InInbox::Nowhere => (Landed::Nowhere, SAY_NO_WORKSPACE),
        InInbox::NotYet if now - owed.at >= msg_hold::INBOX_TRIES_MAX_AGE_MS => (Landed::Nowhere, SAY_UNWRITABLE),
        InInbox::NotYet => {
            put_off(&e.id, Duration::from_millis(msg_hold::INBOX_RETRY_EVERY_MS as u64));
            return;
        }
    };
    log_debug!("[held] {}: {} ({landed:?})", e.id, owed.why);
    e.fire_over(Some(&landed.reason(&owed.why)));
    // A row the pane owns keeps the pane's refusal (finish_held leaves it),
    // so its sender is told here, wherever the message landed.
    let pane_owned = e.item.delivery_id.as_deref().is_some_and(|row| deliveries::pane_owned(&e.db.lock(), row));
    e.finish(|conn, id| {
        if let Err(err) = deliveries::finish_held(conn, id, &owed.why, landed) {
            log_debug!("[held] {id}: {err}");
        }
        Ok(())
    });
    forget(&e.id);
    e.on_its_db(|| {
        if let Some(t) = e.item.thread.as_ref() {
            let state = if landed == Landed::Inbox { doc::DELIVERY_IN_INBOX } else { doc::DELIVERY_FAILED };
            show_on_thread(t, Some(state), Some(format!("{} {also}", owed.say).trim()));
        }
        if landed.tells_sender() || pane_owned {
            tell_sender(&e, landed);
        }
    });
}

/// Did a message get its inbox item?
enum InInbox {
    Yes,
    /// Not written now: try again.
    NotYet,
    /// There is no inbox for it.
    Nowhere,
}

/// The inbox item, once per message.
fn to_inbox(e: &Entry, why: &str) -> InInbox {
    use std::path::Path;
    let Some(ws) = e.item.workspace.as_deref() else {
        log_debug!("[held] {}: no workspace for its inbox item", e.id);
        return InInbox::Nowhere;
    };
    if !Path::new(ws).is_dir() {
        let registered = {
            let conn = e.db.lock();
            k2_core::workspace::agent_identity::resolve_project_id(&conn, ws).is_some()
        };
        // A registered folder that is missing can come back.
        return if registered { InInbox::NotYet } else { InInbox::Nowhere };
    }
    // The line about a package that is in the inbox already.
    if e.item.via == "inbox" {
        return InInbox::Yes;
    }
    let marker = format!("delivery-id: {}", e.id);
    if !k2_core::inbox::search(Path::new(ws), &marker).is_empty() {
        return InInbox::Yes;
    }
    let who = e.item.from.split(" · ").next().unwrap_or("").trim();
    let who = if who.is_empty() { "unknown" } else { who };
    let body = format!(
        "{}\n\n({PRODUCT_NAME}: this did not reach the agent live: {why}.)\n\n<!-- {marker} -->",
        e.item.payload
    );
    match k2_core::inbox::compose(Path::new(ws), &format!("Message from {who}"), &body, None, Some("msg"), Some(who)) {
        Ok(_) => InInbox::Yes,
        Err(err) => {
            log_debug!("[held] {}: inbox item not written: {err}", e.id);
            InInbox::NotYet
        }
    }
}

/// A message that reached nowhere, or one the agent's pane refused: one
/// line to the agent that sent it, if it is running. Its delivery row says
/// it either way.
fn tell_sender(e: &Entry, landed: Landed) {
    let Some(id) = e.item.delivery_id.as_deref() else { return };
    let sender = {
        let conn = e.db.lock();
        deliveries::get(&conn, id).and_then(|d| {
            let ws = d.sender_workspace_id?;
            let path: Option<String> = conn.query_row("SELECT path FROM projects WHERE id = ?1", [&ws], |r| r.get(0)).ok();
            path.map(|p| (p, d.target))
        })
    };
    let Some((path, to)) = sender else {
        log_debug!("[held] {id}: reached nowhere, and its sender has no session to tell");
        return;
    };
    let line = if landed == Landed::Inbox {
        format!("[{CLI_NAME} msg] Your message to {to} didn't reach the agent: its pane didn't take it. It is in the recipient's inbox, so it needn't be sent again. To see why: {CLI_NAME} msg show {id}")
    } else {
        format!("[{CLI_NAME} msg] Your message to {to} reached neither the agent nor its inbox, and {PRODUCT_NAME} won't try again: send it again if it still matters. To see why: {CLI_NAME} msg show {id}")
    };
    refusing(|| match workspace_msg::send_held(&path, &line, false, false, None) {
        Tried::Typed { .. } | Tried::Pane { .. } => {}
        _ => log_debug!("[held] {id}: its sender isn't at its prompt; its row says it"),
    });
}

// ── The Thread message's own state ────────────────────────────────────

fn doc_deleted(t: &ThreadDoc) -> bool {
    matches!(k2_core::overlay::get_doc(&t.doc_id), Ok(Some(d)) if d.deleted)
}

fn show_on_thread(t: &ThreadDoc, state: Option<&str>, reason: Option<&str>) {
    if let Err(e) = crate::overlay_routes::set_delivery_state(&t.addr, &t.doc_id, state, reason) {
        log_debug!("[held] {}: the Thread doesn't show it: {e}", t.doc_id);
    }
}

/// The delivery path of a held message the workspace's switch let go
/// (0357 turned off): `k5 msg show` says so.
pub(crate) const BRANCH_TURNED_OFF: &str = "hold_turned_off";

/// The workspace `session` runs in has the hold off now.
fn turned_off(session: &str) -> bool {
    SessionId::parse(session)
        .and_then(|s| crate::session_lookup::lookup_by_session_id(&s))
        .is_some_and(|l| !crate::workspace_msg::hold_on(&l))
}

/// 0357: a workspace's hold was turned off. What waits there goes in now,
/// in order, the way messages went before 0.47.5.
pub(crate) fn hold_turned_off() {
    if waiting().entries.is_empty() {
        return;
    }
    start();
}

// ── Boot ──────────────────────────────────────────────────────────────

/// Boot: what a restart left waiting waits again, in order. One whose
/// typing had begun may have arrived: it goes to the inbox instead.
/// Returns how many.
pub(crate) fn restore(db: &Arc<DbLock>, rows: Vec<journal::JournalRow>) -> usize {
    let now = now_ms();
    let mut n = 0;
    let mut sessions: HashSet<String> = HashSet::new();
    for row in rows.into_iter().filter(journal::is_held) {
        let mut item: Item = match serde_json::from_str(&row.body) {
            Ok(i) => i,
            Err(e) => {
                log_debug!("[held] boot: {} can't be read ({e}); dropped", row.id);
                {
                    let conn = db.lock();
                    let _ = journal::finish(&conn, &row.id);
                }
                // Its delivery row fails below; its Thread message must not
                // say it waits for ever either.
                let thread = serde_json::from_str::<serde_json::Value>(&row.body).ok().and_then(|v| serde_json::from_value::<ThreadDoc>(v["thread"].clone()).ok());
                if let Some(t) = thread {
                    show_on_thread(&t, Some(doc::DELIVERY_FAILED), Some(SAY_UNREADABLE));
                }
                continue;
            }
        };
        if row.started_at.is_some() && item.gave_up.is_none() {
            item.gave_up = Some(GaveUp { why: CUT_OFF.to_string(), say: SAY_CUT_OFF.to_string(), at: now });
        }
        let entry = Entry { id: row.id, sent_at: row.queued_at, item, db: db.clone(), memory_only: false, not_before: None };
        entry.save(None);
        if let Some(s) = SessionId::parse(&entry.item.session).filter(|_| entry.item.first) {
            crate::prompt_gate::starts_with_message(&s);
        }
        sessions.insert(entry.item.session.clone());
        waiting().entries.push(entry);
        n += 1;
    }
    sessions.iter().for_each(|s| recall_question(s));
    // A row that says held with no text kept for it: a Postal message whose
    // stored file is its text is settled to the inbox (never typed again:
    // nobody knows whether the prompt was answered); any other
    // has no one left to finish it, and fails.
    let held = {
        let conn = db.lock();
        deliveries::held_without_text(&conn).unwrap_or_else(|e| {
            log_debug!("[held] boot: {e}");
            Vec::new()
        })
    };
    for id in held {
        if crate::postal_net::receive::settle_held_on_boot(&id) {
            continue;
        }
        let conn = db.lock();
        if let Err(e) = deliveries::fail_held(&conn, &id, deliveries::RESTARTED_WHILE_HELD) {
            log_debug!("[held] boot: {id}: {e}");
        }
    }
    if n > 0 {
        log_debug!("[held] boot: {n} message(s) still wait for a prompt to be answered");
        start();
    }
    n
}

#[cfg(all(test, unix))]
pub(crate) mod testing {
    use super::*;

    static RETIRE_SETTLES: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());

    /// `end_retired`, just before it settles message `id`'s row: is the
    /// message still in the hold ([`waits`])?
    pub fn at_retire_settle(id: &str) {
        let still = waits(id);
        RETIRE_SETTLES.lock().unwrap_or_else(|p| p.into_inner()).push((id.to_string(), still));
    }

    /// A give-up (or anything else) running for `key` now, until dropped.
    pub fn busy(key: &str) -> impl Drop {
        struct Busy(String);
        impl Drop for Busy {
            fn drop(&mut self) {
                waiting().busy.remove(&self.0);
            }
        }
        assert!(waiting().busy.insert(key.to_string()), "{key} is busy already");
        Busy(key.to_string())
    }

    /// What [`at_retire_settle`] saw for `id`, if a retire settled it.
    pub fn held_at_retire_settle(id: &str) -> Option<bool> {
        RETIRE_SETTLES.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(x, _)| x == id).map(|(_, s)| *s)
    }

    /// Run `f` as a held message's release for the Thread message `doc_id`
    /// of `addr` runs (its own try, in its Thread's context).
    pub fn releasing_for<R>(addr: &str, doc_id: &str, f: impl FnOnce() -> R) -> R {
        let thread = Some(ThreadDoc { addr: addr.to_string(), doc_id: doc_id.to_string() });
        in_context(|c| *c = Context { releasing: true, thread, ..Context::default() }, f)
    }

    /// Forget what waits for `session`, as a stopped daemon does.
    pub fn stop(session: &str) {
        waiting().entries.retain(|e| e.item.session != session);
    }

    pub fn count(session: &str) -> usize {
        waiting().entries.iter().filter(|e| e.item.session == session).count()
    }

    /// What waits for `session`: each one's text, address and sender.
    pub fn held(session: &str) -> Vec<(String, Option<String>, String)> {
        waiting().entries.iter().filter(|e| e.item.session == session).map(|e| (e.item.payload.clone(), e.item.address.clone(), e.item.from.clone())).collect()
    }

    /// The session ended: what waits for it waits for a session that isn't
    /// running (a new id), so the next try sends it to its address.
    pub fn orphan(session: &str) -> String {
        let gone = uuid::Uuid::new_v4().to_string();
        for e in waiting().entries.iter_mut().filter(|e| e.item.session == session) {
            e.item.session = gone.clone();
            e.not_before = None;
        }
        gone
    }

    /// What waits for `session` now, to put back later as a crash would
    /// leave it (its outcome not yet written).
    pub struct Snapshot(Vec<Entry>);

    pub fn snapshot(session: &str) -> Snapshot {
        Snapshot(waiting().entries.iter().filter(|e| e.item.session == session).cloned().collect())
    }

    /// Put a snapshot back, waiting for `session`: everything runs again.
    pub fn put_back(s: Snapshot, session: &str) {
        let mut w = waiting();
        for mut e in s.0 {
            e.item.session = session.to_string();
            e.not_before = None;
            w.entries.push(e);
        }
    }

    /// What has `session`'s terminal now has been a program for a while.
    pub fn had_a_program(session: &str) {
        let live = SessionId::parse(session).and_then(|s| crate::session_lookup::lookup_by_session_id(&s)).expect("live");
        let since = Instant::now().checked_sub(crate::prompt_gate::STARTS_WITHIN * 2).expect("the clock");
        waiting().front.insert(session.to_string(), (crate::terminal_front::group(&live.0), since, true));
    }

    /// Everything waiting for `session` was sent `by_ms` earlier.
    pub fn age(session: &str, by_ms: i64) {
        for e in waiting().entries.iter_mut().filter(|e| e.item.session == session) {
            e.sent_at -= by_ms;
            e.not_before = None;
            if let Some(g) = e.item.gave_up.as_mut() {
                g.at -= by_ms;
            }
        }
    }
}

#[cfg(test)]
mod submit_only_tests {
    use super::*;

    /// "Only the Return is owed" is kept with the message (a restart keeps
    /// it), apart from the prompt's typed bit; a row from before it has it
    /// off.
    #[test]
    fn submit_only_is_kept_with_the_message_and_off_for_older_rows() {
        let old: Item = serde_json::from_value(serde_json::json!({"session": "s", "payload": "p", "typed": true, "from": "f", "via": "v"})).unwrap();
        assert!(old.typed && !old.submit_only);
        let owed = Item { submit_only: true, submit_from: 2, ..old.clone() };
        let back: Item = serde_json::from_str(&serde_json::to_string(&owed).unwrap()).unwrap();
        assert!(back.submit_only && back.typed && back.submit_from == 2);
        assert_eq!(old.submit_from, 0);
    }

    fn p(typed: bool, submit_only: bool, submit_from: u32) -> Progress {
        Progress { typed, submit_only, submit_from }
    }

    /// A message moved to another session (its first one ended) carries
    /// only that session's progress, never the first one's: so B never gets
    /// the text twice, nor a bare Return for a text it never took.
    #[test]
    fn a_moved_message_keeps_only_the_new_sessions_progress() {
        // A: nothing typed; B took the text, refused its Return.
        assert_eq!(next_progress(p(false, false, 0), p(true, true, 0), true), p(true, true, 0));
        // A: only the Return owed; B had a prompt open and took nothing.
        assert_eq!(next_progress(p(true, true, 1), p(false, false, 0), true), p(false, false, 0));
        // B refused the text itself: nothing typed there either.
        assert_eq!(next_progress(p(true, true, 0), Progress::default(), true), Progress::default());
    }

    /// In the same session what went in stays: a prompt that opens later
    /// doesn't make a typed text untyped, and owed steps keep their place.
    #[test]
    fn the_same_session_keeps_its_progress() {
        assert_eq!(next_progress(p(true, false, 0), p(false, false, 0), false), p(true, false, 0));
        assert_eq!(next_progress(p(true, true, 1), p(false, false, 0), false), p(true, true, 1));
        assert_eq!(next_progress(p(true, true, 1), p(true, true, 2), false), p(true, true, 2));
        assert_eq!(next_progress(p(false, false, 0), p(true, false, 0), false), p(true, false, 0));
    }
}
