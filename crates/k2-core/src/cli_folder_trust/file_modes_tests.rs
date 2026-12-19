//! Real modes, at the usual umask.

use super::super::{revoke_grants, write_grants};
use super::*;
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

struct Umask(libc::mode_t);

impl Drop for Umask {
    fn drop(&mut self) {
        // SAFETY: sets this process's umask; can't fail.
        unsafe { libc::umask(self.0) };
    }
}

struct Home {
    _umask: Umask,
    _vars: Vec<crate::test_env::EnvVar>,
    dir: PathBuf,
    _t: crate::test_env::TempHome,
}

/// Every settings file K2 records a folder's trust in.
const STORES: [&str; 4] = [".claude.json", ".codex/config.toml", ".gemini/trustedFolders.json", ".grok/trusted_folders.toml"];

impl Home {
    fn new() -> Self {
        let t = crate::test_env::TempHome::new();
        let vars = ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "GROK_HOME"].map(crate::test_env::EnvVar::remove).into();
        // SAFETY: as above; the env lock `t` holds keeps other tests that
        // set it out.
        let umask = Umask(unsafe { libc::umask(0o022) });
        let dir = dunce::canonicalize(t.path()).expect("home");
        Self { _umask: umask, _vars: vars, dir, _t: t }
    }
    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
    fn put(&self, rel: &str, body: &str, mode: u32) -> PathBuf {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("dir");
        fs::write(&p, body).expect("write");
        fs::set_permissions(&p, fs::Permissions::from_mode(mode)).expect("chmod");
        p
    }
    fn mode(&self, rel: &str) -> u32 {
        fs::metadata(self.p(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")).permissions().mode() & 0o777
    }
}

fn body_of(rel: &str) -> &'static str {
    if rel.ends_with("toml") {
        "# mine\n"
    } else {
        "{\"projects\": {}}\n"
    }
}

/// Recording a folder's trust, and taking it back, in each tool's file.
#[test]
fn a_settings_file_keeps_its_permissions() {
    for mode in [0o600, 0o640, 0o644] {
        let h = Home::new();
        for rel in STORES {
            h.put(rel, if rel.contains("gemini") { "{}\n" } else { body_of(rel) }, mode);
        }
        let ws = h.p("demo");
        fs::create_dir_all(&ws).expect("folder");
        let key = ws.to_string_lossy().into_owned();
        let before: Vec<Vec<u8>> = STORES.iter().map(|r| fs::read(h.p(r)).expect("read")).collect();
        let granted = write_grants(&h.dir, std::slice::from_ref(&key));
        for (rel, was) in STORES.iter().zip(&before) {
            assert_ne!(&fs::read(h.p(rel)).expect("read"), was, "{rel}: it was written");
            assert_eq!(h.mode(rel), mode, "{rel} after the grant");
            assert_eq!(h.mode(&format!("{rel}.bak")), mode, "{rel}'s copy");
        }
        let trusted: Vec<Vec<u8>> = STORES.iter().map(|r| fs::read(h.p(r)).expect("read")).collect();
        assert_eq!(revoke_grants(&h.dir, &granted), Vec::<String>::new());
        for (rel, was) in STORES.iter().zip(&trusted) {
            assert_ne!(&fs::read(h.p(rel)).expect("read"), was, "{rel}: it was written again");
            assert_eq!(h.mode(rel), mode, "{rel} after it was taken back");
        }
    }
}

#[test]
fn a_settings_file_k2_makes_is_its_owners_only() {
    let h = Home::new();
    let ws = h.p("demo");
    fs::create_dir_all(&ws).expect("folder");
    write_grants(&h.dir, &[ws.to_string_lossy().into_owned()]);
    for rel in STORES {
        assert_eq!(h.mode(rel), 0o600, "{rel}");
    }
}

/// A linked file: the one it points at is written, at that one's mode, and
/// the link stays.
#[test]
fn a_linked_settings_file_keeps_the_link_and_its_targets_permissions() {
    let h = Home::new();
    for rel in STORES {
        let real = h.put(&format!("dotfiles/{}", rel.replace('/', "-")), if rel.contains("gemini") { "{}\n" } else { body_of(rel) }, 0o600);
        fs::create_dir_all(h.p(rel).parent().expect("parent")).expect("dir");
        symlink(&real, h.p(rel)).expect("link");
    }
    let ws = h.p("demo");
    fs::create_dir_all(&ws).expect("folder");
    let key = ws.to_string_lossy().into_owned();
    write_grants(&h.dir, std::slice::from_ref(&key));
    for rel in STORES {
        assert!(fs::symlink_metadata(h.p(rel)).expect("link").file_type().is_symlink(), "{rel}");
        assert!(fs::read_to_string(h.p(rel)).expect("read").contains(&key), "{rel}");
        assert_eq!(h.mode(rel), 0o600, "{rel}");
    }
}

/// The copy K2 made is private, the file isn't: it is made private, with
/// Claude's own copies. Only the mode changes.
#[test]
fn a_file_with_a_private_copy_is_made_private_once() {
    let h = Home::new();
    for rel in STORES.iter().chain(&[".claude/settings.json"]) {
        h.put(rel, body_of(rel), 0o644);
    }
    for rel in STORES {
        h.put(&format!("{rel}.bak"), "before", 0o600);
    }
    h.put(".claude/settings.json.hooks-backup-1790000000000", "{}", 0o600);
    h.put(".claude/backups/.claude.json.backup.1790000000001", "a", 0o644);
    h.put(".claude/backups/.claude.json.backup.note", "theirs", 0o644);
    h.put(".claude/backups/other.json.backup.1", "theirs", 0o644);
    assert_eq!(check_once(&h.dir).expect("checked"), Some(6));
    for rel in STORES.iter().chain(&[".claude/settings.json", ".claude/backups/.claude.json.backup.1790000000001"]) {
        assert_eq!(h.mode(rel), 0o600, "{rel}");
    }
    assert_eq!((h.mode(".claude/backups/.claude.json.backup.note"), h.mode(".claude/backups/other.json.backup.1")), (0o644, 0o644));
    assert!(STORES.iter().all(|r| fs::read_to_string(h.p(r)).expect("read") == body_of(r)), "nothing but the mode");
    // A mode somebody sets afterwards is theirs.
    h.put(".claude.json", "{}", 0o644);
    assert_eq!(check_once(&h.dir).expect("once"), None);
    assert_eq!(h.mode(".claude.json"), 0o644);
}

/// Claude Code's file is made private with a copy at any mode, and the copies
/// with it; a mode that is more than reading, or no copy of K2's, may be a
/// choice. Once, like the others.
#[test]
fn claudes_file_is_made_private_whatever_its_copys_mode() {
    let set_up = |mode: u32, copy: Option<u32>| {
        let h = Home::new();
        h.put(".claude.json", "{\"a\": 1}", mode);
        if let Some(c) = copy {
            h.put(".claude.json.bak", "{}", c);
        }
        h.put(".claude/backups/.claude.json.backup.1790000000001", "a", 0o644);
        h
    };
    for (mode, copy) in [(0o644, 0o644), (0o640, 0o640), (0o604, 0o644), (0o644, 0o600), (0o664, 0o664), (0o664, 0o600)] {
        let h = set_up(mode, Some(copy));
        check_once(&h.dir).expect("checked");
        for rel in [".claude.json", ".claude.json.bak", ".claude/backups/.claude.json.backup.1790000000001"] {
            assert_eq!(h.mode(rel), 0o600, "{rel}, from {mode:o} with a copy at {copy:o}");
        }
        assert_eq!(fs::read_to_string(h.p(".claude.json")).expect("read"), "{\"a\": 1}");
        h.put(".claude.json", "{}", 0o644);
        assert_eq!(check_once(&h.dir).expect("once"), None);
        assert_eq!(h.mode(".claude.json"), 0o644, "opened again on purpose");
    }
    for (mode, copy) in [(0o644, None), (0o664, None), (0o666, Some(0o666)), (0o646, Some(0o644)), (0o660, Some(0o660)), (0o755, Some(0o755)), (0o444, Some(0o444))] {
        let h = set_up(mode, copy);
        assert_eq!(check_once(&h.dir).expect("looked"), Some(0), "{mode:o}");
        assert_eq!((h.mode(".claude.json"), h.mode(".claude/backups/.claude.json.backup.1790000000001")), (mode, 0o644));
    }
    // A link of the person's, with a copy beside it.
    let h = set_up(0o644, Some(0o644));
    fs::rename(h.p(".claude.json"), h.p("dotfiles.json")).expect("move");
    symlink(h.p("dotfiles.json"), h.p(".claude.json")).expect("link");
    assert_eq!(check_once(&h.dir).expect("looked"), Some(0));
    assert_eq!(h.mode("dotfiles.json"), 0o644);
}

/// The file in the folder `CLAUDE_CONFIG_DIR` names, and Claude's own copies
/// there.
#[test]
fn claudes_other_config_folder_counts_like_the_home() {
    let h = Home::new();
    h.put("cfg/.claude.json", "{}", 0o644);
    h.put("cfg/.claude.json.bak", "{}", 0o644);
    h.put("cfg/backups/.claude.json.backup.1790000000001", "a", 0o644);
    let _dir = crate::test_env::EnvVar::set("CLAUDE_CONFIG_DIR", h.p("cfg"));
    assert_eq!(check_once(&h.dir).expect("checked"), Some(3));
    for rel in ["cfg/.claude.json", "cfg/.claude.json.bak", "cfg/backups/.claude.json.backup.1790000000001"] {
        assert_eq!(h.mode(rel), 0o600, "{rel}");
    }
}

/// A file that can't be opened or isn't this user's to change stays as it is,
/// the others are made private, and it is over all the same: what a person sets next
/// stays, also where that file still can't be changed.
#[test]
fn it_runs_once_whatever_comes_of_it() {
    let h = Home::new();
    h.put(".codex/config.toml", "", 0o644);
    h.put(".codex/config.toml.bak", "", 0o600);
    h.put(".claude.json", "{}", 0o644);
    h.put(".claude.json.bak", "{}", 0o644);
    // Nobody may read this one, its owner neither.
    h.put(".claude/backups/.claude.json.backup.1", "", 0o000);
    h.put(".claude/backups/.claude.json.backup.2", "", 0o044);
    assert_eq!(check_once(&h.dir).expect("done"), Some(if running_as_root() { 4 } else { 3 }));
    assert_eq!((h.mode(".claude.json"), h.mode(".codex/config.toml")), (0o600, 0o600));
    assert_eq!(h.mode(".claude/backups/.claude.json.backup.1"), 0);
    assert!(marker_path().exists());
    h.put(".claude.json", "{}", 0o644);
    assert_eq!(check_once(&h.dir).expect("over"), None);
    assert_eq!(h.mode(".claude.json"), 0o644);
}

/// No marker can be written: nothing is changed, so nothing is changed twice.
#[test]
fn without_its_marker_nothing_is_touched() {
    if running_as_root() {
        return;
    }
    let h = Home::new();
    h.put(".claude.json", "{}", 0o644);
    h.put(".claude.json.bak", "{}", 0o600);
    let dir = marker_path().parent().expect("home").to_path_buf();
    fs::create_dir_all(&dir).expect("dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).expect("chmod");
    let end = check_once(&h.dir);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).expect("chmod");
    assert!(end.is_err());
    assert_eq!(h.mode(".claude.json"), 0o644);
}

fn running_as_root() -> bool {
    // SAFETY: no arguments, can't fail.
    unsafe { libc::geteuid() == 0 }
}

/// No copy, a copy at the file's own mode, or a link: the mode may be a
/// choice, so it stays, and Claude's copies with it.
#[test]
fn a_mode_that_may_be_a_choice_stays() {
    let h = Home::new();
    h.put(".claude.json", "{}", 0o644);
    h.put(".claude/backups/.claude.json.backup.1", "{}", 0o644);
    h.put(".codex/config.toml", "", 0o644);
    h.put(".codex/config.toml.bak", "", 0o644);
    h.put(".gemini/trustedFolders.json", "{}", 0o640);
    h.put(".gemini/trustedFolders.json.bak", "{}", 0o640);
    let real = h.put("dotfiles.toml", "", 0o644);
    fs::create_dir_all(h.p(".grok")).expect("dir");
    symlink(&real, h.p(".grok/trusted_folders.toml")).expect("link");
    h.put(".grok/trusted_folders.toml.bak", "", 0o600);
    assert_eq!(check_once(&h.dir).expect("looked"), Some(0));
    for (rel, mode) in [(".claude.json", 0o644), (".claude/backups/.claude.json.backup.1", 0o644), (".codex/config.toml", 0o644), (".gemini/trustedFolders.json", 0o640), ("dotfiles.toml", 0o644)] {
        assert_eq!(h.mode(rel), mode, "{rel}");
    }
}
