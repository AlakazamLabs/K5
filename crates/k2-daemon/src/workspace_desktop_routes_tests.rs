//! "Desktop mode" (0363) routes, fail loud: the checks before the store.

use super::*;

/// A project with Desktop mode on and one workspace: `(project, workspace)`.
fn seed() -> (String, String) {
    k2_core::db::init_for_tests();
    let id = format!("p-desk-{}", uuid::Uuid::new_v4());
    let path = format!("/tmp/k2-desk-routes-{id}");
    let ws = format!("w-{id}");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, desktop_mode) VALUES (?1, 'website', ?2, 1)", rusqlite::params![id, path]).expect("seed project");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", rusqlite::params![ws, id]).expect("seed workspace");
    (id, ws)
}

fn op_body(project: &str, workspace: &str, ops: &str) -> Vec<u8> {
    format!(r#"{{"projectId":"{project}","workspaceId":"{workspace}","ops":{ops}}}"#).into_bytes()
}

#[test]
fn guard_op_checks_size_project_workspace_and_count() {
    let (id, ws) = seed();
    assert_eq!(handle_op(&vec![b' '; BODY_MAX + 1], None).status, "413 Payload Too Large");
    assert_eq!(handle_op(&op_body("no-such", &ws, "[]"), None).status, "404 Not Found");
    assert!(handle_op(&op_body(&id, "", "[]"), None).status.starts_with("400"));
    assert!(handle_op(&op_body(&id, &"w".repeat(129), "[]"), None).status.starts_with("400"));
    let many = (0..=k2_core::workspace_desktop::MAX_OPS).map(|_| r#"{"op":"pin","on":true}"#).collect::<Vec<_>>().join(",");
    assert!(handle_op(&op_body(&id, &ws, &format!("[{many}]")), None).status.starts_with("400"));
    assert!(handle_op(br#"{"projectId":"x","workspaceId":"w","ops":[],"z":1}"#, None).status.starts_with("400"), "unknown fields refused");
    let r = handle_op(&op_body(&id, "w-made-up", r#"[{"op":"pin","on":true}]"#), None);
    assert_eq!(r.status, "404 Not Found", "{}", r.body);
    assert!(r.body.contains("workspace_not_found"), "{}", r.body);
}

#[test]
fn guard_op_applies_and_load_reads_it_back() {
    let (id, ws) = seed();
    let r = handle_op(&op_body(&id, &ws, r#"[{"op":"place","id":"tab-1","r":[0,0,0.5,0.5]},{"op":"min","id":"tab-1","on":true}]"#), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!((v["revision"].as_i64(), v["changed"].as_bool()), (Some(1), Some(true)));
    let params: HashMap<String, String> = [("project_id".to_string(), id.clone()), ("workspace_id".to_string(), ws.clone())].into();
    let r = handle_load(&params);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["state"]["windows"]["tab-1"]["min"], true);
    assert_eq!(v["revision"], 1);
    let bad: HashMap<String, String> = [("project_id".to_string(), "no-such".to_string()), ("workspace_id".to_string(), ws)].into();
    assert_eq!(handle_load(&bad).status, "404 Not Found");
}

#[test]
fn guard_op_with_desktop_mode_off_is_409() {
    let (id, ws) = seed();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET desktop_mode = 0 WHERE id = ?1", rusqlite::params![id]).expect("switch off");
    }
    let r = handle_op(&op_body(&id, &ws, r#"[{"op":"pin","on":true}]"#), None);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains("desktop_mode_off"), "{}", r.body);
}
