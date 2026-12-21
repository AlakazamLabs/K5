//! What a `--remove-unknown` under way is doing, for `compat status` and
//! the command that waits for it: a dump of a large database and a delete
//! that cascades take minutes, and a lock someone else holds takes as long
//! as they like.
//!
//! One at a time in a database, and meanwhile ([`held`]) nobody becomes a
//! user of an App there, by an import ([`importing`]) or a grant
//! ([`adding_user`]), whether its layer is on or switched off: someone who
//! did while their rows are being deleted would be a user without them. Nor
//! does a dump go back into it, or an App's layer there change. All of this is in memory, so a daemon that starts again
//! knows of no removal; the statement ends with its connection
//! (`compat_ops::removal_sql`), so there is none either.

use std::collections::BTreeMap;
use std::sync::{Mutex, RwLock, RwLockReadGuard};
use std::time::Instant;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value as J};

use crate::sql::compat_ops;

struct Step {
    /// The App it is for.
    app: String,
    says: String,
    /// When this step began, and when the removal did.
    since: Instant,
    started: Instant,
}

/// By database: one removal in each at a time, whichever of its Apps asked.
static RUNNING: Mutex<BTreeMap<String, Step>> = Mutex::new(BTreeMap::new());

fn running() -> std::sync::MutexGuard<'static, BTreeMap<String, Step>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// One removal, until it is dropped (by database).
pub(super) struct Removal(String);

impl Removal {
    /// `Err`: one is under way in `db` already, for this App or another.
    pub(super) fn start(app_id: &str, db: &str) -> Result<Removal, String> {
        let mut all = running();
        if let Some(s) = all.get(db) {
            return Err(format!("people are being removed from {db} already ({CLI_NAME} app compat status {} says how far it is)", s.app));
        }
        all.insert(db.to_string(), Step { app: app_id.to_string(), says: "starting".into(), since: Instant::now(), started: Instant::now() });
        Ok(Removal(db.to_string()))
    }

    pub(super) fn step(&self, says: &str) {
        if let Some(s) = running().get_mut(&self.0) {
            (s.says, s.since) = (says.to_string(), Instant::now());
        }
    }
}

/// Why nothing may add users to `db`, put a dump back into it, change its
/// layer or drop it now: a removal of people is under way in it. The delete runs
/// outside the database's turn for as long as an hour, and whoever became a
/// user meanwhile could be among those it deletes.
pub(crate) fn held(db: &str) -> Option<String> {
    let all = running();
    let s = all.get(db)?;
    let ago = match s.started.elapsed().as_secs() / 60 {
        0 => "less than a minute".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    };
    Some(format!(
        "a removal of people {PRODUCT_NAME} doesn't know has been running in {db} for {ago}, and nobody becomes a user of an App there, \
         nor does a dump go back into it, nor is it dropped, until it is done: try again then ({CLI_NAME} app compat status {} shows how far it is)",
        s.app
    ))
}

/// The database of the App's layer, switched on or off.
fn database_of(app_id: &str) -> Result<Option<String>, String> {
    if let Some(s) = super::door_config::load(app_id)? {
        return Ok(Some(s.config.database));
    }
    Ok(super::door_config::kept(app_id)?.map(|k| k.stored.config.database))
}

/// [`held`] for the App's database, its layer switched on or off.
pub(crate) fn held_for_app(app_id: &str) -> Result<Option<String>, String> {
    Ok(database_of(app_id)?.and_then(|db| held(&db)))
}

/// `then`, for a change that makes someone a user of the App behind
/// `service_id` (a grant), in its database's turn: the removal looks at who
/// is there in it too, so either it sees them or they wait. `Err`: why not
/// now.
pub(crate) fn adding_user<T>(service_id: &str, then: impl FnOnce() -> T) -> Result<T, String> {
    let app = {
        let h = k2_core::db::shared();
        let c = h.lock();
        k2_core::deploy::store::get_app_by_service(&c, service_id).map_err(|e| e.to_string())?
    };
    let Some(db) = app.map(|a| database_of(&a.app_id)).transpose()?.flatten() else { return Ok(then()) };
    let turn = super::users_sync::turn(&db);
    let _turn = turn.lock.lock();
    match held(&db) {
        Some(why) => Err(why),
        None => Ok(then()),
    }
}

/// [`adding_user`] for a grant of `kind=app` (`is_app`), or `then`.
pub(crate) fn granting<T>(is_app: bool, service_id: &str, then: impl FnOnce() -> T) -> Result<T, Busy> {
    if !is_app {
        return Ok(then());
    }
    adding_user(service_id, then).map_err(Busy)
}

/// Why a grant waits: someone who became the App's user while a removal
/// deletes people from its database could be among them.
pub(crate) struct Busy(String);

impl Busy {
    /// 423 `removal_running`, and why.
    pub(crate) fn response(&self) -> crate::cli_response::CliResponse {
        crate::apps::routes::refusal_response(&crate::apps::routes::no(super::routes::codes::REMOVAL_RUNNING, 423, self.0.clone()))
    }
}

/// Held for reading by each import that writes.
static IMPORTS: RwLock<()> = RwLock::new(());

/// For an import into `app_id` that writes, held until it has: or why not.
/// Its layer switched off counts: its people are in that database too.
pub(crate) fn importing(app_id: &str) -> Result<RwLockReadGuard<'static, ()>, String> {
    let import = IMPORTS.read().unwrap_or_else(|e| e.into_inner());
    match held_for_app(app_id)? {
        Some(why) => Err(why),
        None => Ok(import),
    }
}

/// Waits for the imports that began before the removal did; later ones are
/// refused. Not in a database's turn: an import may wait for that.
pub(super) fn after_imports() {
    drop(IMPORTS.write().unwrap_or_else(|e| e.into_inner()));
}

impl Drop for Removal {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// `{says, seconds}` of the App's removal under way. `says` changes only
/// when what it does or waits for does.
pub(super) fn under_way(app_id: &str) -> Option<J> {
    let (db, says, secs) = running().iter().find(|(_, s)| s.app == app_id).map(|(db, s)| (db.clone(), s.says.clone(), s.since.elapsed().as_secs()))?;
    // Asked with the list free: the answer comes from Postgres.
    let waits = compat_ops::removal_waits_for(crate::sql::routes::current_ops(), &db).unwrap_or_default();
    Some(json!({ "says": waits.unwrap_or(says), "seconds": secs }))
}
