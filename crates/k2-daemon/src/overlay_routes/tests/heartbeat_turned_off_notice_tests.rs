//! A heartbeat auto-disabled after repeated failures (0.46.17): the real
//! failure policy with the live Thread and bus posts exactly one system
//! row on the agent's Thread, with its button, and one
//! `heartbeat_turned_off` event.

use super::*;
use crate::heartbeat_launch::{record_fire_failure_in, MAX_CONSECUTIVE_FAILURES};
use crate::heartbeat_turned_off::LiveEffects;
use crate::session_events::SessionEvent;
use k2_core::db::schema::AgentHeartbeat;

fn notices(handle: &str) -> Vec<serde_json::Value> {
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle)])).expect("GET thread"));
    snap["items"].as_array().expect("items").iter().filter(|i| i["doc"].get("systemNotice").is_some()).cloned().collect()
}

fn morning(project_id: &str) -> AgentHeartbeat {
    let db = k2_core::db::shared();
    let conn = db.lock();
    AgentHeartbeat::get_by_name(&conn, project_id, "morning").expect("query").expect("row")
}

#[test]
fn an_auto_disable_is_one_system_row_and_one_event() {
    let _home_lock = crate::test_support::lock_home();
    let handle = format!("hbto{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentHeartbeat::insert(
            &conn,
            &uuid::Uuid::new_v4().to_string(),
            &project_id,
            "morning",
            "daily",
            r#"{"time":"09:00"}"#,
            ".k2/heartbeats/morning/WAKEUP.md",
            true,
        )
        .expect("insert heartbeat");
    }
    let mut rx = crate::session_events::subscribe();
    let now = chrono::Utc::now().timestamp();
    for i in 1..=MAX_CONSECUTIVE_FAILURES {
        let hb = morning(&project_id);
        record_fire_failure_in(&LiveEffects, &project_id, &handle, &hb, "resume spawn failed: exit status 1", now + i);
    }
    assert!(!morning(&project_id).enabled, "turned off");

    let rows = notices(&handle);
    assert_eq!(rows.len(), 1, "exactly one notice: {rows:?}");
    let doc = &rows[0]["doc"];
    assert_eq!(doc["author"], serde_json::json!({"kind": "system", "login": "k2"}), "{doc}");
    assert_eq!(
        doc["body"],
        format!("{handle}'s heartbeat 'morning' was turned off after 5 failed runs (resume spawn failed: exit status 1).")
    );
    assert_eq!(
        doc["systemNotice"],
        serde_json::json!({
            "kind": "action",
            "code": "heartbeat.auto_disabled",
            "actions": [{
                "id": "heartbeat_enable",
                "label": "Turn it back on",
                "route": "/cli/heartbeat/enable",
                "body": {"project": handle, "name": "morning", "enabled": true}
            }]
        }),
        "{doc}"
    );

    let mut mine = Vec::new();
    while let Ok(e) = rx.try_recv() {
        if let SessionEvent::HeartbeatTurnedOff { ref workspace_id, .. } = e {
            if *workspace_id == project_id {
                mine.push(serde_json::to_value(&e).expect("json"));
            }
        }
    }
    assert_eq!(mine.len(), 1, "exactly one event: {mine:?}");
    let ev = &mine[0];
    assert_eq!(ev["kind"], "heartbeat_turned_off");
    assert_eq!(ev["state"], "disabled");
    assert_eq!(ev["address"], handle.as_str());
    assert_eq!(ev["name"], "morning");
    assert_eq!(ev["failures"], 5);
    assert_eq!(ev["pausedUntil"], serde_json::Value::Null);
    assert_eq!(ev["noticeId"], rows[0]["id"]);
}

/// A ROLE.md the daemon doesn't read: the workspace's Thread says which file
/// and why, once, also after a restart; read again and wrong again is news.
#[cfg(unix)]
#[test]
fn a_context_file_that_is_not_read_is_told_once() {
    use k2_core::workspace::{own_file, skill_regen::write_workspace_skill_file};
    let home = crate::test_support::TempHome::new();
    crate::heartbeat_wait::install_listener();
    let handle = format!("ownf{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let ws = home.path().join("agents").join(&handle);
    std::fs::create_dir_all(ws.join(".k2/agent")).unwrap();
    let path = ws.to_string_lossy().into_owned();
    k2_core::db::shared().lock().execute("UPDATE projects SET path = ?1 WHERE id = ?2", params![path, project_id]).unwrap();
    let role = ws.join(".k2/agent/ROLE.md");
    let private = k2_core::paths::k2_home().join("private.md");
    std::fs::write(&private, "text-of-the-linked-file\n").unwrap();
    let lead_away = || std::os::unix::fs::symlink(&private, &role).unwrap();

    lead_away();
    for _ in 0..3 {
        write_workspace_skill_file(&path);
    }
    let rows = notices(&handle);
    assert_eq!(rows.len(), 1, "once: {rows:?}");
    let doc = &rows[0]["doc"];
    assert_eq!(doc["systemNotice"], serde_json::json!({"kind": "action", "code": "context.file_not_read"}), "{doc}");
    let body = doc["body"].as_str().expect("body");
    assert!(body.contains("`.k2/agent/ROLE.md`") && body.contains("own folder") && !body.contains("text-of"), "{body}");
    assert!(std::fs::read_to_string(ws.join(".k2/AGENTS.md")).unwrap().contains(body), "the agent reads the same words");

    own_file::restart_for_test();
    write_workspace_skill_file(&path);
    assert_eq!(notices(&handle).len(), 1, "a restart says nothing new");

    std::fs::remove_file(&role).unwrap();
    std::fs::write(&role, "Invoices\n").unwrap();
    write_workspace_skill_file(&path);
    std::fs::remove_file(&role).unwrap();
    lead_away();
    write_workspace_skill_file(&path);
    assert_eq!(notices(&handle).len(), 2, "wrong again after it was right");
}
