//! Boot sweep marks (speed pass P7): a second boot sweeps no workspace, a
//! workspace added between boots is swept once, a new sweep version sweeps
//! them all again. The sweeps run on this thread against a scoped DB and a
//! temp `$HOME`, over empty workspace folders.

use super::*;
use k2_core::test_env::TempHome;

/// Every per-workspace boot sweep, in boot order. Returns the passes they
/// made.
fn boot_sweeps() -> usize {
    let before = boot_sweep_passes();
    run_workspace_unification_sweep();
    run_migrate_k2so_dot_dirs();
    run_workspace_legacy_migrations_sweep();
    run_migrate_legacy_slug_dirs();
    run_repair_cloned_session_paths();
    boot_sweep_passes() - before
}

const SWEEPS: usize = 5;

fn add_workspaces(home: &TempHome, from: usize, n: usize) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    for i in from..from + n {
        let path = home.path().join(format!("ws{i:03}"));
        std::fs::create_dir_all(&path).expect("workspace dir");
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), format!("ws{i:03}"), path.to_string_lossy()],
        )
        .expect("project");
    }
}

#[test]
fn a_second_boot_with_300_workspaces_sweeps_none_of_them() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 300);
    assert_eq!(boot_sweeps(), 300 * SWEEPS, "the first boot sweeps every workspace once per sweep");
    assert_eq!(boot_sweeps(), 0, "the second boot sweeps none");
}

#[test]
fn a_workspace_added_between_boots_is_swept_exactly_once() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 4);
    assert_eq!(boot_sweeps(), 4 * SWEEPS);
    add_workspaces(&home, 4, 1);
    assert_eq!(boot_sweeps(), SWEEPS, "only the new workspace, once per sweep");
    assert_eq!(boot_sweeps(), 0);
}

#[test]
fn a_new_sweep_version_sweeps_every_workspace_again() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 6);
    assert_eq!(boot_sweeps(), 6 * SWEEPS);
    // The legacy sweep's version follows K2's: an older K2 recorded it.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let key = format!("boot_sweep:{SWEEP_WORKSPACE_LEGACY}");
        let mark = k2_core::db::schema::SchedulerMeta::get(&conn, &key).expect("legacy mark");
        let older = mark.replace(&format!("1+{}", env!("CARGO_PKG_VERSION")), "1+0.0.1");
        assert_ne!(older, mark, "the mark names this K2's version: {mark}");
        k2_core::db::schema::SchedulerMeta::set(&conn, &key, &older).expect("set older");
    }
    assert_eq!(boot_sweeps(), 6, "the legacy sweep covers every workspace again; the others none");
}

#[test]
fn a_workspace_whose_folder_is_missing_is_swept_when_it_is_back() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 2);
    let gone = home.path().join("ws001");
    std::fs::remove_dir_all(&gone).expect("remove ws001");
    assert_eq!(boot_sweeps(), 1 * 3 + 2 * 2, "unification, dot dir and legacy skip a missing folder");
    std::fs::create_dir_all(&gone).expect("ws001 back");
    assert_eq!(boot_sweeps(), 3, "the three that skipped it sweep it now");
}

#[test]
fn with_the_marks_off_every_boot_sweeps_every_workspace() {
    let home = TempHome::new();
    let _off = k2_core::test_env::EnvVar::set("K2_BOOT_SWEEP_MARKS", "0");
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 3);
    assert_eq!(boot_sweeps(), 3 * SWEEPS);
    assert_eq!(boot_sweeps(), 3 * SWEEPS, "as before the marks");
}

/// A workspace whose old folders lead elsewhere: they stay, its neighbour is
/// swept, and it is owed again until the link is gone.
#[cfg(unix)]
#[test]
fn old_folders_behind_a_link_stay_and_are_owed_again() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 2);
    let (linked, plain, notes) = (home.path().join("ws000"), home.path().join("ws001"), home.path().join("notes"));
    for d in [&notes.join("daily"), &linked.join(".k2/work"), &linked.join(".k2/agent"), &plain.join(".k2/work/inbox")] {
        std::fs::create_dir_all(d).expect("folder");
    }
    std::fs::write(notes.join("a.md"), "mine").expect("note");
    std::fs::write(notes.join("daily/WAKEUP.md"), "mine").expect("wakeup");
    std::fs::write(plain.join(".k2/work/inbox/b.md"), "task").expect("task");
    std::os::unix::fs::symlink(&notes, linked.join(".k2/work/inbox")).expect("link");
    std::os::unix::fs::symlink(&notes, linked.join(".k2/agent/heartbeats")).expect("link");
    boot_sweeps();
    assert_eq!(std::fs::read_to_string(notes.join("a.md")).expect("the note stays"), "mine");
    assert_eq!(std::fs::read_to_string(notes.join("daily/WAKEUP.md")).expect("the wakeup stays"), "mine");
    assert!(plain.join(".k2/inbox/b.md").is_file(), "the neighbour's item moved");
    assert_eq!(boot_sweeps(), 2, "unification and the old folders are owed again, for that workspace alone");
    std::fs::remove_file(linked.join(".k2/work/inbox")).expect("unlink");
    std::fs::remove_file(linked.join(".k2/agent/heartbeats")).expect("unlink");
    assert_eq!(boot_sweeps(), 2);
    assert_eq!(boot_sweeps(), 0, "done once the links are gone");
}

/// The folders were moved long ago (the mark is there), but heartbeats still
/// lie in the old place behind a link: not done until they are looked at.
#[cfg(unix)]
#[test]
fn a_workspace_moved_before_is_owed_again_while_a_link_stops_its_heartbeats() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 1);
    let ws = home.path().join("ws000");
    std::fs::create_dir_all(ws.join(".k2/agent/heartbeats/weekly")).expect("folder");
    std::fs::write(ws.join(".k2/agent/heartbeats/weekly/WAKEUP.md"), "wake").expect("wakeup");
    std::fs::write(ws.join(".k2/.unification-0.37.0-done"), "version: 0.37.0\n").expect("mark");
    std::os::unix::fs::symlink(home.path().join("none"), ws.join(".k2/agents")).expect("link");
    boot_sweeps();
    assert!(ws.join(".k2/agent/heartbeats/weekly/WAKEUP.md").is_file(), "not in the list: it stays");
    std::fs::remove_file(ws.join(".k2/agents")).expect("unlink");
    boot_sweeps();
    assert!(ws.join(".k2/heartbeats/weekly/WAKEUP.md").is_file(), "moved once the link is gone");
    assert_eq!(boot_sweeps(), 0);
}

/// An item of the old work folder that has no place to go: the workspace is
/// owed again until it is moved.
#[test]
fn an_item_that_cant_be_moved_is_owed_again() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 1);
    let dot = home.path().join("ws000/.k2");
    for d in ["work/done", "inbox"] {
        std::fs::create_dir_all(dot.join(d)).expect("folder");
    }
    std::fs::write(dot.join("work/done/c.md"), "c").expect("item");
    std::fs::write(dot.join("inbox/done"), "a file where the folder goes").expect("file");
    boot_sweeps();
    assert!(dot.join("work/done/c.md").is_file(), "it stays");
    assert_eq!(boot_sweeps(), 1, "the old folders are owed again");
    std::fs::remove_file(dot.join("inbox/done")).expect("make room");
    assert_eq!(boot_sweeps(), 1);
    assert_eq!(std::fs::read_to_string(dot.join("inbox/done/c.md")).expect("moved"), "c");
    assert_eq!(boot_sweeps(), 0);
}

/// Old heartbeats that can't get to their place, since that is a link and
/// the workspace is held to its folder: owed again until it isn't one.
#[cfg(unix)]
#[test]
fn heartbeats_that_cant_be_placed_are_owed_again() {
    let home = TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspaces(&home, 0, 1);
    k2_core::db::shared().lock().execute("UPDATE projects SET isolation_mode = 'fence'", []).expect("fence");
    let (dot, out) = (home.path().join("ws000/.k2"), home.path().join("out"));
    std::fs::create_dir_all(&out).expect("folder");
    std::fs::create_dir_all(dot.join("agent/heartbeats/weekly")).expect("folder");
    std::fs::write(dot.join("agent/heartbeats/weekly/WAKEUP.md"), "wake").expect("wakeup");
    std::os::unix::fs::symlink(&out, dot.join("heartbeats")).expect("link");
    boot_sweeps();
    assert_eq!(std::fs::read_dir(&out).expect("out").count(), 0);
    std::fs::remove_file(dot.join("heartbeats")).expect("unlink");
    boot_sweeps();
    assert_eq!(std::fs::read_to_string(dot.join("heartbeats/weekly/WAKEUP.md")).expect("moved"), "wake");
    assert_eq!(boot_sweeps(), 0);
}
