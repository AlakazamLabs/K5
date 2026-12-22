//! The terminal host's identity and its planned restart (0.47.6).
//!
//! **The problem.** macOS charges an agent's Accessibility and Screen
//! Recording to the app that launched the terminal host (k2-ptyd), fixed
//! when ptyd started. A Mac switched from K2 to K5 keeps the ptyd K2's
//! daemon launched, so its agents are charged to K2's daemon, which is gone:
//! macOS denies them whatever the person grants K5. Until now only a reboot
//! fixed it. ([`k2_core::terminal::ptyd::host_origin`] has the facts and the
//! rule.)
//!
//! **Detect.** [`detection`] (cached for [`CACHE`]) on a slow timer
//! ([`spawn_watch`], logged when it changes), in `/boot-status`
//! (`ptydHost`, only when a restart is needed) and in
//! `GET /cli/daemon/host-restart`.
//!
//! **Act.** `POST /cli/daemon/host-restart` (the owner, or an Owner or Admin
//! login; never a passport: an agent or a shell tab runs under the host it
//! would end) starts [`restart`] in the background:
//! 1. new spawns wait ([`HostRestart`], taken before the POST answers);
//! 2. **drain**: up to `drainSeconds` (default 30, at most 90) for every
//!    agent's turn to end (its activity row not working or waiting); a
//!    daemon that starts to stop or hand off meanwhile ends the restart here,
//!    with nothing cut;
//! 3. what runs is recorded (`<home>/run/ptyd/host-restart.json`, with the
//!    workspaces to resume), the main listener's copy is taken back;
//! 4. every ptyd session ends the way a quit ends them
//!    (`daemon_stop::end_all_ptyd_sessions`), and the old ptyd must be
//!    proven gone (else the restart fails: restart the Mac);
//! 5. a fresh ptyd is launched by THIS daemon (another boot id, or it
//!    fails), the main listener is held there again;
//! 6. **resume**: each workspace whose main agent was running gets it back
//!    through the same resume-aware path a wake or a restart uses
//!    (`canonical_session::ensure_canonical_session`). Other tabs and
//!    heartbeat terminals come back as after a reboot.
//!
//! **Never stranded.** The record says how far the restart got. A daemon
//! that dies between 3 and 6 leaves it unfinished, and the next daemon's
//! boot sweep ([`spawn_watch`]) resumes the main agents it lists.
//!
//! **One thing at a time.** A host restart is refused while the daemon is
//! stopping, handing off or applying an update; an update apply and a
//! hand-off are refused while one runs ([`busy_refusal`]); a stop or restart
//! of the daemon waits for it a few seconds ([`daemon_leaving`]), and a
//! restart still draining then ends with nothing cut.

#![cfg_attr(not(unix), allow(dead_code))]

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use k2_core::log_debug;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::Caller;

pub const ROUTE: &str = "/cli/daemon/host-restart";
const MAX_BODY: usize = 4 * 1024;
/// How long a detection stays fresh.
pub const CACHE: Duration = Duration::from_secs(30);
/// The default and the longest drain.
pub const DRAIN_DEFAULT_SECS: u64 = 30;
pub const DRAIN_MAX_SECS: u64 = 90;
/// How long the old ptyd gets to exit after its shutdown.
const OLD_EXIT_WAIT: Duration = Duration::from_secs(15);
/// How long a stopping daemon waits for a restart under way (its shutdown
/// step has 8 s; the record covers the rest).
const LEAVING_WAIT: Duration = Duration::from_secs(4);
/// A record older than this is not finished by a boot sweep.
const SWEEP_MAX_AGE_MS: u64 = 3600 * 1000;

/// What [`detection`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    /// `host_origin::HostOrigin::code`.
    pub origin: &'static str,
    /// A planned host restart would give agents this app's permissions.
    pub needed: bool,
    pub ptyd_pid: Option<i32>,
    /// Another app's id, or why the facts don't say, when known.
    pub detail: Option<String>,
}

/// Whether a stale host matters here: macOS's privacy permissions, in a
/// build that receives the switch from K2 (brand k2 shows nothing new).
pub fn surfaces() -> bool {
    cfg!(all(target_os = "macos", k2_bridge_receive)) || test_origin().is_some()
}

/// Debug builds only: `K2_PTYD_TEST_HOST_ORIGIN=before_switch` makes the
/// detection say so on any OS (the Linux integration test).
fn test_origin() -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("K2_PTYD_TEST_HOST_ORIGIN").ok().filter(|v| !v.is_empty())
}

/// The rule over the facts' answer, for the wire: a stale origin needs a
/// restart only where [`surfaces`].
pub fn detection_from(origin: &k2_core_origin::HostOrigin, ptyd_pid: Option<i32>, surfaces: bool) -> Detection {
    use k2_core_origin::HostOrigin as O;
    let detail = match origin {
        O::OtherApp { app } => Some(app.clone()),
        O::LauncherGone { exe } => Some(exe.clone()),
        O::Unknown(why) => Some((*why).to_string()),
        _ => None,
    };
    Detection { origin: origin.code(), needed: surfaces && origin.is_stale(), ptyd_pid, detail }
}

#[cfg(unix)]
use k2_core::terminal::ptyd::host_origin as k2_core_origin;

#[cfg(not(unix))]
mod k2_core_origin {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum HostOrigin {
        NoHost,
        OtherApp { app: String },
        LauncherGone { exe: String },
        Unknown(&'static str),
    }
    impl HostOrigin {
        pub fn code(&self) -> &'static str {
            "no_host"
        }
        pub fn is_stale(&self) -> bool {
            false
        }
    }
}

/// Whether `home` is a test's own (under the temp dir). Unit tests of this
/// crate may never read or act on any other: a developer's Mac runs a real
/// daemon and ptyd (review P0-1).
pub fn is_test_home(home: &std::path::Path) -> bool {
    let tmp = std::env::temp_dir();
    let tmp_c = dunce::canonicalize(&tmp).unwrap_or(tmp.clone());
    [tmp.as_path(), tmp_c.as_path(), std::path::Path::new("/tmp"), std::path::Path::new("/private/tmp"), std::path::Path::new("/var/folders")]
        .iter()
        .any(|base| home.starts_with(base))
}

/// In a unit test: the home this code reads and the one the ptyd handle
/// cached (a process-wide `OnceLock`, set by whichever test came first) are
/// both a test's, and the same one (second review P1).
pub fn test_homes_ok(home: &std::path::Path, ptyd_home: &std::path::Path) -> Result<(), String> {
    if !is_test_home(home) {
        return Err(format!("a unit test reached a home that isn't a test's ({}); refused", home.display()));
    }
    if !is_test_home(ptyd_home) {
        return Err(format!("a unit test reached a ptyd home that isn't a test's ({}); refused", ptyd_home.display()));
    }
    let same = |p: &std::path::Path| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if same(home) != same(ptyd_home) {
        return Err(format!("the ptyd handle points at another home ({}) than this test's ({}); refused", ptyd_home.display(), home.display()));
    }
    Ok(())
}

/// The guard every live path takes: in this crate's unit tests, nothing
/// outside a test home is read or touched, the ptyd handle's cached home
/// included.
fn live_home_ok() -> Result<std::path::PathBuf, String> {
    let home = k2_core::paths::k2_home();
    if cfg!(test) && !is_test_home(&home) {
        return Err(format!("a unit test reached a home that isn't a test's ({}); refused", home.display()));
    }
    #[cfg(all(test, unix))]
    test_homes_ok(&home, &k2_core::terminal::ptyd::client::global().paths().home)?;
    Ok(home)
}

/// Read the facts now (no cache).
fn detect_now() -> Detection {
    #[cfg(unix)]
    {
        use k2_core::terminal::ptyd::client;
        if live_home_ok().is_err() {
            return detection_from(&k2_core_origin::HostOrigin::Unknown("not_a_test_home"), None, false);
        }
        let ptyd = client::global();
        let boot = ptyd.current_owner().map(|o| o.boot_id.clone());
        let facts = k2_core_origin::gather(&ptyd.paths().home, ptyd.ptyd_pid(), boot);
        let origin = match test_origin().as_deref() {
            Some("before_switch") if facts.ptyd_pid.is_some() && !RESTARTED_ONCE.load(Ordering::Acquire) => k2_core_origin::HostOrigin::BeforeSwitch,
            _ => k2_core_origin::classify(&facts),
        };
        detection_from(&origin, facts.ptyd_pid, surfaces())
    }
    #[cfg(not(unix))]
    {
        detection_from(&k2_core_origin::HostOrigin::NoHost, None, false)
    }
}

/// The injected origin holds until the first restart (a fresh ptyd was
/// launched by this daemon), as the real facts would.
static RESTARTED_ONCE: AtomicBool = AtomicBool::new(false);

static CACHED: Mutex<Option<(Instant, Detection)>> = Mutex::new(None);

/// The detection, at most [`CACHE`] old.
pub fn detection() -> Detection {
    if let Ok(g) = CACHED.lock() {
        if let Some((at, d)) = g.as_ref() {
            if at.elapsed() < CACHE {
                return d.clone();
            }
        }
    }
    let d = detect_now();
    if let Ok(mut g) = CACHED.lock() {
        *g = Some((Instant::now(), d.clone()));
    }
    d
}

fn forget_detection() {
    if let Ok(mut g) = CACHED.lock() {
        *g = None;
    }
}

/// Once the daemon is ready: finish a restart the last daemon left
/// unfinished (boot sweep). Then a minute after boot, and every 10 minutes,
/// log the detection when it changes.
pub fn spawn_watch() {
    let _ = std::thread::Builder::new().name("ptyd-host-watch".into()).spawn(|| {
        let t = Instant::now();
        while !crate::boot_status::is_ready() && t.elapsed() < Duration::from_secs(300) {
            std::thread::sleep(Duration::from_millis(500));
        }
        // Only a ready daemon sweeps (a spawn needs the database and the
        // daemon's runtime, review round 2).
        #[cfg(unix)]
        if crate::boot_status::is_ready() {
            boot_sweep();
        }
        std::thread::sleep(Duration::from_secs(60));
        let mut last: Option<Detection> = None;
        loop {
            let d = detection();
            if last.as_ref() != Some(&d) {
                if d.needed {
                    log_debug!(
                        "[ptyd] the terminal host (pid {}) was started by another app ({}{}): agents can't get this app's Accessibility or Screen Recording until it restarts (POST {ROUTE})",
                        d.ptyd_pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into()),
                        d.origin,
                        d.detail.as_deref().map(|x| format!(": {x}")).unwrap_or_default()
                    );
                } else if last.is_some() || d.origin != "no_host" {
                    log_debug!("[ptyd] terminal host origin: {}", d.origin);
                }
                last = Some(d);
            }
            std::thread::sleep(Duration::from_secs(600));
        }
    });
}

/// `/boot-status`: `ptydHost` only when a restart is needed (else the body
/// is unchanged).
pub fn decorate_boot_status(body: Value) -> Value {
    decorate_with(body, &detection())
}

pub(crate) fn decorate_with(mut body: Value, d: &Detection) -> Value {
    if d.needed {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("ptydHost".into(), json!({ "restartNeeded": true, "origin": d.origin }));
        }
    }
    body
}

/// Whether this daemon's agents have Accessibility (macOS: the daemon is
/// its own responsible process, launched by launchd from its helper app,
/// so this is what an agent under a ptyd it launched gets). `None` off macOS.
pub fn agents_accessibility() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "ApplicationServices", kind = "framework")]
        extern "C" {
            fn AXIsProcessTrusted() -> u8;
        }
        // SAFETY: a read-only TCC query with no arguments.
        Some(unsafe { AXIsProcessTrusted() } != 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

// ── one thing at a time ─────────────────────────────────────────────────

/// The daemon is stopping, restarting or handing off ([`daemon_leaving`]).
static LEAVING: AtomicBool = AtomicBool::new(false);

fn leaving() -> bool {
    LEAVING.load(Ordering::Acquire)
}

/// Integration tests only: a quit's test ends with this process still
/// running, and checks what the NEXT daemon's boot sweep does.
#[doc(hidden)]
pub fn reset_leaving_for_tests() {
    LEAVING.store(false, Ordering::Release);
}

/// A boot sweep is bringing a dead daemon's main agents back.
static SWEEPING: AtomicBool = AtomicBool::new(false);

/// A plain daemon restart was accepted: the daemon leaves in a moment
/// ([`claim_daemon_restart`]).
static RESTART_ACCEPTED: AtomicBool = AtomicBool::new(false);

/// A host restart is under way (the gate, or a run not finished).
pub fn restart_running() -> bool {
    k2_core::terminal::ptyd::host_restarting() || last_run().is_some_and(|r| r.finished_ms.is_none())
}

/// What else the daemon is doing that a host restart must not overlap.
fn daemon_busy() -> Option<&'static str> {
    if LEAVING.load(Ordering::Acquire) || RESTART_ACCEPTED.load(Ordering::Acquire) || crate::daemon_stop::ending_agents() {
        Some("the daemon is stopping or restarting")
    } else if crate::handoff::in_progress() {
        Some("the daemon is handing off to a new copy of itself")
    } else if crate::update_routes::applying() {
        Some("an update is being applied")
    } else if crate::update_routes::app_update_on_its_way() {
        Some("the app is getting an update ready to install")
    } else {
        None
    }
}

/// For an update apply or a hand-off: a 409 while a host restart runs.
pub fn busy_refusal(what: &str) -> Option<CliResponse> {
    restart_running().then(|| {
        refuse(409, "host_restart_running", format!("a terminal host restart is under way; {what} waits until it ends ({} daemon host-restart status)", k2_core::brand::CLI_NAME))
    })
}

/// `POST /cli/daemon/restart` (review round 2): refused with 409
/// `host_restart_running` while a host restart runs (a stop never is).
/// `will_restart`: the restart really follows (the running daemon), so it is
/// claimed ([`claim_daemon_restart`]) before the answer. Writes the refusal;
/// `false` then.
pub async fn daemon_restart_allowed(stream: &mut tokio::net::TcpStream, will_restart: bool) -> bool {
    let refused = if will_restart { claim_daemon_restart().err() } else { busy_refusal("restarting the daemon") };
    match refused {
        None => true,
        Some(r) => {
            crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
            false
        }
    }
}

/// A plain daemon restart, checked against a host restart and claimed in one
/// step (under [`cut_lock`], as a host restart's start is): from here on a
/// host restart is refused (`daemon_busy`, "the daemon is stopping or
/// restarting"), and while a host restart runs the daemon restart is refused
/// (409 `host_restart_running`). The claim stays: the daemon is leaving.
pub fn claim_daemon_restart() -> Result<(), CliResponse> {
    let _cut = cut_lock();
    if let Some(r) = busy_refusal("restarting the daemon") {
        return Err(r);
    }
    RESTART_ACCEPTED.store(true, Ordering::Release);
    Ok(())
}

/// An explicit quit (the agents end with the daemon): a restart left
/// unfinished must not bring its agents back at the next start.
#[cfg(unix)]
pub fn quit_ends_unfinished_restart() {
    let Ok(home) = live_home_ok() else { return };
    let _g = record_lock();
    if let Some(mut rec) = read_record(&home).filter(Record::unfinished) {
        rec.phase = "failed".into();
        rec.error = Some("the daemon quit; its agents ended with it".into());
        rec.updated_ms = now_ms();
        let _ = write_record_locked(&home, &rec);
    }
}

/// The daemon is going away (a stop, a restart, an update, a hand-off):
/// no new host restart starts; one still draining ends with nothing cut;
/// one past that gets a few seconds to finish (its record covers the rest:
/// the next daemon's boot sweep resumes the main agents). A boot sweep
/// stops after the agent it is bringing back, and is waited for too: one
/// left running would start that agent after the shutdown ended the rest.
pub fn daemon_leaving() {
    LEAVING.store(true, Ordering::Release);
    if !wait_for_own_work(LEAVING_WAIT) {
        log_debug!("[ptyd] host restart (or its boot sweep) still running at shutdown; the next daemon finishes it from its record");
    }
}

/// Wait until no host restart and no boot sweep is under way, at most
/// `limit`; `false`: one still is.
fn wait_for_own_work(limit: Duration) -> bool {
    let busy = || restart_running() || SWEEPING.load(Ordering::Acquire);
    let t = Instant::now();
    while busy() && t.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(50));
    }
    !busy()
}

// ── the record ──────────────────────────────────────────────────────────

/// `<home>/run/ptyd/host-restart.json`: how far the last restart got.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    /// `stopping`, `starting`, `resuming`, `done` or `failed`.
    pub phase: String,
    pub started_ms: u64,
    pub updated_ms: u64,
    pub old_ptyd_pid: Option<i32>,
    pub old_boot_id: String,
    /// Workspaces (project ids) whose main agent was running.
    pub resume: Vec<String>,
    /// Those already back.
    #[serde(default)]
    pub resumed: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Record {
    /// Unfinished (the daemon died between the cut and the end).
    pub fn unfinished(&self) -> bool {
        matches!(self.phase.as_str(), "stopping" | "starting" | "resuming")
    }
}

fn record_path(home: &std::path::Path) -> std::path::PathBuf {
    k2_ptyd::paths::Paths::from_home(home, &k2_ptyd::NAMES).dir.join("host-restart.json")
}

pub fn read_record(home: &std::path::Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(record_path(home)).ok()?).ok()
}

/// One writer of the record at a time (a restart and a boot sweep).
static RECORD_LOCK: Mutex<()> = Mutex::new(());

fn record_lock() -> std::sync::MutexGuard<'static, ()> {
    RECORD_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Write the record (a temp file of its own, flushed, renamed over).
#[cfg(unix)]
pub fn write_record(home: &std::path::Path, rec: &Record) -> std::io::Result<()> {
    let _g = record_lock();
    write_record_locked(home, rec)
}

/// A restart's own write: never once the daemon is leaving (a quit's
/// "failed" must not be overwritten, review round 3). `Ok(false)`: skipped.
#[cfg(unix)]
fn write_record_if_not_leaving(home: &std::path::Path, rec: &Record) -> std::io::Result<bool> {
    let _g = record_lock();
    if leaving() {
        return Ok(false);
    }
    write_record_locked(home, rec).map(|_| true)
}

#[cfg(unix)]
fn write_record_locked(home: &std::path::Path, rec: &Record) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = record_path(home);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("json.{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        f.write_all(&serde_json::to_vec(rec).map_err(std::io::Error::other)?)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, &path)
}

/// What the boot sweep resumes from a record: the main agents of an
/// unfinished restart not already back, if the record is recent.
pub fn sweep_plan(rec: &Record, now_ms: u64) -> Vec<String> {
    if !rec.unfinished() || now_ms.saturating_sub(rec.updated_ms) > SWEEP_MAX_AGE_MS {
        return Vec::new();
    }
    rec.resume.iter().filter(|p| !rec.resumed.contains(p)).cloned().collect()
}

/// The boot sweep: the last daemon died mid-restart; bring its main agents
/// back so none stays stranded.
#[cfg(unix)]
pub fn boot_sweep() {
    // The daemon's runtime: bringing an agent back spawns its cell socket
    // and exit observer on it, and the watch's thread is a plain one (review
    // round 2, the 0.46.3 r9 crash; `crate::rt`).
    let rt = crate::rt::handle();
    let _rt = rt.as_ref().map(|h| h.enter());
    let Ok(home) = live_home_ok() else { return };
    // Not while a restart runs (it owns the record), and a restart doesn't
    // start while this runs.
    {
        let g = run_lock();
        if k2_core::terminal::ptyd::host_restarting() || g.as_ref().is_some_and(|r| r.finished_ms.is_none()) || SWEEPING.swap(true, Ordering::AcqRel) {
            return;
        }
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            SWEEPING.store(false, Ordering::Release);
        }
    }
    let _done = Done;
    let Some(mut rec) = read_record(&home) else { return };
    let plan = sweep_plan(&rec, now_ms());
    if !rec.unfinished() {
        return;
    }
    log_debug!("[ptyd] host restart left unfinished ({}); resuming {} main agent(s)", rec.phase, plan.len());
    for project_id in plan {
        if leaving() {
            log_debug!("[ptyd] boot sweep: the daemon is leaving; the rest waits for the next start");
            return;
        }
        match project_path(&project_id).ok_or_else(|| "the workspace is gone".to_string()).and_then(|p| crate::canonical_session::ensure_canonical_session(&p)) {
            Ok(out) => {
                crate::active_reaper::note_workspace_need(&out.project_id);
                rec.resumed.push(project_id);
            }
            Err(e) => log_debug!("[ptyd] boot sweep: {project_id} not resumed: {e}"),
        }
    }
    rec.phase = "done".into();
    rec.error = Some("finished by the next daemon".into());
    rec.updated_ms = now_ms();
    let _ = write_record_if_not_leaving(&home, &rec);
}

// ── the run ─────────────────────────────────────────────────────────────

/// One planned host restart, as `GET` reports it.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    /// `draining`, `stopping`, `starting`, `resuming`, `done` or `failed`.
    pub state: String,
    pub by: String,
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    /// Agents still in a turn when the drain ended (their turn was cut).
    pub cut_mid_turn: usize,
    pub waited_ms: u64,
    pub sessions_ended: usize,
    pub old_ptyd_pid: Option<i32>,
    pub new_ptyd_pid: Option<i32>,
    /// Workspaces whose main agent came back (project ids).
    pub resumed: Vec<String>,
    /// Workspaces whose main agent didn't: (project id, why).
    pub resume_failed: Vec<(String, String)>,
    /// Sessions that come back when needed (other tabs, heartbeats).
    pub left_for_later: usize,
    /// What worked only in part (the main listener's hand-over).
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn run_lock() -> std::sync::MutexGuard<'static, Option<Run>> {
    RUN.lock().unwrap_or_else(|p| p.into_inner())
}

fn set_run(f: impl FnOnce(&mut Run)) {
    f(run_lock().get_or_insert_with(Run::default));
}

/// The last run (`None` before any).
pub fn last_run() -> Option<Run> {
    run_lock().clone()
}

/// End the run: done, or failed with why. Always called, whatever happened
/// in the restart (an error, a panic, a thread that never started).
fn finish_run(r: Result<(), String>) {
    set_run(|run| {
        run.finished_ms = Some(now_ms());
        match r {
            Ok(()) => run.state = "done".into(),
            Err(e) => {
                run.state = "failed".into();
                run.error = Some(e);
            }
        }
    });
    forget_detection();
}

/// A running session the restart has to deal with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub sid: String,
    /// The workspace (project id) when this is its main agent.
    pub canonical_of: Option<String>,
}

/// From a ptyd session's meta (`ptyd_adopt::spawn_meta`): the workspace
/// whose main agent it is. A heartbeat terminal never is.
pub fn canonical_of(meta: &Value) -> Option<String> {
    let canonical = meta.get("canonical").and_then(Value::as_bool) == Some(true);
    let hb = meta.get("hb_terminal").and_then(Value::as_bool) == Some(true);
    if !canonical || hb {
        return None;
    }
    meta.get("workspace_uuid").or_else(|| meta.get("key")).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The workspaces to resume: each main agent's, once, in order.
pub fn to_resume(running: &[Running]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in running {
        if let Some(p) = &r.canonical_of {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
    }
    out
}

/// Wait until `busy()` says no session is mid-turn, at most `limit`, or
/// until `stop()` says to give up. Returns (how many were still busy, how
/// long it waited, whether it gave up).
pub fn drain(limit: Duration, mut busy: impl FnMut() -> usize, mut stop: impl FnMut() -> bool, step: Duration) -> (usize, Duration, bool) {
    let t = Instant::now();
    loop {
        if stop() {
            return (busy(), t.elapsed(), true);
        }
        let n = busy();
        if n == 0 || t.elapsed() >= limit {
            return (n, t.elapsed(), false);
        }
        std::thread::sleep(step);
    }
}

/// Whether an activity row's display means mid-turn: working, or waiting on
/// a person mid-turn. `monitoring` (an idle scheduled agent) is not.
pub fn mid_turn(display: &str) -> bool {
    display == "working" || display == "waiting"
}

/// Agents whose activity row says they are mid-turn now.
fn busy_now() -> usize {
    crate::v2_session_map::snapshot()
        .into_iter()
        .filter(|(_, s)| s.backend_name() == "ptyd")
        .filter(|(_, s)| {
            crate::activity_store::with_row(&s.session_id.to_string(), |r| mid_turn(r.work_display().as_str()))
                .unwrap_or(false)
        })
        .count()
}

fn project_path(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![project_id], |r| r.get::<_, String>(0)).ok()
}

/// Start a planned restart in the background. `Err(code)`: one is under way,
/// or the daemon is busy with something it must not overlap.
pub fn start(drain_secs: u64, by: String) -> Result<Run, &'static str> {
    #[cfg(unix)]
    {
        if live_home_ok().is_err() {
            return Err("not_a_test_home");
        }
        start_with(drain_secs, by, restart)
    }
    #[cfg(not(unix))]
    {
        let _ = (drain_secs, by);
        Err("unsupported")
    }
}

/// [`start`] with the work given (tests). The gate is taken on the run's
/// own thread before this returns, so spawns wait from the moment the POST
/// answers; the run is always finished (an error, a panic, a thread that
/// didn't start). The check against the daemon's other work and the claim
/// are one step under [`cut_lock`] (an update or a hand-off claims under it
/// too).
#[cfg(unix)]
pub(crate) fn start_with(drain_secs: u64, by: String, work: impl FnOnce(Duration) -> Result<(), String> + Send + 'static) -> Result<Run, &'static str> {
    start_checked(drain_secs, by, daemon_busy, work)
}

/// [`start_with`] with the daemon's other work given (unit tests: the
/// process-wide update and hand-off state belongs to other tests).
#[cfg(unix)]
pub(crate) fn start_checked(
    drain_secs: u64,
    by: String,
    busy: impl FnOnce() -> Option<&'static str>,
    work: impl FnOnce(Duration) -> Result<(), String> + Send + 'static,
) -> Result<Run, &'static str> {
    let run = Run { state: "draining".into(), by, started_ms: now_ms(), ..Run::default() };
    {
        let _cut = cut_lock();
        if busy().is_some() {
            return Err("daemon_busy");
        }
        let mut g = run_lock();
        if k2_core::terminal::ptyd::host_restarting() || SWEEPING.load(Ordering::Acquire) || g.as_ref().is_some_and(|r| r.finished_ms.is_none()) {
            return Err("already_running");
        }
        *g = Some(run.clone());
    }
    let (tx, rx) = std::sync::mpsc::sync_channel::<bool>(1);
    // The daemon's runtime, entered on the run's own thread: bringing an
    // agent back spawns its cell socket and exit observer on it (review round
    // 2, the 0.46.3 r9 crash; `crate::rt`).
    let rt = crate::rt::handle();
    let spawned = std::thread::Builder::new().name("ptyd-host-restart".into()).spawn(move || {
        let _rt = rt.as_ref().map(|h| h.enter());
        let ok = hold_gate_here();
        let _ = tx.send(ok);
        if !ok {
            finish_run(Err("another terminal host restart is under way".into()));
            return;
        }
        let drain = Duration::from_secs(drain_secs.min(DRAIN_MAX_SECS));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(drain))).unwrap_or_else(|p| {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            Err(format!("the restart stopped unexpectedly: {why}"))
        });
        release_gate_here();
        finish_run(r);
    });
    if spawned.is_err() {
        finish_run(Err("the restart couldn't start a thread".into()));
        return Err("not_started");
    }
    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Ok(run),
        _ => Err("already_running"),
    }
}

/// One step at a time for the work that must not overlap a host restart's
/// cut: the restart's start and its last check before the cut, an update's
/// claim, a hand-off's claim (second review P1).
static CUT_LOCK: Mutex<()> = Mutex::new(());

pub fn cut_lock() -> std::sync::MutexGuard<'static, ()> {
    CUT_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

thread_local! {
    /// The spawn gate this thread holds for its restart (dropped before the
    /// main agents come back: a wake holding a workspace's spawn lock may be
    /// waiting on it, second review P1).
    static GATE: std::cell::RefCell<Option<k2_core::terminal::ptyd::HostRestart>> = const { std::cell::RefCell::new(None) };
}

/// Take the spawn gate on this thread (`false`: another restart holds it).
#[cfg(unix)]
fn hold_gate_here() -> bool {
    if GATE.with(|g| g.borrow().is_some()) {
        return true;
    }
    match k2_core::terminal::ptyd::HostRestart::begin() {
        Some(gate) => {
            GATE.with(|g| *g.borrow_mut() = Some(gate));
            true
        }
        None => false,
    }
}

/// Let other threads spawn again (the new host is ready). The run itself
/// stays under way ([`restart_running`]).
fn release_gate_here() {
    drop(GATE.with(|g| g.borrow_mut().take()));
}

#[cfg(test)]
pub(crate) fn reset_run_for_tests() {
    *run_lock() = None;
}

/// Debug builds: hold the restart at a step for this long (`<step>:<ms>`,
/// `K2_PTYD_TEST_PAUSE_AT`), ending early when the daemon leaves (tests).
fn test_pause(step: &str) {
    if !cfg!(debug_assertions) {
        return;
    }
    let Ok(v) = std::env::var("K2_PTYD_TEST_PAUSE_AT") else { return };
    let Some(ms) = v.strip_prefix(step).and_then(|r| r.strip_prefix(':')).and_then(|m| m.parse::<u64>().ok()) else { return };
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) && !leaving() {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Debug builds: a host that refuses its shutdown, its sessions ended
/// (`K2_PTYD_TEST_HOST_KEEPS_RUNNING`, tests). `unseen`: the connection to it
/// is lost too, so only step 5 finds out that it still runs.
fn host_keeps_running() -> bool {
    cfg!(debug_assertions) && std::env::var_os("K2_PTYD_TEST_HOST_KEEPS_RUNNING").is_some()
}

/// The sessions end as a quit ends them, but the host is left running (the
/// stuck-host test's teardown: what `end_all_ptyd_sessions` does when its
/// shutdown is refused).
#[cfg(unix)]
fn end_sessions_keep_host(owner: &k2_core::terminal::ptyd::client::Owner) -> usize {
    let mut n = 0;
    for (key, s) in crate::v2_session_map::snapshot() {
        if s.backend_name() != "ptyd" {
            continue;
        }
        crate::session_token::revoke_session(&s.session_id);
        let _ = std::fs::remove_file(crate::cell_uds::cell_socket_path(&s.session_id));
        crate::v2_session_map::unregister(&key);
        n += 1;
    }
    if std::env::var("K2_PTYD_TEST_HOST_KEEPS_RUNNING").as_deref() == Ok("unseen") {
        owner.lose_connection_for_tests();
    }
    n
}

/// Bring each workspace's main agent back (step 6, and after a refused
/// shutdown). Stops when the daemon leaves. Records each one back.
#[cfg(unix)]
fn resume_main_agents(home: &std::path::Path, rec: &mut Record) -> Result<(), String> {
    let todo: Vec<String> = rec.resume.iter().filter(|p| !rec.resumed.contains(p)).cloned().collect();
    for project_id in todo {
        if leaving() {
            return Err("the daemon began to stop or restart; the next start brings the other main agents back".into());
        }
        let outcome = match project_path(&project_id) {
            None => Err("the workspace is gone".to_string()),
            Some(path) => crate::canonical_session::ensure_canonical_session(&path),
        };
        match outcome {
            Ok(out) => {
                crate::active_reaper::note_workspace_need(&out.project_id);
                set_run(|r| r.resumed.push(project_id.clone()));
                rec.resumed.push(project_id);
                rec.updated_ms = now_ms();
                let _ = write_record_if_not_leaving(home, rec);
            }
            Err(e) => {
                log_debug!("[ptyd] host restart: {project_id} not resumed: {e}");
                set_run(|r| r.resume_failed.push((project_id.clone(), e)));
            }
        }
    }
    Ok(())
}

/// The old host is still the one running, its sessions ended: bring the main
/// agents back on it now (still charged to the old app), never strand them. A
/// resume that fails stays in the record for the next start. `why`, as the
/// restart's error.
#[cfg(unix)]
fn back_on_the_old_host(home: &std::path::Path, rec: &mut Record, why: String) -> String {
    // Spawns may go on now (a wake waiting on the gate while holding a
    // workspace's spawn lock would block this resume).
    release_gate_here();
    let _ = resume_main_agents(home, rec);
    rec.phase = if rec.resumed.len() == rec.resume.len() { "failed".into() } else { "resuming".into() };
    rec.error = Some(why.clone());
    rec.updated_ms = now_ms();
    let _ = write_record_if_not_leaving(home, rec);
    why
}

fn warn(w: String) {
    log_debug!("[ptyd] host restart: {w}");
    set_run(|r| r.warnings.push(w));
}

/// The restart itself (see the module docs). Holds the spawn gate on this
/// thread until the new host is ready, unless the caller already does.
#[cfg(unix)]
pub fn restart(drain_limit: Duration) -> Result<(), String> {
    use k2_core::terminal::ptyd::{adopt, client, MAIN_LISTENER_NAME, Switch};
    let home = live_home_ok()?;
    struct OwnGate(bool);
    impl Drop for OwnGate {
        fn drop(&mut self) {
            if self.0 {
                release_gate_here();
            }
        }
    }
    let _own = OwnGate(!GATE.with(|g| g.borrow().is_some()));
    if !hold_gate_here() {
        return Err("another terminal host restart is under way".into());
    }
    let ptyd = client::global();
    let old_pid = ptyd.ptyd_pid().filter(|p| k2_core_origin::pid_alive(*p));
    set_run(|r| r.old_ptyd_pid = old_pid);
    let owner = match ptyd.current_owner() {
        Some(o) => o,
        None => match ptyd.connect_existing() {
            Ok(o) => o,
            // No ptyd: the next agent launches one from this daemon.
            Err(e) if e == "no_ptyd" || old_pid.is_none() => {
                log_debug!("[ptyd] host restart: no terminal host is running");
                return Ok(());
            }
            Err(e) => return Err(format!("the terminal host can't be reached ({e})")),
        },
    };
    let old_boot = owner.boot_id.clone();

    // 2. Drain (a daemon that starts to leave ends the restart here).
    let (cut, waited, gave_up) = drain(drain_limit, busy_now, || leaving() || daemon_busy().is_some(), Duration::from_millis(500));
    if gave_up {
        return Err("the daemon began to stop, restart or update; nothing was ended".into());
    }
    // Who runs now (after the drain: sessions that ended meanwhile aren't
    // brought back, ones that started are).
    let scan = adopt::list(&owner);
    if let Some(why) = scan.skipped {
        return Err(format!("the terminal host's sessions can't be listed ({why})"));
    }
    let running: Vec<Running> = scan.running.iter().map(|s| Running { sid: s.sid.clone(), canonical_of: canonical_of(&s.meta) }).collect();
    let resume = to_resume(&running);

    // 3. The last check before the cut, one step with the daemon's other
    // work; then the record (for a boot sweep if this daemon dies) and the
    // main listener's copy.
    let mut rec = {
        let _cut = cut_lock();
        if leaving() || daemon_busy().is_some() {
            return Err("the daemon began to stop, restart or update; nothing was ended".into());
        }
        let rec = Record { phase: "stopping".into(), started_ms: now_ms(), updated_ms: now_ms(), old_ptyd_pid: old_pid, old_boot_id: old_boot.clone(), resume: resume.clone(), ..Record::default() };
        match write_record_if_not_leaving(&home, &rec) {
            Ok(true) => {}
            Ok(false) => return Err("the daemon began to stop, restart or update; nothing was ended".into()),
            Err(e) => return Err(format!("the restart's record can't be written ({e}); nothing was ended")),
        }
        rec
    };
    set_run(|r| {
        r.cut_mid_turn = cut;
        r.waited_ms = waited.as_millis() as u64;
        r.state = "stopping".into();
        r.left_for_later = running.len().saturating_sub(resume.len());
    });
    let mut listener_warned = false;
    let main_fd = match owner.take_fd(MAIN_LISTENER_NAME) {
        Ok(fd) => fd,
        Err(e) => {
            warn(format!("the main listener couldn't be taken from the old host ({e}); a daemon restart may drop connections for a moment until the next one"));
            listener_warned = true;
            None
        }
    };
    log_debug!("[ptyd] host restart: ending {} session(s) ({} cut mid-turn), resuming {} workspace(s) after", running.len(), cut, resume.len());

    // 4. End every session and the old ptyd, as a quit does; prove it gone.
    let ended = if host_keeps_running() { end_sessions_keep_host(&owner) } else { crate::daemon_stop::end_all_ptyd_sessions(&owner) };
    set_run(|r| r.sessions_ended = ended);
    let t = Instant::now();
    while (old_pid.is_some_and(k2_core_origin::pid_alive) || !owner.is_dead()) && t.elapsed() < OLD_EXIT_WAIT && !leaving() {
        std::thread::sleep(Duration::from_millis(50));
    }
    if leaving() {
        return Err("the daemon began to stop or restart; the next start brings the main agents back".into());
    }
    if old_pid.is_some_and(k2_core_origin::pid_alive) || !owner.is_dead() {
        // The host refused to go.
        let what = old_pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
        let why = format!("the old terminal host{what} is still running; the main agents are back on it, still without this app's permissions. Restart this Mac to finish");
        return Err(back_on_the_old_host(&home, &mut rec, why));
    }
    rec.phase = "starting".into();
    rec.updated_ms = now_ms();
    let _ = write_record_if_not_leaving(&home, &rec);
    test_pause("starting");
    // A daemon leaving now starts no host and no agent after it (a quit
    // ends the record; a restart's next daemon finishes it).
    if leaving() {
        return Err("the daemon began to stop or restart; the old host is gone, and the next start brings the main agents back".into());
    }

    // 5. A fresh ptyd from this daemon (unless the owner turned ptyd off:
    // new sessions then run in-process, and nothing holds the listener).
    set_run(|r| r.state = "starting".into());
    let mut start_error = None;
    if Switch::resolve() == Switch::On {
        match ptyd.owner() {
            Ok(fresh) if fresh.boot_id == old_boot => {
                let why = "the old terminal host answered again; the main agents are back on it, still without this app's permissions. Restart this Mac to finish".to_string();
                return Err(back_on_the_old_host(&home, &mut rec, why));
            }
            Ok(fresh) => match main_fd.as_ref() {
                Some(fd) => {
                    if let Err(e) = fresh.hold_fd(MAIN_LISTENER_NAME, fd) {
                        warn(format!("the new host didn't take the main listener ({e}); a daemon restart may drop connections for a moment until the next one"));
                    }
                }
                None if !listener_warned => warn("the old host held no main listener; a daemon restart may drop connections for a moment until the next one".into()),
                None => {}
            },
            Err(e) => start_error = Some(format!("a new terminal host didn't start ({e}); agents start without one until it does")),
        }
    }
    if leaving() {
        return Err("the daemon began to stop or restart; no agent starts after it".into());
    }
    let new_pid = ptyd.ptyd_pid().filter(|p| k2_core_origin::pid_alive(*p) && Some(*p) != old_pid);
    RESTARTED_ONCE.store(true, Ordering::Release);
    forget_detection();
    set_run(|r| {
        r.new_ptyd_pid = new_pid;
        r.state = "resuming".into();
    });
    rec.phase = "resuming".into();
    rec.updated_ms = now_ms();
    let _ = write_record_if_not_leaving(&home, &rec);
    log_debug!("[ptyd] host restart: new terminal host pid {:?} (was {:?})", new_pid, old_pid);
    // The new host is ready: spawns may go on (a wake holding a workspace's
    // spawn lock must not wait on this while step 6 waits on its lock).
    release_gate_here();
    test_pause("resuming");

    // 6. Each main agent back, resuming its conversation.
    resume_main_agents(&home, &mut rec)?;
    if leaving() {
        return Err("the daemon began to stop or restart".into());
    }
    match start_error {
        Some(e) => {
            rec.phase = "failed".into();
            rec.error = Some(e.clone());
            rec.updated_ms = now_ms();
            let _ = write_record_if_not_leaving(&home, &rec);
            Err(e)
        }
        None => {
            rec.phase = "done".into();
            rec.updated_ms = now_ms();
            let _ = write_record_if_not_leaving(&home, &rec);
            Ok(())
        }
    }
}

// ── the route ───────────────────────────────────────────────────────────

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        202 => "202 Accepted",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        _ => "500 Internal Server Error",
    }
}

fn answer(code: u16, v: Value) -> CliResponse {
    CliResponse { status: status_line(code), content_type: "application/json", body: v.to_string() }
}

fn refuse(code: u16, err: &str, hint: impl Into<String>) -> CliResponse {
    answer(code, json!({ "error": { "code": err, "hint": hint.into() } }))
}

/// Who may: the owner token, an Owner or Admin login. `Err` otherwise.
fn person(caller: &Caller) -> Result<String, CliResponse> {
    match caller {
        Caller::Owner => Ok("owner".into()),
        Caller::Login { username } => match k2_core::connect_users::role_for_user(username) {
            Some(k2_core::connect_users::Role::Owner) => Ok(format!("owner:{username}")),
            Some(k2_core::connect_users::Role::Admin) => Ok(format!("admin:{username}")),
            _ => Err(refuse(403, "owner_only", "the terminal host is the server's owner's or an admin's")),
        },
        Caller::Invalid => Err(refuse(401, "unauthorized", "the owner token or an owner or admin login")),
        _ => Err(refuse(
            403,
            "owner_only",
            format!(
                "a person reads and restarts the terminal host, from Settings → General → Advanced or a terminal outside {} ({} daemon host-restart): a restart ends every agent and terminal tab, this one included",
                k2_core::brand::PRODUCT_NAME,
                k2_core::brand::CLI_NAME
            ),
        )),
    }
}

/// The status body: the detection, this daemon's Accessibility, the last run.
pub fn status_body(d: &Detection, ax: Option<bool>, run: Option<&Run>) -> Value {
    json!({
        "restartNeeded": d.needed,
        "origin": d.origin,
        "detail": d.detail,
        "ptydPid": d.ptyd_pid,
        "agentsAccessibility": ax,
        "running": run.is_some_and(|r| r.finished_ms.is_none()),
        "run": run,
    })
}

/// POST's body: `{drainSeconds?, anyway?}` (an object, or empty).
pub fn parse_post(body: &[u8]) -> Result<(u64, bool), CliResponse> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok((DRAIN_DEFAULT_SECS, false));
    }
    let bad = || refuse(400, "bad_request", "the body is a JSON object: {\"drainSeconds\": 0-90, \"anyway\": false}");
    let v: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    if !v.is_object() {
        return Err(bad());
    }
    let drain = match v.get("drainSeconds") {
        None | Some(Value::Null) => DRAIN_DEFAULT_SECS,
        Some(n) => match n.as_u64() {
            Some(s) if s <= DRAIN_MAX_SECS => s,
            _ => return Err(refuse(400, "bad_request", format!("drainSeconds is a whole number from 0 to {DRAIN_MAX_SECS}"))),
        },
    };
    let anyway = match v.get("anyway") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(refuse(400, "bad_request", "anyway is true or false")),
    };
    Ok((drain, anyway))
}

/// What the route needs from this daemon, so its tests never touch a real
/// one ([`Live`] is this daemon).
pub(crate) trait Host {
    fn detect(&self) -> Detection;
    fn accessibility(&self) -> Option<bool>;
    fn last_run(&self) -> Option<Run>;
    /// What else the daemon is doing that a restart must not overlap.
    fn busy(&self) -> Option<&'static str>;
    fn start(&self, drain_secs: u64, by: String) -> Result<Run, &'static str>;
    fn audit(&self, by: &str, outcome: String, ingress: &str);
}

pub(crate) struct Live;

impl Host for Live {
    fn detect(&self) -> Detection {
        detect_now()
    }
    fn accessibility(&self) -> Option<bool> {
        agents_accessibility()
    }
    fn last_run(&self) -> Option<Run> {
        last_run()
    }
    fn busy(&self) -> Option<&'static str> {
        daemon_busy()
    }
    fn start(&self, drain_secs: u64, by: String) -> Result<Run, &'static str> {
        start(drain_secs, by)
    }
    fn audit(&self, by: &str, outcome: String, ingress: &str) {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("daemon.host_restart", by, outcome, ingress, "-", "cli"));
    }
}

pub fn handle(caller: Caller, is_post: bool, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    handle_with(&Live, caller, is_post, body, params, "cli")
}

pub(crate) fn handle_with(host: &dyn Host, caller: Caller, is_post: bool, body: &[u8], _params: &HashMap<String, String>, ingress: &str) -> CliResponse {
    let by = match person(&caller) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !is_post {
        let d = host.detect();
        return answer(200, status_body(&d, host.accessibility(), host.last_run().as_ref()));
    }
    let (drain, anyway) = match parse_post(body) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if let Some(what) = host.busy() {
        return refuse(409, "daemon_busy", format!("{what}; restart the terminal host after it ends"));
    }
    let d = host.detect();
    if !d.needed && !anyway {
        return refuse(409, "not_needed", "the terminal host was started by this app; nothing to fix. Send {\"anyway\": true} to restart it all the same");
    }
    match host.start(drain, by.clone()) {
        Ok(run) => {
            host.audit(&by, format!("started drain={drain}s origin={}", d.origin), ingress);
            answer(202, json!({ "started": true, "drainSeconds": drain, "run": run }))
        }
        Err("already_running") => refuse(409, "already_running", "a terminal host restart is under way"),
        Err("daemon_busy") => refuse(409, "daemon_busy", "the daemon is busy with a stop, a restart, a hand-off or an update; restart the terminal host after it ends"),
        Err(e) => refuse(500, "not_started", e),
    }
}

pub(crate) async fn serve_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    is_post: bool,
    path: &str,
    query: &str,
    bearer: Option<&str>,
    owner_token: &str,
) -> bool {
    use tokio::io::AsyncReadExt;
    let body = if is_post {
        match crate::routes::http::read_post_body_capped(&mut *stream, buf, MAX_BODY).await {
            Ok(b) => b,
            Err(refused) => {
                let r = refuse(413, "body_too_large", "request bodies here are at most 4 KiB");
                crate::routes::http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
                return true;
            }
        }
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let caller = crate::sidecar_routes::caller_from_tcp(ROUTE, query, bearer, owner_token);
    let params = crate::routes::http::parse_params(path, query);
    let r = tokio::task::spawn_blocking(move || handle(caller, is_post, &body, &params))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
    false
}

#[cfg(test)]
#[path = "ptyd_host_tests.rs"]
pub(crate) mod tests;
