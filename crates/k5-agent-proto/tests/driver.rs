//! The Driver trait can be implemented with plain std, its futures are
//! `Send`, and events reach the sink in order. A fake driver stands in for
//! a vendor CLI; no runtime is involved (futures are polled with a no-op
//! waker and must be ready at once).

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use k5_agent_proto::{
    ApprovalMode, Capabilities, Driver, DriverError, DriverProfile, ErrorKind, Event, EventSink,
    Item, ItemBody, ItemStatus, OpenParams, OutcomeSource, ResumeKind, SessionInfo, TextBody,
    TurnEnded, TurnItem, TurnOutcome, TurnStarted,
};

fn ready<F: Future + Send>(f: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    match pin!(f).poll(&mut cx) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("the fake driver's futures are ready at once"),
    }
}

/// A sink the test can read after handing it to the driver.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<Event>>>);

impl EventSink for Shared {
    fn emit(&mut self, event: Event) {
        self.0.lock().expect("sink lock").push(event);
    }
}

#[derive(Default)]
struct FakeDriver {
    sink: Option<Box<dyn EventSink>>,
    session: Option<SessionInfo>,
    turns: u32,
}

impl FakeDriver {
    fn not_open() -> DriverError {
        DriverError::new(ErrorKind::ProtocolViolation, "not open")
    }

    fn emit(&mut self, event: Event) -> Result<(), DriverError> {
        self.sink.as_mut().ok_or_else(Self::not_open)?.emit(event);
        Ok(())
    }

    fn set_session(
        &mut self,
        f: impl FnOnce(&mut SessionInfo),
    ) -> Result<SessionInfo, DriverError> {
        let mut session = self.session.clone().ok_or_else(Self::not_open)?;
        f(&mut session);
        self.session = Some(session.clone());
        self.emit(Event::Session(session.clone()))?;
        Ok(session)
    }
}

impl Driver for FakeDriver {
    async fn open(
        &mut self,
        params: OpenParams,
        sink: Box<dyn EventSink>,
    ) -> Result<SessionInfo, DriverError> {
        let capabilities = Capabilities {
            load: true,
            approvals: true,
            ..Capabilities::default()
        };
        let session = SessionInfo {
            harness: "fake".into(),
            cli_version: "1.0.0".into(),
            protocol_name: "acp".into(),
            protocol_version: "1".into(),
            vendor_session_id: None,
            model: params.model,
            models: vec![],
            capabilities,
        };
        self.sink = Some(sink);
        self.session = Some(session.clone());
        Ok(session)
    }

    async fn new_session(&mut self) -> Result<SessionInfo, DriverError> {
        self.set_session(|s| s.vendor_session_id = Some("sess-new".into()))
    }

    async fn resume(&mut self, vendor_session_id: String) -> Result<ResumeKind, DriverError> {
        let caps = self
            .session
            .as_ref()
            .ok_or_else(Self::not_open)?
            .capabilities;
        if !(caps.load || caps.resume) {
            return Err(DriverError::new(
                ErrorKind::ResumeUnsupported,
                "no load or resume",
            ));
        }
        self.set_session(|s| s.vendor_session_id = Some(vendor_session_id))?;
        Ok(if caps.resume {
            ResumeKind::Resumed
        } else {
            ResumeKind::Loaded
        })
    }

    async fn start_turn(
        &mut self,
        text: String,
        delivery_id: Option<String>,
    ) -> Result<String, DriverError> {
        self.turns += 1;
        let turn_id = format!("turn-{}", self.turns);
        self.emit(Event::TurnStarted(TurnStarted {
            turn_id: turn_id.clone(),
            delivery_id: delivery_id.clone(),
        }))?;
        self.emit(Event::Item(TurnItem {
            turn_id: turn_id.clone(),
            item: Item {
                id: format!("{turn_id}:1"),
                status: ItemStatus::Completed,
                body: ItemBody::UserMessage(TextBody {
                    text,
                    ..TextBody::default()
                }),
            },
        }))?;
        self.emit(Event::TurnEnded(TurnEnded {
            turn_id: turn_id.clone(),
            delivery_id,
            outcome: TurnOutcome::Ok,
            outcome_source: OutcomeSource::Protocol,
            stop_reason: Some("end_turn".into()),
            usage: None,
        }))?;
        Ok(turn_id)
    }

    async fn steer(&mut self, _text: String) -> Result<(), DriverError> {
        Err(DriverError::new(
            ErrorKind::SteerUnsupported,
            "ACP v1 cannot steer",
        ))
    }

    async fn interrupt(&mut self) -> Result<(), DriverError> {
        Ok(())
    }

    async fn respond(
        &mut self,
        _request_id: String,
        _option_id: Option<String>,
        _text: Option<String>,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    async fn set_model(&mut self, model: String) -> Result<(), DriverError> {
        self.set_session(|s| s.model = Some(model)).map(drop)
    }

    async fn snapshot(&mut self) -> Result<Vec<Event>, DriverError> {
        let session = self.session.clone().ok_or_else(Self::not_open)?;
        Ok(vec![Event::Session(session)])
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        self.sink = None;
        Ok(())
    }
}

fn params() -> OpenParams {
    OpenParams {
        argv: vec!["fake-cli".into(), "acp".into()],
        cwd: PathBuf::from("/work/alice"),
        env_remove: vec!["EXAMPLE_API_KEY".into()],
        env_set: vec![("EXAMPLE_NO_UPDATE".into(), "1".into())],
        approval_mode: ApprovalMode::Never,
        model: Some("example-model".into()),
        profile: DriverProfile {
            failure_patterns: vec!["example failure".into()],
            extensions: vec![],
            no_response_timeout: Some(Duration::from_secs(60)),
            cancel_grace: Some(Duration::from_secs(10)),
            never_ask_argv: None,
            sign_in_argv: None,
        },
        identity_brief: None,
    }
}

fn kinds(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            let v = serde_json::to_value(e).expect("event serialises");
            v["kind"].as_str().expect("kind is a string").to_owned()
        })
        .collect()
}

#[test]
fn a_std_only_driver_reports_events_in_order() {
    let sink = Shared::default();
    let mut driver = FakeDriver::default();

    let opened = ready(driver.open(params(), Box::new(sink.clone()))).expect("open");
    assert_eq!(opened.vendor_session_id, None, "no session until asked");
    assert_eq!(opened.model.as_deref(), Some("example-model"));

    let kind = ready(driver.resume("sess-0001".into())).expect("resume");
    assert_eq!(kind, ResumeKind::Loaded, "load only: history replayed");

    let turn = ready(driver.start_turn("hello".into(), Some("dlv-1".into()))).expect("start_turn");
    assert_eq!(turn, "turn-1");

    let err = ready(driver.steer("more".into())).expect_err("this fake cannot steer");
    assert_eq!(err.kind, ErrorKind::SteerUnsupported);
    assert_eq!(err.to_string(), "steer_unsupported: ACP v1 cannot steer");

    ready(driver.set_model("example-model-mini".into())).expect("set_model");
    let snap = ready(driver.snapshot()).expect("snapshot");
    let Event::Session(now) = &snap[0] else {
        panic!("snapshot starts with the session: {snap:?}")
    };
    assert_eq!(now.vendor_session_id.as_deref(), Some("sess-0001"));
    assert_eq!(now.model.as_deref(), Some("example-model-mini"));
    ready(driver.close()).expect("close");

    let events = sink.0.lock().expect("sink lock").clone();
    assert_eq!(
        kinds(&events),
        ["session", "turn_started", "item", "turn_ended", "session"]
    );
    let Event::TurnStarted(started) = &events[1] else {
        panic!("{events:?}")
    };
    assert_eq!(started.delivery_id.as_deref(), Some("dlv-1"));
    let Event::Item(item) = &events[2] else {
        panic!("{events:?}")
    };
    assert_eq!(item.item.id, "turn-1:1", "minted id is <turn_id>:<n>");
}

#[test]
fn new_session_gives_an_id_before_the_first_turn() {
    let sink = Shared::default();
    let mut driver = FakeDriver::default();
    ready(driver.open(params(), Box::new(sink.clone()))).expect("open");
    let s = ready(driver.new_session()).expect("new_session");
    assert_eq!(s.vendor_session_id.as_deref(), Some("sess-new"));
    assert_eq!(kinds(&sink.0.lock().expect("sink lock")), ["session"]);
}

/// A command line may carry the identity brief (the vendor's own flag), and
/// the brief may ride the protocol's slot: neither shows in a debug print.
#[test]
fn open_params_debug_prints_no_argument_and_no_brief() {
    let mut p = params();
    p.argv = vec!["fake-cli".into(), "--rules".into(), "the brief's words".into(), "acp".into()];
    p.profile.never_ask_argv = Some(vec!["fake-cli".into(), "--rules".into(), "the brief's words".into(), "acp".into(), "--yes".into()]);
    p.identity_brief = Some(k5_agent_proto::IdentityBrief::new("the brief's words"));
    let s = format!("{p:?}");
    assert!(!s.contains("brief's words"), "{s}");
    assert!(s.contains("\"fake-cli\" +3 args"), "{s}");
    assert!(s.contains("\"fake-cli\" +4 args"), "{s}");
    assert!(s.contains("IdentityBrief(<17 bytes>)"), "{s}");
    assert!(s.contains("EXAMPLE_NO_UPDATE"), "a variable's name prints: {s}");
    let sign_in = k5_agent_proto::SignInCommand {
        argv: vec!["fake-cli".into(), "--rules".into(), "the brief's words".into(), "--login".into()],
        env: vec![("EXAMPLE_LOGIN".into(), "a value".into())],
    };
    let s = format!("{sign_in:?}");
    assert!(!s.contains("brief's words") && !s.contains("a value"), "{s}");
    assert!(s.contains("\"fake-cli\" +3 args") && s.contains("EXAMPLE_LOGIN"), "{s}");
}
