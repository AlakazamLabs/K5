//! S8b at the spawn choke point, in-process (the k2-core half; k2-ptyd's
//! exit is in k2-daemon's `pane_s8b_pty_integration.rs`).
//!
//! The pane is the stub-driver build of `k5-agent`, which the job builds
//! first (`K2_TEST_PANE_STUB_BIN`), started through `K2_PANE_BIN`. The
//! vendor CLI is a shim (`K2_TEST_AGENT_SHIM_DIR`, beside the pane's own
//! folder, as the spawn guard needs both). The gates are opened and a test
//! profile handed through `pane::launch::TestOverride`; the bridge is a
//! test one. Nothing here starts a real agent CLI or reaches `~/.k2`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;
use crate::pane::bridge::PaneBridge;
use crate::pane::launch::{self, PaneLaunch, TestOverride};
use crate::pane::sessions::{self, PaneState};
use crate::pane::toggle::Gates;
use crate::test_env::{EnvVar, TempHome};

const BRIEF: &str = "example cell (this session)\nworkspace: example-ws\naddress:   example-ws";

/// Records every failed start it is told of, and marks the row as the
/// daemon's would.
#[derive(Default)]
struct TestBridge {
    reported: Mutex<Vec<String>>,
}

impl PaneBridge for TestBridge {
    fn link_available(&self) -> bool {
        true
    }
    fn report_spawn_failed(&self, session_id: &str) -> bool {
        self.reported.lock().unwrap().push(session_id.to_string());
        sessions::mark_spawn_failed(session_id).unwrap_or(false)
    }
}

fn grok_profile() -> k5_agent_profiles::Profile {
    launch::test_grok_with_flag_route()
}

/// The stub pane, built before `HOME` moves (a build needs cargo's homes).
fn stub_pane() -> PathBuf {
    crate::test_env::workspace_bin_with_features("K2_TEST_PANE_STUB_BIN", "k5-agent", "k5-agent", "stub-driver")
}

struct Setup {
    bridge: Arc<TestBridge>,
    ws: String,
    shims: PathBuf,
    dir: PathBuf,
    _over: TestOverride,
    _vars: Vec<EnvVar>,
    _db: crate::db::TestDbGuard,
    _home: TempHome,
}

impl Drop for Setup {
    fn drop(&mut self) {
        crate::pane::bridge::uninstall_for_tests();
    }
}

/// A temp home and database, a workspace whose override is on, the gates
/// open with a Grok profile that has a flag route, the test bridge, the
/// pane at `pane`, and a shim dir (with a `grok` shim when `grok`).
fn setup(pane: &Path, grok: bool) -> Setup {
    let home = TempHome::new();
    let db = crate::db::scoped_for_test();
    let shims = crate::test_env::unique_temp_path("pane-s8b-shims");
    std::fs::create_dir_all(&shims).unwrap();
    if grok {
        crate::test_env::write_executable(&shims.join("grok"), "#!/bin/sh\nexec sleep 600\n");
    }
    let dir = crate::test_env::unique_temp_path("pane-s8b-cwd");
    std::fs::create_dir_all(&dir).unwrap();
    let list = std::env::join_paths([shims.clone(), pane.parent().expect("pane dir").to_path_buf()]).unwrap();
    let vars = vec![
        EnvVar::set(crate::terminal::agent_spawn_guard::SHIM_DIR_ENV, list),
        EnvVar::set(crate::pane::binary::PANE_BIN_ENV, pane),
    ];
    let ws = {
        let db = crate::db::shared();
        let conn = db.lock();
        let id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path, use_agent_pane) VALUES (?1, 'pane-s8b', ?2, 'on')",
            rusqlite::params![id, dir.display().to_string()],
        )
        .expect("insert project");
        id
    };
    let bridge = Arc::new(TestBridge::default());
    crate::pane::bridge::install(bridge.clone());
    let over = TestOverride::set(Gates::ALL_OPEN, vec![grok_profile()]);
    Setup { bridge, ws, shims, dir, _over: over, _vars: vars, _db: db, _home: home }
}

fn grok_cfg(s: &Setup, sid: SessionId, env: &[(&str, &str)]) -> DaemonPtyConfig {
    let mut e: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    e.insert("PATH".into(), "/bin:/usr/bin".into());
    // Never bound: the stub pane retries its hello and stays up.
    e.insert("K2_HOOK_SOCK".into(), s.dir.join("no-daemon.sock").display().to_string());
    DaemonPtyConfig {
        session_id: sid,
        cwd: Some(s.dir.clone()),
        program: Some("grok".into()),
        args: vec!["--always-approve".into(), "--rules".into(), BRIEF.into()],
        env: e,
        pane: Some(PaneLaunch {
            workspace_id: s.ws.clone(),
            identity_brief: Some(k5_agent_link::IdentityBrief::new(BRIEF)),
            first_prompt_line: None,
            env: Default::default(),
        }),
        ..DaemonPtyConfig::default()
    }
}

fn row(sid: &str) -> Option<sessions::PaneSession> {
    let db = crate::db::shared();
    let conn = db.lock();
    sessions::get(&conn, sid).expect("read")
}

/// The in-process exit: the choke point starts the pane with the bare line,
/// the claim in its env, the LaunchSpec stored, the PTY child recorded as
/// the pane's own pid and the screen kept on resize; the stored program
/// and args stay the vendor's.
#[test]
fn a_pane_launch_starts_the_pane_in_process_with_the_flag_set() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let session = DaemonPtySession::spawn(grok_cfg(&s, id, &[("XAI_API_KEY", "the person's own key")])).expect("the pane starts");
    assert_eq!(session.backend_name(), "in-process");
    assert_eq!(session.program.as_deref(), Some("grok"), "the stored program stays the vendor's");
    assert_eq!(session.args, ["--always-approve", "--rules", BRIEF], "the stored args too");
    let pid = session.child_pid().expect("a pid");
    let r = row(&sid).expect("a pane session row");
    assert_eq!(r.state, PaneState::Starting);
    assert_eq!(r.pty.map(|k| k.pid), Some(pid), "the PTY child recorded is the pane's own pid");
    assert!(session.keeps_screen_on_resize());
    let spec = r.launch_spec().expect("a LaunchSpec").expect("it parses");
    let grok = s.shims.join("grok").display().to_string();
    assert_eq!(spec.protocol_argv, [grok.as_str(), "--rules", BRIEF, "agent", "stdio"]);
    for l in [
        Some(spec.protocol_argv.clone()),
        spec.profile.never_ask_argv.clone(),
        Some(spec.raw_argv.clone()),
        spec.raw_resume_argv.clone(),
        spec.login_argv.clone(),
    ] {
        assert_eq!(l.expect("each line")[0], grok, "every line starts with the shim's path");
    }
    assert!(!spec.env_remove.iter().any(|n| n == "XAI_API_KEY"), "the launch's own key survives: {:?}", spec.env_remove);
    assert!(s.bridge.reported.lock().unwrap().is_empty());
    #[cfg(target_os = "linux")]
    {
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).expect("cmdline");
        let argv: Vec<String> = cmdline.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        assert_eq!(std::fs::canonicalize(&argv[0]).unwrap(), std::fs::canonicalize(&pane).unwrap(), "{argv:?}");
        assert_eq!(&argv[1..], ["run", "--harness", "grok", "--session", sid.as_str()], "the bare line, nothing else: the pane always draws");
        let environ = std::fs::read(format!("/proc/{pid}/environ")).expect("environ");
        let names: Vec<String> = environ
            .split(|b| *b == 0)
            .filter_map(|kv| kv.iter().position(|b| *b == b'=').map(|i| String::from_utf8_lossy(&kv[..i]).into_owned()))
            .collect();
        assert!(names.iter().any(|n| n == sessions::claim_env_name()), "the claim was in the pane's start-up env: {names:?}");
    }
    session.kill();
}

/// With a shim dir and no `grok` shim the answer is
/// `no_vendor_cli` and nothing is minted; with the shim, all five lines
/// start with its path.
#[test]
fn with_no_grok_shim_it_is_no_vendor_cli_and_nothing_is_minted() {
    let pane = stub_pane();
    let s = setup(&pane, false);
    let id = SessionId::new();
    let sid = id.to_string();
    let cfg = grok_cfg(&s, id, &[]);
    let decide = |cfg: &DaemonPtyConfig| {
        let env = cfg.env.clone();
        let host = SpawnHost { child_env: &env, path: "/bin:/usr/bin", bridge: crate::pane::bridge::installed() };
        let facts = launch::Facts { session_id: &sid, program: cfg.program.as_deref(), args: &cfg.args, env: &cfg.env, pane: cfg.pane.as_ref(), isolation: cfg.isolation.as_ref() };
        launch::plan(launch::gates(), &facts, &launch::profile_for, &host)
    };
    assert_eq!(decide(&cfg).decision().map(|d| d.reason), Some(crate::pane::toggle::Reason::NoVendorCli));
    let err = DaemonPtySession::spawn(cfg.clone()).err().expect("typed keys, and the guard refuses a real grok");
    assert!(err.to_string().contains("grok"), "{err}");
    assert!(row(&sid).is_none(), "nothing was minted");
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "nothing to report");
    crate::test_env::write_executable(&s.shims.join("grok"), "#!/bin/sh\nexec sleep 600\n");
    match decide(&cfg) {
        launch::Plan::Pane(start) => {
            let grok = s.shims.join("grok").display().to_string();
            let spec = &start.spec;
            for l in [&spec.protocol_argv, spec.profile.never_ask_argv.as_ref().unwrap(), &spec.raw_argv, spec.raw_resume_argv.as_ref().unwrap(), spec.login_argv.as_ref().unwrap()] {
                assert_eq!(l[0], grok, "{l:?}");
            }
        }
        other => panic!("with the shim: the pane, got {other:?}"),
    }
}

/// After the mint a failed start is loud (the spawn errors, it
/// is reported through the bridge, the row ends `spawn_failed`); typed keys
/// are never used instead.
#[test]
fn a_pane_that_cannot_exec_after_the_mint_fails_loudly_and_is_reported() {
    let dir = crate::test_env::unique_temp_path("pane-s8b-noexec");
    std::fs::create_dir_all(&dir).unwrap();
    let pane = dir.join("k5-agent");
    std::fs::write(&pane, b"not a program").unwrap();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let err = DaemonPtySession::spawn(grok_cfg(&s, id, &[])).err().expect("the pane can't exec");
    assert!(!err.to_string().is_empty());
    assert_eq!(s.bridge.reported.lock().unwrap().as_slice(), [sid.clone()], "reported once");
    let r = row(&sid).expect("the row the mint made");
    assert_eq!(r.state, PaneState::Dead);
    assert_eq!(r.state_reason.as_deref(), Some(sessions::reason::SPAWN_FAILED));
    assert!(!format!("{err} {err:?}").contains("example cell"), "the brief is in no error text");
}

/// A takeover (a new pane run minted while the current run is
/// live) whose spawn fails cancels that takeover only. The session stays
/// live, with the current run's child and secret unchanged, and nothing is
/// reported as a failed spawn (which would end the working run).
#[test]
fn a_takeover_whose_spawn_fails_cancels_only_the_takeover() {
    use crate::agent_hooks::owner::{ProcKey, ProcessTable};
    let dir = crate::test_env::unique_temp_path("pane-s8b-noexec-takeover");
    std::fs::create_dir_all(&dir).unwrap();
    let pane = dir.join("k5-agent");
    std::fs::write(&pane, b"not a program").unwrap();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    // A live current run on this session, this test process as its child.
    let pid = std::process::id() as i32;
    let me = ProcKey { pid, start_time: crate::proc_ancestry::LiveProcessTable.info(pid).expect("this process").start_time };
    let secret = "a".repeat(64);
    {
        let db = crate::db::shared();
        let conn = db.lock();
        let now = crate::pane::now_ms();
        let claim = sessions::mint_claim_in(&conn, &sid, now).unwrap();
        // The current run's own LaunchSpec, told apart by its harness.
        let spec: k5_agent_link::LaunchSpec = serde_json::from_value(serde_json::json!({
            "harness": "example-current", "protocol_argv": ["example-current"], "raw_argv": ["example-current"],
            "approval_mode": "never", "profile": { "no_response_timeout_secs": 120 }
        }))
        .unwrap();
        assert_eq!(sessions::store_launch_spec_in(&conn, &sid, claim.as_str(), &spec, now).unwrap(), sessions::SpecStored::Current);
        sessions::record_pty_in(&conn, &sid, me, now).unwrap();
        let run = k5_agent_link::PaneRunId::new("run-current").unwrap();
        assert_eq!(sessions::redeem(&conn, &sid, Some(claim.as_str()), &secret, &run, 2, now).unwrap(), sessions::Redeemed::Bound { first: true });
    }
    let before = row(&sid).expect("the row");
    let err = DaemonPtySession::spawn(grok_cfg(&s, id, &[])).err().expect("the takeover's pane can't exec");
    assert!(!err.to_string().is_empty());
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "never reported as a failed spawn");
    let r = row(&sid).expect("the row");
    assert_eq!((r.state, r.pty, r.pane_run_id.as_deref()), (PaneState::Live, Some(me), Some("run-current")), "the current run goes on");
    assert!(r.secret_matches(&secret), "its secret unchanged");
    assert!(!r.takeover_pending(), "its takeover was cancelled");
    assert_eq!(sessions::pty_cache::children(&sid), [me]);
    // The failed takeover never wrote the current run's.
    assert_eq!((r.launch_spec_json.as_deref(), r.harness.as_deref()), (before.launch_spec_json.as_deref(), Some("example-current")), "the current run's LaunchSpec and harness unchanged");
    assert_eq!(r.next_launch_spec_json, None, "the takeover's own is gone with it");
}

/// The gate closed (production until the gate commit): a door-marked Grok
/// launch is typed keys, starts the vendor's own program and mints nothing.
#[test]
fn with_the_gate_closed_the_launch_is_typed_keys_and_nothing_is_minted() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let closed = TestOverride::set(Gates { rewrite_built: false, resume_taken: false }, vec![grok_profile()]);
    let session = DaemonPtySession::spawn(grok_cfg(&s, id, &[])).expect("grok, typed keys");
    drop(closed);
    assert!(row(&sid).is_none(), "nothing minted");
    assert!(!session.keeps_screen_on_resize());
    #[cfg(target_os = "linux")]
    {
        let pid = session.child_pid().expect("pid");
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).expect("cmdline");
        let text = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        assert!(!text.contains("--harness"), "the vendor's line, not the pane's: {text}");
    }
    session.kill();
}

/// The launch's own environment (a preset's, a person's: the names the door
/// recorded) is never on the pane's own process, which starts holding the
/// claim; it rides the stored LaunchSpec, which the pane applies to the
/// vendor's child once it has taken the claim (`pane_s2a_pty_integration`
/// shows the child getting it). A value the spawn set itself stays.
#[test]
fn a_launch_env_is_never_on_the_pane_only_in_its_launch_spec() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let mut cfg = grok_cfg(&s, id, &[("EXAMPLE_PRESET_FLAG", "on"), ("LD_PRELOAD", "/nonexistent/example.so")]);
    cfg.pane = cfg.pane.map(|p| p.with_env(vec!["EXAMPLE_PRESET_FLAG".into(), "LD_PRELOAD".into()], false));
    let session = DaemonPtySession::spawn(cfg).expect("the pane starts");
    let spec = row(&sid).expect("a row").launch_spec().expect("a LaunchSpec").expect("it parses");
    for (k, v) in [("EXAMPLE_PRESET_FLAG", "on"), ("LD_PRELOAD", "/nonexistent/example.so")] {
        assert!(spec.env_set.iter().any(|(n, x)| n == k && x == v), "{k} rides the LaunchSpec: {:?}", spec.env_set.iter().map(|(n, _)| n).collect::<Vec<_>>());
    }
    #[cfg(target_os = "linux")]
    {
        let pid = session.child_pid().expect("a pid");
        let environ = std::fs::read(format!("/proc/{pid}/environ")).expect("environ");
        let names: Vec<String> = environ
            .split(|b| *b == 0)
            .filter_map(|kv| kv.iter().position(|b| *b == b'=').map(|i| String::from_utf8_lossy(&kv[..i]).into_owned()))
            .collect();
        assert!(names.iter().any(|n| n == sessions::claim_env_name()), "the pane started holding the claim: {names:?}");
        for k in ["EXAMPLE_PRESET_FLAG", "LD_PRELOAD"] {
            assert!(!names.iter().any(|n| n == k), "{k} was on the pane's own process: {names:?}");
        }
        assert!(names.iter().any(|n| n == "K2_HOOK_SOCK"), "the spawn's own variables stay: {names:?}");
        assert!(names.iter().any(|n| n == "TERM"), "the pane keeps a terminal: {names:?}");
    }
    session.kill();
}

/// A launch whose environment holds a secret (the door's word) keeps typed
/// keys with `vault_env`: the vendor's own program starts, nothing is
/// minted.
#[test]
fn a_launch_with_a_secret_in_its_env_is_typed_keys_and_nothing_is_minted() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let mut cfg = grok_cfg(&s, id, &[("EXAMPLE_API_KEY", "example-value")]);
    cfg.pane = cfg.pane.map(|p| p.with_env(vec!["EXAMPLE_API_KEY".into()], true));
    let env = cfg.env.clone();
    let host = SpawnHost { child_env: &env, path: "/bin:/usr/bin", bridge: crate::pane::bridge::installed() };
    let facts = launch::Facts { session_id: &sid, program: cfg.program.as_deref(), args: &cfg.args, env: &cfg.env, pane: cfg.pane.as_ref(), isolation: cfg.isolation.as_ref() };
    let plan = launch::plan(launch::gates(), &facts, &launch::profile_for, &host);
    assert_eq!(plan.decision().map(|d| d.reason), Some(crate::pane::toggle::Reason::VaultEnv));
    let session = DaemonPtySession::spawn(cfg.clone()).expect("grok, typed keys");
    assert!(row(&sid).is_none(), "nothing minted");
    assert!(!session.keeps_screen_on_resize());
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "nothing to report");
    session.kill();
}

/// A fresh session id never takes the takeover branch: every spawn mints a
/// new id (both doors), so nothing is built for a failed takeover.
#[test]
fn a_mint_for_a_fresh_session_id_is_never_a_takeover() {
    let _home = TempHome::new();
    let _db = crate::db::scoped_for_test();
    let (a, b) = (SessionId::new().to_string(), SessionId::new().to_string());
    assert_ne!(a, b);
    for sid in [&a, &b] {
        sessions::mint_claim(sid).expect("mint");
        let db = crate::db::shared();
        let conn = db.lock();
        let next: Option<String> = conn
            .query_row("SELECT next_claim_hash FROM pane_sessions WHERE session_id = ?1", [sid], |r| r.get(0))
            .expect("the row");
        assert_eq!(next, None, "no takeover pending");
        let r = sessions::get(&conn, sid).unwrap().unwrap();
        assert_eq!(r.state, PaneState::Starting);
    }
}

/// A fenced session that reaches the pane arm (the plan is made
/// blind to the fence here) is refused there, before anything is minted or
/// spawned: no row, no claim, no child, nothing reported.
#[test]
fn a_fenced_pane_start_is_refused_before_the_mint() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let iso = crate::agent_cgroup::SessionIsolation {
        ws: s.ws.clone(),
        identity: false,
        root_placed: false,
        fence: true,
        workspace: Some(s.dir.clone()),
        start: None,
        scope: None,
        secrets_dir: None,
        profile_reads: Vec::new(),
        given: Default::default(),
        record: false,
    };
    let cfg = DaemonPtyConfig { isolation: Some(iso), ..grok_cfg(&s, id, &[]) };
    super::tests_seam::HIDE_FENCE.with(|h| h.set(true));
    let err = DaemonPtySession::spawn(cfg).err();
    super::tests_seam::HIDE_FENCE.with(|h| h.set(false));
    let err = err.expect("refused");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
    assert_eq!(err.to_string(), super::FENCED_PANE_REFUSED, "the pane arm's own refusal, not the wrap's");
    assert!(row(&sid).is_none(), "nothing was minted");
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "nothing started, so nothing to report");
    // Control: the same blind plan with no fence starts the pane.
    let id2 = SessionId::new();
    let sid2 = id2.to_string();
    super::tests_seam::HIDE_FENCE.with(|h| h.set(true));
    let ok = DaemonPtySession::spawn(DaemonPtyConfig { isolation: None, ..grok_cfg(&s, id2, &[]) });
    super::tests_seam::HIDE_FENCE.with(|h| h.set(false));
    let ok = ok.expect("no fence: the pane starts");
    assert!(row(&sid2).is_some(), "minted");
    ok.kill();
}

/// The belt (S5a): a pane start whose session has an isolation
/// fence is refused at `finish_pane_start`, loudly: the child is stopped,
/// the spawn fails, and the guard reports `spawn_failed`. The plan keeps a
/// fenced launch in typed keys (`fenced`), so this only bites if something
/// lets one through; the test arms the guard by hand.
#[test]
fn the_belt_refuses_a_pane_start_inside_the_isolation_fence() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let claim = sessions::mint_claim(&sid).expect("mint");
    // The spawn guard runs only programs in the shim dirs under a temp HOME.
    crate::test_env::write_executable(&s.shims.join("pane-standin"), "#!/bin/sh\nexec /bin/sleep 600\n");
    let standin = || DaemonPtyConfig {
        cwd: Some(s.dir.clone()),
        program: Some("pane-standin".into()),
        ..DaemonPtyConfig::default()
    };
    let session = DaemonPtySession::spawn(DaemonPtyConfig { session_id: id, ..standin() }).expect("a plain child to stand in for the pane");
    let pid = session.child_pid().expect("a pid");
    let fenced = PaneStartGuard::arm(sid.clone(), claim.clone(), true);
    let err = DaemonPtySession::finish_pane_start(Arc::clone(&session), Some(fenced)).err().expect("refused");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    assert!(err.to_string().contains("isolation fence"), "{err}");
    assert_eq!(s.bridge.reported.lock().unwrap().as_slice(), [sid.clone()], "reported once, as a failed start");
    let r = row(&sid).expect("the row the mint made");
    assert_eq!(r.state, PaneState::Dead);
    assert_eq!(r.state_reason.as_deref(), Some(sessions::reason::SPAWN_FAILED));
    assert_eq!(r.pty, None, "the child was never recorded as the pane");
    assert!(!session.keeps_screen_on_resize());
    let t = std::time::Instant::now();
    while session.is_child_alive() {
        assert!(t.elapsed() < std::time::Duration::from_secs(10), "the child {pid} was not stopped");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // The same start with no fence goes through (the belt is the only
    // difference).
    let id2 = SessionId::new();
    let sid2 = id2.to_string();
    let claim2 = sessions::mint_claim(&sid2).expect("mint");
    let plain = DaemonPtySession::spawn(DaemonPtyConfig { session_id: id2, ..standin() }).expect("a plain child");
    let ok = DaemonPtySession::finish_pane_start(Arc::clone(&plain), Some(PaneStartGuard::arm(sid2.clone(), claim2, false))).expect("no fence: recorded");
    assert!(ok.keeps_screen_on_resize());
    assert_eq!(row(&sid2).and_then(|r| r.pty).map(|k| k.pid), plain.child_pid());
    plain.kill();
}

/// Turn this workspace's agent pane override `on` or `off`.
fn set_override(ws: &str, value: &str) {
    let db = crate::db::shared();
    let conn = db.lock();
    let n = conn.execute("UPDATE projects SET use_agent_pane = ?1 WHERE id = ?2", rusqlite::params![value, ws]).expect("update");
    assert_eq!(n, 1, "the workspace's row");
}

/// Runs `f` once a kessel-term start on this thread has its plan.
struct AfterPlan;
impl AfterPlan {
    fn set(f: impl Fn() + 'static) -> Self {
        super::kessel::seam::AFTER_PLAN.with(|h| *h.borrow_mut() = Some(Box::new(f)));
        AfterPlan
    }
}
impl Drop for AfterPlan {
    fn drop(&mut self) {
        super::kessel::seam::AFTER_PLAN.with(|h| *h.borrow_mut() = None);
    }
}

/// With the new engine on, a launch the user gave the agent pane (its plan is
/// the pane) starts the pane on the classic path, planned once: the pane's
/// line, its claim minted once, its child recorded, nothing reported. Bite:
/// start a pane plan on kessel-term (or plan it a second time there).
#[test]
fn a_pane_plan_on_the_new_engine_starts_the_pane_on_the_classic_path() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let id = SessionId::new();
    let sid = id.to_string();
    let session = DaemonPtySession::spawn_kessel(grok_cfg(&s, id, &[])).expect("the pane starts");
    assert_eq!(session.backend_name(), "in-process", "the pane runs on the classic path");
    assert!(session.kessel_session().is_none());
    let r = row(&sid).expect("the one row the mint made");
    assert_eq!(r.state, PaneState::Starting);
    assert_eq!(r.pty.map(|k| k.pid), session.child_pid(), "the pane's own pid");
    assert!(session.keeps_screen_on_resize());
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "no failed start");
    session.kill();
}

/// The vendor's own CLI (the user didn't give this launch to the agent pane: its
/// override off, the gates closed, or no pane link on this box) runs on
/// kessel-term with the door's mark set, and nothing is minted. Bite:
/// fall back on the mark (`cfg.pane`).
#[test]
fn an_agent_chat_the_user_kept_on_the_vendor_cli_runs_on_kessel_term() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    let check = |what: &str| {
        let id = SessionId::new();
        let sid = id.to_string();
        let cfg = grok_cfg(&s, id, &[]);
        assert!(cfg.pane.is_some(), "the door's mark is set");
        let session = DaemonPtySession::spawn_kessel(cfg).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(session.backend_name(), "kessel-term", "{what}");
        assert_eq!(session.program.as_deref(), Some("grok"), "{what}: the vendor's program");
        assert!(row(&sid).is_none(), "{what}: nothing minted");
        assert!(!session.keeps_screen_on_resize(), "{what}");
        session.kill();
    };
    set_override(&s.ws, "off");
    check("the workspace's override off");
    set_override(&s.ws, "on");
    {
        let _closed = TestOverride::set(Gates { rewrite_built: false, resume_taken: false }, vec![grok_profile()]);
        check("the gates closed");
    }
    crate::pane::bridge::uninstall_for_tests();
    check("no pane link on this box");
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "nothing reported");
}

/// The agent pane switch flipped while a start is under way changes nothing
/// about that start: it runs the way its plan said, whole. Turned on
/// after a vendor-CLI plan: kessel-term, nothing minted; turned off after a
/// pane plan: the pane, minted once, never refused or reported as failed.
/// Bite: decide the engine again after the plan.
#[test]
fn the_k5_agent_switch_flipped_mid_start_changes_nothing_about_that_start() {
    let pane = stub_pane();
    let s = setup(&pane, true);
    set_override(&s.ws, "off");
    let ws = s.ws.clone();
    let id = SessionId::new();
    let sid = id.to_string();
    let vendor = {
        let _flip = AfterPlan::set(move || set_override(&ws, "on"));
        DaemonPtySession::spawn_kessel(grok_cfg(&s, id, &[])).expect("the vendor CLI")
    };
    assert_eq!(vendor.backend_name(), "kessel-term");
    assert!(row(&sid).is_none(), "nothing minted for it");
    vendor.kill();
    let ws = s.ws.clone();
    let id = SessionId::new();
    let sid = id.to_string();
    let pane_run = {
        let _flip = AfterPlan::set(move || set_override(&ws, "off"));
        DaemonPtySession::spawn_kessel(grok_cfg(&s, id, &[])).expect("the pane")
    };
    assert_eq!(pane_run.backend_name(), "in-process");
    let r = row(&sid).expect("minted once");
    assert_eq!(r.state, PaneState::Starting, "never refused");
    assert_eq!(r.pty.map(|k| k.pid), pane_run.child_pid());
    assert!(s.bridge.reported.lock().unwrap().is_empty(), "no failed start");
    pane_run.kill();
}
