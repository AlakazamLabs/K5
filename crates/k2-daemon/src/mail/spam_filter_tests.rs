//! `/cli/mail/spam-filter`: parsing, the status body, and the POST against
//! the test DB (Stalwart's sample count is a thread-local fake; no network).

use super::*;
use crate::mail::defaults::{load_markers, ClassifierMark};

fn counts(ham: u64, spam: u64) -> SampleCounts {
    SampleCounts { person_ham: ham, person_spam: spam, ..Default::default() }
}

/// Fields drop in declaration order: the row is deleted while the mail
/// lock is still held, never after another test has taken it.
struct MailBoxEnv {
    _clean: crate::mail::MailServerRowCleanup,
    _g: crate::mail::MailServerTestGuard,
}

/// A hosted-mail row, no markers yet.
fn mail_box() -> MailBoxEnv {
    let g = crate::mail::mail_server_test_lock();
    let clean = crate::mail::MailServerRowCleanup;
    let _ = k2_core::db::init_for_tests();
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
    MailBoxEnv { _clean: clean, _g: g }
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

#[test]
fn status_says_mode_counts_and_whether_on_is_allowed() {
    // Before the first look nothing has been changed, so it says so.
    let v = status_json(&Markers::default(), &Ok(counts(0, 0)));
    assert_eq!((&v["mode"], &v["chosen"], &v["canGoBack"]), (&json!("before"), &json!(false), &json!(false)), "{v}");
    let kept = Markers { spam_classifier: Some(ClassifierMark { kept: true, ..Default::default() }), ..Default::default() };
    let v = status_json(&kept, &Ok(counts(0, 0)));
    assert_eq!((&v["mode"], &v["canGoBack"]), (&json!("before"), &json!(true)), "{v}");
    assert!(v["words"].as_str().expect("words").contains("can send a message to Junk on its own"), "{v}");

    let m = Markers { spam_classifier: Some(ClassifierMark::default()), ..Default::default() };
    let v = status_json(&m, &Ok(counts(250, 260)));
    assert_eq!(v["mode"], "learning");
    assert_eq!(v["chosen"], false);
    assert_eq!(v["default"], "learning");
    assert_eq!(v["ruleChecks"], "always on");
    assert_eq!(v["counts"]["personHam"], 250);
    assert_eq!(v["counts"]["importedSpam"], 0);
    assert_eq!((v["floor"].as_u64(), v["maxRatio"].as_u64()), (Some(200), Some(3)));
    assert_eq!(v["onAllowed"], true);
    assert!(v["onWhy"].is_null() && v["countsError"].is_null(), "{v}");
    assert!(v["words"].as_str().expect("words").contains("never moves mail"), "{v}");

    let v = status_json(&m, &Ok(counts(103, 620)));
    assert_eq!(v["onAllowed"], false);
    assert!(v["onWhy"].as_str().expect("why").contains("needs 200 of each"), "{v}");

    let v = status_json(&m, &Err("connection refused".into()));
    assert_eq!(v["onAllowed"], false);
    assert!(v["counts"].is_null());
    assert_eq!(v["countsError"], "connection refused");

    let off = Markers {
        spam_classifier: Some(ClassifierMark { mode: Some(FilterMode::Off), reset_task: Some("t1".into()), ..Default::default() }),
        ..Default::default()
    };
    let v = status_json(&off, &Ok(counts(0, 0)));
    assert_eq!((v["mode"].as_str(), v["chosen"].as_bool(), v["resetTask"].as_str()), (Some("off"), Some(true), Some("t1")));
    // Counts only: no addresses, subjects or sample ids anywhere in the body.
    assert!(!v.to_string().contains('@'), "{v}");
}

/// The switch end to end on the test DB: learning is recorded once, `on`
/// is refused below the floor (nothing recorded) and allowed above it,
/// "start-over" owes one reset, junk is a 400, no mail server a 409.
#[test]
fn post_records_the_choice_and_guards_on() {
    let _b = mail_box();
    let (s, v) = post("learning");
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["mode"].as_str(), v["changed"].as_bool()), (Some("learning"), Some(true)), "{v}");
    assert_eq!(load_markers().expect("m").spam_classifier.and_then(|c| c.mode), Some(FilterMode::Learning));
    let (_, v) = post("learning");
    assert_eq!(v["changed"], false, "{v}");
    assert!(v["hint"].as_str().expect("hint").contains("already learning"), "{v}");

    // On: refused below the floor, uncounted, and allowed with enough marks.
    set_test_counts(Some(Ok(counts(103, 620))));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_enough_marks")), "{v}");
    assert_eq!(load_markers().expect("m").spam_classifier.and_then(|c| c.mode), Some(FilterMode::Learning), "nothing recorded");
    set_test_counts(Some(Err("connection refused".into())));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_counted")), "{v}");
    set_test_counts(Some(Ok(counts(300, 400))));
    let (s, v) = post("on");
    assert_eq!((s.as_str(), &v["mode"]), ("200 OK", &json!("on")), "{v}");
    assert!(!crate::mail::supervisor::enable_running().load(std::sync::atomic::Ordering::SeqCst), "the lock is released");

    // Nothing to go back to on a server that kept nothing.
    let (s, v) = post("before");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("nothing_before")), "{v}");

    // Start over: one owed reset, the mode stays.
    let (s, v) = post("start-over");
    assert_eq!((s.as_str(), &v["mode"]), ("200 OK", &json!("on")), "{v}");
    let cm = load_markers().expect("m").spam_classifier.expect("mark");
    assert!(cm.reset_due && cm.mode == Some(FilterMode::On), "{cm:?}");

    let r = handle_post(br#"{"mode":"auto"}"#);
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    let r = handle_post(br#"{}"#);
    assert!(r.status.starts_with("400") && r.body.contains("start-over"), "{}", r.body);
    let r = handle_post(b"not json");
    assert!(r.status.starts_with("400"), "{}", r.body);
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
    assert!(load_markers().expect("m").spam_classifier.is_none());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM mail_server WHERE id = 1", []).expect("delete");
    }
    let (s, v) = post("off");
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_ready")), "{v}");
}
