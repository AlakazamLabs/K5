//! `k5c`: run commands on the compute service, each in a fresh microVM.
//!
//! The job's output goes to stdout and stderr as it is. Everything of ours
//! goes to stderr behind `[k5c]`, but for the answer of a verb that asks for
//! one (`get`, `list`, `usage`, `whoami`, an id), which goes to stdout.

mod api;
mod args;
mod config;
mod help;
mod http;
mod interrupt;
mod out;
mod push;
mod run;

use api::{Client, Error, Run};
use args::{Args, Shape};
use serde_json::Value;
use std::time::Duration;

fn shape(verb: &str) -> Shape {
    let (values, flags): (&[_], &[_]) = match verb {
        "run" => (
            &["size", "push", "cwd", "env", "timeout", "network", "label"],
            &["no-push", "with-git", "push-secrets", "detach", "json"],
        ),
        "logs" => (&[], &["follow"]),
        "usage" => (&["month"], &["json"]),
        "list" => (&["limit"], &["json"]),
        "get" | "whoami" => (&[], &["json"]),
        _ => (&[], &[]),
    };
    Shape { values, flags }
}

fn main() {
    let args = std::env::args_os().skip(1).map(|a| a.into_string()).collect::<Result<Vec<_>, _>>();
    let code = match args {
        Ok(a) => start(&a),
        Err(_) => fail("an argument isn't UTF-8 text"),
    };
    std::process::exit(code);
}

/// Every failure of ours is 125, a wrong option too: any other code is the
/// command's.
fn fail(why: &str) -> i32 {
    out::say_last(why);
    125
}

fn start(a: &[String]) -> i32 {
    let verb = a.first().map(String::as_str).unwrap_or("");
    let ours = a.split(|x| x == "--").next().unwrap_or(&[]);
    if matches!(verb, "version" | "--version" | "-V") && a.len() == 1 {
        out::answer(&format!("k5c {}", env!("CARGO_PKG_VERSION")));
        return 0;
    }
    if matches!(verb, "help" | "--help" | "-h") {
        match help::page(a.get(1).map(String::as_str).unwrap_or("")) {
            Some(page) => out::answer(page),
            None => out::answer(&help::all()),
        }
        return 0;
    }
    let Some(page) = help::page(verb) else {
        return fail(if verb.is_empty() { "what should it do? k5c --help" } else { "no such command: k5c --help lists them" });
    };
    if args::asks_help(&ours[1..], &shape(verb)) {
        out::answer(page);
        return 0;
    }
    match Args::read(&a[1..], &shape(verb)).and_then(|a| ask(verb, &a)) {
        Ok(code) => code,
        Err(why) => {
            out::say_last(&why);
            fail(&format!("k5c {verb} --help has examples"))
        }
    }
}

/// `Err` is a command line that can't be right; the rest is told here. The
/// command line is checked first, then the address and token.
fn ask(verb: &str, a: &Args) -> Result<i32, String> {
    if matches!(verb, "list" | "usage" | "whoami" | "version") {
        a.no_names()?;
    }
    let client = || config::Config::load().map(Client::new);
    let done = match verb {
        "run" => {
            let job = run::read(a)?;
            let client = client()?;
            return Ok(run::run(client, job.plan()?));
        }
        "logs" => {
            let id = a.id()?;
            logs(&client()?, id, a.flag("follow"))
        }
        "wait" => {
            let ids = a.ids()?;
            wait(&client()?, ids)
        }
        "cancel" => {
            let id = a.id()?;
            cancel(&client()?, id)
        }
        "get" => {
            let path = format!("/v1/runs/{}", a.id()?);
            show(&client()?, &path, a.flag("json"), |v| Ok(details(&Run::from(v)?)))
        }
        "list" => {
            let most = match a.one("limit")? {
                Some(n) => n.parse().ok().filter(|n| (1..=LIST_MOST).contains(n)).ok_or_else(|| format!("--limit is how many runs: 1-{LIST_MOST}"))?,
                None => LIST_USUAL,
            };
            newest(&client()?, most, a.flag("json"))
        }
        "whoami" => show(&client()?, "/v1/me", a.flag("json"), |v| Ok(whoami(&v))),
        "usage" => {
            let month = match a.one("month")? {
                Some(m) if month_ok(m) => format!("?month={m}"),
                Some(_) => return Err("--month is a year and a month: 2026-12".into()),
                None => String::new(),
            };
            show(&client()?, &format!("/v1/usage{month}"), a.flag("json"), |v| Ok(usage(&v)))
        }
        _ => return Err("no such command".into()),
    };
    Ok(done.unwrap_or_else(|e| {
        if matches!(&e, Error::Output(io) if io.kind() == std::io::ErrorKind::BrokenPipe) {
            return 141;
        }
        run::tell(&e);
        125
    }))
}

/// How many runs `list` shows, and the most it can be asked for.
const LIST_USUAL: usize = 50;
const LIST_MOST: usize = 1000;

/// The account's newest runs, and whether there are others.
fn newest(c: &Client, most: usize, json: bool) -> Result<i32, Error> {
    let v = c.list(most)?;
    let more = v["more"] == true;
    out::answer(&if json { out::json(&v) } else { list(v)? });
    if more && !json {
        let how = if most < LIST_MOST { format!("; --limit {} shows more", (most * 4).min(LIST_MOST)) } else { String::new() };
        out::say_last(&format!("only the newest {}{how}", out::count(most as u64, "run")));
    }
    Ok(0)
}

fn month_ok(m: &str) -> bool {
    let b = m.as_bytes();
    let digits = b.len() == 7 && b.iter().enumerate().all(|(i, c)| if i == 4 { *c == b'-' } else { c.is_ascii_digit() });
    digits && ("01"..="12").contains(&&m[5..])
}

/// Reads something once and shows it, as JSON or in words.
fn show(c: &Client, path: &str, json: bool, words: impl FnOnce(Value) -> Result<String, Error>) -> Result<i32, Error> {
    let v = api::retry(api::SHORT, || c.get(path))?;
    out::answer(&if json { out::json(&v) } else { words(v)? });
    Ok(0)
}

fn logs(c: &Client, id: &str, follow: bool) -> Result<i32, Error> {
    Ok(match c.stream(id, follow)? {
        Some(run) => run::ended(&run, false),
        None => 0,
    })
}

/// Waits for each in turn. The exit code is the first one's that isn't 0.
fn wait(c: &Client, ids: &[String]) -> Result<i32, Error> {
    let mut code = 0;
    for id in ids {
        let run = loop {
            let run = api::retry(api::LONG, || c.run(id))?;
            if run.ended() {
                break run;
            }
            std::thread::sleep(Duration::from_secs(2));
        };
        let this = run::ended(&run, false);
        code = if code == 0 { this } else { code };
    }
    Ok(code)
}

fn cancel(c: &Client, id: &str) -> Result<i32, Error> {
    let run = c.cancel(id)?;
    out::say_last(&if run.ended() { run.summary() } else { format!("cancelling · {id}") });
    Ok(0)
}

/// The command on one line, quoted where a shell would need it.
fn command(argv: &[String]) -> String {
    let plain = |a: &String| !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./=:,+@%".contains(&b));
    let words: Vec<String> =
        argv.iter().map(|a| if plain(a) { a.clone() } else { format!("'{}'", a.replace('\'', r"'\''")) }).collect();
    out::clean(&words.join(" "))
}

/// Rows of `name  value`, without the empty ones.
fn rows(all: &[(&str, String)]) -> String {
    let all: Vec<String> = all.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k:<9} {v}")).collect();
    all.join("\n")
}

fn details(r: &Run) -> String {
    let queued = r.queue_position.filter(|n| *n > 0).map(|n| format!(" (number {n} in line)")).unwrap_or_default();
    let when = |t: Option<u64>| t.map(out::utc).unwrap_or_default();
    rows(&[
        ("run", r.id.clone()),
        ("state", format!("{}{queued}", r.status())),
        ("command", command(&r.argv)),
        ("label", out::clean(&r.label)),
        ("size", out::clean(&r.size).to_uppercase()),
        ("network", out::clean(&r.network)),
        ("created", out::utc(r.created_at)),
        ("ready", when(r.ready_at)),
        ("ended", when(r.ended_at)),
        ("billed", if r.billed_secs > 0 { out::duration(r.billed_secs) } else { String::new() }),
        ("cost", if r.cost_microusd > 0 { out::money(r.cost_microusd) } else { String::new() }),
    ])
}

fn list(mut v: Value) -> Result<String, Error> {
    let Value::Array(runs) = v["runs"].take() else {
        return Err(Error::Local("the service sent a list k5c can't read (is this k5c too old?)".into()));
    };
    if runs.is_empty() {
        return Ok("no runs yet: k5c run -- echo hello".into());
    }
    let mut lines = Vec::new();
    for r in runs {
        let r = Run::from(r)?;
        let name = if r.label.is_empty() { command(&r.argv) } else { out::clean(&r.label) };
        let name: String = if name.chars().count() > 60 { name.chars().take(59).chain(['…']).collect() } else { name };
        lines.push(format!("{:<18}  {}  {:<9}  {:<2}  {name}", r.id, out::utc(r.created_at), r.status_short(), out::clean(&r.size).to_uppercase()));
    }
    Ok(lines.join("\n"))
}

fn text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => out::clean(s),
        v => out::clean(&v.to_string()),
    }
}

fn whoami(v: &Value) -> String {
    let (token, limits) = (&v["token"], &v["limits"]);
    let scopes: Vec<String> = token["scopes"].as_array().into_iter().flatten().map(text).collect();
    rows(&[
        ("account", text(&v["account"])),
        ("token", text(&token["id"])),
        ("may", scopes.join(", ")),
        ("expires", token["expires_at"].as_u64().map(out::utc).unwrap_or_else(|| "never".into())),
        ("largest", text(&token["max_size"]).to_uppercase()),
        ("cap", token["cap_microusd"].as_u64().map(|c| format!("{} a month", out::money(c))).unwrap_or_else(|| "none".into())),
        ("at once", format!("{} running, {} queued", text(&limits["running"]), text(&limits["queued"]))),
    ])
}

fn usage(v: &Value) -> String {
    let billed = &v["billed_secs"];
    let by_size = |s: &str| format!("{} {}", s.to_uppercase(), out::duration(billed[s].as_u64().unwrap_or(0)));
    rows(&[
        ("month", text(&v["month"])),
        ("runs", text(&v["runs"])),
        // XL only when it has a part: most tokens can't run it.
        ("billed", ["s", "m", "l", "xl"].into_iter().filter(|s| *s != "xl" || billed[s].as_u64().unwrap_or(0) > 0).map(by_size).collect::<Vec<_>>().join(" · ")),
        ("cost", out::money(v["cost_microusd"].as_u64().unwrap_or(0))),
    ])
}
