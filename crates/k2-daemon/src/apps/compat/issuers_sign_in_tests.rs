//! Who a trusted issuer's token lets in: exactly those our own sign-in lets in,
//! and nothing it is given lasts longer than the person's own end.

use k2_core::skin::{self, app_login, test_guests, ties, AddedBy};
use rusqlite::params;
use serde_json::json;

use super::tests::{config_of, good, now, token, AUD, FETCHER, ISS, JWKS, KEY_A};
use super::*;

const APP: &str = "deskapp";
const SVC: &str = "svc-deskapp";
const WS: &str = "ws-deskapp";

/// One App of workspace [`WS`] that trusts one issuer.
struct Desk {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
    _one: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Desk {
    fn drop(&mut self) {
        set_fetcher(None);
    }
}

fn desk(unknown: UnknownEmail) -> Desk {
    let one = FETCHER.lock().unwrap_or_else(|e| e.into_inner());
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    set_fetcher(Some(|_| Ok((JWKS.to_string(), Some(3600)))));
    config_of(APP, SubMode::Token, unknown);
    add(&Issuer { app_id: APP.into(), key: "firebase".into(), issuer: ISS.into(), audience: AUD.into(), jwks_url: "https://desk-keys.example/jwks.json".into() }, "owner", 1)
        .expect("an issuer");
    {
        let h = k2_core::db::shared();
        let c = h.lock();
        c.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?1, ?2, ?1)", params![WS, format!("/tmp/{WS}")]).expect("workspace");
        let s = k2_core::published_services::insert(&c, WS, APP, "true", "/tmp", 4100, "local", "stopped", "cmd", "").expect("service");
        assert_eq!(c.execute("UPDATE published_services SET id = ?1 WHERE id = ?2", params![SVC, s.id]).expect("its id"), 1);
    }
    ties::forget_app_workspace(SVC);
    Desk { _db: db, _home: home, _one: one }
}

fn person(name: &str, by: AddedBy<'_>) -> String {
    skin::add_principal_for_app_by(name, Some(&format!("{name}@example.com")), SVC, None, "owner", by).unwrap_or_else(|e| panic!("{name}: {e}")).id
}

/// As time or an older record would change the store.
fn sql(statement: &str, args: &[&dyn rusqlite::ToSql]) {
    let c = rusqlite::Connection::open(k2_core::paths::k2_home().join("skin.db")).expect("skin.db");
    assert_eq!(c.execute(statement, args).expect(statement), 1, "{statement}");
}

fn end_guest(id: &str) {
    sql("UPDATE app_test_guests SET expires_at = ?1 WHERE principal_id = ?2", &[&(now() - 1), &id]);
}

fn by_token(name: &str) -> Result<Verified, TokenRefusal> {
    verify(APP, SVC, &token(KEY_A, "ka", good(&format!("{name}@example.com"), &format!("fb-{name}"))), now())
}

fn on_link<T>(f: impl FnOnce() -> T) -> T {
    test_guests::with_link_login(Some(SVC), f)
}

/// Somebody's login on the App, off or on.
fn switch(id: &str, on: bool) {
    let login = skin::list_grants().expect("grants").into_iter().find(|g| g.subject_id == id).expect("a login").id;
    skin::set_grant_enabled(&login, on).expect("switched");
}

/// People of all kinds, by name and id.
fn everybody() -> Vec<(&'static str, String)> {
    let guest = |name: &str, app: &str| {
        let id = person(name, AddedBy::default());
        test_guests::record(&id, app, WS, "owner", now() + 3600).expect("a test guest");
        id
    };
    let agents = |name: &str| person(name, AddedBy { agent_workspace: Some(WS), ..Default::default() });
    let all = vec![
        ("cat", person("cat", AddedBy::default())),
        ("dan", guest("dan", SVC)),
        ("eve", guest("eve", "svc-another")),
        ("fay", agents("fay")),
        ("gus", agents("gus")),
        ("hal", person("hal", AddedBy::default())),
        ("ida", person("ida", AddedBy::default())),
        ("joe", guest("joe", SVC)),
    ];
    let id = |name: &str| all.iter().find(|(n, _)| *n == name).expect("listed").1.clone();
    sql("UPDATE principal_agent_ties SET workspace_id = 'ws-other' WHERE principal_id = ?1", &[&id("gus")]);
    sql("UPDATE grants SET role_id = 'gone' WHERE subject_id = ?1", &[&id("hal")]);
    switch(&id("ida"), false);
    end_guest(&id("joe"));
    all
}

/// Whom our own sign-in lets in now, of [`everybody`]: some, and not all, or a
/// comparison with it says nothing.
fn let_in(all: &[(&'static str, String)]) -> Vec<&'static str> {
    let yes: Vec<_> = all.iter().map(|(n, _)| *n).filter(|n| on_link(|| skin::create_app_session_token(n, SVC)).is_ok()).collect();
    assert!(yes.len() > 1 && yes.len() + 1 < all.len(), "{yes:?}");
    yes
}

/// Whom a token lets in: those, and `gus`, who is tied to another workspace.
fn let_in_by_token(all: &[(&'static str, String)]) -> Vec<&'static str> {
    let ours = let_in(all);
    assert!(!ours.contains(&"gus"), "our own sign-in refuses it");
    all.iter().map(|(n, _)| *n).filter(|n| *n == "gus" || ours.contains(n)).collect()
}

#[test]
fn the_token_and_our_own_sign_in_give_everybody_one_answer() {
    let _d = desk(UnknownEmail::Refuse);
    let all = everybody();
    let by_token: Vec<_> = all.iter().map(|(n, _)| *n).filter(|n| by_token(n).is_ok()).collect();
    assert_eq!(by_token, let_in_by_token(&all));
}

#[test]
fn a_token_leaves_a_record_of_those_it_lets_in_and_of_nobody_else() {
    let _d = desk(UnknownEmail::Refuse);
    let all = everybody();
    for (name, _) in &all {
        let _ = by_token(name);
    }
    let recorded: Vec<_> = all.iter().filter(|(_, id)| skin::compat::linked_sub(SVC, ISS, id).expect("read").is_some()).map(|(n, _)| *n).collect();
    assert_eq!(recorded, let_in_by_token(&all));
}

/// Where addresses nobody has are taken, everybody we know is still answered as
/// the person they are: let in as themselves, or not.
#[test]
fn a_known_person_stays_one_where_unknown_ones_are_taken() {
    let _d = desk(UnknownEmail::Authenticated);
    let v = by_token("stranger").expect("an address nobody has here");
    assert_eq!((v.user_id, v.role), (None, DoorRole::Authenticated), "the setting is on");
    let all = everybody();
    let mut themselves = Vec::new();
    for (name, id) in &all {
        if let Ok(v) = by_token(name) {
            assert_eq!(v.user_id.as_ref(), Some(id), "{name}");
            themselves.push(*name);
        }
    }
    assert_eq!(themselves, let_in_by_token(&all));
}

/// Our own sign-in still wants the App's link for a test guest; the token, made
/// for this App, doesn't.
#[test]
fn our_own_sign_in_takes_a_test_guest_through_the_apps_link_only() {
    let _d = desk(UnknownEmail::Refuse);
    let dan = person("dan", AddedBy::default());
    test_guests::record(&dan, SVC, WS, "owner", now() + 3600).expect("a test guest");
    let refused = |r: Result<skin::SkinAppSession, String>| r.err();
    assert_eq!(refused(skin::create_app_session_token("dan", SVC)).as_deref(), Some(skin::HOST_LOGIN_DENIED));
    let elsewhere = test_guests::with_link_login(Some("svc-another"), || skin::create_app_session_token("dan", SVC));
    assert_eq!(refused(elsewhere).as_deref(), Some(skin::HOST_LOGIN_DENIED));
    assert!(on_link(|| skin::create_app_session_token("dan", SVC)).is_ok());
    assert!(by_token("dan").is_ok());
}

/// The claims of a token, a session, a device's session and what a session is
/// traded for: none says longer than the guest's end.
#[test]
fn nothing_a_test_guest_is_given_lasts_past_its_end() {
    let _d = desk(UnknownEmail::Refuse);
    let dan = person("dan", AddedBy::default());
    let end = now() + 900;
    test_guests::record(&dan, SVC, WS, "owner", end).expect("a test guest");
    let v = by_token("dan").expect("before its end");
    assert_eq!(v.claims["exp"], json!(end), "the token itself says an hour");

    let web = on_link(|| skin::create_app_session_token("dan", SVC)).expect("a session");
    // The reason a claims token (`identity_token`) needs no question of its own:
    // it is given for a live session only, and that session ends with the guest.
    assert_eq!(skin::resolve_skin_token(&web.raw).expect("live").expires_at, Some(end));
    app_login::set_settings(SVC, None, Some(30), "owner").expect("stay signed in");
    let phone = app_login::Device { id: "phone-dan".into(), name: "Phone".into() };
    let d = on_link(|| app_login::login_device("dan", SVC, &phone)).expect("read").expect("a device sign-in");
    assert!(skin::resolve_skin_token(&d.session.raw).expect("live").expires_at.expect("an end") <= end);
    end_guest(&dan);
    let again = on_link(|| app_login::refresh(&d.refresh, Some(SVC))).expect("read");
    assert!(matches!(again, app_login::Refresh::Invalid), "a refresh is a sign-in: {again:?}");

    // Somebody without an end keeps the token's own.
    person("cat", AddedBy::default());
    let t = good("cat@example.com", "fb-cat");
    let v = verify(APP, SVC, &token(KEY_A, "ka", t.clone()), now()).expect("cat");
    assert_eq!(v.claims["exp"], t["exp"]);
}

/// One time for the whole answer: a test guest's end counts at the time the token is
/// checked at.
#[test]
fn a_test_guests_end_is_asked_at_the_time_of_the_check() {
    let _d = desk(UnknownEmail::Refuse);
    let dan = person("dan", AddedBy::default());
    let start = now();
    test_guests::record(&dan, SVC, WS, "owner", start + 900).expect("a test guest");
    let at = |secs: i64| verify(APP, SVC, &token(KEY_A, "ka", good("dan@example.com", "fb-dan")), start + secs).map(|v| v.user_id).map_err(|e| e.code);
    assert_eq!(at(899), Ok(Some(dan)));
    assert_eq!(at(900), Err("sign_in_not_allowed"));
}

/// What the Owners' notice about two logins with one address says of a login is so:
/// where it couldn't be read, it says that.
#[test]
fn the_notice_says_only_what_is_known_of_a_login() {
    let _d = desk(UnknownEmail::Refuse);
    skin::add_principal_for_app("one", Some("zoë@example.com"), SVC, None, "owner").expect("one");
    let two = person("two", AddedBy { agent_workspace: Some(WS), ..Default::default() });
    sql("UPDATE principals SET email = 'zoË@example.com' WHERE id = ?1", &[&two]);
    let start = now();
    let says = |look: i64, state: &str| {
        let at = start + look * skin::compat::LOOK_EVERY_SECS;
        assert!(verify(APP, SVC, &token(KEY_A, "ka", good("zoë@example.com", "fb-one")), at).is_ok());
        let all = k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::All).expect("notices");
        let notices: Vec<String> = all.into_iter().filter_map(|n| n.body).filter(|b| b.contains("- **one** can sign in\n")).collect();
        assert!(notices.iter().any(|n| n.contains(&format!("- **two** {state}\n"))), "{state}: {notices:?}");
        notices.len()
    };
    assert_eq!(says(1, "can sign in"), 1);
    sql("UPDATE principal_agent_ties SET workspace_id = 'ws-other' WHERE principal_id = ?1", &[&two]);
    assert_eq!(says(2, "can sign in"), 1, "a token still lets it in, and that was told");
    sql("UPDATE grants SET role_id = 'gone' WHERE subject_id = ?1", &[&two]);
    assert_eq!(says(3, "can't sign in: its role on the App no longer exists"), 2);
    test_guests::record(&two, SVC, WS, "owner", now() + 3600).expect("a test guest");
    sql("UPDATE app_test_guests SET expires_at = 'x' WHERE principal_id = ?1", &[&two]);
    assert_eq!(says(4, "is there too; whether it can sign in couldn't be read"), 3);
}

/// The Owners' notices about tied logins, and the lines in the App's record.
fn told_of_tied() -> (Vec<String>, usize) {
    let all = k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::All).expect("notices");
    let h = k2_core::db::shared();
    let lines = k2_core::deploy::audit::list_for(&h.lock(), k2_core::deploy::audit::SUBJECT_APP, APP, 1000).expect("the App's record");
    (all.into_iter().filter_map(|n| n.body).filter(|b| b.contains("tied to another workspace than the App's")).collect(), lines.iter().filter(|l| l.event == "app_user_logins_tied_told").count())
}

/// The Owners get one notice for the App, which names every tied login, whoever
/// comes and how often.
#[test]
fn the_owners_hear_of_an_apps_tied_logins_once() {
    let _d = desk(UnknownEmail::Refuse);
    super::super::tied_logins::forget_said();
    let agents = AddedBy { agent_workspace: Some(WS), ..Default::default() };
    let ids: Vec<String> = ["fay", "gus", "kim", "lou"].iter().map(|n| person(n, agents)).collect();
    assert!(by_token("fay").is_ok());
    assert_eq!(told_of_tied(), (vec![], 0), "a tie that reaches the App is nothing to tell");
    for id in &ids[1..] {
        sql("UPDATE principal_agent_ties SET workspace_id = 'ws-other' WHERE principal_id = ?1", &[id]);
    }
    switch(&ids[3], false);
    for round in 0..2 {
        for (name, id) in [("gus", &ids[1]), ("kim", &ids[2]), ("gus", &ids[1])] {
            assert_eq!(by_token(name).expect(name).user_id.as_ref(), Some(id));
            assert!(on_link(|| skin::create_app_session_token(name, SVC)).is_err(), "our own sign-in goes on refusing");
        }
        assert_eq!(by_token("lou").err().map(|e| e.code), Some("user_disabled"), "tied or not");
        let (notices, lines) = told_of_tied();
        assert_eq!((notices.len(), lines), (1, 1), "round {round}: {notices:?}");
        assert!(notices[0].contains(APP) && notices[0].contains("- **gus**\n- **kim**\n"), "{}", notices[0]);
        assert!(!["fay", "lou", "@", "ws-other"].iter().any(|w| notices[0].contains(w)), "{}", notices[0]);
        super::super::tied_logins::forget_said();
    }
    // An App whose own workspace can't be found: the same.
    {
        let h = k2_core::db::shared();
        assert_eq!(h.lock().execute("DELETE FROM published_services WHERE id = ?1", [SVC]).expect("deleted"), 1);
    }
    ties::forget_app_workspace(SVC);
    assert!(by_token("fay").is_ok() && by_token("gus").is_ok());
    assert_eq!(told_of_tied().1, 1);
}

/// A tie takes nothing from a test guest's end.
#[test]
fn a_tied_test_guest_has_its_end_all_the_same() {
    let _d = desk(UnknownEmail::Refuse);
    let dan = person("dan", AddedBy { agent_workspace: Some(WS), ..Default::default() });
    sql("UPDATE principal_agent_ties SET workspace_id = 'ws-other' WHERE principal_id = ?1", &[&dan]);
    let end = now() + 900;
    test_guests::record(&dan, SVC, WS, "owner", end).expect("a test guest");
    assert_eq!(by_token("dan").expect("before its end").claims["exp"], json!(end));
    end_guest(&dan);
    assert_eq!(by_token("dan").err().map(|e| e.code), Some("sign_in_not_allowed"));
}

/// Somebody whose role on the App is gone is told so.
#[test]
fn somebody_without_their_role_is_told_whom_to_ask() {
    let _d = desk(UnknownEmail::Authenticated);
    let hal = person("hal", AddedBy::default());
    sql("UPDATE grants SET role_id = 'gone' WHERE subject_id = ?1", &[&hal]);
    let no = by_token("hal").err().expect("no role, no sign-in");
    assert_eq!((no.code, no.status), ("role_gone", 403));
    assert_eq!(no.message, format!("your role on {APP} no longer exists; ask its owner"));
}
