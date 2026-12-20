//! Test builds only: a store file read or copied by its path, which a test may do only while no
//! store holds it open.
//!
//! The store library locks the store file for as long as a store holds it (`file.rs`). On Windows
//! that lock is mandatory on every byte, so a read through another open of the path fails
//! (`os error 33`); on Linux and macOS it is advisory, and the same read goes through. A row that
//! copies or reads an open store file by its path is green here and red on Windows. So every row
//! reads a store file by its path through [`read_closed`] or [`copy_closed`], which ask for the
//! library's lock first and stop the row when a store holds it: the Windows failure, on every
//! platform. An open store's bytes are [`super::DocStore::file_bytes_for_tests`] (the store's own
//! handle, which reads under its lock everywhere). `store/closed_file_tests.rs` holds the rows'
//! sources to that.

use std::io;
use std::path::Path;

/// The bytes of the store file at `path`. Stops the row when a store holds it open.
pub fn read_closed(path: &Path) -> io::Result<Vec<u8>> {
    assert_closed(path);
    std::fs::read(path)
}

/// Copy the store file at `from` to `to`, as [`std::fs::copy`]. Stops the row when a store holds
/// `from` open.
pub fn copy_closed(from: &Path, to: &Path) -> io::Result<u64> {
    assert_closed(from);
    std::fs::copy(from, to)
}

/// Stops the row when a store holds the file at `path` open: its lock is asked for, shared and
/// without waiting, and given back at once. A file that isn't there passes (the read or copy then
/// says so).
fn assert_closed(path: &Path) {
    // the plant: the check skipped, as before it was made
    if crate::beta_plant::planted("closed-file-unchecked") {
        return;
    }
    assert!(
        !held(path),
        "the store file {} is open: on Windows no other open of it can read it (os error 33). \
         Read an open store through DocStore::file_bytes_for_tests, or close the store first",
        path.display()
    );
}

/// Whether a store holds the file at `path` (its lock taken), on Linux and macOS: the library's
/// lock there is an flock, which this asks for without waiting.
#[cfg(unix)]
#[allow(unsafe_code)] // the two flock calls below; see their SAFETY notes
fn held(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    // SAFETY: `f` is open for both calls, so its descriptor is valid.
    let r = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
    if r != 0 {
        return io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock;
    }
    // SAFETY: as above; the lock this descriptor took is given back.
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
    false
}

/// Whether a store holds the file at `path` (its lock taken), on Windows: the library's lock
/// covers every byte, so a read of the first one through another open says so
/// (`ERROR_LOCK_VIOLATION`). An empty file has nothing to read and isn't held.
#[cfg(windows)]
fn held(path: &Path) -> bool {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    /// FILE_SHARE_READ, FILE_SHARE_WRITE and FILE_SHARE_DELETE: this open asks for no sharing a
    /// store's open would refuse.
    const SHARE_ALL: u32 = 0x7;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_ALL)
        .open(path);
    let Ok(mut f) = opened else {
        return false;
    };
    let mut first = [0u8; 1];
    matches!(f.read(&mut first), Err(e) if e.raw_os_error() == Some(ERROR_LOCK_VIOLATION))
}

#[cfg(not(any(unix, windows)))]
fn held(_: &Path) -> bool {
    false
}
