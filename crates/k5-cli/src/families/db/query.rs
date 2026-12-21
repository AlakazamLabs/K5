//! `k5 db query`, as `_db_query` does it (`cli/src/db-query.sh`): the
//! words, the files and the values become one request (`POST /cli/db/sql`,
//! `_compute_send … tcp`), and the daemon's answer carries the text for
//! stdout, the notes for stderr and the exit code.
//!
//! The SQL and the values go in the request's body only: never in a path,
//! a line of ours or a log.

use super::cp::{self, Cp};
use super::py::{at, dumps, err_line, obj};
use super::{usage, Form};
use crate::exit::Exit;
use crate::families::s;
use crate::out;
use crate::out::json::{self, Text, Value};
use crate::out::py::{str_of, truthy};
use k2_client::{cli_name, product_name};
use std::time::Duration;

const ROUTE: &str = "/cli/db/sql";
/// What a request may carry.
const MOST: usize = 4 << 20;
const SEE: &str = concat!(" (", cli_name!(), " db query --help)");

/// `$1`, `$2`, … as they were given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Null,
    Text(String),
    File(String),
}

/// The words, read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    sql: Option<String>,
    file: Option<String>,
    params: Vec<Param>,
    db: Option<String>,
    actor: Option<String>,
    test: bool,
    write: bool,
    dry_run: bool,
    explain: bool,
    analyze: bool,
    json: bool,
    csv: bool,
    limit: Option<u32>,
    timeout: Option<u32>,
}

/// `query`'s words after `k5 db`, read once: what follows a flag that takes
/// a value is that value, never a flag, a workspace or a call for help.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Line<'a> {
    pub help: bool,
    /// `--workspace` and `--project` with their values.
    pub workspace: Vec<&'a str>,
    pub rest: Vec<&'a str>,
}

/// `_db_query_line`, then `_db_query`'s reading. `None`: another command.
pub fn line<'a>(words: &[&'a str]) -> Option<Line<'a>> {
    let ws = |w: &str| matches!(w, "--workspace" | "--project");
    let ws_is = |w: &str| w.starts_with("--workspace=") || w.starts_with("--project=");
    let mut at = 0;
    while words.get(at) != Some(&"query") {
        at += match words.get(at)? {
            w if ws(w) => 2,
            w if ws_is(w) => 1,
            _ => return None,
        };
    }
    let mut l = Line {
        workspace: words[..at].to_vec(),
        ..Line::default()
    };
    let mut it = words[at + 1..].iter().copied();
    while let Some(w) = it.next() {
        match w {
            _ if ws(w) => l.workspace.extend([w].into_iter().chain(it.next())),
            _ if ws_is(w) => l.workspace.push(w),
            "--param" | "--param-file" | "--db" | "--actor" | "--file" | "--limit"
            | "--timeout" => l.rest.extend([w].into_iter().chain(it.next())),
            "--help" | "-h" => l.help = true,
            _ => l.rest.push(w),
        }
    }
    l.help |= l.rest == ["help"] && l.workspace.is_empty();
    Some(l)
}

/// `db query`'s own reading of a command line: whether it asks for help,
/// which a value (`--param --help`) never does. `None`: another command.
pub fn asks_for_help(args: &[std::ffi::OsString]) -> Option<bool> {
    let words: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let (first, rest) = words.split_first()?;
    (*first == "db").then(|| line(rest)).flatten().map(|l| l.help)
}

fn needs(flag: &str) -> Form {
    usage(format!("{flag} needs a value{SEE}"))
}

/// The words after `query`.
pub fn parse(words: &[&str]) -> Form {
    read(words).map_or_else(|f| f, |q| Form::Query(Box::new(q)))
}

fn read(words: &[&str]) -> Result<Query, Form> {
    if words == ["help"] {
        return Err(Form::HelpQuery);
    }
    let mut q = Query::default();
    let (mut limit, mut timeout) = (None, None);
    let mut it = words.iter();
    while let Some(&w) = it.next() {
        let (name, rest) = w.split_once('=').map_or((w, None), |(n, r)| (n, Some(r)));
        match w {
            "--json" => q.json = true,
            "--csv" => q.csv = true,
            "--write" => q.write = true,
            "--dry-run" => q.dry_run = true,
            "--explain" => q.explain = true,
            "--analyze" => q.analyze = true,
            "--test" => q.test = true,
            "--param-null" => q.params.push(Param::Null),
            _ if matches!(name, "--param" | "--param-file") => {
                let v = rest
                    .or_else(|| it.next().copied())
                    .ok_or_else(|| needs(name))?;
                q.params.push(if name == "--param" {
                    Param::Text(v.to_string())
                } else {
                    Param::File(v.to_string())
                });
            }
            _ if matches!(
                name,
                "--db" | "--actor" | "--file" | "--limit" | "--timeout"
            ) =>
            {
                let v = rest
                    .or_else(|| it.next().copied())
                    .ok_or_else(|| needs(name))?;
                if v.is_empty() || (v.starts_with('-') && (name, v) != ("--file", "-")) {
                    return Err(needs(name));
                }
                let slot = match name {
                    "--db" => &mut q.db,
                    "--actor" => &mut q.actor,
                    "--file" => &mut q.file,
                    "--limit" => &mut limit,
                    _ => &mut timeout,
                };
                *slot = Some(v.to_string());
            }
            "-" => return Err(usage("SQL from stdin: --file -")),
            _ if w.starts_with('-') && w.split_whitespace().count() == 1 => {
                return Err(usage(format!("unexpected '{w}'{SEE}")));
            }
            _ if q.sql.is_some() => {
                return Err(usage(format!(
                    "unexpected '{w}': the SQL is one word to your shell, in one pair of single quotes"
                )));
            }
            _ => q.sql = Some(w.to_string()),
        }
    }
    match (&q.sql, &q.file) {
        (None, None) => {
            return Err(usage(format!(
                "give the SQL in single quotes, or --file <path|->{SEE}"
            )))
        }
        (Some(_), Some(_)) => {
            return Err(usage("the SQL and --file are two ways to give it: use one"))
        }
        _ => {}
    }
    if q.json && q.csv {
        return Err(usage("--json and --csv are two outputs: use one"));
    }
    q.limit = number("--limit", limit)?;
    q.timeout = number("--timeout", timeout)?;
    let stdin = |p: &&Param| matches!(p, Param::File(f) if f == "-");
    if usize::from(q.file.as_deref() == Some("-")) + q.params.iter().filter(stdin).count() > 1 {
        return Err(usage("stdin can be read once: one - only"));
    }
    Ok(q)
}

fn number(flag: &str, v: Option<String>) -> Result<Option<u32>, Form> {
    let Some(v) = v else { return Ok(None) };
    let plain = v.len() <= 9 && v.bytes().all(|b| b.is_ascii_digit());
    v.parse()
        .ok()
        .filter(|_| plain)
        .map(Some)
        .ok_or_else(|| usage(format!("{flag} takes a number")))
}

/// A file's text, or stdin's for `-`; else its line, printed.
fn text_of(path: &str) -> Result<String, Exit> {
    use std::io::Read;
    let what = if path == "-" { "stdin" } else { path };
    let mut raw = Vec::new();
    let most = MOST as u64 + 1;
    let read = if path == "-" {
        std::io::stdin().take(most).read_to_end(&mut raw).map(|_| true)
    } else {
        // A file, never a pipe or a device: opened without waiting, then
        // asked what it is.
        let mut o = std::fs::OpenOptions::new();
        o.read(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(&mut o, libc::O_NONBLOCK);
        o.open(path).and_then(|f| match f.metadata()?.is_file() {
            true => f.take(most).read_to_end(&mut raw).map(|_| true),
            false => Ok(false),
        })
    };
    if matches!(read, Ok(false)) {
        out::stderr_line(&err_line("usage", &format!("{path} is not a file: give a file, or - for stdin")));
        return Err(Exit::Usage);
    }
    if read.is_err() {
        out::stderr_line(&err_line(
            "not_found",
            &format!("can't read the file: {path}"),
        ));
        return Err(Exit::Usage);
    }
    if raw.len() > MOST {
        out::stderr_line(&err_line(
            "usage",
            &format!(
                "{what} is over 4 MB, more than a query can carry. With psql: {} db run -- psql",
                cli_name!()
            ),
        ));
        return Err(Exit::Usage);
    }
    String::from_utf8(raw).map_err(|_| {
        out::stderr_line(&err_line("usage", &format!("{what} isn't UTF-8 text")));
        Exit::Usage
    })
}

/// The request's body, in the shell's order.
fn body(q: &Query, project: &str) -> Result<String, Exit> {
    let on = |b: bool| Value::Bool(b);
    let mut m = vec![("project", s(project))];
    if let Some(db) = &q.db {
        m.push(("db", s(db)));
    }
    if q.test {
        m.push(("test", on(true)));
    }
    if let Some(a) = &q.actor {
        m.push(("actor", s(a)));
    }
    match &q.file {
        Some(f) => {
            m.push(("sql", s(&text_of(f)?)));
            m.push(("file", on(true)));
        }
        None => m.push(("sql", s(q.sql.as_deref().unwrap_or_default()))),
    }
    let mut given = Vec::new();
    for p in &q.params {
        given.push(match p {
            Param::Null => Value::Null,
            Param::Text(t) => s(t),
            Param::File(f) => {
                let t = text_of(f)?;
                let t = t
                    .strip_suffix("\r\n")
                    .or_else(|| t.strip_suffix('\n'))
                    .unwrap_or(&t);
                s(t)
            }
        });
    }
    if !given.is_empty() {
        m.push(("params", Value::Array(given)));
    }
    for (set, key) in [
        (q.write, "write"),
        (q.dry_run, "dryRun"),
        (q.explain, "explain"),
        (q.analyze, "analyze"),
    ] {
        if set {
            m.push((key, on(true)));
        }
    }
    let format = match (q.json, q.csv) {
        (true, _) => "json",
        (_, true) => "csv",
        _ => "table",
    };
    m.push(("format", s(format)));
    for (n, key) in [(q.limit, "limit"), (q.timeout, "timeout")] {
        if let Some(n) = n {
            m.push((key, Value::Int(n.to_string())));
        }
    }
    let body = dumps(&obj(m));
    if body.len() > MOST {
        out::stderr_line(&err_line(
            "usage",
            &format!(
                "the SQL and its values together are over 4 MB, more than a query can carry. With psql: {} db run -- psql",
                cli_name!()
            ),
        ));
        return Err(Exit::Usage);
    }
    Ok(body)
}

/// Sends it and prints what came back: the exit.
pub fn run(c: &mut Cp, project: &str, q: &Query) -> Exit {
    let payload = match body(q, &cp::ws(c.client, project)) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let wait = (u64::from(q.timeout.unwrap_or(30)).min(600) + 30).max(120);
    let before = c
        .client
        .compute_post_max_time
        .replace(Duration::from_secs(wait));
    let sent = c.send(true, ROUTE, &payload, true);
    c.client.compute_post_max_time = before;
    match sent {
        Ok((status, body)) => show(&status, &body, q.json),
        Err(e) => e,
    }
}

fn show(status: &str, body: &[u8], as_json: bool) -> Exit {
    let raw = String::from_utf8_lossy(body);
    let v = json::parse(&raw).ok();
    let text = v.as_ref().and_then(|v| at(v, "text"));
    if let (true, Some(v), Some(Value::Str(_))) = (status == "200", &v, text) {
        let text = str_of(text.unwrap_or(&Value::Null));
        if let Err(e) = out::stdout(&text) {
            return out::after_stdout_error(&e);
        }
        if let Some(Value::Array(notes)) = at(v, "notes") {
            for n in notes {
                out::stderr_line(&str_of(n));
            }
        }
        return exit_of(at(v, "exit")).unwrap_or(Exit::Ok);
    }
    let e = v.as_ref().and_then(|v| at(v, "error"));
    let mut e = match e {
        Some(Value::Object(m)) => m.clone(),
        other => {
            let hint = match other.filter(|x| truthy(x)) {
                Some(x) => x.clone(),
                None if raw.trim().is_empty() => {
                    s(concat!("no answer from the ", product_name!(), " daemon"))
                }
                None => s(&raw.chars().take(400).collect::<String>()),
            };
            vec![(Text::from("code"), s("error")), (Text::from("hint"), hint)]
        }
    };
    let mut take = |key: &str| {
        let i = e.iter().position(|(k, _)| *k == Text::from(key))?;
        Some(e.remove(i).1)
    };
    let (text, end) = (take("text"), take("exit"));
    match text.filter(|t| !as_json && truthy(t)) {
        Some(t) => out::stderr_line(&str_of(&t)),
        None => out::stderr_line(&dumps(&obj(vec![("error", Value::Object(e.clone()))]))),
    }
    let usage = e
        .iter()
        .any(|(k, v)| *k == Text::from("code") && str_of(v) == "usage");
    exit_of(end.as_ref()).unwrap_or(match status {
        _ if usage => Exit::Usage,
        "401" | "403" => Exit::Refused,
        _ => Exit::Error,
    })
}

fn exit_of(v: Option<&Value>) -> Option<Exit> {
    match str_of(v?).as_str() {
        "1" => Some(Exit::Error),
        "2" => Some(Exit::Usage),
        "3" => Some(Exit::Refused),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint(words: &[&str]) -> String {
        match read(words) {
            Err(Form::Usage(h)) => h,
            other => panic!("{words:?}: {other:?}"),
        }
    }

    #[test]
    fn values_are_taken_as_given_and_in_order() {
        let q = read(&[
            "SELECT $1",
            "--param",
            "-5",
            "--param-null",
            "--param=a=b",
            "--param-file",
            "x.txt",
            "--param",
            "--help",
        ])
        .unwrap();
        assert_eq!(
            q.params,
            [
                Param::Text("-5".into()),
                Param::Null,
                Param::Text("a=b".into()),
                Param::File("x.txt".into()),
                Param::Text("--help".into())
            ]
        );
    }

    #[test]
    fn a_value_is_never_a_flag_a_workspace_or_a_call_for_help() {
        let help = |w: &[&str]| asks_for_help(&w.iter().map(Into::into).collect::<Vec<_>>());
        for (words, says) in [
            (&["db", "query", "SELECT $1", "--param", "--help"][..], Some(false)),
            (&["db", "--project=x", "query", "--param", "-h"], Some(false)),
            (&["db", "query", "SELECT 1", "--help"], Some(true)),
            (&["db", "--workspace", "x", "query", "-h"], Some(true)),
            (&["db", "query", "help"], Some(true)),
            (&["db", "run", "--help"], None),
            (&["db", "--workspace", "query"], None),
            (&["mail", "query", "--help"], None),
        ] {
            assert_eq!(help(words), says, "{words:?}");
        }
        let l = line(&["--project", "a", "query", "S", "--param", "--workspace=b", "--workspace", "c", "--json"]).unwrap();
        assert_eq!(l.workspace, ["--project", "a", "--workspace", "c"]);
        assert_eq!(l.rest, ["S", "--param", "--workspace=b", "--json"]);
    }

    #[test]
    fn usage_is_said_before_anything_is_sent() {
        assert!(hint(&[]).starts_with("give the SQL"));
        assert!(hint(&["SELECT 1", "FROM t"]).contains("one pair of single quotes"));
        assert!(hint(&["SELECT 1", "--file", "x"]).contains("use one"));
        assert!(hint(&["-"]).contains("--file -"));
        assert!(hint(&["SELECT 1", "--bogus"]).starts_with("unexpected '--bogus'"));
        assert!(hint(&["SELECT 1", "--limit", "many"]).contains("takes a number"));
        assert!(hint(&["SELECT 1", "--param"]).starts_with("--param needs a value"));
        assert!(hint(&["--file", "-", "--param-file", "-"]).contains("read once"));
        assert!(
            read(&["-- a comment\nSELECT 1"]).is_ok(),
            "SQL may start with a comment"
        );
    }

    #[test]
    fn the_body_holds_what_was_given_and_no_more() {
        let q = read(&[
            "SELECT 'é'",
            "--db",
            "jobs",
            "--param-null",
            "--json",
            "--limit",
            "007",
        ])
        .unwrap();
        assert_eq!(
            body(&q, "/w").unwrap(),
            r#"{"project":"/w","db":"jobs","sql":"SELECT 'é'","params":[null],"format":"json","limit":7}"#
        );
    }
}
