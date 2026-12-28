use super::refusal::{log_line, words, Cause, Registered};
use super::*;

/// A folder of its own in `/tmp`, one of the system folders another
/// workspace is left out of; removed at the end.
struct Shared(PathBuf);

impl Shared {
    fn new() -> Shared {
        let p = canon(Path::new("/tmp")).join(format!("k2-refusal-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&p).unwrap();
        Shared(p)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn at(name: &str, worktree: bool, path: PathBuf) -> Registered {
    Registered { id: format!("w-{name}"), name: name.into(), worktree, path }
}

const OWN: &str = "/srv/own";

/// Why `dir` is listed, for a session in [`OWN`].
fn cause_in(dir: &Path, own: &[PathBuf], others: &[Registered]) -> Cause {
    let mut rows = vec![at("own", false, OWN.into())];
    rows.extend_from_slice(others);
    refusal::cause_in(dir, own, &rows, Some(Path::new(OWN)), &|p| dunce::canonicalize(p))
}

const KEEP: &str = "Don't empty that folder: other programs keep files there.";

fn said(cause: &Cause) -> String {
    let w = words(Path::new("/tmp"), 56795, cause);
    assert!(w.starts_with("this agent can't start with its folder fence: /tmp holds 56,795 entries, more than the fence can list. "), "{w}");
    assert!(w.ends_with(KEEP), "{w}");
    w
}

/// Another agent may read the words: they never name the workspace or a
/// folder on the way to it. The server's log does.
#[test]
fn a_refused_start_tells_of_another_workspace_without_naming_it() {
    let t = Shared::new();
    let (here, gone) = (t.0.join("site"), t.0.join("old"));
    std::fs::create_dir_all(&here).unwrap();
    let name = crate::brand::PRODUCT_NAME;

    let one = cause_in(&t.0, &[], &[at("elsewhere", false, "/srv/x".into()), at("Acme", false, here.clone())]);
    let w = said(&one);
    assert!(w.contains(&format!("because another workspace lies there. Move that workspace to another folder, or remove it from {name} if it's no longer used. The server's log names it.")), "{w}");
    let line = log_line(&t.0, 7, &one);
    assert!(line.contains("\"Acme\"") && line.contains(&s(&here)) && !line.contains("elsewhere"), "{line}");

    let left = said(&cause_in(&t.0, &[], &[at("Acme", false, gone.clone())]));
    assert!(left.contains(&format!("because another workspace is registered there, though its folder is gone. Remove it from {name}. The server's log names it.")), "{left}");

    let several = cause_in(&t.0, &[], &[at("Acme", false, here.clone()), at("b\nc", true, gone)]);
    let both = said(&several);
    assert!(both.contains("because other workspaces are registered there. Move them to another folder"), "{both}");
    assert!(!log_line(&t.0, 7, &several).contains('\n'), "one line");

    // What a feedback preview shows a Member or an agent of that line.
    use crate::product_feedback::scrub::{scrub, NameBook, Workspace};
    let ws = |name: &str, path: &Path| Workspace { name: name.into(), path: s(path), handle: None };
    let book = NameBook::new(&[ws("Acme", &here), ws("Globex", Path::new("/srv/globex"))], &[], &[], &[], &[], None);
    let line = log_line(&t.0, 7, &cause_in(&t.0, &[], &[at("Acme", false, here.clone()), at("Globex", true, t.0.join("tree-of-it"))]));
    assert!(line.contains("\"Acme\"") && line.contains("a worktree of \"Globex\""), "{line}");
    let shown = scrub(&line, &book);
    assert!(shown.contains("fenced start refused: a folder in /tmp holds 7 entries"), "{shown}");
    for hidden in ["Acme", "Globex", "site", "tree-of-it", "k2-refusal-"] {
        assert!(!shown.contains(hidden), "{hidden}: {shown}");
    }

    // A folder on the way to it is only "a folder in /tmp".
    let nested = words(&t.0, 2601, &one);
    assert!(nested.contains(": a folder in /tmp holds 2,601 entries,"), "{nested}");
    for w in [&w, &left, &both, &nested] {
        assert!(!w.contains("Acme") && !w.contains("site") && !w.contains(&s(&t.0)), "{w}");
    }
}

#[test]
fn a_refused_start_names_the_servers_own_files() {
    let t = Shared::new();
    let site = at("site", false, t.0.join("site"));
    // With both there, moving the workspace would change nothing.
    let cause = cause_in(&t.0, &[t.0.join("home/.k2")], std::slice::from_ref(&site));
    assert_eq!(cause, Cause::OwnFiles);
    let (w, name) = (said(&cause), crate::brand::PRODUCT_NAME);
    assert!(w.contains(&format!("because {name}'s own files lie there. The person who runs this server can move {name}'s files to another folder.")), "{w}");
    assert!(!w.contains("site"), "{w}");
}

#[test]
fn a_refused_start_says_when_the_reason_is_not_known() {
    let t = Shared::new();
    assert_eq!(cause_in(&t.0, &["/srv/home".into()], &[at("elsewhere", false, "/srv/x".into())]), Cause::Unknown);
    // A folder no workspace is left out of is not listed for one.
    assert_eq!(cause_in(Path::new("/srv"), &[], &[at("x", false, "/srv/x".into())]), Cause::Unknown);
    let w = said(&Cause::Unknown);
    let name = crate::brand::PRODUCT_NAME;
    assert!(w.contains(&format!("It has to list a folder when another workspace or {name}'s own files lie in it. Move such a workspace")), "{w}");
}

/// The session's own workspace is never "another", whether it runs in the
/// workspace's folder or in a worktree; without it nothing is claimed. A
/// folder elsewhere is never asked about.
#[test]
fn only_folders_written_in_the_full_one_are_looked_at() {
    let t = Shared::new();
    let (main, tree, site) = (t.0.join("own"), t.0.join("own-tree"), t.0.join("site"));
    let own = |worktree: bool, path: &Path| Registered { id: "w-own".into(), ..at("own", worktree, path.into()) };
    let rows = [own(false, &main), own(true, &tree), at("far", false, "/mnt/dead/x".into()), at("Acme", false, site.clone())];
    let asked = std::cell::RefCell::new(Vec::new());
    let resolve = |p: &Path| {
        asked.borrow_mut().push(p.to_path_buf());
        Ok(p.to_path_buf())
    };
    let names = |ws: &Path, rows: &[Registered]| match refusal::cause_in(&t.0, &[], rows, Some(ws), &resolve) {
        Cause::Workspaces(w) => w.into_iter().map(|l| l.folder.name).collect(),
        c => vec![format!("{c:?}")],
    };
    assert_eq!(names(&main, &rows), ["Acme"]);
    assert_eq!(asked.take(), [main.clone(), tree.clone(), site.clone()], "each once, and nothing elsewhere");
    assert_eq!(names(&tree, &rows), ["Acme"], "a session in a worktree");
    assert_eq!(names(&tree, &rows[..3]), ["Unknown"]);
    assert_eq!(names(Path::new("/srv/nobody"), &rows), ["Unknown"], "the own workspace isn't known");
}

/// Where `/tmp` leads into `/var`, a folder in it is said to be in `/tmp`.
#[test]
fn the_nearest_system_folder_is_named() {
    let places = || [("/var", "/var"), ("/opt", "/opt"), ("/tmp", "/var/scratch/tmp")].into_iter().map(|(p, real)| (p, PathBuf::from(real)));
    for (dir, want) in [("/var/scratch/tmp/a/b", Some(("/tmp", "a/b"))), ("/var/scratch/tmp", Some(("/tmp", ""))), ("/var/scratch/x", Some(("/var", "scratch/x"))), ("/srv/x", None)] {
        assert_eq!(refusal::nearest_of(Path::new(dir), places()), want.map(|(p, rest)| (p, Path::new(rest))), "{dir}");
    }
}

/// Outside the shared system folders nobody reads a path, the log's readers
/// neither: only the home by that name, and a system folder's own.
#[test]
fn a_refused_start_never_prints_the_servers_home() {
    // A home in none of the shared system folders; nothing is made there.
    let _env = crate::test_env::lock();
    let _home = crate::test_env::EnvVar::set("HOME", "/srv/k2-refusal-home");
    let home = crate::paths::home_dir().unwrap();
    assert_eq!(home, Path::new("/srv/k2-refusal-home"));
    for (dir, said) in [
        (home.clone(), "the server's home folder holds 3 entries"),
        (home.join("clients"), " a folder holds 3 entries"),
        ("/srv/clients".into(), " a folder holds 3 entries"),
        ("/dev/shm".into(), " /dev/shm holds 3 entries"),
        ("/dev/shm/k2-1000".into(), " a folder holds 3 entries"),
    ] {
        for text in [words(&dir, 3, &Cause::OwnFiles), log_line(&dir, 3, &Cause::OwnFiles)] {
            assert!(text.contains(said), "{text}");
            assert!(!text.contains(&s(&home)) && !text.contains("clients") && !text.contains("k2-1000"), "{text}");
        }
    }
}

/// A real start beside a full folder in `/tmp`: with another workspace in it
/// the agent starts too, and can't read `/tmp`. The words of a refusal, as for
/// a folder in `/var`, with that workspace there and once its folder is gone.
#[cfg(target_os = "linux")]
#[test]
fn a_fenced_start_beside_a_full_folder_says_what_to_do() {
    landlock_abi().expect("this kernel has Landlock");
    // Not in /tmp: how full the machine's own is must not count here.
    let _home = crate::test_env::TempHome::under(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2t"));
    let _db = crate::db::scoped_for_test();
    crate::agent_cgroup::set_exec_helper(std::env::current_exe().unwrap());
    let t = Shared::new();
    for n in 0..2600 {
        std::fs::write(t.0.join(format!("an-entry-with-a-usual-name-{n:05}")), "").unwrap();
    }
    let ws = canon(&crate::paths::home_dir().unwrap()).join("ws/own");
    let site = t.0.join("site");
    for d in [&ws, &site] {
        std::fs::create_dir_all(d).unwrap();
    }
    let sql = |q: &str, v: &[&str]| crate::db::shared().lock().execute(q, rusqlite::params_from_iter(v)).unwrap();
    sql("INSERT INTO projects (id, path, name) VALUES ('w-own', ?1, 'own')", &[&s(&ws)]);
    let start = || {
        let iso = crate::agent_cgroup::SessionIsolation {
            ws: "w-own".into(),
            identity: false,
            root_placed: false,
            fence: true,
            workspace: Some(ws.clone()),
            start: None,
            scope: None,
            secrets_dir: None,
            given: Default::default(),
            profile_reads: Vec::new(),
            record: false,
        };
        let json = crate::agent_cgroup::wrap(&iso, "/bin/sh".into(), Vec::new(), &Default::default()).expect("it starts").spec;
        serde_json::from_str::<ExecSpec>(&json).unwrap().fence.unwrap()
    };
    let opens = |v: &FenceView, p: &Path| v.ro.iter().chain(&v.rw).any(|r| p.starts_with(r));
    let v = start();
    assert!(opens(&v, &t.0) && v.said.is_empty(), "nothing registered beside the entries: {:?}", v.said);
    sql("INSERT INTO projects (id, path, name) VALUES ('w-site', ?1, 'site')", &[&s(&site)]);
    let v = start();
    assert!(!opens(&v, &site) && !opens(&v, &t.0.join("an-entry-with-a-usual-name-00001")) && opens(&v, &ws), "/tmp stays closed");
    assert_eq!(v.said, [full::words()]);
    let refused = || {
        let ro = std::fs::read_dir(&t.0).unwrap().map(|e| s(&e.unwrap().path())).collect();
        refusal::too_large(Some(&FenceView { ro, required: vec![s(&ws)], ..FenceView::default() }))
    };
    let e = refused();
    assert!(e.contains("a folder in /tmp holds 2,601 entries") && e.contains("another workspace lies there") && !e.contains("site"), "{e}");
    // The agent's own worktree there is never the one it names.
    sql("INSERT INTO workspaces (id, project_id, name, worktree_path) VALUES ('t-own', 'w-own', 't', ?1)", &[&s(&t.0.join("a-tree"))]);
    std::fs::remove_dir_all(&site).unwrap();
    let v = start();
    assert!(!opens(&v, &site) && !opens(&v, &t.0), "/tmp stays closed");
    assert_eq!(v.said, [full::words()], "a worktree and a folder that is gone");
    let e = refused();
    assert!(e.contains("a folder in /tmp holds 2,600 entries") && e.contains("another workspace is registered there, though its folder is gone"), "{e}");
    // The names can't be read: the general words, and still a refusal.
    sql("UPDATE projects SET name = x'ff' WHERE id = 'w-site'", &[]);
    let e = refused();
    assert!(e.contains("a folder in /tmp holds 2,600 entries") && e.contains("It has to list a folder when another workspace"), "{e}");
}
