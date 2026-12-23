//! A service that answers as the real one does, small enough to read:
//! one thread a connection, one request a connection. It checks what the
//! client sends, and fails where a test tells it to.

use base64::Engine;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const TOKEN: &str = "k5c_tok1_s3cretS3CRETs3cret";
pub const ID: &str = "r_00112233aabbccdd";

/// What to do with one request instead of answering it properly.
#[derive(Clone, Debug)]
pub enum Trip {
    /// This status and body.
    Say(u16, String),
    /// Read the request whole, then hang up without a word.
    Drop,
    /// Read this much of the body, then hang up.
    DropAfter(u64),
    /// Answer properly, but hang up after this many bytes of the answer's
    /// body as it goes over the wire.
    Cut(usize),
    /// Say nothing for this long, then answer properly.
    Stall(Duration),
}

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub head: String,
    pub body: Vec<u8>,
}

pub struct State {
    pub run: Value,
    /// `(s, bytes)`: what the run prints.
    pub output: Vec<(&'static str, Vec<u8>)>,
    /// The fields the run ends with. `None`: it goes on until it's cancelled.
    pub end: Option<Value>,
    /// `(method, end of the path, trip)`, each used once, in order.
    pub trips: VecDeque<(&'static str, &'static str, Trip)>,
    pub seen: Vec<Seen>,
    pub on_create: Option<Box<dyn FnOnce() + Send>>,
}

pub struct Fake {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

pub trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

pub fn exit(code: i32) -> Option<Value> {
    Some(json!({"outcome": "exit", "exit_code": code}))
}

impl Fake {
    pub fn new(output: &[(&'static str, &[u8])], end: Option<Value>) -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        Fake::on(url, output, end, move || Ok(Box::new(l.accept()?.0)))
    }

    pub fn on(
        url: String,
        output: &[(&'static str, &[u8])],
        end: Option<Value>,
        mut accept: impl FnMut() -> std::io::Result<Box<dyn Conn>> + Send + 'static,
    ) -> Fake {
        let state = Arc::new(Mutex::new(State {
            run: Value::Null,
            output: output.iter().map(|(s, b)| (*s, b.to_vec())).collect(),
            end,
            trips: VecDeque::new(),
            seen: Vec::new(),
            on_create: None,
        }));
        let s = state.clone();
        std::thread::spawn(move || loop {
            match accept() {
                Ok(c) => {
                    let s = s.clone();
                    std::thread::spawn(move || {
                        let _ = serve(c, &s);
                    });
                }
                // A TLS handshake the client broke off.
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        });
        Fake { url, state }
    }

    pub fn get(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn trip(self, method: &'static str, path_end: &'static str, t: Trip) -> Fake {
        self.get().trips.push_back((method, path_end, t));
        self
    }

    /// A run that exists already, for `logs`, `get` and the like.
    pub fn with_run(self) -> Fake {
        self.get().run = new_run(&json!({"argv": ["true"]}), "queued");
        self
    }

    pub fn count(&self, method: &str, path_end: &str) -> usize {
        self.get().seen.iter().filter(|s| s.method == method && s.path.ends_with(path_end)).count()
    }

    /// Waits until a request came in.
    pub fn await_seen(&self, method: &str, path_part: &str) {
        let t = Instant::now();
        while !self.get().seen.iter().any(|s| s.method == method && s.path.contains(path_part)) {
            assert!(t.elapsed() < Duration::from_secs(20), "no {method} {path_part} came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn body(&self, method: &str) -> Vec<u8> {
        self.get().seen.iter().rfind(|s| s.method == method).expect("a request").body.clone()
    }
}

fn new_run(spec: &Value, state: &str) -> Value {
    let or = |k: &str, d: Value| spec.get(k).cloned().unwrap_or(d);
    json!({
        "id": ID, "state": state, "outcome": null, "exit_code": null, "signal": null, "reason": null, "message": null,
        "size": or("size", json!("m")), "network": or("network", json!("public")), "label": or("label", json!("")),
        "argv": spec["argv"], "created_at": 1_797_538_503u64, "ready_at": null, "ended_at": null, "billed_secs": 0,
        "cost_microusd": 0, "queue_position": null
    })
}

fn finish(run: &mut Value, with: &Value) {
    let r = run.as_object_mut().unwrap();
    r.insert("state".into(), json!("ended"));
    r.insert("ready_at".into(), json!(1_797_538_510u64));
    r.insert("ended_at".into(), json!(1_797_538_762u64));
    r.extend(with.as_object().unwrap().clone());
}

/// What `POST /v1/runs` takes; unknown fields are refused.
fn spec_ok(v: &Value) -> Result<(), String> {
    let none = Map::new();
    let o = v.as_object().ok_or("not an object")?;
    for (k, v) in o {
        let ok = match k.as_str() {
            "argv" => v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(Value::is_string)),
            "env" => v.as_object().unwrap_or(&none).values().all(Value::is_string),
            "cwd" | "label" => v.is_string(),
            "size" => matches!(v.as_str(), Some("s" | "m" | "l" | "xl")),
            "network" => matches!(v.as_str(), Some("public" | "none")),
            "timeout_secs" => v.as_u64().is_some_and(|n| (1..=7200).contains(&n)),
            "source" => v.is_boolean(),
            _ => return Err(format!("unknown field {k}")),
        };
        if !ok {
            return Err(format!("bad {k}"));
        }
    }
    if o.contains_key("argv") { Ok(()) } else { Err("no argv".into()) }
}

/// Writes to the client until the answer's body has had its bytes.
struct Out {
    c: BufReader<Box<dyn Conn>>,
    left: usize,
}

impl Out {
    fn head(&mut self, status: u16, kind: &str, how: &str) -> std::io::Result<()> {
        let h = format!("HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\n{how}\r\nConnection: close\r\n\r\n");
        self.c.get_mut().write_all(h.as_bytes())?;
        self.c.get_mut().flush()
    }

    fn body(&mut self, b: &[u8]) -> std::io::Result<()> {
        let n = b.len().min(self.left);
        self.left -= n;
        self.c.get_mut().write_all(&b[..n])?;
        self.c.get_mut().flush()?;
        if n < b.len() { Err(std::io::Error::other("cut")) } else { Ok(()) }
    }

    fn json(&mut self, status: u16, v: &str) -> std::io::Result<()> {
        self.head(status, "application/json", &format!("Content-Length: {}", v.len()))?;
        self.body(v.as_bytes())
    }

    fn chunk(&mut self, v: &Value) -> std::io::Result<()> {
        let s = format!("{v}\n");
        self.body(format!("{:x}\r\n{s}\r\n", s.len()).as_bytes())
    }
}

pub fn refusal(code: &str, message: &str) -> String {
    json!({"error": {"code": code, "message": message}}).to_string()
}

fn serve(c: Box<dyn Conn>, state: &Mutex<State>) -> std::io::Result<()> {
    let mut r = BufReader::new(c);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        if r.read_line(&mut head)? == 0 {
            return Ok(());
        }
    }
    let mut words = head.split(' ');
    let (method, path) = (words.next().unwrap().to_string(), words.next().unwrap().to_string());
    let lower = head.to_lowercase();
    let len: u64 = lower.split("content-length: ").nth(1).map_or(0, |s| s.split("\r\n").next().unwrap().parse().unwrap());
    let trip = {
        let mut s = state.lock().unwrap();
        let hit = s.trips.iter().position(|(m, p, _)| *m == method && path.contains(p));
        hit.map(|i| s.trips.remove(i).unwrap().2)
    };
    let mut body = Vec::new();
    let want = if let Some(Trip::DropAfter(n)) = trip { n } else { len };
    r.by_ref().take(want).read_to_end(&mut body)?;
    state.lock().unwrap().seen.push(Seen { method: method.clone(), path: path.clone(), head: head.clone(), body: body.clone() });
    let mut o = Out { c: r, left: usize::MAX };
    match trip {
        Some(Trip::Say(status, body)) => return o.json(status, &body),
        Some(Trip::DropAfter(_)) => return Ok(()),
        Some(Trip::Cut(n)) => o.left = n,
        Some(Trip::Stall(d)) => std::thread::sleep(d),
        Some(Trip::Drop) | None => {}
    }
    if !head.contains(&format!("\r\nAuthorization: Bearer {TOKEN}\r\n")) {
        return o.json(401, &refusal("token_bad", "no"));
    }
    if body.len() as u64 != len {
        return Ok(());
    }
    let (status, v) = match (method.as_str(), path.split('?').next().unwrap()) {
        ("POST", "/v1/runs") => {
            let spec: Value = serde_json::from_slice(&body).unwrap();
            match spec_ok(&spec) {
                Err(e) => (400, serde_json::from_str(&refusal("bad_request", &e)).unwrap()),
                Ok(()) => {
                    let mut s = state.lock().unwrap();
                    s.run = new_run(&spec, if spec["source"] == true { "awaiting_source" } else { "queued" });
                    if let Some(f) = s.on_create.take() {
                        f();
                    }
                    (201, s.run.clone())
                }
            }
        }
        ("PUT", p) if p == format!("/v1/runs/{ID}/source") => {
            let mut s = state.lock().unwrap();
            if s.run["state"] == "awaiting_source" {
                s.run["state"] = json!("queued");
                (200, s.run.clone())
            } else {
                (409, serde_json::from_str(&refusal("run_state", "it has its source")).unwrap())
            }
        }
        ("GET", p) if p == format!("/v1/runs/{ID}") => (200, state.lock().unwrap().run.clone()),
        ("GET", "/v1/runs") => (200, json!({"runs": [state.lock().unwrap().run]})),
        ("POST", p) if p == format!("/v1/runs/{ID}/cancel") => {
            let mut s = state.lock().unwrap();
            if s.run["state"] == "ended" {
                (200, s.run.clone())
            } else {
                // The run itself ends a little later, after its last output.
                s.output.push(("out", b"last words\n".to_vec()));
                s.end = Some(json!({"outcome": "cancelled"}));
                (202, s.run.clone())
            }
        }
        ("GET", p) if p == format!("/v1/runs/{ID}/logs") => {
            let from: usize = path.split("from=").nth(1).unwrap().split('&').next().unwrap().parse().unwrap();
            if matches!(trip, Some(Trip::Drop)) {
                return Ok(());
            }
            return logs(&mut o, state, from, path.contains("follow=1"));
        }
        ("GET", "/v1/me") => (
            200,
            json!({"account": "acct_1", "token": {"id": "tok1", "scopes": ["run", "usage"], "expires_at": 1_797_538_503u64,
                "max_size": "l", "cap_microusd": 5_000_000}, "limits": {"running": 7, "queued": 50}}),
        ),
        ("GET", "/v1/usage") => (
            200,
            json!({"month": path.split("month=").nth(1).unwrap_or("2026-12"), "runs": 3,
                "billed_secs": if path.contains("month=2026-10") { json!({"s": 0, "m": 3700, "l": 60, "xl": 120}) } else { json!({"s": 0, "m": 3700, "l": 60}) },
                "cost_microusd": 37000}),
        ),
        _ => (404, serde_json::from_str(&refusal("not_found", "no such thing")).unwrap()),
    };
    if matches!(trip, Some(Trip::Drop)) {
        return Ok(());
    }
    o.json(status, &v.to_string())
}

/// Offsets are bytes of output, as in a log file; the client mustn't care.
fn logs(o: &mut Out, state: &Mutex<State>, from: usize, follow: bool) -> std::io::Result<()> {
    o.head(200, "application/x-ndjson", "Transfer-Encoding: chunked")?;
    let (mut sent, mut at, mut pinged) = (0, 0, false);
    loop {
        let (new, end) = {
            let s = state.lock().unwrap();
            (s.output[sent..].to_vec(), s.end.clone())
        };
        sent += new.len();
        for (s, b) in new {
            at += b.len().max(1);
            if at > from {
                o.chunk(&json!({"o": at, "s": s, "d": base64::engine::general_purpose::STANDARD.encode(b)}))?;
            }
        }
        if !follow {
            return o.body(b"0\r\n\r\n");
        }
        if let Some(end) = end {
            let run = {
                let mut s = state.lock().unwrap();
                finish(&mut s.run, &end);
                s.run.clone()
            };
            o.chunk(&json!({"end": run}))?;
            return o.body(b"0\r\n\r\n");
        }
        if !pinged {
            o.chunk(&json!({"ping": 1}))?;
            pinged = true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
