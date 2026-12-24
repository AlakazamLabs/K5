//! Where `k2 signal` goes when a workspace's own process sends it (its
//! agent, a sidecar, a job run, a shell tab): to the main session of the
//! sender's workspace, and nowhere else. Another workspace's agent is
//! reached with `k2 msg`, which asks whether the two are connected.
//!
//! The target is built here from the passport. What the request names as its
//! target can only make it be refused: nothing of it is typed, woken or
//! queued, and none of it is used to find a session, a queue or a file.
//! People (the owner token, a login) don't come through here.

// Its one caller is the session socket, which only Unix has.
#![cfg_attr(not(unix), allow(dead_code))]

use k2_core::awareness::{AgentAddress, AgentSignal, WorkspaceId};
use k2_core::session::SessionId;

use crate::cli_response::CliResponse;
use crate::own_workspace_routes::{own_only, Own};
use crate::session_token::HookPrincipal;
use crate::workspace_msg::{resolve_workspace_detailed, WorkspaceResolve};

const OWN_ONLY: &str = concat!(
    "a signal goes to your own workspace's main session: to reach another agent, use ",
    k2_core::cli_name!(),
    " msg <agent> \"…\""
);

/// `POST /cli/awareness/publish` with a passport.
pub(crate) fn publish(body: &[u8], principal: &HookPrincipal) -> CliResponse {
    let signal: AgentSignal = match serde_json::from_slice(body) {
        Ok(s) => s,
        Err(e) => return CliResponse::bad_request(format!("parse AgentSignal: {e}")),
    };
    let Some(own) = Own::of(principal) else {
        return own_only("this session's workspace is not known");
    };
    match to_own_main_session(signal, &own) {
        Some(s) => crate::typing_rights::for_workspace(Some(&own.id), || crate::awareness_ws::delivered(s)),
        None => own_only(OWN_ONLY),
    }
}

/// `signal` from `own` to `own`; `None` when it names any other target.
fn to_own_main_session(mut signal: AgentSignal, own: &Own) -> Option<AgentSignal> {
    let id = WorkspaceId(own.id.clone());
    signal.to = match &signal.to {
        AgentAddress::Agent { workspace, name } if own.named_by(&workspace.0) && !names_another(name, own) => {
            AgentAddress::Agent { workspace: id.clone(), name: agent_name(own) }
        }
        AgentAddress::Workspace { workspace } if own.named_by(&workspace.0) => AgentAddress::Workspace { workspace: id.clone() },
        _ => return None,
    };
    signal.from = AgentAddress::Agent { workspace: id, name: k2_core::workspace::display::agent_display_name(&own.path) };
    // Which session sent it isn't the request's to say.
    signal.session = None;
    Some(signal)
}

/// Does `name` stand for something other than this workspace's agent:
/// another workspace, a tab, or a session? A word nobody has is no target
/// (`k2 signal <anything>` reaches the sender's own agent).
fn names_another(name: &str, own: &Own) -> bool {
    use k2_core::workspace_session_handles::{is_api_agent_name, is_tab_agent_name};
    let n = name.trim();
    if own.named_by(n) || n.eq_ignore_ascii_case(&agent_name(own)) {
        return false;
    }
    is_tab_agent_name(n)
        || is_api_agent_name(n)
        || SessionId::parse(n).is_some()
        || crate::v2_session_map::lookup_by_agent_name(n).is_some()
        || !matches!(resolve_workspace_detailed(n), WorkspaceResolve::Miss)
}

/// The name the workspace's main session is started and filed under.
fn agent_name(own: &Own) -> String {
    k2_core::workspace::agent_identity::resolve_agent_name(&own.path).unwrap_or_else(|| k2_core::workspace::display::agent_display_name(&own.path))
}

#[cfg(all(test, unix))]
#[path = "signal_target_tests.rs"]
mod tests;
