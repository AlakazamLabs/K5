//! The places on a server that are nobody's workspace files for a login below
//! Admin, whatever workspace holds them: asked where a mail's file is saved,
//! where a database dump is put or read, and what an archive unpacks to.
//!
//! - K2's own folder, under every name it has or had, and a folder holding it;
//! - the credential folders ([`crate::agent_fence::HOME_NEVER`]);
//! - all of a workspace whose folder holds the user's home or K2's own folder;
//! - a file with a second name (a hard link), which can't be traced.
//!
//! An agent brought back from the archive ([`ClosedPlaces::brought_back`]) is
//! a workspace like any other: its folder, and nothing beside it, is open.
//!
//! Where a path leads is the caller's to resolve first ([`resolve`]).

use std::path::{Path, PathBuf};

/// Why a place is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    ProductHome,
    Credentials,
}

/// The user's home and K2's own folder as they are now.
pub struct ClosedPlaces {
    home: PathBuf,
    k2_home: PathBuf,
    /// K2's own folder under every name, as given and as resolved.
    spots: Vec<PathBuf>,
}

/// `p` as resolved (as far as it exists) and as given.
fn both(p: PathBuf) -> [PathBuf; 2] {
    [resolve(&p).unwrap_or_else(|| p.clone()), p]
}

impl ClosedPlaces {
    pub fn now() -> ClosedPlaces {
        let home = crate::paths::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent-k2-home"));
        let k2_home = crate::paths::k2_home();
        // K2's home in this user home, and every name it has had or will have
        // there: the same names as a workspace's own folder.
        let spots = [k2_home.clone(), crate::paths::k2_home_in(&home)]
            .into_iter()
            .chain(crate::paths::WORKSPACE_DOT_DIR_NAMES.iter().map(|n| home.join(n)))
            .flat_map(both)
            .collect();
        ClosedPlaces { home, k2_home, spots }
    }

    /// Does the workspace folder `root` (resolved) hold the user's home or
    /// K2's own folder (`/`, `~`)? Then nothing in it is a login's below Admin.
    pub fn too_wide(&self, root: &Path) -> bool {
        [&self.home, &self.k2_home].into_iter().flat_map(|p| both(p.clone())).any(|p| p.starts_with(root))
    }

    /// Why `real` (resolved) is closed; `None`: it isn't.
    pub fn why(&self, real: &Path) -> Option<Closed> {
        if self.spots.iter().any(|k| real.starts_with(k) || k.starts_with(real)) {
            return Some(Closed::ProductHome);
        }
        self.credentials(real, None)
    }

    /// Is `real` in a credential folder, or one holding it? `own`: a folder
    /// inside K2's own one that is no reason by itself.
    fn credentials(&self, real: &Path, own: Option<&Path>) -> Option<Closed> {
        let fence = crate::agent_fence::AgentReach { home: &self.home, k2_home: &self.k2_home, workspace: real, tmp_dir: own, fenced: false };
        crate::agent_fence::resolved_refusal(&fence, real, real).map(|_| Closed::Credentials)
    }

    /// [`ClosedPlaces::why`] for `real` in the workspace folder `root` (both
    /// resolved): what an agent brought back has in its folder is its own.
    pub fn why_in(&self, root: &Path, real: &Path) -> Option<Closed> {
        if self.brought_back(root) && real.starts_with(root) {
            return self.credentials(real, Some(root));
        }
        self.why(real)
    }

    /// Is the workspace folder `root` (resolved) an agent's own one in the
    /// archive of K2's own folder (`archive/<name>`)?
    pub fn brought_back(&self, root: &Path) -> bool {
        both(self.k2_home.clone()).into_iter().flat_map(|k| both(k.join("archive"))).any(|a| root.parent() == Some(a.as_path()))
    }

    /// Is `real` (resolved), in the workspace folder `root` (resolved), closed
    /// to a login below Admin?
    pub fn closed_in(&self, root: &Path, real: &Path) -> bool {
        self.too_wide(root) || self.why_in(root, real).is_some() || has_second_name(real)
    }
}

/// May a login below Admin not put anything at `real` in the workspace folder
/// `root` (both resolved)? A closed place, and the workspace's own K2 folder
/// and git's.
pub fn closed_to_new(root: &Path, real: &Path) -> bool {
    ClosedPlaces::now().closed_in(root, real) || real.strip_prefix(root).is_ok_and(in_own_folders)
}

/// Is `rel` (in a workspace) in the workspace's own K2 folder, under any of its
/// names, or in git's?
pub fn in_own_folders(rel: &Path) -> bool {
    rel.components().any(|part| {
        let name = part.as_os_str().to_string_lossy();
        crate::paths::is_workspace_dot_dir(&name) || crate::paths::is_git_dir(&name)
    })
}

/// Has the file at `real` a second name? It may be a protected file's.
pub fn has_second_name(real: &Path) -> bool {
    std::fs::symlink_metadata(real).is_ok_and(|m| of_two_names(&m))
}

/// [`has_second_name`] of a file that was looked at, or opened, already.
pub fn of_two_names(m: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.is_file() && m.nlink() > 1
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        false
    }
}

/// `path` resolved: links and `..` followed in the part that exists, the rest
/// appended by name. `None` when it can't be resolved safely: a dangling or
/// looping link, or a `..` past what exists.
pub fn resolve(path: &Path) -> Option<PathBuf> {
    let mut existing = path;
    let mut rest = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        // `file_name` is `None` for a path ending in `..`: refused.
        rest.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?;
    }
    let mut real = dunce::canonicalize(existing).ok()?;
    real.extend(rest.into_iter().rev());
    Some(real)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_closed_under_every_name_and_a_plain_one_is_open() {
        let t = crate::test_env::TempHome::new();
        let user = dunce::canonicalize(t.path()).expect("the user's home");
        let ws = user.join("work");
        std::fs::create_dir_all(&ws).expect("a workspace");
        std::fs::write(ws.join("a.md"), "a").expect("a file");
        std::fs::write(ws.join("b.md"), "b").expect("a file");
        std::fs::hard_link(ws.join("b.md"), ws.join("c.md")).expect("a second name");
        std::os::unix::fs::symlink(user.join("gone"), ws.join("dangling")).expect("a link");
        let p = ClosedPlaces::now();
        for (root, wide) in [(user.as_path(), true), (Path::new("/"), true), (ws.as_path(), false)] {
            assert_eq!(p.too_wide(root), wide, "{}", root.display());
        }
        for (rel, why) in [
            (".k2/x", Some(Closed::ProductHome)), (".k5/x", Some(Closed::ProductHome)), (".k2so/x", Some(Closed::ProductHome)),
            ("", Some(Closed::ProductHome)), (".azure/x", Some(Closed::Credentials)), (".claude/x", Some(Closed::Credentials)), ("work/a.md", None),
        ] {
            assert_eq!(p.why(&user.join(rel)), why, "{rel}");
        }
        for (name, closed) in [("a.md", false), ("b.md", true), ("c.md", true), ("new.md", false)] {
            assert_eq!(p.closed_in(&ws, &ws.join(name)), closed, "{name}");
        }
        let k = dunce::canonicalize(crate::paths::k2_home()).expect("the product's own folder");
        for (root, at, closed) in [
            ("archive/old", "archive/old/a.md", false), ("archive/old", "archive/other/a.md", true), ("archive", "archive/old/a.md", true),
            ("archive/old/deep", "archive/old/deep/a.md", true), ("agents/old", "agents/old/a.md", true), ("", "archive/old/a.md", true),
        ] {
            assert_eq!(p.closed_in(&k.join(root), &k.join(at)), closed, "{at} for {root}");
        }
        assert_eq!(resolve(&ws.join("x/y")), Some(ws.join("x/y")));
        assert_eq!(resolve(&ws.join("dangling")), None);
        assert_eq!(resolve(&ws.join("x/..")), None);
    }

    /// A user's home that is itself a link, with nothing of the product's or
    /// a credential's in it yet: the places are known by where they will be.
    #[test]
    fn places_that_arent_there_yet_are_closed_under_a_linked_home() {
        let t = crate::test_env::TempHome::new();
        let base = dunce::canonicalize(t.path()).expect("a folder");
        let real = base.join("real");
        std::fs::create_dir_all(real.join("work")).expect("the home");
        std::os::unix::fs::symlink(&real, base.join("linked")).expect("a link");
        let _home = crate::test_env::EnvVar::set("HOME", base.join("linked"));
        let p = ClosedPlaces::now();
        assert!(!crate::paths::k2_home().exists(), "nothing is made yet");
        assert!(p.too_wide(&real) && !p.too_wide(&real.join("work")));
        for (rel, why) in [
            (".k2/x", Some(Closed::ProductHome)), (".k5/x", Some(Closed::ProductHome)), (".k2so", Some(Closed::ProductHome)),
            (".ssh/x", Some(Closed::Credentials)), ("work/a.md", None),
        ] {
            assert_eq!(p.why(&real.join(rel)), why, "{rel}");
        }
        // The folder the product keeps its retired agents in, a link too.
        let k = crate::paths::k2_home();
        std::fs::create_dir_all(real.join("kept/old")).expect("a retired agent");
        std::fs::create_dir_all(&k).expect("the product's own folder");
        std::os::unix::fs::symlink(real.join("kept"), k.join("archive")).expect("a link");
        let old = dunce::canonicalize(k.join("archive/old")).expect("it");
        let p = ClosedPlaces::now();
        assert!(p.brought_back(&old) && !p.closed_in(&old, &old.join("a.md")));
    }
}
