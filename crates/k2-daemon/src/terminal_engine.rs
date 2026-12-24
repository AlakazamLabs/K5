//! Which terminal engine a new session starts on: the
//! terminal path K5 has always had, or kessel-term beside it.
//!
//! The switch is the server's `kesselTerm` setting
//! (`k2_core::app_settings::AppSettings::kessel_term`), off by default. The
//! two spawn doors (`spawn.rs`, `v2_spawn.rs`) read it once, right where
//! they start the session ([`Engine::at_start`]): off, the door's call is
//! `DaemonPtySession::spawn(cfg)` exactly as before, with the same `cfg`;
//! on, it is [`spawn_on_kessel_term`]. A running session keeps the engine it
//! started on: nothing here touches one, and a flip only changes what the
//! next start reads.
//!
//! ```text
//! GET  /cli/terminal/engine                {"on", "canChange", "note", "identityNote"}
//! POST /cli/terminal/engine/set?on=true|false   the same, plus "changed"
//! ```
//!
//! Reading is any login's (and the owner token's); the change is the
//! owner's or an Admin's (the owner token, an Owner or Admin login: the
//! route table's floor is Admin, and the handler refuses whatever else
//! reaches it, an agent's passport included). A settings write refuses the
//! key (`settings_routes`), so this route is the one way it changes; a
//! settings reset puts it back off. Each change is in the Access Audit
//! ([`AUDIT_EVENT`]). `k5 terminal engine [on|off]` and Settings →
//! Terminal say [`NOTE`].
//!
//! **In this build ([`AVAILABLE`] is true on macOS and Linux).** kessel-term
//! runs plain terminals and agent chats: `DaemonPtySession::spawn_kessel`
//! (the facade over `kessel_term::Session`, the child built by the classic
//! path's own prelude), on the in-process PTY or K5's terminal host, and
//! their grid socket (`kessel_ws`). On K5's terminal host that includes a
//! session with its agent's own identity: it starts through the same exec
//! helper and is placed by the same step as on the classic path, and one
//! that can't be placed doesn't start. A session that needs what only the
//! classic path gives (a folder fence, a scope of its own, its identity
//! outside the terminal host, a sandbox, an overlay, a cell uid), and a
//! launch whose plan is the agent pane, starts on the classic path even with
//! the switch on, and the reason is logged
//! (`DaemonPtySession::kessel_fallback_reason`). The read says which
//! workspace terminals that is here ([`FENCED_NOTE`], [`IDENTITY_NOTE`]). A
//! build where
//! [`AVAILABLE`] is false can't reach the switch: the read says
//! `"available": false` (and `on: false`), a change is refused with 409
//! `not_in_this_build` ([`NOT_IN_THIS_BUILD`]), the app hides the row, and
//! a start never reads kessel-term.

use k2_core::product_name;
use serde_json::{json, Value};

use crate::cli_response::CliResponse;

/// The read.
pub const PATH: &str = "/cli/terminal/engine";
/// The change (POST only).
pub const SET_PATH: &str = "/cli/terminal/engine/set";
/// The setting's wire name.
pub const SETTING_KEY: &str = "kesselTerm";
/// The Access Audit event a change writes.
pub const AUDIT_EVENT: &str = "terminal_engine.switch";
/// What the switch does, in the CLI's and the app's words.
pub const NOTE: &str = concat!("New terminals use the new engine; running ones keep theirs. ", product_name!(), " Agent sessions keep the current engine for now.");
/// The read's `identityNote` where a folder fence is on for some agent: a
/// fenced session starts on the classic path. The app shows the note under
/// the switch, both CLIs print it.
pub const FENCED_NOTE: &str = "On this server, terminals of agents with a folder fence keep the current engine for now.";
/// The read's `identityNote` on a server that gives agents their own
/// identity (`agent_cgroup::availability`) in a way the new engine can't
/// start: its workspace terminals keep the current engine for now.
pub const IDENTITY_NOTE: &str = "On this server, terminals in a workspace keep the current engine for now: it gives each agent its own identity.";
/// kessel-term runs sessions in this build (see the module's notes): the
/// one line that opens the switch. macOS and Linux only: on Windows its
/// ConPTY path (the process-tree kill, no OSC 7501 tap) has been built but
/// not yet run, so Windows keeps "not in this build" until a real run
/// proves it.
pub const AVAILABLE: bool = cfg!(any(target_os = "macos", target_os = "linux"));
/// The answer to a change while [`AVAILABLE`] is false.
pub const NOT_IN_THIS_BUILD: &str = "The new terminal engine isn't in this build yet: every terminal starts on the engine it always had.";
/// A refused change.
pub const MANAGERS_ONLY: &str = "Only the owner or an admin of this server can change the terminal engine.";

/// The engine a session starts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// The terminal path K5 has always had (`DaemonPtySession::spawn`).
    Classic,
    /// kessel-term ([`spawn_on_kessel_term`]).
    KesselTerm,
}

impl Engine {
    /// The engine the setting names.
    pub fn from_setting(on: bool) -> Engine {
        if on {
            Engine::KesselTerm
        } else {
            Engine::Classic
        }
    }

    /// The engine a session starting now gets: the setting, read once;
    /// always [`Engine::Classic`] while [`AVAILABLE`] is false.
    pub fn at_start() -> Engine {
        Engine::at_start_in(AVAILABLE)
    }

    /// [`Engine::at_start`] for a build where kessel-term is `available`
    /// or not (tests prove both).
    pub(crate) fn at_start_in(available: bool) -> Engine {
        Engine::from_setting(available && k2_core::test_run::kessel_term_on())
    }
}

/// The kessel-term path: start the session `cfg` describes on kessel-term,
/// or, for a session kessel-term doesn't take (it needs isolation, a
/// sandbox, an overlay or a cell uid), on the classic path with the reason
/// logged. A launch whose plan is the agent pane (the user chose it for that
/// provider) starts on the classic path too, decided by the plan in
/// `spawn_kessel`, never by the door's pane mark: every other agent chat,
/// the vendor's own CLI, runs on kessel-term. Either way `cfg` is handed on as the door built
/// it. Called only by the two spawn doors, after their checks.
pub fn spawn_on_kessel_term(
    cfg: k2_core::terminal::DaemonPtyConfig,
) -> std::io::Result<std::sync::Arc<k2_core::terminal::DaemonPtySession>> {
    match k2_core::terminal::DaemonPtySession::kessel_fallback_reason(&cfg) {
        Some(why) => {
            k2_core::log_debug!("[terminal-engine] session={} starts on the classic path: {why}", cfg.session_id);
            k2_core::terminal::trace_engine(&cfg.session_id.to_string(), "classic", why);
            k2_core::terminal::DaemonPtySession::spawn(cfg)
        }
        None => k2_core::terminal::DaemonPtySession::spawn_kessel(cfg),
    }
}

/// Which workspace terminals keep the current engine here, as a line, or
/// `None`. `identity`: this server gives agents their own; `placed`: the new
/// engine can start such a session (on the terminal host, in the agent's own
/// cgroup and not a scope); `fenced`: some agent has a folder fence.
fn kept_note(identity: bool, placed: bool, fenced: bool) -> Option<&'static str> {
    if identity && !placed {
        return Some(IDENTITY_NOTE);
    }
    fenced.then_some(FENCED_NOTE)
}

/// [`kept_note`] of this server now.
fn note_here() -> Option<&'static str> {
    let placed = !k2_core::agent_scope::scope_placement() && k2_core::terminal::ptyd::Switch::resolve() == k2_core::terminal::ptyd::Switch::On;
    kept_note(k2_core::agent_cgroup::availability().is_ok(), placed, crate::agent_isolation::fenced_as_read() == Some(true))
}

/// The switch as the routes answer it. `kept`: [`note_here`].
fn state(available: bool, can_change: bool, kept: Option<&str>) -> Value {
    let on = available && k2_core::app_settings::load().kessel_term;
    let identity_note = kept.filter(|_| available);
    json!({ "on": on, "available": available, "canChange": available && can_change, "note": NOTE, "identityNote": identity_note })
}

/// `GET /cli/terminal/engine` for a caller who passed the token check;
/// `can_change`: the caller may change it.
pub fn handle_get(can_change: bool) -> CliResponse {
    handle_get_in(AVAILABLE, can_change, note_here())
}

/// [`handle_get`] for a build where kessel-term is `available` or not, on a
/// server that keeps some terminals on the current engine (`kept`) or none.
pub(crate) fn handle_get_in(available: bool, can_change: bool, kept: Option<&str>) -> CliResponse {
    CliResponse::ok_json(state(available, can_change, kept).to_string())
}

/// `POST /cli/terminal/engine/set`. `by`: the owner (the owner token or
/// an Owner login) or an Admin login, as the audit names them; `None`:
/// anyone else. `on`: the query's `on`.
pub fn handle_set(by: Option<&str>, on: Option<&str>) -> CliResponse {
    handle_set_in(AVAILABLE, by, on, note_here)
}

/// [`handle_set`] for a build where kessel-term is `available` or not: not,
/// every change the owner or an Admin asks for is refused (409; anyone else
/// gets 403 first) and nothing is saved or audited. `kept`: [`note_here`],
/// asked only for a change that is taken.
pub(crate) fn handle_set_in(available: bool, by: Option<&str>, on: Option<&str>, kept: fn() -> Option<&'static str>) -> CliResponse {
    // Who first: anyone else learns nothing about this build's switch.
    let Some(by) = by else {
        return CliResponse {
            status: "403 Forbidden",
            content_type: "application/json",
            body: json!({ "error": MANAGERS_ONLY, "code": "owner_or_admin_only" }).to_string(),
        };
    };
    if !available {
        return CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: json!({ "error": NOT_IN_THIS_BUILD, "code": "not_in_this_build" }).to_string(),
        };
    }
    let on = match on {
        Some("true") => true,
        Some("false") => false,
        _ => return CliResponse::bad_request("on=true or on=false"),
    };
    let was = k2_core::app_settings::load().kessel_term;
    if was != on {
        if let Err(e) = k2_core::app_settings::update(json!({ SETTING_KEY: on })) {
            return CliResponse::internal_error(format!("save the setting: {e}"));
        }
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            AUDIT_EVENT,
            by,
            if on { "on" } else { "off" },
            "-",
            "-",
            "cli",
        ));
        k2_core::log_debug!("[terminal-engine] {by} turned the new terminal engine {}", if on { "on" } else { "off" });
    }
    let mut answer = state(true, true, kept());
    answer["changed"] = json!(was != on);
    CliResponse::ok_json(answer.to_string())
}

/// The TCP door's one arm for [`PATH`] and [`SET_PATH`]
/// (`routes/dispatcher.rs`).
pub(crate) async fn serve_tcp(
    path: &str,
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    query: &str,
    owner_token: &str,
    is_post: bool,
) {
    use crate::routes::http;
    let setting = path == SET_PATH;
    if setting && !http::require_post(stream, buf, is_post).await {
        return;
    }
    if setting {
        let _ = http::read_post_body(stream, buf).await;
    } else {
        http::drain_request(stream, buf).await;
    }
    if !http::token_ok(query, owner_token) {
        http::send_response(stream, "403 Forbidden", "application/json", r#"{"error":"invalid or missing token"}"#).await;
        return;
    }
    let by = http::owner_or_admin_role_identity(query, owner_token);
    let on = http::parse_params(path, query).remove("on");
    let r = tokio::task::spawn_blocking(move || if setting { handle_set(by.as_deref(), on.as_deref()) } else { handle_get(by.is_some()) })
        .await
        .unwrap_or_else(CliResponse::internal_error);
    http::send_response(stream, r.status, r.content_type, &r.body).await;
}

#[cfg(test)]
#[path = "terminal_engine_tests.rs"]
mod tests;
