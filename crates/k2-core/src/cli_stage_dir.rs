//! The folder the CLI stage writes in, held open, and every step
//! of the stage done relative to it (`*at` calls on that descriptor).
//!
//! [`StageDir::open`] walks the folder's path one name at a time with
//! `openat(O_DIRECTORY | O_NOFOLLOW)`, making a missing folder only inside
//! one already checked. A link on the way is followed only when it is
//! root's (`/var` on macOS): a link the daemon's own user made (say
//! `~/.local/bin` pointing at `/usr/local/bin`) is refused. The folder it
//! ends in must be this process's own (its `fstat` on the open descriptor);
//! a root process also needs it, and every folder above it, root's and not
//! writable by group or others (a sticky folder such as `/tmp` above it is
//! fine: nobody else can move an entry in it).
//!
//! From then on nothing is looked up by path: the command and its temp
//! names are looked at with `fstatat(AT_SYMLINK_NOFOLLOW)`, read through
//! `openat(O_NOFOLLOW | O_NONBLOCK)`, written as a new file
//! (`O_CREAT | O_EXCL | O_NOFOLLOW`, `fchmod`) or a new link (`symlinkat`)
//! under a temp name and renamed over the name (`renameat`), and swept with
//! `unlinkat`. A folder, link or file swapped in under the same names
//! between two steps is never written through.

use std::ffi::{CStr, CString, OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// The most links followed on the way (the kernel's own bound).
const MAX_LINKS: usize = 40;

/// The most the stage reads of a file at the command's name.
const MAX_READ: u64 = 16 << 20;

/// The folder the stage writes in, open.
pub(crate) struct StageDir {
    fd: OwnedFd,
    /// Its path, for messages and for a relative link's target.
    pub(crate) path: PathBuf,
}

fn cname(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name with a NUL byte"))
}

fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is a valid buffer for fstat to fill.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open; `st` is a valid buffer.
    check(unsafe { libc::fstat(fd, &mut st) })?;
    Ok(st)
}

// `mode_t` is u16 on macOS and u32 on Linux: one cast each, here.
#[allow(clippy::unnecessary_cast)]
const S_IFMT: u32 = libc::S_IFMT as u32;
#[allow(clippy::unnecessary_cast)]
const S_IFDIR: u32 = libc::S_IFDIR as u32;
#[allow(clippy::unnecessary_cast)]
const S_IFLNK: u32 = libc::S_IFLNK as u32;
#[allow(clippy::unnecessary_cast)]
const S_IFREG: u32 = libc::S_IFREG as u32;
#[allow(clippy::unnecessary_cast)]
const S_ISVTX: u32 = libc::S_ISVTX as u32;

#[allow(clippy::unnecessary_cast)]
fn mode_of(st: &libc::stat) -> u32 {
    st.st_mode as u32
}

fn is_kind(st: &libc::stat, kind: u32) -> bool {
    mode_of(st) & S_IFMT == kind
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("{}: {why}", path.display()))
}

/// How a folder on the way is opened: on Linux `O_PATH`, which needs only
/// search permission (a folder the daemon may pass through but not list,
/// as a job's folder on a compute node); elsewhere for reading.
#[cfg(target_os = "linux")]
const WALK: libc::c_int = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
#[cfg(not(target_os = "linux"))]
const WALK: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

fn open_root() -> io::Result<OwnedFd> {
    // SAFETY: a NUL-terminated literal.
    let fd = check(unsafe { libc::open(c"/".as_ptr(), WALK) })?;
    // SAFETY: `fd` was just opened and is ours.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A folder `name` in `dir`, never through a link: `None` when `name` is a
/// link or not a folder (looked at by the caller).
fn open_dir_at(dir: RawFd, name: &CStr) -> io::Result<Option<OwnedFd>> {
    // SAFETY: `dir` is open; `name` is NUL-terminated.
    let fd = unsafe { libc::openat(dir, name.as_ptr(), WALK) };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => Ok(None),
            _ => Err(e),
        };
    }
    // SAFETY: `fd` was just opened and is ours.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // An O_PATH open of a link can hand back the link itself: a folder only.
    Ok(is_kind(&fstat(fd.as_raw_fd())?, S_IFDIR).then_some(fd))
}

/// The folder `dir` (opened to walk), opened again for reading.
fn reopen_for_reading(dir: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: `dir` is open; a NUL-terminated literal.
    let fd = check(unsafe { libc::openat(dir, c".".as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) })?;
    // SAFETY: `fd` was just opened and is ours.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn lstat_at(dir: RawFd, name: &CStr) -> io::Result<Option<libc::stat>> {
    // SAFETY: a zeroed stat is a valid buffer.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `dir` is open; `name` is NUL-terminated; `st` is a valid buffer.
    let rc = unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    if rc == 0 {
        return Ok(Some(st));
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(e)
    }
}

fn read_link_at(dir: RawFd, name: &CStr) -> io::Result<PathBuf> {
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `dir` is open; `name` is NUL-terminated; the buffer is `buf.len()` bytes.
    let n = unsafe { libc::readlinkat(dir, name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let n = n as usize;
    if n >= buf.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "link target too long"));
    }
    buf.truncate(n);
    Ok(PathBuf::from(OsString::from(std::ffi::OsStr::from_bytes(&buf))))
}

/// A folder on the way (`st`): root's process needs it root's and, unless
/// it is sticky, not writable by group or others.
fn root_ok_above(st: &libc::stat) -> bool {
    st.st_uid == 0 && (mode_of(st) & 0o022 == 0 || mode_of(st) & S_ISVTX != 0)
}

/// The folder the stage writes in: this process's own; for root, root's and
/// not writable by group or others.
fn check_own(fd: RawFd, path: &Path) -> io::Result<()> {
    let st = fstat(fd)?;
    let me = euid();
    if st.st_uid != me {
        return Err(refused(path, &format!("is not this daemon's folder (owner uid {}, the daemon runs as uid {me}): it writes nothing there", st.st_uid)));
    }
    if me == 0 && mode_of(&st) & 0o022 != 0 {
        return Err(refused(path, "is writable by group or others: root writes nothing there"));
    }
    Ok(())
}

impl StageDir {
    /// Open `path` (absolute) for the stage. `create`: make missing
    /// folders, each only inside one this process may write in (its own).
    /// `ErrorKind::NotFound` when a folder is missing and `create` is off.
    pub(crate) fn open(path: &Path, create: bool) -> io::Result<StageDir> {
        if !path.is_absolute() {
            return Err(refused(path, "not an absolute path"));
        }
        let me = euid();
        let mut todo: std::collections::VecDeque<OsString> = std::collections::VecDeque::new();
        for c in path.components() {
            match c {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(n) => todo.push_back(n.to_os_string()),
                _ => return Err(refused(path, "only plain names are allowed")),
            }
        }
        let mut cur = open_root()?;
        let mut links = 0;
        while let Some(name) = todo.pop_front() {
            let c = cname(&name)?;
            if me == 0 {
                let st = fstat(cur.as_raw_fd())?;
                if !root_ok_above(&st) {
                    return Err(refused(path, "a folder on the way isn't root's alone: root writes nothing there"));
                }
            }
            if name == ".." {
                cur = open_dir_at(cur.as_raw_fd(), &c)?.ok_or_else(|| refused(path, "'..' is not a folder"))?;
                continue;
            }
            match open_dir_at(cur.as_raw_fd(), &c) {
                Ok(Some(fd)) => cur = fd,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !create {
                        return Err(e);
                    }
                    check_own(cur.as_raw_fd(), path)?;
                    // SAFETY: `cur` is open; `c` is NUL-terminated.
                    let rc = unsafe { libc::mkdirat(cur.as_raw_fd(), c.as_ptr(), 0o755) };
                    if rc != 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() != io::ErrorKind::AlreadyExists {
                            return Err(e);
                        }
                    }
                    cur = open_dir_at(cur.as_raw_fd(), &c)?.ok_or_else(|| refused(path, &format!("{} is not a folder", name.to_string_lossy())))?;
                }
                Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {}: {e}", path.display(), name.to_string_lossy()))),
                Ok(None) => {
                    // A link, or not a folder: follow only a link of root's.
                    let Some(st) = lstat_at(cur.as_raw_fd(), &c)? else {
                        return Err(refused(path, &format!("{} went away", name.to_string_lossy())));
                    };
                    if !is_kind(&st, S_IFLNK) {
                        return Err(refused(path, &format!("{} is not a folder", name.to_string_lossy())));
                    }
                    if st.st_uid != 0 {
                        return Err(refused(path, &format!("{} is a link that isn't root's: it is not followed", name.to_string_lossy())));
                    }
                    links += 1;
                    if links > MAX_LINKS {
                        return Err(refused(path, "too many links"));
                    }
                    let to = read_link_at(cur.as_raw_fd(), &c)?;
                    if to.is_absolute() {
                        cur = open_root()?;
                    }
                    let mut parts: Vec<OsString> = Vec::new();
                    for comp in to.components() {
                        match comp {
                            Component::RootDir | Component::CurDir => {}
                            Component::ParentDir => parts.push(OsString::from("..")),
                            Component::Normal(n) => parts.push(n.to_os_string()),
                            Component::Prefix(_) => return Err(refused(path, "a link with a drive part")),
                        }
                    }
                    for p in parts.into_iter().rev() {
                        todo.push_front(p);
                    }
                }
            }
        }
        check_own(cur.as_raw_fd(), path)?;
        Ok(StageDir { fd: reopen_for_reading(cur.as_raw_fd())?, path: path.to_path_buf() })
    }

    fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// What is at `name`, never through a link.
    pub(crate) fn lstat(&self, name: &OsStr) -> io::Result<Option<libc::stat>> {
        lstat_at(self.raw(), &cname(name)?)
    }

    pub(crate) fn is_link(&self, name: &OsStr) -> bool {
        matches!(self.lstat(name), Ok(Some(st)) if is_kind(&st, S_IFLNK))
    }

    /// The link `name`'s target, read without following it.
    pub(crate) fn read_link(&self, name: &OsStr) -> io::Result<PathBuf> {
        read_link_at(self.raw(), &cname(name)?)
    }

    /// The bytes of the regular file `name`; `None` for anything else
    /// (a link, a folder, a FIFO is never opened blocking).
    pub(crate) fn read_regular(&self, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
        let c = cname(name)?;
        // SAFETY: `self` is open; `c` is NUL-terminated.
        let fd = unsafe { libc::openat(self.raw(), c.as_ptr(), libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENOENT) | Some(libc::ELOOP) | Some(libc::EISDIR) | Some(libc::ENXIO) => Ok(None),
                _ => Err(e),
            };
        }
        // SAFETY: `fd` was just opened and is ours.
        let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let st = fstat(file.as_raw_fd())?;
        if !is_kind(&st, S_IFREG) {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.take(MAX_READ).read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn unlink(&self, name: &OsStr) -> io::Result<()> {
        let c = cname(name)?;
        // SAFETY: `self` is open; `c` is NUL-terminated.
        check(unsafe { libc::unlinkat(self.raw(), c.as_ptr(), 0) }).map(|_| ())
    }

    fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (f, t) = (cname(from)?, cname(to)?);
        // SAFETY: `self` is open; both names are NUL-terminated.
        check(unsafe { libc::renameat(self.raw(), f.as_ptr(), self.raw(), t.as_ptr()) }).map(|_| ())
    }

    /// The temp name this process swaps `name` in through.
    fn temp_for(name: &OsStr) -> OsString {
        let mut t = OsString::from(".");
        t.push(name);
        t.push(format!(".k2-link-{}", std::process::id()));
        t
    }

    /// Put a new file with `bytes`, mode `mode`, at `name` in one step: a
    /// new file under the temp name, renamed over `name` (a folder there
    /// fails the rename and stays).
    pub(crate) fn replace_with_file(&self, name: &OsStr, bytes: &[u8], mode: u32) -> io::Result<()> {
        let tmp = Self::temp_for(name);
        match self.unlink(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let c = cname(&tmp)?;
        // SAFETY: `self` is open; `c` is NUL-terminated.
        let fd = check(unsafe {
            libc::openat(self.raw(), c.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600 as libc::c_uint)
        })?;
        // SAFETY: `fd` was just opened and is ours.
        let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let written = file
            .write_all(bytes)
            // SAFETY: `file` is open.
            .and_then(|()| check(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) }).map(|_| ()))
            .and_then(|()| file.sync_all())
            .and_then(|()| self.rename(&tmp, name));
        if written.is_err() {
            let _ = self.unlink(&tmp);
        }
        written
    }

    /// Put a link to `target` at `name` in one step: a new link under the
    /// temp name, renamed over `name`.
    pub(crate) fn replace_with_link(&self, target: &Path, name: &OsStr) -> io::Result<()> {
        let tmp = Self::temp_for(name);
        match self.unlink(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let (t, c) = (cname(target.as_os_str())?, cname(&tmp)?);
        // SAFETY: `self` is open; both are NUL-terminated.
        check(unsafe { libc::symlinkat(t.as_ptr(), self.raw(), c.as_ptr()) })?;
        self.rename(&tmp, name).inspect_err(|_| {
            let _ = self.unlink(&tmp);
        })
    }

    /// The names in the folder (not `.` / `..`).
    fn entries(&self) -> Vec<OsString> {
        // SAFETY: `self` is open; F_DUPFD_CLOEXEC makes a new descriptor.
        let dup = unsafe { libc::fcntl(self.raw(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Vec::new();
        }
        // SAFETY: `dup` is ours; fdopendir takes it over on success.
        let stream = unsafe { libc::fdopendir(dup) };
        if stream.is_null() {
            // SAFETY: fdopendir failed, so `dup` is still ours to close.
            unsafe { libc::close(dup) };
            return Vec::new();
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: `stream` is a valid DIR*.
            let ent = unsafe { libc::readdir(stream) };
            if ent.is_null() {
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated name inside `*ent`.
            let n = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if n.to_bytes() != b"." && n.to_bytes() != b".." {
                names.push(OsString::from(OsStr::from_bytes(n.to_bytes())));
            }
        }
        // SAFETY: `stream` is ours; closing it closes `dup`.
        unsafe { libc::closedir(stream) };
        names
    }

    /// Remove the swap temps a stage left here when its process stopped
    /// between the two halves (a running process's temp is its own).
    /// Returns what went.
    pub(crate) fn sweep_temp_links(&self) -> Vec<PathBuf> {
        let mut gone = Vec::new();
        for name in self.entries() {
            let Some(pid) = name.to_str().and_then(k2_client::cli_install::temp_link_pid) else { continue };
            if pid <= 0 || process_running(pid) {
                continue;
            }
            let plain = matches!(self.lstat(&name), Ok(Some(st)) if is_kind(&st, S_IFLNK) || is_kind(&st, S_IFREG));
            if plain && self.unlink(&name).is_ok() {
                gone.push(self.path.join(&name));
            }
        }
        gone
    }
}

fn process_running(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return true;
    }
    io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
