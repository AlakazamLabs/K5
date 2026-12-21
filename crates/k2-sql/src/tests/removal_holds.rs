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

/// `db` held on another thread, as a restore or a switch at work has it,
/// until the answer is dropped.
struct AtWork(Option<std::sync::mpsc::Sender<()>>, Option<std::thread::JoinHandle<()>>);

fn at_work(db: &str) -> AtWork {
    let (db, (has, had), (over, wait)) = (db.to_string(), std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let t = std::thread::spawn(move || {
        let _busy = crate::switch::DbBusy::take(&db).expect("it has the database");
        has.send(()).unwrap();
        let _ = wait.recv();
    });
    had.recv().unwrap();
    AtWork(Some(over), Some(t))
}

impl Drop for AtWork {
    fn drop(&mut self) {
        drop(self.0.take());
        let _ = self.1.take().map(std::thread::JoinHandle::join);
    }
}

/// A restore that began before the removal goes on, and no dump is taken
/// while it does: it could lack what the removal deletes. A second restore
/// waits for it the same way.
#[test]
fn a_removals_dump_waits_for_a_restore_under_way() {
    let _g = sql_server_test_lock();
    let f = fx("holds-busy");
    let dump = || ops::dump_before_removal(&*f.ops, &f.secrets, &f.id, &f.db, &f.path, &|_| {});
    let restoring = at_work(&f.db);
    let e = dump().expect_err("a restore runs");
    assert!(e.hint().contains(&format!("another change to {} is running", f.db)) && e.hint().contains("try again"), "{}: {}", e.code(), e.hint());
    assert!(!f.ops.recorded().iter().any(|l| l.contains("pg_dump")), "no dump of what is half there: {:?}", f.ops.recorded());
    let e = f.restore().expect_err("another one runs");
    assert!(e.hint().contains("another change to") && Fx::went_in(&f.ops) == 0, "{}", e.hint());
    drop(restoring);
    dump().expect("the dump, once it is done");
}

/// The dump has the database for a moment only: while it is taken nothing
/// waits for it, and a restore that starts meanwhile hears of the removal.
/// Nor do the two wait for each other when both wait for a third.
#[test]
fn a_restore_and_a_removals_dump_never_wait_for_each_other() {
    let _g = sql_server_test_lock();
    let f = fx("holds-both");
    let free = Arc::new(Mutex::new(None));
    let (db, seen) = (f.db.clone(), free.clone());
    f.ops.when.lock().unwrap().push((
        "pg_dump".into(),
        Box::new(move || *seen.lock().unwrap() = Some(crate::switch::DbBusy::take(&db).is_ok())),
    ));
    ops::dump_before_removal(&*f.ops, &f.secrets, &f.id, &f.db, &f.path, &|_| {}).expect("the dump");
    assert_eq!(*free.lock().unwrap(), Some(true), "nobody waits for the dump itself");

    let third = at_work(&f.db);
    let t = std::time::Instant::now();
    std::thread::scope(|s| {
        let dumping = s.spawn(|| ops::dump_before_removal(&*f.ops, &f.secrets, &f.id, &f.db, &f.path, &|_| {}).map_err(|e| e.hint().to_string()));
        let restoring = s.spawn(|| {
            let _double = removal_double::set(Some("people are being removed"), |_| panic!("no dump goes in"));
            f.restore().map_err(|e| e.code().to_string())
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(third);
        assert_eq!(restoring.join().unwrap().expect_err("a removal is on"), "removal_running");
        dumping.join().unwrap().expect("the removal's dump");
    });
    assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
}

/// While people are removed from it a database isn't dropped, whether an
/// App's layer on it is on record or not; nor is the test database.
#[test]
fn a_drop_is_refused_during_a_removal() {
    let _g = sql_server_test_lock();
    let f = fx("holds-drop");
    ops::create_test_database(&*f.ops, &f.secrets, &f.id, 1, None).expect("a test database");
    let sent = || f.ops.pg.lock().unwrap().helper_sql.len();
    let before = sent();
    let double = removal_double::set(Some("people are being removed"), |_| panic!("nobody comes back"));
    for r in [ops::drop_database_db(&*f.ops, &f.id, None), ops::drop_test_database(&*f.ops, &f.id)] {
        let e = r.expect_err("a removal is on");
        assert_eq!((e.status(), e.code()), ("423 Locked", "removal_running"), "{}", e.hint());
    }
    assert_eq!(sent(), before, "nothing was sent");
    drop(double);
    ops::drop_database_db(&*f.ops, &f.id, None).expect("then it goes");
    ops::drop_test_database(&*f.ops, &f.id).expect("and the test database");
}

/// A removal that has found the database on record, and gets hold of it only
/// once a drop is done, finds it gone: no dump is made, so nobody is
/// deleted, and no file is left.
#[test]
fn a_removal_that_begins_during_a_drop_finds_it_gone() {
    let _g = sql_server_test_lock();
    let f = fx("holds-drop-first");
    let (server, id) = (f.ops.clone(), f.id.clone());
    crate::switch::before_the_next_hold(move || {
        ops::drop_database_db(&*server, &id, None).unwrap_or_else(|e| panic!("the drop: {}", e.hint()));
    });
    let e = ops::dump_before_removal(&*f.ops, &f.secrets, &f.id, &f.db, &f.path, &|_| {}).expect_err("no dump");
    assert!(e.code() == "not_found" && e.hint().contains("no active database"), "{}: {}", e.code(), e.hint());
    assert!(!f.ops.recorded().iter().any(|l| l.contains("pg_dump")), "{:?}", f.ops.recorded());
    let left: Vec<_> = std::fs::read_dir(std::path::Path::new(&f.path).join(".k2/db/dumps")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.contains("before-removal")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(ops::target_row(&f.id, None).is_err(), "the drop was done");
}

/// A dump somebody asks for has the database for a moment only as well, and
/// is taken while the database is copied live to a newer Postgres. It takes
/// the place of the one of that name once it is whole.
#[test]
fn a_dump_asked_for_has_the_database_for_a_moment() {
    let _g = sql_server_test_lock();
    let f = fx("holds-asked");
    let copied = |state: &str| {
        let row = ops::target_row(&f.id, Some(&f.db)).expect("the database");
        k2_core::db::shared()
            .lock()
            .execute(
                "INSERT INTO sql_dual_runs (id, database_id, db, from_major, to_major, state, started_at) VALUES (?1, ?1, ?2, 16, 17, ?3, 1) ON CONFLICT (id) DO UPDATE SET state = excluded.state",
                [&row.id, &row.name, state],
            )
            .expect("a live copy on record");
    };
    copied("streaming");
    let free = Arc::new(Mutex::new(None));
    let (db, seen) = (f.db.clone(), free.clone());
    f.ops.when.lock().unwrap().push((
        "pg_dump".into(),
        Box::new(move || *seen.lock().unwrap() = std::thread::spawn(move || crate::switch::DbBusy::take(&db).is_ok()).join().ok()),
    ));
    let done = ops::dump_db(&*f.ops, &f.secrets, &f.id, None, &f.path, Some(DUMP));
    copied("aborted");
    assert_eq!(done.expect("the dump").0["path"], DUMP);
    assert_eq!(*free.lock().unwrap(), Some(true), "nobody waits for the dump itself");
    let mut there: Vec<_> = std::fs::read_dir(std::path::Path::new(&f.path).join(".k2/db/dumps")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    there.sort();
    assert_eq!(there, ["x.dump", "x.dump.grants.json"], "the two files and no part of one");
}
