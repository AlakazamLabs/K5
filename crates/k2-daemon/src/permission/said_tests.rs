//! The card rules on whole requests, through both doors an agent's refusal
//! leaves by, and a card that shows exactly what it runs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use k2_core::db::schema::WorkspaceSession;
use k2_core::permission::catalog::WallMethod;
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::actions::request_once::{self, Replay};
use super::super::generic::{NeverMatch, NEVER};
use super::super::routes::{self, handle_gated};
use super::super::{store, walls};
use super::*;
use crate::caller_who::Who;
use crate::routes::pass_gate;

pub(in crate::permission) struct Ws {
    pub(in crate::permission) id: String,
    pub(in crate::permission) handle: String,
    pub(in crate::permission) path: String,
    pub(in crate::permission) conv: String,
}

fn add_workspace(id: &str, tag: &str) -> Ws {
    add_workspace_at(id, tag, &format!("/tmp/pc-said-{}", uuid::Uuid::new_v4().simple()))
}

pub(in crate::permission) fn add_workspace_at(id: &str, tag: &str, path: &str) -> Ws {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let path = path.to_string();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path]).expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), id, None, Some(&conv), "claude", "system", "running").expect("pin");
    Ws { id: id.to_string(), handle, path, conv }
}

/// A workspace whose agent may ask for cards, with the server switch on.
pub(in crate::permission) struct World {
    pub(in crate::permission) ws: Ws,
    pub(in crate::permission) other: Ws,
    _cards: k2_core::test_env::EnvVar,
    _home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
}

pub(in crate::permission) fn world() -> World {
    let db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    let cards = k2_core::test_env::EnvVar::set(k2_core::permission::ENV_FORCE_ON, "1");
    let ws = add_workspace(&uuid::Uuid::new_v4().to_string(), "sda");
    let other = add_workspace(&uuid::Uuid::new_v4().to_string(), "sdb");
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, true).expect("cards on");
    World { ws, other, _cards: cards, _home: home, _db: db }
}

pub(in crate::permission) fn owner_only() -> Value {
    json!({"ok": false, "error": {"code": "owner_only", "hint": "x"}})
}

fn permission_of(answer: &str) -> Value {
    let v: Value = serde_json::from_str(answer).unwrap_or_else(|e| panic!("{e}: {answer}"));
    assert!(v["permission"].is_object(), "a refusal to an agent says what to do: {v}");
    v["permission"].clone()
}

/// The refusal over TCP, as the dispatcher sends it.
pub(in crate::permission) async fn over_tcp(ws: &Ws, path: &str, query: &str, body: &str) -> Value {
    let token = crate::session_token::mint_session_token(
        &k2_core::session::SessionId::new(),
        "pane",
        crate::session_token::HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: "said".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    );
    let query = if query.is_empty() { format!("token={token}") } else { format!("{query}&token={token}") };
    pass_gate::scope(async {
        pass_gate::fences(false, "POST", path, &query);
        pass_gate::set_fenced(false);
        pass_gate::note_body(body.as_bytes());
        permission_of(&walls::teach_tcp("403 Forbidden", &owner_only().to_string()))
    })
    .await
}

/// The parameters the socket hands on, its own marks included.
fn socket_params(ws: &Ws, path: &str, query: &str, body: &str) -> HashMap<String, String> {
    let mut params = crate::routes::http::parse_params(path, query);
    params.extend(crate::routes::http::parse_form_body(body.as_bytes()));
    params.insert("project".into(), ws.path.clone());
    params.insert("project_path".into(), ws.path.clone());
    params.insert("project_id".into(), ws.id.clone());
    params.insert("from".into(), ws.handle.clone());
    params
}

/// The refusal over the cell's own socket.
pub(in crate::permission) fn over_socket(ws: &Ws, path: &str, query: &str, body: &str) -> Value {
    let params = socket_params(ws, path, query, body);
    let out = walls::teach_cell_said("403 Forbidden", "POST", path, query, &params, body.as_bytes(), &ws.id, &owner_only().to_string());
    permission_of(&out.expect("an agent's refusal is taught"))
}

pub(in crate::permission) async fn both_doors(ws: &Ws, path: &str, query: &str, body: &str) -> [(&'static str, Value); 2] {
    [("tcp", over_tcp(ws, path, query, body).await), ("socket", over_socket(ws, path, query, body))]
}

pub(in crate::permission) const OPEN: &str = "/cli/presets/reorder";

/// Requests that give `key` the value `it`: `(query, body)`.
fn shapes(key: &str, it: &Value, beside: &Value) -> Vec<(String, String)> {
    let plain = |v: &Value| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
    let (a, b) = (plain(it), plain(beside));
    vec![
        (String::new(), json!({ key: it }).to_string()),
        (format!("{key}={a}"), String::new()),
        (format!("{key}={b}"), json!({ key: it }).to_string()),
        (format!("{key}={a}"), json!({ key: beside }).to_string()),
        (format!("{key}={a}&{key}={b}"), String::new()),
        (format!("{key}={b}&{key}={a}"), String::new()),
        (String::new(), format!("{{\"{key}\":{it},\"{key}\":{beside}}}")),
        (String::new(), format!("{{\"{key}\":{beside},\"{key}\":{it}}}")),
        (String::new(), format!("{{\"in\":{{\"{key}\":{it},\"{key}\":{beside}}}}}")),
        (String::new(), json!({ "in": { key: it } }).to_string()),
        (String::new(), json!({ "list": [{ "n": 1 }, { key: it }] }).to_string()),
        (String::new(), json!({ key: [beside, it] }).to_string()),
        (format!("{key}={b}"), format!("{key}={a}")),
        (format!("{key}={a}"), format!("{key}={b}")),
        (String::new(), format!("{key}={a}&{key}={b}")),
    ]
}

/// Each never row that asks for a key answers for the whole request.
#[tokio::test]
async fn a_never_row_holds_for_the_whole_request() {
    let w = world();
    let mut checked = 0;
    for n in NEVER {
        let cases: Vec<(&str, &str, Value)> = match n.matches {
            NeverMatch::RouteWith { prefix, method: WallMethod::Post, key, value } => {
                vec![(prefix, key, serde_json::from_str::<bool>(value).map(Value::Bool).unwrap_or_else(|_| json!(value)))]
            }
            NeverMatch::RouteAnyKey { prefix, method: WallMethod::Post, keys } => keys.iter().map(|k| (prefix, *k, json!("aGk"))).collect(),
            NeverMatch::RouteWith { .. } | NeverMatch::RouteAnyKey { .. } => panic!("{}: a row on another method needs its own cases", n.audit),
            _ => continue,
        };
        for (path, key, value) in cases {
            for (query, body) in shapes(key, &value, &json!("zzz")) {
                for (door, p) in both_doors(&w.ws, path, &query, &body).await {
                    assert_eq!((&p["never"], &p["hint"]), (&json!(true), &json!(n.reason)), "{door} {path} ?{query} {body}: {p}");
                    assert!(p.get("action").is_none(), "{door} {path} ?{query} {body}: {p}");
                    checked += 1;
                }
            }
        }
    }
    assert!(checked >= 15 * 2 * 10, "the rows ran: {checked}");
}

/// A request for another workspace is never a card; one for its own may be.
#[tokio::test]
async fn a_request_for_another_workspace_is_never_a_card() {
    let w = world();
    let reason = NEVER.iter().find(|n| n.matches == NeverMatch::OtherWorkspace).expect("the row").reason;
    for key in WORKSPACE_KEYS.iter().copied().chain(["id", "q", "path"]) {
        for (query, body) in shapes(key, &json!(w.other.id), &json!(w.ws.id)) {
            for (door, p) in both_doors(&w.ws, OPEN, &query, &body).await {
                assert_eq!((&p["never"], &p["hint"]), (&json!(true), &json!(reason)), "{door} ?{query} {body}: {p}");
            }
            let params = socket_params(&w.ws, OPEN, &query, &body);
            let gated = walls::cell_gated_body_said("POST", OPEN, &query, &params, body.as_bytes(), &w.ws.id).expect("a gated route is taught");
            assert_eq!(permission_of(&gated)["never"], true, "gated ?{query} {body}: {gated}");
        }
        // Its own is a card.
        for (query, body) in shapes(key, &json!(w.ws.id), &json!(w.ws.id)) {
            for (door, p) in both_doors(&w.ws, OPEN, &query, &body).await {
                assert_eq!(p["action"], request_once::ACTION, "{door} ?{query} {body}: {p}");
            }
        }
    }
}

/// No card for a request it couldn't show; the line names the key.
#[tokio::test]
async fn a_request_a_card_cannot_show_gets_none() {
    let w = world();
    for (query, body) in [
        ("team=design", r#"{"team":"sales"}"#),
        ("team=design&team=sales", ""),
        ("", r#"{"team":"design","team":"sales"}"#),
        ("", r#"{"in":[{"team":"design","team":"sales"}]}"#),
        ("team=design", "team=sales"),
        ("", "team=design&team=sales"),
        ("team=design", r#"{"team":["design"]}"#),
        ("team=design", r#"{"team":null}"#),
    ] {
        for (door, p) in both_doors(&w.ws, OPEN, query, body).await {
            assert_eq!((&p["requestable"], &p["never"]), (&json!(false), &json!(true)), "{door} ?{query} {body}: {p}");
            assert_eq!(p["hint"], json!(disagreement_reason("team")), "{door} ?{query} {body}: {p}");
        }
    }
    assert!(disagreement_reason("a\u{202e}b").contains("one of its keys"), "a key nobody could read isn't printed");
}

/// What the CLI and the socket send for an agent still gets its card.
#[tokio::test]
async fn an_ordinary_request_keeps_its_card() {
    let w = world();
    let own = w.ws.path.clone();
    for (query, body) in [
        (String::new(), json!({"team": "design"}).to_string()),
        ("team=design".to_string(), json!({"team": "design"}).to_string()),
        ("on=true&n=5".to_string(), json!({"on": true, "n": 5}).to_string()),
        (String::new(), r#"{"team":"design","team":"design"}"#.to_string()),
        (format!("project={own}&project=launch-group"), String::new()),
        (format!("project={own}"), json!({"project": "launch-group"}).to_string()),
        (format!("project={own}"), json!({"name": "a", "items": [{"name": "b"}, {"name": "c"}]}).to_string()),
    ] {
        for (door, p) in both_doors(&w.ws, OPEN, &query, &body).await {
            assert_eq!(p["action"], request_once::ACTION, "{door} ?{query} {body}: {p}");
        }
    }
}

pub(in crate::permission) struct NoRunner;
impl Drop for NoRunner {
    fn drop(&mut self) {
        request_once::set_test_runner(None);
    }
}

pub(in crate::permission) fn recording_runner() -> Rc<RefCell<Vec<Replay>>> {
    let runs: Rc<RefCell<Vec<Replay>>> = Rc::default();
    let seen = runs.clone();
    request_once::set_test_runner(Some(Box::new(move |r: &Replay| {
        seen.borrow_mut().push(r.clone());
        Ok((200, json!({"ok": true}).to_string()))
    })));
    runs
}

pub(in crate::permission) fn ask(ws: &Ws, p: &Value) -> Value {
    let body = json!({ "action": p["action"], "params": p["params"], "why": "the team needs it" });
    let who = Who::Agent { project_id: ws.id.clone(), session_id: format!("sess-{}", &ws.id[..8]) };
    let r = handle_gated(routes::REQUEST, &who, true, body.to_string().as_bytes(), &HashMap::new());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    serde_json::from_str(&r.body).expect("json")
}

pub(in crate::permission) fn allow(ws: &Ws, card: &Value) -> Value {
    let b = json!({ "addr": ws.handle, "id": card["card"], "answer": "Allow" });
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), "owner");
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body))
}

pub(in crate::permission) fn card_words(ws: &Ws, asked: &Value) -> String {
    let view = k2_core::overlay::card_action(&ws.conv, asked["card"].as_str().expect("card")).expect("db").expect("action").view.expect("view");
    let items = view["items"].as_array().cloned().unwrap_or_else(|| vec![view.clone()]);
    items.iter().map(|i| i["consequences"].as_str().unwrap_or_else(|| panic!("no words: {view}"))).collect::<Vec<_>>().join("\n")
}

/// The rules are asked once more right before the run.
#[test]
fn the_rules_are_asked_again_before_the_run() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let later = uuid::Uuid::new_v4().to_string();
    let p = over_socket(&w.ws, OPEN, "", &json!({"team": "design", "id": later}).to_string());
    assert_eq!(p["action"], request_once::ACTION, "no workspace has that id yet: {p}");
    let card = ask(&w.ws, &p);
    add_workspace(&later, "sdc");
    let a = allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "it never runs: {a}");
    let row = store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request");
    assert_eq!(row.state, RequestState::Stale, "{row:?}");
    assert!(row.result_message.as_deref().unwrap_or_default().contains("can't run from a card now"), "{row:?}");
}

/// The card's words hold what runs, and nothing else.
#[test]
fn a_card_shows_exactly_what_runs() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let p = over_socket(&w.ws, OPEN, "team=design", &json!({"team": "design", "note": "for launch"}).to_string());
    let card = ask(&w.ws, &p);
    let said = card_words(&w.ws, &card);
    allow(&w.ws, &card);
    let ran = runs.borrow()[0].clone();
    assert!(said.contains("team=design") && said.contains(&ran.body.as_ref().expect("a body").to_string()), "{said}");
    assert_eq!(ran.query.get("team").map(String::as_str), Some("design"));

    let params = HashMap::new();
    let body = json!({"note": "never sent"});
    let response = owner_only();
    let req = Refused { status: 403, method: "GET", path: "/cli/mode", params: &params, body: Some(&body), response: &response, workspace_id: &w.ws.id };
    let card = ask(&w.ws, &walls::permission_on_wire(&req).expect("taught"));
    let said = card_words(&w.ws, &card);
    assert!(said.contains("with no query or body") && !said.contains("never sent"), "{said}");
    allow(&w.ws, &card);
    assert_eq!(runs.borrow()[1].body, None);
}
