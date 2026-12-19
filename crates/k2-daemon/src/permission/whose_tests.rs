//! A card is for the asker's own workspace, and runs what it showed.

use std::collections::HashMap;
use std::path::PathBuf;

use k2_core::permission::catalog::Floor;
use k2_core::permission::request::RequestState;
use serde_json::json;

use super::super::actions::request_once;
use super::super::said::tests::*;
use super::super::{store, walls};
use super::*;


/// Two workspaces with real folders, side by side in a home of their own.
struct Places {
    _w: World,
    ws: Ws,
    other: Ws,
    base: PathBuf,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn places() -> Places {
    let w = world();
    let home = dunce::canonicalize(k2_core::paths::home_dir().expect("a home")).expect("canonical");
    let base = home.join("work");
    for d in ["mine/sub", "theirs/sub", "shared/sub"] {
        std::fs::create_dir_all(base.join(d)).expect("folders");
    }
    std::fs::write(base.join("theirs/notes.md"), "theirs").expect("a file");
    let ws = add_workspace_at(&uuid::Uuid::new_v4().to_string(), "wma", &s(&base.join("mine")));
    let other = add_workspace_at(&uuid::Uuid::new_v4().to_string(), "wmb", &s(&base.join("theirs")));
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, true).expect("cards on");
    Places { _w: w, ws, other, base }
}

fn is_card(p: &Value) -> bool {
    p["action"] == request_once::ACTION
}

/// The refusal a request gets, read from its parts.
fn refused(ws: &Ws, method: &str, path: &str, body: &Value) -> Value {
    let params = HashMap::from([("project".to_string(), ws.path.clone())]);
    let response = owner_only();
    let req = Refused { status: 403, method, path, params: &params, body: Some(body), response: &response, workspace_id: &ws.id };
    walls::permission_on_wire(&req).unwrap_or_else(|| panic!("{method} {path}: no line"))
}

/// Files and git have no one-off card, on any route and inside the agent's
/// own workspace too: the line says what to do instead.
#[tokio::test]
async fn files_and_git_have_no_one_off_card() {
    let p = places();
    let mut checked = 0;
    for r in crate::routes::route_policy::ROUTES {
        if !(r.path.starts_with("/cli/fs/") || r.path.starts_with("/cli/git/") || r.path == "/cli/clone/unpack") {
            continue;
        }
        for (method, floor) in [("GET", r.get), ("POST", r.post)] {
            if floor.is_none() {
                continue;
            }
            for file in ["mine/sub/a.txt", "shared/a.txt", "theirs/a.txt"] {
                let v = refused(&p.ws, method, r.path, &json!({"path": s(&p.base.join(file)), "projectPath": s(&p.base.join("mine"))}));
                assert!(!is_card(&v) && v["requestable"] == false, "{method} {} {file}: {v}", r.path);
                checked += 1;
            }
        }
    }
    assert!(checked > 200, "the routes ran: {checked}");
    for path in ["/cli/fs/write-file", "/cli/git/commit", "/cli/clone/unpack"] {
        for (door, v) in both_doors(&p.ws, path, "", &json!({"path": s(&p.base.join("mine/sub"))}).to_string()).await {
            assert_eq!(v["hint"], json!(FILES_REASON), "{door} {path}: {v}");
        }
    }
}

/// A path under any key, on any route, stays in the agent's own workspace or
/// there is no card: it runs as a person, who reaches more.
#[cfg(unix)]
#[tokio::test]
async fn a_path_stays_in_the_agent_s_own_workspace() {
    let p = places();
    let link = |to: &str, at: &str| std::os::unix::fs::symlink(p.base.join(to), p.base.join(at)).expect("a link");
    link("shared", "mine/out");
    link("shared/sub", "mine/sub/deep");
    link("nowhere", "mine/broken");
    std::fs::create_dir_all(p.base.join("mine/tpl")).expect("a folder");
    let home = dunce::canonicalize(k2_core::paths::home_dir().expect("a home")).expect("canonical");
    for key in ["dir", "path", "anything"] {
        for own in ["~/work/mine/tpl".to_string(), s(&p.base.join("mine/tpl")), s(&p.base.join("mine")), s(&p.base.join("mine/new/deep")), "tpl".into(), "new/deep".into()] {
            let v = refused(&p.ws, "POST", OPEN, &json!({ key: own }));
            assert!(is_card(&v), "{own}: {v}");
        }
        for out in [
            // Beside it, above it, another workspace's, up and out.
            "~/work/shared", "~/work", "~", "~/work/theirs", "~/work/theirs/notes.md", "~/work/mine/../shared", "../shared",
            // Nothing there yet, however deep.
            "~/newsub/pwn", "~/work/theirs/new/deep", "/tmp/a/b/c",
            // Through a link, with a link in it, and a link to nothing.
            "~/work/mine/out", "~/work/mine/out/new/deep", "out/new/deep", "~/work/mine/sub", "~/work/mine/broken", "broken/x",
        ] {
            let whole = out.strip_prefix("~").map(|rest| format!("{}{rest}", s(&home)));
            for out in std::iter::once(out.to_string()).chain(whole) {
                for (door, v) in both_doors(&p.ws, OPEN, "", &json!({ key: out }).to_string()).await {
                    assert_eq!((&v["requestable"], &v["hint"]), (&json!(false), &json!(FILES_REASON)), "{door} {key}={out}: {v}");
                }
            }
        }
        // Words that only look like one.
        for word in ["/compact", "design", "and/or", "a ~ b", "/api/v1/nope"] {
            assert!(is_card(&refused(&p.ws, "POST", OPEN, &json!({ key: word }))), "{word}");
        }
    }
    // Sent as a list in a text, and in a query.
    let list = format!("[\"{}\"]", s(&p.base.join("shared")));
    assert_eq!(refused(&p.ws, "POST", OPEN, &json!({ "paths": list }))["hint"], json!(FILES_REASON));
    for (door, v) in both_doors(&p.ws, OPEN, "dir=~/work/shared", "").await {
        assert_eq!(v["hint"], json!(FILES_REASON), "{door}: {v}");
    }
}

/// A workspace kept inside the agent's folder is another workspace.
#[test]
fn a_workspace_inside_the_agent_s_folder_is_another_one() {
    let p = places();
    add_workspace_at(&uuid::Uuid::new_v4().to_string(), "wmc", &s(&p.base.join("mine/sub/inner")));
    for dir in ["mine/sub/inner", "mine/sub/inner/a.txt", "mine/sub"] {
        let v = refused(&p.ws, "POST", OPEN, &json!({"dir": s(&p.base.join(dir))}));
        assert_eq!(v["requestable"], false, "{dir}: {v}");
    }
    assert!(is_card(&refused(&p.ws, "POST", OPEN, &json!({"dir": s(&p.base.join("mine/other"))}))));
}

/// The line names the other workspace only to an agent connected to it.
#[test]
fn the_line_names_only_a_workspace_the_agent_may_see() {
    let p = places();
    let hint = || refused(&p.ws, "POST", OPEN, &json!({"workspace": p.other.id}))["hint"].as_str().expect("a line").to_string();
    let before = hint();
    assert!(before.contains("message that workspace's agent") && !before.contains(&p.other.handle), "{before}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_relations (id, source_project_id, target_project_id, relation_type) VALUES (?1, ?2, ?3, 'collaborator')",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), p.ws.id, p.other.id],
        )
        .expect("connect");
    }
    let after = hint();
    assert!(after.contains(&format!("message {}", p.other.handle)) && !after.contains("Settings"), "{after}");
}

/// The files are asked about again right before the run.
#[cfg(unix)]
#[test]
fn a_card_for_a_file_that_left_the_workspace_doesn_t_run() {
    let p = places();
    let _reset = NoRunner;
    let runs = recording_runner();
    let dir = p.base.join("mine/tpl");
    std::fs::create_dir_all(&dir).expect("a folder");
    let card = ask(&p.ws, &refused(&p.ws, "POST", OPEN, &json!({"dir": s(&dir)})));
    std::fs::remove_dir(&dir).expect("remove");
    std::os::unix::fs::symlink(p.base.join("shared"), &dir).expect("a link");
    let a = allow(&p.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs: {a}");
    assert_eq!(row_of(&card).state, RequestState::Stale);
}

fn row_of(card: &Value) -> k2_core::permission::request::PermissionRequest {
    store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request")
}

/// A login's answer to a card.
fn answer_as(ws: &Ws, card: &Value, login: &str) -> (String, Value) {
    let b = json!({ "addr": ws.handle, "id": card["card"], "answer": "Allow" });
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), login);
    (r.status.to_string(), serde_json::from_str(&r.body).expect("json"))
}

/// Who answers is worked out again at the answer, and the stricter counts.
#[test]
fn the_approver_is_asked_for_again_at_the_answer() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let admin = format!("wma{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    k2_core::connect_users::add_user(&admin, "password123").expect("a login");
    k2_core::connect_users::set_role(&admin, k2_core::connect_users::Role::Admin).expect("an Admin");
    let saved = k2_core::db_ops::presets_create_full(None, "kept", "codex", None, None, None, None).expect("saved");
    let card = ask(&w.ws, &refused(&w.ws, "POST", "/cli/presets/update", &json!({"id": saved.id, "command": "codex --other"})));
    assert_eq!(row_of(&card).floor, "admin");
    // The preset now hands out a secret not every workspace may use.
    let v = crate::vault::ensure_test_vault();
    let name = own_secret(&v, &w.ws);
    {
        let env = json!({ "KEY": format!("k2v://ws/{}/{name}", w.ws.handle) }).to_string();
        let db = k2_core::db::shared();
        let n = db.lock().execute("UPDATE agent_presets SET env = ?1 WHERE id = ?2", rusqlite::params![env, saved.id]).expect("env");
        assert_eq!(n, 1);
    }
    // Its Admin sees who it waits for, and an Owner why.
    let seen = |viewer: k2_core::permission::card::Viewer| {
        let doc = k2_core::overlay::get_thread_doc(&w.ws.conv, card["card"].as_str().expect("card")).expect("read").expect("card");
        let v = serde_json::to_value(super::super::view::project(&doc, &viewer, 2)).expect("json");
        v["choice"]["action"]["view"].clone()
    };
    let v = seen(k2_core::permission::card::Viewer::Login { user: admin.clone(), role: "admin".into() });
    assert_eq!((&v["viewer"]["mode"], &v["approvers"]["floor"]), (&json!("wait"), &json!("owner")), "{v}");
    let v = seen(k2_core::permission::card::Viewer::OwnerToken);
    assert!(v["consequences"].as_str().is_some_and(|c| c.starts_with("Only an Owner can allow this: the preset hands out a vault secret")), "{v}");
    let (status, a) = answer_as(&w.ws, &card, &admin);
    assert_eq!((status.as_str(), &a["error"]["required"]), ("403 Forbidden", &json!("owner")), "{a}");
    assert!(runs.borrow().is_empty() && row_of(&card).state.is_open(), "it waits for an Owner");
    let a = allow(&w.ws, &card);
    assert_eq!(runs.borrow().len(), 1, "{a}");
}

/// A secret of `ws`'s own in the test vault; its name.
fn own_secret(v: &k2_vault::LocalVault, ws: &Ws) -> String {
    use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    let name = format!("WMS_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
    let mut r = PutRequest::new(Namespace::User, Scope::workspace(ws.id.clone()), &name, Kind::ApiKey);
    r.hosts = vec!["api.example.com".into()];
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    v.put(r, SecretBytes::from_slice(b"k2test_wms"), &Actor::Owner).expect("put");
    name
}

/// A message that opens a past session again is no card, and says why.
#[tokio::test]
async fn a_message_to_a_past_session_is_never_a_card() {
    let w = world();
    for (door, v) in both_doors(&w.ws, "/cli/workspace/msg", "session=past-1&from=owner&text=hi", "").await {
        assert!(v["never"] == true && v["hint"].as_str().is_some_and(|h| h.contains("open a past session")), "{door}: {v}");
    }
}

/// Where saved sign-ins are kept is a person's.
#[tokio::test]
async fn where_sign_ins_are_kept_is_never_a_card() {
    let w = world();
    for (door, v) in both_doors(&w.ws, "/cli/llm/accounts/storage/set", "", r#"{"storage":"files"}"#).await {
        assert_eq!(v["never"], true, "{door}: {v}");
    }
}

/// The external API is never a card.
#[tokio::test]
async fn the_external_api_is_never_a_card() {
    let w = world();
    for path in ["/v1/w/".to_string(), format!("/v1/w/{}/host-sessions", w.ws.id), format!("/v1/w/{}/message", w.other.id), "/v1/sandboxes".into(), "/v1/agents/hire".into()] {
        for (door, v) in both_doors(&w.ws, &path, "", "{}").await {
            assert_eq!(v["never"], true, "{door} {path}: {v}");
            assert!(v["hint"].as_str().is_some_and(|h| h.contains("use your own commands instead")), "{door} {path}: {v}");
        }
    }
}

/// The card system's own settings are a person's.
#[tokio::test]
async fn the_card_system_s_settings_are_never_a_card() {
    let w = world();
    for (path, body) in [
        ("/cli/settings/update", json!({"permissionCardsDefaultApplied": false})),
        ("/cli/settings/update", json!({"permissionApprovers": []})),
        ("/cli/settings/reset", json!({})),
    ] {
        for (door, v) in both_doors(&w.ws, path, "", &body.to_string()).await {
            assert_eq!(v["never"], true, "{door} {path} {body}: {v}");
        }
    }
    for (door, v) in both_doors(&w.ws, "/cli/settings/update", "", &json!({"keepAwake": true}).to_string()).await {
        assert!(is_card(&v), "{door}: an ordinary setting: {v}");
    }
}

/// After a restart the card says the request is gone.
#[test]
fn a_card_whose_request_is_gone_says_so() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let v = over_socket(&w.ws, OPEN, "", &json!({"team": "design"}).to_string());
    let card = ask(&w.ws, &v);
    request_once::forget(v["params"]["ref"].as_str().expect("ref"));
    allow(&w.ws, &card);
    assert!(runs.borrow().is_empty());
    let row = store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request");
    assert!(row.result_message.as_deref().unwrap_or_default().contains("The exact request is gone"), "{row:?}");
}

/// A secret the request names is asked about again at the answer, wherever
/// the request names it.
#[test]
fn a_secret_no_longer_shared_stops_the_run() {
    use k2_vault::{Actor, Scope, SecretStore};
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let v = crate::vault::ensure_test_vault();
    let name = own_secret(&v, &w.ws);
    let query = format!("label=mine&command=k2v%3A%2F%2Fws%2F{}%2F{name}", w.ws.handle);
    let p = over_socket(&w.ws, "/cli/presets/create", &query, "");
    let card = ask(&w.ws, &p);
    v.destroy(&k2_vault::Selector::user(Scope::workspace(w.ws.id.clone()), &name), &Actor::Owner).expect("destroy");
    allow(&w.ws, &card);
    assert!(runs.borrow().is_empty(), "nothing runs");
    let row = store::get_by_display_id(card["id"].as_str().expect("id")).expect("db").expect("the request");
    assert!(row.result_message.as_deref().unwrap_or_default().contains("may not use now"), "{row:?}");
}

/// The same request refused again asks the higher of its approvers.
#[test]
fn a_request_kept_twice_asks_the_higher_approver() {
    let w = world();
    let params = HashMap::new();
    let body = json!({"team": format!("t-{}", &uuid::Uuid::new_v4().simple().to_string()[..6])});
    let req = kept(&w.ws.id, "POST", OPEN, &params, Some(&body));
    let keep = |floor| request_once::keep(&req, None, floor).expect("kept");
    let first = keep(Floor::Admin);
    let again = keep(Floor::Owner);
    assert_eq!((&again.id, again.floor), (&first.id, Floor::Owner));
    assert_eq!(keep(Floor::Admin).floor, Floor::Owner, "and never a lower one");
}

/// Who asks is the server's to say, at every door and wherever the request
/// says it: its own `from` runs only where it is a value of the route's.
#[tokio::test]
async fn who_asks_is_the_server_s_mark() {
    let w = world();
    let _reset = NoRunner;
    let runs = recording_runner();
    let own = Some(&w.ws.handle);
    let ran_from = |v: &Value| {
        assert!(is_card(v), "{v}");
        allow(&w.ws, &ask(&w.ws, v));
        runs.borrow().last().expect("it ran").query.get("from").cloned()
    };
    for (n, (query, body)) in [("from=owner", ""), ("", "from=owner")].into_iter().enumerate() {
        let query = format!("n={n}&{query}");
        for (door, v) in both_doors(&w.ws, OPEN, &query, body).await {
            assert_eq!(ran_from(&v).as_ref(), own, "{door} ?{query} {body}");
        }
        // A route agents can't use at all, before the socket's own mark.
        let params = crate::routes::http::parse_params("/x", &format!("{query}&gated=1&{body}"));
        let gated = walls::cell_gated_body_said("POST", OPEN, &query, &params, body.as_bytes(), &w.ws.id).expect("taught");
        let v: Value = serde_json::from_str(&gated).expect("json");
        assert_eq!(ran_from(&v["permission"]).as_ref(), own, "gated ?{query} {body}");
    }
    // In a JSON body it makes no card.
    for (door, v) in both_doors(&w.ws, OPEN, "", r#"{"from":"owner","n":1}"#).await {
        assert!(v["requestable"] == false && v["hint"].as_str().is_some_and(|h| h.contains("send it without")), "{door}: {v}");
    }
    // The old name a rename gives.
    for (door, v) in both_doors(&w.ws, "/cli/heartbeat/rename", "from=morning&to=evening", "").await {
        assert_eq!(ran_from(&v).as_deref(), Some("morning"), "{door}");
    }
    assert_eq!(ran_from(&over_socket(&w.ws, "/cli/heartbeat/rename", "to=evening", "")), None, "none given, none made up");
    // There it may come in a JSON body too.
    for (door, v) in both_doors(&w.ws, "/cli/heartbeat/rename", "", r#"{"from":"morning","to":"evening"}"#).await {
        assert!(is_card(&v), "{door}: {v}");
        allow(&w.ws, &ask(&w.ws, &v));
        let body = runs.borrow().last().expect("it ran").body.clone();
        assert_eq!(body, Some(json!({"from": "morning", "to": "evening"})), "{door}");
    }
}

/// A request whose body nobody read has no card: it couldn't show it.
#[tokio::test]
async fn a_body_nobody_read_makes_no_card() {
    let w = world();
    let params = HashMap::new();
    let response = owner_only();
    let req = Refused { status: 403, method: "POST", path: OPEN, params: &params, body: None, response: &response, workspace_id: &w.ws.id };
    let said = |unread| Said { unread, ..Said::default() };
    let hint = |unread| super::super::generic::fallthrough_said(&req, Some(&said(unread)));
    assert!(is_card(&hint(false)));
    assert!(hint(true)["hint"].as_str().is_some_and(|h| h.contains("wasn't read")), "{}", hint(true));
}

/// Two folders no workspace has are two values; one beside a name is none.
#[test]
fn two_folders_are_two_values() {
    let w = world();
    let ask_with = |a: &str, b: &str| over_socket(&w.ws, OPEN, &format!("project={a}"), &json!({ "project": b }).to_string());
    assert_eq!(ask_with("/tmp/no-ws-a", "/tmp/no-ws-b")["hint"], json!(super::super::said::disagreement_reason("project")));
    assert!(is_card(&ask_with(&w.ws.path, "launch-group")));
}
