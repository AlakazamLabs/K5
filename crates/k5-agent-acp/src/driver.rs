//! [`AcpDriver`]: the `Driver` methods, the connection thread and the
//! child's lifetime.

use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use agent_client_protocol::{Agent, ByteStreams, Client, UntypedMessage};
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::channel::oneshot;
use futures::AsyncReadExt;
use k5_agent_proto::{
    ApprovalMode, Driver, DriverError, ErrorKind, Event, EventSink, OpenParams, ResumeKind, SessionInfo, SignInCommand,
};

use crate::core::{Cmd, Core, Msg, Reply, Shared};
use crate::tail::Tail;
use crate::{process, Audit, AuditFn, Deadlines, LogFn, LogLevel};

/// The ACP driver. One per vendor CLI process: `open` starts it, `close`
/// ends it.
pub struct AcpDriver {
    harness: String,
    log: LogFn,
    audit: AuditFn,
    deadlines: Deadlines,
    conn: Option<Conn>,
}

struct Conn {
    tx: UnboundedSender<Msg>,
    pid: u32,
    /// Set once the connection thread has ended and reaped the child: its
    /// group id may then belong to someone else, so nothing signals it.
    reaped: Arc<std::sync::atomic::AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    /// Fires when the connection thread has ended the child.
    done: Option<oneshot::Receiver<()>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for AcpDriver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcpDriver").field("harness", &self.harness).field("open", &self.conn.is_some()).finish()
    }
}

fn not_open() -> DriverError {
    DriverError::new(ErrorKind::ProcessExited, "the agent is not running")
}

impl AcpDriver {
    /// A driver for the host's harness `harness` (its own name for the
    /// agent, reported in `session`), with the default [`Deadlines`], no
    /// log and no audit.
    pub fn new(harness: impl Into<String>) -> AcpDriver {
        AcpDriver {
            harness: harness.into(),
            log: Arc::new(|_: LogLevel, _: &str| {}),
            audit: Arc::new(|_: &Audit| {}),
            deadlines: Deadlines::default(),
            conn: None,
        }
    }

    /// Where the driver's log lines go.
    pub fn with_log(mut self, log: LogFn) -> AcpDriver {
        self.log = log;
        self
    }

    /// Where the driver's audit records go.
    pub fn with_audit(mut self, audit: AuditFn) -> AcpDriver {
        self.audit = audit;
        self
    }

    /// Other deadlines (tests shorten them).
    pub fn with_deadlines(mut self, deadlines: Deadlines) -> AcpDriver {
        self.deadlines = deadlines;
        self
    }

    fn send(&self, cmd: Cmd) -> Result<(), DriverError> {
        let conn = self.conn.as_ref().ok_or_else(not_open)?;
        conn.tx.unbounded_send(Msg::Cmd(cmd)).map_err(|_| not_open())
    }

    fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Cmd) -> Result<oneshot::Receiver<Result<T, DriverError>>, DriverError> {
        let (tx, rx) = oneshot::channel();
        self.send(make(tx))?;
        Ok(rx)
    }

    async fn wait<T>(rx: Result<oneshot::Receiver<Result<T, DriverError>>, DriverError>) -> Result<T, DriverError> {
        rx?.await.unwrap_or_else(|_| Err(not_open()))
    }

    fn start(&mut self, params: OpenParams, sink: Box<dyn EventSink>) -> Result<(), DriverError> {
        // Never-ask mode starts the profile's own command for it, whole: a
        // vendor's flag may have to sit before a subcommand.
        let argv = match (&params.approval_mode, &params.profile.never_ask_argv) {
            (ApprovalMode::Never, Some(v)) if !v.is_empty() => v.clone(),
            _ => params.argv.clone(),
        };
        let spawned = process::spawn(&argv, &params)?;
        let pid = spawned.pid;
        let tail = Arc::new(Mutex::new(Tail::default()));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (tx, rx) = unbounded::<Msg>();
        let (done_tx, done_rx) = oneshot::channel::<()>();

        // The child's stderr never reaches the terminal: a bounded tail.
        let mut stderr = spawned.stderr;
        let stderr_tail = Arc::clone(&tail);
        let stderr_thread = std::thread::Builder::new().name("acp-stderr".into()).spawn(move || {
            async_io::block_on(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => stderr_tail.lock().unwrap_or_else(|e| e.into_inner()).push(&buf[..n]),
                    }
                }
            });
        });
        if let Err(e) = stderr_thread {
            // Unread, the pipe would fill and the CLI would block.
            process::kill_now(pid, None);
            return Err(DriverError::new(ErrorKind::HandshakeFailed, format!("could not read the CLI's stderr: {e}")));
        }

        let (stdin, stdout, child) = (spawned.stdin, spawned.stdout, spawned.child);
        let (harness, log, audit, deadlines) = (self.harness.clone(), Arc::clone(&self.log), Arc::clone(&self.audit), self.deadlines);
        let reaped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let thread_reaped = Arc::clone(&reaped);
        let core_shared = Arc::clone(&shared);
        let core_tx = tx.clone();
        let thread = std::thread::Builder::new()
            .name("acp-connection".into())
            .spawn(move || {
                let (tx_n, tx_r, tx_c) = (core_tx.clone(), core_tx.clone(), core_tx.clone());
                let (core_done_tx, core_done_rx) = oneshot::channel::<()>();
                let connection =
                    Client
                        .v1()
                        .name(crate::CLIENT_NAME)
                        .on_receive_notification(
                            async move |n: UntypedMessage, _cx| {
                                let _ = tx_n.unbounded_send(Msg::Notification(n));
                                Ok(())
                            },
                            agent_client_protocol::on_receive_notification!(),
                        )
                        .on_receive_request(
                            async move |r: UntypedMessage, responder, _cx| {
                                let _ = tx_r.unbounded_send(Msg::Request(r, responder));
                                Ok(())
                            },
                            agent_client_protocol::on_receive_request!(),
                        )
                        .connect_with(ByteStreams::new(stdin, stdout), async move |cx: agent_client_protocol::v1::ConnectionTo<Agent>| {
                            // The end of the agent's output reaches the loop
                            // after everything it sent before.
                            let watch = cx.clone();
                            let _ = cx.spawn(async move {
                                watch.incoming_closed().await;
                                let _ = tx_c.unbounded_send(Msg::Closed);
                                Ok(())
                            });
                            Core::new(cx, core_tx, sink, params, harness, log, audit, deadlines, core_shared, tail).run(rx).await;
                            let _ = core_done_tx.send(());
                            Ok(())
                        });
                // Once the loop has ended, the connection gets a moment to
                // flush and close stdin; it is not left waiting on an agent
                // that keeps its output open.
                let grace = async move {
                    let _ = core_done_rx.await;
                    async_io::Timer::after(std::time::Duration::from_secs(1)).await;
                };
                async_io::block_on(async move {
                    let connection = std::pin::pin!(connection);
                    let grace = std::pin::pin!(grace);
                    let _ = futures::future::select(connection, grace).await;
                });
                // stdin is closed now (the transport is gone): the clean end.
                process::finish(child, pid);
                thread_reaped.store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = done_tx.send(());
            })
            .map_err(|e| DriverError::new(ErrorKind::HandshakeFailed, format!("could not start the connection thread: {e}")))?;
        self.conn = Some(Conn { tx, pid, reaped, shared, done: Some(done_rx), thread: Some(thread) });
        Ok(())
    }

    /// End the connection and the child, waiting for the clean end.
    async fn end(&mut self) {
        let Some(mut conn) = self.conn.take() else { return };
        let (tx, rx) = oneshot::channel();
        if conn.tx.unbounded_send(Msg::Cmd(Cmd::Close(tx))).is_ok() {
            let _ = rx.await;
        }
        if let Some(done) = conn.done.take() {
            let _ = done.await;
        }
        if let Some(t) = conn.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for AcpDriver {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            // Dropped without `close`: the group ends at once.
            let _ = conn.tx.unbounded_send(Msg::Shutdown);
            if !conn.reaped.load(std::sync::atomic::Ordering::SeqCst) {
                process::kill_now(conn.pid, None);
            }
        }
    }
}

impl Driver for AcpDriver {
    async fn open(&mut self, params: OpenParams, sink: Box<dyn EventSink>) -> Result<SessionInfo, DriverError> {
        self.end().await;
        self.start(params, sink)?;
        let r = Self::wait(self.ask(Cmd::Init)).await;
        if r.is_err() {
            self.end().await;
        }
        r
    }

    async fn new_session(&mut self) -> Result<SessionInfo, DriverError> {
        Self::wait(self.ask(Cmd::NewSession)).await
    }

    async fn resume(&mut self, vendor_session_id: String) -> Result<ResumeKind, DriverError> {
        Self::wait(self.ask(|r| Cmd::Resume(vendor_session_id, r))).await
    }

    async fn start_turn(&mut self, text: String, delivery_id: Option<String>) -> Result<String, DriverError> {
        Self::wait(self.ask(|reply| Cmd::StartTurn { text, delivery_id, reply })).await
    }

    async fn steer(&mut self, text: String) -> Result<(), DriverError> {
        let _ = text;
        Err(DriverError::new(ErrorKind::SteerUnsupported, "ACP has no steer: the message waits for the turn's end"))
    }

    async fn interrupt(&mut self) -> Result<(), DriverError> {
        Self::wait(self.ask(Cmd::Interrupt)).await
    }

    async fn respond(&mut self, request_id: String, option_id: Option<String>, text: Option<String>) -> Result<(), DriverError> {
        Self::wait(self.ask(|reply| Cmd::Respond { request_id, option_id, text, reply })).await
    }

    async fn set_model(&mut self, model: String) -> Result<(), DriverError> {
        Self::wait(self.ask(|r| Cmd::SetModel(model, r))).await
    }

    async fn snapshot(&mut self) -> Result<Vec<Event>, DriverError> {
        Self::wait(self.ask(Cmd::Snapshot)).await
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        self.end().await;
        Ok(())
    }

    fn sign_in_command(&self) -> Option<SignInCommand> {
        let conn = self.conn.as_ref()?;
        conn.shared.lock().unwrap_or_else(|e| e.into_inner()).sign_in.clone()
    }
}
