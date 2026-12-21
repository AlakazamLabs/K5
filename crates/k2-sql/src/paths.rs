//! Dump/restore jail — copy of mail `resolve_out_path` / `resolve_in_path`.
//! Workspace-rooted; reject `..` / abs / symlink escape. Not `/cli/fs`.

use std::path::{Component, Path, PathBuf};

pub fn resolve_out_path(ws_root: &str, out: &str) -> Result<PathBuf, String> {
    let out = out.trim();
    if out.is_empty() {
        return Err("empty 'out' path".to_string());
    }
    let rel = Path::new(out);
    if rel.is_absolute() || rel.has_root() {
        return Err(format!(
            "'out' must be a path inside the workspace (relative), got absolute: {out}"
        ));
    }
    if rel.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir
        )
    }) {
        return Err(format!("'out' must not contain '..' components: {out}"));
    }
    let root = dunce::canonicalize(&Path::new(ws_root))
        .map_err(|e| format!("workspace root unavailable: {e}"))?;
    let target = root.join(rel);
    let parent = folders_inside(&root, rel, out)?;
    let file_name = target
        .file_name()
        .ok_or_else(|| format!("'out' has no file name: {out}"))?;
    Ok(parent.join(file_name))
}

/// The folder `rel` is in, one step at a time from `root`: where each part
/// leads is looked at before the next one is made, so a link to a folder
/// outside gets nothing made there.
fn folders_inside(root: &Path, rel: &Path, out: &str) -> Result<PathBuf, String> {
    let mut at = root.to_path_buf();
    for part in rel.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(name) = part else { continue };
        let next = at.join(name);
        // A link to nothing isn't a folder to make either.
        if std::fs::symlink_metadata(&next).is_err() {
            match std::fs::create_dir(&next) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("create '{out}' parent: {e}")),
                _ => {}
            }
        }
        at = dunce::canonicalize(&next).map_err(|e| format!("resolve '{out}' parent: {e}"))?;
        if !at.starts_with(root) {
            return Err(format!("'out' escapes the workspace: {out}"));
        }
    }
    Ok(at)
}

#[derive(Debug)]
pub enum InPathError {
    Usage(String),
    NotFound(String),
}

pub fn resolve_in_path(ws_root: &str, path: &str) -> Result<PathBuf, InPathError> {
    let raw = path.trim();
    if raw.is_empty() {
        return Err(InPathError::Usage("empty dump path".to_string()));
    }
    let rel = Path::new(raw);
    if rel.is_absolute() || rel.has_root() {
        return Err(InPathError::Usage(format!(
            "dump path must be inside the workspace (relative), got absolute: {raw}"
        )));
    }
    if rel.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::Prefix(_) | Component::RootDir
        )
    }) {
        return Err(InPathError::Usage(format!(
            "dump path must not contain '..' components: {raw}"
        )));
    }
    let root = dunce::canonicalize(&Path::new(ws_root))
        .map_err(|e| InPathError::Usage(format!("workspace root unavailable: {e}")))?;
    let target = root.join(rel);
    let canon = match dunce::canonicalize(&target) {
        Ok(p) => p,
        Err(_) => {
            return Err(InPathError::NotFound(format!(
                "dump file not found: {raw}"
            )))
        }
    };
    if !canon.starts_with(&root) {
        return Err(InPathError::Usage(format!(
            "dump path escapes the workspace: {raw}"
        )));
    }
    if !canon.is_file() {
        return Err(InPathError::NotFound(format!(
            "dump file not found: {raw}"
        )));
    }
    Ok(canon)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root() -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!(
            "k2-sql-jail-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let s = dunce::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
        (dir, s)
    }

    #[test]
    fn dump_jail_rejects_dotdot_and_abs() {
        let (keep, root_s) = temp_root();
        let p = resolve_out_path(&root_s, ".k2/db/dumps/x.dump").expect("plain");
        assert!(p.starts_with(&root_s));
        assert!(resolve_out_path(&root_s, "/etc/passwd").is_err());
        assert!(resolve_out_path(&root_s, "../outside.dump").is_err());
        assert!(resolve_out_path(&root_s, "a/../../outside.dump").is_err());
        assert!(matches!(
            resolve_in_path(&root_s, "../outside.dump"),
            Err(InPathError::Usage(_))
        ));
        assert!(matches!(
            resolve_in_path(&root_s, "/etc/passwd"),
            Err(InPathError::Usage(_))
        ));
        let _ = std::fs::remove_dir_all(keep);
    }

    /// Folders are made on the way, but none past a link that leads out of
    /// the workspace; one that stays inside is fine.
    #[cfg(unix)]
    #[test]
    fn no_folder_is_made_where_a_link_leads_outside() {
        use std::os::unix::fs::symlink;
        let (keep, root_s) = temp_root();
        let away = std::env::temp_dir().join(format!("k2-sql-away-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&away).expect("a folder elsewhere");
        let root = Path::new(&root_s);
        std::fs::create_dir_all(root.join("in/real")).expect("a folder inside");
        symlink(&away, root.join("out")).expect("a link outside");
        symlink(&away, root.join("in/out")).expect("a link outside, further down");
        symlink(away.join("nothing"), root.join("dangling")).expect("a link to nothing");
        symlink(root.join("in/real"), root.join("in/link")).expect("a link inside");
        for out in ["out/x.dump", "out/new/x.dump", "out/new/er/x.dump", "in/out/new/x.dump"] {
            let e = resolve_out_path(&root_s, out).expect_err(out);
            assert!(e.contains("escapes the workspace"), "{out}: {e}");
        }
        assert!(resolve_out_path(&root_s, "dangling/new/x.dump").is_err());
        assert_eq!(std::fs::read_dir(&away).expect("there").count(), 0, "nothing was made outside");
        let p = resolve_out_path(&root_s, "in/link/new/er/x.dump").expect("a link that stays inside");
        assert_eq!(p, root.join("in/real/new/er/x.dump"));
        assert!(root.join("in/real/new/er").is_dir(), "its folders are made");
        for d in [keep, away] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
