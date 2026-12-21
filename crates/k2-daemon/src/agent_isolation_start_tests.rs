//! Whose session a start in a folder is: the workspace the folder is, or
//! the fenced one it belongs to. Both spawn doors, the recovered start, the
//! launch and the delegate.
use super::*;

/// `<base>/<name>`, registered with this isolation mode.
fn workspace(base: &Path, name: &str, mode: &str) -> (String, PathBuf) {
    let dir = base.join(name);
    std::fs::create_dir_all(dir.join(".worktrees/k2-side/src")).expect("workspace");
    let dir = dunce::canonicalize(&dir).expect("canonical");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, isolation_mode) VALUES (?1, ?2, ?3, ?1, ?4)",
        rusqlite::params![id, name, dir.to_string_lossy(), mode],
    )
    .expect("project row");
    (id, dir)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A session's isolation carries the folder it starts in.
#[test]
fn a_fenced_start_carries_its_folder() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (held, dir) = workspace(home.path(), "held", "fence");
    let wt = dir.join(".worktrees/k2-side");
    let iso = for_spawn(&SessionId::new(), &held, &s(&wt), true, false).expect("fenced");
    assert!(iso.fence);
    assert_eq!((iso.workspace, iso.start), (Some(dir), Some(wt)));
}
