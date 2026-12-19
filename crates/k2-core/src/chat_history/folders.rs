//! When two spellings name one folder, and which folders are one project.
//!
//! K2 stores a workspace's path as it was given; a tool writes the folder it
//! finds itself in. A link, letter case on a Mac, a slash at the end or
//! Windows' separators make the two differ.

use super::*;

/// `path` with no slash at the end; the disk's root stays `/`.
pub fn without_end_slash(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && path.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

/// One spelling of a folder: where it really is on the disk, with no slash
/// at the end. What is gone from the disk (a finished worktree) keeps its
/// own name under the nearest folder that is there.
fn real_folder(path: &str) -> String {
    let path = Path::new(path.trim());
    for there in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let Ok(real) = dunce::canonicalize(there) else { continue };
        let gone = path.strip_prefix(there).unwrap_or(Path::new(""));
        let real = real.join(gone).to_string_lossy().into_owned();
        return if cfg!(windows) { windows_cwd_key(&real) } else { without_end_slash(&real).to_string() };
    }
    path.to_string_lossy().into_owned()
}

/// Are `a` and `b` one folder? No folder (`""`) is none.
pub fn same_folder(a: &str, b: &str) -> bool {
    if a.trim().is_empty() || b.trim().is_empty() {
        return false;
    }
    same_cwd(a, without_end_slash(b)) || same_cwd(b, without_end_slash(a)) || real_folder(a) == real_folder(b)
}

/// The project folder a worktree under its `.worktrees/` belongs to; any
/// other folder is its own.
fn project_root(folder: &str) -> &str {
    let cut = folder.find("/.worktrees/").or_else(|| if cfg!(windows) { folder.find("\\.worktrees\\") } else { None });
    cut.map_or(folder, |at| &folder[..at])
}

/// One project's folders, the root and the worktrees under it: what a search
/// for a folder's newest conversation looks through.
pub struct Family {
    root: String,
    real: String,
}

impl Family {
    pub fn of(folder: &str) -> Self {
        let root = without_end_slash(project_root(folder)).to_string();
        Self { real: real_folder(&root), root }
    }

    pub fn has(&self, folder: &str) -> bool {
        let root = without_end_slash(project_root(folder));
        if root.trim().is_empty() || self.root.trim().is_empty() {
            return false;
        }
        root == self.root || real_folder(root) == self.real
    }

    /// The root as K2 and as a tool may have written it.
    pub fn spellings(&self) -> Vec<&str> {
        let mut out = vec![self.root.as_str(), self.real.as_str()];
        out.dedup();
        out
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The disk's root is a folder; no folder at all is none.
    #[test]
    fn the_root_is_a_folder_and_nothing_is_none() {
        assert!(same_folder("/", "/") && same_folder("/", "//"));
        assert!(!same_folder("/", "") && !same_folder("", "") && !same_folder("", "/"));
        assert!(!Family::of("/").has("") && !Family::of("").has(""));
        assert!(Family::of("/").has("/"));
    }

    #[test]
    fn links_and_a_slash_at_the_end_name_the_same_folder() {
        let tmp = crate::test_env::TempHome::new();
        let (real, link) = (tmp.path().join("repo"), tmp.path().join("link"));
        std::fs::create_dir(&real).expect("folder");
        std::os::unix::fs::symlink(&real, &link).expect("link");
        let (real, link) = (real.to_string_lossy().into_owned(), link.to_string_lossy().into_owned());
        assert!(same_folder(&link, &real) && same_folder(&format!("{real}/"), &link));
        // A worktree that is gone from the disk is still its project's.
        assert!(same_folder(&format!("{link}/.worktrees/gone"), &format!("{real}/.worktrees/gone/")));
        assert!(Family::of(&format!("{link}/.worktrees/gone")).has(&real));
        assert!(!same_folder(&format!("{real}/.worktrees/gone"), &real));
        assert!(!same_folder(&real, &format!("{real}-2")) && !Family::of(&real).has(&format!("{real}-2")));
        assert!(!Family::of(&real).has(&format!("{real}/apps/nested")), "a folder inside is a project of its own");
    }

    /// A Mac's disk takes `Repo` and `repo` for one folder.
    #[cfg(target_os = "macos")]
    #[test]
    fn letter_case_on_a_mac_names_the_same_folder() {
        let tmp = crate::test_env::TempHome::new();
        std::fs::create_dir(tmp.path().join("Repo")).expect("folder");
        let (upper, lower) = (tmp.path().join("Repo"), tmp.path().join("repo"));
        assert!(lower.is_dir(), "this disk tells Repo from repo: the test needs one that doesn't");
        let (upper, lower) = (upper.to_string_lossy().into_owned(), lower.to_string_lossy().into_owned());
        assert!(same_folder(&upper, &lower));
        assert!(Family::of(&format!("{lower}/.worktrees/feat")).has(&upper));
    }
}
