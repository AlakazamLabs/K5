//! The wake refusals for retired agents (prd-retire-agent-v1 S1 §3.4).
//!
//! One place for the checks every wake path calls:
//!
//! - **spawn** ([`spawn_refusal`]) at the top of each spawn route (A:
//!   `spawn::spawn_agent_session_v2_with_inner`, B:
//!   `v2_spawn::spawn_session_locked`, C: `/cli/terminal/create`, D: the
//!   ptyd B1 re-adopt), before any process starts;
//! - **after register** ([`recheck_after_register`]): retire holds only the
//!   canonical key's spawn lock, so a heartbeat, sidecar or API-cell spawn
//!   that passed the check just before the row went in is unregistered and
//!   killed here;
//! - **inject** ([`session_blocked`]) in the two funnels
//!   (`workspace_msg::deliver_live_inner`,
//!   `inject_and_submit_with_timeout_as`) and the direct PTY writers;
//! - **removal** ([`removal_refusal`]): only the Owner removes a retired
//!   workspace's registration (its retirement goes with the row).
//!
//! Each check ties the spawn or session to a workspace every way it can
//! ([`retired_of`]): the id it names, its key, its passport, and the folder
//! (any spelling). Every refusal is counted
//! ([`k2_core::agent_retirement::note_refusal`]). The checks read the
//! retired ids in memory; with nothing retired they cost one read of an
//! empty set.
//!
//! When nobody can say whether an agent is retired (the database hasn't
//! answered since this daemon started), a wake is refused too, as
//! [`Blocked::Unreadable`]: "try again in a moment". Nothing is ended,
//! dropped for good or answered "retired" because of it.

use std::sync::Arc;

use k2_core::agent_retirement as ar;
use k2_core::log_debug;
use k2_core::terminal::DaemonPtySession;

/// The first word of a spawn refusal's error text. `workspace_msg` maps it
/// to `MsgReason::AgentRetired`; the pane-open route answers 409 with it.
pub const SPAWN_ERR: &str = ar::REASON;

/// Why a wake is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// This workspace is retired.
    Retired(String),
    /// Nobody can say yet ([`ar::Standing::Unreadable`]).
    Unreadable,
}

impl Blocked {
    /// The retired workspace's id, when that is why.
    pub fn retired(self) -> Option<String> {
        match self {
            Blocked::Retired(id) => Some(id),
            Blocked::Unreadable => None,
        }
    }

    /// Count the refusal (an unreadable one names nobody).
    pub fn count(&self, sender: &str, path: &str) {
        if let Blocked::Retired(id) = self {
            ar::note_refusal(id, sender, path);
        }
    }

    /// The route's answer: 409 `agent_retired`, or 503 "try again".
    pub fn response(&self) -> crate::cli_response::CliResponse {
        match self {
            Blocked::Retired(id) => refused_response(id),
            Blocked::Unreadable => unreadable_response(),
        }
    }

    /// The error a refused spawn returns: `<code>: <hint>`.
    pub fn error(&self) -> String {
        match self {
            Blocked::Retired(id) => spawn_error(id),
            Blocked::Unreadable => format!("{}: {}", ar::REASON_UNREADABLE, ar::UNREADABLE_HINT),
        }
    }
}

/// The answer while nobody can say whether the agent is retired: 503, so a
/// caller (another server's outbox too) tries again.
pub fn unreadable_response() -> crate::cli_response::CliResponse {
    crate::cli_response::CliResponse {
        status: "503 Service Unavailable",
        content_type: "application/json",
        body: serde_json::json!({
            "success": false,
            "ok": false,
            "reason": ar::REASON_UNREADABLE,
            "hint": ar::UNREADABLE_HINT,
            "error": { "code": ar::REASON_UNREADABLE, "hint": ar::UNREADABLE_HINT },
        })
        .to_string(),
    }
}

/// Everything a spawn or a session can be tied to a workspace by. Each is
/// checked: a retired workspace is refused whichever one names it.
#[derive(Debug, Default, Clone, Copy)]
pub struct Subject<'a> {
    /// The workspace the request names.
    pub project_id: Option<&'a str>,
    /// Its folder (a cwd inside a workspace's folder counts, any spelling).
    pub cwd: Option<&'a str>,
    /// Its `v2_session_map` key (`<pid>`, `<pid>:hb:<name>`, `tab-…`).
    pub key: Option<&'a str>,
    /// Its daemon session id (the passport's workspace).
    pub session_id: Option<&'a str>,
}

/// The workspace ids a session key names: the key itself and its first
/// `:` / `/` segment, when id-shaped.
fn key_ids(key: &str) -> Vec<String> {
    let key = key.trim();
    let mut out = Vec::new();
    for k in [key, key.split([':', '/']).next().unwrap_or("")] {
        if k2_core::workspace_session_handles::is_uuid_shape(k) && !out.iter().any(|o| o == k) {
            out.push(k.to_string());
        }
    }
    out
}

/// Why nothing may wake what `s` names, if so: a workspace it is tied to is
/// retired (its `project_id`, the id its key names, its passport's
/// workspace, or the workspace that owns its folder), or that can't be
/// read. With nothing retired this is one read of an empty set.
pub fn blocked(s: Subject<'_>) -> Option<Blocked> {
    if !ar::any_retired() {
        return None;
    }
    let mut ids: Vec<String> = Vec::new();
    if let Some(p) = s.project_id.map(str::trim).filter(|p| !p.is_empty()) {
        ids.push(p.to_string());
    }
    if let Some(k) = s.key {
        ids.extend(key_ids(k));
    }
    if let Some(sid) = s.session_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(ws) = crate::session_token::workspace_for_session(sid).filter(|w| !w.trim().is_empty()) {
            ids.push(ws);
        }
    }
    let mut unreadable = false;
    if let Some(cwd) = s.cwd.map(str::trim).filter(|c| !c.is_empty()) {
        match ar::owner_of_path(cwd) {
            Ok(Some(id)) => ids.push(id),
            Ok(None) => {}
            Err(e) => {
                log_debug!("[retire] couldn't read whose folder a session starts in (refusing): {e}");
                unreadable = true;
            }
        }
    }
    for id in ids {
        match ar::standing(&id) {
            ar::Standing::Retired => return Some(Blocked::Retired(id)),
            ar::Standing::Unreadable => unreadable = true,
            ar::Standing::Live => {}
        }
    }
    unreadable.then_some(Blocked::Unreadable)
}

/// The retired workspace `s` is tied to, for sure: for a caller that ends
/// something because of it.
pub fn retired_of(s: Subject<'_>) -> Option<String> {
    blocked(s).and_then(Blocked::retired)
}

/// Who a spawn under `key` is counted as: `heartbeat:<name>` /
/// `reminder:<name>` for a heartbeat lane, else `spawn`.
fn spawn_sender(project_id: &str, key: &str) -> (String, &'static str) {
    if let Some((_, name)) = key.split_once(":hb:") {
        let kind: Option<String> = k2_core::db::read(|c| {
            c.query_row(
                "SELECT kind FROM workspace_heartbeats WHERE project_id = ?1 AND name = ?2",
                rusqlite::params![project_id, name],
                |r| r.get(0),
            )
            .ok()
        });
        return match kind.as_deref() {
            Some("reminder") => (format!("reminder:{name}"), ar::path::REMINDER),
            _ => (format!("heartbeat:{name}"), ar::path::HEARTBEAT),
        };
    }
    ("spawn".to_string(), ar::path::SPAWN)
}

/// The error a refused spawn returns: `agent_retired: <hint>`.
pub fn spawn_error(project_id: &str) -> String {
    let hint = ar::retirement(project_id)
        .map(|r| ar::hint(&handle_of(project_id), &r))
        .unwrap_or_else(|| "this agent no longer works here (retired)".to_string());
    format!("{SPAWN_ERR}: {hint}")
}

/// Refuse a spawn tied to a retired workspace (counted): by its
/// `project_id`, its key, or its folder. `None`: go ahead.
pub fn spawn_refused(project_id: Option<&str>, cwd: &str, key: &str) -> Option<Blocked> {
    let why = blocked(Subject { project_id, cwd: Some(cwd), key: Some(key), session_id: None })?;
    count_spawn(&why, key);
    log_debug!("[retire] spawn refused (key {key}): {}", why.error());
    Some(why)
}

/// Count a refused spawn under `key`.
fn count_spawn(why: &Blocked, key: &str) {
    if let Blocked::Retired(pid) = why {
        let (sender, path) = spawn_sender(pid, key);
        why.count(&sender, path);
    }
}

/// [`spawn_refused`]'s error text.
pub fn spawn_refusal(project_id: Option<&str>, cwd: &str, key: &str) -> Option<String> {
    spawn_refused(project_id, cwd, key).map(|w| w.error())
}

/// The check after `v2_session_map::register`: the workspace was retired
/// while this spawn ran. Unregister and kill it; `Err` is the refusal.
pub fn recheck_registered(project_id: Option<&str>, cwd: &str, key: &str, session: &Arc<DaemonPtySession>) -> Result<(), Blocked> {
    let sid = session.session_id.to_string();
    let Some(why) = blocked(Subject { project_id, cwd: Some(cwd), key: Some(key), session_id: Some(sid.as_str()) }) else {
        return Ok(());
    };
    crate::v2_session_map::unregister(key);
    session.kill();
    crate::session_token::revoke_session(&session.session_id);
    // Its agent pane, if it has one, ends with it (no claim left).
    if let Err(e) = crate::pane_link::death::end_session(&sid, ar::REASON) {
        log_debug!("[retire] session {key}: its pane session was not ended: {e}");
    }
    count_spawn(&why, key);
    log_debug!("[retire] session {key} registered, then stopped: {}", why.error());
    Err(why)
}

/// Called by spawn routes A and B just before `v2_session_map::register`
/// (after the process started). Tests hook it to retire the workspace in
/// that window (the T2 race); otherwise it does nothing.
#[inline]
pub fn before_register(key: &str, session: &Arc<DaemonPtySession>) {
    #[cfg(test)]
    test_hook::fire(key, session);
    #[cfg(not(test))]
    let _ = (key, session);
}

/// [`recheck_registered`] with the error text only.
pub fn recheck_after_register(project_id: Option<&str>, cwd: &str, key: &str, session: &Arc<DaemonPtySession>) -> Result<(), String> {
    recheck_registered(project_id, cwd, key, session).map_err(|w| w.error())
}

/// The workspace a session's rows name (a tab or pinned chat), by its id.
pub(crate) fn session_row_workspace(session_id: &str) -> Option<String> {
    k2_core::db::read(|c| {
        c.query_row(
            "SELECT project_id FROM workspace_tab_sessions WHERE session_id = ?1 \
             UNION SELECT project_id FROM workspace_sessions WHERE session_id = ?1 LIMIT 1",
            rusqlite::params![session_id],
            |r| r.get::<_, String>(0),
        )
        .ok()
    })
}

/// Why nothing may be typed into a live session, if so: by its key, its
/// passport, its rows, or its folder (a session with no cwd is still found
/// by the others).
pub fn session_blocked(session: &DaemonPtySession) -> Option<Blocked> {
    if !ar::any_retired() {
        return None;
    }
    let sid = session.session_id.to_string();
    let key = crate::v2_session_map::agent_name_for_session_id(&session.session_id);
    let row = session_row_workspace(&sid);
    let cwd = session.cwd.as_ref().map(|c| c.to_string_lossy().into_owned());
    blocked(Subject { project_id: row.as_deref(), cwd: cwd.as_deref(), key: key.as_deref(), session_id: Some(sid.as_str()) })
}

/// [`session_blocked`] for a session named by its id (a pane's delivery
/// door): the live session's ties, else the workspace its rows name.
pub fn session_id_blocked(session_id: &str) -> Option<Blocked> {
    if !ar::any_retired() {
        return None;
    }
    let live = k2_core::session::SessionId::parse(session_id).and_then(|s| crate::session_lookup::lookup_by_session_id(&s));
    if let Some(live) = live {
        return session_blocked(&live.0);
    }
    let row = session_row_workspace(session_id);
    blocked(Subject { project_id: row.as_deref(), session_id: Some(session_id), ..Default::default() })
}

/// [`session_blocked`], counted as `sender` on `path` when it refuses.
pub fn refuse_write(session: &DaemonPtySession, sender: &str, path: &str) -> Option<Blocked> {
    let why = session_blocked(session)?;
    why.count(sender, path);
    Some(why)
}

/// Is `token` the Owner: the owner token, or an Owner-role login?
pub fn is_owner(token: Option<&str>) -> bool {
    let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) else { return false };
    let owner = k2_core::hook_config::get_token();
    if !owner.is_empty() && crate::routes::http::ct_eq_token(t, owner) {
        return true;
    }
    matches!(k2_core::connect_users::validate_session_role(t), Some((_, k2_core::connect_users::Role::Owner)))
}

/// Removing a retired workspace's registration would drop its retirement
/// with it (0348 cascades), so only the Owner may: anyone
/// else gets 403 `agent_retired`. `None`: not retired, or the Owner.
pub fn removal_refusal(project_id: &str, owner: bool) -> Option<crate::cli_response::CliResponse> {
    if owner {
        return None;
    }
    match ar::standing(project_id) {
        ar::Standing::Live => return None,
        ar::Standing::Unreadable => return Some(unreadable_response()),
        ar::Standing::Retired => {}
    }
    let agent = handle_of(project_id);
    log_debug!("[retire] removal of retired workspace {project_id} refused (not the Owner)");
    Some(crate::cli_response::CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "success": false,
            "reason": ar::REASON,
            "error": {
                "code": ar::REASON,
                "hint": format!("{agent} is retired. Only the Owner can remove a retired agent; or the Owner unretires it first."),
            },
        })
        .to_string(),
    })
}

/// A workspace's handle (else its display name, else its id), for hints.
pub fn handle_of(project_id: &str) -> String {
    if k2_core::db::try_shared().is_none() {
        return project_id.to_string();
    }
    k2_core::db::read(|c| {
        c.query_row(
            "SELECT COALESCE(NULLIF(TRIM(handle), ''), NULLIF(TRIM(name), ''), id) FROM projects WHERE id = ?1",
            rusqlite::params![project_id],
            |r| r.get::<_, String>(0),
        )
        .ok()
    })
    .unwrap_or_else(|| project_id.to_string())
}

/// A 409 for a door that refused a retired workspace before doing anything
/// (the pane open, a legacy terminal, a PTY write).
pub fn refused_response(project_id: &str) -> crate::cli_response::CliResponse {
    let agent = handle_of(project_id);
    let body = match ar::retirement(project_id) {
        Some(r) => serde_json::json!({
            "success": false,
            "reason": ar::REASON,
            "error": { "code": ar::REASON, "hint": ar::hint(&agent, &r) },
            "retired": ar::answer_json(&agent, &r, &r.successor),
        }),
        None => serde_json::json!({ "success": false, "reason": ar::REASON, "error": { "code": ar::REASON, "hint": "this agent no longer works here (retired)" } }),
    };
    crate::cli_response::CliResponse { status: "409 Conflict", content_type: "application/json", body: body.to_string() }
}

/// The test hook for [`before_register`]: one closure per key, fired once.
#[cfg(test)]
pub mod test_hook {
    use std::sync::Arc;

    use k2_core::terminal::DaemonPtySession;

    type Hook = Box<dyn FnOnce(&Arc<DaemonPtySession>) + Send>;
    static HOOKS: std::sync::Mutex<Vec<(String, Hook)>> = std::sync::Mutex::new(Vec::new());

    /// Run `f` when a spawn under `key` is about to register (its process
    /// already started).
    pub fn on(key: &str, f: impl FnOnce(&Arc<DaemonPtySession>) + Send + 'static) {
        HOOKS.lock().unwrap_or_else(|p| p.into_inner()).push((key.to_string(), Box::new(f)));
    }

    pub(super) fn fire(key: &str, session: &Arc<DaemonPtySession>) {
        let hook = {
            let mut g = HOOKS.lock().unwrap_or_else(|p| p.into_inner());
            g.iter().position(|(k, _)| k == key).map(|i| g.remove(i).1)
        };
        if let Some(f) = hook {
            f(session);
        }
    }
}
