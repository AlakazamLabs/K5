//! The job's source: a tar stream from the host, unpacked under one folder.
//!
//! Folders, regular files and links only. A name that is absolute or has a
//! `..`, a device, a FIFO or a write through a link that leaves the folder
//! is refused (the same rules as the Apps' Seeds). No owner, no set-uid
//! bit and no xattr is taken from the archive.

use std::io::Read;
use std::path::{Component, Path};
use std::sync::mpsc::Receiver;

/// Chunks from the session as one byte stream; it ends when the sender is
/// dropped (at `SourceEnd`).
pub struct Chunks {
    rx: Receiver<Vec<u8>>,
    cur: Vec<u8>,
    at: usize,
}

impl Chunks {
    pub fn new(rx: Receiver<Vec<u8>>) -> Self {
        Chunks { rx, cur: Vec::new(), at: 0 }
    }
}

impl Read for Chunks {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.at == self.cur.len() {
            match self.rx.recv() {
                Ok(b) => (self.cur, self.at) = (b, 0),
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.cur.len() - self.at);
        out[..n].copy_from_slice(&self.cur[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

fn plain(p: &Path) -> bool {
    !p.as_os_str().is_empty() && p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Unpack `r` under `dir` (made if missing). Reads to the end of the
/// stream, so a truncated archive is an error. Returns how many entries.
pub fn unpack(r: impl Read, dir: &Path) -> Result<u64, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let mut ar = tar::Archive::new(r);
    ar.set_preserve_permissions(false);
    ar.set_preserve_mtime(true);
    ar.set_overwrite(true);
    let mut n = 0u64;
    for e in ar.entries().map_err(|e| format!("read the source: {e}"))? {
        let mut e = e.map_err(|e| format!("read the source: {e}"))?;
        let path = e.path().map_err(|e| format!("a source name: {e}"))?.into_owned();
        if !plain(&path) {
            return Err(format!("the source names {}, which leaves its folder", path.display()));
        }
        let t = e.header().entry_type();
        if !(t.is_dir() || t.is_file() || t.is_symlink() || t.is_hard_link()) {
            return Err(format!("{} is neither a file, a folder nor a link", path.display()));
        }
        match e.unpack_in(dir) {
            Ok(true) => n += 1,
            Ok(false) => return Err(format!("the source names {}, which leaves its folder", path.display())),
            Err(e) => return Err(format!("unpack {}: {e}", path.display())),
        }
    }
    let mut r = ar.into_inner();
    std::io::copy(&mut r, &mut std::io::sink()).map_err(|e| format!("read the source: {e}"))?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(b: &mut tar::Builder<Vec<u8>>, name: &str, kind: tar::EntryType, link: Option<&str>, body: &[u8], mode: u32) {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(kind);
        h.set_mode(mode);
        h.set_size(body.len() as u64);
        if let Some(l) = link {
            h.set_link_name_literal(l).unwrap();
        }
        // Past `set_path`'s own checks: a hostile archive doesn't use them.
        let raw = h.as_old_mut();
        raw.name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_cksum();
        b.append(&h, body).unwrap();
    }

    fn tar_of(f: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        f(&mut b);
        b.into_inner().unwrap()
    }

    #[test]
    fn unpacks_files_folders_links_and_the_execute_bit() {
        use std::os::unix::fs::PermissionsExt;
        let t = tar_of(|b| {
            entry(b, "./", tar::EntryType::Directory, None, b"", 0o755);
            entry(b, "a", tar::EntryType::Directory, None, b"", 0o755);
            entry(b, "a/run.sh", tar::EntryType::Regular, None, b"hi", 0o4755);
            entry(b, "l", tar::EntryType::Symlink, Some("a/run.sh"), b"", 0o777);
        });
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        unpack(&t[..], &src).unwrap();
        assert_eq!(std::fs::read(src.join("l")).unwrap(), b"hi");
        let mode = std::fs::metadata(src.join("a/run.sh")).unwrap().permissions().mode();
        assert_eq!(mode & 0o100, 0o100, "the execute bit stays");
        assert_eq!(mode & 0o7000, 0, "no set-uid bit");
    }

    #[test]
    fn refuses_names_that_leave_the_folder_and_devices() {
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("dotdot", tar_of(|b| entry(b, "../x", tar::EntryType::Regular, None, b"x", 0o644))),
            ("inner dotdot", tar_of(|b| entry(b, "a/../../x", tar::EntryType::Regular, None, b"x", 0o644))),
            ("absolute", tar_of(|b| entry(b, "/x", tar::EntryType::Regular, None, b"x", 0o644))),
            ("fifo", tar_of(|b| entry(b, "p", tar::EntryType::Fifo, None, b"", 0o644))),
            ("device", tar_of(|b| entry(b, "c", tar::EntryType::Char, None, b"", 0o644))),
            (
                "through a link",
                tar_of(|b| {
                    entry(b, "l", tar::EntryType::Symlink, Some(".."), b"", 0o777);
                    entry(b, "l/x", tar::EntryType::Regular, None, b"x", 0o644);
                }),
            ),
        ];
        for (what, t) in cases {
            let d = tempfile::tempdir().unwrap();
            let src = d.path().join("src");
            assert!(unpack(&t[..], &src).is_err(), "{what} must be refused");
            assert!(!d.path().join("x").exists(), "{what} wrote outside");
        }
    }

    #[test]
    fn a_cut_archive_is_an_error_and_an_empty_one_is_not() {
        let t = tar_of(|b| entry(b, "big", tar::EntryType::Regular, None, &[7u8; 5000], 0o644));
        let d = tempfile::tempdir().unwrap();
        assert!(unpack(&t[..2000], &d.path().join("a")).is_err());
        assert_eq!(unpack(&tar_of(|_| {})[..], &d.path().join("b")).unwrap(), 0);
        assert!(d.path().join("b").is_dir());
    }

    #[test]
    fn chunks_read_as_one_stream() {
        let (tx, rx) = std::sync::mpsc::sync_channel(4);
        for c in [&b"ab"[..], b"", b"cde"] {
            tx.send(c.to_vec()).unwrap();
        }
        drop(tx);
        let mut s = String::new();
        Chunks::new(rx).read_to_string(&mut s).unwrap();
        assert_eq!(s, "abcde");
    }
}
