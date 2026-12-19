//! When two spellings name one folder, and which folders are one project.
//!
//! K2 stores a workspace's path as it was given; a tool writes the folder it
//! finds itself in. A link, letter case on a Mac, a slash at the end or
//! Windows' separators make the two differ.

use super::*;

/// One spelling of a folder: where it really is on the disk, with no slash
/// at the end. What is gone from the disk (a finished worktree) keeps its
/// own name under the nearest folder that is there.
fn real_folder(path: &str) -> String {
    let path = Path::new(path.trim());
    for there in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let Ok(real) = dunce::canonicalize(there) else { continue };
        let gone = path.strip_prefix(there).unwrap_or(Path::new(""));
        let real = real.join(gone).to_string_lossy().into_owned();
        return if cfg!(windows) { windows_cwd_key(&real) } else { real.trim_end_matches('/').to_string() };
    }
    path.to_string_lossy().into_owned()
}

/// Are `a` and `b` one folder?
pub fn same_folder(a: &str, b: &str) -> bool {
    same_cwd(a, b.trim_end_matches('/')) || real_folder(a) == real_folder(b)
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
        let root = project_root(folder).trim_end_matches('/').to_string();
        Self { real: real_folder(&root), root }
    }

    pub fn has(&self, folder: &str) -> bool {
        let root = project_root(folder).trim_end_matches('/');
        root == self.root || real_folder(root) == self.real
    }

    /// The root as K2 and as a tool may have written it.
    pub(super) fn spellings(&self) -> Vec<&str> {
        let mut out = vec![self.root.as_str(), self.real.as_str()];
        out.dedup();
        out
    }
}
