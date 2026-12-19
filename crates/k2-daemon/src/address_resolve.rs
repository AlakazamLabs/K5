//! Which agent does a first-arg name mean (prd-retire-agent-v1 S1
//! §3.7).
//!
//! Order, for `k2 msg`, the tray, `k2 thread` and `k2 connections add`:
//!
//! 1. `name::host`: exact, federated.
//! 2. A path, id, handle or alias, exact: the local workspace, **a retired
//!    one included** (that is how `k2 msg support-desk` gets the forwarding
//!    answer).
//! 3. A display name (then a unique folder basename). Candidates are the
//!    live local workspaces whose name matches (a retired one never does:
//!    `k2_core::workspace::handle::resolve_workspace_token` skips them) and
//!    the caller's federated connections whose display name matches,
//!    ignoring case (with no caller workspace, the owner's shell: every
//!    federated connection on this server). Exactly one candidate resolves;
//!    two or more refuse with `ambiguous_name`, listing every candidate's
//!    full address, even when all are live.
//!
//! A bare name that resolves to a federated connection is answered
//! `resolved_remote` with the address: the CLI shows it and sends through
//! the federated path. That is resolution the caller can see, never
//! forwarding.

use k2_core::workspace::handle::{resolve_workspace_token_via, TokenMatch, WorkspaceTokenResolve};
use serde_json::json;

use crate::cli_response::CliResponse;

/// What a first-arg name means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// A local workspace (live or retired).
    Local { path: String, project_id: String },
    /// A federated `agent::host` (typed, or one display-name match).
    Remote { addr: String },
    /// Two or more candidates: every full address, sorted.
    Ambiguous { candidates: Vec<String> },
    /// A retired handle (0159: its workspace was removed).
    RemovedHandle { handle: String },
    Miss,
}

/// The federated connections whose display name is `name` (NOCASE), as
/// `agent::host`: the caller workspace's, or every one on this server when
/// there is no caller workspace. Rows bound before 0141 (no display name)
/// never match a display name.
pub fn remote_candidates(conn: &rusqlite::Connection, caller_ws: Option<&str>, name: &str) -> Vec<String> {
    let name = name.trim();
    if name.is_empty() {
        return Vec::new();
    }
    let sql = "SELECT agent, host FROM workspace_remote_connections \
               WHERE remote_display_name IS NOT NULL AND TRIM(remote_display_name) != '' \
               AND remote_display_name = ?1 COLLATE NOCASE AND (?2 IS NULL OR source_project_id = ?2)";
    let Ok(mut stmt) = conn.prepare(sql) else { return Vec::new() };
    let rows = stmt
        .query_map(rusqlite::params![name, caller_ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map(|it| it.flatten().collect::<Vec<_>>())
        .unwrap_or_default();
    let mut out: Vec<String> = rows
        .into_iter()
        .filter_map(|(agent, host)| k2_core::connections::normalize_remote_addr(&format!("{agent}::{host}")).ok())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The handle (else the path) of each local path, as an address.
fn local_addresses(conn: &rusqlite::Connection, paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .map(|p| {
            k2_core::workspace::handle::project_handle_for_path(conn, p)
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| p.clone())
        })
        .collect()
}

/// What a caller may see when a name is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// The owner token or an Admin/Owner login: every local workspace and
    /// every federated connection on this server.
    All,
    /// The owner token or an Admin/Owner login asking for one workspace
    /// (`from=`): every local workspace and that workspace's connections.
    From(String),
    /// An agent (passport or shell tab) in this workspace: itself, the
    /// local workspaces it is connected to, and its own federated
    /// connections. Anything else is answered as if unknown.
    Agent(String),
    /// A Member or Voice & Chat login: local workspaces only, no
    /// workspace's federated connections.
    Member,
}

impl Reach {
    /// An agent's workspace, else the caller's kind from the request.
    pub fn of(params: &std::collections::HashMap<String, String>, caller_ws: Option<&str>) -> Reach {
        match caller_ws.map(str::trim).filter(|w| !w.is_empty()) {
            Some(ws) => Reach::Agent(ws.to_string()),
            None if crate::fs_scope::scoped_login_in(params).is_some() => Reach::Member,
            None => Reach::All,
        }
    }

    /// Whose federated connections count: `Some(None)` every one,
    /// `Some(Some(ws))` that workspace's, `None` none.
    fn remote_scope(&self) -> Option<Option<&str>> {
        match self {
            Reach::All => Some(None),
            Reach::From(ws) | Reach::Agent(ws) => Some(Some(ws.as_str())),
            Reach::Member => None,
        }
    }

    /// [`Self::sees_local`] on the shared database.
    pub fn sees(&self, project_id: &str) -> bool {
        let db = k2_core::db::shared();
        let conn = db.lock();
        self.sees_local(&conn, project_id)
    }

    /// May this caller see local workspace `project_id`?
    fn sees_local(&self, conn: &rusqlite::Connection, project_id: &str) -> bool {
        match self {
            Reach::Agent(ws) => {
                ws == project_id
                    || conn
                        .query_row(
                            "SELECT 1 FROM workspace_relations \
                             WHERE (source_project_id = ?1 AND target_project_id = ?2) \
                                OR (source_project_id = ?2 AND target_project_id = ?1) LIMIT 1",
                            rusqlite::params![ws, project_id],
                            |_| Ok(()),
                        )
                        .is_ok()
            }
            Reach::All | Reach::From(_) | Reach::Member => true,
        }
    }
}

/// The project id of a local address (a handle or a path).
fn local_id(conn: &rusqlite::Connection, addr: &str) -> Option<String> {
    conn.query_row(
        "SELECT id FROM projects WHERE handle = ?1 OR path = ?1 OR id = ?1 LIMIT 1",
        rusqlite::params![addr],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Resolve `token` for a caller in workspace `caller_ws` (`None`: the
/// owner's shell or an Admin/Owner login). See [`resolve_for`].
pub fn resolve(caller_ws: Option<&str>, token: &str) -> Resolved {
    let reach = match caller_ws.map(str::trim).filter(|w| !w.is_empty()) {
        Some(ws) => Reach::Agent(ws.to_string()),
        None => Reach::All,
    };
    resolve_for(&reach, token)
}

/// Resolve `token` as `reach` may see it. For a display or folder name, a
/// local workspace the caller may not see is never a candidate (an agent's
/// lookup never lists a workspace it isn't connected to); with no candidate
/// left the answer is [`Resolved::Miss`], as for an unknown name. An exact
/// path, id, handle or alias is that workspace: the caller's route gates it
/// (`/cli/address/resolve` answers `miss`).
pub fn resolve_for(reach: &Reach, token: &str) -> Resolved {
    let token = token.trim();
    if token.is_empty() {
        return Resolved::Miss;
    }
    if token.contains("::") {
        return match k2_core::connections::normalize_remote_addr(token) {
            Ok(addr) => Resolved::Remote { addr },
            Err(_) => Resolved::Miss,
        };
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let remote = |conn: &rusqlite::Connection| match reach.remote_scope() {
        Some(scope) => remote_candidates(conn, scope, token),
        None => Vec::new(),
    };
    let (found, how) = resolve_workspace_token_via(&conn, token);
    let by_name = matches!(how, Some(TokenMatch::Name | TokenMatch::Basename));
    // The one answer for a set of candidates: none is unknown, one
    // resolves, more are ambiguous.
    let pick = |conn: &rusqlite::Connection, local: Vec<(String, String)>, remote: Vec<String>| -> Resolved {
        if local.is_empty() && remote.len() == 1 {
            return Resolved::Remote { addr: remote.into_iter().next().unwrap_or_default() };
        }
        if local.len() == 1 && remote.is_empty() {
            let (path, project_id) = local.into_iter().next().unwrap_or_default();
            return Resolved::Local { path, project_id };
        }
        if local.is_empty() && remote.is_empty() {
            return Resolved::Miss;
        }
        let paths: Vec<String> = local.into_iter().map(|(p, _)| p).collect();
        let mut candidates = local_addresses(conn, &paths);
        candidates.extend(remote);
        candidates.sort();
        candidates.dedup();
        Resolved::Ambiguous { candidates }
    };
    match found {
        WorkspaceTokenResolve::Found { path } => {
            let Some(project_id) = k2_core::workspace::agent_identity::resolve_project_id(&conn, &path) else {
                return Resolved::Miss;
            };
            if !by_name {
                // Exact (a path, id, handle or alias): that workspace, never
                // ambiguous; the route's own gates (connection, retired)
                // answer for it. [`handle_resolve`] says `miss` to an agent
                // that may not see it.
                return Resolved::Local { path, project_id };
            }
            let local: Vec<(String, String)> =
                if reach.sees_local(&conn, &project_id) { vec![(path, project_id)] } else { Vec::new() };
            let remote = remote(&conn);
            pick(&conn, local, remote)
        }
        WorkspaceTokenResolve::Ambiguous { handles } => {
            let local: Vec<(String, String)> = handles
                .iter()
                .filter_map(|h| {
                    let id = local_id(&conn, h)?;
                    let path: String = conn
                        .query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![id], |r| r.get(0))
                        .ok()?;
                    reach.sees_local(&conn, &id).then_some((path, id))
                })
                .collect();
            let remote = remote(&conn);
            pick(&conn, local, remote)
        }
        WorkspaceTokenResolve::Retired { handle } => Resolved::RemovedHandle { handle },
        WorkspaceTokenResolve::Miss => {
            let remote = remote(&conn);
            pick(&conn, Vec::new(), remote)
        }
    }
}

/// The 409 `ambiguous_name` answer.
pub fn ambiguous_response(token: &str, candidates: &[String]) -> CliResponse {
    let name: String = token.chars().filter(|c| !c.is_control()).take(120).collect();
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({
            "success": false,
            "ok": false,
            "reason": "ambiguous_name",
            "candidates": candidates,
            "error": {
                "code": "ambiguous_name",
                "hint": format!(
                    "'{name}' names more than one agent: {}. Send to the full address.",
                    candidates.join(", ")
                ),
            },
        })
        .to_string(),
    }
}

/// The `resolved_remote` answer (nothing was sent).
pub fn resolved_remote_response(token: &str, addr: &str) -> CliResponse {
    let name: String = token.chars().filter(|c| !c.is_control()).take(120).collect();
    CliResponse::ok_json(
        json!({
            "success": false,
            "reason": "resolved_remote",
            "addr": addr,
            "name": name,
            "hint": format!("\"{name}\" is {addr} (another server): nothing was sent here; send to {addr}."),
        })
        .to_string(),
    )
}

/// `GET /cli/address/resolve?q=<name>[&from=<workspace>]`: what a name
/// means for the caller. A passport or shell tab sees only what its
/// workspace may reach (an unconnected workspace is `miss`, as an unknown
/// name); `from` is honored only for the owner token and Admin/Owner
/// logins; a Member login reads no workspace's federated connections.
pub fn handle_resolve(params: &std::collections::HashMap<String, String>, caller_ws: Option<&str>) -> CliResponse {
    let q = params.get("q").map(String::as_str).unwrap_or("").trim().to_string();
    if q.is_empty() {
        return CliResponse::bad_request("missing 'q' (a name or address)");
    }
    let reach = match Reach::of(params, caller_ws) {
        Reach::All => params
            .get("from")
            .map(String::as_str)
            .filter(|f| !f.trim().is_empty())
            .and_then(crate::sidecar_routes::workspace_by_token)
            .map(|w| Reach::From(w.id))
            .unwrap_or(Reach::All),
        r => r,
    };
    let body = match resolve_for(&reach, &q) {
        Resolved::Local { project_id, .. } if !reach.sees(&project_id) => json!({ "ok": true, "kind": "miss" }),
        Resolved::Local { project_id, .. } => {
            let handle = crate::retire_guard::handle_of(&project_id);
            json!({ "ok": true, "kind": "local", "addr": handle, "retired": k2_core::agent_retirement::is_retired(&project_id) })
        }
        Resolved::Remote { addr } => json!({ "ok": true, "kind": "remote", "addr": addr }),
        Resolved::Ambiguous { candidates } => return ambiguous_response(&q, &candidates),
        Resolved::RemovedHandle { handle } => json!({ "ok": true, "kind": "removed", "addr": handle }),
        Resolved::Miss => json!({ "ok": true, "kind": "miss" }),
    };
    CliResponse::ok_json(body.to_string())
}

#[cfg(test)]
#[path = "address_resolve_tests.rs"]
mod tests;
