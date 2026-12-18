//! "Desktop mode" (0363, experimental): the routes for each workspace's
//! shared desktop layout. The store and its rules are
//! `k2_core::workspace_desktop`; this checks the request and announces a
//! change.
//!
//! - `GET  /cli/workspace-layouts/desktop/load?project_id=&workspace_id=`
//!   → `{ state, revision }`
//! - `GET  /cli/workspace-layouts/desktop/load-all`
//!   → `[{ projectId, workspaceId, state, revision }]` (Overview)
//! - `POST /cli/workspace-layouts/desktop/op`
//!   `{ projectId, workspaceId, ops: [...] }` → `{ state, revision, changed }`;
//!   a change emits `desktop_changed` to the workspace's clients.
//!
//! They sit under `/cli/workspace-layouts/`, so the dispatcher's existing
//! arm for that prefix carries them (with its token check, which refuses an
//! agent's passport: agents never move windows). Member floor, as for the
//! tab layout. A GET to `op` is 405 (`misc_routes`).
//!
//! Checks before the store: the body at most [`BODY_MAX`] bytes (413);
//! the project must exist (404); the workspace id non-empty and at most
//! [`k2_core::workspace_desktop::ID_BYTES`] bytes (400); the op list at
//! most `MAX_OPS` (400). The store refuses bad ids, bad rects, too many
//! windows and a state over 32 KiB, each with 400 and nothing written.

use std::collections::HashMap;

use serde::Deserialize;

use crate::cli_response::CliResponse;
use k2_core::workspace_desktop as wd;

/// Largest `op` body.
pub const BODY_MAX: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpBody {
    project_id: String,
    workspace_id: String,
    ops: Vec<wd::DesktopOp>,
}

fn json(v: serde_json::Value) -> CliResponse {
    CliResponse::ok_json(v.to_string())
}

fn too_large(len: usize) -> CliResponse {
    CliResponse {
        status: "413 Payload Too Large",
        content_type: "application/json",
        body: serde_json::json!({ "error": "body_too_large", "max": BODY_MAX, "got": len }).to_string(),
    }
}

fn project_not_found(project_id: &str) -> CliResponse {
    CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({ "error": "project_not_found", "projectId": project_id }).to_string(),
    }
}

/// The project's path, or None when there is no such project.
fn project_path(project_id: &str) -> Option<String> {
    if project_id.is_empty() {
        return None;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::Project::get(&conn, project_id).ok().map(|p| p.path)
}

fn workspace_ok(workspace_id: &str) -> bool {
    !workspace_id.is_empty() && workspace_id.len() <= wd::ID_BYTES && !workspace_id.chars().any(char::is_control)
}

fn state_value(state: &wd::DesktopState) -> serde_json::Value {
    serde_json::to_value(state).unwrap_or_else(|_| serde_json::json!({ "v": wd::STATE_VERSION, "windows": {}, "dockPinned": false }))
}

/// `GET /cli/workspace-layouts/desktop/load`.
pub fn handle_load(params: &HashMap<String, String>) -> CliResponse {
    let project_id = params.get("project_id").map(String::as_str).unwrap_or("");
    let workspace_id = params.get("workspace_id").map(String::as_str).unwrap_or("");
    if !workspace_ok(workspace_id) {
        return CliResponse::bad_request("Missing or bad 'workspace_id' parameter");
    }
    if project_path(project_id).is_none() {
        return project_not_found(project_id);
    }
    match wd::load(project_id, workspace_id) {
        Ok((state, revision)) => json(serde_json::json!({ "state": state_value(&state), "revision": revision })),
        Err(e) => CliResponse::internal_error(e),
    }
}

/// `GET /cli/workspace-layouts/desktop/load-all`.
pub fn handle_load_all() -> CliResponse {
    match wd::load_all() {
        Ok(rows) => json(serde_json::Value::Array(
            rows.into_iter()
                .map(|(p, w, s, r)| serde_json::json!({ "projectId": p, "workspaceId": w, "state": state_value(&s), "revision": r }))
                .collect(),
        )),
        Err(e) => CliResponse::internal_error(e),
    }
}

/// `POST /cli/workspace-layouts/desktop/op`.
pub fn handle_op(body: &[u8]) -> CliResponse {
    if body.len() > BODY_MAX {
        return too_large(body.len());
    }
    let b: OpBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return CliResponse::bad_request(format!("invalid desktop op body: {e}")),
    };
    if !workspace_ok(&b.workspace_id) {
        return CliResponse::bad_request("Missing or bad 'workspaceId'");
    }
    if b.ops.len() > wd::MAX_OPS {
        return CliResponse::bad_request(wd::DesktopError::TooManyOps(b.ops.len()));
    }
    let Some(workspace_path) = project_path(&b.project_id) else {
        return project_not_found(&b.project_id);
    };
    match wd::apply(&b.project_id, &b.workspace_id, &b.ops) {
        Ok(applied) => {
            let state = state_value(&applied.state);
            if applied.changed {
                let _ = crate::session_events::emit(crate::session_events::SessionEvent::DesktopChanged {
                    workspace_path,
                    project: b.project_id.clone(),
                    workspace: b.workspace_id.clone(),
                    revision: applied.revision,
                    state: state.clone(),
                });
            }
            json(serde_json::json!({ "state": state, "revision": applied.revision, "changed": applied.changed }))
        }
        Err(wd::DesktopError::Db(e)) => CliResponse::internal_error(e),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[cfg(test)]
#[path = "workspace_desktop_routes_tests.rs"]
mod tests;
