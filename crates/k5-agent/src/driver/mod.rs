//! The pane's driver: one adapter per protocol, behind the contract's
//! `Driver` trait. The trait is not object-safe (its methods return
//! `impl Future`), so the pane dispatches through [`AnyDriver`], an enum.
//!
//! The ACP adapter (`k5-agent-acp`) drives Grok Build (`harness = grok`);
//! Antigravity joins it in S3b. A build with the `stub-driver` feature has
//! the scripted stub the PTY tests drive instead, for every harness; a
//! harness with no adapter falls back to the raw CLI.
//!
//! The driver runs on its own thread ([`DriverThread`]), one call at a
//! time, so a slow call never stops the screen or the link. Its events go
//! straight to the app through the sink. **One exception to "one at a
//! time":** while `start_turn` waits for the agent to take a prompt, an
//! interrupt, an answer or a close does not wait behind it. The thread drops
//! the waiting `start_turn` (the contract allows it: that abandons the call
//! locally, never the turn), replies [`Reply::StartAbandoned`], and runs the
//! urgent call at once. The turn's acceptance then reaches the app as the
//! driver's `turn_started` event, and a failure as a `turn_ended` with no
//! `turn_started` before it (the ACP driver's rule for a caller that left).
//!
//! The ACP driver reports no per-turn usage: ACP's `usage_update` is the
//! context window and its cost, which nothing here reads.

#[cfg(any(test, feature = "stub-driver"))]
pub mod call_log;
#[cfg(feature = "stub-driver")]
pub mod stub;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::pin;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::Duration;

use k5_agent_acp::AcpDriver;
use k5_agent_proto::{Driver, DriverError, ErrorKind, Event, EventSink, OpenParams, ResumeKind, SessionInfo, SignInCommand};

/// The harnesses the ACP adapter drives (a stub build drives every
/// harness with the stub).
#[cfg_attr(feature = "stub-driver", allow(dead_code))]
pub const ACP_HARNESSES: &[&str] = &["grok"];

/// Every adapter this build has.
pub enum AnyDriver {
    #[cfg_attr(feature = "stub-driver", allow(dead_code))]
    Acp(AcpDriver),
    #[cfg(feature = "stub-driver")]
    Stub(stub::StubDriver),
}

/// The adapter for `harness`, if this build has one. `log` takes the
/// driver's log lines, `audit` its audit records.
pub fn for_harness(harness: &str, log: k5_agent_acp::LogFn, audit: k5_agent_acp::AuditFn) -> Option<AnyDriver> {
    #[cfg(feature = "stub-driver")]
    {
        let _ = (harness, log, audit);
        Some(AnyDriver::Stub(stub::StubDriver::from_env()))
    }
    #[cfg(not(feature = "stub-driver"))]
    {
        ACP_HARNESSES.contains(&harness).then(|| AnyDriver::Acp(AcpDriver::new(harness).with_log(log).with_audit(audit)))
    }
}

macro_rules! each {
    ($self:ident, $d:ident => $e:expr) => {
        match *$self {
            AnyDriver::Acp(ref mut $d) => $e,
            #[cfg(feature = "stub-driver")]
            AnyDriver::Stub(ref mut $d) => $e,
        }
    };
}

impl Driver for AnyDriver {
    async fn open(&mut self, params: OpenParams, sink: Box<dyn EventSink>) -> Result<SessionInfo, DriverError> {
        let _ = (&params, &sink);
        each!(self, d => d.open(params, sink).await)
    }
    async fn new_session(&mut self) -> Result<SessionInfo, DriverError> {
        each!(self, d => d.new_session().await)
    }
    async fn resume(&mut self, vendor_session_id: String) -> Result<ResumeKind, DriverError> {
        let _ = &vendor_session_id;
        each!(self, d => d.resume(vendor_session_id).await)
    }
    async fn start_turn(&mut self, text: String, delivery_id: Option<String>) -> Result<String, DriverError> {
        let _ = (&text, &delivery_id);
        each!(self, d => d.start_turn(text, delivery_id).await)
    }
    async fn steer(&mut self, text: String) -> Result<(), DriverError> {
        let _ = &text;
        each!(self, d => d.steer(text).await)
    }
    async fn interrupt(&mut self) -> Result<(), DriverError> {
        each!(self, d => d.interrupt().await)
    }
    async fn respond(&mut self, request_id: String, option_id: Option<String>, text: Option<String>) -> Result<(), DriverError> {
        let _ = (&request_id, &option_id, &text);
        each!(self, d => d.respond(request_id, option_id, text).await)
    }
    async fn set_model(&mut self, model: String) -> Result<(), DriverError> {
        let _ = &model;
        each!(self, d => d.set_model(model).await)
    }
    async fn snapshot(&mut self) -> Result<Vec<Event>, DriverError> {
        each!(self, d => d.snapshot().await)
    }
    async fn close(&mut self) -> Result<(), DriverError> {
        each!(self, d => d.close().await)
    }
    fn sign_in_command(&self) -> Option<SignInCommand> {
        match self {
            AnyDriver::Acp(d) => d.sign_in_command(),
            #[cfg(feature = "stub-driver")]
            AnyDriver::Stub(d) => d.sign_in_command(),
        }
    }
}

// ── a minimal executor: the contract names no runtime ───────────────────

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Run a future to completion on this thread.
pub fn block_on<F: Future>(f: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

// ── the driver thread ───────────────────────────────────────────────────

/// One call to the driver.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// Start the CLI (a new adapter each time), then resume `resume` or
    /// open a new session. `new_if_resume_fails`: a resume the agent can't
    /// do opens a new session instead (the stop-and-resume of §5.2, which
    /// says so); false for the launch's own resume (S5b), which then fails
    /// with the agent's reason and never starts another vendor session.
    Open { harness: String, params: Box<OpenParams>, resume: Option<String>, new_if_resume_fails: bool },
    StartTurn { text: String, delivery_id: Option<String> },
    Steer(String),
    Interrupt,
    Respond { request_id: String, option_id: Option<String>, text: Option<String> },
    SetModel(String),
    Snapshot,
    Close,
}

/// What a call came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The session is open: what the agent reported, and how a resume went
    /// (`None` for a new session; an error when the resume failed and a
    /// new session was opened instead).
    Opened(Result<(SessionInfo, Option<Result<ResumeKind, DriverError>>), DriverError>),
    TurnStarted(Result<String, DriverError>),
    /// The waiting `start_turn` was dropped so an urgent call could run:
    /// the turn's acceptance comes as a `turn_started` event (with the
    /// message's delivery id), a failure as an `error` event.
    StartAbandoned,
    Done(Result<(), DriverError>),
    Snapshot(Result<Vec<Event>, DriverError>),
}

/// What the driver thread hands the app.
pub enum Out {
    Event(Event),
    Reply(u64, Reply),
    /// After each open: the agent's own sign-in command, if it offered one
    /// (sent before the open's reply).
    SignIn(Option<SignInCommand>),
    /// A line of the driver's log (content-free by the driver's rule).
    Log(k5_agent_acp::LogLevel, String),
    /// One of the driver's audit records (never-ask answers, refused
    /// requests).
    Audit(k5_agent_acp::Audit),
}

/// The handle the app holds.
pub struct DriverThread {
    tx: Sender<(u64, Call)>,
    next: u64,
}

struct Sink(Arc<dyn Fn(Out) + Send + Sync>);

impl EventSink for Sink {
    fn emit(&mut self, event: Event) {
        (self.0)(Out::Event(event));
    }
}

impl DriverThread {
    pub fn start(out: Arc<dyn Fn(Out) + Send + Sync>) -> DriverThread {
        let (tx, rx) = channel::<(u64, Call)>();
        std::thread::Builder::new()
            .name("pane-driver".into())
            .spawn(move || {
                let mut driver: Option<AnyDriver> = None;
                let mut backlog: VecDeque<(u64, Call)> = VecDeque::new();
                loop {
                    let (id, call) = match backlog.pop_front() {
                        Some(c) => c,
                        None => match rx.recv() {
                            Ok(c) => c,
                            Err(_) => break,
                        },
                    };
                    let reply = match call {
                        Call::StartTurn { text, delivery_id } => match driver.as_mut() {
                            None => Reply::TurnStarted(Err(none_open())),
                            Some(d) => start_turn(d, text, delivery_id, &rx, &mut backlog),
                        },
                        other => run(&mut driver, other, &out),
                    };
                    out(Out::Reply(id, reply));
                }
            })
            .expect("spawn the driver thread");
        DriverThread { tx, next: 1 }
    }

    /// Send a call; its reply comes back as `Out::Reply(id, …)`.
    pub fn call(&mut self, call: Call) -> u64 {
        let id = self.next;
        self.next += 1;
        let _ = self.tx.send((id, call));
        id
    }
}

/// A call that does not wait behind a `start_turn` still waiting for the
/// agent to take the prompt.
fn urgent(c: &Call) -> bool {
    matches!(c, Call::Interrupt | Call::Respond { .. } | Call::Close)
}

/// Run `start_turn`, watching the call channel while it waits: an urgent
/// call drops it ([`Reply::StartAbandoned`]) and runs next; any other call
/// waits in `backlog` for its turn.
fn start_turn(
    d: &mut AnyDriver,
    text: String,
    delivery_id: Option<String>,
    rx: &Receiver<(u64, Call)>,
    backlog: &mut VecDeque<(u64, Call)>,
) -> Reply {
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(d.start_turn(text, delivery_id));
    loop {
        if let Poll::Ready(r) = f.as_mut().poll(&mut cx) {
            return Reply::TurnStarted(r);
        }
        loop {
            match rx.try_recv() {
                Ok((id, call)) if urgent(&call) => {
                    backlog.push_front((id, call));
                    return Reply::StartAbandoned;
                }
                Ok(c) => backlog.push_back(c),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        // Woken by the driver, or soon after a call arrives.
        std::thread::park_timeout(Duration::from_millis(10));
    }
}

fn none_open() -> DriverError {
    DriverError::new(ErrorKind::ProcessExited, "the agent's session is not open")
}

fn run(driver: &mut Option<AnyDriver>, call: Call, out: &Arc<dyn Fn(Out) + Send + Sync>) -> Reply {
    match call {
        Call::Open { harness, params, resume, new_if_resume_fails } => {
            if let Some(mut old) = driver.take() {
                let _ = block_on(old.close());
            }
            let log_out = Arc::clone(out);
            let log: k5_agent_acp::LogFn = Arc::new(move |level, line: &str| log_out(Out::Log(level, line.to_owned())));
            let audit_out = Arc::clone(out);
            let audit: k5_agent_acp::AuditFn = Arc::new(move |a: &k5_agent_acp::Audit| audit_out(Out::Audit(a.clone())));
            let Some(mut d) = for_harness(&harness, log, audit) else {
                out(Out::SignIn(None));
                return Reply::Opened(Err(DriverError::new(
                    ErrorKind::Unsupported,
                    format!("this build has no protocol adapter for {harness} yet"),
                )));
            };
            let opened = block_on(d.open(*params, Box::new(Sink(Arc::clone(out)))));
            let r = match opened {
                Err(e) => Err(e),
                Ok(info) => match resume {
                    Some(id) => match block_on(d.resume(id.clone())) {
                        Ok(kind) => Ok((SessionInfo { vendor_session_id: Some(id), ..info }, Some(Ok(kind)))),
                        Err(e) if !new_if_resume_fails => Err(e),
                        Err(e) => block_on(d.new_session()).map(|s| (s, Some(Err(e)))),
                    },
                    None => block_on(d.new_session()).map(|s| (s, None)),
                },
            };
            out(Out::SignIn(d.sign_in_command()));
            *driver = Some(d);
            Reply::Opened(r)
        }
        Call::StartTurn { text, delivery_id } => {
            Reply::TurnStarted(driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.start_turn(text, delivery_id))))
        }
        Call::Steer(text) => Reply::Done(driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.steer(text)))),
        Call::Interrupt => Reply::Done(driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.interrupt()))),
        Call::Respond { request_id, option_id, text } => Reply::Done(
            driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.respond(request_id, option_id, text))),
        ),
        Call::SetModel(m) => Reply::Done(driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.set_model(m)))),
        Call::Snapshot => Reply::Snapshot(driver.as_mut().map_or_else(|| Err(none_open()), |d| block_on(d.snapshot()))),
        Call::Close => {
            let r = match driver.take() {
                Some(mut d) => block_on(d.close()),
                None => Ok(()),
            };
            Reply::Done(r)
        }
    }
}

/// The stub driver's id for its `n`th turn in pane process `pid`: unique
/// within the K2 session across runs (a re-mint or a takeover is a new
/// process), as the contract asks.
#[cfg_attr(not(feature = "stub-driver"), allow(dead_code))]
pub(crate) fn stub_turn_id(n: usize, pid: u32) -> String {
    format!("t{n}-{pid}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two pane runs of one session never mint the same turn id;
    /// one run's turns differ too.
    #[test]
    fn the_stub_turn_ids_are_unique_across_runs() {
        assert_ne!(stub_turn_id(1, 100), stub_turn_id(1, 200), "a new run's first turn");
        assert_ne!(stub_turn_id(1, 100), stub_turn_id(2, 100));
        assert_ne!(stub_turn_id(1, 12), stub_turn_id(11, 2), "no two (n, pid) read the same");
    }

    #[test]
    fn block_on_runs_a_future_that_waits_on_another_thread() {
        let (tx, rx) = std::sync::mpsc::channel::<u32>();
        struct Recv(std::sync::mpsc::Receiver<u32>, bool);
        impl Future for Recv {
            type Output = u32;
            fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<u32> {
                match self.0.try_recv() {
                    Ok(v) => Poll::Ready(v),
                    Err(_) => {
                        if !self.1 {
                            self.1 = true;
                            let w = cx.waker().clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(std::time::Duration::from_millis(20));
                                w.wake();
                            });
                        }
                        Poll::Pending
                    }
                }
            }
        }
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(5));
            tx.send(7).unwrap();
        });
        assert_eq!(block_on(Recv(rx, false)), 7);
    }

    #[cfg(not(feature = "stub-driver"))]
    #[test]
    fn grok_gets_the_acp_driver_and_an_unknown_harness_none() {
        let log: k5_agent_acp::LogFn = Arc::new(|_, _: &str| {});
        let audit: k5_agent_acp::AuditFn = Arc::new(|_: &k5_agent_acp::Audit| {});
        assert!(matches!(for_harness("grok", log.clone(), audit.clone()), Some(AnyDriver::Acp(_))));
        assert!(for_harness("example-unknown", log, audit).is_none());
    }
}
