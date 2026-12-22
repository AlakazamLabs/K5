//! Open-ended sidecars in the daemon:
//! how a sidecar whose harness is not one of the eight
//! ([`k2_core::sidecar_driver`]) is opened, brought back, and given its
//! conversation id. The eight keep their own code in `sidecar_routes`,
//! unchanged.
//!
//! The conversation id is the tab row's `session_id`, as a built-in's is;
//! `adopt_since` is set while it isn't the program's yet:
//!
//! - `we-choose@1`: K5 mints it at the start. It counts once the program
//!   made progress with it ([`progressed`]): a turn typed in and
//!   accepted, an event of its own, a session found running past
//!   [`confirm_after`] when the daemon adopts it after a restart, or, for a
//!   program that takes its first message on its command line, still running
//!   past [`confirm_after`]. A sidecar stopped before then (and one closed
//!   before then, [`unconfirmed_since`]) gets the same id again in its fresh
//!   form, and says it started fresh.
//! - `command-prints@1`: the program prints it before the start
//!   ([`print_id`]), once the start is allowed, as the sidecar itself runs:
//!   its pinned program, its agent's isolation, its own environment only.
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Watch {
    #[default]
    None,
    /// `we-choose@1`: the id counts once the program has run a while.
    Confirm,
    /// `file-pattern@1`: the new file of `pattern` (ids in `exclude` were
    /// there before). `replaces`: the conversation whose file is gone; the
    /// new one takes its name, its address and its Thread.
    File { pattern: String, exclude: HashSet<String>, replaces: Option<String> },
    /// `hook-field@1`: its own events name it.
    Hook,
}

/// The argv a custom sidecar starts with, and its conversation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Opening {
    pub args: Vec<String>,
    /// The conversation id the tab row keeps.
    pub cid: Option<String>,
    /// Set while the id isn't the program's yet.
    pub adopt_since: Option<i64>,
    /// `Some`: it starts a new conversation, and why.
    pub fresh_reason: Option<&'static str>,
    pub watch: Watch,
    /// `command-prints@1`: its id is still to be printed (by its program
    /// with these arguments, [`print_id`]), once every check of the start
    /// passed; then [`printed`].
    pub prints: Option<Vec<String>>,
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

/// A NEW sidecar: the conversation rule's fresh form. Nothing runs here: a
/// `command-prints@1` id is printed only once the start is allowed
/// ([`Opening::prints`]).
pub(crate) fn open_new(custom: &Custom, args: &[String]) -> Result<Opening, SidecarError> {
    if let Some(conv) = custom.conversation.as_ref() {
        if let ConversationId::CommandPrints { args: run } = &conv.id {
            return Ok(Opening { args: driver::strip_identity(conv, args), prints: Some(run.clone()), ..Default::default() });
        }
    }
    let mut no_run = |_: &[String]| -> Result<String, String> { Err("no program runs before the start is allowed".into()) };
    let (args, fresh) = driver::fresh_args(custom.conversation.as_ref(), args, &mut no_run)
        .map_err(|e| err("spawn_failed", 500, format!("{} gave no conversation id: {e}", custom.name)))?;
    let id = custom.conversation.as_ref().map(|c| &c.id);
    Ok(match (fresh, id) {
        (Fresh::Known(sid), Some(ConversationId::WeChoose { .. })) => Opening { args, cid: Some(sid), adopt_since: Some(now()), watch: Watch::Confirm, ..Default::default() },
        (Fresh::Known(sid), _) => Opening { args, cid: Some(sid), ..Default::default() },
        (Fresh::Later, Some(ConversationId::FilePattern { pattern })) => Opening {
            args,
            adopt_since: Some(now()),
            watch: Watch::File { pattern: pattern.clone(), exclude: driver::file_pattern_ids(pattern, &home()), replaces: None },
            ..Default::default()
        },
        (Fresh::Later, _) => Opening { args, adopt_since: Some(now()), watch: Watch::Hook, ..Default::default() },
        (Fresh::Never, _) => Opening { args, ..Default::default() },
    })
}

/// A stand-in id, for checking the argv a printed id will go on before
/// anything runs.
pub(crate) const STAND_IN: &str = "k5-conversation-id";

/// The argv `opening` (whose id is still to be printed) starts with once
/// its program printed `sid`: its rule's resume form.
pub(crate) fn printed_args(custom: &Custom, opening: &Opening, sid: &str) -> Vec<String> {
    match custom.conversation.as_ref() {
        Some(conv) => driver::resume_args(conv, &opening.args, sid),
        None => opening.args.clone(),
    }
}

/// `opening`'s program printed `sid`: it starts with `args`
/// ([`printed_args`], and whatever came after it), on that conversation.
pub(crate) fn printed(opening: &mut Opening, sid: &str, args: Vec<String>) {
    opening.args = args;
    opening.cid = Some(sid.to_string());
    opening.prints = None;
}

/// A stored sidecar comes back: its conversation when it has one, else a
/// fresh start that says why. A `we-choose@1` or `command-prints@1` one
/// with no id kept gets a new one (minted, or printed: [`Opening::prints`]),
/// so it can be resumed later.
pub(crate) fn reopen(custom: &Custom, saved: &[String], sid: Option<&str>, adopt_since: Option<i64>) -> Opening {
    let sid = sid.map(str::trim).filter(|s| !s.is_empty());
    let fresh = |args: Vec<String>, cid: Option<&str>, adopt_since: Option<i64>, why: &'static str, watch: Watch| Opening {
        args,
        cid: cid.map(str::to_string),
        adopt_since,
        fresh_reason: Some(why),
        watch,
        prints: None,
    };
    let Some(conv) = custom.conversation.as_ref() else {
        return fresh(saved.to_vec(), None, None, NO_CONVERSATION, Watch::None);
    };
    let base = driver::strip_identity(conv, saved);
    let fresh_form = |flag: &str, sid: &str| {
        let mut args = base.clone();
        args.push(flag.to_string());
        args.push(sid.to_string());
        fresh(args, Some(sid), Some(now()), NOT_CAPTURED, Watch::Confirm)
    };
    match (&conv.id, sid) {
        // It never made progress with the id: the same id in its fresh
        // form.
        (ConversationId::WeChoose { flag }, Some(sid)) if adopt_since.is_some() => fresh_form(flag.as_str(), sid),
        // Its file is gone: a fresh start under the same address, whose new
        // file takes the address over once it is found.
        (ConversationId::FilePattern { pattern }, Some(sid)) if !driver::file_pattern_has(pattern, &home(), sid) => fresh(
            base.clone(),
            Some(sid),
            Some(now()),
            MISSING,
            Watch::File { pattern: pattern.clone(), exclude: driver::file_pattern_ids(pattern, &home()), replaces: Some(sid.to_string()) },
        ),
        (_, Some(sid)) => Opening { args: driver::resume_args(conv, saved, sid), cid: Some(sid.to_string()), ..Default::default() },
        (ConversationId::FilePattern { pattern }, None) => fresh(
            base.clone(),
            None,
            Some(now()),
            NOT_CAPTURED,
            Watch::File { pattern: pattern.clone(), exclude: driver::file_pattern_ids(pattern, &home()), replaces: None },
        ),
        (ConversationId::HookField { .. }, None) => fresh(base.clone(), None, Some(now()), NOT_CAPTURED, Watch::Hook),
        (ConversationId::WeChoose { flag }, None) => fresh_form(flag.as_str(), &uuid::Uuid::new_v4().to_string()),
        (ConversationId::CommandPrints { args: run }, None) => Opening { prints: Some(run.clone()), ..fresh(base.clone(), None, None, NOT_CAPTURED, Watch::None) },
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

/// The names a `command-prints@1` program gets from this computer, as a
/// program starts with them: who and where it is, never anything else of
/// the daemon's own environment (its tokens, its switches).
const PRINTS_BASE_ENV: &[&str] = &["HOME", "USER", "LOGNAME", "SHELL", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMPDIR"];
#[cfg(windows)]
const PRINTS_BASE_ENV_WINDOWS: &[&str] = &["SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT", "USERPROFILE", "USERNAME", "APPDATA", "LOCALAPPDATA", "ProgramFiles", "ProgramData", "TEMP", "TMP"];

/// The whole environment of a `command-prints@1` program: the start's own
/// (`start`, the profile's and the preset's, vault references resolved)
/// over [`PRINTS_BASE_ENV`], and the `PATH` a spawn gets.
pub(crate) fn prints_env(start: HashMap<String, String>) -> HashMap<String, String> {
    let mut env: HashMap<String, String> = HashMap::new();
    let base = PRINTS_BASE_ENV.iter();
    #[cfg(windows)]
    let base = base.chain(PRINTS_BASE_ENV_WINDOWS.iter());
    for k in base {
        if let Some(v) = std::env::var(k).ok().filter(|v| !v.is_empty()) {
            env.insert(k.to_string(), v);
        }
    }
    let inherited = k2_core::terminal::login_path::env_path_entry(&start).map(|(_, v)| v.to_string()).unwrap_or_else(k2_core::terminal::login_path::process_path);
    env.extend(start.into_iter().filter(|(k, _)| !k.eq_ignore_ascii_case("PATH")));
    env.insert("PATH".into(), k2_core::terminal::login_path::augmented_path(&inherited));
    env
}

/// A vault session made for one `command-prints@1` run: what it delivered
/// goes when the run is over.
struct PrintsSecrets(String);

impl Drop for PrintsSecrets {
    fn drop(&mut self) {
        crate::vault::spawn::session_ended(&self.0);
    }
}

/// `command-prints@1`: the program of `preset` prints the id of a new
/// conversation, run as the sidecar itself would be: the program a person
/// allowed (its pinned copy, or its installed path; never one the PATH finds
/// elsewhere), in its agent's cgroup and under its fence, with the start's
/// own environment only (vault references resolved as at a spawn), in a
/// process group of its own that ends with it ([`driver::run_prints`]).
/// Called only once every check of the start passed. `model`: the model the
/// start runs (a stopped sidecar's at the revision its tab saved). Its
/// folder is checked first, as a spawn's is (folder trust, SS11): nothing
/// starts in a folder its owner holds or refused.
#[allow(clippy::too_many_arguments)]
pub(crate) fn print_id(model: Option<&CustomModel>, preset_id: &str, program: &str, custom: &Custom, ws_id: &str, run_dir: &str, start_env: &HashMap<String, String>, run: &[String]) -> Result<String, SidecarError> {
    let mut started = crate::session_preset::Started::default();
    started.preset_id = Some(preset_id.to_string());
    started.model = model.cloned().map(std::sync::Arc::new);
    let program = started
        .program_to_run(Some(program.to_string()))
        .map_err(|why| err(crate::session_preset::SCRIPT_CHANGED, 409, crate::session_preset::script_changed_words(&why)))?
        .unwrap_or_else(|| program.to_string());
    // As a spawn judges it: only a preset's own environment is a person's.
    let env_owner_set = custom.source != Source::Shipped;
    // Folder trust first, judged as a preset's start always is, on the
    // environment the start was given (never the child's).
    let mut judged = start_env.clone();
    crate::folder_trust::judge_as_preset(&mut judged);
    let trust_home = start_env.get("HOME").filter(|_| env_owner_set || !crate::agent_isolation::is_fenced(ws_id)).cloned();
    if let Err(r) = crate::folder_trust::gate_spawn(Some(&program), run, &judged, run_dir, trust_home.as_deref(), Some(ws_id), "sidecar conversation id") {
        return Err(crate::sidecar_routes::spawn_error(&r.to_error_string()));
    }
    let owner_env = crate::session_preset::persons_part(Some(preset_id), crate::agent_runtime_choice::owner_env(ws_id, env_owner_set, start_env));
    let mut env = start_env.clone();
    crate::start_env::keep_out_for(&mut env, &owner_env, !env_owner_set, ws_id, run_dir);
    let secrets = PrintsSecrets(k2_core::session::SessionId::new().to_string());
    let refs = crate::vault::spawn::SpawnRefs { owner_env: owner_env.clone(), ..Default::default() };
    let delivered = crate::vault::spawn::materialize(&mut env, ws_id, &secrets.0, false, &refs);
    let env = prints_env(env);
    let fail = |e: String| err("spawn_failed", 500, format!("{} gave no conversation id: {e}", custom.name));
    #[cfg(unix)]
    {
        let mut iso = crate::agent_isolation::for_service(ws_id, std::path::Path::new(run_dir));
        if let Some(i) = iso.as_mut() {
            i.secrets_dir = delivered.dir.clone();
            i.profile_reads = crate::session_preset::owner_approved_reads(&started);
        }
        crate::agent_isolation::give(iso.as_mut(), &owner_env, None);
        let (prog, args, env) = match &iso {
            Some(i) => {
                let w = k2_core::agent_cgroup::wrap(i, program, run.to_vec(), &env).map_err(|e| err("isolation_refused", 409, format!("agent isolation: {e}")))?;
                (w.program, w.args, w.env.into_iter().collect::<HashMap<_, _>>())
            }
            None => (program, run.to_vec(), env),
        };
        let mut placed = |pid: u32| match &iso {
            Some(i) => k2_core::agent_cgroup::place_spawned(i, pid, None).map_err(|e| e.to_string()),
            None => Ok(()),
        };
        let out = driver::run_prints(&driver::Prints { name: &custom.name, program: &prog, args: &args, cwd: run_dir, env: &env, limit: driver::PRINTS_LIMIT }, &mut placed).map_err(fail);
        drop(secrets);
        out
    }
    #[cfg(not(unix))]
    {
        let _ = delivered;
        let out = driver::run_prints(&driver::Prints { name: &custom.name, program: &program, args: run, cwd: run_dir, env: &env, limit: driver::PRINTS_LIMIT }, &mut |_| Ok(())).map_err(fail);
        drop(secrets);
        out
    }
}

/// `command-prints@1`: a caller that may not skip approvals never
/// has the id printed with one of the harness's own skip flags
/// (`skipApprovals`, a preset's `dangerFlags`), as `flag` or `flag=value`.
pub(crate) fn prints_with_no_more_power(custom: &Custom, may: bool, run: &[String]) -> Result<(), SidecarError> {
    if may {
        return Ok(());
    }
    let skips = |a: &String| custom.skip_approvals.iter().any(|f| a == f || a.strip_prefix(f.as_str()).is_some_and(|rest| rest.starts_with('=')));
    if let Some(flag) = run.iter().find(|a| skips(a)) {
        return Err(err(
            "forbidden",
            403,
            format!("{} prints its conversation id with {flag}, which skips approvals, and your session does not; an agent may not open a sidecar with more power than itself", custom.name),
        ));
    }
    Ok(())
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

/// The workspace whose tab row `agent_name` is, found by the row
/// itself in whichever workspace has it, so a sidecar in its own worktree
/// (a folder that is no workspace's) is found too. A tab id two workspaces
/// share is told apart by the folder `cwd` it runs in.
pub(crate) fn tab_project(conn: &rusqlite::Connection, agent_name: &str, cwd: Option<&str>) -> Option<String> {
    let mut stmt = conn.prepare("SELECT project_id FROM workspace_tab_sessions WHERE agent_name = ?1").ok()?;
    let ids: Vec<String> = stmt.query_map(rusqlite::params![agent_name], |r| r.get(0)).ok()?.flatten().collect();
    match ids.len() {
        0 => None,
        1 => ids.into_iter().next(),
        _ => {
            let here = cwd.and_then(|c| k2_core::workspace::agent_identity::resolve_project_id(conn, c))?;
            ids.into_iter().find(|i| *i == here)
        }
    }
}

/// After a custom sidecar's spawn: record its conversation and start what
/// learns it.
#[allow(clippy::too_many_arguments)]
/// `first_on_line`: a first message (its brief's pointer) went on its
/// command line.
pub(crate) fn after_spawn(project_id: &str, pg: &str, harness: &str, run_dir: &str, address: &str, session: &k2_core::session::SessionId, opening: &Opening, has_brief: bool, first_on_line: bool) {
    let _ = run_dir;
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
        if let (Watch::Confirm, Some(cid), Some(since)) = (&opening.watch, opening.cid.as_deref(), opening.adopt_since) {
            if let Err(e) = driver::mark_unconfirmed(&conn, cid, since, project_id) {
                log_debug!("[sidecar] conversation {cid}: not kept as waiting: {e}");
            }
        }
    }
    match &opening.watch {
        Watch::None | Watch::Hook => {}
        Watch::Confirm => {
            // A first message that went on its command line is its turn at
            // the start: running past the window then counts as progress.
            // Without one (no brief sent), time alone never counts.
            let on_line = first_on_line && of_tab(project_id, &format!("tab-{pg}")).is_some_and(|(_, m)| m.with_first_message(&[], "x").is_some());
            let w = Waiter { project_id: project_id.to_string(), pg: pg.to_string(), cid: opening.cid.clone().unwrap_or_default() };
            wait_for_progress(w, session, on_line.then(confirm_after));
        }
        Watch::File { pattern, exclude, replaces } => watch_file(FileWatch {
            project_id: project_id.to_string(),
            pg: pg.to_string(),
            harness: harness.to_string(),
            address: address.to_string(),
            session: session.clone(),
            pattern: pattern.clone(),
            exclude: exclude.clone(),
            replaces: replaces.clone(),
            has_brief,
        }),
    }
}

fn alive(session: &k2_core::session::SessionId) -> bool {
    crate::v2_session_map::lookup_by_session_id(session).is_some_and(|s| s.is_child_alive())
}

// ── we-choose@1: progress ────────────────────────────────────────────

/// A `we-choose@1` sidecar waiting for its id to count.
#[derive(Debug, Clone)]
struct Waiter {
    project_id: String,
    pg: String,
    cid: String,
}

/// What waits on progress, and what made progress before anything waited
/// on it (a turn typed in while the spawn was still being recorded): one
/// lock, so a progress that comes while a wait starts is never lost.
#[derive(Debug, Default)]
struct ProgressState {
    waiting: HashMap<String, Waiter>,
    progressed: HashSet<String>,
}

static PROGRESS: std::sync::Mutex<Option<ProgressState>> = std::sync::Mutex::new(None);

fn with_progress<T>(f: impl FnOnce(&mut ProgressState) -> T) -> T {
    let mut g = PROGRESS.lock().unwrap_or_else(|p| p.into_inner());
    f(g.get_or_insert_with(ProgressState::default))
}

impl ProgressState {
    /// A wait on `key` starts: `Some(w)` back when it made progress already
    /// (it counts now).
    fn wait(&mut self, key: &str, w: Waiter) -> Option<Waiter> {
        if self.progressed.remove(key) {
            return Some(w);
        }
        self.waiting.insert(key.to_string(), w);
        None
    }

    /// `key` made progress: the waiter that now counts, else kept for a wait
    /// to come (`tab`: only a tab session's).
    fn progress(&mut self, key: &str, tab: bool) -> Option<Waiter> {
        if let Some(w) = self.waiting.remove(key) {
            return Some(w);
        }
        if tab {
            if self.progressed.len() >= 4096 {
                self.progressed.clear();
            }
            self.progressed.insert(key.to_string());
        }
        None
    }
}

fn take_waiting(key: &str) -> Option<Waiter> {
    with_progress(|p| p.waiting.remove(key))
}

/// A wait on session `key` starts ([`ProgressState::wait`], under the one
/// lock).
fn wait_key(key: &str, w: Waiter) -> Option<Waiter> {
    with_progress(|p| p.wait(key, w))
}

/// Session `key` made progress ([`ProgressState::progress`], under the one
/// lock).
fn progress_key(key: &str, tab: bool) -> Option<Waiter> {
    with_progress(|p| p.progress(key, tab))
}

/// A closed (archived) `we-choose@1` sidecar whose id `key` never counted:
/// when it started with it. `None`: it counted, or isn't one.
pub(crate) fn unconfirmed_since(key: &str) -> Option<i64> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    driver::unconfirmed_since(&conn, key)
}

/// The id counts: the program made progress with it.
fn confirm(w: &Waiter) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = conn.execute(
        "UPDATE workspace_tab_sessions SET adopt_since = NULL WHERE project_id = ?1 AND pane_group_id = ?2 AND session_id = ?3",
        rusqlite::params![w.project_id, w.pg, w.cid],
    ) {
        log_debug!("[sidecar] pg={}: conversation {} not counted: {e}", w.pg, w.cid);
        return;
    }
    let _ = driver::forget_unconfirmed(&conn, &w.cid);
    log_debug!("[sidecar] pg={}: conversation {} counts", w.pg, w.cid);
}

/// Wait for `session` to make progress with `w`'s id ([`progressed`]);
/// `timer`: running that long counts too. Never for a session that ended.
fn wait_for_progress(w: Waiter, session: &k2_core::session::SessionId, timer: Option<Duration>) {
    let key = session.to_string();
    // Sessions that ended without progress wait no more (looked at outside
    // the lock: the session map has a lock of its own).
    let keys: Vec<String> = with_progress(|p| p.waiting.keys().cloned().collect());
    let ended: Vec<String> = keys.into_iter().filter(|k| *k != key && !k2_core::session::SessionId::parse(k).is_some_and(|s| alive(&s))).collect();
    with_progress(|p| {
        for k in &ended {
            p.waiting.remove(k);
        }
    });
    if let Some(w) = wait_key(&key, w) {
        if alive(session) {
            confirm(&w);
        }
        return;
    }
    let Some(after) = timer else { return };
    let session = session.clone();
    std::thread::spawn(move || {
        let until = std::time::Instant::now() + after;
        while std::time::Instant::now() < until {
            if !alive(&session) {
                take_waiting(&key);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        if alive(&session) {
            if let Some(w) = take_waiting(&key) {
                confirm(&w);
            }
        }
    });
}

/// `session` made progress: a message typed into it was accepted, or an
/// event of its own came in. A `we-choose@1` id it waits on counts (on a
/// thread of its own: the caller may hold its terminal's lock).
pub fn progressed(session: &k2_core::session::SessionId) {
    let tab = crate::v2_session_map::agent_name_for_session_id(session).is_some_and(|n| k2_core::workspace_session_handles::is_tab_agent_name(&n));
    if let Some(w) = progress_key(&session.to_string(), tab) {
        if alive(session) {
            std::thread::spawn(move || confirm(&w));
        }
    }
}

/// What an adoption does with a `we-choose@1` id that doesn't count yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Adoption {
    /// It ended: never.
    Ended,
    /// It ran the window in all: it counts.
    Counts,
    /// It counts once it has run this much more (or on progress).
    Waits(Duration),
}

fn adoption(alive: bool, ran: Duration, window: Duration) -> Adoption {
    if !alive {
        return Adoption::Ended;
    }
    match window.checked_sub(ran) {
        Some(left) if !left.is_zero() => Adoption::Waits(left),
        _ => Adoption::Counts,
    }
}

/// A restarted daemon adopted the session `agent_name` (k2-ptyd): a
/// `we-choose@1` sidecar still running with the id it started with counts
/// once it has run [`confirm_after`] in all, or on progress before then.
pub fn adopted(agent_name: &str, session: &k2_core::session::SessionId) {
    if !k2_core::workspace_session_handles::is_tab_agent_name(agent_name) {
        return;
    }
    let Some(live) = crate::v2_session_map::lookup_by_session_id(session) else { return };
    let cwd = live.cwd.as_ref().map(|p| p.to_string_lossy().into_owned());
    let found = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        tab_project(&conn, agent_name, cwd.as_deref()).and_then(|project_id| {
            let row = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, agent_name).ok().flatten()?;
            let since = core::meta(&conn, &project_id, &row.pane_group_id)?.adopt_since?;
            let cid = row.session_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
            Some((project_id, row.pane_group_id, cid, since))
        })
    };
    let Some((project_id, pg, cid, since)) = found else { return };
    let Some((custom, _)) = of_tab(&project_id, agent_name) else { return };
    let Some(ConversationId::WeChoose { flag }) = custom.conversation.as_ref().map(|c| &c.id) else { return };
    // The session adopted is the one that started with this id.
    if !live.args.windows(2).any(|w| w[0] == *flag && w[1] == cid) {
        return;
    }
    let w = Waiter { project_id, pg, cid };
    let ran = Duration::from_secs(now().saturating_sub(since).max(0) as u64);
    match adoption(live.is_child_alive(), ran, confirm_after()) {
        Adoption::Ended => {}
        Adoption::Waits(left) => wait_for_progress(w, session, Some(left)),
        Adoption::Counts => confirm(&w),
    }
}

// ── file-pattern@1 ───────────────────────────────────────────────────

/// How long the new file of a `file-pattern@1` program is looked for.
const FILE_WATCH: Duration = Duration::from_secs(600);

struct FileWatch {
    project_id: String,
    pg: String,
    harness: String,
    address: String,
    session: k2_core::session::SessionId,
    pattern: String,
    exclude: HashSet<String>,
    replaces: Option<String>,
    has_brief: bool,
}

/// No other live session runs the program `session` runs, anywhere:
/// its files all go to the one place `pattern` names, so another's new
/// file could be taken for this one's.
fn alone(session: &k2_core::session::SessionId) -> bool {
    let name = |p: &str| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_lowercase());
    let Some(mine) = crate::v2_session_map::lookup_by_session_id(session).and_then(|s| s.program.as_deref().and_then(name)) else { return false };
    !crate::v2_session_map::snapshot()
        .into_iter()
        .any(|(_, s)| s.session_id != *session && s.is_child_alive() && s.program.as_deref().and_then(name).as_deref() == Some(mine.as_str()))
}

/// The conversation `old` (whose file is gone) is `new` from now on: its
/// Chats name, its address and its Thread go with it.
/// All of it or none of it (a savepoint).
fn move_conversation(conn: &rusqlite::Connection, project_id: &str, pg: &str, harness: &str, old: &str, new: &str) -> Result<(), String> {
    conn.execute_batch("SAVEPOINT sidecar_move").map_err(|e| format!("move the conversation: {e}"))?;
    let moved = move_conversation_in(conn, project_id, pg, harness, old, new);
    let end = if moved.is_ok() { "RELEASE sidecar_move" } else { "ROLLBACK TO sidecar_move; RELEASE sidecar_move" };
    conn.execute_batch(end).map_err(|e| format!("move the conversation: {e}"))?;
    moved
}

fn move_conversation_in(conn: &rusqlite::Connection, project_id: &str, pg: &str, harness: &str, old: &str, new: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE OR IGNORE chat_session_names SET session_id = ?3 WHERE provider = ?1 AND session_id = ?2",
        rusqlite::params![harness, old, new],
    )
    .map_err(|e| format!("move the chat name: {e}"))?;
    k2_core::workspace_session_handles::rekey_conversation(conn, project_id, old, new)?;
    if let Err(e) = k2_core::overlay::follow_conversation(conn, old, new) {
        log_debug!("[sidecar] Thread {old} -> {new} not moved: {e}");
    }
    k2_core::db::schema::WorkspaceTabSession::stamp_session_id(conn, project_id, pg, new).map_err(|e| format!("stamp conversation: {e}"))?;
    conn.execute(
        "UPDATE workspace_tab_sessions SET adopt_since = NULL WHERE project_id = ?1 AND pane_group_id = ?2",
        rusqlite::params![project_id, pg],
    )
    .map_err(|e| format!("clear adopt_since: {e}"))?;
    Ok(())
}

fn watch_file(w: FileWatch) {
    std::thread::spawn(move || {
        let since = std::time::SystemTime::now() - Duration::from_secs(2);
        let marker = core::marker_for(&w.address);
        let until = std::time::Instant::now() + FILE_WATCH;
        while std::time::Instant::now() < until && alive(&w.session) {
            std::thread::sleep(Duration::from_secs(2));
            // It may have ended while this slept: a stopped sidecar adopts
            // nothing.
            if !alive(&w.session) {
                return;
            }
            // Never a file another chat has, never one this one had.
            let mut skip = w.exclude.clone();
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                skip.extend(core::claimed_by_other_chats(&conn, &w.project_id, &w.pg));
            }
            skip.extend(w.replaces.iter().cloned());
            let allow_unmarked = !w.has_brief && alone(&w.session);
            let Some(cid) = driver::adopt_file_pattern(&w.pattern, &home(), since, &skip, &marker, allow_unmarked) else { continue };
            let db = k2_core::db::shared();
            let conn = db.lock();
            if core::claimed_by_other_chats(&conn, &w.project_id, &w.pg).contains(&cid) {
                continue;
            }
            // And once more under the lock the adoption holds.
            if !alive(&w.session) {
                return;
            }
            let out = match w.replaces.as_deref() {
                Some(old) => move_conversation(&conn, &w.project_id, &w.pg, &w.harness, old, &cid),
                None => core::adopt_conversation(&conn, &w.project_id, &w.pg, &w.harness, &cid).map(|_| ()),
            };
            match out {
                Ok(()) => log_debug!("[sidecar] adopted {} conversation {cid} for {}", w.harness, w.address),
                Err(e) => log_debug!("[sidecar] {}: adopting {cid} failed: {e}", w.address),
            }
            return;
        }
    });
}

// ── hook-field@1 ─────────────────────────────────────────────────────

/// An accepted event of a custom program (`k5 hooks emit`) from session
/// `pane`: progress ([`progressed`]), and for `hook-field@1` its
/// conversation, unless that conversation is another chat's.
pub(crate) fn hook_ingested(pane: &str, body: &[u8]) {
    let Some(sid) = k2_core::session::SessionId::parse(pane) else { return };
    progressed(&sid);
    let Some(agent_name) = crate::v2_session_map::agent_name_for_session_id(&sid) else { return };
    let Some(session) = crate::v2_session_map::lookup_by_session_id(&sid) else { return };
    let cwd = session.cwd.as_ref().map(|p| p.to_string_lossy().into_owned());
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        tab_project(&conn, &agent_name, cwd.as_deref())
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
    if core::claimed_by_other_chats(&conn, &project_id, &row.pane_group_id).contains(&cid) {
        log_debug!("[sidecar] {agent_name}: its event names conversation {cid}, which is another chat's; not adopted");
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
/// `Err`: it must not start (its folder isn't trusted, its script changed,
/// its isolation can't be had), and why; nothing of it ran.
pub(crate) fn relaunch(project_id: &str, pane_group_id: &str, saved_args: &[String], session_id: Option<&str>) -> Result<Option<(crate::sidecar_routes::Relaunch, Opening)>, SidecarError> {
    let found = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        core::meta(&conn, project_id, pane_group_id).zip(k2_core::db::schema::WorkspaceTabSession::get(&conn, project_id, pane_group_id).ok().flatten())
    };
    let Some((row_meta, row)) = found else { return Ok(None) };
    let adopt_since = row_meta.adopt_since;
    // Only CLI sidecars: a custom model's tab a person opened keeps its own path.
    if row_meta.created_by.is_none() {
        return Ok(None);
    }
    let Some((custom, model)) = of_tab(project_id, &row.agent_name) else { return Ok(None) };
    let saved = strip_brief(Some(&model), saved_args);
    let mut opening = reopen(&custom, &saved, session_id, adopt_since);
    // A `command-prints@1` one with no id kept: its program prints a new one,
    // as at a start (it was allowed when it was opened).
    if let Some(run) = opening.prints.clone() {
        let Some(ws) = crate::sidecar_routes::workspace_by_id(project_id) else { return Ok(None) };
        let run_dir = row.cwd.clone().filter(|c| !c.trim().is_empty()).unwrap_or(ws.path);
        let program = row.command.clone().unwrap_or_default();
        let env: HashMap<String, String> = model.env.clone().into_iter().collect();
        // The model at the revision its tab saved.
        match print_id(Some(&model), &model.preset_id, &program, &custom, project_id, &run_dir, &env, &run) {
            Ok(sid) => {
                let args = printed_args(&custom, &opening, &sid);
                printed(&mut opening, &sid, args);
            }
            // Its program ran and printed no id: it starts without one.
            Err(e) if e.code == "spawn_failed" => {
                log_debug!("[sidecar] pg={pane_group_id}: no new conversation id ({}); it starts without one", e.hint);
                opening.prints = None;
            }
            // Refused (its folder, its script, its isolation): nothing starts.
            Err(e) => return Err(e),
        }
    }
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
    Ok(Some((crate::sidecar_routes::Relaunch { args: opening.args.clone(), launch_prompt }, opening)))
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
    // Its brief's pointer went with the start only when it started fresh.
    after_spawn(project_id, pane_group_id, &harness, cwd, &address, session, opening, has_brief, has_brief && opening.fresh_reason.is_some());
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

/// Is the tab `agent_name` (running in `cwd`) a CLI sidecar of a custom
/// harness? Its workspace is the one whose tab row it is ([`tab_project`]),
/// so one in its own worktree is one too.
pub(crate) fn is_cli_sidecar_tab(agent_name: &str, cwd: &str) -> bool {
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(project_id) = tab_project(&conn, agent_name, Some(cwd)) else { return false };
        let Ok(Some(row)) = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, agent_name) else { return false };
        if core::meta(&conn, &project_id, &row.pane_group_id).and_then(|m| m.created_by).is_none() {
            return false;
        }
        project_id
    };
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

/// A recovery's wait for its spawn ([`recovering`]), for the call that may
/// spawn it: when it ends without the spawn ([`started`] never ran), the wait
/// goes, so a later start of the tab never takes it up.
pub(crate) struct PendingGuard(String);

impl Drop for PendingGuard {
    fn drop(&mut self) {
        let mut g = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = g.as_mut() {
            m.remove(&self.0);
        }
    }
}

/// [`PendingGuard`] for the tab `agent_name`.
pub(crate) fn pending_guard(agent_name: &str) -> PendingGuard {
    PendingGuard(agent_name.to_string())
}

/// Tests: is a recovery of `agent_name` waiting for its spawn?
#[cfg(test)]
pub(crate) fn pending_for_tests(agent_name: &str) -> bool {
    PENDING.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|m| m.contains_key(agent_name))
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
