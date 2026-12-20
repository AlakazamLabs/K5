use crate::ops;
use crate::secrets::MemSecretStore;
use crate::sysops::FakeSystemOps;
use std::time::{Duration, Instant};

/// A create or a drop has the turn: a grant holds its database, makes no
/// login yet, and goes on after it.
#[test]
fn a_grant_makes_the_login_in_its_turn() {
    let _g = crate::sql_server_test_lock();
    k2_core::db::init_for_tests();
    let dirs = ["a", "b"].map(|t| std::env::temp_dir().join(format!("k2-sql-turn-{t}-{}", uuid::Uuid::new_v4())));
    let ids = [0, 1].map(|_| uuid::Uuid::new_v4().to_string());
    {
        let h = k2_core::db::shared();
        let conn = h.lock();
        for t in ["sql_grants", "sql_databases", "sql_clusters", "sql_server"] {
            conn.execute(&format!("DELETE FROM {t}"), []).unwrap();
        }
        conn.execute("INSERT INTO sql_server (id, status, installed_major, listen, updated_at) VALUES (1, 'running', 16, 'localhost', 1)", []).unwrap();
        for (id, dir) in ids.iter().zip(&dirs) {
            std::fs::create_dir_all(dir).unwrap();
            let name = format!("sql-turn-{}", &id[..8]);
            conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", [id.as_str(), &name, &dir.to_string_lossy()]).unwrap();
        }
    }
    let (ops, secrets) = (FakeSystemOps::baked(), MemSecretStore::default());
    let created = ops::create_database(&ops, &secrets, &ids[0], 1, None, None).map_err(|e| e.hint().to_string()).expect("create");
    let db = created["name"].as_str().unwrap().to_string();
    let login = ops::default_agent_role(&ids[1]);
    // Only what comes after the create: its checks may name every login.
    let from = ops.pg.lock().unwrap().helper_sql.len();
    let made = || ops.pg.lock().unwrap().helper_sql[from..].iter().any(|s| s.contains(&login));
    let turn = ops::turn::take();
    std::thread::scope(|s| {
        let grant = s.spawn(|| ops::grant_access(&ops, &secrets, None, &db, &ids[1], "read", false, &[]).map_err(|e| e.hint().to_string()));
        let until = Instant::now() + Duration::from_secs(20);
        while crate::switch::DbBusy::take(&db).is_ok() && !grant.is_finished() {
            assert!(Instant::now() < until, "the grant never took its database");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        assert!(!grant.is_finished() && !made(), "not before its turn");
        drop(turn);
        grant.join().unwrap().expect("grant");
    });
    assert!(made());
    let kept: i64 = k2_core::db::shared()
        .lock()
        .query_row("SELECT count(*) FROM sql_grants WHERE project_id = ?1 AND agent_secret_ref IS NOT NULL", [&ids[1]], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 1, "on record");
    for d in dirs {
        let _ = std::fs::remove_dir_all(d);
    }
}
