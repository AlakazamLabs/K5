//! The route list: every POST under `/cli/projects/` and `/cli/workspaces/`
//! has a rule, and every rule is a route.

use super::*;
use crate::routes::route_policy::ROUTES;

fn held_prefix(path: &str) -> bool {
    path.starts_with("/cli/projects/") || path.starts_with("/cli/workspaces/")
}

#[test]
fn every_workspace_post_route_has_a_rule() {
    let unclassified: Vec<&str> =
        ROUTES.iter().filter(|r| r.post.is_some() && held_prefix(r.path) && rule(r.path).is_none()).map(|r| r.path).collect();
    assert!(unclassified.is_empty(), "classify in member_workspace::RULES: {unclassified:?}");
}

#[test]
fn every_rule_is_a_post_route() {
    for (path, _) in RULES {
        let row = crate::routes::route_policy::lookup(path).unwrap_or_else(|| panic!("{path}: not in the route table"));
        assert!(row.post.is_some(), "{path}: not a POST route");
    }
    let mut paths: Vec<&str> = RULES.iter().map(|(p, _)| *p).collect();
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), RULES.len(), "a route listed twice");
}

#[test]
fn only_using_an_agent_and_the_programs_are_open() {
    let open: Vec<&str> = RULES.iter().filter(|(_, n)| *n == Names::Open).map(|(p, _)| *p).collect();
    assert_eq!(
        open,
        [
            "/cli/projects/activate",
            "/cli/projects/touch-interaction",
            "/cli/projects/open-in-editor",
            "/cli/projects/open-in-finder",
            "/cli/projects/open-in-terminal",
            "/cli/projects/refresh-editors",
        ]
    );
}

#[test]
fn a_request_without_a_login_is_never_held() {
    for (path, _) in RULES {
        assert!(gate(path, None, br#"{"projectId":"x","id":"x","ids":["x"],"path":"/x"}"#).is_none(), "{path}");
        assert!(gate(path, Some(""), b"{}").is_none(), "{path}");
    }
    assert!(gate("/cli/sections/create", None, b"{}").is_none());
    assert!(workspace_set_gate(None, br#"{"project":"x","fields":{"agent_mode":"manager"}}"#).is_none());
}

#[test]
fn the_answer_is_the_one_for_no_such_workspace() {
    let r = not_found();
    assert_eq!(r.status, "404 Not Found");
    let v: Value = serde_json::from_str(&r.body).expect("JSON");
    assert_eq!(v["code"], "workspace_not_found");
}
