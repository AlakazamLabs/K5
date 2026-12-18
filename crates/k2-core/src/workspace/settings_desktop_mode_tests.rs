//! "Desktop mode" (0363, experimental): the per-workspace switch defaults
//! off, round-trips '0' / '1' through the workspace setter, rides on the
//! projects list for every client, and refuses any other value without a
//! write.

use super::*;
use uuid::Uuid;

fn website() -> String {
    let path = format!("/tmp/k2-settings-test-desktop-{}-{}", std::process::id(), Uuid::new_v4());
    let db = crate::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path) VALUES (?1, 'website', ?2)",
        rusqlite::params![Uuid::new_v4().to_string(), path],
    )
    .expect("insert project row");
    path
}

fn stored(path: &str) -> i64 {
    let db = crate::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT desktop_mode FROM projects WHERE path = ?1", rusqlite::params![path], |r| r.get(0))
        .expect("project row")
}

fn listed(path: &str) -> crate::db::schema::Project {
    let db = crate::db::shared();
    let conn = db.lock();
    crate::db::schema::Project::list(&conn).expect("list").into_iter().find(|p| p.path == path).expect("row")
}

#[test]
fn guard_desktop_mode_defaults_0_and_round_trips_0_1() {
    let path = website();
    assert_eq!(stored(&path), 0, "0363 default is off");
    assert!(allowed_project_setting_fields().contains(&"desktop_mode"), "on the workspace/set allowlist");

    update_project_setting(&path, "desktop_mode", "1").expect("on");
    assert_eq!(stored(&path), 1);
    update_project_setting(&path, "desktop_mode", "0").expect("off");
    assert_eq!(stored(&path), 0);
}

#[test]
fn guard_desktop_mode_refuses_values_other_than_0_1() {
    let path = website();
    for bad in ["on", "true", "", "2", "auto", "-1"] {
        let err = update_project_setting(&path, "desktop_mode", bad).expect_err("only '0' or '1'");
        assert!(err.contains("desktop_mode"), "error must name the field, got {err}");
    }
    assert_eq!(stored(&path), 0, "a refused write changes nothing");
}

#[test]
fn guard_projects_list_carries_desktop_mode() {
    let path = website();
    let row = listed(&path);
    assert_eq!(row.desktop_mode, 0, "off on the list by default");
    assert_eq!(serde_json::to_value(&row).expect("json")["desktopMode"], 0, "camelCase on the wire");

    update_project_setting(&path, "desktop_mode", "1").expect("on");
    let row = listed(&path);
    assert_eq!(row.desktop_mode, 1, "the projects list carries it for every client");
    assert_eq!(serde_json::to_value(&row).expect("json")["desktopMode"], 1);
    let one = {
        let db = crate::db::shared();
        let conn = db.lock();
        crate::db::schema::Project::get(&conn, &row.id).expect("get")
    };
    assert_eq!(one.desktop_mode, 1, "Project::get carries it too");
    assert_eq!(one.sessions_in_thread, 0, "a neighbouring switch is untouched");
}
