//! The pane's driver: one adapter per protocol, behind the contract's
//! `Driver` trait. The trait is not object-safe (its methods return
//! `impl Future`), so the pane dispatches through [`AnyDriver`], an enum.
//!
//! There is no protocol adapter here. A build with the
//! `stub-driver` feature has the scripted stub the PTY tests drive; a
//! release build has none, and every launch falls back to the raw CLI.
//!
//! The driver runs on its own thread ([`DriverThread`]), one call at a
//! time, so a slow call never stops the screen or the link. Its events go
//! straight to the app through the sink.

#[cfg(any(test, feature = "stub-driver"))]
pub mod call_log;
#[cfg(feature = "stub-driver")]
pub mod stub;

use std::future::Future;
use std::pin::pin;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;

use k5_agent_proto::{Driver, DriverError, ErrorKind, Event, EventSink, OpenParams, ResumeKind, SessionInfo};

/// Every adapter this build has.
pub enum AnyDriver {
    #[cfg(feature = "stub-driver")]
    Stub(stub::StubDriver),
}

/// The adapter for `harness`, if this build has one.
pub fn for_harness(harness: &str) -> Option<AnyDriver> {
    let _ = harness;
    #[cfg(feature = "stub-driver")]
    {
        Some(AnyDriver::Stub(stub::StubDriver::from_env()))
    }
    #[cfg(not(feature = "stub-driver"))]
    {
        None
    }
}

macro_rules! each {
    ($self:ident, $d:ident => $e:expr) => {
        match *$self {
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
    /// open a new session.
    Open { harness: String, params: OpenParams, resume: Option<String> },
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
    Done(Result<(), DriverError>),
    Snapshot(Result<Vec<Event>, DriverError>),
}

/// What the driver thread hands the app.
pub enum Out {
    Event(Event),
    Reply(u64, Reply),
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
                for (id, call) in rx {
                    let reply = run(&mut driver, call, &out);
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

fn none_open() -> DriverError {
    DriverError::new(ErrorKind::ProcessExited, "the agent's session is not open")
}

fn run(driver: &mut Option<AnyDriver>, call: Call, out: &Arc<dyn Fn(Out) + Send + Sync>) -> Reply {
    match call {
        Call::Open { harness, params, resume } => {
            if let Some(mut old) = driver.take() {
                let _ = block_on(old.close());
            }
            let Some(mut d) = for_harness(&harness) else {
                return Reply::Opened(Err(DriverError::new(
                    ErrorKind::Unsupported,
                    format!("this build has no protocol adapter for {harness} yet"),
                )));
            };
            let opened = block_on(d.open(params, Box::new(Sink(Arc::clone(out)))));
            let r = match opened {
                Err(e) => Err(e),
                Ok(info) => match resume {
                    Some(id) => match block_on(d.resume(id.clone())) {
                        Ok(kind) => Ok((SessionInfo { vendor_session_id: Some(id), ..info }, Some(Ok(kind)))),
                        Err(e) => block_on(d.new_session()).map(|s| (s, Some(Err(e)))),
                    },
                    None => block_on(d.new_session()).map(|s| (s, None)),
                },
            };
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_build_without_the_stub_has_no_adapter_yet() {
        assert!(for_harness("grok").is_none());
    }
}
