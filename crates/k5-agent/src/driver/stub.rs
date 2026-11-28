//! The scripted stub driver, for the PTY tests only (feature
//! `stub-driver`; never in a release build). It starts the launch's
//! protocol command as a real child process (in its own process group,
//! with the launch's environment changes), so the tests can read what the
//! vendor CLI would inherit, and it plays events from a scenario file.
//!
//! - `K5_AGENT_STUB_SCENARIO`: the scenario file (JSON, below). Unset: a
//!   default that answers each turn with one message.
//! - `K5_AGENT_STUB_LOG`: a file the stub appends one JSON line to per
//!   call it receives (`{"call": "start_turn", "text": …, "at_ms": …}`).
//! - `K5_AGENT_STUB_PROC_DIR`: a folder the stub writes `<pid>.json` to
//!   when it starts, `{"pid": …, "argv": […]}`: the pane process says what
//!   it is itself, so a test needs no read of another process's arguments
//!   (a sandboxed macOS job can't run `ps` on it).
//!
//! The scenario:
//! ```json
//! { "capabilities": {"steer": false, "load": true},
//!   "open_error": {"kind": "handshake_failed", "message": "…"},
//!   "open_delay_ms": 0,
//!   "turns": [[ step, … ], …] }
//! ```
//! `open_delay_ms` holds `open` that long first: an agent slow to start,
//! so a message sent meanwhile is `starting` (S4b).
//! Each `start_turn` plays the next turn's steps (after the last, the
//! default). A step is one of:
//! - `{"emit": <event>}`, with `$TURN` replaced by the turn's id;
//! - `{"sleep_ms": n}`;
//! - `{"stream": {"item": "<id>", "command": "…", "lines": n, "prefix": "…"}}`:
//!   a shell tool call whose output streams `n` numbered lines;
//! - `{"stream_until_interrupt": {"item": "<id>", "command": "…", "every_ms": n}}`;
//! - `{"ask": {"request_id": "…", "title": "…", "options": [[id, label], …]}}`:
//!   an approval request, waiting for `respond`;
//! - `{"end": "ok" | "failed"}`.
//!
//! `"ignore_interrupt": true` makes `interrupt` answer Ok and change
//! nothing, like an agent that does not honour a cancel.
//!
//! A turn that runs out of steps ends `ok`. An interrupt ends the turn
//! `interrupted` at the next step, with its open items cancelled.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use k5_agent_proto::{
    ApprovalAsked, ApprovalOption, ApprovalOptionKind, Capabilities, Driver, DriverError, ErrorKind, Event, EventSink,
    Item, ItemBody, ItemDelta, ItemDeltaField, ItemStatus, OpenParams, OutcomeSource, ResumeKind, SessionInfo,
    TextBody, ToolCall, TurnEnded, TurnItem, TurnOutcome, TurnStarted, Usage,
};
use serde_json::{json, Value};

/// The stub's vendor session id: this prefix and its pid in hex, a UUID.
pub const STUB_SESSION_PREFIX: &str = "57ab0000-0000-4000-8000-";

/// In every stub build: `k2_core::pane::is_test_build` finds these bytes,
/// and S2b's embed step refuses a binary that has them. Shown in the
/// stub's `cli_version`, so the string is really in the binary.
pub const STUB_MARKER: &str = "PANE_STUB_DRIVER_TEST_BUILD_7f3a91";

pub const SCENARIO_ENV: &str = "K5_AGENT_STUB_SCENARIO";
pub const LOG_ENV: &str = "K5_AGENT_STUB_LOG";
/// A file the stub build copies every screen byte to (for captures of what the pane sends).
pub const TEE_ENV: &str = "K5_AGENT_STUB_TEE";
/// A folder for the pane process's own `<pid>.json` (pid and argv).
pub const PROC_DIR_ENV: &str = "K5_AGENT_STUB_PROC_DIR";
/// `<detach_ms>,<reattach_ms>`: shorter link timing for the PTY tests of
/// detached mode (stub builds only).
pub const LINK_TIMING_ENV: &str = "K5_AGENT_STUB_LINK_TIMING";

type SharedSink = Arc<Mutex<Option<Box<dyn EventSink>>>>;

#[derive(Default)]
struct Answers {
    by_request: HashMap<String, (Option<String>, Option<String>)>,
}

struct Running {
    interrupted: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
}

pub struct StubDriver {
    scenario: Value,
    log: Option<std::path::PathBuf>,
    sink: SharedSink,
    child: Option<Child>,
    session: Option<SessionInfo>,
    turns: usize,
    running: Option<Running>,
    answers: Arc<(Mutex<Answers>, Condvar)>,
    current_turn: Arc<Mutex<Option<String>>>,
}

fn now_ms() -> u64 {
    crate::link::now_ms()
}

impl StubDriver {
    pub fn from_env() -> StubDriver {
        if let Some(dir) = std::env::var_os(PROC_DIR_ENV).map(std::path::PathBuf::from) {
            let me = json!({"pid": std::process::id(), "argv": std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>()});
            let _ = std::fs::create_dir_all(&dir);
            let tmp = dir.join(format!("{}.json.tmp", std::process::id()));
            if std::fs::write(&tmp, me.to_string()).is_ok() {
                let _ = std::fs::rename(&tmp, dir.join(format!("{}.json", std::process::id())));
            }
        }
        let scenario = std::env::var_os(SCENARIO_ENV)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        StubDriver {
            scenario,
            log: std::env::var_os(LOG_ENV).map(Into::into),
            sink: Arc::new(Mutex::new(None)),
            child: None,
            session: None,
            turns: 0,
            running: None,
            answers: Arc::new((Mutex::new(Answers::default()), Condvar::new())),
            current_turn: Arc::new(Mutex::new(None)),
        }
    }

    fn log(&self, v: Value) {
        log_to(&self.log, v);
    }

    fn emit(&self, e: Event) {
        emit_to(&self.sink, e);
    }

    fn capabilities(&self) -> Capabilities {
        serde_json::from_value(self.scenario.get("capabilities").cloned().unwrap_or(json!({}))).unwrap_or_default()
    }

    fn turn_running(&self) -> bool {
        self.running.as_ref().is_some_and(|r| !r.done.load(Ordering::SeqCst))
    }
}

fn log_to(path: &Option<std::path::PathBuf>, mut v: Value) {
    let Some(p) = path else { return };
    v["at_ms"] = json!(now_ms());
    super::call_log::append_json_line(p, &v);
}

fn emit_to(sink: &SharedSink, e: Event) {
    if let Some(s) = sink.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        s.emit(e);
    }
}

fn subst(v: &Value, turn: &str) -> Value {
    match v {
        Value::String(s) => Value::String(s.replace("$TURN", turn)),
        Value::Array(a) => Value::Array(a.iter().map(|x| subst(x, turn)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), subst(x, turn))).collect()),
        other => other.clone(),
    }
}

fn tool_item(turn: &str, id: &str, command: &str, status: ItemStatus) -> Event {
    Event::Item(TurnItem {
        turn_id: turn.to_owned(),
        item: Item {
            id: id.to_owned(),
            status,
            body: ItemBody::ToolCall(ToolCall {
                tool: "bash".into(),
                title: "Run a command".into(),
                input: json!({ "command": command }),
                input_streamed: false,
                input_size: None,
                output: None,
                output_streamed: true,
                output_size: None,
                error: None,
                error_cut: false,
                paths: vec![],
                started_at_ms: Some(now_ms()),
                duration_ms: None,
            }),
        },
    })
}

impl Driver for StubDriver {
    async fn open(&mut self, params: OpenParams, sink: Box<dyn EventSink>) -> Result<SessionInfo, DriverError> {
        self.log(json!({"call": "open", "argv": params.argv, "env_remove": params.env_remove, "model": params.model}));
        if let Some(ms) = self.scenario.get("open_delay_ms").and_then(Value::as_u64) {
            std::thread::sleep(Duration::from_millis(ms));
        }
        if let Some(e) = self.scenario.get("open_error") {
            let kind: ErrorKind = serde_json::from_value(e["kind"].clone()).unwrap_or(ErrorKind::HandshakeFailed);
            return Err(DriverError::new(kind, e["message"].as_str().unwrap_or("the stub's handshake failed")));
        }
        let Some((prog, args)) = params.argv.split_first() else {
            return Err(DriverError::new(ErrorKind::HandshakeFailed, "no protocol command"));
        };
        let mut cmd = Command::new(prog);
        cmd.args(args).current_dir(&params.cwd).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        for name in &params.env_remove {
            cmd.env_remove(name);
        }
        for (k, v) in &params.env_set {
            cmd.env(k, v);
        }
        // The vendor CLI gets its own process group, so the pane can end
        // it and everything it started.
        cmd.process_group(0);
        let child = cmd.spawn().map_err(|e| DriverError::new(ErrorKind::HandshakeFailed, format!("could not start the CLI: {}", e.kind())))?;
        self.log(json!({"call": "child", "pid": child.id()}));
        self.child = Some(child);
        *self.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(sink);
        let info = SessionInfo {
            harness: "stub".into(),
            cli_version: format!("0.0.0 ({STUB_MARKER})"),
            protocol_name: "stub".into(),
            protocol_version: "1".into(),
            vendor_session_id: None,
            model: params.model.clone().or_else(|| Some("stub-model".into())),
            models: vec![],
            capabilities: self.capabilities(),
        };
        self.session = Some(info.clone());
        Ok(info)
    }

    async fn new_session(&mut self) -> Result<SessionInfo, DriverError> {
        self.log(json!({"call": "new_session"}));
        let mut s = self.session.clone().ok_or_else(|| DriverError::new(ErrorKind::ProcessExited, "not open"))?;
        // A UUID, as the daemon's shape rule wants for the harnesses whose
        // ids are UUIDs (the S8b tests run the stub under grok's profile).
        s.vendor_session_id = Some(format!("{STUB_SESSION_PREFIX}{:012x}", std::process::id()));
        self.session = Some(s.clone());
        self.emit(Event::Session(s.clone()));
        Ok(s)
    }

    async fn resume(&mut self, vendor_session_id: String) -> Result<ResumeKind, DriverError> {
        self.log(json!({"call": "resume", "vendor_session_id": vendor_session_id}));
        let caps = self.capabilities();
        if !caps.load && !caps.resume {
            return Err(DriverError::new(ErrorKind::ResumeUnsupported, "the stub cannot resume"));
        }
        let mut s = self.session.clone().ok_or_else(|| DriverError::new(ErrorKind::ProcessExited, "not open"))?;
        s.vendor_session_id = Some(vendor_session_id);
        self.session = Some(s.clone());
        self.emit(Event::Session(s));
        Ok(if caps.load { ResumeKind::Loaded } else { ResumeKind::Resumed })
    }

    async fn start_turn(&mut self, text: String, delivery_id: Option<String>) -> Result<String, DriverError> {
        self.log(json!({"call": "start_turn", "text": text, "delivery_id": delivery_id}));
        if self.turn_running() {
            return Err(DriverError::new(ErrorKind::ProtocolViolation, "a turn is already running"));
        }
        self.turns += 1;
        // Unique per K2 session, as the contract asks: this pane process's
        // pid sets each run apart (a re-mint or a takeover is a new run).
        let turn = super::stub_turn_id(self.turns, std::process::id());
        let steps: Vec<Value> = self
            .scenario
            .get("turns")
            .and_then(|t| t.get(self.turns - 1))
            .and_then(|t| t.as_array().cloned())
            .unwrap_or_else(|| vec![json!({"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:reply", "status": "completed", "body": {"kind": "agent_message", "text": "done"}}}})]);
        *self.current_turn.lock().unwrap_or_else(|e| e.into_inner()) = Some(turn.clone());
        self.emit(Event::TurnStarted(TurnStarted { turn_id: turn.clone(), delivery_id: delivery_id.clone() }));
        let interrupted = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        self.running = Some(Running { interrupted: Arc::clone(&interrupted), done: Arc::clone(&done) });
        let (sink, answers, log, current) = (Arc::clone(&self.sink), Arc::clone(&self.answers), self.log.clone(), Arc::clone(&self.current_turn));
        let t = turn.clone();
        std::thread::spawn(move || {
            play(&t, delivery_id, steps, &sink, &answers, &interrupted, &log);
            *current.lock().unwrap_or_else(|e| e.into_inner()) = None;
            done.store(true, Ordering::SeqCst);
        });
        Ok(turn)
    }

    async fn steer(&mut self, text: String) -> Result<(), DriverError> {
        self.log(json!({"call": "steer", "text": text}));
        if !self.capabilities().steer {
            return Err(DriverError::new(ErrorKind::SteerUnsupported, "the stub cannot steer"));
        }
        Ok(())
    }

    async fn interrupt(&mut self) -> Result<(), DriverError> {
        self.log(json!({"call": "interrupt"}));
        if self.scenario.get("ignore_interrupt").and_then(Value::as_bool) == Some(true) {
            // An agent that does not honour the cancel (the pane then stops
            // the turn itself).
            return Ok(());
        }
        if let Some(r) = &self.running {
            r.interrupted.store(true, Ordering::SeqCst);
            for _ in 0..200 {
                if r.done.load(Ordering::SeqCst) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            return Err(DriverError::new(ErrorKind::InterruptTimeout, "the stub's turn did not stop"));
        }
        Ok(())
    }

    async fn respond(&mut self, request_id: String, option_id: Option<String>, text: Option<String>) -> Result<(), DriverError> {
        self.log(json!({"call": "respond", "request_id": request_id, "option_id": option_id, "text": text}));
        let (m, cv) = &*self.answers;
        m.lock().unwrap_or_else(|e| e.into_inner()).by_request.insert(request_id, (option_id, text));
        cv.notify_all();
        Ok(())
    }

    async fn set_model(&mut self, model: String) -> Result<(), DriverError> {
        self.log(json!({"call": "set_model", "model": model}));
        if let Some(s) = self.session.as_mut() {
            s.model = Some(model);
            let s = s.clone();
            self.emit(Event::Session(s));
        }
        Ok(())
    }

    async fn snapshot(&mut self) -> Result<Vec<Event>, DriverError> {
        self.log(json!({"call": "snapshot"}));
        let mut out = Vec::new();
        if let Some(s) = &self.session {
            out.push(Event::Session(s.clone()));
        }
        if let Some(t) = self.current_turn.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            out.push(Event::TurnStarted(TurnStarted { turn_id: t, delivery_id: None }));
        }
        Ok(out)
    }

    async fn close(&mut self) -> Result<(), DriverError> {
        self.log(json!({"call": "close"}));
        if let Some(r) = &self.running {
            r.interrupted.store(true, Ordering::SeqCst);
        }
        if let Some(mut c) = self.child.take() {
            // SAFETY: signals the child's own process group (it is its
            // leader: process_group(0) at spawn).
            unsafe {
                libc::killpg(c.id() as i32, libc::SIGTERM);
            }
            for _ in 0..100 {
                if c.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            // SAFETY: as above.
            unsafe {
                libc::killpg(c.id() as i32, libc::SIGKILL);
            }
            let _ = c.wait();
        }
        Ok(())
    }
}

fn play(
    turn: &str,
    delivery_id: Option<String>,
    steps: Vec<Value>,
    sink: &SharedSink,
    answers: &Arc<(Mutex<Answers>, Condvar)>,
    interrupted: &AtomicBool,
    log: &Option<std::path::PathBuf>,
) {
    let mut open_items: Vec<Event> = Vec::new();
    let end = |outcome: TurnOutcome, open: &mut Vec<Event>| {
        for e in open.drain(..) {
            if let Event::Item(mut t) = e {
                t.item.status = if outcome == TurnOutcome::Interrupted { ItemStatus::Cancelled } else { ItemStatus::Failed };
                emit_to(sink, Event::Item(t));
            }
        }
        emit_to(
            sink,
            Event::TurnEnded(TurnEnded {
                turn_id: turn.to_owned(),
                delivery_id: delivery_id.clone(),
                outcome,
                outcome_source: OutcomeSource::Protocol,
                stop_reason: None,
                usage: Some(Usage { input_tokens: 1200, output_tokens: 34, ..Usage::default() }),
            }),
        );
        log_to(log, json!({"call": "turn_ended", "turn_id": turn, "outcome": outcome}));
    };
    let stop = || interrupted.load(Ordering::SeqCst);
    for step in steps {
        if stop() {
            return end(TurnOutcome::Interrupted, &mut open_items);
        }
        let step = subst(&step, turn);
        if let Some(e) = step.get("emit") {
            if let Ok(ev) = serde_json::from_value::<Event>(e.clone()) {
                emit_to(sink, ev);
            }
        } else if let Some(ms) = step.get("sleep_ms").and_then(Value::as_u64) {
            let mut left = ms;
            while left > 0 && !stop() {
                std::thread::sleep(Duration::from_millis(left.min(10)));
                left = left.saturating_sub(10);
            }
        } else if let Some(s) = step.get("stream") {
            let id = s["item"].as_str().unwrap_or("out").to_owned();
            let command = s["command"].as_str().unwrap_or("").to_owned();
            let lines = s["lines"].as_u64().unwrap_or(10);
            let prefix = s["prefix"].as_str().unwrap_or("line ").to_owned();
            let start = tool_item(turn, &id, &command, ItemStatus::InProgress);
            emit_to(sink, start.clone());
            open_items.push(start);
            let mut offset = 0u64;
            let mut n = 1u64;
            while n <= lines {
                if stop() {
                    return end(TurnOutcome::Interrupted, &mut open_items);
                }
                let mut chunk = String::new();
                while n <= lines && chunk.len() < 4096 {
                    chunk.push_str(&format!("{prefix}{n}\n"));
                    n += 1;
                }
                let len = chunk.len() as u64;
                emit_to(sink, Event::ItemDelta(ItemDelta { item_id: id.clone(), turn_id: Some(turn.to_owned()), field: ItemDeltaField::Output, offset, text: chunk }));
                offset += len;
            }
            open_items.clear();
            emit_to(sink, tool_item(turn, &id, &command, ItemStatus::Completed));
        } else if let Some(s) = step.get("stream_until_interrupt") {
            let id = s["item"].as_str().unwrap_or("out").to_owned();
            let command = s["command"].as_str().unwrap_or("").to_owned();
            let every = s["every_ms"].as_u64().unwrap_or(20);
            let start = tool_item(turn, &id, &command, ItemStatus::InProgress);
            emit_to(sink, start.clone());
            open_items.push(start);
            let mut offset = 0u64;
            let mut n = 1u64;
            while !stop() {
                let text = format!("tick {n}\n");
                let len = text.len() as u64;
                emit_to(sink, Event::ItemDelta(ItemDelta { item_id: id.clone(), turn_id: Some(turn.to_owned()), field: ItemDeltaField::Output, offset, text }));
                offset += len;
                n += 1;
                std::thread::sleep(Duration::from_millis(every));
            }
            return end(TurnOutcome::Interrupted, &mut open_items);
        } else if let Some(a) = step.get("ask") {
            let request_id = a["request_id"].as_str().unwrap_or("r1").to_owned();
            let options = a["options"]
                .as_array()
                .map(|o| {
                    o.iter()
                        .map(|p| ApprovalOption {
                            id: p[0].as_str().unwrap_or("").to_owned(),
                            label: p[1].as_str().unwrap_or("").to_owned(),
                            kind: ApprovalOptionKind::Other,
                        })
                        .collect()
                })
                .unwrap_or_default();
            emit_to(
                sink,
                Event::ApprovalAsked(ApprovalAsked {
                    request_id: request_id.clone(),
                    turn_id: Some(turn.to_owned()),
                    item_id: None,
                    title: a["title"].as_str().unwrap_or("Allow?").to_owned(),
                    detail: a["detail"].as_str().map(str::to_owned),
                    detail_cut: false,
                    options,
                    true_stop: false,
                }),
            );
            let (m, cv) = &**answers;
            let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
            while !g.by_request.contains_key(&request_id) {
                if stop() {
                    drop(g);
                    return end(TurnOutcome::Interrupted, &mut open_items);
                }
                g = cv.wait_timeout(g, Duration::from_millis(20)).unwrap_or_else(|e| e.into_inner()).0;
            }
            let (opt, text) = g.by_request.get(&request_id).cloned().unwrap_or_default();
            drop(g);
            let said = opt.or(text).unwrap_or_default();
            emit_to(
                sink,
                Event::Item(TurnItem {
                    turn_id: turn.to_owned(),
                    item: Item {
                        id: format!("{turn}:answer"),
                        status: ItemStatus::Completed,
                        body: ItemBody::AgentMessage(TextBody { text: format!("got answer {said}"), streamed: false, size: None }),
                    },
                }),
            );
        } else if let Some(o) = step.get("end").and_then(Value::as_str) {
            return end(if o == "failed" { TurnOutcome::Failed } else { TurnOutcome::Ok }, &mut open_items);
        }
    }
    end(if stop() { TurnOutcome::Interrupted } else { TurnOutcome::Ok }, &mut open_items);
}

