//! pair.child.v1 (0.47.7): an Apple Watch paired through its phone, end to
//! end through a real in-process daemon (temp `$HOME`, ephemeral ports).
//!
//! - Only a paired phone's own live device session mints a watch code: the
//!   owner token, a password login's session, a watch and a browser are
//!   refused (`only_a_phone_session_mints_a_child_code`).
//! - Mint and redeem are audited (`device-child-pair-code`,
//!   `device-child-pair`, actor = the phone), the redeem is throttled like
//!   `/pair`, and it passes the web wall with web access off.
//! - The Devices list puts the watch right after its phone; a phone ends its
//!   own watch; ending the phone ends the watch (`parent_ended`).
//! - A watch's token reaches only `route_policy::WATCH_ALLOWLIST`: 200 on the
//!   list, 403 `watch_route_refused` everywhere else (sockets and non-`/cli`
//!   doors included), thumbnails only on `/cli/thread/attachment`, and a
//!   Member's folder reach on `/cli/projects/get-icon` even for an Admin's
//!   watch.

// Each test holds TEST_LOCK for its whole run on purpose: the tests share
// one process-wide `$HOME` and in-memory stores, so they must not overlap.
#![allow(clippy::await_holding_lock)]

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use k2_core::connect_users::{self, Role};
use k2_core::db::schema::WorkspaceSession;
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const OWNER_TOKEN: &str = "owner-token-watch-pair-child-7c1";
const PW: &str = "password123";

/// The headers the K2 Connect edge adds to every proxied request.
const EDGE: &[&str] = &["X-K2-Client: web", "X-Forwarded-Host: oona.app.k2.dev", "X-Forwarded-Proto: https"];

struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {:?}", self.body))
    }
    /// `error.code` (device routes) or `error` (the gates).
    fn code(&self) -> String {
        let v = self.json();
        match (v["error"]["code"].as_str(), v["error"].as_str()) {
            (Some(c), _) | (None, Some(c)) => c.to_string(),
            _ => panic!("no error code in {} {:?}", self.status, self.body),
        }
    }
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>, extra_headers: &[&str]) -> Resp {
    let mut extra = String::new();
    for h in extra_headers {
        extra.push_str(h);
        extra.push_str("\r\n");
    }
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: oona.k2.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: oona.k2.dev\r\nConnection: close\r\n{extra}\r\n"),
    };
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(15))).expect("set read timeout");
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 8192];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof) => break,
            Err(e) => panic!("{method} {path_and_query}: read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("{method} {path_and_query}: no status in {text:?}"));
    let body = match text.split_once("\r\n\r\n") {
        Some((_, b)) => b.to_string(),
        None => panic!("no header/body split in {text:?}"),
    };
    Resp { status, body }
}

struct HomeEnv {
    prev_home: Option<std::ffi::OsString>,
    tmp_home: std::path::PathBuf,
}

impl HomeEnv {
    fn set() -> Self {
        let prev_home = std::env::var_os("HOME");
        let tmp_home = std::env::temp_dir().join(format!("k2-watch-pair-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_home).expect("create temp HOME");
        std::env::set_var("HOME", &tmp_home);
        Self { prev_home, tmp_home }
    }
}

impl Drop for HomeEnv {
    fn drop(&mut self) {
        match &self.prev_home {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.tmp_home);
    }
}

fn bearer(tok: &str) -> String {
    format!("Authorization: Bearer {tok}")
}

fn assert_code(r: &Resp, status: u16, code: &str, what: &str) {
    assert_eq!((r.status, r.code()), (status, code.to_string()), "{what}: {}", r.body);
}

fn set_web(port: u16, on: bool) {
    let r = http(port, "POST", &format!("/cli/settings/update?token={OWNER_TOKEN}"), Some(&format!(r#"{{"webClientEnabled":{on}}}"#)), &[]);
    assert_eq!(r.status, 200, "settings update: {}", r.body);
}

fn audit_rows(port: u16, event: &str) -> Vec<Value> {
    let r = http(port, "GET", &format!("/cli/users/audit?tail=1000&token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "audit: {}", r.body);
    let rows = r.json()["events"].as_array().cloned().unwrap_or_else(|| panic!("audit shape: {}", r.body));
    rows.into_iter().filter(|e| e["event"] == event).collect()
}

/// A login with `role`.
fn add_login(name: &str, role: Role) {
    connect_users::add_user(name, PW).expect("add_user");
    if role != Role::Member {
        connect_users::set_role(name, role).expect("set_role");
    }
}

/// `user`'s phone, paired from its own sign-in: (device token, session id).
fn pair_phone(port: u16, user: &str, device_id: &str) -> (String, String) {
    let session = connect_users::create_session(user);
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(&json!({ "password": PW }).to_string()), &[&bearer(&session)]);
    assert_eq!(r.status, 200, "own pair-code: {}", r.body);
    let code = r.json()["code"].as_str().expect("code").to_string();
    let body = json!({ "code": code, "device": { "id": device_id, "name": "Oona's iPhone" } }).to_string();
    let r = http(port, "POST", "/cli/auth/device/pair", Some(&body), &[]);
    assert_eq!(r.status, 200, "pair: {}", r.body);
    let v = r.json();
    (v["token"].as_str().expect("token").to_string(), v["device"]["sessionId"].as_str().expect("sid").to_string())
}

fn child_body(watch_id: &str) -> String {
    json!({ "child": { "id": watch_id, "name": "Oona's Watch", "kind": "watch" }, "attest": { "method": "biometric" } }).to_string()
}

/// The phone makes a watch code (native request).
fn child_code(port: u16, phone: &str, watch_id: &str) -> String {
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&child_body(watch_id)), &[&bearer(phone)]);
    assert_eq!(r.status, 200, "child pair-code: {}", r.body);
    let v = r.json();
    assert_eq!(v["expiresInSecs"], 120, "{}", r.body);
    assert_eq!(v["kind"], "watch", "{}", r.body);
    match v["code"].as_str() {
        Some(c) if c.starts_with("K5W-") => c.to_string(),
        _ => panic!("no K5W code in {}", r.body),
    }
}

fn redeem_body(code: &str, watch_id: &str) -> String {
    json!({ "code": code, "device": { "id": watch_id, "name": "Oona's Watch", "kind": "watch" } }).to_string()
}

/// The watch redeems (directly; `headers` e.g. the edge's).
fn redeem(port: u16, code: &str, watch_id: &str, headers: &[&str]) -> Value {
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&redeem_body(code, watch_id)), headers);
    assert_eq!(r.status, 200, "child pair: {}", r.body);
    let v = r.json();
    assert!(v["token"].as_str().is_some_and(|t| t.len() == 64), "{}", r.body);
    v
}

/// A workspace (a real folder under `$HOME`) with a pinned Chat, so its
/// handle is a Thread address: (handle, folder).
fn seed_thread(home: &std::path::Path, prefix: &str) -> (String, std::path::PathBuf) {
    let handle = format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let folder = home.join("work").join(&handle);
    std::fs::create_dir_all(&folder).expect("workspace folder");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, folder.to_string_lossy()],
    )
    .expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    (handle, folder)
}

fn assert_watch_refused(r: &Resp, what: &str) {
    assert_eq!(r.status, 403, "{what}: {}", r.body);
    let v = r.json();
    assert_eq!(v["error"], "watch_route_refused", "{what}: {}", r.body);
    assert_eq!(v["message"], "A watch can't do this. Use your phone.", "{what}");
    assert!(!r.body.contains("Invalid or missing auth token"), "never the re-login text: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_phone_session_mints_a_child_code() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("mintpc", Role::Member);
    let (phone, phone_sid) = pair_phone(port, "mintpc", "ios-m1");
    let body = child_body("watch-m1");

    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&body), &[]);
    assert_code(&r, 401, "login_required", "no credential");
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&body), &[&bearer(OWNER_TOKEN)]);
    assert_code(&r, 403, "child_needs_phone", "the owner token");
    let password = connect_users::create_session("mintpc");
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&body), &[&bearer(&password)]);
    assert_code(&r, 403, "child_needs_phone", "a password login's session");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/child/pair-code",
        Some(&body),
        &[&bearer(&phone), "Origin: https://oona.app.k2.dev", "Sec-Fetch-Site: cross-site"],
    );
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser-shaped request");
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(r#"{"child":{"id":"w","name":"W","kind":"watch"}}"#), &[&bearer(&phone)]);
    assert_code(&r, 400, "usage", "no attest");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/child/pair-code",
        Some(r#"{"child":{"id":"w","name":"W","kind":"watch"},"attest":{"method":"face"}}"#),
        &[&bearer(&phone)],
    );
    assert_code(&r, 400, "usage", "a method this server doesn't know (the phone falls back to Face ID)");
    // An App pass is no phone's session: it is never looked up here.
    let pass = format!("k2skn_{}", "a".repeat(43));
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&body), &[&bearer(&pass)]);
    assert_code(&r, 401, "login_required", "an App pass");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/child/pair-code",
        Some(r#"{"child":{"id":"w","name":"W","kind":"phone"},"attest":{"method":"biometric"}}"#),
        &[&bearer(&phone)],
    );
    assert_code(&r, 400, "usage", "not a watch");
    let r = http(
        port,
        "POST",
        "/cli/auth/device/child/pair-code",
        Some(r#"{"child":{"id":"ios-m1","name":"W","kind":"watch"},"attest":{"method":"biometric"}}"#),
        &[&bearer(&phone)],
    );
    assert_code(&r, 400, "usage", "a paired phone's id as the watch's");
    let r = http(port, "GET", "/cli/auth/device/child/pair-code", None, &[&bearer(&phone)]);
    assert_eq!(r.status, 405, "POST only: {}", r.body);

    // The phone mints; the watch pairs; a watch never mints (the gate).
    let code = child_code(port, &phone, "watch-m1");
    let w = redeem(port, &code, "watch-m1", &[]);
    let watch = w["token"].as_str().expect("token").to_string();
    assert_eq!(w["parentId"], phone_sid.as_str());
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&child_body("watch-m2")), &[&bearer(&watch)]);
    assert_watch_refused(&r, "a watch minting a watch code");
    let r = http(port, "POST", "/cli/auth/device/pair-code", Some(&json!({ "password": PW }).to_string()), &[&bearer(&watch)]);
    assert_watch_refused(&r, "a watch minting a phone code");

    // Five codes per phone per window, then 429.
    for i in 1..5 {
        child_code(port, &phone, &format!("watch-t{i}"));
    }
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&child_body("watch-t6")), &[&bearer(&phone)]);
    assert_code(&r, 429, "rate_limited", "the sixth code from one phone");

    let rows = audit_rows(port, "device-child-pair-code");
    let outcomes: Vec<&str> = rows.iter().filter_map(|e| e["outcome"].as_str()).collect();
    for want in ["refused_not_phone", "refused_browser", "refused", "ok", "rate_limited"] {
        assert!(outcomes.contains(&want), "{want} audited: {outcomes:?}");
    }
    assert_eq!(outcomes.iter().filter(|o| **o == "refused_not_phone").count(), 2, "{outcomes:?}");
    assert!(
        rows.iter().any(|e| e["outcome"] == "refused_not_phone" && e["actor"] == "owner-token"),
        "the owner token is named: {rows:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn child_mint_and_redeem_are_audited_and_the_redeem_passes_the_web_wall_with_web_access_off() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("auditpc", Role::Admin);
    let (phone, phone_sid) = pair_phone(port, "auditpc", "ios-a1");
    set_web(port, false);

    // The wrong watch: refused (one wire answer), and the code is spent.
    let code = child_code(port, &phone, "watch-a1");
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&redeem_body(&code, "watch-zz")), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "another watch");
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&redeem_body(&code, "watch-a1")), EDGE);
    assert_code(&r, 401, "pair_code_invalid", "spent by the attempt");

    // Through the edge with web access off: the redeem works, and so does
    // the watch's token on its list.
    let code = child_code(port, &phone, "watch-a1");
    let w = redeem(port, &code, "watch-a1", EDGE);
    assert_eq!(w["role"], "member", "an Admin's watch is Member: {w}");
    assert_eq!(w["kind"], "watch");
    assert_eq!(w["parentId"], phone_sid.as_str());
    assert_eq!(w["device"]["id"], "watch-a1");
    assert!(w["maxExpiresAt"].as_str().is_some() && w["expiresAt"].as_str().is_some(), "{w}");
    let watch = w["token"].as_str().expect("token").to_string();
    let r = http(port, "GET", "/cli/thread/unread", None, &[EDGE[0], EDGE[1], EDGE[2], &bearer(&watch)]);
    assert_eq!(r.status, 200, "the watch through the edge, web off: {}", r.body);
    assert!(r.json()["agents"].is_array(), "per-agent flags: {}", r.body);
    let r = http(port, "GET", "/cli/auth/whoami", None, &[EDGE[0], EDGE[1], EDGE[2], &bearer(&watch)]);
    assert_watch_refused(&r, "whoami is not on the watch's list");
    set_web(port, true);

    let rows = audit_rows(port, "device-child-pair");
    let outcomes: Vec<&str> = rows.iter().filter_map(|e| e["outcome"].as_str()).collect();
    assert!(outcomes.contains(&"device_mismatch") && outcomes.contains(&"unknown") && outcomes.contains(&"ok"), "{outcomes:?}");
    let ok = rows.iter().find(|e| e["outcome"] == "ok").expect("ok row");
    assert_eq!(ok["user"], "auditpc");
    assert_eq!(ok["actor"], format!("phone:{phone_sid}"), "the minting phone: {ok}");
    let mints: Vec<Value> = audit_rows(port, "device-child-pair-code").into_iter().filter(|e| e["outcome"] == "ok").collect();
    assert_eq!(mints.len(), 2, "{mints:?}");
    assert!(mints.iter().all(|e| e["actor"] == "user:auditpc" && e["user"] == "auditpc"), "{mints:?}");
    for row in rows.iter().chain(mints.iter()) {
        assert!(!row.to_string().contains(&watch) && !row.to_string().contains(&code), "no token or code in the audit");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn child_redeem_is_throttled_like_pair() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    // Through the tunnel ingress with the edge's headers (a hosted watch or
    // its relaying phone): the shared bucket, as `/pair`.
    let bad = redeem_body("K5W-11111-11111-11111-11111", "watch-x");
    for i in 0..k2_daemon::login_throttle::TUNNEL_SHARED_LIMIT {
        let r = http(d.tunnel_port, "POST", "/cli/auth/device/child/pair", Some(&bad), EDGE);
        assert_code(&r, 401, "pair_code_invalid", &format!("guess {i}"));
    }
    let r = http(d.tunnel_port, "POST", "/cli/auth/device/child/pair", Some(&bad), EDGE);
    assert_code(&r, 429, "rate_limited", "the next guess");
    let r = http(d.tunnel_port, "POST", "/cli/auth/device/child/pair", Some(&bad), &[EDGE[0], EDGE[1], EDGE[2], "Origin: https://evil.example"]);
    assert_code(&r, 403, "device_pairing_not_from_browser", "a browser page");
    let r = http(d.port, "GET", "/cli/auth/device/child/pair", None, &[]);
    assert_eq!(r.status, 405, "POST only: {}", r.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_list_puts_the_watch_under_its_phone_and_a_phone_revokes_its_own_watch() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("listpc", Role::Member);
    let (phone1, sid1) = pair_phone(port, "listpc", "ios-l1");
    let (phone2, sid2) = pair_phone(port, "listpc", "ios-l2");
    let w1 = redeem(port, &child_code(port, &phone1, "watch-l1"), "watch-l1", &[]);
    let watch1 = w1["token"].as_str().expect("token").to_string();
    let watch1_sid = w1["device"]["sessionId"].as_str().expect("sid").to_string();
    let r = http(port, "GET", &format!("/cli/auth/devices?token={OWNER_TOKEN}"), None, &[]);
    assert_eq!(r.status, 200, "{}", r.body);
    let rows: Vec<(String, String, Value)> = r.json()["devices"]
        .as_array()
        .expect("devices")
        .iter()
        .map(|d| (d["id"].as_str().unwrap_or("").to_string(), d["kind"].as_str().unwrap_or("").to_string(), d["parentId"].clone()))
        .collect();
    assert_eq!(
        rows,
        vec![
            (sid1.clone(), "phone".to_string(), Value::Null),
            (watch1_sid.clone(), "watch".to_string(), Value::String(sid1.clone())),
            (sid2.clone(), "phone".to_string(), Value::Null),
        ],
        "{}",
        r.body
    );
    // The phone sees its own list the same way.
    let r = http(port, "GET", "/cli/auth/devices", None, &[&bearer(&phone2)]);
    assert_eq!(r.json()["devices"].as_array().expect("devices").len(), 3, "{}", r.body);

    // A phone ends its own watch; the phone stays.
    let r = http(port, "POST", "/cli/auth/device/revoke", Some(&json!({ "id": watch1_sid }).to_string()), &[&bearer(&phone1)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", "/cli/thread/unread", None, &[&bearer(&watch1)]);
    assert_code(&r, 403, "device_session_ended", "the revoked watch");
    let r = http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&phone1)]);
    assert_eq!(r.status, 200, "the phone stays: {}", r.body);

    // The watch signs itself out (on its list).
    let w = redeem(port, &child_code(port, &phone2, "watch-l2"), "watch-l2", &[]);
    let watch2 = w["token"].as_str().expect("token").to_string();
    let r = http(port, "POST", "/cli/auth/logout", Some("{}"), &[&bearer(&watch2)]);
    assert_eq!(r.status, 200, "a watch ends its own session: {}", r.body);
    let r = http(port, "GET", "/cli/thread/unread", None, &[&bearer(&watch2)]);
    assert_code(&r, 403, "device_session_ended", "the signed-out watch");
    assert_eq!(http(port, "GET", "/cli/auth/whoami", None, &[&bearer(&phone2)]).status, 200, "its phone stays");
    let revokes = audit_rows(port, "device-revoke");
    assert!(revokes.iter().any(|e| e["actor"] == "user:listpc"), "{revokes:?}");
}

/// The phone signs its own watch in with its own session (`paired_watch`,
/// no new check): the same code, the same caps and ends as any watch, and
/// the method is on the person's devices list and in the audit row.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_signs_its_own_watch_in_with_its_session() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("silentpc", Role::Admin);
    let (phone, phone_sid) = pair_phone(port, "silentpc", "ios-s1");
    let silent = |watch_id: &str| json!({ "child": { "id": watch_id, "name": "Oona's Watch", "kind": "watch" }, "attest": { "method": "paired_watch" } }).to_string();
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&silent("watch-s1")), &[&bearer(&phone)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let code = r.json()["code"].as_str().expect("code").to_string();
    assert!(code.starts_with("K5W-"), "{code}");
    let w = redeem(port, &code, "watch-s1", &[]);
    assert_eq!((w["role"].as_str(), w["parentId"].as_str()), (Some("member"), Some(phone_sid.as_str())), "an Admin's watch is a Member: {w}");
    let watch = w["token"].as_str().expect("token").to_string();
    let watch_sid = w["device"]["sessionId"].as_str().expect("sid").to_string();
    // Its own words: no new check on the phone, and a Face ID one beside it.
    let other = redeem(port, &child_code(port, &phone, "watch-s2"), "watch-s2", &[]);
    let r = http(port, "GET", "/cli/auth/devices", None, &[&bearer(&phone)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let attest = |id: &str| {
        r.json()["devices"].as_array().expect("devices").iter().find(|d| d["id"] == id).map(|d| d["attest"].clone()).unwrap_or_else(|| panic!("{id} listed: {}", r.body))
    };
    assert_eq!(attest(&watch_sid), json!("paired_watch"), "{}", r.body);
    assert_eq!(attest(other["device"]["sessionId"].as_str().expect("sid")), json!("biometric"), "{}", r.body);
    assert_eq!(attest(&phone_sid), Value::Null, "a phone has none: {}", r.body);
    let minted = audit_rows(port, "device-child-pair-code");
    assert!(minted.iter().any(|e| e["outcome"] == "ok" && e["detail"] == "paired_watch"), "{minted:?}");
    // A watch can't vouch for another this way either.
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&silent("watch-s3")), &[&bearer(&watch)]);
    assert_watch_refused(&r, "a watch asking with paired_watch");
    // The phone signs out: its watches end with it.
    let r = http(port, "POST", "/cli/auth/logout", Some("{}"), &[&bearer(&phone)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", "/cli/thread/unread", None, &[&bearer(&watch)]);
    assert_code(&r, 403, "device_session_ended", "the phone's watch after the phone signed out");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_reads_and_posts_a_thread_and_reaches_nothing_else() {
    let _g = lock();
    let home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("threadpc", Role::Admin);
    let (phone, phone_sid) = pair_phone(port, "threadpc", "ios-t1");
    let w = redeem(port, &child_code(port, &phone, "watch-t1"), "watch-t1", &[]);
    let watch = w["token"].as_str().expect("token").to_string();
    let auth = bearer(&watch);
    let (h, folder) = seed_thread(&home.tmp_home, "wpc");
    let outside = home.tmp_home.join("not-a-workspace");
    std::fs::create_dir_all(&outside).expect("outside folder");

    // The list: 200.
    let r = http(port, "GET", "/boot-status", None, &[&auth]);
    assert_eq!(r.status, 200, "{}", r.body);
    let boot = r.json();
    let features: Vec<&str> = boot["features"].as_array().expect("features").iter().filter_map(|f| f.as_str()).collect();
    assert!(features.contains(&"pair.child.v1") && features.contains(&"thread.attachment.thumb.v1"), "{features:?}");
    for (m, p, body) in [
        ("GET", "/ping".to_string(), None),
        ("GET", "/health".to_string(), None),
        ("GET", format!("/cli/thread/latest?addrs={h}"), None),
        ("GET", format!("/cli/thread?addr={h}"), None),
        ("POST", "/cli/thread/post".to_string(), Some(json!({ "addr": h, "text": "from the wrist", "via": "compose" }).to_string())),
        ("POST", "/cli/thread/catchup".to_string(), Some(json!({ "threads": [{ "addr": h, "newest": true }] }).to_string())),
        ("POST", "/cli/thread/read".to_string(), Some(json!({ "addr": h }).to_string())),
        ("GET", "/cli/thread/unread".to_string(), None),
        ("GET", "/cli/me/homes?deviceId=watch-t1".to_string(), None),
    ] {
        let r = http(port, m, &p, body.as_deref(), &[&auth]);
        assert_eq!(r.status, 200, "{m} {p}: {}", r.body);
    }
    let r = http(port, "GET", &format!("/cli/thread?addr={h}"), None, &[&auth]);
    assert!(r.body.contains("from the wrist"), "the watch's post is in the Thread: {}", r.body);

    // Agent pictures: a Member's folder reach, even for an Admin's watch.
    let icon = |tok: &str, path: &std::path::Path| {
        http(port, "GET", &format!("/cli/projects/get-icon?path={}", path.to_string_lossy()), None, &[&bearer(tok)])
    };
    let r = icon(&watch, &folder);
    assert_ne!(r.status, 403, "a workspace's icon: {}", r.body);
    let r = icon(&watch, &outside);
    assert_eq!((r.status, r.json()["error"].clone()), (403, json!("fs_outside_workspace")), "outside every workspace: {}", r.body);
    let r = icon(&phone, &outside);
    assert_ne!(r.json()["error"], json!("fs_outside_workspace"), "the Admin's phone isn't held: {}", r.body);

    // Attachments: thumbnails only.
    for q in ["", "&mode=meta", "&mode=preview", "&mode=range", "&mode=download", "&mode=thumb&mode=download", "&mode=download&mode=thumb"] {
        let r = http(port, "GET", &format!("/cli/thread/attachment?addr={h}&id=x&n=0{q}"), None, &[&auth]);
        assert_watch_refused(&r, &format!("attachment {q:?}"));
    }
    let r = http(port, "GET", &format!("/cli/thread/attachment?addr={h}&id=x&n=0&mode=thumb&px=512"), None, &[&auth]);
    assert_ne!(r.status, 403, "a thumbnail passes the gate (the route answers): {}", r.body);

    // Everything else: refused, sockets and non-/cli doors included, by
    // Bearer and by ?token=.
    let ws = ["Upgrade: websocket", "Connection: Upgrade", "Sec-WebSocket-Version: 13", "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ=="];
    for (m, p, body, extra) in [
        ("GET", "/cli/vault/list", None, &[][..]),
        ("POST", "/cli/thread/answer", Some("{}"), &[][..]),
        ("POST", "/cli/thread/secret", Some("{}"), &[][..]),
        ("GET", "/cli/auth/whoami", None, &[][..]),
        ("GET", "/cli/auth/devices", None, &[][..]),
        ("POST", "/cli/auth/device/revoke", Some("{}"), &[][..]),
        ("GET", "/cli/settings/get", None, &[][..]),
        ("POST", "/cli/push/register-device", Some("{}"), &[][..]),
        ("GET", "/cli/activity/snapshot", None, &[][..]),
        ("GET", "/cli/companion/sessions", None, &[][..]),
        ("GET", "/cli/home-chat/summary", None, &[][..]),
        ("GET", "/cli/agents/running", None, &[][..]),
        ("GET", "/status", None, &[][..]),
        ("GET", "/v1/sessions", None, &[][..]),
        ("POST", "/hook/event", Some("{}"), &[][..]),
        ("GET", "/", None, &[][..]),
        ("GET", "/events", None, &ws[..]),
        ("GET", "/cli/sessions/grid", None, &ws[..]),
        ("GET", "/cli/sessions/events", None, &ws[..]),
        ("GET", "/cli/overlay/events", None, &ws[..]),
        ("GET", "/cli/thread/stream?rooms=all", None, &ws[..]),
    ] {
        let mut hdrs: Vec<&str> = vec![&auth];
        hdrs.extend_from_slice(extra);
        let r = http(port, m, p, body, &hdrs);
        assert_watch_refused(&r, &format!("{m} {p}"));
    }
    let r = http(port, "GET", &format!("/cli/vault/list?token={watch}"), None, &[]);
    assert_watch_refused(&r, "?token= too");

    // Revoking the phone ends the watch: device_session_ended, parent_ended.
    let r = http(port, "POST", "/cli/auth/device/revoke", Some(&json!({ "id": phone_sid }).to_string()), &[&bearer(OWNER_TOKEN)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", "/cli/thread/unread", None, &[&auth]);
    assert_code(&r, 403, "device_session_ended", "the watch after its phone");
    assert!(r.body.contains("parent_ended"), "the reason: {}", r.body);
    let ended = audit_rows(port, "device-child-ended");
    assert!(ended.iter().any(|e| e["user"] == "threadpc" && e["outcome"] == "parent_ended"), "{ended:?}");
}

/// A workspace with a live main session (`cat`): (id, handle, its session,
/// the agent CLI stand-in, kept while the session runs).
fn live_agent(home: &std::path::Path, prefix: &str) -> (String, String, std::sync::Arc<k2_core::terminal::DaemonPtySession>, k2_core::test_env::AgentShim) {
    let (handle, folder) = seed_thread(home, prefix);
    let id: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT id FROM projects WHERE handle = ?1", params![handle], |r| r.get(0)).expect("id")
    };
    // An agent CLI by name (a Member types only into those) whose screen K2
    // reads for no input box, so a message goes in as it is sent: the
    // shared stand-in, which echoes. Who wrote a line doesn't depend on
    // the CLI.
    let shim = k2_core::test_env::AgentShim::install();
    let s = k2_core::test_env::spawn_plain_pty(k2_core::terminal::DaemonPtyConfig {
        program: Some("opencode".into()),
        cwd: Some(folder),
        ..Default::default()
    })
    .expect("pty");
    k2_daemon::v2_session_map::register(id.clone(), s.clone());
    // The main chat's live session, as a spawn stamps it.
    let db = k2_core::db::shared();
    WorkspaceSession::save_active_terminal_id(&db.lock(), &id, &s.session_id.to_string()).expect("stamp");
    (id, handle, s, shim)
}

/// An Admin Agent acts on its own person's words (`Input::Person`). A watch's
/// post reaches the same session as any other line (`Input::Reader`), for an
/// Owner with no principal set and for the agent's own principal; the same
/// login's phone, posting the same way, is the person. Each check waits for
/// the record of that post's own delivery (its Thread id), never for any
/// change. Bite: treat the watch's post as its login's and the watch's
/// record says `Person`.
#[tokio::test(flavor = "multi_thread")]
async fn a_watchs_post_is_never_the_persons_words() {
    use k2_daemon::admin_agent::provenance::{record, Input};
    let _g = lock();
    let home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    for (login, role, principal) in [("provown", Role::Owner, false), ("provadm", Role::Admin, true)] {
        add_login(login, role);
        // The stand-in stays installed until the session ends.
        let (id, h, session, _shim) = live_agent(&home.tmp_home, "prv");
        if principal {
            let db = k2_core::db::shared();
            db.lock().execute("UPDATE projects SET principal_login = ?1 WHERE id = ?2", params![login, id]).expect("principal");
        }
        let (phone, _) = pair_phone(port, login, &format!("ios-{login}"));
        let device = format!("watch-{login}");
        let w = redeem(port, &child_code(port, &phone, &device), &device, &[]);
        let watch = w["token"].as_str().expect("token").to_string();
        let sid = session.session_id.to_string();
        for (who, tok) in [("phone", &phone), ("watch", &watch)] {
            let text = format!("from the {who}");
            let body = json!({ "addr": h, "text": text, "via": "compose" }).to_string();
            let r = http(port, "POST", "/cli/thread/post", Some(&body), &[&bearer(tok)]);
            assert_eq!(r.status, 200, "{login} {who}: {}", r.body);
            let msg = r.json()["id"].as_str().expect("id").to_string();
            // The phone: its own post's words. The watch: its own post's
            // delivery, recorded as reader content.
            let want = if who == "phone" { Input::Person { msg: msg.clone() } } else { Input::Reader };
            let until = std::time::Instant::now() + Duration::from_secs(40);
            loop {
                match record(&sid) {
                    Some(r) if r.post.as_deref() == Some(msg.as_str()) && (who == "watch" || r.input == want) => break,
                    _ if std::time::Instant::now() > until => panic!("{login} {who}: its post's delivery never reached the session ({:?})", record(&sid)),
                    _ => std::thread::sleep(Duration::from_millis(50)),
                }
            }
            // Its delivery's record stays what it is while its steps finish.
            let settle = std::time::Instant::now() + Duration::from_secs(2);
            while std::time::Instant::now() < settle {
                let r = record(&sid).expect("a record");
                if r.post.as_deref() == Some(msg.as_str()) {
                    assert_eq!(r.input, want, "{login} {who}");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        k2_daemon::v2_session_map::unregister(&id);
        session.kill();
    }
}

/// What only an Owner or Admin sees stays off their watch: K2's own notices
/// (a ticket's Thread) on every Thread route, and a permission card's
/// approver view, options and waiting count. Their phone keeps them.
#[tokio::test(flavor = "multi_thread")]
async fn an_admins_watch_sees_no_notice_and_no_approver_card() {
    let _g = lock();
    let home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("noticepc", Role::Admin);
    add_login("noticemem", Role::Member);
    let (phone, _) = pair_phone(port, "noticepc", "ios-n1");
    let w = redeem(port, &child_code(port, &phone, "watch-n1"), "watch-n1", &[]);
    let watch = w["token"].as_str().expect("token").to_string();
    let member = connect_users::create_session("noticemem");
    let (h, _) = seed_thread(&home.tmp_home, "ntc");

    // One of K2's own notices.
    let sentinel = k2_core::db::AUDIT_SENTINEL_IDS[0];
    let notice = k2_core::feedback::create(k2_core::feedback::NewFeedback {
        project_id: sentinel.to_string(),
        agent_name: "k2".into(),
        kind: "fyi".into(),
        title: "A notice".into(),
        body: Some("for the server's people".into()),
        priority: 2,
        ..Default::default()
    })
    .expect("notice");
    let t = format!("ticket:{}", notice.id);
    let reads = [
        ("GET", format!("/cli/thread?addr={t}"), None),
        ("POST", "/cli/thread/post".to_string(), Some(json!({ "addr": t, "text": "x", "via": "compose" }).to_string())),
        ("POST", "/cli/thread/read".to_string(), Some(json!({ "addr": t }).to_string())),
    ];
    let status = |tok: &str, (m, p, b): &(&str, String, Option<String>)| http(port, m, p, b.as_deref(), &[&bearer(tok)]).status;
    for r in &reads {
        assert_eq!(status(&phone, r), 200, "the Admin's phone: {r:?}");
        assert_eq!(status(&member, r), 404, "a Member: {r:?}");
        assert_eq!(status(&watch, r), 404, "the Admin's watch: {r:?}");
    }
    let r = http(port, "GET", &format!("/cli/thread/latest?addrs={t}"), None, &[&bearer(&watch)]);
    assert!(!r.body.contains("for the server's people") && !r.body.contains("A notice"), "latest: {}", r.body);
    let catchup = json!({ "threads": [{ "addr": t, "newest": true }] }).to_string();
    let r = http(port, "POST", "/cli/thread/catchup", Some(&catchup), &[&bearer(&watch)]);
    assert!(!r.body.contains("for the server's people") && !r.body.contains("A notice"), "catch-up: {}", r.body);
    let r = http(port, "POST", "/cli/thread/catchup", Some(&catchup), &[&bearer(&phone)]);
    assert!(r.body.contains("for the server's people"), "the Admin's phone catches up on it: {}", r.body);

    // A permission card an Admin answers.
    const SECRET: &str = "approver-only-words-7c1";
    let now = k2_core::overlay::now_secs();
    let card = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let (id, conv): (String, String) = conn
            .query_row(
                "SELECT p.id, s.session_id FROM projects p JOIN workspace_sessions s ON s.project_id = p.id WHERE p.handle = ?1",
                params![h],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .expect("the pinned Thread");
        let action: k2_core::overlay::CardAction = serde_json::from_value(json!({
            "id": "permission", "params": { "request": "pr_watch" }, "dedupe": "compute.use:pr_watch",
            "view": { "v": 1, "kind": "permission", "requestId": "pr_watch", "state": "pending",
                "viewer": { "login": "owner", "role": "owner", "via": "owner-token", "mode": "approve", "canAnswer": true, "isAsker": false },
                "action": "compute.use", "setting": "Use K2 Compute nodes", "whatChanges": SECRET, "direction": "loosen",
                "grant": "standing", "scope": h, "duration": "until someone turns it off", "consequences": SECRET,
                "values": [{ "key": "workspace", "value": h }], "why": { "by": h, "text": SECRET }, "notes": [],
                "askedFor": null, "askers": null, "approvers": { "floor": "admin", "label": "owner or admin", "names": ["owner"] },
                "proof": { "kind": "click" }, "expiresAt": now + 3600, "settingsPage": "x",
                "noteBox": { "allowed": false, "max": 500, "mine": null }, "answer": null, "undo": null }
        }))
        .expect("action");
        k2_core::overlay::post_choice_with_action(
            &conn, &conv, &id, &h, &h, "asks", vec!["Allow".into(), "Deny".into()], false, Some(now + 3600), Some(action),
        )
        .expect("card")
        .0
        .id
    };
    let doc = |tok: &str, cards: u8| {
        let r = http(port, "GET", &format!("/cli/thread?addr={h}&cards={cards}"), None, &[&bearer(tok)]);
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        let items = v["items"].as_array().cloned().unwrap_or_else(|| panic!("items: {v}"));
        items.into_iter().find(|i| i["id"] == card.as_str()).map(|i| i["doc"].clone())
    };
    for cards in [2, 3] {
        // `viewer.login` names who looks; everything else matches a Member.
        let plain = |tok: &str, login: &str| serde_json::to_string(&doc(tok, cards)).expect("json").replace(login, "<me>");
        assert_eq!(plain(&watch, "noticepc"), plain(&member, "noticemem"), "cards={cards}: the watch sees what a Member sees");
        assert_ne!(plain(&watch, "noticepc"), plain(&phone, "noticepc"), "cards={cards}: the phone sees more");
    }
    let waiting = |tok: &str| {
        let r = http(port, "GET", "/cli/thread/unread", None, &[&bearer(tok)]);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["waitingTotal"].as_i64().unwrap_or_else(|| panic!("waitingTotal: {}", r.body))
    };
    assert_eq!((waiting(&phone), waiting(&watch)), (1, 0), "the watch's badge counts no card it can't show");
}

/// The audit says how the phone checked the person, and a refused watch code
/// names the login and phone it came from; the answer stays one sentence.
#[tokio::test(flavor = "multi_thread")]
async fn watch_pairing_leaves_a_full_audit_trail() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("trailpc", Role::Member);
    let (phone, sid) = pair_phone(port, "trailpc", "ios-a1");
    let code = child_code(port, &phone, "watch-a1");
    let minted = audit_rows(port, "device-child-pair-code");
    assert!(minted.iter().any(|e| e["outcome"] == "ok" && e["detail"] == "biometric"), "{minted:?}");
    // Another install redeems it: refused, and the code is gone.
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&redeem_body(&code, "watch-other")), &[]);
    assert_code(&r, 401, "pair_code_invalid", "another watch");
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&redeem_body("K5W-ZZZZ-ZZZZ", "watch-a1")), &[]);
    assert_code(&r, 401, "pair_code_invalid", "a code nobody made");
    let rows: Vec<Value> = audit_rows(port, "device-child-pair").into_iter().filter(|e| e["outcome"] != "ok").collect();
    let named: Vec<&Value> = rows.iter().filter(|e| e["user"] == "trailpc" && e["actor"] == format!("phone:{sid}")).collect();
    assert_eq!((rows.len(), named.len()), (2, 1), "{rows:?}");
}

/// Most phones sign in with a password. A login sent with `device`
/// (login-as-device-v1) makes the same phone session a pairing code does, so
/// that phone may pair a watch; one sent without it is a plain sign-in and
/// may not.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_signed_in_with_its_password_and_device_pairs_a_watch() {
    let _g = lock();
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("pwphone", Role::Member);
    let login = |device: Option<Value>| {
        let mut b = json!({ "username": "pwphone", "password": PW });
        if let Some(d) = device {
            b["device"] = d;
        }
        let r = http(port, "POST", "/cli/auth/login", Some(&b.to_string()), &[]);
        assert_eq!(r.status, 200, "login: {}", r.body);
        r.json()
    };
    let plain = login(None)["token"].as_str().expect("token").to_string();
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&child_body("watch-p1")), &[&bearer(&plain)]);
    assert_code(&r, 403, "child_needs_phone", "a login without device");

    let v = login(Some(json!({ "id": "ios-pw1", "name": "Phone" })));
    let phone = v["token"].as_str().expect("token").to_string();
    let w = redeem(port, &child_code(port, &phone, "watch-p1"), "watch-p1", &[]);
    assert_eq!(w["parentId"], v["device"]["sessionId"], "a child of that phone: {w}");
    let watch = w["token"].as_str().expect("token").to_string();
    assert_eq!(http(port, "GET", "/cli/thread/unread", None, &[&bearer(&watch)]).status, 200);
    let r = http(port, "POST", "/cli/auth/logout", Some("{}"), &[&bearer(&phone)]);
    assert_eq!(r.status, 200, "{}", r.body);
    let r = http(port, "GET", "/cli/thread/unread", None, &[&bearer(&watch)]);
    assert_code(&r, 403, "device_session_ended", "the watch after its phone signed out");
    assert!(r.body.contains("parent_ended"), "{}", r.body);
}

/// What the watch app relies on: a retried post with the same `clientMsgId`
/// lands once, `limit` is honoured, an unchanged icon answers 304, and extra
/// `device` fields at pairing are ignored. And the host rule: the phone's
/// code request is refused through the app edge, the redeem isn't.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_apps_assumptions_hold() {
    let _g = lock();
    let home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    add_login("assume", Role::Member);
    let (phone, _) = pair_phone(port, "assume", "ios-as");
    let edge = [EDGE[0], EDGE[1], EDGE[2], &bearer(&phone)].map(str::to_string);
    let r = http(port, "POST", "/cli/auth/device/child/pair-code", Some(&child_body("watch-as")), &edge.each_ref().map(String::as_str));
    assert_code(&r, 403, "device_pairing_not_from_browser", "the code request through the app edge");
    let code = child_code(port, &phone, "watch-as");
    let body = json!({ "code": code, "device": { "id": "watch-as", "name": "Watch", "kind": "watch", "model": "Watch7,5", "os": "12.1" } });
    let r = http(port, "POST", "/cli/auth/device/child/pair", Some(&body.to_string()), EDGE);
    assert_eq!(r.status, 200, "extra device fields, through the app edge: {}", r.body);
    let auth = bearer(r.json()["token"].as_str().expect("token"));

    let (h, folder) = seed_thread(&home.tmp_home, "was");
    let post = json!({ "addr": h, "text": "only once", "via": "compose", "clientMsgId": "w-1" }).to_string();
    let (a, b) = (
        http(port, "POST", "/cli/thread/post", Some(&post), &[&auth]),
        http(port, "POST", "/cli/thread/post", Some(&post), &[&auth]),
    );
    assert_eq!((a.status, b.status), (200, 200), "{} / {}", a.body, b.body);
    assert_eq!(a.json()["id"], b.json()["id"], "the retry is the same message");
    let more = json!({ "addr": h, "text": "second", "via": "compose", "clientMsgId": "w-2" }).to_string();
    assert_eq!(http(port, "POST", "/cli/thread/post", Some(&more), &[&auth]).status, 200);
    let items = |q: &str| {
        let r = http(port, "GET", &format!("/cli/thread?addr={h}{q}"), None, &[&auth]);
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["items"].as_array().expect("items").len()
    };
    assert_eq!(items("&limit=30"), 2, "posted once each");
    assert_eq!(items("&limit=1"), 1, "limit is honoured");

    std::fs::write(folder.join("favicon.svg"), r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>"#).expect("icon file");
    let icon = format!("/cli/projects/get-icon?path={}", folder.to_string_lossy());
    let r = http(port, "GET", &icon, None, &[&auth]);
    assert_eq!(r.status, 200, "{}", r.body);
    let rev = r.json()["iconRev"].as_str().map(str::to_string).unwrap_or_else(|| panic!("no iconRev: {}", r.body));
    let r = http(port, "GET", &icon, None, &[&auth, &format!("If-None-Match: \"{rev}\"")]);
    assert_eq!(r.status, 304, "an unchanged icon: {}", r.body);
}
