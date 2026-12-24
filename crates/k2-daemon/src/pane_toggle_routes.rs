//! The toggle's routes, "Use the agent pane" (§8; S8a). The state and the
//! checks are `k2_core::pane::toggle`'s; these classify the caller, answer,
//! audit and tell other clients.
//!
//! ```text
//! GET  /cli/pane/support [?provider=<id>]   every provider's state, and the
//!                                           provider of each preset; or one row
//! POST /cli/pane/provider provider=<id> pane=on|off
//!                                           the server's switch; 405 on GET
//! GET  /cli/pane/workspace workspace=<ws>   a workspace's override and what applies
//! POST /cli/pane/workspace workspace=<ws> pane=on|off|inherit
//!                                           the workspace's switch
//! ```
//!
//! The TCP door serves all four; the cell socket serves the two reads
//! ([`cell_caller`]), as every agent GET verb is served there.
//!
//! Parameters ride the query string (both CLIs) or a JSON object body (the
//! settings page): `pane` is `on`, `off`, `inherit`, `true` or `false`.
//!
//! **Answers.** A provider row is `{"provider","pane","supported","note"}`
//! (the support list holds all four, in order: grok, agy, claude, codex,
//! with `"presets": {<preset id>: <provider id> | null}` beside it). A
//! workspace is `{"workspace","override","effective","source","provider",
//! "provider_supported"}`: `override` null is inherit, `source` is
//! `workspace`, `provider` or `unsupported`, and `provider` is the pinned
//! chat's harness, else the default agent's (display only). A set answers
//! the same object plus `"changed"`. An error is
//! `{"error":{"code","hint"}}`: `not_found` (404), `usage` (400),
//! `pane_unsupported` (409: "The <Product> agent pane isn't available for
//! <provider> yet."), `pane_needs_person`, `pane_needs_owner_or_admin`,
//! `admin_only`, `not_connected`, `wrong_credential`, `invalid_token`
//! (403).
//!
//! **Who**:
//! - The provider switch is server-wide: the owner token, or an Owner or
//!   Admin login. A person's shell tab gets `pane_needs_owner_or_admin`; an
//!   agent `pane_needs_person`; a Member login `admin_only` (the route
//!   table's Admin floor stops it first).
//! - The workspace switch: those, and a person's own shell tab for the
//!   workspace it is in.
//! - The support list: anyone past the Member floor, an agent included.
//! - A workspace's state: whoever may open that workspace's terminals (the
//!   terminal access check, `not_connected` when not); an agent always
//!   reads its own.
//!
//! **Agent or person** ([`pane_caller`]): a passport is a person's shell tab
//! only when its session's recorded origin says so (
//! `crate::session_origin`: a person's credential opened a plain login
//! shell `tab-*`), and the session is live. Every other session is an
//! agent, whatever CLI it runs.
//!
//! Known limit (accepted): a process running as the server's own user,
//! outside the folder fence, isn't stopped by the session origin; the
//! folder fence closes it.
//!
//! **Audit.** Every set, and every set refused for any reason, leaves one
//! auth-audit line (`pane-switch`): who (the login or the owner's name), the
//! switch, the old and new words, or why it was refused. Only known ids and
//! resolved handles are written; any other text the caller sent is
//! `<unknown, N chars>`. Reads are not audited. A change tells the clients:
//! `sync:settings` for the provider switch, `sync:projects` for a
//! workspace's; a no-op tells nobody.

use std::collections::HashMap;

use k2_core::agent_hooks::HookEvent;
use k2_core::pane::toggle::{self, Change, SetError};
use k2_core::{cli_name, product_name};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::{AgentCaller, Caller};

pub const SUPPORT: &str = "/cli/pane/support";
pub const PROVIDER: &str = "/cli/pane/provider";
pub const WORKSPACE: &str = "/cli/pane/workspace";

/// The dispatcher's one row for "Use the agent pane" (S8a): GET
/// /cli/pane/support, POST /cli/pane/provider, GET|POST /cli/pane/workspace,
/// served by [`serve_tcp`]. The passport is classified like
/// /cli/agent/harness.
pub(crate) fn owns(path: &str) -> bool {
    matches!(path, SUPPORT | PROVIDER | WORKSPACE)
}

/// An agent asked to flip a switch.
pub const NEEDS_PERSON: &str = "pane_needs_person";
/// A shell tab asked to flip the server-wide provider switch.
pub const NEEDS_OWNER_OR_ADMIN: &str = "pane_needs_owner_or_admin";

/// The longest caller text an audit line counts the length of exactly.
const AUDIT_LEN_CAP: usize = 1000;

/// What the handlers read and write: the current gates in production
/// ([`Today`]), any gates in the tests. The change events go through it too,
/// so a test sees each one.
trait Pane {
    fn states(&self) -> Vec<toggle::ProviderState>;
    fn set_provider(&self, provider: &str, on: bool) -> Result<Change<bool>, SetError>;
    fn workspace_state(&self, project_id: &str) -> Result<toggle::WorkspaceState, SetError>;
    fn set_workspace(&self, project_id: &str, value: Option<bool>) -> Result<Change<Option<bool>>, SetError>;
    fn emit(&self, event: HookEvent);
}

/// Production: [`toggle`]'s gateless functions, the current gates.
struct Today;

impl Pane for Today {
    fn states(&self) -> Vec<toggle::ProviderState> {
        toggle::provider_states()
    }
    fn set_provider(&self, provider: &str, on: bool) -> Result<Change<bool>, SetError> {
        toggle::set_provider(provider, on)
    }
    fn workspace_state(&self, project_id: &str) -> Result<toggle::WorkspaceState, SetError> {
        toggle::workspace_state(project_id)
    }
    fn set_workspace(&self, project_id: &str, value: Option<bool>) -> Result<Change<Option<bool>>, SetError> {
        toggle::set_workspace(project_id, value)
    }
    fn emit(&self, event: HookEvent) {
        k2_core::agent_hooks::emit(event, Value::Null);
    }
}

fn refused(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

fn set_error(e: &SetError) -> CliResponse {
    let status = match e {
        SetError::UnknownProvider(_) | SetError::NoWorkspace(_) => "404 Not Found",
        SetError::Unsupported { .. } => "409 Conflict",
        SetError::Store(_) => "500 Internal Server Error",
    };
    refused(status, e.code(), e.hint())
}

/// Which switch a refusal is about: its hint names who may set it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Switch {
    Provider,
    Workspace,
}

fn needs_person(switch: Switch) -> CliResponse {
    let hint = match switch {
        Switch::Provider => concat!(
            "Whether a provider uses the ",
            product_name!(),
            " agent pane is the owner's or an Admin's choice: only the owner (the desktop app, or a terminal outside ",
            product_name!(),
            ") or an Owner or Admin login sets it. Ask your person to run `",
            cli_name!(),
            " llm pane <provider> on|off` from a terminal outside ",
            product_name!(),
            ", or to use Settings → Providers / Models. Nothing was changed."
        ),
        Switch::Workspace => concat!(
            "Whether a workspace uses the ",
            product_name!(),
            " agent pane is a person's choice: the owner (the desktop app, or a terminal outside ",
            product_name!(),
            "), an Owner or Admin login, or a person typing in their own ",
            product_name!(),
            " shell tab. Ask your person to run `",
            cli_name!(),
            " agent pane <workspace> on|off|inherit`. Nothing was changed."
        ),
    };
    refused("403 Forbidden", NEEDS_PERSON, hint)
}

/// A shell tab sets the switch of its own workspace.
const OWN_WORKSPACE_ONLY: &str = "own_workspace_only";

fn own_workspace_only() -> CliResponse {
    refused(
        "403 Forbidden",
        OWN_WORKSPACE_ONLY,
        concat!(
            "A shell tab sets this for its own workspace only. For another one, use a shell tab of that workspace, or a terminal outside ",
            product_name!(),
            ". Nothing was changed."
        ),
    )
}

fn needs_owner_or_admin() -> CliResponse {
    refused(
        "403 Forbidden",
        NEEDS_OWNER_OR_ADMIN,
        concat!(
            "The agent pane's provider switch is server-wide, so only the owner (the desktop app, or a terminal outside ",
            product_name!(),
            ") or an Owner or Admin login sets it; a ",
            product_name!(),
            " shell tab can't. From a shell tab you may set its own workspace: `",
            cli_name!(),
            " agent pane <workspace> on|off|inherit`. Nothing was changed."
        ),
    )
}

/// Who the log names: the owner's name for the owner token, else
/// the caller's label (`login:<name>`, `shell:<ws>`, `agent:<ws>`).
fn audit(caller: &Caller, outcome: &str, ingress: &str) {
    let mut ev = k2_core::auth_audit::AuditEvent::new(
        "pane-switch",
        &caller.audit_user(),
        outcome.to_string(),
        ingress,
        "-",
        "cli",
    );
    if matches!(caller, Caller::Owner) {
        ev = ev.with_actor(&k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken));
    }
    k2_core::auth_audit::record(&ev);
}

/// Caller text an audit line may not carry: `<unknown, N chars>`, the
/// count capped.
fn unknown_label(raw: &str) -> String {
    let n = raw.chars().count();
    if n > AUDIT_LEN_CAP {
        format!("<unknown, over {AUDIT_LEN_CAP} chars>")
    } else {
        format!("<unknown, {n} chars>")
    }
}

/// A provider as an audit line names it: a known id, else [`unknown_label`].
fn audit_provider(raw: &str) -> String {
    match toggle::provider(raw) {
        Some(p) => p.id.to_string(),
        None => unknown_label(raw),
    }
}

/// A workspace as an audit line names it: its handle once resolved, else
/// [`unknown_label`].
fn audit_workspace(raw: &str) -> String {
    match resolve(raw) {
        Ok(t) => t.handle,
        Err(_) => unknown_label(raw),
    }
}

/// The credential check every route makes: an App pass or no valid
/// credential is refused, with the code it is audited by.
fn credential(caller: &Caller) -> Result<(), (CliResponse, &'static str)> {
    match caller {
        Caller::WrongCredential => Err((
            refused(
                "403 Forbidden",
                "wrong_credential",
                concat!(
                    "the agent pane's switches take the owner token, a Connect login, or a ",
                    product_name!(),
                    " session passport (not an app pass, API key, or API cell)"
                ),
            ),
            "wrong_credential",
        )),
        Caller::Invalid => Err((refused("403 Forbidden", "invalid_token", "invalid or missing token"), "invalid_token")),
        _ => Ok(()),
    }
}

/// Who may flip `switch` (see the module doc). `Err`: the refusal and its code.
fn may_switch(caller: &Caller, switch: Switch) -> Result<(), (CliResponse, &'static str)> {
    credential(caller)?;
    match caller {
        Caller::Agent(_) => Err((needs_person(switch), NEEDS_PERSON)),
        Caller::Shell { .. } if switch == Switch::Provider => Err((needs_owner_or_admin(), NEEDS_OWNER_OR_ADMIN)),
        Caller::Login { username } => {
            use k2_core::connect_users::Role;
            match k2_core::connect_users::role_for_user(username) {
                Some(Role::Owner) | Some(Role::Admin) => Ok(()),
                other => {
                    let role = other.map(|r| r.as_wire()).unwrap_or("unknown");
                    Err((
                        refused(
                            "403 Forbidden",
                            "admin_only",
                            format!("the agent pane's switches need the owner or an Admin login; you are signed in as {role}"),
                        ),
                        "admin_only",
                    ))
                }
            }
        }
        _ => Ok(()),
    }
}

/// `pane=`: on → `Some(Some(true))`, off → `Some(Some(false))`, inherit →
/// `Some(None)`; anything else `None`.
fn pane_value(raw: &str) -> Option<Option<bool>> {
    match raw.trim() {
        "on" | "true" => Some(Some(true)),
        "off" | "false" => Some(Some(false)),
        "inherit" => Some(None),
        _ => None,
    }
}

fn word(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "inherit",
    }
}

fn param<'a>(params: &'a HashMap<String, String>, key: &str) -> &'a str {
    params.get(key).map(|s| s.trim()).unwrap_or("")
}

fn provider_row(s: &toggle::ProviderState) -> Value {
    json!({ "provider": s.provider, "pane": s.pane, "supported": s.supported, "note": s.note })
}

/// The handler, under the current gates.
pub fn handle(path: &str, is_post: bool, params: &HashMap<String, String>, caller: &Caller, ingress: &str) -> CliResponse {
    route(path, is_post, params, caller, ingress, &Today)
}

fn route(path: &str, is_post: bool, params: &HashMap<String, String>, caller: &Caller, ingress: &str, pane: &dyn Pane) -> CliResponse {
    match (path, is_post) {
        (SUPPORT, false) => support(params, caller, pane),
        (PROVIDER, true) => audited(caller, ingress, set_provider(params, caller, pane)),
        (WORKSPACE, false) => workspace_show(params, caller, pane),
        (WORKSPACE, true) => audited(caller, ingress, workspace_set(params, caller, pane)),
        (SUPPORT | PROVIDER, _) => CliResponse::method_not_allowed(),
        _ => CliResponse::not_found(),
    }
}

/// A set's answer and its audit outcome: one line per set, refused or not.
fn audited(caller: &Caller, ingress: &str, (r, outcome): (CliResponse, String)) -> CliResponse {
    audit(caller, &outcome, ingress);
    r
}

fn support(params: &HashMap<String, String>, caller: &Caller, pane: &dyn Pane) -> CliResponse {
    if let Err((r, _)) = credential(caller) {
        return r;
    }
    let states = pane.states();
    let one = param(params, "provider");
    if !one.is_empty() {
        return match states.iter().find(|s| s.provider == one) {
            Some(s) => CliResponse::ok_json(provider_row(s).to_string()),
            None => set_error(&SetError::UnknownProvider(one.to_string())),
        };
    }
    let providers: Vec<Value> = states.iter().map(provider_row).collect();
    CliResponse::ok_json(json!({ "providers": providers, "presets": toggle::preset_providers() }).to_string())
}

fn set_provider(params: &HashMap<String, String>, caller: &Caller, pane: &dyn Pane) -> (CliResponse, String) {
    let raw = param(params, "provider");
    let who = audit_provider(raw);
    if let Err((r, code)) = may_switch(caller, Switch::Provider) {
        return (r, format!("refused:{code}:provider:{who}"));
    }
    let on = match (raw.is_empty(), pane_value(param(params, "pane"))) {
        (false, Some(Some(on))) => on,
        _ => {
            return (
                refused("400 Bad Request", "usage", concat!("usage: ", cli_name!(), " llm pane <provider> on|off")),
                format!("refused:usage:provider:{who}"),
            )
        }
    };
    match pane.set_provider(raw, on) {
        Err(e) => (set_error(&e), format!("refused:{}:provider:{who}:{}", e.code(), word(Some(on)))),
        Ok(change) => {
            let outcome = format!("provider:{who}:{}->{}", word(Some(change.old)), word(Some(change.new)));
            if change.changed() {
                pane.emit(HookEvent::SyncSettings);
            }
            let Some(s) = pane.states().into_iter().find(|s| s.provider == raw) else {
                return (CliResponse::internal_error(format!("provider {who} has no state")), outcome);
            };
            let mut v = provider_row(&s);
            v["changed"] = json!(change.changed());
            (CliResponse::ok_json(v.to_string()), outcome)
        }
    }
}

/// A resolved workspace: its id and the handle answers name it by.
struct Target {
    id: String,
    handle: String,
}

fn resolve(token: &str) -> Result<Target, CliResponse> {
    use crate::workspace_msg::WorkspaceResolve;
    let not_found = |extra: String| {
        refused("404 Not Found", "not_found", format!(concat!("workspace not found: {}{} (", cli_name!(), " agent list)"), token, extra))
    };
    let path = match crate::workspace_msg::resolve_workspace_detailed(token.trim()) {
        WorkspaceResolve::Found(p) => p,
        WorkspaceResolve::Ambiguous { handles } => {
            return Err(refused("400 Bad Request", crate::agent_harness::AMBIGUOUS, crate::agent_harness::ambiguous_hint(token, &handles)))
        }
        WorkspaceResolve::Retired { handle } => {
            return Err(not_found(format!(". {}", k2_core::workspace::handle::retired_handle_message(&handle))))
        }
        WorkspaceResolve::Miss => return Err(not_found(String::new())),
    };
    let id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT id FROM projects WHERE path = ?1", rusqlite::params![path], |r| r.get::<_, String>(0)).ok()
    };
    let Some(id) = id else {
        return Err(not_found(String::new()));
    };
    let handle = k2_core::workspace_session_handles::workspace_address_name_shared(&id).unwrap_or_else(|_| id.clone());
    Ok(Target { id, handle })
}

fn workspace_body(t: &Target, pane: &dyn Pane) -> Result<Value, CliResponse> {
    let s = pane.workspace_state(&t.id).map_err(|e| set_error(&e))?;
    Ok(json!({
        "workspace": t.handle,
        "override": s.override_,
        "effective": s.effective,
        "source": s.source,
        "provider": s.provider,
        "provider_supported": s.provider_supported,
    }))
}

fn workspace_usage() -> CliResponse {
    refused(
        "400 Bad Request",
        "usage",
        concat!("usage: ", cli_name!(), " agent pane <workspace> [on|off|inherit]"),
    )
}

/// A workspace's state is read by whoever may open that workspace's
/// terminals: the terminal access check, as `/cli/terminal/read` gets it
/// (its refusal and code, `not_connected`, unchanged). An agent always
/// reads its own.
// switch to the extracted check in S6b
fn may_read(caller: &Caller, t: &Target) -> Result<(), CliResponse> {
    let principal = match caller {
        Caller::Agent(AgentCaller { project_id, .. }) | Caller::Shell { project_id } => {
            Some(crate::session_token::HookPrincipal { workspace_uuid: project_id.clone(), agent_address: String::new() })
        }
        _ => None,
    };
    match crate::comms::gate_cross_workspace(principal.as_ref(), &t.id) {
        Ok(()) => Ok(()),
        Err(Some(r)) => Err(r),
        Err(None) => Err(refused("404 Not Found", "not_found", format!("workspace not found: {}", t.handle))),
    }
}

fn workspace_show(params: &HashMap<String, String>, caller: &Caller, pane: &dyn Pane) -> CliResponse {
    if let Err((r, _)) = credential(caller) {
        return r;
    }
    let ws = param(params, "workspace");
    if ws.is_empty() {
        return workspace_usage();
    }
    let t = match resolve(ws) {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = may_read(caller, &t) {
        return r;
    }
    match workspace_body(&t, pane) {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(r) => r,
    }
}

fn workspace_set(params: &HashMap<String, String>, caller: &Caller, pane: &dyn Pane) -> (CliResponse, String) {
    let raw = param(params, "workspace");
    if let Err((r, code)) = may_switch(caller, Switch::Workspace) {
        return (r, format!("refused:{code}:workspace:{}", audit_workspace(raw)));
    }
    let value = match (raw.is_empty(), pane_value(param(params, "pane"))) {
        (false, Some(v)) => v,
        _ => return (workspace_usage(), format!("refused:usage:workspace:{}", audit_workspace(raw))),
    };
    let t = match resolve(raw) {
        Ok(t) => t,
        Err(r) => return (r, format!("refused:not_found:workspace:{}", unknown_label(raw))),
    };
    if matches!(caller, Caller::Shell { project_id } if *project_id != t.id) {
        return (own_workspace_only(), format!("refused:{OWN_WORKSPACE_ONLY}:workspace:{}", t.handle));
    }
    match pane.set_workspace(&t.id, value) {
        Err(e) => (set_error(&e), format!("refused:{}:workspace:{}:{}", e.code(), t.handle, word(value))),
        Ok(change) => {
            let outcome = format!("workspace:{}:{}->{}", t.handle, word(change.old), word(change.new));
            if change.changed() {
                pane.emit(HookEvent::SyncProjects);
            }
            match workspace_body(&t, pane) {
                Ok(mut v) => {
                    v["changed"] = json!(change.changed());
                    (CliResponse::ok_json(v.to_string()), outcome)
                }
                Err(r) => (r, outcome),
            }
        }
    }
}

/// A [`Caller::Shell`] whose session is not `live`, as an agent (fail
/// closed); every other caller is as it came. The passport
/// reads a Shell only for a live session whose recorded origin is a
/// person's own shell tab (`crate::session_origin`), so this is a belt
/// for the race between that read and this one: it adds no rule
/// of its own, and the session's program plays no part.
pub(crate) fn classify(caller: Caller, live: bool) -> Caller {
    match caller {
        Caller::Shell { project_id } if !live => {
            Caller::Agent(AgentCaller { project_id, map_key: None, args: Vec::new(), sandboxed: false })
        }
        other => other,
    }
}

/// Whether `session_id` is a live v2 session.
fn is_live(session_id: &str) -> bool {
    crate::v2_session_map::snapshot().into_iter().any(|(_, s)| s.session_id.to_string() == session_id)
}

/// The caller for these routes: [`crate::sidecar_routes::caller_from_tcp`],
/// then a shell passport with no live session is an agent ([`classify`]).
pub(crate) fn pane_caller(path: &str, query: &str, bearer: Option<&str>, owner_token: &str) -> Caller {
    let caller = crate::sidecar_routes::caller_from_tcp(path, query, bearer, owner_token);
    if !matches!(caller, Caller::Shell { .. }) {
        return caller;
    }
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("");
    let live = crate::session_token::validate_hook(presented).is_some_and(|v| is_live(&v.session_id));
    classify(caller, live)
}

/// The caller for the reads on the cell socket (`cell_server.rs`): the
/// session's passport ([`crate::sidecar_routes::caller_from_session`]),
/// then a shell passport with no live session is an agent ([`classify`]),
/// as [`pane_caller`] does on TCP.
#[cfg(unix)]
pub(crate) fn cell_caller(session_id: &str, principal: &crate::session_token::HookPrincipal) -> Caller {
    let caller = crate::sidecar_routes::caller_from_session(session_id, principal);
    classify(caller, is_live(session_id))
}

/// The TCP door's arm for the three paths (`routes/dispatcher.rs`): the
/// provider switch answers a GET with 405; the caller is classified
/// ([`pane_caller`]); the params are read (query and body) and the handler
/// runs off the async threads.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_tcp(
    path: &str,
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
    is_post: bool,
    ingress: &str,
) {
    if path == PROVIDER && !crate::routes::http::require_post(stream, buf, is_post).await {
        return;
    }
    let params = crate::routes::http::read_request_params(stream, buf, is_post, path, query).await;
    let path = path.to_string();
    let query = query.to_string();
    let bearer = bearer.map(str::to_string);
    let owner_token = owner_token.to_string();
    let ingress = ingress.to_string();
    let r = tokio::task::spawn_blocking(move || {
        let caller = pane_caller(&path, &query, bearer.as_deref(), &owner_token);
        handle(&path, is_post, &params, &caller, &ingress)
    })
    .await
    .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "pane_toggle_routes_tests.rs"]
mod tests;
