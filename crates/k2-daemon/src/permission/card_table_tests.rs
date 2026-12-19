//! Every route is decided: a card, or the line that says why not.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use k2_core::permission::catalog::WallMethod;
use serde_json::{json, Value};

use super::super::actions::request_once;
use super::super::generic::{fallthrough, NeverMatch, NEVER};
use super::super::said::tests::{owner_only, world};
use super::super::start_cards;
use super::super::walls::Refused;
use super::*;
use crate::routes::route_policy::ROUTES;

fn path_of(r: &Row, leaf: &str) -> String {
    if leaf.is_empty() { r.family.to_string() } else { format!("{}/{leaf}", r.family) }
}

/// Under a never rule, whatever the request holds.
fn never_rule(path: &str, method: &str) -> bool {
    let fits = |m: WallMethod| matches!((m, method), (WallMethod::Any, _) | (WallMethod::Get, "GET") | (WallMethod::Post, "POST"));
    NEVER.iter().chain(super::super::badge_routes::BADGE_ROUTES).any(|n| match n.matches {
        NeverMatch::Route { prefix, method } => path.starts_with(prefix) && fits(method),
        NeverMatch::Exact { path: p, method } => p == path && fits(method),
        _ => false,
    })
}

/// Who adds a route says whether a card may run it.
#[test]
fn every_route_has_a_row() {
    let missing: Vec<&str> = ROUTES
        .iter()
        .filter(|r| answer(r.path).is_none())
        // It answers an agent it isn't for like a path that isn't a route.
        .filter(|r| r.path != crate::admin_agent::act::ME)
        .filter(|r| (r.get.is_some() && !never_rule(r.path, "GET")) || (r.post.is_some() && !never_rule(r.path, "POST")))
        .map(|r| r.path)
        .collect();
    assert!(missing.is_empty(), "put each in a row of permission/card_table.rs (card, owner, or never with its reason; its head says how to choose): {missing:#?}");
}

/// A row names real routes, each once, with a line an agent can use.
#[test]
fn every_row_names_routes_once() {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for r in ROWS {
        for leaf in r.routes {
            *seen.entry(path_of(r, leaf)).or_default() += 1;
        }
        if let Answer::Never(why) = r.answer {
            assert!(why.ends_with('.') && why.chars().count() <= 200 && !why.contains("Settings"), "{why}");
        }
    }
    let twice: Vec<&String> = seen.iter().filter(|(_, n)| **n > 1).map(|(p, _)| p).collect();
    assert!(twice.is_empty(), "in two rows: {twice:?}");
    let routes: BTreeSet<&str> = ROUTES.iter().map(|r| r.path).collect();
    // The handover to K5 has routes in some brands' builds only.
    let gone: Vec<&String> = seen.keys().filter(|p| !routes.contains(p.as_str()) && !p.starts_with("/cli/k5-handover/")).collect();
    assert!(gone.is_empty(), "no such route: {gone:?}");
}

/// What a card never does, by the words routes use for it: one that has a
/// card although its name says so is here with the reason.
#[test]
fn no_card_route_is_named_for_what_a_card_never_does() {
    const FINE: &[(&str, &str)] = &[
        ("/cli/app/grant/copy-host", "copies a grant, no file"),
        ("/cli/skin/grants/copy-host", "copies a grant, no file"),
        ("/cli/api-keys/disable", "a key's switch, never the key"),
        ("/cli/api-keys/enable", "a key's switch, never the key"),
        ("/cli/api-keys/hire-ceiling", "a key's limit, never the key"),
        ("/cli/api-keys/revoke", "ends a key, never shows it"),
    ];
    const WORDS: &[&str] = &[
        "file", "folder", "path", "upload", "download", "import", "export", "bundle", "pack", "copy", "open-in", "secret", "password", "token", "key", "keys",
        "credentials", "login", "reader", "message", "messages", "send", "reply", "spawn", "exec", "run-now",
    ];
    let named: Vec<String> = ROWS
        .iter()
        .filter(|r| !matches!(r.answer, Answer::Never(_)))
        .flat_map(|r| r.routes.iter().map(move |leaf| path_of(r, leaf)))
        .filter(|p| p.split(['/', '-']).any(|w| WORDS.contains(&w)) && !FINE.iter().any(|(f, _)| f == p))
        .collect();
    assert!(named.is_empty(), "{named:?}");
}

fn line(ws: &str, method: &str, path: &str) -> Value {
    let params = HashMap::new();
    let response = owner_only();
    fallthrough(&Refused { status: 403, method, path, params: &params, body: None, response: &response, workspace_id: ws })
}

/// The table is what an agent gets, on every route.
#[test]
fn a_refusal_follows_the_table() {
    let w = world();
    let (mut cards, mut lines) = (0, 0);
    for r in ROUTES {
        for (method, floor) in [("GET", r.get), ("POST", r.post)] {
            if floor.is_none() {
                continue;
            }
            let v = line(&w.ws.id, method, r.path);
            let is_card = v["action"] == request_once::ACTION;
            match answer(r.path) {
                Some(Answer::Never(_)) | None => assert!(!is_card && v["hint"].is_string(), "{method} {}: {v}", r.path),
                // Which agent, its own rule asks first.
                Some(_) if start_cards::is(r.path) => assert!(!is_card && v["hint"].is_string(), "{method} {}: {v}", r.path),
                Some(a) if is_card => assert!(a == Answer::Card || v["approvers"] == "owner", "{method} {}: {v}", r.path),
                Some(_) => assert!(never_rule(r.path, method), "{method} {} lost its card: {v}", r.path),
            }
            if is_card { cards += 1 } else { lines += 1 }
        }
    }
    assert!(cards > 250 && lines > 1500, "{cards} cards, {lines} lines");
    // No route, or no such method: no card.
    for (method, path) in [("POST", "/cli/no/such/route"), ("PUT", "/cli/settings/update"), ("DELETE", "/cli/presets/reorder"), ("GET", "/cli/presets/reorder")] {
        assert_eq!(line(&w.ws.id, method, path)["requestable"], json!(false), "{method} {path}");
    }
}

/// A database login's address and its password's reset: refused, neither
/// gets a card, and what the request named isn't in the answer either.
#[test]
fn a_card_never_carries_a_database_logins_address_or_password() {
    let w = world();
    for path in ["/cli/db/dsn", "/cli/db/reset-password", "/cli/db/role/connection"] {
        assert_eq!(answer(path), Some(Answer::Never(SECRET)), "{path}");
        let route = ROUTES.iter().find(|r| r.path == path).expect("a route");
        for method in [("GET", route.get), ("POST", route.post)].into_iter().filter(|(_, floor)| floor.is_some()).map(|(m, _)| m) {
            let params = HashMap::from([("login".to_string(), "shop_named_login".to_string())]);
            let body = json!({ "login": "shop_named_login", "yes": true });
            let response = owner_only();
            let req = Refused { status: 403, method, path, params: &params, body: Some(&body), response: &response, workspace_id: &w.ws.id };
            let said = super::super::walls::permission_on_wire(&req).expect("a 403 says what to do");
            assert_ne!(said["action"], request_once::ACTION, "{method} {path}: {said}");
            assert_eq!(said["requestable"], json!(false), "{method} {path}: {said}");
            assert!(!said.to_string().contains("shop_named_login"), "{method} {path}: {said}");
        }
    }
}

/// Routes whose class was decided after reading their handlers.
#[test]
fn routes_read_to_their_handlers_hold_their_class() {
    let never = |p: &str| matches!(answer(p), Some(Answer::Never(_)));
    for path in [
        // Many workspaces, sessions and logins at once; another instance.
        "/cli/agent-instances/hire",
        "/cli/agent-instances/retire",
        // The host's own browser and disk.
        "/cli/zen/links/allow",
        "/cli/zen/downloads/allow",
        // Kessel's folder, session and first message.
        "/cli/first-run/kessel",
        "/cli/first-run/kessel/welcome",
        "/cli/first-run/chief-of-staff/start",
        // Every workspace's schedules and fires.
        "/cli/heartbeat/list-all",
        "/cli/heartbeat/fires-list-all",
        // Files of the agent's own workspace it writes itself.
        "/cli/onboarding/set-harness-fanout-enabled",
        "/cli/onboarding/set-agents-md-generate-enabled",
        "/cli/postal/owner-link",
    ] {
        assert!(never(path), "{path}: {:?}", answer(path));
    }
    for path in ["/cli/sew/home/client", "/cli/app/exception"] {
        assert_eq!(answer(path), Some(Answer::OwnerCard), "{path}");
    }
}
