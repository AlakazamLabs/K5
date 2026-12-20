//! 0.47.7, what each agent changed (`agent_activity`), through the real
//! dispatcher and the shell CLI: one row per successful change made with a
//! passport, none for a read or a refusal, never any content; the owner
//! token with the record-only header names the agent and grants nothing; a
//! table that can't be written never fails the change; and the list one
//! agent reads is its own.

use std::path::Path;

use serde_json::{json, Value};

use super::agent_badge_everyday_integration::{Cli, Who};
use super::passport_routes_integration::{enc, entries, env, http, http_body, http_with, live_passport, Env, OWNER};

const MARK: &str = "MARKER-content-51c7";
const HEADER: &str = "X-K5-Acting-Passport";

fn rows(ws: &str) -> Vec<k2_core::agent_activity::Row> {
    k2_daemon::agent_activity::flush().expect("flush");
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::agent_activity::list(&conn, Some(ws), None, None, 500).expect("list")
}

fn what(e: &Env) -> Vec<(String, String, String, String)> {
    rows(&e.own_id).into_iter().map(|r| (r.what, r.target, r.acted_for, r.rights)).collect()
}

fn row(what: &str, target: &str, acted_for: &str, rights: &str) -> (String, String, String, String) {
    (what.into(), target.into(), acted_for.into(), rights.into())
}

fn set(e: &Env, bearer: &str, header: Option<&str>, project: &str, value: &str) -> u16 {
    let body = json!({"project": project, "fields": {"default_model": value}}).to_string();
    let extra: Vec<(&str, &str)> = header.map(|h| (HEADER, h)).into_iter().collect();
    http_with(e.port, "POST", "/cli/workspace/set", Some(bearer), &extra, &body).status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_is_one_row_and_a_read_or_a_refusal_none() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    assert_eq!(set(&e, &e.passport, None, &e.own, MARK), 200);
    assert_eq!(what(&e), [row("workspace set", "default_model", "", "own")]);
    let r = &rows(&e.own_id)[0];
    assert_eq!((r.session_kind.as_str(), r.proof.as_str()), ("sidecar", "passport"), "{r:?}");
    assert!(!r.session_id.is_empty() && e.passport.starts_with(&r.session_id), "{r:?}");
    // Reads, a refusal, an unknown passport, the owner, a person's change.
    assert_eq!(http(e.port, "GET", &format!("/cli/feed?project={}", enc(&e.own)), Some(&e.passport)).status, 200);
    assert_ne!(set(&e, &e.passport, None, &e.other, MARK), 200, "another workspace");
    assert_eq!(set(&e, &format!("{}x", e.passport), None, &e.own, "m"), 403);
    assert_eq!(set(&e, OWNER, None, &e.own, "m"), 200, "the owner");
    assert_eq!(what(&e).len(), 1, "{:?}", what(&e));
    // A route that takes its words in the query.
    let done = format!("/cli/done?project={}&blocked={MARK}", enc(&e.own));
    assert_eq!(http(e.port, "POST", &done, Some(&e.passport)).status, 200);
    assert_eq!(what(&e)[0], row("done", "", "", "own"));
    assert!(!format!("{:?}", rows(&e.own_id)).contains(MARK), "no content: {:?}", rows(&e.own_id));
}

/// With the owner token the header names the agent in the record. It opens
/// nothing: the request answers as the owner's, or as no one's, with it and
/// without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_header_is_for_the_record_only() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    assert_eq!(set(&e, OWNER, Some(&e.passport), &e.other, "m"), 200);
    assert_eq!(what(&e), [row("workspace set", "default_model", "", "owner")]);
    assert_eq!(rows(&e.other_id), [], "the row is the agent's, not the workspace's it changed");
    // One that doesn't check out: the request is the owner's, unrecorded.
    for bad in ["nonsense", "a.b", OWNER, &format!("{}x", e.passport)] {
        assert_eq!(set(&e, OWNER, Some(bad), &e.own, "m"), 200, "{bad}");
    }
    assert_eq!(what(&e).len(), 1);
    // Never a permission: with no credential, a wrong one, or the agent's
    // own passport on another workspace, the header changes no answer.
    let wrong = "x".repeat(40);
    for bearer in [None, Some(wrong.as_str()), Some(e.passport.as_str())] {
        let body = json!({"project": e.other, "fields": {"default_model": "m"}}).to_string();
        let ask = |h: &[(&str, &str)]| {
            let r = http_with(e.port, "POST", "/cli/workspace/set", bearer, h, &body);
            (r.status, r.raw)
        };
        let without = ask(&[]);
        assert_ne!(without.0, 200, "{bearer:?}");
        assert_eq!(ask(&[(HEADER, e.passport.as_str())]), without, "{bearer:?}");
        assert_eq!(ask(&[(HEADER, OWNER)]), without, "{bearer:?}");
    }
    let only = http_with(e.port, "GET", "/cli/users", None, &[(HEADER, e.passport.as_str())], "");
    assert_ne!(only.status, 200, "{}", only.raw);
    assert_eq!(what(&e).len(), 1);
}

/// The commands: an agent's own, the second try with the owner token, and
/// `done` in another's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_command_never_makes_the_agent_invisible() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let cli = Cli::new(t.path(), e.port);
    let me = Who::Passport(&e.passport);
    let ok = |args: &[&str]| {
        let r = cli.run(&me, &e.own, args);
        assert_eq!(r.code, Some(0), "{args:?}: {} {}", r.out, r.err);
        r
    };
    ok(&["workspace", "default-model", "set", &e.own, "m1"]);
    assert_eq!(what(&e)[0], row("workspace set", "default_model", "", "own"));
    ok(&["workspace", "default-model", "set", &e.other, "m2"]);
    assert_eq!(what(&e)[0], row("workspace set", "default_model", "", "owner"), "the second try names the agent");
    ok(&["done", "--agent", "someone-else"]);
    assert_eq!(what(&e)[0], row("done", "", "someone-else", "owner"));
    assert_eq!(entries(&e, "task.done"), [("d1-agent".to_string(), "someone-else".to_string())], "the feed names who did it");
    // Its own name: done for itself.
    ok(&["done", "--agent", "d1-agent"]);
    assert_eq!(what(&e)[0], row("done", "", "", "own"));
    assert_eq!(entries(&e, "task.done")[0], ("d1-agent".to_string(), String::new()));
    let n = what(&e).len();
    assert_eq!(n, 4, "one row each: {:?}", what(&e));
    // The list.
    let mine = ok(&["activity", "--agent", "d1-agent", "--today", "--json"]);
    let v: Value = serde_json::from_str(&mine.out).expect("JSON");
    assert_eq!(v["agent"]["id"], e.own_id.as_str());
    let done: Vec<&Value> = v["items"].as_array().expect("items").iter().filter(|i| i["what"] == "done" || i["what"] == "task.done").collect();
    assert_eq!(done.len(), 2, "a done is one line, not two: {v}");
    let text = ok(&["activity", "--agent", &e.own]).out;
    assert!(text.contains("  done  for someone-else  [with the owner's rights]"), "{text}");
    assert_eq!(what(&e).len(), n, "reading writes no row");
    for args in [&["activity", "--agent", e.other.as_str()][..], &["activity", "--all"]] {
        let r = cli.run(&me, &e.own, args);
        assert_eq!((r.code, r.out.as_str()), (Some(3), ""), "{args:?}: {}", r.err);
        let r = cli.run(&Who::Person, &e.own, args);
        assert_eq!(r.code, Some(0), "a person: {args:?}: {}", r.err);
    }
}

/// Every kind of session is named as it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_names_its_session() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let own = Path::new(&e.own);
    let (main, _m) = live_passport(own, &e.own_id, &e.own_id, "d1-agent");
    let (beat, _b) = live_passport(own, &e.own_id, &format!("{}:hb:daily", e.own_id), "d1-agent");
    let job = k2_daemon::session_token::mint_job_passport("job-run1", &e.own_id, "nightly");
    // A new value each time: a setting set to what it is changes nothing.
    for (passport, kind, name) in [(&main, "main", ""), (&beat, "heartbeat", "daily")] {
        assert_eq!(set(&e, passport, None, &e.own, &format!("m-{kind}")), 200, "{kind}");
        let r = &rows(&e.own_id)[0];
        assert_eq!((r.session_kind.as_str(), r.session_name.as_str()), (kind, name));
    }
    assert_eq!(set(&e, OWNER, Some(&job), &e.own, "m-job"), 200);
    let r = &rows(&e.own_id)[0];
    assert_eq!((r.session_kind.as_str(), r.session_name.as_str(), r.rights.as_str()), ("job", "nightly", "owner"));
}

/// A table that can't be written: the change answers as ever, and the rows
/// are written once it can.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_that_can_t_be_written_never_fails_the_change() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let sql = |s: &str| k2_core::db::shared().lock().execute_batch(s).expect(s);
    sql("ALTER TABLE agent_activity RENAME TO agent_activity_away");
    let status = set(&e, &e.passport, None, &e.own, "m9");
    let failed = k2_daemon::agent_activity::flush();
    sql("ALTER TABLE agent_activity_away RENAME TO agent_activity");
    assert_eq!(status, 200);
    assert!(failed.is_err(), "the flush said it failed");
    let r = http_body(e.port, "GET", &format!("/cli/settings?project={}", enc(&e.own)), Some(OWNER), "");
    assert!(r.raw.contains("m9"), "the change was made: {}", r.raw);
    assert_eq!(what(&e), [row("workspace set", "default_model", "", "own")], "kept and written after");
}

/// What agents did is read by the owner and Admins: a login below Admin is
/// refused at the server's gate (`role_required`), not only by the route; an
/// agent's passport still reads its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_is_refused_below_admin_at_the_gate() {
    let t = k2_core::test_env::TempHome::new();
    let (e, _d) = env(&t).await;
    let login = |name: &str, role: k2_core::connect_users::Role| {
        k2_core::connect_users::add_user(name, "password123").expect("add_user");
        k2_core::connect_users::set_role(name, role).expect("set_role");
        k2_core::connect_users::create_session(name)
    };
    let path = "/cli/agent-activity?all=1";
    // The server's gate says `role_required` and the floor; the route's own
    // refusal is another.
    let code = |r: &super::passport_routes_integration::Resp| {
        serde_json::from_str::<Value>(&r.raw).ok().and_then(|v| v["error"].as_str().map(|e| format!("{e} {}", v["required"].as_str().unwrap_or_default())))
    };
    let member = http(e.port, "GET", path, Some(&login("aa-member", k2_core::connect_users::Role::Member)));
    assert_eq!((member.status, code(&member).as_deref()), (403, Some("role_required admin")), "{}", member.raw);
    let voice = http(e.port, "GET", path, Some(&login("aa-voice", k2_core::connect_users::Role::VoiceChat)));
    assert_eq!(voice.status, 403, "{}", voice.raw);
    for token in ["k2skn_0123456789abcdef0123456789abcdef", "k2sk_0123456789abcdef0123456789abcdef", "k2rs_0123456789abcdef0123456789abcdef"] {
        assert_eq!(http(e.port, "GET", path, Some(token)).status, 403, "{token}");
    }
    assert_eq!(http(e.port, "GET", path, None).status, 403, "no token");
    let admin = http(e.port, "GET", path, Some(&login("aa-admin", k2_core::connect_users::Role::Admin)));
    assert_eq!(admin.status, 200, "{}", admin.raw);
    assert_eq!(http(e.port, "GET", path, Some(OWNER)).status, 200);
    let own = http(e.port, "GET", &format!("/cli/agent-activity?project={}", enc(&e.own)), Some(&e.passport));
    assert_eq!(own.status, 200, "an agent reads its own: {}", own.raw);
}
