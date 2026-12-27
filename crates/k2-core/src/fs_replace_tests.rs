use super::*;
use crate::fs_commands::{write_file, write_file_if};
use std::sync::atomic::Ordering;

/// What a test makes happen at the steps of this thread's saves.
pub(super) mod hook {
    use super::*;
    use std::cell::RefCell;

    type At = Box<dyn FnMut(Step, &Path) -> io::Result<()>>;
    type Name = Box<dyn FnMut(PathBuf) -> PathBuf>;

    thread_local! {
        static AT: RefCell<Option<At>> = const { RefCell::new(None) };
        static NAME: RefCell<Option<Name>> = const { RefCell::new(None) };
    }

    pub(in super::super) fn at(step: Step, temp: &Path) -> io::Result<()> {
        AT.with(|h| h.borrow_mut().as_mut().map_or(Ok(()), |f| f(step, temp)))
    }

    pub(in super::super) fn name(temp: PathBuf) -> PathBuf {
        NAME.with(|h| match h.borrow_mut().as_mut() {
            Some(f) => f(temp),
            None => temp,
        })
    }

    pub fn set(at: impl FnMut(Step, &Path) -> io::Result<()> + 'static) {
        AT.with(|h| *h.borrow_mut() = Some(Box::new(at)));
    }

    pub fn set_name(name: impl FnMut(PathBuf) -> PathBuf + 'static) {
        NAME.with(|h| *h.borrow_mut() = Some(Box::new(name)));
    }

    pub fn none() {
        AT.with(|h| *h.borrow_mut() = None);
        NAME.with(|h| *h.borrow_mut() = None);
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let d = std::env::temp_dir().join(format!("k2-replace-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&d).expect("dir");
        Dir(dunce::canonicalize(&d).expect("canonical"))
    }
    fn file(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        fs::write(&p, text).expect("file");
        p
    }
    fn names(&self) -> Vec<String> {
        let mut n: Vec<String> = fs::read_dir(&self.0).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        n.sort();
        n
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).expect("read")
}

fn s(p: &Path) -> &str {
    p.to_str().expect("utf-8")
}

/// A program that reads the file over and over while it is saved finds the
/// old text or the new one, whole, never an empty or a cut file.
#[test]
fn a_reader_never_sees_half_a_save() {
    let d = Dir::new();
    let (a, b) = ("a".repeat(3 << 20), "b".repeat(3 << 20));
    let f = d.file("notes.md", &a);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|t| {
        let reader = t.spawn(|| {
            let mut n = 0u32;
            while !stop.load(Ordering::SeqCst) {
                let got = read(&f);
                assert!(got == a || got == b, "a read of {} bytes, starting {:?}", got.len(), got.get(..1));
                n += 1;
            }
            n
        });
        for i in 0..40 {
            write_file(s(&f), if i % 2 == 0 { &b } else { &a }).expect("save");
        }
        stop.store(true, Ordering::SeqCst);
        assert!(reader.join().expect("the reader") > 0);
    });
    assert_eq!(d.names(), ["notes.md"], "no temp file stays");
}

/// `still` is asked with the new bytes ready and the file as it was; a "no"
/// changes nothing, and what another program saved in between stays.
#[test]
fn the_last_look_can_stop_the_save() {
    let d = Dir::new();
    let f = d.file("notes.md", "one");
    let mut at_the_look = (String::new(), 0);
    let wrote = write_file_if(s(&f), "mine", &mut || {
        at_the_look = (read(&f), d.names().len());
        fs::write(&f, "theirs").expect("another program's save");
        false
    });
    assert_eq!(wrote, Ok(false));
    assert_eq!(at_the_look, ("one".to_string(), 2), "the old file, and the new one beside it");
    assert_eq!((read(&f).as_str(), d.names()), ("theirs", vec!["notes.md".to_string()]));
    let new = d.0.join("new.md");
    assert_eq!(write_file_if(s(&new), "x", &mut || false), Ok(false));
    assert!(!new.exists());
    assert_eq!(write_file_if(s(&new), "x", &mut || true), Ok(true));
    assert_eq!(read(&new), "x");
}

/// No room at any of the three steps that otherwise lead to writing in
/// place: an error, and the file whole as it was. Any other failure there
/// writes in place, as before.
#[test]
fn a_full_disk_at_any_step_never_empties_the_file() {
    for step in [Step::Make, Step::Same, Step::Place] {
        for (why, full) in [(ErrorKind::StorageFull, true), (ErrorKind::QuotaExceeded, true), (ErrorKind::PermissionDenied, false)] {
            let d = Dir::new();
            let f = d.file("notes.md", "one");
            hook::set(move |s, _| if s == step { Err(why.into()) } else { Ok(()) });
            let r = write_file(s(&f), "two");
            hook::none();
            assert_eq!(r.is_err(), full, "{step:?} {why:?}: {r:?}");
            assert_eq!(read(&f), if full { "one" } else { "two" }, "{step:?} {why:?}");
            assert_eq!(d.names(), ["notes.md"], "{step:?} {why:?}");
        }
    }
}

/// A temp name that is taken isn't touched and isn't the end of it: another
/// name is tried, and the file is still replaced in one step.
#[test]
fn a_taken_temp_name_is_left_alone_and_another_is_tried() {
    let d = Dir::new();
    let f = d.file("notes.md", "one");
    let taken = d.file(".taken.tmp", "somebody's");
    let mut first = Some(taken.clone());
    hook::set_name(move |own| first.take().unwrap_or(own));
    let placed = std::rc::Rc::new(std::cell::Cell::new(false));
    let saw = placed.clone();
    hook::set(move |s, _| {
        saw.set(saw.get() || s == Step::Place);
        Ok(())
    });
    let r = write_file(s(&f), "two");
    hook::none();
    assert_eq!(r, Ok(()));
    assert!(placed.get(), "not in place");
    assert_eq!((read(&f).as_str(), read(&taken).as_str()), ("two", "somebody's"));
    assert_eq!(d.names(), [".taken.tmp", "notes.md"]);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt as _, PermissionsExt as _};

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).expect("meta").mode() & 0o7777
    }

    #[test]
    fn mode_and_owner_stay_and_the_file_is_replaced() {
        let d = Dir::new();
        for m in [0o600, 0o640, 0o755, 0o664] {
            let f = d.file("run.sh", "one");
            fs::set_permissions(&f, fs::Permissions::from_mode(m)).expect("mode");
            let was = fs::metadata(&f).expect("meta");
            write_file(s(&f), "two").expect("save");
            let now = fs::metadata(&f).expect("meta");
            assert_eq!((mode(&f), now.uid(), now.gid()), (m, was.uid(), was.gid()), "{m:o}");
            assert_ne!(now.ino(), was.ino(), "in one step, not in place");
            assert_eq!(read(&f), "two");
        }
        assert_eq!(d.names(), ["run.sh"]);
    }

    /// From its first moment the temp file of an existing file is this
    /// user's alone; a new file has the mode any new file has.
    #[test]
    fn the_temp_file_is_private_until_it_has_the_files_own_mode() {
        let d = Dir::new();
        for m in [0o600, 0o644] {
            let f = d.file("secret.md", "one");
            fs::set_permissions(&f, fs::Permissions::from_mode(m)).expect("mode");
            let seen = std::rc::Rc::new(std::cell::Cell::new(0));
            let saw = seen.clone();
            hook::set(move |s, temp| {
                if s == Step::Same {
                    saw.set(mode(temp));
                }
                Ok(())
            });
            let r = write_file(s(&f), "two");
            hook::none();
            assert_eq!(r, Ok(()));
            assert_eq!(seen.get(), 0o600, "{:o} for a file of mode {m:o}", seen.get());
            assert_eq!(mode(&f), m);
        }
        let usual = mode(&d.file("usual.md", "x"));
        write_file(s(&d.0.join("new.md")), "x").expect("save");
        assert_eq!(mode(&d.0.join("new.md")), usual);
    }

    /// A link (also one in another folder, also one to nothing yet) stays a
    /// link; its target gets the text.
    #[test]
    fn a_link_is_followed_never_replaced() {
        let d = Dir::new();
        fs::create_dir(d.0.join("real")).expect("dir");
        let f = d.file("real/notes.md", "one");
        let link = d.0.join("link.md");
        symlink("real/notes.md", &link).expect("link");
        write_file(s(&link), "two").expect("save");
        assert!(fs::symlink_metadata(&link).expect("meta").file_type().is_symlink());
        assert_eq!(read(&f), "two");
        let dangling = d.0.join("later.md");
        symlink("real/later.md", &dangling).expect("link");
        write_file(s(&dangling), "three").expect("save");
        assert!(fs::symlink_metadata(&dangling).expect("meta").file_type().is_symlink());
        assert_eq!(read(&d.0.join("real/later.md")), "three");
    }

    #[test]
    fn a_file_with_other_hard_links_is_written_in_place() {
        let d = Dir::new();
        let f = d.file("a.md", "one");
        fs::hard_link(&f, d.0.join("b.md")).expect("link");
        write_file(s(&f), "two").expect("save");
        assert_eq!(read(&d.0.join("b.md")), "two", "both names are still one file");
        assert_eq!(fs::metadata(&f).expect("meta").nlink(), 2);
        assert_eq!(d.names(), ["a.md", "b.md"]);
    }

    /// Root may write anything, so these two say nothing for it.
    fn is_root() -> bool {
        // SAFETY: no arguments, no state.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn a_folder_nothing_may_be_made_in_and_a_read_only_file() {
        assert!(!is_root(), "run as an ordinary user: root may write anything");
        let d = Dir::new();
        fs::create_dir(d.0.join("shut")).expect("dir");
        let f = d.file("shut/notes.md", "one");
        fs::set_permissions(d.0.join("shut"), fs::Permissions::from_mode(0o555)).expect("mode");
        let r = write_file(s(&f), "two");
        fs::set_permissions(d.0.join("shut"), fs::Permissions::from_mode(0o755)).expect("mode");
        assert_eq!(r, Ok(()), "in place, as before");
        assert_eq!(read(&f), "two");
        fs::set_permissions(&f, fs::Permissions::from_mode(0o444)).expect("mode");
        assert_eq!(write_file(s(&f), "three"), Err("Permission denied".to_string()), "a new file beside it is no way round");
        assert_eq!(read(&f), "two");
    }

    /// A full disk (here: a limit on the size of files): an error, the file
    /// whole as it was, nothing left beside it. In a child, because the limit
    /// is the process's.
    #[test]
    fn a_save_that_does_not_fit_leaves_the_file_whole() {
        const CHILD: &str = "K2_TEST_REPLACE_FULL";
        if let Ok(f) = std::env::var(CHILD) {
            let lim = libc::rlimit { rlim_cur: 4096, rlim_max: 4096 };
            // SAFETY: a plain struct; this process does nothing else.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &lim), 0);
            }
            assert!(write_file(&f, &"x".repeat(1 << 20)).is_err(), "it can't fit");
            return;
        }
        let d = Dir::new();
        let f = d.file("notes.md", "one");
        let out = std::process::Command::new(std::env::current_exe().expect("exe"))
            .args(["--exact", "fs_replace::tests::unix::a_save_that_does_not_fit_leaves_the_file_whole", "--nocapture"])
            .env(CHILD, &f)
            .output()
            .expect("child");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!((read(&f).as_str(), d.names()), ("one", vec!["notes.md".to_string()]));
    }

    /// A tag or note other programs keep on the file goes along.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn extended_attributes_stay() {
        let d = Dir::new();
        let f = d.file("notes.md", "one");
        let (path, name) = (std::ffi::CString::new(s(&f)).expect("path"), c"user.k2test");
        let mut got = [0u8; 16];
        // SAFETY: C strings and buffers of the lengths given.
        unsafe {
            #[cfg(target_os = "macos")]
            let set = libc::setxattr(path.as_ptr(), name.as_ptr(), b"kept".as_ptr().cast(), 4, 0, 0);
            #[cfg(target_os = "linux")]
            let set = libc::setxattr(path.as_ptr(), name.as_ptr(), b"kept".as_ptr().cast(), 4, 0);
            assert_eq!(set, 0, "this disk keeps attributes: {}", io::Error::last_os_error());
        }
        let was = fs::metadata(&f).expect("meta").ino();
        write_file(s(&f), "two").expect("save");
        assert_ne!(fs::metadata(&f).expect("meta").ino(), was, "in one step");
        let n = unsafe {
            #[cfg(target_os = "macos")]
            let n = libc::getxattr(path.as_ptr(), name.as_ptr(), got.as_mut_ptr().cast(), got.len(), 0, 0);
            #[cfg(target_os = "linux")]
            let n = libc::getxattr(path.as_ptr(), name.as_ptr(), got.as_mut_ptr().cast(), got.len());
            n
        };
        assert_eq!(got.get(..n.max(0) as usize), Some(&b"kept"[..]));
    }
}
