//! The steps themselves.

use super::*;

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
