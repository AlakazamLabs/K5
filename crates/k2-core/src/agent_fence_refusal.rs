//! The words of a start that is refused because the folder fence's view is
//! too large to hand over ([`super::spec_json`]): which folder holds too
//! much, why it is listed entry by entry, and what a person can do. Worked
//! out only once a start is refused; it changes no view.
//!
//! Another agent may be the one that started it, and an agent sees only its
//! own and its connected workspaces. So the words name neither the other
//! workspace nor a folder on the way to it; the server's log does.

use super::*;

/// A registered folder: a workspace's own, or one of its worktrees'.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Registered {
    /// The workspace it belongs to.
    pub id: String,
    pub name: String,
    pub worktree: bool,
    pub path: PathBuf,
}

/// Another workspace's folder in the listed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lying {
    pub folder: Registered,
    /// Registered, but no longer there.
    pub gone: bool,
}

/// Where a path really leads (`dunce::canonicalize`; tests: their own).
pub(crate) type Resolve<'a> = &'a dyn Fn(&Path) -> std::io::Result<PathBuf>;

/// Why a folder is listed entry by entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cause {
    /// The server's home, K5's folder or its secrets lie in it.
    OwnFiles,
    /// Other workspaces' folders lie in it.
    Workspaces(Vec<Lying>),
    Unknown,
}

/// The folder that gives `view` the most rules, and how many entries it
/// holds.
fn fullest(view: &FenceView) -> Option<(PathBuf, usize)> {
    let mut per: BTreeMap<&Path, usize> = BTreeMap::new();
    for dir in view.ro.iter().chain(&view.rw).filter_map(|r| Path::new(r).parent()) {
        *per.entry(dir).or_default() += 1;
    }
    let (dir, rules) = per.into_iter().max_by_key(|(_, n)| *n)?;
    // Links are in the folder too, but never a rule.
    let there = std::fs::read_dir(dir).map_or(0, |rd| rd.flatten().count());
    Some((dir.to_path_buf(), there.max(rules)))
}

/// The one of [`SHARED_SYSTEM_RO`] that `dir` (resolved) is or lies in, as
/// written, and the rest of the way.
fn system_folder(dir: &Path) -> Option<(&'static str, &Path)> {
    nearest_of(dir, SHARED_SYSTEM_RO.iter().map(|p| (*p, canon(Path::new(p)))))
}

/// The nearest of `places` (as written, and where it really is) that holds
/// `dir`: `/tmp` can lead into `/var`, and is then the one people know.
pub(super) fn nearest_of(dir: &Path, places: impl Iterator<Item = (&'static str, PathBuf)>) -> Option<(&'static str, &Path)> {
    places.filter_map(|(p, real)| Some((p, dir.strip_prefix(real).ok()?))).min_by_key(|(_, rest)| rest.components().count())
}

/// Why `dir` is listed: `own` are the home, K5's folder and its secrets
/// roots, `rows` the registered folders, `ws` the session's own. K5's own
/// files come first: with them there, moving a workspace away changes
/// nothing.
pub(crate) fn cause_in(dir: &Path, own: &[PathBuf], rows: &[Registered], ws: Option<&Path>, resolve: Resolve) -> Cause {
    if own.iter().map(|p| canon(p)).any(|p| p != dir && p.starts_with(dir)) {
        return Cause::OwnFiles;
    }
    let found = lying_in(dir, rows, ws, resolve);
    if found.is_empty() {
        return Cause::Unknown;
    }
    Cause::Workspaces(found)
}

/// The folders of `rows` in `dir` that aren't of the workspace whose folder
/// or worktree is `ws`. Only a path that names a place in `dir` as it is
/// written is resolved, once: a folder elsewhere may lie on a mount that
/// doesn't answer. So one that reaches `dir` only through a link is missed,
/// and none is said where `ws` isn't found: the words then stay general.
fn lying_in(dir: &Path, rows: &[Registered], ws: Option<&Path>, resolve: Resolve) -> Vec<Lying> {
    // Only in these is another workspace's folder left out.
    let Some((system, rest)) = system_folder(dir) else { return Vec::new() };
    let written = Path::new(system).join(rest);
    let near: Vec<(&Registered, std::io::Result<PathBuf>)> =
        rows.iter().filter(|r| r.path.starts_with(dir) || r.path.starts_with(&written)).map(|r| (r, resolve(&r.path))).collect();
    let is_ws = |p: &Path| ws == Some(p);
    let own = rows.iter().find(|r| is_ws(&r.path)).or_else(|| near.iter().find(|(_, at)| at.as_ref().is_ok_and(|p| is_ws(p))).map(|(r, _)| *r));
    let Some(own) = own else { return Vec::new() };
    let mut out = Vec::new();
    for (r, at) in near {
        let there = match &at {
            Ok(p) => p != dir && p.starts_with(dir),
            Err(_) => r.path != dir && r.path != written,
        };
        if there && r.id != own.id {
            out.push(Lying { folder: r.clone(), gone: at.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) });
        }
    }
    out
}

/// [`cause_in`] on this server, for a session whose view opens the
/// workspace folder `ws`.
fn cause_here(dir: &Path, ws: Option<&Path>) -> Cause {
    let mut own = secrets_roots();
    own.extend(crate::paths::home_dir());
    own.push(crate::paths::k2_home());
    cause_in(dir, &own, &registered(), ws, &|p| dunce::canonicalize(p))
}

/// Every registered folder and worktree with its workspace's name, by path.
/// Empty when they can't be read.
fn registered() -> Vec<Registered> {
    let Some(db) = crate::db::try_shared() else { return Vec::new() };
    let read = db.read(|c| -> rusqlite::Result<Vec<Registered>> {
        let mut st = c.prepare(
            "SELECT id, name, 0, path AS at FROM projects WHERE TRIM(COALESCE(path, '')) != '' \
             UNION SELECT p.id, p.name, 1, w.worktree_path FROM workspaces w JOIN projects p ON p.id = w.project_id \
             WHERE TRIM(COALESCE(w.worktree_path, '')) != '' ORDER BY at",
        )?;
        let rows = st.query_map([], |r| {
            let path = PathBuf::from(r.get::<_, String>(3)?.trim());
            Ok(Registered { id: r.get(0)?, name: r.get(1)?, worktree: r.get(2)?, path })
        })?;
        Ok(rows.flatten().collect())
    });
    read.unwrap_or_default()
}

/// `56795` as `56,795`.
fn grouped(n: usize) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `dir` as anybody may read it. A folder inside one of
/// [`SHARED_SYSTEM_RO`] may be on the way to another workspace, so only the
/// system folder is said; outside them only a system folder's own name.
fn place(dir: &Path) -> String {
    if let Some((p, rest)) = system_folder(dir) {
        return if rest.as_os_str().is_empty() { p.to_string() } else { format!("a folder in {p}") };
    }
    if crate::paths::home_dir().is_some_and(|h| canon(&h) == dir) {
        return "the server's home folder".into();
    }
    match SYSTEM_RO.iter().chain(RUN_RO).chain(DEVICES_RW).find(|p| dir == Path::new(p)) {
        Some(p) => p.to_string(),
        None => "a folder".into(),
    }
}

/// The refusal for whoever started the agent, a person or another agent.
pub(crate) fn words(dir: &Path, entries: usize, cause: &Cause) -> String {
    let (place, entries, name) = (place(dir), grouped(entries), crate::brand::PRODUCT_NAME);
    let start = format!("this agent can't start with its folder fence: {place} holds {entries} entries, more than the fence can list.");
    let keep = "Don't empty that folder: other programs keep files there.";
    match cause {
        Cause::OwnFiles => format!(
            "{start} It has to list them because {name}'s own files lie there. The person who runs this server can move {name}'s files to another folder. {keep}"
        ),
        Cause::Workspaces(w) if w.len() > 1 => format!(
            "{start} It has to list them because other workspaces are registered there. Move them to another folder, or remove from {name} those that are no longer used. The server's log names them. {keep}"
        ),
        Cause::Workspaces(w) if w.iter().all(|l| l.gone) => format!(
            "{start} It has to list them because another workspace is registered there, though its folder is gone. Remove it from {name}. The server's log names it. {keep}"
        ),
        Cause::Workspaces(_) => format!(
            "{start} It has to list them because another workspace lies there. Move that workspace to another folder, or remove it from {name} if it's no longer used. The server's log names it. {keep}"
        ),
        Cause::Unknown => format!(
            "{start} It has to list a folder when another workspace or {name}'s own files lie in it. Move such a workspace to another folder, or remove it from {name} if it's no longer used. {keep}"
        ),
    }
}

/// The server's log line for the same refusal, with up to five of the
/// workspaces. The end of the log can be shown to others with workspaces'
/// names and folders taken out ([`crate::product_feedback::scrub`]), so
/// those stand as they are and no other folder is written out.
pub(crate) fn log_line(dir: &Path, entries: usize, cause: &Cause) -> String {
    let plain = |t: &str| if t.chars().any(char::is_control) { "(not one line)".to_string() } else { format!("\"{t}\"") };
    let why = match cause {
        Cause::OwnFiles => "the server's own files lie in it".to_string(),
        Cause::Workspaces(w) => {
            let one = |l: &Lying| {
                let name = plain(&l.folder.name);
                if l.folder.worktree { format!("a worktree of {name}") } else { format!("{name} at {}", plain(&s(&l.folder.path))) }
            };
            let names: Vec<String> = w.iter().take(5).map(one).collect();
            format!("{} registered in it: {}", w.len(), names.join(", "))
        }
        Cause::Unknown => "not known".to_string(),
    };
    format!("[agents] fenced start refused: {} holds {entries} entries; listed because: {why}", place(dir))
}

/// The refusal of a start whose `view` is too large.
pub(super) fn too_large(view: Option<&FenceView>) -> String {
    let ws = view.and_then(|v| v.required.first()).map(Path::new);
    match view.and_then(fullest) {
        Some((dir, entries)) => {
            let cause = cause_here(&dir, ws);
            crate::log_debug!("{}", log_line(&dir, entries, &cause));
            words(&dir, entries, &cause)
        }
        None => "this agent can't start isolated: its start has more to hand over than fits".into(),
    }
}
