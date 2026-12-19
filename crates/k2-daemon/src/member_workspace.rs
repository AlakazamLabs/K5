//! Which workspaces a Member login changes (0.47.7): its own.
//!
//! **Own.** A workspace is a login's own when the hire record names that
//! login as its hirer, or names an agent whose workspace is the login's own
//! ([`k2_core::admin_agent::hired_by_login_with`]). Members still reach
//! every agent through messages, files and Threads; what they change on the
//! workspace itself (its row, its place on the Active bar, its picture, its
//! order, its worktree rows) is their own workspaces' only.
//!
//! **Who it holds.** A live Connect login below Admin
//! ([`crate::session_origin::below_admin_login`]). The owner token, Owner
//! and Admin logins, agent passports, App passes and every other
//! credential pass through untouched: their own gates decide, as before.
//!
//! **The answer.** A workspace by id that isn't the login's own answers
//! exactly as one that doesn't exist: 404 `workspace_not_found`. A folder
//! (`path`) that is another login's registered workspace answers exactly
//! as a folder that isn't registered: the files gate's 403
//! (`fs_scope::Category::RegisterWorkspace`).
//!
//! **Every route is classified.** [`RULES`] names each POST route under
//! `/cli/projects/` and `/cli/workspaces/`; a test fails when the route
//! table holds one it doesn't.

use crate::cli_response::CliResponse;
use serde_json::Value;

/// What a route's body names, and how the login must hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Names {
    /// One workspace by id under this key.
    Project(&'static str),
    /// Workspaces by id, every one of them, under this key (an array).
    Projects(&'static str),
    /// One worktree row (`workspaces.id`) under this key: its workspace.
    Worktree(&'static str),
    /// A folder under this key: the registered workspace there.
    Folder(&'static str),
    /// Not held here: it changes nothing of one workspace's, or every
    /// login may (opening an agent keeps its chat on the Active bar), or
    /// another gate refuses a login below Admin already (the files gate).
    Open,
}

/// Every POST route under `/cli/projects/` and `/cli/workspaces/`, and
/// what a login below Admin must own for it.
pub const RULES: &[(&str, Names)] = &[
    // Opening or using an agent: every agent is a Member's to use.
    ("/cli/projects/activate", Names::Open),
    ("/cli/projects/touch-interaction", Names::Open),
    // Folders: the files gate admits only a registered folder for these.
    ("/cli/projects/add-from-path", Names::Folder("path")),
    ("/cli/projects/add-without-git", Names::Folder("path")),
    ("/cli/projects/create", Names::Folder("path")),
    ("/cli/projects/init-git-and-open", Names::Folder("path")),
    // One workspace by id.
    ("/cli/projects/clear-icon", Names::Project("projectId")),
    ("/cli/projects/delete", Names::Project("id")),
    ("/cli/projects/detect-icon", Names::Project("projectId")),
    ("/cli/projects/dismiss", Names::Project("projectId")),
    ("/cli/projects/enable-worktrees", Names::Project("projectId")),
    ("/cli/projects/pin", Names::Project("projectId")),
    ("/cli/projects/set-icon", Names::Project("projectId")),
    ("/cli/projects/touch-interaction-clear", Names::Project("id")),
    ("/cli/projects/update", Names::Project("id")),
    // The order of the list: every workspace it names.
    ("/cli/projects/reorder", Names::Projects("ids")),
    // A program on the server (the files gate: Admin), and the server's
    // editor cache (no workspace).
    ("/cli/projects/open-in-editor", Names::Open),
    ("/cli/projects/open-in-finder", Names::Open),
    ("/cli/projects/open-in-terminal", Names::Open),
    ("/cli/projects/refresh-editors", Names::Open),
    // Worktree rows.
    ("/cli/workspaces/create", Names::Project("projectId")),
    ("/cli/workspaces/delete", Names::Worktree("id")),
    ("/cli/workspaces/set-nav-visible", Names::Worktree("id")),
];

/// The rule for `path`; `None`: not a route this module classifies.
pub fn rule(path: &str) -> Option<Names> {
    RULES.iter().find(|(p, _)| *p == path).map(|(_, n)| *n)
}

/// May login `user` change workspace `project_id`? Only one that exists
/// and is its own.
pub fn may_change(user: &str, project_id: &str) -> bool {
    let id = project_id.trim();
    if id.is_empty() {
        return false;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let exists = conn
        .query_row("SELECT 1 FROM projects WHERE id = ?1", rusqlite::params![id], |_| Ok(()))
        .is_ok();
    exists && k2_core::admin_agent::hired_by_login_with(&conn, user, id)
}

/// The workspace a worktree row belongs to.
fn worktree_project(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT project_id FROM workspaces WHERE id = ?1", rusqlite::params![id.trim()], |r| r.get::<_, String>(0))
        .ok()
}

/// The registered workspaces whose folder is `raw` (links resolved).
fn projects_at(raw: &str) -> Vec<String> {
    let Ok(real) = dunce::canonicalize(raw.trim()) else { return Vec::new() };
    let rows: Vec<(String, String)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Ok(mut st) = conn.prepare("SELECT id, path FROM projects") else { return Vec::new() };
        let Ok(found) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) else { return Vec::new() };
        found.flatten().collect()
    };
    rows.into_iter().filter(|(_, p)| dunce::canonicalize(p).is_ok_and(|c| c == real)).map(|(id, _)| id).collect()
}

/// The answer for a workspace the login may not change: the same as for
/// one that doesn't exist.
pub fn not_found() -> CliResponse {
    CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({ "error": "workspace not found", "code": "workspace_not_found" }).to_string(),
    }
}

/// The floor for a POST under `/cli/projects/` or `/cli/workspaces/`
/// before its handler runs: `Some` is the refusal for a login below Admin
/// naming a workspace that isn't its own. A body the handler can't read
/// (no such key, not a string) goes on to the handler's own 400.
pub fn gate(path: &str, token: Option<&str>, body: &[u8]) -> Option<CliResponse> {
    let names = rule(path)?;
    if names == Names::Open {
        return None;
    }
    let user = crate::session_origin::below_admin_login(token)?;
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let ok = match names {
        Names::Open => true,
        Names::Project(k) => match v.get(k).and_then(Value::as_str) {
            Some(id) => may_change(&user, id),
            None => true,
        },
        Names::Projects(k) => match v.get(k).and_then(Value::as_array) {
            Some(ids) => ids.iter().all(|id| id.as_str().is_some_and(|id| may_change(&user, id))),
            None => true,
        },
        Names::Worktree(k) => match v.get(k).and_then(Value::as_str) {
            Some(id) => worktree_project(id).is_some_and(|p| may_change(&user, &p)),
            None => true,
        },
        Names::Folder(k) => {
            let ids = projects_at(v.get(k).and_then(Value::as_str)?);
            let theirs = ids.iter().any(|p| !may_change(&user, p));
            return theirs.then(|| crate::fs_scope::refusal(crate::fs_scope::Category::RegisterWorkspace));
        }
    };
    (!ok).then(not_found)
}

#[cfg(test)]
#[path = "member_workspace_tests.rs"]
mod tests;
