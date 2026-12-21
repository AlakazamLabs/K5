//! The pane's one loop: start-up in order, then every key,
//! driver event, daemon command and link note goes through [`App`] on the
//! main thread, which owns all state, draws, and takes the one exit path.
//!
//! **Every message the daemon handed the pane is acked, whatever happens**:
//! started, held for the turn's end, refused while the raw CLI is open,
//! failed when the agent could not start, or refused on every orderly exit
//! (so S4 can send it again or type it). Only a crash can't ack.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::process::Child;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use k5_agent_link::{
    AckResult, AuditKind, Command, LaunchSpec, LinkAudit, LinkItem, LinkLog, LogLevel, Numbered, MAX_AUDIT_FIELD_BYTES,
    RAW_OPEN_REASON, SIGN_IN_REASON,
};
use k5_agent_proto::{
    ApprovalAsked, Capabilities, DriverError, ErrorKind, ErrorReport, Event, Item, ItemBody, ItemStatus, OutcomeSource,
    RawOpen, RawPurpose, SessionInfo, SignInCommand, TextBody, TurnEnded, TurnItem, TurnOutcome,
};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::driver::{Call, DriverThread, Out, Reply};
use crate::link::client::LinkClient;
use crate::link::hello::{self, HelloFailed, Retry};
use crate::link::outbox::Pushed;
use crate::link::shape::Shaper;
use crate::link::{Final, Link, Note, Unreadable};
use crate::names::{provider_label, PANE_BINARY_NAME, PRODUCT_NAME};
use crate::raw::Purpose;
use crate::startup::Claim;
use crate::view::band;
use crate::view::blocks::{dim, gutter, red, yellow, Transcript, INDENT};
use crate::view::input::InputBox;
use crate::view::screen::Screen;
use crate::view::status::{self, State, Status};
use crate::view::ansi;
use crate::{children, raw, shell, signals, startup, term};

// The reason given when a message arrives while the raw CLI is open
// (the daemon then types it into the raw CLI), and the one given while
// signing in when the pane must refuse rather than hold, are
// `k5_agent_link::RAW_OPEN_REASON` and `k5_agent_link::SIGN_IN_REASON`: one
// copy, shared with the daemon.
/// The reason every held message is refused with on an orderly exit.
pub const EXITING_REASON: &str = "the pane is exiting";
/// The reason every held message is refused with when the session ended.
pub const ENDED_REASON: &str = "session ended";

/// After this long detached, the warning line says when the link was lost.
const SAY_WHEN_AFTER: Duration = Duration::from_secs(60);
/// How long a status-line flash stays.
const FLASH_FOR: Duration = Duration::from_secs(2);
/// How long the raw CLI gets after TERM before KILL.
const RAW_GRACE: Duration = Duration::from_secs(2);

/// Exit codes.
const EXIT_USAGE: i32 = 2;
const EXIT_REFUSED: i32 = 1;
const EXIT_STALE: i32 = 3;

/// Start the pane, in order. Step 1 (the claim) was done by `main` before
/// any thread existed.
pub fn run(claim: Option<Claim>, args: &[String]) -> i32 {
    let launch = match startup::parse_args(args) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{PANE_BINARY_NAME}: {e}");
            eprintln!("usage: {PANE_BINARY_NAME} run --harness <harness> --session <session id> [--headless]");
            return EXIT_USAGE;
        }
    };
    let Some(claim) = claim else {
        eprintln!("{PANE_BINARY_NAME}: no start-up claim in the environment; {PRODUCT_NAME} starts this pane, it is not run by hand");
        return EXIT_USAGE;
    };
    let Some(sock) = startup::hook_sock() else {
        eprintln!("{PANE_BINARY_NAME}: no session socket in the environment; {PRODUCT_NAME} starts this pane, it is not run by hand");
        return EXIT_USAGE;
    };
    signals::install();
    term::install_panic_hook(PANE_BINARY_NAME);
    // 2. The link secret, and this run's id.
    let (secret, run_id) = match (startup::make_secret(), startup::new_run_id()) {
        (Ok(s), Ok(r)) => (s, r),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{PANE_BINARY_NAME}: {e}");
            return EXIT_REFUSED;
        }
    };
    let client = LinkClient::new(sock, secret, run_id);
    // 3–4. Hello, and its answer. A `restart_requested` now is ignored
    // (exiting would only loop: the next wake starts this same binary).
    let hello = match hello::hello(&client, Some(claim.as_str()), || None, Retry::STARTUP, signals::pending) {
        Ok(h) => h,
        Err(e) => {
            if e != HelloFailed::Stopped {
                eprintln!("{PANE_BINARY_NAME}: {}", ansi::clean(&e.words()));
            }
            return match e {
                HelloFailed::Stale => EXIT_STALE,
                HelloFailed::Ended(_) => 0,
                HelloFailed::Stopped => 130,
                _ => EXIT_REFUSED,
            };
        }
    };
    drop(claim);

    let (tx, rx) = channel::<Msg>();
    let headless = launch.headless;
    let log: Box<dyn Fn(&str) + Send + Sync> = if headless {
        Box::new(|line: &str| eprintln!("{PANE_BINARY_NAME}: {line}"))
    } else {
        Box::new(|_: &str| {})
    };
    let ltx = Mutex::new(tx.clone());
    let link = Link::with_timing(
        client,
        &hello,
        Box::new(move |n| {
            let _ = ltx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Link(n));
        }),
        log,
        link_timing(),
    );
    link.start();

    let (screen, keys) = if headless {
        (None, None)
    } else {
        if let Err(e) = term::enter() {
            eprintln!("{PANE_BINARY_NAME}: cannot use this terminal ({}); run with --headless", e.kind());
            link.shutdown();
            return EXIT_REFUSED;
        }
        let (cols, rows) = term::size();
        let mut screen = Screen::new(screen_out(), cols, rows);
        let _ = screen.begin();
        let ktx = Mutex::new(tx.clone());
        let keys = term::Keys::start(move |ev| {
            let _ = ktx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Key(ev));
        });
        (Some(screen), Some(keys))
    };
    let dtx = Mutex::new(tx.clone());
    let driver = DriverThread::start(Arc::new(move |o| {
        let _ = dtx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Driver(o));
    }));

    let spec = launch_for(&hello);
    let mut app = App::new(launch.harness.clone(), spec, headless, link, driver, screen, keys, tx);
    app.open(None);
    app.main_loop(rx)
}

/// The launch as this pane uses it: no field newer than the contract
/// version the daemon answered with (contract 2: the identity brief and the
/// separate sign-in line), even if one is present.
fn launch_for(hello: &k5_agent_link::HelloResponse) -> LaunchSpec {
    hello.launch.clone().for_contract(hello.contract_version)
}

/// The link's timing: the shipped one, or (stub test builds only) a
/// shorter one for the detached-mode PTY tests.
fn link_timing() -> crate::link::Timing {
    #[cfg(feature = "stub-driver")]
    if let Ok(v) = std::env::var(crate::driver::stub::LINK_TIMING_ENV) {
        let ms: Vec<u64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
        if let [detach, reattach] = ms[..] {
            return crate::link::Timing {
                detach_after: Duration::from_millis(detach),
                reattach_every: Duration::from_millis(reattach),
            };
        }
    }
    crate::link::Timing::default()
}

/// Where the pane draws: the terminal. A stub-driver test build may also
/// copy every byte to a file (`K5_AGENT_STUB_TEE`), for
/// captures of exactly what the pane sends.
fn screen_out() -> Box<dyn Write + Send> {
    #[cfg(feature = "stub-driver")]
    if let Some(path) = std::env::var_os(crate::driver::stub::TEE_ENV) {
        if let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            return Box::new(Tee(std::io::stdout(), file));
        }
    }
    Box::new(std::io::stdout())
}

#[cfg(feature = "stub-driver")]
struct Tee(std::io::Stdout, std::fs::File);

#[cfg(feature = "stub-driver")]
impl Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.0.write(buf)?;
        let _ = self.1.write_all(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        let _ = self.1.flush();
        self.0.flush()
    }
}

/// Everything the loop hears.
#[expect(clippy::large_enum_variant, reason = "a message is moved once, from its channel to its handler, and few wait at a time")]
enum Msg {
    Key(TermEvent),
    Link(Note),
    Driver(Out),
    Shell(shell::Done),
}

/// Who a turn or message came from: a daemon command (its number and
/// delivery id), or the person typing in the pane.
type Origin = Option<(u64, String)>;

struct Turn {
    id: String,
    started: Instant,
    steering: usize,
}

struct Queued {
    text: String,
    from: Origin,
}

enum Ctx {
    /// Open the agent. `first`: at start-up (a failure falls back to the
    /// raw CLI); `after_stop`: resuming after a stopped turn;
    /// `launch_resume`: the launch's own resume (S5b), which fails loudly.
    Open { first: bool, after_stop: bool, launch_resume: bool },
    StartTurn { text: String, from: Origin },
    /// `turn_id`: the turn it was steered into, read when it was sent: the
    /// ack names that turn even if it ends (or the next one starts) before
    /// the reply.
    Steer { text: String, from: Origin, turn_id: String },
    /// An interrupt: from a daemon command (`from`), or the person's Esc.
    Interrupt { from: Option<u64> },
    Respond { from: Option<u64> },
    SetModel { from: u64 },
    Snapshot,
    Close { then: AfterClose },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterClose {
    Raw(Purpose),
    /// A stopped turn: resume the same vendor session.
    Resume,
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Opening,
    Ready,
    /// A turn was stopped; the same session is being resumed.
    Stopped,
    Error,
    Raw,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Main,
    ConfirmRaw(Purpose),
}

struct RawRun {
    child: Option<Child>,
    purpose: Purpose,
}

/// How to settle messages the pane holds but can't run.
#[derive(Clone)]
enum Settle {
    /// The raw CLI is open: refused, so S4 types them.
    Raw,
    /// The agent could not start: failed, with why.
    Failed(DriverError),
    /// The pane is exiting (or the session ended): refused with this reason.
    Refused(&'static str),
}

struct App {
    harness: String,
    spec: LaunchSpec,
    headless: bool,
    link: Arc<Link>,
    driver: DriverThread,
    screen: Option<Screen<Box<dyn Write + Send>>>,
    keys: Option<term::Keys>,
    tx: Sender<Msg>,
    shaper: Shaper,
    view: Transcript,
    input: InputBox,
    phase: Phase,
    session: Option<SessionInfo>,
    caps: Capabilities,
    turn: Option<Turn>,
    /// Turns whose end already arrived (a `start_turn` reply can come after
    /// its turn's end).
    ended_turns: VecDeque<String>,
    starting: bool,
    /// The message whose `start_turn` the driver thread dropped so an urgent
    /// call could run: it is accepted by the driver's `turn_started` event
    /// (same delivery id), or failed by its `error` event.
    abandoned_start: Option<(String, Origin)>,
    /// What the driver said about the start in flight before its reply came
    /// (its `turn_started`, or the `turn_ended` of a start that failed): the
    /// `StartAbandoned` reply settles from it at once.
    early_start: Option<EarlyStart>,
    /// A start failed with `no_response`: the cancel was sent, and after the
    /// cancel grace the turn is stopped (the vendor process ended, the same
    /// session resumed), so a silent agent can't block later messages and a
    /// late one can't work unseen. Nothing new starts meanwhile.
    stuck_start: bool,
    /// When the start in `abandoned_start` was dropped: the backstop fails
    /// it after the no-response time and the cancel grace.
    abandoned_at: Option<Instant>,
    log_limit: OwnLimit,
    audit_limit: OwnLimit,
    audit_windows: HashMap<(AuditKind, String), AuditWindow>,
    /// The agent's own sign-in command, from the last open.
    sign_in: Option<SignInCommand>,
    queue: VecDeque<Queued>,
    held: Vec<Numbered<Command>>,
    calls: HashMap<u64, Ctx>,
    asks: Vec<ApprovalAsked>,
    answered: HashSet<String>,
    esc_at: Option<Instant>,
    /// When the person's cancel was sent, while it runs.
    interrupt_at: Option<Instant>,
    /// A stopped turn is being ended and its session resumed.
    stopping: bool,
    menu: Option<Menu>,
    pending_raw: Option<Purpose>,
    raw: Option<RawRun>,
    /// The vendor's login command has (or is about to have) the PTY:
    /// messages are held, never refused with the raw reason (contract 3).
    signing_in: bool,
    shell: Option<shell::Shell>,
    /// The link is lost (detached): since when, and the local time it was
    /// lost ("14:03").
    detached: Option<(Instant, String)>,
    flash: Option<(String, Instant)>,
    restart_after_turn: bool,
    snapshot_asked: bool,
    tokens: Option<u64>,
    fold: bool,
    dirty: bool,
    last_second: u64,
    exit: Option<(i32, Option<String>)>,
    /// The link said a final word: `Some(true)` when the session was ended
    /// (acks still go), `Some(false)` when stale (nothing more goes).
    link_final: Option<bool>,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        harness: String,
        spec: LaunchSpec,
        headless: bool,
        link: Arc<Link>,
        driver: DriverThread,
        screen: Option<Screen<Box<dyn Write + Send>>>,
        keys: Option<term::Keys>,
        tx: Sender<Msg>,
    ) -> App {
        App {
            harness,
            spec,
            headless,
            link,
            driver,
            screen,
            keys,
            tx,
            shaper: Shaper,
            view: Transcript::default(),
            input: InputBox::default(),
            phase: Phase::Opening,
            session: None,
            caps: Capabilities::default(),
            turn: None,
            ended_turns: VecDeque::new(),
            starting: false,
            abandoned_start: None,
            early_start: None,
            stuck_start: false,
            abandoned_at: None,
            log_limit: OwnLimit { start: Instant::now(), sent: 0, dropped: 0 },
            audit_limit: OwnLimit { start: Instant::now(), sent: 0, dropped: 0 },
            audit_windows: HashMap::new(),
            sign_in: None,
            queue: VecDeque::new(),
            held: Vec::new(),
            calls: HashMap::new(),
            asks: Vec::new(),
            answered: HashSet::new(),
            esc_at: None,
            interrupt_at: None,
            stopping: false,
            menu: None,
            pending_raw: None,
            signing_in: false,
            raw: None,
            shell: None,
            detached: None,
            flash: None,
            restart_after_turn: false,
            snapshot_asked: false,
            tokens: None,
            fold: false,
            dirty: true,
            last_second: 0,
            exit: None,
            link_final: None,
        }
    }

    fn call(&mut self, call: Call, ctx: Ctx) {
        let id = self.driver.call(call);
        self.calls.insert(id, ctx);
    }

    /// Steps 6–7: open the driver with the launch's parameters (the claim
    /// is gone from the environment the child inherits), resuming
    /// `resume` or the launch's session.
    fn open(&mut self, resume: Option<String>) {
        self.open_with(resume, false);
    }

    fn open_with(&mut self, resume: Option<String>, after_stop: bool) {
        let first = self.session.is_none() && resume.is_none() && !after_stop;
        if !after_stop {
            self.phase = Phase::Opening;
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let mut params = self.spec.open_params(cwd);
        // Belt and braces: no claim name reaches the vendor CLI, whatever
        // the launch says.
        for name in k2_client::env_names::PANE_CLAIM {
            if !params.env_remove.iter().any(|n| n == name) {
                params.env_remove.push((*name).to_owned());
            }
            params.env_set.retain(|(k, _)| k != name);
        }
        // The launch's own resume (S5b): the session it names, or none
        // at all; a new vendor session in its place would lose the work.
        let launch_resume = first && self.spec.resume_vendor_session_id.is_some();
        // The launch's own resume id must be of its vendor's
        // shape (`vendor_session_id_ok`) before anything is spawned: a
        // resume launch whose id is of another shape starts nothing.
        if launch_resume && self.launch_resume_id().is_none() {
            self.launch_resume_failed(DriverError::new(
                ErrorKind::ResumeUnsupported,
                "the launch names a vendor session id that is not of this agent's shape; nothing was started",
            ));
            return;
        }
        let resume = resume.or_else(|| if first { self.spec.resume_vendor_session_id.clone() } else { None });
        self.call(
            Call::Open { harness: self.harness.clone(), params: Box::new(params), resume, new_if_resume_fails: !launch_resume },
            Ctx::Open { first, after_stop, launch_resume },
        );
        self.dirty = true;
    }

    fn main_loop(&mut self, rx: std::sync::mpsc::Receiver<Msg>) -> i32 {
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(m) => self.handle(m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.quit(EXIT_REFUSED, Some("lost its own threads".into())),
            }
            // Take a burst at once before drawing.
            let burst = Instant::now();
            while burst.elapsed() < Duration::from_millis(30) {
                match rx.try_recv() {
                    Ok(m) => self.handle(m),
                    Err(_) => break,
                }
            }
            if let Some(sig) = signals::take() {
                if !(sig == libc::SIGINT && self.raw.is_some()) {
                    self.quit(128 + sig, None);
                }
            }
            self.tick();
            if let Some((code, why)) = self.exit.take() {
                return self.finish(code, why);
            }
            if self.dirty {
                self.draw();
            }
        }
    }

    fn quit(&mut self, code: i32, why: Option<String>) {
        if self.exit.is_none() {
            self.exit = Some((code, why));
        }
    }

    fn handle(&mut self, m: Msg) {
        match m {
            Msg::Key(ev) => self.on_key(ev),
            Msg::Link(n) => self.on_link(n),
            Msg::Driver(Out::Event(e)) => self.on_driver_event(e),
            Msg::Driver(Out::Reply(id, r)) => self.on_reply(id, r),
            Msg::Driver(Out::SignIn(s)) => self.sign_in = s,
            Msg::Driver(Out::Log(level, line)) => {
                // No secrets and no content (the driver's rule). It goes to
                // the daemon's log, with or without a screen; headless, also
                // to stderr (with a screen that would scribble on the view).
                if self.headless {
                    eprintln!("{PANE_BINARY_NAME}: {}", ansi::clean(&line));
                }
                let level = match level {
                    k5_agent_acp::LogLevel::Warn => LogLevel::Warn,
                    _ => LogLevel::Info,
                };
                self.push_log(level, line);
            }
            Msg::Driver(Out::Audit(a)) => {
                let kind = match a.kind {
                    k5_agent_acp::AuditKind::AutoAnswer => AuditKind::AutoAnswer,
                    _ => AuditKind::RefusedRequest,
                };
                let audit = LinkAudit {
                    kind,
                    session_id: cut(&a.session_id, MAX_AUDIT_FIELD_BYTES),
                    method: cut(&a.method, MAX_AUDIT_FIELD_BYTES),
                    at_ms: a.at_ms,
                    count: 1,
                };
                self.push_audit(audit);
            }
            Msg::Shell(done) => self.shell_done(done),
        }
    }

    // ── events out ─────────────────────────────────────────────────────

    /// Send one event to the daemon (shaped to the link's limits).
    fn send(&mut self, e: Event) {
        for shaped in self.shaper.shape(e) {
            if self.link.push(shaped) == Pushed::Overflowed {
                self.overflowed();
            }
        }
    }

    /// The buffer overflowed and events were lost: re-read the session from
    /// the vendor, once. While detached the buffer overflows again and
    /// again: only note it; the one snapshot comes after the resync
    /// (Rehello).
    fn overflowed(&mut self) {
        if !self.snapshot_asked {
            self.snapshot_asked = true;
            if self.phase == Phase::Ready && self.detached.is_none() {
                self.call(Call::Snapshot, Ctx::Snapshot);
            }
        }
    }

    /// One of the pane's own items to the daemon. It never crowds out
    /// events: the buffer keeps it a small share ([`Pushed::Dropped`]); an
    /// overflow it causes is handled as an event's.
    fn push_own(&mut self, item: LinkItem) -> bool {
        match self.link.push_item(item) {
            Pushed::Kept => true,
            Pushed::Overflowed => {
                self.overflowed();
                true
            }
            Pushed::Dropped => false,
        }
    }

    /// A driver log line, at most [`OWN_PER_WINDOW`] a minute; the rest are
    /// counted, and the count goes out when the next minute opens.
    fn push_log(&mut self, level: LogLevel, line: String) {
        let now = Instant::now();
        if now.duration_since(self.log_limit.start) >= OWN_WINDOW {
            let dropped = std::mem::take(&mut self.log_limit.dropped);
            self.log_limit = OwnLimit { start: now, sent: 0, dropped: 0 };
            if dropped > 0 {
                self.log_limit.sent += 1;
                self.push_own(LinkItem::Log(LinkLog {
                    level: LogLevel::Warn,
                    line: format!("{dropped} driver log lines dropped in the pane (over {OWN_PER_WINDOW} a minute)"),
                }));
            }
        }
        if self.log_limit.sent >= OWN_PER_WINDOW {
            self.log_limit.dropped += 1;
            return;
        }
        self.log_limit.sent += 1;
        if !self.push_own(LinkItem::Log(LinkLog { level, line })) {
            self.log_limit.dropped += 1;
        }
    }

    /// An audit record. Repeats (same kind and method) within a minute fold
    /// into one record with a count, sent when the minute is up; at most
    /// [`OWN_PER_WINDOW`] records a minute leave the pane, and any dropped
    /// past that are counted in a log line.
    fn push_audit(&mut self, a: LinkAudit) {
        let now = Instant::now();
        self.flush_audits(now);
        let key = (a.kind, a.method.clone());
        if let Some(w) = self.audit_windows.get_mut(&key) {
            w.repeats += 1;
            w.last = a;
            return;
        }
        self.audit_windows.insert(key, AuditWindow { start: now, repeats: 0, last: a.clone() });
        self.send_audit(a, now);
    }

    fn send_audit(&mut self, a: LinkAudit, now: Instant) {
        if now.duration_since(self.audit_limit.start) >= OWN_WINDOW {
            let dropped = std::mem::take(&mut self.audit_limit.dropped);
            self.audit_limit = OwnLimit { start: now, sent: 0, dropped: 0 };
            if dropped > 0 {
                self.push_log(LogLevel::Warn, format!("{dropped} audit records dropped in the pane (over {OWN_PER_WINDOW} a minute)"));
            }
        }
        if self.audit_limit.sent >= OWN_PER_WINDOW {
            self.audit_limit.dropped += u64::from(a.count);
            return;
        }
        self.audit_limit.sent += 1;
        if !self.push_own(LinkItem::Audit(a.clone())) {
            self.audit_limit.dropped += u64::from(a.count);
        }
    }

    /// Fold windows whose minute is up: their repeats go out as one record.
    fn flush_audits(&mut self, now: Instant) {
        let done: Vec<(AuditKind, String)> =
            self.audit_windows.iter().filter(|(_, w)| now.duration_since(w.start) >= OWN_WINDOW).map(|(k, _)| k.clone()).collect();
        for k in done {
            if let Some(w) = self.audit_windows.remove(&k) {
                if w.repeats > 0 {
                    let mut a = w.last;
                    a.count = w.repeats;
                    self.send_audit(a, now);
                }
            }
        }
    }

    fn on_driver_event(&mut self, e: Event) {
        match &e {
            Event::ApprovalAsked(a) => {
                if self.answered.contains(&a.request_id) {
                    // Re-announced after it was answered: not open.
                } else if let Some(slot) = self.asks.iter_mut().find(|x| x.request_id == a.request_id) {
                    *slot = a.clone();
                } else {
                    self.asks.push(a.clone());
                }
            }
            Event::ApprovalClosed(c) => self.asks.retain(|x| x.request_id != c.request_id),
            Event::TurnStarted(t) => {
                let known_ended = self.ended_turns.contains(&t.turn_id);
                if !known_ended && self.turn.as_ref().map(|x| &x.id) != Some(&t.turn_id) {
                    self.turn = Some(Turn { id: t.turn_id.clone(), started: Instant::now(), steering: 0 });
                }
                let ours = self.abandoned_start.as_ref().is_some_and(|(_, from)| from.as_ref().map(|f| &f.1) == t.delivery_id.as_ref());
                if ours {
                    if let Some((text, from)) = self.abandoned_start.take() {
                        self.starting = false;
                        self.accepted(text, from, t.turn_id.clone());
                    }
                } else if self.start_in_flight(t.delivery_id.as_deref()) {
                    // Before the start's reply: the reply settles from this.
                    self.early_start = Some(EarlyStart::Started(t.turn_id.clone()));
                }
            }
            Event::Session(s) => {
                self.caps = s.capabilities;
                self.session = Some(s.clone());
            }
            _ => {}
        }
        if let Event::TurnEnded(t) = &e {
            if self.ended_turns.contains(&t.turn_id) {
                // Already ended (the pane ended a stopped turn itself): the
                // driver's own end is not a second one.
                return;
            }
            // A turn that never started: the driver's word that the start in
            // flight failed after its caller left. It settles the message;
            // it is not a turn.
            let never_started = self.turn.as_ref().map(|x| &x.id) != Some(&t.turn_id);
            if never_started {
                let failure = StartFailure::from_turn_ended(t);
                let ours = self.abandoned_start.as_ref().is_some_and(|(_, from)| from.as_ref().map(|f| &f.1) == t.delivery_id.as_ref());
                if ours {
                    if let Some((_, from)) = self.abandoned_start.take() {
                        self.start_failed(from, failure);
                    }
                    return;
                }
                if self.start_in_flight(t.delivery_id.as_deref()) {
                    self.early_start = Some(EarlyStart::Failed(failure));
                    return;
                }
            }
        }
        self.view.on_event(&e);
        let ended = match &e {
            Event::TurnEnded(t) => {
                if let Some(u) = t.usage {
                    self.tokens = Some(u.input_tokens + u.output_tokens + u.cache_read_tokens + u.cache_write_tokens);
                }
                self.asks.retain(|a| a.turn_id.as_deref() != Some(t.turn_id.as_str()));
                self.note_ended(&t.turn_id);
                true
            }
            _ => false,
        };
        self.send(e);
        if ended {
            self.turn = None;
            self.interrupt_at = None;
            self.esc_at = None;
            self.after_turn();
        }
        self.dirty = true;
    }

    fn note_ended(&mut self, turn_id: &str) {
        self.ended_turns.push_back(turn_id.to_owned());
        while self.ended_turns.len() > 64 {
            self.ended_turns.pop_front();
        }
    }

    /// A turn ended: exit if asked to, open the raw CLI if waiting to, or
    /// start the next queued message.
    fn after_turn(&mut self) {
        if self.restart_after_turn {
            // Every held and queued message is refused on the way out
            // (`finish`), so S4 can send it to the next pane.
            self.quit(0, Some("the daemon asked for a newer pane; it starts on the next wake".into()));
            return;
        }
        if let Some(p) = self.pending_raw.take() {
            self.begin_raw(p);
            return;
        }
        self.next_queued();
    }

    fn next_queued(&mut self) {
        if self.turn.is_none() && !self.starting && !self.stuck_start && self.phase == Phase::Ready {
            if let Some(q) = self.queue.pop_front() {
                self.start(q.text, q.from);
            }
        }
    }

    // ── turns in ──────────────────────────────────────────────────────

    /// A person's turn in scrollback, one blank line before it.
    fn echo(&mut self, text: &str) {
        let lines = ansi::clean(text)
            .split('\n')
            .enumerate()
            .map(|(i, l)| gutter(if i == 0 { "› " } else { INDENT }, Style::default(), l.to_owned(), Style::default()))
            .collect();
        self.view.person(lines);
        self.dirty = true;
    }

    /// A message for the agent: a new turn when idle; while a turn runs, a
    /// steer where the agent can steer, else held for the turn's end.
    fn submit(&mut self, text: String, from: Origin) {
        if self.phase == Phase::Error {
            self.queue.push_back(Queued { text, from });
            let resume = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
            self.open(resume);
            return;
        }
        if self.phase != Phase::Ready || self.turn.is_some() || self.starting || self.stuck_start {
            if self.phase == Phase::Ready && self.turn.is_some() && self.caps.steer {
                let turn_id = self.turn.as_mut().map(|t| {
                    t.steering += 1;
                    t.id.clone()
                });
                let turn_id = turn_id.unwrap_or_default();
                self.call(Call::Steer(text.clone()), Ctx::Steer { text, from, turn_id });
            } else {
                if let Some((seq, d)) = &from {
                    if self.turn.is_some() || self.starting || self.stuck_start || self.phase == Phase::Stopped {
                        self.link.ack(*seq, Some(d.clone()), AckResult::WaitingInTurn);
                    }
                }
                self.queue.push_back(Queued { text, from });
            }
            self.dirty = true;
            return;
        }
        self.start(text, from);
    }

    fn start(&mut self, text: String, from: Origin) {
        self.starting = true;
        let delivery_id = from.as_ref().map(|f| f.1.clone());
        self.call(Call::StartTurn { text: text.clone(), delivery_id }, Ctx::StartTurn { text, from });
    }

    fn on_reply(&mut self, id: u64, r: Reply) {
        let Some(ctx) = self.calls.remove(&id) else { return };
        self.dirty = true;
        match (ctx, r) {
            (Ctx::Open { first, after_stop, launch_resume }, Reply::Opened(res)) => match res {
                Ok((info, resumed)) => {
                    self.phase = Phase::Ready;
                    self.caps = info.capabilities;
                    let had = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
                    self.session = Some(info);
                    if after_stop {
                        self.stopping = false;
                        self.stuck_start = false;
                        self.interrupt_at = None;
                        match resumed {
                            Some(Ok(_)) => self.note("Stopped. Same session, ready for your next message.".into()),
                            _ => self.warn(match had {
                                Some(_) => "Stopped. This agent can't pick up the old session, so a new one started.",
                                None => "Stopped. A new session started.",
                            }),
                        }
                    } else if let Some(Err(e)) = resumed {
                        self.note(format!("could not resume the session ({}); a new session was opened", e.message));
                    }
                    if self.snapshot_asked {
                        self.call(Call::Snapshot, Ctx::Snapshot);
                    }
                    for c in std::mem::take(&mut self.held) {
                        self.on_command(c);
                    }
                    self.next_queued();
                }
                Err(e) if launch_resume && matches!(e.kind, ErrorKind::ResumeUnsupported | ErrorKind::ResumeFailed) => {
                    self.launch_resume_failed(e)
                }
                Err(e) => self.open_failed(first, e),
            },
            (Ctx::StartTurn { text, from }, Reply::TurnStarted(res)) => {
                self.starting = false;
                self.early_start = None;
                match res {
                    Ok(turn_id) => self.accepted(text, from, turn_id),
                    Err(e) => self.start_failed(from, StartFailure { kind: Some(e.kind), reason: e.message }),
                }
            }
            (Ctx::StartTurn { text, from }, Reply::StartAbandoned) => match self.early_start.take() {
                // The driver's word came before this reply.
                Some(EarlyStart::Started(turn_id)) => {
                    self.starting = false;
                    self.accepted(text, from, turn_id);
                }
                Some(EarlyStart::Failed(f)) => self.start_failed(from, f),
                // Still starting: the driver's turn_started (or the turn_ended
                // of a failed start) settles it, or the backstop in tick.
                None => {
                    self.abandoned_start = Some((text, from));
                    self.abandoned_at = Some(Instant::now());
                }
            },
            (Ctx::Steer { text, from, turn_id }, Reply::Done(res)) => match res {
                Ok(()) => {
                    if let Some((seq, d)) = &from {
                        self.link.ack(*seq, Some(d.clone()), AckResult::Accepted { turn_id: Some(turn_id) });
                    }
                }
                Err(e) if e.kind == ErrorKind::SteerUnsupported => {
                    if let Some(t) = self.turn.as_mut().filter(|t| t.id == turn_id) {
                        t.steering = t.steering.saturating_sub(1);
                    }
                    if let Some((seq, d)) = &from {
                        self.link.ack(*seq, Some(d.clone()), AckResult::WaitingInTurn);
                    }
                    self.queue.push_back(Queued { text, from });
                    if self.turn.is_none() {
                        self.next_queued();
                    }
                }
                Err(e) => {
                    if let Some((seq, d)) = &from {
                        self.link.ack(*seq, Some(d.clone()), failed(&e));
                    }
                    self.error_line(&format!("the message did not reach the turn: {}", e.message));
                }
            },
            (Ctx::Interrupt { from }, Reply::Done(res)) => match from {
                Some(seq) => self.link.ack(seq, None, match &res {
                    Ok(()) => AckResult::Accepted { turn_id: None },
                    Err(e) => failed(e),
                }),
                None => {
                    if res.is_err() && self.turn.is_some() {
                        // The cancel did not take: stop the turn.
                        self.stop_turn();
                    }
                }
            },
            (Ctx::Respond { from }, Reply::Done(res)) => {
                if let Some(seq) = from {
                    self.link.ack(seq, None, match &res {
                        Ok(()) => AckResult::Accepted { turn_id: None },
                        Err(e) => failed(e),
                    });
                }
                if let Err(e) = res {
                    self.error_line(&format!("the answer did not reach the agent: {}", e.message));
                }
            }
            (Ctx::SetModel { from }, Reply::Done(res)) => {
                self.link.ack(from, None, match &res {
                    Ok(()) => AckResult::Accepted { turn_id: None },
                    Err(e) => failed(e),
                });
            }
            (Ctx::Snapshot, Reply::Snapshot(res)) => {
                self.snapshot_asked = false;
                match res {
                    Ok(events) => {
                        // Re-sent to the daemon only: the screen already has them.
                        for e in events {
                            self.send(e);
                        }
                    }
                    Err(e) => self.error_line(&format!("could not re-read the session for {PRODUCT_NAME}: {}", e.message)),
                }
                // And each open request, under its own id.
                for a in self.asks.clone() {
                    self.send(Event::ApprovalAsked(a));
                }
            }
            (Ctx::Close { then }, Reply::Done(_)) => match then {
                AfterClose::Raw(p) => self.enter_raw(p),
                AfterClose::Resume => {
                    if let Some((_, from)) = self.abandoned_start.take() {
                        self.starting = false;
                        let e = DriverError::new(ErrorKind::ProcessExited, "stopped before the agent took the message");
                        if let Some((seq, d)) = &from {
                            self.link.ack(*seq, Some(d.clone()), failed(&e));
                        }
                    }
                    if let Some(t) = self.turn.take() {
                        // The vendor said nothing (its process was ended), so
                        // the pane reports the turn's end itself.
                        let ended = Event::TurnEnded(TurnEnded {
                            turn_id: t.id.clone(),
                            delivery_id: None,
                            outcome: TurnOutcome::Interrupted,
                            outcome_source: OutcomeSource::Protocol,
                            stop_reason: Some("stopped in the pane".into()),
                            usage: None,
                        });
                        self.view.on_event(&ended);
                        self.note_ended(&t.id);
                        self.asks.retain(|a| a.turn_id.as_deref() != Some(t.id.as_str()));
                        self.send(ended);
                    }
                    let resume = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
                    self.open_with(resume, true);
                }
            },
            _ => {}
        }
    }

    /// The agent took the message as turn `turn_id`: its ack, the turn, and
    /// the person's message for the daemon's record.
    fn accepted(&mut self, text: String, from: Origin, turn_id: String) {
        if let Some((seq, d)) = &from {
            self.link.ack(*seq, Some(d.clone()), AckResult::Accepted { turn_id: Some(turn_id.clone()) });
        }
        // The turn may already have ended (its end can arrive before this
        // reply): never make a turn that is over.
        if self.turn.is_none() && !self.ended_turns.contains(&turn_id) {
            self.turn = Some(Turn { id: turn_id.clone(), started: Instant::now(), steering: 0 });
        }
        self.send(Event::Item(TurnItem {
            turn_id: turn_id.clone(),
            item: Item {
                id: format!("{turn_id}:prompt"),
                status: ItemStatus::Completed,
                body: ItemBody::UserMessage(TextBody { text, streamed: false, size: None }),
            },
        }));
        if self.turn.is_none() {
            self.after_turn();
        }
    }

    /// Whether a start is in flight for this delivery (its reply not yet
    /// come): the newest `start_turn` call, matched by delivery id.
    fn start_in_flight(&self, delivery_id: Option<&str>) -> bool {
        self.starting
            && self.abandoned_start.is_none()
            && self.calls.values().any(|c| matches!(c, Ctx::StartTurn { from, .. } if from.as_ref().map(|f| f.1.as_str()) == delivery_id))
    }

    /// A start failed before the agent took the message: its ack, a line,
    /// and, for `no_response`, the turn is stopped after the cancel grace.
    fn start_failed(&mut self, from: Origin, f: StartFailure) {
        self.starting = false;
        let e = DriverError::new(f.kind.unwrap_or(ErrorKind::VendorError), f.reason.clone());
        if let Some((seq, d)) = &from {
            self.link.ack(*seq, Some(d.clone()), AckResult::Failed { reason: f.reason.clone(), error_kind: f.kind });
        }
        self.error_line(&format!("the agent did not take the message: {}", e.message));
        if f.kind == Some(ErrorKind::NoResponse) && !self.stopping {
            // The driver sent the cancel; the grace runs from now.
            self.stuck_start = true;
            self.interrupt_at = Some(Instant::now());
        } else {
            // A cancel the person sent for this start is settled with it.
            self.interrupt_at = None;
            self.esc_at = None;
            self.next_queued();
        }
    }

    /// The command line the sign-in key runs: the agent's own terminal
    /// method when it offered one, else the profile's login command.
    fn sign_in_words(&self) -> Option<String> {
        let argv = self.sign_in.as_ref().map(|s| s.argv.clone()).or_else(|| self.spec.login_argv.clone())?;
        Some(argv.iter().map(|a| ansi::clean(a)).collect::<Vec<_>>().join(" "))
    }

    /// The agent did not start. Every message held meanwhile is acked: at
    /// start-up the raw CLI takes over (refused, so S4 types them); headless
    /// or later, they failed. Then the fallback, the exit or the error.
    /// The launch asked to resume a vendor session and the agent can't
    /// (S5b): it fails loudly with the agent's reason, and nothing is
    /// started in its place (no new vendor session, no raw fallback). The
    /// held messages fail with that reason; the person can still open the
    /// agent's own app with ^O.
    fn launch_resume_failed(&mut self, e: DriverError) {
        self.stopping = false;
        self.send(Event::Error(ErrorReport { error_kind: e.kind, message: e.message.clone() }));
        self.launch_resume_ended(e);
    }

    /// [`Self::launch_resume_failed`] once its error has gone to the daemon.
    fn launch_resume_ended(&mut self, e: DriverError) {
        self.settle_held(Settle::Failed(e.clone()));
        let words = format!("the agent's session could not be resumed ({}): {}. No new session was started.", e.kind, e.message);
        if self.headless {
            self.quit(EXIT_REFUSED, Some(words));
            return;
        }
        self.phase = Phase::Error;
        self.error_line(&words);
    }

    /// Can the vendor's own app open the launch's resumed session by id?
    fn raw_can_resume(&self) -> bool {
        raw::argv_for(&self.spec, Purpose::Fallback, self.launch_resume_id().as_deref(), self.sign_in.as_ref())
            .is_some_and(|(_, new_session, _)| !new_session)
    }

    /// The vendor session id the launch resumes, when it is one the raw CLI
    /// may be given (`vendor_session_id_ok`: a flag or shell characters never reach its line).
    fn launch_resume_id(&self) -> Option<String> {
        self.spec.resume_vendor_session_id.clone().filter(|id| k5_agent_link::vendor_session_id_ok(&self.spec.harness, id))
    }

    fn open_failed(&mut self, first: bool, e: DriverError) {
        self.stopping = false;
        self.send(Event::Error(ErrorReport { error_kind: e.kind, message: e.message.clone() }));
        if e.kind == ErrorKind::SignInRequired {
            // Not a protocol failure: no fallback. The person signs in with
            // the sign-in key, here, and the pane opens the agent again.
            self.settle_held(Settle::Failed(e.clone()));
            let hint = match self.sign_in_words() {
                Some(cmd) => format!("Not signed in. Sign in here with the sign-in key (^O, then 2): it runs `{cmd}`."),
                None => "Not signed in, and this provider has no sign-in command: sign in with its own app (^O, then 1).".to_owned(),
            };
            if self.headless {
                self.quit(EXIT_REFUSED, Some(format!("{} {hint}", e.message)));
                return;
            }
            self.phase = Phase::Error;
            self.warn(&hint);
            return;
        }
        // A launch that resumes a session its own app can't open
        // by id has no fallback: its held messages fail with that reason,
        // which the sender can act on, and nothing starts in its place.
        if first && !self.headless && self.spec.resume_vendor_session_id.is_some() && !self.raw_can_resume() {
            let e = DriverError::new(
                ErrorKind::ResumeUnsupported,
                format!("the agent's protocol did not start ({}), and its own app can't open the old session by id", e.message),
            );
            // The daemon was told the protocol's own error above;
            // a second error saying `resume_unsupported` would distrust a
            // pin that is fine (the protocol, not the session, failed).
            self.launch_resume_ended(e);
            return;
        }
        let fallback = first && !self.headless;
        self.settle_held(if fallback { Settle::Raw } else { Settle::Failed(e.clone()) });
        if !first {
            self.phase = Phase::Error;
            self.error_line(&format!("the agent did not start: {}", e.message));
            return;
        }
        if self.headless {
            self.quit(EXIT_REFUSED, Some(format!("the agent did not start ({}): {}", e.kind, e.message)));
            return;
        }
        self.note(format!("the agent's protocol did not start ({}); opening its own app here", e.message));
        self.send(Event::RawOpen(RawOpen { error_kind: Some(e.kind), message: Some(e.message), purpose: Some(RawPurpose::RawCli) }));
        self.enter_raw(Purpose::Fallback);
    }

    /// Ack every message the pane holds (commands held while starting,
    /// messages queued for a turn's end, a start or steer still in flight)
    /// the way `how` says, and forget them. The person's own queued lines
    /// go back to the input box.
    fn settle_held(&mut self, how: Settle) {
        let deliver_result = |how: &Settle| match how {
            Settle::Raw => AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: None },
            Settle::Failed(e) => failed(e),
            Settle::Refused(r) => AckResult::Refused { reason: (*r).into(), error_kind: None },
        };
        let other_result = |how: &Settle| match how {
            Settle::Raw => AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: Some(ErrorKind::Unsupported) },
            Settle::Failed(e) => failed(e),
            Settle::Refused(r) => AckResult::Refused { reason: (*r).into(), error_kind: None },
        };
        for c in std::mem::take(&mut self.held) {
            match c.body {
                Command::Deliver { delivery_id, .. } => self.link.ack(c.seq, Some(delivery_id), deliver_result(&how)),
                Command::Stop => {
                    self.link.ack(c.seq, None, AckResult::Accepted { turn_id: None });
                    self.quit(0, None);
                }
                _ => self.link.ack(c.seq, None, other_result(&how)),
            }
        }
        for q in std::mem::take(&mut self.queue) {
            match q.from {
                Some((seq, d)) => self.link.ack(seq, Some(d), deliver_result(&how)),
                None => {
                    if self.input.is_empty() {
                        self.input.insert(&q.text);
                    }
                }
            }
        }
        if let Some((_, Some((seq, d)))) = self.abandoned_start.take() {
            self.starting = false;
            self.link.ack(seq, Some(d), deliver_result(&how));
        }
        if matches!(how, Settle::Refused(_)) {
            // Exiting: a start or steer still in flight won't be answered.
            let in_flight: Vec<(u64, String)> = self
                .calls
                .values()
                .filter_map(|c| match c {
                    Ctx::StartTurn { from: Some(f), .. } | Ctx::Steer { from: Some(f), .. } => Some(f.clone()),
                    _ => None,
                })
                .collect();
            for (seq, d) in in_flight {
                self.link.ack(seq, Some(d), deliver_result(&how));
            }
        }
    }

    // ── commands ─────────────────────────────────────────────────────

    fn on_link(&mut self, n: Note) {
        match n {
            Note::Command(Err(Unreadable { seq, reason })) => {
                self.link.ack(seq, None, AckResult::unsupported(format!("the pane could not read this command ({reason})")))
            }
            Note::Command(Ok(c)) => self.on_command(c),
            Note::Detached => {
                // The agent keeps running here; a warning line says so.
                if self.detached.is_none() {
                    self.detached = Some((Instant::now(), local_hh_mm()));
                }
                self.dirty = true;
            }
            Note::Rehello { restart_requested } => {
                if self.detached.take().is_some() {
                    self.note(format!("Link to {PRODUCT_NAME} back."));
                }
                // The one snapshot after a resync (overflows while detached
                // only noted that one is needed).
                if self.phase == Phase::Ready {
                    self.call(Call::Snapshot, Ctx::Snapshot);
                } else {
                    self.snapshot_asked = true;
                }
                if restart_requested {
                    // Never an exec in place: that would say hello with a new
                    // secret and fail the session.
                    if self.turn.is_some() || self.starting {
                        self.restart_after_turn = true;
                    } else {
                        self.quit(0, Some("the daemon asked for a newer pane; it starts on the next wake".into()));
                    }
                }
                self.dirty = true;
            }
            Note::Final(Final::Ended(_)) => {
                // The one refusal that ends the agent: the session was ended
                // on purpose. Held messages are refused on the way out.
                self.link_final = Some(true);
                self.quit(0, Some(Final::Ended(String::new()).words()));
            }
            Note::Final(f @ Final::Stale) => {
                self.link_final = Some(false);
                self.quit(EXIT_STALE, Some(f.words()));
            }
        }
    }

    fn on_command(&mut self, c: Numbered<Command>) {
        let seq = c.seq;
        if let Command::Withdraw { delivery_id } = &c.body {
            return self.withdraw(seq, delivery_id.clone());
        }
        if self.signing_in {
            return self.sign_in_command(c);
        }
        if self.raw.is_some() || self.phase == Phase::Raw {
            return self.raw_command(c);
        }
        if self.phase == Phase::Opening {
            if matches!(c.body, Command::Stop) {
                self.link.ack(seq, None, AckResult::Accepted { turn_id: None });
                self.quit(0, None);
            } else {
                self.held.push(c);
            }
            return;
        }
        match c.body {
            Command::Deliver { delivery_id, text, source: _ } => {
                self.echo(&text);
                self.submit(text, Some((seq, delivery_id)));
            }
            Command::Answer { request_id, option_id, text, answered_by } => {
                if self.answered.contains(&request_id) {
                    self.link.ack(seq, None, AckResult::Refused { reason: "already answered".into(), error_kind: None });
                    return;
                }
                let label = self.label_of(&request_id, option_id.as_deref(), text.as_deref());
                self.close_request(&request_id, &label, answered_by.as_deref());
                self.call(Call::Respond { request_id, option_id, text }, Ctx::Respond { from: Some(seq) });
            }
            Command::Interrupt => {
                if self.turn.is_some() || self.starting {
                    self.call(Call::Interrupt, Ctx::Interrupt { from: Some(seq) });
                } else {
                    self.link.ack(seq, None, AckResult::Refused { reason: "no turn is running".into(), error_kind: None });
                }
            }
            Command::SetModel { model } => self.call(Call::SetModel(model), Ctx::SetModel { from: seq }),
            Command::Stop => {
                self.link.ack(seq, None, AckResult::Accepted { turn_id: None });
                self.quit(0, None);
            }
            // Taken before the phase checks, above.
            Command::Withdraw { delivery_id } => self.withdraw(seq, delivery_id),
        }
    }

    /// While signing in (contract 3): a message is held, unacked, and taken
    /// once the agent is open again; nothing is ever typed into the login
    /// command. Anything else is refused with the sign-in reason, which the
    /// daemon never types; a stop still stops.
    fn sign_in_command(&mut self, c: Numbered<Command>) {
        let seq = c.seq;
        match c.body {
            Command::Deliver { .. } => self.held.push(c),
            Command::Stop => {
                self.link.ack(seq, None, AckResult::Accepted { turn_id: None });
                self.quit(0, None);
            }
            Command::Answer { .. } | Command::Interrupt | Command::SetModel { .. } => self.link.ack(
                seq,
                None,
                AckResult::Refused { reason: SIGN_IN_REASON.into(), error_kind: Some(ErrorKind::Unsupported) },
            ),
            Command::Withdraw { delivery_id } => self.withdraw(seq, delivery_id),
        }
    }

    /// Contract 3: the daemon withdrew a held message (its 7-day ceiling).
    /// It is dropped, never started, and acked refused; the withdraw is
    /// acked accepted, or refused when nothing with that id is held.
    fn withdraw(&mut self, seq: u64, delivery_id: String) {
        let mut found = false;
        if let Some(i) = self.queue.iter().position(|q| q.from.as_ref().is_some_and(|f| f.1 == delivery_id)) {
            if let Some(Queued { from: Some((s, d)), .. }) = self.queue.remove(i) {
                self.link.ack(s, Some(d), AckResult::Refused { reason: k5_agent_link::WITHDRAWN_REASON.into(), error_kind: None });
                found = true;
            }
        }
        if let Some(i) = self.held.iter().position(|c| matches!(&c.body, Command::Deliver { delivery_id: d, .. } if *d == delivery_id)) {
            let c = self.held.remove(i);
            self.link.ack(c.seq, Some(delivery_id.clone()), AckResult::Refused { reason: k5_agent_link::WITHDRAWN_REASON.into(), error_kind: None });
            found = true;
        }
        let result = if found {
            AckResult::Accepted { turn_id: None }
        } else {
            AckResult::Refused { reason: "no held message with that id".into(), error_kind: None }
        };
        self.link.ack(seq, None, result);
    }

    /// In raw mode every command is acked, truthfully, so none is stuck.
    fn raw_command(&mut self, c: Numbered<Command>) {
        let seq = c.seq;
        match c.body {
            Command::Deliver { delivery_id, .. } => self.link.ack(
                seq,
                Some(delivery_id),
                AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: None },
            ),
            Command::Stop => {
                self.link.ack(seq, None, AckResult::Accepted { turn_id: None });
                self.quit(0, None);
            }
            Command::Answer { .. } | Command::Interrupt | Command::SetModel { .. } => self.link.ack(
                seq,
                None,
                AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: Some(ErrorKind::Unsupported) },
            ),
            Command::Withdraw { delivery_id } => self.withdraw(seq, delivery_id),
        }
    }

    fn label_of(&self, request_id: &str, option_id: Option<&str>, text: Option<&str>) -> String {
        let ask = self.asks.iter().find(|a| a.request_id == request_id);
        option_id
            .and_then(|o| ask.and_then(|a| a.options.iter().find(|x| x.id == o)).map(|x| x.label.clone()).or(Some(o.to_owned())))
            .or_else(|| text.map(str::to_owned))
            .unwrap_or_default()
    }

    /// An answer arrived from the Thread: the band closes and one line goes
    /// into scrollback. The pane sends no `approval_closed` of its own:
    /// decisions are answered in the Thread only.
    fn close_request(&mut self, request_id: &str, label: &str, who: Option<&str>) {
        self.answered.insert(request_id.to_owned());
        self.asks.retain(|a| a.request_id != request_id);
        self.view.print(band::answered_line(label, who));
        self.dirty = true;
    }

    // ── keys ─────────────────────────────────────────────────────────

    fn on_key(&mut self, ev: TermEvent) {
        if self.raw.is_some() {
            return;
        }
        self.dirty = true;
        match ev {
            TermEvent::Resize(c, r) => {
                if let Some(s) = self.screen.as_mut() {
                    s.set_size(c, r);
                }
            }
            TermEvent::Paste(s) => self.input.insert(&s.replace("\r\n", "\n").replace('\r', "\n")),
            TermEvent::Key(k) if k.kind != KeyEventKind::Release => self.on_keypress(k),
            _ => {}
        }
    }

    fn on_keypress(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(menu) = self.menu {
            self.on_menu_key(menu, k);
            return;
        }
        match k.code {
            KeyCode::Char('o') if ctrl => self.menu = Some(Menu::Main),
            KeyCode::Char('f') if ctrl => self.fold = !self.fold,
            KeyCode::Char('u') if ctrl => self.input.kill_to_start(),
            KeyCode::Char('c') if ctrl => {
                if !self.input.is_empty() {
                    let _ = self.input.take();
                } else if self.turn.is_some() || self.starting {
                    self.interrupt_typed(Halt::Interrupt);
                }
            }
            // ^D never closes the agent (exiting the pane would end it): a
            // short note in the status line, nothing in scrollback.
            KeyCode::Char('d') if ctrl => self.flash("^D doesn't close the agent"),
            KeyCode::Esc => {
                if let Some(s) = &self.shell {
                    // A running `!cmd` is ended first.
                    s.stop();
                } else if self.turn.is_some() || self.starting {
                    let second = self.interrupt_at.is_some() || self.esc_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                    if second {
                        self.interrupt_typed(Halt::Stop);
                    } else {
                        self.esc_at = Some(Instant::now());
                        self.interrupt_typed(Halt::Interrupt);
                    }
                }
            }
            KeyCode::Enter if k.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) => self.input.insert("\n"),
            KeyCode::Enter => self.enter(),
            KeyCode::Char(c) if !ctrl => {
                let mut b = [0u8; 4];
                self.input.insert(c.encode_utf8(&mut b));
            }
            KeyCode::Backspace => self.input.backspace(),
            KeyCode::Delete => self.input.delete(),
            KeyCode::Left => self.input.left(),
            KeyCode::Right => self.input.right(),
            KeyCode::Home => self.input.home(),
            KeyCode::End => self.input.end(),
            _ => {}
        }
    }

    fn flash(&mut self, text: &str) {
        self.flash = Some((text.to_owned(), Instant::now()));
        self.dirty = true;
    }

    fn on_menu_key(&mut self, menu: Menu, k: KeyEvent) {
        self.menu = None;
        match (menu, k.code) {
            (Menu::Main, KeyCode::Char('1') | KeyCode::Char('r')) => self.request_raw(Purpose::Raw),
            (Menu::Main, KeyCode::Char('2') | KeyCode::Char('s')) => self.request_raw(Purpose::SignIn),
            (Menu::ConfirmRaw(p), KeyCode::Char('y')) => {
                self.pending_raw = Some(p);
                self.interrupt_typed(Halt::Interrupt);
            }
            (Menu::ConfirmRaw(p), KeyCode::Char('n') | KeyCode::Enter) => {
                self.pending_raw = Some(p);
                self.note("the raw CLI opens when this turn ends".into());
            }
            _ => {}
        }
    }

    fn enter(&mut self) {
        let text = self.input.take();
        self.submit_typed(text);
    }

    /// **The one place a line the person typed goes.** Today a message or a
    /// `/command` goes straight to the driver. The owner's likely next step
    /// routes both through the daemon (which stamps a message with who sent
    /// it, announces a `/command`, records it, and sends it back as a
    /// `deliver`); that change belongs here and nowhere else. `!cmd` stays
    /// local.
    fn submit_typed(&mut self, line: String) {
        match typed(&line) {
            Typed::Nothing => {}
            Typed::Local(cmd) => self.local_shell(cmd),
            Typed::Slash | Typed::Message => {
                self.echo(&line);
                self.submit(line, None);
            }
        }
    }

    /// `!cmd`: one shell command, run here, its output shown here only.
    /// It is not an event: it never goes to the daemon or the trace.
    fn local_shell(&mut self, command: String) {
        if self.shell.is_some() {
            self.flash("a ! command is still running (Esc ends it)");
            return;
        }
        let tx = self.tx.clone();
        self.shell = Some(shell::run(command, shell::MAX_RUN, shell::KEEP_LINES, move |d| {
            let _ = tx.send(Msg::Shell(d));
        }));
    }

    fn shell_done(&mut self, d: shell::Done) {
        self.shell = None;
        self.view.print(gutter("! ", dim(), ansi::clean(&d.command), Style::default()));
        if d.cut > 0 {
            self.view.print(gutter(INDENT, dim(), format!("… {} earlier lines cut", d.cut), dim()));
        }
        for l in &d.lines {
            self.view.print(gutter(INDENT, Style::default(), ansi::clean(l), Style::default()));
        }
        match (d.ended, d.code) {
            (Some(why), _) => self.view.print(gutter(INDENT, red(), why.to_owned(), red())),
            (None, Some(c)) if c != 0 => self.view.print(gutter(INDENT, red(), format!("exit {c}"), red())),
            _ => {}
        }
        self.dirty = true;
    }

    /// **The one place the person's Esc, ^C or stop reaches the agent**, so
    /// the daemon can later be told who stopped it. `Interrupt` sends the
    /// protocol's cancel; `Stop` (the second Esc, or a cancel not honoured
    /// within a second) ends the vendor process and resumes the **same**
    /// vendor session: it stops the turn, never the session.
    fn interrupt_typed(&mut self, how: Halt) {
        match how {
            Halt::Interrupt => {
                if (self.turn.is_some() || self.starting) && self.interrupt_at.is_none() && !self.stopping {
                    self.interrupt_at = Some(Instant::now());
                    self.call(Call::Interrupt, Ctx::Interrupt { from: None });
                }
            }
            Halt::Stop => self.stop_turn(),
        }
    }

    /// End the vendor process and resume the same session. The status line
    /// shows Stopped until the session is back, then Idle.
    fn stop_turn(&mut self) {
        if self.stopping || (self.turn.is_none() && !self.starting && !self.stuck_start) {
            return;
        }
        self.stopping = true;
        self.interrupt_at = None;
        self.esc_at = None;
        self.phase = Phase::Stopped;
        self.call(Call::Close, Ctx::Close { then: AfterClose::Resume });
        self.dirty = true;
    }

    // ── the raw CLI ──────────────────────────────────────────────────

    fn request_raw(&mut self, p: Purpose) {
        if self.turn.is_some() || self.starting {
            self.menu = Some(Menu::ConfirmRaw(p));
        } else {
            self.begin_raw(p);
        }
    }

    /// Steps 2–3 of §5.5: settle what waits, tell the daemon, end the
    /// protocol child.
    fn begin_raw(&mut self, p: Purpose) {
        if p == Purpose::SignIn {
            // Sign-in: what waits stays held (a message queued for the
            // turn's end included) and goes to the agent once it is open
            // again. Nothing is refused, so nothing is typed into a login.
            self.signing_in = true;
            self.send(Event::RawOpen(RawOpen { purpose: Some(RawPurpose::SignIn), ..RawOpen::default() }));
        } else {
            // A message held as waiting_in_turn would be lost: refused now,
            // so the daemon types it into the raw CLI.
            self.settle_held(Settle::Raw);
            self.send(Event::RawOpen(RawOpen { purpose: Some(RawPurpose::RawCli), ..RawOpen::default() }));
        }
        self.phase = Phase::Raw;
        self.call(Call::Close, Ctx::Close { then: AfterClose::Raw(p) });
    }

    /// Step 4: the vendor's own app in this PTY.
    fn enter_raw(&mut self, p: Purpose) {
        self.phase = Phase::Raw;
        // The opened session's id, else the one the launch resumes (S5b): a
        // resume whose protocol never opened still opens the vendor's own
        // app on that same session, never on a new one. Only an id of the
        // vendor's shape reaches the raw CLI's line; any other is no id (a
        // resume launch then starts nothing, below).
        let vendor = self
            .session
            .as_ref()
            .and_then(|s| s.vendor_session_id.clone())
            .filter(|id| k5_agent_link::vendor_session_id_ok(&self.spec.harness, id))
            .or_else(|| self.launch_resume_id());
        let Some((argv, new_session, extra_env)) = raw::argv_for(&self.spec, p, vendor.as_deref(), self.sign_in.as_ref()) else {
            self.error_line(if p == Purpose::SignIn { "this provider has no sign-in command" } else { "this provider has no terminal app" });
            self.send(Event::RawClosed);
            self.after_raw(p, None);
            return;
        };
        if new_session && p != Purpose::SignIn && self.spec.resume_vendor_session_id.is_some() {
            // The launch resumes a session this app can't open by id: a new
            // session in its place would lose the work, so none is started.
            self.error_line("the agent's own app can't open its old session by id here, so it was not started. No new session was started.");
            self.send(Event::RawClosed);
            self.after_raw(p, None);
            return;
        }
        if new_session && p != Purpose::SignIn {
            self.note("this CLI cannot resume the session by id: its app opens on a new session".into());
        }
        self.draw();
        if let Some(s) = self.screen.as_mut() {
            let _ = s.clear_live();
        }
        if let Some(k) = &self.keys {
            k.pause();
        }
        term::leave();
        match raw::start(&argv, &self.spec, &extra_env) {
            Ok(child) => self.raw = Some(RawRun { child: Some(child), purpose: p }),
            Err(e) => {
                if self.screen.is_some() {
                    let _ = term::enter();
                }
                if let Some(k) = &self.keys {
                    k.resume();
                }
                self.error_line(&format!("could not start {}: {}", argv[0], e.kind()));
                self.send(Event::RawClosed);
                self.after_raw(p, None);
            }
        }
    }

    /// Step 5: the raw app exited.
    fn raw_exited(&mut self, code: Option<i32>) {
        let Some(run) = self.raw.take() else { return };
        if self.screen.is_some() {
            let _ = term::enter();
        }
        if let Some(s) = self.screen.as_mut() {
            let (c, r) = term::size();
            s.set_size(c, r);
            let _ = s.begin();
        }
        if let Some(k) = &self.keys {
            k.resume();
        }
        self.send(Event::RawClosed);
        // Poll at once: the daemon judges a pane by its polls.
        self.link.poll_now();
        self.after_raw(run.purpose, code);
    }

    fn after_raw(&mut self, p: Purpose, code: Option<i32>) {
        self.dirty = true;
        self.signing_in = false;
        match p {
            Purpose::Fallback => self.quit(code.unwrap_or(EXIT_REFUSED), None),
            Purpose::SignIn | Purpose::Raw => {
                let resume = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
                self.open(resume);
            }
        }
    }

    // ── the loop's housekeeping ──────────────────────────────────────

    fn tick(&mut self) {
        self.flush_audits(Instant::now());
        // The backstop for a dropped start whose failure was lost (sent to a
        // caller that left in the same instant): past the no-response time
        // and the cancel grace it is failed, and the turn stopped.
        let limit = Duration::from_secs(self.spec.profile.no_response_timeout_secs) + self.cancel_grace();
        if self.abandoned_start.is_some() && self.abandoned_at.is_some_and(|t| t.elapsed() >= limit) {
            if let Some((_, from)) = self.abandoned_start.take() {
                self.abandoned_at = None;
                self.start_failed(
                    from,
                    StartFailure { kind: Some(ErrorKind::NoResponse), reason: "the agent never said whether it took the message".into() },
                );
                self.stop_turn();
            }
        }
        let exited = self
            .raw
            .as_mut()
            .and_then(|r| r.child.as_mut())
            .and_then(|c| c.try_wait().ok().flatten())
            .map(|status| status.code());
        if let Some(code) = exited {
            self.raw_exited(code);
        }
        // A cancel the agent did not honour within the grace: stop the turn.
        if self.interrupt_at.is_some_and(|t| t.elapsed() >= self.cancel_grace()) && (self.turn.is_some() || self.starting || self.stuck_start) {
            self.stop_turn();
        }
        // The lost-link warning says when, once it has been a minute.
        if self.detached.as_ref().is_some_and(|(s, _)| (SAY_WHEN_AFTER..SAY_WHEN_AFTER + Duration::from_millis(300)).contains(&s.elapsed())) {
            self.dirty = true;
        }
        if self.flash.as_ref().is_some_and(|(_, at)| at.elapsed() >= FLASH_FOR) {
            self.flash = None;
            self.dirty = true;
        }
        if let Some(t) = &self.turn {
            let s = t.started.elapsed().as_secs();
            if s != self.last_second {
                self.last_second = s;
                self.dirty = true;
            }
        }
    }

    /// A dim note. Its text may come from the driver or the vendor: cleaned.
    fn note(&mut self, text: String) {
        self.view.print(gutter("· ", dim(), ansi::clean(&text), dim()));
        self.dirty = true;
    }

    /// The profile's cancel grace: how long a cancel may take before the
    /// pane ends the vendor process itself (default 10 s).
    fn cancel_grace(&self) -> Duration {
        Duration::from_secs(self.spec.profile.cancel_grace_secs)
    }

    /// A warning: `!` in the gutter and one plain yellow line, no bar
    /// (the bar is the waiting band's alone).
    fn warn(&mut self, text: &str) {
        self.view.print(warning_line(text));
        self.dirty = true;
    }

    /// An error, in red. Its text may come from the driver or the vendor:
    /// cleaned, so it can't drive the terminal.
    fn error_line(&mut self, text: &str) {
        self.view.print(gutter("! ", red(), ansi::clean(text), red()));
        self.dirty = true;
    }

    fn state(&self) -> State {
        match self.phase {
            Phase::Raw => State::Raw,
            Phase::Stopped => State::Stopped,
            Phase::Error => State::Error,
            _ if !self.asks.is_empty() => State::WaitingOnYou,
            _ if self.turn.is_some() => State::Working(self.turn.as_ref().map(|t| t.started.elapsed()).unwrap_or_default()),
            Phase::Opening => State::Starting,
            Phase::Ready => State::Idle,
        }
    }

    fn draw(&mut self) {
        self.dirty = false;
        if self.raw.is_some() {
            return;
        }
        let printed = self.view.take_out();
        let Some((width, cap)) = self.screen.as_ref().map(|s| (s.live_width(), s.max_live())) else { return };
        let mut fixed: Vec<Line<'static>> = Vec::new();
        if let Some((since, at)) = &self.detached {
            let mut text = format!("Lost the link to {PRODUCT_NAME}. The agent keeps working here; reconnecting…");
            if since.elapsed() >= SAY_WHEN_AFTER {
                text.push_str(&format!(" (lost at {at})"));
            }
            fixed.push(warning_line(&text));
        }
        if let Some(a) = self.asks.first() {
            fixed.extend(band::lines(a));
        }
        match self.menu {
            Some(Menu::Main) => fixed.push(Line::from(vec![
                Span::styled("^O ", yellow()),
                Span::raw("1 raw CLI · 2 sign in"),
                Span::styled(" · Esc close", dim()),
            ])),
            Some(Menu::ConfirmRaw(_)) => fixed.push(Line::from(vec![
                Span::styled("A turn is running. ", yellow()),
                Span::raw("y interrupt it and open · n open when it ends"),
                Span::styled(" · Esc cancel", dim()),
            ])),
            None => {}
        }
        fixed.extend(self.input.lines(3));
        let status = Status {
            provider: provider_label(&self.spec.harness),
            model: self.session.as_ref().and_then(|s| s.model.as_deref()).map(ansi::clean),
            tokens: self.tokens,
            queued: self.queue.len(),
            steering: self.turn.as_ref().map_or(0, |t| t.steering),
            flash: self.flash.as_ref().map(|(t, _)| t.clone()),
        };
        fixed.push(status::line(&self.state(), &status, width as usize));
        let stream = if self.fold && self.view.live_count() > 0 {
            vec![gutter("· ", dim(), format!("{} in progress, folded (^F)", self.view.live_count()), dim())]
        } else {
            self.view.live_lines()
        };
        let room = cap.saturating_sub(fixed.len());
        let mut lines: Vec<Line<'static>> = stream[stream.len().saturating_sub(room)..].to_vec();
        lines.extend(fixed);
        if lines.len() > cap.max(2) {
            let cut = lines.len() - cap.max(2);
            lines.drain(..cut);
        }
        let rows = ansi::live_rows(&lines, width);
        if let Some(screen) = self.screen.as_mut() {
            if !printed.is_empty() {
                let out: Vec<String> = printed.iter().map(ansi::line).collect();
                let _ = screen.print(&out);
            }
            let _ = screen.draw_live(&rows);
        }
    }

    /// The one exit path:
    /// 1. every held and queued message is acked `refused` (S4 can send it
    ///    again or type it), unless another pane took over;
    /// 2. the raw app gets TERM, a grace, then KILL; the vendor CLI and
    ///    every other child, with their groups, the same;
    /// 3. what is queued for the daemon goes (briefly), and the terminal is
    ///    restored.
    fn finish(&mut self, code: i32, why: Option<String>) -> i32 {
        match self.link_final {
            Some(false) => {}
            Some(true) => self.settle_held(Settle::Refused(ENDED_REASON)),
            // Exiting while signing in: refused with the sign-in reason,
            // which the daemon never types.
            None => self.settle_held(Settle::Refused(if self.signing_in { SIGN_IN_REASON } else { EXITING_REASON })),
        }
        if let Some(s) = &self.shell {
            s.stop();
        }
        if let Some(c) = self.raw.as_mut().and_then(|r| r.child.as_mut()) {
            // SAFETY: TERM to the raw app this pane started.
            unsafe {
                libc::kill(c.id() as i32, libc::SIGTERM);
            }
            let t = Instant::now();
            while t.elapsed() < RAW_GRACE && matches!(c.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        children::end_all(Duration::from_secs(1));
        if self.link_final != Some(false) {
            self.link.flush(Duration::from_secs(2));
        }
        self.link.shutdown();
        let printed = self.view.take_out();
        if let Some(s) = self.screen.as_mut() {
            if !printed.is_empty() {
                let lines: Vec<String> = printed.iter().map(ansi::line).collect();
                let _ = s.print(&lines);
            }
            let _ = s.clear_live();
        }
        term::leave();
        if let Some(w) = why {
            eprintln!("{PANE_BINARY_NAME}: {}", ansi::clean(&w));
        }
        code
    }
}

/// The most of the pane's own items (log lines, audit records) sent a
/// minute, each kind on its own.
const OWN_PER_WINDOW: u32 = 30;
const OWN_WINDOW: Duration = Duration::from_secs(60);

struct OwnLimit {
    start: Instant,
    sent: u32,
    dropped: u64,
}

/// Repeats of one audit (same kind and method) within a minute.
struct AuditWindow {
    start: Instant,
    repeats: u32,
    last: LinkAudit,
}

/// `s` cut to `max` bytes at a character boundary.
fn cut(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// What the driver said about a start before the start's reply came.
enum EarlyStart {
    Started(String),
    Failed(StartFailure),
}

/// Why a start failed: the kind, when known, and the words.
struct StartFailure {
    kind: Option<ErrorKind>,
    reason: String,
}

impl StartFailure {
    /// From the `turn_ended` of a start that failed: `stop_reason` is
    /// `<error_kind>: <words>` (the ACP driver's rule).
    fn from_turn_ended(t: &TurnEnded) -> StartFailure {
        let stop = t.stop_reason.clone().unwrap_or_else(|| "the agent did not take the message".into());
        let parsed = stop.split_once(": ").and_then(|(k, w)| {
            serde_json::from_value::<ErrorKind>(serde_json::Value::String(k.to_owned())).ok().map(|k| (k, w.to_owned()))
        });
        match parsed {
            Some((kind, words)) => StartFailure { kind: Some(kind), reason: words },
            None => StartFailure { kind: None, reason: stop },
        }
    }
}

/// How the person halts the agent ([`App::interrupt_typed`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    Interrupt,
    Stop,
}

/// What a typed line is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Typed {
    /// Blank: nothing to send.
    Nothing,
    /// `!cmd`: a local shell command, never sent.
    Local(String),
    /// A leading `/`: the agent's own command (the daemon will announce it
    /// rather than stamp it, once typed input goes through the daemon).
    Slash,
    /// A message for the agent.
    Message,
}

fn typed(line: &str) -> Typed {
    if line.trim().is_empty() {
        Typed::Nothing
    } else if let Some(cmd) = line.strip_prefix('!') {
        Typed::Local(cmd.trim().to_owned())
    } else if line.starts_with('/') {
        Typed::Slash
    } else {
        Typed::Message
    }
}

/// `! <text>` in plain yellow (ANSI 33), for warnings. Cleaned: the text
/// may come from the vendor.
fn warning_line(text: &str) -> Line<'static> {
    gutter("! ", yellow(), ansi::clean(text), yellow())
}

/// The local time now, "14:03".
fn local_hh_mm() -> String {
    // SAFETY: time and localtime_r write only into the values passed.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return "?".into();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

fn failed(e: &DriverError) -> AckResult {
    AckResult::Failed { reason: e.message.clone(), error_kind: Some(e.kind) }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, not(feature = "stub-driver")))]
mod acp_tests;
