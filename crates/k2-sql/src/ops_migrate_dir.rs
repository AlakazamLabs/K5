//! The folder `db migrate` reads its files from. Held to the workspace for
//! an agent, an API key and a login below Admin: the folder is walked from
//! the workspace's root one name at a time, never through a link, and each
//! file is opened from the folder it is in, never through a link either, and
//! read only when it is a plain file of at most [`MIGRATE_SQL_MAX`] bytes. A
//! full path to a folder in the workspace is fine. An agent whose workspace
//! isn't held to its folder (`own_file::held`) may name a folder elsewhere, by
//! its path or through a link, and a file in it may be a link: the opened
//! folder and each opened file are where `own_file::Way::may` lets a link
//! lead, and in no other workspace's own folder. The owner (and an Owner or
//! Admin login) may name any folder.
//!
//! Every file is read before anything runs: a file that can't be read stops
//! the run before the first one is applied.

use super::*;
use super::migrate_ci::MIGRATE_SQL_MAX;
use k2_core::inside::{self, Links};
use k2_core::workspace::own_file::{self, Way};

/// How far a caller's migrations folder may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateReach {
    /// Plain folders in the workspace.
    Workspace,
    /// An agent's: those, and when its workspace isn't held to its folder,
    /// folders and linked files elsewhere that are closed to nobody.
    Agent,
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
    /// An agent's whose workspace (`ws`) isn't held to its folder: where the
    /// folder really is, asked again of what is opened ([`elsewhere`]).
    Elsewhere { ws: String, root: PathBuf, rel: PathBuf },
}

/// May the migrations of the workspace at `ws`, not held to its folder, be
/// at the real place `real`?
fn elsewhere(ws: &str, real: &Path) -> Result<(), String> {
    let way = Way::of(ws);
    way.may(real, real, None, false)?;
    if way.in_anothers_own_folder(real) {
        return Err("it is in another workspace's own folder".into());
    }
    Ok(())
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
    let below = below_root(ws_path, &root, named);
    let no = |why: String| OpsError::Usage(format!("migrations folder {named}: {why}"));
    if reach == MigrateReach::Agent && !own_file::held(ws_path) {
        let (root, rel) = match below {
            // The workspace's own folder itself.
            Some(rel) if rel.as_os_str().is_empty() => (root, rel),
            _ => inside::place(&root, &root.join(named), Links::Anywhere).map(|at| (at.root, at.rel)).map_err(no)?,
        };
        elsewhere(ws_path, &root.join(&rel)).map_err(no)?;
        walk::check_folder(&root, &rel, named)?;
        return Ok(Folder { shown, at: At::Elsewhere { ws: ws_path.to_string(), root, rel } });
    }
    let rel = below.ok_or_else(|| outside(named))?;
    // No link on the way is followed; the folder itself may still be one
    // that is closed to everybody (a home folder that is the workspace).
    own_file::may_follow(ws_path, &root.join(&rel), false).map_err(no)?;
    walk::check_folder(&root, &rel, named)?;
    Ok(Folder { shown, at: At::Workspace { root, rel } })
}

/// The names in the folder of an agent whose workspace isn't held to it.
fn names_elsewhere(ws: &str, root: &Path, rel: &Path, named: &str) -> Result<Vec<std::ffi::OsString>, OpsError> {
    walk::list(root, rel, named, Some(&|real| elsewhere(ws, real)))
}

/// The names of the numbered migration files (`NNNN_….sql`) already in the
/// workspace's folder `dir`, listed from the opened folder like the files
/// are read. No such folder: none.
pub(crate) fn numbered_files(ws_path: &str, dir: &str) -> Result<Vec<String>, OpsError> {
    let at = match folder(ws_path, Some(dir), MigrateReach::Agent) {
        Ok(Folder { at: At::Workspace { root, rel }, .. }) => walk::list(&root, &rel, dir, None)?,
        Ok(Folder { at: At::Elsewhere { ws, root, rel }, .. }) => names_elsewhere(&ws, &root, &rel, dir)?,
        Ok(_) | Err(OpsError::NotFound(_)) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut v: Vec<String> = at
        .iter()
        .filter_map(|n| n.to_str().map(str::to_string))
        .filter(|n| n.ends_with(".sql") && n.len() > 5 && n.as_bytes()[..4].iter().all(u8::is_ascii_digit) && n.as_bytes()[4] == b'_')
        .collect();
    v.sort();
    Ok(v)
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
        At::Workspace { root, rel } => walk::list(root, rel, &f.shown, None)?,
        At::Elsewhere { ws, root, rel } => names_elsewhere(ws, root, rel, &f.shown)?,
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
            At::Elsewhere { ws, root, rel } => file_elsewhere(ws, &root.join(rel).join(&name), &name)?,
        };
        read.push((name, text));
    }
    Ok((read, other))
}

/// The text of a file, or of the one it is a link to, for the workspace at
/// `ws` that isn't held to its folder. It is opened once, never waiting on a
/// pipe, and what was opened is asked about and read: a plain file with one
/// name, of at most [`MIGRATE_SQL_MAX`] bytes, where [`elsewhere`] lets it be.
fn file_elsewhere(ws: &str, file: &Path, name: &str) -> Result<String, OpsError> {
    let no = |why: String| OpsError::Usage(format!("migration {name}: {why}"));
    let (f, real) = own_file::open_linked(ws, file)
        .map_err(|r| no(r.why))?
        .ok_or_else(|| no("it isn't there, or is a link that leads nowhere".into()))?;
    elsewhere(ws, &real).map_err(no)?;
    capped(f, name)
}

/// The owner's file: still only a plain file, never a pipe that waits for a
/// writer, and at most [`MIGRATE_SQL_MAX`] bytes.
fn plain_file(path: &Path, name: &str) -> Result<String, OpsError> {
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
    capped(f, name)
}

/// The text of the opened migration, at most [`MIGRATE_SQL_MAX`] bytes.
fn capped(f: std::fs::File, name: &str) -> Result<String, OpsError> {
    use std::io::Read;
    let mut text = String::new();
    f.take(MIGRATE_SQL_MAX as u64 + 1).read_to_string(&mut text).map_err(|e| OpsError::Engine(format!("read migration {name}: {e}")))?;
    if text.len() > MIGRATE_SQL_MAX {
        return Err(OpsError::Usage(format!("a migration is at most {} MiB of SQL: {name}", MIGRATE_SQL_MAX / (1024 * 1024))));
    }
    Ok(text)
}

/// Whether a folder may be where it really is; `Err` says why not.
type May<'a> = &'a dyn Fn(&Path) -> Result<(), String>;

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
    /// (`fdopendir`, on Linux and macOS alike). `may` is asked where the
    /// opened folder is before anything in it is.
    pub(super) fn list(root: &Path, rel: &Path, named: &str, may: Option<super::May>) -> Result<Vec<std::ffi::OsString>, OpsError> {
        let at = std::fs::File::from(open(root, rel, named)?);
        let failed = |e: std::io::Error| OpsError::Engine(format!("read migrations {named}: {e}"));
        if let Some(may) = may {
            let real = k2_core::agent_fence::fd_path(&at).ok_or_else(|| failed(std::io::Error::other("where it is can't be read")))?;
            may(&real).map_err(|why| OpsError::Usage(format!("migrations folder {named}: {why}")))?;
        }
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

    pub(super) fn list(root: &Path, rel: &Path, named: &str, may: Option<super::May>) -> Result<Vec<std::ffi::OsString>, OpsError> {
        let at = check(root, rel, named)?;
        if let Some(may) = may {
            may(&at).map_err(|why| OpsError::Usage(format!("migrations folder {named}: {why}")))?;
        }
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
        let listed = walk::list(&ws, Path::new("m"), "m", None).map(|v| {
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
