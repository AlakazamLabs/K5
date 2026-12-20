//! What a person's yes to a model means: which program it really runs, and
//! when that takes the Owner instead of an Admin ([`owners`]).
//!
//! A tool someone installed is approved as a command: it updates itself, so
//! its bytes are nobody's promise. A small script, or a program inside an
//! agent's own folder, is different: whoever can write the file decides
//! what runs. Those are read by the Owner, and only the file they read
//! starts ([`Profile::sha256`]).

use std::path::{Component, Path, PathBuf};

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

/// Folders tools are installed in by an installer, below a home or not.
const INSTALLED: &[&str] = &[
    "node_modules", "site-packages", "dist-packages", "pipx", "uv", "Cellar", "Caskroom", "homebrew", "linuxbrew", "mise", "asdf", ".nvm", ".volta", ".bun", ".cargo",
    ".pyenv", ".rbenv", "nix", "snap",
];

fn installed(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::Normal(n) if INSTALLED.iter().any(|i| n == *i)))
}

/// Not the server user's file to change.
#[cfg(unix)]
fn systems(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no arguments and can't fail.
    let me = unsafe { libc::geteuid() };
    me != 0 && std::fs::metadata(path).is_ok_and(|m| m.uid() == 0)
}

#[cfg(not(unix))]
fn systems(_: &Path) -> bool {
    false
}

/// Look at the program at `found`. `workspaces`: every agent's folder.
pub fn program(found: &Path, workspaces: &[PathBuf]) -> Result<Program, String> {
    let mut open = workspaces.to_vec();
    open.push(std::env::temp_dir());
    if cfg!(unix) {
        open.extend(["/tmp", "/var/tmp", "/dev/shm"].map(PathBuf::from));
    }
    program_in(found, &open)
}

/// [`program`] with the folders an agent can write to.
fn program_in(found: &Path, open: &[PathBuf]) -> Result<Program, String> {
    let path = dunce::canonicalize(found).map_err(|e| format!("{}: {e}", found.display()))?;
    let loose = open.iter().any(|dir| path.starts_with(dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())));
    if systems(&path) || (installed(&path) && !loose) {
        return Ok(Program { path, script: None, loose: false });
    }
    let script = read_script(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Program { path, script, loose })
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

/// Programs that run whatever text they are handed.
const RUNS_TEXT: &[&str] = &[
    "sh", "bash", "zsh", "dash", "fish", "ksh", "csh", "tcsh", "pwsh", "powershell", "cmd", "node", "deno", "bun", "ruby", "perl", "php", "lua", "osascript", "env", "xargs",
    "sudo", "nohup", "script",
];

/// A shell or an interpreter as the program hides what really runs.
pub fn hides_what_runs(p: &Profile) -> Option<String> {
    let name = Path::new(&p.find[0]).file_name()?.to_str()?.to_ascii_lowercase();
    let name = name.trim_end_matches(".exe");
    let python = name.strip_prefix("python").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'));
    (python || RUNS_TEXT.contains(&name)).then(|| {
        format!(
            "{name} runs whatever it is handed, so a person couldn't see what they allow. Name the program itself: for a script, make it executable with a first line like #!/usr/bin/env {name}, and use program=/full/path/to/it. Variables go in env.NAME=value"
        )
    })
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
