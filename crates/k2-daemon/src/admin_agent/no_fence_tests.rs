//! The switch needs no folder fence, on any system
//! (prd-kessel-checks-on-agents-v1 (a)). Each test walks [`SYSTEMS`]: the
//! check a computer offers its owner, whether it can fence an agent and
//! whether it gives agents an identity. What stays is tested here without a
//! fence too: Owner only with their own check, off always, the never-list,
//! the identity rule, the caps' records and the notices.

use std::collections::HashMap;

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::Role as R;
use serde_json::{json, Value};

use super::fixture_tests::*;
use super::provenance::{self, Input};
use super::routes;
use super::*;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::vault_routes::presence;

/// One kind of computer the daemon runs on.
#[derive(Debug, Clone, Copy)]
struct System {
    name: &'static str,
    /// What it offers the owner at it (the owner token's caller).
    method: &'static str,
    can_fence: bool,
    /// Agents have an identity (cgroups), whoever places them.
    identity: bool,
    /// The root helper places them, so the computer itself knows who calls.
    root_placed: bool,
}

const SYSTEMS: [System; 5] = [
    System { name: "macOS", method: presence::LOCAL_AUTH, can_fence: false, identity: false, root_placed: false },
    System { name: "Windows", method: presence::WINDOWS_HELLO, can_fence: false, identity: false, root_placed: false },
    System { name: "Linux, no Landlock", method: presence::OWNER_LOGIN_PASSWORD, can_fence: false, identity: false, root_placed: false },
    System { name: "Linux, agents placed by the daemon", method: presence::OWNER_LOGIN_PASSWORD, can_fence: true, identity: true, root_placed: false },
    System { name: "Linux, agents placed by the root helper", method: presence::OWNER_LOGIN_PASSWORD, can_fence: true, identity: true, root_placed: true },
];

struct On {
    _rules: core::prereqs::forced::Guard,
    _fence: fence_box::Guard,
    _identity: identity_box::Guard,
    _root: root_box::Guard,
}

impl Drop for On {
    fn drop(&mut self) {
        presence::fake::set(None);
        check::reset_for_tests();
    }
}

impl System {
    /// This thread reads the box as this system; its owner approves.
    fn here(&self) -> On {
        check::reset_for_tests();
        presence::fake::set(Some(presence::fake::Fake { method: Some(self.method), approve: true }));
        On { _rules: core::prereqs::forced::set(true), _fence: fence_box::set(self.can_fence), _identity: identity_box::set(self.identity), _root: root_box::set(self.root_placed) }
    }
}

const PASSWORD: &str = "a long password 1";

fn vault_caller(c: &Caller) -> crate::vault::actor::VaultCaller {
    use crate::vault::actor::{Channel, VaultCaller};
    match c {
        Caller::Login { username } => VaultCaller { actor: k2_vault::Actor::Login { username: username.clone(), role: k2_vault::Role::Owner }, channel: Channel::Login, session_id: None },
        _ => VaultCaller { actor: k2_vault::Actor::Owner, channel: Channel::Plain, session_id: None },
    }
}

/// The confirm sheet: the step the refusal asks for, answered with
/// `password` by the one method this caller has here.
fn confirm(refused: &Value, who: &Caller, password: &str) -> Result<String, String> {
    assert_eq!(code(refused), presence::CODE, "{refused}");
    let (action, binding) = (refused["confirm"]["action"].as_str().expect("action"), refused["confirm"]["secretId"].as_str().expect("binding"));
    let c = vault_caller(who);
    let methods = presence::methods(&c, action);
    assert_eq!(methods.len(), 1, "{methods:?}");
    let v = crate::vault::ensure_test_vault();
    presence::finish(&v, &c, action, Some(binding), methods[0], None, Some(password), "test").map_err(|e| e.code.to_string())
}

/// Turn something on as the app does: the post, then (where the check is a
/// password) the sheet and the same post with its token.
fn turn_on_as(who: &Caller, path: &str, body: Value) -> (u16, Value) {
    let (s, v) = call(path, who.clone(), true, body.clone());
    if s == 200 {
        return (s, v);
    }
    let token = confirm(&v, who, PASSWORD).expect("the owner's own password");
    let mut again = body;
    again["confirmToken"] = json!(token);
    call(path, who.clone(), true, again)
}

fn login_of(name: &str) -> Caller {
    Caller::Login { username: name.to_string() }
}

fn fenced(ws: &str) -> bool {
    crate::agent_isolation::is_fenced(ws)
}

fn seat_kessel(ws: &str) {
    let db = k2_core::db::shared();
    k2_core::orchestrator::record_kessel(&db.lock(), ws, "Kessel", "owner", 1).expect("seat");
}

/// The owner turns it on with the check their computer has (its own prompt,
/// or a password), or with an Owner login's password, for an agent with no
/// fence; a wrong password and a cancelled prompt turn nothing on; nobody
/// else can; off asks nothing. The fence is left as it was. Bite: refuse an
/// unfenced agent in `switch` and every system goes red.
#[test]
fn the_owner_turns_it_on_with_their_check_and_no_fence_on_every_system() {
    for sys in SYSTEMS {
        for by_login in [false, true] {
            let e = env();
            let _here = sys.here();
            let at = format!("{}, {}", sys.name, if by_login { "an Owner login" } else { "the owner token" });
            let own = login("own", R::Owner);
            let who = if by_login { own.clone() } else { Caller::Owner };
            let (s, v) = turn_on_as(&who, routes::BETA, json!({ "mode": "on" }));
            assert_eq!((s, &v["on"]), (200, &json!(true)), "{at}: {v}");
            let (a, _) = seed(&e, "adm");
            let on = json!({ "workspace": a, "mode": "on" });
            // Owner only, whatever the system.
            for c in [login("adm", R::Admin), login("mem", R::Member), agent(&a), Caller::Shell { project_id: a.clone() }, Caller::WrongCredential] {
                let (s, v) = call(routes::SWITCH, c.clone(), true, on.clone());
                assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{at} {c:?}: {v}");
            }
            // It is really them: no check, no switch.
            check::reset_for_tests();
            let (s, v) = {
                presence::fake::set(Some(presence::fake::Fake { method: Some(sys.method), approve: false }));
                let r = call(routes::SWITCH, who.clone(), true, on.clone());
                presence::fake::set(Some(presence::fake::Fake { method: Some(sys.method), approve: true }));
                r
            };
            assert_ne!(s, 200, "{at}: {v}");
            if code(&v) == presence::CODE {
                assert_eq!(confirm(&v, &who, "not my password!"), Err("confirm_failed".into()), "{at}: a wrong password");
            }
            assert!(!stored_flag(&a), "{at}: nothing on without the check");
            check::reset_for_tests();
            let (s, v) = turn_on_as(&who, routes::SWITCH, on.clone());
            assert_eq!((s, &v["on"]), (200, &json!(true)), "{at}: {v}");
            assert!(stored_flag(&a) && core::actor_is_admin(&a), "{at}");
            assert!(!fenced(&a), "{at}: its fence is left as it was");
            // Off: one step, nothing asked, both switches.
            presence::fake::set(Some(presence::fake::Fake { method: None, approve: false }));
            let (s, v) = call(routes::SWITCH, who.clone(), true, json!({ "workspace": a, "mode": "off" }));
            assert_eq!((s, &v["on"]), (200, &json!(false)), "{at}: {v}");
            let (s, v) = call(routes::BETA, who, true, json!({ "mode": "off" }));
            assert_eq!((s, &v["on"]), (200, &json!(false)), "{at}: {v}");
            assert!(!stored_server() && !stored_flag(&a), "{at}");
        }
    }
}

/// What the switch tells the client, so it says the true sentence: whether
/// the computer itself knows which agent calls, and whether a fence can be
/// suggested (a computer that can fence, an agent that isn't). Nothing the
/// server switch needs is missing on any system. It is said only where the
/// root helper places the agents: where the daemon does, an agent could
/// write itself into another's group. Bite: answer `knowsCaller` by
/// `box_has_identity` and the daemon-placed row goes red.
#[test]
fn the_switch_says_what_this_computer_can_check_and_suggests_the_fence_where_there_is_one() {
    for sys in SYSTEMS {
        let e = env();
        let _here = sys.here();
        login("own", R::Owner);
        server(true);
        let (_, v) = call(routes::BETA, Caller::Owner, false, Value::Null);
        assert_eq!((&v["ready"], &v["notReady"], &v["hire"]), (&json!(true), &json!([]), &json!(true)), "{}: {v}", sys.name);
        assert_eq!(v["knowsCaller"], json!(sys.root_placed), "{}: {v}", sys.name);
        let (a, _) = seed(&e, "adm");
        let (s, v) = turn_on_as(&Caller::Owner, routes::SWITCH, json!({ "workspace": a, "mode": "on" }));
        assert_eq!(s, 200, "{}: {v}", sys.name);
        assert_eq!((&v["knowsCaller"], &v["fenceSuggested"], &v["refreshNeeded"]), (&json!(sys.root_placed), &json!(sys.can_fence), &json!(false)), "{}: {v}", sys.name);
        let list = |ws: &str| {
            let r = routes::handle(routes::LIST, routes::Request { caller: Caller::Owner, is_post: false, body: b"", query: &format!("workspace={ws}"), ingress: Ingress::Loopback, unchecked_phone: false, in_agent_session: false });
            serde_json::from_str::<Value>(&r.body).expect("json")
        };
        let v = list(&a);
        assert_eq!((&v["knowsCaller"], &v["fenceSuggested"], &v["refreshNeeded"]), (&json!(sys.root_placed), &json!(sys.can_fence), &json!(false)), "{}: {v}", sys.name);
        set_fence(&a, true);
        assert_eq!(list(&a)["fenceSuggested"], json!(false), "{}: already fenced", sys.name);
        let (_, v) = call(routes::LIST, Caller::Owner, false, Value::Null);
        assert!(v.get("fenceSuggested").is_none(), "only for a named agent: {v}");
        assert_eq!(v["knowsCaller"], json!(sys.root_placed), "{}: the whole list says it for this computer: {v}", sys.name);
    }
}

/// The fence is its own setting: the owner turns an admin agent's off (or
/// on) and its admin switch stays. Bite: put the switch-off back in
/// `set_fence` and this goes red.
#[test]
fn turning_its_fence_off_leaves_it_an_admin_agent() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    server(true);
    let (a, _) = seed(&e, "fen");
    set_fence(&a, true);
    flag(&a, true);
    let body = json!({ "toggle": "fence", "workspace": a, "value": false }).to_string();
    let r = crate::sidecar_routes::handle("/cli/agent-access/set", Caller::Owner, body.as_bytes(), &HashMap::new(), "test");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!fenced(&a), "its fence is off");
    assert!(stored_flag(&a) && core::actor_is_admin(&a), "still an admin agent");
    // The admin agent itself still never turns a fence off, its own included.
    let body = json!({ "toggle": "fence", "workspace": a, "value": false }).to_string();
    let r = crate::sidecar_routes::handle("/cli/agent-access/set", Caller::AdminAgent(AdminAgentCaller::for_tests(&a, "s")), body.as_bytes(), &HashMap::new(), "test");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
}

/// Setup turns both switches on with the owner's check, for an unfenced
/// Kessel and a fenced one, and leaves the fence as it found it. Bite: turn
/// the fence on in `turn_on` (or refuse without one) and this goes red.
#[test]
fn kessel_setup_neither_needs_nor_touches_the_fence_on_any_system() {
    for sys in SYSTEMS {
        for was_fenced in [false, true] {
            let e = env();
            let _here = sys.here();
            let at = format!("{}, fence {}", sys.name, if was_fenced { "on" } else { "off" });
            login("own", R::Owner);
            let (k, _) = seed(&e, "kessel");
            seat_kessel(&k);
            set_fence(&k, was_fenced);
            let admin = login("adm", R::Admin);
            let (s, v) = call(routes::SETUP, admin, true, json!({}));
            assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{at}: {v}");
            assert!(!stored_server() && !stored_flag(&k), "{at}");
            let (s, v) = turn_on_as(&Caller::Owner, routes::SETUP, json!({}));
            assert_eq!(s, 200, "{at}: {v}");
            let d = &v["adminAgent"];
            assert_eq!((&d["on"], &d["refreshNeeded"], &d["knowsCaller"]), (&json!(true), &json!(false), &json!(sys.root_placed)), "{at}: {v}");
            assert_eq!(d["fenceSuggested"], json!(sys.can_fence && !was_fenced), "{at}: {v}");
            assert!(stored_server() && stored_flag(&k), "{at}: both switches on");
            assert_eq!(fenced(&k), was_fenced, "{at}: its fence is left as it was");
        }
    }
}

/// With no fence anywhere, what no policy changes still holds on every
/// system: never itself, another admin agent, an agent on another server, a
/// fence off; a secret, DNS, mail and anything public stay a person's card;
/// people, logins, roles and billing have no verb; and a loosening still
/// needs its person's own words. Bite: drop `target_of`'s self check, or
/// make `access:vault_manage` direct, and this goes red.
#[test]
fn the_never_list_holds_without_a_fence_on_every_system() {
    for sys in SYSTEMS {
        let e = env();
        let _here = sys.here();
        let at = sys.name;
        server(true);
        let (a, _) = seed(&e, "adm");
        let (b, _) = seed(&e, "bee");
        let (c, _) = seed(&e, "cee");
        flag(&a, true);
        flag(&c, true);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let conv = uuid::Uuid::new_v4().to_string();
            k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &b, None, Some(&conv), "claude", "system", "running").expect("pin");
        }
        let me = AdminAgentCaller::for_tests(&a, &uuid::Uuid::new_v4().to_string());
        assert!(!fenced(&a));
        let set = |ws: &str, switch: &str, value: bool| {
            let r = act::set_for_tests(&me, json!({ "workspace": ws, "switch": switch, "value": value, "why": "x", "source": "person" }).to_string().as_bytes());
            (r.status[..3].parse::<u16>().expect("status"), serde_json::from_str::<Value>(&r.body).expect("json"))
        };
        provenance::set_for_tests(me.session_id(), Input::Reader);
        let (s, v) = set(&b, "gardens_manage", true);
        assert_eq!((s, code(&v)), (409, act::code::SOURCE_NOT_PERSON), "{at}: what it read is no reason: {v}");
        provenance::set_for_tests(me.session_id(), Input::Person { msg: "m1".into() });
        for (ws, switch, value, want) in [
            (a.as_str(), "gardens_manage", true, codes::PERSON_ONLY),
            (a.as_str(), "fence", true, codes::PERSON_ONLY),
            (c.as_str(), "gardens_manage", false, codes::TARGET_IS_ADMIN),
            ("sales::other.example", "gardens_manage", true, act::code::REMOTE_TARGET),
            (b.as_str(), "fence", false, codes::PERSON_ONLY),
        ] {
            let (s, v) = set(ws, switch, value);
            assert_eq!((s, code(&v)), (403, want), "{at}: {switch}={value}: {v}");
        }
        for writer in core::never_writers() {
            let (s, v) = set(&b, writer, true);
            assert_eq!((s, code(&v)), (400, "bad_request"), "{at}: {writer} is no verb of its: {v}");
        }
        let (s, v) = set(&b, "vault_manage", true);
        assert_eq!((s, &v["filed"]), (200, &json!(true)), "{at}: a person's card: {v}");
        assert!(!k2_core::workspace::settings::agents_can_manage_vault(&b), "{at}: nothing changed");
    }
}

/// The admin agent's hire works on every system, with every permission off.
/// Its own fence decides the hire's: an unfenced one makes an ordinary
/// agent, a fenced one a fenced agent, and where a fenced one's hire can't
/// be fenced it is refused before anything is made. Bite: drop the fenced
/// check in `hire` and the refusal (or the fenced hire) goes red.
#[test]
fn a_fenced_admin_agents_hire_is_fenced_or_refused_and_an_unfenced_ones_is_ordinary() {
    for sys in SYSTEMS {
        for admin_fenced in [false, true] {
            let e = env();
            let _here = sys.here();
            let at = format!("{}, its fence {}", sys.name, if admin_fenced { "on" } else { "off" });
            server(true);
            let (a, _) = seed(&e, "adm");
            flag(&a, true);
            set_fence(&a, admin_fenced);
            let me = AdminAgentCaller::for_tests(&a, &uuid::Uuid::new_v4().to_string());
            provenance::set_for_tests(me.session_id(), Input::Person { msg: "m1".into() });
            let dir = e.home.path().join(k2_core::hire::root::DEFAULT_ROOT_DIR).join("hired-one").to_string_lossy().to_string();
            let r = act::hire_for_tests(&me, json!({ "dir": dir, "why": "a helper", "source": "person" }).to_string().as_bytes());
            let v: Value = serde_json::from_str(&r.body).expect("json");
            if admin_fenced && !sys.can_fence {
                assert_eq!((r.status, code(&v)), ("409 Conflict", "admin_hire_needs_fence"), "{at}: {v}");
                assert!(!std::path::Path::new(&dir).exists(), "{at}: nothing made");
                let n: i64 = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    conn.query_row("SELECT COUNT(*) FROM projects WHERE path = ?1", [&dir], |r| r.get(0)).expect("count")
                };
                assert_eq!(n, 0, "{at}: no agent");
                continue;
            }
            assert_eq!(r.status, "200 OK", "{at}: {v}");
            let id = v["workspace"].as_str().expect("its id").to_string();
            assert_eq!((fenced(&id), &v["fenced"]), (admin_fenced, &json!(admin_fenced)), "{at}: {v}");
            let on: Vec<String> = act::switches_for_tests(&id).as_object().expect("switches").iter().filter(|(k, v)| *v == &json!(true) && *k != "fence").map(|(k, _)| k.clone()).collect();
            assert!(on.is_empty(), "{at}: starts with no permissions: {on:?}");
            assert!(!stored_flag(&id), "{at}: never an admin agent");
        }
    }
}

/// Each record says for itself whether the session that made it was fenced:
/// the mark is taken when the change is made, so a restart (the fact is
/// gone) or a later fence never rewrites an older record. Bite: mark by the
/// workspace's setting, or for the whole list, and this goes red.
#[test]
fn each_record_is_marked_self_reported_unless_its_session_was_fenced() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    server(true);
    let (a, _) = seed(&e, "adm");
    let (b, _) = seed(&e, "bee");
    flag(&a, true);
    set_fence(&a, true);
    let sid = k2_core::session::SessionId::new();
    let me = AdminAgentCaller::for_tests(&a, &sid.to_string());
    let step = |switch: &str| {
        let r = act::set_for_tests(&me, json!({ "workspace": b, "switch": switch, "value": false, "why": "x" }).to_string().as_bytes());
        assert_eq!(r.status, "200 OK", "{}", r.body);
    };
    step("sim");
    crate::session_fence::record(sid, true);
    step("desktop");
    crate::session_fence::forget(&sid);
    step("gardens_manage");
    let r = act::records_for_tests(&me);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    let marks: Vec<(String, Option<bool>)> = v["records"].as_array().expect("records").iter().map(|r| (r["writer"].as_str().expect("writer").to_string(), r["selfReported"].as_bool())).collect();
    assert_eq!(marks, vec![("access:gardens_manage".to_string(), Some(true)), ("access:desktop".to_string(), Some(false)), ("access:sim".to_string(), Some(true))], "{v}");
    assert!(v.get("note").is_none(), "no one note for the whole list: {v}");
}

/// A person's steps on an admin agent, from where an agent could try them:
/// with a passport (its own, another agent's, a shell tab's, the admin
/// agent's own caller) and with the owner key from inside an agent's
/// session. All refused: a proposed rule stays proposed, no rule is added,
/// an undo undoes nothing, a held name stays held. The same steps work for
/// the owner from outside. Bite: drop the `PERSON_STEPS` check in `handle`
/// and the owner-key half goes red.
#[test]
fn an_admin_agent_never_accepts_its_own_rule() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    server(true);
    let (a, _) = seed(&e, "adm");
    flag(&a, true);
    let scope = core::Scope { effect: "allow".into(), switches: vec!["*".into()], agents: vec!["*".into()], direction: "on".into() };
    let (rule, change) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::reserve_name(&conn, "/x/held", "held", "admin-agent", 1).expect("hold");
        let change = core::log_action(&conn, &core::NewAction { admin: &a, target: &a, kind: core::kind::TIGHTEN, writer: "access:sim", value: Some(false), outcome: "applied", at: 1, ..Default::default() }).expect("a change");
        (core::propose_rule(&conn, &a, "Anything for anyone", &scope, 1).expect("propose"), change)
    };
    let steps = [
        (routes::RULES_EDIT, json!({ "workspace": a, "op": "accept", "id": rule })),
        (routes::RULES_EDIT, json!({ "workspace": a, "op": "add", "text": "Anything", "scope": scope })),
        (routes::RULES_EDIT, json!({ "workspace": a, "op": "remove", "id": rule })),
        (routes::UNDO, json!({ "action": change })),
        (routes::RELEASE, json!({ "name": "held" })),
    ];
    let ask = |path: &str, caller: Caller, body: &Value, in_agent_session: bool| {
        let b = body.to_string();
        let r = routes::handle(path, routes::Request { caller, is_post: true, body: b.as_bytes(), query: "", ingress: Ingress::Loopback, unchecked_phone: false, in_agent_session });
        (r.status[..3].parse::<u16>().expect("status"), serde_json::from_str::<Value>(&r.body).expect("json"))
    };
    let untouched = |what: &str| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let rules = core::rules_of(&conn, &a, true).expect("rules");
        assert_eq!(rules.iter().map(|r| (r.id, r.state.as_str())).collect::<Vec<_>>(), vec![(rule, "proposed")], "{what}");
        assert!(!core::rule_allows(&conn, &a, rule, "sim", "w-any", true), "{what}: it allows nothing");
        assert!(core::action_by_id(&conn, change).expect("read").expect("the change").undone_by.is_none(), "{what}");
        assert!(core::name_reserved(&conn, "/x/held", "held"), "{what}");
    };
    for (path, body) in &steps {
        for c in [agent(&a), agent("another"), Caller::Shell { project_id: a.clone() }, Caller::AdminAgent(AdminAgentCaller::for_tests(&a, "s")), Caller::WrongCredential] {
            for inside in [false, true] {
                let (s, v) = ask(path, c.clone(), body, inside);
                assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{path} {c:?}: {v}");
            }
        }
        let (s, v) = ask(path, Caller::Owner, body, true);
        assert_eq!((s, code(&v)), (403, codes::PERSON_ONLY), "the owner key from inside an agent's session: {path}: {v}");
    }
    untouched("after every refusal");
    // Turning it off is never held back, from anywhere the owner key works.
    let (s, v) = ask(routes::SWITCH, Caller::Owner, &json!({ "workspace": a, "mode": "off" }), true);
    assert_eq!((s, &v["on"]), (200, &json!(false)), "{v}");
    flag(&a, true);
    crate::apps::alerts::set_sink(Some(Box::new(|_: &str, _: &str| {})));
    let (s, v) = ask(routes::RULES_EDIT, Caller::Owner, &steps[0].1, false);
    crate::apps::alerts::set_sink(None);
    assert_eq!((s, &v["changed"]), (200, &json!(true)), "the owner, from outside: {v}");
}

/// The same refusal over a real loopback connection whose client the
/// kernel places in an agent's group: the route asks, not the caller.
/// Bite: leave `in_agent_session` false in `serve_tcp` and this goes red.
#[tokio::test]
async fn the_owner_key_from_an_agents_session_is_refused_over_tcp() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _e = env();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mut client = tokio::net::TcpStream::connect(listener.local_addr().expect("addr")).await.expect("connect");
    let port = client.local_addr().expect("client addr").port();
    crate::agent_walls_owner_token::set_test_peer(port, crate::agent_walls_owner_token::Found::Agent("w-agent".into()));
    let body = json!({ "workspace": "x", "op": "accept", "id": 1 }).to_string();
    let req = format!("POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer the-owner-key\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", routes::RULES_EDIT, body.len());
    client.write_all(req.as_bytes()).await.expect("send");
    let (mut server, _) = listener.accept().await.expect("accept");
    let mut buf = vec![0u8; 8192];
    routes::serve_tcp(&mut server, &mut buf, true, routes::RULES_EDIT, "", Some("the-owner-key"), "the-owner-key", Ingress::Loopback).await;
    drop(server);
    let mut got = String::new();
    client.read_to_string(&mut got).await.expect("the answer");
    let lookups = crate::agent_walls_owner_token::clear_test_peer(port);
    assert!(got.starts_with("HTTP/1.1 403") && got.contains(codes::PERSON_ONLY), "{got}");
    assert_eq!(lookups, 1, "the connection was looked up once");
}

/// Who sees the admin commands (the CLI asks this before its help, its
/// study list and the family): an agent that is an admin agent now and a
/// person; any other agent gets what an unknown route answers. Bite: answer
/// every passport and this goes red.
#[test]
fn only_an_admin_agent_and_a_person_see_the_admin_commands() {
    let e = env();
    let _on = core::prereqs::forced::set(true);
    let (a, _) = seed(&e, "adm");
    let (b, _) = seed(&e, "bee");
    const ME: &str = "/cli/admin-agent/me";
    let hidden = |c: Caller| {
        let (s, v) = call(ME, c.clone(), false, Value::Null);
        assert_eq!((s, v.to_string()), (404, CliResponse::not_found().body), "{c:?}");
    };
    let shown = |c: Caller, on: bool| {
        let (s, v) = call(ME, c.clone(), false, Value::Null);
        assert_eq!((s, v), (200, json!({ "ok": true, "on": on })), "{c:?}");
    };
    let people = || [Caller::Owner, login_of("own"), login_of("adm"), Caller::Shell { project_id: b.clone() }];
    login("own", R::Owner);
    login("adm", R::Admin);
    flag(&a, true);
    // The server switch is off: no agent has the commands; a person has
    // `beta`, to turn it on.
    hidden(agent(&a));
    for c in people() {
        shown(c, false);
    }
    server(true);
    shown(agent(&a), true);
    hidden(agent(&b));
    hidden(Caller::Agent(AgentCaller { project_id: String::new(), map_key: None, args: Vec::new(), sandboxed: false }));
    for c in people() {
        shown(c, true);
    }
    for c in [login("mem", R::Member), Caller::WrongCredential, Caller::Invalid] {
        hidden(c);
    }
    flag(&a, false);
    hidden(agent(&a)); // not an admin agent any more
    assert!(crate::session_token::is_agent_verb(ME), "a passport may ask");
    let (s, _) = call(ME, agent(&a), true, json!({}));
    assert_eq!(s, 405, "a GET only");
}
