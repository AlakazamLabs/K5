//! `auth.users.last_sign_in_at`, kept in step with each sign-in.
//!
//! The store's record of sign-ins ([`skin::profile::last_sign_in`]) is the
//! truth; this copies it: every 2 s ([`round`], a thread of its own), the
//! people who signed in since, in portions of [`PORTION`] by id, as an
//! UPDATE of those rows. A portion is taken off the list only once it is
//! written. A database that fails keeps its people waiting and is tried
//! again after a pause ([`Pauses`]). The list can't outgrow the App's users:
//! it holds each once.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use k2_core::skin;

use super::pauses::Pauses;
use crate::sql::compat_ops;

/// People written in one statement.
pub(crate) const PORTION: usize = 500;
/// A database's share of one round: the rest of its people wait for the next.
const SHARE: Duration = Duration::from_secs(5);
static PAUSES: Pauses = Pauses::new(Duration::from_secs(5), Duration::from_secs(15 * 60));
/// Per database: the people whose sign-in isn't in `auth.users` yet.
static WAITING: Mutex<BTreeMap<String, BTreeSet<String>>> = Mutex::new(BTreeMap::new());

/// The Apps on one database: its owner's workspace and their services.
struct Database {
    project: String,
    services: Vec<String>,
}

fn waiting() -> MutexGuard<'static, BTreeMap<String, BTreeSet<String>>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn databases() -> Result<BTreeMap<String, Database>, String> {
    let mut dbs: BTreeMap<String, Database> = BTreeMap::new();
    for s in super::door_config::all()? {
        let h = k2_core::db::shared();
        let c = h.lock();
        if let Some(app) = k2_core::deploy::store::get_app(&c, &s.config.app_id).map_err(|e| e.to_string())? {
            let d = dbs.entry(s.config.database).or_insert_with(|| Database { project: app.owner_workspace.clone(), services: Vec::new() });
            d.services.push(app.service_id);
        }
    }
    Ok(dbs)
}

/// One round: the new sign-ins go on their databases' lists, then each
/// database that isn't paused gets its share.
pub(crate) fn round() {
    let new = skin::profile::take_sign_ins();
    if new.is_empty() && waiting().is_empty() {
        return;
    }
    let dbs = match databases() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[compat] sign-ins: {e}");
            return skin::profile::put_back_sign_ins(new);
        }
    };
    PAUSES.keep(|db| dbs.contains_key(db));
    let due: Vec<String> = {
        let mut w = waiting();
        w.retain(|db, _| dbs.contains_key(db));
        for (app, person) in new.into_iter().filter(|(_, p)| uuid::Uuid::parse_str(p).is_ok()) {
            for (db, _) in dbs.iter().filter(|(_, d)| d.services.contains(&app)) {
                w.entry(db.clone()).or_default().insert(person.clone());
            }
        }
        w.keys().cloned().collect()
    };
    for db in PAUSES.ready(due) {
        let started = Instant::now();
        match share(&db, &dbs[&db], started) {
            Ok(()) => {
                if PAUSES.worked(&db) {
                    eprintln!("[compat] {db}: auth.users: last sign-ins written again");
                }
            }
            Err(e) => {
                if let Some(pause) = PAUSES.failed(&db, started.elapsed()) {
                    let left = waiting().get(&db).map_or(0, BTreeSet::len);
                    eprintln!(
                        "[compat] {db}: auth.users: {left} last sign-in(s) not written, tried again from {} s on: {}",
                        pause.as_secs(),
                        without_addresses(&e)
                    );
                }
            }
        }
    }
}

/// `db`'s portions, one after the other, until none is left or its share of
/// the round is used up.
fn share(db: &str, d: &Database, started: Instant) -> Result<(), String> {
    while started.elapsed() < SHARE {
        let portion: Vec<String> = waiting().get(db).map(|w| w.iter().take(PORTION).cloned().collect()).unwrap_or_default();
        if portion.is_empty() {
            waiting().remove(db);
            return Ok(());
        }
        // A full write of this database is under way: the next round.
        let turn = super::users_sync::turn(db);
        let Some(_turn) = turn.lock.try_lock() else { return Ok(()) };
        let rows = skin::profile::last_sign_ins(&d.services, &portion)?;
        if !rows.is_empty() {
            let secrets = crate::sql::secrets::FileSecretStore::default();
            compat_ops::write_last_sign_ins(crate::sql::routes::current_ops(), &secrets, &d.project, db, &rows).map_err(|e| e.hint().to_string())?;
        }
        if let Some(w) = waiting().get_mut(db) {
            portion.iter().for_each(|p| _ = w.remove(p));
        }
    }
    Ok(())
}

/// Postgres's words for the log: its first line (the detail can quote a
/// whole row), with no email address in it.
pub(crate) fn without_addresses(s: &str) -> String {
    let line = s.lines().next().unwrap_or_default();
    let words = line.split_inclusive(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '"' | '\'' | '<' | '>' | '=' | ':'));
    words
        .map(|w| {
            if !w.contains('@') {
                return w.to_string();
            }
            let end = w.chars().last().filter(|c| !c.is_alphanumeric() && *c != '@');
            format!("<address>{}", end.map(String::from).unwrap_or_default())
        })
        .collect()
}

/// Tests: no pause left from an earlier failure.
#[cfg(test)]
pub(crate) fn forget_pauses(db: &str) {
    PAUSES.worked(db);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_in_the_log_names_no_address() {
        let e = "ERROR:  no row for ann.lee@example.com (mail=cy@example.com)\nDETAIL:  Failing row contains (1, Ann Lee, Bo@Example.com).";
        assert_eq!(without_addresses(e), "ERROR:  no row for <address> (mail=<address>)");
        assert_eq!(without_addresses("no person in it"), "no person in it");
    }
}
