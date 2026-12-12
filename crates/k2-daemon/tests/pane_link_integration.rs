//! S1: the `/pane/*` link end to end, a fake pane over a REAL session
//! socket (`cell_server::serve_cell`) in a test daemon
//! (`test_harness::start`).
//!
//! The fake pane is this test process: each session records this process
//! (pid and real start time) as its PTY child, so the peer check passes
//! and every refusal below is the credential's, the run's or the method's.
//! The peer check against real PTY children (a child of the pane, a
//! sibling) runs under k2-ptyd in `pane_link_ptyd_integration.rs`.
//!
//! ISOLATION: one short temp `$HOME` for the whole binary (cell socket
//! paths are capped near 104 bytes), the shared in-memory test database,
//! and a fresh session id per test, so tests never see each other's rows.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::pane::commands;
use k2_core::pane::sessions::{self, PaneState};
use k2_core::session::SessionId;
use k2_daemon::pane_link::death;
use k2_daemon::pane_link::routes::Route;
use k2_daemon::pane_link::sink::{self, HelloInfo, PaneEventSink, PaneSessionRef};
use k2_daemon::{cell_server, cell_uds, session_token, test_harness};
use k5_agent_link::{
    AckRequest, Command, DeliverySource, DeliveryState, Gap, LaunchSpec, Numbered, LINK_SECRET_HEADER,
};
use k5_agent_proto::Event;
use serde_json::{json, Value};

const OWNER_TOKEN: &str = "owner-token-pane-link-s1";
/// The silence window (the setting's default, which the reaper reads).
const WINDOW_MS: i64 = 2 * 60 * 60 * 1000;
const WINDOW: Duration = Duration::from_millis(WINDOW_MS as u64);

// ── the process-wide setup ─────────────────────────────────────────────

struct Setup {
    port: u16,
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"))
}

fn setup() -> &'static Setup {
    static SETUP: OnceLock<Setup> = OnceLock::new();
    SETUP.get_or_init(|| {
        let tmp = k2_core::test_env::short_tmp(format!("k5pl{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join(".k2")).expect("temp HOME");
        std::env::set_var("HOME", &tmp);
        k2_core::test_isolation::assert_isolated_from_prod();
        let _ = k2_core::db::init_for_tests();
        sink::register(Arc::new(Recorder));
        let d = rt().block_on(test_harness::start(OWNER_TOKEN));
        let port = d.port;
        std::mem::forget(d);
        Setup { port }
    })
}

// ── a recording sink (ids, kinds and numbers only) ─────────────────────

fn recorded() -> &'static Mutex<Vec<(String, String, u64)>> {
    static R: OnceLock<Mutex<Vec<(String, String, u64)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Vec::new()))
}

struct Recorder;
impl PaneEventSink for Recorder {
    fn name(&self) -> &'static str {
        "test-recorder"
    }
    fn on_hello(&self, s: &PaneSessionRef<'_>, h: &HelloInfo) {
        recorded().lock().unwrap().push((s.session_id.into(), format!("hello:{}", h.first), 0));
    }
    fn on_event(&self, s: &PaneSessionRef<'_>, e: &Numbered<Event>) {
        recorded().lock().unwrap().push((s.session_id.into(), "event".into(), e.seq));
    }
    fn on_gap(&self, s: &PaneSessionRef<'_>, seq: u64, _gap: &Gap) {
        recorded().lock().unwrap().push((s.session_id.into(), "gap".into(), seq));
    }
    fn on_ack(&self, s: &PaneSessionRef<'_>, a: &AckRequest) {
        recorded().lock().unwrap().push((s.session_id.into(), "ack".into(), a.command_seq));
    }
    fn on_pane_dead(&self, s: &PaneSessionRef<'_>, reason: &str) {
        recorded().lock().unwrap().push((s.session_id.into(), format!("dead:{reason}"), 0));
    }
    fn on_stalled(&self, s: &PaneSessionRef<'_>) {
        recorded().lock().unwrap().push((s.session_id.into(), "stalled".into(), 0));
    }
    fn on_resumed(&self, s: &PaneSessionRef<'_>) {
        recorded().lock().unwrap().push((s.session_id.into(), "resumed".into(), 0));
    }
    fn on_hand_over(&self, s: &PaneSessionRef<'_>, h: &k2_daemon::pane_link::sink::HandOverInfo) {
        let pids = format!("hand_over:{}->{}", h.old_pid.unwrap_or(0), h.new_pid.unwrap_or(0));
        recorded().lock().unwrap().push((s.session_id.into(), pids, 0));
    }
    fn on_takeover_cancelled(&self, s: &PaneSessionRef<'_>) {
        recorded().lock().unwrap().push((s.session_id.into(), "takeover_cancelled".into(), 0));
    }
}

fn seen_by_sinks(sid: &str) -> Vec<(String, u64)> {
    recorded().lock().unwrap().iter().filter(|(s, _, _)| s == sid).map(|(_, k, n)| (k.clone(), *n)).collect()
}

// ── the fake pane ──────────────────────────────────────────────────────

#[derive(Debug)]
struct Resp {
    status: u16,
    body: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("JSON ({e}): {}", self.body))
    }
    fn kind(&self) -> String {
        self.json()["error_kind"].as_str().unwrap_or("").to_owned()
    }
}

fn send(sock: &Path, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Resp {
    let mut s = UnixStream::connect(sock).unwrap_or_else(|e| panic!("connect {}: {e}", sock.display()));
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    s.write_all(head.as_bytes()).expect("write head");
    s.write_all(body).expect("write body");
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or_else(|| panic!("no status line: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_owned()).unwrap_or_default();
    Resp { status, body }
}

/// The whole answer, as bytes.
fn send_raw(sock: &Path, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut s = UnixStream::connect(sock).unwrap_or_else(|e| panic!("connect {}: {e}", sock.display()));
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("timeout");
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("Connection: close\r\n\r\n");
    s.write_all(head.as_bytes()).expect("write head");
    s.write_all(body).expect("write body");
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    raw
}

/// The one answer before the peer check passes, as a caller with no pane
/// session sees it.
fn before_peer_check_bytes(any_sock: &Path) -> Vec<u8> {
    let _ = any_sock;
    let stranger = new_socket_without_pane();
    send_raw(&stranger, "POST", "/pane/hello", &[], b"{}")
}

/// A session socket served by the real cell server for a session that has
/// no pane link at all.
fn new_socket_without_pane() -> PathBuf {
    setup();
    let id = SessionId::new();
    let listener = cell_uds::bind_cell_socket(&id).expect("bind");
    {
        let _g = rt().enter();
        cell_server::serve_cell(id, listener, None);
    }
    cell_uds::cell_socket_path(&id)
}

fn secret(tag: u8) -> String {
    // A fixed, well-formed secret for refusal cases.
    format!("{tag:02x}").repeat(32)
}

struct Pane {
    sid: String,
    sock: PathBuf,
    claim: String,
    secret: String,
    run: String,
}

impl Pane {
    fn hello_with(&self, claim: Option<&str>, secret: &str, run: &str) -> Resp {
        self.hello_at(k5_agent_link::CONTRACT_VERSION, claim, secret, run)
    }

    fn hello_at(&self, version: u32, claim: Option<&str>, secret: &str, run: &str) -> Resp {
        let mut b = json!({
            "contract_version": version,
            "pane_version": "0.0.0-test",
            "pane_run_id": run,
            "link_secret": secret,
        });
        if let Some(c) = claim {
            b["claim"] = json!(c);
        }
        send(&self.sock, "POST", "/pane/hello", &[], b.to_string().as_bytes())
    }

    fn hello(&self) -> Resp {
        self.hello_with(Some(&self.claim), &self.secret, &self.run)
    }

    fn post(&self, path: &str, body: &Value) -> Resp {
        send(&self.sock, "POST", path, &[(LINK_SECRET_HEADER, &self.secret)], body.to_string().as_bytes())
    }

    fn events(&self, events: Value) -> Resp {
        self.post("/pane/events", &json!({ "pane_run_id": self.run, "events": events }))
    }

    fn poll(&self, from: u64, wait: u64) -> Resp {
        let q = format!("/pane/commands?pane_run_id={}&from={from}&wait={wait}", self.run);
        send(&self.sock, "GET", &q, &[(LINK_SECRET_HEADER, &self.secret)], b"")
    }

    fn ack(&self, seq: u64, result: Value) -> Resp {
        self.post("/pane/ack", &json!({ "pane_run_id": self.run, "command_seq": seq, "result": result }))
    }

    fn row(&self) -> sessions::PaneSession {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sessions::get(&conn, &self.sid).unwrap().expect("pane row")
    }
}

fn launch() -> LaunchSpec {
    serde_json::from_value(json!({
        "harness": "grok",
        "protocol_argv": ["grok", "agent", "stdio"],
        "raw_argv": ["grok"],
        "approval_mode": "never",
        "profile": { "no_response_timeout_secs": 120 }
    }))
    .expect("launch spec")
}

fn me() -> i32 {
    std::process::id() as i32
}

/// A session socket served by the real cell server, a minted claim, a
/// stored LaunchSpec, and (when `record`) this process as the PTY child.
fn new_pane(record: bool) -> Pane {
    new_pane_with(record, launch())
}

/// [`new_pane`] with this LaunchSpec stored.
fn new_pane_with(record: bool, spec: LaunchSpec) -> Pane {
    setup();
    let id = SessionId::new();
    let sid = id.to_string();
    let listener = cell_uds::bind_cell_socket(&id).expect("bind the session socket");
    {
        let _g = rt().enter();
        cell_server::serve_cell(id, listener, None);
    }
    let claim = sessions::mint_claim(&sid).expect("mint").as_str().to_owned();
    assert!(sessions::set_launch_spec(&sid, &spec).unwrap());
    if record {
        sessions::record_pty_child(&sid, &claim, me()).expect("record this process as the PTY child");
    }
    // A secret unique to the session: its uuid's 32 hex digits, twice.
    let hex: String = sid.chars().filter(char::is_ascii_hexdigit).collect();
    assert_eq!(hex.len(), 32, "a session id is a uuid");
    Pane { sock: cell_uds::cell_socket_path(&id), claim, secret: hex.repeat(2), run: format!("run-{}", &hex[..12]), sid }
}

fn live_pane() -> Pane {
    let p = new_pane(true);
    let r = p.hello();
    assert_eq!(r.status, 200, "hello: {}", r.body);
    p
}

fn wait_until(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < within, "{what} not within {within:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn agent_message(seq: u64, text: &str) -> Value {
    json!({"seq": seq, "at_ms": 1_767_225_600_000u64 + seq, "body": {
        "kind": "item", "turn_id": "turn-1",
        "item": {"id": format!("turn-1:{seq}"), "status": "completed", "body": {"kind": "agent_message", "text": text}}
    }})
}

// ── the routes ─────────────────────────────────────────────────────────

/// Contract 2 (S8b): a launch with the identity brief and a pane that
/// speaks 1 is refused loudly (403 `ended`, `pane_too_old`), nothing is
/// handed over, and the session ends; at 2 it is served with the brief; a
/// launch with no brief still serves a version 1 pane, asking it to restart.
#[test]
fn a_launch_with_a_brief_refuses_a_version_1_pane_and_serves_version_2() {
    let with_brief = || {
        let mut l = launch();
        l.identity_brief = Some(k5_agent_link::IdentityBrief::new("example cell (this session)"));
        l
    };
    let old = new_pane_with(true, with_brief());
    let r = old.hello_at(1, Some(&old.claim), &old.secret, &old.run);
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.kind(), "ended");
    assert!(r.json()["message"].as_str().unwrap_or("").starts_with(sessions::reason::PANE_TOO_OLD), "{}", r.body);
    assert!(!r.body.contains("example cell") && r.json().get("launch").is_none(), "nothing of the launch: {}", r.body);
    let row = old.row();
    assert_eq!(row.state, PaneState::Dead);
    assert_eq!(row.state_reason.as_deref(), Some(sessions::reason::PANE_TOO_OLD));

    // At 2, the lowest it takes, it is served (asked to restart while the
    // daemon speaks a newer one); at the current version, nothing to ask.
    let two = new_pane_with(true, with_brief());
    let r = two.hello_at(2, Some(&two.claim), &two.secret, &two.run);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["contract_version"], 2);
    assert_eq!(v["restart_requested"], k5_agent_link::CONTRACT_VERSION > 2);
    assert_eq!(v["launch"]["identity_brief"], "example cell (this session)");
    let new = new_pane_with(true, with_brief());
    let r = new.hello_at(k5_agent_link::CONTRACT_VERSION, Some(&new.claim), &new.secret, &new.run);
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert_eq!(v["contract_version"], k5_agent_link::CONTRACT_VERSION);
    assert_eq!(v["restart_requested"], false);
    assert_eq!(v["launch"]["identity_brief"], "example cell (this session)");

    let plain = new_pane(true);
    let r = plain.hello_at(1, Some(&plain.claim), &plain.secret, &plain.run);
    assert_eq!(r.status, 200, "a launch with no brief serves a version 1 pane: {}", r.body);
    let v = r.json();
    assert_eq!(v["contract_version"], 1);
    assert_eq!(v["restart_requested"], true, "asked to restart");
    assert!(v["launch"].get("identity_brief").is_none());
    assert_eq!(plain.row().state, PaneState::Live);
}

#[test]
fn hello_events_poll_and_ack_round_trip() {
    let p = new_pane(true);
    let r = p.hello();
    assert_eq!(r.status, 200, "{}", r.body);
    let hello = r.json();
    assert_eq!(hello["contract_version"], k5_agent_link::CONTRACT_VERSION);
    assert_eq!(hello["last_stored_seq"], 0);
    assert_eq!(hello["next_command_seq"], 1);
    assert_eq!(hello["restart_requested"], false);
    assert_eq!(hello["launch"]["harness"], "grok");
    assert_eq!(p.row().state, PaneState::Live);

    // Events: a turn, an item, an unknown kind, a gap, the turn's end.
    let r = p.events(json!([
        {"seq": 1, "at_ms": 1_767_225_600_000u64, "body": {"kind": "turn_started", "turn_id": "turn-1", "delivery_id": "m_rt"}},
        agent_message(2, "working"),
        {"seq": 3, "at_ms": 1_767_225_600_003u64, "body": {"kind": "sparkle", "turn_id": "turn-1"}},
        {"seq": 7, "at_ms": 1_767_225_600_007u64, "body": {"kind": "gap", "from_seq": 4, "to_seq": 6, "reason": "buffer full"}},
        {"seq": 8, "at_ms": 1_767_225_600_008u64, "body": {"kind": "gap", "from_seq": 9, "to_seq": 5, "reason": "bad"}},
    ]));
    assert_eq!(r.status, 200, "{}", r.body);
    let reply = r.json();
    assert_eq!(reply["stored_through"], 8, "{reply}");
    let rejected: Vec<u64> = reply["rejected"].as_array().unwrap().iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(rejected, [3, 8], "the unknown kind and the bad gap; the rest stored: {reply}");
    let row = p.row();
    assert_eq!(row.last_event_seq, 8);
    assert_eq!(row.turn_in_flight.as_deref(), Some("turn-1"));
    assert_eq!(row.last_event_at_ms, Some(1_767_225_600_002), "the events' own clock");
    assert_eq!(
        seen_by_sinks(&p.sid),
        [("hello:true".to_owned(), 0), ("event".into(), 1), ("event".into(), 2), ("gap".into(), 7)]
    );
    let r = p.events(json!([{"seq": 9, "at_ms": 1u64, "body": {"kind": "turn_ended", "turn_id": "turn-1", "outcome": "ok", "outcome_source": "protocol"}}]));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(p.row().turn_in_flight, None);
    // The session event: the vendor's session id, and the agent is ready.
    assert_eq!(p.row().agent_ready_at, None);
    let r = p.events(json!([{"seq": 10, "at_ms": 2u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1.0.0",
        "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d", "capabilities": {}}}]));
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["rejected"].as_array().unwrap().is_empty(), "{}", r.body);
    let row = p.row();
    assert_eq!(row.vendor_session_id.as_deref(), Some("0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d"));
    assert!(row.agent_ready_at.is_some());

    // A queued command is served by the poll and acked.
    let seq = commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_rt".into(), text: "hi there".into(), source: DeliverySource::Msg })
        .expect("enqueue");
    assert_eq!(seq, 1);
    let r = p.poll(1, 0);
    assert_eq!(r.status, 200, "{}", r.body);
    let cmds = r.json()["commands"].as_array().unwrap().clone();
    assert_eq!(cmds.len(), 1);
    assert_eq!(cmds[0]["seq"], 1);
    assert_eq!(cmds[0]["body"]["kind"], "deliver");
    assert_eq!(cmds[0]["body"]["text"], "hi there");
    let r = p.ack(1, json!({"kind": "accepted", "turn_id": "turn-2"}));
    assert_eq!(r.status, 204, "{}", r.body);
    let st = commands::state("m_rt").unwrap().expect("state");
    assert_eq!(st.state, DeliveryState::Accepted);
    assert!(!st.has_body, "the body is cleared at a terminal state");
    assert!(seen_by_sinks(&p.sid).contains(&("ack".into(), 1)));
    // An ack for a command that was never sent, or doesn't exist.
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    assert_eq!(p.ack(2, json!({"kind": "waiting_in_turn"})).status, 409);
    assert_eq!(p.ack(99, json!({"kind": "waiting_in_turn"})).status, 404);
}

/// A daemon restart (a new accept loop on the same session, the same
/// durable rows) and the pane re-sending what it holds: the same numbers
/// are harmless and `stored_through` is right.
#[test]
fn a_replay_after_a_daemon_restart_is_harmless() {
    let p = live_pane();
    let r = p.events(json!([agent_message(1, "a"), agent_message(2, "b"), agent_message(3, "c")]));
    assert_eq!(r.json()["stored_through"], 3);

    // The new daemon: the socket served again, the pane says hello with no
    // claim and its same secret.
    let id = SessionId::parse(&p.sid).expect("sid");
    let listener = cell_uds::bind_cell_socket(&id).expect("bind again");
    {
        let _g = rt().enter();
        cell_server::serve_cell(id, listener, None);
    }
    let r = p.hello_with(None, &p.secret, &p.run);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["last_stored_seq"], 3);
    let r = p.events(json!([agent_message(1, "a"), agent_message(2, "b"), agent_message(3, "c"), agent_message(4, "d"), agent_message(5, "e")]));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["stored_through"], 5);
    assert_eq!(r.json()["rejected"], json!([]));
    let events: Vec<u64> = seen_by_sinks(&p.sid).into_iter().filter(|(k, _)| k == "event").map(|(_, n)| n).collect();
    assert_eq!(events, [1, 2, 3, 4, 5], "each event reached the sinks once");
}

#[test]
fn a_stale_pane_run_gets_409() {
    let p = live_pane();
    // A newer run of the same pane says hello.
    let r = p.hello_with(None, &p.secret, "run-newer");
    assert_eq!(r.status, 200, "{}", r.body);
    let r = p.events(json!([agent_message(1, "late")]));
    assert_eq!((r.status, r.kind().as_str()), (409, "stale_pane"), "{}", r.body);
    assert_eq!(p.poll(1, 0).status, 409);
    assert_eq!(p.ack(1, json!({"kind": "waiting_in_turn"})).status, 409);
    assert!(seen_by_sinks(&p.sid).iter().all(|(k, _)| k != "event"), "nothing from the stale run was handed on");
}

/// A command sent and never acked: the SAME pane run is served it again
/// only when it polls with `from` at or below it (its reply was lost; it
/// dedups by number); hello never lowers the cursor; a NEW run is never
/// served it, whatever cursor it sends.
#[test]
fn a_sent_command_goes_again_only_to_the_run_it_was_sent_to() {
    let p = live_pane();
    commands::enqueue(&p.sid, &Command::Stop).unwrap();
    let r = p.poll(1, 0);
    assert_eq!(r.json()["commands"].as_array().unwrap().len(), 1);
    // Restart: the same run says hello again. The cursor is not lowered.
    let r = p.hello_with(None, &p.secret, &p.run);
    assert_eq!(r.json()["next_command_seq"], 2);
    // Its reply was lost: the pane's own cursor is still at 1.
    let r = p.poll(1, 0);
    assert_eq!(r.json()["commands"][0]["seq"], 1, "served again to the same run: {}", r.body);
    assert_eq!(p.poll(2, 0).json()["commands"], json!([]), "the run that has it polls past it");

    // A new pane run (a new process): never served what was sent before.
    let r = p.hello_with(None, &p.secret, "run-next-process");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["next_command_seq"], 2);
    let next = Pane { sid: p.sid.clone(), sock: p.sock.clone(), claim: p.claim.clone(), secret: p.secret.clone(), run: "run-next-process".into() };
    for from in [0, 1, 2] {
        let r = next.poll(from, 0);
        assert_eq!(r.json()["commands"], json!([]), "from={from}: {}", r.body);
    }
    let unacked = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        commands::sent_unacked(&conn, &p.sid).unwrap()
    };
    assert_eq!(unacked.iter().map(|c| (c.seq, c.sent_run_id.clone())).collect::<Vec<_>>(), [(1, Some(p.run.clone()))]);
}

/// A pane mid-way through a command (sent, not yet acked) says hello again
/// after a daemon restart: it is not handed the command again; it polls on
/// from its own cursor, past what it received.
#[test]
fn a_same_run_hello_does_not_hand_back_a_command_in_progress() {
    let p = live_pane();
    for _ in 0..3 {
        commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    }
    let r = p.poll(1, 0);
    assert_eq!(r.json()["commands"].as_array().unwrap().len(), 3);
    // Command 1 is acked; 2 and 3 are in progress.
    assert_eq!(p.ack(1, json!({"kind": "accepted"})).status, 204);
    let r = p.hello_with(None, &p.secret, &p.run);
    assert_eq!(r.json()["next_command_seq"], 4, "hello never hands back 2 or 3: {}", r.body);
    assert_eq!(p.poll(4, 0).json()["commands"], json!([]));
    // Only a `from` at or below an unacked command brings it back.
    let r = p.poll(3, 0);
    let seqs: Vec<u64> = r.json()["commands"].as_array().unwrap().iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, [3]);
    // An acked command never comes back, whatever the cursor.
    let r = p.poll(1, 0);
    let seqs: Vec<u64> = r.json()["commands"].as_array().unwrap().iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, [2, 3], "1 was acked");
}

/// A command too large for the link never reaches the pane: the poll's
/// gate fails it (a row written around `enqueue`'s own check).
#[test]
fn a_command_over_the_link_limit_is_failed_not_served() {
    let p = live_pane();
    let big = Command::Deliver {
        delivery_id: "m_huge".into(),
        text: "\"".repeat(k5_agent_link::MAX_DELIVER_BYTES / 2 + 10),
        source: DeliverySource::Msg,
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO pane_commands (session_id, seq, kind, delivery_id, body, queued_at) VALUES (?1, 1, 'deliver', 'm_huge', ?2, 1)",
            rusqlite::params![p.sid, serde_json::to_string(&big).unwrap()],
        )
        .unwrap();
        conn.execute("UPDATE pane_sessions SET next_command_seq = 2 WHERE session_id = ?1", [&p.sid]).unwrap();
    }
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    let r = p.poll(1, 0);
    let served: Vec<u64> = r.json()["commands"].as_array().unwrap().iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(served, [2], "only the command within the limit: {}", r.body);
    let st = commands::state("m_huge").unwrap().expect("row");
    assert_eq!(st.state, DeliveryState::Failed);
    assert!(!st.has_body);
}

/// A store the daemon cannot read is a retry, never "stop for good"; a
/// stored launch that does not parse is a hard error. (This test changes
/// the shared table for a moment: nextest runs it in its own process.)
#[test]
fn a_store_failure_is_a_retry_and_a_bad_launch_is_an_error() {
    assert!(
        std::env::var_os("NEXTEST").is_some(),
        "this test renames the shared pane_sessions table for a moment, so it needs a process of its own: run it \
         under cargo nextest (one process per test), never cargo test (one process for every test)"
    );
    let p = live_pane();
    let q = new_pane(true);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE pane_sessions SET launch_spec = 'not a launch' WHERE session_id = ?1", [&q.sid]).unwrap();
        conn.execute_batch("ALTER TABLE pane_sessions RENAME TO pane_sessions_away").unwrap();
    }
    let r = p.events(json!([agent_message(1, "x")]));
    let h = q.hello();
    let raw = send_raw(&q.sock, "POST", "/pane/hello", &[], b"{}");
    {
        let db = k2_core::db::shared();
        db.lock().execute_batch("ALTER TABLE pane_sessions_away RENAME TO pane_sessions").unwrap();
    }
    assert_eq!((r.status, r.kind().as_str()), (503, "not_ready"), "{}", r.body);
    assert!(r.json()["retry_after_ms"].as_u64().is_some());
    assert_eq!((h.status, h.kind().as_str()), (503, "not_ready"), "{}", h.body);
    // The peer check reads no store, so a store failure is met only
    // after it: a retry, never a refusal.
    let text = String::from_utf8(raw).unwrap();
    assert!(text.starts_with("HTTP/1.1 503 ") && text.contains("\"not_ready\""), "{text}");
    // With the store back: the bad launch is a hard error, not a wait.
    let h = q.hello();
    assert_eq!(h.status, 500, "{}", h.body);
    assert!(!q.row().secret_bound(), "nothing was bound");
    assert_eq!(p.events(json!([agent_message(1, "x")])).status, 200);
}

// ── the long poll ──────────────────────────────────────────────────────

#[test]
fn a_held_poll_blocks_nothing_and_enqueue_wakes_it_at_once() {
    let p = live_pane();
    let sock = p.sock.clone();
    let q = format!("/pane/commands?pane_run_id={}&from=1&wait=20", p.run);
    let secret = p.secret.clone();
    let poll = std::thread::spawn(move || {
        let r = send(&sock, "GET", &q, &[(LINK_SECRET_HEADER, &secret)], b"");
        (r, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(300));

    // A hook call on the same socket while the poll is held answers at once.
    let id = SessionId::parse(&p.sid).unwrap();
    let token = session_token::mint_session_token(
        &id,
        &p.sid,
        session_token::HookPrincipal { workspace_uuid: String::new(), agent_address: "agent-s1".into() },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );
    let body = r#"{"hook_event_name":"Stop"}"#;
    let t = Instant::now();
    let auth = format!("Bearer {token}");
    let pid = me().to_string();
    let hook = send(
        &p.sock,
        "POST",
        "/hook/event",
        &[("Authorization", &auth), ("X-K2-Pane", &p.sid), ("X-K2-Agent-Pid", &pid), ("X-K2-Hook-Source", "claude"), ("X-K2-Hook-Version", "2"), ("Content-Type", "application/json")],
        body.as_bytes(),
    );
    assert_eq!(hook.status, 204, "{}", hook.body);
    assert!(t.elapsed() < Duration::from_secs(2), "a held poll delayed a hook call: {:?}", t.elapsed());
    // A dozen more polls held at once on other sessions still leave the
    // daemon answering (the wait holds no blocking-pool thread).
    let others: Vec<Pane> = (0..12).map(|_| live_pane()).collect();
    let held: Vec<_> = others
        .iter()
        .map(|o| {
            let (sock, secret) = (o.sock.clone(), o.secret.clone());
            let q = format!("/pane/commands?pane_run_id={}&from=1&wait=3", o.run);
            std::thread::spawn(move || send(&sock, "GET", &q, &[(LINK_SECRET_HEADER, &secret)], b"").status)
        })
        .collect();
    std::thread::sleep(Duration::from_millis(200));
    let t = Instant::now();
    assert_eq!(p.events(json!([agent_message(1, "still answering")])).status, 200);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(!poll.is_finished(), "the poll is still held");

    let sent_at = Instant::now();
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    let (r, done) = poll.join().expect("poll thread");
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["commands"][0]["body"]["kind"], "interrupt");
    let woke = done.duration_since(sent_at);
    assert!(woke < Duration::from_millis(100), "enqueue woke the poll after {woke:?}");
    for h in held {
        assert_eq!(h.join().unwrap(), 200);
    }
}

// ── the credential ─────────────────────────────────────────────────────

/// The routes come from the contract's constants: a route added to the
/// contract without a row in `Route::ALL` fails here.
#[test]
fn every_contract_route_is_served_and_covered() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../k5-agent-link/src/lib.rs"))
        .expect("read the contract");
    let in_contract = src.lines().filter(|l| l.trim_start().starts_with("pub const ROUTE_")).count();
    assert_eq!(in_contract, Route::ALL.len(), "a contract route is missing from Route::ALL");
    for path in [k5_agent_link::ROUTE_HELLO, k5_agent_link::ROUTE_EVENTS, k5_agent_link::ROUTE_COMMANDS, k5_agent_link::ROUTE_ACK] {
        assert!(Route::ALL.iter().any(|r| r.path() == path), "{path}");
    }
}

/// One refusal case: what it is, the target, the headers.
type Case<'a> = (&'a str, String, Vec<(&'a str, &'a str)>);

/// Nothing in the `/pane/*` branch is reachable unauthenticated: for every
/// route and both methods, no link credential, a wrong one, the session's
/// hook token, and the hook token beside the right secret are refused.
#[test]
fn every_route_and_method_refuses_without_the_link_secret() {
    let p = live_pane();
    commands::enqueue(&p.sid, &Command::Stop).unwrap();
    let id = SessionId::parse(&p.sid).unwrap();
    let token = session_token::mint_session_token(
        &id,
        &p.sid,
        session_token::HookPrincipal { workspace_uuid: String::new(), agent_address: "agent-s1".into() },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );
    let bearer = format!("Bearer {token}");
    let wrong = secret(0xee);
    let body = json!({"pane_run_id": p.run, "events": [agent_message(1, "x")], "command_seq": 1, "result": {"kind": "waiting_in_turn"}})
        .to_string();
    let mut checked = 0;
    for route in Route::ALL {
        for method in ["GET", "POST"] {
            if route == Route::Hello && method == "POST" {
                continue; // hello authenticates by its body: below.
            }
            let target = if route == Route::Commands {
                format!("{}?pane_run_id={}&from=1&wait=0", route.path(), p.run)
            } else {
                route.path().to_owned()
            };
            let token_q = format!("{target}{}token={token}", if target.contains('?') { "&" } else { "?" });
            let cases: [Case<'_>; 5] = [
                ("no credential", target.clone(), vec![]),
                ("a wrong secret", target.clone(), vec![(LINK_SECRET_HEADER, wrong.as_str())]),
                ("the hook token", target.clone(), vec![("Authorization", bearer.as_str())]),
                ("the hook token in the query", token_q.clone(), vec![]),
                ("the hook token beside the right secret", target.clone(), vec![("Authorization", bearer.as_str()), (LINK_SECRET_HEADER, p.secret.as_str())]),
            ];
            for (what, target, headers) in cases {
                let r = send(&p.sock, method, &target, &headers, body.as_bytes());
                assert_eq!(r.status, 403, "{method} {} with {what}: {}", route.path(), r.body);
                assert_eq!(r.kind(), "claim_spent", "{method} {} with {what}", route.path());
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 35);
    // Nothing got through: no event stored, the command never sent.
    assert_eq!(p.row().last_event_seq, 0);
    assert_eq!(p.row().state, PaneState::Live);
    let db = k2_core::db::shared();
    assert_eq!(commands::get(&db.lock(), &p.sid, 1).unwrap().unwrap().sent_at, None);

    // Hello is refused the same way with no claim, a wrong claim, or the
    // hook token, and binds nothing.
    let fresh = new_pane(true);
    for (what, claim) in [("no claim", None), ("a wrong claim", Some("0".repeat(64)))] {
        let r = fresh.hello_with(claim.as_deref(), &fresh.secret, &fresh.run);
        assert_eq!((r.status, r.kind().as_str()), (403, "claim_spent"), "hello with {what}: {}", r.body);
    }
    let b = json!({"contract_version": 1, "pane_version": "t", "pane_run_id": fresh.run, "claim": fresh.claim, "link_secret": fresh.secret});
    let r = send(&fresh.sock, "POST", "/pane/hello", &[("Authorization", &bearer)], b.to_string().as_bytes());
    assert_eq!((r.status, r.kind().as_str()), (403, "claim_spent"), "hello with the hook token: {}", r.body);
    let row = fresh.row();
    assert!(!row.secret_bound() && row.claim_live(), "nothing was bound");
    // A spent claim: the real hello binds; the same claim with another
    // secret is refused and fails the session, which then answers `ended`
    // (a_second_redemption_with_another_secret_fails_the_session_and_a_retry_succeeds).
    assert_eq!(fresh.hello().status, 200);
    let r = fresh.hello_with(Some(&fresh.claim), &secret(0xab), &fresh.run);
    assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "{}", r.body);
    assert_eq!(fresh.row().state_reason.as_deref(), Some("claim_spent"));
}

#[test]
fn a_second_redemption_with_another_secret_fails_the_session_and_a_retry_succeeds() {
    let p = new_pane(true);
    assert_eq!(p.hello().status, 200);
    let r = p.hello();
    assert_eq!(r.status, 200, "a retried hello with the same secret: {}", r.body);
    assert_eq!(seen_by_sinks(&p.sid), [("hello:true".into(), 0), ("hello:false".into(), 0)]);

    let r = p.hello_with(Some(&p.claim), &secret(0x99), "run-thief");
    assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "{}", r.body);
    let row = p.row();
    assert_eq!(row.state, PaneState::Dead);
    assert_eq!(row.state_reason.as_deref(), Some("claim_spent"));
    assert!(seen_by_sinks(&p.sid).contains(&("dead:claim_spent".into(), 0)));
    // The pane is alive on a dead session: it still passes the
    // peer check and is told the session ended, so it ends its agent.
    for r in [p.events(json!([agent_message(1, "x")])), p.hello(), p.poll(1, 0)] {
        assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "{}", r.body);
    }
    assert_eq!(p.row().last_event_seq, 0);
}

/// A pane cannot post events for another session.
#[test]
fn events_for_another_session_are_refused() {
    let a = live_pane();
    let b = live_pane();
    let as_a_on_b = Pane { sid: b.sid.clone(), sock: b.sock.clone(), claim: a.claim.clone(), secret: a.secret.clone(), run: b.run.clone() };
    let r = as_a_on_b.events(json!([agent_message(1, "for b")]));
    assert_eq!((r.status, r.kind().as_str()), (403, "claim_spent"), "{}", r.body);
    let r = as_a_on_b.ack(1, json!({"kind": "waiting_in_turn"}));
    assert_eq!(r.status, 403);
    assert_eq!(b.row().last_event_seq, 0);
    assert_eq!(b.row().state, PaneState::Live);
}

/// Every mutating route answers 405 to a GET (and the poll to a
/// POST), with a valid credential.
#[test]
fn mutating_routes_answer_405_to_get() {
    let p = live_pane();
    for path in ["/pane/hello", "/pane/events", "/pane/ack"] {
        let r = send(&p.sock, "GET", path, &[(LINK_SECRET_HEADER, &p.secret)], b"");
        assert_eq!(r.status, 405, "GET {path}: {}", r.body);
    }
    let q = format!("/pane/commands?pane_run_id={}&from=1&wait=0", p.run);
    assert_eq!(send(&p.sock, "POST", &q, &[(LINK_SECRET_HEADER, &p.secret)], b"").status, 405);
    // Every other method, and a lowercase `post` (methods are case-sensitive).
    for method in ["PUT", "DELETE", "HEAD", "post"] {
        for route in Route::ALL {
            let target = if route == Route::Commands { q.clone() } else { route.path().to_owned() };
            let r = send(&p.sock, method, &target, &[(LINK_SECRET_HEADER, &p.secret)], b"");
            assert_eq!(r.status, 405, "{method} {}: {}", route.path(), r.body);
        }
    }
    assert_eq!(p.row().last_event_seq, 0, "nothing was handled");
    assert_eq!(send(&p.sock, "GET", "/pane/nope", &[(LINK_SECRET_HEADER, &p.secret)], b"").status, 404);
}

/// A recycled pid, simulated by a start-time mismatch, is refused.
#[test]
fn a_recycled_pid_is_refused() {
    let p = new_pane(false);
    let real = {
        use k2_core::agent_hooks::owner::ProcessTable;
        k2_core::proc_ancestry::LiveProcessTable.info(me()).expect("this process").start_time
    };
    let db = k2_core::db::shared();
    sessions::record_pty_in(
        &db.lock(),
        &p.sid,
        k2_core::agent_hooks::owner::ProcKey { pid: me(), start_time: real + 1 },
        k2_core::pane::now_ms(),
    )
    .unwrap();
    let r = p.hello();
    // Refused with the one answer every caller gets before the peer check.
    assert_eq!(send_raw(&p.sock, "POST", "/pane/hello", &[], b"{}"), before_peer_check_bytes(&p.sock));
    assert_eq!((r.status, r.kind().as_str()), (503, "not_ready"), "{}", r.body);
    assert!(!p.row().secret_bound());
}

#[test]
fn hello_before_the_pid_is_stored_is_told_to_retry() {
    let p = new_pane(false);
    let r = p.hello();
    assert_eq!((r.status, r.kind().as_str()), (503, "not_ready"), "{}", r.body);
    assert!(r.json()["retry_after_ms"].as_u64().is_some_and(|ms| ms > 0 && ms < 5_000), "{}", r.body);
    assert!(p.row().claim_live(), "the claim is still good");
    sessions::record_pty_child(&p.sid, &p.claim, me()).unwrap();
    assert_eq!(p.hello().status, 200);
}

/// A claim used after the PTY exited is refused: for the claim's reason,
/// since the peer check passes here.
#[test]
fn a_claim_used_after_pty_exit_is_refused() {
    let p = new_pane(true);
    k2_daemon::pane_link::on_pty_exit(p.sid.clone(), p.row().pty);
    wait_until("the PTY exit is recorded", Duration::from_secs(5), || p.row().state == PaneState::Dead);
    let row = p.row();
    assert_eq!(row.state_reason.as_deref(), Some("pty_exited"));
    assert!(row.claim_voided_at.is_some());
    // The session is dead and its recorded child forgotten: whoever
    // presents the claim gets the answer before the peer check, and nothing
    // is bound.
    let r = p.hello();
    assert_eq!((r.status, r.kind().as_str()), (503, "not_ready"), "{}", r.body);
    assert_eq!(send_raw(&p.sock, "POST", "/pane/hello", &[], b"{}"), before_peer_check_bytes(&p.sock));
    let row = p.row();
    assert!(!row.secret_bound() && row.state == PaneState::Dead);
    let db = k2_core::db::shared();
    let refused = sessions::redeem(&db.lock(), &p.sid, Some(&p.claim), &p.secret, &k5_agent_link::PaneRunId::new("run-late").unwrap(), 1, k2_core::pane::now_ms()).unwrap();
    assert_eq!(refused, sessions::Redeemed::Refused(sessions::RedeemRefusal::Dead), "the claim itself is void");
    assert!(seen_by_sinks(&p.sid).contains(&("dead:pty_exited".into(), 0)));
}

// Needs opt-level >= 1 (the workspace's dev profile): at opt-level 0 the TCP dispatcher's future overflows a 2 MiB tokio worker stack.
/// `/pane/*` exists only on the session socket: the TCP port serves no
/// such route (a POST is not allowed there at all, a GET is not found),
/// even for the owner token.
#[test]
fn the_tcp_port_has_no_pane_routes() {
    let port = setup().port;
    let ask = |method: &str, target: &str| -> (u16, String) {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let head = format!("{method} {target} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
        s.write_all(head.as_bytes()).unwrap();
        let mut raw = String::new();
        let _ = s.read_to_string(&mut raw);
        let status: u16 = raw.split_whitespace().nth(1).and_then(|c| c.parse().ok()).expect("status");
        (status, raw)
    };
    for route in Route::ALL {
        let target = format!("{}?token={OWNER_TOKEN}&pane_run_id=run-x&from=1&wait=0", route.path());
        let (post, raw_post) = ask("POST", &target);
        assert_eq!(post, 405, "POST {} on TCP: {raw_post}", route.path());
        let (get, raw_get) = ask("GET", &target);
        assert_eq!(get, 404, "GET {} on TCP: {raw_get}", route.path());
        for raw in [raw_post, raw_get] {
            assert!(!raw.contains("next_command_seq") && !raw.contains("stored_through") && !raw.contains("commands\""), "{raw}");
        }
    }
}

// ── pane death ─────────────────────────────────────────────────────────

fn table() -> k2_core::proc_ancestry::LiveProcessTable {
    k2_core::proc_ancestry::LiveProcessTable
}

/// No poll for 45 s with the PTY child alive: stalled, not dead. Nothing
/// is failed, voided or forgotten; the pane's next call makes it live again
/// and the agent was never interrupted.
#[test]
fn no_poll_for_45_seconds_stalls_a_live_pane_and_its_next_call_revives_it() {
    let p = live_pane();
    // The agent is ready (its `session` event), so a delivery waits as
    // `queued`, not `starting`; then a turn runs.
    let r = p.events(json!([
        {"seq": 1, "at_ms": 1u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1",
            "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": "1b2c3d4e-5f6a-4b7c-8d9e-0f1a2b3c4d5e", "capabilities": {}}},
        {"seq": 2, "at_ms": 2u64, "body": {"kind": "turn_started", "turn_id": "turn-x"}}
    ]));
    assert_eq!(r.status, 200, "{}", r.body);
    commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_stall".into(), text: "keep me".into(), source: DeliverySource::Thread }).unwrap();
    let now = Instant::now();
    let boot = now - Duration::from_secs(3600);
    death::note_seen_at(&p.sid, now - Duration::from_secs(40));
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), None, "40 s is not yet stalled");
    death::note_seen_at(&p.sid, now - Duration::from_secs(46));
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), Some("stalled"));
    let row = p.row();
    assert_eq!(row.state, PaneState::Stalled);
    assert!(row.claim_voided_at.is_some(), "voided at hello, as always");
    assert_eq!(row.turn_in_flight.as_deref(), Some("turn-x"), "the turn goes on");
    let st = commands::state("m_stall").unwrap().unwrap();
    assert_eq!((st.state, st.has_body), (DeliveryState::Queued, true), "nothing failed");
    assert!(seen_by_sinks(&p.sid).contains(&("stalled".into(), 0)));
    assert!(!seen_by_sinks(&p.sid).iter().any(|(k, _)| k.starts_with("dead:")));
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), None, "stalled once");

    // The pane's next call: live again, and served what waited.
    let r = p.poll(1, 0);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["commands"][0]["body"]["delivery_id"], "m_stall");
    assert_eq!(p.row().state, PaneState::Live);
    assert!(seen_by_sinks(&p.sid).contains(&("resumed".into(), 0)));
}

/// `end_session`, the one deliberate end: the claim is void, open commands
/// fail, the reason is recorded, and the live pane's next call is 403
/// `ended` (it ends its agent).
#[test]
fn end_session_ends_it_and_the_pane_is_told_ended() {
    let p = live_pane();
    commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_end".into(), text: "words".into(), source: DeliverySource::Thread }).unwrap();
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(true));
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(false), "once");
    let row = p.row();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("stopped")));
    let st = commands::state("m_end").unwrap().unwrap();
    assert_eq!((st.state, st.has_body), (DeliveryState::Failed, false));
    assert!(seen_by_sinks(&p.sid).contains(&("dead:stopped".into(), 0)));
    for r in [p.poll(1, 0), p.events(json!([agent_message(1, "x")])), p.ack(1, json!({"kind": "waiting_in_turn"})), p.hello()] {
        assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "{}", r.body);
    }
}

/// A session the watchdog ended while its pane lives (the watchdog's
/// own call, `report_death` with the recorded child) keeps the child in
/// the cache, also across a daemon start's load: the pane's next request
/// passes the peer check and is told 403 `ended`, never 503 (which it
/// would retry for ever). The pane exiting on it is in
/// `pane_s2a_pty_integration.rs`.
#[test]
fn a_watchdog_dead_session_answers_its_live_pane_ended_never_not_ready() {
    let p = live_pane();
    let child = p.row().pty;
    assert_eq!(death::report_death(&p.sid, sessions::reason::NO_POLL, death::Which::Child(child)), Ok(true));
    assert_eq!(p.row().state, PaneState::Dead);
    // A daemon start: an empty cache, the dead row loaded, its live child kept.
    sessions::pty_cache::forget_for_tests(&p.sid);
    assert!(sessions::pty_cache::children(&p.sid).is_empty(), "nothing cached before the load");
    {
        let db = k2_core::db::shared();
        sessions::load_pty_cache(&db.lock()).expect("load");
    }
    sessions::pty_cache::forget_gone(&table());
    assert_eq!(sessions::pty_cache::children(&p.sid), child.into_iter().collect::<Vec<_>>(), "the live child stays");
    for r in [p.poll(1, 0), p.events(json!([agent_message(1, "x")])), p.ack(1, json!({"kind": "waiting_in_turn"})), p.hello()] {
        assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "{}", r.body);
    }
}

/// `end_session`'s failure is never discarded. The store refuses the
/// end (a test trigger), and the daemon's log names the session and the
/// reason (never content), so a pane that was not told it ended shows.
#[test]
fn an_end_session_that_fails_is_logged_with_the_session_and_the_reason() {
    let p = live_pane();
    {
        let db = k2_core::db::shared();
        db.lock()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER k5_test_refuse_end BEFORE UPDATE OF state ON pane_sessions \
                 WHEN NEW.session_id = '{}' AND NEW.state = 'dead' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
                p.sid
            ))
            .expect("the test trigger");
    }
    let log_path = std::env::temp_dir().join(format!("k5pl-endlog-{}.txt", std::process::id()));
    let log = std::fs::File::create(&log_path).expect("log file");
    // SAFETY: plain fd duplication; restored below.
    let saved = unsafe { libc::dup(2) };
    assert!(saved >= 0);
    assert!(unsafe { libc::dup2(std::os::unix::io::AsRawFd::as_raw_fd(&log), 2) } >= 0);
    let ended = k2_daemon::pane_link::end_session(&p.sid, "stopped");
    // Restore stderr before any assertion can panic.
    unsafe {
        libc::dup2(saved, 2);
        libc::close(saved);
    }
    drop(log);
    let text = std::fs::read_to_string(&log_path).expect("read log");
    let _ = std::fs::remove_file(&log_path);
    assert!(matches!(ended, Err(k2_daemon::pane_link::EndFailed::Store(_))), "{ended:?}");
    let line = format!("session={}: could not end the pane session (stopped)", p.sid);
    assert!(text.contains(&line) && text.contains("its pane was not told it ended"), "the failure is logged:\n{text}");
    assert!(!text.contains(&p.secret) && !text.contains(&p.claim), "a credential reached the log");
    assert_eq!(p.row().state, PaneState::Live, "nothing changed");
    {
        let db = k2_core::db::shared();
        db.lock().execute_batch("DROP TRIGGER k5_test_refuse_end;").expect("drop the trigger");
    }
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(true), "it ends once the store takes it");
}

#[test]
fn a_daemon_restart_does_not_kill_a_pane_that_polls_within_the_grace() {
    let p = live_pane();
    let now = Instant::now();
    // A new daemon: it has seen nobody yet.
    death::forget_seen(&p.sid);
    assert_eq!(death::check_session(&p.sid, now, now - Duration::from_secs(240), &table()), None, "4 minutes in: waiting");
    // The pane polls within the grace; from then on its own clock runs.
    assert_eq!(p.poll(1, 0).status, 200);
    assert_eq!(death::check_session(&p.sid, Instant::now(), now - Duration::from_secs(600), &table()), None);
    assert_eq!(p.row().state, PaneState::Live);
    // A pane that never polls stalls once the grace is over (never dies).
    let q = live_pane();
    death::forget_seen(&q.sid);
    assert_eq!(death::check_session(&q.sid, now, now - Duration::from_secs(301), &table()), Some("stalled"));
    assert_eq!(q.row().state, PaneState::Stalled);
}

/// Leaving raw mode: the `raw_closed` request itself refreshes the pane's
/// last-seen time, so the watchdog does not judge it by a poll from before
/// raw mode.
#[test]
fn a_pane_leaving_raw_mode_survives_the_next_watchdog_passes() {
    let p = live_pane();
    assert_eq!(p.events(json!([{"seq": 1, "at_ms": 5u64, "body": {"kind": "raw_open"}}])).status, 200);
    assert_eq!(p.row().state, PaneState::Raw);
    // A long raw spell with no polls.
    let boot = Instant::now() - Duration::from_secs(7200);
    death::note_seen_at(&p.sid, Instant::now() - Duration::from_secs(3600));
    assert_eq!(death::check_session(&p.sid, Instant::now(), boot, &table()), None, "raw: no poll clock");
    assert_eq!(p.events(json!([{"seq": 2, "at_ms": 6u64, "body": {"kind": "raw_closed"}}])).status, 200);
    assert_eq!(p.row().state, PaneState::Live);
    for later in [0, 5, 10, 40] {
        let at = Instant::now() + Duration::from_secs(later);
        assert_eq!(death::check_session(&p.sid, at, boot, &table()), None, "{later} s after raw_closed");
    }
    assert_eq!(p.row().state, PaneState::Live);
}

#[test]
fn a_raw_session_has_no_poll_clock_and_pty_exit_kills_either() {
    let p = live_pane();
    let r = p.events(json!([{"seq": 1, "at_ms": 5u64, "body": {"kind": "raw_open"}}]));
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(p.row().state, PaneState::Raw);
    let now = Instant::now();
    death::note_seen_at(&p.sid, now - Duration::from_secs(3600));
    assert_eq!(death::check_session(&p.sid, now, now - Duration::from_secs(7200), &table()), None);
    k2_daemon::pane_link::on_pty_exit(p.sid.clone(), p.row().pty);
    wait_until("raw session dead", Duration::from_secs(5), || p.row().state == PaneState::Dead);

    let live = live_pane();
    k2_daemon::pane_link::on_pty_exit(live.sid.clone(), live.row().pty);
    wait_until("live session dead", Duration::from_secs(5), || live.row().state == PaneState::Dead);
    assert_eq!(live.row().state_reason.as_deref(), Some("pty_exited"));
}

/// The watchdog also sees a recorded PTY child that is gone (it exited
/// while no daemon was watching).
#[test]
fn a_recorded_pty_child_that_is_gone_is_dead() {
    let p = new_pane(false);
    let (prog, args) = k2_core::test_env::sleep_command(30);
    let mut child = std::process::Command::new(prog).args(args).spawn().expect("spawn a child");
    let pid = child.id() as i32;
    let db = k2_core::db::shared();
    let start = {
        use k2_core::agent_hooks::owner::ProcessTable;
        table().info(pid).expect("the child's process info").start_time
    };
    sessions::record_pty_in(&db.lock(), &p.sid, k2_core::agent_hooks::owner::ProcKey { pid, start_time: start }, k2_core::pane::now_ms())
        .unwrap();
    let now = Instant::now();
    assert_eq!(death::check_session(&p.sid, now, now, &table()), None, "alive: not dead");
    child.kill().expect("kill");
    child.wait().expect("reap");
    let now = Instant::now();
    assert_eq!(death::check_session(&p.sid, now, now, &table()), Some("pty_exited"));
}

// ── no bodies in logs or on the bus ────────────────────────────────────

#[test]
fn an_events_batch_never_puts_its_content_in_the_log_or_on_the_bus() {
    const CANARY: &str = "CANARY-pane-7d1e0b-never-logged";
    setup();
    // The bus: capture every hook-plane frame from here on.
    struct Bus;
    impl k2_core::agent_hooks::AgentHookEventSink for Bus {
        fn emit(&self, event: k2_core::agent_hooks::HookEvent, payload: Value) {
            bus().lock().unwrap().push(format!("{} {payload}", event.event_name()));
        }
    }
    fn bus() -> &'static Mutex<Vec<String>> {
        static B: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        B.get_or_init(|| Mutex::new(Vec::new()))
    }
    k2_core::agent_hooks::set_sink(Box::new(Bus));

    // The log: the daemon writes it to stderr; send stderr to a file.
    let log_path = std::env::temp_dir().join(format!("k5pl-log-{}.txt", std::process::id()));
    let log = std::fs::File::create(&log_path).expect("log file");
    // SAFETY: plain fd duplication; restored below.
    let saved = unsafe { libc::dup(2) };
    assert!(saved >= 0);
    assert!(unsafe { libc::dup2(std::os::unix::io::AsRawFd::as_raw_fd(&log), 2) } >= 0);

    let p = new_pane(true);
    let hello = json!({"contract_version": 1, "pane_version": CANARY, "pane_run_id": p.run, "claim": p.claim, "link_secret": p.secret});
    let h = send(&p.sock, "POST", "/pane/hello", &[], hello.to_string().as_bytes());
    let r = p.events(json!([
        agent_message(1, CANARY),
        {"seq": 2, "at_ms": 2u64, "body": {"kind": "item_delta", "item_id": "turn-1:9", "turn_id": "turn-1", "field": "output", "offset": 0, "text": CANARY}},
        {"seq": 3, "at_ms": 3u64, "body": {"kind": CANARY}},
        {"seq": 4, "at_ms": 4u64, "body": {"kind": "turn_started", "turn_id": 7, "delivery_id": CANARY}},
        {"seq": 5, "at_ms": 5u64, "body": {"kind": "error", "error_kind": "internal", "message": CANARY}},
    ]));
    commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_canary".into(), text: CANARY.into(), source: DeliverySource::Thread }).unwrap();
    let polled = p.poll(1, 0);
    let acked = p.ack(1, json!({"kind": "refused", "reason": CANARY}));
    let bad = send(&p.sock, "POST", "/pane/events", &[(LINK_SECRET_HEADER, &p.secret)], format!("{{\"x\": \"{CANARY}").as_bytes());

    // Restore stderr before any assertion can panic.
    unsafe {
        libc::dup2(saved, 2);
        libc::close(saved);
    }
    drop(log);
    assert_eq!(h.status, 200, "{}", h.body);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(polled.status, 200);
    assert_eq!(acked.status, 204);
    assert_eq!(bad.status, 400);
    assert!(!r.body.contains(CANARY), "a rejected reason quoted the element: {}", r.body);
    assert!(!bad.body.contains(CANARY), "{}", bad.body);
    let text = std::fs::read_to_string(&log_path).expect("read log");
    let _ = std::fs::remove_file(&log_path);
    assert!(text.contains(&format!("session={}: events", p.sid)), "the log capture saw the handler's line:\n{text}");
    assert!(!text.contains(CANARY), "the canary reached the daemon log:\n{text}");
    assert!(!text.contains(&p.secret) && !text.contains(&p.claim), "a credential reached the log");
    for frame in bus().lock().unwrap().iter() {
        assert!(!frame.contains(CANARY), "the canary reached the bus: {frame}");
    }
}

// ── before the peer check, and how sessions end ─────────────────────────────────────

/// Before the peer check passes, a session that is not a pane session,
/// a pane session whose child is not recorded yet, and a caller that is not
/// the recorded child all get the same bytes.
#[test]
fn every_refusal_before_the_peer_check_is_the_same_bytes() {
    let no_pane = new_socket_without_pane();
    let unrecorded = new_pane(false);
    let other_peer = new_pane(false);
    let (prog, args) = k2_core::test_env::sleep_command(30);
    let mut child = std::process::Command::new(prog).args(args).spawn().expect("a process that is not us");
    sessions::record_pty_child(&other_peer.sid, &other_peer.claim, child.id() as i32).expect("record another process as the child");

    for route in Route::ALL {
        for method in ["GET", "POST"] {
            let target = if route == Route::Commands { "/pane/commands?pane_run_id=run-x&from=1&wait=0" } else { route.path() };
            let hello = json!({"contract_version": 1, "pane_version": "t", "pane_run_id": "run-x", "link_secret": secret(0x11)}).to_string();
            let a = send_raw(&no_pane, method, target, &[], hello.as_bytes());
            let b = send_raw(&unrecorded.sock, method, target, &[(LINK_SECRET_HEADER, &unrecorded.secret)], hello.as_bytes());
            let c = send_raw(&other_peer.sock, method, target, &[("Authorization", "Bearer x.y")], hello.as_bytes());
            assert_eq!(a, b, "{method} {target}: no pane session vs not recorded");
            assert_eq!(a, c, "{method} {target}: no pane session vs another process");
        }
    }
    let text = String::from_utf8(send_raw(&no_pane, "POST", "/pane/hello", &[], b"{}")).unwrap();
    assert!(text.starts_with("HTTP/1.1 503 "), "{text}");
    assert!(text.contains("\"not_ready\"") && text.contains("retry_after_ms"), "{text}");
    // A stream of requests from a process that is not the pane never reads
    // the store: the peer check is memory and the process table only.
    let before = (
        k2_daemon::pane_link::routes::store_reads_for_tests(&other_peer.sid),
        k2_daemon::pane_link::routes::store_reads_for_tests(&unrecorded.sid),
    );
    for _ in 0..50 {
        let _ = send_raw(&other_peer.sock, "POST", "/pane/events", &[(LINK_SECRET_HEADER, &other_peer.secret)], b"{}");
        let _ = send_raw(&unrecorded.sock, "GET", "/pane/commands?pane_run_id=r&from=1&wait=0", &[], b"");
    }
    assert_eq!(before, (0, 0), "no store read before the peer check, even across the routes above");
    assert_eq!(k2_daemon::pane_link::routes::store_reads_for_tests(&other_peer.sid), 0);
    assert_eq!(k2_daemon::pane_link::routes::store_reads_for_tests(&unrecorded.sid), 0);
    let _ = child.kill();
    let _ = child.wait();
    assert!(!other_peer.row().secret_bound() && !unrecorded.row().secret_bound());
}

/// A hook route still works with a slow body: the head timeout ends once
/// the head is read (only a `/pane/` body has its own).
#[test]
fn a_hook_call_with_a_slow_body_still_works() {
    let p = live_pane();
    let id = SessionId::parse(&p.sid).unwrap();
    let token = session_token::mint_session_token(
        &id,
        &p.sid,
        session_token::HookPrincipal { workspace_uuid: String::new(), agent_address: "agent-s1".into() },
        session_token::CredMode::ApiKey,
        session_token::Provider::Anthropic,
    );
    let body = br#"{"hook_event_name":"Stop"}"#;
    let mut s = UnixStream::connect(&p.sock).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let head = format!(
        "POST /hook/event HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nX-K2-Pane: {}\r\n\
         X-K2-Agent-Pid: {}\r\nX-K2-Hook-Source: claude\r\nX-K2-Hook-Version: 2\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        p.sid,
        me(),
        body.len()
    );
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(&body[..5]).unwrap();
    // Longer than the 10 s head timeout, all of it in the body.
    std::thread::sleep(Duration::from_secs(12));
    s.write_all(&body[5..]).unwrap();
    let mut raw = String::new();
    let _ = s.read_to_string(&mut raw);
    assert!(raw.starts_with("HTTP/1.1 204"), "{raw:?}");
}

/// A repeated poll query key or a repeated link header is 400.
#[test]
fn a_repeated_query_key_or_link_header_is_400() {
    let p = live_pane();
    for q in [
        format!("/pane/commands?pane_run_id={0}&pane_run_id={0}&from=1&wait=0", p.run),
        format!("/pane/commands?pane_run_id={}&from=1&from=1&wait=0", p.run),
        format!("/pane/commands?pane_run_id={}&from=1&wait=0&wait=0", p.run),
    ] {
        let r = send(&p.sock, "GET", &q, &[(LINK_SECRET_HEADER, &p.secret)], b"");
        assert_eq!(r.status, 400, "{q}: {}", r.body);
    }
    let body = json!({"pane_run_id": p.run, "events": [agent_message(1, "x")]}).to_string();
    let r = send(&p.sock, "POST", "/pane/events", &[(LINK_SECRET_HEADER, &p.secret), (LINK_SECRET_HEADER, &p.secret)], body.as_bytes());
    assert_eq!(r.status, 400, "{}", r.body);
    assert_eq!(p.row().last_event_seq, 0);
}

/// A request head that never finishes is cut off.
#[test]
fn a_head_that_never_finishes_is_cut_off() {
    let p = live_pane();
    let mut s = UnixStream::connect(&p.sock).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(b"POST /pane/events HTTP/1.1\r\nHost: localhost\r\n").unwrap();
    let t = Instant::now();
    let mut raw = String::new();
    let _ = s.read_to_string(&mut raw);
    assert!(raw.starts_with("HTTP/1.1 408"), "{raw:?}");
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}

/// A late exit of the old PTY child leaves a re-minted session alone.
#[test]
fn a_late_exit_of_the_old_child_leaves_a_re_minted_session_alone() {
    // A session ended, then re-minted for a new spawn: the old child's late
    // exit changes nothing.
    let p = live_pane();
    let old = p.row().pty;
    assert!(old.is_some());
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(true));
    sessions::mint_claim(&p.sid).expect("re-mint");
    k2_daemon::pane_link::on_pty_exit(p.sid.clone(), old);
    let row = p.row();
    assert_eq!(row.state, PaneState::Starting, "the old child's exit did not kill the new spawn");
    assert!(row.claim_live());
    assert_eq!(seen_by_sinks(&p.sid).iter().filter(|(k, _)| k.starts_with("dead:")).count(), 1, "only the end itself");

    // A new spawn while the old run is live is a takeover: the old child's
    // exit leaves the session waiting for the new run, not dead.
    let q = live_pane();
    let old = q.row().pty;
    sessions::mint_claim(&q.sid).expect("takeover mint");
    assert!(q.row().takeover_pending());
    k2_daemon::pane_link::on_pty_exit(q.sid.clone(), old);
    let row = q.row();
    assert_ne!(row.state, PaneState::Dead);
    assert!(row.current_exited_at.is_some() && row.takeover_pending());
    assert!(!seen_by_sinks(&q.sid).iter().any(|(k, _)| k.starts_with("dead:")));
}

/// Through the daemon: a pane session's end fails its open commands and
/// clears their bodies.
#[test]
fn a_dead_panes_open_commands_fail_with_no_body() {
    let p = live_pane();
    commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_open_1".into(), text: "private words".into(), source: DeliverySource::Thread }).unwrap();
    assert_eq!(p.poll(1, 0).status, 200);
    commands::enqueue(&p.sid, &Command::Deliver { delivery_id: "m_open_2".into(), text: "private words".into(), source: DeliverySource::Thread }).unwrap();
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(true));
    for id in ["m_open_1", "m_open_2"] {
        let st = commands::state(id).unwrap().expect("row");
        assert_eq!((st.state, st.state_reason.as_deref(), st.has_body), (DeliveryState::Failed, Some("process_exited"), false), "{id}");
    }
}

/// A session that never recorded its PTY child is ended once, and
/// `report_spawn_failed` tells the sinks.
#[test]
fn an_unspawned_session_is_ended_and_a_failed_spawn_is_reported() {
    let stale = new_pane(false);
    let fresh = new_pane(false);
    {
        let db = k2_core::db::shared();
        db.lock()
            .execute("UPDATE pane_sessions SET updated_at = updated_at - 600000 WHERE session_id = ?1", [&stale.sid])
            .unwrap();
    }
    let ended = death::check_unspawned(k2_core::pane::now_ms());
    assert!(ended.contains(&stale.sid), "{ended:?}");
    assert!(!ended.contains(&fresh.sid), "a session within the grace is left alone");
    assert_eq!((stale.row().state, stale.row().state_reason.as_deref()), (PaneState::Dead, Some("spawn_failed")));
    assert!(!death::check_unspawned(k2_core::pane::now_ms()).contains(&stale.sid), "never read again");
    assert!(seen_by_sinks(&stale.sid).contains(&("dead:spawn_failed".into(), 0)));

    assert!(k2_daemon::pane_link::report_spawn_failed(&fresh.sid));
    assert_eq!(fresh.row().state_reason.as_deref(), Some("spawn_failed"));
    assert!(seen_by_sinks(&fresh.sid).contains(&("dead:spawn_failed".into(), 0)));
}

/// S8b: the LaunchSpec is stored just before the spawn. A spawn that fails
/// after it leaves no row the reload reads as a live pane: the start guard
/// reports the failure through the daemon's own bridge, so the row ends
/// `spawn_failed` (its LaunchSpec stays, never read again) with no PTY
/// child, and the reload, which reads only rows with a recorded PTY child,
/// leaves it out. A row whose spawn never reported (the daemon stopped
/// between the store and the spawn) has no PTY child either: the reload
/// leaves it out too, and the watchdog ends it past the boot grace.
#[test]
fn a_spawn_that_fails_after_its_launch_spec_is_stored_leaves_no_live_pane_for_the_reload() {
    setup();
    k2_daemon::pane_link::install_bridge();
    let base = k2_core::test_env::short_tmp(format!("k5sf{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (shims, pane_dir, dir) = (base.join("shims"), base.join("pane"), base.join("ws"));
    for d in [&shims, &pane_dir, &dir] {
        std::fs::create_dir_all(d).unwrap();
    }
    k2_core::test_env::write_executable(&shims.join("grok"), "#!/bin/sh\nexec sleep 600\n");
    // The pane can't exec: the spawn fails after the LaunchSpec is stored.
    let pane = pane_dir.join("k5-agent");
    std::fs::write(&pane, b"not a program").unwrap();
    std::env::set_var(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV, std::env::join_paths([&shims, &pane_dir]).unwrap());
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &pane);
    let ws = uuid::Uuid::new_v4().to_string();
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO projects (id, name, path, use_agent_pane) VALUES (?1, 'spawn-fails', ?2, 'on')",
            rusqlite::params![ws, dir.display().to_string()],
        )
        .expect("insert project");
    let _gates = k2_core::pane::launch::TestOverride::set(
        k2_core::pane::toggle::Gates::ALL_OPEN,
        vec![k2_core::pane::launch::test_grok_with_flag_route()],
    );
    let brief = "example cell (this session)\nworkspace: example-ws";
    let id = SessionId::new();
    let sid = id.to_string();
    let mut env = std::collections::HashMap::new();
    env.insert("PATH".to_owned(), "/bin:/usr/bin".to_owned());
    env.insert("K2_HOOK_SOCK".to_owned(), dir.join("no-daemon.sock").display().to_string());
    let spawned = {
        let _g = rt().enter();
        k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
            session_id: id,
            cwd: Some(dir.clone()),
            program: Some("grok".into()),
            args: vec!["--always-approve".into(), "--rules".into(), brief.into()],
            env,
            pane: Some(k2_core::pane::launch::PaneLaunch {
                workspace_id: ws,
                identity_brief: Some(k5_agent_link::IdentityBrief::new(brief)),
                first_prompt_line: None,
                env: Default::default(),
            }),
            ..k2_core::terminal::DaemonPtyConfig::default()
        })
    };
    assert!(spawned.is_err(), "the pane can't exec");
    let db = k2_core::db::shared();
    let r = sessions::get(&db.lock(), &sid).unwrap().expect("the row the mint made");
    // The LaunchSpec was stored before the spawn (the spawn's order is
    // pane::launch's source test); a dead row keeps none.
    assert!(r.launch_spec().is_none(), "a dead row keeps no LaunchSpec");
    assert_eq!((r.state, r.state_reason.as_deref(), r.pty), (PaneState::Dead, Some(sessions::reason::SPAWN_FAILED), None), "the failure path ended it");
    assert!(seen_by_sinks(&sid).contains(&("dead:spawn_failed".into(), 0)), "through the daemon's own bridge");

    // A restart, then the reload (its own query, then the children gone).
    let reload = || {
        sessions::load_pty_cache(&k2_core::db::shared().lock()).expect("the reload's query");
        sessions::pty_cache::forget_gone(&k2_core::proc_ancestry::LiveProcessTable);
    };
    sessions::pty_cache::forget_for_tests(&sid);
    reload();
    assert!(!k2_daemon::pane_link::is_pane_session(&sid), "the reload never loads it");
    assert!(!sessions::not_dead(&db.lock()).unwrap().iter().any(|r| r.session_id == sid), "and nothing reads it as a pane session");

    // The daemon stopped between the store and the spawn: no report came.
    let crashed = SessionId::new().to_string();
    sessions::mint_claim(&crashed).expect("mint");
    assert!(sessions::set_launch_spec(&crashed, &launch()).unwrap());
    sessions::pty_cache::forget_for_tests(&crashed);
    reload();
    assert!(!k2_daemon::pane_link::is_pane_session(&crashed), "no PTY child recorded: the reload leaves it out");
    let past_grace = k2_core::pane::now_ms() + death::BOOT_GRACE.as_millis() as i64 + 1_000;
    assert!(death::check_unspawned(past_grace).contains(&crashed), "the watchdog ends it past the boot grace");
    let r = sessions::get(&db.lock(), &crashed).unwrap().expect("its row");
    assert_eq!((r.state, r.state_reason.as_deref()), (PaneState::Dead, Some(sessions::reason::SPAWN_FAILED)));
}

// ── takeover, reaper ──────────────────────────────────

const HELPER_ROLE: &str = "K5_PANE_HELPER";

fn helper_args() -> Vec<String> {
    ["pane_helper_process", "--exact", "--nocapture", "--test-threads", "1"].iter().map(|s| s.to_string()).collect()
}

fn put(dir: &Path, name: &str, text: &str) {
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, text).expect("write");
    std::fs::rename(&tmp, dir.join(name)).expect("rename");
}

fn wait_file(dir: &Path, name: &str) -> String {
    let t = Instant::now();
    loop {
        if let Ok(s) = std::fs::read_to_string(dir.join(name)) {
            return s;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "{name} never written in {}", dir.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn status_and_json(text: &str) -> (u16, Value) {
    let (s, b) = text.split_once('\n').unwrap_or((text, ""));
    (s.parse().unwrap_or_else(|_| panic!("status in {text:?}")), serde_json::from_str(b).unwrap_or(Value::Null))
}

/// A second pane process, for the takeover tests: a new run of the same
/// session with its own PTY child (this process, started by the test). It
/// runs only under `K5_PANE_HELPER`; run by the harness with no role, it has
/// nothing to do.
#[test]
fn pane_helper_process() {
    let Ok(role) = std::env::var(HELPER_ROLE) else { return };
    let sock = PathBuf::from(std::env::var("K5_HELPER_SOCK").expect("sock"));
    let out = PathBuf::from(std::env::var("K5_HELPER_OUT").expect("out"));
    let claim = std::env::var("K5_HELPER_CLAIM").expect("claim");
    let secret = std::env::var("K5_HELPER_SECRET").expect("secret");
    let run = std::env::var("K5_HELPER_RUN").expect("run");
    wait_file(&out, "go");
    let hello = json!({"contract_version": 1, "pane_version": "t", "pane_run_id": run, "claim": claim, "link_secret": secret});
    let r = send(&sock, "POST", "/pane/hello", &[], hello.to_string().as_bytes());
    put(&out, "hello", &format!("{}\n{}", r.status, r.body));
    if role == "cancel" {
        return; // the new run dies before its agent is ready
    }
    let hello: Value = serde_json::from_str(&r.body).expect("hello reply");
    let base = hello["last_stored_seq"].as_u64().expect("last_stored_seq");
    let from = hello["next_command_seq"].as_u64().expect("next_command_seq");
    let q = format!("/pane/commands?pane_run_id={run}&from={from}&wait=0");
    let r = send(&sock, "GET", &q, &[(LINK_SECRET_HEADER, &secret)], b"");
    put(&out, "poll0", &format!("{}\n{}", r.status, r.body));
    wait_file(&out, "go2");
    let vendor = std::env::var("K5_HELPER_VENDOR").unwrap_or_else(|_| "2c3d4e5f-6a7b-4c8d-9e0f-1a2b3c4d5e6f".to_owned());
    if role == "ended" {
        // The session was ended while this run was taking over.
        let r = send(&sock, "GET", &q, &[(LINK_SECRET_HEADER, &secret)], b"");
        put(&out, "after_end", &format!("{}\n{}", r.status, r.body));
        return;
    }
    let events = json!({"pane_run_id": run, "events": [
        {"seq": base + 1, "at_ms": 1u64, "body": {"kind": "session", "harness": "grok", "cli_version": "1",
            "protocol_name": "acp", "protocol_version": "1", "vendor_session_id": vendor, "capabilities": {}}}
    ]});
    let r = send(&sock, "POST", "/pane/events", &[(LINK_SECRET_HEADER, &secret)], events.to_string().as_bytes());
    put(&out, "events", &format!("{}\n{}", r.status, r.body));
    if role == "retry" {
        // The batch was not acknowledged: the pane sends it again.
        wait_file(&out, "go3");
        let r = send(&sock, "POST", "/pane/events", &[(LINK_SECRET_HEADER, &secret)], events.to_string().as_bytes());
        put(&out, "events2", &format!("{}\n{}", r.status, r.body));
        wait_file(&out, "exit");
        return;
    }
    let q = format!("/pane/commands?pane_run_id={run}&from={from}&wait=15");
    let r = send(&sock, "GET", &q, &[(LINK_SECRET_HEADER, &secret)], b"");
    put(&out, "poll1", &format!("{}\n{}", r.status, r.body));
    wait_file(&out, "exit");
}

struct Helper {
    child: std::process::Child,
    key: k2_core::agent_hooks::owner::ProcKey,
    out: PathBuf,
    run: String,
}

fn start_helper(p: &Pane, role: &str, claim: &str) -> Helper {
    start_helper_with(p, role, claim, None)
}

/// [`start_helper`], its `session` event naming `vendor` (else the
/// helper's own fixed id).
fn start_helper_with(p: &Pane, role: &str, claim: &str, vendor: Option<&str>) -> Helper {
    let out = std::env::temp_dir().join(format!("k5ph-{}-{}", std::process::id(), &p.run));
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let run = format!("{}-new", p.run);
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    if let Some(v) = vendor {
        cmd.env("K5_HELPER_VENDOR", v);
    }
    let child = cmd
        .args(helper_args())
        .env(HELPER_ROLE, role)
        .env("K5_HELPER_SOCK", &p.sock)
        .env("K5_HELPER_OUT", &out)
        .env("K5_HELPER_CLAIM", claim)
        .env("K5_HELPER_SECRET", secret(0x5b))
        .env("K5_HELPER_RUN", &run)
        .spawn()
        .expect("start the new pane run");
    let key = sessions::record_pty_child(&p.sid, claim, child.id() as i32).expect("record the new run's child");
    Helper { child, key, out, run }
}

fn sent_runs(sid: &str) -> Vec<(u64, Option<String>)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    (1..=8).filter_map(|seq| commands::get(&conn, sid, seq).unwrap()).map(|c| (c.seq, c.sent_run_id)).collect()
}

/// A new pane run spawned while the current one is live takes over only
/// once its agent is ready: until then the old run is current and served;
/// then the old run gets 409, and every command goes to exactly one run.
#[test]
fn a_takeover_hands_over_only_once_the_new_agent_is_ready() {
    let p = live_pane();
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    assert_eq!(p.poll(1, 0).json()["commands"][0]["seq"], 1);

    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    assert!(p.row().takeover_pending());
    let mut h = start_helper(&p, "takeover", &claim);
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200, "{hello}");
    assert!(hello["last_stored_seq"].as_u64().unwrap() >= sessions::TAKEOVER_SEQ_GAP, "{hello}");
    let (s, poll0) = status_and_json(&wait_file(&h.out, "poll0"));
    assert_eq!((s, poll0["commands"].clone()), (200, json!([])), "nothing for the new run before its agent is ready");

    // The old run is still current: served, and no 409.
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    let r = p.poll(2, 0);
    assert_eq!((r.status, r.json()["commands"][0]["seq"].clone()), (200, json!(2)), "{}", r.body);
    assert_eq!(p.events(json!([agent_message(1, "old still working")])).status, 200);
    assert!(p.row().is_current_run(&k5_agent_link::PaneRunId::new(p.run.clone()).unwrap()));

    // The new agent is ready (its session event): hand-over.
    put(&h.out, "go2", "1");
    let (s, events) = status_and_json(&wait_file(&h.out, "events"));
    assert_eq!(s, 200, "{events}");
    let row = p.row();
    assert_eq!(row.pane_run_id.as_deref(), Some(h.run.as_str()));
    assert_eq!(row.prev_run_id.as_deref(), Some(p.run.as_str()));
    assert_eq!(row.vendor_session_id.as_deref(), Some("2c3d4e5f-6a7b-4c8d-9e0f-1a2b3c4d5e6f"));
    let hand = format!("hand_over:{}->{}", me(), h.key.pid);
    assert!(seen_by_sinks(&p.sid).iter().any(|(k, _)| *k == hand), "{:?}", seen_by_sinks(&p.sid));
    // The old run's next call is 409: the old pane ends its own child.
    let r = p.poll(3, 0);
    assert_eq!((r.status, r.kind().as_str()), (409, "stale_pane"), "{}", r.body);

    // The next command goes to the new run, and to it only.
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    let (s, poll1) = status_and_json(&wait_file(&h.out, "poll1"));
    assert_eq!(s, 200, "{poll1}");
    let served: Vec<u64> = poll1["commands"].as_array().unwrap().iter().map(|c| c["seq"].as_u64().unwrap()).collect();
    assert_eq!(served, [3], "command 2 was the old run's and is never served again");
    assert_eq!(
        sent_runs(&p.sid),
        [(1, Some(p.run.clone())), (2, Some(p.run.clone())), (3, Some(h.run.clone()))],
        "each command went to exactly one run"
    );
    put(&h.out, "exit", "1");
    let _ = h.child.wait();
}

/// The new run dies before its agent is ready: the takeover is cancelled,
/// the old run stays current and its agent keeps working.
#[test]
fn a_takeover_whose_new_run_dies_is_cancelled() {
    let p = live_pane();
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    let mut h = start_helper(&p, "cancel", &claim);
    put(&h.out, "go", "1");
    let (s, _) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200);
    let _ = h.child.wait();
    // The daemon's child-exit observer reports the new run's child.
    k2_daemon::pane_link::on_pty_exit(p.sid.clone(), Some(h.key));
    let row = p.row();
    assert!(!row.takeover_pending(), "cancelled");
    assert_eq!(row.state, PaneState::Live);
    assert!(row.is_current_run(&k5_agent_link::PaneRunId::new(p.run.clone()).unwrap()));
    assert!(seen_by_sinks(&p.sid).contains(&("takeover_cancelled".into(), 0)));
    commands::enqueue(&p.sid, &Command::Interrupt).unwrap();
    let r = p.poll(1, 0);
    assert_eq!((r.status, r.json()["commands"][0]["seq"].clone()), (200, json!(1)), "the old run keeps working: {}", r.body);
    assert!(!seen_by_sinks(&p.sid).iter().any(|(k, _)| k.starts_with("dead:")));
}

/// `end_session` with a takeover pending ends it too. The run
/// taking over is told 403 `ended` (so its pane ends its agent), and its
/// child stays in the cache until it is gone.
#[test]
fn end_session_tells_a_run_taking_over_that_the_session_ended() {
    let p = live_pane();
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    let mut h = start_helper(&p, "ended", &claim);
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200, "{hello}");
    let (s, _) = status_and_json(&wait_file(&h.out, "poll0"));
    assert_eq!(s, 200);
    assert_eq!(k2_daemon::pane_link::end_session(&p.sid, "stopped"), Ok(true));
    assert!(sessions::pty_cache::children(&p.sid).contains(&h.key), "the incoming run's child stays known");
    put(&h.out, "go2", "1");
    let (s, after) = status_and_json(&wait_file(&h.out, "after_end"));
    assert_eq!((s, after["error_kind"].as_str()), (403, Some("ended")), "the incoming run: {after}");
    let r = p.poll(1, 0);
    assert_eq!((r.status, r.kind().as_str()), (403, "ended"), "the current run: {}", r.body);
    let _ = h.child.wait();
    k2_daemon::pane_link::on_pty_exit(p.sid.clone(), Some(h.key));
    wait_until("the gone child forgotten", Duration::from_secs(5), || !sessions::pty_cache::children(&p.sid).contains(&h.key));
}

/// A takeover that never records its PTY child within the boot
/// grace (5 minutes) is cancelled; the current run stays. If the current
/// run's child had exited meanwhile, the session ends.
#[test]
fn a_takeover_that_never_records_its_child_is_cancelled_after_the_boot_grace() {
    let p = live_pane();
    sessions::mint_claim(&p.sid).expect("a takeover mint");
    let now = Instant::now();
    let boot = now - Duration::from_secs(3600);
    death::note_seen_at(&p.sid, now);
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), None, "within the grace: pending");
    assert!(p.row().takeover_pending());
    let db = k2_core::db::shared();
    let back = |sid: &str, ms: i64| {
        db.lock()
            .execute("UPDATE pane_sessions SET next_minted_at = next_minted_at - ?2 WHERE session_id = ?1", rusqlite::params![sid, ms])
            .unwrap();
    };
    back(&p.sid, 299_000);
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), None, "4 m 59 s: still pending");
    back(&p.sid, 2_000);
    assert_eq!(death::check_session(&p.sid, now, boot, &table()), Some("takeover_cancelled"));
    let row = p.row();
    assert!(!row.takeover_pending() && row.state == PaneState::Live, "the current run stays");
    assert!(seen_by_sinks(&p.sid).contains(&("takeover_cancelled".into(), 0)));
    assert_eq!(p.poll(1, 0).status, 200, "and keeps working");

    // The current run's child exited while the takeover waited: cancelled,
    // the session ends.
    let q = live_pane();
    sessions::mint_claim(&q.sid).expect("a takeover mint");
    db.lock()
        .execute("UPDATE pane_sessions SET current_exited_at = ?2 WHERE session_id = ?1", rusqlite::params![q.sid, k2_core::pane::now_ms()])
        .unwrap();
    back(&q.sid, 301_000);
    death::note_seen_at(&q.sid, now);
    assert_eq!(death::check_session(&q.sid, now, boot, &table()), Some("takeover_cancelled"));
    assert_eq!((q.row().state, q.row().state_reason.as_deref()), (PaneState::Dead, Some("pty_exited")));
    assert!(seen_by_sinks(&q.sid).contains(&("dead:pty_exited".into(), 0)));
}

/// A slow takeover spawn whose record lands after the 5-minute
/// cancel is refused (`Superseded`), never written into the current run's
/// slot: the current run's child, start time and secret are unchanged, it
/// keeps working, and the late child is not recorded.
#[test]
fn a_takeover_record_that_lands_after_the_boot_grace_cancel_is_refused() {
    let p = live_pane();
    let before = p.row();
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint");
    assert!(claim.takeover());
    let db = k2_core::db::shared();
    db.lock()
        .execute("UPDATE pane_sessions SET next_minted_at = next_minted_at - 301000 WHERE session_id = ?1", [&p.sid])
        .unwrap();
    let now = Instant::now();
    death::note_seen_at(&p.sid, now);
    assert_eq!(death::check_session(&p.sid, now, now - Duration::from_secs(3600), &table()), Some("takeover_cancelled"));
    // The spawn was only slow: its child starts now and is recorded late.
    let (prog, args) = k2_core::test_env::sleep_command(30);
    let mut late = std::process::Command::new(prog).args(args).spawn().expect("the late child");
    let recorded = sessions::record_pty_child(&p.sid, claim.as_str(), late.id() as i32);
    let _ = late.kill();
    let _ = late.wait();
    assert!(matches!(recorded, Err(sessions::RecordPtyError::Superseded)), "{recorded:?}");
    let row = p.row();
    assert_eq!((row.pty, row.next_pty, row.state), (before.pty, None, PaneState::Live), "the current run's child is unchanged");
    assert!(row.secret_matches(&p.secret), "and its secret");
    assert!(!sessions::pty_cache::children(&p.sid).iter().any(|k| k.pid == late.id() as i32), "the late child is not known");
    assert_eq!(p.poll(1, 0).status, 200, "the current run keeps working");
    assert!(!seen_by_sinks(&p.sid).iter().any(|(k, _)| k.starts_with("dead:")));
}

/// A run taking over whose pane is too old for the launch is
/// told `ended` and its takeover is cancelled; the current run is left
/// alone.
#[test]
fn a_run_taking_over_that_is_too_old_cancels_only_the_takeover() {
    let mut spec = launch();
    spec.identity_brief = Some(k5_agent_link::IdentityBrief::new("example cell (this session)"));
    let p = new_pane_with(true, spec);
    let r = p.hello();
    assert_eq!(r.status, 200, "the current run speaks the contract: {}", r.body);
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    // The helper's pane speaks contract 1: too old for a launch with a brief.
    let mut h = start_helper(&p, "cancel", &claim);
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!((s, hello["error_kind"].as_str()), (403, Some("ended")), "{hello}");
    let _ = h.child.wait();
    let row = p.row();
    assert!(!row.takeover_pending(), "the takeover is cancelled");
    assert_eq!(row.state, PaneState::Live, "the current run goes on");
    assert!(row.is_current_run(&k5_agent_link::PaneRunId::new(p.run.clone()).unwrap()));
    assert!(row.secret_matches(&p.secret));
    assert!(seen_by_sinks(&p.sid).contains(&("takeover_cancelled".into(), 0)));
    assert!(!seen_by_sinks(&p.sid).iter().any(|(k, _)| k.starts_with("dead:")));
    assert_eq!(p.poll(1, 0).status, 200, "and keeps working");
}

/// A hand-over the store refuses is logged, and the run taking
/// over is not acknowledged, so it sends its batch, `session` event and
/// all, again; the second try hands over.
#[test]
fn a_hand_over_the_store_refuses_is_tried_again_with_the_resent_batch() {
    let p = live_pane();
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    let mut h = start_helper(&p, "retry", &claim);
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200, "{hello}");
    let (s, _) = status_and_json(&wait_file(&h.out, "poll0"));
    assert_eq!(s, 200);
    let db = k2_core::db::shared();
    db.lock()
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER k5_test_refuse_hand_over BEFORE UPDATE OF prev_run_id ON pane_sessions \
             WHEN NEW.session_id = '{}' BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
            p.sid
        ))
        .expect("the test trigger");
    put(&h.out, "go2", "1");
    let (s, first) = status_and_json(&wait_file(&h.out, "events"));
    assert_eq!((s, first["error_kind"].as_str()), (503, Some("not_ready")), "not acknowledged: {first}");
    let row = p.row();
    assert!(row.takeover_pending() && row.is_current_run(&k5_agent_link::PaneRunId::new(p.run.clone()).unwrap()), "no hand-over yet");
    db.lock().execute_batch("DROP TRIGGER k5_test_refuse_hand_over;").expect("drop the trigger");
    put(&h.out, "go3", "1");
    let (s, second) = status_and_json(&wait_file(&h.out, "events2"));
    assert_eq!(s, 200, "{second}");
    let row = p.row();
    assert_eq!(row.pane_run_id.as_deref(), Some(h.run.as_str()), "handed over on the resent batch");
    assert!(seen_by_sinks(&p.sid).iter().any(|(k, _)| k.starts_with("hand_over:")));
    put(&h.out, "exit", "1");
    let _ = h.child.wait();
}

/// §9 step 5: after a daemon start the reaper spares a pane
/// session with a live child until its pane has polled or said hello since
/// this boot, or the boot grace has passed: the events it buffered while
/// the daemon was down are not stored yet. Then the loaded turn and last
/// event decide (the restart half of "working"), and a gone child is never
/// spared.
#[test]
fn after_a_daemon_start_the_reaper_waits_for_the_pane_or_the_boot_grace() {
    let three_hours = 3 * 60 * 60 * 1000;
    let mark = |sid: &str, age_ms: i64| {
        let now = k2_core::pane::now_ms();
        let db = k2_core::db::shared();
        sessions::note_events(&db.lock(), sid, 3, Some(now - age_ms), &sessions::TurnChange::Started("turn-b".into()), now).unwrap();
    };
    let restart = |sid: &str| {
        sessions::pty_cache::forget_for_tests(sid);
        let db = k2_core::db::shared();
        sessions::load_pty_cache(&db.lock()).expect("load");
        death::forget_seen(sid);
    };
    // A turn in flight whose last stored event is three hours old.
    let stale = live_pane();
    mark(&stale.sid, three_hours);
    restart(&stale.sid);
    let boot = Instant::now();
    let ms = k2_core::pane::now_ms();
    assert!(death::spared_from_need_clock_at(&stale.sid, &table(), ms, boot + Duration::from_secs(60), boot, WINDOW), "spared before its hello");
    assert!(
        !death::spared_from_need_clock_at(&stale.sid, &table(), ms, boot + death::BOOT_GRACE + Duration::from_secs(1), boot, WINDOW),
        "past the boot grace with no hello: judged by what is stored"
    );
    // A hello or a command poll comes before the pane flushes
    // what it buffered: the grace waits for its events.
    death::note_seen(&stale.sid);
    assert!(death::spared_from_need_clock_at(&stale.sid, &table(), ms, boot + Duration::from_secs(60), boot, WINDOW), "a hello or a poll alone: still waiting for its events");
    assert!(death::in_boot_grace(&stale.sid, boot + Duration::from_secs(60), boot), "and so does the possibly-stuck note");
    assert_eq!(stale.events(json!([])).status, 200, "the pane flushes its buffer");
    assert!(!death::in_boot_grace(&stale.sid, boot + Duration::from_secs(60), boot));
    assert!(!death::spared_from_need_clock_at(&stale.sid, &table(), ms, boot + Duration::from_secs(60), boot, WINDOW), "its events are stored, and it is silent for 3 h");

    // The restart half of "working": a loaded turn and a recent last event.
    let fresh = live_pane();
    mark(&fresh.sid, 60_000);
    restart(&fresh.sid);
    death::note_events_stored(&fresh.sid);
    let boot = Instant::now();
    let ms = k2_core::pane::now_ms();
    assert!(death::spared_from_need_clock_at(&fresh.sid, &table(), ms, boot + death::BOOT_GRACE + Duration::from_secs(1), boot, WINDOW), "working from the loaded row");

    // Working in memory, but its child is gone: never spared.
    let gone = new_pane(false);
    let (prog, args) = k2_core::test_env::sleep_command(30);
    let mut child = std::process::Command::new(prog).args(args).spawn().expect("a child");
    sessions::record_pty_child(&gone.sid, &gone.claim, child.id() as i32).expect("record it");
    assert_eq!(gone.hello().status, 503, "not this process: the peer check refuses, the row stays starting");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE pane_sessions SET state = 'live' WHERE session_id = ?1", [&gone.sid]).unwrap();
        sessions::pty_cache::sync(&conn, &gone.sid);
    }
    mark(&gone.sid, 1_000);
    death::note_events_stored(&gone.sid);
    let boot = Instant::now();
    let ms = k2_core::pane::now_ms();
    assert!(sessions::pty_cache::entry(&gone.sid).unwrap().working_at(ms, boot, WINDOW), "working in memory");
    assert!(death::spared_from_need_clock_at(&gone.sid, &table(), ms, boot + death::BOOT_GRACE + Duration::from_secs(1), boot, WINDOW), "while its child lives");
    child.kill().expect("kill");
    child.wait().expect("reap");
    assert!(!death::spared_from_need_clock_at(&gone.sid, &table(), ms, boot + death::BOOT_GRACE + Duration::from_secs(1), boot, WINDOW), "its child is gone");
}

// The reaper (PRD §6.3a, §9): only a WORKING pane session (its PTY child
// alive, a turn in flight, its newest event within the silence window) is
// spared the need clock; a dismiss still ends it; every other session,
// pane or plain, is reaped by the need clock.

fn aged_project(tag: &str, aged: bool) -> (String, PathBuf) {
    setup();
    let path = k2_core::test_env::short_tmp(format!("k5rp{}{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    let id = format!("k5-reaper-{tag}-{}", std::process::id());
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
        - if aged { 100 * 3600 } else { 3600 };
    let db = k2_core::db::shared();
    db.lock()
        .execute(
            "INSERT OR REPLACE INTO projects (id, path, name, color, agent_mode, pinned, tab_order, manually_active, last_interaction_at) \
             VALUES (?1, ?2, 'reaper-test', '#123456', 'off', 0, 0, 0, ?3)",
            rusqlite::params![id, path.to_string_lossy().as_ref(), secs],
        )
        .unwrap();
    (id, path)
}

fn chat_pty(project_id: &str, cwd: &Path) -> Arc<k2_core::terminal::DaemonPtySession> {
    let _g = rt().enter();
    let session = k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        cwd: Some(cwd.to_path_buf()),
        program: Some(k2_core::test_env::pty_idle_program("cat")),
        ..k2_core::terminal::DaemonPtyConfig::default()
    })
    .expect("spawn a chat PTY");
    k2_daemon::v2_session_map::register(project_id.to_string(), Arc::clone(&session));
    session
}

/// Make the PTY's session a pane session, live, its child the PTY child.
fn as_pane_session(session: &k2_core::terminal::DaemonPtySession) -> String {
    let sid = session.session_id.to_string();
    let claim = sessions::mint_claim(&sid).unwrap();
    sessions::record_pty_child(&sid, claim.as_str(), session.child_pid().expect("child")).unwrap();
    let db = k2_core::db::shared();
    let r = sessions::redeem(&db.lock(), &sid, Some(claim.as_str()), &secret(0x77), &k5_agent_link::PaneRunId::new("run-r").unwrap(), 1, k2_core::pane::now_ms()).unwrap();
    assert_eq!(r, sessions::Redeemed::Bound { first: true });
    // Bound (so idle, the out-of-turn ceiling's start) a minute before the
    // horizon the passes measure at.
    sessions::pty_cache::set_idle_since_received_for_tests(&sid, horizon() - Duration::from_secs(60));
    // Its pane has stored events since this daemon started (PRD §9 step 5).
    death::note_events_stored(&sid);
    sid
}

fn is_live(agent: &str) -> bool {
    k2_daemon::v2_session_map::lookup_by_agent_name(agent).is_some()
}

/// The pane session's turn and newest event, as an events batch records
/// them: `Some(age)` a turn in flight whose last event is `age` old.
/// The reaper passes measure a pane session's silence at this instant on
/// the monotonic clock ([`horizon`]): `HORIZON` after the test began.
/// Receipts are placed before it by adding, never by subtracting from now,
/// so no test needs the machine to have been awake that long.
const HORIZON: Duration = Duration::from_secs(4 * 60 * 60);

fn horizon() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *START.get_or_init(Instant::now) + HORIZON
}

fn in_turn(sid: &str, last_event_age_ms: Option<i64>) {
    let now = k2_core::pane::now_ms();
    let db = k2_core::db::shared();
    let conn = db.lock();
    match last_event_age_ms {
        Some(age) => {
            sessions::note_events(&conn, sid, 2, Some(now - age), &sessions::TurnChange::Started("turn-r".into()), now).unwrap();
            // The silence runs on the monotonic clock from the receipt:
            // `age` before the horizon the passes measure at.
            let received = horizon() - Duration::from_millis(age as u64);
            sessions::pty_cache::set_last_event_received_for_tests(sid, received);
        }
        None => sessions::note_events(&conn, sid, 2, Some(now), &sessions::TurnChange::Ended, now).unwrap(),
    }
}

/// An event outside a turn (a `session_item`), `age` old at the horizon,
/// as an events batch records it.
fn out_of_turn(sid: &str, age_ms: i64) {
    let now = k2_core::pane::now_ms();
    let db = k2_core::db::shared();
    let mut walk = sessions::OutOfTurn::default();
    walk.event(now - age_ms);
    sessions::note_events_with(&db.lock(), sid, 3, Some(now - age_ms), &sessions::TurnChange::Keep, &walk, now).unwrap();
    sessions::pty_cache::set_last_out_of_turn_received_for_tests(sid, horizon() - Duration::from_millis(age_ms as u64));
}

fn stall(sid: &str) {
    let db = k2_core::db::shared();
    let key = sessions::pty_cache::get(sid).expect("cached child");
    assert!(sessions::mark_stalled(&db.lock(), sid, key, 1).unwrap());
}

#[test]
fn the_reaper_spares_only_a_working_pane_and_reaps_everything_else() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));

    // Aged out, all of them. Working: a turn in flight, an event a minute
    // ago (one live, one whose link is stalled).
    let (working_pid, working_path) = aged_project("working", true);
    let working = chat_pty(&working_pid, &working_path);
    let working_sid = as_pane_session(&working);
    in_turn(&working_sid, Some(60_000));
    let (wstalled_pid, wstalled_path) = aged_project("wstalled", true);
    let wstalled = chat_pty(&wstalled_pid, &wstalled_path);
    let wstalled_sid = as_pane_session(&wstalled);
    in_turn(&wstalled_sid, Some(60_000));
    stall(&wstalled_sid);
    // Idle: live with no turn, live after its turn ended, stalled with no
    // turn. And a plain chat.
    let (idle_pid, idle_path) = aged_project("idle", true);
    let idle = chat_pty(&idle_pid, &idle_path);
    let _idle_sid = as_pane_session(&idle);
    let (ended_pid, ended_path) = aged_project("ended", true);
    let ended = chat_pty(&ended_pid, &ended_path);
    let ended_sid = as_pane_session(&ended);
    in_turn(&ended_sid, Some(1_000));
    in_turn(&ended_sid, None);
    let (sidle_pid, sidle_path) = aged_project("sidle", true);
    let sidle = chat_pty(&sidle_pid, &sidle_path);
    let sidle_sid = as_pane_session(&sidle);
    stall(&sidle_sid);
    let (plain_pid, plain_path) = aged_project("plain", true);
    let plain = chat_pty(&plain_pid, &plain_path);

    pass(&mut reaper);
    assert!(reaper.is_armed(&plain_pid), "a plain aged chat arms its grace");
    assert!(!reaper.is_armed(&working_pid), "a working pane is never need-clock-reaped");
    assert!(!reaper.is_armed(&wstalled_pid), "nor a working one whose link is stalled");
    for (pid, what) in [(&idle_pid, "idle, no turn"), (&ended_pid, "its turn ended"), (&sidle_pid, "stalled with no turn")] {
        assert!(reaper.is_armed(pid), "an aged pane session that is not working arms its grace ({what})");
    }
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&plain_pid), "the plain chat is reaped after the grace");
    for (pid, what) in [(&idle_pid, "idle"), (&ended_pid, "turn ended"), (&sidle_pid, "stalled, no turn")] {
        assert!(!is_live(pid), "an aged pane session that is not working is reaped ({what})");
    }
    assert!(is_live(&working_pid) && is_live(&wstalled_pid), "the working pane sessions survive the need-clock pass");
    assert_eq!(p_state(&wstalled_sid), PaneState::Stalled, "and stay as they were, not ended");
    assert_eq!(p_state(&working_sid), PaneState::Live);

    // A dismiss ends a working pane session on purpose.
    k2_daemon::active_reaper::arm_dismiss_grace(&wstalled_pid);
    pass(&mut reaper);
    assert!(reaper.is_armed(&wstalled_pid), "a dismiss arms it");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&wstalled_pid), "the dismissed pane session is reaped");
    let db = k2_core::db::shared();
    let row = sessions::get(&db.lock(), &wstalled_sid).unwrap().unwrap();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")), "ended through end_session");

    // A plain chat within its window is reaped by a dismiss.
    let (fresh_pid, fresh_path) = aged_project("fresh", false);
    let fresh = chat_pty(&fresh_pid, &fresh_path);
    pass(&mut reaper);
    assert!(!reaper.is_armed(&fresh_pid), "within its window: not armed");
    k2_daemon::active_reaper::arm_dismiss_grace(&fresh_pid);
    pass(&mut reaper);
    assert!(reaper.is_armed(&fresh_pid));
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&fresh_pid), "the dismissed plain chat is reaped");
    assert!(is_live(&working_pid), "the working pane session is still there");

    // The working one's turn ends: idle now, so the need clock reaps it.
    in_turn(&working_sid, None);
    pass(&mut reaper);
    assert!(reaper.is_armed(&working_pid), "idle once its turn ended");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&working_pid), "and reaped after the grace");
    drop((working, wstalled, idle, ended, sidle, plain, fresh));
}

/// The workspace `pid` gets a handle and a pinned Thread: its
/// conversation id.
fn with_thread(pid: &str, handle: &str) -> String {
    let conv = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE projects SET handle = ?2 WHERE id = ?1", rusqlite::params![pid, handle]).unwrap();
    k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), pid, None, Some(&conv), "grok", "system", "running").expect("pin");
    conv
}

/// The possibly-stuck notes in the Thread `conv`.
fn stuck_notes(conv: &str) -> Vec<String> {
    k2_core::overlay::read_thread(conv, 0)
        .expect("read the Thread")
        .into_iter()
        .filter_map(|i| i.doc.body)
        .filter(|b| b.contains("so it may be stuck"))
        .collect()
}

fn note_pass() -> Vec<String> {
    note_pass_in(WINDOW)
}

fn note_pass_in(window: Duration) -> Vec<String> {
    k2_daemon::pane_link::stuck::note_all(k2_core::pane::now_ms(), horizon(), window, &k2_core::proc_ancestry::LiveProcessTable, death::boot_at())
}

/// §6.3a: a turn in flight, silent past the window, is "possibly stuck": it
/// gets exactly one note in its own Thread, from the system, with the time
/// the silence started; it is not working, so the need clock reaps it when
/// that runs out. A turn a minute inside the window gets no note.
#[test]
fn a_possibly_stuck_pane_gets_its_one_note_then_is_aged_out() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));
    let (stuck_pid, stuck_path) = aged_project("stuck", true);
    let stuck_conv = with_thread(&stuck_pid, &format!("stuck-{}", std::process::id()));
    let stuck = chat_pty(&stuck_pid, &stuck_path);
    let stuck_sid = as_pane_session(&stuck);
    in_turn(&stuck_sid, Some(WINDOW_MS + 60_000));
    let (edge_pid, edge_path) = aged_project("edge", true);
    let edge_conv = with_thread(&edge_pid, &format!("edge-{}", std::process::id()));
    let edge = chat_pty(&edge_pid, &edge_path);
    let edge_sid = as_pane_session(&edge);
    in_turn(&edge_sid, Some(WINDOW_MS - 60_000));

    // Just after a start, a session not heard from since waits
    // out the boot grace, as the reaper does.
    death::forget_seen(&stuck_sid);
    let just_booted = k2_daemon::pane_link::stuck::note_all(k2_core::pane::now_ms(), horizon(), WINDOW, &k2_core::proc_ancestry::LiveProcessTable, horizon() - Duration::from_secs(60));
    assert!(!just_booted.contains(&stuck_sid), "not before its pane's events are stored, inside the boot grace");
    death::note_events_stored(&stuck_sid);
    let noted = note_pass();
    assert!(noted.contains(&stuck_sid), "silent past the window: noted");
    assert!(!noted.contains(&edge_sid), "a minute inside the window: no note");
    assert!(!note_pass().contains(&stuck_sid), "never twice in one spell");
    let notes = stuck_notes(&stuck_conv);
    assert_eq!(notes.len(), 1, "exactly one note in its own Thread: {notes:?}");
    let since = {
        let db = k2_core::db::shared();
        let row = sessions::get(&db.lock(), &stuck_sid).unwrap().unwrap();
        assert_eq!(row.stuck_noted_since, row.last_event_at_ms, "the spell's mark is stored");
        row.last_event_at_ms.unwrap()
    };
    assert_eq!(notes[0], k2_daemon::pane_link::stuck::words(since, k2_core::pane::now_ms()), "the note's words, the silence's start");
    assert!(notes[0].starts_with("This agent hasn’t sent anything since "), "{}", notes[0]);
    assert!(stuck_notes(&edge_conv).is_empty());

    pass(&mut reaper);
    assert!(reaper.is_armed(&stuck_pid), "silent past the window: not working");
    assert!(!reaper.is_armed(&edge_pid), "a minute inside the window: working");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&stuck_pid), "aged out after the grace");
    assert!(is_live(&edge_pid));
    assert_eq!(stuck_notes(&stuck_conv).len(), 1, "still one note: the reap adds none");
    drop((stuck, edge));
    let _ = k2_daemon::v2_session_map::unregister(&edge_pid);
}

/// An event after the note ends the stuck spell, so the session is working
/// again and is not reaped, and no "back" note is posted; a second silent
/// spell in a later turn gets its own note.
#[test]
fn an_event_after_the_note_ends_the_spell_and_a_later_spell_gets_its_own_note() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));
    let (pid, path) = aged_project("back", true);
    let conv = with_thread(&pid, &format!("back-{}", std::process::id()));
    let chat = chat_pty(&pid, &path);
    let sid = as_pane_session(&chat);
    in_turn(&sid, Some(WINDOW_MS + 60_000));
    assert!(note_pass().contains(&sid));
    assert_eq!(stuck_notes(&conv).len(), 1);

    // A re-hello's snapshot re-sends the turn, stamped now; when
    // the silence goes on for the window again, still one note.
    {
        let now = k2_core::pane::now_ms();
        let db = k2_core::db::shared();
        let snapshot = sessions::OutOfTurn { re_announced: true, ..sessions::OutOfTurn::default() };
        sessions::note_events_with(&db.lock(), &sid, 2, Some(now), &sessions::TurnChange::Started("turn-r".into()), &snapshot, now).unwrap();
    }
    sessions::pty_cache::set_last_event_received_for_tests(&sid, horizon() - Duration::from_millis((WINDOW_MS + 30_000) as u64));
    assert!(note_pass().is_empty(), "the same silence: no second note");
    assert_eq!(stuck_notes(&conv).len(), 1);

    // An event: working again, spared, and nothing more is posted.
    in_turn(&sid, Some(60_000));
    assert!(note_pass().is_empty(), "working again: no note");
    pass(&mut reaper);
    assert!(!reaper.is_armed(&pid), "working again: not need-clock-reaped");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(is_live(&pid), "not reaped");
    assert_eq!(stuck_notes(&conv).len(), 1, "no \"back\" note");

    // The turn ends; a later turn goes silent: its own note.
    in_turn(&sid, None);
    in_turn(&sid, Some(WINDOW_MS + 120_000));
    assert!(note_pass().contains(&sid), "a later turn's silent spell");
    assert_eq!(stuck_notes(&conv).len(), 2, "its own note");
    drop(chat);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A note is marked only once its Thread can be found. A
/// session whose workspace can't be told yet is skipped and tried again,
/// never marked and lost; once its workspace is known, it gets its note.
#[test]
fn a_note_waits_for_its_thread_and_is_never_lost() {
    setup();
    let tag = format!("nowhere-{}", std::process::id());
    let dir = k2_core::test_env::short_tmp(format!("k5nw{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let chat = chat_pty(&tag, &dir);
    let sid = as_pane_session(&chat);
    in_turn(&sid, Some(WINDOW_MS + 60_000));
    assert!(!note_pass().contains(&sid), "no workspace yet: no note");
    let row = { let db = k2_core::db::shared(); let r = sessions::get(&db.lock(), &sid).unwrap().unwrap(); r };
    assert_eq!(row.stuck_noted_since, None, "and not marked, so it isn't lost");
    // The workspace becomes known (its key is its project id).
    {
        let db = k2_core::db::shared();
        db.lock()
            .execute(
                "INSERT INTO projects (id, path, name, color, agent_mode, pinned, tab_order, manually_active, last_interaction_at) VALUES (?1, ?2, 'nowhere', '#123456', 'off', 0, 0, 0, 0)",
                rusqlite::params![tag, dir.to_string_lossy().as_ref()],
            )
            .unwrap();
    }
    let conv = with_thread(&tag, &tag);
    assert!(note_pass().contains(&sid), "now it is noted");
    assert_eq!(stuck_notes(&conv).len(), 1, "exactly once");
    drop(chat);
    let _ = k2_daemon::v2_session_map::unregister(&tag);
}

/// A sidecar working in a K2 worktree (its folder is no workspace's path)
/// is found from its tab row: it gets its note in its own pane-keyed
/// Thread, never the workspace's pinned one, and its vendor id is written
/// back to its tab.
#[test]
fn a_sidecar_in_a_worktree_gets_its_note_in_its_own_thread_and_its_write_back() {
    let (pid, path) = aged_project("side", false);
    let conv = with_thread(&pid, &format!("side-{}", std::process::id()));
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    let tree = path.join(".k2").join("worktrees").join("helper");
    std::fs::create_dir_all(&tree).unwrap();
    {
        let db = k2_core::db::shared();
        db.lock()
            .execute(
                "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'grok', '[]', ?4, unixepoch())",
                rusqlite::params![pid, pg, agent, tree.to_string_lossy().as_ref()],
            )
            .unwrap();
    }
    let chat = chat_pty(&agent, &tree);
    let sid = as_pane_session(&chat);
    in_turn(&sid, Some(WINDOW_MS + 60_000));
    assert!(note_pass().contains(&sid), "found through its tab row");
    assert_eq!(stuck_notes(&pg).len(), 1, "in the tab's own Thread");
    assert!(stuck_notes(&conv).is_empty(), "never the workspace's pinned Thread");
    k2_daemon::pane_activity::write_back_vendor_id(&sid, "vendor-sidecar-1").expect("written back");
    let db = k2_core::db::shared();
    let tab = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&db.lock(), &pid, &agent).unwrap().unwrap();
    assert_eq!(tab.session_id.as_deref(), Some("vendor-sidecar-1"), "its write-back reached its tab");
    drop(chat);
    let _ = k2_daemon::v2_session_map::unregister(&agent);
}

/// The possibly-stuck note is the owner's alone. A pinned chat in a room an
/// App guest can read (a token with `thread:read` on it) gets no note in
/// that Thread, so a guest's read of it never shows one; its spell is
/// marked, so it isn't tried again. Once no guest can read the room, a
/// later spell's note is posted.
#[test]
fn the_stuck_note_never_reaches_a_room_guests_can_read() {
    let (pid, path) = aged_project("guests", false);
    let conv = with_thread(&pid, &format!("guests-{}", std::process::id()));
    let (token, _secret) = k2_core::skin::create_token(&format!("room-guest-{}", &pid[..8]), Some(&[k2_core::skin::CAP_THREAD_READ.to_string()]), &[pid.clone()]).expect("a guest token");
    assert!(k2_core::skin::room_thread_readable_by_guests(&pid).unwrap(), "the room is a guest's to read");
    let chat = chat_pty(&pid, &path);
    let sid = as_pane_session(&chat);
    in_turn(&sid, Some(WINDOW_MS + 60_000));
    assert!(!note_pass().contains(&sid), "no note where a guest can read it");
    assert!(stuck_notes(&conv).is_empty(), "the Thread a guest reads has none");
    let row = { let db = k2_core::db::shared(); let r = sessions::get(&db.lock(), &sid).unwrap().unwrap(); r };
    assert_eq!(row.stuck_noted_since, row.last_event_at_ms, "the spell is marked, never tried again");
    assert!(!note_pass().contains(&sid));
    assert!(stuck_notes(&conv).is_empty());
    // The guest is gone: a later spell gets its note.
    assert!(k2_core::skin::revoke_token(&token.id).unwrap());
    assert!(!k2_core::skin::room_thread_readable_by_guests(&pid).unwrap());
    in_turn(&sid, None);
    in_turn(&sid, Some(WINDOW_MS + 120_000));
    assert!(note_pass().contains(&sid), "a later spell, no guest: noted");
    assert_eq!(stuck_notes(&conv).len(), 1);
    drop(chat);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// The reaper and the note read the person's silence window, not
/// a fixed two hours. With it set to one hour, a turn silent for ninety
/// minutes is not working (the need clock reaps it) and gets its note.
#[test]
fn the_silence_window_setting_moves_the_reaper_and_the_note() {
    // The test home first: the setting is written where the daemon reads.
    setup();
    let mut set = k2_core::app_settings::load();
    set.pane.pane_silence_window_hours = 1;
    k2_core::app_settings::save(&set).expect("save the setting");
    let window = k2_core::app_settings::load().pane_silence_window();
    assert_eq!(window, Duration::from_secs(3600));
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let (pid, path) = aged_project("win1", true);
    let conv = with_thread(&pid, &format!("win1-{}", std::process::id()));
    let chat = chat_pty(&pid, &path);
    let sid = as_pane_session(&chat);
    in_turn(&sid, Some(90 * 60_000));
    assert_eq!(k2_core::app_settings::load().pane_silence_window(), window, "the setting is still set where the reaper reads it");
    rt().block_on(reaper.pass_at(horizon()));
    let spared = death::spared_from_need_clock_at(&sid, &k2_core::proc_ancestry::LiveProcessTable, k2_core::pane::now_ms(), horizon(), death::boot_at(), window);
    assert!(
        reaper.is_armed(&pid),
        "silent 90 minutes against a 1 h window: not working (spared under the 1 h window: {spared}; the reaper's read: {:?}; entry: {:?})",
        k2_core::app_settings::load().pane_silence_window(),
        sessions::pty_cache::entry(&sid)
    );
    assert!(note_pass_in(window).contains(&sid), "and noted");
    assert_eq!(stuck_notes(&conv).len(), 1, "one note: {:?}", stuck_notes(&conv));
    std::thread::sleep(Duration::from_millis(grace + 30));
    rt().block_on(reaper.pass_at(horizon()));
    assert!(!is_live(&pid), "reaped by the need clock");
    set.pane.pane_silence_window_hours = 2;
    k2_core::app_settings::save(&set).expect("restore");
    drop(chat);
}

/// A dismiss of a working pane session over the real link: the pane polls
/// the interrupt, acks it, and reports the turn's end (`interrupted`); only
/// then does the session end `dismissed`, well inside the grace.
#[test]
fn a_dismiss_ends_the_session_after_the_panes_interrupted_turn() {
    let p = live_pane();
    assert_eq!(p.events(json!([{"seq": 1, "at_ms": 1u64, "body": {"kind": "turn_started", "turn_id": "t1"}}])).status, 200);
    let sid = p.sid.clone();
    let started = Instant::now();
    let dismiss = std::thread::spawn(move || k2_daemon::pane_link::dismiss::end_dismissed(&sid).ok());
    let mut seq = None;
    wait_until("the interrupt reaches the pane", Duration::from_secs(10), || {
        let r = p.poll(1, 1);
        seq = r.json()["commands"].as_array().and_then(|c| c.iter().find(|c| c["body"]["kind"] == "interrupt")).and_then(|c| c["seq"].as_u64());
        seq.is_some()
    });
    assert_eq!(p.ack(seq.unwrap(), json!({"kind": "accepted"})).status, 204, "the interrupt's ack");
    assert_eq!(p.row().state, PaneState::Live, "still open until the turn ends");
    let ended = json!([{"seq": 2, "at_ms": 2u64, "body": {"kind": "turn_ended", "turn_id": "t1", "outcome": "interrupted", "outcome_source": "protocol"}}]);
    assert_eq!(p.events(ended).status, 200);
    assert_eq!(dismiss.join().unwrap(), Some(true), "this call ended it");
    assert!(started.elapsed() < k2_daemon::pane_link::dismiss::DEFAULT_CANCEL_GRACE, "at the turn's end, not after the grace");
    let row = p.row();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")));
}

/// A pane that never reports the turn's end: the dismiss ends
/// the session after the cancel grace and its margin; the pane's late
/// `turn_ended(interrupted)` is then harmless (its pane is told `ended`).
#[test]
fn a_dismiss_whose_turn_never_ends_ends_after_the_grace_and_a_late_end_is_harmless() {
    let mut spec = launch();
    spec.profile.cancel_grace_secs = 1;
    let p = new_pane_with(true, spec);
    assert_eq!(p.hello().status, 200);
    assert_eq!(p.events(json!([{"seq": 1, "at_ms": 1u64, "body": {"kind": "turn_started", "turn_id": "t1"}}])).status, 200);
    let started = Instant::now();
    assert_eq!(k2_daemon::pane_link::dismiss::end_dismissed(&p.sid).ok(), Some(true));
    let took = started.elapsed();
    let floor = Duration::from_secs(1) + k2_daemon::pane_link::dismiss::GRACE_MARGIN;
    assert!(took >= floor && took < floor + Duration::from_secs(3), "the grace and its margin: {took:?}");
    assert_eq!(p.row().state, PaneState::Dead);
    let late = json!([{"seq": 2, "at_ms": 2u64, "body": {"kind": "turn_ended", "turn_id": "t1", "outcome": "interrupted", "outcome_source": "protocol"}}]);
    assert_eq!(p.events(late).status, 403, "the late end: its pane is told the session ended");
    let row = p.row();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")), "nothing changed");
}

/// PRD §6.3a, #29c (S5b): events outside a turn keep a pane session
/// working, the window running from the newest one: an aged-out pane with
/// no turn but a recent `session_item` is spared; once they stop for the
/// window it is idle and the need clock reaps it. A stalled link changes
/// nothing by itself, and a plain chat is reaped by the need clock.
#[test]
fn events_outside_a_turn_spare_a_pane_until_they_stop_for_the_window() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));
    let (busy_pid, busy_path) = aged_project("oot-busy", true);
    let busy = chat_pty(&busy_pid, &busy_path);
    let busy_sid = as_pane_session(&busy);
    out_of_turn(&busy_sid, 60_000);
    let (sbusy_pid, sbusy_path) = aged_project("oot-sbusy", true);
    let sbusy = chat_pty(&sbusy_pid, &sbusy_path);
    let sbusy_sid = as_pane_session(&sbusy);
    out_of_turn(&sbusy_sid, 60_000);
    stall(&sbusy_sid);
    let (quiet_pid, quiet_path) = aged_project("oot-quiet", true);
    let quiet = chat_pty(&quiet_pid, &quiet_path);
    let quiet_sid = as_pane_session(&quiet);
    out_of_turn(&quiet_sid, WINDOW_MS + 60_000);
    let (plain_pid, plain_path) = aged_project("oot-plain", true);
    let plain = chat_pty(&plain_pid, &plain_path);

    // The reaper reads memory; the column only seeds it at a restart, and
    // the spare decision is the same after the cache is loaded again.
    let spared = |sid: &str| {
        death::spared_from_need_clock_at(sid, &k2_core::proc_ancestry::LiveProcessTable, k2_core::pane::now_ms(), horizon(), death::boot_at(), WINDOW)
    };
    let before = (spared(&busy_sid), spared(&quiet_sid));
    assert_eq!(before, (true, false), "memory: the busy one is working, the quiet one idle");
    for sid in [&busy_sid, &quiet_sid] {
        sessions::pty_cache::forget_for_tests(sid);
    }
    sessions::load_pty_cache(&k2_core::db::shared().lock()).expect("load");
    for sid in [&busy_sid, &quiet_sid] {
        assert_eq!(sessions::pty_cache::entry(sid).unwrap().last_out_of_turn_received, None, "a new daemon has no receipt");
        death::note_events_stored(sid);
    }
    assert_eq!((spared(&busy_sid), spared(&quiet_sid)), before, "the same after a restart, from the stored time");
    out_of_turn(&busy_sid, 60_000);
    out_of_turn(&quiet_sid, WINDOW_MS + 60_000);

    pass(&mut reaper);
    assert!(!reaper.is_armed(&busy_pid), "work outside a turn a minute ago: working, never need-clock-reaped");
    assert!(!reaper.is_armed(&sbusy_pid), "and a stalled link changes nothing by itself");
    assert!(reaper.is_armed(&quiet_pid), "nothing outside a turn for the window: idle, so the need clock applies");
    assert!(reaper.is_armed(&plain_pid), "a plain chat arms its grace");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(is_live(&busy_pid) && is_live(&sbusy_pid), "spared through the need-clock pass");
    assert!(!is_live(&quiet_pid) && !is_live(&plain_pid), "reaped after the grace");

    // The events stop: past the window from the newest, it is reaped.
    out_of_turn(&busy_sid, WINDOW_MS + 1_000);
    pass(&mut reaper);
    assert!(reaper.is_armed(&busy_pid), "silent past the window: idle");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&busy_pid), "and reaped after the grace");
    drop((busy, sbusy, quiet, plain));
    let _ = k2_daemon::v2_session_map::unregister(&sbusy_pid);
}

fn interrupts_queued(sid: &str) -> i64 {
    let db = k2_core::db::shared();
    let n = db
        .lock()
        .query_row("SELECT COUNT(*) FROM pane_commands WHERE session_id = ?1 AND kind = 'interrupt'", [sid], |r| r.get(0))
        .unwrap();
    n
}

/// PRD §6.3a (S5b): a person's dismiss wins over a working pane, but its
/// turn is interrupted first: the interrupt is queued, the session waits
/// for the turn to end (well inside the cancel grace here), then ends
/// `dismissed` and its PTY closes. An idle pane's dismiss ends it at once,
/// with no interrupt. The reaper's pass never waits on either.
#[test]
fn a_dismiss_interrupts_a_working_pane_first_and_ends_an_idle_one_at_once() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let (work_pid, work_path) = aged_project("dis-work", false);
    let work = chat_pty(&work_pid, &work_path);
    let work_sid = as_pane_session(&work);
    in_turn(&work_sid, Some(60_000));
    let (idle_pid, idle_path) = aged_project("dis-idle", false);
    let idle = chat_pty(&idle_pid, &idle_path);
    let idle_sid = as_pane_session(&idle);
    k2_daemon::active_reaper::arm_dismiss_grace(&work_pid);
    k2_daemon::active_reaper::arm_dismiss_grace(&idle_pid);
    rt().block_on(reaper.pass_at(horizon()));
    assert!(reaper.is_armed(&work_pid) && reaper.is_armed(&idle_pid), "both dismissed");
    std::thread::sleep(Duration::from_millis(grace + 30));

    let started = Instant::now();
    let tasks = rt().block_on(reaper.pass_leaving_dismissals(horizon()));
    assert_eq!(tasks.len(), 2, "each dismissed pane on its own task");
    assert!(started.elapsed() < Duration::from_secs(2), "the pass never waits on a dismiss");
    wait_until("the idle pane ends at once", Duration::from_secs(3), || p_state(&idle_sid) == PaneState::Dead);
    assert_eq!(interrupts_queued(&idle_sid), 0, "idle: nothing to interrupt");
    wait_until("the working pane's turn is interrupted", Duration::from_secs(3), || interrupts_queued(&work_sid) == 1);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(p_state(&work_sid), PaneState::Live, "it waits for its turn to end");
    assert!(k2_daemon::active_reaper::is_dismissing(&work_pid), "and stays dismissing (out of Active) meanwhile");
    let again = rt().block_on(reaper.pass_leaving_dismissals(horizon()));
    assert!(again.is_empty(), "no pass fires it a second time");
    assert!(is_live(&work_pid), "its PTY is still open meanwhile");
    // The pane reports the turn's end (`interrupted`).
    in_turn(&work_sid, None);
    for t in tasks {
        rt().block_on(t).expect("the dismiss's task");
    }
    assert!(started.elapsed() < Duration::from_secs(8), "ended at the turn's end, not after the 10 s grace");
    let db = k2_core::db::shared();
    for sid in [&work_sid, &idle_sid] {
        let row = sessions::get(&db.lock(), sid).unwrap().unwrap();
        assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")), "ended through end_session");
    }
    assert!(!is_live(&work_pid) && !is_live(&idle_pid), "and their PTYs are closed");
    assert!(!k2_daemon::active_reaper::is_dismissing(&work_pid), "the dismiss is over");
    drop((work, idle));
}

/// A workspace's working canonical pane and an idle heartbeat lane each
/// have their own grace timer: the working pane is spared, the idle lane is
/// armed and reaped after its grace.
#[test]
fn a_working_canonical_pane_never_spares_an_idle_heartbeat_lane() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));
    let (pid, path) = aged_project("p112lane", true);
    let canonical = chat_pty(&pid, &path);
    let canonical_sid = as_pane_session(&canonical);
    in_turn(&canonical_sid, Some(60_000));
    let lane_key = format!("{pid}:hb:daily");
    let lane = chat_pty(&lane_key, &path);
    let _lane_sid = as_pane_session(&lane);
    for _ in 0..2 {
        pass(&mut reaper);
        assert!(!reaper.is_armed_chat(&pid), "the working canonical pane is spared");
        assert!(reaper.is_armed_chat(&lane_key) || !is_live(&lane_key), "the idle lane is armed (or already reaped)");
        std::thread::sleep(Duration::from_millis(grace + 30));
    }
    pass(&mut reaper);
    assert!(!is_live(&lane_key), "the idle heartbeat lane is reaped after its grace");
    assert!(is_live(&pid), "the working canonical pane is not");
    drop((canonical, lane));
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A pane session that starts a turn between the pass's
/// snapshot and its fire is working at the fire's re-check: spared.
#[test]
fn a_pane_that_starts_working_before_the_fire_is_spared_at_the_re_check() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let (pid, path) = aged_project("p112fire", true);
    let chat = chat_pty(&pid, &path);
    let sid = as_pane_session(&chat);
    rt().block_on(reaper.pass_at(horizon()));
    assert!(reaper.is_armed_chat(&pid), "idle: armed");
    std::thread::sleep(Duration::from_millis(grace + 30));
    let starts = sid.clone();
    rt().block_on(reaper.pass_at_with_before_fire(horizon(), &move || in_turn(&starts, Some(1_000))));
    assert!(is_live(&pid), "its turn began after the snapshot: spared at the fire");
    assert!(!reaper.is_armed_chat(&pid), "and its timer cancelled");
    drop(chat);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A dismissed working pane waits for its turn to end; a
/// session opened under the same key meanwhile is not the dismissed one,
/// and the dismiss's end leaves it open.
#[test]
fn a_dismiss_never_closes_a_session_opened_under_its_key_meanwhile() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let (pid, path) = aged_project("p112dis", false);
    let old = chat_pty(&pid, &path);
    let old_sid = as_pane_session(&old);
    in_turn(&old_sid, Some(60_000));
    k2_daemon::active_reaper::arm_dismiss_grace(&pid);
    rt().block_on(reaper.pass_at(horizon()));
    std::thread::sleep(Duration::from_millis(grace + 30));
    let tasks = rt().block_on(reaper.pass_leaving_dismissals(horizon()));
    assert_eq!(tasks.len(), 1);
    wait_until("the working pane's turn is interrupted", Duration::from_secs(3), || interrupts_queued(&old_sid) == 1);
    // A new session under the workspace's key while the dismissed one waits.
    let replacement = chat_pty(&pid, &path);
    let replacement_sid = replacement.session_id.to_string();
    in_turn(&old_sid, None);
    for t in tasks {
        rt().block_on(t).expect("the dismiss's task");
    }
    let db = k2_core::db::shared();
    let row = sessions::get(&db.lock(), &old_sid).unwrap().unwrap();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")), "the dismissed one ended");
    let live = k2_daemon::v2_session_map::lookup_by_agent_name(&pid).map(|s| s.session_id.to_string());
    assert_eq!(live.as_deref(), Some(replacement_sid.as_str()), "the replacement stays open");
    assert!(!k2_daemon::active_reaper::is_dismissing(&pid), "the dismiss is over");
    drop((old, replacement));
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

fn register_activity_sink() {
    static ON: OnceLock<()> = OnceLock::new();
    ON.get_or_init(|| sink::register(Arc::new(k2_daemon::pane_activity::Sink)));
}

/// A pinned-chat pane over the real link: a PTY registered under the
/// workspace's key (so the daemon knows its workspace), this process as
/// the recorded child (the link's peer check), said hello.
fn pinned_link_pane(pid: &str, cwd: &Path, spec: LaunchSpec) -> (Pane, Arc<k2_core::terminal::DaemonPtySession>) {
    setup();
    let id = SessionId::new();
    let sid = id.to_string();
    let listener = cell_uds::bind_cell_socket(&id).expect("bind");
    let session = {
        let _g = rt().enter();
        cell_server::serve_cell(id, listener, None);
        k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
            session_id: id,
            cwd: Some(cwd.to_path_buf()),
            program: Some(k2_core::test_env::pty_idle_program("cat")),
            ..k2_core::terminal::DaemonPtyConfig::default()
        })
        .expect("spawn the chat PTY")
    };
    {
        // Registering starts the session's observer task: inside the runtime.
        let _g = rt().enter();
        k2_daemon::v2_session_map::register(pid.to_string(), Arc::clone(&session));
    }
    let claim = sessions::mint_claim(&sid).expect("mint").as_str().to_owned();
    assert!(sessions::set_launch_spec(&sid, &spec).unwrap());
    sessions::record_pty_child(&sid, &claim, me()).expect("record this process");
    let hex: String = sid.chars().filter(char::is_ascii_hexdigit).collect();
    let p = Pane { sock: cell_uds::cell_socket_path(&id), claim, secret: hex.repeat(2), run: format!("run-{}", &hex[..12]), sid };
    assert_eq!(p.hello().status, 200);
    (p, session)
}

fn session_event(seq: u64, vendor: &str) -> Value {
    json!({"seq": seq, "at_ms": seq, "body": {"kind": "session", "harness": "grok", "cli_version": "1", "protocol_name": "acp",
        "protocol_version": "1", "vendor_session_id": vendor, "capabilities": {}}})
}

/// A pinned chat's write-back that fails (its Thread move) is not
/// acknowledged: the batch is answered 503 with nothing of it recorded (its
/// numbers not advanced, the report not stored), so the pane sends the same
/// batch again, and this time the pin and its Thread move.
#[test]
fn a_failed_write_back_is_not_acknowledged_and_the_resent_batch_writes_it() {
    register_activity_sink();
    let (pid, path) = aged_project("wbretry", false);
    let conv = with_thread(&pid, &format!("wbretry-{}", std::process::id()));
    k2_core::workspace::resume_chat::note_unstarted_pin(&pid, &conv);
    {
        let db = k2_core::db::shared();
        k2_core::overlay::post_thread(&db.lock(), &conv, &pid, "owner", "wbretry", "the first message", "thread").unwrap();
    }
    let (p, session) = pinned_link_pane(&pid, &path, launch());
    let vendor = uuid::Uuid::new_v4().to_string();
    let pin = || {
        let db = k2_core::db::shared();
        let r = k2_core::db::schema::WorkspaceSession::get(&db.lock(), &pid).unwrap().unwrap();
        r.session_id
    };
    let seq_before = p.row().last_event_seq;
    k2_core::pane::write_back::fail_next_move_for_tests();
    assert_eq!(p.events(json!([session_event(1, &vendor)])).status, 503, "not acknowledged");
    assert_eq!(p.row().last_event_seq, seq_before, "its numbers are not advanced");
    assert_eq!(pin().as_deref(), Some(conv.as_str()), "the failed move left the pin as it was");
    assert_eq!(p.row().vendor_session_id, None, "and the report is not stored");
    assert_eq!(p.events(json!([session_event(1, &vendor)])).status, 200, "the same batch again");
    assert_eq!(pin().as_deref(), Some(vendor.as_str()), "the re-sent batch moved the pin");
    let moved: Vec<String> = k2_core::overlay::read_thread(&vendor, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect();
    assert_eq!(moved, ["the first message"], "and its Thread");
    assert_eq!(p.row().vendor_session_id.as_deref(), Some(vendor.as_str()));
    assert_eq!(p.row().last_event_seq, 1);
    drop(session);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A batch whose `session` report names a vendor id and whose later one
/// names none: the id is written back and stored, not dropped by the later
/// report.
#[test]
fn a_later_report_with_no_vendor_id_never_drops_the_earlier_one() {
    register_activity_sink();
    let (pid, path) = aged_project("wbnone", false);
    let conv = with_thread(&pid, &format!("wbnone-{}", std::process::id()));
    k2_core::workspace::resume_chat::note_unstarted_pin(&pid, &conv);
    {
        let db = k2_core::db::shared();
        k2_core::overlay::post_thread(&db.lock(), &conv, &pid, "owner", "wbnone", "the first message", "thread").unwrap();
    }
    let (p, session) = pinned_link_pane(&pid, &path, launch());
    let vendor = uuid::Uuid::new_v4().to_string();
    let mut none = session_event(2, &vendor);
    none["body"]["vendor_session_id"] = Value::Null;
    assert_eq!(p.events(json!([session_event(1, &vendor), none])).status, 200);
    let pin = {
        let db = k2_core::db::shared();
        let r = k2_core::db::schema::WorkspaceSession::get(&db.lock(), &pid).unwrap().unwrap();
        r.session_id
    };
    assert_eq!(pin.as_deref(), Some(vendor.as_str()), "the earlier report's id is written back");
    assert_eq!(p.row().vendor_session_id.as_deref(), Some(vendor.as_str()), "and stored");
    drop(session);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A run taking over whose session never reported a vendor id
/// (its first run died before its `session` event): the takeover's first
/// report is written back before it is stored, so the pin and its Thread
/// move, as the first run's report would have moved them.
#[test]
fn a_takeovers_first_report_is_written_back() {
    register_activity_sink();
    let (pid, path) = aged_project("wbnext", false);
    let conv = with_thread(&pid, &format!("wbnext-{}", std::process::id()));
    k2_core::workspace::resume_chat::note_unstarted_pin(&pid, &conv);
    {
        let db = k2_core::db::shared();
        k2_core::overlay::post_thread(&db.lock(), &conv, &pid, "owner", "wbnext", "the first message", "thread").unwrap();
    }
    let (p, session) = pinned_link_pane(&pid, &path, launch());
    // The run taking over is its own process (its own PTY child), as S8
    // spawns one; its `session` event names this vendor id.
    let vendor = "2c3d4e5f-6a7b-4c8d-9e0f-1a2b3c4d5e6f";
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    let mut h = start_helper(&p, "retry", &claim);
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200, "the run taking over says hello: {hello}");
    wait_file(&h.out, "poll0");
    put(&h.out, "go2", "1");
    let (s, body) = status_and_json(&wait_file(&h.out, "events"));
    assert_eq!(s, 200, "its first report: {body}");
    let pin = {
        let db = k2_core::db::shared();
        let r = k2_core::db::schema::WorkspaceSession::get(&db.lock(), &pid).unwrap().unwrap();
        r.session_id
    };
    assert_eq!(pin.as_deref(), Some(vendor), "the takeover's report moved the pin");
    let moved: Vec<String> = k2_core::overlay::read_thread(vendor, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect();
    assert_eq!(moved, ["the first message"], "and its Thread");
    assert_eq!(p.row().vendor_session_id.as_deref(), Some(vendor), "stored after it");
    put(&h.out, "go3", "1");
    wait_file(&h.out, "events2");
    put(&h.out, "exit", "1");
    let _ = h.child.wait();
    drop(session);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A run taking over that launched another harness than the run it
/// replaces: its first report is written back after the hand-over, so the
/// pin carries the new run's harness, not the old run's.
#[test]
fn a_takeovers_write_back_carries_the_new_runs_harness() {
    register_activity_sink();
    let (pid, path) = aged_project("wbnexth", false);
    let conv = with_thread(&pid, &format!("wbnexth-{}", std::process::id()));
    k2_core::workspace::resume_chat::note_unstarted_pin(&pid, &conv);
    {
        let db = k2_core::db::shared();
        k2_core::overlay::post_thread(&db.lock(), &conv, &pid, "owner", "wbnexth", "the first message", "thread").unwrap();
    }
    let (p, session) = pinned_link_pane(&pid, &path, launch());
    let vendor = uuid::Uuid::new_v4().to_string();
    let claim = sessions::mint_claim(&p.sid).expect("a takeover mint").as_str().to_owned();
    let mut other = launch();
    other.harness = "codex".to_owned();
    assert!(sessions::set_launch_spec(&p.sid, &other).unwrap());
    assert_eq!(p.row().next_harness.as_deref(), Some("codex"), "the takeover's own harness");
    let mut h = start_helper_with(&p, "retry", &claim, Some(&vendor));
    put(&h.out, "go", "1");
    let (s, hello) = status_and_json(&wait_file(&h.out, "hello"));
    assert_eq!(s, 200, "the run taking over says hello: {hello}");
    wait_file(&h.out, "poll0");
    put(&h.out, "go2", "1");
    let (s, body) = status_and_json(&wait_file(&h.out, "events"));
    assert_eq!(s, 200, "its first report: {body}");
    let pin = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::get(&conn, &pid).unwrap().unwrap()
    };
    assert_eq!(pin.session_id.as_deref(), Some(vendor.as_str()), "the takeover's report moved the pin");
    assert_eq!(pin.harness, "codex", "the pin carries the new run's harness, not the old run's");
    assert_eq!(p.row().harness.as_deref(), Some("codex"), "the session is the new run's");
    put(&h.out, "go3", "1");
    wait_file(&h.out, "events2");
    put(&h.out, "exit", "1");
    let _ = h.child.wait();
    drop(session);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// The Thread's rows move in the overlay's own store, then the
/// write-back fails before its SQLite commit (as a stop there would). The
/// batch is not acknowledged; the pane's re-sent batch runs the write-back
/// again, and the pin, the catalog and the Thread end whole on the vendor's
/// id.
#[test]
fn a_write_back_that_fails_after_the_thread_moved_is_healed_by_the_resent_batch() {
    register_activity_sink();
    let (pid, path) = aged_project("wbheal", false);
    let conv = with_thread(&pid, &format!("wbheal-{}", std::process::id()));
    k2_core::workspace::resume_chat::note_unstarted_pin(&pid, &conv);
    {
        let db = k2_core::db::shared();
        k2_core::overlay::post_thread(&db.lock(), &conv, &pid, "owner", "wbheal", "the first message", "thread").unwrap();
    }
    let (p, session) = pinned_link_pane(&pid, &path, launch());
    let vendor = uuid::Uuid::new_v4().to_string();
    let pin = || {
        let db = k2_core::db::shared();
        let r = k2_core::db::schema::WorkspaceSession::get(&db.lock(), &pid).unwrap().unwrap();
        r.session_id
    };
    k2_core::pane::write_back::fail_after_next_move_for_tests();
    assert_eq!(p.events(json!([session_event(1, &vendor)])).status, 503, "not acknowledged");
    assert_eq!(pin().as_deref(), Some(conv.as_str()), "the pin stays");
    assert_eq!(p.events(json!([session_event(1, &vendor)])).status, 200, "the same batch again");
    assert_eq!(pin().as_deref(), Some(vendor.as_str()), "healed: the pin moved");
    let moved: Vec<String> = k2_core::overlay::read_thread(&vendor, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect();
    assert_eq!(moved, ["the first message"], "the Thread whole under the new pin");
    drop(session);
    let _ = k2_daemon::v2_session_map::unregister(&pid);
}

/// A resume that failed clears the pin's mark from the store
/// alone, even when its pane has already exited and left the session map
/// before the `error` event is handled.
#[test]
fn a_failed_resume_clears_the_mark_after_its_pane_has_left_the_map() {
    register_activity_sink();
    let (pid, _) = aged_project("n4", false);
    let vendor = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{vendor}"), &pid, None, Some(&vendor), "grok", "user", "running").unwrap();
        conn.execute("UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1", rusqlite::params![pid, vendor]).unwrap();
    }
    let mut spec = launch();
    spec.resume_vendor_session_id = Some(vendor.clone());
    let p = new_pane_with(true, spec);
    assert_eq!(p.hello().status, 200);
    let id = SessionId::parse(&p.sid).unwrap();
    assert!(k2_daemon::v2_session_map::lookup_by_session_id(&id).is_none(), "not in the map: its pane has exited");
    let error = json!([{"seq": 1, "at_ms": 1u64, "body": {"kind": "error", "error_kind": "resume_unsupported", "message": "the agent can neither resume nor load a session"}}]);
    assert_eq!(p.events(error).status, 200);
    let db = k2_core::db::shared();
    assert!(!k2_core::pane::write_back::pin_reported_by_pane(&db.lock(), &pid, &vendor, "grok"), "the mark is cleared");
}

fn p_state(sid: &str) -> PaneState {
    let db = k2_core::db::shared();
    let state = sessions::get(&db.lock(), sid).unwrap().unwrap().state;
    state
}

/// Past the boot grace with the reload still unfinished, the reaper never judges a
/// pane session the reload has not answered for (one that outlived the restart: its
/// row in the store, nothing in memory). Each pass skips it and looks again on the
/// next tick. A pane session this daemon recorded itself, and every plain chat, are
/// reaped by the need clock. Once the reload answers, the next pass judges it.
#[test]
fn a_pane_session_the_reload_has_not_answered_for_is_skipped_until_it_does() {
    let grace = 40u64;
    let mut reaper = k2_daemon::active_reaper::ReaperTestDriver::with_grace_ms(grace);
    let pass = |r: &mut k2_daemon::active_reaper::ReaperTestDriver| rt().block_on(r.pass_at(horizon()));
    // Aged out and idle, all three: each would arm its grace.
    let (old_pid, old_path) = aged_project("unanswered", true);
    let old = chat_pty(&old_pid, &old_path);
    let old_sid = as_pane_session(&old);
    // A restart: the row is in the store, this daemon has it nowhere in memory.
    sessions::pty_cache::forget_for_tests(&old_sid);
    death::forget_seen(&old_sid);
    let (new_pid, new_path) = aged_project("recorded", true);
    let new = chat_pty(&new_pid, &new_path);
    let _new_sid = as_pane_session(&new);
    let (plain_pid, plain_path) = aged_project("plainboot", true);
    let plain = chat_pty(&plain_pid, &plain_path);

    assert!(!rt().block_on(death::wait_for_reload(Duration::from_millis(50))), "the boot grace runs out with the reload unfinished");
    pass(&mut reaper);
    assert!(!reaper.is_armed(&old_pid), "a pane session the reload has not answered for is not judged");
    assert!(reaper.is_armed(&new_pid), "a pane session this daemon recorded is judged");
    assert!(reaper.is_armed(&plain_pid), "a plain chat is judged");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&new_pid) && !is_live(&plain_pid), "both reaped after the grace");
    assert!(is_live(&old_pid), "the unanswered pane session is still there on the next tick");
    assert_eq!(p_state(&old_sid), PaneState::Live, "and nothing ended it");
    assert!(!reaper.is_armed(&old_pid));

    // The reload answers: the next pass judges it (idle, so its grace arms).
    death::reload_for_tests();
    assert!(death::reload_finished());
    assert!(sessions::pty_cache::entry(&old_sid).is_some(), "the reload loaded it");
    pass(&mut reaper);
    assert!(reaper.is_armed(&old_pid), "judged once the reload has answered");
    std::thread::sleep(Duration::from_millis(grace + 30));
    pass(&mut reaper);
    assert!(!is_live(&old_pid), "and reaped after the grace");
    drop((old, new, plain));
}
