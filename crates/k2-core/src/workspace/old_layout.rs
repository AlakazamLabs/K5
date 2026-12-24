//! May the moves at the start of the daemon work on this workspace?
//!
//! Those moves bring a workspace's folders from an old layout to today's:
//! they move, merge and remove what they find under a handful of names. Each
//! of these names has to be a folder of the workspace by itself. If one is a
//! link, or can't be looked at, what is behind it is somebody's folder: none
//! of the moves runs for that workspace, none counts as done, and the reason
//! is in the log. Everything else at the start goes on.
//!
//! Every such move asks [`may_move`] itself, first; a test holds the list.
//! The two that bring heartbeats to their place ask [`heartbeats`], which has
//! the one exception.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The dot folder, under each of its names.
const DOT: [&str; 2] = [".k2", ".k2so"];
/// The names in it that a move takes from. A folder comes before what is in it.
const NAMES: [&str; 9] =
    ["agent", "agent/heartbeats", "agents", "agent-templates", "skills", "work", "work/inbox", "work/active", "work/done"];
/// Each folder in these is one more name...
const EACH_IN: [&str; 3] = ["agent/heartbeats", "agents", "agent-templates"];
/// ... and so are these in it.
const IN_EACH: [&str; 5] = ["work", "work/inbox", "work/active", "work/done", "heartbeats"];
/// An agent or a template of a name is merged into the skill of that name,
/// at any depth.
const MERGED_FROM: [&str; 2] = ["agents", "agent-templates"];
const MERGED_INTO: &str = "skills";

/// May the moves from an old layout run for the workspace at `project_path`?
/// If not, the log says why, once per workspace, reason and start.
///
/// It is the first look, so that nothing is left half done. That nothing
/// behind a link changes doesn't rest on it: the moves take every step with
/// [`super::own_file::moves`], and no other way (a test holds that too).
pub fn may_move(project_path: &str) -> bool {
    #[cfg(test)]
    if tests::GATE_OFF.with(|g| g.get()) {
        return true;
    }
    let Err(why) = check(Path::new(project_path)) else { return true };
    static SAID: Mutex<Option<HashSet<(String, String)>>> = Mutex::new(None);
    /// Then it starts over: a path can come from a request.
    const AT_MOST: usize = 1000;
    let mut said = SAID.lock().unwrap_or_else(|p| p.into_inner());
    let said = said.get_or_insert_with(HashSet::new);
    if said.len() >= AT_MOST {
        said.clear();
    }
    if said.insert((project_path.to_string(), why.clone())) {
        crate::log_debug!("[old-layout] {project_path}: its old folders are left as they are: {why}");
    }
    false
}

/// Is this workspace's dot folder K5's own? It is where the workspace is the
/// home folder (or it was, under an earlier name), and where K5's folder was
/// put there by its own setting. Then `agents` and `agent-templates` in it
/// are K5's too, and no old layout of the workspace's.
pub fn in_products_folder(project_path: &str) -> bool {
    let real = |p: &Path| dunce::canonicalize(p).ok();
    let home = crate::paths::home_dir().and_then(|h| real(&h));
    let own = real(&crate::paths::k2_home());
    (home.is_some() && home == real(Path::new(project_path))) || (own.is_some() && own == real(&crate::workspace_dot_dir(project_path)))
}

/// What the moves of old heartbeat folders (`agent/heartbeats/<name>` to
/// `heartbeats/<name>`) may take.
pub enum Heartbeats {
    All,
    /// Only these: `in_folder/<name>`.
    Listed { in_folder: PathBuf, names: HashSet<String> },
    Nothing,
}

/// As [`may_move`], with one exception. A heartbeat's file is looked for in
/// the new place, so one that is left in the old one stops without a word.
/// Where [`may_move`] says no, the folders of heartbeats K2 has in its own
/// list for this workspace are still taken, and whatever else lies there
/// stays:
///
/// - out of an `agent/heartbeats` that is the workspace's own by its name:
///   the link is another one, and none is followed here;
/// - out of one that somebody keeps elsewhere on purpose: it is the link
///   itself, nothing above it is, and the workspace isn't held to its folder.
pub fn heartbeats(project_path: &str) -> Heartbeats {
    if may_move(project_path) {
        return Heartbeats::All;
    }
    let project = Path::new(project_path);
    let dot = crate::workspace_dot_dir(project);
    let Ok(dot) = dot.strip_prefix(project) else { return Heartbeats::Nothing };
    let (agent, folder) = (dot.join("agent"), dot.join("agent/heartbeats"));
    let plain = |name: &Path| matches!(is_there(project, name), Ok(true));
    let is_link = || fs::symlink_metadata(project.join(&folder)).is_ok_and(|m| super::agent::is_link(&m));
    let elsewhere = || is_link() && !super::own_file::held(project_path);
    if !plain(dot) || !plain(&agent) || !(plain(&folder) || elsewhere()) {
        return Heartbeats::Nothing;
    }
    let names = {
        let db = crate::db::shared();
        let conn = db.lock();
        super::agent_identity::resolve_project_id(&conn, project_path)
            .and_then(|id| crate::db::schema::AgentHeartbeat::list_by_project(&conn, &id).ok())
            .map(|rows| rows.into_iter().map(|h| h.name).collect())
    };
    match names {
        Some(names) => Heartbeats::Listed { in_folder: project.join(folder), names },
        None => Heartbeats::Nothing,
    }
}

impl Heartbeats {
    pub fn is_all(&self) -> bool {
        matches!(self, Heartbeats::All)
    }

    pub fn is_nothing(&self) -> bool {
        matches!(self, Heartbeats::Nothing)
    }

    /// May the folder `name` be taken? One that isn't there may: there is
    /// nothing to take. Never one whose name is more than a name.
    pub fn take(&self, name: &std::ffi::OsStr) -> bool {
        if !super::own_file::moves::is_one_name(name) {
            return false;
        }
        let (in_folder, names) = match self {
            Heartbeats::All => return true,
            Heartbeats::Nothing => return false,
            Heartbeats::Listed { in_folder, names } => (in_folder, names),
        };
        if !name.to_str().is_some_and(|n| names.contains(n)) {
            return false;
        }
        match fs::symlink_metadata(in_folder.join(name)) {
            Ok(m) if super::agent::is_link(&m) => false,
            Ok(_) => true,
            Err(e) => e.kind() == ErrorKind::NotFound,
        }
    }
}

/// `Err`: the first name that is a link or can't be looked at.
fn check(project: &Path) -> Result<(), String> {
    for dot in DOT {
        let dot = Path::new(dot);
        if !is_there(project, dot)? {
            continue;
        }
        for name in NAMES {
            is_there(project, &dot.join(name))?;
        }
        for folder in EACH_IN {
            for child in children(project, &dot.join(folder))? {
                let child = dot.join(folder).join(child);
                is_there(project, &child)?;
                for name in IN_EACH {
                    is_there(project, &child.join(name))?;
                }
            }
        }
        for folder in MERGED_FROM {
            for child in children(project, &dot.join(folder))? {
                no_link_below(project, &dot.join(MERGED_INTO).join(child))?;
            }
        }
    }
    Ok(())
}

/// Is there something at `name`, looked at without following it? What isn't
/// there is fine.
fn is_there(project: &Path, name: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(project.join(name)) {
        Ok(m) if super::agent::is_link(&m) => Err(format!("{} is a link", name.display())),
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        Err(e) => Err(format!("{} can't be looked at ({})", name.display(), e.kind())),
    }
}

/// The names in the folder `name`, which was looked at before.
fn children(project: &Path, name: &Path) -> Result<Vec<OsString>, String> {
    let no = |e: std::io::Error| format!("{} can't be listed ({})", name.display(), e.kind());
    match fs::read_dir(project.join(name)) {
        Ok(all) => all.map(|e| e.map(|e| e.file_name()).map_err(no)).collect(),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(Vec::new()),
        Err(e) => Err(no(e)),
    }
}

fn no_link_below(project: &Path, name: &Path) -> Result<(), String> {
    let mut left: Vec<PathBuf> = vec![name.to_path_buf()];
    while let Some(at) = left.pop() {
        if is_there(project, &at)? && project.join(&at).is_dir() {
            left.extend(children(project, &at)?.into_iter().map(|c| at.join(c)));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "old_layout_tests.rs"]
mod tests;
