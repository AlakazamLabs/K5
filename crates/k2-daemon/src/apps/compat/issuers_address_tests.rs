//! A trusted issuer's token finds the person its address belongs to, in either
//! case; of two logins with one address the Owners hear.

use k2_core::skin::{self, test_guests};

use super::*;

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
    config(SubMode::Token, unknown);
    add(&Issuer { app_id: APP.into(), key: "firebase".into(), issuer: ISS.into(), audience: AUD.into(), jwks_url: "https://address-keys.example/jwks.json".into() }, "owner", 1)
        .expect("an issuer");
    Desk { _db: db, _home: home, _one: one }
}

/// As time or an older record would change the store.
fn sql(statement: &str, args: &[&dyn rusqlite::ToSql]) {
    let c = rusqlite::Connection::open(k2_core::paths::k2_home().join("skin.db")).expect("skin.db");
    assert_eq!(c.execute(statement, args).expect(statement), 1, "{statement}");
}

fn end_guest(id: &str) {
    sql("UPDATE app_test_guests SET expires_at = ?1 WHERE principal_id = ?2", &[&(now() - 1), &id]);
}

/// Somebody's login on the App, off or on.
fn switch(id: &str, on: bool) {
    let login = skin::list_grants().expect("grants").into_iter().find(|g| g.subject_id == id).expect("a login").id;
    skin::set_grant_enabled(&login, on).expect("switched");
}

fn person_at(name: &str, address: &str) -> String {
    skin::add_principal_for_app(name, Some(address), SVC, None, "owner").unwrap_or_else(|e| panic!("{name}: {e}")).id
}

/// `id`'s address as an earlier version may have stored it, beside another's.
fn stored_at(id: &str, address: &str) {
    sql("UPDATE principals SET email = ?1 WHERE id = ?2", &[&address, &id]);
}

/// A token that names this address, from an account of its own.
fn sent(address: &str) -> Result<Verified, TokenRefusal> {
    sent_at(address, now())
}

fn sent_at(address: &str, at: i64) -> Result<Verified, TokenRefusal> {
    verify(APP, SVC, &token(KEY_A, "ka", good(address, &format!("fb-{}", skin::lower_address(address)))), at)
}

fn who(r: Result<Verified, TokenRefusal>) -> Result<Option<String>, &'static str> {
    r.map(|v| v.user_id).map_err(|e| e.code)
}

#[test]
fn a_token_finds_the_person_in_either_case() {
    let _d = desk(UnknownEmail::Refuse);
    for (name, stored) in [("zoe", "ZOË@example.com"), ("rene", "rené@example.com"), ("ann", "Ann@Example.com")] {
        let id = person_at(name, stored);
        for address in [stored.to_string(), stored.to_lowercase(), stored.to_uppercase()] {
            assert_eq!(who(sent(&address)), Ok(Some(id.clone())), "{address}");
        }
    }
    assert_eq!(who(sent("zoe@example.com")), Err("not_a_user"));
    let v = sent("ZOË@example.com").expect("zoe");
    assert_eq!(v.claims["email"], json!("zoë@example.com"));
}

/// What the Owners were told, and the lines in the App's record.
fn told() -> (Vec<String>, Vec<String>) {
    let notices = k2_core::feedback::list_for_project(k2_core::db::AUDIT_SENTINEL_IDS[0], &k2_core::feedback::ListFilter::All).expect("notices");
    let h = k2_core::db::shared();
    let c = h.lock();
    let lines = k2_core::deploy::audit::list_for(&c, k2_core::deploy::audit::SUBJECT_APP, APP, 1000).expect("the App's record");
    (
        notices.into_iter().filter_map(|n| n.body).filter(|b| b.contains("differ only in capital and small letters")).collect(),
        lines.into_iter().filter(|l| l.event == "app_user_logins_alike_told").map(|l| l.payload.to_string()).collect(),
    )
}

/// Two logins with one address: the one stored in lower case is signed in as
/// before, and the Owners hear of both, once for each state they are in.
#[test]
fn the_owners_hear_of_two_logins_with_one_address_once_a_state() {
    let _d = desk(UnknownEmail::Refuse);
    let (one, two) = (person_at("one", "zoë@example.com"), person_at("two", "two@example.com"));
    let start = now();
    assert_eq!(who(sent_at("zoë@example.com", start)), Ok(Some(one.clone())));
    assert_eq!(told(), (vec![], vec![]), "one login is nothing to tell");
    stored_at(&two, "zoË@example.com");
    let said = |look: i64, times: usize, state: &str| {
        let at = start + look * skin::compat::LOOK_EVERY_SECS;
        for address in ["zoë@example.com", "ZOË@example.com", "zoë@example.com"] {
            assert_eq!(who(sent_at(address, at)), Ok(Some(one.clone())), "{address}");
        }
        let (notices, lines) = told();
        assert_eq!((notices.len(), lines.len()), (times, times), "{notices:?} {lines:?}");
        assert!(notices.iter().any(|n| n.contains(APP) && n.contains("- **one** can sign in\n") && n.contains(&format!("- **two** {state}\n"))), "{state}: {notices:?}");
        assert!(lines.iter().all(|l| l.contains(&one) && l.contains(&two)), "{lines:?}");
        assert!(!notices.iter().chain(&lines).any(|t| t.contains('@') || t.contains("zo")), "never the address: {notices:?} {lines:?}");
    };
    said(1, 1, "can sign in");
    switch(&two, false);
    said(2, 2, "is switched off");
    switch(&two, true);
    said(3, 2, "can sign in");
    test_guests::record(&two, SVC, "ws-address", "owner", now() + 3600).expect("a test guest");
    end_guest(&two);
    said(4, 3, "can't sign in: a test guest past its end, or another App's");
}

/// An address two logins have, and neither as the token says it, is nobody's to
/// sign in with; the Owners hear why.
#[test]
fn an_address_two_logins_have_signs_neither_in() {
    let _d = desk(UnknownEmail::Refuse);
    person_at("one", "ZOË.É@example.com");
    stored_at(&person_at("two", "two@example.com"), "zoË.é@example.com");
    let no = sent("zoë.é@example.com").err().expect("nobody can be picked");
    assert_eq!((no.code, no.status), ("sign_in_not_allowed", 403));
    assert!(!no.message.contains('@'), "{}", no.message);
    let (notices, lines) = told();
    assert_eq!((notices.len(), lines.len()), (1, 1), "{notices:?} {lines:?}");
}

/// The App's people are looked through for an address only after the token has
/// proved itself: signed, by a trusted issuer, for this App, its address verified.
#[test]
fn only_a_token_that_proves_itself_is_compared_with_everybody() {
    let _d = desk(UnknownEmail::Refuse);
    let zoe = person_at("zoe", "ZOË@example.com");
    let looks = || skin::compat::ALIKE_READS.with(|n| n.get());
    let with = |key: &str, claim: &str, value: serde_json::Value| {
        let mut c = good("zoë@example.com", "fb-zoe");
        c[claim] = value;
        verify(APP, SVC, &token(key, "ka", c), now())
    };
    let before = looks();
    for (claim, value, key, want) in [
        ("sub", json!("fb-zoe"), KEY_B, "token_signature"),
        ("aud", json!("somebody-else"), KEY_A, "token_audience"),
        ("iss", json!("https://issuer.example/other"), KEY_A, "issuer_unknown"),
        ("exp", json!(now() - 3600), KEY_A, "token_expired"),
        ("email_verified", json!(false), KEY_A, "email_unverified"),
    ] {
        assert_eq!((who(with(key, claim, value)), looks()), (Err(want), before), "{claim}");
    }
    assert_eq!((who(sent("zoë@example.com")), looks()), (Ok(Some(zoe)), before + 1));
}

/// When enough requests wait for the App's turn, the next one is told to try again:
/// nobody is taken for somebody else or for nobody. Whom the address finds at once
/// comes in all the same.
#[test]
fn a_full_line_is_answered_busy() {
    let _d = desk(UnknownEmail::Authenticated);
    let (zoe, rene) = (person_at("zoe", "ZOË@example.com"), person_at("rene", "rené@example.com"));
    skin::compat::with_full_turn(SVC, || {
        for address in ["zoë@example.com", "é@example.com"] {
            let no = sent(address).err().expect("busy");
            assert_eq!((no.code, no.status, no.message.as_str()), ("compat_failed", 500, "busy, try again"), "{address}");
        }
        assert_eq!(who(sent("rené@example.com")), Ok(Some(rene.clone())));
        assert_eq!(who(sent("bob@example.com")), Ok(None), "a plain address needs no turn");
    });
    assert_eq!(who(sent("zoë@example.com")), Ok(Some(zoe)));
}
