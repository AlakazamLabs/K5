//! A small fake of the daemon's side of the link, for the unit tests: a
//! Unix socket served by a thread, answering `/pane/*` from scripts the
//! test sets, and recording what the pane sent.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

#[derive(Default)]
pub struct FakeState {
    /// Hello bodies received.
    pub hellos: Vec<Value>,
    /// The secret header of every request after hello.
    pub secrets: Vec<String>,
    /// Scripted hello answers (status, body), used before the default 200.
    pub hello_script: VecDeque<(u16, String)>,
    /// Scripted events answers, used before the default.
    pub events_script: VecDeque<(u16, String)>,
    /// Every element stored, in arrival order: (seq, the element).
    pub stored: Vec<(u64, Value)>,
    /// Batch sizes received.
    pub batches: Vec<usize>,
    pub last_stored_seq: u64,
    /// The `next_command_seq` hello hands out.
    pub next_command_seq: u64,
    /// Command replies to serve, one per poll, whatever `from` says.
    pub serve: VecDeque<Vec<Value>>,
    /// Every poll's `from`.
    pub polls: Vec<u64>,
    pub acks: Vec<Value>,
    /// Scripted ack answers.
    pub ack_script: VecDeque<(u16, String)>,
    /// Down: accept and hang up at once (the daemon is gone).
    pub down: bool,
    /// Any request at all, by path.
    pub requests: Vec<String>,
    /// Answer every request with this (a daemon that only says 503).
    pub all: Option<(u16, String)>,
}

pub struct FakeDaemon {
    pub path: PathBuf,
    pub state: Arc<Mutex<FakeState>>,
    stop: Arc<AtomicBool>,
}

pub fn launch_json() -> Value {
    json!({
        "harness": "stub", "protocol_argv": ["true"], "raw_argv": ["true"],
        "approval_mode": "never", "profile": {"no_response_timeout_secs": 30}
    })
}

pub fn hello_ok(last_stored_seq: u64, next_command_seq: u64, restart_requested: bool) -> String {
    json!({
        "contract_version": 1, "restart_requested": restart_requested,
        "last_stored_seq": last_stored_seq, "next_command_seq": next_command_seq,
        "settings": {"trace_enabled": false}, "launch": launch_json()
    })
    .to_string()
}

pub fn link_error(kind: &str, message: &str) -> String {
    let mut v = json!({"error_kind": kind, "message": message});
    if kind == "not_ready" {
        v["retry_after_ms"] = json!(20);
    }
    v.to_string()
}

impl FakeDaemon {
    pub fn start(name: &str) -> FakeDaemon {
        let path = std::env::temp_dir().join(format!("k5a-fake-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).expect("bind the fake daemon");
        listener.set_nonblocking(true).expect("nonblocking");
        let state = Arc::new(Mutex::new(FakeState { next_command_seq: 1, ..FakeState::default() }));
        let stop = Arc::new(AtomicBool::new(false));
        let (st, sp) = (Arc::clone(&state), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !sp.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((s, _)) => {
                        // macOS hands an accepted socket the listener's
                        // non-blocking flag (Linux doesn't): reads here block.
                        let _ = s.set_nonblocking(false);
                        let st = Arc::clone(&st);
                        std::thread::spawn(move || serve(s, st));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        FakeDaemon { path, state, stop }
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut FakeState) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }

    /// Wait until `f` holds, at most `within`; panics with `what` if not.
    pub fn wait_for(&self, within: Duration, what: &str, f: impl Fn(&FakeState) -> bool) {
        let t = Instant::now();
        while !f(&self.state.lock().unwrap()) {
            assert!(t.elapsed() < within, "the fake daemon never saw: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.path);
    }
}

fn read_request(s: &mut UnixStream) -> Option<(String, String, Vec<u8>)> {
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut buf = Vec::new();
    let mut b = [0u8; 8192];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
            let len: usize = head
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse().unwrap_or(0)))
                .unwrap_or(0);
            while buf.len() < pos + 4 + len {
                let n = s.read(&mut b).ok()?;
                if n == 0 {
                    return None;
                }
                buf.extend_from_slice(&b[..n]);
            }
            let target = head.lines().next()?.split_whitespace().nth(1)?.to_owned();
            return Some((head, target, buf[pos + 4..pos + 4 + len].to_vec()));
        }
        let n = s.read(&mut b).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&b[..n]);
    }
}

fn reply(s: &mut UnixStream, status: u16, body: &str) {
    let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
}

fn serve(mut s: UnixStream, st: Arc<Mutex<FakeState>>) {
    if st.lock().unwrap().down {
        return;
    }
    let Some((head, target, body)) = read_request(&mut s) else { return };
    if st.lock().unwrap().down {
        return;
    }
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    let secret = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(k5_agent_link::LINK_SECRET_HEADER)).map(|(_, v)| v.trim().to_owned()));
    let mut g = st.lock().unwrap();
    g.requests.push(path.to_owned());
    if let Some((status, body)) = g.all.clone() {
        drop(g);
        return reply(&mut s, status, &body);
    }
    if let Some(sec) = secret {
        g.secrets.push(sec);
    }
    match path {
        "/pane/hello" => {
            g.hellos.push(serde_json::from_slice(&body).unwrap_or(Value::Null));
            let (status, b) = g.hello_script.pop_front().unwrap_or_else(|| (200, hello_ok(g.last_stored_seq, g.next_command_seq, false)));
            drop(g);
            reply(&mut s, status, &b);
        }
        "/pane/events" => {
            if let Some((status, b)) = g.events_script.pop_front() {
                drop(g);
                return reply(&mut s, status, &b);
            }
            let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let events = req["events"].as_array().cloned().unwrap_or_default();
            g.batches.push(events.len());
            for e in events {
                let seq = e["seq"].as_u64().unwrap_or(0);
                if seq > g.last_stored_seq {
                    g.last_stored_seq = seq;
                    g.stored.push((seq, e));
                }
            }
            let b = json!({"stored_through": g.last_stored_seq, "rejected": []}).to_string();
            drop(g);
            reply(&mut s, 200, &b);
        }
        "/pane/commands" => {
            let from = query.split('&').find_map(|kv| kv.strip_prefix("from=")).and_then(|v| v.parse().ok()).unwrap_or(0);
            g.polls.push(from);
            let cmds = g.serve.pop_front();
            drop(g);
            let cmds = match cmds {
                Some(c) => c,
                None => {
                    std::thread::sleep(Duration::from_millis(50));
                    vec![]
                }
            };
            reply(&mut s, 200, &json!({ "commands": cmds }).to_string());
        }
        "/pane/ack" => {
            g.acks.push(serde_json::from_slice(&body).unwrap_or(Value::Null));
            let (status, b) = g.ack_script.pop_front().unwrap_or((204, String::new()));
            drop(g);
            reply(&mut s, status, &b);
        }
        _ => {
            drop(g);
            reply(&mut s, 404, "{}");
        }
    }
}
