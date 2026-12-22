//! Open-ended sidecars: a
//! sidecar may run any agent this server knows, not only the eight CLIs
//! [`crate::sidecar`] drives by name.
//!
//! What a harness is decides how a sidecar runs it:
//!
//! - **built-in**: Claude, Grok, Codex, Gemini, Antigravity, Cursor Agent,
//!   Pi and Hermes, by their own code in [`crate::sidecar`], exactly as
//!   before. A preset that runs one of them is that harness.
//! - **profile**: a preset with an approved model profile (`k5 model add`).
//! - **shipped**: a profile K5 ships, run as it is: only when its
//!   program is a system install ([`crate::models::review::still_installed`]).
//!   Its tab records the preset id `shipped:<id>`.
//! - **preset**: a preset a person made with message keys (`injectFlow`):
//!   No conversation to resume, Ctrl+C stops a turn, its first message is
//!   typed.
//!
//! Anything else (a profile with no message part, a preset with no message
//! keys, a plain shell) is a terminal only: `harness_terminal_only`.
//!
//! This module holds the parts that need no daemon: the driver of a preset
//! ([`Custom`]), the profile's conversation rule as argv ([`fresh_args`],
//! [`resume_args`]), `--model` ([`splice_model`]), the skip-approvals parts
//! ([`strip_declared`]), the secrets a start needs ([`missing_secrets`]),
//! the newest-file adapter ([`file_pattern_ids`]) and the list
//! `k5 sidecar harnesses` shows ([`list`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::brand::CLI_NAME;
use crate::db::schema::AgentPreset;
use crate::models::profile::{ConversationId, Part, Profile};
use crate::models::{shipped, CustomModel};
use crate::sidecar::SidecarError;

/// Where a harness's rules come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    BuiltIn,
    Shipped,
    Profile,
    Preset,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::BuiltIn => "built-in",
            Source::Shipped => "shipped",
            Source::Profile => "profile",
            Source::Preset => "preset",
        }
    }
}

/// A profile's conversation rule, with an adapter this K5 has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conv {
    pub id: ConversationId,
    /// `{id}` once.
    pub resume: Vec<String>,
}

/// A sidecar harness that is not one of the eight built in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Custom {
    /// The id people name it by (`qwen-code`, `my-local`).
    pub id: String,
    pub name: String,
    pub source: Source,
    pub conversation: Option<Conv>,
    /// `versions.flag`: how `--model` reaches it.
    pub model_flag: Option<String>,
    /// Flags that skip its approvals (the profile's `skipApprovals`, a
    /// preset's own `dangerFlags`).
    pub skip_approvals: Vec<String>,
    /// Environment that skips its approvals (`launch.skipApprovalsEnv`).
    pub skip_approvals_env: BTreeMap<String, String>,
    /// Environment names it can't start without (`launch.needsSecrets`).
    pub needs_secrets: Vec<String>,
    /// How to install its program.
    pub install: Option<String>,
    /// It talks to a model server on this computer.
    pub local: bool,
}

impl Custom {
    /// Can a stopped sidecar of it come back to its conversation?
    pub fn resumable(&self) -> bool {
        self.conversation.is_some()
    }

    /// The preset id its tab records.
    pub fn preset_id(&self) -> String {
        match self.source {
            Source::Shipped => shipped::direct_id(&self.id),
            _ => self.id.clone(),
        }
    }
}

/// The conversation rule of `p`, when this K5 has its adapter.
pub fn conv_of(p: &Profile) -> Option<Conv> {
    let c = p.conversation.as_ref()?;
    match &c.id {
        Part::Here(id) => Some(Conv { id: id.clone(), resume: c.resume.clone() }),
        Part::Newer(_) => None,
    }
}

/// Does `p` (its arguments, its environment) talk to a model server here?
pub fn talks_local(args: &[String], env: &BTreeMap<String, String>) -> bool {
    let here = |s: &str| ["http://127.0.0.1", "http://localhost", "http://[::1]"].iter().any(|h| s.contains(h));
    args.iter().any(|a| here(a)) || env.values().any(|v| here(v))
}

/// [`Custom`] for a profile.
pub fn of_profile(id: &str, name: &str, source: Source, p: &Profile, preset_danger: &[String]) -> Custom {
    let mut skip = p.launch.skip_approvals.clone();
    for f in preset_danger {
        if !skip.contains(f) {
            skip.push(f.clone());
        }
    }
    Custom {
        id: id.to_string(),
        name: name.to_string(),
        source,
        conversation: conv_of(p),
        model_flag: p.versions.as_ref().map(|v| v.flag.clone()),
        skip_approvals: skip,
        skip_approvals_env: p.launch.skip_approvals_env.clone(),
        needs_secrets: p.launch.needs_secrets.clone(),
        install: p.install.clone(),
        local: talks_local(&p.launch.args, &p.launch.env),
    }
}

/// The shipped profile whose program a stock (built-in) preset row runs:
/// by the program its command names (`C:\…\goose.exe` is `goose`), never
/// its label, since a person may point the row at another program. The
/// row's id is its own (a uuid), never the profile's.
pub fn shipped_of_stock_program(row: &AgentPreset) -> Option<shipped::Shipped> {
    let (program, _) = crate::workspace::agent_resolve::parse_command_string(&row.command);
    shipped::find(crate::sidecar::program_name(&program, true))
}

/// A stock row as it ships: the stock command (of its id, or of its label
/// for a row whose id moved), no environment of its own and no skip flags
/// of its own. A row someone changed runs as they changed it, never as the
/// shipped profile ([`shipped_for_stock`]).
pub fn stock_as_shipped(row: &AgentPreset) -> bool {
    let words = |c: &str| c.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    let mine = words(&row.command);
    let same_command = crate::db::BUILT_IN_AGENT_PRESETS.iter().any(|(id, label, command, _, _)| (*id == row.id || *label == row.label) && words(command) == mine);
    let empty = |v: Option<&str>, none: &str| v.map(str::trim).is_none_or(|v| v.is_empty() || v == none);
    same_command && empty(row.env.as_deref(), "{}") && empty(row.danger_flags.as_deref(), "[]")
}

/// The shipped profile a stock row runs as it is: only a row that still
/// runs the stock program, unchanged ([`stock_as_shipped`]).
pub fn shipped_for_stock(row: &AgentPreset) -> Option<shipped::Shipped> {
    shipped_of_stock_program(row).filter(|_| stock_as_shipped(row))
}

/// A stock row of a shipped agent's program that someone changed (its
/// command, its environment, its skip flags): it is not run as the shipped
/// profile, which would drop those changes.
pub fn stock_changed(label: &str, s: &shipped::Shipped) -> SidecarError {
    terminal_only(
        label,
        &format!(
            "was changed from the stock preset (its command, environment or skip flags), and {} runs {} as a sidecar only as it ships. To run it your way, add it as your own model: {CLI_NAME} model draft my-{id} --from {id}, then {CLI_NAME} model add my-{id}",
            crate::brand::PRODUCT_NAME,
            s.name,
            id = s.id
        ),
    )
}

/// The driver of the model a sidecar's tab ran ([`CustomModel::load_at`]
/// of its saved preset and revision), for bringing it back.
pub fn custom_of_model(m: &CustomModel) -> Custom {
    let id = shipped::direct_of(&m.preset_id).unwrap_or(&m.preset_id).to_string();
    match m.profile() {
        Some(p) => of_profile(&id, &m.name, if m.is_shipped() { Source::Shipped } else { Source::Profile }, p, &[]),
        None => Custom {
            id,
            name: m.name.clone(),
            source: Source::Preset,
            conversation: None,
            model_flag: None,
            skip_approvals: Vec::new(),
            skip_approvals_env: BTreeMap::new(),
            needs_secrets: Vec::new(),
            install: None,
            local: talks_local(&[], &m.env),
        },
    }
}

pub(crate) fn terminal_only(label: &str, why: &str) -> SidecarError {
    SidecarError::new(
        "harness_terminal_only",
        400,
        format!("'{label}' {why}, so it is a terminal only: it can't be a sidecar. Open it as a tab, or see {CLI_NAME} sidecar harnesses"),
    )
}

/// The preset's own skip-approval flags (`danger_flags`).
pub fn danger_flags_of(row: &AgentPreset) -> Vec<String> {
    row.danger_flags.as_deref().and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok()).unwrap_or_default()
}

/// The driver of a custom (not built-in) preset whose program is none of
/// the eight. `Err`: a terminal only, or a model that can't be used.
pub fn custom_of_row(conn: &Connection, row: &AgentPreset) -> Result<(Custom, CustomModel), SidecarError> {
    let model = CustomModel::load(conn, &row.id)
        .map_err(|e| SidecarError::new("harness_unknown", 400, format!("preset '{}' can't be read: {e}", row.label)))?
        .ok_or_else(|| terminal_only(&row.label, "is not a custom preset"))?;
    if let Some(why) = &model.broken {
        return Err(terminal_only(&row.label, &format!("has a profile that can't be used ({why})")));
    }
    if !model.takes_messages() {
        return Err(terminal_only(&row.label, "takes no messages"));
    }
    let danger = danger_flags_of(row);
    let custom = match model.profile() {
        Some(p) => of_profile(&row.id, &row.label, Source::Profile, p, &danger),
        None => {
            // A person's preset is a sidecar when it says how it is
            // written to (its message keys).
            let keys = row.inject_flow.as_deref().map(str::trim).filter(|k| !k.is_empty() && *k != "[]");
            if keys.is_none() {
                return Err(terminal_only(&row.label, "has no message keys (set them with preset set --inject-flow)"));
            }
            let (_, args) = crate::workspace::agent_resolve::parse_command_string(&row.command);
            let env = crate::workspace::agent_resolve::parse_env_json(row.env.as_deref(), &row.id).unwrap_or_default();
            Custom {
                id: row.id.clone(),
                name: row.label.clone(),
                source: Source::Preset,
                conversation: None,
                model_flag: None,
                skip_approvals: danger,
                skip_approvals_env: BTreeMap::new(),
                needs_secrets: Vec::new(),
                install: None,
                local: talks_local(&args, &env),
            }
        }
    };
    Ok((custom, model))
}

/// A shipped profile run as it is, named by its id, its name or its
/// program. `Ok(None)`: K5 ships no such profile. Its program must be on
/// the spawn PATH, and a system install (`installed`): anything a login
/// could change needs a person's yes first (`k5 model add`).
pub fn shipped_direct(
    word: &str,
    installed: &dyn Fn(&Path) -> Result<(), String>,
) -> Result<Option<(Custom, PathBuf, Profile)>, SidecarError> {
    let Some(s) = shipped::find(word) else { return Ok(None) };
    if !s.agent {
        return Err(terminal_only(&s.name, "takes no messages (it can't run commands by itself)"));
    }
    let p = crate::models::parse(&s.file(&s.id).to_string())
        .map_err(|e| SidecarError::new("harness_unknown", 400, format!("the shipped profile {} doesn't read: {e:?}", s.id)))?
        .profile;
    let Some(found) = p.find.iter().find_map(|f| crate::sidecar::resolve_binary(f)) else {
        return Err(SidecarError::new(
            "harness_not_installed",
            409,
            format!("{} is not installed on this computer; install it with: {}", s.name, s.install),
        ));
    };
    if let Err(why) = installed(&found) {
        return Err(SidecarError::new(
            "harness_not_added",
            409,
            format!(
                "{why}. {} runs a shipped profile directly only from a system install; add it as your own model: {CLI_NAME} model draft my-{id} --from {id}, {CLI_NAME} model add my-{id}, then --harness my-{id}",
                crate::brand::PRODUCT_NAME,
                id = s.id
            ),
        ));
    }
    let custom = of_profile(&s.id, &s.name, Source::Shipped, &p, &[]);
    Ok(Some((custom, found, p)))
}

// ── Conversation ids and argv ────────────────────────────────────────

/// A conversation id a program printed or a file is named by: plain
/// ASCII, at most 128 characters, no space, no control character, never
/// a flag. It goes on the program's command line.
pub fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'@' | b'+'))
}

/// Does `arg` fill the template word `t` (`{id}` stands for any id)?
fn fills(t: &str, arg: &str) -> bool {
    match t.split_once("{id}") {
        Some((pre, post)) => arg.len() > pre.len() + post.len() && arg.starts_with(pre) && arg.ends_with(post),
        None => t == arg,
    }
}

/// `args` without the identity the rule put on them before: the resume
/// words, and a `we-choose@1` flag with its value.
pub fn strip_identity(conv: &Conv, args: &[String]) -> Vec<String> {
    let n = conv.resume.len();
    let flag = match &conv.id {
        ConversationId::WeChoose { flag } => Some(flag.as_str()),
        _ => None,
    };
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        if n > 0 && i + n <= args.len() && conv.resume.iter().zip(&args[i..i + n]).all(|(t, a)| fills(t, a)) {
            i += n;
            continue;
        }
        if flag == Some(args[i].as_str()) && i + 1 < args.len() {
            i += 2;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

/// `args` reopening conversation `sid`.
pub fn resume_args(conv: &Conv, args: &[String], sid: &str) -> Vec<String> {
    let mut out = strip_identity(conv, args);
    out.extend(conv.resume.iter().map(|w| w.replace("{id}", sid)));
    out
}

/// How a fresh sidecar learns its conversation id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fresh {
    /// Known now (`we-choose@1`, `command-prints@1`).
    Known(String),
    /// Learned after it starts (`file-pattern@1`, `hook-field@1`).
    Later,
    /// It has no conversation rule.
    Never,
}

/// The argv of a NEW conversation and how its id is known. `prints`
/// runs the program for `command-prints@1` (its arguments) and returns
/// what it printed.
pub fn fresh_args(
    conv: Option<&Conv>,
    args: &[String],
    prints: &mut dyn FnMut(&[String]) -> Result<String, String>,
) -> Result<(Vec<String>, Fresh), String> {
    let Some(conv) = conv else { return Ok((args.to_vec(), Fresh::Never)) };
    let base = strip_identity(conv, args);
    match &conv.id {
        ConversationId::WeChoose { flag } => {
            let sid = uuid::Uuid::new_v4().to_string();
            let mut out = base;
            out.push(flag.clone());
            out.push(sid.clone());
            Ok((out, Fresh::Known(sid)))
        }
        ConversationId::CommandPrints { args: run } => {
            let sid = prints(run)?;
            Ok((resume_args(conv, &base, &sid), Fresh::Known(sid)))
        }
        ConversationId::FilePattern { .. } | ConversationId::HookField { .. } => Ok((base, Fresh::Later)),
    }
}

/// The first line a `command-prints@1` program printed, as an id.
pub fn printed_id(stdout: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(&stdout[..stdout.len().min(PRINTS_MAX_BYTES)]);
    let id = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    if !safe_id(&id) {
        return Err("it printed no conversation id (one line of letters, digits and - _ . : @ +, at most 128)".into());
    }
    Ok(id)
}

/// The most of a `command-prints@1` program's output that is read.
pub const PRINTS_MAX_BYTES: usize = 4 * 1024;
/// How long a `command-prints@1` program may take.
pub const PRINTS_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// One `command-prints@1` run: what starts (already wrapped by whatever
/// isolates it), in `cwd`, with `env` as its whole environment (nothing of
/// the daemon's own), for `limit` at most. `name` is how errors name it.
pub struct Prints<'a> {
    pub name: &'a str,
    pub program: &'a str,
    pub args: &'a [String],
    pub cwd: &'a str,
    pub env: &'a HashMap<String, String>,
    pub limit: std::time::Duration,
}

/// Run a `command-prints@1` program: its first output line is the id. It
/// starts with `env` only, in a process group of its own (a session of its
/// own, [`crate::bg_proc::command`]); `placed` gets its pid right after the
/// spawn (an isolated start's placement), and its `Err` ends the run. When
/// it exits, or at `limit`, what it left running in its group ends too, and
/// its output is read until `limit` at most: a child that keeps the output
/// open never holds the start.
pub fn run_prints(run: &Prints<'_>, placed: &mut dyn FnMut(u32) -> Result<(), String>) -> Result<String, String> {
    use std::io::Read;
    use std::sync::{Arc, Mutex};
    let name = run.name;
    let deadline = std::time::Instant::now() + run.limit;
    let mut cmd = crate::bg_proc::command(run.program);
    cmd.args(run.args)
        .current_dir(run.cwd)
        .env_clear()
        .envs(run.env)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("{name}: {e}"))?;
    if let Err(e) = placed(child.id()) {
        end_group(&mut child);
        return Err(e);
    }
    let got: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    if let Some(mut out) = child.stdout.take() {
        let got = got.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 1024];
            loop {
                match out.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut b = got.lock().unwrap_or_else(|p| p.into_inner());
                        let room = PRINTS_MAX_BYTES.saturating_sub(b.len());
                        b.extend_from_slice(&chunk[..n.min(room)]);
                        if b.len() >= PRINTS_MAX_BYTES {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = done_tx.send(());
        });
    }
    loop {
        match exited(&mut child) {
            Ok(true) => break,
            Ok(false) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(25)),
            Ok(false) => {
                end_group(&mut child);
                return Err(format!("{name} took more than {} s to print a conversation id", run.limit.as_secs().max(1)));
            }
            Err(e) => {
                end_group(&mut child);
                return Err(format!("{name}: {e}"));
            }
        }
    }
    // Its group ends with it (it isn't reaped yet, so the group is still
    // its own): nothing it started keeps running, or keeps its output open.
    kill_group(&child);
    let status = child.wait().map_err(|e| format!("{name}: {e}"))?;
    let finished = done_rx.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok();
    let buf = got.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if !status.success() {
        return Err(format!("{name} exited {status} instead of printing a conversation id"));
    }
    // Something outside its group still holds its output: only a whole line
    // counts.
    if !finished && !buf.contains(&b'\n') {
        return Err(format!("{name} kept its output open without printing a whole line in {} s", run.limit.as_secs().max(1)));
    }
    printed_id(&buf)
}

/// Has `child` exited? It is left unreaped (its pid, and so its group's id,
/// stays its own until [`std::process::Child::wait`]).
#[cfg(unix)]
fn exited(child: &mut std::process::Child) -> std::io::Result<bool> {
    // SAFETY: a zeroed `siginfo_t` is a valid value; `waitid` only writes it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: our own child, not reaped yet (WNOWAIT leaves it so).
    let r = unsafe { libc::waitid(libc::P_PID, child.id() as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    if r == -1 {
        let e = std::io::Error::last_os_error();
        return if e.kind() == std::io::ErrorKind::Interrupted { Ok(false) } else { Err(e) };
    }
    #[cfg(target_os = "linux")]
    // SAFETY: waitid filled it for a child that changed state, or left it zeroed.
    let pid = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let pid = info.si_pid;
    Ok(pid != 0 || info.si_signo == libc::SIGCHLD)
}

#[cfg(not(unix))]
fn exited(child: &mut std::process::Child) -> std::io::Result<bool> {
    child.try_wait().map(|s| s.is_some())
}

/// Kill the process group `child` leads. Called only while `child` is not
/// reaped, so the group id can't be another's.
fn kill_group(child: &std::process::Child) {
    #[cfg(unix)]
    // SAFETY: the group of our own unreaped child.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// End `child` and its group, and reap it.
fn end_group(child: &mut std::process::Child) {
    kill_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

// ── we-choose@1: an id that doesn't count yet ───────────────────────

/// The `app_settings` key that keeps a `we-choose@1` id that doesn't count
/// yet past its tab row (an archived sidecar has none).
pub fn unconfirmed_key(cid: &str) -> String {
    format!("sidecar.unconfirmed:{cid}")
}

/// Keep `cid` (a sidecar of workspace `project_id`) as not counting yet,
/// since `since`. Records of chats and workspaces gone for good go first
/// ([`prune_unconfirmed`]).
pub fn mark_unconfirmed(conn: &Connection, cid: &str, since: i64, project_id: &str) -> rusqlite::Result<()> {
    prune_unconfirmed(conn)?;
    conn.execute("INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)", rusqlite::params![unconfirmed_key(cid), format!("{since}|{project_id}")])?;
    Ok(())
}

/// When `cid` started without counting yet; `None`: it counted, or was
/// never kept.
pub fn unconfirmed_since(conn: &Connection, cid: &str) -> Option<i64> {
    let v: Option<String> = conn.query_row("SELECT value FROM app_settings WHERE key = ?1", rusqlite::params![unconfirmed_key(cid)], |r| r.get(0)).ok().flatten();
    v?.split('|').next()?.trim().parse().ok()
}

/// `cid` counts: it isn't kept any more.
pub fn forget_unconfirmed(conn: &Connection, cid: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM app_settings WHERE key = ?1", rusqlite::params![unconfirmed_key(cid)]).map(|_| ())
}

/// Drop the records of ids whose chat is gone for good (no Chats name and
/// no tab row has it), or whose workspace is.
pub fn prune_unconfirmed(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM app_settings WHERE key LIKE 'sidecar.unconfirmed:%' AND ( \
             (instr(value, '|') > 0 AND NOT EXISTS (SELECT 1 FROM projects p WHERE p.id = substr(app_settings.value, instr(app_settings.value, '|') + 1))) \
             OR (NOT EXISTS (SELECT 1 FROM chat_session_names n WHERE n.session_id = substr(app_settings.key, 21)) \
                 AND NOT EXISTS (SELECT 1 FROM workspace_tab_sessions t WHERE t.session_id = substr(app_settings.key, 21))))",
        [],
    )
}

// ── file-pattern@1 ───────────────────────────────────────────────────

/// Does `name` match `pattern` (`*` any run, `?` any one byte)? Linear:
/// one pass with a single place to go back to (the last `*`).
pub(crate) fn glob_match(pattern: &[u8], name: &[u8]) -> bool {
    let (mut p, mut n) = (0usize, 0usize);
    // The last `*` seen, and where in `name` it began to match.
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(b'?') => {
                p += 1;
                n += 1;
            }
            Some(c) if *c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                // That `*` takes one more byte.
                Some((sp, sn)) => {
                    p = sp + 1;
                    n = sn + 1;
                    star = Some((sp, sn + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p.min(pattern.len())..].iter().all(|c| *c == b'*')
}

/// The most files a pattern looks at.
const PATTERN_MAX_FILES: usize = 5_000;

/// Files matching `pattern` (`~/.tool/sessions/*.jsonl`: `*` and `?` within
/// one folder name) under `home`, with when each last changed. Links are
/// never followed. The profile's check keeps the pattern inside `reads`.
pub fn pattern_files(pattern: &str, home: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let Some(rest) = pattern.strip_prefix("~/") else { return Vec::new() };
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    if parts.iter().any(|p| *p == "." || *p == "..") {
        return Vec::new();
    }
    let mut at = vec![home.to_path_buf()];
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let mut next = Vec::new();
        for dir in &at {
            if !part.contains(['*', '?']) {
                next.push(dir.join(part));
                continue;
            }
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                if next.len() >= PATTERN_MAX_FILES {
                    break;
                }
                if glob_match(part.as_bytes(), e.file_name().to_string_lossy().as_bytes()) {
                    next.push(e.path());
                }
            }
        }
        at = next
            .into_iter()
            .filter(|p| match std::fs::symlink_metadata(p) {
                Ok(m) if last => m.is_file(),
                Ok(m) => m.is_dir(),
                Err(_) => false,
            })
            .collect();
    }
    at.into_iter()
        .filter_map(|p| {
            let t = std::fs::symlink_metadata(&p).ok()?.modified().ok()?;
            Some((p, t))
        })
        .collect()
}

/// A file's conversation id: its name without its last extension.
pub fn id_of_file(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    safe_id(&stem).then_some(stem)
}

/// Ids of every file `pattern` matches now (taken right before a spawn, so
/// adoption never takes an older one).
pub fn file_pattern_ids(pattern: &str, home: &Path) -> HashSet<String> {
    pattern_files(pattern, home).iter().filter_map(|(p, _)| id_of_file(p)).collect()
}

/// The conversation a fresh sidecar started under `pattern`: files changed
/// at or after `since`, not in `exclude` (there before it started, or
/// another chat's). The one whose first 256 KiB holds `marker` wins; without
/// a marked one, a lone new file when `allow_unmarked`. A file is opened as
/// a program's is ([`crate::models::review::open_plain`]): never through a
/// link, never waiting on a FIFO, a plain file only.
pub fn adopt_file_pattern(pattern: &str, home: &Path, since: std::time::SystemTime, exclude: &HashSet<String>, marker: &str, allow_unmarked: bool) -> Option<String> {
    let found: Vec<(String, bool)> = pattern_files(pattern, home)
        .into_iter()
        .filter(|(_, t)| *t >= since)
        .filter_map(|(p, _)| {
            let id = id_of_file(&p)?;
            if exclude.contains(&id) {
                return None;
            }
            Some((id, head_holds(&p, marker)?))
        })
        .collect();
    let marked: Vec<&(String, bool)> = found.iter().filter(|(_, m)| *m).collect();
    match marked.len() {
        1 => return Some(marked[0].0.clone()),
        0 => {}
        _ => return None,
    }
    (allow_unmarked && found.len() == 1).then(|| found[0].0.clone())
}

/// Does the first 256 KiB of the file `p` hold `marker`? `None`: it is no
/// plain file now (a link, a FIFO or a folder put in its place since it was
/// listed), or it can't be read.
pub(crate) fn head_holds(p: &Path, marker: &str) -> Option<bool> {
    use std::io::Read;
    let f = crate::models::review::open_plain(p).ok()?;
    let mut head = Vec::new();
    f.take(256 * 1024).read_to_end(&mut head).ok()?;
    Some(String::from_utf8_lossy(&head).contains(marker))
}

/// Is `sid` still one of the files of `pattern`?
pub fn file_pattern_has(pattern: &str, home: &Path, sid: &str) -> bool {
    file_pattern_ids(pattern, home).contains(sid)
}

/// `hook-field@1`: the id in a hook's payload, at its top level or under
/// `payload`.
pub fn hook_field_id(body: &[u8], field: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let pick = |o: &serde_json::Value| o.get(field).and_then(|x| x.as_str()).map(str::trim).map(str::to_string);
    pick(&v).or_else(|| v.get("payload").and_then(pick)).filter(|id| safe_id(id))
}

// ── --model, skip approvals, secrets ─────────────────────────────────

/// `args` with `flag model` (any earlier `flag <v>` / `flag=<v>` gone).
pub fn splice_model(args: &[String], flag: &str, model: &str) -> Result<Vec<String>, SidecarError> {
    if !crate::models::local::fair_name(model) || model.contains("k2v://") {
        return Err(SidecarError::new("bad_request", 400, format!("'{model}' is not a model name")));
    }
    let eq = format!("{flag}=");
    let mut out = Vec::with_capacity(args.len() + 2);
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag && i + 1 < args.len() {
            i += 2;
            continue;
        }
        if args[i].starts_with(&eq) {
            i += 1;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out.push(flag.to_string());
    out.push(model.to_string());
    Ok(out)
}

/// The flags of a declared word list (a profile's `skipApprovals`, a
/// preset's `danger_flags`): a word starting with `-` is a flag, and the
/// one word after it that doesn't is its value (`["--approval-mode",
/// "yolo"]` is one flag), as is what follows a `=` in it (`"--mode=auto"`
/// is `--mode auto`). Any other word is a flag of its own.
pub fn declared_flags(declared: &[String]) -> Vec<(&str, Option<&str>)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < declared.len() {
        let word = declared[i].as_str();
        if let Some((flag, value)) = word.split_once('=').filter(|(f, _)| f.starts_with('-') && f.len() > 1) {
            out.push((flag, Some(value)));
            i += 1;
            continue;
        }
        let value = declared.get(i + 1).map(String::as_str).filter(|v| word.starts_with('-') && !v.starts_with('-'));
        out.push((word, value));
        i += if value.is_some() { 2 } else { 1 };
    }
    out
}

/// The skip-approval flags K5 knows for any harness (beside each preset's
/// own), as a declared list ([`declared_flags`]).
pub fn fixed_skip_flags() -> Vec<String> {
    let mut out: Vec<String> = vec!["--approval-mode".into(), "yolo".into()];
    out.extend(crate::sidecar::SKIP_APPROVAL_FLAGS.iter().map(|f| f.to_string()));
    out
}

/// How a declared flag is looked for in an argument list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// To take it out of a start that may not skip approvals: every form.
    Strip,
    /// A start's own arguments, to refuse one that skips approvals: every
    /// form, whatever value it is given (`--yolo=false` too).
    Launch,
    /// An agent's own session, to give it skip power: only a form that
    /// really turns it on (`--yolo`, `--yolo=true`; never `--yolo=false`).
    Own,
}

/// `true`, `1`, `yes`, `on`, in any case.
fn turns_on(v: &str) -> bool {
    ["true", "1", "yes", "on"].iter().any(|t| v.trim().eq_ignore_ascii_case(t))
}

/// How many words of `args` from `i` the declared flag `flag` (`value`)
/// is: 0, 1 or 2.
fn words_of(args: &[String], i: usize, flag: &str, value: Option<&str>, look: Look) -> usize {
    let word = args[i].as_str();
    let joined = word.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')).filter(|_| flag.starts_with('-'));
    // A value K5 refuses is told by any case; one that gives power, exactly.
    let same = |a: &str, b: &str| if look == Look::Own { a == b } else { a.trim().eq_ignore_ascii_case(b.trim()) };
    match value {
        None if word == flag => 1,
        None => match joined {
            Some(v) if look == Look::Own => usize::from(turns_on(v)),
            Some(_) => 1,
            None => 0,
        },
        Some(v) => {
            if word == flag && args.get(i + 1).is_some_and(|n| same(n.as_str(), v)) {
                2
            } else if joined.is_some_and(|j| same(j, v)) || (word == flag && turns_on(v)) {
                // `--yolo=true` declared: `--yolo` alone is it too.
                1
            } else {
                0
            }
        }
    }
}

/// `args` with every declared flag of `declared` found (`look`) taken
/// out, and whether one was.
fn scan(args: &[String], declared: &[String], look: Look) -> (Vec<String>, bool) {
    let flags = declared_flags(declared);
    let mut out = Vec::with_capacity(args.len());
    let mut found = false;
    let mut i = 0;
    'next: while i < args.len() {
        for (flag, value) in &flags {
            let n = words_of(args, i, flag, *value, look);
            if n > 0 {
                found = true;
                i += n;
                continue 'next;
            }
        }
        out.push(args[i].clone());
        i += 1;
    }
    (out, found)
}

/// `args` without the harness's declared skip-approval flags
/// ([`declared_flags`]): a one-word flag as it is or as `flag=<any>`, a
/// two-word one as the pair or as `flag=value`. A word of a pair met alone
/// (`--model yolo`) stays.
pub fn strip_declared(args: &[String], declared: &[String]) -> Vec<String> {
    scan(args, declared, Look::Strip).0
}

/// Do an agent's own `args` turn on one of `declared`'s flags? Only a form
/// that turns it on counts: `--yolo` or `--yolo=true`, never
/// `--yolo=false`, and a pair only whole.
pub fn carries_declared(args: &[String], declared: &[String]) -> bool {
    scan(args, declared, Look::Own).1
}

/// Does a start's `args` name one of `declared`'s flags in any form
/// (`--yolo=<any>`, the pair, `flag=value`)? For refusing one, so any
/// value counts.
pub fn launch_declares(args: &[String], declared: &[String]) -> bool {
    scan(args, declared, Look::Launch).1
}

/// Every declared skip-approval list on this server, each on its own: every
/// preset's `danger_flags` and every shipped profile's `skipApprovals`.
pub fn declared_lists(conn: &Connection) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = AgentPreset::list(conn).unwrap_or_default().iter().map(danger_flags_of).filter(|d| !d.is_empty()).collect();
    for s in shipped::all() {
        if let Ok(c) = crate::models::parse(&s.file(&s.id).to_string()) {
            if !c.profile.launch.skip_approvals.is_empty() {
                out.push(c.profile.launch.skip_approvals);
            }
        }
    }
    out
}

/// Does a start's `args` skip approvals: a flag K5 knows or one of
/// `lists` ([`declared_lists`]), in any form ([`launch_declares`])?
pub fn launch_skips(args: &[String], lists: &[Vec<String>]) -> bool {
    launch_declares(args, &fixed_skip_flags()) || lists.iter().any(|d| launch_declares(args, d))
}

/// Does an agent's own session skip approvals: a flag K5 knows or one of
/// `lists`, turned on ([`carries_declared`])?
pub fn own_skips(args: &[String], lists: &[Vec<String>]) -> bool {
    carries_declared(args, &fixed_skip_flags()) || lists.iter().any(|d| carries_declared(args, d))
}

/// Of `needs`, the names neither the start's environment, the vault nor
/// this computer's own environment give.
pub fn missing_secrets(needs: &[String], given: &dyn Fn(&str) -> bool) -> Vec<String> {
    needs.iter().filter(|n| !given(n)).cloned().collect()
}

// ── k5 sidecar harnesses ─────────────────────────────────────────────

/// One harness `sidecar new --harness <id>` takes now.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub source: &'static str,
    pub program: String,
    pub installed: bool,
    pub resumable: bool,
    pub local: bool,
    pub model_flag: bool,
    pub default: bool,
}

/// What `k5 sidecar harnesses` lists: the built-ins (in their order), then
/// every other harness by id; and the ids of the terminal-only ones.
/// `system`: is the program found a system install?
pub fn list(conn: &Connection, system: &dyn Fn(&Path) -> Result<(), String>) -> Result<(Vec<Listed>, Vec<String>), String> {
    let presets: Vec<AgentPreset> = AgentPreset::list(conn).map_err(|e| e.to_string())?.into_iter().filter(|p| p.enabled == 1).collect();
    let first = |cmd: &str| crate::workspace::agent_resolve::parse_command_string(cmd);
    let mut out = Vec::new();
    for provider in crate::sidecar::SUPPORTED_PROVIDERS {
        let Some(p) = presets.iter().find(|p| crate::sidecar::supported_provider(&first(&p.command).0).is_some_and(|a| a.provider == *provider)) else {
            continue;
        };
        let program = first(&p.command).0;
        out.push(Listed {
            id: provider.to_string(),
            name: p.label.clone(),
            source: Source::BuiltIn.as_str(),
            installed: crate::sidecar::resolve_binary(&program).is_some(),
            program,
            resumable: true,
            local: false,
            model_flag: true,
            default: false,
        });
    }
    let mut rest = Vec::new();
    let mut terminal = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    for p in &presets {
        let program = first(&p.command).0;
        if crate::sidecar::supported_provider(&program).is_some() {
            continue;
        }
        taken.insert(p.id.clone());
        if p.is_built_in != 0 {
            // A stock row of a program K5 ships a profile for is listed as
            // that profile, below.
            match shipped_of_stock_program(p) {
                Some(s) if s.agent && stock_as_shipped(p) => {
                    taken.remove(&p.id);
                }
                // Changed: a terminal only, and never listed as the
                // shipped profile too (its name reaches this row).
                Some(s) => {
                    taken.insert(s.id.clone());
                    terminal.push(s.id);
                }
                // By its name, which --harness takes too (any case): a
                // stock row's own id is a uuid nobody types.
                None => terminal.push(p.label.to_lowercase()),
            }
            continue;
        }
        match custom_of_row(conn, p) {
            Ok((c, _)) => rest.push(Listed {
                id: c.id.clone(),
                name: c.name.clone(),
                source: c.source.as_str(),
                installed: (Path::new(&program).is_absolute() && Path::new(&program).is_file()) || crate::sidecar::resolve_binary(&program).is_some(),
                program,
                resumable: c.resumable(),
                local: c.local,
                model_flag: c.model_flag.is_some(),
                default: false,
            }),
            Err(_) => terminal.push(p.id.clone()),
        }
    }
    for s in shipped::all() {
        if taken.contains(&s.id) {
            continue;
        }
        if !s.agent {
            if !terminal.contains(&s.id) {
                terminal.push(s.id.clone());
            }
            continue;
        }
        let Ok(c) = crate::models::parse(&s.file(&s.id).to_string()) else { continue };
        let p = c.profile;
        let found = p.find.iter().find_map(|f| crate::sidecar::resolve_binary(f));
        let custom = of_profile(&s.id, &s.name, Source::Shipped, &p, &[]);
        rest.push(Listed {
            id: s.id.clone(),
            name: s.name.clone(),
            source: Source::Shipped.as_str(),
            installed: found.as_deref().is_some_and(|f| system(f).is_ok()),
            // Its name only: where a program K5 ships a profile for is
            // found on this computer is nobody's business on the list.
            program: bare_name(found.as_deref().unwrap_or(Path::new(&p.find[0]))),
            resumable: custom.resumable(),
            local: custom.local,
            model_flag: custom.model_flag.is_some(),
            default: false,
        });
    }
    rest.sort_by(|a, b| a.id.cmp(&b.id));
    terminal.sort();
    terminal.dedup();
    out.extend(rest);
    Ok((out, terminal))
}

/// A program's file name, without the folder it is in.
fn bare_name(program: &Path) -> String {
    program.file_name().map_or_else(|| program.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
#[path = "sidecar_driver_tests.rs"]
mod tests;
