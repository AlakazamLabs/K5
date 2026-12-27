//! A permission card that is no longer waiting answers a dismiss with the
//! card as the asking person may see it: the same projection their Thread
//! list draws (`view::project`, `cards=2` for a person), and a hint whose
//! result line is that view's. An approver gets the full card; a Member
//! gets the Member's card.

use k2_core::connect_users::Role;
use k2_core::overlay;
use k2_core::permission::card::Viewer;
use serde_json::{json, Value};

use super::core_tests::{answer_as, ask_ok, card_of, close_as, doc, login, seed, Ws};
use super::view;

fn stored(ws: &Ws, card: &str) -> overlay::OverlayDoc {
    overlay::get_thread_doc(&ws.conv, card).expect("doc read").expect("card doc")
}

fn as_seen_by(ws: &Ws, card: &str, viewer: &Viewer) -> Value {
    serde_json::to_value(view::project(&stored(ws, card), viewer, k2_core::permission::CARDS_CONTRACT)).expect("doc json")
}

fn hint(r: &Value) -> String {
    r["error"]["hint"].as_str().unwrap_or_else(|| panic!("no hint in {r}")).to_string()
}

/// A single card the owner allowed: its stored result names the Settings
/// path, for approvers.
fn allowed_card(tag: &str) -> (Ws, String, String) {
    let ws = seed(tag);
    let card = card_of(&ask_ok(&ws, "test.switch", json!({})));
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }), &[]);
    assert_eq!(s, "200 OK", "{a}");
    let message = doc(&ws, &card)["choice"]["action"]["result"]["message"].as_str().expect("a result message").to_string();
    assert!(message.contains("Settings →"), "the approver's result names the Settings path: {message}");
    (ws, card, message)
}

/// A batch card of two asks the owner denied.
fn denied_batch(tag: &str) -> (Ws, String) {
    let ws = seed(tag);
    let a = ask_ok(&ws, "test.mode", json!({ "params": { "mode": "approval" } }));
    let b = ask_ok(&ws, "test.mode", json!({ "params": { "mode": "free", "cores": "db,files" } }));
    let card = card_of(&a);
    assert_eq!(card_of(&b), card, "the second ask joined the first card: {b}");
    let (s, r) = answer_as("owner", &ws, &card, json!({ "answer": "Deny all" }), &[]);
    assert_eq!(s, "200 OK", "{r}");
    assert_eq!(doc(&ws, &card)["choice"]["action"]["id"], "permission.batch");
    (ws, card)
}

fn dismiss_closed(author: &str, ws: &Ws, card: &str) -> Value {
    let (s, r) = close_as(author, ws, card, None, &[]);
    assert_eq!((s.as_str(), &r["error"]["code"]), ("409 Conflict", &json!("card_not_pending")), "{r}");
    r
}

#[test]
fn a_member_dismissing_an_allowed_permission_card_gets_the_members_card() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    let (ws, card, message) = allowed_card("pccrm");
    let member = login(&home, "pccrm", Role::Member);

    let r = dismiss_closed(&member, &ws, &card);
    let want = as_seen_by(&ws, &card, &view::viewer_of_login(&member));
    assert_eq!(r["doc"], want, "the card as the Member's Thread draws it");
    let action = &r["doc"]["choice"]["action"];
    assert_eq!(action["result"]["message"], "Allowed by owner.", "{r}");
    assert!(action["view"]["undo"].is_null(), "no approver undo for a Member: {r}");
    assert_eq!(action["view"]["viewer"]["mode"], "wait", "{r}");
    assert_eq!(r["doc"]["choice"]["options"], json!([]), "{r}");
    let h = hint(&r);
    assert!(h.starts_with("Already answered: “Allow” by "), "{h}");
    assert!(!h.contains(&message) && !h.contains("Settings →"), "the hint carries no approver text: {h}");
}

#[test]
fn a_member_dismissing_a_denied_batch_card_gets_the_members_card() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    let (ws, card) = denied_batch("pccrb");
    let member = login(&home, "pccrb", Role::Member);

    let r = dismiss_closed(&member, &ws, &card);
    let want = as_seen_by(&ws, &card, &view::viewer_of_login(&member));
    assert_eq!(r["doc"], want, "the batch as the Member's Thread draws it");
    let v = &r["doc"]["choice"]["action"]["view"];
    assert_eq!((&v["kind"], &v["viewer"]["mode"], &v["viewer"]["canAnswer"]), (&json!("batch"), &json!("wait"), &json!(false)), "{r}");
    assert_eq!(r["doc"]["choice"]["options"], json!([]), "{r}");
    assert!(hint(&r).starts_with("Already answered: “Deny all” by "), "{r}");
}

#[test]
fn an_admin_approver_dismissing_an_allowed_permission_card_gets_the_full_card() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    let (ws, card, message) = allowed_card("pccra");
    let admin = login(&home, "pccra", Role::Admin);

    let r = dismiss_closed(&admin, &ws, &card);
    let want = as_seen_by(&ws, &card, &view::viewer_of_login(&admin));
    assert_eq!(r["doc"], want, "the card as the approver's Thread draws it");
    let action = &r["doc"]["choice"]["action"];
    assert_eq!(action["result"]["message"], json!(message), "{r}");
    assert_eq!(action["view"]["undo"]["label"], "Turn off again", "{r}");
    assert_eq!((&action["view"]["viewer"]["mode"], &action["view"]["viewer"]["role"]), (&json!("approve"), &json!("admin")), "{r}");
    let h = hint(&r);
    assert!(h.starts_with("Already answered: “Allow” by ") && h.ends_with(&format!(". {message}")), "{h}");
}

#[test]
fn the_owner_dismissing_closed_permission_cards_gets_the_full_cards() {
    let _db = k2_core::db::scoped_for_test();
    let (ws, card, message) = allowed_card("pccro");
    let r = dismiss_closed("owner", &ws, &card);
    assert_eq!(r["doc"], as_seen_by(&ws, &card, &Viewer::OwnerToken), "the single card as the owner's Thread draws it");
    assert_eq!(r["doc"]["choice"]["action"]["result"]["message"], json!(message), "{r}");
    assert_eq!(r["doc"]["choice"]["action"]["view"]["viewer"]["via"], "owner-token", "{r}");
    assert!(hint(&r).ends_with(&format!(". {message}")), "{r}");

    let (ws, card) = denied_batch("pccrq");
    let r = dismiss_closed("owner", &ws, &card);
    assert_eq!(r["doc"], as_seen_by(&ws, &card, &Viewer::OwnerToken), "the batch as the owner's Thread draws it");
    assert_eq!(r["doc"]["choice"]["options"], json!([{ "label": "Allow all" }, { "label": "Deny all" }]), "{r}");
    assert_eq!(r["doc"]["choice"]["action"]["view"]["viewer"]["mode"], "approve", "{r}");
}
