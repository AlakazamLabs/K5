//! `POST /cli/db/create` shows the password only inside the daemon's own
//! scope for it (`create_with_the_whole_address`).

use super::*;

/// A create shows the password only inside the daemon's own scope for
/// it; whatever its body says, and never for a test database.
#[test]
fn a_create_shows_the_password_only_when_the_daemon_says_so() {
    let _home = k2_core::test_env::TempHome::new();
    let _g = sql_server_test_lock();
    k2_core::db::init_for_tests();
    seed_running_sidecar();
    let dir = std::env::temp_dir().join(format!("k2-sql-whole-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.to_string_lossy().into_owned();
    insert_project("sql-whole", &path);
    let fake = Box::leak(Box::new(FakeSystemOps::baked()));
    let create = |body: serde_json::Value| {
        let r = routes::handle_create(body.to_string().as_bytes());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("JSON");
        let creds = v["dsn"].as_str().expect("dsn").split_once("://").and_then(|(_, r)| r.rsplit_once('@')).expect("user@host").0.to_string();
        (v["dsnHasPassword"].clone(), creds.contains(':'), v["next"].is_string())
    };
    let hidden = (serde_json::json!(false), false, true);
    routes::with_fake_ops(fake, || {
        assert_eq!(create(serde_json::json!({ "project": path })), hidden);
        for said in [serde_json::json!(true), serde_json::json!("1"), serde_json::json!(1)] {
            assert_eq!(create(serde_json::json!({ "project": path, "reveal": said })), hidden, "a body's word is no daemon's");
        }
        let whole = routes::create_with_the_whole_address(true, || create(serde_json::json!({ "project": path })));
        assert_eq!(whole, (serde_json::json!(true), true, true));
        let r = routes::create_with_the_whole_address(true, || routes::handle_create(serde_json::json!({ "project": path, "test": true }).to_string().as_bytes()));
        assert!(r.status == "200 OK" && r.body.contains("\"dsnHasPassword\":false"), "a test database: {}", r.status);
        assert_eq!(routes::create_with_the_whole_address(false, || create(serde_json::json!({ "project": path }))), hidden);
        assert_eq!(create(serde_json::json!({ "project": path })), hidden, "the scope ends with its call");
    });
    let _ = std::fs::remove_dir_all(dir);
}
