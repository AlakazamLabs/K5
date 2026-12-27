//! What the plain file calls (`fs/write-file`, rename, move, delete: people's
//! editors and the file list) need of the live documents: their last changes
//! in the file, a save taken in at once, and whether somebody holds a file.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use k2_core::log_debug;
use k2_mpc_base::session::AuditEvent;
use k2_mpc_base::store::DocKey;

use super::{caller, carry, host, routes, watch};

/// Who holds each whole-file document (its pid) and until when, as the kit
/// says it. Asked of the document itself, the answer would wait for a save of
/// it that is running.
fn locks() -> MutexGuard<'static, HashMap<DocKey, (String, u64)>> {
    static LOCKS: OnceLock<Mutex<HashMap<DocKey, (String, u64)>>> = OnceLock::new();
    LOCKS.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner())
}

/// The kit's events, told with the session locked: this lock only.
pub(super) fn on_audit(ev: &AuditEvent) {
    match ev {
        AuditEvent::LeaseAcquired { key, pid, expires_ms, .. } => drop(locks().insert(key.clone(), (pid.clone(), *expires_ms))),
        AuditEvent::LeaseEnded { key, .. }
        | AuditEvent::SessionClosed { key, .. }
        | AuditEvent::DocDeleted { key, .. }
        | AuditEvent::Demoted { key, .. }
        | AuditEvent::Promoted { key, .. } => drop(locks().remove(key)),
        AuditEvent::StoreRolledBack { .. } => clear(),
        _ => {}
    }
}

/// The document has another name. A lock the kit already told of under it is
/// the newer one.
pub(super) fn rekey(old: &DocKey, new: &DocKey) {
    let mut all = locks();
    if let Some(l) = all.remove(old) {
        all.entry(new.clone()).or_insert(l);
    }
}

/// The document isn't loaded any more. A quiet one goes without an event.
pub(super) fn unloaded(key: &DocKey) {
    locks().remove(key);
}

/// The runtime is released, or its documents are loaded again.
pub(super) fn clear() {
    locks().clear();
}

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
/// behind it. Never waits for a document: a save of it may be running.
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
            let (pid, expires_ms) = locks().get(&key).filter(|(pid, until)| Some(pid.as_str()) != me && host::now_ms() < *until)?.clone();
            let label = routes::pid_label(&pid);
            let name = label.rsplit_once(" (").map_or(label.as_str(), |(name, _)| name).to_string();
            Some(Held { file, asked, name, label, expires_ms })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_mpc_base::session::LeaseEnd;

    /// A lock is known from the kit's word to its end, goes along with a new
    /// name, and ends with the document's session.
    #[test]
    fn a_lock_is_known_until_it_ends() {
        let key = |p: &str| DocKey { space: "ws-locks".into(), path: p.into() };
        let taken_by = |p: &str, pid: &str| on_audit(&AuditEvent::LeaseAcquired { key: key(p), pid: pid.into(), expires_ms: 9, auto: false });
        let taken = |p: &str| taken_by(p, "agent:x");
        let known = |p: &str| locks().get(&key(p)).cloned();
        taken("a.png");
        assert_eq!(known("a.png"), Some(("agent:x".to_string(), 9)));
        rekey(&key("a.png"), &key("b.png"));
        assert_eq!((known("a.png"), known("b.png").is_some()), (None, true));
        on_audit(&AuditEvent::LeaseEnded { key: key("b.png"), pid: "agent:x".into(), how: LeaseEnd::Released });
        assert_eq!(known("b.png"), None);
        taken("a.png");
        on_audit(&AuditEvent::SessionClosed { key: key("a.png"), connections: Vec::new(), reason: "test" });
        assert_eq!(known("a.png"), None, "a document opened again has no lock");
        taken("a.png");
        taken_by("b.png", "agent:y");
        rekey(&key("a.png"), &key("b.png"));
        assert_eq!((known("a.png"), known("b.png")), (None, Some(("agent:y".to_string(), 9))), "taken under the new name already");
        unloaded(&key("b.png"));
        assert_eq!(known("b.png"), None);
    }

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
