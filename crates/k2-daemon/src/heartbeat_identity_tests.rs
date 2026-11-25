//! A heartbeat runs as the workspace's agent (§3.4; S8c). A typed-keys
//! heartbeat launched through door A gets the agent's identity env and
//! brief, and `k2 whoami` answers in it. Its map key stays its own
//! (`<project_id>:hb:<name>`), so every check that asks "is this the main
//! session" still refuses it.
//!
//! The "claude" here is a shell stub: `--version` and `--help` answer and
//! exit; any other call writes its argv (NUL-separated) and its identity env,
//! then `exec cat`. Never the real Claude.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cell_identity::IDENTITY_BRIEF_MARKER;
use crate::sidecar_routes::Caller;
use crate::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};

/// `$HOME` beside the test binary (outside the OS temp dir, so the spawn
/// guard accepts an absolute stub path), under the shared env lock.
pub(crate) struct StubHome {
    pub(crate) home: PathBuf,
    pub(crate) _home_var: k2_core::test_env::EnvVar,
}

impl Drop for StubHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

pub(crate) struct Reap(pub(crate) String, pub(crate) PathBuf);
impl Drop for Reap {
    fn drop(&mut self) {
        if let Some(session) = crate::v2_session_map::unregister(&self.0) {
            session.kill();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

/// `<dir>/claude`, in the OS temp dir: provider detection reads the first
/// token's basename, so the path must have no spaces (the checkout's may).
pub(crate) fn write_claude_stub() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("k2-hb-identity-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("stub dir");
    let script = "#!/bin/sh\n\
         case \"$1\" in --version) echo '2.1.0 (Claude Code)'; exit 0;; --help) echo 'Usage: claude'; exit 0;; esac\n\
         d=\"$(dirname \"$0\")\"\n\
         printf '%s\\0' \"$@\" > \"$d/argv.tmp\"\n\
         { printf 'K2_CELL=%s\\n' \"$K2_CELL\"; printf 'K2_PRIMARY=%s\\n' \"$K2_PRIMARY\"; printf 'K2_SESSION_ID=%s\\n' \"$K2_SESSION_ID\"; printf 'K2_SIDECAR_NAME=%s\\n' \"${K2_SIDECAR_NAME-<unset>}\"; printf 'K2_HEARTBEAT=%s\\n' \"${K2_HEARTBEAT-<unset>}\"; } > \"$d/env.tmp\"\n\
         mv \"$d/env.tmp\" \"$d/env\"\n\
         mv \"$d/argv.tmp\" \"$d/argv\"\n\
         exec cat\n";
    let path = dir.join("claude");
    // Not fs::write + exec: ETXTBSY under parallel forks.
    k2_core::test_env::write_executable(&path, script);
    path
}

/// The stub's recorded argv and env, once it has run.
pub(crate) fn recorded(stub: &Path) -> (Vec<String>, HashMap<String, String>) {
    let dir = stub.parent().expect("stub dir");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.join("argv").is_file() {
        assert!(Instant::now() < deadline, "the claude stub at {} never ran", stub.display());
        std::thread::sleep(Duration::from_millis(25));
    }
    let raw = std::fs::read(dir.join("argv")).expect("argv");
    let argv = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let env = std::fs::read_to_string(dir.join("env"))
        .expect("env")
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect();
    (argv, env)
}

fn json(r: &crate::cli_response::CliResponse) -> serde_json::Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body))
}

/// S8c: a typed-keys heartbeat (door A, its `:hb:` lane) running Claude gets
/// the brief on `--append-system-prompt`, the canonical identity env, and a
/// `k2 whoami` that answers `canonical`. And it is still not the main
/// session: the sidecar gate, the open gate, the chat refresh and the hire
/// all refuse it, each with every switch on, so only the main-session rule
/// can be what says no.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_typed_keys_heartbeat_has_the_agents_identity_and_is_never_the_main_session() {
    k2_core::db::init_for_tests();
    let home = crate::test_support::stub_home_dir("hb-identity");
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("create stub HOME");
    let _home = StubHome { home: home.clone(), _home_var: k2_core::test_env::EnvVar::set("HOME", &home) };
    let pid = uuid::Uuid::new_v4().to_string();
    let name = "hb-claude-ws";
    let cwd = home.join("ws").to_string_lossy().into_owned();
    std::fs::create_dir_all(&cwd).expect("workspace dir");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, path, name) VALUES (?1, ?2, ?3)", rusqlite::params![pid, cwd, name])
            .expect("seed project");
    }
    let key = format!("{pid}:hb:daily");
    let stub = write_claude_stub();
    let _reap = Reap(key.clone(), stub.parent().expect("dir").to_path_buf());
    let out = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: name.to_string(),
        project_id: Some(pid.clone()),
        cwd: cwd.clone(),
        command: Some(stub.to_string_lossy().into_owned()),
        args: Some(vec!["--dangerously-skip-permissions".to_string()]),
        cols: 120,
        rows: 38,
        canonical_key: Some(key.clone()),
        headless: true,
        ..Default::default()
    })
    .expect("the heartbeat starts");
    let sid = out.session_id.to_string();

    // The brief, on Claude's flag.
    let (argv, env) = recorded(&stub);
    let at = argv.iter().position(|a| a == "--append-system-prompt").unwrap_or_else(|| panic!("no brief flag: {argv:?}"));
    let brief = argv.get(at + 1).expect("the brief after its flag");
    assert!(brief.starts_with(IDENTITY_BRIEF_MARKER), "the real brief: {} bytes", brief.len());
    assert!(brief.contains("role:      canonical"), "a heartbeat is the agent");
    assert!(brief.contains(&format!("address:   {name}")), "the workspace's own address");
    assert_eq!(argv.iter().filter(|a| *a == "--append-system-prompt").count(), 1, "{argv:?}");
    assert!(brief.ends_with(&hb_line("daily", name)), "it says it is the heartbeat's run: {brief}");

    // The identity env.
    assert_eq!(env.get("K2_CELL").map(String::as_str), Some("canonical"), "{env:?}");
    assert_eq!(env.get("K2_PRIMARY").map(String::as_str), Some(name), "{env:?}");
    assert_eq!(env.get("K2_SESSION_ID").map(String::as_str), Some(sid.as_str()), "its own session, no conversation id on its line");
    assert_eq!(env.get("K2_SIDECAR_NAME").map(String::as_str), Some("<unset>"), "{env:?}");
    assert_eq!(env.get("K2_HEARTBEAT").map(String::as_str), Some("daily"), "{env:?}");

    // `k2 whoami` from the live session alone (no cell= from the env).
    let mut params = HashMap::new();
    params.insert("project_id".to_string(), pid.clone());
    params.insert("session".to_string(), sid.clone());
    let r = crate::cell_identity::handle_whoami(&params);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let who = json(&r);
    assert_eq!(who["role"], "canonical", "{who}");
    assert_eq!(who["address"], name, "{who}");
    assert_eq!(who["session"], sid.as_str(), "{who}");
    assert_eq!(who["heartbeat"], "daily", "{who}");

    // Still not the main session. The passport's caller, from the live map.
    let principal = crate::session_token::HookPrincipal { workspace_uuid: pid.clone(), agent_address: name.to_string() };
    let caller = crate::sidecar_routes::caller_from_session(&sid, &principal);
    let Caller::Agent(agent) = &caller else { panic!("a harness session is an agent: {caller:?}") };
    assert_eq!(agent.map_key.as_deref(), Some(key.as_str()), "its own lane, never the workspace id");
    assert_eq!(agent.project_id, pid);
    assert!(!agent.sandboxed);
    k2_core::workspace::settings::set_agents_can_manage_agents(&pid, true).expect("sidecars on");
    k2_core::workspace::settings::set_agents_can_refresh_chat(&pid, true).expect("refresh on");
    k2_core::workspace::settings::set_agents_can_hire_agents(&pid, true).expect("hire on");

    // `k2 sidecar new|stop` (and the worktree interrupt, which shares it).
    let ws = crate::sidecar_routes::workspace_by_id(&pid).expect("the workspace");
    let e = crate::sidecar_routes::agent_gate(&caller, &ws).expect_err("the sidecar gate refuses a heartbeat");
    assert_eq!(e.code, "forbidden");
    assert!(e.hint.contains("only the workspace's Primary"), "{}", e.hint);

    // `k2 sessions open`.
    let v = serde_json::json!({ "id": "some-conversation" });
    let e = crate::workspace_sessions_routes::handle_open(&caller, &v, Default::default())
        .err()
        .expect("the open gate refuses a heartbeat");
    assert_eq!(e.code, "main_only", "{}", e.hint);

    // `k2 agent refresh`.
    let r = crate::chat_refresh::agent_gate(agent, &pid, &cwd, "", "").expect_err("a heartbeat can't refresh the chat");
    assert_eq!(r.status, "403 Forbidden");
    assert_eq!(json(&r)["error"]["code"], crate::chat_refresh::MAIN_ONLY, "{}", r.body);
    assert!(json(&r)["error"]["hint"].as_str().expect("hint").starts_with("only the workspace's Primary"), "worded for the rule, not for sidecars: {}", r.body);

    // The `chat.refresh` card, the same action through its other door:
    // the heartbeat's own passport can't ask either.
    let ask = serde_json::json!({ "action": crate::chat_refresh::CARD_ACTION, "params": { "notes": "a short note" }, "why": "The chat is stale" });
    let who = crate::caller_who::Who::Agent { project_id: pid.clone(), session_id: sid.clone() };
    let r = crate::permission::routes::handle_gated(crate::permission::routes::REQUEST, &who, true, ask.to_string().as_bytes(), &HashMap::new());
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(json(&r)["error"]["code"], crate::chat_refresh::MAIN_ONLY, "{}", r.body);

    // `k2 agent hire` (its own read of the live map).
    let hired = home.join("hired").to_string_lossy().into_owned();
    let who = crate::caller_who::Who::Agent { project_id: pid.clone(), session_id: sid.clone() };
    let body = serde_json::json!({ "path": hired, "name": "Nope" }).to_string();
    let r = crate::hire_routes::handle_cli(crate::hire_routes::CLI_HIRE, who, true, body.as_bytes(), &HashMap::new(), None);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert_eq!(json(&r)["error"]["code"], "main_only", "{}", r.body);
    assert!(r.body.contains("a sidecar or a heartbeat can't"), "worded for the rule: {}", r.body);
    assert!(!Path::new(&hired).exists(), "refused before any write");
}

/// The line a heartbeat's run gets, in its brief and in `k2 whoami`.
fn hb_line(name: &str, agent: &str) -> String {
    format!("heartbeat: this is the scheduled run \"{name}\" of {agent}. Messages to {agent} reach the agent's main session, not this run. What only the main session may do is refused here.")
}

/// A claude stub session of workspace `pid` under map key `key`: its PTY id,
/// its recorded argv and env, and its reaper.
fn spawn_stub(pid: &str, name: &str, cwd: &str, key: &str) -> (String, Vec<String>, HashMap<String, String>, Reap) {
    let stub = write_claude_stub();
    let reap = Reap(key.to_string(), stub.parent().expect("dir").to_path_buf());
    let out = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: name.to_string(),
        project_id: Some(pid.to_string()),
        cwd: cwd.to_string(),
        command: Some(stub.to_string_lossy().into_owned()),
        args: Some(vec!["--dangerously-skip-permissions".to_string()]),
        cols: 120,
        rows: 38,
        canonical_key: Some(key.to_string()),
        headless: true,
        ..Default::default()
    })
    .unwrap_or_else(|e| panic!("{key} starts: {e}"));
    let (argv, env) = recorded(&stub);
    (out.session_id.to_string(), argv, env, reap)
}

/// The brief on Claude's flag.
fn brief_of(argv: &[String]) -> String {
    let at = argv.iter().position(|a| a == "--append-system-prompt").unwrap_or_else(|| panic!("no brief flag: {argv:?}"));
    argv.get(at + 1).expect("the brief after its flag").clone()
}

/// `k2 whoami` from the live session alone.
fn whoami(pid: &str, sid: &str) -> String {
    let mut params = HashMap::new();
    params.insert("project_id".to_string(), pid.to_string());
    params.insert("session".to_string(), sid.to_string());
    let r = crate::cell_identity::handle_whoami(&params);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    r.body
}

/// The whoami body, key for key: the shared fields, `heartbeat` only for a
/// heartbeat's run, then the roster's count.
fn want(name: &str, role: &str, address: &str, session: &str, path: Option<&str>, heartbeat: Option<&str>, live: u64) -> String {
    let mut v = serde_json::json!({ "workspace": name, "role": role, "address": address, "primary": name, "session": session });
    if let Some(p) = path {
        v["path"] = serde_json::json!(p);
    }
    if let Some(h) = heartbeat {
        v["heartbeat"] = serde_json::json!(h);
    }
    v["siblings"] = serde_json::json!({ "live": live, "asleep": 0 });
    v.to_string()
}

/// A heartbeat's run stays `canonical` (it is the agent) and says it is
/// that heartbeat's run, in `whoami` and in its brief; the roster in the
/// same answer agrees (the run is `you`, the Primary is the main session).
/// The Primary's and a sidecar's answers and briefs are the same, byte for
/// byte, with no heartbeat beside them, with one and with two; a run that
/// ends leaves the others' answers right.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoami_says_a_heartbeat_is_its_run_and_leaves_the_primary_and_a_sidecar_unchanged() {
    k2_core::db::init_for_tests();
    let home = crate::test_support::stub_home_dir("hb-whoami");
    std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("create stub HOME");
    let _home = StubHome { home: home.clone(), _home_var: k2_core::test_env::EnvVar::set("HOME", &home) };
    let pid = uuid::Uuid::new_v4().to_string();
    let name = "hb-whoami-ws";
    let cwd = home.join("ws").to_string_lossy().into_owned();
    std::fs::create_dir_all(&cwd).expect("workspace dir");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, path, name) VALUES (?1, ?2, ?3)", rusqlite::params![pid, cwd, name])
            .expect("seed project");
    }
    let path = crate::workspace_msg::resolve_workspace(&pid);
    let path = path.as_deref();

    // The Primary alone: its plain brief and answer.
    let (sid_p, argv, env, _p) = spawn_stub(&pid, name, &cwd, &pid);
    let primary_brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: {name}\nrole:      canonical\naddress:   {name}\nprimary:   {name}\nsession:   {sid_p}");
    assert_eq!(brief_of(&argv), primary_brief);
    assert_eq!(env.get("K2_HEARTBEAT").map(String::as_str), Some("<unset>"), "{env:?}");
    assert_eq!(whoami(&pid, &sid_p), want(name, "canonical", name, &sid_p, path, None, 0));

    // One heartbeat: it says it is the run, and its roster agrees.
    let key_a = format!("{pid}:hb:a");
    let (sid_a, argv, env, reap_a) = spawn_stub(&pid, name, &cwd, &key_a);
    let brief_a = brief_of(&argv);
    assert_eq!(
        brief_a,
        format!("{IDENTITY_BRIEF_MARKER}\nworkspace: {name}\nrole:      canonical\naddress:   {name}\nprimary:   {name}\nsession:   {sid_a}\n{}", hb_line("a", name))
    );
    assert_eq!(env.get("K2_CELL").map(String::as_str), Some("canonical"), "{env:?}");
    assert_eq!(env.get("K2_HEARTBEAT").map(String::as_str), Some("a"), "{env:?}");
    assert_eq!(whoami(&pid, &sid_a), want(name, "canonical", name, &sid_a, path, Some("a"), 1));
    assert_eq!(whoami(&pid, &sid_p), want(name, "canonical", name, &sid_p, path, None, 1), "the Primary's answer");
    let opts = crate::workspace_roster::RosterOpts { all: false, include_api: false, caller_map_key: Some(key_a.clone()) };
    let roster = crate::workspace_roster::workspace_roster(&pid, &opts).expect("roster");
    let main = roster.rows.iter().find(|r| r.role == "main").expect("the Primary's row");
    assert_eq!((main.address.as_deref(), main.you), (Some(name), false), "the Primary is the main session, at the address");
    let me = roster.rows.iter().find(|r| r.you).expect("a row for the run");
    assert_eq!((me.role, me.handle.as_deref(), me.address.as_deref()), ("heartbeat", Some("hb:a"), None), "the run is you, a heartbeat");
    assert_eq!(me.session_id.as_deref(), Some(sid_a.as_str()));
    // `k2 sessions live` names it the same way.
    let kind = |key: &str| crate::misc_routes::session_kind_and_handle(key, &cwd, Some("claude"), None);
    assert_eq!(kind(&key_a), ("heartbeat".to_string(), "hb:a".to_string()));
    assert_eq!(kind(&pid), ("canonical".to_string(), name.to_string()));

    // Two heartbeats: each says which run it is; the Primary's answer is unchanged.
    let key_b = format!("{pid}:hb:b");
    let (sid_b, argv, _, _b) = spawn_stub(&pid, name, &cwd, &key_b);
    assert!(brief_of(&argv).ends_with(&format!("session:   {sid_b}\n{}", hb_line("b", name))));
    assert_eq!(whoami(&pid, &sid_p), want(name, "canonical", name, &sid_p, path, None, 2));
    assert_eq!(whoami(&pid, &sid_a), want(name, "canonical", name, &sid_a, path, Some("a"), 2));
    assert_eq!(whoami(&pid, &sid_b), want(name, "canonical", name, &sid_b, path, Some("b"), 2));

    // A sidecar beside them: its plain brief and answer.
    let key_s = format!("tab-{}", uuid::Uuid::new_v4().simple());
    let (sid_s, argv, env, _s) = spawn_stub(&pid, name, &cwd, &key_s);
    let brief_s = brief_of(&argv);
    let addr = brief_s.lines().find_map(|l| l.strip_prefix("address:   ")).expect("the sidecar's address").to_string();
    assert!(addr.starts_with(&format!("{name}/")), "{brief_s}");
    assert_eq!(
        brief_s,
        format!("{IDENTITY_BRIEF_MARKER}\nworkspace: {name}\nrole:      sidecar\naddress:   {addr}\nprimary:   {name}\nsession:   {sid_s}\n{}", crate::cell_identity::SIDECAR_ADDRESS_NOTE)
    );
    assert_eq!(env.get("K2_HEARTBEAT").map(String::as_str), Some("<unset>"), "{env:?}");
    assert_eq!(whoami(&pid, &sid_s), want(name, "sidecar", &addr, &sid_s, path, None, 3));

    // Run "a" ends: the others' answers stay right.
    drop(reap_a);
    assert_eq!(whoami(&pid, &sid_p), want(name, "canonical", name, &sid_p, path, None, 2));
    assert_eq!(whoami(&pid, &sid_b), want(name, "canonical", name, &sid_b, path, Some("b"), 2));
    assert_eq!(whoami(&pid, &sid_s), want(name, "sidecar", &addr, &sid_s, path, None, 2));
}
