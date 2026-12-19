//! Who may read an agent's activity, and how the sources become one list.

use super::*;

fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn call(who: &Who, pairs: &[(&str, &str)]) -> (String, Value) {
    let r = handle(who, false, &q(pairs));
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("json {e}: {}", r.body)))
}

fn agent(ws: &str) -> Who {
    Who::Agent { project_id: ws.to_string(), session_id: "s".into() }
}

fn workspace(name: &str) -> (String, String) {
    k2_core::db::init_for_tests();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{name}-{}", &id[..8]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, format!("/tmp/agent-activity-{handle}")])
        .expect("seed project");
    (id, handle)
}

fn item(at: i64, kind: &'static str, what: &str, reference: &str) -> Item {
    Item { at, workspace_id: "w".into(), kind, what: what.into(), reference: reference.into(), ..Item::default() }
}

fn brief(items: &[Item]) -> Vec<(i64, &'static str, &str, &str)> {
    items.iter().map(|i| (i.at, i.kind, i.what.as_str(), i.state.as_str())).collect()
}

#[test]
fn a_change_and_what_it_made_are_one_item() {
    let mut sent = item(10_000, "message", "msg", "m_1");
    sent.state = "typed_in".into();
    sent.target = "ops".into();
    let mut change = item(10_250, "change", "msg", "m_1");
    change.rights = Some("owner".into());
    let older = item(5_000, "message", "msg", "m_0");
    let out = merge(vec![change], vec![older, sent]);
    assert_eq!(brief(&out), [(10_250, "message", "msg", "typed_in"), (5_000, "message", "msg", "")]);
    assert_eq!((out[0].rights.as_deref(), out[0].target.as_str()), (Some("owner"), "ops"));
}

#[test]
fn a_feed_event_is_left_out_only_when_its_change_is_there() {
    let out = merge(
        vec![item(10_250, "change", "done", "")],
        vec![item(10_000, "event", "task.done", ""), item(2_000, "event", "task.done", ""), item(10_000, "event", "heartbeat.restarted", "")],
    );
    assert_eq!(brief(&out), [(10_250, "change", "done", ""), (10_000, "event", "heartbeat.restarted", ""), (2_000, "event", "task.done", "")]);
    let mut other = item(10_000, "event", "task.done", "");
    other.workspace_id = "elsewhere".into();
    assert_eq!(merge(vec![item(10_250, "change", "done", "")], vec![other]).len(), 2, "another agent's");
}

#[test]
fn an_agent_reads_its_own_only() {
    // A passport's own name is looked up in the session file of a home.
    let _home = k2_core::test_env::TempHome::new();
    let (a, a_handle) = workspace("aa-own");
    let (_b, b_handle) = workspace("aa-other");
    for pairs in [&[][..], &[("agent", a_handle.as_str())], &[("agent", a.as_str())], &[("project", "/tmp")]] {
        let (status, v) = call(&agent(&a), pairs);
        assert_eq!((status.as_str(), v["agent"]["id"].as_str()), ("200 OK", Some(a.as_str())), "{pairs:?}: {v}");
    }
    for pairs in [&[("agent", b_handle.as_str())][..], &[("all", "1")], &[("agent", "nobody-here")]] {
        let (status, v) = call(&agent(&a), pairs);
        assert_eq!((status.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("forbidden")), "{pairs:?}");
    }
    let member = Who::Login { username: "mo".into(), role: k2_core::connect_users::Role::Member };
    for who in [member, Who::Invalid, Who::Wrong] {
        assert_eq!(call(&who, &[("agent", &a_handle)]).0, "403 Forbidden");
    }
    assert_eq!(call(&Who::Owner, &[("agent", &b_handle)]).0, "200 OK");
    assert_eq!(call(&Who::Owner, &[("all", "1")]).0, "200 OK");
    assert_eq!(call(&Who::Owner, &[("agent", "nobody-here")]).1["error"]["code"], "not_found");
    assert_eq!(call(&Who::Owner, &[]).1["error"]["code"], "usage");
    assert_eq!(call(&Who::Owner, &[("all", "1"), ("since", "soon")]).1["error"]["code"], "usage");
    assert_eq!(call(&Who::Owner, &[("all", "1"), ("limit", "501")]).1["error"]["code"], "usage");
    assert_eq!(handle(&Who::Owner, true, &HashMap::new()).status, "405 Method Not Allowed");
}

#[test]
fn every_source_is_in_the_list_newest_first() {
    let (ws, handle) = workspace("aa-all");
    let (to, to_handle) = workspace("aa-to");
    let now = chrono::Utc::now().timestamp();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert(
            &conn,
            &[Row {
                at: now * 1000,
                workspace_id: ws.clone(),
                session_id: "s-x".into(),
                session_kind: "sidecar".into(),
                session_name: "rev".into(),
                what: "workspace set".into(),
                target: "default_model".into(),
                rights: RIGHTS_OWN.into(),
                proof: "passport".into(),
                server: "alice.k2.dev".into(),
                ..Row::default()
            }],
        )
        .expect("a change");
        conn.execute(
            "INSERT INTO msg_deliveries (id, sender_workspace_id, via, target_workspace_id, target, delivered, at, state, summary) \
             VALUES (?1, ?2, 'passport', ?3, ?4, 1, ?5, 'typed_in', 'THE-TEXT')",
            params![deliveries::new_id(), ws, to, format!("/tmp/agent-activity-{to_handle}"), now - 10],
        )
        .expect("a message");
        conn.execute(
            "INSERT INTO permission_requests (id, workspace_id, session_id, action, params_hash, text_hash, why, state, floor, created_at, expires_at) \
             VALUES (?1, ?2, 's-x', 'x.y', 'h', 'h', 'THE-WHY', 'approved', 'admin', ?3, ?3)",
            params![uuid::Uuid::new_v4().to_string(), ws, now - 20],
        )
        .expect("a card");
        conn.execute("INSERT INTO activity_feed (project_id, actor, event_type, summary, created_at) VALUES (?1, 'a', 'status', 'THE-STATUS', ?2)", params![ws, now - 30])
            .expect("an event");
    }
    let (status, v) = call(&Who::Owner, &[("agent", &handle)]);
    assert_eq!(status, "200 OK", "{v}");
    let got: Vec<(&str, &str, &str, &str)> = v["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|i| (i["kind"].as_str().unwrap(), i["what"].as_str().unwrap(), i["target"].as_str().unwrap(), i["state"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("change", "workspace set", "default_model", ""),
            ("message", "msg", to_handle.as_str(), "typed_in"),
            ("card", "permission request", "x.y", "approved"),
            ("event", "status", "", ""),
        ]
    );
    let text = v.to_string();
    assert!(!text.contains("THE-"), "no text, why or status: {text}");
    assert_eq!(v["items"][0]["session"], json!({"id": "s-x", "kind": "sidecar", "name": "rev"}));
    assert_eq!(v["items"][2]["session"]["name"], "rev", "a session is named as its change names it");
    assert_eq!((&v["items"][0]["rights"], &v["items"][1]["rights"]), (&json!("own"), &Value::Null));
    let (_, v) = call(&Who::Owner, &[("agent", &handle), ("limit", "2")]);
    assert_eq!((v["items"].as_array().map(Vec::len), &v["more"]), (Some(2), &json!(true)));
    let (_, v) = call(&Who::Owner, &[("agent", &handle), ("since", &(now - 15).to_string())]);
    assert_eq!(v["items"].as_array().map(Vec::len), Some(2));
}
