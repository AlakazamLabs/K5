//! The doctor's list of logins that hold a role that reaches past their
//! database, on the in-memory Postgres stand-in. What real servers answer is
//! `real_pg_bind_roles`'s.

use super::*;

fn reached(login: &str, granted: &str, role: &str, attr: &str) -> serde_json::Value {
    let mut v = serde_json::json!({
        "login": login, "granted": granted, "role": role,
        "superuser": false, "createrole": false, "replication": false, "bypassrls": false,
    });
    if !attr.is_empty() {
        assert!(v.get(attr).is_some(), "{attr} is a field");
        v[attr] = serde_json::json!(true);
    }
    v
}

fn recorded(db: &str) -> Option<String> {
    k2_core::db::shared()
        .lock()
        .query_row("SELECT bind_role FROM sql_databases WHERE name = ?1", [db], |r| r.get(0))
        .expect("the database's record")
}

#[test]
fn the_doctor_lists_recorded_binds_and_leaves_them() {
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-bind-doctor-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let pid = insert_project("bind-doctor", &dir.to_string_lossy());
    let ops = FakeSystemOps::baked();
    let secrets = MemSecretStore::default();
    let db = ops::create_database(&ops, &secrets, &pid, 1, None, None).expect("create")["name"].as_str().expect("name").to_string();
    let agent = format!("{db}_agent");
    ops::bind_role(&ops, Some(&db), Some(&pid), "ops_role").expect("bound while it was plain");

    let plain = supervisor::doctor_with(&ops);
    assert_eq!(plain["heldBindRoles"], serde_json::json!([]));
    assert_eq!(plain["bindRolesNotChecked"], serde_json::json!([]));

    ops.pg.lock().expect("pg").role_reach = Some(
        serde_json::json!([
            reached(&agent, "app_reader", "app_reader", ""),
            reached(&agent, "ops_role", "ops_role", ""),
            reached(&agent, "ops_role", "inner", "superuser"),
            reached(&agent, "ops_role", "pg_monitor", ""),
        ])
        .to_string(),
    );
    let before = ops.pg.lock().expect("pg").helper_sql.len();
    let v = supervisor::doctor_with(&ops);
    assert_eq!(
        v["heldBindRoles"],
        serde_json::json!([{
            "database": db, "login": agent, "role": "ops_role", "recorded": true,
            "problem": "role ops_role is a member of inner, which is a superuser",
        }]),
        "one line per granted role: {v}"
    );
    assert_eq!(v["ok"], plain["ok"], "the server's health is its own answer");
    let hint = v["hint"].as_str().expect("the person output prints the hint");
    assert!(hint.contains("member of inner") && hint.contains(&format!("--role {agent}")) && hint.contains(&format!("REVOKE \"ops_role\" FROM \"{agent}\"")), "{hint}");
    let sent = ops.pg.lock().expect("pg").helper_sql[before..].join("\n").to_ascii_uppercase();
    assert!(!sent.contains("GRANT \"") && !sent.contains("REVOKE"), "the doctor only reads: {sent}");
    assert_eq!(recorded(&db).as_deref(), Some("ops_role"));

    // A plain role with rights in two databases: said, with what it means.
    let mut two = reached(&agent, "ops_role", "ops_role", "");
    two["databases"] = serde_json::json!([db, "shop"]);
    ops.pg.lock().expect("pg").role_reach = Some(serde_json::json!([two]).to_string());
    let v = supervisor::doctor_with(&ops);
    let (listed, hint) = (&v["heldBindRoles"][0], v["hint"].as_str().expect("hint"));
    assert!(listed["role"] == "ops_role" && listed["databases"] == serde_json::json!([db, "shop"]), "{v}");
    assert!(hint.contains("in more than one database") && hint.contains("has its rights in each of those databases") && !hint.contains("REVOKE"), "{hint}");

    ops.pg.lock().expect("pg").role_reach = Some("garbage".into());
    let v = supervisor::doctor_with(&ops);
    assert_eq!(v["heldBindRoles"], serde_json::json!([]));
    assert!(!v["bindRolesNotChecked"].as_array().expect("list").is_empty(), "an unread answer is said: {v}");
    assert!(v["hint"].as_str().expect("hint").contains("bound roles not checked"), "{v}");
    let _ = std::fs::remove_dir_all(dir);
}
