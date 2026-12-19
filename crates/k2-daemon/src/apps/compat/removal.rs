//! What a `--remove-unknown` under way is doing, for `compat status` and
//! the command that waits for it: a dump of a large database and a delete
//! that cascades take minutes, and a lock someone else holds takes as long
//! as they like.
//!
//! Meanwhile nobody is imported into an App of that database ([`importing`]):
//! someone imported while their rows are being deleted would come back as a
//! user without them. All of this is in memory, so a daemon that starts again
//! knows of no removal; the statement ends with its connection
//! (`compat_ops::removal_sql`), so there is none either.

use std::collections::BTreeMap;
use std::sync::{Mutex, RwLock, RwLockReadGuard};
use std::time::Instant;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use serde_json::{json, Value as J};

use crate::sql::compat_ops;

struct Step {
    db: String,
    says: String,
    /// When this step began, and when the removal did.
    since: Instant,
    started: Instant,
}

/// By App.
static RUNNING: Mutex<BTreeMap<String, Step>> = Mutex::new(BTreeMap::new());

fn running() -> std::sync::MutexGuard<'static, BTreeMap<String, Step>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// One removal, until it is dropped.
pub(super) struct Removal(String);

impl Removal {
    /// None: the App has one under way.
    pub(super) fn start(app_id: &str, db: &str) -> Option<Removal> {
        let mut all = running();
        if all.contains_key(app_id) {
            return None;
        }
        all.insert(app_id.to_string(), Step { db: db.to_string(), says: "starting".into(), since: Instant::now(), started: Instant::now() });
        Some(Removal(app_id.to_string()))
    }

    pub(super) fn step(&self, says: &str) {
        if let Some(s) = running().get_mut(&self.0) {
            (s.says, s.since) = (says.to_string(), Instant::now());
        }
    }
}

/// Held for reading by each import that writes.
static IMPORTS: RwLock<()> = RwLock::new(());

/// For an import into `app_id` that writes, held until it has: or why not.
pub(crate) fn importing(app_id: &str) -> Result<RwLockReadGuard<'static, ()>, String> {
    let import = IMPORTS.read().unwrap_or_else(|e| e.into_inner());
    // Another App on the same database counts: its people are there too.
    let db = super::door_config::load(app_id)?.map(|s| s.config.database);
    let all = running();
    let Some((app, s)) = all.iter().find(|(app, s)| app.as_str() == app_id || db.as_deref() == Some(s.db.as_str())) else { return Ok(import) };
    let ago = match s.started.elapsed().as_secs() / 60 {
        0 => "less than a minute".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    };
    Err(format!(
        "a removal of people {PRODUCT_NAME} doesn't know has been running in {} for {ago}, and someone imported now could lose their rows; \
         import again when it is done ({CLI_NAME} app compat status {app} shows how far it is)",
        s.db
    ))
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
    let (db, says, secs) = running().get(app_id).map(|s| (s.db.clone(), s.says.clone(), s.since.elapsed().as_secs()))?;
    // Asked with the list free: the answer comes from Postgres.
    let waits = compat_ops::removal_waits_for(crate::sql::routes::current_ops(), &db).unwrap_or_default();
    Some(json!({ "says": waits.unwrap_or(says), "seconds": secs }))
}
