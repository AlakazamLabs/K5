//! What a push holds, and the tar it goes in.
//!
//! In a git repository: its tracked files, and the untracked ones git
//! doesn't ignore. Anywhere else: the folder, less what `.k5cignore` names.
//! A link goes in as a link and is never followed, so nothing outside the
//! folder is read. Files that look like secrets stay here unless git tracks
//! them. The same files always give the same tar: names in order, no owner,
//! one fixed time.

use crate::config::Own;
use crate::out;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// The service's most for a source.
pub const SOURCE_MAX: u64 = 2 << 30;
/// Every file's time: 2020-01-01. Not 1970, which zip files can't hold.
const MTIME: u64 = 1_577_836_800;

#[derive(Debug, PartialEq)]
enum Kind {
    Dir,
    File { size: u64, exec: bool },
    Link(PathBuf),
}

#[derive(Default)]
pub struct Options {
    pub with_git: bool,
    pub secrets: bool,
}

pub struct Plan {
    root: PathBuf,
    entries: BTreeMap<PathBuf, Kind>,
    /// Where the command starts, from the top of the push.
    pub cwd: String,
    /// The tar's length.
    pub len: u64,
    /// Lines for the person: what stays here.
    pub notes: Vec<String>,
    left_out: Vec<PathBuf>,
    /// k5c's own tokens, which no option pushes.
    own: Own,
    /// `root` with no links in it, to know those by.
    real_root: PathBuf,
}

impl Plan {
    pub fn files(&self) -> u64 {
        self.entries.values().filter(|k| **k != Kind::Dir).count() as u64
    }

    pub fn bytes(&self) -> u64 {
        self.entries.values().map(|k| if let Kind::File { size, .. } = k { *size } else { 0 }).sum()
    }
}

/// A path in a message, with `/` between its parts on every system: as git
/// and the archive have it, whichever way the path came here.
fn show(p: &Path) -> String {
    out::clean(&spelled(&p.display().to_string(), std::path::MAIN_SEPARATOR))
}

/// `path`, where `sep` is what the system puts between its parts. (Where that
/// is `/`, a backslash is part of a name, and stays.)
fn spelled(path: &str, sep: char) -> String {
    path.replace(sep, "/")
}

/// What a push of `dir` sends, with the command started in its `sub`.
pub fn plan(dir: &Path, sub: Option<&str>, opt: &Options, own: Own) -> Result<Plan, String> {
    // Windows' canonical paths start with \\?\, which git doesn't take.
    let full = if cfg!(windows) { std::path::absolute(dir) } else { dir.canonicalize() };
    let dir = full.map_err(|e| format!("{}: {e}", show(dir)))?;
    if !dir.is_dir() {
        return Err(format!("{} isn't a folder", show(&dir)));
    }
    let (root, prefix) = match git_top(&dir)? {
        Some((top, prefix)) => (top, Some(prefix)),
        None => (dir, None),
    };
    let real_root = root.canonicalize().map_err(|e| format!("{}: {e}", show(&root)))?;
    let mut p = Plan { root, entries: BTreeMap::new(), cwd: String::new(), len: 0, notes: vec![], left_out: vec![], own, real_root };
    let in_git = prefix.is_some();
    if in_git {
        let root = p.root.clone();
        p.git(&root, Path::new(""), opt)?;
        if opt.with_git {
            let dot = p.root.join(".git");
            if !fs::symlink_metadata(&dot).is_ok_and(|m| m.is_dir()) {
                return Err("--with-git: this is a worktree or a submodule, whose git data is outside the folder".into());
            }
            p.walk(Path::new(".git"), &mut |_, _| Keep::Yes)?;
        }
    } else {
        p.folder(opt)?;
    }
    let prefix = prefix.unwrap_or_default();
    if !prefix.as_os_str().is_empty() && !p.entries.keys().any(|k| k.starts_with(&prefix)) {
        p.notes.push(format!("git ignores everything in {}, so none of it is pushed", show(&prefix)));
    }
    let cwd = match sub {
        Some(s) => prefix.join(below(s)?),
        None => prefix,
    };
    if !cwd.as_os_str().is_empty() {
        if !p.real_parents(&cwd.join("x")) {
            return Err(format!("--cwd: {} isn't a folder in what is pushed", show(&cwd)));
        }
        // Even with nothing in it, the command starts there.
        p.entries.insert(cwd.clone(), Kind::Dir);
    }
    let parts: Option<Vec<&str>> = cwd.iter().map(|c| c.to_str()).collect();
    p.cwd = parts.ok_or("the folder the command starts in has a name that isn't UTF-8")?.join("/");
    if !p.left_out.is_empty() {
        let names: Vec<String> = p.left_out.iter().take(5).map(|n| show(n)).collect();
        let more = if p.left_out.len() > 5 { format!(" and {} more", p.left_out.len() - 5) } else { String::new() };
        let folders = p.left_out.iter().any(|n| n.as_os_str().as_encoded_bytes().ends_with(std::path::MAIN_SEPARATOR_STR.as_bytes()));
        let n = out::count(p.left_out.len() as u64, if folders { "path" } else { "file" });
        let not = if in_git { "that look like secrets and aren't in git" } else { "that look like secrets" };
        p.notes.push(format!("left out {n} {not}: {}{more} (--push-secrets sends them)", names.join(", ")));
    }
    let too_big = |n: u64| {
        format!(
            "this push is {}, and the service takes at most {}: --push a subfolder, or leave files out with {}",
            if n == u64::MAX { "too big to count".into() } else { out::bytes(n) },
            out::bytes(SOURCE_MAX),
            if in_git { ".gitignore" } else { ".k5cignore" }
        )
    };
    match p.fits() {
        Ok(None) => Ok(p),
        Ok(Some(n)) => Err(too_big(n)),
        Err(e) => Err(format!("this folder can't be put in a tar: {}", out::clean(&e.to_string()))),
    }
}

/// A folder named from where you are, never above it.
fn below(s: &str) -> Result<PathBuf, String> {
    let mut p = PathBuf::new();
    for c in Path::new(s).components() {
        match c {
            Component::Normal(n) => p.push(n),
            Component::CurDir => {}
            _ => return Err("--cwd is a folder inside what is pushed: no / at its start and no ..".into()),
        }
    }
    Ok(p)
}

/// git in `dir`, as the person's own, less what a hook or a shell would
/// point elsewhere, and without the token or where it is.
fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output, io::Error> {
    let mut c = Command::new("git");
    // fsmonitor runs a program the repository names.
    c.arg("-C").arg(dir).args(["-c", "core.fsmonitor=false"]).args(args).env("LC_ALL", "C").env_remove("K5C_TOKEN").env_remove("K5C_TOKEN_FILE");
    for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_NAMESPACE", "GIT_LITERAL_PATHSPECS"] {
        c.env_remove(v);
    }
    c.output()
}

fn git_says(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = git(dir, args).map_err(|e| format!("this folder is in a git repository, and git didn't start: {e}"))?;
    if o.status.success() {
        return Ok(o.stdout);
    }
    let why = String::from_utf8_lossy(&o.stderr);
    Err(format!("git {}: {}", args[0], out::clean(why.lines().next().unwrap_or("failed"))))
}

/// The top of `dir`'s git work tree and where `dir` is in it, or `None`
/// outside git.
fn git_top(dir: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    if !dir.ancestors().any(|a| fs::symlink_metadata(a.join(".git")).is_ok()) {
        return Ok(None);
    }
    // A repository git can't read isn't taken as a plain folder: that would
    // push what it ignores.
    let line = |dir: &Path, args: &[&str]| {
        git_says(dir, args).map(|mut b| {
            while matches!(b.last(), Some(b'\n' | b'\r')) {
                b.pop();
            }
            path(&b)
        })
    };
    let prefix = line(dir, &["rev-parse", "--show-prefix"])?;
    let top = line(dir, &["rev-parse", "--show-toplevel"])?;
    // The repository's own config (core.worktree) can name any folder as its
    // top: another one, or one above that is someone else's repository. So
    // the top has to hold this folder, and be the top of the same repository
    // when git is asked there.
    let real = |p: &Path| p.canonicalize().map_err(|e| format!("{}: {e}", show(p)));
    let git_dir = |at: &Path| line(at, &["rev-parse", "--absolute-git-dir"]).ok().and_then(|p| p.canonicalize().ok());
    let ours = git_dir(dir);
    if !real(dir)?.starts_with(real(&top)?) || ours.is_none() || ours != git_dir(&top) {
        return Err(format!(
            "{}: its git repository has its files somewhere else, in {} (core.worktree), and k5c pushes nothing from outside the folder",
            show(dir),
            show(&top)
        ));
    }
    Ok(Some((top, prefix.components().collect())))
}

#[cfg(unix)]
fn path(b: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(b).into()
}

#[cfg(not(unix))]
fn path(b: &[u8]) -> PathBuf {
    String::from_utf8_lossy(b).into_owned().into()
}

fn lower(p: &Path) -> Vec<String> {
    p.iter().map(|c| c.to_string_lossy().to_lowercase()).collect()
}

/// A name people give files with keys, passwords or tokens in them.
fn looks_secret(p: &Path) -> bool {
    const NAMES: [&str; 13] = [
        "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_ecdsa_sk", "id_ed25519_sk", ".netrc", "_netrc", ".npmrc",
        ".pypirc", ".git-credentials", ".pgpass", ".htpasswd",
    ];
    const ENDS: [&str; 8] = [".pem", ".key", ".p12", ".pfx", ".p8", ".jks", ".keystore", ".kdbx"];
    // Names that say nothing away from their folder.
    const PLACES: [[&str; 2]; 3] = [[".docker", "config.json"], [".cargo", "credentials"], [".cargo", "credentials.toml"]];
    let lower = lower(p);
    let Some((name, folders)) = lower.split_last() else { return false };
    name.starts_with(".env")
        || NAMES.contains(&name.as_str())
        || ENDS.iter().any(|e| name.ends_with(e))
        || (1..=folders.len()).any(|n| secret_folder(&folders[..n]))
        || PLACES.iter().any(|p| lower.ends_with(&p.map(String::from)))
        || lower.ends_with(&[".config", "gh", "hosts.yml"].map(String::from))
}

/// A folder whose every file is taken for a secret, by its path in lower
/// case.
fn secret_folder(lower: &[String]) -> bool {
    const FOLDERS: [&str; 4] = [".ssh", ".aws", ".gnupg", ".kube"];
    lower.last().is_some_and(|f| FOLDERS.contains(&f.as_str())) || lower.ends_with(&[".config", "k5c"].map(String::from))
}

enum Keep {
    Yes,
    No,
    Secret,
}

impl Plan {
    /// Refuses a path git lists that leads out of the folder: git reads any
    /// path out of an index someone made by hand. Asked before anything is
    /// done with the path, so nothing out there is looked at and no git is
    /// started there.
    fn within(rel: &Path) -> Result<(), String> {
        if rel.components().all(|c| matches!(c, Component::Normal(_))) {
            return Ok(());
        }
        Err(format!("git lists {}, which isn't in the folder: k5c pushes nothing from outside it", show(rel)))
    }

    /// Adds what is at `rel`, as it is on disk. Something that's gone, or
    /// that is neither a file, a folder nor a link, isn't pushed.
    fn add(&mut self, rel: PathBuf, index_exec: bool) -> Result<(), String> {
        let full = self.root.join(&rel);
        let m = match fs::symlink_metadata(&full) {
            Ok(m) => m,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(()),
            Err(e) => return Err(format!("{}: {e}", show(&rel))),
        };
        if self.own_token(&rel, &m)? {
            self.notes.push(format!("left out {}: it's k5c's own token, which is never pushed", show(&rel)));
            return Ok(());
        }
        let t = m.file_type();
        let kind = if t.is_symlink() {
            Kind::Link(fs::read_link(&full).map_err(|e| format!("{}: {e}", show(&rel)))?)
        } else if t.is_dir() {
            Kind::Dir
        } else if t.is_file() {
            Kind::File { size: m.len(), exec: executable(&m, index_exec) }
        } else {
            self.notes.push(format!("left out {}: not a file, a folder or a link", show(&rel)));
            return Ok(());
        };
        self.entries.insert(rel, kind);
        Ok(())
    }

    /// Is this k5c's own token: a token file, a link to one, another name
    /// for one, or a file with the same token in it?
    fn own_token(&self, rel: &Path, m: &fs::Metadata) -> Result<bool, String> {
        let full = self.root.join(rel);
        if m.file_type().is_symlink() {
            return Ok(full.canonicalize().is_ok_and(|p| self.own.is(&p)));
        }
        if !m.is_file() {
            return Ok(false);
        }
        if self.own.is(&self.real_root.join(rel)) {
            return Ok(true);
        }
        if !self.own.may_be(m.len()) {
            return Ok(false);
        }
        // Only a file of a token's own size is looked into.
        open(&full).and_then(|f| self.own.holds(f)).map_err(|e| format!("{}: {e}", show(rel)))
    }

    /// Leaves out what looks like a secret. k5c's own token is said to be
    /// one: --push-secrets doesn't send it.
    fn leave(&mut self, rel: PathBuf) -> Result<(), String> {
        match fs::symlink_metadata(self.root.join(&rel)) {
            Ok(m) if self.own_token(&rel, &m).unwrap_or(false) => self.add(rel, false),
            // A folder, whole: not even the names of those in it go.
            Ok(m) if m.is_dir() => {
                self.left_out.push(rel.join(""));
                Ok(())
            }
            _ => {
                self.left_out.push(rel);
                Ok(())
            }
        }
    }

    /// True when every folder above `rel` is a folder, not a link to one
    /// (which could lead out).
    fn real_parents(&self, rel: &Path) -> bool {
        let up = rel.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty());
        up.into_iter().all(|a| fs::symlink_metadata(self.root.join(a)).is_ok_and(|m| m.is_dir()))
    }

    /// The repository at `dir`, `at` in the push: `git ls-files -co
    /// --exclude-standard`, with its submodules' files.
    fn git(&mut self, dir: &Path, at: &Path, opt: &Options) -> Result<(), String> {
        let tracked = git_says(dir, &["ls-files", "-z", "--cached", "--stage"])?;
        for e in tracked.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            // `<mode> <object> <stage>\t<path>`
            let tab = e.iter().position(|b| *b == b'\t').ok_or("git ls-files: an answer k5c can't read")?;
            let rel = at.join(path(&e[tab + 1..]));
            Plan::within(&rel)?;
            if !self.real_parents(&rel) {
                continue;
            }
            if e.starts_with(b"160000") {
                let sub = self.root.join(&rel);
                if fs::symlink_metadata(&sub).is_ok_and(|m| m.is_dir()) && fs::symlink_metadata(sub.join(".git")).is_ok() {
                    self.git(&sub, &rel, opt)?;
                }
            }
            self.add(rel, e.starts_with(b"100755"))?;
        }
        let untracked = git_says(dir, &["ls-files", "-z", "--others", "--exclude-standard"])?;
        for e in untracked.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let rel: PathBuf = at.join(path(e)).components().collect();
            Plan::within(&rel)?;
            if e.ends_with(b"/") {
                self.notes.push(format!("left out {}/: a git repository of its own", show(&rel)));
            } else if !opt.secrets && looks_secret(&rel) {
                self.leave(rel)?;
            } else if self.real_parents(&rel) {
                self.add(rel, false)?;
            }
        }
        Ok(())
    }

    /// The folder itself, outside git.
    fn folder(&mut self, opt: &Options) -> Result<(), String> {
        let f = self.root.join(".k5cignore");
        let mut rules = ignore::gitignore::GitignoreBuilder::new(&self.root);
        match fs::symlink_metadata(&f) {
            Ok(m) if m.is_file() => {
                if let Some(e) = rules.add(&f) {
                    return Err(format!(".k5cignore: {e}"));
                }
            }
            Ok(_) => return Err(".k5cignore isn't a file".into()),
            Err(_) => {}
        }
        let rules = rules.build().map_err(|e| format!(".k5cignore: {e}"))?;
        let (with_git, secrets) = (opt.with_git, opt.secrets);
        self.walk(Path::new(""), &mut |rel, dir| {
            let secret = || if dir { secret_folder(&lower(rel)) } else { looks_secret(rel) };
            if rules.matched(rel, dir).is_ignore() || (!with_git && rel.file_name().is_some_and(|n| n == ".git")) {
                Keep::No
            } else if !secrets && secret() {
                Keep::Secret
            } else {
                Keep::Yes
            }
        })
    }

    /// Everything under `at` that `keep` takes. Links aren't followed.
    fn walk(&mut self, at: &Path, keep: &mut dyn FnMut(&Path, bool) -> Keep) -> Result<(), String> {
        let mut todo = vec![at.to_path_buf()];
        while let Some(dir) = todo.pop() {
            if !dir.as_os_str().is_empty() {
                self.entries.insert(dir.clone(), Kind::Dir);
            }
            let cant = |e: io::Error| format!("{}: {e}", show(&dir));
            for e in fs::read_dir(self.root.join(&dir)).map_err(cant)? {
                let e = e.map_err(cant)?;
                let is_dir = e.file_type().map_err(cant)?.is_dir();
                let rel = dir.join(e.file_name());
                match keep(&rel, is_dir) {
                    Keep::No => {}
                    Keep::Secret => self.leave(rel)?,
                    Keep::Yes if is_dir => todo.push(rel),
                    Keep::Yes => self.add(rel, false)?,
                }
            }
        }
        self.left_out.sort();
        Ok(())
    }

    /// Sets the tar's length. When the service wouldn't take one so big, says
    /// how big it is (`u64::MAX`: past counting). The files' sizes come
    /// first, so a huge or sparse file is refused before the tar is counted,
    /// and the count reads no file.
    fn fits(&mut self) -> io::Result<Option<u64>> {
        let bytes = self.entries.values().try_fold(0u64, |n, k| match k {
            Kind::File { size, .. } => n.checked_add(*size),
            _ => Some(n),
        });
        match bytes {
            Some(n) if n <= SOURCE_MAX => {}
            n => return Ok(Some(n.unwrap_or(u64::MAX))),
        }
        self.len = self.length()?;
        Ok(Some(self.len).filter(|n| *n > SOURCE_MAX))
    }

    /// Writes the tar, with the files as they are now.
    pub fn tar(&self, w: &mut dyn Write) -> io::Result<()> {
        self.write(w, true).map(|_| ())
    }

    /// The tar's length: its headers as they are written, and each file's
    /// size padded to a block. No file is read, so a sparse one costs nothing.
    fn length(&self) -> io::Result<u64> {
        let mut heads = Count(0);
        let data = self.write(&mut heads, false)?;
        heads.0.checked_add(data).ok_or_else(|| io::Error::other("a tar too long to count"))
    }

    /// The tar, or (`real` false) its headers alone, with what the files'
    /// bodies and padding would add returned.
    fn write(&self, w: &mut dyn Write, real: bool) -> io::Result<u64> {
        let too_long = || io::Error::other("a tar too long to count");
        let mut data = 0u64;
        let mut b = tar::Builder::new(w);
        for (rel, kind) in &self.entries {
            let mut h = tar::Header::new_gnu();
            h.set_mtime(MTIME);
            h.set_uid(0);
            h.set_gid(0);
            h.set_size(0);
            h.set_mode(0o755);
            match kind {
                Kind::Dir => {
                    h.set_entry_type(tar::EntryType::Directory);
                    b.append_data(&mut h, rel, io::empty())?;
                }
                Kind::Link(to) => {
                    h.set_entry_type(tar::EntryType::Symlink);
                    h.set_mode(0o777);
                    b.append_link(&mut h, rel, to)?;
                }
                Kind::File { size, exec } => {
                    h.set_entry_type(tar::EntryType::Regular);
                    h.set_size(*size);
                    h.set_mode(if *exec { 0o755 } else { 0o644 });
                    if real {
                        let f = open(&self.root.join(rel)).map_err(|e| here(rel, &e))?;
                        b.append_data(&mut h, rel, Exactly { f, left: *size, rel })?;
                    } else {
                        // The header as it goes out; the body is counted.
                        b.append_data(&mut h, rel, io::empty())?;
                        let padded = size.div_ceil(512).checked_mul(512).ok_or_else(too_long)?;
                        data = data.checked_add(padded).ok_or_else(too_long)?;
                    }
                }
            }
        }
        b.into_inner()?.flush()?;
        Ok(data)
    }
}

#[cfg(unix)]
fn executable(m: &fs::Metadata, _: bool) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

/// Windows keeps no such bit: git's index does.
#[cfg(not(unix))]
fn executable(_: &fs::Metadata, index_exec: bool) -> bool {
    index_exec
}

/// Opens a file, never through a link that took its place, and never waits
/// on a pipe that did.
fn open(p: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT};
        // The thing itself, not what it links to.
        let f = fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
        let m = f.metadata()?;
        if !m.is_file() {
            return Err(io::Error::other("it isn't a file any more"));
        }
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            return Ok(f);
        }
        // A file kept by deduplication or in a cloud folder is a reparse
        // point too, and has its contents only when opened as usual (below).
    }
    let f = o.open(p)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(io::Error::other("it isn't a file any more")) }
}

/// A failure of a file here, told apart from one of the connection.
#[derive(Debug)]
pub struct Here(pub String);

impl std::fmt::Display for Here {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Here {}

fn here(rel: &Path, e: &io::Error) -> io::Error {
    io::Error::other(Here(format!("{}: {e}", show(rel))))
}

/// A file's bytes, as many as the tar says: one that grew is cut there, and
/// one that shrank is an error.
struct Exactly<'a> {
    f: fs::File,
    left: u64,
    rel: &'a Path,
}

impl Read for Exactly<'_> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Ok(0);
        }
        let max = b.len().min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let n = loop {
            match self.f.read(&mut b[..max]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                r => break r.map_err(|e| here(self.rel, &e))?,
            }
        };
        if n == 0 && max > 0 {
            return Err(here(self.rel, &io::Error::other("it got shorter while it was being pushed")));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

struct Count(u64);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(b.len() as u64);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_look_like_secrets() {
        for yes in [".env", "a/.env.local", "x.PEM", "deploy.key", "id_rsa", "k/ID_ED25519", ".ssh/config", ".aws/credentials", ".npmrc",
            ".config/k5c/token", "home/.config/k5c/old/token", ".docker/config.json", "a/.cargo/credentials", ".cargo/credentials.toml", ".config/gh/hosts.yml"] {
            assert!(looks_secret(Path::new(yes)), "{yes}");
        }
        for no in ["id_rsa.pub", "environment", "src/key.rs", "pem", "env", "keys/a.txt", "a.env.md", "ssh/config", "k5c/token", "config.json",
            ".cargo/config.toml", "hosts.yml", ".config/gh/config.yml"] {
            assert!(!looks_secret(Path::new(no)), "{no}");
        }
    }

    #[test]
    fn a_path_is_spelled_with_a_slash_in_messages() {
        assert_eq!(spelled(r"sub\tok", '\\'), "sub/tok");
        assert_eq!(spelled("sub/tok", '\\'), "sub/tok");
        assert_eq!(spelled(r"C:\r\sub/tok", '\\'), "C:/r/sub/tok");
        assert_eq!(spelled(r"a\name", '/'), r"a\name");
        assert_eq!(show(&Path::new("sub").join("tok")), "sub/tok");
        assert_eq!(show(&Path::new("sub").join("")), "sub/");
    }

    /// Git gives a path with `/`; one put together here has the system's
    /// separator. On Windows those differ, and no rule and nothing in the
    /// archive may depend on which it is. (Elsewhere the two are the same.)
    #[test]
    fn a_path_is_one_path_by_either_separator() {
        let joined = |p: &str| p.split('/').collect::<PathBuf>();
        for (p, secret) in [
            (".ssh/config", true), ("a/.aws/b/c", true), ("a/.config/k5c/x", true), ("x/.docker/config.json", true),
            (".config/gh/hosts.yml", true), ("a/id_rsa", true), ("a/b.txt", false), ("ssh/config", false),
        ] {
            assert_eq!((looks_secret(Path::new(p)), looks_secret(&joined(p))), (secret, secret), "{p}");
        }
        assert!(secret_folder(&lower(Path::new("a/.config/k5c"))) && secret_folder(&lower(&joined("a/.config/k5c"))));
        for p in ["../x", "a/../../x", "/x"] {
            assert!(Plan::within(Path::new(p)).is_err(), "{p}");
        }
        assert!(Plan::within(&joined("../x")).is_err() && Plan::within(&joined("a/b")).is_ok());

        // The same file on disk, and the same line of .k5cignore.
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a").join("b")).unwrap();
        fs::write(d.path().join("a").join("b").join("c"), b"c").unwrap();
        let root = d.path().canonicalize().unwrap();
        let real = root.join("a").join("b").join("c").canonicalize().unwrap();
        assert_eq!((root.join("a/b/c"), root.join(joined("a/b/c"))), (real.clone(), real));
        let mut rules = ignore::gitignore::GitignoreBuilder::new(d.path());
        rules.add_line(None, "/a/b/c").unwrap();
        let rules = rules.build().unwrap();
        assert!(rules.matched(Path::new("a/b/c"), false).is_ignore() && rules.matched(joined("a/b/c"), false).is_ignore());

        // One entry, however it came; and the same archive, for short names,
        // long ones and a link's target.
        let long = format!("{}/{}", "d".repeat(90), "f".repeat(90));
        let tar = |way: &dyn Fn(&str) -> PathBuf| {
            let mut entries = BTreeMap::from([(way("a/b/c"), Kind::File { size: 1, exec: false }), (way(&long), Kind::Dir), (way("a/l"), Kind::Link(way("../b/c")))]);
            for p in ["a/b/c", "a/l"] {
                assert!(entries.contains_key(Path::new(p)) && entries.contains_key(&joined(p)), "{p}");
            }
            assert!(entries.insert(joined("a/b/c"), Kind::File { size: 1, exec: false }).is_some());
            assert!(entries.keys().any(|k| k.starts_with(joined("a/b"))) && entries.keys().any(|k| k.starts_with("a/b")));
            let p = Plan { root: d.path().into(), entries, cwd: String::new(), len: 0, notes: vec![], left_out: vec![], own: Own::default(), real_root: root.clone() };
            let mut v = Vec::new();
            p.tar(&mut v).unwrap();
            v
        };
        let v = tar(&|p| PathBuf::from(p));
        assert!(v == tar(&joined), "the archive depends on the separator");
        assert!(!v.contains(&b'\\'), "a name in the archive has a separator of the system's");
    }

    #[test]
    fn cwd_stays_inside() {
        assert_eq!(below("./a//b/").unwrap(), Path::new("a/b"));
        assert_eq!(below("").unwrap(), Path::new(""));
        for bad in ["/a", "..", "a/../b", "a/.."] {
            assert!(below(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_length_said_is_the_length_sent_and_a_file_that_shrinks_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let long = "n".repeat(120);
        fs::create_dir(d.path().join(&long)).unwrap();
        fs::write(d.path().join(&long).join(&long), vec![7u8; 1000]).unwrap();
        fs::write(d.path().join("b"), b"").unwrap();
        // Each size about a block's edge, and a link with a long target.
        for n in [1, 511, 512, 513, 1023, 1025] {
            fs::write(d.path().join(format!("s{n}")), vec![3u8; n]).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink("t".repeat(150), d.path().join("link")).unwrap();
        let p = plan(d.path(), None, &Options::default(), Own::default()).unwrap();
        let mut v = Vec::new();
        p.tar(&mut v).unwrap();
        assert_eq!(v.len() as u64, p.len);
        let mut again = Vec::new();
        plan(d.path(), None, &Options::default(), Own::default()).unwrap().tar(&mut again).unwrap();
        assert!(v == again, "the same folder gives the same tar");
        // One that grew is cut where the header says.
        fs::write(d.path().join(&long).join(&long), vec![7u8; 5000]).unwrap();
        let mut grown = Vec::new();
        p.tar(&mut grown).unwrap();
        assert!(v == grown);
        fs::write(d.path().join(&long).join(&long), vec![7u8; 999]).unwrap();
        let mut short = Vec::new();
        let e = p.tar(&mut short).unwrap_err();
        assert!(e.to_string().contains("shorter"), "{e}");
        assert!((short.len() as u64) < p.len, "what went out can't pass for whole");
    }

    #[test]
    fn a_tar_that_cant_be_made_isnt_one_too_big() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"a").unwrap();
        let mut p = plan(d.path(), None, &Options::default(), Own::default()).unwrap();
        p.entries.insert("../x".into(), Kind::Dir);
        assert!(p.fits().unwrap_err().to_string().contains(".."));
    }

    /// A file of `size` with nothing in it, that takes no disk. NTFS keeps
    /// room for all of a file unless it's marked sparse first.
    fn hole(p: &Path, size: u64) {
        let f = fs::File::create(p).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::{Ioctl::FSCTL_SET_SPARSE, IO::DeviceIoControl};
            let (none, mut n) = (std::ptr::null_mut(), 0);
            // SAFETY: an open file's handle, no buffers, and a place for the
            // count that outlives the call.
            let ok = unsafe { DeviceIoControl(f.as_raw_handle(), FSCTL_SET_SPARSE, none, 0, none, 0, &mut n, std::ptr::null_mut()) };
            assert!(ok != 0, "mark it sparse: {}", io::Error::last_os_error());
        }
        f.set_len(size).unwrap();
    }

    #[test]
    fn a_huge_or_sparse_file_is_refused_without_being_read() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"a").unwrap();
        // None of it may be read either.
        hole(&d.path().join("disk.img"), 1 << 40);
        let dir = d.path().to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(plan(&dir, None, &Options::default(), Own::default()).err()));
        let e = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("plan still counting after 5 s").expect("refused");
        assert!(e.contains("this push is 1099.5 GB") && e.contains("at most 2.1 GB"), "{e}");
        // Sizes that don't fit a u64 together aren't wrapped round to small.
        let mut p = Plan { root: d.path().into(), entries: BTreeMap::new(), cwd: String::new(), len: 0, notes: vec![], left_out: vec![], own: Own::default(), real_root: d.path().into() };
        for n in ["x", "y"] {
            p.entries.insert(n.into(), Kind::File { size: (1 << 63) + 512, exec: false });
        }
        assert_eq!(p.fits().unwrap(), Some(u64::MAX));
        let mut p = Plan { entries: BTreeMap::from([("z".into(), Kind::File { size: SOURCE_MAX, exec: false })]), ..p };
        assert_eq!(p.fits().unwrap(), Some(SOURCE_MAX + 1024 + 512), "at most 2 GiB for the whole tar, headers too");
    }
}
