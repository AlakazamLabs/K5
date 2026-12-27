//! The second switch, "Answer other agents' questions for me": off until
//! the Owner turns it on, only on an agent that is an admin agent, and gone
//! with the first switch.

use serde_json::{json, Value};

use k2_core::admin_agent::{self as core, codes};
use k2_core::connect_users::Role as R;

use super::fixture_tests::*;
use super::routes;
use super::*;
use crate::sidecar_routes::Caller;
use crate::vault_routes::presence;

fn answers(ws: &str) -> bool {
    core::answers_questions(ws)
}

fn turn(who: Caller, ws: &str, mode: &str) -> (u16, Value) {
    call(routes::QUESTIONS, who, true, json!({ "workspace": ws, "mode": mode }))
}

/// What the list says of `ws`.
fn listed(ws: &str) -> bool {
    let (s, v) = call(routes::LIST, Caller::Owner, false, Value::Null);
    assert_eq!(s, 200, "{v}");
    let c = v["choices"].as_array().expect("choices").iter().find(|c| c["workspace"] == ws).unwrap_or_else(|| panic!("{ws} is listed: {v}"));
    c["answersQuestions"].as_bool().expect("the list says it for every agent")
}

/// However an agent becomes an admin agent, it starts without it. Bite:
/// default the column to 1 and both go red.
#[test]
fn it_is_off_until_the_owner_turns_it_on_also_after_setup() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    check::reset_for_tests();
    let _check = Check::offers(true);
    let (own, _) = seed(&e, "own");
    {
        let db = k2_core::db::shared();
        k2_core::orchestrator::record_kessel(&db.lock(), &own, "Kessel", "owner", 1).expect("seat");
    }
    let (s, v) = call(routes::SETUP, Caller::Owner, true, json!({}));
    assert_eq!((s, &v["adminAgent"]["answersQuestions"]), (200, &json!(false)), "{v}");
    assert!(core::actor_is_admin(&own) && !answers(&own) && !listed(&own), "set up, and off");
    check::reset_for_tests();
    let (other, _) = seed(&e, "other");
    let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": other, "mode": "on" }));
    assert_eq!((s, &v["answersQuestions"]), (200, &json!(false)), "{v}");
    assert!(!answers(&other));

    check::reset_for_tests();
    let (s, v) = turn(Caller::Owner, &own, "on");
    assert_eq!((s, &v["on"], &v["changed"]), (200, &json!(true), &json!(true)), "{v}");
    assert!(answers(&own) && listed(&own), "on for the one named");
    assert!(!answers(&other) && !listed(&other), "and no other");
    let (s, v) = turn(Caller::Owner, &own, "on");
    assert_eq!((s, &v["changed"]), (200, &json!(false)), "already on asks nothing: {v}");
}

/// The Owner, with the same check as the first switch, whose words say what
/// is being turned on; off asks nothing. A token for the first switch
/// doesn't turn on the second. Bite: drop the check and the refusals pass.
#[test]
fn only_the_owner_with_the_check_turns_it_on_and_off_asks_nothing() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    let (a, _) = seed(&e, "adm");
    server(true);
    flag(&a, true);
    check::reset_for_tests();
    {
        let _yes = Check::offers(true);
        for c in [login("adm", R::Admin), login("mem", R::Member), agent(&a), Caller::Shell { project_id: a.clone() }, Caller::WrongCredential] {
            for mode in ["on", "off"] {
                let (s, v) = turn(c.clone(), &a, mode);
                assert_eq!((s, code(&v)), (403, codes::OWNER_ONLY), "{c:?} {mode}: {v}");
            }
        }
    }
    {
        let _no = Check::offers(false);
        let (s, v) = turn(Caller::Owner, &a, "on");
        assert_ne!(s, 200, "{v}");
        assert!(!answers(&a), "no check, no switch");
    }
    check::reset_for_tests();
    {
        let _yes = Check::offers(true);
        let (s, v) = turn(Caller::Owner, &a, "on");
        assert_eq!(s, 200, "{v}");
        let said = presence::fake::last_prompt().expect("it asked");
        assert!(said.contains("answer your other agents' questions"), "it says what: {said}");
    }
    let (s, v) = turn(Caller::Owner, &a, "off");
    assert_eq!((s, &v["on"], &v["changed"]), (200, &json!(false), &json!(true)), "no check is offered here: {v}");
    assert!(!answers(&a));
    assert_ne!(check::questions_binding(&a), check::agent_binding(&a, true, &[]), "one switch's token never turns on the other");
    assert_eq!(check::check_agent_binding(&check::questions_binding(&a)).expect("a form the confirm sheet takes"), check::questions_binding(&a));
}

/// It goes off with the first switch, whichever way that goes off, and
/// doesn't come back with it. Bite: leave it in `set_server`'s off and the
/// second row goes red.
#[test]
fn it_goes_off_with_the_first_switch_and_stays_off() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    let _check = Check::offers(true);
    let (a, _) = seed(&e, "adm");
    let both_on = || {
        check::reset_for_tests();
        server(true);
        flag(&a, true);
        let (s, v) = turn(Caller::Owner, &a, "on");
        assert_eq!(s, 200, "{v}");
        assert!(answers(&a));
        check::reset_for_tests();
    };
    for (path, body) in [(routes::SWITCH, json!({ "workspace": a, "mode": "off" })), (routes::BETA, json!({ "mode": "off" }))] {
        both_on();
        let (s, v) = call(path, Caller::Owner, true, body);
        assert_eq!(s, 200, "{v}");
        assert!(!answers(&a) && !listed(&a), "{path}");
        server(true);
        let (s, v) = call(routes::SWITCH, Caller::Owner, true, json!({ "workspace": a, "mode": "on" }));
        assert_eq!(s, 200, "{v}");
        assert!(core::actor_is_admin(&a) && !answers(&a), "{path}: the first switch alone came back");
    }
    // The burst stop writes the server switch off too.
    both_on();
    server(false);
    server(true);
    assert!(core::actor_is_admin(&a) && !answers(&a), "after a burst");
}

#[test]
fn it_needs_the_first_switch_and_a_known_agent() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    let _check = Check::offers(true);
    check::reset_for_tests();
    let (a, _) = seed(&e, "adm");
    let (s, v) = turn(Caller::Owner, &a, "on");
    assert_eq!((s, code(&v)), (409, codes::OFF), "the server switch is off: {v}");
    server(true);
    let (s, v) = turn(Caller::Owner, &a, "on");
    assert_eq!((s, code(&v)), (409, codes::NEEDS_SWITCH), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("Admin Agent first"), "{v}");
    assert_eq!(presence::fake::last_prompt(), None, "refused before the check");
    let (s, v) = turn(Caller::Owner, "nobody-here", "on");
    assert_eq!((s, code(&v)), (404, "workspace_not_found"), "{v}");
    let (s, v) = turn(Caller::Owner, &a, "maybe");
    assert_eq!((s, code(&v)), (400, "bad_request"), "{v}");
    let (s, _) = call(routes::QUESTIONS, Caller::Owner, false, Value::Null);
    assert_eq!(s, 405);
}

/// A build that can't answer questions yet has no such switch: turning it
/// on is refused before anything else is said or asked, nothing lists it,
/// and one stored on from another build reads off. Off still works. Bite:
/// drop the `questions::ready()` checks in `routes`, `check` or
/// `boot_status`.
#[test]
fn a_build_that_cant_answer_yet_offers_nothing() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _not = core::questions::forced::set(false);
    let _check = Check::offers(true);
    check::reset_for_tests();
    let (a, _) = seed(&e, "adm");
    server(true);
    flag(&a, true);
    let (s, v) = turn(Caller::Owner, &a, "on");
    assert_eq!((s, code(&v), &v["error"]["hint"]), (409, codes::NOT_AVAILABLE, &json!("Not available on this server yet.")), "{v}");
    assert_eq!(presence::fake::last_prompt(), None, "no check is asked");
    assert_eq!(check::check_agent_binding(&check::questions_binding(&a)).expect_err("nor by the confirm sheet").code, codes::NOT_AVAILABLE);
    let (s, v) = call(routes::LIST, Caller::Owner, false, Value::Null);
    assert_eq!(s, 200, "{v}");
    assert!(!v.to_string().contains("answersQuestions"), "{v}");
    let (_, v) = call(act::ME, Caller::Owner, false, Value::Null);
    assert_eq!(v, json!({ "ok": true, "on": true }));
    let key = crate::boot_status::ADMIN_AGENT_QUESTIONS_FEATURE;
    assert!(!crate::boot_status::features().contains(&key));

    let stored = || {
        let db = k2_core::db::shared();
        let n: i64 = db.lock().query_row("SELECT answers_questions FROM admin_agents WHERE workspace_id = ?1", [&a], |r| r.get(0)).expect("row");
        n
    };
    {
        let db = k2_core::db::shared();
        core::set_answers_questions(&db.lock(), &a, true).expect("from another build");
    }
    assert!(stored() == 1 && !answers(&a), "stored, and off");
    let (s, v) = turn(Caller::Owner, &a, "off");
    assert_eq!((s, &v["on"]), (200, &json!(false)), "{v}");
    assert_eq!(stored(), 0);

    let _ready = core::questions::forced::set(true);
    assert!(crate::boot_status::features().contains(&key));
    let (_, v) = call(act::ME, Caller::Owner, false, Value::Null);
    assert_eq!((&v["questions"], v.get("answers")), (&json!(true), None), "a person has no such switch: {v}");
}

/// The CLI learns from `me` whether to print how to answer. Bite: say
/// `answers` for a caller that isn't the admin agent.
#[test]
fn an_admin_agent_hears_whether_it_answers() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let ready = core::questions::forced::set(true);
    let (a, _) = seed(&e, "adm");
    server(true);
    flag(&a, true);
    let me = || call(act::ME, agent(&a), false, Value::Null).1;
    assert_eq!((&me()["questions"], &me()["answers"]), (&json!(true), &json!(false)));
    {
        let db = k2_core::db::shared();
        core::set_answers_questions(&db.lock(), &a, true).expect("on");
    }
    assert_eq!(me()["answers"], true);
    drop(ready);
    let _not = core::questions::forced::set(false);
    assert_eq!((me().get("questions"), me().get("answers")), (None, None), "a build without it says nothing");
}

/// An Owner login's own password mints a token for this step on this agent
/// and nothing else. Bite: bind it as the first switch's `on`.
#[test]
fn the_check_is_bound_to_this_step_and_this_agent() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    check::reset_for_tests();
    let (_d, v) = test_vault();
    login("own", R::Owner);
    let me = crate::vault::actor::VaultCaller {
        actor: k2_vault::Actor::Login { username: "own".into(), role: k2_vault::Role::Owner },
        channel: crate::vault::actor::Channel::Login,
        session_id: None,
    };
    let (a, _) = seed(&e, "aa");
    let (b, _) = seed(&e, "bb");
    let mint = |binding: &str| {
        // More turn-on checks than a minute allows: each with a fresh limit.
        check::reset_for_tests();
        presence::finish(&v, &me, presence::ADMIN_AGENT, Some(binding), presence::CONNECT_PASSWORD, None, Some("a long password 1"), "test").expect("the owner's own password")
    };
    let take = |binding: &str, token: &str| presence::admin_agent_change_on(Some(v.as_ref()), &me, presence::ADMIN_AGENT, binding, Some(token), "test");
    let (first, second) = (check::agent_binding(&a, true, &[]), check::questions_binding(&a));
    assert_eq!(take(&second, &mint(&first)).expect_err("the first switch's token").code, presence::CODE);
    assert_eq!(take(&first, &mint(&second)).expect_err("nor the other way").code, presence::CODE);
    assert_eq!(take(&second, &mint(&check::questions_binding(&b))).expect_err("another agent's").code, presence::CODE);
    assert_eq!(take(&second, &mint(&check::agent_binding(&a, false, &[]))).expect_err("an off token").code, presence::CODE);
    take(&second, &mint(&second)).expect("its own");
}

/// Off is one step however often it is asked, with turn-ons used up. Bite:
/// send off through `on_check`.
#[test]
fn off_is_never_held_back() {
    let e = env();
    let _rules = core::prereqs::forced::set(true);
    let _ready = core::questions::forced::set(true);
    let _check = Check::offers(true);
    check::reset_for_tests();
    let (a, _) = seed(&e, "adm");
    server(true);
    flag(&a, true);
    for _ in 0..check::ON_LIMIT {
        assert_eq!(turn(Caller::Owner, &a, "on").0, 200);
        assert_eq!(turn(Caller::Owner, &a, "off").0, 200);
    }
    {
        let db = k2_core::db::shared();
        core::set_answers_questions(&db.lock(), &a, true).expect("on");
    }
    assert!(answers(&a));
    let (s, v) = turn(login("own", R::Owner), &a, "off");
    assert_eq!((s, &v["changed"]), (200, &json!(true)), "an Owner login too: {v}");
    assert!(!answers(&a));
    let (s, v) = turn(Caller::Owner, &a, "on");
    assert_eq!((s, code(&v)), (429, "rate_limited"), "on is: {v}");
    check::reset_for_tests();
}
