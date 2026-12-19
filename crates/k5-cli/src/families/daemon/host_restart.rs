//! `k5 daemon host-restart [status] [--wait <seconds>] [--anyway]` (0.47.6),
//! as the shell's `cmd_daemon_host_restart` (`cli/src/daemon.sh`) answers
//! it: `status` is one `cli_request /cli/daemon/host-restart`; the bare verb
//! is `cli_post_json` of `{drainSeconds, anyway}`, then the same GET every
//! two seconds until the run has ended (at most the drain and three
//! minutes), then what the run did. The lines and exit codes are the
//! shell's Python's; a call that fails in transport ends as the shell's
//! does, with curl's exit code (the poll's own failures are retried).

use crate::exit::Exit;
use crate::families::connections::held;
use crate::out;
use crate::out::json::Value;
use crate::out::pylib::json::loads;
use crate::out::py;
use crate::transport::{Call, Channel, Client, Error};
use k2_client::brand::{CLI_NAME as CLI, PRODUCT_NAME as PRODUCT};
use std::time::{Duration, Instant};

pub const ROUTE: &str = "/cli/daemon/host-restart";

/// The words after `daemon host-restart`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Status,
    Restart { wait: u64, anyway: bool },
    /// A word it doesn't take: the line, exit 2, nothing sent.
    Usage(String),
}

/// The usage line.
pub fn usage_line() -> String {
    format!("Usage: {CLI} daemon host-restart [status] [--wait <seconds>] [--anyway]")
}

const WAIT_RANGE: &str = "Error: --wait takes a whole number of seconds from 0 to 90";

/// The shell's loop over the words, then its checks of `--wait`.
pub fn parse(rest: &[&str]) -> Ask {
    let (mut status, mut wait, mut anyway) = (false, "30".to_string(), false);
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "status" => status = true,
            "--anyway" => anyway = true,
            "--wait" => {
                let Some(v) = rest.get(i + 1) else {
                    return Ask::Usage("Error: --wait takes a number of seconds".into());
                };
                wait = v.to_string();
                i += 1;
            }
            _ => return Ask::Usage(usage_line()),
        }
        i += 1;
    }
    if wait.is_empty() || !wait.bytes().all(|b| b.is_ascii_digit()) || wait.len() > 2 {
        return Ask::Usage(WAIT_RANGE.into());
    }
    let n: u64 = wait.parse().unwrap_or(u64::MAX);
    if n > 90 {
        return Ask::Usage(WAIT_RANGE.into());
    }
    if status {
        Ask::Status
    } else {
        Ask::Restart { wait: n, anyway }
    }
}

/// What a reader prints, and its exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub out: Vec<String>,
    pub err: Vec<String>,
    pub exit: Exit,
}

impl Said {
    fn ok(out: Vec<String>) -> Said {
        Said { out, err: Vec::new(), exit: Exit::Ok }
    }
    fn err(line: String, exit: Exit) -> Said {
        Said { out: Vec::new(), err: vec![line], exit }
    }
    fn print(&self) -> Exit {
        for l in &self.out {
            if let Err(e) = out::stdout_line(l) {
                return out::after_stdout_error(&e);
            }
        }
        for l in &self.err {
            out::stderr_line(l);
        }
        self.exit
    }
}

fn no_answer() -> Said {
    Said::err(format!("Error: the {PRODUCT} daemon gave no usable answer"), Exit::Error)
}

fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => pairs.iter().find(|(k, _)| k.as_str() == Some(key)).map(|(_, v)| v),
        _ => None,
    }
}

/// `d.get(key)`, truthy.
fn truthy_field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    field(v, key).filter(|x| py::truthy(x))
}

/// `int(x or 0)` for the whole numbers the daemon sends.
fn int_of(v: &Value, key: &str) -> i64 {
    match truthy_field(v, key) {
        Some(Value::Int(s)) => s.parse().unwrap_or(0),
        Some(Value::Float(f)) => *f as i64,
        Some(Value::Bool(true)) => 1,
        _ => 0,
    }
}

/// `len(x or [])`.
fn len_of(v: &Value, key: &str) -> usize {
    match truthy_field(v, key) {
        Some(Value::Array(a)) => a.len(),
        Some(Value::Object(o)) => o.len(),
        Some(Value::Str(t)) => t.code_points().len(),
        _ => 0,
    }
}

fn parsed(raw: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(raw);
    let text = if text.is_empty() { "null" } else { text.as_ref() };
    loads(text).ok().filter(|d| matches!(d, Value::Object(_)))
}

/// An `error` in the answer: its hint (or code), exit 3 for a refusal.
fn refusal(d: &Value) -> Option<Said> {
    let e = truthy_field(d, "error")?;
    let (text, refused) = match e {
        Value::Object(_) => {
            let hint = truthy_field(e, "hint").or_else(|| field(e, "code")).map(py::str_of).unwrap_or_else(|| "None".into());
            let code = field(e, "code").and_then(|c| match c {
                Value::Str(t) => t.as_str().map(str::to_string),
                _ => None,
            });
            (hint, matches!(code.as_deref(), Some("owner_only" | "unauthorized")))
        }
        other => (py::str_of(other), false),
    };
    Some(Said::err(format!("Error: {text}"), if refused { Exit::Refused } else { Exit::Error }))
}

/// `_daemon_host_status_py`.
pub fn status_reader(raw: &[u8]) -> Said {
    let Some(d) = parsed(raw) else { return no_answer() };
    if let Some(r) = refusal(&d) {
        return r;
    }
    let origin = truthy_field(&d, "origin").map(py::str_of).unwrap_or_else(|| "unknown".into());
    let mut out = vec![if matches!(field(&d, "restartNeeded"), Some(Value::Bool(true))) {
        format!("Terminal host: started by another app ({origin}). Agents can't get Accessibility or Screen Recording until it restarts: {CLI} daemon host-restart")
    } else if origin == "same_app" {
        "Terminal host: started by this app.".into()
    } else if origin == "no_host" {
        "Terminal host: not running (the next agent starts it).".into()
    } else {
        format!("Terminal host: nothing to fix ({origin}).")
    }];
    match field(&d, "agentsAccessibility") {
        Some(Value::Bool(true)) => out.push("Agents' Accessibility: allowed.".into()),
        Some(Value::Bool(false)) => out.push(format!(
            "Agents' Accessibility: not allowed. In System Settings \u{2192} Privacy & Security \u{2192} Accessibility, turn on {PRODUCT} Daemon."
        )),
        _ => {}
    }
    if let Some(run) = field(&d, "run").filter(|r| matches!(r, Value::Object(_))) {
        if let Some(state) = truthy_field(run, "state") {
            out.push(format!(
                "Last restart: {} ({} main agent(s) resumed, {} session(s) ended).",
                py::str_of(state),
                len_of(run, "resumed"),
                int_of(run, "sessionsEnded")
            ));
            if let Some(Value::Array(ws)) = truthy_field(run, "warnings") {
                for w in ws {
                    out.push(format!("Note: {}", py::str_of(w)));
                }
            }
        }
    }
    Said::ok(out)
}

/// The POST's Python: `None` when the run started (its line printed).
/// `Some(Said)` otherwise, with `Exit::Ok` for `not_needed`.
pub fn start_reader(raw: &[u8]) -> (Said, bool) {
    let Some(d) = parsed(raw) else { return (no_answer(), false) };
    if let Some(Value::Object(_)) = field(&d, "error") {
        let e = field(&d, "error").expect("checked");
        if matches!(field(e, "code"), Some(Value::Str(t)) if t.as_str() == Some("not_needed")) {
            return (Said::ok(vec!["Nothing to fix: this app started the terminal host. --anyway restarts it all the same.".into()]), false);
        }
    }
    if let Some(r) = refusal(&d) {
        return (r, false);
    }
    if !matches!(field(&d, "started"), Some(Value::Bool(true))) {
        return (no_answer(), false);
    }
    let drain = field(&d, "drainSeconds").map(py::str_of).unwrap_or_else(|| "None".into());
    (
        Said::ok(vec![format!(
            "Restarting the terminal host. Agents get up to {drain} s to finish their turn; then every agent and terminal tab ends."
        )]),
        true,
    )
}

/// The poll's question: has the run ended? (`None`: no usable answer.)
pub fn ended(raw: &[u8]) -> Option<bool> {
    let d = parsed(raw)?;
    Some(!truthy_field(&d, "running").is_some())
}

/// `_daemon_host_done_py`.
pub fn done_reader(raw: &[u8]) -> Said {
    let Some(d) = parsed(raw) else { return no_answer() };
    let Some(run) = field(&d, "run").filter(|r| matches!(r, Value::Object(_))) else { return no_answer() };
    if matches!(field(run, "state"), Some(Value::Str(t)) if t.as_str() == Some("failed")) {
        let e = truthy_field(run, "error").map(py::str_of).unwrap_or_else(|| "the restart failed".into());
        return Said::err(format!("Error: {e}"), Exit::Error);
    }
    let pid = truthy_field(run, "newPtydPid").map(py::str_of).unwrap_or_else(|| "?".into());
    let mut out = vec![format!(
        "Done. The new terminal host is pid {pid}. {} main agent(s) resumed their conversation.",
        len_of(run, "resumed")
    )];
    let cut = int_of(run, "cutMidTurn");
    if cut != 0 {
        out.push(format!("{cut} turn(s) were cut; those agents resume the conversation, not the turn."));
    }
    let later = int_of(run, "leftForLater");
    if later != 0 {
        out.push(format!("{later} other session(s) come back when their tab opens or their heartbeat fires."));
    }
    if let Some(Value::Array(fails)) = truthy_field(run, "resumeFailed") {
        for f in fails {
            if let Value::Array(pair) = f {
                if pair.len() == 2 {
                    out.push(format!("Not resumed: {}: {}", py::str_of(&pair[0]), py::str_of(&pair[1])));
                }
            }
        }
    }
    if let Some(Value::Array(ws)) = truthy_field(run, "warnings") {
        for w in ws {
            out.push(format!("Note: {}", py::str_of(w)));
        }
    }
    Said::ok(out)
}

/// One call; `Err(exit)` when the daemon couldn't be reached.
fn call(client: &mut Client, how: Call<'_>, closing: &mut crate::prelude::Closing) -> Result<Vec<u8>, Exit> {
    let passport = client.passport().is_some();
    match client.call(Channel::Tcp, ROUTE, how) {
        Ok(r) => {
            closing.answer(&r, passport);
            Ok(held(&r.body))
        }
        Err(e @ Error::NoAnswer(_)) => {
            out::stderr_line(&e.to_string());
            Err(Exit::Error)
        }
        // The shell's `resp=$(cli_…)` under `set -e`: curl's own exit code
        // (7 refused, 56 reset, …).
        Err(e) => Err(Exit::from_curl(e.curl_code())),
    }
}

/// The verb.
pub fn run(s: &crate::daemon::Settings, client: &mut Client, ask: Ask) -> Exit {
    if !matches!(ask, Ask::Usage(_)) {
        if let Some(stop) = super::life::only_here(s, "host-restart") {
            return stop;
        }
        if !crate::owner_host::hear(s, client) {
            return Exit::Error;
        }
    }
    let mut closing = crate::prelude::Closing::default();
    let exit = match ask {
        Ask::Usage(line) => {
            out::stderr_line(&line);
            return Exit::Usage;
        }
        Ask::Status => match call(client, Call::Request(&[]), &mut closing) {
            Ok(b) => status_reader(&b).print(),
            Err(e) => e,
        },
        Ask::Restart { wait, anyway } => restart(client, wait, anyway, &mut closing),
    };
    closing.flush(client, exit);
    exit
}

fn restart(client: &mut Client, wait: u64, anyway: bool, closing: &mut crate::prelude::Closing) -> Exit {
    let body = format!("{{\"drainSeconds\":{wait},\"anyway\":{anyway}}}");
    let resp = match call(client, Call::PostJson(body.as_bytes()), closing) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let (said, started) = start_reader(&resp);
    let exit = said.print();
    if !started || exit != Exit::Ok {
        return exit;
    }
    let limit = Duration::from_secs(wait + 180);
    let t = Instant::now();
    loop {
        let resp = match client.call(Channel::Tcp, ROUTE, Call::Request(&[])) {
            Ok(r) => held(&r.body),
            Err(_) => Vec::new(),
        };
        if ended(&resp) == Some(true) {
            return done_reader(&resp).print();
        }
        if t.elapsed() >= limit {
            out::stderr_line(&format!("Error: no word on the restart after {} s ({CLI} daemon host-restart status)", wait + 180));
            return Exit::Error;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_as_the_shell_reads_them() {
        assert_eq!(parse(&[]), Ask::Restart { wait: 30, anyway: false });
        assert_eq!(parse(&["status"]), Ask::Status);
        assert_eq!(parse(&["--wait", "0", "--anyway"]), Ask::Restart { wait: 0, anyway: true });
        assert_eq!(parse(&["--wait", "07"]), Ask::Restart { wait: 7, anyway: false }, "base 10, as $((10#$wait))");
        assert_eq!(parse(&["--wait", "90"]), Ask::Restart { wait: 90, anyway: false });
        for bad in [&["--wait", "91"][..], &["--wait", "abc"], &["--wait", "-1"], &["--wait", ""], &["--wait", "100"]] {
            assert_eq!(parse(bad), Ask::Usage(WAIT_RANGE.into()), "{bad:?}");
        }
        assert_eq!(parse(&["--wait"]), Ask::Usage("Error: --wait takes a number of seconds".into()));
        assert_eq!(parse(&["now"]), Ask::Usage(usage_line()));
    }

    #[test]
    fn the_status_lines() {
        let s = status_reader(br#"{"restartNeeded":true,"origin":"before_switch","agentsAccessibility":false,"run":{"state":"done","resumed":["a","b"],"sessionsEnded":5}}"#);
        assert_eq!(s.exit, Exit::Ok);
        assert_eq!(s.out.len(), 3, "{s:?}");
        assert!(s.out[0].starts_with("Terminal host: started by another app (before_switch)."), "{s:?}");
        assert!(s.out[1].starts_with("Agents' Accessibility: not allowed."), "{s:?}");
        assert_eq!(s.out[2], "Last restart: done (2 main agent(s) resumed, 5 session(s) ended).");
        let s = status_reader(br#"{"origin":"no_host","agentsAccessibility":null}"#);
        assert_eq!(s.out, vec!["Terminal host: not running (the next agent starts it).".to_string()]);
        let s = status_reader(br#"{"error":{"code":"owner_only","hint":"a person"}}"#);
        assert_eq!((s.exit, s.err.clone()), (Exit::Refused, vec!["Error: a person".to_string()]));
        assert_eq!(status_reader(b"nope").exit, Exit::Error);
    }

    #[test]
    fn the_start_and_the_end() {
        let (s, started) = start_reader(br#"{"started":true,"drainSeconds":30}"#);
        assert!(started);
        assert!(s.out[0].contains("up to 30 s"), "{s:?}");
        let (s, started) = start_reader(br#"{"error":{"code":"not_needed","hint":"x"}}"#);
        assert!(!started);
        assert_eq!(s.exit, Exit::Ok);
        let (s, _) = start_reader(br#"{"error":{"code":"already_running","hint":"under way"}}"#);
        assert_eq!((s.exit, s.err.clone()), (Exit::Error, vec!["Error: under way".to_string()]));
        assert_eq!(ended(br#"{"running":true}"#), Some(false));
        assert_eq!(ended(br#"{"running":false}"#), Some(true));
        assert_eq!(ended(b""), None);
        let s = done_reader(br#"{"run":{"state":"done","newPtydPid":4321,"resumed":["p1"],"cutMidTurn":1,"leftForLater":2,"resumeFailed":[["p9","gone"]],"warnings":["listener not held"]}}"#);
        assert_eq!(s.out.len(), 5, "{s:?}");
        assert_eq!(s.out[3], "Not resumed: p9: gone");
        assert_eq!(s.out[4], "Note: listener not held");
        let s = done_reader(br#"{"run":{"state":"failed","error":"still running"}}"#);
        assert_eq!((s.exit, s.err.clone()), (Exit::Error, vec!["Error: still running".to_string()]));
    }
}
