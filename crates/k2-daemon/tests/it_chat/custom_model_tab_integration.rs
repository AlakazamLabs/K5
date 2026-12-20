//! A custom model in a tab, end to end through the real dispatcher: a
//! person opens it from its preset, writes to its Thread, the program reads
//! the message and answers with the real CLI, and the phone's push is
//! queued. Then the program is gone and the next message starts it again on
//! the same Thread.
//!
//! The model is a shell script under `K2_TEST_AGENT_SHIM_DIR`; the push
//! gateway is the loopback fake of `thread_read_integration`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value as J};

use super::thread_read_integration::{ensure_fake_gateway, futures_block, gateway_mark, ok, person_post, register, wait_pushes, OWNER_TOKEN};

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Logs its start and every line it reads, and answers each Thread message
/// with the CLI, as a model that can run commands does.
fn fake_model(home: &Path) -> String {
    let cli = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2");
    let cli = dunce::canonicalize(&cli).expect("cli/k2");
    format!(
        "#!/bin/sh\n\
         printf 'start args=<%s> base=%s cell=%s\\n' \"$*\" \"$MODEL_BASE\" \"$K2_CELL\" >> '{home}/model.log'\n\
         while IFS= read -r line; do\n\
           printf 'got <%s>\\n' \"$line\" >> '{home}/model.log'\n\
           addr=$(printf '%s' \"$line\" | sed -n 's/.*\\[thread:\\([^]]*\\)\\].*/\\1/p')\n\
           [ -n \"$addr\" ] && '{cli_path}' thread \"$addr\" 'answer from the model' </dev/null >> '{home}/answer.out' 2>&1\n\
         done\n",
        home = home.display(),
        cli_path = cli.display(),
    )
}

struct Env {
    home: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: k2_core::test_env::SerialGuard,
}

impl Drop for Env {
    fn drop(&mut self) {
        for (key, s) in k2_daemon::v2_session_map::snapshot() {
            if s.cwd.as_ref().is_some_and(|p| p.starts_with(&self.home)) {
                k2_daemon::v2_session_map::unregister(&key);
                s.kill();
            }
        }
        for (name, was) in self.saved.drain(..) {
            match was {
                Some(v) => std::env::set_var(name, v),
                None => std::env::remove_var(name),
            }
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn setup() -> Env {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    ensure_fake_gateway();
    k2_core::push::budget::global().reset_for_tests();
    // Short: a session's socket path must fit.
    let home = k2_core::test_env::short_tmp(format!("k2cm-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    // In a node_modules folder: a test's stand-ins there count as installed.
    let shim = home.join("node_modules");
    std::fs::create_dir_all(&shim).expect("shim dir");
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).expect("k2 home");
    k2_core::test_env::write_executable(&shim.join("fake-model"), &fake_model(&home));
    let saved = ["HOME", "K2_TEST_AGENT_SHIM_DIR"].map(|n| (n, std::env::var_os(n))).into();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &shim);
    k2_core::db::init_for_tests();
    Env { home, saved, _guard: guard }
}

/// The daemon's port in its terminals' environment, as the daemon sets it at
/// boot (the test daemon sets it on Windows only): the CLI asks for one even
/// when it goes over the session's socket. The old one is put back after.
struct HookPort(u16);

impl HookPort {
    fn set(port: u16) -> HookPort {
        let was = k2_core::hook_config::get_port();
        k2_core::hook_config::set_port(port);
        HookPort(was)
    }
}

impl Drop for HookPort {
    fn drop(&mut self) {
        k2_core::hook_config::set_port(self.0);
    }
}

/// A registered workspace: (id, handle, folder).
fn workspace(home: &Path) -> (String, String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("cm{}", &id[..8]);
    let path = home.join(&handle);
    std::fs::create_dir_all(&path).expect("workspace dir");
    let path = path.to_string_lossy().into_owned();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, path]).expect("project");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", params![uuid::Uuid::new_v4().to_string(), id])
        .expect("workspaces row");
    (id, handle, path)
}

/// A preset that runs an approved profile of `fake-model`.
fn model(profile: J) -> String {
    use k2_core::models::store;
    let id = format!("fake-{}", uuid::Uuid::new_v4().simple());
    let mut file = json!({
        "format": 1, "id": id, "name": "Fake Model",
        // Kept by its full path, as an added model is.
        "program": { "find": [std::path::Path::new(&std::env::var("K2_TEST_AGENT_SHIM_DIR").expect("the shim folder")).join("fake-model")] },
        "launch": { "args": ["--chat"], "env": { "MODEL_BASE": "http://localhost:1234" } },
        "ready": { "use": "settle@1", "ms": 200 },
        "message": { "use": "keys@1", "steps": [["paste", 50], ["return", 50]] },
        "stop": { "use": "keys@1", "steps": [["esc", 0]] },
    });
    for (k, v) in profile.as_object().expect("object") {
        file[k.as_str()] = v.clone();
    }
    k2_core::db_ops::presets_create_full(Some(&id), "Fake Model", "not-yet", None, None, None, None).expect("preset");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let author = store::Author { by: "owner", origin: "person", workspace_id: None };
    let (rev, _) = store::save_draft(&conn, &file.to_string(), author).expect("draft");
    store::approve(&conn, &id, rev, "owner").expect("approve");
    store::use_for_preset(&conn, &id, &id, rev).expect("use");
    id
}

/// A model that loads for two seconds and throws away what is typed
/// meanwhile, as a terminal program does when it takes the terminal over.
fn slow_model(home: &Path) -> String {
    let body = fake_model(home);
    let load = format!(
        "if read -t 2 -r early; then printf 'early <%s>\\n' \"$early\" >> '{}/model.log'; sleep 2; fi\nprintf '\\033[?2004hready> '\n",
        home.display()
    );
    let (first, rest) = body.split_once("while IFS=").expect("its loop");
    format!("{}{load}while IFS={rest}", first.replacen("#!/bin/sh", "#!/bin/bash", 1))
}

fn wait_for(what: &str, path: &Path, done: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if done(&text) {
            return text;
        }
        if Instant::now() > deadline {
            let answers = std::fs::read_to_string(path.with_file_name("answer.out")).unwrap_or_default();
            panic!("{what} never came to {}: {text:?}; the CLI said {answers:?}", path.display());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn open_tab(port: u16, cwd: &str, preset: &str) -> (String, J) {
    let pane = uuid::Uuid::new_v4().to_string();
    let body = json!({ "agent_name": format!("tab-{pane}"), "cwd": cwd, "command": "fake-model", "args": ["--chat"], "preset_id": preset });
    let v = ok(port, "POST", &format!("/cli/sessions/v2/spawn?token={OWNER_TOKEN}"), Some(body));
    (pane, v)
}

/// The agent's posts in the Thread at `addr`.
fn answers(port: u16, addr: &str) -> Vec<J> {
    let v = ok(port, "GET", &format!("/cli/thread?token={OWNER_TOKEN}&addr={addr}&limit=50"), None);
    v["items"].as_array().expect("items").iter().filter(|i| i["doc"]["body"] == "answer from the model").map(|i| i["doc"].clone()).collect()
}

/// `log`: the model's log; the CLI's own output is beside it.
fn wait_answers(port: u16, addr: &str, want: usize, log: &Path) -> Vec<J> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let got = answers(port, addr);
        if got.len() >= want {
            return got;
        }
        if Instant::now() > deadline {
            let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
            panic!("{want} answer(s) in {addr}, got {got:?}; the CLI said {:?}; the model's log: {:?}", read(&log.with_file_name("answer.out")), read(log));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_custom_model_in_a_tab_gets_a_thread_message_answers_it_and_the_phone_hears() {
    let env = setup();
    let log = env.home.join("model.log");
    let d = futures_block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    let _port = HookPort::set(port);
    tokio::task::block_in_place(|| {
        let (_, ws, cwd) = workspace(&env.home);
        let preset = model(json!({}));
        register(port, OWNER_TOKEN, "custom-model");

        // 1. The tab is an agent's: an address, a conversation, its
        // environment and who it is.
        let (pane, spawned) = open_tab(port, &cwd, &preset);
        assert_eq!(spawned["conversationId"], pane.as_str(), "the Thread it answers in: {spawned}");
        let start = wait_for("its start", &log, |t| t.contains("start "));
        assert!(start.contains("start args=<--chat> base=http://localhost:1234 cell=sidecar"), "{start}");
        let live = ok(port, "GET", &format!("/cli/sessions/list-for-workspace?token={OWNER_TOKEN}&path={cwd}"), None);
        let row = live.as_array().expect("rows").iter().find(|r| r["agentName"] == format!("tab-{pane}")).unwrap_or_else(|| panic!("its row: {live}"));
        let addr = format!("{ws}/1");
        assert_eq!((row["kind"].as_str(), row["handle"].as_str()), (Some("sidecar"), Some(addr.as_str())), "{row}");

        // 2. A person writes to it. Nothing else told this model how to
        // answer, so the message does.
        let mark = gateway_mark();
        person_post(port, OWNER_TOKEN, &addr, "are you there?");
        let name = k2_core::brand::CLI_NAME;
        let told = format!("[thread:{addr}] are you there? (Answer by running: {name} thread {addr} \"…\". Nobody sees this terminal.)>");
        wait_for("the message", &log, |t| t.contains(&told));

        // 3. Its answer is in the Thread, in its own name, and the phone's
        // push is queued for that conversation.
        let got = wait_answers(port, &addr, 1, &log);
        assert_eq!(got[0]["from"], addr.as_str(), "{got:?}");
        let pushes = wait_pushes(mark, 1, |p| p["data"]["conversationId"] == pane.as_str());
        assert!(!pushes.is_empty(), "no push for the answer");
        assert_eq!(pushes[0]["data"]["kind"], "thread", "{pushes:?}");

        // 4. It has answered here once, so the next message is only the message.
        person_post(port, OWNER_TOKEN, &addr, "and again?");
        wait_for("the second message", &log, |t| t.contains(&format!("[thread:{addr}] and again?>")));
        wait_answers(port, &addr, 2, &log);

        // 5. Stop sends the key its profile names.
        let stopped = ok(port, "POST", &format!("/cli/sidecar/interrupt?token={OWNER_TOKEN}"), Some(json!({ "workspace": ws, "name": "1" })));
        assert_eq!((stopped["key"].as_str(), stopped["interrupted"].as_bool()), (Some("esc"), Some(true)), "{stopped}");

        // 6. The program is gone. The next message starts the same model in
        // its place, on the same Thread.
        k2_daemon::v2_session_map::unregister(&format!("tab-{pane}")).expect("it ran").kill();
        person_post(port, OWNER_TOKEN, &addr, "wake up");
        let log_text = wait_for("the message after the wake", &log, |t| t.contains(&format!("[thread:{addr}] wake up>")));
        let starts: Vec<&str> = log_text.lines().filter(|l| l.starts_with("start ")).collect();
        assert_eq!(starts.len(), 2, "{log_text}");
        assert_eq!(starts[0], starts[1], "the same command, environment and role");
        wait_answers(port, &addr, 3, &log);
    });
}

/// A model told how to answer at its start gets the brief on its command
/// line and nothing added to a message; its first message after a wake goes
/// on the command line too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_model_with_a_brief_flag_is_told_at_its_start() {
    let env = setup();
    let log = env.home.join("model.log");
    let d = futures_block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    tokio::task::block_in_place(|| {
        let (_, ws, cwd) = workspace(&env.home);
        let preset = model(json!({
            "brief": { "use": "flag@1", "flag": "--system" },
            "launch": { "args": ["--chat"], "firstMessage": { "use": "flag@1", "flag": "--first" } },
        }));
        let (pane, _) = open_tab(port, &cwd, &preset);
        let addr = format!("{ws}/1");
        let start = wait_for("its start", &log, |t| t.contains("cell=sidecar"));
        assert!(start.contains("--chat --system K2 cell (this session)") && start.contains(&format!("address:   {addr}")), "{start}");
        person_post(port, OWNER_TOKEN, &addr, "hello");
        wait_for("the message", &log, |t| t.contains(&format!("[thread:{addr}] hello>")));

        k2_daemon::v2_session_map::unregister(&format!("tab-{pane}")).expect("it ran").kill();
        person_post(port, OWNER_TOKEN, &addr, "first thing");
        let text = wait_for("the second start", &log, |t| t.matches("start args=").count() == 2 && t.matches("cell=sidecar").count() == 2);
        assert!(text.contains("--first [from ") && text.contains(&format!("[thread:{addr}] first thing>")), "{text}");
        // The wake starts it through the agent door (spawn.rs): its brief flag is on that start too.
        let woken = text.rsplit("start args=").next().unwrap_or_default();
        assert!(woken.contains("--system K2 cell (this session)"), "the woken start has no brief: {woken}");
    });
}

/// A terminal-only model stays a terminal: no address, no Thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_terminal_only_model_gets_no_address() {
    let env = setup();
    let log = env.home.join("model.log");
    let d = futures_block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    tokio::task::block_in_place(|| {
        let (_, _, cwd) = workspace(&env.home);
        let preset = model(json!({ "message": { "use": "acp@1" } }));
        let (pane, spawned) = open_tab(port, &cwd, &preset);
        assert!(spawned.get("conversationId").is_none(), "{spawned}");
        let start = wait_for("its start", &log, |t| t.contains("start "));
        assert!(start.contains("base=http://localhost:1234 cell=\n"), "{start:?}");
        let live = ok(port, "GET", &format!("/cli/sessions/list-for-workspace?token={OWNER_TOKEN}&path={cwd}"), None);
        let row = live.as_array().expect("rows").iter().find(|r| r["agentName"] == format!("tab-{pane}")).unwrap_or_else(|| panic!("its row: {live}"));
        assert_eq!((row["kind"].as_str(), row["handle"].as_str()), (Some("other"), Some("")), "{row}");
    });
}

/// The first message right after the start waits until the model can read:
/// typed while it loads it is lost, and nothing would say so. The next one
/// follows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_message_waits_until_the_model_can_read() {
    let env = setup();
    let log = env.home.join("model.log");
    k2_core::test_env::write_executable(&env.home.join("node_modules/fake-model"), &slow_model(&env.home));
    let d = futures_block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    let _port = HookPort::set(port);
    tokio::task::block_in_place(|| {
        let (_, ws, cwd) = workspace(&env.home);
        let preset = model(json!({ "ready": { "use": "bracketed-paste@1" } }));
        open_tab(port, &cwd, &preset);
        let addr = format!("{ws}/1");
        person_post(port, OWNER_TOKEN, &addr, "the first one");
        person_post(port, OWNER_TOKEN, &addr, "the second one");
        let got = wait_for("both messages", &log, |t| t.contains("the first one") && t.contains("the second one"));
        assert!(!got.contains("early <"), "typed while it was loading: {got}");
        wait_answers(port, &addr, 2, &log);
    });
}
