//! The command line: `serve`, and the admin commands on the box.
//!
//! The admin commands work on the database and the kill switch file
//! directly, with or without the service running, as the service's user.

use std::path::Path;

use k2_node::admin::jobs::{JobAnswer, JobOp};
use k2_node::admin::server::job_request;
use k2_node::admin::vm::VmSize;
use k2_node::util::now;

use crate::config::{Config, Listen};
use crate::kill;
use crate::service::{Service, Tuning};
use crate::store::{month_of, parse_size, Mint, Store, SCOPES};

const USAGE: &str = "usage:
  k5c-svc serve --config FILE
  k5c-svc admin --config FILE <command>

commands:
  account add --issuer NAME --id ID       print the new account's id
  account hold|unhold ACCOUNT             a held account starts no run
  account set ACCOUNT --zero-retention on|off
                                          on: a run's source and log go once
                                          its log is followed to the end, or
                                          10 minutes after its end
  account list
  token mint --account ACCOUNT [--scopes run,read,usage] [--expires-days N|never]
             [--cap-microusd N] [--max-size s|m|l|xl]
                                          print the token, this once
                                          (all scopes, 90 days, no cap, l;
                                          xl only when asked for)
  token list
  token revoke TOKEN_ID
  close [--now]                           no new runs; --now stops every VM
  open
  status
  usage [--month 2026-12]
";

/// The largest monthly cap a token may have, in micro-dollars.
const CAP_MAX: u64 = 1_000_000_000_000;

/// A token's life unless the mint says otherwise.
const EXPIRES_DAYS: i64 = 90;

/// Exit 2: not a command (the usage is on stderr); 1: it failed.
pub fn main(args: &[String]) -> i32 {
    // Every file this process makes is its own alone.
    // SAFETY: umask can't fail and nothing else runs yet.
    unsafe { libc::umask(0o077) };
    match run(args) {
        Ok(()) => 0,
        Err(None) => {
            eprint!("{USAGE}");
            2
        }
        Err(Some(e)) => {
            eprintln!("k5c-svc: {e}");
            1
        }
    }
}

/// `None`: not a command this has.
type Failed = Option<String>;

/// Words, and `--flag value` pairs. Each flag at most once, and only the
/// ones a command knows.
struct Args<'a> {
    words: Vec<&'a str>,
    flags: Vec<(&'a str, &'a str)>,
}

impl<'a> Args<'a> {
    fn parse(args: &'a [String]) -> Result<Self, Failed> {
        let mut a = Args { words: vec![], flags: vec![] };
        let mut it = args.iter();
        while let Some(x) = it.next() {
            let x = x.as_str();
            if !x.starts_with("--") {
                a.words.push(x);
                continue;
            }
            let v = if x == "--now" { "" } else { it.next().ok_or(None)?.as_str() };
            if a.flags.iter().any(|(k, _)| *k == x) {
                return Err(None);
            }
            a.flags.push((x, v));
        }
        Ok(a)
    }
    fn take(&mut self, flag: &str) -> Option<&'a str> {
        let i = self.flags.iter().position(|(k, _)| *k == flag)?;
        Some(self.flags.remove(i).1)
    }
    fn need(&mut self, flag: &str) -> Result<&'a str, Failed> {
        self.take(flag).ok_or(None)
    }
    fn done(&self) -> Result<(), Failed> {
        if self.flags.is_empty() {
            Ok(())
        } else {
            Err(None)
        }
    }
}

fn run(args: &[String]) -> Result<(), Failed> {
    let mut a = Args::parse(args)?;
    let words = std::mem::take(&mut a.words);
    let (verb, rest) = words.split_first().ok_or(None)?;
    let cfg = Config::load(Path::new(a.need("--config")?))?;
    match *verb {
        "serve" if rest.is_empty() => {
            a.done()?;
            serve(cfg).map_err(Some)
        }
        "admin" => admin(&cfg, rest, a),
        _ => Err(None),
    }
}

fn serve(cfg: Config) -> Result<(), String> {
    let listen = Listen::parse(&cfg.listen)?;
    let svc = Service::start(cfg, Tuning::default())?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| format!("tokio: {e}"))?;
    rt.block_on(async {
        use tokio::signal::unix::{signal, SignalKind};
        let l = crate::http::bind(&listen)?;
        crate::log(&format!("listening on {}", svc.cfg.listen));
        let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
        tokio::select! {
            _ = crate::http::serve(svc, l) => {}
            _ = term.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        Ok::<(), String>(())
    })?;
    // Open runs end at the next start, as after a crash: there is one way
    // out of a run, and it's tested. Their channels close with this
    // process, so root's workers end and root stops their VMs.
    crate::log("stopping");
    if let Listen::Unix(p) = &listen {
        let _ = std::fs::remove_file(p);
    }
    std::process::exit(0)
}

fn admin(cfg: &Config, words: &[&str], mut a: Args) -> Result<(), Failed> {
    cfg.open_data_dir()?;
    // The kill switch needs no database: a locked, broken or full one must
    // never keep `close --now` from working. The status after it is what can
    // be read.
    let switch = match words {
        ["close"] => Some(if a.take("--now").is_some() { kill::State::ClosedNow } else { kill::State::Closed }),
        ["open"] => Some(kill::State::Open),
        _ => None,
    };
    if let Some(state) = switch {
        a.done()?;
        kill::write(&cfg.data_dir, state)?;
        if let Err(e) = status(cfg) {
            eprintln!("k5c-svc: {e}");
        }
        return Ok(());
    }
    if matches!(words, ["status"]) {
        a.done()?;
        return status(cfg).map_err(Some);
    }
    let store = Store::open(&cfg.db())?;
    let found = |ok: bool, what: &str| if ok { Ok(()) } else { Err(Some(format!("no {what}"))) };
    match words {
        ["account", "add"] => {
            let (issuer, id) = (a.need("--issuer")?, a.need("--id")?);
            a.done()?;
            for v in [issuer, id] {
                if v.is_empty() || v.len() > 200 || v.chars().any(char::is_control) {
                    return Err(Some("--issuer and --id: 1-200 characters".into()));
                }
            }
            println!("{}", store.account_add(issuer, id, now())?.id);
        }
        ["account", verb @ ("hold" | "unhold"), id] => {
            a.done()?;
            found(store.account_hold(id, *verb == "hold")?, "such account")?;
        }
        ["account", "set", id] => {
            let on = match a.need("--zero-retention")? {
                "on" => true,
                "off" => false,
                _ => return Err(Some("--zero-retention: on or off".into())),
            };
            a.done()?;
            found(store.account_zero_retention(id, on)?, "such account")?;
        }
        ["account", "list"] => {
            a.done()?;
            for x in store.accounts()? {
                println!("{}  {}  retention {}  {}  {}", x.id, if x.held { "held" } else { "ok" }, if x.zero_retention { "zero" } else { "normal" }, x.issuer, x.ext_id);
            }
        }
        ["token", "mint"] => {
            let account = a.need("--account")?;
            let mut scopes: Vec<String> = a.take("--scopes").map_or_else(|| SCOPES.map(String::from).to_vec(), |s| s.split(',').map(String::from).collect());
            // Each once, in the order given.
            let mut seen = std::collections::HashSet::new();
            scopes.retain(|s| seen.insert(s.clone()));
            let expires_at = match a.take("--expires-days") {
                Some("never") => None,
                d => {
                    let days = d.map_or(Ok(EXPIRES_DAYS), str::parse).ok().filter(|d| (1..=3650).contains(d)).ok_or_else(|| Some("--expires-days: 1-3650, or never".to_string()))?;
                    Some(now() + days * 86_400)
                }
            };
            let cap_microusd = match a.take("--cap-microusd") {
                None => None,
                // A million dollars: far past any account, and no sum of
                // caps and prices comes near the database's largest number.
                Some(c) => Some(c.parse::<u64>().ok().filter(|c| *c <= CAP_MAX).ok_or_else(|| format!("--cap-microusd: micro-dollars a month, at most {CAP_MAX}"))?),
            };
            let max_size = a.take("--max-size").map_or(Some(VmSize::L), parse_size).ok_or_else(|| Some("--max-size: s, m, l or xl".to_string()))?;
            a.done()?;
            println!("{}", store.token_mint(&cfg.pepper()?, &Mint { account_id: account, scopes: &scopes, expires_at, cap_microusd, max_size }, now())?);
        }
        ["token", "list"] => {
            a.done()?;
            for t in store.tokens()? {
                let state = if t.revoked {
                    "revoked"
                } else if t.expires_at.is_some_and(|e| e <= now()) {
                    "expired"
                } else {
                    "ok"
                };
                let or = |v: Option<String>, none: &str| v.unwrap_or_else(|| none.into());
                println!(
                    "{}  {state}  {}  scopes {}  expires {}  cap {}  max {}",
                    t.id,
                    t.account_id,
                    t.scopes.join(","),
                    or(t.expires_at.map(k2_node::queue_store::day_of), "never"),
                    or(t.cap_microusd.map(|c| c.to_string()), "none"),
                    t.max_size.label()
                );
            }
        }
        ["token", "revoke", id] => {
            a.done()?;
            found(store.token_revoke(id)?, "such token")?;
        }
        ["usage"] => {
            let month = a.take("--month").map_or_else(|| month_of(now()), str::to_string);
            a.done()?;
            if !crate::http::valid_month(&month) {
                return Err(Some("--month: like 2026-12".into()));
            }
            for x in store.accounts()? {
                let u = store.usage(&x.id, &month)?;
                println!("{month}  {}  runs {}  s {}  m {}  l {}  xl {} seconds  {} microusd", x.id, u.runs, u.secs[0], u.secs[1], u.secs[2], u.secs[3], u.cost_microusd);
            }
        }
        _ => return Err(None),
    }
    Ok(())
}

/// The switch and root first: neither needs the database.
fn status(cfg: &Config) -> Result<(), String> {
    println!(
        "service: {}",
        match kill::read(&cfg.data_dir) {
            kill::State::Open => "open",
            kill::State::Closed => "closed",
            kill::State::ClosedNow => "closed, every VM stopped",
        }
    );
    let root = match job_request(&cfg.executor_socket, &JobOp::Ready, &[], std::time::Duration::from_secs(10)) {
        Ok(JobAnswer::Ready { microvm: Some(m), .. }) if m.ready => format!("ready; networks {:?}; grant keys {}", m.networks, m.grant_kids.join(" ")),
        Ok(JobAnswer::Ready { microvm: Some(m), .. }) => format!("not ready: {}", m.why.unwrap_or_default()),
        Ok(JobAnswer::Ready { microvm: None, .. }) => "not ready: no [microvm] section".into(),
        Ok(_) => "not ready: unexpected answer".into(),
        Err(e) => format!("not ready: {}: {}", e.code, e.message),
    };
    println!("root: {root}");
    let store = Store::open(&cfg.db())?;
    for (state, n) in store.counts()? {
        println!("runs {state}: {n}");
    }
    println!("VMs not released: {}", store.unreleased()?.len());
    Ok(())
}
