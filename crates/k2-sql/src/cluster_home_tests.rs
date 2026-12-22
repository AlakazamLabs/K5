//! A box whose Postgres has no 5432 cluster: two named clusters K2 made
//! (16/one on 5433, then 16/two on 5434), and the `16/main` on 5432 record an
//! older enable wrote from pg_wrapper's pick while 16/one was the only
//! cluster. The fake helper answers a bare `psql` the way pg_wrapper does
//! (`pg_wrapper ports`): with two clusters and none on 5432 it has no
//! default. Beside it, the cases that stay as they were: one classic 5432
//! cluster, and a 5432 `16/main` with named clusters beside it.

use super::*;
use crate::sysops::FakeSystemOps;

const A: &str = r#"{"major":16,"name":"one","port":5433,"dataDir":"/var/lib/postgresql/16/one","running":true,"startConf":"auto","k2Named":true,"walArchive":true}"#;
const B: &str = r#"{"major":16,"name":"two","port":5434,"dataDir":"/var/lib/postgresql/16/two","running":true,"startConf":"auto","k2Named":true,"walArchive":true}"#;
const MAIN: &str = r#"{"major":16,"name":"main","port":5432,"dataDir":"/var/lib/postgresql/16/main","running":true,"startConf":"auto"}"#;

fn reset(status: &str) {
    k2_core::db::init_for_tests();
    let db = k2_core::db::shared();
    let conn = db.lock();
    for t in ["sql_server", "sql_clusters", "sql_databases", "sql_grants", "sql_moves"] {
        conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
    }
    conn.execute(
        "INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, ?1, 16, 'localhost', 1)",
        [status],
    )
    .unwrap();
}

/// A record as K2 wrote it, `created_at` = `at`.
fn record(major: u32, name: &str, port: u16, owner: Option<&str>, at: i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut c = Cluster::layout(major, port, if name == "main" { "baked" } else { "created" });
    if name != "main" {
        c.name = name.into();
        c.data_dir = k2_root_proto::pg_named::data_dir(major, name);
        c.unit = k2_root_proto::pg_named::unit(major, name);
        c.owner_project = owner.map(str::to_string);
        c.wal_archive = true;
    }
    c.state = "online".into();
    record_in(&conn, &c, true).unwrap();
    conn.execute("UPDATE sql_clusters SET created_at = ?3 WHERE major = ?1 AND name = ?2", rusqlite::params![major as i64, name, at]).unwrap();
}

fn db_row(id: &str, project: &str, name: &str, major: Option<i64>, cluster: Option<&str>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO sql_databases (id, project_id, name, status, created_at, cluster_major, cluster_name) VALUES (?1, ?2, ?3, 'active', 1, ?4, ?5)",
        rusqlite::params![id, project, name, major, cluster],
    )
    .unwrap();
}

fn where_is(id: &str) -> (Option<i64>, Option<String>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT cluster_major, cluster_name FROM sql_databases WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
}

/// The helper of a box with these clusters (protocol 15+), and each one's
/// databases for the stray repair.
fn box_ops(rows: &[&str], ports: &str, dbs: &[(&str, &str)]) -> FakeSystemOps {
    let mut ops = FakeSystemOps::baked();
    let q = &mut ops.query_answers;
    for k in ["helper pgmajor", "helper pgnamed"] {
        q.insert(k.into(), String::new());
    }
    q.insert("helper clusters".into(), format!("{{\"clusters\":[{}]}}", rows.join(",")));
    q.insert("pg_wrapper ports".into(), ports.into());
    for n in ["one", "two", "main"] {
        q.insert(format!("is-active {}", k2_root_proto::pg_named::unit(16, n)), "active".into());
    }
    for (wire, names) in dbs {
        q.insert(format!("psql {wire} postgres|SELECT datname FROM pg_catalog.pg_database"), names.to_string());
    }
    ops
}

fn bare_psql(ops: &FakeSystemOps) -> Vec<String> {
    ops.recorded().into_iter().filter(|l| l.starts_with("helper psql -d") || l.starts_with("pg_wrapper refused")).collect()
}

/// The field box: status healthy after a re-run enable, every call names
/// its cluster, the 5432 record is gone and the database it sent astray is
/// recorded where it is.
#[test]
fn two_named_clusters_and_no_5432_enable_status_and_the_poller_name_their_cluster() {
    let _g = crate::sql_server_test_lock();
    reset("error");
    record(16, "main", 5432, None, 1);
    record(16, "one", 5433, Some("p-a"), 2);
    record(16, "two", 5434, Some("p-b"), 3);
    db_row("d-a", "p-a", "ws_a", Some(16), Some("one"));
    db_row("d-b", "p-b", "ws_b", Some(16), Some("two"));
    // Made while 16/one was the only cluster: recorded on "16/main", in 16/one.
    db_row("d-x", "p-x", "ws_x", Some(16), None);
    let ops = box_ops(&[A, B], "5433,5434", &[("16-one", "postgres\nws_a\nws_x"), ("16-two", "postgres\nws_b")]);

    let v = crate::supervisor::enable_with(&ops).unwrap_or_else(|e| panic!("enable: {e:?}; {:?}", ops.recorded()));
    assert_eq!((v["state"].as_str(), v["installedMajor"].as_i64()), (Some("running"), Some(16)), "{v}");
    assert_eq!(crate::supervisor::current_status().as_deref(), Some("running"));
    assert!(bare_psql(&ops).is_empty(), "no call leans on pg_wrapper: {:?}", ops.recorded());
    let named: Vec<String> = ops.recorded().into_iter().filter(|l| l.starts_with("helper psql --cluster 16-one -d postgres")).collect();
    assert!(named.len() >= 2, "the GUC pins and the version read go to 16/one: {:?}", ops.recorded());

    // The records: only the clusters the box has; ws_x where it is.
    let ports: Vec<u16> = list().iter().map(|c| c.port).collect();
    assert_eq!(ports, [5433, 5434], "{:?}", list());
    assert_eq!(where_is("d-x"), (Some(16), Some("one".into())));
    assert_eq!(for_db("ws_x").unwrap().label(), "16/one");
    let home = primary();
    assert_eq!((home.label(), home.port, home.synthesized), ("16/one".to_string(), 5433, false));
    // The default for new databases: the major of 16/one, in K2's own 16/main
    // (never another workspace's named cluster).
    let s = crate::supervisor::status_json(false);
    assert_eq!(s["defaultMajor"], 16, "{s}");
    assert_eq!(s["defaultMajorSource"], "home", "{s}");
    assert!(s["defaultCluster"].as_str().is_some_and(|n| n.starts_with("in 16/main, which")), "{s}");
    assert_eq!(s["homeCluster"]["label"], "16/one", "{s}");
    let cl: Vec<u64> = s["clusters"].as_array().unwrap().iter().map(|c| c["port"].as_u64().unwrap()).collect();
    assert_eq!(cl, [5433, 5434], "status lists only the clusters the box has: {s}");

    // The poller: healthy, its ping names 16/one.
    let before = ops.recorded().len();
    let h = crate::supervisor::refresh_health_with(&ops);
    assert_eq!(h["state"], "running", "{h}");
    let polled: Vec<String> = ops.recorded()[before..].iter().filter(|l| l.starts_with("helper psql")).cloned().collect();
    assert!(!polled.is_empty() && polled.iter().all(|l| l.starts_with("helper psql --cluster 16-one -d postgres")), "{polled:?}");
    assert!(bare_psql(&ops).is_empty(), "{:?}", ops.recorded());
}

/// A database of that name another record already holds on the cluster
/// where it is found is that record's: never re-pointed, and the 5432
/// record stays (a database is still recorded there).
#[test]
fn a_stray_whose_name_another_record_holds_there_is_left_alone() {
    let _g = crate::sql_server_test_lock();
    reset("running");
    record(16, "main", 5432, None, 1);
    record(16, "one", 5433, Some("p-a"), 2);
    record(16, "two", 5434, Some("p-b"), 3);
    db_row("d-a", "p-a", "ws_dup", Some(16), Some("one"));
    db_row("d-x", "p-x", "ws_dup", Some(16), None);
    let ops = box_ops(&[A, B], "5433,5434", &[("16-one", "postgres\nws_dup"), ("16-two", "postgres")]);
    reconcile(&ops).unwrap();
    assert_eq!(where_is("d-x"), (Some(16), None));
    assert!(list().iter().any(|c| c.port == 5432), "kept while a database is recorded there");
}

/// One named cluster and no 5432 (pg_wrapper picks it): an enable from
/// here never records a 5432 cluster.
#[test]
fn one_named_cluster_and_no_5432_records_no_5432_cluster() {
    let _g = crate::sql_server_test_lock();
    reset("error");
    record(16, "one", 5433, Some("p-a"), 2);
    let ops = box_ops(&[A], "5433", &[("16-one", "postgres")]);
    crate::supervisor::enable_with(&ops).unwrap_or_else(|e| panic!("enable: {e:?}"));
    assert!(list().iter().all(|c| c.port != 5432), "{:?}", list());
    assert!(bare_psql(&ops).is_empty(), "{:?}", ops.recorded());
    assert_eq!(crate::supervisor::status_json(false)["defaultMajorSource"], "home");
}

/// The classic box: one 16/main on 5432. A protocol-8 helper keeps today's
/// bare argv and status; one that takes `--cluster` is told `16`.
#[test]
fn the_classic_5432_box_is_as_it_was() {
    let _g = crate::sql_server_test_lock();
    reset("error");
    let old = FakeSystemOps::baked();
    crate::supervisor::enable_with(&old).unwrap_or_else(|e| panic!("enable: {e:?}"));
    assert!(old.recorded().iter().any(|l| l.starts_with("helper psql -d postgres")), "{:?}", old.recorded());
    assert!(old.recorded().iter().all(|l| !l.contains("--cluster")), "{:?}", old.recorded());
    let p = primary();
    assert_eq!((p.label(), p.port, p.synthesized), ("16/main".to_string(), 5432, false));
    let s = crate::supervisor::status_json(false);
    assert_eq!(s["defaultMajorSource"], "primary", "{s}");
    assert!(s["defaultCluster"].is_null() && s["homeCluster"].is_null(), "{s}");

    reset("error");
    let new = box_ops(&[MAIN], "5432", &[]);
    crate::supervisor::enable_with(&new).unwrap_or_else(|e| panic!("enable: {e:?}"));
    assert!(bare_psql(&new).is_empty(), "{:?}", new.recorded());
    assert!(new.recorded().iter().any(|l| l.starts_with("helper psql --cluster 16 -d postgres")), "{:?}", new.recorded());
    assert_eq!(list().iter().map(|c| c.port).collect::<Vec<_>>(), [5432]);
    assert_eq!(crate::supervisor::status_json(false)["defaultMajorSource"], "primary");
}

/// A 16/main on 5432 made after the named clusters (it holds nothing): it
/// is the home cluster, the record is kept, and the database an older
/// enable recorded on it while it wasn't there is recorded where it is.
#[test]
fn a_5432_main_beside_named_clusters_is_home_and_the_stray_is_found() {
    let _g = crate::sql_server_test_lock();
    reset("running");
    record(16, "main", 5432, None, 1);
    record(16, "one", 5433, Some("p-a"), 2);
    record(16, "two", 5434, Some("p-b"), 3);
    db_row("d-a", "p-a", "ws_a", Some(16), Some("one"));
    db_row("d-x", "p-x", "ws_x", Some(16), None);
    let ops = box_ops(&[MAIN, A, B], "5432,5433,5434", &[("16", "postgres"), ("16-one", "postgres\nws_a\nws_x"), ("16-two", "postgres")]);
    crate::supervisor::enable_with(&ops).unwrap_or_else(|e| panic!("enable: {e:?}; {:?}", ops.recorded()));
    assert_eq!(list().iter().map(|c| c.port).collect::<Vec<_>>(), [5432, 5433, 5434]);
    assert_eq!(where_is("d-x"), (Some(16), Some("one".into())));
    assert_eq!(where_is("d-a"), (Some(16), Some("one".into())));
    assert_eq!(primary().label(), "16/main");
    assert!(bare_psql(&ops).is_empty(), "{:?}", ops.recorded());
    let s = crate::supervisor::status_json(false);
    assert_eq!(s["defaultMajorSource"], "primary", "{s}");
    assert!(s["defaultCluster"].is_null() && s["homeCluster"].is_null(), "{s}");
    let h = crate::supervisor::refresh_health_with(&ops);
    assert_eq!(h["state"], "running", "{h}");
}

/// `main` stays refused as a named cluster's name, and says why: it is the
/// major's own cluster, made when a plain create needs it.
#[test]
fn main_is_not_a_named_cluster_and_the_refusal_says_why() {
    let _g = crate::sql_server_test_lock();
    reset("running");
    let ops = box_ops(&[A], "5433", &[]);
    match ensure_named_cluster(&ops, 16, "main", None, false, "p-a") {
        Err(EnsureError::Usage(h)) => assert!(h.starts_with("main is the 16/main cluster") && h.contains("db create"), "{h}"),
        other => panic!("{other:?}"),
    }
    assert!(ops.recorded().iter().all(|l| !l.contains("ensure-cluster")), "nothing sent: {:?}", ops.recorded());
}
