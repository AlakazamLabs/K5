//! The files of the folder `k2 app init` works in: read and written where
//! they really are ([`crate::inside`]).

use std::path::{Path, PathBuf};

use crate::confined_fs;
use crate::inside::{self, Links};

/// The biggest file a plan reads.
const MAX: u64 = 8 * 1024 * 1024;

pub(super) struct Repo {
    root: PathBuf,
    links: Links,
    folder: PathBuf,
}

/// Why a file wasn't written.
pub(super) enum Failed {
    /// It isn't a file this run may use, and why.
    Refused(String),
    Io(std::io::Error),
}

impl Repo {
    /// `only_in`: as [`super::Options::only_in`].
    pub(super) fn new(only_in: Option<&Path>, folder: &Path) -> Repo {
        let links = if only_in.is_some() { Links::Inside } else { Links::Anywhere };
        Repo { root: only_in.unwrap_or(folder).to_path_buf(), links, folder: folder.to_path_buf() }
    }

    pub(super) fn folder(&self) -> &Path {
        &self.folder
    }

    fn at(&self, rel: &str) -> Result<inside::Place, String> {
        inside::place(&self.root, &self.folder.join(rel), self.links)
    }

    /// The text of `rel`; `Ok(None)`: nothing is there, and a file may be put
    /// there. `Err`: why it isn't used.
    pub(super) fn text(&self, rel: &str) -> Result<Option<String>, String> {
        self.at(rel)?.text(MAX)
    }

    /// [`Repo::text`] of `name` in the folder's own dot folder.
    pub(super) fn dot_dir_text(&self, name: &str) -> Result<Option<String>, String> {
        inside::place(&self.root, &crate::workspace_dir::workspace_dot_dir(&self.folder).join(name), self.links)?.text(MAX)
    }

    /// Something this run may use is at `rel`.
    pub(super) fn has(&self, rel: &str) -> bool {
        self.at(rel).is_ok_and(|p| p.there)
    }

    /// Make `rel` with `text`; `Ok(false)`: something is there.
    pub(super) fn write_new(&self, rel: &str, text: &str) -> Result<bool, Failed> {
        let p = self.at(rel).map_err(Failed::Refused)?;
        confined_fs::write_new_file(&p.root, &p.rel, text.as_bytes()).map_err(Failed::Io)
    }

    /// Put `text` in `rel` when it still holds `before`; `Ok(false)`: it
    /// holds something else, or is gone.
    pub(super) fn replace(&self, rel: &str, before: &str, text: &str) -> Result<bool, Failed> {
        self.at(rel).and_then(|p| p.edit(before, text)).map_err(Failed::Refused)
    }
}
