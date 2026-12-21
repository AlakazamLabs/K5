//! A restore, and a removal of people from a database: what waits for the
//! other, and what is said before the dump goes in. The switch's own are in `switch_tests.rs`, the import's in
//! `import_supabase/real_pg.rs`; the removal itself is the daemon's
//! (`apps/compat/removal_*_real_pg.rs`).

use std::sync::{Arc, Mutex};

use super::*;
use crate::host::removal_double;
use crate::sysops::FakeSystemOps;

struct Fx {
    path: String,
    id: String,
    db: String,
    ops: Arc<FakeSystemOps>,
    secrets: MemSecretStore,
}

const DUMP: &str = ".k2/db/dumps/x.dump";

fn fx(name: &str) -> Fx {
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-sql-holds-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join(".k2/db/dumps")).unwrap();
    std::fs::write(dir.join(DUMP), "SELECT 1;").unwrap();
    let path = dir.to_string_lossy().into_owned();
    let id = insert_project(name, &path);
    let (ops, secrets) = (Arc::new(FakeSystemOps::baked()), MemSecretStore::default());
    let made = ops::create_database(&*ops, &secrets, &id, 1, None, None).expect("create");
    let db = made["name"].as_str().expect("name").to_string();
    std::fs::write(dir.join(format!("{DUMP}.grants.json")), serde_json::json!({ "databaseName": db, "grants": [] }).to_string()).unwrap();
    Fx { path, id, db, ops, secrets }
}

impl Fx {
    /// The dump's own `pg_restore` (its list, read before, isn't one).
    fn went_in(ops: &FakeSystemOps) -> usize {
        ops.recorded().iter().filter(|l| l.contains("pg_restore") && l.contains("--clean")).count()
    }
    fn restore(&self) -> Result<serde_json::Value, ops::OpsError> {
        ops::restore(&*self.ops, &self.secrets, &self.id, &self.path, DUMP)
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// While people are removed from it no dump goes into a database, and
/// nothing about it changes.
#[test]
fn a_restore_waits_for_a_removal() {
    let _g = sql_server_test_lock();
    let f = fx("holds-held");
    let before = f.ops.pg.lock().unwrap().helper_sql.len();
    let heard = Arc::new(Mutex::new(0));
    let h = heard.clone();
    let double = removal_double::set(Some("people are being removed"), move |_| *h.lock().unwrap() += 1);
    let e = f.restore().expect_err("held");
    assert_eq!((e.status(), e.code()), ("423 Locked", "removal_running"), "{}", e.hint());
    assert_eq!((Fx::went_in(&f.ops), *heard.lock().unwrap()), (0, 0), "no dump, and nobody is told of one");
    assert_eq!(f.ops.pg.lock().unwrap().helper_sql.len(), before, "nothing about the database changed");
    drop(double);
    f.restore().expect("and then it goes");
}

/// The people in a dump come back with it, so the host hears of it once,
/// when nothing can refuse the restore any more and the dump isn't in yet:
/// earlier removals would take them again. A restore that is refused brings
/// nobody back, and what waits to be removed still does.
#[test]
fn a_restore_is_told_right_before_the_dump_goes_in() {
    let _g = sql_server_test_lock();
    let f = fx("holds-told");
    let heard: Arc<Mutex<Vec<(String, usize, bool)>>> = Arc::default();
    let (h, o) = (heard.clone(), f.ops.clone());
    let _double = removal_double::set(None, move |db| {
        let closed = o.pg.lock().unwrap().helper_sql.iter().any(|s| s.contains("$k2hold$"));
        h.lock().unwrap().push((db.to_string(), Fx::went_in(&o), closed));
    });
    f.ops.pg.lock().unwrap().refuse_sql = Some("$k2hold$".into());
    let e = f.restore().expect_err("it can't be closed");
    assert!(e.hint().contains("nothing was restored"), "{}", e.hint());
    assert!(heard.lock().unwrap().is_empty() && Fx::went_in(&f.ops) == 0, "refused: nobody is told");
    f.ops.pg.lock().unwrap().refuse_sql = None;
    f.restore().expect("restore");
    assert_eq!(*heard.lock().unwrap(), [(f.db.clone(), 0, true)], "once, with the database closed and before the dump");
    assert_eq!(Fx::went_in(&f.ops), 1);
}
