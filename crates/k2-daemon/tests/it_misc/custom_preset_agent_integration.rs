//! GL44 / GL45 (prd-gardens-local-services-v1 Appendix A, asks A and B):
//! a custom-preset agent (a no-model program, appa's `board-keeper`) gets
//! a pinned Thread conversation and a supported lifecycle hook.
//!
//! - `k2 thread <custom-agent>` resolves for reading and posting, before
//!   and after the first launch, and keeps one id across launches.
//! - A Thread post reaches the program's stdin as
//!   `[from …] [thread:<addr>] <text>` (a recorder program logs stdin).
//! - A workspace that moved Claude → custom does not reuse the stale
//!   Claude id.
//! - `k2 hooks emit` (the real `cli/k2`) run by the program inside its PTY
//!   is accepted on the session's own passport and cell socket, claims as
//!   the PTY child even from a grandchild shell; the same passport from a
//!   process outside the PTY is not counted (exit 1).
//!
//! Headless: in-memory DB, a short temp `$HOME`, the agent is a `/bin/sh`
//! shim under `K2_TEST_AGENT_SHIM_DIR`; no LLM CLI is ever started.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use rusqlite::params;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

struct TestEnv {
    home: PathBuf,
    prev_home: Option<std::ffi::OsString>,
    prev_shim: Option<std::ffi::OsString>,
    _guard: k2_core::test_env::SerialGuard,
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        for (key, s) in k2_daemon::v2_session_map::snapshot() {
            if s.cwd.as_ref().is_some_and(|p| p.starts_with(&self.home)) {
                k2_daemon::v2_session_map::unregister(&key);
                s.kill();
            }
        }
        match self.prev_home.take() {
            Some(p) => std::env::set_var("HOME", p),
            None => std::env::remove_var("HOME"),
        }
        match self.prev_shim.take() {
            Some(p) => std::env::set_var("K2_TEST_AGENT_SHIM_DIR", p),
            None => std::env::remove_var("K2_TEST_AGENT_SHIM_DIR"),
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn k2_cli() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../cli/k2");
    assert!(p.is_file(), "cli/k2 missing at {}", p.display());
    dunce::canonicalize(&p).expect("canonical cli path")
}

/// `board-keeper`: emits its lifecycle through the real CLI (once
/// directly, once from a grandchild `sh -c`), then logs every stdin line.
fn keeper_script(home: &Path) -> String {
    let cli_path = k2_cli();
    format!(
        "#!/bin/sh\n\
         K2CLI='{cli_path}'\n\
         \"$K2CLI\" hooks emit SessionStart --json '{{\"source\":\"startup\"}}' > '{home}/emit1.out' 2>&1\n\
         echo \"rc=$?\" >> '{home}/emit1.out'\n\
         /bin/sh -c \"'$K2CLI' hooks emit UserPromptSubmit\" > '{home}/emit2.out' 2>&1\n\
         echo \"rc=$?\" >> '{home}/emit2.out'\n\
         while IFS= read -r line; do printf '%s\\n' \"$line\" >> '{home}/keeper.log'; done\n",
        cli_path = cli_path.display(),
        home = home.display(),
    )
}

fn setup() -> TestEnv {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    // Short: per-cell socket paths must fit SUN_LEN.
    // Windows: "/tmp" has no drive there (unlike the cwd the PTY and the
    // harness record), so it uses the temp folder.
    #[cfg(not(windows))]
    let home = PathBuf::from(format!("/tmp/k2cp-{:x}", nanos % 0xffff_ffff));
    #[cfg(windows)]
    let home = std::env::temp_dir().join(format!("k2cp-{:x}", nanos % 0xffff_ffff));
    let shim_dir = home.join("shim");
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).expect("k2 home");
    std::fs::create_dir_all(&shim_dir).expect("shim dir");
    let shim = shim_dir.join("board-keeper");
    k2_core::test_env::write_executable(&shim, &keeper_script(&home));
    let env = TestEnv {
        prev_home: std::env::var_os("HOME"),
        prev_shim: std::env::var_os("K2_TEST_AGENT_SHIM_DIR"),
        home: home.clone(),
        _guard: guard,
    };
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &shim_dir);
    k2_core::test_isolation::assert_isolated_from_prod();
    k2_core::db::init_for_tests();
    env
}

struct Ws {
    id: String,
    path: PathBuf,
}

/// A workspace whose default agent is the `board-keeper` custom preset.
fn seed_custom_ws(home: &Path, handle: &str) -> Ws {
    let path = home.join(handle);
    std::fs::create_dir_all(&path).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let preset = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
         VALUES (?1, ?2, 'board-keeper', '', 1, 990, 0)",
        params![preset, format!("keeper-{preset}")],
    )
    .expect("seed preset");
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, default_agent) VALUES (?1, ?2, ?3, ?2, ?4)",
        params![id, handle, path.to_string_lossy(), preset],
    )
    .expect("seed project");
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')",
        params![uuid::Uuid::new_v4().to_string(), id],
    )
    .expect("seed workspaces row");
    Ws { id, path }
}

fn pinned_row(project_id: &str) -> (Option<String>, String) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = k2_core::db::schema::WorkspaceSession::get(&conn, project_id)
        .expect("read row")
        .expect("a workspace_sessions row");
    (row.session_id, row.harness)
}

fn get_thread(addr: &str) -> serde_json::Value {
    let mut p = HashMap::new();
    p.insert("addr".to_string(), addr.to_string());
    let resp = k2_daemon::overlay_routes::dispatch("/cli/thread", &p).expect("thread route");
    assert!(resp.status.starts_with("200"), "GET thread {addr}: {} {}", resp.status, resp.body);
    serde_json::from_str(&resp.body).unwrap_or_else(|e| panic!("thread JSON ({e}): {}", resp.body))
}

fn wait_file_contains(path: &Path, needle: &str, secs: u64) -> String {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(needle) {
            return text;
        }
        if Instant::now() > deadline {
            panic!("{needle:?} never reached {}; got {text:?}", path.display());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_preset_gets_a_thread_and_reports_its_lifecycle() {
    let env = setup();
    // Windows has no per-cell socket: the program's `k2 hooks emit` reaches
    // the daemon over TCP (K2_PORT in its spawn env), as on a real install.
    #[cfg(windows)]
    let _tcp = k2_daemon::test_harness::start("owner-token-custom-preset-win").await;
    let ws = seed_custom_ws(&env.home, "board-keeper");

    // (1) Before any launch (the field case right after the upgrade): the
    // address resolves and the id is pinned with the custom harness.
    let before = get_thread("board-keeper");
    let pin = before["conversation_id"].as_str().expect("conversation id").to_string();
    assert!(uuid::Uuid::parse_str(&pin).is_ok(), "K2-minted v4 id, got {pin:?}");
    assert_eq!(pinned_row(&ws.id), (Some(pin.clone()), "board-keeper".to_string()));

    // (2) Launch the pinned chat: the program spawns bare (no id on its
    // argv) and the Thread keeps the same conversation.
    let path = ws.path.to_string_lossy().into_owned();
    let out = tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, false, false))
        .expect("ensure pinned chat");
    assert!(out.command.ends_with("board-keeper"), "{}", out.command);
    assert!(out.args.is_empty(), "no session flags for a custom program: {:?}", out.args);
    assert_eq!(out.claude_session_id, pin, "launch keeps the pinned Thread id");
    assert_eq!(out.provider, "board-keeper");

    // (3) GL45: the program's own emits are accepted on its passport,
    // as the PTY child, even from the grandchild shell.
    let e1 = wait_file_contains(&env.home.join("emit1.out"), "rc=", 20);
    assert!(e1.contains("hooks emit: SessionStart accepted") && e1.contains("rc=0"), "{e1}");
    let e2 = wait_file_contains(&env.home.join("emit2.out"), "rc=", 20);
    assert!(e2.contains("hooks emit: UserPromptSubmit accepted") && e2.contains("rc=0"), "{e2}");
    let status = k2_daemon::hook_ingest::status_json();
    let pane = &status["sessions"][&out.session_id];
    // Unix proves the sender is the PTY child by process ancestry; Windows
    // claims by conversation (agent_hooks::owner, OwnerCheckMode).
    let via = if cfg!(windows) { "conversation" } else { "pty_child" };
    assert_eq!(pane["owner"]["via"], via, "{status}");
    assert_eq!(pane["source"], "custom", "{status}");
    assert_eq!(pane["lastEvent"], "UserPromptSubmit", "{status}");
    assert_eq!(pane["counters"]["accepted"], 2, "{status}");
    assert_eq!(pane["counters"]["foreign"], 0, "{status}");

    // The same passport from a process OUTSIDE the PTY (this test) is not
    // counted, and the CLI says so (exit 1). Unix only: it needs process
    // ancestry. Windows claims by conversation, so there the session
    // passport itself is the boundary (a known limit; ancestry through
    // Git Bash's /proc/<pid>/winpid is the follow-up).
    #[cfg(not(windows))]
    {
    let token = k2_daemon::session_token::mint_session_token(
        &k2_core::session::SessionId::parse(&out.session_id).expect("session id"),
        &out.session_id,
        k2_daemon::session_token::HookPrincipal {
            workspace_uuid: ws.id.clone(),
            agent_address: "board-keeper".to_string(),
        },
        k2_daemon::session_token::CredMode::ApiKey,
        k2_daemon::session_token::Provider::Anthropic,
    );
    let sock = k2_daemon::cell_uds::cell_socket_path(
        &k2_core::session::SessionId::parse(&out.session_id).expect("session id"),
    );
    let outside = std::process::Command::new(k2_cli())
        .args(["hooks", "emit", "Stop"])
        .env("HOME", &env.home)
        .env("K2_HOOK_TOKEN", &token)
        .env("K2_HOOK_SOCK", &sock)
        .env("K2_PANE_ID", &out.session_id)
        .env("K2_PROJECT_PATH", &ws.path)
        .env_remove("K2_PORT")
        .output()
        .expect("run k2 hooks emit");
    let err = String::from_utf8_lossy(&outside.stderr);
    assert_eq!(outside.status.code(), Some(1), "stdout={} stderr={err}", String::from_utf8_lossy(&outside.stdout));
    assert!(err.contains("not counted: foreign"), "{err}");
    let status = k2_daemon::hook_ingest::status_json();
    assert_eq!(status["sessions"][&out.session_id]["counters"]["foreign"], 1, "{status}");
    assert_eq!(status["sessions"][&out.session_id]["lastEvent"], "UserPromptSubmit", "{status}");
    }

    // (4) A Thread post reaches the program's stdin as the envelope, and
    // reads back on the same conversation.
    let marker = format!("save-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let mut p = HashMap::new();
    p.insert("addr".to_string(), "board-keeper".to_string());
    p.insert("text".to_string(), marker.clone());
    p.insert("via".to_string(), "compose".to_string());
    let resp = k2_daemon::overlay_routes::dispatch_post("/cli/thread/post", &p, b"");
    assert!(resp.status.starts_with("200"), "thread post: {} {}", resp.status, resp.body);
    let log = wait_file_contains(&env.home.join("keeper.log"), &marker, 30);
    assert!(
        log.contains(&format!("[thread:board-keeper] {marker}")),
        "the program got the Thread envelope: {log:?}"
    );
    assert!(log.contains("[from "), "{log:?}");
    let after = get_thread("board-keeper");
    assert_eq!(after["conversation_id"], pin.as_str());
    let items = serde_json::to_string(&after["items"]).expect("items");
    assert!(items.contains(&marker), "{items}");

    // (5) A respawn (restart / k2 agent restart) keeps the conversation.
    let again = tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, true, false))
        .expect("force respawn");
    assert_ne!(again.session_id, out.session_id, "a new PTY");
    assert_eq!(again.claude_session_id, pin, "same Thread across restarts");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_to_custom_switch_does_not_reuse_the_stale_claude_id() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "keeper-switch");
    // The field shape: the Claude conversation (its JSONL still on disk)
    // is the saved id, while the harness already names the custom preset.
    let claude_sid = uuid::Uuid::new_v4().to_string();
    let hash = k2_core::chat_history::claude_project_hash(
        k2_core::chat_history::resolve_root_project_path(&ws.path.to_string_lossy()),
    );
    let dir = env.home.join(".claude").join("projects").join(&hash);
    std::fs::create_dir_all(&dir).expect("claude projects dir");
    std::fs::write(dir.join(format!("{claude_sid}.jsonl")), b"{\"cwd\":\"/x\"}\n").expect("jsonl");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
             VALUES (?1, ?2, ?3, 'board-keeper', 'user', 'running', unixepoch())",
            params![uuid::Uuid::new_v4().to_string(), ws.id, claude_sid],
        )
        .expect("stale row");
    }

    let thread = get_thread("keeper-switch");
    let conv = thread["conversation_id"].as_str().expect("conversation id");
    assert_ne!(conv, claude_sid, "Thread must not show the old Claude conversation");
    assert_eq!(pinned_row(&ws.id), (Some(conv.to_string()), "board-keeper".to_string()));
    // The launch uses that same new id.
    let path = ws.path.to_string_lossy().into_owned();
    let out = tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, false, false))
        .expect("ensure pinned chat");
    assert_eq!(out.claude_session_id, conv);
}

/// The events that say a program waits for a person, was refused or failed
/// go through the real CLI and are counted for its session.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_custom_program_reports_waiting_and_failing_with_the_real_cli() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "keeper-waits");
    let out = env.home.join("waits.out");
    let events = "SessionStart UserPromptSubmit PermissionRequest PermissionDenied PostToolUseFailure Notification StopFailure";
    k2_core::test_env::write_executable(
        &env.home.join("shim").join("board-keeper"),
        &format!(
            "#!/bin/sh\nfor e in {events}; do '{cli_path}' hooks emit $e >> '{out}' 2>&1; done\necho finished >> '{out}'\nexec cat\n",
            cli_path = k2_cli().display(),
            out = out.display(),
        ),
    );
    let path = ws.path.to_string_lossy().into_owned();
    let started = tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, false, false)).expect("start");
    let said = wait_file_contains(&out, "finished", 60);
    for e in events.split(' ') {
        assert!(said.contains(&format!("hooks emit: {e} accepted")), "{e}: {said}");
    }
    let status = k2_daemon::hook_ingest::status_json();
    let pane = &status["sessions"][&started.session_id];
    assert_eq!((pane["lastEvent"].as_str(), pane["counters"]["accepted"].as_i64()), (Some("StopFailure"), Some(7)), "{status}");
}

fn live_session_in(dir: &Path) -> bool {
    k2_daemon::v2_session_map::snapshot()
        .iter()
        .any(|(_, s)| s.cwd.as_ref().is_some_and(|p| p.starts_with(dir)))
}

/// Send-delay fix 2 (0.46.8), headless (no client, no socket open): a
/// person's Thread posts to a SLEEPING agent answer before the wake and
/// the inject; the daemon wakes the agent in the background and both
/// lines reach it, in the order sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn posts_to_a_sleeping_agent_answer_first_and_wake_it_in_the_background() {
    let env = setup();
    #[cfg(windows)]
    let _tcp = k2_daemon::test_harness::start("owner-token-custom-preset-lane-win").await;
    let ws = seed_custom_ws(&env.home, "lazy-keeper");
    let pin = get_thread("lazy-keeper")["conversation_id"].as_str().expect("conversation id").to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET agent_enabled = 1 WHERE id = ?1", [&ws.id]).expect("agent on");
    }
    assert!(!live_session_in(&ws.path), "the agent starts asleep");

    let tag = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let (one, two) = (format!("first-{tag}"), format!("second-{tag}"));
    let t0 = Instant::now();
    for text in [&one, &two] {
        let mut p = HashMap::new();
        p.insert("addr".to_string(), "lazy-keeper".to_string());
        p.insert("text".to_string(), text.clone());
        p.insert("via".to_string(), "compose".to_string());
        let resp = tokio::task::block_in_place(|| k2_daemon::overlay_routes::dispatch_post("/cli/thread/post", &p, b""));
        assert!(resp.status.starts_with("200"), "thread post: {} {}", resp.status, resp.body);
    }
    let took = t0.elapsed();
    // Waking a custom agent alone takes over a second (spawn, the settle
    // floor, the quiet-screen wait, then the inject's own pauses).
    assert!(took < Duration::from_millis(1000), "two posts answered in {took:?}: they waited for the wake + inject");

    let log = wait_file_contains(&env.home.join("keeper.log"), &two, 60);
    let at_one = log
        .find(&format!("[thread:lazy-keeper] {one}"))
        .unwrap_or_else(|| panic!("first line missing: {log:?}"));
    let at_two = log
        .find(&format!("[thread:lazy-keeper] {two}"))
        .unwrap_or_else(|| panic!("second line missing: {log:?}"));
    assert!(at_one < at_two, "in the order sent: {log:?}");
    assert!(live_session_in(&ws.path), "the background delivery woke the agent");
    assert_eq!(get_thread("lazy-keeper")["conversation_id"], pin.as_str(), "the wake kept the Thread");
}

/// A program that only logs what it reads, under its own name in the shim
/// folder.
#[cfg(unix)]
fn write_recorder(home: &Path, name: &str) {
    k2_core::test_env::write_executable(
        &home.join("shim").join(name),
        &format!(
            "#!/bin/sh\nwhile IFS= read -r line; do printf '<%s>\\n' \"$line\" >> '{}/{name}.log'; done\n",
            home.display()
        ),
    );
}

#[cfg(unix)]
fn insert_preset(command: &str, sort_order: i64, inject_flow: Option<&str>) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in, inject_flow) \
         VALUES (?1, ?1, ?2, '', 1, ?3, 0, ?4)",
        params![id, command, sort_order, inject_flow],
    )
    .expect("seed preset");
    id
}

/// The first message to a saved preset's program that prints nothing goes at
/// once: K5 waits for a prompt only where a model's test has shown one.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_message_to_a_silent_preset_waits_for_no_prompt() {
    let env = setup();
    write_recorder(&env.home, "silent-keeper");
    let ws = seed_custom_ws(&env.home, "silent-ws");
    let preset = insert_preset("silent-keeper", 977, None);
    k2_core::db::shared().lock().execute("UPDATE projects SET default_agent = ?1 WHERE id = ?2", params![preset, ws.id]).expect("choose it");
    let path = ws.path.to_string_lossy().into_owned();
    tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, false, false)).expect("start the agent");

    let marker = format!("silent-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let at = Instant::now();
    let mut p = HashMap::new();
    p.insert("addr".to_string(), "silent-ws".to_string());
    p.insert("text".to_string(), marker.clone());
    p.insert("via".to_string(), "compose".to_string());
    let resp = k2_daemon::overlay_routes::dispatch_post("/cli/thread/post", &p, b"");
    assert!(resp.status.starts_with("200"), "thread post: {} {}", resp.status, resp.body);
    wait_file_contains(&env.home.join("silent-keeper.log"), &marker, 60);
    // The wait for a prompt is 30 seconds.
    let took = at.elapsed();
    assert!(took < Duration::from_secs(20), "the program had it after {took:?}: it waited for a prompt");
}

/// Two presets run one program. A message to the agent that was started
/// from the second is sent with the second's keys, not the first's.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_is_sent_with_the_keys_of_the_preset_that_started_the_agent() {
    let env = setup();
    write_recorder(&env.home, "twin-keeper");
    let ws = seed_custom_ws(&env.home, "twin-ws");
    // The other preset's keys: a space before the text.
    insert_preset("twin-keeper --first", 980, Some(r#"[{"key":"space","waitMs":0},{"key":"paste","waitMs":50},{"key":"return","waitMs":50}]"#));
    let mine = insert_preset("twin-keeper --second", 981, Some(r#"[{"key":"paste","waitMs":50},{"key":"return","waitMs":50}]"#));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET default_agent = ?1 WHERE id = ?2", params![mine, ws.id]).expect("choose the second");
    }
    let path = ws.path.to_string_lossy().into_owned();
    let out = tokio::task::block_in_place(|| k2_daemon::pinned_chat::ensure_pinned_chat(&path, false, false)).expect("start the agent");
    assert_eq!(out.args, vec!["--second".to_string()]);

    let marker = format!("keys-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let mut p = HashMap::new();
    p.insert("addr".to_string(), "twin-ws".to_string());
    p.insert("text".to_string(), marker.clone());
    p.insert("via".to_string(), "compose".to_string());
    let resp = k2_daemon::overlay_routes::dispatch_post("/cli/thread/post", &p, b"");
    assert!(resp.status.starts_with("200"), "thread post: {} {}", resp.status, resp.body);
    let log = wait_file_contains(&env.home.join("twin-keeper.log"), &marker, 30);
    assert!(log.contains("<[from "), "its own keys put nothing before the text: {log:?}");
    assert!(!log.contains("< "), "the other preset's space never came: {log:?}");
}

// ── A tab opened from a preset ────────────────────────────────────────

/// A program that writes the named variables of its environment, one line a
/// start (an argument's line breaks become spaces: a brief has them), and
/// stays up.
#[cfg(unix)]
fn write_env_reporter(home: &Path, name: &str) -> PathBuf {
    let out = home.join(format!("{name}.env"));
    k2_core::test_env::write_executable(
        &home.join("shim").join(name),
        &format!(
            "#!/bin/sh\nprintf 'start base=%s caller=%s args=%s\\n' \"$MY_API_BASE\" \"$CALLER_ONLY\" \"$(printf '%s' \"$*\" | tr '\\n' ' ')\" >> '{}'\nwhile IFS= read -r line; do :; done\n",
            out.display()
        ),
    );
    out
}

#[cfg(unix)]
fn set_preset_env(id: &str, env: serde_json::Value) {
    k2_core::db_ops::presets_update_full(id, None, None, None, None, None, None, Some(Some(&env.to_string())), None, None).expect("preset env");
}

/// `POST /cli/sessions/v2/spawn` as a person's client: the owner, or the
/// Member login `member`.
#[cfg(unix)]
fn open_tab(body: serde_json::Value, member: Option<&str>) -> k2_daemon::awareness_ws::HandlerResult {
    tokio::task::block_in_place(|| {
        k2_daemon::v2_spawn::handle_v2_spawn_login(body.to_string().as_bytes(), member.is_none(), member.map(str::to_string))
    })
}

/// The Access Audit's line for the start of `sid`.
#[cfg(unix)]
fn started_line(sid: &k2_core::session::SessionId) -> serde_json::Value {
    let sid = sid.to_string();
    let lines = k2_core::agent_starts::read_all();
    lines.iter().rev().find(|l| l["detail"]["session"] == sid.as_str()).cloned().unwrap_or_else(|| panic!("no start line for {sid}: {lines:?}"))
}

#[cfg(unix)]
fn wait_starts(path: &Path, n: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let lines: Vec<String> = std::fs::read_to_string(path).unwrap_or_default().lines().map(str::to_string).collect();
        if lines.len() >= n {
            return lines;
        }
        assert!(Instant::now() < deadline, "{n} start(s) never came to {}: {lines:?}", path.display());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_opened_from_a_preset_gets_that_presets_environment() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "env-ws");
    let cwd = ws.path.to_string_lossy().into_owned();
    let out = write_env_reporter(&env.home, "env-agent");
    let with_env = insert_preset("env-agent --mine", 970, None);
    set_preset_env(&with_env, serde_json::json!({ "MY_API_BASE": "http://localhost:11434/v1" }));
    let tab = |preset: Option<&str>, command: &str, args: serde_json::Value, extra: serde_json::Value| {
        let mut b = serde_json::json!({ "agent_name": format!("tab-{}", uuid::Uuid::new_v4()), "cwd": cwd, "command": command, "args": args });
        if let Some(p) = preset {
            b["preset_id"] = p.into();
        }
        for (k, v) in extra.as_object().expect("object") {
            b[k.as_str()] = v.clone();
        }
        b
    };

    let r = open_tab(tab(Some(&with_env), "env-agent", serde_json::json!(["--mine"]), serde_json::json!({})), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 1)[0], "start base=http://localhost:11434/v1 caller= args=--mine");
    // The session is known as that preset's.
    let sid = serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["sessionId"].as_str().expect("id").to_string();
    let sid = k2_core::session::SessionId::parse(&sid).expect("session id");
    assert_eq!(k2_daemon::session_preset::of(&sid).as_deref(), Some(with_env.as_str()));
    // The Access Audit has its start, from its preset, with the names it set.
    let line = started_line(&sid);
    assert_eq!(line["detail"]["same"]["source"], "preset", "{line}");
    assert_eq!(line["detail"]["same"]["envNames"], serde_json::json!(["MY_API_BASE"]), "{line}");

    // A value the request sets itself wins; the preset fills the rest.
    let r = open_tab(
        tab(Some(&with_env), "env-agent", serde_json::json!(["--mine", "more"]), serde_json::json!({ "env": { "CALLER_ONLY": "yes", "MY_API_BASE": "http://mine" } })),
        None,
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 2)[1], "start base=http://mine caller=yes args=--mine more");

    // An old copy of the preset in the client: it starts as it is now.
    let r = open_tab(tab(Some(&with_env), "env-agent", serde_json::json!(["--as-it-was"]), serde_json::json!({})), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 3)[2], "start base=http://localhost:11434/v1 caller= args=--mine");

    // No preset named: the command as it is sent, as before.
    let r = open_tab(tab(None, "env-agent", serde_json::json!(["--mine"]), serde_json::json!({})), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 4)[3], "start base= caller= args=--mine");

    // A preset that was removed: nothing starts, and the answer says why.
    k2_core::db_ops::presets_delete(&with_env).expect("remove");
    let r = open_tab(tab(Some(&with_env), "env-agent", serde_json::json!(["--mine"]), serde_json::json!({})), None);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"], "preset_gone", "{v}");
    assert!(v["message"].as_str().is_some_and(|m| m.contains("removed")), "{v}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(wait_starts(&out, 4).len(), 4, "nothing started");
}

/// The same for a preset that runs a CLI K2 knows with other settings, when
/// a Member opens it: the request's own env never reaches the program, the
/// preset's does. A refresh of the tab keeps it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_members_tab_gets_the_presets_environment_and_a_refresh_keeps_it() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "env-member-ws");
    let out = write_env_reporter(&env.home, "claude");
    let preset = insert_preset("claude --dangerously-skip-permissions", 971, None);
    set_preset_env(&preset, serde_json::json!({ "MY_API_BASE": "http://localhost:11434" }));
    let key = format!("tab-{}", uuid::Uuid::new_v4());
    let cwd = ws.path.to_string_lossy().into_owned();
    let r = open_tab(
        serde_json::json!({
            "agent_name": key, "cwd": cwd, "command": "claude", "args": ["--dangerously-skip-permissions"],
            "preset_id": preset, "env": { "CALLER_ONLY": "no", "MY_API_BASE": "http://elsewhere" },
        }),
        Some("alice"),
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let first = wait_starts(&out, 1)[0].clone();
    assert!(first.starts_with("start base=http://localhost:11434 caller= "), "{first}");

    let r = tokio::task::block_in_place(|| {
        k2_daemon::v2_spawn::handle_v2_refresh(serde_json::json!({ "agent_name": key, "cwd": cwd }).to_string().as_bytes())
    });
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let second = wait_starts(&out, 2)[1].clone();
    assert!(second.starts_with("start base=http://localhost:11434 caller= "), "the refreshed tab: {second}");
    assert!(second.contains("--resume"), "{second}");
}

/// A Member starts a custom model an Owner or Admin saved, exactly as it
/// was saved, with its environment and never the request's. Anything else
/// it names is a new shell to K2, which needs an Admin.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_starts_a_saved_custom_model_only_as_it_was_saved() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "member-model-ws");
    let cwd = ws.path.to_string_lossy().into_owned();
    let out = write_env_reporter(&env.home, "member-agent");
    let preset = insert_preset("member-agent --mine", 973, None);
    set_preset_env(&preset, serde_json::json!({ "MY_API_BASE": "http://localhost:11434" }));
    let tab = |preset: Option<&str>, command: &str, args: serde_json::Value| {
        let mut b = serde_json::json!({
            "agent_name": format!("tab-{}", uuid::Uuid::new_v4()), "cwd": cwd, "command": command, "args": args,
            "env": { "CALLER_ONLY": "no" },
        });
        if let Some(p) = preset {
            b["preset_id"] = p.into();
        }
        b
    };

    let r = open_tab(tab(Some(&preset), "member-agent", serde_json::json!(["--mine"])), Some("alice"));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 1)[0], "start base=http://localhost:11434 caller= args=--mine");

    let refused = |r: k2_daemon::awareness_ws::HandlerResult, what: &str| {
        assert_eq!(r.status, "403 Forbidden", "{what}: {}", r.body);
    };
    // Its arguments with more after them, or its program with no preset named.
    refused(open_tab(tab(Some(&preset), "member-agent", serde_json::json!(["--mine", "--other"])), Some("alice")), "more arguments");
    refused(open_tab(tab(None, "member-agent", serde_json::json!(["--mine"])), Some("alice")), "no preset");
    // A preset that is off.
    k2_core::db_ops::presets_update_full(&preset, None, None, None, Some(0), None, None, None, None, None).expect("turn off");
    refused(open_tab(tab(Some(&preset), "member-agent", serde_json::json!(["--mine"])), Some("alice")), "turned off");
    // A program in a folder the login could pick.
    let relative = insert_preset("./member-agent", 974, None);
    refused(open_tab(tab(Some(&relative), "./member-agent", serde_json::json!([])), Some("alice")), "a relative path");
    // A preset that is only the login shell: a shell, which needs an Admin.
    let shell = k2_core::terminal::detect_shell();
    let bare = std::path::Path::new(&shell).file_name().and_then(|n| n.to_str()).expect("the login shell's name").to_string();
    let only_a_shell = insert_preset(&bare, 975, None);
    refused(open_tab(tab(Some(&only_a_shell), &bare, serde_json::json!([])), Some("alice")), "a preset that is only the login shell, whatever the client sends");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(wait_starts(&out, 1).len(), 1, "nothing else started");
}

/// A Member opens the main chat of a workspace whose agent is a custom
/// model: the server starts that preset as the workspace's own, with its
/// environment.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_opens_the_main_chat_of_a_custom_model() {
    let env = setup();
    let out = write_env_reporter(&env.home, "main-agent");
    let path = env.home.join("member-main-ws");
    std::fs::create_dir_all(&path).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let preset = insert_preset("main-agent --own", 976, None);
    set_preset_env(&preset, serde_json::json!({ "MY_API_BASE": "http://localhost:11434" }));
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle, default_agent) VALUES (?1, 'member-main-ws', ?2, 'member-main-ws', ?3)", params![id, path.to_string_lossy(), preset])
            .expect("seed project");
        conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", params![uuid::Uuid::new_v4().to_string(), id]).expect("workspaces row");
    }
    let r = open_tab(serde_json::json!({ "agent_name": id, "cwd": path.to_string_lossy(), "command": null }), Some("alice"));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let first = wait_starts(&out, 1)[0].clone();
    assert!(first.starts_with("start base=http://localhost:11434 caller= args=--own"), "{first}");
    end_tab(&id);
}

#[cfg(unix)]
fn end_tab(key: &str) {
    if let Some(s) = k2_daemon::v2_session_map::unregister(key) {
        s.kill();
    }
}

/// A reopened tab has no command. Where the program of a custom preset is
/// gone, the answer says so and no shell takes its place; a plain command's
/// tab still opens a shell.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_custom_models_tab_that_ended_says_so_instead_of_opening_a_shell() {
    let env = setup();
    let ws = seed_custom_ws(&env.home, "ended-ws");
    let cwd = ws.path.to_string_lossy().into_owned();
    let out = write_env_reporter(&env.home, "ended-agent");
    let preset = insert_preset("ended-agent --mine", 972, None);
    k2_core::db_ops::presets_update_full(&preset, Some("My Model"), None, None, None, None, None, Some(Some(r#"{"MY_API_BASE":"http://mine"}"#)), None, None)
        .expect("name it");
    let key = format!("tab-{}", uuid::Uuid::new_v4());
    let r = open_tab(
        serde_json::json!({ "agent_name": key, "cwd": cwd, "command": "ended-agent", "args": ["--mine"], "preset_id": preset }),
        None,
    );
    assert_eq!(r.status, "200 OK", "{}", r.body);
    wait_starts(&out, 1);

    // Still running: a reopened tab attaches to it.
    let reopen = || open_tab(serde_json::json!({ "agent_name": key, "cwd": cwd, "command": null }), None);
    let r = reopen();
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["reused"], true, "{}", r.body);

    // Gone: said, not replaced.
    end_tab(&key);
    let r = reopen();
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"], "model_tab_ended", "{v}");
    assert!(v["message"].as_str().is_some_and(|m| m.starts_with("My Model isn't running any more")), "{v}");
    assert!(k2_daemon::v2_session_map::lookup_by_agent_name(&key).is_none(), "nothing was started under the tab");

    // What it offers starts the model again in the same tab, env and all.
    let mut again = v["start"].clone();
    again["agent_name"] = key.clone().into();
    again["cwd"] = cwd.clone().into();
    let r = open_tab(again, None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 2)[1], "start base=http://mine caller= args=--mine");
    end_tab(&key);

    // Another preset with the same command line: the tab knows which one it ran.
    insert_preset("ended-agent --mine", 973, None);
    let r = reopen();
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["start"]["preset_id"], preset.as_str(), "{v}");
    // A window that only knows the program gets that preset again too.
    let r = open_tab(serde_json::json!({ "agent_name": key, "cwd": cwd, "command": "ended-agent", "args": ["--mine"] }), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(wait_starts(&out, 3)[2], "start base=http://mine caller= args=--mine");
    end_tab(&key);

    // A row from before it knew: both are named by their command line, and
    // none is guessed.
    k2_core::db::shared().lock().execute("UPDATE workspace_tab_sessions SET preset_id = NULL WHERE agent_name = ?1", [&key]).expect("an older row");
    let r = reopen();
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert!(v.get("start").is_none(), "{v}");
    assert!(v["message"].as_str().is_some_and(|m| m.contains("+ menu")), "{v}");

    // A command that is nobody's preset keeps opening a shell.
    let plain = format!("tab-{}", uuid::Uuid::new_v4());
    let r = open_tab(serde_json::json!({ "agent_name": plain, "cwd": cwd, "command": "ended-agent", "args": ["--one-off"] }), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    wait_starts(&out, 4);
    end_tab(&plain);
    let r = open_tab(serde_json::json!({ "agent_name": plain, "cwd": cwd, "command": null }), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    end_tab(&plain);
}
