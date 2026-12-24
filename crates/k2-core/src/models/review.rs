//! What a person's yes to a model means: which program it really runs, and
//! when that takes the Owner instead of an Admin ([`owners`]).
//!
//! The rule, by where the program's file is and who can change it:
//!
//! (a) **Installed**: the file, and every link on the way to it, stand in
//!     folders only the system (root) can change, all the way up, outside
//!     any home folder. Its bytes are its installer's promise: an Admin may
//!     allow it, and it isn't pinned.
//! (b) **Anybody else's**: anything else (a file or a link the server's user
//!     or anybody can change, under a home folder, or in an agent's folder)
//!     is the Owner's to allow, at a computer; the card shows the real path,
//!     and the file is pinned by its SHA-256 ([`Profile::sha256`]).
//!     - Alone (a script a person reads, or one program file): what starts
//!       is the daemon's private copy of the very bytes checked.
//!     - Inside a package (`node_modules`, Homebrew's `Cellar`,
//!       `site-packages`…), outside an agent's folder: it needs the files
//!       beside it, so it starts where it is, checked against its pin at
//!       every start; the card says those files can be changed by the
//!       server's user and by agents that aren't fenced.
//! (c) **Launchers**: a program that runs another one from its words (a
//!     shell, an interpreter, `env`, `find`, `npm`, `ssh`…) is refused, under
//!     any of its names and at any link on the way: what really runs would
//!     be nobody's to see.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use super::profile::Profile;

/// The longest script a card shows.
pub const MAX_SCRIPT: u64 = 16 * 1024;

/// The most links followed on the way to a file.
const MAX_LINKS: usize = 40;

/// The program a model would run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Where it is, links followed.
    pub path: PathBuf,
    /// Its text, when it is a small script of somebody's own.
    pub script: Option<String>,
    /// Not installed (rule (b)): the Owner allows it, and it is pinned.
    pub loose: bool,
    /// The SHA-256 of the bytes read, the one read everything here is from.
    pub sha256: String,
    /// The package it stands in, when it needs the files beside it (rule
    /// (b), in a package): it starts where it is.
    pub package: Option<PathBuf>,
    /// Every link followed on the way, where each stands.
    pub links: Vec<PathBuf>,
}

impl Program {
    /// Only the very file that was allowed may start.
    pub fn pinned(&self) -> bool {
        self.loose
    }
}

/// A path followed link by link, with `.` and `..` read as they come: where
/// it leads, the links on the way, and whether all of it is there. A part
/// that isn't there is taken as written, so a path leads to the same place
/// whether its file exists or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub real: PathBuf,
    pub links: Vec<PathBuf>,
    pub exists: bool,
}

enum Part {
    Root(PathBuf),
    Up,
    Name(OsString),
}

fn parts(p: &Path) -> Vec<Part> {
    let mut out = Vec::new();
    let mut root = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(x) => root.push(x.as_os_str()),
            Component::RootDir => {
                root.push(Component::RootDir.as_os_str());
                out.push(Part::Root(std::mem::take(&mut root)));
            }
            Component::CurDir => {}
            Component::ParentDir => out.push(Part::Up),
            Component::Normal(n) => out.push(Part::Name(n.to_os_string())),
        }
    }
    if !root.as_os_str().is_empty() {
        out.insert(0, Part::Root(root));
    }
    out
}

/// [`Resolved`] for `path` (made absolute against the current folder).
pub fn resolve(path: &Path) -> Resolved {
    let start = if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut todo: Vec<Part> = parts(&start);
    todo.reverse();
    let (mut real, mut links, mut exists) = (PathBuf::new(), Vec::new(), true);
    while let Some(part) = todo.pop() {
        let name = match part {
            Part::Root(r) => {
                real = r;
                continue;
            }
            Part::Up => {
                real.pop();
                continue;
            }
            Part::Name(n) => n,
        };
        let next = real.join(&name);
        if !exists {
            real = next;
            continue;
        }
        match std::fs::symlink_metadata(&next) {
            Ok(m) if m.file_type().is_symlink() && links.len() < MAX_LINKS => match std::fs::read_link(&next) {
                Ok(target) => {
                    links.push(next);
                    let mut more = parts(&target);
                    more.reverse();
                    todo.extend(more);
                }
                Err(_) => {
                    exists = false;
                    real = next;
                }
            },
            Ok(m) if m.file_type().is_symlink() => {
                exists = false;
                real = next;
            }
            Ok(_) => real = next,
            Err(_) => {
                exists = false;
                real = next;
            }
        }
    }
    Resolved { real, links, exists }
}

/// Changed by nobody but the system: owned by root, not writable by a group
/// or anybody, all the way up, and outside the daemon user's home folder.
#[cfg(unix)]
fn systems(path: &Path, home: Option<&Path>) -> bool {
    use std::os::unix::fs::MetadataExt;
    if stand_in(path) {
        return true;
    }
    if home.is_some_and(|h| path.starts_with(h)) {
        return false;
    }
    path.ancestors().filter(|p| !p.as_os_str().is_empty()).all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0))
}

/// Windows: nothing has a root owner to check, so nothing counts as the
/// system's (but a test's stand-ins): every program is the Owner's, pinned.
#[cfg(not(unix))]
fn systems(path: &Path, _home: Option<&Path>) -> bool {
    stand_in(path)
}

/// A test's stand-in programs, in the `node_modules` of the shim folders a
/// test names (as npm installs them), count as the system's: a test can't
/// make a file root's. A shim folder of its own (not in a `node_modules`)
/// is somebody's own. Only a test sets the name.
fn stand_in(path: &Path) -> bool {
    crate::terminal::agent_spawn_guard::shim_trees().iter().any(|at| at.file_name().is_some_and(|n| n == "node_modules") && path.starts_with(at))
}

/// Folders a package manager keeps a package's files in.
const PACKAGE_DIRS: &[&str] = &["node_modules", "site-packages", "dist-packages", "Cellar", "Caskroom"];

/// The package `path` stands in: the folder below the nearest package
/// manager's folder (with a `@scope/` or a Homebrew version folder).
pub fn package_of(path: &Path) -> Option<PathBuf> {
    let names: Vec<&std::ffi::OsStr> = path.components().map(|c| c.as_os_str()).collect();
    let i = names.iter().rposition(|n| PACKAGE_DIRS.iter().any(|d| n == d))?;
    let deep = if names.get(i + 1).is_some_and(|n| n.to_string_lossy().starts_with('@')) || matches!(names[i].to_str(), Some("Cellar" | "Caskroom")) { 2 } else { 1 };
    // The package folder, never the file itself.
    (i + deep + 1 < names.len()).then(|| names[..=i + deep].iter().collect())
}

/// At a start, the installed program at `path` (a full path) is still one:
/// nobody but the system can change it or a link on the way, and no name on
/// the way runs what it is handed.
pub fn still_installed(path: &Path) -> Result<(), String> {
    let r = resolve(path);
    if !r.exists {
        return Err(format!("{} isn't there any more", path.display()));
    }
    for at in r.links.iter().chain([&r.real]) {
        if let Some(why) = name_runs_text(at) {
            return Err(why);
        }
    }
    let home = crate::paths::home_dir().map(|h| dunce::canonicalize(&h).unwrap_or(h));
    let home = home.as_deref();
    let installed = systems(&r.real, home) && r.links.iter().all(|l| l.parent().is_some_and(|d| systems(d, home)));
    if !installed {
        return Err(format!("{} can now be changed by somebody other than the system, so it isn't the installed program that was allowed", path.display()));
    }
    Ok(())
}

/// Look at the program at `found` (as the PATH found it). `workspaces`:
/// every agent's folder.
pub fn program(found: &Path, workspaces: &[PathBuf]) -> Result<Program, String> {
    let mut open = workspaces.to_vec();
    open.push(std::env::temp_dir());
    if cfg!(unix) {
        open.extend(["/tmp", "/var/tmp", "/dev/shm"].map(PathBuf::from));
    }
    let home = crate::paths::home_dir().map(|h| dunce::canonicalize(&h).unwrap_or(h));
    program_in(found, &open, home.as_deref())
}

/// [`program`] with the folders agents write to, and the home folder.
fn program_in(found: &Path, open: &[PathBuf], home: Option<&Path>) -> Result<Program, String> {
    let r = resolve(found);
    if !r.exists {
        return Err(format!("{}: it isn't there", found.display()));
    }
    for at in r.links.iter().chain([&r.real]) {
        if let Some(why) = name_runs_text(at) {
            return Err(why);
        }
    }
    let open: Vec<PathBuf> = open.iter().map(|d| dunce::canonicalize(d).unwrap_or_else(|_| d.clone())).collect();
    let in_open = |p: &Path| open.iter().any(|d| p.starts_with(d));
    let agents = r.links.iter().chain([&r.real]).any(|p| in_open(p));
    // A link counts by the folder it stands in: that is who can swap it.
    let installed = !agents && systems(&r.real, home) && r.links.iter().all(|l| l.parent().is_some_and(|d| systems(d, home)));
    let (sha256, head) = read_once(&r.real).map_err(|e| format!("{}: {e}", r.real.display()))?;
    let path = r.real;
    if installed {
        not_a_bare_script(&head).map_err(|e| format!("{}{e}", path.display()))?;
        return Ok(Program { path, script: None, loose: false, sha256, package: None, links: r.links });
    }
    let package = if agents { None } else { package_of(&path) };
    let script = if head.starts_with(b"#!") {
        match script_text(&head) {
            Ok(text) => Some(text),
            // A package's own launcher, too long for a card: its path and its
            // hash are what the Owner allows. Anything else that can't be
            // shown plainly is refused, in a package too.
            Err(_) if package.is_some() && head.len() as u64 > MAX_SCRIPT => None,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    } else {
        not_a_bare_script(&head).map_err(|e| format!("{}{e}", path.display()))?;
        None
    };
    Ok(Program { path, script, loose: true, sha256, package, links: r.links })
}

/// The largest program file read, hashed or copied.
pub const MAX_PROGRAM: u64 = 512 * 1024 * 1024;

/// The one way a program's file is opened, for its card, its pin and its
/// start alike: the file itself (a link in its place is refused, not
/// followed), never waiting (a FIFO is no file), a plain file only, at
/// most [`MAX_PROGRAM`]. So the card and the pin read the very same bytes.
pub fn open_plain(path: &Path) -> std::io::Result<std::fs::File> {
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let f = open.open(path)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "it isn't a plain file"));
    }
    if m.len() > MAX_PROGRAM {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("it is larger than {} MB", MAX_PROGRAM / 1024 / 1024)));
    }
    Ok(f)
}

/// Read `f` (opened by [`open_plain`]) to its end, at most [`MAX_PROGRAM`]:
/// its SHA-256, its first `keep` bytes, and every byte into `copy`.
pub fn stream(mut f: std::fs::File, keep: usize, mut copy: Option<&mut std::fs::File>) -> std::io::Result<(String, Vec<u8>)> {
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    let (mut hash, mut head, mut buf, mut total) = (Sha256::new(), Vec::new(), vec![0u8; 64 * 1024], 0u64);
    loop {
        let n = match f.read(&mut buf) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_PROGRAM {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "it grew past the largest program read"));
        }
        hash.update(&buf[..n]);
        let room = keep.saturating_sub(head.len());
        head.extend_from_slice(&buf[..n.min(room)]);
        if let Some(c) = copy.as_deref_mut() {
            c.write_all(&buf[..n])?;
        }
    }
    Ok((hash.finalize().iter().map(|b| format!("{b:02x}")).collect(), head))
}

/// The file's SHA-256 and its first [`MAX_SCRIPT`] + 1 bytes, from one read
/// through [`open_plain`].
fn read_once(path: &Path) -> std::io::Result<(String, Vec<u8>)> {
    stream(open_plain(path)?, MAX_SCRIPT as usize + 1, None)
}

/// The text a card shows of the pinned file `path`: only when the bytes read
/// now are the ones pinned (`sha256`), and a small plain script.
pub fn pinned_text(path: &Path, sha256: &str) -> Option<String> {
    let (have, head) = read_once(path).ok()?;
    (have == sha256 && head.starts_with(b"#!")).then(|| script_text(&head).ok()).flatten()
}

/// A file that is neither a program a system loads nor a script with its
/// `#!` line: a shell would run it as a script nobody was shown. `head`:
/// its first bytes.
fn not_a_bare_script(head: &[u8]) -> Result<(), String> {
    if !cfg!(unix) {
        return Ok(());
    }
    // ELF, and Mach-O: 32 and 64 bit, either byte order, and fat.
    let known: &[&[u8]] = &[
        b"#!", b"\x7fELF", b"\xfe\xed\xfa\xce", b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf", b"\xbe\xba\xfe\xca",
        b"\xbf\xba\xfe\xca",
    ];
    if known.iter().any(|m| head.starts_with(m)) {
        return Ok(());
    }
    Err(" is neither a program nor a script with a first line like #!/bin/sh, so a shell would run it as a script nobody was shown. Give it its #! line".into())
}

/// The text of a script (`#!`) a person reads: at most [`MAX_SCRIPT`],
/// plain ASCII.
fn script_text(head: &[u8]) -> Result<String, String> {
    if head.len() as u64 > MAX_SCRIPT {
        return Err(format!("this script is longer than {} KB, more than a person can read on a card: install it like any tool, or make it shorter", MAX_SCRIPT / 1024));
    }
    let text = String::from_utf8(head.to_vec()).map_err(|_| "this script isn't plain text".to_string())?;
    if let Some(c) = text.chars().find(|c| !c.is_ascii() || (c.is_control() && !matches!(c, '\n' | '\t'))) {
        return Err(format!("this script holds {c:?}: a script a person reads is plain ASCII, so nothing in it can hide"));
    }
    Ok(text)
}

/// Programs that run whatever text or command they are handed, on Unix and
/// on Windows.
const RUNS_TEXT: &[&str] = &[
    "sh", "bash", "zsh", "dash", "fish", "ksh", "mksh", "csh", "tcsh", "ash", "busybox", "nu", "xonsh", "elvish", "pwsh", "powershell", "cmd", "node", "nodejs", "deno",
    "bun", "bunx", "npx", "tsx", "ts-node", "uv", "uvx", "pipx", "ruby", "irb", "perl", "php", "lua", "luajit", "tclsh", "wish", "expect", "awk", "gawk", "mawk", "nawk",
    "python", "pypy", "ipython", "go", "swift", "rscript", "r", "julia", "osascript", "env", "xargs", "sudo", "doas", "su", "nohup", "script", "timeout", "nice",
    "ionice", "stdbuf", "setsid", "taskset", "chroot", "unshare", "nsenter", "flock", "watch", "strace", "ltrace", "time", "unbuffer", "caffeinate", "systemd-run",
    "xvfb-run", "find", "arch", "sandbox-exec", "npm", "pnpm", "yarn", "corepack", "cargo", "rustup", "make", "gmake", "cmake", "ninja", "just", "git", "ssh", "scp",
    "sftp", "rsync", "rlwrap", "tmux", "screen", "byobu", "bwrap", "firejail", "parallel", "sed", "gsed", "ed", "ex", "vi", "vim", "nvim", "emacs", "less", "more", "man",
    "mise", "asdf", "nix", "nix-shell", "rbash", "rksh", "rzsh", "pythonw", "php-cgi", "open", "xdg-open", "gio", "docker", "podman", "nerdctl", "kubectl", "lxc",
    "distrobox", "toolbox", "flatpak", "snap", "su-exec", "gosu", "runuser", "setpriv", "capsh", "pkexec", "chrt", "cpulimit", "trickle", "proxychains", "tsocks",
    "torsocks", "dbus-run-session", "dbus-launch", "launchctl", "ssh-agent", "gpg-agent", "valgrind", "gdb", "lldb", "perf", "busctl", "systemctl", "service", "at",
    "batch", "crontab", "exec", "command", "builtin", "eval", "source", "watchexec", "entr", "nodemon", "pm2", "forever", "supervisord", "foreman", "honcho", "overmind",
    "direnv", "dotenv", "op", "aws-vault", "sops", "infisical", "doppler", "chamber", "conda", "mamba", "micromamba", "poetry", "pipenv", "pdm", "hatch", "rye", "tox",
    "nox", "bundle", "bundler", "rake", "gem", "rbenv", "pyenv", "nodenv", "volta", "fnm", "nvm", "n", "zig", "dotnet", "java", "javac", "kotlin", "scala", "groovy",
    "clojure", "lein", "mvn", "gradle", "sbt", "erl", "elixir", "iex", "mix", "racket", "guile", "sbcl", "clisp", "ocaml", "ghci", "runghc", "stack", "cabal", "dart",
    "flutter", "tar", "zip", "unzip", "sqlite3", "split", "sort", "m4", "dc", "bc", "xcrun", "pip", "pip3", "socat", "ncat", "nc", "netcat", "psql", "mysql", "gh", "hg",
    "svn", "fzf", "nano", "emacsclient", "toybox", "pdksh", "oksh", "yash", "osh", "ysh", "runhaskell", "jshell", "kotlinc", "ant", "bazel", "meson", "scons", "composer",
    "mono", "csi", "fsi", "octave", "gnuplot", "wscript", "cscript", "mshta", "rundll32", "regsvr32", "msiexec", "start", "wsl", "forfiles", "msbuild", "installutil",
    "regasm", "regsvcs", "cmstp", "certutil", "bitsadmin", "schtasks", "wmic", "hh", "conhost", "explorer", "runas",
];

/// The name of `path` is a program that runs what it is handed: its name,
/// or the same with a version after it (`node20`, `ruby3.2`, `python3.12`).
fn name_runs_text(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    // Windows runs these by their names without the ending too.
    let name = [".exe", ".cmd", ".bat", ".com", ".ps1"].iter().fold(name.as_str(), |n, e| n.strip_suffix(e).unwrap_or(n));
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '_');
    let runs = |n: &str| !n.is_empty() && RUNS_TEXT.contains(&n);
    (runs(name) || runs(bare)).then(|| {
        format!(
            "{name} runs whatever it is handed, so a person couldn't see what they allow. Name the program itself: for a script, make it executable with a first line like #!/usr/bin/env {bare}, and use program=/full/path/to/it. Variables go in env.NAME=value"
        )
    })
}

/// `program` runs whatever command it is handed (`env`, `npx`, a shell).
pub fn runs_what_it_is_handed(program: &str) -> bool {
    name_runs_text(Path::new(program.trim())).is_some()
}

/// A shell or an interpreter as the program, under any of the names it is
/// looked up by, hides what really runs.
pub fn hides_what_runs(p: &Profile) -> Option<String> {
    p.find.iter().find_map(|f| name_runs_text(Path::new(f)))
}

/// Why this takes the Owner, on a computer. Empty: an Admin may say yes.
/// `others`: the settings folders of the server's other models. Any
/// settings folder of its own takes the Owner: a fenced session of it reads
/// them (`session_preset::owner_approved_reads` in the daemon).
pub fn owners(p: &Profile, program: &Program, others: &[(String, String)]) -> Vec<String> {
    let mut why = Vec::new();
    if program.script.is_some() {
        why.push("its program is a script, which the owner reads first".to_string());
    } else if program.package.is_some() {
        why.push("its program can be changed by somebody other than the system".to_string());
    } else if program.loose {
        why.push("its program is in a folder somebody other than the system can change".to_string());
    }
    for folder in &p.reads {
        if let Some((model, _)) = others.iter().find(|(id, f)| id != &p.id && f == folder) {
            why.push(format!("it reads {folder}, which is {model}'s"));
        }
    }
    // A fenced agent on it reads these folders, so they are the
    // Owner's to open.
    if !p.reads.is_empty() {
        why.push(format!("agents on it whose folder fence is on can read {}", p.reads.join(", ")));
    }
    why
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
