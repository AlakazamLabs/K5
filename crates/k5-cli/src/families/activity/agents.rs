//! `k5 activity --agent <name> | --all [--today | --since <time>]
//! [--limit N] [--json]`: all one agent did, or every agent, as the shell's
//! `cmd_activity_agents` (`cli/src/activity.sh`) asks and
//! `_activity_agents_read` prints it.
//!
//! The words, as the shell's loop reads them, each refusal exit 2 with
//! nothing sent. Then `cli_request /cli/agent-activity` over TCP on the left
//! of a pipe into the reader ([`reader`]), the query's words in the shell's
//! order. The session's passport is the only credential a session sends.

use super::super::msg::py::{self, dumps_indent, Printed};
use super::super::{get, pipefail, request_piped_tcp, Shown};
use crate::exit::Exit;
use crate::out::json::{Text, Value};
use crate::out::py::str_of;
use crate::prelude::Closing;
use crate::transport::encode::quote;
use crate::transport::Client;
use k2_client::brand::CLI_NAME;

/// The route.
pub const ENDPOINT: &str = "/cli/agent-activity";
/// Any of these words makes `activity` this command.
pub const WORDS: &[&str] = &["--agent", "--all", "--today", "--since"];

/// The query's words, in the shell's order, and `--json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub query: Vec<String>,
    pub json: bool,
}

/// `cmd_activity_agents`'s loop: the ask, or the line it stops with.
pub fn parse(words: &[&str]) -> Result<Ask, String> {
    let usage = |what: &str| Err(format!("Error: {what} ({CLI_NAME} activity --help)"));
    let (mut agent, mut since, mut limit) = ("", "", "");
    let (mut all, mut today, mut json) = (false, false, false);
    let mut i = 0;
    while i < words.len() {
        match words[i] {
            "--json" => json = true,
            "--all" => all = true,
            "--today" => today = true,
            flag @ ("--agent" | "--since" | "--limit") => {
                let Some(v) = words.get(i + 1).filter(|v| !v.is_empty()) else {
                    return usage(&format!("{flag} needs a value"));
                };
                match flag {
                    "--agent" => agent = v,
                    "--since" => since = v,
                    _ => limit = v,
                }
                i += 1;
            }
            w if w.starts_with('-') => return usage(&format!("unknown flag '{w}'")),
            w => limit = w,
        }
        i += 1;
    }
    if !limit.bytes().all(|b| b.is_ascii_digit()) {
        return usage(&format!("the limit is a number, got '{limit}'"));
    }
    if all && !agent.is_empty() {
        return usage("--agent or --all, not both");
    }
    if today && !since.is_empty() {
        return usage("--today or --since, not both");
    }
    if today {
        since = "today";
    }
    let mut query = Vec::new();
    if !agent.is_empty() {
        query.push(format!("agent={}", quote(agent)));
    }
    if all {
        query.push("all=1".to_string());
    }
    if !since.is_empty() {
        query.push(format!("since={}", quote(since)));
    }
    if !limit.is_empty() {
        query.push(format!("limit={limit}"));
    }
    Ok(Ask { query, json })
}

/// Ask the daemon and print its answer.
pub fn send(client: &mut Client, ask: &Ask) -> Exit {
    let mut closing = Closing::default();
    let query: Vec<&str> = ask.query.iter().map(String::as_str).collect();
    let piped = request_piped_tcp(client, &mut closing, ENDPOINT, &query);
    let exit = pipefail(piped.exit, reader(&piped.body, ask.json).print());
    closing.flush(client, exit);
    exit
}

/// `_activity_agents_read <json>` on what the call printed.
pub fn reader(raw: &[u8], json: bool) -> Shown {
    let mut p = Printed::default();
    let Some(d) = py::loads(raw) else {
        return Shown::err(py::daemon_answered(raw) + "\n", Exit::Error);
    };
    let code = lines(&d, raw, json, &mut p);
    Shown {
        stdout: p.stdout,
        stderr: p.stderr,
        exit: Exit::from_curl(code),
    }
}

/// `f(m, k)`: the value as text, empty for none.
fn text(m: Option<&Value>, key: &str) -> String {
    match m {
        Some(Value::Object(pairs)) => match get(pairs, key) {
            None | Some(Value::Null) => String::new(),
            Some(v) => str_of(v),
        },
        _ => String::new(),
    }
}

fn lines(d: &Value, raw: &[u8], json: bool, p: &mut Printed) -> i32 {
    let Value::Object(pairs) = d else {
        p.err(&py::daemon_answered(raw));
        return 1;
    };
    if let Some(err) = get(pairs, "error").filter(|e| crate::out::py::truthy(e)) {
        let (code, hint) = match err {
            Value::Object(_) => (text(Some(err), "code"), text(Some(err), "hint")),
            other => (
                String::new(),
                format!(
                    "{} (this list needs a {} server of 0.47.7 or later)",
                    str_of(other),
                    k2_client::product_name!()
                ),
            ),
        };
        let lead = if code.is_empty() { String::new() } else { format!("{code}: ") };
        p.err(&format!("Error: {lead}{hint}"));
        return match code.as_str() {
            "not_found" => 4,
            "usage" => 2,
            "forbidden" => 3,
            _ => 1,
        };
    }
    if json {
        p.line(&dumps_indent(d));
        return 0;
    }
    let rows: Vec<&Value> = match get(pairs, "items") {
        Some(Value::Array(items)) => items.iter().filter(|m| matches!(m, Value::Object(_))).collect(),
        _ => Vec::new(),
    };
    for m in &rows {
        p.line(&line(m));
    }
    if rows.is_empty() {
        let since = text(Some(d), "sinceTime");
        if since.is_empty() {
            p.line("Nothing recorded.");
        } else {
            p.line(&format!("Nothing recorded since {since}."));
        }
    }
    if matches!(get(pairs, "more"), Some(Value::Bool(true))) {
        p.line("Older ones match too: --limit N (up to 500) or --since <time>.");
    }
    let vault = Value::Str(Text::from("vault".to_string()));
    if matches!(get(pairs, "unavailable"), Some(Value::Array(a)) if a.iter().any(|v| py::eq(v, &vault))) {
        p.line("The vault is not open, so what was done with its secrets is missing here.");
    }
    0
}

/// One item: time, who, what, to what, how it stands.
fn line(m: &Value) -> String {
    let Value::Object(pairs) = m else { return String::new() };
    let f = |key: &str| text(Some(m), key);
    let (agent, session) = (get(pairs, "agent"), get(pairs, "session"));
    let (kind, name) = (text(session, "kind"), text(session, "name"));
    let mut who = text(agent, "handle");
    if who.is_empty() {
        who = "?".to_string();
    }
    if kind == "sidecar" && !name.is_empty() {
        who.push_str(&format!("/{name}"));
    } else if !matches!(kind.as_str(), "" | "main" | "unknown") {
        who.push_str(&format!(" ({})", format!("{kind} {name}").trim()));
    }
    let mut out = format!("{}  {who}  {}", f("time"), f("what"));
    let target = f("target");
    if !target.is_empty() {
        out.push_str(if f("kind") == "message" { "  to " } else { "  " });
        out.push_str(&target);
    }
    if !f("state").is_empty() {
        out.push_str(&format!("  ({})", f("state").replace('_', " ")));
    }
    if !f("for").is_empty() {
        out.push_str(&format!("  for {}", f("for")));
    }
    if f("rights") == "owner" {
        out.push_str("  [with the owner's rights]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_as_the_shell_reads_them() {
        let q = |w: &[&str]| parse(w).map(|a| (a.query, a.json));
        let some = |q: &[&str], json| Ok((q.iter().map(|s| s.to_string()).collect::<Vec<_>>(), json));
        assert_eq!(q(&["--agent", "a b", "--today", "--json"]), some(&["agent=a%20b", "since=today"], true));
        assert_eq!(q(&["--all", "--since", "2h", "--limit", "5"]), some(&["all=1", "since=2h", "limit=5"], false));
        assert_eq!(q(&["7", "--today"]), some(&["since=today", "limit=7"], false));
        let no = |what: &str| Err(format!("Error: {what} ({CLI_NAME} activity --help)"));
        assert_eq!(q(&["--agent"]), no("--agent needs a value"));
        assert_eq!(q(&["--since", ""]), no("--since needs a value"));
        assert_eq!(q(&["--all", "-x"]), no("unknown flag '-x'"));
        assert_eq!(q(&["--all", "x"]), no("the limit is a number, got 'x'"));
        assert_eq!(q(&["--all", "--agent", "a"]), no("--agent or --all, not both"));
        assert_eq!(q(&["--today", "--since", "2h"]), no("--today or --since, not both"));
    }

    #[test]
    fn a_line_says_who_what_to_what_and_how() {
        let item = |rest: &str| {
            let body = format!(r#"{{"ok":true,"items":[{{"time":"T","agent":{{"handle":"sales"}},{rest}}}]}}"#);
            reader(body.as_bytes(), false).stdout
        };
        assert_eq!(item(r#""session":{"kind":"main","name":""},"what":"workspace set","target":"model","rights":"own""#), "T  sales  workspace set  model\n");
        assert_eq!(
            item(r#""session":{"kind":"sidecar","name":"rev"},"kind":"message","what":"msg","target":"ops","state":"typed_in""#),
            "T  sales/rev  msg  to ops  (typed in)\n"
        );
        assert_eq!(
            item(r#""session":{"kind":"heartbeat","name":"daily"},"what":"done","for":"ops","rights":"owner""#),
            "T  sales (heartbeat daily)  done  for ops  [with the owner's rights]\n"
        );
        assert_eq!(item(r#""session":null,"what":"x""#), "T  sales  x\n");
    }

    #[test]
    fn errors_end_with_their_code() {
        let r = |b: &str| reader(b.as_bytes(), false);
        for (code, exit) in [("forbidden", 3), ("not_found", 4), ("usage", 2), ("internal", 1)] {
            let s = r(&format!(r#"{{"error":{{"code":"{code}","hint":"H"}}}}"#));
            assert_eq!((s.stdout.as_str(), s.stderr, s.exit), ("", format!("Error: {code}: H\n"), Exit::from_curl(exit)));
        }
        let old = r(r#"{"error":"not found"}"#);
        assert!(old.stderr.starts_with("Error: not found (this list needs a "), "{}", old.stderr);
        assert_eq!(r("[]").exit, Exit::Error);
        assert_eq!(r(r#"{"ok":true,"items":[],"unavailable":["vault"]}"#).stdout, "Nothing recorded.\nThe vault is not open, so what was done with its secrets is missing here.\n");
        assert_eq!(r(r#"{"ok":true,"items":[],"sinceTime":"2026-12-18 00:00:00"}"#).stdout, "Nothing recorded since 2026-12-18 00:00:00.\n");
    }
}
