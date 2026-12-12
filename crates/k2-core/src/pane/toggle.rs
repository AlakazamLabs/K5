//! The toggle, "Use the agent pane" (§8, §3.4; S8a): which providers use
//! the pane, a workspace's override, and [`decide`], the one place the
//! answer for a launch is computed.
//!
//! - **The providers** ([`PROVIDERS`]): grok, agy, claude, codex, in that
//!   order. The ids are the resume table's (`provider_resume.rs`) plus
//!   `agy`, the same strings `workspace_sessions.harness` and a profile's
//!   `harness` hold. Not `DEFAULT_MODEL_HARNESSES`: those are the CLIs'
//!   binary names (`cursor-agent`), keyed for a model flag, and the pane
//!   keys on the provider a session row and a profile name.
//! - **The server setting**: `AppSettings::pane` (`PaneSettings::use_agent_pane`)
//!   (`useAgentPane`), a map of provider → on. Empty means off for all.
//!   [`crate::app_settings::update`] checks every write against
//!   [`Gates::CURRENT`]: an unknown provider is refused, and so is `on`
//!   for one the pane can't run yet. The switch's own route
//!   ([`set_provider`]) is the only daemon door to it: the generic
//!   settings write refuses the key.
//! - **The workspace override**: `projects.use_agent_pane` (migration
//!   0340): `''` follows the server, `'on'` or `'off'` overrides it. Read
//!   and written only here ([`workspace_override`], [`set_workspace`]); the
//!   column is never on `update_project_setting`'s allow-list, so the
//!   Member-floor `POST /cli/workspace/set` can't reach it.
//! - **The gates** ([`Gates`]): what the pane can take, the launch rewrite
//!   (S8b) and resumes (S5). Each is one field of [`Gates::CURRENT`] (a
//!   test pins it). A first prompt needs no gate: the door holds it as a
//!   `deliver` after the spawn (S4b). Everything else takes the gates as an
//!   argument, so every branch is tested with them open.
//!
//! The launch rewrite (S8b, [`super::launch`]) calls [`decide_with`] at the
//! spawn choke point, with [`Gates::CURRENT`]: closed, so
//! no launch becomes a pane launch in production.

use serde::Serialize;

use crate::{cli_name, product_name};

/// One provider the toggle knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider {
    /// The id: what the CLI takes and the setting is keyed by.
    pub id: &'static str,
    /// The CLI binary a launch starts (a command line's first token).
    pub command: &'static str,
}

/// The providers, in the order every list shows them.
pub const PROVIDERS: &[Provider] = &[
    Provider { id: "grok", command: "grok" },
    Provider { id: "agy", command: "agy" },
    Provider { id: "claude", command: "claude" },
    Provider { id: "codex", command: "codex" },
];

/// The provider with this id.
pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// The provider a command line starts (its first token, path and `.exe`
/// dropped), when it is one of [`PROVIDERS`].
pub fn provider_for_command(command: &str) -> Option<&'static Provider> {
    let bin = crate::workspace::model_splice::binary_token(command);
    PROVIDERS.iter().find(|p| p.command == bin)
}

/// The ids, comma separated, in order (`grok, agy, claude, codex`).
pub fn provider_list() -> String {
    PROVIDERS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")
}

/// The sentence a person gets for a provider the pane can't run yet.
pub fn unsupported_sentence(provider: &str) -> String {
    format!(concat!("The ", product_name!(), " agent pane isn't available for {} yet."), provider)
}

/// The sentence for a workspace whose agent is none of [`PROVIDERS`].
pub fn unsupported_workspace_sentence() -> String {
    concat!("The ", product_name!(), " agent pane isn't available for this workspace's agent yet.").to_string()
}

/// What the pane can take: one field for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gates {
    /// The launch rewrite at the spawn choke point is built (S8b). Off,
    /// no provider is supported.
    pub rewrite_built: bool,
    /// A resume launch can load the vendor's session (S5b: on). Off, such
    /// a launch keeps typed keys.
    pub resume_taken: bool,
}

impl Gates {
    /// The gates in force: `rewrite_built` (S8b) and `resume_taken` (S5b),
    /// each with its test (`gates_today_are_pinned`). `resume_taken`
    /// changes nothing while the rewrite is not built.
    pub const CURRENT: Gates = Gates { rewrite_built: false, resume_taken: true };

    /// Every gate open: the tests' "everything is built". Test builds only
    /// (`test`, or k2-core's `test-util` feature, which only dev builds
    /// enable): production reaches [`Gates::CURRENT`] alone.
    #[cfg(any(test, feature = "test-util"))]
    pub const ALL_OPEN: Gates = Gates { rewrite_built: true, resume_taken: true };
}

/// The one formula for "supported": a known provider, with a profile
/// (`k5-agent-profiles`), the rewrite built (`gates`), and the link (Unix
/// only). [`supported_with`] and [`decide_with`] both read it.
pub(crate) fn supported_from(gates: Gates, provider: &str, has_profile: bool, unix: bool) -> bool {
    self::provider(provider).is_some() && has_profile && gates.rewrite_built && unix
}

/// Whether the pane can run `provider` under `gates` on a platform that is
/// (`unix`) or isn't Unix ([`supported_from`], with the profile looked up).
pub(crate) fn supported_with(gates: Gates, provider: &str, unix: bool) -> bool {
    supported_from(gates, provider, has_profile(provider), unix)
}

/// `supported_with` the current gates, on this platform.
pub fn supported(provider: &str) -> bool {
    supported_with(Gates::CURRENT, provider, cfg!(unix))
}

/// Whether `k5-agent-profiles` has a profile for `provider`.
pub fn has_profile(provider: &str) -> bool {
    k5_agent_profiles::for_harness(provider).is_some()
}

/// What starts the PTY. Only an agent launch can get the pane (§3.4):
/// sign-ins, plain shells, host sessions and `/v1` sandboxes never do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchKind {
    /// An agent CLI: a pinned chat, a wake, a heartbeat, a person's agent tab.
    Agent,
    /// An LLM sign-in (`grok login`).
    Login,
    /// A plain shell tab.
    Shell,
    /// A `/v1` host session.
    HostSession,
    /// A `/v1` sandbox.
    Sandbox,
}

/// The facts of one launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch<'a> {
    /// The provider id the launch starts (`grok`), or the command's name
    /// when it is none of [`PROVIDERS`].
    pub provider: &'a str,
    pub kind: LaunchKind,
    /// The launch resumes a vendor session.
    pub resume: bool,
    /// It resumes in a form its profile can't hand the pane (no resume
    /// flag, or a subcommand grammar): typed keys resumes it (S5b).
    pub resume_unmapped: bool,
    /// The session runs inside its workspace's isolation fence (S5a): the
    /// pane never starts there, because the fence hides the pane's own
    /// process from the link's caller check. Identity-only isolation is not
    /// a fence.
    pub fenced: bool,
    /// The session carries no cell identity, so its door has no brief to
    /// hand over (S8c): the pane never starts without one.
    pub no_cell_identity: bool,
    /// The provider gets an identity brief in typed-keys mode and its
    /// profile names no route for it (S8b).
    pub no_identity_route: bool,
    /// The vendor line carries a token the profile doesn't map (S8b).
    pub vendor_args: bool,
    /// The launch would ask before acting (no skip-approval flag on its
    /// line): typed keys, since the pane has no approval cards (S8b).
    pub ask_mode: bool,
    /// The launch's own environment holds a secret: one the vault
    /// delivered, or a name or value the vault's checks call one (S8b).
    pub vault_env: bool,
}

impl<'a> Launch<'a> {
    /// An agent launch of `provider` with none of the fail-safe facts set.
    pub fn agent(provider: &'a str) -> Launch<'a> {
        Launch {
            provider,
            kind: LaunchKind::Agent,
            resume: false,
            resume_unmapped: false,
            fenced: false,
            no_cell_identity: false,
            no_identity_route: false,
            vendor_args: false,
            ask_mode: false,
            vault_env: false,
        }
    }
}

/// Everything `decide_with` reads: the launch, and the settings that
/// apply to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inputs<'a> {
    pub launch: Launch<'a>,
    /// A profile exists for the launch's provider.
    pub has_profile: bool,
    /// The daemon runs on Unix (the link is Unix only).
    pub unix: bool,
    /// The workspace's override.
    pub workspace: Override,
    /// The server's setting for the launch's provider.
    pub provider_on: bool,
}

/// A workspace's override, as [`decide`] read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Override {
    /// Follow the server's setting.
    Inherit,
    On,
    Off,
    /// The lookup failed (no such workspace, the database refused): the
    /// launch fails closed, never read as inherit.
    Unread,
}

impl From<Option<bool>> for Override {
    fn from(v: Option<bool>) -> Override {
        match v {
            None => Override::Inherit,
            Some(true) => Override::On,
            Some(false) => Override::Off,
        }
    }
}

/// Which path a launch takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    /// The pane.
    Pane,
    /// The vendor's terminal app, typed into (the typed-keys path).
    TypedKeys,
}

/// Why. Fixed names: the study page and the launch rewrite name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Not an agent launch (a sign-in, a shell, a host session, a sandbox).
    NotAnAgent,
    /// The pane can't run this provider yet.
    Unsupported,
    /// The workspace says on.
    WorkspaceOn,
    /// The workspace says off.
    WorkspaceOff,
    /// The workspace's override couldn't be read: typed keys, fail closed.
    OverrideUnread,
    /// The server's setting for the provider is on.
    ProviderOn,
    /// Nothing says on: off is the default.
    DefaultOff,
    /// It would be the pane, but the launch resumes a vendor session in a
    /// form the agent's profile can't hand the pane (S5b narrowed it: a
    /// resume the profile maps goes to the pane, which loads the session
    /// by protocol), or resumes are gated off.
    Resume,
    /// It would be the pane, but the session runs inside its workspace's
    /// isolation fence: under the fence's socket block every connect is
    /// made by the exec helper, so the pane's peer check can't tell the
    /// pane from the agent. Typed keys.
    Fenced,
    /// It would be the pane, but the session carries no cell identity (its
    /// door built no brief): a pane never starts without its brief, for any
    /// provider.
    NoCellIdentity,
    /// It would be the pane, but the provider gets an identity brief
    /// and its profile names no route for it: an agent never starts in the
    /// pane without its brief.
    NoIdentityRoute,
    /// It would be the pane, but the vendor's line carries an argument the
    /// profile doesn't map (a resume, a prompt, a directory, an MCP flag):
    /// the pane would drop it.
    VendorArgs,
    /// It would be the pane, but the launch would ask before acting, and
    /// the pane can't ask.
    AskMode,
    /// It would be the pane, but the launch's environment holds a secret
    /// (one from the vault, or a name or value that looks like one): it
    /// runs in the normal terminal.
    VaultEnv,
    /// The pane's link isn't there on this box (no bridge installed, or the
    /// session socket is off): a pane could never say hello.
    LinkUnavailable,
    /// The pane binary couldn't be found or placed.
    NoBinary,
    /// The vendor's CLI isn't installed where the agent runs, or the spawn
    /// guard refuses it or the pane.
    NoVendorCli,
    /// The message log isn't upgraded to this version yet (0359 failed at
    /// boot and is retried every minute): a pane couldn't record a delivery.
    MsgLogUpgrading,
}

impl Reason {
    /// The wire name.
    pub fn as_wire(self) -> &'static str {
        match self {
            Reason::NotAnAgent => "not_an_agent",
            Reason::Unsupported => "unsupported",
            Reason::WorkspaceOn => "workspace_on",
            Reason::WorkspaceOff => "workspace_off",
            Reason::OverrideUnread => "override_unread",
            Reason::ProviderOn => "provider_on",
            Reason::DefaultOff => "default_off",
            Reason::Resume => "resume",
            Reason::Fenced => "fenced",
            Reason::NoCellIdentity => "no_cell_identity",
            Reason::NoIdentityRoute => "no_identity_route",
            Reason::VendorArgs => "vendor_args",
            Reason::AskMode => "ask_mode",
            Reason::VaultEnv => "vault_env",
            Reason::LinkUnavailable => "link_unavailable",
            Reason::NoBinary => "no_binary",
            Reason::NoVendorCli => "no_vendor_cli",
            Reason::MsgLogUpgrading => "msg_log_upgrading",
        }
    }

    /// Every reason, in the order the study page lists them.
    pub const ALL: [Reason; 18] = [
        Reason::NotAnAgent,
        Reason::Unsupported,
        Reason::WorkspaceOn,
        Reason::WorkspaceOff,
        Reason::OverrideUnread,
        Reason::ProviderOn,
        Reason::DefaultOff,
        Reason::Resume,
        Reason::Fenced,
        Reason::NoCellIdentity,
        Reason::NoIdentityRoute,
        Reason::VendorArgs,
        Reason::AskMode,
        Reason::VaultEnv,
        Reason::LinkUnavailable,
        Reason::NoBinary,
        Reason::NoVendorCli,
        Reason::MsgLogUpgrading,
    ];
}

/// The answer for a launch, with its reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Decision {
    pub path: Path,
    pub reason: Reason,
}

impl Decision {
    pub(crate) fn pane(reason: Reason) -> Decision {
        Decision { path: Path::Pane, reason }
    }
    pub(crate) fn typed(reason: Reason) -> Decision {
        Decision { path: Path::TypedKeys, reason }
    }
}

/// The decision, pure (§3.4, §8). In order:
/// 1. not an agent launch → typed keys;
/// 2. the provider isn't supported (no profile, the rewrite not built, not
///    Unix, not one of [`PROVIDERS`]) → typed keys;
/// 3. the workspace's override, if set; one that couldn't be read is
///    typed keys (`override_unread`), never inherit;
/// 4. else the server's setting for the provider (off by default);
/// 5. then, for a pane answer, the fail-safe: a resume the profile can't
///    hand the pane, or one while the gate is closed → typed keys (a first
///    prompt needs none: the door holds it as a `deliver` after the spawn,
///    S4b);
/// 6. then a session inside its workspace's isolation fence (S5a), then
///    one with no cell identity (S8c), for every provider;
/// 7. then S8b's pure checks, each typed keys with its reason: no identity
///    route for a provider that gets a brief, vendor arguments the profile
///    doesn't map, ask mode, a secret in the launch's
///    environment.
///
/// What needs the box (the link, the pane binary, the vendor CLI) is
/// checked after this says pane, by [`super::launch::plan`], in the same
/// [`Decision`] shape.
pub(crate) fn decide_with(gates: Gates, inputs: &Inputs<'_>) -> Decision {
    let launch = &inputs.launch;
    if launch.kind != LaunchKind::Agent {
        return Decision::typed(Reason::NotAnAgent);
    }
    if !supported_from(gates, launch.provider, inputs.has_profile, inputs.unix) {
        return Decision::typed(Reason::Unsupported);
    }
    let chosen = match inputs.workspace {
        Override::On => Decision::pane(Reason::WorkspaceOn),
        Override::Off => return Decision::typed(Reason::WorkspaceOff),
        Override::Unread => return Decision::typed(Reason::OverrideUnread),
        Override::Inherit if inputs.provider_on => Decision::pane(Reason::ProviderOn),
        Override::Inherit => return Decision::typed(Reason::DefaultOff),
    };
    if launch.resume && (!gates.resume_taken || launch.resume_unmapped) {
        return Decision::typed(Reason::Resume);
    }
    if launch.fenced {
        return Decision::typed(Reason::Fenced);
    }
    if launch.no_cell_identity {
        return Decision::typed(Reason::NoCellIdentity);
    }
    if launch.no_identity_route {
        return Decision::typed(Reason::NoIdentityRoute);
    }
    if launch.vendor_args {
        return Decision::typed(Reason::VendorArgs);
    }
    if launch.ask_mode {
        return Decision::typed(Reason::AskMode);
    }
    if launch.vault_env {
        return Decision::typed(Reason::VaultEnv);
    }
    chosen
}

/// The server's setting for `provider`.
pub fn provider_on(provider: &str) -> bool {
    crate::app_settings::load().pane.use_agent_pane.get(provider).copied().unwrap_or(false)
}

/// `decide_with` for a launch in workspace `workspace_id`, [`Gates::CURRENT`],
/// this platform: the one accessor that reads the settings it needs.
pub fn decide(workspace_id: &str, launch: &Launch<'_>) -> Decision {
    decide_at(Gates::CURRENT, workspace_id, launch)
}

/// [`decide`] under `gates`. Private: the tests (a child module) reach it
/// with the gates open; production only through [`decide`].
fn decide_at(gates: Gates, workspace_id: &str, launch: &Launch<'_>) -> Decision {
    let inputs = Inputs {
        launch: *launch,
        has_profile: has_profile(launch.provider),
        unix: cfg!(unix),
        workspace: workspace_override(workspace_id).map_or(Override::Unread, Override::from),
        provider_on: provider_on(launch.provider),
    };
    decide_with(gates, &inputs)
}

// ── The server setting ──────────────────────────────────────────────

/// Why a switch was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetError {
    /// Not one of [`PROVIDERS`].
    UnknownProvider(String),
    /// `on` for a provider the pane can't run yet. The hint is
    /// [`unsupported_sentence`] (or [`unsupported_workspace_sentence`]).
    Unsupported { provider: Option<String>, hint: String },
    /// No such workspace.
    NoWorkspace(String),
    /// The write failed.
    Store(String),
}

impl SetError {
    /// The wire code: `not_found`, `pane_unsupported` or `internal`.
    pub fn code(&self) -> &'static str {
        match self {
            SetError::UnknownProvider(_) | SetError::NoWorkspace(_) => "not_found",
            SetError::Unsupported { .. } => UNSUPPORTED_CODE,
            SetError::Store(_) => "internal",
        }
    }

    /// The hint a person reads.
    pub fn hint(&self) -> String {
        match self {
            SetError::UnknownProvider(_) => unknown_provider_hint(),
            SetError::Unsupported { hint, .. } => hint.clone(),
            SetError::NoWorkspace(w) => format!("workspace not found: {w}"),
            SetError::Store(e) => e.clone(),
        }
    }
}

/// The named error for turning on a provider the pane can't run yet.
pub const UNSUPPORTED_CODE: &str = "pane_unsupported";

/// The hint for an unknown provider: the list, and where to see it.
pub fn unknown_provider_hint() -> String {
    format!(concat!("providers: {} (", cli_name!(), " llm pane)"), provider_list())
}

/// A switch's outcome: the value before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change<T> {
    pub old: T,
    pub new: T,
}

impl<T: PartialEq> Change<T> {
    pub fn changed(&self) -> bool {
        self.old != self.new
    }
}

thread_local! {
    /// The gates a settings write on this thread is checked under: [`Gates::CURRENT`],
    /// unless the toggle's own setter passed its own ([`with_gates`]).
    static WRITE_GATES: std::cell::Cell<Option<Gates>> = const { std::cell::Cell::new(None) };
}

/// Run `f` (a settings write) with `useAgentPane` checked under `gates`
/// instead of [`Gates::CURRENT`]: the toggle's setter passes its own, so its tests
/// can run the saved-on path with the gates open.
pub(crate) fn with_gates<T>(gates: Gates, f: impl FnOnce() -> T) -> T {
    let before = WRITE_GATES.with(|g| g.replace(Some(gates)));
    let out = f();
    WRITE_GATES.with(|g| g.set(before));
    out
}

/// A settings write's `useAgentPane`, when it has one, checked under this
/// thread's gates ([`with_gates`], else [`Gates::CURRENT`]; [`validate_setting`]):
/// which providers use the agent pane, never on for one it can't run.
pub(crate) fn validate_partial(partial: &mut serde_json::Value) -> Result<(), String> {
    let gates = WRITE_GATES.with(|g| g.get()).unwrap_or(Gates::CURRENT);
    match partial.get_mut(SETTING_KEY) {
        Some(v) => validate_setting(v, gates),
        None => Ok(()),
    }
}

/// Check a `useAgentPane` write under `gates`: an object of known
/// provider → bool (null is off). `on` for a provider the pane can't run
/// is refused. Values come back as booleans.
pub(crate) fn validate_setting(v: &mut serde_json::Value, gates: Gates) -> Result<(), String> {
    let Some(obj) = v.as_object_mut() else {
        return Err(format!("{SETTING_KEY} must be an object of provider → true or false (got {v})"));
    };
    for (id, on) in obj.iter_mut() {
        if provider(id).is_none() {
            return Err(format!("{SETTING_KEY}: unknown provider {id:?} (one of {})", provider_list()));
        }
        let want = match on {
            serde_json::Value::Null => false,
            serde_json::Value::Bool(b) => *b,
            other => return Err(format!("{SETTING_KEY}.{id} must be true or false (got {other})")),
        };
        if want && !supported_with(gates, id, cfg!(unix)) {
            return Err(unsupported_sentence(id));
        }
        *on = serde_json::Value::Bool(want);
    }
    Ok(())
}

/// The setting's wire name.
pub const SETTING_KEY: &str = "useAgentPane";

/// Turn the pane on or off for `provider` on this server, under the current
/// gates. Off when already off is a no-op that answers.
pub fn set_provider(provider_id: &str, on: bool) -> Result<Change<bool>, SetError> {
    set_provider_at(provider_id, on, Gates::CURRENT)
}

/// [`set_provider`] under `gates`: test builds only.
#[cfg(any(test, feature = "test-util"))]
pub fn set_provider_with(provider_id: &str, on: bool, gates: Gates) -> Result<Change<bool>, SetError> {
    set_provider_at(provider_id, on, gates)
}

fn set_provider_at(provider_id: &str, on: bool, gates: Gates) -> Result<Change<bool>, SetError> {
    if provider(provider_id).is_none() {
        return Err(SetError::UnknownProvider(provider_id.to_string()));
    }
    if on && !supported_with(gates, provider_id, cfg!(unix)) {
        return Err(SetError::Unsupported {
            provider: Some(provider_id.to_string()),
            hint: unsupported_sentence(provider_id),
        });
    }
    let old = provider_on(provider_id);
    if old == on {
        return Ok(Change { old, new: on });
    }
    let partial = serde_json::json!({ SETTING_KEY: { provider_id: on } });
    let saved = with_gates(gates, || crate::app_settings::update(partial)).map_err(SetError::Store)?;
    let new = saved.pane.use_agent_pane.get(provider_id).copied().unwrap_or(false);
    Ok(Change { old, new })
}

/// One provider's row in the support answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderState {
    pub provider: &'static str,
    /// The server's setting, as the pane would read it: a stored `on` for
    /// a provider that isn't supported reads off.
    pub pane: bool,
    pub supported: bool,
    /// A note for the row ("installed but too old"). Always none.
    pub note: Option<String>,
}

/// Every provider's state, in [`PROVIDERS`]' order.
pub fn provider_states() -> Vec<ProviderState> {
    provider_states_at(Gates::CURRENT)
}

/// [`provider_states`] under `gates`: test builds only.
#[cfg(any(test, feature = "test-util"))]
pub fn provider_states_with(gates: Gates) -> Vec<ProviderState> {
    provider_states_at(gates)
}

fn provider_states_at(gates: Gates) -> Vec<ProviderState> {
    let settings = crate::app_settings::load();
    PROVIDERS
        .iter()
        .map(|p| {
            let supported = supported_with(gates, p.id, cfg!(unix));
            let stored = settings.pane.use_agent_pane.get(p.id).copied().unwrap_or(false);
            ProviderState { provider: p.id, pane: stored && supported, supported, note: None }
        })
        .collect()
}

/// The provider each preset starts, keyed by preset id (`None` for a preset
/// whose command is none of [`PROVIDERS`]): the page draws a switch on a
/// preset's row from this, so the client never maps a command itself.
pub fn preset_providers() -> std::collections::BTreeMap<String, Option<&'static str>> {
    let db = crate::db::shared();
    let conn = db.lock();
    crate::db::schema::AgentPreset::list(&conn)
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            // A preset run by a model profile is a custom model, which
            // never goes into the pane (spawn's doors): no switch applies.
            let id = if p.profile_id.is_some() { None } else { provider_for_command(&p.command).map(|x| x.id) };
            (p.id, id)
        })
        .collect()
}

// ── The workspace override ──────────────────────────────────────────

/// `projects.use_agent_pane` for workspace `project_id`: `Some(true)` on,
/// `Some(false)` off, `None` follows the server. Unknown workspace → `Err`.
/// A value the column's check would refuse reads as `None`.
pub fn workspace_override(project_id: &str) -> Result<Option<bool>, String> {
    let db = crate::db::shared();
    let conn = db.lock();
    read_override(&conn, project_id)
}

fn read_override(conn: &rusqlite::Connection, project_id: &str) -> Result<Option<bool>, String> {
    let raw: String = conn
        .query_row("SELECT use_agent_pane FROM projects WHERE id = ?1", rusqlite::params![project_id], |r| r.get(0))
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => format!("Project not found: {project_id}"),
            other => other.to_string(),
        })?;
    Ok(match raw.as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    })
}

/// The stored word for an override.
fn override_word(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "on",
        Some(false) => "off",
        None => "",
    }
}

/// Set workspace `project_id`'s override under the current gates: `Some(true)`
/// on, `Some(false)` off, `None` inherit. `on` is refused while the
/// workspace's provider ([`workspace_provider`]) isn't supported; off and
/// inherit always go through.
pub fn set_workspace(project_id: &str, value: Option<bool>) -> Result<Change<Option<bool>>, SetError> {
    set_workspace_at(project_id, value, Gates::CURRENT)
}

/// [`set_workspace`] under `gates`: test builds only.
#[cfg(any(test, feature = "test-util"))]
pub fn set_workspace_with(project_id: &str, value: Option<bool>, gates: Gates) -> Result<Change<Option<bool>>, SetError> {
    set_workspace_at(project_id, value, gates)
}

fn set_workspace_at(project_id: &str, value: Option<bool>, gates: Gates) -> Result<Change<Option<bool>>, SetError> {
    let old = workspace_override(project_id).map_err(|_| SetError::NoWorkspace(project_id.to_string()))?;
    if value == Some(true) {
        let provider = workspace_provider(project_id);
        let ok = provider.is_some_and(|p| supported_with(gates, p.id, cfg!(unix)));
        if !ok {
            return Err(SetError::Unsupported {
                provider: provider.map(|p| p.id.to_string()),
                hint: provider.map(|p| unsupported_sentence(p.id)).unwrap_or_else(unsupported_workspace_sentence),
            });
        }
    }
    if old == value {
        return Ok(Change { old, new: value });
    }
    let db = crate::db::shared();
    let conn = db.lock();
    let n = conn
        .execute(
            "UPDATE projects SET use_agent_pane = ?1 WHERE id = ?2",
            rusqlite::params![override_word(value), project_id],
        )
        .map_err(|e| SetError::Store(e.to_string()))?;
    if n == 0 {
        return Err(SetError::NoWorkspace(project_id.to_string()));
    }
    let new = read_override(&conn, project_id).map_err(SetError::Store)?;
    Ok(Change { old, new })
}

/// The provider a workspace is shown with: its pinned chat's harness, else
/// its default agent's command, looked up in [`PROVIDERS`]. For display
/// only: [`decide`] runs per launch, with that launch's provider, and the
/// override applies to every launch in the workspace. `None` when it is
/// none of the four.
pub fn workspace_provider(project_id: &str) -> Option<&'static Provider> {
    let db = crate::db::shared();
    let conn = db.lock();
    if let Ok(Some(row)) = crate::db::schema::WorkspaceSession::get(&conn, project_id) {
        let h = row.harness.trim();
        if !h.is_empty() {
            return provider(h).or_else(|| provider_for_command(h));
        }
    }
    let cmd = crate::workspace::agent_resolve::resolve_agent_command(&conn, project_id);
    provider_for_command(&cmd.command)
}

/// A workspace's state, as the workspace route answers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceState {
    /// The override: `None` is inherit.
    pub override_: Option<bool>,
    /// What applies to a launch of `provider` with no first prompt and no
    /// resume: the override, else the provider's setting, and only while
    /// the provider is supported.
    pub effective: bool,
    /// `workspace`, `provider` or `unsupported`.
    pub source: &'static str,
    pub provider: Option<&'static str>,
    pub provider_supported: bool,
}

/// [`WorkspaceState`] for workspace `project_id`.
pub fn workspace_state(project_id: &str) -> Result<WorkspaceState, SetError> {
    workspace_state_at(project_id, Gates::CURRENT)
}

/// [`workspace_state`] under `gates`: test builds only.
#[cfg(any(test, feature = "test-util"))]
pub fn workspace_state_with(project_id: &str, gates: Gates) -> Result<WorkspaceState, SetError> {
    workspace_state_at(project_id, gates)
}

fn workspace_state_at(project_id: &str, gates: Gates) -> Result<WorkspaceState, SetError> {
    let override_ = workspace_override(project_id).map_err(|_| SetError::NoWorkspace(project_id.to_string()))?;
    let provider = workspace_provider(project_id);
    let provider_supported = provider.is_some_and(|p| supported_with(gates, p.id, cfg!(unix)));
    let provider_setting = provider.is_some_and(|p| provider_on(p.id));
    Ok(state_of(override_, provider.map(|p| p.id), provider_supported, provider_setting))
}

/// The pure half of [`workspace_state`].
pub fn state_of(override_: Option<bool>, provider: Option<&'static str>, supported: bool, provider_setting: bool) -> WorkspaceState {
    let (effective, source) = if !supported {
        (false, "unsupported")
    } else if let Some(v) = override_ {
        (v, "workspace")
    } else {
        (provider_setting, "provider")
    };
    WorkspaceState { override_, effective, source, provider, provider_supported: supported }
}

#[cfg(test)]
#[path = "toggle_tests.rs"]
mod tests;
