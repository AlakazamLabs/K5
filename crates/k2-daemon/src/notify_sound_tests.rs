//! `/cli/notify/prefs`' sound half through `notify_routes::handle`.

use crate::notify_routes::{handle, Actor, ADMIN_PATH, ADMIN_SET_PATH, OWNER_ACCOUNTS_PATH, PREFS_PATH};
use crate::session_events::SessionEvent;
use k2_core::connect_users::{self, Role};
use k2_core::test_env::TempHome;
use serde_json::{json, Value};

struct Fixture {
    home: TempHome,
    _db: k2_core::db::TestDbGuard,
    a: String,
    b: String,
}

fn fixture() -> Fixture {
    let home = TempHome::new();
    let db = k2_core::db::scoped_for_test();
    let ids = [uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string()];
    {
        let h = db.handle();
        let conn = h.lock();
        for id in &ids {
            let dir = home.path().join(id);
            std::fs::create_dir_all(&dir).expect("workspace dir");
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![id, dir.to_string_lossy()])
                .expect("seed project");
        }
    }
    let [a, b] = ids;
    Fixture { home, _db: db, a, b }
}

fn add(name: &str, role: Role) -> Actor {
    connect_users::add_user(name, "password123").expect("add_user");
    if role != Role::Member {
        connect_users::set_role(name, role).expect("set_role");
    }
    Actor::login(name)
}

fn ok(r: crate::cli_response::CliResponse) -> Value {
    assert_eq!(r.status, "200 OK", "{}", r.body);
    serde_json::from_str(&r.body).expect("json")
}

fn get(actor: &Actor) -> Value {
    ok(handle(false, PREFS_PATH, b"", actor))
}

fn post(body: Value, actor: &Actor) -> Value {
    ok(handle(true, PREFS_PATH, body.to_string().as_bytes(), actor))
}

/// `(sound, soundSource)` of one agent's row.
fn sound(v: &Value, id: &str) -> (bool, String) {
    let row = v["workspaces"].as_array().expect("workspaces").iter().find(|w| w["projectId"] == id).expect("row");
    (row["sound"].as_bool().expect("sound"), row["soundSource"].as_str().expect("soundSource").to_string())
}

fn is(on: bool, source: &str) -> (bool, String) {
    (on, source.to_string())
}

#[test]
fn nothing_chosen_shows_the_shared_default_and_no_choices() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    let v = get(&mo);
    assert_eq!(
        v["sound"],
        json!({ "all": null, "when": null, "tone": null, "volume": null,
                "default": { "on": true, "when": "done", "tone": "chime", "volume": 50 } })
    );
    assert_eq!(sound(&v, &f.a), is(true, "default"));
    k2_core::app_settings::update(json!({ "completionSoundEnabled": false, "completionSound": "soft" })).expect("shared off");
    let v = get(&mo);
    assert_eq!(sound(&v, &f.a), is(false, "default"));
    assert_eq!((&v["sound"]["default"]["on"], &v["sound"]["default"]["tone"]), (&json!(false), &json!("soft")));
}

#[test]
fn a_choice_is_the_callers_alone_and_leaves_their_pushes() {
    let f = fixture();
    let (mo, gina) = (add("mo", Role::Member), add("gina", Role::Admin));
    let mut rx = crate::session_events::subscribe();
    let v = post(json!({ "principal": "gina", "workspace": { "projectId": f.a, "sound": false } }), &mo);
    assert_eq!(sound(&v, &f.a), is(false, "user"));
    assert_eq!(sound(&v, &f.b), is(true, "default"));
    let row = v["workspaces"].as_array().expect("rows").iter().find(|w| w["projectId"] == f.a.as_str()).expect("a");
    assert_eq!((&row["threadPush"], &row["source"]), (&json!(true), &json!("fallback")), "the phone push wasn't touched");
    assert_eq!(sound(&get(&gina), &f.a), is(true, "default"), "identity is the token's, never the body's");
    let mut changed = 0;
    while let Ok(ev) = rx.try_recv() {
        changed += usize::from(matches!(ev, SessionEvent::NotifyPrefsChanged {}));
    }
    assert_eq!(changed, 1, "every signed-in computer refetches once");
    // Both switches in one write, and back.
    let v = post(json!({ "workspace": { "projectId": f.a, "sound": null, "threadPush": false } }), &mo);
    assert_eq!(sound(&v, &f.a), is(true, "default"));
}

#[test]
fn none_for_all_holds_for_new_agents_and_an_exception_can_come_with_it() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    post(json!({ "workspace": { "projectId": f.b, "sound": true } }), &mo);
    let v = post(json!({ "sound": { "all": false, "when": "needs_you" }, "workspace": { "projectId": f.a, "sound": true } }), &mo);
    assert_eq!((sound(&v, &f.a), sound(&v, &f.b)), (is(true, "user"), is(false, "all")));
    assert_eq!((&v["sound"]["all"], &v["sound"]["when"]), (&json!(false), &json!("needs_you")));
    let v = post(json!({ "sound": { "all": null, "when": null } }), &mo);
    assert_eq!((sound(&v, &f.a), sound(&v, &f.b)), (is(true, "default"), is(true, "default")));
}

/// The owner at the computer (no login) has one record; a login they linked
/// as theirs shares it, so the choice follows them to another computer.
#[test]
fn the_owner_without_a_login_shares_one_record_with_their_linked_login() {
    let f = fixture();
    let rosita = add("rosita", Role::Owner);
    let owner = Actor::owner_token();
    post(json!({ "workspace": { "projectId": f.a, "sound": false } }), &owner);
    assert_eq!(sound(&get(&rosita), &f.a), is(true, "default"), "not linked: her own person");
    ok(handle(true, OWNER_ACCOUNTS_PATH, json!({ "accounts": ["rosita"] }).to_string().as_bytes(), &owner));
    assert_eq!(sound(&get(&rosita), &f.a), is(false, "user"));
}

#[test]
fn bad_bodies_write_nothing() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    for body in [
        json!({ "workspace": { "projectId": f.a, "sound": "off" } }),
        json!({ "workspace": { "projectId": f.a } }),
        json!({ "workspace": { "projectId": "nope", "sound": false }, "sound": { "all": false } }),
        json!({ "workspace": { "projectId": f.a, "sound": false }, "sound": { "tone": "gong" } }),
        json!({ "sound": {} }),
    ] {
        let r = handle(true, PREFS_PATH, body.to_string().as_bytes(), &mo);
        assert_eq!(r.status, "400 Bad Request", "{body}: {}", r.body);
    }
    let v = get(&mo);
    assert_eq!(sound(&v, &f.a), is(true, "default"));
    assert_eq!(v["sound"]["all"], Value::Null);
}

#[test]
fn the_admin_page_shows_the_default_and_nobodys_choices() {
    let f = fixture();
    let (mo, gina) = (add("mo", Role::Member), add("gina", Role::Admin));
    post(json!({ "workspace": { "projectId": f.a, "sound": false } }), &mo);
    let v = ok(handle(false, ADMIN_PATH, b"", &gina));
    let d = v["defaults"].as_array().expect("defaults").iter().find(|d| d["projectId"] == f.a.as_str()).expect("a");
    assert_eq!((&d["sound"], &v["soundDefault"]["on"]), (&json!(true), &json!(true)));
    assert!(!v["people"].to_string().contains("sound"), "a person's sounds are their own: {}", v["people"]);
    // Neither an Admin nor the owner sets someone else's.
    for (body, actor) in [
        (json!({ "principal": "mo", "workspace": { "projectId": f.a, "sound": true } }), Actor::owner_token()),
        (json!({ "principal": "mo", "sound": { "all": true } }), Actor::owner_token()),
        (json!({ "default": { "projectId": f.a, "sound": false } }), gina),
    ] {
        let r = handle(true, ADMIN_SET_PATH, body.to_string().as_bytes(), &actor);
        assert_eq!(r.status, "400 Bad Request", "{body}: {}", r.body);
    }
    assert_eq!(sound(&get(&mo), &f.a), is(false, "user"));
}

/// The Admin floor on the shared switch is for logins. The workspace's own
/// agent keeps setting it through its own door, for its own workspace only.
#[test]
fn the_workspaces_own_agent_still_sets_the_shared_switch() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    let me = crate::session_token::HookPrincipal { workspace_uuid: f.a.clone(), agent_address: "a".into() };
    let set = |id: &str| {
        let body = json!({ "project": f.home.path().join(id).to_string_lossy(), "fields": { "completion_sound_enabled": "0" } });
        crate::own_workspace_routes::serve("/cli/workspace/set", true, &Default::default(), body.to_string().as_bytes(), &me)
    };
    let r = set(&f.b);
    assert_ne!(r.status, "200 OK", "another workspace's: {}", r.body);
    let r = set(&f.a);
    assert_eq!(r.status, "200 OK", "its own: {}", r.body);
    let v = get(&mo);
    assert_eq!((sound(&v, &f.a), sound(&v, &f.b)), (is(false, "default"), is(true, "default")));
}

/// One request is all or nothing: the last write failing undoes the first.
#[test]
fn a_write_that_fails_halfway_leaves_nothing_behind() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    k2_core::db::shared()
        .lock()
        .execute_batch("CREATE TRIGGER stop BEFORE INSERT ON notify_sound_prefs BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
        .expect("trigger");
    let body = json!({ "server": { "enabled": false }, "sound": { "all": false }, "workspace": { "projectId": f.a, "threadPush": false, "sound": true } });
    let r = handle(true, PREFS_PATH, body.to_string().as_bytes(), &mo);
    assert_eq!(r.status, "500 Internal Server Error", "{}", r.body);
    let v = get(&mo);
    assert_eq!((&v["server"]["enabled"], &v["sound"]["all"]), (&json!(true), &Value::Null));
    assert_eq!(sound(&v, &f.a), is(true, "default"));
    assert!(v["workspaces"].as_array().expect("rows").iter().all(|w| w["threadPush"] == true));
}

/// Before 0365 the phone pushes still answer; only a sound choice waits.
#[test]
fn without_the_tables_the_phone_pushes_still_work() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    k2_core::db::shared()
        .lock()
        .execute_batch("DROP TABLE notify_sound_prefs; DROP TABLE notify_sound_server_prefs;")
        .expect("before 0365");
    post(json!({ "workspace": { "projectId": f.a, "threadPush": false } }), &mo);
    assert_eq!(sound(&get(&mo), &f.a), is(true, "default"));
    let r = handle(true, PREFS_PATH, json!({ "sound": { "all": false } }).to_string().as_bytes(), &mo);
    assert_eq!(r.status, "503 Service Unavailable", "{}", r.body);
}

/// Older apps may send the bell as `0`/`1` integers, `"0"`/`"1"` strings, or bools.
#[test]
fn older_apps_bell_accepts_integers_strings_and_bools() {
    let f = fixture();
    let mo = add("mo", Role::Member);
    let send = |val: Value| {
        let body = json!({ "project": f.a, "fields": { "completion_sound_enabled": val } });
        super::older_apps_bell("mo", body.to_string().as_bytes()).expect("bell write")
    };
    for (val, expected) in [
        (json!(0), false),
        (json!(1), true),
        (json!("0"), false),
        (json!("1"), true),
        (json!(false), false),
        (json!(true), true),
    ] {
        let r = send(val.clone());
        assert_eq!(r.status, "200 OK", "{val}: {}", r.body);
        assert_eq!(sound(&get(&mo), &f.a), is(expected, "user"), "{val}");
    }
    for bad in [json!(2), json!(-1), json!(1.0), json!("yes"), json!(null)] {
        let r = send(bad.clone());
        assert_eq!(r.status, "400 Bad Request", "{bad}: {}", r.body);
    }
}
