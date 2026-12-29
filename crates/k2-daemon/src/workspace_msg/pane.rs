//! S4a's pane delivery code, out of workspace_msg.rs (its line limit): the
//! pane branch and its answers, the `Turn` a message travels in, the kept
//! text's typing and the tagged entry points. Code moves only; the parent
//! re-exports every item, so callers are unchanged.

use super::*;

/// Internal facts about a pane delivery's answer (never serialized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneMeta {
    pub session_id: String,
    pub delivery_id: String,
    /// The pane took the command: a failure from here is permanent for the
    /// retry loop.
    pub sent: bool,
    /// Accepted or turn started.
    pub delivered: bool,
    /// Held durably (queued, starting, waiting in a turn).
    pub held: bool,
    /// A command was queued: a `pane_commands` row owns the delivery row.
    pub queued: bool,
}

/// One message on its way to a session (S4a): its text, its
/// delivery id and source (made once by the source, before any retry),
/// and how long a pane delivery waits for the pane's word. One small
/// struct in place of the bare payload; no thread-local.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Turn<'a> {
    pub text: &'a str,
    pub tag: &'a Tag,
    pub wait: Duration,
    /// The typed fallback of a raw refusal: typed only while the raw CLI
    /// is open, never queued (the raw CLI closed: the caller queues it
    /// again as a new command).
    pub fallback: bool,
    /// A heartbeat's whole body when `text` is its pointer (S4b): an agent
    /// pane takes it whole when it fits the link
    /// ([`pane_deliveries::whole_fits`]), with `text` kept as its typed
    /// form for a raw refusal; typed keys type `text`.
    pub whole: Option<&'a str>,
}

impl<'a> Turn<'a> {
    pub(crate) fn new(text: &'a str, tag: &'a Tag, wait: Duration) -> Self {
        // A heartbeat's whole body, for its pointer's own turn (S5b).
        Turn { text, tag, wait, fallback: false, whole: tag.whole_for(text) }
    }
}

/// A delivery id for a typed-only helper's caller with no source of its
/// own (tests, and the legacy `inject_raw_into_session` form).
pub(super) fn plain_tag(kind: &str) -> Tag {
    Tag::new(Origin::Notice { kind: kind.to_owned() }, DeliverySource::Msg)
}

/// [`deliver_live_with_via`] for any [`Sender`], with the source's own
/// delivery id and source (S4a):
/// a source whose sender looks somewhere of its own (a Thread, a ticket, a
/// project chat, an inbox package) names it in the id, so a late failure
/// is shown there.
#[allow(clippy::too_many_arguments)]
pub fn deliver_live_tagged(
    workspace_token: &str,
    text: &str,
    from: Sender<'_>,
    command: &str,
    wake: bool,
    wake_timeout: Duration,
    via: &str,
    tag: Tag,
) -> MsgResponse {
    deliver_live_inner(workspace_token, text, from, command, wake, wake_timeout, via, None, Some(tag))
}

/// A note the daemon writes itself, typed in as `[from k2] <text>`: its
/// Chatter line shows the product's name, marked system, never a person.
/// `tag`: a pane delivery's id and source (S4a), when the note's source
/// has a place of its own for a late failure.
pub(crate) fn deliver_server_note(workspace_token: &str, text: &str, wake: bool, wake_timeout: Duration, via: &str, tag: Option<Tag>) -> MsgResponse {
    let note = Receipt { from: ChatterFrom::Server, delivery_id: None, summary: None };
    deliver_live_inner(workspace_token, text, Sender::Named(SERVER_SENDER), "", wake, wake_timeout, via, Some(note), tag)
}

/// The workspace folder and sidecar address a target stands for: a
/// sidecar's workspace path (its tab's project, never its worktree) with
/// its current address; a session id's tab row's project.
pub(crate) fn place_of(target: &MsgTarget, workspace_token: &str) -> (Option<String>, Option<String>) {
    match target {
        MsgTarget::WorkspaceCanonical { path } => (Some(path.clone()), None),
        MsgTarget::Sidecar { path, current_handle, .. } => {
            (Some(path.clone()), Some(current_sidecar_address(workspace_token, current_handle)))
        }
        MsgTarget::Session { session_id } => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let path = k2_core::db::schema::WorkspaceTabSession::get_by_session_id(&conn, session_id)
                .ok()
                .flatten()
                .and_then(|tab| {
                    conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![tab.project_id], |r| r.get::<_, String>(0)).ok()
                });
            (path, None)
        }
    }
}

/// The third answer of the yes-or-no functions (S4a): typed or
/// accepted by the agent, or held durably by a pane session (neither
/// delivered nor failed). A heartbeat counts as fired only on
/// [`Reached::Delivered`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Typed into a live child, or accepted (or started) by the agent.
    Delivered,
    /// Held: queued, starting, or waiting for the agent's turn to end.
    Held(DeliveryState),
    /// Waits to be typed in ([`crate::held_messages`]): a question is open, or
    /// the agent is still starting.
    Waits,
}

pub(super) fn reached(outcome: InjectOutcome) -> Result<Reached, &'static str> {
    match outcome {
        InjectOutcome::Delivered => Ok(Reached::Delivered),
        InjectOutcome::PtyDied => Err(MsgReason::PtyDied.code()),
        InjectOutcome::Stalled => Err(MsgReason::PtyStalled.code()),
        InjectOutcome::GateHold => Err(MsgReason::HitlGateOpen.code()),
        InjectOutcome::MemberFloor => Err(MsgReason::ShellTabNeedsAdmin.code()),
        InjectOutcome::NotAllowed(no) => Err(not_allowed(no).code()),
        // A prompt opened before the Enter, or bracketed paste is
        // off: not typed in (as `into_session` says).
        // `TypedStalled`: the text went in and a later step was refused; as
        // `into_session` answers it too.
        InjectOutcome::TypedAtPrompt | InjectOutcome::PasteOff | InjectOutcome::TypedStalled(_) => Err(MsgReason::HitlGateOpen.code()),
        InjectOutcome::Pane(a) if a.delivered() => Ok(Reached::Delivered),
        InjectOutcome::Pane(a) if a.held() => Ok(Reached::Held(a.state)),
        InjectOutcome::Pane(a) if a.state == DeliveryState::Refused => Err("pane_refused"),
        InjectOutcome::Pane(_) => Err("pane_failed"),
        // Nothing is typed into a retired agent.
        InjectOutcome::Retired => Err(MsgReason::AgentRetired.code()),
        InjectOutcome::RetiredUnread => Err(MsgReason::AgentStateUnreadable.code()),
    }
}

/// [`inject_notice`] with its third answer. The line is cleaned first
/// ([`notice_payload`]). A pane session's answer first; anything else goes
/// through the message hold, as a typed notice.
pub(crate) fn inject_notice_answer(live: &session_lookup::LiveSession, line: &str) -> Result<Reached, &'static str> {
    // Its line is the only copy: a late failure falls back to the inbox.
    let tag = Tag::new(Origin::DaemonNotice, DeliverySource::Msg);
    let payload = notice_payload(line);
    match inject_and_submit(live, Turn::new(&payload, &tag, DEFAULT_WAKE_TIMEOUT)) {
        outcome @ InjectOutcome::Pane(_) => reached(outcome),
        outcome => into_session(live, outcome, &payload, k2_core::brand::CLI_NAME, "notice").map(|()| Reached::Delivered),
    }
}

/// The branch's pane half: clean, queue under the session's lock, wait
/// with no lock held. A refusal because the raw CLI opened while this call
/// waited is typed here, into the raw CLI, and answered as typed.
pub(super) fn pane_branch(live: &session_lookup::LiveSession, turn: Turn<'_>, lock_timeout: Duration, untrusted: bool, stalled: bool) -> InjectOutcome {
    let sid = live.session_id().to_string();
    // The untrusted mark is worked out inside the typed function this
    // skips: repeat it (a Voice & Chat only line loses its controls).
    let untrusted = untrusted || is_voice_chat_line(turn.text);
    let (clean, typed_form) = pane_body(turn.text, turn.whole, untrusted);
    let queued = {
        let lock = lock_for(&live.session_id());
        let Some(_guard) = lock.try_lock_for(lock_timeout) else {
            log_debug!("[msg/pane] session={sid} injection lock held past deadline — pty_stalled");
            return InjectOutcome::Stalled;
        };
        // What a late failure needs after the session is gone: its folder
        // and the sender's type, stored with the command.
        let mut facts = turn.tag.facts(&live.cwd(), untrusted);
        facts.typed_form = typed_form;
        pane_deliveries::queue(&sid, turn.tag, &clean, stalled, &facts)
    };
    let answer = match queued {
        Ok(q) => {
            // A held message's release: the pane holds it from here, and
            // its Thread line says so now.
            pane_deliveries::thread_state::on_queued(&sid, q.seq());
            pane_deliveries::wait(q, turn.wait)
        }
        Err(a) => a,
    };
    if answer.type_it {
        if let Some(seq) = answer.seq {
            let kept = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::pane::commands::kept_text(&conn, &sid, seq).ok().flatten()
            };
            if let Some(k) = kept {
                return type_kept(live, &k, turn, untrusted);
            }
        }
    }
    InjectOutcome::Pane(answer)
}

/// `as=message` to a pane session (`/cli/terminal/write`), ahead of the
/// route's CLI trust-dialog check, so only where the pane takes the message
/// itself and no key is typed. `None`: the route is the raw CLI, now or by
/// the pane's answer (the raw CLI opened while this waited); the caller
/// goes on to the trust-dialog check and the typed path. A raw refusal's
/// kept text is dropped first: the typed path sends the message itself,
/// never twice.
pub(crate) fn message_to_pane(live: &session_lookup::LiveSession, text: &str) -> Option<MsgResponse> {
    let sid = live.session_id().to_string();
    let stalled = match pane_deliveries::route(&sid) {
        Route::Typed => return None,
        Route::Dead => return Some(type_message(live, text)),
        Route::Pane { stalled } => stalled,
    };
    // A retired agent's pane gets nothing, as the inject funnel refuses its
    // typed twin.
    if let Some(stop) = retired_stop(live) {
        return Some(MsgResponse::of_inject(live, stop, None, "terminal_write", text, false));
    }
    if !crate::session_origin::member_may_deliver(&live.session_id(), live.0.program.as_deref()) {
        return Some(MsgResponse::fail(MsgReason::ShellTabNeedsAdmin));
    }
    let payload = clean_person_text(text);
    // No delivery row: its text is the only copy (as `type_message`).
    let tag = Tag::new(Origin::Unrecorded, DeliverySource::Msg);
    let untrusted = is_voice_chat_line(&payload);
    let queued = {
        let lock = lock_for(&live.session_id());
        let Some(_guard) = lock.try_lock_for(INJECT_LOCK_TIMEOUT) else {
            return Some(MsgResponse::fail(MsgReason::PtyStalled));
        };
        pane_deliveries::queue(&sid, &tag, &pane_clean(&payload, untrusted), stalled, &tag.facts(&live.cwd(), untrusted))
    };
    let answer = match queued {
        Ok(q) => pane_deliveries::wait(q, DEFAULT_WAKE_TIMEOUT),
        Err(a) => a,
    };
    if answer.type_it {
        if let Some(seq) = answer.seq {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = k2_core::pane::commands::purge_kept(&conn, &sid, seq);
        }
        // As `type_kept` and the worker: the refusal's ack can
        // land before the `raw_open` event. The caller's typed path reads
        // the route again, so hold until the raw state is known, or it
        // would still see the pane and queue the message a second time.
        pane_deliveries::wait_for_raw_state(&sid);
        log_debug!("[msg/pane] session={sid}: the raw CLI opened before the pane took the message; the typed path, after the trust-dialog check");
        return None;
    }
    Some(MsgResponse::from_pane(&answer, "terminal_write", &tag))
}

/// What a held message's send to its address came to, for the hold
/// ([`send_held`]). One owner per message: once a command is queued, the
/// pane owns the delivery row. Held or accepted there is
/// [`Tried::Pane`](crate::held_messages::Tried::Pane), never typed; refused
/// or failed is never tried again (a second delivery once the pane took
/// it), and the hold's give-up writes the inbox item and tells the sender
/// while the row keeps the pane's refusal. Nothing queued (the pane ended,
/// no pane session, over the link's limit): later.
pub(super) fn held_tried(r: MsgResponse) -> crate::held_messages::Tried {
    use crate::held_messages::Tried;
    if let Some(p) = r.at_prompt {
        // Its program ended there after the text.
        if p.no_program && p.typed {
            return crate::held_messages::ended_after_typing();
        }
        // Its progress in that session (it may be a new one): nothing of
        // the old session's.
        let progress = crate::held_messages::Progress { typed: p.typed, submit_only: p.submit_only, submit_from: p.submit_from };
        return Tried::Open { session: Some(p.session), progress };
    }
    if let Some(p) = r.pane.as_ref().filter(|p| p.queued) {
        if r.success {
            return Tried::Pane { session: r.target_session_id.unwrap_or_default(), delivered: p.delivered };
        }
        let why = r.hint.or(r.state_reason).unwrap_or_else(|| "The agent's pane did not take the message.".to_owned());
        return Tried::Never(why, crate::held_messages::SAY_PANE_REFUSED);
    }
    if r.success && r.pane.is_none() {
        return Tried::Typed { session: r.target_session_id.unwrap_or_default(), busy: r.recipient_busy, woke: r.woke, wake_ms: r.wake_ms };
    }
    match r.reason.as_deref() {
        Some("shell_tab") => Tried::NotAllowed(MsgReason::ShellTab.hint()),
        Some("command_target") => Tried::NotAllowed(MsgReason::CommandTarget.hint()),
        Some("ai_program_not_running") => Tried::NoProgram,
        Some("workspace_not_found" | "no_agent_mode" | "main_chat_missing" | "folder_trust_denied" | "shell_tab_needs_admin") => {
            Tried::Never(format!("the agent can't be reached: {}", r.hint.or(r.reason).unwrap_or_default()), crate::held_messages::SAY_UNREACHABLE)
        }
        _ => Tried::Later("the agent isn't running"),
    }
}

/// A message's text as a `deliver` command carries it: every ESC stripped,
/// and an untrusted line's other controls too.
pub(crate) fn pane_clean(text: &str, untrusted: bool) -> String {
    if untrusted {
        crate::overlay_routes::strip_untrusted_controls(&sanitize_inject_text(text))
    } else {
        sanitize_inject_text(text)
    }
}

/// The announcement ahead of a typed kept text: one K2 line, only when the
/// redactor replaced something, saying how many values and never which.
/// It reuses the message's own stamp (`[from alice] (2 values
/// redacted)`), or K2's when the text has none.
pub(crate) fn announce_redacted(text: &str, redacted: usize) -> String {
    if redacted == 0 {
        return text.to_owned();
    }
    let first = text.lines().next().unwrap_or("");
    let stamp = match (first.starts_with('['), first.find(']')) {
        (true, Some(end)) if looks_like_stamp(first) => first[..=end].to_owned(),
        _ => format!("[from {}]", k2_core::brand::CLI_NAME),
    };
    let values = if redacted == 1 { "value" } else { "values" };
    format!("{stamp} ({redacted} {values} redacted)\n{text}")
}

/// Type a kept text into the raw CLI: it is open, so the branch answers
/// "typed", and the readiness wait a wake uses runs first (a vendor app
/// that has only just opened). Purges the kept text and clears the delivery
/// row's state: a typed fallback is a typed delivery. If the raw CLI closed
/// meanwhile, the text goes back in as a new command. A raw refusal's row
/// when its text could neither be typed (the raw CLI closed) nor queued to
/// the pane again.
pub(crate) const REQUEUE_FAILED: &str = "the agent's raw CLI closed before this message could be typed, and its pane couldn't take it again; it was not delivered";

pub(super) fn type_kept(live: &session_lookup::LiveSession, k: &k2_core::pane::commands::Kept, turn: Turn<'_>, untrusted: bool) -> InjectOutcome {
    // The refusal's ack can land before the `raw_open` event;
    // hold until the raw state is known before typing or queueing again.
    pane_deliveries::wait_for_raw_state(&k.session_id);
    // Typing is at most once. The intent mark first; a restart that finds
    // it never types it again.
    let intent = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::pane::commands::mark_typing(&conn, &k.session_id, k.seq).unwrap_or(false)
    };
    if !intent {
        return InjectOutcome::Pane(PaneAnswer {
            session_id: k.session_id.clone(),
            seq: Some(k.seq),
            state: DeliveryState::Refused,
            reason: Some(k5_agent_link::RAW_OPEN_REASON.to_owned()),
            sent: true,
            type_it: false,
        });
    }
    let text = announce_redacted(&k.text, k.redacted);
    let profile = injection_profile_of(live);
    let typed_turn = Turn { text: &text, tag: turn.tag, wait: turn.wait, fallback: true, whole: None };
    let outcome = deliver_post_wake_as(live, typed_turn, turn.wait, &profile, untrusted);
    if let InjectOutcome::Pane(_) = outcome {
        // The raw CLI closed before it could be typed: a new command.
        let cmd = k5_agent_link::Command::Deliver { delivery_id: turn.tag.delivery_id.clone(), text: k.text.clone(), source: turn.tag.source };
        let facts = k2_core::pane::commands::QueueFacts { workspace: k.workspace.clone(), untrusted: k.untrusted, sidecar: k.sidecar.clone(), typed_form: None };
        crate::admin_agent::provenance::wrote(&k.session_id);
        let requeued = k2_core::pane::commands::queue_for(&k.session_id, &cmd, &facts);
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = &requeued {
            // Never typed and not queued again (the pane ended,
            // or the row refused): the row leaves the raw refusal for
            // `failed` (RawUntyped, under this command, still the newest),
            // so no Postal replay sees it in flight for ever.
            log_debug!("[msg/pane] delivery={}: not queued again ({e})", turn.tag.delivery_id);
            if let Err(e) = k2_core::pane::commands::settle_raw_untyped(&conn, &turn.tag.delivery_id, (&k.session_id, k.seq), REQUEUE_FAILED) {
                log_debug!("[msg/pane] delivery={}: its row keeps its state ({e})", turn.tag.delivery_id);
            }
        }
        let _ = k2_core::pane::commands::purge_kept(&conn, &k.session_id, k.seq);
        return match requeued {
            Ok(q) => InjectOutcome::Pane(PaneAnswer {
                session_id: k.session_id.clone(),
                seq: Some(q.seq),
                state: q.state,
                reason: None,
                sent: false,
                type_it: false,
            }),
            // The refused command's number stays: the answer is about it
            // (a held message's try then says it never went in).
            Err(_) => InjectOutcome::Pane(PaneAnswer {
                session_id: k.session_id.clone(),
                seq: Some(k.seq),
                state: DeliveryState::Failed,
                reason: Some(pane_deliveries::DEAD_REASON.to_owned()),
                sent: true,
                type_it: false,
            }),
        };
    }
    // The hand-back (the settle table's HandBack), once, by whoever knows the
    // true end: here, unless the caller's hold keeps it.
    let end = kept_end(&outcome, crate::held_messages::releasing(), |typed| crate::held_messages::holds(typed) && (typed || hold_on(live)));
    // What it waits for, by the rule the hold's own answer uses.
    let why = (end == KeptEnd::Now(k2_core::hire::deliveries::State::HeldAtPrompt)).then(|| {
        let look = crate::prompt_gate::look(live);
        k2_core::msg_hold::why_held(outcome != InjectOutcome::GateHold || look.asks || !look.unclear).0
    });
    let db = k2_core::db::shared();
    let conn = db.lock();
    match end {
        KeptEnd::Now(to) => {
            let back = k2_core::pane::commands::HandBack {
                to: Some(to),
                attempts: Some(1),
                target_session_id: Some(&k.session_id),
                reason: why,
                ..Default::default()
            };
            if let Err(e) = k2_core::pane::commands::hand_back(&conn, &turn.tag.delivery_id, Some((&k.session_id, k.seq)), &back) {
                log_debug!("[msg/pane] delivery={}: its row keeps its state ({e})", turn.tag.delivery_id);
            }
            let _ = k2_core::pane::commands::purge_kept(&conn, &k.session_id, k.seq);
        }
        // The hold's `keep` hands a recorded row back (to held_at_prompt,
        // with its journal row) and purges the kept text by its typing mark.
        // With no row there is nothing to hand back: the kept text goes now,
        // so no restart finds its typing mark.
        KeptEnd::Hold => {
            if matches!(k2_core::hire::deliveries::rule::facts(&conn, &turn.tag.delivery_id), Ok(None)) {
                let _ = k2_core::pane::commands::purge_kept(&conn, &k.session_id, k.seq);
            }
        }
    }
    drop(conn);
    log_debug!(
        "[msg/pane] session={} delivery={}: refused while the raw CLI is open; typed through the old path ({:?})",
        k.session_id,
        turn.tag.delivery_id,
        outcome
    );
    outcome
}

/// Where a raw refusal's typed fallback leaves its delivery row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeptEnd {
    /// Handed back now, to this state, and the kept text purged.
    Now(k2_core::hire::deliveries::State),
    /// Stopped by a prompt, and the caller's hold keeps it: the hold hands
    /// the row back with its journal row (`held_messages::keep`).
    Hold,
}

/// The typed fallback's end. Typed with its Enter: `typed_in`. On a held
/// message's release (`releasing`), anything else leaves it held as it was
/// (`held_at_prompt`): the release tries it again, gives it up or moves it,
/// and only a held row takes those writes. Stopped by a prompt (typed at
/// it, its Enter refused, or nothing typed because one is open) when the
/// caller's hold keeps that (`holds(typed)`): the hold's. Anything else is
/// final: `failed`.
pub(super) fn kept_end(outcome: &InjectOutcome, releasing: bool, holds: impl Fn(bool) -> bool) -> KeptEnd {
    use k2_core::hire::deliveries::State;
    match outcome {
        InjectOutcome::Delivered => KeptEnd::Now(State::TypedIn),
        _ if releasing => KeptEnd::Now(State::HeldAtPrompt),
        InjectOutcome::TypedAtPrompt | InjectOutcome::TypedStalled(_) if holds(true) => KeptEnd::Hold,
        InjectOutcome::GateHold if holds(false) => KeptEnd::Hold,
        _ => KeptEnd::Now(State::Failed),
    }
}

/// A recorded delivery whose raw refusal's typed fallback failed is handed
/// back `failed`, final: the call's retry loop never tries it again (the
/// row would refuse that try's outcome).
pub(super) fn handed_back_failed(delivery_id: &str) -> bool {
    use k2_core::hire::deliveries::rule::{self, Owner};
    let db = k2_core::db::shared();
    let conn = db.lock();
    matches!(rule::facts(&conn, delivery_id), Ok(Some(f)) if f.state == Some(k2_core::hire::deliveries::State::Failed) && Owner::of(f.owner.as_deref()) == Owner::Typed)
}

/// The sinks' worker's form of [`type_kept`] (the third raw case: the call
/// had already returned). True when it was typed.
pub(crate) fn type_kept_text(session_id: &str, k: &k2_core::pane::commands::Kept) -> KeptTyping {
    let Some(live) = SessionId::parse(session_id).and_then(|sid| session_lookup::lookup_by_session_id(&sid)) else {
        return KeptTyping::Failed;
    };
    let tag = Tag {
        delivery_id: k.delivery_id.clone().unwrap_or_default(),
        source: k.source.as_deref().and_then(|s| serde_json::from_value(serde_json::json!(s)).ok()).unwrap_or(DeliverySource::Msg),
        workspace: k.workspace.clone(),
        sidecar: k.sidecar.clone(),
        whole: None,
    };
    let text = announce_redacted(&k.text, k.redacted);
    let profile = injection_profile_of(&live);
    // The sender's type, stored at the queueing.
    let untrusted = k.untrusted;
    let turn = Turn { text: &text, tag: &tag, wait: DEFAULT_WAKE_TIMEOUT, fallback: true, whole: None };
    let sender = match k.delivery_id.as_deref().map(crate::typing_rights::sent_by) {
        Some(crate::typing_rights::SentBy::NotKnown) => return KeptTyping::Failed,
        Some(crate::typing_rights::SentBy::Workspace(ws)) => Some(ws),
        Some(crate::typing_rights::SentBy::Others) | None => None,
    };
    match crate::typing_rights::for_workspace(sender.as_deref(), || deliver_post_wake_as(&live, turn, DEFAULT_WAKE_TIMEOUT, &profile, untrusted)) {
        InjectOutcome::Delivered => KeptTyping::Typed,
        // The raw CLI closed during the readiness wait.
        InjectOutcome::Pane(_) => KeptTyping::RawClosed,
        // S4b: typed, and a prompt opened before its Enter. No call waits
        // to hold it, so it is held here, as `type_kept`'s caller holds it:
        // handed back to the typed path, then held for its Enter (its
        // delivery id kept). Never failed while it sits typed.
        //
        // `TypedStalled`: its text went in and a later step (its
        // Return) was refused. Held the same way, for its owed steps only
        // (`done` of them went in): never failed while its text sits typed,
        // never typed again.
        outcome @ (InjectOutcome::TypedAtPrompt | InjectOutcome::TypedStalled(_)) => {
            let (submit_only, submit_from) = match outcome {
                InjectOutcome::TypedStalled(done) => (true, done),
                _ => (false, 0),
            };
            // The hold hands its row back to the typed path (the settle
            // table's HandBack, `held_messages::keep`).
            let held = crate::held_messages::hold(crate::held_messages::Hold {
                session: session_id,
                payload: &text,
                untrusted,
                typed: true,
                submit_only,
                submit_from,
                address: None,
                wake: false,
                from: k2_core::brand::CLI_NAME,
                via: "typed_fallback",
                delivery_id: k.delivery_id.as_deref(),
                attempts: None,
                asks: true,
                why: None,
                known: crate::prompt_gate::look(&live).open.is_some() && crate::prompt_gate::proven(&live),
            });
            if held.is_some() { KeptTyping::Held } else { KeptTyping::Failed }
        }
        _ => KeptTyping::Failed,
    }
}

/// What the worker's typed fallback did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeptTyping {
    Typed,
    /// The raw CLI closed before it could be typed: queue it again.
    RawClosed,
    /// Typed, its Enter held for a prompt to be answered (the hold owns
    /// it now).
    Held,
    Failed,
}

/// The injection profile for a live session's program (a vendor app that
/// has only just opened in the raw CLI waits for it).
pub(super) fn injection_profile_of(live: &session_lookup::LiveSession) -> k2_core::workspace::provider_resume::InjectionProfile {
    let provider = live
        .command()
        .and_then(|c| k2_core::workspace::provider_resume::provider_resume_for_command(&c).map(|p| p.provider))
        .unwrap_or("");
    k2_core::workspace::provider_resume::injection_profile_for_provider(provider)
}

/// The pane branch first (S4a; one owner per message: the message
/// hold is for the typed path only): a session the pane-session cache names
/// goes through [`inject_and_submit_as`] (its branch point), with no screen
/// read and none of the hold's bookkeeping; any other through
/// [`inject_and_submit_observed`], the typed path.
pub(super) fn observed_or_pane(live: &session_lookup::LiveSession, turn: Turn<'_>, untrusted: bool) -> (InjectOutcome, Option<bool>) {
    if pane_deliveries::route(&live.session_id().to_string()) != Route::Typed {
        return (inject_and_submit_as(live, turn, untrusted), None);
    }
    inject_and_submit_observed(live, turn.text, untrusted)
}

/// [`inject_raw_into_session_with_profile`] with its third answer (S4a): a
/// pane session holds it (`Reached::Held`) or its agent accepted it.
pub fn inject_raw_into_session_answer(
    session_id: &SessionId,
    payload: &str,
    wait_ready: Duration,
    profile: &k2_core::workspace::provider_resume::InjectionProfile,
) -> Result<Reached, &'static str> {
    let Some(live) = session_lookup::lookup_by_session_id(session_id) else {
        return Err(MsgReason::PtyDied.code());
    };
    let tag = Tag::new(Origin::Wake, DeliverySource::Wake);
    let wait = if wait_ready.is_zero() { DEFAULT_WAKE_TIMEOUT } else { wait_ready };
    if wait_ready.is_zero() {
        return reached(inject_or_refuse(&live, Turn::new(payload, &tag, wait)));
    }
    // Single chokepoint with k2 msg post-wake (Issue #9 + d8f80db quiescence).
    let outcome = crate::held_messages::refusing(|| deliver_post_wake_as(&live, Turn::new(payload, &tag, wait), wait_ready, profile, false));
    reached(settle_refused(&live, payload, outcome))
}

impl MsgResponse {
    /// A pane delivery's answer (S4a):
    /// - accepted or turn started: `success`, and `woke` for a wake;
    /// - queued, starting or waiting in a turn: `success`, held durably;
    /// - stalled: `success`, `queued`, reason "agent link stalled";
    /// - refused or failed: not `success`, the pane's reason in `hint`.
    pub(crate) fn from_pane(a: &PaneAnswer, branch: &str, tag: &Tag) -> Self {
        let mut r = if a.success() {
            Self::ok(a.session_id.clone(), branch)
        } else {
            let code = if a.state == DeliveryState::Refused { "pane_refused" } else { "pane_failed" };
            let mut f = Self::fail(MsgReason::PtyDied);
            f.reason = Some(code.to_owned());
            f.hint = Some(match a.reason.as_deref() {
                Some(why) => format!("The agent's pane did not take the message: {why}."),
                None => "The agent's pane did not take the message.".to_owned(),
            });
            f.target_session_id = Some(a.session_id.clone());
            f.branch = Some(branch.to_owned());
            f
        };
        r.state = Some(a.state.as_str().to_owned());
        r.state_reason = a.reason.clone();
        r.pane = Some(PaneMeta {
            session_id: a.session_id.clone(),
            delivery_id: tag.delivery_id.clone(),
            sent: a.sent,
            delivered: a.delivered(),
            held: a.held(),
            queued: a.seq.is_some(),
        });
        // A Thread message's line says the pane holds it.
        pane_deliveries::thread_state::on_answer(a);
        r
    }

    /// A slash command a pane session can't run.
    pub(crate) fn pane_slash_refused(command: &str) -> Self {
        let mut f = Self::fail(MsgReason::PtyDied);
        f.reason = Some(pane_deliveries::SLASH_REFUSED.to_owned());
        f.hint = Some(pane_deliveries::slash_refusal(command));
        f
    }
}

/// The branch point's pane half (S4a, [`inject_and_submit_with_timeout_as`]):
/// `None` for the typed path.
pub(super) fn pane_first(live: &session_lookup::LiveSession, turn: Turn<'_>, lock_timeout: Duration, untrusted: bool) -> Option<InjectOutcome> {
    let sid = live.session_id().to_string();
    match pane_deliveries::route(&sid) {
        Route::Typed => None,
        Route::Dead => {
            log_debug!("[msg/pane] session={sid}: the pane session has ended; nothing typed, nothing queued");
            Some(InjectOutcome::Pane(PaneAnswer {
                session_id: sid,
                seq: None,
                state: DeliveryState::Failed,
                reason: Some(pane_deliveries::DEAD_REASON.to_owned()),
                sent: false,
                type_it: false,
            }))
        }
        // The typed fallback finds the raw CLI closed: never queued here
        // (the caller queues it again as a new command).
        Route::Pane { .. } if turn.fallback => Some(InjectOutcome::Pane(PaneAnswer {
            session_id: sid,
            seq: None,
            state: DeliveryState::Refused,
            reason: Some(k5_agent_link::RAW_OPEN_REASON.to_owned()),
            sent: false,
            type_it: false,
        })),
        Route::Pane { stalled } => Some(pane_branch(live, turn, lock_timeout, untrusted, stalled)),
    }
}

/// A delivery's tag when its source gave none (S4a): the
/// receipt's id for a recorded send, else a new id named for what sent it.
pub(super) fn tag_for(receipt: Option<Receipt<'_>>, via: &str, from: Sender<'_>) -> Tag {
    match receipt {
        Some(Receipt { delivery_id: Some(id), .. }) => Tag::recorded(id, Tag::source_for_via(via)),
        _ => {
            let kind = if via == "msg" { from.name() } else { via };
            Tag::new(Origin::Notice { kind: kind.to_owned() }, Tag::source_for_via(via))
        }
    }
}

/// `tag` with where a fallback for it lands: what the tag names already,
/// else [`place_of`]'s.
pub(super) fn placed(mut tag: Tag, target: &MsgTarget, workspace_token: &str) -> Tag {
    let (workspace, sidecar) = place_of(target, workspace_token);
    tag.workspace = tag.workspace.or(workspace);
    tag.sidecar = tag.sidecar.or(sidecar);
    tag
}

/// A held message's tag: its own delivery id when it was recorded.
/// A held Thread message (no row) goes as the Thread's own delivery, so a
/// pane's settle finds its line and a late failure is a Thread notice.
pub(super) fn held_tag(delivery_id: Option<&str>) -> Tag {
    match (delivery_id, crate::held_messages::thread_now()) {
        (Some(id), _) => Tag::recorded(id, DeliverySource::Msg),
        (None, Some(t)) => crate::overlay_routes::thread_tag(&t.addr, None, false),
        (None, None) => Tag::new(Origin::Unrecorded, DeliverySource::Msg),
    }
}

impl MsgResponse {
    /// A pane delivery after a wake: a held or accepted one is the
    /// workspace's need, and `woke` only once the agent accepted it.
    pub(super) fn woke_pane(a: &PaneAnswer, branch: &str, tag: &Tag, project_id: &str, wake_start: std::time::Instant) -> Self {
        if a.success() {
            crate::active_reaper::note_workspace_need(project_id);
        }
        let mut r = Self::from_pane(a, branch, tag);
        if a.delivered() {
            r.woke = true;
            r.wake_ms = Some(wake_start.elapsed().as_millis() as u64);
        }
        r
    }
}

/// A held pane delivery's Chatter line, kept until the agent accepts it
/// (the sinks' worker records it).
pub(super) fn hold_chatter(
    p: &PaneMeta,
    workspace_token: &str,
    from: ChatterFrom<'_>,
    text: &str,
    via: &str,
    delivery_id: Option<&str>,
    summary: Option<&str>,
) {
    pane_deliveries::worker::chatter_hold(
        &p.session_id,
        &p.delivery_id,
        pane_deliveries::worker::ChatterLine {
            workspace_token: workspace_token.to_owned(),
            from: from.to_owned_from(),
            text: text.to_owned(),
            via: via.to_owned(),
            delivery_id: delivery_id.map(str::to_owned),
            summary: summary.map(str::to_owned),
        },
    );
}

// ── S4b's pane items ─────────────────────────────

/// [`deliver_heartbeat_wake`] with the wake's whole body beside its pointer
/// (S4b): an agent pane takes the whole body when it fits the
/// link; typed keys, and a typed fallback into the raw CLI, get `payload`
/// (the pointer). The `bool` says the pane took (or holds) the whole body,
/// for the run row's note.
pub(crate) fn deliver_heartbeat_body(
    live: &session_lookup::LiveSession,
    payload: &str,
    whole: Option<&str>,
    after_spawn: Option<(&k2_core::workspace::provider_resume::InjectionProfile, Duration)>,
    tag: &Tag,
) -> Result<(Reached, bool), &'static str> {
    let wait = after_spawn.map_or(DEFAULT_WAKE_TIMEOUT, |(_, c)| c);
    let turn = Turn { whole, ..Turn::new(payload, tag, wait) };
    let outcome = match after_spawn {
        Some((profile, ceiling)) => deliver_post_wake_as(live, turn, ceiling, profile, false),
        None => inject_and_submit(live, turn),
    };
    // A pane session's answer first (S4a): never K2's message hold.
    if let InjectOutcome::Pane(_) = &outcome {
        let whole_sent = matches!(&outcome, InjectOutcome::Pane(a) if a.success()) && whole.is_some_and(pane_deliveries::whole_fits);
        return reached(outcome).map(|r| (r, whole_sent));
    }
    // The same prompt waits once, however often it fires meanwhile. With a
    // lease that is the lease's doing, never the text's.
    let held = crate::held_messages::once(payload, || into_session_as(live, outcome, payload, "heartbeat", "heartbeat", fire_id(tag)))?;
    Ok((if held { Reached::Waits } else { Reached::Delivered }, false))
}

/// The id a heartbeat's wake waits under: its occurrence's, which its lease
/// and its run row go by.
pub(super) fn fire_id(tag: &Tag) -> Option<&str> {
    matches!(Origin::of(&tag.delivery_id), Origin::Heartbeat { .. }).then_some(tag.delivery_id.as_str())
}

/// What a pane delivery's `deliver` carries, cleaned, and its typed form
/// (S4b): a heartbeat's whole body when it fits the link
/// ([`pane_deliveries::whole_fits`]), with `text` (its pointer) as the
/// typed form a raw refusal keeps and the typed fallback types; else `text`
/// alone.
pub(crate) fn pane_body(text: &str, whole: Option<&str>, untrusted: bool) -> (String, Option<String>) {
    match whole.filter(|w| pane_deliveries::whole_fits(w)) {
        Some(w) => (pane_clean(w, untrusted), Some(pane_clean(text, untrusted))),
        None => (pane_clean(text, untrusted), None),
    }
}

/// A woken session's first prompt that an agent pane holds or refused
/// (S4b): the call waits as any live message's does (at once on any ack,
/// else up to `wait`) and answers through [`MsgResponse::from_pane`], with
/// `woke` only once the agent accepted it. `None`: typed keys, the caller
/// goes on itself.
pub fn first_prompt_answer(
    outcome: &crate::spawn::SpawnWorkspaceSessionOutcome,
    branch: &str,
    tag: &Tag,
    wait: Duration,
    wake_start: std::time::Instant,
    project_id: &str,
) -> Option<MsgResponse> {
    let a = match &outcome.first_prompt {
        crate::spawn::FirstPrompt::Held(h) => h.wait(wait),
        crate::spawn::FirstPrompt::Failed(a) => a.clone(),
        _ => return None,
    };
    // The agent's protocol didn't start and its own app opened raw: the
    // held prompt was refused with the raw reason and kept; this
    // call types it, with the readiness wait, and answers as typed.
    if a.type_it {
        let (typed, kept) = typed_first_prompt(&a, tag, wait);
        return Some(match typed {
            InjectOutcome::Delivered => {
                crate::active_reaper::note_workspace_need(project_id);
                MsgResponse::ok_woke(a.session_id.clone(), branch, wake_start.elapsed().as_millis() as u64)
            }
            InjectOutcome::Pane(p) => MsgResponse::from_pane(&p, branch, tag),
            InjectOutcome::PtyDied => MsgResponse::fail(MsgReason::PtyDied),
            InjectOutcome::Stalled => MsgResponse::fail(MsgReason::PtyStalled),
            InjectOutcome::MemberFloor => MsgResponse::fail(MsgReason::ShellTabNeedsAdmin),
            InjectOutcome::NotAllowed(no) => MsgResponse::fail(not_allowed(no)),
            InjectOutcome::Retired => retired_response(project_id, None),
            InjectOutcome::RetiredUnread => MsgResponse::fail(MsgReason::AgentStateUnreadable),
            // A prompt stopped it: its text went in and a prompt opened
            // before the Enter, a later step was refused (`TypedStalled`),
            // or a prompt was already open and nothing went in (GateHold).
            // The answer says so (`at_prompt`, with the text as it was
            // typed: the redaction line first), and the caller holds it
            // with its own address, sender and row, as it holds a live
            // call's. Never held here, and never "failed" while its text
            // sits typed.
            o @ (InjectOutcome::GateHold | InjectOutcome::TypedAtPrompt | InjectOutcome::TypedStalled(_)) => match &kept {
                Some((live, k)) => MsgResponse::of_inject(live, o, None, branch, &announce_redacted(&k.text, k.redacted), k.untrusted),
                None => MsgResponse::fail(MsgReason::HitlGateOpen),
            },
            // Bracketed paste is off: nothing was typed.
            InjectOutcome::PasteOff => MsgResponse::fail(MsgReason::HitlGateOpen),
        });
    }
    if a.success() {
        crate::active_reaper::note_workspace_need(project_id);
    }
    let mut r = MsgResponse::from_pane(&a, branch, tag);
    if a.delivered() {
        r.woke = true;
        r.wake_ms = Some(wake_start.elapsed().as_millis() as u64);
    }
    Some(r)
}

/// Type a held first prompt the raw CLI refused (S4b): its kept text, as a
/// live call's own refusal is typed ([`type_kept`]).
/// With the live session and the kept text it typed, for a hold.
pub(super) fn typed_first_prompt(a: &PaneAnswer, tag: &Tag, wait: Duration) -> (InjectOutcome, Option<(session_lookup::LiveSession, k2_core::pane::commands::Kept)>) {
    let live = SessionId::parse(&a.session_id).and_then(|sid| session_lookup::lookup_by_session_id(&sid));
    let kept = a.seq.and_then(|seq| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::pane::commands::kept_text(&conn, &a.session_id, seq).ok().flatten()
    });
    match (live, kept) {
        (Some(live), Some(k)) => {
            let wake_tag = tag.with_source(DeliverySource::Wake);
            let untrusted = k.untrusted;
            let outcome = type_kept(&live, &k, Turn::new("", &wake_tag, wait), untrusted);
            (outcome, Some((live, k)))
        }
        _ => (InjectOutcome::Pane(a.clone()), None),
    }
}

/// A wake's first prompt as its launch carries it (S4b): its tag as a
/// wake's, and whether its sender is untrusted.
pub(super) fn wake_launch_prompt(text: String, tag: &Tag, from: Sender<'_>) -> crate::spawn::LaunchPrompt {
    crate::spawn::LaunchPrompt { text, tag: Some(tag.with_source(DeliverySource::Wake)), untrusted: from.is_untrusted() }
}
