//! `agent.retire-and-keep` and `agent.unretire` end to end: the agent asks,
//! nobody below an Admin answers, the Allow retires the agent the card names
//! and nobody else, and a card for what is already done can't be asked.

use k2_core::connect_users::Role;
use serde_json::json;

use super::super::held::tests::{answer_as, ask_ok, ask_refused, below_floor, card_of, login, seed, view, Ws};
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

    assert!(ask_refused(&asker, RETIRE_ACTION, json!({ "agent": old.handle })).contains("was retired"));
    assert!(ask_refused(&asker, UNRETIRE_ACTION, json!({ "agent": sales.handle })).contains("not retired"));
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
