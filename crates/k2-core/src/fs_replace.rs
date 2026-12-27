//! A plain write of a whole file (`fs/write-file`: an editor's save), so that
//! nobody reads half of it: the new bytes go to a temp file beside the file,
//! which then takes its place in one step. A live document reads its file
//! while people save it; a file emptied first and filled after looked to it
//! like everything had been deleted.
//!
//! The file stays the same file to everyone else: its mode, owner, extended
//! attributes and access list go along, a link's target is written and never
//! the link. Where a new file in its place would be wrong or isn't possible
//! (other hard links to it, not a regular file, an owner or attributes that
//! can't be given, a folder nothing may be made in), it is written in place,
//! as every write was before.

use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

/// How many names a temp file tries when one is taken.
const NAMES: usize = 8;

/// A new temp file for `path`: `.<name>.~mp<pid>-w<random>.tmp` beside it,
/// the live documents' own form, which their watcher and the file list's pass
/// over. With `private` only this user can open it, from its first moment.
fn make_temp(path: &Path, private: bool) -> io::Result<(Temp, File)> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or(ErrorKind::InvalidInput)?;
    let mut how = File::options();
    how.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut taken = io::Error::from(ErrorKind::AlreadyExists);
    for _ in 0..NAMES {
        let temp = path.with_file_name(format!(".{name}.~mp{}-w{}.tmp", std::process::id(), uuid::Uuid::new_v4().simple()));
        #[cfg(test)]
        let temp = tests::hook::name(temp);
        match how.open(&temp) {
            Ok(f) => return Ok((Temp(temp), f)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => taken = e,
            Err(e) => return Err(e),
        }
    }
    Err(taken)
}

/// The steps a save beside the file can fail at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Make,
    Same,
    Place,
}

/// `r`, or what a test says happens at `step` (with the temp file, once there
/// is one).
fn at<T>(step: Step, temp: &Path, r: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    #[cfg(test)]
    tests::hook::at(step, temp)?;
    #[cfg(not(test))]
    let _ = (step, temp);
    r()
}

/// Every way back to writing in place: it empties the file first, so never
/// for want of room.
fn in_place_after(e: io::Error) -> io::Result<Beside> {
    if is_full(&e) {
        return Err(e);
    }
    Ok(Beside::InPlace)
}

/// Whether the disk had no room: then nothing may empty the file either.
fn is_full(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// Write `content` as the whole file at `path`. `still` is asked last,
/// when only the last step is left: `false` stops there with nothing changed
/// (`Ok(false)`). An error leaves the file as it was, unless it had to be
/// written in place; no temp file stays.
pub fn replace(path: &Path, content: &[u8], still: &mut dyn FnMut() -> bool) -> io::Result<bool> {
    match beside(path, content, still)? {
        Beside::Done(wrote) => Ok(wrote),
        Beside::InPlace => {
            if !still() {
                return Ok(false);
            }
            fs::write(path, content).map(|()| true)
        }
    }
}

enum Beside {
    /// Settled: written, or stopped by `still`.
    Done(bool),
    /// This file has to be written in place; it is as it was.
    InPlace,
}

/// Removes the temp file unless it took the file's place.
struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn beside(path: &Path, content: &[u8], still: &mut dyn FnMut() -> bool) -> io::Result<Beside> {
    let old = match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() || other_links(&m) => return Ok(Beside::InPlace),
        // Its own permission to be written counts, not only its folder's.
        // (Read too, for its attributes, where it may be read.)
        Ok(m) => Some((File::options().read(true).write(true).open(path).or_else(|_| File::options().write(true).open(path))?, m)),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return in_place_after(e),
    };
    // Private until it has the file's own mode: whoever opens it before that
    // would read the content through it later.
    let (temp, mut new) = match at(Step::Make, path, || make_temp(path, old.is_some())) {
        Ok(made) => made,
        Err(e) => return in_place_after(e),
    };
    if let Some((was, meta)) = &old {
        if let Err(e) = at(Step::Same, &temp.0, || same_file_to_others(was, meta, &new)) {
            return in_place_after(e);
        }
    }
    new.write_all(content)?;
    new.sync_all()?;
    drop((new, old));
    if !still() {
        return Ok(Beside::Done(false));
    }
    match at(Step::Place, &temp.0, || fs::rename(&temp.0, path)) {
        Ok(()) => {
            std::mem::forget(temp);
            Ok(Beside::Done(true))
        }
        // A mount point, or (Windows) a program that has it open.
        Err(e) => in_place_after(e),
    }
}

#[cfg(unix)]
fn other_links(m: &Metadata) -> bool {
    std::os::unix::fs::MetadataExt::nlink(m) > 1
}
#[cfg(not(unix))]
fn other_links(_: &Metadata) -> bool {
    false
}

/// Give `new` the owner, attributes, access list and mode of the file `was`.
/// An error: it can't be made the same.
#[cfg(unix)]
fn same_file_to_others(was: &File, meta: &Metadata, new: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let made = new.metadata()?;
    if (made.uid(), made.gid()) != (meta.uid(), meta.gid()) {
        std::os::unix::fs::fchown(new, Some(meta.uid()), Some(meta.gid()))?;
    }
    copy_attributes(was, new)?;
    // Last: a new owner takes the set-id bits off.
    new.set_permissions(meta.permissions())
}
#[cfg(not(unix))]
fn same_file_to_others(_: &File, meta: &Metadata, new: &File) -> io::Result<()> {
    new.set_permissions(meta.permissions())
}

#[cfg(target_os = "macos")]
fn copy_attributes(was: &File, new: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: two open files, no state.
    let r = unsafe { libc::fcopyfile(was.as_raw_fd(), new.as_raw_fd(), std::ptr::null_mut(), libc::COPYFILE_ACL | libc::COPYFILE_XATTR) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Linux: every extended attribute the file lists, the access list among
/// them.
#[cfg(target_os = "linux")]
fn copy_attributes(was: &File, new: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let sized = |call: &dyn Fn(*mut libc::c_void, usize) -> isize| -> io::Result<Vec<u8>> {
        let n = call(std::ptr::null_mut(), 0);
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; n as usize];
        let n = call(buf.as_mut_ptr().cast(), buf.len());
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        buf.truncate(n as usize);
        Ok(buf)
    };
    let (from, to) = (was.as_raw_fd(), new.as_raw_fd());
    // SAFETY: open files, and buffers of the length given with them.
    let names = match sized(&|b, n| unsafe { libc::flistxattr(from, b.cast(), n) }) {
        Ok(n) => n,
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => return Ok(()),
        Err(e) => return Err(e),
    };
    for name in names.split_inclusive(|b| *b == 0) {
        let name = std::ffi::CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
        // The system's own label; a new file gets its own.
        if name.to_bytes() == b"security.selinux" {
            continue;
        }
        let value = sized(&|b, n| unsafe { libc::fgetxattr(from, name.as_ptr(), b, n) })?;
        if unsafe { libc::fsetxattr(to, name.as_ptr(), value.as_ptr().cast(), value.len(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn copy_attributes(_: &File, _: &File) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "fs_replace_tests.rs"]
mod tests;
