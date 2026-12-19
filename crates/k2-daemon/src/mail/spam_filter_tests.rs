//! `/cli/mail/spam-filter`: parsing, the status body, and the POST against
//! the test DB (Stalwart's sample count is a thread-local fake; no network).

use super::*;
use crate::mail::self_learning::{load, save};

fn counts(ham: u64, spam: u64) -> SampleCounts {
    SampleCounts { person_ham: ham, person_spam: spam, ..Default::default() }
}

/// Fields drop in declaration order: the row is deleted while the mail
/// lock is still held, never after another test has taken it.
struct MailBoxEnv {
    _clean: crate::mail::MailServerRowCleanup,
    _home: crate::test_support::TempHome,
    _db: k2_core::db::TestDbGuard,
    _g: crate::mail::MailServerTestGuard,
}

/// A hosted-mail row, nothing recorded yet.
fn mail_box() -> MailBoxEnv {
    let g = crate::mail::mail_server_test_lock();
    let db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    let clean = crate::mail::MailServerRowCleanup;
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
    set_test_counts(None);
    MailBoxEnv { _clean: clean, _home: home, _db: db, _g: g }
}

fn post(mode: &str) -> (String, Value) {
    let r = handle_post(json!({ "mode": mode }).to_string().as_bytes());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

#[test]
fn modes_parse_with_start_over() {
    assert_eq!(parse_change("learning"), Ok(Change::Mode(FilterMode::Learning)));
    assert_eq!(parse_change(" ON "), Ok(Change::Mode(FilterMode::On)));
    assert_eq!(parse_change("off"), Ok(Change::Mode(FilterMode::Off)));
    assert_eq!(parse_change("start-over"), Ok(Change::StartOver));
    let e = parse_change("auto").expect_err("unknown");
    assert!(e.contains("off, learning, on, before or start-over") && e.contains("'auto'"), "{e}");
    for c in [Change::Mode(FilterMode::Off), Change::Mode(FilterMode::Learning), Change::Mode(FilterMode::On), Change::Mode(FilterMode::Before), Change::StartOver] {
        assert_eq!(parse_change(c.as_str()), Ok(c));
    }
}

/// A server in learning since it learns from marks only.
fn learning() -> Record {
    Record { looked: true, marks_since: Some(1), ..Default::default() }
}

#[test]
fn status_says_mode_counts_and_whether_on_is_allowed() {
    // Before the first look nothing has been changed, so it says so.
    let v = status_json(&Record::default(), &Ok(counts(0, 0)));
    assert_eq!((&v["mode"], &v["chosen"], &v["canGoBack"], &v["unfinished"]), (&json!("before"), &json!(false), &json!(false), &json!(false)), "{v}");
    let v = status_json(&Record { kept: true, ..learning() }, &Ok(counts(0, 0)));
    assert_eq!((&v["mode"], &v["canGoBack"]), (&json!("before"), &json!(true)), "{v}");
    assert!(v["words"].as_str().expect("words").contains("can send a message to Junk on its own"), "{v}");

    let v = status_json(&learning(), &Ok(counts(250, 260)));
    assert_eq!((&v["mode"], &v["chosen"], &v["default"], &v["ruleChecks"]), (&json!("learning"), &json!(false), &json!("learning"), &json!("always on")), "{v}");
    assert_eq!((&v["counts"]["personHam"], &v["counts"]["importedSpam"]), (&json!(250), &json!(0)));
    assert_eq!((v["floor"].as_u64(), v["maxRatio"].as_u64()), (Some(200), Some(3)));
    assert!(v["onAllowed"] == true && v["onWhy"].is_null() && v["countsError"].is_null(), "{v}");
    assert!(v["words"].as_str().expect("words").contains("never moves mail"), "{v}");

    let v = status_json(&learning(), &Ok(counts(103, 620)));
    assert_eq!(v["onAllowed"], false);
    assert!(v["onWhy"].as_str().expect("why").contains("needs 200 of each"), "{v}");

    let v = status_json(&learning(), &Err("connection refused".into()));
    assert!(v["onAllowed"] == false && v["counts"].is_null() && v["countsError"] == "connection refused", "{v}");

    let off = Record { mode: Some(FilterMode::Off), due: true, theirs: ["PROB_SPAM_HIGH".to_string()].into(), ..learning() };
    let v = status_json(&off, &Ok(counts(0, 0)));
    assert_eq!((&v["mode"], &v["chosen"], &v["unfinished"], &v["setByHand"]), (&json!("off"), &json!(true), &json!(true), &json!(["PROB_SPAM_HIGH"])));
    // Counts only: no addresses, subjects or example ids anywhere in the body.
    assert!(!v.to_string().contains('@'), "{v}");
}

/// The switch end to end on the test DB: learning is recorded once, `on`
/// is refused below the floor (nothing recorded) and allowed above it,
/// junk is a 400, no mail server a 409.
#[test]
fn post_records_the_choice_and_guards_on() {
    let _b = mail_box();
    save(&learning()).expect("looked");
    let (s, v) = post("learning");
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["mode"].as_str(), v["changed"].as_bool()), (Some("learning"), Some(true)), "{v}");
    let r = load().expect("r");
    assert!(r.mode == Some(FilterMode::Learning) && r.due, "{r:?}");
    let (_, v) = post("learning");
    assert_eq!(v["changed"], false, "{v}");
    assert!(v["hint"].as_str().expect("hint").contains("already learning"), "{v}");

    // On: refused below the floor, uncounted, and allowed with enough marks.
    set_test_counts(Some(Ok(counts(103, 620))));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_enough_marks")), "{v}");
    assert_eq!(load().expect("r").mode, Some(FilterMode::Learning), "nothing recorded");
    set_test_counts(Some(Err("connection refused".into())));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_counted")), "{v}");
    set_test_counts(Some(Ok(counts(300, 400))));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["mode"]), ("200 OK", &json!("on")), "{v}");
    assert!(crate::mail::self_learning::busy().is_some(), "the lock is released");

    // Nothing to go back to on a server that kept nothing.
    let (s, v) = post("before");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("nothing_before")), "{v}");


    let r = handle_post(br#"{"mode":"auto"}"#);
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    let r = handle_post(br#"{}"#);
    assert!(r.status.starts_with("400") && r.body.contains("start-over"), "{}", r.body);
    let r = handle_post(b"not json");
    assert!(r.status.starts_with("400"), "{}", r.body);
}

/// Start-over restarts the mail server, so it needs a yes, is done while the
/// person waits, and says how long mail was away and what stays.
#[test]
fn start_over_needs_a_yes_and_says_how_long_mail_was_away() {
    let _b = mail_box();
    save(&Record { mode: Some(FilterMode::On), ..learning() }).expect("on");
    for body in [json!({ "mode": "start-over" }), json!({ "mode": "start-over", "yes": false }), json!({ "mode": "start-over", "yes": "true" })] {
        let r = handle_post(body.to_string().as_bytes());
        assert!(r.status == "409 Conflict" && r.body.contains("restart_needs_yes") && r.body.contains("mail can't be reached"), "{}", r.body);
        assert!(load().expect("r").start_over.is_none(), "nothing recorded");
    }
    let yes = || {
        let r = handle_post(br#"{"mode":"start-over","yes":true}"#);
        (r.status.to_string(), serde_json::from_str::<Value>(&r.body).expect("json"))
    };
    set_test_start_over(Some(Ok(Some(std::time::Duration::from_millis(2140)))));
    let (s, v) = yes();
    assert_eq!((s.as_str(), &v["mode"], &v["awayMs"]), ("200 OK", &json!("on"), &json!(2140)), "{v}");
    let hint = v["hint"].as_str().expect("hint");
    assert!(hint.contains("mail couldn't be reached for 2.1 seconds") && hint.contains("What people marked stays"), "{hint}");
    set_test_start_over(Some(Ok(None)));
    assert!(yes().1["hint"].as_str().expect("hint").contains("didn't need to restart"));
    // Not finished: said so, and it stays owed.
    set_test_start_over(Some(Err("the mail server doesn't answer".into())));
    let (s, v) = yes();
    assert_eq!((s.as_str(), &v["error"]["code"]), ("502 Bad Gateway", &json!("not_finished")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("won't be restarted without you"), "{v}");
    assert!(load().expect("r").start_over.is_some());
    set_test_start_over(None);
}

/// A change that panics half way leaves the mail server free.
#[test]
fn a_panic_in_the_middle_leaves_nothing_locked() {
    let _b = mail_box();
    save(&learning()).expect("looked");
    set_test_count(Some(Box::new(|| panic!("while counting"))));
    std::panic::catch_unwind(|| post("on")).expect_err("it panics");
    set_test_counts(None);
    let (s, v) = post("off");
    assert_eq!(s, "200 OK", "{v}");
}

/// An update that isn't confirmed yet: nothing is changed, and it says when.
#[test]
fn nothing_is_changed_before_the_update_is_confirmed() {
    let _b = mail_box();
    crate::mail::self_learning::set_test_confirmed(false);
    let (s, v) = post("off");
    crate::mail::self_learning::set_test_confirmed(true);
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("update_not_confirmed")), "{v}");
    assert_eq!(load(), Ok(Record::default()));
}

/// The mail server's lock is held (an enable or the reconcile): busy,
/// nothing recorded; with no hosted mail at all, not_ready.
#[test]
fn busy_and_not_ready_record_nothing() {
    let _b = mail_box();
    assert!(crate::mail::supervisor::try_begin_enable(), "the test takes the lock");
    let (s, v) = post("off");
    crate::mail::supervisor::end_enable();
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("busy")), "{v}");
    assert_eq!(load(), Ok(Record::default()));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM mail_server WHERE id = 1", []).expect("delete");
    }
    let (s, v) = post("off");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_ready")), "{v}");
}
