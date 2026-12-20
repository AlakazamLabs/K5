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

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use rusqlite::Connection;

use crate::agent_fence::{self, AgentReach};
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
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

// ── the rule ──────────────────────────────────────────────────────────

/// One registered folder: a workspace or one of its worktrees.
struct Place {
    id: String,
    path: PathBuf,
    fenced: bool,
    worktree: bool,
}

/// Every registered workspace and worktree, links resolved. `Err` when they
/// can't be read, or a fenced one has no absolute folder: then every agent
/// counts as fenced. A mode that is NULL or anything but `off` is fenced.
/// The audit rows have no folder and aren't workspaces.
fn places(conn: Option<&Connection>) -> Result<Vec<Place>, ()> {
    let rows = |c: &Connection| -> rusqlite::Result<Vec<(String, String, String, bool)>> {
        c.prepare(
            "SELECT id, path, COALESCE(TRIM(isolation_mode), ''), 0 FROM projects \
             UNION ALL SELECT w.project_id, w.worktree_path, COALESCE(TRIM(p.isolation_mode), ''), 1 \
             FROM workspaces w JOIN projects p ON p.id = w.project_id \
             WHERE w.worktree_path IS NOT NULL AND TRIM(w.worktree_path) != ''",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect()
    };
    let found = match conn {
        Some(c) => rows(c),
        None => crate::db::try_shared().ok_or(())?.read(rows),
    };
    let mut out = Vec::new();
    for (id, path, mode, worktree) in found.map_err(|_| ())? {
        if crate::db::AUDIT_SENTINEL_IDS.contains(&id.as_str()) {
            continue;
        }
        let fenced = mode != "off";
        let p = Path::new(path.trim());
        if !p.is_absolute() {
            if fenced {
                return Err(());
            }
            continue;
        }
        out.push(Place { id, path: canon(p), fenced, worktree });
    }
    Ok(out)
}

/// The fence over the workspace at `ws` (resolved): the nearest registered
/// folder that holds it decides. Its folder, and the agent's temp dir when
/// `ws` is that workspace itself. `Err`: counts as fenced.
fn fence_over(conn: Option<&Connection>, ws: &Path) -> Result<Option<(PathBuf, Option<String>)>, ()> {
    let all = places(conn)?;
    let nearest = all.iter().filter(|p| ws.starts_with(&p.path)).max_by_key(|p| p.path.components().count());
    Ok(nearest.filter(|p| p.fenced).map(|p| (p.path.clone(), (p.path == ws && !p.worktree).then(|| p.id.clone()))))
}

/// The files a home folder that is itself a workspace keeps in the product's
/// own folder (its `.k2`): what a workspace keeps there, nothing of K2's.
/// `agents` and `agent-templates` are K2's own there (agents' temp folders,
/// the template library), so a home workspace's old per-agent folders of
/// those names aren't its files.
const HOME_WORKSPACE_FILES: &[&str] = &[
    "agent", "PROJECT.md", "AGENTS.md", "CLAUDE.md", "skills", "heartbeats", "context", "inbox", "done", "reviews", "wiki",
    "review-checklist.md", "reservations.json", "migration", "backups", "prds", ".last-skill-regen", ".regen-in-flight",
    ".skip-harness-management", ".harness-fanout-enabled", ".agents-md-generate", ".harvest-0.32.7-done",
];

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
    if !crate::paths::is_workspace_dot_dir(&dot.to_string_lossy()) {
        return false;
    }
    let rest: Vec<Component> = parts.collect();
    if rest.iter().any(|c| !matches!(c, Component::Normal(_))) {
        return false;
    }
    let Some(Component::Normal(kind)) = rest.first() else { return false };
    if !HOME_WORKSPACE_FILES.iter().any(|k| *kind == std::ffi::OsStr::new(k)) {
        return false;
    }
    let names: Vec<_> = rest.iter().map(|c| c.as_os_str()).collect();
    if write && read_only_part(&names, FOLDS_CASE) {
        return false;
    }
    let folder = canon(&ws.join(dot));
    let product = std::iter::once(crate::paths::k2_home()).chain(crate::paths::WORKSPACE_DOT_DIR_NAMES.iter().map(|n| ws.join(n)));
    product.map(|h| canon(&h)).any(|h| h == folder) && folder.join(rest.iter().collect::<PathBuf>()) == real
}

/// Why the daemon doesn't use the file really at `real` for `project`;
/// `None`: it does. `file` is the name it was asked by, `links` how many
/// names the opened file has, `write` whether it is about to be written.
fn refusal(conn: Option<&Connection>, project: &Path, file: &Path, real: &Path, links: u64, write: bool) -> Option<String> {
    const IT: &str = "the file it leads to";
    // A second name can't be traced to where else the file is (K2's folder,
    // a credential folder); a file with none is gone.
    if links != 1 {
        return Some(match links {
            0 => "it was removed while it was read".into(),
            _ => "it has more than one name (a hard link)".into(),
        });
    }
    if cfg!(target_os = "linux") && real.to_string_lossy().ends_with(" (deleted)") {
        return Some("it was removed while it was read".into());
    }
    let ws = canon(project);
    let k2_home = crate::paths::k2_home();
    let home = crate::paths::home_dir();
    // K2's own folder (under every name) and the credential folders, for
    // every workspace, inside it or not; only a home that is a workspace
    // keeps its own files in its `.k2`.
    // With no home folder to check against, the daemon's own folder is still
    // closed (the credential folders are the home's).
    if home.is_none() && real.starts_with(canon(&k2_home)) {
        return Some(format!("{IT} is in {}'s own folder", crate::brand::PRODUCT_NAME));
    }
    if let Some(h) = home.as_deref() {
        let r = AgentReach { home: h, k2_home: &k2_home, workspace: &ws, tmp_dir: None, fenced: false };
        if let Some(why) = agent_fence::resolved_refusal(&r, real, Path::new(IT)) {
            if !home_workspace_file(project, &ws, home.as_deref(), file, real, write) {
                return Some(why);
            }
        }
    }
    if real.starts_with(&ws) {
        return None;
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
    for p in all.iter().filter(|p| p.path != ws && real.starts_with(&p.path)) {
        let inner = real.strip_prefix(&p.path).ok().and_then(|r| r.components().next());
        let own_folder = inner.is_some_and(|c| crate::paths::is_workspace_dot_dir(&c.as_os_str().to_string_lossy()));
        if p.fenced || own_folder {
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

/// The opener where the opened file can't say where it is (Windows until
/// the handle is asked, 0.47.8): the path is resolved first. Compiled for
/// the tests everywhere, so the rule above it is tested with it on Linux.
#[cfg(any(not(unix), test))]
fn open_by_name(path: &Path) -> std::io::Result<(fs::File, fs::Metadata, PathBuf, u64)> {
    let real = fs::canonicalize(path)?;
    let f = fs::File::open(&real)?;
    let meta = f.metadata()?;
    Ok((f, meta, real, 1))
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

fn bytes_inside_by(project_path: &str, file: &Path, max: u64, opener: Opener) -> Result<Option<Vec<u8>>, Refused> {
    let ws = canon(Path::new(project_path));
    // Where the opener found it (the handle's own path, or the resolved
    // name where the handle can't say).
    let Some((f, real)) = open_at(None, project_path, file, opener)? else { return Ok(None) };
    let home = crate::paths::home_dir();
    if !real.starts_with(&ws) && !home_workspace_file(Path::new(project_path), &ws, home.as_deref(), file, &real, false) {
        return Err(Refused { file: shown(Path::new(project_path), file), why: "the file it leads to is outside the workspace".into(), writing: false });
    }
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
    let dot = parts.iter().position(|c| matches!(c, Component::Normal(n) if crate::paths::is_workspace_dot_dir(&n.to_string_lossy())))?;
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
/// anywhere from the workspace down to it (itself included), and its real
/// path inside the workspace. For a folder about to be moved or trashed by
/// its name.
pub fn own_dir(project_path: &str, dir: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let no = |why: &str| String::from(Refused { file: shown(project, dir), why: why.into(), writing: true });
    let below = dir.strip_prefix(project).map_err(|_| no("it isn't in the workspace"))?;
    let mut at = project.to_path_buf();
    for part in below.components() {
        let std::path::Component::Normal(n) = part else { return Err(no("it isn't a plain path")) };
        at.push(n);
        match fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err(no("a part of its path is a link")),
            Ok(_) => {}
            Err(e) => return Err(no(&format!("it can't be checked ({})", e.kind()))),
        }
    }
    let real = fs::canonicalize(dir).map_err(|e| no(&format!("it can't be checked ({})", e.kind())))?;
    if !real.starts_with(canon(project)) {
        return Err(no("the folder it leads to is outside the workspace"));
    }
    Ok(())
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
    if let Some(dir) = to.parent() {
        make_dir(project_path, dir)?;
    }
    let (dst, dst_name) = entry_folder(project, to)?;
    src.rename_to(&src_name, &dst, &dst_name)
        .map_err(|e| String::from(Refused { file: shown(project, from), why: format!("it can't be moved ({e})"), writing: true }))
}

/// Remove the workspace's own file (or empty folder) `path`, from its
/// opened and checked folder. A link at that name is left as it is.
pub fn remove(project_path: &str, path: &Path) -> Result<(), String> {
    let project = Path::new(project_path);
    let (f, name) = entry_folder(project, path)?;
    if fs::symlink_metadata(f.real.join(&name)).is_ok_and(|m| m.file_type().is_symlink()) {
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
            let mut cur = self;
            for part in rel.components() {
                let std::path::Component::Normal(name) = part else { return Err(io::Error::other("not a plain folder name")) };
                let n = c(name)?;
                let fd = cur.dir.as_raw_fd();
                // SAFETY: a live fd we own and a NUL-terminated name.
                if unsafe { libc::mkdirat(fd, n.as_ptr(), 0o777 as libc::mode_t) } != 0 {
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
                cur = Folder { dir, real };
            }
            Ok(cur)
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
            Ok(Folder { real: std::fs::canonicalize(dir)? })
        }
        pub fn make(self, rel: &Path) -> io::Result<Folder> {
            let at = self.real.join(rel);
            std::fs::create_dir_all(&at)?;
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
        pub fn rename_to(&self, name: &OsStr, to: &Folder, new: &OsStr) -> io::Result<()> {
            std::fs::rename(self.real.join(name), to.real.join(new))
        }
        pub fn remove(&self, name: &OsStr) -> io::Result<()> {
            let p = self.real.join(name);
            match std::fs::symlink_metadata(&p)? {
                m if m.is_dir() => std::fs::remove_dir(&p),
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

/// Tell the workspace's Thread about `r`, once for this file and reason.
pub fn told(project_path: &str, r: &Refused) {
    let Some(sink) = SINK.get().copied() else {
        crate::log_debug!("[own-file] {project_path}: {r}");
        return;
    };
    let k = key(project_path, &r.file);
    let news = with_told(|m| {
        let news = m.get(&k) != Some(&r.why) && (m.contains_key(&k) || m.len() < TOLD_MAX);
        if news {
            m.insert(k.clone(), r.why.clone());
        }
        (news, news)
    });
    crate::log_debug!("[own-file] {project_path}: {r}");
    if !news {
        return;
    }
    let (project, text, why) = (project_path.to_string(), r.notice(), r.why.clone());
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
