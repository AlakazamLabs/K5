//! Choosing an admin agent (the list's `choices`, and one step that turns on
//! the server switch with the agent the owner chose): the server's own agent
//! is the suggested one and the first; what the owner chose is the only agent
//! that comes on.

use serde_json::{json, Value};

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::Role as R;

use super::fixture_tests::*;
use super::routes;
use super::*;
use crate::sidecar_routes::Caller;

fn named(ws: &str, name: &str) {
    let db = k2_core::db::shared();
    db.lock().execute("UPDATE projects SET name = ?1 WHERE id = ?2", [name, ws]).expect("name");
}

fn seat_kessel(ws: &str) {
    let db = k2_core::db::shared();
    k2_core::orchestrator::record_kessel(&db.lock(), ws, "Kessel", "owner", 1).expect("seat");
}

/// `(name, suggested, on)` of each choice, in the answer's order.
fn choices(who: Caller) -> Vec<(String, bool, bool)> {
    let (s, v) = call(routes::LIST, who, false, Value::Null);
    assert_eq!(s, 200, "{v}");
    v["choices"]
        .as_array()
        .unwrap_or_else(|| panic!("the list names the choices: {v}"))
        .iter()
        .map(|c| {
            assert!(c["workspace"].as_str().is_some_and(|w| !w.is_empty()) && c["handle"].as_str().is_some_and(|h| !h.is_empty()), "{c}");
            (c["name"].as_str().expect("name").to_string(), c["suggested"].as_bool().expect("suggested"), c["on"].as_bool().expect("on"))
        })
        .collect()
}

/// The server's own agent is suggested and first, whatever its name; the
/// others follow by name. Reading the list (or the server switch alone)
/// turns nothing on. Bite: order by name alone and the first row goes red.
#[test]
fn the_server_s_own_agent_is_suggested_and_first_and_nothing_is_on_by_itself() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let _check = Check::offers(true);
    let (b, _) = seed(&e, "b");
    let (z, _) = seed(&e, "z");
    let (a, _) = seed(&e, "a");
    named(&b, "billing");
    named(&z, "Server helper");
    named(&a, "Accounts");
    // No agent of the server's own: nothing is suggested.
    let off = |n: &str, suggested: bool| (n.to_string(), suggested, false);
    assert_eq!(choices(Caller::Owner), [off("Accounts", false), off("billing", false), off("Server helper", false)]);
    seat_kessel(&z);
    let want = [off("Server helper", true), off("Accounts", false), off("billing", false)];
    assert_eq!(choices(Caller::Owner), want);
    assert_eq!(choices(login("adm", R::Admin)), want, "an Admin reads it");
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["suggested"]["workspace"], json!(z), "the server switch names who to turn on: {v}");
    assert_eq!(v["suggested"]["name"], "Server helper", "{v}");
    assert_eq!(choices(Caller::Owner), want, "the server switch alone turns no agent on");
    flag(&b, true);
    let on: Vec<bool> = choices(Caller::Owner).into_iter().map(|c| c.2).collect();
    assert_eq!(on, [false, false, true], "each says whether it is on");
    server(false);
    assert!(choices(Caller::Owner).iter().all(|c| !c.2), "the server switch off: none is");
}

/// `server: true` with one agent's switch turns on both, with the one check
/// for that agent; without it the server switch still has to be on. An agent
/// that was an admin agent before the server switch went off stays off.
/// Bite: leave the other rows in place and the last assertion goes red.
#[test]
fn one_step_turns_on_the_server_switch_and_only_the_agent_chosen() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let (chosen, _) = seed(&e, "chosen");
    let (before, _) = seed(&e, "before");
    flag(&before, true);
    let body = json!({ "workspace": chosen, "mode": "on", "server": true });
    for c in [login("adm", R::Admin), login("mem", R::Member), agent(&chosen), agent(&before)] {
        let (s, v) = call(routes::SWITCH, c.clone(), true, body.clone());
        assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{c:?}: {v}");
    }
    {
        let _no = Check::offers(false);
        let (s, v) = call(routes::SWITCH, Caller::Owner, true, body.clone());
        assert_ne!(s, 200, "no check, no switch: {v}");
        assert!(!stored_server() && !stored_flag(&chosen) && stored_flag(&before), "nothing moved");
    }
    check::reset_for_tests();
    let _yes = Check::offers(true);
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": chosen, "mode": "on" }));
    assert_eq!((s, code(&v)), (409, codes::OFF), "the server switch is its own step unless asked: {v}");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, body.clone());
    assert_eq!((s, &v["on"], &v["serverTurnedOn"]), (200, &json!(true), &json!(true)), "{v}");
    assert!(stored_server() && core::actor_is_admin(&chosen), "both on");
    assert!(!stored_flag(&before) && !core::actor_is_admin(&before), "an agent nobody chose stays off");
    // On already: another agent joins it, nothing else changes.
    check::reset_for_tests();
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": before, "mode": "on", "server": true }));
    assert_eq!((s, &v["serverTurnedOn"]), (200, &json!(false)), "{v}");
    assert!(core::actor_is_admin(&chosen) && core::actor_is_admin(&before));
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": chosen, "mode": "off", "server": true }));
    assert_eq!((s, code(&v)), (400, "bad_request"), "off leaves the server switch alone: {v}");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": chosen, "mode": "on", "server": "yes" }));
    assert_eq!((s, code(&v)), (400, "bad_request"), "{v}");
}

/// The setup step for the server's own agent brings back no other agent
/// either. Bite: write the server switch alone in `turn_on`.
#[test]
fn the_setup_step_turns_on_the_server_s_own_agent_alone() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let _check = Check::offers(true);
    let (k, _) = seed(&e, "own");
    let (before, _) = seed(&e, "before");
    seat_kessel(&k);
    flag(&before, true);
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!(s, 200, "{v}");
    assert!(core::actor_is_admin(&k) && !core::actor_is_admin(&before), "only the one it is for");
    // With the server switch on, another admin agent stays one.
    flag(&before, true);
    check::reset_for_tests();
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!(s, 200, "{v}");
    assert!(core::actor_is_admin(&k) && core::actor_is_admin(&before));
}

/// The server switch on its own (`beta on`, also after K2 turned it off for
/// too many changes) brings back no agent chosen earlier: each is off and
/// named in the answer, and choosing one again starts with its old rules
/// back at proposed. Turning on what is on already clears nothing. Bite:
/// write the switch alone in `server_on` and this goes red.
#[test]
fn the_server_switch_brings_back_no_agent_chosen_earlier() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    check::reset_for_tests();
    let _yes = Check::offers(true);
    let (a, _) = seed(&e, "earlier");
    let scope = core::Scope { effect: "allow".into(), switches: vec!["sim".into()], agents: vec!["*".into()], direction: "on".into() };
    let rule = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::set_server(&conn, true, "owner", 1).expect("server");
        core::set_agent(&conn, &a, true, "owner", 1, &["access:sim".to_string()]).expect("agent");
        core::add_rule(&conn, &a, "Simulator for anyone", &scope, "owner", 1).expect("rule")
    };
    let accepted = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::rule_accepted(&conn, &a, rule)
    };
    for by in ["owner", "k2:burst"] {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::set_server(&conn, false, by, 2).expect("off");
            core::set_agent(&conn, &a, true, "owner", 1, &["access:sim".to_string()]).expect("as it was");
        }
        check::reset_for_tests();
        let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
        assert_eq!((s, &v["on"], &v["cleared"]), (200, &json!(true), &json!([a])), "off by {by}: {v}");
        assert!(!stored_flag(&a) && !core::actor_is_admin(&a), "off by {by}");
    }
    let audit = std::fs::read_to_string(k2_core::auth_audit::path()).expect("the audit file");
    assert!(audit.contains(&format!("agent {a} off (on before the server switch went off)")), "{audit}");
    assert!(accepted(), "its rule is as it was until it is chosen");
    check::reset_for_tests();
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
    assert_eq!(s, 200, "{v}");
    assert!(core::actor_is_admin(&a) && !accepted(), "chosen again: the old rule waits for its person");
    let db = k2_core::db::shared();
    assert!(core::ticks_of(&db.lock(), &a).is_empty(), "and the old ticks are gone");
    let (s, v) = call(routes::BETA, Caller::Owner, true, json!({ "mode": "on" }));
    assert_eq!((s, &v["changed"]), (200, &json!(false)), "{v}");
    assert!(core::actor_is_admin(&a), "on already: nothing is cleared");
}
