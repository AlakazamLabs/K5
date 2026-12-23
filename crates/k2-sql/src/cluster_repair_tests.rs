//! What [`repair_strays`] and the boot pass may and may not change: the
//! order of the boot pass, a read that didn't get through, a cluster's
//! database list that can't be trusted, a record that changes while the
//! clusters are asked, a cluster of K2's that isn't running, two records of
//! one name, and which cluster is the home one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::sysops::FakeSystemOps;

const A: &str = r#"{"major":16,"name":"one","port":5433,"dataDir":"/var/lib/postgresql/16/one","running":true,"startConf":"auto","k2Named":true,"walArchive":true}"#;
const B: &str = r#"{"major":16,"name":"two","port":5434,"dataDir":"/var/lib/postgresql/16/two","running":true,"startConf":"auto","k2Named":true,"walArchive":true}"#;
const B_STOPPED: &str = r#"{"major":16,"name":"two","port":5434,"dataDir":"/var/lib/postgresql/16/two","running":false,"startConf":"auto","k2Named":true,"walArchive":true}"#;
const MAIN: &str = r#"{"major":16,"name":"main","port":5432,"dataDir":"/var/lib/postgresql/16/main","running":true,"startConf":"auto"}"#;

fn reset() {
    k2_core::db::init_for_tests();
    let db = k2_core::db::shared();
    let conn = db.lock();
    for t in ["sql_server", "sql_clusters", "sql_databases", "sql_grants", "sql_moves"] {
        conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", [])
        .unwrap();
}

fn record(name: &str, port: u16, role: &str, at: i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut c = Cluster::layout(16, port, if name == "main" { "baked" } else { "created" });
    if name != "main" {
        c.name = name.into();
        c.data_dir = k2_root_proto::pg_named::data_dir(16, name);
        c.unit = k2_root_proto::pg_named::unit(16, name);
    }
    c.role = role.into();
    c.state = "online".into();
    record_in(&conn, &c, true).unwrap();
    conn.execute("UPDATE sql_clusters SET created_at = ?2 WHERE name = ?1", rusqlite::params![name, at]).unwrap();
}

fn db_row(id: &str, project: &str, name: &str, cluster: Option<&str>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major, cluster_name) VALUES (?1, ?2, ?3, 'active', 1, 16, ?4)",
        rusqlite::params![id, project, name, cluster],
    )
    .unwrap();
}

fn where_is(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT cluster_name FROM sql_databases WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

fn ports() -> Vec<u16> {
    list().iter().map(|c| c.port).collect()
}

fn box_ops(rows: &[&str], dbs: &[(&str, &str)]) -> FakeSystemOps {
    let mut ops = FakeSystemOps::baked();
    let q = &mut ops.query_answers;
    for k in ["helper pgmajor", "helper pgnamed"] {
        q.insert(k.into(), String::new());
    }
    q.insert("helper clusters".into(), format!("{{\"clusters\":[{}]}}", rows.join(",")));
    for (wire, names) in dbs {
        q.insert(format!("psql {wire} postgres|SELECT datname FROM pg_catalog.pg_database"), names.to_string());
    }
    ops
}

/// The box an older enable left: 16/one (first) and 16/two, the `16/main`
/// on 5432 record read from pg_wrapper's pick, and ws_x recorded there.
fn field_records() {
    reset();
    record("main", 5432, "k2", 1);
    record("one", 5433, "k2", 2);
    record("two", 5434, "k2", 3);
    db_row("d-one", "p-one", "ws_one", Some("one"));
    db_row("d-x", "p-x", "ws_x", None);
}

/// The 5432 record's ports and where ws_x is recorded, as the grants saw them.
type Seen = (Vec<u16>, Option<String>);

/// The boot pass puts the records right before the grants read them, and a
/// read that didn't get through is tried again at the next pass.
#[test]
fn the_boot_pass_reads_the_clusters_before_the_grants_and_again_after_a_failure() {
    let _g = crate::sql_server_test_lock();
    field_records();
    let read = AtomicBool::new(false);
    // The helper doesn't answer `clusters` at this boot.
    let mut down = box_ops(&[A, B], &[]);
    down.query_answers.remove("helper clusters");
    crate::supervisor::pass_start(&down, &read, &|| {});
    assert!(!read.load(Ordering::SeqCst), "a failed read is not the boot's read");
    assert!(ports().contains(&5432));
    // The next pass: it answers, and the grants see the records put right.
    let ops = box_ops(&[A, B], &[("16-one", "postgres\nws_one\nws_x"), ("16-two", "postgres")]);
    let seen: Arc<Mutex<Option<Seen>>> = Arc::default();
    let at_grants = seen.clone();
    crate::supervisor::pass_start(&ops, &read, &move || {
        *at_grants.lock().unwrap() = Some((ports(), where_is("d-x")));
    });
    assert!(read.load(Ordering::SeqCst));
    assert_eq!(seen.lock().unwrap().clone(), Some((vec![5433, 5434], Some("one".to_string()))), "what the grants saw");
    // Read: the next pass asks nothing.
    let before = ops.recorded().len();
    crate::supervisor::pass_start(&ops, &read, &|| {});
    assert!(ops.recorded()[before..].iter().all(|l| !l.starts_with("helper clusters")), "{:?}", ops.recorded());
}

/// A cluster whose answer has no `postgres` database (a query that failed
/// and printed nothing) can't say a database isn't there: no record
/// changes.
#[test]
fn a_database_list_without_postgres_changes_no_record() {
    let _g = crate::sql_server_test_lock();
    field_records();
    let ops = box_ops(&[MAIN, A, B], &[("16", ""), ("16-one", "postgres\nws_one\nws_x"), ("16-two", "postgres")]);
    reconcile(&ops).unwrap();
    assert_eq!(where_is("d-x"), None, "still recorded on 16/main");
    assert_eq!(ports(), [5432, 5433, 5434]);
}

/// A record that changes while the clusters are asked (here a move opens
/// for it) keeps what it says now.
#[test]
fn a_record_that_changes_while_the_clusters_are_asked_is_left_as_it_is() {
    let _g = crate::sql_server_test_lock();
    field_records();
    let ops = box_ops(&[A, B], &[("16-one", "postgres\nws_one\nws_x"), ("16-two", "postgres")]);
    ops.when.lock().unwrap().push((
        "psql 16-two postgres SELECT datname".into(),
        Box::new(|| {
            k2_core::db::shared()
                .lock()
                .execute(
                    "INSERT INTO sql_moves (id, database_id, db, from_major, to_major, state, started_at) VALUES ('mv-1', 'd-x', 'ws_x', 16, 17, 'copying', 1)",
                    [],
                )
                .unwrap();
        }),
    ));
    reconcile(&ops).unwrap();
    assert!(ops.when.lock().unwrap().is_empty(), "the move opened while the clusters were asked");
    assert_eq!(where_is("d-x"), None, "the open move wins");
    assert!(ports().contains(&5432), "kept while a database is recorded there");
}

/// A cluster of K2's that isn't running could hold the database: nothing
/// changes until it runs.
#[test]
fn a_cluster_of_k2s_that_isnt_running_stops_the_repair() {
    let _g = crate::sql_server_test_lock();
    field_records();
    let ops = box_ops(&[A, B_STOPPED], &[("16-one", "postgres\nws_one\nws_x")]);
    reconcile(&ops).unwrap();
    assert_eq!(where_is("d-x"), None);
    assert!(ports().contains(&5432));
    assert!(ops.recorded().iter().all(|l| !l.contains("SELECT datname")), "nothing asked: {:?}", ops.recorded());
}

/// Two records of one name on the 5432 record (two workspaces): which is
/// which can't be told, so neither changes.
#[test]
fn two_records_of_one_name_on_the_5432_record_are_left_alone() {
    let _g = crate::sql_server_test_lock();
    field_records();
    db_row("d-y", "p-y", "ws_x", None);
    let ops = box_ops(&[A, B], &[("16-one", "postgres\nws_one\nws_x"), ("16-two", "postgres")]);
    reconcile(&ops).unwrap();
    assert_eq!((where_is("d-x"), where_is("d-y")), (None, None));
    assert!(ports().contains(&5432));
}

/// The home cluster: a `foreign` cluster on 5432 never is; an `adopted`
/// `16/main` off 5432 is, when K2 made none; and enable never moves a
/// `16/main` recorded elsewhere to 5432.
#[test]
fn the_home_cluster_is_never_foreign_and_an_adopted_main_keeps_its_port() {
    let _g = crate::sql_server_test_lock();
    reset();
    record("k2db", 5432, "foreign", 1);
    record("one", 5433, "k2", 2);
    assert_eq!(primary().label(), "16/one");

    reset();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut c = Cluster::layout(16, 5435, "adopted");
        c.role = "adopted".into();
        record_in(&conn, &c, true).unwrap();
    }
    let p = primary();
    assert_eq!((p.label(), p.port), ("16/main".to_string(), 5435));
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE sql_clusters SET port = 5436", []).unwrap();
    drop(conn);
    // With the home on another port, nothing is recorded on 5432.
    let conn = db.lock();
    assert!(record_primary_major(&conn, 16).is_ok());
    assert_eq!(for_named_in(&conn, 16, "main").map(|c| c.port), Some(5436));
    // A box with no record but `installed_major` and that `16/main`
    // elsewhere: refused, never moved.
    conn.execute("UPDATE sql_clusters SET role = 'foreign'", []).unwrap();
    assert!(record_primary_major(&conn, 16).is_err());
    assert_eq!(for_named_in(&conn, 16, "main").map(|c| c.port), Some(5436));
}

/// A database already recorded on a major whose `<M>/main` has no record
/// (none on 5432), beside another cluster's record: it lives on that
/// major's cluster on 5432, as K2 has always read it, never on the other
/// cluster and never refused.
#[test]
fn a_database_on_a_major_without_a_record_lives_where_it_always_did() {
    let _g = crate::sql_server_test_lock();
    for (name, role) in [("far", "adopted"), ("one", "k2")] {
        reset();
        record(name, 5440, role, 1);
        db_row("d-ours", "p-ours", "ws_ours", None);
        let c = for_db("ws_ours").unwrap_or_else(|e| panic!("{name}/{role}: {e}"));
        assert_eq!((c.label(), c.port, c.synthesized), ("16/main".to_string(), 5432, true), "{name}/{role}");
        let by_id = for_database("d-ours", "ws_ours").unwrap();
        assert_eq!((by_id.label(), by_id.port), ("16/main".to_string(), 5432));
        // A dropped one: where it was.
        k2_core::db::shared().lock().execute("UPDATE sql_databases SET status = 'dropped'", []).unwrap();
        let conn = k2_core::db::shared();
        let conn = conn.lock();
        assert_eq!(for_db_or_was_in(&conn, "ws_ours").unwrap().map(|c| c.port), Some(5432));
    }
}

/// A database whose record names no major at all, beside another
/// cluster's record and none on 5432: the 5432 cluster of
/// `installed_major`, never the other cluster.
#[test]
fn a_database_with_no_major_lives_on_5432_not_on_another_cluster() {
    let _g = crate::sql_server_test_lock();
    reset();
    record("one", 5433, "k2", 1);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES ('d-old', 'p-old', 'ws_old', 'active', 1)", []).unwrap();
    }
    let c = for_db("ws_old").unwrap();
    assert_eq!((c.label(), c.port, c.synthesized), ("16/main".to_string(), 5432, true));
    let conn = k2_core::db::shared();
    let conn = conn.lock();
    assert_eq!(database_majors_in(&conn), [("d-old".to_string(), "ws_old".to_string(), 16)]);
    // The home cluster for `postgres`-database work is still 16/one.
    assert_eq!(primary_in(&conn).label(), "16/one");
}

/// `installed_major` moved on (enable read another major) while 5432 keeps
/// its record: a database recorded on the new major with no record of it
/// is refused, as before; one on the recorded major resolves.
#[test]
fn a_major_mismatch_answers_as_before() {
    let _g = crate::sql_server_test_lock();
    reset();
    record("main", 5432, "k2", 1);
    record("one", 5433, "k2", 2);
    k2_core::db::shared().lock().execute("UPDATE sql_server SET installed_major = 17", []).unwrap();
    db_row("d-16", "p-16", "ws_16", None);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major) VALUES ('d-17', 'p-17', 'ws_17', 'active', 1, 17)", []).unwrap();
    }
    assert_eq!(for_db("ws_16").unwrap().port, 5432);
    let e = for_db("ws_17").unwrap_err();
    assert!(e.contains("no record of a 17 cluster"), "{e}");
}

/// A box with no cluster on 5432 and no record of one: databases whose
/// record leads to the legacy 5432 cluster (no major, or the installed
/// major with no `<M>/main` record) and that exactly one cluster of K2's
/// has are recorded there at the first read of the clusters; one on a
/// major with a record of its own stays.
#[test]
fn with_no_5432_cluster_a_database_recorded_nowhere_is_found() {
    let _g = crate::sql_server_test_lock();
    reset();
    record("one", 5433, "k2", 1);
    record("two", 5434, "k2", 2);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut m17 = Cluster::layout(17, 5435, "created");
        m17.state = "online".into();
        record_in(&conn, &m17, true).unwrap();
        conn.execute("INSERT INTO sql_databases (id, project_id, name, status, created_at) VALUES ('d-old', 'p-old', 'ws_old', 'active', 1)", []).unwrap();
        conn.execute("INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major) VALUES ('d-17', 'p-17', 'ws_17', 'active', 1, 17)", []).unwrap();
    }
    db_row("d-x", "p-x", "ws_x", None);
    const M17: &str = r#"{"major":17,"name":"main","port":5435,"dataDir":"/var/lib/postgresql/17/main","running":true,"startConf":"auto"}"#;
    let ops = box_ops(&[A, B, M17], &[("16-one", "postgres\nws_old"), ("16-two", "postgres\nws_x"), ("17", "postgres\nws_17")]);
    // Before the read: the legacy 5432 cluster, never another one.
    assert_eq!(for_db("ws_old").unwrap().port, 5432);
    reconcile(&ops).unwrap();
    assert_eq!(where_is("d-old"), Some("one".to_string()));
    assert_eq!(where_is("d-x"), Some("two".to_string()));
    assert_eq!((for_db("ws_old").unwrap().label(), for_db("ws_x").unwrap().label()), ("16/one".to_string(), "16/two".to_string()));
    assert_eq!(for_db("ws_17").unwrap().label(), "17/main", "a major with its own record stays");
    assert_eq!(ports(), [5433, 5434, 5435], "nothing recorded on 5432");
}
