//! `k2 model …`: the models on this server, what could be added,
//! and an agent's way from a draft to a person's yes.
//!
//! One route, [`RUN`], takes the words as they were typed
//! ([`crate::model_words`]) and answers with the text to print and the code
//! to end with, so both command lines say the same thing. The rest of the
//! answer is the same facts as JSON.
//!
//! **Who.** An agent (any session of its workspace) drafts, tests and asks;
//! its drafts are its own. An Owner or an Admin does the same, on any
//! draft, and adds or removes at once. Anyone signed in may look (`list`,
//! `show`). Adding is a person's: from an agent, `add` and `remove` put up a
//! card ([`crate::permission::actions::models`]).
//!
//! Nothing here starts a program but `test` ([`crate::model_test`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::schema::AgentPreset;
use k2_core::models::engine::{Level, TestResult, Tested};
use k2_core::models::local::{self, Fit};
use k2_core::models::profile::Profile;
use k2_core::models::store::{self, Author, State, Stored, StoreError};
use k2_core::models::{review, settings, shipped, CustomModel};
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::caller_who::Who;
use crate::cli_response::CliResponse;
use crate::model_find;
use crate::model_words::{self, Cmd, Draft};

pub const RUN: &str = "/cli/models/run";
/// A profile file and the words around it.
pub const MAX_BODY: usize = 128 * 1024;
/// How long one look at a running test waits for news.
const WAIT: Duration = Duration::from_secs(20);

pub fn is_route(p: &str) -> bool {
    p == RUN
}

/// The text to print, the code to end with, and the facts.
type Said = Result<(String, Value), No>;

/// A refusal: the HTTP status, a code, what to do, and the code to end with.
#[derive(Debug)]
pub(crate) struct No {
    status: &'static str,
    code: &'static str,
    hint: String,
    exit: u8,
}

fn no(status: &'static str, code: &'static str, exit: u8, hint: impl Into<String>) -> No {
    No { status, code, hint: hint.into(), exit }
}

fn typed(hint: impl Into<String>) -> No {
    no("400 Bad Request", "usage", 2, hint)
}

fn not_found(hint: impl Into<String>) -> No {
    no("404 Not Found", "not_found", 4, hint)
}

fn not_now(code: &'static str, hint: impl Into<String>) -> No {
    no("409 Conflict", code, 1, hint)
}

fn forbidden(code: &'static str, hint: impl Into<String>) -> No {
    no("403 Forbidden", code, 3, hint)
}

impl From<StoreError> for No {
    fn from(e: StoreError) -> No {
        match e {
            StoreError::Problems(p) => typed(problems(&p)),
            StoreError::NotFound => not_found("there is no such draft"),
            other => not_now("store", other.to_string()),
        }
    }
}

fn problems(p: &[k2_core::models::Problem]) -> String {
    let lines: Vec<String> = p.iter().map(settings::named).collect();
    format!("nothing was saved:\n  {}", lines.join("\n  "))
}

/// The caller as far as models go.
struct Caller {
    /// The agent's workspace; `None`: a person.
    ws: Option<String>,
    session: String,
    /// The audit name: `owner`, `login:<user>`, `agent:<id>`.
    by: String,
    /// The folder a test runs in.
    folder: Option<String>,
    admin: bool,
    owner: bool,
    /// An agent in a sandbox (microVM): nothing it asks for runs or looks
    /// outside it.
    sandboxed: bool,
    /// A person on a paired phone: what takes the Owner at a computer waits.
    phone: bool,
}

impl Caller {
    /// Whose tests these are: one at a time each.
    fn tester(&self) -> String {
        self.ws.clone().unwrap_or_else(|| self.by.clone())
    }
}

// ── the door ─────────────────────────────────────────────────────────

/// The TCP door: the body capped, the caller told from its credential.
pub(crate) async fn serve_tcp(stream: &mut tokio::net::TcpStream, buf: &mut [u8], is_post: bool, query: &str, bearer: Option<&str>, owner_token: &str) -> bool {
    use crate::routes::http;
    if !http::require_post(stream, buf, is_post).await {
        return false;
    }
    let body = match http::read_post_body_capped(stream, buf, MAX_BODY).await {
        Ok(b) => b,
        Err(refused) => {
            let r = too_large();
            http::refuse_body_too_large(stream, &refused, r.status, r.content_type, &r.body).await;
            return false;
        }
    };
    let who = crate::caller_who::who_from_tcp(query, bearer, owner_token);
    let phone = crate::agent_access::phone_of(crate::agent_access::presented(query, bearer)).is_some();
    let r = crate::rt::spawn_blocking(move || handle_from(&who, phone, true, &body))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    http::send_response(stream, r.status, r.content_type, &r.body).await;
    true
}

pub fn too_large() -> CliResponse {
    refusal(no("413 Payload Too Large", "too_large", 2, "a model's file is at most 64 KB"))
}

fn refusal(n: No) -> CliResponse {
    CliResponse {
        status: n.status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": n.code, "hint": n.hint }, "exit": n.exit }).to_string(),
    }
}

/// `{"args": […], "file": "…", "cwd": "…"}`, by who sends it.
pub fn handle(who: &Who, is_post: bool, body: &[u8]) -> CliResponse {
    handle_from(who, false, is_post, body)
}

/// [`handle`], from a paired phone or not.
fn handle_from(who: &Who, phone: bool, is_post: bool, body: &[u8]) -> CliResponse {
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    let body: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return CliResponse::bad_request(format!("not JSON: {e}")),
    };
    let caller = match caller(who, body["cwd"].as_str()) {
        Ok(c) => Caller { phone, ..c },
        Err(n) => return refusal(n),
    };
    let args: Vec<String> = body["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let said = model_words::read(&args).map_err(typed).and_then(|cmd| run(&caller, cmd, body["file"].as_str()));
    match said {
        Ok((text, mut facts)) => {
            facts["ok"] = true.into();
            facts["text"] = text.into();
            CliResponse::ok_json(facts.to_string())
        }
        Err(n) => refusal(n),
    }
}

fn caller(who: &Who, cwd: Option<&str>) -> Result<Caller, No> {
    let person = |by: String| Caller {
        ws: None,
        session: String::new(),
        by,
        folder: cwd.map(str::to_string),
        admin: who.is_admin(),
        owner: who.is_owner(),
        sandboxed: false,
        phone: false,
    };
    match who {
        Who::Owner => Ok(person("owner".into())),
        Who::Login { username, .. } => Ok(person(format!("login:{username}"))),
        // A shell tab inside the app is its workspace's agent.
        Who::Agent { project_id, session_id } | Who::Shell { project_id, session_id } => Ok(Caller {
            ws: Some(project_id.clone()),
            session: session_id.clone(),
            by: format!("agent:{project_id}"),
            folder: crate::caller_who::ws_by_id(project_id).map(|w| w.path),
            admin: false,
            owner: false,
            sandboxed: sandboxed(session_id),
            phone: false,
        }),
        Who::Wrong => Err(forbidden("wrong_credential", "this credential isn't for models")),
        Who::Invalid => Err(forbidden("forbidden", "invalid or missing token")),
    }
}

/// Is this live session an agent in a microVM? A session that's gone is
/// not (its passport still names its workspace, as everywhere else).
fn sandboxed(session_id: &str) -> bool {
    crate::v2_session_map::snapshot()
        .into_iter()
        .find(|(_, s)| s.session_id.to_string() == session_id)
        .is_some_and(|(_, s)| matches!(s.sandbox, k2_core::terminal::SandboxSpec::Microvm))
}

fn run(c: &Caller, cmd: Cmd, file: Option<&str>) -> Said {
    let looks = matches!(cmd, Cmd::List | Cmd::Show { .. });
    if c.ws.is_none() && !c.admin && !looks {
        return Err(forbidden("role_required", "adding and changing models takes an owner or an admin of this server"));
    }
    // A test starts a program on this server, and finding or naming an LLM
    // asks model servers on its network: neither from inside a sandbox.
    let reaches_out = match &cmd {
        Cmd::Find { .. } | Cmd::Test { .. } => true,
        Cmd::Draft(d) => d.llm.is_some(),
        _ => false,
    };
    if c.sandboxed && reaches_out {
        return Err(forbidden(
            "sandboxed",
            format!("you run in a sandbox, and this would start a program or ask model servers outside it. Ask your person to run it at the server: {CLI_NAME} model …"),
        ));
    }
    match cmd {
        Cmd::List => list(c),
        Cmd::Find { server } => find(c, server.as_deref()),
        Cmd::Draft(d) => draft(c, d, file),
        Cmd::Discard { id } => discard(c, &id),
        Cmd::Test { id, minutes } => test(c, &id, minutes),
        Cmd::Wait { run, seen } => wait(c, &run, seen),
        Cmd::Add { id, why, to, anyway } => add(c, &id, &why, &to, anyway),
        Cmd::Remove { id, why, to } => remove(c, &id, &why, &to),
        Cmd::Show { id, file } => show(c, &id, file),
    }
}

// ── who uses a model ─────────────────────────────────────────────────

/// Who a change to a model touches.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Use {
    /// Agents whose own model it is: their new chats start on it.
    pub set_to: Vec<String>,
    /// Agents with a chat on it now; one name for each chat.
    pub running: Vec<String>,
    /// Agents with no model of their own start on it.
    pub server_default: bool,
}

/// The preset a saved default (`word`) means: by its id, else its name, else
/// its program, as `agent_resolve` reads it.
fn meant<'a>(all: &'a [AgentPreset], word: &str) -> Option<&'a AgentPreset> {
    let word = word.trim();
    let on = || all.iter().filter(|p| p.enabled != 0);
    let program = |p: &AgentPreset| settings::words(&p.command).first().is_some_and(|c| c == word);
    on().find(|p| p.id == word).or_else(|| on().find(|p| p.label.trim().eq_ignore_ascii_case(word))).or_else(|| on().find(|p| program(p)))
}

pub(crate) fn used_by(conn: &Connection, id: &str) -> Result<Use, String> {
    let all = AgentPreset::list(conn).map_err(|e| e.to_string())?;
    let is_it = |word: &str| meant(&all, word).is_some_and(|p| p.id == id);
    let mut st = conn.prepare("SELECT id, default_agent FROM projects WHERE TRIM(COALESCE(default_agent, '')) <> '' ORDER BY name").map_err(|e| e.to_string())?;
    let set = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(|e| e.to_string())?;
    let ids: Vec<String> = set.into_iter().filter(|(_, word)| is_it(word)).map(|(ws, _)| ws).collect();
    let name = |ws: &str| k2_core::workspace_session_handles::workspace_address_name(conn, ws).unwrap_or_else(|_| ws.to_string());
    let mut running: Vec<String> = crate::v2_session_map::snapshot()
        .into_iter()
        .filter(|(_, s)| s.is_child_alive() && crate::session_preset::of(&s.session_id).as_deref() == Some(id))
        .map(|(key, s)| {
            let cwd = s.cwd.as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
            k2_core::workspace::agent_identity::resolve_project_id(conn, &cwd).map_or(key, |ws| name(&ws))
        })
        .collect();
    running.sort();
    Ok(Use { set_to: ids.iter().map(|ws| name(ws)).collect(), running, server_default: is_it(&k2_core::app_settings::load().default_agent) })
}

/// What an agent without a model of its own starts on once `gone` is gone.
pub(crate) fn fallback_name(conn: &Connection, gone: &str) -> String {
    let default = k2_core::app_settings::load().default_agent;
    let mut all = AgentPreset::list(conn).unwrap_or_default();
    all.retain(|p| p.id != gone);
    meant(&all, &default).map_or_else(|| "Claude".into(), |p| p.label.clone())
}

impl Use {
    fn count(&self) -> usize {
        let mut all: Vec<&String> = self.set_to.iter().chain(&self.running).collect();
        all.sort();
        all.dedup();
        all.len()
    }

    /// Who uses it, one line each; with `gone`, what a removal means.
    pub fn lines(&self, after: Option<&str>) -> Vec<String> {
        let names = |v: &[String]| {
            let mut v = v.to_vec();
            v.dedup();
            v.join(", ")
        };
        let mut out = Vec::new();
        if self.server_default {
            let then = after.map(|a| format!(" After it is removed, they start on {a}.")).unwrap_or_default();
            out.push(format!("It is this server's default model: agents with no model of their own start on it.{then}"));
        }
        if !self.set_to.is_empty() {
            let then = after.map(|a| format!(" After it is removed, their next chat starts on {a}.")).unwrap_or_default();
            out.push(format!("Set to it: {}.{then}", names(&self.set_to)));
        }
        if !self.running.is_empty() {
            let then = if after.is_some() { " Those chats keep running until they stop." } else { "" };
            let chats = if self.running.len() == 1 { "1 chat".to_string() } else { format!("{} chats", self.running.len()) };
            out.push(format!("Running on it now: {chats} ({}).{then}", names(&self.running)));
        }
        if out.is_empty() {
            out.push("No agent uses it.".into());
        }
        out
    }
}

// ── looking ──────────────────────────────────────────────────────────

fn newest_of(conn: &Connection, id: &str) -> Result<Option<Stored>, No> {
    settle(conn, store::newest(conn, id)?)
}

/// A revision whose card is over without a yes (denied, expired, gone with
/// its workspace) is a draft again.
fn settle(conn: &Connection, s: Option<Stored>) -> Result<Option<Stored>, No> {
    let s = match s {
        Some(s) if s.state == State::Waiting => s,
        other => return Ok(other),
    };
    if crate::permission::actions::models::open_card(&s).is_some() {
        return Ok(Some(s));
    }
    store::reopen(conn, &s.id, s.revision)?;
    Ok(store::get(conn, &s.id, s.revision)?)
}

/// Is this draft the caller's to see and change?
fn mine(c: &Caller, s: &Stored) -> bool {
    match &c.ws {
        Some(ws) => s.workspace_id.as_ref() == Some(ws),
        None => c.admin,
    }
}

fn preset(conn: &Connection, word: &str) -> Result<Option<AgentPreset>, No> {
    match AgentPreset::get(conn, word) {
        Ok(p) => return Ok(Some(p)),
        Err(rusqlite::Error::QueryReturnedNoRows) => {}
        Err(e) => return Err(not_now("store", e.to_string())),
    }
    let all = AgentPreset::list(conn).map_err(|e| not_now("store", e.to_string()))?;
    let named: Vec<&AgentPreset> = all.iter().filter(|p| p.label.eq_ignore_ascii_case(word)).collect();
    if let [one] = named.as_slice() {
        return Ok(Some((*one).clone()));
    }
    // A built-in by its program, as `list` shows it.
    Ok(all.iter().find(|p| p.is_built_in != 0 && shown_id(p) == word).cloned())
}

/// What an added model does, in a word or two.
fn does(conn: &Connection, p: &AgentPreset) -> &'static str {
    if p.is_built_in != 0 {
        // Some this server lists are only started: nothing of them is known.
        let known = k2_core::workspace_session_handles::is_harness_command(settings::words(&p.command).first().map(String::as_str));
        return if known { Level::Full } else { Level::Terminal }.label();
    }
    CustomModel::load(conn, &p.id).ok().flatten().map_or(Level::Terminal, |m| m.level).label()
}

fn does_words(level: &str) -> String {
    match level {
        "Terminal only" => "A terminal only: it isn't written to, and never answers in a Thread.".into(),
        "Threads" => "It answers in Threads.".into(),
        other => format!("What works: {other}."),
    }
}

/// The word a person types for it: a built-in's program, as its own id is a
/// number nobody types.
fn shown_id(p: &AgentPreset) -> String {
    match p.is_built_in {
        0 => p.id.clone(),
        _ => settings::words(&p.command).into_iter().next().unwrap_or_else(|| p.id.clone()),
    }
}

fn list(c: &Caller) -> Said {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let presets = AgentPreset::list(&conn).map_err(|e| not_now("store", e.to_string()))?;
    let (mut rows, mut facts) = (Vec::new(), Vec::new());
    for p in presets.iter().filter(|p| p.enabled != 0) {
        let u = used_by(&conn, &p.id).map_err(|e| not_now("store", e))?;
        let users = match u.count() {
            0 => "no agent".to_string(),
            1 => "1 agent".to_string(),
            n => format!("{n} agents"),
        };
        let users = if u.server_default { format!("{users}, the server's default") } else { users };
        rows.push([shown_id(p), p.label.clone(), does(&conn, p).to_string(), users]);
        facts.push(json!({ "id": p.id, "name": p.label, "builtIn": p.is_built_in != 0, "does": does(&conn, p), "usedBy": u }));
    }
    let off = presets.iter().filter(|p| p.enabled == 0).count();
    let mut text = format!("On this server, ready to use:\n{}", table(&rows));
    if off > 0 {
        text.push_str(&format!("\n  ({off} more are turned off)"));
    }
    let mut drafts = Vec::new();
    for s in store::all(&conn)? {
        let Some(s) = settle(&conn, Some(s))? else { continue };
        if !matches!(s.state, State::Draft | State::Waiting) || !mine(c, &s) {
            continue;
        }
        let (word, next) = stage(&s);
        drafts.push([s.id.clone(), word, next, String::new()]);
        facts.push(json!({ "id": s.id, "draft": true, "state": s.state.as_str() }));
    }
    if !drafts.is_empty() {
        text.push_str(&format!("\n\n{}, not on the server:\n{}", if c.ws.is_some() { "Your drafts" } else { "Drafts" }, table(&drafts)));
    }
    text.push_str(&format!("\n\nMore about one: {CLI_NAME} model show <id>. What could be added: {CLI_NAME} model find"));
    Ok((text, json!({ "models": facts })))
}

/// Where a draft stands, and the command that takes it on.
fn stage(s: &Stored) -> (String, String) {
    let next = |verb: &str| format!("next: {CLI_NAME} model {verb} {}", s.id);
    match (s.state, tested(s)) {
        (State::Waiting, _) => ("asked, waiting for an answer".into(), String::new()),
        (_, None) => ("not tested yet".into(), next("test")),
        (_, Some(t)) if t.works => ("the test works".into(), format!("{} --why \"...\"", next("add"))),
        _ => ("the test failed".into(), next("show")),
    }
}

fn table(rows: &[[String; 4]]) -> String {
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let w = [width(0), width(1), width(2)];
    let pad = |s: &str, n: usize| format!("{s}{}", " ".repeat(n.saturating_sub(s.chars().count())));
    rows.iter().map(|r| format!("  {}  {}  {}  {}", pad(&r[0], w[0]), pad(&r[1], w[1]), pad(&r[2], w[2]), r[3]).trim_end().to_string()).collect::<Vec<_>>().join("\n")
}

fn tested(s: &Stored) -> Option<Tested> {
    serde_json::from_str(s.tested.as_deref()?).ok()
}

fn read(s: &Stored) -> Result<Profile, No> {
    Ok(k2_core::models::parse(&s.text).map_err(|p| not_now("broken", format!("the file of {} can't be read: {}", s.id, problems(&p))))?.profile)
}

fn setting_lines(p: &Profile) -> String {
    settings::list(p).iter().map(|(k, v)| format!("  {k:<19} {v}")).collect::<Vec<_>>().join("\n")
}

/// What matters right after a draft: its program, its LLM, its name, and what
/// was set on this line. `show` has the rest.
fn draft_lines(p: &Profile, d: &Draft) -> String {
    let all = settings::list(p);
    let get = |name: &str| all.iter().find(|(k, _)| k.as_str() == name).map(|(k, v)| (k.clone(), v.clone()));
    let flag = p.versions.as_ref().map_or("--model", |v| v.flag.as_str());
    let llm = p.launch.args.iter().position(|a| a == flag).and_then(|i| p.launch.args.get(i + 1));
    let mut rows: Vec<(String, String)> = get("program").into_iter().chain(llm.map(|l| ("LLM".to_string(), l.clone()))).chain(get("name")).collect();
    for (k, v) in &d.settings {
        if !rows.iter().any(|(r, _)| r == k) {
            rows.push(get(k).unwrap_or_else(|| (k.clone(), if v.trim().is_empty() { "(taken away)".into() } else { v.clone() })));
        }
    }
    let rows = rows.iter().map(|(k, v)| format!("  {k:<19} {v}")).collect::<Vec<_>>().join("\n");
    format!("{rows}\n  All its settings: {CLI_NAME} model show {}", d.id)
}

fn test_lines(t: &Tested) -> Vec<String> {
    t.lines
        .iter()
        .map(|l| {
            let word = if l.result == TestResult::Works { "Works" } else { "Fails" };
            let first = l.text.lines().next().unwrap_or("");
            let mut s = format!("  {word:<7} {}", l.what);
            if !first.is_empty() {
                s.push_str(&format!(": {first}"));
            }
            if let Some(t) = &l.try_this {
                s.push_str(&format!("\n          Try: {t}"));
            }
            s
        })
        .collect()
}

fn change_lines(was: &Profile, now: &Profile) -> Vec<String> {
    settings::changes(was, now)
        .into_iter()
        .map(|c| format!("  {}: {} -> {}", c.setting, c.was.unwrap_or_else(|| "(not set)".into()), c.now.unwrap_or_else(|| "(not set)".into())))
        .collect()
}

fn show(c: &Caller, word: &str, file: bool) -> Said {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let live = preset(&conn, word)?;
    let id = live.as_ref().map_or(word, |p| p.id.as_str()).to_string();
    let draft = newest_of(&conn, &id)?.filter(|s| matches!(s.state, State::Draft | State::Waiting) && mine(c, s));
    let in_use = match live.as_ref().and_then(|p| Some((p.profile_id.as_ref()?, p.profile_revision?))) {
        Some((pid, rev)) => store::get(&conn, pid, rev)?,
        None => None,
    };
    if live.is_none() && draft.is_none() {
        return Err(not_found(format!("there is no model and no draft of yours called {word}. {CLI_NAME} model list shows both")));
    }
    if file {
        let text = match (&draft, &in_use, &live) {
            (Some(s), ..) => share(&s.text)?,
            (None, Some(s), _) => share(&s.text)?,
            (None, None, Some(p)) if p.is_built_in == 0 => share(&of_row(p).to_string())?,
            _ => return Err(not_now("built_in", format!("{word} comes with {PRODUCT_NAME}; there is no file to share"))),
        };
        return Ok((text, json!({})));
    }
    let mut out = Vec::new();
    let mut facts = json!({ "id": id });
    if let Some(p) = &live {
        let off = if p.enabled == 0 { ", turned off" } else { "" };
        out.push(format!("{}: {}, on this server{off}. {}", shown_id(p), p.label, does_words(does(&conn, p))));
        let profile = in_use.as_ref().map(read).transpose()?;
        match &profile {
            Some(profile) => out.push(setting_lines(profile)),
            None => out.push(format!("  command             {}", p.command)),
        }
        if let Some(found) = profile.as_ref().map_or_else(|| model_find::locate(&[settings::words(&p.command).first().cloned().unwrap_or_default()]), |q| model_find::locate(&q.find)) {
            out.push(format!("  (it is at {})", found.display()));
        } else {
            out.push("  Its program isn't installed here now.".into());
        }
        if let Some(by) = in_use.as_ref().and_then(|s| s.approved_by.clone()) {
            out.push(format!("  Allowed by {}.", by.trim_start_matches("login:")));
        }
        let u = used_by(&conn, &id).map_err(|e| not_now("store", e))?;
        out.push(format!("\n{}", u.lines(None).join("\n")));
        facts["usedBy"] = json!(u);
        facts["model"] = json!({ "name": p.label, "command": p.command, "does": does(&conn, p), "enabled": p.enabled != 0 });
    }
    if let Some(s) = &draft {
        let now = read(s)?;
        let (word, next) = stage(s);
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(format!("{} of {id}: {word}.", if live.is_some() { "Your changed draft" } else { "Your draft" }));
        match in_use.as_ref().map(read).transpose()? {
            Some(was) => out.extend(change_lines(&was, &now)),
            None => out.push(setting_lines(&now)),
        }
        if let Some(t) = tested(s) {
            out.push("Its last test:".into());
            out.extend(test_lines(&t));
        }
        if let Some(why) = crate::permission::actions::models::last_answer(s) {
            out.push(why);
        }
        if !next.is_empty() {
            let n = next.trim_start_matches("next: ");
            out.push(format!("Next: {}", if n.contains(" show ") { format!("{CLI_NAME} model draft {id} <setting>=<value>, then test again") } else { n.to_string() }));
        }
        facts["draft"] = json!({ "state": s.state.as_str(), "revision": s.revision, "settings": settings::list(&now), "tested": tested(s) });
    }
    Ok((out.join("\n"), facts))
}

/// A model's file for another server: no path that names a person here (a
/// program by its name, never by this server's folder), and no pin.
fn share(text: &str) -> Result<String, No> {
    let mut v: Value = serde_json::from_str(text).map_err(|e| not_now("broken", e.to_string()))?;
    let home = k2_core::paths::home_dir().map(|h| h.to_string_lossy().into_owned()).filter(|h| h.len() > 1);
    if let Some(p) = v["program"].as_object_mut() {
        p.remove("sha256");
        p.remove("inPlace");
        if let Some(find) = p.get_mut("find").and_then(Value::as_array_mut) {
            // The names it is found by on any server; a path only by its name
            // when it has no other.
            let named = |f: &Value| f.as_str().is_some_and(|s| !s.contains(['/', '\\']));
            if find.iter().any(named) {
                find.retain(named);
            }
            for f in find.iter_mut() {
                let name = f.as_str().and_then(|s| Path::new(s).file_name()).map(|n| n.to_string_lossy().into_owned());
                if let Some(n) = name {
                    *f = n.into();
                }
            }
        }
    }
    if let Some(home) = home {
        let left = v.to_string();
        if left.contains(&home) {
            return Err(not_now(
                "names_this_computer",
                format!("its settings hold a path in this server's home folder ({home}), so it isn't shared as it is. Change that setting first: {CLI_NAME} model show shows them"),
            ));
        }
    }
    serde_json::to_string_pretty(&v).map_err(|e| not_now("broken", e.to_string()))
}

// ── finding ──────────────────────────────────────────────────────────

fn find(c: &Caller, which: Option<&str>) -> Said {
    let added = added_tokens(c.folder.as_deref());
    let tools = model_find::tools();
    let servers = servers_for(c, which)?;
    let mut out = vec!["Programs".to_string()];
    for t in &tools {
        let about = match &t.at {
            Some(at) => format!("installed ({})", at.display()),
            None => format!("not installed: {}", t.about.install),
        };
        out.push(format!("  {:<11} {:<10} {about}", t.about.id, t.about.name));
        if let Some(n) = &t.about.note {
            out.push(format!("  {:<22} {n}", ""));
        }
    }
    for s in &servers {
        let version = s.version.as_ref().map(|v| format!(" {v}")).unwrap_or_default();
        out.push(format!("LLMs in {}{version} ({})", s.kind.name(), s.url));
        if s.models.is_empty() {
            out.push("  none yet".into());
        }
        let width = s.models.iter().map(|m| local::short_name(m).chars().count()).max().unwrap_or(0);
        // One that passed with some program stands first.
        let mut models: Vec<&local::Model> = s.models.iter().collect();
        models.sort_by_key(|m| !shipped::all().iter().any(|p| p.tried(s, m) == Some(true)));
        for m in models {
            let word = fit_words(s, m, added);
            out.push(format!("  {:<width$}  {word}{}", local::short_name(m), tried_words(s, m)));
        }
    }
    if servers.is_empty() {
        out.push(format!("LLMs on this computer\n  none: no Ollama, LM Studio, llama.cpp or vLLM answers here. Is it running somewhere else? {CLI_NAME} model find --server http://host:port"));
    }
    if servers.iter().any(|s| !s.models.is_empty()) && !shipped::all().iter().any(shipped::Shipped::has_passed) {
        out.push(format!("No pair of a program and a local LLM has passed {PRODUCT_NAME}'s own test yet. Only `{CLI_NAME} model test` tells whether one works here."));
    }
    out.push(next_after_find(&tools, &servers, added));
    let facts = json!({
        "programs": tools.iter().map(|t| json!({ "id": t.about.id, "name": t.about.name, "installed": t.at.is_some(), "path": t.at, "install": t.about.install, "licence": t.about.licence, "note": t.about.note, "agent": t.about.agent })).collect::<Vec<_>>(),
        "servers": servers.iter().map(|s| json!({ "kind": s.kind, "url": s.url, "version": s.version, "llms": s.models.iter().map(|m| json!({ "llm": m, "needs": agents().map(|p| { let least = local::least(p.own_tokens(), added); json!({ "program": p.id, "tokens": least, "fit": local::fit(s, &as_it_runs(&p, s, m, least), least) }) }).collect::<Vec<_>>() })).collect::<Vec<_>>() })).collect::<Vec<_>>(),
    });
    Ok((out.join("\n"), facts))
}

/// The tokens K2 and an agent's folder add to a program's own instructions:
/// who it is, how to answer, and the folder's AGENTS.md.
pub(crate) fn added_tokens(folder: Option<&str>) -> u64 {
    let notes = folder.and_then(|f| std::fs::metadata(Path::new(f).join("AGENTS.md")).ok()).map_or(0, |m| m.len());
    1_000 + notes.div_ceil(3)
}

/// The shipped programs that work as an agent and take a local LLM.
fn agents() -> impl Iterator<Item = shipped::Shipped> {
    shipped::all().into_iter().filter(|p| p.agent && p.takes_local())
}

/// `m` with the context it really has under `p`: Goose asks for more itself.
fn as_it_runs(p: &shipped::Shipped, s: &local::Server, m: &local::Model, least: u64) -> local::Model {
    if p.raises_context(s.kind) { local::raised(s, m, least) } else { m.clone() }
}

/// What an LLM is good for: the programs it holds the instructions of now,
/// those it does with more room, and those it never will, with the numbers.
fn fit_words(s: &local::Server, m: &local::Model, added: u64) -> String {
    let (mut now, mut more, mut never) = (Vec::new(), Vec::new(), Vec::new());
    let mut other = None;
    for p in agents() {
        let least = local::least(p.own_tokens(), added);
        match local::fit(s, &as_it_runs(&p, s, m, least), least) {
            Fit::Good | Fit::Limited(_) => now.push(p.id),
            Fit::TooWeak(_) if m.tools != Some(false) && m.context_max.is_none_or(|max| max >= least) => more.push(p.id),
            Fit::TooWeak(_) if m.tools != Some(false) => never.push(format!("{} (needs {least} tokens)", p.id)),
            f => other = Some(f.short()),
        }
    }
    if let Some(words) = other {
        return words;
    }
    let mut out = Vec::new();
    if !now.is_empty() {
        out.push(format!("can run commands with {}", now.join(", ")));
    }
    if !more.is_empty() {
        let holds = m.context.map(|c| format!(" (it holds {c} tokens now)")).unwrap_or_default();
        out.push(format!("{} with {}{holds}", if now.is_empty() { "with more room it can run commands" } else { "with more room also" }, more.join(", ")));
    }
    if !never.is_empty() {
        out.push(format!("too small for {}", never.join(", ")));
    }
    out.join("; ")
}

/// What was really tried, after the fit: which programs this LLM works
/// with, and which it didn't.
fn tried_words(s: &local::Server, m: &local::Model) -> String {
    let all = shipped::all();
    let of = |want: bool| all.iter().filter(|p| p.tried(s, m) == Some(want)).map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ");
    let (works, fails) = (of(true), of(false));
    let mut out = String::new();
    if !works.is_empty() {
        out.push_str(&format!(". Tested with {works}: works"));
    }
    if !fails.is_empty() {
        out.push_str(&format!(". Tested with {fails}: it answered only in its terminal, not in the Thread"));
    }
    out
}

/// The program and the LLM to take, and what to run for it. A pair that was
/// tried and works comes first, and one that was tried and doesn't last.
fn next_after_find(tools: &[model_find::Tool], servers: &[local::Server], added: u64) -> String {
    let usable = |t: &&model_find::Tool| t.about.agent && t.about.takes_local();
    let here = tools.iter().find(|t| usable(t) && t.at.is_some());
    let Some(tool) = here.or_else(|| tools.iter().find(usable)) else { return String::new() };
    let least = local::least(tool.about.own_tokens(), added);
    let rank = |s: &local::Server, m: &local::Model| match tool.about.tried(s, m) {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    };
    let doubt = |s: &local::Server, m: &local::Model| if rank(s, m) == 2 { "\n  Expect its test to fail (see above): a larger LLM is the better choice" } else { "" };
    let short = |s: &local::Server, m: &local::Model| local::fit(s, m, least).too_weak().is_some() && local::fit(s, &local::raised(s, m, least), least).too_weak().is_none();
    let mut now = model_find::good(servers, least);
    now.extend(servers.iter().filter(|s| tool.about.raises_context(s.kind)).flat_map(|s| s.models.iter().map(move |m| (s, m))).filter(|(s, m)| short(s, m)));
    now.sort_by_key(|(s, m)| rank(s, m));
    let id = format!("{}-local", tool.about.id.split('-').next().unwrap_or("my"));
    let install = if here.is_none() { format!("\n  First install the program: {}", tool.about.install) } else { String::new() };
    let draft = |llm: &str| format!("{CLI_NAME} model draft {id} --from {} --llm {llm}", tool.about.id);
    if let Some((s, m)) = now.first() {
        let more = match now.len() {
            1 => String::new(),
            _ => format!("\n  More than one would do ({}): if your person named none, ask which", now.iter().map(|(_, m)| m.name.as_str()).collect::<Vec<_>>().join(", ")),
        };
        return format!("Next: {}{install}{more}{}", draft(local::short_name(m)), doubt(s, m));
    }
    let mut room: Vec<(&local::Server, &local::Model)> = servers.iter().flat_map(|s| s.models.iter().map(move |m| (s, m))).filter(|(s, m)| short(s, m)).collect();
    room.sort_by_key(|(s, m)| rank(s, m));
    if let Some((s, m)) = room.first() {
        let more = match room.len() {
            1 => String::new(),
            _ => format!("\n  The same goes for {}: if your person named none, ask which", room[1..].iter().map(|(_, m)| m.name.as_str()).collect::<Vec<_>>().join(", ")),
        };
        let name = local::raised_name(s, m);
        let takes = local::memory_words(s, m, least).map(|w| format!("; {w}")).unwrap_or_default();
        let what = match s.kind {
            local::Kind::Ollama => format!(" The first line makes a second entry of it, {name}, with more room{takes}. No new download; `ollama rm {name}` takes it away."),
            _ => format!(" It needs more memory then{takes}."),
        };
        return format!("Next: give {} more room, and draft with that.{what}\n  {}\n  {}{install}{more}{}", m.name, local::raise_line(s, m, least), draft(&name), doubt(s, m));
    }
    match servers.iter().any(|s| !s.models.is_empty()) {
        true => "Next: none of these LLMs can work as an agent's. The line beside each says why; with another one, run find again".into(),
        false => format!("Next: {CLI_NAME} model draft <id> --from {}", tool.about.id),
    }
}

// ── drafting ─────────────────────────────────────────────────────────

/// A model a person added without a profile, as one: its command, flags,
/// keys and plain variables. A vault reference becomes the name of a key it
/// needs; its value stays here.
fn of_row(p: &AgentPreset) -> Value {
    let mut words = settings::words(&p.command).into_iter();
    let program = words.next().unwrap_or_default();
    let flags: Vec<String> = p.danger_flags.as_deref().and_then(|f| serde_json::from_str(f).ok()).unwrap_or_default();
    let args: Vec<String> = words.filter(|w| !flags.contains(w)).collect();
    let mut v = settings::new_file(&p.id, &p.label, &program, &args);
    v["launch"]["skipApprovals"] = json!(flags);
    let env = k2_core::workspace::agent_resolve::parse_env_json(p.env.as_deref(), &p.id).unwrap_or_default();
    let (secret, plain): (Vec<_>, Vec<_>) = env.into_iter().partition(|(k, v)| k2_vault::refs::VaultRef::is_ref(v) || k2_core::models::profile::is_sensitive_name(k));
    v["launch"]["needsSecrets"] = json!(secret.into_iter().map(|(k, _)| k).collect::<Vec<_>>());
    v["launch"]["env"] = plain.into_iter().map(|(k, v)| (k, Value::String(v))).collect::<serde_json::Map<_, _>>().into();
    if let Some(i) = p.icon.as_ref().filter(|i| !i.is_empty()) {
        v["icon"] = json!(i);
    }
    let wait = match p.readiness.as_deref() {
        Some("bracketed-paste") => Some("auto".to_string()),
        other => other.and_then(|r| r.strip_prefix("settle:")).map(|ms| format!("{ms}ms")),
    };
    if let Some(Err(e)) = wait.map(|w| settings::apply(&mut v, "start-wait", &w)) {
        k2_core::log_debug!("[models] {}: its ready rule isn't carried over: {e}", p.id);
    }
    if let Some(steps) = p.inject_flow.as_deref().and_then(|f| k2_core::inject_flow::validate_inject_flow_json(f).ok()) {
        v["message"]["steps"] = json!(steps.iter().map(|s| json!([s.key.as_str(), s.wait_ms])).collect::<Vec<_>>());
    }
    v
}

/// What the draft starts from, and what was said about its LLM.
struct Base {
    file: Value,
    origin: &'static str,
    notes: Vec<String>,
}

fn base(conn: &Connection, c: &Caller, d: &Draft, file: Option<&str>, llm: Option<&Llm>) -> Result<Base, No> {
    let of = |text: &str| serde_json::from_str::<Value>(text).map_err(|e| typed(format!("the file isn't a model's: not valid JSON at line {}, column {}", e.line(), e.column())));
    let plain = |file: Value, origin| Base { file, origin, notes: Vec::new() };
    if let Some(line) = &d.command {
        let mut words = settings::words(line).into_iter();
        let program = words.next().ok_or_else(|| typed("--command is empty"))?;
        return Ok(plain(settings::new_file(&d.id, &d.id, &program, &words.collect::<Vec<_>>()), "agent"));
    }
    if let Some(from) = &d.from {
        if let Some(text) = file {
            let mut v = of(text)?;
            v["id"] = json!(d.id);
            return Ok(plain(v, "file"));
        }
        if let Some(s) = shipped::find(from) {
            return shipped_base(&s, &d.id, llm);
        }
        let other = preset(conn, from)?.filter(|p| p.is_built_in == 0);
        let Some(p) = other else {
            let names: Vec<String> = shipped::all().into_iter().map(|s| s.id).collect();
            return Err(not_found(format!("--from {from}: no ready-made program of that name ({}), no model on this server, and no file there", names.join(", "))));
        };
        let mut v = live_file(conn, &p)?;
        v["id"] = json!(d.id);
        return Ok(plain(v, "agent"));
    }
    let start = match newest_of(conn, &d.id)?.filter(|s| matches!(s.state, State::Draft | State::Waiting) && mine(c, s)) {
        Some(s) => Some(of(&s.text)?),
        None => preset(conn, &d.id)?.filter(|p| p.is_built_in == 0).map(|p| live_file(conn, &p)).transpose()?,
    };
    let Some(v) = start else {
        return Err(typed(format!(
            "{} is new, so say what it is: --from <program> --llm <name> ({CLI_NAME} model find shows both), or --command '<your own program>'",
            d.id
        )));
    };
    let Some(llm) = llm else { return Ok(plain(v, "agent")) };
    // Another LLM for the same program: its way to the LLM is written anew,
    // and what was set by hand stays.
    let program = v.pointer("/program/find/0").and_then(Value::as_str).unwrap_or_default().to_string();
    let name = Path::new(&program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let s = shipped::find(&name).ok_or_else(|| typed(format!("{PRODUCT_NAME} doesn't know how {name} is told its LLM: change its args instead")))?;
    let mut b = shipped_base(&s, &d.id, Some(llm))?;
    for (k, kept) in v.as_object().into_iter().flatten() {
        if !matches!(k.as_str(), "launch" | "name" | "format" | "id" | "signIn") {
            b.file[k.as_str()] = kept.clone();
        }
    }
    for k in ["skipApprovals", "firstMessage"] {
        if let Some(kept) = v.pointer(&format!("/launch/{k}")) {
            b.file["launch"][k] = kept.clone();
        }
    }
    Ok(b)
}

fn live_file(conn: &Connection, p: &AgentPreset) -> Result<Value, No> {
    if let Some((id, rev)) = p.profile_id.as_ref().zip(p.profile_revision) {
        if let Some(s) = store::get(conn, id, rev)? {
            return serde_json::from_str(&s.text).map_err(|e| not_now("broken", e.to_string()));
        }
    }
    Ok(of_row(p))
}

fn shipped_base(s: &shipped::Shipped, id: &str, llm: Option<&Llm>) -> Result<Base, No> {
    let Some(l) = llm else {
        let mut notes = Vec::new();
        if let Some(n) = &s.note {
            notes.push(format!("{}: {n}.", s.name));
        }
        return Ok(Base { file: s.file(id), origin: "shipped", notes });
    };
    let file = s.local(id, &l.server, &l.model, l.least).ok_or_else(|| {
        typed(format!("{} can't be given its LLM on its command line: {}. Pick another program, or set it up there and draft it without --llm", s.name, s.note.clone().unwrap_or_default()))
    })?;
    let (mut file, mut notes) = (file, l.notes.clone());
    if let Some(since) = s.since(l.server.kind) {
        let version = model_find::locate(&s.find).and_then(|p| model_find::package_version(&p, &since.package));
        match version.as_deref().and_then(|v| shipped::at_least(v, &since.version)) {
            Some(true) => {
                if let Some(args) = file.pointer_mut("/launch/args").and_then(Value::as_array_mut) {
                    args.extend(since.args.iter().map(|a| json!(a)));
                }
            }
            Some(false) => {}
            None => notes.push(format!(
                "Which version of {} is installed can't be read, so {} was left out. From {} on it needs that with a local LLM: run this line again once it is installed, or add it to args.",
                s.name,
                since.args.join(" "),
                since.version
            )),
        }
    }
    Ok(Base { file, origin: "shipped", notes })
}

/// The LLM a draft names, found on a server and judged.
struct Llm {
    /// The context its program needs.
    least: u64,
    server: local::Server,
    model: local::Model,
    notes: Vec<String>,
    /// Too weak, and taken all the same: to chat with only.
    chat_only: bool,
}

/// `raises`: the program asks this kind of server for the room it needs.
/// The model servers `which` names, as `c` may ask them: an agent asks
/// this computer's; another computer on the network, a person names.
fn servers_for(c: &Caller, which: Option<&str>) -> Result<Vec<local::Server>, No> {
    if c.ws.is_some() && which.is_some_and(|w| w.contains("://") && !k2_core::models::profile::is_loopback_url(w)) {
        return Err(forbidden(
            "server_elsewhere",
            format!("an agent asks the model servers on this computer only. Another computer's is for your person to look at: {CLI_NAME} model find --server <address>"),
        ));
    }
    model_find::servers(which).map_err(|e| not_now("server", e))
}

fn llm(c: &Caller, d: &Draft, least: u64, raises: impl Fn(local::Kind) -> bool) -> Result<Option<Llm>, No> {
    let Some(name) = &d.llm else {
        return match &d.server {
            Some(_) => Err(typed("--server says where the LLM is: name it too, with --llm")),
            None => Ok(None),
        };
    };
    let servers = servers_for(c, d.server.as_deref())?;
    let hits: Vec<(&local::Server, &local::Model)> = servers.iter().flat_map(|s| s.models.iter().map(move |m| (s, m))).filter(|(_, m)| model_find::is_llm(m, name)).collect();
    let (server, m) = match hits.as_slice() {
        [one] => *one,
        [] => {
            let all: Vec<&str> = servers.iter().flat_map(|s| &s.models).map(|m| m.name.as_str()).collect();
            let what = if all.is_empty() { "no model server here has any LLM".to_string() } else { format!("there are: {}", all.join(", ")) };
            return Err(not_found(format!("no LLM here is called {name}; {what}. {CLI_NAME} model find shows them")));
        }
        more => {
            let at: Vec<&str> = more.iter().map(|(s, _)| s.url.as_str()).collect();
            return Err(typed(format!("{name} is on more than one server ({}): say which with --server <address>", at.join(", "))));
        }
    };
    let mut fit = if raises(server.kind) { local::fit(server, &local::raised(server, m, least), least) } else { local::fit(server, m, least) };
    // It doesn't say: ask it once, briefly. The test asks again.
    if m.tools.is_none() && fit.too_weak().is_none() {
        if let Ok(http) = model_find::Http::to(&server.url, Duration::from_secs(20)) {
            let tried = local::try_tools(&http, &server.url, &m.name);
            if let local::Tried::Refused(_) = tried {
                let advice = local::tools_advice(server.kind, &tried).unwrap_or_default();
                fit = Fit::TooWeak(format!("as it is set up now it can't use tools, so it can't run a command or answer in a Thread: {advice}"));
            }
        }
    }
    let mut notes = Vec::new();
    let mut chat_only = false;
    match fit {
        Fit::Good => {}
        Fit::Limited(w) | Fit::Unknown(w) => notes.push(format!("{}: {w}.", local::short_name(m))),
        Fit::TooWeak(w) if d.anyway => {
            chat_only = true;
            notes.push(format!("{} is too weak for an agent's work: {w}. So this one is a terminal to chat in, and never answers in a Thread.", m.name));
        }
        Fit::TooWeak(w) => {
            let others: Vec<String> = model_find::good(&servers, least).iter().map(|(_, m)| m.name.clone()).collect();
            let chat = "Only to chat with it in a terminal? Add --anyway";
            // Only its room is short: the lines that give it more come first.
            // A program that asks for more itself is another way, if it is here.
            let room = local::fit(server, &local::raised(server, m, least), least).too_weak().is_none();
            let words = if room {
                let other = shipped::all().into_iter().find(|s| s.raises_context(server.kind)).map(|s| match model_find::locate(&s.find) {
                    Some(_) => format!(" Or use it with {}, which is installed here and asks for more room itself: --from {}.", s.name, s.id),
                    None => format!(" {} would ask for more room itself, but it isn't installed here.", s.name),
                });
                format!("{} can't do an agent's work yet: {w}. Nothing was saved. {chat}.{}", local::short_name(m), other.unwrap_or_default())
            } else {
                let instead = if others.is_empty() { "No other LLM here would do either".to_string() } else { format!("These here would do: {}", others.join(", ")) };
                format!("{} is too weak for an agent: {w}. {instead}. Nothing was saved. {chat}", local::short_name(m))
            };
            return Err(not_now("llm_too_weak", words));
        }
    }
    Ok(Some(Llm { least, server: server.clone(), model: m.clone(), notes, chat_only }))
}

/// The program a draft is of, by a name [`shipped::find`] takes: the one
/// `--from` names, else the one the draft or the model has already.
fn program_word(c: &Caller, d: &Draft) -> Result<String, No> {
    if let Some(f) = &d.from {
        return Ok(f.clone());
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let text = match newest_of(&conn, &d.id)?.filter(|s| mine(c, s)) {
        Some(s) => Some(read(&s)?.find[0].clone()),
        None => preset(&conn, &d.id)?.and_then(|p| settings::words(&p.command).first().cloned()),
    };
    Ok(text.and_then(|t| Some(Path::new(&t).file_name()?.to_string_lossy().into_owned())).unwrap_or_default())
}

fn draft(c: &Caller, d: Draft, file: Option<&str>) -> Said {
    if d.settings.is_empty() && d.from.is_none() && d.command.is_none() && d.llm.is_none() {
        return Err(typed(format!("say what to write down: --from, --command or a setting. To look at {}: {CLI_NAME} model show {}", d.id, d.id)));
    }
    // Asked before the database is held: a server may take its time.
    let program = program_word(c, &d)?;
    let least = local::least(shipped::find(&program).map_or(local::USUAL_OWN, |s| s.own_tokens()), added_tokens(c.folder.as_deref()));
    let llm = llm(c, &d, least, |kind| shipped::find(&program).is_some_and(|s| s.raises_context(kind)))?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    if preset(&conn, &d.id)?.is_some_and(|p| p.is_built_in != 0) {
        return Err(not_now("id_taken", format!("{} comes with {PRODUCT_NAME}: choose another id for yours", d.id)));
    }
    if let Some(s) = newest_of(&conn, &d.id)? {
        if matches!(s.state, State::Draft | State::Waiting) && !mine(c, &s) {
            return Err(not_now("id_taken", format!("somebody else is working on a draft called {}: choose another id", d.id)));
        }
    }
    let mut b = base(&conn, c, &d, file, llm.as_ref())?;
    if llm.as_ref().is_some_and(|l| l.chat_only) {
        if let Some(root) = b.file.as_object_mut() {
            root.remove("message");
        }
    }
    for (k, v) in &d.settings {
        settings::apply(&mut b.file, k, v).map_err(|e| typed(format!("nothing was saved: {e}")))?;
    }
    let text = b.file.to_string();
    let checked = k2_core::models::parse(&text).map_err(|p| typed(problems(&p)))?;
    if let Some(why) = review::hides_what_runs(&checked.profile) {
        return Err(typed(format!("nothing was saved: {why}")));
    }
    in_reach(c, &checked.profile)?;
    let before = newest_of(&conn, &d.id)?;
    let author = Author { by: &c.by, origin: if c.ws.is_none() && b.origin == "agent" { "person" } else { b.origin }, workspace_id: c.ws.as_deref() };
    let (revision, checked) = store::save_draft(&conn, &text, author)?;
    keep_test(&conn, before.as_ref(), &checked, revision)?;
    let p = &checked.profile;
    let saved = store::get(&conn, &d.id, revision)?.ok_or_else(|| not_found("the draft isn't there any more"))?;
    let on_server = preset(&conn, &d.id)?.is_some();
    let mut out = vec![match on_server {
        true => format!("Draft {} saved. The server keeps using the old one until this change is allowed.", d.id),
        false => format!("Draft {} saved. Nobody can use it yet.", d.id),
    }];
    let missing = model_find::locate(&p.find).is_none();
    if missing {
        out.push(format!("{} isn't installed here, so it can't be tested yet.", p.find[0]));
    }
    out.push(draft_lines(p, &d));
    out.extend(b.notes);
    for n in &checked.newer {
        out.push(format!("{} needs a newer {PRODUCT_NAME}; the rest works without it.", n.adapter));
    }
    let (word, next) = stage(&saved);
    if tested(&saved).is_some() {
        out.push(format!("Nothing that runs has changed, so its test still counts ({word})."));
    }
    if missing {
        let how = p.install.clone().or_else(|| shipped::find(&p.find[0]).map(|s| s.install)).map(|i| format!(", with: {i}")).unwrap_or_default();
        out.push(format!("Next: ask your person whether to install {}{how}\n  Then: {CLI_NAME} model test {}", p.find[0], d.id));
    } else {
        out.push(format!("N{}", next.trim_start_matches('n')));
    }
    Ok((out.join("\n"), json!({ "draft": { "id": d.id, "revision": revision, "settings": settings::list(p) } })))
}

/// A change of a name, an icon or a link leaves the test's result standing.
fn keep_test(conn: &Connection, before: Option<&Stored>, now: &k2_core::models::Checked, revision: i64) -> Result<(), No> {
    let Some((was, t)) = before.and_then(|b| Some((b, b.tested.as_deref()?))) else { return Ok(()) };
    let Ok(old) = k2_core::models::parse(&was.text) else { return Ok(()) };
    let same = settings::changes(&old.profile, &now.profile).iter().all(|c| matches!(c.setting.as_str(), "name" | "icon" | "docs"));
    if same && old.runs_hash == now.runs_hash {
        store::set_tested(conn, &now.profile.id, revision, &now.runs_hash, t)?;
    }
    Ok(())
}

/// The caller's draft `id`, or how to get one.
fn my_draft(conn: &Connection, c: &Caller, id: &str) -> Result<Stored, No> {
    match newest_of(conn, id)? {
        Some(s) if matches!(s.state, State::Draft | State::Waiting) && mine(c, &s) => Ok(s),
        _ if preset(conn, id)?.is_some() => Err(not_found(format!("{id} is on the server, and you have no changed draft of it. Change something first: {CLI_NAME} model draft {id} <setting>=<value>"))),
        _ => Err(not_found(format!("you have no draft called {id}. {CLI_NAME} model list shows yours"))),
    }
}

fn discard(c: &Caller, id: &str) -> Said {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let s = my_draft(&conn, c, id)?;
    if s.state == State::Waiting {
        crate::permission::actions::models::withdraw(&s);
        store::reopen(&conn, id, s.revision)?;
    }
    store::drop_draft(&conn, id, s.revision)?;
    let more = if preset(&conn, id)?.is_some() { " The model on the server stays as it is." } else { "" };
    Ok((format!("Your draft of {id} is gone.{more}"), json!({ "discarded": id })))
}

// ── testing ──────────────────────────────────────────────────────────

fn test(c: &Caller, id: &str, minutes: u64) -> Said {
    let (s, p) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let s = my_draft(&conn, c, id)?;
        let p = read(&s)?;
        (s, p)
    };
    in_reach(c, &p)?;
    if model_find::locate(&p.find).is_none() {
        let how = p.install.clone().map(|i| format!(" Install it first: {i}")).unwrap_or_default();
        return Err(not_now("not_installed", format!("{} isn't installed here.{how}", p.find[0])));
    }
    let folder = c.folder.clone().filter(|f| Path::new(f).is_dir()).ok_or_else(|| typed("run the test in a folder on this server"))?;
    let place = crate::model_test::Place { workspace_id: c.ws.clone().unwrap_or_default(), folder };
    let subject = crate::model_test::Subject { id: s.id.clone(), revision: s.revision, runs_hash: s.runs_hash.clone(), profile: p };
    let run = crate::model_test::start(subject, place, &c.tester(), minutes).map_err(|e| not_now("busy", e))?;
    Ok((format!("Testing {id}. This takes at most {minutes} min; it ends by itself."), json!({ "wait": [run, "0"] })))
}

fn wait(c: &Caller, run: &str, seen: usize) -> Said {
    let (lines, done) = crate::model_test::follow(run, &c.tester(), seen, WAIT).ok_or_else(|| not_found("that test is over, and its result is in show"))?;
    let seen = seen + lines.len();
    let mut out = lines;
    let Some(t) = done else { return Ok((out.join("\n"), json!({ "wait": [run, seen.to_string()] }))) };
    let id = crate::model_test::model_of(run).unwrap_or_default();
    if t.works {
        out.push(format!("Result: it works. Next: {CLI_NAME} model add {id} --why \"...\""));
        if t.level >= Level::Threads {
            out.push(format!("Note: {PRODUCT_NAME} can't tell yet when an added model is done or needs a person. That is so for every added model and doesn't count against this one."));
        }
    } else {
        out.push(format!("Result: it doesn't work yet. Change what the lines above say, then: {CLI_NAME} model test {id}"));
        if t.chat_only {
            out.push(format!("Or keep it only to chat with in a terminal. It would never answer in a Thread, so your person chooses that: {CLI_NAME} model draft {id} send-keys=   then test and add it"));
        }
    }
    Ok((out.join("\n"), json!({ "works": t.works, "tested": t, "exit": u8::from(!t.works) })))
}

// ── asking for it ────────────────────────────────────────────────────

/// Every agent's folder but one that holds the home folder itself.
pub(crate) fn agent_folders() -> Vec<PathBuf> {
    let home = k2_core::paths::home_dir().unwrap_or_default();
    k2_core::agent_fence::registered_workspaces().unwrap_or_default().into_iter().filter(|w| !home.starts_with(w)).collect()
}

/// An agent names only programs it could read itself: never one in another
/// agent's folder, in K2's own or a credential folder, or past its fence.
/// Checked before anything is looked up, so the answer tells nothing about
/// a file out of its reach.
fn in_reach(c: &Caller, p: &Profile) -> Result<(), No> {
    let Some(ws) = c.ws.as_deref() else { return Ok(()) };
    let own = c.folder.as_deref().map(|f| dunce::canonicalize(f).unwrap_or_else(|_| PathBuf::from(f)));
    let named: Vec<PathBuf> = p.find.iter().filter(|f| f.contains(['/', '\\'])).map(PathBuf::from).collect();
    if named.is_empty() {
        return Ok(());
    }
    reach(ws, own.as_deref(), &named)
}

/// [`in_reach`] for paths: each judged where it leads, link by link, the
/// same whether its file is there or not ([`review::resolve`]).
fn reach(ws: &str, own: Option<&Path>, named: &[PathBuf]) -> Result<(), No> {
    let others: Vec<PathBuf> = agent_folders().into_iter().map(|w| dunce::canonicalize(&w).unwrap_or(w)).filter(|w| own != Some(w.as_path())).collect();
    for path in named {
        let r = review::resolve(path);
        let leads = r.links.iter().chain([&r.real]);
        if leads.clone().any(|p| others.iter().any(|w| p.starts_with(w)) && !own.is_some_and(|o| p.starts_with(o))) {
            return Err(forbidden("path_out_of_reach", format!("{} is in another agent's folder: name a program in your own folder, or an installed one", path.display())));
        }
    }
    match crate::agent_isolation::reach_refusal_named(ws, named, "look at") {
        None => Ok(()),
        Some(r) => {
            let v: Value = serde_json::from_str(&r.body).unwrap_or_default();
            Err(forbidden("path_out_of_reach", v["error"]["hint"].as_str().unwrap_or("that program is out of your reach").to_string()))
        }
    }
}

/// [`program_of`] for a caller, checked [`in_reach`] first and again on
/// what was read: the real file and every link on the way. A fenced agent
/// never names a package it could change itself.
fn program_of_for(c: &Caller, p: &Profile) -> Result<review::Program, No> {
    in_reach(c, p)?;
    let program = program_of(p).map_err(|e| not_now("not_installed", e))?;
    if let Some(ws) = c.ws.as_deref() {
        let own = c.folder.as_deref().map(|f| dunce::canonicalize(f).unwrap_or_else(|_| PathBuf::from(f)));
        let read: Vec<PathBuf> = program.links.iter().cloned().chain([program.path.clone()]).collect();
        reach(ws, own.as_deref(), &read)?;
        if let (Some(package), Some(writes)) = (&program.package, crate::agent_isolation::fence_writes(ws)) {
            if package_writable(&program, &writes) {
                return Err(forbidden(
                    "package_writable",
                    format!("{} stands in {}, which you can change yourself, so what you ask for wouldn't be what runs. Name a program installed outside your folders", program.path.display(), package.display()),
                ));
            }
        }
    }
    Ok(program)
}

/// The program a card and its answer go by. A pinned draft is what it pins
/// (the path, the hash and the text of those very bytes), never the live
/// file again; an unpinned one must still be an installed tool.
pub(crate) fn card_program(p: &Profile) -> Result<review::Program, String> {
    let Some(sha) = &p.sha256 else {
        let now = program_of(p)?;
        if now.pinned() {
            return Err(format!("{} isn't an installed tool any more, and the draft doesn't pin it: run {CLI_NAME} model add again", now.path.display()));
        }
        return Ok(now);
    };
    let path = PathBuf::from(&p.find[0]);
    let package = p.in_place.then(|| review::package_of(&path).unwrap_or_else(|| path.clone()));
    Ok(review::Program { script: review::pinned_text(&path, sha), loose: true, sha256: sha.clone(), package, links: Vec::new(), path })
}

/// The name of the user this server runs as, for a person to read.
pub(crate) fn server_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| "this server's user".into())
}

/// A fenced agent could change the package `program` starts in, or a link
/// on the way to it: `writes`, what its fence lets it write.
fn package_writable(program: &review::Program, writes: &[PathBuf]) -> bool {
    let changes = |p: &Path| writes.iter().any(|w| p.starts_with(w) || w.starts_with(p));
    program.package.as_deref().is_some_and(changes) || program.links.iter().any(|l| l.parent().is_some_and(changes))
}

/// What the program of `p` is now.
pub(crate) fn program_of(p: &Profile) -> Result<review::Program, String> {
    let at = model_find::locate(&p.find).ok_or_else(|| format!("{} isn't installed here", p.find[0]))?;
    review::program(&at, &agent_folders())
}

fn add(c: &Caller, id: &str, why: &str, to: &[String], anyway: bool) -> Said {
    if why.trim().is_empty() && c.ws.is_some() {
        return Err(typed(format!("say why: your person reads it on the card. {CLI_NAME} model add {id} --why \"you asked for it\"")));
    }
    let (mut s, p) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let s = my_draft(&conn, c, id)?;
        let p = read(&s)?;
        (s, p)
    };
    let program = program_of_for(c, &p)?;
    // What runs is the file at the end of every link, by its own path: a
    // link swapped later starts nothing new. A file anybody could change
    // starts only as it is now.
    // Kept by its real file, whatever name or link it was found by: an
    // installed one too (it updates in place), so no PATH can find another
    // program of its name at a start, and the one name kept is the one
    // that was looked at.
    let real = program.path.to_string_lossy().into_owned();
    let sha = program.pinned().then(|| program.sha256.clone());
    let in_place = program.pinned() && program.package.is_some();
    // The names it is known by go along, after it, for a file shared with
    // another server; only the first is ever started.
    let mut keep = vec![real.clone()];
    if sha.is_none() {
        for name in p.find.iter().filter(|f| !f.contains(['/', '\\'])) {
            if !keep.contains(name) {
                keep.push(name.clone());
            }
        }
    }
    if p.find != keep || p.sha256 != sha || p.in_place != in_place {
        let mut v: Value = serde_json::from_str(&s.text).map_err(|e| not_now("broken", e.to_string()))?;
        v["program"]["find"] = json!(keep);
        let o = v["program"].as_object_mut().ok_or_else(|| not_now("broken", "its program isn't an object"))?;
        match &sha {
            Some(sha) => drop(o.insert("sha256".into(), json!(sha))),
            None => drop(o.remove("sha256")),
        }
        match in_place {
            true => drop(o.insert("inPlace".into(), json!(true))),
            false => drop(o.remove("inPlace")),
        }
        s = repin(c, &s, &v.to_string(), &program.sha256)?;
    }
    // Its test counts for the file as it is now, so this comes after the pin.
    match tested(&s) {
        Some(t) if t.works || anyway => {}
        Some(_) => return Err(not_now("test_failed", format!("its last test failed: {CLI_NAME} model show {id} says what. Fix it and test again, or add it all the same with --anyway; the card then shows what failed"))),
        None if anyway => {}
        None => return Err(not_now("not_tested", format!("it isn't tested as it is now: {CLI_NAME} model test {id}. Can't be tested here? Add --anyway; the card says so"))),
    }
    let now = read(&s)?;
    let owner_needed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        review::owners(&now, &program, &other_folders(&conn)?)
    };
    if c.ws.is_none() {
        if !owner_needed.is_empty() && !c.owner {
            return Err(forbidden("owner_only", format!("this one takes the server's owner: {}", owner_needed.join("; "))));
        }
        if !owner_needed.is_empty() && c.phone {
            return Err(forbidden(crate::agent_access::DESKTOP_ONLY, format!("read it on a computer to add it: {}", owner_needed.join("; "))));
        }
        let put = put(&s, &c.by)?;
        return Ok((added_words(&s.id, put.existed), json!({ "added": s.id, "revision": s.revision })));
    }
    crate::permission::actions::models::withdraw_others(&s);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if s.state == State::Draft {
            store::submit(&conn, id, s.revision)?;
        }
    }
    let asked = crate::permission::actions::models::ask_to_add(c.ws.as_deref().unwrap_or_default(), &c.session, &s, !owner_needed.is_empty(), why, to);
    asked_words(id, asked, &owner_needed, "add").inspect_err(|_| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = store::reopen(&conn, id, s.revision) {
            k2_core::log_debug!("[models] {id}: no card went up, and it stays submitted: {e}");
        }
    })
}

/// Save the same draft with its program pinned; its test still counts.
/// The draft with its program's real path and pin. Its test still counts
/// only for the very file that was tested.
fn repin(c: &Caller, s: &Stored, text: &str, sha256: &str) -> Result<Stored, No> {
    let now = Some(sha256.to_string());
    let db = k2_core::db::shared();
    let conn = db.lock();
    let author = Author { by: &c.by, origin: &s.origin, workspace_id: s.workspace_id.as_deref() };
    let (rev, checked) = store::save_draft(&conn, text, author)?;
    let same_file = tested(s).is_some_and(|t| t.program_sha256.is_some() && t.program_sha256 == now);
    if let (Some(t), true) = (&s.tested, same_file) {
        store::set_tested(&conn, &s.id, rev, &checked.runs_hash, t)?;
    }
    store::get(&conn, &s.id, rev)?.ok_or_else(|| not_found("the draft isn't there any more"))
}

/// The settings folders of the server's other models.
pub(crate) fn other_folders(conn: &Connection) -> Result<Vec<(String, String)>, StoreError> {
    let mut out = Vec::new();
    for s in store::all(conn)? {
        if let Some(a) = store::approved(conn, &s.id)? {
            if let Ok(c) = k2_core::models::parse(&a.text) {
                out.extend(c.profile.reads.into_iter().map(|r| (s.id.clone(), r)));
            }
        }
    }
    Ok(out)
}

/// A person's yes, carried out, with its line in the Access Audit (names
/// only, never a value).
pub(crate) fn put(s: &Stored, by: &str) -> Result<store::Put, StoreError> {
    let put = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::put(&conn, &s.id, s.revision, by)?
    };
    let names: Vec<String> = k2_core::models::parse(&s.text).map(|c| c.profile.launch.env.into_keys().chain(c.profile.launch.needs_secrets).collect()).unwrap_or_default();
    let what = if put.existed { "changed" } else { "added" };
    let ev = k2_core::auth_audit::AuditEvent::new(crate::db_routes::PRESET_AUDIT_EVENT, by, format!("ok {what} {} (revision {})", s.id, s.revision), "-", "-", "cli");
    let detail = json!({ "change": what, "preset": s.id, "revision": s.revision, "draftedBy": s.created_by, "runsHash": s.runs_hash, "envNames": names });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[models] audit: {e}");
    }
    Ok(put)
}

pub(crate) fn added_words(id: &str, existed: bool) -> String {
    if existed {
        format!("{id} is changed. Agents running on it keep the old settings until their next start.")
    } else {
        format!("{id} is on the server. A person picks it in the + menu; an agent is put on it with: {CLI_NAME} agent hire <its folder> --agent {id}")
    }
}

/// What an ask came to, as the agent reads it.
fn asked_words(id: &str, asked: (u16, Value), owner: &[String], verb: &str) -> Said {
    let (status, v) = asked;
    let state = v["status"].as_str().unwrap_or("");
    if status != 200 || !matches!(state, "pending" | "already_pending") {
        let hint = v.pointer("/error/hint").and_then(Value::as_str).or_else(|| v["text"].as_str()).unwrap_or("the card couldn't go up");
        return Err(not_now("card", hint.to_string()));
    }
    let addr = v["addr"].as_str().unwrap_or_default();
    let who = match (owner.is_empty(), verb) {
        (true, _) => "an owner or admin".to_string(),
        (false, _) => format!("the owner, at a computer, because {}", owner.join("; ")),
    };
    let text = format!(
        "Asked: a card to {verb} {id} is on your person's Thread ({addr}), for {who}. Carry on; don't wait. The answer comes to you as a [permission:] message, and {CLI_NAME} model show {id} shows it too."
    );
    Ok((text, json!({ "asked": true, "request": v["id"], "card": v["card"], "addr": addr, "status": state })))
}

fn remove(c: &Caller, word: &str, why: &str, to: &[String]) -> Said {
    let (p, used, then) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let Some(p) = preset(&conn, word)? else {
            let hint = match my_draft(&conn, c, word) {
                Ok(_) => format!("{word} is only a draft. To throw it away: {CLI_NAME} model draft {word} --discard"),
                Err(_) => format!("there is no model called {word} on this server. {CLI_NAME} model list shows them"),
            };
            return Err(not_found(hint));
        };
        let used = used_by(&conn, &p.id).map_err(|e| not_now("store", e))?;
        let then = fallback_name(&conn, &p.id);
        (p, used, then)
    };
    if p.is_built_in != 0 {
        return Err(not_now("built_in", format!("{} comes with {PRODUCT_NAME} and isn't removed; a person can turn it off in Settings", p.id)));
    }
    let lines = used.lines(Some(&then)).join("\n");
    if c.ws.is_none() {
        let r = crate::db_routes::dispatch_preset_write("/cli/presets/delete", json!({ "id": p.id }).to_string().as_bytes(), Some(&c.by));
        if !r.status.starts_with("200") {
            return Err(not_now("store", r.body));
        }
        let db = k2_core::db::shared();
        store::retire(&db.lock(), &p.id)?;
        return Ok((format!("{} is off the server.\n{lines}", p.id), json!({ "removed": p.id, "usedBy": used })));
    }
    if why.trim().is_empty() {
        return Err(typed(format!("say why: your person reads it on the card. {CLI_NAME} model remove {} --why \"nobody uses it\"", p.id)));
    }
    let asked = crate::permission::actions::models::ask_to_remove(c.ws.as_deref().unwrap_or_default(), &c.session, &p.id, why, to);
    let (text, mut facts) = asked_words(&p.id, asked, &[], "remove")?;
    facts["usedBy"] = json!(used);
    Ok((format!("{text}\n{lines}"), facts))
}

#[cfg(test)]
#[path = "model_routes_tests.rs"]
mod tests;
