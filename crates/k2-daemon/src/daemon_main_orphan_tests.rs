//! The boot move of old heartbeat folders (`<dot>/agent/heartbeats/<name>`
//! to `<dot>/heartbeats/<name>`) is the workspace's own: nothing is moved
//! out of a folder that leads elsewhere, and nothing is made there.

use std::os::unix::fs::symlink;

use super::migrate_orphaned_agent_heartbeats;

const ELSEWHERE: &str = "text-of-a-file-elsewhere";

#[test]
fn the_boot_move_of_old_heartbeat_folders_stays_in_the_workspace() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let short = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    let ws = home.path().join(format!("ws-orphan-{short}"));
    std::fs::create_dir_all(ws.join(".k2/agent")).unwrap();
    let ws = dunce::canonicalize(&ws).unwrap();
    let id = format!("p-orphan-{short}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, ws.to_string_lossy()]).unwrap();
    }
    let projects: Vec<_> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::Project::list(&conn).unwrap().into_iter().filter(|p| p.id == id).collect()
    };
    assert_eq!(projects.len(), 1);

    // The old folder leads out of the workspace.
    let there = home.path().join("elsewhere-orphans");
    std::fs::create_dir_all(there.join("hb")).unwrap();
    std::fs::write(there.join("hb/WAKEUP.md"), ELSEWHERE).unwrap();
    symlink(&there, ws.join(".k2/agent/heartbeats")).unwrap();
    migrate_orphaned_agent_heartbeats(&projects);
    assert_eq!(std::fs::read_to_string(there.join("hb/WAKEUP.md")).unwrap(), ELSEWHERE, "the folder there is where it was");
    assert!(!ws.join(".k2/heartbeats/hb").exists(), "nothing of it is moved into the workspace");

    // The new folder leads out of the workspace: nothing is moved there.
    std::fs::remove_file(ws.join(".k2/agent/heartbeats")).unwrap();
    std::fs::create_dir_all(ws.join(".k2/agent/heartbeats/mine")).unwrap();
    std::fs::write(ws.join(".k2/agent/heartbeats/mine/WAKEUP.md"), "Mine.\n").unwrap();
    let target = home.path().join("elsewhere-target");
    std::fs::create_dir_all(&target).unwrap();
    // The first boot made the new folder in the workspace (empty): it is
    // replaced by a link out of the workspace.
    std::fs::remove_dir(ws.join(".k2/heartbeats")).unwrap();
    symlink(&target, ws.join(".k2/heartbeats")).unwrap();
    migrate_orphaned_agent_heartbeats(&projects);
    assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0, "nothing is made there");
    assert_eq!(std::fs::read_to_string(ws.join(".k2/agent/heartbeats/mine/WAKEUP.md")).unwrap(), "Mine.\n", "the old folder stays");

    // A plain workspace: the old folder moves to the new place.
    std::fs::remove_file(ws.join(".k2/heartbeats")).unwrap();
    migrate_orphaned_agent_heartbeats(&projects);
    assert_eq!(std::fs::read_to_string(ws.join(".k2/heartbeats/mine/WAKEUP.md")).unwrap(), "Mine.\n");
}
