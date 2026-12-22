//! K5's saved-screen store for kessel-term sessions: kessel-term's
//! [`FileSnapshotStore`] in `<K5 home>/run/term`, the same folder the
//! 0.47.7 screens are in, kept out of backups as before, and reading a
//! 0.47.7 screen (`<sid>.snap`, `K2TSNAP`) when a session has no
//! kessel-term one yet ([`super::legacy_snapshot`]).
//!
//! - **save**: `<sid>.ktsnap` (`KTSNAP01`), 0600 in a 0700 folder, atomic
//!   (kessel-term's writer), then the session's 0.47.7 file goes. After the
//!   first save of a store, when `<run>` is a real folder of ours, a new
//!   `<run>/CACHEDIR.TAG` (0600, never through a link) and, on macOS, Time
//!   Machine's exclusion on `<run>`.
//! - **load**: `<sid>.ktsnap` when there is one; else `<sid>.snap`, a
//!   0.47.7 screen, read with the old bounds (a regular file, not a symlink,
//!   at most [`super::snapshot::MAX_FILE`] bytes) and handed back as
//!   `KTSNAP01` bytes, when kessel-term itself reads them back. An old file
//!   that isn't usable is removed, as 0.47.7 removed it. Never writes a
//!   `K2TSNAP` file.
//! - **remove**: both files.
//!
//! The session's own checkpoint then writes `<sid>.ktsnap`, and the old
//! file goes with that save (or when the session ends, or at the boot
//! sweep, [`TermSnapshotStore::retain`], which takes only screen files, in
//! a folder of ours).

use std::collections::HashSet;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Once;

use kessel_term::snapshot::Snapshot as KesselSnapshot;
use kessel_term::{Error, FileSnapshotStore, SessionId, SnapshotStore};

use super::legacy_snapshot;
use super::snapshot::{CACHEDIR_TAG, MAX_FILE};

/// The store. One per daemon ([`TermSnapshotStore::new`]); tests use
/// [`TermSnapshotStore::at`].
#[derive(Debug)]
pub struct TermSnapshotStore {
    files: FileSnapshotStore,
    /// `<home>/run`, which is kept out of backups.
    run: PathBuf,
    backups: Once,
}

impl TermSnapshotStore {
    /// `<K5 home>/run/term`.
    pub fn new() -> TermSnapshotStore {
        TermSnapshotStore::at(crate::paths::k2_home().join("run").join("term"))
    }

    /// A store in `dir` (its parent is the folder kept out of backups).
    pub fn at(dir: impl Into<PathBuf>) -> TermSnapshotStore {
        let dir = dir.into();
        let run = dir.parent().map(Path::to_path_buf).unwrap_or_else(|| dir.clone());
        TermSnapshotStore { files: FileSnapshotStore::new(dir), run, backups: Once::new() }
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        self.files.dir()
    }

    /// `<dir>/<sid>.snap`, the 0.47.7 file of `id`, when `id` can be one
    /// (0.47.7 names only `[A-Za-z0-9-]`).
    pub fn legacy_path(&self, id: &SessionId) -> Option<PathBuf> {
        let ok = id.as_str().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
        ok.then(|| self.dir().join(format!("{id}.snap")))
    }

    /// Boot: remove the saved screens of every session not in `keep`:
    /// `<sid>.ktsnap`, `<sid>.snap`, and a save's temporary
    /// `.<sid>.ktsnap.<…>.tmp` or `.<sid>.snap.<…>.tmp`. Nothing else in the
    /// folder is touched, and nothing at all unless the folder is a real
    /// one of ours (not a symlink, owned by this user). Returns how many
    /// files went.
    pub fn retain(&self, keep: &HashSet<SessionId>) -> usize {
        if !ours(self.dir()) {
            return 0;
        }
        let Ok(rd) = std::fs::read_dir(self.dir()) else { return 0 };
        let mut n = 0;
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(sid) = screen_file_sid(&name) else { continue };
            let kept = SessionId::new(sid).is_ok_and(|id| keep.contains(&id));
            if !kept && e.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(e.path()).is_ok() {
                n += 1;
            }
        }
        n
    }

    /// The 0.47.7 screen of `id` as `KTSNAP01` bytes, or none. An unusable
    /// file is removed.
    fn load_legacy(&self, id: &SessionId) -> Result<Option<Vec<u8>>, Error> {
        let Some(path) = self.legacy_path(id) else { return Ok(None) };
        let Some(bytes) = read_bounded(&path)? else { return Ok(None) };
        match legacy_snapshot::upgrade(&bytes) {
            // Only what kessel-term itself will read (its own inflate and
            // file caps are smaller than the old format's).
            Ok(Some(ktsnap)) if ktsnap.len() as u64 <= kessel_term::snapshot::MAX_FILE && KesselSnapshot::decode(&ktsnap).is_some() => {
                Ok(Some(ktsnap))
            }
            Ok(_) => {
                crate::log_debug!("[ptyd] saved screen {} refused (undecodable); removed", path.display());
                let _ = std::fs::remove_file(&path);
                Ok(None)
            }
            Err(e) => Err(Error::Snapshot(format!("re-encode {}: {e}", path.display()))),
        }
    }
}

impl Default for TermSnapshotStore {
    fn default() -> TermSnapshotStore {
        TermSnapshotStore::new()
    }
}

impl SnapshotStore for TermSnapshotStore {
    fn save(&self, id: &SessionId, bytes: &[u8]) -> Result<(), Error> {
        self.files.save(id, bytes)?;
        // The folder is a checked private one now (kessel-term's writer).
        self.backups.call_once(|| keep_run_out_of_backups(&self.run));
        // A saved screen of its own from now on: the 0.47.7 one goes, so a
        // later unusable save never falls back to an older screen.
        if let Some(old) = self.legacy_path(id) {
            match std::fs::remove_file(old) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => crate::log_debug!("[ptyd] saved screen: the 0.47.7 file of {id} stays: {e}"),
            }
        }
        Ok(())
    }

    fn load(&self, id: &SessionId) -> Result<Option<Vec<u8>>, Error> {
        match self.files.load(id)? {
            Some(bytes) => Ok(Some(bytes)),
            None => self.load_legacy(id),
        }
    }

    fn remove(&self, id: &SessionId) -> Result<(), Error> {
        self.files.remove(id)?;
        if let Some(path) = self.legacy_path(id) {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Error::Io(e)),
            }
        }
        Ok(())
    }
}

/// A regular file (not a symlink) of at most [`MAX_FILE`] bytes, read
/// without following a link; `Ok(None)` when there is none. Anything else
/// is removed and reads as none (the 0.47.7 rules).
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    use std::os::unix::fs::OpenOptionsExt;
    let bad = |why: &str| {
        crate::log_debug!("[ptyd] saved screen {} refused ({why}); removed", path.display());
        let _ = std::fs::remove_file(path);
        Ok(None)
    };
    let md = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Io(e)),
    };
    if !md.is_file() {
        return bad("not a regular file");
    }
    if md.len() > MAX_FILE {
        return bad("too large");
    }
    let mut bytes = Vec::new();
    // Never a link, never blocking on a FIFO swapped in after the check, and
    // still a regular file once open.
    let opened = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path);
    let read = opened.and_then(|f| {
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a regular file"));
        }
        f.take(MAX_FILE + 1).read_to_end(&mut bytes)
    });
    match read {
        Ok(_) if bytes.len() as u64 <= MAX_FILE => Ok(Some(bytes)),
        _ => bad("unreadable"),
    }
}

/// The session id a saved-screen file of this store is named for, or
/// `None` for any other name: `<sid>.ktsnap`, `<sid>.snap`, or a save's
/// temporary `.<sid>.ktsnap.<…>.tmp` / `.<sid>.snap.<…>.tmp`.
fn screen_file_sid(name: &str) -> Option<&str> {
    if let Some(tmp) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")) {
        let (sid, rest) = tmp.split_once('.')?;
        let (kind, rand) = rest.split_once('.')?;
        return (matches!(kind, "ktsnap" | "snap") && !rand.is_empty() && !sid.is_empty()).then_some(sid);
    }
    name.strip_suffix(".ktsnap").or_else(|| name.strip_suffix(".snap")).filter(|sid| !sid.is_empty() && !sid.contains('.'))
}

/// `dir` is a real folder (not a symlink) owned by this user.
fn ours(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no preconditions.
    let me = unsafe { libc::geteuid() };
    std::fs::symlink_metadata(dir).is_ok_and(|md| md.is_dir() && !md.file_type().is_symlink() && md.uid() == me)
}

/// Keep `<home>/run` out of backups, once a save has made its folder:
/// only when `run` is a real folder of ours. The `CACHEDIR.TAG` is created
/// new (0600, never through a link; one already there is left), and on
/// macOS Time Machine's exclusion is set when not already. Best effort
/// (logged).
fn keep_run_out_of_backups(run: &Path) {
    use std::os::unix::fs::OpenOptionsExt;
    if !ours(run) {
        crate::log_debug!("[ptyd] backups: {} is not a folder of ours; left as it is", run.display());
        return;
    }
    let tag = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(run.join("CACHEDIR.TAG"));
    match tag {
        Ok(mut f) => {
            if let Err(e) = io::Write::write_all(&mut f, CACHEDIR_TAG.as_bytes()) {
                crate::log_debug!("[ptyd] backups: CACHEDIR.TAG: {e}");
            }
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => crate::log_debug!("[ptyd] backups: CACHEDIR.TAG: {e}"),
    }
    #[cfg(target_os = "macos")]
    {
        let excluded = crate::bg_proc::command("/usr/bin/tmutil")
            .arg("isexcluded")
            .arg(run)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("[Excluded]"))
            .unwrap_or(false);
        if !excluded {
            match crate::bg_proc::command("/usr/bin/tmutil").arg("addexclusion").arg(run).status() {
                Ok(s) if s.success() => crate::log_debug!("[ptyd] backups: Time Machine excludes {}", run.display()),
                Ok(s) => crate::log_debug!("[ptyd] backups: tmutil addexclusion {}: {s}", run.display()),
                Err(e) => crate::log_debug!("[ptyd] backups: tmutil: {e}"),
            }
        }
    }
}

#[cfg(test)]
#[path = "term_store_tests.rs"]
mod tests;
