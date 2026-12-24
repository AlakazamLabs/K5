//! What an agent may see of this server's projects, and change. Every
//! `/cli/project-group/*` route asks here, once, whichever door it came in
//! by; `rule` names each route, and one it doesn't name is refused.
//!
//! - An agent lists, reads and changes the projects its workspace is
//!   currently a member of, and no other. Creating one makes it the first member
//!   ([`create`]).
//! - Adding another workspace also needs a connection between the two, the
//!   one `msg` asks for: its refusal offers the same permission card. An
//!   agent hired from this workspace counts as connected.
//!
//! People (the owner token, a login) don't come through here, and a member stays
//! one until it is removed, whoever added it.

use std::collections::HashMap;

use k2_core::brand::PRODUCT_NAME;
use k2_core::project_groups::{self, ResolveError};

use crate::cli_response::CliResponse;
use crate::project_group_routes as routes;

/// What a route asks of an agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rule {
    /// Nothing more: a new project, or a route that refuses agents itself.
    Open,
    /// Only the caller's projects are in the answer.
    OwnOnly,
    /// The caller is a member of the project the request names.
    Member,
    /// [`Rule::Member`], and connected to the workspace it adds.
    MemberAdds,
}

/// `path` without the prefix all these routes share.
fn rule(path: &str) -> Option<Rule> {
    Some(match path.strip_prefix("/cli/project-group/")? {
        "create" | "read" => Rule::Open,
        "list" => Rule::OwnOnly,
        "add-member" => Rule::MemberAdds,
        "show" | "messages" | "resources" | "html-docs" | "icon" | "msg" | "rename" | "delete" | "pin" | "sort" | "remove-member"
        | "set-poc" | "set-icon" | "set-color" | "set-default-view" | "set-member-default-view" | "dashboard/save-layout"
        | "dashboard/rename" | "dashboard/create" | "dashboard/delete" | "dashboard/reorder" | "dashboard/add-pane"
        | "dashboard/remove-pane" => Rule::Member,
        _ => return None,
    })
}

/// `Some(403)` when workspace `ws` is not a member of project `group_id`. A
/// membership read that fails refuses too. The refusal names neither the
/// project's members nor any message.
pub(crate) fn member_refusal(ws: &str, group_id: &str) -> Option<CliResponse> {
    match project_groups::list_members(group_id) {
        Ok(members) if members.iter().any(|m| m.workspace_id == ws) => None,
        Ok(_) => Some(routes::error_response(
            "403 Forbidden",
            "not_a_member",
            "this agent's workspace is not a member of this project, so it can't read it, post in its chat or change it. \
             Ask one of its members, or your person, to add you.",
        )),
        Err(e) => Some(routes::core_error(e)),
    }
}

/// The project `selector` names, when `ws` is a member; else the answer.
/// `Ok(None)`: no selector, which the route itself refuses.
fn own_group(ws: &str, selector: &str) -> Result<Option<String>, CliResponse> {
    if selector.is_empty() {
        return Ok(None);
    }
    match project_groups::resolve_group(selector) {
        Ok(id) => match member_refusal(ws, &id) {
            None => Ok(Some(id)),
            Some(r) => Err(r),
        },
        Err(ResolveError::NotFound) => Err(routes::resolve_error_response(selector, ResolveError::NotFound)),
        // Only its own projects' names are for it to choose from.
        Err(ResolveError::Ambiguous(names)) => {
            let own = project_groups::memberships_for_workspace(ws).map_err(routes::core_error)?;
            let names: Vec<String> = names.into_iter().filter(|n| own.iter().any(|m| m.group_name == *n)).collect();
            let e = if names.is_empty() { ResolveError::NotFound } else { ResolveError::Ambiguous(names) };
            Err(routes::resolve_error_response(selector, e))
        }
    }
}

/// A GET from an agent of workspace `ws`: the answer that stands in for the
/// route's own (a refusal, or the list of its projects), or `None` to go on.
pub(crate) fn read(path: &str, params: &HashMap<String, String>, ws: &str) -> Option<CliResponse> {
    match rule(path) {
        Some(Rule::OwnOnly) => Some(match project_groups::memberships_for_workspace(ws) {
            Ok(own) => crate::project_icons::group_list_of(params, |g| own.iter().any(|m| m.group_id == g.id)),
            Err(e) => routes::core_error(e),
        }),
        Some(Rule::Member | Rule::MemberAdds) => own_group(ws, &crate::cli::str_param(params, "group")).err(),
        Some(Rule::Open) => None,
        None => Some(CliResponse::not_found()),
    }
}

/// A POST from an agent of workspace `ws` (`shell_tab`: from a person's shell
/// tab in it). `Ok` is the body to run: the project and the workspace it adds
/// are named by id, so what was asked here is what is changed.
pub(crate) fn change(path: &str, body: &[u8], ws: &str, shell_tab: bool) -> Result<Vec<u8>, CliResponse> {
    let rule = rule(path).ok_or_else(CliResponse::not_found)?;
    if rule == Rule::Open {
        return Ok(body.to_vec());
    }
    // A body the route can't read is the route's to refuse.
    let Ok(mut b) = serde_json::from_slice::<serde_json::Value>(body) else { return Ok(body.to_vec()) };
    let named = |b: &serde_json::Value, k: &str| b.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let Some(group) = own_group(ws, &named(&b, "group"))? else { return Ok(body.to_vec()) };
    if rule == Rule::MemberAdds {
        let name = named(&b, "workspace");
        if name.is_empty() {
            return Ok(body.to_vec());
        }
        let (target, _) = routes::resolve_member_workspace(&name)?;
        may_add(ws, &target, &group, shell_tab)?;
        b["workspace"] = target.into();
    }
    b["group"] = group.into();
    Ok(b.to_string().into_bytes())
}

fn may_add(ws: &str, target: &str, group: &str, shell_tab: bool) -> Result<(), CliResponse> {
    let Err(not_connected) = crate::comms::require_local_peer(ws, target, &routes::workspace_label(target)) else { return Ok(()) };
    // A member already, or hired from here.
    if member_refusal(target, group).is_none()
        || crate::hire_placement::own_hire(ws, target).is_some()
        || (shell_tab && crate::hire_placement::hired_in_shell_tab(ws, target))
    {
        return Ok(());
    }
    Err(not_connected.into_response())
}

/// `POST /cli/project-group/create` from an agent of workspace `ws`: it is
/// the project's first member, and so its point of contact.
pub(crate) fn create(body: &[u8], ws: &str) -> CliResponse {
    let made = routes::handle_create(body);
    let answer: serde_json::Value = serde_json::from_str(&made.body).unwrap_or_default();
    let Some(id) = answer["id"].as_str().filter(|_| made.status.starts_with("200")) else { return made };
    let joined = routes::handle_add_member(serde_json::json!({ "group": id, "workspace": ws }).to_string().as_bytes());
    if !joined.status.starts_with("200") {
        // Nobody would be in it.
        let gone = routes::handle_delete(serde_json::json!({ "group": id }).to_string().as_bytes());
        k2_core::log_debug!("[projects] {ws} could not join the project it made; removed: {}", gone.status);
        return joined;
    }
    let Some(group) = project_groups::get_group_by_id(id) else { return routes::resolve_error_response(id, ResolveError::NotFound) };
    let mut r = routes::group_ok_json(&group);
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&r.body) {
        v["note"] = format!(
            "this agent is the project's first member and its point of contact in {PRODUCT_NAME}; hand that over with: {} project poc \"{}\" <workspace>",
            k2_core::brand::CLI_NAME,
            group.name
        )
        .into();
        r.body = v.to_string();
    }
    r
}

#[cfg(test)]
#[path = "project_group_access_tests.rs"]
mod tests;
