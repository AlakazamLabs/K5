//! The folder `db migrate` reads its files from. Held to the workspace for
//! an agent, an API key and a login below Admin: the folder is walked from
//! the workspace's root one name at a time, never through a link, and each
//! file is opened from the folder it is in, never through a link either, and
//! read only when it is a plain file of at most [`MIGRATE_SQL_MAX`] bytes. A
//! full path to a folder in the workspace is fine. The owner (and an Owner or
//! Admin login) may name any folder.
//!
//! Every file is read before anything runs: a file that can't be read stops
//! the run before the first one is applied.

use super::*;
use super::migrate_ci::MIGRATE_SQL_MAX;

/// How far a caller's migrations folder may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateReach {
    Workspace,
    Anywhere,
}

/// [`migrate_db_from`] with the folder held to the workspace: what every
/// caller gets that doesn't say otherwise.
pub fn migrate_db(
    ops: &dyn SystemOps,
    secrets: &dyn SecretStore,
    project_id: &str,
    db: Option<&str>,
    ws_path: &str,
    dir: Option<&str>,
) -> Result<serde_json::Value, OpsError> {
    migrate_db_from(ops, secrets, project_id, db, ws_path, dir, MigrateReach::Workspace)
}

const DEFAULT: &str = ".k2/db/migrations";

fn outside(named: &str) -> OpsError {
    OpsError::Usage(format!("migrations must be inside the workspace, as plain folders and files: {named}"))
}

/// A migrations folder, and how it is said in answers: as it was named,
/// never as a path on this computer.
pub(super) struct Folder {
    /// As named (`.k2/db/migrations` when none was).
    pub shown: String,
    at: At,
}

enum At {
    /// The owner's: any folder, by its path.
    Path(PathBuf),
    /// In the workspace: its root, and the plain names below it.
    Workspace { root: PathBuf, rel: PathBuf },
}

/// The workspace's root on this computer (the root itself may be reached
/// through links: it is the caller's own).
fn root(ws_path: &str) -> Result<PathBuf, OpsError> {
    dunce::canonicalize(ws_path).map_err(|e| OpsError::Usage(format!("workspace root unavailable: {e}")))
}

/// `named`, as plain names below the workspace's root: `..` may not climb
/// above it, and a full path must start with it.
fn below_root(ws_path: &str, root: &Path, named: &str) -> Option<PathBuf> {
    let p = Path::new(named);
    let rest = if p.is_absolute() { p.strip_prefix(root).or_else(|_| p.strip_prefix(ws_path)).ok()? } else { p };
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for c in rest.components() {
        match c {
            std::path::Component::Normal(n) => parts.push(n),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.iter().collect())
}

pub(super) fn folder(ws_path: &str, dir: Option<&str>, reach: MigrateReach) -> Result<Folder, OpsError> {
    let named = dir.unwrap_or(DEFAULT);
    let shown = named.to_string();
    if reach == MigrateReach::Anywhere {
        // An absolute `dir` replaces `ws_path` (std::path::Path::join).
        let found = Path::new(ws_path).join(named);
        return if found.is_dir() {
            Ok(Folder { shown, at: At::Path(found) })
        } else if found.exists() {
            Err(OpsError::Usage(format!("migrations path is not a directory: {named}")))
        } else {
            Err(OpsError::NotFound(format!("migrations directory not found: {named}")))
        };
    }
    let root = root(ws_path)?;
    let rel = below_root(ws_path, &root, named).ok_or_else(|| outside(named))?;
    walk::check_folder(&root, &rel, named)?;
    Ok(Folder { shown, at: At::Workspace { root, rel } })
}

/// The folder's `NNNN_name.sql` files in order, each with its text, all read
/// before anything runs. The other `.sql` names, for the answer when there
/// is none of those.
/// The migrations to run (name, text), and the other `.sql` names.
type Found = (Vec<(String, String)>, Vec<String>);

pub(super) fn files(f: &Folder) -> Result<Found, OpsError> {
    let names = match &f.at {
        At::Path(p) => std::fs::read_dir(p)
            .map_err(|e| OpsError::Engine(format!("read migrations {}: {e}", f.shown)))?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|e| OpsError::Engine(format!("read migrations {}: {e}", f.shown)))?,
        At::Workspace { root, rel } => walk::list(root, rel, &f.shown)?,
    };
    let (mut matching, mut other) = (Vec::new(), Vec::new());
    for name in names {
        let Some(name) = name.to_str().map(str::to_string) else {
            return Err(OpsError::Usage(format!("non-utf8 filename in {}", f.shown)));
        };
        if Path::new(&name).extension().and_then(|x| x.to_str()) != Some("sql") {
            continue;
        }
        if is_versioned_sql_filename(&name) {
            matching.push(name);
        } else {
            other.push(name);
        }
    }
    matching.sort();
    other.sort();
    let mut read = Vec::with_capacity(matching.len());
    for name in matching {
        let text = match &f.at {
            At::Path(p) => plain_file(&p.join(&name), &name)?,
            At::Workspace { root, rel } => {
                let bytes = k2_core::confined_fs::read_file(root, &rel.join(&name), MIGRATE_SQL_MAX as u64)
                    .map_err(|e| OpsError::Usage(format!("migrations must be inside the workspace, as plain folders and files: {name} ({e})")))?
                    .ok_or_else(|| OpsError::NotFound(format!("migration {name} is gone from {}", f.shown)))?;
                String::from_utf8(bytes).map_err(|_| OpsError::Usage(format!("migration {name} is not UTF-8 text")))?
            }
        };
        read.push((name, text));
    }
    Ok((read, other))
}

/// The owner's file: still only a plain file, never a pipe that waits for a
/// writer, and at most [`MIGRATE_SQL_MAX`] bytes.
fn plain_file(path: &Path, name: &str) -> Result<String, OpsError> {
    use std::io::Read;
    let failed = |e: std::io::Error| OpsError::Engine(format!("read migration {name}: {e}"));
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.custom_flags(libc::O_NONBLOCK);
    }
    let f = open.open(path).map_err(failed)?;
    if !f.metadata().map_err(failed)?.is_file() {
        return Err(OpsError::Usage(format!("migration {name} is not a plain file")));
    }
    let mut text = String::new();
    f.take(MIGRATE_SQL_MAX as u64 + 1).read_to_string(&mut text).map_err(failed)?;
    if text.len() > MIGRATE_SQL_MAX {
        return Err(OpsError::Usage(format!("a migration is at most {} MiB of SQL: {name}", MIGRATE_SQL_MAX / (1024 * 1024))));
    }
    Ok(text)
}

/// The folder below a workspace's root, never through a link.
#[cfg(unix)]
mod walk {
    use super::*;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    fn open_dir_at(dir: Option<&OwnedFd>, name: &std::ffi::OsStr) -> std::io::Result<OwnedFd> {
        let c = CString::new(name.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | if dir.is_some() { libc::O_NOFOLLOW } else { 0 };
        // SAFETY: a valid C string and, below the root, an open folder.
        let fd = unsafe { libc::openat(dir.map_or(libc::AT_FDCWD, |d| d.as_raw_fd()), c.as_ptr(), flags) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a fresh descriptor nothing else owns.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Is `name` in `dir` a link (or a name that answers as one)?
    fn is_link_at(dir: &OwnedFd, name: &std::ffi::OsStr) -> bool {
        let Ok(c) = CString::new(name.as_bytes()) else { return true };
        // SAFETY: an open folder, a valid C string, a zeroed stat to fill.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::fstatat(dir.as_raw_fd(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
        r == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
    }

    /// The folder `rel` below `root`, opened. A link anywhere is refused as
    /// outside before anything says whether its target is there.
    fn open(root: &Path, rel: &Path, named: &str) -> Result<OwnedFd, OpsError> {
        let mut at = open_dir_at(None, root.as_os_str()).map_err(|e| OpsError::Usage(format!("workspace root unavailable: {e}")))?;
        for part in rel.components() {
            let std::path::Component::Normal(name) = part else { return Err(outside(named)) };
            match open_dir_at(Some(&at), name) {
                Ok(next) => at = next,
                Err(_) if is_link_at(&at, name) => return Err(outside(named)),
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
                    return Err(OpsError::NotFound(format!("migrations directory not found: {named}")))
                }
                Err(e) if e.raw_os_error() == Some(libc::ENOTDIR) => {
                    return Err(OpsError::Usage(format!("migrations path is not a directory: {named}")))
                }
                Err(_) => return Err(outside(named)),
            }
        }
        Ok(at)
    }

    pub(super) fn check_folder(root: &Path, rel: &Path, named: &str) -> Result<(), OpsError> {
        open(root, rel, named).map(drop)
    }

    /// The thread's `errno`, to tell the end of a folder from an error.
    #[cfg(target_os = "linux")]
    fn errno() -> *mut libc::c_int {
        // SAFETY: the calling thread's own errno.
        unsafe { libc::__errno_location() }
    }
    #[cfg(not(target_os = "linux"))]
    fn errno() -> *mut libc::c_int {
        // SAFETY: the calling thread's own errno.
        unsafe { libc::__error() }
    }

    /// A folder stream, closed however the listing ends.
    struct Dir(*mut libc::DIR);

    impl Drop for Dir {
        fn drop(&mut self) {
            // SAFETY: a stream fdopendir gave, closed once.
            unsafe { libc::closedir(self.0) };
        }
    }

    /// The names in the folder, listed from the folder that was opened
    /// (`fdopendir`, on Linux and macOS alike).
    pub(super) fn list(root: &Path, rel: &Path, named: &str) -> Result<Vec<std::ffi::OsString>, OpsError> {
        let at = open(root, rel, named)?;
        let failed = |e: std::io::Error| OpsError::Engine(format!("read migrations {named}: {e}"));
        let fd = at.into_raw_fd();
        // SAFETY: an open folder; the stream owns it from here.
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            let e = std::io::Error::last_os_error();
            // SAFETY: fdopendir didn't take it.
            unsafe { libc::close(fd) };
            return Err(failed(e));
        }
        let dir = Dir(stream);
        let mut names = Vec::new();
        loop {
            // SAFETY: this thread's errno, then the open stream.
            let entry = unsafe {
                *errno() = 0;
                libc::readdir(dir.0)
            };
            if entry.is_null() {
                // SAFETY: this thread's errno.
                let code = unsafe { *errno() };
                if code != 0 {
                    return Err(failed(std::io::Error::from_raw_os_error(code)));
                }
                return Ok(names);
            }
            // SAFETY: readdir gave an entry with a NUL-ended name.
            let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(std::ffi::OsStr::from_bytes(name).to_os_string());
            }
        }
    }
}

/// Elsewhere (no `openat`): each part is looked at without following it.
#[cfg(not(unix))]
mod walk {
    use super::*;

    fn check(root: &Path, rel: &Path, named: &str) -> Result<PathBuf, OpsError> {
        let mut at = root.to_path_buf();
        for part in rel.components() {
            at.push(part);
            match std::fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_symlink() => return Err(outside(named)),
                Ok(m) if !m.is_dir() => return Err(OpsError::Usage(format!("migrations path is not a directory: {named}"))),
                Ok(_) => {}
                Err(_) => return Err(OpsError::NotFound(format!("migrations directory not found: {named}"))),
            }
        }
        Ok(at)
    }

    pub(super) fn check_folder(root: &Path, rel: &Path, named: &str) -> Result<(), OpsError> {
        check(root, rel, named).map(drop)
    }

    pub(super) fn list(root: &Path, rel: &Path, named: &str) -> Result<Vec<std::ffi::OsString>, OpsError> {
        let at = check(root, rel, named)?;
        let failed = |e: std::io::Error| OpsError::Engine(format!("read migrations {named}: {e}"));
        std::fs::read_dir(at).map_err(failed)?.map(|e| e.map(|e| e.file_name())).collect::<std::io::Result<Vec<_>>>().map_err(failed)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A folder is listed from the handle it was opened by, on Linux and
    /// macOS alike: every name but `.` and `..`. A link in the way of the
    /// folder, and a file through a link, are refused.
    #[test]
    fn a_folder_is_listed_from_its_handle_and_links_are_refused() {
        let base = dunce::canonicalize(std::env::temp_dir()).unwrap().join(format!("k2-migwalk-{}", uuid::Uuid::new_v4()));
        let (ws, away) = (base.join("ws"), base.join("away"));
        std::fs::create_dir_all(ws.join("m/sub")).unwrap();
        std::fs::create_dir_all(&away).unwrap();
        for f in ["m/0001_a.sql", "m/notes.txt"] {
            std::fs::write(ws.join(f), "SELECT 1;\n").unwrap();
        }
        std::fs::write(away.join("0009_x.sql"), "SELECT 1;\n").unwrap();
        std::os::unix::fs::symlink(away.join("0009_x.sql"), ws.join("m/0002_link.sql")).unwrap();
        std::os::unix::fs::symlink(&away, ws.join("out")).unwrap();
        let listed = walk::list(&ws, Path::new("m"), "m").map(|v| {
            let mut v: Vec<String> = v.into_iter().map(|n| n.to_string_lossy().into_owned()).collect();
            v.sort();
            v
        });
        let ws_s = ws.to_string_lossy().into_owned();
        let out = folder(&ws_s, Some("out"), MigrateReach::Workspace).err().map(|e| (e.code(), e.hint().to_string()));
        let through_a_link = folder(&ws_s, Some("m"), MigrateReach::Workspace).and_then(|f| files(&f)).err().map(|e| e.code());
        let _ = std::fs::remove_dir_all(&base);
        let listed = listed.unwrap_or_else(|e| panic!("listed: {}", e.hint()));
        assert_eq!(listed, ["0001_a.sql", "0002_link.sql", "notes.txt", "sub"]);
        assert!(out.as_ref().is_some_and(|(c, h)| *c == "usage" && h.contains("inside the workspace")), "{out:?}");
        assert_eq!(through_a_link, Some("usage"), "a file through a link is refused");
    }
}
