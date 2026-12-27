//! The same way with the real Claude Code program (2.1.358) and a scripted
//! model in the terminal, started
//! as an agent's preset starts it (`--dangerously-skip-permissions`), its
//! model a stand-in server on 127.0.0.1 that plays the tool calls, its HOME
//! a folder of the test's own. Its hooks' bodies reach the activity store as
//! Claude sent them (each hook writes its body to a file; the test hands
//! each on, in order).
//!
//! Run with `--run-ignored only` and `K2_TEST_REAL_CLAUDE` (the `claude`
//! program) and `K2_TEST_STANDIN` (the stand-in server's script) set; a
//! missing one fails the test.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;

fn needed(var: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| panic!("{var} must name the program for these tests"))
}

/// The stand-in model server for one agent, and what it was asked.
struct Model {
    child: Child,
    log: PathBuf,
    port: u16,
}

impl Model {
    fn start(dir: &Path, case: Value) -> Model {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
            l.local_addr().expect("addr").port()
        };
        let log = dir.join("model.log");
        let child = Command::new("python3").arg(needed("K2_TEST_STANDIN")).arg(port.to_string()).arg(case.to_string()).arg(&log).spawn().expect("the stand-in model");
        let until = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < until, "the stand-in never listened");
            std::thread::sleep(Duration::from_millis(50));
        }
        Model { child, log, port }
    }

    /// Everything the agent sent back to the model so far.
    fn heard(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    fn wait_heard(&self, what: &str) {
        let until = Instant::now() + Duration::from_secs(30);
        while !self.heard().contains(what) {
            assert!(Instant::now() < until, "the model never heard {what:?}: {}", self.heard());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Hands each hook body Claude wrote to the activity store, in order.
struct Hooks {
    stop: Arc<AtomicBool>,
}

impl Hooks {
    fn forward(dir: PathBuf, sid: String) -> Hooks {
        let stop = Arc::new(AtomicBool::new(false));
        let done = stop.clone();
        std::thread::spawn(move || {
            let mut seen = std::collections::HashSet::new();
            while !done.load(Ordering::Relaxed) {
                let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect()).unwrap_or_default();
                files.sort();
                for f in files {
                    if !seen.insert(f.clone()) {
                        continue;
                    }
                    let body = std::fs::read_to_string(&f).expect("a hook body");
                    let headers = HookHeaders { pane: sid.clone(), agent_pid: Some(100), source: envelope::HookSource::Claude, hook_version: Some(2), cli_version: Some("2.1.358".into()), truncated: false, event_hint: None };
                    if let Ok(env) = envelope::parse(&headers, body.as_bytes()) {
                        let now = chrono::Utc::now().timestamp_millis();
                        crate::activity_store::apply_ingest(&crate::hook_ingest::IngestEvent::Envelope { envelope: Arc::new(env), received_at_ms: now, claimed_now: false, conversation_changed: None });
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Hooks { stop }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// One agent's Claude: its terminal, its model, its hooks.
struct Claude {
    term: Term,
    model: Model,
    _hooks: Hooks,
    ws: String,
}

/// A HOME for Claude in `dir`, done with its first questions, `ws` trusted,
/// every hook writing its body to `dir/hooks`.
fn home(dir: &Path, ws: &str, port: u16) -> HashMap<String, String> {
    let home = dir.join("home");
    let hooks = dir.join("hooks");
    std::fs::create_dir_all(home.join(".claude/plugins")).expect("home");
    std::fs::create_dir_all(&hooks).expect("hooks");
    std::fs::write(home.join(".claude/plugins/known_marketplaces.json"), "{}").expect("plugins");
    let key = "sk-ant-api03-standin-made-up-key-0000000000000000000000000000";
    std::fs::write(
        home.join(".claude.json"),
        json!({ "hasCompletedOnboarding": true, "theme": "dark", "bypassPermissionsModeAccepted": true, "customApiKeyResponses": { "approved": [&key[key.len() - 20..]], "rejected": [] }, "projects": { ws: { "hasTrustDialogAccepted": true, "allowedTools": [] } } }).to_string(),
    )
    .expect(".claude.json");
    let write = format!("f={}/$(date +%s%N)-$$; cat > \"$f.tmp\"; mv \"$f.tmp\" \"$f.json\"", hooks.display());
    let each: Value = ["PreToolUse", "PostToolUse", "PostToolUseFailure", "PermissionRequest", "PermissionDenied", "Notification", "UserPromptSubmit", "Stop", "SubagentStop", "SessionStart"]
        .iter()
        .map(|ev| (ev.to_string(), json!([{ "matcher": "", "hooks": [{ "type": "command", "command": write }] }])))
        .collect::<serde_json::Map<_, _>>()
        .into();
    std::fs::write(home.join(".claude/settings.json"), json!({ "hooks": each }).to_string()).expect("settings");
    let mut env = HashMap::new();
    for (k, v) in [
        ("HOME", home.to_string_lossy().to_string()),
        ("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}")),
        ("ANTHROPIC_API_KEY", key.to_string()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
        ("DISABLE_TELEMETRY", "1".into()),
        ("DISABLE_AUTOUPDATER", "1".into()),
        ("DISABLE_ERROR_REPORTING", "1".into()),
        ("HTTPS_PROXY", "http://127.0.0.1:9".into()),
        ("HTTP_PROXY", "http://127.0.0.1:9".into()),
        ("NO_PROXY", "127.0.0.1,localhost".into()),
        ("SHELL", "/bin/bash".into()),
    ] {
        env.insert(k.to_string(), v);
    }
    env
}

impl Office {
    /// Claude in a new terminal under `key`, in bee's folder (`ws`), its
    /// model playing `case`.
    fn claude(&self, key: &str, ws: &str, case: Value) -> Claude {
        let dir = std::env::temp_dir().join(format!("k2-claude-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let model = Model::start(&dir, case);
        let env = home(&dir, ws, model.port);
        let term = Term::run(key, ws, &needed("K2_TEST_REAL_CLAUDE"), vec!["--dangerously-skip-permissions".into()], env, dir.clone());
        let hooks = Hooks::forward(dir.join("hooks"), term.sid());
        term.wait("its input box", || term.screen().contains("bypass permissions on"));
        Claude { term, model, _hooks: hooks, ws: ws.to_string() }
    }

    fn real_bee(&self, case: Value) -> Claude {
        self.claude(&self.bee, &self.bee_dir.clone(), case)
    }

    fn real_sidecar(&self, case: Value) -> (Claude, String) {
        self.real_sidecar_in(&self.bee_dir.clone(), case)
    }

    /// A sidecar whose Claude works in `cwd`.
    fn real_sidecar_in(&self, cwd: &str, case: Value) -> (Claude, String) {
        let mut rest = None;
        let (term, address) = self.sidecar_with(|key| {
            let Claude { term, model, _hooks, ws } = self.claude(key, cwd, case);
            rest = Some((model, _hooks, ws));
            term
        });
        let (model, hooks, ws) = rest.expect("its Claude");
        (Claude { term, model, _hooks: hooks, ws }, address)
    }
}

impl Claude {
    /// The person's "go": the model answers it with the case's tool call.
    fn go(&self) {
        self.term.live.write(b"go").expect("type");
        std::thread::sleep(Duration::from_millis(300));
        self.term.live.write(b"\r").expect("enter");
    }

    fn asks(&self) {
        self.term.wait("a question", || self.term.screen().contains("Do you want to proceed?") || self.term.screen().contains("enter to select"));
        let sid = self.term.sid();
        self.term.wait("Needs you", || super::super::needs_you(&sid));
    }
}

fn bash(command: &str) -> Value {
    json!({ "tool": "Bash", "input": { "command": command, "description": "Clean up" } })
}

/// The zsh-only expansion that makes 2.1.358 ask under the skip flag.
const CANT_READ: &str = "F=$(echo a); for f in ${(f)F}; do echo $f; done";

/// What `k5 terminal read <address>` shows, the CLI in the admin agent's own
/// session.
fn screen_of(o: &Office, address: &str) -> String {
    shown_by(o, &["terminal", "read", address], address)
}

/// The same by the short form, `k5 read <address>`.
fn screen_by_the_short_form(o: &Office, address: &str) -> String {
    shown_by(o, &["read", address], address)
}

fn shown_by(o: &Office, words: &[&str], address: &str) -> String {
    let (rc, out, err) = o.k5(words);
    assert_eq!(rc, 0, "{address}: {out} {err}");
    out
}

/// `k5 terminal write <address> <args…> --why "…"`, the CLI in the admin
/// agent's own session; it went in.
fn typed(o: &Office, address: &str, args: &[&str]) {
    let mut all = vec!["terminal", "write", address];
    all.extend_from_slice(args);
    all.extend_from_slice(&["--why", "it belongs to its task"]);
    let (rc, out, err) = o.k5(&all);
    assert!(rc == 0 && out.contains("\"success\":true"), "{all:?}: {rc} {out} {err}");
}

/// The number on the screen's line whose choice starts with `label`, as an
/// agent reads it.
fn number_of(screen: &str, label: &str) -> String {
    screen
        .lines()
        .find_map(|l| {
            let l = l.trim_start_matches([' ', '❯']);
            let (n, rest) = l.split_once(". ")?;
            (n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(label)).then(|| n.to_string())
        })
        .unwrap_or_else(|| panic!("no choice {label:?} on: {screen}"))
}

/// 1. A yes: told, read, the number of "Yes" typed; it ran; one row.
#[test]
#[ignore = "the real Claude Code program with a scripted model: K2_TEST_REAL_CLAUDE, K2_TEST_STANDIN"]
fn real_claude_yes() {
    let o = office();
    let c = o.real_bee(bash(CANT_READ));
    c.go();
    c.asks();
    let said = o.watched();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains(&format!("- {} needs you", o.handle())), "{}", said[0]);
    let screen = screen_of(&o, &o.handle());
    typed(&o, &o.handle(), &["--keys", &number_of(&screen, "Yes")]);
    c.model.wait_heard("bad substitution");
    let sid = c.term.sid();
    c.term.wait("Needs you goes off", || !super::super::needs_you(&sid));
    let rows = o.records();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].detail.as_deref().expect("detail").contains("Do you want to proceed?"), "{rows:?}");
    let d: serde_json::Value = serde_json::from_str(rows[0].detail.as_deref().expect("detail")).expect("its detail");
    println!("ROW| outcome={} why={:?} address={} typed={}", rows[0].outcome, rows[0].why, d["address"], d["typed"]);
    for l in d["screen"].as_str().expect("the screen it saw").lines() {
        println!("ROW SCREEN| {l}");
    }
    std::thread::sleep(Duration::from_secs(2));
    for l in c.term.screen().lines().filter(|l| !l.trim().is_empty()) {
        println!("AFTER| {l}");
    }
}

/// 2. A no, in a sidecar by the number of "No", and in the main chat by
/// Esc: the question ends, nothing runs, "Needs you" goes off.
#[test]
#[ignore = "the real Claude Code program with a scripted model: K2_TEST_REAL_CLAUDE, K2_TEST_STANDIN"]
fn real_claude_no_in_a_sidecar() {
    let o = office();
    // In a sidecar, the number of "No".
    let (c, addr) = o.real_sidecar(bash(CANT_READ));
    c.go();
    c.asks();
    let said = o.watched();
    assert!(said.iter().any(|m| m.contains(&format!("- {addr} needs you"))), "{said:?}");
    let screen = screen_by_the_short_form(&o, &addr);
    a_look();
    typed(&o, &addr, &["--keys", &number_of(&screen, "No")]);
    c.no_ends_the_question("a no by its number in a sidecar");
    // In the main chat, Esc.
    let m = o.real_bee(bash(CANT_READ));
    m.go();
    m.asks();
    assert!(screen_of(&o, &o.handle()).contains("Do you want to proceed?"));
    a_look();
    typed(&o, &o.handle(), &["--keys", "esc"]);
    m.no_ends_the_question("Esc in the main chat");
}

/// The time an agent takes to read a question before it answers. A prompt
/// answered before the screen watch saw it twice (some 0.8 s) is known to
/// the row only by its hooks, and a no sends none.
fn a_look() {
    std::thread::sleep(Duration::from_millis(1500));
}

impl Claude {
    /// After a no: the question is gone, nothing ran, and "Needs you" goes
    /// off within a few seconds.
    fn no_ends_the_question(&self, what: &str) {
        self.term.wait("the question gone", || !self.term.screen().contains("Do you want to proceed?"));
        let sid = self.term.sid();
        let since = Instant::now();
        while super::super::needs_you(&sid) && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let left = since.elapsed().as_millis();
        for l in self.term.screen().lines().filter(|l| !l.trim().is_empty()) {
            println!("AFTER NO| {l}");
        }
        println!("AFTER NO| {what}: needs you off after {left} ms");
        assert!(!super::super::needs_you(&sid), "{what}: \"Needs you\" still on {left} ms after the question went");
        assert!(!self.model.heard().contains("bad substitution"), "{what}: it didn't run");
    }
}

fn which_folder() -> Value {
    json!({ "tool": "AskUserQuestion", "input": { "questions": [{ "question": "Which folder should I clean?", "header": "Folder", "multiSelect": false, "options": [{ "label": "build", "description": "The build output" }, { "label": "scratch", "description": "The scratch folder" }] }] } })
}

/// 3. A choice by arrows: down, enter (as `--keys down,enter` sends them);
/// Claude goes on with the second choice.
#[test]
#[ignore = "the real Claude Code program with a scripted model: K2_TEST_REAL_CLAUDE, K2_TEST_STANDIN"]
fn real_claude_choice_by_arrows() {
    let o = office();
    let c = o.real_bee(which_folder());
    c.go();
    c.asks();
    assert!(screen_of(&o, &o.handle()).contains("Which folder should I clean?"));
    typed(&o, &o.handle(), &["--keys", "down,enter"]);
    c.model.wait_heard("scratch");
}

/// 4. A typed sentence: its own "type something" choice, then the words.
#[test]
#[ignore = "the real Claude Code program with a scripted model: K2_TEST_REAL_CLAUDE, K2_TEST_STANDIN"]
fn real_claude_typed_sentence() {
    let o = office();
    let c = o.real_bee(which_folder());
    c.go();
    c.asks();
    let screen = screen_of(&o, &o.handle());
    typed(&o, &o.handle(), &["--keys", &number_of(&screen, "Type something")]);
    std::thread::sleep(Duration::from_millis(500));
    typed(&o, &o.handle(), &["the old logs folder please"]);
    c.model.wait_heard("the old logs folder please");
    assert_eq!(o.records().len(), 2);
}

/// 5. The second switch off: the same real question tells nobody, and the
/// read and the write are refused.
#[test]
#[ignore = "the real Claude Code program with a scripted model: K2_TEST_REAL_CLAUDE, K2_TEST_STANDIN"]
fn real_claude_switch_off() {
    let o = office();
    answers(&o.kes, false);
    let c = o.real_bee(bash(CANT_READ));
    c.go();
    c.asks();
    assert!(o.watched().is_empty());
    let (rc, out, err) = o.k5(&["read", &o.handle()]);
    assert!(rc != 0 && !out.contains("Do you want to proceed?"), "read: {rc} {out} {err}");
    let (_, out, err) = o.k5(&["terminal", "write", &o.handle(), "--keys", "1", "--why", "x"]);
    assert!(!out.contains("\"success\":true"), "write: {out} {err}");
    std::thread::sleep(Duration::from_secs(1));
    assert!(c.term.screen().contains("Do you want to proceed?"), "still asks");
}
