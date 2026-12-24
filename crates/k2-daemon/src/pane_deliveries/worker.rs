//! The sinks' worker thread (S4a). Everything a sink may not do runs here:
//! a late failure shown where its sender looks, a raw refusal typed into
//! the raw CLI, a fallback source's inbox or Chatter write, a Chatter line
//! at acceptance. Then the row's `sinks_told` mark is set again
//! ([`commands::mark_told`]).
//!
//! - **Exactly one teller per move**: the worker claims a
//!   command under the waiter's one lock ([`waiter::worker_claim`]), only
//!   when no call is attached and the row is untold; a call decides under
//!   the same lock.
//! - **Across a crash:** typing is at most once (an intent mark before
//!   typing; a restart that finds it tells the sender the message may not
//!   have arrived and never types it again). Inbox items, cover lines and
//!   notes are at least once; inbox items and cover lines are deduplicated
//!   by delivery id.
//! - **At start** ([`start`]): the kept texts past 24 h first, then the
//!   boot reconcile (every untold command), then the kept-text scan, read
//!   after the reconcile. The 24 h expiry also runs every 5 minutes on its
//!   own timer.
//! - The workspace a fallback writes to was stored with the command at its
//!   queueing: a PTY exit empties the live map first.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::log_debug;
use k2_core::pane::commands::{self, CommandState, Kept, KeptWhy, QueueFacts};
use k2_core::pane::origin::Origin;
use k5_agent_link::{Command, DeliverySource, DeliveryState};

use super::waiter::{self, Key};

/// How often the kept texts' own expiry check runs.
const EXPIRE_EVERY: Duration = Duration::from_secs(5 * 60);

enum Job {
    Settled { session_id: String, seq: u64 },
    Boot,
    Expire,
}

fn sender() -> &'static Mutex<Option<Sender<Job>>> {
    static TX: OnceLock<Mutex<Option<Sender<Job>>>> = OnceLock::new();
    TX.get_or_init(|| Mutex::new(None))
}

/// Start the worker (daemon boot) and the expiry's own timer.
pub fn start() {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(Job::Boot);
    let timer = tx.clone();
    *sender().lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    let spawned = std::thread::Builder::new().name("pane-deliveries".into()).spawn(move || run(rx));
    if let Err(e) = spawned {
        log_debug!("[pane-deliver] could not start the worker: {e}");
    }
    let _ = std::thread::Builder::new().name("pane-deliveries-expiry".into()).spawn(move || loop {
        std::thread::sleep(EXPIRE_EVERY);
        if timer.send(Job::Expire).is_err() {
            return;
        }
    });
}

/// Command `seq` moved (from a sink): hand it to the worker. With no worker
/// yet the job is dropped and the boot reconcile finishes it.
pub(crate) fn settled(session_id: &str, seq: u64) {
    let tx = sender().lock().unwrap_or_else(|e| e.into_inner()).clone();
    match tx {
        Some(tx) => {
            let _ = tx.send(Job::Settled { session_id: session_id.to_owned(), seq });
        }
        None => log_debug!("[pane-deliver] session={session_id}: command {seq} settled with no worker yet; the boot reconcile finishes it"),
    }
}

fn run(rx: Receiver<Job>) {
    // One thread: a typed fallback runs here, up to its
    // readiness wait (about 28 s), and every other late failure waits
    // behind it; Postal landings already run on their own threads.
    while let Ok(job) = rx.recv() {
        // A job that panics never ends the worker (a command's
        // own panic is settled in `handle`; this catches the rest).
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
            Job::Boot => boot(),
            Job::Settled { session_id, seq } => handle(&session_id, seq),
            Job::Expire => expire(),
        }));
        if let Err(p) = ran {
            log_debug!("[pane-deliver] a worker job panicked ({}); the worker goes on", panic_words(p.as_ref()));
        }
    }
}

/// A panic's own words, cut short: its message, never a command's text.
fn panic_words(p: &(dyn std::any::Any + Send)) -> String {
    let words = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "a panic with no message".to_owned());
    words.chars().take(200).collect()
}

/// The error kind of a command whose worker job panicked.
const WORKER_PANICKED: &str = "worker_panicked";

/// A command whose job panicked: logged with its delivery id
/// and the panic's words (never its text), settled as failed through the
/// settle function where its state still allows it, and told, so no
/// heartbeat occurrence stays held behind it until a restart; a heartbeat's
/// occurrence is released. The worker goes on to the next job.
fn recover(c: &CommandState, words: &str) {
    let id = c.delivery_id.as_deref().unwrap_or("-");
    log_debug!("[pane-deliver] session={} command {} delivery={id}: the worker's job panicked ({words}); it is failed and told, and the worker goes on", c.session_id, c.seq);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mv = commands::Move::to(DeliveryState::Failed).reason("the deliveries worker failed on this command").error_kind(WORKER_PANICKED);
        let _ = commands::settle(&conn, commands::Target::Seq { session_id: &c.session_id, seq: c.seq }, &mv, k2_core::pane::now_ms());
        if let Ok(Some(now)) = commands::get(&conn, &c.session_id, c.seq) {
            let _ = commands::mark_told(&conn, &c.session_id, c.seq, now.state);
        }
    }
    if let Some(d) = c.delivery_id.as_deref().filter(|d| matches!(Origin::of(d), Origin::Heartbeat { .. })) {
        crate::heartbeat_launch::pane_worker_panicked(d, words);
    }
}

/// The boot pass: the expiry first (a text past 24 h is never typed), the
/// reconcile, then the kept texts that are left, read after it: those whose
/// row was already told before the restart (an interrupted typing, a
/// fallback that was skipped).
pub(crate) fn boot() {
    expire();
    let untold = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::untold(&conn).unwrap_or_default()
    };
    for c in &untold {
        handle(&c.session_id, c.seq);
    }
    let kept = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::kept_texts(&conn).unwrap_or_default()
    };
    if !untold.is_empty() || !kept.is_empty() {
        log_debug!("[pane-deliver] boot: {} command(s) whose sinks were never told, {} kept text(s) left", untold.len(), kept.len());
    }
    // A reminder note a heartbeat stamp owed and a stop kept
    // from posting (after the reconcile, which may owe more).
    crate::heartbeat_launch::post_owed_notes();
    for k in kept {
        let Some(c) = commands_get(&k.session_id, k.seq) else { continue };
        if c.sinks_told {
            let key = key_of(&c);
            if waiter::worker_claim(&key, || true) {
                finish_kept(&c, &k);
                waiter::worker_release(&key);
            }
        }
    }
}

fn commands_get(session_id: &str, seq: u64) -> Option<CommandState> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    commands::get(&conn, session_id, seq).ok().flatten()
}

fn kept_of(session_id: &str, seq: u64) -> Option<Kept> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    commands::kept_text(&conn, session_id, seq).ok().flatten()
}

fn purge(k: &Kept) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = commands::purge_kept(&conn, &k.session_id, k.seq);
}

fn told(c: &CommandState) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let _ = commands::mark_told(&conn, &c.session_id, c.seq, c.state);
}

fn key_of(c: &CommandState) -> Key {
    match &c.delivery_id {
        Some(d) => Key::Delivery { session_id: c.session_id.clone(), delivery_id: d.clone() },
        None => Key::Seq { session_id: c.session_id.clone(), seq: c.seq },
    }
}

/// One settled command: what its state asks, once. The claim is taken
/// under the waiter's lock before the row is read for the work.
pub(crate) fn handle(session_id: &str, seq: u64) {
    let Some(first) = commands_get(session_id, seq) else { return };
    let key = key_of(&first);
    if !waiter::worker_claim(&key, || commands_get(session_id, seq).is_some_and(|c| !c.sinks_told)) {
        return;
    }
    if let Some(c) = commands_get(session_id, seq) {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&c))) {
            Ok(true) => told(&c),
            // A heartbeat's stamp rolled back: untold, for the next try
            // (the boot reconcile).
            Ok(false) => log_debug!("[pane-deliver] session={} command {}: its heartbeat stamp failed; it stays untold for the next try", c.session_id, c.seq),
            Err(p) => recover(&c, &panic_words(p.as_ref())),
        }
    }
    waiter::worker_release(&key);
}

/// One command's work. False only when a heartbeat's stamp rolled back:
/// the command is then left untold.
fn work(c: &CommandState) -> bool {
    #[cfg(test)]
    if c.delivery_id.as_deref().is_some_and(tests_seam::panics_on) {
        panic!("a test job panicked");
    }
    match c.state {
        DeliveryState::Accepted | DeliveryState::TurnStarted => {
            if let Some(d) = &c.delivery_id {
                chatter_flush(d);
                // A Thread message's line goes: the agent took it.
                super::thread_state::settled(d, None);
                // Native Postal: accepted, so its stored file goes now (on
                // its own thread: a landing can wait on its lane).
                match Origin::of(d) {
                    Origin::Recorded => {
                        let d = d.clone();
                        std::thread::spawn(move || crate::postal_net::receive::pane_settled(&d));
                    }
                    // S4b: a held heartbeat is fired now, at
                    // acceptance, and its lease released.
                    Origin::Heartbeat { .. } => return crate::heartbeat_launch::pane_fire_accepted(d, "took", true),
                    _ => {}
                }
            }
        }
        DeliveryState::Queued | DeliveryState::Starting | DeliveryState::WaitingInTurn => {}
        DeliveryState::Refused | DeliveryState::Failed => {
            if let Some(d) = &c.delivery_id {
                chatter_drop(d);
            }
            match kept_of(&c.session_id, c.seq) {
                Some(k) => finish_kept(c, &k),
                // Refused because the raw CLI was open, with no
                // text kept (a pane below contract 3): nothing types it.
                None if c.kind == "deliver" && c.state == DeliveryState::Refused && c.state_reason.as_deref() == Some(k5_agent_link::RAW_OPEN_REASON) => {
                    late_failure(c, None, Some(RAW_NOT_KEPT_WORDS.to_owned()));
                }
                None if c.kind == "deliver" => {
                    late_failure(c, None, None);
                }
                None => {}
            }
        }
    }
    true
}

/// A kept text: type it (a raw refusal), or write its fallback (a fallback
/// source that failed), then purge it. A fallback that could not be
/// written keeps its text (the boot scan tries again; the 24 h expiry
/// ends it).
fn finish_kept(c: &CommandState, k: &Kept) {
    match k.why {
        KeptWhy::RawRefused => raw_fallback(c, k),
        KeptWhy::FallbackFailed => {
            if late_failure(c, Some(k), None) {
                purge(k);
            }
        }
    }
}

/// The third raw case: acked `waiting_in_turn`, the call
/// returned, then the raw CLI opened and the pane refused it. Typed through
/// the typed path at most once; queued again as a new command if the raw
/// CLI closed; never typed into a sign-in or a raw session of unknown
/// purpose.
fn raw_fallback(c: &CommandState, k: &Kept) {
    if k.typing {
        // A restart cut a typing short: it may have arrived. Never again.
        late_failure(c, Some(k), Some(format!("{PRODUCT_NAME} was typing this message into the agent's raw CLI when it restarted; it may not have arrived, and {PRODUCT_NAME} won't type it again.")));
        purge(k);
        return;
    }
    if k.session_dead {
        late_failure(c, Some(k), Some("The agent's pane ended before this message could be typed into its raw CLI; it was not delivered.".to_owned()));
        purge(k);
        return;
    }
    super::wait_for_raw_state(&k.session_id);
    if super::raw_cli_open(&k.session_id) {
        let intent = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            commands::mark_typing(&conn, &k.session_id, k.seq).unwrap_or(false)
        };
        if !intent {
            return;
        }
        let outcome = crate::workspace_msg::type_kept_text(&k.session_id, k);
        match outcome {
            crate::workspace_msg::KeptTyping::RawClosed => requeue(c, k),
            // Typed and held for its Enter: not a failure. A
            // heartbeat's pointer typed into the raw CLI is fired, as a
            // typed fallback is.
            crate::workspace_msg::KeptTyping::Held => {
                if let Some(d) = k.delivery_id.as_deref().filter(|d| matches!(Origin::of(d), Origin::Heartbeat { .. })) {
                    crate::heartbeat_launch::pane_fire_accepted(d, "had typed into the raw CLI (its Enter held for a prompt)", false);
                }
            }
            done => after_typing(c, k, done == crate::workspace_msg::KeptTyping::Typed),
        }
        purge(k);
        return;
    }
    if super::route(&k.session_id) == (super::Route::Pane { stalled: false }) && !super::signing_in(&k.session_id) && !raw_unknown(&k.session_id) {
        // The raw CLI closed before it could be typed: a new command.
        requeue(c, k);
        purge(k);
        return;
    }
    // Signing in, a raw session whose purpose is unknown, or a pane that
    // went quiet or ended meanwhile (each in its own words):
    // never typed.
    let words = match super::route(&k.session_id) {
        super::Route::Dead => "The agent's pane ended before this message could be typed into its raw CLI; it was not delivered.".to_owned(),
        super::Route::Pane { stalled: true } => format!("The agent's pane stopped answering before {PRODUCT_NAME} could type this message into its raw CLI; it was not delivered."),
        _ if super::signing_in(&k.session_id) => format!("The agent's raw CLI was showing a sign-in, so {PRODUCT_NAME} typed nothing; this message was not delivered."),
        _ => format!("The agent's raw CLI was open, but {PRODUCT_NAME} could not tell it from a sign-in, so it typed nothing; this message was not delivered."),
    };
    late_failure(c, Some(k), Some(words));
    purge(k);
}

/// What the worker's typed fallback leaves once it typed (or failed to
/// type) a kept text: the delivery row says typed, native Postal settles,
/// a failure is told; a heartbeat typed into the raw CLI is fired (S4b:
/// its pointer, the kept text, never the whole body).
pub(crate) fn after_typing(c: &CommandState, k: &Kept, typed: bool) {
    if let Some(d) = &k.delivery_id {
        {
            let to = if typed { k2_core::hire::deliveries::State::TypedIn } else { k2_core::hire::deliveries::State::Failed };
            let back = commands::HandBack { to: Some(to), attempts: Some(1), target_session_id: Some(&k.session_id), ..Default::default() };
            let db = k2_core::db::shared();
            let conn = db.lock();
            if let Err(e) = commands::hand_back(&conn, d, Some((&k.session_id, k.seq)), &back) {
                log_debug!("[pane-deliver] delivery={d}: its row keeps its state ({e})");
            }
        }
        if typed {
            super::thread_state::settled(d, None);
        }
        // Native Postal: typed (done) or not (its inbox item now).
        let d = d.clone();
        std::thread::spawn(move || crate::postal_net::receive::pane_settled(&d));
    }
    if typed {
        // A Thread line typed into the raw CLI ends its strip.
        if let Some(d) = k.delivery_id.as_deref() {
            crate::turn_activity::delivery(&c.session_id, d, crate::turn_activity::Delivery::Typed, k2_core::pane::now_ms());
        }
    }
    if !typed {
        late_failure(c, Some(k), None);
    } else if let Some(d) = k.delivery_id.as_deref().filter(|d| matches!(Origin::of(d), Origin::Heartbeat { .. })) {
        crate::heartbeat_launch::pane_fire_accepted(d, "had typed into the raw CLI", false);
    }
}

fn session_contract(session_id: &str) -> u32 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::pane::sessions::get(&conn, session_id).ok().flatten().and_then(|s| s.contract_version).unwrap_or(0)
}

fn raw_unknown(session_id: &str) -> bool {
    k2_core::pane::sessions::pty_cache::entry(session_id)
        .is_some_and(|e| e.raw_for == Some(k2_core::pane::sessions::RawFor::Unknown))
}

/// Tests: the typed fallback's re-queue (the raw CLI closed first).
#[cfg(test)]
pub(crate) fn requeue_for_tests(c: &CommandState, k: &Kept) {
    requeue(c, k);
}

fn requeue(c: &CommandState, k: &Kept) {
    // A retired agent's pane gets no new command; the kept text fails late,
    // told to its sender.
    if let Some(why @ crate::retire_guard::Blocked::Retired(_)) = crate::retire_guard::session_id_blocked(&k.session_id) {
        why.count("pane", k2_core::agent_retirement::path::INJECT);
        log_debug!("[pane-deliver] session={} command {}: its agent is retired; not queued again", k.session_id, k.seq);
        let words = why.retired().map(|pid| retired_words(&pid));
        late_failure(c, Some(k), words);
        return;
    }
    let source = k.source.as_deref().and_then(|s| serde_json::from_value::<DeliverySource>(serde_json::json!(s)).ok());
    let requeued = match (&k.delivery_id, source) {
        (Some(d), Some(source)) => {
            let cmd = Command::Deliver { delivery_id: d.clone(), text: k.text.clone(), source };
            let facts = QueueFacts { workspace: k.workspace.clone(), untrusted: k.untrusted, sidecar: k.sidecar.clone(), typed_form: None };
            crate::admin_agent::provenance::wrote(&k.session_id);
            commands::queue_for(&k.session_id, &cmd, &facts).is_ok()
        }
        _ => false,
    };
    log_debug!("[pane-deliver] session={} command {}: queued again as a new command: {requeued}", k.session_id, k.seq);
    if !requeued {
        late_failure(c, Some(k), None);
    }
}

/// The kept texts' own expiry: purged at 24 hours and told to their
/// senders, a fallback source's from the text in hand.
fn expire() {
    let gone = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::expire_kept(&conn, k2_core::pane::now_ms()).unwrap_or_default()
    };
    for k in gone {
        let Some(c) = commands_get(&k.session_id, k.seq) else { continue };
        log_debug!("[pane-deliver] session={} command {}: kept text expired after 24 h", k.session_id, k.seq);
        let words = match k.why {
            KeptWhy::RawRefused => Some(format!("{PRODUCT_NAME} kept this message for the agent's raw CLI for 24 hours and never typed it; it was not delivered.")),
            KeptWhy::FallbackFailed => None,
        };
        late_failure(&c, Some(&k), words);
    }
}

// ── where each sender looks ──────────────────────────────

/// The words for a late failure.
/// What the sender of a raw refusal with no kept text is told.
pub(crate) const RAW_NOT_KEPT_WORDS: &str = "The agent's raw CLI was open, and its pane couldn't keep this message to type it there; it was not delivered.";

/// The words for a message a retired agent's pane never took: the retire's
/// answer for `project_id` (who to ask instead).
pub(crate) fn retired_words(project_id: &str) -> String {
    retired_words_with(&crate::agent_retirement_routes::told(project_id, None).1)
}

fn retired_words_with(hint: &str) -> String {
    format!("The agent was retired before it took this message; it was not delivered. {hint}")
}

pub(crate) fn failure_words(c: &CommandState) -> String {
    let why = c.state_reason.as_deref().unwrap_or("no reason given");
    let kind = c.error_kind.as_deref();
    // The retire ended its pane: its reason is the retire's
    // answer.
    if kind == Some(k2_core::agent_retirement::REASON) {
        return retired_words_with(why);
    }
    // The agent had it; its turn then failed.
    if kind == Some(commands::TURN_FAILED) {
        return format!("The agent took this message, then its turn failed ({why}).");
    }
    // Sent to the old run, never acked; it may have been acted on.
    if kind == Some(commands::HANDED_OVER) {
        return commands::HANDED_OVER_REASON.to_owned();
    }
    if kind == Some(commands::PANE_REPLACED) {
        return format!("A new pane took over the agent's session before this message reached the agent; it was not delivered, and {PRODUCT_NAME} won't send it again.");
    }
    if kind == Some(commands::TURN_NEVER_ENDED) {
        return "The agent's turn never ended in 7 days, so this message, held for that turn's end, was given up; it may still reach the agent if that turn ever ends.".to_owned();
    }
    if kind == Some(commands::PROCESS_EXITED) {
        if c.sent_at.is_some() && c.acked_at.is_none() {
            return format!("The agent's pane ended after this message was sent and before the agent answered: it may or may not have reached the agent, and {PRODUCT_NAME} won't send it again.");
        }
        if c.acked_at.is_some() {
            // The pane held it for the turn's end.
            return "The agent's pane ended while this message waited for the agent's turn to end; the agent never got it.".to_owned();
        }
        return format!("The agent's pane ended before it took this message; it was not delivered, and {PRODUCT_NAME} won't carry it to the next session.");
    }
    match c.state {
        DeliveryState::Refused => format!("The agent refused this message ({why}); it was not delivered."),
        _ => format!("This message was not delivered to the agent ({why})."),
    }
}

/// Why the agent pane didn't take a held wake, for its run's words: read
/// from the command and its session, never from prose.
pub(crate) fn pane_failure_of(c: &CommandState) -> k2_core::heartbeats::run_detail::PaneFailure {
    use k2_core::heartbeats::run_detail::PaneFailure;
    if c.state == DeliveryState::Refused && c.state_reason.as_deref() == Some(k5_agent_link::SIGN_IN_REASON) {
        return PaneFailure::SignIn;
    }
    if c.error_kind.as_deref() == Some(commands::PROCESS_EXITED) {
        let died = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::pane::sessions::get(&conn, &c.session_id).ok().flatten().and_then(|s| s.state_reason)
        };
        use k2_core::pane::sessions::reason;
        return match died.as_deref() {
            Some(reason::SPAWN_FAILED | reason::PANE_TOO_OLD) => PaneFailure::NotStarted,
            _ => PaneFailure::Closed,
        };
    }
    PaneFailure::Other
}

/// The mark a note carries so a repeat telling finds it.
fn marker(id: &str) -> String {
    format!("(delivery-id: {id})")
}

/// Does project chat `group` hold a line with `needle`? Every page.
fn chat_has(group: &str, needle: &str) -> bool {
    let mut after = 0;
    loop {
        let Ok(page) = k2_core::project_groups::list_messages_after_seq(group, after, Some(200)) else { return false };
        if page.messages.iter().any(|m| m.body.contains(needle)) {
            return true;
        }
        match page.messages.iter().map(|m| m.seq).max() {
            Some(last) if page.truncated || page.messages.len() == 200 => after = last,
            _ => return false,
        }
    }
}

/// An inbox item, once per delivery id (at least once across a crash,
/// deduplicated). True when it is there.
fn inbox_once(ws: &str, title: &str, body: &str, id: &str, source: &str, sidecar: Option<&str>) -> bool {
    let marker = format!("delivery-id: {id}");
    if k2_core::inbox::search(Path::new(ws), &marker).into_iter().next().is_some() {
        return true;
    }
    // A sidecar's item names it in the header (`for:`).
    match k2_core::inbox::compose_for(Path::new(ws), title, &format!("{body}\n\n<!-- {marker} -->"), None, Some(source), Some(source), sidecar) {
        Ok(_) => true,
        Err(e) => {
            log_debug!("[pane-deliver] delivery={id}: inbox fallback not written: {e}");
            false
        }
    }
}

/// The late-failure function: shows a delivery that failed after its call
/// returned where its sender looks. It never vanishes. `words` overrides
/// the default wording. True when it was shown (false: a fallback that
/// could not be written; its kept text stays).
pub(crate) fn late_failure(c: &CommandState, kept: Option<&Kept>, words: Option<String>) -> bool {
    let Some(id) = c.delivery_id.as_deref() else { return true };
    let origin = Origin::of(id);
    let words = words.unwrap_or_else(|| {
        // A pane at contract 3 was sent a withdraw, so the held message
        // never reaches the agent.
        if c.error_kind.as_deref() == Some(commands::TURN_NEVER_ENDED) && session_contract(&c.session_id) >= k5_agent_link::RAW_PURPOSE_SINCE {
            return "The agent's turn never ended in 7 days, so this message, held for that turn's end, was withdrawn; it was not delivered.".to_owned();
        }
        failure_words(c)
    });
    if kept.is_some_and(|k| k.why == KeptWhy::RawRefused) {
        // Never typed now: the row leaves the raw refusal, in
        // front of the stored Postal file's landing below.
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = commands::settle_raw_untyped(&conn, id, (&c.session_id, c.seq), &words) {
            log_debug!("[pane-deliver] delivery={id}: its row still says refused: {e}");
        }
    }
    let after_acceptance = c.error_kind.as_deref() == Some(commands::TURN_FAILED);
    // A Thread message's line says it wasn't delivered (a failed turn after
    // acceptance: its line went at acceptance).
    if !after_acceptance {
        super::thread_state::settled(id, Some(words.as_str()));
    }
    log_debug!(
        "[pane-deliver] session={} command {} delivery={id} ({origin}): failed late, {}",
        c.session_id,
        c.seq,
        c.state_reason.as_deref().unwrap_or("-")
    );
    #[cfg(test)]
    tests_seam::record(id, &origin, &words);
    match &origin {
        // `k2 msg`, `talk`, `/v1` message, federation, the `/v1` Postal
        // door: the row says it, written in the failure's transaction.
        // Native Postal: its stored file lands again (the inbox item).
        Origin::Recorded => {
            let d = id.to_owned();
            std::thread::spawn(move || crate::postal_net::receive::pane_settled(&d));
            true
        }
        // No cover line for a turn that failed after the agent took the
        // pointer.
        Origin::InboxWake { .. } if after_acceptance => true,
        Origin::InboxWake { package, workspace } => {
            let line = format!("{PRODUCT_NAME}: the wake for this package failed. {words} (delivery-id: {id})");
            let already = k2_core::inbox::read_by_id(Path::new(workspace), package).is_ok_and(|t| t.contains(id));
            already
                || match k2_core::inbox::append_cover_line(Path::new(workspace), package, &line) {
                    Ok(_) => true,
                    Err(e) => {
                        log_debug!("[pane-deliver] inbox wake {package}: cover line not written: {e}");
                        false
                    }
                }
        }
        // No heartbeat failure row after acceptance.
        Origin::Heartbeat { .. } if after_acceptance => true,
        // S4b: a counted failure for its occurrence (the lease released, so
        // the next fire is a new attempt).
        Origin::Heartbeat { .. } => {
            crate::heartbeat_launch::pane_fire_failed(id, &words, pane_failure_of(c));
            true
        }
        // Notes are at least once and deduplicated by delivery id: each
        // carries the id, and a look before writing finds a copy a crash
        // left.
        Origin::Thread { addr, .. } | Origin::CardAnswer { addr, .. } => {
            // The strip ends beside the note, never left on
            // "working" (a turn a pane turn took ends by that turn).
            crate::turn_activity::delivery(&c.session_id, id, crate::turn_activity::Delivery::NotTaken, k2_core::pane::now_ms());
            let notice = k2_core::overlay::SystemNotice::info("delivery.pane_failed");
            match crate::overlay_routes::post_k2_note_once(addr, &format!("{PRODUCT_NAME}: {words} {}", marker(id)), "thread", notice, &marker(id)) {
                Ok(_) => true,
                Err(e) => {
                    log_debug!("[pane-deliver] Thread notice for {addr} not posted: {e}");
                    true
                }
            }
        }
        Origin::Ticket { ticket } => {
            let there = k2_core::feedback::get_with_comments(ticket).is_some_and(|(_, cs)| cs.iter().any(|c| c.body.contains(&marker(id))));
            if !there {
                if let Err(e) = k2_core::feedback::add_comment(ticket, CLI_NAME, &format!("{words} {}", marker(id))) {
                    log_debug!("[pane-deliver] ticket {ticket}: line not written: {e}");
                }
            }
            true
        }
        Origin::ProjectChat { group } => {
            if !chat_has(group, &marker(id)) {
                if let Err(e) = k2_core::project_groups::post_message_as(group, CLI_NAME, "agent", &format!("{words} {}", marker(id))) {
                    log_debug!("[pane-deliver] project chat {group}: line not written: {e}");
                }
            }
            true
        }
        // No store of their own (or the only copy): the inbox, from the
        // kept text, once per delivery id.
        Origin::Sources { .. } | Origin::Ci | Origin::Compute | Origin::Signals | Origin::Unrecorded | Origin::DaemonNotice => {
            let (source, title) = match &origin {
                Origin::Sources { source: name } => ("source", format!("From {name}")),
                Origin::Ci => ("ci", "A CI note".to_owned()),
                Origin::Compute => ("compute", "A compute note".to_owned()),
                Origin::Unrecorded => ("msg", "A message for the agent".to_owned()),
                Origin::DaemonNotice => ("notice", format!("A {PRODUCT_NAME} notice")),
                _ => (CLI_NAME, "Messages for the agent".to_owned()),
            };
            match (kept, kept.and_then(|k| k.workspace.as_deref())) {
                (Some(k), Some(ws)) => {
                    inbox_once(ws, &title, &format!("{}\n\n({PRODUCT_NAME}: this did not reach the agent live: {words})", k.text), id, source, k.sidecar.as_deref())
                }
                _ => {
                    log_debug!("[pane-deliver] delivery={id}: no kept text or workspace for its inbox fallback; kept for a retry");
                    false
                }
            }
        }
        // The Chatter fallback, from the kept text.
        Origin::Docs => match (kept, kept.and_then(|k| k.workspace.as_deref())) {
            (Some(k), Some(ws)) => {
                crate::overlay_routes::record_inject_chatter(ws, crate::overlay_routes::sender::ChatterFrom::Server, &k.text, "doc", None, Some(&format!("{CLI_NAME} doc: a free-now note")));
                true
            }
            _ => {
                log_debug!("[pane-deliver] delivery={id}: no kept text or workspace for its Chatter fallback; kept for a retry");
                false
            }
        },
        // The person watches their own pane; the answer carried the state.
        Origin::Compose => true,
        // A wake's prompt and the log-only notices (about something the
        // agent still sees through its own CLI): the log line above.
        Origin::Wake | Origin::Notice { .. } => true,
    }
}

/// Signals that could not be queued for an ended pane session: the
/// workspace's inbox, once (they have no other copy once drained).
pub(crate) fn signals_to_inbox(session_id: &str, text: &str) {
    match super::workspace_of_live(session_id) {
        Some(ws) => {
            if let Err(e) = k2_core::inbox::compose(Path::new(&ws), "Messages for the agent", text, None, Some(CLI_NAME), Some(CLI_NAME)) {
                log_debug!("[pane-deliver] session={session_id}: signals' inbox item not written: {e}");
            }
        }
        None => log_debug!("[pane-deliver] session={session_id}: no workspace for the signals' inbox item"),
    }
}

// ── Chatter at acceptance ─────────────────────────────────

/// A Chatter line a held pane delivery records once it is accepted.
#[derive(Clone)]
pub(crate) struct ChatterLine {
    pub workspace_token: String,
    pub from: crate::overlay_routes::sender::ChatterFromOwned,
    pub text: String,
    pub via: String,
    pub delivery_id: Option<String>,
    pub summary: Option<String>,
}

fn pending() -> &'static Mutex<HashMap<String, ChatterLine>> {
    static P: LazyLock<Mutex<HashMap<String, ChatterLine>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    &P
}

/// The call returned held: record its Chatter line when it is accepted.
/// In memory: a daemon restart before then loses the line, never the
/// message.
///
/// The command can settle between the call's answer and this hold, and
/// this worker's flush or drop then finds no line. So the line
/// goes in first and the command's state is read after: a settle the
/// worker handled before the line was in committed before this read, so
/// this read sees it and does the worker's part. Both ends take the line
/// out under the same lock, so it is recorded at most once.
pub(crate) fn chatter_hold(session_id: &str, delivery_id: &str, line: ChatterLine) {
    pending().lock().unwrap_or_else(|e| e.into_inner()).insert(delivery_id.to_owned(), line);
    let state = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::state_on(&conn, session_id, delivery_id).ok().flatten().map(|c| c.state)
    };
    match state {
        Some(DeliveryState::Accepted | DeliveryState::TurnStarted) => chatter_flush(delivery_id),
        Some(DeliveryState::Refused | DeliveryState::Failed) | None => chatter_drop(delivery_id),
        Some(DeliveryState::Queued | DeliveryState::Starting | DeliveryState::WaitingInTurn) => {}
    }
}

fn chatter_flush(delivery_id: &str) {
    let line = pending().lock().unwrap_or_else(|e| e.into_inner()).remove(delivery_id);
    if let Some(l) = line {
        #[cfg(test)]
        tests_seam::flushed(delivery_id);
        crate::overlay_routes::record_inject_chatter(
            &l.workspace_token,
            l.from.as_from(),
            &l.text,
            &l.via,
            l.delivery_id.as_deref(),
            l.summary.as_deref(),
        );
    }
}

fn chatter_drop(delivery_id: &str) {
    pending().lock().unwrap_or_else(|e| e.into_inner()).remove(delivery_id);
}

#[cfg(test)]
pub(crate) mod tests_seam {
    //! What the late-failure function showed, per delivery id, so a test
    //! can read where each source's failure went without a client.
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};

    use k2_core::pane::origin::Origin;

    static SEEN: LazyLock<Mutex<HashMap<String, (String, String)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

    pub(crate) fn record(id: &str, origin: &Origin, words: &str) {
        SEEN.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned(), (origin.to_string(), words.to_owned()));
    }

    pub(crate) fn seen(id: &str) -> Option<(String, String)> {
        SEEN.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    static FLUSHED: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

    /// A held Chatter line was recorded for this delivery id.
    pub(crate) fn flushed(id: &str) {
        *FLUSHED.lock().unwrap_or_else(|e| e.into_inner()).entry(id.to_owned()).or_default() += 1;
    }

    /// How many times a held Chatter line was recorded for this id.
    pub(crate) fn flushes(id: &str) -> usize {
        FLUSHED.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied().unwrap_or(0)
    }

    /// Is a Chatter line still held in memory for this id?
    pub(crate) fn chatter_pending(id: &str) -> bool {
        super::pending().lock().unwrap_or_else(|e| e.into_inner()).contains_key(id)
    }
    static PANIC_ON: LazyLock<Mutex<Vec<String>>> = LazyLock::new(|| Mutex::new(Vec::new()));

    /// The worker's job for `id` panics (a test's switch).
    pub(crate) fn panic_on(id: &str) {
        PANIC_ON.lock().unwrap_or_else(|e| e.into_inner()).push(id.to_owned());
    }

    pub(crate) fn panics_on(id: &str) -> bool {
        PANIC_ON.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p == id)
    }
}
