//! The steps themselves.

use super::*;
use std::cell::Cell;

thread_local! {
    /// What the tests trash goes the way it does for a person.
    pub(super) static KEEP: Cell<bool> = const { Cell::new(false) };
}

struct Ws {
    top: PathBuf,
    _db: crate::db::TestDbGuard,
}

impl Drop for Ws {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.top);
    }
}

impl Ws {
    fn new(mode: &str) -> Ws {
        let db = crate::db::scoped_for_test();
        let top = std::env::temp_dir().join(format!("k2-moves-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(top.join("ws/.k2")).unwrap();
        let conn = crate::db::shared();
        conn.lock()
            .execute(
                "INSERT INTO projects (id, name, path, isolation_mode) VALUES ('w', 'w', ?1, ?2)",
                [&*top.join("ws").to_string_lossy(), mode],
            )
            .unwrap();
        Ws { top, _db: db }
    }
    fn p(&self) -> String {
        self.top.join("ws").to_string_lossy().into_owned()
    }
    fn at(&self, rel: &str) -> PathBuf {
        self.top.join(rel)
    }
    fn put(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.at(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        p
    }
    fn is(&self, rel: &str, text: &str) -> bool {
        fs::read_to_string(self.at(rel)).is_ok_and(|t| t == text)
    }
}

#[test]
fn a_move_replaces_nothing_unless_it_is_meant_to() {
    for mode in ["off", "fence"] {
        let w = Ws::new(mode);
        let (a, b) = (w.put("ws/.k2/a.md", "a"), w.put("ws/.k2/b.md", "b"));
        assert!(take(&w.p(), &a, &b).unwrap_err().contains("something has that name"));
        assert!(w.is("ws/.k2/a.md", "a") && w.is("ws/.k2/b.md", "b"));
        assert_eq!(free(&b), w.at("ws/.k2/b.md-2"));
        assert_eq!(free(&w.at("ws/.k2/c.md")), w.at("ws/.k2/c.md"));
        take(&w.p(), &a, &w.at("ws/.k2/new/deep/a.md")).unwrap();
        assert!(w.is("ws/.k2/new/deep/a.md", "a") && !a.exists());
        take_over(&w.p(), &w.at("ws/.k2/new/deep/a.md"), &b).unwrap();
        assert!(w.is("ws/.k2/b.md", "a"));
        assert!(take(&w.p(), &w.at("ws/.k2/none"), &w.at("ws/.k2/x")).is_err());
        assert!(take(&w.p(), &b, &w.at("beside.md")).is_err(), "out of the workspace");
        assert!(w.is("ws/.k2/b.md", "a") && !w.at("beside.md").exists());
    }
}

/// A link to a folder: on Windows a junction, which needs no rights.
fn link(to: PathBuf, at: PathBuf) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).unwrap();
    #[cfg(windows)]
    crate::workspace::agent::old_folder_windows_tests::junction(&at, &to);
}

#[test]
fn a_link_on_the_way() {
    for mode in ["off", "fence"] {
        let w = Ws::new(mode);
        let held = mode == "fence";
        w.put("out/a.md", "theirs");
        w.put("out/tree/deep/b.md", "theirs");
        let mine = w.put("ws/.k2/mine.md", "mine");
        link(w.at("out"), w.at("ws/.k2/out"));

        // Nothing is taken from there or replaced there, whoever asks.
        assert!(take(&w.p(), &w.at("ws/.k2/out/a.md"), &w.at("ws/.k2/x.md")).is_err());
        assert!(take_over(&w.p(), &mine, &w.at("ws/.k2/out/a.md")).is_err());
        assert!(trash(&w.p(), &w.at("ws/.k2/out/a.md")).is_err());
        assert!(drop_empty(&w.p(), &w.at("ws/.k2/out/tree")).is_err());
        assert!(w.is("out/a.md", "theirs") && w.is("ws/.k2/mine.md", "mine"));

        // Put or removed there: by the rule for a workspace's own files.
        assert_eq!(take(&w.p(), &mine, &w.at("ws/.k2/out/new/mine.md")).is_err(), held);
        assert_eq!(w.at("out/new/mine.md").exists(), !held);
        assert_eq!(drop_made(&w.p(), &w.at("ws/.k2/out/tree")).is_err(), held);
        assert_eq!(w.at("out/tree/deep/b.md").exists(), held);

        // A link is removed as a link, in a tree too, and moved as one.
        w.put("ws/.k2/made/sub/x.md", "x");
        link(w.at("out"), w.at("ws/.k2/made/sub/link"));
        drop_made(&w.p(), &w.at("ws/.k2/made")).unwrap();
        assert!(!w.at("ws/.k2/made").exists() && w.is("out/a.md", "theirs"));
        take(&w.p(), &w.at("ws/.k2/out"), &w.at("ws/.k2/moved")).unwrap();
        assert!(w.at("ws/.k2/moved").is_symlink());
        drop_made(&w.p(), &w.at("ws/.k2/moved")).unwrap();
        assert!(!taken(&w.at("ws/.k2/moved")) && w.is("out/a.md", "theirs"));
    }
}

/// The rename a move is made of never replaces: a file, an empty folder or a
/// link that has the name by then stays.
#[test]
fn a_rename_to_a_new_name_replaces_nothing() {
    let w = Ws::new("off");
    let a = w.put("ws/.k2/a.md", "a");
    fs::create_dir_all(w.at("ws/.k2/from")).unwrap();
    w.put("ws/.k2/file.md", "theirs");
    fs::create_dir_all(w.at("ws/.k2/empty")).unwrap();
    fs::create_dir_all(w.at("there")).unwrap();
    link(w.at("there"), w.at("ws/.k2/link"));
    let dot = Folder::open(&w.at("ws/.k2")).unwrap();
    for taken in ["file.md", "empty", "link"] {
        for from in ["a.md", "from"] {
            let e = dot.rename_new_to(from.as_ref(), &dot, taken.as_ref()).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::AlreadyExists, "{from} to {taken}: {e}");
            // `take` has no other look at the name than this one.
            assert!(take(&w.p(), &w.at("ws/.k2").join(from), &w.at("ws/.k2").join(taken)).unwrap_err().contains("something has that name"));
        }
    }
    assert!(w.is("ws/.k2/file.md", "theirs") && a.is_file() && w.at("ws/.k2/from").is_dir());
    assert_eq!(dot.kind("empty".as_ref()).unwrap(), Some(Kind::Folder));
    assert_eq!(dot.kind("link".as_ref()).unwrap(), Some(Kind::Link));
    dot.rename_new_to("a.md".as_ref(), &dot, "b.md".as_ref()).unwrap();
    assert!(w.is("ws/.k2/b.md", "a"));
}

#[test]
fn a_new_name_is_one_plain_name_that_nothing_has() {
    for mode in ["off", "fence"] {
        let w = Ws::new(mode);
        let a = w.put("ws/.k2/a.md", "a");
        w.put("ws/.k2/b.md", "b");
        let outside = w.at("outside.md");
        for new in ["../a.md", "../../outside.md", "x/a.md", "", ".", "..", "a.md/", &*outside.to_string_lossy()] {
            assert!(call(&w.p(), &a, new).unwrap_err().contains("plain name"), "{new}");
        }
        assert!(call(&w.p(), &a, "b.md").unwrap_err().contains("something has that name"));
        assert!(w.is("ws/.k2/a.md", "a") && w.is("ws/.k2/b.md", "b") && !outside.exists());
        call(&w.p(), &a, "c.md").unwrap();
        assert!(w.is("ws/.k2/c.md", "a"));
        // Not behind a link, whoever asks.
        w.put("out/a.md", "theirs");
        link(w.at("out"), w.at("ws/.k2/out"));
        assert!(call(&w.p(), &w.at("ws/.k2/out/a.md"), "b.md").is_err());
        assert!(w.is("out/a.md", "theirs"));
    }
}

/// A path that goes up is refused before a folder is made for it.
#[test]
fn a_path_that_goes_up_makes_nothing() {
    let w = Ws::new("fence");
    let a = w.put("ws/.k2/a.md", "a");
    assert!(take(&w.p(), &a, &w.at("ws/.k2/new/../b.md")).is_err());
    assert!(!w.at("ws/.k2/new").exists() && a.is_file());
}

/// The names of a folder: all, and only of the workspace's own.
#[test]
fn a_list_is_the_workspaces_own() {
    let w = Ws::new("off");
    w.put("ws/.k2/x/a.md", "a");
    w.put("ws/.k2/x/sub/b.md", "b");
    w.put("out/theirs.md", "t");
    link(w.at("out"), w.at("ws/.k2/x/link"));
    let mut names = list(&w.p(), &w.at("ws/.k2/x")).unwrap();
    names.sort();
    assert_eq!(names, [("a.md".into(), false), ("link".into(), false), ("sub".into(), true)]);
    assert!(list(&w.p(), &w.at("ws/.k2/x/link")).is_err());
    assert!(list(&w.p(), &w.at("ws/.k2/none")).is_err());
}

/// The Trash answers long after the start: by then the way to the folder is
/// another one. What goes is what was meant.
#[cfg(unix)]
#[test]
fn what_waits_for_the_trash_is_out_of_reach() {
    let home = crate::test_env::TempHome::new();
    let w = Ws::new("fence");
    w.put("ws/.k2/work/a.md", "mine");
    w.put("theirs/work/letter.md", "theirs");
    KEEP.with(|k| k.set(true));
    let stuck = home.path().join("stuck");
    fs::create_dir_all(&stuck).unwrap();
    crate::safe_delete::test_hang_trash_of(&stuck);
    let scope = crate::safe_delete::BootTrashScope::enter();
    crate::safe_delete::trash(&stuck).unwrap_err();

    let done = trash(&w.p(), &w.at("ws/.k2/work"));
    let deferred = scope.finish();
    crate::safe_delete::test_release_trash_hang(&stuck);
    fs::rename(w.at("ws/.k2"), w.at("ws/before")).unwrap();
    link(w.at("theirs"), w.at("ws/.k2"));
    let all = still_to_trash(deferred);
    KEEP.with(|k| k.set(false));
    crate::safe_delete::trash_later(all).expect("something waits").join().unwrap();

    assert!(w.is("theirs/work/letter.md", "theirs"), "what the way leads to by now stays");
    assert_eq!(done, Ok(()));
    assert!(!w.at("ws/before/work").exists(), "the folder that was meant is gone");
    let trashed = |start: &str| fs::read_dir(home.path().join(".Trash")).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(start));
    let work = trashed("work-").expect("it is in the Trash");
    assert_eq!(fs::read_to_string(work.path().join("a.md")).unwrap(), "mine");
    assert!(still_to_trash(Vec::new()).is_empty(), "nothing waits any more");
}

/// What an earlier start left on its way goes with this one.
#[test]
fn what_an_earlier_start_left_goes_to_the_trash() {
    let _home = crate::test_env::TempHome::new();
    let at = on_its_way().join("one");
    fs::create_dir_all(at.join("work")).unwrap();
    fs::create_dir_all(on_its_way().join("done")).unwrap();
    let left = still_to_trash(Vec::new());
    assert_eq!(left, [canon(&at).join("work")]);
    assert_eq!(still_to_trash(left.clone()), left, "each once");
    assert!(!on_its_way().join("done").exists());
}

/// A link has nothing to trash: it is kept in the workspace, as a link.
#[test]
fn a_link_is_put_aside() {
    let w = Ws::new("fence");
    w.put("out/a.md", "theirs");
    link(w.at("out"), w.at("ws/.k2/work"));
    trash(&w.p(), &w.at("ws/.k2/work")).unwrap();
    assert!(!taken(&w.at("ws/.k2/work")) && w.at("ws/.k2/migration/legacy/work").is_symlink());
    assert!(w.is("out/a.md", "theirs"));
}

/// A link to a folder made with `mklink /D`, and one to a file: removed as
/// links. (A junction: `a_link_on_the_way`.)
#[cfg(windows)]
#[test]
fn links_of_both_kinds_are_removed_as_links() {
    let w = Ws::new("off");
    w.put("out/a.md", "theirs");
    std::os::windows::fs::symlink_dir(w.at("out"), w.at("ws/.k2/dir")).unwrap();
    std::os::windows::fs::symlink_file(w.at("out/a.md"), w.at("ws/.k2/file")).unwrap();
    for name in ["ws/.k2/dir", "ws/.k2/file"] {
        drop_made(&w.p(), &w.at(name)).unwrap();
        assert!(!taken(&w.at(name)), "{name}");
    }
    assert!(w.is("out/a.md", "theirs"));
}

/// Two folders of one name each get to the Trash, also with something of
/// that name waiting there already. When K5's folder can't be made, nothing
/// is moved.
#[test]
fn each_folder_gets_a_place_of_its_own_on_the_way() {
    let home = crate::test_env::TempHome::new();
    let w = Ws::new("fence");
    KEEP.with(|k| k.set(true));
    fs::create_dir_all(on_its_way().join("work")).unwrap();
    fs::write(on_its_way().join("work/work"), "waits").unwrap();
    for text in ["one", "two"] {
        w.put("ws/.k2/work/a.md", text);
        trash(&w.p(), &w.at("ws/.k2/work")).unwrap();
        assert!(!w.at("ws/.k2/work").exists());
    }
    assert_eq!(fs::read_to_string(on_its_way().join("work/work")).unwrap(), "waits");
    let mut trashed: Vec<_> = fs::read_dir(home.path().join(".Trash")).unwrap().flatten().map(|e| fs::read_to_string(e.path().join("a.md")).unwrap()).collect();
    trashed.sort();
    assert_eq!(trashed, ["one", "two"]);

    fs::remove_dir_all(on_its_way()).unwrap();
    fs::write(on_its_way(), "a file where the folder goes").unwrap();
    w.put("ws/.k2/work/a.md", "three");
    let r = trash(&w.p(), &w.at("ws/.k2/work"));
    KEEP.with(|k| k.set(false));
    assert!(r.is_err());
    assert!(w.is("ws/.k2/work/a.md", "three"));
}

/// K5 is stopped after the move and before the Trash, or the Trash never
/// answers: at each start the same one item waits, until it is taken.
#[test]
fn what_was_on_its_way_when_k5_stopped_is_finished_later() {
    let home = crate::test_env::TempHome::new();
    let at = on_its_way().join("one");
    fs::create_dir_all(at.join("work")).unwrap();
    fs::write(at.join("work/a.md"), "mine").unwrap();
    for _start in 0..3 {
        assert_eq!(still_to_trash(Vec::new()).len(), 1);
    }
    crate::safe_delete::trash_later(still_to_trash(Vec::new())).expect("it waits").join().unwrap();
    let work = fs::read_dir(home.path().join(".Trash")).unwrap().flatten().next().expect("it is in the Trash");
    assert_eq!(fs::read_to_string(work.path().join("a.md")).unwrap(), "mine");
    assert!(still_to_trash(Vec::new()).is_empty() && !at.exists());
}
