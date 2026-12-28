//! The terminal an admin agent names to read or type in. Rights come first,
//! before anything is said about it.

use std::collections::HashMap;

use k2_core::session::SessionId;

use super::{may_be_answered_by, may_manage};
use crate::admin_agent::Refusal;
use crate::cli_response::CliResponse;
use crate::session_lookup::LiveSession;

/// The terminal `params` name, if admin agent `me` may work in it, and its
/// agent. One it may not is refused in the same words whether there is one or
/// not.
pub(crate) fn its_terminal(me: &str, params: &HashMap<String, String>) -> Result<(String, LiveSession), CliResponse> {
    let not_its = || Refusal::new(403, "not_manageable", "that terminal isn't one of an agent you answer for").response();
    let given = |k: &str| params.get(k).map(String::as_str).filter(|s| !s.is_empty());
    let Some(named) = given("id").or(given("workspace")) else { return Err(CliResponse::bad_request("missing id param")) };
    let by_id = given("id").and_then(SessionId::parse).and_then(|id| crate::session_lookup::lookup_by_session_id(&id));
    let session = match by_id {
        Some(session) => session,
        // An address, or a workspace's id. Whether somebody is there is said
        // of an agent it answers for only.
        None => {
            let only = HashMap::from([("workspace".to_string(), named.to_string())]);
            if !crate::terminal_routes::address_workspace(&only).is_some_and(|ws| may_be_answered_by(me, &ws)) {
                return Err(not_its());
            }
            crate::terminal_routes::live_for_address(named).map(LiveSession).ok_or_else(|| crate::terminal_routes::nobody_there(&only))?
        }
    };
    let id = session.session_id();
    let there = crate::typing_rights::workspace_of(&session.0).filter(|t| may_manage(me, t, &id)).ok_or_else(not_its)?;
    match crate::terminal_routes::gate_remote_io_if_bound(&id.to_string(), params) {
        Some(refused) => Err(refused),
        None => Ok((there, session)),
    }
}
