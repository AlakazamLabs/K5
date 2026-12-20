//! `pane_commands`: the durable queue behind `GET /pane/commands`
//! (migration 0340, PRD §6.1, §9 step 6).
//!
//! - [`enqueue`] numbers a command per session (from the session's
//!   `next_command_seq`), gives it its first state (`starting` for a
//!   message while the agent has not yet been ready, else `queued`), writes
//!   that state on the delivery's `msg_deliveries` row in the same
//!   transaction, and wakes the session's long poll.
//! - [`take_unsent`] hands the poll the commands not yet sent and marks
//!   them `sent_at` and `sent_run_id` in the same transaction. **The
//!   re-serve rule:** a command sent and never acked is served again only
//!   to the **same** pane run, when that run polls with `from` at or below
//!   its number: the run's own cursor proves it never received it (the
//!   reply was lost to a daemon restart or a hang-up), and the pane dedups
//!   by number. It is never served to another run, which may be a new pane
//!   process after one that acted on it and died; those stay for the
//!   sender's notice ([`sent_unacked`]). A reply the daemon could not write
//!   is unmarked at once ([`unmark_sent`]).
//! - **[`settle_in`] is the one writer of a command's state after the
//!   queueing**, and of its delivery row's `state` (as
//!   [`delivery_row_state`] names it), `reason`, `turn_id` and, for a pane
//!   delivery, `delivered`, in
//!   the same transaction. The forward-only rule ([`allowed_from`]) is in
//!   the SQL: a move that isn't allowed changes nothing and says so.
//!   [`record_ack`], the turn events, [`fail_open`] (a death), the poll's
//!   unreadable row and the 24 h sweep all go through it.
//! - A command reaching a terminal state (accepted, turn_started, refused,
//!   failed) has its `body` cleared, **except the kept text**: a message
//!   refused because the raw CLI is open, and a fallback
//!   source's message that failed before the agent accepted it. That text
//!   is redacted with the inbox store's redactor, kept at most
//!   [`KEPT_MAX_AGE_MS`], and purged the moment it is typed or written to
//!   its fallback ([`purge_kept`]).
//! - Every move clears `sinks_told`; the daemon's sinks set it again
//!   ([`mark_told`]) once they have done what the state asks. [`untold`]
//!   is the boot reconcile's list.
//! - [`sweep`] fails commands held over a day, and deletes terminal rows
//!   older than [`RETENTION_MS`] (and dead sessions with nothing left),
//!   daily.
//! - [`sent_unacked`] is the "sent, never acknowledged" list: those are
//!   never sent twice; the Thread gets a notice instead.
//!
//! **Nothing here logs a body or a kept text.** [`Kept`]'s `Debug` prints
//! the text's size and hash only.

use std::fmt;

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState, Numbered};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::origin::Origin;
use super::sessions::{self, PaneState};

/// Terminal rows are deleted after 30 days.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// A state after which the pane does nothing more with the command, and
/// its body is cleared (but for a kept text). An accepted command can
/// still move to `turn_started`, and either to `failed` from a failed turn
/// ([`allowed_from`]).
pub fn is_terminal(state: DeliveryState) -> bool {
    matches!(
        state,
        DeliveryState::Accepted | DeliveryState::TurnStarted | DeliveryState::Refused | DeliveryState::Failed
    )
}

/// SQL list of the terminal states, for the queries below.
const TERMINAL_SQL: &str = "('accepted', 'turn_started', 'refused', 'failed')";

/// The command's `kind` on the wire (and in the `kind` column).
pub fn kind_of(command: &Command) -> &'static str {
    match command {
        Command::Deliver { .. } => "deliver",
        Command::Answer { .. } => "answer",
        Command::Interrupt => "interrupt",
        Command::SetModel { .. } => "set_model",
        Command::Stop => "stop",
        Command::Withdraw { .. } => "withdraw",
    }
}

/// The most bytes of an ack's `reason` stored (it is the agent's text,
/// untrusted, and S4 copies it to the delivery and the Thread).
pub const ACK_REASON_MAX_BYTES: usize = 1024;

/// An ack's reason as stored: the whole text through the installed
/// redactor (vault values), then cut to [`ACK_REASON_MAX_BYTES`] on a UTF-8
/// boundary. Redact first: a value across the cut would otherwise leave
/// its first part, which the redactor can't recognise.
pub fn stored_reason(reason: &str) -> String {
    let redacted = crate::redaction::redact(reason);
    let mut end = redacted.len().min(ACK_REASON_MAX_BYTES);
    while !redacted.is_char_boundary(end) {
        end -= 1;
    }
    redacted[..end].to_owned()
}

fn source_str(source: DeliverySource) -> String {
    serde_json::to_value(source).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Why a command was not queued.
#[derive(Debug)]
pub enum EnqueueError {
    /// No pane session has this id.
    NoSession,
    /// The session is dead: nothing will take the command.
    Dead,
    /// A `deliver` whose JSON encoding is over `MAX_DELIVER_BYTES`, or any
    /// other command over `MAX_EVENT_BYTES`.
    TooLarge,
    /// The delivery's row refused the queueing (the settle rule: it has an
    /// outcome, or another owner holds it); nothing was queued.
    NotAllowed(String),
    /// The database refused.
    Db(rusqlite::Error),
}

impl fmt::Display for EnqueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnqueueError::NoSession => f.write_str("no pane session"),
            EnqueueError::Dead => f.write_str("the pane session is dead"),
            EnqueueError::TooLarge => f.write_str("the message is over the link's limit"),
            EnqueueError::NotAllowed(why) => write!(f, "not queued: {why}"),
            EnqueueError::Db(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for EnqueueError {}

impl From<rusqlite::Error> for EnqueueError {
    fn from(e: rusqlite::Error) -> Self {
        EnqueueError::Db(e)
    }
}

/// A queued command: its number and the first state it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Enqueued {
    pub seq: u64,
    /// `queued`, or `starting` for a message while the agent has never
    /// been ready (`agent_ready_at` is empty; no wire message carries it).
    pub state: DeliveryState,
}

/// Queue `command` for `session_id` with its first state, and write that
/// state on its delivery row, in one transaction. Does not wake the poll
/// ([`queue`] does). Nothing sets a state after this but [`settle_in`].
pub fn queue_in(conn: &Connection, session_id: &str, command: &Command, now: i64) -> Result<Enqueued, EnqueueError> {
    queue_in_for(conn, session_id, command, &QueueFacts::default(), now)
}

/// What the daemon knows of a message at its queueing that a late failure
/// needs after the session is gone (S4a): stored beside the command on its
/// row (never sent to the pane) and copied into a kept text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueueFacts {
    /// The workspace folder whose inbox a fallback writes to.
    pub workspace: Option<String>,
    /// The sender's type is untrusted (Postal, Voice & Chat only).
    pub untrusted: bool,
    /// A sidecar's full address (`<workspace>/<handle>`), when the message
    /// was for one: its fallback lands in the workspace's own inbox and
    /// names the sidecar.
    pub sidecar: Option<String>,
    /// What a typed fallback types in place of the text (S4b): a
    /// heartbeat's whole body goes to a pane, but the raw CLI is the
    /// vendor's own app, where a long burst loses its head, so a raw
    /// refusal keeps (and types) the short pointer to its file instead.
    pub typed_form: Option<String>,
}

const WORKSPACE_KEY: &str = "k2_ws";
const UNTRUSTED_KEY: &str = "k2_untrusted";
const SIDECAR_KEY: &str = "k2_sidecar";
const TYPED_FORM_KEY: &str = "k2_typed";

/// [`queue_in`] with the facts a late failure needs.
pub fn queue_in_for(conn: &Connection, session_id: &str, command: &Command, facts: &QueueFacts, now: i64) -> Result<Enqueued, EnqueueError> {
    let mut value = serde_json::to_value(command).map_err(|e| EnqueueError::Db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))?;
    if matches!(command, Command::Deliver { .. }) {
        if let Some(ws) = &facts.workspace {
            value[WORKSPACE_KEY] = serde_json::json!(ws);
        }
        if facts.untrusted {
            value[UNTRUSTED_KEY] = serde_json::json!(true);
        }
        if let Some(addr) = &facts.sidecar {
            value[SIDECAR_KEY] = serde_json::json!(addr);
        }
        if let Some(typed) = &facts.typed_form {
            value[TYPED_FORM_KEY] = serde_json::json!(typed);
        }
    }
    let body = value.to_string();
    let limit = if matches!(command, Command::Deliver { .. }) {
        k5_agent_link::MAX_DELIVER_BYTES
    } else {
        k5_agent_link::MAX_EVENT_BYTES
    };
    if body.len() > limit {
        return Err(EnqueueError::TooLarge);
    }
    let (delivery_id, source) = match command {
        Command::Deliver { delivery_id, source, .. } => (Some(delivery_id.clone()), Some(source_str(*source))),
        _ => (None, None),
    };
    let tx = conn.unchecked_transaction()?;
    let row = sessions::get(&tx, session_id)?.ok_or(EnqueueError::NoSession)?;
    if row.state == PaneState::Dead {
        return Err(EnqueueError::Dead);
    }
    let first = if delivery_id.is_some() && row.agent_ready_at.is_none() {
        DeliveryState::Starting
    } else {
        DeliveryState::Queued
    };
    let seq = row.next_command_seq;
    tx.execute(
        "UPDATE pane_sessions SET next_command_seq = ?2, updated_at = ?3 WHERE session_id = ?1",
        params![session_id, (seq + 1) as i64, now],
    )?;
    tx.execute(
        "INSERT INTO pane_commands (session_id, seq, kind, delivery_id, source, body, state, queued_at, sinks_told)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
        params![session_id, seq as i64, kind_of(command), delivery_id, source, body, first.as_str(), now],
    )?;
    if let Some(id) = &delivery_id {
        // The newest command for an id is the delivery's (the settle rule's
        // PaneQueue): a pending or held row becomes the pane's; a pane row
        // that failed unsent, or whose raw refusal's typing found the raw CLI
        // closed, is queued again. Anything else (an outcome, the other
        // owner's) refuses, and the command's INSERT rolls back with it.
        use crate::hire::deliveries::rule::{self, WriteError};
        let cmd = rule::Ref { session_id, seq };
        match rule::update(&tx, id, rule::Writer::PaneQueue, crate::hire::deliveries::State::HeldInPane, Some(cmd), "reason = NULL, turn_id = NULL, target_session_id = ?4, finished_at_ms = NULL", &[&session_id]) {
            // No row: a delivery with no record (a notice, an unrecorded send).
            Ok(()) | Err(WriteError::NoRow) => {}
            Err(e @ (WriteError::NotAllowed { .. } | WriteError::NotReady)) => return Err(EnqueueError::NotAllowed(e.to_string())),
            Err(WriteError::Db(e)) => return Err(EnqueueError::Db(e)),
        }
    }
    tx.commit()?;
    Ok(Enqueued { seq, state: first })
}

/// [`queue`] with the facts a late failure needs.
pub fn queue_for(session_id: &str, command: &Command, facts: &QueueFacts) -> Result<Enqueued, EnqueueError> {
    let q = {
        let db = crate::db::shared();
        let conn = db.lock();
        queue_in_for(&conn, session_id, command, facts, super::now_ms())?
    };
    super::notify::wake(session_id);
    Ok(q)
}

/// [`queue_in`], answering the number only.
pub fn enqueue_in(conn: &Connection, session_id: &str, command: &Command, now: i64) -> Result<u64, EnqueueError> {
    queue_in(conn, session_id, command, now).map(|q| q.seq)
}

/// Queue `command` for `session_id` on the main database and wake the
/// session's long poll.
pub fn queue(session_id: &str, command: &Command) -> Result<Enqueued, EnqueueError> {
    let q = {
        let db = crate::db::shared();
        let conn = db.lock();
        queue_in(&conn, session_id, command, super::now_ms())?
    };
    super::notify::wake(session_id);
    Ok(q)
}

/// [`queue`], answering the number only.
pub fn enqueue(session_id: &str, command: &Command) -> Result<u64, EnqueueError> {
    queue(session_id, command).map(|q| q.seq)
}

/// The commands numbered `from` or later for pane run `run`: never sent,
/// or sent to this same run and never acked (see the re-serve rule in the
/// module notes). Oldest first, at most `MAX_BATCH_LEN` and within the
/// batch byte limit; each is marked `sent_at = now`, `sent_run_id = run`
/// in the same transaction. Commands that aren't waiting (one failed at its deadline, say)
/// are not served.
pub fn take_unsent(
    conn: &Connection,
    session_id: &str,
    from: u64,
    run: &str,
    now: i64,
) -> rusqlite::Result<Vec<Numbered<Command>>> {
    take_unsent_reporting(conn, session_id, from, run, now).map(|t| t.0)
}

/// The reason a command whose stored row can't be read is failed with.
pub const UNREADABLE_ROW: &str = "unreadable command row";

/// [`take_unsent`], also answering the numbers it failed because their row
/// could not be read (settled `failed`, [`UNREADABLE_ROW`]): the caller
/// tells the sinks, so the sender sees it.
pub fn take_unsent_reporting(
    conn: &Connection,
    session_id: &str,
    from: u64,
    run: &str,
    now: i64,
) -> rusqlite::Result<(Vec<Numbered<Command>>, Vec<u64>)> {
    let tx = conn.unchecked_transaction()?;
    let rows: Vec<(i64, i64, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT seq, queued_at, body FROM pane_commands
             WHERE session_id = ?1 AND seq >= ?2 AND state IN ('queued', 'starting') AND acked_at IS NULL
               AND (sent_at IS NULL OR sent_run_id = ?4)
             ORDER BY seq ASC LIMIT ?3",
        )?;
        let it = stmt.query_map(params![session_id, from as i64, k5_agent_link::MAX_BATCH_LEN as i64, run], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        it.collect::<rusqlite::Result<_>>()?
    };
    let budget = k5_agent_link::MAX_BATCH_BYTES - k5_agent_link::BATCH_ENVELOPE_BYTES;
    let mut used = 0usize;
    let mut out = Vec::new();
    let mut failed = Vec::new();
    for (seq, queued_at, body) in rows {
        let Some(command) = body.as_deref().and_then(|b| serde_json::from_str::<Command>(b).ok()) else {
            // Unreadable or missing body: it can never be served. Fail it
            // so it is not retried forever (ids only in the reason).
            let mv = Move::to(DeliveryState::Failed).reason(UNREADABLE_ROW);
            if let Settled::Moved { .. } = settle_in(&tx, Target::Seq { session_id, seq: seq as u64 }, &mv, now)? {
                failed.push(seq as u64);
            }
            continue;
        };
        let len = body.as_deref().map_or(0, str::len) + 64;
        if !out.is_empty() && used + len > budget {
            break;
        }
        used += len;
        tx.execute(
            "UPDATE pane_commands SET sent_at = ?3, sent_run_id = ?4 WHERE session_id = ?1 AND seq = ?2",
            params![session_id, seq, now, run],
        )?;
        out.push(Numbered { seq: seq as u64, at_ms: queued_at.max(0) as u64, body: command });
    }
    tx.commit()?;
    Ok((out, failed))
}

/// The cursor hello hands the pane: one past the highest command ever
/// sent on this session (1 when none was). Never lower: a pane that says
/// hello again (after a daemon restart) keeps its own cursor, and a pane
/// mid-way through a command must not be handed it again. A reply that was
/// lost is re-served by the pane's own `from` (the re-serve rule above).
pub fn poll_cursor(conn: &Connection, session_id: &str) -> rusqlite::Result<u64> {
    let max: Option<i64> = conn.query_row(
        "SELECT MAX(seq) FROM pane_commands WHERE session_id = ?1 AND sent_at IS NOT NULL",
        params![session_id],
        |r| r.get(0),
    )?;
    Ok(max.map_or(1, |m| m.max(0) as u64 + 1))
}

/// The reply carrying `seqs` could not be written: they were never sent.
/// Rows acked meanwhile are left alone.
pub fn unmark_sent(conn: &Connection, session_id: &str, seqs: &[u64]) -> rusqlite::Result<usize> {
    let mut n = 0;
    for seq in seqs {
        n += conn.execute(
            "UPDATE pane_commands SET sent_at = NULL, sent_run_id = NULL
             WHERE session_id = ?1 AND seq = ?2 AND acked_at IS NULL",
            params![session_id, *seq as i64],
        )?;
    }
    Ok(n)
}

// ── the settle function ──────────────────────────────────────────────

/// The states a move to `to` may come from: the forward-only rule, in one
/// place, and in the SQL of [`settle_in`]. `failed_turn` is true only for
/// a turn that ended failed: that alone may fail a command the agent had
/// already accepted. Nothing moves back to `queued`; nothing leaves
/// `refused` or `failed`.
pub fn allowed_from(to: DeliveryState, failed_turn: bool) -> &'static [DeliveryState] {
    use DeliveryState::*;
    match to {
        Queued => &[],
        Starting => &[Queued],
        WaitingInTurn => &[Queued, Starting],
        Accepted => &[Queued, Starting, WaitingInTurn],
        TurnStarted => &[Queued, Starting, WaitingInTurn, Accepted],
        Refused => &[Queued, Starting, WaitingInTurn],
        Failed if failed_turn => &[Queued, Starting, WaitingInTurn, Accepted, TurnStarted],
        Failed => &[Queued, Starting, WaitingInTurn],
    }
}

fn sql_list(states: &[DeliveryState]) -> String {
    if states.is_empty() {
        // Matches nothing (the CHECK keeps the column to real states).
        return "('')".to_owned();
    }
    let inner: Vec<String> = states.iter().map(|s| format!("'{}'", s.as_str())).collect();
    format!("({})", inner.join(", "))
}

/// Which command to settle.
#[derive(Debug, Clone, Copy)]
pub enum Target<'a> {
    /// By session and number (an ack, the interrupt).
    Seq { session_id: &'a str, seq: u64 },
    /// The newest command for a delivery id on this session (the
    /// `turn_started` event names the delivery).
    Delivery { session_id: &'a str, delivery_id: &'a str },
    /// The command that went into this turn on this session (a
    /// `turn_ended` with no delivery id).
    Turn { session_id: &'a str, turn_id: &'a str },
}

/// One move for [`settle_in`].
#[derive(Debug, Clone, Copy)]
pub struct Move<'a> {
    pub to: DeliveryState,
    /// The reason as given (stored redacted and cut: [`stored_reason`]).
    pub reason: Option<&'a str>,
    pub error_kind: Option<&'a str>,
    pub turn_id: Option<&'a str>,
    /// An ack from the pane: it must have been sent, and `acked_at` is set.
    pub ack: bool,
    /// A turn that ended failed (the one way past acceptance).
    pub failed_turn: bool,
}

impl<'a> Move<'a> {
    /// A move to `to`, with nothing else.
    pub fn to(to: DeliveryState) -> Self {
        Move { to, reason: None, error_kind: None, turn_id: None, ack: false, failed_turn: false }
    }

    pub fn reason(mut self, reason: &'a str) -> Self {
        self.reason = Some(reason);
        self
    }

    pub fn error_kind(mut self, kind: &'a str) -> Self {
        self.error_kind = Some(kind);
        self
    }

    pub fn turn(mut self, turn_id: &'a str) -> Self {
        self.turn_id = Some(turn_id);
        self
    }

    /// The pane's ack for this command.
    pub fn of_ack(result: &'a AckResult, error_kind: Option<&'a str>) -> Self {
        let mut m = Move::to(result.delivery_state());
        m.ack = true;
        match result {
            AckResult::Accepted { turn_id } => m.turn_id = turn_id.as_deref(),
            AckResult::WaitingInTurn => {}
            AckResult::Refused { reason, .. } | AckResult::Failed { reason, .. } => {
                m.reason = Some(reason.as_str());
                m.error_kind = error_kind;
            }
        }
        m
    }
}

/// What [`settle_in`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// The command moved.
    Moved {
        session_id: String,
        seq: u64,
        kind: String,
        delivery_id: Option<String>,
        from: DeliveryState,
        to: DeliveryState,
        /// This move was the delivery's first `accepted` or `turn_started`:
        /// `delivered` became 1.
        delivered_now: bool,
        /// Its text was kept (a raw refusal, or a fallback source's
        /// failure before acceptance).
        kept: bool,
    },
    /// The forward-only rule refused the move; nothing changed.
    NotAllowed { session_id: String, seq: u64, current: DeliveryState },
    /// No such command.
    Unknown,
    /// An ack for a command that was never sent: the pane cannot have it.
    NotSent,
}

/// The value a pane delivery's state is written as in `msg_deliveries.state`
/// (and read back by `hire::deliveries::postal_replay`): **the one place**
/// the pane's states are named for the delivery log. They are 0355's
/// values (its CHECK names `held_in_pane`, `waiting_in_turn`, `accepted`,
/// `refused` and `failed`), which `k5 msg log` and `k5 msg show` print in
/// plain words; the pane's finer states stay on `pane_commands.state`.
pub fn delivery_row_state(s: DeliveryState) -> &'static str {
    match s {
        DeliveryState::Queued | DeliveryState::Starting => crate::hire::deliveries::State::HeldInPane.as_str(),
        DeliveryState::WaitingInTurn => crate::hire::deliveries::State::WaitingInTurn.as_str(),
        DeliveryState::Accepted | DeliveryState::TurnStarted => crate::hire::deliveries::State::Accepted.as_str(),
        DeliveryState::Refused => crate::hire::deliveries::State::Refused.as_str(),
        DeliveryState::Failed => crate::hire::deliveries::State::Failed.as_str(),
    }
}

fn accepted_or_started(s: DeliveryState) -> bool {
    matches!(s, DeliveryState::Accepted | DeliveryState::TurnStarted)
}

/// **The one writer** of a command's state after the queueing, and of its
/// delivery row (`msg_deliveries`: `state` as [`delivery_row_state`] names
/// it, 0355's `reason`, `turn_id`, and `delivered = 1` on the first of
/// `accepted` or `turn_started`; never
/// back to 0). Runs in the caller's transaction (callers that hold none
/// use [`settle`]). The move is applied only from a state
/// [`allowed_from`] names, in the UPDATE's own `WHERE`.
pub fn settle_in(conn: &Connection, target: Target<'_>, mv: &Move<'_>, now: i64) -> rusqlite::Result<Settled> {
    type Row = (String, i64, String, Option<String>, String, Option<i64>, Option<String>);
    let read = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Row> {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
    };
    const COLS: &str = "session_id, seq, kind, delivery_id, state, sent_at, body";
    let row: Option<Row> = match target {
        Target::Seq { session_id, seq } => conn
            .query_row(
                &format!("SELECT {COLS} FROM pane_commands WHERE session_id = ?1 AND seq = ?2"),
                params![session_id, seq as i64],
                read,
            )
            .optional()?,
        Target::Delivery { session_id, delivery_id } => conn
            .query_row(
                &format!(
                    "SELECT {COLS} FROM pane_commands WHERE session_id = ?1 AND delivery_id = ?2
                     ORDER BY seq DESC LIMIT 1"
                ),
                params![session_id, delivery_id],
                read,
            )
            .optional()?,
        Target::Turn { session_id, turn_id } => conn
            .query_row(
                &format!(
                    "SELECT {COLS} FROM pane_commands WHERE session_id = ?1 AND turn_id = ?2
                     ORDER BY seq DESC LIMIT 1"
                ),
                params![session_id, turn_id],
                read,
            )
            .optional()?,
    };
    let Some((session_id, seq, kind, delivery_id, state, sent_at, body)) = row else {
        return Ok(Settled::Unknown);
    };
    if mv.ack && sent_at.is_none() {
        return Ok(Settled::NotSent);
    }
    // The CHECK keeps the column to the delivery states.
    let from: DeliveryState = state.parse().unwrap_or(DeliveryState::Failed);
    // The forward-only rule is the UPDATE's own `WHERE state IN (…)`: a
    // move it doesn't allow changes nothing (no check here to lean on).
    let allowed = allowed_from(mv.to, mv.failed_turn);
    let reason = mv.reason.map(stored_reason);
    // A message the pane holds for its turn's end keeps its text,
    // redacted, until it settles (a raw refusal then types it).
    let waiting_body = if mv.to == DeliveryState::WaitingInTurn && allowed.contains(&from) {
        redacted_waiting_body(body.as_deref())
    } else {
        None
    };
    let kept = if is_terminal(mv.to) && allowed.contains(&from) {
        keep_text(conn, &session_id, delivery_id.as_deref(), body.as_deref(), from, mv, now)?
    } else {
        None
    };
    let n = conn.execute(
        &format!(
            "UPDATE pane_commands SET state = ?3,
               state_reason = COALESCE(?4, state_reason), error_kind = COALESCE(?5, error_kind),
               turn_id = COALESCE(?6, turn_id),
               acked_at = CASE WHEN ?7 = 1 THEN ?8 ELSE acked_at END,
               body = CASE WHEN ?3 IN {TERMINAL_SQL} THEN ?9 ELSE COALESCE(?10, body) END,
               sinks_told = 0
             WHERE session_id = ?1 AND seq = ?2 AND state IN {}",
            sql_list(allowed)
        ),
        params![session_id, seq, mv.to.as_str(), reason, mv.error_kind, mv.turn_id, mv.ack as i64, now, kept, waiting_body],
    )?;
    if n == 0 {
        return Ok(Settled::NotAllowed { session_id, seq: seq as u64, current: from });
    }
    let delivered_now = !accepted_or_started(from) && accepted_or_started(mv.to);
    if let Some(id) = &delivery_id {
        settle_row(conn, id, (&session_id, seq as u64), from, mv, reason.as_deref(), sent_at.is_some(), kept.is_some(), now);
    }
    Ok(Settled::Moved {
        session_id,
        seq: seq as u64,
        kind,
        delivery_id,
        from,
        to: mv.to,
        delivered_now,
        kept: kept.is_some(),
    })
}

/// [`settle_in`] in its own transaction, on `conn`.
pub fn settle(conn: &Connection, target: Target<'_>, mv: &Move<'_>, now: i64) -> rusqlite::Result<Settled> {
    let tx = conn.unchecked_transaction()?;
    let out = settle_in(&tx, target, mv, now)?;
    tx.commit()?;
    Ok(out)
}

/// The words a raw refusal's row gets when its text couldn't be kept (a
/// pane below contract 3): a plain refusal, terminal (the raw reason
/// only with a kept text).
pub const RAW_OPEN_NOT_KEPT: &str = "the agent's raw CLI was open, and its pane couldn't keep the message to type it there";

/// The delivery row's half of a settle (the settle rule's PaneSettle, or
/// PaneTurnFailed past acceptance), for the delivery's newest command only
/// (the rule's own check). A move that keeps the row's state (queued to
/// starting, accepted to turn_started) writes only the turn id. A failure
/// before the command was ever sent is `failed_unsent`: nothing was typed,
/// so the delivery may be tried again. A refused move is logged; the
/// command's own move stands.
#[allow(clippy::too_many_arguments)]
fn settle_row(conn: &Connection, id: &str, cmd: (&str, u64), from: DeliveryState, mv: &Move<'_>, reason: Option<&str>, sent: bool, kept: bool, now: i64) {
    use crate::hire::deliveries::{rule, State};
    let (row_from, row_to) = (delivery_row_state(from), delivery_row_state(mv.to));
    // Never sent and never taken: a turn that started (accepted, even
    // before a send) and failed is PaneTurnFailed's `failed`.
    let unsent = mv.to == DeliveryState::Failed && !sent && !accepted_or_started(from);
    if row_from == row_to && !unsent {
        if let Some(turn) = mv.turn_id {
            if let Err(e) = crate::hire::deliveries::set_turn(conn, id, turn) {
                crate::log_debug!("[pane] delivery={id}: turn id not written: {e}");
            }
        }
        return;
    }
    let to = if unsent { State::FailedUnsent } else { crate::hire::deliveries::parse_state(row_to).unwrap_or(State::Failed) };
    let writer = if accepted_or_started(from) { rule::Writer::PaneTurnFailed } else { rule::Writer::PaneSettle };
    let mut row_reason = reason.map(str::to_owned).or_else(|| mv.error_kind.map(str::to_owned));
    if mv.to == DeliveryState::Refused && reason == Some(k5_agent_link::RAW_OPEN_REASON) && !kept {
        row_reason = Some(RAW_OPEN_NOT_KEPT.to_owned());
    }
    let terminal = !matches!(to, State::WaitingInTurn | State::HeldInPane);
    let r = rule::update(
        conn,
        id,
        writer,
        to,
        Some(rule::Ref { session_id: cmd.0, seq: cmd.1 }),
        "reason = ?4, turn_id = COALESCE(?5, turn_id), finished_at_ms = CASE WHEN ?6 = 1 THEN ?7 ELSE finished_at_ms END",
        &[&row_reason, &mv.turn_id, &(terminal as i64), &now],
    );
    if let Err(e) = r {
        crate::log_debug!("[pane] session={} command {} delivery={id}: its row keeps its state ({e})", cmd.0, cmd.1);
    }
}

/// Where a hand-back takes the row (the settle rule's HandBack), and the
/// typed outcome's fields.
#[derive(Debug, Clone, Default)]
pub struct HandBack<'a> {
    /// `typed_in` / `typed_in_busy` (the Enter went in), `held_at_prompt`
    /// (typed, its Enter waits for a prompt: the hold's journal row in the
    /// same transaction) or `failed` (not typed).
    pub to: Option<crate::hire::deliveries::State>,
    pub attempts: Option<i64>,
    pub woke: bool,
    pub wake_ms: Option<i64>,
    pub target_session_id: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub recipient_busy: Option<bool>,
    /// The failure's or the hold's words.
    pub reason: Option<&'a str>,
}

/// The command whose kept text is being typed for delivery `id` (its
/// typing mark, written before the typing).
pub fn typing_command(conn: &Connection, delivery_id: &str) -> rusqlite::Result<Option<(String, u64)>> {
    conn.query_row(
        &format!(
            "SELECT session_id, seq FROM pane_commands WHERE delivery_id = ?1 AND state IN {TERMINAL_SQL}
               AND body IS NOT NULL AND json_valid(body) AND COALESCE(json_extract(body, '$.kept.typing'), 0) = 1
             ORDER BY queued_at DESC, seq DESC LIMIT 1"
        ),
        params![delivery_id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)),
    )
    .optional()
}

/// The typed fallback's outcome (the settle table's HandBack): the row
/// leaves the pane's raw refusal for the typed path, at `h.to`, with the
/// typed outcome's fields, for the command that was typed (`cmd`, else its
/// typing mark) and only while it is the delivery's newest. Its kept text
/// is purged in the same transaction (the caller's). Once: anything else is
/// refused, unchanged.
pub fn hand_back(conn: &Connection, delivery_id: &str, cmd: Option<(&str, u64)>, h: &HandBack<'_>) -> Result<(), crate::hire::deliveries::rule::WriteError> {
    use crate::hire::deliveries::{rule, State};
    let found = match cmd {
        Some((s, q)) => Some((s.to_owned(), q)),
        None => typing_command(conn, delivery_id)?,
    };
    let to = h.to.unwrap_or(State::Failed);
    let held = to == State::HeldAtPrompt;
    let r = found.as_ref().map(|(s, q)| rule::Ref { session_id: s, seq: *q });
    rule::update(
        conn,
        delivery_id,
        rule::Writer::HandBack,
        to,
        r,
        "attempts = ?4, woke = ?5, wake_ms = ?6, target_session_id = COALESCE(?7, target_session_id), branch = ?8, \
         recipient_busy = ?9, reason = ?10, hint = NULL, turn_id = NULL, finished_at_ms = CASE WHEN ?11 = 1 THEN NULL ELSE ?12 END",
        &[&h.attempts, &(h.woke as i64), &h.wake_ms, &h.target_session_id, &h.branch, &h.recipient_busy.map(|b| b as i64), &h.reason, &(held as i64), &super::now_ms()],
    )?;
    if let Some((s, q)) = &found {
        purge_kept(conn, s, *q)?;
    }
    Ok(())
}

/// A message refused because the raw CLI was open that will never be typed
/// (a typing a restart cut short, the pane ended, a sign-in or a raw
/// session of unknown purpose, a queueing again that failed, the 24 h
/// expiry): its delivery row leaves the raw refusal for `failed`, `why`
/// (the settle rule's RawUntyped), for command `cmd` while it is the
/// delivery's newest, so a Postal replay and the stored file's landing see
/// it settled. The command keeps `refused`.
pub fn settle_raw_untyped(conn: &Connection, delivery_id: &str, cmd: (&str, u64), why: &str) -> Result<(), crate::hire::deliveries::rule::WriteError> {
    use crate::hire::deliveries::{rule, State};
    rule::update(
        conn,
        delivery_id,
        rule::Writer::RawUntyped,
        State::Failed,
        Some(rule::Ref { session_id: cmd.0, seq: cmd.1 }),
        "reason = ?4, finished_at_ms = ?5",
        &[&why, &super::now_ms()],
    )
}

/// What [`record_ack`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckRecorded {
    /// The ack is stored; `state` is the command's new state.
    Recorded { kind: String, delivery_id: Option<String>, state: DeliveryState },
    /// The command was already past this state (terminal, or the
    /// `turn_started` event came first); nothing changed. The caller checks
    /// whether its sinks were told ([`untold`]).
    Repeated,
    /// No command with this number on this session.
    Unknown,
    /// The command was never sent: the pane cannot have it.
    NotSent,
}

fn error_kind_str(result: &AckResult) -> Option<String> {
    match result {
        AckResult::Refused { error_kind, .. } | AckResult::Failed { error_kind, .. } => {
            error_kind.as_ref().and_then(|k| serde_json::to_value(k).ok()).and_then(|v| v.as_str().map(str::to_owned))
        }
        _ => None,
    }
}

/// Store the pane's ack for command `seq`, through [`settle_in`].
pub fn record_ack(conn: &Connection, session_id: &str, seq: u64, result: &AckResult, now: i64) -> rusqlite::Result<AckRecorded> {
    let kind = error_kind_str(result);
    let mv = Move::of_ack(result, kind.as_deref());
    Ok(match settle(conn, Target::Seq { session_id, seq }, &mv, now)? {
        Settled::Moved { kind, delivery_id, to, .. } => AckRecorded::Recorded { kind, delivery_id, state: to },
        Settled::NotAllowed { .. } => AckRecorded::Repeated,
        Settled::Unknown => AckRecorded::Unknown,
        Settled::NotSent => AckRecorded::NotSent,
    })
}

/// The `turn_started` event: the command it names moves to
/// `turn_started` with the turn id (which may come before the `accepted`
/// ack: `delivered` is written by whichever is first).
pub fn record_turn_started(conn: &Connection, session_id: &str, delivery_id: &str, turn_id: &str, now: i64) -> rusqlite::Result<Settled> {
    settle(conn, Target::Delivery { session_id, delivery_id }, &Move::to(DeliveryState::TurnStarted).turn(turn_id), now)
}

/// The reason a command gets from a turn that ended failed.
pub const TURN_FAILED: &str = "turn_failed";

/// A turn that ended `failed`: its command fails, even after acceptance
/// (`delivered` stays 1). Found by delivery id when the event names one,
/// else by turn id.
pub fn record_turn_failed(
    conn: &Connection,
    session_id: &str,
    delivery_id: Option<&str>,
    turn_id: &str,
    why: Option<&str>,
    now: i64,
) -> rusqlite::Result<Settled> {
    let mut mv = Move::to(DeliveryState::Failed).error_kind(TURN_FAILED).turn(turn_id);
    mv.reason = Some(why.unwrap_or("the agent's turn failed"));
    mv.failed_turn = true;
    let target = match delivery_id {
        Some(d) => Target::Delivery { session_id, delivery_id: d },
        None => Target::Turn { session_id, turn_id },
    };
    settle(conn, target, &mv, now)
}

// ── the kept text ────────────────────────────────────────────────────

/// A kept text is purged after this long, counted from the refusal or the
/// failure, whatever happened to it.
pub const KEPT_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// Why a text was kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptWhy {
    /// Refused because the raw CLI is open: the daemon types it.
    RawRefused,
    /// A fallback source's message failed before acceptance: the daemon
    /// writes its fallback (inbox, or Chatter for docs).
    FallbackFailed,
}

#[derive(Serialize, Deserialize)]
struct KeptBody {
    kept: KeptStored,
}

#[derive(Serialize, Deserialize)]
struct KeptStored {
    why: KeptWhy,
    /// The text, through the inbox store's redactor.
    text: String,
    /// How many values the redactor replaced.
    redacted: usize,
    /// When it was kept (Unix ms).
    at: i64,
    /// The workspace folder for its fallback (from the queueing).
    #[serde(default)]
    workspace: Option<String>,
    /// The sender's type was untrusted.
    #[serde(default)]
    untrusted: bool,
    /// The sidecar it was for.
    #[serde(default)]
    sidecar: Option<String>,
    /// The typed fallback began (S4a: typing is at most once): a
    /// restart that finds this never types it again; it tells the sender
    /// it may not have arrived.
    #[serde(default)]
    typing: bool,
}

/// The text to keep for this move, as the JSON stored in `body`, or none.
fn keep_text(
    conn: &Connection,
    session_id: &str,
    delivery_id: Option<&str>,
    body: Option<&str>,
    from: DeliveryState,
    mv: &Move<'_>,
    now: i64,
) -> rusqlite::Result<Option<String>> {
    let Some(Command::Deliver { text, .. }) = body.and_then(|b| serde_json::from_str::<Command>(b).ok()) else {
        return Ok(None);
    };
    let raw_body = body.and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok()).unwrap_or_default();
    // Values a waiting message's text already lost when it was redacted.
    let earlier = raw_body.get(REDACTED_KEY).and_then(|n| n.as_u64()).unwrap_or(0) as usize;
    let workspace = raw_body.get(WORKSPACE_KEY).and_then(|v| v.as_str()).map(str::to_owned);
    let untrusted = raw_body.get(UNTRUSTED_KEY).and_then(|v| v.as_bool()).unwrap_or(false);
    let sidecar = raw_body.get(SIDECAR_KEY).and_then(|v| v.as_str()).map(str::to_owned);
    let typed_form = raw_body.get(TYPED_FORM_KEY).and_then(|v| v.as_str()).map(str::to_owned);
    let why = if mv.to == DeliveryState::Refused && mv.reason == Some(k5_agent_link::RAW_OPEN_REASON) {
        // Only a pane that never uses this reason while signing in
        // (contract 3) has its refusal typed; an older one's is a refusal.
        let contract: Option<i64> = conn
            .query_row("SELECT contract_version FROM pane_sessions WHERE session_id = ?1", params![session_id], |r| r.get(0))
            .optional()?
            .flatten();
        if contract.unwrap_or(0) < i64::from(k5_agent_link::RAW_PURPOSE_SINCE) {
            return Ok(None);
        }
        KeptWhy::RawRefused
    } else if mv.to == DeliveryState::Failed
        && !accepted_or_started(from)
        && delivery_id.is_some_and(|d| Origin::of(d).keeps_text_on_failure())
    {
        KeptWhy::FallbackFailed
    } else {
        return Ok(None);
    };
    // A raw refusal is typed into the vendor's own app: its typed form (a
    // whole heartbeat body's pointer), never the body (S4b).
    let (text, earlier) = match (why, typed_form) {
        (KeptWhy::RawRefused, Some(t)) => (t, 0),
        _ => (text, earlier),
    };
    let (redacted_text, now_redacted) = crate::redaction::redact_counted(&text);
    let redacted = earlier + now_redacted;
    let stored = KeptBody { kept: KeptStored { why, text: redacted_text, redacted, at: now, workspace, untrusted, sidecar, typing: false } };
    Ok(serde_json::to_string(&stored).ok())
}

/// The key a waiting message's stored command carries: how many values its
/// text lost to the redactor (the pane already has the message; the row
/// keeps only the redacted text, for a raw refusal's typed fallback).
const REDACTED_KEY: &str = "k2_redacted";

/// A `deliver`'s stored command with its text redacted, and the count.
fn redacted_waiting_body(body: Option<&str>) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(body?).ok()?;
    if v.get("kind").and_then(|k| k.as_str()) != Some("deliver") || v.get(REDACTED_KEY).is_some() {
        return None;
    }
    let text = v.get("text")?.as_str()?.to_owned();
    let (redacted, n) = crate::redaction::redact_counted(&text);
    v["text"] = serde_json::Value::String(redacted);
    v[REDACTED_KEY] = serde_json::json!(n);
    serde_json::to_string(&v).ok()
}

/// A kept text, read back.
#[derive(Clone, PartialEq, Eq)]
pub struct Kept {
    pub session_id: String,
    pub seq: u64,
    pub delivery_id: Option<String>,
    pub source: Option<String>,
    pub state: DeliveryState,
    pub state_reason: Option<String>,
    pub why: KeptWhy,
    /// The redacted text (what is typed, or written to the fallback).
    pub text: String,
    /// How many values were redacted from it (said, never named).
    pub redacted: usize,
    /// When it was kept (Unix ms).
    pub kept_at: i64,
    /// The workspace folder for its fallback, from the queueing.
    pub workspace: Option<String>,
    /// The sender's type was untrusted.
    pub untrusted: bool,
    /// The sidecar it was for (its full address).
    pub sidecar: Option<String>,
    /// The typed fallback began before a restart: never typed again.
    pub typing: bool,
    /// Its session is dead.
    pub session_dead: bool,
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kept")
            .field("session_id", &self.session_id)
            .field("seq", &self.seq)
            .field("delivery_id", &self.delivery_id)
            .field("why", &self.why)
            .field("text", &format_args!("<{} bytes, sha256 {}>", self.text.len(), text_hash(&self.text)))
            .field("redacted", &self.redacted)
            .field("kept_at", &self.kept_at)
            .field("session_dead", &self.session_dead)
            .finish()
    }
}

/// The first 12 hex digits of a text's SHA-256: all a log line may carry
/// of a message.
pub fn text_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(text.as_bytes());
    super::hex(&d[..6])
}

const KEPT_COLUMNS: &str = "c.session_id, c.seq, c.delivery_id, c.source, c.state, c.state_reason, c.body, \
     COALESCE(s.state = 'dead', 1)";

fn kept_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Kept>> {
    let body: Option<String> = r.get(6)?;
    let Some(KeptBody { kept }) = body.as_deref().and_then(|b| serde_json::from_str::<KeptBody>(b).ok()) else {
        return Ok(None);
    };
    let state: String = r.get(4)?;
    Ok(Some(Kept {
        session_id: r.get(0)?,
        seq: r.get::<_, i64>(1)?.max(0) as u64,
        delivery_id: r.get(2)?,
        source: r.get(3)?,
        state: state.parse().unwrap_or(DeliveryState::Failed),
        state_reason: r.get(5)?,
        why: kept.why,
        text: kept.text,
        redacted: kept.redacted,
        kept_at: kept.at,
        workspace: kept.workspace,
        untrusted: kept.untrusted,
        sidecar: kept.sidecar,
        typing: kept.typing,
        session_dead: r.get::<_, i64>(7)? != 0,
    }))
}

/// Every kept text, oldest first: the boot scan, and the worker's list.
pub fn kept_texts(conn: &Connection) -> rusqlite::Result<Vec<Kept>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {KEPT_COLUMNS} FROM pane_commands c LEFT JOIN pane_sessions s ON s.session_id = c.session_id
         WHERE c.state IN {TERMINAL_SQL} AND c.body IS NOT NULL
         ORDER BY c.queued_at ASC, c.seq ASC"
    ))?;
    let rows = stmt.query_map([], kept_of)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().flatten().collect())
}

/// One command's kept text, when it has one.
pub fn kept_text(conn: &Connection, session_id: &str, seq: u64) -> rusqlite::Result<Option<Kept>> {
    conn.query_row(
        &format!(
            "SELECT {KEPT_COLUMNS} FROM pane_commands c LEFT JOIN pane_sessions s ON s.session_id = c.session_id
             WHERE c.session_id = ?1 AND c.seq = ?2 AND c.state IN {TERMINAL_SQL} AND c.body IS NOT NULL"
        ),
        params![session_id, seq as i64],
        kept_of,
    )
    .optional()
    .map(Option::flatten)
}

/// Purge a kept text: it was typed, written to its fallback, or given up.
/// True when there was one.
pub fn purge_kept(conn: &Connection, session_id: &str, seq: u64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        &format!("UPDATE pane_commands SET body = NULL WHERE session_id = ?1 AND seq = ?2 AND state IN {TERMINAL_SQL}"),
        params![session_id, seq as i64],
    )?;
    Ok(n == 1)
}

/// Write the typed fallback's intent mark before typing (typing is at
/// most once across a crash). False when it was already set (a restart
/// found an interrupted typing: never type it again) or there is no kept
/// text.
pub fn mark_typing(conn: &Connection, session_id: &str, seq: u64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        &format!(
            "UPDATE pane_commands SET body = json_set(body, '$.kept.typing', json('true'))
             WHERE session_id = ?1 AND seq = ?2 AND state IN {TERMINAL_SQL} AND body IS NOT NULL
               AND json_valid(body) AND json_extract(body, '$.kept.text') IS NOT NULL
               AND COALESCE(json_extract(body, '$.kept.typing'), 0) = 0"
        ),
        params![session_id, seq as i64],
    )?;
    Ok(n == 1)
}

/// The reason and error kind of a message the old run held for its turn's
/// end at a takeover (`waiting_in_turn`): the pane had it, the agent never
/// did, and the new pane run never gets it.
pub const PANE_REPLACED: &str = "pane_replaced";

/// The error kind of a command the old run was sent and never acked at a
/// takeover: it may have reached the agent. Its own kind, never a refusal.
pub const HANDED_OVER: &str = "handed_over";

/// The reason a [`HANDED_OVER`] command fails with, and what its sender is
/// told, word for word.
pub const HANDED_OVER_REASON: &str =
    "handed over to a new pane before the agent confirmed it; it may or may not have been acted on";

/// A takeover: through [`settle_in`], fail every command the old run
/// `old_run` was sent and never acked ([`HANDED_OVER`],
/// [`HANDED_OVER_REASON`]: it may have been acted on), and every message
/// held for a turn's end ([`PANE_REPLACED`]: only the old run can have acked
/// one, and the agent never got it). Runs in the promotion's transaction;
/// the deliveries sink tells each sender. Returns how many.
pub fn fail_on_takeover(conn: &Connection, session_id: &str, old_run: &str, now: i64) -> rusqlite::Result<usize> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT seq, state FROM pane_commands
             WHERE session_id = ?1
               AND ((state IN ('queued', 'starting') AND sent_run_id = ?2 AND acked_at IS NULL)
                    OR state = 'waiting_in_turn')
             ORDER BY seq ASC",
        )?;
        let it = stmt.query_map(params![session_id, old_run], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<rusqlite::Result<_>>()?
    };
    let mut n = 0;
    for (seq, state) in rows {
        let mv = if state == DeliveryState::WaitingInTurn.as_str() {
            Move::to(DeliveryState::Failed).reason(PANE_REPLACED).error_kind(PANE_REPLACED)
        } else {
            Move::to(DeliveryState::Failed).reason(HANDED_OVER_REASON).error_kind(HANDED_OVER)
        };
        if let Settled::Moved { .. } = settle_in(conn, Target::Seq { session_id, seq: seq as u64 }, &mv, now)? {
            n += 1;
        }
    }
    Ok(n)
}

/// The kept texts past [`KEPT_MAX_AGE_MS`] at `now`, purged here and
/// returned (with their text) so the caller can say the message was never
/// typed. The expiry's own check; the daily sweep is only its backstop.
pub fn expire_kept(conn: &Connection, now: i64) -> rusqlite::Result<Vec<Kept>> {
    let tx = conn.unchecked_transaction()?;
    let old: Vec<Kept> = kept_texts(&tx)?.into_iter().filter(|k| k.kept_at < now - KEPT_MAX_AGE_MS).collect();
    for k in &old {
        purge_kept(&tx, &k.session_id, k.seq)?;
    }
    tx.commit()?;
    Ok(old)
}

// ── the sinks' mark ──────────────────────────────────────────────────

/// The sinks have done what state `state` asks of command `seq`: set
/// `sinks_told` again. Only while the command is still in that state, so a
/// later move that came meanwhile stays untold. True when it was set.
pub fn mark_told(conn: &Connection, session_id: &str, seq: u64, state: DeliveryState) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_commands SET sinks_told = 1 WHERE session_id = ?1 AND seq = ?2 AND state = ?3 AND sinks_told = 0",
        params![session_id, seq as i64, state.as_str()],
    )?;
    Ok(n == 1)
}

/// A heartbeat occurrence's command the agent took (accepted, or
/// its turn started) is told only by the stamp that fires the occurrence,
/// in the stamp's own transaction: never before it, so a stop between the
/// pane's word and the stamp leaves it untold, and the boot reconcile
/// stamps it (once). Returns how many rows were marked.
pub fn mark_taken_told(conn: &Connection, delivery_id: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE pane_commands SET sinks_told = 1 WHERE delivery_id = ?1 AND sinks_told = 0 AND state IN ('accepted', 'turn_started')",
        params![delivery_id],
    )
}

/// The error kind of a heartbeat's wake withdrawn because the heartbeat
/// was turned off, archived or deleted.
pub const HEARTBEAT_OFF: &str = "heartbeat_off";

/// A heartbeat turned off, archived or deleted while an agent
/// pane holds its wake (queued, starting, or waiting for a turn to end):
/// each such command for `delivery_id` fails now, told (nothing to tell
/// anyone: its owner turned it off), and a pane at contract 3 that was
/// sent it is sent a `withdraw`, so the agent never runs it. A raw
/// refusal's text kept for the typed fallback goes, told. A
/// command the agent already took is left alone (that wake ran). Returns
/// the commands withdrawn: `(session id, number)`.
pub fn withdraw_heartbeat_wake(conn: &Connection, delivery_id: &str, now: i64) -> rusqlite::Result<Vec<(String, u64)>> {
    let open: Vec<CommandState> = conn
        .prepare(&format!(
            "SELECT {STATE_COLUMNS} FROM pane_commands WHERE delivery_id = ?1 AND state IN ('queued', 'starting', 'waiting_in_turn') ORDER BY seq"
        ))?
        .query_map(params![delivery_id], state_of)?
        .collect::<rusqlite::Result<_>>()?;
    let mut failed = Vec::new();
    for c in open {
        let mv = Move::to(DeliveryState::Failed).reason("the heartbeat was turned off before the agent took its wake").error_kind(HEARTBEAT_OFF);
        let settled = settle(conn, Target::Seq { session_id: &c.session_id, seq: c.seq }, &mv, now)?;
        if !matches!(settled, Settled::Moved { .. }) {
            continue;
        }
        mark_told(conn, &c.session_id, c.seq, DeliveryState::Failed)?;
        let contract: Option<i64> = conn
            .query_row("SELECT contract_version FROM pane_sessions WHERE session_id = ?1", [&c.session_id], |r| r.get(0))
            .optional()?
            .flatten();
        if c.sent_at.is_some() && contract.unwrap_or(0) >= i64::from(k5_agent_link::RAW_PURPOSE_SINCE) {
            match enqueue_in(conn, &c.session_id, &Command::Withdraw { delivery_id: delivery_id.to_owned() }, now) {
                // The pane's long poll hears it now, not at its next poll.
                Ok(_) => super::notify::wake(&c.session_id),
                Err(e) => crate::log_debug!("[pane-commands] session={} command {}: the withdraw for a heartbeat turned off was not queued: {e:?}", c.session_id, c.seq),
            }
        }
        failed.push((c.session_id, c.seq));
    }
    // Refused because the raw CLI was open, its text kept for the typed
    // fallback and not yet being typed: the text goes and the command is
    // told, so the fallback never types it. One already being typed is the
    // fallback's (its stamp finds no lease).
    let kept: Vec<(String, i64)> = conn
        .prepare(
            "SELECT session_id, seq FROM pane_commands WHERE delivery_id = ?1 AND state = 'refused' AND state_reason = ?2 AND body IS NOT NULL \
               AND NOT (json_valid(body) AND COALESCE(json_extract(body, '$.kept.typing'), 0) != 0) ORDER BY seq",
        )?
        .query_map(params![delivery_id, k5_agent_link::RAW_OPEN_REASON], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (session_id, seq) in kept {
        let n = conn.execute(
            "UPDATE pane_commands SET body = NULL, sinks_told = 1, error_kind = COALESCE(error_kind, ?3) \
             WHERE session_id = ?1 AND seq = ?2 AND state = 'refused' AND body IS NOT NULL",
            params![session_id, seq, HEARTBEAT_OFF],
        )?;
        if n == 1 {
            failed.push((session_id, seq.max(0) as u64));
        }
    }
    Ok(failed)
}

/// Every command whose last move its sinks never finished with (the boot
/// reconcile, and the check on a repeated ack), oldest first.
pub fn untold(conn: &Connection) -> rusqlite::Result<Vec<CommandState>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {STATE_COLUMNS} FROM pane_commands WHERE sinks_told = 0 ORDER BY queued_at ASC, seq ASC"
    ))?;
    let rows = stmt.query_map([], state_of)?;
    rows.collect()
}

// ── reads ────────────────────────────────────────────────────────────

/// One command's stored state (no body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandState {
    pub session_id: String,
    pub seq: u64,
    pub kind: String,
    pub delivery_id: Option<String>,
    pub source: Option<String>,
    pub state: DeliveryState,
    pub state_reason: Option<String>,
    pub error_kind: Option<String>,
    pub turn_id: Option<String>,
    pub queued_at: i64,
    pub sent_at: Option<i64>,
    /// The pane run it was last sent to.
    pub sent_run_id: Option<String>,
    pub acked_at: Option<i64>,
    /// The body is still stored (false once terminal, but for a kept text).
    pub has_body: bool,
    /// The sinks have finished with its last move.
    pub sinks_told: bool,
}

const STATE_COLUMNS: &str = "session_id, seq, kind, delivery_id, source, state, state_reason, error_kind, \
     turn_id, queued_at, sent_at, acked_at, body IS NOT NULL, sent_run_id, sinks_told";

fn state_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<CommandState> {
    let state: String = r.get(5)?;
    Ok(CommandState {
        session_id: r.get(0)?,
        seq: r.get::<_, i64>(1)?.max(0) as u64,
        kind: r.get(2)?,
        delivery_id: r.get(3)?,
        source: r.get(4)?,
        // The CHECK keeps the column to the delivery states.
        state: state.parse().unwrap_or(DeliveryState::Failed),
        state_reason: r.get(6)?,
        error_kind: r.get(7)?,
        turn_id: r.get(8)?,
        queued_at: r.get(9)?,
        sent_at: r.get(10)?,
        acked_at: r.get(11)?,
        has_body: r.get(12)?,
        sent_run_id: r.get(13)?,
        sinks_told: r.get::<_, i64>(14)? != 0,
    })
}

/// The newest command carrying `delivery_id`, on any session.
pub fn state_in(conn: &Connection, delivery_id: &str) -> rusqlite::Result<Option<CommandState>> {
    conn.query_row(
        &format!(
            "SELECT {STATE_COLUMNS} FROM pane_commands WHERE delivery_id = ?1 ORDER BY queued_at DESC, seq DESC LIMIT 1"
        ),
        params![delivery_id],
        state_of,
    )
    .optional()
}

/// The newest command carrying `delivery_id` **on this session** (at most
/// once by id per session; on another session, a new pane after a death, it
/// is a new command).
pub fn state_on(conn: &Connection, session_id: &str, delivery_id: &str) -> rusqlite::Result<Option<CommandState>> {
    conn.query_row(
        &format!(
            "SELECT {STATE_COLUMNS} FROM pane_commands WHERE session_id = ?1 AND delivery_id = ?2 ORDER BY seq DESC LIMIT 1"
        ),
        params![session_id, delivery_id],
        state_of,
    )
    .optional()
}

/// Does this command still hold its delivery open (S4b)?
/// Queued, starting, or waiting for a turn to end; or refused because the
/// raw CLI opened, with its text kept for the typed fallback, which will
/// type it or queue it again.
pub fn holds_open(c: &CommandState) -> bool {
    matches!(c.state, DeliveryState::Queued | DeliveryState::Starting | DeliveryState::WaitingInTurn)
        || (c.state == DeliveryState::Refused && c.state_reason.as_deref() == Some(k5_agent_link::RAW_OPEN_REASON) && c.has_body)
}

/// Is the newest command carrying `delivery_id`, on any session, still open
/// ([`holds_open`]), or settled but not yet handed to the sinks (its
/// acceptance or failure still to be told to the heartbeat)? A
/// heartbeat's lease is kept while its occurrence is (the sweeps skip it),
/// and a fire that finds it so is a silent skip.
pub fn occurrence_open(conn: &Connection, delivery_id: &str) -> rusqlite::Result<bool> {
    Ok(state_in(conn, delivery_id)?.as_ref().is_some_and(|c| holds_open(c) || !c.sinks_told))
}

/// [`state_in`] on the main database (S4, `k2 msg verify`).
pub fn state(delivery_id: &str) -> rusqlite::Result<Option<CommandState>> {
    let db = crate::db::shared();
    let conn = db.lock();
    state_in(&conn, delivery_id)
}

/// One command by number.
pub fn get(conn: &Connection, session_id: &str, seq: u64) -> rusqlite::Result<Option<CommandState>> {
    conn.query_row(
        &format!("SELECT {STATE_COLUMNS} FROM pane_commands WHERE session_id = ?1 AND seq = ?2"),
        params![session_id, seq as i64],
        state_of,
    )
    .optional()
}

/// Commands sent and never acknowledged, oldest first: never served to
/// another pane run (S4 tells the Thread instead).
pub fn sent_unacked(conn: &Connection, session_id: &str) -> rusqlite::Result<Vec<CommandState>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {STATE_COLUMNS} FROM pane_commands
         WHERE session_id = ?1 AND sent_at IS NOT NULL AND acked_at IS NULL
           AND state NOT IN {TERMINAL_SQL}
         ORDER BY seq ASC"
    ))?;
    let rows = stmt.query_map(params![session_id], state_of)?;
    rows.collect()
}

/// Commands a death failed that had been sent and never acked (§6.1:
/// they may or may not have reached the agent, and are not sent again).
/// [`sent_unacked`] doesn't list a failed one.
pub fn failed_sent_unacked(conn: &Connection, session_id: &str) -> rusqlite::Result<Vec<CommandState>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {STATE_COLUMNS} FROM pane_commands
         WHERE session_id = ?1 AND state = 'failed' AND sent_at IS NOT NULL AND acked_at IS NULL
           AND error_kind = ?2
         ORDER BY seq ASC"
    ))?;
    let rows = stmt.query_map(params![session_id, PROCESS_EXITED], state_of)?;
    rows.collect()
}

/// Which open commands [`fail_open`] ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRows {
    /// Every command not in a terminal state (the session died).
    All,
    /// Commands sent and never acked (a re-mint: a new pane never gets them).
    SentUnacked,
}

/// The reason, and error kind, an open command gets when its pane is gone.
pub const PROCESS_EXITED: &str = "process_exited";

/// End the session's open commands through [`settle_in`]: `failed`, error
/// kind and reason [`PROCESS_EXITED`], body cleared but for a fallback
/// source's kept text. One that had been sent and never acked is listed
/// by [`failed_sent_unacked`]. Runs in the caller's transaction.
/// Returns how many it ended.
pub fn fail_open(conn: &Connection, session_id: &str, which: OpenRows) -> rusqlite::Result<usize> {
    fail_open_as(conn, session_id, which, PROCESS_EXITED, PROCESS_EXITED).map(|seqs| seqs.len())
}

/// [`fail_open`] with its own reason and error kind (a retired agent's pane:
/// `agent_retired`, the retire's answer). Returns the commands it ended.
pub fn fail_open_as(conn: &Connection, session_id: &str, which: OpenRows, reason: &str, kind: &str) -> rusqlite::Result<Vec<u64>> {
    let only_sent = matches!(which, OpenRows::SentUnacked);
    let open: Vec<i64> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT seq FROM pane_commands
             WHERE session_id = ?1 AND state NOT IN {TERMINAL_SQL}
               AND (?2 = 0 OR (sent_at IS NOT NULL AND acked_at IS NULL))
             ORDER BY seq ASC"
        ))?;
        let rows = stmt.query_map(params![session_id, only_sent as i64], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let now = super::now_ms();
    let mut ended = Vec::new();
    for seq in open {
        let mv = Move::to(DeliveryState::Failed).reason(reason).error_kind(kind);
        if let Settled::Moved { .. } = settle_in(conn, Target::Seq { session_id, seq: seq as u64 }, &mv, now)? {
            ended.push(seq as u64);
        }
    }
    // A raw refusal's kept text can't be typed into this session:
    // its sinks hear of it (they say so to the sender, then purge it).
    if !only_sent {
        conn.execute(
            "UPDATE pane_commands SET sinks_told = 0 WHERE session_id = ?1 AND state = 'refused' AND body IS NOT NULL",
            params![session_id],
        )?;
    }
    Ok(ended)
}

/// A command is held at most this long; then the sweep fails it, so its
/// sender hears of it (a stalled link for a day).
pub const OPEN_BODY_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// The hard ceiling for a message the pane holds for its turn's end.
pub const WAITING_MAX_AGE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// The reason and error kind of a message whose turn never ended within
/// [`WAITING_MAX_AGE_MS`].
pub const TURN_NEVER_ENDED: &str = "turn_never_ended";

/// The error kind of a command held over [`OPEN_BODY_MAX_AGE_MS`].
pub const HELD_TOO_LONG_KIND: &str = "held_too_long";

/// The reason a command held over [`OPEN_BODY_MAX_AGE_MS`] fails with.
pub const HELD_TOO_LONG: &str = "held over 24 hours and never taken by the agent";

/// What [`sweep`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Swept {
    /// Rows deleted (commands and sessions).
    pub deleted: usize,
    /// Commands it failed because they were held over a day: the caller
    /// tells the sinks.
    pub failed: Vec<(String, u64)>,
}

/// The daily sweep: fail every command the daemon has held over a day
/// (`queued` or `starting`: [`HELD_TOO_LONG`], through [`settle_in`]);
/// fail a `waiting_in_turn` message past 7 days ([`TURN_NEVER_ENDED`]);
/// clear any terminal row's
/// body that is still there, sparing a kept text younger than
/// [`KEPT_MAX_AGE_MS`]; delete terminal rows (and any row of a dead or
/// forgotten session) whose last change is older than [`RETENTION_MS`]
/// (a terminal row only once its sinks were told, so a failure this sweep
/// made is never deleted before its sender hears of it);
/// and delete dead sessions as old with no command left.
pub fn sweep(conn: &Connection, now: i64) -> rusqlite::Result<Swept> {
    let tx = conn.unchecked_transaction()?;
    let old: Vec<(String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT session_id, seq FROM pane_commands
             WHERE state IN ('queued', 'starting') AND queued_at < ?1
             ORDER BY queued_at ASC, seq ASC",
        )?;
        let rows = stmt.query_map(params![now - OPEN_BODY_MAX_AGE_MS], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut failed = Vec::new();
    for (sid, seq) in old {
        let mv = Move::to(DeliveryState::Failed).reason(HELD_TOO_LONG).error_kind(HELD_TOO_LONG_KIND);
        if let Settled::Moved { .. } = settle_in(&tx, Target::Seq { session_id: &sid, seq: seq as u64 }, &mv, now)? {
            failed.push((sid, seq as u64));
        }
    }
    // A message the pane holds for its turn's end (`waiting_in_turn`) is
    // the pane's to deliver however long the turn runs, and keeps its
    // redacted text until it settles. A death fails it through the
    // settle function. Past a hard ceiling of 7 days it fails visibly
    // ([`TURN_NEVER_ENDED`]) and its text is purged.
    let stuck: Vec<(String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT session_id, seq FROM pane_commands
             WHERE state = 'waiting_in_turn' AND COALESCE(acked_at, queued_at) < ?1
             ORDER BY queued_at ASC, seq ASC",
        )?;
        let rows = stmt.query_map(params![now - WAITING_MAX_AGE_MS], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (sid, seq) in stuck {
        let mv = Move::to(DeliveryState::Failed).reason(TURN_NEVER_ENDED).error_kind(TURN_NEVER_ENDED);
        if let Settled::Moved { .. } = settle_in(&tx, Target::Seq { session_id: &sid, seq: seq as u64 }, &mv, now)? {
            failed.push((sid, seq as u64));
        }
    }
    tx.execute(
        &format!(
            "UPDATE pane_commands SET body = NULL
             WHERE state IN {TERMINAL_SQL} AND body IS NOT NULL
               AND NOT (json_valid(body) AND json_extract(body, '$.kept.at') IS NOT NULL
                        AND json_extract(body, '$.kept.at') >= ?1)"
        ),
        params![now - KEPT_MAX_AGE_MS],
    )?;
    let cutoff = now - RETENTION_MS;
    let commands = tx.execute(
        &format!(
            "DELETE FROM pane_commands
             WHERE COALESCE(acked_at, sent_at, queued_at) < ?1
               AND ((state IN {TERMINAL_SQL} AND sinks_told = 1)
                    OR NOT EXISTS (SELECT 1 FROM pane_sessions s
                                   WHERE s.session_id = pane_commands.session_id AND s.state != 'dead'))"
        ),
        params![cutoff],
    )?;
    let sessions = tx.execute(
        "DELETE FROM pane_sessions WHERE state = 'dead' AND updated_at < ?1
           AND NOT EXISTS (SELECT 1 FROM pane_commands c WHERE c.session_id = pane_sessions.session_id)",
        params![cutoff],
    )?;
    tx.commit()?;
    Ok(Swept { deleted: commands + sessions, failed })
}
