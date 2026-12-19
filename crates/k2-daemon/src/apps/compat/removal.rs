//! What a `--remove-unknown` under way is doing, for `compat status` and
//! the command that waits for it: a dump of a large database and a delete
//! that cascades take minutes, and a lock someone else holds takes as long
//! as they like.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{json, Value as J};

use crate::sql::compat_ops;

struct Step {
    db: String,
    says: String,
    since: Instant,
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
        all.insert(app_id.to_string(), Step { db: db.to_string(), says: "starting".into(), since: Instant::now() });
        Some(Removal(app_id.to_string()))
    }

    pub(super) fn step(&self, says: &str) {
        if let Some(s) = running().get_mut(&self.0) {
            (s.says, s.since) = (says.to_string(), Instant::now());
        }
    }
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
