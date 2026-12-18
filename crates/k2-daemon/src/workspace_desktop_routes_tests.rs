//! "Desktop mode" (0363) routes, fail loud: the checks before the store.

use super::*;

fn seed() -> (String, String) {
    k2_core::db::init_for_tests();
    let id = format!("p-desk-{}", uuid::Uuid::new_v4());
    let path = format!("/tmp/k2-desk-routes-{id}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'website', ?2)", rusqlite::params![id, path]).expect("seed project");
    (id, path)
}

fn op_body(project: &str, workspace: &str, ops: &str) -> Vec<u8> {
    format!(r#"{{"projectId":"{project}","workspaceId":"{workspace}","ops":{ops}}}"#).into_bytes()
}

#[test]
fn guard_op_checks_size_project_workspace_and_count() {
    let (id, _) = seed();
    assert_eq!(handle_op(&vec![b' '; BODY_MAX + 1]).status, "413 Payload Too Large");
    assert_eq!(handle_op(&op_body("no-such", "w", "[]")).status, "404 Not Found");
    assert!(handle_op(&op_body(&id, "", "[]")).status.starts_with("400"));
    assert!(handle_op(&op_body(&id, &"w".repeat(129), "[]")).status.starts_with("400"));
    let many = (0..=k2_core::workspace_desktop::MAX_OPS).map(|_| r#"{"op":"pin","on":true}"#).collect::<Vec<_>>().join(",");
    assert!(handle_op(&op_body(&id, "w", &format!("[{many}]"))).status.starts_with("400"));
    assert!(handle_op(br#"{"projectId":"x","workspaceId":"w","ops":[],"z":1}"#).status.starts_with("400"), "unknown fields refused");
}

#[test]
fn guard_op_applies_and_load_reads_it_back() {
    let (id, _) = seed();
    let r = handle_op(&op_body(&id, "w", r#"[{"op":"place","id":"tab-1","r":[0,0,0.5,0.5]},{"op":"min","id":"tab-1","on":true}]"#));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((v["revision"].as_i64(), v["changed"].as_bool()), (Some(1), Some(true)));
    let params: HashMap<String, String> = [("project_id".to_string(), id.clone()), ("workspace_id".to_string(), "w".to_string())].into();
    let r = handle_load(&params);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["state"]["windows"]["tab-1"]["min"], true);
    assert_eq!(v["revision"], 1);
    let bad: HashMap<String, String> = [("project_id".to_string(), "no-such".to_string()), ("workspace_id".to_string(), "w".to_string())].into();
    assert_eq!(handle_load(&bad).status, "404 Not Found");
}
