//! The permissions of the AI tools' own settings files.
//!
//! K2 writes them at the mode they have, and a new one for its owner only
//! ([`crate::fs_atomic::atomic_write_as_it_was`]). [`check_once`] looks at the
//! files that are there, once per K2 home, whatever comes of it, so a mode
//! somebody sets later always stays. It makes these 0600:
//!
//! - a file whose copy of K2's, beside it, is 0600;
//! - Claude Code's `.claude.json` (the home's, or its `CLAUDE_CONFIG_DIR`'s)
//!   with a copy of K2's beside it, at a mode [`is_a_umasks`] names, and with
//!   it that copy and Claude's own: Claude itself makes this file 0600
//!   whatever the umask (2.1.200 to 2.1.353).
//!
//! Every other file is left alone: its mode may be a choice. Nothing but the
//! mode is changed.

use std::path::{Path, PathBuf};

use super::skip_unisolated_home;
#[cfg(unix)]
use super::{bak_path, env_store_file, env_stores};

/// Made when it has run.
pub fn marker_path() -> PathBuf {
    crate::paths::k2_home().join("settings-file-modes-v1.done")
}

/// The one-time check. How many files it changed; `None`: this home has had it.
pub fn check_once(home: &Path) -> std::io::Result<Option<usize>> {
    let marker = marker_path();
    if marker.exists() || skip_unisolated_home(home) {
        return Ok(None);
    }
    // The marker first: without it nothing is touched, and with it never again.
    crate::fs_atomic::atomic_write_private(&marker, crate::log_timestamp().as_bytes())?;
    Ok(Some(check(home)))
}

#[cfg(unix)]
fn check(home: &Path) -> usize {
    let mut files = vec![
        home.join(".claude.json"),
        home.join(".codex/config.toml"),
        home.join(".gemini/trustedFolders.json"),
        home.join(".grok/trusted_folders.toml"),
        home.join(".claude/settings.json"),
        home.join(".gemini/settings.json"),
        home.join(".cursor/hooks.json"),
    ];
    files.extend(env_stores(home).into_iter().map(|(store, dir)| env_store_file(store, &dir)));
    let mut n = 0;
    let mut narrow = |p: &Path| match make_private(p) {
        Ok(did) => {
            n += usize::from(did);
            did
        }
        // A network home, a file marked immutable: it stays as it is.
        Err(e) => {
            log_debug!("[folder-trust] {} keeps its permissions: {e}", p.display());
            false
        }
    };
    for f in files {
        let private_copy = std::iter::once(bak_path(&f)).chain(beside(&f, ".hooks-backup-")).any(|copy| is_private(&copy));
        let claudes = f.file_name().is_some_and(|n| n == ".claude.json") && is_file(&bak_path(&f)) && is_a_umasks(&f);
        if claudes {
            narrow(&bak_path(&f));
        }
        if !(private_copy || claudes) || !narrow(&f) || f.file_name().is_none_or(|n| n != ".claude.json") {
            continue;
        }
        // Claude keeps copies of its own, at the mode of its file.
        let backups = if f.parent() == Some(home) { home.join(".claude/backups") } else { f.with_file_name("backups") };
        for copy in beside(&backups.join(".claude.json"), ".backup.") {
            narrow(&copy);
        }
    }
    n
}

#[cfg(not(unix))]
fn check(_home: &Path) -> usize {
    0
}

/// The files beside `f` named as it is, then `mark`, then digits (and `-`).
#[cfg(unix)]
fn beside(f: &Path, mark: &str) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (f.parent(), f.file_name().and_then(|n| n.to_str())) else { return Vec::new() };
    let stem = format!("{name}{mark}");
    let ours = |n: &str| n.strip_prefix(&stem).is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.flatten().filter(|e| e.file_name().to_str().is_some_and(ours)).map(|e| e.path()).collect()
}

/// The mode of a regular file of this user's (never a link).
#[cfg(unix)]
fn mode_of_ours(p: &Path) -> Option<u32> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // SAFETY: no arguments, can't fail.
    let me = unsafe { libc::geteuid() };
    let m = std::fs::symlink_metadata(p).ok()?;
    (m.is_file() && m.uid() == me).then(|| m.permissions().mode() & 0o7777)
}

#[cfg(unix)]
fn is_file(p: &Path) -> bool {
    mode_of_ours(p).is_some()
}

/// Only its owner can read it.
#[cfg(unix)]
fn is_private(p: &Path) -> bool {
    mode_of_ours(p) == Some(0o600)
}

/// 0600 and reading for the group or for everybody, or what a new file gets
/// at the umask 0002 (0664: the usual one for a person's login on Ubuntu).
#[cfg(unix)]
fn is_a_umasks(p: &Path) -> bool {
    mode_of_ours(p).is_some_and(|m| m == 0o664 || (m & !0o044 == 0o600 && m != 0o600))
}

/// 0600 for a regular file of this user's that others may read or write;
/// true when it was changed. Never through a link, and never for a pipe.
#[cfg(unix)]
fn make_private(p: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    if mode_of_ours(p).is_none_or(|m| m & 0o077 == 0) {
        return Ok(false);
    }
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(p)?;
    let m = f.metadata()?;
    // SAFETY: no arguments, can't fail.
    if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.permissions().mode() & 0o077 == 0 {
        return Ok(false);
    }
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(true)
}

#[cfg(all(test, unix))]
#[path = "file_modes_tests.rs"]
mod tests;
