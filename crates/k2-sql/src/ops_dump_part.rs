//! A dump's file while it is written: beside the one it is for, and in its
//! place only once it is whole. A dump that fails, or a daemon that is
//! killed, never leaves half of one under the real name, and the one that
//! was there stays.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::OpsError;
use crate::sysops::SystemOps;

/// How the name of such a file ends, after eight hex digits.
const PART: &str = ".dump-part";

/// A file by what it is, whatever its name says by now.
type Inode = (u64, u64);

#[cfg(unix)]
fn inode(m: &std::fs::Metadata) -> Inode {
    use std::os::unix::fs::MetadataExt as _;
    (m.dev(), m.ino())
}

/// The ones this process writes now.
static WRITING: Mutex<BTreeSet<Inode>> = Mutex::new(BTreeSet::new());

fn writing() -> std::sync::MutexGuard<'static, BTreeSet<Inode>> {
    WRITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Did it fail for want of room?
fn full(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded)
}

fn failed(what: &Path, e: std::io::Error) -> OpsError {
    OpsError::Engine(format!("{}: {e}", what.display()))
}

/// Gone with its file unless [`Part::place`] put it where it belongs.
#[derive(Debug)]
pub(super) struct Part {
    at: PathBuf,
    dest: PathBuf,
    file: std::fs::File,
    /// Is there a file at `dest` already?
    pub(super) instead: bool,
    is: Inode,
    placed: bool,
}

impl Part {
    /// A new file in `dest`'s folder that only this user may read, from its
    /// first byte on. `dest` itself may be a file or nothing: a link, a
    /// folder or a pipe is refused, and nothing is written.
    pub(super) fn beside(dest: &Path) -> Result<Part, OpsError> {
        let instead = match std::fs::symlink_metadata(dest) {
            Ok(m) if m.is_file() => true,
            Ok(_) => return Err(OpsError::Engine(format!("{} is there and isn't a file (a link isn't followed); nothing was written", dest.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(failed(dest, e)),
        };
        sweep(dest);
        let mut name = dest.as_os_str().to_owned();
        name.push(format!(".{}{PART}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let at = PathBuf::from(name);
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NOFOLLOW);
        let file = o.open(&at).map_err(|e| failed(&at, e))?;
        #[cfg(unix)]
        let is = file.metadata().map(|m| inode(&m)).map_err(|e| failed(&at, e))?;
        #[cfg(not(unix))]
        let is = (0, 0);
        writing().insert(is);
        Ok(Part { at, dest: dest.to_path_buf(), file, instead, is, placed: false })
    }

    /// The open file, for a tool to write into: it never opens the name,
    /// which whoever works in the folder could have put elsewhere by then.
    pub(super) fn file(&self) -> &std::fs::File {
        &self.file
    }

    pub(super) fn write(&self, bytes: &[u8]) -> Result<(), OpsError> {
        (&self.file).write_all(bytes).map_err(|e| {
            let said = failed(&self.at, std::io::Error::new(e.kind(), e.to_string()));
            if full(&e) { self.no_room(said.hint()) } else { said }
        })
    }

    /// The error of a tool that wrote into it (its words in English).
    pub(super) fn words(&self, e: &OpsError) -> OpsError {
        let said = e.hint();
        if ["No space left on device", "Disk quota exceeded", "not enough space on the disk"].iter().any(|w| said.contains(w)) {
            self.no_room(said)
        } else {
            OpsError::Engine(said.to_string())
        }
    }

    /// The disk was full: that, and that the new file needs room beside the
    /// old one.
    fn no_room(&self, said: &str) -> OpsError {
        let dest = self.dest.display();
        let how = if self.instead {
            format!("The new file is written beside {dest} and takes its place when it is whole, so the disk needs room for both. {dest} is as it was: delete it first, or name another folder with --out.")
        } else {
            format!("Nothing is left at {dest}. Free some space, or name another folder with --out.")
        };
        OpsError::Engine(format!("the disk is full: {said}. {how}"))
    }

    /// It is whole: it gets its `mode` and `dest`'s name. The file that is
    /// placed is the one that was made here, never one put in its way.
    pub(super) fn place(mut self, ops: &dyn SystemOps, mode: u32) -> Result<(), OpsError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let there = std::fs::symlink_metadata(&self.at).map_err(|e| failed(&self.at, e))?;
            if inode(&there) != self.is {
                return Err(OpsError::Engine(format!("{} was replaced while it was written; nothing was put at {}", self.at.display(), self.dest.display())));
            }
            self.file.set_permissions(std::fs::Permissions::from_mode(mode)).map_err(|e| failed(&self.at, e))?;
        }
        #[cfg(not(unix))]
        let _ = mode;
        ops.rename_file(&self.at, &self.dest).map_err(|e| failed(&self.dest, e))?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        if !self.placed {
            let _ = std::fs::remove_file(&self.at);
        }
        writing().remove(&self.is);
    }
}

/// The files a daemon that was stopped half way left in `dest`'s folder.
/// Only what [`Part::beside`] makes: a name with its exact ending, a file
/// and no link, this user's, 0600 as it is while it is written. And none
/// this process writes, or another one touched within the hour. Whatever
/// differs in one of these is somebody's and stays.
#[cfg(unix)]
fn sweep(dest: &Path) {
    use std::os::unix::fs::MetadataExt as _;
    let Some(entries) = dest.parent().and_then(|d| std::fs::read_dir(d).ok()) else { return };
    let me = unsafe { libc::geteuid() };
    for e in entries.flatten() {
        let hex = |h: &str| h.len() == 8 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let named = e.file_name().to_str().and_then(|n| n.strip_suffix(PART)).and_then(|n| n.rsplit_once('.')).is_some_and(|(of, h)| !of.is_empty() && hex(h));
        if !named {
            continue;
        }
        // Of the entry itself: a link isn't followed.
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        let old = m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() > 3600));
        if !m.is_file() || m.uid() != me || m.mode() & 0o7777 != 0o600 || !old || writing().contains(&inode(&m)) {
            continue;
        }
        match std::fs::remove_file(e.path()) {
            Ok(()) => eprintln!("[db] {}: part of a dump that never ended, deleted", e.path().display()),
            Err(why) => eprintln!("[db] {}: part of a dump that never ended; it can be deleted by hand ({why})", e.path().display()),
        }
    }
}

/// There is no 0600 to know them by.
#[cfg(not(unix))]
fn sweep(_dest: &Path) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::sysops::RealSystemOps;
    use std::os::unix::fs::{symlink, PermissionsExt as _};

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl Dir {
        fn new() -> Dir {
            let d = std::env::temp_dir().join(format!("k2-part-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&d).expect("a folder");
            Dir(d)
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&self.0).expect("the folder").map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned()).collect();
            v.sort();
            v
        }
    }
    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).expect("a file").permissions().mode() & 0o777
    }

    /// Only the finished file is for others, when it is for them at all.
    #[test]
    fn it_is_private_until_it_is_whole() {
        let d = Dir::new();
        for (name, was, wanted) in [("new.dump", None, 0o644), ("old.dump", Some("the old one"), 0o644), ("kept.dump", Some("the old one"), 0o600)] {
            let dest = d.0.join(name);
            if let Some(was) = was {
                std::fs::write(&dest, was).expect("the old one");
            }
            let p = Part::beside(&dest).expect("a part");
            assert_eq!((p.instead, mode(&p.at)), (was.is_some(), 0o600), "{name}");
            assert_eq!(p.at.parent(), dest.parent(), "in the same folder");
            p.write(b"new").expect("written");
            assert_eq!((mode(&p.at), std::fs::read_to_string(&dest).ok().as_deref()), (0o600, was), "{name}: nothing at its place yet");
            p.place(&RealSystemOps, wanted).expect("placed");
            assert_eq!((mode(&dest), std::fs::read(&dest).expect("the new one")), (wanted, b"new".to_vec()), "{name}");
        }
        assert_eq!(d.names(), ["kept.dump", "new.dump", "old.dump"]);
    }

    #[test]
    fn one_that_fails_leaves_nothing_and_the_old_one() {
        let d = Dir::new();
        std::fs::write(d.0.join("a.dump"), "the old one").expect("the old one");
        for name in ["a.dump", "b.dump"] {
            let p = Part::beside(&d.0.join(name)).expect("a part");
            p.write(b"half").expect("written");
            drop(p);
        }
        assert_eq!((d.names(), std::fs::read_to_string(d.0.join("a.dump")).expect("there")), (vec!["a.dump".to_string()], "the old one".to_string()));
    }

    /// Nothing but a file is replaced, and nothing is written through a link.
    #[test]
    fn a_link_a_folder_or_a_pipe_is_refused() {
        let (d, away) = (Dir::new(), Dir::new());
        let outside = away.0.join("outside");
        std::fs::write(&outside, "kept").expect("a file elsewhere");
        symlink(&outside, d.0.join("link")).expect("a link");
        symlink(away.0.join("nothing"), d.0.join("dangling")).expect("a link to nothing");
        std::fs::create_dir(d.0.join("folder")).expect("a folder");
        let pipe = std::ffi::CString::new(d.0.join("pipe").to_string_lossy().into_owned()).expect("a name");
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0, "mkfifo");
        let before = d.names();
        for name in &before {
            let e = Part::beside(&d.0.join(name)).expect_err(name);
            assert!(e.hint().contains("isn't a file") && e.hint().contains(name.as_str()), "{name}: {}", e.hint());
        }
        // Something put in its way while it is written isn't placed either.
        let dest = d.0.join("x.dump");
        let p = Part::beside(&dest).expect("a part");
        std::fs::remove_file(&p.at).expect("taken away");
        symlink(&outside, &p.at).expect("a link in its place");
        let e = p.place(&RealSystemOps, 0o644).expect_err("not the file that was made");
        assert!(e.hint().contains("was replaced"), "{}", e.hint());
        assert_eq!((d.names(), away.names()), (before, vec!["outside".to_string()]));
        assert_eq!(std::fs::read_to_string(&outside).expect("there"), "kept");
    }

    /// What a stopped daemon left goes with the next dump there. What is
    /// being written stays, and so does whatever only looks like it: a
    /// file somebody made, a link, a folder, one with another ending.
    #[test]
    fn what_a_stopped_daemon_left_goes_and_nothing_else() {
        let (d, away) = (Dir::new(), Dir::new());
        let hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 3600);
        let old = |at: PathBuf, mode: u32| {
            let f = std::fs::File::create(&at).expect("a file");
            f.set_permissions(std::fs::Permissions::from_mode(mode)).expect("its rights");
            f.set_modified(hours_ago).expect("its time");
        };
        let slow = Part::beside(&d.0.join("slow.dump")).expect("a part");
        slow.file.set_modified(hours_ago).expect("its time");
        old(d.0.join("left.dump.0123abcd.dump-part"), 0o600);
        // Made by a person: the very name, with a file's usual rights.
        old(d.0.join("mine.dump.0123abcd.dump-part"), 0o644);
        for name in ["a.dump", "a.dump.0123abcd.part", "a.dump.0123ABCD.dump-part", "a.dump.0123abc.dump-part", "a.dump.notours1.dump-part", ".0123abcd.dump-part", "notes.dump-part"] {
            old(d.0.join(name), 0o600);
        }
        old(away.0.join("theirs"), 0o600);
        symlink(away.0.join("theirs"), d.0.join("link.dump.0123abcd.dump-part")).expect("a link");
        std::fs::create_dir(d.0.join("dir.dump.0123abcd.dump-part")).expect("a folder");
        // Another daemon may be writing this one.
        std::fs::write(d.0.join("new.dump.89abcdef.dump-part"), "").expect("a file");
        std::fs::set_permissions(d.0.join("new.dump.89abcdef.dump-part"), std::fs::Permissions::from_mode(0o600)).expect("its rights");
        old(away.0.join("elsewhere.dump.0123abcd.dump-part"), 0o600);
        let mut before = d.names();
        drop(Part::beside(&d.0.join("next.dump")).expect("a part"));
        before.retain(|n| n != "left.dump.0123abcd.dump-part");
        assert_eq!(d.names(), before, "one is gone, and only that");
        assert_eq!(before.len(), 12, "{before:?}");
        assert_eq!(away.names(), ["elsewhere.dump.0123abcd.dump-part", "theirs"], "no other folder is looked at");
    }

    /// What a tool writes goes into the file that was made, whatever has its
    /// name by then: a link put there leads nowhere.
    #[test]
    fn a_tool_writes_into_the_open_file_and_never_by_its_name() {
        let (d, away) = (Dir::new(), Dir::new());
        let outside = away.0.join("the daemon's own");
        std::fs::write(&outside, "kept").expect("a file elsewhere");
        let p = Part::beside(&d.0.join("x.dump")).expect("a part");
        // Swapped before the tool starts, as somebody watching the folder may.
        std::fs::remove_file(&p.at).expect("taken away");
        symlink(&outside, &p.at).expect("a link in its place");
        RealSystemOps.run_cmd_to("/bin/sh", &["-c", "printf 'every row'"], &[], p.file()).expect("the tool");
        assert_eq!(std::fs::read_to_string(&outside).expect("there"), "kept");
        let e = p.place(&RealSystemOps, 0o600).expect_err("not the file that was made");
        assert!(e.hint().contains("was replaced"), "{}", e.hint());
        assert_eq!((d.names(), std::fs::read_to_string(&outside).expect("there")), (Vec::<String>::new(), "kept".to_string()));
        // Unswapped it is whole, and a tool that fails says why.
        let p = Part::beside(&d.0.join("x.dump")).expect("a part");
        RealSystemOps.run_cmd_to("/bin/sh", &["-c", "printf \"$WHAT\""], &[("WHAT", "every row")], p.file()).expect("the tool");
        p.place(&RealSystemOps, 0o600).expect("placed");
        assert_eq!(std::fs::read_to_string(d.0.join("x.dump")).expect("there"), "every row");
        let p = Part::beside(&d.0.join("y.dump")).expect("a part");
        let e = RealSystemOps.run_cmd_to("/bin/sh", &["-c", "echo half; echo 'no more' >&2; exit 3"], &[], p.file()).expect_err("it failed");
        assert!(e.contains("no more") && e.contains("Some(3)"), "{e}");
    }

    #[test]
    fn a_full_disk_says_so_and_names_the_file() {
        let d = Dir::new();
        let full = OpsError::Engine("pg_dump: error: could not write to output file: No space left on device".into());
        let fresh = Part::beside(&d.0.join("n.dump")).expect("a part").words(&full);
        assert!(fresh.hint().starts_with("the disk is full: ") && fresh.hint().contains(&format!("Nothing is left at {}/n.dump", d.0.display())), "{}", fresh.hint());
        std::fs::write(d.0.join("o.dump"), "the old one").expect("the old one");
        let p = Part::beside(&d.0.join("o.dump")).expect("a part");
        let over = p.words(&full);
        assert!(over.hint().contains("room for both") && over.hint().contains(&format!("{}/o.dump is as it was", d.0.display())), "{}", over.hint());
        assert_eq!(p.words(&OpsError::Engine("another error".into())).hint(), "another error");
        let known = |code: i32| super::full(&std::io::Error::from_raw_os_error(code));
        assert!(known(libc::ENOSPC) && known(libc::EDQUOT) && !known(libc::EIO));
    }
}
