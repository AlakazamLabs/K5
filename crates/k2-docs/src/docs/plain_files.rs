//! What the plain file calls (`fs/write-file`, rename, move, delete: people's
//! editors and the file list) need of the live documents: their last changes
//! in the file, a save taken in at once, and whether somebody holds a file.

use std::path::{Path, PathBuf};

use k2_core::log_debug;
use k2_mpc_base::store::DocKey;

use super::{caller, carry, routes, watch};

/// Write the changes of the document open at `path` that its file doesn't
/// have yet. When that fails the document keeps them (logged), and takes the
/// caller's save in beside them.
pub fn write_out(path: &str) {
    let Ok(rt) = super::runtime() else { return };
    let Some(file) = watch::canonical(Path::new(path)) else { return };
    for (key, _) in rt.docs_at(&file).into_iter().filter(|(_, is_file)| *is_file) {
        if let Err(e) = carry::write_now(&rt, &key, &caller::owner()) {
            log_debug!("[docs] WARN: {} isn't written before a plain save: {e}", super::host::key_label(&key));
        }
    }
}

/// The file at `path` was just saved by a plain call: the document open at it
/// takes it in now, not at the watcher's next look.
pub fn written(path: &str) {
    watch::changed(std::iter::once(Path::new(path)));
}

/// Somebody's lock on a whole-file document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// The file as the documents name it (links followed).
    pub file: PathBuf,
    /// It is one of the paths asked about itself, as the caller wrote it;
    /// `None`: it is somewhere inside one that is a folder.
    pub asked: Option<String>,
    pub name: String,
    pub label: String,
    pub expires_ms: u64,
}

/// The locks somebody other than `me` has on one of `paths` and, with
/// `inside`, on files in one that is a folder. A link stands for the file
/// behind it.
pub fn held_by_others(paths: &[&str], me: Option<&str>, inside: bool) -> Vec<Held> {
    let Ok(rt) = super::runtime() else { return Vec::new() };
    let at: Vec<(PathBuf, &str)> = paths.iter().filter_map(|p| Some((watch::canonical(Path::new(p))?, *p))).collect();
    let open: Vec<(DocKey, PathBuf, Option<String>)> = {
        let set = rt.opened.lock().expect("docs opened set");
        set.iter()
            .filter_map(|(k, f)| {
                let asked = at.iter().find(|(p, _)| p == f).map(|(_, given)| given.to_string());
                (asked.is_some() || (inside && at.iter().any(|(p, _)| f.starts_with(p)))).then(|| (k.clone(), f.clone(), asked))
            })
            .collect()
    };
    open.into_iter()
        .filter_map(|(key, file, asked)| {
            let lease = rt.get_blob(&key)?.status().ok()?.lease.filter(|l| Some(l.pid.as_str()) != me)?;
            Some(Held { file, asked, label: routes::pid_label(&lease.pid), name: lease.name, expires_ms: lease.expires_ms })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// The temp file of a plain save is one the documents' watcher passes
    /// over (`is_write_temp`), whatever the file is called.
    #[test]
    fn a_plain_saves_temp_file_is_passed_over_by_the_watcher() {
        let dir = crate::test_support::Scratch::new();
        for name in ["notes.md", ".env", "Ünï çø.txt", "a.tmp"] {
            let mut beside = Vec::new();
            let file = dir.path().join(name);
            let list = || -> Vec<String> {
                std::fs::read_dir(dir.path()).expect("list").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect()
            };
            let before = list();
            k2_core::fs_commands::write_file_if(file.to_str().expect("path"), "x", &mut || {
                beside = list().into_iter().filter(|n| !before.contains(n)).collect();
                true
            })
            .expect("save");
            assert_eq!(beside.len(), 1, "{name}: {beside:?}");
            assert!(k2_mpc_base::session::is_write_temp(&beside[0]), "{name}: {beside:?}");
        }
    }
}
