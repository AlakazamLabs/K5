//! The bell on a running server with the real Claude Code, Codex, Gemini and
//! Grok programs (a scripted model, no account): each asks, the Admin Agent's
//! terminal gets one message, it reads and answers with the CLI from that
//! terminal, the program goes on, and "Needs you" goes off. Quiet work with a
//! picture of a question in its text rings nobody.
//!
//! Run by `scripts/ci/admin-agent-real-clis-run.sh`, which installs the
//! programs; a missing one fails the test.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::support::app_fixture::*;
use k2_core::activity::Display;

/// The longest wait for a program or a message. A question the server only
/// sees on the screen waits a minute for whoever typed right before it.
const PATIENCE: Duration = Duration::from_secs(100);

struct Model(Child);

impl Drop for Model {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn here(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/bell").join(file)
}

async fn until(what: &str, longest: Duration, mut ok: impl FnMut() -> bool) -> Result<Duration, String> {
    let from = Instant::now();
    while !ok() {
        if from.elapsed() > longest {
            return Err(format!("never in {} s: {what}", longest.as_secs()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(from.elapsed())
}

async fn spawn(port: u16, ws: &Ws, command: &Path, args: Vec<String>) -> String {
    let body = json!({ "agent_name": ws.id, "cwd": ws.path.to_string_lossy(), "command": command.to_string_lossy(), "args": args, "cols": 110, "rows": 45 });
    let r = post(port, "/cli/sessions/v2/spawn", OWNER, body).await;
    assert_eq!(r.status, 200, "spawn {}: {}", command.display(), r.body);
    r.json()["sessionId"].as_str().expect("a session id").to_string()
}

/// The stand-in Admin Agent, seen from outside.
struct Admin {
    dir: PathBuf,
    orders: usize,
}

impl Admin {
    /// What arrived about `handle`, one line a question.
    fn told(&self, handle: &str) -> Vec<String> {
        let inbox = std::fs::read_to_string(self.dir.join("inbox")).unwrap_or_default();
        inbox.lines().filter(|l| l.contains(&format!("- {handle} "))).map(String::from).collect()
    }

    /// It runs the CLI with `words` in its own terminal.
    async fn runs(&mut self, words: &[&str]) -> Result<String, String> {
        self.orders += 1;
        let (order, done) = (self.dir.join(format!("{}.order", self.orders)), self.dir.join(format!("{}.done", self.orders)));
        std::fs::write(order.with_extension("draft"), json!(words).to_string()).expect("an order");
        std::fs::rename(order.with_extension("draft"), order).expect("an order");
        until("its command's end", PATIENCE, || done.exists()).await?;
        let r: Value = serde_json::from_str(&std::fs::read_to_string(done).expect("its answer")).expect("json");
        match r["code"].as_i64() {
            Some(0) => Ok(r["out"].as_str().expect("out").to_string()),
            code => Err(format!("{words:?} ended with {code:?}: {} {}", r["out"], r["err"])),
        }
    }
}

/// What stands around a step that went wrong: the session's row, the hook
/// files, and what the stand-in's terminal has to find the server by.
fn around(home: &Path, tool: &str, sid: &str, port: u16) -> String {
    let settings = home.join(format!(".{tool}/settings.json"));
    let ours = std::fs::read_to_string(&settings).map(|s| s.matches("notify.sh").count());
    let script = k2_core::agent_hooks::install::script_path(home);
    let has = std::fs::read_to_string(home.join("bell/env")).unwrap_or_default();
    format!(
        "its row: {}\n{}: {ours:?} hook entries\n{}: {:?} bytes\nthe server's port: {port}; the stand-in has: {has}",
        k2_daemon::activity_store::row_json(sid).unwrap_or_default(),
        settings.display(),
        script.display(),
        std::fs::metadata(&script).map(|m| m.len()),
    )
}

/// The owner types `text` into terminal `sid`; `enter`: and sends it.
async fn types(port: u16, sid: &str, text: &str, enter: bool) -> Result<(), String> {
    let pq = format!("/cli/terminal/write?token={}&id={sid}&message={}&no_submit={}", enc(OWNER), enc(text), !enter);
    let r = tokio::task::spawn_blocking(move || req_blocking(port, "POST", &pq, None)).await.expect("a request");
    if r.status == 200 { Ok(()) } else { Err(format!("typing {text:?}: {} {}", r.status, r.body)) }
}

async fn screen(port: u16, sid: &str) -> String {
    get(port, "/cli/terminal/read", OWNER, &format!("id={sid}&lines=60")).await.body
}

/// `steps`: what the model is told to do; the key that says yes to each.
/// `hooks`: the server's own stand in the program's settings.
async fn rings(tool: &str, var: &str, hooks: bool, steps: &[(&str, &str)]) {
    let program = std::env::var(var).unwrap_or_else(|_| panic!("{var} must name the program for this test"));
    let env = setup(&[(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1")]);
    let d = k2_daemon::test_harness::start(OWNER).await;
    // What a terminal's commands and hooks need to find the server, as at its
    // start.
    k2_core::hook_config::set_port(d.port);
    k2_core::hook_config::set_token(OWNER.to_string());
    let (kes, bee) = (seed_ws(&env, "kes"), seed_ws(&env, "bee"));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::admin_agent::set_server(&conn, true, "test", 1).expect("the server's switch");
        k2_core::admin_agent::set_agent(&conn, &kes.id, true, "test", 1, &[]).expect("its first switch");
        assert_eq!(k2_core::admin_agent::set_answers_questions(&conn, &kes.id, true).expect("its second switch"), 1);
    }
    let dir = env.path().join("bell");
    std::fs::create_dir_all(&dir).expect("dir");
    let cli = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2");
    let mut admin = Admin { dir: dir.clone(), orders: 0 };
    let words = [here("standin_admin.py"), dir.clone(), k2_core::test_env::bash_program().into(), cli];
    let me = spawn(d.port, &kes, Path::new("/usr/bin/python3"), words.iter().map(|w| w.to_string_lossy().into_owned()).collect()).await;
    // Its main chat, as a chat's own start writes it: messages go there.
    k2_core::db::shared()
        .lock()
        .execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at, active_terminal_id) VALUES (?1, ?1, ?2, 'claude', 'user', 'running', unixepoch(), ?2)",
            rusqlite::params![kes.id, me],
        )
        .expect("its chat's row");

    let mut model = Command::new("python3");
    model.arg(here("standin_clis.py")).args([tool, program.as_str()]).args([env.path(), bee.path.as_path(), dir.as_path()]);
    let _model = Model(model.spawn().expect("the scripted model"));
    let script = dir.join(tool);
    until("the scripted model", PATIENCE, || script.exists()).await.expect("a model");
    // The server's own hooks beside the program's settings, as its start puts
    // them there.
    if hooks {
        let report = k2_core::agent_hooks::install::run(&k2_core::agent_hooks::install::InstallRequest {
            home: env.path(),
            daemon_version: env!("CARGO_PKG_VERSION"),
            claude_version: Some("2.1.358".into()),
            agy_version: None,
            remove: false,
        });
        eprintln!("BELL {tool}: hooks {report:?}");
    }
    let sid = spawn(d.port, &bee, &script, vec![]).await;
    tokio::time::sleep(Duration::from_secs(12)).await;

    let needs = || k2_daemon::activity_store::with_row(&sid, |r| r.display == Display::Waiting).unwrap_or(false);
    let mut wrong = Vec::new();
    let mut told = admin.told("bee").len();
    for (i, (mode, yes)) in steps.iter().enumerate() {
        let n = i + 1;
        let one = async {
            types(d.port, &sid, &format!("STEP-{n}-{mode} please"), true).await?;
            if *mode == "work" {
                let rang = until("a bell", Duration::from_secs(40), || admin.told("bee").len() > told).await;
                return match rang {
                    Err(_) => Ok("quiet for 40 s, as it should be".to_string()),
                    Ok(_) => Err(format!("rang while it worked: {:?}", admin.told("bee").last())),
                };
            }
            let log = dir.join("model.log");
            until("the model's call", PATIENCE, || std::fs::read_to_string(&log).unwrap_or_default().contains(&format!("call {n} "))).await?;
            let on = until("Needs you", PATIENCE, needs).await?;
            let arrived = until("the message to the Admin Agent", PATIENCE, || admin.told("bee").len() > told).await?;
            let seen = admin.runs(&["terminal", "read", "bee"]).await?;
            let answered = admin.runs(&["terminal", "write", "bee", "--keys", yes, "--why", "it belongs to its task"]).await?;
            let off = until("Needs you goes off", PATIENCE, || !needs()).await?;
            if *mode == "cmd" {
                let made = bee.path.join(format!("made_{n}"));
                until("the command it said yes to", PATIENCE, || made.exists()).await?;
            }
            tokio::time::sleep(Duration::from_secs(4)).await;
            let more = admin.told("bee").len() - told;
            if more != 1 {
                return Err(format!("{more} messages for one question"));
            }
            Ok(format!("on after {:.1} s, told {:.1} s later, off {:.1} s after the answer; it read {} lines, {}", on.as_secs_f32(), arrived.as_secs_f32(), off.as_secs_f32(), seen.lines().count(), answered.trim()))
        }
        .await;
        match one {
            Ok(how) => eprintln!("BELL {tool} {n} {mode}: {how}"),
            Err(why) => {
                eprintln!("BELL {tool} {n} {mode}: WRONG {why}\n{}\nits screen:\n{}\nthe Admin Agent's:\n{}", around(env.path(), tool, &sid, d.port), screen(d.port, &sid).await, screen(d.port, &me).await);
                wrong.push(format!("{n} {mode}: {why}"));
                // The next step starts from an empty input box.
                let _ = types(d.port, &sid, "\u{1b}", false).await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
        told = admin.told("bee").len();
    }
    eprintln!("BELL {tool}: the model's log\n{}", std::fs::read_to_string(dir.join("model.log")).unwrap_or_default());
    drop(d);
    assert!(wrong.is_empty(), "{tool}: {} of {} wrong:\n{}", wrong.len(), steps.len(), wrong.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the real Claude Code program: scripts/ci/admin-agent-real-clis-run.sh"]
async fn claude_rings_and_is_answered() {
    rings("claude", "K2_TEST_REAL_CLAUDE", true, &[("cmd", "1"), ("ask", "1"), ("work", ""), ("cmd", "1")]).await;
}

/// With its hooks gone, Claude's question is still seen on its screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the real Claude Code program: scripts/ci/admin-agent-real-clis-run.sh"]
async fn claude_without_its_hooks_rings_and_is_answered() {
    rings("claude", "K2_TEST_REAL_CLAUDE", false, &[("cmd", "1")]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the real Codex program: scripts/ci/admin-agent-real-clis-run.sh"]
async fn codex_rings_and_is_answered() {
    rings("codex", "K2_TEST_REAL_CODEX", true, &[("cmd", "enter"), ("cmd", "enter"), ("work", ""), ("cmd", "enter")]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the real Gemini program: scripts/ci/admin-agent-real-clis-run.sh"]
async fn gemini_rings_and_is_answered() {
    rings("gemini", "K2_TEST_REAL_GEMINI", true, &[("cmd", "enter"), ("ask", "enter"), ("work", ""), ("cmd", "enter")]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the real Grok program: scripts/ci/admin-agent-real-clis-run.sh"]
async fn grok_rings_and_is_answered() {
    rings("grok", "K2_TEST_REAL_GROK", true, &[("cmd", "enter"), ("ask", "enter"), ("work", ""), ("cmd", "enter")]).await;
}
