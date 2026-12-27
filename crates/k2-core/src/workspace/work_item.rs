//! Work item types + safe filesystem readers shared across the
//! scheduler, skill composer, and daemon/Tauri HTTP handlers.
//!
//! A `WorkItem` is the parsed markdown file shape used throughout the
//! agent system — inbox/active/done folders all contain `.md` files
//! with YAML frontmatter (title, priority, type, source, etc.) and a
//! short body preview.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::workspace::agent_identity::parse_frontmatter;

/// Maximum file size for reading work items and agent profiles (1 MiB).
/// Prevents memory exhaustion from malicious or corrupted files.
pub const MAX_FILE_SIZE: u64 = 1_048_576;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkItem {
    pub filename: String,
    pub title: String,
    pub priority: String,
    pub assigned_by: String,
    pub created: String,
    pub item_type: String,
    pub folder: String,
    pub body_preview: String,
    /// Work source: "feature", "issue", "crash", "security", "audit", "manual"
    pub source: String,
}

/// Parse raw markdown content into a [`WorkItem`]. Pure — no I/O, no
/// Tauri deps, directly unit-testable.
pub fn parse_work_item_content(content: &str, filename: &str, folder: &str) -> WorkItem {
    let fm = parse_frontmatter(content);

    // Extract body preview (first ~120 chars after frontmatter).
    let body_preview = if content.starts_with("---") {
        if let Some(end) = content[3..].find("---") {
            let body = content[3 + end + 3..].trim();
            let preview: String = body.chars().take(120).collect();
            if body.len() > 120 {
                format!("{}...", preview.trim())
            } else {
                preview.trim().to_string()
            }
        } else {
            String::new()
        }
    } else {
        let preview: String = content.chars().take(120).collect();
        if content.len() > 120 {
            format!("{}...", preview.trim())
        } else {
            preview.trim().to_string()
        }
    };

    WorkItem {
        filename: filename.to_string(),
        title: fm.get("title").cloned().unwrap_or_default(),
        priority: fm.get("priority").cloned().unwrap_or("normal".to_string()),
        assigned_by: fm.get("assigned_by").cloned().unwrap_or("unknown".to_string()),
        created: fm.get("created").cloned().unwrap_or_default(),
        item_type: fm.get("type").cloned().unwrap_or("task".to_string()),
        folder: folder.to_string(),
        body_preview,
        source: fm.get("source").cloned().unwrap_or("manual".to_string()),
    }
}

/// Read a `.md` file from disk + parse into a [`WorkItem`]. `None` if
/// the file can't be read within [`MAX_FILE_SIZE`] or has no filename.
pub fn read_work_item(path: &Path, folder: &str) -> Option<WorkItem> {
    let content = safe_read_to_string(path).ok()?;
    let filename = path.file_name()?.to_string_lossy().to_string();
    Some(parse_work_item_content(&content, &filename, folder))
}

/// Read a file with size-limit check to prevent OOM from large or
/// malicious files. Returns a `String` error describing the failure —
/// suitable for bubbling back through `#[tauri::command]` handlers.
///
/// A file in a workspace's `.k2` folder is read by the rule for the
/// workspace's own files ([`super::own_file`]).
pub fn safe_read_to_string(path: &Path) -> Result<String, String> {
    if let Some(why) = in_bare_k2_home(path) {
        return Err(why);
    }
    if path.components().any(|c| crate::paths::is_workspace_dot_dir(&c.as_os_str().to_string_lossy())) {
        return match super::own_file::in_dot_dir(path, MAX_FILE_SIZE) {
            Ok(text) => text.ok_or_else(|| format!("Cannot read {}: there is no such file", path.display())),
            Err(r) => {
                super::own_file::told_by_path(path, &r);
                Err(r.to_string())
            }
        };
    }
    let metadata =
        fs::metadata(path).map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
    if metadata.len() > MAX_FILE_SIZE {
        return Err(format!(
            "File too large ({} bytes, max {}): {}",
            metadata.len(),
            MAX_FILE_SIZE,
            path.display()
        ));
    }
    fs::read_to_string(path).map_err(|e| format!("Failed to read {}: {}", path.display(), e))
}

/// The text of a file handed in to be delivered, at most
/// [`MAX_FILE_SIZE`] (see [`open_delivered`]).
pub fn read_delivered(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let f = open_delivered(path)?;
    let mut bytes = Vec::new();
    f.take(MAX_FILE_SIZE + 1).read_to_end(&mut bytes).map_err(|e| format!("Failed to read {}: {}", path.display(), e))?;
    if bytes.len() as u64 > MAX_FILE_SIZE {
        return Err(format!("File too large (max {} bytes): {}", MAX_FILE_SIZE, path.display()));
    }
    String::from_utf8(bytes).map_err(|_| format!("Failed to read {}: it isn't UTF-8 text", path.display()))
}

/// The most a delivered attachment may be.
pub const DELIVERED_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Copy a file handed in to be delivered (see [`open_delivered`]) to `to`
/// in `workspace`'s own folder: written by [`super::own_file`]'s rule (its
/// folders made there, never through a link, nothing outside the
/// workspace), at most [`DELIVERED_MAX_BYTES`]. The bytes copied.
pub fn copy_delivered(workspace: &Path, path: &Path, to: &Path) -> Result<u64, String> {
    let mut f = open_delivered(path)?;
    super::own_file::write_from(&workspace.to_string_lossy(), to, &mut f, DELIVERED_MAX_BYTES).map_err(|e| format!("copy {}: {e}", path.display()))
}

/// Open a file handed in to be delivered:
/// - in one of the daemon's own staging folders (an agent's file copied out
///   after its fence check, a Postal message): as given, but only with no
///   link anywhere from the daemon's folder down to it, really in that
///   staging folder, opened without following a link;
/// - in a dot folder (a workspace's own, or the daemon's): by the rule for a
///   workspace's own files ([`super::own_file`]), which refuses the daemon's
///   own folder and the credential folders;
/// - anywhere else: as 0.47.6 did (the caller named it), a regular file only.
///
/// Always opened without waiting.
pub fn open_delivered(path: &Path) -> Result<fs::File, String> {
    if let Some(root) = staged_root(path) {
        return open_staged(&root, path);
    }
    if let Some(why) = in_bare_k2_home(path) {
        return Err(why);
    }
    if path.components().any(|c| crate::paths::is_workspace_dot_dir(&c.as_os_str().to_string_lossy())) {
        return match super::own_file::open_in_dot_dir(path) {
            Ok(Some(f)) => Ok(f),
            Ok(None) => Err(format!("Cannot read {}: there is no such file", path.display())),
            Err(r) => Err(r.to_string()),
        };
    }
    open_plain_file(path, false)
}

fn open_plain_file(path: &Path, no_link: bool) -> Result<fs::File, String> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let link = if no_link { libc::O_NOFOLLOW } else { 0 };
        opts.custom_flags(link | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY);
    }
    #[cfg(not(unix))]
    let _ = no_link;
    let f = opts.open(path).map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
    let meta = f.metadata().map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
    if !meta.is_file() {
        return Err(format!("Cannot read {}: it isn't a regular file", path.display()));
    }
    Ok(f)
}

/// The daemon's own folders a delivery is staged in.
fn staging_roots() -> [PathBuf; 2] {
    [crate::paths::k2_home().join("run").join("agent-reads"), crate::postal::files::inbound_root()]
}

/// The staging folder `path` is in by name (absolute, plain names only).
/// In the Postal folder only a message's files (`<id>.files/…`), never the
/// stored envelopes beside them.
fn staged_root(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::CurDir)) {
        return None;
    }
    let [reads, postal] = staging_roots();
    if path.starts_with(&reads) && path != reads.as_path() {
        return Some(reads);
    }
    let rest = path.strip_prefix(&postal).ok()?;
    let mut parts = rest.components();
    let first = parts.next()?.as_os_str().to_string_lossy().into_owned();
    (first.ends_with(".files") && parts.next().is_some()).then_some(postal)
}

/// When the daemon's folder has no dot-folder name (`K2_HOME` set to such a
/// folder), the rule for a workspace's own files doesn't know it by name:
/// a path in it is refused here, under any name that leads there.
fn in_bare_k2_home(path: &Path) -> Option<String> {
    let k2 = crate::paths::k2_home();
    if k2.components().any(|c| crate::paths::names_workspace_dot_dir(&c.as_os_str().to_string_lossy())) {
        return None;
    }
    let real_k2 = fs::canonicalize(&k2).unwrap_or(k2.clone());
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    (path.starts_with(&k2) || real.starts_with(&real_k2))
        .then(|| format!("Cannot read {}: it is in {}'s own folder", path.display(), crate::brand::PRODUCT_NAME))
}

/// A staged file: no link anywhere from the daemon's folder down to it,
/// really in that staging folder, opened without following a link.
fn open_staged(root: &Path, path: &Path) -> Result<fs::File, String> {
    let no = |why: &str| format!("Cannot read {}: {why}", path.display());
    let k2 = crate::paths::k2_home();
    let below = path.strip_prefix(&k2).map_err(|_| no("it isn't in the daemon's folder"))?;
    let mut at = k2.clone();
    for part in below.components() {
        at.push(part);
        let meta = fs::symlink_metadata(&at).map_err(|e| no(&e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(no("a part of its path is a link"));
        }
    }
    let real = fs::canonicalize(path).map_err(|e| no(&e.to_string()))?;
    let real_root = fs::canonicalize(root).map_err(|e| no(&e.to_string()))?;
    if !real.starts_with(&real_root) {
        return Err(no("it isn't in the daemon's staging folder"));
    }
    let f = open_plain_file(path, true)?;
    // Checked again on what was opened: where it is, and that it has one name.
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = crate::agent_fence::fd_path(&f).ok_or_else(|| no("where it is can't be read"))?;
        if !opened.starts_with(&real_root) || opened.to_string_lossy().ends_with(" (deleted)") {
            return Err(no("it isn't in the daemon's staging folder"));
        }
        let links = f.metadata().map_err(|e| no(&e.to_string()))?.nlink();
        if links != 1 {
            return Err(no("it has more than one name (a hard link), or none"));
        }
    }
    Ok(f)
}

/// Thin wrapper around [`crate::fs_atomic::atomic_write_str`]
/// preserving the `Result<(), String>` signature existing callers
/// propagate with `?` and `.map_err(|e| e.to_string())`. In a workspace's
/// `.k2` folder it writes by [`super::own_file`]'s rule.
pub fn atomic_write(path: &Path, content: &str) -> Result<(), String> {
    super::own_file::write_in_dot_dir(path, content)
        .map_err(|e| format!("atomic write failed: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_work_item_reads_frontmatter() {
        let md = "---\ntitle: Fix auth\npriority: high\ntype: bug\nsource: crash\n---\n\nBody text here.";
        let item = parse_work_item_content(md, "fix-auth.md", "inbox");
        assert_eq!(item.title, "Fix auth");
        assert_eq!(item.priority, "high");
        assert_eq!(item.item_type, "bug");
        assert_eq!(item.source, "crash");
        assert_eq!(item.folder, "inbox");
        assert!(item.body_preview.contains("Body text"));
    }

    #[test]
    fn parse_work_item_fills_defaults_on_missing_fields() {
        let md = "---\ntitle: Minimal\n---\nJust a title.";
        let item = parse_work_item_content(md, "min.md", "active");
        assert_eq!(item.title, "Minimal");
        assert_eq!(item.priority, "normal");
        assert_eq!(item.item_type, "task");
        assert_eq!(item.source, "manual");
        assert_eq!(item.assigned_by, "unknown");
    }

    #[test]
    fn body_preview_truncates_long_bodies() {
        let body = "x".repeat(200);
        let md = format!("---\ntitle: Long\n---\n{}", body);
        let item = parse_work_item_content(&md, "long.md", "inbox");
        assert!(item.body_preview.ends_with("..."));
        assert!(item.body_preview.len() <= 200);
    }
}
