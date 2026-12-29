//! Reading and writing a workspace's own context files: ROLE.md, PROJECT.md,
//! the context layers, and the files composed from them.
//!
//! The folder is the agent's, so any name in it can be a link, a pipe or a
//! file of any size, and the daemon may read and write more than whoever
//! gets the text. One rule for all of them:
//!
//! - **What is opened is what is checked.** The file is opened first (never
//!   waiting on a pipe) and the opened file is checked: a regular file, and
//!   where it really is. A name that changes after that changes nothing.
//! - **In the workspace**: fine, through links too.
//! - **Outside it** (a role shared by several workspaces): only a `.md` file,
//!   and only where [`agent_fence::resolved_refusal`] lets the daemon read
//!   for this agent: never K2's own folder or a credential folder, and for
//!   an agent whose folder fence is on nothing outside its own folders.
//! - **Size**: a single value comes from the first [`HEAD_BYTES`]; a whole
//!   text is at most [`BODY_BYTES`].
//! - **A refusal is said, never an empty file**: [`Refused`] goes back to the
//!   caller, and [`told`] tells the workspace's Thread once per file and
//!   reason.
//!
//! A write goes to the folder that was opened and checked the same way, and
//! replaces a link at the file's own name, never what it leads to.
//!
//! **A folder a person keeps elsewhere** (`.k2`, or `.k2/inbox`, as a link to
//! a synced folder or another disk) is the workspace's own folder where the
//! workspace isn't held to its folder: read, written, moved in and deleted
//! from like the rest. Where links may lead has one answer, [`Way::may`].

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rusqlite::Connection;

use crate::agent_fence::{self, under, AgentReach};
use crate::brand::PRODUCT_NAME;

/// Where a single value (a name, a role line) is looked for.
pub const HEAD_BYTES: u64 = 64 * 1024;
/// The biggest whole text read.
pub const BODY_BYTES: u64 = 1024 * 1024;

/// A file the daemon doesn't read (or write) for this workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// The file, from the workspace folder.
    pub file: String,
    /// Why, in words that fit after "didn't read X: ".
    pub why: String,
    writing: bool,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{PRODUCT_NAME} didn't {} `{}`: {}.", if self.writing { "write" } else { "read" }, self.file, self.why)
    }
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        r.to_string()
    }
}

impl Refused {
    /// What stands where the text would be (AGENTS.md, a wake prompt), and
    /// the line on the workspace's Thread.
    pub fn notice(&self) -> String {
        format!(
            "{self} Its text is missing until that changes: put the text in `{}` itself, or link an ordinary .md file this agent may read.",
            self.file
        )
    }
}

fn shown(project: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(project).unwrap_or(file);
    rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn canon(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

// ── the rule ──────────────────────────────────────────────────────────

/// One registered folder: a workspace or one of its worktrees.
struct Place {
    id: String,
    path: PathBuf,
    /// As it is registered, links not resolved.
    named: PathBuf,
    fenced: bool,
    /// Sandboxed sessions are set up for it, or it has had one.
    sandboxed: bool,
    worktree: bool,
}

impl Place {
    /// Held to its folder, whoever asks.
    fn held(&self) -> bool {
        self.fenced || self.sandboxed
    }

    /// Is `real` in its own (dot) folder?
    fn own_folder_holds(&self, real: &Path) -> bool {
        under(real, &self.path)
            && real.components().nth(self.path.components().count()).is_some_and(|c| crate::paths::is_workspace_dot_dir(&c.as_os_str().to_string_lossy()))
    }
}

/// The nearest of `all` that holds `at`.
fn nearest<'a>(all: &'a [Place], at: &Path) -> Option<&'a Place> {
    all.iter().filter(|p| under(at, &p.path)).max_by_key(|p| p.path.components().count())
}

/// Every registered workspace and worktree, links resolved. `Err` when they
/// can't be read, or a fenced one has no absolute folder: then every agent
/// counts as fenced. A mode that is NULL or anything but `off` is fenced.
/// The audit rows have no folder and aren't workspaces.
fn places(conn: Option<&Connection>) -> Result<Vec<Place>, ()> {
    let (out, whole) = registered(conn)?;
    whole.then_some(out).ok_or(())
}

/// [`places`], and whether every fenced one has an absolute folder. `Err`
/// only when they can't be read.
fn registered(conn: Option<&Connection>) -> Result<(Vec<Place>, bool), ()> {
    type Row = (String, String, String, bool, bool);
    let rows = |c: &Connection| -> rusqlite::Result<Vec<Row>> {
        c.prepare(
            "WITH p AS (SELECT id, path, COALESCE(TRIM(isolation_mode), '') AS mode, \
                 sandbox_fs_mode IS NOT NULL OR EXISTS (SELECT 1 FROM sandbox_sessions s \
                 WHERE s.workspace_path = projects.path OR (projects.handle != '' AND s.workspace_slug = projects.handle)) AS boxed \
                 FROM projects) \
             SELECT id, path, mode, boxed, 0 FROM p \
             UNION ALL SELECT w.project_id, w.worktree_path, p.mode, p.boxed, 1 \
             FROM workspaces w JOIN p ON p.id = w.project_id \
             WHERE w.worktree_path IS NOT NULL AND TRIM(w.worktree_path) != ''",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect()
    };
    let found = match conn {
        Some(c) => rows(c),
        None => crate::db::try_shared().ok_or(())?.read(rows),
    };
    let marks = sandboxed_marks();
    let (mut out, mut whole) = (Vec::new(), true);
    for (id, path, mode, sandboxed, worktree) in found.map_err(|_| ())? {
        if crate::db::AUDIT_SENTINEL_IDS.contains(&id.as_str()) {
            continue;
        }
        let fenced = mode != "off";
        let p = Path::new(path.trim());
        if !p.is_absolute() {
            whole &= !fenced;
            continue;
        }
        let sandboxed = sandboxed || (crate::agent_cgroup::valid_ws(&id) && marks.join(&id).exists());
        out.push(Place { id, path: canon(p), named: p.to_path_buf(), fenced, sandboxed, worktree });
    }
    Ok((out, whole))
}

/// The workspace a folder belongs to ([`workspace_of_folder`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderWorkspace {
    pub id: String,
    /// Its folder fence is on.
    pub fenced: bool,
    /// The folder isn't inside its own: it is in one of its worktrees
    /// elsewhere, or a link in the workspace leads out of it.
    pub outside: bool,
}

/// Where `folder` really is, and where every link on the way to it really
/// sits. What isn't there yet is taken as named, and may not go up (`..`):
/// where that leads depends on what is made later. `Err`: it can't be told.
fn way_to(folder: &Path) -> Result<(PathBuf, Vec<PathBuf>), String> {
    // As many as the kernel follows.
    const HOPS: usize = 40;
    if !cfg!(unix) {
        return Ok((canon(folder), Vec::new()));
    }
    let there = folder.ancestors().find(|a| fs::symlink_metadata(a).is_ok()).unwrap_or(Path::new("/"));
    let (mut real, links) = crate::agent_fence::resolve_links_no_follow(there, HOPS)?;
    if let Ok(rest) = folder.strip_prefix(there) {
        if rest.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
            return Err(format!("{} goes up (..) in a part that isn't there yet", folder.display()));
        }
        real.extend(rest);
    }
    Ok((real, links))
}

/// The workspace `folder` belongs to: the nearest registered folder that
/// holds it, a workspace's own or one of its worktrees, links resolved. The
/// same folder registered both ways is the workspace's own. A link on the
/// way that sits in a fenced workspace makes it that workspace's, wherever
/// it leads: what is in a workspace is its agent's to change. `Err`: the
/// registered folders can't be read, or where the folder is can't be told.
pub fn workspace_of_folder(folder: &Path) -> Result<Option<FolderWorkspace>, String> {
    let (all, _) = registered(None).map_err(|()| "the registered workspaces can't be read".to_string())?;
    // No folder named: nobody's.
    let Ok(folder) = std::path::absolute(folder) else { return Ok(None) };
    let (folder, links) = way_to(&folder)?;
    let holder = |at: &Path| all.iter().filter(|p| under(at, &p.path)).max_by_key(|p| (p.path.components().count(), !p.worktree, p.fenced));
    let fenced = links.iter().filter_map(|l| holder(l)).find(|p| p.fenced);
    let Some(found) = fenced.or_else(|| holder(&folder)) else { return Ok(None) };
    let root = all.iter().find(|p| !p.worktree && p.id == found.id);
    Ok(Some(FolderWorkspace { id: found.id.clone(), fenced: found.fenced, outside: !root.is_some_and(|r| under(&folder, &r.path)) }))
}

/// Whose files these are for sure: with no workspace on this server held to
/// its folder, everybody's as they are. While one is, only those in the
/// folders of workspaces that aren't, for a `caller` (a workspace's id; `None`:
/// a person) that isn't held itself. `folder`: as it was named and as it is
/// used; `None` when it isn't known. What can't be told is a no.
pub fn free_of_the_held(caller: Option<&str>, folder: Option<(&Path, &Path)>) -> bool {
    let Ok(all) = places(None) else { return false };
    if !all.iter().any(Place::held) {
        return true;
    }
    let caller_free = caller.is_none_or(|c| all.iter().any(|p| p.id == c && !p.held()));
    caller_free && folder.is_some_and(|(named, real)| [named, real].iter().all(|f| all_in_free_ones(&all, f)))
}

/// Does the way to `folder` stay in workspaces that aren't held: as it is
/// written, every link on it, and where it ends? A link above a workspace is
/// fine when that workspace is registered by a path through it.
fn all_in_free_ones(all: &[Place], folder: &Path) -> bool {
    if !folder.is_absolute() || folder.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return false;
    }
    let Ok((real, links)) = way_to(folder) else { return false };
    let written = |p: &Place| under(folder, &p.path) || under(folder, &p.named);
    let above = |l: &PathBuf| all.iter().any(|p| !p.held() && under(&real, &p.path) && way_to(&p.named).is_ok_and(|(_, way)| way.contains(l)));
    let in_held = |at: &Path| all.iter().any(|p| p.held() && under(at, &p.path));
    all.iter().any(|p| !p.held() && written(p))
        && !all.iter().any(|p| p.held() && written(p))
        && in_free_one(all, &real)
        && links.iter().all(|l| in_free_one(all, l) || (!in_held(l) && above(l)))
}

/// Is the real place `at` in a workspace, and every workspace around it not
/// held? Never K2's own folder nor a dot folder of the home, also where the
/// home itself is a workspace: agents keep files of their own there.
fn in_free_one(all: &[Place], at: &Path) -> bool {
    let home = crate::paths::home_dir().map(|h| canon(&h));
    let dot = home.and_then(|h| at.strip_prefix(&h).ok().and_then(|r| r.components().next()).map(|c| c.as_os_str().to_string_lossy().starts_with('.')));
    if dot == Some(true) || under(at, &canon(&crate::paths::k2_home())) {
        return false;
    }
    let around: Vec<&Place> = all.iter().filter(|p| under(at, &p.path)).collect();
    !around.is_empty() && !around.iter().any(|p| p.held())
}

/// The fence over the workspace at `ws` (resolved), or the sandbox that
/// counts as one: the nearest registered folder that holds it decides. Its folder, and the agent's temp dir when
/// `ws` is that workspace itself. `Err`: counts as fenced.
fn fence_over(conn: Option<&Connection>, ws: &Path) -> Result<Option<(PathBuf, Option<String>)>, ()> {
    let all = places(conn)?;
    Ok(nearest(&all, ws).filter(|p| p.held()).map(|p| (p.path.clone(), (p.path == ws && !p.worktree).then(|| p.id.clone()))))
}

/// The way out of a workspace: where a link in it may lead, for whoever the
/// current work is for. [`Way::may`] is the one answer, for every opener here
/// and elsewhere; the workspaces are read once.
pub struct Way {
    project: PathBuf,
    ws: PathBuf,
    home: Option<PathBuf>,
    /// `None`: they can't be read.
    all: Option<Vec<Place>>,
    /// The workspace itself is held to its folder, whoever asks.
    ws_held: bool,
    /// The work is for somebody who gets no more than the workspaces.
    guest: bool,
}

/// K2 at work for itself inside a request of somebody else's: the only two
/// places where the third limit of [`Way::may`] is lifted for a guest, and
/// only for K2's own fixed names in the workspace's dot folder
/// ([`fixed_name`]). Entered by [`persona_head`] and [`at_start`], nothing
/// else; it ends with them, also on a panic, and stays on their thread.
mod itself {
    use std::cell::Cell;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum For {
        Nobody,
        /// Reading a single value (a name, a type) of the persona file.
        Value,
        /// Putting together what a session gets at its start.
        Start,
    }

    thread_local! { static NOW: Cell<For> = const { Cell::new(For::Nobody) }; }

    /// Not `Send`: it is dropped on the thread it was made on.
    struct Guard(For, std::marker::PhantomData<*const ()>);

    impl Drop for Guard {
        fn drop(&mut self) {
            NOW.with(|n| n.set(self.0));
        }
    }

    pub fn within<R>(what: For, f: impl FnOnce() -> R) -> R {
        let _guard = Guard(NOW.with(|n| n.replace(what)), std::marker::PhantomData);
        f()
    }

    pub fn now() -> For {
        NOW.with(|n| n.get())
    }
}
use itself::For;

/// The first [`HEAD_BYTES`] of the workspace's persona file, for a single
/// value K2 keeps or shows (the agent's name, handle, type): the same answer
/// whoever asks first, since it is kept for everybody. Its text goes to
/// nobody. A refusal is [`told`].
pub(crate) fn persona_head(project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    itself::within(For::Value, || head(project_path, file))
}

/// Run `f`, which puts together what a session gets at its start: K2's own
/// fixed files, read and written like when the workspace's owner starts it.
/// For `agent_launch` alone.
pub(crate) fn at_start<R>(f: impl FnOnce() -> R) -> R {
    itself::within(For::Start, f)
}

/// Is `file` one of K2's own fixed names in the dot folder of the workspace
/// at `project`: what an agent's context is made of (`write`: what K2 makes
/// of it)?
fn fixed_name(project: &Path, file: &Path, write: bool) -> bool {
    let Ok(rel) = file.strip_prefix(project) else { return false };
    let names: Option<Vec<&str>> = rel.components().map(|c| if let Component::Normal(n) = c { n.to_str() } else { None }).collect();
    let Some(names) = names else { return false };
    let Some((dot, rest)) = names.split_first() else { return false };
    crate::paths::WORKSPACE_DOT_DIR_NAMES.contains(dot)
        && match rest {
            ["AGENTS.md"] | ["context", ..] | ["skills", ..] => true,
            [".regen-in-flight"] | [".last-skill-regen"] => write,
            ["PROJECT.md"] | ["agent", "ROLE.md"] | ["agent", "AGENT.md"] => !write,
            _ => false,
        }
}

/// Does the current work act for somebody who gets no more than the
/// registered workspaces: a login below Admin, or an App's guest?
fn for_a_guest() -> bool {
    use crate::terminal::write_floor;
    write_floor::acting().is_some() || write_floor::credential().is_some_and(|t| crate::skin::is_skin_token(&t))
}

impl Way {
    pub fn of(project_path: &str) -> Way {
        Way::on(None, Path::new(project_path))
    }

    fn on(conn: Option<&Connection>, project: &Path) -> Way {
        let ws = canon(project);
        let all = places(conn).ok();
        let ws_held = all.as_ref().is_none_or(|all| nearest(all, &ws).is_some_and(Place::held));
        Way { project: project.to_path_buf(), ws, home: crate::paths::home_dir(), all, ws_held, guest: for_a_guest() }
    }

    /// Is only what is in the workspace its own? Yes behind its folder fence;
    /// yes where sandboxed sessions are set up or have run, since a link one
    /// of them left stays; yes for a login below Admin and an App's guest;
    /// and yes when that can't be read.
    pub fn held(&self) -> bool {
        self.ws_held || self.guest
    }

    /// Is this K2 reading (or, at a start, writing) one of its own fixed
    /// files for itself, where only the guest limit would stop it?
    fn for_itself(&self, file: &Path, real: &Path, write: bool) -> bool {
        let there = match itself::now() {
            For::Nobody => false,
            For::Value => !write,
            For::Start => true,
        };
        there && fixed_name(&self.project, file, write) && !self.in_anothers_own_folder(real)
    }

    /// May what is asked for by the name `file` be at the real place `real`?
    /// The limits, in this order, for reading and (`write`) writing alike:
    /// 1. one name only (`links`, of the opened file), and still there;
    /// 2. not the product's own folder, nor a credential folder, but for the
    ///    own files of a workspace that is in one itself ([`its_own_there`]);
    /// 3. in the workspace, when that is [`Way::held`];
    /// 4. never another workspace that is held to its folder.
    ///
    /// `Err` says why not, in words that fit after "didn't read X: ".
    pub fn may(&self, file: &Path, real: &Path, links: Option<u64>, write: bool) -> Result<(), String> {
        if let Some(why) = links.and_then(|n| second_name(real, n)) {
            return Err(why);
        }
        let its_own = |home: &Path| self.all.as_deref().is_some_and(|all| its_own_there(all, &self.ws, home, real));
        if let Some(why) = closed(&self.project, &self.ws, self.home.as_deref(), file, real, write, its_own) {
            return Err(why);
        }
        let own = under(real, &self.ws);
        if !own && (self.ws_held || (self.guest && !self.for_itself(file, real, write))) {
            return Err(match write {
                true => format!("{IT} is outside the workspace, and {} writes only inside it", crate::brand::PRODUCT_NAME),
                false => format!("{IT} is outside the workspace"),
            });
        }
        let Some(all) = &self.all else { return Ok(()) };
        let mine = nearest(all, &self.ws).map(|p| p.id.as_str());
        let theirs = all.iter().find(|p| p.held() && mine != Some(p.id.as_str()) && under(real, &p.path) && !(own && under(&self.ws, &p.path)));
        match theirs {
            Some(p) if p.fenced => Err(format!("{IT} is in another workspace's fenced folder")),
            Some(_) => Err(format!("{IT} is in another workspace, one held to its folder")),
            None => Ok(()),
        }
    }

    /// Is `real` in another workspace's own (dot) folder?
    pub fn in_anothers_own_folder(&self, real: &Path) -> bool {
        self.all.iter().flatten().any(|p| !under(&self.ws, &p.path) && p.path != self.ws && p.own_folder_holds(real))
    }

    /// Open `file` by its name, links followed, and check what was opened.
    fn open(&self, file: &Path, opener: Opener, write: bool) -> Result<Option<(fs::File, PathBuf)>, Refused> {
        let no = |why: String| Refused { file: shown(&self.project, file), why, writing: write };
        let (f, meta, real, links) = match opener(file) {
            Ok(o) => o,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
            Err(e) => return Err(no(format!("it can't be opened ({})", e.kind()))),
        };
        if !meta.is_file() {
            return Err(no("it isn't a regular file".into()));
        }
        self.may(file, &real, Some(links), write).map_err(no)?;
        Ok(Some((f, real)))
    }

    /// The whole text of `file`, a name in the workspace, at most `max` bytes.
    pub fn text(&self, file: &Path, max: u64) -> Result<Option<String>, Refused> {
        let Some((f, _)) = self.open(file, open_plain, false)? else { return Ok(None) };
        let no = |why: String| Refused { file: shown(&self.project, file), why, writing: false };
        String::from_utf8(read_capped(f, &self.project.to_string_lossy(), file, max)?).map(Some).map_err(|_| no("it isn't UTF-8 text".into()))
    }
}

/// Why a file with more than one name isn't used, and the way out.
pub const SECOND_NAME: &str = "it has a second name (a hard link), so where else it is can't be told: make a copy of it and use the copy";

/// Why an opened file with `links` names at `real` isn't used.
fn second_name(real: &Path, links: u64) -> Option<String> {
    // A second name can't be traced to where else the file is (K2's folder,
    // a credential folder); a file with none is gone.
    if links == 0 || (cfg!(target_os = "linux") && real.to_string_lossy().ends_with(" (deleted)")) {
        return Some("it was removed while it was read".into());
    }
    (links != 1).then(|| SECOND_NAME.into())
}

/// [`Way::held`] for the workspace at `project_path`.
pub fn held(project_path: &str) -> bool {
    Way::of(project_path).held()
}

/// Is `file` of the workspace at `project_path` really outside it, where the
/// current work is for a guest who gets no more than the workspaces, and only
/// that stops it? For a caller that says so in its own words.
pub fn outside_for_a_guest(project_path: &str, file: &Path) -> bool {
    let way = Way::of(project_path);
    way.guest && !way.ws_held && !under(&canon(file), &way.ws)
}

/// [`Way::may`] for a real place that isn't opened yet, there or not (to
/// `write` there, or to read): every limit but the second name.
pub fn may_follow(project_path: &str, real: &Path, write: bool) -> Result<(), String> {
    let way = Way::of(project_path);
    way.may(real, real, None, write)
}

/// Where the workspaces a sandboxed session has started in are noted, one
/// empty file each by the workspace's id. No setting of a person's, and
/// nothing shows it.
fn sandboxed_marks() -> PathBuf {
    crate::paths::k2_home().join("run-sandboxed")
}

/// Tests: put the workspace at `path` behind its folder fence, registered
/// when it isn't.
#[cfg(test)]
pub(crate) fn hold_for_test(path: &str) {
    let db = crate::db::shared();
    let conn = db.lock();
    if conn.execute("UPDATE projects SET isolation_mode = 'fence' WHERE path = ?1", [path]).unwrap() == 0 {
        conn.execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, 'fence')", [uuid::Uuid::new_v4().to_string().as_str(), path])
            .unwrap();
    }
}

/// Remember that a sandboxed session starts in the workspace that holds
/// `cwd`, so it is held to its folder from then on, also when the session is
/// gone. `Err`: it couldn't be written down.
pub fn note_sandboxed(cwd: &Path) -> std::io::Result<()> {
    let all = places(None).map_err(|()| std::io::Error::other("the workspaces can't be read"))?;
    let Some(p) = nearest(&all, &canon(cwd)) else { return Ok(()) };
    if !crate::agent_cgroup::valid_ws(&p.id) {
        return Err(std::io::Error::other("the workspace's id names no file"));
    }
    let at = sandboxed_marks();
    fs::create_dir_all(&at)?;
    fs::write(at.join(&p.id), b"")
}

/// Is `real` where `file`, named in the workspace, is only through links at
/// the folders on its way (never at its own name, unless it is a folder)?
fn through_its_folders(project: &Path, file: &Path, real: &Path) -> bool {
    let Ok(rel) = file.strip_prefix(project) else { return false };
    if rel.components().next().is_none() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return false;
    }
    let Some(there) = file.ancestors().find(|a| a.is_dir()) else { return false };
    canon(there).join(file.strip_prefix(there).unwrap_or(Path::new(""))) == real
}

/// The files a home folder that is itself a workspace keeps in the product's
/// own folder (its `.k2`): what a workspace keeps there, nothing of K2's.
/// `agents` and `agent-templates` are K2's own there (agents' temp folders,
/// the template library), so a home workspace's old per-agent folders of
/// those names aren't its files; nor are `db`, `sim`, `logs`, `archive` and
/// `exports`, which K2 keeps its own things in there.
const HOME_WORKSPACE_FILES: &[&str] = &[
    "agent", "PROJECT.md", "AGENTS.md", "CLAUDE.md", "skills", "heartbeats", "context", "inbox", "done", "reviews", "wiki",
    "review-checklist.md", "reservations.json", "migration", "backups", "prds", ".last-skill-regen", ".regen-in-flight",
    ".skip-harness-management", ".harness-fanout-enabled", ".agents-md-generate", ".harvest-0.32.7-done", ".unification-0.37.0-done",
    ".work-to-inbox-migration-v1-done", ".skills-consolidation-v1-done", "sidecars", "CLAUDE.md.disabled",
    // What K2 puts there for people, and what people and agents keep there:
    // received files, design notes, both sides of a conflict, a chat's
    // handoff, work pages.
    "downloads", "design", "conflicts", "handoffs", "out", "notes", "ci.toml", "compute.toml",
];

/// Its files in a folder of K2's own there: the database's migrations.
const HOME_WORKSPACE_DEEPER: &[&[&str]] = &[&["db", "migrations"], &["db", "supabase-migrations.json"]];

/// `file` (asked for in workspace `project`, which is the home folder) is
/// one of the workspace's own files in the product's folder: a workspace
/// file kind by name, reached only through the dot folder's own name, with no
/// other link on the way.
/// K2's own parts of those kinds, which a home workspace may read but not
/// change: the host catalog of packs every workspace is offered.
const HOME_WORKSPACE_READ_ONLY: &[&[&str]] = &[&["context", "catalog", "packs"]];

/// Names that differ only in letter case (or, on Windows, trailing dots
/// and spaces) are one folder on this system's usual file systems.
const FOLDS_CASE: bool = cfg!(any(target_os = "macos", windows));

/// `names` (below the dot folder) are in one of the read-only parts; with
/// `fold`, compared as one folder whatever the letter case.
fn read_only_part(names: &[&std::ffi::OsStr], fold: bool) -> bool {
    let same = |a: &str, b: &std::ffi::OsStr| {
        let b = b.to_string_lossy();
        if fold {
            a.eq_ignore_ascii_case(b.trim_end_matches(['.', ' ']))
        } else {
            a == b
        }
    };
    HOME_WORKSPACE_READ_ONLY.iter().any(|p| p.len() <= names.len() && p.iter().zip(names).all(|(a, b)| same(a, b)))
}

fn home_workspace_file(project: &Path, ws: &Path, home: Option<&Path>, file: &Path, real: &Path, write: bool) -> bool {
    if home.is_none_or(|h| canon(h) != ws) {
        return false;
    }
    let Ok(rel) = file.strip_prefix(project) else { return false };
    let mut parts = rel.components();
    let Some(Component::Normal(dot)) = parts.next() else { return false };
    if !crate::paths::names_workspace_dot_dir(&dot.to_string_lossy()) {
        return false;
    }
    let rest: Vec<Component> = parts.collect();
    if rest.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return false;
    }
    let Some(Component::Normal(kind)) = rest.first() else { return false };
    let names: Vec<_> = rest.iter().map(|c| c.as_os_str()).collect();
    let deeper = HOME_WORKSPACE_DEEPER.iter().any(|d| d.len() <= names.len() && d.iter().zip(&names).all(|(a, b)| std::ffi::OsStr::new(a) == *b));
    if !deeper && !HOME_WORKSPACE_FILES.iter().any(|k| *kind == std::ffi::OsStr::new(k)) {
        return false;
    }
    if write && read_only_part(&names, FOLDS_CASE) {
        return false;
    }
    let folder = canon(&ws.join(dot));
    let product = std::iter::once(crate::paths::k2_home()).chain(crate::paths::WORKSPACE_DOT_DIR_NAMES.iter().map(|n| ws.join(n)));
    product.map(|h| canon(&h)).any(|h| h == folder) && folder.join(rest.iter().collect::<PathBuf>()) == real
}

const IT: &str = "the file it leads to";

/// The folders K5 keeps its own things in, by their name in its folder. A
/// workspace may be in any other folder there ([`its_own_there`]).
pub(crate) const PRODUCT_PARTS: &[&str] = &[
    "agent-templates", "agents", "app-state", "apps", "awareness", "bin", "board-held", "board-stage", "browser", "cache", "certs", "clone-tmp",
    "clone-vault", "compliance", "compute", "context", "db", "db-quarantine", "desktop", "docs-blobs", "downloads", "email-notify", "exports",
    "external-agents", "federation", "federation-outbox", "git-made-repos", "heartbeats", "hooks", "jobs", "llm-accounts", "logs", "look-back",
    "mail-outbound", "marker-rules", "models", "picked", "postal-inbound", "postal-outbox", "publish-homes", "publish-logs", "run", "run-sandboxed", "sandbox-homes",
    "sandbox-overlays", "sandbox-sessions", "sdk", "seeds", "session-archive", "sew", "sim", "skin", "stage", "stores", "templates", "themes",
    "thread-secrets", "transfers", "trash-out", "tunnel-zone-certs", "update", "upload-parts", "usage", "vault", "voice-device", "voice-device-keys", "wiki",
    "wiki-public-chat", "zen", "zen-backups",
];
/// Where the folders of agents that were retired go, each a folder in it: one
/// of those can be a workspace again, the folder they are in can't.
const RETIRED_AGENTS: &str = "archive";

/// The coding tools' own folders in the user home: a workspace may be one of
/// them, or in one (a worktree a tool made there).
const TOOL_FOLDERS: &[&str] = &[".claude", ".codex", ".grok", ".gemini"];
/// A tool's login, directly in its folder, beside what
/// [`crate::secret_paths::is_secret_rel`] names.
const TOOL_LOGINS: &[&str] = &["auth.json", "google_accounts.json", "mcp-oauth-tokens-v2.json", "mcp-oauth-tokens.json", "oauth_creds.json"];

/// Is the file really at `real`, in a closed folder, a file of the workspace
/// at `ws` all the same, because the registered workspace is in that folder
/// too? Only one that isn't held to its folder, and not for a guest.
///
/// - In the product's folder: a workspace in a folder of its own there, never
///   the product's folder itself nor one of its parts ([`PRODUCT_PARTS`]).
/// - In a tool's folder ([`TOOL_FOLDERS`]), or that folder itself: not the
///   tool's login.
/// - A credential folder is closed to a workspace in it too.
fn its_own_there(all: &[Place], ws: &Path, home: &Path, real: &Path) -> bool {
    let Some(place) = nearest(all, ws).filter(|p| !p.held() && under(real, &p.path)) else { return false };
    if for_a_guest() {
        return false;
    }
    let names = |of: &Path, folder: &Path| -> Vec<String> {
        of.components().skip(folder.components().count()).map(|c| c.as_os_str().to_string_lossy().trim_end_matches(['.', ' ']).to_ascii_lowercase()).collect()
    };
    // Yes only where `real` is in one of the closed folders and every one it
    // is in lets this workspace's file be.
    let mut its_own = false;
    for folder in agent_fence::product_spots(home, &crate::paths::k2_home()) {
        if under(&folder, real) {
            return false;
        }
        if !under(real, &folder) {
            continue;
        }
        let at = if under(&place.path, &folder) { names(&place.path, &folder) } else { Vec::new() };
        match at.as_slice() {
            [] => return false,
            [only] if only == RETIRED_AGENTS => return false,
            [first, ..] if PRODUCT_PARTS.contains(&first.as_str()) => return false,
            _ => its_own = true,
        }
    }
    for rel in agent_fence::HOME_NEVER {
        for folder in agent_fence::never_spots(home, rel) {
            if !under(real, &folder) {
                if under(&folder, real) {
                    return false;
                }
                continue;
            }
            if !TOOL_FOLDERS.contains(rel) || !under(&place.path, &folder) {
                return false;
            }
            if let [name] = names(real, &folder).as_slice() {
                if TOOL_LOGINS.contains(&name.as_str()) || crate::secret_paths::is_secret_rel(name) {
                    return false;
                }
            }
            its_own = true;
        }
    }
    its_own
}

/// Why the file really at `real` is nobody's workspace file: it is in the
/// product's own folder or a credential folder, and `its_own`
/// ([`its_own_there`], given the user home) doesn't say it is the
/// workspace's.
fn closed(project: &Path, ws: &Path, home: Option<&Path>, file: &Path, real: &Path, write: bool, its_own: impl FnOnce(&Path) -> bool) -> Option<String> {
    let k2_home = crate::paths::k2_home();
    // K2's own folder (under every name) and the credential folders, for
    // every workspace; only a home that is a workspace keeps its own files in
    // its `.k2`, and a workspace that is in such a folder its own.
    // With no home folder to check against, the daemon's own folder is still
    // closed (the credential folders are the home's).
    if home.is_none() && agent_fence::under(real, &canon(&k2_home)) {
        return Some(format!("{IT} is in {}'s own folder", crate::brand::PRODUCT_NAME));
    }
    if let Some(h) = home {
        let r = AgentReach { home: h, k2_home: &k2_home, workspace: ws, tmp_dir: None, fenced: false };
        if let Some(why) = agent_fence::resolved_refusal(&r, real, Path::new(IT)) {
            if !home_workspace_file(project, ws, home, file, real, write) && !its_own(h) {
                return Some(why);
            }
        }
    }
    None
}

/// Is the file really at `real` in the product's own folder or a credential
/// folder, and not the workspace's own there: one a home folder that is the
/// workspace keeps there (to `write`: may change there), or one of a
/// workspace that is in such a folder? For a file of the workspace at `root`
/// (resolved) that is handed to somebody, or made.
pub fn in_closed_folder(root: &Path, real: &Path, write: bool) -> bool {
    let its_own = |home: &Path| places(None).is_ok_and(|all| its_own_there(&all, root, home, real));
    closed(root, root, crate::paths::home_dir().as_deref(), real, real, write, its_own).is_some()
}

/// Why the daemon doesn't use the file really at `real` for `project`;
/// `None`: it does. `file` is the name it was asked by, `links` how many
/// names the opened file has, `write` whether it is about to be written.
fn refusal(conn: Option<&Connection>, project: &Path, file: &Path, real: &Path, links: u64, write: bool) -> Option<String> {
    if let Some(why) = second_name(real, links) {
        return Some(why);
    }
    let ws = canon(project);
    let k2_home = crate::paths::k2_home();
    let home = crate::paths::home_dir();
    let its_own = |home: &Path| places(conn).is_ok_and(|all| its_own_there(&all, &ws, home, real));
    if let Some(why) = closed(project, &ws, home.as_deref(), file, real, write, its_own) {
        return Some(why);
    }
    // As it is named, with no link on the way.
    let own = under(real, &ws);
    if own && file.strip_prefix(project).is_ok_and(|rel| ws.join(rel) == real) {
        return None;
    }
    let way = Way::on(conn, project);
    if own || through_its_folders(project, file, real) {
        match way.may(file, real, None, write) {
            Ok(()) => return None,
            Err(why) if own || write => return Some(why),
            // A shared .md file is still read, below.
            Err(_) => {}
        }
    }
    // That one is for the workspace's people and its agent, and for K2
    // itself, not for somebody who gets no more than the workspaces.
    if way.guest && !way.for_itself(file, real, write) {
        return Some(format!("{IT} is outside the workspace"));
    }
    if write {
        return Some(format!("{IT} is outside the workspace, and {} writes only inside it", crate::brand::PRODUCT_NAME));
    }
    let Some(home) = home else {
        return Some("it leads out of the workspace, and this server has no home folder to check that against".into());
    };
    let fence = fence_over(conn, &ws);
    let (fenced, workspace, tmp) = match &fence {
        Ok(None) => (false, ws.clone(), None),
        Ok(Some((path, id))) => {
            (true, path.clone(), id.as_deref().filter(|id| crate::agent_cgroup::valid_ws(id)).map(|id| k2_home.join("agents").join(id).join("tmp")))
        }
        Err(()) => (true, ws.clone(), None),
    };
    let r = AgentReach { home: &home, k2_home: &k2_home, workspace: &workspace, tmp_dir: tmp.as_deref(), fenced };
    if let Some(why) = agent_fence::resolved_refusal(&r, real, Path::new(IT)) {
        return Some(why);
    }
    let name = real.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !(name.ends_with(".md") || name.ends_with(".md.proposed")) {
        return Some(format!("{IT} is outside the workspace and isn't a .md file"));
    }
    // Another workspace's own folder, or anything of a fenced one.
    let Ok(all) = places(conn) else { return Some(format!("{IT} is outside the workspace, and the workspaces can't be read")) };
    // Every other workspace, a workspace this one is inside included.
    for p in all.iter().filter(|p| p.path != ws && under(real, &p.path)) {
        if p.held() || p.own_folder_holds(real) {
            return Some(format!("{IT} is in another workspace's {}", if p.fenced { "fenced folder" } else { "own folder" }));
        }
    }
    None
}

// ── reading ───────────────────────────────────────────────────────────

/// Open `path` without waiting, and say what was opened and where it is.
#[cfg(unix)]
fn open_plain(path: &Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY).open(path)?;
    let meta = f.metadata()?;
    let real = agent_fence::fd_path(&f).ok_or_else(|| std::io::Error::other("where it is can't be read"))?;
    let links = meta.nlink();
    Ok((f, meta, real, links))
}

#[cfg(not(unix))]
fn open_plain(path: &Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)> {
    open_by_name(path)
}

/// Open the resolved `path` to read and write, not through a link.
fn open_to_edit(path: &Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)> {
    let mut o = fs::OpenOptions::new();
    o.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY);
        let f = o.open(path)?;
        let meta = f.metadata()?;
        let real = agent_fence::fd_path(&f).ok_or_else(|| std::io::Error::other("where it is can't be read"))?;
        let links = crate::private_fs::link_count(&f)?;
        Ok((f, meta, real, links))
    }
    #[cfg(not(unix))]
    {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let f = o.open(path)?;
        let meta = f.metadata()?;
        let links = crate::private_fs::link_count(&f)?;
        Ok((f, meta, dunce::canonicalize(path)?, links))
    }
}

/// The opener where the opened file can't say where it is (Windows until
/// the handle is asked, 0.47.8): the path is resolved first. Compiled for
/// the tests everywhere, so the rule above it is tested with it on Linux.
#[cfg(any(not(unix), test))]
fn open_by_name(path: &Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)> {
    let real = dunce::canonicalize(path)?;
    let mut o = fs::OpenOptions::new();
    o.read(true);
    // The resolved name is opened as it is, never through a link put there
    // since.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = o.open(&real)?;
    let meta = f.metadata()?;
    let links = crate::private_fs::link_count(&f)?;
    Ok((f, meta, real, links))
}

type Opener = fn(&Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)>;

/// `Ok(None)`: there is no such file.
fn open(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<fs::File>, Refused> {
    Ok(open_at(conn, project_path, file, open_plain)?.map(|(f, _)| f))
}

/// [`open`], and where the opened file really is.
fn open_at(conn: Option<&Connection>, project_path: &str, file: &Path, opener: Opener) -> Result<Option<(fs::File, PathBuf)>, Refused> {
    let project = Path::new(project_path);
    let no = |why: String| Refused { file: shown(project, file), why, writing: false };
    let (f, meta, real, links) = match opener(file) {
        Ok(o) => o,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
        Err(e) => return Err(no(format!("it can't be opened ({})", e.kind()))),
    };
    if !meta.is_file() {
        return Err(no("it isn't a regular file".into()));
    }
    match refusal(conn, project, file, &real, links, false) {
        Some(why) => Err(no(why)),
        None => Ok(Some((f, real))),
    }
}

fn head_by(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    let Some(f) = open(conn, project_path, file)? else { return Ok(None) };
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    let mut bytes = Vec::new();
    f.take(HEAD_BYTES).read_to_end(&mut bytes).map_err(|e| no(format!("reading it failed ({})", e.kind())))?;
    let cut = bytes.len() as u64 == HEAD_BYTES;
    let out = match String::from_utf8(bytes) {
        Ok(t) => Ok(Some(t)),
        // Cut inside a letter: up to it.
        Err(e) if cut && e.utf8_error().error_len().is_none() => {
            let upto = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(upto);
            Ok(Some(String::from_utf8(bytes).expect("valid up to here")))
        }
        Err(_) => Err(no("it isn't UTF-8 text".into())),
    };
    // Read again: a notice it wasn't can go out again if it breaks later.
    if out.is_ok() {
        read_again(project_path, file);
    }
    out
}

/// The start of `file` (at most [`HEAD_BYTES`]), for a single value in it.
/// `Ok(None)` when there is no such file.
pub fn head(project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    head_by(None, project_path, file)
}

/// [`head`] where a refusal has nobody to go back to: it is [`told`] and
/// the value is simply not there.
pub fn head_or_told(project_path: &str, file: &Path) -> Option<String> {
    head(project_path, file).unwrap_or_else(|r| {
        told(project_path, &r);
        None
    })
}

/// The whole text of `file`, at most [`BODY_BYTES`]. `Ok(None)` when there
/// is no such file.
pub fn body(project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    body_by(None, project_path, file)
}

/// [`body`] with the fences read on `conn`: for boot, before the shared
/// database is open.
pub fn body_on(conn: &Connection, project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    body_by(Some(conn), project_path, file)
}

/// The whole text of `file` (at most `max` bytes), only when it really is in
/// the workspace (a shared file outside it isn't taken either).
pub fn text_inside(project_path: &str, file: &Path, max: u64) -> Result<Option<String>, Refused> {
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    match bytes_inside(project_path, file, max)? {
        None => Ok(None),
        Some(b) => String::from_utf8(b).map(Some).map_err(|_| no("it isn't UTF-8 text".into())),
    }
}

/// [`text_inside`] for a file that needn't be text (an icon, a backup).
/// Read from the handle that was checked.
pub fn bytes_inside(project_path: &str, file: &Path, max: u64) -> Result<Option<Vec<u8>>, Refused> {
    bytes_inside_by(project_path, file, max, open_plain)
}

/// The open file behind [`bytes_inside`], for a caller with its own limit:
/// a regular file with one name that really is in the workspace, not in the
/// product's own folder or a credential folder, and the place it was found.
pub fn open_inside(project_path: &str, file: &Path) -> Result<Option<(fs::File, PathBuf)>, Refused> {
    open_inside_by(project_path, file, open_plain)
}

/// [`open_inside`] for a file a person linked into the workspace: a plain
/// file with one name, wherever [`Way::may`] lets it be.
pub fn open_linked(project_path: &str, file: &Path) -> Result<Option<(fs::File, PathBuf)>, Refused> {
    Way::of(project_path).open(file, open_plain, false)
}

/// [`open_linked`] for reading and writing in place. `file` is a resolved
/// name: it is opened as it is, never through a link, never waiting, and
/// nothing of it is cut.
pub fn open_linked_to_edit(project_path: &str, file: &Path) -> Result<Option<(fs::File, PathBuf)>, Refused> {
    Way::of(project_path).open(file, open_to_edit, true)
}

/// The whole text of the file [`open_linked`] opens, at most `max` bytes.
pub fn text_linked(project_path: &str, file: &Path, max: u64) -> Result<Option<String>, Refused> {
    Way::of(project_path).text(file, max)
}

fn open_inside_by(project_path: &str, file: &Path, opener: Opener) -> Result<Option<(fs::File, PathBuf)>, Refused> {
    let ws = canon(Path::new(project_path));
    // Where the opener found it (the handle's own path, or the resolved
    // name where the handle can't say).
    let Some((f, real)) = open_at(None, project_path, file, opener)? else { return Ok(None) };
    let home = crate::paths::home_dir();
    let project = Path::new(project_path);
    if !under(&real, &ws)
        && !home_workspace_file(project, &ws, home.as_deref(), file, &real, false)
        && !(through_its_folders(project, file, &real) && Way::on(None, project).may(file, &real, None, false).is_ok())
    {
        return Err(Refused { file: shown(Path::new(project_path), file), why: "the file it leads to is outside the workspace".into(), writing: false });
    }
    Ok(Some((f, real)))
}

fn bytes_inside_by(project_path: &str, file: &Path, max: u64, opener: Opener) -> Result<Option<Vec<u8>>, Refused> {
    let Some((f, _)) = open_inside_by(project_path, file, opener)? else { return Ok(None) };
    let bytes = read_capped(f, project_path, file, max)?;
    read_again(project_path, file);
    Ok(Some(bytes))
}

/// At most `max` bytes of `f`; more is refused.
fn read_capped(f: fs::File, project_path: &str, file: &Path, max: u64) -> Result<Vec<u8>, Refused> {
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    let mut bytes = Vec::new();
    f.take(max + 1).read_to_end(&mut bytes).map_err(|e| no(format!("reading it failed ({})", e.kind())))?;
    if bytes.len() as u64 > max {
        return Err(no(if max >= 1024 * 1024 { format!("it is bigger than {} MB", max / (1024 * 1024)) } else { format!("it is bigger than {} KB", max / 1024) }));
    }
    Ok(bytes)
}

fn body_by(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    text_by(conn, project_path, file, BODY_BYTES)
}

fn text_by(conn: Option<&Connection>, project_path: &str, file: &Path, max: u64) -> Result<Option<String>, Refused> {
    let Some(f) = open(conn, project_path, file)? else { return Ok(None) };
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    let bytes = read_capped(f, project_path, file, max)?;
    let text = String::from_utf8(bytes).map_err(|_| no("it isn't UTF-8 text".into()))?;
    read_again(project_path, file);
    Ok(Some(text))
}

/// `## <title>` and the text of one of the workspace's own files; for a
/// file that isn't read, the section says so.
pub fn push_section(out: &mut String, project_path: &str, title: &str, file: &Path) {
    let body = match body(project_path, file) {
        Ok(None) => return,
        Ok(Some(raw)) => crate::workspace::wake_prompts::strip_frontmatter(&raw).trim().to_string(),
        Err(r) => {
            told(project_path, &r);
            r.notice()
        }
    };
    if !body.is_empty() {
        out.push_str(&format!("## {title}\n\n{body}\n\n"));
    }
}

/// The hash of one of the workspace's own files; empty when it isn't read.
pub fn hash(project_path: &str, file: &Path) -> String {
    body(project_path, file).ok().flatten().map(|t| crate::skills::version::skill_checksum_hex(t.as_bytes())).unwrap_or_default()
}

// ── writing ───────────────────────────────────────────────────────────

/// Put `text` in `file` (its folders are made as needed), replacing the
/// file there, or a link at that name, in one step.
pub fn write(project_path: &str, file: &Path, text: &str) -> Result<(), String> {
    write_by(None, project_path, file, text.as_bytes())
}

/// [`write`] for bytes that needn't be text (a backup put back).
pub fn write_bytes(project_path: &str, file: &Path, bytes: &[u8]) -> Result<(), String> {
    write_by(None, project_path, file, bytes)
}

/// [`write`] with the fences read on `conn` (boot).
pub fn write_on(conn: &Connection, project_path: &str, file: &Path, text: &str) -> Result<(), String> {
    write_by(Some(conn), project_path, file, text.as_bytes())
}

/// The workspace whose `.k2` folder holds `file`, from its path alone: the
/// folder above its FIRST dot folder (a home folder too: then the rule for a
/// home that is a workspace applies). `None`: no dot folder in the path.
fn workspace_of(file: &Path) -> Option<String> {
    let parts: Vec<Component> = file.components().collect();
    let dot = parts.iter().position(|c| matches!(c, Component::Normal(n) if crate::paths::names_workspace_dot_dir(&n.to_string_lossy())))?;
    let ws: PathBuf = parts[..dot].iter().collect();
    (dot > 0).then(|| ws.to_string_lossy().into_owned())
}

fn no_workspace(file: &Path, writing: bool) -> Refused {
    Refused { file: file.display().to_string(), why: "it isn't in a workspace's own folder".into(), writing }
}

/// [`write`] for a file K2 keeps in a workspace's `.k2` folder (a skill),
/// when only its path is at hand. A path in no such folder isn't written.
pub fn write_in_dot_dir(file: &Path, text: &str) -> std::io::Result<()> {
    match workspace_of(file) {
        Some(ws) => write(&ws, file, text).map_err(std::io::Error::other),
        None => Err(std::io::Error::other(String::from(no_workspace(file, true)))),
    }
}

/// Put `text` in a new file in a workspace's `.k2` folder, checked like
/// [`write_in_dot_dir`]; its folder must be there. The file is there whole or
/// not at all. `Ok(false)`: something has that name (a link that leads
/// nowhere counts), and it stays as it is.
pub fn create_in_dot_dir(file: &Path, text: &str) -> std::io::Result<bool> {
    let ws = workspace_of(file).ok_or_else(|| std::io::Error::other(String::from(no_workspace(file, true))))?;
    let (root, rel) = place(&ws, file).map_err(std::io::Error::other)?;
    match crate::confined_fs::place_new_file(&root, &rel, &mut text.as_bytes()) {
        // A disk that can't give a finished file a name nothing has (exFAT):
        // the file is made under its name.
        Err(e) if e.raw_os_error().is_some_and(|c| NO_SECOND_NAME.contains(&c)) => crate::confined_fs::write_new_file(&root, &rel, text.as_bytes()),
        made => made,
    }
}

/// What a disk without hard links answers when one is made.
#[cfg(unix)]
const NO_SECOND_NAME: [i32; 3] = [libc::EPERM, libc::ENOTSUP, libc::EOPNOTSUPP];
/// ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED.
#[cfg(not(unix))]
const NO_SECOND_NAME: [i32; 2] = [1, 50];

/// The whole text (at most `max` bytes) of a file in a workspace's `.k2`
/// folder, when only its path is at hand. A path in no such folder isn't
/// read.
pub fn in_dot_dir(file: &Path, max: u64) -> Result<Option<String>, Refused> {
    match workspace_of(file) {
        Some(ws) => text_by(None, &ws, file, max),
        None => Err(no_workspace(file, false)),
    }
}

/// A file in a workspace's `.k2` folder, opened after the same check, when
/// only its path is at hand (to copy it). `Ok(None)`: there is none.
pub fn open_in_dot_dir(file: &Path) -> Result<Option<fs::File>, Refused> {
    match workspace_of(file) {
        Some(ws) => open(None, &ws, file),
        None => Err(no_workspace(file, false)),
    }
}

/// [`in_dot_dir`] for a file of the workspace at `project_path`.
pub fn text(project_path: &str, file: &Path, max: u64) -> Result<Option<String>, Refused> {
    text_by(None, project_path, file, max)
}

/// [`body`] for such a file: `None` when there is none, or it isn't read.
pub fn body_in_dot_dir(file: &Path) -> Option<String> {
    match workspace_of(file) {
        Some(ws) => body(&ws, file).unwrap_or_else(|r| {
            told(&ws, &r);
            None
        }),
        None => {
            crate::log_debug!("[own-file] {}", no_workspace(file, false));
            None
        }
    }
}

/// `dir` is a folder really in the workspace at `project_path`: no link
/// anywhere from the workspace down to it (itself included) where the
/// workspace is [`held`], and its real path the workspace's own and one the workspace's own files may be
/// written in (not the product's folder, where a home folder is the
/// workspace). For a folder about to be moved or trashed by its name.
pub fn own_dir(project_path: &str, dir: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let no = |why: &str| String::from(Refused { file: shown(project, dir), why: why.into(), writing: true });
    let below = dir.strip_prefix(project).map_err(|_| no("it isn't in the workspace"))?;
    let held = held(project_path);
    let mut at = project.to_path_buf();
    for part in below.components() {
        let std::path::Component::Normal(n) = part else { return Err(no("it isn't a plain path")) };
        at.push(n);
        match fs::symlink_metadata(&at) {
            Ok(m) if held && m.file_type().is_symlink() => return Err(no("a part of its path is a link")),
            Ok(_) => {}
            Err(e) => return Err(no(&format!("it can't be checked ({})", e.kind()))),
        }
    }
    let real = dunce::canonicalize(dir).map_err(|e| no(&format!("it can't be checked ({})", e.kind())))?;
    if held && !under(&real, &canon(project)) {
        return Err(no("the folder it leads to is outside the workspace"));
    }
    match refusal(None, project, dir, &real, 1, true) {
        Some(why) => Err(no(&why)),
        None => Ok(()),
    }
}

/// Make the folder `dir` of the workspace (and the ones above it that are
/// missing), never through a link and never outside the workspace.
pub fn make_dir(project_path: &str, dir: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let no = |why: String| String::from(Refused { file: shown(project, dir), why, writing: true });
    let there = dir.ancestors().find(|a| a.exists()).unwrap_or(dir);
    let missing = dir.strip_prefix(there).unwrap_or(Path::new(""));
    let base = folder::Folder::open(there).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?;
    if let Some(why) = refusal(None, project, dir, &base.real.join(missing), 1, true) {
        return Err(no(why));
    }
    let made = base.make(missing).map_err(|e| no(format!("it can't be made ({e})")))?;
    match refusal(None, project, dir, &made.real, 1, true) {
        Some(why) => Err(no(why)),
        None => Ok(()),
    }
}

fn write_by(conn: Option<&Connection>, project_path: &str, file: &Path, bytes: &[u8]) -> Result<(), String> {
    write_from_by(conn, project_path, file, &mut &bytes[..], u64::MAX).map(|_| ())
}

/// [`write`] with what `src` gives, at most `max` bytes (more: nothing is
/// written). The number of bytes written.
pub fn write_from(project_path: &str, file: &Path, src: &mut dyn std::io::Read, max: u64) -> Result<u64, String> {
    write_from_by(None, project_path, file, src, max)
}

/// A temp file's name from `name`: at most 64 bytes of it, cut where a
/// letter ends.
#[cfg(unix)]
fn cut_name(name: &std::ffi::OsStr) -> String {
    let full = name.to_string_lossy();
    let mut end = full.len().min(64);
    while !full.is_char_boundary(end) {
        end -= 1;
    }
    full[..end].to_string()
}

fn too_big(max: u64) -> String {
    if max >= 1024 * 1024 {
        format!("it is bigger than {} MB", max / (1024 * 1024))
    } else {
        format!("it is bigger than {} KB", max / 1024)
    }
}

fn write_from_by(conn: Option<&Connection>, project_path: &str, file: &Path, src: &mut dyn std::io::Read, max: u64) -> Result<u64, String> {
    let no = |why: String| String::from(Refused { file: shown(Path::new(project_path), file), why, writing: true });
    let (opened, name) = folder_for(conn, project_path, file)?;
    opened.replace_from(name, src, max).map_err(|e| no(format!("{e}")))
}

/// Put a link at `at` in the workspace that leads to `target` (a harness's
/// copy of a skill), replacing what is at that name in one step: its folder
/// made and checked as for [`write`], never through a link.
pub fn symlink(project_path: &str, at: &Path, target: &Path) -> Result<(), String> {
    let no = |why: String| String::from(Refused { file: shown(Path::new(project_path), at), why, writing: true });
    let (opened, name) = folder_for(None, project_path, at)?;
    opened.link(name, target).map_err(|e| no(format!("{e}")))
}

/// The folder `file` goes in, opened (its missing folders made from the
/// opened one, never through a link) and checked, and the file's name.
fn folder_for<'a>(conn: Option<&Connection>, project_path: &str, file: &'a Path) -> Result<(folder::Folder, &'a std::ffi::OsStr), String> {
    let project = Path::new(project_path);
    let no = |why: String| String::from(Refused { file: shown(project, file), why, writing: true });
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(no("it has no folder".into()));
    };
    // The nearest folder that is there, opened and checked; the missing ones
    // below it are made from that handle, one by one, never through a link.
    let there = dir.ancestors().find(|a| a.exists()).unwrap_or(dir);
    let missing = dir.strip_prefix(there).unwrap_or(Path::new(""));
    let base = folder::Folder::open(there).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?;
    let target = base.real.join(missing).join(name);
    if let Some(why) = refusal(conn, project, file, &target, 1, true) {
        return Err(no(why));
    }
    let opened = base.make(missing).map_err(|e| no(format!("its folder can't be made ({e})")))?;
    if let Some(why) = refusal(conn, project, file, &opened.real.join(name), 1, true) {
        return Err(no(why));
    }
    Ok((opened, name))
}

// ── moving, removing and adding to the workspace's own files ─────────

/// The folder holding `path` (an entry of the workspace), opened through
/// links and checked like a write, and the entry's name. The entry itself
/// may be anything (a link at that name is moved or removed as a name).
fn entry_folder(project: &Path, path: &Path) -> Result<(folder::Folder, std::ffi::OsString), Refused> {
    let no = |why: String| Refused { file: shown(project, path), why, writing: true };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(no("it has no folder".into()));
    };
    let f = folder::Folder::open(dir).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?;
    if let Some(why) = refusal(None, project, path, &f.real.join(name), 1, true) {
        return Err(no(why));
    }
    Ok((f, name.to_os_string()))
}

/// Rename the workspace's own `from` to `to` (a folder or a file, moved as
/// it is): both are where the workspace's own files may be written, the
/// step is taken from the two opened folders, and nothing outside the
/// workspace is moved or replaced. `to`'s missing folders are made the
/// same way.
pub fn rename(project_path: &str, from: &Path, to: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let (src, src_name) = entry_folder(project, from)?;
    // A folder that is there is checked with the name in it, below.
    if let Some(dir) = to.parent().filter(|d| !d.is_dir()) {
        make_dir(project_path, dir)?;
    }
    let (dst, dst_name) = entry_folder(project, to)?;
    src.rename_to(&src_name, &dst, &dst_name)
        .map_err(|e| String::from(Refused { file: shown(project, from), why: format!("it can't be moved ({e})"), writing: true }))
}

/// [`rename`] that stays in the workspace's folder itself, whatever the
/// workspace: both folders, as they were opened, are in it.
pub fn rename_inside(project_path: &str, from: &Path, to: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let ws = canon(project);
    let (src, src_name) = entry_folder(project, from)?;
    let (dst, dst_name) = entry_folder(project, to)?;
    let no = |file: &Path, why: String| String::from(Refused { file: shown(project, file), why, writing: true });
    for (f, file) in [(&src, from), (&dst, to)] {
        if !under(&f.real, &ws) {
            return Err(no(file, "its folder is outside the workspace".into()));
        }
    }
    src.rename_to(&src_name, &dst, &dst_name).map_err(|e| no(from, format!("it can't be moved ({e})")))
}

/// Remove the workspace's own file (or empty folder) `path`, from its
/// opened and checked folder. A link at that name is left as it is where the
/// workspace is [`held`], and is removed as a link elsewhere.
pub fn remove(project_path: &str, path: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let (f, name) = entry_folder(project, path)?;
    if fs::symlink_metadata(f.real.join(&name)).is_ok_and(|m| m.file_type().is_symlink()) && held(project_path) {
        return Err(String::from(Refused { file: shown(project, path), why: "it is a link".into(), writing: true }));
    }
    f.remove(&name)
        .map_err(|e| String::from(Refused { file: shown(project, path), why: format!("it can't be removed ({e})"), writing: true }))
}

/// Would [`write`] put a file at `file`? Checked without making anything:
/// the nearest part of its path that is there (a link counts; one that
/// leads nowhere is refused) is opened and where it really is checked like
/// a write, and no folder still to be made may be a link.
pub fn writable(project_path: &str, file: &Path) -> Result<(), Refused> {
    let project = Path::new(project_path);
    let no = |why: String| Refused { file: shown(project, file), why, writing: true };
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(no("it has no folder".into()));
    };
    let there = dir.ancestors().find(|a| fs::symlink_metadata(a).is_ok()).unwrap_or(dir);
    let missing = dir.strip_prefix(there).unwrap_or(Path::new(""));
    let base = folder::Folder::open(there).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?;
    match refusal(None, project, file, &base.real.join(missing).join(name), 1, true) {
        Some(why) => Err(no(why)),
        None => Ok(()),
    }
}

/// Where [`writable`] `file` is for `confined_fs`: a folder that is there,
/// and the plain names below it. Its own folder must be there.
pub fn place(project_path: &str, file: &Path) -> Result<(PathBuf, PathBuf), String> {
    let no = |why: String| String::from(Refused { file: shown(Path::new(project_path), file), why, writing: true });
    writable(project_path, file)?;
    let below = crate::confined_fs::below(Path::new(project_path), file);
    match (below, file.parent(), file.file_name()) {
        (Ok(at), ..) => Ok(at),
        // A folder the workspace keeps elsewhere.
        (Err(_), Some(dir), Some(name)) if !held(project_path) => {
            Ok((dunce::canonicalize(dir).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?, name.into()))
        }
        (Err(e), ..) => Err(no(e.to_string())),
    }
}

/// Add `text` at the end of the workspace's own file `file` (made when it
/// isn't there, with its folders): never through a link at its name, never
/// waiting on a pipe, only to a plain file with one name.
pub fn append(project_path: &str, file: &Path, text: &str) -> Result<(), String> {
    let project = Path::new(project_path);
    if let Some(dir) = file.parent() {
        make_dir(project_path, dir)?;
    }
    let (f, name) = entry_folder(project, file)?;
    f.append(&name, text.as_bytes())
        .map_err(|e| String::from(Refused { file: shown(project, file), why: format!("{e}"), writing: true }))
}

/// The steps of the moves at the start of the daemon.
#[path = "own_file_moves.rs"]
pub mod moves;

/// What has a name in an opened folder, looked at without following it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    Link,
    Other,
}

/// An open folder: files are put in the folder that was opened, whatever
/// its name leads to by then.
#[cfg(unix)]
mod folder {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct Folder {
        dir: File,
        pub real: PathBuf,
    }

    fn c(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds NUL"))
    }

    impl Folder {
        pub fn open(dir: &Path) -> io::Result<Folder> {
            let dir = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK).open(dir)?;
            let real = crate::agent_fence::fd_path(&dir).ok_or_else(|| io::Error::other("where it is can't be read"))?;
            Ok(Folder { dir, real })
        }

        /// The folder `rel` below this one, its missing parts made, each
        /// opened from the one above without following a link.
        pub fn make(self, rel: &Path) -> io::Result<Folder> {
            self.walk(rel, true)
        }

        /// [`Self::make`] that makes nothing.
        pub fn below(self, rel: &Path) -> io::Result<Folder> {
            self.walk(rel, false)
        }

        fn walk(self, rel: &Path, make: bool) -> io::Result<Folder> {
            let mut cur = self;
            for part in rel.components() {
                let std::path::Component::Normal(name) = part else { return Err(io::Error::other("not a plain folder name")) };
                cur = cur.child(name, make)?;
            }
            Ok(cur)
        }

        /// The folder `name` in this one (made when missing, with `make`),
        /// opened without following a link.
        pub fn child(&self, name: &OsStr, make: bool) -> io::Result<Folder> {
            let n = c(name)?;
            let fd = self.dir.as_raw_fd();
            // SAFETY: a live fd we own and a NUL-terminated name.
            if make && unsafe { libc::mkdirat(fd, n.as_ptr(), 0o777 as libc::mode_t) } != 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
            // SAFETY: a live fd we own and a NUL-terminated name.
            let d = unsafe { libc::openat(fd, n.as_ptr(), flags) };
            if d < 0 {
                return Err(io::Error::other("a part of its folder is a link or not a folder"));
            }
            // SAFETY: openat just returned this fd to us.
            let dir = unsafe { File::from_raw_fd(d) };
            let real = crate::agent_fence::fd_path(&dir).ok_or_else(|| io::Error::other("where it is can't be read"))?;
            Ok(Folder { dir, real })
        }

        /// What `name` is here; `None`: nothing has it.
        pub fn kind(&self, name: &OsStr) -> io::Result<Option<super::Kind>> {
            let n = c(name)?;
            // SAFETY: an all-zero stat is a valid one to be filled in.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: a live fd we own, a NUL-terminated name and a stat of ours.
            if unsafe { libc::fstatat(self.dir.as_raw_fd(), n.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) };
            }
            Ok(Some(match st.st_mode & libc::S_IFMT {
                libc::S_IFDIR => super::Kind::Folder,
                libc::S_IFREG => super::Kind::File,
                libc::S_IFLNK => super::Kind::Link,
                _ => super::Kind::Other,
            }))
        }

        /// The names in this folder, all of them or an error.
        pub fn names(&self) -> io::Result<Vec<std::ffi::OsString>> {
            use std::os::fd::IntoRawFd;
            #[cfg(target_os = "linux")]
            // SAFETY: this thread's own errno.
            let errno = || unsafe { libc::__errno_location() };
            #[cfg(not(target_os = "linux"))]
            // SAFETY: as above.
            let errno = || unsafe { libc::__error() };
            // Opened again from itself: a listing has a place of its own.
            let fd = self.child(OsStr::new("."), false)?.dir.into_raw_fd();
            // SAFETY: a directory fd we own; on success the stream owns it.
            let dir = unsafe { libc::fdopendir(fd) };
            if dir.is_null() {
                let e = io::Error::last_os_error();
                // SAFETY: fdopendir failed, so the fd is still ours.
                unsafe { libc::close(fd) };
                return Err(e);
            }
            let mut out = Ok(Vec::new());
            while let Ok(all) = &mut out {
                // SAFETY: errno is this thread's; a live stream only this call uses.
                let e = unsafe {
                    *errno() = 0;
                    libc::readdir(dir)
                };
                if e.is_null() {
                    let why = io::Error::last_os_error();
                    if why.raw_os_error() != Some(0) {
                        out = Err(why);
                    }
                    break;
                }
                // SAFETY: d_name of an entry readdir just gave is NUL-terminated.
                let name = unsafe { std::ffi::CStr::from_ptr((*e).d_name.as_ptr()) }.to_bytes();
                if name != b"." && name != b".." {
                    all.push(OsStr::from_bytes(name).to_os_string());
                }
            }
            // SAFETY: the stream from above, closed once.
            unsafe { libc::closedir(dir) };
            out
        }

        /// [`Self::rename_to`] only when nothing has the name `new` there, a
        /// link or an empty folder included.
        pub fn rename_new_to(&self, name: &OsStr, to: &Folder, new: &OsStr) -> io::Result<()> {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                let (from, into) = (c(name)?, c(new)?);
                let (a, b) = (self.dir.as_raw_fd(), to.dir.as_raw_fd());
                #[cfg(target_os = "linux")]
                // SAFETY: live fds we own and NUL-terminated names.
                let rc = unsafe { libc::syscall(libc::SYS_renameat2, a, from.as_ptr(), b, into.as_ptr(), libc::RENAME_NOREPLACE) as libc::c_int };
                #[cfg(target_os = "macos")]
                // SAFETY: as above.
                let rc = unsafe { libc::renameatx_np(a, from.as_ptr(), b, into.as_ptr(), libc::RENAME_EXCL) };
                if rc == 0 {
                    return Ok(());
                }
                let e = io::Error::last_os_error();
                if !matches!(e.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP)) {
                    return Err(e);
                }
            }
            // A file system that has no such rename: looked at in the opened
            // folder, right before.
            match to.kind(new)? {
                Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
                None => self.rename_to(name, to, new),
            }
        }

        /// Remove the folder `name` here if it is one and nothing is in it.
        pub fn remove_folder(&self, name: &OsStr) -> io::Result<()> {
            let n = c(name)?;
            // SAFETY: a live fd we own and a NUL-terminated name.
            match unsafe { libc::unlinkat(self.dir.as_raw_fd(), n.as_ptr(), libc::AT_REMOVEDIR) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        }

        /// Move `name` here to `new` in `to` (both folders opened).
        pub fn rename_to(&self, name: &OsStr, to: &Folder, new: &OsStr) -> io::Result<()> {
            let (from, into) = (c(name)?, c(new)?);
            // SAFETY: live fds we own and NUL-terminated names.
            match unsafe { libc::renameat(self.dir.as_raw_fd(), from.as_ptr(), to.dir.as_raw_fd(), into.as_ptr()) } {
                0 => Ok(()),
                _ => Err(io::Error::last_os_error()),
            }
        }

        /// Remove the file, link or empty folder `name` here.
        pub fn remove(&self, name: &OsStr) -> io::Result<()> {
            let n = c(name)?;
            let fd = self.dir.as_raw_fd();
            // SAFETY: a live fd we own and a NUL-terminated name.
            if unsafe { libc::unlinkat(fd, n.as_ptr(), 0) } == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            // A folder: only when it is empty.
            if matches!(e.raw_os_error(), Some(libc::EISDIR) | Some(libc::EPERM)) {
                // SAFETY: as above.
                if unsafe { libc::unlinkat(fd, n.as_ptr(), libc::AT_REMOVEDIR) } == 0 {
                    return Ok(());
                }
                return Err(io::Error::last_os_error());
            }
            Err(e)
        }

        /// Add `bytes` at the end of the plain file `name` here (made when
        /// missing): not through a link, not waiting on a pipe, and not to a
        /// file with a second name.
        pub fn append(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
            use std::io::Write;
            use std::os::unix::fs::MetadataExt;
            let n = c(name)?;
            let flags = libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
            // SAFETY: a live fd we own and a NUL-terminated name.
            let fd = unsafe { libc::openat(self.dir.as_raw_fd(), n.as_ptr(), flags, 0o666 as libc::c_uint) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat just returned this fd to us.
            let mut f = unsafe { File::from_raw_fd(fd) };
            let meta = f.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(io::Error::other("it isn't a plain file with one name"));
            }
            f.write_all(bytes)
        }

        /// A link named `name` in this folder that leads to `target`,
        /// replacing what was at that name in one step.
        pub fn link(&self, name: &OsStr, target: &Path) -> io::Result<()> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let to = c(name)?;
            let short = super::cut_name(name);
            let tmp = c(OsStr::new(&format!(".{short}.{}.{}.link", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))?;
            let t = c(target.as_os_str())?;
            let fd = self.dir.as_raw_fd();
            // SAFETY: a live fd we own and NUL-terminated names.
            if unsafe { libc::symlinkat(t.as_ptr(), fd, tmp.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: live fds we own and NUL-terminated names.
            if unsafe { libc::renameat(fd, tmp.as_ptr(), fd, to.as_ptr()) } != 0 {
                let e = io::Error::last_os_error();
                // SAFETY: a live fd we own and a NUL-terminated name.
                unsafe { libc::unlinkat(fd, tmp.as_ptr(), 0) };
                return Err(e);
            }
            Ok(())
        }

        /// Replace the file `name` in this folder, in one step, with what `src` gives, at most `max` bytes
        /// (more: nothing is put there). The number of bytes put there.
        pub fn replace_from(&self, name: &OsStr, src: &mut dyn io::Read, max: u64) -> io::Result<u64> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let to = c(name)?;
            let short = super::cut_name(name);
            let tmp = c(OsStr::new(&format!(".{short}.{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))?;
            let fd = self.dir.as_raw_fd();
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a live fd we own and a NUL-terminated name.
            let t = unsafe { libc::openat(fd, tmp.as_ptr(), flags, 0o666 as libc::c_uint) };
            if t < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat just returned this fd to us.
            let mut t = unsafe { File::from_raw_fd(t) };
            let done = io::copy(&mut io::Read::take(&mut *src, max.saturating_add(1)), &mut t)
                .and_then(|n| if n > max { Err(io::Error::other(super::too_big(max))) } else { Ok(n) })
                .and_then(|n| t.sync_all().map(|_| n))
                .and_then(|n| {
                    // SAFETY: live fds we own and NUL-terminated names.
                    match unsafe { libc::renameat(fd, tmp.as_ptr(), fd, to.as_ptr()) } {
                        0 => Ok(n),
                        _ => Err(io::Error::last_os_error()),
                    }
                });
            if done.is_err() {
                // SAFETY: a live fd we own and a NUL-terminated name.
                unsafe { libc::unlinkat(fd, tmp.as_ptr(), 0) };
            }
            done
        }
    }
}

#[cfg(not(unix))]
mod folder {
    use std::ffi::OsStr;
    use std::io;
    use std::path::{Path, PathBuf};

    pub struct Folder {
        pub real: PathBuf,
    }

    impl Folder {
        pub fn open(dir: &Path) -> io::Result<Folder> {
            Ok(Folder { real: dunce::canonicalize(dir)? })
        }
        pub fn make(self, rel: &Path) -> io::Result<Folder> {
            self.walk(rel, true)
        }
        pub fn below(self, rel: &Path) -> io::Result<Folder> {
            self.walk(rel, false)
        }
        fn walk(self, rel: &Path, make: bool) -> io::Result<Folder> {
            let mut cur = self;
            for part in rel.components() {
                let std::path::Component::Normal(name) = part else { return Err(io::Error::other("not a plain folder name")) };
                cur = cur.child(name, make)?;
            }
            Ok(cur)
        }
        /// The folder `name` in this one (made when missing, with `make`),
        /// never through a link or a junction.
        pub fn child(&self, name: &OsStr, make: bool) -> io::Result<Folder> {
            let at = self.real.join(name);
            if make {
                match std::fs::create_dir(&at) {
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                    _ => {}
                }
            }
            if !std::fs::symlink_metadata(&at)?.is_dir() {
                return Err(io::Error::other("a part of its folder is a link or not a folder"));
            }
            Folder::open(&at)
        }
        pub fn replace(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
            crate::fs_atomic::atomic_write(&self.real.join(name), bytes)
        }

        pub fn link(&self, name: &OsStr, target: &Path) -> io::Result<()> {
            crate::fs_atomic::atomic_symlink(target, &self.real.join(name))
        }

        pub fn replace_from(&self, name: &OsStr, src: &mut dyn io::Read, max: u64) -> io::Result<u64> {
            let mut bytes = Vec::new();
            io::Read::read_to_end(&mut io::Read::take(&mut *src, max.saturating_add(1)), &mut bytes)?;
            if bytes.len() as u64 > max {
                return Err(io::Error::other(super::too_big(max)));
            }
            self.replace(name, &bytes).map(|_| bytes.len() as u64)
        }
        pub fn kind(&self, name: &OsStr) -> io::Result<Option<super::Kind>> {
            Ok(Some(match std::fs::symlink_metadata(self.real.join(name)) {
                Ok(m) if m.file_type().is_symlink() => super::Kind::Link,
                Ok(m) if m.is_dir() => super::Kind::Folder,
                Ok(m) if m.is_file() => super::Kind::File,
                Ok(_) => super::Kind::Other,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e),
            }))
        }
        pub fn names(&self) -> io::Result<Vec<std::ffi::OsString>> {
            std::fs::read_dir(&self.real)?.map(|e| e.map(|e| e.file_name())).collect()
        }
        /// [`Self::rename_to`] only when nothing has the name `new` there.
        pub fn rename_new_to(&self, name: &OsStr, to: &Folder, new: &OsStr) -> io::Result<()> {
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStrExt;
                let wide = |p: PathBuf| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
                let (from, into) = (wide(self.real.join(name)), wide(to.real.join(new)));
                // SAFETY: two NUL-terminated paths; no flag: nothing is replaced or copied.
                match unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(from.as_ptr(), into.as_ptr(), 0) } {
                    0 => Err(io::Error::last_os_error()),
                    _ => Ok(()),
                }
            }
            #[cfg(not(windows))]
            match to.kind(new)? {
                Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
                None => self.rename_to(name, to, new),
            }
        }
        /// Remove the folder `name` here if it is one and nothing is in it.
        pub fn remove_folder(&self, name: &OsStr) -> io::Result<()> {
            match self.kind(name)? {
                Some(super::Kind::Folder) => std::fs::remove_dir(self.real.join(name)),
                _ => Err(io::ErrorKind::NotADirectory.into()),
            }
        }
        pub fn rename_to(&self, name: &OsStr, to: &Folder, new: &OsStr) -> io::Result<()> {
            std::fs::rename(self.real.join(name), to.real.join(new))
        }
        pub fn remove(&self, name: &OsStr) -> io::Result<()> {
            let p = self.real.join(name);
            match std::fs::symlink_metadata(&p)? {
                m if m.is_dir() => std::fs::remove_dir(&p),
                // A junction, or a link to a folder, goes like a folder;
                // what it leads to stays.
                m if m.file_type().is_symlink() => std::fs::remove_dir(&p).or_else(|_| std::fs::remove_file(&p)),
                _ => std::fs::remove_file(&p),
            }
        }
        pub fn append(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
            use std::io::Write;
            let p = self.real.join(name);
            if std::fs::symlink_metadata(&p).is_ok_and(|m| !m.is_file()) {
                return Err(io::Error::other("it isn't a plain file"));
            }
            std::fs::OpenOptions::new().create(true).append(true).open(&p)?.write_all(bytes)
        }
    }
}

// ── telling it once ───────────────────────────────────────────────────

/// How the workspace's Thread gets the line (the daemon's, set at boot).
type Sink = fn(project_path: &str, text: &str) -> Result<(), String>;
static SINK: OnceLock<Sink> = OnceLock::new();

pub fn set_sink(sink: Sink) {
    let _ = SINK.set(sink);
}

/// What was told, by workspace and file (the reason is the value), kept in
/// `~/.k2` so a restart doesn't say it again. A file read again is forgotten:
/// if it goes wrong later, that is news.
static TOLD: Mutex<Option<BTreeMap<String, String>>> = Mutex::new(None);

/// At most this many files are remembered as told; past it, a refusal is
/// only logged (a workspace full of refused files can't flood the Thread).
const TOLD_MAX: usize = 2_000;
/// The told file is read only up to this size.
const TOLD_FILE_BYTES: u64 = 4 * 1024 * 1024;

fn told_file() -> Option<PathBuf> {
    Some(crate::paths::k2_home_opt()?.join("context-files-refused.json"))
}

fn with_told<R>(f: impl FnOnce(&mut BTreeMap<String, String>) -> (R, bool)) -> R {
    let mut g = TOLD.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(|| {
        let read = |p: PathBuf| -> Option<Vec<u8>> {
            let mut b = Vec::new();
            fs::File::open(p).ok()?.take(TOLD_FILE_BYTES + 1).read_to_end(&mut b).ok()?;
            (b.len() as u64 <= TOLD_FILE_BYTES).then_some(b)
        };
        told_file().and_then(read).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    });
    let (out, changed) = f(map);
    if changed {
        if let (Some(p), Ok(t)) = (told_file(), serde_json::to_string(map)) {
            if let Err(e) = crate::fs_atomic::atomic_write_private(&p, t.as_bytes()) {
                crate::log_debug!("[own-file] {}: {e}", p.display());
            }
        }
    }
    out
}

fn key(project_path: &str, file: &str) -> String {
    format!("{project_path}\n{file}")
}

/// [`told`] for a file known only by its path.
pub fn told_by_path(file: &Path, r: &Refused) {
    if let Some(ws) = workspace_of(file) {
        told(&ws, r);
    }
}

/// Tell the workspace's Thread that K2's own file `name` is missing at a
/// session's start, `said` in full, once for as long as that is so.
pub(crate) fn told_missing(project_path: &str, name: &str, said: &str) {
    tell(project_path, name, said, said);
}

/// Tell the workspace's Thread about `r`, once for this file and reason.
/// Not what somebody who gets no more than the workspaces was refused: that
/// says nothing about the file.
pub fn told(project_path: &str, r: &Refused) {
    if for_a_guest() && itself::now() == For::Nobody {
        crate::log_debug!("[own-file] {project_path}, for a guest: {r}");
        return;
    }
    crate::log_debug!("[own-file] {project_path}: {r}");
    tell(project_path, &r.file, &r.why, &r.notice());
}

/// Post `text` on the workspace's Thread, once for `file` and `why`.
fn tell(project_path: &str, file: &str, why: &str, text: &str) {
    let Some(sink) = SINK.get().copied() else { return };
    let k = key(project_path, file);
    let news = with_told(|m| {
        let news = m.get(&k).map(String::as_str) != Some(why) && (m.contains_key(&k) || m.len() < TOLD_MAX);
        if news {
            m.insert(k.clone(), why.to_string());
        }
        (news, news)
    });
    if !news {
        return;
    }
    let (project, text, why) = (project_path.to_string(), text.to_string(), why.to_string());
    let post = move || {
        if let Err(e) = sink(&project, &text) {
            crate::log_debug!("[own-file] the note for {project} wasn't posted ({e}); it is tried again at the next read");
            // Only this note's mark: a newer one for the file stays.
            with_told(|m| {
                let ours = m.get(&k) == Some(&why);
                if ours {
                    m.remove(&k);
                }
                ((), ours)
            });
        }
    };
    // Not on this thread: the caller may be in the middle of a database
    // write. One poster thread takes them in turn. Tests read the Thread
    // right after.
    if cfg!(any(test, feature = "test-util")) {
        post();
    } else {
        poster(Box::new(post));
    }
}

type Post = Box<dyn FnOnce() + Send>;

/// The one thread that posts the notes, in order.
fn poster(post: Post) {
    static TX: OnceLock<Mutex<std::sync::mpsc::Sender<Post>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Post>();
        let spawned = std::thread::Builder::new().name("own-file-notes".into()).spawn(move || {
            for post in rx {
                post();
            }
        });
        if let Err(e) = spawned {
            crate::log_debug!("[own-file] the notes thread didn't start ({e}); notes are only logged");
        }
        Mutex::new(tx)
    });
    let sent = tx.lock().unwrap_or_else(|p| p.into_inner()).send(post);
    if sent.is_err() {
        crate::log_debug!("[own-file] a note wasn't posted: the notes thread isn't there");
    }
}

/// Tests: read what was told from the file again, as after a restart.
#[cfg(any(test, feature = "test-util"))]
pub fn restart_for_test() {
    *TOLD.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

fn read_again(project_path: &str, file: &Path) {
    if SINK.get().is_some() {
        let k = key(project_path, &shown(Path::new(project_path), file));
        with_told(|m| {
            let gone = m.remove(&k).is_some();
            ((), gone)
        });
    }
}

#[cfg(all(test, unix))]
#[path = "own_file_tests.rs"]
mod tests;
