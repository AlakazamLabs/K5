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

/// Where a dump goes when nobody names a place, in the workspace's own folder.
pub const DUMPS_DIR: &str = "db/dumps";

/// Is `at` (resolved), in the workspace `root` (resolved), no place for a dump
/// of the login this work is for? For a login below Admin: a place that is
/// closed to it, and the workspace's own K2 folder and git's at any depth,
/// [`DUMPS_DIR`] itself aside. For anybody else none is.
fn closed_to_dumps(root: &Path, at: &Path) -> bool {
    use k2_core::closed_places::{in_own_folders, ClosedPlaces};
    if k2_core::terminal::write_floor::acting().is_none() {
        return false;
    }
    let Ok(rel) = at.strip_prefix(root) else { return true };
    let in_dumps = k2_core::paths::WORKSPACE_DOT_DIR_NAMES.iter().find_map(|own| rel.strip_prefix(Path::new(own).join(DUMPS_DIR)).ok());
    in_own_folders(in_dumps.unwrap_or(rel)) || ClosedPlaces::now().closed_in(root, at)
}

/// May the login this work is for have a file put at `out`
/// ([`closed_to_dumps`])? Asked before a folder is made.
pub fn may_put(ws_root: &str, out: &str) -> Result<(), String> {
    use k2_core::closed_places::resolve;
    if k2_core::terminal::write_floor::acting().is_none() {
        return Ok(());
    }
    let refused = || Err(format!("you can't put a file there: {out}. Name another folder in the workspace"));
    let Ok(root) = dunce::canonicalize(Path::new(ws_root)) else { return refused() };
    let Some(at) = resolve(&root.join(out.trim())) else { return refused() };
    if closed_to_dumps(&root, &at) {
        return refused();
    }
    Ok(())
}

/// Write `bytes` to `out` in the workspace: its folders as
/// [`resolve_out_path`] walks and makes them, then the file from the
/// workspace folder down, never through a link. A plain file that is there
/// is replaced in one step; a link, or a file with a second name, is refused.
/// Where the workspace isn't held to its folder (`own_file::held`), a folder
/// it keeps elsewhere takes the file too.
pub fn write_out(ws_root: &str, out: &str, bytes: &[u8]) -> Result<(), String> {
    use k2_core::confined_fs::{replace_file, write_new_file};
    use k2_core::workspace::own_file;
    // Asked before a folder on the way is made.
    own_file::writable(ws_root, &Path::new(ws_root).join(out)).map_err(String::from)?;
    let at = match resolve_out_path(ws_root, out) {
        Ok(at) => at,
        // A folder the workspace keeps elsewhere.
        Err(e) if own_file::held(ws_root) => return Err(e),
        Err(_) => return own_file::write_bytes(ws_root, &Path::new(ws_root).join(out), bytes),
    };
    let root = dunce::canonicalize(Path::new(ws_root)).map_err(|e| format!("workspace root unavailable: {e}"))?;
    let rel = at.strip_prefix(&root).map_err(|_| format!("'out' escapes the workspace: {out}"))?;
    own_file::may_follow(ws_root, &at, true).map_err(|why| format!("write {out}: {why}"))?;
    let failed = |e: std::io::Error| format!("write {out}: {e}");
    if !write_new_file(&root, rel, bytes).map_err(failed)? {
        replace_file(&root, rel, bytes).map_err(failed)?;
    }
    Ok(())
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
    // Where the login has no dump: as a file that isn't there.
    if closed_to_dumps(&root, &canon) || !canon.is_file() {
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

    /// A dump goes among the files a login may write, and is read from the ones
    /// it can open.
    #[test]
    fn a_dump_is_a_file_like_any_other_for_a_member() {
        let home = k2_core::test_env::TempHome::new();
        let user = dunce::canonicalize(home.path()).expect("the user's home");
        let ws = user.join("work");
        std::fs::create_dir_all(ws.join("backups")).expect("a folder");
        for at in [ws.join("backups/a.dump"), user.join("home.dump")] {
            std::fs::write(at, "dump").expect("a file");
        }
        let dumps = format!("{}/{DUMPS_DIR}/x.dump", k2_core::paths::WORKSPACE_DOT_DIR_NAMES[0]);
        for (who, all) in [(Some("mo"), false), (None, true)] {
            k2_core::terminal::write_floor::with_acting(who.map(str::to_string), || {
                let puts = |root: &Path, out: &str| may_put(&root.to_string_lossy(), out).is_ok();
                let reads = |root: &Path, file: &str| resolve_in_path(&root.to_string_lossy(), file).is_ok();
                assert!(puts(&ws, "backups/x.dump") && puts(&ws, &dumps) && reads(&ws, "backups/a.dump"), "{who:?}");
                assert_eq!((puts(&user, "x.dump"), reads(&user, "home.dump")), (all, all), "{who:?}: the user's home as the workspace");
            });
        }
    }

    /// Behind a folder fence a file is written in the workspace only: not through a link at its
    /// name or on the way out, nor into a file with a second name.
    #[cfg(unix)]
    #[test]
    fn a_file_is_written_only_in_the_workspace() {
        use std::os::unix::fs::symlink;
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let (keep, root_s) = temp_root();
        k2_core::db::shared()
            .lock()
            .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES ('w', 'w', ?1, 'fence')", [root_s.as_str()])
            .expect("a workspace held to its folder");
        let away = std::env::temp_dir().join(format!("k2-sql-away-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&away).expect("a folder elsewhere");
        std::fs::write(away.join("other"), b"theirs").expect("a file elsewhere");
        let root = Path::new(&root_s);
        std::fs::create_dir_all(root.join("real")).expect("a folder inside");
        symlink(root.join("real"), root.join("inside")).expect("a link inside");
        symlink(&away, root.join("out")).expect("a link outside");
        symlink(away.join("other"), root.join("real/link.sql")).expect("a link at the name");
        symlink(away.join("nothing"), root.join("real/dangling.sql")).expect("a link to nothing");
        std::fs::hard_link(away.join("other"), root.join("real/second.sql")).expect("a second name");
        for out in ["real/link.sql", "real/dangling.sql", "real/second.sql", "inside/link.sql", "out/new.sql", "out/other"] {
            assert!(write_out(&root_s, out, b"mine").is_err(), "{out}");
        }
        assert_eq!(std::fs::read(away.join("other")).expect("there"), b"theirs");
        assert_eq!(std::fs::read_dir(&away).expect("there").count(), 1, "nothing new elsewhere");
        for text in ["a longer first text", "second"] {
            write_out(&root_s, "inside/db/0001_a.sql", text.as_bytes()).expect("a plain file");
            assert_eq!(std::fs::read_to_string(root.join("real/db/0001_a.sql")).expect("there"), text);
        }
        for d in [keep, away] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// A workspace whose `.k2` is a link to a folder kept elsewhere gets its
    /// files there, unless it is held to its folder.
    #[cfg(unix)]
    #[test]
    fn a_dot_folder_kept_elsewhere_takes_a_file_unless_held() {
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        for (mode, works) in [("off", true), ("fence", false)] {
            let (keep, root_s) = temp_root();
            let away = std::env::temp_dir().join(format!("k2-sql-sync-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&away).expect("a folder elsewhere");
            std::os::unix::fs::symlink(&away, Path::new(&root_s).join(".k2")).expect("link");
            k2_core::db::shared()
                .lock()
                .execute("INSERT INTO projects (id, name, path, isolation_mode) VALUES (?1, ?1, ?2, ?1)", [mode, root_s.as_str()])
                .expect("a workspace");
            assert_eq!(write_out(&root_s, ".k2/db/migrations/0001_a.sql", b"mine").is_ok(), works, "{mode}");
            assert_eq!(away.join("db/migrations/0001_a.sql").exists(), works, "{mode}");
            for d in [keep, away] {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    /// Where the home folder is the workspace, the migrations go in its own
    /// folder there and never, through a link in it, to a credential folder or
    /// the product's own files; its folder isn't listed through one either.
    #[cfg(unix)]
    #[test]
    fn a_home_workspaces_migrations_stay_out_of_the_closed_folders() {
        let home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let root = dunce::canonicalize(home.path()).expect("home");
        let root_s = root.to_string_lossy().into_owned();
        let used = k2_core::paths::k2_home();
        std::fs::create_dir_all(used.join("agents")).expect("the product's folder");
        std::fs::create_dir_all(root.join(".ssh")).expect("a credential folder");
        assert_eq!(crate::ops::numbered_files(&root_s, ".k2/db/migrations").expect("no folder yet"), Vec::<String>::new());
        // Held to its folder or not, and with nothing made on the way.
        for (held, closed) in [(false, used.join("agents")), (false, root.join(".ssh")), (true, used.join("agents")), (true, root.join(".ssh"))] {
            k2_core::db::shared()
                .lock()
                .execute(
                    "INSERT OR REPLACE INTO projects (id, name, path, isolation_mode) VALUES ('h', 'h', ?1, ?2)",
                    [root_s.as_str(), if held { "fence" } else { "off" }],
                )
                .expect("the home folder is a workspace");
            let dir = closed.strip_prefix(&root).expect("in the home").to_string_lossy().into_owned();
            assert!(write_out(&root_s, &format!("{dir}/new/sub/0001_a.sql"), b"mine").is_err(), "{dir}");
            assert!(!closed.join("new").exists(), "{dir}: no folder is made");
            assert!(crate::ops::numbered_files(&root_s, &dir).is_err(), "{dir}, held: {held}");
            std::fs::write(closed.join("0009_theirs.sql"), "theirs").expect("a file there");
            let db = root.join(".k2/db");
            std::fs::create_dir_all(&db).expect("folder");
            std::os::unix::fs::symlink(&closed, db.join("migrations")).expect("link");
            assert!(write_out(&root_s, ".k2/db/migrations/0001_a.sql", b"mine").is_err(), "{}", closed.display());
            assert_eq!(std::fs::read_dir(&closed).expect("there").count(), 1, "{}", closed.display());
            assert!(crate::ops::numbered_files(&root_s, ".k2/db/migrations").is_err(), "{}", closed.display());
            std::fs::remove_file(db.join("migrations")).expect("the link");
        }
        write_out(&root_s, ".k2/db/migrations/0001_a.sql", b"mine").expect("its own folder");
        assert_eq!(crate::ops::numbered_files(&root_s, ".k2/db/migrations").expect("listed"), ["0001_a.sql"]);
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
