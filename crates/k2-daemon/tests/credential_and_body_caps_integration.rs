//! What counts as a credential, and how much of a body is read before anyone
//! is known (0.47.7), through a real in-process daemon.
//!
//! - A value that isn't written like a credential (letters, digits, `.`,
//!   `_`, `~`, `-`) is none, in the header, the cookie and the query alike.
//! - A public route, and any `/cli` route with no credential at all, answers
//!   a body over 16 KiB with 413, judged from its declared length.
//! - The length is one plain number, or 400. Any other `/cli` POST route takes
//!   a large body from a live credential only.
//! - A head that doesn't end in time is answered 408. When part of a request
//!   isn't read, its connection closes after the answer.

#![allow(clippy::await_holding_lock)]

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_core::connect_users;
use k2_daemon::test_harness;
use serde_json::Value;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());
const OWNER_TOKEN: &str = "owner-token-credential-5b2";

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
        let tmp_home = std::env::temp_dir().join(format!("k2-credential-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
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

#[tokio::test(flavor = "multi_thread")]
async fn one_spelling_is_a_credential_everywhere() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let port = d.port;
    connect_users::add_user("capsone", "password123").expect("add_user");
    let tok = connect_users::create_session("capsone");
    let who = |path: &str, headers: &[&str]| http(port, "GET", path, None, headers);
    for (path, headers) in [
        ("/cli/auth/whoami".to_string(), vec![bearer(&tok)]),
        (format!("/cli/auth/whoami?token={tok}"), vec![]),
        ("/cli/auth/whoami".to_string(), vec![format!("Cookie: k2_session={tok}")]),
    ] {
        let h: Vec<&str> = headers.iter().map(String::as_str).collect();
        let r = who(&path, &h);
        assert_eq!((r.status, r.json()["username"].clone()), (200, Value::from("capsone")), "{path} {headers:?}: {}", r.body);
    }
    let none = who("/cli/auth/whoami", &[]);
    assert_ne!(none.status, 200);
    let first = &tok[..1];
    let encoded = format!("%{:02x}{}", first.as_bytes()[0], &tok[1..]);
    for (path, headers) in [
        ("/cli/auth/whoami".to_string(), vec![bearer(&format!("{tok}&mine=1"))]),
        ("/cli/auth/whoami".to_string(), vec![bearer(&format!("{tok}#x"))]),
        (format!("/cli/auth/whoami?token={tok}%26mine"), vec![]),
        (format!("/cli/auth/whoami?token={encoded}"), vec![]),
        // No cookie stands in for one that is none.
        ("/cli/auth/whoami".to_string(), vec![bearer(&format!("{tok}&mine=1")), format!("Cookie: k2_session={tok}")]),
        (format!("/cli/auth/whoami?token={encoded}"), vec![format!("Cookie: k2_session={tok}")]),
        ("/cli/auth/whoami".to_string(), vec![format!("Cookie: k2_session={tok}&mine=1")]),
    ] {
        let h: Vec<&str> = headers.iter().map(String::as_str).collect();
        let r = who(&path, &h);
        assert_eq!((r.status, &r.body), (none.status, &none.body), "answered as with no credential: {path} {headers:?}");
    }
}

/// Send a head that declares `len` bytes, and read the answer to it.
fn declares(port: u16, path: &str, len: usize, headers: &str) -> (String, Duration) {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(4))).expect("timeout");
    let started = Instant::now();
    s.write_all(format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n{headers}Content-Length: {len}\r\n\r\n").as_bytes()).expect("write");
    let mut buf = [0u8; 4096];
    let n = match s.read(&mut buf) {
        Ok(n) => n,
        Err(e) => panic!("{path}: no answer before the body ({e})"),
    };
    (String::from_utf8_lossy(&buf[..n]).to_string(), started.elapsed())
}

/// `raw` as it is, on one connection; what came back within 3 s.
fn raw(port: u16, raw: &str) -> String {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(3))).expect("timeout");
    s.write_all(raw.as_bytes()).expect("write");
    let mut buf = [0u8; 4096];
    match s.read(&mut buf) {
        Ok(n) => String::from_utf8_lossy(&buf[..n]).to_string(),
        Err(e) => panic!("no answer ({e}) to {raw:?}"),
    }
}

/// A length is one plain number; anything else is 400. Headers end at the
/// blank line.
#[tokio::test(flavor = "multi_thread")]
async fn a_body_length_is_one_plain_number() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let post = |path: &str, lines: &str, rest: &str| raw(d.port, &format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n{lines}\r\n{rest}"));
    let odd = [
        "Content-Length : 0\r\nContent-Length: 1073741824\r\n",
        " Content-Length: 0\r\nContent-Length: 1073741824\r\n",
        "Content-Length: 0\r\nContent-Length: 1073741824\r\n",
        "Content-Length: +5\r\n",
        "Content-Length: 18446744073709551616\r\n",
    ];
    for lines in odd {
        for path in ["/cli/auth/login", "/cli/auth/device/pair", "/cli/users/add"] {
            let a = post(path, lines, "");
            assert!(a.starts_with("HTTP/1.1 400 ") && a.contains("Content-Length") && a.contains("Connection: close"), "{path} {lines:?}: {a}");
        }
    }
    // The largest length there is gets an answer too.
    let auth = format!("{}\r\n", bearer(OWNER_TOKEN));
    {
        let mut s = StdTcpStream::connect(("127.0.0.1", d.port)).expect("connect");
        s.write_all(format!("POST /cli/users/add HTTP/1.1\r\nHost: x\r\n{auth}Content-Length: {}\r\n\r\n{{}}", usize::MAX).as_bytes()).expect("write");
        s.shutdown(std::net::Shutdown::Write).expect("done sending");
        s.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
        let mut buf = [0u8; 4096];
        let n = s.read(&mut buf).expect("an answer");
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 4"), "{}", String::from_utf8_lossy(&buf[..n]));
    }
    // Past the blank line it is body.
    let a = post("/cli/users/add", "Content-Length: 1073741824\r\n", "Authorization: Bearer x\r\n");
    assert!(a.starts_with("HTTP/1.1 413 "), "{a}");
    assert_eq!(http(d.port, "GET", "/ping", None, &[]).status, 200);
}

/// Every POST route of the table answers a credential nobody has from the
/// head, however large the declared body.
#[tokio::test(flavor = "multi_thread")]
async fn every_post_route_answers_an_unknown_credential_from_the_head() {
    use k2_daemon::routes::route_policy::ROUTES;
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let auth = format!("{}\r\n", bearer("x"));
    let (mut seen, mut not_refused) = (0, Vec::new());
    for r in ROUTES.iter().filter(|r| r.post.is_some()) {
        let (answer, _) = declares(d.port, r.path, 1 << 30, &auth);
        seen += 1;
        if !answer.starts_with("HTTP/1.1 4") && !answer.starts_with("HTTP/1.1 503 ") {
            not_refused.push(r.path);
        }
    }
    assert!(seen > 300, "{seen} routes");
    // Signing out a session nobody has is done already, and says so.
    assert_eq!(not_refused, ["/cli/auth/logout"]);
    // A live sign-in's large body is read: the route's own answer, whole.
    connect_users::add_user("capsbig", "password123").expect("add_user");
    let tok = connect_users::create_session("capsbig");
    let body = format!(r#"{{"addr":"nobody-here","text":"{}"}}"#, "x".repeat(200_000));
    let r = http(d.port, "POST", "/cli/thread/post", Some(&body), &[&bearer(&tok)]);
    assert!(r.status != 413 && r.status != 401 && r.status != 403, "{} {}", r.status, r.body);
}

/// An agent's passport is written one way on the routes agents call.
#[tokio::test(flavor = "multi_thread")]
async fn a_passport_reads_the_same_on_every_agent_route() {
    use k2_core::session::SessionId;
    use k2_daemon::session_token::{mint_session_token, CredMode, HookPrincipal, Provider};
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let sid = SessionId::new();
    let pane = sid.to_string();
    let who = HookPrincipal { workspace_uuid: uuid::Uuid::new_v4().to_string(), agent_address: "agent-s1".to_string() };
    let passport = mint_session_token(&sid, &pane, who, CredMode::ApiKey, Provider::Anthropic);
    let encoded = format!("%{:02x}{}", passport.as_bytes()[0], &passport[1..]);
    let pane_header = format!("X-K2-Pane: {pane}");
    for (method, path, body) in [
        ("POST", "/cli/respond", Some("message=hi")),
        ("POST", "/cli/session/complete", Some("")),
        ("GET", "/hook/complete", None),
        ("POST", "/hook/event", Some(r#"{"hook_event_name":"Stop"}"#)),
    ] {
        let ask = |token: &str| {
            let sep = if token.is_empty() { String::new() } else { format!("&token={token}") };
            let r = http(d.port, method, &format!("{path}?paneId={pane}&eventType=Stop{sep}"), body, &[&pane_header]);
            (r.status, r.body)
        };
        let nobody = ask("");
        assert!(matches!(nobody.0, 401 | 403), "{path}: {nobody:?}");
        assert_ne!(ask(&passport), nobody, "{path}: the passport is known here");
        assert_eq!(ask(&encoded), nobody, "{path}: another spelling is no credential");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_body_is_refused_before_it_is_read() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    const GIB: usize = 1 << 30;
    for path in k2_daemon::routes::body_caps::SMALL_ROUTES.iter().copied().chain(["/cli/fs/write-file", "/cli/users/add", "/cli/auth/device/pair?id=a&id=b"]) {
        let (answer, _) = declares(d.port, path, GIB, "");
        assert!(answer.starts_with("HTTP/1.1 413 ") && answer.contains("body_too_large"), "{path}: {answer}");
    }
    // With a credential a route keeps its own rules; a repeated key is still
    // answered without the body.
    let auth = format!("{}\r\n", bearer(OWNER_TOKEN));
    let (answer, _) = declares(d.port, "/cli/users/add?id=a&id=b", GIB, &auth);
    assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
    // Under the cap nothing changed: the route answers the body itself.
    let r = http(d.port, "POST", "/cli/auth/device/pair", Some(&format!(r#"{{"code":"{}"}}"#, "x".repeat(15_000))), &[]);
    assert_eq!((r.status, r.code()), (400, "usage".to_string()), "{}", r.body);
}

/// Send all of `sent`, then read until the server closes. A connection that
/// is reset, or stays open, fails.
fn talk(port: u16, what: &str, sent: &[u8]) -> String {
    let mut s = StdTcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(12))).expect("timeout");
    // The server may answer and stop reading before everything is out.
    let _ = s.write_all(sent);
    let mut got = Vec::new();
    s.read_to_end(&mut got).unwrap_or_else(|e| panic!("{what}: not closed cleanly ({e}) after {:?}", String::from_utf8_lossy(&got)));
    String::from_utf8_lossy(&got).to_string()
}

/// One answer, which says the connection closes; its status.
fn only_answer(what: &str, got: &str) -> u16 {
    let heads: Vec<&str> = got.match_indices("HTTP/1.1 ").map(|(i, _)| &got[i..]).collect();
    assert_eq!(heads.len(), 1, "{what}: one answer and nothing after it: {got}");
    assert_eq!(got.matches("Connection: close\r\n").count(), 1, "{what}: it says so, once: {got}");
    heads[0][9..12].parse().unwrap_or_else(|e| panic!("{what}: {e}: {got}"))
}

/// A request that declares `len` bytes of body and sends `sent` of them.
fn with_a_body(path: &str, auth: &str, len: usize, sent: usize) -> Vec<u8> {
    let text = "GET /ping HTTP/1.1\r\nHost: x\r\n\r\n";
    let mut r = format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\n{auth}Content-Length: {len}\r\n\r\n").into_bytes();
    r.extend(text.bytes().cycle().take(sent));
    r
}

#[tokio::test(flavor = "multi_thread")]
async fn a_head_ends_in_time_or_is_answered_408() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    for (what, sent) in [("a sign-in", "POST /cli/auth/login HTTP/1.1\r\nHost: x\r\n"), ("a read", "GET /ping HTTP/1.1\r\n"), ("half a line", "POST /cl")] {
        let got = talk(d.port, what, sent.as_bytes());
        assert_eq!(only_answer(what, &got), 408, "{what}: {got}");
    }
    let long = format!("GET /ping HTTP/1.1\r\nX-Long: {}", "a".repeat(40_000));
    let got = talk(d.port, "too long", long.as_bytes());
    assert_eq!(only_answer("too long", &got), 414, "{got}");
    // A head that takes a while is still served.
    let mut s = StdTcpStream::connect(("127.0.0.1", d.port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(8))).expect("timeout");
    s.write_all(b"GET /ping HTTP/1.1\r\nHost: x\r\n").expect("first half");
    std::thread::sleep(Duration::from_secs(1));
    s.write_all(b"\r\n").expect("second half");
    let mut buf = [0u8; 1024];
    let n = s.read(&mut buf).expect("an answer");
    assert!(buf[..n].starts_with(b"HTTP/1.1 200 "), "{}", String::from_utf8_lossy(&buf[..n]));
}

/// Every POST route with a body it doesn't take from a credential nobody
/// has, and routes with their own cap with one they do: one answer, and the
/// connection closes.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_closes_after_the_answer_when_a_body_is_not_read() {
    use k2_daemon::routes::{body_caps::CAPPED_BY_HANDLER, route_policy::ROUTES};
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    let nobody = format!("{}\r\n", bearer("x"));
    for r in ROUTES.iter().filter(|r| r.post.is_some()) {
        // A public route with a larger cap of its own takes 20,000 bytes.
        let (len, sent) = if CAPPED_BY_HANDLER.contains(&r.path) { (64 << 20, 100_000) } else { (20_000, 20_000) };
        only_answer(r.path, &talk(d.port, r.path, &with_a_body(r.path, &nobody, len, sent)));
    }
    let owner = format!("{}\r\n", bearer(OWNER_TOKEN));
    for path in [
        "/cli/approve/request",
        "/cli/approve/keys/list",
        "/cli/feedback/create",
        "/cli/home-chat/ack",
        "/cli/home-chat/uploads/data",
        "/cli/sew/home/app",
        "/cli/successor/hide",
        "/hook/event",
    ] {
        let got = talk(d.port, path, &with_a_body(path, &owner, 64 << 20, 100_000));
        assert!(only_answer(path, &got) >= 200, "{got}");
    }
    // Refused at the gates, before anyone looks at the body.
    connect_users::add_user("capsgate", "password123").expect("add_user");
    let member = format!("{}\r\n", bearer(&connect_users::create_session("capsgate")));
    for len in [20_000, 100_000] {
        let got = talk(d.port, "a member", &with_a_body("/cli/users/remove", &member, len, len));
        assert_eq!(only_answer("a member", &got), 403, "{got}");
    }
    // Two lengths, and a body after them.
    let two = format!("Content-Length: 5\r\n{nobody}");
    let got = talk(d.port, "two lengths", &with_a_body("/cli/auth/login", &two, 100_000, 100_000));
    assert_eq!(only_answer("two lengths", &got), 400, "{got}");
}

/// A sign-in that is over gets the route's own answer about the sign-in, as
/// with a small body: a client renews on it, not on "too large".
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_sign_in_hears_so_with_a_large_body_too() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _home = HomeEnv::set();
    let d = test_harness::start(OWNER_TOKEN).await;
    // Home chat is off in a new home; the switch is read per request.
    std::env::set_var("K2_HOME_CHAT", "1");
    let pass = format!("k2skn_{}", "a1B2c3D4e5".repeat(4) + "xYz");
    let session = "0a".repeat(32);
    for (path, tok) in [("/cli/skin/profile/image", &pass), ("/cli/skin/client-logs", &pass), ("/cli/home-chat/uploads/data", &session)] {
        let small = http(d.port, "POST", path, Some("{}"), &[&bearer(tok)]);
        let large = http(d.port, "POST", path, Some(&format!(r#"{{"x":"{}"}}"#, "y".repeat(60_000))), &[&bearer(tok)]);
        assert!(matches!(small.status, 401 | 403), "{path}: {} {}", small.status, small.body);
        assert_eq!((large.status, &large.body), (small.status, &small.body), "{path}");
    }
    std::env::remove_var("K2_HOME_CHAT");
}
