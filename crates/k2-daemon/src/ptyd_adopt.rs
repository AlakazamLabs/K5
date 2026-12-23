//! k2-ptyd S3: adopting agent sessions after a daemon restart (PRD
//! prd-k2-ptyd-v1 §7.9, P29–P39, P43, P44, P79, P80, P89).
//!
//! A restart (update, `kickstart -k`, `systemctl restart`, a crash) leaves
//! every ptyd-hosted agent running in k2-ptyd. Boot takes them back:
//!
//! - **B0** ([`b0`]) right after the DB opens, before the first boot
//!   sweep: connect to the ptyd that is already running (never launch
//!   one), take ownership, list. The boot sweeps that assume "no terminal
//!   survives a restart" keep these sessions' rows, stamps and secrets dirs
//!   (`k2_core::terminal::ptyd::adopt::running_sids`).
//! - **B1** ([`b1`]) just before `set_ready`: rebuild each session from the
//!   ring (replay with query replies muted), register it under its
//!   original key and `SessionId`, start its exit observer, re-mark its
//!   LLM slot, drain pending signals, and clean up sessions that exited
//!   while the daemon was down. Bounded to 10 s; the rest are retried in
//!   the background. B1 finishes before `/boot-status` says ready, so the
//!   heartbeat monitor's boot overdue fire and the renderer's reattach see
//!   the adopted sessions (P29, P43).
//! - After ready ([`serve_adopted_cells`]): the per-cell `K2_HOOK_SOCK`
//!   listeners ptyd held across the restart start accepting (P44: never
//!   before ready; connections made meanwhile wait in the backlog).
//!
//! With no ptyd running, B0 is one `stat` and everything here is a no-op:
//! boot is unchanged. Adoption runs whenever a ptyd holds sessions, even
//! with the switch off (P68: the switch affects only new spawns).

use std::sync::Mutex;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use k2_core::log_debug;
use serde_json::{Map, Value};
#[cfg(unix)]
use k2_core::brand::PRODUCT_NAME;

/// Build the ptyd meta a spawn site records (PRD §7.5): `base` (workspace
/// uuid, secrets dir) plus the session key and the rest of the identity a
/// restarted daemon needs. Identity only (P72): never env values, tokens
/// or keys.
pub fn spawn_meta(
    mut base: Map<String, Value>,
    key: &str,
    site: &str,
    project_id: Option<&str>,
    program: Option<&str>,
    args: &[String],
    llm: Option<Value>,
) -> Map<String, Value> {
    base.insert("key".into(), key.into());
    base.insert("spawn_site".into(), site.into());
    let canonical = project_id.is_some_and(|p| !p.is_empty() && p == key);
    base.insert("canonical".into(), canonical.into());
    base.insert("hb_terminal".into(), key.contains(":hb:").into());
    if let Some(p) = project_id.filter(|p| !p.is_empty()) {
        base.entry("workspace_uuid").or_insert_with(|| p.into());
    }
    if let Some(conv) = k2_core::workspace::provider_resume::session_id_from_spawn_argv(program.unwrap_or(""), args) {
        base.insert("conversation_id".into(), conv.into());
    }
    base.insert("llm_slot".into(), llm.unwrap_or(Value::Null));
    base
}

/// What boot did, for the log and `/boot-status` (S6 reads [`report`]).
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Report {
    pub found_running: usize,
    pub found_exited: usize,
    pub adopted: usize,
    pub ended: usize,
    pub retried_in_background: usize,
    pub skipped: Option<String>,
    /// Adopted sessions whose passport the store had lost, re-minted into
    /// their own secrets dirs (their ids).
    pub passports_reminted: Vec<String>,
    /// Adopted sessions the store holds no usable passport for, which got
    /// no new one: (id, why). Their agents' K2 calls are refused until the
    /// tab restarts.
    pub passports_unusable: Vec<(String, String)>,
    /// Running sessions not adopted (yet) because whether their workspace
    /// is retired can't be read: left running, nothing typed in, no cell
    /// listener, tried again with a growing wait (their ids).
    pub waiting_retired_state: Vec<String>,
}

static REPORT: Mutex<Option<Report>> = Mutex::new(None);

/// The last boot's adoption report (`None` before B0).
pub fn report() -> Option<Report> {
    REPORT.lock().ok().and_then(|g| g.clone())
}

#[cfg(unix)]
fn update_report(f: impl FnOnce(&mut Report)) {
    if let Ok(mut g) = REPORT.lock() {
        f(g.get_or_insert_with(Report::default));
    }
}

static HOLD_UNTIL_READY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// S5 (no refused window): this boot is a restart that kept agents — B0
/// found sessions running in ptyd, or the main listener came back from
/// ptyd. Real routes that arrive before ready then wait for ready instead
/// of answering 503 (`dispatcher`, `boot_status::READY_WAIT`).
pub fn hold_until_ready() -> bool {
    HOLD_UNTIL_READY.load(std::sync::atomic::Ordering::Relaxed)
}

/// B0 (§7.9): the adoptable set. Call once, after the DB opens and before
/// the vault boot / heartbeat / activity sweeps.
pub fn b0() {
    #[cfg(unix)]
    {
        let scan = k2_core::terminal::ptyd::adopt::scan();
        if !scan.running.is_empty() {
            HOLD_UNTIL_READY.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        update_report(|r| {
            r.found_running = scan.running.len();
            r.found_exited = scan.exited.len();
            r.skipped = scan.skipped.clone();
        });
        match scan.skipped.as_deref() {
            // The common case: no ptyd → today's boot, and nothing logged.
            Some("no_ptyd") => {}
            Some(why) => log_debug!("[ptyd] B0: no adoption ({why})"),
            None => log_debug!(
                "[ptyd] B0: {} running and {} exited session(s) in ptyd",
                scan.running.len(),
                scan.exited.len()
            ),
        }
    }
}

/// P50: the main TCP listener the previous daemon left with ptyd (only
/// when B0 connected to one). Checked against this boot's bind address: a
/// changed LAN setting binds fresh instead.
pub fn take_main_listener() -> Option<k2_core::port_claim::ClaimedPort> {
    #[cfg(unix)]
    {
        use k2_core::terminal::ptyd::{client, MAIN_LISTENER_NAME};
        let owner = client::global().current_owner()?;
        let fd = match owner.take_fd(MAIN_LISTENER_NAME) {
            Ok(Some(fd)) => fd,
            Ok(None) => return None,
            Err(e) => {
                log_debug!("[ptyd] take main listener: {e}");
                return None;
            }
        };
        let listener = std::net::TcpListener::from(fd);
        let addr = listener.local_addr().ok()?;
        if addr.ip() != std::net::IpAddr::V4(k2_core::listen::bind_ip()) {
            log_debug!("[ptyd] held main listener is on {addr}, this boot binds {}; binding fresh", k2_core::listen::bind_ip());
            owner.release_fd(MAIN_LISTENER_NAME);
            return None;
        }
        log_debug!("[ptyd] took the main listener back from ptyd (port {})", addr.port());
        HOLD_UNTIL_READY.store(true, std::sync::atomic::Ordering::Relaxed);
        Some(k2_core::port_claim::ClaimedPort { port: addr.port(), listener, reused: true })
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// P50: give ptyd a copy of the main listener so a restart never closes
/// the port — when this daemon already talks to a ptyd (B0), or the switch
/// is on (ptyd will host the agents; this launches it). Switch off and no
/// ptyd: nothing.
pub fn hold_main_listener(listener: &std::net::TcpListener) {
    #[cfg(unix)]
    {
        use k2_core::terminal::ptyd::{client, Switch, MAIN_LISTENER_NAME};
        let ptyd = client::global();
        if Switch::resolve() == Switch::Off {
            // Adopted sessions (if any) keep running, but with the switch
            // off ptyd is on its way out: it must not keep the port.
            if let Some(o) = ptyd.current_owner() {
                o.release_fd(MAIN_LISTENER_NAME);
            }
            return;
        }
        let owner = match ptyd.current_owner() {
            Some(o) => o,
            None => match ptyd.owner() {
                Ok(o) => o,
                Err(e) => {
                    log_debug!("[ptyd] main listener not held: {e}");
                    return;
                }
            },
        };
        if let Err(e) = owner.hold_fd(MAIN_LISTENER_NAME, listener) {
            log_debug!("[ptyd] main listener not held: {e}");
        }
    }
    #[cfg(not(unix))]
    {
        let _ = listener;
    }
}

/// The session ids B0 found running in ptyd (the boot sweeps' keep set).
/// Empty with no ptyd.
pub fn running_sids() -> std::collections::HashSet<String> {
    #[cfg(unix)]
    {
        k2_core::terminal::ptyd::adopt::running_sids()
    }
    #[cfg(not(unix))]
    {
        std::collections::HashSet::new()
    }
}

/// B1 time bound (P29).
#[cfg(unix)]
const B1_BOUND: Duration = Duration::from_secs(10);
/// Per-session replay wait inside B1.
#[cfg(unix)]
const REPLAY_WAIT: Duration = Duration::from_secs(2);

/// Cell listeners taken back from ptyd, served once the daemon is ready.
#[cfg(unix)]
static HELD_CELLS: Mutex<Vec<(k2_core::session::SessionId, std::os::unix::net::UnixListener)>> = Mutex::new(Vec::new());
/// Adopted sessions whose cell socket must be rebound after ready (ptyd
/// held none for them).
#[cfg(unix)]
static REBIND_CELLS: Mutex<Vec<k2_core::session::SessionId>> = Mutex::new(Vec::new());

/// B1 (§7.9): adopt every running B0 session. Runs on the boot thread
/// inside the tokio runtime (the exit observers are tokio tasks), before
/// `set_ready`.
pub fn b1() {
    #[cfg(unix)]
    {
        use k2_core::terminal::ptyd::adopt;
        let running = adopt::running();
        let exited = adopt::exited();
        // Security review F2: the sweeps run on EVERY boot, ptyd or not.
        // With no ptyd (after a reboot, logout or a ptyd crash) nothing is
        // running, so every saved screen and carried row goes: they hold
        // screen contents and must never outlive their sessions (S-5).
        let keep = adopt::running_sids();
        let swept = crate::activity_store::sweep_carried_rows(&keep);
        if swept > 0 {
            log_debug!("[ptyd] B1: dropped {swept} carried activity row(s) of ended sessions");
        }
        let swept = k2_core::terminal::ptyd::snapshot::sweep(&keep);
        if swept > 0 {
            log_debug!("[ptyd] B1: dropped {swept} saved screen(s) of ended sessions");
        }
        k2_core::terminal::ptyd::snapshot::keep_out_of_backups(&k2_core::paths::k2_home().join("run"));
        let Some(owner) = k2_core::terminal::ptyd::client::global().current_owner() else {
            if !running.is_empty() {
                log_debug!("[ptyd] B1: the owner connection from B0 is gone; nothing adopted");
            }
            return;
        };
        cleanup_exited_while_down(&owner, &exited);
        if running.is_empty() {
            // Nothing survived. With the switch off this ptyd has no more
            // use: let it exit (it holds no session).
            if k2_core::terminal::ptyd::Switch::resolve() == k2_core::terminal::ptyd::Switch::Off {
                // A held terminal (a session handed to the sweeper just
                // above) keeps ptyd up: it refuses the plain shutdown
                // (`holding_pty`) until the release.
                match owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: false }) {
                    Ok(k2_ptyd::proto::Reply::Ok) => {}
                    other => log_debug!("[ptyd] switch off: ptyd kept running: {other:?}"),
                }
            }
            return;
        }
        let started = Instant::now();
        let mut left = Vec::new();
        for info in running {
            if started.elapsed() >= B1_BOUND {
                left.push(info);
                continue;
            }
            let wait = REPLAY_WAIT.min(B1_BOUND.saturating_sub(started.elapsed()));
            adopt_one(&owner, &info, wait, false);
        }
        if !left.is_empty() {
            update_report(|r| r.retried_in_background = left.len());
            log_debug!("[ptyd] B1: {} session(s) left for the background after {:?}", left.len(), B1_BOUND);
            let handle = tokio::runtime::Handle::current();
            let _ = std::thread::Builder::new().name("ptyd-adopt-late".into()).spawn(move || {
                let _rt = handle.enter();
                for info in left {
                    adopt_one(&owner, &info, REPLAY_WAIT, true);
                }
            });
        }
        if let Some(r) = report() {
            log_debug!(
                "[ptyd] B1: adopted {} session(s), ended {} in {:?}",
                r.adopted,
                r.ended,
                started.elapsed()
            );
            say_passport_trouble(&r.passports_reminted, &r.passports_unusable);
        }
    }
}

/// The retired workspace a surviving session belongs to, if any
/// (prd-retire-agent-v1 S1): the workspace its spawn recorded in the ptyd
/// meta, the id its key names (`<pid>`, `<pid>:hb:…`), or the workspace
/// that owns the folder it was started in (the meta's `cwd`). Each is
/// checked.
#[cfg(test)]
pub(crate) fn retired_workspace_of(meta: &Value, key: &str) -> Option<String> {
    adopt_blocked(meta, key).and_then(crate::retire_guard::Blocked::retired)
}

/// Why a surviving session isn't adopted: its workspace is retired, or
/// whether it is can't be read.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn adopt_blocked(meta: &Value, key: &str) -> Option<crate::retire_guard::Blocked> {
    crate::retire_guard::blocked(crate::retire_guard::Subject {
        project_id: meta.get("workspace_uuid").and_then(Value::as_str),
        cwd: meta.get("cwd").and_then(Value::as_str),
        key: Some(key),
        session_id: None,
    })
}

/// One running session left unadopted while nobody could say whether its
/// workspace is retired.
#[cfg(unix)]
struct Waiting {
    owner: Option<std::sync::Arc<k2_core::terminal::ptyd::client::Owner>>,
    project_id: Option<String>,
    cwd: Option<String>,
    key: String,
}

#[cfg(unix)]
static WAITING: std::sync::Mutex<std::collections::BTreeMap<String, Waiting>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// End a session kept over a restart: in the terminal host, its cell
/// listener, its passport, its saved screen.
#[cfg(unix)]
fn end_session(owner: &std::sync::Arc<k2_core::terminal::ptyd::client::Owner>, sid: &str, why: &str) {
    use k2_core::terminal::ptyd::{adopt, client};
    log_debug!("[ptyd] B1: ending session={sid} ({why})");
    client::end_sessions(owner, &[sid.to_string()]);
    owner.release_fd(&k2_core::terminal::ptyd::cell_listener_name(sid));
    if let Some(id) = k2_core::session::SessionId::parse(sid) {
        crate::session_token::revoke_session(&id);
    }
    k2_core::terminal::ptyd::snapshot::remove(sid);
    adopt::mark_settled(sid);
    update_report(|r| r.ended += 1);
}

/// A retire of `project_id` (folder `path`): the sessions of it kept over a
/// restart but not adopted yet (its standing couldn't be read then) end
/// now. Their ids.
pub(crate) fn end_waiting_for(project_id: &str, path: &str) -> Vec<String> {
    #[cfg(unix)]
    {
        let root = path.trim_end_matches('/');
        let mine = |w: &Waiting| {
            w.project_id.as_deref() == Some(project_id)
                || w.key.split([':', '/']).next() == Some(project_id)
                || (!root.is_empty() && w.cwd.as_deref().is_some_and(|c| c == root || c.starts_with(&format!("{root}/"))))
        };
        let gone: Vec<(String, Waiting)> = {
            let mut g = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            let ids: Vec<String> = g.iter().filter(|(_, w)| mine(w)).map(|(s, _)| s.clone()).collect();
            ids.into_iter().filter_map(|s| g.remove(&s).map(|w| (s, w))).collect()
        };
        for (sid, w) in &gone {
            UNREADABLE_TRIES.lock().unwrap_or_else(|e| e.into_inner()).remove(sid);
            update_report(|r| r.waiting_retired_state.retain(|s| s != sid));
            if let Some(owner) = &w.owner {
                end_session(owner, sid, "its workspace was retired before it could be adopted");
            }
        }
        gone.into_iter().map(|(s, _)| s).collect()
    }
    #[cfg(not(unix))]
    {
        let _ = (project_id, path);
        Vec::new()
    }
}

/// Tests: a session left unadopted, with no terminal host behind it.
#[cfg(all(test, unix))]
pub(crate) fn wait_for_tests(sid: &str, project_id: Option<&str>, cwd: Option<&str>, key: &str) {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).insert(
        sid.to_string(),
        Waiting { owner: None, project_id: project_id.map(str::to_string), cwd: cwd.map(str::to_string), key: key.to_string() },
    );
}

/// How long to wait before try `tries + 1` for a session whose workspace's
/// standing can't be read: 10 s, doubling, at most 10 minutes.
#[cfg(unix)]
pub(crate) fn unreadable_retry_after(tries: u32) -> Duration {
    Duration::from_secs((10u64 << tries.saturating_sub(1).min(6)).min(600))
}

#[cfg(unix)]
static UNREADABLE_TRIES: std::sync::Mutex<std::collections::BTreeMap<String, u32>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Adopt one running session. `late`: B1's bound has passed and the
/// daemon may already be ready, so its cell listener is served at once.
#[cfg(unix)]
fn adopt_one(owner: &std::sync::Arc<k2_core::terminal::ptyd::client::Owner>, info: &k2_ptyd::proto::SessionInfo, wait: Duration, late: bool) {
    use k2_core::terminal::ptyd::adopt;
    let sid = info.sid.clone();
    let end = |why: &str| end_session(owner, &sid, why);
    let meta = &info.meta;
    let Some(key) = meta.get("key").and_then(Value::as_str).filter(|k| !k.is_empty()).map(str::to_string) else {
        // Spawned by a daemon without adoption (0.46.3): nothing to adopt it
        // under. Today's restart semantics for it: end it.
        return end("no session key in its meta");
    };
    // Security review F1: a remote-session grant shell is never adopted.
    // Its grant binding lived only in the previous daemon's memory, so
    // adopted it would be a shell `revoke`/`disable` can't end. Spawns keep
    // them in-process (`may_survive_restart`); this ends any that a daemon
    // without that rule left in ptyd.
    if k2_core::workspace_session_handles::is_remote_shell_agent_name(&key) {
        return end("a remote-session grant shell: its grant binding can't survive a restart");
    }
    // prd-retire-agent-v1 S1 (route D): a session of a retired workspace
    // is never adopted (a retire made while the daemon was down, or a kill
    // that failed): it is ended, and its passport revoked, instead. This
    // check is before `register` and the pending-live drain below.
    // Retired: ended. Whether it is can't be read (the database stayed
    // busy): not adopted yet, and never ended for that (below).
    let decided = |sid: &str| {
        UNREADABLE_TRIES.lock().unwrap_or_else(|e| e.into_inner()).remove(sid);
        WAITING.lock().unwrap_or_else(|e| e.into_inner()).remove(sid);
        update_report(|r| r.waiting_retired_state.retain(|s| s != sid));
    };
    let blocked = adopt_blocked(meta, &key);
    if !matches!(blocked, Some(crate::retire_guard::Blocked::Unreadable)) {
        decided(&sid);
    }
    match blocked {
        Some(crate::retire_guard::Blocked::Retired(ws)) => {
            k2_core::agent_retirement::note_refusal(&ws, "ptyd-adopt", k2_core::agent_retirement::path::SPAWN);
            return end("its workspace is retired");
        }
        Some(crate::retire_guard::Blocked::Unreadable) => {
            // Not adopted while nobody can say, and never ended for it: a
            // live agent's work isn't killed because the database was busy.
            // It keeps running in the terminal host, with nothing typed in
            // and no cell listener, and is tried again with a growing wait
            // (up to 10 minutes): adopted if it isn't retired, ended if it is.
            let tries = {
                let mut t = UNREADABLE_TRIES.lock().unwrap_or_else(|e| e.into_inner());
                let n = t.entry(sid.clone()).or_insert(0);
                *n += 1;
                *n
            };
            let wait = unreadable_retry_after(tries);
            log_debug!("[ptyd] B1: session={sid} not adopted yet: whether its workspace is retired can't be read (try {tries}, again in {wait:?})");
            update_report(|r| {
                if !r.waiting_retired_state.contains(&sid) {
                    r.waiting_retired_state.push(sid.clone());
                }
            });
            WAITING.lock().unwrap_or_else(|e| e.into_inner()).insert(
                sid.clone(),
                Waiting {
                    owner: Some(std::sync::Arc::clone(owner)),
                    project_id: meta.get("workspace_uuid").and_then(Value::as_str).map(str::to_string),
                    cwd: meta.get("cwd").and_then(Value::as_str).map(str::to_string),
                    key: key.clone(),
                },
            );
            let (owner, info) = (std::sync::Arc::clone(owner), info.clone());
            let handle = tokio::runtime::Handle::try_current().ok();
            let retry = std::thread::Builder::new().name("ptyd-adopt-retry".into()).spawn(move || {
                let _rt = handle.as_ref().map(|h| h.enter());
                std::thread::sleep(wait);
                // A retire meanwhile ended it ([`end_waiting_for`]).
                if WAITING.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&info.sid) {
                    adopt_one(&owner, &info, REPLAY_WAIT, true);
                }
            });
            if let Err(e) = retry {
                log_debug!("[ptyd] B1: session={sid} can't be tried again ({e}); it stays running, not adopted, until the next restart");
            }
            return;
        }
        None => {}
    }
    // P89: adoption is not a revive — but never two sessions under one key.
    if let Some(existing) = crate::v2_session_map::lookup_by_agent_name(&key) {
        if existing.session_id.to_string() != sid {
            return end(&format!("key {key} already has a live session {}", existing.session_id));
        }
    }
    let session = match adopt_on_its_engine(info, owner, wait) {
        Ok(s) => s,
        Err(e) => return end(&format!("rebuild failed: {e}")),
    };
    let session_id = session.session_id;
    // P33: this conversation is running; no path may resume it again.
    let conversation = meta
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| k2_core::workspace::provider_resume::session_id_from_spawn_argv(session.program.as_deref().unwrap_or(""), &session.args));
    if let Some(c) = conversation.as_deref() {
        adopt::hold_conversation(c, &sid);
    }
    // 0.46.18: how K2 started it, from the meta (an older daemon's meta
    // has none: an agent's). Before it is registered.
    crate::session_origin::record(session_id, crate::session_origin::from_meta(meta));
    // What it was started from (its own message keys, its address).
    crate::session_preset::record_started(session_id, crate::session_preset::Started::adopted(&key, meta));
    // P34: register under the original key and SessionId.
    crate::v2_session_map::register(key.clone(), std::sync::Arc::clone(&session));
    // A retire that went in between the check above and here: its stop
    // didn't see this session yet; it ends now.
    if let Some(crate::retire_guard::Blocked::Retired(ws)) = adopt_blocked(meta, &key) {
        crate::v2_session_map::unregister(&key);
        session.kill();
        k2_core::agent_retirement::note_refusal(&ws, "ptyd-adopt", k2_core::agent_retirement::path::SPAWN);
        return end("its workspace was retired while it was being adopted");
    }
    // 0.47.5: a client's label for this sidecar maps to it again.
    crate::client_label::note_adopted(meta, &key);
    // An open-ended sidecar's id that didn't count yet counts once it has
    // run long enough, a restart or not (we-choose@1).
    crate::sidecar_custom::adopted(&key, &session_id);
    // S2a: an adopted live pane session keeps its printed screen on a
    // resize from now, not only after its next hello.
    keep_screen_if_pane(&session);
    // P37: the row the previous daemon carried (a turn that was running
    // is still `working`); none or stale → unconfirmed (DA30).
    let carried = crate::activity_store::restore_after_adoption(&sid);
    crate::held_messages::recall_question(&sid);
    // OSC 7501: reports count only from here (the row is restored, the
    // replay is done; anything the program printed before is dropped).
    session.mark_osc_ready();
    // prd-vault-gaps-v1 item 3: its ssh-agent socket, from the daemon's own
    // record (bound to this ptyd instance and process), now that it is adopted.
    crate::vault::ssh_agent::on_adopted(info, &owner.boot_id);
    crate::v2_spawn::spawn_child_exit_observer(key.clone(), std::sync::Arc::clone(&session), None, None, None, None, None);
    // P80: the slot is in use by this (same) agent process.
    if let Some(llm) = meta.get("llm_slot").filter(|v| !v.is_null()) {
        crate::llm_accounts_runtime::reseed_after_adoption(llm, info.pid);
    }
    // 0.46.9: the token a heartbeat session started on (hb_stale).
    if let Some(started) = meta.get("hb_started_on").filter(|v| !v.is_null()) {
        crate::hb_stale::reseed_after_adoption(&session_id, started);
    }
    // Before the cell listener serves: this session's passport.
    if crate::session_token::scoped_hooks_enabled() {
        heal_passport(&session, &key, meta, late);
    }
    // P44: the cell listener ptyd held across the restart.
    if crate::session_token::scoped_hooks_enabled() {
        match crate::cell_uds::take_held_cell_listener(owner, &session_id) {
            Ok(Some(l)) if late => crate::cell_server::serve_cell(session_id, l, None),
            Ok(Some(l)) => HELD_CELLS.lock().unwrap_or_else(|p| p.into_inner()).push((session_id, l)),
            Ok(None) | Err(_) if late => crate::session_token::activate_cell_uds_for(&session),
            Ok(None) | Err(_) => REBIND_CELLS.lock().unwrap_or_else(|p| p.into_inner()).push(session_id),
        }
    }
    // P39: signals queued for this key while it had no session.
    let pending = crate::pending_live::drain_for_agent(&key);
    // S4a: a pane session gets them as one `deliver`, never keys.
    let joined = pending.iter().map(crate::signal_format::inject_bytes).collect::<Vec<_>>().join("\n");
    if !crate::pane_deliveries::deliver_bypassing(&sid.to_string(), &joined) {
        for signal in &pending {
            let live = crate::session_lookup::LiveSession(session.clone());
            if let Err(e) = crate::workspace_msg::type_signal(&live, &crate::signal_format::inject_bytes(signal)) {
                log_debug!("[ptyd] a queued signal for {key} wasn't typed in: {e}");
            }
        }
    }
    adopt::mark_settled(&sid);
    update_report(|r| r.adopted += 1);
    log_debug!(
        "[ptyd] B1: adopted session={} key={} pid={} conversation={} pending_drained={} activity_row={}",
        sid,
        key,
        info.pid,
        conversation.as_deref().unwrap_or("-"),
        pending.len(),
        if carried { "carried" } else { "fresh" }
    );
}

/// Whether a session the host kept goes back on kessel-term: only with
/// the terminal engine switch on, and only one kessel-term started (its
/// meta has kessel-term's object). Anything else, and everything with the
/// switch off, is adopted on the classic path.
#[cfg(unix)]
pub(crate) fn adopts_on_kessel_term(switch_on: bool, meta: &Value) -> bool {
    switch_on && meta.get(k2_core::terminal::kessel_meta::KEY).is_some_and(Value::is_object)
}

/// `meta` without kessel-term's object, when it has one. A session the
/// classic path takes back runs there from then on, so none of
/// kessel-term's state (its label and pin, its saved screen) can come back
/// over the classic path's at a later restart.
#[cfg(unix)]
pub(crate) fn without_kessel_state(meta: &Value) -> Option<Value> {
    let mut m = meta.clone();
    m.as_object_mut()?.remove(k2_core::terminal::kessel_meta::KEY)?;
    Some(m)
}

/// Adopt `info` on the engine it runs on ([`adopts_on_kessel_term`]). A
/// kessel-term adoption that fails leaves the program untouched, so the
/// classic path takes it then.
#[cfg(unix)]
fn adopt_on_its_engine(
    info: &k2_ptyd::proto::SessionInfo,
    owner: &std::sync::Arc<k2_core::terminal::ptyd::client::Owner>,
    wait: Duration,
) -> std::io::Result<std::sync::Arc<k2_core::terminal::DaemonPtySession>> {
    use k2_core::terminal::DaemonPtySession;
    let switch_on = crate::terminal_engine::Engine::at_start() == crate::terminal_engine::Engine::KesselTerm;
    if adopts_on_kessel_term(switch_on, &info.meta) {
        match DaemonPtySession::adopt_kessel(info, std::sync::Arc::clone(owner), wait) {
            Ok(s) => {
                k2_core::terminal::trace_engine(&info.sid, "kessel-term", "adopted");
                return Ok(s);
            }
            Err(e) => log_debug!("[ptyd] B1: session={} not adopted on kessel-term ({e}); adopting it on the classic path", info.sid),
        }
    }
    // kessel-term's state goes (the host's meta first, then its saved
    // screen); the classic path keeps the label and pin it reads at the top
    // level.
    let classic;
    let info = match without_kessel_state(&info.meta) {
        Some(meta) => {
            owner.send_nowait(k2_ptyd::proto::Request::UpdateMeta { sid: info.sid.clone(), meta: meta.clone() });
            k2_core::terminal::ptyd::snapshot::remove_kessel(&info.sid);
            classic = k2_ptyd::proto::SessionInfo { meta, ..info.clone() };
            &classic
        }
        None => info,
    };
    let adopted = DaemonPtySession::adopt(info, std::sync::Arc::clone(owner), wait);
    if adopted.is_ok() {
        k2_core::terminal::trace_engine(&info.sid, "classic", "adopted");
    }
    adopted
}

/// A live session the store has no passport for (the store was overwritten,
/// wiped or unreadable): its env token can never work again, and an agent
/// can't change its env. So the same session gets a new passport in its own
/// secrets dir, where the CLI and the hook script look for one. A revoked
/// session never does: `heal_adopted_session` checks. The principal is what
/// its spawn stamped: the workspace the spawn recorded in the ptyd meta, and
/// the agent address the spawn's own rule gives for its key and folder.
#[cfg(unix)]
fn heal_passport(session: &k2_core::terminal::DaemonPtySession, key: &str, meta: &Value, late: bool) {
    use crate::session_token::{heal_adopted_session, HookPrincipal, PassportHeal};
    let sid = session.session_id.to_string();
    let principal = || {
        let workspace_uuid = meta.get("workspace_uuid").and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty())?.to_string();
        let agent_address = match (meta.get("spawn_site").and_then(Value::as_str), session.cwd.as_deref()) {
            (Some("v2_spawn"), Some(cwd)) => crate::v2_spawn::passport_agent_address(key, &cwd.to_string_lossy()),
            _ => key.to_string(),
        };
        Some(HookPrincipal { workspace_uuid, agent_address })
    };
    let deliver = |token: &str| {
        let dir = meta
            .get("secrets_dir")
            .and_then(Value::as_str)
            .filter(|d| !d.is_empty())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no secrets dir"))?;
        crate::vault::spawn::deliver_passport(&sid, std::path::Path::new(dir), token).map(|_| ())
    };
    let (reminted, unusable) = match heal_adopted_session(&session.session_id, principal, deliver) {
        PassportHeal::Valid => return,
        PassportHeal::Revoked => (vec![], vec![(sid.clone(), "revoked".to_string())]),
        PassportHeal::Lost(why) => (vec![], vec![(sid.clone(), why)]),
        PassportHeal::Reminted => (vec![sid.clone()], vec![]),
    };
    // Agent Isolation (review F10): a re-minted passport is bound from the
    // cgroup the session's process is really in, when that is its agent's.
    if let (false, Some(pid)) = (reminted.is_empty(), session.child_pid()) {
        crate::agent_isolation::bind_from_live_cgroup(&session.session_id, pid as u32, meta.get("workspace_uuid").and_then(Value::as_str));
    }
    if late {
        say_passport_trouble(&reminted, &unusable);
    }
    update_report(|r| {
        r.passports_reminted.extend(reminted);
        r.passports_unusable.extend(unusable);
    });
}

/// The lines that would have shown the 2026-11-07 store loss in seconds.
#[cfg(unix)]
fn say_passport_trouble(reminted: &[String], unusable: &[(String, String)]) {
    if !reminted.is_empty() {
        log_debug!(
            "[ptyd] ERROR adoption found {} live session(s) with no passport in the store: re-minted into their own secrets dirs: {}",
            reminted.len(),
            reminted.join(", ")
        );
    }
    if !unusable.is_empty() {
        let list: Vec<String> = unusable.iter().map(|(s, why)| format!("{s} ({why})")).collect();
        log_debug!(
            "[ptyd] ERROR adoption found {} live session(s) with no usable passport and no new one: their {PRODUCT_NAME} calls get 403 until the tab restarts: {}",
            unusable.len(),
            list.join(", ")
        );
    }
}

/// P32: a session that exited while no daemon was attached — revoke its
/// token, drop its cell listener, remove its secrets dir (boot's vault
/// sweep already did: only RUNNING sessions' dirs are kept) and its ptyd
/// record (a terminal held past its exit, `ptyHold` in its meta: once its
/// scope is empty).
#[cfg(unix)]
fn cleanup_exited_while_down(owner: &std::sync::Arc<k2_core::terminal::ptyd::client::Owner>, exited: &[k2_ptyd::proto::SessionInfo]) {
    for info in exited {
        if let Some(id) = k2_core::session::SessionId::parse(&info.sid) {
            crate::session_token::revoke_session(&id);
            let _ = std::fs::remove_file(crate::cell_uds::cell_socket_path(&id));
        }
        owner.release_fd(&k2_core::terminal::ptyd::cell_listener_name(&info.sid));
        k2_core::terminal::ptyd::finished(owner, &info.sid, k2_core::agent_pty_hold::from_meta(&info.meta));
        k2_core::terminal::ptyd::snapshot::remove(&info.sid);
        log_debug!("[ptyd] B1: session={} exited while the daemon was down ({:?})", info.sid, info.state);
    }
}

/// P44: after `set_ready`, serve the cell listeners B1 took back (and
/// rebind the ones ptyd didn't hold).
pub fn serve_adopted_cells() {
    #[cfg(unix)]
    {
        let held: Vec<_> = std::mem::take(&mut *HELD_CELLS.lock().unwrap_or_else(|p| p.into_inner()));
        for (id, l) in held {
            crate::cell_server::serve_cell(id, l, None);
        }
        let rebind: Vec<_> = std::mem::take(&mut *REBIND_CELLS.lock().unwrap_or_else(|p| p.into_inner()));
        for id in rebind {
            if let Some(s) = crate::v2_session_map::lookup_by_session_id(&id) {
                crate::session_token::activate_cell_uds_for(&s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// kessel-term adopts only its own sessions, and only with the switch
    /// on: with it off every session is the classic path's.
    #[cfg(unix)]
    #[test]
    fn only_kessel_terms_own_sessions_go_back_on_it_and_only_with_the_switch_on() {
        let kessel = serde_json::json!({"key": "k", "kessel_term": {"label": "x", "label_source": "pty", "pin": null}});
        let classic = serde_json::json!({"key": "k", "label": "x", "label_source": "Pty", "pin": null});
        assert!(adopts_on_kessel_term(true, &kessel));
        assert!(!adopts_on_kessel_term(false, &kessel), "switch off: classic");
        assert!(!adopts_on_kessel_term(true, &classic), "a classic session stays classic");
        assert!(!adopts_on_kessel_term(false, &classic));
        assert!(!adopts_on_kessel_term(true, &Value::Null));
        let not_an_object = serde_json::json!({"key": "k", "kessel_term": "x"});
        assert!(!adopts_on_kessel_term(true, &not_an_object), "kessel-term's state is an object");
    }

    /// A session the classic path takes back loses kessel-term's object and
    /// nothing else (the label and pin the classic path reads stay).
    #[cfg(unix)]
    #[test]
    fn the_classic_path_drops_kessel_terms_state_and_keeps_the_rest() {
        let meta = serde_json::json!({"key": "k", "label": "Renamed", "label_source": "Locked", "pin": {"cols": 100, "rows": 30, "set_by": null}, "kessel_term": {"label": "Renamed", "label_source": "locked", "pin": null}});
        let out = without_kessel_state(&meta).expect("it had kessel-term's object");
        assert!(out.get("kessel_term").is_none());
        for k in ["key", "label", "label_source", "pin"] {
            assert_eq!(out[k], meta[k], "{k}");
        }
        assert_eq!(without_kessel_state(&serde_json::json!({"key": "k"})), None, "nothing to drop");
        assert_eq!(without_kessel_state(&Value::Null), None);
    }

    #[test]
    fn spawn_meta_records_identity_only() {
        let mut base = Map::new();
        base.insert("secrets_dir".into(), "/run/k2/secrets/abc-1234".into());
        let pid = "4f6e9a1c-1111-4222-8333-944455556666";
        let conv = "0b4d1f7e-4f8f-4c66-9d11-3a3e8f6a7c21";
        let m = spawn_meta(
            base,
            pid,
            "spawn",
            Some(pid),
            Some("claude"),
            &["--resume".into(), conv.into()],
            Some(serde_json::json!({"slot": "acct-1", "person": null})),
        );
        assert_eq!(m["key"], pid);
        assert_eq!(m["canonical"], true);
        assert_eq!(m["hb_terminal"], false);
        assert_eq!(m["workspace_uuid"], pid);
        assert_eq!(m["conversation_id"], conv);
        assert_eq!(m["spawn_site"], "spawn");
        assert_eq!(m["llm_slot"]["slot"], "acct-1");
        assert_eq!(m["secrets_dir"], "/run/k2/secrets/abc-1234");

        let hb = spawn_meta(Map::new(), &format!("{pid}:hb:nightly"), "spawn", Some(pid), Some("claude"), &[], None);
        assert_eq!(hb["canonical"], false);
        assert_eq!(hb["hb_terminal"], true);
        assert!(hb.get("conversation_id").is_none());
        assert_eq!(hb["llm_slot"], Value::Null);
    }

    /// A restart: the origin a spawn put in the base meta survives
    /// `spawn_meta` and reads back through `from_meta`, as the next
    /// daemon's adoption reads it. No origin at all is an agent's.
    #[test]
    fn spawn_meta_keeps_the_origin() {
        use crate::session_origin::{from_meta, SessionOrigin, META_KEY};
        let key = format!("tab-{}", uuid::Uuid::new_v4());
        for origin in [SessionOrigin::PersonShellTab, SessionOrigin::Agent] {
            let mut base = Map::new();
            base.insert(META_KEY.into(), origin.as_str().into());
            let m = spawn_meta(base, &key, "v2_spawn", Some("4f6e9a1c-1111-4222-8333-944455556666"), None, &[], None);
            assert_eq!(m[META_KEY], origin.as_str(), "{origin:?} stays in the meta");
            assert_eq!(from_meta(&Value::Object(m)), origin, "{origin:?} reads back after a restart");
        }
        let none = spawn_meta(Map::new(), &key, "v2_spawn", None, None, &[], None);
        assert_eq!(from_meta(&Value::Object(none)), SessionOrigin::Agent, "no origin: an agent's (fail closed)");
    }
}

/// An adopted session that `pane_sessions` knows as a live (or stalled)
/// pane keeps its printed screen on a resize; a raw one, or any other
/// session, clears. The store is read and its guard dropped
/// before the flag (which takes the Term lock) is set.
#[cfg(unix)]
fn keep_screen_if_pane(session: &k2_core::terminal::DaemonPtySession) {
    use k2_core::pane::sessions::{self, PaneState};
    let sid = session.session_id.to_string();
    let state = {
        let Some(db) = k2_core::db::try_shared() else { return };
        let conn = db.lock();
        sessions::get(&conn, &sid).ok().flatten().map(|r| r.state)
    };
    if matches!(state, Some(PaneState::Live | PaneState::Stalled | PaneState::Starting)) {
        session.set_keep_screen_on_resize(true);
    }
}
