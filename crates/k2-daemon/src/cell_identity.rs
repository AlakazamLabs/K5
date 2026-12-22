//! Spawn-time cell identity env (K2_CELL / K2_SIDECAR_NAME / K2_PRIMARY /
//! K2_SESSION_ID). Identity is env + `k2 whoami` — never a spawn prompt.
//!
//! `K2_SESSION_ID` prefers the **provider conversation id** (claude
//! `--resume` uuid / `workspace_tab_sessions.session_id`). The daemon
//! PTY id stays what `sessions live` / inject use.

use std::collections::HashMap;

use k2_core::session::SessionId;
use k2_core::workspace_session_handles::{
    conversation_key_for, ensure_sidecar_handle, format_address, handle_for_session,
    heartbeat_name, is_canonical_agent_name, is_harness_command, is_heartbeat_agent_name,
    is_sidecar_harness, workspace_address_name,
};

use crate::cli_response::CliResponse;
use crate::session_lookup;
use k2_core::cli_name;

/// Kind of cell we are about to spawn. Blank shells / file tabs are
/// `None` — do not set identity env.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellKind {
    Canonical,
    Sidecar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellIdentity {
    pub cell: CellKind,
    pub sidecar_name: Option<String>,
    pub primary: String,
    /// Provider conversation id when known; else daemon PTY id.
    pub session_id: String,
    /// A heartbeat's run (its lane `<project_id>:hb:<name>`): the name. It
    /// is the agent (canonical) but not the agent's main session.
    pub heartbeat: Option<String>,
}

/// A heartbeat's name for its run, in the env (`K2_HEARTBEAT`); absent in
/// every other session.
pub const HEARTBEAT_ENV: &str = "K2_HEARTBEAT";

/// Apply identity env. Sidecar spawn MUST set `K2_CELL=sidecar`.
/// Canonical sets `K2_CELL=canonical` and does **not** set
/// `K2_SIDECAR_NAME`. Never injects PTY bytes.
pub fn apply_cell_identity_env(env: &mut HashMap<String, String>, identity: &CellIdentity) {
    match identity.cell {
        CellKind::Canonical => {
            env.insert("K2_CELL".to_string(), "canonical".to_string());
            env.remove("K2_SIDECAR_NAME");
            match identity.heartbeat.as_deref() {
                Some(name) => env.insert(HEARTBEAT_ENV.to_string(), name.to_string()),
                None => env.remove(HEARTBEAT_ENV),
            };
        }
        CellKind::Sidecar => {
            env.insert("K2_CELL".to_string(), "sidecar".to_string());
            env.remove(HEARTBEAT_ENV);
            if let Some(name) = identity.sidecar_name.as_deref() {
                env.insert("K2_SIDECAR_NAME".to_string(), name.to_string());
            }
        }
    }
    env.insert("K2_PRIMARY".to_string(), identity.primary.clone());
    // Never clobber a host-session / API-curated K2_SESSION_ID (D16).
    if !env.contains_key("K2_API_CELL") {
        env.insert("K2_SESSION_ID".to_string(), identity.session_id.clone());
    }
}

/// Marker so we splice the brief at most once (old wording used
/// `run \`k2 whoami\`` — do not resurrect that; it read as a command).
pub const IDENTITY_BRIEF_MARKER: &str = "K2 cell (this session)";

/// Promote-safe identity fact sheet for Claude/Grok/Pi system append.
/// Same fields as `k2 whoami` — paste, do not instruct. Not a wake protocol.
pub fn identity_system_brief(identity: &CellIdentity) -> String {
    let role = match identity.cell {
        CellKind::Canonical => "canonical",
        CellKind::Sidecar => "sidecar",
    };
    let address = match identity.cell {
        CellKind::Canonical => identity.primary.clone(),
        CellKind::Sidecar => format_address(&identity.primary, identity.sidecar_name.as_deref()),
    };
    let brief = format!(
        "{IDENTITY_BRIEF_MARKER}\n\
         workspace: {}\n\
         role:      {role}\n\
         address:   {address}\n\
         primary:   {}\n\
         session:   {}",
        identity.primary, identity.primary, identity.session_id
    );
    match identity.cell {
        CellKind::Canonical => match identity.heartbeat.as_deref() {
            Some(name) => format!("{brief}\n{}", heartbeat_line(name, &identity.primary, &address)),
            None => brief,
        },
        // S5: a sidecar's address follows its Chats name.
        CellKind::Sidecar => format!("{brief}\n{SIDECAR_ADDRESS_NOTE}"),
    }
}

/// The line that says a session is a heartbeat's run, in its identity
/// brief and in `k2 whoami` (the CLI's two renderers word it the same).
pub fn heartbeat_line(name: &str, agent: &str, address: &str) -> String {
    format!(
        "heartbeat: this is the scheduled run \"{name}\" of {agent}. Messages to {address} reach the agent's main session, not this run. What only the main session may do is refused here."
    )
}

/// One line in a sidecar's identity brief (prd-thread-survives-tab-rename S5).
pub const SIDECAR_ADDRESS_NOTE: &str = concat!("This address can change if the chat is renamed. Old addresses keep working. `", cli_name!(), " whoami` prints the current one.");

/// `args` with each identity brief's text (from its marker on) replaced by
/// its hash, `<brief sha256:…>` (k2_core::pane::launch::brief_hash), for a
/// spawn log line: the brief's text never reaches the daemon's log (S8b).
/// A value that joined a person's own rules to the brief keeps their part.
pub fn redact_brief_in_args(args: &[String]) -> Vec<String> {
    args.iter()
        .map(|a| match a.find(IDENTITY_BRIEF_MARKER) {
            Some(at) => format!("{}<brief sha256:{}>", &a[..at], k2_core::pane::launch::brief_hash(&a[at..])),
            None => a.clone(),
        })
        .collect()
}

/// Flag that can carry the brief. Claude / Pi: `--append-system-prompt`.
/// Grok: `--rules`. Everyone else: None (env + whoami only).
pub fn identity_argv_flag(command: Option<&str>) -> Option<&'static str> {
    identity_argv_flag_for(command, cfg!(windows))
}

/// [`identity_argv_flag`] as on Windows (`windows`) or elsewhere. Windows
/// names a program by a path that may hold spaces and uses `\`, with the
/// program's extension in any case (`C:\Program Files\nodejs\claude.CMD`),
/// maybe in quotes and with its arguments after it
/// ([`windows_program_path`]). Only when that path is not marked (no
/// quotes, no extension) is its first word tried too.
fn identity_argv_flag_for(command: Option<&str>, windows: bool) -> Option<&'static str> {
    let command = command.map(str::trim).filter(|s| !s.is_empty())?;
    let flag = |name: &str| match name {
        "claude" | "pi" => Some("--append-system-prompt"),
        "grok" => Some("--rules"),
        _ => None,
    };
    let first = command.split_whitespace().next().unwrap_or("");
    if windows {
        // A Windows file name is the same in any case.
        let name = |s: &str| k2_core::workspace::provider_resume::windows_program_name(s).to_ascii_lowercase();
        let (path, marked) = windows_program_path(command);
        let named = flag(&name(path));
        return if marked { named } else { named.or_else(|| flag(&name(first))) };
    }
    flag(first.rsplit('/').next().unwrap_or(first))
}

/// The program's path in a Windows command, and whether the command marks
/// it: inside its quotes when it starts with one
/// (`"C:\Program Files\x\claude.cmd" --y`); else the shortest start that
/// ends in a program extension, any case, before a space
/// (`C:\Program Files\x\claude.CMD --y`); else the whole command, not
/// marked.
fn windows_program_path(command: &str) -> (&str, bool) {
    const EXTENSIONS: [&str; 5] = [".exe", ".cmd", ".bat", ".com", ".ps1"];
    if let Some(rest) = command.strip_prefix('"') {
        return (rest.split('"').next().unwrap_or(rest), true);
    }
    let ends_in_extension = |s: &str| {
        EXTENSIONS.iter().any(|ext| s.len() > ext.len() && s.get(s.len() - ext.len()..).is_some_and(|tail| tail.eq_ignore_ascii_case(ext)))
    };
    command
        .char_indices()
        .filter(|(_, c)| c.is_whitespace())
        .map(|(at, _)| &command[..at])
        .find(|start| ends_in_extension(start))
        .map_or((command, false), |path| (path, true))
}

/// Splice `brief` onto argv. Concatenates if the flag is already present
/// (do not drop existing CLAUDE.md / wake context). Idempotent if the
/// brief marker is already in that value. A new flag goes before a `--`
/// (after it, it would be positional text).
pub fn splice_identity_brief(command: Option<&str>, args: &mut Vec<String>, brief: &str) {
    let Some(flag) = identity_argv_flag(command) else {
        return;
    };
    if let Some(i) = args.iter().position(|a| a == flag) {
        if i + 1 < args.len() {
            if !args[i + 1].contains(IDENTITY_BRIEF_MARKER) {
                args[i + 1] = format!("{}\n\n{brief}", args[i + 1]);
            }
        } else {
            args.push(brief.to_string());
        }
    } else {
        let at = args.iter().position(|a| a == "--").unwrap_or(args.len());
        args.splice(at..at, [flag.to_string(), brief.to_string()]);
    }
}

/// `args` without the brief [`splice_identity_brief`] put there: its flag
/// and value go, or, where it joined a person's own value, the person's
/// part stays. For a heartbeat's durable args (its tab row), which keep no
/// brief.
pub fn strip_identity_brief(command: Option<&str>, args: &[String]) -> Vec<String> {
    let Some(flag) = identity_argv_flag(command) else {
        return args.to_vec();
    };
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let brief_at = (args[i] == flag)
            .then(|| args.get(i + 1))
            .flatten()
            .and_then(|v| v.find(IDENTITY_BRIEF_MARKER).map(|at| (v, at)));
        if let Some((value, at)) = brief_at {
            let own = &value[..at];
            let own = own.strip_suffix("\n\n").unwrap_or(own);
            if !own.is_empty() {
                out.push(flag.to_string());
                out.push(own.to_string());
            }
            i += 2;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

/// Classify this spawn and (for sidecars) allocate/reuse a handle.
///
/// - Canonical / pinned: `agent_name == project_id`
/// - Sidecar: extra `tab-*` **harness** session
/// - `/v1` `api-*` host-sessions and blank shells: `None` (omit overlay)
pub fn resolve_spawn_identity(
    project_id: &str,
    agent_name: &str,
    command: Option<&str>,
    args: &[String],
    daemon_session_id: &str,
    pane_or_tab_key: &str,
) -> Option<CellIdentity> {
    if project_id.trim().is_empty() {
        return None;
    }
    if k2_core::workspace_session_handles::is_api_agent_name(agent_name) {
        return None;
    }
    let provider_sid = k2_core::workspace::provider_resume::session_id_from_spawn_argv(
        command.unwrap_or(""),
        args,
    );
    let session_id = provider_sid
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| daemon_session_id.to_string());

    let primary = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        workspace_address_name(&conn, project_id).ok()
    }?;

    // A heartbeat runs as the workspace's agent (§3.4): a harness in its
    // lane gets the canonical identity. A plain shell there gets none (the
    // sidecar rule). Its map key stays its own, so every main-session check
    // still refuses it.
    if is_canonical_agent_name(agent_name, project_id)
        || is_heartbeat_agent_name(agent_name, project_id) && is_harness_command(command)
    {
        return Some(CellIdentity {
            cell: CellKind::Canonical,
            sidecar_name: None,
            primary,
            session_id,
            heartbeat: heartbeat_name(agent_name, project_id).map(str::to_string),
        });
    }

    if is_sidecar_harness(agent_name, project_id, command) {
        let key = conversation_key_for(provider_sid.as_deref(), pane_or_tab_key);
        let sidecar_name = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            ensure_sidecar_handle(
                &conn,
                project_id,
                agent_name,
                command,
                provider_sid.as_deref(),
                &key,
            )
            .ok()
            .flatten()
        };
        return Some(CellIdentity {
            cell: CellKind::Sidecar,
            sidecar_name,
            primary,
            session_id,
            heartbeat: None,
        });
    }

    None
}

/// GET /cli/whoami — fail-loud identity for the calling cell.
///
/// Prefer scoped principal + live/durable session map. Query/env
/// (`session`, `cell`, `sidecar_name`, `primary`) are TCP fallbacks.
/// Missing identity → teaching error (run inside a workspace session).
pub fn handle_whoami(params: &HashMap<String, String>) -> CliResponse {
    match resolve_whoami(params) {
        Ok(info) => {
            let mut v = serde_json::to_value(&info).unwrap_or_else(|_| serde_json::json!({}));
            // WS-D1: who else is here (the one roster), additive.
            let project_id = info.path.as_deref().and_then(|path| {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
            });
            if let Some(pid) = project_id {
                let session = param(params, "cell_session_id").or(Some(info.session.as_str()));
                v["siblings"] = crate::workspace_roster::siblings(&pid, session);
            }
            CliResponse::ok_json(v.to_string())
        }
        Err(hint) => CliResponse {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({
                "error": "cannot determine identity",
                "hint": hint,
            })
            .to_string(),
        },
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WhoamiInfo {
    pub workspace: String,
    pub role: String,
    pub address: String,
    pub primary: String,
    pub session: String,
    /// 0.46.3: the workspace folder, when it resolves. The CLI uses it so
    /// an agent's `k2 tickets list` / `k2 activity` act on its own
    /// workspace from any folder. Additive; older clients ignore it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// A heartbeat's run: its name. Absent for every other session (the
    /// Primary's and a sidecar's answers are unchanged). Additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heartbeat: Option<String>,
}

fn param<'a>(params: &'a HashMap<String, String>, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn resolve_whoami(params: &HashMap<String, String>) -> Result<WhoamiInfo, String> {
    let principal = crate::caller_workspace::request_principal();
    let project_id = principal
        .as_ref()
        .map(|p| p.workspace_uuid.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| param(params, "project_id").map(str::to_string))
        .or_else(|| {
            param(params, "project")
                .or_else(|| param(params, "project_path"))
                .and_then(|q| {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    crate::workspace_msg::resolve_workspace(q).and_then(|path| {
                        k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
                    })
                })
        });

    let cell_sid = param(params, "cell_session_id")
        .or_else(|| param(params, "session"))
        .map(str::to_string);

    let env_cell = param(params, "cell").or_else(|| param(params, "k2_cell"));
    let env_sidecar = param(params, "sidecar_name").or_else(|| param(params, "k2_sidecar_name"));
    let env_primary = param(params, "primary").or_else(|| param(params, "k2_primary"));

    let Some(project_id) = project_id else {
        // TCP without a cell: last-ditch env-only if all identity vars present.
        if let (Some(cell), Some(primary), Some(session)) = (env_cell, env_primary, cell_sid.as_deref())
        {
            let role = if cell == "sidecar" { "sidecar" } else { "canonical" };
            let address = if role == "sidecar" {
                format_address(primary, env_sidecar)
            } else {
                primary.to_string()
            };
            return Ok(WhoamiInfo {
                workspace: primary.to_string(),
                role: role.to_string(),
                address,
                primary: primary.to_string(),
                session: session.to_string(),
                path: None,
                heartbeat: None,
            });
        }
        return Err(
            concat!("run this inside a workspace session (`", cli_name!(), " whoami` needs a scoped cell or K2_SESSION_ID)")
                .to_string(),
        );
    };
    identity_for(&project_id, cell_sid, env_cell, env_sidecar, env_primary)
}

/// The Thread address of the cell a passport belongs to (`session_id`:
/// the passport's daemon PTY id), when that cell is a **sidecar**
/// (`<ws>/<name>`), by the same rules as `k2 whoami`. `None` for the
/// canonical cell, or a cell that can't be classified: callers use the
/// workspace's pinned Thread then. 0.46.6 (client papercut 12): a sidecar's
/// `k2 permission request` card went to the main Thread, so its
/// `[permission:]` answer never reached the session that asked.
pub(crate) fn sidecar_thread_addr(project_id: &str, session_id: &str) -> Option<String> {
    let sid = session_id.trim();
    if project_id.trim().is_empty() || sid.is_empty() {
        return None;
    }
    let info = identity_for(project_id, Some(sid.to_string()), None, None, None).ok()?;
    (info.role == "sidecar" && info.address != info.primary).then_some(info.address)
}

fn identity_for(
    project_id: &str,
    cell_sid: Option<String>,
    env_cell: Option<&str>,
    env_sidecar: Option<&str>,
    env_primary: Option<&str>,
) -> Result<WhoamiInfo, String> {
    let project_id = project_id.to_string();
    let primary = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        workspace_address_name(&conn, &project_id)
    }
    .or_else(|_| env_primary.map(str::to_string).ok_or_else(|| "no workspace name".to_string()))?;

    // Live map keyed by daemon PTY id (scoped token session).
    let live = cell_sid.as_deref().and_then(|s| {
        SessionId::parse(s).and_then(|id| session_lookup::lookup_by_session_id(&id))
    });
    let live_agent = live.as_ref().and_then(|_| {
        session_lookup::snapshot_all()
            .into_iter()
            .find(|(_, s)| {
                cell_sid
                    .as_deref()
                    .and_then(SessionId::parse)
                    .map(|id| s.session_id() == id)
                    .unwrap_or(false)
            })
            .map(|(name, _)| name)
    });

    let tab = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Some(sid) = cell_sid.as_deref() {
            if let Some(row) = k2_core::db::schema::WorkspaceTabSession::get_by_session_id(&conn, sid)
                .ok()
                .flatten()
            {
                Some(row)
            } else if let Some(name) = live_agent.as_deref() {
                k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(
                    &conn, &project_id, name,
                )
                .ok()
                .flatten()
            } else {
                None
            }
        } else if let Some(name) = live_agent.as_deref() {
            k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, name)
                .ok()
                .flatten()
        } else {
            None
        }
    };

    let agent_name = live_agent
        .or_else(|| tab.as_ref().map(|t| t.agent_name.clone()))
        .unwrap_or_default();
    let command = live
        .as_ref()
        .and_then(|l| l.command())
        .or_else(|| tab.as_ref().and_then(|t| t.command.clone()));
    let provider_sid = tab
        .as_ref()
        .and_then(|t| t.session_id.clone())
        .filter(|s| !s.is_empty());

    let is_canonical = is_canonical_agent_name(&agent_name, &project_id)
        || is_heartbeat_agent_name(&agent_name, &project_id) && is_harness_command(command.as_deref())
        || agent_name.is_empty() && env_cell != Some("sidecar");
    let is_sidecar = is_sidecar_harness(&agent_name, &project_id, command.as_deref())
        || env_cell == Some("sidecar");

    // workspace_sessions.session_id is who `k2 msg <ws>` hits. A tab-*
    // map key / leftover handle ordinal must not override that (or
    // K2_CELL=canonical) — otherwise whoami prints postal-bot/2 for
    // the pinned Grok cell.
    let stamped_canonical = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        [provider_sid.as_deref(), cell_sid.as_deref()]
            .into_iter()
            .flatten()
            .any(|s| {
                k2_core::workspace_session_handles::conversation_is_canonical(
                    &conn, &project_id, s,
                )
            })
    };

    let (role, sidecar_handle) = if stamped_canonical {
        ("canonical", None)
    } else if is_sidecar {
        let key = conversation_key_for(
            provider_sid.as_deref(),
            tab.as_ref()
                .map(|t| t.pane_group_id.as_str())
                .unwrap_or(cell_sid.as_deref().unwrap_or("")),
        );
        let handle = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            handle_for_session(&conn, &project_id, &key, provider_sid.as_deref()).ok()
        }
        .or_else(|| env_sidecar.map(str::to_string));
        ("sidecar", handle)
    } else if is_canonical || env_cell == Some("canonical") {
        ("canonical", None)
    } else {
        return Err(
            "run this inside a workspace session — could not classify this cell as canonical or sidecar"
                .to_string(),
        );
    };

    let session = provider_sid
        .or(cell_sid)
        .ok_or_else(|| "no session id (provider conversation id or daemon PTY id)".to_string())?;
    // A heartbeat's run is the agent, and says it is a heartbeat's run.
    let heartbeat = (role == "canonical")
        .then(|| heartbeat_name(&agent_name, &project_id))
        .flatten()
        .map(str::to_string);

    Ok(WhoamiInfo {
        workspace: primary.clone(),
        role: role.to_string(),
        address: format_address(&primary, sidecar_handle.as_deref()),
        primary,
        session,
        path: crate::workspace_msg::resolve_workspace(&project_id),
        heartbeat,
    })
}

pub fn apply_spawn_identity(
    env: &mut HashMap<String, String>,
    project_id: &str,
    agent_name: &str,
    command: Option<&str>,
    args: &[String],
    daemon_session_id: &str,
    pane_or_tab_key: &str,
) -> Option<CellIdentity> {
    if env.get("K2_API_CELL").map(|v| !v.is_empty()).unwrap_or(false)
        || k2_core::workspace_session_handles::is_api_agent_name(agent_name)
    {
        return None;
    }
    let id = resolve_spawn_identity(
        project_id,
        agent_name,
        command,
        args,
        daemon_session_id,
        pane_or_tab_key,
    )?;
    apply_cell_identity_env(env, &id);
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S8b: the pane's fail-closed rule needs the same list of providers
    /// that get a brief in typed keys as this file's flag table.
    #[test]
    fn the_panes_brief_today_list_is_this_flag_tables() {
        for p in ["claude", "pi", "grok", "codex", "agy", "cursor-agent", "gemini", "hermes"] {
            assert_eq!(
                identity_argv_flag(Some(p)).is_some(),
                k2_core::pane::launch::gets_brief_today(p),
                "{p}"
            );
        }
        for p in k2_core::pane::launch::BRIEF_TODAY {
            assert!(identity_argv_flag(Some(p)).is_some(), "{p}");
        }
    }

    /// S8b: a spawn log line carries the brief's hash, never its text, and a
    /// person's own rules joined before it stay readable.
    #[test]
    fn a_spawn_log_line_carries_the_briefs_hash_only() {
        let brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: example-ws\naddress:   example-ws");
        let args = vec!["--rules".to_string(), format!("mine\n\n{brief}"), "--always-approve".to_string()];
        let red = redact_brief_in_args(&args);
        assert_eq!(red[0], "--rules");
        assert_eq!(red[1], format!("mine\n\n<brief sha256:{}>", k2_core::pane::launch::brief_hash(&brief)));
        assert_eq!(red[2], "--always-approve");
        assert!(!format!("{red:?}").contains("example-ws"));
    }

    #[test]
    fn sidecar_env_sets_all_four_and_canonical_omits_sidecar_name() {
        let mut env = HashMap::new();
        apply_cell_identity_env(
            &mut env,
            &CellIdentity {
                cell: CellKind::Sidecar,
                sidecar_name: Some("reviewer".into()),
                primary: "sales".into(),
                session_id: "sid-1".into(),
                heartbeat: None,
            },
        );
        assert_eq!(env.get("K2_CELL").map(String::as_str), Some("sidecar"));
        assert_eq!(
            env.get("K2_SIDECAR_NAME").map(String::as_str),
            Some("reviewer")
        );
        assert_eq!(env.get("K2_PRIMARY").map(String::as_str), Some("sales"));
        assert_eq!(env.get("K2_SESSION_ID").map(String::as_str), Some("sid-1"));

        let mut env2 = HashMap::new();
        env2.insert("K2_SIDECAR_NAME".into(), "stale".into());
        apply_cell_identity_env(
            &mut env2,
            &CellIdentity {
                cell: CellKind::Canonical,
                sidecar_name: None,
                primary: "sales".into(),
                session_id: "sid-2".into(),
                heartbeat: None,
            },
        );
        assert_eq!(env2.get("K2_CELL").map(String::as_str), Some("canonical"));
        assert!(
            !env2.contains_key("K2_SIDECAR_NAME"),
            "canonical must not set K2_SIDECAR_NAME"
        );
        assert_eq!(env2.get("K2_PRIMARY").map(String::as_str), Some("sales"));
    }

    #[test]
    fn api_cell_skips_identity_overlay_and_keeps_session_id() {
        k2_core::db::init_for_tests();
        let got = resolve_spawn_identity(
            "proj-id",
            "api-principal-uuid",
            Some("claude"),
            &[],
            "daemon-sid",
            "api-principal-uuid",
        );
        assert!(got.is_none(), "api-* must not become a sidecar");

        let mut env = HashMap::new();
        env.insert("K2_API_CELL".into(), "1".into());
        env.insert("K2_SESSION_ID".into(), "api-session-jwt-sub".into());
        apply_spawn_identity(
            &mut env,
            "proj-id",
            "api-principal-uuid",
            Some("claude"),
            &[],
            "daemon-sid",
            "api-principal-uuid",
        );
        assert_eq!(
            env.get("K2_SESSION_ID").map(String::as_str),
            Some("api-session-jwt-sub"),
            "must not overwrite host-session K2_SESSION_ID"
        );
        assert!(!env.contains_key("K2_CELL"));
    }

    #[test]
    fn extra_tab_shell_gets_no_identity() {
        k2_core::db::init_for_tests();
        let got = resolve_spawn_identity(
            "proj-id",
            "tab-abc",
            Some("zsh"),
            &[],
            "daemon-sid",
            "abc",
        );
        assert!(got.is_none(), "blank shell must not get K2_CELL=sidecar");
    }

    /// A seeded workspace named `name`; its id.
    fn seed_workspace(name: &str) -> String {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, name, format!("/tmp/hb-identity-{id}")],
        )
        .expect("seed project");
        id
    }

    /// A heartbeat runs as the workspace's agent: a harness in its own
    /// workspace's `:hb:` lane is the canonical cell, with the canonical env
    /// and no sidecar name.
    #[test]
    fn a_heartbeat_harness_is_the_canonical_cell() {
        k2_core::db::init_for_tests();
        let id = seed_workspace("hb-sales");
        let key = format!("{id}:hb:daily");
        let got = resolve_spawn_identity(&id, &key, Some("grok"), &[], "daemon-sid", &key)
            .expect("a heartbeat running grok has the agent's identity");
        assert_eq!(got.cell, CellKind::Canonical);
        assert_eq!(got.sidecar_name, None);
        assert_eq!(got.primary, "hb-sales");
        assert_eq!(got.session_id, "daemon-sid");
        assert_eq!(got.heartbeat.as_deref(), Some("daily"), "it knows it is a heartbeat's run");
        let mut env = HashMap::new();
        env.insert("K2_SIDECAR_NAME".into(), "stale".into());
        apply_spawn_identity(&mut env, &id, &key, Some("grok"), &[], "daemon-sid", &key)
            .expect("applied");
        assert_eq!(env.get(HEARTBEAT_ENV).map(String::as_str), Some("daily"), "{env:?}");
        // The Primary's own spawn never carries a stale heartbeat name.
        let mut main = HashMap::new();
        main.insert(HEARTBEAT_ENV.into(), "stale".into());
        let primary = apply_spawn_identity(&mut main, &id, &id, Some("grok"), &[], "main-sid", &id).expect("the Primary");
        assert_eq!(primary.heartbeat, None);
        assert!(!main.contains_key(HEARTBEAT_ENV), "{main:?}");
        assert_eq!(env.get("K2_CELL").map(String::as_str), Some("canonical"));
        assert_eq!(env.get("K2_PRIMARY").map(String::as_str), Some("hb-sales"));
        assert_eq!(env.get("K2_SESSION_ID").map(String::as_str), Some("daemon-sid"));
        assert!(!env.contains_key("K2_SIDECAR_NAME"), "{env:?}");
    }

    /// A plain shell in a heartbeat lane, a lane with no command, and
    /// another workspace's heartbeat get no identity.
    #[test]
    fn a_heartbeat_shell_or_another_workspaces_heartbeat_gets_no_identity() {
        k2_core::db::init_for_tests();
        let id = seed_workspace("hb-shell");
        let other = seed_workspace("hb-other");
        let key = format!("{id}:hb:daily");
        assert_eq!(resolve_spawn_identity(&id, &key, Some("zsh"), &[], "sid", &key), None, "a shell");
        assert_eq!(resolve_spawn_identity(&id, &key, None, &[], "sid", &key), None, "no command");
        let theirs = format!("{other}:hb:daily");
        assert_eq!(resolve_spawn_identity(&id, &theirs, Some("grok"), &[], "sid", &theirs), None, "another workspace's");
        let mut env = HashMap::new();
        assert_eq!(apply_spawn_identity(&mut env, &id, &key, Some("zsh"), &[], "sid", &key), None);
        assert!(!env.contains_key("K2_CELL"), "{env:?}");
    }

    #[test]
    fn whoami_env_fallback_shapes_canonical_and_sidecar() {
        k2_core::db::init_for_tests();
        let mut p = HashMap::new();
        p.insert("cell".into(), "canonical".into());
        p.insert("primary".into(), "sales".into());
        p.insert("session".into(), "sess-canon".into());
        let info = resolve_whoami(&p).expect("canonical env");
        assert_eq!(info.role, "canonical");
        assert_eq!(info.address, "sales");
        assert_eq!(info.primary, "sales");
        assert_eq!(info.workspace, "sales");
        assert_eq!(info.session, "sess-canon");

        let mut p2 = HashMap::new();
        p2.insert("cell".into(), "sidecar".into());
        p2.insert("primary".into(), "sales".into());
        p2.insert("sidecar_name".into(), "reviewer".into());
        p2.insert("session".into(), "sess-side".into());
        let info2 = resolve_whoami(&p2).expect("sidecar env");
        assert_eq!(info2.role, "sidecar");
        assert_eq!(info2.address, "sales/reviewer");
        assert_eq!(info2.primary, "sales");
        assert_eq!(info2.session, "sess-side");
    }

    #[test]
    fn whoami_prefers_workspace_sessions_over_tab_ordinal() {
        k2_core::db::init_for_tests();
        let grok = "7b2ae8f7-547b-42f3-8284-527742a36cc0";
        let claude = "ab42f7df-1111-4111-8111-111111111111";
        let project_id = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let id = uuid::Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, "postal-bot", format!("/tmp/whoami-postal-{id}")],
            )
            .expect("seed project");
            k2_core::db::schema::WorkspaceSession::upsert(
                &conn,
                "ws-row",
                &id,
                None,
                Some(grok),
                "grok",
                "system",
                "running",
            )
            .expect("stamp canonical grok");
            conn.execute(
                "INSERT INTO workspace_tab_sessions \
                 (project_id, pane_group_id, agent_name, session_id, command, last_seen_at) \
                 VALUES (?1, 'claude-pane', 'tab-claude-pane', ?2, 'claude', unixepoch()), \
                        (?1, 'grok-pane', 'tab-grok-pane', ?3, 'grok', unixepoch())",
                rusqlite::params![id, claude, grok],
            )
            .expect("seed tabs");
            k2_core::workspace_session_handles::allocate_ordinal(&conn, &id, claude)
                .expect("claude /1");
            k2_core::workspace_session_handles::allocate_ordinal(&conn, &id, grok)
                .expect("leftover grok /2");
            id
        };

        let mut p = HashMap::new();
        p.insert("project_id".into(), project_id);
        p.insert("session".into(), grok.into());
        p.insert("cell".into(), "canonical".into());
        let info = resolve_whoami(&p).expect("stamped canonical");
        assert_eq!(info.role, "canonical", "must not report sidecar /2");
        assert_eq!(info.address, "postal-bot");
        assert_eq!(info.workspace, "postal-bot");
        assert_eq!(info.session, grok);
    }

    #[test]
    fn splice_claude_and_pi_append_grok_rules_codex_untouched() {
        let id = CellIdentity {
            cell: CellKind::Sidecar,
            sidecar_name: Some("reviewer".into()),
            primary: "sales".into(),
            session_id: "sid".into(),
            heartbeat: None,
        };
        let brief = identity_system_brief(&id);
        assert!(
            brief.contains(IDENTITY_BRIEF_MARKER),
            "brief must be a whoami fact sheet, not a command"
        );
        assert!(
            !brief.contains("k2 msg"),
            "must not tell the sidecar to message the primary"
        );
        assert!(
            !brief.contains("run `k2 whoami`"),
            "must not instruct a whoami lookup when the snapshot is already pasted"
        );
        assert!(brief.contains("role:      sidecar"));
        assert!(brief.contains("address:   sales/reviewer"));
        assert!(brief.contains("primary:   sales"));
        assert!(brief.contains("session:   sid"));
        assert!(
            brief.ends_with(SIDECAR_ADDRESS_NOTE),
            "a sidecar learns its address can change and old ones keep working: {brief}"
        );
        let canonical = identity_system_brief(&CellIdentity {
            cell: CellKind::Canonical,
            sidecar_name: None,
            primary: "sales".into(),
            session_id: "sid".into(),
            heartbeat: None,
        });
        assert!(!canonical.contains(SIDECAR_ADDRESS_NOTE), "the main Chat's address is the workspace");
        // The Primary's brief carries no heartbeat words, byte for byte.
        assert_eq!(
            canonical,
            format!("{IDENTITY_BRIEF_MARKER}\nworkspace: sales\nrole:      canonical\naddress:   sales\nprimary:   sales\nsession:   sid")
        );
        // A heartbeat's run: the same, then one line that says so.
        let hb = identity_system_brief(&CellIdentity {
            cell: CellKind::Canonical,
            sidecar_name: None,
            primary: "sales".into(),
            session_id: "sid".into(),
            heartbeat: Some("daily".into()),
        });
        assert_eq!(
            hb,
            format!("{canonical}\nheartbeat: this is the scheduled run \"daily\" of sales. Messages to sales reach the agent's main session, not this run. What only the main session may do is refused here.")
        );

        assert_eq!(identity_argv_flag(Some("claude")), Some("--append-system-prompt"));
        assert_eq!(identity_argv_flag(Some("/usr/bin/pi")), Some("--append-system-prompt"));
        assert_eq!(identity_argv_flag(Some("grok")), Some("--rules"));
        assert_eq!(identity_argv_flag(Some("codex")), None);
        assert_eq!(identity_argv_flag(Some("gemini")), None);

        let mut claude = vec!["--dangerously-skip-permissions".into()];
        splice_identity_brief(Some("claude"), &mut claude, &brief);
        assert_eq!(claude[1], "--append-system-prompt");
        assert!(claude[2].contains(IDENTITY_BRIEF_MARKER));
        splice_identity_brief(Some("claude"), &mut claude, &brief);
        assert_eq!(
            claude.iter().filter(|a| *a == "--append-system-prompt").count(),
            1,
            "must not double the flag"
        );

        let mut existing = vec![
            "--append-system-prompt".into(),
            "existing CLAUDE.md body".into(),
        ];
        splice_identity_brief(Some("claude"), &mut existing, &brief);
        assert!(existing[1].starts_with("existing CLAUDE.md body"));
        assert!(existing[1].contains(IDENTITY_BRIEF_MARKER));

        let mut grok = vec![];
        splice_identity_brief(Some("grok"), &mut grok, &brief);
        assert_eq!(grok, vec!["--rules".to_string(), brief.clone()]);

        let mut codex = vec!["resume".into(), "x".into()];
        splice_identity_brief(Some("codex"), &mut codex, &brief);
        assert_eq!(codex, vec!["resume".to_string(), "x".to_string()]);
    }

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// A new brief flag goes before a `--`, never after it as positional
    /// text.
    #[test]
    fn a_new_brief_flag_goes_before_a_double_dash() {
        let brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: sales");
        let mut args = v(&["--print", "--", "-a prompt"]);
        splice_identity_brief(Some("claude"), &mut args, &brief);
        assert_eq!(args, v(&["--print", "--append-system-prompt", &brief, "--", "-a prompt"]));
        let mut grok = v(&["--", "x"]);
        splice_identity_brief(Some("grok"), &mut grok, &brief);
        assert_eq!(grok, v(&["--rules", &brief, "--", "x"]));
    }

    /// On Windows a program is named by a path with `\`, maybe spaces,
    /// and its extension; elsewhere `\` and an extension are part of a name.
    #[test]
    fn the_brief_flag_knows_a_windows_program_path() {
        for (command, flag) in [
            (r"C:\Users\a\AppData\Roaming\npm\claude.cmd", Some("--append-system-prompt")),
            (r"C:\Program Files\nodejs\claude.CMD", Some("--append-system-prompt")),
            (r#""C:\Program Files\nodejs\pi.exe""#, Some("--append-system-prompt")),
            (r"C:\tools\grok.exe", Some("--rules")),
            (r"C:\tools\grok.exe --always-approve", Some("--rules")),
            (r"C:\tools/grok.bat", Some("--rules")),
            ("claude", Some("--append-system-prompt")),
            ("/usr/bin/pi", Some("--append-system-prompt")),
            (r"C:\npm\codex.cmd", None),
            (r"C:\Program Files\other\tool.exe", None),
            // Quoted, with spaces, and arguments after it.
            (r#""C:\Program Files\nodejs\claude.cmd" --dangerously-skip-permissions"#, Some("--append-system-prompt")),
            (r#""C:\Program Files\Grok Tools\GROK.EXE" --always-approve"#, Some("--rules")),
            // Unquoted with spaces, an uppercase extension, then arguments.
            (r"C:\Program Files\nodejs\claude.CMD --x", Some("--append-system-prompt")),
            (r"C:\Program Files\nodejs\PI.Bat --x --y", Some("--append-system-prompt")),
            (r#""C:\Program Files\other\tool.cmd" claude"#, None),
            // A marked path is the program: its first word is not tried.
            (r#""C:\claude.cmd x\tool.exe" --y"#, None),
        ] {
            assert_eq!(identity_argv_flag_for(Some(command), true), flag, "{command}");
        }
        assert_eq!(identity_argv_flag_for(Some(r"C:\npm\claude.cmd"), false), None);
        assert_eq!(identity_argv_flag_for(Some("claude.exe"), false), None);
        assert_eq!(identity_argv_flag_for(Some("/opt/homebrew/bin/claude --x"), false), Some("--append-system-prompt"));
        assert_eq!(identity_argv_flag_for(Some("  "), true), None);
        assert_eq!(identity_argv_flag_for(None, true), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_brief_flag_on_this_windows_reads_a_cmd_path() {
        assert_eq!(identity_argv_flag(Some(r"C:\Users\a\AppData\Roaming\npm\claude.cmd")), Some("--append-system-prompt"));
        let brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: sales");
        let mut args = v(&["--dangerously-skip-permissions"]);
        splice_identity_brief(Some(r"C:\Program Files\nodejs\claude.cmd"), &mut args, &brief);
        assert_eq!(args, v(&["--dangerously-skip-permissions", "--append-system-prompt", &brief]));
    }

    /// A heartbeat's durable args keep no brief: its flag and value go, and
    /// a person's own value joined before it stays.
    #[test]
    fn the_brief_comes_out_of_durable_args() {
        let brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: sales");
        let mut args = v(&["--model", "opus", "--resume", "S"]);
        splice_identity_brief(Some("claude"), &mut args, &brief);
        assert_eq!(strip_identity_brief(Some("claude"), &args), v(&["--model", "opus", "--resume", "S"]));
        let mut own = v(&["--rules", "mine", "--always-approve"]);
        splice_identity_brief(Some("grok"), &mut own, &brief);
        assert_eq!(strip_identity_brief(Some("grok"), &own), v(&["--rules", "mine", "--always-approve"]));
        // Nothing to take out: unchanged.
        assert_eq!(strip_identity_brief(Some("claude"), &v(&["--append-system-prompt", "x"])), v(&["--append-system-prompt", "x"]));
        assert_eq!(strip_identity_brief(Some("codex"), &v(&["resume", "x"])), v(&["resume", "x"]));
    }
}
