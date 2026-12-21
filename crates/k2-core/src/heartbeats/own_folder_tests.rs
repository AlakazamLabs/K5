//! A heartbeat's folder, the boot repair of old heartbeat folders, and the
//! files a migration adds to (`.k2/logs/adoption-conflicts.log`, the
//! migration notice) are the workspace's own: behind a folder fence, what
//! leads out of the workspace is never renamed, moved, trashed or written to, and nothing
//! waits on a pipe.

use std::fs;
use std::os::unix::fs::{symlink, FileTypeExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::db::schema::AgentHeartbeat;

const ELSEWHERE: &str = "text-of-a-file-elsewhere";

struct Ws {
    home: crate::test_env::TempHome,
    path: String,
    id: String,
}

impl Ws {
    fn new() -> Ws {
        let home = crate::test_env::TempHome::new();
        crate::db::init_for_tests();
        let short = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
        let dir = home.path().join(format!("ws-own-{short}"));
        fs::create_dir_all(dir.join(".k2")).unwrap();
        let dir = fs::canonicalize(&dir).unwrap();
        let ws = Ws { path: dir.to_string_lossy().into_owned(), id: format!("p-own-{short}"), home };
        let db = crate::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![ws.id, ws.path]).unwrap();
        ws
    }

    fn root(&self) -> PathBuf {
        PathBuf::from(&self.path)
    }

    fn row(&self, name: &str, rel: &str) {
        let db = crate::db::shared();
        let conn = db.lock();
        AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &self.id, name, "hourly", "{}", rel, true).unwrap();
    }

    /// A folder outside the workspace holding `<name>/WAKEUP.md`.
    fn elsewhere(&self, tag: &str, name: &str) -> PathBuf {
        let there = self.home.path().join(format!("elsewhere-{tag}"));
        fs::create_dir_all(there.join(name)).unwrap();
        fs::write(there.join(name).join("WAKEUP.md"), ELSEWHERE).unwrap();
        there
    }

    /// `rel` (in the workspace) is a link to `there`.
    fn link(&self, rel: &str, there: &Path) {
        let at = self.root().join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink(there, at).unwrap();
    }
}

fn mkfifo(p: &Path) {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", p.display());
}

/// Run `f`; a wait on the pipe at `pipe` is let go after 4 s, so it fails
/// the test instead of hanging it.
fn at_once<R>(pipe: &Path, f: impl FnOnce() -> R) -> R {
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let t = std::thread::spawn({
        let (done, pipe) = (done.clone(), pipe.to_path_buf());
        move || {
            use std::os::unix::fs::OpenOptionsExt;
            let start = Instant::now();
            while !done.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(50));
                if start.elapsed() > Duration::from_secs(4) {
                    let _ = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
                }
            }
        }
    });
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    done.store(true, std::sync::atomic::Ordering::SeqCst);
    t.join().unwrap();
    assert!(took < Duration::from_secs(4), "it waited {took:?}");
    out
}

#[test]
fn a_heartbeat_folder_outside_the_workspace_is_never_renamed() {
    let w = Ws::new();
    crate::workspace::own_file::hold_for_test(&w.path);
    let there = w.elsewhere("rename", "old");
    w.link(".k2/heartbeats", &there);
    w.row("old", ".k2/heartbeats/old/WAKEUP.md");
    let r = super::k2_heartbeat_rename(w.path.clone(), "old".into(), "new".into());
    let e = r.expect_err("refused");
    assert!(e.contains("didn't write"), "it says why: {e}");
    assert!(there.join("old/WAKEUP.md").is_file(), "the folder there is where it was");
    assert!(!there.join("new").exists(), "nothing is made there");
}

#[test]
fn a_heartbeat_folder_in_the_workspace_is_renamed() {
    let w = Ws::new();
    fs::create_dir_all(w.root().join(".k2/heartbeats/old")).unwrap();
    fs::write(w.root().join(".k2/heartbeats/old/WAKEUP.md"), "Plain.\n").unwrap();
    w.row("old", ".k2/heartbeats/old/WAKEUP.md");
    super::k2_heartbeat_rename(w.path.clone(), "old".into(), "new".into()).expect("renamed");
    assert_eq!(fs::read_to_string(w.root().join(".k2/heartbeats/new/WAKEUP.md")).unwrap(), "Plain.\n");
}

#[test]
fn removing_a_heartbeat_never_trashes_a_folder_outside_the_workspace() {
    let w = Ws::new();
    crate::workspace::own_file::hold_for_test(&w.path);
    let there = w.elsewhere("remove", "gone");
    w.link(".k2/heartbeats", &there);
    w.row("gone", ".k2/heartbeats/gone/WAKEUP.md");
    super::k2_heartbeat_remove(w.path.clone(), "gone".into()).expect("the row is removed");
    assert_eq!(fs::read_to_string(there.join("gone/WAKEUP.md")).unwrap(), ELSEWHERE, "the folder there is as it was");
    let rows = super::k2_heartbeat_list(w.path.clone()).unwrap();
    assert!(!rows.iter().any(|h| h.name == "gone"), "the row is gone");

    // A heartbeat folder that is itself a link: left as it is too.
    let there = w.elsewhere("remove2", "linked");
    fs::remove_file(w.root().join(".k2/heartbeats")).unwrap();
    w.link(".k2/heartbeats/linked", &there.join("linked"));
    w.row("linked", ".k2/heartbeats/linked/WAKEUP.md");
    super::k2_heartbeat_remove(w.path.clone(), "linked".into()).expect("the row is removed");
    assert_eq!(fs::read_to_string(there.join("linked/WAKEUP.md")).unwrap(), ELSEWHERE, "the folder there is as it was");
}

#[test]
fn the_boot_repair_moves_nothing_from_outside_the_workspace() {
    let w = Ws::new();
    crate::workspace::own_file::hold_for_test(&w.path);
    // The old layout's folder leads out of the workspace.
    let there = w.elsewhere("repair", "hb");
    w.link(".k2/agent/heartbeats", &there);
    w.row("hb", ".k2/agent/heartbeats/hb/WAKEUP.md");
    crate::workspace::migrations::repair_mismigrated_heartbeats(&w.path);
    assert_eq!(fs::read_to_string(there.join("hb/WAKEUP.md")).unwrap(), ELSEWHERE, "the file there is where it was");
    let moved = w.root().join(".k2/heartbeats/hb/WAKEUP.md");
    assert!(fs::read_to_string(&moved).map(|t| !t.contains(ELSEWHERE)).unwrap_or(true), "nothing of it is in the workspace");
}

#[test]
fn the_migration_log_and_notice_are_only_the_workspaces_own() {
    let w = Ws::new();
    crate::workspace::own_file::hold_for_test(&w.path);
    // The log folder leads elsewhere: nothing is added there.
    let there = w.home.path().join("elsewhere-logs");
    fs::create_dir_all(&there).unwrap();
    w.link(".k2/logs", &there);
    crate::workspace::migrations::log_adoption_event(&w.path, "a line");
    assert_eq!(fs::read_dir(&there).unwrap().count(), 0, "nothing is made there");

    // The log is a link to a file elsewhere: it is not added to.
    fs::remove_file(w.root().join(".k2/logs")).unwrap();
    let file = w.home.path().join("elsewhere-log.txt");
    fs::write(&file, ELSEWHERE).unwrap();
    w.link(".k2/logs/adoption-conflicts.log", &file);
    crate::workspace::migrations::log_adoption_event(&w.path, "a line");
    assert_eq!(fs::read_to_string(&file).unwrap(), ELSEWHERE, "the file there is as it was");

    // A pipe: at once.
    fs::remove_file(w.root().join(".k2/logs/adoption-conflicts.log")).unwrap();
    let pipe = w.root().join(".k2/logs/adoption-conflicts.log");
    mkfifo(&pipe);
    at_once(&pipe, || crate::workspace::migrations::log_adoption_event(&w.path, "a line"));
    assert!(fs::symlink_metadata(&pipe).unwrap().file_type().is_fifo(), "the pipe is left as it is");

    // The migration notice: a link to a file elsewhere is not added to, and
    // a pipe holds nothing up.
    let notice = w.root().join(".k2/MIGRATION-0.32.7.md");
    w.link(".k2/MIGRATION-0.32.7.md", &file);
    crate::workspace::migrations::inject_first_migration_banner(&w.path, &[PathBuf::from("/x/archived.md")]);
    assert_eq!(fs::read_to_string(&file).unwrap(), ELSEWHERE, "the file there is as it was");
    fs::remove_file(&notice).unwrap();
    mkfifo(&notice);
    at_once(&notice, || crate::workspace::migrations::inject_first_migration_banner(&w.path, &[PathBuf::from("/x/archived.md")]));

    // A plain workspace: the log and the notice are written.
    fs::remove_file(&notice).unwrap();
    fs::remove_file(&pipe).unwrap();
    crate::workspace::migrations::log_adoption_event(&w.path, "a plain line");
    assert!(fs::read_to_string(&pipe).unwrap().contains("a plain line"));
    crate::workspace::migrations::inject_first_migration_banner(&w.path, &[PathBuf::from("/x/one.md")]);
    crate::workspace::migrations::inject_first_migration_banner(&w.path, &[PathBuf::from("/x/two.md")]);
    let text = fs::read_to_string(&notice).unwrap();
    assert!(text.contains("/x/one.md") && text.contains("/x/two.md"), "{text}");
}
