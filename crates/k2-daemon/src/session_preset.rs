//! What a session was started from: its agent preset, and for a custom one
//! the model it runs ([`k2_core::models`]).
//!
//! Two presets may run the same program (`npx`, `python3`, a built-in's CLI
//! with other settings), so a live session's program doesn't say which one
//! it is. Both spawn doors record the preset the caller resolved, and
//! whatever is the preset's own (its message keys, its ready rule) is looked
//! up by it.
//!
//! A custom model that takes messages makes its extra tab an agent's
//! ([`Started::starting`]): it has an identity, an address and a Thread, as
//! a tab of a CLI K2 knows by name. Built-in presets have no custom model,
//! so everything here leaves their path as it is.
//!
//! The k2-ptyd meta carries it over a daemon restart ([`META_KEY`]), and the
//! tab's saved row over a wake or a reboot. A session with no record (an explicit command, an older daemon's session)
//! is looked up by its program, as before.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use k2_core::inject_flow::InjectStep;
use k2_core::models::profile::StopKey;
use k2_core::models::{engine, store, CustomModel};
use k2_core::session::SessionId;
use k2_core::workspace::provider_resume::{resolve_injection_profile, InjectionProfile};

use crate::awareness_ws::HandlerResult;
use crate::session_lookup::LiveSession;
use crate::v2_spawn::SpawnRequest;

/// The k2-ptyd meta keys an adopted session's preset is read back from.
pub const META_KEY: &str = "preset_id";
const META_REVISION: &str = "profile_revision";
const META_TURNS: &str = "turn_source";

/// What a session was started from.
#[derive(Debug, Clone, Default)]
pub struct Started {
    pub preset_id: Option<String>,
    /// The custom model as it was then (its profile's revision is kept for
    /// as long as the session runs). `None`: a built-in, or nothing known.
    pub model: Option<Arc<CustomModel>>,
    /// The source its profile says it reports its own turns by, decided
    /// here, once. `None`: the screen and K2's own deliveries say.
    pub turn_source: Option<String>,
    /// The tab's agent mark this start set, put back unless it runs.
    mark: Option<Arc<TabMark>>,
    /// An added model (one with a profile) started here: the wait for its
    /// prompt, once. A preset a person made has none.
    waited: Option<Arc<PromptWait>>,
}

/// A tab's agent mark set by a start that hasn't run yet: put back as it
/// was when the start is refused or fails ([`record_started`] keeps it).
#[derive(Debug)]
struct TabMark {
    agent_name: String,
    before: bool,
    kept: std::sync::atomic::AtomicBool,
}

impl Drop for TabMark {
    fn drop(&mut self) {
        if !self.kept.load(std::sync::atomic::Ordering::SeqCst) {
            engine::set_agent_tab(&self.agent_name, self.before);
        }
    }
}

impl Started {
    fn load(preset_id: Option<&str>, revision: Option<i64>) -> Started {
        let Some(id) = preset_id.map(str::trim).filter(|p| !p.is_empty()) else { return Started::default() };
        let db = k2_core::db::shared();
        let model = match CustomModel::load_at(&db.lock(), id, revision) {
            Ok(m) => m.map(Arc::new),
            Err(e) => {
                k2_core::log_debug!("[session-preset] {id} can't be read: {e}");
                None
            }
        };
        Started { preset_id: Some(id.to_string()), turn_source: model.as_ref().and_then(|m| m.turn_source()).map(str::to_string), model, mark: None, waited: None }
    }

    /// Both spawn doors, before the session's identity is made: what
    /// `agent_name` starts from now. A tab whose custom model takes messages
    /// is an agent from here on (identity, address, Thread), and one that
    /// now starts anything else no longer is. Until the session runs
    /// ([`record_started`]) that is only this start's: a start that is
    /// refused or fails puts the tab back as it was.
    pub fn starting(agent_name: &str, preset_id: Option<&str>) -> Started {
        let mut started = Started::load(preset_id, None);
        // Only an added model has shown a prompt in its test. A preset a person
        // made may run a program that never draws one: its first message goes
        // at once.
        // A shipped profile run as it is was proven the same way, by K5.
        started.waited = started.model.as_ref().filter(|m| m.revision.is_some() || m.is_shipped()).map(|_| Arc::new(PromptWait::default()));
        if k2_core::workspace_session_handles::is_tab_agent_name(agent_name) {
            let before = engine::is_agent_tab(agent_name);
            engine::set_agent_tab(agent_name, started.takes_messages());
            started.mark = Some(Arc::new(TabMark { agent_name: agent_name.to_string(), before, kept: std::sync::atomic::AtomicBool::new(false) }));
        }
        started
    }

    /// Why this start must not run: the script behind the model isn't the
    /// one a person read and allowed.
    pub fn script_changed(&self) -> Option<String> {
        self.model.as_ref()?.script_changed()
    }

    /// The program this start runs, given `program`: for a pinned one, the
    /// daemon's copy of the very bytes a person allowed
    /// ([`k2_core::models::CustomModel::pinned_program`]). `Err`: it must
    /// not start, and why.
    pub fn program_to_run(&self, program: Option<String>) -> Result<Option<String>, String> {
        let Some(model) = self.model.as_ref() else { return Ok(program) };
        // Pinned: the bytes allowed. Installed: its full path, while it still
        // is one; never a name the PATH could find somewhere else.
        let checked = match model.pinned_program()? {
            Some(copy) => Some(copy),
            None => model.installed_program()?,
        };
        Ok(checked.map(|p| p.to_string_lossy().into_owned()).or(program))
    }

    fn takes_messages(&self) -> bool {
        self.model.as_ref().is_some_and(|m| m.takes_messages())
    }

    /// Put the identity brief on the command line: the custom model's own
    /// flag, else what its program takes.
    pub fn add_brief(&self, program: Option<&str>, args: &mut Vec<String>, brief: &str) {
        if self.model.as_ref().is_some_and(|m| m.add_brief(args, &format!("{brief}\n\n{}", how_to_answer()))) {
            return;
        }
        crate::cell_identity::splice_identity_brief(program, args, brief);
    }

    /// `args` with the first message on them, or `None` to type it in.
    pub fn with_first_message(&self, program: &str, args: &[String], prompt: &str) -> Option<Vec<String>> {
        let own = self.model.as_ref().and_then(|m| m.with_first_message(args, prompt));
        own.or_else(|| k2_core::workspace::provider_launch_prompt::append_interactive_prompt(program, args, prompt))
    }

    /// For the k2-ptyd meta, so a restarted daemon knows it too.
    pub fn write_meta(&self, meta: &mut serde_json::Map<String, serde_json::Value>) {
        if let Some(id) = &self.preset_id {
            meta.insert(META_KEY.into(), id.clone().into());
        }
        if let Some(r) = self.model.as_ref().and_then(|m| m.revision) {
            meta.insert(META_REVISION.into(), r.into());
        }
        if let Some(t) = &self.turn_source {
            meta.insert(META_TURNS.into(), t.clone().into());
        }
    }

    /// The session `agent_name` adopted after a daemon restart.
    pub fn adopted(agent_name: &str, meta: &serde_json::Value) -> Started {
        let text = |k: &str| meta.get(k).and_then(serde_json::Value::as_str);
        let mut started = Started::load(text(META_KEY), meta.get(META_REVISION).and_then(serde_json::Value::as_i64));
        started.turn_source = text(META_TURNS).map(str::to_string);
        if started.takes_messages() && k2_core::workspace_session_handles::is_tab_agent_name(agent_name) {
            engine::set_agent_tab(agent_name, true);
        }
        started
    }
}

static STARTED: Mutex<Option<HashMap<SessionId, Started>>> = Mutex::new(None);

/// Record what session `id` started from, once it runs: the tab's agent
/// mark its start set stays.
pub fn record_started(id: SessionId, started: Started) {
    if let Some(m) = &started.mark {
        m.kept.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    if started.preset_id.is_none() {
        return;
    }
    let mut g = STARTED.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(id, started);
}

/// [`record_started`] for a preset as it is now.
pub fn record(id: SessionId, preset: Option<&str>) {
    record_started(id, Started::load(preset, None));
}

fn started(id: &SessionId) -> Option<Started> {
    let g = STARTED.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).cloned())
}

/// The preset session `id` started from, when K2 knows.
pub fn of(id: &SessionId) -> Option<String> {
    started(id)?.preset_id
}

/// The source session `id` reports its own turns by, as its profile
/// declared when it started.
pub fn turn_source(id: &SessionId) -> Option<String> {
    started(id)?.turn_source
}

/// The session ended (`v2_session_map::unregister`).
pub fn forget(id: &SessionId) {
    let mut g = STARTED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
    drop(g);
    if let Some(s) = BRIEF_OFF.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        s.remove(id);
    }
}

/// The custom model `live` runs: the profile it started with, under this
/// server's settings as they are now (a person's change to its keys counts
/// at once). A preset removed since: as it started.
fn model_of(live: &LiveSession) -> Option<Arc<CustomModel>> {
    let started = started(&live.session_id())?;
    let was = started.model?;
    let db = k2_core::db::shared();
    let now = CustomModel::load_at(&db.lock(), &was.preset_id, was.revision);
    match now {
        // Its preset was given another command since: the session still runs
        // the old one, by the profile it started with.
        Ok(Some(m)) if was.revision.is_some() && m.revision.is_none() => Some(was),
        Ok(Some(m)) => Some(Arc::new(m)),
        Ok(None) => Some(was),
        Err(e) => {
            k2_core::log_debug!("[session-preset] {} can't be read ({e}); using it as it started", was.preset_id);
            Some(was)
        }
    }
}

/// The keys that send a message to `live`: its own model's when it is a
/// custom one, else its program's.
pub fn message_keys(live: &LiveSession) -> Result<Vec<InjectStep>, String> {
    let program = live.command();
    match model_of(live) {
        Some(m) => Ok(m.message_keys(program.as_deref())),
        None => k2_core::db_ops::resolve_inject_flow_for_program(program.as_deref()),
    }
}

/// When `live` (running `provider`, `""` for one K2 doesn't know) is ready
/// to be typed into: what its own model declares when it is a custom one,
/// else the provider's.
pub fn ready_profile(live: &LiveSession, provider: &str) -> InjectionProfile {
    let declared = model_of(live).and_then(|m| m.readiness());
    resolve_injection_profile(declared.as_deref(), provider)
}

/// The longest a first message waits for an added model's prompt.
pub(crate) const FIRST_PROMPT_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// Where the wait for a just-started model's prompt is. One waits; every
/// other message waits for that one, without holding anything, and goes
/// after it.
#[derive(Debug, Default)]
pub(crate) struct PromptWait {
    state: Mutex<Waiting>,
    done: std::sync::Condvar,
}

#[derive(Debug, Default)]
enum Waiting {
    #[default]
    Before,
    /// Somebody is waiting, on this thread.
    By(std::thread::Thread),
    Done,
}

/// The wait taken: done, and the others told, when this is dropped.
#[derive(Debug)]
pub(crate) struct Waited(Arc<PromptWait>);

impl Drop for Waited {
    fn drop(&mut self) {
        *self.0.state.lock().unwrap_or_else(|p| p.into_inner()) = Waiting::Done;
        self.0.done.notify_all();
    }
}

impl PromptWait {
    /// The wait, when nobody has taken it yet: `Some` makes this thread
    /// the one that waits. Somebody else waiting: theirs ends first, up to
    /// `limit` (what is open then is for the gates after it).
    fn take(self: &Arc<Self>, limit: std::time::Duration) -> Option<Waited> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let (mut state, _) = self
            .done
            .wait_timeout_while(state, limit, |s| matches!(s, Waiting::By(t) if t.id() != std::thread::current().id()))
            .unwrap_or_else(|p| p.into_inner());
        match *state {
            Waiting::Before => {
                *state = Waiting::By(std::thread::current());
                Some(Waited(self.clone()))
            }
            Waiting::By(_) | Waiting::Done => None,
        }
    }
}

/// A wake's own wait for the prompt of the just-started session `id` begins
/// now, by the same rule: every other message goes after this one has
/// been typed, while the wait it returns is held. When it began.
///
/// A brief that came off a cmd.exe line goes in first, so this waits
/// for it before taking the prompt wait, as [`wait_for_start`] does. Every
/// path takes the brief's wait before the prompt's: the brief's own typing
/// takes the prompt wait too, and a wake holding it while it waited for
/// the brief held both up until the prompt wait's limit.
pub(crate) fn waiting_from(id: &SessionId) -> (std::time::Instant, Option<Waited>) {
    wait_for_brief(id);
    let waited = started(id).and_then(|s| s.waited).and_then(|w| w.take(FIRST_PROMPT_LIMIT));
    (std::time::Instant::now(), waited)
}

/// `then`, once `live` can read ([`wait_for_start`]): what is typed next
/// comes after the wait.
pub(crate) fn after_start<T>(live: &LiveSession, then: impl FnOnce() -> T) -> T {
    wait_for_start(live);
    then()
}

/// Before anything is typed into `live`: the first message to an added model
/// that was just started waits for its prompt, as its test did. Typed
/// earlier it is lost: the program isn't reading yet, and for a program K2
/// doesn't know nothing notices that. Once per start, and never for a
/// built-in or a preset with no profile. What is open when the wait ends is for the gates after it.
pub(crate) fn wait_for_start(live: &LiveSession) {
    // A brief that came off a cmd.exe line goes in first.
    wait_for_brief(&live.session_id());
    let Some(wait) = started(&live.session_id()).and_then(|s| s.waited) else { return };
    let profile = ready_profile(live, "");
    let limit = FIRST_PROMPT_LIMIT.max(profile.post_spawn_settle * 2);
    let Some(_mine) = wait.take(limit) else { return };
    let seen = crate::workspace_msg::wait_for_first_prompt(live, &profile, None, limit);
    if seen != crate::workspace_msg::FirstPrompt::Ready {
        k2_core::log_debug!("[session-preset] session={} showed no prompt ({seen:?}); its first message goes on", live.session_id());
    }
}

// ── a brief typed in before anything else ──────────────────────

/// A session whose brief came off its cmd.exe line: what is typed into it
/// waits until the brief is in.
#[derive(Debug, Default)]
pub(crate) struct BriefGate {
    done: Mutex<bool>,
    cv: std::sync::Condvar,
    by: Mutex<Option<std::thread::Thread>>,
}

/// The thread typing the brief holds this; dropped, the gate opens.
pub(crate) struct Typing(Arc<BriefGate>);

impl BriefGate {
    pub(crate) fn typing(self: &Arc<Self>) -> Typing {
        *self.by.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::thread::current());
        Typing(self.clone())
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        *self.0.done.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.0.cv.notify_all();
        let mut g = BRIEFS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(m) = g.as_mut() {
            m.retain(|_, gate| !Arc::ptr_eq(gate, &self.0));
        }
    }
}

static BRIEFS: Mutex<Option<HashMap<SessionId, Arc<BriefGate>>>> = Mutex::new(None);
static BRIEF_OFF: Mutex<Option<std::collections::HashSet<SessionId>>> = Mutex::new(None);

/// Session `id`'s brief is typed in before anything else: the gate.
pub(crate) fn brief_first(id: &SessionId) -> Arc<BriefGate> {
    let gate = Arc::new(BriefGate::default());
    let mut g = BRIEFS.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(*id, gate.clone());
    gate
}

/// The longest anything waits for a brief to be typed in first.
const BRIEF_LIMIT: std::time::Duration = std::time::Duration::from_secs(90);

fn wait_for_brief(id: &SessionId) {
    let gate = {
        let g = BRIEFS.lock().unwrap_or_else(|p| p.into_inner());
        g.as_ref().and_then(|m| m.get(id).cloned())
    };
    let Some(gate) = gate else { return };
    if gate.by.lock().unwrap_or_else(|p| p.into_inner()).as_ref().is_some_and(|t| t.id() == std::thread::current().id()) {
        return;
    }
    let done = gate.done.lock().unwrap_or_else(|p| p.into_inner());
    let _ = gate.cv.wait_timeout_while(done, BRIEF_LIMIT, |d| !*d);
}

#[cfg(test)]
pub(crate) fn wait_for_brief_for_tests(id: &SessionId) {
    wait_for_brief(id);
}

/// Session `id`'s brief flag came off its line: a custom model is told how
/// to answer on its messages, as one with `message-line@1` is.
pub(crate) fn brief_came_off(id: &SessionId) {
    let mut g = BRIEF_OFF.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(std::collections::HashSet::new).insert(*id);
}

fn brief_is_off(id: &SessionId) -> bool {
    let g = BRIEF_OFF.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().is_some_and(|s| s.contains(id))
}

/// The key that stops a turn of the custom model in `live`: its profile's,
/// else Ctrl+C, which is what most terminal programs stop on.
pub fn stop_key(live: &LiveSession) -> StopKey {
    model_of(live).and_then(|m| m.stop_key()).unwrap_or(StopKey::CtrlC)
}

// ── what a tab's saved row remembers ─────────────────────────────────

/// `v2_session_map::register`, under its DB lock: the tab's row names what
/// it runs now, for a wake, a restart and its address.
pub(crate) fn stamp_row(conn: &rusqlite::Connection, project_id: &str, pane_group_id: &str, id: &SessionId) {
    let row = started(id).and_then(|s| {
        Some(store::TabModel { preset_id: s.preset_id.clone()?, profile_revision: s.model.as_ref().and_then(|m| m.revision), agent: s.takes_messages() })
    });
    if let Err(e) = store::stamp_tab(conn, project_id, pane_group_id, row.as_ref()) {
        k2_core::log_debug!("[session-preset] tab {pane_group_id}: what it runs wasn't saved: {e}");
    }
}

/// The preset the tab `agent_name` in folder `cwd` last ran, from its row.
/// The preset a refresh of tab `agent_name` starts from: the live
/// session's (`live`), else the tab's saved row.
pub(crate) fn preset_for_refresh(live: Option<String>, agent_name: &str, cwd: &str) -> Option<String> {
    live.or_else(|| saved_preset(agent_name, cwd))
}

pub(crate) fn saved_preset(agent_name: &str, cwd: &str) -> Option<String> {
    if !k2_core::workspace_session_handles::is_tab_agent_name(agent_name) {
        return None;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)?;
    saved_tab(&conn, &project_id, agent_name).map(|t| t.preset_id)
}

fn saved_tab(conn: &rusqlite::Connection, project_id: &str, agent_name: &str) -> Option<store::TabModel> {
    match store::tab(conn, project_id, agent_name) {
        Ok(t) => t,
        Err(e) => {
            k2_core::log_debug!("[session-preset] {agent_name}: its saved model can't be read: {e}");
            None
        }
    }
}

/// How a sleeping extra session of a custom preset is started again.
pub(crate) struct Again {
    pub preset_id: String,
    pub model: CustomModel,
    /// The preset's command as it is now. `None`: a CLI K2 knows, which is
    /// resumed from the saved row.
    pub command: Option<(String, Vec<String>)>,
}

/// [`Again`] for the tab row `agent_name` of `project_id`. `Ok(None)`: not a
/// custom preset's tab. `Err`: it was one, and the preset is gone.
pub(crate) fn again(project_id: &str, agent_name: &str) -> Result<Option<Again>, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let Some(tab) = saved_tab(&conn, project_id, agent_name) else { return Ok(None) };
    // A shipped profile run as it is has no preset row: it comes back by
    // its tab's saved row, as a CLI K5 knows does.
    if k2_core::models::shipped::direct_of(&tab.preset_id).is_some() {
        let model = CustomModel::shipped(&tab.preset_id).ok_or_else(|| format!("its model ({}) isn't shipped any more", tab.preset_id))?;
        return Ok(Some(Again { preset_id: tab.preset_id, model, command: None }));
    }
    let row = match k2_core::db::schema::AgentPreset::get(&conn, &tab.preset_id) {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Err(format!("its model ({}) was removed", tab.preset_id)),
        Err(e) => return Err(e.to_string()),
    };
    let Some(model) = CustomModel::load(&conn, &tab.preset_id)? else { return Ok(None) };
    let (program, args) = k2_core::workspace::agent_resolve::parse_command_string(&row.command);
    let known = k2_core::workspace_session_handles::is_harness_command(Some(&program));
    Ok(Some(Again { preset_id: tab.preset_id, model, command: (!known).then_some((program, args)) }))
}

/// The conversation the client shows for `agent_name`: an extra session of a
/// custom model has no id of its own, so it is the one K2 keeps its Thread
/// under.
pub(crate) fn thread_conversation(agent_name: &str) -> Option<String> {
    engine::is_agent_tab(agent_name).then(|| k2_core::workspace_session_handles::normalize_pane_key(agent_name).to_string())
}

/// Does the preset `id` name a custom model that takes messages?
pub(crate) fn preset_takes_messages(id: Option<&str>) -> bool {
    Started::load(id, None).takes_messages()
}

/// May a login below Admin start `program` `args` as the custom preset
/// `preset_id`? Only one an Owner or Admin saved and left on, exactly as
/// its row says: its program by a bare name or a full path (never one a
/// folder the login picks could hold), its arguments and nothing after them.
/// `main_chat`: the workspace's own chat, whose arguments the server builds
/// from the preset (a resume included), so only the program is compared.
/// Never a preset that alone is only a plain login shell: that is a shell,
/// which needs an Admin. Its environment is the row's ([`give_tab`], the
/// main chat's preset); the login's own never reaches it.
pub(crate) fn member_may_start(preset_id: Option<&str>, main_chat: bool, program: Option<&str>, args: &[String], durable_args: Option<&[String]>) -> bool {
    let (Some(id), Some(program)) = (preset_id, program) else { return false };
    let row = match k2_core::db_ops::presets_get(id) {
        Ok(Some(row)) => row,
        Ok(None) => return false,
        Err(e) => {
            k2_core::log_debug!("[session-preset] preset {id} can't be read: {e}");
            return false;
        }
    };
    if row.is_built_in != 0 || row.enabled == 0 {
        return false;
    }
    let (its_program, its_args) = k2_core::workspace::agent_resolve::parse_command_string(&row.command);
    let its_env: HashMap<String, String> =
        k2_core::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id).unwrap_or_default().into_iter().collect();
    if !k2_core::cli_folder_trust::needs_gate(Some(&its_program), &its_args, &its_env) {
        return false;
    }
    let named = |p: &str| !(p.contains('/') || p.contains('\\')) || std::path::Path::new(p).is_absolute();
    let as_saved = main_chat || (args == its_args && durable_args.is_none_or(|d| d == its_args));
    program == its_program && named(program) && as_saved
}

/// May a login below Admin give an agent it hires the preset `named` (its id,
/// or its command's word)? One whose program it may start itself
/// ([`crate::session_origin::member_may_start`]), or a custom one
/// ([`member_may_start`]).
pub(crate) fn member_may_pick(named: &str) -> bool {
    let rows = match k2_core::db_ops::presets_list() {
        Ok(rows) => rows,
        Err(e) => {
            k2_core::log_debug!("[session-preset] presets can't be read: {e}");
            return false;
        }
    };
    let program = |command: &str| k2_core::workspace::agent_resolve::parse_command_string(command).0;
    let by_id = rows.iter().any(|r| r.id == named);
    let mut its = rows.iter().filter(|r| if by_id { r.id == named } else { program(&r.command) == named }).peekable();
    its.peek().is_some()
        && its.all(|r| {
            let program = program(&r.command);
            crate::session_origin::member_may_start(Some(&program), false) || member_may_start(Some(&r.id), true, Some(&program), &[], None)
        })
}

/// The model's own settings folders (`profile.reads`) a fenced
/// session of it reads, read-only: only when the very revision it runs is
/// approved, names folders of its own, and was approved by the Owner, which
/// is checked against the login store now (any `reads` takes the Owner,
/// [`k2_core::models::review::owners`]): an Owner login since removed,
/// disabled or made an Admin opens nothing any more. A shipped profile run
/// as it is, a preset with no profile, and anything that can't be read:
/// none.
pub(crate) fn owner_approved_reads(started: &Started) -> Vec<std::path::PathBuf> {
    let Some(m) = started.model.as_ref() else { return Vec::new() };
    let (Some(p), Some(revision)) = (m.profile(), m.revision) else { return Vec::new() };
    if m.is_shipped() {
        return Vec::new();
    }
    let stored = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::get(&conn, &p.id, revision)
    };
    let stored = match stored {
        Ok(Some(s)) => s,
        Ok(None) => return Vec::new(),
        Err(e) => {
            k2_core::log_debug!("[session-preset] model {} revision {revision} can't be read: {e}", p.id);
            return Vec::new();
        }
    };
    if stored.state != store::State::Approved || !approved_by_an_owner_now(stored.approved_by.as_deref()) {
        return Vec::new();
    }
    // The folders of the file the Owner allowed, as it is stored.
    let Ok(checked) = k2_core::models::parse(&stored.text) else { return Vec::new() };
    let Some(home) = k2_core::paths::home_dir() else { return Vec::new() };
    checked.profile.reads.iter().filter_map(|r| r.strip_prefix("~/")).map(|r| home.join(r)).collect()
}

/// Is `by` (a model approval's `approved_by`) the Owner now: the owner
/// token, or a login that is there, not disabled and an Owner. Anything the
/// store can't tell is a no.
pub(crate) fn approved_by_an_owner_now(by: Option<&str>) -> bool {
    match by {
        Some("owner") => true,
        Some(by) => by.strip_prefix("login:").is_some_and(|user| {
            matches!(k2_core::connect_users::login_rights(user), Ok(Some(r)) if r.role == k2_core::connect_users::Role::Owner)
        }),
        None => false,
    }
}

/// How an added model answers, said once at its start where its profile
/// names a flag for that: nothing else on its side knows. A model test says
/// the same words, so what it proves is what a session gets.
pub(crate) fn how_to_answer() -> String {
    format!(
        "People and agents write to you in Threads, and nobody sees this terminal. A message with [thread:NAME] at its start is from the Thread NAME: do what it asks, then answer by running this command in the shell, with your answer between the quotes: {} thread NAME \"your answer\"",
        k2_core::brand::CLI_NAME
    )
}

// ── telling a model how to answer ────────────────────────────────────

/// A Thread message as a custom model gets it. One whose profile names no
/// way to be told at its start is told on the message itself, on the same
/// line, until it has answered in that Thread once. Every other agent gets
/// `payload` as it is.
///
/// `addr`: the Thread it answers in. `target`: whose session takes it.
pub(crate) fn with_answer_line(addr: &str, target: &str, payload: &str) -> String {
    // A model whose brief flag came off its cmd.exe line is told on
    // its messages too.
    let told = custom_model_at(target).is_some_and(|m| m.told_by_message_line() || (m.takes_messages() && live_at(target).is_some_and(|id| brief_is_off(&id))));
    if !told || has_answered(addr) {
        return payload.to_string();
    }
    format!("{payload} (Answer by running: {} thread {addr} \"…\". Nobody sees this terminal.)", k2_core::brand::CLI_NAME)
}

/// The custom model that runs (or would be started) at an agent's address.
fn custom_model_at(addr: &str) -> Option<CustomModel> {
    use crate::workspace_msg::MsgTarget;
    match crate::workspace_msg::resolve_msg_target(addr)? {
        MsgTarget::WorkspaceCanonical { path } => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let preset = k2_core::workspace::agent_resolve::resolve_agent_command(&conn, &path).preset_id?;
            CustomModel::load(&conn, &preset).ok().flatten()
        }
        MsgTarget::Sidecar { path, conversation_key, .. } => {
            let project_id = crate::agent_runtime_choice::id_of_path(&path)?;
            let row = crate::workspace_msg::tab_row_for_conversation(&project_id, &conversation_key)?;
            let db = k2_core::db::shared();
            let conn = db.lock();
            let tab = saved_tab(&conn, &project_id, &row.agent_name)?;
            CustomModel::load_at(&conn, &tab.preset_id, tab.profile_revision).ok().flatten()
        }
        _ => None,
    }
}

/// The live session at an agent's address.
fn live_at(addr: &str) -> Option<SessionId> {
    use crate::workspace_msg::MsgTarget;
    let agent = match crate::workspace_msg::resolve_msg_target(addr)? {
        MsgTarget::WorkspaceCanonical { path } => crate::agent_runtime_choice::id_of_path(&path)?,
        MsgTarget::Sidecar { path, conversation_key, .. } => {
            let project_id = crate::agent_runtime_choice::id_of_path(&path)?;
            crate::workspace_msg::tab_row_for_conversation(&project_id, &conversation_key)?.agent_name
        }
        _ => return None,
    };
    crate::v2_session_map::lookup_by_agent_name(&agent).map(|s| s.session_id)
}

/// How far back an answer is looked for.
const ANSWER_SCAN: usize = 200;

/// Has the agent at `addr` posted in its own Thread?
fn has_answered(addr: &str) -> bool {
    let Some(conversation) = crate::overlay_routes::resolve_login_addr(addr) else { return false };
    match k2_core::overlay::read_thread_page(&conversation, None, None, ANSWER_SCAN) {
        Ok(page) => page.items.iter().any(|i| i.doc.author.as_ref().is_some_and(|a| a.is_agent())),
        Err(e) => {
            k2_core::log_debug!("[session-preset] {addr}: its Thread can't be read ({e}); saying how to answer again");
            false
        }
    }
}

/// `code` of the refusal when a tab names a preset that isn't here any more.
pub const PRESET_GONE: &str = "preset_gone";

/// `code` of the refusal when a model's script changed since it was allowed.
pub const SCRIPT_CHANGED: &str = "model_script_changed";

pub(crate) fn script_changed_words(why: &str) -> String {
    format!("{why}, so it wasn't started. An agent asks for it again with {} model add, and the owner reads it again.", k2_core::brand::CLI_NAME)
}

pub(crate) fn script_changed_refusal(why: &str) -> HandlerResult {
    HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({ "error": SCRIPT_CHANGED, "message": script_changed_words(why) }).to_string(),
    }
}

fn gone(id: &str) -> HandlerResult {
    HandlerResult {
        status: "409 Conflict",
        body: serde_json::json!({
            "error": PRESET_GONE,
            "message": "This model was removed from this server, so nothing was started. Choose another one.",
            "preset": id,
        })
        .to_string(),
    }
}

/// A person opens a tab from a preset ([`SpawnRequest::preset_id`]): give
/// the start what that preset's row says. This is the one place a preset's
/// environment enters a tab.
///
/// A custom preset's row decides, not the client's copy of it: a command
/// that isn't the row's any more is replaced by the row's. Arguments a
/// client added after the preset's own (a resume, a prompt) stay. The row's
/// environment is an Owner's or Admin's, as it is in the workspace's main chat: it reaches the
/// program whoever opened the tab, and its `k2v://` references resolve,
/// unless an agent made the request. A value the request itself sets wins.
///
/// A login below Admin gets a preset only when it is on and the start is the
/// preset exactly as saved, its program and every argument
/// ([`member_may_take`]); otherwise nothing of the preset is attached, and
/// the start is judged as a plain command (`v2_spawn`'s Member rule).
///
/// A start that carries a preset is always judged by the folder-trust gate
/// as a preset's, never as a person's own shell tab, whatever its program
/// (`v2_spawn`, `folder_trust::judge_as_preset`).
///
/// With no command the tab reattaches or comes back by its saved row, so the
/// preset is left out.
pub(crate) fn give_tab(req: &mut SpawnRequest) -> Result<(), HandlerResult> {
    let id = req.preset_id.take().map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    let Some(asked) = req.command.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string) else { return Ok(()) };
    let Some(id) = id else {
        give_saved(req, &asked);
        return Ok(());
    };
    let row = match k2_core::db_ops::presets_get(&id) {
        Ok(Some(row)) => row,
        Ok(None) => return Err(gone(&id)),
        Err(e) => {
            return Err(HandlerResult {
                status: "500 Internal Server Error",
                body: serde_json::json!({ "error": format!("the model {id} can't be read: {e}") }).to_string(),
            })
        }
    };
    let (program, args) = k2_core::workspace::agent_resolve::parse_command_string(&row.command);
    if req.opened_by_member && !member_may_take(&row, &asked, req.args.as_deref().unwrap_or(&[])) {
        k2_core::log_debug!("[session-preset] {}: preset {id} isn't on, or isn't started as saved; a Member's start gets nothing of it", req.agent_name);
        return Ok(());
    }
    if row.is_built_in != 0 {
        // A built-in starts exactly as the client asks; only the
        // environment a person gave it is added, to its own program.
        if asked == program {
            attach(req, id, &row);
        }
        return Ok(());
    }
    let same = asked == program && req.args.as_deref().unwrap_or(&[]).starts_with(&args);
    if !same {
        k2_core::log_debug!("[session-preset] {}: the client's copy of preset {id} is old; starting it as it is now", req.agent_name);
        req.command = Some(program);
        req.args = Some(args);
    }
    attach(req, id, &row);
    Ok(())
}

/// Is `program` `args` the preset `row` exactly as saved, and is it on? What
/// a login below Admin may take from a preset.
pub(crate) fn member_may_take(row: &k2_core::db::schema::AgentPreset, program: &str, args: &[String]) -> bool {
    let (its_program, its_args) = k2_core::workspace::agent_resolve::parse_command_string(&row.command);
    row.enabled != 0 && program == its_program && args == its_args
}

/// The preset `id` for this start, with its environment.
fn attach(req: &mut SpawnRequest, id: String, row: &k2_core::db::schema::AgentPreset) {
    req.preset_id = Some(id);
    set_env(req, row);
}

/// A client reopens a tab with its command and doesn't say which preset it
/// was (an older one, or a window that only knows the running program). The
/// tab's saved row knows: the same program gets that preset again, by the
/// same rules as [`give_tab`].
fn give_saved(req: &mut SpawnRequest, asked: &str) {
    let Some(id) = saved_preset(&req.agent_name, &req.cwd) else { return };
    match k2_core::db_ops::presets_get(&id) {
        Ok(Some(row)) if k2_core::workspace::agent_resolve::parse_command_string(&row.command).0 == asked => {
            if req.opened_by_member && !member_may_take(&row, asked, req.args.as_deref().unwrap_or(&[])) {
                return;
            }
            attach(req, id, &row);
        }
        Ok(_) => {}
        Err(e) => k2_core::log_debug!("[session-preset] {}: preset {id} can't be read: {e}", req.agent_name),
    }
}

/// A tab that comes back by its saved row (its command was left out): the
/// preset it was started from, with its environment. A Member's gets it only
/// when `program` `args` are that preset as saved.
pub(crate) fn give_recovered(req: &mut SpawnRequest, program: &str, args: &[String]) {
    let Some(id) = saved_preset(&req.agent_name, &req.cwd) else { return };
    // A shipped profile run as it is has no preset row: its own
    // environment always comes back with it.
    if k2_core::models::shipped::direct_of(&id).is_some() {
        req.preset_id = Some(id);
        keep_env(req);
        return;
    }
    if req.opened_by_member {
        match k2_core::db_ops::presets_get(&id) {
            Ok(Some(row)) if member_may_take(&row, program, args) => {}
            _ => return,
        }
    }
    req.preset_id = Some(id);
    keep_env(req);
}

/// The environment of the preset a tab already started from, for the start
/// that replaces it (a refresh). A preset that is gone gives none.
pub(crate) fn keep_env(req: &mut SpawnRequest) {
    let Some(id) = req.preset_id.clone() else { return };
    // A shipped profile run as it is (`shipped:<id>`) has no
    // preset row, and its environment is what keeps it asking (goose's
    // GOOSE_MODE=approve). Its profile's own environment, never its
    // skip-approvals one, and none of it a person's.
    if k2_core::models::shipped::direct_of(&id).is_some() {
        match CustomModel::shipped(&id) {
            Some(m) => {
                let env = req.env.get_or_insert_with(HashMap::new);
                for (k, v) in &m.env {
                    // A name in another case (Windows reads goose_mode as
                    // GOOSE_MODE) never stays beside the profile's.
                    env.retain(|ek, _| !ek.eq_ignore_ascii_case(k));
                    env.insert(k.clone(), v.clone());
                }
                req.preset_env = Some(m.env.clone().into_iter().collect());
            }
            None => k2_core::log_debug!("[session-preset] {}: {id} isn't shipped any more; no environment from it", req.agent_name),
        }
        return;
    }
    match k2_core::db_ops::presets_get(&id) {
        Ok(Some(row)) => set_env(req, &row),
        Ok(None) => k2_core::log_debug!("[session-preset] {}: preset {id} is gone; no environment from it", req.agent_name),
        Err(e) => k2_core::log_debug!("[session-preset] {}: preset {id} can't be read ({e}); no environment from it", req.agent_name),
    }
}

/// `code` of the answer for a tab whose custom model isn't running any more.
pub const MODEL_TAB_ENDED: &str = "model_tab_ended";

/// The answer for a `tab-*` that is reopened with no command and has nothing
/// live, when its saved row says it ran a custom preset. `None`: no such
/// row, or a program that is nobody's custom preset (a plain shell, a
/// built-in, a one-off command), which keep today's path.
///
/// With exactly one preset behind the saved launch the answer carries what
/// starts it again (`start`: the body fields for a new spawn under the same
/// tab). Two presets with the same command line can't be told apart here,
/// so none is guessed.
pub(crate) fn ended_tab(agent_name: &str, cwd: &str) -> Option<HandlerResult> {
    use k2_core::workspace_session_handles::{is_harness_command, is_tab_agent_name};
    if !is_tab_agent_name(agent_name) {
        return None;
    }
    let (program, args, saved) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, cwd)?;
        let row = k2_core::db::schema::WorkspaceTabSession::get_by_agent_name(&conn, &project_id, agent_name).ok().flatten()?;
        let program = row.command.filter(|c| !c.trim().is_empty())?;
        let args: Vec<String> = row.args_json.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        (program, args, saved_tab(&conn, &project_id, agent_name))
    };
    if is_harness_command(Some(&program)) {
        return None;
    }
    let presets = match k2_core::db_ops::presets_list() {
        Ok(p) => p,
        Err(e) => {
            k2_core::log_debug!("[session-preset] {agent_name}: the presets can't be read: {e}");
            return None;
        }
    };
    // The row names its preset; a row from before it did is matched by its
    // whole command line.
    let ran: Vec<_> = presets
        .into_iter()
        .filter(|p| p.is_built_in == 0)
        .filter(|p| match &saved {
            Some(tab) => p.id == tab.preset_id,
            None => k2_core::workspace::agent_resolve::parse_command_string(&p.command) == (program.clone(), args.clone()),
        })
        .collect();
    if ran.is_empty() && !saved.is_some_and(|tab| tab.agent) {
        return None;
    }
    let name = ran.first().map(|p| p.label.clone());
    let mut body = serde_json::json!({ "error": MODEL_TAB_ENDED, "agent_name": agent_name, "model": name });
    let gone = format!("{} isn't running any more, and {} can't bring this chat back", name.as_deref().unwrap_or("This model"), k2_core::brand::PRODUCT_NAME);
    match ran.as_slice() {
        [one] => {
            body["message"] = format!("{gone}. Start a new one here, or close this tab.").into();
            let (program, args) = k2_core::workspace::agent_resolve::parse_command_string(&one.command);
            body["start"] = serde_json::json!({ "preset_id": one.id, "command": program, "args": args });
        }
        [] => body["message"] = "This tab's model was removed from this server, so it can't start again. Choose another model, and close this tab.".into(),
        _ => body["message"] = format!("{gone}. Open it again from the + menu, and close this tab.").into(),
    }
    k2_core::log_debug!("[session-preset] {agent_name}: its model isn't running; nothing started in its place");
    Some(HandlerResult { status: "409 Conflict", body: body.to_string() })
}

/// The part of `env` that is a person's for a start of preset `preset_id`:
/// what its row's own environment sets, never what a custom model's profile
/// adds under it. No preset: all of it. A preset that can't be read: none.
pub(crate) fn persons_part(preset_id: Option<&str>, env: HashMap<String, String>) -> HashMap<String, String> {
    let Some(id) = preset_id else { return env };
    let own = match k2_core::db_ops::presets_get(id) {
        Ok(Some(row)) => k2_core::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id).unwrap_or_default(),
        Ok(None) => return HashMap::new(),
        Err(e) => {
            k2_core::log_debug!("[session-preset] preset {id} can't be read ({e}); none of its environment counts as a person's");
            return HashMap::new();
        }
    };
    env.into_iter().filter(|(k, v)| own.get(k) == Some(v)).collect()
}

/// The row's own environment, read by the one parser every start uses
/// (`agent_resolve::preset_env`), counts as the person's who saved it; a
/// profile's under it doesn't (a profile can come from anywhere, and names
/// nothing a start counts as a person's: `models::profile`). Values are
/// never logged.
fn set_env(req: &mut SpawnRequest, row: &k2_core::db::schema::AgentPreset) {
    let own = k2_core::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id);
    let (env, _) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        engine::start_facts(&conn, &row.id, own.clone(), None)
    };
    let Some(env) = env else { return };
    let preset: HashMap<String, String> = env.into_iter().collect();
    let persons = (!crate::agent_runtime_choice::by_agent_now()).then(|| own.unwrap_or_default());
    let env = req.env.get_or_insert_with(HashMap::new);
    for (k, v) in &preset {
        if env.contains_key(k) {
            continue;
        }
        env.insert(k.clone(), v.clone());
        if persons.as_ref().is_some_and(|o| o.get(k) == Some(v)) {
            req.owner_env.insert(k.clone(), v.clone());
        }
    }
    req.preset_env = Some(preset);
}

#[cfg(test)]
#[path = "session_preset_tests.rs"]
mod tests;
