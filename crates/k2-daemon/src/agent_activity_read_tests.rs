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

/// The cards a test stores go with it. Every test of the process reads the
/// same table: a card left behind is another test's too.
struct Cards(String);

impl Drop for Cards {
    fn drop(&mut self) {
        let gone = k2_core::db::shared().lock().execute("DELETE FROM permission_requests WHERE workspace_id = ?1", [&self.0]);
        if let Err(e) = gone {
            if !std::thread::panicking() {
                panic!("take the cards of {} away: {e}", self.0);
            }
        }
    }
}

/// A card's id as K2 makes them, `n` its place among those of `ws`.
fn card_id(n: char, ws: &str) -> String {
    let id = format!("pr_{n}{}", &ws.replace('-', "")[..20]);
    assert!(k2_core::permission::request::RequestId::parse(&id).is_some(), "{id}");
    id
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
    let out = merge(vec![change], vec![older, sent], &Elsewhere::default());
    assert_eq!(brief(&out), [(10_250, "message", "msg", "typed_in"), (5_000, "message", "msg", "")]);
    assert_eq!((out[0].rights.as_deref(), out[0].target.as_str()), (Some("owner"), "ops"));
}

#[test]
fn a_feed_event_is_left_out_only_when_its_change_is_there() {
    let out = merge(
        vec![item(10_250, "change", "done", "")],
        vec![item(10_000, "event", "task.done", ""), item(2_000, "event", "task.done", ""), item(10_000, "event", "heartbeat.restarted", "")],
        &Elsewhere::default(),
    );
    assert_eq!(brief(&out), [(10_250, "change", "done", ""), (10_000, "event", "heartbeat.restarted", ""), (2_000, "event", "task.done", "")]);
    let mut other = item(10_000, "event", "task.done", "");
    other.workspace_id = "elsewhere".into();
    assert_eq!(merge(vec![item(10_250, "change", "done", "")], vec![other], &Elsewhere::default()).len(), 2, "another agent's");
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
    let _cards = Cards(ws.clone());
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
            params![card_id('a', &ws), ws, now - 20],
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
    assert_eq!(v["items"][0]["session"], json!({"id": "s-x", "kind": "sidecar", "name": "rev", "login": null}));
    assert_eq!(v["items"][2]["session"]["name"], "rev", "a session is named as its change names it");
    assert_eq!((&v["items"][0]["rights"], &v["items"][1]["rights"]), (&json!("own"), &Value::Null));
    let (_, v) = call(&Who::Owner, &[("agent", &handle), ("limit", "2")]);
    assert_eq!((v["items"].as_array().map(Vec::len), &v["more"]), (Some(2), &json!(true)));
    let (_, v) = call(&Who::Owner, &[("agent", &handle), ("since", &(now - 15).to_string())]);
    assert_eq!(v["items"].as_array().map(Vec::len), Some(2));
}

/// Rows at fixed times for the window and kind tests (`start` a whole second):
/// `n` changes, at `start + 500` ms and then every second, and a message at
/// `start + 2000` (its table keeps whole seconds).
fn seeded(name: &str, start: i64, n: i64) -> (String, String) {
    let (ws, handle) = workspace(name);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let rows: Vec<Row> = (0..n)
        .map(|k| Row {
            at: start + k * 1000 + 500,
            workspace_id: ws.clone(),
            what: format!("done {k}"),
            rights: RIGHTS_OWN.into(),
            proof: "passport".into(),
            ..Row::default()
        })
        .collect();
    store::insert(&conn, &rows).expect("changes");
    conn.execute(
        "INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, delivered, at, state) VALUES (?1, ?2, 'passport', 'ops', 1, ?3, 'typed_in')",
        params![deliveries::new_id(), ws, (start + 2000) / 1000],
    )
    .expect("a message");
    (ws, handle)
}

fn whats(v: &Value) -> Vec<String> {
    v["items"].as_array().expect("items").iter().map(|i| i["what"].as_str().unwrap_or_default().to_string()).collect()
}

/// `before=` is a cursor: the rows strictly older than an item's `at`, and the
/// pages together are the whole list once.
#[test]
fn before_pages_through_the_list() {
    let start = (chrono::Utc::now().timestamp() - 3600) * 1000;
    let (_, h) = seeded("aa-before", start, 5);
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut pairs = vec![("agent", h.as_str()), ("limit", "2")];
        if let Some(c) = cursor.as_deref() {
            pairs.push(("before", c));
        }
        let (status, v) = call(&Who::Owner, &pairs);
        assert_eq!(status, "200 OK", "{v}");
        let items = v["items"].as_array().expect("items").clone();
        assert!(items.iter().all(|i| cursor.as_deref().is_none_or(|c| i["at"].as_i64().unwrap() < c.parse::<i64>().unwrap())), "strictly older: {v}");
        seen.extend(whats(&v));
        if v["more"] != json!(true) {
            break;
        }
        cursor = Some(items.last().expect("a page with more has items")["at"].as_i64().unwrap().to_string());
    }
    assert_eq!(seen, ["done 4", "done 3", "done 2", "msg", "done 1", "done 0"], "every row once, newest first");
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("before", &(start + 2000).to_string())]);
    assert_eq!(whats(&v), ["done 1", "done 0"], "not the item at that time");
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("before", &(start + 2001).to_string())]);
    assert_eq!(whats(&v), ["msg", "done 1", "done 0"]);
    assert_eq!(v["before"], json!(start + 2001));
    assert_eq!(call(&Who::Owner, &[("agent", &h), ("before", "soon")]).1["error"]["code"], "usage");
}

/// `until=` ends a window on the server, `since=` starts it; `more` is about
/// that window.
#[test]
fn until_cuts_a_window() {
    let start = (chrono::Utc::now().timestamp() - 7200) * 1000;
    let (_, h) = seeded("aa-until", start, 5);
    let (from, to) = ((start + 1000).to_string(), (start + 3000).to_string());
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("since", &(from.parse::<i64>().unwrap() / 1000).to_string()), ("until", &to)]);
    assert_eq!(whats(&v), ["done 2", "msg", "done 1"], "from since, up to until and not at it: {v}");
    assert_eq!((&v["more"], &v["until"]), (&json!(false), &json!(start + 3000)));
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("until", &to), ("limit", "2")]);
    assert_eq!((whats(&v), &v["more"]), (vec!["done 2".to_string(), "msg".to_string()], &json!(true)));
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("until", &to), ("before", &(start + 2001).to_string())]);
    assert_eq!(whats(&v), ["msg", "done 1", "done 0"], "the earlier of the two");
}

/// `kind=` filters on the server, so `more` is right under it.
#[test]
fn kind_filters_on_the_server() {
    let start = (chrono::Utc::now().timestamp() - 10_800) * 1000;
    let (_, h) = seeded("aa-kind", start, 120);
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "message"), ("limit", "5")]);
    assert_eq!((whats(&v), &v["more"], &v["kind"]), (vec!["msg".to_string()], &json!(false), &json!("message")), "the one message, past 120 changes: {v}");
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "change"), ("limit", "5")]);
    assert_eq!((v["items"].as_array().map(Vec::len), &v["more"]), (Some(5), &json!(true)));
    assert!(v["items"].as_array().expect("items").iter().all(|i| i["kind"] == "change"), "{v}");
    for k in KINDS {
        assert_eq!(call(&Who::Owner, &[("agent", &h), ("kind", k)]).0, "200 OK", "{k}");
    }
    assert_eq!(call(&Who::Owner, &[("agent", &h), ("kind", "chat")]).1["error"]["code"], "usage");
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "vault")]);
    assert!(whats(&v).is_empty(), "{v}");
}

/// A change that made a message is a message, under `kind=change` too.
#[test]
fn a_list_of_changes_leaves_out_what_became_a_message() {
    let (ws, h) = workspace("aa-kind-made");
    let now = chrono::Utc::now().timestamp() - 100;
    let id = deliveries::new_id();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert(&conn, &[Row { at: now * 1000, workspace_id: ws.clone(), what: "msg".into(), reference: id.clone(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() }])
            .expect("the change");
        conn.execute(
            "INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, delivered, at, state) VALUES (?1, ?2, 'passport', 'ops', 1, ?3, 'typed_in')",
            params![id, ws, now],
        )
        .expect("its message");
    }
    assert!(whats(&call(&Who::Owner, &[("agent", &h), ("kind", "change")]).1).is_empty());
    assert_eq!(whats(&call(&Who::Owner, &[("agent", &h), ("kind", "message")]).1), ["msg"]);
}

/// When this server began keeping the list, from the migration.
#[test]
fn the_answer_says_when_the_list_began() {
    let (_, h) = workspace("aa-started");
    let (_, v) = call(&Who::Owner, &[("agent", &h)]);
    let at = v["startedAt"].as_i64().unwrap_or_else(|| panic!("startedAt: {v}"));
    assert!(at > 1_700_000_000_000 && at <= chrono::Utc::now().timestamp_millis(), "{at}");
}

/// A terminal row's session carries the login that opened it; others carry
/// none.
#[test]
fn a_terminal_row_names_its_login() {
    let (ws, h) = workspace("aa-login");
    let now = chrono::Utc::now().timestamp() - 50;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let row = |at: i64, sid: &str, kind: &str, name: &str| Row {
            at,
            workspace_id: ws.clone(),
            session_id: sid.into(),
            session_kind: kind.into(),
            session_name: name.into(),
            what: "done".into(),
            rights: RIGHTS_OWN.into(),
            proof: "passport".into(),
            ..Row::default()
        };
        store::insert(&conn, &[row(now * 1000, "t1", "terminal", "mo"), row(now * 1000 - 1, "t2", "terminal", ""), row(now * 1000 - 2, "m1", "main", "")]).expect("rows");
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h)]);
    let logins: Vec<&Value> = v["items"].as_array().expect("items").iter().map(|i| &i["session"]["login"]).collect();
    assert_eq!(logins, [&json!("mo"), &Value::Null, &Value::Null]);
}

/// A setting change reads with its name in words beside its key.
#[test]
fn a_setting_change_has_its_name_in_words() {
    assert_eq!(target_name("workspace set", "default_model", ""), "default model");
    assert_eq!(target_name("settings update", "defaultModel, terminal", ""), "default model, terminal");
    assert_eq!(target_name("settings update", "phonePushEnabled, …", ""), "phone push enabled, …");
    assert_eq!(target_name("workspace set", "allow_remote_instruct", ""), "messages from agents on other servers");
    assert_eq!(target_name("msg", "default_model", ""), "", "only a setting change");
    assert_eq!(target_name("workspace set", "", ""), "");
    let (ws, h) = workspace("aa-setting");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert(&conn, &[Row { at: chrono::Utc::now().timestamp_millis() - 1000, workspace_id: ws, what: "workspace set".into(), target: "default_model".into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() }])
            .expect("row");
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h)]);
    assert_eq!((&v["items"][0]["target"], &v["items"][0]["targetName"]), (&json!("default_model"), &json!("default model")));
}

/// Items at the very same millisecond keep their order across a page break:
/// `nextBefore` names the last one, and the next page starts after it.
#[test]
fn a_page_break_inside_one_millisecond_loses_nothing() {
    let (ws, h) = workspace("aa-tie");
    let at = (chrono::Utc::now().timestamp() - 600) * 1000 + 250;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let row = |at: i64, what: &str| Row { at, workspace_id: ws.clone(), what: what.into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() };
        store::insert(&conn, &[row(at - 5000, "older"), row(at, "same 1"), row(at, "same 2"), row(at, "same 3")]).expect("rows");
    }
    let (mut seen, mut cursor, mut pages) = (Vec::new(), None::<String>, 0);
    loop {
        let mut pairs = vec![("agent", h.as_str()), ("limit", "2")];
        if let Some(c) = cursor.as_deref() {
            pairs.push(("before", c));
        }
        let (status, v) = call(&Who::Owner, &pairs);
        assert_eq!(status, "200 OK", "{v}");
        seen.extend(whats(&v));
        pages += 1;
        match v["nextBefore"].as_str() {
            Some(next) => {
                assert_eq!(v["more"], json!(true));
                let last = v["items"].as_array().expect("items").last().expect("a page").clone();
                assert_eq!(next, format!("{}:{}", last["at"], last["id"].as_str().expect("an id")), "the cursor is the last item's");
                cursor = Some(next.to_string());
            }
            None => {
                assert_eq!(v["more"], json!(false));
                break;
            }
        }
    }
    assert_eq!(seen, ["same 3", "same 2", "same 1", "older"], "all three at one millisecond, once each");
    assert_eq!(pages, 2);
    // A plain <at> still reads strictly older ones.
    assert_eq!(whats(&call(&Who::Owner, &[("agent", &h), ("before", &at.to_string())]).1), ["older"]);
    assert_eq!(call(&Who::Owner, &[("agent", &h), ("before", "12:")]).1["error"]["code"], "usage");
}

/// A switch turned off says so: its value, and what it turns.
#[test]
fn a_switch_has_its_value_and_reads_as_a_switch() {
    assert_eq!(target_name("workspace set", "agent_enabled", "false"), "the agent");
    assert_eq!(target_name("settings update", "phonePushEnabled", "true"), "phone push");
    assert_eq!(target_name("workspace set", "default_model", ""), "default model", "not a switch");
    let (ws, h) = workspace("aa-switch");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let at = chrono::Utc::now().timestamp_millis() - 2000;
        let row = |at: i64, target: &str, value: &str| Row { at, workspace_id: ws.clone(), what: "workspace set".into(), target: target.into(), value: value.into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() };
        store::insert(&conn, &[row(at - 1, "default_model", ""), row(at, "agent_enabled", "false")]).expect("rows");
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h)]);
    let shown = |n: usize| (v["items"][n]["target"].clone(), v["items"][n]["targetName"].clone(), v["items"][n]["value"].clone());
    assert_eq!(shown(0), (json!("agent_enabled"), json!("the agent"), json!(false)));
    assert_eq!(shown(1), (json!("default_model"), json!("default model"), Value::Null));
}

/// `since=` takes Unix milliseconds too, beside its v1 forms.
#[test]
fn since_takes_milliseconds() {
    let start = (chrono::Utc::now().timestamp() - 14_400) * 1000;
    let (_, h) = seeded("aa-since-ms", start, 3);
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("since", &(start + 1501).to_string())]);
    assert_eq!(whats(&v), ["done 2", "msg"], "{v}");
    assert_eq!(v["since"], json!(start + 1501));
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("since", &((start + 1000) / 1000).to_string())]);
    assert_eq!(whats(&v), ["done 2", "msg", "done 1"], "whole seconds as in v1");
}

/// A message, a job or a card belongs to a change of its own workspace only.
#[test]
fn a_change_takes_what_its_own_workspace_made() {
    let mut theirs = item(10_000, "message", "msg", "m_1");
    theirs.workspace_id = "elsewhere".into();
    let out = merge(vec![item(10_250, "change", "msg", "m_1")], vec![theirs], &Elsewhere::default());
    assert_eq!(out.len(), 2, "{out:?}");
}

/// No text of any feed event, ever: an awareness signal, an older message
/// event, a heartbeat's error. The feed's placeholder workspaces are nobody's.
#[test]
fn a_feed_event_is_its_name_only() {
    let (ws, h) = workspace("aa-feed");
    let now = chrono::Utc::now().timestamp() - 30;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (who, kind, text) in [
            (ws.as_str(), "signal:msg", "[x] THE-MESSAGE-TEXT"),
            (ws.as_str(), "signal:status", "[x] THE-STATUS-TEXT"),
            (ws.as_str(), "signal:budget-denied", "THE-BUDGET-TEXT"),
            (ws.as_str(), "message", "THE-OLD-MESSAGE"),
            (ws.as_str(), "heartbeat.restarted", "error: THE-ERROR-TEXT"),
            ("_orphan", "task.done", "THE-ORPHAN"),
            ("_broadcast", "task.done", "THE-BROADCAST"),
        ] {
            conn.execute("INSERT INTO activity_feed (project_id, actor, event_type, summary, created_at) VALUES (?1, 'a', ?2, ?3, ?4)", params![who, kind, text, now])
                .expect("an event");
        }
    }
    for pairs in [vec![("agent", h.as_str())], vec![("all", "1")]] {
        let (_, v) = call(&Who::Owner, &pairs);
        let text = v.to_string();
        assert!(!text.contains("THE-"), "no text: {text}");
        assert!(!text.contains("_orphan") && !text.contains("_broadcast"), "{text}");
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "event")]);
    let events: Vec<(&str, &str)> = v["items"].as_array().expect("items").iter().map(|i| (i["what"].as_str().unwrap(), i["target"].as_str().unwrap())).collect();
    assert_eq!(events.len(), 5, "{v}");
    assert!(events.iter().all(|(_, t)| t.is_empty()), "{events:?}");
}

/// Pages that end on a change never show what it made again, and items at
/// one second across a page break all show, once.
#[test]
fn pages_neither_repeat_nor_drop_an_item() {
    let (ws, h) = workspace("aa-pages");
    let t = chrono::Utc::now().timestamp() - 900;
    let (made, a, b, c) = (deliveries::new_id(), deliveries::new_id(), deliveries::new_id(), deliveries::new_id());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert(&conn, &[Row { at: t * 1000 + 250, workspace_id: ws.clone(), what: "msg".into(), target: "made".into(), reference: made.clone(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() }])
            .expect("the change");
        for (id, to) in [(made.as_str(), "made"), (a.as_str(), "one"), (b.as_str(), "two"), (c.as_str(), "three")] {
            conn.execute(
                "INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, delivered, at, state) VALUES (?1, ?2, 'passport', ?3, 1, ?4, 'typed_in')",
                params![id, ws, to, t],
            )
            .expect("a message");
        }
    }
    let (mut seen, mut cursor) = (Vec::new(), None::<String>);
    loop {
        let mut pairs = vec![("agent", h.as_str()), ("limit", "1")];
        if let Some(c) = cursor.as_deref() {
            pairs.push(("before", c));
        }
        let (_, v) = call(&Who::Owner, &pairs);
        seen.extend(v["items"].as_array().expect("items").iter().map(|i| i["target"].as_str().unwrap().to_string()));
        match v["nextBefore"].as_str() {
            Some(n) => cursor = Some(n.to_string()),
            None => break,
        }
    }
    seen.sort();
    assert_eq!(seen, ["made", "one", "three", "two"], "each once");
}

/// A time a list can't be asked about is refused; whole seconds and
/// milliseconds both read as times.
#[test]
fn a_time_out_of_range_is_refused() {
    let (_, h) = workspace("aa-range");
    for (name, v) in [("until", "99999999999999999"), ("since", "99999999999999999"), ("before", "99999999999999999:c:1")] {
        assert_eq!(call(&Who::Owner, &[("agent", &h), (name, v)]).1["error"]["code"], "usage", "{name}");
    }
    let secs = (chrono::Utc::now().timestamp() - 60).to_string();
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("until", &secs)]);
    assert_eq!(v["until"].as_i64().map(|ms| ms / 1000), secs.parse().ok(), "seconds read as seconds: {v}");
}

/// What a read of the list costs on a large table: every agent's, a kind
/// that is rare, a page far back (printed for the cover note).
#[test]
#[ignore = "a measurement, run on its own"]
fn measure_reads_on_a_large_table() {
    let (ws, h) = workspace("aa-big");
    let now = chrono::Utc::now().timestamp() - 86_400;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let rows: Vec<Row> = (0..200_000)
            .map(|k| Row { at: (now - k) * 1000 + 7, workspace_id: if k % 4 == 0 { ws.clone() } else { format!("other-{}", k % 50) }, what: "workspace set".into(), target: "default_model".into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() })
            .collect();
        store::insert(&conn, &rows).expect("changes");
        let tx = conn.unchecked_transaction().expect("tx");
        for k in 0..50_000i64 {
            tx.execute("INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, delivered, at, state) VALUES (?1, ?2, 'passport', 'ops', 1, ?3, 'typed_in')", params![deliveries::new_id(), ws, now - k * 3])
                .expect("a message");
            tx.execute("INSERT INTO activity_feed (project_id, actor, event_type, summary, created_at) VALUES (?1, 'a', 'task.done', 's', ?2)", params![ws, now - k * 3])
                .expect("an event");
        }
        tx.commit().expect("commit");
    }
    let far = ((now - 150_000) * 1000).to_string();
    for (what, pairs) in [
        ("--all, 50", vec![("all", "1")]),
        ("one agent, 50", vec![("agent", h.as_str())]),
        ("kind=event, 50", vec![("agent", h.as_str()), ("kind", "event")]),
        ("kind=card (none), 50", vec![("all", "1"), ("kind", "card")]),
        ("a page far back", vec![("all", "1"), ("before", far.as_str())]),
    ] {
        let t = std::time::Instant::now();
        let (status, v) = call(&Who::Owner, &pairs);
        println!("MEASURE {what}: {:?}, {} items, more {}", t.elapsed(), v["items"].as_array().map_or(0, Vec::len), v["more"]);
        assert_eq!(status, "200 OK", "{v}");
    }
}

/// `before=` takes a UTC time with colons, and an item's `<at>:<id>` reads
/// its `at` as milliseconds whatever its length.
#[test]
fn before_takes_a_time_with_colons() {
    let start = (chrono::Utc::now().timestamp() / 60 - 300) * 60 * 1000;
    let (_, h) = seeded("aa-before-time", start, 3);
    let minute_after = chrono::DateTime::from_timestamp_millis(start + 60_000).expect("a time").format("%Y-%m-%d %H:%M").to_string();
    let (status, v) = call(&Who::Owner, &[("agent", &h), ("before", &minute_after)]);
    assert_eq!(status, "200 OK", "{v}");
    assert_eq!(whats(&v), ["done 2", "msg", "done 1", "done 0"]);
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("before", "1700000000:c:1")]);
    assert_eq!((&v["before"], &v["beforeId"]), (&json!(1_700_000_000_i64), &json!("c:1")), "the at as written, in ms");
}

/// Items in one second page in the order the list has them, however they
/// were stored: messages, cards and feed events (every agent's too).
#[test]
fn a_second_of_items_pages_in_the_list_s_order() {
    let (ws, h) = workspace("aa-order");
    let _cards = Cards(ws.clone());
    let t = chrono::Utc::now().timestamp() - 1200;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // Stored in an order unlike their ids'.
        for id in ["m_a", "m_e", "m_b", "m_d", "m_c"] {
            conn.execute("INSERT INTO msg_deliveries (id, sender_workspace_id, via, target, delivered, at, state) VALUES (?1, ?2, 'passport', ?1, 1, ?3, 'typed_in')", params![format!("{id}-{ws}"), ws, t])
                .expect("a message");
        }
        for n in ['a', 'e', 'b', 'd', 'c'] {
            conn.execute(
                "INSERT INTO permission_requests (id, workspace_id, session_id, action, params_hash, text_hash, why, state, floor, created_at, expires_at) VALUES (?1, ?2, 's', ?1, 'h', 'h', 'w', 'approved', 'admin', ?3, ?3)",
                params![card_id(n, &ws), ws, t - 60],
            )
            .expect("a card");
        }
        for _ in 0..5 {
            conn.execute("INSERT INTO activity_feed (project_id, actor, event_type, summary, created_at) VALUES (?1, 'a', 'workspace.created', '', ?2)", params![ws, t - 120]).expect("an event");
        }
    }
    let page_all = |pairs: Vec<(&str, &str)>| -> Vec<String> {
        let (mut seen, mut cursor) = (Vec::new(), None::<String>);
        loop {
            let mut p = pairs.clone();
            p.push(("limit", "1"));
            if let Some(c) = cursor.as_deref() {
                p.push(("before", c));
            }
            let (_, v) = call(&Who::Owner, &p);
            seen.extend(v["items"].as_array().expect("items").iter().map(|i| i["id"].as_str().unwrap().to_string()));
            match v["nextBefore"].as_str() {
                Some(n) => cursor = Some(n.to_string()),
                None => return seen,
            }
        }
    };
    for kind in ["message", "card"] {
        let seen = page_all(vec![("agent", h.as_str()), ("kind", kind)]);
        let mut sorted = seen.clone();
        sorted.sort_by(|a, b| b.cmp(a));
        assert_eq!((seen.len(), &seen), (5, &sorted), "{kind}: each once, newest id first");
    }
    // Every agent's: other tests have events there too.
    let ours: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT id FROM activity_feed WHERE project_id = ?1 ORDER BY id DESC").expect("events");
        let ids = st.query_map([&ws], |r| r.get::<_, i64>(0)).expect("events").map(|id| format!("e:{:020}", id.expect("an id"))).collect();
        ids
    };
    let mut events = page_all(vec![("all", "1"), ("kind", "event")]);
    events.retain(|e| ours.contains(e));
    assert_eq!((events.len(), &events), (5, &ours), "every agent's events, each once, newest first");
}

/// A card whose change is far down the list still shows under `kind=card`,
/// with its change.
#[test]
fn a_card_under_many_newer_changes_still_shows() {
    let (ws, h) = workspace("aa-deep-card");
    let (_cards, card) = (Cards(ws.clone()), card_id('d', &ws));
    let t = chrono::Utc::now().timestamp() - 7200;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO permission_requests (id, workspace_id, session_id, action, params_hash, text_hash, why, state, floor, created_at, expires_at) VALUES (?3, ?1, 's', 'x.y', 'h', 'h', 'w', 'pending', 'admin', ?2, ?2)",
            params![ws, t, card],
        )
        .expect("the card");
        let mut rows = vec![Row { at: t * 1000 + 250, workspace_id: ws.clone(), what: "permission request".into(), reference: card, rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() }];
        rows.extend((0..2_100).map(|k| Row { at: (t + 10) * 1000 + k, workspace_id: ws.clone(), what: "workspace set".into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() }));
        store::insert(&conn, &rows).expect("changes");
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "card")]);
    let items = v["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!((&items[0]["kind"], &items[0]["state"], &items[0]["rights"]), (&json!("card"), &json!("pending"), &json!("own")), "with its change: {v}");
}

/// A feed event written by a change is left out however far down that change
/// is; one no change writes stays.
#[test]
fn a_feed_event_finds_its_change_anywhere() {
    let (ws, h) = workspace("aa-near");
    let t = chrono::Utc::now().timestamp() - 20_000;
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let row = |at: i64, what: &str| Row { at, workspace_id: ws.clone(), what: what.into(), rights: RIGHTS_OWN.into(), proof: "passport".into(), ..Row::default() };
        let mut rows = vec![row(t * 1000 + 250, "done"), row((t + 10_000) * 1000 + 250, "done")];
        rows.extend((0..5_100).map(|k| row((t + 100) * 1000 + k * 1000, "workspace set")));
        store::insert(&conn, &rows).expect("changes");
        for (kind, at) in [("task.done", t), ("task.done", t + 10_000), ("workspace.created", t + 50)] {
            conn.execute("INSERT INTO activity_feed (project_id, actor, event_type, summary, created_at) VALUES (?1, 'a', ?2, '', ?3)", params![ws, kind, at]).expect("an event");
        }
    }
    let (_, v) = call(&Who::Owner, &[("agent", &h), ("kind", "event")]);
    assert_eq!(whats(&v), ["workspace.created"], "{v}");
}
