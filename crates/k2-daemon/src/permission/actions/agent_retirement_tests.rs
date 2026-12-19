//! `agent.retire-and-keep` and `agent.unretire` end to end: the agent asks,
//! nobody below an Admin answers, the Allow retires the agent the card names
//! and nobody else, and a card for what is already done can't be asked.

use k2_core::connect_users::Role;
use serde_json::json;

use super::super::held::tests::{answer_as, app_request, app_status, apply_as, ask_ok, ask_refused, below_floor, card_of, card_status, id_of, login, quiet_apps, refused_code, row, seed, view, Ws};
use k2_core::app_grace::requests as app_reqs;
use k2_core::permission::request::RequestState;
use super::*;

fn retired(ws: &Ws) -> bool {
    k2_core::agent_retirement::is_retired(&ws.id)
}

/// Bite: apply it to the asker's own workspace (`ctx.workspace_id`).
#[test]
fn an_allowed_card_retires_the_agent_it_names_and_another_brings_it_back() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (asker, old, sales) = (seed("rasker"), seed("rold"), seed("rsales"));
    let admin = login("ada", Role::Admin);
    let member = login("mo", Role::Member);

    let asked = ask_ok(&asker, RETIRE_ACTION, json!({ "agent": old.handle, "note": "moved on", "successor": sales.handle }));
    let card = card_of(&asked);
    let shown = view(&asker, &card).to_string();
    for part in [old.handle.as_str(), sales.handle.as_str(), "moved on", "heartbeat", "reminders", "jobs", "open cards are closed", "permissions are turned off"] {
        assert!(shown.contains(part), "the card says {part}: {shown}");
    }
    below_floor(answer_as(&member, &asker, &card, json!({ "answer": "Allow" })), "admin");
    assert!(!retired(&old));
    let (s, v) = answer_as(&admin, &asker, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), v["action"]["result"]["outcome"].as_str()), ("200 OK", Some("approved")), "{v}");
    assert!(retired(&old) && !retired(&asker) && !retired(&sales), "only the one it names");

    // Already so: nothing to ask (P1-4: never "stale").
    for (action, agent) in [(RETIRE_ACTION, &old.handle), (UNRETIRE_ACTION, &sales.handle)] {
        let (status, v) = super::super::held::tests::ask(&asker, action, json!({ "agent": agent }));
        assert_eq!((status.as_str(), v["status"].as_str()), ("200 OK", Some("already_done")), "{action}: {v}");
    }
    let card = card_of(&ask_ok(&asker, UNRETIRE_ACTION, json!({ "agent": old.handle })));
    let shown = view(&asker, &card).to_string();
    assert!(shown.contains("stay off until a person turns each one on"), "{shown}");
    below_floor(answer_as(&member, &asker, &card, json!({ "answer": "Allow" })), "admin");
    let (s, v) = answer_as(&admin, &asker, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), v["action"]["result"]["outcome"].as_str()), ("200 OK", Some("approved")), "{v}");
    assert!(!retired(&old), "an Admin brings it back");
}

#[test]
fn a_note_with_a_secret_never_goes_on_a_card() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (asker, old) = (seed("rasker"), seed("rold"));
    let why = ask_refused(&asker, RETIRE_ACTION, json!({ "agent": old.handle, "note": "key ghp_abcdefghijklmnopqrstuvwxyz0123456789" }));
    assert!(why.contains("secret"), "{why}");
}

/// An Admin Agent never answers these cards: it acts by its own policy
/// step. Bite: forward `Answerer::AdminAgent` to the route.
#[test]
fn an_admin_agent_never_answers_a_retire_card() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (asker, old) = (seed("raa"), seed("rab"));
    let asked = ask_ok(&asker, RETIRE_ACTION, json!({ "agent": old.handle }));
    let admin = crate::admin_agent::AdminAgentCaller::for_tests(&asker.id, "s-admin");
    assert_eq!(refused_code(apply_as(&id_of(&asked), &Answerer::AdminAgent(admin), None)), "person_only");
    assert!(!retired(&old), "nothing retired");
}

/// Retiring closes the agent's open permission cards and denies what each
/// held (a held App request is denied, not left waiting), and tells the
/// retired agent nothing. Bite: close through `close_for_switch_off`.
#[test]
fn retiring_denies_what_its_cards_held_and_tells_it_nothing() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    quiet_apps();
    let ws = seed("rheld");
    let id = app_request(&ws, app_reqs::KIND_DB_RAW);
    let asked = ask_ok(&ws, "apps.approve", json!({ "request": id }));
    let card = card_of(&asked);
    let told = crate::permission::inject::sent_to(&ws.handle).len();
    let r = crate::agent_retirement_routes::handle_set(crate::sidecar_routes::Caller::Owner, true, json!({ "q": ws.handle }).to_string().as_bytes(), "test");
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    assert_eq!(row(&id).state, RequestState::Closed, "the card's request closed");
    assert_eq!(card_status(&ws, &card), "voided");
    assert_eq!(app_status(&id).status, app_reqs::STATUS_DENIED, "what it held is denied");
    assert_eq!(crate::permission::inject::sent_to(&ws.handle).len(), told, "nothing was sent to it");
}
