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
//! The two GETs ride the generic GET door; `op` has its own dispatcher arm
//! ([`serve_op`]), ahead of the Unit-4 `/cli/workspace-layouts/` arm, with
//! the same token check (which refuses an agent's passport: agents never
//! move windows). Member floor, as for the tab layout. A GET to `op` is 405
//! (`misc_routes`).
//!
//! Checks before the store: the body at most [`BODY_MAX`] bytes, refused
//! from its `Content-Length` before it is read (413); the project must
//! exist (404); the workspace id non-empty and at most
//! [`k2_core::workspace_desktop::ID_BYTES`] bytes (400); the op list at
//! most `MAX_OPS` (400); a login below Admin names no tab it may not see
//! (403, `session_origin::desktop_op_gate`). The store refuses a workspace
//! the project doesn't have (404), a project whose Desktop mode is off
//! (409 `desktop_mode_off`), a stored state from a newer version (409
//! `desktop_state_newer`), bad ids, bad rects, too many windows or
//! desktops and a state over 32 KiB (400), each with nothing written.
//!
//! The same floor on what is read: a login below Admin never sees another
//! person's shell tab's window in `load`, `load-all`
//! (`session_origin::filter_listing`), an op's answer or the
//! `desktop_changed` frame (`session_origin::member_view`), nor a tab
//! window no saved tab layout holds yet unless it placed that window
//! itself (`session_origin::DesktopFloor`: fail closed until the layout
//! save lands).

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

fn refused(status: &'static str, code: &str, e: &wd::DesktopError) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "error": code, "message": e.to_string() }).to_string(),
    }
}

/// The project's path, or None when there is no such project.
fn project_path(project_id: &str) -> Option<String> {
    if project_id.is_empty() {
        return None;
    }
    k2_core::db::read(|conn| k2_core::db::schema::Project::get(conn, project_id).ok().map(|p| p.path))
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

/// The dispatcher's arm for `POST /cli/workspace-layouts/desktop/op`: the
/// owner token or a login (as the Unit-4 arm), the body refused over
/// [`BODY_MAX`] before it is read (413, and the connection closes), then
/// [`handle_op`] off the async worker. True: the dispatcher ends the
/// connection.
pub(crate) async fn serve_op(stream: &mut tokio::net::TcpStream, buf: &mut [u8], query: &str, owner_token: &str) -> bool {
    use crate::routes::http;
    if crate::db_routes::refuse_without_token(stream, buf, query, owner_token).await {
        return true;
    }
    let body = match http::read_post_body_capped(stream, buf, BODY_MAX).await {
        Ok(body) => body,
        Err(big) => {
            let r = too_large(big.declared.unwrap_or(big.read));
            http::refuse_body_too_large(stream, &big, r.status, r.content_type, &r.body).await;
            return true;
        }
    };
    let member = crate::session_origin::below_admin_login(http::extract_token(query));
    let r = crate::rt::spawn_blocking(move || handle_op(&body, member.as_deref()))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

/// `POST /cli/workspace-layouts/desktop/op`. `member`: the login below
/// Admin asking, if it is one (the shell-tab floor applies).
pub fn handle_op(body: &[u8], member: Option<&str>) -> CliResponse {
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
    // The saved tab layouts are read once for the gate and the answer.
    let floor = member.map(crate::session_origin::DesktopFloor::read);
    if let Some(f) = &floor {
        if let Some(r) = crate::session_origin::desktop_op_gate(f, b.ops.iter().filter_map(wd::DesktopOp::id)) {
            return r;
        }
    }
    match wd::apply(&b.project_id, &b.workspace_id, &b.ops) {
        Ok(applied) => {
            crate::session_origin::note_desktop_ops(floor.as_ref(), &b.project_id, &b.workspace_id, &b.ops);
            let state = state_value(&applied.state);
            // The asker's answer leaves out what it may not see, but keeps
            // the windows its own ops named; the event carries it all and
            // each socket's view is cut to its login.
            let mut answer = state.clone();
            if let Some(f) = &floor {
                let named: Vec<&str> = b.ops.iter().filter_map(wd::DesktopOp::id).collect();
                f.strip(&b.project_id, &b.workspace_id, &mut answer, &named);
            }
            if applied.changed {
                let _ = crate::session_events::emit(crate::session_events::SessionEvent::DesktopChanged {
                    workspace_path,
                    project: b.project_id.clone(),
                    workspace: b.workspace_id.clone(),
                    revision: applied.revision,
                    state,
                });
            }
            json(serde_json::json!({ "state": answer, "revision": applied.revision, "changed": applied.changed }))
        }
        Err(wd::DesktopError::Db(e)) => CliResponse::internal_error(e),
        Err(wd::DesktopError::NoProject) => project_not_found(&b.project_id),
        Err(e @ wd::DesktopError::NoWorkspace) => refused("404 Not Found", "workspace_not_found", &e),
        Err(e @ wd::DesktopError::ModeOff) => refused("409 Conflict", "desktop_mode_off", &e),
        Err(e @ wd::DesktopError::NewerState) => refused("409 Conflict", "desktop_state_newer", &e),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[cfg(test)]
#[path = "workspace_desktop_routes_tests.rs"]
mod tests;
