//! Admission, each run from its start to its release, and recovery.
//!
//! Plain threads and blocking calls: the HTTP side calls in from its
//! blocking pool.
//! - the **starter** thread starts what [`Sched`] lets start, after asking
//!   root's Ready again each time (nothing starts while root isn't ready, or
//!   doesn't offer the run's network and size);
//! - the **keeper** thread writes the heartbeat and holds the source wait.
//!   It never waits on root;
//! - the **sweeper** thread deletes old files and run records;
//! - the **switch** thread stops a VM at its boot or time limit, stops every
//!   VM once the kill switch says so, and notes which VMs' streams are open.
//!   It waits on neither root, the database nor the queue;
//! - each started run has a thread of its own ([`Service::run`]): VmStart,
//!   the guest session, VmStop, the run's end in the ledger, then VmRelease
//!   until root says released. Only then is its room free.
//!
//! **Lock order.** `sched` first, then `live` or the store. Every change of
//! a run's state from waiting to queued, queued to starting, or waiting to
//! ended is made under the `sched` lock, so a cancel and a start never both
//! take one run.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use k2_node::admin::jobs::{JobAnswer, JobOp};
use k2_node::admin::server::job_request;
use k2_node::admin::vm::{VmMemory, VmNetwork, VmSize, RUNTIME_SLACK_SECS};
use k2_node::admin::vmlease::VM_HOST_FULL;
use k2_node::admin::vmops::{VmRelease, VmStartOp};
use k2_node::node::vmexec::clean;
use k2_node::node::vmguest::{self, read_guest, send_cancel_until, send_job_until, Sink};
use k2_node::util::now;
use k2_node_proto::crypto::{hex, random_bytes};
use k5_guest_proto::{Caps, Check, HostFrame, ProtoError, Start, Stats, Untrusted};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{Config, Limits, Pepper};
use crate::grant::Signer;
use crate::kill;
use crate::log;
use crate::logdisk::{self, LogDisk, Room};
use crate::runlog;
use crate::sched::{Item, Sched};
use crate::store::{self, End, NewRun, Refused, Run, Store, Token, Vm};
use crate::vmend::{self, VmEnd};

/// The longest a run may take, and the default (the contract).
pub const TIMEOUT_MAX: u64 = 7200;
/// How long root may take to start a VM (it copies drives).
pub const VM_START_WAIT: Duration = Duration::from_secs(300);
pub const LABEL_MAX: usize = 120;
/// A run's argv as JSON, in bytes: it is kept with the run's record (the
/// contract). Longer input goes in the source or the env.
pub const ARGV_BYTES: usize = 32 * 1024;
/// Zero retention: a run's source and log are gone at most this long after
/// its end (seconds), sooner once a follower read the log to its end.
pub const ZERO_RETENTION_MAX: u64 = 600;
/// Token checks at once, for requests nobody is known for yet. A check
/// takes the database's one lock for a moment: more at once only wait.
const AUTH_AT_ONCE: usize = 8;
/// How much room a log takes at a time (at most the run's own cap).
const LOG_STEP: u64 = 1 << 20;
/// How often the sweeper deletes what is old.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60);
// Zero retention's bound holds only if a sweep comes inside it.
const _: () = assert!(SWEEP_EVERY.as_secs() < ZERO_RETENTION_MAX);

/// From root's "started" to the guest's Ready.
const BOOT: Duration = Duration::from_secs(30);
/// What the guest gets past the time limit to report its own timeout
/// (SIGTERM, 5 s, SIGKILL).
const GRACE: Duration = Duration::from_secs(10);
/// The session gives up by itself this long after the switch thread should
/// have stopped it.
const LAST: Duration = Duration::from_secs(5);
/// What is left of root's own slack after all of these. Root's clock starts
/// with the VM's unit, a little before this service hears of it, and a busy
/// host's threads run late.
const HEADROOM: Duration = Duration::from_secs(15);
// Every limit here comes before root stops the VM's unit for its time.
const _: () = assert!(BOOT.as_secs() + GRACE.as_secs() + LAST.as_secs() + HEADROOM.as_secs() <= RUNTIME_SLACK_SECS);

/// The service's clocks. Tests shorten them; the config doesn't.
#[derive(Debug, Clone)]
pub struct Tuning {
    /// [`BOOT`].
    pub boot: Duration,
    /// [`GRACE`].
    pub grace: Duration,
    /// How long a run waits for its source, and one upload may take.
    pub source_wait: Duration,
    pub upload_max: Duration,
    /// At most 10 s: what a crash can leave out of the ledger.
    pub heartbeat: Duration,
    pub tick: Duration,
    pub release_poll: Duration,
    /// How old a Ready an admission may use.
    pub ready_age: Duration,
    /// After root said its host is full: no start for this long, or until
    /// a VM is released.
    pub host_full: Duration,
    // HTTP.
    pub header_read: Duration,
    /// A request body or a response that stops moving.
    pub stall: Duration,
    pub ping: Duration,
    /// How long after a VM's stream was last open root's word on the VM
    /// still counts as the host's end. Under root's [`vmend::VM_END_SETTLE`]:
    /// after that the unit may show root's own stop of a guest that went on.
    pub end_look: Duration,
    /// How often the token of an open log stream or upload is checked again.
    pub stream_check: Duration,
    /// How long a request may wait for its token to be checked.
    pub auth_wait: Duration,
    /// Taken off what the file system says is free: a test's disk that
    /// fills up.
    pub used_elsewhere: Arc<AtomicU64>,
    /// How often the free space was looked at: tests count an upload's
    /// looks.
    pub space_looks: Arc<AtomicU64>,
}

impl Default for Tuning {
    fn default() -> Self {
        let s = Duration::from_secs;
        Tuning {
            boot: BOOT,
            grace: GRACE,
            source_wait: s(900),
            upload_max: s(3600),
            heartbeat: s(5),
            tick: Duration::from_millis(200),
            release_poll: Duration::from_millis(250),
            ready_age: s(2),
            host_full: s(2),
            header_read: s(15),
            stall: s(30),
            ping: s(15),
            end_look: Duration::from_millis(2500),
            stream_check: s(30),
            auth_wait: s(5),
            used_elsewhere: Arc::default(),
            space_looks: Arc::default(),
        }
    }
}

// ── Refusals ──────────────────────────────────────────────────────────

/// Every error code and its status: the contract's, and `internal`.
pub const CODES: [(&str, u16); 16] = [
    ("bad_request", 400),
    ("token_bad", 401),
    ("cap_reached", 402),
    ("token_scope", 403),
    ("size_too_big", 403),
    ("account_held", 403),
    ("not_found", 404),
    ("run_state", 409),
    ("source_too_big", 413),
    ("queue_full", 429),
    ("rate", 429),
    ("source_quota", 429),
    ("closed", 503),
    ("not_ready", 503),
    ("no_space", 503),
    ("internal", 500),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiErr {
    pub code: &'static str,
    pub message: String,
    pub retry_after_secs: Option<u64>,
}

pub type Api<T> = Result<T, ApiErr>;

/// `code` is one of [`CODES`].
pub fn err(code: &'static str, message: impl Into<String>) -> ApiErr {
    ApiErr { code, message: message.into(), retry_after_secs: None }
}

impl ApiErr {
    fn retry(mut self, secs: u64) -> Self {
        self.retry_after_secs = Some(secs);
        self
    }
    pub fn status(&self) -> u16 {
        CODES.iter().find(|(c, _)| *c == self.code).map_or(500, |(_, s)| *s)
    }
    pub fn json(&self) -> Value {
        let mut e = json!({ "code": self.code, "message": self.message });
        if let Some(s) = self.retry_after_secs {
            e["retry_after_secs"] = json!(s);
        }
        json!({ "error": e })
    }
}

/// Our own failure: the detail goes to the service's log, not the client.
pub fn internal(e: impl std::fmt::Display) -> ApiErr {
    log(&format!("internal: {e}"));
    err("internal", "something failed on our side")
}

/// Every reason the service itself gives a run's end.
pub const REASONS: [&str; 14] = [
    // Not billed, though it may have been Ready: the host's or ours.
    "host_fault",
    "service_closed",
    "service_restarted",
    "internal",
    // Never Ready, so nothing to bill.
    "vm_start_failed",
    "no_boot",
    "source_timeout",
    "token_bad",
    // Billed from the Ready, if there was one.
    "cancelled",
    "guest_lost",
    "guest_protocol",
    "output_too_big",
    "vm_out_of_memory",
    "vm_crashed",
];

// ── One open run ──────────────────────────────────────────────────────

/// Why the service stopped a run (the first reason counts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Why {
    User,
    /// The kill switch.
    Closed,
    Timeout,
    NoBoot,
    /// Its start couldn't be written to the ledger: it must not run on
    /// unrecorded.
    Ledger,
    /// The job couldn't be sent.
    Source,
}

/// A stop, and what it came upon.
#[derive(Debug, Clone, Copy)]
struct Stop {
    why: Why,
    at: Instant,
    /// The VM's stream had ended by then: the run was over, and this stop
    /// didn't end it.
    late: bool,
}

/// How a started run's VM went.
enum Went<'a> {
    /// To an end: it is closed and its VM let go.
    End(End),
    /// Root's host had no seat (`vm_host_full`): nothing was made, and the
    /// run goes back to the front of its line with its job. Its start counts
    /// as going on until it is back there.
    Full(Job, Starting<'a>),
}

/// What the guest gets. No `Debug`: `env` is the client's secret.
struct Job {
    start: Start,
    source: bool,
}

/// A run that hasn't ended.
pub struct Live {
    id: String,
    account: String,
    job: Mutex<Option<Job>>,
    created: Instant,
    awaiting: AtomicBool,
    uploading: AtomicBool,
    /// It ended: an upload still going on stops at its next bytes.
    over: AtomicBool,
    stop: OnceLock<Stop>,
    /// The kill switch stopped it, whatever stopped it first.
    closed: AtomicBool,
    /// Interrupts the guest session.
    cancel: AtomicBool,
    /// Root said the VM started.
    booting: OnceLock<Instant>,
    ready: OnceLock<Instant>,
    /// Its VM's stream while the session goes on, and when it was last seen
    /// open (the switch thread looks, whatever the session waits for).
    stream: Mutex<Option<(UnixStream, Instant)>>,
    timeout: Duration,
    /// A VM was asked for: the kill switch stops it. Changed and read under
    /// its lock with the stop, so a run put back in line is never stopped
    /// as started ([`Live::unstart`], [`Live::stop_started`]).
    started: Mutex<bool>,
    /// Changes when the log grows or the run ends.
    news: tokio::sync::watch::Sender<()>,
}

impl Live {
    fn new(id: String, account: String, timeout: Duration, awaiting: bool) -> Self {
        Live {
            id,
            account,
            timeout,
            created: Instant::now(),
            awaiting: AtomicBool::new(awaiting),
            uploading: AtomicBool::new(false),
            over: AtomicBool::new(false),
            stop: OnceLock::new(),
            closed: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            booting: OnceLock::new(),
            ready: OnceLock::new(),
            stream: Mutex::new(None),
            started: Mutex::new(false),
            news: tokio::sync::watch::Sender::new(()),
            job: Mutex::new(None),
        }
    }
    /// Stop the run if a VM was asked for it.
    fn stop_started(&self, why: Why) {
        let started = lock(&self.started);
        if *started {
            self.stop(why);
        }
    }
    /// Back in line: the stop that came first, if one did; else not started
    /// from here on, so no stop of started runs reaches it.
    fn unstart(&self) -> Option<Stop> {
        let mut started = lock(&self.started);
        let s = self.stopped();
        if s.is_none() {
            *started = false;
        }
        s
    }
    /// Stop the run. One whose VM's stream has ended already is left to
    /// find that out by itself, which takes no time: what is still to be
    /// read from the stream, and root's word on the VM, say how it ended.
    fn stop(&self, why: Why) {
        if why == Why::Closed {
            self.closed.store(true, Ordering::SeqCst);
        }
        // Our own step failed: that ends the run whatever its VM did.
        let own = matches!(why, Why::Ledger | Why::Source);
        let late = !own && lock(&self.stream).as_ref().is_some_and(|(ch, _)| hung_up(ch));
        let _ = self.stop.set(Stop { why, at: Instant::now(), late });
        if !late {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }
    fn stopped(&self) -> Option<Stop> {
        self.stop.get().copied()
    }
    /// Look at its VM's stream: still open now?
    fn look(&self) {
        if let Some((ch, at)) = lock(&self.stream).as_mut() {
            // The time first: open after it, so open at it.
            let t = Instant::now();
            if !hung_up(ch) {
                *at = t;
            }
        }
    }
    /// From its Ready to when its stream was last seen open; `None` before
    /// the Ready and once the session has ended.
    fn ran_ms(&self) -> Option<u64> {
        let ready = *self.ready.get()?;
        let open = lock(&self.stream).as_ref().map(|(_, at)| *at)?;
        Some(open.saturating_duration_since(ready).as_millis() as u64)
    }
    fn tell(&self) {
        self.news.send_modify(|_| {});
    }
}

/// The body of `POST /v1/runs`. No `Debug`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    argv: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    cwd: String,
    #[serde(default = "default_size")]
    size: String,
    #[serde(default = "default_timeout")]
    timeout_secs: u64,
    #[serde(default = "default_network")]
    network: String,
    #[serde(default)]
    source: bool,
    #[serde(default)]
    label: String,
}

fn default_size() -> String {
    "m".into()
}
fn default_timeout() -> u64 {
    TIMEOUT_MAX
}
fn default_network() -> String {
    "public".into()
}

/// A body that doesn't parse, without quoting a value from it (serde's
/// message for a wrong type holds the value, which may be a secret).
fn parse_error(e: &serde_json::Error) -> String {
    let text = e.to_string();
    if text.starts_with("unknown field") || text.starts_with("missing field") {
        return clean(&text, 300);
    }
    format!("the body isn't a run (line {}, column {})", e.line(), e.column())
}

/// The upload slot of one run: one upload at a time, and no half file left.
pub struct Upload {
    live: Arc<Live>,
    account: String,
    token: String,
    disk: Arc<Mutex<Disk>>,
    pub part: PathBuf,
    /// When the whole upload must be in.
    pub until: Duration,
    /// Its bytes are counted in the disk budget so far.
    counted: u64,
    /// The run took the source: its bytes stay counted until it's gone.
    done: bool,
}

impl Upload {
    /// Its run hasn't ended, or the upload stops.
    pub fn still_open(&self) -> Api<()> {
        if self.live.over.load(Ordering::SeqCst) {
            return Err(err("run_state", "the run ended during the upload"));
        }
        Ok(())
    }

    /// `n` bytes are in: within the disk budget and beside the free space
    /// the disk keeps, and its run still open, or the upload stops.
    pub fn count(&mut self, n: u64, svc: &Service) -> Api<()> {
        self.still_open()?;
        svc.space()?;
        if n > self.counted {
            lock(&self.disk).take(&upload_key(&self.live.id), &self.account, n - self.counted, &svc.budget())?;
            self.counted = n;
        }
        Ok(())
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.part);
        if !self.done {
            lock(&self.disk).free(&upload_key(&self.live.id));
        }
        self.live.uploading.store(false, Ordering::SeqCst);
    }
}

/// What an upload's bytes are counted under until its run takes them. A
/// run that ends meanwhile doesn't free them: the open file holds its
/// bytes until the upload stops.
fn upload_key(id: &str) -> String {
    format!("{id}.part")
}

/// The account's share first: it is the more precise answer.
fn past_budget(total: u64, mine: u64, n: u64, b: &Budget) -> Option<ApiErr> {
    if mine.saturating_add(n) > b.per_account {
        return Some(err("source_quota", format!("this account's sources waiting to run may hold {} bytes at most", b.per_account)).retry(60));
    }
    if total.saturating_add(n) > b.total {
        return Some(err("no_space", "the host has no room for more sources now").retry(60));
    }
    None
}

type Counts = Arc<Mutex<HashMap<String, usize>>>;

/// One of what an account may have only so many of at once: a long request
/// ([`Service::stream`]), a connection ([`Service::connection`]).
pub struct Counted {
    counts: Counts,
    account: String,
}

impl Counted {
    /// `None`: the account has `max` already.
    fn one(counts: &Counts, account: &str, max: usize) -> Option<Self> {
        let mut m = lock(counts);
        let n = m.entry(account.to_string()).or_default();
        if *n >= max {
            return None;
        }
        *n += 1;
        Some(Counted { counts: counts.clone(), account: account.to_string() })
    }
    pub fn is(&self, account: &str) -> bool {
        self.account == account
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        let mut m = lock(&self.counts);
        if let Some(n) = m.get_mut(&self.account) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                m.remove(&self.account);
            }
        }
    }
}

/// What sources may hold on disk.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub total: u64,
    pub per_account: u64,
}

/// The bytes of sources on disk now, uploads going on included: a source
/// is counted from its first byte until it is deleted, which is once its
/// VM has it, or at its run's end.
#[derive(Debug, Default)]
pub struct Disk {
    total: u64,
    accounts: HashMap<String, u64>,
    runs: HashMap<String, (String, u64)>,
}

impl Disk {
    fn take(&mut self, id: &str, account: &str, n: u64, b: &Budget) -> Api<()> {
        let mine = self.accounts.get(account).copied().unwrap_or(0);
        if let Some(e) = past_budget(self.total, mine, n, b) {
            return Err(e);
        }
        self.total += n;
        *self.accounts.entry(account.to_string()).or_default() += n;
        self.runs.entry(id.to_string()).or_insert_with(|| (account.to_string(), 0)).1 += n;
        Ok(())
    }

    /// An upload's bytes are its run's now.
    fn keep(&mut self, id: &str) {
        if let Some(n) = self.runs.remove(&upload_key(id)) {
            self.runs.insert(id.to_string(), n);
        }
    }

    fn free(&mut self, id: &str) {
        let Some((account, n)) = self.runs.remove(id) else { return };
        self.total = self.total.saturating_sub(n);
        if let Some(a) = self.accounts.get_mut(&account) {
            *a = a.saturating_sub(n);
            if *a == 0 {
                self.accounts.remove(&account);
            }
        }
    }

    /// Bytes counted now, in all and for `account`.
    pub fn used(&self, account: &str) -> (u64, u64) {
        (self.total, self.accounts.get(account).copied().unwrap_or(0))
    }
}

// ── The service ───────────────────────────────────────────────────────

/// What root's Ready offers: networks and sizes, and each size's memory
/// (empty: root doesn't say it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub networks: Vec<VmNetwork>,
    pub sizes: Vec<VmSize>,
    pub memory: Vec<VmMemory>,
}

impl Offer {
    fn has(&self, network: VmNetwork, size: VmSize) -> bool {
        self.networks.contains(&network) && self.sizes.contains(&size)
    }
}

type Offered = Result<Offer, String>;

pub struct Service {
    pub cfg: Config,
    pub tune: Tuning,
    pub store: Store,
    pepper: Pepper,
    signer: Signer,
    sched: Mutex<Sched>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// Something may start now.
    wake: (Mutex<bool>, Condvar),
    ready: Mutex<Option<(Instant, Offered)>>,
    /// Held while asking root for the next one, never while reading the
    /// last.
    asking: Mutex<()>,
    /// Root said its host is full: no start before this.
    full_until: Mutex<Option<Instant>>,
    /// Root said its host is full, and hasn't taken a start since: one
    /// start at a time.
    probe: AtomicBool,
    /// Starts taken by the starter that root hasn't answered yet.
    starting: AtomicUsize,
    /// Account to this minute and its requests.
    rate: Mutex<HashMap<String, (i64, u32)>>,
    /// Sources on disk.
    disk: Arc<Mutex<Disk>>,
    /// Logs on disk.
    logs: Mutex<LogDisk>,
    /// Runs whose log was deleted for room, not yet written down.
    evicted: Mutex<Vec<String>>,
    /// Long requests going on, per account.
    streams: Counts,
    /// Connections, per account.
    connections: Counts,
    /// Token checks going on.
    pub auths: tokio::sync::Semaphore,
    /// One service per data dir.
    _lock: std::fs::File,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn retry_until_ok(what: &str, mut f: impl FnMut() -> Result<(), String>) {
    while let Err(e) = f() {
        log(&format!("{what}: {e}; trying again"));
        std::thread::sleep(Duration::from_secs(1));
    }
}

impl Service {
    /// Open the data, end what a restart left open, and start working.
    pub fn start(cfg: Config, tune: Tuning) -> Result<Arc<Self>, String> {
        cfg.open_data_dir()?;
        let guard = std::fs::File::create(cfg.data_dir.join("lock")).map_err(|e| format!("lock file: {e}"))?;
        guard.try_lock().map_err(|e| format!("{}: another k5c-svc runs on it ({e})", cfg.data_dir.display()))?;
        let signer = Signer::new(cfg.grant_key()?, &cfg.grant_kid, &cfg.host_id, &cfg.image)?;
        let s = Arc::new(Service {
            store: Store::open(&cfg.db())?,
            pepper: cfg.pepper()?,
            signer,
            sched: Mutex::new(Sched::new(cfg.cap(), cfg.limits.running)),
            live: Mutex::default(),
            wake: (Mutex::new(true), Condvar::new()),
            ready: Mutex::default(),
            asking: Mutex::default(),
            full_until: Mutex::default(),
            probe: AtomicBool::new(false),
            starting: AtomicUsize::new(0),
            rate: Mutex::default(),
            disk: Arc::default(),
            logs: Mutex::default(),
            evicted: Mutex::default(),
            streams: Arc::default(),
            connections: Arc::default(),
            auths: tokio::sync::Semaphore::new(AUTH_AT_ONCE),
            _lock: guard,
            cfg,
            tune,
        });
        match fs_bytes(&s.cfg.data_dir) {
            Ok((_, total)) => too_much_for(total, &s.cfg.limits).iter().for_each(|w| log(w)),
            Err(e) => log(&format!("the size of {}'s disk: {e}", s.cfg.data_dir.display())),
        }
        // Not worth staying down for: the next start tries again.
        if let Err(e) = s.store.shrinkable() {
            log(&format!("make the database shrinkable: {e}"));
        }
        s.recover()?;
        let (a, b) = (s.clone(), s.clone());
        spawn("k5c-starter", move || a.starter())?;
        spawn("k5c-keeper", move || b.keeper())?;
        let c = s.clone();
        spawn("k5c-switch", move || c.switch())?;
        let d = s.clone();
        spawn("k5c-sweeper", move || d.sweeper())?;
        Ok(s)
    }

    /// After a crash or a restart: every open run is over (its env and its
    /// guest's channel went with the old process). Its ledger closes at the
    /// last moment it is known to have run (one that had its whole time by
    /// then ends as its `timeout`), and its VM keeps its room until root
    /// released it. No run is open now, so no source or half upload
    /// is of use: all of them go.
    fn recover(self: &Arc<Self>) -> Result<(), String> {
        for r in self.store.open_runs()? {
            let at = r.ready_at.map_or_else(now, |t| t + (r.ran_ms / 1000) as i64);
            let end = if r.ready_at.is_some() && r.ran_ms >= r.timeout_secs.saturating_mul(1000) {
                End { at, ..stopped(Why::Timeout, r.ran_ms) }
            } else {
                End { ran_ms: r.ran_ms, at, ..ours("service_restarted", "the service restarted during the run") }
            };
            self.store.run_end(&r.id, &end)?;
            log(&format!("run {}: ended, the service restarted", r.id));
        }
        self.drop_stray_sources()?;
        self.count_logs()?;
        for r in self.store.unreleased()? {
            let Some(vm) = r.vm else { continue };
            lock(&self.sched).reserve(&r.id, &r.account_id, r.size);
            let s = self.clone();
            spawn("k5c-release", move || s.let_go(&r.id, &vm))?;
        }
        Ok(())
    }

    fn src_path(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("src").join(format!("{id}.tar"))
    }
    fn part_path(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("src").join(format!("{id}.part"))
    }
    pub fn log_path(&self, id: &str) -> PathBuf {
        self.cfg.data_dir.join("logs").join(id)
    }

    fn live(&self, id: &str) -> Option<Arc<Live>> {
        lock(&self.live).get(id).cloned()
    }

    fn budget(&self) -> Budget {
        Budget { total: self.cfg.limits.source_disk_bytes, per_account: self.cfg.limits.source_disk_per_account }
    }

    /// Delete a run's source, whole or half, and stop counting it.
    fn drop_source(&self, id: &str) {
        for p in [self.src_path(id), self.part_path(id)] {
            if let Err(e) = std::fs::remove_file(&p) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log(&format!("run {id}: delete its source: {e}"));
                }
            }
        }
        lock(&self.disk).free(id);
    }

    /// Delete every file in `src/` whose run isn't open: nothing will read
    /// it. Listed before the open runs are, so a run that opens meanwhile
    /// keeps its upload.
    fn drop_stray_sources(&self) -> Result<(), String> {
        let dir = self.cfg.data_dir.join("src");
        let names: Vec<String> = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect();
        let open: HashSet<String> = lock(&self.live).keys().cloned().collect();
        for name in names {
            let id = name.split('.').next().unwrap_or_default();
            if !open.contains(id) {
                let _ = std::fs::remove_file(dir.join(&name));
            }
        }
        // And what is counted for a run that isn't open: under the `live`
        // lock, so a run opened meanwhile isn't taken for gone.
        let live = lock(&self.live);
        let mut d = lock(&self.disk);
        let gone: Vec<String> = d.runs.keys().filter(|id| !id.ends_with(".part") && !live.contains_key(*id)).cloned().collect();
        for id in gone {
            d.free(&id);
        }
        Ok(())
    }

    /// At the start: count the logs that are there, and delete a file no
    /// ended run has.
    fn count_logs(&self) -> Result<(), String> {
        let mut logs = lock(&self.logs);
        for (id, account) in self.store.ended_with_files()? {
            if let Ok(m) = std::fs::metadata(self.log_path(&id)) {
                logs.settle(&id, &account, m.len());
                logs.ended(&id);
            }
        }
        let dir = self.cfg.data_dir.join("logs");
        for e in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.filter_map(Result::ok) {
            if !e.file_name().to_str().is_some_and(|id| logs.has(id)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        Ok(())
    }

    /// `n` more bytes for an open run's log, if they fit: in its account's
    /// share, in all, and beside the free space the disk keeps. Older logs
    /// go for it ([`logdisk`]). Never waits on the database.
    fn log_room(&self, live: &Live, n: u64) -> bool {
        let l = &self.cfg.limits;
        let budget = logdisk::Budget { total: l.log_disk_bytes, per_account: l.log_disk_per_account };
        loop {
            let free = match self.free() {
                Ok(f) => f,
                Err(e) => {
                    log(&format!("free space of {}: {e}", self.cfg.data_dir.display()));
                    return false;
                }
            };
            let short = l.min_free_bytes.saturating_add(n).saturating_sub(free);
            let room = lock(&self.logs).grow(&live.id, &live.account, n, &budget, short);
            match room {
                Room::Yes => return true,
                Room::No => return false,
                Room::Delete(old) => {
                    if let Err(e) = std::fs::remove_file(self.log_path(&old)) {
                        log(&format!("run {old}: delete its log for room: {e}"));
                    }
                    log(&format!("run {old}: its log went to make room for {}'s", live.id));
                    lock(&self.evicted).push(old);
                }
            }
        }
    }

    /// Logs on disk now: in all, and `account`'s.
    pub fn logs_used(&self, account: &str) -> (u64, u64) {
        lock(&self.logs).used(account)
    }

    fn free(&self) -> std::io::Result<u64> {
        Ok(fs_bytes(&self.cfg.data_dir)?.0.saturating_sub(self.tune.used_elsewhere.load(Ordering::SeqCst)))
    }

    /// Room on the data dir's file system for the database, logs and sources:
    /// below `min_free_bytes`, nothing new is taken.
    fn space(&self) -> Api<()> {
        self.tune.space_looks.fetch_add(1, Ordering::Relaxed);
        match self.free() {
            Ok(n) if n >= self.cfg.limits.min_free_bytes => Ok(()),
            Ok(_) => Err(err("no_space", "the host is short of disk space now").retry(60)),
            Err(e) => Err(internal(format!("free space of {}: {e}", self.cfg.data_dir.display()))),
        }
    }

    /// Sources on disk now: in all, and `account`'s.
    pub fn sources_used(&self, account: &str) -> (u64, u64) {
        lock(&self.disk).used(account)
    }

    fn wake(&self) {
        *lock(&self.wake.0) = true;
        self.wake.1.notify_all();
    }

    // ── Root ──────────────────────────────────────────────────────────

    /// The networks and sizes a VM may have now, from root's Ready at most
    /// `age` old.
    /// An error: no VM may start (fail closed on anything but a clear yes).
    pub fn offer(&self, age: Duration) -> Offered {
        let fresh = || lock(&self.ready).as_ref().filter(|(at, _)| at.elapsed() <= age).map(|(_, r)| r.clone());
        // An answer young enough never waits for a question going on (the
        // starter asks before every start).
        if let Some(r) = fresh() {
            return r;
        }
        // One question at a time, and the others take its answer.
        let _asking = lock(&self.asking);
        if let Some(r) = fresh() {
            return r;
        }
        let r = match job_request(&self.cfg.executor_socket, &JobOp::Ready, &[], Duration::from_secs(10)) {
            Ok(JobAnswer::Ready { microvm: Some(m), .. }) if !m.ready => Err(m.why.unwrap_or_else(|| "no reason given".into())),
            Ok(JobAnswer::Ready { microvm: Some(m), .. }) if !m.grant_kids.iter().any(|k| k == self.signer.kid()) => Err(format!("our grant key {} isn't pinned", self.signer.kid())),
            Ok(JobAnswer::Ready { microvm: Some(m), .. }) => Ok(Offer { networks: m.networks, sizes: m.sizes, memory: m.memory }),
            Ok(JobAnswer::Ready { microvm: None, .. }) => Err("root has no [microvm] section".into()),
            Ok(_) => Err("root's answer isn't Ready".into()),
            Err(e) => Err(format!("{}: {}", e.code, e.message)),
        };
        // Admission and the starter count each VM's memory by root's word
        // (root not ready: nothing starts, the last word stays). Set before
        // the answer is kept: whoever takes the answer finds its memory
        // counted.
        if let Ok(o) = &r {
            lock(&self.sched).set_root_memory(&o.memory);
        }
        let mut last = lock(&self.ready);
        if last.as_ref().is_none_or(|(_, old)| *old != r) {
            log(&match &r {
                Ok(o) => format!("root is ready; networks {:?}, sizes {:?}; {}", o.networks, o.sizes, self.memory_line(&o.memory)),
                Err(e) => format!("root isn't ready: {e}"),
            });
        }
        *last = Some((Instant::now(), r.clone()));
        drop(last);
        r
    }

    /// Whose numbers each VM's memory is counted by, for the log.
    fn memory_line(&self, memory: &[VmMemory]) -> String {
        if memory.is_empty() {
            return format!("root doesn't say each size's memory: each VM counts its RAM and [capacity] vm_overhead_mib = {} MiB", self.cfg.capacity.vm_overhead_mib);
        }
        let each: Vec<String> = memory.iter().map(|m| format!("{} {}+{}", m.size.label(), m.guest_mib, m.overhead_mib)).collect();
        format!("each VM's memory as root says it (RAM+overhead, MiB): {}", each.join(", "))
    }

    // ── Admission ─────────────────────────────────────────────────────

    /// The caller's token.
    pub fn auth(&self, presented: &str) -> Api<Token> {
        self.store.auth(&self.pepper, presented, now()).map_err(internal)?.ok_or_else(|| err("token_bad", "the token isn't valid"))
    }

    /// One more request of `account`'s this minute.
    pub fn rate(&self, account: &str) -> Api<()> {
        let minute = now() / 60;
        let mut rate = lock(&self.rate);
        rate.retain(|_, (m, _)| *m == minute);
        let n = &mut rate.entry(account.to_string()).or_insert((minute, 0)).1;
        *n += 1;
        if *n > self.cfg.limits.requests_per_min {
            return Err(err("rate", "too many requests").retry((60 - now() % 60) as u64));
        }
        Ok(())
    }

    pub fn run_row(&self, account: &str, id: &str) -> Api<Run> {
        self.store.run(account, id).map_err(internal)?.ok_or_else(|| err("not_found", "no such run"))
    }

    /// One more long request (a log stream, an upload) of `account`'s, if it
    /// has fewer than `streams_per_account`. It ends when the guard is
    /// dropped.
    pub fn stream(&self, account: &str) -> Api<Counted> {
        let max = self.cfg.limits.streams_per_account;
        Counted::one(&self.streams, account, max).ok_or_else(|| err("rate", format!("this account has {max} log streams and uploads going on already")).retry(15))
    }

    /// One more connection of `account`'s, from its first request to its
    /// close: so slow bodies, unread answers and idle connections of one
    /// account can't take every connection.
    pub fn connection(&self, account: &str) -> Api<Counted> {
        let max = self.cfg.limits.connections_per_account;
        Counted::one(&self.connections, account, max).ok_or_else(|| err("rate", format!("this account has {max} connections open already")).retry(15))
    }

    /// `account`'s connections now.
    pub fn connections_used(&self, account: &str) -> usize {
        lock(&self.connections).get(account).copied().unwrap_or(0)
    }

    /// A request found no turn to have its token checked.
    pub fn too_busy(&self) -> ApiErr {
        err("rate", "too many requests are waiting to be let in").retry(5)
    }

    /// `account`'s run, for the API.
    pub fn run_json(&self, account: &str, id: &str) -> Api<Value> {
        let r = self.run_row(account, id)?;
        // Only a queued run has a place in line, and working it out takes the
        // starter's lock.
        let position = if r.state == "queued" { lock(&self.sched).position(id) } else { None };
        Ok(r.json(position))
    }

    /// The answer to a request that just changed the run, under the lock it
    /// was changed under: `queued`, not what the starter did next.
    fn run_json_now(&self, sched: &Sched, account: &str, id: &str) -> Api<Value> {
        Ok(self.run_row(account, id)?.json(sched.position(id)))
    }

    pub fn runs_json(&self, account: &str, limit: usize, before: Option<&str>) -> Api<Value> {
        let (rows, more) = self.store.runs(account, limit, before).map_err(internal)?;
        let at = if rows.iter().any(|r| r.state == "queued") { lock(&self.sched).positions() } else { HashMap::new() };
        Ok(json!({ "runs": rows.iter().map(|r| r.json(at.get(&r.id).copied())).collect::<Vec<_>>(), "more": more }))
    }

    /// `POST /v1/runs`.
    pub fn create(&self, t: &Token, body: &[u8]) -> Api<Value> {
        if kill::read(&self.cfg.data_dir) != kill::State::Open {
            return Err(err("closed", "the service is closed for now").retry(60));
        }
        let ask: Ask = serde_json::from_slice(body).map_err(|e| err("bad_request", parse_error(&e)))?;
        let size = store::parse_size(&ask.size).ok_or_else(|| err("bad_request", "size: s, m, l or xl"))?;
        let network = store::parse_network(&ask.network).ok_or_else(|| err("bad_request", "network: public or none"))?;
        if !(1..=TIMEOUT_MAX).contains(&ask.timeout_secs) {
            return Err(err("bad_request", format!("timeout_secs: 1-{TIMEOUT_MAX}")));
        }
        if ask.label.chars().count() > LABEL_MAX || ask.label.chars().any(char::is_control) {
            return Err(err("bad_request", format!("label: at most {LABEL_MAX} characters, no control characters")));
        }
        // As it is stored: escapes count.
        let argv_bytes = json!(ask.argv).to_string().len();
        if argv_bytes > ARGV_BYTES {
            return Err(err("bad_request", format!("argv: {argv_bytes} bytes as JSON, at most {ARGV_BYTES}; put long input in the source")));
        }
        let start = Start { argv: ask.argv, env: ask.env.into_iter().collect(), cwd: ask.cwd, timeout_secs: ask.timeout_secs, secrets: false };
        // The guest wire's own bounds, its frame size included. Its errors
        // name the field only.
        start.check().and_then(|_| HostFrame::Start(start.clone()).encode()).map_err(|e| err("bad_request", e.to_string()))?;

        if t.held {
            return Err(err("account_held", "the account is on hold"));
        }
        if size.vcpus() > t.max_size.vcpus() {
            return Err(err("size_too_big", format!("the token's largest size is {}", t.max_size.label())));
        }
        // Root's word first: it says what each size's memory is.
        let offered = self.offer(self.tune.ready_age).is_ok_and(|o| o.has(network, size));
        if !lock(&self.sched).ever_fits(size) {
            return Err(err("size_too_big", "this host has no room for that size"));
        }
        if !offered {
            return Err(err("not_ready", "no VM of that size with that network can start here now").retry(30));
        }
        self.space()?;

        let id = format!("r_{}", hex(&random_bytes(8).map_err(internal)?));
        let live = Live::new(id.clone(), t.account_id.clone(), Duration::from_secs(start.timeout_secs), ask.source);
        let answer = {
            let mut sched = lock(&self.sched);
            // Root may have taken a while to answer.
            if kill::read(&self.cfg.data_dir) != kill::State::Open {
                return Err(err("closed", "the service is closed for now").retry(60));
            }
            let new = NewRun { id: &id, token: t, awaiting_source: ask.source, size, network, label: &ask.label, argv: &start.argv, timeout_secs: start.timeout_secs, price: self.cfg.prices.of(size) };
            self.store.run_create(&new, self.cfg.limits.queued, now()).map_err(|e| self.refused(e))?;
            *lock(&live.job) = Some(Job { start, source: ask.source });
            lock(&self.live).insert(id.clone(), Arc::new(live));
            if !ask.source {
                sched.push(&t.account_id, Item { id: id.clone(), size, network });
            }
            self.run_json_now(&sched, &t.account_id, &id)
        };
        self.wake();
        answer
    }

    fn refused(&self, e: Refused) -> ApiErr {
        match e {
            Refused::Cap => err("cap_reached", "the token's monthly spend cap doesn't cover this run's time limit (a shorter timeout_secs may fit)"),
            Refused::QueueFull => err("queue_full", format!("{} runs of this account wait already", self.cfg.limits.queued)).retry(30),
            Refused::TokenBad => err("token_bad", "the token isn't valid"),
            Refused::Held => err("account_held", "the account is on hold"),
            Refused::Db(e) => internal(e),
        }
    }

    /// The switch, the token and the account, again: for a request that took
    /// a while.
    pub fn still_admitted(&self, token_id: &str) -> Api<()> {
        if kill::read(&self.cfg.data_dir) != kill::State::Open {
            return Err(err("closed", "the service is closed for now").retry(60));
        }
        self.store.token_recheck(token_id, now()).map_err(|e| self.refused(e))
    }

    /// May this token's log stream go on? Not once it is revoked or
    /// expired; a held account still reads.
    pub fn may_read_on(&self, token_id: &str) -> Api<bool> {
        match self.store.token_recheck(token_id, now()) {
            Ok(()) | Err(Refused::Held) => Ok(true),
            Err(Refused::TokenBad) => Ok(false),
            Err(e) => Err(self.refused(e)),
        }
    }

    /// Open the upload of a run that waits for its source. `said`: its
    /// length, if the request says it.
    pub fn upload(&self, t: &Token, id: &str, said: Option<u64>) -> Api<Upload> {
        let account = t.account_id.as_str();
        // The run's state and the upload slot, checked and taken under the
        // lock every change of a waiting run is made under.
        let _sched = lock(&self.sched);
        let r = self.run_row(account, id)?;
        let taken = || err("run_state", "this run doesn't wait for a source");
        let live = self.live(id).filter(|_| r.state == "awaiting_source").ok_or_else(taken)?;
        self.still_admitted(&t.id)?;
        self.space()?;
        if let Some(n) = said {
            // Said up front: refused before a byte is read.
            let (total, mine) = self.sources_used(account);
            if let Some(e) = past_budget(total, mine, n, &self.budget()) {
                return Err(e);
            }
        }
        if live.uploading.swap(true, Ordering::SeqCst) {
            return Err(err("run_state", "another upload of this run's source is going on"));
        }
        let up = Upload { live, account: account.to_string(), token: t.id.clone(), disk: self.disk.clone(), part: self.part_path(id), until: self.tune.upload_max, counted: 0, done: false };
        let _ = std::fs::remove_file(&up.part);
        Ok(up)
    }

    /// The whole source is in `up.part`: queue the run, if its token, its
    /// account and the switch still let it in after the upload's time.
    pub fn uploaded(&self, mut up: Upload) -> Api<Value> {
        let id = up.live.id.clone();
        let account = up.account.clone();
        let account = account.as_str();
        let answer = {
            let mut sched = lock(&self.sched);
            self.still_admitted(&up.token)?;
            let r = self.run_row(account, &id)?;
            if r.state != "awaiting_source" {
                return Err(err("run_state", "the run ended during the upload"));
            }
            std::fs::rename(&up.part, self.src_path(&id)).map_err(internal)?;
            let queued = self.store.run_queued(&id);
            if !matches!(queued, Ok(true)) {
                // No source without its run queued.
                let _ = std::fs::remove_file(self.src_path(&id));
                return Err(queued.map_or_else(internal, |_| err("run_state", "the run ended during the upload")));
            }
            up.live.awaiting.store(false, Ordering::SeqCst);
            // Its bytes stay counted until the source is deleted.
            lock(&self.disk).keep(&id);
            up.done = true;
            sched.push(account, Item { id: id.clone(), size: r.size, network: r.network });
            self.run_json_now(&sched, account, &id)
        };
        drop(up);
        self.wake();
        answer
    }

    /// True: it was still open (202).
    pub fn cancel(&self, account: &str, id: &str) -> Api<(bool, Value)> {
        let open = {
            let mut sched = lock(&self.sched);
            match self.run_row(account, id)?.state.as_str() {
                "ended" => false,
                "awaiting_source" | "queued" => {
                    sched.remove(id);
                    self.end_waiting(id, "cancelled").map_err(internal)?;
                    true
                }
                _ => {
                    if let Some(l) = self.live(id) {
                        l.stop(Why::User);
                    }
                    true
                }
            }
        };
        Ok((open, self.run_json(account, id)?))
    }

    /// End a run that never started. Under the `sched` lock.
    fn end_waiting(&self, id: &str, reason: &str) -> Result<(), String> {
        self.store.run_end(id, &End { outcome: "cancelled", reason: Some(reason.into()), at: now(), ..Default::default() })?;
        self.forget(id);
        // Nothing will read its source.
        self.drop_source(id);
        Ok(())
    }

    /// The run ended in the store: wake its readers.
    fn forget(&self, id: &str) {
        if let Some(l) = lock(&self.live).remove(id) {
            l.over.store(true, Ordering::SeqCst);
            l.tell();
        }
        lock(&self.logs).ended(id);
    }

    /// Wakes when the run's log grows or it ends; `None` once it ended.
    pub fn news(&self, id: &str) -> Option<tokio::sync::watch::Receiver<()>> {
        self.live(id).map(|l| l.news.subscribe())
    }

    // ── The starter ───────────────────────────────────────────────────

    fn starter(self: Arc<Self>) {
        loop {
            {
                let mut go = lock(&self.wake.0);
                if !*go {
                    // Root may have come back, or an account been released.
                    go = self.wake.1.wait_timeout(go, Duration::from_secs(1)).unwrap_or_else(|p| p.into_inner()).0;
                }
                *go = false;
            }
            while self.start_next() {}
        }
    }

    /// Start one run, if one may start now.
    fn start_next(self: &Arc<Self>) -> bool {
        if lock(&self.sched).is_empty() {
            return false;
        }
        if lock(&self.full_until).is_some_and(|t| Instant::now() < t) {
            return false;
        }
        // After root said its host is full: one start at a time, until one is
        // taken, not every run that fits at once.
        if self.probe.load(Ordering::SeqCst) && self.starting.load(Ordering::SeqCst) > 0 {
            return false;
        }
        // Root's word now, for every start.
        let Ok(offer) = self.offer(Duration::ZERO) else { return false };
        let mut sched = lock(&self.sched);
        // The switch and the holds as they are now, under the lock right
        // before the start: not as they were before root's answer.
        if kill::read(&self.cfg.data_dir) != kill::State::Open {
            return false;
        }
        let held: HashSet<String> = match self.store.accounts() {
            Ok(v) => v.into_iter().filter(|a| a.held).map(|a| a.id).collect(),
            Err(e) => {
                log(&format!("read the accounts: {e}"));
                return false;
            }
        };
        let Some((account, item)) = sched.next(|a, i| !held.contains(a) && offer.has(i.network, i.size)) else { return false };
        // A run whose token was revoked or expired while it waited doesn't
        // start.
        match self.store.run_token_good(&item.id, now()) {
            Ok(true) => {}
            Ok(false) => {
                log(&format!("run {}: its token was revoked or expired before it started", item.id));
                if let Err(e) = self.end_waiting(&item.id, "token_bad") {
                    log(&format!("run {}: end it: {e}", item.id));
                    sched.put_back(&account, item);
                    return false;
                }
                sched.release(&item.id);
                return true;
            }
            Err(e) => {
                log(&format!("run {}: read its token: {e}", item.id));
                sched.put_back(&account, item);
                return false;
            }
        }
        match self.begin(&account, &item) {
            Ok((live, op, vm)) => {
                drop(sched);
                let s = self.clone();
                let id = item.id.clone();
                // The run's thread takes it over (vm()).
                self.starting.fetch_add(1, Ordering::SeqCst);
                if let Err(e) = spawn("k5c-run", move || s.run(&live, op, &vm, &account, item)) {
                    self.starting.fetch_sub(1, Ordering::SeqCst);
                    log(&format!("run {id}: {e}"));
                    self.close(&id, ours("internal", "the run couldn't start"));
                    // Root was never asked.
                    let _ = self.store.run_released(&id);
                    lock(&self.sched).release(&id);
                }
            }
            Err(e) => {
                // Root was never asked: nothing holds the room.
                sched.release(&item.id);
                drop(sched);
                log(&format!("run {}: {e}", item.id));
                self.close(&item.id, ours("internal", "the run couldn't start"));
            }
        }
        true
    }

    /// Sign the grant and write the VM's name down. Under the `sched` lock.
    fn begin(&self, account: &str, item: &Item) -> Result<(Arc<Live>, VmStartOp, Vm), String> {
        let live = self.live(&item.id).ok_or("no record of it")?;
        let op = self.signer.grant(account, item.size, item.network, live.timeout.as_secs(), now())?;
        let vm = Vm { key: op.grant.key.clone(), account: op.grant.account.clone(), ws_key: op.grant.ws_key.clone() };
        if !self.store.run_starting(&item.id, &vm)? {
            return Err("it isn't queued".into());
        }
        *lock(&live.started) = true;
        Ok((live, op, vm))
    }

    // ── One run ───────────────────────────────────────────────────────

    /// A started run, to its VM's release, or back in line.
    fn run(&self, live: &Arc<Live>, op: VmStartOp, vm: &Vm, account: &str, item: Item) {
        log(&format!("run {}: starting VM {}", live.id, vm.key));
        // A bug in the session must not leave the VM or the run open.
        match catch_unwind(AssertUnwindSafe(|| self.vm(live, op))).unwrap_or_else(|_| Went::End(ours("internal", "the run failed on our side"))) {
            Went::End(end) => {
                // The VM stops first: a database that won't take the end
                // (full, locked) must not keep it running.
                self.stop_vm(&live.id, vm);
                self.close(&live.id, end);
                self.release_vm(&live.id, vm);
            }
            Went::Full(job, starting) => self.requeue(live, job, starting, account, item),
        }
    }

    /// Root had no seat for the VM, so nothing of it exists: the run is
    /// first in its account's line again (its next start signs a fresh
    /// grant), and nothing starts until a VM is released or `host_full`
    /// has passed. A run stopped meanwhile ends as it would have.
    fn requeue(&self, live: &Arc<Live>, job: Job, starting: Starting, account: &str, item: Item) {
        let id = live.id.clone();
        let end = {
            let mut sched = lock(&self.sched);
            // Not started from here on, whatever comes next: root made
            // nothing, and a run back in line waits out a close.
            let end = match live.unstart() {
                Some(s) => Some(stopped(s.why, 0)),
                None => match self.store.run_requeued(&id) {
                    Ok(true) => {
                        *lock(&live.job) = Some(job);
                        sched.put_back(account, item);
                        None
                    }
                    Ok(false) => Some(ours("internal", "the run couldn't start")),
                    Err(e) => {
                        log(&format!("run {id}: put it back in line: {e}"));
                        Some(ours("internal", "the run couldn't start"))
                    }
                },
            };
            sched.release(&id);
            end
        };
        // Back in line: only now may the next one ask, or it would be
        // another run.
        drop(starting);
        match end {
            None => log(&format!("run {id}: root's host is full; first in line again")),
            Some(end) => {
                self.close(&id, end);
                // Root made nothing: there is no VM to release.
                let _ = self.store.run_released(&id);
            }
        }
        self.wake();
    }

    /// Write the end down, however long that takes, and tell the readers.
    fn close(&self, id: &str, end: End) {
        log(&format!("run {id}: {}{} after {} ms", end.outcome, end.reason.as_ref().map(|r| format!(" ({r})")).unwrap_or_default(), end.ran_ms));
        self.drop_source(id);
        retry_until_ok(&format!("run {id}: write its end"), || self.store.run_end(id, &end));
        self.forget(id);
    }

    /// The VM and the guest session, to the command's end.
    fn vm(&self, live: &Arc<Live>, op: VmStartOp) -> Went<'_> {
        // Counted from the starter's take until root's answer, or until it
        // is back in line.
        let starting = Starting(&self.starting);
        let Some(job) = lock(&live.job).take() else { return Went::End(ours("internal", "the run's command is gone")) };
        if let Some(s) = live.stopped() {
            return Went::End(stopped(s.why, 0));
        }
        let (near, far) = match UnixStream::pair() {
            Ok(p) => p,
            Err(e) => return Went::End(our_loss(&live.id, &format!("socketpair: {e}"))),
        };
        let key = op.grant.key.clone();
        // Root copies drives; it may take a while on a busy disk.
        let answer = job_request(&self.cfg.executor_socket, &JobOp::VmStart(op), &[near.as_raw_fd()], VM_START_WAIT);
        // Only root's copy is left, so the guest's end closes ours.
        drop(near);
        let refusal = match answer {
            Ok(JobAnswer::VmStarted(_)) => None,
            Ok(JobAnswer::Refused(r)) | Err(r) => Some(r),
            Ok(_) => Some(k2_node_proto::admin::AdminRefusal::new("unexpected_answer", "")),
        };
        // Before this start stops counting: the starter then sees both.
        let paused = lock(&self.full_until).is_some_and(|t| Instant::now() < t);
        if refusal.as_ref().is_some_and(|r| r.code == VM_HOST_FULL) {
            *lock(&self.full_until) = Some(Instant::now() + self.tune.host_full);
            // One start at a time until root takes one again.
            self.probe.store(true, Ordering::SeqCst);
        } else if refusal.is_none() && !paused {
            // Root has a seat again: starts needn't wait for each other. (In
            // the pause this one was asked for before root was full.)
            self.probe.store(false, Ordering::SeqCst);
        }
        if refusal.as_ref().is_some_and(|r| r.code == VM_HOST_FULL) {
            return Went::Full(job, starting);
        }
        drop(starting);
        self.wake();
        if let Some(r) = refusal {
            // Root's text may name the host's paths: it stays in our log.
            log(&format!("run {}: the VM didn't start: {}: {}", live.id, r.code, r.message));
            return Went::End(ours("vm_start_failed", &format!("the VM didn't start ({})", clean(&r.code, 64))));
        }
        // Stopped while root started it (a cancel, close --now): no session.
        if let Some(s) = live.stopped() {
            return Went::End(stopped(s.why, 0));
        }
        Went::End(self.session(live, &job, &key, far))
    }

    /// The guest session of a VM root started.
    fn session(&self, live: &Arc<Live>, job: &Job, key: &str, mut far: UnixStream) -> End {
        let _ = live.booting.set(Instant::now());

        let writer = match runlog::Writer::create(&self.log_path(&live.id), self.cfg.limits.log_bytes) {
            Ok(w) => w,
            Err(e) => return our_loss(&live.id, &format!("make the log: {e}")),
        };
        let mut sink = RunSink { svc: self, live, log: writer, room: 0, full: false };
        // The switch thread's limits come first; this is the last resort.
        let last = Instant::now() + self.tune.boot + live.timeout + self.tune.grace + LAST;
        let to_guest = match far.try_clone() {
            Ok(f) => f,
            Err(e) => return our_loss(&live.id, &format!("dup the channel: {e}")),
        };
        match far.try_clone() {
            Ok(f) => *lock(&live.stream) = Some((f, Instant::now())),
            Err(e) => return our_loss(&live.id, &format!("dup the channel: {e}")),
        }
        // Read while sending: Ready comes before the source is through, and
        // a guest that gives up says so without taking the rest.
        let (end, at, sent) = std::thread::scope(|scope| {
            let sender = std::thread::Builder::new().name("k5c-send".into()).spawn_scoped(scope, || {
                let r = self.send(&to_guest, live, job, last);
                if let Err((code, why)) = &r {
                    log(&format!("run {}: send the job: {code}: {why}", live.id));
                    // Only our own side of the send stops the run as ours.
                    // A guest that stops reading or breaks the channel is
                    // the reader's to report, and its run is billed.
                    if matches!(*code, "vm_source" | vmguest::codes::VM_START_BAD | vmguest::codes::VM_SECRETS_UNSUPPORTED) {
                        live.stop(Why::Source);
                    }
                }
                r.is_ok()
            });
            let sender = match sender {
                Ok(s) => s,
                Err(e) => {
                    log(&format!("run {}: no thread to send the job: {e}", live.id));
                    live.stop(Why::Source);
                    return (vmguest::End::Cancelled, Instant::now(), false);
                }
            };
            let end = read_guest(&mut far, vmguest::node_caps(Caps::default().out_bytes), last, &live.cancel, &mut sink);
            let at = Instant::now();
            // Frees a sender the guest doesn't read from.
            live.cancel.store(true, Ordering::SeqCst);
            (end, at, sender.join().unwrap_or(false))
        });
        let stop = live.stopped();
        if sent && stop.is_some() {
            let _ = send_cancel_until(&far, Instant::now() + Duration::from_secs(1));
        }
        let open_at = lock(&live.stream).take().map(|(_, t)| t);
        sink.log.finish();
        lock(&self.logs).settle(&live.id, &live.account, sink.log.stored());
        live.tell();
        // A stop counts if it came before the session's end, even when the
        // guest's end was in the same read; one after it, or after the end
        // of the VM's stream, is too late to change how the run went.
        let stop = stop.filter(|s| s.at <= at && !s.late);
        // Up to the stop when there was one, not to when the session saw it.
        let at = stop.map_or(at, |s| s.at);
        let ran_ms = live.ready.get().map_or(0, |r| at.saturating_duration_since(*r).as_millis() as u64);
        let lost = match &end {
            vmguest::End::Broken(e) => stream_ended(e),
            vmguest::End::Io(_) => true,
            _ => false,
        };
        // Did it have its whole time? By when it was stopped, or when its
        // stream was last seen open: a read may come late.
        let had_until = stop.map(|s| s.at).or(open_at).unwrap_or(at);
        let full = live.ready.get().is_some_and(|r| had_until.saturating_duration_since(*r) >= live.timeout);
        // A stream that ended without a word, after Ready and before the
        // time was up: root says how the VM went, asked before it is
        // stopped.
        let vm = match open_at {
            Some(t) if lost && stop.is_none() && !full && live.ready.get().is_some() => self.vm_end(live, key, t + self.tune.end_look),
            _ => VmEnd::Unknown,
        };
        // Read last: also a closing that came while root was asked.
        let closed = live.closed.load(Ordering::SeqCst);
        outcome(&live.id, end, &Around { stop: stop.map(|s| s.why), ran_ms, ready: live.ready.get().is_some(), full, vm, closed })
    }

    /// How the VM `key` ended, by root's word until `until`. Later, or with
    /// no clear answer, it stays unknown: what root says then may be what a
    /// guest brought about ([`vmend`]). A stop that comes meanwhile doesn't
    /// cut this short: the VM's stream is over, and it is a matter of
    /// seconds.
    fn vm_end(&self, live: &Live, key: &str, until: Instant) -> VmEnd {
        let mut said = "it still ran".to_string();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let answer = job_request(&self.cfg.executor_socket, &JobOp::VmStatus { key: key.into() }, &[], left);
            if Instant::now() >= until {
                break;
            }
            match answer {
                Ok(JobAnswer::Status(s)) => {
                    if let Some(e) = vmend::of(&s) {
                        log(&format!("run {}: its VM's unit: loaded {}, result {}, main code {} status {}, {} OOM kill(s): {e:?}", live.id, s.loaded, s.result, s.main_code, s.main_status, s.oom_kills));
                        return e;
                    }
                }
                Ok(JobAnswer::Refused(r)) | Err(r) => said = format!("{}: {}", r.code, r.message),
                Ok(_) => said = "unexpected answer".into(),
            }
            std::thread::sleep(self.tune.release_poll.min(Duration::from_millis(50)).min(left));
        }
        log(&format!("run {}: root didn't say in time that its VM ended: {said}", live.id));
        VmEnd::Unknown
    }

    fn send(&self, ch: &UnixStream, live: &Live, job: &Job, last: Instant) -> Result<(), (&'static str, String)> {
        // No source: an empty archive.
        let mut src: Box<dyn Read> = if job.source {
            let path = self.src_path(&live.id);
            let f = std::fs::File::open(&path).map_err(|e| ("vm_source", format!("open the source: {e}")))?;
            // Nothing reads it after this send, and there is no second one:
            // its name goes now, its bytes when the file closes.
            if let Err(e) = std::fs::remove_file(&path) {
                log(&format!("run {}: delete its source: {e}", live.id));
            }
            Box::new(f)
        } else {
            Box::new(&[0u8; 1024][..])
        };
        let r = send_job_until(ch, last, &live.cancel, &job.start, &mut src);
        drop(src);
        lock(&self.disk).free(&live.id);
        r
    }

    /// VmStop always, then VmRelease until root says released. Only then is
    /// the VM's room free: a VM root can't release keeps its memory here.
    fn let_go(&self, id: &str, vm: &Vm) {
        self.stop_vm(id, vm);
        self.release_vm(id, vm);
    }

    fn ask_root(&self, op: JobOp) -> Result<JobAnswer, k2_node_proto::admin::AdminRefusal> {
        job_request(&self.cfg.executor_socket, &op, &[], Duration::from_secs(30))
    }

    fn stop_vm(&self, id: &str, vm: &Vm) {
        let stop = self.ask_root(JobOp::VmStop { key: vm.key.clone(), account: vm.account.clone(), ws_key: vm.ws_key.clone() });
        if let Ok(JobAnswer::Refused(r)) | Err(r) = stop {
            log(&format!("run {id}: VM stop: {}: {}", r.code, r.message));
        }
    }

    /// VmRelease until root says released, then the VM's room is free.
    fn release_vm(&self, id: &str, vm: &Vm) {
        let ask = |op: JobOp| self.ask_root(op);
        let mut wait = self.tune.release_poll;
        let mut said = String::new();
        loop {
            let why = match ask(JobOp::VmRelease { key: vm.key.clone(), account: vm.account.clone(), ws_key: vm.ws_key.clone() }) {
                Ok(JobAnswer::VmRelease(VmRelease::Released { .. })) => break,
                Ok(JobAnswer::VmRelease(VmRelease::Stopping { why })) => why,
                Ok(JobAnswer::Refused(r)) | Err(r) => format!("{}: {}", r.code, r.message),
                Ok(_) => "unexpected answer".into(),
            };
            if why != said {
                log(&format!("run {id}: the VM isn't released yet: {why}"));
                said = why;
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_secs(5));
        }
        // Not written: the next start asks root again, which is harmless.
        if let Err(e) = self.store.run_released(id) {
            log(&format!("run {id}: write its release: {e}"));
        }
        lock(&self.sched).release(id);
        // A seat is free on root's host too.
        *lock(&self.full_until) = None;
        self.wake();
    }

    // ── The keeper ────────────────────────────────────────────────────

    /// The boot and time limits and `close --now`, on a thread that never
    /// touches the database or the queue: a locked database holds the
    /// keeper's heartbeat, and a time limit that comes late may come after
    /// root's own. It also notes which VMs' streams are open, for the same
    /// reason.
    fn switch(self: Arc<Self>) {
        loop {
            std::thread::sleep(self.tune.tick);
            let open: Vec<Arc<Live>> = lock(&self.live).values().cloned().collect();
            for l in &open {
                l.look();
                match (l.ready.get(), l.booting.get()) {
                    (Some(r), _) if r.elapsed() >= l.timeout + self.tune.grace => l.stop(Why::Timeout),
                    (None, Some(b)) if b.elapsed() >= self.tune.boot => l.stop(Why::NoBoot),
                    _ => {}
                }
            }
            if kill::read(&self.cfg.data_dir) == kill::State::ClosedNow {
                lock(&self.live).values().for_each(|l| l.stop_started(Why::Closed));
            }
        }
    }

    /// Deletes what is old. A sweep may have much to do: nothing with a
    /// time limit waits for it.
    fn sweeper(self: Arc<Self>) {
        loop {
            if let Err(e) = self.sweep(now()) {
                log(&format!("delete old files and runs: {e}"));
            }
            std::thread::sleep(SWEEP_EVERY);
        }
    }

    fn keeper(self: Arc<Self>) {
        let mut beat = Instant::now();
        loop {
            std::thread::sleep(self.tune.tick);
            let open: Vec<Arc<Live>> = lock(&self.live).values().cloned().collect();
            for l in &open {
                if l.awaiting.load(Ordering::SeqCst) && l.created.elapsed() >= self.tune.source_wait {
                    let _sched = lock(&self.sched);
                    // Under the lock an upload is taken under: it may just
                    // have come, or begun.
                    if l.awaiting.load(Ordering::SeqCst) && !l.uploading.load(Ordering::SeqCst) {
                        if let Err(e) = self.end_waiting(&l.id, "source_timeout") {
                            log(&format!("run {}: drop it: {e}", l.id));
                        }
                    }
                }
            }
            if beat.elapsed() >= self.tune.heartbeat {
                beat = Instant::now();
                // Up to when its stream was last seen open, as the session
                // counts: not the time its VM takes to be stopped after it.
                let ran: Vec<(String, u64)> = open.iter().filter_map(|l| l.ran_ms().map(|ms| (l.id.clone(), ms))).collect();
                if !ran.is_empty() {
                    if let Err(e) = self.store.heartbeat(&ran) {
                        log(&format!("heartbeat: {e}"));
                    }
                }
                let gone = std::mem::take(&mut *lock(&self.evicted));
                for id in gone {
                    if let Err(e) = self.store.files_gone(&id) {
                        log(&format!("run {id}: write that its log is gone: {e}"));
                        lock(&self.evicted).push(id);
                    }
                }
            }
        }
    }

    /// Housekeeping as of `now`: the source and log of runs that ended
    /// `keep_hours` ago (or, under zero retention, nearly
    /// [`ZERO_RETENTION_MAX`] ago: the next sweep would be past it), then
    /// the records of runs that ended `keep_run_days` ago or are past their
    /// account's `keep_runs` newest, and their space goes back to the file
    /// system. The ledger is never deleted.
    pub fn sweep(&self, now: i64) -> Result<(), String> {
        let l = &self.cfg.limits;
        let ago = |secs: u64| now.saturating_sub(i64::try_from(secs).unwrap_or(i64::MAX));
        let runs_before = ago(l.keep_run_days.saturating_mul(86_400));
        // A run's files never outlive its record.
        let files_before = ago(l.keep_hours.saturating_mul(3600)).max(runs_before);
        let zero_before = ago(ZERO_RETENTION_MAX - SWEEP_EVERY.as_secs()).max(files_before);
        // A thousand at a time, until none is left: each one dropped is
        // written down as gone, or the sweep stops at its error.
        loop {
            let ids = self.store.old_files(files_before, zero_before)?;
            if ids.is_empty() {
                break;
            }
            for id in &ids {
                self.drop_files(id)?;
            }
        }
        self.drop_stray_sources()?;
        let mut n = 0;
        loop {
            let some = self.store.runs_forget(runs_before)?;
            n += some;
            if some == 0 {
                break;
            }
        }
        if n > 0 {
            log(&format!("deleted {n} run records over {} days old", l.keep_run_days));
        }
        for a in self.store.accounts()? {
            loop {
                let ids = self.store.runs_past(&a.id, l.keep_runs)?;
                if ids.is_empty() {
                    break;
                }
                for id in &ids {
                    self.unlink(id)?;
                }
                self.store.runs_delete(&ids)?;
                log(&format!("account {}: deleted {} run records past its {} newest", a.id, ids.len(), l.keep_runs));
            }
        }
        self.store.give_back()
    }

    /// A follower got `id`'s log to its end, the end line included: under
    /// zero retention its source and log go now.
    pub fn read_to_end(&self, account: &str, id: &str) -> Api<()> {
        let r = self.run_row(account, id)?;
        if r.state != "ended" || r.files_gone || !self.store.zero_retention(account).map_err(internal)? {
            return Ok(());
        }
        self.drop_files(id).map_err(internal)?;
        log(&format!("run {id}: its log was read to the end; zero retention deleted its files"));
        Ok(())
    }

    /// Delete a run's source and log, and write down that they are gone.
    fn drop_files(&self, id: &str) -> Result<(), String> {
        self.unlink(id)?;
        self.store.files_gone(id)
    }

    fn unlink(&self, id: &str) -> Result<(), String> {
        for p in [self.src_path(id), self.log_path(id)] {
            match std::fs::remove_file(&p) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", p.display())),
                _ => {}
            }
        }
        lock(&self.logs).remove(id);
        Ok(())
    }
}

/// Why the budgets can't all be used on a disk of `total` bytes. Not a
/// reason to stay down: the free space is held all the same.
fn too_much_for(total: u64, l: &Limits) -> Option<String> {
    let all = l.source_disk_bytes.saturating_add(l.log_disk_bytes).saturating_add(l.min_free_bytes);
    (all > total).then(|| format!("warning: source_disk_bytes, log_disk_bytes and min_free_bytes are {all} bytes, and data_dir's disk has {total}: set them for this disk"))
}

/// Bytes free to this user on the file system of `p`, and its size. (The
/// fields are u64 on Linux, narrower on macOS.)
#[allow(clippy::useless_conversion)]
fn fs_bytes(p: &std::path::Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // SAFETY: a valid C string and a zeroed struct for the call to fill.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let block = u64::from(st.f_frsize);
    Ok((u64::from(st.f_bavail).saturating_mul(block), u64::from(st.f_blocks).saturating_mul(block)))
}

/// Is the other end of `s` closed? True also with bytes still to read.
/// Asks for input: macOS reports a hang-up only on a descriptor polled for
/// something, and input alone isn't an answer.
fn hung_up(s: &UnixStream) -> bool {
    let mut p = libc::pollfd { fd: s.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    // SAFETY: one pollfd of ours, and no wait.
    let n = unsafe { libc::poll(&mut p, 1, 0) };
    ended(n, p.revents)
}

/// Poll's answer: a hang-up or an error says the stream ended, and so does a
/// poll that failed, for an open stream may not be waited for.
fn ended(n: libc::c_int, revents: libc::c_short) -> bool {
    n < 0 || (n > 0 && revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0)
}

/// One start root hasn't answered; uncounted when dropped.
struct Starting<'a>(&'a AtomicUsize);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new().name(name.into()).spawn(f).map(|_| ()).map_err(|e| format!("no thread: {e}"))
}

// ── How a run ended ───────────────────────────────────────────────────

// Who ended a run decides its bill: see the README's "Billing". An end is
// ours only where the service itself, or root, is the cause and the guest
// can't bring it about: the service failed, restarted or was closed with
// `--now`, root refused the start, the VM never got Ready, or the host ended
// it (`vmend` says which ends are the host's). Everything the guest's side
// can do after its Ready (power off, kill its PID 1, close or garble its
// stream, give up with `Fail`, flood past the output cap) is billed from the
// Ready to the end.
//
// A run that had its whole time is billed for it, whoever ends it then: root's
// own time limit, the host, `close --now` or a restart. The guest can sit out
// its time and wait for one of them.

/// `failed`, ours: free.
fn ours(reason: &str, message: &str) -> End {
    End { outcome: "failed", reason: Some(reason.into()), message: Some(message.into()), at: now(), ours: true, ..Default::default() }
}

/// `failed`, the guest's side: billed from its Ready (free without one).
fn guest_failed(reason: &str, message: &str) -> End {
    End { outcome: "failed", reason: Some(reason.into()), message: Some(message.into()), at: now(), ..Default::default() }
}

/// The guest's own code for why it gave up, as a reason. It is the guest's
/// word, so it can't be one of the service's: those say who is billed.
fn guest_reason(code: &str) -> String {
    if REASONS.contains(&code) {
        return "guest_fail".into();
    }
    clean(code, 64)
}

/// Our own step failed around the VM: the detail goes to our log.
fn our_loss(id: &str, detail: &str) -> End {
    log(&format!("run {id}: {detail}"));
    ours("internal", "the run failed on our side")
}

fn stopped(why: Why, ran_ms: u64) -> End {
    let e = match why {
        Why::User => End { outcome: "cancelled", reason: Some("cancelled".into()), at: now(), ..Default::default() },
        Why::Timeout => End { outcome: "timeout", at: now(), ..Default::default() },
        Why::Closed => ours("service_closed", "the service was closed and stopped the run"),
        Why::NoBoot => ours("no_boot", "the VM didn't come up in time"),
        Why::Ledger | Why::Source => ours("internal", "the run couldn't start"),
    };
    End { ran_ms, ..e }
}

/// Did the stream just end, rather than break?
fn stream_ended(e: &ProtoError) -> bool {
    matches!(e, ProtoError::Truncated | ProtoError::Order("the stream ended before Exit or Fail"))
}

/// The VM is gone without the guest's word: the guest's side, unless root
/// says the host ended it.
fn vm_lost(e: VmEnd) -> End {
    match e {
        VmEnd::Guest | VmEnd::Unknown => guest_failed("guest_lost", "the VM ended without the command's exit"),
        VmEnd::OutOfMemory => guest_failed("vm_out_of_memory", "the VM was killed for the memory it used"),
        VmEnd::Crashed => guest_failed("vm_crashed", "the VM crashed"),
        VmEnd::Host(why) => ours("host_fault", why),
    }
}

/// The guest's stream ended without `Exit` or `Fail`, or broke the
/// protocol. The detail goes to our log only: it may quote the guest.
fn guest_gone(id: &str, e: &ProtoError, vm: VmEnd) -> End {
    log(&format!("run {id}: the guest's stream: {e}"));
    match e {
        ProtoError::Cap("output") => guest_failed("output_too_big", "the command's output passed the protocol's cap"),
        e if stream_ended(e) => vm_lost(vm),
        _ => guest_failed("guest_protocol", "the VM broke the guest protocol"),
    }
}

/// What else decides how a run ended, beside the guest's word.
struct Around {
    /// Why it was stopped, if it was.
    stop: Option<Why>,
    ran_ms: u64,
    /// The guest was ever Ready.
    ready: bool,
    /// It had its whole time limit.
    full: bool,
    /// How its VM ended, if it did without a word before that.
    vm: VmEnd,
    /// The kill switch stopped it, if only after its VM's stream ended.
    closed: bool,
}

/// The guest's word decides the outcome and the exit code, never the time. A
/// stop of ours (the kill switch, a start the ledger didn't take, a job we
/// couldn't send) comes first, even over an `Exit` read in the same chunk;
/// the kill switch only while the run had time left.
///
/// A VM that ended without a word is judged by how it ended, not by a stop
/// that came later. If that stays unknown the run is billed, unless the
/// service was closing: no guest brings that about, so the doubt is ours. A
/// client's cancel settles nothing: it could be sent to win the doubt.
fn outcome(id: &str, end: vmguest::End, a: &Around) -> End {
    let (ran_ms, vm) = (a.ran_ms, a.vm);
    let stop = match a.stop {
        Some(Why::Closed) if a.full => Some(Why::Timeout),
        s => s,
    };
    let e = match (end, stop) {
        (_, Some(why @ (Why::Ledger | Why::Closed | Why::Source))) => stopped(why, ran_ms),
        (vmguest::End::Exit(x), _) => {
            let c = x.guest_claims();
            let outcome = if c.timed_out {
                "timeout"
            } else if c.oom_in_guest {
                "oom"
            } else {
                "exit"
            };
            End { outcome, exit_code: c.code, signal: c.signal, at: now(), ..Default::default() }
        }
        (_, Some(why)) => stopped(why, ran_ms),
        // The guest couldn't start the command, for example `source_bad`.
        // Its word: the guest's side.
        (vmguest::End::Fail(f), None) => guest_failed(&guest_reason(&f.code), &clean(&f.message, 500)),
        (vmguest::End::Broken(e), None) if a.full && stream_ended(&e) => stopped(Why::Timeout, ran_ms),
        (vmguest::End::Io(_), None) if a.full => stopped(Why::Timeout, ran_ms),
        (vmguest::End::Broken(e), None) if a.closed && vm == VmEnd::Unknown && stream_ended(&e) => stopped(Why::Closed, ran_ms),
        (vmguest::End::Io(_), None) if a.closed && vm == VmEnd::Unknown => stopped(Why::Closed, ran_ms),
        (vmguest::End::Broken(e), None) => guest_gone(id, &e, vm),
        (vmguest::End::Io(e), None) => {
            log(&format!("run {id}: the guest's channel: {e}"));
            vm_lost(vm)
        }
        // The last resort, which the switch thread's limits come before.
        (vmguest::End::TimedOut, None) => stopped(if a.ready { Why::Timeout } else { Why::NoBoot }, ran_ms),
        // Only a stop of ours interrupts the session.
        (vmguest::End::Cancelled, None) => our_loss(id, "the session was interrupted with no stop"),
    };
    End { ran_ms, ..e }
}

/// The session's events: Ready starts the bill, output goes to the log.
struct RunSink<'a> {
    svc: &'a Service,
    live: &'a Live,
    log: runlog::Writer,
    /// The disk room its log has taken.
    room: u64,
    /// There was none left: its output isn't kept from here on.
    full: bool,
}

impl Sink for RunSink<'_> {
    fn ready(&mut self, _guest_version: &str) {
        let _ = self.live.ready.set(Instant::now());
        if let Err(e) = self.svc.store.run_ready(&self.live.id, now()) {
            log(&format!("run {}: write its start: {e}", self.live.id));
            self.live.stop(Why::Ledger);
        }
    }
    fn out(&mut self, stream: u8, bytes: &[u8]) {
        let want = self.log.stored_with(bytes.len());
        if want > self.room && !self.full {
            let cap = self.svc.cfg.limits.log_bytes;
            let more = (want - self.room).max(LOG_STEP).min(cap.saturating_sub(self.room)).max(want - self.room);
            if self.svc.log_room(self.live, more) {
                self.room += more;
            } else {
                // The run goes on.
                self.full = true;
                log(&format!("run {}: no room for its log", self.live.id));
                self.log.stop("the output is not kept from here on: there is no room for more logs now. The run goes on.\n");
            }
        }
        self.log.out(stream, bytes);
        self.live.tell();
    }
    fn stats(&mut self, _: &Untrusted<Stats>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop of the started runs (a close) and a run put back in line, at
    /// once: either the stop comes first and the run ends by it, or the run
    /// is back in line and nothing stopped it.
    #[test]
    fn a_run_put_back_in_line_is_never_stopped_as_started() {
        let runs: Arc<Vec<Live>> = Arc::new((0..20_000).map(|i| Live::new(format!("r{i}"), "a".into(), Duration::from_secs(60), false)).collect());
        for l in runs.iter() {
            *lock(&l.started) = true;
        }
        let go = Arc::new(std::sync::Barrier::new(2));
        let (r, g) = (runs.clone(), go.clone());
        let close = std::thread::spawn(move || {
            for l in r.iter() {
                g.wait();
                l.stop_started(Why::Closed);
            }
        });
        let mut back = Vec::new();
        for l in runs.iter() {
            go.wait();
            back.push(l.unstart());
        }
        close.join().unwrap();
        let (mut first, mut after) = (0, 0);
        for (l, b) in runs.iter().zip(back) {
            match b {
                Some(s) => {
                    assert!(s.why == Why::Closed);
                    first += 1;
                }
                None if l.stopped().is_some() => after += 1,
                None => assert!(!l.cancel.load(Ordering::SeqCst)),
            }
        }
        assert_eq!(after, 0, "stopped after they were back in line ({first} stopped first)");
    }

    #[test]
    fn a_body_that_doesn_t_parse_is_never_quoted() {
        for body in [r#"{"argv":["x"],"env":"hunter2"}"#, r#"{"argv":["x"],"env":{"A":["hunter2"]}}"#, r#"{"argv":"hunter2"}"#, r#"{"argv":["x"],"timeout_secs":"hunter2"}"#, "hunter2"] {
            let e = serde_json::from_str::<Ask>(body).err().unwrap();
            assert!(!parse_error(&e).contains("hunter2"), "{}", parse_error(&e));
        }
        let e = serde_json::from_str::<Ask>(r#"{"argv":["x"],"surprise":1}"#).err().unwrap();
        assert!(parse_error(&e).contains("surprise"), "an unknown field is named");
    }

    #[test]
    fn budgets_past_the_disk_are_said_at_the_start() {
        let l = Limits::default();
        let gib = 1u64 << 30;
        assert_eq!(too_much_for(256 * gib, &l), None);
        assert!(too_much_for(256 * gib - 1, &l).unwrap().contains("set them for this disk"));
        let (free, total) = fs_bytes(&std::env::temp_dir()).unwrap();
        assert!(free <= total && total > 0);
    }

    #[test]
    fn a_closed_stream_is_seen_with_or_without_bytes_left_to_read() {
        use std::io::Write;
        let (mut a, b) = UnixStream::pair().unwrap();
        assert!(!hung_up(&b), "open, nothing to read");
        a.write_all(b"x").unwrap();
        assert!(!hung_up(&b), "open, something to read");
        drop(a);
        assert!(hung_up(&b), "closed, something left to read");
        let (a, b) = UnixStream::pair().unwrap();
        a.shutdown(std::net::Shutdown::Both).unwrap();
        assert!(hung_up(&b), "shut down, the other end still open");
    }

    #[test]
    fn a_poll_that_fails_is_an_end() {
        assert!(ended(-1, 0));
        assert!(!ended(0, 0) && !ended(1, libc::POLLIN));
        assert!(ended(1, libc::POLLIN | libc::POLLHUP) && ended(1, libc::POLLERR) && ended(1, libc::POLLNVAL));
    }

    #[test]
    fn the_clocks_stay_within_root_s_and_the_ledger_s_bounds() {
        let t = Tuning::default();
        assert!(t.boot + t.grace + LAST + HEADROOM <= Duration::from_secs(RUNTIME_SLACK_SECS));
        assert!(t.heartbeat + t.tick <= Duration::from_secs(10));
        assert!(t.end_look < vmend::VM_END_SETTLE && t.end_look > t.tick * 5);
        // A revoked token's stream ends within a minute: a stream looks at
        // the clock at least at every ping, and one that can't write is
        // cut off after `stall`.
        assert!(t.stream_check + t.ping.max(t.stall) <= Duration::from_secs(60));
    }
}
