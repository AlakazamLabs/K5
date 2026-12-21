//! `remove_worktree` only ever removes a linked worktree of the project's
//! repository. Any other folder (inside or outside the repo, the main
//! worktree, a link that points elsewhere) is refused and left untouched.
//! Trashing goes to the test trash (`safe_delete` in test builds).

use super::*;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("k2-wt-guard-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).expect("mkdir temp");
    dunce::canonicalize(&d).expect("canonical temp")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=K2 Test", "-c", "user.email=k2-test@example.com", "-c", "init.defaultBranch=main", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repo(tag: &str) -> PathBuf {
    let d = temp(tag);
    git(&d, &["init", "-q"]);
    std::fs::write(d.join("a.txt"), "one\n").expect("a");
    std::fs::create_dir_all(d.join("src")).expect("src");
    std::fs::write(d.join("src/lib.txt"), "lib\n").expect("lib");
    git(&d, &["add", "-A"]);
    git(&d, &["commit", "-q", "-m", "init"]);
    d
}

fn s(p: &Path) -> String {
    p.to_str().expect("utf8").to_string()
}

/// A folder with one file in it, standing in for something precious.
fn precious(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("mkdir precious");
    let f = dir.join("keep.txt");
    std::fs::write(&f, "precious\n").expect("write precious");
    f
}

fn assert_refused(r: Result<(), String>, code: &str) {
    let e = r.expect_err("remove_worktree must refuse");
    assert!(e.starts_with(&format!("{code}:")), "expected a `{code}` refusal, got: {e}");
}

fn listed(project: &Path) -> Vec<PathBuf> {
    list_worktrees(&s(project)).iter().map(|w| dunce::canonicalize(&w.path).expect("listed worktree exists")).collect()
}

#[test]
fn refuses_a_folder_outside_the_repo() {
    let r = repo("outside");
    let elsewhere = temp("elsewhere");
    let keep = precious(&elsewhere);
    assert_refused(remove_worktree(&s(&r), &s(&elsewhere), true), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(&keep).expect("still there"), "precious\n");
}

#[test]
fn refuses_a_plain_folder_inside_the_repo() {
    let r = repo("inside");
    let src = r.join("src");
    assert_refused(remove_worktree(&s(&r), &s(&src), false), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(src.join("lib.txt")).expect("still there"), "lib\n");
}

#[test]
fn refuses_the_main_worktree() {
    let r = repo("main");
    let wt = create_worktree(&s(&r), "feature/main-guard").expect("create worktree");
    // From the project itself, and from a linked worktree naming the main one.
    assert_refused(remove_worktree(&s(&r), &s(&r), true), "not_a_worktree_of_project");
    assert_refused(remove_worktree(&wt.path, &s(&r), true), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(r.join("a.txt")).expect("main intact"), "one\n");
    assert!(Path::new(&wt.path).join("a.txt").is_file(), "linked worktree intact");
}

#[test]
fn refuses_a_link_inside_the_repo_that_points_outside() {
    let r = repo("link");
    let elsewhere = temp("link-target");
    let keep = precious(&elsewhere);
    std::fs::create_dir_all(r.join(".worktrees")).expect("mkdir .worktrees");
    let link = r.join(".worktrees").join("sneaky");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&elsewhere, &link).expect("symlink");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&elsewhere, &link).expect("symlink");
    assert_refused(remove_worktree(&s(&r), &s(&link), true), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(&keep).expect("target intact"), "precious\n");
    assert!(std::fs::symlink_metadata(&link).is_ok(), "the link itself is left alone");
}

#[test]
fn refuses_when_the_project_is_not_a_repo() {
    let plain = temp("plain");
    let child = plain.join("child");
    let keep = precious(&child);
    let e = remove_worktree(&s(&plain), &s(&child), true).expect_err("must refuse");
    // `not_a_repo` normally; `not_a_worktree_of_project` if the temp dir
    // happens to sit inside some repository on the test machine.
    assert!(
        e.starts_with("not_a_repo:") || e.starts_with("not_a_worktree_of_project:"),
        "expected a refusal, got: {e}"
    );
    assert_eq!(std::fs::read_to_string(&keep).expect("still there"), "precious\n");
}

#[test]
fn removes_a_real_linked_worktree() {
    let r = repo("real");
    let wt = create_worktree(&s(&r), "feature/real").expect("create worktree");
    let wt_path = dunce::canonicalize(&wt.path).expect("canonical worktree");
    assert!(listed(&r).contains(&wt_path), "worktree listed before remove");
    remove_worktree(&s(&r), &wt.path, false).expect("remove a real linked worktree");
    assert!(!wt_path.exists(), "worktree folder moved away");
    assert!(!listed(&r).contains(&wt_path), "git no longer lists the worktree");
    assert_eq!(std::fs::read_to_string(r.join("a.txt")).expect("main intact"), "one\n");
}

#[test]
fn a_missing_worktree_path_is_a_no_op_prune() {
    let r = repo("missing");
    remove_worktree(&s(&r), &s(&r.join(".worktrees/gone")), false).expect("missing path → Ok");
    assert_eq!(std::fs::read_to_string(r.join("a.txt")).expect("main intact"), "one\n");
}

#[test]
fn refusal_codes_read_back() {
    assert_eq!(refusal::code_of("not_a_worktree_of_project: x"), Some(refusal::NOT_A_WORKTREE_OF_PROJECT));
    assert_eq!(refusal::code_of("not_a_repo: x"), Some(refusal::NOT_A_REPO));
    assert_eq!(refusal::code_of("main_has_uncommitted_changes: x"), Some(refusal::MAIN_HAS_UNCOMMITTED_CHANGES));
    assert_eq!(refusal::code_of("Merge failed: not_a_repo: x"), None);
    assert_eq!(refusal::code_of("not_a_repository"), None);
}

/// A folder counts as a worktree only when it says so itself: an entry in
/// the repository that names it is not enough.
#[test]
fn refuses_a_folder_only_the_repository_calls_a_worktree() {
    let r = repo("entry");
    let elsewhere = temp("entry-elsewhere");
    let keep = precious(&elsewhere);
    let wt = create_worktree(&s(&r), "feature/entry").expect("create worktree");
    let entries = r.join(".git/worktrees");
    let entry = std::fs::read_dir(&entries).expect("entries").next().expect("one").expect("entry").path();
    std::fs::write(entry.join("gitdir"), format!("{}\n", elsewhere.join(".git").display())).expect("rename the entry's folder");
    assert!(list_worktrees(&s(&r)).iter().any(|w| dunce::canonicalize(&w.path).is_ok_and(|p| p == elsewhere)), "git lists it");
    assert_refused(remove_worktree(&s(&r), &s(&elsewhere), true), "not_a_worktree_of_project");
    // A worktree of another repository isn't this one's either.
    let other = repo("entry-other");
    let theirs = create_worktree(&s(&other), "feature/theirs").expect("another repository's worktree");
    std::fs::write(entry.join("gitdir"), format!("{}\n", Path::new(&theirs.path).join(".git").display())).expect("again");
    assert_refused(remove_worktree(&s(&r), &theirs.path, true), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(&keep).expect("still there"), "precious\n");
    assert!(Path::new(&theirs.path).join("a.txt").is_file() && Path::new(&wt.path).join("a.txt").is_file());
}

/// In the workspace a listed worktree is removed whatever its `.git` file
/// says; a link there that leads outside doesn't make the folder it leads
/// to one in the workspace.
#[cfg(unix)]
#[test]
fn a_worktree_in_the_workspace_needs_no_git_file_of_its_own() {
    let r = repo("own");
    for (branch, broken) in [("feature/gone", None), ("feature/damaged", Some("junk\n"))] {
        let wt = create_worktree(&s(&r), branch).expect("create worktree");
        std::fs::remove_file(Path::new(&wt.path).join(".git")).expect("its .git file");
        if let Some(text) = broken {
            std::fs::write(Path::new(&wt.path).join(".git"), text).expect("another text");
        }
        remove_worktree(&s(&r), &wt.path, false).expect(branch);
        assert!(!Path::new(&wt.path).exists(), "{branch}: moved away");
    }
    let elsewhere = temp("own-elsewhere");
    let keep = precious(&elsewhere);
    let wt = create_worktree(&s(&r), "feature/link").expect("create worktree");
    std::fs::remove_dir_all(&wt.path).expect("the folder");
    std::os::unix::fs::symlink(&elsewhere, &wt.path).expect("a link in its place");
    assert_refused(remove_worktree(&s(&r), &wt.path, true), "not_a_worktree_of_project");
    assert_eq!(std::fs::read_to_string(&keep).expect("still there"), "precious\n");
}

/// Outside the workspace the refusal says what a person can do, and it
/// works: after `git worktree repair` the worktree is removed.
#[test]
fn a_worktree_outside_is_removed_after_git_repairs_it() {
    let base = temp("moved");
    let r = base.join("repo");
    std::fs::rename(repo("moved-from"), &r).expect("the repository");
    let out = base.join("out");
    git(&r, &["worktree", "add", "-q", "-b", "outside", &s(&out)]);
    let moved = base.join("repo-moved");
    std::fs::rename(&r, &moved).expect("move the repository");
    let refused = |project: &Path| {
        let e = remove_worktree(&s(project), &s(&out), true).expect_err("must refuse");
        assert!(e.starts_with("not_a_worktree_of_project:") && e.contains("git worktree repair") && e.contains("git worktree prune"), "{e}");
        assert!(out.join("a.txt").is_file(), "the worktree is intact");
        e
    };
    assert!(refused(&moved).contains("an old place"));
    git(&moved, &["worktree", "repair"]);
    std::fs::remove_file(out.join(".git")).expect("its .git file");
    assert!(refused(&moved).contains("no .git file"));
    git(&moved, &["worktree", "repair"]);
    remove_worktree(&s(&moved), &s(&out), false).expect("after the repair");
    assert!(!out.exists(), "worktree folder moved away");
}

/// A folder outside counts only when the entry it names names it back.
#[test]
fn an_entry_that_names_another_folder_does_not_count() {
    let r = repo("wt-back");
    let out = temp("wt-back-out").join("out");
    git(&r, &["worktree", "add", "-q", "-b", "outside", &s(&out)]);
    let other = temp("wt-back-other");
    std::fs::copy(out.join(".git"), other.join(".git")).expect("copy");
    assert!(names_this_repository(&r, &out), "the worktree");
    assert!(!names_this_repository(&r, &other), "a folder with the same file");
}

/// Where the folder can't be renamed it goes to the Trash as it is, with what
/// wasn't committed; git then knows it is gone, and its branch is free. The
/// branch itself stays until it is deleted.
#[test]
fn a_worktree_that_cannot_be_renamed_goes_to_the_trash_and_frees_its_branch() {
    let home = crate::test_env::TempHome::new();
    let trash = PathBuf::from(std::env::var_os(crate::safe_delete::TEST_TRASH_DIR_ENV).expect("the test's Trash"));
    assert!(trash.starts_with(home.path()), "{}", trash.display());
    let r = repo("no-rename");
    let inside = create_worktree(&s(&r), "feature/inside").expect("worktree").path;
    let outside = temp("no-rename-out").join("outside");
    git(&r, &["worktree", "add", "-q", "-b", "outside", &s(&outside)]);
    for (branch, wt) in [("feature/inside", PathBuf::from(inside)), ("outside", outside)] {
        std::fs::write(wt.join("unsaved.txt"), branch).expect("a file nobody committed");
        NO_RENAME.with(|n| n.set(true));
        let removed = remove_worktree(&s(&r), &s(&wt), false);
        NO_RENAME.with(|n| n.set(false));
        removed.expect(branch);
        assert!(!wt.exists(), "{branch}: gone from its place");
        let kept = std::fs::read_dir(&trash).expect("Trash").flatten().any(|e| std::fs::read_to_string(e.path().join("unsaved.txt")).is_ok_and(|t| t == branch));
        assert!(kept, "{branch}: in the Trash, with what wasn't committed");
        let listed: Vec<String> = list_worktrees(&s(&r)).into_iter().map(|w| w.branch).collect();
        assert!(listed.iter().any(|b| b == "main") && !listed.iter().any(|b| b == branch), "{branch}: git knows it is gone: {listed:?}");
        assert!(list_branches(&s(&r)).local.iter().any(|b| b == branch), "{branch}: the branch stays");
        delete_branch(&s(&r), branch).expect("and can be deleted now");
    }
}

/// Only a workspace held to its folder has its worktrees moved the strict
/// way, asked anew each time and for whoever acts: in the product's own folder
/// that way refuses. An ordinary one there loses its worktree as anywhere.
#[test]
fn only_a_held_workspace_removes_its_worktrees_the_strict_way() {
    use crate::terminal::write_floor::with_acting;
    let _home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let mode = |id: &str, at: &Path, m: &str| {
        crate::db::shared()
            .lock()
            .execute(
                "INSERT INTO projects (id, path, name, handle, isolation_mode) VALUES (?1, ?2, ?1, ?1, ?3) \
                 ON CONFLICT(id) DO UPDATE SET isolation_mode = ?3",
                rusqlite::params![id, s(at), m],
            )
            .expect("workspace row");
    };
    let own = crate::paths::k2_home().join("room");
    std::fs::create_dir_all(own.parent().expect("parent")).expect("folder");
    std::fs::rename(repo("held-own"), &own).expect("a workspace in the product's folder");
    let own = dunce::canonicalize(&own).expect("canonical");
    let wt = create_worktree(&s(&own), "feature/x").expect("worktree").path;
    let stays = |why: &str, r: Result<(), String>| {
        let e = r.expect_err(why);
        assert!(e.contains("NOT removed"), "{why}: {e}");
        assert!(Path::new(&wt).join("a.txt").is_file(), "{why}: intact");
    };
    mode("own", &own, "fence");
    stays("fenced", remove_worktree(&s(&own), &wt, false));
    mode("own", &own, "off");
    stays("a login's", with_acting(Some("ada".into()), || remove_worktree(&s(&own), &wt, false)));
    remove_worktree(&s(&own), &wt, false).expect("an ordinary workspace");
    assert!(!Path::new(&wt).exists());
    delete_branch(&s(&own), "feature/x").expect("its branch is free");
    // Held, in a folder of its own: the strict way removes it too.
    let r = repo("held-plain");
    mode("plain", &r, "fence");
    let wt = create_worktree(&s(&r), "feature/y").expect("worktree").path;
    remove_worktree(&s(&r), &wt, false).expect("held");
    assert!(!Path::new(&wt).exists());
}

/// Whatever git's list says, the product's own folder (under each of its
/// names) and the credential folders are never removed as a worktree, by
/// their own path or through a link in `.worktrees`.
#[cfg(unix)]
#[test]
fn a_folder_that_is_ours_or_holds_credentials_is_no_worktree() {
    let home = crate::test_env::TempHome::new();
    let _db = crate::db::scoped_for_test();
    let ws = dunce::canonicalize(home.path()).expect("canonical");
    git(&ws, &["init", "-q"]);
    std::fs::write(ws.join("a.txt"), "one\n").expect("a");
    git(&ws, &["add", "a.txt"]);
    git(&ws, &["commit", "-q", "-m", "init"]);
    let head = ws.join(".git").join("HEAD");
    std::fs::create_dir_all(ws.join(".worktrees")).expect("worktrees");
    let listed = |name: &str, at: &Path| {
        let entry = ws.join(".git/worktrees").join(name);
        std::fs::create_dir_all(&entry).expect("entry");
        std::fs::copy(&head, entry.join("HEAD")).expect("HEAD");
        std::fs::write(entry.join("commondir"), "../..\n").expect("commondir");
        std::fs::write(entry.join("gitdir"), format!("{}/.git\n", at.display())).expect("gitdir");
    };
    let mut places: Vec<PathBuf> = vec![ws.join(".ssh"), ws.join(".ssh/keys")];
    for dot in crate::paths::WORKSPACE_DOT_DIR_NAMES {
        places.extend([ws.join(dot), ws.join(dot).join("agents"), ws.join(dot).join("inbox")]);
    }
    for (n, place) in places.iter().enumerate() {
        let keep = precious(place);
        let link = ws.join(".worktrees").join(format!("link{n}"));
        std::os::unix::fs::symlink(place, &link).expect("link");
        for (name, at) in [(format!("own{n}"), place), (format!("link{n}"), &link)] {
            listed(&name, at);
            let e = remove_worktree(&s(&ws), &s(at), true).expect_err(&s(at));
            assert!(e.starts_with("not_a_worktree_of_project:") && e.contains(&s(place)) && e.contains("Nothing was changed"), "{e}");
            assert_eq!(std::fs::read_to_string(&keep).expect("kept"), "precious\n", "{}", at.display());
            std::fs::remove_dir_all(ws.join(".git/worktrees").join(&name)).expect("the next one");
        }
        assert!(std::fs::symlink_metadata(&link).is_ok(), "the link stays too");
    }
    // A worktree of its own is still removed.
    let wt = create_worktree(&s(&ws), "feature/own").expect("worktree").path;
    remove_worktree(&s(&ws), &wt, false).expect("removed");
    assert!(!Path::new(&wt).exists());
}
