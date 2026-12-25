//! Make folders and write files at `<root>/<rel>` without following a link
//! anywhere in `rel`.
//!
//! `root` is a folder the caller already trusts (it and its ancestors may be
//! links, like `/tmp` on macOS or a home folder on another disk). `rel` is
//! plain names only: no `..`, `.`, root or drive part ([`check_rel`]).
//!
//! Unix walks `rel` from an open handle of the folder above each part:
//! `openat(O_DIRECTORY|O_NOFOLLOW)` for a folder, `mkdirat` for a missing
//! one, and `openat(O_NOFOLLOW)` for the file. A link at any part is
//! refused, never followed, even one that appears between two steps.
//! Windows has no `openat`: each part is looked at with `symlink_metadata`
//! (a symlink or junction is refused) and the file is opened with
//! `FILE_FLAG_OPEN_REPARSE_POINT`.
//!
//! A file is written only when it is a regular file with no other name (a
//! hard link is refused), so a write never lands in a file outside `root`.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path};

/// `rel` is one or more plain names (no `..`, `.`, root or drive part, and
/// on Windows no `:` or `\` inside a name).
pub fn check_rel(rel: &Path) -> io::Result<()> {
    let mut any = false;
    for c in rel.components() {
        match c {
            Component::Normal(name) => {
                #[cfg(windows)]
                {
                    let s = name.to_string_lossy();
                    if s.contains(':') || s.contains('\\') {
                        return Err(invalid(rel, "a name holds ':' or '\\'"));
                    }
                }
                let _ = name;
                any = true;
            }
            _ => return Err(invalid(rel, "only plain names are allowed (no '..', '.', root or drive part)")),
        }
    }
    if !any {
        return Err(invalid(rel, "empty path"));
    }
    Ok(())
}

fn invalid(rel: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {why}", rel.display()))
}

fn linked(rel: &Path) -> io::Error {
    io::Error::other(format!(
        "{}: a part of this path is a link or not a folder; it is not followed",
        rel.display()
    ))
}

/// Make `<root>/<rel>` and its missing parents below `root`, refusing a
/// link at any part of `rel`.
pub fn create_dir_all(root: &Path, rel: &Path) -> io::Result<()> {
    check_rel(rel)?;
    imp::open_dirs(root, rel, rel.components().count(), true).map(|_| ())
}

/// Create or replace the file `<root>/<rel>` with `bytes` (its parents are
/// made as needed). `mode` (unix) sets the permission bits after the write.
pub fn write_file(root: &Path, rel: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    check_rel(rel)?;
    let mut f = imp::open_file(root, rel, false)?.expect("open_file without create_new always yields a file");
    f.set_len(0)?;
    f.write_all(bytes)?;
    set_mode(&f, mode)?;
    Ok(())
}

/// Write `bytes` to `<root>/<rel>` only when nothing is there yet (a file,
/// folder or link). `Ok(false)` when something already is.
pub fn write_new_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<bool> {
    check_rel(rel)?;
    match imp::open_file(root, rel, true)? {
        Some(mut f) => {
            f.write_all(bytes)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Read the regular file `<root>/<rel>` the way the writes open it: the
/// folders walked from `root` and the file opened from the last one's
/// handle, never through a link (`O_NOFOLLOW|O_NONBLOCK`), then
/// [`check_opened`], then at most `max` bytes. `Ok(None)` when nothing is
/// there (no folder is made); an error when it is bigger, a link, not a
/// regular file or a file with a second name.
pub fn read_file(root: &Path, rel: &Path, max: u64) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    check_rel(rel)?;
    let Some(f) = imp::open_read(root, rel)? else { return Ok(None) };
    check_opened(&f, rel)?;
    let mut out = Vec::new();
    (&f).take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, format!("{}: too big (over {max} bytes)", rel.display())));
    }
    Ok(Some(out))
}

/// Open the plain file `<root>/<rel>` to read, walked as [`read_file`] does:
/// no link at any part is followed, and what is checked is the open file. A
/// file with a second name is one too (pnpm and others put packages into a
/// project as hard links). `Ok(None)` when nothing is there; an error for a
/// link, a pipe or a folder.
pub fn open_plain(root: &Path, rel: &Path) -> io::Result<Option<File>> {
    check_rel(rel)?;
    let Some(f) = imp::open_read(root, rel)? else { return Ok(None) };
    if !f.metadata()?.is_file() {
        return Err(io::Error::other(format!("{}: not a regular file", rel.display())));
    }
    Ok(Some(f))
}

/// Replace the file `<root>/<rel>` (or make it) with `bytes` atomically:
/// a reader sees the old bytes or the new, never a cut-off file. An
/// existing target must be a regular file with one name (not a link).
pub fn replace_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<()> {
    check_rel(rel)?;
    imp::replace_file(root, rel, bytes, NewFile::Shared)
}

/// [`replace_file`] for bytes that are nobody else's: they are only ever in
/// a file that is owner-only (0600; on Windows an owner-only DACL, set on
/// the open handle while the file is empty), swapped in in one step. An
/// existing file's mode carries over with [`NewFile::PrivateKeepMode`]; on
/// Windows the result is always owner-only.
pub fn write_private_file(root: &Path, rel: &Path, bytes: &[u8], new: NewFile) -> io::Result<()> {
    check_rel(rel)?;
    imp::replace_file(root, rel, bytes, new)
}

/// Who may read what a replace swaps in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewFile {
    /// The old file's mode, or 0644 where none was.
    Shared,
    /// The old file's mode, or 0600 where none was.
    PrivateKeepMode,
    /// 0600, whatever the old file had.
    Private,
}

impl NewFile {
    /// The mode a file swapped in for one with `old` permissions gets.
    #[cfg(unix)]
    fn permissions(self, old: Option<std::fs::Permissions>) -> std::fs::Permissions {
        use std::os::unix::fs::PermissionsExt;
        let of = std::fs::Permissions::from_mode;
        match (self, old) {
            (NewFile::Private, _) | (NewFile::PrivateKeepMode, None) => of(0o600),
            (_, Some(p)) => p,
            (NewFile::Shared, None) => of(0o644),
        }
    }
}

/// `path` as a place below `root` for the functions here: `root` resolved,
/// and the names below it with every link in the folders above `path`
/// followed (they must stay inside). The last name is kept as it is, so a
/// link there is still a link. An error when a folder is missing or leads out.
pub fn below(root: &Path, path: &Path) -> io::Result<(std::path::PathBuf, std::path::PathBuf)> {
    let root = dunce::canonicalize(root)?;
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(invalid(path, "it names no file"));
    };
    let dir = dunce::canonicalize(dir)?;
    let rel = dir.strip_prefix(&root).map_err(|_| invalid(path, "it is outside the folder"))?.join(name);
    check_rel(&rel)?;
    Ok((root, rel))
}

/// Remove the name `<root>/<rel>` from its opened folder: a file, or a link
/// as a link (never what it leads to). `Ok(false)` when nothing is there; a
/// folder is an error.
pub fn remove_file(root: &Path, rel: &Path) -> io::Result<bool> {
    check_rel(rel)?;
    imp::remove_file(root, rel)
}

/// Remove the file `<root>/<rel>` that still holds exactly `was`, and put
/// zeros over what it held. The file is opened from its folder's handle
/// (never through a link, one name only), read again, taken out of that
/// folder, and zeroed through the same handle; when any step before the
/// removal fails the file is whole.
pub fn wipe_file(root: &Path, rel: &Path, was: &[u8]) -> io::Result<Wiped> {
    check_rel(rel)?;
    let mut f = imp::open_to_wipe(root, rel)?;
    check_opened(&f.file, rel)?;
    {
        use std::io::Read;
        let mut now = Vec::new();
        (&f.file).take(was.len() as u64 + 1).read_to_end(&mut now)?;
        if now != was {
            return Ok(Wiped::Changed);
        }
    }
    f.unlink(rel)?;
    Ok(if zero(&mut f.file, was.len()).is_ok() { Wiped::Gone } else { Wiped::GoneNotZeroed })
}

/// What [`wipe_file`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wiped {
    Gone,
    /// The file is removed; the zeros could not be written.
    GoneNotZeroed,
    /// It holds something else than what was read: it stays as it is.
    Changed,
}

/// Put what `src` gives in a new file `<root>/<rel>`, in one step: written
/// beside it in the opened folder, then given its name only when nothing has
/// it. `Ok(false)`: something (a link too) is at that name. The folder must
/// be there. When `src` fails part way, nothing is there.
pub fn place_new_file(root: &Path, rel: &Path, src: &mut dyn io::Read) -> io::Result<bool> {
    check_rel(rel)?;
    match imp::place_new(root, rel, src) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

fn zero(f: &mut File, len: usize) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&vec![0u8; len])?;
    f.sync_all()
}

#[cfg(test)]
thread_local! {
    static FAIL_STAGED_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Makes every staged write on this test thread fail after `n` bytes,
/// until it is dropped (also when the test panics).
#[cfg(test)]
pub(crate) struct FailStagedWrite;

#[cfg(test)]
impl FailStagedWrite {
    pub(crate) fn after(n: usize) -> FailStagedWrite {
        FAIL_STAGED_AFTER.with(|c| c.set(Some(n)));
        FailStagedWrite
    }
}

#[cfg(test)]
impl Drop for FailStagedWrite {
    fn drop(&mut self) {
        FAIL_STAGED_AFTER.with(|c| c.set(None));
    }
}

/// The write of a replace's new bytes: the one place a test can make it
/// fail part way ([`FailStagedWrite`]).
fn write_staged(f: &mut File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if let Some(n) = FAIL_STAGED_AFTER.with(|c| c.get()) {
        f.write_all(&bytes[..n.min(bytes.len())])?;
        return Err(io::Error::other("a staged write failed part way (test)"));
    }
    f.write_all(bytes)
}

/// The replace for a platform with no `renameat` (Windows), by path below
/// a folder `open_dirs` checked; built in tests on every platform. The new
/// bytes go to a temp file beside the target (`create_new`, never through a
/// link), synced and closed, then renamed over the target (Windows:
/// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, which replaces a link
/// itself, never what it points to). An existing target must be a regular
/// file with one name, not a link. The temp is removed when anything fails,
/// so the old file stays whole.
#[cfg(any(windows, test))]
mod by_path {
    use std::ffi::OsStr;
    use std::fs::{Metadata, OpenOptions};
    use std::io;
    use std::path::Path;

    /// A symlink; on Windows Rust counts a junction too.
    fn is_link(m: &Metadata) -> bool {
        m.file_type().is_symlink()
    }

    /// Opening that never goes through a link.
    fn no_follow() -> OpenOptions {
        let mut o = OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        o
    }

    /// The new bytes' file: made here, owner-only before it holds anything
    /// when `new` asks for it.
    pub(super) fn open_temp(tmp: &Path, new: super::NewFile) -> io::Result<std::fs::File> {
        let mut o = no_follow();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        #[cfg(windows)]
        if new != super::NewFile::Shared {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, WRITE_DAC};
            // Shared with nobody while it is open: no handle from before its
            // permissions are set can read what is written.
            let f = o.access_mode(FILE_GENERIC_WRITE | WRITE_DAC).share_mode(0).open(tmp)?;
            k2_winsec::set_owner_only_handle(&f)?;
            return Ok(f);
        }
        let _ = new;
        o.open(tmp)
    }

    /// A new file `name` in `dir` with what `src` gives, or
    /// `AlreadyExists`: a second name for the finished temp, which then goes.
    #[cfg(windows)]
    pub(super) fn place_new(dir: &Path, name: &OsStr, src: &mut dyn io::Read) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{}.{}.{n}.new", super::short_name(name), std::process::id()));
        let mut t = open_temp(&tmp, super::NewFile::Shared)?;
        let done = io::copy(src, &mut t).and_then(|_| t.sync_all());
        drop(t);
        let done = done.and_then(|()| std::fs::hard_link(&tmp, dir.join(name)));
        let _ = std::fs::remove_file(&tmp);
        done
    }

    pub(super) fn replace(dir: &Path, name: &OsStr, rel: &Path, bytes: &[u8], new: super::NewFile) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let target = dir.join(name);
        let perms = match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
            Ok(m) if is_link(&m) => return Err(super::linked(rel)),
            Ok(_) => {
                let old = no_follow().read(true).open(&target)?;
                if is_link(&old.metadata()?) {
                    return Err(super::linked(rel));
                }
                super::check_opened(&old, rel)?;
                Some(old.metadata()?.permissions())
            }
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{}.{}.{n}.tmp", super::short_name(name), std::process::id()));
        let done = (|| {
            let mut t = open_temp(&tmp, new)?;
            super::write_staged(&mut t, bytes)?;
            #[cfg(unix)]
            t.set_permissions(new.permissions(perms))?;
            #[cfg(not(unix))]
            if let Some(p) = perms {
                t.set_permissions(p)?;
            }
            t.sync_all()?;
            drop(t);
            std::fs::rename(&tmp, &target)
        })();
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }
}

/// At most 64 bytes of `name`, cut where a letter ends: a temp file beside
/// it has a name that fits, however long its own is.
fn short_name(name: &std::ffi::OsStr) -> String {
    let full = name.to_string_lossy();
    let mut end = full.len().min(64);
    while !full.is_char_boundary(end) {
        end -= 1;
    }
    full[..end].to_string()
}

fn set_mode(f: &File, mode: Option<u32>) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(m))?;
    }
    #[cfg(not(unix))]
    let _ = (f, mode);
    Ok(())
}

/// An opened existing file must be a regular file with one name.
fn check_opened(f: &File, rel: &Path) -> io::Result<()> {
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(io::Error::other(format!("{}: not a regular file", rel.display())));
    }
    if crate::private_fs::link_count(f)? > 1 {
        return Err(io::Error::other(format!(
            "{}: {}",
            rel.display(),
            crate::workspace::own_file::SECOND_NAME
        )));
    }
    Ok(())
}

#[cfg(unix)]
mod imp {
    use super::{check_opened, linked};
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    fn cname(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds NUL"))
    }

    fn open_dir_at(dir: &OwnedFd, name: &CString) -> io::Result<OwnedFd> {
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd to us.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn is_link_refusal(e: &io::Error) -> bool {
        matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR))
    }

    /// Open `root` (followed: the caller trusts it), then the first `n`
    /// parts of `rel` as folders, making missing ones when `make`.
    pub(super) fn open_dirs(root: &Path, rel: &Path, n: usize, make: bool) -> io::Result<OwnedFd> {
        let root_dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(root)?;
        let mut cur: OwnedFd = root_dir.into();
        for part in rel.components().take(n) {
            let name = cname(part.as_os_str())?;
            cur = match open_dir_at(&cur, &name) {
                Ok(fd) => fd,
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) && !make => return Err(e),
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
                    // SAFETY: a live fd we own and a NUL-terminated name.
                    let r = unsafe { libc::mkdirat(cur.as_raw_fd(), name.as_ptr(), 0o777 as libc::mode_t) };
                    if r != 0 {
                        let e = io::Error::last_os_error();
                        if e.raw_os_error() != Some(libc::EEXIST) {
                            return Err(e);
                        }
                    }
                    open_dir_at(&cur, &name).map_err(|e| if is_link_refusal(&e) { linked(rel) } else { e })?
                }
                Err(e) if is_link_refusal(&e) => return Err(linked(rel)),
                Err(e) => return Err(e),
            };
        }
        Ok(cur)
    }

    /// `from` gets the name `to` in the same opened folder, only when
    /// nothing has it: the exclusive rename, or a second name and an unlink
    /// where the file system has none.
    fn rename_new(dir: &OwnedFd, from: &CString, to: &CString) -> io::Result<()> {
        let fd = dir.as_raw_fd();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            #[cfg(target_os = "linux")]
            // SAFETY: a live fd we own and NUL-terminated names.
            let rc = unsafe { libc::syscall(libc::SYS_renameat2, fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE) as libc::c_int };
            #[cfg(target_os = "macos")]
            // SAFETY: as above.
            let rc = unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL) };
            if rc == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if !matches!(e.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP)) {
                return Err(e);
            }
        }
        // SAFETY: a live fd we own and NUL-terminated names.
        if unsafe { libc::linkat(fd, from.as_ptr(), fd, to.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above.
        if unsafe { libc::unlinkat(fd, from.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn place_new(root: &Path, rel: &Path, src: &mut dyn io::Read) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = open_dirs(root, rel, rel.components().count() - 1, false)?;
        let last = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        let name = cname(last)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = cname(OsStr::new(&format!(".k2-new.{}.{n}.tmp", std::process::id())))?;
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), tmp.as_ptr(), flags, 0o666 as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd to us.
        let mut t = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let done = io::copy(src, &mut t).and_then(|_| t.sync_all()).and_then(|()| rename_new(&dir, &tmp, &name));
        if done.is_err() {
            // SAFETY: a live fd we own and a NUL-terminated name.
            unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        }
        done
    }

    /// A temp file beside the target (`O_EXCL`, a name no one else uses),
    /// then `renameat` over it in the same opened folder: no path is looked
    /// up again and no link followed. An existing target is opened
    /// `O_NOFOLLOW` first and must pass [`check_opened`]; its mode carries
    /// over. The temp is removed when anything fails.
    pub(super) fn replace_file(root: &Path, rel: &Path, bytes: &[u8], new: super::NewFile) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = open_dirs(root, rel, rel.components().count() - 1, true)?;
        let last = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        let name = cname(last)?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        let mode = if fd < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::ENOENT) => None,
                _ if is_link_refusal(&e) => return Err(linked(rel)),
                _ => return Err(e),
            }
        } else {
            // SAFETY: openat just returned this fd to us.
            let old = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            check_opened(&old, rel)?;
            Some(old.metadata()?.permissions())
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{}.{}.{n}.tmp", super::short_name(last), std::process::id());
        let tmp = cname(OsStr::new(&tmp_name))?;
        let tflags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // Private while it is written; the mode it keeps is set on the
        // handle before the rename.
        // SAFETY: a live fd we own and a NUL-terminated name.
        let tfd = unsafe { libc::openat(dir.as_raw_fd(), tmp.as_ptr(), tflags, 0o600 as libc::c_uint) };
        if tfd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd to us.
        let mut t = File::from(unsafe { OwnedFd::from_raw_fd(tfd) });
        let done = (|| {
            super::write_staged(&mut t, bytes)?;
            t.set_permissions(new.permissions(mode))?;
            t.sync_all()?;
            // SAFETY: live fds we own and NUL-terminated names.
            if unsafe { libc::renameat(dir.as_raw_fd(), tmp.as_ptr(), dir.as_raw_fd(), name.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if done.is_err() {
            // SAFETY: a live fd we own and a NUL-terminated name.
            unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        }
        done
    }

    pub(super) fn remove_file(root: &Path, rel: &Path) -> io::Result<bool> {
        let dir = match open_dirs(root, rel, rel.components().count() - 1, false) {
            Ok(d) => d,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(false),
            Err(e) => return Err(e),
        };
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        // SAFETY: a live fd we own and a NUL-terminated name.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } == 0 {
            return Ok(true);
        }
        match io::Error::last_os_error() {
            e if e.raw_os_error() == Some(libc::ENOENT) => Ok(false),
            e => Err(e),
        }
    }

    /// A file open to be wiped, and the open folder it is in.
    pub(super) struct ToWipe {
        pub(super) file: File,
        dir: OwnedFd,
        name: CString,
    }

    pub(super) fn open_to_wipe(root: &Path, rel: &Path) -> io::Result<ToWipe> {
        let dir = open_dirs(root, rel, rel.components().count() - 1, false)?;
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        let flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return Err(if is_link_refusal(&e) { linked(rel) } else { e });
        }
        // SAFETY: openat just returned this fd to us.
        let file = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok(ToWipe { file, dir, name })
    }

    impl ToWipe {
        /// Take the name out of its folder, if it still is the open file's.
        pub(super) fn unlink(&self, rel: &Path) -> io::Result<()> {
            use std::os::unix::fs::MetadataExt;
            let m = self.file.metadata()?;
            // SAFETY: a zeroed stat is a valid out-buffer, the fd is ours and
            // the name NUL-terminated.
            let there = unsafe {
                let mut st: libc::stat = std::mem::zeroed();
                if libc::fstatat(self.dir.as_raw_fd(), self.name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) != 0 {
                    return Err(io::Error::last_os_error());
                }
                (st.st_dev as u64, st.st_ino as u64)
            };
            if there != (m.dev(), m.ino()) {
                return Err(io::Error::other(format!("{}: another file is at that name now", rel.display())));
            }
            // SAFETY: a live fd we own and a NUL-terminated name.
            if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
    }

    /// Open the file at `<root>/<rel>` to read, never through a link and
    /// making no folder: `Ok(None)` when it (or a folder above it) isn't there.
    pub(super) fn open_read(root: &Path, rel: &Path) -> io::Result<Option<File>> {
        let dir = match open_dirs(root, rel, rel.components().count() - 1, false) {
            Ok(d) => d,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
            Err(e) => return Err(e),
        };
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENOENT) => Ok(None),
                _ if is_link_refusal(&e) => Err(linked(rel)),
                _ => Err(e),
            };
        }
        // SAFETY: openat just returned this fd to us.
        Ok(Some(File::from(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    /// Open the file at `<root>/<rel>` for writing, never through a link.
    /// `create_new`: `Ok(None)` when anything is already there.
    pub(super) fn open_file(root: &Path, rel: &Path, create_new: bool) -> io::Result<Option<File>> {
        let n = rel.components().count();
        let dir = open_dirs(root, rel, n - 1, true)?;
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        let mut flags = libc::O_WRONLY | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        if create_new {
            flags |= libc::O_EXCL;
        }
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o666 as libc::c_uint) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            if create_new && e.raw_os_error() == Some(libc::EEXIST) {
                return Ok(None);
            }
            if is_link_refusal(&e) {
                return Err(linked(rel));
            }
            return Err(e);
        }
        // SAFETY: openat just returned this fd to us.
        let f = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        check_opened(&f, rel)?;
        Ok(Some(f))
    }
}

#[cfg(windows)]
mod imp {
    use super::{check_opened, linked};
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    fn is_link(m: &std::fs::Metadata) -> bool {
        m.file_type().is_symlink()
    }

    pub(super) fn open_dirs(root: &Path, rel: &Path, n: usize, make: bool) -> io::Result<PathBuf> {
        if !std::fs::metadata(root)?.is_dir() {
            return Err(io::Error::other(format!("{}: not a folder", root.display())));
        }
        let mut cur = root.to_path_buf();
        for part in rel.components().take(n) {
            cur.push(part);
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if is_link(&m) || !m.is_dir() => return Err(linked(rel)),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && !make => return Err(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => match std::fs::create_dir(&cur) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        let m = std::fs::symlink_metadata(&cur)?;
                        if is_link(&m) || !m.is_dir() {
                            return Err(linked(rel));
                        }
                    }
                    Err(e) => return Err(e),
                },
                Err(e) => return Err(e),
            }
        }
        Ok(cur)
    }

    /// No `renameat` on Windows: the staged replace by path
    /// ([`super::by_path`]) in the folder `open_dirs` checked.
    pub(super) fn replace_file(root: &Path, rel: &Path, bytes: &[u8], new: super::NewFile) -> io::Result<()> {
        let dir = open_dirs(root, rel, rel.components().count() - 1, true)?;
        let name = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        super::by_path::replace(&dir, name, rel, bytes, new)
    }

    pub(super) fn place_new(root: &Path, rel: &Path, src: &mut dyn io::Read) -> io::Result<()> {
        let dir = open_dirs(root, rel, rel.components().count() - 1, false)?;
        let name = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        super::by_path::place_new(&dir, name, src)
    }

    /// Where Windows says an open file or folder is.
    fn final_path(f: &File) -> io::Result<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
        let mut buf = vec![0u16; 1024];
        loop {
            // SAFETY: a live handle and a buffer of the length given.
            let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
            if n == 0 {
                return Err(io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    /// Open the name `<root>/<rel>` itself (a link as a link) with `access`,
    /// and check from the handle that it is below `root`.
    fn open_name(root: &Path, rel: &Path, access: u32) -> io::Result<File> {
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
        let dir = open_dirs(root, rel, rel.components().count() - 1, false)?;
        let path = dir.join(rel.components().next_back().expect("check_rel: at least one part"));
        let flags = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS;
        let f = std::fs::OpenOptions::new().access_mode(access).custom_flags(flags).open(&path)?;
        let top = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(root)?;
        if !final_path(&f)?.starts_with(final_path(&top)?) {
            return Err(linked(rel));
        }
        Ok(f)
    }

    /// Delete the open file's name when its last handle closes.
    fn delete_on_close(f: &File) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO};
        // SAFETY: a zeroed info is valid; the handle is live and the size its own.
        unsafe {
            let mut info: FILE_DISPOSITION_INFO = std::mem::zeroed();
            info.DeleteFile = true as _;
            let size = std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32;
            if SetFileInformationByHandle(f.as_raw_handle(), FileDispositionInfo, &info as *const _ as *const std::ffi::c_void, size) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(super) fn remove_file(root: &Path, rel: &Path) -> io::Result<bool> {
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_READ_ATTRIBUTES};
        let f = match open_name(root, rel, DELETE | FILE_READ_ATTRIBUTES) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let m = f.metadata()?;
        if m.is_dir() && !is_link(&m) {
            return Err(io::Error::other(format!("{}: it is a folder", rel.display())));
        }
        delete_on_close(&f).map(|_| true)
    }

    /// A file open to be wiped; its name goes through the same handle.
    pub(super) struct ToWipe {
        pub(super) file: File,
    }

    pub(super) fn open_to_wipe(root: &Path, rel: &Path) -> io::Result<ToWipe> {
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ, FILE_GENERIC_WRITE};
        let file = open_name(root, rel, DELETE | FILE_GENERIC_READ | FILE_GENERIC_WRITE)?;
        if is_link(&file.metadata()?) {
            return Err(linked(rel));
        }
        Ok(ToWipe { file })
    }

    impl ToWipe {
        pub(super) fn unlink(&self, _rel: &Path) -> io::Result<()> {
            delete_on_close(&self.file)
        }
    }

    /// Open the file at `<root>/<rel>` to read, never through a link and
    /// making no folder: `Ok(None)` when it (or a folder above it) isn't there.
    pub(super) fn open_read(root: &Path, rel: &Path) -> io::Result<Option<File>> {
        let dir = match open_dirs(root, rel, rel.components().count() - 1, false) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let path = dir.join(rel.components().next_back().expect("check_rel: at least one part"));
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if is_link(&m) => return Err(linked(rel)),
            Ok(_) => {}
        }
        let f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path)?;
        if is_link(&f.metadata()?) {
            return Err(linked(rel));
        }
        Ok(Some(f))
    }

    pub(super) fn open_file(root: &Path, rel: &Path, create_new: bool) -> io::Result<Option<File>> {
        let n = rel.components().count();
        let dir = open_dirs(root, rel, n - 1, true)?;
        let path = dir.join(rel.components().next_back().expect("check_rel: at least one part"));
        match std::fs::symlink_metadata(&path) {
            Ok(_) if create_new => return Ok(None),
            Ok(m) if is_link(&m) => return Err(linked(rel)),
            _ => {}
        }
        let mut o = std::fs::OpenOptions::new();
        o.write(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if create_new {
            o.create_new(true);
        } else {
            o.create(true);
        }
        let f = match o.open(&path) {
            Ok(f) => f,
            Err(e) if create_new && e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(e) => return Err(e),
        };
        let m = f.metadata()?;
        if is_link(&m) {
            return Err(linked(rel));
        }
        check_opened(&f, rel)?;
        Ok(Some(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(label: &str) -> std::path::PathBuf {
        let p = crate::test_env::unique_temp_path(label);
        fs::create_dir_all(&p).expect("mkdir temp");
        p
    }

    #[test]
    fn writes_nested_files_and_replaces_them() {
        let root = temp("confined-write");
        write_file(&root, Path::new("a/b/c.txt"), b"one", None).expect("first write");
        write_file(&root, Path::new("a/b/c.txt"), b"2", None).expect("replace");
        assert_eq!(fs::read(root.join("a/b/c.txt")).expect("read"), b"2");
        assert!(!write_new_file(&root, Path::new("a/b/c.txt"), b"x").expect("new over existing"));
        assert!(write_new_file(&root, Path::new("a/d.txt"), b"x").expect("new"));
        create_dir_all(&root, Path::new("e/f")).expect("mkdirs");
        assert!(root.join("e/f").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_names_that_are_not_plain() {
        let root = temp("confined-names");
        for rel in ["", "../x", "a/../x", "/x", "./x"] {
            let e = write_file(&root, Path::new(rel), b"x", None).expect_err(rel);
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{rel}: {e}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn never_writes_through_a_link_or_a_second_name() {
        let root = temp("confined-links");
        let outside = temp("confined-links-outside");
        std::os::unix::fs::symlink(&outside, root.join("dir-link")).expect("dir link");
        let e = write_file(&root, Path::new("dir-link/x.txt"), b"x", None).expect_err("folder link");
        assert!(e.to_string().contains("not followed"), "{e}");
        let e = create_dir_all(&root, Path::new("dir-link/sub")).expect_err("folder link mkdir");
        assert!(e.to_string().contains("not followed"), "{e}");

        fs::write(outside.join("target.txt"), b"keep").expect("target");
        std::os::unix::fs::symlink(outside.join("target.txt"), root.join("file-link")).expect("file link");
        let e = write_file(&root, Path::new("file-link"), b"x", None).expect_err("file link");
        assert!(e.to_string().contains("not followed"), "{e}");
        assert!(!write_new_file(&root, Path::new("file-link"), b"x").expect("new over a link"));

        fs::hard_link(outside.join("target.txt"), root.join("second-name")).expect("hard link");
        let e = write_file(&root, Path::new("second-name"), b"x", None).expect_err("hard link");
        assert!(e.to_string().contains(crate::workspace::own_file::SECOND_NAME), "{e}");

        assert_eq!(fs::read(outside.join("target.txt")).expect("read"), b"keep");
        assert!(!outside.join("x.txt").exists() && !outside.join("sub").exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    /// A replace whose write fails part way (a full disk) leaves the old
    /// file whole and no temp file, on the path Windows runs and on this
    /// platform's; a retry then writes the new bytes.
    #[test]
    fn a_replace_that_fails_part_way_leaves_the_old_file_whole_and_no_temp() {
        let root = temp("confined-stage-fail");
        fs::create_dir_all(root.join("w")).expect("mkdir");
        let old: &[u8] = b"# mine\n- my own line\n";
        let new: &[u8] = b"# mine\n- my own line\n- [[Backups]]\n";
        let rel = Path::new("w/_Index.md");
        let names = || -> Vec<String> {
            fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect()
        };
        for platform in [false, true] {
            fs::write(root.join(rel), old).expect("old");
            {
                let _fail = FailStagedWrite::after(4);
                let r = if platform {
                    replace_file(&root, rel, new)
                } else {
                    by_path::replace(&root.join("w"), std::ffi::OsStr::new("_Index.md"), rel, new, NewFile::Shared)
                };
                assert!(r.is_err(), "platform {platform}: the write was made to fail");
            }
            assert_eq!(fs::read(root.join(rel)).expect("read"), old, "platform {platform}: the old file was cut");
            assert_eq!(names(), vec!["_Index.md".to_string()], "platform {platform}: a temp file was left");
            if platform {
                replace_file(&root, rel, new).expect("retry");
            } else {
                by_path::replace(&root.join("w"), std::ffi::OsStr::new("_Index.md"), rel, new, NewFile::Shared).expect("retry");
            }
            assert_eq!(fs::read(root.join(rel)).expect("read"), new);
            assert_eq!(names(), vec!["_Index.md".to_string()]);
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// The replace swaps in a whole new file (a new inode, so no reader
    /// sees the old one cut short) and leaves no temp file; it makes a
    /// missing file, and refuses a target that is a link or has a second
    /// name, changing nothing.
    #[cfg(unix)]
    #[test]
    fn replace_is_atomic_leaves_no_temp_and_refuses_links() {
        use std::os::unix::fs::MetadataExt;
        let root = temp("confined-replace");
        let rel = Path::new("w/_Index.md");
        replace_file(&root, rel, b"first").expect("make");
        let before = fs::metadata(root.join(rel)).expect("meta").ino();
        replace_file(&root, rel, b"second").expect("replace");
        assert_eq!(fs::read(root.join(rel)).expect("read"), b"second");
        assert_ne!(fs::metadata(root.join(rel)).expect("meta").ino(), before, "replaced in place, not swapped in");
        let names: Vec<String> = fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["_Index.md".to_string()], "a temp file was left");

        let outside = temp("confined-replace-outside");
        fs::write(outside.join("t.md"), b"keep").expect("target");
        std::os::unix::fs::symlink(outside.join("t.md"), root.join("w/link.md")).expect("link");
        let e = replace_file(&root, Path::new("w/link.md"), b"x").expect_err("a link");
        assert!(e.to_string().contains("not followed"), "{e}");
        assert!(fs::symlink_metadata(root.join("w/link.md")).expect("meta").file_type().is_symlink());
        fs::hard_link(outside.join("t.md"), root.join("w/second.md")).expect("hard link");
        let e = replace_file(&root, Path::new("w/second.md"), b"x").expect_err("a second name");
        assert!(e.to_string().contains(crate::workspace::own_file::SECOND_NAME), "{e}");
        assert_eq!(fs::read(outside.join("t.md")).expect("read"), b"keep");
        let names: Vec<String> = fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 3, "a temp file was left: {names:?}");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    /// Private bytes are only ever in an owner-only file, on the path
    /// Windows runs and on this platform's: a new one is 0600, an old one
    /// keeps its mode or not as asked, and a link or a second name is
    /// refused.
    #[cfg(unix)]
    #[test]
    fn private_bytes_are_swapped_in_owner_only() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = temp("confined-private");
        let outside = temp("confined-private-outside");
        fs::write(outside.join("t"), b"keep").expect("target");
        let mode = |n: &str| fs::metadata(root.join(n)).expect("there").permissions().mode() & 0o777;
        for platform in [false, true] {
            let put = |n: &str, b: &[u8], new: NewFile| {
                if platform {
                    write_private_file(&root, Path::new(n), b, new)
                } else {
                    by_path::replace(&root, std::ffi::OsStr::new(n), Path::new(n), b, new)
                }
            };
            let name = format!("new-{platform}");
            put(&name, b"one", NewFile::PrivateKeepMode).expect("new");
            assert_eq!(mode(&name), 0o600);
            fs::set_permissions(root.join(&name), fs::Permissions::from_mode(0o640)).expect("chmod");
            put(&name, b"2", NewFile::PrivateKeepMode).expect("again");
            assert_eq!((fs::read(root.join(&name)).expect("read"), mode(&name)), (b"2".to_vec(), 0o640));
            put(&name, b"3", NewFile::Private).expect("private");
            assert_eq!(mode(&name), 0o600);
            let (link, second) = (format!("link-{platform}"), format!("second-{platform}"));
            symlink(outside.join("t"), root.join(&link)).expect("link");
            fs::hard_link(outside.join("t"), root.join(&second)).expect("second name");
            assert!(put(&link, b"x", NewFile::Private).is_err() && put(&second, b"x", NewFile::Private).is_err());
            fs::remove_file(root.join(&second)).expect("the second name");
        }
        assert_eq!(fs::read(outside.join("t")).expect("read"), b"keep");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    /// A name is removed from its own folder: a link as a link, nothing
    /// through a linked folder, nothing missing is an error.
    #[cfg(unix)]
    #[test]
    fn a_removed_name_is_only_ever_its_own() {
        use std::os::unix::fs::symlink;
        let root = temp("confined-remove");
        let outside = temp("confined-remove-outside");
        fs::write(outside.join("t"), b"keep").expect("target");
        fs::create_dir_all(root.join("d")).expect("mkdir");
        fs::write(root.join("d/f"), b"mine").expect("file");
        symlink(outside.join("t"), root.join("d/link")).expect("link");
        symlink(&outside, root.join("away")).expect("folder link");
        assert!(remove_file(&root, Path::new("d/f")).expect("a file"));
        assert!(remove_file(&root, Path::new("d/link")).expect("a link"));
        assert!(!remove_file(&root, Path::new("d/f")).expect("nothing there"));
        assert!(!remove_file(&root, Path::new("none/f")).expect("no folder"));
        assert!(remove_file(&root, Path::new("away/t")).is_err());
        assert!(remove_file(&root, Path::new("d")).is_err(), "a folder");
        assert_eq!(fs::read_dir(root.join("d")).expect("ls").count(), 0);
        assert_eq!(fs::read(outside.join("t")).expect("read"), b"keep");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    /// A name as long as a folder takes is written like any other.
    #[test]
    fn a_long_name_is_replaced_too() {
        let root = temp("confined-long");
        let name = format!("{}é.txt", "n".repeat(240));
        for bytes in [&b"one"[..], b"two"] {
            replace_file(&root, Path::new(&name), bytes).expect("written");
            assert_eq!(fs::read(root.join(&name)).expect("read"), bytes);
        }
        assert_eq!(fs::read_dir(&root).expect("list").count(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// The staged file is open to nobody else while it is written.
    #[cfg(windows)]
    #[test]
    fn a_private_file_is_shared_with_nobody_while_it_is_written() {
        let root = temp("confined-share");
        let tmp = root.join("staged");
        let held = by_path::open_temp(&tmp, NewFile::Private).expect("made");
        assert!(File::open(&tmp).is_err(), "another handle");
        drop(held);
        File::open(&tmp).expect("once it is closed");
        let _ = fs::remove_dir_all(&root);
    }

    /// A new file is put in its folder in one step: never over a name that
    /// is there, never through a link on the way, and with nothing left
    /// beside it.
    #[test]
    fn a_placed_file_is_new_and_in_its_own_folder() {
        let root = temp("confined-place");
        fs::create_dir_all(root.join("d")).expect("folder");
        let from = temp("confined-place-from").join("out");
        fs::write(&from, b"new").expect("source");
        let put = |rel: &str| place_new_file(&root, Path::new(rel), &mut File::open(&from).expect("open"));
        assert!(put("d/a").expect("placed"));
        assert_eq!(fs::read(root.join("d/a")).expect("read"), b"new");
        fs::write(root.join("d/b"), b"old").expect("taken");
        assert!(!put("d/b").expect("taken"), "a name that is there");
        assert_eq!(fs::read(root.join("d/b")).expect("read"), b"old");
        assert!(put("missing/a").is_err(), "no folder is made");
        #[cfg(unix)]
        {
            let outside = temp("confined-place-outside");
            std::os::unix::fs::symlink(&outside, root.join("away")).expect("folder link");
            std::os::unix::fs::symlink(outside.join("t"), root.join("d/dangling")).expect("link");
            assert!(put("away/a").is_err());
            assert!(!put("d/dangling").expect("taken"), "a link is a name that is there");
            assert_eq!(fs::read_dir(&outside).expect("list").count(), 0);
            let _ = fs::remove_dir_all(&outside);
        }
        let mut names: Vec<String> = fs::read_dir(root.join("d")).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        names.retain(|n| n != "dangling");
        names.sort();
        assert_eq!(names, ["a", "b"], "nothing left beside them");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(from.parent().expect("folder"));
    }

    /// A wiped file is gone and its bytes are zeros; one that isn't what was
    /// read, is a link or has a second name stays whole.
    #[cfg(unix)]
    #[test]
    fn a_wiped_file_is_the_one_that_was_read() {
        use std::os::unix::fs::symlink;
        let root = temp("confined-wipe");
        let outside = temp("confined-wipe-outside");
        fs::write(outside.join("t"), b"value").expect("target");
        let f = root.join("f");
        fs::write(&f, b"value").expect("file");
        let mut held = File::open(&f).expect("hold it open");
        assert_eq!(wipe_file(&root, Path::new("f"), b"value").expect("wipe"), Wiped::Gone);
        assert!(!f.exists());
        let mut left = Vec::new();
        io::Read::read_to_end(&mut held, &mut left).expect("read what is left");
        assert_eq!(left, [0u8; 5], "zeros over the value");

        fs::write(&f, b"value and more").expect("changed");
        assert_eq!(wipe_file(&root, Path::new("f"), b"value").expect("looked at"), Wiped::Changed);
        assert_eq!(fs::read(&f).expect("whole"), b"value and more");
        symlink(outside.join("t"), root.join("link")).expect("link");
        symlink(&outside, root.join("away")).expect("folder link");
        fs::hard_link(outside.join("t"), root.join("second")).expect("second name");
        for n in ["link", "away/t", "second", "none"] {
            assert!(wipe_file(&root, Path::new(n), b"value").is_err(), "{n}");
        }
        assert_eq!(fs::read(outside.join("t")).expect("read"), b"value");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
