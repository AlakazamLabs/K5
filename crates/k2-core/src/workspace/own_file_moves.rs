//! The steps the moves at the start of the daemon are made of: take a file or
//! a folder of the workspace to another place in it, and remove or trash
//! what is no longer used.
//!
//! Each step is taken from opened and checked folders, whatever the caller
//! looked at before, and never copies: what can't be moved in one step stays
//! where it is, and the caller hears it.
//!
//! - **Where something is taken from** is reached from the workspace's folder
//!   name by name, never through a link.
//! - **Where it goes, and what is removed**: the same for a workspace that is
//!   [`held`] to its folder. For others a folder may be one that somebody
//!   keeps elsewhere, by the rule every own file follows; nothing is ever
//!   replaced there.
//! - **What has the name itself** is moved or removed as a name, be it a link.

use std::ffi::OsString;

use super::folder::Folder;
use super::*;

fn refused(project_path: &str, path: &Path, why: impl std::fmt::Display) -> String {
    String::from(Refused { file: shown(Path::new(project_path), path), why: why.to_string(), writing: true })
}

/// The folder `path` is in, opened from the workspace's folder without
/// following a link (`make`: what is missing is made), and `path`'s name.
fn no_link(project_path: &str, path: &Path, make: bool) -> Result<(Folder, OsString), String> {
    let project = Path::new(project_path);
    let no = |why: String| refused(project_path, path, why);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return Err(no("it has no folder".into())) };
    let below = dir.strip_prefix(project).map_err(|_| no("it isn't in the workspace".into()))?;
    // Asked before a folder is made.
    if let Some(why) = refusal(None, project, path, &canon(project).join(below).join(name), 1, true) {
        return Err(no(why));
    }
    let top = Folder::open(project).map_err(|e| no(format!("the workspace can't be opened ({})", e.kind())))?;
    let at = if make { top.make(below) } else { top.below(below) };
    let at = at.map_err(|e| no(format!("its folder can't be opened ({e})")))?;
    match refusal(None, project, path, &at.real.join(name), 1, true) {
        Some(why) => Err(no(why)),
        None => Ok((at, name.to_os_string())),
    }
}

/// [`no_link`] for a workspace held to its folder, else the folder as for
/// every own file.
fn by_the_rule(project_path: &str, path: &Path, make: bool) -> Result<(Folder, OsString), String> {
    if held(project_path) {
        return no_link(project_path, path, make);
    }
    if let Some(dir) = path.parent().filter(|d| make && !d.is_dir()) {
        make_dir(project_path, dir)?;
    }
    entry_folder(Path::new(project_path), path).map_err(String::from)
}

/// Does something have the name `path`? A link counts, wherever it leads.
pub fn taken(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Is `path` a folder by its own name, not a link to one?
pub fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// `path`, or `path-2` and so on: the first name that nothing has.
pub fn free(path: &Path) -> PathBuf {
    let Some(name) = path.file_name().filter(|_| taken(path)) else { return path.to_path_buf() };
    (2u32..)
        .map(|n| {
            let mut name = name.to_os_string();
            name.push(format!("-{n}"));
            path.with_file_name(name)
        })
        .find(|p| !taken(p))
        .unwrap_or_else(|| path.to_path_buf())
}

/// Move `from` to `to`, whose missing folders are made. `Err`, and `from` is
/// where it was: something has the name `to`, or it can't be done in one step.
pub fn take(project_path: &str, from: &Path, to: &Path) -> Result<(), String> {
    let (src, name) = no_link(project_path, from, false)?;
    let (dst, new) = by_the_rule(project_path, to, true)?;
    if taken(&dst.real.join(&new)) {
        return Err(refused(project_path, to, "something has that name"));
    }
    src.rename_to(&name, &dst, &new).map_err(|e| refused(project_path, from, format!("it can't be moved ({e})")))
}

/// [`take`] that replaces the file `to`: never through a link.
pub fn take_over(project_path: &str, from: &Path, to: &Path) -> Result<(), String> {
    let (src, name) = no_link(project_path, from, false)?;
    let (dst, new) = no_link(project_path, to, true)?;
    src.rename_to(&name, &dst, &new).map_err(|e| refused(project_path, from, format!("it can't be moved ({e})")))
}

/// Give `path` another name in its folder.
pub fn call(project_path: &str, path: &Path, new: &str) -> Result<(), String> {
    let (dir, name) = by_the_rule(project_path, path, false)?;
    dir.rename_to(&name, &dir, std::ffi::OsStr::new(new)).map_err(|e| refused(project_path, path, format!("it can't be renamed ({e})")))
}

/// Make the folder `dir`.
pub fn folder(project_path: &str, dir: &Path) -> Result<(), String> {
    by_the_rule(project_path, &dir.join("x"), true).map(|_| ())
}

/// Remove what K5 made at `path`: a file, a link (not what it leads to), or a
/// folder with all that is in it.
pub fn drop_made(project_path: &str, path: &Path) -> Result<(), String> {
    fn empty(dir: &Folder) -> std::io::Result<()> {
        for entry in fs::read_dir(&dir.real)? {
            gone(dir, &entry?.file_name())?;
        }
        Ok(())
    }
    fn gone(dir: &Folder, name: &std::ffi::OsStr) -> std::io::Result<()> {
        if is_folder(&dir.real.join(name)) {
            empty(&dir.child(name, false)?)?;
        }
        dir.remove(name)
    }
    let (dir, name) = by_the_rule(project_path, path, false)?;
    gone(&dir, &name).map_err(|e| refused(project_path, path, format!("it can't be removed ({e})")))
}

/// [`drop_made`] for a file in a workspace's `.k2` folder, when only its
/// path is at hand.
pub fn drop_in_dot_dir(file: &Path) -> Result<(), String> {
    match workspace_of(file) {
        Some(ws) => drop_made(&ws, file),
        None => Err(no_workspace(file, true).into()),
    }
}

/// Remove the folder `dir` if nothing is in it.
pub fn drop_empty(project_path: &str, dir: &Path) -> Result<(), String> {
    let (at, name) = no_link(project_path, dir, false)?;
    if !is_folder(&at.real.join(&name)) {
        return Err(refused(project_path, dir, "it isn't a folder"));
    }
    at.remove(&name).map_err(|e| refused(project_path, dir, format!("it can't be removed ({e})")))
}

/// Send `path` to the Trash. The Trash takes a path: the folder it is in is
/// checked right before, and named by where it really is.
pub fn trash(project_path: &str, path: &Path) -> Result<(), String> {
    if !taken(path) {
        return Ok(());
    }
    let (dir, name) = no_link(project_path, path, false)?;
    crate::safe_delete_scratch::scratch_safe_trash(dir.real.join(name))
}

#[cfg(test)]
#[path = "own_file_moves_tests.rs"]
mod tests;
