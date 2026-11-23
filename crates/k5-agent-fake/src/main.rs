//! A scenario-driven fake agent for k5-agent's tests: one binary that plays
//! a vendor CLI in its protocol mode, line by line, from a scenario file. No
//! network, no account.
//!
//! ```text
//! k5-agent-fake <dialect> --scenario <file> [--log <file>]
//! ```
//!
//! The dialect names the wire. Today there is one, `acp` (ACP over stdio:
//! one JSON-RPC 2.0 message per line). The step language below does not
//! depend on it, so Codex's and Claude's dialects can be added beside it.
//!
//! # The scenario
//!
//! ```json
//! { "session_id": "fake-session-1",
//!   "echo_env": ["SOME_VAR"],
//!   "steps": [ step, … ],
//!   "at_end": "wait_eof" }
//! ```
//!
//! Every string in a step may hold `$SESSION` (the scenario's session id),
//! and any JSON value may be `{"$repeat": ["text", n]}`, which becomes the
//! text repeated `n` times (large edits and outputs without large files).
//!
//! Steps, in order:
//! - `{"expect": "<method>", "as": "<name>", "within_ms": n, "optional": true}`:
//!   take the first message received with that method (or any of a list of
//!   methods: `"expect": ["session/new", "session/resume"]`; requests and
//!   notifications; messages that arrive meanwhile wait their turn for a
//!   later `expect`). `as` keeps the request's id under a name. With
//!   `within_ms`, the fake gives up after that long: an `optional` expect
//!   then carries on, any other fails the scenario (exit 9).
//! - `{"reply": "<name>", "result": …}` or `{"reply": "<name>", "error": {"code": …, "message": …, "data": …}}`.
//! - `{"update": {…}}`: a `session/update` notification for `$SESSION`.
//! - `{"send": {…}}`: any message (`"jsonrpc": "2.0"` is added).
//! - `{"request": {"method": …, "params": …}, "as": "<name>"}`: a request
//!   from the agent (its id is `fake-<n>`).
//! - `{"expect_response": "<name>", "within_ms": n}`: wait for the client's
//!   answer to that request.
//! - `{"sleep_ms": n}`, `{"stderr": "text"}`, `{"raw": "a line that is not JSON"}`.
//! - `{"exit": code}`: end at once (a crash).
//! - `{"hang": true}`: answer nothing more; end at stdin's EOF.
//!   `{"hang": "ignore_eof"}`: answer nothing and never end by itself.
//! - `{"repeat": n, "steps": […]}`: the steps, `n` times.
//! - `{"on_run": {"1": […], "2": […]}}`: the steps for this run of the fake
//!   with this log file (the first start is run 1, a restart run 2, …); a run
//!   with no entry plays nothing here.
//! - `{"until": "<method>", "every_ms": n, "steps": […], "max": m}`: the
//!   steps again and again, `every_ms` apart, until a message with that
//!   method has arrived (it is left for a later `expect`), at most `m` times.
//!
//! After the last step (`at_end`): `"wait_eof"` (the default) reads on and
//! ends at stdin's EOF; `"exit"` ends at once.
//!
//! # The log
//!
//! With `--log`, one JSON line per thing, flushed at once: `{"start": …}`
//! with the argv, the working directory, the names of every environment
//! variable and the values of those named in `echo_env`; then `{"in": msg}`
//! for each line received (as JSON, or `{"in_raw": line}`), `{"out": msg}`
//! for each sent, `{"fail": why}`, and `{"exit": code}`. Each line carries
//! `ms`, the milliseconds since the fake started.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

/// Exit code for a scenario step that failed (an `expect` that timed out,
/// a bad scenario).
const EXIT_SCENARIO_FAILED: i32 = 9;
/// Exit code for a bad command line.
const EXIT_USAGE: i32 = 2;

struct Log {
    file: Option<File>,
    start: Instant,
}

impl Log {
    fn write(&mut self, mut v: Value) {
        let Some(f) = self.file.as_mut() else { return };
        if let Value::Object(m) = &mut v {
            m.insert("ms".into(), json!(self.start.elapsed().as_millis() as u64));
        }
        let _ = writeln!(f, "{v}");
        let _ = f.flush();
    }
}

type SharedLog = Arc<Mutex<Log>>;

fn write_log(l: &SharedLog, v: Value) {
    l.lock().unwrap_or_else(|e| e.into_inner()).write(v);
}

/// What the reader thread hands the player.
enum Incoming {
    Msg(Value),
    Eof,
}

struct Player {
    log: SharedLog,
    session: String,
    rx: Receiver<Incoming>,
    inbox: VecDeque<Value>,
    eof: bool,
    names: Map<String, Value>,
    next_request: u64,
    out: std::io::Stdout,
    run: usize,
}

#[derive(Debug)]
enum Stop {
    Exit(i32),
    Failed(String),
    /// Stdin closed while the scenario still waited for something.
    Eof,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let code = match run(&args) {
        Ok(code) => code,
        Err(why) => {
            eprintln!("k5-agent-fake: {why}");
            EXIT_USAGE
        }
    };
    std::process::exit(code);
}

fn run(args: &[String]) -> Result<i32, String> {
    let dialect = args.get(1).ok_or("usage: k5-agent-fake <dialect> --scenario <file> [--log <file>]")?;
    if dialect != "acp" {
        return Err(format!("unknown dialect {dialect:?} (this fake speaks: acp)"));
    }
    let mut scenario_path = None;
    let mut log_path = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" => scenario_path = args.get(i + 1).cloned(),
            "--log" => log_path = args.get(i + 1).cloned(),
            // Anything else is the client's own (a never-ask flag a driver
            // appended, say): kept in the log's argv, otherwise ignored.
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    let scenario_path = scenario_path.ok_or("--scenario <file> is required")?;
    let text = std::fs::read_to_string(&scenario_path).map_err(|e| format!("{scenario_path}: {e}"))?;
    let scenario: Value = serde_json::from_str(&text).map_err(|e| format!("{scenario_path}: not JSON: {e}"))?;
    let file = match &log_path {
        Some(p) => Some(std::fs::OpenOptions::new().create(true).append(true).open(p).map_err(|e| format!("{p}: {e}"))?),
        None => None,
    };
    // Which run this is: the starts already in the log, plus one.
    let run = log_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| t.lines().filter(|l| serde_json::from_str::<Value>(l).is_ok_and(|v| v.get("start").is_some())).count())
        .unwrap_or(0)
        + 1;
    let log: SharedLog = Arc::new(Mutex::new(Log { file, start: Instant::now() }));

    let echo: Vec<String> = scenario
        .get("echo_env")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let mut names: Vec<String> = std::env::vars_os().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
    names.sort();
    let echoed: Map<String, Value> = echo
        .iter()
        .filter_map(|n| std::env::var(n).ok().map(|v| (n.clone(), Value::String(v))))
        .collect();
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    write_log(&log, json!({"start": {"argv": args, "cwd": cwd, "env_names": names, "env": echoed, "pid": std::process::id(), "run": run}}));

    let (tx, rx) = channel();
    let rlog = Arc::clone(&log);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(v) => {
                    write_log(&rlog, json!({"in": v.clone()}));
                    if tx.send(Incoming::Msg(v)).is_err() {
                        break;
                    }
                }
                Err(_) => write_log(&rlog, json!({"in_raw": line})),
            }
        }
        write_log(&rlog, json!({"eof": true}));
        let _ = tx.send(Incoming::Eof);
    });

    let session = scenario.get("session_id").and_then(Value::as_str).unwrap_or("fake-session-1").to_owned();
    let mut p = Player {
        log: Arc::clone(&log),
        session,
        rx,
        inbox: VecDeque::new(),
        eof: false,
        names: Map::new(),
        next_request: 1,
        out: std::io::stdout(),
        run,
    };
    let steps = scenario.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
    let code = match p.play(&steps) {
        Ok(()) => match scenario.get("at_end").and_then(Value::as_str).unwrap_or("wait_eof") {
            "exit" => 0,
            _ => {
                p.wait_eof();
                0
            }
        },
        Err(Stop::Exit(c)) => c,
        Err(Stop::Eof) => 0,
        Err(Stop::Failed(why)) => {
            write_log(&log, json!({"fail": why}));
            eprintln!("k5-agent-fake: {why}");
            EXIT_SCENARIO_FAILED
        }
    };
    write_log(&log, json!({"exit": code}));
    Ok(code)
}

impl Player {
    fn play(&mut self, steps: &[Value]) -> Result<(), Stop> {
        for step in steps {
            self.step(step)?;
        }
        Ok(())
    }

    fn step(&mut self, step: &Value) -> Result<(), Stop> {
        let s = step.as_object().ok_or_else(|| Stop::Failed(format!("a step is not an object: {step}")))?;
        let within = s.get("within_ms").and_then(Value::as_u64).map(Duration::from_millis);
        if let Some(want) = s.get("expect") {
            let methods: Vec<String> = match want {
                Value::String(m) => vec![m.clone()],
                Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
                _ => return Err(Stop::Failed(format!("bad expect: {want}"))),
            };
            let method = methods.join(" or ");
            let optional = s.get("optional").and_then(Value::as_bool) == Some(true);
            match self.take(|m| m.get("method").and_then(Value::as_str).is_some_and(|x| methods.iter().any(|w| w == x)), within)? {
                Some(m) => {
                    if let Some(name) = s.get("as").and_then(Value::as_str) {
                        let id = m.get("id").cloned().unwrap_or(Value::Null);
                        self.names.insert(name.to_owned(), id);
                    }
                }
                None if optional => {}
                None => return Err(Stop::Failed(format!("expected {method} within {within:?}; it did not come"))),
            }
        } else if let Some(name) = s.get("reply").and_then(Value::as_str) {
            let id = self.names.get(name).cloned().ok_or_else(|| Stop::Failed(format!("reply to {name:?}: no such request")))?;
            let mut msg = json!({"jsonrpc": "2.0", "id": id});
            if let Some(e) = s.get("error") {
                msg["error"] = self.expand(e);
            } else {
                msg["result"] = self.expand(s.get("result").unwrap_or(&Value::Null));
            }
            self.send(msg);
        } else if let Some(u) = s.get("update") {
            let update = self.expand(u);
            self.send(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": self.session, "update": update}}));
        } else if let Some(m) = s.get("send") {
            let mut msg = self.expand(m);
            if let Value::Object(o) = &mut msg {
                o.entry("jsonrpc").or_insert(json!("2.0"));
            }
            self.send(msg);
        } else if let Some(r) = s.get("request") {
            let id = format!("fake-{}", self.next_request);
            self.next_request += 1;
            if let Some(name) = s.get("as").and_then(Value::as_str) {
                self.names.insert(name.to_owned(), json!(id));
            }
            let r = self.expand(r);
            self.send(json!({"jsonrpc": "2.0", "id": id, "method": r["method"], "params": r["params"]}));
        } else if let Some(name) = s.get("expect_response").and_then(Value::as_str) {
            let id = self.names.get(name).cloned().ok_or_else(|| Stop::Failed(format!("expect_response {name:?}: no such request")))?;
            let got = self.take(|m| m.get("method").is_none() && m.get("id") == Some(&id), within)?;
            if got.is_none() {
                return Err(Stop::Failed(format!("no answer to {name:?} within {within:?}")));
            }
        } else if let Some(ms) = s.get("sleep_ms").and_then(Value::as_u64) {
            self.pump_for(Duration::from_millis(ms));
        } else if let Some(t) = s.get("stderr").and_then(Value::as_str) {
            eprintln!("{}", t.replace("$SESSION", &self.session));
        } else if let Some(t) = s.get("raw").and_then(Value::as_str) {
            let _ = writeln!(self.out, "{t}");
            let _ = self.out.flush();
            write_log(&self.log, json!({"out_raw": t}));
        } else if let Some(code) = s.get("exit").and_then(Value::as_i64) {
            return Err(Stop::Exit(code as i32));
        } else if let Some(h) = s.get("hang") {
            if h.as_str() == Some("ignore_eof") {
                loop {
                    std::thread::sleep(Duration::from_secs(3600));
                }
            }
            self.wait_eof();
            return Err(Stop::Eof);
        } else if let Some(runs) = s.get("on_run").and_then(Value::as_object) {
            let inner = runs.get(&self.run.to_string()).and_then(Value::as_array).cloned().unwrap_or_default();
            self.play(&inner)?;
        } else if let Some(n) = s.get("repeat").and_then(Value::as_u64) {
            let inner = s.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
            for _ in 0..n {
                self.play(&inner)?;
            }
        } else if let Some(method) = s.get("until").and_then(Value::as_str) {
            let inner = s.get("steps").and_then(Value::as_array).cloned().unwrap_or_default();
            let every = Duration::from_millis(s.get("every_ms").and_then(Value::as_u64).unwrap_or(50));
            let max = s.get("max").and_then(Value::as_u64).unwrap_or(u64::MAX);
            let mut n = 0;
            while n < max && !self.has(method) {
                self.play(&inner)?;
                self.pump_for(every);
                if self.eof {
                    return Err(Stop::Eof);
                }
                n += 1;
            }
        } else {
            return Err(Stop::Failed(format!("unknown step: {step}")));
        }
        Ok(())
    }

    /// `$SESSION` in every string, `{"$repeat": [text, n]}` anywhere.
    fn expand(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(s.replace("$SESSION", &self.session)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.expand(x)).collect()),
            Value::Object(o) => {
                if let (1, Some(Value::Array(r))) = (o.len(), o.get("$repeat")) {
                    let text = r.first().and_then(Value::as_str).unwrap_or("");
                    let n = r.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
                    return Value::String(text.repeat(n));
                }
                Value::Object(o.iter().map(|(k, x)| (k.clone(), self.expand(x))).collect())
            }
            other => other.clone(),
        }
    }

    fn send(&mut self, msg: Value) {
        let line = msg.to_string();
        let _ = writeln!(self.out, "{line}");
        let _ = self.out.flush();
        write_log(&self.log, json!({"out": msg}));
    }

    /// Move everything already received into the inbox.
    fn pump(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            self.push(m);
        }
    }

    fn push(&mut self, m: Incoming) {
        match m {
            Incoming::Msg(v) => self.inbox.push_back(v),
            Incoming::Eof => self.eof = true,
        }
    }

    /// Sleep `d`, taking what arrives meanwhile.
    fn pump_for(&mut self, d: Duration) {
        let end = Instant::now() + d;
        loop {
            let now = Instant::now();
            if now >= end {
                break;
            }
            match self.rx.recv_timeout(end - now) {
                Ok(m) => self.push(m),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    self.eof = true;
                    std::thread::sleep(end - Instant::now().min(end));
                    break;
                }
            }
        }
    }

    fn has(&mut self, method: &str) -> bool {
        self.pump();
        self.inbox.iter().any(|m| m.get("method").and_then(Value::as_str) == Some(method))
    }

    /// The first message that matches, waiting up to `within` (forever when
    /// `None`). `Ok(None)`: it did not come in time.
    fn take(&mut self, want: impl Fn(&Value) -> bool, within: Option<Duration>) -> Result<Option<Value>, Stop> {
        let end = within.map(|d| Instant::now() + d);
        loop {
            self.pump();
            if let Some(i) = self.inbox.iter().position(&want) {
                return Ok(self.inbox.remove(i));
            }
            if self.eof {
                return Err(Stop::Eof);
            }
            let wait = match end {
                Some(e) => {
                    let now = Instant::now();
                    if now >= e {
                        return Ok(None);
                    }
                    e - now
                }
                None => Duration::from_secs(3600),
            };
            match self.rx.recv_timeout(wait) {
                Ok(m) => self.push(m),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.eof = true,
            }
        }
    }

    fn wait_eof(&mut self) {
        while !self.eof {
            match self.rx.recv() {
                Ok(m) => self.push(m),
                Err(_) => self.eof = true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player() -> Player {
        let (_tx, rx) = channel();
        Player {
            log: Arc::new(Mutex::new(Log { file: None, start: Instant::now() })),
            session: "s-1".into(),
            rx,
            inbox: VecDeque::new(),
            eof: false,
            names: Map::new(),
            next_request: 1,
            out: std::io::stdout(),
            run: 1,
        }
    }

    #[test]
    fn session_and_repeat_expand_anywhere() {
        let p = player();
        let v = p.expand(&json!({"a": ["$SESSION", {"$repeat": ["ab", 3]}], "b": {"c": "x $SESSION"}}));
        assert_eq!(v, json!({"a": ["s-1", "ababab"], "b": {"c": "x s-1"}}));
    }

    #[test]
    fn expect_takes_the_first_match_and_leaves_the_rest_in_order() {
        let mut p = player();
        p.inbox.push_back(json!({"method": "session/cancel"}));
        p.inbox.push_back(json!({"id": "1", "method": "session/prompt"}));
        let got = p.take(|m| m["method"] == "session/prompt", Some(Duration::from_millis(10))).unwrap();
        assert_eq!(got.unwrap()["id"], "1");
        assert!(p.has("session/cancel"));
        p.eof = true;
        assert!(matches!(p.take(|m| m["method"] == "nothing", None), Err(Stop::Eof)));
    }
}
