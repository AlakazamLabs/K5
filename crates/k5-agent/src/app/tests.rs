//! The app loop's rules, driven directly: every held message acked on a
//! failed start and on every orderly exit, a turn that ends before its
//! start reply, the stop that keeps the session, ^D, and cleaned driver
//! text. The driver thread here has no adapter and its replies go nowhere:
//! each test hands the app the replies itself.

use std::sync::mpsc::channel;

use k5_agent_link::{AckRequest, DeliverySource, HelloResponse, PaneRunId};
use crate::driver::Out;
use k5_agent_proto::{TurnStarted, Usage};

use super::*;

fn launch() -> LaunchSpec {
    serde_json::from_value(serde_json::json!({
        "harness": "stub", "protocol_argv": ["true"], "raw_argv": ["true"],
        "approval_mode": "never", "profile": {"no_response_timeout_secs": 30}
    }))
    .unwrap()
}

fn app(headless: bool) -> (App, Arc<Link>) {
    app_with(headless, None)
}

/// An app whose link buffer has `caps` (events, bytes), to overflow it.
fn app_with(headless: bool, caps: Option<(usize, usize)>) -> (App, Arc<Link>) {
    let sock = std::env::temp_dir().join(format!("k5a-app-none-{}.sock", std::process::id()));
    let client = LinkClient::new(sock, "0".repeat(64), PaneRunId::new("run-app").unwrap());
    let hello: HelloResponse = serde_json::from_value(serde_json::json!({
        "contract_version": 1, "last_stored_seq": 0, "next_command_seq": 1,
        "settings": {"trace_enabled": false}, "launch": serde_json::to_value(launch()).unwrap()
    }))
    .unwrap();
    // Not started: what it would send stays queued for the test to read.
    let link = match caps {
        Some((n, b)) => Link::with_buffer_caps(client, &hello, n, b),
        None => Link::new(client, &hello, Box::new(|_| {}), Box::new(|_| {})),
    };
    let (tx, _rx) = channel();
    let driver = DriverThread::start(Arc::new(|_| {}));
    let a = App::new("stub".into(), launch(), headless, Arc::clone(&link), driver, None, None, tx);
    (a, link)
}

fn deliver(seq: u64, text: &str) -> Numbered<Command> {
    Numbered {
        seq,
        at_ms: 1,
        body: Command::Deliver { delivery_id: format!("d{seq}"), text: text.into(), source: DeliverySource::Msg },
    }
}

fn acks(link: &Link) -> Vec<AckRequest> {
    link.queued_acks()
}

fn ack_of(link: &Link, seq: u64) -> Vec<AckResult> {
    acks(link).into_iter().filter(|a| a.command_seq == seq).map(|a| a.result).collect()
}

/// The newest call the app made whose context matches.
fn call_id(a: &App, f: impl Fn(&Ctx) -> bool) -> u64 {
    a.calls.iter().filter(|(_, c)| f(c)).map(|(id, _)| *id).max().expect("a matching call")
}

fn printed(a: &mut App) -> Vec<String> {
    a.view.take_out().iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
}

fn started(id: &str) -> Event {
    Event::TurnStarted(TurnStarted { turn_id: id.into(), delivery_id: None })
}

fn ended(id: &str, outcome: TurnOutcome) -> Event {
    Event::TurnEnded(TurnEnded {
        turn_id: id.into(),
        delivery_id: None,
        outcome,
        outcome_source: OutcomeSource::Protocol,
        stop_reason: None,
        usage: Some(Usage::default()),
    })
}

fn opened(vendor: Option<&str>, resumed: Option<Result<k5_agent_proto::ResumeKind, DriverError>>) -> Reply {
    Reply::Opened(Ok((
        SessionInfo {
            harness: "stub".into(),
            cli_version: "1".into(),
            protocol_name: "stub".into(),
            protocol_version: "1".into(),
            vendor_session_id: vendor.map(str::to_owned),
            model: None,
            models: vec![],
            capabilities: Capabilities::default(),
        },
        resumed,
    )))
}

fn ready(a: &mut App) {
    let id = call_id(a, |c| matches!(c, Ctx::Open { .. }));
    a.on_reply(id, opened(Some("v1"), None));
    assert_eq!(a.phase, Phase::Ready);
}

/// Headless: commands held while the agent starts are acked `failed`
/// with the error when it can't start.
#[test]
fn held_commands_fail_when_the_agent_cannot_start_headless() {
    let (mut a, link) = app(true);
    a.open(None);
    a.on_command(deliver(3, "the wake's first message"));
    a.on_command(Numbered { seq: 4, at_ms: 1, body: Command::SetModel { model: "m".into() } });
    assert!(acks(&link).is_empty(), "held, not acked, while starting");
    let id = call_id(&a, |c| matches!(c, Ctx::Open { first: true, .. }));
    a.on_reply(id, Reply::Opened(Err(DriverError::new(ErrorKind::HandshakeFailed, "no initialize reply"))));
    for seq in [3, 4] {
        assert!(
            matches!(ack_of(&link, seq).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::HandshakeFailed), .. }]),
            "{seq}: {:?}",
            ack_of(&link, seq)
        );
    }
    assert!(a.exit.is_some(), "headless: no fallback, the pane exits");
}

/// The usual fallback case: the raw CLI takes over, so the wake's first
/// message is refused for the typed path.
#[test]
fn held_commands_are_refused_for_the_raw_cli_when_the_fallback_runs() {
    let (mut a, link) = app(false);
    a.open(None);
    a.on_command(deliver(3, "the wake's first message"));
    a.on_command(Numbered { seq: 4, at_ms: 1, body: Command::Interrupt });
    let id = call_id(&a, |c| matches!(c, Ctx::Open { first: true, .. }));
    a.on_reply(id, Reply::Opened(Err(DriverError::new(ErrorKind::HandshakeFailed, "no initialize reply"))));
    assert_eq!(
        ack_of(&link, 3),
        vec![AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: None }]
    );
    assert_eq!(
        ack_of(&link, 4),
        vec![AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: Some(ErrorKind::Unsupported) }]
    );
    assert_eq!(a.phase, Phase::Raw);
    if let Some(c) = a.raw.as_mut().and_then(|r| r.child.as_mut()) {
        let _ = c.wait();
    }
}

/// A later start that fails (after the raw CLI): failed, with why.
#[test]
fn held_commands_fail_when_a_later_start_fails() {
    let (mut a, link) = app(false);
    a.session = Some(SessionInfo {
        harness: "stub".into(),
        cli_version: "1".into(),
        protocol_name: "stub".into(),
        protocol_version: "1".into(),
        vendor_session_id: Some("v1".into()),
        model: None,
        models: vec![],
        capabilities: Capabilities::default(),
    });
    a.open(Some("v1".into()));
    a.on_command(deliver(7, "while it restarts"));
    let id = call_id(&a, |c| matches!(c, Ctx::Open { first: false, .. }));
    a.on_reply(id, Reply::Opened(Err(DriverError::new(ErrorKind::ResumeFailed, "gone"))));
    assert!(matches!(ack_of(&link, 7).as_slice(), [AckResult::Failed { .. }]));
    assert_eq!(a.phase, Phase::Error);
}

/// The turn's end arrives before `start_turn`'s reply. The pane must
/// not be left "working": it is idle, and the next queued message starts.
#[test]
fn a_turn_that_ends_before_its_start_reply_leaves_the_pane_idle() {
    let (mut a, link) = app(true);
    a.open(None);
    ready(&mut a);
    a.on_command(deliver(5, "first"));
    let first = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_command(deliver(6, "second"));
    assert_eq!(ack_of(&link, 6), vec![AckResult::WaitingInTurn]);
    a.on_driver_event(started("t1"));
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    a.on_reply(first, Reply::TurnStarted(Ok("t1".into())));
    assert!(a.turn.is_none(), "not working on a turn that is over");
    assert_eq!(ack_of(&link, 5), vec![AckResult::Accepted { turn_id: Some("t1".into()) }]);
    let next = call_id(&a, |c| matches!(c, Ctx::StartTurn { text, .. } if text == "second"));
    assert!(next > first, "the queued message started");
    assert!(a.starting);
}

fn queued_in_a_turn(a: &mut App, link: &Link) {
    a.open(None);
    ready(a);
    a.on_command(deliver(5, "first"));
    let id = call_id(a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_driver_event(started("t1"));
    a.on_reply(id, Reply::TurnStarted(Ok("t1".into())));
    a.on_command(deliver(6, "waits for the end"));
    assert_eq!(ack_of(link, 6), vec![AckResult::WaitingInTurn]);
}

fn exiting(link: &Link, seq: u64) -> bool {
    ack_of(link, seq).last() == Some(&AckResult::Refused { reason: EXITING_REASON.into(), error_kind: None })
}

/// After the daemon asks for a newer pane, the pane finishes the turn
/// and exits, refusing what it had queued.
#[test]
fn restart_requested_refuses_queued_messages_on_the_way_out() {
    let (mut a, link) = app(true);
    queued_in_a_turn(&mut a, &link);
    a.on_link(Note::Rehello { restart_requested: true });
    assert!(a.exit.is_none(), "the turn finishes first");
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    let (code, why) = a.exit.take().expect("exits after the turn");
    assert_eq!(a.finish(code, why), 0);
    assert!(exiting(&link, 6), "{:?}", ack_of(&link, 6));
}

/// A `stop` command, and a signal.
#[test]
fn stop_and_a_signal_refuse_queued_and_held_messages() {
    let (mut a, link) = app(true);
    queued_in_a_turn(&mut a, &link);
    a.on_command(Numbered { seq: 9, at_ms: 1, body: Command::Stop });
    assert_eq!(ack_of(&link, 9), vec![AckResult::Accepted { turn_id: None }]);
    let (code, why) = a.exit.take().expect("stop exits");
    a.finish(code, why);
    assert!(exiting(&link, 6));

    let (mut a, link) = app(true);
    a.open(None);
    a.on_command(deliver(3, "held while starting"));
    assert_eq!(a.finish(128 + libc::SIGTERM, None), 128 + libc::SIGTERM);
    assert!(exiting(&link, 3), "{:?}", ack_of(&link, 3));
}

/// The session was ended on purpose: held messages are refused as such.
#[test]
fn an_ended_session_refuses_what_it_holds_and_exits_cleanly() {
    let (mut a, link) = app(true);
    queued_in_a_turn(&mut a, &link);
    a.on_link(Note::Final(Final::Ended("the owner stopped it".into())));
    let (code, why) = a.exit.take().expect("exits");
    assert_eq!(code, 0);
    assert_eq!(why.as_deref(), Some(format!("This session was ended in {PRODUCT_NAME}.").as_str()));
    a.finish(code, why);
    assert_eq!(ack_of(&link, 6).last(), Some(&AckResult::Refused { reason: ENDED_REASON.into(), error_kind: None }));
}

/// The second Esc stops the turn, never the session: the vendor
/// process ends, the same session is resumed, the status shows Stopped
/// then Idle, and the next turn's first Esc is a cancel again.
#[test]
fn the_second_esc_stops_the_turn_and_resumes_the_same_session() {
    let (mut a, _link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_driver_event(started("t1"));
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    a.on_keypress(esc);
    assert!(a.calls.values().any(|c| matches!(c, Ctx::Interrupt { from: None })), "the first Esc is the cancel");
    a.on_keypress(esc);
    let close = call_id(&a, |c| matches!(c, Ctx::Close { then: AfterClose::Resume }));
    assert_eq!(a.state(), State::Stopped);
    a.on_reply(close, Reply::Done(Ok(())));
    assert!(a.turn.is_none());
    let reopen = call_id(&a, |c| matches!(c, Ctx::Open { after_stop: true, .. }));
    assert_eq!(a.state(), State::Stopped, "Stopped while the resume runs");
    a.on_reply(reopen, opened(Some("v1"), Some(Ok(k5_agent_proto::ResumeKind::Resumed))));
    assert_eq!(a.state(), State::Idle, "Idle as soon as it can take a message");
    let lines = printed(&mut a);
    assert!(lines.iter().any(|l| l == "· Stopped. Same session, ready for your next message."), "{lines:?}");
    // The vendor's own late turn_ended for t1 is not a second end.
    a.on_driver_event(ended("t1", TurnOutcome::Interrupted));
    // The next turn: its first Esc is a cancel, not a stop.
    a.on_driver_event(started("t2"));
    let before = a.calls.len();
    a.on_keypress(esc);
    assert_eq!(a.calls.len(), before + 1);
    let last = call_id(&a, |_| true);
    assert!(matches!(a.calls[&last], Ctx::Interrupt { from: None }), "a cancel, not a close");
    assert_eq!(a.phase, Phase::Ready);
}

#[test]
fn a_stop_that_cannot_resume_says_so_in_yellow() {
    let (mut a, _link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_driver_event(started("t1"));
    a.interrupt_typed(Halt::Stop);
    let close = call_id(&a, |c| matches!(c, Ctx::Close { .. }));
    a.on_reply(close, Reply::Done(Ok(())));
    let reopen = call_id(&a, |c| matches!(c, Ctx::Open { after_stop: true, .. }));
    a.on_reply(reopen, opened(Some("v2"), Some(Err(DriverError::new(ErrorKind::ResumeUnsupported, "no resume")))));
    let out = a.view.take_out();
    let line = out.iter().find(|l| l.spans.iter().any(|s| s.content.contains("can't pick up the old session"))).expect("the line");
    assert_eq!(
        line.spans.iter().map(|s| s.content.as_ref()).collect::<String>(),
        "! Stopped. This agent can't pick up the old session, so a new one started."
    );
    assert_eq!(line.spans[1].style.fg, Some(ratatui::style::Color::Yellow));
}

/// A cancel not honoured within the profile's grace stops the turn.
#[test]
fn a_cancel_not_honoured_within_a_second_stops_the_turn() {
    let (mut a, _link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_driver_event(started("t1"));
    a.interrupt_typed(Halt::Interrupt);
    // Within the grace (the profile's default, 10 s): the agent keeps its turn.
    a.interrupt_at = Some(Instant::now() - Duration::from_secs(5));
    a.tick();
    assert!(matches!(a.state(), State::Working(_)), "{:?}", a.state());
    a.interrupt_at = Some(Instant::now() - Duration::from_secs(11));
    a.tick();
    assert_eq!(a.state(), State::Stopped);
    assert!(a.calls.values().any(|c| matches!(c, Ctx::Close { then: AfterClose::Resume })));
}

/// ^D never closes the agent: a flash in the status line, nothing printed.
#[test]
fn ctrl_d_flashes_and_never_exits() {
    let (mut a, _link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_keypress(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
    assert!(a.exit.is_none());
    assert_eq!(a.flash.as_ref().map(|(t, _)| t.as_str()), Some("^D doesn't close the agent"));
    assert!(printed(&mut a).is_empty(), "nothing in scrollback");
    a.flash.as_mut().unwrap().1 = Instant::now() - FLASH_FOR;
    a.tick();
    assert!(a.flash.is_none(), "gone after about two seconds");
}

/// Driver and vendor text is cleaned before it is printed: an escape
/// sequence in an error message can't drive the terminal.
#[test]
fn driver_error_text_is_cleaned_before_printing() {
    let (mut a, _link) = app(false);
    a.open(None);
    let id = call_id(&a, |c| matches!(c, Ctx::Open { .. }));
    a.on_reply(id, opened(Some("v1"), Some(Err(DriverError::new(ErrorKind::ResumeFailed, "gone \u{1b}]0;pwned\u{7}\u{1b}[2J now")))));
    a.error_line("bad \u{1b}[31mred\u{1b}[0m \u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\");
    let lines = printed(&mut a);
    assert!(!lines.is_empty());
    for l in &lines {
        assert!(!l.contains('\u{1b}') && !l.contains('\u{7}'), "an escape reached the screen: {l:?}");
    }
    assert!(lines.iter().any(|l| l.contains("gone  now")), "{lines:?}");
}

/// Detached: the band shows; a later hello clears it.
#[test]
fn detached_shows_and_a_later_hello_clears_it() {
    let (mut a, _link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_link(Note::Detached);
    assert!(a.detached.is_some());
    assert!(a.exit.is_none(), "the agent keeps running");
    a.on_link(Note::Rehello { restart_requested: false });
    assert!(a.detached.is_none());
    let lines = printed(&mut a);
    assert_eq!(lines.last().map(String::as_str), Some(format!("· Link to {PRODUCT_NAME} back.").as_str()));
}

/// While detached, overflows only note that a re-read is
/// needed; the one snapshot comes after the resync.
#[test]
fn a_long_detached_turn_snapshots_once_after_the_resync() {
    let (mut a, _link) = app_with(true, Some((20, 64 * 1024)));
    a.open(None);
    ready(&mut a);
    a.on_driver_event(started("t1"));
    a.on_link(Note::Detached);
    let snapshots = |a: &App| a.calls.values().filter(|c| matches!(c, Ctx::Snapshot)).count();
    for i in 0..500 {
        a.on_driver_event(Event::ItemDelta(k5_agent_proto::ItemDelta {
            item_id: "t1:out".into(),
            turn_id: Some("t1".into()),
            field: k5_agent_proto::ItemDeltaField::Output,
            offset: i * 8,
            text: format!("line {i:03}\n"),
        }));
    }
    assert!(a.snapshot_asked, "the overflows were noted");
    assert_eq!(snapshots(&a), 0, "no snapshot while detached");
    a.on_link(Note::Rehello { restart_requested: false });
    assert_eq!(snapshots(&a), 1, "exactly one, after the resync");
    // More overflows while that snapshot runs ask for nothing more.
    for i in 500..600 {
        a.on_driver_event(Event::ItemDelta(k5_agent_proto::ItemDelta {
            item_id: "t1:out".into(),
            turn_id: Some("t1".into()),
            field: k5_agent_proto::ItemDeltaField::Output,
            offset: i * 8,
            text: format!("line {i:03}\n"),
        }));
    }
    assert_eq!(snapshots(&a), 1);
}

/// The model's name is cleaned before the status line shows it.
#[test]
fn the_model_name_is_cleaned() {
    let (mut a, _link) = app(false);
    a.open(None);
    let id = call_id(&a, |c| matches!(c, Ctx::Open { .. }));
    let Reply::Opened(Ok((mut info, r))) = opened(Some("v1"), None) else { unreachable!() };
    info.model = Some("gpt\u{1b}]0;x\u{7}-5\u{202E}evil".into());
    a.on_reply(id, Reply::Opened(Ok((info, r))));
    let model = a.session.as_ref().and_then(|s| s.model.as_deref()).map(ansi::clean);
    assert_eq!(model.as_deref(), Some("gpt-5evil"));
}


/// The driver's turn_started beats the StartAbandoned reply (the
/// acceptance landed between the thread's last poll and the reply): the
/// reply settles from it at once, never leaving the pane starting.
#[test]
fn a_turn_started_before_start_abandoned_settles_the_start() {
    let (mut a, link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_command(deliver(1, "hello"));
    let id = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_driver_event(Event::TurnStarted(TurnStarted { turn_id: "t1".into(), delivery_id: Some("d1".into()) }));
    a.on_reply(id, Reply::StartAbandoned);
    assert!(!a.starting && a.abandoned_start.is_none());
    assert!(matches!(ack_of(&link, 1).as_slice(), [AckResult::Accepted { turn_id: Some(t) }] if t == "t1"));
}

/// A failed start's turn_ended beats StartAbandoned: acked failed with its
/// kind, and after no_response the turn is stopped once the cancel grace
/// passes (nothing new starts meanwhile).
#[test]
fn a_failed_start_before_start_abandoned_is_acked_failed_and_no_response_stops_the_turn() {
    let (mut a, link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_command(deliver(1, "hello"));
    let id = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_driver_event(Event::TurnEnded(TurnEnded {
        turn_id: "t1".into(),
        delivery_id: Some("d1".into()),
        outcome: TurnOutcome::Failed,
        outcome_source: OutcomeSource::Protocol,
        stop_reason: Some("no_response: the agent showed no sign of taking the message within 1 s".into()),
        usage: None,
    }));
    a.on_reply(id, Reply::StartAbandoned);
    match ack_of(&link, 1).as_slice() {
        [AckResult::Failed { reason, error_kind: Some(ErrorKind::NoResponse) }] => assert!(reason.contains("no sign"), "{reason}"),
        other => panic!("{other:?}"),
    }
    assert!(!a.starting && a.stuck_start);
    a.on_command(deliver(2, "next"));
    assert!(a.calls.values().all(|c| !matches!(c, Ctx::StartTurn { .. })), "nothing new starts while the stuck turn is stopped");
    // The grace passes: the turn is stopped (the process ended, the session resumed).
    a.interrupt_at = Some(Instant::now() - a.cancel_grace() - Duration::from_millis(1));
    a.tick();
    assert!(a.stopping && a.phase == Phase::Stopped);
    assert!(a.calls.values().any(|c| matches!(c, Ctx::Close { then: AfterClose::Resume })));
}


fn own_items(link: &Link) -> (Vec<LinkLog>, Vec<LinkAudit>) {
    let mut logs = Vec::new();
    let mut audits = Vec::new();
    for i in link.queued_items() {
        match i {
            LinkItem::Log(l) => logs.push(l),
            LinkItem::Audit(a) => audits.push(a),
            _ => {}
        }
    }
    (logs, audits)
}

fn refused(method: &str) -> Msg {
    Msg::Driver(Out::Audit(k5_agent_acp::Audit {
        kind: k5_agent_acp::AuditKind::RefusedRequest,
        session_id: "v-1".into(),
        method: method.into(),
        at_ms: 7,
    }))
}

/// The driver's lines are limited in the pane, 30 a minute, with
/// the dropped counted and reported when the next minute opens.
#[test]
fn driver_log_lines_are_limited_in_the_pane_and_the_drops_counted() {
    let (mut a, link) = app(false);
    for i in 0..40 {
        a.handle(Msg::Driver(Out::Log(k5_agent_acp::LogLevel::Info, format!("line {i}"))));
    }
    assert_eq!(own_items(&link).0.len(), 30);
    a.log_limit.start -= OWN_WINDOW;
    a.handle(Msg::Driver(Out::Log(k5_agent_acp::LogLevel::Info, "after the minute".into())));
    let logs = own_items(&link).0;
    assert!(logs.iter().any(|l| l.level == LogLevel::Warn && l.line.starts_with("10 driver log lines dropped")), "{logs:?}");
    assert_eq!(logs.last().unwrap().line, "after the minute");
}

/// The pane's own items keep a small share of the buffer, so a
/// burst never pushes events out; an overflow one causes is re-read.
#[test]
fn own_items_never_crowd_out_events_and_their_overflow_is_re_read() {
    let (mut a, link) = app_with(false, Some((80, 16 * 1024 * 1024)));
    a.open(None);
    ready(&mut a);
    for i in 0..30 {
        a.handle(Msg::Driver(Out::Log(k5_agent_acp::LogLevel::Info, format!("line {i}"))));
    }
    assert_eq!(own_items(&link).0.len(), 80 / crate::link::outbox::OWN_SHARE, "own items stop at their share");
    for _ in 0..60 {
        a.send(Event::Error(ErrorReport { error_kind: ErrorKind::VendorError, message: "e".into() }));
    }
    assert!(!a.snapshot_asked, "the events all fit beside them");
    // Events up to the cap, then one own item: that overflow is re-read.
    let (mut b, _link_b) = app_with(false, Some((20, 16 * 1024 * 1024)));
    b.open(None);
    ready(&mut b);
    for _ in 0..20 {
        b.send(Event::Error(ErrorReport { error_kind: ErrorKind::VendorError, message: "e".into() }));
    }
    assert!(!b.snapshot_asked);
    b.handle(Msg::Driver(Out::Log(k5_agent_acp::LogLevel::Warn, "one more".into())));
    assert!(b.snapshot_asked, "an overflow from push_item asks for a re-read");
}

/// Repeats of one audit within a minute fold into one record with
/// a count; the strings are cut.
#[test]
fn repeated_audits_fold_into_one_with_a_count_and_their_strings_are_cut() {
    let (mut a, link) = app(false);
    for _ in 0..5 {
        a.handle(refused("fs/read_text_file"));
    }
    a.handle(refused(&format!("fs/{}", "x".repeat(500))));
    let audits = own_items(&link).1;
    assert_eq!(audits.len(), 2, "{audits:?}");
    assert_eq!((audits[0].method.as_str(), audits[0].count), ("fs/read_text_file", 1));
    assert_eq!(audits[1].method.len(), MAX_AUDIT_FIELD_BYTES);
    for w in a.audit_windows.values_mut() {
        w.start -= OWN_WINDOW;
    }
    a.tick();
    let audits = own_items(&link).1;
    assert_eq!(audits.len(), 3);
    assert_eq!((audits[2].method.as_str(), audits[2].count), ("fs/read_text_file", 4), "the four repeats as one");
}

/// A dropped start whose failure was lost is failed by the
/// backstop after the no-response time and the cancel grace, and its turn
/// stopped.
#[test]
fn the_backstop_fails_a_dropped_start_left_unsettled() {
    let (mut a, link) = app(false);
    a.open(None);
    ready(&mut a);
    a.on_command(deliver(1, "hello"));
    let id = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_reply(id, Reply::StartAbandoned);
    a.tick();
    assert!(a.abandoned_start.is_some(), "not before its time");
    let limit = Duration::from_secs(a.spec.profile.no_response_timeout_secs) + a.cancel_grace();
    a.abandoned_at = Some(Instant::now() - limit - Duration::from_millis(1));
    a.tick();
    assert!(a.abandoned_start.is_none() && !a.starting);
    assert!(matches!(ack_of(&link, 1).as_slice(), [AckResult::Failed { error_kind: Some(ErrorKind::NoResponse), .. }]));
    assert!(a.calls.values().any(|c| matches!(c, Ctx::Close { then: AfterClose::Resume })), "the turn is stopped");
}

fn raw_opens(link: &Link) -> Vec<RawOpen> {
    link.queued_events()
        .into_iter()
        .filter_map(|e| match e {
            Event::RawOpen(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn close_reply(a: &mut App) {
    let id = call_id(a, |c| matches!(c, Ctx::Close { .. }));
    a.on_reply(id, Reply::Done(Ok(())));
}

/// S4a: sign-in holds every message, acks nothing, and the agent
/// takes them once it is open again. `raw_open` says `sign_in`.
#[test]
fn sign_in_holds_messages_unacked_and_the_agent_takes_them_after() {
    let (mut a, link) = app(false);
    a.open(None);
    ready(&mut a);
    a.begin_raw(Purpose::SignIn);
    assert_eq!(raw_opens(&link), vec![RawOpen { purpose: Some(RawPurpose::SignIn), ..RawOpen::default() }]);
    a.on_command(deliver(7, "while signing in"));
    a.on_command(deliver(8, "another"));
    assert!(ack_of(&link, 7).is_empty() && ack_of(&link, 8).is_empty(), "held, never refused: {:?}", acks(&link));
    // The login command closes (this launch has none: it closes at once),
    // and the agent opens again.
    close_reply(&mut a);
    assert!(!a.signing_in);
    assert_eq!(a.phase, Phase::Opening);
    assert!(acks(&link).iter().all(|r| !matches!(&r.result, AckResult::Refused { .. })), "{:?}", acks(&link));
    ready(&mut a);
    let starts: Vec<Option<String>> = a
        .calls
        .values()
        .filter_map(|c| match c {
            Ctx::StartTurn { from, .. } => Some(from.as_ref().map(|f| f.1.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(starts, vec![Some("d7".to_owned())], "the first held message starts a turn");
    assert_eq!(ack_of(&link, 8), vec![AckResult::WaitingInTurn], "the second waits for its turn");
}

/// A message held as `waiting_in_turn` when sign-in opens stays held: it
/// is not refused, and it goes in after.
#[test]
fn a_message_waiting_in_a_turn_stays_held_through_sign_in() {
    let (mut a, link) = app(false);
    queued_in_a_turn(&mut a, &link);
    a.pending_raw = Some(Purpose::SignIn);
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    assert!(a.signing_in, "the turn ended: sign-in begins");
    assert_eq!(ack_of(&link, 6), vec![AckResult::WaitingInTurn], "no refusal for 6");
    close_reply(&mut a);
    ready(&mut a);
    assert!(
        a.calls.values().any(|c| matches!(c, Ctx::StartTurn { from: Some((6, _)), .. })),
        "6 goes in once the agent is open"
    );
}

/// The raw CLI (not sign-in) still refuses what waits with the shared raw
/// reason, and says `raw_cli`.
#[test]
fn the_raw_cli_refuses_with_the_links_raw_reason_and_says_raw_cli() {
    let (mut a, link) = app(false);
    queued_in_a_turn(&mut a, &link);
    a.pending_raw = Some(Purpose::Raw);
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    assert_eq!(
        ack_of(&link, 6).last(),
        Some(&AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None })
    );
    assert_eq!(raw_opens(&link), vec![RawOpen { purpose: Some(RawPurpose::RawCli), ..RawOpen::default() }]);
    assert_eq!(k5_agent_link::RAW_OPEN_REASON, "the raw CLI is open");
    // Raw: a new message is refused with the raw reason too.
    a.on_command(deliver(9, "typed by the daemon"));
    assert_eq!(ack_of(&link, 9), vec![AckResult::Refused { reason: k5_agent_link::RAW_OPEN_REASON.into(), error_kind: None }]);
}

/// While signing in the pane refuses only what it can't hold, with the
/// sign-in reason; on an exit, what it held is refused with that reason
/// (the daemon never types on it).
#[test]
fn signing_in_refuses_non_messages_and_an_exit_with_the_sign_in_reason() {
    let (mut a, link) = app(false);
    a.open(None);
    ready(&mut a);
    a.begin_raw(Purpose::SignIn);
    a.on_command(Numbered { seq: 3, at_ms: 1, body: Command::Interrupt });
    assert_eq!(
        ack_of(&link, 3),
        vec![AckResult::Refused { reason: SIGN_IN_REASON.into(), error_kind: Some(ErrorKind::Unsupported) }]
    );
    a.on_command(deliver(4, "held"));
    assert!(ack_of(&link, 4).is_empty());
    assert_eq!(a.finish(0, None), 0);
    assert_eq!(ack_of(&link, 4), vec![AckResult::Refused { reason: SIGN_IN_REASON.into(), error_kind: None }]);
    assert_ne!(SIGN_IN_REASON, k5_agent_link::RAW_OPEN_REASON);
}

/// Contract 3: the daemon withdraws a message held for the turn's end; it
/// is refused with the withdrawn reason and never started.
#[test]
fn a_withdrawn_held_message_is_refused_and_never_started() {
    let (mut a, link) = app(true);
    queued_in_a_turn(&mut a, &link);
    a.on_command(Numbered { seq: 9, at_ms: 1, body: Command::Withdraw { delivery_id: "d6".into() } });
    assert_eq!(ack_of(&link, 6).last(), Some(&AckResult::Refused { reason: k5_agent_link::WITHDRAWN_REASON.into(), error_kind: None }));
    assert_eq!(ack_of(&link, 9), vec![AckResult::Accepted { turn_id: None }]);
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    assert!(!a.calls.values().any(|c| matches!(c, Ctx::StartTurn { from: Some((6, _)), .. })), "never started");
    a.on_command(Numbered { seq: 10, at_ms: 1, body: Command::Withdraw { delivery_id: "nope".into() } });
    assert!(matches!(ack_of(&link, 10).as_slice(), [AckResult::Refused { .. }]));
}

/// A steer's ack names the turn it was steered into, read when it was sent:
/// never no turn when that turn ends before the steer's reply, and never
/// the next turn when one starts meanwhile.
#[test]
fn a_steer_ack_names_the_turn_it_went_into_whatever_ends_meanwhile() {
    // The turn ends while the steer is in flight.
    let (mut a, link) = app(true);
    a.open(None);
    ready(&mut a);
    a.caps.steer = true;
    a.on_command(deliver(5, "first"));
    let id = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_driver_event(started("t1"));
    a.on_reply(id, Reply::TurnStarted(Ok("t1".into())));
    a.on_command(deliver(6, "steered in"));
    let steer = call_id(&a, |c| matches!(c, Ctx::Steer { .. }));
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    assert!(a.turn.is_none());
    a.on_reply(steer, Reply::Done(Ok(())));
    assert_eq!(ack_of(&link, 6), vec![AckResult::Accepted { turn_id: Some("t1".into()) }]);

    // The next turn starts while the steer is in flight.
    let (mut a, link) = app(true);
    a.open(None);
    ready(&mut a);
    a.caps.steer = true;
    a.on_command(deliver(5, "first"));
    let id = call_id(&a, |c| matches!(c, Ctx::StartTurn { .. }));
    a.on_driver_event(started("t1"));
    a.on_reply(id, Reply::TurnStarted(Ok("t1".into())));
    a.on_command(deliver(6, "steered in"));
    let steer = call_id(&a, |c| matches!(c, Ctx::Steer { .. }));
    a.on_driver_event(ended("t1", TurnOutcome::Ok));
    a.on_command(deliver(7, "the next turn"));
    let next = call_id(&a, |c| matches!(c, Ctx::StartTurn { text, .. } if text == "the next turn"));
    a.on_driver_event(started("t2"));
    a.on_reply(next, Reply::TurnStarted(Ok("t2".into())));
    assert_eq!(a.turn.as_ref().map(|t| t.id.as_str()), Some("t2"));
    a.on_reply(steer, Reply::Done(Ok(())));
    assert_eq!(ack_of(&link, 6), vec![AckResult::Accepted { turn_id: Some("t1".into()) }], "the turn it went into, not t2");
}
