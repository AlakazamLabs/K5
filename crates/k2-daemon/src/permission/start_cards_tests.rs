//! A card that starts another agent names it, says whether its session ends,
//! and runs exactly that.

use std::collections::HashMap;

use k2_core::permission::request::RequestState;
use serde_json::json;

use super::super::actions::request_once;
use super::super::said::tests::*;
use super::super::{store, walls};
use super::*;

/// The refusal an agent gets for naming another workspace.
fn refused(ws: &Ws, path: &str, query: &str, body: Option<&Value>, code: &str) -> Value {
    let mut params = crate::routes::http::parse_params("/x", query);
    crate::own_workspace_routes::keep_claims(&mut params);
    params.insert("project".into(), ws.path.clone());
    let response = json!({"error": {"code": code, "hint": "x"}});
    let raw = body.map(Value::to_string).unwrap_or_default();
    let said = Said::read(query, raw.as_bytes());
    let req = Refused { status: 403, method: "POST", path, params: &params, body, response: &response, workspace_id: &ws.id };
    walls::permission_on_wire_said(&req, Some(&said)).expect("a line")
}

fn state_of(card: &Value) -> RequestState {
    store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request").state
}

#[test]
fn another_agent_is_started_by_a_card_that_says_so() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let (name, path) = (w.other.handle.clone(), w.other.path.clone());
    let restart = json!({ "project": path, "forceRespawn": true });
    for (route, query, body, code) in [
        (LAUNCH, format!("project={path}"), None, "own_workspace_only"),
        (LAUNCH, format!("project={path}"), None, "owner_only"),
        (LAUNCH, format!("project={name}"), None, "own_workspace_only"),
        (RESTART, String::new(), Some(&restart), "own_workspace_only"),
    ] {
        let v = refused(&w.ws, route, &query, body, code);
        assert_eq!((&v["action"], &v["approvers"]), (&json!(request_once::ACTION), &json!("owner or admin")), "{route} ?{query}: {v}");
        let card = ask(&w.ws, &v);
        assert!(card["text"].as_str().is_some_and(|t| t.contains(&format!("start the agent {name}, which isn't running"))), "{card}");
        allow(&w.ws, &card);
        let ran = runs.borrow().last().cloned().expect("it ran");
        let folder = crate::workspace_msg::resolve_workspace(&w.other.id).expect("a folder");
        // Exactly that agent, and never the asker's own folder.
        match route {
            LAUNCH => assert_eq!((ran.query.get("project"), &ran.body), (Some(&folder), &None)),
            // Nothing runs there now, so nothing is ended: started as stopped.
            _ => assert_eq!((ran.query.len(), &ran.body), (0, &Some(json!({ "project": folder, "forceRespawn": false })))),
        }
    }
    assert_eq!(runs.borrow().len(), 4);
}

/// What ends a session says so, and what doesn't isn't worth a card.
#[test]
fn the_words_say_whether_a_session_ends() {
    assert!(what("billing", true).starts_with("restart the agent billing, which is running: its session ends now"));
    assert!(what("billing", false).ends_with("isn't running: no session ends"));
}

/// Nothing runs once the card no longer says what would happen.
#[test]
fn an_agent_that_changed_since_is_not_started() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let card = ask(&w.ws, &refused(&w.ws, LAUNCH, &format!("project={}", w.other.path), None, "own_workspace_only"));
    {
        let db = k2_core::db::shared();
        let n = db.lock().execute("UPDATE projects SET handle = 'renamed-since' WHERE id = ?1", [&w.other.id]).expect("rename");
        assert_eq!(n, 1);
    }
    let a = allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs: {a}");
    assert_eq!(state_of(&card), RequestState::Stale);
}

/// Its own start, two agents, one that isn't here and anything more than a
/// start get a line instead.
#[test]
fn only_one_other_agent_as_it_is_set_up() {
    let w = world();
    let third = add_workspace_at(&uuid::Uuid::new_v4().to_string(), "stc", "/tmp/pc-start-third");
    let other = &w.other.path;
    for (route, query, body, says) in [
        (LAUNCH, String::new(), None, YOURSELF),
        (LAUNCH, format!("project={}", w.ws.path), None, YOURSELF),
        (LAUNCH, format!("project={other}&workspace={}", third.handle), None, ONE_AGENT),
        (LAUNCH, "project=no-such-agent".to_string(), None, ONE_AGENT),
        (RESTART, String::new(), Some(json!({ "project": other, "harness": "codex" })), AS_IT_IS),
        (RESTART, String::new(), Some(json!({ "project": other, "freshProvider": "claude" })), AS_IT_IS),
        (RESTART, String::new(), Some(json!({ "project": other, "forceRespawn": "yes" })), AS_IT_IS),
    ] {
        let v = refused(&w.ws, route, &query, body.as_ref(), "own_workspace_only");
        assert_eq!((&v["requestable"], &v["hint"]), (&json!(false), &json!(says)), "{route} ?{query} {body:?}: {v}");
    }
    // Any other route for another workspace stays its agent's.
    let params = HashMap::from([("workspace".to_string(), w.other.handle.clone())]);
    let response = owner_only();
    let req = Refused { status: 403, method: "POST", path: OPEN, params: &params, body: None, response: &response, workspace_id: &w.ws.id };
    assert_eq!(walls::permission_on_wire(&req).expect("a line")["never"], true);
}
