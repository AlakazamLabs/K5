//! `mail.spam-filter` end to end: an agent asks to set the self-learning
//! filter, a Member can't answer, an Admin taps Allow and the card runs the
//! route's own writer as the Admin. `on` stays refused below the floor even
//! on an allowed card. Test DB, temp HOME, a fake sample count; no Stalwart.

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, ParamKind, Proof, Undo};
use serde_json::json;

use super::super::held::tests::{answer_as, ask, ask_ok, below_floor, card_of, last_turn, login, seed, view};
use super::*;
use crate::mail::self_learning::{load, save, FilterMode, Record, SampleCounts};

struct Env {
    _home: crate::test_support::TempHome,
    _clean: crate::mail::MailServerRowCleanup,
    /// The mail lock first, then the HOME lock (the order every mail test uses).
    _mail: crate::mail::MailServerTestGuard,
}

fn env() -> Env {
    let mail = crate::mail::mail_server_test_lock();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute("DELETE FROM mail_server WHERE id = 1", []);
        conn.execute(
            "INSERT INTO mail_server (id, status, pinned_version, updated_at) VALUES (1, 'running', '0.16.25', 1)",
            [],
        )
        .expect("seed");
    }
    crate::mail::spam_filter::set_test_counts(None);
    Env { _home: home, _clean: crate::mail::MailServerRowCleanup, _mail: mail }
}

fn mode() -> Option<FilterMode> {
    load().expect("record").mode
}

#[test]
fn the_card_is_registered_at_the_routes_admin_floor() {
    let r = super::super::find(ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant, r.spec.direction), (Floor::Admin, Proof::Click, Grant::OneTime, Direction::Loosen));
    assert!(matches!(r.spec.undo, Undo::None));
    let params: Vec<(&str, ParamKind, bool, &[&str])> = r.spec.params.iter().map(|p| (p.key, p.kind, p.required, p.choices)).collect();
    assert_eq!(params, [("mode", ParamKind::Choice, true, &MODES[..])]);
    // There is no switch for it in Settings: the card names the command.
    assert_eq!(
        r.spec.settings.path,
        format!("{} hostmail spam filter <mode> (a terminal outside {})", k2_core::brand::CLI_NAME, k2_core::brand::PRODUCT_NAME)
    );
    for m in MODES {
        assert!(crate::mail::spam_filter::parse_change(m).is_ok(), "{m}: the route takes every card choice");
    }
    assert_eq!(
        crate::routes::route_policy::lookup(ROUTE).and_then(|x| x.post),
        Some(crate::routes::route_policy::Floor::Admin),
        "{ROUTE}: the card's floor is the route's"
    );
}

#[test]
fn an_agent_asks_for_learning_and_an_admin_allows_it() {
    let _db = k2_core::db::scoped_for_test();
    let _env = env();
    let me = seed("sfa");
    let asked = ask_ok(&me, ACTION, json!({ "mode": "learning" }));
    let card = card_of(&asked);
    let vw = view(&me, &card);
    assert_eq!(vw["whatChanges"], "Set the self-learning spam filter to learning.", "{vw}");
    assert!(vw["consequences"].as_str().expect("consequences").contains("never moves mail"), "{vw}");

    let member = login("sfm", Role::Member);
    below_floor(answer_as(&member, &me, &card, json!({ "answer": "Allow" })), "admin");
    assert_eq!(mode(), None, "a Member changes nothing");

    let admin = login("sfd", Role::Admin);
    let (s, a) = answer_as(&admin, &me, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(mode(), Some(FilterMode::Learning));
    assert!(last_turn(&me).contains("The self-learning spam filter is learning now"), "{}", last_turn(&me));

    let (s, v) = ask(&me, ACTION, json!({ "mode": "learning" }));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");
}

/// An allowed `on` card still meets the floor: below it the answer fails
/// and nothing changes; with enough marks it lands. Start over is always
/// needed.
#[test]
fn on_is_still_guarded_after_allow_and_start_over_is_always_needed() {
    let _db = k2_core::db::scoped_for_test();
    let _env = env();
    let me = seed("sfo");
    save(&Record { looked: true, marks_since: Some(1), ..Default::default() }).expect("in learning");
    crate::mail::spam_filter::set_test_counts(Some(Ok(SampleCounts { person_ham: 50, person_spam: 600, ..Default::default() })));
    let card = card_of(&ask_ok(&me, ACTION, json!({ "mode": "on" })));
    let (_, a) = answer_as("owner", &me, &card, json!({ "answer": "Allow" }));
    assert_ne!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(mode(), None, "nothing recorded below the floor");

    crate::mail::spam_filter::set_test_counts(Some(Ok(SampleCounts { person_ham: 300, person_spam: 300, ..Default::default() })));
    let card = card_of(&ask_ok(&me, ACTION, json!({ "mode": "on" })));
    let (s, a) = answer_as("owner", &me, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert_eq!(mode(), Some(FilterMode::On));

    // The card names the restart, and the answer how long mail was away.
    crate::mail::spam_filter::set_test_start_over(Some(Ok(Some(std::time::Duration::from_millis(2140)))));
    let card = card_of(&ask_ok(&me, ACTION, json!({ "mode": "start-over" })));
    let vw = view(&me, &card);
    assert!(vw["consequences"].as_str().expect("consequences").contains("restarts the mail server: mail can't be reached"), "{vw}");
    let (_, a) = answer_as("owner", &me, &card, json!({ "answer": "Allow" }));
    crate::mail::spam_filter::set_test_start_over(None);
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert!(last_turn(&me).contains("mail couldn't be reached for 2.1 seconds"), "{}", last_turn(&me));
    assert!(load().expect("record").start_over.is_some());

    let (s, v) = ask(&me, ACTION, json!({ "mode": "auto" }));
    assert!(s.starts_with("400"), "{s}: {v}");
}

/// `before` on a card: only where the server kept a trained filter, and not
/// when it is in that mode already.
#[test]
fn before_is_asked_for_only_where_there_is_something_to_go_back_to() {
    let _db = k2_core::db::scoped_for_test();
    let _env = env();
    let me = seed("sfb");
    let mark = |kept: bool, mode: Option<FilterMode>| save(&Record { looked: true, kept, mode, ..Default::default() }).expect("save");
    // Before the first look the card and the route say the same: it is so
    // already.
    let (_, v) = ask(&me, ACTION, json!({ "mode": "before" }));
    assert_eq!(v["status"], "already_done", "{v}");
    let r = crate::mail::spam_filter::handle_post(br#"{"mode":"before"}"#);
    assert!(r.status == "200 OK" && r.body.contains("already before"), "{}", r.body);
    mark(true, None);
    let (_, v) = ask(&me, ACTION, json!({ "mode": "before" }));
    assert_eq!(v["status"], "already_done", "{v}");
    mark(false, Some(FilterMode::Learning));
    let (_, v) = ask(&me, ACTION, json!({ "mode": "before" }));
    assert!(v.to_string().contains("nothing to go back to"), "{v}");
    mark(true, Some(FilterMode::Learning));
    let card = card_of(&ask_ok(&me, ACTION, json!({ "mode": "before" })));
    let (_, a) = answer_as("owner", &me, &card, json!({ "answer": "Allow" }));
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_eq!(mode(), Some(FilterMode::Before));
}
