//! kessel-term: sessions on the new terminal engine through the real
//! spawn route and the real grid socket, on an in-process daemon.
//!
//!   - switch off (the default): a session starts on the classic path;
//!   - switch on: a plain session runs on kessel-term, and its grid socket
//!     gives the attach snapshot, the label and the mode, a frame with what
//!     the program printed after typed input, and k1 binary frames with
//!     `proto=k1`;
//!   - a login starts as a viewer: its input is denied and never reaches
//!     the program until it asks for claimer mode;
//!   - access that ends closes the socket: a login's revoked session at its
//!     next frame (4013), a stream token's revocation at the 5 s check
//!     (4003);
//!   - the program's exit ends the socket with `child_exit`.
//!
//! Every wait has a deadline that panics with what was received.

use std::sync::Mutex as StdMutex;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;

use k2_core::terminal::grid_wire;
use k2_daemon::test_harness;
use k2_daemon::v2_session_map;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

const OWNER_TOKEN: &str = "kessel-term-sessions-owner-token";
const WAIT: Duration = Duration::from_secs(10);

type WsClient = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// This module's lock under a stub `$HOME` (never the real one), with
/// k2-ptyd's switch off so a session the spawn route marks `survive` is a
/// plain one.
fn lock() -> (k2_core::test_env::SerialGuard, k2_core::test_env::StubHome, k2_core::test_env::EnvVar) {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let home = k2_core::test_env::StubHome::new("kessel-term-sessions");
    let ptyd = k2_core::test_env::EnvVar::set("K2_PTYD", "off");
    (guard, home, ptyd)
}

fn switch(on: bool) {
    k2_core::app_settings::update(serde_json::json!({ "kesselTerm": on })).expect("the switch");
}

async fn http_post(port: u16, path_and_query: &str, body: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.expect("connect");
    let req = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let text = String::from_utf8_lossy(&raw).into_owned();
    text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_else(|| panic!("no header/body split: {text:?}"))
}

async fn spawn_cat(port: u16, agent_name: &str) -> String {
    let body = serde_json::json!({
        "agent_name": agent_name,
        "cwd": std::env::temp_dir().to_string_lossy(),
        "command": k2_core::test_env::pty_idle_program("/bin/cat"),
        "cols": 80,
        "rows": 24,
    })
    .to_string();
    let resp = http_post(port, &format!("/cli/sessions/v2/spawn?token={OWNER_TOKEN}"), &body).await;
    let v: serde_json::Value = serde_json::from_str(&resp).unwrap_or_else(|e| panic!("spawn response not JSON ({e}): {resp}"));
    v["sessionId"].as_str().unwrap_or_else(|| panic!("no sessionId: {resp}")).to_string()
}

async fn close_session(port: u16, session_id: &str) {
    let _ = http_post(
        port,
        &format!("/cli/sessions/v2/close?token={OWNER_TOKEN}"),
        &serde_json::json!({ "session_id": session_id, "force": true }).to_string(),
    )
    .await;
}

fn session(session_id: &str) -> std::sync::Arc<k2_core::terminal::DaemonPtySession> {
    let sid = k2_core::session::SessionId::parse(session_id).expect("session uuid");
    v2_session_map::lookup_by_session_id(&sid).unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"))
}

async fn connect(port: u16, session_id: &str, token: &str, k1: bool) -> WsClient {
    let proto = if k1 { "&proto=k1" } else { "" };
    let url = format!("ws://127.0.0.1:{port}/cli/sessions/grid?session={session_id}&token={token}{proto}");
    tokio_tungstenite::connect_async(&url).await.expect("grid WS connect").0
}

/// The next message that isn't a ping or pong. Panics at the deadline.
async fn next(ws: &mut WsClient, what: &str) -> Message {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => panic!("{what}: nothing came"),
            Ok(None) => panic!("{what}: the socket ended"),
            Ok(Some(Err(e))) => panic!("{what}: {e}"),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
            Ok(Some(Ok(m))) => return m,
        }
    }
}

fn event(m: &Message) -> Option<(String, serde_json::Value)> {
    let Message::Text(t) = m else { return None };
    let v: serde_json::Value = serde_json::from_str(t).unwrap_or_else(|e| panic!("not JSON ({e}): {t}"));
    Some((v["event"].as_str().unwrap_or_else(|| panic!("no event: {t}")).to_string(), v["payload"].clone()))
}

/// Messages until one is the event `name`; returns its payload.
async fn until_event(ws: &mut WsClient, name: &str) -> serde_json::Value {
    let mut seen = Vec::new();
    loop {
        let m = next(ws, &format!("the {name} event (after {seen:?})")).await;
        if let Some((e, payload)) = event(&m) {
            if e == name {
                return payload;
            }
            seen.push(e);
        }
    }
}

fn frame_text(payload: &serde_json::Value) -> String {
    payload.to_string()
}

/// Grid frames until one shows `needle`.
async fn until_text(ws: &mut WsClient, needle: &str) {
    loop {
        let m = next(ws, &format!("a frame with {needle:?}")).await;
        let text = match &m {
            Message::Binary(b) => match grid_wire::decode_frame(b).unwrap_or_else(|e| panic!("k1 frame: {e:?}")) {
                grid_wire::WireFrame::Snapshot(s) => format!("{s:?}"),
                grid_wire::WireFrame::Delta(d) => format!("{d:?}"),
            },
            other => match event(other) {
                Some((e, p)) if e == "snapshot" || e == "delta" => frame_text(&p),
                _ => continue,
            },
        };
        if text.contains(needle) {
            return;
        }
    }
}

async fn send(ws: &mut WsClient, v: serde_json::Value) {
    ws.send(Message::Text(v.to_string())).await.expect("send");
}

/// The close frame's code, reading past everything else.
async fn close_code(ws: &mut WsClient, within: Duration, what: &str) -> u16 {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => panic!("{what}: no close within {within:?}"),
            Ok(Some(Ok(Message::Close(Some(f))))) => return u16::from(f.code),
            Ok(Some(Ok(Message::Close(None)))) => return u16::from(CloseCode::Status),
            Ok(None) => panic!("{what}: the socket ended without a close frame"),
            Ok(Some(Err(e))) => panic!("{what}: {e}"),
            Ok(Some(Ok(_))) => {}
        }
    }
}

/// Switch off (the default): the spawn route starts the classic path.
/// Bite: `Engine::at_start` reads kessel-term while the switch is off.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_a_session_starts_on_the_classic_path() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-off").await;
    assert_eq!(session(&sid).backend_name(), "in-process");
    assert!(session(&sid).kessel_session().is_none());
    close_session(daemon.port, &sid).await;
}

/// Switch on: a plain session runs on kessel-term, and its grid socket
/// speaks the classic wire. Bite: send every session to the classic grid
/// handler (drop the `kessel_ws` branch): it reads the never-fed Term and
/// the typed marker never shows.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_on_a_plain_session_runs_on_kessel_term_with_the_classic_wire() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-on").await;
    assert_eq!(session(&sid).backend_name(), "kessel-term");

    let mut json = connect(daemon.port, &sid, OWNER_TOKEN, false).await;
    let first = next(&mut json, "the attach snapshot").await;
    assert_eq!(event(&first).map(|(e, _)| e).as_deref(), Some("snapshot"), "{first:?}");
    let label = next(&mut json, "the label").await;
    assert_eq!(event(&label).map(|(e, _)| e).as_deref(), Some("label_initial"), "{label:?}");
    let mode = next(&mut json, "the mode").await;
    assert_eq!(event(&mode), Some(("mode".to_string(), serde_json::json!({ "mode": "claimer", "capable": true }))), "{mode:?}");

    let mut k1 = connect(daemon.port, &sid, OWNER_TOKEN, true).await;
    match next(&mut k1, "the k1 attach snapshot").await {
        Message::Binary(b) => assert!(matches!(grid_wire::decode_frame(&b), Ok(grid_wire::WireFrame::Snapshot(_))), "a k1 snapshot"),
        other => panic!("k1 attach: {other:?}"),
    }

    let marker = "kessel-marker-7q";
    send(&mut json, serde_json::json!({ "action": "input", "text": format!("{marker}\r") })).await;
    until_text(&mut json, marker).await;
    until_text(&mut k1, marker).await;
    assert!(session(&sid).visible_text_rows().iter().any(|r| r.contains(marker)), "the program printed it");
    assert!(session(&sid).subscriber_count() >= 2, "both sockets count as viewers");
    drop(k1);
    drop(json);
    close_session(daemon.port, &sid).await;
}

/// A login starts as a viewer (the owner and a stream token as
/// claimers): its input is denied once and never reaches the program until
/// it asks for claimer mode; then it types. Bite: every connection starts
/// as a claimer (`initial_claimer` without the identity check).
#[tokio::test(flavor = "multi_thread")]
async fn a_login_watches_until_it_claims() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-viewer").await;
    k2_core::connect_users::add_user("cleo", "password123").expect("a login");
    k2_core::connect_users::set_role("cleo", k2_core::connect_users::Role::Admin).expect("Admin");
    let login = k2_core::connect_users::create_session("cleo");

    let mut ws = connect(daemon.port, &sid, &login, false).await;
    assert_eq!(until_event(&mut ws, "mode").await, serde_json::json!({ "mode": "viewer", "capable": true }));
    let hidden = "viewer-typed-3k";
    send(&mut ws, serde_json::json!({ "action": "input", "text": format!("{hidden}\r") })).await;
    assert_eq!(until_event(&mut ws, "input_denied").await, serde_json::json!({ "reason": "viewer" }));
    send(&mut ws, serde_json::json!({ "action": "set_mode", "mode": "claimer" })).await;
    assert_eq!(until_event(&mut ws, "mode").await, serde_json::json!({ "mode": "claimer", "capable": true }));
    send(&mut ws, serde_json::json!({ "action": "input", "text": "claimer-typed\r" })).await;
    until_text(&mut ws, "claimer-typed").await;
    assert!(!session(&sid).visible_text_rows().iter().any(|r| r.contains(hidden)), "the viewer's input never reached the program");
    close_session(daemon.port, &sid).await;
}

/// A login whose sessions are revoked is closed at its socket's next
/// frame check (4013), idle or not. Bite: `GridAuth::auth_generation`
/// never moves.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_login_is_closed_at_once() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-revoke").await;
    k2_core::connect_users::add_user("bea", "password123").expect("a login");
    k2_core::connect_users::set_role("bea", k2_core::connect_users::Role::Admin).expect("Admin");
    let admin = k2_core::connect_users::create_session("bea");
    let mut ws = connect(daemon.port, &sid, &admin, false).await;
    assert_eq!(until_event(&mut ws, "mode").await, serde_json::json!({ "mode": "viewer", "capable": true }));
    assert!(k2_core::connect_users::revoke_user_sessions("bea") >= 1);
    assert_eq!(close_code(&mut ws, Duration::from_secs(3), "the revoked login").await, 4013);
    close_session(daemon.port, &sid).await;
}

/// A stream token revoked mid-socket is closed by the 5 s check (4003);
/// until then it drives the session like the owner. Bite: skip the
/// `CheckAuth` tick.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoked_stream_token_is_closed_by_the_check() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-stream").await;
    let id = k2_core::session::SessionId::parse(&sid).expect("uuid");
    let token = k2_daemon::stream_token::mint(&id);
    let mut ws = connect(daemon.port, &sid, &token, false).await;
    assert_eq!(until_event(&mut ws, "mode").await, serde_json::json!({ "mode": "claimer", "capable": true }));
    send(&mut ws, serde_json::json!({ "action": "input", "text": "from-a-stream\r" })).await;
    until_text(&mut ws, "from-a-stream").await;
    k2_daemon::stream_token::revoke_for_session(&id);
    assert_eq!(close_code(&mut ws, Duration::from_secs(8), "the revoked stream token").await, 4003);
    close_session(daemon.port, &sid).await;
}

/// The program's exit ends the socket: `child_exit` with its code, then a
/// close. Bite: drop `Exited` in `kessel_ws::wire_of`.
#[tokio::test(flavor = "multi_thread")]
async fn the_programs_exit_ends_the_socket_with_child_exit() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-exit").await;
    let mut ws = connect(daemon.port, &sid, OWNER_TOKEN, false).await;
    let _ = until_event(&mut ws, "mode").await;
    // Ctrl-D: cat reads end of input and exits 0.
    send(&mut ws, serde_json::json!({ "action": "input", "text": "\u{4}" })).await;
    assert_eq!(until_event(&mut ws, "child_exit").await, serde_json::json!({ "exit_code": 0 }));
    let _ = close_code(&mut ws, WAIT, "the close after child_exit").await;
}

/// The socket answers a client's ping with a pong at once, and echoes a
/// client's close (a clean close handshake), as the classic socket does.
/// Bite: leave the ping to the library's own reply (queued unflushed on a
/// split socket) and break on a close without echoing it.
#[tokio::test(flavor = "multi_thread")]
async fn the_socket_answers_a_ping_and_echoes_a_close() {
    let _g = lock();
    switch(true);
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let sid = spawn_cat(daemon.port, "kt-ping").await;
    let mut ws = connect(daemon.port, &sid, OWNER_TOKEN, false).await;
    let _ = until_event(&mut ws, "mode").await;
    ws.send(Message::Ping(b"are-you-there".to_vec())).await.expect("ping");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => panic!("no pong within 3 s"),
            Ok(Some(Ok(Message::Pong(p)))) => {
                assert_eq!(p, b"are-you-there".to_vec());
                break;
            }
            Ok(Some(Ok(_))) => {}
            Ok(other) => panic!("the socket ended before the pong: {other:?}"),
        }
    }
    let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame { code: CloseCode::Normal, reason: "bye".into() };
    ws.send(Message::Close(Some(frame))).await.expect("close");
    assert_eq!(close_code(&mut ws, Duration::from_secs(3), "the echoed close").await, u16::from(CloseCode::Normal));
    close_session(daemon.port, &sid).await;
}
