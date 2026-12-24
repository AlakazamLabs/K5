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
//! - **Nothing is replaced**, by the same call that moves, but by
//!   [`take_over`].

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
    if below.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(no("it isn't a plain path".into()));
    }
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

/// Is `path` a plain file by its own name? A mark that is a link marks
/// nothing.
pub fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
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
    src.rename_new_to(&name, &dst, &new).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => refused(project_path, to, "something has that name"),
        _ => refused(project_path, from, format!("it can't be moved ({e})")),
    })
}

/// [`take`] that replaces the file `to`: never through a link.
pub fn take_over(project_path: &str, from: &Path, to: &Path) -> Result<(), String> {
    let (src, name) = no_link(project_path, from, false)?;
    let (dst, new) = no_link(project_path, to, true)?;
    src.rename_to(&name, &dst, &new).map_err(|e| refused(project_path, from, format!("it can't be moved ({e})")))
}

/// [`take`] to another name in the same folder.
pub fn call(project_path: &str, path: &Path, new: &str) -> Result<(), String> {
    if !is_one_name(std::ffi::OsStr::new(new)) {
        return Err(refused(project_path, path, "its new name isn't a plain name"));
    }
    take(project_path, path, &path.with_file_name(new))
}

/// Is `name` one plain name, not a way to somewhere?
pub fn is_one_name(name: &std::ffi::OsStr) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(n)), None) if n == name)
}

/// The names in the folder `dir`, each with whether it is a folder by itself:
/// all of them, or an error. Never through a link.
pub fn list(project_path: &str, dir: &Path) -> Result<Vec<(OsString, bool)>, String> {
    let no = |e: std::io::Error| refused(project_path, dir, format!("it can't be listed ({e})"));
    let (at, _) = no_link(project_path, &dir.join("x"), false)?;
    at.names().map_err(no)?.into_iter().map(|n| at.kind(&n).map(|k| (n, k == Some(Kind::Folder))).map_err(no)).collect()
}

/// Make the folder `dir`.
pub fn folder(project_path: &str, dir: &Path) -> Result<(), String> {
    by_the_rule(project_path, &dir.join("x"), true).map(|_| ())
}

/// Remove what K5 made at `path`: a file, a link (not what it leads to), or a
/// folder with all that is in it.
pub fn drop_made(project_path: &str, path: &Path) -> Result<(), String> {
    let (dir, name) = by_the_rule(project_path, path, false)?;
    gone(&dir, &name, 0).map_err(|e| refused(project_path, path, format!("it can't be removed ({e})")))
}

/// Remove `name` in `dir`, a folder with what is in it. Each level holds an
/// open folder, so there is an end to them.
fn gone(dir: &Folder, name: &std::ffi::OsStr, depth: usize) -> std::io::Result<()> {
    const DEEPEST: usize = 100;
    if dir.kind(name)? != Some(Kind::Folder) {
        return dir.remove(name);
    }
    if depth == DEEPEST {
        return Err(std::io::Error::other("its folders go too deep"));
    }
    let below = dir.child(name, false)?;
    for n in below.names()? {
        gone(&below, &n, depth + 1)?;
    }
    dir.remove_folder(name)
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
    at.remove_folder(&name).map_err(|e| refused(project_path, dir, format!("it can't be removed ({e})")))
}

/// Where what goes to the Trash waits, in K5's own folder: the Trash takes a
/// path, and may answer much later, and the way to a workspace's folder is
/// the workspace's to change by then.
fn on_its_way() -> PathBuf {
    crate::paths::k2_home().join("trash-out")
}

/// Send `path` to the Trash: out of its opened folder into one of K5's own,
/// and from there. `Ok`: it is gone from the workspace. What can't be moved
/// there in one step (another disk), and a link, is put aside in the
/// workspace instead.
pub fn trash(project_path: &str, path: &Path) -> Result<(), String> {
    let no = |e: std::io::Error| refused(project_path, path, format!("it can't go to the Trash ({e})"));
    let (dir, name) = no_link(project_path, path, false)?;
    match dir.kind(&name).map_err(no)? {
        None => return Ok(()),
        Some(Kind::Link) => return put_aside(project_path, path),
        Some(_) => {}
    }
    if thrown_away(&dir.real) {
        return gone(&dir, &name, 0).map_err(no);
    }
    let at = on_its_way().join(uuid::Uuid::new_v4().simple().to_string());
    fs::create_dir_all(&at).map_err(no)?;
    let waiting = Folder::open(&at).map_err(no)?;
    if let Err(e) = dir.rename_new_to(&name, &waiting, &name) {
        let _ = fs::remove_dir(&at);
        return if e.kind() == ErrorKind::CrossesDevices { put_aside(project_path, path) } else { Err(no(e)) };
    }
    let there = waiting.real.join(&name);
    match crate::safe_delete::trash(&there) {
        Ok(()) => {
            let _ = fs::remove_dir(&at);
            Ok(())
        }
        // It goes once the daemon is ready.
        Err(_) if crate::safe_delete::is_deferred(&there) => Ok(()),
        Err(why) => Err(match waiting.rename_new_to(&name, &dir, &name) {
            Ok(()) => {
                let _ = fs::remove_dir(&at);
                why
            }
            Err(e) => format!("{why}; it is in {} ({e})", there.display()),
        }),
    }
}

/// Keep `path` in the workspace, out of the way.
fn put_aside(project_path: &str, path: &Path) -> Result<(), String> {
    let Some(name) = path.file_name() else { return Err(refused(project_path, path, "it has no name")) };
    take(project_path, path, &free(&crate::workspace_dot_dir(project_path).join("migration/legacy").join(name)))
}

/// Is a workspace whose folder is really `real` a throwaway one (the system's
/// temp folder)? Nothing of it goes to the person's Trash.
fn thrown_away(real: &Path) -> bool {
    #[cfg(test)]
    if tests::KEEP.with(|k| k.get()) {
        return false;
    }
    real.starts_with(canon(&std::env::temp_dir()))
}

/// What the Trash still has to take: what `deferred` says, and what an
/// earlier start left on its way. The log says how much and where, so a Trash
/// that never answers is seen; an old folder gets here once, not at each
/// start.
pub fn still_to_trash(mut deferred: Vec<PathBuf>) -> Vec<PathBuf> {
    let children = |dir: &Path| fs::read_dir(dir).map(|all| all.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default();
    for at in children(&canon(&on_its_way())) {
        // An empty one is done.
        if fs::remove_dir(&at).is_err() {
            deferred.extend(children(&at).into_iter().filter(|p| !deferred.contains(p)).collect::<Vec<_>>());
        }
    }
    if !deferred.is_empty() {
        crate::log_debug!("[old-layout] {} item(s) wait for the Trash in {}", deferred.len(), on_its_way().display());
    }
    deferred
}

#[cfg(test)]
#[path = "own_file_moves_tests.rs"]
mod tests;
