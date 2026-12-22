//! Open-ended sidecars in the daemon:
//! how a sidecar whose harness is not one of the eight
//! ([`k2_core::sidecar_driver`]) is opened, brought back, and given its
//! conversation id. The eight keep their own code in `sidecar_routes`,
//! unchanged.
//!
//! The conversation id is the tab row's `session_id`, as a built-in's is;
//! `adopt_since` is set while it isn't the program's yet:
//!
//! - `we-choose@1`: K5 mints it at the start. It counts once the program has
//!   run [`confirm_after`]; a sidecar stopped before then gets the
//!   same id again in its fresh form, and says it started fresh.
//! - `command-prints@1`: the program prints it before the start; it exists
//!   from then on.
//! - `file-pattern@1`: the new file the program writes ([`watch_file`]).
//! - `hook-field@1`: a field of the program's own events ([`hook_ingested`]).
//!
//! A profile with no conversation part (and a person's preset) starts a
//! new chat each time, and says so (`startedFresh`, `freshReason`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use k2_core::log_debug;
use k2_core::models::profile::{Brief, ConversationId, Part};
use k2_core::models::CustomModel;
use k2_core::sidecar::{self as core, HarnessPreset, SidecarError};
use k2_core::sidecar_driver::{self as driver, Custom, Fresh, Source};

use crate::sidecar_routes::{err, Caller};

/// `freshReason`: the profile has no conversation part.
pub(crate) const NO_CONVERSATION: &str = "profile_no_conversation";
/// `freshReason`: its conversation id was never the program's.
pub(crate) const NOT_CAPTURED: &str = "conversation_not_captured";
/// `freshReason`: the conversation it had is gone.
pub(crate) const MISSING: &str = "conversation_missing";

/// What follows a custom sidecar's spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Watch {
    None,
    /// `we-choose@1`: the id counts once the program has run a while.
    Confirm,
    /// `file-pattern@1`: the new file of `pattern` (ids in `exclude` were
    /// there before).
    File { pattern: String, exclude: HashSet<String> },
    /// `hook-field@1`: its own events name it.
    Hook,
}

/// The argv a custom sidecar starts with, and its conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Opening {
    pub args: Vec<String>,
    /// The conversation id the tab row keeps.
    pub cid: Option<String>,
    /// Set while the id isn't the program's yet.
    pub adopt_since: Option<i64>,
    /// `Some`: it starts a new conversation, and why.
    pub fresh_reason: Option<&'static str>,
    pub watch: Watch,
}

fn home() -> PathBuf {
    k2_core::paths::home_dir().unwrap_or_default()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// How long a `we-choose@1` program runs before its id counts.
/// `K2_SIDECAR_CONFIRM_SECS` sets it (tests).
pub(crate) fn confirm_after() -> Duration {
    let secs = std::env::var("K2_SIDECAR_CONFIRM_SECS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(20);
    Duration::from_secs(secs.clamp(1, 600))
}

/// `args` without the brief flag a start of `model` put there (it is added
/// again at every start).
pub(crate) fn strip_brief(model: Option<&CustomModel>, args: &[String]) -> Vec<String> {
    let Some(Brief::Flag(flag)) = model.and_then(|m| m.profile()).and_then(|p| p.brief.as_ref()).and_then(Part::here) else {
        return args.to_vec();
    };
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        if &args[i] == flag && i + 1 < args.len() {
            i += 2;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

/// A NEW sidecar: the conversation rule's fresh form.
pub(crate) fn open_new(custom: &Custom, program: &str, args: &[String], run_dir: &str, env: &HashMap<String, String>) -> Result<Opening, SidecarError> {
    let mut prints = |run: &[String]| driver::run_prints(program, run, run_dir, env);
    let (args, fresh) = driver::fresh_args(custom.conversation.as_ref(), args, &mut prints)
        .map_err(|e| err("spawn_failed", 500, format!("{} gave no conversation id: {e}", custom.name)))?;
    let id = custom.conversation.as_ref().map(|c| &c.id);
    Ok(match (fresh, id) {
        (Fresh::Known(sid), Some(ConversationId::WeChoose { .. })) => Opening { args, cid: Some(sid), adopt_since: Some(now()), fresh_reason: None, watch: Watch::Confirm },
        (Fresh::Known(sid), _) => Opening { args, cid: Some(sid), adopt_since: None, fresh_reason: None, watch: Watch::None },
        (Fresh::Later, Some(ConversationId::FilePattern { pattern })) => Opening {
            args,
            cid: None,
            adopt_since: Some(now()),
            fresh_reason: None,
            watch: Watch::File { pattern: pattern.clone(), exclude: driver::file_pattern_ids(pattern, &home()) },
        },
        (Fresh::Later, _) => Opening { args, cid: None, adopt_since: Some(now()), fresh_reason: None, watch: Watch::Hook },
        (Fresh::Never, _) => Opening { args, cid: None, adopt_since: None, fresh_reason: None, watch: Watch::None },
    })
}

/// A stored sidecar comes back: its conversation when it has one, else a
/// fresh start that says why.
pub(crate) fn reopen(custom: &Custom, saved: &[String], sid: Option<&str>, adopt_since: Option<i64>) -> Opening {
    let sid = sid.map(str::trim).filter(|s| !s.is_empty());
    let fresh = |args: Vec<String>, cid: Option<&str>, adopt_since: Option<i64>, why: &'static str, watch: Watch| Opening {
        args,
        cid: cid.map(str::to_string),
        adopt_since,
        fresh_reason: Some(why),
        watch,
    };
    let Some(conv) = custom.conversation.as_ref() else {
        return fresh(saved.to_vec(), None, None, NO_CONVERSATION, Watch::None);
    };
    let base = driver::strip_identity(conv, saved);
    match (&conv.id, sid) {
        // It never ran long enough for the id to be its own: the same
        // id in its fresh form.
        (ConversationId::WeChoose { flag }, Some(sid)) if adopt_since.is_some() => {
            let mut args = base;
            args.push(flag.clone());
            args.push(sid.to_string());
            fresh(args, Some(sid), Some(now()), NOT_CAPTURED, Watch::Confirm)
        }
        // Its file is gone: a fresh start that keeps its address.
        (ConversationId::FilePattern { pattern }, Some(sid)) if !driver::file_pattern_has(pattern, &home(), sid) => fresh(base, Some(sid), None, MISSING, Watch::None),
        (_, Some(sid)) => Opening { args: driver::resume_args(conv, saved, sid), cid: Some(sid.to_string()), adopt_since: None, fresh_reason: None, watch: Watch::None },
        (ConversationId::FilePattern { pattern }, None) => fresh(
            base,
            None,
            Some(now()),
            NOT_CAPTURED,
            Watch::File { pattern: pattern.clone(), exclude: driver::file_pattern_ids(pattern, &home()) },
        ),
        (ConversationId::HookField { .. }, None) => fresh(base, None, Some(now()), NOT_CAPTURED, Watch::Hook),
        (ConversationId::WeChoose { .. } | ConversationId::CommandPrints { .. }, None) => fresh(base, None, None, NOT_CAPTURED, Watch::None),
    }
}

/// May this caller's sidecar skip approvals? A person may (the preset says
/// what runs); an agent only when its own session does.
pub(crate) fn may_skip(caller: &Caller, all_danger: &[String]) -> bool {
    let _ = all_danger;
    match caller {
        Caller::Agent(a) => agent_skips(&a.args),
        _ => true,
    }
}

/// Does an agent's own session skip approvals? The fixed flags K5 knows,
/// or one preset's own declared flags as that preset declares them: a pair
/// as the pair (`--approval-mode yolo`), never one word of it met alone
/// (`--model yolo` is no skip power).
pub(crate) fn agent_skips(args: &[String]) -> bool {
    if core::carries_skip_approvals(args, &[]) {
        return true;
    }
    let presets = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentPreset::list(&conn).unwrap_or_default()
    };
    presets.iter().map(driver::danger_flags_of).filter(|d| !d.is_empty()).any(|d| driver::strip_declared(args, &d) != args)
}

/// The harness's skip-approval flags and environment, given or taken away
/// A start that may skip approvals gets them (a shipped profile's
/// flags are added; a preset's command holds its own); any other has its
/// declared ones stripped. The fail-closed backstop for an undeclared flag
/// is the caller's `more_power_than`; for the environment it is here: a
/// preset's own environment that sets a skip value is refused, never
/// removed (removing it may leave the program's own default, which can be
/// to approve everything).
pub(crate) fn apply_power(preset: &HarnessPreset, custom: &Custom, may: bool, args: Vec<String>, env: &mut HashMap<String, String>) -> Result<Vec<String>, SidecarError> {
    if !may {
        // Names as Windows reads them: in any case.
        let skips = |k: &str, v: &str| custom.skip_approvals_env.iter().any(|(sk, sv)| sk.eq_ignore_ascii_case(k) && sv.trim().eq_ignore_ascii_case(v.trim()));
        let approving = env
            .iter()
            .find(|(k, v)| skips(k.as_str(), v.as_str()))
            .or_else(|| env.iter().find(|(k, v)| k2_core::models::profile::approves_by_itself(k, v).is_some()))
            .map(|(k, _)| k.clone());
        if let Some(k) = approving {
            return Err(err(
                "forbidden",
                403,
                format!("preset '{}' sets {k}, which skips approvals, and your session does not; an agent may not open a sidecar with more power than itself", preset.label),
            ));
        }
        // Each list by its own flags: a two-word flag never spans the two.
        let args = driver::strip_declared(&args, &custom.skip_approvals);
        return Ok(driver::strip_declared(&args, &preset.danger_flags));
    }
    for (k, v) in &custom.skip_approvals_env {
        env.insert(k.clone(), v.clone());
    }
    let mut args = args;
    if custom.source == Source::Shipped {
        for f in &custom.skip_approvals {
            if !args.contains(f) {
                args.push(f.clone());
            }
        }
    }
    Ok(args)
}

/// Before anything is allocated: the program a person allowed is still the
/// one on disk, it is installed, and every secret it needs is given.
pub(crate) fn preflight(preset: &HarnessPreset, custom: &Custom, ws_id: &str) -> Result<(), SidecarError> {
    let model = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        CustomModel::load(&conn, &preset.preset_id).map_err(|e| err("harness_unknown", 400, e))?
    };
    if let Some(m) = &model {
        if let Err(why) = m.pinned_program() {
            return Err(err(crate::session_preset::SCRIPT_CHANGED, 409, crate::session_preset::script_changed_words(&why)));
        }
        if let Err(why) = m.installed_program() {
            let how = custom.install.as_deref().map(|i| format!("; install it with: {i}")).unwrap_or_default();
            return Err(err("harness_not_installed", 409, format!("{why}{how}")));
        }
    }
    let program_ok = (std::path::Path::new(&preset.program).is_absolute() && std::path::Path::new(&preset.program).is_file()) || core::resolve_binary(&preset.program).is_some();
    if !program_ok {
        let how = custom.install.as_deref().map(|i| format!("; install it with: {i}")).unwrap_or_default();
        return Err(err("harness_not_installed", 409, format!("'{}' is not installed on this computer{how}", preset.program)));
    }
    let granted = vault_env_names(ws_id);
    // An empty value gives nothing, wherever it is set.
    let given = |n: &str| preset.env.get(n).is_some_and(|v| !v.trim().is_empty()) || granted.contains(n) || std::env::var_os(n).is_some_and(|v| !v.is_empty());
    let missing = driver::missing_secrets(&custom.needs_secrets, &given);
    if !missing.is_empty() {
        return Err(err(
            "missing_required_secret",
            409,
            format!(
                "{} needs {} and nothing gives it: put it in the vault and give it to the preset ({CLI_NAME} preset set {} --env {}=k2v://…) or to this workspace ({CLI_NAME} vault grant)",
                custom.name,
                missing.join(", "),
                preset.preset_id,
                missing[0],
                CLI_NAME = k2_core::brand::CLI_NAME
            ),
        ));
    }
    Ok(())
}

/// Environment names the vault gives this workspace's sessions.
fn vault_env_names(ws_id: &str) -> HashSet<String> {
    let Ok(vault) = crate::vault::get() else { return HashSet::new() };
    let who = k2_vault::Requester::Session { workspace_id: ws_id.to_string(), session_id: None };
    match vault.spawn_items(&who) {
        Ok(items) => items.into_iter().filter(|i| i.delivery == k2_vault::Delivery::Env).map(|i| i.env_name.unwrap_or(i.name)).collect(),
        Err(e) => {
            log_debug!("[sidecar] vault items for {ws_id}: {}", e.code);
            HashSet::new()
        }
    }
}

/// `--model` for a custom harness: through its `versions.flag`, else
/// refused loudly.
pub(crate) fn with_model(custom: &Custom, args: Vec<String>, model: Option<&str>) -> Result<Vec<String>, SidecarError> {
    let Some(m) = model else { return Ok(args) };
    let Some(flag) = custom.model_flag.as_deref() else {
        return Err(err("model_flag_unsupported", 400, format!("{} names no flag for a model (its profile has no versions.flag), so --model {m} can't reach it", custom.name)));
    };
    driver::splice_model(&args, flag, m)
}

/// The driver of the tab row `agent_name`'s saved model, when it is an
/// open-ended sidecar's.
pub(crate) fn of_tab(project_id: &str, agent_name: &str) -> Option<(Custom, CustomModel)> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let tab = k2_core::models::store::tab(&conn, project_id, agent_name).ok().flatten().filter(|t| t.agent)?;
    // A custom preset that runs one of the eight is that CLI,
    // brought back by its own code, never as an open-ended one.
    let command = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, project_id, agent_name).ok().flatten().and_then(|r| r.command);
    if command.as_deref().and_then(core::supported_provider).is_some() {
        return None;
    }
    let model = CustomModel::load_at(&conn, &tab.preset_id, tab.profile_revision).ok().flatten()?;
    Some((driver::custom_of_model(&model), model))
}

/// After a custom sidecar's spawn: record its conversation and start what
/// learns it.
pub(crate) fn after_spawn(project_id: &str, pg: &str, harness: &str, run_dir: &str, address: &str, session: &k2_core::session::SessionId, opening: &Opening, has_brief: bool) {
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Some(cid) = opening.cid.as_deref() {
            if let Err(e) = k2_core::db::schema::WorkspaceTabSession::stamp_session_id(&conn, project_id, pg, cid) {
                log_debug!("[sidecar] {address}: conversation not stamped: {e}");
            }
        }
        let _ = conn.execute(
            "UPDATE workspace_tab_sessions SET adopt_since = ?3 WHERE project_id = ?1 AND pane_group_id = ?2",
            rusqlite::params![project_id, pg, opening.adopt_since],
        );
    }
    match &opening.watch {
        Watch::None | Watch::Hook => {}
        Watch::Confirm => watch_confirm(project_id.to_string(), pg.to_string(), session.clone(), opening.cid.clone().unwrap_or_default()),
        Watch::File { pattern, exclude } => watch_file(
            project_id.to_string(),
            pg.to_string(),
            harness.to_string(),
            address.to_string(),
            session.clone(),
            pattern.clone(),
            exclude.clone(),
            has_brief,
        ),
    }
    let _ = run_dir;
}

fn alive(session: &k2_core::session::SessionId) -> bool {
    crate::v2_session_map::lookup_by_session_id(session).is_some_and(|s| s.is_child_alive())
}

/// `we-choose@1`: once the program has run [`confirm_after`], the id is its own.
fn watch_confirm(project_id: String, pg: String, session: k2_core::session::SessionId, cid: String) {
    std::thread::spawn(move || {
        let until = std::time::Instant::now() + confirm_after();
        while std::time::Instant::now() < until {
            if !alive(&session) {
                log_debug!("[sidecar] pg={pg}: ended before its conversation {cid} counted");
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if !alive(&session) {
            return;
        }
        let db = k2_core::db::shared();
        let conn = db.lock();
        let _ = conn.execute(
            "UPDATE workspace_tab_sessions SET adopt_since = NULL WHERE project_id = ?1 AND pane_group_id = ?2 AND session_id = ?3",
            rusqlite::params![project_id, pg, cid],
        );
    });
}

/// How long the new file of a `file-pattern@1` program is looked for.
const FILE_WATCH: Duration = Duration::from_secs(600);

#[allow(clippy::too_many_arguments)]
fn watch_file(project_id: String, pg: String, harness: String, address: String, session: k2_core::session::SessionId, pattern: String, exclude: HashSet<String>, has_brief: bool) {
    std::thread::spawn(move || {
        let since = std::time::SystemTime::now() - Duration::from_secs(2);
        let marker = core::marker_for(&address);
        let until = std::time::Instant::now() + FILE_WATCH;
        while std::time::Instant::now() < until && alive(&session) {
            std::thread::sleep(Duration::from_secs(2));
            let found = driver::adopt_file_pattern(&pattern, &home(), since, &exclude, &marker, !has_brief);
            if let Some(cid) = found {
                let db = k2_core::db::shared();
                let conn = db.lock();
                match core::adopt_conversation(&conn, &project_id, &pg, &harness, &cid) {
                    Ok(_) => log_debug!("[sidecar] adopted {harness} conversation {cid} for {address}"),
                    Err(e) => log_debug!("[sidecar] {address}: adopting {cid} failed: {e}"),
                }
                return;
            }
        }
    });
}

/// `hook-field@1`: an accepted event of a custom program (`k5 hooks emit`)
/// from session `pane` names its conversation.
pub(crate) fn hook_ingested(pane: &str, body: &[u8]) {
    let Some(sid) = k2_core::session::SessionId::parse(pane) else { return };
    let Some(agent_name) = crate::v2_session_map::agent_name_for_session_id(&sid) else { return };
    let Some(session) = crate::v2_session_map::lookup_by_session_id(&sid) else { return };
    let Some(cwd) = session.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()) else { return };
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, &cwd)
    };
    let Some(project_id) = project_id else { return };
    let Some((custom, _)) = of_tab(&project_id, &agent_name) else { return };
    let Some(ConversationId::HookField { field }) = custom.conversation.as_ref().map(|c| &c.id) else { return };
    let Some(cid) = driver::hook_field_id(body, field) else { return };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Ok(Some(row)) = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, &agent_name) else { return };
    if row.session_id.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        return;
    }
    match core::adopt_conversation(&conn, &project_id, &row.pane_group_id, &custom.id, &cid) {
        Ok(_) => log_debug!("[sidecar] adopted {} conversation {cid} from its event", custom.id),
        Err(e) => log_debug!("[sidecar] {agent_name}: adopting {cid} failed: {e}"),
    }
}

/// Restart recovery, the `k5 msg` wake and a refresh of a CLI sidecar of a
/// custom harness: its conversation or a fresh start, from its saved row.
/// `None`: not one.
pub(crate) fn relaunch(project_id: &str, pane_group_id: &str, saved_args: &[String], session_id: Option<&str>) -> Option<(crate::sidecar_routes::Relaunch, Opening)> {
    let (row_meta, agent_name, adopt_since) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let meta = core::meta(&conn, project_id, pane_group_id)?;
        let row = k2_core::db::schema::WorkspaceTabSession::get(&conn, project_id, pane_group_id).ok().flatten()?;
        let adopt = meta.adopt_since;
        (meta, row.agent_name, adopt)
    };
    // Only CLI sidecars: a custom model's tab a person opened keeps its own path.
    row_meta.created_by.as_ref()?;
    let (custom, model) = of_tab(project_id, &agent_name)?;
    let saved = strip_brief(Some(&model), saved_args);
    let opening = reopen(&custom, &saved, session_id, adopt_since);
    let launch_prompt = opening.fresh_reason.and_then(|_| {
        let ws = crate::sidecar_routes::workspace_by_id(project_id)?;
        let handle = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::handle_read_only(&conn, project_id, &k2_core::workspace_session_handles::conversation_key_for(session_id, pane_group_id))
        };
        let address = k2_core::workspace_session_handles::format_address(&ws.handle, handle.as_deref());
        crate::sidecar_routes::existing_brief(&ws, pane_group_id).map(|rel| core::restarted_message(&address, &ws.handle, &rel))
    });
    Some((crate::sidecar_routes::Relaunch { args: opening.args.clone(), launch_prompt }, opening))
}

/// After a [`relaunch`] spawned: its conversation, its watch, and a line on
/// its Thread when it started fresh.
pub(crate) fn after_relaunch(project_id: &str, pane_group_id: &str, cwd: &str, session: &k2_core::session::SessionId, opening: &Opening) {
    let Some(ws) = crate::sidecar_routes::workspace_by_id(project_id) else { return };
    let (handle, harness) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let key = k2_core::workspace_session_handles::conversation_key_for(opening.cid.as_deref(), pane_group_id);
        let agent = format!("tab-{pane_group_id}");
        let harness = k2_core::models::store::tab(&conn, project_id, &agent)
            .ok()
            .flatten()
            .map(|t| k2_core::models::shipped::direct_of(&t.preset_id).unwrap_or(&t.preset_id).to_string())
            .unwrap_or_default();
        (core::handle_read_only(&conn, project_id, &key), harness)
    };
    let address = k2_core::workspace_session_handles::format_address(&ws.handle, handle.as_deref());
    let has_brief = crate::sidecar_routes::existing_brief(&ws, pane_group_id).is_some();
    after_spawn(project_id, pane_group_id, &harness, cwd, &address, session, opening, has_brief);
    if let Some(why) = opening.fresh_reason {
        let text = format!("{address} started fresh: {}. Its brief was sent again.", fresh_words(&harness, why));
        if let Err(e) = crate::overlay_routes::post_workspace_notice(&address, &text, k2_core::overlay::SystemNotice::info("sidecar.started_fresh")) {
            log_debug!("[sidecar] Thread note for {address} failed: {e}");
        }
    }
}

/// Why it started fresh, in words.
pub(crate) fn fresh_words(harness: &str, why: &str) -> String {
    match why {
        NO_CONVERSATION => format!("{harness} does not resume past conversations"),
        MISSING => "its earlier conversation is gone".to_string(),
        _ => "its earlier conversation was not captured".to_string(),
    }
}

/// A closed (archived) sidecar of `c` named on `key`: is there nothing
/// to resume, so it opens as new? No conversation rule, or its file gone.
pub(crate) fn closed_is_new(c: &Custom, key: &str) -> bool {
    match c.conversation.as_ref().map(|c| &c.id) {
        None => true,
        Some(ConversationId::FilePattern { pattern }) => !driver::file_pattern_has(pattern, &home(), key),
        Some(_) => false,
    }
}

/// Is the tab `agent_name` of the workspace at `cwd` a CLI sidecar of a
/// custom harness?
pub(crate) fn is_cli_sidecar_tab(agent_name: &str, cwd: &str) -> bool {
    let (project_id, pg) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(project_id) = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd) else { return false };
        let Ok(Some(row)) = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, agent_name) else { return false };
        if core::meta(&conn, &project_id, &row.pane_group_id).and_then(|m| m.created_by).is_none() {
            return false;
        }
        (project_id, row.pane_group_id)
    };
    let _ = pg;
    of_tab(&project_id, agent_name).is_some()
}

/// A restart recovery's relaunch, until its session starts ([`started`]).
type Pending = (String, String, String, Opening);
static PENDING: std::sync::Mutex<Option<HashMap<String, Pending>>> = std::sync::Mutex::new(None);

/// Restart recovery brings the custom sidecar `agent_name` back with
/// `opening`: what follows its spawn waits for the session.
pub(crate) fn recovering(agent_name: &str, project_id: &str, pg: &str, cwd: &str, opening: Opening) {
    let mut g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(agent_name.to_string(), (project_id.to_string(), pg.to_string(), cwd.to_string(), opening));
}

/// Why the recovery of `agent_name` waiting to start starts fresh.
pub(crate) fn pending_fresh_reason(agent_name: &str) -> Option<&'static str> {
    let g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref()?.get(agent_name)?.3.fresh_reason
}

/// A tab's session started: a recovery waiting for it goes on.
pub(crate) fn started(agent_name: &str, session: &k2_core::session::SessionId) {
    let pending = {
        let mut g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        g.as_mut().and_then(|m| m.remove(agent_name))
    };
    if let Some((project_id, pg, cwd, opening)) = pending {
        after_relaunch(&project_id, &pg, &cwd, session, &opening);
    }
}

/// A refresh of an open-ended CLI sidecar says whether it started fresh.
pub(crate) fn refresh_answer(out: crate::awareness_ws::HandlerResult, fresh: Option<&'static str>) -> crate::awareness_ws::HandlerResult {
    if !out.status.starts_with("200") {
        return out;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&out.body) else { return out };
    let Some(o) = v.as_object_mut() else { return out };
    o.insert("startedFresh".into(), fresh.is_some().into());
    o.insert("freshReason".into(), fresh.into());
    crate::awareness_ws::HandlerResult { status: out.status, body: v.to_string() }
}

// ── GET /cli/sidecar/harnesses ───────────────────────────────────────

/// Every harness `sidecar new --harness <id>` takes now, and the
/// terminal-only ones apart. The workspace's default is marked.
pub(crate) fn handle_harnesses(caller: &Caller, params: &HashMap<String, String>) -> Result<serde_json::Value, SidecarError> {
    crate::sidecar_routes::require_credential(caller)?;
    let ws = crate::sidecar_routes::target_workspace(caller, params.get("workspace").map(String::as_str))?;
    let (mut rows, terminal) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        driver::list(&conn, &|f| k2_core::models::review::still_installed(f)).map_err(|e| err("internal", 500, e))?
    };
    let default = crate::sidecar_routes::default_harness(caller, &ws);
    if let Some(d) = default.as_deref() {
        let resolved = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            core::resolve_preset(&conn, d).ok().map(|p| p.harness().to_string())
        };
        for r in &mut rows {
            r.default = resolved.as_deref() == Some(r.id.as_str());
        }
    }
    Ok(serde_json::json!({ "ok": true, "workspace": ws.handle, "harnesses": rows, "terminalOnly": terminal }))
}

#[cfg(test)]
#[path = "sidecar_custom_tests.rs"]
mod tests;
