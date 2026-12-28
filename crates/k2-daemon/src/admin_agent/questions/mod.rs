//! An admin agent answers what the agents it manages ask in a terminal,
//! while its second switch is on ("Answer other agents' questions for me",
//! [`k2_core::admin_agent::answers_questions`]), as their person would: it
//! reads the terminal and types in it.
//!
//! - [`watch`]: when a session's "Needs you" comes on (an agent's main chat
//!   or one of its sidecars), the admin agent is sent one message naming it
//!   (`agent-handle/sidecar-handle`), [`told`]. The person sees "Needs you"
//!   all the same.
//! - `k5 terminal read <address>` and `k5 terminal write <address>` are the ordinary
//!   read and write; with the switch on they also reach the terminals of the
//!   agents it manages ([`may_manage`]), from its own live main session.
//!   Typing there waits for a person who typed in the last few seconds
//!   ([`may_type_now`]), and every write is one row in the record before it
//!   goes in ([`record`]).
//!
//! Only a question waiting in a terminal tells it: cards, Thread questions
//! and tickets never do. What it types is its own judgement, like staff's;
//! the record says what it was.

use k2_core::admin_agent as core;
use k2_core::session::SessionId;

pub(crate) mod book;
pub(crate) mod calls;
pub(crate) mod hands;
pub(crate) mod theirs;

/// The terminal's write route, the one an admin agent types with (its
/// session socket's arm).
#[cfg(unix)]
pub(crate) const WRITE: &str = "/cli/terminal/write";
pub(crate) mod record;
pub(crate) mod told;
pub mod watch;

/// The agent whose main chat or sidecar `session` is; `None` for every
/// other session (a person's shell tab, a heartbeat's run, an API session,
/// an agent pane's).
pub(crate) fn agent_of(session: &SessionId) -> Option<String> {
    let key = crate::v2_session_map::agent_name_for_session_id(session)?;
    if is_pane(session) {
        return None;
    }
    let db = k2_core::db::try_shared()?;
    let known = |ws: &str| {
        let conn = db.lock();
        conn.query_row("SELECT 1 FROM projects WHERE id = ?1", [ws], |_| Ok(())).is_ok()
    };
    // The main chat is keyed by its workspace.
    if known(&key) {
        return super::is_agent(&key).then_some(key);
    }
    // A sidecar is a `tab-` session: its workspace by its passport, else by
    // its one tab row; then a sidecar by the rule its address is given by.
    if !k2_core::workspace_session_handles::is_tab_agent_name(&key) {
        return None;
    }
    let sid = session.to_string();
    let ws = match crate::session_token::workspace_for_session(&sid) {
        Some(ws) => ws,
        None => {
            let conn = db.lock();
            let mut st = conn.prepare("SELECT DISTINCT project_id FROM workspace_tab_sessions WHERE agent_name = ?1").ok()?;
            let rows: Vec<String> = st.query_map([&key], |r| r.get::<_, String>(0)).ok()?.filter_map(Result::ok).collect();
            let [ws] = rows.as_slice() else { return None };
            ws.clone()
        }
    };
    if !known(&ws) || !super::is_agent(&ws) {
        return None;
    }
    crate::cell_identity::sidecar_thread_addr(&ws, &sid).map(|_| ws)
}

/// An agent pane's session, its raw CLI included.
fn is_pane(session: &SessionId) -> bool {
    let sid = session.to_string();
    crate::activity_store::is_protocol(&sid) || k2_core::pane::sessions::pty_cache::entry(&sid).is_some()
}

/// May admin agent `admin_ws` answer for agent `ws`? Never itself, another
/// admin agent, a Member's agent, or one in its own folder or around it.
pub fn may_be_answered_by(admin_ws: &str, ws: &str) -> bool {
    let (admin_ws, ws) = (admin_ws.trim(), ws.trim());
    if admin_ws.is_empty() || ws.is_empty() || admin_ws == ws || !super::is_agent(ws) {
        return false;
    }
    let paths = {
        let Some(db) = k2_core::db::try_shared() else { return false };
        let conn = db.lock();
        if core::target_is_admin_with(&conn, ws) || core::is_members_agent_with(&conn, ws) {
            return false;
        }
        let path = |id: &str| conn.query_row("SELECT path FROM projects WHERE id = ?1", [id], |r| r.get::<_, String>(0)).ok();
        (path(admin_ws), path(ws))
    };
    matches!(paths, (Some(a), Some(t)) if !core::same_or_nested(std::path::Path::new(&a), std::path::Path::new(&t)))
}

thread_local! {
    /// The admin agent this request comes from, as its door identified it.
    static IDENTIFIED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The admin agent `caller` is ([`crate::admin_agent::identify`]: its live
/// main session, from here), while its second switch is on.
pub(crate) fn admin_of(caller: &crate::sidecar_routes::Caller, ingress: crate::routes::dispatcher::Ingress) -> Option<String> {
    let me = crate::admin_agent::identify(caller, ingress).ok()?;
    core::answers_questions(me.workspace_id()).then(|| me.workspace_id().to_string())
}

/// [`admin_of`] the passport `token` is.
pub(crate) fn admin_of_token(token: Option<&str>, ingress: crate::routes::dispatcher::Ingress) -> Option<String> {
    let v = crate::session_token::validate_hook(token.map(str::trim).filter(|t| !t.is_empty())?)?;
    admin_of(&crate::sidecar_routes::caller_from_hook(&v), ingress)
}

/// A TCP terminal read's passport, where it is one (`scoped`): its admin
/// agent, if any, is asked once the read runs ([`as_reader`]).
pub(crate) fn reader_token(path: &str, scoped: bool, bearer: Option<&str>, query: &str) -> Option<String> {
    if path != "/cli/terminal/read" || !scoped {
        return None;
    }
    bearer.filter(|s| !s.is_empty()).or_else(|| crate::routes::http::extract_token(query)).map(str::to_string)
}

/// `f` as the read of the admin agent `token` is, if it is one.
pub(crate) fn as_reader<R>(token: Option<String>, ingress: crate::routes::dispatcher::Ingress, f: impl FnOnce() -> R) -> R {
    let admin = token.and_then(|t| admin_of_token(Some(&t), ingress));
    identified(admin.as_deref(), f)
}

/// The TCP write door: a person's credential (`by_person`) goes on as
/// before; else only an admin agent's own passport (`token`) whose second
/// switch is on, typing as its own work.
pub(crate) fn write_door(by_person: bool, token: Option<String>, ingress: crate::routes::dispatcher::Ingress, f: impl FnOnce() -> crate::cli_response::CliResponse) -> crate::cli_response::CliResponse {
    if by_person {
        return f();
    }
    let Some(admin) = admin_of_token(token.as_deref(), ingress) else {
        return crate::cli_response::CliResponse::forbidden();
    };
    identified(Some(&admin), || crate::typing_rights::for_workspace(Some(&admin), f))
}

/// Run `f` for the request of admin agent `admin`, as its door identified
/// it (`None`: of nobody's).
pub(crate) fn identified<R>(admin: Option<&str>, f: impl FnOnce() -> R) -> R {
    struct Back(Option<String>);
    impl Drop for Back {
        fn drop(&mut self) {
            IDENTIFIED.with(|i| *i.borrow_mut() = self.0.take());
        }
    }
    let _back = Back(IDENTIFIED.with(|i| i.replace(admin.map(str::to_string))));
    f()
}

/// May admin agent `admin_ws` read and type in session `session` of
/// workspace `ws`: this request is its own, as its door identified it, its
/// second switch is on, and the session is the main chat or a sidecar of an
/// agent it answers for.
pub(crate) fn may_manage(admin_ws: &str, ws: &str, session: &SessionId) -> bool {
    IDENTIFIED.with(|i| i.borrow().as_deref() == Some(admin_ws))
        && core::answers_questions(admin_ws)
        && may_be_answered_by(admin_ws, ws)
        && agent_of(session).as_deref() == Some(ws)
}

/// A read of a session the server places in `workspaces`, by workspace
/// `reader`'s passport: `Some(true)` it is that admin agent's own request
/// and it may manage that session; `Some(false)` no session is known yet,
/// and the read's check once it is decides; `None` it is no such read. Every
/// workspace the session is placed in must be one it answers for.
pub(crate) fn read_to_manage(reader: &str, session: Option<&str>, workspaces: &[String]) -> Option<bool> {
    if !core::answers_questions(reader) {
        return None;
    }
    if !IDENTIFIED.with(|i| i.borrow().as_deref() == Some(reader)) || workspaces.is_empty() || !workspaces.iter().all(|w| may_be_answered_by(reader, w)) {
        return None;
    }
    let Some(sid) = session else { return Some(false) };
    let id = SessionId::parse(sid)?;
    let ws = agent_of(&id)?;
    (workspaces.contains(&ws) && may_manage(reader, &ws, &id)).then_some(true)
}

/// Does `session` need somebody now ("Needs you": its row waits on a
/// person)? Only a terminal's row says so; a card never does.
#[cfg(test)]
pub(crate) fn needs_you(session: &str) -> bool {
    crate::activity_store::asked_sessions().iter().any(|(s, _)| s == session)
}

/// The person goes first: this long after a key of theirs nothing is typed
/// for them.
pub(crate) const PERSON_TYPES_MS: i64 = 5_000;

/// Has a person typed into `session` in the last [`PERSON_TYPES_MS`]?
pub(crate) fn person_types(session: &str) -> bool {
    theirs_for(session) > 0
}

/// How long `session` is still a person's who typed there, in milliseconds.
fn theirs_for(session: &str) -> i64 {
    let now = watch::now_ms();
    crate::activity_store::client_typed_at(session).map_or(0, |at| (PERSON_TYPES_MS - (now - at)).clamp(0, PERSON_TYPES_MS))
}

/// The admin agent this request is from, as its door identified it.
pub(crate) fn identified_admin() -> Option<String> {
    IDENTIFIED.with(|i| i.borrow().clone())
}

/// Before an admin agent's write into a managed terminal: a person typed
/// there just now, or it typed there as often as it may in an hour, and
/// nothing goes in.
pub(crate) fn may_type_now(admin: &str, ws: &str, session: &crate::session_lookup::LiveSession) -> Result<(), (u16, &'static str, String)> {
    let sid = session.session_id().to_string();
    let theirs = theirs_for(&sid);
    if theirs > 0 {
        book::tell_again(admin, &sid);
        let wait = (theirs + 999) / 1_000;
        return Err((409, "person_typing", format!("a person typed there just now, so nothing was sent. If it still asks in {wait} seconds, it is yours: read it again then, and answer ({} tells you, too)", k2_core::brand::PRODUCT_NAME)));
    }
    let address = told::who(ws, &sid).address;
    if book::braked(admin, &address) {
        crate::admin_agent::notice::braked(admin, ws, &address);
        return Err((429, "typing_limit", format!("you typed into {address} as often as you may in an hour: it is your person's now, and they were told")));
    }
    Ok(())
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod terminal_tests;
