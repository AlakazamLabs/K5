//! Restoring the files from before K5 (`restore_original`) and the Aider
//! settings that are there at that moment: they are set aside in the
//! workspace's own `migration/replaced`, never only overwritten or removed.
//! Each test adds a workspace as a person does and restores it with the
//! function the route calls.
use super::*;
use crate::test_env::{EnvVar, TempHome};
use std::path::Path;

const AIDER: &str = ".aider.conf.yml";

struct Place {
    _db: crate::db::TestDbGuard,
    home: TempHome,
    ws: PathBuf,
}

impl Place {
    /// A folder with `aider` as its Aider settings (`None`: without any).
    fn new(aider: Option<&str>) -> Place {
        let home = TempHome::new();
        let db = crate::db::scoped_for_test();
        let ws = home.path().join("work/billing");
        fs::create_dir_all(&ws).unwrap();
        let git = std::process::Command::new("git").args(["init", "--initial-branch=main"]).current_dir(&ws).status().expect("git");
        assert!(git.success(), "git init");
        if let Some(text) = aider {
            fs::write(ws.join(AIDER), text).unwrap();
        }
        Place { _db: db, home, ws }
    }
    /// Add it as a workspace; `fanout`: with files for the other AI tools.
    fn add(self, fanout: bool) -> Place {
        match crate::projects_ops::projects_add_from_path_ex(self.ws.to_str().unwrap(), false, true, fanout) {
            Ok(crate::projects_ops::AddFromPathResult::Project(_)) => self,
            Ok(_) => panic!("the folder must be taken as a repository"),
            Err(e) => panic!("add: {e}"),
        }
    }
    fn aider(&self) -> PathBuf {
        self.ws.join(AIDER)
    }
    fn restore(&self) -> TeardownResult {
        let all = k2_agents_teardown_workspace(self.ws.to_string_lossy().into_owned(), "restore_original".into()).expect("restore");
        let n = all.iter().filter(|r| r.path == AIDER).count();
        assert_eq!(n, 1, "one result for {AIDER}: {all:?}");
        all.into_iter().find(|r| r.path == AIDER).unwrap()
    }
    fn migration(&self) -> PathBuf {
        crate::workspace_dot_dir(&self.ws).join("migration")
    }
    /// What was set aside, by content.
    fn kept(&self) -> Vec<Vec<u8>> {
        let Ok(dir) = fs::read_dir(self.migration().join("replaced")) else { return Vec::new() };
        dir.map(|e| fs::read(e.unwrap().path()).unwrap()).collect()
    }
    /// The Trash can't take anything: its folder's parent is a plain file.
    fn no_trash(&self) -> EnvVar {
        let file = self.home.path().join("not-a-folder");
        fs::write(&file, "x").unwrap();
        EnvVar::set(crate::safe_delete::TEST_TRASH_DIR_ENV, file.join("Trash"))
    }
}

fn holds(kept: &[Vec<u8>], text: &str) -> bool {
    kept.iter().any(|b| b == text.as_bytes())
}

const BEFORE: &str = "model: gpt-4o\nread:\n  - CONVENTIONS.md\n";

/// An older copy goes back, and the file it replaces, with what the person
/// wrote in it since, is kept.
#[test]
fn restoring_an_older_copy_keeps_what_was_written_since() {
    let p = Place::new(Some(BEFORE)).add(true);
    let merged = fs::read_to_string(p.aider()).unwrap();
    assert_ne!(merged, BEFORE, "adding puts AGENTS.md in the list");
    let since = format!("{merged}auto-lint: true # mine, written since\n");
    fs::write(p.aider(), &since).unwrap();
    let r = p.restore();
    assert_eq!(r.action, "restored", "{r:?}");
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), BEFORE);
    assert!(holds(&p.kept(), &since), "the present file must be kept: {r:?}");
    // What was set aside is not taken for the older copy the next time.
    assert_eq!(p.restore().action, "restored");
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), BEFORE);
}

/// The person's own file that already named AGENTS.md: nothing was changed
/// in it when the workspace was added, so there is no older copy.
#[test]
fn a_file_that_already_named_agents_md_is_kept() {
    let own = "read:\n  - AGENTS.md\nmodel: mine\n";
    let p = Place::new(Some(own)).add(true);
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), own, "adding changes nothing in it");
    let r = p.restore();
    assert!(!p.aider().exists(), "{r:?}");
    assert!(holds(&p.kept(), own), "{r:?}");
}

/// The same with files for the other tools off (the default): the settings
/// were never touched.
#[test]
fn a_file_of_a_workspace_without_the_other_tools_files_is_kept() {
    let p = Place::new(Some(BEFORE)).add(false);
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), BEFORE);
    let r = p.restore();
    assert!(!p.aider().exists(), "{r:?}");
    assert!(holds(&p.kept(), BEFORE), "{r:?}");
}

/// Where there is no Trash the file is kept all the same, and so is one
/// that isn't text.
#[test]
fn without_a_trash_the_file_is_kept_byte_for_byte() {
    let p = Place::new(None).add(true);
    let _no_trash = p.no_trash();
    let bytes = b"read:\n  - AGENTS.md\n# \xff\xfe mine\n";
    fs::write(p.aider(), bytes).unwrap();
    let r = p.restore();
    assert!(!p.aider().exists(), "{r:?}");
    assert_eq!(p.kept(), vec![bytes.to_vec()], "{r:?}");
}

/// Nowhere to put it: the file stays as it is and the result says so, with
/// an older copy and without one.
#[test]
fn a_file_that_cannot_be_set_aside_stays() {
    fn block(migration: &Path) {
        fs::create_dir_all(migration).unwrap();
        fs::write(migration.join("replaced"), "a file where the folder goes").unwrap();
    }
    let p = Place::new(Some(BEFORE)).add(true);
    let since = "model: mine, written since\n";
    fs::write(p.aider(), since).unwrap();
    block(&p.migration());
    let r = p.restore();
    assert_eq!(r.action, "failed", "{r:?}");
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), since);
    drop(p);

    let own = "read:\n  - AGENTS.md\n";
    let p = Place::new(Some(own)).add(true);
    block(&p.migration());
    let r = p.restore();
    assert_eq!(r.action, "failed", "{r:?}");
    assert_eq!(fs::read_to_string(p.aider()).unwrap(), own);
}
