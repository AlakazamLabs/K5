//! A Claude login that is gone, on the agent's real Thread: one K2 line for
//! any number of failed messages, a push an hour for the whole server, only
//! to its Owners and Admins and only counted when it reached one, and nothing
//! of it for an App's guest.

use super::*;
use crate::login_expired::{self as le, line_for_tests as line, Desk};
use k2_core::connect_users::{self, Role};
use std::time::{Duration, Instant};

const WORDS: &str = "Login expired \u{b7} Please run /login";
const DAY: i64 = 24 * 60 * 60 * 1000;

/// An agent, with the transcript of its session.
struct Agent {
    handle: String,
    project: String,
    conv: String,
    sid: String,
    dir: crate::test_support::Scratch,
}

impl Agent {
    fn new(tag: &str) -> Self {
        let handle = format!("{tag}{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (project, _) = seed(&handle);
        let conv = uuid::Uuid::new_v4().to_string();
        pin(&project, &conv);
        Self { handle, project, conv, sid: uuid::Uuid::new_v4().to_string(), dir: crate::test_support::Scratch::new() }
    }

    /// Its next answer, as the follower sees it: one more line in its
    /// transcript.
    fn answers(&self, text: &str, error: bool, at: i64) {
        let file = self.dir.path().join(format!("{}.jsonl", self.conv));
        crate::test_support::append_line(&file, &line(&self.conv, text, error, at));
        le::look(&self.sid, Some(&file), 0, Some(&self.project));
    }

    /// The same, and the desk hears it at once.
    fn says(&self, desk: &mut Desk, text: &str, error: bool, at: i64, now: Instant) {
        self.answers(text, error, at);
        for word in le::take_words() {
            desk.hear(&word, now);
        }
    }

    fn lines(&self) -> Vec<serde_json::Value> {
        let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", self.handle.as_str())])).expect("GET thread"));
        let items = snap["items"].as_array().expect("items").clone();
        items.into_iter().filter(|i| i["doc"].get("systemNotice").is_some()).collect()
    }
}

fn phone(login: &str) {
    k2_core::push_devices::upsert_device(&format!("lexp-{login}"), "apns", &format!("tok-{login}"), login).expect("phone");
}

#[test]
fn ten_failed_messages_are_one_line_and_one_push() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    phone("owner");
    let (a, mut desk) = (Agent::new("lexp"), Desk::default());
    let (t, now) = (chrono::Utc::now().timestamp_millis(), Instant::now());
    let mark = crate::push_routes::test_push_capture::mark();
    a.says(&mut desk, "hello", false, t, now);
    assert!(a.lines().is_empty());
    for i in 1..=10 {
        a.says(&mut desk, WORDS, true, t + i, now);
    }
    let rows = a.lines();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let doc = &rows[0]["doc"];
    let body = doc["body"].as_str().expect("body");
    assert!(body.starts_with("Its Claude login on ") && body.ends_with(" has expired. Open it and type /login."), "{body}");
    assert_eq!(doc["author"], serde_json::json!({"kind": "system", "login": "k2"}), "{doc}");
    assert_eq!(doc["systemNotice"]["actions"][0]["id"], "open_terminal", "{doc}");
    let pushes = thread_pushes(mark, &a.conv);
    assert_eq!(pushes.len(), 1, "one push: {pushes:?}");
    assert_eq!(k2_core::push::PushEvent::ThreadPost(pushes[0].clone()).title(), a.handle, "under the agent's name");
    // It answers again: quiet, and the next failure is news.
    a.says(&mut desk, "I am back", false, t + 20, now);
    assert_eq!(a.lines().len(), 1);
    a.says(&mut desk, "Not logged in \u{b7} Please run /login", true, t + 30, now);
    let rows = a.lines();
    assert_eq!(rows.len(), 2);
    let body = rows[1]["doc"]["body"].as_str().expect("body");
    assert!(body.starts_with("Claude isn't signed in on "), "{body}");
    // Still failing a day later: once more.
    a.says(&mut desk, WORDS, true, t + 30 + DAY - 1, now);
    assert_eq!(a.lines().len(), 2);
    a.says(&mut desk, WORDS, true, t + 30 + DAY, now);
    assert_eq!(a.lines().len(), 3);
}

/// Agents that share a login: a line each, one push. An hour later another.
#[test]
fn agents_that_fail_together_are_a_line_each_and_one_push() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    phone("owner");
    let mut desk = Desk::default();
    let (t, start) = (chrono::Utc::now().timestamp_millis(), Instant::now());
    let mut fails = |tag: &str, minutes: u64| {
        let a = Agent::new(tag);
        let mark = crate::push_routes::test_push_capture::mark();
        a.says(&mut desk, WORDS, true, t, start + Duration::from_secs(minutes * 60));
        (a.lines().len(), thread_pushes(mark, &a.conv).len())
    };
    assert_eq!(fails("la", 0), (1, 1), "the first");
    assert_eq!(fails("lb", 0), (1, 0), "the second");
    assert_eq!(fails("lc", 1), (1, 0), "the third");
    assert_eq!(fails("ld", 59), (1, 0), "still within the hour");
    assert_eq!(fails("le", 60), (1, 1), "an hour later");
}

/// One agent answers again while the word of another's failure still waits:
/// the other's next answer counts all the same.
#[test]
fn an_answer_counts_while_a_failure_waits() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (a, b, mut desk) = (Agent::new("lwa"), Agent::new("lwb"), Desk::default());
    let (t, now) = (chrono::Utc::now().timestamp_millis(), Instant::now());
    a.says(&mut desk, WORDS, true, t, now);
    b.answers(WORDS, true, t);
    let waits = le::take_words();
    a.says(&mut desk, "I am back", false, t + 1, now);
    b.answers("so am I", false, t + 1);
    for word in waits.into_iter().chain(le::take_words()) {
        desk.hear(&word, now);
    }
    assert_eq!(b.lines().len(), 1);
    b.says(&mut desk, WORDS, true, t + 2, now);
    assert_eq!(b.lines().len(), 2, "it had answered: its next failure is news");
}

/// An agent that answers again in a new session, which never failed itself.
#[test]
fn a_new_session_of_the_agent_ends_it_too() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut a, mut desk) = (Agent::new("lnew"), Desk::default());
    let (t, now) = (chrono::Utc::now().timestamp_millis(), Instant::now());
    a.says(&mut desk, WORDS, true, t, now);
    le::look(&a.sid, None, 0, None);
    a.sid = uuid::Uuid::new_v4().to_string();
    a.says(&mut desk, "hello again", false, t + 1, now);
    a.says(&mut desk, WORDS, true, t + 2, now);
    assert_eq!(a.lines().len(), 2);
}

/// What the desk remembers of an agent goes after a day, also when nobody
/// hears of that agent again.
#[test]
fn the_desk_forgets_after_a_day() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (a, b, mut desk) = (Agent::new("lfa"), Agent::new("lfb"), Desk::default());
    let (t, start) = (chrono::Utc::now().timestamp_millis(), Instant::now());
    let day = Duration::from_millis(DAY as u64);
    a.says(&mut desk, WORDS, true, t, start);
    b.says(&mut desk, WORDS, true, t, start + day - Duration::from_secs(1));
    assert_eq!(desk.remembers(), 2);
    b.says(&mut desk, WORDS, true, t + 1, start + day);
    assert_eq!(desk.remembers(), 1);
}

/// A push nobody got doesn't use up the hour.
#[test]
fn a_push_that_reached_nobody_does_not_count() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (mut desk, now) = (Desk::default(), Instant::now());
    let t = chrono::Utc::now().timestamp_millis();
    let mark = crate::push_routes::test_push_capture::mark();
    let nobody = Agent::new("lnob");
    nobody.says(&mut desk, WORDS, true, t, now);
    assert_eq!((nobody.lines().len(), thread_pushes(mark, &nobody.conv).len()), (1, 0), "no phone yet");
    phone("owner");
    let muted = Agent::new("lmut");
    // A Thread can be muted once a person has written on it.
    let r = post_json("/cli/thread/post", &HashMap::new(), serde_json::json!({ "addr": muted.handle, "text": "hi", "via": "compose" }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(muted.lines().len(), 0, "a person's line is no notice");
    {
        use k2_core::{notify_prefs::OWNER, read_state};
        let db = k2_core::db::shared();
        let conn = db.lock();
        read_state::set_mute(&conn, OWNER, "thread", &muted.conv, true, None).expect("mute");
        assert!(read_state::is_muted(&conn, OWNER, "thread", &muted.conv, read_state::now_secs()).expect("read the mute"), "the mute is kept");
    }
    muted.says(&mut desk, WORDS, true, t, now);
    assert_eq!((muted.lines().len(), thread_pushes(mark, &muted.conv).len()), (1, 0), "muted");
    let heard = Agent::new("lhea");
    heard.says(&mut desk, WORDS, true, t, now);
    assert_eq!((heard.lines().len(), thread_pushes(mark, &heard.conv).len()), (1, 1), "the first that reached somebody");
}

/// Signing in is for Owners and Admins: no Member's phone rings for it.
#[test]
fn only_owners_and_admins_are_pushed() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    for (name, role) in [("lexp-mem", Role::Member), ("lexp-adm", Role::Admin)] {
        connect_users::add_user(name, "password123").expect("user");
        connect_users::set_role(name, role).expect("role");
        phone(name);
    }
    let (a, mut desk) = (Agent::new("lrol"), Desk::default());
    let mark = crate::push_routes::test_push_capture::mark();
    a.says(&mut desk, WORDS, true, chrono::Utc::now().timestamp_millis(), Instant::now());
    let to: Vec<_> = thread_pushes(mark, &a.conv).into_iter().map(|p| p.principal).collect();
    assert_eq!(to, vec!["lexp-adm".to_string()]);
}

/// An App's guest in the room sees nothing of it: not in the list, not as
/// the newest line, not live, not in a quote.
#[test]
fn an_apps_guest_never_sees_the_line() {
    le::reset_for_tests();
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (a, mut desk) = (Agent::new("lgst"), Desk::default());
    let mut rx = crate::overlay_ws::subscribe();
    a.says(&mut desk, WORDS, true, chrono::Utc::now().timestamp_millis(), Instant::now());
    let rows = a.lines();
    assert_eq!(rows.len(), 1, "a person sees it");
    let id = rows[0]["id"].as_str().expect("id").to_string();
    let as_guest = |route: &str, params: &[(&str, &str)]| {
        let r = with_request_skin(Some(skin_pass(std::slice::from_ref(&a.project))), || dispatch(route, &params_of(params)).expect("a read"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        r.body
    };
    for (route, params) in [
        ("/cli/thread", vec![("addr", a.handle.as_str())]),
        ("/cli/thread", vec![("addr", a.handle.as_str()), ("cards", "3")]),
        ("/cli/thread", vec![("addr", a.handle.as_str()), ("after_seq", "0")]),
        ("/cli/thread/latest", vec![("addrs", a.handle.as_str())]),
    ] {
        let body = as_guest(route, &params);
        assert!(!body.contains(&id) && !body.contains("/login"), "{route} {params:?}: {body}");
    }
    let frames = frames_for(&mut rx, &id);
    let frame = frames.first().expect("the line went out live");
    for v3 in [false, true] {
        assert!(crate::overlay_ws::skin_may_see_frame_v3(frame, &a.conv, false, v3), "to a person");
        assert!(!crate::overlay_ws::skin_may_see_frame_v3(frame, &a.conv, true, v3), "never to a guest");
    }
    let doc = overlay::get_thread_doc(&a.conv, &id).expect("read").expect("the line");
    assert_eq!(crate::overlay_routes::reply_to::quote_of(&doc), "[card]");
}
