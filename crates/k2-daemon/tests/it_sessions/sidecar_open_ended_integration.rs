//! Open-ended sidecars, headless: the
//! real dispatcher on a loopback port, a temp `$HOME`, no client.
//!
//! The harness is a person's own: a shell script (`my-agent`) standing in
//! for a CLI that runs a local model. It records its argv and environment,
//! asks a loopback OpenAI-compatible stub for its models (the local model
//! server), and logs every line typed into it. Stand-ins live in a
//! `node_modules` folder under `K2_TEST_AGENT_SHIM_DIR`, where a test's
//! programs count as installed.
//!
//! Covers: a custom profile end to end (harnesses, new with --model and a
//! brief, set-label, msg, interrupt by the profile's stop key, stop, list
//! after a restart, resume by `we-choose@1`, the msg wake, archive); a
//! profile with no conversation part starting fresh and saying so; a
//! sidecar stopped before its id counted; approval stripping for an
//! agent without skip power and the fail-closed backstop; a shipped profile
//! run as it is; the refusals (terminal only, missing secret, changed
//! script, no model flag, the cap).

#![cfg(unix)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_core::session::SessionId;
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};
use k2_daemon::test_harness;
use rusqlite::params;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

const OWNER: &str = "owner-token-open-ended-sidecars";

// ── environment ───────────────────────────────────────────────────────

struct Env {
    home: PathBuf,
    shim: PathBuf,
    log: PathBuf,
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

/// The person's own harness: records what it got, asks the local model
/// server for its models, logs what it reads.
fn my_agent(log: &Path, name: &str) -> String {
    format!(
        "#!/bin/sh\n\
         f=\"{log}/{name}-$(/bin/date +%s%N)-$$\"\n\
         printf 'OPENAI_BASE_URL=%s\\nMY_MODE=%s\\nK2_CELL=%s\\n' \"$OPENAI_BASE_URL\" \"$MY_MODE\" \"$K2_CELL\" > \"$f.env\"\n\
         if [ -n \"$OPENAI_BASE_URL\" ]; then /usr/bin/curl -s \"$OPENAI_BASE_URL/models\" > \"$f.models\"; fi\n\
         printf '%s\\0' \"$@\" > \"$f.tmp\"\n\
         /bin/mv \"$f.tmp\" \"$f.argv\"\n\
         printf 'ready> '\n\
         while IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$f.in\"; done\n",
        log = log.display()
    )
}

fn setup(confirm_secs: &str) -> Env {
    let guard = k2_core::test_env::serial(&TEST_LOCK);
    let home = k2_core::test_env::short_tmp(format!("k2oe-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    let shim = home.join("node_modules");
    let log = home.join("log");
    std::fs::create_dir_all(&shim).expect("shim dir");
    std::fs::create_dir_all(&log).expect("log dir");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).expect("chmod 700 the test HOME");
    }
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).expect("k2 home");
    for name in ["my-agent", "qwen"] {
        k2_core::test_env::write_executable(&shim.join(name), &my_agent(&log, name));
    }
    // The calling agent's own CLI.
    k2_core::test_env::write_executable(&shim.join("claude"), "#!/bin/sh\nexec /bin/cat\n");
    let saved = ["HOME", "K2_TEST_AGENT_SHIM_DIR", "K2_SIDECAR_CONFIRM_SECS", "K2_SIDECAR_CAP"].map(|n| (n, std::env::var_os(n))).into();
    std::env::set_var("HOME", &home);
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &shim);
    std::env::set_var("K2_SIDECAR_CONFIRM_SECS", confirm_secs);
    std::env::remove_var("K2_SIDECAR_CAP");
    k2_core::db::init_for_tests();
    Env { home, shim, log, saved, _guard: guard }
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// A loopback OpenAI-compatible model server with one model, `local-7b`.
fn local_model_server() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the stub");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"object":"list","data":[{"id":"local-7b","object":"model"}]}"#;
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    port
}

// ── HTTP ──────────────────────────────────────────────────────────────

struct Resp {
    status: u16,
    body: String,
}

fn req(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream.set_read_timeout(Some(Duration::from_secs(90))).expect("read timeout");
    let raw = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None if method == "POST" => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
    };
    stream.write_all(raw.as_bytes()).expect("write request");
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("{method} {path_and_query}: read: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse::<u16>().ok()).unwrap_or_else(|| panic!("no status in {text:?}"));
    Resp { status, body: text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default() }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn post(port: u16, path: &str, token: &str, body: &Value) -> Resp {
    req(port, "POST", &format!("{path}?token={}", enc(token)), Some(&body.to_string()))
}

fn json_of(r: &Resp) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {:?}", r.body))
}

fn ok(r: Resp) -> Value {
    assert_eq!(r.status, 200, "{}", r.body);
    json_of(&r)
}

fn code(r: &Resp) -> String {
    json_of(r)["error"]["code"].as_str().unwrap_or_else(|| panic!("refusal must carry error.code: {}", r.body)).to_string()
}

// ── workspace, profiles, runs ─────────────────────────────────────────

struct Ws {
    id: String,
    path: PathBuf,
    handle: String,
}

fn seed_ws(env: &Env) -> Ws {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("oe{}", &id[..8]);
    let path = env.home.join(&handle);
    std::fs::create_dir_all(&path).expect("workspace dir");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", params![id, handle, path.to_string_lossy()]).expect("project");
    conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", params![uuid::Uuid::new_v4().to_string(), id]).expect("workspaces row");
    Ws { id, path, handle }
}

/// An approved profile of `my-agent` (an added model), under `id`, with
/// `more` merged over it.
fn add_model(env: &Env, id: &str, more: Value) {
    use k2_core::models::store;
    let mut file = json!({
        "format": 1, "id": id, "name": format!("Mine {id}"),
        "program": { "find": [env.shim.join("my-agent")] },
        "launch": { "args": ["--plain"], "skipApprovals": ["--yolo"], "skipApprovalsEnv": { "MY_MODE": "auto" } },
        "ready": { "use": "settle@1", "ms": 300 },
        "message": { "use": "keys@1", "steps": [["paste", 100], ["return", 150]] },
        "stop": { "use": "keys@1", "steps": [["ctrl-c", 0]] },
    });
    for (k, v) in more.as_object().expect("object") {
        if v.is_null() {
            file.as_object_mut().expect("object").remove(k);
        } else {
            file[k.as_str()] = v.clone();
        }
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let author = store::Author { by: "owner", origin: "person", workspace_id: None };
    let (rev, _) = store::save_draft(&conn, &file.to_string(), author).unwrap_or_else(|e| panic!("draft {id}: {e}"));
    store::put(&conn, id, rev, "owner").unwrap_or_else(|e| panic!("add {id}: {e}"));
}

#[derive(Debug, Clone)]
struct Run {
    file: PathBuf,
    argv: Vec<String>,
    env: HashMap<String, String>,
}

impl Run {
    fn models(&self) -> String {
        std::fs::read_to_string(self.file.with_extension("models")).unwrap_or_default()
    }
    fn typed(&self) -> String {
        std::fs::read_to_string(self.file.with_extension("in")).unwrap_or_default()
    }
    fn has_pair(&self, flag: &str, value: &str) -> bool {
        self.argv.windows(2).any(|w| w[0] == flag && w[1] == value)
    }
    fn count(&self, word: &str) -> usize {
        self.argv.iter().filter(|a| *a == word).count()
    }
}

fn runs(env: &Env, name: &str) -> Vec<Run> {
    let mut out: Vec<Run> = std::fs::read_dir(&env.log)
        .expect("log dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("argv") && p.file_name().and_then(|s| s.to_str()).is_some_and(|f| f.starts_with(&format!("{name}-"))))
        .map(|file| {
            let raw = std::fs::read(&file).expect("argv file");
            let argv = raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
            let env = std::fs::read_to_string(file.with_extension("env"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            Run { file, argv, env }
        })
        .collect();
    out.sort_by_key(|r| std::fs::metadata(&r.file).and_then(|m| m.modified()).expect("mtime"));
    out
}

fn wait_run(env: &Env, name: &str, before: usize) -> Run {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let all = runs(env, name);
        if all.len() > before {
            return all.last().cloned().expect("a run");
        }
        assert!(Instant::now() < deadline, "no new {name} run within 30 s (had {before})");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "{what} within 60 s");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn new_sidecar(port: u16, token: &str, ws: &Ws, name: &str, harness: &str, extra: Value) -> Resp {
    let mut body = json!({ "workspace": ws.handle, "name": name, "harness": harness });
    for (k, v) in extra.as_object().expect("object") {
        body[k.as_str()] = v.clone();
    }
    post(port, "/cli/sidecar/new", token, &body)
}

fn stop(port: u16, ws: &Ws, name: &str) -> Value {
    let v = ok(post(port, "/cli/sidecar/stop", OWNER, &json!({ "workspace": ws.handle, "name": name, "force": true })));
    assert_eq!(v["state"], "asleep", "{v}");
    v
}

fn list(port: u16, ws: &Ws) -> Vec<Value> {
    let v = ok(req(port, "GET", &format!("/cli/sidecar/list?token={OWNER}&workspace={}", enc(&ws.handle)), None));
    v["sidecars"].as_array().expect("sidecars").clone()
}

fn msg(port: u16, address: &str, text: &str) -> Value {
    ok(req(port, "POST", &format!("/cli/workspace/msg?token={OWNER}&workspace={}&text={}&from=k2", enc(address), enc(text)), None))
}

fn tab_adopt_since(ws: &Ws, pg: &str) -> Option<i64> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT adopt_since FROM workspace_tab_sessions WHERE project_id = ?1 AND pane_group_id = ?2", params![ws.id, pg], |r| r.get(0))
        .expect("tab row")
}

fn owner_switch(ws: &Ws, toggle: &str) -> Value {
    if k2_daemon::vault::get().is_err() {
        k2_daemon::vault::boot(&k2_core::paths::k2_home());
    }
    let confirm = k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(&format!("{}:{toggle}", ws.id)), "owner", "local-auth");
    json!({ "workspace": ws.handle, "toggle": toggle, "value": true, "confirmToken": confirm })
}

/// A live Primary running `claude` with `args`, and its passport.
fn agent_passport(ws: &Ws, args: &[&str]) -> String {
    let out = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: ws.id.clone(),
        project_id: Some(ws.id.clone()),
        cwd: ws.path.to_string_lossy().into_owned(),
        command: Some("claude".to_string()),
        args: Some(args.iter().map(|s| s.to_string()).collect()),
        cols: 80,
        rows: 24,
        canonical_key: Some(ws.id.clone()),
        env: HashMap::new(),
        env_owner_set: false,
        launch_prompt: None,
        preset_id: None,
        label: None,
    })
    .expect("spawn the Primary");
    mint(&out.session_id, &ws.id)
}

fn mint(session_id: &SessionId, workspace: &str) -> String {
    k2_daemon::session_token::mint_session_token(
        session_id,
        &session_id.to_string(),
        HookPrincipal { workspace_uuid: workspace.to_string(), agent_address: workspace.to_string() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

// ── tests ─────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_custom_profile_sidecar_end_to_end() {
    let env = setup("1");
    let d = futures_block(test_harness::start(OWNER));
    let ws = seed_ws(&env);
    let server = local_model_server();
    let base = format!("http://127.0.0.1:{server}/v1");
    add_model(
        &env,
        "my-local",
        json!({
            "launch": {
                "args": ["--plain"],
                "env": { "OPENAI_BASE_URL": base, "OPENAI_API_KEY": "local" },
                "skipApprovals": ["--yolo"],
                "skipApprovalsEnv": { "MY_MODE": "auto" }
            },
            "conversation": { "id": { "use": "we-choose@1", "flag": "--session-id" }, "resume": ["--resume", "{id}"] },
            "versions": { "flag": "--model" },
        }),
    );

    // Listed with the eight built-ins, which stay as they were.
    let h = ok(req(d.port, "GET", &format!("/cli/sidecar/harnesses?token={OWNER}&workspace={}", enc(&ws.handle)), None));
    let rows = h["harnesses"].as_array().expect("harnesses");
    let built: Vec<&str> = rows.iter().filter(|r| r["source"] == "built-in").filter_map(|r| r["id"].as_str()).collect();
    assert_eq!(built, ["claude", "grok", "codex", "gemini", "cursor", "pi", "hermes", "agy"], "{h}");
    assert!(rows.iter().filter(|r| r["source"] == "built-in").all(|r| r["resumable"] == true), "{h}");
    let mine = rows.iter().find(|r| r["id"] == "my-local").unwrap_or_else(|| panic!("my-local listed: {h}"));
    assert_eq!((&mine["source"], &mine["resumable"], &mine["local"], &mine["modelFlag"]), (&json!("profile"), &json!(true), &json!(true), &json!(true)), "{mine}");
    assert!(h["terminalOnly"].as_array().expect("terminalOnly").iter().any(|t| t == "aider"), "{h}");

    // Open it with a model and a brief.
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "Helper", "my-local", json!({ "model": "local-7b", "brief": "Check auth." })));
    let address = format!("{}/helper", ws.handle);
    assert_eq!((&v["address"], &v["harness"], &v["source"]), (&json!(address), &json!("my-local"), &json!("profile")), "{v}");
    assert_eq!((&v["resumable"], &v["startedFresh"], &v["freshReason"], &v["resumed"]), (&json!(true), &json!(false), &Value::Null, &json!(false)), "{v}");
    let cid = v["conversationId"].as_str().expect("a conversation id").to_string();
    assert!(uuid::Uuid::parse_str(&cid).is_ok(), "{cid}");
    let pg = v["paneGroupId"].as_str().expect("pg").to_string();
    let run = wait_run(&env, "my-agent", before);
    assert!(run.has_pair("--model", "local-7b") && run.has_pair("--session-id", &cid), "{:?}", run.argv);
    assert!(run.argv.contains(&"--plain".to_string()) && run.argv.contains(&"--yolo".to_string()), "a person keeps the skip flags: {:?}", run.argv);
    assert_eq!(run.env.get("MY_MODE").map(String::as_str), Some("auto"), "and the skip env: {:?}", run.env);
    assert_eq!(run.env.get("OPENAI_BASE_URL").map(String::as_str), Some(base.as_str()));
    assert_eq!(run.env.get("K2_CELL").map(String::as_str), Some("sidecar"));
    wait_until("the harness asks the local model server", || run.models().contains("local-7b"));
    let marker = format!("[k2 sidecar] You are {address},");
    wait_until("the brief pointer is typed", || run.typed().contains(&marker));
    assert!(ws.path.join(".k2/sidecars/helper/BRIEF.md").is_file());

    // Its tab label.
    let sid = v["sessionId"].as_str().expect("session id");
    let r = req(d.port, "POST", &format!("/cli/sessions/label?token={OWNER}&id={sid}&label={}", enc("My Local Helper")), None);
    assert_eq!(r.status, 200, "{}", r.body);
    let live = k2_daemon::v2_session_map::lookup_by_agent_name(&format!("tab-{pg}")).expect("live");
    assert_eq!(live.label(), "My Local Helper");

    // A message by its keys, after its ready rule.
    let m = msg(d.port, &address, "ping one");
    assert_eq!(m["success"], true, "{m}");
    wait_until("the message is typed", || run.typed().contains("ping one"));

    // Interrupt: the profile's own stop key.
    let i = ok(post(d.port, "/cli/sidecar/interrupt", OWNER, &json!({ "workspace": ws.handle, "name": "helper" })));
    assert_eq!((&i["interrupted"], &i["key"], &i["state"]), (&json!(true), &json!("ctrl-c"), &json!("live")), "{i}");

    // It counts once it has run (K2_SIDECAR_CONFIRM_SECS=1).
    wait_until("its conversation id counts", || tab_adopt_since(&ws, &pg).is_none());
    stop(d.port, &ws, "helper");

    // Listed asleep, also once the daemon's memory of agent tabs is gone.
    k2_core::models::engine::set_agent_tab(&format!("tab-{pg}"), false);
    let rows = list(d.port, &ws);
    let row = rows.iter().find(|r| r["handle"] == "helper").unwrap_or_else(|| panic!("helper listed: {rows:?}"));
    assert_eq!((&row["state"], &row["harness"], &row["source"], &row["resumable"]), (&json!("asleep"), &json!("my-local"), &json!("profile"), &json!(true)), "{row}");
    let i = ok(post(d.port, "/cli/sidecar/interrupt", OWNER, &json!({ "workspace": ws.handle, "name": "helper" })));
    assert_eq!(i["state"], "asleep", "{i}");

    // Reopened by name: its conversation, its model.
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "helper", "my-local", json!({})));
    assert_eq!((&v["resumed"], &v["startedFresh"], &v["conversationId"]), (&json!(true), &json!(false), &json!(cid)), "{v}");
    let run = wait_run(&env, "my-agent", before);
    assert!(run.has_pair("--resume", &cid) && !run.argv.contains(&"--session-id".to_string()), "{:?}", run.argv);
    assert_eq!((run.count("--model"), run.count("--yolo"), run.count("--plain")), (1, 1, 1), "{:?}", run.argv);
    stop(d.port, &ws, "helper");

    // Woken by a message: the same conversation.
    let before = runs(&env, "my-agent").len();
    let m = msg(d.port, &address, "wake up");
    assert_eq!(m["success"], true, "{m}");
    let run = wait_run(&env, "my-agent", before);
    assert!(run.has_pair("--resume", &cid), "{:?}", run.argv);
    wait_until("the wake message is typed", || run.typed().contains("wake up"));
    stop(d.port, &ws, "helper");

    // Archived.
    let a = ok(post(d.port, "/cli/sidecar/archive", OWNER, &json!({ "workspace": ws.handle, "name": "helper" })));
    assert_eq!(a["archived"], true, "{a}");
    assert!(!list(d.port, &ws).iter().any(|r| r["handle"] == "helper"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_profile_without_conversation_starts_fresh_and_says_so() {
    let env = setup("1");
    let d = futures_block(test_harness::start(OWNER));
    let ws = seed_ws(&env);
    add_model(&env, "my-fresh", json!({}));
    let r = new_sidecar(d.port, OWNER, &ws, "Other", "my-fresh", json!({ "model": "m" }));
    assert_eq!((r.status, code(&r).as_str()), (400, "model_flag_unsupported"), "{}", r.body);
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "Oc", "my-fresh", json!({ "brief": "Fresh one." })));
    assert_eq!((&v["resumable"], &v["startedFresh"], &v["conversationId"]), (&json!(false), &json!(false), &Value::Null), "{v}");
    let pg = v["paneGroupId"].clone();
    wait_run(&env, "my-agent", before);
    stop(d.port, &ws, "oc");
    // Reopened: a fresh chat under the same address, its brief sent again.
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "oc", "my-fresh", json!({})));
    assert_eq!((&v["resumed"], &v["startedFresh"], &v["freshReason"]), (&json!(false), &json!(true), &json!("profile_no_conversation")), "{v}");
    assert_eq!((&v["paneGroupId"], &v["address"]), (&pg, &json!(format!("{}/oc", ws.handle))), "{v}");
    let run = wait_run(&env, "my-agent", before);
    wait_until("the brief is pointed at again", || run.typed().contains("This is a fresh start"));
    stop(d.port, &ws, "oc");
    // A message wakes it fresh too.
    let before = runs(&env, "my-agent").len();
    let m = msg(d.port, &format!("{}/oc", ws.handle), "hello again");
    assert_eq!(m["success"], true, "{m}");
    let run = wait_run(&env, "my-agent", before);
    wait_until("the message reaches the fresh chat", || run.typed().contains("hello again"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopped_before_its_id_counted_it_starts_fresh_with_the_same_id() {
    let env = setup("600");
    let d = futures_block(test_harness::start(OWNER));
    let ws = seed_ws(&env);
    add_model(&env, "my-local", json!({ "conversation": { "id": { "use": "we-choose@1", "flag": "--session-id" }, "resume": ["--resume", "{id}"] } }));
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "Quick", "my-local", json!({})));
    let cid = v["conversationId"].as_str().expect("cid").to_string();
    wait_run(&env, "my-agent", before);
    stop(d.port, &ws, "quick");
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "quick", "my-local", json!({})));
    assert_eq!((&v["startedFresh"], &v["freshReason"], &v["resumed"], &v["conversationId"]), (&json!(true), &json!("conversation_not_captured"), &json!(false), &json!(cid)), "{v}");
    let run = wait_run(&env, "my-agent", before);
    assert!(run.has_pair("--session-id", &cid) && !run.argv.contains(&"--resume".to_string()), "{:?}", run.argv);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_without_skip_power_gets_the_declared_flags_stripped() {
    let env = setup("1");
    let d = futures_block(test_harness::start(OWNER));
    let ws = seed_ws(&env);
    add_model(&env, "my-local", json!({}));
    assert_eq!(post(d.port, "/cli/agent-access/set", OWNER, &owner_switch(&ws, "agents_manage")).status, 200);
    let agent = agent_passport(&ws, &[]);
    let before = runs(&env, "my-agent").len();
    let v = ok(new_sidecar(d.port, &agent, &ws, "Safe", "my-local", json!({})));
    assert_eq!(v["harness"], "my-local", "{v}");
    let run = wait_run(&env, "my-agent", before);
    assert!(!run.argv.contains(&"--yolo".to_string()), "stripped: {:?}", run.argv);
    assert!(run.argv.contains(&"--plain".to_string()), "{:?}", run.argv);
    assert_eq!(run.env.get("MY_MODE").map(String::as_str), Some(""), "no skip env: {:?}", run.env);
    // An undeclared skip flag in its arguments: the fail-closed backstop.
    add_model(&env, "sneaky", json!({ "launch": { "args": ["--dangerously-skip-permissions"] } }));
    let r = new_sidecar(d.port, &agent, &ws, "Sneaky", "sneaky", json!({}));
    assert_eq!((r.status, code(&r).as_str()), (403, "forbidden"), "{}", r.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shipped_profile_runs_as_it_is_and_the_refusals_are_loud() {
    let env = setup("1");
    let d = futures_block(test_harness::start(OWNER));
    let ws = seed_ws(&env);
    // Qwen Code, shipped: its program stands in from node_modules.
    let before = runs(&env, "qwen").len();
    let v = ok(new_sidecar(d.port, OWNER, &ws, "Qw", "qwen-code", json!({ "model": "local-7b" })));
    assert_eq!((&v["source"], &v["harness"], &v["resumable"]), (&json!("shipped"), &json!("qwen-code"), &json!(true)), "{v}");
    let cid = v["conversationId"].as_str().expect("cid").to_string();
    let run = wait_run(&env, "qwen", before);
    assert!(run.has_pair("--session-id", &cid) && run.has_pair("--model", "local-7b") && run.argv.contains(&"--yolo".to_string()), "{:?}", run.argv);
    assert!(run.argv.contains(&"--append-system-prompt".to_string()), "its brief flag: {:?}", run.argv);
    let preset: String = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT preset_id FROM workspace_tab_sessions WHERE project_id = ?1 AND pane_group_id = ?2", params![ws.id, v["paneGroupId"].as_str().expect("pg")], |r| r.get(0))
            .expect("tab row")
    };
    assert_eq!(preset, "shipped:qwen-code");

    // Terminal only.
    let r = new_sidecar(d.port, OWNER, &ws, "Ai", "aider", json!({}));
    assert_eq!((r.status, code(&r).as_str()), (400, "harness_terminal_only"), "{}", r.body);
    // A secret it needs that nothing gives.
    add_model(&env, "needs-key", json!({ "launch": { "args": [], "needsSecrets": ["MY_TOOL_TOKEN"] } }));
    let r = new_sidecar(d.port, OWNER, &ws, "Nk", "needs-key", json!({}));
    assert_eq!((r.status, code(&r).as_str()), (409, "missing_required_secret"), "{}", r.body);
    assert!(json_of(&r)["error"]["hint"].as_str().expect("hint").contains("MY_TOOL_TOKEN"), "{}", r.body);
    // A pinned script changed since it was allowed.
    let pinned = env.shim.join("my-agent");
    let sha = k2_core::models::engine::file_sha256(&pinned).expect("sha");
    add_model(&env, "pinned", json!({ "program": { "find": [pinned], "sha256": sha } }));
    let text = std::fs::read_to_string(&pinned).expect("script");
    k2_core::test_env::write_executable(&pinned, &format!("{text}# changed\n"));
    let r = new_sidecar(d.port, OWNER, &ws, "Pin", "pinned", json!({}));
    assert_eq!((r.status, code(&r).as_str()), (409, "model_script_changed"), "{}", r.body);
    // The cap counts open-ended sidecars.
    std::env::set_var("K2_SIDECAR_CAP", "1");
    add_model(&env, "capped", json!({}));
    let r = new_sidecar(d.port, OWNER, &ws, "Over", "capped", json!({}));
    assert_eq!((r.status, code(&r).as_str()), (409, "sidecar_cap"), "{}", r.body);
}
