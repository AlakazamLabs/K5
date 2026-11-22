//! The Driver trait can be implemented with plain std, its futures are
//! `Send`, and events reach the sink in order. A fake driver stands in for a
//! vendor CLI; no runtime is involved (futures are polled with a no-op
//! waker and must be ready at once).

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use k5_agent_proto::{
    ApprovalMode, Capabilities, Driver, DriverError, ErrorKind, Event, EventSink, Item, ItemBody,
    ItemStatus, LaunchSpec, OpenParams, OutcomeSource, SessionInfo, TurnEnded, TurnOutcome,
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
    fn emit(&mut self, event: Event) -> Result<(), DriverError> {
        let sink = self
            .sink
            .as_mut()
            .ok_or_else(|| DriverError::new(ErrorKind::ProtocolViolation, "not open"))?;
        sink.emit(event);
        Ok(())
    }
}

impl Driver for FakeDriver {
    async fn open(
        &mut self,
        params: OpenParams,
        sink: Box<dyn EventSink>,
    ) -> Result<SessionInfo, DriverError> {
        let session = SessionInfo {
            harness: "fake".into(),
            cli_version: "1.0.0".into(),
            protocol_name: "acp".into(),
            protocol_version: "1".into(),
            vendor_session_id: None,
            model: params.launch.model,
            capabilities: Capabilities {
                load: true,
                approvals: true,
                ..Capabilities::default()
            },
        };
        self.sink = Some(sink);
        self.session = Some(session.clone());
        self.emit(Event::Session(session.clone()))?;
        Ok(session)
    }

    async fn resume(&mut self, vendor_session_id: String) -> Result<SessionInfo, DriverError> {
        let mut session = self
            .session
            .clone()
            .ok_or_else(|| DriverError::new(ErrorKind::ProtocolViolation, "not open"))?;
        if !(session.capabilities.load || session.capabilities.resume) {
            return Err(DriverError::new(
                ErrorKind::ResumeUnsupported,
                "no load or resume",
            ));
        }
        session.vendor_session_id = Some(vendor_session_id);
        self.session = Some(session.clone());
        self.emit(Event::Session(session.clone()))?;
        Ok(session)
    }

    async fn start_turn(&mut self, text: String) -> Result<String, DriverError> {
        self.turns += 1;
        let turn_id = format!("turn-{}", self.turns);
        self.emit(Event::TurnStarted {
            turn_id: turn_id.clone(),
            delivery_id: None,
        })?;
        self.emit(Event::Item {
            turn_id: turn_id.clone(),
            item: Item {
                id: "item-1".into(),
                status: ItemStatus::Completed,
                body: ItemBody::UserMessage { text },
            },
        })?;
        self.emit(Event::TurnEnded(TurnEnded {
            turn_id: turn_id.clone(),
            delivery_id: None,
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
        _option_id: String,
    ) -> Result<(), DriverError> {
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Vec<Event>, DriverError> {
        let session = self
            .session
            .clone()
            .ok_or_else(|| DriverError::new(ErrorKind::ProtocolViolation, "not open"))?;
        Ok(vec![Event::Session(session)])
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        self.sink = None;
        Ok(())
    }
}

#[test]
fn a_std_only_driver_reports_events_in_order() {
    let sink = Shared::default();
    let mut driver = FakeDriver::default();
    let params = OpenParams {
        launch: LaunchSpec {
            harness: "fake".into(),
            protocol_argv: vec!["fake-cli".into(), "acp".into()],
            raw_argv: vec!["fake-cli".into()],
            model: Some("example-model".into()),
            resume_vendor_session_id: Some("sess-0001".into()),
            first_prompt_held: true,
            approval_mode: ApprovalMode::Never,
            env_remove: vec![],
            env_set: vec![],
            help_note: None,
        },
        cwd: PathBuf::from("/work/alice"),
    };

    let opened = ready(driver.open(params, Box::new(sink.clone()))).expect("open");
    assert_eq!(
        opened.vendor_session_id, None,
        "no session until resume or the first turn"
    );
    assert_eq!(opened.model.as_deref(), Some("example-model"));

    let resumed = ready(driver.resume("sess-0001".into())).expect("resume");
    assert_eq!(resumed.vendor_session_id.as_deref(), Some("sess-0001"));

    let turn = ready(driver.start_turn("hello".into())).expect("start_turn");
    assert_eq!(turn, "turn-1");

    let err = ready(driver.steer("more".into())).expect_err("this fake cannot steer");
    assert_eq!(err.kind, ErrorKind::SteerUnsupported);
    assert_eq!(err.to_string(), "steer_unsupported: ACP v1 cannot steer");

    let snap = ready(driver.snapshot()).expect("snapshot");
    assert_eq!(snap, vec![Event::Session(resumed.clone())]);
    ready(driver.close()).expect("close");

    let events = sink.0.lock().expect("sink lock").clone();
    let kinds: Vec<String> = events
        .iter()
        .map(|e| {
            let v = serde_json::to_value(e).expect("event serialises");
            v["kind"].as_str().expect("kind is a string").to_owned()
        })
        .collect();
    assert_eq!(
        kinds,
        ["session", "session", "turn_started", "item", "turn_ended"]
    );
}

#[test]
fn a_vec_is_a_sink() {
    let mut sink: Vec<Event> = Vec::new();
    sink.emit(Event::RawOpen);
    sink.emit(Event::RawClosed);
    assert_eq!(sink, vec![Event::RawOpen, Event::RawClosed]);
}
