//! Daemon-side Active reaper (task #672, PRD
//! `.k2/prds/daemon-canonical-active.md` §4.3).
//!
//! A single long-lived tokio task that OWNS the grace-reap of dormant
//! workspace chat PTYs. It replaces the per-client renderer sweeps
//! (`sweepAgedOutWorkspaceChats*` / `scheduleWorkspaceChatReap`), which
//! the renderer agent deletes. Because the decision is driven off the
//! canonical, daemon-owned Active set (one source of truth per daemon),
//! two connected clients can no longer disagree about what's Active and
//! reap a session another client is using — the GH#22 root cause.
//!
//! ## Gates (need-clock — load-bearing design decision)
//! A chat PTY is reap-eligible iff:
//!   1. `!in_active_set(projectId)` — aged out of the interaction
//!      window AND not `manually_active` (pin), **or** an explicit
//!      `dismiss` force-armed the grace, and
//!   2. the mapped PTY is a reap candidate (canonical
//!      `agent_name == project_id` or `{project_id}:hb:*`). Extra
//!      `tab-*`, `api-*`, and `from_api` sessions are never closed.
//!
//! The need clock (`projects.last_interaction_at`) wins even if the
//! agent is Working. A live PTY does **not** spare age-out — only pin
//! or a fresh need (activate / deliver_live / heartbeat fire /
//! ensure-canonical) keeps the window open. Heartbeat *enablement* is
//! not a spare bit; a heartbeat **fire** is a need (it bumps the
//! clock via [`note_workspace_need`]). Forced dismiss still fires
//! against a live PTY.
//!
//! ## Grace
//! When a workspace first becomes reap-eligible — either the window-tick
//! finds it aged, or an explicit `dismiss` arms it NOW — a 15s timer
//! ([`DISMISS_REAP_GRACE_MS`]) is armed, keyed by projectId. If the
//! workspace re-enters the Active set within the grace, the timer is
//! cancelled. Re-arm replaces.
//!
//! ## On fire
//! Re-check the Active gates at fire time. If still eligible: persist the
//! chat's `sessionId` so `--resume` has a target (the daemon already
//! knows the PTY's session id), then **force-close** the v2 session by
//! calling [`crate::v2_session_map::unregister`] directly — the lowest
//! daemon close chokepoint. This intentionally bypasses any route-level
//! `v2/close` close-guard (the reaper is Active-authoritative); the
//! guard, which lives in `v2_spawn::handle_v2_close`, stays in force for
//! non-reaper HTTP callers. Emit `ActiveChanged` after the close.
//!
//! ## Boot reconciliation
//! On daemon start, one pass arms timers for already-aged survivors —
//! absorbing the #663 boot-survivor gap daemon-side.
//!
//! ## Cadence
//! A low-frequency tick ([`TICK_INTERVAL_SECS`], default 30s) recomputes
//! eligibility; explicit `dismiss` deltas poke the task awake
//! immediately via a [`Notify`]. NO tight loop — this cannot reproduce
//! the #603 `set_active` storm (which was grid-pane focus in
//! `sessions_grid_ws.rs`, a different "active", left untouched).

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use k2_core::log_debug;

use crate::session_events::{self, SessionEvent};
use crate::v2_session_map;

/// Grace period between a workspace becoming reap-eligible and the
/// reaper force-closing its chat PTY. Moved daemon-side from the
/// renderer's `DISMISS_REAP_GRACE_MS = 15_000` (`tabs.ts`).
pub const DISMISS_REAP_GRACE_MS: u64 = 15_000;

/// Reaper recompute cadence. Low-frequency on purpose (no tight loop).
/// Overridable via `K5_ACTIVE_REAPER_TICK_SECS` (or the older
/// `K2SO_ACTIVE_REAPER_TICK_SECS`) for tests/tuning.
const TICK_INTERVAL_SECS: u64 = 30;

/// Cross-task signal channel: routes (`dismiss`) push project ids onto a
/// shared "arm grace NOW" set and wake the reaper. Holds a `Notify` so a
/// `dismiss` doesn't wait for the next tick to start the grace clock.
struct ReaperSignal {
    /// Project ids explicitly dismissed — force reap-eligible NOW (still
    /// gated by `!heartbeat`), independent of the interaction window.
    /// Drained by the reaper on each pass; an entry persists in the
    /// armed-timer map until it fires or the workspace re-activates.
    pending_dismiss: Mutex<HashSet<String>>,
    /// Project ids under an armed dismiss-grace. A wake/re-activation
    /// clears this eagerly via [`clear_dismiss_suppression`] so a
    /// visit-after-dismiss un-suppresses without waiting for the next
    /// reaper tick.
    dismiss_suppressed: Mutex<HashSet<String>>,
    /// Dismissed pane sessions whose task is still running (S5b), by
    /// session id, with their workspace: the workspace stays out of
    /// the Active broadcast while any of its sessions is dismissing, and no
    /// pass fires that session again until its task has closed it (one
    /// entry per session, so two dismissed sessions of one
    /// workspace never end each other's entry).
    dismissing: Mutex<HashMap<String, String>>,
    notify: Notify,
}

static SIGNAL: OnceLock<ReaperSignal> = OnceLock::new();

fn signal() -> &'static ReaperSignal {
    SIGNAL.get_or_init(|| ReaperSignal {
        pending_dismiss: Mutex::new(HashSet::new()),
        dismiss_suppressed: Mutex::new(HashSet::new()),
        dismissing: Mutex::new(HashMap::new()),
        notify: Notify::new(),
    })
}

/// Arm the grace-reap for `project_id` IMMEDIATELY (called from
/// `POST /cli/projects/dismiss`). The workspace is treated as
/// reap-eligible right away — the reaper won't wait for the interaction
/// window to expire — but the 15s grace + the fire-time Active re-check
/// still apply, and re-activating within the grace cancels it. Wakes
/// the reaper task so the grace clock starts now. Heartbeat enablement
/// does not spare; a later heartbeat *fire* is a need and cancels via
/// [`note_workspace_need`].
pub fn arm_dismiss_grace(project_id: &str) {
    let sig = signal();
    sig.pending_dismiss
        .lock()
        .unwrap()
        .insert(project_id.to_string());
    sig.dismiss_suppressed
        .lock()
        .unwrap()
        .insert(project_id.to_string());
    sig.notify.notify_one();
}

/// Record a workspace need: bump `last_interaction_at`, lift any
/// pending dismiss, and broadcast the window/pin Active set.
/// Activate, successful `deliver_live`, heartbeat fire, and
/// need-driven `ensure_canonical_session` all funnel here so visit
/// after dismiss un-suppresses immediately (no reaper-tick wait).
pub fn note_workspace_need(project_id: &str) {
    if project_id.is_empty() {
        return;
    }
    let _ = k2_core::projects_ops::projects_touch_interaction(project_id);
    clear_dismiss_suppression(project_id);
    recompute_and_broadcast_active();
}

/// Eagerly lift a dismiss: a wake/re-activation of the workspace means
/// the user (or a peer's message) wants it back — un-queue a pending
/// dismiss so the workspace re-enters the window/pin broadcast
/// immediately (the reaper's own pass also cancels the armed forced
/// timer via the interaction-advanced check).
pub fn clear_dismiss_suppression(project_id: &str) {
    let sig = signal();
    sig.pending_dismiss.lock().unwrap().remove(project_id);
    sig.dismiss_suppressed.lock().unwrap().remove(project_id);
}

/// Test/diagnostic hook: is `project_id` currently in the pending-dismiss
/// force-eligible set?
#[cfg(test)]
pub fn is_dismiss_armed(project_id: &str) -> bool {
    signal()
        .pending_dismiss
        .lock()
        .unwrap()
        .contains(project_id)
}

/// The names each setting is read under, newest first.
const TICK_SECS_NAMES: &[&str] = k2_core::env_names::ACTIVE_REAPER_TICK_SECS;
const GRACE_MS_NAMES: &[&str] = k2_core::env_names::ACTIVE_REAPER_GRACE_MS;

fn tick_interval() -> Duration {
    let secs = k2_core::env_names::first_set(TICK_SECS_NAMES)
        .and_then(|(_, v)| v.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(TICK_INTERVAL_SECS);
    Duration::from_secs(secs)
}

fn grace() -> Duration {
    let ms = k2_core::env_names::first_set(GRACE_MS_NAMES)
        .and_then(|(_, v)| v.parse::<u64>().ok())
        .unwrap_or(DISMISS_REAP_GRACE_MS);
    Duration::from_millis(ms)
}

/// Recompute the canonical Active set and broadcast an `ActiveChanged`
/// (full set). Called by the routes after every membership-changing
/// write and by the reaper after a close. Best-effort: a serialize /
/// no-subscriber error is a no-op (`let _ =`).
pub fn recompute_and_broadcast_active() {
    let window = k2_core::app_settings::load().active_window_hours;
    let now_ms = unix_now_ms();
    match k2_core::projects_ops::compute_active_project_ids(now_ms, window) {
        Ok(ids) => {
            // Membership rule: window/pin ONLY — must match
            // `GET /cli/projects/active`. Live PTYs are not Active
            // membership; the need clock (`last_interaction_at`) and
            // `manually_active` are. Dismiss already clears both, so
            // a dismissed id is absent here without a live-union
            // filter; we still drop `dismiss_suppressed` so a race
            // with a concurrent touch cannot flash the tile back.
            let mut set: HashSet<String> = ids.into_iter().collect();
            {
                let suppressed = signal().dismiss_suppressed.lock().unwrap();
                set.retain(|pid| !suppressed.contains(pid));
            }
            let _ = session_events::emit(SessionEvent::ActiveChanged {
                active_project_ids: set.into_iter().collect(),
                active_window_hours: window,
            });
        }
        Err(e) => {
            log_debug!("[active-reaper] recompute_and_broadcast failed: {e}");
        }
    }
}

/// Did the workspace's `last_interaction_at` advance since the timer
/// armed? A `Some(newer) > Some(armed)` or `Some(_) > None` transition
/// means a fresh activate/touch happened — re-activation within the
/// grace, which cancels a forced (dismiss) timer.
fn interaction_advanced(armed_secs: Option<i64>, current_secs: Option<i64>) -> bool {
    match (armed_secs, current_secs) {
        (None, Some(_)) => true,
        (Some(a), Some(c)) => c > a,
        _ => false,
    }
}

fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// State for an armed grace timer, keyed by the live chat's session-map key
/// (`agent_name`) in the reaper's in-memory map (a workspace's
/// canonical chat and its heartbeat lanes each have their own timer, so a
/// working canonical pane never cancels an idle lane's). Re-arm replaces.
#[derive(Debug, Clone)]
struct ArmState {
    /// The chat's workspace (the dismiss suppression is per workspace).
    project_id: String,
    /// Instant the grace expires → fire after this.
    deadline: Instant,
    /// `true` when armed by an explicit `dismiss` (force-eligible even
    /// if still within the interaction window). A forced timer ignores
    /// the window-Active gate; only "no re-activation since arm"
    /// keeps it alive.
    forced: bool,
    /// `last_interaction_at` (unix secs) observed when the timer armed.
    /// A later interaction (value advances) signals re-activation → the
    /// forced timer cancels. `None` when the workspace had never been
    /// interacted with at arm time.
    armed_interaction_secs: Option<i64>,
}

/// A live v2 chat PTY resolved to its owning workspace. Built per pass
/// from `v2_session_map::snapshot()` joined with the `projects` table.
#[derive(Debug, Clone)]
struct LiveChat {
    /// `v2_session_map` key (the close target for `unregister`).
    agent_name: String,
    /// Owning project's primary-key id (Active-set membership token).
    project_id: String,
    /// The PTY's daemon-side session UUID — persisted for `--resume`.
    session_id: String,
    /// Owning project's `last_interaction_at` (unix secs) at snapshot
    /// time — used to detect re-activation that cancels a forced
    /// (dismiss) timer.
    last_interaction_secs: Option<i64>,
    /// An agent pane session that is WORKING (§6.3a, §9): its PTY child
    /// alive, a turn in flight, and its newest event within the silence
    /// window. The need clock never reaps it; a dismiss or the child
    /// exiting still ends it. An idle pane session, a stalled one with no
    /// turn and one silent past the window are reaped as any other session
    /// is. Always false for a session that is not a pane session. Read from
    /// memory only (`pane_link::death::spared_from_need_clock_at`), with
    /// the store's lock dropped.
    pane_spared: bool,
    /// A pane session the reload of the panes' PTY children has not
    /// answered for yet (`pane_link::death::awaiting_reload`): the pass
    /// skips it, neither arming nor firing, and looks again on the next
    /// tick. Always false once the reload has finished.
    awaiting_reload: bool,
}

/// Spawn the Active reaper as a background tokio task. Returns the
/// JoinHandle (not currently aborted on shutdown; the task exits when
/// the runtime drops). Mirrors `watchdog::spawn`'s shape.
pub fn spawn() -> JoinHandle<()> {
    tokio::spawn(async move { run().await })
}

async fn run() {
    let tick = tick_interval();
    let grace_dur = grace();
    log_debug!(
        "[active-reaper] started — tick={}s grace={}ms",
        tick.as_secs(),
        grace_dur.as_millis(),
    );

    // Armed grace timers, one per live chat (its session-map key); re-arm
    // replaces. Boot reconciliation seeds it (first pass below).
    let mut armed: HashMap<String, ArmState> = HashMap::new();

    // The agent pane's sessions that outlived the restart are reloaded
    // after `ready` (`pane_link::after_ready`): the first pass waits for
    // that, so a working pane session is never judged before it is known.
    // Past the boot grace with the reload still unfinished, each pass skips
    // the pane sessions it has not answered for and reaps the rest.
    if !crate::pane_link::death::wait_for_reload(crate::pane_link::death::BOOT_GRACE).await {
        log_debug!("[active-reaper] the pane sessions' reload did not finish within the boot grace; until it does, each pass skips the pane sessions it has not answered for");
    }

    loop {
        // One reconciliation pass: refresh eligibility, arm/cancel
        // timers, and fire any whose grace has elapsed.
        // A dismissed pane session's task runs on by itself.
        drop(reconcile_pass(&mut armed, grace_dur, None, None).await);

        // Sleep until the next tick OR until a `dismiss` pokes us awake
        // (so the grace clock starts immediately on an explicit
        // dismiss instead of waiting up to `tick` seconds).
        tokio::select! {
            _ = tokio::time::sleep(tick) => {}
            _ = signal().notify.notified() => {
                log_debug!("[active-reaper] woken by dismiss signal");
            }
        }
    }
}

/// Single pass. Pure-ish orchestration; all DB reads happen up front so
/// the Active set + heartbeat flags are a consistent snapshot for both
/// arming and firing within this pass.
/// `spare_now`: the monotonic clock a pane session's silence is measured
/// against (`None`: now). Tests give a later instant instead of building a
/// receipt in the past, so no test needs the machine to have been awake
/// for the silence it measures. Returns the dismissed pane sessions' own
/// tasks (each interrupts a working turn before it ends the session; S5b):
/// the daemon's loop lets them run, the test driver waits for them.
async fn reconcile_pass(
    armed: &mut HashMap<String, ArmState>,
    grace_dur: Duration,
    spare_now: Option<Instant>,
    before_fire: Option<&(dyn Fn() + Send + Sync)>,
) -> Vec<JoinHandle<()>> {
    let window = k2_core::app_settings::load().active_window_hours;
    let now_ms = unix_now_ms();

    // Snapshot: canonical Active set (window/pin) + reap-candidate
    // live chats. Done on a blocking thread — DB lock + map lock.
    let snapshot = tokio::task::spawn_blocking(move || collect_snapshot(now_ms, window, spare_now.unwrap_or_else(Instant::now)))
        .await
        .unwrap_or_else(|e| {
            log_debug!("[active-reaper] snapshot join error: {e}");
            Snapshot::default()
        });

    // Drain explicit dismissals → force-eligible regardless of window.
    // Once drained, a dismissed workspace stays armed across subsequent
    // passes via the `armed` map (until it fires or re-activates), so we
    // only need to consume `pending_dismiss` once.
    let dismissed: HashSet<String> = {
        let mut set = signal().pending_dismiss.lock().unwrap();
        std::mem::take(&mut *set)
    };

    let now = Instant::now();
    // (chat, forced) — `forced` = armed by an explicit dismiss, so the
    // fire-time re-check skips the window-Active gate (only
    // re-activation / pin-via-window keeps a non-forced timer alive).
    let mut to_fire: Vec<(LiveChat, bool)> = Vec::new();
    let mut awaiting_reload = 0usize;

    for chat in &snapshot.live_chats {
        let pid = &chat.project_id;
        let key = &chat.agent_name;
        if signal().dismissing.lock().unwrap().contains_key(&chat.session_id) {
            // Its dismiss is still interrupting the turn.
            continue;
        }
        let active = snapshot.active_ids.contains(pid);
        let dismissed_this_pass = dismissed.contains(pid);

        // (0) A pane session the reload has not answered for yet is never
        //     judged: no arm, no fire. A dismiss drained this pass waits
        //     for the next one.
        if chat.awaiting_reload {
            awaiting_reload += 1;
            if dismissed_this_pass {
                signal().pending_dismiss.lock().unwrap().insert(pid.clone());
            }
            continue;
        }
        let existing = armed.get(key).cloned();
        // Was this workspace already armed by a PRIOR dismiss? Such a
        // forced timer keeps counting down even while the workspace is
        // still within its interaction window.
        let forced_already = existing.as_ref().map(|s| s.forced).unwrap_or(false);

        // (1) Re-activation cancels a forced (dismiss) timer: if the
        //     workspace's interaction advanced past the value captured
        //     when the timer armed (a fresh activate/touch / need), the
        //     user (or a peer/heartbeat) wants it back — cancel.
        if let Some(state) = existing.as_ref() {
            if state.forced && !dismissed_this_pass {
                let reactivated = interaction_advanced(
                    state.armed_interaction_secs,
                    chat.last_interaction_secs,
                );
                if reactivated {
                    log_debug!(
                        "[active-reaper] cancel forced grace for project={pid} agent={key} (re-activated within grace)"
                    );
                    armed.remove(key);
                    continue;
                }
            }
        }

        // (2) Active (within-window or pinned) AND not under a forced
        //     timer AND not dismissed this pass ⇒ not eligible. Pin
        //     (`manually_active`) still spares age-out. A live PTY
        //     alone does not — except an agent pane session that is
        //     working: child alive, a turn in flight, an event within the
        //     silence window (a dismiss or the child exiting still ends
        //     it; never true for any other session).
        if (active || chat.pane_spared) && !forced_already && !dismissed_this_pass {
            if existing.is_some() {
                log_debug!("[active-reaper] cancel grace for project={pid} agent={key} (re-entered Active set)");
            }
            armed.remove(key);
            continue;
        }

        // Eligible: aged out of the window (need clock) without a pin,
        // or explicitly dismissed (forced). Heartbeat enablement is
        // not a spare — a fire is a need that bumps the clock.
        match armed.get(key) {
            Some(state) if now >= state.deadline => {
                // Grace elapsed → fire (after a fresh re-check below).
                let forced = state.forced;
                to_fire.push((chat.clone(), forced));
            }
            Some(_) => { /* still within grace — wait */ }
            None => {
                // First time eligible → arm the grace timer.
                armed.insert(
                    key.clone(),
                    ArmState {
                        project_id: pid.clone(),
                        deadline: now + grace_dur,
                        forced: dismissed_this_pass,
                        armed_interaction_secs: chat.last_interaction_secs,
                    },
                );
                log_debug!(
                    "[active-reaper] armed grace for project={pid} (agent={} forced={dismissed_this_pass})",
                    chat.agent_name,
                );
            }
        }
    }

    if awaiting_reload > 0 {
        log_debug!(
            "[active-reaper] the pane sessions' reload has not finished: {awaiting_reload} pane session(s) skipped this pass; looking again next tick"
        );
    }

    // Prune armed entries whose chat PTY no longer exists (closed by
    // another path) so the map doesn't leak.
    let live_keys: HashSet<&String> =
        snapshot.live_chats.iter().map(|c| &c.agent_name).collect();
    armed.retain(|key, _| live_keys.contains(key));

    // Reconcile the broadcast's dismiss-suppression set with the armed
    // FORCED timers: a cancelled/pruned dismiss un-suppresses (the
    // workspace may re-enter via the live-session union), while armed
    // ones stay hidden until the reap fires. Entries that fire below
    // stay suppressed one extra pass — harmless, their session is gone.
    {
        let forced: HashSet<String> = armed
            .values()
            .filter(|s| s.forced)
            .map(|s| s.project_id.clone())
            .collect();
        let pending = signal().pending_dismiss.lock().unwrap().clone();
        let mut suppressed = signal().dismiss_suppressed.lock().unwrap();
        let dismissing: HashSet<String> = signal().dismissing.lock().unwrap().values().cloned().collect();
        suppressed.retain(|pid| forced.contains(pid) || pending.contains(pid) || dismissing.contains(pid));
    }

    let mut dismissals = Vec::new();
    if to_fire.is_empty() {
        return dismissals;
    }

    // Fire: re-check Active gates at fire time (defensive against a
    // race where the workspace re-activated between arm and fire), then
    // force-close + persist sessionId for --resume.
    let mut closed_any = false;
    for (chat, forced) in to_fire {
        if let Some(f) = before_fire {
            f();
        }
        // Fire-time re-check against a fresh snapshot: the window/pin, and
        // a pane session that started working since the pass's snapshot.
        let pid = chat.project_id.clone();
        let sid = chat.session_id.clone();
        let spare_at = spare_now.unwrap_or_else(Instant::now);
        let recheck = tokio::task::spawn_blocking(move || {
            let window = k2_core::app_settings::load().active_window_hours;
            let now = unix_now_ms();
            let rows = k2_core::projects_ops::active_project_rows().unwrap_or_default();
            let active = k2_core::active::is_in_active_set(now, &rows, window, &pid);
            let silence = k2_core::app_settings::load().pane_silence_window();
            let working = crate::pane_link::death::spared_from_need_clock_at(
                &sid,
                &k2_core::proc_ancestry::LiveProcessTable,
                now,
                spare_at,
                crate::pane_link::death::boot_at(),
                silence,
            );
            (active, working)
        })
        .await
        .unwrap_or((true, true)); // fail closed: skip the reap on join error

        let (active, working) = recheck;
        // Non-forced: spare only if window-Active or pinned again, or a
        // working pane session. Live PTY and heartbeat enablement do not
        // spare. Forced (dismiss) ignores window: user asked to remove it;
        // arming already cancelled on re-activation.
        let spare = !forced && (active || working);
        if spare {
            log_debug!(
                "[active-reaper] skip fire for project={} agent={} (re-check: active={active} working={working} forced={forced})",
                chat.project_id,
                chat.agent_name,
            );
            armed.remove(&chat.agent_name);
            continue;
        }

        // Persist sessionId so a later --resume reattaches the same
        // conversation. Best-effort; failure doesn't block the close.
        persist_session_id_for_resume(&chat.project_id, &chat.session_id);

        // A dismissed agent pane session ends on purpose first, so its pane
        // is told (403 `ended`) and ends its agent. Only for a pane session.
        // A working turn is interrupted first and given its cancel grace to
        // end `interrupted` (PRD §6.3a, S5b): on the session's own task, so
        // this pass never waits on it; the task closes the PTY after.
        if forced && crate::pane_link::is_pane_session(&chat.session_id) {
            armed.remove(&chat.agent_name);
            signal().dismissing.lock().unwrap().insert(chat.session_id.clone(), chat.project_id.clone());
            dismissals.push(tokio::spawn(dismiss_pane(chat)));
            continue;
        }

        log_debug!(
            "[active-reaper] firing close for project={} agent={} session={}",
            chat.project_id,
            chat.agent_name,
            chat.session_id,
        );
        // Force-close via the lowest chokepoint — bypasses any
        // route-level v2/close close-guard (reaper is Active-authoritative).
        // Only the session this pass judged: a replacement
        // registered under the same key since the snapshot stays.
        let agent = chat.agent_name.clone();
        let sid = chat.session_id.clone();
        let removed = tokio::task::spawn_blocking(move || {
            v2_session_map::unregister_if_session(&agent, &sid).is_some()
        })
        .await
        .unwrap_or(false);
        armed.remove(&chat.agent_name);
        if removed {
            closed_any = true;
        }
    }

    if closed_any {
        // Membership changed (a chat went away / workspace fully
        // dormant) — re-broadcast the canonical set.
        recompute_and_broadcast_active();
    }
    dismissals
}

/// A dismissed pane session's own task (S5b): interrupt a working turn and
/// wait for it to end (`pane_link::dismiss`), end the session `dismissed`,
/// then close its PTY, as the pass closes any other.
async fn dismiss_pane(chat: LiveChat) {
    let sid = chat.session_id.clone();
    // `end_session` logs its own failure (session id and reason); a
    // blocking thread that never ran is logged here.
    let ended = tokio::task::spawn_blocking(move || crate::pane_link::dismiss::end_dismissed(&sid)).await;
    if let Err(e) = ended {
        log_debug!(
            "[active-reaper] session={}: could not end the dismissed pane session ({}): {e}; its pane was not told it ended",
            chat.session_id,
            k2_core::pane::sessions::reason::DISMISSED,
        );
    }
    log_debug!(
        "[active-reaper] firing close for project={} agent={} session={} (dismissed)",
        chat.project_id,
        chat.agent_name,
        chat.session_id,
    );
    // The end can take up to the cancel grace; a session opened
    // under the same key meanwhile is not this one, and stays.
    let agent = chat.agent_name.clone();
    let sid = chat.session_id.clone();
    let removed = tokio::task::spawn_blocking(move || v2_session_map::unregister_if_session(&agent, &sid).is_some()).await.unwrap_or(false);
    signal().dismissing.lock().unwrap().remove(&chat.session_id);
    if removed {
        recompute_and_broadcast_active();
    }
}

/// Tests: is `project_id`'s dismissed pane session's task still running?
#[doc(hidden)]
pub fn is_dismissing(project_id: &str) -> bool {
    signal().dismissing.lock().unwrap().values().any(|p| p == project_id)
}

#[derive(Default)]
struct Snapshot {
    active_ids: HashSet<String>,
    live_chats: Vec<LiveChat>,
}

/// Build the per-pass snapshot: window/pin Active set and the
/// reap-candidate live chats (canonical + `{pid}:hb:*`). Runs on a
/// blocking thread (DB lock + map lock).
fn collect_snapshot(now_ms: i64, window: u32, spare_now: Instant) -> Snapshot {
    let rows = k2_core::projects_ops::active_project_rows().unwrap_or_default();
    let active_ids: HashSet<String> = k2_core::active::active_project_ids(now_ms, &rows, window)
        .into_iter()
        .collect();
    // project_id → last_interaction_at (secs) so each LiveChat carries
    // its interaction timestamp for the re-activation detector.
    let interaction_by_pid: HashMap<String, Option<i64>> = rows
        .iter()
        .map(|r| (r.id.clone(), r.last_interaction_at_secs))
        .collect();
    // Reap candidates: canonical `agent_name == project_id` AND
    // `{project_id}:hb:*` only. NEVER `api-*` / `from_api` / extra
    // `tab-*` — those stay until their own close path.
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut live_chats = Vec::new();
    // The pane check reads the process table: it runs after the store's
    // lock is dropped (below), never under it.
    for (agent_name, session) in v2_session_map::snapshot() {
        let cwd = match session.cwd.as_ref() {
            Some(p) => p.to_string_lossy().into_owned(),
            None => continue,
        };
        let project_id =
            match k2_core::workspace::agent_identity::resolve_project_id(&conn, &cwd) {
                Some(id) => id,
                None => continue,
            };
        if !is_reap_candidate(&agent_name, &project_id) {
            continue;
        }
        let last_interaction_secs = interaction_by_pid
            .get(&project_id)
            .copied()
            .flatten();
        let session_id = session.session_id.to_string();
        // A store read only until the reload has finished.
        let awaiting_reload = crate::pane_link::death::awaiting_reload(&conn, &session_id);
        live_chats.push(LiveChat {
            agent_name,
            project_id,
            session_id,
            last_interaction_secs,
            pane_spared: false,
            awaiting_reload,
        });
    }
    drop(conn);
    drop(db);
    // The silence window is the person's setting, read on every pass, as
    // the idle-hours window is.
    let silence = k2_core::app_settings::load().pane_silence_window();
    for chat in &mut live_chats {
        chat.pane_spared = crate::pane_link::death::spared_from_need_clock_at(
            &chat.session_id,
            &k2_core::proc_ancestry::LiveProcessTable,
            now_ms,
            spare_now,
            crate::pane_link::death::boot_at(),
            silence,
        );
    }

    Snapshot {
        active_ids,
        live_chats,
    }
}

/// Canonical workspace chat (`agent_name == project_id`) or a dedicated
/// heartbeat PTY (`{project_id}:hb:*`). Extra tabs, API host-sessions,
/// and anything else stay out of the reaper.
fn is_reap_candidate(agent_name: &str, project_id: &str) -> bool {
    if k2_core::workspace_session_handles::is_api_agent_name(agent_name)
        || k2_core::workspace_session_handles::is_tab_agent_name(agent_name)
    {
        return false;
    }
    if k2_core::workspace_session_handles::is_canonical_agent_name(agent_name, project_id) {
        return true;
    }
    let prefix = format!("{project_id}:hb:");
    agent_name.starts_with(&prefix) && agent_name.len() > prefix.len()
}

/// Persist the chat PTY's `sessionId` onto the workspace's tab-session
/// row so a later `--resume` has a target. The daemon already stamps
/// `workspace_tab_sessions.session_id` on register when the spawn args
/// carry `--session-id`/`--resume` (see `v2_session_map::register`); this
/// is a belt-and-suspenders write keyed on the PTY's session id for the
/// dormant-reap case. Best-effort.
fn persist_session_id_for_resume(project_id: &str, session_id: &str) {
    if session_id.is_empty() {
        return;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    // Stamp the canonical (bare project_id) tab-session row's session_id
    // if it isn't already set. COALESCE keeps a previously-stamped value.
    let _ = conn.execute(
        "UPDATE workspace_tab_sessions \
         SET session_id = COALESCE(session_id, ?1) \
         WHERE project_id = ?2 AND pane_group_id = ?2",
        rusqlite::params![session_id, project_id],
    );
}

// ── Test driver (integration tests in `tests/*.rs`) ────────────────────
//
// The real reaper runs a private `loop { reconcile_pass }`. Integration
// tests need to drive DETERMINISTIC, single passes with a short grace so
// they don't sleep 15s. This `#[doc(hidden)]` driver owns the same
// armed-timer map a live reaper would and exposes one pass at a time —
// it exercises the exact `reconcile_pass` code path the daemon runs.
// `#[allow(dead_code)]`: consumed by the integration test
// (`tests/it_sessions/active_reaper_integration.rs`) via the test-facing lib, but
// the BINARY compilation never references it — same pattern as the
// `test_harness` module in `lib.rs`.
#[doc(hidden)]
#[allow(dead_code)]
pub struct ReaperTestDriver {
    armed: HashMap<String, ArmState>,
    grace: Duration,
}

/// The test driver waits for each dismissed pane session's task, so a
/// pass's effects are all there when it returns.
#[allow(dead_code)]
async fn settle(dismissals: Vec<JoinHandle<()>>) {
    for d in dismissals {
        if let Err(e) = d.await {
            log_debug!("[active-reaper] a dismissed pane session's task failed: {e}");
        }
    }
}

#[doc(hidden)]
#[allow(dead_code)]
impl ReaperTestDriver {
    /// New driver with a custom (typically tiny) grace so tests can
    /// observe arm → fire without a real 15s wait.
    pub fn with_grace_ms(grace_ms: u64) -> Self {
        Self {
            armed: HashMap::new(),
            grace: Duration::from_millis(grace_ms),
        }
    }

    /// Run exactly one reconciliation pass (arm/cancel/fire).
    pub async fn pass(&mut self) {
        settle(reconcile_pass(&mut self.armed, self.grace, None, None).await).await;
    }

    /// [`Self::pass`], with a pane session's silence measured against
    /// `spare_now` on the monotonic clock (a later instant than now, so a
    /// test never builds a receipt before the machine woke).
    pub async fn pass_at(&mut self, spare_now: Instant) {
        settle(reconcile_pass(&mut self.armed, self.grace, Some(spare_now), None).await).await;
    }

    /// [`Self::pass_at`] that leaves a dismissed pane session's task
    /// running (as the daemon's loop does): its handles, for the test to
    /// act meanwhile (end the turn) and then wait.
    pub async fn pass_leaving_dismissals(&mut self, spare_now: Instant) -> Vec<JoinHandle<()>> {
        reconcile_pass(&mut self.armed, self.grace, Some(spare_now), None).await
    }

    /// [`Self::pass_at`] that runs `before_fire` just before each fire's
    /// re-check (what changes between the pass's snapshot and
    /// its fire).
    pub async fn pass_at_with_before_fire(&mut self, spare_now: Instant, before_fire: &(dyn Fn() + Send + Sync)) {
        settle(reconcile_pass(&mut self.armed, self.grace, Some(spare_now), Some(before_fire)).await).await;
    }

    /// Is any live chat of `project_id` armed (a grace timer running)?
    pub fn is_armed(&self, project_id: &str) -> bool {
        self.armed.values().any(|s| s.project_id == project_id)
    }

    /// Is the live chat under session-map key `agent_name` armed?
    pub fn is_armed_chat(&self, agent_name: &str) -> bool {
        self.armed.contains_key(agent_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grace_constant_matches_renderer() {
        // The renderer's DISMISS_REAP_GRACE_MS was 15_000; the daemon
        // owns it now. Pin the value so a drift surfaces in CI.
        assert_eq!(DISMISS_REAP_GRACE_MS, 15_000);
    }

    #[test]
    fn arm_dismiss_then_observe() {
        let pid = format!("test-dismiss-{}", std::process::id());
        assert!(!is_dismiss_armed(&pid));
        arm_dismiss_grace(&pid);
        assert!(is_dismiss_armed(&pid));
    }

    /// Every reaper setting unset, for the life of the guards.
    fn clear_reaper_env() -> Vec<k2_core::test_env::EnvVar> {
        TICK_SECS_NAMES.iter().chain(GRACE_MS_NAMES).map(k2_core::test_env::EnvVar::remove).collect()
    }

    #[test]
    fn tick_interval_env_override() {
        // Default when unset.
        let _unset = clear_reaper_env();
        assert_eq!(tick_interval(), Duration::from_secs(TICK_INTERVAL_SECS));
        assert_eq!(grace(), Duration::from_millis(DISMISS_REAP_GRACE_MS));
    }

    #[test]
    fn each_setting_has_a_k5_name_first_and_keeps_its_old_one() {
        for names in [TICK_SECS_NAMES, GRACE_MS_NAMES] {
            assert_eq!(names.len(), 2);
            assert!(names[0].starts_with("K5_ACTIVE_REAPER_"), "{}", names[0]);
            assert_eq!(names[0].trim_start_matches("K5_"), names[1].trim_start_matches("K2SO_"));
        }
    }

    #[test]
    fn the_k5_names_and_the_old_names_both_set_the_values() {
        let _unset = clear_reaper_env();
        {
            let _a = k2_core::test_env::EnvVar::set("K5_ACTIVE_REAPER_TICK_SECS", "7");
            let _b = k2_core::test_env::EnvVar::set("K5_ACTIVE_REAPER_GRACE_MS", "70");
            assert_eq!(tick_interval(), Duration::from_secs(7));
            assert_eq!(grace(), Duration::from_millis(70));
        }
        let _a = k2_core::test_env::EnvVar::set("K2SO_ACTIVE_REAPER_TICK_SECS", "9");
        let _b = k2_core::test_env::EnvVar::set("K2SO_ACTIVE_REAPER_GRACE_MS", "90");
        assert_eq!(tick_interval(), Duration::from_secs(9));
        assert_eq!(grace(), Duration::from_millis(90));
    }

    #[test]
    fn a_k5_name_that_is_set_wins_over_the_old_one() {
        let _unset = clear_reaper_env();
        let _old = k2_core::test_env::EnvVar::set("K2SO_ACTIVE_REAPER_TICK_SECS", "9");
        let _new = k2_core::test_env::EnvVar::set("K5_ACTIVE_REAPER_TICK_SECS", "7");
        assert_eq!(tick_interval(), Duration::from_secs(7));
        let _zero = k2_core::test_env::EnvVar::set("K5_ACTIVE_REAPER_TICK_SECS", "0");
        assert_eq!(tick_interval(), Duration::from_secs(TICK_INTERVAL_SECS), "0 under the new name is the default, not the old name's value");
    }

    #[test]
    fn reap_candidates_are_canonical_and_heartbeat_only() {
        let pid = "ws-abc";
        assert!(is_reap_candidate(pid, pid));
        assert!(is_reap_candidate("ws-abc:hb:daily", pid));
        assert!(!is_reap_candidate("tab-1", pid));
        assert!(!is_reap_candidate(
            "api-ec8ba43a-637c-45c6-806d-9325a7069bef-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
            pid
        ));
        assert!(!is_reap_candidate("ws-abc:hb:", pid));
        assert!(!is_reap_candidate("other:hb:daily", pid));
    }
}
