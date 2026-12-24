//! Turns in for live pane sessions (§6.1; S4a).
//!
//! Every message to an agent ends in one function, the typed chokepoint
//! (`workspace_msg::inject_framed_locked`). For a **live pane session** the
//! branch in front of it (`workspace_msg::inject_and_submit_with_timeout_as`)
//! queues a `deliver` command instead and waits for the pane's word; a
//! session that is not a pane session is typed into, with the same bytes a
//! plain typed session gets.
//!
//! - [`route`]: how a session is recognised: the pane-session cache's
//!   state, in memory, read once per delivery. Never the provider, the
//!   workspace's setting or the program's name.
//! - [`Tag`]: the delivery id and source every pane delivery carries. The
//!   id names its origin ([`k2_core::pane::origin`]), so a late failure
//!   reaches where its sender looks.
//! - [`queue`] and [`wait`]: the branch's two halves. The caller holds the
//!   per-session inject lock around [`queue`] only, never around the wait.
//! - [`waiter`]: the per-command waiter the sinks wake.
//! - [`sink`]: the S4 [`crate::pane_link::sink::PaneEventSink`]. It only
//!   writes rows and wakes waiters; everything else goes to [`worker`].
//! - [`worker`]: the sinks' worker thread: the late-failure function per
//!   source, the typed fallback of a raw refusal, the fallback sources'
//!   inbox and Chatter writes, Chatter at acceptance, the boot reconcile
//!   and the kept-text scan.
//!
//! **The gate is closed:** `Gates::CURRENT.rewrite_built` is false, so no
//! real launch is a pane launch and none of this runs in production. Tests
//! open the gates through S8b's test override.
//!
//! **No message body is logged.** Log lines carry session ids, numbers,
//! delivery ids, states and a text's hash and size.

pub mod sink;
pub(crate) mod thread_state;
pub mod waiter;
pub mod worker;

#[cfg(test)]
mod tests;

use std::time::Duration;

use k2_core::log_debug;
use k2_core::pane::commands::{self, EnqueueError};
use k2_core::pane::origin::Origin;
use k2_core::pane::sessions::{pty_cache, PaneState, RawFor};
use k5_agent_link::{Command, DeliverySource, DeliveryState};

use waiter::{Key, Ticket};

/// The reason a delivery to a stalled session is held with (PRD §9).
pub const STALLED_REASON: &str = "agent link stalled";
/// The reason a delivery to a dead pane session fails with, at once.
pub const DEAD_REASON: &str = "the agent's pane has ended";

/// A pane delivery's id and source, made once by the source before any
/// retry, passed down as an argument (S4a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// `msg_deliveries` id for a recorded send; else an id made by
    /// [`Origin::new_id`].
    pub delivery_id: String,
    pub source: DeliverySource,
    /// The workspace folder the cascade resolved the target to (never a
    /// sidecar's worktree): where a fallback's inbox item lands.
    pub workspace: Option<String>,
    /// The sidecar's full address, when the target is one.
    pub sidecar: Option<String>,
    /// A heartbeat's whole body beside its pointer (S4b; S5b for the
    /// pinned-chat path): a turn whose text is exactly `pointer` takes
    /// `body` when it fits the link ([`whole_fits`]). Any other turn on
    /// this tag (a restart's brief before it, say) sends its own text.
    pub whole: Option<WholeBody>,
}

/// [`Tag::whole`]: the pointer as the cascade frames it, and the whole
/// body framed the same way. `Debug` gives sizes only: a body is never
/// logged.
#[derive(Clone, PartialEq, Eq)]
pub struct WholeBody {
    pub pointer: String,
    pub body: String,
}

impl std::fmt::Debug for WholeBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WholeBody({} bytes for a {}-byte pointer)", self.body.len(), self.pointer.len())
    }
}

impl Tag {
    /// A new id for `origin`.
    pub fn new(origin: Origin, source: DeliverySource) -> Tag {
        Tag { delivery_id: origin.new_id(), source, workspace: None, sidecar: None, whole: None }
    }

    /// A recorded send: its `msg_deliveries` id.
    pub fn recorded(delivery_id: &str, source: DeliverySource) -> Tag {
        Tag { delivery_id: delivery_id.to_owned(), source, workspace: None, sidecar: None, whole: None }
    }

    /// The same delivery with another source (a wake's prompt).
    pub fn with_source(&self, source: DeliverySource) -> Tag {
        Tag { source, ..self.clone() }
    }

    /// The same delivery carrying a heartbeat's whole body for the turn
    /// whose text is `pointer` ([`Tag::whole`]).
    pub fn with_whole(self, pointer: String, body: String) -> Tag {
        Tag { whole: Some(WholeBody { pointer, body }), ..self }
    }

    /// The whole body for a turn whose text is `text`: only the pointer's
    /// own turn takes it.
    pub fn whole_for(&self, text: &str) -> Option<&str> {
        self.whole.as_ref().filter(|w| w.pointer == text).map(|w| w.body.as_str())
    }

    /// The facts stored with the command at its queueing: the workspace
    /// the cascade resolved (else the live session's folder) and the
    /// sidecar it was for.
    pub fn facts(&self, cwd: &str, untrusted: bool) -> commands::QueueFacts {
        commands::QueueFacts {
            workspace: self.workspace.clone().or_else(|| Some(cwd.to_owned()).filter(|c| !c.is_empty())),
            untrusted,
            sidecar: self.sidecar.clone(),
            typed_form: None,
        }
    }

    /// Where it came from (read back from the id).
    pub fn origin(&self) -> Origin {
        Origin::of(&self.delivery_id)
    }

    /// The source a cascade `via` stands for. `msg`, `talk` and `v1` are
    /// `k2 msg`; anything not listed is a message too (the eight sources
    /// are fixed: add none).
    pub fn source_for_via(via: &str) -> DeliverySource {
        match via {
            "inbox" => DeliverySource::InboxWake,
            "thread" => DeliverySource::Thread,
            "compose" => DeliverySource::Compose,
            "heartbeat" => DeliverySource::Heartbeat,
            _ => DeliverySource::Msg,
        }
    }
}

/// The headroom a whole heartbeat body leaves under the link's limit for
/// the command's JSON (S4b): its stored facts and the pointer it carries as
/// its typed form.
pub const WHOLE_BODY_HEADROOM: usize = 64 * 1024;

/// Does a whole heartbeat body go to a pane as one `deliver` (its JSON, as
/// the command stores it, within `MAX_DELIVER_BYTES` less the headroom)?
/// Else the pointer goes, as for typed keys.
pub fn whole_fits(whole: &str) -> bool {
    serde_json::to_string(whole).is_ok_and(|j| j.len() + WHOLE_BODY_HEADROOM <= k5_agent_link::MAX_DELIVER_BYTES)
}

/// Did the delivery `delivery_id` go to a pane as a whole body?
/// Recorded by [`queue`] when it queues one (a whole body keeps its
/// pointer as its typed form), so the run row says what was sent, never
/// what might have been; the command's body is gone once it settles, so
/// this daemon keeps the ids it queued whole (the newest 1024).
pub fn whole_was_sent(delivery_id: &str) -> bool {
    whole_sent_ids().lock().unwrap_or_else(|e| e.into_inner()).iter().any(|i| i == delivery_id)
}

fn whole_sent_ids() -> &'static std::sync::Mutex<std::collections::VecDeque<String>> {
    static IDS: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<String>>> = std::sync::OnceLock::new();
    IDS.get_or_init(Default::default)
}

pub(crate) fn note_whole_sent(delivery_id: &str) {
    let mut ids = whole_sent_ids().lock().unwrap_or_else(|e| e.into_inner());
    if !ids.iter().any(|i| i == delivery_id) {
        if ids.len() >= 1024 {
            ids.pop_front();
        }
        ids.push_back(delivery_id.to_owned());
    }
}

/// The tag of a first turn K2 itself composes for a session it opens (a
/// new sidecar's brief pointer, a reopened conversation's first message,
/// a recovered sidecar's restart): a message with no row for
/// its sender to look at (`Origin::Unrecorded`), so its text is kept and a
/// late failure falls back to the workspace's inbox, naming the sidecar.
pub fn first_turn_tag(workspace: &str, sidecar: Option<&str>, source: DeliverySource) -> Tag {
    Tag {
        delivery_id: Origin::Unrecorded.new_id(),
        source,
        workspace: Some(workspace.to_owned()).filter(|w| !w.is_empty()),
        sidecar: sidecar.map(str::to_owned),
        whole: None,
    }
}

/// How the cascade treats a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Not a pane session, or a pane session with the raw CLI open: the
    /// typed path, unchanged.
    Typed,
    /// A pane session that takes commands (starting, live, stalled, or
    /// signing in: the pane holds it): queue a `deliver`. `stalled` says
    /// the link is quiet.
    Pane { stalled: bool },
    /// A pane session that has ended while its child may still run: fail
    /// at once, nothing typed, nothing queued.
    Dead,
}

/// The route for `session_id`, from the pane-session cache (in memory).
pub fn route(session_id: &str) -> Route {
    let Some(e) = pty_cache::entry(session_id) else {
        return Route::Typed;
    };
    match e.state {
        Some(PaneState::Starting) | Some(PaneState::Live) | None => Route::Pane { stalled: false },
        Some(PaneState::Stalled) => Route::Pane { stalled: true },
        // The raw CLI is the vendor's own app: typed into.
        // Sign-in, or a pane too old to say which: queued, never typed.
        Some(PaneState::Raw) => match e.raw_for {
            Some(RawFor::RawCli) => Route::Typed,
            _ => Route::Pane { stalled: false },
        },
        Some(PaneState::Dead) => Route::Dead,
    }
}

/// A refusal with the raw reason can reach the daemon before the pane's
/// `raw_open` event (separate calls): wait a little for the raw state to be
/// known before typing or queueing it again. Returns at once
/// when the session is raw or gone.
pub fn wait_for_raw_state(session_id: &str) {
    let until = std::time::Instant::now() + RAW_STATE_WAIT;
    while std::time::Instant::now() < until {
        match pty_cache::entry(session_id).and_then(|e| e.state) {
            Some(PaneState::Live) | Some(PaneState::Starting) | Some(PaneState::Stalled) => {
                std::thread::sleep(Duration::from_millis(100));
            }
            _ => return,
        }
    }
}

/// How long [`wait_for_raw_state`] waits.
pub const RAW_STATE_WAIT: Duration = Duration::from_secs(5);

/// The live session's folder, for a fallback that must outlive it (taken
/// at the queueing: a PTY exit empties the live map first).
pub fn workspace_of_live(session_id: &str) -> Option<String> {
    let sid = k2_core::session::SessionId::parse(session_id)?;
    crate::session_lookup::lookup_by_session_id(&sid).map(|l| l.cwd()).filter(|p| !p.is_empty())
}

/// Is the session signing in (the vendor's login command has the PTY)?
pub fn signing_in(session_id: &str) -> bool {
    pty_cache::entry(session_id).is_some_and(|e| e.state == Some(PaneState::Raw) && e.raw_for == Some(RawFor::SignIn))
}

/// Is the session's raw CLI (not sign-in) open now?
pub fn raw_cli_open(session_id: &str) -> bool {
    pty_cache::entry(session_id).is_some_and(|e| e.state == Some(PaneState::Raw) && e.raw_for == Some(RawFor::RawCli))
}

/// What became of one pane delivery when the call's wait ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneAnswer {
    pub session_id: String,
    /// The command's number (none when nothing was queued).
    pub seq: Option<u64>,
    pub state: DeliveryState,
    /// The pane's or the daemon's reason (refused, failed, stalled).
    pub reason: Option<String>,
    /// The pane took the command (it was sent): a failure now is permanent
    /// for the retry loop.
    pub sent: bool,
    /// Refused because the raw CLI is open, with its text kept: the call
    /// types it into the raw CLI and answers as a typed delivery.
    pub type_it: bool,
}

impl PaneAnswer {
    /// Accepted or turn started: delivered, and a wake woke.
    pub fn delivered(&self) -> bool {
        matches!(self.state, DeliveryState::Accepted | DeliveryState::TurnStarted)
    }

    /// The daemon or the pane holds it durably: the call succeeds with its
    /// state.
    pub fn held(&self) -> bool {
        matches!(self.state, DeliveryState::Queued | DeliveryState::Starting | DeliveryState::WaitingInTurn)
    }

    /// `success` on the cascade's answer: delivered or held.
    pub fn success(&self) -> bool {
        self.delivered() || self.held()
    }

    pub(crate) fn failed_now(session_id: &str, reason: &str) -> PaneAnswer {
        PaneAnswer {
            session_id: session_id.to_owned(),
            seq: None,
            state: DeliveryState::Failed,
            reason: Some(reason.to_owned()),
            sent: false,
            type_it: false,
        }
    }
}

/// A command queued by [`queue`], with the call's ticket on it.
pub struct Queued {
    session_id: String,
    seq: u64,
    stalled: bool,
    ticket: Ticket,
    /// Already on this session before this call (at most once by id): the
    /// answer is its state, nothing was queued.
    repeat: bool,
}

impl Queued {
    /// The command's seq on its session.
    pub fn seq(&self) -> u64 {
        self.seq
    }
}

/// Queue `text` (already cleaned) as a `deliver` for `session_id`. At most
/// once by delivery id per session: a command with this id on this session
/// is never queued again, and the answer is its state. The caller holds the
/// session's inject lock around this call only.
pub fn queue(session_id: &str, tag: &Tag, text: &str, stalled: bool, facts: &commands::QueueFacts) -> Result<Queued, PaneAnswer> {
    let key = Key::Delivery { session_id: session_id.to_owned(), delivery_id: tag.delivery_id.clone() };
    let ticket = Ticket::attach(key);
    let existing = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::state_on(&conn, session_id, &tag.delivery_id)
    };
    match existing {
        Ok(Some(c)) => {
            log_debug!(
                "[pane-deliver] session={session_id} delivery={} already command {} ({}); not queued again",
                tag.delivery_id,
                c.seq,
                c.state
            );
            return Ok(Queued { session_id: session_id.to_owned(), seq: c.seq, stalled, ticket, repeat: true });
        }
        Ok(None) => {}
        Err(_) => return Err(PaneAnswer::failed_now(session_id, "the pane's queue could not be read")),
    }
    let command = Command::Deliver { delivery_id: tag.delivery_id.clone(), text: text.to_owned(), source: tag.source };
    // A pane's turn is reader content for what the session read last.
    crate::admin_agent::provenance::wrote(session_id);
    match commands::queue_for(session_id, &command, facts) {
        Ok(q) => {
            if facts.typed_form.is_some() {
                note_whole_sent(&tag.delivery_id);
            }
            log_debug!(
                "[pane-deliver] session={session_id} delivery={} queued as command {} ({}), {} bytes, sha256 {}",
                tag.delivery_id,
                q.seq,
                q.state,
                text.len(),
                commands::text_hash(text)
            );
            Ok(Queued { session_id: session_id.to_owned(), seq: q.seq, stalled, ticket, repeat: false })
        }
        Err(EnqueueError::Dead) => Err(PaneAnswer::failed_now(session_id, DEAD_REASON)),
        Err(EnqueueError::NoSession) => Err(PaneAnswer::failed_now(session_id, "no pane session")),
        Err(EnqueueError::TooLarge) => Err(PaneAnswer::failed_now(session_id, "the message is over the link's limit")),
        Err(EnqueueError::Db(_)) => Err(PaneAnswer::failed_now(session_id, "the pane's queue could not be written")),
        // The settle table: the delivery already has an outcome, or the
        // typed path holds it; nothing was queued.
        Err(EnqueueError::NotAllowed(why)) => Err(PaneAnswer::failed_now(session_id, &why)),
    }
}

/// Is the wait over at this state? On any ack (`waiting_in_turn`
/// included: with ACP every message during a turn is held so), on
/// `turn_started`, a refusal or a failure.
fn wait_over(state: DeliveryState) -> bool {
    !matches!(state, DeliveryState::Queued | DeliveryState::Starting)
}

/// Wait for the pane's word on a queued command, up to `wait` (the caller's
/// timeout: 20 s by default; some pass 3 s or 60 s). Never polls: the
/// sinks wake it. A stalled session answers at once, held.
pub fn wait(q: Queued, wait: Duration) -> PaneAnswer {
    let Queued { session_id, seq, mut stalled, mut ticket, repeat } = q;
    let deadline = waiter::deadline(if stalled || repeat { Duration::ZERO } else { wait });
    loop {
        let row = read(&session_id, seq);
        if row.as_ref().is_some_and(|c| wait_over(c.state)) {
            break;
        }
        if !ticket.wait_change(deadline) {
            break;
        }
        // The link went quiet meanwhile: held, "agent link stalled".
        if route(&session_id) == (Route::Pane { stalled: true }) {
            stalled = true;
            break;
        }
    }
    ticket.finish(|worker_busy| {
        let row = read(&session_id, seq);
        let Some(c) = row else {
            return PaneAnswer::failed_now(&session_id, "the command is gone");
        };
        // A heartbeat occurrence's wake the agent took is told
        // only by the stamp that fires it, in the stamp's own transaction
        // (`heartbeat_launch::winner_writes`): a stop between this answer
        // and the caller's stamp leaves it untold, so the boot reconcile
        // stamps it, and the occurrence fires once.
        let stamp_tells = c.delivery_id.as_deref().is_some_and(|d| matches!(Origin::of(d), Origin::Heartbeat { .. }))
            && matches!(c.state, DeliveryState::Accepted | DeliveryState::TurnStarted);
        // The call that sets the mark owns the telling: a
        // repeat call too, and never while the worker tells it.
        let owner = !worker_busy && !stamp_tells && wait_over(c.state) && {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::mark_told(&conn, &session_id, seq, c.state).unwrap_or(false)
        };
        let type_it = owner
            && c.state == DeliveryState::Refused
            && c.state_reason.as_deref() == Some(k5_agent_link::RAW_OPEN_REASON)
            && c.has_body;
        if owner && c.state == DeliveryState::Failed && c.has_body {
            // A fallback source told "failed" on its own call falls back
            // itself: its kept text is not needed.
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = commands::purge_kept(&conn, &session_id, seq);
        }
        let _ = repeat;
        // A raw refusal whose text the pane couldn't keep (below
        // contract 3) is a plain refusal: nothing will type it, and its
        // sender is told so (its row says the same, `RAW_OPEN_NOT_KEPT`). The
        // call that owns the telling is the first: no text kept means none was.
        let not_kept = owner
            && c.state == DeliveryState::Refused
            && c.state_reason.as_deref() == Some(k5_agent_link::RAW_OPEN_REASON)
            && !c.has_body;
        let reason = if stalled && !wait_over(c.state) {
            Some(STALLED_REASON.to_owned())
        } else if not_kept {
            Some(commands::RAW_OPEN_NOT_KEPT.to_owned())
        } else {
            c.state_reason.clone()
        };
        PaneAnswer { session_id: session_id.clone(), seq: Some(seq), state: c.state, reason, sent: c.sent_at.is_some(), type_it }
    })
}

// ── a launch's first prompt, held at the door (S4b) ─────────────────

/// A launch's first prompt that an agent pane holds as a `deliver`, queued
/// by the door right after the spawn. The door's call is
/// attached to it from before the queueing, so no move is missed: a caller
/// that answers for the prompt waits ([`HeldPrompt::wait`], as any live
/// message's call); one that doesn't drops it, and then the deliveries'
/// worker tells whatever its state asks (a late failure where its sender
/// looks). Clones share the one hold.
#[derive(Clone)]
pub struct HeldPrompt {
    pub session_id: String,
    /// The command's number (the door holds it).
    pub seq: u64,
    pub delivery_id: String,
    hold: std::sync::Arc<Hold>,
}

impl std::fmt::Debug for HeldPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldPrompt").field("session_id", &self.session_id).field("seq", &self.seq).field("delivery_id", &self.delivery_id).finish()
    }
}

struct Hold {
    session_id: String,
    seq: u64,
    queued: std::sync::Mutex<Option<Queued>>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        // Nobody waited: detach, then hand any move the call's attachment
        // kept from the worker to it now (it claims only what is untold).
        let never_waited = self.queued.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(q) = never_waited {
            drop(q);
            let untold = read(&self.session_id, self.seq).is_some_and(|c| !c.sinks_told);
            if untold {
                worker::settled(&self.session_id, self.seq);
            }
        }
    }
}

impl HeldPrompt {
    /// Wait for the pane's word, as a live message's call does (S4a): at
    /// once on any ack, a refusal, a failure or a stall; otherwise
    /// up to `wait`. A second wait attaches again.
    pub fn wait(&self, wait: Duration) -> PaneAnswer {
        let q = self.hold.queued.lock().unwrap_or_else(|e| e.into_inner()).take();
        let q = q.unwrap_or_else(|| Queued {
            session_id: self.session_id.clone(),
            seq: self.seq,
            stalled: false,
            ticket: Ticket::attach(Key::Delivery { session_id: self.session_id.clone(), delivery_id: self.delivery_id.clone() }),
            repeat: false,
        });
        self::wait(q, wait)
    }
}

/// Door A's and door B's queueing of a launch's first prompt for a pane
/// session (S4b), right after the spawn: cleaned as the branch cleans a
/// live message (every ESC; an untrusted sender's, or a Voice & Chat only
/// line's, other controls too), with the facts a late failure needs. `Err`:
/// refused at once (the pane ended; over the link's limit, "over the link's
/// limit"), a failure, never typed.
pub fn hold_first_prompt(session_id: &str, tag: &Tag, text: &str, untrusted: bool, cwd: &str) -> Result<HeldPrompt, PaneAnswer> {
    let stalled = match route(session_id) {
        Route::Pane { stalled } => stalled,
        Route::Dead => return Err(PaneAnswer::failed_now(session_id, DEAD_REASON)),
        Route::Typed => return Err(PaneAnswer::failed_now(session_id, "no pane session")),
    };
    let untrusted = untrusted || crate::workspace_msg::is_voice_chat_line(text);
    // A heartbeat's whole body rides its pointer's tag (S5b, on the
    // pinned-chat path); the pointer stays its typed form.
    let (clean, typed_form) = crate::workspace_msg::pane_body(text, tag.whole_for(text), untrusted);
    let mut facts = tag.facts(cwd, untrusted);
    facts.typed_form = typed_form;
    let q = queue(session_id, tag, &clean, stalled, &facts)?;
    log_debug!("[pane-deliver] session={session_id} delivery={}: the launch's first prompt is held as command {}", tag.delivery_id, q.seq);
    Ok(HeldPrompt {
        session_id: session_id.to_owned(),
        seq: q.seq,
        delivery_id: tag.delivery_id.clone(),
        hold: std::sync::Arc::new(Hold { session_id: session_id.to_owned(), seq: q.seq, queued: std::sync::Mutex::new(Some(q)) }),
    })
}

fn read(session_id: &str, seq: u64) -> Option<commands::CommandState> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    commands::get(&conn, session_id, seq).ok().flatten()
}

/// Rows 18 and 19: messages that bypass the chokepoint (pending signals
/// drained at a spawn or an adoption, the awareness bus's inject). For a
/// pane session: **one** `deliver` carrying them all, never keys, queued
/// with no wait (written once, here, for every such site). True when this
/// handled it (the caller writes nothing); false when the session is not a
/// pane session, or its raw CLI is open: the caller types. A
/// pane session that has ended gets nothing typed: the text goes to the
/// workspace's inbox (drained, it has no other copy). A retired agent's
/// session gets nothing at all: true, nothing queued, typed or
/// written to its inbox (the retire answered what waited for it).
pub fn deliver_bypassing(session_id: &str, text: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if let Some(why) = crate::retire_guard::session_id_blocked(session_id) {
        why.count("signals", k2_core::agent_retirement::path::INJECT);
        log_debug!("[pane-deliver] session={session_id}: its agent is retired (or that can't be read); {} bytes of signals are not delivered", text.len());
        return true;
    }
    // A workspace's own process sends it: only where that workspace may type.
    if crate::typing_rights::may_reach_now(session_id).is_err() {
        log_debug!("[pane-deliver] session={session_id}: not the sender's to write to; {} bytes are not delivered", text.len());
        return true;
    }
    match route(session_id) {
        Route::Typed => false,
        Route::Dead => {
            log_debug!("[pane-deliver] session={session_id}: ended; {} bytes of signals go to the inbox", text.len());
            worker::signals_to_inbox(session_id, text);
            true
        }
        Route::Pane { .. } => {
            let tag = Tag::new(Origin::Signals, DeliverySource::Msg);
            let clean = crate::workspace_msg::pane_clean(text, false);
            let cmd = Command::Deliver { delivery_id: tag.delivery_id.clone(), text: clean, source: tag.source };
            let facts = commands::QueueFacts { workspace: workspace_of_live(session_id), untrusted: false, sidecar: None, typed_form: None };
            crate::admin_agent::provenance::wrote(session_id);
            match commands::queue_for(session_id, &cmd, &facts) {
                Ok(q) => {
                    log_debug!("[pane-deliver] session={session_id}: signals queued as command {} ({})", q.seq, q.state);
                    true
                }
                Err(e) => {
                    log_debug!("[pane-deliver] session={session_id}: signals not queued ({e}); they go to the inbox");
                    worker::signals_to_inbox(session_id, text);
                    true
                }
            }
        }
    }
}

/// A retired agent's pane sessions: what each pane still held fails with
/// the retire's answer (`agent_retired`; the worker tells each sender where
/// it looks), then the session ends on purpose, a takeover waiting on it
/// too. Returns the delivery id (or `<session>:<seq>`) and origin of each
/// message it ended.
pub fn end_for_retired(project_id: &str, session_ids: &[String]) -> Vec<(String, String)> {
    let hint = crate::agent_retirement_routes::told(project_id, None).1;
    let mut out = Vec::new();
    for sid in session_ids {
        let ended = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            if k2_core::pane::sessions::get(&conn, sid).ok().flatten().is_none() {
                continue;
            }
            let seqs = commands::fail_open_as(&conn, sid, commands::OpenRows::All, &hint, k2_core::agent_retirement::REASON).unwrap_or_else(|e| {
                log_debug!("[pane-deliver] session={sid}: its open commands were not ended for the retire: {e}");
                Vec::new()
            });
            seqs.into_iter()
                .map(|seq| {
                    let id = commands::get(&conn, sid, seq).ok().flatten().and_then(|c| c.delivery_id);
                    let origin = id.as_deref().map(|d| Origin::of(d).to_string()).unwrap_or_else(|| "pane".to_owned());
                    (id.unwrap_or_else(|| format!("{sid}:{seq}")), origin)
                })
                .collect::<Vec<_>>()
        };
        out.extend(ended);
        if let Err(e) = crate::pane_link::death::end_session(sid, k2_core::agent_retirement::REASON) {
            log_debug!("[pane-deliver] session={sid}: not ended for the retire: {e}");
        }
    }
    out
}

/// The interrupt: queue `Command::Interrupt` and wait for its
/// ack by session and number.
pub fn interrupt(session_id: &str, wait: Duration) -> InterruptAnswer {
    let mut ticket = Ticket::attach(Key::Seq { session_id: session_id.to_owned(), seq: 0 });
    let seq = match commands::queue(session_id, &Command::Interrupt) {
        Ok(q) => q.seq,
        Err(e) => {
            log_debug!("[pane-deliver] session={session_id}: interrupt not queued: {e}");
            return InterruptAnswer::NotSent;
        }
    };
    ticket.rekey(Key::Seq { session_id: session_id.to_owned(), seq });
    let deadline = waiter::deadline(wait);
    loop {
        if read(session_id, seq).is_some_and(|c| wait_over(c.state)) {
            break;
        }
        if !ticket.wait_change(deadline) {
            break;
        }
    }
    ticket.finish(|_| {
        let Some(c) = read(session_id, seq) else { return InterruptAnswer::NotSent };
        let db = k2_core::db::shared();
        let conn = db.lock();
        if wait_over(c.state) {
            let _ = commands::mark_told(&conn, session_id, seq, c.state);
        } else {
            // A held interrupt expires once the route has
            // answered "held", so it can never cancel a later turn.
            let mv = commands::Move::to(DeliveryState::Failed).reason(INTERRUPT_EXPIRED).error_kind(INTERRUPT_EXPIRED);
            if let Ok(commands::Settled::Moved { .. }) = commands::settle(&conn, commands::Target::Seq { session_id, seq }, &mv, k2_core::pane::now_ms()) {
                let _ = commands::mark_told(&conn, session_id, seq, DeliveryState::Failed);
            }
        }
        match (c.state, c.state_reason.as_deref()) {
            (DeliveryState::Accepted, _) => InterruptAnswer::Interrupted,
            (DeliveryState::Refused, Some(NO_TURN_REASON)) => InterruptAnswer::NoTurn,
            (DeliveryState::Refused, Some(r)) if r == k5_agent_link::RAW_OPEN_REASON => InterruptAnswer::Raw,
            (DeliveryState::Queued | DeliveryState::Starting, _) => InterruptAnswer::Held,
            (_, r) => InterruptAnswer::Failed(r.unwrap_or("the interrupt failed").to_owned()),
        }
    })
}

/// The reason a held interrupt is failed with once the route answered
/// "held".
pub const INTERRUPT_EXPIRED: &str = "interrupt_expired";

/// The pane's refusal of an interrupt with no turn running.
pub const NO_TURN_REASON: &str = "no turn is running";

/// What the interrupt route answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterruptAnswer {
    /// The pane sent the protocol's cancel.
    Interrupted,
    /// Idle: no turn was running.
    NoTurn,
    /// Held: the agent is opening (or the link is quiet); the pane takes it.
    Held,
    /// The raw CLI opened meanwhile: the caller sends the key.
    Raw,
    /// It could not be queued (the session ended).
    NotSent,
    /// The pane or the agent could not carry it out.
    Failed(String),
}

/// The words for a slash command a pane session can't run: one plain
/// sentence that names it. Nothing is queued and nothing typed.
pub fn slash_refusal(command: &str) -> String {
    let name = command.split_whitespace().next().unwrap_or(command);
    format!("{name} isn't available in the agent pane yet, so nothing was sent; open the raw CLI to use it.")
}

/// The reason code a refused slash command answers with.
pub const SLASH_REFUSED: &str = "pane_slash_unavailable";

/// `command` (a slash command such as `/compact`) for a session
/// whose cache says it is a pane session that takes commands, or one that
/// has ended: refused by name, nothing queued, nothing typed. While the raw
/// CLI is open it is typed.
pub(crate) fn refuse_slash(live: &crate::session_lookup::LiveSession, command: &str) -> Option<crate::workspace_msg::MsgResponse> {
    let command = command.trim();
    if !command.starts_with('/') {
        return None;
    }
    match route(&live.session_id().to_string()) {
        Route::Typed => None,
        Route::Pane { .. } | Route::Dead => {
            log_debug!("[msg/pane] session={} slash command {command} refused: not available in the pane yet", live.session_id());
            Some(crate::workspace_msg::MsgResponse::pane_slash_refused(command))
        }
    }
}

/// A ticket's answer or comment, live into the asking session (S4a): a
/// pane delivery's late failure is a line on that ticket.
pub(crate) fn deliver_ticket_line(
    path: &str,
    payload: &str,
    from: crate::workspace_msg::Sender<'_>,
    ticket: &str,
) -> crate::workspace_msg::MsgResponse {
    let tag = Tag::new(Origin::Ticket { ticket: ticket.to_owned() }, k5_agent_link::DeliverySource::TicketAnswer);
    crate::workspace_msg::deliver_live_tagged(path, payload, from, "", true, crate::workspace_msg::DEFAULT_WAKE_TIMEOUT, "msg", tag)
}
