//! Retired agents (prd-retire-agent-v1 S1, migration 0348).
//!
//! A retired agent is a workspace that no longer works here but is kept:
//! its folder, Threads, inbox and history stay. While a row in
//! `agent_retirements` exists for it, nothing wakes it, no session starts,
//! and anyone who reaches it gets `agent_retired` with the date, the note and
//! the successor. Unretire deletes the row (and, by cascade, the peer
//! snapshot); it restores nothing that retiring turned off.
//!
//! The word "retired" is also used for retired *handles* (0159, a removed
//! workspace's tombstone) and for sidecar retire. This module is the
//! reversible state; its names say **retirement** to keep them apart.
//!
//! - [`is_retired`] is the check every wake path makes (spawn, inject,
//!   passport validation). It reads the retired ids in memory
//!   ([`RetiredSet`], one per open database), which [`set`] and [`clear`]
//!   keep true, so it doesn't ask the database per call and a busy one
//!   doesn't matter. Until they have been read once, it refuses
//!   ([`Standing::Unreadable`]).
//! - [`note_refusal`] counts one row per (agent, sender, path): a caller
//!   that loops costs one row. No message content is ever stored.
//! - [`sanitize_note`] strips what could carry an injection into a caller's
//!   agent: control characters, newlines, bidi overrides and zero-width
//!   characters. It runs at set time and again in every reader.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

/// The longest note, in characters, after cleanup. Longer is refused at set
/// time, never cut.
pub const NOTE_MAX: usize = 200;

/// The reason code every refusal carries.
pub const REASON: &str = "agent_retired";

/// The reason code when nobody can say yet whether the agent is retired
/// ([`Standing::Unreadable`]): nothing was done, and trying again is right.
pub const REASON_UNREADABLE: &str = "agent_state_unreadable";

/// What a caller is told with [`REASON_UNREADABLE`].
pub const UNREADABLE_HINT: &str = concat!(
    crate::product_name!(),
    " couldn't check just now whether this agent still works here, so nothing was started or delivered. Try again in a moment."
);

/// One retirement row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retirement {
    pub project_id: String,
    /// Unix ms.
    pub retired_at: i64,
    /// `login:<ConnectUser.id>` or `owner-token`.
    pub retired_by: String,
    /// `login` or `owner-token`.
    pub door: String,
    /// Sanitized, at most [`NOTE_MAX`] characters.
    pub note: String,
    /// `""`, a local handle, or `agent::host`.
    pub successor: String,
}

/// One counted refusal row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub sender: String,
    pub path: String,
    pub count: i64,
    pub first_at: i64,
    pub last_at: i64,
}

/// The refusal paths (the `path` column).
pub mod path {
    pub const MSG: &str = "msg";
    pub const TRAY: &str = "tray";
    pub const THREAD: &str = "thread";
    pub const PROJECT: &str = "project";
    pub const HEARTBEAT: &str = "heartbeat";
    pub const REMINDER: &str = "reminder";
    pub const JOB: &str = "job";
    pub const FEDERATED: &str = "federated";
    pub const SPAWN: &str = "spawn";
    pub const INJECT: &str = "inject";
    pub const CONNECT: &str = "connect";
    pub const WRITE: &str = "write";
    pub const POSTAL: &str = "postal";
    pub const HIRE: &str = "hire";
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

// ── The set in memory ────────────────────────────────────────────────

/// What is known about a workspace right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It works here.
    Live,
    /// It is retired.
    Retired,
    /// The database hasn't answered since this process started, so nobody
    /// knows. A wake refuses (it may be retired) and says to try again;
    /// nothing is ended, dropped or answered "retired" because of it.
    Unreadable,
}

/// The retired ids in memory, one per database ([`crate::db::DbLock`]).
///
/// Read from the database once, at the first question, then kept true by
/// [`set`] and [`clear`] themselves: each records its change here after its
/// commit ([`changed`](Self::changed)). So:
///
/// - **No race.** A change is kept apart from what was read and laid over
///   it. A first read that started before a retire committed and finished
///   after it can't hide that retire: the change wins over the old read.
/// - **Busy is not retired.** Once read, no check asks the database, so a
///   busy or failing one changes no answer. Before that, the read waits for
///   a busy one ([`BUSY_WAIT`]); if it still fails the answer is
///   [`Standing::Unreadable`], nothing is kept, and the next check reads
///   again.
#[derive(Debug, Default)]
pub struct RetiredSet {
    state: std::sync::RwLock<SetState>,
}

#[derive(Debug, Default)]
struct SetState {
    /// What the database said, with every change since laid over it.
    read: Option<HashSet<String>>,
    /// The changes this process made, newest per id (`true`: retired).
    changes: std::collections::HashMap<String, bool>,
}

impl RetiredSet {
    /// What is known about `id`. `load` reads the database; it runs only
    /// while nothing has been read yet.
    pub fn standing(&self, id: &str, load: impl FnOnce() -> Result<HashSet<String>, String>) -> Standing {
        let of = |retired: bool| if retired { Standing::Retired } else { Standing::Live };
        {
            let g = self.state.read().unwrap_or_else(|p| p.into_inner());
            if let Some(r) = g.read.as_ref() {
                return of(r.contains(id));
            }
            if let Some(r) = g.changes.get(id) {
                return of(*r);
            }
        }
        match self.fill(load) {
            Ok(()) => {
                let g = self.state.read().unwrap_or_else(|p| p.into_inner());
                of(g.read.as_ref().is_some_and(|r| r.contains(id)))
            }
            Err(e) => {
                crate::log_debug!("[retire] couldn't read who is retired (refusing, not kept): {e}");
                Standing::Unreadable
            }
        }
    }

    /// Is nothing retired, for sure? `false` when it can't be read.
    pub fn none(&self, load: impl FnOnce() -> Result<HashSet<String>, String>) -> bool {
        if let Some(r) = self.state.read().unwrap_or_else(|p| p.into_inner()).read.as_ref() {
            return r.is_empty();
        }
        if let Err(e) = self.fill(load) {
            crate::log_debug!("[retire] couldn't read who is retired (checking everything): {e}");
            return false;
        }
        self.state.read().unwrap_or_else(|p| p.into_inner()).read.as_ref().is_some_and(HashSet::is_empty)
    }

    /// Read, then keep it with every change made meanwhile laid over it.
    fn fill(&self, load: impl FnOnce() -> Result<HashSet<String>, String>) -> Result<(), String> {
        let mut read = load()?;
        let mut g = self.state.write().unwrap_or_else(|p| p.into_inner());
        if g.read.is_none() {
            for (id, retired) in &g.changes {
                if *retired {
                    read.insert(id.clone());
                } else {
                    read.remove(id);
                }
            }
            g.read = Some(read);
        }
        Ok(())
    }

    /// `id` was just retired (`true`), or unretired or removed (`false`),
    /// and that is committed.
    pub fn changed(&self, id: &str, retired: bool) {
        let mut g = self.state.write().unwrap_or_else(|p| p.into_inner());
        g.changes.insert(id.to_string(), retired);
        if let Some(r) = g.read.as_mut() {
            if retired {
                r.insert(id.to_string());
            } else {
                r.remove(id);
            }
        }
    }
}

/// How long the first read waits for a busy database before it gives up
/// (each try waits SQLite's own busy timeout too).
pub const BUSY_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// Run a read, again while the database is only busy, for at most
/// [`BUSY_WAIT`]. Any other error is returned at once.
fn unless_busy<T>(mut read: impl FnMut() -> rusqlite::Result<T>) -> Result<T, String> {
    let until = std::time::Instant::now() + BUSY_WAIT;
    loop {
        match read() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let busy = matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked));
                if !busy || std::time::Instant::now() >= until {
                    return Err(e.to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
}

/// Every retired workspace id.
fn read_retired_ids(conn: &Connection) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT project_id FROM agent_retirements")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// Every retired workspace id, for display and for names (a list that marks
/// them). A failed read lists none; no wake check uses this.
pub fn retired_ids(conn: &Connection) -> HashSet<String> {
    read_retired_ids(conn).unwrap_or_default()
}

/// The first read of `db`. Under tests, a hand-built schema without the
/// table has nothing retired; any other error is an error.
fn load_from(db: &crate::db::DbLock) -> Result<HashSet<String>, String> {
    let r = unless_busy(|| db.read(read_retired_ids));
    #[cfg(any(test, feature = "test-util"))]
    if let Err(e) = &r {
        if e.contains("no such table") {
            return Ok(HashSet::new());
        }
    }
    r
}

/// [`RetiredSet::standing`] of workspace `project_id` on `db`.
pub fn standing_on(db: &crate::db::DbLock, project_id: &str) -> Standing {
    db.retired().standing(project_id, || load_from(db))
}

/// What is known about workspace `project_id`. `Live` when the process has
/// no database (a downstream lib test that never opened one).
pub fn standing(project_id: &str) -> Standing {
    let id = project_id.trim();
    if id.is_empty() {
        return Standing::Live;
    }
    match crate::db::try_shared() {
        Some(db) => standing_on(&db, id),
        None => Standing::Live,
    }
}

/// May nothing wake workspace `project_id`? `true` when it is retired, and
/// when that can't be read ([`Standing::Unreadable`]): a wake check refuses
/// on both. A caller that ends, drops or answers something for good asks
/// [`standing`] instead.
pub fn is_retired(project_id: &str) -> bool {
    standing(project_id) != Standing::Live
}

/// Might any workspace be retired? (The fast exit for checks that would
/// otherwise look a session up.) `true` when it can't be read.
pub fn any_retired() -> bool {
    crate::db::try_shared().is_some_and(|db| !db.retired().none(|| load_from(&db)))
}

/// Record a committed change on the set of the database `conn` belongs to.
fn record(project_id: &str, retired: bool) {
    if let Some(db) = crate::db::try_shared() {
        db.retired().changed(project_id, retired);
    }
}

/// Workspace `project_id`'s registration was removed, and its retirement
/// with it (0348 cascades).
pub fn removed(project_id: &str) {
    record(project_id, false);
}

/// Is the workspace at `path` retired (or can't that be read)? For callers
/// that hold a folder, not an id.
pub fn is_path_retired(path: &str) -> bool {
    if !any_retired() {
        return false;
    }
    match owner_of_path(path) {
        Ok(Some(id)) => is_retired(&id),
        Ok(None) => false,
        Err(_) => true,
    }
}

/// `path` with `.` and `..` resolved, repeated separators collapsed, a
/// trailing separator dropped and `\` read as `/` (no filesystem access).
pub fn lexical_path(path: &str) -> String {
    let p = path.trim().replace('\\', "/");
    let absolute = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|l| *l != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            c => parts.push(c),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// The forms a folder is compared in: lexical, and (when it exists) with
/// its links resolved.
fn path_forms(path: &str) -> Vec<String> {
    let mut out = vec![lexical_path(path)];
    if let Ok(real) = std::fs::canonicalize(path.trim()) {
        let real = real.to_string_lossy().into_owned();
        // Windows: drop the verbatim prefix.
        let real = real.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(real);
        let real = lexical_path(&real);
        if !out.contains(&real) {
            out.push(real);
        }
    }
    out.retain(|f| !f.is_empty() && f != "/");
    out
}

/// [`owner_of_path`], with a failed read as no workspace: for names and
/// display. A wake check asks [`owner_of_path`] and refuses on `Err`.
pub fn project_id_for_path(path: &str) -> Option<String> {
    owner_of_path(path).ok().flatten()
}

/// The project id registered at `path`, or the one whose folder holds
/// `path` (a cwd inside it; the longest such folder). Both sides are
/// compared lexically (`/./`, `//`, `..`, a trailing slash) and with links
/// resolved, so a spelling of the same folder finds the same workspace.
/// `Err`: the registered folders couldn't be read.
pub fn owner_of_path(path: &str) -> Result<Option<String>, String> {
    let p = path.trim().trim_end_matches(['/', '\\']);
    let Some(db) = crate::db::try_shared().filter(|_| !p.is_empty()) else {
        return Ok(None);
    };
    let rows: Vec<(String, String)> = unless_busy(|| {
        db.read(|c| {
            let exact: Option<String> = c
                .query_row("SELECT id FROM projects WHERE path = ?1 OR path = ?2", params![p, format!("{p}/")], |r| r.get(0))
                .optional()?;
            if let Some(id) = exact {
                return Ok(vec![(id, String::new())]);
            }
            let mut stmt = c.prepare("SELECT id, path FROM projects")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            rows.collect()
        })
    })?;
    if let [(id, root)] = rows.as_slice() {
        if root.is_empty() {
            return Ok(Some(id.clone()));
        }
    }
    // Filesystem work happens here, after the database read is done. The
    // path with its links resolved decides when it exists (that is where
    // it really is); else its lexical form. Within one form a longer
    // matching folder is a deeper one.
    let roots: Vec<(String, Vec<String>)> = rows.into_iter().map(|(id, root)| (id, path_forms(&root))).collect();
    let mut wanted = path_forms(p);
    wanted.reverse();
    for w in wanted {
        let mut best: Option<(usize, &str)> = None;
        for (id, forms) in &roots {
            for r in forms {
                let inside = w == *r || (w.len() > r.len() && w.starts_with(r.as_str()) && w.as_bytes()[r.len()] == b'/');
                if inside && best.is_none_or(|(n, _)| r.len() > n) {
                    best = Some((r.len(), id.as_str()));
                }
            }
        }
        if let Some((_, id)) = best {
            return Ok(Some(id.to_string()));
        }
    }
    Ok(None)
}

// ── Rows ─────────────────────────────────────────────────────────────

const ROW: &str = "SELECT project_id, retired_at, retired_by, door, note, successor FROM agent_retirements";

/// One row of [`ROW`]. Every reader strips the note again (a hand-edited
/// row included).
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Retirement> {
    Ok(Retirement {
        project_id: r.get(0)?,
        retired_at: r.get(1)?,
        retired_by: r.get(2)?,
        door: r.get(3)?,
        note: sanitize_note(&r.get::<_, String>(4)?),
        successor: r.get(5)?,
    })
}

/// The retirement row of `project_id`, if retired.
pub fn get(conn: &Connection, project_id: &str) -> Option<Retirement> {
    conn.query_row(&format!("{ROW} WHERE project_id = ?1"), params![project_id], row).optional().ok().flatten()
}

/// Every retirement, by workspace id (the app's lists).
pub fn all(conn: &Connection) -> Result<std::collections::HashMap<String, Retirement>, String> {
    let mut stmt = conn.prepare(ROW).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], row).map_err(|e| e.to_string())?;
    rows.map(|r| r.map(|r| (r.project_id.clone(), r))).collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// [`get`] on the shared database (a read connection).
pub fn retirement(project_id: &str) -> Option<Retirement> {
    crate::db::try_shared()?.read(|c| get(c, project_id))
}

/// Insert the retirement row and its peer snapshot (one transaction), then
/// record it in memory. An existing row is an error (`already_retired`).
pub fn set(conn: &Connection, r: &Retirement, peers: &[String]) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let n = tx
        .execute(
            "INSERT OR IGNORE INTO agent_retirements (project_id, retired_at, retired_by, door, note, successor) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![r.project_id, r.retired_at, r.retired_by, r.door, sanitize_note(&r.note), r.successor],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err("already_retired".to_string());
    }
    for p in peers {
        tx.execute(
            "INSERT OR IGNORE INTO agent_retirement_peers (project_id, peer_id) VALUES (?1, ?2)",
            params![r.project_id, p],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    record(&r.project_id, true);
    Ok(())
}

/// Retired `project_id` was a K5 Admin Agent (its switch is off now).
pub fn mark_admin_agent(conn: &Connection, project_id: &str) -> Result<(), String> {
    conn.execute("UPDATE agent_retirements SET was_admin_agent = 1 WHERE project_id = ?1", params![project_id]).map(|_| ()).map_err(|e| e.to_string())
}

/// Was retired `project_id` a K5 Admin Agent when it was retired?
pub fn was_admin_agent(conn: &Connection, project_id: &str) -> bool {
    conn.query_row("SELECT was_admin_agent FROM agent_retirements WHERE project_id = ?1", params![project_id], |r| r.get::<_, i64>(0))
        .map(|v| v != 0)
        .unwrap_or(false)
}

/// Delete the retirement row and its peer snapshot. `true`: it was retired.
pub fn clear(conn: &Connection, project_id: &str) -> Result<bool, String> {
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    // The cascade drops the peers too; delete them by hand as well, so a
    // connection without `foreign_keys = ON` leaves nothing behind.
    tx.execute("DELETE FROM agent_retirement_peers WHERE project_id = ?1", params![project_id])
        .map_err(|e| e.to_string())?;
    let n = tx
        .execute("DELETE FROM agent_retirements WHERE project_id = ?1", params![project_id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    record(project_id, false);
    Ok(n > 0)
}

/// The floor under every removal of a workspace's registration: its
/// retirement row goes with it (0348 cascades), so a retired workspace is
/// removed only by the Owner. `Err` is `agent_retired: …`.
pub fn removal_floor(conn: &Connection, project_id: &str, owner: bool) -> Result<(), String> {
    if owner {
        return Ok(());
    }
    let read = conn
        .query_row("SELECT 1 FROM agent_retirements WHERE project_id = ?1", params![project_id], |_| Ok(()))
        .optional();
    // Tests: a hand-built schema without the table has nothing retired.
    #[cfg(any(test, feature = "test-util"))]
    let read = match read {
        Err(e) if e.to_string().contains("no such table") => Ok(None),
        r => r,
    };
    let retired = read
        .map_err(|e| format!("{REASON}: couldn't read the retirement ({e}); nothing was removed"))?
        .is_some();
    if retired {
        return Err(format!("{REASON}: this agent is retired; only the Owner can remove it"));
    }
    Ok(())
}

/// The peer ids in `project_id`'s snapshot (sorted).
pub fn snapshot_peers(conn: &Connection, project_id: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare("SELECT peer_id FROM agent_retirement_peers WHERE project_id = ?1 ORDER BY peer_id") else {
        return Vec::new();
    };
    stmt.query_map(params![project_id], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Was `peer_id` able to reach `project_id` when it was retired?
pub fn peer_in_snapshot(conn: &Connection, project_id: &str, peer_id: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM agent_retirement_peers WHERE project_id = ?1 AND peer_id = ?2",
        params![project_id, peer_id],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

// ── Counted refusals ─────────────────────────────────────────────────

/// Refusals waiting for the database lock (this thread held it when they
/// happened). Flushed by the next [`note_refusal`].
static PENDING: std::sync::Mutex<Vec<(String, String, String, i64)>> = std::sync::Mutex::new(Vec::new());

/// Upsert one refusal on `conn` (count + 1, last_at = now).
pub fn note_refusal_on(conn: &Connection, project_id: &str, sender: &str, path: &str, at: i64) -> Result<(), String> {
    let sender: String = sender.chars().filter(|c| !c.is_control()).take(200).collect();
    let sender = if sender.trim().is_empty() { "unknown".to_string() } else { sender };
    conn.execute(
        "INSERT INTO agent_retired_refusals (project_id, sender, path, count, first_at, last_at) \
         VALUES (?1, ?2, ?3, 1, ?4, ?4) \
         ON CONFLICT (project_id, sender, path) DO UPDATE SET count = count + 1, last_at = excluded.last_at",
        params![project_id, sender, path, at],
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Count a refused wake of retired `project_id` by `sender` on `path`.
/// Never fails the caller: a write that can't happen now (this thread holds
/// the database lock) waits for the next call.
pub fn note_refusal(project_id: &str, sender: &str, path: &str) {
    let at = now_ms();
    let Some(db) = crate::db::try_shared() else { return };
    if db.is_owned_by_current_thread() {
        PENDING.lock().unwrap_or_else(|p| p.into_inner()).push((project_id.into(), sender.into(), path.into(), at));
        return;
    }
    let waiting: Vec<_> = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|p| p.into_inner()));
    let conn = db.lock();
    for (p, s, pa, t) in waiting {
        let _ = note_refusal_on(&conn, &p, &s, &pa, t);
    }
    if let Err(e) = note_refusal_on(&conn, project_id, sender, path, at) {
        crate::log_debug!("[agent-retirement] refusal count for {project_id} failed: {e}");
    }
}

/// The counted refusals of `project_id`, newest first.
pub fn refusals(conn: &Connection, project_id: &str) -> Vec<Refusal> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT sender, path, count, first_at, last_at FROM agent_retired_refusals WHERE project_id = ?1 ORDER BY last_at DESC, sender, path",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![project_id], |r| {
        Ok(Refusal { sender: r.get(0)?, path: r.get(1)?, count: r.get(2)?, first_at: r.get(3)?, last_at: r.get(4)? })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

// ── The note and the successor ───────────────────────────────────────

/// Characters a note never carries: bidi overrides and isolates, zero-width
/// characters, the BOM, and the line/paragraph separators.
fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2028}' | '\u{2029}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
    )
}

/// One line of plain text: control characters (newlines and ESC included),
/// bidi overrides and zero-width characters dropped, runs of spaces folded,
/// trimmed. Not cut: [`check_note`] refuses a long one.
pub fn sanitize_note(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut space = false;
    for c in raw.chars() {
        if c.is_control() || is_hidden(c) {
            // A newline or tab reads as a space; everything else goes.
            if matches!(c, '\n' | '\r' | '\t') && !space && !out.is_empty() {
                out.push(' ');
                space = true;
            }
            continue;
        }
        if c.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
                space = true;
            }
            continue;
        }
        out.push(c);
        space = false;
    }
    out.trim().to_string()
}

/// A note for a reader (a federated sender's copy included): sanitized and,
/// if a peer sent a longer one, cut to [`NOTE_MAX`].
pub fn note_for_display(raw: &str) -> String {
    let clean = sanitize_note(raw);
    if clean.chars().count() <= NOTE_MAX {
        clean
    } else {
        let mut s: String = clean.chars().take(NOTE_MAX - 1).collect();
        s.push('…');
        s
    }
}

/// The note to store, or why it is refused (over [`NOTE_MAX`] after
/// cleanup).
pub fn check_note(raw: &str) -> Result<String, String> {
    let clean = sanitize_note(raw);
    let n = clean.chars().count();
    if n > NOTE_MAX {
        return Err(format!("the note is {n} characters; at most {NOTE_MAX} (one line, plain text)"));
    }
    Ok(clean)
}

/// What a successor names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Successor {
    None,
    /// A local handle (lowercase).
    Local(String),
    /// `agent::host` (canonical, lowercase).
    Remote(String),
}

/// A successor's shape: `""`, a handle, or `agent::host`. Never a path, a
/// URL or a UUID. (Whether a local handle exists is the caller's check.)
pub fn parse_successor(raw: &str) -> Result<Successor, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(Successor::None);
    }
    const SHAPE: &str = "a successor is a local agent's handle or agent::host (never a path, URL or id)";
    if s.chars().count() > 200 || s.chars().any(|c| c.is_control() || c.is_whitespace() || is_hidden(c)) {
        return Err(SHAPE.to_string());
    }
    if s.contains("://") || s.starts_with('/') || s.starts_with('~') || s.starts_with('.') || s.contains('\\') {
        return Err(SHAPE.to_string());
    }
    if crate::workspace_session_handles::is_uuid_shape(s) {
        return Err(SHAPE.to_string());
    }
    if s.contains("::") {
        let addr = crate::connections::normalize_remote_addr(s).map_err(|_| SHAPE.to_string())?;
        let (agent, _host) = addr.split_once("::").ok_or_else(|| SHAPE.to_string())?;
        if !is_handle_shape(agent) {
            return Err(SHAPE.to_string());
        }
        return Ok(Successor::Remote(addr));
    }
    if s.contains('/') || s.contains('@') || s.contains(':') {
        return Err(SHAPE.to_string());
    }
    let h = s.to_ascii_lowercase();
    if !is_handle_shape(&h) {
        return Err(SHAPE.to_string());
    }
    Ok(Successor::Local(h))
}

/// `[a-z0-9][a-z0-9._-]*` (at most 64): a handle's shape.
pub fn is_handle_shape(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && s.len() <= 64
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'))
}

/// The `retired{}` object a refusal carries, for the agent named `agent`.
/// `successor_wire` is the successor as the reader should see it (a local
/// one becomes `handle::<this host>` on the federation wire).
pub fn answer_json(agent: &str, r: &Retirement, successor_wire: &str) -> serde_json::Value {
    serde_json::json!({
        "agent": agent,
        "at": r.retired_at,
        "note": sanitize_note(&r.note),
        "successor": successor_wire,
    })
}

/// A date for a hint: `YYYY-MM-DD` (UTC) of unix ms `at`.
pub fn date_of(at: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| at.to_string())
}

/// The one-line hint of a local refusal (no successor reach facts: the
/// caller's daemon adds those).
pub fn hint(agent: &str, r: &Retirement) -> String {
    let mut s = format!("{agent} no longer works here (retired {}).", date_of(r.retired_at));
    let note = sanitize_note(&r.note);
    if !note.is_empty() {
        s.push_str(&format!(" Note: {note}"));
    }
    if !r.successor.is_empty() {
        s.push_str(&format!(" Successor: {}", r.successor));
    }
    s
}

#[cfg(test)]
#[path = "agent_retirement_tests.rs"]
mod tests;
