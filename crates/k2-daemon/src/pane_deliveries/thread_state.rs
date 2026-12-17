//! A person's Thread message the agent's pane holds: its doc
//! says `held_in_turn` ("Waiting: <agent> is still working") from the
//! pane's answer until the delivery settles; then the line goes (the agent
//! took it) or says `failed` with the sender's words. The doc carries the
//! pane's delivery id, so the settle finds it across a restart.
//!
//! - [`on_answer`]: the pane's answer to a send made for a Thread message
//!   (`held_messages::for_thread`, or a held message's release), on the
//!   send's own thread.
//! - [`on_queued`]: a held message's release, once the pane has it queued
//!   (the call's wait for the pane's word can take up to its timeout).
//! - [`settled`]: the worker, when the delivery settles after the call
//!   returned (accepted, typed through the raw CLI, or failed late).

use k2_core::log_debug;
use k2_core::pane::commands;
use k2_core::pane::origin::Origin;
use k5_agent_link::DeliveryState;

use super::PaneAnswer;

/// The pane answered a send for the Thread message in this thread's
/// context (if any): held, its doc says so (and names the delivery);
/// accepted, the line goes. A delivery that settled between the answer
/// and this write is settled here at once (the worker found no doc yet).
pub(crate) fn on_answer(a: &PaneAnswer) {
    let Some(t) = crate::held_messages::thread_now() else { return };
    // The delivery id the pane's command carries (the answer's tag may be
    // another's: a plain inject's).
    let Some(seq) = a.seq else { return };
    let cmd = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::get(&conn, &a.session_id, seq).ok().flatten()
    };
    let Some(delivery_id) = cmd.and_then(|c| c.delivery_id) else { return };
    let delivery_id = delivery_id.as_str();
    if a.delivered() {
        if let Err(e) = crate::overlay_routes::set_delivery_state(&t.addr, &t.doc_id, None, None) {
            log_debug!("[pane-deliver] Thread line for {delivery_id}: {e}");
        }
        return;
    }
    // A release's held answer: `on_queued` wrote its line when the pane
    // queued it (every held answer on a release was queued first). Writing
    // it again would undo a settle the worker made meanwhile.
    if !a.held() || crate::held_messages::releasing() {
        return;
    }
    pane_holds(&t, delivery_id);
}

/// A held message's release was just queued for the pane (`seq` of
/// `session_id`): the pane holds it from here, durably, so its Thread line
/// leaves "has a question open" now, not at the pane's word up to the
/// call's wait later. Only on a release in a Thread message's context.
pub(crate) fn on_queued(session_id: &str, seq: u64) {
    let Some(t) = crate::held_messages::thread_now().filter(|_| crate::held_messages::releasing()) else { return };
    let cmd = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::get(&conn, session_id, seq).ok().flatten()
    };
    if let Some(delivery_id) = cmd.and_then(|c| c.delivery_id) {
        pane_holds(&t, &delivery_id);
    }
}

/// The pane holds `delivery_id` for the Thread message `t`: its line says
/// so and names the delivery; one that settled already is settled here.
fn pane_holds(t: &crate::held_messages::ThreadDoc, delivery_id: &str) {
    if let Err(e) = crate::overlay_routes::set_pane_held(&t.addr, &t.doc_id, delivery_id) {
        log_debug!("[pane-deliver] Thread line for {delivery_id}: {e}");
        return;
    }
    addrs().insert(delivery_id.to_owned(), t.addr.clone());
    let now = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::state_in(&conn, delivery_id).ok().flatten()
    };
    // Settled already, before this line said held (the worker found none
    // to settle): its end, as the worker had it. Not while its newest
    // command still waits (an older try's end).
    let waits = now.as_ref().is_some_and(|c| matches!(c.state, DeliveryState::Queued | DeliveryState::Starting | DeliveryState::WaitingInTurn));
    if let Some(failed) = take_early(delivery_id).filter(|_| !waits) {
        addrs().remove(delivery_id);
        match failed {
            None => write(&t.addr, &t.doc_id, None, None),
            Some(words) => write(&t.addr, &t.doc_id, Some(k2_core::overlay::doc::DELIVERY_FAILED), Some(&words)),
        }
        return;
    }
    let Some(c) = now else { return };
    match c.state {
        // A raw refusal is typed through the raw CLI next: its own end says.
        DeliveryState::Refused if c.state_reason.as_deref() == Some(k5_agent_link::RAW_OPEN_REASON) => return,
        DeliveryState::Accepted | DeliveryState::TurnStarted => write(&t.addr, &t.doc_id, None, None),
        // The agent took it, then its turn failed: its line goes, as the
        // worker's does.
        DeliveryState::Failed if c.error_kind.as_deref() == Some(commands::TURN_FAILED) => write(&t.addr, &t.doc_id, None, None),
        DeliveryState::Refused | DeliveryState::Failed => {
            write(&t.addr, &t.doc_id, Some(k2_core::overlay::doc::DELIVERY_FAILED), Some(&super::worker::failure_words(&c)))
        }
        _ => return,
    }
    // Settled here: nothing left for the worker's settle to find.
    addrs().remove(delivery_id);
}

/// How many settles with no line yet are remembered (the window between
/// the pane's answer and its line is short).
const EARLY_KEPT: usize = 256;

/// Deliveries the worker settled before any Thread line said the pane
/// holds them: `(delivery id, None when the agent took it, else the
/// failure's words)`, newest last.
fn early() -> std::sync::MutexGuard<'static, std::collections::VecDeque<(String, Option<String>)>> {
    static E: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<(String, Option<String>)>>> = std::sync::OnceLock::new();
    E.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn remember_early(delivery_id: &str, failed: Option<&str>) {
    let mut e = early();
    e.retain(|(id, _)| id != delivery_id);
    if e.len() >= EARLY_KEPT {
        e.pop_front();
    }
    e.push_back((delivery_id.to_owned(), failed.map(str::to_owned)));
}

fn take_early(delivery_id: &str) -> Option<Option<String>> {
    let mut e = early();
    let at = e.iter().position(|(id, _)| id == delivery_id)?;
    e.remove(at).map(|(_, failed)| failed)
}

/// The Threads of the deliveries this run saw held for a Thread message
/// (a held message's release may send it under its own row's id); after a
/// restart the delivery id's origin names the Thread.
fn addrs() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, String>> {
    static A: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The delivery `delivery_id` settled: the agent took it (`failed` None),
/// or it failed with these words. Only a Thread message's delivery has a
/// line to change.
/// A settle is remembered for a call's answer still on its way
/// ([`on_answer`]), whether or not it found a line.
pub(crate) fn settled(delivery_id: &str, failed: Option<&str>) {
    let known = addrs().remove(delivery_id);
    let addr = match (known, Origin::of(delivery_id)) {
        (Some(addr), _) => addr,
        (None, Origin::Thread { addr, .. } | Origin::CardAnswer { addr, .. }) => addr,
        _ => return remember_early(delivery_id, failed),
    };
    match crate::overlay_routes::settle_pane_delivery(&addr, delivery_id, failed) {
        // Remembered too: a later write of the same delivery's line (one
        // still on its way) finds it settled, not held.
        Ok(true) => remember_early(delivery_id, failed),
        Ok(false) => {
            log_debug!("[pane-deliver] {delivery_id}: no Thread line says the pane holds it");
            remember_early(delivery_id, failed);
        }
        Err(e) => log_debug!("[pane-deliver] Thread line for {delivery_id}: {e}"),
    }
}

fn write(addr: &str, doc_id: &str, state: Option<&str>, reason: Option<&str>) {
    if let Err(e) = crate::overlay_routes::set_delivery_state(addr, doc_id, state, reason) {
        log_debug!("[pane-deliver] Thread line {doc_id}: {e}");
    }
}
