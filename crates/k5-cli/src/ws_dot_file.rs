//! A small file of the CLI's own in a workspace's dot folder
//! (`<workspace>/.k2/.thread-md-nudge`, `.k2/.garden-changes-hint`), read
//! and written with no link followed on the way. The workspace is the
//! agent's to write, so its `.k2`, or a name in it, may be a link to a
//! file of the person's, a hard link to one, a pipe or a folder: each is
//! left as it is, and the caller does without the file (no hint).
//!
//! Unix: the workspace folder is opened, then its dot folder in that
//! handle (`O_DIRECTORY|O_NOFOLLOW`), then the file in the dot folder's
//! handle (`openat`, `O_NOFOLLOW|O_NONBLOCK`: a pipe is never waited on).
//! What is read or written is what `fstat` on that handle says: a plain
//! file, and for a write one with one link that this user owns. A write
//! opens without `O_TRUNC` and empties the file only after that check.
//! `cli/src/prelude.sh`'s `_ws_dot_file` does the same for the shell CLI.
//!
//! Elsewhere (Windows: no `openat`): nothing is read or written, so the
//! hints these files count are left out there.

use std::path::Path;

/// The bytes of `name` in the dot folder `dot` (at most 64), when it is a
/// plain file; `None` for anything else, or when it isn't there.
pub fn read(dot: &Path, name: &str) -> Option<Vec<u8>> {
    #[cfg(unix)]
    {
        unix::read(dot, name)
    }
    #[cfg(not(unix))]
    {
        let _ = (dot, name);
        None
    }
}

/// `bytes` as the whole of `name` in `dot`: a new file (0600), or a plain
/// file of this user's with one link. False, and nothing changed, for
/// anything else.
pub fn write(dot: &Path, name: &str, bytes: &[u8]) -> bool {
    #[cfg(unix)]
    {
        unix::write(dot, name, bytes, false)
    }
    #[cfg(not(unix))]
    {
        let _ = (dot, name, bytes);
        false
    }
}

/// `bytes` as a new file `name` in `dot` (0600), only when nothing at all
/// is there under that name (no file, link, pipe or folder). False
/// otherwise, and nothing changed.
pub fn create(dot: &Path, name: &str, bytes: &[u8]) -> bool {
    #[cfg(unix)]
    {
        unix::write(dot, name, bytes, true)
    }
    #[cfg(not(unix))]
    {
        let _ = (dot, name, bytes);
        false
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::CString;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    /// The dot folder's handle: its parent opened as a folder, then the dot
    /// folder in it with no link followed.
    fn dot_dir(dot: &Path) -> Option<OwnedFd> {
        let parent = dot.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let base = dot.file_name()?;
        let parent = CString::new(parent.as_os_str().as_bytes()).ok()?;
        let base = CString::new(base.as_bytes()).ok()?;
        // SAFETY: open on a C string; the result is checked.
        let p = unsafe { libc::open(parent.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if p < 0 {
            return None;
        }
        // SAFETY: open just made it and nothing else owns it.
        let p = unsafe { OwnedFd::from_raw_fd(p) };
        // SAFETY: openat on a folder descriptor held open and a C string.
        let d = unsafe {
            libc::openat(p.as_raw_fd(), base.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        };
        if d < 0 {
            return None;
        }
        // SAFETY: openat just made it and nothing else owns it.
        Some(unsafe { OwnedFd::from_raw_fd(d) })
    }

    fn open_at(dir: &OwnedFd, name: &str, flags: libc::c_int) -> Option<OwnedFd> {
        let name = CString::new(name).ok()?;
        let mode: libc::c_uint = 0o600;
        // SAFETY: openat on a folder descriptor held open and a C string.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC, mode) };
        if fd < 0 {
            return None;
        }
        // SAFETY: openat just made it and nothing else owns it.
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn fstat(fd: &OwnedFd) -> Option<libc::stat> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: fstat on a descriptor held open into a buffer of its size.
        if unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: fstat succeeded, so it filled the buffer.
        Some(unsafe { st.assume_init() })
    }

    fn plain(st: &libc::stat) -> bool {
        (st.st_mode & libc::S_IFMT) == libc::S_IFREG
    }

    pub fn read(dot: &Path, name: &str) -> Option<Vec<u8>> {
        let dir = dot_dir(dot)?;
        let fd = open_at(&dir, name, libc::O_RDONLY)?;
        if !plain(&fstat(&fd)?) {
            return None;
        }
        let mut out = Vec::new();
        std::fs::File::from(fd).take(64).read_to_end(&mut out).ok()?;
        Some(out)
    }

    pub fn write(dot: &Path, name: &str, bytes: &[u8], new_only: bool) -> bool {
        let Some(dir) = dot_dir(dot) else { return false };
        let flags = libc::O_WRONLY | libc::O_CREAT | if new_only { libc::O_EXCL } else { 0 };
        let Some(fd) = open_at(&dir, name, flags) else { return false };
        let Some(st) = fstat(&fd) else { return false };
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !plain(&st) || st.st_nlink != 1 || st.st_uid != me {
            return false;
        }
        // SAFETY: ftruncate on a descriptor held open.
        if unsafe { libc::ftruncate(fd.as_raw_fd(), 0) } != 0 {
            return false;
        }
        std::fs::File::from(fd).write_all(bytes).is_ok()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    /// A workspace with its `.k2`, and a file of "somebody else's" beside
    /// it (outside the workspace) with known bytes.
    fn setup(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("k5-ws-dot-file-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let ws = base.join("ws");
        std::fs::create_dir_all(ws.join(".k2")).unwrap();
        let theirs = base.join("theirs.txt");
        std::fs::write(&theirs, "the person's own\n").unwrap();
        (ws.join(".k2"), theirs, base)
    }

    fn mkfifo(p: &Path) {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo on a C string.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", p.display());
    }

    /// `f` finishes within 5 s (a pipe is never waited on).
    fn quick<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(Duration::from_secs(5)).expect("it waited on a pipe")
    }

    const N: &str = ".thread-md-nudge";
    const Z: &str = ".garden-changes-hint";

    /// A guard with a bite: a normal file is read and replaced; a new one
    /// is made, 0600; create makes one only where nothing is.
    #[test]
    fn a_plain_file_is_read_written_and_made() {
        let (dot, _, base) = setup("plain");
        assert!(write(&dot, N, b"1\n"));
        assert_eq!(read(&dot, N).as_deref(), Some(&b"1\n"[..]));
        assert!(write(&dot, N, b"22\n"));
        assert_eq!(read(&dot, N).as_deref(), Some(&b"22\n"[..]));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dot.join(N)).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(create(&dot, Z, b"0.46.3\n"));
        assert!(!create(&dot, Z, b"again\n"), "create only where nothing is");
        assert_eq!(std::fs::read(dot.join(Z)).unwrap(), b"0.46.3\n");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A guard with a bite: a `.k2` that is a link (to a folder holding a
    /// file of the person's under the name) is never followed.
    #[test]
    fn a_dot_folder_that_is_a_link_is_not_followed() {
        let (dot, _, base) = setup("dot-link");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join(N), "5\n").unwrap();
        std::fs::remove_dir(&dot).unwrap();
        symlink(&elsewhere, &dot).unwrap();
        assert_eq!(read(&dot, N), None);
        assert!(!write(&dot, N, b"6\n"));
        assert!(!create(&dot, Z, b"0.46.3\n"));
        assert_eq!(std::fs::read(elsewhere.join(N)).unwrap(), b"5\n");
        assert!(!elsewhere.join(Z).exists());
        let _ = std::fs::remove_dir_all(base);
    }

    /// A guard with a bite: the name as a link to somebody else's file is
    /// neither read nor written; a dangling link makes no file.
    #[test]
    fn a_link_under_the_name_is_not_followed() {
        let (dot, theirs, base) = setup("link");
        for name in [N, Z] {
            symlink(&theirs, dot.join(name)).unwrap();
        }
        assert_eq!(read(&dot, N), None);
        assert!(!write(&dot, N, b"1\n"));
        assert!(!create(&dot, Z, b"0.46.3\n"));
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "the person's own\n");
        let gone = base.join("not-there.txt");
        for name in [N, Z] {
            std::fs::remove_file(dot.join(name)).unwrap();
            symlink(&gone, dot.join(name)).unwrap();
        }
        assert!(!write(&dot, N, b"1\n"));
        assert!(!create(&dot, Z, b"0.46.3\n"));
        assert!(!gone.exists(), "a dangling link made a file");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A guard with a bite: a hard link to somebody else's file is never
    /// written, and never emptied first (no O_TRUNC before the check).
    #[test]
    fn a_hard_link_under_the_name_is_left_as_it_is() {
        let (dot, theirs, base) = setup("hard");
        std::fs::hard_link(&theirs, dot.join(N)).unwrap();
        std::fs::hard_link(&theirs, dot.join(Z)).unwrap();
        assert!(!write(&dot, N, b"1\n"));
        assert!(!create(&dot, Z, b"0.46.3\n"));
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "the person's own\n");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A guard with a bite: a pipe under the name is never waited on,
    /// neither to read nor to write.
    #[test]
    fn a_pipe_under_the_name_is_never_waited_on() {
        let (dot, _, base) = setup("fifo");
        mkfifo(&dot.join(N));
        mkfifo(&dot.join(Z));
        let d = dot.clone();
        let start = Instant::now();
        let (r, w, c) = quick(move || (read(&d, N), write(&d, N, b"1\n"), create(&d, Z, b"0.46.3\n")));
        assert_eq!((r, w, c), (None, false, false));
        assert!(start.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(base);
    }

    /// Every form a planted name can take, made under `name` in `dot`:
    /// a link to somebody else's file, a dangling link, a hard link to it,
    /// a pipe, a folder. And the `.k2` itself as a link to another folder:
    /// for the count one holding a file under the name, for the marker an
    /// empty one.
    fn forms(tag: &str, name: &str) -> Vec<(&'static str, PathBuf, PathBuf, PathBuf)> {
        let mut out = Vec::new();
        for form in ["link", "dangling", "hard", "fifo", "dir", "dot-link"] {
            let (dot, theirs, base) = setup(&format!("{tag}-{form}"));
            match form {
                "link" => symlink(&theirs, dot.join(name)).unwrap(),
                "dangling" => symlink(base.join("not-there.txt"), dot.join(name)).unwrap(),
                "hard" => std::fs::hard_link(&theirs, dot.join(name)).unwrap(),
                "fifo" => mkfifo(&dot.join(name)),
                "dir" => std::fs::create_dir(dot.join(name)).unwrap(),
                _ => {
                    // The count: a file of somebody else's under the name
                    // there. The marker: nothing there (none may be made).
                    let elsewhere = base.join("elsewhere");
                    std::fs::create_dir_all(&elsewhere).unwrap();
                    if name != Z {
                        std::fs::copy(&theirs, elsewhere.join(name)).unwrap();
                    }
                    std::fs::remove_dir(&dot).unwrap();
                    symlink(&elsewhere, &dot).unwrap();
                }
            }
            out.push((form, dot, theirs, base));
        }
        out
    }

    /// Nothing outside the workspace changed, and no dangling link made a
    /// file.
    fn untouched(form: &str, theirs: &Path, base: &Path, name: &str) {
        assert_eq!(std::fs::read_to_string(theirs).unwrap(), "the person's own\n", "{form}: somebody else's file changed");
        assert!(!base.join("not-there.txt").exists(), "{form}: a dangling link made a file");
        if form == "dot-link" && name == Z {
            assert!(!base.join("elsewhere").join(name).exists(), "{form}: a marker was made in the linked folder");
        } else if form == "dot-link" {
            assert_eq!(std::fs::read_to_string(base.join("elsewhere").join(name)).unwrap(), "the person's own\n", "{form}: the linked folder's file changed");
        }
    }

    /// A guard with a bite: the Thread markdown hint's count moves on in a
    /// plain file (the first write and every 10th are due), and with any
    /// planted form under the name, or a `.k2` that is a link, nothing is
    /// written and no hint is due.
    #[test]
    fn the_thread_hint_count_moves_on_only_in_a_plain_file() {
        use crate::families::thread::post::md_nudge_due;
        let (dot, _, base) = setup("count-plain");
        assert!(md_nudge_due(&dot), "the first write");
        assert!(!md_nudge_due(&dot));
        std::fs::write(dot.join(N), "9\n").unwrap();
        assert!(md_nudge_due(&dot), "the 10th");
        assert_eq!(std::fs::read(dot.join(N)).unwrap(), b"10\n");
        let _ = std::fs::remove_dir_all(base);
        for (form, dot, theirs, base) in forms("count", N) {
            let d = dot.clone();
            assert!(!quick(move || md_nudge_due(&d)), "{form}: a hint was due");
            untouched(form, &theirs, &base, N);
            let _ = std::fs::remove_dir_all(base);
        }
    }

    /// A guard with a bite: zen's once-per-workspace marker is made in a
    /// workspace that has none, and with any planted form under the name,
    /// or a `.k2` that is a link, nothing is made or changed.
    #[test]
    fn the_garden_marker_is_made_only_where_nothing_is() {
        use crate::families::zen::changes_hint_in;
        use crate::offline::Env;
        let env_for = |base: &Path| {
            let ws = base.join("ws");
            let home = base.join("home");
            std::fs::create_dir_all(&home).unwrap();
            (ws.to_string_lossy().into_owned(), home.to_string_lossy().into_owned())
        };
        let (dot, _, base) = setup("garden-plain");
        let (ws, home) = env_for(&base);
        changes_hint_in(&Env::of(&[("K2_PROJECT_PATH", ws.as_str()), ("HOME", home.as_str())]), &[]).unwrap();
        assert_eq!(std::fs::read(dot.join(Z)).unwrap(), b"0.46.3\n");
        let _ = std::fs::remove_dir_all(base);
        for (form, dot, theirs, base) in forms("garden", Z) {
            let (ws, home) = env_for(&base);
            quick(move || changes_hint_in(&Env::of(&[("K2_PROJECT_PATH", ws.as_str()), ("HOME", home.as_str())]), &[]).unwrap());
            untouched(form, &theirs, &base, Z);
            if form != "dot-link" {
                let meta = std::fs::symlink_metadata(dot.join(Z)).unwrap();
                assert!(!meta.file_type().is_file() || form == "hard", "{form}: the name became a file");
            }
            let _ = std::fs::remove_dir_all(base);
        }
    }

    /// A guard with a bite: a folder under the name is left as it is.
    #[test]
    fn a_folder_under_the_name_is_left_as_it_is() {
        let (dot, _, base) = setup("dir");
        std::fs::create_dir(dot.join(N)).unwrap();
        std::fs::create_dir(dot.join(Z)).unwrap();
        assert_eq!(read(&dot, N), None);
        assert!(!write(&dot, N, b"1\n"));
        assert!(!create(&dot, Z, b"0.46.3\n"));
        assert!(dot.join(N).is_dir() && dot.join(Z).is_dir());
        let _ = std::fs::remove_dir_all(base);
    }
}
