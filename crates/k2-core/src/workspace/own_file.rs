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

/// The fenced workspace `project` is (or lies in): its id and folder.
/// `Err` when the fences can't be read: that counts as fenced.
fn fence_over(conn: Option<&Connection>, project: &Path) -> Result<Option<(String, PathBuf)>, ()> {
    let rows = |c: &Connection| -> rusqlite::Result<Vec<(String, String)>> {
        c.prepare("SELECT id, path FROM projects WHERE TRIM(isolation_mode) != 'off'")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    };
    let found = match conn {
        Some(c) => rows(c),
        None => crate::db::try_shared().ok_or(())?.read(rows),
    };
    Ok(found.map_err(|_| ())?.into_iter().map(|(id, p)| (id, canon(Path::new(&p)))).find(|(_, p)| project.starts_with(p)))
}

/// Why the daemon doesn't use the file really at `real` for `project`;
/// `None`: it does. `file` is the name it was asked by, `links` how many
/// names the opened file has.
fn refusal(conn: Option<&Connection>, project: &Path, file: &Path, real: &Path, links: u64) -> Option<String> {
    const IT: &str = "the file it leads to";
    let ws = canon(project);
    let k2_home = crate::paths::k2_home();
    let home = crate::paths::home_dir();
    if real.starts_with(&ws) {
        // A workspace that holds K2's own folder (a home folder added as a
        // workspace) still doesn't reach into it by a link.
        // Its own `.k2` is then K2's folder, which may be reached by an older
        // name that links to it.
        let by_its_own_name = file.strip_prefix(project).is_ok_and(|rel| {
            let mut parts = rel.components();
            let first = parts.next().map(|c| ws.join(c)).unwrap_or_default();
            ws.join(rel) == real || (home.as_deref().is_some_and(|h| canon(h) == ws) && canon(&first) == canon(&k2_home) && canon(&first).join(parts) == real)
        });
        if !by_its_own_name && canon(&k2_home).starts_with(&ws) {
            let home = home.as_deref().unwrap_or(&ws);
            let r = AgentReach { home, k2_home: &k2_home, workspace: &ws, tmp_dir: None, fenced: false };
            return agent_fence::resolved_refusal(&r, real, Path::new(IT));
        }
        // A second name may be for a file the fence keeps from the agent.
        if links > 1 && !matches!(fence_over(conn, &ws), Ok(None)) {
            return Some("it has more than one name (a hard link), and this agent's folder fence is on".into());
        }
        return None;
    }
    let Some(home) = home else {
        return Some("it leads out of the workspace, and this server has no home folder to check that against".into());
    };
    let fence = fence_over(conn, &ws);
    let (fenced, workspace, tmp) = match &fence {
        Ok(None) => (false, ws.clone(), None),
        Ok(Some((id, path))) => {
            (true, path.clone(), crate::agent_cgroup::valid_ws(id).then(|| k2_home.join("agents").join(id).join("tmp")))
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
    let real = fs::canonicalize(path)?;
    let f = fs::File::open(&real)?;
    let meta = f.metadata()?;
    Ok((f, meta, real, 1))
}

/// `Ok(None)`: there is no such file.
fn open(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<fs::File>, Refused> {
    let project = Path::new(project_path);
    let no = |why: String| Refused { file: shown(project, file), why, writing: false };
    let (f, meta, real, links) = match open_plain(file) {
        Ok(o) => o,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(None),
        Err(e) => return Err(no(format!("it can't be opened ({})", e.kind()))),
    };
    if !meta.is_file() {
        return Err(no("it isn't a regular file".into()));
    }
    match refusal(conn, project, file, &real, links) {
        Some(why) => Err(no(why)),
        None => Ok(Some(f)),
    }
}

fn head_by(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    let Some(f) = open(conn, project_path, file)? else { return Ok(None) };
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    let mut bytes = Vec::new();
    f.take(HEAD_BYTES).read_to_end(&mut bytes).map_err(|e| no(format!("reading it failed ({})", e.kind())))?;
    let cut = bytes.len() as u64 == HEAD_BYTES;
    match String::from_utf8(bytes) {
        Ok(t) => Ok(Some(t)),
        // Cut inside a letter: up to it.
        Err(e) if cut && e.utf8_error().error_len().is_none() => {
            let upto = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(upto);
            Ok(Some(String::from_utf8(bytes).expect("valid up to here")))
        }
        Err(_) => Err(no("it isn't UTF-8 text".into())),
    }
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

fn body_by(conn: Option<&Connection>, project_path: &str, file: &Path) -> Result<Option<String>, Refused> {
    text_by(conn, project_path, file, BODY_BYTES)
}

fn text_by(conn: Option<&Connection>, project_path: &str, file: &Path, max: u64) -> Result<Option<String>, Refused> {
    let Some(f) = open(conn, project_path, file)? else { return Ok(None) };
    let no = |why: String| Refused { file: shown(Path::new(project_path), file), why, writing: false };
    let mut bytes = Vec::new();
    f.take(max + 1).read_to_end(&mut bytes).map_err(|e| no(format!("reading it failed ({})", e.kind())))?;
    if bytes.len() as u64 > max {
        return Err(no(format!("it is bigger than {} MB", max / (1024 * 1024))));
    }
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
    write_by(None, project_path, file, text)
}

/// [`write`] with the fences read on `conn` (boot).
pub fn write_on(conn: &Connection, project_path: &str, file: &Path, text: &str) -> Result<(), String> {
    write_by(Some(conn), project_path, file, text)
}

/// The workspace whose `.k2` folder holds `file`, from its path alone. Not
/// the user's home: the `.k2` there is K2's own folder.
fn workspace_of(file: &Path) -> Option<String> {
    let parts: Vec<Component> = file.components().collect();
    let dot = parts.iter().rposition(|c| matches!(c, Component::Normal(n) if crate::paths::is_workspace_dot_dir(&n.to_string_lossy())))?;
    let ws: PathBuf = parts[..dot].iter().collect();
    (dot > 0 && crate::paths::home_dir().is_none_or(|h| canon(&h) != canon(&ws))).then(|| ws.to_string_lossy().into_owned())
}

/// [`write`] for a file K2 keeps in a workspace's `.k2` folder (a skill),
/// when only its path is at hand. Any other path is written as it is.
pub fn write_in_dot_dir(file: &Path, text: &str) -> std::io::Result<()> {
    match workspace_of(file) {
        Some(ws) => write(&ws, file, text).map_err(std::io::Error::other),
        None => crate::fs_atomic::atomic_write_str(file, text),
    }
}

/// The whole text (at most `max` bytes) of a file in a workspace's `.k2`
/// folder, when only its path is at hand. `None`: it isn't in one, so this
/// rule isn't for it.
pub fn in_dot_dir(file: &Path, max: u64) -> Option<Result<Option<String>, Refused>> {
    workspace_of(file).map(|ws| text_by(None, &ws, file, max))
}

/// [`body`] for such a file: `None` when there is none, or it isn't read.
pub fn body_in_dot_dir(file: &Path) -> Option<String> {
    match workspace_of(file) {
        Some(ws) => body(&ws, file).unwrap_or_else(|r| {
            told(&ws, &r);
            None
        }),
        None => fs::read_to_string(file).ok(),
    }
}

fn write_by(conn: Option<&Connection>, project_path: &str, file: &Path, text: &str) -> Result<(), String> {
    let project = Path::new(project_path);
    let no = |why: String| String::from(Refused { file: shown(project, file), why, writing: true });
    let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
        return Err(no("it has no folder".into()));
    };
    // Missing folders are made only under a folder that passes.
    if !dir.exists() {
        let there = dir.ancestors().find(|a| a.exists()).unwrap_or(dir);
        let missing = dir.strip_prefix(there).unwrap_or(Path::new(""));
        if let Some(why) = refusal(conn, project, file, &canon(there).join(missing).join(name), 1) {
            return Err(no(why));
        }
        fs::create_dir_all(dir).map_err(|e| no(format!("its folder can't be made ({e})")))?;
    }
    let opened = folder::Folder::open(dir).map_err(|e| no(format!("its folder can't be opened ({})", e.kind())))?;
    if let Some(why) = refusal(conn, project, file, &opened.real.join(name), 1) {
        return Err(no(why));
    }
    opened.replace(name, text.as_bytes()).map_err(|e| no(format!("{e}")))
}

/// An open folder: files are put in the folder that was opened, whatever
/// its name leads to by then.
#[cfg(unix)]
mod folder {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io::{self, Write};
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
            let dir = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC).open(dir)?;
            let real = crate::agent_fence::fd_path(&dir).ok_or_else(|| io::Error::other("where it is can't be read"))?;
            Ok(Folder { dir, real })
        }

        pub fn replace(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let to = c(name)?;
            let tmp = c(OsStr::new(&format!(".{}.{}.{}.tmp", name.to_string_lossy(), std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))))?;
            let fd = self.dir.as_raw_fd();
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a live fd we own and a NUL-terminated name.
            let t = unsafe { libc::openat(fd, tmp.as_ptr(), flags, 0o666 as libc::c_uint) };
            if t < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: openat just returned this fd to us.
            let mut t = unsafe { File::from_raw_fd(t) };
            let done = t.write_all(bytes).and_then(|_| t.sync_all()).and_then(|_| {
                // SAFETY: live fds we own and NUL-terminated names.
                match unsafe { libc::renameat(fd, tmp.as_ptr(), fd, to.as_ptr()) } {
                    0 => Ok(()),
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
        pub fn replace(&self, name: &OsStr, bytes: &[u8]) -> io::Result<()> {
            crate::fs_atomic::atomic_write(&self.real.join(name), bytes)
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

fn told_file() -> Option<PathBuf> {
    Some(crate::paths::k2_home_opt()?.join("context-files-refused.json"))
}

fn with_told<R>(f: impl FnOnce(&mut BTreeMap<String, String>) -> (R, bool)) -> R {
    let mut g = TOLD.lock().unwrap_or_else(|p| p.into_inner());
    let map = g.get_or_insert_with(|| {
        told_file().and_then(|p| fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    });
    let (out, changed) = f(map);
    if changed {
        if let (Some(p), Ok(t)) = (told_file(), serde_json::to_string(map)) {
            if let Err(e) = crate::fs_atomic::atomic_write_str(&p, &t) {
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
        let news = m.get(&k) != Some(&r.why);
        if news {
            m.insert(k.clone(), r.why.clone());
        }
        (news, news)
    });
    if !news {
        return;
    }
    crate::log_debug!("[own-file] {project_path}: {r}");
    let (project, text) = (project_path.to_string(), r.notice());
    let post = move || {
        if let Err(e) = sink(&project, &text) {
            crate::log_debug!("[own-file] the note for {project} wasn't posted ({e}); it is tried again at the next read");
            with_told(|m| ((), m.remove(&k).is_some()));
        }
    };
    // Not on this thread: the caller may be in the middle of a database
    // write. Tests read the Thread right after.
    if cfg!(any(test, feature = "test-util")) {
        post();
    } else {
        std::thread::spawn(post);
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
