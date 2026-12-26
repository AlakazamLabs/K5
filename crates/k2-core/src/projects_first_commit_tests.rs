//! The first commit of Add workspace ([`super::init_and_first_commit`]):
//! what people do every day, and a folder that is a repository already.

use super::init_and_first_commit;
use crate::git_fixture as fx;
use std::path::{Path, PathBuf};

fn s(p: &Path) -> &str {
    p.to_str().expect("utf8 path")
}

/// A program that leaves its name in `ran` and then does `tail`.
fn program(home: &Path, name: &str, tail: &str) -> String {
    let p = home.join(format!("{name}.sh"));
    crate::test_env::write_executable(&p, &format!("#!/bin/sh\necho {name} >> '{}'\n{tail}\n", home.join("ran").display()));
    p.display().to_string()
}

fn ran(home: &Path) -> String {
    std::fs::read_to_string(home.join("ran")).unwrap_or_default()
}

/// The person's own git settings, as `git config --global` writes them.
fn global(home: &Path, more: &str) {
    std::fs::write(home.join(".gitconfig"), format!("[user]\n\tname = Ana\n\temail = ana@example.com\n{more}")).expect("the person's settings");
}

fn folder(home: &Path, name: &str) -> PathBuf {
    let d = home.join(name);
    std::fs::create_dir_all(&d).expect("folder");
    std::fs::write(d.join("notes.txt"), "text\n").expect("a file");
    d
}

fn last(d: &Path) -> String {
    fx::git(d, &["log", "-1", "--format=%an <%ae> %s"])
}

/// Signs as gpg answers git.
const SIGNS: &str = "cat > /dev/null\nprintf '\\n[GNUPG:] SIG_CREATED \\n' >&2\nprintf -- '-----BEGIN PGP SIGNATURE-----\\n\\nx\\n-----END PGP SIGNATURE-----\\n'";

/// A folder without a repository: their name, their signing, and a filter
/// they have for all their repositories, as large files are set up. Hooks of
/// theirs are off for every git call of the server.
#[test]
fn a_new_folder_gets_its_first_commit_as_the_person_set_git_up() {
    let t = crate::test_env::TempHome::new();
    let home = t.path().to_path_buf();
    let hooks = home.join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks");
    std::fs::rename(program(&home, "hook", "exit 0"), hooks.join("post-commit")).expect("a hook");
    global(
        &home,
        &format!(
            "[commit]\n\tgpgSign = true\n[gpg]\n\tprogram = {}\n[filter \"lfs\"]\n\tclean = {}\n\tsmudge = cat\n\trequired = true\n[core]\n\thooksPath = {}\n",
            program(&home, "signer", SIGNS),
            program(&home, "large-files", "cat"),
            hooks.display()
        ),
    );
    let d = folder(&home, "new");
    std::fs::write(d.join(".gitattributes"), "*.txt filter=lfs\n").expect("attributes");
    init_and_first_commit(s(&d), "main", false).expect("a first commit");
    assert_eq!(last(&d), "Ana <ana@example.com> Initial commit");
    assert_eq!(ran(&home), "signer\n", "signed with their program");
    assert!(fx::git(&d, &["cat-file", "commit", "HEAD"]).contains("BEGIN PGP SIGNATURE"));
    // Nobody is watching: not signed.
    let d = folder(&home, "later");
    init_and_first_commit(s(&d), "trunk", true).expect("a first commit");
    assert_eq!((fx::git(&d, &["branch", "--show-current"]).as_str(), ran(&home).as_str()), ("trunk", "signer\n"));
}

/// The doors themselves: an empty folder and one with files become a
/// workspace with a first commit; a repository is opened as it is, also one
/// whose settings name programs, as commit hooks and signing are often set up.
#[test]
fn folders_and_repositories_open_as_workspaces() {
    let t = crate::test_env::TempHome::new();
    crate::db::init_for_tests();
    let home = t.path().to_path_buf();
    global(&home, &format!("[commit]\n\tgpgSign = true\n[gpg]\n\tprogram = {}\n", program(&home, "signer", SIGNS)));
    let empty = home.join("empty");
    std::fs::create_dir_all(&empty).expect("folder");
    for d in [&empty, &folder(&home, "with-files")] {
        let p = super::projects_init_git_and_open_ex(s(d), None, false, false, false).expect("a workspace");
        assert_eq!(p.path, s(d));
        assert_eq!(last(d), "Ana <ana@example.com> Initial commit");
    }
    assert_eq!(ran(&home), "signer\nsigner\n");
    let own = folder(&home, "own");
    fx::git(&own, &["init", "-q"]);
    fx::git(&own, &["add", "."]);
    fx::git(&own, &["commit", "-q", "-m", "mine"]);
    for (k, v) in [("core.hooksPath", ".husky"), ("commit.gpgSign", "true"), ("gpg.program", "gpg2"), ("filter.lfs.clean", "git-lfs clean -- %f")] {
        fx::git(&own, &["config", k, v]);
    }
    let added = super::projects_add_from_path_ex(s(&own), false, false, false).expect("opened");
    assert!(matches!(added, super::AddFromPathResult::Project(ref p) if p.path == s(&own)), "opened as it is");
    assert_eq!(fx::git(&own, &["rev-list", "--count", "HEAD"]), "1", "nothing was committed");
}

/// A folder in a repository gets one of its own, whatever the one above says.
#[test]
fn a_folder_inside_a_repository_gets_its_own() {
    let t = crate::test_env::TempHome::new();
    let home = t.path().to_path_buf();
    global(&home, "");
    let above = folder(&home, "above");
    fx::git(&above, &["init", "-q"]);
    fx::git(&above, &["config", "user.name", "Parent"]);
    let d = folder(&above, "inside");
    init_and_first_commit(s(&d), "main", false).expect("a first commit");
    assert_eq!((last(&d).as_str(), ran(&home).as_str()), ("Ana <ana@example.com> Initial commit", ""));
}

/// A repository that is there already and names no program: `git init` typed
/// by hand, or the same step tried again. The commit is made.
#[test]
fn an_ordinary_repository_gets_its_first_commit() {
    let t = crate::test_env::TempHome::new();
    let home = t.path().to_path_buf();
    global(&home, "");
    let d = folder(&home, "by-hand");
    fx::git(&d, &["init", "-q"]);
    for (k, v) in [("user.name", "Bo"), ("user.email", "bo@example.com"), ("remote.origin.url", "https://example.com/x.git"), ("branch.main.merge", "refs/heads/main")] {
        fx::git(&d, &["config", k, v]);
    }
    init_and_first_commit(s(&d), "main", false).expect("a first commit");
    assert_eq!(last(&d), "Bo <bo@example.com> Initial commit");
    init_and_first_commit(s(&d), "main", false).expect("and once more");
    // An empty `.git`, and a kind of repository that not every reader knows.
    let d = folder(&home, "empty-git");
    std::fs::create_dir_all(d.join(".git")).expect("folder");
    init_and_first_commit(s(&d), "main", false).expect("a first commit");
    global(&home, "[init]\n\tdefaultRefFormat = reftable\n\tdefaultObjectFormat = sha256\n");
    let d = folder(&home, "newer-kind");
    init_and_first_commit(s(&d), "main", false).expect("a first commit");
    assert_eq!(last(&d), "Ana <ana@example.com> Initial commit");
}
