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
//! **Detect.** [`detection`] (cached for [`CACHE`]) at boot, on a slow timer
//! ([`spawn_watch`], logged when it changes), in `/boot-status`
//! (`ptydHost`, only when a restart is needed) and in
//! `GET /cli/daemon/host-restart`.
//!
//! **Act.** `POST /cli/daemon/host-restart` (the owner, or an Owner or Admin
//! login; never a passport: an agent or a shell tab runs under the host it
//! would end) starts [`restart`] in the background:
//! 1. new spawns wait ([`HostRestart`]);
//! 2. **drain**: up to `drainSeconds` (default 30, at most 90) for every
//!    agent's turn to end (its activity row not working);
//! 3. what runs is recorded (`<home>/run/ptyd/host-restart.json`), the main
//!    listener's copy is taken back from ptyd;
//! 4. every ptyd session ends the way a quit ends them
//!    (`daemon_stop::end_all_ptyd_sessions`: hangup, then kill after the
//!    grace), and the old ptyd exits;
//! 5. a fresh ptyd is launched by THIS daemon (so macOS charges its agents to
//!    this app), the main listener is held there again;
//! 6. **resume**: each workspace whose main agent was running gets it back
//!    through the same resume-aware path a wake or a restart uses
//!    (`canonical_session::ensure_canonical_session`: the saved conversation
//!    is resumed). Other tabs and heartbeat terminals come back the way they
//!    do after a reboot: when their tab opens or their heartbeat fires.
//!
//! A turn still running when the drain ends is cut (the agent resumes the
//! conversation, not the turn). `GET` reports the run's progress.

#![cfg_attr(not(unix), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use k2_core::log_debug;
use serde::Serialize;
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

/// What [`detection`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detection {
    /// `host_origin::HostOrigin::code`.
    pub origin: &'static str,
    /// A planned host restart would give agents this app's permissions.
    pub needed: bool,
    pub ptyd_pid: Option<i32>,
    /// Another app's id, or a vanished launcher's program, when known.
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

/// Read the facts now (no cache).
fn detect_now() -> Detection {
    #[cfg(unix)]
    {
        use k2_core::terminal::ptyd::client;
        let ptyd = client::global();
        let boot = ptyd.current_owner().map(|o| o.boot_id.clone());
        let facts = k2_core_origin::gather(&ptyd.paths().home, ptyd.ptyd_pid(), boot);
        let origin = match test_origin().as_deref() {
            Some("before_switch") if facts.ptyd_pid.is_some() && !RESTARTED_ONCE.load(std::sync::atomic::Ordering::Acquire) => k2_core_origin::HostOrigin::BeforeSwitch,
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
static RESTARTED_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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

/// A minute after boot, then every 10 minutes: log the detection when it
/// changes.
pub fn spawn_watch() {
    let _ = std::thread::Builder::new().name("ptyd-host-watch".into()).spawn(|| {
        // After boot has connected to a running ptyd (B0) and settled.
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
pub fn decorate_boot_status(mut body: Value) -> Value {
    let d = detection();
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
    pub error: Option<String>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn set_run(f: impl FnOnce(&mut Run)) {
    let mut g = match RUN.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    f(g.get_or_insert_with(Run::default));
}

/// The last run (`None` before any).
pub fn last_run() -> Option<Run> {
    RUN.lock().ok().and_then(|g| g.clone())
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

/// Wait until `busy()` says no session is mid-turn, at most `limit`.
/// Returns (how many were still busy, how long it waited).
pub fn drain(limit: Duration, mut busy: impl FnMut() -> usize, step: Duration) -> (usize, Duration) {
    let t = Instant::now();
    loop {
        let n = busy();
        if n == 0 || t.elapsed() >= limit {
            return (n, t.elapsed());
        }
        std::thread::sleep(step);
    }
}

/// Agents whose activity row says they are working now.
fn busy_now() -> usize {
    crate::v2_session_map::snapshot()
        .into_iter()
        .filter(|(_, s)| s.backend_name() == "ptyd")
        .filter(|(_, s)| {
            crate::activity_store::row_json(&s.session_id.to_string())
                .and_then(|r| r.get("display").and_then(Value::as_str).map(|d| d == "working" || d == "monitoring"))
                .unwrap_or(false)
        })
        .count()
}

fn project_path(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT path FROM projects WHERE id = ?1", rusqlite::params![project_id], |r| r.get::<_, String>(0)).ok()
}

/// Start a planned restart in the background. `Err(code)`: one is under way.
pub fn start(drain_secs: u64, by: String) -> Result<Run, &'static str> {
    #[cfg(unix)]
    {
        start_with(drain_secs, by, restart)
    }
    #[cfg(not(unix))]
    {
        let _ = (drain_secs, by);
        Err("unsupported")
    }
}

/// [`start`] with the work given (tests).
#[cfg(unix)]
pub(crate) fn start_with(drain_secs: u64, by: String, work: impl FnOnce(Duration) -> Result<(), String> + Send + 'static) -> Result<Run, &'static str> {
    {
        let run = Run { state: "draining".into(), by, started_ms: now_ms(), ..Run::default() };
        {
            let mut g = RUN.lock().map_err(|_| "busy")?;
            if k2_core::terminal::ptyd::host_restarting() || g.as_ref().is_some_and(|r| r.finished_ms.is_none()) {
                return Err("already_running");
            }
            *g = Some(run.clone());
        }
        std::thread::Builder::new()
            .name("ptyd-host-restart".into())
            .spawn(move || {
                let r = work(Duration::from_secs(drain_secs.min(DRAIN_MAX_SECS)));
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
            })
            .map_err(|_| "thread")?;
        Ok(run)
    }
}

#[cfg(test)]
pub(crate) fn reset_run_for_tests() {
    *RUN.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// The restart itself (see the module docs), on its own thread.
#[cfg(unix)]
pub fn restart(drain_limit: Duration) -> Result<(), String> {
    use k2_core::terminal::ptyd::{adopt, client, HostRestart, MAIN_LISTENER_NAME};
    let gate = HostRestart::begin().ok_or("another host restart is under way")?;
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
    let scan = adopt::list(&owner);
    if let Some(why) = scan.skipped {
        return Err(format!("the terminal host's sessions can't be listed ({why})"));
    }
    let running: Vec<Running> = scan.running.iter().map(|s| Running { sid: s.sid.clone(), canonical_of: canonical_of(&s.meta) }).collect();
    let resume = to_resume(&running);

    // 2. Drain.
    let (cut, waited) = drain(drain_limit, busy_now, Duration::from_millis(500));
    set_run(|r| {
        r.cut_mid_turn = cut;
        r.waited_ms = waited.as_millis() as u64;
        r.state = "stopping".into();
        r.left_for_later = running.len().saturating_sub(resume.len());
    });

    // 3. Record what runs; take the main listener's copy back.
    let record = json!({
        "atMs": now_ms(),
        "oldPtydPid": old_pid,
        "bootId": owner.boot_id,
        "sessions": running.iter().map(|r| json!({"sid": r.sid, "canonicalOf": r.canonical_of})).collect::<Vec<_>>(),
        "resume": resume,
    });
    let _ = std::fs::write(ptyd.paths().dir.join("host-restart.json"), record.to_string());
    let main_fd = owner.take_fd(MAIN_LISTENER_NAME).ok().flatten();
    log_debug!("[ptyd] host restart: ending {} session(s) ({} cut mid-turn), resuming {} workspace(s) after", running.len(), cut, resume.len());

    // 4. End every session and the old ptyd, as a quit does.
    // Debug builds: a host that keeps running past its shutdown (tests).
    let keeps_running = cfg!(debug_assertions) && std::env::var_os("K2_PTYD_TEST_HOST_KEEPS_RUNNING").is_some();
    let ended = if keeps_running { 0 } else { crate::daemon_stop::end_all_ptyd_sessions(&owner) };
    set_run(|r| r.sessions_ended = ended.max(running.len()));
    if let Some(pid) = old_pid {
        let t = Instant::now();
        while k2_core_origin::pid_alive(pid) && t.elapsed() < OLD_EXIT_WAIT {
            std::thread::sleep(Duration::from_millis(50));
        }
        if k2_core_origin::pid_alive(pid) {
            return Err(format!("the old terminal host (pid {pid}) is still running; its sessions ended, but new agents would still start under it. Restart this Mac to finish"));
        }
    }
    let t = Instant::now();
    while !owner.is_dead() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(25));
    }

    // 5. A fresh ptyd from this daemon.
    set_run(|r| r.state = "starting".into());
    let fresh = ptyd.owner().map_err(|e| format!("a new terminal host didn't start ({e}); agents start in-process until one does"))?;
    if let Some(fd) = main_fd.as_ref() {
        if let Err(e) = fresh.hold_fd(MAIN_LISTENER_NAME, fd) {
            log_debug!("[ptyd] host restart: main listener not held by the new host: {e}");
        }
    }
    let new_pid = ptyd.ptyd_pid();
    RESTARTED_ONCE.store(true, std::sync::atomic::Ordering::Release);
    forget_detection();
    set_run(|r| {
        r.new_ptyd_pid = new_pid;
        r.state = "resuming".into();
    });
    log_debug!("[ptyd] host restart: new terminal host pid {:?} (was {:?})", new_pid, old_pid);
    drop(gate);

    // 6. Each main agent back, resuming its conversation.
    for project_id in resume {
        let outcome = match project_path(&project_id) {
            None => Err("the workspace is gone".to_string()),
            Some(path) => crate::canonical_session::ensure_canonical_session(&path),
        };
        match outcome {
            Ok(out) => {
                crate::active_reaper::note_workspace_need(&out.project_id);
                set_run(|r| r.resumed.push(project_id.clone()));
            }
            Err(e) => {
                log_debug!("[ptyd] host restart: {project_id} not resumed: {e}");
                set_run(|r| r.resume_failed.push((project_id.clone(), e)));
            }
        }
    }
    Ok(())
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
            _ => Err(refuse(403, "owner_only", "restarting the terminal host is for the server's owner or an admin")),
        },
        Caller::Invalid => Err(refuse(401, "unauthorized", "the owner token or an owner or admin login")),
        _ => Err(refuse(
            403,
            "owner_only",
            format!(
                "a person restarts the terminal host, from Settings → General → Advanced or a terminal outside {} ({} daemon host-restart): it ends every agent and terminal tab, this one included",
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

/// POST's body: `{drainSeconds?, anyway?}`.
pub fn parse_post(body: &[u8]) -> Result<(u64, bool), CliResponse> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok((DRAIN_DEFAULT_SECS, false));
    }
    let v: Value = serde_json::from_slice(body).map_err(|_| refuse(400, "bad_request", "the body is JSON: {\"drainSeconds\": 0-90, \"anyway\": false}"))?;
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

pub fn handle(caller: Caller, is_post: bool, body: &[u8], _params: &HashMap<String, String>) -> CliResponse {
    let by = match person(&caller) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !is_post {
        return answer(200, status_body(&detection(), agents_accessibility(), last_run().as_ref()));
    }
    let (drain, anyway) = match parse_post(body) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let d = detect_now();
    if !d.needed && !anyway {
        return refuse(409, "not_needed", "the terminal host was started by this app; nothing to fix. Send {\"anyway\": true} to restart it all the same");
    }
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("daemon.host_restart", &by, format!("started drain={drain}s origin={}", d.origin), "cli", "-", "cli"));
    match start(drain, by) {
        Ok(run) => answer(202, json!({ "started": true, "drainSeconds": drain, "run": run })),
        Err("already_running") => refuse(409, "already_running", "a terminal host restart is under way"),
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
mod tests;
