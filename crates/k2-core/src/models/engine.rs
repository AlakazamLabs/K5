//! What K2 does with a custom model: what it adds to the program's start,
//! when it may be typed into, the keys that send a message and stop a turn,
//! and what the person can expect of it ([`Level`]).
//!
//! Everything here is for **custom** presets. A built-in has no
//! [`CustomModel`] ([`CustomModel::load`] answers `None`), so a caller that
//! asks here first leaves the built-ins' path exactly as it is. A custom
//! preset that runs a CLI K2 knows (`claude` with another address) keeps
//! that CLI's own brief, first message and resume; only its environment,
//! keys and ready rule are the preset's.

use std::collections::{BTreeMap, HashSet};
use std::sync::RwLock;

use rusqlite::{params, Connection};

use super::profile::{Brief, Checked, FirstMessage, Part, Profile, Ready, StopKey};
use super::store::{self, State};
use crate::db::schema::AgentPreset;
use crate::inject_flow::{own_flow_or_default, InjectStep};
use crate::workspace_session_handles::is_harness_command;

/// What a person gets from a model. The number is only K2's order; people
/// see [`Level::label`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Terminal,
    Threads,
    ThreadsAndStatus,
    Full,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Terminal => "Terminal only",
            Level::Threads => "Threads",
            Level::ThreadsAndStatus => "Threads and status",
            Level::Full => "Full",
        }
    }

    /// The most a profile's parts can give on this K2.
    pub fn of_parts(p: &Profile) -> Level {
        if p.message.as_ref().and_then(Part::here).is_none() {
            return Level::Terminal;
        }
        if p.turn_source().is_none() {
            return Level::Threads;
        }
        match &p.conversation {
            Some(c) if c.id.here().is_some() => Level::Full,
            _ => Level::ThreadsAndStatus,
        }
    }
}

/// What a test writes about a revision (`model_profiles.tested`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Tested {
    pub level: Level,
    /// Everything the profile says it can do, and this K2 can check, works.
    #[serde(default)]
    pub works: bool,
    /// When it ended (unix seconds).
    #[serde(default)]
    pub at: i64,
    /// What was checked, in the words the person who approves it reads.
    #[serde(default)]
    pub lines: Vec<TestedLine>,
    /// The SHA-256 of the program file the test started: its result counts
    /// for that file only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program_sha256: Option<String>,
    /// It answered rightly, but only in its terminal: good to chat with
    /// there, when a person wants just that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat_only: bool,
}

/// One thing a test checked. What this K2 can't check has no line: it would
/// read as a failure.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TestedLine {
    /// "It starts", "It answers in a Thread".
    pub what: String,
    pub result: TestResult,
    pub text: String,
    /// The setting to try, when it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub try_this: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestResult {
    Works,
    Fails,
}

/// A custom preset as a session runs it.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomModel {
    pub preset_id: String,
    pub name: String,
    /// The profile's revision; `None`: the preset has no profile.
    pub revision: Option<i64>,
    /// What a person is told: what its parts give, no more than its last
    /// test proved. Before any test that is [`Level::Threads`] at most.
    pub level: Level,
    /// What its parts could give once a test proves them.
    pub could_be: Level,
    /// The profile's environment with this server's own values over it.
    /// Never logged.
    pub env: BTreeMap<String, String>,
    /// Why its profile can't be used, when it can't: the program then runs
    /// as a plain terminal, never as another model.
    pub broken: Option<String>,
    profile: Option<Profile>,
    readiness: Option<String>,
    keys: Option<String>,
    program: String,
    /// A profile K2 ships, run as it is (`shipped:<id>`, open-ended
    /// sidecars): no preset row of its own, and only ever a program a
    /// system package installed.
    shipped: bool,
}

impl CustomModel {
    /// A profile no preset runs yet, as a test starts it.
    pub fn of_profile(profile: Profile) -> CustomModel {
        let could_be = Level::of_parts(&profile);
        CustomModel {
            preset_id: profile.id.clone(),
            name: profile.name.clone(),
            revision: None,
            level: could_be,
            could_be,
            env: profile.launch.env.clone(),
            broken: None,
            program: profile.find[0].clone(),
            profile: Some(profile),
            readiness: None,
            keys: None,
            shipped: false,
        }
    }

    /// A profile K2 ships, run as it is: `preset_id` is
    /// `shipped:<id>` ([`super::shipped::direct_id`]). `None`: no such
    /// shipped profile, or one that is a terminal only.
    pub fn shipped(preset_id: &str) -> Option<CustomModel> {
        let id = super::shipped::direct_of(preset_id)?;
        let s = super::shipped::all().into_iter().find(|s| s.id == id && s.agent)?;
        let checked = match super::parse(&s.file(&s.id).to_string()) {
            Ok(c) => c,
            Err(p) => {
                crate::log_debug!("[models] shipped {id} doesn't read: {p:?}");
                return None;
            }
        };
        let mut m = CustomModel::of_profile(checked.profile);
        m.preset_id = preset_id.to_string();
        m.shipped = true;
        Some(m)
    }

    /// The profile it runs by, when it has one.
    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_ref()
    }

    /// A shipped profile run as it is ([`CustomModel::shipped`]).
    pub fn is_shipped(&self) -> bool {
        self.shipped
    }

    /// Why it must not start: the script a person read and allowed isn't
    /// the one on disk any more. Checked at every start.
    pub fn script_changed(&self) -> Option<String> {
        self.pinned_program().err()
    }

    /// What starts when the program isn't pinned: its full path, and only
    /// while it is still an installed program (rule (a) of
    /// [`super::review`]), checked at every start. `Ok(None)`: no profile
    /// (a preset from before), or a pinned one ([`Self::pinned_program`]).
    pub fn installed_program(&self) -> Result<Option<std::path::PathBuf>, String> {
        let Some(p) = self.profile.as_ref() else { return Ok(None) };
        if p.sha256.is_some() {
            return Ok(None);
        }
        if self.shipped {
            // Found by its names, and started only while a system package
            // installed it; a copy a login could change needs a
            // person's yes (`model add`).
            let found = p.find.iter().find_map(|f| crate::sidecar::resolve_binary(f)).ok_or_else(|| format!("{} is not installed on this computer", self.name))?;
            super::review::still_installed(&found).map_err(|why| format!("{why}; add it as your own model to run it from there"))?;
            return Ok(Some(found));
        }
        let file = std::path::PathBuf::from(&p.find[0]);
        if !file.is_absolute() {
            return Err(format!("{} names its program without its full path, so what starts can't be checked: ask for the model again", self.name));
        }
        super::review::still_installed(&file).map_err(|why| format!("{why}; ask for {} again", self.name))?;
        Ok(Some(file))
    }

    /// What starts when the program is pinned: a copy of the very bytes a
    /// person allowed, in a folder agents only read and run from
    /// (`<product home>/bin/.models/<sha256>/<its name>`, from
    /// [`crate::paths::k2_home`], 0700; fenced agents reach
    /// its `bin` read-only, so it starts for them too). The file is read
    /// once and its bytes are what is checked and copied, so a change
    /// after the check never runs. `Ok(None)`: not pinned, the program
    /// starts where it is. `Err`: it changed, or can't be read.
    pub fn pinned_program(&self) -> Result<Option<std::path::PathBuf>, String> {
        let Some(p) = self.profile.as_ref() else { return Ok(None) };
        let Some(want) = p.sha256.as_deref() else { return Ok(None) };
        let file = &p.find[0];
        if p.in_place {
            // A package's program starts where it is, as it was allowed.
            return match file_sha256(std::path::Path::new(file)) {
                Ok(have) if have == want => Ok(Some(std::path::PathBuf::from(file))),
                Ok(_) => Err(format!("{file} changed since {} was allowed", self.name)),
                Err(e) => Err(format!("{file} can't be read: {e}")),
            };
        }
        match pinned_copy(std::path::Path::new(file), want, &crate::paths::k2_home().join("bin").join(".models")) {
            Ok(copy) => Ok(Some(copy)),
            Err(Pin::Changed) => Err(format!("{file} changed since {} was allowed", self.name)),
            Err(Pin::Unreadable(e)) => Err(format!("{file} can't be read: {e}")),
        }
    }

    /// The custom preset `preset_id` as it is now. `None`: a built-in, or
    /// no such preset.
    pub fn load(conn: &Connection, preset_id: &str) -> Result<Option<CustomModel>, String> {
        CustomModel::load_at(conn, preset_id, None)
    }

    /// [`CustomModel::load`] at the revision a running session started with.
    pub fn load_at(conn: &Connection, preset_id: &str, revision: Option<i64>) -> Result<Option<CustomModel>, String> {
        if super::shipped::direct_of(preset_id).is_some() {
            return Ok(CustomModel::shipped(preset_id));
        }
        match AgentPreset::get(conn, preset_id) {
            Ok(row) => CustomModel::of_row(conn, row, revision),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn of_row(conn: &Connection, row: AgentPreset, revision: Option<i64>) -> Result<Option<CustomModel>, String> {
        if row.is_built_in != 0 {
            return Ok(None);
        }
        let (program, _) = crate::workspace::agent_resolve::parse_command_string(&row.command);
        let mut env = BTreeMap::new();
        let (mut profile, mut levels, mut broken) = (None, None, None);
        let revision = match (&row.profile_id, revision.or(row.profile_revision)) {
            (Some(id), Some(revision)) => {
                match read_profile(conn, id, revision) {
                    Ok((p, tested)) => {
                        let parts = Level::of_parts(&p);
                        levels = Some((parts.min(tested.map_or(Level::Threads, |t| t.level)), parts));
                        env.extend(p.launch.env.clone());
                        profile = Some(p);
                    }
                    Err(why) => {
                        crate::log_debug!("[models] preset {}: profile {id} revision {revision}: {why}", row.id);
                        levels = Some((Level::Terminal, Level::Terminal));
                        broken = Some(why);
                    }
                }
                Some(revision)
            }
            _ => None,
        };
        if let Some(own) = crate::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id) {
            env.extend(own);
        }
        let (level, could_be) = match levels {
            Some(l) => l,
            None => {
                let l = made_up_level(conn, &row)?;
                (l, l)
            }
        };
        Ok(Some(CustomModel {
            preset_id: row.id,
            name: row.label,
            revision,
            level,
            could_be,
            env,
            broken,
            profile,
            readiness: row.readiness,
            keys: row.inject_flow,
            program,
            shipped: false,
        }))
    }

    /// It takes messages: it has a Thread, an address and a message box.
    pub fn takes_messages(&self) -> bool {
        self.level >= Level::Threads
    }

    /// The profile's parts that shape the program's own command line, unless
    /// the program is a CLI K2 knows: that one keeps its own.
    fn shaping(&self) -> Option<&Profile> {
        self.profile.as_ref().filter(|_| !is_harness_command(Some(&self.program)))
    }

    /// `args` with the first message on the command line. `None`: type it
    /// in once the program is ready.
    pub fn with_first_message(&self, args: &[String], message: &str) -> Option<Vec<String>> {
        let how = self.shaping()?.launch.first_message.as_ref()?.here()?;
        let message = message.trim();
        // The same room on a command line as a built-in's first message.
        if message.is_empty() || message.len() > crate::workspace::provider_launch_prompt::LAUNCH_PROMPT_SOFT_MAX_BYTES {
            return None;
        }
        let mut out = args.to_vec();
        match how {
            FirstMessage::Typed => return None,
            // It would read as a flag.
            FirstMessage::LastArgument if message.starts_with('-') => return None,
            FirstMessage::LastArgument => {}
            FirstMessage::Flag(f) => out.push(f.clone()),
        }
        out.push(message.to_string());
        Some(out)
    }

    /// Add the identity brief, when the profile names a flag for it.
    pub fn add_brief(&self, args: &mut Vec<String>, brief: &str) -> bool {
        match self.shaping().and_then(|p| p.brief.as_ref()).and_then(Part::here) {
            Some(Brief::Flag(f)) => {
                args.push(f.clone());
                args.push(brief.to_string());
                true
            }
            _ => false,
        }
    }

    /// Nothing at its start tells it how to answer, so K2 says it on each
    /// Thread message until it has answered there once. Only a model with a
    /// profile: a program without one may read its input line by line.
    pub fn told_by_message_line(&self) -> bool {
        self.takes_messages() && self.shaping().is_some_and(|p| !matches!(p.brief.as_ref().and_then(Part::here), Some(Brief::Flag(_))))
    }

    /// The ready rule in `agent_presets.readiness` words: this server's own
    /// setting, else the profile's.
    pub fn readiness(&self) -> Option<String> {
        self.readiness.clone().or_else(|| self.profile.as_ref()?.ready.as_ref()?.here().map(Ready::as_readiness))
    }

    /// The keys that send a message: this server's own, else the profile's,
    /// else the program's default.
    pub fn message_keys(&self, live_program: Option<&str>) -> Vec<InjectStep> {
        if self.keys.is_none() {
            if let Some(steps) = self.profile.as_ref().and_then(|p| p.message.as_ref()).and_then(Part::here).filter(|s| !s.is_empty()) {
                return steps.clone();
            }
        }
        own_flow_or_default(self.keys.as_deref(), live_program)
    }

    /// The key that stops a turn. `None`: the profile names none.
    pub fn stop_key(&self) -> Option<StopKey> {
        self.shaping()?.stop.as_ref()?.here().copied()
    }

    /// The source its profile says it reports its own turns by. Decided when
    /// the session registers; `None` stays on the screen and on K2's own
    /// deliveries.
    pub fn turn_source(&self) -> Option<&'static str> {
        self.shaping()?.turn_source()
    }
}

/// Why a pinned program can't start.
#[derive(Debug)]
pub enum Pin {
    Changed,
    Unreadable(std::io::Error),
}

/// The copy of `src` whose bytes hash to `want`, under `store`: `src` is
/// read once and must still be those bytes; the copy is made from that
/// read, or reused while it is intact.
pub fn pinned_copy(src: &std::path::Path, want: &str, store: &std::path::Path) -> Result<std::path::PathBuf, Pin> {
    let unreadable = |e: std::io::Error| Pin::Unreadable(e);
    let name = src.file_name().ok_or_else(|| unreadable(std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name")))?;
    if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Pin::Changed);
    }
    if file_sha256(src).map_err(unreadable)? != want {
        return Err(Pin::Changed);
    }
    let dir = store.join(want);
    let copy = dir.join(name);
    // A copy that is still those bytes starts; the source was them too.
    if file_sha256(&copy).is_ok_and(|have| have == want) {
        return Ok(copy);
    }
    private_dir(store).and_then(|()| private_dir(&dir)).map_err(unreadable)?;
    let part = dir.join(format!(".{}.{}", uuid::Uuid::new_v4().simple(), name.to_string_lossy()));
    // Copied in one read, and kept only when those bytes are the pin.
    let written = (|| {
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o700);
        let mut f = open.open(&part)?;
        let (have, _) = super::review::stream(super::review::open_plain(src)?, 0, Some(&mut f))?;
        f.sync_all()?;
        Ok::<_, std::io::Error>(have)
    })();
    match written {
        Ok(have) if have == want => match std::fs::rename(&part, &copy) {
            Ok(()) => Ok(copy),
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Err(unreadable(e))
            }
        },
        Ok(_) => {
            let _ = std::fs::remove_file(&part);
            Err(Pin::Changed)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(unreadable(e))
        }
    }
}

/// A folder only this user reaches (0700 on Unix).
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A program file's sha256, in hex, read as everything about a model's
/// program is ([`super::review::open_plain`]): the file itself, never a
/// link in its place, a FIFO or more than the largest program.
pub fn file_sha256(path: &std::path::Path) -> std::io::Result<String> {
    super::review::stream(super::review::open_plain(path)?, 0, None).map(|(h, _)| h)
}

fn read_profile(conn: &Connection, id: &str, revision: i64) -> Result<(Profile, Option<Tested>), String> {
    let stored = store::get(conn, id, revision).map_err(|e| e.to_string())?.ok_or("it isn't on this server")?;
    if !matches!(stored.state, State::Approved | State::Retired) {
        return Err(format!("it is {}, not approved", stored.state.as_str()));
    }
    let Checked { profile, .. } = super::parse(&stored.text).map_err(|p| store::StoreError::Problems(p).to_string())?;
    let tested = match stored.tested.as_deref().map(serde_json::from_str) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(e)) => return Err(format!("its test record can't be read: {e}")),
    };
    Ok((profile, tested))
}

/// The level of a custom preset with no profile. It takes messages when a
/// person has treated it as an agent: told K2 how to write to it (its ready
/// rule, its message keys, its skip-approval flags), or made it the model of
/// a workspace or of the server. Anything else (a file viewer, a dev server)
/// stays a terminal.
fn made_up_level(conn: &Connection, row: &AgentPreset) -> Result<Level, String> {
    let told = [&row.readiness, &row.inject_flow, &row.danger_flags].iter().any(|c| c.as_deref().is_some_and(|c| !c.trim().is_empty() && c.trim() != "[]"));
    if told || crate::app_settings::load().default_agent == row.id {
        return Ok(Level::Threads);
    }
    let chosen: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE default_agent = ?1)", params![row.id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(if chosen { Level::Threads } else { Level::Terminal })
}

/// The environment and the ready rule a start of preset `preset_id` gets:
/// the row's own for a built-in, with the profile's under them for a custom
/// one. A row that can't be read gives its own columns.
pub fn start_facts(
    conn: &Connection,
    preset_id: &str,
    env: Option<BTreeMap<String, String>>,
    readiness: Option<String>,
) -> (Option<BTreeMap<String, String>>, Option<String>) {
    match CustomModel::load(conn, preset_id) {
        Ok(Some(m)) if m.profile.is_some() => {
            let readiness = m.readiness();
            ((!m.env.is_empty()).then_some(m.env), readiness)
        }
        Ok(_) => (env, readiness),
        Err(e) => {
            crate::log_debug!("[models] preset {preset_id} can't be read: {e}");
            (env, readiness)
        }
    }
}

// ── tabs that run a custom model which takes messages ────────────────

/// Extra tabs (`tab-…`) whose program is an agent because of what started
/// it, not because of its name. Filled when one starts or is adopted, and
/// from the saved rows at boot ([`seed_agent_tabs`]).
static AGENT_TABS: RwLock<Option<HashSet<String>>> = RwLock::new(None);

pub fn set_agent_tab(agent_name: &str, agent: bool) {
    let mut g = AGENT_TABS.write().unwrap_or_else(|p| p.into_inner());
    let tabs = g.get_or_insert_with(HashSet::new);
    if agent {
        tabs.insert(agent_name.to_string());
    } else {
        tabs.remove(agent_name);
    }
}

pub fn is_agent_tab(agent_name: &str) -> bool {
    let g = AGENT_TABS.read().unwrap_or_else(|p| p.into_inner());
    g.as_ref().is_some_and(|t| t.contains(agent_name))
}

/// At boot: the saved tabs.
pub fn seed_agent_tabs(conn: &Connection) -> Result<usize, String> {
    let names = store::agent_tabs(conn).map_err(|e| e.to_string())?;
    let n = names.len();
    for name in names {
        set_agent_tab(&name, true);
    }
    Ok(n)
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
