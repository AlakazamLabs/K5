//! Helpers: the fake agent's binary, scenarios in a temporary folder, a
//! sink the tests can wait on, and the fake's log.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use k5_agent_acp::{AcpDriver, Audit, AuditFn, Deadlines, LogFn, LogLevel};
use k5_agent_proto::{ApprovalMode, DriverProfile, Event, EventSink, OpenParams};
use serde_json::{json, Value};

/// The fake's binary. The job builds `k5-agent-fake` first and passes its
/// path; there is no fallback.
pub fn fake_bin() -> PathBuf {
    let p = std::env::var_os("K5_AGENT_FAKE_BIN").expect("K5_AGENT_FAKE_BIN must name the built k5-agent-fake binary (build it first)");
    let p = PathBuf::from(p);
    assert!(p.is_file(), "K5_AGENT_FAKE_BIN={} is not a file", p.display());
    p
}

static N: AtomicU64 = AtomicU64::new(0);

/// A fresh folder for one test (its scenario, its log, the agent's cwd).
pub fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5acp-{}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed), name));
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

/// The seed scenarios in k5-agent-fake/scenarios.
pub fn seed(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../k5-agent-fake/scenarios").join(name);
    assert!(p.is_file(), "{} missing", p.display());
    p
}

#[derive(Clone, Default)]
pub struct Events(Arc<(Mutex<Vec<Event>>, Condvar)>);

impl EventSink for Events {
    fn emit(&mut self, e: Event) {
        let (m, cv) = &*self.0;
        m.lock().unwrap().push(e);
        cv.notify_all();
    }
}

impl Events {
    pub fn all(&self) -> Vec<Event> {
        self.0 .0.lock().unwrap().clone()
    }

    pub fn values(&self) -> Vec<Value> {
        self.all().iter().map(|e| serde_json::to_value(e).unwrap()).collect()
    }

    pub fn kinds(&self) -> Vec<String> {
        self.values().iter().map(|v| v["kind"].as_str().unwrap().to_owned()).collect()
    }

    /// Wait until `f` holds for the events so far.
    pub fn wait(&self, what: &str, within: Duration, f: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let end = Instant::now() + within;
        loop {
            let vs = self.values();
            if f(&vs) {
                return vs;
            }
            let now = Instant::now();
            assert!(now < end, "timed out waiting for {what}; events: {}", serde_json::to_string_pretty(&vs).unwrap());
            let (m, cv) = &*self.0;
            let g = m.lock().unwrap();
            let _ = cv.wait_timeout(g, (end - now).min(Duration::from_millis(50))).unwrap();
        }
    }

    pub fn wait_kind(&self, kind: &str, within: Duration) -> Vec<Value> {
        self.wait(kind, within, |vs| vs.iter().any(|v| v["kind"] == kind))
    }
}

/// The driver's log lines.
#[derive(Clone, Default)]
pub struct Lines(pub Arc<Mutex<Vec<String>>>);

impl Lines {
    pub fn log_fn(&self) -> LogFn {
        let l = self.0.clone();
        Arc::new(move |_: LogLevel, s: &str| l.lock().unwrap().push(s.to_owned()))
    }
    pub fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// One test's agent: a scenario, its folder, the fake's log.
pub struct Agent {
    pub dir: PathBuf,
    pub scenario: PathBuf,
    pub log: PathBuf,
}

impl Agent {
    pub fn new(name: &str, scenario: Value) -> Agent {
        let dir = temp_dir(name);
        let path = dir.join("scenario.json");
        std::fs::write(&path, serde_json::to_vec_pretty(&scenario).unwrap()).unwrap();
        Agent { log: dir.join("fake.log"), scenario: path, dir }
    }

    pub fn from_seed(name: &str) -> Agent {
        let dir = temp_dir(name);
        Agent { log: dir.join("fake.log"), scenario: seed(name), dir }
    }

    pub fn argv(&self) -> Vec<String> {
        vec![
            fake_bin().display().to_string(),
            "acp".into(),
            "--scenario".into(),
            self.scenario.display().to_string(),
            "--log".into(),
            self.log.display().to_string(),
        ]
    }

    pub fn params(&self, mode: ApprovalMode) -> OpenParams {
        OpenParams {
            argv: self.argv(),
            cwd: self.dir.clone(),
            env_remove: vec![],
            env_set: vec![],
            approval_mode: mode,
            model: None,
            profile: DriverProfile { no_response_timeout: Some(Duration::from_secs(5)), ..DriverProfile::default() },
            identity_brief: None,
        }
    }

    /// The fake's log, one JSON value per line.
    pub fn log_lines(&self) -> Vec<Value> {
        let Ok(text) = std::fs::read_to_string(&self.log) else { return vec![] };
        text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
    }

    /// Every message the fake received with `method`.
    pub fn received(&self, method: &str) -> Vec<Value> {
        self.log_lines().into_iter().filter_map(|l| l.get("in").cloned()).filter(|m| m["method"] == method).collect()
    }

    /// The `ms` at which the fake received the first `method`.
    pub fn received_at(&self, method: &str) -> Option<u64> {
        self.log_lines().into_iter().find(|l| l.get("in").is_some_and(|m| m["method"] == method)).and_then(|l| l["ms"].as_u64())
    }

    /// Responses the fake received (answers to its own requests).
    pub fn responses(&self) -> Vec<Value> {
        self.log_lines().into_iter().filter_map(|l| l.get("in").cloned()).filter(|m| m.get("method").is_none()).collect()
    }

    pub fn start(&self) -> Value {
        self.log_lines().into_iter().find_map(|l| l.get("start").cloned()).expect("the fake started")
    }

    pub fn pid(&self) -> i32 {
        self.start()["pid"].as_i64().unwrap() as i32
    }

    /// Wait until the fake's log has a line that `f` accepts.
    pub fn wait_log(&self, what: &str, within: Duration, f: impl Fn(&Value) -> bool) {
        let end = Instant::now() + within;
        while Instant::now() < end {
            if self.log_lines().iter().any(&f) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what} in the fake's log: {:#?}", self.log_lines());
    }
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

pub fn wait_dead(pid: i32, within: Duration) -> bool {
    let end = Instant::now() + within;
    while Instant::now() < end {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    async_io::block_on(f)
}

pub fn short_deadlines() -> Deadlines {
    Deadlines {
        initialize: Duration::from_millis(800),
        new_session: Duration::from_millis(800),
        resume: Duration::from_millis(800),
        load_silence: Duration::from_millis(800),
        config: Duration::from_millis(600),
        close_session: Duration::from_millis(500),
        default_no_response: Duration::from_secs(5),
    }
}

pub fn driver(lines: &Lines) -> AcpDriver {
    AcpDriver::new("fake").with_log(lines.log_fn())
}

/// The driver's audit records.
#[derive(Clone, Default)]
pub struct Audits(pub Arc<Mutex<Vec<Audit>>>);

impl Audits {
    pub fn audit_fn(&self) -> AuditFn {
        let a = self.0.clone();
        Arc::new(move |x: &Audit| a.lock().unwrap().push(x.clone()))
    }
    pub fn all(&self) -> Vec<Audit> {
        self.0.lock().unwrap().clone()
    }
}

// ── scenario pieces ─────────────────────────────────────────────────────

/// An `initialize` result: protocol 1, load and resume and close, images,
/// a version in `agentInfo`, no sign-in methods.
pub fn init_result() -> Value {
    json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "promptCapabilities": {"image": true},
            "sessionCapabilities": {"resume": {}, "close": {}}
        },
        "agentInfo": {"name": "fake-agent", "version": "1.2.3"},
        "authMethods": []
    })
}

pub fn handshake(init: Value) -> Vec<Value> {
    vec![
        json!({"expect": "initialize", "as": "init"}),
        json!({"reply": "init", "result": init}),
        json!({"expect": "session/new", "as": "new"}),
        json!({"reply": "new", "result": {"sessionId": "$SESSION"}}),
    ]
}

pub fn chunk(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}})
}

pub fn thought(text: &str) -> Value {
    json!({"update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": text}}})
}

pub fn end(name: &str, stop: &str) -> Value {
    json!({"reply": name, "result": {"stopReason": stop}})
}

pub fn scenario(steps: Vec<Value>) -> Value {
    json!({"session_id": "fake-session-1", "steps": steps})
}

pub fn path_str(p: &Path) -> String {
    p.display().to_string()
}
