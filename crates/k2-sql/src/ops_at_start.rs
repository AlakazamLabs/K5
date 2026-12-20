//! K2's setup of the databases that are there when it starts: once each, with
//! short limits, so that a start never waits for one. What couldn't be done
//! is tried again every minute.

use super::{ensure_k2_helpers_db_noted, OpsError};
use crate::sysops::SystemOps;
use k2_core::brand::PRODUCT_NAME;

/// What a start allows each statement on a database: it never waits for one.
/// Someone may hold what has to change, or the server may be busy.
const AT_START_SQL: &str = "SET lock_timeout = '2s';\nSET statement_timeout = '5s';\n";

thread_local! {
    static LIMITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Every superuser session `f` opens on this thread gets [`AT_START_SQL`].
pub(crate) fn with_short_limits<R>(f: impl FnOnce() -> R) -> R {
    struct Off(bool);
    impl Drop for Off {
        fn drop(&mut self) {
            LIMITS.with(|l| l.set(self.0));
        }
    }
    let _off = Off(LIMITS.with(|l| l.replace(true)));
    f()
}

pub(super) fn short_limits() -> bool {
    LIMITS.with(std::cell::Cell::get)
}

/// `sql` with the limits in front, when they count.
pub(super) fn limited(sql: Option<&[u8]>) -> Option<Vec<u8>> {
    short_limits().then(|| [AT_START_SQL.as_bytes(), sql.unwrap_or_default()].concat())
}

/// The databases the last pass couldn't seal, by id, for [`seal_left_over`].
fn not_sealed() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<String>> {
    static S: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());
    S.lock().unwrap_or_else(|e| e.into_inner())
}

/// Boot pass: databases created before the seal (e.g. live boxes) get the
/// k2 helpers + seal once. One line per database; never fatal. Each one is
/// sealed on the cluster its record names: after a move the same
/// name also exists as the kept source in the old cluster
/// (`ALLOW_CONNECTIONS false`), which this never touches.
pub fn seal_existing_databases(ops: &dyn SystemOps) -> Vec<String> {
    // Role steps the last daemon was in the middle of come first: the
    // setup below reads K2's record of the roles.
    let settled = crate::db_roles::settle::at_start(ops, &crate::secrets::FileSecretStore::default());
    let mut lines = settled;
    lines.extend(databases(None).iter().map(|(id, name)| seal_or_later(ops, id, name)));
    lines
}

/// Each minute after that: the ones that were moving, busy or didn't
/// answer. Only one that is sealed now is worth a line.
pub fn seal_left_over(ops: &dyn SystemOps) -> Vec<String> {
    let again = not_sealed().clone();
    if again.is_empty() {
        return Vec::new();
    }
    let there = databases(Some(&again));
    // A database that was dropped since needs nothing more.
    not_sealed().retain(|id| there.iter().any(|(l, _)| l == id));
    there.iter().map(|(id, name)| seal_or_later(ops, id, name)).filter(|l| !l.contains(": not sealed")).collect()
}

/// Databases that aren't dropped: id and name.
fn databases(only: Option<&std::collections::BTreeSet<String>>) -> Vec<(String, String)> {
    let all: Vec<(String, String)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.prepare("SELECT id, name FROM sql_databases WHERE status != 'dropped'")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default()
    };
    all.into_iter().filter(|(id, _)| only.is_none_or(|o| o.contains(id))).collect()
}

/// [`seal_one`], or, while the database moves to another Postgres, later.
fn seal_or_later(ops: &dyn SystemOps, id: &str, name: &str) -> String {
    if crate::pgmove::maint::moving(name) || crate::pgmove::dual_k2::running(name) {
        not_sealed().insert(id.to_string());
        return format!("{name}: not sealed, it is moving to another Postgres; {PRODUCT_NAME} tries again in a minute");
    }
    seal_one(ops, id, name)
}

/// One database's setup, with short limits and only when nothing else runs
/// on it: the setup reads K2's records and then sets rights from them, so no
/// role step or grant may come in between. One that can't be done now is
/// left for [`seal_left_over`].
fn seal_one(ops: &dyn SystemOps, id: &str, name: &str) -> String {
    let done = crate::switch::DbBusy::take(name)
        .map_err(|_| OpsError::Refused("busy", "another change is running on it".into()))
        .and_then(|_busy| {
            // A move may have begun since the database was listed.
            super::refuse_if_moving(name)?;
            with_short_limits(|| {
                let cl = crate::cluster::for_database(id, name).map_err(OpsError::NotReady)?;
                ensure_k2_helpers_db_noted(ops, Some(id), name, &cl, true)
            })
        });
    match done {
        Ok(note) => {
            not_sealed().remove(id);
            note.map_or_else(|| format!("{name}: sealed"), |n| format!("{name}: sealed ({n})"))
        }
        Err(e) => {
            not_sealed().insert(id.to_string());
            format!("{name}: not sealed, {}; {PRODUCT_NAME} tries again in a minute", e.hint())
        }
    }
}
