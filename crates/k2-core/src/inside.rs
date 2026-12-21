//! Where a name below a folder really is, links followed.
//!
//! People link subfolders of a workspace to other parts of it, so a link is
//! fine as long as it stays inside. Whether one may lead outside is the
//! caller's to say ([`Links`]): not in a workspace that is held to its folder
//! (`own_file::held`).
//! [`place`] follows the links once and gives the real place as `root` +
//! `rel` with none in it; [`confined_fs`] then walks `rel` from the opened
//! `root` and follows none, so a folder swapped for a link after the look is
//! refused, not followed.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::confined_fs;
use crate::workspace::own_file;

/// The biggest file [`Place::edit`] reads in a held workspace.
const EDIT_MAX: u64 = 8 * 1024 * 1024;

/// Where links may lead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Links {
    /// Only to places in the folder, and there not into another workspace
    /// that is held to its own.
    Inside,
    /// Wherever `own_file::may_follow` lets this caller go: not in the
    /// product's own folder, a credential folder or a workspace held to its
    /// folder (there another agent says what a link leads to).
    Anywhere,
}

/// A real place, with no link in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// A folder that is there, links resolved: the one given, or for a place
    /// outside it the nearest one.
    pub root: PathBuf,
    /// Below `root`: plain names, none of them a link when it was looked at.
    pub rel: PathBuf,
    /// Something is there. When not, folders of `rel` may be missing too.
    pub there: bool,
    given: PathBuf,
    links: Links,
}

/// Where `path`, a name below `root`, really is. `Err` says why it isn't
/// used, in words that fit after "<path>: ": a link leads out of `root` (with
/// [`Links::Inside`]), nowhere or into a held workspace, or it is in the
/// product's own folder or a credential folder.
pub fn place(root: &Path, path: &Path, links: Links) -> Result<Place, String> {
    let given = dunce::canonicalize(root).map_err(|e| format!("{} can't be opened ({})", root.display(), e.kind()))?;
    let mut found = None;
    for at in path.ancestors() {
        match std::fs::symlink_metadata(at) {
            Ok(_) => {
                found = Some(at);
                break;
            }
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(e) => return Err(format!("it can't be looked at ({})", e.kind())),
        }
    }
    let Some(at) = found else { return Err("there is no such folder".into()) };
    let at_real = dunce::canonicalize(at).map_err(|e| match e.kind() {
        ErrorKind::NotFound => "a link in its path leads nowhere".to_string(),
        k => format!("a link in its path can't be followed ({k})"),
    })?;
    let missing = path.strip_prefix(at).unwrap_or(Path::new(""));
    let there = missing.as_os_str().is_empty();
    let real = if there { at_real.clone() } else { at_real.join(missing) };
    if links == Links::Inside && !real.starts_with(&given) {
        return Err(format!("it leads outside {}", given.display()));
    }
    // Asked as for a write: what is looked for here is made or changed.
    own_file::may_follow(&given.to_string_lossy(), &real, true)?;
    let (root, rel) = match real.strip_prefix(&given) {
        Ok(rel) => (given.clone(), rel.to_path_buf()),
        Err(_) if !there => (at_real, missing.to_path_buf()),
        Err(_) => match (real.parent(), real.file_name()) {
            (Some(dir), Some(name)) => (dir.to_path_buf(), PathBuf::from(name)),
            _ => return Err("it isn't a file".into()),
        },
    };
    confined_fs::check_rel(&rel).map_err(|e| e.to_string())?;
    Ok(Place { root, rel, there, given, links })
}

impl Place {
    /// The text there, at most `max` bytes. `Ok(None)`: nothing is there. A
    /// file with a second name (a hard link) isn't read: nothing says where
    /// its other name is.
    pub fn text(&self, max: u64) -> Result<Option<String>, String> {
        match self.links {
            Links::Anywhere => own_file::text_linked(&self.given.to_string_lossy(), &self.root.join(&self.rel), max).map_err(|r| r.why),
            Links::Inside => match confined_fs::read_file(&self.root, &self.rel, max).map_err(|e| e.to_string())? {
                None => Ok(None),
                Some(b) => String::from_utf8(b).map(Some).map_err(|_| "it isn't UTF-8 text".into()),
            },
        }
    }

    /// Put `text` in the file there when it still holds exactly `before`, in
    /// place: it stays the same file, with its mode. `Ok(false)`: it holds
    /// something else, or is gone. The file is checked once it is open, and
    /// what is compared is what is written.
    pub fn edit(&self, before: &str, text: &str) -> Result<bool, String> {
        use std::io::{Read, Seek, Write};
        let said = |e: std::io::Error| e.to_string();
        if self.links == Links::Inside {
            if confined_fs::read_file(&self.root, &self.rel, EDIT_MAX).map_err(said)?.as_deref() != Some(before.as_bytes()) {
                return Ok(false);
            }
            return confined_fs::write_file(&self.root, &self.rel, text.as_bytes(), None).map(|()| true).map_err(said);
        }
        let opened = own_file::open_linked_to_edit(&self.given.to_string_lossy(), &self.root.join(&self.rel)).map_err(|r| r.why)?;
        let Some((mut f, _)) = opened else { return Ok(false) };
        let mut now = Vec::new();
        (&f).take(before.len() as u64 + 1).read_to_end(&mut now).map_err(said)?;
        if now != before.as_bytes() {
            return Ok(false);
        }
        f.rewind().and_then(|()| f.set_len(0)).and_then(|()| f.write_all(text.as_bytes())).map(|()| true).map_err(said)
    }
}

#[cfg(test)]
#[path = "inside_tests.rs"]
mod tests;
