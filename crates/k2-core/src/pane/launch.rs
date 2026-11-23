//! How a launch becomes a pane launch (§3.4; S8b): the pure half of the
//! rewrite at the spawn choke point (`DaemonPtySession::spawn`).
//!
//! [`plan`] takes the launch's facts, the provider's profile, the gates and
//! what the box says (a [`Host`]), and answers either typed keys with a
//! named reason, or the bare pane line, the LaunchSpec and the brief's
//! hash. The choke point gathers the facts, calls it, then does the side
//! effects (mint, store, spawn, record). Every rule here is tested on this
//! function with test profiles and a fake host.
//!
//! **In order** (each miss is typed keys, decided before anything is
//! minted):
//! 1. not an agent launch (no [`PaneLaunch`] from a door), or none of the
//!    four providers: [`Plan::NotConsidered`], and the settings are never
//!    read;
//! 2. the provider isn't supported (`unsupported`; the gates are closed in
//!    production until the gate commit);
//! 3. the workspace's and the provider's settings (S8a's reasons);
//! 4. no identity route for a provider that gets a brief in typed-keys mode, or for a
//!    launch whose door handed one (`no_identity_route`), an argument the profile doesn't map
//!    (`vendor_args`), ask mode (`ask_mode`), a secret in the
//!    launch's environment, by the door's word (`vault_env`);
//! 5. the box: the link (`link_unavailable`), the pane binary
//!    (`no_binary`), the vendor CLI and the spawn guard on it and on the
//!    pane (`no_vendor_cli`).
//!
//! **What the pane is handed:** every command line in the LaunchSpec starts
//! with the vendor CLI's absolute path, resolved the way the spawn resolves
//! a program (the guard, then the child's `PATH`), so neither the driver
//! nor the raw path ever looks on `PATH` again. First prompts and resumes
//! never reach here as such (their gates are closed); a prompt or a resume
//! flag on the vendor's line is an argument the profile doesn't map.
//!
//! **The identity brief's text is never logged.** Log lines carry its
//! [`brief_hash`] (the first 12 hex characters of its sha256).

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};

use k5_agent_link::{ApprovalMode, IdentityBrief, LaunchArgs, LaunchSpec};
use k5_agent_profiles::{insert_flag_before, IdentityRoute, Profile, VendorLine};
use sha2::{Digest, Sha256};

use super::toggle::{self, Decision, Gates, Inputs, Launch, LaunchKind, Override, Reason};
use crate::workspace::model_splice::{existing_model_flag_indices, ModelFlagForm};
use crate::workspace::provider_resume::{provider_resume_for_provider, ResumeGrammar};
use crate::workspace_session_handles::{is_api_agent_name, is_remote_shell_agent_name};

/// What a door tells the choke point about an agent launch
/// (`DaemonPtyConfig::pane`). `None` there means "not an agent launch", so
/// it is never rewritten. Only the two doors set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneLaunch {
    /// The workspace the launch belongs to (its override applies).
    pub workspace_id: String,
    /// Nobody is watching (a heartbeat fire, a headless wake): the pane
    /// runs with `--headless`.
    pub headless: bool,
    /// The identity brief the door spliced onto the vendor's line, when it
    /// did. Its `Debug` prints its size only.
    pub identity_brief: Option<IdentityBrief>,
    /// The names of the launch's own environment (a preset's, a role
    /// file's, a person's) that kept the door's value through its own
    /// additions ([`launch_env_names`]). Names only. A pane launch hands them
    /// to the vendor's child alone ([`move_launch_env`]).
    pub launch_env: Vec<String>,
    /// The launch's environment holds a secret, by the door's word: one the
    /// vault delivered, or a name or value the vault's own checks call one.
    /// Such a launch keeps typed keys (`vault_env`).
    pub vault_env: bool,
}

impl PaneLaunch {
    /// The door's word on the launch's environment, set just before the
    /// spawn.
    pub fn with_env(mut self, launch_env: Vec<String>, vault_env: bool) -> PaneLaunch {
        self.launch_env = launch_env;
        self.vault_env = vault_env;
        self
    }
}

/// The names in `before` (the launch's own environment, as the door got it)
/// whose value `after` (the env the door hands the spawn) still holds,
/// sorted: the launch's own, not one the door replaced with its own.
pub fn launch_env_names(before: &HashMap<String, String>, after: &HashMap<String, String>) -> Vec<String> {
    let mut names: Vec<String> = before.iter().filter(|(k, v)| after.get(*k) == Some(*v)).map(|(k, _)| k.clone()).collect();
    names.sort();
    names
}

/// A pane launch, just before its spawn: each of `names` (the launch's own
/// environment, [`PaneLaunch::launch_env`]) that `child_env` still holds
/// with the value the launch gave it (`launch_env`, `cfg.env`) leaves
/// `child_env`, the pane's own process environment, and goes into the
/// LaunchSpec's `env_set`, which the pane applies to the vendor's child
/// only, after it has taken its claim. A name the profile's `env_set` also
/// sets keeps the profile's value (it was applied over the inherited one
/// before). A value the spawn changed (the claim, a `PATH` it extended, a
/// locale it set) is the spawn's own and stays. The claim's names never
/// move. Returns the names moved.
pub fn move_launch_env(
    child_env: &mut HashMap<String, String>,
    launch_env: &HashMap<String, String>,
    names: &[String],
    spec: &mut LaunchSpec,
) -> Vec<String> {
    let mut moved: Vec<(String, String)> = Vec::new();
    let mut removed: Vec<String> = Vec::new();
    for name in names {
        if k2_client::env_names::PANE_CLAIM.contains(&name.as_str()) {
            continue;
        }
        let unchanged = matches!((child_env.get(name), launch_env.get(name)), (Some(now), Some(given)) if now == given);
        if !unchanged {
            continue;
        }
        if let Some(v) = child_env.remove(name) {
            removed.push(name.clone());
            if !spec.env_set.iter().any(|(k, _)| k == name) {
                moved.push((name.clone(), v));
            }
        }
    }
    moved.sort();
    removed.sort();
    moved.append(&mut spec.env_set);
    spec.env_set = moved;
    removed
}

/// Door A's (`spawn_agent_session_v2_*`) answer: `None` for the
/// remote-session shell, an `/v1` host-session name, no command, or no
/// workspace.
pub fn for_door_a(agent_name: &str, command: Option<&str>, workspace_id: &str, headless: bool, brief: Option<String>) -> Option<PaneLaunch> {
    if is_remote_shell_agent_name(agent_name) || is_api_agent_name(agent_name) {
        return None;
    }
    door(command, workspace_id, headless, brief)
}

/// Door B's (`v2_spawn::spawn_session_locked`) answer: `None` for the
/// remote-session shell, an `/v1` host-session name, a microVM sandbox, a forced session id (the `/v1`
/// doors), no command, or no workspace. A client's tab is never headless.
pub fn for_door_b(
    agent_name: &str,
    command: Option<&str>,
    workspace_id: &str,
    microvm: bool,
    forced_session_id: bool,
    brief: Option<String>,
) -> Option<PaneLaunch> {
    if is_remote_shell_agent_name(agent_name) || is_api_agent_name(agent_name) || microvm || forced_session_id {
        return None;
    }
    door(command, workspace_id, false, brief)
}

fn door(command: Option<&str>, workspace_id: &str, headless: bool, brief: Option<String>) -> Option<PaneLaunch> {
    command.map(str::trim).filter(|c| !c.is_empty())?;
    let workspace_id = workspace_id.trim();
    if workspace_id.is_empty() {
        return None;
    }
    Some(PaneLaunch {
        workspace_id: workspace_id.to_string(),
        headless,
        identity_brief: brief.filter(|b| !b.is_empty()).map(IdentityBrief::new),
        launch_env: Vec::new(),
        vault_env: false,
    })
}

/// The providers that get an identity brief in typed-keys mode: the
/// same list as k2-daemon's `cell_identity::identity_argv_flag` (Claude and
/// Pi `--append-system-prompt`, Grok `--rules`). For these, a profile with
/// no route keeps typed keys; one that gets none (agy, Codex) needs no
/// route. A daemon test keeps the two lists equal.
pub const BRIEF_TODAY: &[&str] = &["claude", "pi", "grok"];

/// Whether `provider` gets an identity brief in typed-keys mode.
pub fn gets_brief_today(provider: &str) -> bool {
    BRIEF_TODAY.contains(&provider)
}

/// The first 12 hex characters of the brief's sha256: what a log line
/// carries instead of the text.
pub fn brief_hash(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    let mut hex = super::hex(&digest);
    hex.truncate(12);
    hex
}

/// `args` with every occurrence of `brief` replaced by its hash
/// (`<brief sha256:…>`), for a spawn log line. An empty brief changes
/// nothing.
pub fn redact_brief(args: &[String], brief: &str) -> Vec<String> {
    if brief.is_empty() {
        return args.to_vec();
    }
    let mark = format!("<brief sha256:{}>", brief_hash(brief));
    args.iter().map(|a| if a.contains(brief) { a.replace(brief, &mark) } else { a.clone() }).collect()
}

// ── what the box says ──────────────────────────────────────────────────

/// What [`plan`] asks the box, each only once the answer before it said
/// pane: the settings only for an agent launch of a supported provider, the
/// box only for a pane answer.
pub trait Host {
    /// The workspace's override ([`Override::Unread`] when it can't be read).
    fn workspace_override(&self, workspace_id: &str) -> Override;
    /// The server's setting for `provider`.
    fn provider_on(&self, provider: &str) -> bool;
    /// The pane's link on this box ([`super::bridge::PaneBridge`]).
    fn link_available(&self) -> bool;
    /// The pane binary ([`super::binary_path`]).
    fn pane_binary(&self) -> Result<PathBuf, String>;
    /// The vendor CLI as the pane's child will exec it: the spawn guard,
    /// then the first runnable file on the child's `PATH`
    /// (`daemon_pty::preflight_program`).
    fn resolve_vendor(&self, program: &str) -> Result<PathBuf, String>;
    /// The spawn guard on the pane's own path.
    fn guard_pane(&self, pane: &FsPath) -> Result<String, String>;
}

// ── the facts and the answer ───────────────────────────────────────────

/// The launch as the choke point holds it. Its `Debug` prints the env by
/// name and the args by count: they carry tokens and the identity brief.
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    /// The K2 session id the session socket is bound under.
    pub session_id: &'a str,
    /// `cfg.program`: the vendor's program as launched (may be a path).
    pub program: Option<&'a str>,
    /// `cfg.args`: the vendor's exec line after the program.
    pub args: &'a [String],
    /// `cfg.env`: the launch's own environment (not the daemon's).
    pub env: &'a HashMap<String, String>,
    /// The door's word (`cfg.pane`).
    pub pane: Option<&'a PaneLaunch>,
}

impl std::fmt::Debug for Facts<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut names: Vec<&str> = self.env.keys().map(String::as_str).collect();
        names.sort_unstable();
        f.debug_struct("Facts")
            .field("session_id", &self.session_id)
            .field("program", &self.program)
            .field("args", &format_args!("<{} args>", self.args.len()))
            .field("env", &names)
            .field("pane", &self.pane)
            .finish()
    }
}

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Not an agent launch, or a program that is none of the four
    /// providers: nothing was decided and nothing is logged.
    NotConsidered,
    /// Typed keys, with its reason. Nothing was started or minted.
    TypedKeys(Decision),
    /// The pane.
    Pane(Box<PaneStart>),
}

impl Plan {
    /// Whether the vendor-only steps at the choke point run: Codex's version
    /// note, `--no-daemon` and its tab marker, and Claude's process-name
    /// link. Never for a pane launch: the program is the pane, not the vendor's,
    /// and the pane must never be linked under an agent's name.
    pub fn runs_vendor_steps(&self) -> bool {
        !matches!(self, Plan::Pane(_))
    }

    /// The decision, when one was made.
    pub fn decision(&self) -> Option<Decision> {
        match self {
            Plan::NotConsidered => None,
            Plan::TypedKeys(d) => Some(*d),
            Plan::Pane(p) => Some(p.decision),
        }
    }
}

/// A pane start: the bare line to exec, and what the pane gets in hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneStart {
    pub decision: Decision,
    /// The provider id (the toggle's).
    pub provider: &'static str,
    /// The pane binary's path: the exec program.
    pub exec_program: String,
    /// `run --harness <h> --session <sid> [--headless]`: the exec args.
    pub exec_args: Vec<String>,
    /// Stored for the session after the mint.
    pub spec: LaunchSpec,
    /// The brief's [`brief_hash`], when the launch has one.
    pub brief_hash: Option<String>,
}

/// The tokens of the vendor's line as the profile maps them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accounted {
    /// The model flag's value.
    pub model: Option<String>,
    /// `Never` when the line carries one of the profile's skip-approval
    /// flags, else `Ask`.
    pub approval: ApprovalMode,
    /// The line carries the identity flag with the launch's brief.
    pub has_identity: bool,
    /// The pre-mint flag's index, when the line has one (its value follows).
    pub premint_at: Option<usize>,
}

/// Account for every token of `args` (the vendor's line after the program)
/// with `line`: the model flag and its value, the pre-mint flag and a UUID,
/// the skip-approval flags, and the identity flag with exactly `brief`.
/// `Err(i)`: token `i` is none of those (or a mapped flag repeats or lacks
/// its value); the caller logs the index, never the token.
pub fn account(args: &[String], line: &VendorLine, brief: Option<&str>) -> Result<Accounted, usize> {
    let mut used = vec![false; args.len()];
    let mut model = None;
    for f in existing_model_flag_indices(args) {
        let name = match f.form {
            ModelFlagForm::LongSeparated | ModelFlagForm::LongEquals => "--model",
            ModelFlagForm::ShortSeparated => "-m",
            ModelFlagForm::ConfigSeparated => "-c",
        };
        let listed = line.model_flags.iter().any(|m| m == name);
        let value = match f.form {
            ModelFlagForm::LongEquals => args[f.index].strip_prefix("--model=").map(str::to_owned),
            // `-c model=<id>`: the id, not the config pair.
            ModelFlagForm::ConfigSeparated => args.get(f.index + 1).and_then(|v| v.strip_prefix("model=")).map(str::to_owned),
            _ if f.span == 2 => args.get(f.index + 1).cloned(),
            _ => None,
        };
        let value = value.filter(|v| !v.is_empty() && !v.starts_with('-'));
        if !listed || model.is_some() || value.is_none() {
            return Err(f.index);
        }
        model = value;
        for u in used.iter_mut().skip(f.index).take(f.span) {
            *u = true;
        }
    }
    let mut approval = ApprovalMode::Ask;
    let mut has_identity = false;
    let mut premint_at = None;
    let mut i = 0;
    while i < args.len() {
        if used[i] {
            i += 1;
            continue;
        }
        let a = args[i].as_str();
        if line.premint_flag.as_deref() == Some(a) {
            let ok = premint_at.is_none() && args.get(i + 1).is_some_and(|v| uuid::Uuid::parse_str(v).is_ok());
            if !ok {
                return Err(i);
            }
            premint_at = Some(i);
            i += 2;
            continue;
        }
        if line.skip_approval_flags.iter().any(|f| f == a) {
            approval = ApprovalMode::Never;
            i += 1;
            continue;
        }
        if line.identity_flag.as_deref() == Some(a) {
            // Only the brief itself is the identity value. Typed keys joins a
            // person's own `--rules` to the brief in one value; that launch
            // stays typed keys (`vendor_args`). Carrying the
            // person's part needs a test that the brief's lines come first
            // and can't be overridden.
            let ok = !has_identity && brief.is_some() && args.get(i + 1).map(String::as_str) == brief;
            if !ok {
                return Err(i);
            }
            has_identity = true;
            i += 2;
            continue;
        }
        return Err(i);
    }
    Ok(Accounted { model, approval, has_identity, premint_at })
}

/// `argv` with its program replaced by `vendor` (the profile's literal
/// `grok` becomes the resolved path).
fn with_program(argv: &[String], vendor: &str) -> Vec<String> {
    let mut out = argv.to_vec();
    if let Some(first) = out.first_mut() {
        *first = vendor.to_owned();
    }
    out
}

/// Decide one launch, and build its pane start when the answer is pane.
pub fn plan(gates: Gates, facts: &Facts<'_>, profile_for: &dyn Fn(&str) -> Option<Profile>, host: &dyn Host) -> Plan {
    let Some(pane) = facts.pane else { return Plan::NotConsidered };
    let Some(program) = facts.program.map(str::trim).filter(|p| !p.is_empty()) else {
        return Plan::NotConsidered;
    };
    let Some(provider) = toggle::provider_for_command(program) else { return Plan::NotConsidered };
    let profile = profile_for(provider.id);
    let unix = cfg!(unix);
    // Before any setting is read: a closed gate costs a shell tab nothing.
    if !toggle::supported_from(gates, provider.id, profile.is_some(), unix) {
        return Plan::TypedKeys(Decision::typed(Reason::Unsupported));
    }
    let Some(profile) = profile else { return Plan::TypedKeys(Decision::typed(Reason::Unsupported)) };
    let brief = pane.identity_brief.as_ref();
    let accounted = account(facts.args, &profile.vendor_line, brief.map(IdentityBrief::expose));
    let never_ask_line = profile.rules.never_ask_argv.as_deref();
    // A flag route whose token a protocol line lacks can't place the brief:
    // fail closed, as if there were no route.
    let route_places = match &profile.identity_route {
        None => false,
        Some(IdentityRoute::AcpSystemPrompt(_)) => true,
        Some(IdentityRoute::Flag { before, .. }) => {
            let once = |l: &[String]| l.iter().skip(1).filter(|a| *a == before).count() == 1;
            once(profile.protocol_argv.as_slice()) && never_ask_line.is_none_or(once)
        }
    };
    let launch = Launch {
        provider: provider.id,
        kind: LaunchKind::Agent,
        // Neither fallback is built, so the choke point never claims a
        // first prompt or a resume here. Such a line carries an argument
        // the profile doesn't map (`vendor_args`).
        first_prompt: false,
        resume: false,
        // An explicit brief on a provider that gets none fails closed
        // too: never a launch that silently drops it.
        no_identity_route: (gets_brief_today(provider.id) || brief.is_some()) && !route_places,
        vendor_args: accounted.is_err(),
        ask_mode: accounted.as_ref().is_ok_and(|a| a.approval == ApprovalMode::Ask),
        vault_env: pane.vault_env,
    };
    let inputs = Inputs {
        launch,
        has_profile: true,
        unix,
        workspace: host.workspace_override(&pane.workspace_id),
        provider_on: host.provider_on(provider.id),
    };
    let decision = toggle::decide_with(gates, &inputs);
    if decision.path != toggle::Path::Pane {
        return Plan::TypedKeys(decision);
    }
    let Ok(accounted) = accounted else { return Plan::TypedKeys(Decision::typed(Reason::VendorArgs)) };
    if !host.link_available() {
        return Plan::TypedKeys(Decision::typed(Reason::LinkUnavailable));
    }
    // Both paths must be absolute: a relative one (`./grok`, `bin/grok`)
    // was checked against the daemon's folder but would run from the
    // workspace's, a program the repo controls.
    let pane_bin = match host.pane_binary() {
        Ok(p) if p.is_absolute() => p,
        _ => return Plan::TypedKeys(Decision::typed(Reason::NoBinary)),
    };
    let vendor = match host.resolve_vendor(program) {
        Ok(v) if v.is_absolute() => v,
        _ => return Plan::TypedKeys(Decision::typed(Reason::NoVendorCli)),
    };
    if host.guard_pane(&pane_bin).is_err() {
        return Plan::TypedKeys(Decision::typed(Reason::NoVendorCli));
    }
    let vendor = vendor.display().to_string();
    let spec = build_spec(&profile, provider.id, facts, &accounted, &vendor, brief);
    Plan::Pane(Box::new(PaneStart {
        decision,
        provider: provider.id,
        exec_program: pane_bin.display().to_string(),
        exec_args: LaunchArgs { harness: profile.harness.clone(), session: facts.session_id.to_string(), headless: pane.headless }.to_argv(),
        spec,
        brief_hash: brief.map(|b| brief_hash(b.expose())),
    }))
}

/// The LaunchSpec for a pane answer.
fn build_spec(profile: &Profile, provider: &str, facts: &Facts<'_>, accounted: &Accounted, vendor: &str, brief: Option<&IdentityBrief>) -> LaunchSpec {
    let mut protocol_argv = with_program(&profile.protocol_argv, vendor);
    let mut never_ask_argv = profile.rules.never_ask_argv.as_deref().map(|l| with_program(l, vendor));
    let mut identity_brief = None;
    // The agent's own terminal sign-in runs under the protocol line unless
    // the profile says otherwise; with the brief on that line (route c) it
    // gets the line without it, so a sign-in never carries or shows it.
    let mut sign_in_argv = None;
    match (&profile.identity_route, brief) {
        (Some(IdentityRoute::Flag { name, before }), Some(b)) => {
            sign_in_argv = Some(protocol_argv.clone());
            // `plan` checked the token is in each line once.
            if let Some(l) = insert_flag_before(&protocol_argv, name, b.expose(), before) {
                protocol_argv = l;
            }
            if let Some(l) = never_ask_argv.as_deref().and_then(|l| insert_flag_before(l, name, b.expose(), before)) {
                never_ask_argv = Some(l);
            }
        }
        (Some(IdentityRoute::AcpSystemPrompt(_)), Some(b)) => identity_brief = Some(b.clone()),
        _ => {}
    }
    // The raw CLI's line: the vendor's own, as typed keys runs it, with the
    // brief (at door B the line carries it from the splice; one
    // that doesn't gets it here, so the raw fallback never loses it).
    let mut raw_args = facts.args.to_vec();
    if let (false, Some(flag), Some(b)) = (accounted.has_identity, profile.vendor_line.identity_flag.as_deref(), brief) {
        raw_args.push(flag.to_owned());
        raw_args.push(b.expose().to_owned());
    }
    let raw_argv: Vec<String> = std::iter::once(vendor.to_owned()).chain(raw_args.iter().cloned()).collect();
    // The raw CLI resuming: the same line without the pre-minted id, then
    // the provider's resume grammar.
    let raw_resume_argv = provider_resume_for_provider(provider).map(|r| {
        let mut line = raw_args.clone();
        if let Some(at) = accounted.premint_at {
            line.drain(at..(at + 2).min(line.len()));
        }
        let mut out = vec![vendor.to_owned()];
        match r.grammar {
            ResumeGrammar::Flag(f) => {
                out.extend(line);
                out.push(f.to_owned());
            }
            ResumeGrammar::Subcommand(sub) => {
                out.extend(line);
                out.push(sub.to_owned());
            }
        }
        out.push(k5_agent_link::launch::SESSION_ID_PLACEHOLDER.to_owned());
        out
    });
    let mut rules = profile.rules.clone();
    rules.never_ask_argv = never_ask_argv;
    rules.sign_in_argv = sign_in_argv;
    LaunchSpec {
        harness: profile.harness.clone(),
        protocol_argv,
        raw_argv,
        raw_resume_argv,
        login_argv: profile.login_argv.as_deref().map(|l| with_program(l, vendor)),
        model: accounted.model.clone(),
        // First prompts and resumes keep typed keys.
        resume_vendor_session_id: None,
        first_prompt_held: false,
        // Ask mode never gets here (`ask_mode` keeps typed keys).
        approval_mode: ApprovalMode::Never,
        env_remove: env_remove_for(&profile.env_remove, facts.env),
        env_set: profile.env_set.clone(),
        help_note: None,
        profile: rules,
        identity_brief,
    }
}

/// A name in the profile's remove list is kept only when the
/// launch's own environment sets it (the person's own API-token login, a
/// preset's env, a vault reference). What is left to remove is only what
/// the pane would inherit from the daemon's own process environment. Names
/// only: no value is read.
pub fn env_remove_for(profile_remove: &[String], launch_env: &HashMap<String, String>) -> Vec<String> {
    profile_remove.iter().filter(|n| !launch_env.contains_key(n.as_str())).cloned().collect()
}

// ── the gates and the profiles the choke point reads ───────────────────

#[cfg(any(test, feature = "test-util"))]
static TEST_GATES: std::sync::RwLock<Option<Gates>> = std::sync::RwLock::new(None);

#[cfg(any(test, feature = "test-util"))]
static TEST_PROFILES: std::sync::RwLock<Option<Vec<Profile>>> = std::sync::RwLock::new(None);

/// The gates the choke point decides under: [`Gates::CURRENT`]. Test builds
/// alone may open them ([`TestOverride`]).
pub fn gates() -> Gates {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(g) = *TEST_GATES.read().unwrap_or_else(|e| e.into_inner()) {
        return g;
    }
    Gates::CURRENT
}

/// The profile the choke point builds from: `k5-agent-profiles`'. Test
/// builds alone may hand their own ([`TestOverride`]).
pub fn profile_for(harness: &str) -> Option<Profile> {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(list) = TEST_PROFILES.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return list.iter().find(|p| p.harness == harness).cloned();
    }
    k5_agent_profiles::for_harness(harness)
}

/// Test builds only: open the choke point's gates and hand it test
/// profiles until the guard drops, which puts back what was set before (an
/// outer override, or none). Hold `test_env::lock()` meanwhile.
#[cfg(any(test, feature = "test-util"))]
#[must_use = "the override ends when the guard drops"]
pub struct TestOverride {
    prev_gates: Option<Gates>,
    prev_profiles: Option<Vec<Profile>>,
}

#[cfg(any(test, feature = "test-util"))]
impl TestOverride {
    pub fn set(gates: Gates, profiles: Vec<Profile>) -> TestOverride {
        let prev_gates = TEST_GATES.write().unwrap_or_else(|e| e.into_inner()).replace(gates);
        let prev_profiles = TEST_PROFILES.write().unwrap_or_else(|e| e.into_inner()).replace(profiles);
        TestOverride { prev_gates, prev_profiles }
    }
}

/// Test builds only: Grok's profile with the route the gate commit names
/// (`--rules <brief>` before `agent`), for tests that open the gates.
#[cfg(any(test, feature = "test-util"))]
pub fn test_grok_with_flag_route() -> Profile {
    let mut p = k5_agent_profiles::for_harness("grok").expect("grok's profile");
    p.identity_route = Some(IdentityRoute::Flag { name: "--rules".into(), before: "agent".into() });
    p
}

#[cfg(any(test, feature = "test-util"))]
impl Drop for TestOverride {
    fn drop(&mut self) {
        *TEST_GATES.write().unwrap_or_else(|e| e.into_inner()) = self.prev_gates.take();
        *TEST_PROFILES.write().unwrap_or_else(|e| e.into_inner()) = self.prev_profiles.take();
    }
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod tests;
