//! Retire an agent (prd-retire-agent-v1 S1, 0.47.7). An
//! access-model change, signed off with conditions (12-03).
//!
//! A retired agent no longer works here but is kept: its folder, Threads,
//! inbox and history stay. Nothing wakes it, no session starts, nothing it
//! held still works, and anyone who reaches it gets `agent_retired` with
//! the date, the note and the successor. The old remove flow
//! (`/cli/agent/retire`, `k2 agent remove`) is unchanged.
//!
//! Routes (TCP and the cell socket):
//!
//! | Route | Who |
//! |---|---|
//! | `POST /cli/agent/retirement/set` | the owner token, or an Owner or Admin login |
//! | `POST /cli/agent/retirement/clear` | the same |
//! | `GET /cli/agent/retirement/status?q=` | anyone who may list workspaces; refusal counts only for people at Admin+ |
//!
//! **Who**: a person, by role: the owner token, or an Owner or Admin login.
//! Whoever may retire may bring back. Nothing more is asked, as for every
//! other switch of an agent. An Admin Agent does both by the step its policy
//! takes for removing an agent (`admin_agent::act::retirement_step`). Every
//! other agent passport and every shell-tab passport is refused
//! `person_only`, and the refusal ends with the card that asks a person
//! (`permission::actions::agent_retirement`); App passes and API keys are
//! refused too. The audit row names the door.
//!
//! **What retiring does, in order** : (1) the row goes in,
//! so every wake path refuses from here on; (2) the sessions stop (the
//! whole process group; a detached ptyd session makes retire refuse
//! `daemon_restarting`); (3) passports, compute grants and the agent's
//! switches are revoked, compute jobs cancelled and local job runs killed;
//! (4) heartbeats, reminders and jobs are disabled in the database; (5)
//! queued items are answered, never delivered; (6) one audit row; (7) the
//! credential checklist. Unretire deletes the row and restores nothing.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use k2_core::agent_retirement as ar;
use k2_core::brand::CLI_NAME;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;

pub const SET: &str = "/cli/agent/retirement/set";
pub const CLEAR: &str = "/cli/agent/retirement/clear";
pub const STATUS: &str = "/cli/agent/retirement/status";
pub const RESOLVE: &str = "/cli/address/resolve";
pub const MAX_BODY: usize = 8 * 1024;

/// `auth-audit.jsonl` events.
pub const AUDIT_RETIRE: &str = "agent-retire";
pub const AUDIT_UNRETIRE: &str = "agent-unretire";
/// The door a person came through (the audit row and the stored row).
pub const DOOR_LOGIN: &str = "login";
pub const DOOR_OWNER: &str = "owner-token";
pub const DOOR_ADMIN_AGENT: &str = "admin-agent";

/// The confirm line, shown by the CLI before it retires.
pub const SHOWN_TO_ANYONE: &str =
    "The note and successor are shown to anyone who messages this agent, including agents on paired servers.";
/// What unretire says.
pub const NOTHING_RESTORED: &str = "Nothing was restored: heartbeats, reminders, jobs, compute grants and the agent's switches stay off until a person turns each one back on, and no session starts by itself.";
/// The checklist's heading.
pub const CHECKLIST_HEAD: &str = "Credentials this workspace could reach on this machine. Retiring stops the agent; it doesn't stop other agents on the same OS user from reading these. Rotate or move them:";

const PERSON_ONLY: &str = "a person retires an agent or brings one back: the server's owner, or an Owner or Admin login, in the app (right-click the agent) or from a terminal outside it";

// ── HTTP helpers ─────────────────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "ok": false, "error": { "code": err, "hint": hint.into() } }))
}

fn now_ms() -> i64 {
    crate::update_verifications::now_ms()
}

fn audit(event: &str, user: &str, outcome: impl Into<String>, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(event, user, outcome, ingress, "-", "cli"));
}

/// Every connected app reads its list of agents again.
fn lists_changed() {
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncProjects, Value::Null);
}

// ── Who ──────────────────────────────────────────────────────────────

/// Who may retire an agent and bring one back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Person {
    /// The owner token.
    Owner,
    /// A Connect login, at its current role.
    Login { username: String },
    /// An Admin Agent, by its policy ([`admin_step`]).
    AdminAgent(crate::admin_agent::AdminAgentCaller),
}

impl Person {
    fn label(&self) -> String {
        match self {
            Person::Owner => DOOR_OWNER.to_string(),
            Person::Login { username } => crate::update_verifications::login_actor(username),
            Person::AdminAgent(me) => me.stamp(),
        }
    }
    fn door(&self) -> &'static str {
        match self {
            Person::Owner => DOOR_OWNER,
            Person::Login { .. } => DOOR_LOGIN,
            Person::AdminAgent(_) => DOOR_ADMIN_AGENT,
        }
    }
}

/// The caller as a person, or the refusal. Every caller kind is named (no
/// wildcard): a new kind fails to compile until it is placed here.
pub(crate) fn person_of(caller: &Caller) -> Result<Person, (u16, &'static str, String)> {
    use k2_core::connect_users::Role;
    match caller {
        Caller::Owner => Ok(Person::Owner),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(Role::Owner | Role::Admin) => Ok(Person::Login { username: username.clone() }),
            _ => Err((403, "forbidden", "only the server's owner or an admin login retires an agent or brings one back".to_string())),
        },
        // shell tabs too (an agent started there inherits the
        // tab's passport), the coordinator's included.
        Caller::Shell { .. } => Err((403, "person_only", PERSON_ONLY.to_string())),
        Caller::Agent(_) => Err((403, "person_only", PERSON_ONLY.to_string())),
        Caller::AdminAgent(me) => Ok(Person::AdminAgent(me.clone())),
        Caller::WrongCredential => Err((403, "person_only", PERSON_ONLY.to_string())),
        Caller::Invalid => Err((401, "unauthorized", "the owner token or an owner or admin login".to_string())),
    }
}

/// Is the caller a person at Admin or above (who may see refusal counts)?
fn sees_counts(caller: &Caller) -> bool {
    match caller {
        Caller::Owner => true,
        Caller::Login { username } => matches!(
            k2_core::connect_users::role_for_user(username),
            Some(k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin)
        ),
        Caller::Shell { .. } | Caller::Agent(_) | Caller::AdminAgent(_) | Caller::WrongCredential | Caller::Invalid => false,
    }
}

// ── The answer a sender gets ─────────────────────────────────────────

/// Is `caller_ws` already connected to `successor`? The owner (no caller
/// workspace) reaches any local agent; a federated successor needs a
/// remote connection row (the caller's, or any on the server for the
/// owner).
fn successor_connected(caller_ws: Option<&str>, successor: &ar::Successor) -> bool {
    match successor {
        ar::Successor::None => false,
        ar::Successor::Local(handle) => {
            let Some(target) = crate::sidecar_routes::workspace_by_token(handle) else { return false };
            match caller_ws {
                None => true,
                Some(ws) if ws == target.id => true,
                Some(ws) => crate::comms::require_local_peer(ws, &target.id, handle).is_ok(),
            }
        }
        ar::Successor::Remote(addr) => {
            let Some((agent, host)) = addr.split_once("::") else { return false };
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.query_row(
                "SELECT 1 FROM workspace_remote_connections WHERE LOWER(agent) = ?1 \
                 AND (LOWER(host) = ?2 OR LOWER(remote_addr) = ?3) AND (?4 IS NULL OR source_project_id = ?4) LIMIT 1",
                rusqlite::params![agent, host, addr, caller_ws],
                |_| Ok(()),
            )
            .is_ok()
        }
    }
}

/// The request line for an unconnected successor (a person's
/// approval, never a connection), or `None` while permission cards are off
/// (the CLI then says to ask the person).
fn ask_line(successor: &str) -> Option<String> {
    if !k2_core::permission::gate::server_on() {
        return None;
    }
    let mut p = serde_json::Map::new();
    p.insert("to".into(), Value::String(successor.to_string()));
    Some(crate::permission::walls::ask_command("connections.add", &p))
}

/// The sender-side parts of an answer: `(successorConnected, ask)`, and
/// the successor line of the hint.
pub(crate) fn successor_facts(caller_ws: Option<&str>, successor: &str) -> (bool, Option<String>, String) {
    let parsed = ar::parse_successor(successor).unwrap_or(ar::Successor::None);
    if parsed == ar::Successor::None {
        return (false, None, String::new());
    }
    let connected = successor_connected(caller_ws, &parsed);
    if connected {
        return (true, None, format!(" Successor: {successor} (you're connected: {CLI_NAME} msg {successor} \"…\")"));
    }
    let ask = ask_line(successor);
    let line = match &ask {
        Some(a) => format!(" Successor: {successor} (not connected; to ask for it: {a})"),
        None => format!(" Successor: {successor} (not connected; ask your person to connect you)"),
    };
    (false, ask, line)
}

/// The `agent_retired` answer for retired `project_id`, rendered for a
/// sender in `caller_ws` (`None`: the owner or a login): the hint and the
/// `retired{}` object. `None` when it isn't retired.
pub(crate) fn answer_for(project_id: &str, caller_ws: Option<&str>) -> Option<(String, Value)> {
    let r = ar::retirement(project_id)?;
    let agent = crate::retire_guard::handle_of(project_id);
    let (connected, ask, succ_line) = successor_facts(caller_ws, &r.successor);
    let mut hint = format!("{agent} no longer works here (retired {}).", ar::date_of(r.retired_at));
    let note = ar::sanitize_note(&r.note);
    if !note.is_empty() {
        hint.push_str(&format!(" Note: {note}"));
    }
    hint.push_str(&succ_line);
    let mut retired = ar::answer_json(&agent, &r, &r.successor);
    retired["successorConnected"] = json!(connected);
    retired["ask"] = json!(ask);
    retired["reportedBy"] = Value::Null;
    Some((hint, retired))
}

/// The local refusal as a route answer (409), counted as `sender` on
/// `path`.
pub(crate) fn refusal_response(project_id: &str, caller_ws: Option<&str>, sender: &str, path: &str) -> CliResponse {
    if ar::standing(project_id) == ar::Standing::Unreadable {
        return crate::retire_guard::unreadable_response();
    }
    ar::note_refusal(project_id, sender, path);
    let (hint, retired) = answer_for(project_id, caller_ws).unwrap_or_else(|| ("this agent no longer works here (retired)".to_string(), Value::Null));
    answer(
        409,
        json!({
            "success": false,
            "ok": false,
            "reason": ar::REASON,
            "hint": hint,
            "error": { "code": ar::REASON, "hint": hint },
            "retired": retired,
        }),
    )
}

// ── Federation: the receiving side ──────────────────────

/// `handle_inbound`'s retired check, before the roster gate: the 410 for a
/// Trusted peer in the retirement's snapshot whose `to` names this
/// workspace; `None` for anyone else (the caller answers today's
/// `unknown_agent`, byte for byte). Counted either way.
pub(crate) fn federated_refusal(
    ws_id: &str,
    peer_fp: &str,
    peer_trusted: bool,
    to_name: &str,
    sender_label: &str,
) -> Option<CliResponse> {
    let r = ar::retirement(ws_id)?;
    ar::note_refusal(ws_id, sender_label, ar::path::FEDERATED);
    let (in_snapshot, names) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut names = k2_core::workspace::handle::workspace_names(&conn, ws_id);
        names.extend(k2_core::workspace::handle::aliases_for(&conn, ws_id));
        if let Ok(h) = k2_core::workspace::handle::project_handle(&conn, ws_id) {
            names.push(h);
        }
        (ar::peer_in_snapshot(&conn, ws_id, peer_fp), names)
    };
    let name_ok = !to_name.trim().is_empty() && names.iter().any(|n| k2_core::workspace::handle::names_loosely_match(to_name, n));
    if !(peer_trusted && in_snapshot && name_ok) {
        return None;
    }
    let successor = match ar::parse_successor(&r.successor) {
        Ok(ar::Successor::Local(h)) => match crate::apps::coordination::this_host() {
            Some(host) => format!("{h}::{host}"),
            None => h,
        },
        Ok(ar::Successor::Remote(a)) => a,
        _ => String::new(),
    };
    Some(CliResponse {
        status: "410 Gone",
        content_type: "application/json",
        body: json!({
            "error": "agent_retired: that agent no longer works on this server",
            "code": ar::REASON,
            "retired": { "at": r.retired_at, "note": ar::sanitize_note(&r.note), "successor": successor },
        })
        .to_string(),
    })
}

/// The sending side: a peer's `agent_retired` answer,
/// cleaned for this server's caller in `caller_ws`. The note is stripped
/// again and capped, the successor must parse as `agent::host` (anything
/// else is dropped), and `reportedBy` is the peer's pinned host. Nothing
/// is forwarded or connected because of it.
pub(crate) fn sender_view(raw: &Value, reported_by: &str, caller_ws: Option<&str>, target: &str) -> (String, Value) {
    let at = raw.get("at").and_then(Value::as_i64).unwrap_or(0);
    let note = ar::note_for_display(raw.get("note").and_then(Value::as_str).unwrap_or(""));
    let successor = match raw.get("successor").and_then(Value::as_str).map(ar::parse_successor) {
        Some(Ok(ar::Successor::Remote(a))) => a,
        _ => String::new(),
    };
    let (connected, ask, succ_line) = successor_facts(caller_ws, &successor);
    let mut hint = format!("{target} no longer works there (retired {}).", if at > 0 { ar::date_of(at) } else { "on an unknown date".into() });
    if !note.is_empty() {
        hint.push_str(&format!(" Note: {note}"));
    }
    hint.push_str(&succ_line);
    let host: String = reported_by.chars().filter(|c| !c.is_control()).take(253).collect();
    hint.push_str(&format!(" (reported by {host})"));
    let v = json!({
        "agent": target,
        "at": at,
        "note": note,
        "successor": successor,
        "successorConnected": connected,
        "ask": ask,
        "reportedBy": host,
    });
    (hint, v)
}

// ── The plan and the run ─────────────────────────────────────────────

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct SetBody {
    q: String,
    note: String,
    successor: String,
    #[serde(rename = "dryRun")]
    dry_run: bool,
}

#[derive(Debug, serde::Deserialize, Default)]
#[serde(default)]
struct ClearBody {
    q: String,
}

fn step(name: &str, status: &str, detail: Value) -> Value {
    let mut v = json!({ "step": name, "status": status });
    if let (Some(o), Value::Object(d)) = (v.as_object_mut(), detail) {
        o.extend(d);
    }
    v
}

/// The sessions of the workspace now: `(key, session_id, detached)`.
fn workspace_sessions(project_id: &str, path: &str) -> Vec<(String, String, bool)> {
    let project_paths: Vec<String> = k2_core::projects_ops::projects_list().unwrap_or_default().into_iter().map(|p| p.path).collect();
    let snap = crate::v2_session_map::snapshot();
    let entries: Vec<(String, Option<String>)> =
        snap.iter().map(|(k, s)| (k.clone(), s.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()))).collect();
    let keys = crate::v2_session_map::select_workspace_session_keys(&entries, project_id, path, &project_paths);
    let mut out: Vec<(String, String, bool)> = snap
        .into_iter()
        .filter(|(k, _)| keys.contains(k))
        .map(|(k, s)| (k, s.session_id.to_string(), s.is_detached()))
        .collect();
    out.sort();
    out
}

/// Legacy terminals (`/cli/terminal/create`) whose cwd is in the folder.
fn legacy_terminals(path: &str) -> Vec<String> {
    let root = path.trim_end_matches('/');
    if root.is_empty() {
        return Vec::new();
    }
    let manager = k2_core::terminal::shared();
    let manager = manager.lock();
    let mut ids: Vec<String> = manager
        .list_terminal_ids()
        .into_iter()
        .filter(|(_, cwd)| {
            let c = cwd.trim_end_matches('/');
            c == root || c.starts_with(&format!("{root}/"))
        })
        .map(|(id, _)| id)
        .collect();
    ids.sort();
    ids
}

/// The credential checklist: names and paths only, never
/// values.
pub(crate) fn credential_checklist(project_id: &str, path: &str) -> Value {
    let folder = if Path::new(path).is_dir() { crate::agent_retire::scan_secrets(Path::new(path)) } else { Vec::new() };
    let home = k2_core::paths::home_dir();
    let mut ssh: Vec<Value> = Vec::new();
    let mut env_files: Vec<String> = Vec::new();
    let mut logins: Vec<String> = Vec::new();
    if let Some(home) = home.as_ref() {
        if let Ok(rd) = std::fs::read_dir(home.join(".ssh")) {
            let mut keys: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    n.starts_with("id_") && !n.ends_with(".pub")
                })
                .collect();
            keys.sort();
            for k in keys {
                let pubf = PathBuf::from(format!("{}.pub", k.display()));
                ssh.push(json!({ "path": k.display().to_string(), "fingerprint": ssh_fingerprint(&pubf) }));
            }
        }
        env_files = config_env_files(&home.join(".config"));
        const LOGINS: &[(&str, &str)] = &[
            ("gh", ".config/gh/hosts.yml"),
            ("vercel", ".vercel/auth.json"),
            ("vercel", ".local/share/com.vercel.cli/auth.json"),
            ("vercel", "Library/Application Support/com.vercel.cli/auth.json"),
            ("aws", ".aws/credentials"),
            ("gcloud", ".config/gcloud/credentials.db"),
            ("azure", ".azure/msal_token_cache.json"),
            ("kubectl", ".kube/config"),
            ("docker", ".docker/config.json"),
            ("npm", ".npmrc"),
            ("netrc", ".netrc"),
            ("cloudflare", ".wrangler/config/default.toml"),
            ("hcloud", ".config/hcloud/cli.toml"),
        ];
        for (tool, rel) in LOGINS {
            let p = home.join(rel);
            if p.exists() {
                logins.push(format!("{tool}: {}", p.display()));
            }
        }
    }
    let vault = vault_item_names(project_id);
    json!({
        "heading": CHECKLIST_HEAD,
        "folderSecrets": folder,
        "sshKeys": ssh,
        "configEnvFiles": env_files,
        "cliLogins": logins,
        "vaultItems": vault,
    })
}

/// `SHA256:<base64>` of an OpenSSH public key file, or `None`.
fn ssh_fingerprint(pubf: &Path) -> Option<String> {
    use base64::Engine;
    use sha2::Digest;
    let text = std::fs::read_to_string(pubf).ok()?;
    let b64 = text.split_whitespace().nth(1)?;
    let blob = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    let sum = sha2::Sha256::digest(&blob);
    Some(format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(sum)))
}

/// `~/.config/**/*.env` (depth 4, at most 50).
fn config_env_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() && depth < 4 {
                stack.push((p, depth + 1));
            } else if ft.is_file() && p.extension().is_some_and(|x| x == "env") && out.len() < 50 {
                out.push(p.display().to_string());
            }
        }
    }
    out.sort();
    out
}

/// The workspace's own `ws:` vault item names (never values).
fn vault_item_names(project_id: &str) -> Value {
    use k2_vault::SecretStore;
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => return json!({ "unread": e.to_string() }),
    };
    let f = k2_vault::store::ListFilter { include_system: false, scope: Some(k2_vault::Scope::workspace(project_id)), include_destroyed: false };
    match vault.list(&f, &k2_vault::policy::Actor::Owner) {
        Ok(items) => {
            let mut names: Vec<String> = items.into_iter().map(|m| m.name).collect();
            names.sort();
            json!(names)
        }
        Err(e) => json!({ "unread": e.to_string() }),
    }
}

/// The project groups this workspace is the Point of Contact of (Q3: allow
/// with a warning).
fn poc_projects(project_id: &str) -> Vec<String> {
    k2_core::project_groups::poc_blocks_for_workspace(project_id).unwrap_or_default()
}

/// The Apps it maintains (they keep serving; `k2 app handover` moves them).
fn apps_serving(project_id: &str) -> Vec<String> {
    crate::apps::ownership::owned_apps(project_id).map(|a| a.into_iter().map(|r| r.app_id).collect()).unwrap_or_default()
}

/// What would be (or was) touched: counts and ids.
struct Inventory {
    sessions: Vec<(String, String, bool)>,
    legacy: Vec<String>,
    heartbeats: Vec<(String, String)>,
    jobs: Vec<(String, String)>,
    compute_grants: Vec<String>,
    git_grants: usize,
}

fn inventory(project_id: &str, path: &str) -> Inventory {
    let sessions = workspace_sessions(project_id, path);
    let legacy = legacy_terminals(path);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let heartbeats: Vec<(String, String)> = conn
        .prepare("SELECT name, COALESCE(kind, 'heartbeat') FROM workspace_heartbeats WHERE project_id = ?1 AND enabled = 1 ORDER BY name")
        .and_then(|mut s| s.query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    let jobs: Vec<(String, String)> = k2_core::jobs::list(&conn, Some(project_id))
        .map(|l| l.into_iter().filter(|j| j.enabled).map(|j| (j.id, j.name)).collect())
        .unwrap_or_default();
    let compute_grants: Vec<String> = conn
        .prepare("SELECT node_id FROM compute_node_grants WHERE workspace_id = ?1 ORDER BY node_id")
        .and_then(|mut s| s.query_map([project_id], |r| r.get(0)).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    let git_grants: i64 =
        conn.query_row("SELECT COUNT(*) FROM compute_git_grants WHERE workspace_id = ?1", [project_id], |r| r.get(0)).unwrap_or(0);
    Inventory { sessions, legacy, heartbeats, jobs, compute_grants, git_grants: git_grants as usize }
}

/// The agent-access toggles that grant nothing, so retire leaves them:
/// `fence` only takes away (a fenced agent stays fenced), `apps_manage` is
/// `apps_build`'s old name, and `app_review` takes an agent off the Apps
/// review list.
pub const NOT_PERMISSIONS: &[&str] = &["fence", "apps_manage", "app_review"];

/// Every per-workspace switch retire turns off, through
/// `/cli/agent-access/set`'s writers: every toggle that route writes
/// (`sidecar_routes::AGENT_ACCESS_TOGGLES`, the route toggles), but
/// [`NOT_PERMISSIONS`]; `app_core` once per App core. A switch added there
/// is turned off here with no change.
pub fn switches_off() -> Vec<(&'static str, Option<&'static str>)> {
    let mut out = Vec::new();
    for t in crate::agent_access::ROUTE_TOGGLES.iter().chain(crate::sidecar_routes::AGENT_ACCESS_TOGGLES) {
        if NOT_PERMISSIONS.contains(t) {
            continue;
        }
        if *t == "app_core" {
            out.extend(k2_core::workspace::settings::APP_CORES.iter().map(|c| ("app_core", Some(*c))));
        } else {
            out.push((*t, None));
        }
    }
    out
}

/// One queued item that was answered, not delivered.
#[derive(Debug, Clone, serde::Serialize)]
struct Queued {
    kind: &'static str,
    id: String,
    sender: String,
    /// `notice` (a local inbox note), `owner` (in the owner's note).
    answered: &'static str,
}

/// A local sender's workspace path, if `sender` names one on this server.
fn local_sender_path(sender: &str) -> Option<String> {
    let s = sender.trim();
    if s.is_empty() || s.contains("::") || matches!(s, "user" | "owner" | "cli" | "self" | "unknown") {
        return None;
    }
    if let Some(w) = crate::sidecar_routes::workspace_by_id(s) {
        return Some(w.path);
    }
    crate::workspace_msg::resolve_workspace_allowing_handle(s)
}

/// The sender of an awareness signal as text, and its local path.
fn signal_sender(sig: &k2_core::awareness::AgentSignal) -> (String, Option<String>) {
    use k2_core::awareness::AgentAddress;
    match &sig.from {
        AgentAddress::Agent { workspace, name } => {
            let path = crate::sidecar_routes::workspace_by_id(&workspace.0).map(|w| w.path);
            let label = match &path {
                Some(_) => crate::retire_guard::handle_of(&workspace.0),
                None => format!("{name} ({})", workspace.0),
            };
            (label, path)
        }
        AgentAddress::Workspace { workspace } => {
            let path = crate::sidecar_routes::workspace_by_id(&workspace.0).map(|w| w.path);
            (workspace.0.clone(), path)
        }
        _ => ("broadcast".to_string(), None),
    }
}

/// One local notice for one queued item.
fn notice_to(sender_path: &str, agent: &str, item_kind: &str, item_id: &str, hint: &str) -> bool {
    let title = format!("{agent} didn't get your {item_kind} (retired)");
    let body = format!(
        "Your queued {item_kind} ({item_id}) to {agent} was not delivered: {hint}\n\nNothing was sent on. A successor, if named, is a suggestion: confirm a new address with your owner or coordinator before you send anything sensitive."
    );
    k2_core::inbox::compose(Path::new(sender_path), &title, &body, Some("normal"), Some("agent-retired"), Some(k2_core::brand::CLI_NAME)).is_ok()
}

/// What the sender in workspace `caller_ws` (`None`: a person, or unknown)
/// is told about retired `project_id`: the agent's name and the answer.
pub(crate) fn told(project_id: &str, caller_ws: Option<&str>) -> (String, String) {
    let agent = crate::retire_guard::handle_of(project_id);
    let hint = answer_for(project_id, caller_ws).map(|(h, _)| h).unwrap_or_else(|| format!("{agent} no longer works here (retired)."));
    (agent, hint)
}

/// [`notice_to`] for a sender's workspace id. `false`: it has none here.
pub(crate) fn tell_workspace(workspace: Option<&str>, agent: &str, item_kind: &str, item_id: &str, hint: &str) -> bool {
    workspace
        .and_then(crate::sidecar_routes::workspace_by_id)
        .is_some_and(|w| notice_to(&w.path, agent, item_kind, item_id, hint))
}

/// Step 5: answer every queued item.
fn answer_queued(project_id: &str, path: &str, agent: &str, hb_names: &[String], tray: Vec<k2_core::inbox::InboxItem>, held: Vec<crate::held_messages::Ended>) -> (Vec<Queued>, Vec<String>) {
    let hint = answer_for(project_id, None).map(|(h, _)| h).unwrap_or_else(|| format!("{agent} no longer works here (retired)."));
    let mut out: Vec<Queued> = Vec::new();
    let mut outbox_dead: Vec<String> = Vec::new();

    // (a) pending wake signals, under every key the workspace's sessions use.
    let mut keys: Vec<String> = vec![crate::canonical_session::canonical_key_for(project_id)];
    keys.extend(hb_names.iter().map(|n| format!("{project_id}:hb:{n}")));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let tabs: Vec<String> = conn
            .prepare("SELECT DISTINCT agent_name FROM workspace_tab_sessions WHERE project_id = ?1")
            .and_then(|mut s| s.query_map([project_id], |r| r.get::<_, String>(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        keys.extend(tabs);
    }
    keys.sort();
    keys.dedup();
    for key in &keys {
        for sig in crate::pending_live::drain_for_agent(key) {
            let (sender, spath) = signal_sender(&sig);
            let id = sig.id.to_string();
            let answered = match spath {
                Some(p) if notice_to(&p, agent, "message", &id, &hint) => "notice",
                _ => "owner",
            };
            out.push(Queued { kind: "signal", id, sender, answered });
        }
    }

    // (b) unread tray packages (the inbox root as it was when the retire
    // began: K2's own notices from the steps above are not senders' items).
    // They stay in the archive.
    let _ = path;
    for item in tray {
        let answered = match local_sender_path(&item.from) {
            Some(p) if notice_to(&p, agent, "package", &item.id, &hint) => "notice",
            _ => "owner",
        };
        out.push(Queued { kind: "tray", id: item.id, sender: item.from, answered });
    }

    // (c) queued Thread / project lines (the delivery journal, 0267): the
    // row goes; the lane's later inject (if any) meets the refusal too.
    let rows = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::delivery_journal::pending(&conn).unwrap_or_default()
    };
    for row in rows {
        let body: Value = serde_json::from_str(&row.body).unwrap_or(Value::Null);
        let target = body.get("path").or_else(|| body.get("addr")).and_then(Value::as_str).unwrap_or("");
        let hit = ar::project_id_for_path(target)
            .or_else(|| crate::sidecar_routes::workspace_by_token(target).map(|w| w.id))
            .is_some_and(|p| p == project_id);
        if !hit {
            continue;
        }
        let sender = body.get("from").and_then(Value::as_str).unwrap_or("unknown").to_string();
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = k2_core::delivery_journal::finish(&conn, &row.id);
        }
        let answered = match local_sender_path(&sender) {
            Some(p) if notice_to(&p, agent, if row.kind == "project" { "project line" } else { "Thread line" }, &row.id, &hint) => "notice",
            _ => "owner",
        };
        out.push(Queued { kind: if row.kind == "project" { "project" } else { "thread" }, id: row.id, sender, answered });
    }

    // (c2) messages held because a prompt was open on its screen, or while
    // its session was gone.
    // Those ended right after the row went in, then any held since.
    for e in held.into_iter().chain(crate::held_messages::end_for_retired(project_id)) {
        out.push(Queued { kind: "held", id: e.id, sender: e.sender, answered: if e.told { "notice" } else { "owner" } });
    }

    // (d) its own queued outgoing federation items: dead-lettered, never
    // sent (sending now would be the retired agent acting).
    let handle = agent.to_ascii_lowercase();
    for item in k2_core::federation::outbox::list_all() {
        let Ok(env) = serde_json::from_slice::<k2_core::federation::envelope::FederationEnvelope>(&item.bytes) else { continue };
        let mine = match &env.payload.signal.from {
            k2_core::awareness::AgentAddress::Agent { workspace, name } => workspace.0 == project_id || name.eq_ignore_ascii_case(&handle),
            k2_core::awareness::AgentAddress::Workspace { workspace } => workspace.0 == project_id,
            _ => false,
        };
        if mine && k2_core::federation::outbox::dead_letter(&item, "sender_retired").is_ok() {
            outbox_dead.push(item.msg_uuid.clone());
        }
    }
    outbox_dead.sort();
    (out, outbox_dead)
}

/// The one owner note for senders retire couldn't notify itself
/// (federated senders, people, unknown).
fn owner_note(agent: &str, queued: &[Queued]) -> Option<String> {
    let left: Vec<&Queued> = queued.iter().filter(|q| q.answered == "owner").collect();
    if left.is_empty() {
        return None;
    }
    let lines: Vec<String> = left.iter().map(|q| format!("- {} {} from {}", q.kind, q.id, q.sender)).collect();
    let title = format!("{agent} was retired with {} queued item(s) for you to answer", left.len());
    let body = format!(
        "These items were waiting for {agent} when it was retired. They were not delivered, and {} couldn't tell their senders itself (a person, or an agent on another server, which learns on its next send). They stay in the archive.\n\n{}",
        k2_core::brand::PRODUCT_NAME,
        lines.join("\n")
    );
    crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], "agent-retire", &title, &body).ok().map(|f| f.id)
}

/// What a `set` names, checked: the agent, the note and the successor.
struct Asked {
    ws: crate::sidecar_routes::Workspace,
    note: String,
    successor: String,
    warnings: Vec<String>,
    dry_run: bool,
}

/// Read and check a [`SET`] body: the agent is there and works here, the
/// note fits, the successor is someone else. Changes nothing.
fn asked(body: &[u8]) -> Result<Asked, CliResponse> {
    let b: SetBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return Err(refuse(400, "bad_request", format!("the body is JSON {{q, note, successor, dryRun}}: {e}"))),
    };
    let q = b.q.trim();
    if q.is_empty() {
        return Err(refuse(400, "bad_request", "name the agent: {\"q\": \"<handle>\"}"));
    }
    let Some(ws) = crate::sidecar_routes::workspace_by_token(q) else {
        return Err(crate::workspace_routes::workspace_not_found_response(q));
    };
    let note = match ar::check_note(&b.note) {
        Ok(n) => n,
        Err(e) => return Err(refuse(400, "note_too_long", e)),
    };
    let mut warnings: Vec<String> = Vec::new();
    let successor = match ar::parse_successor(&b.successor) {
        Ok(ar::Successor::None) => String::new(),
        Ok(ar::Successor::Remote(a)) => a,
        Ok(ar::Successor::Local(h)) => {
            let Some(s) = crate::sidecar_routes::workspace_by_token(&h) else {
                return Err(refuse(400, "bad_successor", format!("no local agent with the handle '{h}' (a successor on another server is agent::host)")));
            };
            if s.id == ws.id {
                return Err(refuse(400, "bad_successor", "an agent can't be its own successor"));
            }
            if ar::is_retired(&s.id) {
                warnings.push(format!("the successor {h} is retired too: senders follow the chain one hop at a time"));
            }
            s.handle
        }
        Err(e) => return Err(refuse(400, "bad_successor", e)),
    };
    if let Some(r) = ar::retirement(&ws.id) {
        return Err(answer(
            409,
            json!({ "ok": false, "error": { "code": "already_retired", "hint": format!("{} was retired on {}; `{CLI_NAME} agent status {}` shows it", ws.handle, ar::date_of(r.retired_at), ws.handle) } }),
        ));
    }
    Ok(Asked { ws, note, successor, warnings, dry_run: b.dry_run })
}

/// [`asked`] for a card: could this still be done?
pub(crate) fn check_set(body: &[u8]) -> Result<(), CliResponse> {
    asked(body).map(|_| ())
}

/// `POST /cli/agent/retirement/set`.
pub fn handle_set(caller: Caller, is_post: bool, body: &[u8], ingress: &str) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    let person = match person_of(&caller) {
        Ok(p) => p,
        Err((code, err, hint)) => {
            if !matches!(caller, Caller::Invalid) {
                audit(AUDIT_RETIRE, &caller.audit_user(), format!("refused: {err}"), ingress);
            }
            return refuse(code, err, hint);
        }
    };
    let Asked { ws, note, successor, mut warnings, dry_run } = match asked(body) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let why = if note.is_empty() { format!("`{CLI_NAME} agent retire`, with no note") } else { note.clone() };
    if let Person::AdminAgent(me) = &person {
        if let Err(r) = crate::admin_agent::act::retirement_step(me, &ws.id, "retire", &why) {
            return r;
        }
    }
    let inv = inventory(&ws.id, &ws.path);
    let poc = poc_projects(&ws.id);
    if !poc.is_empty() {
        warnings.push(format!(
            "{} is the Point of Contact for: {}. The projects keep naming it; reassign with `{CLI_NAME} project poc <project> <successor>`.",
            ws.handle,
            poc.join(", ")
        ));
    }
    let apps = apps_serving(&ws.id);
    let checklist = credential_checklist(&ws.id, &ws.path);
    let plan = json!({
        "sessions": inv.sessions.iter().map(|(k, s, _)| json!({ "key": k, "sessionId": s })).collect::<Vec<_>>(),
        "legacyTerminals": inv.legacy,
        "heartbeats": inv.heartbeats.iter().map(|(n, k)| json!({ "name": n, "kind": k })).collect::<Vec<_>>(),
        "jobs": inv.jobs.iter().map(|(id, n)| json!({ "id": id, "name": n })).collect::<Vec<_>>(),
        "computeGrants": inv.compute_grants,
        "gitGrants": inv.git_grants,
        "switchesOff": switches_off().iter().map(|(t, c)| match c { Some(c) => format!("{t}:{c}"), None => t.to_string() }).collect::<Vec<_>>(),
        "appsServing": apps,
        "pocOf": poc,
    });
    if dry_run {
        // Changes nothing: the plan, the checklist and
        // the PoC warning.
        return answer(
            200,
            json!({
                "ok": true,
                "dryRun": true,
                "agent": ws.handle,
                "workspaceId": ws.id,
                "note": note,
                "successor": successor,
                "shownToAnyone": SHOWN_TO_ANYONE,
                "plan": plan,
                "warnings": warnings,
                "credentials": checklist,
            }),
        );
    }
    // A detached ptyd session (a daemon restart or hand-off in progress)
    // can't be killed from here: refuse rather than leave it running.
    if inv.sessions.iter().any(|(_, _, detached)| *detached) {
        return refuse(409, "daemon_restarting", format!("a session of {} is between daemons (a restart is under way); try again in a minute", ws.handle));
    }

    // The peers that could reach it now, before its switches go off.
    let peers: Vec<String> = if k2_core::federation::roster::is_addressable(&ws.path) {
        k2_core::federation::peers::PeerStore::load()
            .map(|s| {
                s.list()
                    .iter()
                    .filter(|p| p.trust == k2_core::federation::peers::PeerTrust::Trusted)
                    .map(|p| p.fingerprint.clone())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    // The queued tray items as they are now, before any step writes its
    // own notice into the inbox.
    let tray_before = k2_core::inbox::list_root(Path::new(&ws.path));
    let at = now_ms();
    let row = ar::Retirement {
        project_id: ws.id.clone(),
        retired_at: at,
        retired_by: person.label(),
        door: person.door().to_string(),
        note: note.clone(),
        successor: successor.clone(),
    };
    // (1) Refuse wakes: the row first.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = ar::set(&conn, &row, &peers) {
            if e == "already_retired" {
                return refuse(409, "already_retired", format!("{} is already retired", ws.handle));
            }
            return refuse(503, "store_unavailable", e);
        }
    }
    let mut steps: Vec<Value> = vec![step("refuse-wakes", "done", json!({ "peersInSnapshot": peers.len() }))];
    // Messages held for it end at once, answered (step 5 lists them): the
    // held-message loop would end them too now, unlisted.
    let held_ended = crate::held_messages::end_for_retired(&ws.id);

    // (2) Close sessions, under the canonical key's spawn lock: a racing
    // canonical spawn either finished (and is stopped now) or sees the row.
    // Its agent panes end first, on purpose (a takeover waiting too), and
    // what they held is answered: never the child's exit's "pane ended".
    let (stopped, pane_ended) = {
        let lock = crate::spawn::canonical_spawn_lock(&crate::canonical_session::canonical_key_for(&ws.id));
        let _g = lock.lock();
        let pane_ended = crate::pane_deliveries::end_for_retired(&ws.id, &crate::v2_session_map::workspace_session_ids(&ws.id, &ws.path));
        (crate::v2_session_map::stop_workspace_sessions(&ws.id, &ws.path), pane_ended)
    };
    let mut legacy_killed: Vec<String> = Vec::new();
    {
        let manager = k2_core::terminal::shared();
        let mut manager = manager.lock();
        for id in legacy_terminals_locked(&manager, &ws.path) {
            if manager.kill(&id).is_ok() {
                legacy_killed.push(id);
            }
        }
    }
    // Kept over a restart but not adopted yet (whether it was retired
    // couldn't be read then): ended now.
    let not_adopted = crate::ptyd_adopt::end_waiting_for(&ws.id, &ws.path);
    steps.push(match &stopped {
        Ok(keys) => step("close-sessions", "done", json!({ "sessions": keys, "legacyTerminals": legacy_killed, "notAdopted": not_adopted })),
        Err(e) => step("close-sessions", "failed", json!({ "error": e, "legacyTerminals": legacy_killed })),
    });

    // (3) Revoke.
    let passports = crate::session_token::revoke_workspace_passports(&ws.id);
    steps.push(step("revoke-passports", "done", json!({ "count": passports.len() })));
    // Its nodes as they are now, and the secrets a person shared with its
    // compute jobs: bringing it back never returns them.
    let taken = crate::compute_node_taken::take(&crate::compute_node_taken::Mark::workspace(&ws.id, &person.label()), || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let nodes = k2_core::compute::access::granted_nodes(&conn, &ws.id);
        let done: Vec<String> = nodes.into_iter().filter(|n| k2_core::compute::store::revoke_grant(&conn, n, &ws.id).unwrap_or(false)).collect();
        let git = conn.execute("DELETE FROM compute_git_grants WHERE workspace_id = ?1", [&ws.id]).unwrap_or(0);
        Ok::<_, std::convert::Infallible>((done, git))
    });
    let ((grants_revoked, git_revoked), shares) = match taken {
        Ok(v) => v,
        Err(never) => match never {},
    };
    steps.push(step("revoke-compute-grants", "done", json!({ "nodes": grants_revoked, "gitGrants": git_revoked })));
    steps.push(match shares {
        Ok(names) => step("remove-compute-secrets", "done", json!({ "secrets": names })),
        Err(e) => step("remove-compute-secrets", "failed", json!({ "error": e.code, "hint": e.hint })),
    });
    let cancel_body = json!({ "filter": { "scope": "workspace", "workspace": ws.id, "state": "any" }, "force": true }).to_string();
    steps.push(match crate::compute_views::job_cancel(&crate::caller_who::Who::Owner, cancel_body.as_bytes()) {
        Ok(v) => step("cancel-compute-jobs", "done", json!({ "count": v.get("count").cloned().unwrap_or(json!(0)), "skipped": v.get("skipped").cloned().unwrap_or(json!([])) })),
        Err(e) => step("cancel-compute-jobs", "failed", json!({ "error": e.code, "hint": e.hint })),
    });
    let mut runs_killed: Vec<String> = Vec::new();
    for (job_id, _) in &inv.jobs {
        if let Some(run) = crate::jobs::kill(job_id, "retire") {
            runs_killed.push(run);
        }
    }
    // Disabled jobs may still have a run going: every job of the workspace.
    {
        let all: Vec<String> = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::jobs::list(&conn, Some(&ws.id)).map(|l| l.into_iter().map(|j| j.id).collect()).unwrap_or_default()
        };
        for id in all.iter().filter(|id| !inv.jobs.iter().any(|(j, _)| j == *id)) {
            if let Some(run) = crate::jobs::kill(id, "retire") {
                runs_killed.push(run);
            }
        }
    }
    steps.push(step("kill-job-runs", "done", json!({ "runs": runs_killed })));
    // Its open cards close before its switches go off: questions and
    // secret cards whatever the card tiers say (a secret is never sealed to
    // it), and permission cards with what each held denied. Nothing of it
    // is sent to the agent.
    let questions = crate::general_cards::close_for_retired(&ws.id, &person.label());
    let requests = crate::permission::answer::close_for_retired(&ws.id);
    steps.push(step("close-cards", "done", json!({ "questions": questions, "permissionCards": requests })));
    let mut off: Vec<String> = Vec::new();
    let mut failed_off: Vec<String> = Vec::new();
    let sw = crate::sidecar_routes::Workspace { id: ws.id.clone(), path: ws.path.clone(), handle: ws.handle.clone() };
    for (toggle, core) in switches_off() {
        let name = match core {
            Some(c) => format!("{toggle}:{c}"),
            None => toggle.to_string(),
        };
        let r = crate::agent_access::write_switch(&crate::permission::actions::Answerer::OwnerToken, toggle, &sw, core, false, ingress);
        if r.status.starts_with("200") {
            off.push(name);
        } else {
            failed_off.push(format!("{name} ({})", r.status));
        }
    }
    // Not switches of `/cli/agent-access/set`: the approvals it may ask
    // for, and a K5 Admin Agent's role (bringing it back never returns
    // that: the owner turns it on again).
    let (site_grants, approvals, admin_agent) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let site = conn.execute("DELETE FROM site_open_grants WHERE workspace_id = ?1", [&ws.id]).unwrap_or(0);
        let now = now_ms() / 1000;
        let approvals = k2_core::approve_requests::set_agent(&conn, &ws.id, false, &person.label(), now).is_ok();
        // The settings beside the switches: sending email ("Let this agent
        // send email" and its notices) and its databases, explicitly off
        // (an unset one follows the server's default).
        match conn.execute("UPDATE projects SET mail_agent_send = 'off', db_agent_access = 'off' WHERE id = ?1", [&ws.id]) {
            Ok(_) => off.extend(["mail_agent_send".to_string(), "db_agent_access".to_string()]),
            Err(e) => failed_off.push(format!("mail_agent_send, db_agent_access ({e})")),
        }
        match k2_core::email_notify::set_agent_off(&conn, &ws.id, "retired", now) {
            Ok(_) => off.push("email_notices".to_string()),
            Err(e) => failed_off.push(format!("email_notices ({e})")),
        }
        // A K5 Admin Agent's role, if it has one (what `admin_agent::set_agent`
        // does to turn it off, counted: a failed read never leaves it on).
        let was_admin = match conn.execute("DELETE FROM admin_agents WHERE workspace_id = ?1", [ws.id.trim()]) {
            Ok(n) => n > 0,
            Err(e) => {
                failed_off.push(format!("admin_agent ({e})"));
                false
            }
        };
        if was_admin {
            if let Err(e) = ar::mark_admin_agent(&conn, &ws.id) {
                failed_off.push(format!("admin_agent (not noted: {e})"));
            }
            off.push("admin_agent".to_string());
        }
        (site, approvals, was_admin)
    };
    if admin_agent {
        audit("admin_agent.switch", &person.label(), format!("agent {} off: it was retired", ws.id), ingress);
        crate::admin_agent::routes::teach(&ws.id);
    }
    if !approvals {
        failed_off.push("approval_agents".to_string());
    }
    steps.push(step(
        "switches-off",
        if failed_off.is_empty() { "done" } else { "failed" },
        json!({ "off": off, "failed": failed_off, "siteOpenGrants": site_grants, "approvalAgent": approvals }),
    ));

    // (4) Schedules off in the database.
    let (hb_off, jobs_off) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let hb = conn.execute("UPDATE workspace_heartbeats SET enabled = 0 WHERE project_id = ?1 AND enabled != 0", [&ws.id]).unwrap_or(0);
        // The run that was going was stopped above, so its claim ends here.
        // Left behind, it would hold back the next run (and a reminder's new
        // time) after the agent is brought back.
        if let Err(e) = conn.execute("UPDATE workspace_heartbeats SET in_flight_started_at = NULL WHERE project_id = ?1", [&ws.id]) {
            k2_core::log_debug!("[retire] {}: a stopped run keeps its claim: {e}", ws.handle);
        }
        let mut jobs = 0usize;
        for (id, _) in &inv.jobs {
            if k2_core::jobs::set_enabled(&conn, id, false, "retire", chrono::Utc::now()).is_ok() {
                jobs += 1;
            }
        }
        (hb, jobs)
    };
    steps.push(step("disable-schedules", "done", json!({ "heartbeats": hb_off, "jobs": jobs_off })));

    // (5) Queued items: answered, never delivered.
    let hb_names: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.prepare("SELECT name FROM workspace_heartbeats WHERE project_id = ?1")
            .and_then(|mut s| s.query_map([&ws.id], |r| r.get(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default()
    };
    let (mut queued, outbox_dead) = answer_queued(&ws.id, &ws.path, &ws.handle, &hb_names, tray_before, held_ended);
    // (c3) what its agent panes held: each sender is told where it looks.
    queued.extend(pane_ended.into_iter().map(|(id, sender)| Queued { kind: "pane", id, sender, answered: "notice" }));
    let owner_note_id = owner_note(&ws.handle, &queued);
    steps.push(step("answer-queued", "done", json!({ "items": queued, "outboxDeadLettered": outbox_dead, "ownerNote": owner_note_id })));

    // (6) One audit row: counts and ids, never message content.
    let summary = json!({
        "agent": ws.handle,
        "workspaceId": ws.id,
        "door": person.door(),
        "note": note,
        "successor": successor,
        "sessions": stopped.clone().unwrap_or_default(),
        "legacyTerminals": legacy_killed,
        "passports": passports.len(),
        "computeGrants": grants_revoked,
        "gitGrants": git_revoked,
        "jobRuns": runs_killed,
        "switchesOff": off.len(),
        "heartbeatsOff": hb_off,
        "jobsOff": jobs_off,
        "queued": queued.iter().map(|q| format!("{}:{}:{}", q.kind, q.id, q.sender)).collect::<Vec<_>>(),
        "outbox": outbox_dead,
        "peers": peers.len(),
    });
    audit(AUDIT_RETIRE, &person.label(), format!("ok {}", summary), ingress);
    if let Person::AdminAgent(me) = &person {
        let reverse = format!("Bring it back: `{CLI_NAME} agent unretire {}`. Nothing that was turned off comes back by itself.", ws.handle);
        crate::admin_agent::act::retirement_done(me, &ws.id, crate::admin_agent::undo::RETIRED, &format!("retired {} (it is kept)", ws.handle), &why, &reverse);
    }
    lists_changed();

    answer(
        200,
        json!({
            "ok": true,
            "retired": true,
            "agent": ws.handle,
            "workspaceId": ws.id,
            "at": at,
            "door": person.door(),
            "note": note,
            "successor": successor,
            "shownToAnyone": SHOWN_TO_ANYONE,
            "steps": steps,
            "warnings": warnings,
            "appsServing": apps_serving(&ws.id),
            "credentials": checklist,
        }),
    )
}

/// [`legacy_terminals`] on a manager the caller already holds.
fn legacy_terminals_locked(manager: &k2_core::terminal::TerminalManager, path: &str) -> Vec<String> {
    let root = path.trim_end_matches('/');
    if root.is_empty() {
        return Vec::new();
    }
    manager
        .list_terminal_ids()
        .into_iter()
        .filter(|(_, cwd)| {
            let c = cwd.trim_end_matches('/');
            c == root || c.starts_with(&format!("{root}/"))
        })
        .map(|(id, _)| id)
        .collect()
}

/// Read and check a [`CLEAR`] body: the agent is there, and retired.
fn asked_back(body: &[u8]) -> Result<crate::sidecar_routes::Workspace, CliResponse> {
    let b: ClearBody = serde_json::from_slice(body).map_err(|e| refuse(400, "bad_request", format!("the body is JSON {{q}}: {e}")))?;
    let q = b.q.trim();
    if q.is_empty() {
        return Err(refuse(400, "bad_request", "name the agent by its handle: {\"q\": \"<handle>\"}"));
    }
    let Some(ws) = crate::sidecar_routes::workspace_by_token(q) else {
        return Err(crate::workspace_routes::workspace_not_found_response(q));
    };
    if ar::retirement(&ws.id).is_none() {
        return Err(refuse(409, "not_retired", format!("{} is not retired", ws.handle)));
    }
    Ok(ws)
}

/// [`asked_back`] for a card: could this still be done?
pub(crate) fn check_clear(body: &[u8]) -> Result<(), CliResponse> {
    asked_back(body).map(|_| ())
}

/// What of the agent's is off now, by name, and where a person turns each
/// on. Which permissions it had isn't kept, so those have their place only.
fn still_off(ws: &crate::sidecar_routes::Workspace) -> Value {
    let names = |reminders: bool| -> Vec<String> {
        k2_core::db::read(|c| {
            c.prepare(
                "SELECT name FROM workspace_heartbeats WHERE project_id = ?1 AND enabled = 0 AND archived_at IS NULL AND retired_at IS NULL \
                 AND (COALESCE(kind, 'heartbeat') = 'reminder') = ?2 ORDER BY name",
            )
            .and_then(|mut s| s.query_map(rusqlite::params![ws.id, reminders], |r| r.get(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default()
        })
    };
    let jobs: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::list(&conn, Some(&ws.id)).map(|l| l.into_iter().filter(|j| !j.enabled).map(|j| j.name).collect()).unwrap_or_default()
    };
    let page = format!("Settings → Workspaces / Agents → {}", ws.handle);
    json!({
        "heartbeats": names(false),
        "reminders": names(true),
        "jobs": jobs,
        "where": {
            "heartbeats": format!("{page} → Heartbeats"),
            "reminders": format!("`{CLI_NAME} remind snooze <name> <when>` gives one a new time"),
            "jobs": "Settings → Jobs",
            "permissions": format!("{page} → Permissions"),
        },
    })
}

/// [`still_off`] in words, for the card's answer.
pub(crate) fn off_words(off: &Value) -> String {
    let mut out = String::new();
    for (key, label) in [("heartbeats", "Heartbeats"), ("reminders", "Reminders"), ("jobs", "Jobs")] {
        let names: Vec<&str> = off[key].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        if !names.is_empty() {
            out.push_str(&format!("{label} still off: {} ({}). ", names.join(", "), off["where"][key].as_str().unwrap_or_default()));
        }
    }
    out.push_str(&format!("Its permissions are off ({}).", off["where"]["permissions"].as_str().unwrap_or("Settings")));
    if off["adminAgent"] == true {
        out.push_str(&format!(" It was an Admin Agent and isn't one now: {}.", off["where"]["adminAgent"].as_str().unwrap_or_default()));
    }
    out
}

/// `POST /cli/agent/retirement/clear` (unretire): whoever may retire.
pub fn handle_clear(caller: Caller, is_post: bool, body: &[u8], ingress: &str) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    let person = match person_of(&caller) {
        Ok(p) => p,
        Err((code, err, hint)) => {
            if !matches!(caller, Caller::Invalid) {
                audit(AUDIT_UNRETIRE, &caller.audit_user(), format!("refused: {err}"), ingress);
            }
            return refuse(code, err, hint);
        }
    };
    let ws = match asked_back(body) {
        Ok(ws) => ws,
        Err(r) => return r,
    };
    let why = format!("`{CLI_NAME} agent unretire`");
    if let Person::AdminAgent(me) = &person {
        if let Err(r) = crate::admin_agent::act::retirement_step(me, &ws.id, "unretire", &why) {
            return r;
        }
    }
    let (cleared, was_admin) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let was = ar::was_admin_agent(&conn, &ws.id);
        (ar::clear(&conn, &ws.id), was)
    };
    match cleared {
        Ok(true) => {}
        Ok(false) => return refuse(409, "not_retired", format!("{} is not retired", ws.handle)),
        Err(e) => return refuse(503, "store_unavailable", e),
    }
    audit(AUDIT_UNRETIRE, &person.label(), format!("ok {} ({}) door={}", ws.handle, ws.id, person.door()), ingress);
    lists_changed();
    if let Person::AdminAgent(me) = &person {
        let reverse = format!("Retire it again: `{CLI_NAME} agent retire {}`.", ws.handle);
        crate::admin_agent::act::retirement_done(me, &ws.id, crate::admin_agent::undo::BROUGHT_BACK, &format!("brought {} back", ws.handle), &why, &reverse);
    }
    let mut off = still_off(&ws);
    if was_admin {
        off["adminAgent"] = json!(true);
        off["where"]["adminAgent"] = json!(format!("the owner turns it on again: `{CLI_NAME} admin-agent on {}`", ws.handle));
    }
    answer(200, json!({ "ok": true, "unretired": true, "agent": ws.handle, "workspaceId": ws.id, "nothingRestored": NOTHING_RESTORED, "off": off }))
}

/// `GET /cli/agent/retirement/status?q=`.
pub fn handle_status(caller: Caller, params: &HashMap<String, String>) -> CliResponse {
    if matches!(caller, Caller::Invalid | Caller::WrongCredential) {
        return refuse(401, "unauthorized", "the owner token, a login or an agent passport");
    }
    let q = params.get("q").map(String::as_str).unwrap_or("").trim();
    if q.is_empty() {
        return refuse(400, "bad_request", "name the agent: ?q=<handle>");
    }
    let Some(ws) = crate::sidecar_routes::workspace_by_token(q) else {
        return crate::workspace_routes::workspace_not_found_response(q);
    };
    let Some(r) = ar::retirement(&ws.id) else {
        return answer(200, json!({ "ok": true, "agent": ws.handle, "workspaceId": ws.id, "retired": false }));
    };
    let mut out = json!({
        "ok": true,
        "agent": ws.handle,
        "workspaceId": ws.id,
        "retired": true,
        "at": r.retired_at,
        "note": ar::sanitize_note(&r.note),
        "successor": r.successor,
    });
    // Who still calls it (sender addresses), only for
    // people at Admin and above.
    if sees_counts(&caller) {
        let (refusals, peers) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            (ar::refusals(&conn, &ws.id), ar::snapshot_peers(&conn, &ws.id).len())
        };
        out["retiredBy"] = json!(r.retired_by);
        out["door"] = json!(r.door);
        out["peersInSnapshot"] = json!(peers);
        out["refusals"] = json!(refusals);
        let mut by_path: BTreeMap<String, i64> = BTreeMap::new();
        for x in &refusals {
            *by_path.entry(x.path.clone()).or_default() += x.count;
        }
        out["refusalCounts"] = json!(by_path);
    }
    answer(200, out)
}

/// A [`SET`] or [`CLEAR`] from either door. An agent that is an Admin Agent
/// now (`admin_agent::identify`, with all its conditions) acts as one; any
/// other caller is taken as it came.
pub(crate) fn change(route: &str, caller: Caller, at: crate::routes::dispatcher::Ingress, body: &[u8], ingress: &str) -> CliResponse {
    let caller = match &caller {
        Caller::Agent(_) => crate::admin_agent::identify(&caller, at).map(Caller::AdminAgent).unwrap_or(caller),
        _ => caller,
    };
    let me = match &caller {
        Caller::AdminAgent(me) => Some(me.clone()),
        _ => None,
    };
    let step = || if route == SET { handle_set(caller, true, body, ingress) } else { handle_clear(caller, true, body, ingress) };
    match me {
        Some(me) => crate::admin_agent::act::watched(&me, route, step),
        None => step(),
    }
}

/// One request to [`serve_tcp`], as the dispatcher read it.
pub(crate) struct TcpRequest<'a> {
    pub is_post: bool,
    pub path: &'a str,
    /// The effective auth query.
    pub query: &'a str,
    pub bearer: Option<&'a str>,
    pub owner_token: &'a str,
    /// Where it came in.
    pub ingress: crate::routes::dispatcher::Ingress,
}

/// The TCP door for [`SET`], [`CLEAR`], [`STATUS`] and [`RESOLVE`]
/// (`routes/dispatcher.rs`). `true`: the dispatcher ends the connection
/// (an over-cap body).
pub(crate) async fn serve_tcp(stream: &mut tokio::net::TcpStream, buf: &mut [u8], req: TcpRequest<'_>) -> bool {
    use tokio::io::AsyncReadExt;
    let TcpRequest { is_post, path, query, bearer, owner_token, ingress } = req;
    let route = path.split('?').next().unwrap_or(path).to_string();
    let caller = crate::sidecar_routes::caller_from_tcp(&route, query, bearer, owner_token);
    if route == STATUS || route == RESOLVE {
        if is_post {
            let _ = stream.read(buf).await;
            let r = CliResponse::method_not_allowed();
            crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
            return false;
        }
        let params = crate::routes::http::parse_params(path, query);
        let r = tokio::task::spawn_blocking(move || {
            if route == STATUS {
                handle_status(caller, &params)
            } else {
                let ws = match &caller {
                    Caller::Agent(a) => Some(a.project_id.clone()),
                    Caller::AdminAgent(a) => Some(a.workspace_id().to_string()),
                    Caller::Shell { project_id } => Some(project_id.clone()),
                    Caller::Owner | Caller::Login { .. } => None,
                    Caller::WrongCredential | Caller::Invalid => {
                        return refuse(401, "unauthorized", "the owner token, a login or an agent passport");
                    }
                };
                crate::address_resolve::handle_resolve(&params, ws.as_deref())
            }
        })
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
        crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
        return false;
    }
    if !is_post {
        let _ = stream.read(buf).await;
        let r = CliResponse::method_not_allowed();
        crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
        return false;
    }
    let body = match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
        Ok(b) => b,
        Err(refused) => {
            let r = refuse(413, "body_too_large", "request bodies here are at most 8 KiB");
            crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
            return true;
        }
    };
    let r = tokio::task::spawn_blocking(move || change(&route, caller, ingress, &body, "cli"))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

/// The paths [`serve_tcp`] answers.
pub fn is_route(path: &str) -> bool {
    matches!(path, SET | CLEAR | STATUS | RESOLVE)
}

#[cfg(test)]
#[path = "agent_retirement_routes_tests.rs"]
mod tests;
