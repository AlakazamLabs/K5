//! A path of a folder, links followed: inside it or not.

use super::*;

struct Dirs {
    top: PathBuf,
    ws: PathBuf,
    out: PathBuf,
}

fn dirs(tag: &str) -> Dirs {
    let top = crate::test_env::unique_temp_path(tag);
    std::fs::create_dir_all(top.join("ws/real")).unwrap();
    std::fs::create_dir_all(top.join("out")).unwrap();
    let top = dunce::canonicalize(top).unwrap();
    Dirs { ws: top.join("ws"), out: top.join("out"), top }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

#[test]
fn a_plain_path_is_where_it_says() {
    let d = dirs("inside-plain");
    std::fs::write(d.ws.join("real/a.txt"), "a").unwrap();
    let p = place(&d.ws, &d.ws.join("real/a.txt"), Links::Inside).unwrap();
    assert_eq!((p.rel.as_path(), p.there), (Path::new("real/a.txt"), true));
    assert_eq!(p.text(10).unwrap().as_deref(), Some("a"));
    let p = place(&d.ws, &d.ws.join("new/b/c.txt"), Links::Inside).unwrap();
    assert_eq!((p.rel.as_path(), p.there), (Path::new("new/b/c.txt"), false));
    assert_eq!(p.text(10), Ok(None));
    assert!(place(&d.ws, &d.out.join("x"), Links::Inside).unwrap_err().starts_with("it leads outside "));
    assert!(place(&d.ws, &d.ws.join("new/../../out/x"), Links::Inside).is_err(), "no way up");
}

#[cfg(unix)]
#[test]
fn a_link_is_followed_inside_and_refused_outside() {
    use std::os::unix::fs::symlink;
    let d = dirs("inside-links");
    std::fs::write(d.ws.join("real/a.txt"), "a").unwrap();
    std::fs::write(d.out.join("a.txt"), "out").unwrap();
    symlink("real", d.ws.join("in")).unwrap();
    symlink(d.ws.join("real/a.txt"), d.ws.join("in.txt")).unwrap();
    symlink(&d.out, d.ws.join("leads-out")).unwrap();
    symlink(d.out.join("a.txt"), d.ws.join("out.txt")).unwrap();
    symlink(d.out.join("gone.txt"), d.ws.join("dangling.txt")).unwrap();
    symlink(d.out.join("gone"), d.ws.join("dangling")).unwrap();
    for (name, rel, there) in [("in/a.txt", "real/a.txt", true), ("in.txt", "real/a.txt", true), ("in/new/b.txt", "real/new/b.txt", false)] {
        let p = place(&d.ws, &d.ws.join(name), Links::Inside).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((p.rel.as_path(), p.there), (Path::new(rel), there), "{name}");
    }
    for name in ["leads-out/a.txt", "leads-out/new.txt", "leads-out/new/b.txt", "out.txt"] {
        assert!(place(&d.ws, &d.ws.join(name), Links::Inside).unwrap_err().starts_with("it leads outside "), "{name}");
    }
    for name in ["dangling.txt", "dangling/b.txt"] {
        assert_eq!(place(&d.ws, &d.ws.join(name), Links::Inside).unwrap_err(), "a link in its path leads nowhere", "{name}");
    }
}

/// Where nobody is held to the folder: another disk, and the same file is
/// written; never a file with a second name, the product's own folder, nor
/// another workspace's that is held to it.
#[cfg(unix)]
#[test]
fn a_link_may_lead_anywhere_but_to_the_products_own_folder() {
    use std::os::unix::fs::symlink;
    let home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let d = dirs("inside-anywhere");
    std::fs::write(d.out.join("a.txt"), "out").unwrap();
    symlink(&d.out, d.ws.join("leads-out")).unwrap();
    symlink(d.out.join("gone"), d.ws.join("dangling")).unwrap();
    let at = |name: &str| place(&d.ws, &d.ws.join(name), Links::Anywhere);
    let p = at("leads-out/a.txt").unwrap();
    assert_eq!((p.root.as_path(), p.rel.as_path(), p.there), (d.out.as_path(), Path::new("a.txt"), true));
    assert_eq!(p.text(10).unwrap().as_deref(), Some("out"));
    let ino = |p: &Path| std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(p).unwrap());
    let was = ino(&d.out.join("a.txt"));
    assert_eq!((p.edit("other", "new"), p.edit("out", "new")), (Ok(false), Ok(true)));
    assert_eq!((std::fs::read_to_string(d.out.join("a.txt")).unwrap().as_str(), ino(&d.out.join("a.txt"))), ("new", was), "the same file");
    std::fs::hard_link(d.out.join("a.txt"), d.out.join("second.txt")).unwrap();
    assert!(p.text(10).is_err() && p.edit("new", "x").is_err(), "a second name");
    std::fs::remove_file(d.out.join("second.txt")).unwrap();
    let p = at("leads-out/x/b.txt").unwrap();
    assert_eq!((p.root.as_path(), p.rel.as_path(), p.there), (d.out.as_path(), Path::new("x/b.txt"), false));
    assert!(confined_fs::write_new_file(&p.root, &p.rel, b"b").unwrap() && d.out.join("x/b.txt").is_file());
    assert_eq!(at("dangling/b.txt").unwrap_err(), "a link in its path leads nowhere");
    let own = crate::paths::k2_home();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("settings.json"), "{}").unwrap();
    symlink(&own, d.ws.join("own")).unwrap();
    for name in ["own/settings.json", "own/new.json"] {
        let e = at(name).unwrap_err();
        assert!(e.contains("own folder"), "{name}: {e}");
    }
    for (mode, open) in [("fence", false), ("off", true)] {
        crate::db::shared()
            .lock()
            .execute("INSERT OR REPLACE INTO projects (id, name, path, isolation_mode) VALUES ('w-out', 'w-out', ?1, ?2)", rusqlite::params![d.out.to_string_lossy(), mode])
            .unwrap();
        for name in ["leads-out/a.txt", "leads-out/new.txt"] {
            assert_eq!(at(name).is_ok(), open, "{mode} {name}: {:?}", at(name));
        }
    }
    drop(home);
}

/// A folder swapped for a link after the look isn't followed.
#[cfg(unix)]
#[test]
fn a_folder_swapped_after_the_look_is_not_followed() {
    let d = dirs("inside-swap");
    std::fs::write(d.ws.join("real/a.txt"), "a").unwrap();
    std::fs::write(d.out.join("a.txt"), "out").unwrap();
    let old = place(&d.ws, &d.ws.join("real/a.txt"), Links::Inside).unwrap();
    let new = place(&d.ws, &d.ws.join("real/b.txt"), Links::Inside).unwrap();
    std::fs::rename(d.ws.join("real"), d.ws.join("was")).unwrap();
    std::os::unix::fs::symlink(&d.out, d.ws.join("real")).unwrap();
    assert!(old.text(10).is_err());
    assert!(confined_fs::write_new_file(&new.root, &new.rel, b"x").is_err());
    assert!(!d.out.join("b.txt").exists());
}

/// What stands at the file's name when it is edited is checked once it is
/// open: a link, or a pipe that nobody reads, is left as it is.
#[cfg(unix)]
#[test]
fn a_file_swapped_before_the_edit_is_left_alone() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let d = dirs("inside-edit-swap");
    let theirs = d.out.join("theirs.txt");
    std::fs::write(&theirs, "same").unwrap();
    std::os::unix::fs::symlink(&d.out, d.ws.join("leads-out")).unwrap();
    for (name, links) in [("leads-out/a.txt", Links::Anywhere), ("real/a.txt", Links::Inside)] {
        let at = d.ws.join(name);
        std::fs::write(&at, "same").unwrap();
        let p = place(&d.ws, &at, links).unwrap();
        std::fs::remove_file(&at).unwrap();
        std::os::unix::fs::symlink(&theirs, &at).unwrap();
        assert!(p.edit("same", "new").is_err(), "{name}: a link");
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "same", "{name}");
        std::fs::remove_file(&at).unwrap();
        let c = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(p.edit("same", "new")));
        let r = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| panic!("{name}: it waits on a pipe"));
        assert!(r.is_err(), "{name}: a pipe");
        std::fs::remove_file(&at).unwrap();
    }
}

/// A held workspace nested in another: a link into it isn't followed, held
/// or not the one around it.
#[cfg(unix)]
#[test]
fn a_held_workspace_nested_in_the_folder_is_closed() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let d = dirs("inside-nested");
    std::fs::create_dir_all(d.ws.join("inner")).unwrap();
    std::fs::write(d.ws.join("inner/a.txt"), "a").unwrap();
    std::os::unix::fs::symlink("inner", d.ws.join("in")).unwrap();
    for (top, inner, links, open) in [
        ("off", "fence", Links::Anywhere, false),
        ("off", "off", Links::Anywhere, true),
        ("fence", "fence", Links::Inside, false),
        ("off", "fence", Links::Inside, false),
        ("fence", "off", Links::Inside, true),
    ] {
        for (id, path, mode) in [("w-top", d.ws.clone(), top), ("w-in", d.ws.join("inner"), inner)] {
            crate::db::shared()
                .lock()
                .execute("INSERT OR REPLACE INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, ?3)", rusqlite::params![id, path.to_string_lossy(), mode])
                .unwrap();
        }
        for name in ["in/a.txt", "in/new.txt"] {
            let p = place(&d.ws, &d.ws.join(name), links);
            assert_eq!(p.is_ok(), open, "{top}/{inner} {links:?} {name}: {p:?}");
        }
    }
}

/// A file with a second name is refused with its way out, held or not.
#[cfg(unix)]
#[test]
fn a_second_name_is_said_with_its_way_out() {
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let d = dirs("inside-second");
    std::fs::write(d.ws.join("real/a.txt"), "a").unwrap();
    std::fs::hard_link(d.ws.join("real/a.txt"), d.ws.join("real/b.txt")).unwrap();
    for links in [Links::Inside, Links::Anywhere] {
        let p = place(&d.ws, &d.ws.join("real/a.txt"), links).unwrap();
        for e in [p.text(10).unwrap_err(), p.edit("a", "b").unwrap_err()] {
            assert!(e.contains(own_file::SECOND_NAME), "{links:?}: {e}");
        }
    }
}
