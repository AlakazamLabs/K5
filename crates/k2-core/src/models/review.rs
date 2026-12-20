//! What a person's yes to a model means: which program it really runs, and
//! when that takes the Owner instead of an Admin ([`owners`]).
//!
//! A tool someone installed is approved as a command: it updates itself, so
//! its bytes are nobody's promise. A small script, or a program inside an
//! agent's own folder, is different: whoever can write the file decides
//! what runs. Those are read by the Owner, and only the file they read
//! starts ([`Profile::sha256`]).

use std::path::{Path, PathBuf};

use super::profile::Profile;

/// The longest script a card shows.
pub const MAX_SCRIPT: u64 = 16 * 1024;

/// The program a model would run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Where it is, links followed.
    pub path: PathBuf,
    /// Its text, when it is a small script of somebody's own.
    pub script: Option<String>,
    /// It is in an agent's folder, or anybody can write there.
    pub loose: bool,
}

impl Program {
    /// Only the very file that was allowed may start.
    pub fn pinned(&self) -> bool {
        self.script.is_some() || self.loose
    }
}

/// Where installers put tools, below the user's home or not. A path counts
/// only by its start: a folder of the same name anywhere else is anybody's.
fn installer_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        "/opt/homebrew", "/usr/local/Cellar", "/usr/local/Caskroom", "/usr/local/lib/node_modules", "/home/linuxbrew/.linuxbrew", "/nix/store", "/snap",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = crate::paths::home_dir() {
        for d in [
            ".npm-global", ".local/lib/node_modules", ".nvm/versions", ".volta", ".bun", ".local/share/pnpm", "Library/pnpm", ".cargo/bin", ".local/share/uv",
            ".local/share/pipx", ".local/pipx", ".local/share/mise", ".asdf/installs", ".pyenv/versions", ".rbenv/versions", ".deno/bin",
        ] {
            roots.push(home.join(d));
        }
    }
    // A test's stand-in programs, in the shim folders a test names: the
    // `node_modules` one, as npm installs them.
    for dir in std::env::var_os(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV).iter().flat_map(std::env::split_paths) {
        let mut at = PathBuf::new();
        for c in dir.components() {
            at.push(c);
            if c.as_os_str() == "node_modules" {
                roots.push(at.clone());
                break;
            }
        }
    }
    roots.iter().map(|r| dunce::canonicalize(r).unwrap_or_else(|_| r.clone())).collect()
}

/// Somebody but the system can change this file, or a folder above it, so
/// whoever that is decides what it holds: the server user (unless it is
/// root), another user, or anybody.
#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no arguments and can't fail.
    let me = unsafe { libc::geteuid() };
    let changeable = |p: &Path| {
        if me != 0 {
            // SAFETY: a NUL-terminated path; access only reads it.
            return std::ffi::CString::new(p.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0);
        }
        std::fs::metadata(p).is_ok_and(|m| m.uid() != 0 || (m.mode() & 0o002 != 0 && m.mode() & 0o1000 == 0))
    };
    path.ancestors().any(|p| !p.as_os_str().is_empty() && changeable(p))
}

/// Windows: only the folders named as anybody's count.
#[cfg(not(unix))]
fn writable(_: &Path) -> bool {
    false
}

/// Look at the program at `found`. `workspaces`: every agent's folder.
pub fn program(found: &Path, workspaces: &[PathBuf]) -> Result<Program, String> {
    let mut open = workspaces.to_vec();
    open.push(std::env::temp_dir());
    if cfg!(unix) {
        open.extend(["/tmp", "/var/tmp", "/dev/shm"].map(PathBuf::from));
    }
    program_in(found, &open, &installer_roots())
}

/// [`program`] with the folders an agent can write to, and installers'.
///
/// What runs is the file at the end of every link: that path is what a
/// model keeps ([`Program::path`]), so a link swapped later changes
/// nothing. Each link on the way is looked at too: a name that runs text
/// is refused, and a link in a folder agents write to makes the program
/// theirs (the Owner reads it, and it is pinned). The file is an installed
/// tool when an installer put it there, or nobody but the system can
/// change it; anything else is somebody's own, read by the Owner and
/// pinned.
fn program_in(found: &Path, open: &[PathBuf], installed: &[PathBuf]) -> Result<Program, String> {
    let path = dunce::canonicalize(found).map_err(|e| format!("{}: {e}", found.display()))?;
    let canon = |roots: &[PathBuf]| roots.iter().map(|d| dunce::canonicalize(d).unwrap_or_else(|_| d.clone())).collect::<Vec<_>>();
    let (open, installed) = (canon(open), canon(installed));
    // A link by where it stands: its folder's real path, and its own name.
    let standing = |p: &Path| match (p.parent().and_then(|d| dunce::canonicalize(d).ok()), p.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => p.to_path_buf(),
    };
    let (mut hop, mut by_open) = (found.to_path_buf(), false);
    for _ in 0..40 {
        if let Some(why) = name_runs_text(&hop) {
            return Err(why);
        }
        by_open |= open.iter().any(|d| standing(&hop).starts_with(d));
        match std::fs::read_link(&hop) {
            Ok(next) => hop = hop.parent().map_or(next.clone(), |d| d.join(&next)),
            Err(_) => break,
        }
    }
    if let Some(why) = name_runs_text(&path) {
        return Err(why);
    }
    let inside = |roots: &[PathBuf]| roots.iter().any(|dir| path.starts_with(dir));
    let loose = by_open || inside(&open) || (writable(&path) && !inside(&installed));
    if !loose {
        not_a_bare_script(&path)?;
        return Ok(Program { path, script: None, loose: false });
    }
    let script = read_script(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if script.is_none() {
        not_a_bare_script(&path)?;
    }
    Ok(Program { path, script, loose })
}

/// A file that is neither a program a system loads nor a script with its
/// `#!` line: a shell would run it as a script nobody was shown.
fn not_a_bare_script(path: &Path) -> Result<(), String> {
    if !cfg!(unix) {
        return Ok(());
    }
    use std::io::Read;
    let mut head = [0u8; 4];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).map_err(|e| format!("{}: {e}", path.display()))?;
    let head = &head[..n];
    let known = [&b"#!"[..], b"\x7fELF", b"MZ", b"\xfe\xed\xfa\xce", b"\xfe\xed\xfa\xcf", b"\xce\xfa\xed\xfe", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe"];
    if known.iter().any(|m| head.starts_with(m)) {
        return Ok(());
    }
    Err(format!("{} is neither a program nor a script with a first line like #!/bin/sh, so a shell would run it as a script nobody was shown. Give it its #! line", path.display()))
}

/// The text of a script (`#!`), up to [`MAX_SCRIPT`].
fn read_script(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut head = Vec::new();
    file.take(MAX_SCRIPT + 1).read_to_end(&mut head).map_err(|e| e.to_string())?;
    if !head.starts_with(b"#!") {
        return Ok(None);
    }
    if head.len() as u64 > MAX_SCRIPT {
        return Err(format!("this script is longer than {} KB, more than a person can read on a card: install it like any tool, or make it shorter", MAX_SCRIPT / 1024));
    }
    let text = String::from_utf8(head).map_err(|_| "this script isn't plain text".to_string())?;
    if let Some(c) = text.chars().find(|c| !c.is_ascii() || (c.is_control() && !matches!(c, '\n' | '\t'))) {
        return Err(format!("this script holds {c:?}: a script a person reads is plain ASCII, so nothing in it can hide"));
    }
    Ok(Some(text))
}

/// Programs that run whatever text or command they are handed.
const RUNS_TEXT: &[&str] = &[
    "sh", "bash", "zsh", "dash", "fish", "ksh", "mksh", "csh", "tcsh", "ash", "busybox", "nu", "xonsh", "elvish", "pwsh", "powershell", "cmd", "node", "nodejs", "deno",
    "bun", "bunx", "npx", "tsx", "ts-node", "uv", "uvx", "pipx", "ruby", "irb", "perl", "php", "lua", "luajit", "tclsh", "wish", "expect", "awk", "gawk", "mawk", "nawk",
    "python", "pypy", "ipython", "go", "swift", "rscript", "r", "julia", "osascript", "env", "xargs", "sudo", "doas", "su", "nohup", "script", "timeout", "nice", "ionice",
    "stdbuf", "setsid", "taskset", "chroot", "unshare", "nsenter", "flock", "watch", "strace", "ltrace", "time", "unbuffer", "caffeinate", "systemd-run", "xvfb-run",
];

/// The name of `path` is a program that runs what it is handed: its name,
/// or the same with a version after it (`node20`, `ruby3.2`, `python3.12`).
fn name_runs_text(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let name = name.trim_end_matches(".exe");
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-' || c == '_');
    let runs = |n: &str| !n.is_empty() && RUNS_TEXT.contains(&n);
    (runs(name) || runs(bare)).then(|| {
        format!(
            "{name} runs whatever it is handed, so a person couldn't see what they allow. Name the program itself: for a script, make it executable with a first line like #!/usr/bin/env {bare}, and use program=/full/path/to/it. Variables go in env.NAME=value"
        )
    })
}

/// A shell or an interpreter as the program, under any of the names it is
/// looked up by, hides what really runs.
pub fn hides_what_runs(p: &Profile) -> Option<String> {
    p.find.iter().find_map(|f| name_runs_text(Path::new(f)))
}

/// Why this takes the Owner, on a computer. Empty: an Admin may say yes.
/// `others`: the settings folders of the server's other models.
pub fn owners(p: &Profile, program: &Program, others: &[(String, String)]) -> Vec<String> {
    let mut why = Vec::new();
    if program.script.is_some() {
        why.push("its program is a script, which the owner reads first".to_string());
    } else if program.loose {
        why.push("its program is in a folder agents can write to".to_string());
    }
    for folder in &p.reads {
        if let Some((model, _)) = others.iter().find(|(id, f)| id != &p.id && f == folder) {
            why.push(format!("it reads {folder}, which is {model}'s"));
        }
    }
    why
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
