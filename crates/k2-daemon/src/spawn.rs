//! Shared session-spawn helper used by every code path that launches
//! a daemon-owned PTY session.
//!
//! In 0.39.0 the legacy v1 (`SessionStreamSession` / Kessel-T0) path
//! was retired along with `/cli/sessions/spawn`. What remains is the
//! Kessel helper (`spawn_agent_session_v2_blocking`) which is
//! called from `/cli/sessions/v2/spawn`, `DaemonWakeProvider::wake`,
//! and other daemon-internal launchers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use k2_core::log_debug;
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use parking_lot::Mutex;

use crate::pending_live;
use crate::signal_format;
use crate::v2_session_map;

/// Per-canonical-key single-flight for mismatch-kill + resume-spawn (R17).
/// Shared by `ensure_pinned_chat` (including forceRespawn), this helper,
/// and `v2_spawn::spawn_session` so a second waiter reuses the resume PTY
/// instead of exec'ing a second `--session-id` or minting a shell.
static CANONICAL_SPAWN_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

pub(crate) fn canonical_spawn_lock(key: &str) -> Arc<Mutex<()>> {
    let map = CANONICAL_SPAWN_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    guard
        .entry(key.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

/// Basename of a spawn program (`/opt/homebrew/bin/claude` → `claude`).
pub(crate) fn program_basename(program: &str) -> &str {
    let trimmed = program.trim();
    // Windows: `C:\\…\\claude.cmd` is `claude` (its folder, quotes and
    // extension off), as everywhere else that names a program there.
    if cfg!(windows) {
        return k2_core::workspace::provider_resume::windows_program_name(trimmed);
    }
    std::path::Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(trimmed)
}

/// Whether `live.program` is acceptable for a spawn whose expected command
/// is `expected`. `expected = None` means the caller is not a harness spawn
/// (empty-command tab / remote shell) — any live child reuses.
///
/// Canonical resume/fresh always passes `Some(resolved.command)`. `None` /
/// login-shell / `$SHELL` / `zsh`/`bash`/`sh`/`cmd.exe`/`pwsh` / a different
/// binary is a mismatch against a harness (R4 / R15).
pub(crate) fn live_program_matches(live: Option<&str>, expected: Option<&str>) -> bool {
    let Some(expected) = expected.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(live) = live.map(str::trim).filter(|s| !s.is_empty()) else {
        // `program: None` is alacritty's login shell — never a harness.
        return false;
    };
    if live == "$SHELL" {
        return false;
    }
    program_basename(live).eq_ignore_ascii_case(program_basename(expected))
}

/// A start's command line once what cmd.exe can't carry is off it
/// ([`fit_for_cmd`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CmdFit {
    /// The line without the first message (what a restart replays).
    pub identity: Vec<String>,
    /// The line that starts now.
    pub exec: Vec<String>,
    /// The first message is still on the line.
    pub attached: bool,
    /// The identity brief that came off the line, from its marker on (with
    /// how to answer, for a custom model): typed in as a message once the
    /// program is ready.
    pub typed_brief: Option<String>,
}

/// Windows runs a `.bat`/`.cmd` that is no shim K2 can run directly
/// through cmd.exe (`through_cmd`, [`k2_core::terminal::win_cmd::runs_through_cmd`]),
/// and cmd.exe ends a command at a line break, so a start with one in an
/// argument would be refused. The first message and the identity brief
/// often have one: they come off the line instead, never refused. The first
/// message is typed in once the program is ready (the caller's not-attached
/// path); the brief is typed as a message line ([`CmdFit::typed_brief`]).
/// The brief is the value with [`crate::cell_identity::IDENTITY_BRIEF_MARKER`]:
/// a person's own value it was joined to stays, and the flag with it.
/// When the brief comes off, the first message comes off too, even a
/// one-line one: on the line it would run before the brief, which is typed
/// first (`session_preset::brief_first`).
/// Anything else (not through cmd.exe, or nothing to move) is as given.
pub(crate) fn fit_for_cmd(through_cmd: bool, identity: Vec<String>, exec: Vec<String>, attached: bool) -> CmdFit {
    use crate::cell_identity::IDENTITY_BRIEF_MARKER;
    use k2_core::terminal::win_cmd::cmd_can_carry;
    let carried = |args: &[String]| args.iter().all(|a| cmd_can_carry(a));
    if !through_cmd || carried(&exec) {
        return CmdFit { identity, exec, attached, typed_brief: None };
    }
    // The brief: its value goes from the marker on, the flag before it too
    // when nothing of a person's is left in that value.
    let mut kept: Vec<String> = Vec::with_capacity(identity.len());
    let mut typed_brief = None;
    for arg in &identity {
        match arg.find(IDENTITY_BRIEF_MARKER) {
            Some(at) if typed_brief.is_none() && !cmd_can_carry(arg) => {
                typed_brief = Some(arg[at..].to_string());
                let own = arg[..at].strip_suffix("\n\n").unwrap_or(&arg[..at]);
                if own.is_empty() {
                    if kept.last().is_some_and(|f| f.starts_with('-')) {
                        kept.pop();
                    }
                } else {
                    kept.push(own.to_string());
                }
            }
            _ => kept.push(arg.clone()),
        }
    }
    // The first message: kept only when it can go as written, and only
    // when no brief came off (the brief goes in before it).
    let (exec, attached) = match (attached, exec.strip_prefix(identity.as_slice())) {
        (true, Some(tail)) if carried(tail) && typed_brief.is_none() => ([kept.as_slice(), tail].concat(), true),
        _ => (kept.clone(), false),
    };
    CmdFit { identity: kept, exec, attached, typed_brief }
}

/// Windows: whether `program` runs through cmd.exe, with the PATH in
/// `env` (else this process's): only then does [`fit_for_cmd`] move
/// anything. Tests on any OS make it true ([`through_cmd_for_tests`]).
pub(crate) fn runs_through_cmd(program: Option<&str>, env: &HashMap<String, String>) -> bool {
    #[cfg(test)]
    if through_cmd_for_tests::on() {
        return program.is_some();
    }
    cfg!(windows)
        && program.is_some_and(|p| {
            let inherited = k2_core::terminal::login_path::env_path_entry(env)
                .map(|(_, v)| v.to_string())
                .unwrap_or_else(k2_core::terminal::login_path::process_path);
            k2_core::terminal::win_cmd::runs_through_cmd(p, &k2_core::terminal::login_path::augmented_path(&inherited))
        })
}

/// Tests: a start on this thread runs "through cmd.exe" while the guard
/// is held, so the Windows-only moves run (and are checked) on Linux too.
#[cfg(test)]
pub(crate) mod through_cmd_for_tests {
    use std::cell::Cell;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    pub(crate) struct Guard(());

    impl Drop for Guard {
        fn drop(&mut self) {
            ON.with(|c| c.set(false));
        }
    }

    pub(crate) fn hold() -> Guard {
        ON.with(|c| c.set(true));
        Guard(())
    }

    pub(super) fn on() -> bool {
        ON.with(Cell::get)
    }
}

/// What came off a cmd.exe line ([`fit_for_cmd`]) to be typed in.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct OffLine {
    /// The identity brief ([`CmdFit::typed_brief`]).
    pub brief: Option<String>,
    /// The first message, when the spawn types it itself (a recovered
    /// first turn, a host session's prompt). `None` when its caller types
    /// it (the not-attached path), which waits for the brief.
    pub first: Option<String>,
}

/// Type what came off a cmd.exe line ([`fit_for_cmd`]) once the
/// program is ready, before anything else is typed into it (a wake's
/// message, a caller's first message: `session_preset::brief_first`): the
/// brief, then the first message. A custom model is told how to answer on
/// its messages from then on (`session_preset::brief_came_off`). An agent
/// pane holds its own brief and first prompt. Call it once the session is
/// registered (and the retire recheck passed): the typing looks it up.
pub(crate) fn type_off_line(session_id: k2_core::session::SessionId, off: OffLine, program: Option<&str>) {
    if off.brief.is_none() && off.first.is_none() {
        return;
    }
    if !matches!(crate::pane_deliveries::route(&session_id.to_string()), crate::pane_deliveries::Route::Typed) {
        return;
    }
    if off.brief.is_some() {
        crate::session_preset::brief_came_off(&session_id);
    }
    let provider = k2_core::workspace::provider_resume::provider_resume_for_command(program.unwrap_or("")).map_or("", |p| p.provider);
    let gate = crate::session_preset::brief_first(&session_id);
    std::thread::spawn(crate::typing_rights::hand_over(move || {
        let _typing = gate.typing();
        let Some(live) = crate::session_lookup::lookup_by_session_id(&session_id) else {
            log_debug!("[daemon/spawn] session={session_id}: not found; what came off its cmd.exe line is not typed");
            return;
        };
        let profile = crate::session_preset::ready_profile(&live, provider);
        for (what, text) in [("brief", off.brief), ("first message", off.first)] {
            let Some(text) = text else { continue };
            let ok = crate::workspace_msg::type_first_turn(&session_id, &text, std::time::Duration::from_secs(60), &profile);
            log_debug!("[daemon/spawn] session={session_id}: {what} typed in (not on the cmd.exe line) delivered={ok}");
        }
    }));
}

/// Resolve a workspace's filesystem path from its project_id.
/// Used by the v2 spawn helper to seed the session label from the
/// agent display name (Phase B). `None` if the row is gone.
fn project_path_for_id(project_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(
        "SELECT path FROM projects WHERE id = ?1",
        rusqlite::params![project_id],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Input shape for a spawn. Shared by the HTTP handler
/// (`/cli/sessions/v2/spawn`) and the scheduler-wake path
/// (`DaemonWakeProvider`).
///
/// 0.37.0 canonicalization: every spawn carries `project_id` so the
/// v2 spawn helper can register under the canonical bare-`<project_id>`
/// key. Pre-0.37.0, callers passed bare `agent_name` and registered
/// under the bare key — `agents launch` and `--wake`'s auto-launch
/// path then ended up writing to different slots in the same map
/// (bare vs prefixed) and accumulating duplicate sessions per
/// workspace. With `project_id` set, both paths converge on the same
/// key and the canonical-session invariant holds.
///
/// `project_id` remains `Option<String>` for the rare bare-name
/// caller (no workspace context available). v2 callers that DO have
/// workspace context should always set it.
#[derive(Debug, Clone, Default)]
pub struct SpawnWorkspaceSessionRequest {
    pub agent_name: String,
    pub project_id: Option<String>,
    pub cwd: String,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub cols: u16,
    pub rows: u16,
    /// 0.37.8 — explicit canonical_key override. When `Some`, the v2
    /// spawn registers under THIS key in `v2_session_map` instead of
    /// the default `canonical_key_for(project_id)`. Used by heartbeat
    /// fires (`<project_id>:hb:<heartbeat_name>`) so they don't
    /// collide with the workspace's pinned chat session at the bare
    /// `<project_id>` slot. Default `None` = use the project_id-derived
    /// canonical key (the chat-tab lane).
    pub canonical_key: Option<String>,
    /// W2 (0.40.30): environment overrides for the child — the resolved
    /// preset's env map (migration 0070) and/or AGENT.md launch-block
    /// env, already merged by the caller (launch-block wins). Applied
    /// as `DaemonPtyConfig.env`, i.e. OVER inherited shell env where
    /// set, and UNDER any K2-internal injections. Values must never be
    /// logged. Empty = no overrides (byte-identical legacy spawn).
    pub env: HashMap<String, String>,
    /// R8 (prd-env-to-vault-v1): `env` was set by an Owner or Admin (an
    /// agent preset's env, migration 0070), so a `k2v://` reference in it
    /// resolves as the owner's choice. `false` (the default) for env an
    /// agent can write (an AGENT.md `launch:` block): its references
    /// resolve only for secrets this session may have (its own, or granted).
    pub env_owner_set: bool,
    /// Fire-once trailing interactive user message (k2 msg wake / same
    /// grammar as host-session launch-param). Applied AFTER identity splice
    /// onto ephemeral exec argv only. Never logged. None = today's spawn.
    /// For an agent pane (S4b) the door holds it as a `deliver` once the
    /// spawn returns, never on the line ([`FirstPrompt::Held`]).
    pub launch_prompt: Option<LaunchPrompt>,
    /// k2 sidecar SC30: the locked tab label. `None` = the workspace's
    /// agent display name (the canonical / heartbeat lanes). Sidecar
    /// spawns and sidecar wakes pass the chat's display name.
    pub label: Option<String>,
    /// The agent preset this session starts from, when the caller resolved
    /// one ([`crate::session_preset`]). `None`: an explicit command.
    pub preset_id: Option<String>,
}

/// A launch's first prompt (S4b): its text, and what the door needs to hold
/// it for an agent pane as any live message is held: its delivery id and
/// source, and the sender's type (an untrusted sender's prompt loses its
/// controls). `Debug` prints the text's size only.
#[derive(Clone)]
pub struct LaunchPrompt {
    pub text: String,
    /// The delivery's id and source, made once by its sender. `None`: a
    /// wake's own (`Origin::Wake`).
    pub tag: Option<crate::pane_deliveries::Tag>,
    /// The sender's type is untrusted (Postal, a guest).
    pub untrusted: bool,
}

impl LaunchPrompt {
    /// A prompt from K2 itself (a sidecar's brief pointer, a session
    /// opened with a first turn): a wake's id, trusted.
    pub fn plain(text: impl Into<String>) -> LaunchPrompt {
        LaunchPrompt { text: text.into(), tag: None, untrusted: false }
    }
}

impl std::fmt::Debug for LaunchPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchPrompt")
            .field("text", &format_args!("<{} bytes>", self.text.len()))
            .field("tag", &self.tag)
            .field("untrusted", &self.untrusted)
            .finish()
    }
}

/// What became of a launch's first prompt (S4b: the door holds
/// the command's number).
#[derive(Clone, Debug)]
pub enum FirstPrompt {
    /// The launch carried none.
    None,
    /// Typed keys: on the vendor's line.
    OnLine,
    /// Typed keys and not on the line (no launch form, too long), or a
    /// live session reused: the caller types it.
    NotAttached,
    /// An agent pane holds it as a `deliver`, queued right after the spawn
    /// and before the pending signals. A caller that answers for it waits
    /// on it ([`crate::pane_deliveries::HeldPrompt::wait`]); one that
    /// doesn't drops it, and the deliveries' worker tells a late failure.
    Held(crate::pane_deliveries::HeldPrompt),
    /// An agent pane, but the queueing refused it (the pane ended at once,
    /// or the prompt is over the link's limit): a failure, never typed.
    Failed(crate::pane_deliveries::PaneAnswer),
}

/// Output shape returned by the spawn helper. The caller needs the
/// session id (unique across the daemon), the agent name it ended up
/// registered as, and how many pending-live signals were drained on
/// boot. The owning `Arc` lives in `v2_session_map`.
///
/// `reused = true` when the v2 spawn helper found an existing
/// session under the canonical `<project_id>` key and returned it
/// instead of spawning a duplicate (idempotent `agents launch`).
/// When `reused` is true, `pending_drained` is 0 (the session was
/// already alive; any pending-live signals were drained on its
/// original spawn).
#[derive(Clone, Debug)]
pub struct SpawnWorkspaceSessionOutcome {
    pub session_id: SessionId,
    // Asserted via the LIB target by canonical_session_integration; never
    // read in the bin compile (main.rs builds this module privately).
    #[allow(dead_code)]
    pub agent_name: String,
    pub pending_drained: usize,
    pub reused: bool,
    /// What became of `launch_prompt` ([`FirstPrompt`]).
    pub first_prompt: FirstPrompt,
}

impl SpawnWorkspaceSessionOutcome {
    /// True when `launch_prompt` was appended to the vendor's exec argv
    /// (typed keys). False on reuse (the caller injects), when the
    /// provider or ARG_MAX path cannot attach (the caller pastes it), and
    /// for an agent pane (the door holds it).
    pub fn launch_prompt_attached(&self) -> bool {
        matches!(self.first_prompt, FirstPrompt::OnLine)
    }
}

/// Kessel spawn helper. Takes a `SpawnWorkspaceSessionRequest`
/// and returns a `SpawnWorkspaceSessionOutcome`; the produced session
/// is a `DaemonPtySession` registered in `v2_session_map`.
///
/// 0.37.0 canonicalization: when `req.project_id` is set, the session
/// registers under the prefixed key `<project_id>:<agent_name>` and
/// the function performs an **idempotency check** first — if a session
/// is already registered under that key and its child PID is still
/// alive, return the existing session_id with `reused=true` instead
/// of spawning a duplicate. This is what makes `agents launch`
/// idempotent end-to-end and closes Bixby's "session A vs B
/// accumulating" bug class.
///
/// When `req.project_id` is None (legacy bare-name callers, vanishingly
/// rare post-0.37.0), registration falls back to the bare agent_name
/// — the function works but the canonicalization invariant doesn't
/// apply. Production daemon callers always set project_id.
///
/// Synchronous: alacritty's IO thread is started in the background
/// by `DaemonPtySession::spawn`; this fn returns as soon as the PTY
/// is open and the Term + event loop are wired. No grow-then-shrink
/// dance is needed (v2 doesn't have the replay-ring seeding the
/// legacy path requires).
pub fn spawn_agent_session_v2_blocking(
    req: SpawnWorkspaceSessionRequest,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    spawn_agent_session_v2_with(req, SpawnOpts::default())
}

/// How a find-or-spawn treats a live session already under its key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpawnOpts {
    /// Evict (unregister + kill) a live session under the key instead of
    /// reusing it, so the new spawn runs the login pick (0.46.9: a stale
    /// heartbeat session, `hb_stale`).
    pub replace: bool,
    /// The role file has another launch block now, which this start doesn't
    /// use yet ([`crate::role_launch`]): said once it runs.
    pub held_back: bool,
    /// The role file's `cwd:` leads outside the project of a fenced agent,
    /// so it starts in its project folder: said once it runs.
    pub cwd_left_out: bool,
}

/// [`spawn_agent_session_v2_blocking`] with [`SpawnOpts`].
pub fn spawn_agent_session_v2_with(
    req: SpawnWorkspaceSessionRequest,
    opts: SpawnOpts,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    let canonical_key = canonical_key_for_request(&req);
    let lock = canonical_spawn_lock(&canonical_key);
    let _g = lock.lock();
    spawn_agent_session_v2_with_inner(req, opts)
}

/// Map key this request will occupy. Heartbeat overrides stay on
/// `{project_id}:hb:{name}`; chat is bare `project_id`.
pub(crate) fn canonical_key_for_request(req: &SpawnWorkspaceSessionRequest) -> String {
    match req.canonical_key.as_deref() {
        Some(k) if !k.is_empty() => k.to_string(),
        _ => match req.project_id.as_deref() {
            Some(pid) if !pid.is_empty() => crate::canonical_session::canonical_key_for(pid),
            _ => req.agent_name.clone(),
        },
    }
}

/// Find-or-spawn under `canonical_key`. Caller MUST hold
/// [`canonical_spawn_lock`] for that key (R17). Public helper takes
/// the lock; `ensure_pinned_chat` forceRespawn holds it across kill +
/// this inner so a concurrent empty v2/spawn cannot mint a shell in
/// the gap.
pub(crate) fn spawn_agent_session_v2_blocking_inner(
    req: SpawnWorkspaceSessionRequest,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    spawn_agent_session_v2_with_inner(req, SpawnOpts::default())
}

/// The find-or-spawn body. Caller MUST hold [`canonical_spawn_lock`].
fn spawn_agent_session_v2_with_inner(
    req: SpawnWorkspaceSessionRequest,
    opts: SpawnOpts,
) -> Result<SpawnWorkspaceSessionOutcome, String> {
    if req.agent_name.is_empty() {
        return Err("agent_name required".into());
    }

    // prd-retire-agent-v1 S1 (route A): a retired workspace starts nothing,
    // reused or new. Checked under the spawn lock, before any process.
    // A request with no `project_id` is resolved from its folder.
    if let Some(refused) = crate::retire_guard::spawn_refusal(
        req.project_id.as_deref(),
        &req.cwd,
        &canonical_key_for_request(&req),
    ) {
        return Err(refused);
    }

    // Canonical key construction.
    //
    // **0.37.5 contract:** every workspace has exactly one canonical
    // slot in v2_session_map, keyed on `project_id` alone. The agent's
    // name is metadata about the session (display label, persona file,
    // launch profile owner) — not part of the address. Pre-0.37.5 the
    // key was `<project_id>:<agent_name>`; the suffix was vestigial
    // post-0.37.0 unification (one agent per workspace) and caused
    // the renderer to compute the wrong key when its mode→name
    // mapping disagreed with AGENT.md's `name:` field. See
    // `canonical_session::canonical_key_for` for the full rationale.
    //
    // Project_id-less callers (delegated worktrees via
    // `/cli/agents/delegate`, legacy bare-name spawns) still register
    // under the bare agent_name — those don't represent canonical
    // workspace sessions and don't go through this code's
    // workspace-aware paths.
    // 0.37.8 — explicit canonical_key override takes precedence so
    // heartbeat fires can stay in their own per-heartbeat lane
    // (`<project_id>:hb:<name>`) without colliding with the chat tab's
    // bare-`<project_id>` slot. Default falls through to the
    // project_id-derived canonical key.
    let canonical_key = canonical_key_for_request(&req);
    let trust_home = trust_home(&req);

    // Idempotency: if a session is already registered under the
    // canonical key AND its child PID is alive AND its program matches
    // the requested harness (R4 / R15), return it. A live login shell
    // (`program: None`) or the wrong binary is NOT reusable — kill it
    // and fall through to resume-spawn. The map is normally kept
    // authoritative by the child-exit observer
    // (`v2_spawn::spawn_child_exit_observer`), but the `is_child_alive`
    // double-check closes the small race window between ChildExit
    // and unregister — and gracefully handles the rare case where
    // the observer task panicked or the broadcast channel closed
    // before ChildExit landed.
    if let Some(existing) = v2_session_map::lookup_by_agent_name(&canonical_key) {
        if !opts.replace
            && existing.is_child_alive()
            && live_program_matches(existing.program.as_deref(), req.command.as_deref())
        {
            // Folder trust (review A-M1): a live session is reused only
            // while its folder still passes the gate. A change that held
            // the folder again (or "Don't trust") stops it instead of
            // handing it more work.
            let live_cwd = existing.cwd.as_ref().map(|c| c.to_string_lossy().to_string()).unwrap_or_else(|| req.cwd.clone());
            if let Err(r) = crate::folder_trust::gate_live(
                &canonical_key,
                existing.program.as_deref(),
                &existing.args,
                &req.env,
                &live_cwd,
                trust_home.as_deref(),
                req.project_id.as_deref(),
                "spawn",
            ) {
                // A session that was running before this daemon started,
                // kept running in its held folder until the owner decides:
                // the person gets it (attach); only a new start is refused.
                if !crate::folder_trust::reuse_kept(&canonical_key, &existing, &r, "spawn") {
                    log_debug!(
                        "[daemon/spawn] not reusing session={} canonical_key={}: {} (stopped)",
                        existing.session_id,
                        canonical_key,
                        r.error
                    );
                    v2_session_map::unregister(&canonical_key);
                    existing.kill();
                    if r.error == k2_core::cli_folder_trust::gate::PENDING {
                        crate::folder_trust::hold_spawn(&r.scope, &req);
                    }
                    return Err(r.to_error_string());
                }
            }
            log_debug!(
                "[daemon/spawn] v2 reuse session={} canonical_key={} program={:?}",
                existing.session_id,
                canonical_key,
                existing.program,
            );
            return Ok(SpawnWorkspaceSessionOutcome {
                session_id: existing.session_id,
                agent_name: req.agent_name,
                pending_drained: 0,
                reused: true,
                first_prompt: if req.launch_prompt.as_ref().is_some_and(|p| !p.text.trim().is_empty()) {
                    FirstPrompt::NotAttached
                } else {
                    FirstPrompt::None
                },
            });
        }
        // Stale (child exited) OR program mismatch (shell / wrong
        // binary occupying the canonical slot). Unregister + kill
        // then spawn the requested harness. A session kept running in
        // its held folder until the owner decides is never stopped for a
        // start that folder refuses.
        if let Some(r) = crate::folder_trust::keep_instead_of_replacing(
            &canonical_key,
            &existing,
            req.command.as_deref(),
            req.args.as_deref().unwrap_or(&[]),
            &judged_env(&req),
            &req.cwd,
            trust_home.as_deref(),
            req.project_id.as_deref(),
            "spawn",
        ) {
            crate::folder_trust::hold_spawn(&r.scope, &req);
            return Err(r.to_error_string());
        }
        if let Some(line) = crate::agent_isolation::keep_while_not_yet(&existing) {
            return Err(line);
        }
        log_debug!(
            "[daemon/spawn] evicting v2 entry under canonical_key={} \
             alive={} live_program={:?} expected={:?} replace={}",
            canonical_key,
            existing.is_child_alive(),
            existing.program,
            req.command,
            opts.replace,
        );
        v2_session_map::unregister(&canonical_key);
        existing.kill();
    }

    // One runner per conversation (prd-workspace-sessions-cli-v1 WS-O13):
    // a `tab-*` spawn (k2 sidecar new, k2 sessions open, the k2 msg
    // sidecar wake) never resumes a conversation the workspace's pinned
    // chat owns or another live runner already holds. The same seam
    // `/cli/sessions/v2/spawn` asks; the doors map the prefix to a 409.
    // A Codex tab saved on one of Codex's own subagents' ids launches the
    // conversation that started it (past the reuse above; the check below
    // sees it, and registering the launch stamps it on the row).
    let mut req = req;
    if let Some(args) = req.args.as_mut() {
        crate::v2_spawn::resume_codex_root(&canonical_key, &req.cwd, req.command.as_deref(), args);
    }
    if k2_core::workspace_session_handles::is_tab_agent_name(&canonical_key) {
        let resumes = crate::v2_spawn::conversation_id_from_args(
            req.command.as_deref(),
            req.args.as_deref().unwrap_or(&[]),
        );
        if let Some(refused) = crate::conversation_owner::duplicate_refusal(
            &canonical_key,
            req.project_id.as_deref(),
            resumes.as_deref(),
        ) {
            return Err(crate::conversation_owner::spawn_refusal_text(&refused));
        }
    }

    // Folder-trust gate (prd-security-sweep-0464-v1 SS11). Every spawn but
    // a plain shell (canonical, heartbeat, wake, sidecar, agents launch,
    // terminal; `claude -p`, wrappers and launch-block commands included,
    // review A-H2) asks first, BEFORE the login slot home is prepared or any
    // grant is written. Held (a card is waiting): the request is queued and
    // retried once when the person trusts the folder. Denied: no harness.
    let gate_env = judged_env(&req);
    if let Err(r) = crate::folder_trust::gate_spawn(
        req.command.as_deref(),
        req.args.as_deref().unwrap_or(&[]),
        &gate_env,
        &req.cwd,
        trust_home.as_deref(),
        req.project_id.as_deref(),
        "spawn",
    ) {
        if r.error == k2_core::cli_folder_trust::gate::PENDING {
            crate::folder_trust::hold_spawn(&r.scope, &req);
        }
        return Err(r.to_error_string());
    }
    crate::folder_trust::note_spawn(&canonical_key, req.command.as_deref(), req.args.as_deref().unwrap_or(&[]), &gate_env);
    // An exempt shell named bare (`zsh`) starts as the login shell's
    // absolute path, never through the child's PATH (review round 3).
    let exempt_program = if k2_core::cli_folder_trust::needs_gate(req.command.as_deref(), req.args.as_deref().unwrap_or(&[]), &gate_env) {
        None
    } else {
        k2_core::cli_folder_trust::exempt_shell_path(req.command.as_deref())
    };

    // Phase B: seed the session's label with the workspace's
    // primary-agent display name and LOCK it. This is the
    // canonical workspace+agent session — its tab label should be
    // the friendly agent name (per the agent-display-name PRD),
    // never `claude --resume`'s "Claude Code" PTY title. Locked
    // means PTY title events still drive activity-marker
    // detection but cannot mutate the visible label.
    //
    // Resolving the label needs a project_path; we have project_id.
    // Look the path up via the agents-display helper's caching
    // resolver — falls back to the agent name when no project
    // row exists (legacy bare-name path) so the label still has
    // SOMETHING readable.
    let label_seed = if let Some(label) = req
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        label.to_string()
    } else if let Some(pid) = req.project_id.as_deref() {
        if !pid.is_empty() {
            project_path_for_id(pid)
                .map(|p| k2_core::workspace::display::agent_display_name(&p))
                .unwrap_or_else(|| req.agent_name.clone())
        } else {
            req.agent_name.clone()
        }
    } else {
        req.agent_name.clone()
    };

    // Convert the request shape into DaemonPtyConfig. v2 takes its
    // working directory as `Option<PathBuf>` rather than a String,
    // and stores `program: Option<String>` (vs legacy `command`),
    // but the wire shape is otherwise identical.
    let session_id = SessionId::new();
    // As in v2_spawn: what it starts from decides whether a tab is an agent's.
    let started = crate::session_preset::Started::starting(&canonical_key, req.preset_id.as_deref());
    req.command = started.program_to_run(req.command.take()).map_err(|why| crate::session_preset::script_changed_words(&why))?;
    let mut spawn_args = req.args.clone().unwrap_or_default();
    // k2-ptyd S3 (PRD §7.5 meta): what a restarted daemon needs to adopt
    // this session. Identity only (P72).
    let mut ptyd_meta = serde_json::Map::new();
    // Agent Isolation M1 (set with the passport below).
    let spawn_isolation;
    // The session's workspace: the one its caller names, else the one whose
    // folder it starts in (`start_workspace`). One value for the whole
    // spawn: the passport and the isolation are made from it.
    // Claude's bypass consent (plan 4b v6) is read by the workspace the
    // caller names, or the one whose folder this is exactly. So an accept
    // follows the session's own workspace: a sidecar in a worktree is its
    // workspace's, and a folder nobody named a workspace for asks.
    let named = req.project_id.clone().filter(|p| !p.is_empty());
    let workspace_uuid = crate::agent_isolation::session_workspace(named.as_deref(), &req.cwd)?;
    let consent_uuid = match named {
        Some(named) => named,
        None => k2_core::db::read(|conn| k2_core::workspace::agent_identity::resolve_project_id(conn, &req.cwd)).unwrap_or_default(),
    };
    // The part of the environment a person set. A preset an
    // agent chose is never the owner's (`agent_runtime_choice`): its vault
    // references need a grant.
    let owner_env = crate::agent_runtime_choice::owner_env(&workspace_uuid, req.env_owner_set, &req.env);
    // Only the preset row's own environment is a person's, never what a
    // custom model's profile adds under it.
    let owner_env = crate::session_preset::persons_part(req.preset_id.as_deref(), owner_env);
    let mut env = req.env.clone();
    let left_out = crate::start_env::keep_out_for(&mut env, &owner_env, !req.env_owner_set, &workspace_uuid, &req.cwd);
    let set_names = env.clone();
    // The agent pane (§3.4; S8b): the workspace and the
    // identity brief this door already holds, for the choke point. Never
    // parsed back out of the arguments.
    let mut pane_brief: Option<String> = None;
    // The names the vault delivers into the env (a pane launch with any
    // keeps typed keys).
    let mut pane_vault_env: Vec<String> = Vec::new();
    // A heartbeat's own lane: its durable args keep no brief.
    let heartbeat_lane;

    // COMPAT-58 (#58 Phase 1 / PR-A) — real passport at every agent spawn
    // path (wake / heartbeat / canonical / agents launch). Same seam as
    // `v2_spawn::spawn_session`: mint scoped token (default ON) and NEVER
    // leave the owner token in child env. Bare-PTY only here (no microVM).
    // The block's value is the workspace, for the pane field below.
    let pane_workspace = {
        let pane_id = session_id.to_string();
        let principal = crate::session_token::HookPrincipal {
            workspace_uuid: workspace_uuid.clone(),
            agent_address: req.agent_name.clone(),
        };
        let owner = k2_core::hook_config::get_token();
        let minted = crate::session_token::prepare_agent_spawn_env(
            &mut env,
            &session_id,
            &pane_id,
            principal,
            crate::session_token::CredMode::ApiKey,
            crate::session_token::Provider::Anthropic,
            None, // bare-PTY — never stage workspace API keys
            owner,
        );
        // Agent Isolation M1: the agent's own cgroup (and fence, when its
        // owner turned it on); the passport is bound to that cgroup.
        let mut iso = crate::agent_isolation::for_spawn(&session_id, &workspace_uuid, &req.cwd, true, minted);
        // K2 vault (KV19): this session's file/env secrets. References in
        // owner-set env resolve as the owner's; others need a grant (R8).
        let refs_from = crate::vault::spawn::SpawnRefs { owner_env: owner_env.clone(), ..Default::default() };
        let delivered = crate::vault::spawn::materialize(&mut env, &workspace_uuid, &session_id.to_string(), false, &refs_from);
        pane_vault_env.clone_from(&delivered.env_names);
        // As v2_spawn (secrets-view review V2): the fence opens the folder
        // the vault made for this session (a heartbeat's, a wake's), never
        // one a caller named in `env`.
        if let (Some(dir), Some(i)) = (delivered.dir.as_ref(), iso.as_mut()) {
            i.secrets_dir = Some(dir.clone());
        }
        spawn_isolation = iso;
        ptyd_meta.insert("workspace_uuid".into(), workspace_uuid.clone().into());
        if let Some(dir) = delivered.dir {
            ptyd_meta.insert("secrets_dir".into(), dir.to_string_lossy().into_owned().into());
        }
        if minted {
            log_debug!(
                "[hook-scoped] spawn.rs injected scoped K2_HOOK_TOKEN + K2_HOOK_SOCK for session={}",
                session_id
            );
        }
        // Identity env (K2_CELL / handle / primary / session). No PTY inject.
        let map_key = req
            .canonical_key
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                req.project_id
                    .clone()
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| req.agent_name.clone())
            });
        if let Some(id) = crate::cell_identity::apply_spawn_identity(
            &mut env,
            workspace_uuid.trim(),
            &map_key,
            req.command.as_deref(),
            &spawn_args,
            &session_id.to_string(),
            &map_key,
        ) {
            let brief = crate::cell_identity::identity_system_brief(&id);
            started.add_brief(req.command.as_deref(), &mut spawn_args, &brief);
            pane_brief = Some(brief);
        }
        heartbeat_lane =
            k2_core::workspace_session_handles::is_heartbeat_agent_name(&map_key, workspace_uuid.trim());
        workspace_uuid.trim().to_string()
    };

    // Workspace default model (K2-direct). After identity, before launch-param.
    if let Some(cmd) = req.command.as_deref() {
        if !cmd.trim().is_empty() {
            let resume =
                k2_core::workspace::model_splice::args_look_like_dead_resume(cmd, &spawn_args);
            k2_core::workspace::model_splice::splice_model_for_workspace_spawn(
                &req.cwd,
                cmd,
                &mut spawn_args,
                resume,
            );
        }
    }

    // Fire-once launch-param AFTER identity splice so the positional
    // user prompt stays last (Claude argv). Durable args stay identity-only.
    let identity = spawn_args;
    let prompt_text = req.launch_prompt.as_ref().map(|p| p.text.trim()).filter(|s| !s.is_empty());
    let (exec, attached) = match prompt_text {
        Some(prompt) => {
            match started.with_first_message(req.command.as_deref().unwrap_or(""), &identity, prompt) {
                Some(exec) => (exec, true),
                None => (identity.clone(), false),
            }
        }
        None => (identity.clone(), false),
    };
    // Windows: a batch file cmd.exe runs takes no line break in an
    // argument; the first message and the brief come off the line instead.
    let through_cmd = runs_through_cmd(exempt_program.as_deref().or(req.command.as_deref()), &env);
    let CmdFit { identity, exec, attached, typed_brief } = fit_for_cmd(through_cmd, identity, exec, attached);
    if let Some(b) = &typed_brief {
        log_debug!(
            "[daemon/spawn] {canonical_key}: runs through cmd.exe; the brief (sha256:{}) is typed once it is ready, not on its command line",
            k2_core::pane::launch::brief_hash(b)
        );
    }
    // The identity brief's text is never logged: its hash instead
    // (S8b), as for the launch prompt.
    let log_args = crate::cell_identity::redact_brief_in_args(
        &k2_core::workspace::provider_launch_prompt::redact_launch_prompt_args(
            &exec,
            req.launch_prompt.as_ref().map(|p| p.text.as_str()).unwrap_or(""),
        ),
    );
    log_debug!(
        "[daemon/spawn] v2 exec canonical_key={} command={:?} args={:?} launch_prompt_attached={}",
        canonical_key,
        req.command,
        log_args,
        attached,
    );
    // Plan 4b v6: the accept of Claude's bypass-permissions question by the
    // session's own workspace (`workspace_uuid`, as its passport says)
    // adds `--settings <const>` to the exec argv only; the durable
    // argv (recovery, adoption) stays without it. Added after the log line
    // above, so no log carries the pair (`apply_to_spawn` logs the flag's
    // name only).
    let mut exec = exec;
    let consent = k2_core::cli_folder_trust::bypass_consent::apply_to_spawn(
        Some(consent_uuid.as_str()),
        exempt_program.as_deref().or(req.command.as_deref()),
        &mut exec,
    );
    // The program the session runs (the folder-trust exempt shell's path,
    // else the request's command): the pane's word is about this one.
    let program = exempt_program.or_else(|| req.command.clone());

    // S4b: the line without the first prompt, for the choke point to plan an
    // agent pane on (the door holds the prompt itself, below).
    let first_prompt_line = prompt_text.map(|_| identity.clone());
    let cfg = DaemonPtyConfig {
        session_id,
        cols: req.cols,
        rows: req.rows,
        cwd: Some(PathBuf::from(&req.cwd)),
        program: program.clone(),
        args: exec,
        // A heartbeat's run keeps neither its wakeup nor its brief in its
        // tab row's args.
        durable_args: if heartbeat_lane {
            Some(crate::cell_identity::strip_identity_brief(req.command.as_deref(), &identity))
        } else if attached || consent {
            Some(identity)
        } else {
            None
        },
        env,
        drain_on_exit: true,
        label: label_seed,
        label_source: k2_core::terminal::LabelSource::Locked,
        // Daemon-internal spawns (heartbeat / canonical / wake) are never
        // sandboxed in P1 — the seam is present but always Passthrough here.
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        // P4-H6: daemon-internal spawns are never microVM-backed, so no
        // per-session uid is allocated for them.
        cell_uid: None,
        overlay: None,
        // k2-ptyd (PRD P76): canonical pinned chats, heartbeats, agents
        // routes and providers may be ptyd-hosted (on by default since
        // 0.46.5). Remote-session grant shells never are (security review
        // F1: their grant binding is memory-only), nor `api-*` host
        // sessions (N8).
        survive: k2_core::workspace_session_handles::may_survive_restart(&req.agent_name),
        ptyd_meta: None,
        isolation: spawn_isolation,
        // S8b: an agent launch's word for the choke point. `None` for the
        // remote-session shell (it comes through this function too), an
        // `/v1` host session, no command or no workspace: never rewritten.
        pane: k2_core::pane::launch::for_door_a(
            &req.agent_name,
            program.as_deref(),
            &pane_workspace,
            pane_brief,
            first_prompt_line,
        ),
    };
    let session_id = cfg.session_id;
    let mut cfg = cfg;
    // A custom model (even one that wraps a pane CLI) never goes into
    // the pane: its own brief, message and answer lines are typed. A custom
    // model is a preset with a model profile (`revision`), as the toggle's
    // `preset_providers` reads it; a person's plain preset of a pane CLI
    // (no profile) is that CLI's launch and may take the pane.
    if started.model.as_ref().is_some_and(|m| m.revision.is_some()) {
        cfg.pane = None;
    }

    // LLM login wallet: pins / recorded login for this session key.
    let llm_login = {
        let args_for_login = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        crate::llm_accounts_runtime::apply_spawn_login(
            cfg.program.as_deref(),
            &args_for_login,
            &mut cfg.env,
            &canonical_key,
            req.project_id.as_deref(),
            cfg.cwd.as_deref(),
        )
        .map_err(|e| format!("LLM token: {e}"))?
    };
    crate::agent_isolation::give(cfg.isolation.as_mut(), &owner_env, llm_login.as_ref().map(|g| g.login.env.as_slice()));
    // A fenced session reads its model's own folders, read-only,
    // when the Owner approved them.
    if let Some(iso) = cfg.isolation.as_mut().filter(|i| i.fence) {
        iso.profile_reads = crate::session_preset::owner_approved_reads(&started);
    }
    // 0.46.9 (hb_stale): what a heartbeat session starts on, so a later
    // fire can tell when the token a new start would pick has changed.
    let hb_started_on = if canonical_key.contains(":hb:") {
        crate::hb_stale::started_on_for_spawn(cfg.program.as_deref(), llm_login.as_ref().map(|g| &g.login))
    } else {
        None
    };
    if let Some(s) = &hb_started_on {
        ptyd_meta.insert("hb_started_on".into(), s.to_json());
    }
    ptyd_meta.insert(
        crate::session_origin::META_KEY.into(),
        crate::session_origin::SessionOrigin::Agent.as_str().into(),
    );
    started.write_meta(&mut ptyd_meta);
    {
        let args_for_id = cfg.durable_args.clone().unwrap_or_else(|| cfg.args.clone());
        cfg.ptyd_meta = Some(crate::ptyd_adopt::spawn_meta(
            ptyd_meta,
            &canonical_key,
            "spawn",
            req.project_id.as_deref(),
            cfg.program.as_deref(),
            &args_for_id,
            llm_login.as_ref().map(|g| g.ptyd_meta()),
        ));
    }
    // S8b: the launch's environment by source (the request's, before this
    // door's additions: a role file's unless a person set it; the vault's;
    // the LLM login wallet's), for the choke point. A secret among them
    // keeps typed keys.
    if let Some(p) = cfg.pane.take() {
        let env = crate::pane_link::door_launch_env(&crate::pane_link::DoorEnv {
            before: &req.env,
            after: &cfg.env,
            owner: &owner_env,
            from_role_file: !req.env_owner_set,
            vault_delivered: &pane_vault_env,
            wallet: llm_login.as_ref().map(|g| g.login.env.as_slice()).unwrap_or_default(),
            wallet_api_key: llm_login.as_ref().is_some_and(|g| g.login.kind.as_deref() == Some(k2_core::llm_accounts::kind::API_KEY)),
        });
        cfg.pane = Some(p.with_launch_env(env));
    }
    let (home_program, home_env) = (cfg.program.clone(), cfg.env.clone());
    let started_fenced = cfg.isolation.as_ref().is_some_and(|i| i.fence);
    // kessel-term: the engine is read once, here. Off (the default), the
    // call is the one it always was, with the same `cfg`.
    let session = match crate::terminal_engine::Engine::at_start() {
        crate::terminal_engine::Engine::Classic => DaemonPtySession::spawn(cfg),
        crate::terminal_engine::Engine::KesselTerm => crate::terminal_engine::spawn_on_kessel_term(cfg),
    }
    .map_err(|e| format!("v2 spawn failed: {e}"))?;
    // 0.46.18: every session this helper starts is K2's, for an agent
    // (pinned chat, heartbeat, wake, sidecar, hire, `k2 terminal spawn`,
    // remote-session shell), whatever its command (`bash`, `npx`, a
    // wrapper): never a person's own shell tab.
    crate::session_origin::record(session.session_id, crate::session_origin::SessionOrigin::Agent);
    // C-3.4: whether it started fenced.
    crate::session_fence::record(session.session_id, started_fenced);
    crate::session_preset::record_started(session.session_id, started);
    crate::session_model::note_spawn_home(&session.session_id, home_program.as_deref(), &home_env);
    if let Some(s) = hb_started_on {
        crate::hb_stale::note_started_on(&session.session_id, s);
    }
    if let Some(g) = llm_login {
        g.spawned(session.child_pid());
    }
    // Seed last-claimer dims at create (attach-size PR2) so a grid
    // pre-snap has the body fit before the first SetActive.
    {
        use std::sync::atomic::Ordering;
        session
            .active_cols
            .store(req.cols.max(1), Ordering::Relaxed);
        session
            .active_rows
            .store(req.rows.max(1), Ordering::Relaxed);
    }

    // COMPAT-58 — bind per-cell UDS after PTY open (bare-PTY → no chown).
    crate::session_token::activate_cell_uds_for(&session);

    crate::retire_guard::before_register(&canonical_key, &session);
    if attached {
        crate::prompt_gate::starts_with_message(&session.session_id);
    }
    v2_session_map::register(canonical_key.clone(), session.clone());
    // Retire S1: the workspace may have been retired while this spawn ran
    // (retire holds only the canonical key's lock; a heartbeat or sidecar
    // key has its own). Stop it now if so.
    crate::retire_guard::recheck_after_register(req.project_id.as_deref(), &req.cwd, &canonical_key, &session)?;

    // Wire the child-exit observer so the v2_session_map slot
    // releases when the child PID dies — keeps the idempotency
    // check above accurate without a separate liveness probe.
    // No ephemeral workspace here (this is the canonical pinned-chat spawn, not
    // a `/v1/sandboxes` API session) → `None` for the teardown dir AND `None`
    // for the P4-H4 quota principal (no concurrent-cell slot was acquired).
    // Child-exit also revokes the scoped token + removes the UDS (flag-gated
    // inside the observer).
    crate::v2_spawn::spawn_child_exit_observer(
        canonical_key.clone(),
        session.clone(),
        None,
        None,
        None,
        // P4-H6: daemon-internal spawns are never microVM-backed → no per-session
        // uid was allocated → nothing to free.
        None,
        // Plan 4b v6: the workspace whose accept put the pair on, if one did.
        consent.then_some(consent_uuid.clone()),
    );
    crate::start_record::note(&crate::start_record::Started {
        workspace_id: &workspace_uuid,
        project_path: project_path_for_id(&workspace_uuid).as_deref(),
        key: &canonical_key,
        session_id: &session_id,
        source: start_source(&req),
        program: home_program.as_deref(),
        env: &set_names,
        left_out: &left_out,
        held_back: opts.held_back,
        cwd_left_out: opts.cwd_left_out,
        asks_trust: trust_home.is_none() && req.env.contains_key("HOME"),
    });

    // S4b: an agent pane's first prompt is held at the door,
    // right after the spawn and before the pending signals (the same order
    // as typed keys: the prompt is command n, the signals n+1). A spawn
    // that failed returned above, so a failure is told once.
    let first_prompt = match (prompt_text, req.launch_prompt.as_ref()) {
        (Some(text), Some(p)) => match crate::pane_deliveries::route(&session_id.to_string()) {
            crate::pane_deliveries::Route::Typed if attached => FirstPrompt::OnLine,
            crate::pane_deliveries::Route::Typed => FirstPrompt::NotAttached,
            _ => {
                let tag = p.tag.clone().unwrap_or_else(|| {
                    crate::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake)
                });
                match crate::pane_deliveries::hold_first_prompt(&session_id.to_string(), &tag, text, p.untrusted, &req.cwd) {
                    Ok(held) => FirstPrompt::Held(held),
                    Err(failed) => FirstPrompt::Failed(failed),
                }
            }
        },
        _ => FirstPrompt::None,
    };

    // The brief that came off a cmd.exe line is typed in once the
    // program is ready, as a message (an agent pane holds its own brief).
    // Its first message, when it came off too, is the caller's to type
    // (not attached); it waits for the brief.
    type_off_line(session_id, OffLine { brief: typed_brief, first: None }, home_program.as_deref());

    // Drain any pending-live signals queued for this canonical key
    // so they become input to the fresh session. Awareness bus
    // enqueues under the prefixed key (post-0.36.15); this drain
    // matches that. Without this, signals enqueued by
    // `DaemonWakeProvider::wake` while the agent was offline get
    // silently dropped on v2 boot.
    let pending_drained = type_queued_signals(&crate::session_lookup::LiveSession(session.clone()), &canonical_key);

    log_debug!(
        "[daemon/spawn] v2 session={} canonical_key={} pending_drained={}",
        session_id,
        canonical_key,
        pending_drained,
    );

    Ok(SpawnWorkspaceSessionOutcome {
        session_id,
        agent_name: req.agent_name,
        pending_drained,
        reused: false,
        first_prompt,
    })
}

/// The HOME the folder-trust grant is written for, when it isn't the
/// daemon's: the start's own, and for a fenced agent only one a person set.
/// The env the folder-trust gate judges for `req` (never the child's): a
/// start from a preset (its env is the Owner's or an Admin's setting) is
/// always judged gated, whatever its command (P1-4).
fn judged_env(req: &SpawnWorkspaceSessionRequest) -> HashMap<String, String> {
    let mut env = req.env.clone();
    if req.env_owner_set {
        crate::folder_trust::judge_as_preset(&mut env);
    }
    env
}

fn trust_home(req: &SpawnWorkspaceSessionRequest) -> Option<String> {
    let home = req.env.get("HOME")?;
    let fenced = req.project_id.as_deref().is_some_and(crate::agent_isolation::is_fenced);
    (req.env_owner_set || !fenced).then(|| home.clone())
}

/// Where a request's command came from ([`crate::start_record`]): a preset's
/// environment is a person's; a role file's isn't; a terminal or a saved tab
/// brings none.
fn start_source(req: &SpawnWorkspaceSessionRequest) -> &'static str {
    use crate::start_record::{PRESET, REQUEST, ROLE_FILE, SAVED_TAB};
    if req.env_owner_set {
        return PRESET;
    }
    match req.canonical_key.as_deref() {
        None => ROLE_FILE,
        Some(k) if k2_core::workspace_session_handles::is_tab_agent_name(k) || k2_core::workspace_session_handles::is_api_agent_name(k) => SAVED_TAB,
        Some(_) => REQUEST,
    }
}

/// Type in what was queued for `key` while it had no session, held like any
/// message: a CLI that just started may ask something. Returns how many.
pub(crate) fn type_queued_signals(live: &crate::session_lookup::LiveSession, key: &str) -> usize {
    let pending = pending_live::drain_for_agent(key);
    // S4a: a pane session gets them as one `deliver`, never keys.
    let joined = pending.iter().map(signal_format::inject_bytes).collect::<Vec<_>>().join("\n");
    if !crate::pane_deliveries::deliver_bypassing(&live.session_id().to_string(), &joined) {
        for signal in &pending {
            if let Err(e) = crate::workspace_msg::type_signal(live, &signal_format::inject_bytes(signal)) {
                log_debug!("[daemon/spawn] a queued signal for {key} wasn't typed in: {e}");
            }
        }
    }
    pending.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_program_matches_basename_and_rejects_shell() {
        assert!(live_program_matches(Some("claude"), Some("claude")));
        assert!(live_program_matches(
            Some("/opt/homebrew/bin/claude"),
            Some("claude")
        ));
        assert!(live_program_matches(
            Some("claude"),
            Some("/usr/local/bin/claude")
        ));
        assert!(!live_program_matches(None, Some("claude")));
        assert!(!live_program_matches(Some("$SHELL"), Some("claude")));
        assert!(!live_program_matches(Some("/bin/zsh"), Some("claude")));
        assert!(!live_program_matches(Some("zsh"), Some("claude")));
        assert!(!live_program_matches(Some("bash"), Some("claude")));
        assert!(!live_program_matches(Some("sh"), Some("claude")));
        assert!(!live_program_matches(Some("cmd.exe"), Some("claude")));
        assert!(!live_program_matches(Some("pwsh"), Some("claude")));
        assert!(!live_program_matches(Some("grok"), Some("claude")));
        // Empty-command tab / remote shell: no expected harness → reuse any.
        assert!(live_program_matches(None, None));
        assert!(live_program_matches(Some("/bin/zsh"), None));
    }

    fn v(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// A batch file cmd.exe runs takes no line break in an argument.
    /// The brief and the first message come off its line (the brief typed
    /// as a message, the first message typed once ready), never refused.
    #[test]
    fn a_cmd_exe_start_moves_a_multiline_brief_and_first_message_off_its_line() {
        let marker = crate::cell_identity::IDENTITY_BRIEF_MARKER;
        let brief = format!("{marker}\nworkspace: sales\naddress:   sales");
        let identity = v(&["--yolo", "--append-system-prompt", &brief]);
        let exec = [identity.clone(), v(&["--", "line one\nline two"])].concat();

        // Through cmd.exe: both off the line.
        let fit = fit_for_cmd(true, identity.clone(), exec.clone(), true);
        assert_eq!(fit.identity, v(&["--yolo"]));
        assert_eq!(fit.exec, v(&["--yolo"]));
        assert!(!fit.attached, "the first message is typed once ready");
        assert_eq!(fit.typed_brief.as_deref(), Some(brief.as_str()));
        assert!(fit.exec.iter().all(|a| k2_core::terminal::win_cmd::bat_arg(a).is_some()), "cmd.exe takes every argument");

        // With the brief off the line, a one-line first message comes off
        // too: on the line it would run before the brief, typed first.
        let one_line = [identity.clone(), v(&["--", "hello"])].concat();
        let fit = fit_for_cmd(true, identity.clone(), one_line, true);
        assert_eq!(fit.exec, v(&["--yolo"]));
        assert!(!fit.attached, "the first message is typed after the brief");
        assert_eq!(fit.identity, v(&["--yolo"]));
        assert_eq!(fit.typed_brief.as_deref(), Some(brief.as_str()));

        // A person's own value the brief was joined to stays, with its flag.
        let joined = v(&["--rules", &format!("mine\n\n{brief}"), "--always-approve"]);
        let fit = fit_for_cmd(true, joined.clone(), joined, false);
        assert_eq!(fit.identity, v(&["--rules", "mine", "--always-approve"]));
        assert_eq!(fit.exec, fit.identity);
        assert_eq!(fit.typed_brief.as_deref(), Some(brief.as_str()));

        // A custom model's own flag, its brief with how to answer.
        let custom_brief = format!("{brief}\n\nPeople and agents write to you in Threads.");
        let custom = v(&["--system", &custom_brief, "--mode", "chat"]);
        let fit = fit_for_cmd(true, custom.clone(), [custom.clone(), v(&["--prompt", "do\nthis"])].concat(), true);
        assert_eq!(fit.identity, v(&["--mode", "chat"]));
        assert_eq!(fit.exec, v(&["--mode", "chat"]));
        assert!(!fit.attached);
        assert_eq!(fit.typed_brief.as_deref(), Some(custom_brief.as_str()));

        // No brief, only a multi-line first message: it alone comes off.
        let plain = v(&["--yolo"]);
        let fit = fit_for_cmd(true, plain.clone(), v(&["--yolo", "a\nb"]), true);
        assert_eq!((fit.exec, fit.attached, fit.typed_brief), (plain.clone(), false, None));

        // Nothing cmd.exe can't carry: as given.
        let fit = fit_for_cmd(true, plain.clone(), v(&["--yolo", "hi"]), true);
        assert_eq!(fit, CmdFit { identity: plain.clone(), exec: v(&["--yolo", "hi"]), attached: true, typed_brief: None });
    }

    /// Not through cmd.exe (an `.exe`, an npm shim K2 runs with node, any
    /// other OS): the line is as given, line breaks and all.
    #[test]
    fn a_start_not_through_cmd_exe_keeps_its_line() {
        let brief = format!("{}\nworkspace: sales", crate::cell_identity::IDENTITY_BRIEF_MARKER);
        let identity = v(&["--append-system-prompt", &brief]);
        let exec = [identity.clone(), v(&["--", "a\nb"])].concat();
        let fit = fit_for_cmd(false, identity.clone(), exec.clone(), true);
        assert_eq!(fit, CmdFit { identity, exec, attached: true, typed_brief: None });
    }
}
