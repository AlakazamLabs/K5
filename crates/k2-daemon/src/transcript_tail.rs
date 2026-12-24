//! The end of a Claude transcript, for what its last answer says
//! ([`crate::session_model`]): a regular file, opened once, never through a
//! link, and never waiting on what isn't a file.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

/// How much of the end is read.
pub(crate) const TAIL: u64 = 256 * 1024;

/// A file's size and time: the same ones, the same text.
pub(crate) type Stamp = (u64, SystemTime);

fn stamp_of(m: &std::fs::Metadata) -> Result<Stamp> {
    if !m.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok((m.len(), m.modified()?))
}

/// The stamp of the regular file at `path`, without opening it.
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    stamp_of(&std::fs::symlink_metadata(path).ok()?).ok()
}

/// The whole lines in the last [`TAIL`] bytes (a line the window cuts is
/// left out), and the stamp of the file they were read from.
pub(crate) fn read(path: &Path) -> Result<(Stamp, Vec<u8>)> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let mut file: File = o.open(path)?;
    let stamp = stamp_of(&file.metadata()?)?;
    let from = stamp.0.saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut tail = Vec::new();
    file.take(TAIL).read_to_end(&mut tail)?;
    if from > 0 {
        let cut = tail.iter().position(|b| *b == b'\n').map_or(tail.len(), |at| at + 1);
        tail.drain(..cut);
    }
    Ok((stamp, tail))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_link_and_a_pipe_are_no_transcript() {
        let scratch = crate::test_support::Scratch::new();
        let file = scratch.path().join("real.jsonl");
        std::fs::write(&file, "one\ntwo\n").expect("file");
        let (at, text) = read(&file).expect("a regular file");
        assert_eq!((Some(at), text.as_slice()), (stamp(&file), b"one\ntwo\n".as_slice()));

        let link = scratch.path().join("link.jsonl");
        std::os::unix::fs::symlink(&file, &link).expect("link");
        assert_eq!(stamp(&link), None);
        assert!(read(&link).is_err());

        let pipe = scratch.path().join("pipe.jsonl");
        let name = std::ffi::CString::new(pipe.to_string_lossy().as_bytes()).expect("path");
        // SAFETY: a NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "mkfifo");
        assert_eq!(stamp(&pipe), None);
        // On a thread: one that waits for a writer would never come back.
        let (done, waits) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read(&pipe).is_err()));
        assert_eq!(waits.recv_timeout(std::time::Duration::from_secs(10)), Ok(true), "refused, without waiting");
        assert!(read(scratch.path()).is_err(), "a folder");
    }
}
