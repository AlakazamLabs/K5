//! `pane_commands`: the durable queue behind `GET /pane/commands`
//! (migration 0340, PRD §6.1, §9 step 6).
//!
//! - [`enqueue`] numbers a command per session (from the session's
//!   `next_command_seq`) and wakes the session's long poll. The deliveries
//!   (S4) call it.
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
//! - [`record_ack`] stores what became of a command. A command that
//!   reaches a terminal state (accepted, turn_started, refused, failed) has
//!   its `body` cleared: message text does not stay in the main database
//!   (it lives in its source: the Thread, the inbox, the heartbeat).
//! - [`sweep`] deletes terminal rows older than [`RETENTION_MS`] (and dead
//!   sessions with nothing left), daily.
//! - [`sent_unacked`] is the "sent, never acknowledged" list: those are
//!   never sent twice; the Thread gets a notice instead.

use std::fmt;

use k5_agent_link::{AckResult, Command, DeliverySource, DeliveryState, Numbered};
use rusqlite::{params, Connection, OptionalExtension};

use super::sessions::{self, PaneState};

/// Terminal rows are deleted after 30 days.
pub const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// A state after which nothing more happens to the command, and its body
/// is cleared.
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
    /// The database refused.
    Db(rusqlite::Error),
}

impl fmt::Display for EnqueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnqueueError::NoSession => f.write_str("no pane session"),
            EnqueueError::Dead => f.write_str("the pane session is dead"),
            EnqueueError::TooLarge => f.write_str("the message is over the link's limit"),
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

/// Queue `command` for `session_id`; returns its number. Does not wake
/// the poll ([`enqueue`] does).
pub fn enqueue_in(conn: &Connection, session_id: &str, command: &Command, now: i64) -> Result<u64, EnqueueError> {
    let body = serde_json::to_string(command).map_err(|e| EnqueueError::Db(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))?;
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
    let seq = row.next_command_seq;
    tx.execute(
        "UPDATE pane_sessions SET next_command_seq = ?2, updated_at = ?3 WHERE session_id = ?1",
        params![session_id, (seq + 1) as i64, now],
    )?;
    tx.execute(
        "INSERT INTO pane_commands (session_id, seq, kind, delivery_id, source, body, state, queued_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', ?7)",
        params![session_id, seq as i64, kind_of(command), delivery_id, source, body, now],
    )?;
    tx.commit()?;
    Ok(seq)
}

/// Queue `command` for `session_id` on the main database and wake the
/// session's long poll. Returns the command's number.
pub fn enqueue(session_id: &str, command: &Command) -> Result<u64, EnqueueError> {
    let seq = {
        let db = crate::db::shared();
        let conn = db.lock();
        enqueue_in(&conn, session_id, command, super::now_ms())?
    };
    super::notify::wake(session_id);
    Ok(seq)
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
    for (seq, queued_at, body) in rows {
        let Some(command) = body.as_deref().and_then(|b| serde_json::from_str::<Command>(b).ok()) else {
            // Unreadable or missing body: it can never be served. Fail it
            // so it is not retried forever (ids only in the reason).
            tx.execute(
                "UPDATE pane_commands SET state = 'failed', state_reason = 'unreadable command row', body = NULL
                 WHERE session_id = ?1 AND seq = ?2",
                params![session_id, seq],
            )?;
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
    Ok(out)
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

/// What [`record_ack`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckRecorded {
    /// The ack is stored; `state` is the command's new state.
    Recorded { kind: String, delivery_id: Option<String>, state: DeliveryState },
    /// The command was already in a terminal state; nothing changed.
    Repeated,
    /// No command with this number on this session.
    Unknown,
    /// The command was never sent: the pane cannot have it.
    NotSent,
}

fn result_parts(result: &AckResult) -> (Option<String>, Option<String>, Option<&str>) {
    match result {
        AckResult::Accepted { turn_id } => (None, None, turn_id.as_deref()),
        AckResult::WaitingInTurn => (None, None, None),
        AckResult::Refused { reason, error_kind } | AckResult::Failed { reason, error_kind } => (
            Some(stored_reason(reason)),
            error_kind.as_ref().and_then(|k| serde_json::to_value(k).ok()).and_then(|v| v.as_str().map(str::to_owned)),
            None,
        ),
    }
}

/// Store the pane's ack for command `seq`.
pub fn record_ack(conn: &Connection, session_id: &str, seq: u64, result: &AckResult, now: i64) -> rusqlite::Result<AckRecorded> {
    let tx = conn.unchecked_transaction()?;
    let row: Option<(String, Option<String>, String, Option<i64>)> = tx
        .query_row(
            "SELECT kind, delivery_id, state, sent_at FROM pane_commands WHERE session_id = ?1 AND seq = ?2",
            params![session_id, seq as i64],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((kind, delivery_id, state, sent_at)) = row else {
        return Ok(AckRecorded::Unknown);
    };
    if sent_at.is_none() {
        return Ok(AckRecorded::NotSent);
    }
    if state.parse::<DeliveryState>().is_ok_and(is_terminal) {
        return Ok(AckRecorded::Repeated);
    }
    let new_state = result.delivery_state();
    let (reason, error_kind, turn_id) = result_parts(result);
    tx.execute(
        &format!(
            "UPDATE pane_commands SET state = ?3, state_reason = ?4, error_kind = ?5,
               turn_id = COALESCE(?6, turn_id), acked_at = ?7,
               body = CASE WHEN ?3 IN {TERMINAL_SQL} THEN NULL ELSE body END
             WHERE session_id = ?1 AND seq = ?2"
        ),
        params![session_id, seq as i64, new_state.as_str(), reason, error_kind, turn_id, now],
    )?;
    tx.commit()?;
    Ok(AckRecorded::Recorded { kind, delivery_id, state: new_state })
}

/// Set a command's state from the daemon side (S4: `starting` while the
/// agent starts, `failed` when the pane died, `turn_started` from the
/// event). A terminal state clears the body. False when there is no such
/// command.
pub fn set_state(
    conn: &Connection,
    session_id: &str,
    seq: u64,
    state: DeliveryState,
    reason: Option<&str>,
) -> rusqlite::Result<bool> {
    let n = conn.execute(
        &format!(
            "UPDATE pane_commands SET state = ?3, state_reason = COALESCE(?4, state_reason),
               body = CASE WHEN ?3 IN {TERMINAL_SQL} THEN NULL ELSE body END
             WHERE session_id = ?1 AND seq = ?2"
        ),
        params![session_id, seq as i64, state.as_str(), reason],
    )?;
    Ok(n == 1)
}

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
    /// The body is still stored (false once terminal).
    pub has_body: bool,
}

const STATE_COLUMNS: &str = "session_id, seq, kind, delivery_id, source, state, state_reason, error_kind, \
     turn_id, queued_at, sent_at, acked_at, body IS NOT NULL, sent_run_id";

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
    })
}

/// The newest command carrying `delivery_id`.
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

/// End the session's open commands: `failed`, reason and error kind
/// [`PROCESS_EXITED`], body cleared. Runs in the caller's transaction.
/// Returns how many it ended.
pub fn fail_open(conn: &Connection, session_id: &str, which: OpenRows) -> rusqlite::Result<usize> {
    let only_sent = matches!(which, OpenRows::SentUnacked);
    conn.execute(
        &format!(
            "UPDATE pane_commands SET state = 'failed', state_reason = ?2, error_kind = ?2, body = NULL
             WHERE session_id = ?1 AND state NOT IN {TERMINAL_SQL}
               AND (?3 = 0 OR (sent_at IS NOT NULL AND acked_at IS NULL))"
        ),
        params![session_id, PROCESS_EXITED, only_sent as i64],
    )
}

/// An open command's body is cleared by the sweep after this long, as a
/// backstop: a command a day old is not going to be served.
pub const OPEN_BODY_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;

/// The daily sweep: clear any terminal row's body that is still there, and
/// any open row's body older than a day ([`OPEN_BODY_MAX_AGE_MS`]), delete
/// terminal rows (and any row of a dead or forgotten session) whose
/// last change is older than [`RETENTION_MS`], and delete dead sessions as
/// old with no command left. Returns the rows
/// deleted.
pub fn sweep(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    let cutoff = now - RETENTION_MS;
    conn.execute(&format!("UPDATE pane_commands SET body = NULL WHERE state IN {TERMINAL_SQL} AND body IS NOT NULL"), [])?;
    conn.execute(
        "UPDATE pane_commands SET body = NULL WHERE body IS NOT NULL AND queued_at < ?1",
        params![now - OPEN_BODY_MAX_AGE_MS],
    )?;
    let commands = conn.execute(
        &format!(
            "DELETE FROM pane_commands
             WHERE COALESCE(acked_at, sent_at, queued_at) < ?1
               AND (state IN {TERMINAL_SQL}
                    OR NOT EXISTS (SELECT 1 FROM pane_sessions s
                                   WHERE s.session_id = pane_commands.session_id AND s.state != 'dead'))"
        ),
        params![cutoff],
    )?;
    let sessions = conn.execute(
        "DELETE FROM pane_sessions WHERE state = 'dead' AND updated_at < ?1
           AND NOT EXISTS (SELECT 1 FROM pane_commands c WHERE c.session_id = pane_sessions.session_id)",
        params![cutoff],
    )?;
    Ok(commands + sessions)
}
