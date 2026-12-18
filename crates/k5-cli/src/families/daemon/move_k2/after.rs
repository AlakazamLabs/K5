//! After the daemon answers: is what should run running? The move, the move
//! back, a finished cut-off move and every run that finds nothing else to do
//! end here.
//!
//! - **Published sites** (a `--skin` site's gateway). The daemon starts each
//!   one once, at its start; one that fails then (its folder is missing, say)
//!   stays down until someone starts it.
//! - **The App engine.** The new daemon replaces it with its own version's
//!   after it answers, downloading it when it isn't staged. A restart of the
//!   computer in between can leave an App down, so a run that changed the
//!   server waits for it; any run says when it isn't confirmed.
//! - **Apps** (the `apps` rows the daemon runs).
//!
//! What should run, its name and its folder come from `k2.db`, read as the
//! daemon user and read-only. What was stopped, suspended or removed on
//! purpose isn't named. Nothing here changes the server, and the move is
//! done whatever it finds. The run ends with exit 0 only when everything was
//! checked and is as it should be: what is down is named with the command
//! that starts it, what couldn't be checked is said, and so is an App engine
//! not confirmed as the new one.

use super::{as_user, gateways, interrupt, loads, plain_path, read_below, run_root, say, show_get, show_map, systemctl, Ctx, Step, User, Value, CLI, FROM_NAME, PRODUCT};
use super::{commands::K2_NAME, get, str_field};
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a run that changed the server waits, at most (seconds; a
/// shorter `--wait` shortens each).
const SITES_WAIT: u64 = 120;
const ENGINE_WAIT: u64 = 180;
const APPS_WAIT: u64 = 120;
/// How long a run that only looks gives a site or an App that is just
/// starting (the App engine is said as it is).
const AGAIN_WAIT: u64 = 15;
/// How long an App's address has to answer: longer than the daemon takes
/// to give up on the App itself and answer for it (5 s).
const APP_ANSWER: Duration = Duration::from_secs(8);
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
    pub(super) ended: i64,
    pub(super) exit_code: Option<i64>,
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

/// Asks K2's database, as the daemon user, read-only: the rows, or why it
/// couldn't (no sqlite3, a locked or unreadable database, no such table).
fn ask(ctx: &Ctx, user: &User, k2_home: &Path, sql: &str) -> Result<Vec<Vec<String>>, String> {
    let at = k2_home.join("k2.db");
    // No database yet: nothing was ever published or installed here.
    if matches!(std::fs::symlink_metadata(&at), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        return Ok(Vec::new());
    }
    let db = at.to_string_lossy().into_owned();
    let r = as_user(ctx, user, "sqlite3", &["-init", "/dev/null", "-readonly", "-cmd", ".timeout 5000", "--", db.as_str(), sql]);
    if !r.ok {
        return Err(plain(&r.why()));
    }
    rows_of(&r.text()).ok_or_else(|| "sqlite3 answered something else".to_string())
}

/// Every `--skin` site's row, or why they couldn't be read.
pub(super) fn site_rows(ctx: &Ctx, user: &User, k2_home: &Path) -> Result<Vec<SiteRow>, String> {
    let sql = "SELECT hex(s.id), hex(s.project_id), hex(s.name), hex(coalesce(p.path, '')), hex(s.desired), hex(coalesce(s.error, '')), \
               hex(coalesce(s.last_started_at, 0)), hex(coalesce(s.last_exited_at, 0)), hex(coalesce(s.last_exit_code, '')), hex(coalesce(s.updated_at, 0)) \
               FROM published_services s LEFT JOIN projects p ON p.id = s.project_id WHERE s.kind = 'skin' ORDER BY s.name";
    ask(ctx, user, k2_home, sql)?
        .into_iter()
        .map(|r| {
            let [id, project, name, folder, desired, error, started, ended, code, updated] = <[String; 10]>::try_from(r).map_err(|_| "a row with other columns".to_string())?;
            let n = |s: &str| s.parse::<i64>().unwrap_or(0);
            Ok(SiteRow { id, project, name, folder, wanted: desired == "running", error, started: n(&started), ended: n(&ended), exit_code: code.parse().ok(), updated: n(&updated) })
        })
        .collect()
}

/// Every App's row, or why they couldn't be read.
fn app_rows(ctx: &Ctx, user: &User, k2_home: &Path) -> Result<Vec<AppRow>, String> {
    let sql = "SELECT hex(app_id), hex(state), hex(coalesce(state_reason, '')), hex(coalesce(front_port, 0)), hex(suspended_at IS NOT NULL) FROM apps ORDER BY app_id";
    ask(ctx, user, k2_home, sql)?
        .into_iter()
        .map(|r| {
            let [id, state, reason, port, suspended] = <[String; 5]>::try_from(r).map_err(|_| "a row with other columns".to_string())?;
            Ok(AppRow { id, state, reason, port: port.parse().unwrap_or(0), suspended: suspended == "1" })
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

/// `a` with each of `b` it lacks.
pub(super) fn with_sites(a: &[Site], b: &[Site]) -> Vec<Site> {
    let mut v = a.to_vec();
    v.extend(b.iter().filter(|s| !a.iter().any(|x| x.app == s.app)).cloned());
    v
}

/// The Apps either list names: `None` when neither is known.
pub(super) fn with_apps(a: Option<&[String]>, b: Option<&[String]>) -> Option<Vec<String>> {
    match (a, b) {
        (None, None) => None,
        (a, b) => {
            let mut v: Vec<String> = a.unwrap_or_default().to_vec();
            v.extend(b.unwrap_or_default().iter().filter(|x| !v.contains(x)).cloned().collect::<Vec<_>>());
            Some(v)
        }
    }
}

/// Whether a site should run, by the daemon's own row: one its owner stopped
/// (a stop clears the row's error) or removed shouldn't. The daemon itself
/// turns a site it can't publish at its start to stopped, with the error:
/// that one should run, when the error is from since the daemon started.
pub(super) fn should_run(r: &SiteRow, since: i64) -> bool {
    r.wanted || (!r.error.trim().is_empty() && r.updated >= since)
}

/// A journal line's time (`-o short-unix`) and the rest of it.
fn stamped(line: &str) -> Option<(f64, &str)> {
    let (t, rest) = line.split_once(' ')?;
    Some((t.parse().ok()?, rest))
}

/// Why the daemon couldn't start a site, from its log (`-o short-unix`
/// lines): its last start at or after `after`, when that failed.
fn why_in_log(log: &str, project: &str, name: &str, after: i64) -> Option<String> {
    let tried = format!("[publish] boot respawn {project}/{name}");
    let last = log
        .lines()
        .filter_map(stamped)
        .filter(|(t, _)| *t >= after as f64)
        .filter_map(|(_, l)| l.split_once(tried.as_str()).map(|(_, rest)| rest))
        .rfind(|rest| rest.is_empty() || rest.starts_with(' '))?;
    last.strip_prefix(" failed: ").map(plain).filter(|w| !w.is_empty())
}

/// Why a site is down, from its row and the daemon's log: only what happened
/// since the daemon started and since the site last started (an older
/// reason isn't this one).
fn site_reason(r: &SiteRow, log: &str, since: i64) -> Option<String> {
    let after = since.max(r.started);
    if !r.error.trim().is_empty() && r.updated >= after {
        return Some(plain(&r.error));
    }
    if let Some(w) = why_in_log(log, &r.project, &r.name, after) {
        return Some(w);
    }
    if r.ended >= after && r.ended > 0 {
        return Some(match r.exit_code {
            Some(c) => format!("its process exited with code {c}"),
            None => "its process ended".to_string(),
        });
    }
    None
}

/// Whether an App should run: nobody stopped, parked or suspended it, and it
/// ran before (`ran`), or the daemon means to run it (a run that only looks,
/// or one that doesn't know what ran before).
fn app_should_run(r: &AppRow, ran: Option<&[String]>, look: bool) -> bool {
    if r.suspended || matches!(r.state.as_str(), "stopped" | "parked") {
        return false;
    }
    match ran {
        Some(ran) if ran.contains(&r.id) => true,
        Some(_) if !look => false,
        _ => meant_to_run(&r.state),
    }
}

/// The Apps that run right now: the daemon means them to, and something
/// answers for each. `None` when they couldn't be read.
pub(super) fn running_apps(ctx: &Ctx, user: &User, k2_home: &Path) -> Option<Vec<String>> {
    let rows = app_rows(ctx, user, k2_home).ok()?;
    Some(rows.into_iter().filter(|r| meant_to_run(&r.state) && !r.suspended && app_answers(r.port, APP_ANSWER)).map(|r| r.id).collect())
}

/// Whether an App answers on its own address on this computer. The daemon
/// listens there for it and answers for an App that isn't running, or whose
/// program doesn't answer in time: that isn't the App. No answer at all, or
/// not an HTTP one, within `within`: it doesn't.
fn app_answers(port: u16, within: Duration) -> bool {
    if port == 0 {
        return false;
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)) else { return false };
    if s.set_read_timeout(Some(within)).is_err() || s.set_write_timeout(Some(within)).is_err() {
        return false;
    }
    if s.write_all(format!("HEAD / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    let _ = s.take(4096).read_to_end(&mut buf);
    let answer = String::from_utf8_lossy(&buf);
    answer.starts_with("HTTP/") && answer.contains("\r\n") && !daemon_answered_for_it(&answer)
}

/// The daemon's own answers for an App that isn't running, or whose program
/// doesn't answer.
fn daemon_answered_for_it(answer: &str) -> bool {
    (answer.starts_with("HTTP/1.1 503 ") && answer.contains("This App is not running now.")) || (answer.starts_with("HTTP/1.1 502 ") && answer.contains("This App did not answer "))
}

/// How far the new daemon is with the App engine.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Engine {
    /// Its own version's is installed and runs.
    Current,
    /// It runs no Apps.
    Unused,
    /// It hasn't said since it started.
    Waiting,
    /// It won't be in soon: why.
    Stuck(String),
}

/// What the daemon's `apps-engine-heal.json` says, for the daemon of
/// `version` started at `since`: only what it found since then counts.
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

/// What [`Check::look`] found: the run's closing lines, if any.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    lines: Vec<String>,
}

impl Found {
    /// Everything was checked, and is as it should be.
    pub(super) fn all_clear(&self) -> bool {
        self.lines.is_empty()
    }

    /// The run's last lines: exit 1 when there are any.
    pub(super) fn end(self) -> Step<()> {
        if self.lines.is_empty() {
            Ok(())
        } else {
            Err(self.lines)
        }
    }
}

/// What should run, to look for.
pub(super) struct Check<'a> {
    pub(super) ctx: &'a Ctx,
    pub(super) user: &'a User,
    pub(super) unit: &'a str,
    pub(super) exec: &'a str,
    pub(super) k2_home: &'a Path,
    pub(super) side: &'a Side,
    /// The version that runs now.
    pub(super) version: &'a str,
    /// When the daemon that runs now started (unix seconds): what happened
    /// before then isn't why anything is down now.
    pub(super) since: i64,
    /// This run changed the server (the move, the move back, finishing a
    /// cut-off move): it waits for what it restarted. A run that only looks
    /// says it as it is.
    pub(super) waits: bool,
    pub(super) wait: u64,
}

/// Now, in unix seconds.
pub(super) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// When the unit's main process started (unix seconds), from `/proc`: 0
/// when that can't be read.
pub(super) fn started_at(ctx: &Ctx, unit: &str) -> i64 {
    let pid = show_get(&show_map(&systemctl(ctx, &["show", unit, "-p", "MainPID"]).text()), "MainPID").to_string();
    let ticks = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| {
        let rest = s.get(s.rfind(')')? + 1..)?.to_string();
        rest.split_whitespace().nth(19)?.parse::<i64>().ok()
    });
    let btime = std::fs::read_to_string("/proc/stat").ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse::<i64>().ok()));
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    match (ticks, btime) {
        (Some(t), Some(b)) if hz > 0 && pid != "0" => b + t / hz,
        _ => 0,
    }
}

impl Check<'_> {
    fn limit(&self, secs: u64) -> u64 {
        self.wait.min(if self.waits { secs } else { AGAIN_WAIT })
    }

    /// Looks for every site and App that should run (`sites` and `apps` ran
    /// before; a run that only looks also takes the daemon's own word for
    /// what should run), waiting for each up to its limit, and for the App
    /// engine; says what is back. The closing lines: what is down, what
    /// couldn't be checked, and an App engine not confirmed as the new one.
    pub(super) fn look(&self, sites: &[Site], apps: Option<&[String]>) -> Found {
        let site_rows = site_rows(self.ctx, self.user, self.k2_home);
        let mut unread: Vec<String> = Vec::new();
        if let Err(e) = &site_rows {
            unread.push(e.clone());
        }
        let sites_down = self.sites(sites, site_rows.as_deref().ok());
        let engine = self.engine();
        let apps_down = match self.apps(apps) {
            Ok(down) => down,
            Err(e) => {
                if !unread.contains(&e) {
                    unread.push(e);
                }
                Vec::new()
            }
        };
        Found { lines: closing_lines(self.side, &self.user.name, self.unit, &sites_down, &apps_down, &unread, &engine_lines(self.side, &self.user.name, self.version, &engine, self.waits)) }
    }

    /// The sites that should run and don't, each with why.
    fn sites(&self, ran: &[Site], rows: Option<&[SiteRow]>) -> Vec<(Site, Option<String>)> {
        // A run that only looks: every site the daemon means to run too.
        let mut sites = ran.to_vec();
        if !self.waits {
            let more: Vec<Site> = rows.unwrap_or_default().iter().filter(|r| should_run(r, self.since)).map(|r| named(&Site { app: r.id.clone(), ..Site::default() }, rows)).collect();
            sites = with_sites(&sites, &more);
        }
        // With no rows to read, only a run that changed the server knows
        // they should run: they ran right before it.
        let should = |s: &Site, rows: Option<&[SiteRow]>| match rows {
            Some(rows) => rows.iter().any(|r| r.id == s.app && should_run(r, self.since)),
            None => self.waits,
        };
        let want: Vec<String> = sites.iter().filter(|s| should(s, rows)).map(|s| s.app.clone()).collect();
        let limit = self.limit(SITES_WAIT);
        let deadline = Instant::now() + Duration::from_secs(limit);
        let mut said = false;
        loop {
            // In steps: a site whose reason is known isn't waited for (the
            // daemon tries each once at its start).
            let left = deadline.saturating_duration_since(Instant::now());
            let step = if self.waits { left.min(Duration::from_secs(5)) } else { left };
            let (back, missing) = gateways::wait_back(self.exec, self.user.uid, &want, step.as_secs().max(u64::from(!step.is_zero())));
            // Read again: one may have been stopped or removed meanwhile.
            let now_rows = site_rows(self.ctx, self.user, self.k2_home).ok();
            let rows = now_rows.as_deref().or(rows);
            let missing: Vec<(&Site, Option<&SiteRow>)> =
                sites.iter().filter(|s| missing.contains(&s.app) && should(s, rows)).map(|s| (s, rows.and_then(|rows| rows.iter().find(|r| r.id == s.app)))).collect();
            let log = if missing.is_empty() { String::new() } else { self.log() };
            let down: Vec<(Site, Option<String>)> = missing.iter().map(|(s, row)| (named(s, rows), row.and_then(|r| site_reason(r, &log, self.since)))).collect();
            let given_up = !down.is_empty() && down.iter().all(|(_, why)| why.is_some());
            if down.is_empty() || given_up || Instant::now() >= deadline || interrupt::asked() {
                if self.waits {
                    for l in back {
                        say(&format!("  {l}"));
                    }
                }
                return down;
            }
            if !said && self.waits {
                say(&format!("  Waiting for {} to start every published site again (up to {limit} s) ...", self.side.product));
                said = true;
            }
        }
    }

    /// The daemon's log since it started, each line with its time.
    fn log(&self) -> String {
        let since = format!("--since=@{}", self.since);
        run_root(self.ctx, "journalctl", &["-u", self.unit, since.as_str(), "-n", "20000", "-o", "short-unix", "--no-pager"]).text()
    }

    /// The App engine as the daemon says it is (a run that changed the
    /// server waits for it).
    fn engine(&self) -> Engine {
        if !super::engine::installed(self.ctx) {
            return Engine::Unused;
        }
        let limit = if self.waits { self.limit(ENGINE_WAIT) } else { 0 };
        let state = || {
            let raw = read_below(&self.user.home, &[k2_client::paths::HOME_DIR_NAME, "apps-engine-heal.json"], 1 << 16).ok();
            engine_state(raw.and_then(|b| loads(&String::from_utf8_lossy(&b)).ok()).as_ref(), self.version, self.since)
        };
        let deadline = Instant::now() + Duration::from_secs(limit);
        let mut said = false;
        let mut now = state();
        while now == Engine::Waiting && Instant::now() < deadline && !interrupt::asked() {
            if !said {
                say(&format!("  Waiting for {} to replace the App engine (up to {limit} s) ...", self.side.product));
                said = true;
            }
            std::thread::sleep(Duration::from_millis(500));
            now = state();
        }
        if now == Engine::Current && self.waits {
            say(&format!("  The App engine is {} {}'s.", self.side.product, self.version));
        }
        now
    }

    /// The Apps that should run and don't answer, or why they couldn't be
    /// read.
    fn apps(&self, ran: Option<&[String]>) -> Result<Vec<AppRow>, String> {
        let deadline = Instant::now() + Duration::from_secs(self.limit(APPS_WAIT));
        loop {
            let rows = app_rows(self.ctx, self.user, self.k2_home)?;
            let down: Vec<AppRow> = rows.into_iter().filter(|r| app_should_run(r, ran, !self.waits) && !app_answers(r.port, APP_ANSWER)).collect();
            if down.is_empty() || Instant::now() >= deadline || interrupt::asked() {
                return Ok(down);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// What is said of the App engine (empty: it is the daemon's own, or no
/// Apps run in one).
fn engine_lines(side: &Side, user: &str, version: &str, e: &Engine, waited: bool) -> Vec<String> {
    let (p, cli) = (side.product, side.cli);
    let head = match e {
        Engine::Current | Engine::Unused => return Vec::new(),
        Engine::Waiting if waited => format!("The App engine isn't {p} {version}'s yet: {p} is still replacing it."),
        Engine::Waiting => format!("The App engine isn't confirmed as {p} {version}'s: {p} hasn't said since it started."),
        Engine::Stuck(why) => format!("The App engine isn't {p} {version}'s yet: {why}. To install it now, as {user}: {cli} app engine install"),
    };
    vec![head, format!("Don't restart this server until `{cli} app engine status` (as {user}) says ok.")]
}

/// The closing lines: the sites and Apps that are down (each with why and
/// the command that starts it), what couldn't be checked (`unread`: why),
/// then the App engine's lines, last. Empty: all clear.
fn closing_lines(side: &Side, user: &str, unit: &str, sites: &[(Site, Option<String>)], apps: &[AppRow], unread: &[String], engine: &[String]) -> Vec<String> {
    let (p, cli) = (side.product, side.cli);
    let label = |s: &Site| s.name.clone().unwrap_or_else(|| format!("on {}", plain(&s.listen)));
    let names: Vec<String> = sites.iter().map(|(s, _)| format!("the site {}", label(s))).chain(apps.iter().map(|a| format!("the App {}", plain(&a.id)))).collect();
    let mut l = Vec::new();
    if let Some((last, rest)) = names.split_last() {
        let (who, verb) = if rest.is_empty() { (last.clone(), "isn't") } else { (format!("{} and {last}", rest.join(", ")), "aren't") };
        l.push(format!("{p} is running and {}, but {who} {verb} back.", side.done));
    } else if !unread.is_empty() {
        l.push(format!("{p} is running and {}, but what should run couldn't be checked.", side.done));
    } else if !engine.is_empty() {
        l.push(format!("{p} is running and {}. Every published site and App that should run runs.", side.done));
    }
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
    for why in unread {
        l.push(format!("Couldn't read which published sites and Apps should run ({why}). Check them as {user}: {cli} app list, and {cli} publish list in each workspace folder."));
    }
    if !names.is_empty() || !unread.is_empty() {
        l.push(side.stay());
    }
    l.extend(engine.iter().cloned());
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site_row(id: &str, wanted: bool, error: &str, updated: i64) -> SiteRow {
        SiteRow { id: id.into(), project: "p-1".into(), name: "docs".into(), folder: "/home/k2/ws".into(), wanted, error: error.into(), updated, ..SiteRow::default() }
    }

    fn app_row(id: &str, state: &str) -> AppRow {
        AppRow { id: id.into(), state: state.into(), ..AppRow::default() }
    }

    /// Only what should run is looked for: a site its owner stopped (a stop
    /// clears the error) or removed isn't; one the daemon took down itself
    /// since it started is.
    #[test]
    fn a_site_stopped_on_purpose_is_not_looked_for() {
        assert!(should_run(&site_row("up", true, "", 0), 1000));
        assert!(!should_run(&site_row("stopped", false, "", 2000), 1000), "stopped by its owner");
        assert!(!should_run(&site_row("old", false, "probe failed", 500), 1000), "an error from before this daemon started");
        assert!(should_run(&site_row("taken-down", false, "hostname: no tunnel", 1000), 1000), "the daemon took it down at its start");
    }

    /// The same for Apps: crashed or not started yet is named; stopped,
    /// parked or suspended isn't. Not knowing what ran before, the daemon's
    /// word is taken.
    #[test]
    fn an_app_stopped_on_purpose_is_not_looked_for() {
        let ran = ["a".to_string()];
        for state in ["running", "restarting", "waiting_engine", "failed", "crashlooping"] {
            assert!(app_should_run(&app_row("a", state), Some(&ran), false), "{state}");
            assert!(app_should_run(&app_row("a", state), Some(&ran), true), "{state}");
        }
        for state in ["stopped", "parked"] {
            assert!(!app_should_run(&app_row("a", state), Some(&ran), true), "{state}");
        }
        assert!(!app_should_run(&AppRow { suspended: true, ..app_row("a", "running") }, Some(&ran), true));
        assert!(!app_should_run(&app_row("new", "restarting"), Some(&ran), false));
        assert!(app_should_run(&app_row("new", "restarting"), Some(&ran), true));
        assert!(!app_should_run(&app_row("new", "crashlooping"), Some(&ran), true));
        assert!(app_should_run(&app_row("new", "running"), None, false), "what ran before isn't known");
        assert!(!app_should_run(&app_row("new", "stopped"), None, false));
    }

    #[test]
    fn the_reason_is_this_starts_and_never_an_older_one() {
        let log = "1000.5 host k2-daemon[7]: t [publish] boot respawn p-1/docs\n1000.6 host k2-daemon[7]: t [publish] boot respawn p-1/docs failed: skinRoot: No such file or directory (os error 2)\n1000.7 host k2-daemon[7]: t [publish] boot respawn p-1/docs-2 failed: other\n";
        assert_eq!(why_in_log(log, "p-1", "docs", 1000).as_deref(), Some("skinRoot: No such file or directory (os error 2)"));
        assert_eq!(why_in_log(log, "p-2", "docs", 1000), None);
        assert_eq!(why_in_log(log, "p-1", "docs", 1001), None, "from before the site last started");
        assert_eq!(why_in_log(&format!("{log}1002 h d: [publish] boot respawn p-1/docs\n"), "p-1", "docs", 1000), None, "a later start with no failure");
        assert_eq!(why_in_log("1000 h d: [publish] boot respawn p-1/docs failed: a\u{1b}[2Jb\n", "p-1", "docs", 0).as_deref(), Some("a [2Jb"), "no control characters");
        // The row's own error, when it is from since; else the log; else how
        // its process ended; never anything from before.
        let r = SiteRow { error: "bind clash on boot: 127.0.0.1:1 is already in use".into(), updated: 1000, started: 900, ..site_row("x", true, "", 0) };
        assert_eq!(site_reason(&r, "", 1000).as_deref(), Some("bind clash on boot: 127.0.0.1:1 is already in use"));
        let fixed = SiteRow { error: String::new(), started: 1500, ended: 1600, exit_code: Some(137), updated: 1600, ..r.clone() };
        assert_eq!(site_reason(&fixed, log, 1000).as_deref(), Some("its process exited with code 137"), "started again after the failed start, then ended");
        let crashed = SiteRow { ended: 0, exit_code: None, ..fixed.clone() };
        assert_eq!(site_reason(&crashed, log, 1000), None, "the old start's reason isn't this one");
        let old = SiteRow { updated: 999, ..r };
        assert_eq!(site_reason(&old, "", 1000), None);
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
        let l = closing_lines(&MOVED, "k2", "k2-daemon.service", &[(s.clone(), why)], &[], &[], &[]);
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
        let l = closing_lines(&MOVED, "k2", "k2-daemon.service", &[(Site { name: None, folder: None, ..s.clone() }, None)], &[], &[], &[]).join("\n");
        assert!(l.contains("the site on 127.0.0.1:38788 isn't back.") && l.contains(&format!("in its workspace folder: {CLI} publish list")), "{l}");
        let l = closing_lines(&MOVED, "k2", "u", &[(Site { folder: Some("/home/k2/my ws".into()), ..s.clone() }, None)], &[], &[], &[]).join("\n");
        assert!(l.contains("as k2 in '/home/k2/my ws': "), "{l}");
        let l = closing_lines(&BACK, "k2", "u", &[(s, None)], &[], &[], &[]).join("\n");
        assert!(l.starts_with(&format!("{FROM_NAME} is running and the move back is done, but the site docs isn't back.")), "{l}");
        assert!(l.contains(&format!(": {K2_NAME} publish start docs")) && l.ends_with(&format!("You don't need to move again to {PRODUCT}.")), "{l}");
        assert!(closing_lines(&MOVED, "k2", "u", &[], &[], &[], &[]).is_empty(), "all clear");
    }

    #[test]
    fn an_app_that_is_down_is_named_with_its_start_command() {
        let a = AppRow { reason: "the restart failed its health gate".into(), ..app_row("shop", "restarting") };
        let l = closing_lines(&MOVED, "k2", "u", &[], &[a, app_row("api", "running")], &[], &[]);
        assert_eq!(l[0], format!("{PRODUCT} is running and the move is done, but the App shop and the App api aren't back."));
        assert_eq!(l[1], "The App shop: the restart failed its health gate");
        assert_eq!(l[3], format!("  To start it, as k2: {CLI} app restart shop"));
        assert_eq!(l[4], "The App api isn't running.");
    }

    /// What couldn't be checked is never all clear: it is said, with how to
    /// check it by hand, and the App engine's lines come last.
    #[test]
    fn what_couldnt_be_checked_is_said_and_never_all_clear() {
        let engine = engine_lines(&MOVED, "k2", "1.2.3", &Engine::Waiting, false);
        let l = closing_lines(&MOVED, "k2", "u", &[], &[], &["sqlite3 isn't installed".into()], &engine);
        assert_eq!(l[0], format!("{PRODUCT} is running and the move is done, but what should run couldn't be checked."));
        assert_eq!(l[1], format!("Couldn't read which published sites and Apps should run (sqlite3 isn't installed). Check them as k2: {CLI} app list, and {CLI} publish list in each workspace folder."));
        assert_eq!(l[3], format!("The App engine isn't confirmed as {PRODUCT} 1.2.3's: {PRODUCT} hasn't said since it started."));
        assert_eq!(l.last(), Some(&format!("Don't restart this server until `{CLI} app engine status` (as k2) says ok.")));
        assert!(Found { lines: l }.end().is_err());
        // The App engine alone: the move is done, then its lines, exit 1.
        let l = closing_lines(&MOVED, "k2", "u", &[], &[], &[], &engine);
        assert_eq!(l[0], format!("{PRODUCT} is running and the move is done. Every published site and App that should run runs."));
        assert_eq!(&l[1..], engine.as_slice());
        assert!(!Found { lines: l }.all_clear());
    }

    fn status(want: &str, at: i64, outcome: &str, installed: &str, running: &str) -> Value {
        loads(&format!("{{\"lastRun\":{at},\"outcome\":{outcome},\"installed\":{{\"version\":\"{installed}\",\"protocol\":3}},\"running\":{{\"version\":\"{running}\",\"protocol\":3}},\"want\":\"{want}\"}}")).expect("json")
    }

    /// The engine is the new daemon's only when that daemon, since it
    /// started, says both the file and the running one are: a file on disk
    /// alone never is.
    #[test]
    fn the_engine_is_current_only_when_this_daemon_says_so() {
        let ok = "{\"state\":\"installed\",\"source\":\"release\"}";
        assert_eq!(engine_state(Some(&status("1.2.3", 100, ok, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Current);
        assert_eq!(engine_state(None, "1.2.3", 100), Engine::Waiting);
        assert_eq!(engine_state(Some(&status("1.2.3", 99, ok, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Waiting, "from before this start");
        assert_eq!(engine_state(Some(&status("1.2.4", 100, ok, "1.2.4", "1.2.4")), "1.2.3", 100), Engine::Waiting, "the other product's");
        assert!(matches!(engine_state(Some(&status("1.2.3", 100, ok, "1.2.3", "1.2.2")), "1.2.3", 100), Engine::Stuck(_)), "the file is new, the running one isn't");
        let failed = status("1.2.3", 100, "{\"state\":\"failed\",\"why\":\"installed, but the running engine is v1.2.2\"}", "1.2.3", "1.2.2");
        assert_eq!(engine_state(Some(&failed), "1.2.3", 100), Engine::Stuck("installed, but the running engine is v1.2.2".into()));
        let retry = status("1.2.3", 100, "{\"state\":\"retry\",\"why\":\"download: no route\",\"afterSecs\":3600}", "1.2.2", "1.2.2");
        assert_eq!(engine_state(Some(&retry), "1.2.3", 100), Engine::Stuck("download: no route".into()));
        assert_eq!(engine_state(Some(&status("1.2.3", 100, "{\"state\":\"skipped\",\"code\":\"apps_off\"}", "1.2.2", "1.2.2")), "1.2.3", 100), Engine::Unused);
        let off = "{\"state\":\"skipped\",\"code\":\"setting_off\"}";
        assert!(matches!(engine_state(Some(&status("1.2.3", 100, off, "1.2.2", "1.2.2")), "1.2.3", 100), Engine::Stuck(_)));
        assert_eq!(engine_state(Some(&status("1.2.3", 100, off, "1.2.3", "1.2.3")), "1.2.3", 100), Engine::Current);
    }

    #[test]
    fn an_engine_not_confirmed_ends_with_when_to_restart() {
        for (e, waited) in [(Engine::Waiting, true), (Engine::Waiting, false), (Engine::Stuck("download: no route".into()), false)] {
            let l = engine_lines(&BACK, "k2", "1.2.3", &e, waited);
            assert_eq!(l.last(), Some(&format!("Don't restart this server until `{K2_NAME} app engine status` (as k2) says ok.")));
        }
        assert!(engine_lines(&MOVED, "k2", "1.2.3", &Engine::Current, true).is_empty() && engine_lines(&MOVED, "k2", "1.2.3", &Engine::Unused, false).is_empty());
    }

    #[test]
    fn the_lists_join_without_doubles() {
        let s = |a: &str| Site { app: a.into(), ..Site::default() };
        assert_eq!(with_sites(&[s("a"), s("b")], &[s("b"), s("c")]), [s("a"), s("b"), s("c")]);
        let v = |x: &[&str]| x.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(with_apps(Some(&v(&["a"])), Some(&v(&["a", "b"]))), Some(v(&["a", "b"])));
        assert_eq!(with_apps(None, Some(&v(&["b"]))), Some(v(&["b"])));
        assert_eq!(with_apps(None, None), None);
    }

    /// One answer from a server on a free port, then what `app_answers`
    /// made of it.
    fn answered(answer: Option<&'static str>, within: Duration) -> bool {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = l.local_addr().expect("addr").port();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().expect("accept");
            let mut b = [0u8; 512];
            let _ = c.read(&mut b).expect("a request");
            match answer {
                Some(a) => c.write_all(a.as_bytes()).expect("answer"),
                // Holds the connection open past `within`, saying nothing.
                None => std::thread::sleep(within + Duration::from_millis(500)),
            }
        });
        let up = app_answers(port, within);
        t.join().expect("served");
        up
    }

    /// The daemon answers for an App that isn't running: that isn't the App.
    /// No answer in time, or not an HTTP one, isn't either.
    #[test]
    fn only_the_apps_own_answer_is_the_app() {
        let w = Duration::from_secs(2);
        assert!(!answered(Some("HTTP/1.1 503 Service Unavailable\r\n\r\nThis App is not running now.\r\n"), w));
        assert!(!answered(Some("HTTP/1.1 502 Bad Gateway\r\n\r\nThis App did not answer X.\r\n"), w));
        assert!(answered(Some("HTTP/1.1 503 Service Unavailable\r\n\r\nback soon"), w), "the App's own 503");
        assert!(answered(Some("HTTP/1.1 200 OK\r\n\r\n"), w));
        assert!(!answered(None, w), "nothing within the time");
        assert!(!answered(Some(""), w), "closed without an answer");
        assert!(!answered(Some("garbage"), w));
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = l.local_addr().expect("addr").port();
        drop(l);
        assert!(!app_answers(port, w), "nothing listens there");
        assert!(!app_answers(0, w));
        assert!(APP_ANSWER > Duration::from_secs(5), "shorter than the daemon takes to answer for an App");
    }
}
