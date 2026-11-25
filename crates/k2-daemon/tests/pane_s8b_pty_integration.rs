//! S8b: the choke-point rewrite end to end, in the daemon: the k2-ptyd
//! exit, the two doors, and what is never rewritten.
//!
//! It needs k2-ptyd and the daemon's test build. The k2-core half (the
//! in-process exit, the vendor's absolute path, the loud failure after the
//! mint) runs in k2-core's job.
//!
//! The pane is `k5-agent` built with `stub-driver`, through `K2_PANE_BIN`.
//! The vendor CLI is a `grok` shim in `K2_TEST_AGENT_SHIM_DIR`, beside the
//! pane's own folder (the spawn guard checks both). The gates are opened and
//! a Grok profile with a flag route handed in through
//! `k2_core::pane::launch::TestOverride`; the real bridge is installed. A
//! temp `HOME`; never the real `~/.k2`, never a real vendor CLI.
//!
//! Process facts are read the platform's way, never skipped: the recorded
//! child's start time from the live process table (as the peer check
//! reads it), its image from `/proc/<pid>/exe` or `proc_pidpath`, its
//! command line from `/proc/<pid>/cmdline` or `ps`.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use k2_core::pane::launch::{PaneLaunch, TestOverride};
use k2_core::pane::sessions::{self, PaneState};
use k2_core::pane::toggle::Gates;
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};
use k2_daemon::{cell_server, cell_uds, v2_session_map};

/// The brief's own first line (`cell_identity`'s builder starts with it).
use k2_daemon::cell_identity::IDENTITY_BRIEF_MARKER;

struct Setup {
    home: PathBuf,
    pane: PathBuf,
    shims: PathBuf,
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"))
}

fn setup() -> &'static Setup {
    static SETUP: OnceLock<Setup> = OnceLock::new();
    SETUP.get_or_init(|| {
        let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
        let built = k2_core::test_env::workspace_bin_with_features("K2_TEST_PANE_STUB_BIN", "k5-agent", "k5-agent", "stub-driver");
        let home = k2_core::test_env::short_tmp(format!("k5s8{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("temp home");
        std::env::remove_var("INVOCATION_ID");
        std::env::set_var("HOME", &home);
        std::env::set_var("K2_PTYD", "1");
        std::env::set_var("K2_PTYD_BIN", &ptyd);
        std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &built);
        // Each pane writes its own pid and argv here (the stub driver).
        std::env::set_var("K5_AGENT_STUB_PROC_DIR", home.join("procs"));
        k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
        let shims = home.join("shims");
        std::fs::create_dir_all(&shims).unwrap();
        // The vendor shim records its own environment where the launch says.
        k2_core::test_env::write_executable(
            &shims.join("grok"),
            "#!/bin/sh\n[ -n \"$K5_S8B_ENV_OUT\" ] && /usr/bin/env > \"$K5_S8B_ENV_OUT\"\n[ -n \"$K5_AGENT_STUB_PROC_DIR\" ] && mkdir -p \"$K5_AGENT_STUB_PROC_DIR\" && printf '%s\\n' \"$$\" \"$0\" \"$@\" > \"$K5_AGENT_STUB_PROC_DIR/$$.args.tmp\" && mv \"$K5_AGENT_STUB_PROC_DIR/$$.args.tmp\" \"$K5_AGENT_STUB_PROC_DIR/$$.args\"\nexec /bin/sleep 600\n",
        );
        let pane_dir = built.parent().expect("pane dir").to_path_buf();
        let list = std::env::join_paths([shims.clone(), pane_dir]).unwrap();
        std::env::set_var(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV, list);
        k2_core::test_isolation::assert_isolated_from_prod();
        let _ = k2_core::db::init_for_tests();
        k2_daemon::rt::install(rt().handle().clone());
        k2_daemon::pane_link::install_bridge();
        Setup { home, pane: built, shims }
    })
}

/// The gates open, with a Grok profile whose brief rides `--rules` before
/// `agent` (the gate commit's route), for the life of the guard.
fn open_gates() -> TestOverride {
    TestOverride::set(Gates::ALL_OPEN, vec![k2_core::pane::launch::test_grok_with_flag_route()])
}

/// A workspace (its folder under the temp home) whose override is on.
fn workspace(name: &str) -> (String, PathBuf) {
    let dir = setup().home.join(format!("ws-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, use_agent_pane) VALUES (?1, ?2, ?3, 'on')",
        rusqlite::params![id, name, dir.display().to_string()],
    )
    .expect("insert project");
    (id, dir)
}

fn row(sid: &str) -> Option<sessions::PaneSession> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    sessions::get(&conn, sid).expect("read")
}

fn wait_until(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < within, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A process's command line, its words joined by spaces, as the process
/// itself wrote it under `K5_AGENT_STUB_PROC_DIR` (set in [`setup`]): the
/// pane (the stub driver's `<pid>.json`) or the vendor shim (`<pid>.args`,
/// written before it execs `sleep`). The pid in it must be `pid`. On Linux
/// a pane's `/proc/<pid>/cmdline` must say the same. Missing is a failure,
/// never a skip.
fn cmdline(pid: i32) -> String {
    let dir = setup().home.join("procs");
    let (json, args) = (dir.join(format!("{pid}.json")), dir.join(format!("{pid}.args")));
    wait_until("the process's own pid and argv", Duration::from_secs(30), || json.is_file() || args.is_file());
    let (wrote, line) = if json.is_file() {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json).expect("read")).expect("json");
        let line = v["argv"].as_array().expect("argv").iter().map(|a| a.as_str().expect("a word").to_owned()).collect::<Vec<_>>().join(" ");
        #[cfg(target_os = "linux")]
        {
            let proc_line = std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|b| b.split(|c| *c == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            assert_eq!(proc_line, line, "/proc agrees with what the pane wrote");
        }
        (v["pid"].as_i64(), line)
    } else {
        let text = std::fs::read_to_string(&args).expect("read");
        let mut lines = text.lines();
        let wrote = lines.next().and_then(|p| p.parse::<i64>().ok());
        (wrote, lines.collect::<Vec<_>>().join(" "))
    };
    assert_eq!(wrote, Some(i64::from(pid)), "the process that wrote it is the recorded child");
    assert!(!line.is_empty(), "pid {pid} wrote no command line");
    line
}

/// The process's image (`/proc/<pid>/exe` or `proc_pidpath`).
fn exe(pid: i32) -> PathBuf {
    let p = k2_core::terminal::ptyd::client::exe_of(pid).unwrap_or_else(|| panic!("could not read pid {pid}'s image"));
    std::fs::canonicalize(&p).unwrap_or(p)
}

/// The recorded child is this live process: pid and start time, from the
/// table the peer check reads.
fn assert_recorded_is(r: &sessions::PaneSession, pid: i32) {
    use k2_core::agent_hooks::owner::ProcessTable;
    let live = k2_core::proc_ancestry::LiveProcessTable.info(pid).unwrap_or_else(|| panic!("pid {pid} is not running"));
    let key = r.pty.unwrap_or_else(|| panic!("no PTY child recorded for {}", r.session_id));
    assert_eq!((key.pid, key.start_time), (pid, live.start_time), "the recorded child is the pane's own process");
}

/// The environment the vendor shim recorded, once it has.
fn shim_env(path: &Path) -> HashMap<String, String> {
    wait_until("the vendor shim's environment", Duration::from_secs(30), || path.is_file());
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect()
}

/// The stub's calls named `call`. A line that doesn't parse fails the
/// test, naming it; only a last line with no newline yet (still being
/// written) waits for the next read.
fn stub_calls(log: &Path, call: &str) -> Vec<serde_json::Value> {
    let body = std::fs::read_to_string(log).unwrap_or_default();
    let whole = body.rsplit_once('\n').map_or("", |(done, _)| done);
    whole
        .lines()
        .map(|l| {
            serde_json::from_str::<serde_json::Value>(l)
                .unwrap_or_else(|e| panic!("{}: a line that doesn't parse ({e}): {l:?}", log.display()))
        })
        .filter(|v| v["call"] == call)
        .collect()
}

/// Ends the session, the stub's child and k2-ptyd, on failure too.
struct Ends(Vec<std::sync::Arc<DaemonPtySession>>);

impl Drop for Ends {
    fn drop(&mut self) {
        for s in &self.0 {
            s.kill();
        }
        let ptyd = k2_core::terminal::ptyd::client::global();
        if let Some(owner) = ptyd.current_owner() {
            let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
    }
}

/// The k2-ptyd exit (K2's assert): the choke point starts the pane under
/// k2-ptyd, and the PTY child it records is the pane's own process; the
/// pane says hello, and its driver starts the vendor shim by its absolute
/// path with the brief before `agent`. The credential rule in the vendor's
/// own child: a key the launch sets survives; one only the daemon's
/// environment has is removed.
#[test]
fn under_ptyd_the_recorded_child_is_the_panes_own_process_and_the_key_rule_holds() {
    let st = setup();
    let _rt = rt().enter();
    let _gates = open_gates();
    // One k2-ptyd for both runs: it is stopped once, at the end.
    let mut ends = Ends(Vec::new());
    for launch_sets_key in [true, false] {
        let (ws, dir) = workspace(&format!("ptyd-{launch_sets_key}"));
        let id = SessionId::new();
        let sid = id.to_string();
        let listener = cell_uds::bind_cell_socket(&id).expect("bind");
        cell_server::serve_cell(id, listener, None);
        let sock = cell_uds::cell_socket_path(&id);
        let brief = format!("{IDENTITY_BRIEF_MARKER}\nworkspace: example-ws");
        let log = dir.join("stub.log");
        let env_out = dir.join("vendor.env");
        let mut env = HashMap::new();
        env.insert("K2_HOOK_SOCK".to_owned(), sock.display().to_string());
        env.insert("PATH".to_owned(), "/bin:/usr/bin".to_owned());
        env.insert("K5_AGENT_STUB_LOG".to_owned(), log.display().to_string());
        env.insert("K5_AGENT_STUB_PROC_DIR".to_owned(), setup().home.join("procs").display().to_string());
        std::fs::write(dir.join("scenario.json"), "{}").unwrap();
        env.insert("K5_AGENT_STUB_SCENARIO".to_owned(), dir.join("scenario.json").display().to_string());
        env.insert("K5_S8B_ENV_OUT".to_owned(), env_out.display().to_string());
        if launch_sets_key {
            // The person's own API-token login sets it for this launch.
            env.insert("XAI_API_KEY".to_owned(), "the-launchs-own-key".to_owned());
            std::env::remove_var("XAI_API_KEY");
        } else {
            // Only the daemon's own environment has it (each test runs in
            // its own process under nextest).
            std::env::set_var("XAI_API_KEY", "the-daemons-ambient-key");
        }
        let session = DaemonPtySession::spawn(DaemonPtyConfig {
            session_id: id,
            program: Some("grok".into()),
            args: vec!["--always-approve".into(), "--rules".into(), brief.clone()],
            cwd: Some(dir.clone()),
            env,
            survive: true,
            pane: Some(PaneLaunch {
                workspace_id: ws,
                identity_brief: Some(k5_agent_link::IdentityBrief::new(brief.clone())),
                first_prompt_line: None,
                env: Default::default(),
            }),
            ..DaemonPtyConfig::default()
        })
        .expect("the pane starts under k2-ptyd");
        ends.0.push(session.clone());
        assert_eq!(session.backend_name(), "ptyd");
        let pid = session.child_pid().expect("pid");
        assert_recorded_is(&row(&sid).expect("the pane session"), pid);
        assert_eq!(exe(pid), std::fs::canonicalize(&st.pane).unwrap(), "the recorded child is the pane itself, not a wrapper");
        let line = cmdline(pid);
        assert!(line.ends_with(&format!("run --harness grok --session {sid}")), "the bare line, and the pane always draws: {line}");
        assert!(session.keeps_screen_on_resize());
        assert_eq!(session.program.as_deref(), Some("grok"), "the stored program stays the vendor's");
        wait_until("the pane's hello", Duration::from_secs(30), || row(&sid).is_some_and(|r| r.state == PaneState::Live));
        wait_until("the driver's open", Duration::from_secs(30), || !stub_calls(&log, "open").is_empty());
        let open = &stub_calls(&log, "open")[0];
        let argv: Vec<String> = open["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        assert_eq!(argv[0], st.shims.join("grok").display().to_string(), "the vendor's absolute path");
        assert_eq!(&argv[1..3], ["--rules", brief.as_str()], "{argv:?}");
        let vendor = shim_env(&env_out);
        if launch_sets_key {
            assert_eq!(vendor.get("XAI_API_KEY").map(String::as_str), Some("the-launchs-own-key"), "the launch's own key survives");
        } else {
            assert!(!vendor.contains_key("XAI_API_KEY"), "the daemon's ambient key is removed");
        }
        assert!(vendor.contains_key("K2_HOOK_SOCK"), "the session socket stays");
        std::env::remove_var("XAI_API_KEY");
    }
}

/// Door A: an agent launch carries its workspace and its brief, and the
/// pane always draws (S4b: a heartbeat-keyed launch too); every spawn
/// mints a new session id (so the takeover branch is never reached); the
/// remote-session shell is never rewritten.
#[test]
fn door_a_marks_agent_launches_and_never_the_remote_shell() {
    setup();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("door-a");
    let req = |key: &str| SpawnWorkspaceSessionRequest {
        agent_name: ws.clone(),
        project_id: Some(ws.clone()),
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        cols: 80,
        rows: 24,
        canonical_key: Some(key.to_string()),
        ..Default::default()
    };
    // The workspace's own launch (canonical key: agent_name == project id)
    // has a cell identity, so door A hands the brief over. A heartbeat-keyed
    // launch (`<uuid>:hb:…`) runs as the workspace's agent (S8c), so it has
    // the same identity and its own brief, placed the same way.
    let a = spawn_agent_session_v2_blocking(req(&ws)).expect("the workspace's own launch");
    let b = spawn_agent_session_v2_blocking(req(&format!("{ws}:hb:s8b"))).expect("a heartbeat-keyed launch");
    assert_ne!(a.session_id, b.session_id, "two spawns, two session ids");
    let sa = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let sb = v2_session_map::lookup_by_agent_name(&format!("{ws}:hb:s8b")).expect("registered");
    let _ends = Ends(vec![sa.clone(), sb.clone()]);
    // Each: the brief door A built (cell_identity's real builder), on the
    // protocol line after the flag and the same value on the raw line, and
    // the spawn log's hash is the choke point's.
    for (s, what) in [(&sa, "the workspace's own launch"), (&sb, "a heartbeat-keyed launch")] {
        let r = row(&s.session_id.to_string()).unwrap_or_else(|| panic!("{what}: minted for an agent launch"));
        let spec = r.launch_spec().expect("spec").expect("parses");
        let at = spec.protocol_argv.iter().position(|x| x == "--rules").unwrap_or_else(|| panic!("{what}: door A passed the brief"));
        let brief = &spec.protocol_argv[at + 1];
        assert!(brief.starts_with(IDENTITY_BRIEF_MARKER), "{what}: the real brief: {} bytes", brief.len());
        assert!(brief.contains("role:      canonical"), "{what}: the workspace's agent");
        assert!(spec.raw_argv.iter().any(|x| x == brief), "{what}: the raw line keeps the same brief");
        assert_eq!(
            k2_daemon::cell_identity::redact_brief_in_args(std::slice::from_ref(brief)),
            [format!("<brief sha256:{}>", k2_core::pane::launch::brief_hash(brief))],
            "{what}: the spawn log's hash is the choke point's"
        );
        let line = cmdline(s.child_pid().expect("pid"));
        assert!(!line.contains("--headless"), "{what}: the pane always draws: {line}");
        assert!(!line.contains("--rules"), "{what}: the pane's bare line carries no brief: {line}");
        assert_eq!(s.program.as_deref(), Some("grok"), "{what}");
    }
    // S8c's backstop: a launch with no cell identity (the delegated-worktree
    // shape: no project id, a bare key, the workspace from its folder) has
    // no brief, so it keeps typed keys (no_cell_identity): nothing minted,
    // the vendor's own line.
    let bare = "delegate-s8c-1";
    let c = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: bare.into(),
        project_id: None,
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        cols: 80,
        rows: 24,
        ..Default::default()
    })
    .expect("a launch with no cell identity starts, as typed keys");
    let sc = v2_session_map::lookup_by_agent_name(bare).expect("registered");
    let _ends_c = Ends(vec![sc.clone()]);
    assert!(row(&c.session_id.to_string()).is_none(), "no cell identity: nothing minted");
    assert_eq!(sc.program.as_deref(), Some("grok"));
    let line = cmdline(sc.child_pid().expect("pid"));
    assert!(!line.contains("--harness") && !line.contains("--headless") && !line.contains("--rules"), "the vendor's own line: {line}");
    // The remote-session shell comes through door A too. Given an agent
    // command, its name alone keeps it off the pane.
    let shell = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: "remote-shell-abcd1234-00000001".into(),
        project_id: Some(ws.clone()),
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        canonical_key: Some("remote-shell-abcd1234-00000001".into()),
        cols: 80,
        rows: 24,
        ..Default::default()
    })
    .expect("the shell starts, as typed keys");
    assert!(row(&shell.session_id.to_string()).is_none(), "nothing minted");
    let s = v2_session_map::lookup_by_agent_name("remote-shell-abcd1234-00000001").expect("registered");
    let line = cmdline(s.child_pid().expect("pid"));
    assert!(!line.contains("--harness"), "the vendor's own line, not the pane's: {line}");
    s.kill();
}

/// Door B: a person's tab running an agent gets the pane (never headless),
/// and each spawn mints a new session id. (An `/v1` name, a microVM, a
/// forced id: `for_door_b`'s own tests in k2-core.)
#[test]
fn door_b_marks_agent_tabs_and_never_an_api_session() {
    setup();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (_ws, dir) = workspace("door-b");
    let spawn = |agent: &str| {
        let body = serde_json::json!({"agent_name": agent, "cwd": dir.display().to_string(), "command": "grok", "args": ["--always-approve"]});
        let r = k2_daemon::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
        (r.status, r.body)
    };
    let (status, body) = spawn("tab-s8b-1");
    assert_eq!(status, "200 OK", "{body}");
    let sid = serde_json::from_str::<serde_json::Value>(&body).unwrap()["sessionId"].as_str().unwrap().to_owned();
    let s = v2_session_map::lookup_by_agent_name("tab-s8b-1").expect("registered");
    let _ends = Ends(vec![s.clone()]);
    assert!(row(&sid).is_some(), "an agent tab is a pane launch");
    let line = cmdline(s.child_pid().unwrap());
    assert!(line.contains("--harness grok"), "a pane: {line}");
    assert!(!line.contains("--headless"), "a client's tab is never headless: {line}");
    let (status2, body2) = spawn("tab-s8b-2");
    assert_eq!(status2, "200 OK", "{body2}");
    let sid2 = serde_json::from_str::<serde_json::Value>(&body2).unwrap()["sessionId"].as_str().unwrap().to_owned();
    assert_ne!(sid, sid2, "two spawns, two session ids");
    if let Some(s2) = v2_session_map::lookup_by_agent_name("tab-s8b-2") {
        s2.kill();
    }
    // S8c's backstop: a key that doesn't start with `tab-` has no cell
    // identity, so no brief: typed keys (no_cell_identity), nothing minted.
    let (status3, body3) = spawn("custom-s8c-1");
    assert_eq!(status3, "200 OK", "{body3}");
    let sid3 = serde_json::from_str::<serde_json::Value>(&body3).unwrap()["sessionId"].as_str().unwrap().to_owned();
    let s3 = v2_session_map::lookup_by_agent_name("custom-s8c-1").expect("registered");
    let _ends3 = Ends(vec![s3.clone()]);
    assert!(row(&sid3).is_none(), "no cell identity: nothing minted");
    let line3 = cmdline(s3.child_pid().unwrap());
    assert!(!line3.contains("--harness") && !line3.contains("--rules"), "the vendor's own line: {line3}");
}

/// The LLM sign-in and wallet PTYs build their config from the default,
/// whose pane field is none: never rewritten, by construction.
#[test]
fn the_default_config_is_not_an_agent_launch() {
    assert!(DaemonPtyConfig::default().pane.is_none());
}
