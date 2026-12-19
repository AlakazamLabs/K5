//! Real Postgres: `db migrate` runs the files of a folder in the workspace,
//! and of any folder for a caller whose reach says so.
//!
//! `#[ignore]`: REALPG_MIGRATEDIR=1 and a Postgres server's binaries
//! (`REALPG_BIN`), as an ordinary user, on 16 and on 17. It makes its own
//! throwaway server under `/tmp` on the job's port for it (5492 alone).

use super::*;
use crate::test_pg::Server;

/// Its own server's port, in the compute job's own range.
static PORT: k2_core::test_env::JobPort = k2_core::test_env::JobPort::new(5492);

#[test]
#[ignore = "needs REALPG_MIGRATEDIR=1 and a Postgres server's binaries (REALPG_BIN); makes its own throwaway server"]
fn real_pg_migrate_runs_files_in_the_workspace() {
    assert_eq!(std::env::var("REALPG_MIGRATEDIR").as_deref(), Ok("1"), "REALPG_MIGRATEDIR=1 marks the throwaway job");
    let (srv, _stop) = Server::start(*PORT, "migdir");
    if let Ok(want) = std::env::var("REALPG_MAJOR") {
        assert_eq!(want, srv.major().to_string(), "the server the job asked for");
    }
    eprintln!("server: Postgres {}", srv.major());
    let _home = k2_core::test_env::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let base = dunce::canonicalize(std::env::temp_dir()).unwrap().join(format!("k2-migdir-{}", uuid::Uuid::new_v4()));
    let (ws, away) = (base.join("ws"), base.join("away"));
    std::fs::create_dir_all(ws.join("sql")).unwrap();
    std::fs::create_dir_all(&away).unwrap();
    std::fs::write(ws.join("sql/0001_here.sql"), "CREATE TABLE here (id int);\n").unwrap();
    std::fs::write(away.join("0002_away.sql"), "CREATE TABLE away (id int);\n").unwrap();
    std::os::unix::fs::symlink(&away, ws.join("linked")).unwrap();
    let path = ws.to_string_lossy().into_owned();
    let pid = insert_project("migrate-dir", &path);
    let secrets = crate::secrets::FileSecretStore::default();
    let db = ops::create_database(srv, &secrets, &pid, 1, None, None).expect("create")["name"].as_str().expect("name").to_string();
    let tables = || srv.su(&db, "SELECT tablename FROM pg_tables WHERE schemaname = 'public' AND left(tablename, 3) <> '_k2' ORDER BY 1;");

    for dir in [away.to_string_lossy().as_ref(), "../away", "linked"] {
        let e = ops::migrate(srv, &secrets, &pid, &path, Some(dir)).expect_err(dir);
        assert_eq!(e.code(), "usage", "{dir}: {}", e.hint());
        assert!(tables().is_empty(), "{dir}: {:?}", tables());
    }
    let here = ws.join("sql").to_string_lossy().into_owned();
    ops::migrate(srv, &secrets, &pid, &path, Some(&here)).expect("a full path in the workspace");
    assert_eq!(tables(), ["here"]);
    let away = away.to_string_lossy().into_owned();
    ops::migrate_db_from(srv, &secrets, &pid, None, &path, Some(&away), ops::MigrateReach::Anywhere).expect("the owner's folder");
    assert_eq!(tables(), ["away", "here"]);
    let _ = std::fs::remove_dir_all(base);
}
