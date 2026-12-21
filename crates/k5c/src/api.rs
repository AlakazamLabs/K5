//! The service's API: its calls, its runs and its refusals.

use crate::config::Config;
use crate::http::{self, Answer, Body, Fail, Lines, Send};
use crate::out;
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::time::{Duration, Instant};

/// How long an answer may take. An idle log stream pings every 15 s, so a
/// quieter one than this is dead too.
const QUIET: Duration = Duration::from_secs(45);
/// The service looks through the whole source before it answers.
const PUSH_QUIET: Duration = Duration::from_secs(180);

/// A log stream open this long has shown it's alive (an idle one pings
/// every 15 s): only then does a ping start the time to get back afresh.
const LIVE: Duration = Duration::from_secs(15);

/// How long a one-off read is tried again, and how long `run`, `logs
/// --follow` and `wait` try to get back to a service that went away.
pub const SHORT: Duration = Duration::from_secs(5);
pub const LONG: Duration = Duration::from_secs(600);

pub enum Error {
    /// Something on this computer, in our words.
    Local(String),
    /// The service couldn't be reached: no request went out.
    NotSent(String),
    /// The connection broke: the request may have arrived.
    Lost(String),
    /// The service said no, or said something that isn't an answer.
    Refused { status: u16, code: String, message: String, retry_after: Option<u64> },
    /// The job's output has nowhere to go.
    Output(std::io::Error),
}

impl Error {
    /// Worth trying again, for a call that may safely be made twice.
    fn passes(&self) -> bool {
        match self {
            Error::NotSent(_) | Error::Lost(_) => true,
            Error::Refused { status, code, .. } => code == "rate" || (*status >= 500 && code != "closed"),
            Error::Local(_) | Error::Output(_) => false,
        }
    }

    /// A push refused for now: the run still waits for its source, and the
    /// service takes it once there's room or it's open again.
    fn later(&self) -> bool {
        matches!(self, Error::Refused { code, .. } if ["source_quota", "no_space", "closed", "rate"].contains(&code.as_str()))
    }

    /// A refusal that says the run never got its source, so it can't start.
    pub fn no_source(&self) -> bool {
        self.later() || matches!(self, Error::Refused { code, .. } if ["token_bad", "account_held", "source_too_big"].contains(&code.as_str()))
    }

    /// How long a push that ended so is tried again, from its first end so.
    /// A run waits 15 minutes for its source.
    fn push_again_for(&self) -> Duration {
        if self.later() { LONG } else { Duration::from_secs(60) }
    }

    /// What to tell the person: the failure, and what they can do about it.
    pub fn lines(&self) -> Vec<String> {
        match self {
            Error::Local(m) => vec![m.clone()],
            Error::NotSent(m) => vec![format!("can't reach the service: {m}")],
            Error::Lost(m) => vec![format!("lost the service: {m}")],
            Error::Output(e) => vec![format!("can't write the job's output: {e}")],
            Error::Refused { status, code, message, retry_after } => {
                if code.is_empty() {
                    let why = if (300..400).contains(status) { "a redirect, which k5c never follows" } else { "no reason" };
                    return vec![format!("the service answered {status} with {why} (is K5C_URL right?)")];
                }
                let message = if message.is_empty() { String::new() } else { format!(": {message}") };
                let mut lines = vec![format!("refused ({code}){message}")];
                let hint = hint(code);
                let wait = retry_after.map(|s| format!("Try again in {}.", out::duration(s)));
                let advice: Vec<&str> = [hint, wait.as_deref().unwrap_or("")].into_iter().filter(|s| !s.is_empty()).collect();
                if !advice.is_empty() {
                    lines.push(advice.join(" "));
                }
                lines
            }
        }
    }
}

/// What to do about each code the service refuses with.
fn hint(code: &str) -> &'static str {
    match code {
        "token_bad" => "The token is unknown, expired or revoked: get a new one and set K5C_TOKEN (or ~/.config/k5c/token).",
        "cap_reached" => "The token's monthly spend cap is used up (k5c usage): ask its owner to raise it.",
        "token_scope" => "The token may not do this (k5c whoami shows what it may): ask its owner for one that can.",
        "size_too_big" => "Take a smaller --size (k5c whoami shows the token's largest).",
        "account_held" => "The account is on hold: its owner has to ask the service.",
        "not_found" => "This account has no such run (k5c list shows its newest).",
        "source_too_big" => "Push less: --push a subfolder, or leave files out with .gitignore (.k5cignore outside git).",
        "queue_full" => "The account's queue is full (k5c list): wait for a run to end, or cancel one.",
        "source_quota" => "The account's pushed folders that wait to run take up its share: wait for some to start, cancel some (k5c list), or push less.",
        "no_space" => "The service is short of disk space: try again in a few minutes.",
        "rate" => "Too many calls, or logs and pushes, at once: wait a little.",
        "closed" => "The service takes no runs right now.",
        "not_ready" => "The service can't start a machine right now: try again in a few minutes.",
        _ => "",
    }
}

/// The most runs the service gives at once.
const PAGE: usize = 200;

/// The most a list takes of the service's answers, in bytes and in pages. A
/// page is short only when its runs' commands are long, so a list of 1000
/// runs has far fewer pages than this.
const LIST_BYTES: usize = 32 << 20;
const LIST_PAGES: usize = 64;

/// The most of a failure's message a list shows.
pub const SHORT_MESSAGE: usize = 60;

/// What the client reads of a run. `raw` is all of it, for `--json`.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Run {
    pub id: String,
    pub state: String,
    pub outcome: Option<String>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub size: String,
    pub network: String,
    pub label: String,
    pub argv: Vec<String>,
    pub created_at: u64,
    pub ready_at: Option<u64>,
    pub ended_at: Option<u64>,
    pub billed_secs: u64,
    pub cost_microusd: u64,
    pub queue_position: Option<u64>,
    #[serde(skip)]
    pub raw: Value,
}

/// A run's id (`r_…`), fit to go into an address: never a `/`, a `?` or a
/// `..`, and never a token (`k5c_…`) a service sent back.
pub fn id_ok(id: &str) -> bool {
    id.len() > 2 && id.len() <= 64 && id.starts_with("r_") && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Run {
    pub fn from(v: Value) -> Result<Run, Error> {
        let run = Run::deserialize(&v).ok().filter(|r| id_ok(&r.id) && !r.state.is_empty());
        run.map(|r| Run { raw: v, ..r }).ok_or_else(|| odd("a run k5c can't read"))
    }

    pub fn ended(&self) -> bool {
        self.state == "ended"
    }

    /// The exit code k5c ends with for this run.
    pub fn code(&self) -> i32 {
        match self.outcome.as_deref() {
            Some("exit") => match (self.exit_code, self.signal) {
                // A process has no other codes: 256 would come out as 0.
                (Some(c @ 0..=255), _) => c,
                (None, Some(s @ 1..=127)) => 128 + s,
                _ => 125,
            },
            Some("timeout") => 124,
            // The kernel's kill, as a shell reports it.
            Some("oom") => 137,
            Some("cancelled") => 130,
            _ => 125,
        }
    }

    /// Did it fail on the service's side? Those ends are never billed. A
    /// guest can give any code as its reason, one of these too: what was
    /// billed tells.
    fn service_failed(&self) -> bool {
        let ours = ["service_closed", "service_restarted", "internal", "vm_start_failed", "no_boot"];
        self.billed_secs == 0 && self.reason.as_deref().is_some_and(|r| ours.contains(&r))
    }

    /// Did the VM end it? Its commands are root there and can end it any
    /// way they like, so the service bills it like any other end.
    fn vm_failed(&self) -> bool {
        let known = ["guest_lost", "guest_protocol", "output_too_big"];
        self.billed_secs > 0 || self.reason.as_deref().is_some_and(|r| known.contains(&r))
    }

    /// How it ended, or where it is.
    pub fn status(&self) -> String {
        self.status_with(self.message.as_deref().map(out::clean))
    }

    /// [`Run::status`] for a row of a list: the message's first line, at
    /// most [`SHORT_MESSAGE`] characters.
    pub fn status_short(&self) -> String {
        let m = self.message.as_deref().map(|m| out::clean(m.lines().next().unwrap_or("")));
        self.status_with(m.map(|m| if m.chars().count() > SHORT_MESSAGE { m.chars().take(SHORT_MESSAGE - 1).chain(['…']).collect() } else { m }))
    }

    fn status_with(&self, message: Option<String>) -> String {
        let why = [self.reason.as_deref().map(out::clean), message].into_iter().flatten().filter(|s| !s.is_empty());
        let why: Vec<String> = why.collect();
        let why = if why.is_empty() { String::new() } else { format!(" ({})", why.join(": ")) };
        match self.outcome.as_deref() {
            Some("exit") => match (self.exit_code, self.signal) {
                (Some(c), _) => format!("exit {c}"),
                (None, Some(s)) => format!("signal {s}"),
                (None, None) => "ended without an exit code".into(),
            },
            Some("timeout") => "timed out".into(),
            Some("oom") => "out of memory".into(),
            Some("cancelled") => "cancelled".into(),
            Some("failed") if self.service_failed() => format!("failed on the service's side{why}"),
            Some("failed") if self.vm_failed() => format!("failed in the VM{why}"),
            Some("failed") => format!("failed{why}"),
            Some(o) => format!("{}{why}", out::clean(o)),
            None => out::clean(&self.state),
        }
    }

    /// `exit 0 · 4m 12s · M · $0.0025 · r_7f3a…`
    pub fn summary(&self) -> String {
        let mut parts = vec![self.status()];
        if let (Some(a), Some(b)) = (self.ready_at, self.ended_at) {
            parts.push(out::duration(b.saturating_sub(a)));
        }
        if !self.size.is_empty() {
            parts.push(out::clean(&self.size).to_uppercase());
        }
        // A failure isn't free for being one.
        if self.outcome.as_deref() == Some("failed") && self.billed_secs > 0 {
            parts.push(format!("billed {}", out::duration(self.billed_secs)));
        }
        if self.cost_microusd > 0 {
            parts.push(out::money(self.cost_microusd));
        }
        parts.push(self.id.clone());
        parts.join(" · ")
    }
}

fn odd(what: &str) -> Error {
    Error::Local(format!("the service sent {what} (is this k5c too old?)"))
}

pub struct Client {
    cfg: Config,
}

impl Client {
    pub fn new(cfg: Config) -> Client {
        Client { cfg }
    }

    fn call(&self, method: &str, path: &str, send: Send, quiet: Duration) -> Result<Answer, Error> {
        let a = http::request(&self.cfg, method, path, send, quiet).map_err(|f| match f {
            Fail::Local(m) => Error::Local(m),
            Fail::NotSent(m) => Error::NotSent(m),
            Fail::Lost(m) => Error::Lost(m),
        })?;
        if (200..300).contains(&a.status) { Ok(a) } else { Err(refusal(a)) }
    }

    fn json(&self, method: &str, path: &str, send: Send, quiet: Duration) -> Result<Value, Error> {
        self.sized(method, path, send, quiet).map(|(v, _)| v)
    }

    /// An answer's JSON, and how many bytes it came in.
    fn sized(&self, method: &str, path: &str, send: Send, quiet: Duration) -> Result<(Value, usize), Error> {
        let mut a = self.call(method, path, send, quiet)?;
        let s = read_all(&mut a.body).map_err(|e| Error::Lost(e.to_string()))?;
        let v = serde_json::from_slice(&s).map_err(|_| odd("something that isn't JSON"))?;
        Ok((v, s.len()))
    }

    pub fn get(&self, path: &str) -> Result<Value, Error> {
        self.json("GET", path, Send::Nothing, QUIET)
    }

    pub fn run(&self, id: &str) -> Result<Run, Error> {
        Run::from(self.get(&format!("/v1/runs/{id}"))?)
    }

    /// The account's newest runs, at most `most`, as one answer: `runs`, and
    /// `more` as the last page has it (true too when this cut it). A page can
    /// hold fewer runs than were asked for, so the next is asked for while
    /// there are more.
    pub fn list(&self, most: usize) -> Result<Value, Error> {
        let unread = || odd("a list k5c can't read");
        let (mut all, mut seen) = (Vec::new(), HashSet::new());
        let (mut before, mut bytes) = (String::new(), 0);
        for _ in 0..LIST_PAGES {
            let path = format!("/v1/runs?limit={}{before}", (most - all.len()).min(PAGE));
            let (mut page, size) = retry(SHORT, || self.sized("GET", &path, Send::Nothing, QUIET))?;
            bytes += size;
            if bytes > LIST_BYTES {
                return Err(Error::Local(format!("these runs take more than {} MiB to list: ask for fewer with --limit", LIST_BYTES >> 20)));
            }
            let Some(Value::Array(mut runs)) = page.get_mut("runs").map(Value::take) else { return Err(unread()) };
            let cut = runs.len() > most - all.len();
            runs.truncate(most - all.len());
            for r in &runs {
                let id = r.get("id").and_then(Value::as_str).filter(|id| id_ok(id)).ok_or_else(unread)?;
                // Pages that come round again would never end.
                if !seen.insert(id.to_string()) {
                    return Err(odd("the same run twice in a list"));
                }
                before = format!("&before={id}");
            }
            let more = page.get("more").and_then(Value::as_bool).unwrap_or(false);
            if more && runs.is_empty() {
                return Err(odd("a list that goes on with no runs in it"));
            }
            all.append(&mut runs);
            if cut || !more || all.len() >= most {
                page["runs"] = Value::Array(all);
                if cut {
                    page["more"] = true.into();
                }
                return Ok(page);
            }
        }
        Err(odd("a list in too many pages"))
    }

    /// Asks for a run. Tried again only while no byte of it went out: one
    /// that may have arrived is never sent twice.
    pub fn create(&self, spec: &Value) -> Result<Run, Error> {
        let mut tries = Backoff::new(SHORT);
        loop {
            match self.json("POST", "/v1/runs", Send::Json(spec.to_string()), QUIET) {
                Err(Error::NotSent(_)) if tries.wait(None) => {}
                r => return Run::from(r?),
            }
        }
    }

    /// Asking twice to cancel is the same as once.
    pub fn cancel(&self, id: &str) -> Result<Run, Error> {
        let path = format!("/v1/runs/{id}/cancel");
        retry(SHORT, || Run::from(self.json("POST", &path, Send::Nothing, QUIET)?))
    }

    /// Sends the source. When the connection breaks, the run itself says
    /// whether it arrived, so it's only sent again while it's still wanted.
    /// So is one the service refuses for now.
    pub fn push(&self, id: &str, len: u64, write: http::BodyWriter) -> Result<Run, Error> {
        let path = format!("/v1/runs/{id}/source");
        // From the first failure of each kind: the push itself can take long.
        let (mut broken, mut refused) = (None, None);
        let mut again = false;
        loop {
            let e = match self.json("PUT", &path, Send::Tar(len, write), PUSH_QUIET) {
                Ok(v) => return Run::from(v),
                Err(e) => e,
            };
            let unsure = e.passes() || e.later() || (again && matches!(&e, Error::Refused { code, .. } if code == "run_state"));
            if !unsure {
                return Err(e);
            }
            again = true;
            let run = retry(LONG, || self.run(id))?;
            if run.state != "awaiting_source" {
                return Ok(run);
            }
            let tries = if e.later() { &mut refused } else { &mut broken };
            let tries = tries.get_or_insert_with(|| Backoff::new(e.push_again_for()));
            if e.later() && tries.n == 1 {
                out::say(&format!("{}; trying again for up to {}", e.lines()[0], out::duration(LONG.as_secs())));
            }
            if !tries.wait(e.after()) {
                return Err(e);
            }
        }
    }

    fn logs(&self, id: &str, from: u64, follow: bool) -> Result<Lines, Error> {
        let follow = if follow { "&follow=1" } else { "" };
        let path = format!("/v1/runs/{id}/logs?from={from}{follow}");
        Ok(Lines::new(self.call("GET", &path, Send::Nothing, QUIET)?.body))
    }

    /// Writes a run's output as it arrives. With `follow`, until the run has
    /// ended, which it returns. A broken connection goes on from the last
    /// offset: the offset moves only when its output is written, so nothing
    /// is lost and nothing comes twice.
    pub fn stream(&self, id: &str, follow: bool) -> Result<Option<Run>, Error> {
        self.stream_for(id, follow, if follow { LONG } else { SHORT }, LIVE)
    }

    /// [`Client::stream`], getting back to the service for `budget` since
    /// the stream last moved on (or last stayed up as a live one does): a
    /// service that only pings and hangs up isn't followed for ever. `live`
    /// is [`LIVE`], but for a test.
    fn stream_for(&self, id: &str, follow: bool, budget: Duration, live: Duration) -> Result<Option<Run>, Error> {
        let mut at = 0;
        let mut sys = Sys::default();
        let mut tries = Backoff::new(budget);
        loop {
            let answer = self.logs(id, at, follow);
            // From the answer on: a service that was slow to give one hasn't
            // shown that its stream stays up.
            let opened = Instant::now();
            let e = match answer {
                Err(e) => e,
                Ok(mut lines) => loop {
                    let l = match lines.next() {
                        Err(Fail::Lost(m)) => break Error::Lost(m),
                        Err(Fail::Local(m) | Fail::NotSent(m)) => return Err(Error::Local(m)),
                        Ok(None) if follow => break Error::Lost("the stream ended before the run did".into()),
                        Ok(None) => {
                            sys.end();
                            return Ok(None);
                        }
                        Ok(Some(l)) => l,
                    };
                    let stayed = opened.elapsed() >= live;
                    match Event::read(&l)? {
                        Event::Other => {}
                        Event::End(run) => {
                            sys.end();
                            return Ok(Some(*run));
                        }
                        // Offsets only grow: output from before what was
                        // shown would be shown twice.
                        Event::Data { next, bytes, .. } if next < at || (next == at && !bytes.is_empty()) => {
                            return Err(odd("output from before what k5c has shown"));
                        }
                        Event::Data { next, to, bytes } => {
                            match to {
                                To::Out => out::job_out(&bytes).map_err(Error::Output)?,
                                To::Err => out::job_err(&bytes).map_err(Error::Output)?,
                                To::Sys => sys.text(&bytes),
                            }
                            if next > at {
                                tries = Backoff::new(budget);
                            }
                            at = next;
                        }
                    }
                    if stayed {
                        tries = Backoff::new(budget);
                    }
                },
            };
            if !e.passes() {
                return Err(e);
            }
            if tries.n == 1 {
                out::say(&format!("{}; trying again", e.lines()[0]));
            }
            if !tries.wait(e.after()) {
                return Err(e);
            }
        }
    }
}

impl Error {
    fn after(&self) -> Option<u64> {
        match self {
            Error::Refused { retry_after, .. } => *retry_after,
            _ => None,
        }
    }
}

fn read_all(b: &mut Body) -> std::io::Result<Vec<u8>> {
    let mut s = Vec::new();
    b.take(16 << 20).read_to_end(&mut s)?;
    Ok(s)
}

fn refusal(mut a: Answer) -> Error {
    #[derive(Deserialize)]
    struct Doc {
        error: Inner,
    }
    #[derive(Deserialize)]
    struct Inner {
        code: String,
        #[serde(default)]
        message: String,
        retry_after_secs: Option<u64>,
    }
    // A redirect's body is nobody's refusal.
    let doc = if a.status >= 400 { read_all(&mut a.body).ok() } else { None };
    let doc: Option<Doc> = doc.and_then(|s| serde_json::from_slice(&s).ok());
    let (code, message, retry_after) =
        doc.map(|d| (out::clean(&d.error.code), out::clean(&d.error.message), d.error.retry_after_secs)).unwrap_or_default();
    Error::Refused { status: a.status, code, message, retry_after }
}

enum To {
    Out,
    Err,
    Sys,
}

enum Event {
    Data { next: u64, to: To, bytes: Vec<u8> },
    End(Box<Run>),
    /// A ping, or a kind from a later version.
    Other,
}

impl Event {
    fn read(line: &[u8]) -> Result<Event, Error> {
        use base64::Engine;
        let unread = || odd("a log line k5c can't read");
        let mut v: Value = serde_json::from_slice(line).map_err(|_| unread())?;
        if let Some(run) = v.get_mut("end") {
            return Ok(Event::End(Box::new(Run::from(run.take())?)));
        }
        let Some(next) = v.get("o") else { return Ok(Event::Other) };
        let next = next.as_u64().ok_or_else(unread)?;
        let to = match v["s"].as_str() {
            Some("out") => To::Out,
            Some("err") => To::Err,
            Some("sys") => To::Sys,
            _ => return Err(unread()),
        };
        let d = v["d"].as_str().ok_or_else(unread)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(d).map_err(|_| unread())?;
        Ok(Event::Data { next, to, bytes })
    }
}

/// The longest line of the service's own words: past it, what came is shown
/// as a line, so a line that never ends can't fill the memory.
const SYS_MAX: usize = 64 << 10;

/// The service's own words in the log, shown as lines of ours.
#[derive(Default)]
struct Sys(Vec<u8>);

impl Sys {
    fn text(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
        let mut at = 0;
        loop {
            let rest = &self.0[at..];
            let (end, skip) = match rest.iter().take(SYS_MAX + 1).position(|c| *c == b'\n') {
                Some(i) => (i, 1),
                None if rest.len() > SYS_MAX => (SYS_MAX, 0),
                None => break,
            };
            out::say(&out::clean(String::from_utf8_lossy(&rest[..end]).as_ref()));
            at += end + skip;
        }
        self.0.drain(..at);
    }

    fn end(&mut self) {
        if !self.0.is_empty() {
            self.text(b"\n");
        }
    }
}

/// Waits between tries: 0.2 s, doubling up to 10 s, for `budget` in all.
pub struct Backoff {
    until: Instant,
    /// Which try comes after this wait, from 1.
    n: u32,
}

impl Backoff {
    pub fn new(budget: Duration) -> Backoff {
        Backoff { until: Instant::now() + budget, n: 1 }
    }

    /// Sleeps before the next try (at least `after` seconds, when the
    /// service asked for them). False when the time is up.
    pub fn wait(&mut self, after: Option<u64>) -> bool {
        let own = Duration::from_millis(200 << (self.n - 1).min(6)).min(Duration::from_secs(10));
        let d = own.max(Duration::from_secs(after.unwrap_or(0).min(86_400)));
        self.n += 1;
        if Instant::now() + d > self.until {
            return false;
        }
        std::thread::sleep(d);
        true
    }
}

/// `f` until it works, for a call that may safely be made twice. A long
/// try says that it's still trying.
pub fn retry<T>(budget: Duration, mut f: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
    let mut tries = Backoff::new(budget);
    loop {
        match f() {
            Err(e) if e.passes() => {
                if tries.n == 1 && budget == LONG {
                    out::say(&format!("{}; trying again", e.lines()[0]));
                }
                if !tries.wait(e.after()) {
                    return Err(e);
                }
            }
            r => return r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(v: Value) -> Run {
        let mut all = json!({"id": "r_00112233aabbccdd", "state": "ended", "size": "m"});
        all.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        Run::from(all).ok().unwrap()
    }

    #[test]
    fn exit_codes_are_the_contracts() {
        for (v, code, words) in [
            (json!({"outcome": "exit", "exit_code": 0}), 0, "exit 0"),
            (json!({"outcome": "exit", "exit_code": 3}), 3, "exit 3"),
            (json!({"outcome": "exit", "signal": 15}), 143, "signal 15"),
            (json!({"outcome": "exit"}), 125, "ended without an exit code"),
            (json!({"outcome": "exit", "exit_code": 256}), 125, "exit 256"),
            (json!({"outcome": "exit", "signal": i32::MAX}), 125, "signal 2147483647"),
            (json!({"outcome": "timeout"}), 124, "timed out"),
            (json!({"outcome": "oom"}), 137, "out of memory"),
            (json!({"outcome": "cancelled"}), 130, "cancelled"),
            (json!({"outcome": "failed", "reason": "no_boot", "message": "x\u{1b}y"}), 125, "failed on the service's side (no_boot: xy)"),
            (json!({"outcome": "failed", "reason": "service_closed"}), 125, "failed on the service's side (service_closed)"),
            (json!({"outcome": "failed", "reason": "service_restarted"}), 125, "failed on the service's side (service_restarted)"),
            (json!({"outcome": "failed", "reason": "internal"}), 125, "failed on the service's side (internal)"),
            (json!({"outcome": "failed", "reason": "vm_start_failed"}), 125, "failed on the service's side (vm_start_failed)"),
            (json!({"outcome": "failed", "reason": "guest_lost", "billed_secs": 60}), 125, "failed in the VM (guest_lost)"),
            (json!({"outcome": "failed", "reason": "guest_protocol", "billed_secs": 60}), 125, "failed in the VM (guest_protocol)"),
            (json!({"outcome": "failed", "reason": "output_too_big", "billed_secs": 60}), 125, "failed in the VM (output_too_big)"),
            (json!({"outcome": "failed", "reason": "source_bad", "billed_secs": 60}), 125, "failed in the VM (source_bad)"),
            // Never Ready, so not billed; and the guest calling itself us.
            (json!({"outcome": "failed", "reason": "guest_lost"}), 125, "failed in the VM (guest_lost)"),
            (json!({"outcome": "failed", "reason": "internal", "billed_secs": 60}), 125, "failed in the VM (internal)"),
            // Nobody's, as far as this k5c knows.
            (json!({"outcome": "failed", "reason": "source_bad"}), 125, "failed (source_bad)"),
            (json!({"outcome": "failed"}), 125, "failed"),
            (json!({"outcome": "later"}), 125, "later"),
            (json!({}), 125, "ended"),
        ] {
            let r = run(v.clone());
            assert_eq!((r.code(), r.status().as_str()), (code, words), "{v}");
        }
    }

    #[test]
    fn the_last_line() {
        let r = run(json!({"outcome": "exit", "exit_code": 0, "ready_at": 100, "ended_at": 352, "cost_microusd": 2500}));
        assert_eq!(r.summary(), "exit 0 · 4m 12s · M · $0.0025 · r_00112233aabbccdd");
        let r = run(json!({"outcome": "failed", "cost_microusd": 0, "ended_at": 5}));
        assert_eq!(r.summary(), "failed · M · r_00112233aabbccdd");
        let r = run(json!({"outcome": "failed", "reason": "guest_lost", "ready_at": 100, "ended_at": 105, "billed_secs": 60, "cost_microusd": 600}));
        assert_eq!(r.summary(), "failed in the VM (guest_lost) · 5s · M · billed 1m 0s · $0.0006 · r_00112233aabbccdd");
    }

    #[test]
    fn an_id_from_the_service_cant_change_the_address() {
        for id in ["", "r_", "../me", "r_1?x", "r_1/cancel", "r 1", "r_1\r\n", "k5c_tok1_s3cretS3CRETs3cret", "x_1"] {
            assert!(Run::from(json!({"id": id, "state": "queued"})).is_err(), "{id:?}");
        }
    }

    #[test]
    fn the_services_words_are_kept_a_line_at_most() {
        let mut s = Sys::default();
        s.text(&vec![b'a'; 3 * SYS_MAX + 10]);
        assert_eq!(s.0.len(), 10, "whole lines' worth went out");
        s.text(b"b\nc");
        assert_eq!(s.0, b"c");
        s.text(&vec![b'd'; SYS_MAX - 1]);
        assert_eq!(s.0.len(), SYS_MAX, "a line of 64 KiB waits for its end");
        s.text(b"d");
        assert_eq!(s.0.len(), 1);
        s.text(b"\n");
        assert!(s.0.is_empty());
    }

    /// A service on loopback that answers every request with `body`, after
    /// a while.
    fn service(body: &'static str, after: Duration) -> Client {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                std::thread::spawn(move || {
                    use std::io::Write;
                    let _ = c.read(&mut [0u8; 4096]);
                    std::thread::sleep(after);
                    let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                });
            }
        });
        let url = crate::config::Url::Loopback { host: "127.0.0.1".into(), port };
        let token = crate::config::Token::parse("k5c_t_testtesttest", "test").ok().unwrap();
        Client::new(Config { url, token })
    }

    #[test]
    fn a_service_that_only_pings_and_hangs_up_isnt_followed_for_ever() {
        // At once, and slow to answer: longer than a stream has to stay up.
        for (after, live) in [(Duration::ZERO, LIVE), (Duration::from_millis(400), Duration::from_millis(300))] {
            let c = service("{\"ping\":1}\n", after);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || tx.send(c.stream_for("r_00112233aabbccdd", true, Duration::from_secs(2), live).err().map(|e| e.lines())));
            let e = rx.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("still following after 20 s ({after:?})")).expect("an error");
            assert!(e[0].starts_with("lost the service"), "{e:?}");
        }
    }

    #[test]
    fn how_long_a_push_is_tried_again() {
        let r = |status, code: &str| Error::Refused { status, code: code.into(), message: String::new(), retry_after: Some(60) };
        for e in [r(429, "source_quota"), r(503, "no_space"), r(503, "closed"), r(429, "rate")] {
            // The service asks for 60 s: the time has to hold that wait.
            assert!(e.push_again_for() > Duration::from_secs(120) && e.push_again_for() < Duration::from_secs(900) && e.no_source());
        }
        assert!(!r(401, "token_bad").later() && !r(403, "account_held").later() && !Error::Lost(String::new()).later());
        assert!(r(401, "token_bad").no_source() && r(403, "account_held").no_source() && !Error::Lost(String::new()).no_source());
    }

    #[test]
    fn what_is_tried_again() {
        let r = |status, code: &str| Error::Refused { status, code: code.into(), message: String::new(), retry_after: None };
        assert!(Error::Lost(String::new()).passes() && r(429, "rate").passes() && r(502, "").passes() && r(503, "not_ready").passes());
        assert!(!r(503, "closed").passes() && !r(429, "queue_full").passes() && !r(401, "token_bad").passes() && !r(302, "").passes());
        let mut b = Backoff::new(Duration::ZERO);
        assert!(!b.wait(None), "no time left, no wait");
        assert!(!Backoff::new(LONG).wait(Some(u64::MAX)));
    }
}
