//! Files a clone makes on the way (today: the Hermes chats, which live in a
//! database that never travels whole).
//!
//! They hold whole conversations, so they are written in K5's own folder
//! (`clone-tmp`), 0600 from the first byte under a name of their own, and go
//! with the inventory that names them ([`StagedFile`]). What a server that
//! ended meanwhile left goes at its next start ([`clear_left_exports`]).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `clone-tmp/<PREFIX><32 hex digits>.json`.
const PREFIX: &str = "hermes-export-";
/// `<temp folder>/<TEMP_PREFIX><32 hex digits>.json`: cleared there as well.
const TEMP_PREFIX: &str = "k2-clone-hermes-export-";
/// How long a file in the temp folder must have been left alone: another
/// server of this user may still read it.
pub const TEMP_EXPORT_AGE: Duration = Duration::from_secs(60 * 60);

/// A file that is removed when the last inventory naming it is gone.
#[derive(Debug)]
pub struct StagedFile(PathBuf);

impl StagedFile {
    /// Write `bytes` to a new private file in the `clone-tmp` of the K5 home
    /// that belongs to the user home `home`.
    pub(super) fn write(home: &Path, bytes: &[u8]) -> std::io::Result<StagedFile> {
        let dir = clone_tmp(home);
        crate::fs_atomic::create_private_dir_all(&dir)?;
        let path = dir.join(format!("{PREFIX}{}.json", uuid::Uuid::new_v4().simple()));
        let mut f = crate::private_fs::create_new_private_file(&path)?;
        let staged = StagedFile(path);
        let written = f.write_all(bytes);
        // Closed first: Windows removes no file that is still open.
        drop(f);
        written.map(|()| staged)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.0) {
            crate::log_debug!("[clone] {}: {e}", self.0.display());
        }
    }
}

fn clone_tmp(home: &Path) -> PathBuf {
    crate::paths::home_in_use(home).join("clone-tmp")
}

/// Before the server takes its first clone: remove every export left in
/// `clone-tmp`. Not `alone` on this home (the server before it still ends its
/// work): only those nobody touched for [`TEMP_EXPORT_AGE`]. How many went.
pub fn clear_left_exports(home: &Path, alone: bool) -> usize {
    remove_exports(&clone_tmp(home), PREFIX, if alone { Duration::ZERO } else { TEMP_EXPORT_AGE })
}

/// Remove the exports in the temp folder `dir` that nobody touched for
/// [`TEMP_EXPORT_AGE`]. How many went.
pub fn clear_temp_exports(dir: &Path) -> usize {
    remove_exports(dir, TEMP_PREFIX, TEMP_EXPORT_AGE)
}

/// Plain files directly in `dir`, this user's own, by their exact name
/// (`<prefix><32 hex digits>.json`) and at least `age` old. Never a link, nor
/// anything through one.
fn remove_exports(dir: &Path, prefix: &str, age: Duration) -> usize {
    let ours = |name: &str| {
        let hex = name.strip_prefix(prefix).and_then(|r| r.strip_suffix(".json"));
        hex.is_some_and(|h| h.len() == 32 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    };
    let Ok(list) = std::fs::read_dir(dir) else { return 0 };
    let now = SystemTime::now();
    let mut gone = 0;
    for path in list.flatten().filter(|e| e.file_name().to_str().is_some_and(ours)).map(|e| e.path()) {
        let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
        let old = age.is_zero() || m.modified().is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d >= age));
        if !m.is_file() || !old || !crate::private_fs::owned_by_me(&path, &m) {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => gone += 1,
            Err(e) => crate::log_debug!("[clone] {}: {e}", path.display()),
        }
    }
    gone
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn age(p: &Path, secs: u64) {
        std::fs::File::options().write(true).open(p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(secs)).unwrap();
    }

    fn folder(tag: &str) -> PathBuf {
        let dir = crate::test_env::unique_temp_path(tag);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_export_is_private_and_goes_with_its_inventory() {
        let home = folder("clone-staged");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let a = std::sync::Arc::new(StagedFile::write(&home, b"[]").unwrap());
        let b = StagedFile::write(&home, b"[]").unwrap();
        assert_ne!(a.path(), b.path(), "two clones at once have their own");
        assert_eq!((mode(a.path()), mode(a.path().parent().unwrap())), (0o600, 0o700));
        assert_eq!(a.path().parent().unwrap(), clone_tmp(&home));
        let (pa, pb, copy) = (a.path().to_path_buf(), b.path().to_path_buf(), a.clone());
        drop((a, b));
        assert!(pa.exists() && !pb.exists(), "it stays as long as a copy of its inventory");
        drop(copy);
        assert!(!pa.exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_start_clears_what_a_server_that_ended_left() {
        let home = folder("clone-left");
        let left = StagedFile::write(&home, b"[]").unwrap();
        let path = left.path().to_path_buf();
        std::mem::forget(left);
        let others = ["Agent-20260101-000000.tar.gz", "threads-agent-1.json", "hermes-export-notes.json"].map(|n| clone_tmp(&home).join(n));
        for p in &others {
            std::fs::write(p, "theirs").unwrap();
        }
        // A folder's name, a link's name: neither is an export.
        let named = |c: &str| clone_tmp(&home).join(format!("{PREFIX}{}.json", c.repeat(32)));
        std::fs::create_dir(named("a")).unwrap();
        std::os::unix::fs::symlink(&others[0], named("b")).unwrap();
        // Not alone, it may be in use; an old one isn't.
        std::fs::write(named("c"), "chats").unwrap();
        age(&named("c"), 7200);
        assert_eq!(clear_left_exports(&home, false), 1);
        assert!(path.exists() && !named("c").exists(), "one in use went");
        // Alone, all go, also one the clock has in the future.
        std::fs::write(named("d"), "chats").unwrap();
        std::fs::File::options().write(true).open(named("d")).unwrap().set_modified(SystemTime::now() + Duration::from_secs(7200)).unwrap();
        assert_eq!(clear_left_exports(&home, true), 2);
        assert!(!path.exists() && !named("d").exists() && others.iter().all(|p| p.exists()));
        assert!(named("a").is_dir() && std::fs::symlink_metadata(named("b")).is_ok(), "a link or a folder went");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn only_an_export_nobody_reads_leaves_the_temp_folder() {
        let dir = folder("clone-sweep");
        let hex = |c: &str| c.repeat(32);
        let name = |c: &str| dir.join(format!("{TEMP_PREFIX}{}.json", hex(c)));
        let (old, young, link, kept) = (name("a"), name("b"), name("c"), dir.join("kept"));
        let others = [
            dir.join(format!("{TEMP_PREFIX}x.json")),
            dir.join(format!("{TEMP_PREFIX}{}.json", "a".repeat(31))),
            dir.join(format!("{TEMP_PREFIX}{}.json", "a".repeat(33))),
            dir.join(format!("{TEMP_PREFIX}{}.json", hex("G"))),
            dir.join(format!("my-{TEMP_PREFIX}{}.json", hex("d"))),
            dir.join(format!("{TEMP_PREFIX}{}.json.bak", hex("e"))),
        ];
        for p in [&old, &young, &kept].into_iter().chain(&others) {
            std::fs::write(p, "chats").unwrap();
            age(p, 7200);
        }
        age(&young, 60);
        std::os::unix::fs::symlink(&kept, &link).unwrap();
        std::fs::create_dir(name("f")).unwrap();
        assert_eq!(clear_temp_exports(&dir), 1);
        assert!(!old.exists());
        assert!(young.exists() && kept.exists() && name("f").is_dir() && others.iter().all(|p| p.exists()));
        assert!(std::fs::symlink_metadata(&link).is_ok(), "a link stays, and so does what it leads to");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
