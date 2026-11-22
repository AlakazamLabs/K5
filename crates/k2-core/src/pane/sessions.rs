//! `pane_sessions`: one row per pane session (migration 0340).
//!
//! The row is the pane-session flag (a row that is not `dead`), the link's
//! credential and the reaper's stored state (§6.3a: the reaper reads this
//! row, not the activity row).
//!
//! # The credential (PRD §3.3)
//!
//! 1. At spawn, the choke point calls [`mint_claim`] and puts the claim in the pane's
//!    environment (`K2_PANE_CLAIM`). Only the claim's hash is stored.
//! 2. The choke point records the PTY child with [`record_pty_child`] (its pid from
//!    `DaemonPtySession::child_pid()`, its start time read here, straight
//!    after spawn, while the pid cannot have been recycled) and the
//!    LaunchSpec with [`set_launch_spec`].
//! 3. The pane's first hello carries the claim and a secret it generated.
//!    [`redeem`] binds the secret's hash and voids the claim in one
//!    transaction. A retried hello with the same secret succeeds; a
//!    different secret fails the session (`dead`, `claim_spent`).
//! 4. Every later request presents the secret; [`PaneSession::secret_matches`]
//!    compares hashes in constant time.
//! 5. The claim is voided when the PTY exits or the session dies
//!    ([`mark_dead`]).
//!
//! Hashes are SHA-256 over a domain tag and the value: the claim and the
//! secret are each 32 random bytes, so a plain hash is enough (as the
//! Connect session store does).

use std::fmt;

use k5_agent_link::{LaunchSpec, PaneRunId};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::agent_hooks::owner::{ProcKey, ProcessTable};

/// Where a pane session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaneState {
    /// Spawned; the pane has not said hello yet.
    Starting,
    /// The pane said hello and polls for commands.
    Live,
    /// The vendor's own app runs in the PTY ("open the raw CLI here").
    /// No poll clock: dead only when the PTY exits.
    Raw,
    /// Over: the PTY exited, the pane stopped polling, or the credential
    /// was misused. The claim is void.
    Dead,
}

impl PaneState {
    /// The stored string.
    pub fn as_str(self) -> &'static str {
        match self {
            PaneState::Starting => "starting",
            PaneState::Live => "live",
            PaneState::Raw => "raw",
            PaneState::Dead => "dead",
        }
    }

    /// The state a stored string names.
    pub fn parse(s: &str) -> Option<PaneState> {
        Some(match s {
            "starting" => PaneState::Starting,
            "live" => PaneState::Live,
            "raw" => PaneState::Raw,
            "dead" => PaneState::Dead,
            _ => return None,
        })
    }
}

/// Why a session died (`state_reason`).
pub mod reason {
    /// The PTY child exited.
    pub const PTY_EXITED: &str = "pty_exited";
    /// No poll for `PANE_DEAD_AFTER_SECS` (or no poll within the grace
    /// after a daemon start).
    pub const NO_POLL: &str = "no_poll";
    /// A hello presented a different secret than the one bound.
    pub const CLAIM_SPENT: &str = "claim_spent";
    /// The pane asked to stop.
    pub const STOPPED: &str = "stopped";
    /// The spawn failed (S8 said so), or a session never recorded its PTY
    /// child within the boot grace.
    pub const SPAWN_FAILED: &str = "spawn_failed";
}

/// The single-use claim the spawn puts in the pane's environment. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Claim(String);

impl Claim {
    /// The value for `K2_PANE_CLAIM`.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Claim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Claim(<redacted>)")
    }
}

/// One `pane_sessions` row. `Debug` leaves the hashes out.
#[derive(Clone, PartialEq, Eq)]
pub struct PaneSession {
    pub session_id: String,
    pub harness: Option<String>,
    pub pane_run_id: Option<String>,
    pub contract_version: Option<u32>,
    /// The LaunchSpec JSON as stored ([`PaneSession::launch_spec`] parses it).
    pub launch_spec_json: Option<String>,
    claim_hash: Option<String>,
    secret_hash: Option<String>,
    pub claim_voided_at: Option<i64>,
    /// The PTY child recorded at spawn.
    pub pty: Option<ProcKey>,
    pub state: PaneState,
    pub state_reason: Option<String>,
    pub last_event_seq: u64,
    pub next_command_seq: u64,
    pub last_event_at_ms: Option<i64>,
    pub last_poll_at_ms: Option<i64>,
    pub turn_in_flight: Option<String>,
    pub stuck_noted_turn: Option<String>,
    /// The vendor's own session id, from the pane's `session` event.
    pub vendor_session_id: Option<String>,
    /// When the first `session` event arrived: the agent is ready (the end
    /// of the `starting` delivery state).
    pub agent_ready_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl fmt::Debug for PaneSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneSession")
            .field("session_id", &self.session_id)
            .field("harness", &self.harness)
            .field("pane_run_id", &self.pane_run_id)
            .field("state", &self.state)
            .field("state_reason", &self.state_reason)
            .field("claim_live", &self.claim_live())
            .field("secret_bound", &self.secret_bound())
            .field("pty", &self.pty)
            .field("last_event_seq", &self.last_event_seq)
            .field("next_command_seq", &self.next_command_seq)
            .field("turn_in_flight", &self.turn_in_flight)
            .field("agent_ready_at", &self.agent_ready_at)
            .finish_non_exhaustive()
    }
}

impl PaneSession {
    /// The stored LaunchSpec: `None` when the spawn has not written one yet, an
    /// error when what it wrote does not parse (a daemon fault, never
    /// something to wait out).
    pub fn launch_spec(&self) -> Option<Result<LaunchSpec, serde_json::Error>> {
        self.launch_spec_json.as_deref().map(serde_json::from_str)
    }

    /// A secret has been bound by a first hello.
    pub fn secret_bound(&self) -> bool {
        self.secret_hash.is_some()
    }

    /// The claim can still be redeemed.
    pub fn claim_live(&self) -> bool {
        self.claim_hash.is_some() && self.claim_voided_at.is_none() && self.state != PaneState::Dead
    }

    /// `presented` is the bound secret. Constant time; false when none is
    /// bound.
    pub fn secret_matches(&self, presented: &str) -> bool {
        match self.secret_hash.as_deref() {
            Some(bound) => hashes_equal(&hash_secret(presented), bound),
            None => false,
        }
    }

    /// `run_id` is the current pane run (the last one to say hello).
    pub fn is_current_run(&self, run_id: &PaneRunId) -> bool {
        self.pane_run_id.as_deref() == Some(run_id.as_str())
    }
}

fn hash_tagged(tag: &str, value: &str) -> String {
    let mut h = Sha256::new();
    h.update(tag.as_bytes());
    h.update([0u8]);
    h.update(value.as_bytes());
    super::hex(&h.finalize())
}

fn hash_claim(claim: &str) -> String {
    hash_tagged("k5-pane-claim", claim)
}

fn hash_secret(secret: &str) -> String {
    hash_tagged("k5-pane-secret", secret)
}

fn hashes_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// A link secret has the contract's shape: 32 bytes as 64 hex characters.
pub fn secret_well_formed(secret: &str) -> bool {
    secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit())
}

const COLUMNS: &str = "session_id, harness, pane_run_id, contract_version, launch_spec, claim_hash, \
     secret_hash, claim_voided_at, pty_pid, pty_start_time, state, state_reason, last_event_seq, \
     next_command_seq, last_event_at_ms, last_poll_at_ms, turn_in_flight, stuck_noted_turn, \
     created_at, updated_at, vendor_session_id, agent_ready_at";

fn row_of(r: &rusqlite::Row<'_>) -> rusqlite::Result<PaneSession> {
    let state: String = r.get(10)?;
    let pty_pid: Option<i64> = r.get(8)?;
    let pty_start: Option<i64> = r.get(9)?;
    Ok(PaneSession {
        session_id: r.get(0)?,
        harness: r.get(1)?,
        pane_run_id: r.get(2)?,
        contract_version: r.get::<_, Option<i64>>(3)?.map(|v| v as u32),
        launch_spec_json: r.get(4)?,
        claim_hash: r.get(5)?,
        secret_hash: r.get(6)?,
        claim_voided_at: r.get(7)?,
        pty: match (pty_pid, pty_start) {
            (Some(pid), Some(start)) => Some(ProcKey { pid: pid as i32, start_time: start as u64 }),
            _ => None,
        },
        // The CHECK keeps the column to the four values; an unknown one
        // reads as dead, so nothing is served on it.
        state: PaneState::parse(&state).unwrap_or(PaneState::Dead),
        state_reason: r.get(11)?,
        last_event_seq: r.get::<_, i64>(12)?.max(0) as u64,
        next_command_seq: r.get::<_, i64>(13)?.max(1) as u64,
        last_event_at_ms: r.get(14)?,
        last_poll_at_ms: r.get(15)?,
        turn_in_flight: r.get(16)?,
        stuck_noted_turn: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
        vendor_session_id: r.get(20)?,
        agent_ready_at: r.get(21)?,
    })
}

/// One session's row.
pub fn get(conn: &Connection, session_id: &str) -> rusqlite::Result<Option<PaneSession>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM pane_sessions WHERE session_id = ?1"),
        params![session_id],
        row_of,
    )
    .optional()
}

/// Every session that is not dead (the pane-death watchdog).
pub fn not_dead(conn: &Connection) -> rusqlite::Result<Vec<PaneSession>> {
    // `IN`, not `!= 'dead'`, so the state index serves it.
    let mut stmt =
        conn.prepare(&format!("SELECT {COLUMNS} FROM pane_sessions WHERE state IN ('starting', 'live', 'raw')"))?;
    let rows = stmt.query_map([], row_of)?;
    rows.collect()
}

/// Mint a claim for `session_id` and store its hash: a new row in state
/// `starting`, or, for a session id already known, a fresh claim with
/// every credential, the PTY child, the LaunchSpec and the last pane's turn
/// cleared (a pane that died mid-turn never sent `turn_ended`). The event
/// numbers, the vendor session id (for resume) and the queued commands'
/// numbers are kept. A command the last pane was sent and never acked is
/// failed (`process_exited`) and its body cleared: the new pane never gets
/// it.
pub fn mint_claim_in(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<Claim> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(format!("no randomness for the claim: {e}").into()))?;
    let claim = Claim(super::hex(&bytes));
    let tx = conn.unchecked_transaction()?;
    super::commands::fail_open(&tx, session_id, super::commands::OpenRows::SentUnacked)?;
    tx.execute(
        "INSERT INTO pane_sessions (session_id, claim_hash, state, created_at, updated_at)
         VALUES (?1, ?2, 'starting', ?3, ?3)
         ON CONFLICT(session_id) DO UPDATE SET
           claim_hash = excluded.claim_hash, secret_hash = NULL, claim_voided_at = NULL,
           pane_run_id = NULL, contract_version = NULL, pty_pid = NULL, pty_start_time = NULL,
           launch_spec = NULL, turn_in_flight = NULL, stuck_noted_turn = NULL,
           agent_ready_at = NULL, last_poll_at_ms = NULL,
           state = 'starting', state_reason = NULL, updated_at = excluded.updated_at",
        params![session_id, hash_claim(claim.as_str()), now],
    )?;
    tx.commit()?;
    pty_cache::clear(session_id);
    Ok(claim)
}

/// The name the daemon writes the claim under in the pane's environment:
/// this brand's name from `k2_client::env_names::PANE_CLAIM` (K2 sets the
/// `K2_` names for a child). The pane reads and removes every name in
/// that entry.
pub fn claim_env_name() -> &'static str {
    k2_client::env_names::PANE_CLAIM
        .iter()
        .copied()
        .find(|n| n.starts_with("K2_"))
        .expect("the registry entry has a K2_ name")
}

/// [`mint_claim_in`] on the main database. The choke point calls it at spawn and puts
/// the claim in the pane's environment as [`claim_env_name`]
/// (`K2_PANE_CLAIM`).
pub fn mint_claim(session_id: &str) -> rusqlite::Result<Claim> {
    let db = crate::db::shared();
    let conn = db.lock();
    mint_claim_in(&conn, session_id, super::now_ms())
}

/// Store the LaunchSpec hello hands the pane (and its harness). False when
/// the session has no row.
pub fn set_launch_spec_in(conn: &Connection, session_id: &str, spec: &LaunchSpec, now: i64) -> rusqlite::Result<bool> {
    let json = serde_json::to_string(spec).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let n = conn.execute(
        "UPDATE pane_sessions SET launch_spec = ?2, harness = ?3, updated_at = ?4 WHERE session_id = ?1",
        params![session_id, json, spec.harness, now],
    )?;
    Ok(n == 1)
}

/// [`set_launch_spec_in`] on the main database (S8, at spawn).
pub fn set_launch_spec(session_id: &str, spec: &LaunchSpec) -> rusqlite::Result<bool> {
    let db = crate::db::shared();
    let conn = db.lock();
    set_launch_spec_in(&conn, session_id, spec, super::now_ms())
}

/// Record the PTY child the peer check matches. False when the session
/// has no row.
pub fn record_pty_in(conn: &Connection, session_id: &str, pty: ProcKey, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET pty_pid = ?2, pty_start_time = ?3, updated_at = ?4 WHERE session_id = ?1",
        params![session_id, pty.pid as i64, pty.start_time as i64, now],
    )?;
    if n == 1 {
        pty_cache::set(session_id, pty);
    }
    Ok(n == 1)
}

/// The recorded PTY child of each pane session that has one, in memory, so
/// the peer check runs before any database access or blocking thread: a
/// process that is not the pane, retrying, costs only this lookup and a
/// process-table read, so it can't load the store. Filled when the child is
/// recorded and, at daemon start, from the store ([`load_pty_cache`]);
/// cleared when the session dies or its claim is re-minted. A session not
/// here is answered as one with no child recorded.
pub mod pty_cache {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use crate::agent_hooks::owner::ProcKey;

    fn map() -> &'static Mutex<HashMap<String, ProcKey>> {
        static MAP: OnceLock<Mutex<HashMap<String, ProcKey>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// The session's recorded PTY child, when one is recorded.
    pub fn get(session_id: &str) -> Option<ProcKey> {
        map().lock().unwrap_or_else(|e| e.into_inner()).get(session_id).copied()
    }

    pub(crate) fn set(session_id: &str, key: ProcKey) {
        map().lock().unwrap_or_else(|e| e.into_inner()).insert(session_id.to_owned(), key);
    }

    pub(crate) fn clear(session_id: &str) {
        map().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    }
}

/// Daemon start: the recorded PTY child of every session that is not dead,
/// into [`pty_cache`] (panes outlive a daemon restart). Returns how many.
pub fn load_pty_cache(conn: &Connection) -> rusqlite::Result<usize> {
    let rows = not_dead(conn)?;
    let mut n = 0;
    for row in rows {
        if let Some(key) = row.pty {
            pty_cache::set(&row.session_id, key);
            n += 1;
        }
    }
    Ok(n)
}

/// Why the PTY child could not be recorded.
#[derive(Debug)]
pub enum RecordPtyError {
    /// The pid is not alive (or the OS can't say): nothing to record.
    NotRunning(i32),
    /// The session has no row (no claim was minted).
    NoSession,
    /// The database refused.
    Db(rusqlite::Error),
}

impl fmt::Display for RecordPtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordPtyError::NotRunning(pid) => write!(f, "pid {pid} is not running"),
            RecordPtyError::NoSession => f.write_str("no pane session"),
            RecordPtyError::Db(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for RecordPtyError {}

/// Read `pid`'s start time from `table` and record the pair.
pub fn record_pty_child_in(
    conn: &Connection,
    table: &dyn ProcessTable,
    session_id: &str,
    pid: i32,
    now: i64,
) -> Result<ProcKey, RecordPtyError> {
    let info = table.info(pid).ok_or(RecordPtyError::NotRunning(pid))?;
    let key = ProcKey { pid, start_time: info.start_time };
    match record_pty_in(conn, session_id, key, now) {
        Ok(true) => Ok(key),
        Ok(false) => Err(RecordPtyError::NoSession),
        Err(e) => Err(RecordPtyError::Db(e)),
    }
}

/// The setter at spawn: `pid` is `DaemonPtySession::child_pid()`. Its
/// start time is read now, straight after spawn, while the pid cannot have
/// been recycled (its parent has not reaped it).
pub fn record_pty_child(session_id: &str, pid: i32) -> Result<ProcKey, RecordPtyError> {
    let db = crate::db::shared();
    let conn = db.lock();
    record_pty_child_in(&conn, &crate::proc_ancestry::LiveProcessTable, session_id, pid, super::now_ms())
}

/// What a hello's redemption did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redeemed {
    /// The secret is bound: `first` on the redemption that bound it, false
    /// on a retried hello (same secret) or a hello after a daemon restart.
    Bound { first: bool },
    /// Refused; nothing changed except as the variant says.
    Refused(RedeemRefusal),
}

/// Why a hello was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedeemRefusal {
    /// No pane session has this id.
    NoSession,
    /// The session is dead; its claim is void.
    Dead,
    /// No claim, a wrong claim, or a spent one, and no secret bound yet.
    BadClaim,
    /// The secret is not 64 hex characters.
    BadSecret,
    /// A secret is bound and this hello's is different. **The session was
    /// failed** (`dead`, `claim_spent`) in the same transaction.
    SecretMismatch,
}

/// What hello needs, read in the redemption's own transaction: a read
/// that fails after the commit can never lose `first = true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelloRedeemed {
    /// What the redemption did.
    pub redeemed: Redeemed,
    /// The highest event number handled for the session.
    pub last_stored_seq: u64,
    /// The cursor hello hands the pane ([`super::commands::poll_cursor`]).
    pub next_command_seq: u64,
}

/// [`redeem`], plus what hello's reply needs, all in one transaction.
#[allow(clippy::too_many_arguments)]
pub fn redeem_hello(
    conn: &Connection,
    session_id: &str,
    claim: Option<&str>,
    secret: &str,
    run_id: &PaneRunId,
    contract_version: u32,
    now: i64,
) -> rusqlite::Result<HelloRedeemed> {
    let tx = conn.unchecked_transaction()?;
    let redeemed = redeem_in(&tx, session_id, claim, secret, run_id, contract_version, now)?;
    let last_stored_seq = get(&tx, session_id)?.map_or(0, |r| r.last_event_seq);
    let next_command_seq = super::commands::poll_cursor(&tx, session_id)?;
    tx.commit()?;
    if redeemed == Redeemed::Refused(RedeemRefusal::SecretMismatch) {
        pty_cache::clear(session_id);
    }
    Ok(HelloRedeemed { redeemed, last_stored_seq, next_command_seq })
}

/// A hello on `session_id` with `claim` (on a pane process's first hello)
/// and `secret`: binds the secret and voids the claim, in one transaction,
/// or accepts a retry with the same secret. On success the session is
/// `live` (a `raw` session stays raw) and `run_id` is its current run.
pub fn redeem(
    conn: &Connection,
    session_id: &str,
    claim: Option<&str>,
    secret: &str,
    run_id: &PaneRunId,
    contract_version: u32,
    now: i64,
) -> rusqlite::Result<Redeemed> {
    let tx = conn.unchecked_transaction()?;
    let outcome = redeem_in(&tx, session_id, claim, secret, run_id, contract_version, now)?;
    tx.commit()?;
    if outcome == Redeemed::Refused(RedeemRefusal::SecretMismatch) {
        pty_cache::clear(session_id);
    }
    Ok(outcome)
}

/// [`redeem`]'s body, inside the caller's transaction.
fn redeem_in(
    tx: &Connection,
    session_id: &str,
    claim: Option<&str>,
    secret: &str,
    run_id: &PaneRunId,
    contract_version: u32,
    now: i64,
) -> rusqlite::Result<Redeemed> {
    if !secret_well_formed(secret) {
        return Ok(Redeemed::Refused(RedeemRefusal::BadSecret));
    }
    let Some(row) = get(tx, session_id)? else {
        return Ok(Redeemed::Refused(RedeemRefusal::NoSession));
    };
    if row.state == PaneState::Dead {
        return Ok(Redeemed::Refused(RedeemRefusal::Dead));
    }
    let outcome = if let Some(bound) = row.secret_hash.as_deref() {
        if hashes_equal(&hash_secret(secret), bound) {
            tx.execute(
                "UPDATE pane_sessions SET pane_run_id = ?2, contract_version = ?3,
                   state = CASE WHEN state = 'raw' THEN 'raw' ELSE 'live' END, updated_at = ?4
                 WHERE session_id = ?1",
                params![session_id, run_id.as_str(), contract_version as i64, now],
            )?;
            Redeemed::Bound { first: false }
        } else {
            tx.execute(
                "UPDATE pane_sessions SET state = 'dead', state_reason = ?2,
                   claim_voided_at = COALESCE(claim_voided_at, ?3),
                   turn_in_flight = NULL, stuck_noted_turn = NULL, updated_at = ?3
                 WHERE session_id = ?1",
                params![session_id, reason::CLAIM_SPENT, now],
            )?;
            super::commands::fail_open(tx, session_id, super::commands::OpenRows::All)?;
            Redeemed::Refused(RedeemRefusal::SecretMismatch)
        }
    } else {
        let claim_ok = row.claim_live()
            && match (claim, row.claim_hash.as_deref()) {
                (Some(c), Some(h)) => hashes_equal(&hash_claim(c), h),
                _ => false,
            };
        if claim_ok {
            tx.execute(
                "UPDATE pane_sessions SET secret_hash = ?2, claim_voided_at = ?3, pane_run_id = ?4,
                   contract_version = ?5, state = 'live', state_reason = NULL, updated_at = ?3
                 WHERE session_id = ?1",
                params![session_id, hash_secret(secret), now, run_id.as_str(), contract_version as i64],
            )?;
            Redeemed::Bound { first: true }
        } else {
            Redeemed::Refused(RedeemRefusal::BadClaim)
        }
    };
    Ok(outcome)
}

/// Mark the session dead, void its claim, end its turn (a dead pane sends
/// no `turn_ended`; the reaper must not see a turn in flight), and fail
/// every command still open (`process_exited`, body cleared: no body
/// outlives the session), in one transaction. True when it was not
/// dead already (so the caller reports the death once).
pub fn mark_dead(conn: &Connection, session_id: &str, why: &str, now: i64) -> rusqlite::Result<bool> {
    mark_dead_where(conn, session_id, None, why, now)
}

/// [`mark_dead`], but only while the session's recorded PTY child is still
/// `child`: a late exit of an old child never kills a session that was
/// re-minted (its PTY cleared, or another child recorded) since. Session ids
/// are reused (forced session ids on resume paths; a re-mint).
pub fn mark_dead_if_child(
    conn: &Connection,
    session_id: &str,
    child: Option<ProcKey>,
    why: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    mark_dead_where(conn, session_id, Some(child), why, now)
}

fn mark_dead_where(
    conn: &Connection,
    session_id: &str,
    child: Option<Option<ProcKey>>,
    why: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let (check, pid, start): (i64, Option<i64>, Option<i64>) = match child {
        None => (0, None, None),
        Some(None) => (1, None, None),
        Some(Some(k)) => (1, Some(k.pid as i64), Some(k.start_time as i64)),
    };
    let n = tx.execute(
        "UPDATE pane_sessions SET state = 'dead', state_reason = ?2,
           claim_voided_at = COALESCE(claim_voided_at, ?3),
           turn_in_flight = NULL, stuck_noted_turn = NULL, updated_at = ?3
         WHERE session_id = ?1 AND state != 'dead'
           AND (?4 = 0 OR (pty_pid IS ?5 AND pty_start_time IS ?6))",
        params![session_id, why, now, check, pid, start],
    )?;
    if n == 1 {
        super::commands::fail_open(&tx, session_id, super::commands::OpenRows::All)?;
    }
    tx.commit()?;
    if n == 1 {
        pty_cache::clear(session_id);
    }
    Ok(n == 1)
}

/// The spawn failed: the session is dead (`spawn_failed`). The choke point
/// calls this when it cannot start the pane, so the row is not left
/// `starting`.
pub fn mark_spawn_failed(session_id: &str) -> rusqlite::Result<bool> {
    let db = crate::db::shared();
    let conn = db.lock();
    mark_dead(&conn, session_id, reason::SPAWN_FAILED, super::now_ms())
}

/// Sessions `starting` or `raw` with no PTY child recorded whose last change
/// is before `older_than` (Unix ms): their spawn never finished.
pub fn unspawned_before(conn: &Connection, older_than: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT session_id FROM pane_sessions
         WHERE state IN ('starting', 'raw') AND pty_pid IS NULL AND updated_at < ?1",
    )?;
    let rows = stmt.query_map(params![older_than], |r| r.get(0))?;
    rows.collect()
}

/// Void the claim (it can't be redeemed). Idempotent.
pub fn void_claim(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pane_sessions SET claim_voided_at = COALESCE(claim_voided_at, ?2), updated_at = ?2
         WHERE session_id = ?1",
        params![session_id, now],
    )?;
    Ok(())
}

/// Move a session that is not dead between `live` and `raw` (the pane's
/// `raw_open` and `raw_closed` events). False when it is dead or unknown.
pub fn set_raw(conn: &Connection, session_id: &str, raw: bool, now: i64) -> rusqlite::Result<bool> {
    let to = if raw { PaneState::Raw } else { PaneState::Live };
    let n = conn.execute(
        "UPDATE pane_sessions SET state = ?2, updated_at = ?3 WHERE session_id = ?1 AND state IN ('live', 'raw')",
        params![session_id, to.as_str(), now],
    )?;
    Ok(n == 1)
}

/// What a turn event did to `turn_in_flight`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnChange {
    /// No turn event in the batch.
    Keep,
    /// A turn started (its id).
    Started(String),
    /// The turn ended.
    Ended,
}

/// Record what an events batch handled: the highest number (stored or
/// rejected; gaps are legal), the newest event time (the events' own
/// `at_ms`, never later than `now`: a pane's clock that runs ahead must not
/// pin the reaper's silence window), and the turn in flight.
pub fn note_events(
    conn: &Connection,
    session_id: &str,
    through_seq: u64,
    last_at_ms: Option<i64>,
    turn: &TurnChange,
    now: i64,
) -> rusqlite::Result<()> {
    let (set_turn, turn_id): (i64, Option<&str>) = match turn {
        TurnChange::Keep => (0, None),
        TurnChange::Started(id) => (1, Some(id.as_str())),
        TurnChange::Ended => (1, None),
    };
    conn.execute(
        "UPDATE pane_sessions SET
           last_event_seq = MAX(last_event_seq, ?2),
           last_event_at_ms = CASE WHEN ?3 IS NULL THEN last_event_at_ms
                                   ELSE MAX(COALESCE(last_event_at_ms, 0), MIN(?3, ?6)) END,
           turn_in_flight = CASE WHEN ?4 = 1 THEN ?5 ELSE turn_in_flight END,
           updated_at = ?6
         WHERE session_id = ?1",
        params![session_id, through_seq as i64, last_at_ms, set_turn, turn_id, now],
    )?;
    Ok(())
}

/// Record a poll's time.
pub fn note_poll(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pane_sessions SET last_poll_at_ms = ?2, updated_at = ?2 WHERE session_id = ?1",
        params![session_id, now],
    )?;
    Ok(())
}

/// The pane's `session` event: the vendor session id (when it named one)
/// and, the first time, the moment the agent became ready.
pub fn note_session_event(conn: &Connection, session_id: &str, vendor_session_id: Option<&str>, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pane_sessions SET vendor_session_id = COALESCE(?2, vendor_session_id),
           agent_ready_at = COALESCE(agent_ready_at, ?3), updated_at = ?3
         WHERE session_id = ?1",
        params![session_id, vendor_session_id, now],
    )?;
    Ok(())
}
