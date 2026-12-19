//! A migration that may fail without stopping the boot (0359).
//!
//! **The rule for future authors.** Every migration is hard: a failure
//! stops the boot (FATAL), as it always has. A migration may be *soft* only
//! when all of this holds:
//! - at most one migration is soft ([`SOFT`]), and it names every table it
//!   reads or writes ([`Soft::tables`]);
//! - its failure is always soft, wherever it sits in the list: the run goes
//!   past it, so the migrations after it still apply;
//! - no migration after it names one of its tables ([`names_any`]): the
//!   test `no_migration_after_a_soft_one_names_its_tables` fails CI if one
//!   does. At run time such a migration is **skipped** while the soft one
//!   is unapplied (not run, not recorded, logged once) and runs on the
//!   retry once the soft one applies. Skipped, never a hard stop: that
//!   refusal must not become the boot failure softness exists to avoid.
//!   What a skipped migration makes ([`made_by`]) counts as missing too,
//!   so a later one naming that is skipped as well (the chain);
//! - Rust code migrations and boot sweeps (`code_migrations`, run by the
//!   daemon after the SQL list) declare no tables and aren't scanned. One
//!   that touches a soft migration's table must check that table's
//!   readiness first (0359: `hire::deliveries::rule::ready`); none touches
//!   `msg_deliveries` or `pane_commands`;
//! - the code that needs it reads its readiness from the schema on every
//!   call (0359: `hire::deliveries::rule::ready`) and refuses in plain words
//!   while it isn't applied. Code a later release adds on its tables must
//!   do the same;
//! - a test makes it fail, proves the boot comes up, the refusal's words,
//!   and that the retry applies it without a restart.
//!
//! A soft failure is rolled back by the migration's own transaction (and
//! the WAL it grew truncated), logged once per reason ([`log_once`]), kept
//! here ([`soft_failure`]) for the daemon, which tells the owner and
//! retries every minute while it runs ([`retry`]) until every migration is
//! applied. A try costs a free-space read; the table is measured again only
//! after a new row, and after the rebuild itself hit a full disk it isn't
//! tried again until free space grows.

use std::collections::HashMap;
use std::path::Path;
#[cfg(not(test))]
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, Result};

/// A soft migration and the tables it reads or writes.
#[derive(Debug)]
pub struct Soft {
    pub name: &'static str,
    /// Every table its SQL reads or writes (its own work tables aside). No
    /// later migration may name one ([`names_any`]).
    pub tables: &'static [&'static str],
}

/// The soft migration (at most one; see the module's rule). 0359 rebuilds
/// `msg_deliveries` and its backfill reads `pane_commands`.
pub const SOFT: &[Soft] = &[Soft { name: "0359_msg_deliveries_owner", tables: &["msg_deliveries", "pane_commands"] }];

/// A soft migration that isn't applied yet, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftFailure {
    pub name: String,
    pub reason: String,
}

/// After the rebuild itself hit a full disk (not the free-space check):
/// it isn't tried again until free space has grown by [`GROWTH`] past
/// `free`, or, when free space can't be read, until `wait` has passed
/// since `since` (doubling up to [`MAX_WAIT`]). Each try copies the whole
/// table into the WAL; doing that every minute on a full disk is what this
/// stops.
#[derive(Debug, Clone)]
struct Gate {
    free: Option<u64>,
    wait: Duration,
    since: Instant,
}

/// How much free space has to grow past a failed rebuild's before it is
/// tried again.
const GROWTH: u64 = 16_000_000;
const FIRST_WAIT: Duration = Duration::from_secs(120);
const MAX_WAIT: Duration = Duration::from_secs(30 * 60);

/// What a blocked soft migration keeps between tries.
#[derive(Debug, Default)]
struct State {
    failed: Option<SoftFailure>,
    /// `msg_deliveries`' measured bytes, and its `MAX(rowid)` then. While
    /// 0359 is blocked every writer of the table refuses
    /// (`hire::deliveries::rule::ready`), so it isn't measured again (a
    /// scan of every row, under the daemon's write lock) unless a new row
    /// moved `MAX(rowid)`.
    size: Option<(u64, i64)>,
    gate: Option<Gate>,
    /// The last line logged per key, digits left out (a free-space figure
    /// that moves isn't a new reason).
    logged: HashMap<String, String>,
    /// How many times the table was measured (the tests read it).
    measured: u32,
    #[cfg(test)]
    lines: Vec<String>,
    #[cfg(test)]
    clock: Duration,
}

#[cfg(not(test))]
static STATE: Mutex<Option<State>> = Mutex::new(None);

// k2-core's tests: each thread its own. A test's own database runs every
// migration, and a concurrent test's run of 0359 must not clear what
// another test's failed run left.
#[cfg(test)]
thread_local! {
    static STATE: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(STATE.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(State::default))
}

#[cfg(test)]
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|m| f(m.borrow_mut().get_or_insert_with(State::default)))
}

fn now() -> Instant {
    #[cfg(test)]
    {
        Instant::now() + with_state(|s| s.clock)
    }
    #[cfg(not(test))]
    {
        Instant::now()
    }
}

/// The soft migration the last run left unapplied, if any.
pub fn soft_failure() -> Option<SoftFailure> {
    with_state(|s| s.failed.clone())
}

pub(crate) fn soft(name: &str) -> Option<&'static Soft> {
    SOFT.iter().find(|s| s.name == name)
}

pub(crate) fn is_soft(name: &str) -> bool {
    soft(name).is_some()
}

/// The identifiers in `sql`, lowercased: runs of letters, digits and `_`
/// (quotes, brackets, `main.` and comments fall away; comments' words
/// count too, so a mention in one is a false alarm, never a miss).
fn idents(sql: &str) -> impl Iterator<Item = String> + '_ {
    sql.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(str::to_ascii_lowercase)
}

/// The first of `tables` that `sql` names, if any (case-insensitive, by
/// whole identifier, comments included).
pub fn names_any<T: AsRef<str>>(sql: &str, tables: &[T]) -> Option<String> {
    let words: std::collections::HashSet<String> = idents(sql).collect();
    tables.iter().map(|t| t.as_ref().to_ascii_lowercase()).find(|t| words.contains(t))
}

/// What a migration's SQL makes or changes: the name after `CREATE
/// [TEMP|UNIQUE|VIRTUAL] TABLE|VIEW|INDEX|TRIGGER [IF NOT EXISTS]` and after
/// `ALTER TABLE`. When it is skipped for a soft migration these are missing
/// too, so a later migration naming one is skipped as well (the chain).
pub(crate) fn made_by(sql: &str) -> Vec<String> {
    let words: Vec<String> = idents(sql).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i].as_str();
        let start = match w {
            "create" => {
                let mut j = i + 1;
                while j < words.len() && matches!(words[j].as_str(), "temp" | "temporary" | "unique" | "virtual") {
                    j += 1;
                }
                (j < words.len() && matches!(words[j].as_str(), "table" | "view" | "index" | "trigger")).then_some(j + 1)
            }
            "alter" => (words.get(i + 1).map(String::as_str) == Some("table")).then_some(i + 2),
            _ => None,
        };
        if let Some(mut j) = start {
            if words.get(j).map(String::as_str) == Some("if") {
                j += 3; // if not exists
            }
            if matches!(words.get(j).map(String::as_str), Some("main" | "temp")) && j + 1 < words.len() {
                j += 1;
            }
            if let Some(name) = words.get(j) {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            i = j;
        }
        i += 1;
    }
    out
}

pub(crate) fn set(failure: Option<SoftFailure>) {
    with_state(|s| {
        if failure.is_none() {
            // Applied: nothing kept for it.
            s.size = None;
            s.gate = None;
        }
        s.failed = failure;
    });
}

/// Log `line` under `key` once: again only when the line, its digits left
/// out, changes (not every minute onto a full disk).
pub fn log_once(key: &str, line: &str) {
    let shape: String = line.chars().filter(|c| !c.is_ascii_digit()).collect();
    let fresh = with_state(|s| {
        if s.logged.get(key) == Some(&shape) {
            return false;
        }
        s.logged.insert(key.to_owned(), shape);
        #[cfg(test)]
        s.lines.push(line.to_owned());
        true
    });
    if fresh {
        crate::log_debug!("{line}");
        eprintln!("{line}");
    }
}

/// `key` is fine again: its next failure is logged.
pub(crate) fn log_clear(key: &str) {
    with_state(|s| {
        s.logged.remove(key);
    });
}

/// Before a soft migration that rebuilds a table: is there room? About
/// twice the table's size (the copy and its indexes) plus the WAL. Too
/// little is a soft failure with that reason, cheaper and clearer than
/// filling the disk and rolling back. Unknown (an in-memory database, a
/// probe that fails) never blocks. After the rebuild itself hit a full
/// disk, it waits for free space to grow ([`Gate`]).
pub(crate) fn preflight(conn: &Connection, name: &str) -> Result<()> {
    if name != "0359_msg_deliveries_owner" {
        return Ok(());
    }
    let path = conn.path().filter(|p| !p.is_empty()).map(Path::new);
    let free = path.and_then(crate::disk_guard::probe).map(|f| f.free_bytes);
    let gate = with_state(|s| s.gate.clone());
    if let Some(g) = gate {
        let waiting = match (g.free, free) {
            (Some(was), Some(now_free)) => now_free < was.saturating_add(GROWTH),
            _ => now() < g.since + g.wait,
        };
        if waiting {
            let reason = soft_failure().map(|f| f.reason).unwrap_or_else(|| "the disk was full".to_owned());
            return Err(disk_full(reason));
        }
    }
    let Some(path) = path else { return Ok(()) };
    let table = table_bytes_cached(conn)?;
    let wal = std::fs::metadata(format!("{}-wal", path.display())).map(|m| m.len()).unwrap_or(0);
    let need = table.saturating_mul(2).saturating_add(wal);
    let Some(free) = free else { return Ok(()) };
    if free < need {
        return Err(disk_full(format!(
            "not enough free disk space to upgrade the message log: it needs about {} MB, and {} MB is free",
            need.div_ceil(1_000_000),
            free / 1_000_000
        )));
    }
    Ok(())
}

/// The rebuild itself failed (its transaction rolled back). Its pages may
/// have grown the WAL file, which a rollback doesn't shrink: truncate it.
/// A full disk closes the [`Gate`] until free space grows.
pub(crate) fn rebuild_failed(conn: &Connection, name: &str, e: &rusqlite::Error) {
    if !is_soft(name) {
        return;
    }
    if let Err(e) = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())) {
        crate::log_debug!("[db] WAL not truncated after {name} rolled back: {e}");
    }
    if !matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::DiskFull) {
        return;
    }
    let free = conn.path().filter(|p| !p.is_empty()).and_then(|p| crate::disk_guard::probe(Path::new(p))).map(|f| f.free_bytes);
    let at = now();
    with_state(|s| {
        let wait = s.gate.as_ref().map_or(FIRST_WAIT, |g| (g.wait * 2).min(MAX_WAIT));
        s.gate = Some(Gate { free, wait, since: at });
    });
}

/// `msg_deliveries`' bytes, measured again only when a row was added since
/// ([`State::size`]).
fn table_bytes_cached(conn: &Connection) -> Result<u64> {
    let top: i64 = conn.query_row("SELECT COALESCE(MAX(rowid), 0) FROM msg_deliveries", [], |r| r.get(0))?;
    if let Some((bytes, at)) = with_state(|s| s.size) {
        if at == top {
            return Ok(bytes);
        }
    }
    let bytes = table_bytes(conn, "msg_deliveries")?;
    with_state(|s| {
        s.size = Some((bytes, top));
        s.measured += 1;
    });
    Ok(bytes)
}

/// The bytes a table's rows hold (every column's length, plus a little per
/// row for the record header and the b-tree).
fn table_bytes(conn: &Connection, table: &str) -> Result<u64> {
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |r| r.get(0))?
        .collect::<Result<_>>()?;
    if cols.is_empty() {
        return Ok(0);
    }
    let sum: Vec<String> = cols.iter().map(|c| format!("COALESCE(length(CAST(\"{c}\" AS BLOB)), 0)")).collect();
    let sql = format!("SELECT COALESCE(SUM({} + 40), 0) FROM \"{table}\"", sum.join(" + "));
    conn.query_row(&sql, [], |r| r.get::<_, i64>(0)).map(|n| n.max(0) as u64)
}

fn disk_full(msg: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error { code: ErrorCode::DiskFull, extended_code: 13 }, Some(msg))
}

/// What a retry found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    /// Every migration was applied already.
    NothingPending,
    /// Every migration is applied now (the name: the soft one, if it was
    /// pending).
    Applied(String),
    /// The soft migration is still failing, and why.
    StillFailing(SoftFailure),
    /// The soft migration is applied (messages work again, its backfill of
    /// Postal rows ran), but `name`, a migration skipped while it was
    /// blocked, failed: retried at the next tick.
    OthersPending { name: String, reason: String },
}

/// Run the migrations again (the daemon's retry, every minute while any is
/// unapplied, with no restart). Read from `_migrations`, not from
/// [`soft_failure`]: nothing is pending only when every migration of the
/// list is applied. A migration skipped because it names the soft one's
/// tables runs in this same run once the soft one applies.
pub fn retry(conn: &Connection) -> Result<Retry> {
    retry_with(conn, super::MIGRATIONS_BY_HAND)
}

/// [`retry`] over `list` (a test gives its own).
pub(crate) fn retry_with(conn: &Connection, list: &[(&str, &str)]) -> Result<Retry> {
    let first_pending = |conn: &Connection| -> Result<Option<String>> {
        for (name, _) in list {
            let applied: bool = conn.query_row("SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1", [name], |r| r.get(0))?;
            if !applied {
                return Ok(Some((*name).to_owned()));
            }
        }
        Ok(None)
    };
    let soft_pending = |conn: &Connection| -> Result<Option<&'static str>> {
        for soft in SOFT {
            let applied: bool = conn.query_row("SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1", [soft.name], |r| r.get(0))?;
            if !applied {
                return Ok(Some(soft.name));
            }
        }
        Ok(None)
    };
    let Some(first) = first_pending(conn)? else { return Ok(Retry::NothingPending) };
    let target = soft_pending(conn)?.map(str::to_owned).unwrap_or(first);
    let ran = super::run_list_and_fill(conn, list);
    if let Some(name) = soft_pending(conn)? {
        ran?;
        return Ok(Retry::StillFailing(soft_failure().unwrap_or(SoftFailure { name: name.to_owned(), reason: "not applied".to_owned() })));
    }
    match first_pending(conn)? {
        None => {
            let line = format!("[db] migration {target} applied on retry: the message log works again");
            crate::log_debug!("{line}");
            eprintln!("{line}");
            Ok(Retry::Applied(target))
        }
        Some(name) => {
            // The soft one applied and something after it failed, so the run
            // stopped before its own fill of Postal rows: fill them now (once
            // it is applied, messages need them).
            if let Err(e) = crate::hire::deliveries::rule::fill_postal_states(conn) {
                crate::log_debug!("[db] Postal rows with no state not filled: {e}");
            }
            let reason = match ran {
                Err(rusqlite::Error::SqliteFailure(_, Some(msg))) => msg,
                Err(e) => e.to_string(),
                Ok(()) => "not applied".to_owned(),
            };
            Ok(Retry::OthersPending { name, reason })
        }
    }
}

/// Test hooks.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// How many times `msg_deliveries` was measured on this thread.
    pub(crate) fn measured() -> u32 {
        with_state(|s| s.measured)
    }

    /// The lines [`log_once`] logged on this thread.
    pub(crate) fn lines() -> Vec<String> {
        with_state(|s| s.lines.clone())
    }

    /// Move this thread's clock on.
    pub(crate) fn advance(d: Duration) {
        with_state(|s| s.clock += d);
    }
}
