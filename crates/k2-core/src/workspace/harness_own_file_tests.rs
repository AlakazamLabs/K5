//! The Cursor rule file (`.cursor/rules/k2so.mdc`) is the workspace's own
//! file: a user's file there is moved into `.k2/migration/` and ours written
//! in its place; one that leads out of the workspace (through a folder:
//! behind a folder fence), has a second name, or
//! is a pipe is left as it is, nothing of it lands in the workspace, and
//! nothing is written where it leads.

use std::fs;
use std::os::unix::fs::{symlink, FileTypeExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

const ELSEWHERE: &str = "text-of-a-file-elsewhere";

struct Ws {
    _home: crate::test_env::TempHome,
    root: PathBuf,
    canonical: PathBuf,
    elsewhere: PathBuf,
}

impl Ws {
    fn new() -> Ws {
        let home = crate::test_env::TempHome::new();
        crate::db::init_for_tests();
        let root = home.path().join(format!("ws-cursor-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        fs::create_dir_all(root.join(".k2")).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        let canonical = root.join(".k2/AGENTS.md");
        fs::write(&canonical, "# Agents\n\nThe workspace's context.\n").unwrap();
        let elsewhere = home.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        Ws { _home: home, root, canonical, elsewhere }
    }

    fn path(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    fn rule(&self) -> PathBuf {
        self.root.join(".cursor/rules/k2so.mdc")
    }

    fn write_rule(&self) {
        write_cursor_rules_mdc(&self.path(), &self.canonical);
    }

    /// Every plain file in the workspace, as one text (links not followed).
    fn written(&self) -> String {
        fn walk(d: &Path, out: &mut String) {
            for e in fs::read_dir(d).unwrap().flatten() {
                let t = e.file_type().unwrap();
                if t.is_dir() {
                    walk(&e.path(), out);
                } else if t.is_file() {
                    out.push_str(&String::from_utf8_lossy(&fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = String::new();
        walk(&self.root, &mut out);
        out
    }
}

#[test]
fn a_users_rule_file_is_moved_aside_and_ours_written() {
    let w = Ws::new();
    fs::create_dir_all(w.rule().parent().unwrap()).unwrap();
    fs::write(w.rule(), "my own cursor rule").unwrap();
    w.write_rule();
    let now = fs::read_to_string(w.rule()).unwrap();
    assert!(now.contains(K2_GENERATED_SIGNATURE) && now.contains("The workspace's context."), "{now}");
    let kept = fs::read_dir(w.root.join(".k2/migration/cursor/rules")).unwrap().flatten().map(|e| fs::read_to_string(e.path()).unwrap()).collect::<Vec<_>>();
    assert_eq!(kept, vec!["my own cursor rule".to_string()]);
}

#[test]
fn a_rules_folder_that_leads_out_of_the_workspace_is_left_as_it_is() {
    let w = Ws::new();
    crate::workspace::own_file::hold_for_test(&w.path());
    let there = w.elsewhere.join("rules");
    fs::create_dir_all(&there).unwrap();
    fs::write(there.join("k2so.mdc"), ELSEWHERE).unwrap();
    fs::create_dir_all(w.root.join(".cursor")).unwrap();
    symlink(&there, w.root.join(".cursor/rules")).unwrap();
    w.write_rule();
    assert_eq!(fs::read_to_string(there.join("k2so.mdc")).unwrap(), ELSEWHERE, "the file there is as it was");
    assert_eq!(fs::read_dir(&there).unwrap().count(), 1, "nothing else is made there");
    assert!(!w.written().contains(ELSEWHERE), "nothing of it lands in the workspace");

    // An empty folder there: nothing is made in it either.
    fs::remove_file(there.join("k2so.mdc")).unwrap();
    w.write_rule();
    assert_eq!(fs::read_dir(&there).unwrap().count(), 0, "nothing is made there");
}

#[test]
fn a_rule_file_with_a_second_name_is_left_as_it_is() {
    let w = Ws::new();
    let there = w.elsewhere.join("second-name.mdc");
    fs::write(&there, ELSEWHERE).unwrap();
    fs::create_dir_all(w.rule().parent().unwrap()).unwrap();
    fs::hard_link(&there, w.rule()).unwrap();
    w.write_rule();
    assert_eq!(fs::read_to_string(&there).unwrap(), ELSEWHERE, "the file there is as it was");
    assert!(!w.root.join(".k2/migration").exists(), "nothing is moved into the workspace's own folder");
}

#[test]
fn a_rule_file_that_is_a_pipe_is_left_as_it_is_at_once() {
    let w = Ws::new();
    fs::create_dir_all(w.rule().parent().unwrap()).unwrap();
    let c = std::ffi::CString::new(w.rule().as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    // A wait is let go after 4 s so it fails the test instead of hanging it.
    let pipe = w.rule();
    let opener = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        use std::os::unix::fs::OpenOptionsExt;
        let _ = fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&pipe);
    });
    let start = Instant::now();
    w.write_rule();
    let took = start.elapsed();
    assert!(took < Duration::from_secs(4), "it waited {took:?}");
    assert!(fs::symlink_metadata(w.rule()).unwrap().file_type().is_fifo(), "the pipe is left as it is");
    opener.join().unwrap();
}
