//! The secrets shared with compute jobs, when what they name is taken
//! away: a node that is removed from this server or refused at its join, a
//! node taken from a workspace (`k2 compute revoke <node> --workspace WS`,
//! `POST /cli/compute/grants/revoke`; listed and dispatched in
//! `compute_routes`, this is its handler), a workspace whose "Allow compute
//! nodes" goes off, whose agent is retired, or that is deleted. What a
//! person took away never comes back by itself: adding the machine,
//! granting it or turning compute on again brings no share back.
//!
//! - **One lock** ([`hold`]) around every change that takes access away and
//!   every new share with compute jobs, so a share is never made for what
//!   is being taken away. Order: this lock, then k2.db, then the vault.
//! - **A mark first** ([`Mark`], a small file in `~/.k2/compute/`), then the
//!   change in k2.db, then the shares, then the mark goes. A vault that is
//!   closed, or a stop in between, leaves the mark: it is settled when the
//!   vault opens, by the compute ticker, and before the next share
//!   ([`before_share`]) or grant ([`before_grant`]), which are refused while
//!   it can't be. A mark that can't be written is kept in memory
//!   ([`unwritten`]) and counts the same; the person is told.
//! - **The vault itself is replaced** (a restore, a box move) under the lock,
//!   too. An older vault brings back the shares it holds, also ones taken
//!   away since: [`came_back`] says so.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use k2_core::brand::CLI_NAME;
use k2_core::compute::store::{self, NodeRow};
use k2_vault::{Actor, Grant, VaultError};
use parking_lot::{Mutex, MutexGuard, ReentrantMutex, ReentrantMutexGuard};
use serde::{Deserialize, Serialize};

use crate::caller_who::{no, Refusal, Who, R};
use crate::compute_manage::Manager;
use crate::compute_routes::{admin_or_manager, grant_target_ws, json_body, node_or_404, s};

static LOCK: ReentrantMutex<()> = ReentrantMutex::new(());

/// The one lock of the module doc. Never first taken by a thread that
/// already holds k2.db.
pub(crate) fn hold() -> ReentrantMutexGuard<'static, ()> {
    debug_assert!(
        LOCK.is_owned_by_current_thread() || !k2_core::db::shared().is_owned_by_current_thread(),
        "the compute shares' lock comes before k2.db"
    );
    LOCK.lock()
}

/// Does this thread hold the lock? What must happen under it says so.
pub(crate) fn held() -> bool {
    LOCK.is_owned_by_current_thread()
}

// ── the marks ────────────────────────────────────────────────────────

/// Shares still to remove: those of `workspace` (none: any) on `node`
/// (none: whatever the share names). Ids, and who took it away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Mark {
    pub workspace: Option<String>,
    pub node: Option<String>,
    /// The node's name then, for the record.
    pub name: Option<String>,
    pub by: String,
}

impl Mark {
    pub(crate) fn node(n: &NodeRow, by: &str) -> Mark {
        Mark { workspace: None, node: Some(n.id.clone()), name: Some(n.name.clone()), by: by.into() }
    }
    pub(crate) fn node_of(n: &NodeRow, workspace: &str, by: &str) -> Mark {
        Mark { workspace: Some(workspace.into()), ..Mark::node(n, by) }
    }
    pub(crate) fn workspace(workspace: &str, by: &str) -> Mark {
        Mark { workspace: Some(workspace.into()), node: None, name: None, by: by.into() }
    }
    /// Could it still take a share of `workspace` on `node` (none: any)?
    fn touches(&self, workspace: &str, node: Option<&str>) -> bool {
        self.workspace.as_deref().is_none_or(|w| w == workspace) && (node.is_none() || self.node.is_none() || self.node.as_deref() == node)
    }
}

fn path() -> PathBuf {
    k2_core::compute::compute_dir().join("shares-to-remove.json")
}

/// The marks. A file that is there and can't be read is an error, never
/// "none".
fn marks_at(path: &Path) -> Result<Vec<Mark>, String> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn write_marks_at(path: &Path, marks: &[Mark]) -> Result<(), String> {
    if marks.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
            _ => Ok(()),
        };
    }
    k2_core::fs_atomic::atomic_write_private(path, &serde_json::to_vec_pretty(marks).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))
}

/// Marks the disk didn't take. They count as the written ones do, for as
/// long as this server runs, and are written as soon as it can be.
fn unwritten() -> MutexGuard<'static, Vec<Mark>> {
    static U: Mutex<Vec<Mark>> = Mutex::new(Vec::new());
    U.lock()
}

/// Every mark, written or not.
fn marks() -> Result<Vec<Mark>, String> {
    let mut all = marks_at(&path())?;
    for m in unwritten().iter() {
        if !all.contains(m) {
            all.push(m.clone());
        }
    }
    Ok(all)
}

/// Write `m` down, also when it was only in memory so far. `true`: it was in
/// neither.
fn mark(m: &Mark) -> Result<bool, String> {
    let mut all = marks_at(&path())?;
    let written = all.contains(m);
    if !written {
        all.push(m.clone());
        write_marks_at(&path(), &all)?;
    }
    let mut kept = unwritten();
    let waited = kept.contains(m);
    kept.retain(|x| x != m);
    Ok(!written && !waited)
}

fn unmark(m: &Mark) -> Result<(), String> {
    unwritten().retain(|x| x != m);
    let all = marks_at(&path())?;
    if !all.contains(m) {
        return Ok(());
    }
    write_marks_at(&path(), &all.into_iter().filter(|x| x != m).collect::<Vec<_>>())
}

// ── taking away ──────────────────────────────────────────────────────

/// `change` (in k2.db, by itself) takes away what `m` names; then the shares
/// go. The change is made whatever the vault does. Returns its answer, and
/// the names of the secrets that were shared, each once, or why they are
/// still there (the mark then waits for the vault).
pub(crate) fn take<T, E>(m: &Mark, change: impl FnOnce() -> Result<T, E>) -> Result<(T, Result<Vec<String>, VaultError>), E> {
    let _lock = hold();
    let (new, unnoted) = match mark(m) {
        Ok(new) => (new, None),
        Err(e) => {
            k2_core::log_debug!("[compute] no mark on disk for the shares to remove: {e}");
            let mut kept = unwritten();
            let new = !kept.contains(m);
            if new {
                kept.push(m.clone());
            }
            (new, Some(e))
        }
    };
    let out = match change() {
        Ok(v) => v,
        Err(e) => {
            // Only this call's own: one that was there still waits for the
            // vault. What the disk didn't take was never looked at there.
            if new && unnoted.is_some() {
                unwritten().retain(|x| x != m);
            } else if new {
                if let Err(e) = unmark(m) {
                    eprintln!("[compute] nothing was taken away, but the note to remove its shares is still there: {e}");
                    notify(m, &format!("Nothing was taken away, but the note to remove the secrets shared with its compute jobs couldn't be withdrawn ({e}): they may be removed. Look: {CLI_NAME} compute secrets"));
                }
            }
            return Err(e);
        }
    };
    let shares = remove(m).map_err(|e| match unnoted {
        Some(why) => VaultError::new(
            NOT_NOTED,
            503,
            format!("Secrets shared with its compute jobs are still in the vault, and that they are to go couldn't be written down ({why}): they go as soon as the vault opens, but only while this server keeps running. After a restart, look and remove them: {CLI_NAME} compute secrets"),
        ),
        None => e,
    });
    if let Err(e) = shares.as_ref().map(|_| ()) {
        if e.code == NOT_NOTED {
            notify(m, &e.hint);
        }
    }
    if shares.is_ok() {
        if let Err(e) = unmark(m) {
            k2_core::log_debug!("[compute] the shares are removed, their mark isn't: {e}");
        }
    }
    Ok((out, shares))
}

/// The same words in the Inbox that gets this server's compute notices, for
/// who takes something away where no answer is read (a node that drained, a
/// share its owner ended, the app's own windows).
fn notify(m: &Mark, hint: &str) {
    let to = k2_core::compute::admin::setting(&k2_core::db::shared().lock(), k2_core::compute::admin::ALERTS_TO);
    let Some(path) = to.and_then(|id| crate::vault::workspace_path(&id)) else { return };
    let what = m.name.clone().map(|n| format!("compute node {n}")).unwrap_or_else(|| "a workspace's compute".into());
    if let Err(e) = k2_core::inbox::compose(Path::new(&path), &format!("Secrets to remove after {what} was taken away"), hint, Some("normal"), Some("compute"), Some("compute")) {
        k2_core::log_debug!("[compute] notice of shares to remove: {e}");
    }
}

/// What a person is told when shares are still in the vault: the code and the
/// sentence. `None`: nothing is left.
pub(crate) type Left = Option<VaultError>;

pub(crate) fn still_there(shares: Result<Vec<String>, VaultError>) -> Left {
    shares.err().map(|e| match e.code {
        NOT_NOTED => e,
        code => VaultError::new(code, e.status, format!("Secrets shared with its compute jobs are still in the vault, which can't be changed now ({code}): they are removed as soon as it opens.")),
    })
}

/// Put it in an answer.
pub(crate) fn say_left(out: &mut serde_json::Value, left: &Left) {
    if let Some(e) = left {
        out["secretsLeft"] = e.code.into();
        out["secretsLeftNote"] = e.hint.clone().into();
    }
}

/// The shares are still there, and that they are to go is only in memory.
pub(crate) const NOT_NOTED: &str = "secret_shares_not_noted";

/// Remove what `m` names and drop the mark. An error while the mark is
/// still there: it would take a newer share along.
fn settle(m: &Mark) -> Result<(), VaultError> {
    remove(m)?;
    unmark(m).map_err(|e| VaultError::new("shares_mark", 503, e))
}

/// Remove what `m` names, and record it.
fn remove(m: &Mark) -> Result<Vec<String>, VaultError> {
    debug_assert!(held(), "shares are removed under the lock");
    let gone = crate::vault::get().and_then(|v| {
        let by = Actor::System("compute".into());
        match (m.node.as_deref(), m.workspace.as_deref()) {
            (Some(n), w) => v.drop_node_shares(n, w, &by),
            (None, Some(w)) => v.drop_workspace_shares(w, &by),
            (None, None) => Ok(Vec::new()),
        }
    });
    recorded(m, gone)
}

/// The compute events of what went, or that it couldn't; the names, each
/// once.
fn recorded(m: &Mark, gone: Result<Vec<(Grant, String)>, VaultError>) -> Result<Vec<String>, VaultError> {
    let mut by_ws: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (g, name) in gone.as_deref().unwrap_or_default() {
        by_ws.entry(g.consumer.compute_workspace().unwrap_or_default().to_string()).or_default().insert(name.clone());
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    for (ws, names) in &by_ws {
        store::record_event(&conn, &m.by, "secret_shares_removed", m.node.as_deref(), Some(ws), None, serde_json::json!({"name": m.name, "secrets": names}));
    }
    drop(conn);
    gone.map(|_| by_ws.into_values().flatten().collect::<BTreeSet<_>>().into_iter().collect())
}

/// Every mark that is left, settled as far as the vault allows: when it
/// opens, and on the compute ticker. Returns how many are still there.
pub(crate) fn settle_all() -> usize {
    if marks().is_ok_and(|all| all.is_empty()) {
        return 0;
    }
    let _lock = hold();
    let waiting: Vec<Mark> = unwritten().clone();
    for m in &waiting {
        let _ = mark(m);
    }
    match marks() {
        Ok(all) => all.iter().filter(|m| settle(m).is_err()).count(),
        Err(e) => {
            k2_core::log_debug!("[compute] the shares to remove can't be read: {e}");
            // Those in memory are known.
            for m in &waiting {
                if remove(m).is_ok() {
                    unwritten().retain(|x| x != m);
                }
            }
            1
        }
    }
}

/// Settle what touches `workspace` and `node` (none: any); `Err`: something
/// is still there.
fn settled(workspace: &str, node: Option<&str>) -> Result<(), String> {
    debug_assert!(held(), "a grant or a share is made under the lock");
    for m in marks()?.iter().filter(|m| m.touches(workspace, node)) {
        settle(m).map_err(|e| e.hint)?;
    }
    Ok(())
}

/// The refusal while a share taken away earlier is still in the vault.
pub(crate) const LEFT: &str = "secret_shares_left";

fn left(why: String) -> Refusal {
    no(
        LEFT,
        409,
        format!("secrets shared with this workspace's compute jobs were taken away and are still to be removed from the vault, which can't be changed now ({why}). Open the vault ({CLI_NAME} vault open), then try again"),
    )
}

/// Before `workspace` gets `node` (none: every node) again. The caller
/// [`hold`]s the lock until the grant is made.
pub(crate) fn before_grant(workspace: &str, node: Option<&str>) -> R<()> {
    settled(workspace, node).map_err(left)
}

/// Under the lock: `node` is still an active node here, and `workspace` is
/// still here.
pub(crate) fn still_here(node: &str, workspace: &str) -> R<()> {
    debug_assert!(held(), "what is looked up must not go");
    let n = store::node_by_id(&k2_core::db::shared().lock(), node);
    if n.as_ref().is_none_or(|n| n.state != "active") {
        return Err(no("not_active", 409, format!("'{}' was removed meanwhile, so nothing was granted", n.map_or(node.to_string(), |n| n.name))));
    }
    if crate::vault::workspace_path(workspace).is_none() {
        return Err(no("workspace_not_found", 404, "that workspace was deleted meanwhile, so nothing was granted"));
    }
    Ok(())
}

/// The workspaces with compute on that `node`, new here, can't be granted to
/// yet: a share of theirs taken away earlier is still in the vault. Asked
/// under the lock, before k2.db is locked for the grants.
pub(crate) fn not_yet(node: &str) -> Vec<String> {
    let on = k2_core::compute::access::workspaces_switched_on(&k2_core::db::shared().lock());
    on.into_iter().filter(|w| before_grant(w, Some(node)).is_err()).collect()
}

/// The vault was replaced by an older one: the shares with compute jobs it
/// holds are there again, whatever was taken away since. One sentence for
/// the person who did it, with the commands that list them; `None`: it holds
/// none.
pub(crate) fn came_back(vault: &k2_vault::LocalVault) -> Option<String> {
    let of = vault.compute_share_workspaces().ok()?;
    let n: usize = of.values().sum();
    if n == 0 {
        return None;
    }
    let lists: Vec<String> = of.keys().take(8).map(|w| format!("{CLI_NAME} compute secrets --workspace {}", crate::vault::workspace_label(w))).collect();
    Some(format!(
        "{} secrets with compute machines came back with this vault, also any that was taken away after it was made. Look through them and remove what shouldn't be there: {}{}",
        if n == 1 { "1 share of".to_string() } else { format!("{n} shares of") },
        lists.join("; "),
        if of.len() > lists.len() { format!("; and {} more workspaces", of.len() - lists.len()) } else { String::new() }
    ))
}

/// Before a secret is shared with `workspace`'s jobs, the same.
pub(crate) fn before_share(workspace: &str) -> Result<(), VaultError> {
    settled(workspace, None).map_err(|why| {
        let r = left(why);
        VaultError::new(LEFT, r.status, r.hint)
    })
}

/// Delete a workspace (`delete` does it in k2.db): its node grants and its
/// jobs' shares go with it, or the answer says that they are still there.
pub(crate) fn delete_workspace<T>(id: &str, by: &str, delete: impl FnOnce() -> Result<T, String>) -> Result<(T, Left), String> {
    take(&Mark::workspace(id, by), || {
        let v = delete()?;
        let db = k2_core::db::shared();
        k2_core::compute::access::forget_workspace(&db.lock(), id)?;
        Ok(v)
    })
    .map(|(v, shares)| (v, still_there(shares)))
}

/// A new machine's confirm names the workspaces it wasn't granted to.
pub(crate) fn say_not_yet(out: &mut serde_json::Value, not_yet: &[String]) {
    if !not_yet.is_empty() {
        let who: Vec<String> = not_yet.iter().map(|w| crate::vault::workspace_label(w)).collect();
        out["notGranted"] = who.clone().into();
        out["notGrantedWhy"] = format!("secrets taken from {} are still to be removed from the vault: open it ({CLI_NAME} vault open), then grant the machine", who.join(", ")).into();
    }
}

// ── `POST /cli/compute/grants/revoke` ────────────────────────────────

/// What a take-away tells the person about the shares: nothing when there
/// were none.
pub(crate) fn say(out: &mut serde_json::Value, shares: Result<Vec<String>, VaultError>) {
    match shares {
        Ok(names) if names.is_empty() => {}
        Ok(names) => {
            out["note"] = format!(
                "queued and running jobs keep going, but one that still waits for a secret is refused; new runs are refused. Its jobs there no longer get {}; only sharing it again brings that back",
                names.join(", ")
            )
            .into();
            out["secretsRemoved"] = names.into();
        }
        Err(e) if e.code == NOT_NOTED => {
            out["note"] = format!("queued and running jobs keep going; new runs are refused. {}", e.hint).into();
            out["secretsLeft"] = e.code.into();
        }
        Err(e) => {
            out["note"] = format!(
                "queued and running jobs keep going; new runs are refused. The vault can't be changed now ({}): secrets shared with its jobs there are removed as soon as it opens, and nothing is granted there before that",
                e.code
            )
            .into();
            out["secretsLeft"] = e.code.into();
        }
    }
}

pub(crate) fn grant_revoke(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<serde_json::Value> {
    admin_or_manager(who, mgr)?;
    let v = json_body(body)?;
    let n = node_or_404(s(&v, "node"))?;
    let ws = grant_target_ws(who, s(&v, "workspace"), mgr)?;
    let (removed, shares) = take(&Mark::node_of(&n, &ws.id, &who.label()), || -> R<bool> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let removed = store::revoke_grant(&conn, &n.id, &ws.id).map_err(|e| no("internal", 500, e))?;
        store::record_event(&conn, &who.label(), "grant_revoke", Some(&n.id), Some(&ws.id), None, serde_json::json!({"removed": removed}));
        Ok(removed)
    })?;
    if let Some(m) = mgr {
        crate::compute_manage::audit(m, "revoke", &n.name, &[("for", &ws.handle)]);
    }
    let mut out = serde_json::json!({"ok": true, "removed": removed, "node": n.name, "workspace": ws.handle,
        "note": "queued and running jobs keep going; new runs are refused"});
    say(&mut out, shares);
    Ok(out)
}

// ── `POST /cli/compute/nodes/rename` ─────────────────────────────────

pub(crate) fn node_rename(who: &Who, body: &[u8], mgr: Option<&Manager>) -> R<serde_json::Value> {
    admin_or_manager(who, mgr)?;
    let v = json_body(body)?;
    let n = node_or_404(s(&v, "node"))?;
    let name = s(&v, "name").ok_or_else(|| no(k2_core::compute::codes::BAD_REQUEST, 400, "pass the new name"))?;
    if !k2_core::compute::enroll::valid_name(name) {
        return Err(no(k2_core::compute::codes::BAD_REQUEST, 400, "node names are 1–32 of a-z, 0-9 and '-'"));
    }
    // No name moves while a secret is being shared with one.
    let _lock = hold();
    let db = k2_core::db::shared();
    let conn = db.lock();
    // As it is now: it may have been removed or renamed meanwhile.
    let n = store::node_by_id(&conn, &n.id)
        .filter(|n| n.state != "revoked")
        .ok_or_else(|| no("not_found", 404, format!("'{}' was removed meanwhile, so nothing was renamed", n.name)))?;
    if name != n.name && !store::name_free(&conn, name) {
        return Err(no("name_taken", 409, format!("'{name}' is taken")));
    }
    store::rename_node(&conn, &n.id, name).map_err(|e| no("internal", 500, e))?;
    store::record_event(&conn, &who.label(), "rename", Some(&n.id), None, None, serde_json::json!({"from": n.name, "to": name}));
    drop(conn);
    if let Some(m) = mgr {
        crate::compute_manage::audit(m, "node-rename", &n.name, &[("to", name)]);
    }
    Ok(serde_json::json!({"ok": true, "node": name}))
}

#[cfg(test)]
#[path = "compute_node_taken_tests.rs"]
pub(crate) mod tests;
