//! The ACP driver against the fake agent (`k5-agent-fake`, built first and
//! named by `K5_AGENT_FAKE_BIN`). No vendor CLI, no account, no skip.
//! Covered: a message held during a turn, never steered; never-ask; resume
//! by protocol; handshake failures; reasoning; sign-in; deadlines; Esc on a
//! slow agent, the driver's half.

#![cfg(unix)]

mod common;

use std::future::Future;
use std::time::{Duration, Instant};

use common::*;
use k5_agent_acp::AuditKind;
use k5_agent_proto::{ApprovalMode, Driver, ErrorKind, ResumeKind};
use serde_json::{json, Value};

const T: Duration = Duration::from_secs(10);

fn opened(a: &Agent, mode: ApprovalMode, lines: &Lines) -> (k5_agent_acp::AcpDriver, Events) {
    let mut d = driver(lines);
    let ev = Events::default();
    block_on(d.open(a.params(mode), Box::new(ev.clone()))).expect("open");
    block_on(d.new_session()).expect("new session");
    (d, ev)
}

fn has_kind(vs: &[Value], kind: &str) -> bool {
    vs.iter().any(|v| v["kind"] == kind)
}

fn turn_ended(vs: &[Value]) -> Option<Value> {
    vs.iter().find(|v| v["kind"] == "turn_ended").cloned()
}

// ── the handshake ───────────────────────────────────────────────────────

#[test]
fn the_handshake_names_k5_agent_offers_no_fs_or_terminal_and_sends_no_mcp_servers() {
    let a = Agent::new("handshake", scenario(handshake(init_result())));
    let lines = Lines::default();
    let mut d = driver(&lines);
    let ev = Events::default();
    let info = block_on(d.open(a.params(ApprovalMode::Ask), Box::new(ev.clone()))).expect("open");
    assert_eq!((info.protocol_name.as_str(), info.protocol_version.as_str(), info.cli_version.as_str()), ("acp", "1", "1.2.3"));
    assert!(info.capabilities.load && info.capabilities.resume && info.capabilities.images && !info.capabilities.steer);
    let s = block_on(d.new_session()).expect("new session");
    assert_eq!(s.vendor_session_id.as_deref(), Some("fake-session-1"));
    let init = &a.received("initialize")[0]["params"];
    assert_eq!(init["clientInfo"]["name"], "k5-agent");
    assert_eq!(init["clientCapabilities"]["auth"]["terminal"], true);
    assert_eq!(init["clientCapabilities"]["terminal"], false);
    assert_eq!(init["clientCapabilities"]["fs"], json!({"readTextFile": false, "writeTextFile": false}));
    let new = &a.received("session/new")[0]["params"];
    assert_eq!(new["mcpServers"], json!([]));
    assert_eq!(new["cwd"], path_str(&a.dir));
    // The session event names the vendor's own id.
    assert!(ev.values().iter().any(|v| v["kind"] == "session" && v["vendor_session_id"] == "fake-session-1"));
    block_on(d.close()).unwrap();
}

#[test]
fn the_child_runs_in_cwd_with_variables_removed_and_set_and_the_never_ask_command_only_in_never_mode() {
    // nextest runs each test in its own process: this variable is this
    // test's alone. The claim must never reach the vendor CLI.
    std::env::set_var("K2_PANE_CLAIM", "example-claim");
    for mode in [ApprovalMode::Never, ApprovalMode::Ask] {
        let mut sc = scenario(handshake(init_result()));
        sc["echo_env"] = json!(["K5_TEST_SET", "K5_TEST_KEEP"]);
        let a = Agent::new("env", sc);
        let mut p = a.params(mode);
        p.env_remove = vec!["K2_PANE_CLAIM".into(), "HOME_NOT_THERE".into()];
        p.env_set = vec![("K5_TEST_SET".into(), "on".into())];
        // The whole command, the flag before the rest (as a vendor's flag may
        // have to sit before a subcommand).
        let mut never = a.argv();
        never.insert(2, "--example-always-approve".into());
        p.profile.never_ask_argv = Some(never);
        let lines = Lines::default();
        let mut d = driver(&lines);
        block_on(d.open(p, Box::new(Events::default()))).expect("open");
        let start = a.start();
        assert_eq!(start["cwd"], path_str(&std::fs::canonicalize(&a.dir).unwrap()));
        assert_eq!(start["env"]["K5_TEST_SET"], "on");
        let names: Vec<&str> = start["env_names"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(!names.contains(&"K2_PANE_CLAIM"));
        let argv: Vec<&str> = start["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(argv.contains(&"--example-always-approve"), mode == ApprovalMode::Never, "{mode:?}: {argv:?}");
        if mode == ApprovalMode::Never {
            assert_eq!(argv[2], "--example-always-approve", "used whole, nothing appended: {argv:?}");
        }
        block_on(d.close()).unwrap();
    }
}

#[test]
fn the_raw_initialize_meta_never_reaches_an_event_and_models_come_only_from_a_listed_extension() {
    for listed in [true, false] {
        let a = Agent::from_seed("config-silent.json");
        let lines = Lines::default();
        let mut d = driver(&lines);
        let ev = Events::default();
        let mut p = a.params(ApprovalMode::Ask);
        if listed {
            p.profile.extensions = vec![k5_agent_acp::META_MODEL_STATE.into(), k5_agent_acp::META_AGENT_VERSION.into()];
        }
        let info = block_on(d.open(p, Box::new(ev.clone()))).expect("open");
        if listed {
            assert_eq!(info.models.len(), 2);
            assert_eq!(info.model.as_deref(), Some("model-beta"));
            assert_eq!(info.cli_version, "9.9.9");
        } else {
            // The extension not allowed by the profile: the field is
            // ignored, with no error.
            assert!(info.models.is_empty() && info.model.is_none());
            assert_eq!(info.cli_version, "");
        }
        let s = block_on(d.new_session()).expect("new session");
        // The spec's model selector lists them either way.
        assert_eq!(s.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["model-alpha", "model-beta"]);
        let all = serde_json::to_string(&ev.values()).unwrap() + &serde_json::to_string(&lines.all()).unwrap();
        for secret in ["node-a.example", "/home/alice/work", "00000000-0000-4000-8000-00000000a11d", "availableCommands"] {
            assert!(!all.contains(secret), "{secret} reached an event or the log");
        }
        drop(d);
    }
}

// ── start-up faults ───────────────────────────────────────────────

#[test]
fn a_crash_before_initialize_is_handshake_failed_with_the_stderr_tail() {
    let a = Agent::new("crash-init", scenario(vec![json!({"stderr": "fatal: example config is broken"}), json!({"sleep_ms": 200}), json!({"exit": 3})]));
    let mut d = driver(&Lines::default());
    let e = block_on(d.open(a.params(ApprovalMode::Ask), Box::new(Events::default()))).expect_err("must fail");
    assert_eq!(e.kind, ErrorKind::HandshakeFailed, "{e}");
    assert!(e.message.contains("example config is broken"), "{e}");
}

#[test]
fn a_hang_before_initialize_fails_within_the_deadline_and_a_slow_start_does_not() {
    let a = Agent::new("hang-init", scenario(vec![json!({"hang": true})]));
    let mut d = driver(&Lines::default()).with_deadlines(short_deadlines());
    let t = Instant::now();
    let e = block_on(d.open(a.params(ApprovalMode::Ask), Box::new(Events::default()))).expect_err("must fail");
    assert_eq!(e.kind, ErrorKind::RequestTimeout, "{e}");
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(e.message.contains("initialize"), "{e}");
    let pid = a.pid();
    assert!(wait_dead(pid, Duration::from_secs(5)), "the fake was ended after the failed open");

    let mut steps = vec![json!({"sleep_ms": 500})];
    steps.extend(handshake(init_result()));
    let slow = Agent::new("slow-init", scenario(steps));
    let mut d = driver(&Lines::default()).with_deadlines(short_deadlines());
    block_on(d.open(slow.params(ApprovalMode::Ask), Box::new(Events::default()))).expect("a slow start under the deadline");
    block_on(d.close()).unwrap();
}

#[test]
fn an_initialize_with_no_capabilities_is_capability_missing() {
    let a = Agent::new("no-caps", scenario(vec![json!({"expect": "initialize", "as": "init"}), json!({"reply": "init", "result": {"protocolVersion": 1}})]));
    let mut d = driver(&Lines::default());
    let e = block_on(d.open(a.params(ApprovalMode::Ask), Box::new(Events::default()))).expect_err("must fail");
    assert_eq!(e.kind, ErrorKind::CapabilityMissing, "{e}");
}

#[test]
fn faults_during_session_new_hang_and_crash() {
    let hang = Agent::new("new-hang", scenario(vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init_result()}), json!({"hang": true})]));
    let mut d = driver(&Lines::default()).with_deadlines(short_deadlines());
    block_on(d.open(hang.params(ApprovalMode::Ask), Box::new(Events::default()))).unwrap();
    let t = Instant::now();
    assert_eq!(block_on(d.new_session()).unwrap_err().kind, ErrorKind::RequestTimeout);
    assert!(t.elapsed() < Duration::from_secs(5));
    hang.wait_log("$/cancel_request", T, |l| l["in"]["method"] == "$/cancel_request");
    block_on(d.close()).unwrap();

    let crash = Agent::new("new-crash", scenario(vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init_result()}), json!({"expect": "session/new"}), json!({"exit": 1})]));
    let mut d = driver(&Lines::default());
    block_on(d.open(crash.params(ApprovalMode::Ask), Box::new(Events::default()))).unwrap();
    assert_eq!(block_on(d.new_session()).unwrap_err().kind, ErrorKind::ProcessExited);
}

// ── sign-in (#29e) ──────────────────────────────────────────────────────

#[test]
fn with_no_sign_in_it_is_sign_in_required_and_authenticate_is_never_sent() {
    let a = Agent::from_seed("authenticate-silent.json");
    let mut d = driver(&Lines::default());
    block_on(d.open(a.params(ApprovalMode::Never), Box::new(Events::default()))).unwrap();
    let e = block_on(d.new_session()).unwrap_err();
    assert_eq!(e.kind, ErrorKind::SignInRequired, "{e}");
    assert!(e.message.contains("no auth method id provided") && e.message.contains("sign-in command"), "{e}");
    // The agent lists no terminal method: the host uses its profile's command.
    assert_eq!(d.sign_in_command(), None);
    std::thread::sleep(Duration::from_millis(1700));
    assert!(a.received("authenticate").is_empty(), "authenticate must never be sent");
    block_on(d.close()).unwrap();
}

#[test]
fn an_agent_terminal_method_is_the_sign_in_command_argv_plus_args_with_env() {
    let a = Agent::from_seed("unauth-terminal-method.json");
    let mut d = driver(&Lines::default());
    let p = a.params(ApprovalMode::Ask);
    let base = p.argv.clone();
    block_on(d.open(p, Box::new(Events::default()))).unwrap();
    assert_eq!(block_on(d.new_session()).unwrap_err().kind, ErrorKind::SignInRequired);
    let s = d.sign_in_command().expect("the agent's terminal method");
    let mut want = base;
    want.push("--login".into());
    assert_eq!(s.argv, want);
    assert_eq!(s.env, [("EXAMPLE_LOGIN_MODE".to_owned(), "paste".to_owned())]);
    assert!(a.received("authenticate").is_empty());
    block_on(d.close()).unwrap();
}

/// The variables a sign-in method names come from the vendor: none of our
/// own names (`K2_`, `K5_`, `K2SO_`, any case) is kept, and none the launch removes comes back.
#[test]
fn a_sign_in_method_never_sets_our_names_or_one_the_launch_removes() {
    let a = Agent::from_seed("unauth-terminal-method-env.json");
    let mut d = driver(&Lines::default());
    let mut p = a.params(ApprovalMode::Ask);
    p.env_remove = vec!["EXAMPLE_API_KEY".into()];
    block_on(d.open(p, Box::new(Events::default()))).unwrap();
    assert_eq!(block_on(d.new_session()).unwrap_err().kind, ErrorKind::SignInRequired);
    let s = d.sign_in_command().expect("the agent's terminal method");
    assert_eq!(s.env, [("EXAMPLE_LOGIN_MODE".to_owned(), "paste".to_owned())]);
    block_on(d.close()).unwrap();
}

// ── resume and load ───────────────────────────────────────────────

#[test]
fn an_unknown_session_on_resume_is_resume_failed_and_a_new_session_still_opens() {
    let a = Agent::from_seed("resume-unknown.json");
    let mut d = driver(&Lines::default());
    block_on(d.open(a.params(ApprovalMode::Ask), Box::new(Events::default()))).unwrap();
    let e = block_on(d.resume("gone-1".into())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::ResumeFailed, "{e}");
    assert!(e.message.contains("Path not found"), "the vendor's words go along: {e}");
    block_on(d.new_session()).expect("a new session after the failed resume");
    block_on(d.close()).unwrap();

    let l = Agent::from_seed("load-unknown.json");
    let mut d = driver(&Lines::default());
    block_on(d.open(l.params(ApprovalMode::Ask), Box::new(Events::default()))).unwrap();
    assert_eq!(block_on(d.resume("gone-2".into())).unwrap_err().kind, ErrorKind::ResumeFailed);
    assert_eq!(l.received("session/load").len(), 1, "load when resume is not advertised");
}

#[test]
fn resume_continues_the_same_vendor_id_by_protocol() {
    let mut steps = vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init_result()})];
    steps.push(json!({"expect": "session/resume", "as": "r"}));
    steps.push(json!({"reply": "r", "result": {}}));
    let a = Agent::new("resume-ok", json!({"session_id": "vendor-7", "steps": steps}));
    let mut d = driver(&Lines::default());
    let ev = Events::default();
    block_on(d.open(a.params(ApprovalMode::Ask), Box::new(ev.clone()))).unwrap();
    assert_eq!(block_on(d.resume("vendor-7".into())).unwrap(), ResumeKind::Resumed);
    assert_eq!(a.received("session/resume")[0]["params"]["sessionId"], "vendor-7");
    assert!(ev.values().iter().any(|v| v["kind"] == "session" && v["vendor_session_id"] == "vendor-7"));
    block_on(d.close()).unwrap();
}

#[test]
fn a_load_replay_is_never_reported_and_what_comes_after_it_is() {
    let mut init = init_result();
    init["agentCapabilities"]["sessionCapabilities"] = json!({});
    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init}),
        json!({"expect": "session/load", "as": "l"}),
        json!({"update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "old question"}}}),
        chunk("old answer from the past"),
        json!({"sleep_ms": 400}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "old-call", "title": "old tool", "status": "completed"}}),
        json!({"reply": "l", "result": {}}),
        json!({"sleep_ms": 100}),
        chunk("new, after the load"),
    ];
    let a = Agent::new("load-replay", scenario(steps));
    let mut d = driver(&Lines::default()).with_deadlines(short_deadlines());
    let ev = Events::default();
    block_on(d.open(a.params(ApprovalMode::Ask), Box::new(ev.clone()))).unwrap();
    assert_eq!(block_on(d.resume("fake-session-1".into())).unwrap(), ResumeKind::Loaded);
    let vs = ev.wait("the update after the load", T, |vs| vs.iter().any(|v| v["kind"] == "item_delta" && v["text"] == "new, after the load"));
    let text = serde_json::to_string(&vs).unwrap();
    assert!(!text.contains("old answer") && !text.contains("old-call"), "replayed history was reported: {text}");
    // With no turn in flight, it is a session item.
    assert!(vs.iter().any(|v| v["kind"] == "session_item"));
    block_on(d.close()).unwrap();
}

// ── turns: acceptance (§6.1) ────────────────────────────────────────

#[test]
fn start_turn_resolves_on_the_first_turn_kind_update_never_on_other_updates() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"update": {"sessionUpdate": "available_commands_update", "availableCommands": []}}),
        json!({"update": {"sessionUpdate": "usage_update", "used": 10, "size": 100}}),
        json!({"sleep_ms": 700}),
        chunk("Working on it"),
        json!({"sleep_ms": 1500}),
        chunk(" — done."),
        end("p", "end_turn"),
    ]);
    let a = Agent::new("accept", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let t = Instant::now();
    let turn = block_on(d.start_turn("do it".into(), Some("d-1".into()))).expect("accepted");
    let took = t.elapsed();
    assert!(took >= Duration::from_millis(650), "accepted on a non-turn update: {took:?}");
    assert!(took < Duration::from_millis(1800), "start_turn waited for the turn's end: {took:?}");
    assert!(turn_ended(&ev.values()).is_none(), "start_turn resolved before the turn's end");
    let vs = ev.wait_kind("turn_ended", T);
    let started = vs.iter().position(|v| v["kind"] == "turn_started").expect("turn_started");
    assert_eq!(vs[started]["delivery_id"], "d-1");
    let first_item = vs.iter().position(|v| v["kind"] == "item").unwrap();
    assert!(started < first_item, "turn_started before the turn's items");
    let end = turn_ended(&vs).unwrap();
    assert_eq!((end["outcome"].as_str(), end["delivery_id"].as_str(), end["turn_id"].as_str()), (Some("ok"), Some("d-1"), Some(turn.as_str())));
    assert!(end.get("usage").is_none(), "no per-turn usage from usage_update");
    block_on(d.close()).unwrap();
}

#[test]
fn a_prompt_result_before_any_update_is_accepted_and_ends_the_turn() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), end("p", "end_turn")]);
    let a = Agent::new("result-first", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("hi".into(), None)).expect("a result is evidence");
    let vs = ev.wait_kind("turn_ended", T);
    assert_eq!(turn_ended(&vs).unwrap()["outcome"], "ok");
    block_on(d.close()).unwrap();
}

#[test]
fn no_response_counts_from_ready_never_from_spawn_and_cancels_the_prompt() {
    let mut steps = vec![json!({"sleep_ms": 1500})];
    steps.extend(handshake(init_result()));
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"expect": "session/cancel"}), end("p", "cancelled")]);
    let a = Agent::new("no-response", scenario(steps));
    let lines = Lines::default();
    let mut d = driver(&lines);
    let ev = Events::default();
    let mut p = a.params(ApprovalMode::Ask);
    p.profile.no_response_timeout = Some(Duration::from_secs(1));
    block_on(d.open(p, Box::new(ev.clone()))).expect("a slow start is not a refusal");
    block_on(d.new_session()).unwrap();
    let t = Instant::now();
    let e = block_on(d.start_turn("anyone there?".into(), None)).unwrap_err();
    let took = t.elapsed();
    assert_eq!(e.kind, ErrorKind::NoResponse, "{e}");
    assert!(took >= Duration::from_millis(950) && took < Duration::from_millis(2500), "{took:?}");
    a.wait_log("session/cancel", T, |l| l["in"]["method"] == "session/cancel");
    // Its late reply is dropped: no turn events for it.
    std::thread::sleep(Duration::from_millis(300));
    assert!(!has_kind(&ev.values(), "turn_started") && !has_kind(&ev.values(), "turn_ended"), "{:?}", ev.kinds());
    block_on(d.close()).unwrap();
}

#[test]
fn a_dropped_start_turn_still_reports_the_turn_when_it_is_accepted() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"sleep_ms": 600}), chunk("late start"), end("p", "end_turn")]);
    let a = Agent::new("dropped-start", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    {
        // Poll once, then drop it: abandoned locally, never interrupted.
        let f = d.start_turn("hello".into(), Some("d-9".into()));
        let mut f = std::pin::pin!(f);
        let waker = std::task::Waker::noop();
        let _ = f.as_mut().poll(&mut std::task::Context::from_waker(waker));
    }
    let vs = ev.wait_kind("turn_ended", T);
    let started = vs.iter().find(|v| v["kind"] == "turn_started").expect("turn_started still comes");
    assert_eq!(started["delivery_id"], "d-9");
    assert!(a.received("session/cancel").is_empty(), "dropping the future never cancels the turn");
    block_on(d.close()).unwrap();
}

#[test]
fn while_a_turn_runs_steer_is_unsupported_so_the_host_holds_the_message() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), chunk("busy"), json!({"sleep_ms": 400}), end("p", "end_turn")]);
    let a = Agent::new("steer", scenario(steps));
    let (mut d, _ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("first".into(), None)).unwrap();
    assert_eq!(block_on(d.steer("second".into())).unwrap_err().kind, ErrorKind::SteerUnsupported);
    assert_eq!(a.received("session/prompt").len(), 1, "nothing was sent for the held message");
    block_on(d.close()).unwrap();
}

#[test]
fn after_a_cancel_the_next_prompt_waits_for_the_old_reply() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p1"}),
        chunk("one"),
        json!({"expect": "session/cancel"}),
        json!({"sleep_ms": 500}),
        chunk(" (still the first turn)"),
        end("p1", "cancelled"),
        json!({"expect": "session/prompt", "as": "p2"}),
        chunk("two"),
        end("p2", "end_turn"),
    ]);
    let a = Agent::new("after-cancel", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let t1 = block_on(d.start_turn("first".into(), None)).unwrap();
    block_on(d.interrupt()).expect("cancel written");
    let t2 = block_on(d.start_turn("second".into(), None)).expect("the second turn");
    assert_ne!(t1, t2);
    let vs = ev.wait("two turn ends", T, |vs| vs.iter().filter(|v| v["kind"] == "turn_ended").count() == 2);
    let ends: Vec<&Value> = vs.iter().filter(|v| v["kind"] == "turn_ended").collect();
    assert_eq!((ends[0]["turn_id"].as_str(), ends[0]["outcome"].as_str()), (Some(t1.as_str()), Some("interrupted")));
    // The late chunk belongs to the first turn.
    let late = vs.iter().find(|v| v["kind"] == "item_delta" && v["text"] == " (still the first turn)").unwrap();
    assert_eq!(late["turn_id"], t1.as_str());
    // The second prompt reached the agent only after the first reply was sent.
    let log = a.log_lines();
    let reply_ms = log.iter().find(|l| l["out"]["result"]["stopReason"] == "cancelled").unwrap()["ms"].as_u64().unwrap();
    let p2_ms = log.iter().filter(|l| l["in"]["method"] == "session/prompt").nth(1).unwrap()["ms"].as_u64().unwrap();
    assert!(p2_ms >= reply_ms, "the second prompt went before the first reply");
    block_on(d.close()).unwrap();
}

// ── turns: what is reported ─────────────────────────────────────────────

#[test]
fn reasoning_is_reported_where_sent_and_its_absence_is_no_error() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        thought("Let me think."),
        chunk("Answer."),
        end("p", "end_turn"),
        json!({"expect": "session/prompt", "as": "q"}),
        chunk("No reasoning this time."),
        end("q", "end_turn"),
    ]);
    let a = Agent::new("reasoning", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let t1 = block_on(d.start_turn("one".into(), None)).unwrap();
    ev.wait_kind("turn_ended", T);
    let t2 = block_on(d.start_turn("two".into(), None)).unwrap();
    let vs = ev.wait("two ends", T, |vs| vs.iter().filter(|v| v["kind"] == "turn_ended").count() == 2);
    let reasoning = |t: &str| vs.iter().any(|v| v["kind"] == "item" && v["turn_id"] == t && v["item"]["body"]["kind"] == "reasoning");
    assert!(reasoning(&t1));
    assert!(!reasoning(&t2));
    assert!(vs.iter().any(|v| v["kind"] == "item_delta" && v["field"] == "reasoning" && v["text"] == "Let me think."));
    assert!(!has_kind(&vs, "error"), "{vs:?}");
    block_on(d.close()).unwrap();
}

#[test]
fn a_tool_streams_its_output_an_edit_and_a_plan_and_open_items_settle_at_the_end() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"update": {"sessionUpdate": "plan", "entries": [{"content": "look", "priority": "high", "status": "in_progress"}]}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call-1", "title": "Run the tests", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make test"}}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call-1", "content": [{"type": "content", "content": {"type": "text", "text": "line 1\n"}}]}}),
        json!({"update": {"sessionUpdate": "tool_call_update", "toolCallId": "call-1", "content": [{"type": "content", "content": {"type": "text", "text": "line 1\nline 2\n"}}], "status": "completed"}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call-2", "title": "Edit a.txt", "kind": "edit", "status": "in_progress",
                "content": [{"type": "diff", "path": "a.txt", "oldText": "x\n", "newText": "y\n"}]}}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call-3", "title": "Never finishes", "kind": "read", "status": "pending"}}),
        end("p", "end_turn"),
    ]);
    let a = Agent::new("tools", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("go".into(), None)).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    let deltas: String = vs.iter().filter(|v| v["kind"] == "item_delta" && v["item_id"] == "call-1").map(|v| v["text"].as_str().unwrap()).collect();
    assert_eq!(deltas, "line 1\nline 2\n", "the output streams once, as it extends");
    let last = |id: &str| vs.iter().filter(|v| v["kind"] == "item" && v["item"]["id"] == id).last().cloned().unwrap();
    assert_eq!(last("call-1")["item"]["status"], "completed");
    assert_eq!(last("call-1")["item"]["body"]["input"]["command"], "make test");
    assert_eq!(last("call-2:edit:0")["item"]["body"]["change"]["kind"], "snippets");
    assert_eq!(last("call-3")["item"]["status"], "failed", "an open tool settles before turn_ended");
    assert_eq!(last("call-2")["item"]["status"], "failed");
    let end_at = vs.iter().position(|v| v["kind"] == "turn_ended").unwrap();
    let settled_at = vs.iter().rposition(|v| v["kind"] == "item" && v["item"]["id"] == "call-3").unwrap();
    assert!(settled_at < end_at);
    assert!(vs.iter().any(|v| v["kind"] == "item" && v["item"]["body"]["kind"] == "plan"));
    block_on(d.close()).unwrap();
}

#[test]
fn a_large_edit_goes_as_a_unified_diff_delta_never_as_snippets() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "big", "title": "Rewrite", "kind": "edit", "status": "completed",
               "content": [{"type": "diff", "path": "big.txt", "oldText": {"$repeat": ["old line\n", 40000]}, "newText": {"$repeat": ["new line\n", 40000]}}]}}),
        end("p", "end_turn"),
    ]);
    let a = Agent::new("big-edit", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("rewrite".into(), None)).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    let edits: Vec<&Value> = vs.iter().filter(|v| v["kind"] == "item" && v["item"]["body"]["kind"] == "file_edit").collect();
    assert!(!edits.is_empty());
    for e in &edits {
        assert_eq!(e["item"]["body"]["change"]["kind"], "unified_diff", "never snippets");
    }
    let diff: String = vs.iter().filter(|v| v["kind"] == "item_delta" && v["field"] == "diff").map(|v| v["text"].as_str().unwrap()).collect();
    assert!(diff.starts_with("--- a/big.txt\n+++ b/big.txt\n@@ -1,40000 +1,40000 @@\n-old line\n"), "{}", &diff[..80]);
    for v in &vs {
        assert!(serde_json::to_string(v).unwrap().len() < 1024 * 1024, "an event over the link's cap");
    }
    block_on(d.close()).unwrap();
}

#[test]
fn stop_reasons_map_to_outcomes_and_the_profile_failure_rule_applies() {
    let cases = [("refusal", "refused", "protocol", ""), ("max_tokens", "failed", "protocol", ""), ("end_turn", "failed", "profile", "Error: quota exceeded")];
    for (stop, outcome, source, text) in cases {
        let mut steps = handshake(init_result());
        steps.push(json!({"expect": "session/prompt", "as": "p"}));
        if !text.is_empty() {
            steps.push(chunk(text));
        }
        steps.push(end("p", stop));
        let a = Agent::new("stops", scenario(steps));
        let lines = Lines::default();
        let mut d = driver(&lines);
        let ev = Events::default();
        let mut p = a.params(ApprovalMode::Ask);
        p.profile.failure_patterns = vec!["quota exceeded".into()];
        block_on(d.open(p, Box::new(ev.clone()))).unwrap();
        block_on(d.new_session()).unwrap();
        block_on(d.start_turn("x".into(), None)).unwrap();
        let end = turn_ended(&ev.wait_kind("turn_ended", T)).unwrap();
        assert_eq!((end["outcome"].as_str(), end["outcome_source"].as_str(), end["stop_reason"].as_str()), (Some(outcome), Some(source), Some(stop)), "{stop}");
        block_on(d.close()).unwrap();
    }
}

#[test]
fn an_update_with_no_turn_in_flight_is_a_session_item() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"sleep_ms": 200}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "bg-1", "title": "Background build", "kind": "execute", "status": "in_progress"}}),
    ]);
    let a = Agent::new("out-of-turn", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let vs = ev.wait_kind("session_item", T);
    let s = vs.iter().find(|v| v["kind"] == "session_item").unwrap();
    assert_eq!(s["item"]["id"], "bg-1");
    assert!(!has_kind(&vs, "turn_started"));
    block_on(d.close()).unwrap();
}

#[test]
fn an_unknown_update_kind_and_a_malformed_line_never_end_the_connection() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"update": {"sessionUpdate": "example_future_kind", "whatever": "content-not-for-logs"}}),
        json!({"update": {"sessionUpdate": "example_future_kind", "whatever": 2}}),
        json!({"raw": "this line is not JSON {"}),
        chunk("still here"),
        end("p", "end_turn"),
    ]);
    let a = Agent::new("unknown-kind", scenario(steps));
    let lines = Lines::default();
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &lines);
    block_on(d.start_turn("x".into(), None)).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    assert_eq!(turn_ended(&vs).unwrap()["outcome"], "ok");
    assert!(!has_kind(&vs, "error"), "an unknown kind is not a failure: {vs:?}");
    block_on(d.close()).unwrap();
    let logged = lines.all();
    let first: Vec<&String> = logged.iter().filter(|l| l.contains("example_future_kind") && l.contains("not shown")).collect();
    assert_eq!(first.len(), 1, "logged once per kind: {logged:?}");
    assert!(logged.iter().any(|l| l.contains("example_future_kind × 2")), "the count, at the session's end: {logged:?}");
    assert!(logged.iter().all(|l| !l.contains("content-not-for-logs")), "never the content: {logged:?}");
}

#[test]
fn an_unknown_update_kind_produces_no_event() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"update": {"sessionUpdate": "example_future_kind", "text": "hello"}}),
        json!({"sleep_ms": 100}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "after", "title": "a known kind after it", "status": "in_progress"}}),
    ]);
    let a = Agent::new("unknown-no-event", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    // The known update after it is reported: the unknown one came first and
    // left nothing behind.
    let vs = ev.wait("the known update", T, |vs| vs.iter().any(|v| v["kind"] == "session_item"));
    assert_eq!(ev.kinds(), ["session", "session_item"], "{vs:?}");
    assert!(!serde_json::to_string(&vs).unwrap().contains("example_future_kind"));
    block_on(d.close()).unwrap();
}

// ── approvals ─────────────────────────────────────────────────

fn permission(options: Value) -> Vec<Value> {
    vec![
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "call-p", "title": "Run rm", "kind": "execute", "status": "pending", "rawInput": {"command": "rm -rf build/secret-dir"}}}),
        json!({"request": {"method": "session/request_permission", "params": {"sessionId": "$SESSION", "toolCall": {"toolCallId": "call-p", "title": "Run rm"}, "options": options}}, "as": "perm"}),
        json!({"expect_response": "perm", "within_ms": 8000}),
    ]
}

fn opts(kinds: &[&str]) -> Value {
    Value::Array(kinds.iter().map(|k| json!({"optionId": format!("opt-{k}"), "name": k, "kind": k})).collect())
}

#[test]
fn never_ask_answers_allow_once_at_once_reports_it_and_logs_no_content() {
    for (kinds, want) in [(vec!["reject_once", "allow_always", "allow_once"], "opt-allow_once"), (vec!["reject_once", "allow_always"], "opt-allow_always")] {
        let mut steps = handshake(init_result());
        steps.push(json!({"expect": "session/prompt", "as": "p"}));
        steps.extend(permission(opts(&kinds)));
        steps.push(end("p", "end_turn"));
        let a = Agent::new("never-ask", scenario(steps));
        let lines = Lines::default();
        let (mut d, ev) = opened(&a, ApprovalMode::Never, &lines);
        block_on(d.start_turn("clean up".into(), None)).unwrap();
        let vs = ev.wait_kind("turn_ended", T);
        let answer = a.responses().into_iter().find(|r| r["id"] == "fake-1").expect("answered");
        assert_eq!(answer["result"]["outcome"], json!({"outcome": "selected", "optionId": want}));
        let asked = vs.iter().position(|v| v["kind"] == "approval_asked").expect("approval_asked");
        let closed = vs.iter().position(|v| v["kind"] == "approval_closed").expect("approval_closed");
        assert!(asked < closed);
        assert_eq!(vs[closed]["answered_by"], "auto");
        assert_eq!(vs[closed]["option_id"], want);
        let logged = lines.all().join("\n");
        assert!(logged.contains("auto-answered") && logged.contains("fake-session-1") && logged.contains("execute"), "{logged}");
        assert!(!logged.contains("secret-dir"), "the content is never logged: {logged}");
        block_on(d.close()).unwrap();
    }
}

#[test]
fn never_ask_with_no_allow_option_and_ask_mode_never_answer_by_themselves() {
    for (mode, kinds) in [(ApprovalMode::Never, vec!["reject_once"]), (ApprovalMode::Ask, vec!["allow_once", "reject_once"])] {
        let mut steps = handshake(init_result());
        steps.push(json!({"expect": "session/prompt", "as": "p"}));
        steps.extend(permission(opts(&kinds)));
        steps.push(end("p", "end_turn"));
        let a = Agent::new("ask", scenario(steps));
        let lines = Lines::default();
        let (mut d, ev) = opened(&a, mode, &lines);
        block_on(d.start_turn("clean up".into(), None)).unwrap();
        let vs = ev.wait_kind("approval_asked", T);
        let asked = vs.iter().find(|v| v["kind"] == "approval_asked").unwrap().clone();
        std::thread::sleep(Duration::from_millis(500));
        assert!(a.responses().is_empty(), "{mode:?}: answered by itself");
        assert!(!has_kind(&ev.values(), "approval_closed"));
        assert!(lines.all().iter().all(|l| !l.contains("auto-answered")));
        let id = asked["request_id"].as_str().unwrap().to_owned();
        assert_eq!(block_on(d.respond(id.clone(), Some("opt-nope".into()), None)).unwrap_err().kind, ErrorKind::Unsupported);
        block_on(d.respond(id, Some("opt-reject_once".into()), None)).expect("the person's answer");
        ev.wait_kind("turn_ended", T);
        let answer = a.responses().into_iter().find(|r| r["id"] == "fake-1").unwrap();
        assert_eq!(answer["result"]["outcome"], json!({"outcome": "selected", "optionId": "opt-reject_once"}));
        block_on(d.close()).unwrap();
    }
}

#[test]
fn a_cancel_withdraws_open_requests_and_settles_the_tool_cancelled() {
    let mut steps = handshake(init_result());
    steps.push(json!({"expect": "session/prompt", "as": "p"}));
    steps.extend(permission(opts(&["allow_once"])));
    steps.extend([json!({"expect": "session/cancel"}), end("p", "cancelled")]);
    let a = Agent::new("cancel-perm", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("delete it".into(), None)).unwrap();
    ev.wait_kind("approval_asked", T);
    block_on(d.interrupt()).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    let answer = a.responses().into_iter().find(|r| r["id"] == "fake-1").expect("answered");
    assert_eq!(answer["result"]["outcome"], json!({"outcome": "cancelled"}));
    let closed = vs.iter().find(|v| v["kind"] == "approval_closed").expect("withdrawn");
    assert!(closed.get("answered_by").is_none());
    assert_eq!(turn_ended(&vs).unwrap()["outcome"], "interrupted");
    let tool = vs.iter().filter(|v| v["kind"] == "item" && v["item"]["id"] == "call-p").last().unwrap();
    assert_eq!(tool["item"]["status"], "cancelled");
    block_on(d.close()).unwrap();
}

#[test]
fn a_cancel_the_agent_ignores_leaves_the_turn_running() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), chunk("ignoring you"), json!({"sleep_ms": 800}), end("p", "end_turn")]);
    let a = Agent::new("cancel-ignored", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("x".into(), None)).unwrap();
    block_on(d.interrupt()).expect("written");
    let vs = ev.wait_kind("turn_ended", T);
    assert_eq!(turn_ended(&vs).unwrap()["outcome"], "ok", "the agent's word stands");
    block_on(d.close()).unwrap();
}

#[test]
fn fs_and_terminal_requests_are_refused_and_logged_without_content() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"request": {"method": "fs/read_text_file", "params": {"sessionId": "$SESSION", "path": "/home/alice/secret.txt"}}, "as": "r1"}),
        json!({"expect_response": "r1", "within_ms": 5000}),
        json!({"request": {"method": "terminal/create", "params": {"sessionId": "$SESSION", "command": "cat /home/alice/secret.txt"}}, "as": "r2"}),
        json!({"expect_response": "r2", "within_ms": 5000}),
    ]);
    let a = Agent::new("fs-refused", scenario(steps));
    let lines = Lines::default();
    let (mut d, _ev) = opened(&a, ApprovalMode::Never, &lines);
    a.wait_log("both answers", T, |l| l["in"]["id"] == "fake-2");
    for r in a.responses() {
        assert_eq!(r["error"]["code"], -32601, "{r}");
    }
    let logged = lines.all().join("\n");
    assert!(logged.contains("fs/read_text_file") && logged.contains("terminal/create") && logged.contains("fake-session-1"), "{logged}");
    assert!(!logged.contains("secret.txt"), "{logged}");
    block_on(d.close()).unwrap();
}

// ── deadlines (#29f) ────────────────────────────────────────────────────

#[test]
fn a_request_the_agent_never_answers_fails_within_its_deadline_and_says_why() {
    let a = Agent::from_seed("config-silent.json");
    let lines = Lines::default();
    let mut d = driver(&lines).with_deadlines(short_deadlines());
    block_on(d.open(a.params(ApprovalMode::Ask), Box::new(Events::default()))).unwrap();
    block_on(d.new_session()).unwrap();
    let t = Instant::now();
    let e = block_on(d.set_model("model-alpha".into())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::RequestTimeout, "{e}");
    assert!(e.message.contains("session/set_config_option"), "the error says why: {e}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    a.wait_log("$/cancel_request", T, |l| l["in"]["method"] == "$/cancel_request");
    block_on(d.close()).unwrap();
}

#[test]
fn an_agent_that_answers_cancel_request_with_an_error_keeps_working() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/set_config_option"}),
        json!({"expect": "$/cancel_request"}),
        json!({"send": {"id": null, "error": {"code": -32601, "message": "Method not found"}}}),
        json!({"expect": "session/prompt", "as": "p"}),
        end("p", "end_turn"),
    ]);
    let mut sc = scenario(steps);
    sc["steps"][3]["reply"] = json!("new");
    sc["steps"][3]["result"] = json!({"sessionId": "$SESSION", "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "m1", "options": [{"value": "m1", "name": "M1"}, {"value": "m2", "name": "M2"}]}]});
    let a = Agent::new("cancel-error", sc);
    let mut d = driver(&Lines::default()).with_deadlines(short_deadlines());
    let ev = Events::default();
    block_on(d.open(a.params(ApprovalMode::Ask), Box::new(ev.clone()))).unwrap();
    block_on(d.new_session()).unwrap();
    assert_eq!(block_on(d.set_model("m2".into())).unwrap_err().kind, ErrorKind::RequestTimeout);
    block_on(d.start_turn("still there?".into(), None)).expect("the connection survived the stray error");
    ev.wait_kind("turn_ended", T);
    block_on(d.close()).unwrap();
}

#[test]
fn set_model_uses_the_model_config_option_and_is_unsupported_without_one() {
    let mut steps = vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init_result()}), json!({"expect": "session/new", "as": "new"})];
    steps.push(json!({"reply": "new", "result": {"sessionId": "$SESSION", "configOptions": [{"id": "model-choice", "name": "Model", "category": "model", "type": "select", "currentValue": "m1", "options": [{"value": "m1", "name": "M1"}, {"value": "m2", "name": "M2"}]}]}}));
    steps.push(json!({"expect": "session/set_config_option", "as": "s"}));
    steps.push(json!({"reply": "s", "result": {"configOptions": [{"id": "model-choice", "name": "Model", "category": "model", "type": "select", "currentValue": "m2", "options": [{"value": "m1", "name": "M1"}, {"value": "m2", "name": "M2"}]}]}}));
    let a = Agent::new("set-model", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.set_model("m2".into())).expect("switched");
    let sent = &a.received("session/set_config_option")[0]["params"];
    assert_eq!((sent["configId"].as_str(), sent["value"].as_str()), (Some("model-choice"), Some("m2")));
    assert!(ev.values().iter().any(|v| v["kind"] == "session" && v["model"] == "m2"));
    block_on(d.close()).unwrap();

    let b = Agent::new("no-model", scenario(handshake(init_result())));
    let (mut d, _) = opened(&b, ApprovalMode::Ask, &Lines::default());
    assert_eq!(block_on(d.set_model("m2".into())).unwrap_err().kind, ErrorKind::Unsupported);
    block_on(d.close()).unwrap();
}

#[test]
fn a_prompt_for_a_session_the_agent_lost_resumes_once_then_fails_process_exited() {
    let a = Agent::from_seed("prompt-not-loaded.json");
    let (mut d, _ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let e = block_on(d.start_turn("hello?".into(), None)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::ProcessExited, "{e}");
    assert_eq!(a.received("session/resume").len(), 1, "one resume, no more");
    block_on(d.close()).unwrap();
}

// ── faults mid-turn, snapshot, close ────────────────────────────────────

#[test]
fn a_crash_mid_turn_ends_the_turn_failed_with_its_items_settled() {
    let mut steps = handshake(init_result());
    steps.extend([
        json!({"expect": "session/prompt", "as": "p"}),
        json!({"update": {"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Build", "kind": "execute", "status": "in_progress"}}),
        json!({"stderr": "panic: example crash"}),
        json!({"sleep_ms": 100}),
        json!({"exit": 101}),
    ]);
    let a = Agent::new("crash-mid", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    block_on(d.start_turn("build".into(), None)).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    let end = turn_ended(&vs).unwrap();
    assert_eq!(end["outcome"], "failed");
    assert!(end["stop_reason"].as_str().unwrap().contains("example crash"), "{end}");
    let tool = vs.iter().filter(|v| v["kind"] == "item" && v["item"]["id"] == "c1").last().unwrap();
    assert_eq!(tool["item"]["status"], "failed");
    let vs = ev.wait_kind("error", T);
    assert!(vs.iter().any(|v| v["kind"] == "error" && v["error_kind"] == "process_exited"));
    assert_eq!(block_on(d.start_turn("again".into(), None)).unwrap_err().kind, ErrorKind::ProcessExited);
    block_on(d.close()).unwrap();
}

#[test]
fn snapshot_states_the_session_the_turn_its_items_and_open_requests() {
    let mut steps = handshake(init_result());
    steps.push(json!({"expect": "session/prompt", "as": "p"}));
    steps.push(chunk("partial answer"));
    steps.extend(permission(opts(&["allow_once", "reject_once"])));
    steps.push(end("p", "end_turn"));
    let a = Agent::new("snapshot", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let turn = block_on(d.start_turn("x".into(), None)).unwrap();
    ev.wait_kind("approval_asked", T);
    let snap: Vec<Value> = block_on(d.snapshot()).unwrap().iter().map(|e| serde_json::to_value(e).unwrap()).collect();
    let kinds: Vec<&str> = snap.iter().map(|v| v["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds.first(), Some(&"session"));
    assert!(snap.iter().any(|v| v["kind"] == "turn_started" && v["turn_id"] == turn.as_str()));
    let msg = snap.iter().find(|v| v["kind"] == "item" && v["item"]["body"]["kind"] == "agent_message").unwrap();
    assert_eq!(msg["item"]["body"]["text"], "partial answer", "whole, not a delta");
    assert!(snap.iter().any(|v| v["kind"] == "approval_asked"));
    let id = snap.iter().find(|v| v["kind"] == "approval_asked").unwrap()["request_id"].as_str().unwrap().to_owned();
    block_on(d.respond(id, Some("opt-allow_once".into()), None)).unwrap();
    ev.wait_kind("turn_ended", T);
    block_on(d.close()).unwrap();
}

#[test]
fn close_ends_a_child_that_ignores_stdin_with_term_and_a_drop_kills_at_once() {
    let mut steps = handshake(init_result());
    steps.push(json!({"hang": "ignore_eof"}));
    let a = Agent::new("close-term", scenario(steps.clone()));
    let (mut d, _) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let pid = a.pid();
    let t = Instant::now();
    block_on(d.close()).unwrap();
    // session/close's 5 s, the connection's 1 s, then 1 s before TERM.
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    assert!(wait_dead(pid, Duration::from_secs(2)), "the child survived close");
    assert!(a.received("session/close").len() == 1, "session/close was asked for");

    let b = Agent::new("drop-kill", scenario(steps));
    let (d, _) = opened(&b, ApprovalMode::Ask, &Lines::default());
    let pid = b.pid();
    drop(d);
    assert!(wait_dead(pid, Duration::from_secs(2)), "a dropped driver kills the group at once");
}

#[test]
fn the_launch_model_is_asked_for_and_never_fails_the_launch() {
    let mut steps = vec![json!({"expect": "initialize", "as": "i"}), json!({"reply": "i", "result": init_result()}), json!({"expect": "session/new", "as": "new"})];
    steps.push(json!({"reply": "new", "result": {"sessionId": "$SESSION", "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": "m1", "options": [{"value": "m1", "name": "M1"}]}]}}));
    steps.push(json!({"expect": "session/set_config_option", "as": "s"}));
    steps.push(json!({"reply": "s", "error": {"code": -32602, "message": "unknown model"}}));
    let a = Agent::new("launch-model", scenario(steps));
    let lines = Lines::default();
    let mut d = driver(&lines);
    let mut p = a.params(ApprovalMode::Ask);
    p.model = Some("m9".into());
    block_on(d.open(p, Box::new(Events::default()))).unwrap();
    block_on(d.new_session()).expect("a refused model never fails the launch");
    a.wait_log("the model request", T, |l| l["in"]["method"] == "session/set_config_option");
    block_on(d.close()).unwrap();
}

// ── a dropped start that fails, no allow after a cancel, audits ──

/// Poll `start_turn` once, then drop it: the pane's driver thread does this
/// to run an urgent call.
fn start_and_drop(d: &mut k5_agent_acp::AcpDriver, text: &str, delivery: &str) {
    let f = d.start_turn(text.into(), Some(delivery.into()));
    let mut f = std::pin::pin!(f);
    let _ = f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop()));
}

fn only_turn_ended(vs: &[Value]) -> Value {
    assert!(!has_kind(vs, "turn_started"), "a failed start is never started: {vs:?}");
    turn_ended(vs).expect("turn_ended")
}

#[test]
fn a_dropped_start_the_agent_refuses_ends_failed_with_its_delivery_id() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"sleep_ms": 300}), json!({"reply": "p", "error": {"code": -32603, "message": "Internal error"}})]);
    let a = Agent::new("dropped-refused", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    start_and_drop(&mut d, "hello", "d-1");
    let end = only_turn_ended(&ev.wait_kind("turn_ended", T));
    assert_eq!((end["outcome"].as_str(), end["delivery_id"].as_str()), (Some("failed"), Some("d-1")));
    assert!(end["stop_reason"].as_str().unwrap().starts_with("vendor_error: "), "{end}");
    block_on(d.close()).unwrap();
}

#[test]
fn a_dropped_start_with_no_response_ends_failed_and_the_prompt_is_cancelled() {
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"hang": true})]);
    let a = Agent::new("dropped-silent", scenario(steps));
    let lines = Lines::default();
    let mut d = driver(&lines);
    let ev = Events::default();
    let mut p = a.params(ApprovalMode::Ask);
    p.profile.no_response_timeout = Some(Duration::from_millis(700));
    block_on(d.open(p, Box::new(ev.clone()))).unwrap();
    block_on(d.new_session()).unwrap();
    start_and_drop(&mut d, "hello", "d-2");
    let end = only_turn_ended(&ev.wait_kind("turn_ended", T));
    assert_eq!((end["outcome"].as_str(), end["delivery_id"].as_str()), (Some("failed"), Some("d-2")));
    assert!(end["stop_reason"].as_str().unwrap().starts_with("no_response: "), "{end}");
    a.wait_log("session/cancel", T, |l| l["in"]["method"] == "session/cancel");
    drop(d);
}

#[test]
fn a_prompt_cancelled_before_any_evidence_is_never_accepted() {
    // The caller still waiting: start_turn fails.
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), end("p", "cancelled")]);
    let a = Agent::new("cancelled-first", scenario(steps));
    let (mut d, ev) = opened(&a, ApprovalMode::Ask, &Lines::default());
    let e = block_on(d.start_turn("x".into(), Some("d-3".into()))).unwrap_err();
    assert!(e.message.contains("interrupted before the agent took it"), "{e}");
    assert!(!has_kind(&ev.values(), "turn_started"));
    block_on(d.close()).unwrap();

    // The caller gone (the pane's Esc): turn_ended, interrupted, never started.
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"expect": "session/cancel"}), end("p", "cancelled")]);
    let b = Agent::new("cancelled-dropped", scenario(steps));
    let (mut d, ev) = opened(&b, ApprovalMode::Ask, &Lines::default());
    start_and_drop(&mut d, "x", "d-4");
    block_on(d.interrupt()).unwrap();
    let end = only_turn_ended(&ev.wait_kind("turn_ended", T));
    assert_eq!((end["outcome"].as_str(), end["delivery_id"].as_str()), (Some("interrupted"), Some("d-4")));
    assert!(end["stop_reason"].as_str().unwrap().contains("interrupted before the agent took it"), "{end}");
    block_on(d.close()).unwrap();
}

fn perm_request(session: &str) -> Vec<Value> {
    vec![
        json!({"request": {"method": "session/request_permission", "params": {"sessionId": session, "toolCall": {"toolCallId": "late-call", "title": "Run it"}, "options": opts(&["allow_once", "reject_once"])}}, "as": "perm"}),
        json!({"expect_response": "perm", "within_ms": 8000}),
    ]
}

#[test]
fn never_ask_never_allows_after_a_cancel_or_for_another_session() {
    // After Esc: answered cancelled, nothing reported as asked.
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), chunk("working"), json!({"expect": "session/cancel"})]);
    steps.extend(perm_request("$SESSION"));
    steps.push(end("p", "cancelled"));
    let a = Agent::new("perm-after-cancel", scenario(steps));
    let audits = Audits::default();
    let lines = Lines::default();
    let mut d = driver(&lines).with_audit(audits.audit_fn());
    let ev = Events::default();
    block_on(d.open(a.params(ApprovalMode::Never), Box::new(ev.clone()))).unwrap();
    block_on(d.new_session()).unwrap();
    block_on(d.start_turn("x".into(), None)).unwrap();
    block_on(d.interrupt()).unwrap();
    let vs = ev.wait_kind("turn_ended", T);
    let answer = a.responses().into_iter().find(|r| r["id"] == "fake-1").expect("answered");
    assert_eq!(answer["result"]["outcome"], json!({"outcome": "cancelled"}), "never allowed after a cancel");
    assert!(!has_kind(&vs, "approval_asked") && !has_kind(&vs, "approval_closed"), "{vs:?}");
    assert!(audits.all().is_empty(), "no auto-answer happened");
    block_on(d.close()).unwrap();

    // For a prompt the driver gave up on (no response): the same.
    let mut steps = handshake(init_result());
    steps.extend([json!({"expect": "session/prompt", "as": "p"}), json!({"expect": "session/cancel"})]);
    steps.extend(perm_request("$SESSION"));
    let b = Agent::new("perm-after-give-up", scenario(steps));
    let mut d = driver(&Lines::default());
    let ev = Events::default();
    let mut p = b.params(ApprovalMode::Never);
    p.profile.no_response_timeout = Some(Duration::from_millis(500));
    block_on(d.open(p, Box::new(ev.clone()))).unwrap();
    block_on(d.new_session()).unwrap();
    assert_eq!(block_on(d.start_turn("x".into(), None)).unwrap_err().kind, ErrorKind::NoResponse);
    b.wait_log("the permission answer", T, |l| l["in"]["id"] == "fake-1");
    let answer = b.responses().into_iter().find(|r| r["id"] == "fake-1").unwrap();
    assert_eq!(answer["result"]["outcome"], json!({"outcome": "cancelled"}));
    assert!(!has_kind(&ev.values(), "approval_asked"));
    drop(d);

    // For another session: refused, nothing reported.
    let mut steps = handshake(init_result());
    steps.extend(perm_request("someone-elses-session"));
    let c = Agent::new("perm-other-session", scenario(steps));
    let (mut d, ev) = opened(&c, ApprovalMode::Never, &Lines::default());
    c.wait_log("the refusal", T, |l| l["in"]["id"] == "fake-1");
    let answer = c.responses().into_iter().find(|r| r["id"] == "fake-1").unwrap();
    assert_eq!(answer["error"]["code"], -32602, "{answer}");
    assert!(!has_kind(&ev.values(), "approval_asked"));
    block_on(d.close()).unwrap();
}

#[test]
fn every_auto_answer_and_every_refused_request_is_a_typed_audit_with_no_content() {
    let mut steps = handshake(init_result());
    steps.push(json!({"expect": "session/prompt", "as": "p"}));
    steps.extend(permission(opts(&["allow_once"])));
    steps.extend([
        json!({"request": {"method": "fs/write_text_file", "params": {"sessionId": "$SESSION", "path": "/home/alice/x", "content": "secret"}}, "as": "w"}),
        json!({"expect_response": "w", "within_ms": 5000}),
        end("p", "end_turn"),
    ]);
    let a = Agent::new("audits", scenario(steps));
    let audits = Audits::default();
    let mut d = driver(&Lines::default()).with_audit(audits.audit_fn());
    let ev = Events::default();
    block_on(d.open(a.params(ApprovalMode::Never), Box::new(ev.clone()))).unwrap();
    block_on(d.new_session()).unwrap();
    block_on(d.start_turn("x".into(), None)).unwrap();
    ev.wait_kind("turn_ended", T);
    let all = audits.all();
    let kinds: Vec<(AuditKind, &str, &str)> = all.iter().map(|x| (x.kind, x.method.as_str(), x.session_id.as_str())).collect();
    assert_eq!(
        kinds,
        [(AuditKind::AutoAnswer, "session/request_permission", "fake-session-1"), (AuditKind::RefusedRequest, "fs/write_text_file", "fake-session-1")]
    );
    assert!(all.iter().all(|x| x.at_ms > 0));
    assert!(!format!("{all:?}").contains("secret") && !format!("{all:?}").contains("alice"));
    block_on(d.close()).unwrap();
}

// ── the identity brief (S8b) ────────────────────────────────────────────

const BRIEF: &str = "example cell (this session)\naddress: example-ws";

/// Route (a): the agent advertises the system-prompt slot, so the brief
/// rides `systemPrompt` (append, one text block) on `session/new` and on a
/// resume, and nowhere in an event or a log line.
#[test]
fn the_identity_brief_rides_the_system_prompt_slot_when_the_agent_offers_it() {
    let mut init = init_result();
    init["agentCapabilities"]["sessionCapabilities"]["systemPrompt"] = json!({});
    let want = json!({"mode": "append", "content": [{"type": "text", "text": BRIEF}]});
    let lines = Lines::default();
    let ev = Events::default();
    let with_brief = |a: &Agent| {
        let mut p = a.params(ApprovalMode::Never);
        p.identity_brief = Some(k5_agent_proto::IdentityBrief::new(BRIEF));
        p
    };

    let a = Agent::new("brief-slot-new", scenario(handshake(init.clone())));
    let mut d = driver(&lines);
    block_on(d.open(with_brief(&a), Box::new(ev.clone()))).expect("open");
    block_on(d.new_session()).expect("new session");
    assert_eq!(a.received("session/new")[0]["params"]["systemPrompt"], want);
    block_on(d.close()).unwrap();

    let steps = vec![
        json!({"expect": "initialize", "as": "i"}),
        json!({"reply": "i", "result": init}),
        json!({"expect": "session/resume", "as": "r"}),
        json!({"reply": "r", "result": {}}),
    ];
    let b = Agent::new("brief-slot-resume", json!({"session_id": "vendor-7", "steps": steps}));
    let mut d = driver(&lines);
    block_on(d.open(with_brief(&b), Box::new(ev.clone()))).expect("open");
    assert_eq!(block_on(d.resume("vendor-7".into())).expect("resume"), ResumeKind::Resumed);
    assert_eq!(b.received("session/resume")[0]["params"]["systemPrompt"], want);
    assert_eq!(b.received("session/resume")[0]["params"]["sessionId"], "vendor-7");
    block_on(d.close()).unwrap();

    let all = serde_json::to_string(&ev.values()).unwrap() + &serde_json::to_string(&lines.all()).unwrap();
    assert!(!all.contains("example cell"), "the brief reached an event or the log: {all}");
}

/// Route (a) on an agent that doesn't advertise the slot: the open fails as
/// a failed handshake (the host's raw fallback runs), no session is asked
/// for, and the error names the slot, never the brief.
#[test]
fn the_identity_brief_fails_the_open_when_the_agent_offers_no_slot() {
    let a = Agent::new("brief-no-slot", scenario(handshake(init_result())));
    let lines = Lines::default();
    let mut d = driver(&lines);
    let ev = Events::default();
    let mut p = a.params(ApprovalMode::Never);
    p.identity_brief = Some(k5_agent_proto::IdentityBrief::new(BRIEF));
    let e = block_on(d.open(p, Box::new(ev.clone()))).expect_err("no slot, no session");
    assert_eq!(e.kind, ErrorKind::HandshakeFailed, "{e}");
    assert!(e.message.contains("systemPrompt"), "{e}");
    assert!(!format!("{e} {e:?}").contains("example cell"), "{e:?}");
    assert!(a.received("session/new").is_empty(), "nothing sent after initialize");
    assert!(!(serde_json::to_string(&ev.values()).unwrap() + &lines.all().join("\n")).contains("example cell"));
    // Without a brief, the same agent opens the same way: the slot is asked
    // for only when there is something to send.
    let b = Agent::new("no-brief", scenario(handshake(init_result())));
    let mut d = driver(&Lines::default());
    block_on(d.open(b.params(ApprovalMode::Ask), Box::new(Events::default()))).expect("open");
    block_on(d.new_session()).expect("new session");
    assert!(b.received("session/new")[0]["params"].get("systemPrompt").is_none());
    block_on(d.close()).unwrap();
}

/// Route (c): the daemon writes the vendor's own flag and the brief before
/// the profile's named token, in both protocol lines; the fake records its
/// own argv, so this proves the pane's driver passes the line whole in
/// either mode. (Whether a real vendor honours the flag is only shown by a
/// signed-in session.)
#[test]
fn the_identity_flag_reaches_the_agent_before_its_named_token_in_both_lines() {
    for mode in [ApprovalMode::Ask, ApprovalMode::Never] {
        let a = Agent::new("brief-flag", scenario(handshake(init_result())));
        let mut p = a.params(mode);
        let mut never = a.argv();
        never.insert(2, "--example-always-approve".into());
        // The test profile's route: {"flag": {"name": "--rules", "before": "--scenario"}}.
        p.argv = k5_agent_profiles::insert_flag_before(&a.argv(), "--rules", BRIEF, "--scenario").expect("token");
        p.profile.never_ask_argv = Some(k5_agent_profiles::insert_flag_before(&never, "--rules", BRIEF, "--scenario").expect("token"));
        let lines = Lines::default();
        let mut d = driver(&lines);
        block_on(d.open(p, Box::new(Events::default()))).expect("open");
        let argv: Vec<String> = a.start()["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        let at = argv.iter().position(|x| x == "--rules").unwrap_or_else(|| panic!("{mode:?}: no flag in {argv:?}"));
        assert_eq!(argv[at + 1], BRIEF, "{mode:?}");
        assert_eq!(argv[at + 2], "--scenario", "{mode:?}: just before the named token");
        assert_eq!(argv.contains(&"--example-always-approve".to_owned()), mode == ApprovalMode::Never, "{mode:?}");
        assert!(!lines.all().join("\n").contains("example cell"));
        block_on(d.close()).unwrap();
    }
}

/// Route (c) with an agent that offers a terminal sign-in: the sign-in
/// command is built from the profile's sign-in line, so neither the flag
/// nor the brief rides it, and its debug print shows neither.
#[test]
fn a_sign_in_command_never_carries_the_identity_flag_or_the_brief() {
    let a = Agent::from_seed("unauth-terminal-method.json");
    let lines = Lines::default();
    let mut d = driver(&lines);
    let mut p = a.params(ApprovalMode::Ask);
    let plain = p.argv.clone();
    p.argv = k5_agent_profiles::insert_flag_before(&plain, "--rules", BRIEF, "--scenario").expect("token");
    p.profile.sign_in_argv = Some(plain.clone());
    block_on(d.open(p, Box::new(Events::default()))).unwrap();
    assert!(a.start()["argv"].as_array().unwrap().iter().any(|v| v == BRIEF), "the agent itself got the brief");
    assert_eq!(block_on(d.new_session()).unwrap_err().kind, ErrorKind::SignInRequired);
    let s = d.sign_in_command().expect("the agent's terminal method");
    let mut want = plain;
    want.push("--login".into());
    assert_eq!(s.argv, want, "the sign-in line, its method's args appended");
    assert!(!s.argv.iter().any(|x| x == "--rules" || x.contains("example cell")), "{:?}", s.argv.len());
    assert!(!format!("{s:?}").contains("example cell"));
    assert!(!lines.all().join("\n").contains("example cell"));
    block_on(d.close()).unwrap();
}
