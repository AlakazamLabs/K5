//! The pane's one loop: start-up in order, then every key,
//! driver event, daemon command and link note goes through [`App`] on the
//! main thread, which owns all state, draws, and takes the one exit path.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Stdout;
use std::process::Child;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use k5_agent_link::{AckResult, Command, LaunchSpec, Numbered};
use k5_agent_proto::{
    ApprovalAsked, Capabilities, DriverError, ErrorKind, ErrorReport, Event, Item, ItemBody,
    ItemStatus, OutcomeSource, RawOpen, SessionInfo, TextBody, TurnEnded, TurnItem, TurnOutcome,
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
use crate::view::blocks::{dim, gutter, red, Transcript, INDENT};
use crate::view::input::InputBox;
use crate::view::screen::Screen;
use crate::view::status::{self, State, Status};
use crate::view::{ansi, blocks};
use crate::{children, raw, signals, startup, term};

/// The reason given when a message arrives while the raw CLI is open; the
/// daemon then types it into the raw CLI.
pub const RAW_OPEN_REASON: &str = "the raw CLI is open";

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
                eprintln!("{PANE_BINARY_NAME}: {}", e.words());
            }
            return match e {
                HelloFailed::Stale => EXIT_STALE,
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
    let link = Link::new(
        client,
        &hello,
        Box::new(move |n| {
            let _ = ltx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Link(n));
        }),
        log,
    );
    link.start();

    term::install_panic_hook(PANE_BINARY_NAME);
    let (screen, keys) = if headless {
        (None, None)
    } else {
        if let Err(e) = term::enter() {
            eprintln!("{PANE_BINARY_NAME}: cannot use this terminal ({}); run with --headless", e.kind());
            link.shutdown();
            return EXIT_REFUSED;
        }
        let (cols, rows) = term::size();
        let mut screen = Screen::new(std::io::stdout(), cols, rows);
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

    let mut app = App::new(launch.harness.clone(), hello.launch, headless, link, driver, screen, keys, tx);
    app.open(None);
    app.main_loop(rx)
}

/// Everything the loop hears.
enum Msg {
    Key(TermEvent),
    Link(Note),
    Driver(Out),
    Shell { command: String, output: String, code: Option<i32> },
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
    Open { first: bool },
    StartTurn { text: String, from: Origin },
    Steer { text: String, from: Origin },
    Interrupt { from: Option<u64> },
    Respond { from: Option<u64> },
    SetModel { from: u64 },
    Snapshot,
    Close { then: AfterClose },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterClose {
    Raw(Purpose),
    Stopped,
}

#[derive(PartialEq, Eq)]
enum Phase {
    Opening,
    Ready,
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

struct App {
    harness: String,
    spec: LaunchSpec,
    headless: bool,
    link: Arc<Link>,
    driver: DriverThread,
    screen: Option<Screen<Stdout>>,
    keys: Option<term::Keys>,
    tx: Sender<Msg>,
    shaper: Shaper,
    view: Transcript,
    input: InputBox,
    phase: Phase,
    session: Option<SessionInfo>,
    caps: Capabilities,
    turn: Option<Turn>,
    starting: bool,
    queue: VecDeque<Queued>,
    held: Vec<Numbered<Command>>,
    calls: HashMap<u64, Ctx>,
    asks: Vec<ApprovalAsked>,
    answered: HashSet<String>,
    esc_at: Option<Instant>,
    interrupting: bool,
    menu: Option<Menu>,
    pending_raw: Option<Purpose>,
    raw: Option<RawRun>,
    restart_after_turn: bool,
    snapshot_asked: bool,
    tokens: Option<u64>,
    fold: bool,
    dirty: bool,
    last_second: u64,
    exit: Option<(i32, Option<String>)>,
    /// The link ended the pane (stale or refused): nothing more to send.
    link_final: bool,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        harness: String,
        spec: LaunchSpec,
        headless: bool,
        link: Arc<Link>,
        driver: DriverThread,
        screen: Option<Screen<Stdout>>,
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
            shaper: Shaper::default(),
            view: Transcript::default(),
            input: InputBox::default(),
            phase: Phase::Opening,
            session: None,
            caps: Capabilities::default(),
            turn: None,
            starting: false,
            queue: VecDeque::new(),
            held: Vec::new(),
            calls: HashMap::new(),
            asks: Vec::new(),
            answered: HashSet::new(),
            esc_at: None,
            interrupting: false,
            menu: None,
            pending_raw: None,
            raw: None,
            restart_after_turn: false,
            snapshot_asked: false,
            tokens: None,
            fold: false,
            dirty: true,
            last_second: 0,
            exit: None,
            link_final: false,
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
        let first = self.session.is_none() && resume.is_none();
        self.phase = Phase::Opening;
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
        let resume = resume.or_else(|| if first { self.spec.resume_vendor_session_id.clone() } else { None });
        self.call(Call::Open { harness: self.harness.clone(), params, resume }, Ctx::Open { first });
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
            Msg::Shell { command, output, code } => {
                // `!cmd` output is local only: shown here, never an event,
                // never sent to the daemon or kept in the trace.
                self.view.print(gutter("! ", dim(), command, Style::default()));
                for l in ansi::clean(&output).lines() {
                    self.view.print(gutter(INDENT, Style::default(), l.to_owned(), Style::default()));
                }
                if let Some(c) = code.filter(|c| *c != 0) {
                    self.view.print(gutter(INDENT, red(), format!("exit {c}"), red()));
                }
                self.dirty = true;
            }
        }
    }

    // ── events out ─────────────────────────────────────────────────────

    /// Send one event to the daemon (shaped to the link's limits).
    fn send(&mut self, e: Event) {
        for shaped in self.shaper.shape(e) {
            if self.link.push(shaped) == Pushed::Overflowed && !self.snapshot_asked {
                // Lost events: re-read the session from the vendor.
                self.snapshot_asked = true;
                if self.phase == Phase::Ready {
                    self.call(Call::Snapshot, Ctx::Snapshot);
                }
            }
        }
    }

    fn on_driver_event(&mut self, e: Event) {
        match &e {
            Event::ApprovalAsked(a) => {
                if self.answered.contains(&a.request_id) {
                    // Re-announced after we answered: not open.
                } else if let Some(slot) = self.asks.iter_mut().find(|x| x.request_id == a.request_id) {
                    *slot = a.clone();
                } else {
                    self.asks.push(a.clone());
                }
            }
            Event::ApprovalClosed(c) => self.asks.retain(|x| x.request_id != c.request_id),
            Event::TurnStarted(t) => {
                if self.turn.as_ref().map(|x| &x.id) != Some(&t.turn_id) {
                    self.turn = Some(Turn { id: t.turn_id.clone(), started: Instant::now(), steering: 0 });
                }
            }
            Event::Session(s) => {
                self.caps = s.capabilities;
                self.session = Some(s.clone());
            }
            _ => {}
        }
        self.view.on_event(&e);
        let ended = matches!(&e, Event::TurnEnded(_));
        if let Event::TurnEnded(t) = &e {
            if let Some(u) = t.usage {
                self.tokens = Some(u.input_tokens + u.output_tokens + u.cache_read_tokens + u.cache_write_tokens);
            }
            self.asks.retain(|a| a.turn_id.as_deref() != Some(t.turn_id.as_str()));
        }
        self.send(e);
        if ended {
            self.turn = None;
            self.interrupting = false;
            self.esc_at = None;
            self.after_turn();
        }
        self.dirty = true;
    }

    /// A turn ended: exit if asked to, open the raw CLI if waiting to, or
    /// start the next queued message.
    fn after_turn(&mut self) {
        if self.restart_after_turn {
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
        if self.turn.is_none() && !self.starting && self.phase == Phase::Ready {
            if let Some(q) = self.queue.pop_front() {
                self.start(q.text, q.from);
            }
        }
    }

    // ── turns in ──────────────────────────────────────────────────────

    fn echo(&mut self, text: &str) {
        for (i, l) in ansi::clean(text).split('\n').enumerate() {
            self.view.print(gutter(if i == 0 { "› " } else { INDENT }, Style::default(), l.to_owned(), Style::default()));
        }
        self.dirty = true;
    }

    /// A message for the agent: a new turn when idle; while a turn runs, a
    /// steer where the agent can steer, else held for the turn's end.
    fn submit(&mut self, text: String, from: Origin) {
        if self.phase == Phase::Stopped || self.phase == Phase::Error {
            self.queue.push_back(Queued { text, from });
            let resume = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
            self.open(resume);
            return;
        }
        if self.phase != Phase::Ready || self.turn.is_some() || self.starting {
            if self.phase == Phase::Ready && self.turn.is_some() && self.caps.steer {
                if let Some(t) = self.turn.as_mut() {
                    t.steering += 1;
                }
                self.call(Call::Steer(text.clone()), Ctx::Steer { text, from });
            } else {
                if let Some((seq, d)) = &from {
                    if self.turn.is_some() || self.starting {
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
            (Ctx::Open { first }, Reply::Opened(res)) => match res {
                Ok((info, resumed)) => {
                    self.phase = Phase::Ready;
                    self.caps = info.capabilities;
                    self.session = Some(info);
                    if let Some(Err(e)) = resumed {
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
                Err(e) => self.open_failed(first, e),
            },
            (Ctx::StartTurn { text, from }, Reply::TurnStarted(res)) => {
                self.starting = false;
                match res {
                    Ok(turn_id) => {
                        if let Some((seq, d)) = &from {
                            self.link.ack(*seq, Some(d.clone()), AckResult::Accepted { turn_id: Some(turn_id.clone()) });
                        }
                        if self.turn.is_none() {
                            self.turn = Some(Turn { id: turn_id.clone(), started: Instant::now(), steering: 0 });
                        }
                        // The person's turn, for the daemon's record.
                        self.send(Event::Item(TurnItem {
                            turn_id: turn_id.clone(),
                            item: Item {
                                id: format!("{turn_id}:prompt"),
                                status: ItemStatus::Completed,
                                body: ItemBody::UserMessage(TextBody { text, streamed: false, size: None }),
                            },
                        }));
                    }
                    Err(e) => {
                        if let Some((seq, d)) = &from {
                            self.link.ack(*seq, Some(d.clone()), failed(&e));
                        }
                        self.error_line(&format!("the agent did not take the message: {}", e.message));
                        self.next_queued();
                    }
                }
            }
            (Ctx::Steer { text, from }, Reply::Done(res)) => match res {
                Ok(()) => {
                    if let Some((seq, d)) = &from {
                        let turn_id = self.turn.as_ref().map(|t| t.id.clone());
                        self.link.ack(*seq, Some(d.clone()), AckResult::Accepted { turn_id });
                    }
                }
                Err(e) if e.kind == ErrorKind::SteerUnsupported => {
                    if let Some(t) = self.turn.as_mut() {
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
            (Ctx::Interrupt { from }, Reply::Done(res)) => {
                if let Some(seq) = from {
                    self.link.ack(seq, None, match &res {
                        Ok(()) => AckResult::Accepted { turn_id: None },
                        Err(e) => failed(e),
                    });
                }
                if let Err(e) = res {
                    self.error_line(&format!("the interrupt did not take: {}", e.message));
                }
            }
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
                if let Ok(events) = res {
                    // Re-sent to the daemon only: the screen already has them.
                    for e in events {
                        self.send(e);
                    }
                }
                // And each open request, under its own id.
                for a in self.asks.clone() {
                    self.send(Event::ApprovalAsked(a));
                }
            }
            (Ctx::Close { then }, Reply::Done(_)) => match then {
                AfterClose::Raw(p) => self.enter_raw(p),
                AfterClose::Stopped => {
                    self.phase = Phase::Stopped;
                    if let Some(t) = self.turn.take() {
                        let ended = Event::TurnEnded(TurnEnded {
                            turn_id: t.id,
                            delivery_id: None,
                            outcome: TurnOutcome::Interrupted,
                            outcome_source: OutcomeSource::Protocol,
                            stop_reason: Some("stopped in the pane".into()),
                            usage: None,
                        });
                        self.view.on_event(&ended);
                        self.send(ended);
                    }
                    self.note("stopped; the next message starts the agent again".into());
                }
            },
            _ => {}
        }
    }

    /// The first open failed: the raw CLI in this terminal (or, headless,
    /// report and exit). A later open that fails shows the error.
    fn open_failed(&mut self, first: bool, e: DriverError) {
        self.send(Event::Error(ErrorReport { error_kind: e.kind, message: e.message.clone() }));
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
        self.send(Event::RawOpen(RawOpen { error_kind: Some(e.kind), message: Some(e.message) }));
        self.enter_raw(Purpose::Fallback);
    }

    // ── commands ─────────────────────────────────────────────────────

    fn on_link(&mut self, n: Note) {
        match n {
            Note::Command(Err(Unreadable { seq, reason })) => {
                self.link.ack(seq, None, AckResult::unsupported(format!("the pane could not read this command ({reason})")))
            }
            Note::Command(Ok(c)) => self.on_command(c),
            Note::Rehello { restart_requested } => {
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
            }
            Note::Final(f) => {
                self.link_final = true;
                let code = if f == Final::Stale { EXIT_STALE } else { EXIT_REFUSED };
                self.quit(code, Some(f.words()));
            }
        }
    }

    fn on_command(&mut self, c: Numbered<Command>) {
        let seq = c.seq;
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
            Command::Answer { request_id, option_id, text } => {
                if self.answered.contains(&request_id) {
                    self.link.ack(seq, None, AckResult::Refused { reason: "already answered".into(), error_kind: None });
                    return;
                }
                let label = self.label_of(&request_id, option_id.as_deref(), text.as_deref());
                self.close_request(&request_id, &label);
                self.call(Call::Respond { request_id, option_id, text }, Ctx::Respond { from: Some(seq) });
            }
            Command::Interrupt => {
                if self.turn.is_some() {
                    self.interrupting = true;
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
        }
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
    fn close_request(&mut self, request_id: &str, label: &str) {
        self.answered.insert(request_id.to_owned());
        self.asks.retain(|a| a.request_id != request_id);
        self.view.print(band::answered_line(label));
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
                } else if self.turn.is_some() {
                    self.interrupt_typed(Halt::Interrupt);
                }
            }
            KeyCode::Char('d') if ctrl => {
                if self.input.is_empty() {
                    self.quit(0, None);
                }
            }
            KeyCode::Esc => {
                if self.turn.is_some() {
                    let second = self.interrupting || self.esc_at.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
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
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let out = std::process::Command::new("sh")
                .args(["-c", &command])
                .stdin(std::process::Stdio::null())
                .output();
            let (output, code) = match out {
                Ok(o) => {
                    let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
                    s.push_str(&String::from_utf8_lossy(&o.stderr));
                    (s, o.status.code())
                }
                Err(e) => (format!("could not run it: {}", e.kind()), None),
            };
            let _ = tx.send(Msg::Shell { command, output, code });
        });
    }

    /// **The one place the person's Esc, ^C or stop reaches the agent**, so
    /// the daemon can later be told who stopped it. `Interrupt` ends the
    /// running turn; `Stop` (the second Esc) ends the agent's session, and
    /// the turn with it.
    fn interrupt_typed(&mut self, how: Halt) {
        match how {
            Halt::Interrupt => {
                if self.turn.is_some() && !self.interrupting {
                    self.interrupting = true;
                    self.call(Call::Interrupt, Ctx::Interrupt { from: None });
                }
            }
            Halt::Stop => self.call(Call::Close, Ctx::Close { then: AfterClose::Stopped }),
        }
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
        // A message held as waiting_in_turn would be lost: refused now, so
        // the daemon types it into the raw CLI.
        for q in std::mem::take(&mut self.queue) {
            match q.from {
                Some((seq, d)) => self.link.ack(seq, Some(d), AckResult::Refused { reason: RAW_OPEN_REASON.into(), error_kind: None }),
                None => {
                    if self.input.is_empty() {
                        self.input.insert(&q.text);
                    }
                }
            }
        }
        self.send(Event::RawOpen(RawOpen::default()));
        self.phase = Phase::Raw;
        self.call(Call::Close, Ctx::Close { then: AfterClose::Raw(p) });
    }

    /// Step 4: the vendor's own app in this PTY.
    fn enter_raw(&mut self, p: Purpose) {
        self.phase = Phase::Raw;
        let vendor = self.session.as_ref().and_then(|s| s.vendor_session_id.clone());
        let Some((argv, new_session)) = raw::argv_for(&self.spec, p, vendor.as_deref()) else {
            self.error_line(if p == Purpose::SignIn { "this provider has no sign-in command" } else { "this provider has no terminal app" });
            self.send(Event::RawClosed);
            self.after_raw(p, None);
            return;
        };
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
        match raw::start(&argv, &self.spec) {
            Ok(child) => self.raw = Some(RawRun { child: Some(child), purpose: p }),
            Err(e) => {
                let _ = term::enter();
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
        let _ = term::enter();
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
        let exited = self
            .raw
            .as_mut()
            .and_then(|r| r.child.as_mut())
            .and_then(|c| c.try_wait().ok().flatten())
            .map(|status| status.code());
        if let Some(code) = exited {
            self.raw_exited(code);
        }
        if let Some(t) = &self.turn {
            let s = t.started.elapsed().as_secs();
            if s != self.last_second {
                self.last_second = s;
                self.dirty = true;
            }
        }
    }

    fn note(&mut self, text: String) {
        self.view.print(gutter("· ", dim(), text, dim()));
        self.dirty = true;
    }

    fn error_line(&mut self, text: &str) {
        self.view.print(gutter("! ", red(), text.to_owned(), red()));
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
        if let Some(a) = self.asks.first() {
            fixed.extend(band::lines(a));
        }
        match self.menu {
            Some(Menu::Main) => fixed.push(Line::from(vec![
                Span::styled("^O ", blocks::yellow()),
                Span::raw("1 raw CLI · 2 sign in"),
                Span::styled(" · Esc close", dim()),
            ])),
            Some(Menu::ConfirmRaw(_)) => fixed.push(Line::from(vec![
                Span::styled("A turn is running. ", blocks::yellow()),
                Span::raw("y interrupt it and open · n open when it ends"),
                Span::styled(" · Esc cancel", dim()),
            ])),
            None => {}
        }
        fixed.extend(self.input.lines(3));
        let status = Status {
            provider: provider_label(&self.spec.harness),
            model: self.session.as_ref().and_then(|s| s.model.clone()),
            tokens: self.tokens,
            queued: self.queue.len(),
            steering: self.turn.as_ref().map_or(0, |t| t.steering),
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

    /// The one exit path: the raw app and the vendor CLI (and their
    /// groups) are ended, what is queued for the daemon goes (briefly), and
    /// the terminal is restored.
    fn finish(&mut self, code: i32, why: Option<String>) -> i32 {
        if let Some(run) = self.raw.as_mut() {
            if let Some(c) = run.child.as_mut() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        children::end_all(Duration::from_secs(1));
        if !self.link_final {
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
            eprintln!("{PANE_BINARY_NAME}: {w}");
        }
        code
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

fn failed(e: &DriverError) -> AckResult {
    AckResult::Failed { reason: e.message.clone(), error_kind: Some(e.kind) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_line_is_sorted_in_one_place() {
        assert_eq!(typed("  \n"), Typed::Nothing);
        assert_eq!(typed("!ls -la "), Typed::Local("ls -la".into()));
        assert_eq!(typed("/compact now"), Typed::Slash);
        assert_eq!(typed("fix the bug"), Typed::Message);
        assert_eq!(typed(" /not a command"), Typed::Message, "only a leading slash");
    }
}
