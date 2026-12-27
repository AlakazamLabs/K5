//! The config folder (`/etc/k2-node`), as the installers set it up.
//!
//! The machine owner's group (`k2nodectl`) writes in this folder: pausing
//! and the policy need no sudo. So root opens the folder from its parent,
//! which only root writes, opens each file in it without following a link,
//! looks at the open file and changes that open file; no path below is used
//! twice.
//!
//! - [`SHARED`]: the group's to change; made here when missing.
//! - [`ROOTS`]: root's own word; looked at here, written only by the `admin`
//!   verbs (a new file renamed into place).
//! - Whatever else lies there: no link, and no second name of a file from
//!   elsewhere.
//!
//! What doesn't fit stops the installer with the file's name and what to do.

use std::ffi::{CStr, CString};
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::config::ADMIN_FILE;
use super::gpu::GPU_FILE;
use super::jobs::JOBS_FILE;

/// The group's files, 0664.
pub const SHARED: &[&str] = &["policy.toml", "control.toml"];
/// Root's files.
pub const ROOTS: &[&str] = &[ADMIN_FILE, JOBS_FILE, GPU_FILE];

/// What a file there has to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Shared,
    Roots,
    Other,
}

/// Give `entry` (`u:<uid>:rw`) on an open file or folder.
pub type SetAcl<'a> = &'a dyn Fn(&OwnedFd, &str) -> Result<(), String>;

/// Who is who: root's uid, and the group that may change the folder.
#[derive(Debug, Clone, Copy)]
pub struct Owners {
    pub root: u32,
    pub group: u32,
}

/// Set the folder up. `text` is a missing shared file's first content.
/// With `human` (a uid) that person gets access by an ACL at once; `Ok`
/// says whether that worked (without the acl tools they have it at their
/// next login, by the group).
pub fn prepare(dir: &Path, who: Owners, text: &dyn Fn(&str) -> String, human: Option<u32>, acl: SetAcl) -> Result<bool, String> {
    let d = open_config_dir(dir, who)?;
    for name in crate::wall::entry_names(&d).map_err(|e| format!("{}: {e}", dir.display()))? {
        let n = name.to_string_lossy();
        let kind = match n.as_ref() {
            n if ROOTS.contains(&n) => Kind::Roots,
            n if SHARED.contains(&n) => Kind::Shared,
            _ => Kind::Other,
        };
        open_checked(&d, dir, &name, who, kind)?;
    }
    let mut shared = Vec::new();
    for name in SHARED {
        let c = CString::new(*name).map_err(|e| e.to_string())?;
        shared.push(match open_checked(&d, dir, &c, who, Kind::Shared)? {
            Some(f) => f,
            None => make(&d, dir, &c, &text(name), who)?,
        });
    }
    let Some(uid) = human else { return Ok(false) };
    if acl(&d, &format!("u:{uid}:rwx")).is_err() {
        return Ok(false);
    }
    for (f, name) in shared.iter().zip(SHARED) {
        acl(f, &format!("u:{uid}:rw")).map_err(|e| format!("access for uid {uid} to {}: {e}", dir.join(name).display()))?;
    }
    Ok(true)
}

/// The folder, opened from its parent (root's, writable by root only), made
/// when missing: root's, the group's to write.
fn open_config_dir(dir: &Path, who: Owners) -> Result<OwnedFd, String> {
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Err(format!("{} isn't a folder's full path", dir.display()));
    };
    // Root's own links above are fine (`/etc` on a Mac).
    let parent = std::fs::canonicalize(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let p = crate::wall::open_dir_path(&parent)?;
    let (uid, mode) = crate::wall::owner_and_mode(&p).map_err(|e| format!("{}: {e}", parent.display()))?;
    if uid != who.root || mode & 0o022 != 0 {
        return Err(format!("{} must be root's and writable by root only (uid {uid}, mode {mode:o})", parent.display()));
    }
    let name = CString::new(name.as_bytes()).map_err(|_| "a NUL in the folder's name".to_string())?;
    let d = crate::wall::ensure_child_dir(&p, &name, 0o755)
        .map_err(|e| format!("{} must be a plain folder of root's, not a link or a file ({e}). Look at it, remove it and run this again", dir.display()))?;
    let uid = crate::wall::owner_and_mode(&d).map_err(|e| format!("{}: {e}", dir.display()))?.0;
    if uid != who.root {
        return Err(format!("{0} belongs to uid {uid}, not to root. If its content is right: sudo chown root {0}, and run this again", dir.display()));
    }
    // SAFETY: a valid fd.
    if unsafe { libc::fchown(d.as_raw_fd(), who.root, who.group) != 0 || libc::fchmod(d.as_raw_fd(), 0o2775) != 0 } {
        return Err(format!("{}: {}", dir.display(), std::io::Error::last_os_error()));
    }
    Ok(d)
}

fn open_at(d: &OwnedFd, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> std::io::Result<std::fs::File> {
    // SAFETY: a valid dir fd and C string; the fd is owned by the File.
    let fd = unsafe { libc::openat(d.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, mode) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a fresh fd nothing else owns.
    Ok(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// `name` in the open folder, opened without following a link and looked at
/// as the open file; `None`: not there.
fn open_checked(d: &OwnedFd, dir: &Path, name: &CStr, who: Owners, kind: Kind) -> Result<Option<OwnedFd>, String> {
    use std::os::unix::fs::MetadataExt;
    let at = dir.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
    let at = at.display();
    let stop = |what: String| Err(format!("{at} {what}. Nothing was changed there. Look at it (ls -l {at}), move it away (sudo mv {at} {at}.old) and run this again"));
    for _ in 0..8 {
        let f = match open_at(d, name, libc::O_RDONLY, 0) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return stop("is a link, and root follows none there".into()),
            Err(_) if kind == Kind::Other => return Ok(None),
            Err(e) => return stop(format!("can't be opened ({e})")),
        };
        let m = f.metadata().map_err(|e| format!("{at}: {e}"))?;
        let mode = m.mode() & 0o7777;
        if !m.is_file() {
            if kind == Kind::Other {
                return Ok(None);
            }
            return stop("isn't a plain file".into());
        }
        match m.nlink() {
            // Replaced just now: look at the new one.
            0 => continue,
            1 => {}
            n => return stop(format!("has {n} names, so it may be a file from elsewhere")),
        }
        if kind == Kind::Roots && (m.uid() != who.root || mode & 0o022 != 0) {
            return stop(format!("must be root's and writable by root only (uid {}, mode {mode:o})", m.uid()));
        }
        // A file of root's among the shared ones is one root made here.
        if kind == Kind::Shared && m.uid() == who.root && (mode != 0o664 || m.gid() != who.group) {
            return Err(format!(
                "{at} is root's, but not as {} makes it (gid {}, mode {mode:o}). Nothing was changed there. Look at it (ls -l {at}); if it is the node's: sudo chgrp k2nodectl {at} && sudo chmod 664 {at}, and run this again",
                k2_brand::PRODUCT_NAME,
                m.gid()
            ));
        }
        return Ok(Some(f.into()));
    }
    Err(format!("{at} is being replaced all the time; run this again"))
}

/// A new shared file, 0664 and the group's. It takes the name only if
/// nothing is there.
fn make(d: &OwnedFd, dir: &Path, name: &CStr, text: &str, who: Owners) -> Result<OwnedFd, String> {
    let n = name.to_string_lossy();
    let bad = |e: String| format!("make {}: {e}", dir.join(n.as_ref()).display());
    let id = k2_node_proto::crypto::random_id()?;
    let tmp = CString::new(format!(".{n}.tmp-{}", &id[..16])).map_err(|e| bad(e.to_string()))?;
    let mut f = open_at(d, &tmp, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600).map_err(|e| bad(e.to_string()))?;
    let r = f.write_all(text.as_bytes()).and_then(|()| {
        // SAFETY: valid fds and C strings. A hard link takes a name only
        // when it is free.
        let ok = unsafe {
            libc::fchown(f.as_raw_fd(), who.root, who.group) == 0
                && libc::fchmod(f.as_raw_fd(), 0o664) == 0
                && libc::linkat(d.as_raw_fd(), tmp.as_ptr(), d.as_raw_fd(), name.as_ptr(), 0) == 0
        };
        if ok { f.sync_all() } else { Err(std::io::Error::last_os_error()) }
    });
    // SAFETY: a valid dir fd and C string; our own temp name.
    unsafe { libc::unlinkat(d.as_raw_fd(), tmp.as_ptr(), 0) };
    match r {
        // Its one name is the one it was made for.
        Ok(()) if f.metadata().is_ok_and(|m| std::os::unix::fs::MetadataExt::nlink(&m) == 1) => Ok(f.into()),
        Ok(()) => Err(bad("somebody else changed it at the same moment; look at it, then run this again".into())),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => open_checked(d, dir, name, who, Kind::Shared)?.ok_or_else(|| bad("it came and went; run this again".into())),
        Err(e) => Err(bad(e.to_string())),
    }
}

/// `setfacl` on the open file itself: the program gets this process's
/// descriptor as its path, so it looks no name up.
#[cfg(target_os = "linux")]
pub fn setfacl(fd: &OwnedFd, entry: &str) -> Result<(), String> {
    let prog = super::jobs::find_program_in_sbin("setfacl").ok_or("setfacl not found (the acl package)")?;
    let at = format!("/proc/{}/fd/{}", std::process::id(), fd.as_raw_fd());
    super::exec::run_fixed(&prog.display().to_string(), &["-m", entry, &at])
}

/// macOS: the installer gives the folder's ACL itself; the folder's name is
/// in one only root writes.
#[cfg(not(target_os = "linux"))]
pub fn setfacl(_fd: &OwnedFd, _entry: &str) -> Result<(), String> {
    Err("Linux only".into())
}

#[cfg(test)]
#[path = "confdir_tests.rs"]
mod tests;
