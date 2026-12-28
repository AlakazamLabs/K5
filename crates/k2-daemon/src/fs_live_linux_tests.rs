//! Which folders take a watch on Linux, and that whoever looks at a workspace
//! is told what they were always told. A small tree in a temp folder.

use super::linux::{left_out, spare};
use super::*;
use crate::session_events::SessionEvent;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

struct Tree(PathBuf);

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Tree {
    fn new(dirs: &[&str]) -> Tree {
        let dir = std::env::temp_dir().join(format!("k2-fslive-{}", uuid::Uuid::new_v4().simple()));
        dirs.iter().for_each(|d| std::fs::create_dir_all(dir.join(d)).expect("mkdir"));
        Tree(dunce::canonicalize(&dir).expect("canonical"))
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    /// What is watched, by names in the tree; `/` behind one with all below.
    fn plan(&self) -> Vec<String> {
        let mut out = HashMap::new();
        spare(&self.0, &self.0, &mut out);
        let name = |p: &str| Path::new(p).strip_prefix(&self.0).expect("in the tree").to_string_lossy().into_owned();
        let mut v: Vec<String> = out.iter().map(|(p, m)| name(p) + if *m == RecursiveMode::Recursive { "/" } else { "" }).collect();
        v.sort();
        v
    }
}

/// A checkout, as small as it can be.
const CHECKOUT: &[&str] = &[
    ".claude/skills/one", ".claude/worktrees/a/src", ".git/objects/ab", ".git/refs/heads", ".k2/inbox", ".worktrees/x/node_modules/n", ".worktrees/x/src",
    "docs/deep/er", "node_modules/p/lib", "packages/p/node_modules/q", "packages/p/src/a", "packages/r", "target/debug/deps", "target/doc/k", "target/release/build",
];

#[test]
fn folders_nobody_is_told_about_take_no_watch_at_any_depth() {
    let t = Tree::new(CHECKOUT);
    assert_eq!(
        t.plan(),
        ["", ".claude", ".claude/skills/", ".k2/", ".worktrees", ".worktrees/x", ".worktrees/x/src/", "docs/", "packages", "packages/p", "packages/p/src/", "packages/r/", "target", "target/doc/"]
    );
    // What is left out is what no change is told of anyway, and git's folder.
    for d in ["node_modules", "a/node_modules", "target/debug", "target/release", "target/tmp", ".claude/worktrees", ".git"] {
        assert!(left_out(&t.at(d)) && is_noisy(&t.at(d).join("x").to_string_lossy()), "{d}");
    }
    for d in ["debug", "tmp", "target", "worktrees", ".worktrees", ".k2", ".claude", "src/release", "node_modules2"] {
        assert!(!left_out(&t.at(d)), "{d}");
    }
    // Nothing to leave out: one watch with all below, as ever.
    assert_eq!(Tree::new(&["src/a", "docs"]).plan(), ["/"]);
}

#[test]
fn a_link_is_followed_unless_it_leads_back_up() {
    let (t, other) = (Tree::new(&["src/a", "node_modules/p"]), Tree::new(&["notes/b"]));
    for (to, link) in [(other.at("notes"), "notes"), (t.at(""), "round"), (t.at(""), "src/a/round"), (t.at("src"), "src/again"), (t.at("gone"), "gone")] {
        std::os::unix::fs::symlink(to, t.at(link)).expect("link");
    }
    assert_eq!(t.plan(), ["", "notes/", "src/"]);
}

#[test]
fn the_full_limit_is_said_once_and_so_is_its_end() {
    let said = AtomicBool::new(false);
    assert_eq!(none_left_line(0, &said), None);
    let line = none_left_line(3, &said).expect("a line");
    assert!(line.contains("no file watches left") && line.contains("3 folder(s)") && !line.contains('\n'), "{line}");
    assert_eq!(none_left_line(5, &said), None);
    assert!(none_left_line(0, &said).is_some());
    assert_eq!(none_left_line(0, &said), None);
}

struct Running {
    tree: Tree,
    stop: Arc<AtomicBool>,
    rx: tokio::sync::broadcast::Receiver<SessionEvent>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Running {
    fn new(tree: Tree) -> Running {
        let stop = Arc::new(AtomicBool::new(false));
        let (s, root) = (stop.clone(), tree.0.to_string_lossy().into_owned());
        let rx = crate::session_events::subscribe();
        std::thread::spawn(move || {
            let plan = WatchPlan { roots: vec![root.clone()], git_workspaces: vec![root] };
            run_loop_with(&move || plan.clone(), &s).expect("the loop");
        });
        let mut r = Running { tree, stop, rx };
        // Until it hears: the last folder of the plan is watched by then.
        let end = Instant::now() + Duration::from_secs(20);
        while !r.within("start", Duration::from_millis(300)) {
            assert!(Instant::now() < end, "the watcher starts");
            std::fs::write(r.tree.at("start"), "x").expect("write");
        }
        std::thread::sleep(Duration::from_millis(500));
        r
    }

    fn within(&mut self, rel: &str, time: Duration) -> bool {
        let (want, end) = (self.tree.at(rel).to_string_lossy().into_owned(), Instant::now() + time);
        while Instant::now() < end {
            match self.rx.try_recv() {
                Ok(SessionEvent::FsChanged { paths, .. }) if paths.contains(&want) => return true,
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                Err(TryRecvError::Closed) => panic!("the bus closed"),
            }
        }
        false
    }

    /// Writes the file and waits until it is told.
    fn write(&mut self, rel: &str) {
        std::fs::write(self.tree.at(rel), "x").expect("write");
        assert!(self.within(rel, Duration::from_secs(10)), "{rel} is told");
    }
}

/// Everything in a checkout that somebody can look at and was told of.
#[test]
fn every_change_that_was_told_is_told() {
    let (t, other) = (Tree::new(CHECKOUT), Tree::new(&["notes/b"]));
    std::os::unix::fs::symlink(other.at("notes"), t.at("notes")).expect("link");
    let mut r = Running::new(t);
    for f in [
        "a.md", "docs/deep/er/a.md", "packages/a.json", "packages/p/a.json", "packages/p/src/a/b.rs", "packages/r/a", "target/a", "target/doc/k/index.html",
        ".worktrees/a", ".worktrees/x/a", ".worktrees/x/src/a.rs", "notes/b/linked.md",
    ] {
        r.write(f);
    }
}

#[test]
fn a_workspace_made_anew_is_watched_again() {
    let mut r = Running::new(Tree::new(CHECKOUT));
    std::fs::remove_dir_all(&r.tree.0).expect("rm");
    std::thread::sleep(Duration::from_secs(1));
    std::fs::create_dir_all(r.tree.at("docs")).expect("mkdir");
    // It is looked for every two seconds.
    std::thread::sleep(Duration::from_secs(5));
    r.write("docs/a.md");
    r.write("b.md");
}

/// The watches of this process on folders below `dir`, by the folder's number.
fn held(dir: &Path) -> usize {
    use std::os::unix::fs::MetadataExt;
    fn numbers(d: &Path, out: &mut HashSet<u64>) {
        out.insert(std::fs::metadata(d).expect("folder").ino());
        std::fs::read_dir(d).expect("list").flatten().filter(|e| e.path().is_dir()).for_each(|e| numbers(&e.path(), out));
    }
    let (mut below, mut n) = (HashSet::new(), 0);
    numbers(dir, &mut below);
    for f in std::fs::read_dir("/proc/self/fdinfo").expect("proc").flatten() {
        let text = std::fs::read_to_string(f.path()).unwrap_or_default();
        let inos = text.lines().filter_map(|l| l.strip_prefix("inotify ")?.split(' ').find_map(|w| w.strip_prefix("ino:")));
        n += inos.filter(|i| u64::from_str_radix(i, 16).is_ok_and(|i| below.contains(&i))).count();
    }
    n
}

/// Packages come and go while files are saved: the folder is watched another
/// way each time, and every save is told.
#[test]
fn no_save_goes_unseen_while_the_way_of_watching_changes() {
    let dirs: Vec<String> = (0..1500).map(|n| format!("d{}/e{n}", n / 90)).collect();
    let mut r = Running::new(Tree::new(&dirs.iter().map(String::as_str).collect::<Vec<_>>()));
    let (mut saved, mut told) = (HashSet::new(), HashSet::new());
    let hear = |r: &mut Running, told: &mut HashSet<String>| loop {
        match r.rx.try_recv() {
            Ok(SessionEvent::FsChanged { paths, .. }) => told.extend(paths),
            Ok(_) => {}
            Err(TryRecvError::Empty) => break,
            Err(e) => panic!("the bus: {e}"),
        }
    };
    for k in 0..900 {
        match k {
            200 => std::fs::create_dir(r.tree.at("node_modules")).expect("mkdir"),
            500 => {
                std::fs::remove_dir(r.tree.at("node_modules")).expect("rm");
                resync_watches();
            }
            _ => {}
        }
        let f = r.tree.at(&format!("d0/e{}/f{k}", k % 50));
        std::fs::write(&f, "x").expect("write");
        saved.insert(f.to_string_lossy().into_owned());
        std::thread::sleep(Duration::from_millis(4));
        // Heard all along: the bus holds only so many.
        hear(&mut r, &mut told);
    }
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end && !saved.is_subset(&told) {
        std::thread::sleep(Duration::from_millis(5));
        hear(&mut r, &mut told);
    }
    let unseen: Vec<_> = saved.difference(&told).collect();
    assert!(unseen.is_empty(), "{} of {} saves weren't told", unseen.len(), saved.len());
}

#[test]
fn a_folder_moved_out_gives_its_watches_back() {
    let (r, other) = (Running::new(Tree::new(CHECKOUT)), Tree::new(&["in"]));
    for (n, from) in ["docs", "packages/p", ".worktrees/x"].iter().enumerate() {
        let to = other.at(&format!("in/{n}"));
        assert!(held(&r.tree.at(from)) > 1, "{from} is watched");
        std::fs::rename(r.tree.at(from), &to).expect("mv");
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(held(&to), 0, "{from}");
    }
}

#[test]
fn packages_that_come_into_a_plain_folder_take_no_watch() {
    let mut r = Running::new(Tree::new(&["src/a", "app/src"]));
    for new in ["app/node_modules", "target/debug", ".claude/worktrees", "node_modules"] {
        std::fs::create_dir_all(r.tree.at(new)).expect("mkdir");
        std::thread::sleep(Duration::from_millis(1500));
        (0..50).for_each(|n| std::fs::create_dir_all(r.tree.at(&format!("{new}/p{n}/lib"))).expect("mkdir"));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(held(&r.tree.at(new)), 0, "{new}");
        r.write(&format!("src/a/after-{}", new.replace('/', "-")));
    }
}

#[test]
fn a_new_folder_is_watched_from_the_start_wherever_it_comes() {
    let mut r = Running::new(Tree::new(CHECKOUT));
    for (n, at) in ["", "docs/", "packages/", "packages/p/", ".worktrees/", ".worktrees/x/", "target/"].iter().enumerate() {
        let new = format!("{at}new{n}");
        std::fs::create_dir_all(r.tree.at(&new).join("in/side")).expect("mkdir");
        r.write(&format!("{new}/in/side/first"));
        r.write(&format!("{new}/in/later"));
        // Away and back under its old name, and then under another one.
        std::fs::remove_dir_all(r.tree.at(&new)).expect("rm");
        std::fs::create_dir(r.tree.at(&new)).expect("mkdir");
        r.write(&format!("{new}/anew"));
        std::fs::rename(r.tree.at(&new), r.tree.at(&format!("{at}moved{n}"))).expect("mv");
        r.write(&format!("{at}moved{n}/there"));
    }
    // Made anew without what was left out in it: also after the next look at
    // everything.
    std::fs::remove_dir_all(r.tree.at("packages/p")).expect("rm");
    std::fs::create_dir_all(r.tree.at("packages/p/src/a")).expect("mkdir");
    r.write("packages/p/src/a/one");
    resync_watches();
    for n in 0..5 {
        r.write(&format!("look{n}"));
    }
    r.write("packages/p/src/a/two");
    // One that brings its own packages: they take no watch, the rest does.
    std::fs::create_dir_all(r.tree.at("app/node_modules/p")).expect("mkdir");
    std::fs::create_dir_all(r.tree.at("app/src")).expect("mkdir");
    r.write("app/src/main.ts");
    r.write("app/package.json");
}
