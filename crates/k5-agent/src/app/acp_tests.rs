//! The pane on the real ACP driver, with the fake agent as the vendor CLI
//! (`K5_AGENT_FAKE_BIN`: the job builds `k5-agent-fake` first; there is no
//! fallback). No PTY and no daemon: the app's loop is pumped here, the link
//! is not started and what it would send is read from its queue.
//!
//! Covered: a message during a turn is held to its end, and acked so; a
//! failed handshake falls back and says raw; with no sign-in the hint names
//! the command and the delivery fails naming sign-in; typing while
//! streaming; Esc interrupts within a second on an agent slow to take the
//! prompt; and the claim never reaches the vendor CLI.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use k5_agent_link::{AckRequest, DeliverySource, HelloResponse, PaneRunId};
use serde_json::{json, Value};

use super::*;

const T: Duration = Duration::from_secs(10);

fn fake_bin() -> PathBuf {
    let p = std::env::var_os("K5_AGENT_FAKE_BIN").expect("K5_AGENT_FAKE_BIN must name the built k5-agent-fake binary (build it first)");
    let p = PathBuf::from(p);
    assert!(p.is_file(), "K5_AGENT_FAKE_BIN={} is not a file", p.display());
    p
}

struct Fake {
    log: PathBuf,
    scenario: PathBuf,
}

impl Fake {
    fn new(name: &str, scenario: Value) -> Fake {
        let dir = std::env::temp_dir().join(format!("k5a-pane-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scenario.json");
        std::fs::write(&path, serde_json::to_vec(&scenario).unwrap()).unwrap();
        Fake { log: dir.join("fake.log"), scenario: path }
    }

    fn seed(name: &str) -> Fake {
        let text = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../k5-agent-fake/scenarios").join(name)).expect("seed scenario");
        Fake::new(name.trim_end_matches(".json"), serde_json::from_str(&text).unwrap())
    }

    fn lines(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    fn received(&self, method: &str) -> Vec<Value> {
        self.lines().into_iter().filter_map(|l| l.get("in").cloned()).filter(|m| m["method"] == method).collect()
    }

    fn launch(&self) -> LaunchSpec {
        self.launch_with("ask", 30, 10)
    }

    fn launch_with(&self, approval_mode: &str, no_response_secs: u64, grace_secs: u64) -> LaunchSpec {
        serde_json::from_value(json!({
            "harness": "grok",
            "protocol_argv": [fake_bin(), "acp", "--scenario", self.scenario, "--log", self.log],
            "raw_argv": ["true"],
            "login_argv": ["grok", "login", "--device-auth"],
            "approval_mode": approval_mode,
            "env_set": [["K5_PANE_CLAIM", "must-not-pass"], ["K5_TEST_SET", "yes"]],
            "profile": {"no_response_timeout_secs": no_response_secs, "cancel_grace_secs": grace_secs}
        }))
        .unwrap()
    }
}

fn app_on(fake: &Fake, headless: bool) -> (App, Arc<Link>, Receiver<Msg>) {
    app_with(fake.launch(), headless)
}

fn app_with(launch: LaunchSpec, headless: bool) -> (App, Arc<Link>, Receiver<Msg>) {
    let sock = std::env::temp_dir().join(format!("k5a-acp-none-{}.sock", std::process::id()));
    let client = LinkClient::new(sock, "0".repeat(64), PaneRunId::new("run-acp").unwrap());
    let hello: HelloResponse = serde_json::from_value(json!({
        "contract_version": 1, "last_stored_seq": 0, "next_command_seq": 1,
        "settings": {"trace_enabled": false}, "launch": serde_json::to_value(&launch).unwrap()
    }))
    .unwrap();
    let link = Link::new(client, &hello, Box::new(|_| {}), Box::new(|_| {}));
    let (tx, rx) = channel::<Msg>();
    let dtx = Mutex::new(tx.clone());
    let driver = DriverThread::start(Arc::new(move |o| {
        let _ = dtx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Driver(o));
    }));
    let a = App::new("grok".into(), launch, headless, Arc::clone(&link), driver, None, None, tx);
    (a, link, rx)
}

/// Run the app's loop until `done` holds.
fn pump(a: &mut App, rx: &Receiver<Msg>, what: &str, within: Duration, done: impl Fn(&App) -> bool) {
    let end = Instant::now() + within;
    while !done(a) {
        assert!(Instant::now() < end, "timed out waiting for {what} (phase {:?})", a.phase);
        if let Ok(m) = rx.recv_timeout(Duration::from_millis(20)) {
            a.handle(m);
        }
        a.tick();
    }
}

fn deliver(seq: u64, text: &str) -> Numbered<Command> {
    Numbered { seq, at_ms: 1, body: Command::Deliver { delivery_id: format!("d{seq}"), text: text.into(), source: DeliverySource::Msg } }
}

fn acks_for(link: &Link, seq: u64) -> Vec<AckResult> {
    link.queued_acks().into_iter().filter(|a: &AckRequest| a.command_seq == seq).map(|a| a.result).collect()
}

fn printed(a: &mut App) -> String {
    a.view.take_out().iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>()).collect::<Vec<_>>().join("\n")
}

fn esc() -> TermEvent {
    TermEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
}

fn init() -> Value {
    json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}, "close": {}}},
           "agentInfo": {"name": "fake-agent", "version": "9.9.9"}, "authMethods": []})
}

fn handshake() -> Vec<Value> {
    vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init()}),
        json!({"expect": "session/new", "as": "n"}),
        json!({"reply": "n", "result": {"sessionId": "$SESSION"}}),
    ]
}

fn chunk(t: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}})
}

fn ready(a: &mut App, rx: &Receiver<Msg>) {
    a.open(None);
    pump(a, rx, "the agent to open", T, |a| a.phase == Phase::Ready);
}

#[test]
fn esc_interrupts_within_a_second_while_the_agent_is_slow_to_take_the_prompt() {
    let mut steps = handshake();
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        // Slow to start the turn: no update until the cancel comes.
        json!({"until": "session/cancel", "every_ms": 20, "steps": [], "max": 1000}),
        json!({"expect": "session/cancel"}),
        json!({"reply": "p", "result": {"stopReason": "cancelled"}}),
    ]);
    let fake = Fake::new("esc-slow", json!({"steps": steps}));
    let (mut a, link, rx) = app_on(&fake, false);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "please start"));
    pump(&mut a, &rx, "the prompt to reach the agent", T, |_| !fake.received("session/prompt").is_empty());
    assert!(a.starting && a.turn.is_none(), "the agent has not taken it yet");
    std::thread::sleep(Duration::from_millis(200));
    let pressed = Instant::now();
    a.on_key(esc());
    pump(&mut a, &rx, "session/cancel at the agent", Duration::from_secs(1), |_| !fake.received("session/cancel").is_empty());
    assert!(pressed.elapsed() < Duration::from_secs(1), "Esc took {:?} to reach the agent", pressed.elapsed());
    pump(&mut a, &rx, "the start to settle", T, |a| !a.starting && a.turn.is_none() && a.abandoned_start.is_none());
    // Cancelled before any evidence: never accepted, acked failed.
    match acks_for(&link, 1).as_slice() {
        [AckResult::Failed { reason, .. }] => assert!(reason.contains("interrupted before the agent took it"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(!link.queued_events().iter().any(|e| matches!(e, Event::TurnStarted(_))), "never a turn");
    let _ = a.finish(0, None);
}

#[test]
fn text_typed_while_output_streams_waits_for_the_turn_and_then_starts_the_next() {
    let mut steps = handshake();
    steps.extend([
        json!({"expect": "session/prompt", "as": "p1"}),
        json!({"repeat": 10, "steps": [chunk("streaming… "), {"sleep_ms": 100}]}),
        json!({"reply": "p1", "result": {"stopReason": "end_turn"}}),
        json!({"expect": "session/prompt", "as": "p2"}),
        chunk("second answer"),
        json!({"reply": "p2", "result": {"stopReason": "end_turn"}}),
        json!({"expect": "session/prompt", "as": "p3"}),
        json!({"reply": "p3", "result": {"stopReason": "end_turn"}}),
    ]);
    let fake = Fake::new("typed-streaming", json!({"steps": steps}));
    let (mut a, link, rx) = app_on(&fake, false);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "first"));
    pump(&mut a, &rx, "the first turn", T, |a| a.turn.is_some());
    // A delivery during the turn is held, never steered, and its state
    // says so.
    a.on_command(deliver(2, "second, from the daemon"));
    assert_eq!(acks_for(&link, 2), vec![AckResult::WaitingInTurn]);
    // Typed while streaming.
    a.input.insert("third, typed");
    a.enter();
    assert_eq!(a.queue.len(), 2, "both wait for the turn's end");
    assert_eq!(fake.received("session/prompt").len(), 1, "nothing steered into the running turn");
    pump(&mut a, &rx, "all three prompts", T, |_| fake.received("session/prompt").len() == 3);
    let prompts = fake.received("session/prompt");
    assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "second, from the daemon");
    assert_eq!(prompts[2]["params"]["prompt"][0]["text"], "third, typed");
    pump(&mut a, &rx, "the second ack", T, |_| acks_for(&link, 2).len() == 2);
    assert!(matches!(acks_for(&link, 2)[1], AckResult::Accepted { .. }));
    let _ = a.finish(0, None);
}

#[test]
fn the_claim_never_reaches_the_vendor_cli_with_the_real_driver() {
    // nextest gives each test its own process: these are this test's alone.
    for name in k2_client::env_names::PANE_CLAIM {
        std::env::set_var(name, "a-claim-value");
    }
    let mut sc = json!({"steps": handshake()});
    sc["echo_env"] = json!(["K5_TEST_SET"]);
    let fake = Fake::new("claim", sc);
    let (mut a, _link, rx) = app_on(&fake, true);
    ready(&mut a, &rx);
    let start = fake.lines().into_iter().find_map(|l| l.get("start").cloned()).expect("started");
    let names: Vec<String> = start["env_names"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    for name in k2_client::env_names::PANE_CLAIM {
        assert!(!names.iter().any(|n| n == name), "{name} reached the vendor CLI");
    }
    assert_eq!(start["env"]["K5_TEST_SET"], "yes", "the launch's other variables do");
    assert!(!fake.lines().iter().any(|l| l.to_string().contains("a-claim-value")));
    let _ = a.finish(0, None);
}

#[test]
fn with_no_sign_in_the_hint_names_the_command_and_held_messages_fail_naming_sign_in() {
    let fake = Fake::seed("unauth-no-terminal-method.json");
    let (mut a, link, rx) = app_on(&fake, false);
    a.open(None);
    a.on_command(deliver(1, "are you there?"));
    pump(&mut a, &rx, "the open to fail", T, |a| a.phase == Phase::Error);
    let out = printed(&mut a);
    assert!(out.contains("grok login --device-auth"), "the hint names Grok's command: {out}");
    assert!(a.raw.is_none(), "no fallback to the raw CLI for a sign-in");
    match acks_for(&link, 1).as_slice() {
        [AckResult::Failed { reason, error_kind: Some(ErrorKind::SignInRequired) }] => assert!(reason.contains("sign"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(fake.received("authenticate").is_empty());
    let _ = a.finish(0, None);
}

#[test]
fn a_failed_handshake_falls_back_to_the_raw_cli_and_says_raw() {
    let fake = Fake::new("crash", json!({"steps": [{"stderr": "example: cannot start"}, {"sleep_ms": 200}, {"exit": 2}]}));
    let (mut a, link, rx) = app_on(&fake, false);
    a.open(None);
    a.on_command(deliver(1, "hello"));
    pump(&mut a, &rx, "the fallback to finish", T, |a| a.exit.is_some());
    let raw = link.queued_events().into_iter().find_map(|e| match e {
        Event::RawOpen(r) => Some(r),
        _ => None,
    });
    let raw = raw.expect("raw_open sent");
    assert_eq!(raw.error_kind, Some(ErrorKind::HandshakeFailed));
    assert!(raw.message.unwrap_or_default().contains("cannot start"), "the stderr tail says why");
    assert!(matches!(acks_for(&link, 1).as_slice(), [AckResult::Refused { .. }]), "held for S4 to type");
}

/// Esc during a slow start, and then the agent refuses the
/// prompt: the dropped start is still settled, acked failed, and the pane
/// is free for the next message.
#[test]
fn a_dropped_start_the_agent_then_refuses_is_acked_failed() {
    let mut steps = handshake();
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"until": "session/cancel", "every_ms": 20, "steps": [], "max": 1000}),
        json!({"expect": "session/cancel"}),
        json!({"reply": "p", "error": {"code": -32603, "message": "Internal error"}}),
        json!({"expect": "session/prompt", "as": "q"}),
        json!({"reply": "q", "result": {"stopReason": "end_turn"}}),
    ]);
    let fake = Fake::new("dropped-refused", json!({"steps": steps}));
    let (mut a, link, rx) = app_on(&fake, false);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "first"));
    pump(&mut a, &rx, "the prompt", T, |_| !fake.received("session/prompt").is_empty());
    a.on_key(esc());
    pump(&mut a, &rx, "the start to settle", T, |a| !a.starting && a.abandoned_start.is_none());
    assert!(matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::VendorError), .. }]), "{:?}", acks_for(&link, 1));
    a.on_command(deliver(2, "second"));
    pump(&mut a, &rx, "the next message to be taken", T, |_| matches!(acks_for(&link, 2).last(), Some(AckResult::Accepted { .. })));
    let _ = a.finish(0, None);
}

/// A silent agent. No response in time: the message fails, the
/// cancel goes, and after the cancel grace the pane ends the process and
/// resumes the same session, so the next message is taken by the new one.
#[test]
fn after_no_response_the_turn_is_stopped_and_the_same_session_resumed() {
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init()}),
        json!({"on_run": {
            "1": [
                {"expect": "session/new", "as": "n"},
                {"reply": "n", "result": {"sessionId": "$SESSION"}},
                {"expect": "session/prompt", "as": "p"},
                {"hang": "ignore_eof"}
            ],
            "2": [
                {"expect": "session/resume", "as": "r"},
                {"reply": "r", "result": {}},
                {"expect": "session/prompt", "as": "q"},
                chunk("the new process takes it"),
                {"reply": "q", "result": {"stopReason": "end_turn"}}
            ]
        }}),
    ];
    let fake = Fake::new("no-response-stop", json!({"steps": steps}));
    let (mut a, link, rx) = app_with(fake.launch_with("ask", 1, 1), false);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "anyone?"));
    pump(&mut a, &rx, "the no-response failure", T, |_| !acks_for(&link, 1).is_empty());
    assert!(matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::NoResponse), .. }]));
    assert!(a.stuck_start);
    a.on_command(deliver(2, "next"));
    pump(&mut a, &rx, "the cancel at the silent agent", T, |_| !fake.received("session/cancel").is_empty());
    pump(&mut a, &rx, "the second process to resume", Duration::from_secs(20), |_| !fake.received("session/resume").is_empty());
    assert_eq!(fake.received("session/resume")[0]["params"]["sessionId"], "fake-session-1", "the same session");
    pump(&mut a, &rx, "the next message on the new process", T, |_| matches!(acks_for(&link, 2).last(), Some(AckResult::Accepted { .. })));
    let pids: Vec<i64> = fake.lines().iter().filter_map(|l| l["start"]["pid"].as_i64()).collect();
    assert_eq!(pids.len(), 2);
    // SAFETY: signal 0 only asks whether the process exists.
    assert!(unsafe { libc::kill(pids[0] as i32, 0) } != 0, "the silent process was ended");
    let _ = a.finish(0, None);
}

/// With a screen, the driver's lines and its audit records
/// still go to the daemon, as link items.
#[test]
fn log_lines_and_audit_records_reach_the_link_with_a_screen() {
    let mut steps = handshake();
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"request": {"method": "session/request_permission", "params": {"sessionId": "$SESSION", "toolCall": {"toolCallId": "c1", "title": "Run"}, "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]}}, "as": "perm"}),
        json!({"expect_response": "perm", "within_ms": 5000}),
        json!({"request": {"method": "terminal/create", "params": {"sessionId": "$SESSION", "command": "cat /home/alice/secret"}}, "as": "t"}),
        json!({"expect_response": "t", "within_ms": 5000}),
        json!({"reply": "p", "result": {"stopReason": "end_turn"}}),
    ]);
    let fake = Fake::new("log-audit", json!({"steps": steps}));
    let (mut a, link, rx) = app_with(fake.launch_with("never", 30, 10), false);
    assert!(!a.headless);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "go"));
    pump(&mut a, &rx, "the turn", T, |a| !a.ended_turns.is_empty());
    let items = link.queued_items();
    let audits: Vec<(AuditKind, String)> = items
        .iter()
        .filter_map(|i| match i {
            LinkItem::Audit(x) => Some((x.kind, x.method.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(audits, [(AuditKind::AutoAnswer, "session/request_permission".to_owned()), (AuditKind::RefusedRequest, "terminal/create".to_owned())]);
    let logs: Vec<&LinkLog> = items.iter().filter_map(|i| if let LinkItem::Log(l) = i { Some(l) } else { None }).collect();
    assert!(logs.iter().any(|l| l.level == LogLevel::Warn && l.line.contains("terminal/create")), "{logs:?}");
    assert!(logs.iter().any(|l| l.line.contains("auto-answered")), "{logs:?}");
    assert!(!format!("{items:?}").contains("secret"), "no content");
    let _ = a.finish(0, None);
}

/// S8b: the identity brief, by either route, reaches the agent and nothing
/// else: no item the pane forwards on its link, no log line, no screen
/// line. Route (c) is the vendor's flag on the protocol line the daemon
/// wrote; route (a) is the LaunchSpec's brief in the protocol's slot.
#[test]
fn the_identity_brief_reaches_the_agent_and_never_the_link_or_the_screen() {
    const FLAG_BRIEF: &str = "example cell, by flag\naddress: example-ws";
    const SLOT_BRIEF: &str = "example cell, by slot\naddress: example-ws";
    let init = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}, "close": {}, "systemPrompt": {}}},
                      "agentInfo": {"name": "fake-agent", "version": "9.9.9"}, "authMethods": []});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init}),
        json!({"expect": "session/new", "as": "n"}),
        json!({"reply": "n", "result": {"sessionId": "$SESSION"}}),
        json!({"expect": "session/prompt", "as": "p"}),
        chunk("hello back"),
        json!({"reply": "p", "result": {"stopReason": "end_turn"}}),
    ];
    let fake = Fake::new("brief", json!({"steps": steps}));
    let mut launch = fake.launch_with("never", 30, 10);
    let at = launch.protocol_argv.iter().position(|x| x == "--scenario").unwrap();
    launch.protocol_argv.insert(at, FLAG_BRIEF.to_owned());
    launch.protocol_argv.insert(at, "--rules".to_owned());
    launch.identity_brief = Some(k5_agent_proto::IdentityBrief::new(SLOT_BRIEF));
    let (mut a, link, rx) = app_with(launch, false);
    ready(&mut a, &rx);
    a.on_command(deliver(1, "go"));
    pump(&mut a, &rx, "the turn", T, |a| !a.ended_turns.is_empty());
    let start = fake.lines().into_iter().find_map(|l| l.get("start").cloned()).expect("started");
    let argv: Vec<String> = start["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    assert!(argv.iter().any(|x| x == FLAG_BRIEF), "route (c) reached the agent: {argv:?}");
    assert_eq!(fake.received("session/new")[0]["params"]["systemPrompt"]["content"][0]["text"], SLOT_BRIEF, "route (a)");
    let items = link.queued_items();
    let forwarded = format!("{items:?}") + &serde_json::to_string(&link.queued_events()).unwrap();
    let screen = printed(&mut a);
    for (what, text) in [("the link", &forwarded), ("the screen", &screen)] {
        assert!(!text.contains("example cell"), "the brief reached {what}: {text}");
    }
    assert!(screen.contains("hello back"), "{screen}");
    let _ = a.finish(0, None);
}

/// S8b: route (a) on an agent that offers no slot is a failed handshake,
/// so the raw CLI runs (its line carries the brief) and the pane says
/// raw. The reason it forwards names the slot, never the brief.
#[test]
fn an_identity_brief_with_no_slot_falls_back_to_the_raw_cli_without_quoting_it() {
    let fake = Fake::new("brief-no-slot", json!({"steps": handshake()}));
    let mut launch = fake.launch();
    launch.identity_brief = Some(k5_agent_proto::IdentityBrief::new("example cell (this session)"));
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    a.on_command(deliver(1, "hello"));
    pump(&mut a, &rx, "the fallback to finish", T, |a| a.exit.is_some());
    let raw = link
        .queued_events()
        .into_iter()
        .find_map(|e| match e {
            Event::RawOpen(r) => Some(r),
            _ => None,
        })
        .expect("raw_open sent");
    assert_eq!(raw.error_kind, Some(ErrorKind::HandshakeFailed));
    assert!(raw.message.as_deref().unwrap_or_default().contains("systemPrompt"), "{raw:?}");
    assert!(fake.received("session/new").is_empty(), "no session without its brief");
    let forwarded = format!("{:?}", link.queued_items()) + &serde_json::to_string(&link.queued_events()).unwrap();
    assert!(!forwarded.contains("example cell"), "{forwarded}");
}

/// S8b: under route (c) the protocol line carries the brief,
/// and the agent asks for its terminal sign-in. The sign-in key's hint is
/// built from the profile's sign-in line, so neither the screen nor a
/// headless exit reason shows the flag or the brief.
#[test]
fn a_sign_in_hint_never_shows_the_identity_brief_on_screen_or_at_a_headless_exit() {
    for headless in [false, true] {
        let fake = Fake::seed("unauth-terminal-method.json");
        let mut launch = fake.launch();
        let plain = launch.protocol_argv.clone();
        let at = plain.iter().position(|x| x == "--scenario").unwrap();
        launch.protocol_argv.insert(at, "example cell, by flag".to_owned());
        launch.protocol_argv.insert(at, "--rules".to_owned());
        launch.profile.sign_in_argv = Some(plain);
        let (mut a, link, rx) = app_with(launch, headless);
        a.open(None);
        if headless {
            pump(&mut a, &rx, "the headless exit", T, |a| a.exit.is_some());
            let (_, why) = a.exit.clone().unwrap();
            let why = why.unwrap_or_default();
            assert!(why.contains("--login"), "the agent's own sign-in command: {why}");
            assert!(!why.contains("example cell") && !why.contains("--rules"), "{why}");
        } else {
            pump(&mut a, &rx, "the open to fail", T, |a| a.phase == Phase::Error);
            let out = printed(&mut a);
            assert!(out.contains("--login"), "the hint names the agent's sign-in command: {out}");
            assert!(!out.contains("example cell") && !out.contains("--rules"), "{out}");
        }
        let forwarded = format!("{:?}", link.queued_items()) + &serde_json::to_string(&link.queued_events()).unwrap();
        assert!(!forwarded.contains("example cell"), "{forwarded}");
        assert!(fake.lines().iter().any(|l| l.to_string().contains("example cell")), "the agent itself got the brief");
        let _ = a.finish(0, None);
    }
}

/// S8b fix round (contract 2): a new pane given a version 1 reply (an older
/// daemon) uses no field of version 2, even one that is present: it sends
/// no brief in the protocol's slot.
#[test]
fn a_new_pane_given_a_version_1_reply_sends_no_brief() {
    let init = json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}, "close": {}, "systemPrompt": {}}},
                      "agentInfo": {"name": "fake-agent", "version": "9.9.9"}, "authMethods": []});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init}),
        json!({"expect": "session/new", "as": "n"}),
        json!({"reply": "n", "result": {"sessionId": "$SESSION"}}),
    ];
    for (version, sent) in [(1, false), (2, true)] {
        let fake = Fake::new(&format!("v{version}-reply"), json!({"steps": steps.clone()}));
        let mut launch = fake.launch_with("never", 30, 10);
        launch.identity_brief = Some(k5_agent_proto::IdentityBrief::new("example cell (this session)"));
        let hello: k5_agent_link::HelloResponse = serde_json::from_value(json!({
            "contract_version": version, "last_stored_seq": 0, "next_command_seq": 1,
            "settings": {"trace_enabled": false}, "launch": serde_json::to_value(&launch).unwrap()
        }))
        .unwrap();
        let (mut a, _link, rx) = app_with(super::launch_for(&hello), false);
        ready(&mut a, &rx);
        let new = &fake.received("session/new")[0]["params"];
        assert_eq!(new.get("systemPrompt").is_some(), sent, "version {version}: {new}");
        let _ = a.finish(0, None);
    }
}

/// S8b (the pane's half): the vendor's child gets a name the
/// launch kept (not in `env_remove`: the person's own key, set for the
/// launch) and lacks one the launch removes (inherited from the daemon).
#[test]
fn the_vendor_child_keeps_a_kept_name_and_loses_a_removed_one() {
    // nextest gives each test its own process: these are this test's alone.
    std::env::set_var("XAI_API_KEY", "a-key-in-the-panes-env");
    for removed in [false, true] {
        let mut sc = json!({"steps": handshake()});
        sc["echo_env"] = json!(["XAI_API_KEY"]);
        let fake = Fake::new(&format!("cred-{removed}"), sc);
        let mut launch = fake.launch();
        launch.env_remove = if removed { vec!["XAI_API_KEY".into()] } else { vec![] };
        let (mut a, _link, rx) = app_with(launch, true);
        ready(&mut a, &rx);
        let start = fake.lines().into_iter().find_map(|l| l.get("start").cloned()).expect("started");
        let names: Vec<String> = start["env_names"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        assert_eq!(names.iter().any(|n| n == "XAI_API_KEY"), !removed, "removed={removed}: {names:?}");
        if !removed {
            assert_eq!(start["env"]["XAI_API_KEY"], "a-key-in-the-panes-env");
        }
        let _ = a.finish(0, None);
    }
}

/// The launch's resume (S5b): a launch naming a vendor session
/// opens that one session. Here the agent advertises only `loadSession`:
/// the pane loads the session by protocol (`session/load`, the id the
/// launch named), never opens a new one, and the next message is taken
/// on it.
#[test]
fn a_launch_resume_loads_the_named_session_when_the_agent_offers_load() {
    let mut caps = init();
    caps["agentCapabilities"] = json!({"loadSession": true, "sessionCapabilities": {"close": {}}});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": caps}),
        json!({"expect": "session/load", "as": "l"}),
        json!({"reply": "l", "result": {}}),
        json!({"expect": "session/prompt", "as": "p"}),
        chunk("on the loaded session"),
        json!({"reply": "p", "result": {"stopReason": "end_turn"}}),
    ];
    let fake = Fake::new("launch-resume-load", json!({"steps": steps}));
    let mut launch = fake.launch();
    // Of grok's shape (a UUID), or nothing starts.
    launch.resume_vendor_session_id = Some(H1.into());
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    pump(&mut a, &rx, "the named session to load", T, |a| a.phase == Phase::Ready);
    assert_eq!(fake.received("session/load")[0]["params"]["sessionId"], H1, "the launch's own id");
    assert!(fake.received("session/new").is_empty(), "never a new vendor session");
    assert_eq!(a.session.as_ref().and_then(|s| s.vendor_session_id.as_deref()), Some(H1));
    a.on_command(deliver(1, "go on"));
    pump(&mut a, &rx, "the message on the loaded session", T, |_| matches!(acks_for(&link, 1).last(), Some(AckResult::Accepted { .. })));
    let _ = a.finish(0, None);
}

/// The launch's resume (S5b) with an agent that offers neither
/// `loadSession` nor `resume`: the launch fails loudly with the named
/// reason (`resume_unsupported`), its held message fails with it, and
/// nothing is started in its place: no new vendor session, no raw CLI.
#[test]
fn a_launch_resume_the_agent_cannot_do_fails_loudly_and_starts_nothing() {
    let mut caps = init();
    caps["agentCapabilities"] = json!({"sessionCapabilities": {"close": {}}});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": caps}),
        json!({"hang": true}),
    ];
    let fake = Fake::new("launch-resume-none", json!({"steps": steps}));
    let mut launch = fake.launch();
    launch.resume_vendor_session_id = Some(H1.into());
    // The vendor's own app could resume it, and still nothing opens in its
    // place: the launch asked for this session through the protocol.
    let out = std::env::temp_dir().join(format!("k5a-raw-none-{}", std::process::id()));
    let _ = std::fs::remove_file(&out);
    launch.raw_argv = vec!["/bin/sh".into(), "-c".into(), format!("printf new > {}", out.display())];
    launch.raw_resume_argv = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("printf %s \"$1\" > {}", out.display()),
        "sh".into(),
        k5_agent_link::launch::SESSION_ID_PLACEHOLDER.into(),
    ]);
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    a.on_command(deliver(1, "held while it opens"));
    pump(&mut a, &rx, "the resume to fail", T, |a| a.phase == Phase::Error);
    assert!(
        matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::ResumeUnsupported), .. }]),
        "the held message fails with the reason: {:?}",
        acks_for(&link, 1)
    );
    assert!(fake.received("session/new").is_empty(), "never a new vendor session in its place");
    assert!(fake.received("session/load").is_empty() && fake.received("session/resume").is_empty());
    assert!(a.raw.is_none(), "no raw fallback either");
    assert!(!out.exists(), "the vendor's own app never ran");
    let screen = printed(&mut a);
    assert!(screen.contains("could not be resumed (resume_unsupported)") && screen.contains("No new session was started"), "{screen}");
    let _ = a.finish(0, None);
    let _ = std::fs::remove_file(&out);
}

/// The launch resumes a session and the agent answers its load
/// with "not signed in" (-32000): a sign-in, as at `session/new`, never a
/// failed resume. The pane says sign in, the held message fails naming
/// it, no `resume_failed` goes to the daemon (which would distrust a good
/// pin), and no new session is opened in its place.
#[test]
fn a_launch_resume_refused_for_sign_in_asks_for_sign_in_and_keeps_the_pin() {
    let mut caps = init();
    caps["agentCapabilities"] = json!({"loadSession": true, "sessionCapabilities": {"close": {}}});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": caps}),
        json!({"expect": "session/load", "as": "l"}),
        json!({"reply": "l", "error": {"code": -32000, "message": "Authentication required"}}),
        json!({"hang": true}),
    ];
    let fake = Fake::new("launch-resume-signin", json!({"steps": steps}));
    let mut launch = fake.launch();
    launch.resume_vendor_session_id = Some(H1.into());
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    a.on_command(deliver(1, "held while it opens"));
    pump(&mut a, &rx, "the load to be refused", T, |a| a.phase == Phase::Error);
    let kinds: Vec<ErrorKind> = link.queued_events().into_iter().filter_map(|e| if let Event::Error(r) = e { Some(r.error_kind) } else { None }).collect();
    assert!(kinds.contains(&ErrorKind::SignInRequired), "a sign-in: {kinds:?}");
    assert!(!kinds.iter().any(|k| matches!(k, ErrorKind::ResumeFailed | ErrorKind::ResumeUnsupported)), "never a failed resume: {kinds:?}");
    assert!(
        matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::SignInRequired), .. }]),
        "the held message fails naming sign-in: {:?}",
        acks_for(&link, 1)
    );
    assert!(fake.received("session/new").is_empty(), "no new session in its place");
    let _ = a.finish(0, None);
}

/// A launch whose resume id is not of its agent's shape (grok:
/// a UUID) starts nothing: no vendor CLI is spawned (the fake never runs),
/// the held message fails with the resume reason, and the pane says so.
#[test]
fn a_launch_resume_with_an_id_of_another_shape_starts_nothing() {
    for bad in ["--help", " ", "id with spaces", "a;b", "vendor-v1"] {
        let fake = Fake::new("launch-resume-shape", json!({"steps": [{"expect": "initialize", "as": "i"}, {"reply": "i", "result": init()}, {"hang": true}]}));
        let mut launch = fake.launch();
        launch.resume_vendor_session_id = Some(bad.into());
        let (mut a, link, rx) = app_with(launch, false);
        a.open(None);
        a.on_command(deliver(1, "held while it opens"));
        pump(&mut a, &rx, "the launch to fail", T, |a| a.phase == Phase::Error);
        std::thread::sleep(Duration::from_millis(300));
        assert!(fake.lines().is_empty(), "{bad:?}: the vendor CLI never ran");
        assert!(
            matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::ResumeUnsupported), .. }]),
            "{bad:?}: the held message fails with the resume reason: {:?}",
            acks_for(&link, 1)
        );
        let screen = printed(&mut a);
        assert!(screen.contains("not of this agent's shape") && screen.contains("No new session was started"), "{bad:?}: {screen}");
        let _ = a.finish(0, None);
    }
}

/// A Grok session id (a UUID, as the shape rule wants for grok).
const H1: &str = "5c0f7a1e-3b2d-4c6e-8f9a-1b2c3d4e5f60";

/// A resume launch whose protocol never starts (the agent exits at start)
/// falls back to the vendor's own app on the SAME session, through the
/// resume line with the launch's id; never a new session. The held message
/// is refused for the raw CLI, as any fallback.
#[test]
fn a_resume_launch_whose_protocol_fails_opens_the_raw_cli_on_that_session() {
    let fake = Fake::new("resume-crash", json!({"steps": [{"stderr": "example: cannot start"}, {"sleep_ms": 200}, {"exit": 2}]}));
    let out = std::env::temp_dir().join(format!("k5a-raw-argv-{}", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let mut launch = fake.launch();
    launch.resume_vendor_session_id = Some(H1.into());
    launch.raw_argv = vec!["/bin/sh".into(), "-c".into(), format!("printf new > {}", out.display())];
    launch.raw_resume_argv = Some(vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("printf %s \"$1\" > {}", out.display()),
        "sh".into(),
        k5_agent_link::launch::SESSION_ID_PLACEHOLDER.into(),
    ]);
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    a.on_command(deliver(1, "held while it opens"));
    pump(&mut a, &rx, "the fallback to finish", T, |a| a.exit.is_some());
    assert_eq!(std::fs::read_to_string(&out).unwrap_or_default(), H1, "the raw app resumed the launch's session");
    assert!(fake.received("session/new").is_empty(), "never a new vendor session");
    assert!(matches!(acks_for(&link, 1).as_slice(), [AckResult::Refused { .. }]), "held for the raw CLI");
    let _ = std::fs::remove_file(&out);
}

/// When the vendor's own app has no resume line, a resume launch whose
/// protocol never starts opens nothing (no new session in its place), and
/// its held message fails with the resume reason, which its sender can act
/// on.
#[test]
fn a_resume_launch_with_no_raw_resume_line_never_opens_a_new_session() {
    let fake = Fake::new("resume-crash-nol", json!({"steps": [{"stderr": "example: cannot start"}, {"sleep_ms": 200}, {"exit": 2}]}));
    let out = std::env::temp_dir().join(format!("k5a-raw-new-{}", std::process::id()));
    let _ = std::fs::remove_file(&out);
    let mut launch = fake.launch();
    launch.resume_vendor_session_id = Some(H1.into());
    launch.raw_argv = vec!["/bin/sh".into(), "-c".into(), format!("printf new > {}", out.display())];
    launch.raw_resume_argv = None;
    let (mut a, link, rx) = app_with(launch, false);
    a.open(None);
    a.on_command(deliver(1, "held while it opens"));
    pump(&mut a, &rx, "the open to fail", T, |a| a.phase == Phase::Error);
    assert!(
        matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::ResumeUnsupported), .. }]),
        "the held message fails with the resume reason: {:?}",
        acks_for(&link, 1)
    );
    assert!(!out.exists(), "the vendor's app was never started on a new session");
    assert!(a.raw.is_none());
    assert!(printed(&mut a).contains("No new session was started"));
    // The protocol failed, not the session: nothing tells the
    // daemon the resume failed (it would distrust a good pin).
    let kinds: Vec<ErrorKind> = link.queued_events().into_iter().filter_map(|e| if let Event::Error(r) = e { Some(r.error_kind) } else { None }).collect();
    assert!(!kinds.iter().any(|k| matches!(k, ErrorKind::ResumeFailed | ErrorKind::ResumeUnsupported)), "no failed resume sent: {kinds:?}");
}

/// Ids the shape rule refuses for grok: a flag, shell and `.cmd` launcher
/// metacharacters, an over-long id, and an id that is not a UUID.
fn badly_shaped() -> Vec<String> {
    let mut v: Vec<String> = ["-rf", "--resume", "x&y", "x|y", "x<y", "x>y", "x^y", "x%y", "x\"y", "vendor-not-a-uuid"].iter().map(|s| s.to_string()).collect();
    v.push("a".repeat(257));
    v
}

/// The pane's half: a resume launch whose id is not of the vendor's shape
/// never puts it on the raw CLI's line. Its protocol fails at start; the
/// raw resume line is not run with that id, nor is a new session opened in
/// its place; the held message fails with the resume reason.
#[test]
fn a_badly_shaped_launch_resume_id_never_reaches_the_raw_cli() {
    for (i, bad) in badly_shaped().into_iter().enumerate() {
        let fake = Fake::new(&format!("resume-bad-{i}"), json!({"steps": [{"stderr": "example: cannot start"}, {"sleep_ms": 100}, {"exit": 2}]}));
        let out = std::env::temp_dir().join(format!("k5a-raw-bad-{}-{i}", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let mut launch = fake.launch();
        launch.resume_vendor_session_id = Some(bad.clone());
        launch.raw_argv = vec!["/bin/sh".into(), "-c".into(), format!("printf new > {}", out.display())];
        launch.raw_resume_argv = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("printf %s \"$1\" > {}", out.display()),
            "sh".into(),
            k5_agent_link::launch::SESSION_ID_PLACEHOLDER.into(),
        ]);
        let (mut a, link, rx) = app_with(launch, false);
        a.open(None);
        a.on_command(deliver(1, "held while it opens"));
        pump(&mut a, &rx, "the open to fail", T, |a| a.phase == Phase::Error || a.exit.is_some());
        assert!(!out.exists(), "{bad:?}: no raw CLI was started, with the id or on a new session");
        assert!(a.raw.is_none(), "{bad:?}");
        assert!(
            matches!(acks_for(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::ResumeUnsupported), .. }]),
            "{bad:?}: the held message fails with the resume reason: {:?}",
            acks_for(&link, 1)
        );
        let _ = a.finish(0, None);
    }
}

/// The raw fallback: an id the agent reported over the protocol that is not
/// of the vendor's shape never reaches the raw CLI's line; the person's raw
/// CLI opens on a new session instead.
#[test]
fn a_badly_shaped_protocol_session_id_never_reaches_the_raw_cli() {
    for (i, bad) in ["-rf", "x&y", "x\"y", "vendor-not-a-uuid"].into_iter().enumerate() {
        let mut steps = vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init()}), json!({"expect": "session/new", "as": "n"})];
        steps.push(json!({"reply": "n", "result": {"sessionId": bad}}));
        steps.push(json!({"hang": true}));
        let fake = Fake::new(&format!("raw-bad-{i}"), json!({"steps": steps}));
        let out = std::env::temp_dir().join(format!("k5a-raw-pbad-{}-{i}", std::process::id()));
        let _ = std::fs::remove_file(&out);
        let mut launch = fake.launch();
        launch.raw_argv = vec!["/bin/sh".into(), "-c".into(), format!("printf new > {}", out.display())];
        launch.raw_resume_argv = Some(vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("printf %s \"$1\" > {}", out.display()),
            "sh".into(),
            k5_agent_link::launch::SESSION_ID_PLACEHOLDER.into(),
        ]);
        let (mut a, _link, rx) = app_with(launch, false);
        a.open(None);
        pump(&mut a, &rx, "the session to open", T, |a| a.phase == Phase::Ready);
        assert_eq!(a.session.as_ref().and_then(|s| s.vendor_session_id.as_deref()), Some(bad), "the agent's own report");
        a.enter_raw(Purpose::Raw);
        pump(&mut a, &rx, "the raw CLI to run", T, |_| std::fs::read_to_string(&out).is_ok_and(|s| !s.is_empty()));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "new", "{bad:?}: a new session, never the id on the line");
        let _ = std::fs::remove_file(&out);
        let _ = a.finish(0, None);
    }
}
