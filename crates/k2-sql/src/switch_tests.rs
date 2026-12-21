//! `k2 db cluster switch` over the fake helper: the preview and its
//! confirm, the repoint in one transaction (exactly one active row per
//! name, including when it fails half way), the old copy closed, K2's
//! logins set again, archiving on the restored target, and the rollback.
//! The real two-cluster run is `tests/real_pg_switch.rs`.

use super::*;
use crate::cluster::{for_db, record_in, Cluster};
use crate::secrets::MemSecretStore;
use crate::sysops::FakeSystemOps;

const MOMENT: i64 = 1_763_806_500; // 2025-11-22T10:15:00Z

struct Fx {
    pid: String,
    path: String,
    secrets: MemSecretStore,
}

fn named(pid: &str, name: &str, port: u16, wal_archive: bool) -> Cluster {
    let mut c = Cluster::layout(17, port, "created");
    c.name = name.into();
    c.unit = format!("postgresql@17-{name}.service");
    c.data_dir = format!("/var/lib/postgresql/17/{name}");
    c.state = "online".into();
    c.wal_archive = wal_archive;
    c.owner_project = Some(pid.into());
    let db = k2_core::db::shared();
    record_in(&db.lock(), &c, true).unwrap();
    c
}

fn fx() -> Fx {
    k2_core::db::init_for_tests();
    let pid = uuid::Uuid::new_v4().to_string();
    let secrets = MemSecretStore::default();
    let (mref, aref, gref) = (
        secrets.store("migrator", "mig-pass-now").unwrap(),
        secrets.store("agent", "agent-pass-now").unwrap(),
        secrets.store("grantee", "grantee-pass-now").unwrap(),
    );
    let db = k2_core::db::shared();
    {
        let conn = db.lock();
        for t in ["sql_server", "sql_clusters", "sql_databases", "sql_grants", "pg_cluster_pitr", "pg_db_switches", "db_roles"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 17, 'localhost', 1)", []).unwrap();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'sw', ?2)", [&pid, &format!("/tmp/k2-switch-ws-{pid}")]).unwrap();
        conn.execute(
            "INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major, cluster_name, agent_secret_ref, migrator_secret_ref) \
             VALUES ('d-app', ?1, 'app_db', 'active', 1, 17, 'feedback', ?2, ?3)",
            rusqlite::params![pid, aref, mref],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sql_grants (database_id, project_id, level, can_manage, created_at, updated_at, agent_secret_ref) VALUES ('d-app', 'p-other', 'read', 0, 1, 1, ?1)",
            [&gref],
        )
        .unwrap();
    }
    named(&pid, "feedback", 5434, true);
    named(&pid, "fb_old", 5435, false);
    db.lock()
        .execute("INSERT INTO pg_cluster_pitr (major, name, restored_from, restored_to) VALUES (17, 'fb_old', 'feedback', ?1)", [MOMENT])
        .unwrap();
    let path = format!("/tmp/k2-switch-ws-{pid}");
    std::fs::create_dir_all(&path).unwrap();
    Fx { pid, path, secrets }
}

fn ops() -> FakeSystemOps {
    let mut o = FakeSystemOps::baked();
    let qa = &mut o.query_answers;
    for k in ["helper pgnamed", "helper pgrestore", "helper pgarchive"] {
        qa.insert(k.into(), String::new());
    }
    for c in ["feedback", "fb_old"] {
        qa.insert(format!("psql 17-{c} postgres|pg_get_userbyid(datdba)"), "app_db_migrator\n".into());
        qa.insert(format!("psql 17-{c} postgres|ALLOW_CONNECTIONS false"), "0\n".into());
        qa.insert(format!("psql 17-{c} postgres|ALLOW_CONNECTIONS true"), "0\n".into());
        qa.insert(format!("psql 17-{c} postgres|ALTER ROLE"), String::new());
    }
    qa.insert(
        "helper wal-archive 17-fb_old on".into(),
        json!({"major": 17, "name": "fb_old", "port": 5435, "k2Named": true, "walArchive": true, "changed": true, "restarted": true}).to_string(),
    );
    qa.insert("helper basebackup 17-fb_old".into(), json!({"stamp": "20251122T110000Z", "complete": true}).to_string());
    o
}

fn sent(o: &FakeSystemOps, needle: &str) -> Vec<String> {
    o.recorded().into_iter().filter(|l| l.contains(needle)).collect()
}

fn helper_sql(o: &FakeSystemOps) -> Vec<String> {
    o.pg.lock().unwrap_or_else(|p| p.into_inner()).helper_sql.clone()
}

#[test]
fn the_switch_shows_the_moment_and_changes_nothing_until_confirmed() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    let v = switch(&o, &f.secrets, "app_db", "fb_old", false, "owner").unwrap();
    assert_eq!((v["ok"].clone(), v["needsConfirm"].clone(), v["kind"].clone()), (json!(false), json!(true), json!("restore")), "{v}");
    assert_eq!(v["moment"], "2025-11-22T10:15:00Z");
    assert!(v["lost"].as_str().unwrap().contains("every write to it on 17/feedback after that moment is left behind"), "{v}");
    assert_eq!(for_db("app_db").unwrap().name, "feedback", "nothing moved");
    assert!(sent(&o, "ALLOW_CONNECTIONS").is_empty() && sent(&o, "ALTER ROLE").is_empty(), "{:?}", o.recorded());
    assert_eq!(active_rows_named("app_db"), 1);
}

#[test]
fn a_switch_closes_the_old_copy_sets_the_logins_and_moves_the_one_row() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    // The workspace it is shared with is on this server.
    k2_core::db::shared().lock().execute("INSERT OR IGNORE INTO projects (id, name, path) VALUES ('p-other', 'other', '/tmp/k2-switch-other-ws')", []).unwrap();
    let v = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap();
    assert_eq!((v["ok"].clone(), v["switched"].clone()), (json!(true), json!(true)), "{v}");
    assert_eq!(for_db("app_db").unwrap().name, "fb_old");
    assert_eq!(active_rows_named("app_db"), 1, "exactly one active row");
    // The old copy closed first, the target opened, K2's logins set there.
    let log = o.recorded();
    let pos = |needle: &str| log.iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{needle}: {log:?}"));
    assert!(pos("psql 17-feedback postgres ALTER DATABASE \"app_db\" ALLOW_CONNECTIONS false") < pos("psql 17-fb_old postgres ALTER DATABASE \"app_db\" CONNECTION LIMIT 0"));
    let sql = helper_sql(&o).join("\n");
    for role in ["\"app_db_migrator\" WITH LOGIN PASSWORD 'SCRAM-SHA-256$", "\"app_db_agent\" WITH LOGIN PASSWORD 'SCRAM-SHA-256$"] {
        assert!(sql.contains(role), "{role}: K2's logins set again on the target");
    }
    assert_eq!(sql.matches("WITH LOGIN PASSWORD 'SCRAM-SHA-256$").count(), 3, "the grantee's too");
    assert!(!sql.contains("pass-now"), "only verifiers are sent, never a password");
    assert!(sql.contains("SET log_min_error_statement = panic;"), "and the server writes none of it down");
    assert!(sent(&o, "psql 17-feedback postgres ALTER ROLE").is_empty(), "never on the old cluster");
    assert_eq!(v["loginsSet"].as_array().unwrap().len(), 3, "{v}");
    assert!(!v.to_string().contains("pass-now"), "no password in the answer");
    // Who may use it is set from the server's records while only the
    // superuser gets in, and the target opens after that.
    let alone = sql.find("CONNECTION LIMIT 0;").expect("the superuser alone");
    let settled = sql.find("$k2settle$").expect("who may use it is set");
    let open = sql.find("CONNECTION LIMIT -1;").expect("open");
    assert!(alone < settled && settled < open, "{alone} {settled} {open}");
    assert!(!sql.contains("FROM \"app_db_agent\""), "never the database's own agent");
    // Archiving and a base backup on the restored target.
    assert_eq!(v["archive"], json!({"walArchive": true, "baseBackup": "20251122T110000Z"}));
    let rec: (String, String, String, i64) = k2_core::db::shared()
        .lock()
        .query_row("SELECT from_cluster, to_cluster, kind, moment FROM pg_db_switches WHERE db_name = 'app_db'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    assert_eq!(rec, ("feedback".into(), "fb_old".into(), "restore".into(), MOMENT));

    // The rollback: back to the old one, while it is kept.
    let p = switch(&o, &f.secrets, "app_db", "feedback", false, "owner").unwrap();
    assert_eq!(p["kind"], "rollback", "{p}");
    assert!(p["lost"].as_str().unwrap().contains("every write to it on 17/fb_old since then is left behind"), "{p}");
    let v = switch(&o, &f.secrets, "app_db", "feedback", true, "owner").unwrap();
    assert_eq!(v["switched"], true, "{v}");
    assert_eq!(for_db("app_db").unwrap().name, "feedback");
    assert_eq!(active_rows_named("app_db"), 1);
    assert!(sent(&o, "psql 17-fb_old postgres ALTER DATABASE \"app_db\" ALLOW_CONNECTIONS false").len() == 1, "the restored copy closed");
    assert_eq!(v["archive"], Value::Null, "the old cluster archives already");
    // And forward again (the restore is still a restore of its source).
    assert_eq!(switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap()["switched"], true);
    let _ = f.pid;
}

#[test]
fn a_repoint_that_fails_half_way_leaves_one_row_where_it_was() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    test_seam::FAIL_REPOINT.with(|x| x.set(true));
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    test_seam::FAIL_REPOINT.with(|x| x.set(false));
    assert!(e.hint().contains("injected failure"), "{e:?}");
    assert_eq!(for_db("app_db").unwrap().name, "feedback", "the UPDATE rolled back");
    assert_eq!(active_rows_named("app_db"), 1, "exactly one active row");
    let n: i64 = k2_core::db::shared().lock().query_row("SELECT count(*) FROM pg_db_switches", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "no switch recorded");
    // The old copy is open again, the target closed again.
    let log = o.recorded();
    let last_old = log.iter().rposition(|l| l.contains("psql 17-feedback postgres ALTER DATABASE")).unwrap();
    assert!(log[last_old].contains("ALLOW_CONNECTIONS true"), "{log:?}");
    let last_new = log.iter().rposition(|l| l.contains("psql 17-fb_old postgres ALTER DATABASE")).unwrap();
    assert!(log[last_new].contains("ALLOW_CONNECTIONS false"), "{log:?}");
}

#[test]
fn a_target_that_cannot_be_set_is_never_switched_to() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    o.pg.lock().unwrap_or_else(|p| p.into_inner()).refuse_sql = Some("$k2settle$".into());
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(e.hint().contains("who may use it on 17/fb_old") && e.hint().contains("app_db was not switched"), "{e:?}");
    assert_eq!(for_db("app_db").unwrap().name, "feedback", "the old one stays active");
    let last = |c: &str| o.recorded().into_iter().rfind(|l| l.contains(&format!("psql 17-{c} postgres ALTER DATABASE"))).unwrap();
    assert!(last("fb_old").contains("ALLOW_CONNECTIONS false") && last("feedback").contains("ALLOW_CONNECTIONS true"), "{:?}", o.recorded());
    o.pg.lock().unwrap_or_else(|p| p.into_inner()).refuse_sql = None;
    assert_eq!(switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap()["ok"], true);
}

#[test]
fn a_switch_goes_only_to_its_restore_or_back() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let mut o = ops();
    named(&f.pid, "unrelated", 5436, false);
    let e = switch(&o, &f.secrets, "app_db", "unrelated", true, "owner").unwrap_err();
    assert!(matches!(e, EnsureError::Refused(_)) && e.hint().contains("neither a restore"), "{e:?}");
    assert_eq!(switch(&o, &f.secrets, "app_db", "feedback", true, "owner").unwrap_err().code(), "usage", "already there");
    assert_eq!(switch(&o, &f.secrets, "nope_db", "fb_old", true, "owner").unwrap_err().code(), "not_found");
    assert_eq!(switch(&o, &f.secrets, "App-DB", "fb_old", true, "owner").unwrap_err().code(), "usage");
    // The database isn't on the target (or another owner has it).
    o.query_answers.insert("psql 17-fb_old postgres|pg_get_userbyid(datdba)".into(), "someone_else\n".into());
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(e.hint().contains("no database app_db owned by app_db_migrator"), "{e:?}");
    assert!(sent(&o, "ALLOW_CONNECTIONS").is_empty(), "nothing closed");
    assert_eq!(for_db("app_db").unwrap().name, "feedback");
}

/// The route: POST only for the switch (a GET with its body lists and
/// changes nothing); an agent needs the switch and its own database.
#[test]
fn the_switch_route_is_gated() {
    use crate::versions_access::Who;
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    k2_core::db::shared().lock().execute("INSERT OR IGNORE INTO projects (id, name, path) VALUES ('p-other', 'other', '/tmp/k2-switch-other-ws')", []).unwrap();
    let body = json!({"op": "switch", "project": f.path, "db": "app_db", "to": "fb_old", "yes": true}).to_string();
    let p = std::collections::HashMap::new();
    let r = crate::named_routes::handle(&o, Who::Owner, false, body.as_bytes(), &p);
    assert!(r.body.contains("\"clusters\""), "a GET lists: {}", r.body);
    assert_eq!(for_db("app_db").unwrap().name, "feedback", "a GET never switches");
    let r = crate::named_routes::handle(&o, Who::Member { username: "m".into() }, true, body.as_bytes(), &p);
    assert_eq!(r.status, "403 Forbidden");
    let stranger = Who::Agent { project_id: "p-other".into(), session_id: "s".into(), local: true, sandboxed: false };
    let r = crate::named_routes::handle(&o, stranger, true, body.as_bytes(), &p);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(for_db("app_db").unwrap().name, "feedback");
    let _ = f;
}

/// A step inside a change goes on; another thread's waits a little, and then
/// says what is going on. The inner one's end leaves it held.
#[test]
fn a_change_goes_on_inside_itself_and_waits_for_another_ones() {
    let outer = DbBusy::hold("app_hold").unwrap();
    drop(DbBusy::hold("app_hold").expect("inside itself"));
    let other = || std::thread::spawn(|| DbBusy::hold("app_hold").map(|_| ()).map_err(|e| (e.code(), e.hint().to_string()))).join().unwrap();
    let e = other().unwrap_err();
    assert_eq!(e.0, crate::ops::OpsError::NotReady(String::new()).code());
    assert!(e.1.contains("another change to app_hold is running"), "{}", e.1);
    // A step that others wait for doesn't wait itself.
    let at_once = || {
        std::thread::spawn(|| {
            let t = std::time::Instant::now();
            (DbBusy::at_once("app_hold").map(|_| ()).map_err(|e| e.hint().to_string()), t.elapsed())
        })
        .join()
        .unwrap()
    };
    let (r, took) = at_once();
    assert!(r.is_err_and(|h| h == e.1) && took < BUSY_WAIT, "the same answer, without the wait: {took:?}");
    // Nor does whoever has the server-wide turn, however it asks: the one
    // that holds the database may be waiting for the turn.
    let (r, took) = std::thread::spawn(|| {
        let _turn = crate::ops::turn::take();
        let t = std::time::Instant::now();
        (DbBusy::hold("app_hold").map(|_| ()).map_err(|e| e.hint().to_string()), t.elapsed())
    })
    .join()
    .unwrap();
    assert!(r.is_err_and(|h| h == e.1) && took < BUSY_WAIT, "with the turn it doesn't wait: {took:?}");
    drop(outer);
    other().expect("free again");
    at_once().0.expect("free again");
}

/// Re-review N4: one switch of a database at a time.
#[test]
fn a_second_switch_of_the_same_database_is_refused_while_one_runs() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    // Held by another thread: a change running elsewhere.
    let (held, on) = (std::sync::mpsc::channel::<()>(), std::sync::mpsc::channel::<()>());
    let other = std::thread::spawn(move || {
        let _busy = DbBusy::take("app_db").unwrap();
        on.0.send(()).unwrap();
        held.1.recv().unwrap();
    });
    on.1.recv().unwrap();
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(e.hint().starts_with("busy"), "{e:?}");
    assert!(sent(&o, "ALLOW_CONNECTIONS").is_empty(), "nothing closed");
    assert_eq!(for_db("app_db").unwrap().name, "feedback");
    held.0.send(()).unwrap();
    other.join().unwrap();
    assert_eq!(switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap()["switched"], true);
}

/// What a switch read before it held the database is read again once it
/// does: another switch that ended meanwhile leaves this one refused, with
/// nothing closed or set.
#[test]
fn a_switch_reads_again_once_it_holds_the_database() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    // Between the look and the hold, another switch of app_db ends.
    o.when.lock().unwrap().push((
        "pg_get_userbyid(datdba)".into(),
        Box::new(|| {
            k2_core::db::shared().lock().execute("UPDATE sql_databases SET cluster_name = 'fb_old' WHERE id = 'd-app'", []).unwrap();
        }),
    ));
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(matches!(e, EnsureError::Refused(_)) && e.hint().contains("changed while this switch waited"), "{e:?}");
    assert!(sent(&o, "ALLOW_CONNECTIONS").is_empty() && sent(&o, "CONNECTION LIMIT").is_empty(), "nothing closed or opened: {:?}", o.recorded());
    assert!(helper_sql(&o).iter().all(|s| !s.contains("ALTER ROLE")), "no login set");
    assert_eq!(for_db("app_db").unwrap().name, "fb_old", "where the other switch left it");
    assert_eq!(active_rows_named("app_db"), 1);
}

/// A workspace gone from this server signs in nowhere, also after a switch:
/// its login on the target is left as it is, never given LOGIN, and the
/// answer names it.
#[test]
fn a_switch_gives_no_login_to_a_workspace_that_is_gone() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    k2_core::db::shared().lock().execute("DELETE FROM projects WHERE id = 'p-other'", []).unwrap();
    let v = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap();
    assert_eq!(v["switched"], true, "{v}");
    let sql = helper_sql(&o).join("\n");
    let gone = crate::ops::groups::login_of("app_db", "p-other");
    assert!(!sql.contains(&format!("\"{gone}\" WITH LOGIN")), "no password, no LOGIN for the gone workspace's login: {sql}");
    assert!(sql.contains("\"app_db_agent\" WITH LOGIN PASSWORD 'SCRAM-SHA-256$"), "the database's own logins are set: {sql}");
    assert_eq!(v["loginsSet"].as_array().unwrap().len(), 2, "{v}");
    assert!(v.to_string().contains(&gone), "named as left as it is: {v}");
}

/// While people are removed from it a database isn't switched, and neither
/// copy is touched.
#[test]
fn a_switch_waits_for_a_removal() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    let double = crate::host::removal_double::set(Some("people are being removed"), |_| panic!("nobody comes back"));
    let e = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(matches!(e, EnsureError::Refused(_)) && e.hint().contains("people are being removed"), "{e:?}");
    assert!(sent(&o, "ALLOW_CONNECTIONS").is_empty() && sent(&o, "CONNECTION LIMIT").is_empty(), "nothing closed or opened: {:?}", o.recorded());
    assert_eq!(for_db("app_db").unwrap().name, "feedback");
    drop(double);
    assert_eq!(switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap()["switched"], true);
}

/// The people of the moment a database goes back to come with it, so the
/// host hears of it once: when the target is set and nobody but the server
/// is in either copy, and before the record names the target. A target that
/// can't be set brings nobody back.
#[test]
fn a_switch_is_told_before_the_record_moves() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = std::sync::Arc::new(ops());
    // How often who may use a copy was set, and how often one was opened.
    let steps = |o: &FakeSystemOps| {
        let sql = helper_sql(o).join("\n");
        (sql.matches("$k2settle$").count(), sql.matches("CONNECTION LIMIT -1;").count())
    };
    type Heard = (String, String, (usize, usize));
    let heard: std::sync::Arc<std::sync::Mutex<Vec<Heard>>> = std::sync::Arc::default();
    let (h, at) = (heard.clone(), o.clone());
    let _double = crate::host::removal_double::set(None, move |db| {
        h.lock().unwrap().push((db.to_string(), for_db(db).unwrap().name, steps(&at)));
    });
    o.pg.lock().unwrap().refuse_sql = Some("$k2settle$".into());
    switch(&*o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap_err();
    assert!(heard.lock().unwrap().is_empty(), "not switched: nobody is told");
    o.pg.lock().unwrap().refuse_sql = None;
    let (settled, opened) = steps(&o);
    assert_eq!(switch(&*o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap()["switched"], true);
    let heard = heard.lock().unwrap();
    assert_eq!(heard.len(), 1, "once: {heard:?}");
    let (db, on, (settled_then, opened_then)) = &heard[0];
    assert_eq!((db.as_str(), on.as_str()), ("app_db", "feedback"), "the record not moved yet");
    assert!(*settled_then > settled && *opened_then == opened, "the target set, and still closed: {heard:?}");
}

/// The change lock: a step on the thread that holds it goes on inside it (a switch
/// connects its Apps again through the App connect); another thread is
/// refused until every take is dropped, or waits when it must.
#[test]
fn the_lock_is_its_threads_own_and_another_waits_or_is_refused() {
    let a = DbBusy::take("lock_db").expect("first");
    let b = DbBusy::hold("lock_db").expect("a step inside it, the same thread");
    assert!(DbBusy::take("lock_db").is_err() && DbBusy::at_once("lock_db").is_err(), "another change or a drop isn't a step inside it");
    let elsewhere = || std::thread::spawn(|| DbBusy::take("lock_db").is_ok()).join().unwrap();
    assert!(!elsewhere());
    drop(a);
    assert!(!elsewhere(), "still held once");
    let waiting = std::thread::spawn(|| DbBusy::wait("lock_db", std::time::Duration::from_secs(20)).is_some());
    std::thread::sleep(std::time::Duration::from_millis(200));
    drop(b);
    assert!(waiting.join().unwrap(), "it got it once it was free");
    assert!(elsewhere());
    let _c = DbBusy::take_detached("lock_db").expect("free");
    assert!(DbBusy::take("lock_db").is_err(), "a hold that moves threads is nobody's to take again");
    assert!(DbBusy::wait("lock_db", std::time::Duration::ZERO).is_none());
}

/// A thread's own hold frees the database when its last part is dropped, and
/// a worker's entered beside it doesn't count, whichever goes first.
#[test]
fn a_threads_own_hold_frees_the_database_whatever_is_entered() {
    let (own, entered) = (DbBusy::take("part_db").expect("free"), Entered::new("part_db"));
    drop(own);
    assert!(!is_held("part_db"), "its own hold is gone, so it is free");
    drop(entered);
    assert!(!is_held("part_db"));
    let (own, entered) = (DbBusy::take("part_db").expect("free"), Entered::new("part_db"));
    let step = DbBusy::hold("part_db").expect("a step");
    drop(entered);
    drop(own);
    assert!(is_held("part_db"), "a step of its own goes on");
    drop(step);
    assert!(!is_held("part_db"));
}

/// A step inside a worker's hold never frees the database, whether it or the
/// entered around it goes first: only the worker's own end does.
#[test]
fn a_step_inside_a_workers_hold_never_frees_the_database() {
    let worker = DbBusy::take_detached("step_db").expect("free");
    let entered = Entered::new("step_db");
    let step = DbBusy::hold("step_db").expect("a step");
    drop(entered);
    assert!(is_held("step_db"));
    drop(step);
    assert!(is_held("step_db"), "the worker has it still");
    let entered = Entered::new("step_db");
    let step = DbBusy::hold("step_db").expect("a step");
    drop(step);
    drop(entered);
    assert!(is_held("step_db") && DbBusy::wait("step_db", std::time::Duration::ZERO).is_none(), "the worker's, and this thread is out of it");
    drop(worker);
    assert!(!is_held("step_db"));
}

fn role_of_the_agents(name: &str) {
    use crate::db_roles::record::{insert, Role};
    insert(&Role {
        id: format!("r-{name}-{}", uuid::Uuid::new_v4()),
        database_id: "d-app".into(),
        name: name.into(),
        pg_role: format!("app_db__{name}"),
        origin: "made".into(),
        exact_name: false,
        owner: false,
        login: true,
        bypass_rls: false,
        set_principal: false,
        connection_limit: Some(10),
        timeouts: Default::default(),
        vault_name: None,
        verifier_ref: None,
        state: "ready".into(),
        created_by: "person".into(),
    })
    .unwrap();
}

/// A restore turns off the logins the workspace's agent made; the answer
/// has the line for each that turns it on, so no person is needed.
#[test]
fn a_switch_lists_the_agents_own_logins_and_how_to_turn_them_on() {
    let _g = crate::sql_server_test_lock();
    let f = fx();
    let o = ops();
    let v = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap();
    assert!(v.get("roleLogins").is_none(), "none made: {v}");
    let f = fx();
    role_of_the_agents("loader");
    let v = switch(&o, &f.secrets, "app_db", "fb_old", true, "owner").unwrap();
    assert_eq!(v["roleLogins"], json!(["loader"]), "{v}");
    assert_eq!(v["roleLoginsNext"], json!([format!("{} db role password loader --db app_db", k2_core::brand::CLI_NAME)]), "{v}");
}

/// The roles an agent made go with their database on every cluster, named
/// ones too: a move or a restore leaves them on both.
#[test]
fn a_dropped_database_takes_its_agents_roles_on_every_cluster() {
    let _g = crate::sql_server_test_lock();
    let _f = fx();
    let o = ops();
    role_of_the_agents("loader");
    let row = crate::ops::row_by_id("d-app").unwrap();
    crate::db_roles::drop_with_database(&o, &row);
    for wire in ["17-feedback", "17-fb_old"] {
        assert!(o.recorded().iter().any(|l| l.contains(&format!("--cluster {wire} -d postgres"))), "{wire}: {:?}", o.recorded());
    }
    let sql = helper_sql(&o);
    assert_eq!(sql.iter().filter(|s| s.contains("DROP ROLE \"app_db__loader\"")).count(), 2, "{sql:?}");
    assert!(crate::db_roles::record::roles("d-app").unwrap().is_empty());
}
