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
        serde_json::from_value(json!({
            "harness": "grok",
            "protocol_argv": [fake_bin(), "acp", "--scenario", self.scenario, "--log", self.log],
            "raw_argv": ["true"],
            "login_argv": ["grok", "login", "--device-auth"],
            "approval_mode": "ask",
            "env_set": [["K5_PANE_CLAIM", "must-not-pass"], ["K5_TEST_SET", "yes"]],
            "profile": {"no_response_timeout_secs": 30, "cancel_grace_secs": 10}
        }))
        .unwrap()
    }
}

fn app_on(fake: &Fake, headless: bool) -> (App, Arc<Link>, Receiver<Msg>) {
    let launch = fake.launch();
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
           "agentInfo": {"name": "fake-agent", "version": "1.0.92"}, "authMethods": []})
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
    pump(&mut a, &rx, "the turn to end", T, |a| !a.starting && a.turn.is_none() && a.abandoned_start.is_none() && !a.ended_turns.is_empty());
    // The cancelled result counts as evidence: accepted, then interrupted.
    let acks = acks_for(&link, 1);
    assert!(matches!(acks.last(), Some(AckResult::Accepted { turn_id: Some(_) })), "{acks:?}");
    let ended = link.queued_events().into_iter().find_map(|e| match e {
        Event::TurnEnded(t) => Some(t),
        _ => None,
    });
    assert_eq!(ended.map(|t| t.outcome), Some(TurnOutcome::Interrupted));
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
    let fake = Fake::seed("grok-unauth.json");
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
