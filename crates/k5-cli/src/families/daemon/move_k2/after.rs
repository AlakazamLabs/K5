//! After the daemon answers: is what ran before the restart running again?
//! The move, the move back, a finished cut-off move and every run that finds
//! nothing else to do end here.
//!
//! - **Published sites** (a `--skin` site's gateway). The daemon starts each
//!   one once, at its start; one that fails then (its folder is missing, say)
//!   stays down until someone starts it.
//! - **The App engine.** The new daemon replaces it with its own version's
//!   after it answers, downloading it when it isn't staged. A restart of the
//!   computer in between can leave an App down, so this waits for it, and
//!   when it isn't in by then says what to look at before a restart.
//! - **Apps** (the `apps` rows the daemon runs).
//!
//! What should run, its name and its folder come from `k2.db`, read as the
//! daemon user and read-only. What was stopped, suspended or removed on
//! purpose isn't named. Nothing here changes the server, and the move is
//! done whatever it finds: what is down is said, with the command that
//! starts it, and the run ends with exit 1.

use super::{as_user, engine, gateways, interrupt, loads, plain_path, read_below, run_root, say, Ctx, Step, User, Value, CLI, FROM_NAME, PRODUCT};
use super::{commands::K2_NAME, get, str_field};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a run that restarted the daemon waits, at most (seconds; a
/// shorter `--wait` shortens each).
const SITES_WAIT: u64 = 120;
const ENGINE_WAIT: u64 = 180;
const APPS_WAIT: u64 = 120;
/// How long a run that restarted nothing gives a site or an App that is
/// just starting (the App engine is said as it is).
const AGAIN_WAIT: u64 = 15;
/// The longest reason shown.
const REASON_MAX: usize = 240;

/// The product the server runs now, as the lines name it.
pub(super) struct Side {
    product: &'static str,
    cli: &'static str,
    done: &'static str,
    stay: &'static str,
}

/// After the move.
pub(super) const MOVED: Side = Side { product: PRODUCT, cli: CLI, done: "the move is done", stay: "go back to" };
/// After the move back.
pub(super) const BACK: Side = Side { product: FROM_NAME, cli: K2_NAME, done: "the move back is done", stay: "move again to" };

impl Side {
    /// The line that says the way out isn't the other product.
    fn stay(&self) -> String {
        format!("You don't need to {} {}.", self.stay, if self.product == FROM_NAME { PRODUCT } else { FROM_NAME })
    }
}

/// A published site that ran before: its gateway's App id, and what names
/// it for its owner (its name and its workspace's folder, when known).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Site {
    pub(super) app: String,
    pub(super) name: Option<String>,
    pub(super) folder: Option<String>,
    pub(super) listen: String,
}

/// One `--skin` row of `published_services`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SiteRow {
    pub(super) id: String,
    pub(super) project: String,
    pub(super) name: String,
    pub(super) folder: String,
    /// The daemon runs it at its start.
    pub(super) wanted: bool,
    pub(super) error: String,
    pub(super) started: i64,
    pub(super) updated: i64,
}

/// One row of `apps`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct AppRow {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) reason: String,
    pub(super) port: u16,
    pub(super) suspended: bool,
}

/// The states in which the daemon starts an App at its start.
fn meant_to_run(state: &str) -> bool {
    matches!(state, "running" | "restarting" | "waiting_engine")
}

/// Text of the daemon user's, for a line of root's terminal: no control
/// characters, one line, at most [`REASON_MAX`] characters.
fn plain(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let t = t.trim();
    if t.chars().count() > REASON_MAX {
        format!("{}\u{2026}", t.chars().take(REASON_MAX).collect::<String>())
    } else {
        t.to_string()
    }
}

/// A folder as a shell takes it.
fn shell_path(p: &str) -> String {
    if plain_path(p) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+,:@%".contains(&b)) {
        p.to_string()
    } else {
        format!("'{}'", plain(p).replace('\'', "'\\''"))
    }
}

fn unhex(s: &str) -> Option<String> {
    let b: Option<Vec<u8>> = (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect();
    b.map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The rows `sql` answers, each column of it a `hex(...)`.
fn rows_of(text: &str) -> Option<Vec<Vec<String>>> {
    text.lines().filter(|l| !l.is_empty()).map(|l| l.split('|').map(unhex).collect()).collect()
}

/// Asks K2's database, as the daemon user, read-only. `None` when it can't
/// be read (no sqlite3, no such file or table).
fn ask(ctx: &Ctx, user: &User, k2_home: &Path, sql: &str) -> Option<Vec<Vec<String>>> {
    let db = k2_home.join("k2.db").to_string_lossy().into_owned();
    let r = as_user(ctx, user, "sqlite3", &["-init", "/dev/null", "-readonly", "-cmd", ".timeout 5000", "--", db.as_str(), sql]);
    r.ok.then(|| rows_of(&r.text())).flatten()
}

/// Every `--skin` site's row.
pub(super) fn site_rows(ctx: &Ctx, user: &User, k2_home: &Path) -> Option<Vec<SiteRow>> {
    let sql = "SELECT hex(s.id), hex(s.project_id), hex(s.name), hex(coalesce(p.path, '')), hex(s.desired), hex(coalesce(s.error, '')), hex(coalesce(s.last_started_at, 0)), hex(coalesce(s.updated_at, 0)) \
               FROM published_services s LEFT JOIN projects p ON p.id = s.project_id WHERE s.kind = 'skin' ORDER BY s.name";
    ask(ctx, user, k2_home, sql)?
        .into_iter()
        .map(|r| {
            let [id, project, name, folder, desired, error, started, updated] = <[String; 8]>::try_from(r).ok()?;
            Some(SiteRow { id, project, name, folder, wanted: desired == "running", error, started: started.parse().unwrap_or(0), updated: updated.parse().unwrap_or(0) })
        })
        .collect()
}

/// Every App's row.
fn app_rows(ctx: &Ctx, user: &User, k2_home: &Path) -> Option<Vec<AppRow>> {
    let sql = "SELECT hex(app_id), hex(state), hex(coalesce(state_reason, '')), hex(coalesce(front_port, 0)), hex(suspended_at IS NOT NULL) FROM apps ORDER BY app_id";
    ask(ctx, user, k2_home, sql)?
        .into_iter()
        .map(|r| {
            let [id, state, reason, port, suspended] = <[String; 5]>::try_from(r).ok()?;
            Some(AppRow { id, state, reason, port: port.parse().unwrap_or(0), suspended: suspended == "1" })
        })
        .collect()
}

/// The sites whose gateways these are, named by their rows.
pub(super) fn sites_of(gws: &[gateways::Gateway], rows: Option<&[SiteRow]>) -> Vec<Site> {
    gws.iter().map(|g| named(&Site { app: g.app.clone(), listen: g.listen.clone(), ..Site::default() }, rows)).collect()
}

/// `s` with the name and folder its row has now.
fn named(s: &Site, rows: Option<&[SiteRow]>) -> Site {
    let mut s = s.clone();
    if let Some(r) = rows.and_then(|rows| rows.iter().find(|r| r.id == s.app)) {
        s.name = Some(r.name.clone());
        s.folder = Some(r.folder.clone()).filter(|f| !f.is_empty()).or(s.folder);
    }
    s
}

/// Whether a site should run, by the daemon's own row: one its owner stopped
/// or removed shouldn't. The daemon itself turns a site to stopped when it
/// can't publish its address at its start: that one should run too, for the
/// run that `restarted` the daemon. With no rows to read: yes for that run,
/// no (nobody can tell) for a later one.
pub(super) fn should_run(app: &str, rows: Option<&[SiteRow]>, restarted: Option<i64>) -> bool {
    let Some(rows) = rows else { return restarted.is_some() };
    rows.iter().any(|r| r.id == app && (r.wanted || !fresh_error(r, restarted).is_empty()))
}

/// The error in a site's row when it is from after the restart this run
/// made (else empty): an older one isn't why the site is down now.
fn fresh_error(r: &SiteRow, restarted: Option<i64>) -> String {
    if restarted.is_some_and(|at| r.updated >= at) {
        plain(&r.error)
    } else {
        String::new()
    }
}

/// The Apps that run right now: the daemon means them to, and something
/// answers for each.
pub(super) fn running_apps(ctx: &Ctx, user: &User, k2_home: &Path) -> Vec<String> {
    let rows = app_rows(ctx, user, k2_home).unwrap_or_default();
    rows.into_iter().filter(|r| meant_to_run(&r.state) && !r.suspended && app_answers(r.port)).map(|r| r.id).collect()
}

/// Whether an App answers on its own address on this computer. The daemon
/// listens there for it, and answers for an App that isn't running itself.
fn app_answers(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    if port == 0 {
        return false;
    }
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(4)));
    if s.write_all(format!("HEAD / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).is_err() {
        return true;
    }
    let mut buf = Vec::new();
    let _ = s.take(4096).read_to_end(&mut buf);
    !daemon_answered_for_it(&String::from_utf8_lossy(&buf))
}

/// The daemon's own answers for an App that isn't running, or whose program
/// doesn't answer.
fn daemon_answered_for_it(answer: &str) -> bool {
    (answer.starts_with("HTTP/1.1 503 ") && answer.contains("This App is not running now.")) || (answer.starts_with("HTTP/1.1 502 ") && answer.contains("This App did not answer "))
}

/// Why the daemon couldn't start a site, from its log: the last time it
/// tried, when that failed.
fn why_in_log(log: &str, project: &str, name: &str) -> Option<String> {
    let tried = format!("[publish] boot respawn {project}/{name}");
    let last = log.lines().filter_map(|l| l.split_once(tried.as_str()).map(|(_, rest)| rest)).rfind(|rest| rest.is_empty() || rest.starts_with(' '))?;
    last.strip_prefix(" failed: ").map(plain).filter(|w| !w.is_empty())
}

/// How far the new daemon is with the App engine.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Engine {
    /// Its own version's is installed and runs.
    Current,
    /// It runs no Apps.
    Unused,
    /// It hasn't said yet.
    Waiting,
    /// It won't be in soon: why.
    Stuck(String),
}

/// What the daemon's `apps-engine-heal.json` says, for the daemon of
/// `version` started at `since` (0: whenever).
fn engine_state(status: Option<&Value>, version: &str, since: i64) -> Engine {
    let Some(Value::Object(s)) = status else { return Engine::Waiting };
    let last = match get(s, "lastRun") {
        Some(Value::Int(n)) => n.parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if str_field(s, "want").as_deref() != Some(version) || last < since {
        return Engine::Waiting;
    }
    let Some(Value::Object(o)) = get(s, "outcome") else { return Engine::Waiting };
    let word = |k: &str| str_field(o, k).unwrap_or_default();
    let at = |k: &str| matches!(get(s, k), Some(Value::Object(b)) if str_field(b, "version").as_deref() == Some(version));
    let current = at("installed") && at("running");
    match (word("state").as_str(), word("code").as_str()) {
        ("skipped", "setting_off") if !current => Engine::Stuck("its automatic update is turned off".to_string()),
        ("skipped", "setting_off") => Engine::Current,
        ("skipped", _) => Engine::Unused,
        ("deferred", _) => Engine::Stuck("another change to this server was running; it tries again in 5 minutes".to_string()),
        ("ok" | "installed", _) if current => Engine::Current,
        (state, _) => {
            let why = plain(&word("why"));
            Engine::Stuck(if why.is_empty() { format!("the daemon says {}", plain(state)) } else { why })
        }
    }
}

/// What [`Check::look`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// What ran before and is down, in lines (empty: nothing).
    down: Vec<String>,
    /// What to know before a restart of the computer (empty: nothing).
    engine: Vec<String>,
}

impl Found {
    pub(super) fn all_up(&self) -> bool {
        self.down.is_empty()
    }

    /// The run's last lines: exit 1 when something is down.
    pub(super) fn end(self) -> Step<()> {
        if self.down.is_empty() {
            for l in &self.engine {
                say(l);
            }
            return Ok(());
        }
        Err(self.down.into_iter().chain(self.engine).collect())
    }
}

/// What ran before, to look for.
pub(super) struct Check<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) user: &'a User,
    pub(super) unit: &'a str,
    pub(super) exec: &'a str,
    pub(super) k2_home: &'a Path,
    pub(super) side: &'a Side,
    /// The version that runs now.
    pub(super) version: &'a str,
    /// When this run restarted the daemon (unix seconds); `None`: it didn't.
    pub(super) restarted: Option<i64>,
    pub(super) wait: u64,
}

/// Now, in unix seconds.
pub(super) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl Check<'_> {
    fn limit(&self, secs: u64) -> u64 {
        self.wait.min(if self.restarted.is_some() { secs } else { AGAIN_WAIT })
    }

    /// Waits until each of `sites` and `apps` runs and the App engine is the
    /// daemon's own, each up to its limit, and says what is back.
    pub(super) fn look(&self, sites: &[Site], apps: &[String]) -> Found {
        let sites_down = self.sites(sites);
        let engine = self.engine();
        let apps_down = self.apps(apps);
        Found { down: down_lines(self.side, &self.user.name, self.unit, &sites_down, &apps_down), engine }
    }

    /// The sites that should run and don't, each with why.
    fn sites(&self, sites: &[Site]) -> Vec<(Site, Option<String>)> {
        let rows = site_rows(self.ctx, self.user, self.k2_home);
        let want: Vec<String> = sites.iter().filter(|s| should_run(&s.app, rows.as_deref(), self.restarted)).map(|s| s.app.clone()).collect();
        if rows.is_none() && self.restarted.is_none() && !sites.is_empty() {
            say(&format!("  Couldn't read which published sites should run now. As {}, in a site's workspace folder: {} publish list", self.user.name, self.side.cli));
        }
        let limit = self.limit(SITES_WAIT);
        let deadline = Instant::now() + Duration::from_secs(limit);
        let mut said = false;
        loop {
            // In steps after a restart: a site the daemon says it couldn't
            // start isn't waited for (it tries each once).
            let left = deadline.saturating_duration_since(Instant::now()).as_secs();
            let (back, missing) = gateways::wait_back(self.exec, self.user.uid, &want, if self.restarted.is_some() { left.min(5) } else { left });
            // Read again: one may have been stopped or removed meanwhile.
            let rows = site_rows(self.ctx, self.user, self.k2_home);
            let missing: Vec<(&Site, Option<&SiteRow>)> = sites
                .iter()
                .filter(|s| missing.contains(&s.app) && should_run(&s.app, rows.as_deref(), self.restarted))
                .map(|s| (s, rows.as_ref().and_then(|rows| rows.iter().find(|r| r.id == s.app))))
                .collect();
            let log = if missing.is_empty() { String::new() } else { self.log() };
            let down: Vec<(Site, Option<String>)> = missing
                .iter()
                .map(|(s, row)| (named(s, rows.as_deref()), row.and_then(|r| why_in_log(&log, &r.project, &r.name).or_else(|| Some(fresh_error(r, self.restarted)).filter(|e| !e.is_empty())))))
                .collect();
            // An error kept in the row of a site meant to run may be an old one.
            let given_up = missing.iter().all(|(_, row)| row.is_some_and(|r| !r.wanted || why_in_log(&log, &r.project, &r.name).is_some()));
            if (given_up && self.restarted.is_some()) || down.is_empty() || Instant::now() >= deadline || interrupt::asked() {
                if self.restarted.is_some() {
                    for l in back {
                        say(&format!("  {l}"));
                    }
                }
                return down;
            }
            if !said && self.restarted.is_some() {
                say(&format!("  Waiting for {} to start every published site again (up to {limit} s) ...", self.side.product));
                said = true;
            }
        }
    }

    /// The daemon's log: since its restart, when this run restarted it.
    fn log(&self) -> String {
        let since = format!("--since=@{}", self.restarted.unwrap_or(0));
        run_root(self.ctx, "journalctl", &["-u", self.unit, since.as_str(), "-n", "20000", "-o", "cat", "--no-pager"]).text()
    }

    /// What to know about the App engine before a restart of the computer.
    fn engine(&self) -> Vec<String> {
        if !engine::installed(self.ctx) {
            return Vec::new();
        }
        // A run that restarted nothing says it as it is.
        let (since, limit) = self.restarted.map_or((0, 0), |at| (at, self.limit(ENGINE_WAIT)));
        let state = || {
            let raw = read_below(&self.user.home, &[k2_client::paths::HOME_DIR_NAME, "apps-engine-heal.json"], 1 << 16).ok();
            engine_state(raw.and_then(|b| loads(&String::from_utf8_lossy(&b)).ok()).as_ref(), self.version, since)
        };
        let deadline = Instant::now() + Duration::from_secs(limit);
        let mut said = false;
        let mut now = state();
        while now == Engine::Waiting && Instant::now() < deadline && !interrupt::asked() {
            if !said && self.restarted.is_some() {
                say(&format!("  Waiting for {} to replace the App engine (up to {limit} s) ...", self.side.product));
                said = true;
            }
            std::thread::sleep(Duration::from_millis(500));
            now = state();
        }
        // Put in by hand since the daemon last looked: the file says so.
        if self.restarted.is_none() && now != Engine::Current && engine::is_version(self.ctx, self.version) {
            now = Engine::Current;
        }
        if now == Engine::Current && self.restarted.is_some() {
            say(&format!("  The App engine is {} {}'s.", self.side.product, self.version));
        }
        engine_lines(self.side, &self.user.name, self.version, &now)
    }

    /// The Apps that ran before (with a run that restarted nothing: that the
    /// daemon means to run) and don't answer.
    fn apps(&self, ran: &[String]) -> Vec<AppRow> {
        let deadline = Instant::now() + Duration::from_secs(self.limit(APPS_WAIT));
        loop {
            let Some(rows) = app_rows(self.ctx, self.user, self.k2_home) else {
                if !ran.is_empty() {
                    say(&format!("  Couldn't read which Apps should run now. As {}: {} app list", self.user.name, self.side.cli));
                }
                return Vec::new();
            };
            let down: Vec<AppRow> = rows.into_iter().filter(|r| app_should_run(r, ran, self.restarted.is_none()) && !app_answers(r.port)).collect();
            if down.is_empty() || Instant::now() >= deadline || interrupt::asked() {
                return down;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Whether an App should run: it ran before (or, `again`, the daemon means
/// to run it), and nobody stopped, parked or suspended it.
fn app_should_run(r: &AppRow, ran: &[String], again: bool) -> bool {
    !r.suspended && !matches!(r.state.as_str(), "stopped" | "parked") && (ran.contains(&r.id) || again && meant_to_run(&r.state))
}

/// What is said of the App engine.
fn engine_lines(side: &Side, user: &str, version: &str, e: &Engine) -> Vec<String> {
    let (p, cli) = (side.product, side.cli);
    let head = match e {
        Engine::Current | Engine::Unused => return Vec::new(),
        Engine::Waiting => format!("The App engine isn't {p} {version}'s yet: {p} is still replacing it."),
        Engine::Stuck(why) => format!("The App engine isn't {p} {version}'s yet: {why}. To install it now, as {user}: {cli} app engine install"),
    };
    vec![head, format!("Don't restart this server until `{cli} app engine status` (as {user}) says ok.")]
}

/// What is said of the sites and Apps that are down (empty: none are).
fn down_lines(side: &Side, user: &str, unit: &str, sites: &[(Site, Option<String>)], apps: &[AppRow]) -> Vec<String> {
    let (p, cli) = (side.product, side.cli);
    let label = |s: &Site| s.name.clone().unwrap_or_else(|| format!("on {}", plain(&s.listen)));
    let names: Vec<String> = sites.iter().map(|(s, _)| format!("the site {}", label(s))).chain(apps.iter().map(|a| format!("the App {}", plain(&a.id)))).collect();
    let Some((last, rest)) = names.split_last() else { return Vec::new() };
    let (who, verb) = if rest.is_empty() { (last.clone(), "isn't") } else { (format!("{} and {last}", rest.join(", ")), "aren't") };
    let mut l = vec![format!("{p} is running and {}, but {who} {verb} back.", side.done)];
    for (s, why) in sites {
        l.push(format!("The site {}{}", label(s), why.as_ref().map(|w| format!(": {w}")).unwrap_or_else(|| " isn't running.".to_string())));
        match &s.name {
            Some(n) => l.push(format!("  Its log: journalctl -u {unit} | grep /{n}")),
            None => l.push(format!("  Its log: journalctl -u {unit} -n 80")),
        }
        let at = s.folder.as_deref().map_or_else(|| "in its workspace folder".to_string(), |f| format!("in {}", shell_path(f)));
        l.push(format!("  When the cause is fixed, as {user} {at}: {cli} publish {}", s.name.as_ref().map_or_else(|| "list (it names the site), then start <name>".to_string(), |n| format!("start {n}"))));
    }
    for a in apps {
        let (id, why) = (plain(&a.id), plain(&a.reason));
        l.push(format!("The App {id}{}", if why.is_empty() { " isn't running.".to_string() } else { format!(": {why}") }));
        l.push(format!("  Its log, as {user}: {cli} app logs {id}"));
        l.push(format!("  To start it, as {user}: {cli} app restart {id}"));
    }
    l.push(side.stay());
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site_row(id: &str, wanted: bool, error: &str, updated: i64) -> SiteRow {
        SiteRow { id: id.into(), project: "p-1".into(), name: "docs".into(), folder: "/home/k2/ws".into(), wanted, error: error.into(), started: 0, updated }
    }

    fn app_row(id: &str, state: &str) -> AppRow {
        AppRow { id: id.into(), state: state.into(), ..AppRow::default() }
    }

    /// Only what should run is looked for: a site its owner stopped or
    /// removed isn't; one the daemon couldn't start, or took down itself at
    /// this start, is.
    #[test]
    fn a_site_stopped_or_removed_on_purpose_is_not_looked_for() {
        let rows = [site_row("up", true, "", 0), site_row("stopped", false, "", 900), site_row("stopped-after-an-old-error", false, "probe failed", 500), site_row("no-address", false, "hostname: no tunnel", 1000)];
        let at = |app: &str, restarted| should_run(app, Some(&rows), restarted);
        for restarted in [Some(1000), None] {
            assert!(at("up", restarted));
            assert!(!at("stopped", restarted));
            assert!(!at("stopped-after-an-old-error", restarted));
            assert!(!at("removed", restarted));
        }
        assert!(at("no-address", Some(1000)), "the daemon took it down at this start");
        assert!(!at("no-address", None), "the daemon has it as stopped");
        // Nor is an older error its reason.
        assert_eq!(fresh_error(&site_row("x", true, "bind clash", 999), Some(1000)), "");
        assert_eq!(fresh_error(&site_row("x", true, "bind clash", 999), None), "");
        assert_eq!(fresh_error(&site_row("x", true, "bind clash", 1000), Some(1000)), "bind clash");
        // No database to ask: only the run that restarted the daemon knows.
        assert!(should_run("any", None, Some(1000)));
        assert!(!should_run("any", None, None));
    }

    /// The same for Apps: crashed or not started yet is named; stopped,
    /// parked or suspended isn't.
    #[test]
    fn an_app_stopped_on_purpose_is_not_looked_for() {
        let ran = ["a".to_string()];
        for state in ["running", "restarting", "waiting_engine", "failed", "crashlooping"] {
            assert!(app_should_run(&app_row("a", state), &ran, false), "{state}");
            assert!(app_should_run(&app_row("a", state), &ran, true), "{state}");
        }
        for state in ["stopped", "parked"] {
            assert!(!app_should_run(&app_row("a", state), &ran, true), "{state}");
        }
        assert!(!app_should_run(&AppRow { suspended: true, ..app_row("a", "running") }, &ran, true));
        // One that didn't run before: only a run that looks again takes the
        // daemon's word for it, and one that failed for itself isn't named.
        assert!(!app_should_run(&app_row("new", "restarting"), &ran, false));
        assert!(app_should_run(&app_row("new", "restarting"), &ran, true));
        assert!(!app_should_run(&app_row("new", "crashlooping"), &ran, true));
    }

    #[test]
    fn the_reason_is_the_last_start_that_failed() {
        let log = "t [publish] boot respawn p-1/docs\nt [publish] boot respawn p-1/docs failed: skinRoot: No such file or directory (os error 2)\nt [publish] boot respawn p-1/docs-2 failed: other\n";
        assert_eq!(why_in_log(log, "p-1", "docs").as_deref(), Some("skinRoot: No such file or directory (os error 2)"));
        assert_eq!(why_in_log(log, "p-2", "docs"), None);
        // A later start with no failure in the log: the old reason isn't it.
        assert_eq!(why_in_log(&format!("{log}t [publish] boot respawn p-1/docs\n"), "p-1", "docs"), None);
        assert_eq!(why_in_log("x [publish] boot respawn p-1/docs failed: a\u{1b}[2Jb\n", "p-1", "docs").as_deref(), Some("a [2Jb"), "no control characters reach the terminal");
    }

    #[test]
    fn the_database_answers_in_hex() {
        assert_eq!(rows_of("7C0A|\n41|42"), Some(vec![vec!["|\n".to_string(), String::new()], vec!["A".into(), "B".into()]]));
        assert_eq!(rows_of(""), Some(Vec::new()));
        assert_eq!(rows_of("Error: x"), None);
    }

    /// What is said of one site, word for word: the move is done, what the
    /// daemon's log says, and the command that starts it; never a way back.
    #[test]
    fn a_site_that_is_not_back_is_named_with_its_start_command() {
        let s = Site { app: "u-1".into(), name: Some("docs".into()), folder: Some("/home/k2/ws-live".into()), listen: "127.0.0.1:38788".into() };
        let why = Some("skinRoot: No such file or directory (os error 2)".to_string());
        let l = down_lines(&MOVED, "k2", "k2-daemon.service", &[(s.clone(), why)], &[]);
        assert_eq!(
            l,
            [
                format!("{PRODUCT} is running and the move is done, but the site docs isn't back."),
                "The site docs: skinRoot: No such file or directory (os error 2)".to_string(),
                "  Its log: journalctl -u k2-daemon.service | grep /docs".to_string(),
                format!("  When the cause is fixed, as k2 in /home/k2/ws-live: {CLI} publish start docs"),
                format!("You don't need to go back to {FROM_NAME}."),
            ]
        );
        // No name known (no sqlite3 to ask with): its address, and how to
        // find the name.
        let l = down_lines(&MOVED, "k2", "k2-daemon.service", &[(Site { name: None, folder: None, ..s.clone() }, None)], &[]).join("\n");
        assert!(l.contains("the site on 127.0.0.1:38788 isn't back.") && l.contains(&format!("in its workspace folder: {CLI} publish list")), "{l}");
        let l = down_lines(&MOVED, "k2", "u", &[(Site { folder: Some("/home/k2/my ws".into()), ..s.clone() }, None)], &[]).join("\n");
        assert!(l.contains("as k2 in '/home/k2/my ws': "), "{l}");
        // After the move back: K2's command, and no word of moving again.
        let l = down_lines(&BACK, "k2", "u", &[(s, None)], &[]).join("\n");
        assert!(l.starts_with(&format!("{FROM_NAME} is running and the move back is done, but the site docs isn't back.")), "{l}");
        assert!(l.contains(&format!(": {K2_NAME} publish start docs")) && l.ends_with(&format!("You don't need to move again to {PRODUCT}.")), "{l}");
        assert_eq!(down_lines(&MOVED, "k2", "u", &[], &[]), Vec::<String>::new());
    }

    #[test]
    fn an_app_that_is_down_is_named_with_its_start_command() {
        let a = AppRow { reason: "the restart failed its health gate".into(), ..app_row("shop", "restarting") };
        let l = down_lines(&MOVED, "k2", "u", &[], &[a, app_row("api", "running")]);
        assert_eq!(l[0], format!("{PRODUCT} is running and the move is done, but the App shop and the App api aren't back."));
        assert_eq!(l[1], "The App shop: the restart failed its health gate");
        assert_eq!(l[3], format!("  To start it, as k2: {CLI} app restart shop"));
        assert_eq!(l[4], "The App api isn't running.");
    }

    fn status(want: &str, at: i64, outcome: &str, installed: &str, running: &str) -> Value {
        loads(&format!("{{\"lastRun\":{at},\"outcome\":{outcome},\"installed\":{{\"version\":\"{installed}\",\"protocol\":3}},\"running\":{{\"version\":\"{running}\",\"protocol\":3}},\"want\":\"{want}\"}}")).expect("json")
    }

    /// The engine is the new daemon's only when that daemon, since this
    /// start, says both the file and the running one are.
    #[test]
    fn the_engine_is_current_only_when_this_daemon_says_so() {
        let ok = "{\"state\":\"installed\",\"source\":\"release\"}";
        assert_eq!(engine_state(Some(&status("1.2.3", 100, ok, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Current);
        assert_eq!(engine_state(None, "1.2.3", 100), Engine::Waiting);
        assert_eq!(engine_state(Some(&status("1.2.3", 99, ok, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Waiting, "from before this start");
        assert_eq!(engine_state(Some(&status("1.2.4", 100, ok, "1.2.4", "1.2.4")), "1.2.3", 100), Engine::Waiting, "the other product's");
        assert!(matches!(engine_state(Some(&status("1.2.3", 100, ok, "1.2.3", "1.2.2")), "1.2.3", 100), Engine::Stuck(_)));
        let retry = status("1.2.3", 100, "{\"state\":\"retry\",\"why\":\"download: no route\",\"afterSecs\":3600}", "1.2.2", "1.2.2");
        assert_eq!(engine_state(Some(&retry), "1.2.3", 100), Engine::Stuck("download: no route".into()));
        assert_eq!(engine_state(Some(&status("1.2.3", 100, "{\"state\":\"skipped\",\"code\":\"apps_off\"}", "1.2.2", "1.2.2")), "1.2.3", 100), Engine::Unused);
        let off = "{\"state\":\"skipped\",\"code\":\"setting_off\"}";
        assert!(matches!(engine_state(Some(&status("1.2.3", 100, off, "1.2.2", "1.2.2")), "1.2.3", 100), Engine::Stuck(_)));
        assert_eq!(engine_state(Some(&status("1.2.3", 100, off, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Current);
    }

    #[test]
    fn an_engine_not_replaced_yet_ends_with_when_to_restart() {
        for e in [Engine::Waiting, Engine::Stuck("download: no route".into())] {
            let l = engine_lines(&BACK, "k2", "1.2.3", &e);
            assert_eq!(l.last(), Some(&format!("Don't restart this server until `{K2_NAME} app engine status` (as k2) says ok.")));
        }
        assert!(engine_lines(&MOVED, "k2", "1.2.3", &Engine::Current).is_empty() && engine_lines(&MOVED, "k2", "1.2.3", &Engine::Unused).is_empty());
    }

    /// The daemon answers for an App that isn't running: that isn't the App.
    #[test]
    fn the_daemons_own_answer_is_not_the_apps() {
        let serve = |answer: &'static str| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let port = l.local_addr().expect("addr").port();
            let t = std::thread::spawn(move || {
                let (mut c, _) = l.accept().expect("accept");
                let mut b = [0u8; 512];
                let _ = c.read(&mut b).expect("a request");
                c.write_all(answer.as_bytes()).expect("answer");
            });
            let up = app_answers(port);
            t.join().expect("served");
            (up, port)
        };
        assert!(!serve("HTTP/1.1 503 Service Unavailable\r\n\r\nThis App is not running now.\r\n").0);
        assert!(!serve("HTTP/1.1 502 Bad Gateway\r\n\r\nThis App did not answer X.\r\n").0);
        assert!(serve("HTTP/1.1 503 Service Unavailable\r\n\r\nback soon").0, "the App's own 503");
        let (up, port) = serve("HTTP/1.1 200 OK\r\n\r\n");
        assert!(up);
        assert!(!app_answers(port), "nothing listens there now");
        assert!(!app_answers(0));
    }
}
