//! The service-wide kill switch: one small file in the data dir.
//!
//! - `open`: runs are taken and started.
//! - `closed`: no new run (503 `closed`) and the queue waits.
//! - `closed now`: as `closed`, and every VM is stopped.
//!
//! The service reads it on every ask and several times a second, so a
//! change needs no restart and survives one. A missing file, or anything
//! else in it, is closed: a new service starts closed until
//! `k5c-svc admin open`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
    ClosedNow,
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("switch")
}

pub fn read(data_dir: &Path) -> State {
    match small_file(&path(data_dir)).as_deref() {
        Ok(b"open\n") => State::Open,
        Ok(b"closed now\n") => State::ClosedNow,
        _ => State::Closed,
    }
}

/// The first bytes of a regular file of ours, never through a link and
/// never waiting (a FIFO would hold the keeper, and with it every limit).
fn small_file(p: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || m.uid() != crate::config::euid() {
        return Err(std::io::Error::other("not a regular file of this user's"));
    }
    let mut b = Vec::new();
    f.take(64).read_to_end(&mut b)?;
    Ok(b)
}

pub fn write(data_dir: &Path, s: State) -> Result<(), String> {
    let text: &[u8] = match s {
        State::Open => b"open\n",
        State::Closed => b"closed\n",
        State::ClosedNow => b"closed now\n",
    };
    let p = path(data_dir);
    if let Err(e) = k2_node::util::atomic_write(&p, text, 0o600) {
        // A full disk, or a folder that takes no new file, must not keep the
        // switch from closing: over the old file in place, which needs no new
        // block. Half written, it reads as closed.
        return in_place(&p, text).map_err(|e2| format!("{e}; in place: {}: {e2}", p.display()));
    }
    std::fs::File::open(data_dir).and_then(|d| d.sync_all()).map_err(|e| format!("sync {}: {e}", data_dir.display()))
}

fn in_place(p: &Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || m.uid() != crate::config::euid() {
        return Err(std::io::Error::other("not a regular file of this user's"));
    }
    f.write_all(text)?;
    f.set_len(text.len() as u64)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anything_but_open_is_closed() {
        let d = k2_node::util::temp_dir("kill");
        assert_eq!(read(&d), State::Closed, "no file");
        for s in [State::Open, State::Closed, State::ClosedNow] {
            write(&d, s).unwrap();
            assert_eq!(read(&d), s);
        }
        for junk in [&b""[..], b"open", b"OPEN\n", b"open\nx", b"\xff\xfe"] {
            std::fs::write(path(&d), junk).unwrap();
            assert_eq!(read(&d), State::Closed, "{junk:?}");
        }
        // A link, even to a file that says open, isn't the switch.
        std::fs::remove_file(path(&d)).unwrap();
        std::fs::write(d.join("elsewhere"), b"open\n").unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), path(&d)).unwrap();
        assert_eq!(read(&d), State::Closed, "a link");
        std::fs::remove_file(path(&d)).unwrap();
        std::fs::create_dir(path(&d)).unwrap();
        assert_eq!(read(&d), State::Closed, "unreadable");
    }

    /// A folder that takes no new file (as on a full disk) still lets the
    /// switch close, over the old file.
    #[test]
    fn the_switch_closes_when_no_new_file_can_be_made() {
        use std::os::unix::fs::PermissionsExt;
        if crate::config::euid() == 0 {
            return; // root writes anywhere: nothing to show
        }
        let d = k2_node::util::temp_dir("kill-full");
        write(&d, State::Open).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = (write(&d, State::ClosedNow), read(&d), write(&d, State::Open), read(&d));
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!((r.0, r.1, r.2, r.3), (Ok(()), State::ClosedNow, Ok(()), State::Open));
        assert!(std::fs::read_dir(&d).unwrap().count() == 1, "no temp file left");
    }
}
