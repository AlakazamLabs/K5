//! `k2 model test`: a draft is started for real, sent one message, and each
//! thing a person would notice is checked.
//!
//! **What a draft may do here** is what the agent could do by typing the
//! command in its own terminal, and no more: it runs in the agent's own
//! folder, under the agent's own label and folder fence, with the profile's
//! plain variables.
//!
//! **Its passport opens nothing.** A test's token is not one
//! `session_token` knows, so every route refuses it. One arm, before all
//! others ([`takes`]), reads `k2 thread <the test's address> …` from it and
//! keeps the words here: no Thread is written, nobody is told, and no other
//! command works from inside a test.
//!
//! One test at a time for a workspace, a few for the server, each with an
//! end ([`crate::model_words::MOST_MINUTES`]). When it ends, however it
//! ends, the program and everything it started is stopped.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use k2_core::models::engine::{Level, TestResult, Tested, TestedLine};
use k2_core::models::local::{self, Tried};
use k2_core::models::profile::{Brief, ConversationId, Part, Profile, StopKey};
use k2_core::models::{settings, store, CustomModel};
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_core::{cli_name, product_name};

use crate::cli_response::CliResponse;
use crate::session_lookup::LiveSession;

/// How many tests run at once on a server.
const MOST_AT_ONCE: usize = 3;
/// A finished test's lines are kept this long for the command line.
const KEEP: Duration = Duration::from_secs(10 * 60);
/// The most rows of its screen an agent is shown.
const SCREEN_ROWS: usize = 24;

/// Where and as whom a test runs.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    /// The workspace's id; empty for a person outside one.
    pub workspace_id: String,
    pub folder: String,
}

/// What is tested.
pub(crate) struct Subject {
    pub id: String,
    pub revision: i64,
    pub runs_hash: String,
    pub profile: Profile,
}

struct Run {
    /// The workspace it belongs to (or the person, outside one).
    owner: String,
    model: String,
    token: String,
    addr: String,
    lines: Vec<String>,
    /// What it said with `k2 thread`.
    said: Vec<String>,
    done: Option<Tested>,
    ended: Option<Instant>,
}

static RUNS: Mutex<Option<HashMap<String, Run>>> = Mutex::new(None);

fn runs() -> MutexGuard<'static, Option<HashMap<String, Run>>> {
    RUNS.lock().unwrap_or_else(|p| p.into_inner())
}

fn with_run<T>(id: &str, f: impl FnOnce(&mut Run) -> T) -> Option<T> {
    runs().as_mut()?.get_mut(id).map(f)
}

// ── the test's passport ──────────────────────────────────────────────

const PREFIX: &str = "model-test.";

/// An LLM at work moves something on its program's screen: a clock, a wheel,
/// words. This long without any is the end of its turn.
const STILL: Duration = Duration::from_secs(30);

fn presented<'a>(query: &'a str, bearer: Option<&'a str>) -> Option<&'a str> {
    bearer.map(str::trim).filter(|s| !s.is_empty()).or_else(|| crate::routes::http::extract_token(query))
}

/// Does this request come from inside a test? Every one of them is answered
/// here ([`answer`]), whatever its route.
pub(crate) fn takes(query: &str, bearer: Option<&str>) -> bool {
    presented(query, bearer).is_some_and(|t| t.starts_with(PREFIX))
}

/// The answer to a request from inside a test: its one message kept, the
/// two lookups its command line makes first, and a refusal for the rest.
pub(crate) fn answer(path: &str, is_post: bool, query: &str, bearer: Option<&str>, body: &[u8]) -> CliResponse {
    let refused = |code: &str, hint: String| CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    };
    let token = presented(query, bearer).unwrap_or_default();
    let mut g = runs();
    let run = g.as_mut().and_then(|m| m.values_mut().find(|r| crate::routes::http::ct_eq_token(token, &r.token) && r.done.is_none()));
    let Some(run) = run else { return refused("test_over", "this model test is over".into()) };
    match path {
        "/cli/workspace/handle" | "/cli/whoami" => CliResponse::ok_json(serde_json::json!({ "ok": true, "handle": run.addr, "name": run.model }).to_string()),
        "/cli/thread/post" if is_post => {
            let form = crate::routes::http::parse_form_body(body);
            let json: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let field = |k: &str| form.get(k).cloned().or_else(|| json[k].as_str().map(str::to_string)).unwrap_or_default();
            if field("addr") != run.addr {
                return refused("test_only", format!("this is a test: answer with {} thread {} \"...\"", cli_name!(), run.addr));
            }
            let text: String = field("text").chars().take(2000).collect();
            if run.said.len() < 50 {
                run.said.push(text);
            }
            CliResponse::ok_json(serde_json::json!({ "ok": true, "success": true, "id": format!("test-{}", run.said.len()), "seq": run.said.len() }).to_string())
        }
        _ => refused("test_only", format!("this is a test of a model: only {} thread {} \"...\" works from in here", cli_name!(), run.addr)),
    }
}

// ── starting one ─────────────────────────────────────────────────────

/// Start a test. The id the command line follows it by, or why not.
pub(crate) fn start(subject: Subject, place: Place, owner: &str, minutes: u64) -> Result<String, String> {
    let run_id = uuid::Uuid::new_v4().simple().to_string();
    {
        let mut g = runs();
        let map = g.get_or_insert_with(HashMap::new);
        map.retain(|_, r| r.ended.is_none_or(|t| t.elapsed() < KEEP));
        if let Some(r) = map.values().find(|r| r.done.is_none() && r.owner == owner) {
            return Err(format!("a test of {} is still running here; it ends by itself. One at a time", r.model));
        }
        if map.values().filter(|r| r.done.is_none()).count() >= MOST_AT_ONCE {
            return Err(format!("{MOST_AT_ONCE} tests are running on this server already; try again in a few minutes"));
        }
        map.insert(
            run_id.clone(),
            Run {
                owner: owner.to_string(),
                model: subject.id.clone(),
                token: format!("{PREFIX}{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()),
                addr: format!("test-{}", &run_id[..6]),
                lines: Vec::new(),
                said: Vec::new(),
                done: None,
                ended: None,
            },
        );
    }
    let id = run_id.clone();
    let spawned = std::thread::Builder::new().name("model-test".into()).spawn(move || {
        let mut t = Test::new(&id, &subject, place, Duration::from_secs(minutes * 60));
        // A panic in here must not leave a test that never ends.
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.go()));
        t.stop();
        if ended.is_err() {
            t.fails("The test", "it broke off inside itself; this says nothing about the model".into(), None);
        }
        let tested = t.tested();
        finish(&id, &subject, tested);
    });
    if let Err(e) = spawned {
        if let Some(m) = runs().as_mut() {
            m.remove(&run_id);
        }
        return Err(format!("the test couldn't start: {e}"));
    }
    Ok(run_id)
}

fn finish(run: &str, subject: &Subject, tested: Tested) {
    let text = serde_json::to_string(&tested).unwrap_or_default();
    let kept = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::set_tested(&conn, &subject.id, subject.revision, &subject.runs_hash, &text)
    };
    if let Err(e) = &kept {
        k2_core::log_debug!("[models] the test of {} wasn't kept: {e}", subject.id);
    }
    with_run(run, |r| {
        if matches!(kept, Ok(false)) {
            r.lines.push("Note: the draft was changed during the test, so this result isn't kept. Test it again.".into());
        }
        r.done = Some(tested);
        r.ended = Some(Instant::now());
    });
}

/// A test as its command line follows it: the lines after the first `seen`,
/// and the result once there is one. Waits up to `wait` for something new.
pub(crate) fn follow(run: &str, owner: &str, seen: usize, wait: Duration) -> Option<(Vec<String>, Option<Tested>)> {
    let until = Instant::now() + wait;
    loop {
        let now = with_run(run, |r| (r.owner == owner).then(|| (r.lines.iter().skip(seen).cloned().collect::<Vec<_>>(), r.done.clone())))??;
        if !now.0.is_empty() || now.1.is_some() || Instant::now() >= until {
            return Some(now);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The model a run tests.
pub(crate) fn model_of(run: &str) -> Option<String> {
    with_run(run, |r| r.model.clone())
}

// ── the test itself ──────────────────────────────────────────────────

struct Test<'a> {
    run: &'a str,
    id: &'a str,
    model: CustomModel,
    profile: &'a Profile,
    place: Place,
    addr: String,
    token: String,
    ends: Instant,
    live: Option<LiveSession>,
    lines: Vec<TestedLine>,
    answered: bool,
    started: bool,
    /// The right answer stood in its terminal, and only there.
    chat_only: bool,
    /// The values of the keys it was given, to keep them off what is shown.
    keys: Vec<String>,
    /// Why its LLM, as it is set up, can't hold what it is told.
    too_small: Option<String>,
    /// The SHA-256 of the program file it started.
    program_sha256: Option<String>,
    /// The cgroup of the session's own scope (Linux), where every process it
    /// starts stays.
    scope: Option<String>,
}

/// What came of waiting for an answer.
enum Answer {
    Came(String),
    /// It asks before it runs a command.
    Asks,
    /// Its provider didn't take the key.
    KeyRefused,
    Ended,
    No,
}

impl<'a> Test<'a> {
    fn new(run: &'a str, s: &'a Subject, place: Place, limit: Duration) -> Test<'a> {
        let (addr, token) = with_run(run, |r| (r.addr.clone(), r.token.clone())).unwrap_or_default();
        Test {
            run,
            id: &s.id,
            model: CustomModel::of_profile(s.profile.clone()),
            profile: &s.profile,
            place,
            addr,
            token,
            ends: Instant::now() + limit,
            live: None,
            lines: Vec::new(),
            answered: false,
            started: false,
            chat_only: false,
            keys: Vec::new(),
            too_small: None,
            program_sha256: None,
            scope: None,
        }
    }

    fn say(&self, line: String) {
        with_run(self.run, |r| r.lines.push(line));
    }

    fn line(&mut self, what: &str, result: TestResult, text: String, try_this: Option<String>) {
        // What it said and showed is its own text: never a key in it.
        let (text, try_this) = (hide(&text, &self.keys), try_this.map(|t| hide(&t, &self.keys)));
        let word = if result == TestResult::Works { "Works" } else { "Fails" };
        let mut shown = format!("{word:<7} {what}");
        if !text.is_empty() {
            shown = if result == TestResult::Works { format!("{shown:<39} ({text})") } else { format!("{shown}: {text}") };
        }
        if let Some(t) = &try_this {
            shown.push_str(&format!("\n        Try: {t}"));
        }
        self.say(shown);
        self.lines.push(TestedLine { what: what.into(), result, text, try_this });
    }

    fn works(&mut self, what: &str, text: String) {
        self.line(what, TestResult::Works, text, None);
    }

    fn fails(&mut self, what: &str, text: String, try_this: Option<String>) {
        self.line(what, TestResult::Fails, text, try_this);
    }

    /// The command that changes one setting.
    fn set(&self, setting: &str, value: &str) -> String {
        let value = if value.contains(' ') { format!("\"{value}\"") } else { value.to_string() };
        format!("{} model draft {} {setting}={value}", cli_name!(), self.id)
    }

    fn left(&self) -> Duration {
        self.ends.saturating_duration_since(Instant::now())
    }

    fn go(&mut self) {
        // A terminal only to chat in needs no tools.
        let written_to = self.profile.message.as_ref().and_then(Part::here).is_some();
        if written_to && !self.llm_can_call_tools() {
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let first = self.args_of_a_new_chat(&id);
        if !self.start_and_wait(first, true) {
            return;
        }
        if !written_to {
            self.say(format!("Note: this one is a terminal only: {} never writes to it, and it never answers in a Thread.", product_name!()));
            return;
        }
        if !self.one_message() {
            return;
        }
        self.can_be_stopped();
        self.remembers(&id);
    }

    /// A model server here says what its LLMs can do, and the LLM is asked
    /// once, which is the only sure way to know.
    fn llm_can_call_tools(&mut self) -> bool {
        let Some((url, llm)) = endpoint(self.profile) else { return true };
        let what = "Its LLM can use tools";
        let limit = self.left().min(Duration::from_secs(180));
        let http = match crate::model_find::Http::to(&url, limit) {
            Ok(h) => h,
            Err(e) => {
                self.fails("Its LLM answers", e, None);
                return false;
            }
        };
        let began = Instant::now();
        let Some(server) = local::look(&http, &url) else {
            self.fails("Its LLM answers", format!("no model server answers at {url}. Start it, then test again"), None);
            return false;
        };
        self.too_small = server.models.iter().find(|m| crate::model_find::is_llm(m, &llm)).and_then(|m| too_small(self.profile, &server, m, &self.place.folder));
        if let Some(why) = &self.too_small {
            self.say(format!("Note: expect this to fail: {why}"));
        }
        match local::try_tools(&http, &server.url, &llm) {
            Tried::Called => {
                self.works(what, format!("{llm} called one in {}", secs(began.elapsed())));
                true
            }
            t @ Tried::NoAnswer(_) => {
                let why = if let Tried::NoAnswer(w) = &t { w.clone() } else { String::new() };
                self.fails("Its LLM answers", format!("{llm}: {why}"), local::tools_advice(server.kind, &t));
                false
            }
            t => {
                let why = match &t {
                    Tried::Refused(w) => format!("its server says: {w}"),
                    _ => format!("{llm} was asked to call one and wrote words instead"),
                };
                let advice = local::tools_advice(server.kind, &t);
                self.fails(what, format!("{why}. Without tools it can't run a command or answer in a Thread"), advice);
                false
            }
        }
    }

    fn args_of_a_new_chat(&self, id: &str) -> Vec<String> {
        let mut args: Vec<String> = self.profile.command_words().into_iter().skip(1).collect();
        if let Some(ConversationId::WeChoose { flag }) = self.profile.conversation.as_ref().and_then(|c| c.id.here()) {
            args.extend([flag.clone(), id.to_string()]);
        }
        self.model.add_brief(&mut args, &self.brief());
        args
    }

    /// What a session's model is told at its start, in the same words.
    fn brief(&self) -> String {
        format!("You are an agent in {}. Your address: {}\n\n{}", product_name!(), self.addr, crate::session_preset::how_to_answer())
    }

    /// A message as it reaches a model: who, where, and how to answer when
    /// nothing at its start said so.
    fn message(&self, text: &str) -> String {
        let told = !self.model.told_by_message_line();
        let tail = if told { String::new() } else { format!(" (Answer by running: {} thread {} \"…\". Nobody sees this terminal.)", cli_name!(), self.addr) };
        format!("[from a-person] [thread:{}] {text}{tail}", self.addr)
    }

    fn spawn(&mut self, args: Vec<String>) -> Result<(), String> {
        // Nothing starts for a retired agent, a test of its model neither.
        let whose = Some(self.place.workspace_id.as_str()).filter(|w| !w.is_empty());
        if let Some(why) = crate::retire_guard::spawn_refusal(whose, &self.place.folder, &self.addr) {
            return Err(why);
        }
        let program = crate::model_find::locate(&self.profile.find).ok_or_else(|| {
            let how = self.profile.install.as_ref().map(|i| format!(". Install it: {i}")).unwrap_or_default();
            format!("{} isn't installed here{how}", self.profile.find[0])
        })?;
        // A pinned program starts as the daemon's copy of the bytes checked.
        let program = self.model.pinned_program()?.unwrap_or(program);
        // The file at the end of its links, read as an add reads it.
        self.program_sha256 = k2_core::models::engine::file_sha256(&k2_core::models::review::resolve(&program).real).ok();
        let sid = SessionId::new();
        let ws = self.place.workspace_id.clone();
        let mut env: HashMap<String, String> = self.profile.launch.env.clone().into_iter().collect();
        crate::start_env::keep_out_for(&mut env, &HashMap::new(), true, &ws, &self.place.folder);
        let keys = keys_for(&ws, &sid.to_string(), &self.profile.launch.needs_secrets).map_err(|missing| {
            let address = crate::vault::workspace_label(&ws);
            format!("it needs {missing}, and this agent hasn't been given it. Ask your person for it: {} thread secret {address} --name {missing} --delivery env", cli_name!())
        })?;
        self.keys = keys.values().cloned().collect();
        env.extend(keys);
        // Its badge: names K2 gives every session, with nothing behind them.
        // The socket is a path nothing answers at, so its command line comes
        // over TCP, where this token is read (`takes`).
        let none = format!("/nonexistent/{}", self.addr);
        let port = k2_core::hook_config::get_port().to_string();
        let badge = [("HOOK_TOKEN", self.token.as_str()), ("HOOK_SOCK", none.as_str()), ("PORT", port.as_str()), ("PANE_ID", self.addr.as_str()), ("SESSION_ID", self.addr.as_str()), ("CELL", "sidecar"), ("PRIMARY", "test"), ("NO_OWNER_FALLBACK", "1")];
        for (name, value) in badge {
            // A brand of its own (`BRAND_PREFIX`) reads only its own names.
            let own = Some(k2_core::env_names::BRAND_PREFIX).filter(|p| !p.is_empty()).map(|p| format!("{p}_"));
            for prefix in ["K5_", "K2_", "K2SO_"].into_iter().map(str::to_string).chain(own) {
                env.insert(format!("{prefix}{name}"), value.to_string());
            }
        }
        let program = program.to_string_lossy().into_owned();
        crate::folder_trust::gate_spawn(Some(&program), &args, &env, &self.place.folder, None, Some(&ws).filter(|w| !w.is_empty()).map(String::as_str), "model test")
            .map_err(|r| r.to_error_string())?;
        let mut isolation = crate::agent_isolation::for_spawn(&sid, &ws, &self.place.folder, true, false);
        crate::agent_isolation::give(isolation.as_mut(), &HashMap::new(), None);
        self.scope = isolation.as_ref().and_then(|i| i.scope.as_ref()?.cgroup(&i.ws));
        let cfg = DaemonPtyConfig {
            session_id: sid,
            cols: 120,
            rows: 40,
            cwd: Some(self.place.folder.clone().into()),
            program: Some(program),
            args,
            env,
            label: format!("Test: {}", self.profile.name),
            isolation,
            ..Default::default()
        };
        let pty = DaemonPtySession::spawn(cfg).map_err(|e| format!("it couldn't be started: {e}"))?;
        self.live = Some(LiveSession(pty));
        Ok(())
    }

    /// Stop what runs now, with everything it started.
    fn stop(&mut self) {
        if let Some(l) = self.live.take() {
            let leader = l.0.child_pid();
            let ids = tree(leader);
            // Its terminal's session: a process that left the tree, or forgot
            // its environment, is still in it.
            let session = leader.map(in_session).unwrap_or_default();
            l.0.kill();
            // A child that made its own group outlives a group's end.
            end(&ids);
            if let Some(leader) = leader {
                end_pids(leader, &session);
            }
            // One that left the tree and the session still carries the
            // test's address, and on Linux stays in its scope.
            end_marked(&self.addr);
            end_scope(self.scope.as_deref());
        }
    }

    fn rows(&self) -> Vec<String> {
        self.live.as_ref().map(crate::workspace_msg::screen_as_last_drawn).unwrap_or_default()
    }

    /// It runs, and for an agent that still works here: a test whose agent
    /// is retired meanwhile ends there, and its program with it.
    fn alive(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.is_child_alive() && crate::retire_guard::session_blocked(&l.0).is_none())
    }

    /// The last rows with something on them, for the agent who reads this.
    fn screen(&self) -> String {
        let rows: Vec<String> = self.rows().into_iter().map(|r| r.trim_end().to_string()).filter(|r| !r.is_empty()).collect();
        let from = rows.len().saturating_sub(SCREEN_ROWS);
        if rows.is_empty() {
            return String::new();
        }
        let shown = hide_rows(&rows, &self.keys)[from..].iter().map(|r| format!("        | {}", r.chars().take(110).collect::<String>())).collect::<Vec<_>>().join("\n");
        format!("\n        Its screen:\n{shown}")
    }

    fn start_and_wait(&mut self, args: Vec<String>, tell: bool) -> bool {
        const WHAT: &str = "It starts";
        let began = Instant::now();
        if let Err(why) = self.spawn(args) {
            self.fails(WHAT, why, None);
            return false;
        }
        let auto = self.model.readiness().is_none_or(|r| r == "bracketed-paste");
        let profile = k2_core::workspace::provider_resume::resolve_injection_profile(self.model.readiness().as_deref(), "");
        let limit = self.left().min(crate::session_preset::FIRST_PROMPT_LIMIT.max(profile.post_spawn_settle * 2));
        let Some(live) = self.live.clone() else { return false };
        let seen = crate::workspace_msg::wait_for_first_prompt(&live, &profile, None, limit);
        match seen {
            crate::workspace_msg::FirstPrompt::Ready => {
                self.started = true;
                if tell {
                    self.works(WHAT, format!("ready in {}", secs(began.elapsed())));
                }
                true
            }
            crate::workspace_msg::FirstPrompt::Died => {
                let why = format!("it closed after {}{}", secs(began.elapsed()), self.screen());
                self.fails(WHAT, why, None);
                false
            }
            crate::workspace_msg::FirstPrompt::Wait => {
                let rows = self.rows().join("\n").to_lowercase();
                let (why, hint) = if asks_to_sign_in(&rows) {
                    let show = self.profile.sign_in.as_ref().map(|s| s.show.join(" ")).unwrap_or_else(|| self.profile.find[0].clone());
                    (format!("it asks to sign in. Your person does that: {show}, in a terminal. Then test again"), None)
                } else if crate::workspace_msg::screen_shows_startup_menu(&self.rows()) {
                    ("it asks a question at its start, and nobody is there to answer. Answer it once in a terminal, or give it the argument that skips it".to_string(), None)
                } else if auto {
                    ("it never said it can be typed to".to_string(), Some(self.set("start-wait", "5s")))
                } else {
                    ("it showed nothing to type into".to_string(), Some(self.set("start-wait", "auto")))
                };
                let why = format!("{why}{}", self.screen());
                self.fails(WHAT, why, hint);
                false
            }
        }
    }

    /// Type `text` as every message is typed, then `keys`.
    fn send(&self, text: &str, keys: &[k2_core::inject_flow::InjectStep]) -> bool {
        let Some(live) = &self.live else { return false };
        let body = if live.bracketed_paste_active() { format!("\x1b[200~{text}\x1b[201~") } else { text.to_string() }.into_bytes();
        let mut t = Screen(live);
        let (actions, text_at) = crate::inject_steps::compile(keys, &body);
        crate::inject_steps::run(actions, text_at, false, 0, &mut t) == crate::inject_steps::StepsEnd::Delivered
    }

    fn said(&self) -> usize {
        with_run(self.run, |r| r.said.len()).unwrap_or(0)
    }

    /// Wait for the `n`th thing it says in the Thread. An answer to the
    /// first question that stands in its terminal while nothing moves any
    /// more won't come.
    fn wait_answer(&self, n: usize) -> Answer {
        let (began, until) = (Instant::now(), self.ends);
        let (mut last, mut still) = (Vec::new(), Instant::now());
        while Instant::now() < until {
            if let Some(Some(text)) = with_run(self.run, |r| r.said.get(n).cloned()) {
                return Answer::Came(text);
            }
            if !self.alive() {
                return Answer::Ended;
            }
            let rows = self.rows();
            if began.elapsed() > Duration::from_secs(3) && asks_before_running(&rows) {
                return Answer::Asks;
            }
            if !self.keys.is_empty() && key_refused(&rows) {
                return Answer::KeyRefused;
            }
            if rows != last {
                (last, still) = (rows, Instant::now());
            } else if n == 0 && still.elapsed() > STILL && shows_answer(&last) {
                return Answer::No;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Answer::No
    }

    /// Nothing has happened since the message was typed: the screen stands
    /// still with the message near its end and no answer. It may lie in its
    /// box unsent; another Return tells.
    fn unsent(&self) -> bool {
        let before = self.rows();
        for _ in 0..8 {
            std::thread::sleep(Duration::from_millis(500));
            if self.rows() != before || !self.alive() || self.said() > 0 || asks_before_running(&before) {
                return false;
            }
        }
        lies_unsent(&before)
    }

    fn one_message(&mut self) -> bool {
        let question = "What is 17 plus 25? Answer with the number.";
        let text = self.message(question);
        let mut keys = self.model.message_keys(None);
        let sent_at = Instant::now();
        if !self.send(&text, &keys) {
            let why = format!("it stopped taking what is typed{}", self.screen());
            self.fails("It takes a message", why, None);
            return false;
        }
        let mut silent = false;
        if self.unsent() {
            // Once more Return: what most of them need when one isn't enough.
            // Only a Return that moves it proves the message lay there: an
            // LLM can also think for long without showing it.
            let enter = k2_core::inject_flow::InjectStep { key: k2_core::inject_flow::InjectKey::Return, wait_ms: 250 };
            self.send("", &[enter]);
            silent = self.unsent();
            if !silent {
                keys.push(enter);
                let named: Vec<&str> = keys.iter().map(|k| k.key.as_str()).collect();
                let try_this = self.set("send-keys", &named.join(" "));
                self.fails("It takes a message", "the message was typed, but not sent: it was still in its box. One more Return sent it".into(), Some(try_this));
                return false;
            }
        }
        let answer = self.wait_answer(0);
        // Known before the test, and the reason behind a missing answer.
        if let Some(why) = self.too_small.clone().filter(|_| matches!(answer, Answer::No)) {
            self.fails("It answers in a Thread", format!("no answer, and this is why: {why}"), None);
            return false;
        }
        if silent && matches!(answer, Answer::No) && self.unsent() {
            let why = format!("the message was typed, and nothing has happened since. It may still be in its box, and another Return didn't send it{}", self.screen());
            self.fails("It takes a message", why, None);
            return false;
        }
        self.works("It takes a message", String::new());
        const WHAT: &str = "It answers in a Thread";
        match answer {
            // The dots of the line it was told with, sent as they stand.
            Answer::Came(said) if !said.chars().any(char::is_alphanumeric) => {
                let why = format!("it ran {} thread with {said:?} instead of an answer. Its LLM doesn't follow the instruction: try a larger one", cli_name!());
                self.fails(WHAT, why, None);
                false
            }
            Answer::Came(said) => {
                let (right, took) = (said.contains("42"), sent_at.elapsed());
                self.answered = true;
                self.works(WHAT, if right { format!("after {}", secs(took)) } else { format!("after {}, but it said {:?} to 17 plus 25", secs(took), said.chars().take(60).collect::<String>()) });
                true
            }
            Answer::Asks => {
                let has = !self.profile.launch.skip_approvals.is_empty();
                let why = format!("it asks before it runs a command, and nobody is there to answer{}", self.screen());
                let known = k2_core::models::shipped::find(&self.profile.find[0]).and_then(|s| k2_core::models::parse(&s.file("x").to_string()).ok()).map(|c| c.profile.launch.skip_approvals.join(" "));
                let flag = known.filter(|f| !f.is_empty()).unwrap_or_else(|| "<its flag for running commands without asking>".into());
                self.fails(WHAT, why, (!has).then(|| self.set("auto-approve", &flag)));
                false
            }
            Answer::KeyRefused => {
                // Its screen may hold a part of the key: it isn't shown.
                let names = self.profile.launch.needs_secrets.join(", ");
                self.fails(WHAT, format!("its provider refused the key in {names}. It may be wrong, or have run out. Ask your person to save a new one, then test again"), None);
                false
            }
            Answer::Ended => {
                let why = format!("it closed{}", self.screen());
                self.fails(WHAT, why, None);
                false
            }
            Answer::No => {
                let rows = self.rows().join("\n");
                let missing = rows.contains(&format!("{}: command not found", cli_name!())) || rows.contains(&format!("{}: not found", cli_name!()));
                let why = if missing {
                    format!("it tried, but there is no {} command on the PATH of the shell it uses", cli_name!())
                } else if shows_answer(&self.rows()) {
                    self.chat_only = true;
                    format!("it wrote its answer in its terminal, where nobody sees it, and didn't run {} thread. Its LLM doesn't follow that instruction: try a larger one", cli_name!())
                } else {
                    format!("no answer in the time it had. A large LLM on a computer with no graphics card can need longer: {} model test {} --minutes {}", cli_name!(), self.id, crate::model_words::MOST_MINUTES)
                };
                let why = format!("{why}{}", self.screen());
                self.fails(WHAT, why, None);
                false
            }
        }
    }

    /// Give it long work, press its stop key, and see whether it goes quiet
    /// without closing.
    fn can_be_stopped(&mut self) {
        const WHAT: &str = "It can be stopped";
        if self.left() < Duration::from_secs(25) {
            return;
        }
        let key = self.model.stop_key().unwrap_or(StopKey::CtrlC);
        let text = self.message("Write the numbers from 1 to 400, one on each line, with the word for each.");
        if !self.send(&text, &self.model.message_keys(None)) {
            return;
        }
        // It has to be at work before it can be stopped.
        let mut moved = 0;
        let (mut last, began) = (self.rows(), Instant::now());
        while moved < 4 && began.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(500));
            let now = self.rows();
            moved += usize::from(now != last);
            last = now;
        }
        if moved < 4 {
            return; // Nothing to see move, so nothing is claimed.
        }
        if let Some(l) = &self.live {
            for press in key.presses() {
                if l.write(press).is_err() {
                    return;
                }
                std::thread::sleep(StopKey::BETWEEN);
            }
        }
        std::thread::sleep(Duration::from_secs(2));
        let mut quiet = 0;
        for _ in 0..16 {
            let before = self.rows();
            std::thread::sleep(Duration::from_millis(500));
            if !self.alive() {
                let why = format!("{} closes it", key_name(key));
                self.fails(WHAT, why, Some(self.set("stop-key", other_key(key))));
                return;
            }
            quiet = if self.rows() == before { quiet + 1 } else { 0 };
            if quiet >= 4 {
                self.works(WHAT, key_name(key).to_string());
                return;
            }
        }
        self.fails(WHAT, format!("{} doesn't stop it", key_name(key)), Some(self.set("stop-key", other_key(key))));
    }

    /// Close it, reopen its chat the way the profile says, and ask for what
    /// it was told before.
    fn remembers(&mut self, id: &str) {
        const WHAT: &str = "It reopens its chat";
        let Some(c) = self.profile.conversation.clone() else { return };
        if !matches!(c.id.here(), Some(ConversationId::WeChoose { .. })) || self.left() < Duration::from_secs(40) || !self.alive() {
            return;
        }
        self.stop();
        std::thread::sleep(Duration::from_secs(1));
        let mut args: Vec<String> = self.profile.command_words().into_iter().skip(1).collect();
        args.extend(c.resume.iter().map(|a| a.replace("{id}", id)));
        if matches!(self.profile.brief.as_ref().and_then(Part::here), Some(Brief::Flag(_))) {
            self.model.add_brief(&mut args, &self.brief());
        }
        let resume = settings::list(self.profile).into_iter().find(|(k, _)| k == "reopen").map(|(_, v)| v).unwrap_or_default();
        if !self.start_and_wait(args, false) {
            return;
        }
        let n = self.said();
        let text = self.message("What two numbers did I ask you to add before? Answer with both.");
        if !self.send(&text, &self.model.message_keys(None)) {
            return;
        }
        match self.wait_answer(n) {
            Answer::Came(said) if said.contains("17") && said.contains("25") => {
                self.works(WHAT, resume);
                self.say(format!("Note: this version of {} starts a new chat each time an added model starts; a later one will reopen it.", product_name!()));
            }
            Answer::Came(_) => self.fails(WHAT, format!("{resume} opened a chat that doesn't know what was said before"), None),
            _ => {} // No answer says nothing about its memory.
        }
    }

    fn tested(&self) -> Tested {
        let says_threads = self.profile.message.as_ref().and_then(Part::here).is_some();
        let failed = self.lines.iter().any(|l| l.result == TestResult::Fails);
        let level = if self.answered { Level::Threads } else { Level::Terminal };
        Tested { level, works: self.started && !failed && (self.answered || !says_threads), at: k2_core::overlay::now_secs(), lines: self.lines.clone(), program_sha256: self.program_sha256.clone(), chat_only: self.chat_only }
    }
}

/// The next one to try.
fn other_key(k: StopKey) -> &'static str {
    match k {
        StopKey::Esc => "esc esc",
        StopKey::EscTwice => "ctrl-c",
        StopKey::CtrlC => "esc",
    }
}

fn key_name(k: StopKey) -> &'static str {
    match k {
        StopKey::Esc => "esc",
        StopKey::EscTwice => "esc twice",
        StopKey::CtrlC => "ctrl-c",
    }
}

fn secs(d: Duration) -> String {
    if d < Duration::from_secs(10) {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{} s", d.as_secs())
    }
}

/// The model server on this computer a profile points at, and the LLM.
pub(crate) fn endpoint(p: &Profile) -> Option<(String, String)> {
    let mut texts: Vec<String> = p.launch.args.clone();
    texts.extend(p.launch.env.values().cloned());
    let url = texts.iter().find_map(|t| {
        let at = t.find("http://")?;
        let url: String = t[at..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ',' | '}')).collect();
        k2_core::models::profile::is_loopback_url(&url).then(|| url.trim_end_matches('/').trim_end_matches("/v1").to_string())
    })?;
    let flag = p.versions.as_ref().map_or("--model", |v| v.flag.as_str());
    let at = p.launch.args.iter().position(|a| a == flag)?;
    let llm = p.launch.args.get(at + 1)?;
    // How some name the provider in front of it.
    let llm = ["local/", "ollama_chat/", "openai/"].iter().find_map(|pre| llm.strip_prefix(pre)).unwrap_or(llm);
    Some((url, llm.to_string()))
}

/// Why `m`, with the context it has now, can't hold what the program of `p`
/// is told in `folder`: its own instructions, K2's, and the AGENTS.md.
fn too_small(p: &Profile, server: &local::Server, m: &local::Model, folder: &str) -> Option<String> {
    let name = std::path::Path::new(&p.find[0]).file_name()?.to_string_lossy().into_owned();
    let program = k2_core::models::shipped::find(&name);
    let least = local::least(program.as_ref().map_or(local::USUAL_OWN, |s| s.own_tokens()), crate::model_routes::added_tokens(Some(folder)));
    if program.is_some_and(|s| s.raises_context(server.kind)) {
        return None;
    }
    let holds = m.context.filter(|c| *c < least)?;
    let llm = local::short_name(m);
    Some(format!("{llm} holds {holds} tokens as it is set up, and what it is told here takes {least}. What doesn't fit is lost, and how to answer stands in it. {} model find prints the line that gives it more", cli_name!()))
}

/// The keys `names`, as a session of the workspace `ws` gets them at its
/// start: what it was given and nobody else's. Everything else such a start
/// brings (other keys, files) is thrown away at once. `Err`: the first one it
/// hasn't been given.
fn keys_for(ws: &str, session: &str, names: &[String]) -> Result<HashMap<String, String>, String> {
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let mut all = HashMap::new();
    crate::vault::spawn::materialize(&mut all, ws, session, false, &crate::vault::spawn::SpawnRefs::default());
    crate::vault::spawn::session_ended(session);
    names.iter().map(|n| all.remove(n).filter(|v| !v.is_empty()).map(|v| (n.clone(), v)).ok_or_else(|| n.clone())).collect()
}

/// `row` without the keys: the whole value, and what a program shows of one
/// (its first and last letters around dots or stars).
fn hide(row: &str, keys: &[String]) -> String {
    let mut out = crate::vault::redact_str(row);
    for k in keys.iter().filter(|k| k.len() >= 6) {
        out = out.replace(k.as_str(), "[key]");
        let (head, tail): (String, String) = (k.chars().take(4).collect(), k.chars().skip(k.chars().count() - 4).collect());
        let masked = |w: &str| {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '*' && c != '.');
            w.len() > 6 && (w.contains("**") || w.contains("..")) && (w.starts_with(&head) || w.ends_with(&tail))
        };
        if out.split_whitespace().any(masked) {
            out = out.split(' ').map(|w| if masked(w) { "[key]" } else { w }).collect::<Vec<_>>().join(" ");
        }
    }
    out
}

/// [`hide`] for the rows of a screen, a key that runs on from one row to
/// the next included.
fn hide_rows(rows: &[String], keys: &[String]) -> Vec<String> {
    let mut rows = rows.to_vec();
    for k in keys.iter().filter(|k| k.len() >= 6) {
        for i in 0..rows.len().saturating_sub(1) {
            let (a, b) = (rows[i].trim_end().to_string(), rows[i + 1].trim_start().to_string());
            let joined = format!("{a}{b}");
            if let Some(at) = joined.find(k.as_str()).filter(|at| *at < a.len() && at + k.len() > a.len()) {
                rows[i] = format!("{}[key]", &a[..at]);
                rows[i + 1] = b[at + k.len() - a.len()..].to_string();
            }
        }
    }
    rows.iter().map(|r| hide(r, keys)).collect()
}

/// The provider's answer to a wrong key, as programs show it.
fn key_refused(rows: &[String]) -> bool {
    let text = rows.join(" ").to_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    says(&["invalid api key", "incorrect api key", "invalid_api_key", "no auth credentials", "invalid x-api-key"])
        || (text.split(|c: char| !c.is_alphanumeric()).any(|w| w == "401") && says(&["unauthorized", "api key", "authentication", "user not found", "credentials"]))
}

fn asks_to_sign_in(screen: &str) -> bool {
    ["sign in", "log in to", "login with", "api key", "authenticate", "select auth"].iter().any(|w| screen.contains(w))
}

/// It shows a question about running a command: a yes or no near the bottom.
fn asks_before_running(rows: &[String]) -> bool {
    let tail: Vec<String> = rows.iter().rev().filter(|r| !r.trim().is_empty()).take(16).map(|r| r.to_lowercase()).collect();
    let has = |words: &[&str]| tail.iter().any(|r| words.iter().any(|w| r.contains(w)));
    has(&["allow", "approve", "permission", "do you want to", "run this command", "execute"]) && has(&["yes", "(y/n)", "[y/n]", "allow once", "deny", "reject"])
}

/// 17 plus 25 stands on the screen as a word of its own. The test's address
/// and a token count (`test-42ab`, `1,420`) are no answer.
fn shows_answer(rows: &[String]) -> bool {
    let word = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '%') == "42";
    rows.iter().any(|r| r.split_whitespace().any(word))
}

/// The message near the end of a screen that shows neither its answer nor a
/// question about a command.
fn lies_unsent(rows: &[String]) -> bool {
    let tail = rows.iter().rev().filter(|r| !r.trim().is_empty()).take(8).map(String::as_str).collect::<Vec<_>>().join(" ");
    tail.contains("17 plus 25") && !shows_answer(rows) && !asks_before_running(rows)
}

/// `live` as the one typing code writes to it.
struct Screen<'a>(&'a LiveSession);

impl crate::inject_steps::Terminal for Screen<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.write(bytes)
    }
    fn prompt_open(&mut self) -> bool {
        false
    }
    fn alive(&mut self) -> bool {
        self.0.is_child_alive()
    }
    fn sleep(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
    fn text_accepted(&mut self) {}
}

/// Every process under `pid`, itself left out, each with its start time, so
/// a number used again since is never ended for it.
#[cfg(target_os = "linux")]
fn tree(pid: Option<i32>) -> Vec<(i32, u64)> {
    let stat = |pid: i32| -> Option<(i32, u64)> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest: Vec<&str> = s.rsplit_once(')')?.1.split_whitespace().collect();
        Some((rest.get(1)?.parse().ok()?, rest.get(19)?.parse().ok()?))
    };
    let all: Vec<(i32, i32, u64)> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<i32>().ok())
        .filter_map(|p| stat(p).map(|(parent, at)| (p, parent, at)))
        .collect();
    let (mut under, mut next) = (Vec::new(), pid.into_iter().collect::<Vec<_>>());
    while let Some(p) = next.pop() {
        for (child, _, at) in all.iter().filter(|(_, parent, _)| *parent == p) {
            under.push((*child, *at));
            next.push(*child);
        }
    }
    under
}

#[cfg(target_os = "linux")]
fn end(ids: &[(i32, u64)]) {
    for (pid, at) in ids {
        let now = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
        let same = now.as_deref().and_then(|s| s.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse::<u64>().ok()) == Some(*at);
        if same {
            // SAFETY: signals one process this test started, still the same.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
    }
}

/// The name every process a test starts carries in its environment, with
/// the test's own address as its value.
const MARK: &str = "K2_SESSION_ID";

/// End every process of this user that carries the test's address in its
/// environment ([`MARK`]): what the test started, however it left its
/// tree (a double fork, a group of its own). Read again just before the
/// end, so a number used again since is never ended for it.
fn end_marked(addr: &str) {
    if addr.is_empty() {
        return;
    }
    let me = std::process::id() as i64;
    let own = Some(k2_core::env_names::BRAND_PREFIX).filter(|p| !p.is_empty()).map(|p| format!("{p}_SESSION_ID"));
    let has = |pid: i64, name: &str| crate::vault::server_refs::process_env_has(pid, name, addr.as_bytes()) == Some(true);
    let marked = |pid: i64| pid != me && (has(pid, MARK) || own.as_deref().is_some_and(|n| has(pid, n)));
    for _ in 0..3 {
        let found: Vec<i64> = pids().into_iter().filter(|p| marked(*p)).collect();
        if found.is_empty() {
            return;
        }
        for pid in found {
            #[cfg(unix)]
            if marked(pid) {
                // SAFETY: signals one process that carries this test's mark.
                unsafe { libc::kill(pid as i32, libc::SIGKILL) };
            }
            #[cfg(not(unix))]
            let _ = pid;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Every process in the terminal session `leader` leads, but this daemon.
fn in_session(leader: i32) -> Vec<i32> {
    #[cfg(unix)]
    {
        let me = std::process::id() as i32;
        // SAFETY: getsid(0) reads this process's own session.
        if leader <= 1 || leader == unsafe { libc::getsid(0) } {
            return Vec::new();
        }
        // SAFETY: getsid only reads the process table.
        pids().into_iter().map(|p| p as i32).filter(|p| *p != me && *p > 1 && unsafe { libc::getsid(*p) } == leader).collect()
    }
    #[cfg(not(unix))]
    {
        let _ = leader;
        Vec::new()
    }
}

/// End `pids`, each only while it is still in the session `leader` leads
/// (a number used again since is somebody else's).
fn end_pids(leader: i32, pids: &[i32]) {
    #[cfg(unix)]
    for pid in pids {
        // SAFETY: getsid reads; kill signals one process of the test's session.
        unsafe {
            let session = libc::getsid(*pid);
            if leader > 1 && session == leader && session != libc::getsid(0) {
                libc::kill(*pid, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (leader, pids);
}

/// End everything left in the session's own scope (Linux, cgroup v2).
fn end_scope(cgroup: Option<&str>) {
    #[cfg(target_os = "linux")]
    if let Some(cg) = cgroup.filter(|c| c.starts_with('/') && !c.contains("..")) {
        let dir = format!("/sys/fs/cgroup{cg}");
        if let Err(e) = std::fs::write(format!("{dir}/cgroup.kill"), "1") {
            if e.kind() != std::io::ErrorKind::NotFound {
                // A root-placed scope: whatever is still in it, one by one.
                let procs = std::fs::read_to_string(format!("{dir}/cgroup.procs")).unwrap_or_default();
                let me = std::process::id().to_string();
                for pid in procs.lines().filter(|p| *p != me).filter_map(|p| p.trim().parse::<i32>().ok()) {
                    // SAFETY: signals one process of the test's own scope.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cgroup;
}

/// Every process number on this computer.
fn pids() -> Vec<i64> {
    #[cfg(target_os = "linux")]
    return std::fs::read_dir("/proc").into_iter().flatten().filter_map(|e| e.ok()?.file_name().to_str()?.parse::<i64>().ok()).collect();
    #[cfg(target_os = "macos")]
    return k2_core::mac_proc::all_pids().unwrap_or_default().into_iter().map(i64::from).collect();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Vec::new()
}

/// Elsewhere the session's own end (its process group, or the tree on
/// Windows) is what there is.
/// macOS: every process under `pid`, with its start time.
#[cfg(target_os = "macos")]
fn tree(pid: Option<i32>) -> Vec<(i32, u64)> {
    let (mut under, mut next) = (Vec::new(), pid.into_iter().collect::<Vec<_>>());
    while let Some(p) = next.pop() {
        for child in k2_core::mac_proc::child_pids(p) {
            if let Some(i) = k2_core::mac_proc::bsd_info(child) {
                under.push((child, i.start_sec));
                next.push(child);
            }
        }
    }
    under
}

#[cfg(target_os = "macos")]
fn end(ids: &[(i32, u64)]) {
    for (pid, at) in ids {
        if k2_core::mac_proc::bsd_info(*pid).is_some_and(|i| i.start_sec == *at) {
            // SAFETY: signals one process this test started, still the same.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn tree(_: Option<i32>) -> Vec<(i32, u64)> {
    Vec::new()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn end(_: &[(i32, u64)]) {}

#[cfg(test)]
#[path = "model_test_tests.rs"]
mod tests;
