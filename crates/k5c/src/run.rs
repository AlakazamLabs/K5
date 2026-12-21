//! `k5c run`: ask for a run, follow it to its end.

use crate::api::{Client, Error, Run};
use crate::args::{duration, shown, Args};
use crate::interrupt::Watch;
use crate::out;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// The longest a run may take (the API's `timeout_secs`).
pub const TIMEOUT_MAX: u64 = 7200;

pub struct Job {
    spec: Value,
    detach: bool,
    json: bool,
}

/// `--env K=V`, or `--env K` for this computer's own value.
fn env(a: &Args) -> Result<Map<String, Value>, String> {
    let mut all = Map::new();
    for e in a.all("env") {
        let (k, v) = match e.split_once('=') {
            Some((k, v)) => (k, v.to_string()),
            None => match std::env::var(e) {
                Ok(v) => (e, v),
                Err(_) => return Err(format!("--env {}: it isn't set here (or isn't text); --env NAME=VALUE gives it one", shown(e))),
            },
        };
        if k.is_empty() || k.contains('\0') || v.contains('\0') {
            return Err("--env is NAME=VALUE, or NAME for this computer's own value".into());
        }
        all.insert(k.into(), v.into());
    }
    Ok(all)
}

fn choice<'a>(a: &'a Args, name: &'static str, from: &[&str]) -> Result<Option<&'a str>, String> {
    match a.one(name)? {
        Some(v) if !from.contains(&v) => Err(format!("--{name} is one of {}", from.join(", "))),
        v => Ok(v),
    }
}

/// The command line, checked before anything else is.
pub fn read(a: &Args) -> Result<Job, String> {
    let argv = match &a.rest {
        Some(r) if !r.is_empty() => r,
        _ => return Err("put the command after --, for example: k5c run -- npm test".into()),
    };
    if let Some(n) = a.names.first() {
        return Err(format!("what is {}? The command goes after --: k5c run -- npm test", shown(n)));
    }
    let mut spec = json!({"argv": argv, "env": env(a)?, "source": false});
    if let Some(s) = choice(a, "size", &["s", "m", "l"])? {
        spec["size"] = s.into();
    }
    if let Some(s) = choice(a, "network", &["public", "none"])? {
        spec["network"] = s.into();
    }
    if let Some(s) = a.one("timeout")? {
        let secs = duration(s)?;
        // Said here rather than as the service's refusal.
        if secs > TIMEOUT_MAX {
            return Err(format!("--timeout {}: at most 2h, the longest a run may take (timeout_secs: 1-{TIMEOUT_MAX})", shown(s)));
        }
        spec["timeout_secs"] = secs.into();
    }
    if let Some(s) = a.one("label")? {
        spec["label"] = s.into();
    }
    Ok(Job { spec, detach: a.flag("detach"), json: a.flag("json") })
}

pub fn run(client: Client, job: Job) -> i32 {
    let client = Arc::new(client);
    let watch = Watch::start(client.clone(), job.json);
    watch.asking();
    let made = match client.create(&job.spec) {
        Ok(run) => run,
        Err(e) => {
            tell(&e);
            let no_run = match &e {
                Error::NotSent(_) => true,
                Error::Refused { status, code, .. } => *status < 500 || !code.is_empty(),
                _ => false,
            };
            if !no_run {
                out::say_last("The run may have started anyway. k5c list shows it; k5c cancel ID stops it");
            }
            return if watch.pressed() { 130 } else { 125 };
        }
    };
    watch.made(&made.id);
    match go(&client, &job, made, &watch) {
        // Dead before it was left going: no id to follow, and its own code.
        Ok(run) if job.detach && run.ended() && matches!(run.outcome.as_deref(), Some("cancelled" | "failed")) => {
            let code = ended(&run, job.json);
            if watch.pressed() { 130 } else { code }
        }
        Ok(run) if job.detach => {
            if job.json {
                out::answer(&out::json(&run.raw));
            } else {
                out::answer(&run.id);
            }
            out::say_last(&format!("follow it: k5c logs {0} --follow · stop it: k5c cancel {0}", run.id));
            0
        }
        Ok(run) => {
            let code = ended(&run, job.json);
            if watch.pressed() { 130 } else { code }
        }
        Err(e) => {
            watch.park_if_pressed();
            tell(&e.why);
            if e.stop {
                match client.cancel(&e.id) {
                    Ok(_) => out::say_last(&format!("cancelled {}", e.id)),
                    Err(c) => {
                        if c.lines() != e.why.lines() {
                            tell(&c);
                        }
                        out::say_last(&format!("{0} may still be going. Cancel it with: k5c cancel {0}", e.id));
                    }
                }
            } else {
                out::say_last(&format!("{0} may still be going. Follow it: k5c logs {0} --follow · stop it: k5c cancel {0}", e.id));
            }
            125
        }
    }
}

struct Broken {
    id: String,
    why: Error,
    /// The run is of no use now: cancel it.
    stop: bool,
}

/// From a run that exists to its end, or with `--detach` to where it is.
fn go(client: &Client, job: &Job, run: Run, watch: &Watch) -> Result<Run, Broken> {
    let id = run.id.clone();
    let broken = |why: Error, stop| Broken { id: id.clone(), why, stop };
    out::say(&format!("{id} · {}", out::clean(&run.size).to_uppercase()));
    if let Some(n) = run.queue_position.filter(|n| *n > 0) {
        out::say(&format!("queued: number {n} in the account's line"));
    }
    if job.detach {
        watch.park_if_pressed();
        return Ok(run);
    }
    watch.showing();
    match client.stream(&id, true) {
        Ok(Some(run)) => Ok(run),
        Ok(None) => Err(broken(Error::Lost("the stream ended before the run did".into()), false)),
        Err(e) => {
            let stop = matches!(e, Error::Output(_));
            Err(broken(e, stop))
        }
    }
}

pub fn tell(e: &Error) {
    for l in e.lines() {
        out::say_last(&l);
    }
}

/// The last line of a run that has ended, and its exit code.
pub fn ended(run: &Run, json: bool) -> i32 {
    out::say_last(&if json { out::json(&run.raw) } else { run.summary() });
    run.code()
}
