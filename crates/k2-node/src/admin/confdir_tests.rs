//! As a normal user, who stands in for root; a changed mode stands in for
//! the ACL (`tests/config_dir_linux.rs` has the real one, as root).

use std::cell::RefCell;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::PathBuf;

use super::*;

const HUMAN: u32 = 4242;

fn who() -> Owners {
    // SAFETY: always succeed.
    unsafe { Owners { root: libc::geteuid(), group: libc::getegid() } }
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

fn chmod(p: &Path, m: u32) {
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
}

/// <tmp>/etc (writable by root only) and a separate file outside it.
fn rig(tag: &str) -> (PathBuf, PathBuf) {
    let base = crate::util::temp_dir(tag);
    std::fs::create_dir(base.join("etc")).unwrap();
    chmod(&base.join("etc"), 0o755);
    std::fs::write(base.join("external"), "outside-data").unwrap();
    chmod(&base.join("external"), 0o600);
    (base.join("etc/k2-node"), base.join("external"))
}

fn text(name: &str) -> String {
    format!("# first {name}\n")
}

/// Runs it with an ACL that notes (entry, inode) and changes the open file.
fn run(dir: &Path, human: Option<u32>) -> (Result<bool, String>, Vec<(String, u64)>) {
    let seen = RefCell::new(Vec::new());
    let acl = |fd: &OwnedFd, e: &str| {
        let f = std::fs::File::from(fd.try_clone().unwrap());
        let m = f.metadata().unwrap();
        seen.borrow_mut().push((e.to_string(), m.ino()));
        if m.is_file() {
            f.set_permissions(std::fs::Permissions::from_mode(0o666)).unwrap();
            f.set_permissions(std::fs::Permissions::from_mode(0o664)).unwrap();
        }
        Ok(())
    };
    let r = prepare(dir, who(), &text, human, &acl);
    (r, seen.into_inner())
}

fn ino(p: &Path) -> u64 {
    std::fs::metadata(p).unwrap().ino()
}

#[test]
fn a_first_install_makes_the_folder_and_the_shared_files() {
    let (dir, _) = rig("confdir-first");
    assert_eq!(run(&dir, None), (Ok(false), vec![]));
    assert_eq!((mode(&dir) & 0o777, std::fs::metadata(&dir).unwrap().gid()), (0o775, who().group));
    for f in SHARED {
        assert_eq!((std::fs::read_to_string(dir.join(f)).unwrap(), mode(&dir.join(f))), (text(f), 0o664));
    }
    let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 2, "root's files come later, no temp file stays: {names:?}");
}

#[test]
fn a_second_run_keeps_the_files_and_gives_the_new_person_access() {
    let (dir, _) = rig("confdir-second");
    let want = |uid: u32| vec![(format!("u:{uid}:rwx"), ino(&dir)), (format!("u:{uid}:rw"), ino(&dir.join("policy.toml"))), (format!("u:{uid}:rw"), ino(&dir.join("control.toml")))];
    let first = run(&dir, Some(HUMAN));
    assert_eq!(first, (Ok(true), want(HUMAN)));
    std::fs::write(dir.join("policy.toml"), "max_parallel = 2\n").unwrap();
    for f in ROOTS {
        std::fs::write(dir.join(f), "x = 1\n").unwrap();
        chmod(&dir.join(f), 0o644);
    }
    assert_eq!(run(&dir, Some(HUMAN + 1)), (Ok(true), want(HUMAN + 1)), "another --human");
    assert_eq!(std::fs::read_to_string(dir.join("policy.toml")).unwrap(), "max_parallel = 2\n", "what is there stays");
    // Without the acl tools: the group's way, no error.
    assert_eq!(prepare(&dir, who(), &text, Some(HUMAN), &|_, _| Err("no setfacl".into())), Ok(false));
}

#[test]
fn a_link_at_any_name_there_stops_it_and_what_it_leads_to_is_untouched() {
    for name in SHARED.iter().chain(ROOTS).chain(&["servers.toml", "a note"]) {
        for there in [true, false] {
            let (dir, external) = rig("confdir-link");
            run(&dir, None).0.unwrap();
            let _ = std::fs::remove_file(dir.join(name));
            let to = if there { external.clone() } else { external.with_file_name("new") };
            symlink(&to, dir.join(name)).unwrap();
            let (r, acls) = run(&dir, Some(HUMAN));
            let e = r.unwrap_err();
            assert!(e.contains(&format!("{name} is a link")) && e.contains("sudo mv"), "{e}");
            assert_eq!((acls, mode(&external)), (vec![], 0o600), "{name}: no right given to anything");
            assert!(!external.with_file_name("new").exists(), "{name}: nothing made through the link");
            assert_eq!(std::fs::read_to_string(&external).unwrap(), "outside-data");
        }
    }
}

#[test]
fn a_file_swapped_after_the_look_keeps_its_rights() {
    let (dir, external) = rig("confdir-swap");
    run(&dir, None).0.unwrap();
    let was = ino(&dir.join("policy.toml"));
    let swapped = RefCell::new(Vec::new());
    let acl = |fd: &OwnedFd, _: &str| {
        // At the first right given, every name leads to the file outside.
        if swapped.borrow().is_empty() {
            for f in SHARED {
                std::fs::rename(dir.join(f), dir.join(format!("{f}.was"))).unwrap();
                symlink(&external, dir.join(f)).unwrap();
            }
        }
        let f = std::fs::File::from(fd.try_clone().unwrap());
        swapped.borrow_mut().push(f.metadata().unwrap().ino());
        if f.metadata().unwrap().is_file() {
            f.set_permissions(std::fs::Permissions::from_mode(0o666)).unwrap();
        }
        Ok(())
    };
    prepare(&dir, who(), &text, Some(HUMAN), &acl).unwrap();
    assert_eq!(mode(&external), 0o600, "the file outside keeps its mode");
    assert_eq!((swapped.borrow()[1], mode(&dir.join("policy.toml.was"))), (was, 0o666), "the one looked at got the right");
}

#[test]
fn what_isnt_as_root_makes_it_stops_it() {
    let (dir, external) = rig("confdir-other");
    run(&dir, None).0.unwrap();
    let refused = |what: &str, name: &str| {
        let e = run(&dir, Some(HUMAN)).0.unwrap_err();
        assert!(e.contains(what) && e.contains(name), "{e}");
        let _ = std::fs::remove_file(dir.join(name)).or_else(|_| std::fs::remove_dir(dir.join(name)));
        run(&dir, None).0.unwrap();
    };
    // A second name of a file from elsewhere, also for root's files.
    for name in ["policy.toml", ADMIN_FILE, "servers-stop.toml"] {
        let _ = std::fs::remove_file(dir.join(name));
        std::fs::hard_link(&external, dir.join(name)).unwrap();
        refused("has 2 names", name);
    }
    // A root-owned file with unexpected permissions.
    std::fs::remove_file(dir.join("control.toml")).unwrap();
    std::fs::write(dir.join("control.toml"), "x").unwrap();
    chmod(&dir.join("control.toml"), 0o600);
    refused("is root's, but not as", "control.toml");
    // Root's own word that others may write.
    std::fs::write(dir.join(JOBS_FILE), "x").unwrap();
    chmod(&dir.join(JOBS_FILE), 0o664);
    refused("writable by root only", JOBS_FILE);
    // Files of the group's own and folders are nobody's business here.
    std::fs::write(dir.join("servers.toml"), "x").unwrap();
    std::fs::create_dir(dir.join("old")).unwrap();
    run(&dir, None).0.unwrap();
    std::fs::create_dir(dir.join(ADMIN_FILE)).unwrap();
    refused("isn't a plain file", ADMIN_FILE);
    // A pipe never makes it wait.
    std::fs::remove_file(dir.join("policy.toml")).unwrap();
    let c = CString::new(dir.join("policy.toml").as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid C string.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    refused("isn't a plain file", "policy.toml");
}

#[test]
fn the_folder_itself_is_a_plain_one_in_a_folder_of_roots() {
    let (dir, external) = rig("confdir-dir");
    let out = external.with_file_name("outside");
    std::fs::create_dir(&out).unwrap();
    chmod(&out, 0o700);
    symlink(&out, &dir).unwrap();
    assert!(run(&dir, Some(HUMAN)).0.unwrap_err().contains("must be a plain folder"));
    assert_eq!((mode(&out), std::fs::read_dir(&out).unwrap().count()), (0o700, 0));
    std::fs::remove_file(&dir).unwrap();
    chmod(dir.parent().unwrap(), 0o775);
    assert!(run(&dir, None).0.unwrap_err().contains("writable by root only"));
    chmod(dir.parent().unwrap(), 0o755);
    run(&dir, None).0.unwrap();
    let other = Owners { root: who().root + 1, ..who() };
    assert!(prepare(&dir, other, &text, None, &|_, _| Ok(())).is_err(), "somebody else's");
}

/// Both readers of these files, as root: a second name is refused before
/// anything is read, and so is a file that is too large.
#[test]
fn a_file_with_a_second_name_is_not_read() {
    let (dir, external) = rig("confdir-read");
    run(&dir, None).0.unwrap();
    let p = dir.join(ADMIN_FILE);
    std::fs::hard_link(&external, &p).unwrap();
    let root = Some(who().root);
    let trusted = |root| crate::admin::jobs::read_trusted_of(&p, root).map_err(|e| e.to_string());
    let shared = |as_root| crate::util::read_checked(&p, 1024, as_root, |_| Ok(())).map_err(|e| e.to_string());
    for got in [trusted(root), shared(true)] {
        let e = got.unwrap_err();
        assert!(e.contains("admin.toml has more than one name") && e.contains("ls -li") && !e.contains("outside-data"), "{e}");
    }
    assert_eq!((trusted(None).unwrap().as_str(), shared(false).unwrap().as_str()), ("outside-data", "outside-data"), "anyone else reads what they may");
    std::fs::remove_file(&p).unwrap();
    std::fs::write(&p, "x = 1\n").unwrap();
    chmod(&p, 0o644);
    assert_eq!(trusted(root).unwrap(), "x = 1\n");
    assert!(crate::admin::jobs::read_trusted_of(&p, Some(who().root + 1)).unwrap_err().to_string().contains("must be root's"));
    chmod(&p, 0o664);
    assert!(trusted(root).unwrap_err().contains("writable by root only"));
    chmod(&p, 0o644);
    std::fs::write(&p, vec![b'#'; crate::util::READ_REGULAR_MAX as usize + 1]).unwrap();
    assert!(trusted(root).unwrap_err().contains("is larger than"));
}

/// The file, the line's number and what to do; never what stands there.
#[test]
fn an_error_names_the_file_and_the_line_and_quotes_nothing() {
    let (dir, _) = rig("confdir-quote");
    run(&dir, None).0.unwrap();
    for text in ["\n\nmarker-word\n", "\n\nmarker-word = \"marker-word\"\n", "\n\nmarker = \"marker-word\n"] {
        for f in ROOTS {
            std::fs::write(dir.join(f), text).unwrap();
            chmod(&dir.join(f), 0o644);
        }
        let said = [
            crate::admin::config::read(&dir.join(ADMIN_FILE)).map(|_| ()).unwrap_err(),
            crate::admin::jobs::read_jobs_file(&dir).map(|_| ()).unwrap_err(),
            crate::admin::gpu::read_gpu_file(&dir).map(|_| ()).unwrap_err(),
        ];
        for (e, f) in said.iter().zip([ADMIN_FILE, JOBS_FILE, "gpu.toml"]) {
            assert!(e.contains(&format!("{f} doesn't parse (line 3)")) && e.contains("sudo k2-node setup") && !e.contains("marker"), "{e}");
        }
    }
}
