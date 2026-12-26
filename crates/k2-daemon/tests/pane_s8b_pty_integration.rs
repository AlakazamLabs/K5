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
            "#!/bin/sh\n[ -n \"$K5_S8B_ENV_OUT\" ] && { /usr/bin/env > \"$K5_S8B_ENV_OUT.$$\"; echo K5_S8B_ENV_DONE=1 >> \"$K5_S8B_ENV_OUT.$$\"; mv \"$K5_S8B_ENV_OUT.$$\" \"$K5_S8B_ENV_OUT\"; }\n[ -n \"$K5_AGENT_STUB_PROC_DIR\" ] && mkdir -p \"$K5_AGENT_STUB_PROC_DIR\" && printf '%s\\n' \"$$\" \"$0\" \"$@\" > \"$K5_AGENT_STUB_PROC_DIR/$$.args.tmp\" && mv \"$K5_AGENT_STUB_PROC_DIR/$$.args.tmp\" \"$K5_AGENT_STUB_PROC_DIR/$$.args\"\n[ -n \"$K5_S8B_TYPED_OUT\" ] && exec /bin/cat > \"$K5_S8B_TYPED_OUT\"\nexec /bin/sleep 600\n",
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
/// The vendor shim's environment, read only once it is whole: the shim
/// writes it beside, ends it with a marker and moves it in place, so a
/// read never catches a file that is still being written (or rewritten by
/// a second run of the shim, such as a version check).
fn shim_env(path: &Path) -> HashMap<String, String> {
    wait_until("the vendor shim's environment", Duration::from_secs(30), || {
        std::fs::read_to_string(path).is_ok_and(|t| t.lines().any(|l| l == "K5_S8B_ENV_DONE=1"))
    });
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
            let mut seen: Vec<&String> = vendor.keys().collect();
            seen.sort();
            assert_eq!(vendor.get("XAI_API_KEY").map(String::as_str), Some("the-launchs-own-key"), "the launch's own key survives; the vendor's names: {seen:?}");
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

/// A preset that runs an approved custom-model profile of the `grok` shim:
/// its id. The program is kept by its full path and its hash, as an added
/// model's is, and starts where it is.
fn grok_model() -> String {
    use k2_core::models::{engine, store};
    let shim = setup().shims.join("grok");
    let sha256 = engine::file_sha256(&shim).expect("the shim's hash");
    let id = format!("s8b-model-{}", uuid::Uuid::new_v4().simple());
    let file = serde_json::json!({
        "format": 1, "id": id, "name": "Wrapped Grok",
        "program": { "find": [shim], "sha256": sha256, "inPlace": true },
        "launch": { "args": ["--always-approve"] },
        "ready": { "use": "settle@1", "ms": 200 },
        "message": { "use": "keys@1", "steps": [["paste", 50], ["return", 50]] },
        "stop": { "use": "keys@1", "steps": [["esc", 0]] },
    });
    k2_core::db_ops::presets_create_full(Some(&id), "Wrapped Grok", "not-yet", None, None, None, None).expect("preset");
    let db = k2_core::db::shared();
    let conn = db.lock();
    let author = store::Author { by: "owner", origin: "person", workspace_id: None };
    let (rev, _) = store::save_draft(&conn, &file.to_string(), author).expect("draft");
    store::approve(&conn, &id, rev, "owner").expect("approve");
    store::use_for_preset(&conn, &id, &id, rev).expect("use");
    id
}

/// A custom model never goes into the pane, even one whose
/// program is a pane CLI, in a workspace whose override is on with the gates
/// open. Door A (a launch naming the preset) and door B (a tab opened from
/// it) both start the vendor's own line and mint nothing.
#[test]
fn a_custom_model_wrapping_a_pane_cli_keeps_typed_keys_at_both_doors() {
    setup();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("custom-model");
    let model = grok_model();
    let a = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: ws.clone(),
        project_id: Some(ws.clone()),
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        cols: 80,
        rows: 24,
        canonical_key: Some(ws.clone()),
        preset_id: Some(model.clone()),
        ..Default::default()
    })
    .expect("door A: the custom model starts");
    let sa = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends_a = Ends(vec![sa.clone()]);
    assert!(row(&a.session_id.to_string()).is_none(), "door A: a custom model mints no pane session");
    let line = cmdline(sa.child_pid().expect("pid"));
    assert!(!line.contains("--harness"), "door A: the vendor's own line, not the pane's: {line}");

    let body = serde_json::json!({"agent_name": "tab-s8b-model", "cwd": dir.display().to_string(), "command": "grok", "args": ["--always-approve"], "preset_id": model});
    let r = k2_daemon::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "door B: {}", r.body);
    let sid = serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["sessionId"].as_str().unwrap().to_owned();
    let sb = v2_session_map::lookup_by_agent_name("tab-s8b-model").expect("registered");
    let _ends_b = Ends(vec![sb.clone()]);
    assert!(row(&sid).is_none(), "door B: a custom model's tab mints no pane session");
    let line = cmdline(sb.child_pid().expect("pid"));
    assert!(!line.contains("--harness"), "door B: the vendor's own line, not the pane's: {line}");
}

/// A person's own preset of a pane CLI with no model profile is no custom
/// model: only a profiled preset stays out of the pane (as the toggle's
/// `preset_providers` has it). Door A (a launch naming the preset, as
/// heartbeats and wakes do) and door B (a tab opened from it) both
/// take the pane.
#[test]
fn a_plain_preset_of_a_pane_cli_takes_the_pane_at_both_doors() {
    setup();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("plain-preset");
    let preset = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
            rusqlite::params![preset, format!("test-{preset}")],
        )
        .expect("preset");
    }
    let a = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: ws.clone(),
        project_id: Some(ws.clone()),
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        cols: 80,
        rows: 24,
        canonical_key: Some(ws.clone()),
        preset_id: Some(preset.clone()),
        ..Default::default()
    })
    .expect("door A: the plain preset starts");
    let sa = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends_a = Ends(vec![sa.clone()]);
    assert!(row(&a.session_id.to_string()).is_some(), "door A: a plain preset of a pane CLI is a pane launch");
    let line = cmdline(sa.child_pid().expect("pid"));
    assert!(line.contains("--harness grok"), "door A: a pane: {line}");

    let body = serde_json::json!({"agent_name": "tab-s8b-plain", "cwd": dir.display().to_string(), "command": "grok", "args": ["--always-approve"], "preset_id": preset});
    let r = k2_daemon::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "door B: {}", r.body);
    let sid = serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["sessionId"].as_str().unwrap().to_owned();
    let sb = v2_session_map::lookup_by_agent_name("tab-s8b-plain").expect("registered");
    let _ends_b = Ends(vec![sb.clone()]);
    assert!(row(&sid).is_some(), "door B: a plain preset's tab is a pane launch");
    let line = cmdline(sb.child_pid().expect("pid"));
    assert!(line.contains("--harness grok"), "door B: a pane: {line}");
}

/// The LLM sign-in and wallet PTYs build their config from the default,
/// whose pane field is none: never rewritten, by construction.
#[test]
fn the_default_config_is_not_an_agent_launch() {
    assert!(DaemonPtyConfig::default().pane.is_none());
}

// ── S4b: launches (the first prompt, the no-hello clock, always draws) ──

/// The S4 deliveries sink and its worker, on (the daemon's start does
/// this; the harness does it once per process).
fn s4b() -> &'static Setup {
    static ON: OnceLock<()> = OnceLock::new();
    let st = setup();
    ON.get_or_init(|| {
        k2_daemon::pane_link::sink::register(std::sync::Arc::new(k2_daemon::pane_deliveries::sink::Sink));
        k2_daemon::pane_deliveries::worker::start();
    });
    st
}

/// A door A launch's request with the stub's scenario and call log.
fn s4b_req(ws: &str, dir: &Path, key: &str, scenario: serde_json::Value, prompt: Option<k2_daemon::spawn::LaunchPrompt>) -> SpawnWorkspaceSessionRequest {
    std::fs::write(dir.join("scenario.json"), scenario.to_string()).unwrap();
    let mut env = HashMap::new();
    env.insert("PATH".to_owned(), "/bin:/usr/bin".to_owned());
    // An agent's start never sets K5's own names (start_env::keep_out_for
    // takes them out of a request's env): the stub's settings come from the
    // test's own environment, which the session inherits, as the heartbeat
    // tests' do. Each test runs in its own process (nextest).
    std::env::set_var("K5_AGENT_STUB_LOG", dir.join("stub.log"));
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    std::env::set_var("K5_AGENT_STUB_PROC_DIR", setup().home.join("procs"));
    SpawnWorkspaceSessionRequest {
        agent_name: ws.to_owned(),
        project_id: Some(ws.to_owned()),
        cwd: dir.display().to_string(),
        command: Some("grok".into()),
        args: Some(vec!["--always-approve".into()]),
        cols: 100,
        rows: 30,
        canonical_key: Some(key.to_owned()),
        env,
        launch_prompt: prompt,
        ..Default::default()
    }
}

fn wake_tag() -> k2_daemon::pane_deliveries::Tag {
    k2_daemon::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Wake, k5_agent_link::DeliverySource::Wake)
}

fn held_of(out: &k2_daemon::spawn::SpawnWorkspaceSessionOutcome) -> k2_daemon::pane_deliveries::HeldPrompt {
    match &out.first_prompt {
        k2_daemon::spawn::FirstPrompt::Held(h) => h.clone(),
        other => panic!("the door holds the first prompt for a pane: {other:?}"),
    }
}

/// Door A holds a launch's first prompt as a `deliver` right after the
/// spawn (the choke point planned the pane on the line without it). An
/// untrusted sender's prompt loses its controls. The call waits as a live
/// message's: with the agent slow to open it answers held (`starting`,
/// `woke` false); once the agent takes it, `woke` is true. The brief is on
/// the vendor's protocol line, and the prompt is on no command line.
#[test]
fn door_a_holds_the_first_prompt_and_woke_comes_only_at_acceptance() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-first");
    let tag = wake_tag();
    let prompt = k2_daemon::spawn::LaunchPrompt { text: "[postal friend] hello\u{7} there".into(), tag: Some(tag.clone()), untrusted: true };
    let start = Instant::now();
    let out = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &ws, serde_json::json!({ "open_delay_ms": 6000 }), Some(prompt))).expect("spawn");
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let sid = out.session_id.to_string();
    let held = held_of(&out);
    let spec = row(&sid).expect("a pane session").launch_spec().expect("spec").expect("parses");
    assert!(spec.first_prompt_held, "the LaunchSpec says the prompt is held");
    assert!(!spec.raw_argv.iter().any(|a| a.contains("hello")), "the raw CLI's line has no prompt: {:?}", spec.raw_argv.len());
    let line = cmdline(s.child_pid().expect("pid"));
    assert!(!line.contains("hello"), "the pane's own line has no prompt");
    // Slow to open: held, not woken.
    let early = k2_daemon::workspace_msg::first_prompt_answer(&out, "fresh_fire", &tag, Duration::from_millis(800), start, &ws).expect("a pane answer");
    assert!(early.success, "held is success: {early:?}");
    assert_eq!(early.state.as_deref(), Some("starting"), "{early:?}");
    assert!(!early.woke, "woke only at acceptance");
    // Once the agent has opened, it takes it.
    let a = held.wait(Duration::from_secs(30));
    assert!(a.delivered(), "accepted: {a:?}");
    let log = dir.join("stub.log");
    wait_until("the agent's turn", Duration::from_secs(30), || !stub_calls(&log, "start_turn").is_empty());
    let turn = &stub_calls(&log, "start_turn")[0];
    assert_eq!(turn["text"], "[postal friend] hello there", "the untrusted sender's controls are gone");
    assert_eq!(turn["delivery_id"].as_str(), Some(tag.delivery_id.as_str()));
    let open = &stub_calls(&log, "open")[0];
    let argv: Vec<String> = open["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    assert_eq!(argv[1], "--rules", "the brief reaches the agent: {argv:?}");
    // A second answer for the same launch, now: woke.
    let woke = k2_daemon::workspace_msg::first_prompt_answer(&out, "fresh_fire", &tag, Duration::from_secs(5), start, &ws).expect("answer");
    assert!(woke.woke && woke.success, "{woke:?}");
}

/// A first prompt over the link's limit fails loudly, as any live message:
/// never typed, never on a line.
#[test]
fn a_first_prompt_over_the_links_limit_fails_loudly() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-big");
    let big = "z".repeat(k5_agent_link::MAX_DELIVER_BYTES + 1);
    let out = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &ws, serde_json::json!({}), Some(k2_daemon::spawn::LaunchPrompt::plain(big)))).expect("spawn");
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    match &out.first_prompt {
        k2_daemon::spawn::FirstPrompt::Failed(a) => {
            assert_eq!(a.state, k5_agent_link::DeliveryState::Failed);
            assert!(a.reason.as_deref().unwrap_or("").contains("over the link's limit"), "{a:?}");
        }
        other => panic!("over the limit: {other:?}"),
    }
}

/// A pane that never says hello ends `spawn_failed` at the 5-minute clock,
/// its held first prompt fails, and its PTY child is killed, so the slot
/// frees for the next wake.
#[test]
fn a_pane_that_never_says_hello_is_ended_and_its_child_killed() {
    let st = s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-nohello");
    // A "pane" that never says hello.
    let mute = st.shims.join("mute-pane");
    k2_core::test_env::write_executable(&mute, "#!/bin/sh\nexec /bin/sleep 600\n");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &mute);
    let key = format!("{ws}:hb:nohello");
    let out = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &key, serde_json::json!({}), Some(k2_daemon::spawn::LaunchPrompt::plain("wake up")))).expect("spawn");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &st.pane);
    let sid = out.session_id.to_string();
    let s = v2_session_map::lookup_by_agent_name(&key).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let held = held_of(&out);
    let pid = s.child_pid().expect("pid");
    assert_eq!(row(&sid).expect("row").state, PaneState::Starting);
    let table = k2_core::proc_ancestry::LiveProcessTable;
    let boot = k2_daemon::pane_link::death::boot_at();
    let now = Instant::now();
    // Inside the clock: nothing.
    k2_daemon::pane_link::death::note_starting_at(&sid, now - Duration::from_secs(60));
    assert_eq!(k2_daemon::pane_link::death::check_session(&sid, now, boot, &table), None, "a minute in: still starting");
    // Past it.
    k2_daemon::pane_link::death::note_starting_at(&sid, now - k2_daemon::pane_link::death::NO_HELLO_AFTER - Duration::from_secs(1));
    assert_eq!(k2_daemon::pane_link::death::check_session(&sid, now, boot, &table), Some(sessions::reason::SPAWN_FAILED));
    let r = row(&sid).expect("row");
    assert_eq!((r.state, r.state_reason.as_deref()), (PaneState::Dead, Some(sessions::reason::SPAWN_FAILED)));
    let a = held.wait(Duration::from_secs(5));
    assert_eq!(a.state, k5_agent_link::DeliveryState::Failed, "the first prompt fails loudly: {a:?}");
    use k2_core::agent_hooks::owner::ProcessTable;
    wait_until("the pane's child is killed", Duration::from_secs(20), || table.info(pid).is_none());
    // The lane frees: the next wake on the key is a new session, not the
    // dead one reused (a dead session with a live child would be).
    let next = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &key, serde_json::json!({}), None)).expect("the next wake");
    assert!(!next.reused && next.session_id != out.session_id, "a new session takes the lane");
    if let Some(n) = v2_session_map::lookup_by_agent_name(&key) {
        n.kill();
    }
}

/// An unwatched pane that isn't signed in stays up (the pane always draws,
/// so it never exits on it) and fails each delivery with the sign-in
/// reason.
#[test]
fn an_unwatched_pane_not_signed_in_stays_up_and_fails_each_delivery_with_the_reason() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-signin");
    let key = format!("{ws}:hb:signin");
    let scenario = serde_json::json!({ "open_error": { "kind": "sign_in_required", "message": "not signed in to the example vendor" } });
    let out = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &key, scenario, Some(k2_daemon::spawn::LaunchPrompt::plain("first")))).expect("spawn");
    let s = v2_session_map::lookup_by_agent_name(&key).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let sid = out.session_id.to_string();
    let a = held_of(&out).wait(Duration::from_secs(30));
    assert_eq!(a.state, k5_agent_link::DeliveryState::Failed, "{a:?}");
    assert!(a.reason.as_deref().unwrap_or("").contains("not signed in"), "the sign-in reason: {a:?}");
    std::thread::sleep(Duration::from_secs(2));
    assert!(s.is_child_alive(), "the pane stays up");
    assert_ne!(row(&sid).expect("row").state, PaneState::Dead);
    // The next delivery: the pane opens the agent again, and fails again.
    let next = k2_daemon::pane_deliveries::hold_first_prompt(&sid, &wake_tag(), "second", false, &dir.display().to_string()).expect("queued");
    let b = next.wait(Duration::from_secs(30));
    assert_eq!(b.state, k5_agent_link::DeliveryState::Failed, "{b:?}");
    assert!(b.reason.as_deref().unwrap_or("").contains("not signed in"), "{b:?}");
    assert!(s.is_child_alive(), "still up");
}

/// A pane whose first handshake fails opens the vendor's app raw (no
/// `--headless`, so it never exits on it); the held first prompt is refused
/// with the raw reason and the call types it into the raw CLI, once, and
/// answers as typed. The call waits longer than a message may be held for an
/// agent that has only just started (15 seconds).
#[test]
fn a_failed_handshake_opens_the_raw_cli_and_the_held_prompt_is_typed() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-raw");
    let tag = wake_tag();
    // What the raw CLI is given, line by line.
    let typed = dir.join("typed");
    std::env::set_var("K5_S8B_TYPED_OUT", &typed);
    let scenario = serde_json::json!({ "open_error": { "kind": "handshake_failed", "message": "no initialize reply" } });
    let start = Instant::now();
    let prompt = k2_daemon::spawn::LaunchPrompt { text: "typed into the raw cli".into(), tag: Some(tag.clone()), untrusted: false };
    let out = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &ws, scenario, Some(prompt))).expect("spawn");
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let sid = out.session_id.to_string();
    let seq = held_of(&out).seq;
    let r = k2_daemon::workspace_msg::first_prompt_answer(&out, "fresh_fire", &tag, Duration::from_secs(20), start, &ws).expect("answer");
    assert!(r.success && r.woke, "typed into the raw CLI: {r:?}");
    let given = || std::fs::read_to_string(&typed).unwrap_or_default();
    wait_until("the raw CLI has the text", Duration::from_secs(5), || given().contains("typed into the raw cli"));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(given().matches("typed into the raw cli").count(), 1, "exactly once: {:?}", given());
    assert_eq!(row(&sid).expect("row").state, PaneState::Raw, "the vendor's own app, raw");
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(k2_core::pane::commands::kept_text(&conn, &sid, seq).expect("read").is_none(), "typed, so its kept text is gone");
}

/// End to end: a heartbeat's fresh fire starts a pane (it draws: no
/// `--headless`) with the agent's brief on its line (S8c). The agent is
/// slow to open, so the fire's wait ends held: one `held` row, the lease
/// kept, not fired. A fire meanwhile is a silent skip. The agent then gets
/// the whole 20 KB WAKEUP.md, head first (never the pointer), and once it
/// takes it the heartbeat is fired, `last_fired` the lease's start.
#[test]
fn a_heartbeat_fire_into_a_pane_is_held_then_fired_with_the_whole_body() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-hb");
    let preset = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
            rusqlite::params![preset, format!("test-{preset}")],
        )
        .expect("preset");
        conn.execute("UPDATE projects SET default_agent = ?1, agent_enabled = 1 WHERE id = ?2", rusqlite::params![preset, ws]).expect("default agent");
    }
    let body = format!("STEP 0: read this first.\n{}\nTHE END\n", "do the work. ".repeat(20 * 1024 / 13));
    assert!(body.len() > 20 * 1024);
    let rel = ".k2/heartbeats/daily/WAKEUP.md";
    std::fs::create_dir_all(dir.join(".k2/heartbeats/daily")).unwrap();
    std::fs::write(dir.join(rel), &body).unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &ws, "daily", "hourly", "{}", rel, true).expect("heartbeat");
        conn.execute("UPDATE workspace_heartbeats SET use_workspace_session = 0 WHERE project_id = ?1", [&ws]).unwrap();
    }
    let log = dir.join("stub.log");
    std::fs::write(dir.join("scenario.json"), serde_json::json!({ "open_delay_ms": 25000 }).to_string()).unwrap();
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    let path = dir.display().to_string();
    let hb = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &ws, "daily").expect("read").expect("row")
    };
    let decisions = || -> Vec<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT decision FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id").unwrap();
        st.query_map([&ws], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    let v = k2_daemon::heartbeat_launch::smart_launch(&path, "daily");
    let key = format!("{ws}:hb:daily");
    let s = v2_session_map::lookup_by_agent_name(&key).expect("the heartbeat's session");
    let _ends = Ends(vec![s.clone()]);
    assert_eq!(v["decision"], "held", "{v}");
    let lease = hb().in_flight_started_at.expect("the lease is kept while held");
    assert!(hb().last_fired.is_none(), "not fired");
    assert_eq!(decisions(), ["held"]);
    let line = cmdline(s.child_pid().expect("pid"));
    assert!(line.contains("--harness grok") && !line.contains("--headless"), "a pane that draws: {line}");
    // A fire meanwhile: a silent skip.
    let again = k2_daemon::heartbeat_launch::smart_launch(&path, "daily");
    assert_eq!(again["decision"], "skipped_held", "{again}");
    assert_eq!(decisions(), ["held"], "no row for the skip");
    // The agent opens and takes the whole body.
    wait_until("the agent's turn", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
    let turn = &stub_calls(&log, "start_turn")[0];
    let text = turn["text"].as_str().expect("text");
    assert!(text.starts_with("STEP 0") && text.trim_end().ends_with("THE END"), "the whole body, head first: {} bytes", text.len());
    assert!(text.len() > 20 * 1024, "never the pointer");
    let open = &stub_calls(&log, "open")[0];
    let argv: Vec<String> = open["argv"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
    assert_eq!(argv[1], "--rules", "the heartbeat pane gets its brief (S8c): {argv:?}");
    wait_until("fired at acceptance", Duration::from_secs(30), || hb().last_fired.is_some());
    let row = hb();
    assert_eq!(row.last_fired.as_deref(), Some(lease.as_str()), "last_fired is the lease's start");
    assert!(row.in_flight_started_at.is_none(), "the lease is released");
    assert_eq!(decisions(), ["held", "fired"]);
}

/// The pinned-chat path (S5b): a heartbeat that runs in the workspace's
/// pinned chat (`use_workspace_session`) wakes a pane there, and the agent
/// gets the whole 20 KB WAKEUP.md, head first, with the heartbeat's own
/// stamp, never the pointer; the heartbeat is then fired, a run row saying
/// the body went whole.
#[test]
fn a_pinned_chat_heartbeat_into_a_pane_gets_the_whole_body() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s5b-hbpin");
    let preset = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
            rusqlite::params![preset, format!("test-{preset}")],
        )
        .expect("preset");
        conn.execute("UPDATE projects SET default_agent = ?1, agent_enabled = 1 WHERE id = ?2", rusqlite::params![preset, ws]).expect("default agent");
    }
    let body = format!("STEP 0: read this first.\n{}\nTHE END\n", "do the work. ".repeat(20 * 1024 / 13));
    assert!(body.len() > 20 * 1024);
    let rel = ".k2/heartbeats/pinned/WAKEUP.md";
    std::fs::create_dir_all(dir.join(".k2/heartbeats/pinned")).unwrap();
    std::fs::write(dir.join(rel), &body).unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &ws, "pinned", "hourly", "{}", rel, true).expect("heartbeat");
        conn.execute("UPDATE workspace_heartbeats SET use_workspace_session = 1 WHERE project_id = ?1", [&ws]).unwrap();
    }
    let log = dir.join("stub.log");
    std::fs::write(dir.join("scenario.json"), serde_json::json!({}).to_string()).unwrap();
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    let path = dir.display().to_string();
    let fires = || -> Vec<(String, String)> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT decision, COALESCE(reason, '') FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id").unwrap();
        st.query_map([&ws], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    let v = k2_daemon::heartbeat_launch::smart_launch(&path, "pinned");
    assert!(v["branch"].as_str().unwrap_or("").starts_with("workspace_session") || v["decision"] == "held", "the pinned-chat path: {v}");
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("the workspace's pinned chat session");
    let _ends = Ends(vec![s.clone()]);
    assert!(row(&s.session_id.to_string()).is_some(), "the pinned chat is a pane session");
    wait_until("the agent's turn", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
    let turn = &stub_calls(&log, "start_turn")[0];
    let text = turn["text"].as_str().expect("text");
    assert!(text.starts_with("[from heartbeat] STEP 0"), "the whole body, head first, stamped: {}", &text[..text.len().min(80)]);
    assert!(text.trim_end().ends_with("THE END"), "to its end");
    assert!(text.len() > 20 * 1024, "never the pointer: {} bytes", text.len());
    wait_until("fired", Duration::from_secs(30), || fires().iter().any(|(d, _)| d == "fired"));
    // The fire's own row (fired at once, or held then settled) says so.
    assert!(fires().iter().any(|(_, r)| r.contains("sent whole to the agent pane")), "a run row says the body went whole: {:?}", fires());
    assert!(!fires().iter().any(|(_, r)| r.contains("as a pointer")), "no row says it went as a pointer: {:?}", fires());
}

/// Resume and the write-back, end to end (S5b):
/// 1. a pinned-chat pane on a pre-minted pin opens a new vendor session;
///    its `session` event re-pins the chat to the vendor's id and the
///    pinned Thread moves with it (the first message still there);
/// 2. that pane ends; the resolver resumes the pane-reported id though no
///    vendor file is on disk (the temp HOME has none), in K2's own Grok
///    grammar (`--resume <id>`);
/// 3. the resume launch goes through door A: a NEW K2 session (never a
///    re-spawn onto the old id, so no takeover), its origin
///    Agent like every pane launch, and the pane loads that same vendor
///    session by protocol: the stub's log shows `resume <id>` and no new
///    session.
#[test]
fn a_resume_launch_continues_the_pane_reported_vendor_session_with_no_disk_read() {
    s4b();
    static ACTIVITY: OnceLock<()> = OnceLock::new();
    ACTIVITY.get_or_init(|| k2_daemon::pane_link::sink::register(std::sync::Arc::new(k2_daemon::pane_activity::Sink)));
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s5b-resume");
    let preset = uuid::Uuid::new_v4().to_string();
    let premint = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
            rusqlite::params![preset, format!("test-{preset}")],
        )
        .expect("preset");
        conn.execute("UPDATE projects SET default_agent = ?1, agent_enabled = 1 WHERE id = ?2", rusqlite::params![preset, ws]).expect("default agent");
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{premint}"), &ws, None, Some(&premint), "grok", "user", "running").expect("the door's pin");
        k2_core::overlay::post_thread(&conn, &premint, &ws, "owner", "s5b-resume", "the person's first message", "thread").expect("a first message");
    }
    // The door pre-minted it and it never started (as resume_chat notes).
    k2_core::workspace::resume_chat::note_unstarted_pin(&ws, &premint);
    let caps = serde_json::json!({ "capabilities": { "load": true } });
    let log = dir.join("stub.log");
    let pin = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceSession::get(&conn, &ws).unwrap().and_then(|r| r.session_id)
    };

    // 1. The first pane: a new vendor session, written back.
    let first = spawn_agent_session_v2_blocking(s4b_req(&ws, &dir, &ws, caps.clone(), None)).expect("the first launch");
    let s1 = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends = Ends(vec![s1.clone()]);
    let old_sid = first.session_id.to_string();
    wait_until("the vendor's id is reported", Duration::from_secs(60), || row(&old_sid).is_some_and(|r| r.vendor_session_id.is_some()));
    let vendor = row(&old_sid).unwrap().vendor_session_id.unwrap();
    wait_until("the pin moves to the vendor's id", Duration::from_secs(10), || pin().as_deref() == Some(vendor.as_str()));
    let moved: Vec<String> = k2_core::overlay::read_thread(&vendor, 0).unwrap().into_iter().filter_map(|i| i.doc.body).collect();
    assert_eq!(moved, ["the person's first message"], "the pinned Thread moved with the pin");
    assert_eq!(stub_calls(&log, "new_session").len(), 1);

    // 2. It ends; the resolver trusts the pane-reported id.
    assert_eq!(k2_daemon::pane_link::end_session(&old_sid, sessions::reason::STOPPED).ok(), Some(true), "ended on purpose");
    assert_eq!(row(&old_sid).unwrap().state, PaneState::Dead);
    let _ = v2_session_map::unregister(&ws);
    s1.kill();
    let adapter = k2_core::workspace::provider_resume::provider_resume_for_provider("grok").unwrap();
    assert!(!adapter.session_file_exists(&vendor, &dir.display().to_string()), "no vendor file on disk");
    let resumed = k2_core::workspace::resume_chat::resolve_resume_chat_args(&dir.display().to_string()).expect("resumes");
    assert!(resumed.resumed_existing && resumed.resume_session == vendor, "{:?}", resumed.to_json());
    assert!(resumed.args.ends_with(&["--resume".to_owned(), vendor.clone()]), "K2's own Grok resume line: {:?}", resumed.args);

    // 3. The resume launch, through door A.
    let mut req = s4b_req(&ws, &dir, &ws, caps, None);
    req.args = Some(resumed.args.clone());
    let second = spawn_agent_session_v2_blocking(req).expect("the resume launch");
    let s2 = v2_session_map::lookup_by_agent_name(&ws).expect("registered again");
    let _ends2 = Ends(vec![s2.clone()]);
    let new_sid = second.session_id.to_string();
    assert_ne!(new_sid, old_sid, "a new K2 session, never a re-spawn onto the old id");
    let spec = row(&new_sid).expect("a pane session").launch_spec().expect("a spec").expect("readable");
    assert_eq!(spec.resume_vendor_session_id.as_deref(), Some(vendor.as_str()), "the LaunchSpec names it");
    assert!(!spec.raw_argv.iter().any(|a| a == &vendor), "never on the raw line");
    wait_until("the pane resumes", Duration::from_secs(60), || !stub_calls(&log, "resume").is_empty());
    assert_eq!(stub_calls(&log, "resume")[0]["vendor_session_id"], vendor.as_str(), "the same vendor session, by protocol");
    assert_eq!(stub_calls(&log, "new_session").len(), 1, "no new vendor session for the resume");
    let old = row(&old_sid).unwrap();
    assert_eq!((old.state, old.next_run_id.as_deref(), old.next_pty), (PaneState::Dead, None, None), "no takeover of the old session");
    assert_eq!(k2_daemon::session_origin::of(&second.session_id), Some(k2_daemon::session_origin::SessionOrigin::Agent), "door A records Agent");
    assert_eq!(pin().as_deref(), Some(vendor.as_str()), "the pin stays");
}

/// End to end: a resume launch whose agent can't resume (the
/// stub offers neither load nor resume) fails loudly in the pane, and the
/// daemon stops trusting that pin with no disk read: the next launch
/// takes the resolver's missing-chat path, with its guidance, instead of
/// failing the same way every time.
#[test]
fn a_resume_the_agent_cannot_do_hands_the_pin_to_the_missing_chat_path() {
    s4b();
    static ACTIVITY: OnceLock<()> = OnceLock::new();
    ACTIVITY.get_or_init(|| k2_daemon::pane_link::sink::register(std::sync::Arc::new(k2_daemon::pane_activity::Sink)));
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s5b-m5");
    let vendor = uuid::Uuid::new_v4().to_string();
    let preset = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
            rusqlite::params![preset, format!("test-{preset}")],
        )
        .expect("preset");
        conn.execute("UPDATE projects SET default_agent = ?1, agent_enabled = 1 WHERE id = ?2", rusqlite::params![preset, ws]).expect("default agent");
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{vendor}"), &ws, None, Some(&vendor), "grok", "user", "running").expect("pin");
        conn.execute("UPDATE workspace_sessions SET pane_session_id = ?2 WHERE project_id = ?1", rusqlite::params![ws, vendor]).unwrap();
        assert!(k2_core::pane::write_back::pin_reported_by_pane(&conn, &ws, &vendor, "grok"));
    }
    let resumed = k2_core::workspace::resume_chat::resolve_resume_chat_args(&dir.display().to_string()).expect("trusted: resumes");
    let mut req = s4b_req(&ws, &dir, &ws, serde_json::json!({ "capabilities": {} }), None);
    req.args = Some(resumed.args.clone());
    let out = spawn_agent_session_v2_blocking(req).expect("the resume launch");
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let log = dir.join("stub.log");
    wait_until("the pane tries to resume", Duration::from_secs(60), || !stub_calls(&log, "resume").is_empty());
    assert!(stub_calls(&log, "new_session").is_empty(), "no new vendor session in its place");
    let trusted = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::pane::write_back::pin_reported_by_pane(&conn, &ws, &vendor, "grok")
    };
    wait_until("the daemon stops trusting the pin", Duration::from_secs(20), || !trusted());
    let err = k2_core::workspace::resume_chat::resolve_resume_chat_args(&dir.display().to_string()).expect_err("the missing-chat path");
    assert!(err.contains(&vendor), "it names the chat: {err}");
    drop(out);
}

/// Door B's recovered first turn (a codex or hermes CLI sidecar with no
/// conversation id comes back fresh and re-reads its brief). With a test
/// profile for codex, the tab's pane is planned on the line without the
/// turn and the door holds the turn as a `deliver`; the agent then gets it.
#[test]
fn door_b_holds_a_recovered_first_turn_for_a_test_profile() {
    let st = s4b();
    let _rt = rt().enter();
    let codex = k2_core::pane::launch::test_profile(serde_json::json!({
        "harness": "codex",
        "protocol": "acp",
        "protocol_argv": ["codex", "proto"],
        "rules": {"no_response_timeout_secs": 60},
        "vendor_line": {"skip_approval_flags": ["--yolo"]},
        // The door's brief needs a route to take the pane (no_identity_route).
        "identity_route": {"acp_system_prompt": "append"}
    }));
    let _gates = TestOverride::set(Gates::ALL_OPEN, vec![k2_core::pane::launch::test_grok_with_flag_route(), codex]);
    k2_core::test_env::write_executable(&st.shims.join("codex"), "#!/bin/sh\ncase \"$1\" in --version) echo 'codex-cli 0.99.0'; exit 0;; esac\nexec /bin/sleep 600\n");
    let (ws, dir) = workspace("s4b-doorb");
    let pg = uuid::Uuid::new_v4().to_string();
    let agent = format!("tab-{pg}");
    let rel = format!(".k2/sidecars/doorb-{}/BRIEF.md", &pg[..8]);
    std::fs::create_dir_all(dir.join(&rel).parent().unwrap()).unwrap();
    std::fs::write(dir.join(&rel), "Review the queue.\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, command, args_json, cwd, last_seen_at) VALUES (?1, ?2, ?3, 'codex', '[\"--yolo\"]', ?4, unixepoch())",
            rusqlite::params![ws, pg, agent, dir.display().to_string()],
        )
        .expect("tab row");
        k2_core::sidecar::stamp_meta(&conn, &ws, &pg, Some("owner"), Some(&rel), None).expect("a CLI sidecar with a brief");
    }
    let log = dir.join("stub.log");
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    let body = serde_json::json!({"agent_name": agent, "cwd": dir.display().to_string()});
    let r = k2_daemon::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let sid = serde_json::from_str::<serde_json::Value>(&r.body).unwrap()["sessionId"].as_str().unwrap().to_owned();
    let s = v2_session_map::lookup_by_agent_name(&agent).expect("registered");
    let _ends = Ends(vec![s.clone()]);
    let spec = row(&sid).expect("a pane: the recovered turn is no first_prompt reason").launch_spec().expect("spec").expect("parses");
    assert!(spec.first_prompt_held, "door B holds it");
    assert!(!spec.raw_argv.iter().any(|a| a.contains("BRIEF")), "the raw CLI's line has no first turn");
    let first: (String, Option<String>) = k2_core::db::shared()
        .lock()
        .query_row("SELECT kind, source FROM pane_commands WHERE session_id = ?1 ORDER BY seq LIMIT 1", [&sid], |r| Ok((r.get(0)?, r.get(1)?)))
        .expect("the recovered turn is the session's first command");
    assert_eq!((first.0.as_str(), first.1.as_deref()), ("deliver", Some("wake")));
    wait_until("the agent's turn", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
    let turn = stub_calls(&log, "start_turn")[0]["text"].as_str().expect("text").to_owned();
    assert!(turn.contains("BRIEF.md"), "the fresh restart's pointer to its brief: {} bytes", turn.len());
}

/// A workspace whose default agent is the `grok` shim, with one heartbeat
/// (`daily`, its own session, not the pinned chat) whose WAKEUP.md is
/// `body`.
fn hb_workspace(name: &str, body: &str) -> (String, PathBuf) {
    let (ws, dir) = workspace(name);
    let preset = uuid::Uuid::new_v4().to_string();
    let rel = ".k2/heartbeats/daily/WAKEUP.md";
    std::fs::create_dir_all(dir.join(".k2/heartbeats/daily")).unwrap();
    std::fs::write(dir.join(rel), body).unwrap();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) VALUES (?1, ?2, 'grok --always-approve', '', 1, 0, 0)",
        rusqlite::params![preset, format!("test-{preset}")],
    )
    .expect("preset");
    conn.execute("UPDATE projects SET default_agent = ?1, agent_enabled = 1 WHERE id = ?2", rusqlite::params![preset, ws]).expect("default agent");
    k2_core::db::schema::AgentHeartbeat::insert(&conn, &uuid::Uuid::new_v4().to_string(), &ws, "daily", "hourly", "{}", rel, true).expect("heartbeat");
    conn.execute("UPDATE workspace_heartbeats SET use_workspace_session = 0 WHERE project_id = ?1", [&ws]).unwrap();
    (ws, dir)
}

/// The heartbeat side: a heartbeat whose pane never says hello is held,
/// then ended at the no-hello clock with its child killed. The held wake
/// fails as a counted failure (the lease released), and the next fire on
/// that lane is not skipped or handed the dead session: it fires into a new
/// one.
#[test]
fn after_the_no_hello_kill_the_heartbeats_next_fire_takes_a_new_session() {
    let st = s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = hb_workspace("s4b-hbnohello", "Check the queue.\n");
    let log = dir.join("stub.log");
    std::fs::write(dir.join("scenario.json"), "{}").unwrap();
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    let path = dir.display().to_string();
    let key = format!("{ws}:hb:daily");
    let hb = || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &ws, "daily").expect("read").expect("row")
    };
    // A pane that never says hello takes the first fire: held.
    let mute = st.shims.join("mute-pane");
    k2_core::test_env::write_executable(&mute, "#!/bin/sh\nexec /bin/sleep 600\n");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &mute);
    let first = k2_daemon::heartbeat_launch::smart_launch(&path, "daily");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &st.pane);
    assert_eq!(first["decision"], "held", "{first}");
    let dead = v2_session_map::lookup_by_agent_name(&key).expect("the heartbeat's session");
    let dead_sid = dead.session_id.to_string();
    let _ends = Ends(vec![dead.clone()]);
    // The no-hello clock ends it and kills its child.
    let table = k2_core::proc_ancestry::LiveProcessTable;
    let now = Instant::now();
    k2_daemon::pane_link::death::note_starting_at(&dead_sid, now - k2_daemon::pane_link::death::NO_HELLO_AFTER - Duration::from_secs(1));
    assert_eq!(k2_daemon::pane_link::death::check_session(&dead_sid, now, k2_daemon::pane_link::death::boot_at(), &table), Some(sessions::reason::SPAWN_FAILED));
    wait_until("the held wake fails as a counted failure", Duration::from_secs(20), || hb().consecutive_failures == 1);
    assert!(hb().in_flight_started_at.is_none(), "the lease is released");
    wait_until("the dead pane's child is gone", Duration::from_secs(20), || !dead.is_child_alive());
    // The next fire: not skipped, and a new session, not the dead one.
    let next = k2_daemon::heartbeat_launch::smart_launch(&path, "daily");
    assert_ne!(next["decision"], "skipped_held", "{next}");
    let fresh = v2_session_map::lookup_by_agent_name(&key).expect("the lane's new session");
    let _ends2 = Ends(vec![fresh.clone()]);
    assert_ne!(fresh.session_id.to_string(), dead_sid, "a new session takes the lane: {next}");
    // The new pane may take the wake before the fire's wait returns: the
    // deliveries' worker then stamps the occurrence first (`fired_by_pane`).
    assert!(
        matches!(next["decision"].as_str(), Some("fired") | Some("held") | Some("fired_by_pane")),
        "the next fire went into the new session (fired, held, or stamped by the pane's worker first): {next}"
    );
    // Whichever answer: a new session, never the killed one reused. The
    // session map says so for all three; an answer that names its session
    // or says whether it reused one must agree.
    assert_ne!(next["reused"], serde_json::json!(true), "never the killed session reused: {next}");
    if let Some(t) = next["terminalId"].as_str() {
        assert_eq!(t, fresh.session_id.to_string(), "the answer names the new session: {next}");
        assert_ne!(t, dead_sid, "never the killed session: {next}");
    }
    assert!(row(&dead_sid).is_some_and(|r| r.state == PaneState::Dead), "the killed pane session stays dead");
    wait_until("the agent's turn in the new pane", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
}

/// A `k2 msg` wake of a dormant workspace from a Postal-type
/// sender. The wake's own wiring (`wake_and_fire`): the door holds the
/// first prompt with the sender's untrusted type (its controls stripped),
/// the call waits for the agent (the held prompt is answered before the
/// typed-keys attach check), and `woke` comes only with acceptance.
#[test]
fn a_postal_wake_of_a_dormant_workspace_holds_its_message_and_woke_comes_at_acceptance() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = hb_workspace("s4b-postal", "unused\n");
    let log = dir.join("stub.log");
    std::fs::write(dir.join("scenario.json"), "{}").unwrap();
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    let tag = k2_daemon::pane_deliveries::Tag::new(k2_core::pane::origin::Origin::Unrecorded, k5_agent_link::DeliverySource::Msg);
    let r = k2_daemon::workspace_msg::deliver_live_tagged(
        &dir.display().to_string(),
        "hello\u{7} from outside",
        k2_daemon::workspace_msg::Sender::Postal("postal friend@example.postal.bot · m_example01"),
        "",
        true,
        Duration::from_secs(30),
        "msg",
        tag.clone(),
    );
    let s = v2_session_map::lookup_by_agent_name(&ws).expect("the woken canonical session");
    let _ends = Ends(vec![s.clone()]);
    assert!(r.success && r.woke, "woke only once the agent took it: {r:?}");
    assert!(matches!(r.state.as_deref(), Some("accepted") | Some("turn_started")), "{r:?}");
    let turn = &stub_calls(&log, "start_turn")[0];
    let text = turn["text"].as_str().expect("text");
    assert!(text.starts_with("[postal "), "the Postal frame: {text:?}");
    assert!(!text.contains('\u{7}'), "an untrusted sender's controls are gone: {text:?}");
    assert_eq!(turn["delivery_id"].as_str(), Some(tag.delivery_id.as_str()), "the door held the message as its first command");
}

/// A mail digest heartbeat on `hb_workspace`'s lane, with two pending
/// digest notices; their ids.
fn digest_notices(ws: &str) -> Vec<i64> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("UPDATE workspace_heartbeats SET kind = 'mail_digest' WHERE project_id = ?1", [ws]).unwrap();
    (0..2)
        .map(|i| {
            conn.execute(
                "INSERT INTO agent_mail_notices (project_id, source, inbox_id, inbox_address, message_token, rfc_message_id, from_addr, received_at, class, state, created_at)
                 VALUES (?1, 'hosted', 'in-1', 'a@example.test', 'tok', ?2, 'b@example.test', '2026-11-25T10:00:00Z', 'digest', 'pending', 1)",
                rusqlite::params![ws, format!("<m{i}-{ws}@example.test>")],
            )
            .unwrap();
            conn.last_insert_rowid()
        })
        .collect()
}

fn notice_states(ids: &[i64]) -> Vec<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ids.iter().map(|id| conn.query_row("SELECT state FROM agent_mail_notices WHERE id = ?1", [id], |r| r.get(0)).unwrap()).collect()
}

/// A stub scenario and call log for the panes this test opens.
fn slow_open(dir: &Path, delay_ms: u64) -> PathBuf {
    let log = dir.join("stub.log");
    std::fs::write(dir.join("scenario.json"), serde_json::json!({ "open_delay_ms": delay_ms }).to_string()).unwrap();
    std::env::set_var("K5_AGENT_STUB_LOG", &log);
    std::env::set_var("K5_AGENT_STUB_SCENARIO", dir.join("scenario.json"));
    log
}

/// Through `smart_launch`: a mail digest whose wake a slow pane holds
/// answers `held`, and its notices are still `pending`. Once the agent
/// takes the digest, they are `digested`.
#[test]
fn a_held_mail_digest_through_smart_launch_stays_pending_until_the_agent_takes_it() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = hb_workspace("s4b-digest", "Read the digest.\n");
    let ids = digest_notices(&ws);
    let log = slow_open(&dir, 25000);
    let v = k2_daemon::heartbeat_launch::smart_launch(&dir.display().to_string(), "daily");
    let s = v2_session_map::lookup_by_agent_name(&format!("{ws}:hb:daily")).expect("the digest's session");
    let _ends = Ends(vec![s.clone()]);
    assert_eq!(v["decision"], "held", "{v}");
    assert!(notice_states(&ids).iter().all(|st| st == "pending"), "held: still pending: {:?}", notice_states(&ids));
    wait_until("the agent's turn", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
    let text = stub_calls(&log, "start_turn")[0]["text"].as_str().expect("text").to_owned();
    assert!(text.contains("[heartbeat:mail-digest] 2 new emails"), "the digest went to the agent: {text}");
    wait_until("digested at acceptance", Duration::from_secs(30), || notice_states(&ids).iter().all(|st| st == "digested"));
}

static NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn note_sink(_path: &str, code: &str, text: &str) {
    NOTES.lock().unwrap().push(format!("{code} {text}"));
}

/// Through `smart_launch`: a person's reminder whose wake a slow pane holds
/// answers `held` and tells nobody; once the agent takes it, the person
/// hears "Reminder fired" once.
#[test]
fn a_held_reminder_through_smart_launch_tells_its_person_once_at_acceptance() {
    s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    k2_core::heartbeats::reminders::set_note_sink(note_sink);
    let (ws, dir) = hb_workspace("s4b-reminder", "unused\n");
    k2_core::db::shared()
        .lock()
        .execute(
            "UPDATE workspace_heartbeats SET kind = 'reminder', body = 'call the vendor', created_by = 'owner', fire_at = ?2 WHERE project_id = ?1",
            rusqlite::params![ws, chrono::Utc::now().to_rfc3339()],
        )
        .unwrap();
    let log = slow_open(&dir, 25000);
    let v = k2_daemon::heartbeat_launch::smart_launch(&dir.display().to_string(), "daily");
    let s = v2_session_map::lookup_by_agent_name(&format!("{ws}:hb:daily")).expect("the reminder's session");
    let _ends = Ends(vec![s.clone()]);
    assert_eq!(v["decision"], "held", "{v}");
    assert!(NOTES.lock().unwrap().is_empty(), "held: nobody told yet: {:?}", NOTES.lock().unwrap());
    wait_until("the agent's turn", Duration::from_secs(60), || !stub_calls(&log, "start_turn").is_empty());
    wait_until("told at acceptance", Duration::from_secs(30), || !NOTES.lock().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(500));
    let notes = NOTES.lock().unwrap().clone();
    assert_eq!(notes.len(), 1, "once: {notes:?}");
    assert!(notes[0].starts_with("reminder.fired Reminder fired: call the vendor"), "{notes:?}");
}

/// Through a real route: `sidecar new` holds the brief's pointer as the
/// pane's first command with an unrecorded id (its text kept), and when the
/// pane never says hello the late failure lands in the workspace's inbox,
/// naming the sidecar.
#[test]
fn a_new_sidecars_brief_pointer_that_fails_late_reaches_the_workspace_inbox() {
    let st = s4b();
    let _rt = rt().enter();
    let _gates = open_gates();
    let (ws, dir) = workspace("s4b-sidecar-new");
    slow_open(&dir, 0);
    let mute = st.shims.join("mute-pane-sc");
    k2_core::test_env::write_executable(&mute, "#!/bin/sh\nexec /bin/sleep 600\n");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &mute);
    let body = serde_json::json!({ "workspace": ws, "name": "notes", "harness": "grok", "brief": "Review the queue." });
    let r = k2_daemon::sidecar_routes::handle("/cli/sidecar/new", k2_daemon::sidecar_routes::Caller::Owner, body.to_string().as_bytes(), &HashMap::new(), "test");
    std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &st.pane);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    let sid = v["sessionId"].as_str().unwrap_or_else(|| panic!("a session: {v}")).to_owned();
    let address = v["address"].as_str().expect("address").to_owned();
    let s = v2_session_map::lookup_by_session_id(&k2_core::session::SessionId::parse(&sid).expect("id")).expect("live");
    let _ends = Ends(vec![s.clone()]);
    let first: String = k2_core::db::shared()
        .lock()
        .query_row("SELECT delivery_id FROM pane_commands WHERE session_id = ?1 ORDER BY seq LIMIT 1", [&sid], |r| r.get(0))
        .expect("the brief's pointer is the session's first command");
    assert_eq!(k2_core::pane::origin::Origin::of(&first), k2_core::pane::origin::Origin::Unrecorded, "its text is kept: {first}");
    let now = Instant::now();
    k2_daemon::pane_link::death::note_starting_at(&sid, now - k2_daemon::pane_link::death::NO_HELLO_AFTER - Duration::from_secs(1));
    assert_eq!(
        k2_daemon::pane_link::death::check_session(&sid, now, k2_daemon::pane_link::death::boot_at(), &k2_core::proc_ancestry::LiveProcessTable),
        Some(sessions::reason::SPAWN_FAILED)
    );
    let mine = || -> Vec<k2_core::inbox::InboxItem> {
        k2_core::inbox::list_root(&dir)
            .into_iter()
            .filter(|it| k2_core::inbox::read_by_id(&dir, &it.id).is_ok_and(|t| t.contains(&first)))
            .collect()
    };
    wait_until("the late failure's inbox item", Duration::from_secs(20), || !mine().is_empty());
    let items = mine();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].for_addr.as_deref(), Some(address.as_str()), "naming the sidecar");
}
