//! A migration that may fail without stopping the boot (0359).
//!
//! **The rule for future authors.** Every migration is hard: a failure
//! stops the boot (FATAL), as it always has. A migration may be *soft* only
//! when all of this holds:
//! - at most one migration is soft ([`SOFT`]);
//! - it may fail softly only when it is the **last pending** migration of
//!   the run: with any later migration still pending, its failure stops the
//!   boot like any other (a later migration never runs past it, even an
//!   "independent" one);
//! - the code that needs it reads its readiness from the schema on every
//!   call (0359: `hire::deliveries::rule::ready`) and refuses in plain words
//!   while it isn't applied;
//! - a test makes it fail, proves the boot comes up, the refusal's words,
//!   and that the retry applies it without a restart.
//!
//! A soft failure is rolled back by the migration's own transaction, logged
//! once, kept here ([`soft_failure`]) for the daemon, which tells the owner
//! and retries every minute ([`retry`]).

use std::path::Path;
#[cfg(not(test))]
use std::sync::Mutex;

use rusqlite::{Connection, ErrorCode, Result};

/// The soft migration (at most one; see the module's rule).
pub const SOFT: &[&str] = &["0359_msg_deliveries_owner"];

/// A soft migration that isn't applied yet, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoftFailure {
    pub name: String,
    pub reason: String,
}

#[cfg(not(test))]
static FAILED: Mutex<Option<SoftFailure>> = Mutex::new(None);

// k2-core's tests: each thread its own. A test's own database runs every
// migration, and a concurrent test's run of 0359 must not clear what
// another test's failed run left.
#[cfg(test)]
thread_local! {
    static FAILED: std::cell::RefCell<Option<SoftFailure>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn with_failed<R>(f: impl FnOnce(&mut Option<SoftFailure>) -> R) -> R {
    f(&mut FAILED.lock().unwrap_or_else(|p| p.into_inner()))
}

#[cfg(test)]
fn with_failed<R>(f: impl FnOnce(&mut Option<SoftFailure>) -> R) -> R {
    FAILED.with(|m| f(&mut m.borrow_mut()))
}

/// The soft migration the last run left unapplied, if any.
pub fn soft_failure() -> Option<SoftFailure> {
    with_failed(|f| f.clone())
}

pub(crate) fn is_soft(name: &str) -> bool {
    SOFT.contains(&name)
}

pub(crate) fn set(failure: Option<SoftFailure>) {
    with_failed(|f| *f = failure);
}

/// Before a soft migration that rebuilds a table: is there room? About
/// twice the table's size (the copy and its indexes) plus the WAL. Too
/// little is a soft failure with that reason, cheaper and clearer than
/// filling the disk and rolling back. Unknown (an in-memory database, a
/// probe that fails) never blocks.
pub(crate) fn preflight(conn: &Connection, name: &str) -> Result<()> {
    if name != "0359_msg_deliveries_owner" {
        return Ok(());
    }
    let Some(path) = conn.path().filter(|p| !p.is_empty()).map(Path::new) else { return Ok(()) };
    let table = table_bytes(conn, "msg_deliveries")?;
    let wal = std::fs::metadata(format!("{}-wal", path.display())).map(|m| m.len()).unwrap_or(0);
    let need = table.saturating_mul(2).saturating_add(wal);
    let Some(free) = crate::disk_guard::probe(path).map(|f| f.free_bytes) else { return Ok(()) };
    if free < need {
        return Err(disk_full(format!(
            "not enough free disk space to upgrade the message log: it needs about {} MB, and {} MB is free",
            need.div_ceil(1_000_000),
            free / 1_000_000
        )));
    }
    Ok(())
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

/// Is any migration after index `i` (through `last`) still pending?
pub(crate) fn later_pending(conn: &Connection, list: &[(&str, &str)], i: usize, last: Option<&str>) -> Result<bool> {
    if last == Some(list[i].0) {
        return Ok(false);
    }
    for (name, _) in &list[i + 1..] {
        let applied: bool = conn.query_row("SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1", [name], |r| r.get(0))?;
        if !applied {
            return Ok(true);
        }
        if last == Some(*name) {
            break;
        }
    }
    Ok(false)
}

/// What a retry found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    /// Nothing was pending.
    NothingPending,
    /// It applied now.
    Applied(String),
    /// Still failing, and why.
    StillFailing(SoftFailure),
}

/// Run the migrations again (the daemon's retry, every minute while a soft
/// migration is unapplied). Read from `_migrations`, not from
/// [`soft_failure`]. Any other error is returned as is.
pub fn retry(conn: &Connection) -> Result<Retry> {
    let pending = |conn: &Connection| -> Result<Option<&'static str>> {
        for name in SOFT {
            let applied: bool = conn.query_row("SELECT COUNT(*) > 0 FROM _migrations WHERE name = ?1", [name], |r| r.get(0))?;
            if !applied {
                return Ok(Some(*name));
            }
        }
        Ok(None)
    };
    let Some(name) = pending(conn)? else { return Ok(Retry::NothingPending) };
    super::run_migrations(conn)?;
    Ok(match pending(conn)? {
        None => {
            crate::log_debug!("[db] migration {name} applied on retry: the message log works again");
            eprintln!("[db] migration {name} applied on retry: the message log works again");
            Retry::Applied(name.to_owned())
        }
        Some(_) => Retry::StillFailing(soft_failure().unwrap_or(SoftFailure { name: name.to_owned(), reason: "not applied".to_owned() })),
    })
}
