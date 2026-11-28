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
    /// No poll for `PANE_DEAD_AFTER_SECS` while the PTY child is alive:
    /// the link is quiet, the agent may well be working (a long tool call,
    /// a sleeping machine, a busy daemon). Nothing is failed or voided; the
    /// pane's next authenticated call makes it live again (PRD §9).
    Stalled,
    /// The vendor's own app runs in the PTY ("open the raw CLI here").
    /// No poll clock: dead only when the PTY exits.
    Raw,
    /// Over: the PTY exited, or the session was ended on purpose
    /// (`end_session`: a stop, a dismiss, a misused credential, a spawn
    /// that failed). The claim is void.
    Dead,
}

impl PaneState {
    /// The stored string.
    pub fn as_str(self) -> &'static str {
        match self {
            PaneState::Starting => "starting",
            PaneState::Live => "live",
            PaneState::Stalled => "stalled",
            PaneState::Raw => "raw",
            PaneState::Dead => "dead",
        }
    }

    /// The state a stored string names.
    pub fn parse(s: &str) -> Option<PaneState> {
        Some(match s {
            "starting" => PaneState::Starting,
            "live" => PaneState::Live,
            "stalled" => PaneState::Stalled,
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
    /// No poll for `PANE_DEAD_AFTER_SECS` (or within the grace after a
    /// daemon start). That stalls a session and never ends it; the reason
    /// is kept for rows that hold it.
    pub const NO_POLL: &str = "no_poll";
    /// A hello presented a different secret than the one bound.
    pub const CLAIM_SPENT: &str = "claim_spent";
    /// The pane asked to stop.
    pub const STOPPED: &str = "stopped";
    /// The spawn failed (S8 said so), or a session never recorded its PTY
    /// child within the boot grace.
    pub const SPAWN_FAILED: &str = "spawn_failed";
    /// A person dismissed the session (the reaper's forced reap).
    pub const DISMISSED: &str = "dismissed";
    /// Not a death: the watchdog's word for a session it marked stalled.
    pub const STALLED: &str = "stalled";
    /// Not a death: a takeover the watchdog cancelled.
    pub const TAKEOVER_CANCELLED: &str = "takeover_cancelled";
    /// The pane's hello spoke a contract version older than its stored
    /// launch needs (contract 2: the identity brief): refused, never
    /// clamped, so no agent starts without its brief (S8b).
    pub const PANE_TOO_OLD: &str = "pane_too_old";
}

/// The single-use claim the spawn puts in the pane's environment. Never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Claim {
    value: String,
    takeover: bool,
}

impl Claim {
    /// The value for `K2_PANE_CLAIM`.
    pub fn as_str(&self) -> &str {
        &self.value
    }

    /// The mint was a takeover (a new run beside a live current one): a
    /// spawn that fails cancels this takeover and never ends the session.
    pub fn takeover(&self) -> bool {
        self.takeover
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
    /// The start of the silent spell the "possibly stuck" note was posted
    /// for (that spell's `last_event_at_ms`): one note per spell (§6.3a).
    pub stuck_noted_since: Option<i64>,
    /// The newest event that arrived with no turn in flight (§6.3a's
    /// events outside a turn), cleared when a turn starts.
    pub last_out_of_turn_at_ms: Option<i64>,
    /// When the session's last turn ended (the ceiling on the
    /// out-of-turn half: see [`pty_cache::Entry::working_at`]).
    pub turn_ended_at_ms: Option<i64>,
    /// The vendor's own session id, from the pane's `session` event.
    pub vendor_session_id: Option<String>,
    /// When the first `session` event arrived: the agent is ready (the end
    /// of the `starting` delivery state).
    pub agent_ready_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    next_claim_hash: Option<String>,
    next_secret_hash: Option<String>,
    /// A takeover pending: the new run's id, once it said hello.
    pub next_run_id: Option<String>,
    /// A takeover pending: the new run's PTY child, once recorded.
    pub next_pty: Option<ProcKey>,
    /// A takeover pending: the highest event number the new run has sent.
    pub next_last_event_seq: Option<u64>,
    prev_secret_hash: Option<String>,
    /// The run that was handed over from (answered 409 `stale_pane`).
    pub prev_run_id: Option<String>,
    /// That run's PTY child.
    pub prev_pty: Option<ProcKey>,
    /// The current run's PTY child exited while a takeover was pending.
    pub current_exited_at: Option<i64>,
    /// The highest event number any takeover was given (kept when one is
    /// cancelled or replaced), so the next takeover numbers past it and
    /// never reuses a number the sinks have already seen.
    pub takeover_seq_high: u64,
    /// When the pending takeover was minted (Unix ms): one that never
    /// records its PTY child within the boot grace is cancelled.
    pub next_minted_at: Option<i64>,
    /// A takeover pending: its own LaunchSpec JSON and harness, which become
    /// the session's only at the hand-over ([`promote_next`]).
    pub next_launch_spec_json: Option<String>,
    pub next_harness: Option<String>,
}

/// Which of a session's pane runs a caller is, by its PTY child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The current run: it is served commands.
    Current,
    /// A takeover pending: served no commands until its agent is ready.
    Next,
    /// A run that was handed over from: every call is 409 `stale_pane`.
    Previous,
}

/// Events from a run taking over are numbered from the current run's last
/// number plus this, so the two runs' numbers never meet (gaps are legal).
pub const TAKEOVER_SEQ_GAP: u64 = 1 << 32;

/// A hand-over that took place: ids only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandOver {
    pub old_run_id: Option<String>,
    pub old_pty: Option<ProcKey>,
    pub new_run_id: Option<String>,
    pub new_pty: Option<ProcKey>,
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
            .field("next_run_id", &self.next_run_id)
            .field("next_pty", &self.next_pty)
            .field("prev_run_id", &self.prev_run_id)
            .field("prev_pty", &self.prev_pty)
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

    /// The LaunchSpec hello hands the run with `role`: a run taking over gets
    /// its own, the one its spawn stored ([`store_launch_spec_in`]); one its
    /// spawn never stored (a takeover a test minted by hand) gets the
    /// session's.
    pub fn launch_spec_for(&self, role: Role) -> Option<Result<LaunchSpec, serde_json::Error>> {
        match (role, self.next_launch_spec_json.as_deref()) {
            (Role::Next, Some(json)) => Some(serde_json::from_str(json)),
            _ => self.launch_spec(),
        }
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

    /// A new pane run is taking over (minted while the current run lives).
    pub fn takeover_pending(&self) -> bool {
        self.next_claim_hash.is_some()
    }

    /// Which run `child` is: the current one, the one taking over, or the
    /// one handed over from. `None` for any other process.
    pub fn role_of(&self, child: ProcKey) -> Option<Role> {
        if self.pty == Some(child) {
            Some(Role::Current)
        } else if self.next_pty == Some(child) && (self.takeover_pending() || self.state == PaneState::Dead) {
            // A dead session keeps the child of a takeover that was pending
            // when it ended, so that pane too is told it ended (403).
            Some(Role::Next)
        } else if self.prev_pty == Some(child) {
            Some(Role::Previous)
        } else {
            None
        }
    }

    /// `presented` is the secret of the run with `role`. Constant time.
    pub fn secret_matches_for(&self, role: Role, presented: &str) -> bool {
        let bound = match role {
            Role::Current => self.secret_hash.as_deref(),
            Role::Next => self.next_secret_hash.as_deref(),
            Role::Previous => self.prev_secret_hash.as_deref(),
        };
        bound.is_some_and(|b| hashes_equal(&hash_secret(presented), b))
    }

    /// Every PTY child the session knows: current, taking over, handed
    /// over from.
    pub fn children(&self) -> Vec<ProcKey> {
        [self.pty, self.next_pty, self.prev_pty].into_iter().flatten().collect()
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
     next_command_seq, last_event_at_ms, last_poll_at_ms, turn_in_flight, stuck_noted_since, \
     created_at, updated_at, vendor_session_id, agent_ready_at, next_claim_hash, next_secret_hash, \
     next_run_id, next_pty_pid, next_pty_start_time, next_last_event_seq, prev_secret_hash, prev_run_id, \
     prev_pty_pid, prev_pty_start_time, current_exited_at, takeover_seq_high, next_minted_at, \
     next_launch_spec, next_harness, last_out_of_turn_at_ms, turn_ended_at_ms";

fn key_of(pid: Option<i64>, start: Option<i64>) -> Option<ProcKey> {
    match (pid, start) {
        (Some(pid), Some(start)) => Some(ProcKey { pid: pid as i32, start_time: start as u64 }),
        _ => None,
    }
}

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
        stuck_noted_since: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
        vendor_session_id: r.get(20)?,
        agent_ready_at: r.get(21)?,
        next_claim_hash: r.get(22)?,
        next_secret_hash: r.get(23)?,
        next_run_id: r.get(24)?,
        next_pty: key_of(r.get(25)?, r.get(26)?),
        next_last_event_seq: r.get::<_, Option<i64>>(27)?.map(|v| v.max(0) as u64),
        prev_secret_hash: r.get(28)?,
        prev_run_id: r.get(29)?,
        prev_pty: key_of(r.get(30)?, r.get(31)?),
        current_exited_at: r.get(32)?,
        takeover_seq_high: r.get::<_, i64>(33)?.max(0) as u64,
        next_minted_at: r.get(34)?,
        next_launch_spec_json: r.get(35)?,
        next_harness: r.get(36)?,
        last_out_of_turn_at_ms: r.get(37)?,
        turn_ended_at_ms: r.get(38)?,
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
        conn.prepare(&format!("SELECT {COLUMNS} FROM pane_sessions WHERE state IN ('starting', 'live', 'stalled', 'raw')"))?;
    let rows = stmt.query_map([], row_of)?;
    rows.collect()
}

/// Mint a claim for `session_id` and store its hash: a new row in state
/// `starting`, or, for a session id already known, a fresh claim with
/// every credential, the PTY child, the LaunchSpec and the last pane's turn
/// cleared. **While the current run is live** (live, stalled or raw, its
/// secret bound and its child recorded) the claim is a **takeover**
/// instead: it is stored as the next run's, and the current run stays
/// current until the new run's agent is ready ([`promote_next`]), so the
/// work never stops. Otherwise every credential is cleared (a pane that died mid-turn never sent `turn_ended`). The event
/// numbers, the vendor session id (for resume) and the queued commands'
/// numbers are kept. A command the last pane was sent and never acked is
/// failed (`process_exited`) and its body cleared: the new pane never gets
/// it.
pub fn mint_claim_in(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<Claim> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(format!("no randomness for the claim: {e}").into()))?;
    let mut claim = Claim { value: super::hex(&bytes), takeover: false };
    let tx = conn.unchecked_transaction()?;
    let row = get(&tx, session_id)?;
    let takeover = row.as_ref().is_some_and(|r| {
        matches!(r.state, PaneState::Live | PaneState::Stalled | PaneState::Raw)
            && r.secret_bound()
            && r.pty.is_some()
            && r.current_exited_at.is_none()
    });
    if takeover {
        claim.takeover = true;
        // The current run is live: the new spawn takes over only once its
        // agent is ready; until then nothing of the current run changes
        // (a takeover already pending is replaced).
        tx.execute(
            "UPDATE pane_sessions SET next_claim_hash = ?2, next_secret_hash = NULL, next_run_id = NULL,
               next_pty_pid = NULL, next_pty_start_time = NULL, takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)),
               next_last_event_seq = NULL, next_contract_version = NULL, next_minted_at = ?3, next_launch_spec = NULL, next_harness = NULL, updated_at = ?3
             WHERE session_id = ?1",
            params![session_id, hash_claim(claim.as_str()), now],
        )?;
        tx.commit()?;
        pty_cache::sync(conn, session_id);
        return Ok(claim);
    }
    super::commands::fail_open(&tx, session_id, super::commands::OpenRows::SentUnacked)?;
    tx.execute(
        "INSERT INTO pane_sessions (session_id, claim_hash, state, created_at, updated_at)
         VALUES (?1, ?2, 'starting', ?3, ?3)
         ON CONFLICT(session_id) DO UPDATE SET
           claim_hash = excluded.claim_hash, secret_hash = NULL, claim_voided_at = NULL,
           pane_run_id = NULL, contract_version = NULL, pty_pid = NULL, pty_start_time = NULL,
           launch_spec = NULL, turn_in_flight = NULL, stuck_noted_since = NULL, last_out_of_turn_at_ms = NULL,
           turn_ended_at_ms = NULL, agent_ready_at = NULL, last_poll_at_ms = NULL,
           next_claim_hash = NULL, next_secret_hash = NULL, next_run_id = NULL, next_pty_pid = NULL,
           next_pty_start_time = NULL, takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)),
           next_last_event_seq = NULL, next_contract_version = NULL, next_minted_at = NULL, next_launch_spec = NULL, next_harness = NULL, prev_secret_hash = NULL,
           prev_run_id = NULL, prev_pty_pid = NULL, prev_pty_start_time = NULL, current_exited_at = NULL,
           state = 'starting', state_reason = NULL, updated_at = excluded.updated_at",
        params![session_id, hash_claim(claim.as_str()), now],
    )?;
    tx.commit()?;
    pty_cache::reset(session_id);
    pty_cache::sync(conn, session_id);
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

/// Where [`store_launch_spec_in`] put a spawn's LaunchSpec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecStored {
    /// The session's own: the claim is the current one.
    Current,
    /// The pending takeover's (`next_launch_spec`): the current run's stays
    /// as it was until the hand-over.
    Next,
    /// The claim is neither (a takeover cancelled or replaced, or a claim
    /// re-minted since): nothing was written, and the spawn stops.
    Superseded,
    /// The session has no row.
    NoSession,
}

/// Store the LaunchSpec (and its harness) hello hands the run that `claim`
/// was minted for (S8, at spawn, before anything starts): the pending
/// takeover's slot while `claim` is the pending one, else the session's own
/// while `claim` is the current one. A slow spawn whose claim was superseded
/// never overwrites another run's.
pub fn store_launch_spec_in(conn: &Connection, session_id: &str, claim: &str, spec: &LaunchSpec, now: i64) -> rusqlite::Result<SpecStored> {
    let json = serde_json::to_string(spec).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let h = hash_claim(claim);
    let n = conn.execute(
        "UPDATE pane_sessions SET
           next_launch_spec = CASE WHEN next_claim_hash IS ?5 THEN ?2 ELSE next_launch_spec END,
           next_harness = CASE WHEN next_claim_hash IS ?5 THEN ?3 ELSE next_harness END,
           launch_spec = CASE WHEN next_claim_hash IS ?5 THEN launch_spec ELSE ?2 END,
           harness = CASE WHEN next_claim_hash IS ?5 THEN harness ELSE ?3 END,
           updated_at = ?4
         WHERE session_id = ?1 AND state != 'dead'
           AND (next_claim_hash IS ?5 OR (next_claim_hash IS NOT ?5 AND claim_hash IS ?5))",
        params![session_id, json, spec.harness, now, h],
    )?;
    if n == 1 {
        let next: Option<String> = conn.query_row("SELECT next_claim_hash FROM pane_sessions WHERE session_id = ?1", params![session_id], |r| r.get(0))?;
        return Ok(if next.as_deref() == Some(h.as_str()) { SpecStored::Next } else { SpecStored::Current });
    }
    Ok(if get(conn, session_id)?.is_some() { SpecStored::Superseded } else { SpecStored::NoSession })
}

/// [`store_launch_spec_in`] on the main database (S8, at spawn).
pub fn store_launch_spec(session_id: &str, claim: &str, spec: &LaunchSpec) -> rusqlite::Result<SpecStored> {
    let db = crate::db::shared();
    let conn = db.lock();
    store_launch_spec_in(&conn, session_id, claim, spec, super::now_ms())
}

/// Store a LaunchSpec whatever the claim: the pending takeover's slot while
/// one is pending, else the session's. False when the session has no row.
/// **Tests only**: every spawn stores through [`store_launch_spec_in`].
#[cfg(any(test, feature = "test-util"))]
pub fn set_launch_spec_in(conn: &Connection, session_id: &str, spec: &LaunchSpec, now: i64) -> rusqlite::Result<bool> {
    let json = serde_json::to_string(spec).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let n = conn.execute(
        "UPDATE pane_sessions SET
           next_launch_spec = CASE WHEN next_claim_hash IS NOT NULL THEN ?2 ELSE next_launch_spec END,
           next_harness = CASE WHEN next_claim_hash IS NOT NULL THEN ?3 ELSE next_harness END,
           launch_spec = CASE WHEN next_claim_hash IS NULL THEN ?2 ELSE launch_spec END,
           harness = CASE WHEN next_claim_hash IS NULL THEN ?3 ELSE harness END,
           updated_at = ?4
         WHERE session_id = ?1",
        params![session_id, json, spec.harness, now],
    )?;
    Ok(n == 1)
}

/// [`set_launch_spec_in`] on the main database. **Tests only.**
#[cfg(any(test, feature = "test-util"))]
pub fn set_launch_spec(session_id: &str, spec: &LaunchSpec) -> rusqlite::Result<bool> {
    let db = crate::db::shared();
    let conn = db.lock();
    set_launch_spec_in(&conn, session_id, spec, super::now_ms())
}

/// Record the PTY child the peer check matches, whatever claim it was
/// spawned for. False when the session has no row. **Tests only**: it is
/// blind to the claim, so a late record could overwrite a newer run's
/// child; every real spawn records through
/// [`record_pty_for_claim_in`].
#[cfg(any(test, feature = "test-util"))]
pub fn record_pty_in(conn: &Connection, session_id: &str, pty: ProcKey, now: i64) -> rusqlite::Result<bool> {
    // A takeover pending: this child is the new run's.
    let n = conn.execute(
        "UPDATE pane_sessions SET
           next_pty_pid = CASE WHEN next_claim_hash IS NOT NULL THEN ?2 ELSE next_pty_pid END,
           next_pty_start_time = CASE WHEN next_claim_hash IS NOT NULL THEN ?3 ELSE next_pty_start_time END,
           pty_pid = CASE WHEN next_claim_hash IS NULL THEN ?2 ELSE pty_pid END,
           pty_start_time = CASE WHEN next_claim_hash IS NULL THEN ?3 ELSE pty_start_time END,
           updated_at = ?4
         WHERE session_id = ?1",
        params![session_id, pty.pid as i64, pty.start_time as i64, now],
    )?;
    if n == 1 {
        pty_cache::sync(conn, session_id);
    }
    Ok(n == 1)
}

/// Record the PTY child of the spawn that minted `claim`. The child goes
/// into the slot that claim is for: the pending takeover's, while `claim`
/// is still the pending one and no other child is recorded for it; else the
/// current run's, while `claim` is the current one and no other child is
/// recorded there. Anything else, a takeover that was cancelled or replaced
/// meanwhile, or a claim re-minted since, is
/// [`RecordPtyError::Superseded`]: nothing changes, the session goes on,
/// and the caller stops the orphaned child. Recording the same child again
/// succeeds.
pub fn record_pty_for_claim_in(conn: &Connection, session_id: &str, claim: &str, pty: ProcKey, now: i64) -> Result<(), RecordPtyError> {
    let h = hash_claim(claim);
    let n = conn
        .execute(
            "UPDATE pane_sessions SET
               next_pty_pid = CASE WHEN next_claim_hash IS ?5 THEN ?2 ELSE next_pty_pid END,
               next_pty_start_time = CASE WHEN next_claim_hash IS ?5 THEN ?3 ELSE next_pty_start_time END,
               pty_pid = CASE WHEN next_claim_hash IS ?5 THEN pty_pid ELSE ?2 END,
               pty_start_time = CASE WHEN next_claim_hash IS ?5 THEN pty_start_time ELSE ?3 END,
               updated_at = ?4
             WHERE session_id = ?1 AND (
               (next_claim_hash IS ?5 AND (next_pty_pid IS NULL OR (next_pty_pid = ?2 AND next_pty_start_time = ?3)))
               OR (next_claim_hash IS NOT ?5 AND claim_hash IS ?5
                   AND (pty_pid IS NULL OR (pty_pid = ?2 AND pty_start_time = ?3))))",
            params![session_id, pty.pid as i64, pty.start_time as i64, now, h],
        )
        .map_err(RecordPtyError::Db)?;
    if n == 1 {
        pty_cache::sync(conn, session_id);
        return Ok(());
    }
    match get(conn, session_id).map_err(RecordPtyError::Db)? {
        Some(_) => Err(RecordPtyError::Superseded),
        None => Err(RecordPtyError::NoSession),
    }
}

/// Each pane session's state and PTY children, in memory, so the peer
/// check and the reaper read no store: a process that is not the pane,
/// retrying, costs only this lookup and a process-table read, so it can't
/// load the store; the reaper's pane check reads only this.
///
/// Every store call that changes a session's state or children brings its
/// entry up to date ([`pty_cache::sync`]). A child is kept after the
/// session dies, so a live pane on a dead session still passes the peer
/// check and is told it ended (403 `ended`), and is forgotten only when
/// the child itself is gone ([`pty_cache::forget_child`],
/// [`pty_cache::forget_gone`]) or the claim is re-minted. Loaded at daemon
/// start ([`load_pty_cache`]).
pub mod pty_cache {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use rusqlite::Connection;

    use super::{OutOfTurn, PaneState, RawFor};
    use crate::agent_hooks::owner::{ProcKey, ProcessTable};

    /// One session, as the peer check and the reaper see it.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Entry {
        /// The session's state (`None` before the first sync).
        pub state: Option<PaneState>,
        /// The current run's PTY child.
        pub current: Option<ProcKey>,
        /// A takeover pending: the new run's PTY child.
        pub next: Option<ProcKey>,
        /// The run handed over from.
        pub prev: Option<ProcKey>,
        /// While raw: what the vendor's app runs for.
        pub raw_for: Option<RawFor>,
        /// A turn is in flight (the row's `turn_in_flight`), for the reaper.
        pub turn_in_flight: bool,
        /// The newest event's time (the row's `last_event_at_ms`), for the
        /// reaper's silence window until this daemon receives a batch.
        pub last_event_at_ms: Option<i64>,
        /// When this daemon last received an event for the session, on the
        /// monotonic clock (it stops while the machine sleeps, so a sleep
        /// never reads as an agent's silence). `None` after a boot until
        /// the first batch: the stored wall-clock time stands in.
        pub last_event_received: Option<Instant>,
        /// The newest event that arrived with no turn in flight (the row's
        /// `last_out_of_turn_at_ms`): the reaper's out-of-turn half, until
        /// this daemon receives one.
        pub last_out_of_turn_at_ms: Option<i64>,
        /// When this daemon last received an event with no turn in flight,
        /// on the monotonic clock (as [`Entry::last_event_received`]).
        /// Cleared when a turn starts.
        pub last_out_of_turn_received: Option<Instant>,
        /// The silent spell already noted (the row's `stuck_noted_since`),
        /// so the watchdog's pass skips it without a store write.
        pub stuck_noted_since: Option<i64>,
        /// When the session last became idle: the later of its last turn's
        /// end (`turn_ended_at_ms`) and its run's binding
        /// (`claim_voided_at`). Events outside a turn spare it only within
        /// [`OUT_OF_TURN_WINDOWS`] windows of it.
        pub idle_since_ms: Option<i64>,
        /// When this daemon learned of [`Entry::idle_since_ms`], on the
        /// monotonic clock. `None` after a boot: the stored time stands in.
        pub idle_since_received: Option<Instant>,
        gone: Vec<ProcKey>,
    }

    /// The ceiling on the out-of-turn half: events outside a turn
    /// keep an idle session working only within this many silence windows
    /// of the moment it last became idle (its last turn ended, or its run
    /// was bound). Past that it is idle whatever it sends outside a turn,
    /// so a pane that keeps emitting such events, or re-sending its hello,
    /// can't stay out of the idle reaper for good. Within a turn, a turn's
    /// own events are its progress and the possibly-stuck rule covers it.
    pub const OUT_OF_TURN_WINDOWS: u32 = 2;

    impl Entry {
        /// Every child still known.
        pub fn children(&self) -> Vec<ProcKey> {
            [self.current, self.next, self.prev].into_iter().flatten().collect()
        }

        /// PRD §6.3a, from memory alone: the session is **working** at
        /// `now_ms` (Unix ms) and `now` (the monotonic clock): live or
        /// stalled (a quiet link changes nothing by itself), a current
        /// child, and either a turn in flight whose newest event is within
        /// `window` (the silence-window setting), or, with no turn, an event
        /// outside a turn (a `session_item`) within `window`, while the
        /// session became idle no more than [`OUT_OF_TURN_WINDOWS`] windows
        /// ago (a session with no such time known is never past it: a bound
        /// run always has its binding's). Idle (no turn and nothing outside one lately, or past that
        /// ceiling), possibly stuck (a turn silent past the window), raw,
        /// starting and dead are not. A batch that only re-announces (a
        /// re-hello's snapshot) moves none of these clocks. The caller
        /// still checks that the current child is alive.
        ///
        /// Each silence is measured from this daemon's receipt (the
        /// monotonic clock, so a sleep never reads as an agent's silence)
        /// once it has received one, else from the stored wall-clock time.
        pub fn working_at(&self, now_ms: i64, now: Instant, window: Duration) -> bool {
            if !self.linked() {
                return false;
            }
            if self.turn_in_flight {
                return recent(self.last_event_received, self.last_event_at_ms, now_ms, now, window);
            }
            recent(self.last_out_of_turn_received, self.last_out_of_turn_at_ms, now_ms, now, window)
                && (self.idle_since_ms.is_none()
                    || recent(self.idle_since_received, self.idle_since_ms, now_ms, now, window.saturating_mul(OUT_OF_TURN_WINDOWS)))
        }

        /// PRD §6.3a, from memory alone, the twin of [`Entry::working_at`]
        /// on the same clocks: **possibly stuck** is live or stalled, a
        /// current child, a turn in flight, and its newest event older
        /// than `window`. The watchdog posts its one note per spell on it;
        /// the reaper, reading [`Entry::working_at`], is never spared by it.
        pub fn possibly_stuck_at(&self, now_ms: i64, now: Instant, window: Duration) -> bool {
            self.linked()
                && self.turn_in_flight
                && self.last_event_at_ms.is_some()
                && !recent(self.last_event_received, self.last_event_at_ms, now_ms, now, window)
        }

        fn linked(&self) -> bool {
            matches!(self.state, Some(PaneState::Live) | Some(PaneState::Stalled)) && self.current.is_some()
        }
    }

    /// Within `window` of the receipt (the monotonic clock) when there is
    /// one, else of the stored wall-clock time.
    fn recent(received: Option<Instant>, at_ms: Option<i64>, now_ms: i64, now: Instant, window: Duration) -> bool {
        match received {
            Some(at) => now.saturating_duration_since(at) <= window,
            None => at_ms.is_some_and(|at| now_ms.saturating_sub(at) <= window.as_millis().min(i64::MAX as u128) as i64),
        }
    }

    fn map() -> &'static Mutex<HashMap<String, Entry>> {
        static MAP: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
        MAP.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// The session's entry, when it is a pane session with anything known.
    pub fn entry(session_id: &str) -> Option<Entry> {
        map().lock().unwrap_or_else(|e| e.into_inner()).get(session_id).cloned()
    }

    /// The session's known PTY children (current, taking over, handed over
    /// from).
    pub fn children(session_id: &str) -> Vec<ProcKey> {
        entry(session_id).map(|e| e.children()).unwrap_or_default()
    }

    /// The current run's recorded child, when one is.
    pub fn get(session_id: &str) -> Option<ProcKey> {
        entry(session_id).and_then(|e| e.current)
    }

    /// Bring the session's entry up to date from its row.
    /// Only a missing row removes the entry; a read that fails keeps it as
    /// it was (a live pane must not lose its peer check to a busy store)
    /// and is logged.
    pub fn sync(conn: &Connection, session_id: &str) {
        let row = match super::get(conn, session_id) {
            Ok(row) => row,
            Err(e) => {
                crate::log_debug!("[pane-link] session={session_id}: could not read the pane session to bring its cache entry up to date: {e}; kept as it was");
                return;
            }
        };
        let mut m = map().lock().unwrap_or_else(|e| e.into_inner());
        let Some(row) = row else {
            m.remove(session_id);
            return;
        };
        apply(&mut m, &row);
    }

    /// Put `rows` (read in one query) into the cache, under one hold of
    /// its lock: [`super::load_pty_cache`].
    pub(super) fn apply_all(rows: &[super::PaneSession]) {
        let mut m = map().lock().unwrap_or_else(|e| e.into_inner());
        for row in rows {
            apply(&mut m, row);
        }
    }

    fn apply(m: &mut HashMap<String, Entry>, row: &super::PaneSession) {
        let e = m.entry(row.session_id.clone()).or_default();
        let keep = |k: Option<ProcKey>, gone: &[ProcKey]| k.filter(|k| !gone.contains(k));
        e.state = Some(row.state);
        e.raw_for = (row.state == PaneState::Raw).then(|| RawFor::parse(row.state_reason.as_deref()));
        e.current = keep(row.pty, &e.gone);
        e.next = keep(row.next_pty, &e.gone);
        e.prev = keep(row.prev_pty, &e.gone);
        e.turn_in_flight = row.turn_in_flight.is_some();
        e.last_event_at_ms = row.last_event_at_ms;
        e.stuck_noted_since = row.stuck_noted_since;
        e.last_out_of_turn_at_ms = row.last_out_of_turn_at_ms;
        if row.last_out_of_turn_at_ms.is_none() {
            e.last_out_of_turn_received = None;
        }
        let idle = idle_since(row.turn_ended_at_ms, row.claim_voided_at);
        if e.idle_since_ms != idle {
            // A write of this daemon's just moved it (a bind, a takeover);
            // a restart's load drops the receipt ([`super::load_pty_cache`]).
            e.idle_since_ms = idle;
            e.idle_since_received = idle.map(|_| Instant::now());
        }
    }

    /// The later of a turn's end and the run's binding.
    pub(crate) fn idle_since(turn_ended_at_ms: Option<i64>, bound_at_ms: Option<i64>) -> Option<i64> {
        turn_ended_at_ms.max(bound_at_ms)
    }

    /// A restart's load: no receipt for when the session became idle, so
    /// the stored time stands in.
    pub(crate) fn forget_idle_receipt(session_id: &str) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.idle_since_received = None;
        }
    }

    /// Tests: set when this daemon learned the session became idle (an
    /// idle spell that began `at`).
    #[doc(hidden)]
    pub fn set_idle_since_received_for_tests(session_id: &str, at: Instant) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.idle_since_received = Some(at);
        }
    }

    /// An events batch was recorded: the turn, the newest event time and
    /// the newest event outside a turn, as the store now holds them (no
    /// read: `note_events` returns them). `received`: the batch carried
    /// events, received now; `out_of_turn`: what the batch did to the
    /// out-of-turn half (a batch that only re-announces refreshes no
    /// receipt); `idle_since_ms`: when the session last became idle, as
    /// stored; `ended`: the batch ended a turn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn note_turn(
        session_id: &str,
        turn_in_flight: bool,
        last_event_at_ms: Option<i64>,
        received: bool,
        last_out_of_turn_at_ms: Option<i64>,
        out_of_turn: &OutOfTurn,
        idle_since_ms: Option<i64>,
        ended: bool,
    ) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.turn_in_flight = turn_in_flight;
            e.last_event_at_ms = last_event_at_ms;
            if received && !out_of_turn.re_announced {
                e.last_event_received = Some(Instant::now());
            }
            e.last_out_of_turn_at_ms = last_out_of_turn_at_ms;
            if out_of_turn.cleared {
                e.last_out_of_turn_received = None;
            }
            if out_of_turn.newest.is_some() && !out_of_turn.re_announced {
                e.last_out_of_turn_received = Some(Instant::now());
            }
            if ended || e.idle_since_ms != idle_since_ms {
                e.idle_since_received = idle_since_ms.map(|_| Instant::now());
            }
            e.idle_since_ms = idle_since_ms;
        }
    }

    /// Tests: set when this daemon last received an event for the session
    /// (a silence that began `at`).
    #[doc(hidden)]
    pub fn set_last_event_received_for_tests(session_id: &str, at: Instant) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.last_event_received = Some(at);
        }
    }

    /// Every session possibly stuck at `now_ms` and `now` (the twin of the
    /// reaper's rule, [`Entry::possibly_stuck_at`]) whose silent spell is
    /// not noted yet: the watchdog's note pass. Memory only.
    pub fn possibly_stuck_unnoted(now_ms: i64, now: Instant, window: Duration) -> Vec<(String, Entry)> {
        map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, e)| e.possibly_stuck_at(now_ms, now, window) && e.stuck_noted_since != e.last_event_at_ms)
            .map(|(id, e)| (id.clone(), e.clone()))
            .collect()
    }

    /// The stored spell mark, as the store now holds it.
    pub(crate) fn set_stuck_noted(session_id: &str, noted: Option<i64>) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.stuck_noted_since = noted;
        }
    }

    /// The spell that began `since` was noted (after
    /// [`super::mark_stuck_noted`]).
    pub fn note_stuck_noted(session_id: &str, since: i64) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.stuck_noted_since = Some(since);
        }
    }

    /// Tests: set when this daemon last received an event with no turn in
    /// flight for the session.
    #[doc(hidden)]
    pub fn set_last_out_of_turn_received_for_tests(session_id: &str, at: Instant) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            e.last_out_of_turn_received = Some(at);
        }
    }

    /// Tests: forget the session's entry, as a newly started daemon has
    /// none, so a following [`super::load_pty_cache`] does the work.
    #[doc(hidden)]
    pub fn forget_for_tests(session_id: &str) {
        reset(session_id);
    }

    /// A raw session's purpose is unknown (daemon boot) until the pane's next
    /// `raw_open` or `raw_closed`.
    pub fn forget_raw_purpose(session_id: &str) {
        if let Some(e) = map().lock().unwrap_or_else(|e| e.into_inner()).get_mut(session_id) {
            if e.state == Some(PaneState::Raw) {
                e.raw_for = Some(RawFor::Unknown);
            }
        }
    }

    /// The claim was re-minted: a new spawn, nothing known.
    pub(crate) fn reset(session_id: &str) {
        map().lock().unwrap_or_else(|e| e.into_inner()).remove(session_id);
    }

    /// `child` exited: never a peer of this session again.
    pub fn forget_child(session_id: &str, child: ProcKey) {
        let mut m = map().lock().unwrap_or_else(|e| e.into_inner());
        let drop_entry = match m.get_mut(session_id) {
            Some(e) => {
                if !e.gone.contains(&child) {
                    e.gone.push(child);
                }
                for slot in [&mut e.current, &mut e.next, &mut e.prev] {
                    if *slot == Some(child) {
                        *slot = None;
                    }
                }
                e.state == Some(PaneState::Dead) && e.children().is_empty()
            }
            None => false,
        };
        if drop_entry {
            m.remove(session_id);
        }
    }

    /// Forget every child `table` says is gone (or whose pid names
    /// another process). Returns how many.
    pub fn forget_gone(table: &dyn ProcessTable) -> usize {
        let all: Vec<(String, Vec<ProcKey>)> = map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(sid, e)| (sid.clone(), e.children()))
            .collect();
        let mut n = 0;
        for (sid, children) in all {
            for child in children {
                let alive = table.info(child.pid).is_some_and(|i| i.start_time == child.start_time);
                if !alive {
                    forget_child(&sid, child);
                    n += 1;
                }
            }
        }
        n
    }
}

/// Daemon start: every session with a recorded child, dead ones included
/// (a live pane on a dead session must still be told it ended), into
/// [`pty_cache`], read in **one** query. The caller holds the store's lock
/// for that query and the memory writes only (a spawn's own sync can't
/// interleave), then forgets the children that are gone with the lock
/// dropped ([`pty_cache::forget_gone`]): the dead rows whose children are
/// gone never stay in the cache. Returns how many sessions were loaded.
pub fn load_pty_cache(conn: &Connection) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM pane_sessions
         WHERE pty_pid IS NOT NULL OR next_pty_pid IS NOT NULL OR prev_pty_pid IS NOT NULL"
    ))?;
    let rows = stmt.query_map([], row_of)?.collect::<rusqlite::Result<Vec<_>>>()?;
    pty_cache::apply_all(&rows);
    for row in &rows {
        // A new daemon has no receipt for when the session became idle.
        pty_cache::forget_idle_receipt(&row.session_id);
        // S4a: after a daemon restart a raw session's stored purpose
        // may be stale (the person may have closed the raw CLI and started
        // a sign-in while the daemon was down): it reads as unknown, so
        // nothing is typed, until its pane's next raw event says otherwise.
        pty_cache::forget_raw_purpose(&row.session_id);
    }
    Ok(rows.len())
}

/// Why the PTY child could not be recorded.
#[derive(Debug)]
pub enum RecordPtyError {
    /// The pid is not alive (or the OS can't say): nothing to record.
    NotRunning(i32),
    /// The session has no row (no claim was minted).
    NoSession,
    /// The claim is not the one this slot is for (a takeover that was
    /// cancelled or replaced, a claim re-minted since): nothing was
    /// recorded, and the child is an orphan to stop. Never ends the session.
    Superseded,
    /// The database refused.
    Db(rusqlite::Error),
}

impl fmt::Display for RecordPtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordPtyError::NotRunning(pid) => write!(f, "pid {pid} is not running"),
            RecordPtyError::NoSession => f.write_str("no pane session"),
            RecordPtyError::Superseded => f.write_str("the claim was superseded (its takeover was cancelled or replaced)"),
            RecordPtyError::Db(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for RecordPtyError {}

/// Read `pid`'s start time from `table` and record the pair for `claim`
/// ([`record_pty_for_claim_in`]).
pub fn record_pty_child_in(
    conn: &Connection,
    table: &dyn ProcessTable,
    session_id: &str,
    claim: &str,
    pid: i32,
    now: i64,
) -> Result<ProcKey, RecordPtyError> {
    let info = table.info(pid).ok_or(RecordPtyError::NotRunning(pid))?;
    let key = ProcKey { pid, start_time: info.start_time };
    record_pty_for_claim_in(conn, session_id, claim, key, now)?;
    Ok(key)
}

/// The setter at spawn: `claim` is the one this spawn minted, `pid` is
/// `DaemonPtySession::child_pid()`. Its start time is read now, straight
/// after spawn, while the pid cannot have been recycled (its parent has not
/// reaped it).
pub fn record_pty_child(session_id: &str, claim: &str, pid: i32) -> Result<ProcKey, RecordPtyError> {
    let db = crate::db::shared();
    let conn = db.lock();
    record_pty_child_in(&conn, &crate::proc_ancestry::LiveProcessTable, session_id, claim, pid, super::now_ms())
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
    /// The run taking over presented a different secret than the one it
    /// bound: **the takeover was cancelled**; the current run stays.
    TakeoverCancelled,
}

/// What hello needs, read in the redemption's own transaction: a read
/// that fails after the commit can never lose `first = true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelloRedeemed {
    /// What the redemption did.
    pub redeemed: Redeemed,
    /// The highest event number the pane should number on from: the
    /// session's, or for a run taking over its own base (the session's
    /// plus [`TAKEOVER_SEQ_GAP`]).
    pub last_stored_seq: u64,
    /// The cursor hello hands the pane ([`super::commands::poll_cursor`]).
    pub next_command_seq: u64,
}

/// [`redeem`] for the run with `role`, plus what hello's reply needs, all in
/// one transaction. A [`Role::Previous`] run is never redeemed (`Dead`
/// would be wrong; the route answers it 409 before this).
#[allow(clippy::too_many_arguments)]
pub fn redeem_hello(
    conn: &Connection,
    session_id: &str,
    role: Role,
    claim: Option<&str>,
    secret: &str,
    run_id: &PaneRunId,
    contract_version: u32,
    now: i64,
) -> rusqlite::Result<HelloRedeemed> {
    let tx = conn.unchecked_transaction()?;
    let redeemed = match role {
        Role::Next => redeem_next_in(&tx, session_id, claim, secret, run_id, contract_version, now)?,
        Role::Current | Role::Previous => redeem_in(&tx, session_id, claim, secret, run_id, contract_version, now)?,
    };
    let row = get(&tx, session_id)?;
    let last_stored_seq = match (role, row.as_ref()) {
        (Role::Next, Some(r)) => r.next_last_event_seq.unwrap_or(r.last_event_seq),
        (_, Some(r)) => r.last_event_seq,
        (_, None) => 0,
    };
    let next_command_seq = super::commands::poll_cursor(&tx, session_id)?;
    tx.commit()?;
    pty_cache::sync(conn, session_id);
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
    pty_cache::sync(conn, session_id);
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
                   turn_in_flight = NULL, stuck_noted_since = NULL, last_out_of_turn_at_ms = NULL,
                   next_claim_hash = NULL, next_secret_hash = NULL, next_run_id = NULL,
                   takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)), next_last_event_seq = NULL,
                   next_contract_version = NULL, next_minted_at = NULL,
                   updated_at = ?3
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

/// The hello of the run taking over: binds its secret against the next
/// claim (or accepts a retry). A different secret cancels the takeover; the
/// current run is untouched either way.
fn redeem_next_in(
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
    if !row.takeover_pending() {
        return Ok(Redeemed::Refused(RedeemRefusal::BadClaim));
    }
    if let Some(bound) = row.next_secret_hash.as_deref() {
        if hashes_equal(&hash_secret(secret), bound) {
            tx.execute(
                "UPDATE pane_sessions SET next_run_id = ?2, next_contract_version = ?4, updated_at = ?3 WHERE session_id = ?1",
                params![session_id, run_id.as_str(), now, contract_version],
            )?;
            return Ok(Redeemed::Bound { first: false });
        }
        clear_next(tx, session_id, now)?;
        return Ok(Redeemed::Refused(RedeemRefusal::TakeoverCancelled));
    }
    let claim_ok = match (claim, row.next_claim_hash.as_deref()) {
        (Some(c), Some(h)) => hashes_equal(&hash_claim(c), h),
        _ => false,
    };
    if !claim_ok {
        return Ok(Redeemed::Refused(RedeemRefusal::BadClaim));
    }
    tx.execute(
        "UPDATE pane_sessions SET next_secret_hash = ?2, next_run_id = ?3, next_last_event_seq = ?4,
           next_contract_version = ?6, updated_at = ?5
         WHERE session_id = ?1",
        params![session_id, hash_secret(secret), run_id.as_str(), takeover_base(&row) as i64, now, contract_version],
    )?;
    Ok(Redeemed::Bound { first: true })
}

/// The number a run taking over numbers its events from: past the current
/// run's by [`TAKEOVER_SEQ_GAP`], and past every number an earlier takeover
/// was given (one cancelled or replaced: its events reached the sinks).
pub fn takeover_base(row: &PaneSession) -> u64 {
    (row.last_event_seq + TAKEOVER_SEQ_GAP).max(row.takeover_seq_high)
}

/// The SET list that ends a pending takeover; its numbers go into the
/// high-water mark first.
const CLEAR_NEXT: &str = "next_claim_hash = NULL, next_secret_hash = NULL, next_run_id = NULL,
           next_pty_pid = NULL, next_pty_start_time = NULL, takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)),
           next_last_event_seq = NULL, next_contract_version = NULL, next_minted_at = NULL, next_launch_spec = NULL, next_harness = NULL";

fn clear_next(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        &format!("UPDATE pane_sessions SET {CLEAR_NEXT}, updated_at = ?2 WHERE session_id = ?1"),
        params![session_id, now],
    )?;
    Ok(())
}

/// The run taking over has its agent ready (its first `session` event):
/// it becomes current. The current run becomes the previous one (every call of it is then 409
/// `stale_pane`, and the old pane ends its own child); the session is live; the event numbering
/// moves past both runs. Commands the old run was sent and never acked, and its messages held for a
/// turn's end, fail (S4a): the new run never gets them. `None` when no takeover with a bound secret
/// is pending.
pub fn promote_next(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<Option<HandOver>> {
    promote_next_of(conn, session_id, None, now)
}

/// [`promote_next`], only while the run taking over is still `expected`: a
/// takeover cancelled or replaced since the caller read the session
/// promotes nothing. `None` checks no run.
pub fn promote_next_of(conn: &Connection, session_id: &str, expected: Option<&str>, now: i64) -> rusqlite::Result<Option<HandOver>> {
    let tx = conn.unchecked_transaction()?;
    let Some(row) = get(&tx, session_id)? else { return Ok(None) };
    if row.state == PaneState::Dead || !row.takeover_pending() || row.next_secret_hash.is_none() {
        return Ok(None);
    }
    if expected.is_some_and(|run| row.next_run_id.as_deref() != Some(run)) {
        return Ok(None);
    }
    let hand = HandOver {
        old_run_id: row.pane_run_id.clone(),
        old_pty: row.pty,
        new_run_id: row.next_run_id.clone(),
        new_pty: row.next_pty,
    };
    tx.execute(
        "UPDATE pane_sessions SET
           prev_secret_hash = secret_hash, prev_run_id = pane_run_id,
           prev_pty_pid = pty_pid, prev_pty_start_time = pty_start_time,
           secret_hash = next_secret_hash, pane_run_id = next_run_id,
           pty_pid = next_pty_pid, pty_start_time = next_pty_start_time,
           last_event_seq = MAX(last_event_seq, COALESCE(next_last_event_seq, 0)),
           claim_hash = next_claim_hash, claim_voided_at = ?2,
           launch_spec = COALESCE(next_launch_spec, launch_spec), harness = COALESCE(next_harness, harness),
           next_launch_spec = NULL, next_harness = NULL,
           next_claim_hash = NULL, next_secret_hash = NULL, next_run_id = NULL, next_pty_pid = NULL,
           next_pty_start_time = NULL, takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)),
           next_last_event_seq = NULL, next_minted_at = NULL, current_exited_at = NULL,
           contract_version = COALESCE(next_contract_version, contract_version), next_contract_version = NULL,
           state = 'live', state_reason = NULL, agent_ready_at = ?2, turn_in_flight = NULL, updated_at = ?2
         WHERE session_id = ?1",
        params![session_id, now],
    )?;
    // What the old run held dies with it. Its sent, never-acked commands
    // fail `handed_over` (they may have been acted on) and its
    // `waiting_in_turn` messages `pane_replaced` (they never reached the
    // agent), through the settle function, untold; the deliveries sink
    // tells each sender, in its own words.
    if let Some(old) = hand.old_run_id.as_deref() {
        super::commands::fail_on_takeover(&tx, session_id, old, now)?;
    }
    tx.commit()?;
    pty_cache::sync(conn, session_id);
    Ok(Some(hand))
}

/// What [`cancel_next`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled {
    /// A takeover was pending and is cancelled.
    pub cancelled: bool,
    /// The current run's child had already exited, so with the takeover
    /// gone the session is dead (`pty_exited`).
    pub dead: bool,
}

/// Which pending takeover [`cancel_next_if`] may cancel. Each condition is
/// part of the cancel's own UPDATE, so a change that lands after the
/// caller judged the row (a record, a replacement mint) is never undone.
#[derive(Debug, Clone, Copy)]
pub enum CancelIf<'a> {
    /// Whichever takeover is pending.
    Any,
    /// Only while it still has no recorded child and is the takeover
    /// minted at `minted_at` (the boot-grace cancel).
    Unspawned { minted_at: i64 },
    /// Only while it is still the takeover `claim` was minted for (a failed
    /// spawn cancels its own takeover, never a replacement).
    Claim(&'a Claim),
    /// Only while its recorded child is still `child` (the run taking over
    /// was refused).
    NextChild(ProcKey),
}

/// The run taking over died or failed before its agent was ready: cancel
/// the takeover; the current run stays current. If the current run's child
/// had exited meanwhile, the session is dead.
pub fn cancel_next(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<Cancelled> {
    cancel_next_if(conn, session_id, CancelIf::Any, now)
}

/// [`cancel_next`], only while `cond` holds. The cancel and the death it
/// may make are one transaction.
pub fn cancel_next_if(conn: &Connection, session_id: &str, cond: CancelIf<'_>, now: i64) -> rusqlite::Result<Cancelled> {
    let tx = conn.unchecked_transaction()?;
    let Some(row) = get(&tx, session_id)?.filter(|r| r.takeover_pending()) else {
        return Ok(Cancelled { cancelled: false, dead: false });
    };
    let (unspawned, minted, claim, child): (i64, Option<i64>, Option<String>, Option<ProcKey>) = match cond {
        CancelIf::Any => (0, None, None, None),
        CancelIf::Unspawned { minted_at } => (1, Some(minted_at), None, None),
        CancelIf::Claim(c) => (0, None, Some(hash_claim(c.as_str())), None),
        CancelIf::NextChild(k) => (0, None, None, Some(k)),
    };
    let n = tx.execute(
        &format!(
            "UPDATE pane_sessions SET {CLEAR_NEXT}, updated_at = ?2
             WHERE session_id = ?1 AND next_claim_hash IS NOT NULL
               AND (?3 = 0 OR (next_pty_pid IS NULL AND next_minted_at IS ?4))
               AND (?5 IS NULL OR next_claim_hash = ?5)
               AND (?6 IS NULL OR (next_pty_pid = ?6 AND next_pty_start_time = ?7))"
        ),
        params![
            session_id,
            now,
            unspawned,
            minted,
            claim,
            child.map(|k| k.pid as i64),
            child.map(|k| k.start_time as i64)
        ],
    )?;
    if n == 0 {
        return Ok(Cancelled { cancelled: false, dead: false });
    }
    let dead = row.current_exited_at.is_some() && mark_dead_tx(&tx, session_id, None, false, reason::PTY_EXITED, now)?;
    tx.commit()?;
    if let Some(child) = row.next_pty {
        pty_cache::forget_child(session_id, child);
    }
    pty_cache::sync(conn, session_id);
    Ok(Cancelled { cancelled: true, dead })
}

/// [`cancel_next_if`] with [`CancelIf::Claim`] on the main database, with no
/// sinks: the crate bridge's default for a failed takeover spawn.
pub fn cancel_takeover_of(session_id: &str, claim: &Claim) -> rusqlite::Result<Cancelled> {
    let db = crate::db::shared();
    let conn = db.lock();
    cancel_next_if(&conn, session_id, CancelIf::Claim(claim), super::now_ms())
}

/// The current run's child `child` exited while a takeover is pending: the
/// session is not dead (the new run is starting); it waits for the new
/// run. True when that was the case.
pub fn note_current_exited(conn: &Connection, session_id: &str, child: ProcKey, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET current_exited_at = COALESCE(current_exited_at, ?4), updated_at = ?4
         WHERE session_id = ?1 AND state != 'dead' AND next_claim_hash IS NOT NULL
           AND pty_pid = ?2 AND pty_start_time = ?3",
        params![session_id, child.pid as i64, child.start_time as i64, now],
    )?;
    if n == 1 {
        pty_cache::forget_child(session_id, child);
    }
    Ok(n == 1)
}

/// The run taking over sent events numbered up to `through`.
pub fn note_next_events(conn: &Connection, session_id: &str, through: u64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pane_sessions SET next_last_event_seq = MAX(COALESCE(next_last_event_seq, 0), ?2), updated_at = ?3
         WHERE session_id = ?1 AND next_claim_hash IS NOT NULL",
        params![session_id, through as i64, now],
    )?;
    Ok(())
}

/// No poll for the clock's limit while the recorded child `child` is alive:
/// `live` → `stalled`. Nothing is failed, voided or forgotten. True when
/// the session moved.
pub fn mark_stalled(conn: &Connection, session_id: &str, child: ProcKey, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET state = 'stalled', updated_at = ?4
         WHERE session_id = ?1 AND state = 'live' AND pty_pid = ?2 AND pty_start_time = ?3",
        params![session_id, child.pid as i64, child.start_time as i64, now],
    )?;
    if n == 1 {
        pty_cache::sync(conn, session_id);
    }
    Ok(n == 1)
}

/// The pane called again: `stalled` → `live`. True when it moved.
pub fn revive(conn: &Connection, session_id: &str, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET state = 'live', updated_at = ?2 WHERE session_id = ?1 AND state = 'stalled'",
        params![session_id, now],
    )?;
    if n == 1 {
        pty_cache::sync(conn, session_id);
    }
    Ok(n == 1)
}

/// Mark the session dead, void its claim, end its turn (a dead pane sends
/// no `turn_ended`; the reaper must not see a turn in flight), end a
/// pending takeover (its child stays known, so that pane is told it ended
/// too; its event numbers go into `takeover_seq_high`), and fail
/// every command still open (`process_exited`, body cleared: no body
/// outlives the session), and clear its LaunchSpecs (no `env_set` or
/// brief outlives it either), in one transaction. True when it was not
/// dead already (so the caller reports the death once).
pub fn mark_dead(conn: &Connection, session_id: &str, why: &str, now: i64) -> rusqlite::Result<bool> {
    mark_dead_where(conn, session_id, None, false, why, now)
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
    mark_dead_where(conn, session_id, Some(child), false, why, now)
}

/// [`mark_dead_if_child`], only while the session is still `starting`
/// (S4b): the no-hello clock's end never takes a session whose hello
/// landed after the watchdog read it.
pub fn mark_dead_if_starting(
    conn: &Connection,
    session_id: &str,
    child: Option<ProcKey>,
    why: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    mark_dead_where(conn, session_id, Some(child), true, why, now)
}

fn mark_dead_where(
    conn: &Connection,
    session_id: &str,
    child: Option<Option<ProcKey>>,
    only_starting: bool,
    why: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let changed = mark_dead_tx(&tx, session_id, child, only_starting, why, now)?;
    tx.commit()?;
    if changed {
        // The children stay known (a live pane on a dead session is told it
        // ended); a child that exited is forgotten.
        pty_cache::sync(conn, session_id);
        if let (reason::PTY_EXITED, Some(Some(child))) = (why, child) {
            pty_cache::forget_child(session_id, child);
        }
    }
    Ok(changed)
}

/// [`mark_dead_where`]'s writes, in the caller's transaction; the caller
/// brings the cache up to date after its commit.
fn mark_dead_tx(tx: &Connection, session_id: &str, child: Option<Option<ProcKey>>, only_starting: bool, why: &str, now: i64) -> rusqlite::Result<bool> {
    let (check, pid, start): (i64, Option<i64>, Option<i64>) = match child {
        None => (0, None, None),
        Some(None) => (1, None, None),
        Some(Some(k)) => (1, Some(k.pid as i64), Some(k.start_time as i64)),
    };
    let n = tx.execute(
        "UPDATE pane_sessions SET state = 'dead', state_reason = ?2,
           claim_voided_at = COALESCE(claim_voided_at, ?3),
           turn_in_flight = NULL, stuck_noted_since = NULL, last_out_of_turn_at_ms = NULL,
           next_claim_hash = NULL, next_secret_hash = NULL, next_run_id = NULL,
           takeover_seq_high = MAX(takeover_seq_high, COALESCE(next_last_event_seq, 0)), next_last_event_seq = NULL,
           next_contract_version = NULL, next_minted_at = NULL, launch_spec = NULL, next_launch_spec = NULL, next_harness = NULL,
           updated_at = ?3
         WHERE session_id = ?1 AND state != 'dead'
           AND (?4 = 0 OR (pty_pid IS ?5 AND pty_start_time IS ?6))
           AND (?7 = 0 OR state = 'starting')",
        params![session_id, why, now, check, pid, start, only_starting as i64],
    )?;
    if n == 1 {
        super::commands::fail_open(tx, session_id, super::commands::OpenRows::All)?;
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

/// What a raw session's vendor app runs for, stored as the raw session's
/// `state_reason` and kept in [`pty_cache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RawFor {
    /// The vendor's own terminal app: a message may be typed into it.
    RawCli,
    /// The vendor's login command: nothing is ever typed into it, and the
    /// pane holds messages until the agent is open again.
    SignIn,
    /// A pane below contract 3 sent `raw_open` with no purpose: it may be a
    /// login, so nothing is typed into it either.
    Unknown,
}

impl RawFor {
    /// The stored string.
    pub fn as_str(self) -> &'static str {
        match self {
            RawFor::RawCli => "raw_cli",
            RawFor::SignIn => "sign_in",
            RawFor::Unknown => "raw_unknown",
        }
    }

    /// Read back; anything else is [`RawFor::Unknown`] (never typed into).
    pub fn parse(s: Option<&str>) -> RawFor {
        match s {
            Some("raw_cli") => RawFor::RawCli,
            Some("sign_in") => RawFor::SignIn,
            _ => RawFor::Unknown,
        }
    }

    /// The purpose a `raw_open` from a pane speaking `contract` stands for:
    /// its own word from contract 3 (absent is the raw CLI), else unknown.
    pub fn of_event(purpose: Option<k5_agent_link::RawPurpose>, contract: Option<u32>) -> RawFor {
        if contract.unwrap_or(0) < k5_agent_link::RAW_PURPOSE_SINCE {
            return RawFor::Unknown;
        }
        match purpose.unwrap_or_default() {
            k5_agent_link::RawPurpose::RawCli => RawFor::RawCli,
            k5_agent_link::RawPurpose::SignIn => RawFor::SignIn,
        }
    }
}

/// Move a session that is not dead between `live` and `raw` (the pane's
/// `raw_open` and `raw_closed` events): `Some(purpose)` is raw, stored as
/// the row's `state_reason`; `None` is live again. False when it is dead
/// or unknown.
///
/// Going raw (the raw CLI or sign-in) clears `agent_ready_at` (S4b): the
/// agent is not open while the vendor's own app has the PTY, so a message
/// queued meanwhile, or during the reopen after it closes, is `starting`.
/// The next `session` event sets it again ([`note_session_event`]).
pub fn set_raw(conn: &Connection, session_id: &str, raw: Option<RawFor>, now: i64) -> rusqlite::Result<bool> {
    let to = if raw.is_some() { PaneState::Raw } else { PaneState::Live };
    let n = conn.execute(
        "UPDATE pane_sessions SET state = ?2, state_reason = ?4, updated_at = ?3,
           agent_ready_at = CASE WHEN ?4 IS NULL THEN agent_ready_at ELSE NULL END
         WHERE session_id = ?1 AND state IN ('live', 'stalled', 'raw')",
        params![session_id, to.as_str(), now, raw.map(RawFor::as_str)],
    )?;
    if n == 1 {
        pty_cache::sync(conn, session_id);
    }
    Ok(n == 1)
}

/// What an events batch did to the out-of-turn half (§6.3a's events
/// outside a turn): only an event that arrives with no turn open counts,
/// so an event before the batch's `turn_ended` never keeps an idle session
/// working, and a turn that starts clears what came before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutOfTurn {
    /// A turn started in the batch: what came before it doesn't count.
    pub cleared: bool,
    /// The newest event's time with no turn open (after any start that
    /// cleared it: a turn that started and ended in the batch, then more).
    pub newest: Option<i64>,
    /// The batch only re-announced what the session already had (a
    /// re-hello's snapshot: the session, the turn in flight and its open
    /// requests; never an item). It is no evidence of work: it moves
    /// neither the newest event's time nor the out-of-turn time, in the
    /// store or in memory, so a noted silence stays noted and a pane that
    /// re-sends its hello stays as quiet as it was.
    pub re_announced: bool,
}

impl OutOfTurn {
    /// The batch's walk: a turn started.
    pub fn turn_started(&mut self) {
        *self = OutOfTurn { cleared: true, newest: None, re_announced: self.re_announced };
    }

    /// The batch's walk: an event at `at_ms` arrived with no turn open.
    pub fn event(&mut self, at_ms: i64) {
        self.newest = Some(self.newest.unwrap_or(0).max(at_ms));
    }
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
    note_events_of(conn, session_id, None, through_seq, last_at_ms, turn, &OutOfTurn::default(), now).map(|_| ())
}

/// [`note_events`] with what the batch did to the out-of-turn half.
pub fn note_events_with(
    conn: &Connection,
    session_id: &str,
    through_seq: u64,
    last_at_ms: Option<i64>,
    turn: &TurnChange,
    out_of_turn: &OutOfTurn,
    now: i64,
) -> rusqlite::Result<()> {
    note_events_of(conn, session_id, None, through_seq, last_at_ms, turn, out_of_turn, now).map(|_| ())
}

/// [`note_events`] for the batch of run `run` only: false, and nothing
/// changed in the store or in memory, when `run` is not the session's
/// current run (a late batch from a run handed over from must never change
/// the new run's turn).
#[allow(clippy::too_many_arguments)]
pub fn note_events_for_run(
    conn: &Connection,
    session_id: &str,
    run: &str,
    through_seq: u64,
    last_at_ms: Option<i64>,
    turn: &TurnChange,
    out_of_turn: &OutOfTurn,
    now: i64,
) -> rusqlite::Result<bool> {
    note_events_of(conn, session_id, Some(run), through_seq, last_at_ms, turn, out_of_turn, now)
}

#[allow(clippy::too_many_arguments)]
fn note_events_of(
    conn: &Connection,
    session_id: &str,
    run: Option<&str>,
    through_seq: u64,
    last_at_ms: Option<i64>,
    turn: &TurnChange,
    out_of_turn: &OutOfTurn,
    now: i64,
) -> rusqlite::Result<bool> {
    let (set_turn, turn_id): (i64, Option<&str>) = match turn {
        TurnChange::Keep => (0, None),
        TurnChange::Started(id) => (1, Some(id.as_str())),
        TurnChange::Ended => (1, None),
    };
    // The out-of-turn time, like the newest event's, is never later than
    // `now`; a batch whose turn started replaces it (NULL when nothing
    // came after the start).
    type After = (Option<String>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>);
    let after: Option<After> = conn
        .query_row(
            "UPDATE pane_sessions SET
               last_event_seq = MAX(last_event_seq, ?2),
               last_event_at_ms = CASE WHEN ?3 IS NULL OR ?10 = 1 THEN last_event_at_ms
                                       ELSE MAX(COALESCE(last_event_at_ms, 0), MIN(?3, ?6)) END,
               turn_in_flight = CASE WHEN ?4 = 1 THEN ?5 ELSE turn_in_flight END,
               turn_ended_at_ms = CASE WHEN ?4 = 1 AND ?5 IS NULL THEN ?6 ELSE turn_ended_at_ms END,
               last_out_of_turn_at_ms = CASE WHEN ?8 = 1 AND ?10 = 1 THEN NULL
                                             WHEN ?8 = 1 THEN MIN(?9, ?6)
                                             WHEN ?9 IS NULL OR ?10 = 1 THEN last_out_of_turn_at_ms
                                             ELSE MAX(COALESCE(last_out_of_turn_at_ms, 0), MIN(?9, ?6)) END,
               updated_at = ?6
             WHERE session_id = ?1 AND (?7 IS NULL OR pane_run_id IS ?7)
             RETURNING turn_in_flight, last_event_at_ms, last_out_of_turn_at_ms, stuck_noted_since, turn_ended_at_ms, claim_voided_at",
            params![
                session_id,
                through_seq as i64,
                last_at_ms,
                set_turn,
                turn_id,
                now,
                run,
                i64::from(out_of_turn.cleared),
                out_of_turn.newest,
                i64::from(out_of_turn.re_announced)
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()?;
    // The reaper reads these from memory (§6.3a), never the store.
    match after {
        Some((in_flight, at, out_at, noted, ended_at, bound_at)) => {
            let ended = matches!(turn, TurnChange::Ended);
            let idle = pty_cache::idle_since(ended_at, bound_at);
            pty_cache::note_turn(session_id, in_flight.is_some(), at, last_at_ms.is_some(), out_at, out_of_turn, idle, ended);
            pty_cache::set_stuck_noted(session_id, noted);
            Ok(true)
        }
        None => Ok(false),
    }
}

/// A run taking over is about to hand the sinks events numbered up to
/// `seq`: the high-water mark takes them first, whatever happens to the
/// takeover after, so no later takeover is given them again.
pub fn raise_takeover_seq_high(conn: &Connection, session_id: &str, seq: u64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE pane_sessions SET takeover_seq_high = MAX(takeover_seq_high, ?2) WHERE session_id = ?1",
        params![session_id, seq as i64],
    )?;
    Ok(())
}

/// §6.3a: the watchdog found the session possibly stuck, silent
/// since `since` (its `last_event_at_ms`, the spell's start). Marks that
/// spell noted and answers true only the first time, and only while the
/// session is still in it: live or stalled, a turn in flight, and its
/// newest event still `since`. A new event starts a new spell, which gets
/// its own note; the mark is stored, so a restart never notes a spell
/// twice.
pub fn mark_stuck_noted(conn: &Connection, session_id: &str, since: i64, now: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET stuck_noted_since = ?2, updated_at = ?3
         WHERE session_id = ?1 AND state IN ('live', 'stalled') AND turn_in_flight IS NOT NULL
           AND last_event_at_ms = ?2 AND stuck_noted_since IS NOT ?2",
        params![session_id, since, now],
    )?;
    Ok(n == 1)
}

/// The note for the spell that began `since` was not posted: its mark is
/// cleared so the watchdog tries again (only while it is still that
/// spell's mark). True when cleared.
pub fn clear_stuck_noted(conn: &Connection, session_id: &str, since: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE pane_sessions SET stuck_noted_since = NULL WHERE session_id = ?1 AND stuck_noted_since = ?2",
        params![session_id, since],
    )?;
    Ok(n == 1)
}

/// The columns (and the trigger) of 0340 that a store lacks.
/// A store whose 0340 ran without them (a test or dev store) keeps what it
/// had, since migrations run once by name, and every pane-session read
/// fails on it. Empty when the store is current.
pub fn missing_columns(conn: &Connection) -> Vec<&'static str> {
    let have: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('pane_sessions')")
        .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0))?.collect())
        .unwrap_or_default();
    let ws: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('workspace_sessions')")
        .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0))?.collect())
        .unwrap_or_default();
    let mut missing = Vec::new();
    for c in ["stuck_noted_since", "last_out_of_turn_at_ms", "turn_ended_at_ms"] {
        if !have.iter().any(|h| h == c) {
            missing.push(c);
        }
    }
    if !ws.iter().any(|h| h == "pane_session_id") {
        missing.push("workspace_sessions.pane_session_id");
    }
    let trigger = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'trigger' AND name = 'workspace_sessions_pane_mark_follows_the_pin')",
            [],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false);
    if !trigger {
        missing.push("trigger workspace_sessions_pane_mark_follows_the_pin");
    }
    missing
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
/// and, the first time, the moment the agent became ready. Only an id of
/// the session's harness's shape is stored (`vendor_session_id_ok`), since
/// the id reaches the raw CLI's command line; any other is dropped here, so
/// nothing reads it back as the vendor's (the readiness is still noted).
pub fn note_session_event(conn: &Connection, session_id: &str, vendor_session_id: Option<&str>, now: i64) -> rusqlite::Result<()> {
    let harness: Option<Option<String>> =
        conn.query_row("SELECT harness FROM pane_sessions WHERE session_id = ?1", params![session_id], |r| r.get(0)).optional()?;
    let Some(harness) = harness else { return Ok(()) };
    let vendor = vendor_session_id.map(str::trim).filter(|v| !v.is_empty());
    let shaped = vendor.filter(|v| k5_agent_link::vendor_session_id_ok(harness.as_deref().unwrap_or(""), v));
    if vendor.is_some() && shaped.is_none() {
        crate::log_debug!("[pane-link] session={session_id}: the session event's vendor id is not of the harness's shape; not stored");
    }
    conn.execute(
        "UPDATE pane_sessions SET vendor_session_id = COALESCE(?2, vendor_session_id),
           agent_ready_at = COALESCE(agent_ready_at, ?3), updated_at = ?3
         WHERE session_id = ?1",
        params![session_id, shaped, now],
    )?;
    Ok(())
}
