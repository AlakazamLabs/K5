//! S2a: the pane binary itself, in a real PTY under k2-ptyd, against the
//! real session socket and pane link.
//!
//! The pane is `k5-agent` built with the `stub-driver` feature
//! (`k2_core::test_env::workspace_bin_with_features`), started through
//! `K2_PANE_BIN` (`k2_core::pane::binary_path`). The stub starts the
//! launch's protocol command as a real child, plays a scenario file and
//! logs each call it receives. The tests read the screen
//! (`visible_text_rows`), the screen plus scrollback (`scan_rows`), the
//! stub's log, and what the daemon's link handed its sinks.
//!
//! Every test ends the pane, its child and k2-ptyd through a drop guard,
//! on failure too, and checks nothing is left running. A temp `HOME`;
//! never the real `~/.k2`.
#![cfg(unix)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::pane::sessions::{self, PaneState};
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::pane_link::sink::{self, HelloInfo, PaneEventSink, PaneSessionRef};
use k2_daemon::{cell_server, cell_uds, v2_session_map, v2_spawn};
use k5_agent_link::{AckRequest, Command, DeliverySource, Gap, Numbered};
use k5_agent_proto::Event;
use serde_json::{json, Value};

// ── the process-wide setup ─────────────────────────────────────────────

struct Setup {
    home: PathBuf,
    pane: PathBuf,
}

fn rt() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("runtime"))
}

fn setup() -> &'static Setup {
    static SETUP: OnceLock<Setup> = OnceLock::new();
    SETUP.get_or_init(|| {
        // Both builds before HOME moves: a build here needs cargo's homes.
        let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
        let built = k2_core::test_env::workspace_bin_with_features("K2_TEST_PANE_STUB_BIN", "k5-agent", "k5-agent", "stub-driver");
        let home = k2_core::test_env::short_tmp(format!("k5s2{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).expect("temp home");
        std::env::remove_var("INVOCATION_ID");
        std::env::set_var("HOME", &home);
        std::env::set_var("K2_PTYD", "1");
        std::env::set_var("K2_PTYD_BIN", &ptyd);
        // The pane reaches k2-core through its debug-only path variable.
        std::env::set_var(k2_core::pane::binary::PANE_BIN_ENV, &built);
        let pane = k2_core::pane::binary_path().expect("K2_PANE_BIN picks the pane in a debug build");
        assert_eq!(pane, built);
        k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
        let pane_dir = pane.parent().expect("pane dir").to_path_buf();
        std::env::set_var(
            k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV,
            k2_core::test_env::path_list_prepend(&pane_dir, "/bin:/usr/bin"),
        );
        k2_core::test_isolation::assert_isolated_from_prod();
        let _ = k2_core::db::init_for_tests();
        k2_daemon::rt::install(rt().handle().clone());
        sink::register(Arc::new(Recorder));
        Setup { home, pane }
    })
}

// ── what the link handed its sinks ─────────────────────────────────────

#[derive(Debug, Clone)]
struct Rec {
    sid: String,
    what: &'static str,
    seq: u64,
    at_ms: i64,
    body: Value,
    first: bool,
}

fn recs() -> &'static Mutex<Vec<Rec>> {
    static R: OnceLock<Mutex<Vec<Rec>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Vec::new()))
}

struct Recorder;

impl PaneEventSink for Recorder {
    fn name(&self) -> &'static str {
        "s2a-test-recorder"
    }
    fn on_hello(&self, s: &PaneSessionRef<'_>, h: &HelloInfo) {
        push(s.session_id, "hello", 0, json!({"run": h.pane_run_id, "last_event_seq": h.last_event_seq}), h.first);
    }
    fn on_event(&self, s: &PaneSessionRef<'_>, e: &Numbered<Event>) {
        push(s.session_id, "event", e.seq, serde_json::to_value(&e.body).unwrap(), false);
    }
    fn on_gap(&self, s: &PaneSessionRef<'_>, seq: u64, gap: &Gap) {
        push(s.session_id, "gap", seq, serde_json::to_value(gap).unwrap(), false);
    }
    fn on_ack(&self, s: &PaneSessionRef<'_>, a: &AckRequest) {
        push(s.session_id, "ack", a.command_seq, serde_json::to_value(&a.result).unwrap(), false);
    }
    fn on_pane_dead(&self, s: &PaneSessionRef<'_>, reason: &str) {
        push(s.session_id, "dead", 0, json!(reason), false);
    }
}

fn push(sid: &str, what: &'static str, seq: u64, body: Value, first: bool) {
    recs().lock().unwrap().push(Rec { sid: sid.into(), what, seq, at_ms: k2_core::pane::now_ms(), body, first });
}

// ── one pane in one PTY ────────────────────────────────────────────────

fn alive(pid: i32) -> bool {
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        return !stat.rfind(')').is_some_and(|i| stat[i + 1..].trim_start().starts_with('Z'));
    }
    // SAFETY: a probe, no signal sent.
    let rc = unsafe { libc::kill(pid, 0) };
    let errno = if rc == 0 { None } else { std::io::Error::last_os_error().raw_os_error() };
    probe_verdict(rc, errno).unwrap_or_else(|why| panic!("cannot tell whether pid {pid} lives: {why}"))
}

/// What a `kill(pid, 0)` probe says: alive, gone (ESRCH), or it cannot tell
/// (any other refusal, as in a sandbox that will not answer), which is an
/// error, so the drop guard's "none is left" never passes blind. k2-ptyd's
/// pid comes from its own pid file (`ptyd_pid`), never a process list.
fn probe_verdict(rc: i32, errno: Option<i32>) -> Result<bool, String> {
    if rc == 0 {
        return Ok(true);
    }
    match errno {
        Some(libc::ESRCH) => Ok(false),
        other => Err(format!("the probe was refused (errno {other:?})")),
    }
}

/// The drop guard's probe bites: this process lives, a reaped child is
/// gone, and a refused probe is an error, never read as gone (fed in: no
/// process here is sure to be refused on every node).
#[test]
fn the_liveness_probe_never_reads_a_refusal_as_gone() {
    assert!(alive(std::process::id() as i32));
    let (prog, args) = k2_core::test_env::sleep_command(0);
    let mut child = std::process::Command::new(prog).args(args).spawn().expect("a child");
    let pid = child.id() as i32;
    child.wait().expect("reap it");
    assert!(!alive(pid), "a reaped child is gone");
    assert_eq!(probe_verdict(0, None), Ok(true));
    assert_eq!(probe_verdict(-1, Some(libc::ESRCH)), Ok(false));
    assert!(probe_verdict(-1, Some(libc::EPERM)).is_err(), "a refused probe must fail, never read as gone");
    assert!(probe_verdict(-1, None).is_err(), "no errno: cannot tell");
}

fn wait_until(what: &str, within: Duration, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < within, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

struct Opts {
    scenario: Value,
    launch: Value,
    headless: bool,
    record_after: Duration,
    claim: Option<String>,
    /// Run on the session's row before the pane is recorded (while its
    /// hello is still being answered `not_ready`).
    sql_before_record: Option<&'static str>,
    /// The socket the pane talks to instead of the session's (a fake
    /// daemon), and more environment for the pane.
    hook_sock: Option<PathBuf>,
    env: Vec<(&'static str, String)>,
    cols: u16,
    rows: u16,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            scenario: json!({}),
            launch: json!({}),
            headless: false,
            record_after: Duration::ZERO,
            claim: None,
            sql_before_record: None,
            hook_sock: None,
            env: Vec::new(),
            cols: 100,
            rows: 40,
        }
    }
}

/// One pane session. Dropping it ends the pane, the stub's child and
/// k2-ptyd, and (unless the test already failed) asserts none is left.
struct Pane {
    sid: String,
    dir: PathBuf,
    session: Arc<DaemonPtySession>,
    pid: i32,
    sock: PathBuf,
    tab: String,
}

impl Pane {
    fn start(name: &str, o: Opts) -> Pane {
        let st = setup();
        // The cell server, the spawn and the exit observer need the
        // runtime's context.
        let _rt = rt().enter();
        let dir = st.home.join(format!("t-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut launch = json!({
            "harness": "stub",
            "protocol_argv": ["/bin/sh", "-c", format!("env > '{0}/child_env.part' && mv '{0}/child_env.part' '{0}/child_env'; exec sleep 600", dir.display())],
            "raw_argv": ["/bin/sh", "-c", "echo RAW-CLI-RAN; read line; echo RAW-CLI-DONE"],
            "approval_mode": "never",
            "env_remove": ["SOME_VENDOR_API_KEY"],
            "profile": {"no_response_timeout_secs": 60}
        });
        for (k, v) in o.launch.as_object().cloned().unwrap_or_default() {
            launch[k] = v;
        }
        std::fs::write(dir.join("scenario.json"), o.scenario.to_string()).unwrap();
        let id = SessionId::new();
        let sid = id.to_string();
        let listener = cell_uds::bind_cell_socket(&id).expect("bind");
        cell_server::serve_cell(id, listener, None);
        let sock = cell_uds::cell_socket_path(&id);
        let claim = sessions::mint_claim(&sid).expect("mint");
        let spec: k5_agent_link::LaunchSpec = serde_json::from_value(launch).expect("launch");
        sessions::set_launch_spec(&sid, &spec).unwrap();
        let mut env = HashMap::new();
        // The daemon writes the claim under this brand's name; here every
        // name of the entry holds it, so the test sees the pane remove all
        // of them (it reads the first one set).
        let claim_value = o.claim.unwrap_or_else(|| claim.as_str().to_owned());
        assert!(k2_core::env_names::PANE_CLAIM.contains(&sessions::claim_env_name()));
        for n in k2_core::env_names::PANE_CLAIM {
            env.insert((*n).to_owned(), claim_value.clone());
        }
        env.insert("K2_HOOK_SOCK".to_owned(), o.hook_sock.as_ref().unwrap_or(&sock).display().to_string());
        for (k, v) in &o.env {
            env.insert((*k).to_owned(), v.clone());
        }
        env.insert("K5_AGENT_STUB_SCENARIO".to_owned(), dir.join("scenario.json").display().to_string());
        env.insert("K5_AGENT_STUB_LOG".to_owned(), dir.join("stub.log").display().to_string());
        env.insert("SOME_VENDOR_API_KEY".to_owned(), "must-not-reach-the-child".to_owned());
        env.insert("PATH".to_owned(), "/bin:/usr/bin".to_owned());
        env.insert("TERM".to_owned(), "xterm-256color".to_owned());
        let mut args: Vec<String> = ["run", "--harness", "stub", "--session", &sid].iter().map(|s| s.to_string()).collect();
        if o.headless {
            args.push("--headless".into());
        }
        let cwd = dir.clone();
        let (cols, rows) = (o.cols, o.rows);
        let session = DaemonPtySession::spawn(DaemonPtyConfig {
            session_id: id,
            program: Some(st.pane.display().to_string()),
            args,
            cwd: Some(cwd),
            env,
            cols,
            rows,
            survive: true,
            ..DaemonPtyConfig::default()
        })
        .expect("spawn the pane under k2-ptyd");
        assert_eq!(session.backend_name(), "ptyd");
        let tab = format!("tab-{name}");
        v2_session_map::register(tab.clone(), Arc::clone(&session));
        v2_spawn::spawn_child_exit_observer(tab.clone(), Arc::clone(&session), None, None, None, None, None);
        // As the choke point does: a pane session keeps its printed
        // screen on a resize.
        session.set_keep_screen_on_resize(true);
        let pid = session.child_pid().expect("the pane's pid");
        if let Some(statement) = o.sql_before_record {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute(statement, [&sid]).expect("sql");
        }
        std::thread::sleep(o.record_after);
        sessions::record_pty_child(&sid, claim.as_str(), pid).expect("record the PTY child");
        Pane { sid, dir, session, pid, sock, tab }
    }

    fn screen(&self) -> Vec<String> {
        self.session.visible_text_rows()
    }

    fn screen_text(&self) -> String {
        self.screen().join("\n")
    }

    /// Screen plus scrollback, oldest first, rows trimmed.
    fn history(&self) -> Vec<String> {
        self.session.scan_rows(6000).into_iter().map(|r| r.text.trim_end().to_owned()).collect()
    }

    fn type_text(&self, s: &str) {
        self.session.write(s.as_bytes().to_vec());
    }

    /// The stub's call log. A line that doesn't parse fails the test,
    /// naming it; only a last line with no newline yet (still being
    /// written) waits for the next read.
    fn log(&self) -> Vec<Value> {
        let path = self.dir.join("stub.log");
        let body = std::fs::read_to_string(&path).unwrap_or_default();
        let whole = body.rsplit_once('\n').map_or("", |(done, _)| done);
        whole
            .lines()
            .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{}: a line that doesn't parse ({e}): {l:?}", path.display())))
            .collect()
    }

    fn calls(&self, call: &str) -> Vec<Value> {
        self.log().into_iter().filter(|v| v["call"] == call).collect()
    }

    fn wait_call(&self, call: &str, n: usize, within: Duration) -> Vec<Value> {
        let t = Instant::now();
        while self.calls(call).len() < n {
            // Never only "timed out": what came, the commands' states, the screen.
            assert!(
                t.elapsed() < within,
                "{n} stub call(s) {call} not within {within:?}: {} came; the session's commands: {}\n--- screen ---\n{}",
                self.calls(call).len(),
                commands_seen(&self.sid),
                self.screen_text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        self.calls(call)
    }

    fn wait_screen(&self, needle: &str, within: Duration) {
        let t = Instant::now();
        while !self.screen_text().contains(needle) {
            assert!(t.elapsed() < within, "never on screen: {needle:?}\n--- screen ---\n{}", self.screen_text());
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn recs(&self, what: &str) -> Vec<Rec> {
        recs().lock().unwrap().iter().filter(|r| r.sid == self.sid && r.what == what).cloned().collect()
    }

    fn events(&self) -> Vec<(u64, Value)> {
        self.recs("event").into_iter().map(|r| (r.seq, r.body)).collect()
    }

    fn event_kinds(&self) -> Vec<String> {
        self.events().iter().map(|(_, b)| b["kind"].as_str().unwrap_or("").to_owned()).collect()
    }

    fn row(&self) -> sessions::PaneSession {
        let db = k2_core::db::shared();
        let conn = db.lock();
        sessions::get(&conn, &self.sid).unwrap().expect("row")
    }

    /// Message `id` on record as an agent's: from a workspace connected to
    /// the one this pane runs in. The pane is served a message with an `m_`
    /// id of its own only when its sender may write to it.
    fn record_message(&self, id: &str) {
        let (here, from) = (format!("p-here-{}", self.sid), format!("p-from-{}", self.sid));
        let db = k2_core::db::shared();
        let conn = db.lock();
        for (ws, path) in [(&here, self.dir.clone()), (&from, self.dir.join("sender"))] {
            conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?1, ?2)", rusqlite::params![ws, path.display().to_string()]).expect("a workspace");
        }
        k2_core::db::schema::WorkspaceRelation::create(&conn, &format!("rel-{}", self.sid), &from, &here, "collaborator").expect("connected");
        let d = k2_core::hire::deliveries::Delivery { id: id.into(), sender_workspace_id: Some(from), via: "passport".into(), target: "x".into(), at: 1, ..Default::default() };
        k2_core::hire::deliveries::record(&conn, &d).expect("on record");
    }

    fn deliver(&self, id: &str, text: &str) -> u64 {
        k2_core::pane::commands::enqueue(
            &self.sid,
            &Command::Deliver { delivery_id: id.into(), text: text.into(), source: DeliverySource::Msg },
        )
        .expect("enqueue")
    }

    fn acks_for(&self, seq: u64) -> Vec<Value> {
        self.recs("ack").into_iter().filter(|r| r.seq == seq).map(|r| r.body).collect()
    }

    fn child_pids(&self) -> Vec<i32> {
        self.calls("child").iter().filter_map(|c| c["pid"].as_i64()).map(|p| p as i32).collect()
    }

    fn wait_exit(&self, within: Duration) {
        wait_until("the pane exited", within, || !alive(self.pid));
    }

    fn sql(&self, statement: &str) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(statement, [&self.sid]).expect("sql");
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let kids = self.child_pids();
        if alive(self.pid) {
            // SAFETY: the pane this test started.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
        }
        for k in &kids {
            // SAFETY: the stub's child (its own group leader) this test's pane started.
            unsafe {
                libc::killpg(*k, libc::SIGKILL);
                libc::kill(*k, libc::SIGKILL);
            }
        }
        drop(v2_session_map::unregister(&self.tab));
        self.session.kill();
        // Stop the k2-ptyd this test started (each test runs in its own
        // process under nextest; the last pane of a test stops it).
        let ptyd = k2_core::terminal::ptyd::client::global();
        let ptyd_pid = ptyd.ptyd_pid();
        // Its own pid file: with none, the check below could not tell.
        if ptyd_pid.is_none() && !std::thread::panicking() {
            panic!("no k2-ptyd pid file: cannot tell whether k2-ptyd outlived the test");
        }
        if let Some(owner) = ptyd.current_owner() {
            let _ = owner.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        // The verdict is taken before anything is killed: a k2-ptyd still
        // alive 5 s after Shutdown ignored it, and fails the test below,
        // after the cleanup (a panic here would leave it running).
        let mut ignored_shutdown = None;
        if let Some(p) = ptyd_pid {
            let t = Instant::now();
            while alive(p) && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if alive(p) {
                ignored_shutdown = Some(p);
                // SAFETY: the k2-ptyd this test launched.
                unsafe { libc::kill(p, libc::SIGKILL) };
            }
        }
        let t = Instant::now();
        let left = || {
            let mut l: Vec<i32> = kids.iter().copied().filter(|k| alive(*k)).collect();
            if alive(self.pid) {
                l.push(self.pid);
            }
            if let Some(p) = ptyd_pid.filter(|p| alive(*p)) {
                l.push(p);
            }
            l
        };
        while !left().is_empty() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if !std::thread::panicking() {
            assert!(left().is_empty(), "left running after the test: {:?}", left());
            if let Some(p) = ignored_shutdown {
                panic!("k2-ptyd {p} ignored Shutdown and outlived the test (killed in the cleanup)");
            }
        }
    }
}

fn agent_message(id: &str, text: &str) -> Value {
    json!({"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": id, "status": "completed", "body": {"kind": "agent_message", "text": text}}}})
}

// ── start-up ───────────────────────────────────────────────────────────

/// Hello comes first (retried through 503 `not_ready` while the daemon has
/// not recorded the pane), the vendor CLI starts only after it, and the
/// CLI's environment has none of the claim's names (nor what the launch
/// strips).
#[test]
fn hello_comes_before_the_child_and_the_child_never_sees_the_claim() {
    let p = Pane::start("startup", Opts { record_after: Duration::from_millis(1500), ..Opts::default() });
    let child = p.wait_call("child", 1, Duration::from_secs(30));
    let hellos = p.recs("hello");
    assert_eq!(hellos.len(), 1, "one hello: {hellos:?}");
    assert!(hellos[0].first, "the first hello bound the secret");
    let child_at = child[0]["at_ms"].as_i64().unwrap();
    assert!(hellos[0].at_ms <= child_at, "hello at {} must come before the child at {child_at}", hellos[0].at_ms);
    // The daemon was not ready for 1.5 s; the pane retried rather than quit.
    assert!(child_at - hellos[0].at_ms < 30_000);
    let open = &p.calls("open")[0];
    assert_eq!(open["argv"][0], "/bin/sh");
    wait_until("the child wrote its environment", Duration::from_secs(10), || p.dir.join("child_env").is_file());
    let env = std::fs::read_to_string(p.dir.join("child_env")).unwrap();
    for n in k2_core::env_names::PANE_CLAIM {
        assert!(!env.lines().any(|l| l.starts_with(&format!("{n}="))), "{n} reached the vendor CLI");
    }
    assert!(!env.contains("SOME_VENDOR_API_KEY="), "the launch's env_remove applies");
    assert!(env.contains("K2_HOOK_SOCK="), "the rest of the environment is inherited");
    assert_eq!(p.row().state, PaneState::Live);
    p.wait_screen("Idle", Duration::from_secs(10));
}

/// The launch's own environment rides the LaunchSpec's `env_set` (S8b's
/// choke point moves it there): the vendor CLI gets it, started only after
/// hello, so after the pane took its claim; the pane's own process never
/// had it.
#[test]
fn the_launch_env_reaches_the_vendor_cli_after_hello_and_never_the_pane() {
    let launch = json!({"env_set": [["EXAMPLE_PRESET_FLAG", "on"]]});
    let p = Pane::start("launch-env", Opts { launch, record_after: Duration::from_millis(500), ..Opts::default() });
    let child = p.wait_call("child", 1, Duration::from_secs(30));
    let hellos = p.recs("hello");
    assert_eq!(hellos.len(), 1, "one hello: {hellos:?}");
    assert!(hellos[0].at_ms <= child[0]["at_ms"].as_i64().unwrap(), "the vendor CLI starts after hello");
    wait_until("the child wrote its environment", Duration::from_secs(10), || p.dir.join("child_env").is_file());
    let env = std::fs::read_to_string(p.dir.join("child_env")).unwrap();
    assert!(env.lines().any(|l| l == "EXAMPLE_PRESET_FLAG=on"), "the vendor CLI got the launch's variable");
    for n in k2_core::env_names::PANE_CLAIM {
        assert!(!env.lines().any(|l| l.starts_with(&format!("{n}="))), "{n} reached the vendor CLI");
    }
    #[cfg(target_os = "linux")]
    {
        let environ = std::fs::read(format!("/proc/{}/environ", p.pid)).expect("the pane's environ");
        let text = String::from_utf8_lossy(&environ);
        assert!(!text.split('\0').any(|kv| kv.starts_with("EXAMPLE_PRESET_FLAG=")), "the pane's own process never had it");
    }
}

#[test]
fn a_403_at_hello_exits_with_the_reason_and_starts_nothing() {
    let p = Pane::start("forbidden", Opts { claim: Some("not-the-claim".into()), ..Opts::default() });
    p.wait_exit(Duration::from_secs(20));
    assert!(p.calls("open").is_empty(), "no vendor CLI after a refused hello");
    assert!(p.screen_text().contains("the start-up claim is missing, wrong or already used"), "{}", p.screen_text());
}

#[test]
fn a_500_at_hello_is_final_and_says_why() {
    // Before the pane is recorded (it is retrying 503s), its stored launch
    // goes bad: hello then answers 500.
    let p = Pane::start(
        "fault",
        Opts {
            record_after: Duration::from_millis(400),
            sql_before_record: Some("UPDATE pane_sessions SET launch_spec = 'not a launch' WHERE session_id = ?1"),
            ..Opts::default()
        },
    );
    p.wait_exit(Duration::from_secs(20));
    assert!(p.calls("open").is_empty());
    assert!(p.screen_text().contains("the stored launch does not parse"), "{}", p.screen_text());
}

#[test]
fn a_409_stale_pane_exits_at_once() {
    let p = Pane::start("stale", Opts::default());
    p.wait_call("child", 1, Duration::from_secs(30));
    let kids = p.child_pids();
    p.sql("UPDATE pane_sessions SET pane_run_id = 'another-run' WHERE session_id = ?1");
    p.wait_exit(Duration::from_secs(40));
    assert!(p.screen_text().contains("another pane took over"), "{}", p.screen_text());
    for k in kids {
        wait_until("the vendor CLI ended with the pane", Duration::from_secs(5), || !alive(k));
    }
}

#[test]
fn the_stub_marker_is_in_a_stub_build_and_not_in_a_plain_one() {
    let st = setup();
    let stub = std::fs::read(&st.pane).unwrap();
    assert!(k2_core::pane::is_test_build(&stub), "a stub-driver build carries the marker");
    let plain = k2_core::test_env::built_workspace_bin("k5-agent", "k5-agent");
    let plain = std::fs::read(plain).unwrap();
    assert!(!k2_core::pane::is_test_build(&plain), "a plain build has no stub");
}

// ── behaviour ──────────────────────────────────────────────────────────

/// A message delivered while the person has half-typed text
/// reaches the driver whole, and the text stays in the box.
#[test]
fn t1_a_delivery_while_typing_arrives_whole_and_the_box_keeps_its_text() {
    let p = Pane::start("t1", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("half typed words");
    p.wait_screen("› half typed words", Duration::from_secs(5));
    let message = format!("a whole message from k2 msg, {} long", "x".repeat(3000));
    let seq = p.deliver("m_t1", &message);
    let st = p.wait_call("start_turn", 1, Duration::from_secs(20));
    assert_eq!(st[0]["text"], message, "whole");
    assert_eq!(st[0]["delivery_id"], "m_t1");
    wait_until("accepted", Duration::from_secs(10), || p.acks_for(seq).iter().any(|a| a["kind"] == "accepted"));
    p.wait_screen("Idle", Duration::from_secs(10));
    let rows = p.screen();
    let input = rows.iter().rev().find(|r| r.starts_with("› ")).cloned().unwrap_or_default();
    assert_eq!(input.trim_end(), "› half typed words", "the box still holds the half-typed text:\n{}", rows.join("\n"));
    // And Enter sends it then.
    p.type_text("\r");
    let st = p.wait_call("start_turn", 2, Duration::from_secs(10));
    assert_eq!(st[1]["text"], "half typed words");
}

/// Reasoning, a tool call and 2,000 lines of output: all of it in
/// the screen plus scrollback, in order, with gutter marks, nothing folded
/// or summarised.
#[test]
fn t34_the_full_stream_is_in_scrollback_in_order() {
    let scenario = json!({"turns": [[
        {"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:think", "status": "completed",
            "body": {"kind": "reasoning", "text": "thinking line one\nthinking line two"}}}},
        {"stream": {"item": "$TURN:out", "command": "seq-like 2000", "lines": 2000, "prefix": "output line "}},
        agent_message("$TURN:msg", "all done here")
    ]]});
    let p = Pane::start("t34", Opts { scenario, rows: 40, cols: 100, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_t34", "show me everything");
    p.wait_call("turn_ended", 1, Duration::from_secs(60));
    p.wait_screen("all done here", Duration::from_secs(20));
    let h = p.history();
    let find = |needle: &str, from: usize| h[from..].iter().position(|r| r == needle).map(|i| i + from);
    let mut at = find("› show me everything", 0).expect("the turn's message");
    at = find("· thinking line one", at).expect("reasoning, dim gutter");
    at = find("· thinking line two", at).expect("reasoning line two");
    at = find("$ seq-like 2000", at).expect("the tool call's header");
    for n in 1..=2000 {
        at = find(&format!("  output line {n}"), at).unwrap_or_else(|| panic!("output line {n} missing or out of order"));
    }
    find("all done here", at).expect("the agent's message after the output, at column 0");
    let all = h.join("\n").to_lowercase();
    for marker in ["more", "folded", "truncated", "summar"] {
        assert!(!all.contains(marker), "a {marker:?} marker in the scrollback");
    }
}

/// Text typed while output streams reaches the driver (here as a
/// turn: the stub cannot steer, so it waits for the turn's end), and Esc
/// interrupts within one second.
#[test]
fn t35_typing_while_streaming_reaches_the_agent_and_esc_interrupts_fast() {
    let scenario = json!({"turns": [[{"stream_until_interrupt": {"item": "$TURN:out", "command": "tail -f log", "every_ms": 20}}]]});
    let p = Pane::start("t35", Opts { scenario, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_t35", "stream something");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    p.wait_screen("tick 5", Duration::from_secs(10));
    p.type_text("and then this\r");
    p.wait_screen("1 queued", Duration::from_secs(5));
    assert_eq!(p.calls("start_turn").len(), 1, "held for the turn's end");
    let esc_at = k2_core::pane::now_ms();
    p.type_text("\x1b");
    let ended = p.wait_call("turn_ended", 1, Duration::from_secs(5));
    let interrupt = &p.calls("interrupt")[0];
    assert!(interrupt["at_ms"].as_i64().unwrap() - esc_at < 1000, "Esc reached the driver within a second");
    assert!(ended[0]["at_ms"].as_i64().unwrap() - esc_at < 1000, "and the turn ended within a second");
    assert_eq!(ended[0]["outcome"], "interrupted");
    let st = p.wait_call("start_turn", 2, Duration::from_secs(10));
    assert_eq!(st[1]["text"], "and then this", "the typed text became the next turn");
}

/// The daemon goes away in the middle of a turn and comes back: every
/// event is stored once and in order, and the pane said hello again with
/// the same secret (the session stays live; a new secret would end it).
#[test]
fn a_daemon_outage_mid_turn_loses_and_repeats_nothing() {
    let mut steps = Vec::new();
    for i in 0..40 {
        steps.push(agent_message(&format!("$TURN:m{i}"), &format!("message {i}")));
        steps.push(json!({"sleep_ms": 50}));
    }
    let p = Pane::start("outage", Opts { scenario: json!({ "turns": [steps] }), headless: true, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_out", "a long turn");
    wait_until("some events stored", Duration::from_secs(20), || p.events().len() >= 5);
    // The daemon goes away: its socket can't be reached.
    let away = p.sock.with_extension("away");
    std::fs::rename(&p.sock, &away).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    let during = p.events().len();
    std::fs::rename(&away, &p.sock).unwrap();
    p.wait_call("turn_ended", 1, Duration::from_secs(30));
    wait_until("the turn's end stored", Duration::from_secs(60), || p.event_kinds().iter().any(|k| k == "turn_ended"));
    let ev = p.events();
    let seqs: Vec<u64> = ev.iter().map(|(s, _)| *s).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "stored once each, in order: {seqs:?}");
    let messages: Vec<String> = ev
        .iter()
        .filter(|(_, b)| b["kind"] == "item" && b["item"]["body"]["kind"] == "agent_message")
        .map(|(_, b)| b["item"]["body"]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(messages, (0..40).map(|i| format!("message {i}")).collect::<Vec<_>>(), "none lost, none twice");
    assert!(during < ev.len(), "events arrived after the outage");
    let hellos = p.recs("hello");
    assert!(hellos.len() >= 2, "a hello after the outage: {hellos:?}");
    assert!(hellos[1..].iter().all(|h| !h.first), "the later hello presented the bound secret");
    assert_eq!(p.row().state, PaneState::Live, "the same secret: the session is still live");
}

/// The raw CLI: `raw_open`, the vendor's app runs in this PTY (polling and
/// acking go on: a delivery meanwhile is refused for the typed path), and on
/// its exit `raw_closed`, a poll, and the protocol session again.
#[test]
fn the_raw_cli_opens_polls_meanwhile_and_comes_back() {
    let p = Pane::start("raw", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("\x0f");
    p.wait_screen("1 raw CLI", Duration::from_secs(5));
    p.type_text("1");
    p.wait_screen("RAW-CLI-RAN", Duration::from_secs(10));
    wait_until("raw_open stored", Duration::from_secs(10), || p.event_kinds().iter().any(|k| k == "raw_open"));
    assert_eq!(p.calls("close").len(), 1, "the protocol child was ended first");
    wait_until("the session is raw", Duration::from_secs(5), || p.row().state == PaneState::Raw);
    assert!(!p.session.keeps_screen_on_resize(), "raw_open: resizes clear for the vendor's app");
    let seq = p.deliver("m_raw", "while raw");
    wait_until("the delivery acked while raw", Duration::from_secs(30), || !p.acks_for(seq).is_empty());
    let ack = &p.acks_for(seq)[0];
    assert_eq!((ack["kind"].as_str(), ack["reason"].as_str()), (Some("refused"), Some("the raw CLI is open")));
    let closed_after = k2_core::pane::now_ms();
    p.type_text("\r");
    wait_until("raw_closed stored", Duration::from_secs(10), || p.event_kinds().iter().any(|k| k == "raw_closed"));
    wait_until("the session is live again", Duration::from_secs(10), || p.row().state == PaneState::Live);
    assert!(p.session.keeps_screen_on_resize(), "raw_closed: the printed screen is kept again");
    let poll = p.row().last_poll_at_ms.unwrap_or(0);
    assert!(poll >= closed_after, "a poll after raw_closed");
    p.wait_call("open", 2, Duration::from_secs(10));
    p.wait_call("new_session", 2, Duration::from_secs(10));
    p.wait_screen("Idle", Duration::from_secs(10));
    let kinds = p.event_kinds();
    let open = kinds.iter().position(|k| k == "raw_open").unwrap();
    let closed = kinds.iter().position(|k| k == "raw_closed").unwrap();
    assert!(open < closed);
}

/// The "Waiting on you" band, display only: the band shows, a number key is
/// ordinary typing (no answer from the pane, no `approval_closed` of its
/// own), the answer comes from the Thread, the band closes with one
/// scrollback line, and a second answer to the same request is refused.
#[test]
fn the_waiting_band_shows_and_the_thread_answers_it() {
    let scenario = json!({"turns": [[
        {"ask": {"request_id": "req-1", "title": "Run the migration?", "options": [["a", "Allow once"], ["b", "Always allow"], ["c", "Deny"]]}},
        {"end": "ok"}
    ]]});
    let p = Pane::start("band", Opts { scenario, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_band", "do the migration");
    p.wait_screen("Waiting on you", Duration::from_secs(20));
    p.wait_screen("▌ Run the migration?", Duration::from_secs(5));
    p.wait_screen("▌ Allow once · Always allow · Deny", Duration::from_secs(5));
    p.wait_screen("▌ Answer on the card in the Thread.", Duration::from_secs(5));
    p.type_text("2");
    p.wait_screen("› 2", Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(500));
    assert!(p.calls("respond").is_empty(), "the pane does not answer the band itself");
    let seq = k2_core::pane::commands::enqueue(
        &p.sid,
        &Command::Answer { request_id: "req-1".into(), option_id: Some("b".into()), text: None, answered_by: Some("Sam Example".into()) },
    )
    .expect("enqueue the Thread's answer");
    let r = p.wait_call("respond", 1, Duration::from_secs(20));
    assert_eq!((r[0]["request_id"].as_str(), r[0]["option_id"].as_str()), (Some("req-1"), Some("b")));
    wait_until("the answer acked", Duration::from_secs(10), || p.acks_for(seq).iter().any(|a| a["kind"] == "accepted"));
    p.wait_call("turn_ended", 1, Duration::from_secs(10));
    wait_until("the answered line", Duration::from_secs(10), || {
        p.history().iter().any(|r| r == "▌ Answered: Always allow (Sam Example, in the Thread)")
    });
    assert!(!p.screen_text().contains("Waiting on you"), "the band closed");
    let again = k2_core::pane::commands::enqueue(
        &p.sid,
        &Command::Answer { request_id: "req-1".into(), option_id: Some("a".into()), text: None, answered_by: None },
    )
    .expect("enqueue a second answer");
    wait_until("the second answer acked", Duration::from_secs(30), || !p.acks_for(again).is_empty());
    let ack = &p.acks_for(again)[0];
    assert_eq!((ack["kind"].as_str(), ack["reason"].as_str()), (Some("refused"), Some("already answered")));
    assert_eq!(p.calls("respond").len(), 1);
    assert!(
        !p.event_kinds().iter().any(|k| k == "approval_closed"),
        "the pane sends no approval_closed of its own"
    );
    // The typed "2" is still in the box.
    p.wait_screen("› 2", Duration::from_secs(5));
}

/// A resize redraws the live region only: what was printed stays exactly
/// as it was, on the screen and in scrollback, once each (a
/// pane session keeps its screen on a resize). 120 to 80 columns, then 100.
#[test]
fn a_resize_leaves_printed_history_alone() {
    let scenario = json!({"turns": [[agent_message("$TURN:a", "first printed line\nsecond printed line\nthird printed line")]]});
    let p = Pane::start("resize", Opts { scenario, cols: 120, rows: 30, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_rs", "print three lines");
    p.wait_call("turn_ended", 1, Duration::from_secs(20));
    p.wait_screen("third printed line", Duration::from_secs(10));
    p.wait_screen("Idle", Duration::from_secs(10));
    let printed = |h: &[String]| -> Vec<String> {
        h.iter().filter(|r| r.starts_with("› print") || r.contains("printed line")).cloned().collect()
    };
    let before = printed(&p.history());
    assert_eq!(before, vec!["› print three lines", "first printed line", "second printed line", "third printed line"]);
    for (w, h) in [(80, 30), (100, 24)] {
        p.session.resize(w, h);
        std::thread::sleep(Duration::from_millis(800));
        p.wait_screen("Idle", Duration::from_secs(10));
        let after = p.history();
        assert_eq!(printed(&after), before, "printed lines kept, once each, after a resize to {w}x{h}:\n{}", after.join("\n"));
        let idle_rows = p.screen().iter().filter(|r| r.starts_with("Idle")).count();
        assert_eq!(idle_rows, 1, "one status line, redrawn:\n{}", p.screen_text());
    }
}

/// A pane that dies while raw leaves the session clearing on resize until
/// a new hello says otherwise.
#[test]
fn a_pane_that_dies_while_raw_leaves_the_session_clearing() {
    let p = Pane::start("raw-death", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("\x0f");
    p.wait_screen("1 raw CLI", Duration::from_secs(5));
    p.type_text("1");
    p.wait_screen("RAW-CLI-RAN", Duration::from_secs(10));
    wait_until("raw", Duration::from_secs(10), || !p.session.keeps_screen_on_resize());
    // SAFETY: the pane this test started.
    unsafe { libc::kill(p.pid, libc::SIGKILL) };
    wait_until("the session marked dead", Duration::from_secs(30), || p.row().state == PaneState::Dead);
    assert!(!p.session.keeps_screen_on_resize(), "still clearing after the death while raw");
}

fn ended_on(signal: i32, name: &str) {
    let p = Pane::start(name, Opts::default());
    p.wait_call("child", 1, Duration::from_secs(30));
    let kids = p.child_pids();
    assert!(kids.iter().all(|k| alive(*k)));
    // SAFETY: the pane this test started.
    unsafe { libc::kill(p.pid, signal) };
    p.wait_exit(Duration::from_secs(10));
    for k in kids {
        wait_until("the vendor CLI ended", Duration::from_secs(5), || !alive(k));
    }
}

#[test]
fn sigterm_to_the_pane_ends_the_vendor_cli() {
    ended_on(libc::SIGTERM, "term");
}

#[test]
fn sighup_to_the_pane_ends_the_vendor_cli() {
    ended_on(libc::SIGHUP, "hup");
}

/// Headless: the same flows with no drawing. A failed handshake (below)
/// exits non-zero: no raw fallback without a person.
#[test]
fn headless_runs_the_same_flows() {
    let p = Pane::start("headless", Opts { headless: true, scenario: json!({"turns": [[agent_message("$TURN:a", "headless reply")]]}), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    let seq = p.deliver("m_hl", "work without a screen");
    let st = p.wait_call("start_turn", 1, Duration::from_secs(20));
    assert_eq!(st[0]["text"], "work without a screen");
    wait_until("accepted", Duration::from_secs(10), || p.acks_for(seq).iter().any(|a| a["kind"] == "accepted"));
    wait_until("the turn's end stored", Duration::from_secs(20), || p.event_kinds().iter().any(|k| k == "turn_ended"));
    assert!(!p.screen_text().contains("Idle"), "no status line when headless");
}

#[test]
fn headless_a_failed_handshake_exits_non_zero() {
    let p = Pane::start(
        "headless-fail",
        Opts { headless: true, scenario: json!({"open_error": {"kind": "handshake_failed", "message": "no initialize reply"}}), ..Opts::default() },
    );
    p.wait_exit(Duration::from_secs(30));
    wait_until("the error stored", Duration::from_secs(10), || p.event_kinds().iter().any(|k| k == "error"));
    assert!(!p.event_kinds().iter().any(|k| k == "raw_open"), "no raw fallback headless");
    assert!(p.screen_text().contains("the agent did not start"), "{}", p.screen_text());
}

// ── the raw CLI and a dead session, end to end ──────────────────────────────

/// The usual fallback case: the wake's first message is queued before
/// the pane says hello, the handshake fails, the raw CLI takes over: the
/// message is refused for the typed path, never lost.
#[test]
fn a_held_wake_message_is_refused_for_the_raw_cli_when_the_handshake_fails() {
    let p = Pane::start(
        "fallback",
        Opts {
            scenario: json!({"open_error": {"kind": "handshake_failed", "message": "no initialize reply"}}),
            record_after: Duration::from_millis(300),
            ..Opts::default()
        },
    );
    // Queued while the pane is still being answered `not_ready`.
    let seq = p.deliver("m_wake", "the wake's first message");
    p.wait_screen("RAW-CLI-RAN", Duration::from_secs(30));
    wait_until("the held message acked", Duration::from_secs(30), || !p.acks_for(seq).is_empty());
    let ack = &p.acks_for(seq)[0];
    assert_eq!((ack["kind"].as_str(), ack["reason"].as_str()), (Some("refused"), Some("the raw CLI is open")));
    let kinds = p.event_kinds();
    assert!(kinds.iter().any(|k| k == "raw_open"), "{kinds:?}");
    p.type_text("\r");
    p.wait_exit(Duration::from_secs(20));
}

/// The second Esc (here: a cancel the agent ignores for a second) stops
/// the turn, never the session: the vendor process ends, the same vendor
/// session is resumed, one dim line says so, and the status goes Stopped
/// then Idle.
#[test]
fn a_stopped_turn_resumes_the_same_session() {
    let scenario = json!({
        "capabilities": {"resume": true},
        "ignore_interrupt": true,
        "turns": [[{"stream_until_interrupt": {"item": "$TURN:out", "command": "busy work", "every_ms": 30}}]]
    });
    // A one-second cancel grace for the test (the profile's default is 10 s).
    let p = Pane::start("stop", Opts { scenario, launch: json!({"profile": {"no_response_timeout_secs": 60, "cancel_grace_secs": 1}}), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_stop", "work until stopped");
    p.wait_screen("tick 3", Duration::from_secs(20));
    p.type_text("\x1b");
    p.wait_call("interrupt", 1, Duration::from_secs(5));
    // Not honoured within the grace: the pane stops the turn itself.
    p.wait_call("close", 1, Duration::from_secs(5));
    let resume = p.wait_call("resume", 1, Duration::from_secs(10));
    assert!(resume[0]["vendor_session_id"].as_str().unwrap_or("").starts_with("57ab0000-0000-4000-8000-"), "the same session: {resume:?}");
    assert_eq!(p.calls("new_session").len(), 1, "never a new session when it can resume");
    p.wait_screen("Idle", Duration::from_secs(10));
    assert!(
        p.history().iter().any(|r| r == "· Stopped. Same session, ready for your next message."),
        "{}",
        p.history().join("\n")
    );
    wait_until("the turn's end stored once", Duration::from_secs(10), || {
        p.events().iter().filter(|(_, b)| b["kind"] == "turn_ended").count() == 1
    });
}

/// ^D never closes the agent: a flash in the status line, nothing printed.
#[test]
fn ctrl_d_does_not_close_the_agent() {
    let p = Pane::start("ctrl-d", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("\x04");
    p.wait_screen("^D doesn't close the agent", Duration::from_secs(5));
    std::thread::sleep(Duration::from_secs(3));
    assert!(alive(p.pid), "the pane is still running");
    assert!(!p.screen_text().contains("^D doesn't close"), "the flash went after about two seconds");
    assert!(!p.history().iter().any(|r| r.contains("^D doesn't close")), "never in scrollback");
}

// ── a fake daemon, for what the real one doesn't say yet ───────────────

#[derive(Default)]
struct FakeState {
    mode: FakeMode,
    stored: Vec<(u64, Value)>,
    last_stored_seq: u64,
    hellos: Vec<Value>,
    acks: Vec<Value>,
    commands: Vec<Value>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum FakeMode {
    #[default]
    Up,
    /// Every request: 503 `not_ready`.
    NotReady,
    /// Polls: 403 `ended`.
    Ended,
}

struct Fake {
    path: PathBuf,
    state: Arc<Mutex<FakeState>>,
}

impl Fake {
    fn start(name: &str, launch: Value) -> Fake {
        use std::io::{Read, Write};
        let path = setup().home.join(format!("fake-{name}.sock"));
        let _ = std::fs::remove_file(&path);
        let l = std::os::unix::net::UnixListener::bind(&path).expect("bind the fake daemon");
        let state = Arc::new(Mutex::new(FakeState::default()));
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut s) = conn else { continue };
                let st = Arc::clone(&st);
                let launch = launch.clone();
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut b = [0u8; 8192];
                    let (head, body) = loop {
                        let Ok(n) = s.read(&mut b) else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&b[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                            let len: usize = head
                                .lines()
                                .find_map(|l| l.strip_prefix("Content-Length: ").map(|v| v.trim().parse().unwrap_or(0)))
                                .unwrap_or(0);
                            while buf.len() < pos + 4 + len {
                                let Ok(n) = s.read(&mut b) else { return };
                                if n == 0 {
                                    return;
                                }
                                buf.extend_from_slice(&b[..n]);
                            }
                            break (head, buf[pos + 4..pos + 4 + len].to_vec());
                        }
                    };
                    let target = head.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("").to_owned();
                    let path = target.split('?').next().unwrap_or("").to_owned();
                    let (status, reply) = {
                        let mut g = st.lock().unwrap();
                        match (g.mode, path.as_str()) {
                            (FakeMode::NotReady, _) => (503, json!({"error_kind": "not_ready", "message": "not ready; retry", "retry_after_ms": 50})),
                            (FakeMode::Ended, "/pane/commands") => (403, json!({"error_kind": "ended", "message": "the owner stopped this session"})),
                            (_, "/pane/hello") => {
                                g.hellos.push(serde_json::from_slice(&body).unwrap_or(Value::Null));
                                (200, json!({"contract_version": 1, "last_stored_seq": g.last_stored_seq, "next_command_seq": 1,
                                    "settings": {"trace_enabled": false}, "launch": launch}))
                            }
                            (_, "/pane/events") => {
                                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                                for e in req["events"].as_array().cloned().unwrap_or_default() {
                                    let q = e["seq"].as_u64().unwrap_or(0);
                                    if q > g.last_stored_seq {
                                        g.last_stored_seq = q;
                                        g.stored.push((q, e));
                                    }
                                }
                                (200, json!({"stored_through": g.last_stored_seq, "rejected": []}))
                            }
                            (_, "/pane/commands") => {
                                let cmds = std::mem::take(&mut g.commands);
                                drop(g);
                                if cmds.is_empty() {
                                    std::thread::sleep(Duration::from_millis(200));
                                }
                                (200, json!({ "commands": cmds }))
                            }
                            (_, "/pane/ack") => {
                                g.acks.push(serde_json::from_slice(&body).unwrap_or(Value::Null));
                                (204, Value::Null)
                            }
                            _ => (404, json!({"error": "no such route"})),
                        }
                    };
                    let body = if reply.is_null() { String::new() } else { reply.to_string() };
                    let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
                });
            }
        });
        Fake { path, state }
    }

    fn with<R>(&self, f: impl FnOnce(&mut FakeState) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }
}

fn fake_launch(dir_name: &str) -> Value {
    let dir = setup().home.join(format!("t-{dir_name}"));
    json!({
        "harness": "stub",
        "protocol_argv": ["/bin/sh", "-c", format!("env > '{0}/child_env.part' && mv '{0}/child_env.part' '{0}/child_env'; exec sleep 600", dir.display())],
        "raw_argv": ["/bin/sh", "-c", "echo RAW-CLI-RAN; read line"],
        "approval_mode": "never",
        "profile": {"no_response_timeout_secs": 60}
    })
}

/// 403 `ended`: the session was ended on purpose. The pane refuses what it
/// holds ("session ended"), ends the vendor CLI and its group, says so in
/// plain words and exits cleanly.
#[test]
fn an_ended_session_ends_the_agent_and_exits_cleanly() {
    let fake = Fake::start("ended", fake_launch("ended"));
    let p = Pane::start("ended", Opts { hook_sock: Some(fake.path.clone()), ..Opts::default() });
    p.wait_call("child", 1, Duration::from_secs(30));
    let kids = p.child_pids();
    fake.with(|s| s.mode = FakeMode::Ended);
    p.wait_exit(Duration::from_secs(20));
    for k in kids {
        wait_until("the vendor CLI ended", Duration::from_secs(5), || !alive(k));
    }
    assert!(p.screen_text().contains(&format!("This session was ended in {}.", k2_core::brand::PRODUCT_NAME)), "{}", p.screen_text());
}

/// Against the real daemon link: the watchdog ends a session
/// whose pane is alive (its own call, `report_death` with the recorded
/// child). The cache keeps the child, so the pane's next request is
/// answered 403 `ended`, never 503: the pane ends the vendor CLI and exits
/// (on 503 it would detach and retry for ever).
#[test]
fn a_watchdog_dead_session_ends_its_live_pane() {
    let p = Pane::start("wd-dead", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    let kids = p.child_pids();
    assert!(!kids.is_empty(), "the stub started its child");
    let child = p.row().pty;
    let ended = k2_daemon::pane_link::death::report_death(
        &p.sid,
        sessions::reason::NO_POLL,
        k2_daemon::pane_link::death::Which::Child(child),
    );
    assert_eq!(ended, Ok(true));
    p.wait_exit(Duration::from_secs(30));
    for k in kids {
        wait_until("the vendor CLI ended", Duration::from_secs(5), || !alive(k));
    }
    let screen = p.screen_text();
    assert!(screen.contains(&format!("This session was ended in {}.", k2_core::brand::PRODUCT_NAME)), "{screen}");
    assert!(!screen.contains("Lost the link"), "never detached on a 503: {screen}");
    assert_eq!(p.recs("dead").len(), 1, "told once");
}

/// Nothing but 503s mid-session: the pane detaches. The agent keeps
/// running and keeps being driven here (a typed message becomes a turn and
/// streams), a band says the link is lost, nothing is sent; when the
/// daemon answers again, the pane resyncs with the same secret and the
/// band goes. (The link's timing is shortened for this stub build.)
#[test]
fn a_lost_link_detaches_the_agent_keeps_running_and_it_resyncs() {
    let fake = Fake::start("detach", fake_launch("detach"));
    let scenario = json!({"turns": [[agent_message("$TURN:a", "still working while detached")]]});
    let p = Pane::start(
        "detach",
        Opts {
            scenario,
            hook_sock: Some(fake.path.clone()),
            env: vec![("K5_AGENT_STUB_LINK_TIMING", "1500,500".into())],
            ..Opts::default()
        },
    );
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    wait_until("the session event stored", Duration::from_secs(10), || fake.with(|s| !s.stored.is_empty()));
    fake.with(|s| s.mode = FakeMode::NotReady);
    p.wait_screen(&format!("Lost the link to {}.", k2_core::brand::PRODUCT_NAME), Duration::from_secs(20));
    let stored_before = fake.with(|s| s.last_stored_seq);
    p.type_text("keep going\r");
    let st = p.wait_call("start_turn", 1, Duration::from_secs(10));
    assert_eq!(st[0]["text"], "keep going", "the agent is still driven locally");
    p.wait_screen("still working while detached", Duration::from_secs(10));
    assert!(alive(p.pid), "never exits on a lost link");
    assert!(p.child_pids().iter().all(|k| alive(*k)), "the vendor CLI keeps running");
    assert_eq!(fake.with(|s| s.last_stored_seq), stored_before, "nothing sent while detached");
    fake.with(|s| s.mode = FakeMode::Up);
    wait_until("the warning goes", Duration::from_secs(20), || !p.screen_text().contains("Lost the link"));
    let back = format!("· Link to {} back.", k2_core::brand::PRODUCT_NAME);
    assert!(p.history().iter().any(|r| *r == back), "one dim line when the link is back");
    wait_until("the turn resent after the outage", Duration::from_secs(20), || {
        fake.with(|s| s.stored.iter().any(|(_, e)| e["body"]["kind"] == "turn_ended"))
    });
    fake.with(|s| {
        let seqs: Vec<u64> = s.stored.iter().map(|(q, _)| *q).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "once each, in order: {seqs:?}");
        assert!(s.hellos.len() >= 2);
        let secret = s.hellos[0]["link_secret"].clone();
        assert!(s.hellos[1..].iter().all(|h| h["link_secret"] == secret && h.get("claim").is_none()), "the same secret");
    });
}

// ── captures of what the pane sends ─────────────────────────────────────────────

/// Writes what the pane sends, ANSI kept (`*.ansi`, and `*.escapes.txt`
/// with the escapes visible), and the screen and scrollback as text, for
/// looking at: one turn with reasoning, a shell call streaming output, a `•`
/// tool call, a diff and a CLI-name line; the waiting band; the status line
/// at full width and at 60 columns; the same turn after a resize from 120
/// to 80 columns. Into `K5_S2A_CAPTURE_DIR`, else the test's temp folder.
#[test]
fn captures_for_k2_design() {
    let cli = k2_core::brand::CLI_NAME;
    let scenario = json!({"turns": [
        [
            {"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:think", "status": "completed",
                "body": {"kind": "reasoning", "text": "The build fails in parser.rs.\nRead the file, then fix the match arm."}}}},
            {"stream": {"item": "$TURN:sh", "command": "cargo test -p parser", "lines": 6, "prefix": "test parser::case_"}},
            {"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:read", "status": "completed",
                "body": {"kind": "tool_call", "tool": "Read", "title": "Read a file", "input": {"path": "src/parser.rs"}, "paths": ["src/parser.rs"]}}}},
            {"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:edit", "status": "completed",
                "body": {"kind": "file_edit", "path": "src/parser.rs", "change": {"kind": "unified_diff",
                    "diff": "@@ -40,3 +40,3 @@\n     match tok {\n-        Tok::Eof => None,\n+        Tok::Eof => return Ok(None),\n     }\n"}}}}},
            {"emit": {"kind": "item", "turn_id": "$TURN", "item": {"id": "$TURN:k5", "status": "completed",
                "body": {"kind": "tool_call", "tool": "bash", "title": "Run", "input": {"command": format!("{} msg k2 \"parser fixed\"", cli)},
                    "output": "{\"ok\":true,\"delivered\":\"accepted\"}\n"}}}},
            agent_message("$TURN:msg", "Fixed: Eof now returns Ok(None). All six parser tests pass.")
        ],
        [
            {"ask": {"request_id": "req-cap", "title": "Run the database migration on the staging box?",
                "detail": "migrate --to 0340", "options": [["a", "Allow once"], ["b", "Always allow"], ["c", "Deny"]]}},
            {"end": "ok"}
        ]
    ]});
    let out_dir = std::env::var_os("K5_S2A_CAPTURE_DIR").map(PathBuf::from).unwrap_or_else(|| setup().home.join("captures"));
    std::fs::create_dir_all(&out_dir).unwrap();
    let tee = setup().home.join("captures-tee.ansi");
    let _ = std::fs::remove_file(&tee);
    let p = Pane::start(
        "captures",
        Opts { scenario, cols: 120, rows: 36, env: vec![("K5_AGENT_STUB_TEE", tee.display().to_string())], ..Opts::default() },
    );
    let tee_len = || std::fs::metadata(&tee).map(|m| m.len() as usize).unwrap_or(0);
    let save = |name: &str, from: usize, p: &Pane| {
        let bytes = std::fs::read(&tee).unwrap_or_default();
        let part = &bytes[from.min(bytes.len())..];
        std::fs::write(out_dir.join(format!("{name}.ansi")), part).unwrap();
        let visible = String::from_utf8_lossy(part).replace('\u{1b}', "␛");
        std::fs::write(out_dir.join(format!("{name}.escapes.txt")), visible).unwrap();
        std::fs::write(out_dir.join(format!("{name}.screen.txt")), p.history().join("\n")).unwrap();
    };
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    let start = tee_len();
    p.deliver("m_cap1", "The parser build fails. Fix it and tell k2 when done.");
    p.wait_call("turn_ended", 1, Duration::from_secs(20));
    p.wait_screen("All six parser tests pass.", Duration::from_secs(10));
    p.wait_screen("Idle", Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(300));
    save("1-turn-120-cols", start, &p);
    let h = p.history();
    for line in ["· The build fails in parser.rs.", "$ cargo test -p parser", "  test parser::case_6", "± src/parser.rs"] {
        assert!(h.iter().any(|r| r == line), "{line:?} missing:\n{}", h.join("\n"));
    }
    assert!(h.iter().any(|r| r == "• Read src/parser.rs"), "{}", h.join("\n"));
    assert!(h.iter().any(|r| r.starts_with(&format!("{} › msg k2", cli))), "the CLI's name is not repeated:\n{}", h.join("\n"));
    assert!(h.iter().any(|r| r == "+         Tok::Eof => return Ok(None),"), "{}", h.join("\n"));

    // The waiting band.
    let start = tee_len();
    p.deliver("m_cap2", "Migrate staging.");
    p.wait_screen("Answer on the card in the Thread.", Duration::from_secs(20));
    std::thread::sleep(Duration::from_millis(300));
    save("2-waiting-band", start, &p);
    std::fs::write(out_dir.join("2-waiting-band.visible.txt"), p.screen_text()).unwrap();
    k2_core::pane::commands::enqueue(&p.sid, &Command::Answer { request_id: "req-cap".into(), option_id: Some("a".into()), text: None, answered_by: Some("Sam Example".into()) })
        .expect("answer");
    p.wait_call("turn_ended", 2, Duration::from_secs(20));
    p.wait_screen("Idle", Duration::from_secs(10));

    // The status line at full width, at 60 columns, and narrower (the
    // drop order: tokens, then the model, then the provider).
    let status_row = |p: &Pane| p.screen().into_iter().filter(|r| r.starts_with("Idle")).last().unwrap_or_default();
    std::fs::write(out_dir.join("3-status-120-cols.txt"), status_row(&p)).unwrap();
    let start = tee_len();
    p.session.resize(60, 36);
    std::thread::sleep(Duration::from_millis(800));
    p.wait_screen("Idle", Duration::from_secs(10));
    std::fs::write(out_dir.join("3-status-60-cols.txt"), status_row(&p)).unwrap();
    save("3-after-resize-to-60", start, &p);
    let mut narrow = String::new();
    for w in [50u16, 42, 34, 26] {
        p.session.resize(w, 36);
        std::thread::sleep(Duration::from_millis(600));
        p.wait_screen("Idle", Duration::from_secs(10));
        narrow.push_str(&format!("{w:>3} cols | {}\n", status_row(&p)));
    }
    std::fs::write(out_dir.join("3-status-narrowing.txt"), narrow).unwrap();

    // The same turn after a resize from 120 to 80 columns.
    p.session.resize(120, 36);
    std::thread::sleep(Duration::from_millis(800));
    let start = tee_len();
    p.session.resize(80, 36);
    std::thread::sleep(Duration::from_millis(800));
    p.wait_screen("Idle", Duration::from_secs(10));
    save("4-turn-after-resize-120-to-80", start, &p);
    assert!(p.history().iter().any(|r| r == "• Read src/parser.rs"), "the turn kept after the resize");
}

// ── S4a: turns in for live pane sessions ───────────────────────────────
//
// These use this file's harness (the stub pane in a real PTY under k2-ptyd,
// the real link) with the deliveries sink and its worker on, and reach the
// cascade through its public entry points. "No keys" is read from the
// stub's log: every turn it started carries a delivery id (a typed line
// would be the person's, with none), and the pane's input box is empty.

fn s4a() {
    static ON: OnceLock<()> = OnceLock::new();
    setup();
    ON.get_or_init(|| {
        sink::register(Arc::new(k2_daemon::pane_deliveries::sink::Sink));
        // S5a: the pane's events reach its activity row, as at daemon boot.
        sink::register(Arc::new(k2_daemon::pane_activity::Sink));
        k2_daemon::pane_deliveries::worker::start();
    });
}

fn state_of(sid: &str, seq: u64) -> Option<k5_agent_link::DeliveryState> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::pane::commands::get(&conn, sid, seq).unwrap().map(|c| c.state)
}

fn command(sid: &str, seq: u64) -> k2_core::pane::commands::CommandState {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::pane::commands::get(&conn, sid, seq).unwrap().expect("the command")
}

/// Every command of `sid` with its delivery state, oldest first (for a
/// timeout's message).
fn commands_seen(sid: &str) -> String {
    (1..=newest_seq(sid)).map(|seq| format!("{seq}:{:?}", state_of(sid, seq))).collect::<Vec<_>>().join(" ")
}

/// The newest command's number for `sid`; 0 before the first.
fn newest_seq(sid: &str) -> u64 {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM pane_commands WHERE session_id = ?1", [sid], |r| r.get::<_, i64>(0)).unwrap() as u64
}

/// The pane's input box: the lowest row that starts with its `›` prompt
/// (rows come trimmed, so an empty box reads "›"). The status line, when
/// drawn, sits below it and never starts with `›`; the scrollback echoes a
/// turn's prompt with the same `›`, above it. Whatever the terminal's size:
/// a box that isn't drawn reads as the last echo, which is never "›".
fn input_box(p: &Pane) -> String {
    p.screen().iter().rev().find(|r| r.starts_with('›')).cloned().unwrap_or_default()
}

/// What breaks "no keys", if anything: a turn the stub started that no
/// command sent, or anything in the pane's input box.
fn keys_typed(p: &Pane) -> Option<String> {
    if let Some(st) = p.calls("start_turn").into_iter().find(|st| !st["delivery_id"].is_string()) {
        return Some(format!("a turn with no delivery id was typed in: {st}"));
    }
    let input = input_box(p);
    (input != "›").then(|| format!("{input:?} is in the pane's input box:\n{}", p.screen().join("\n")))
}

/// No keys: every turn the stub started came from a command, and the
/// pane's input box is empty.
fn assert_no_keys(p: &Pane) {
    if let Some(why) = keys_typed(p) {
        panic!("{why}");
    }
}

const LONG_TURN: u64 = 3000;

fn long_turn_then_quick() -> Value {
    json!({"turns": [[{"sleep_ms": LONG_TURN}, agent_message("$TURN:a", "first")], [agent_message("$TURN:b", "second")]]})
}

/// A message during a turn is `waiting_in_turn` and the call returns
/// at once; it is `accepted` when the turn ends. No keys.
#[test]
fn s4a_prd3_a_message_during_a_turn_waits_and_the_call_returns_at_once() {
    s4a();
    let p = Pane::start("s4a-3", Opts { scenario: long_turn_then_quick(), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_s4a3first", "first");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    let t = Instant::now();
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "second");
    assert!(t.elapsed() < Duration::from_secs(5), "the call returned at once: {:?}", t.elapsed());
    assert!(r.success, "held is success: {r:?}");
    assert_eq!(r.state.as_deref(), Some("waiting_in_turn"));
    assert!(!r.delivered(), "not delivered while it waits");
    let seq = newest_seq(&p.sid);
    let t = Instant::now();
    while !matches!(state_of(&p.sid, seq), Some(k5_agent_link::DeliveryState::Accepted | k5_agent_link::DeliveryState::TurnStarted)) {
        assert!(
            t.elapsed() < Duration::from_secs(20),
            "not accepted after the turn within 20 s: {:?}; start_turn calls: {}; commands: {}\n--- screen ---\n{}",
            state_of(&p.sid, seq),
            p.calls("start_turn").len(),
            commands_seen(&p.sid),
            p.screen_text()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!("accepted after the turn: {:?} after the call returned", t.elapsed());
    assert_no_keys(&p);
    // The check bites: a key typed into the box is caught.
    p.type_text("z");
    wait_until("the typed key in the box", Duration::from_secs(10), || input_box(&p) == "› z");
    assert!(keys_typed(&p).is_some(), "the check missed a key typed into the box:\n{}", p.screen().join("\n"));
}

/// A message to a session whose agent died is `failed` within 5
/// seconds, never delivered.
#[test]
fn s4a_prd4_a_held_message_fails_within_5_seconds_when_the_pane_dies() {
    s4a();
    let p = Pane::start("s4a-4", Opts { scenario: long_turn_then_quick(), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_s4a4first", "first");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    let held = p.deliver("m_s4a4held", "held");
    wait_until("waiting", Duration::from_secs(10), || state_of(&p.sid, held) == Some(k5_agent_link::DeliveryState::WaitingInTurn));
    // SAFETY: KILL to the pane this test started.
    unsafe { libc::kill(p.pid, libc::SIGKILL) };
    let t = Instant::now();
    wait_until("failed", Duration::from_secs(5), || state_of(&p.sid, held) == Some(k5_agent_link::DeliveryState::Failed));
    assert!(t.elapsed() < Duration::from_secs(5));
    let c = command(&p.sid, held);
    assert_eq!(c.error_kind.as_deref(), Some(k2_core::pane::commands::PROCESS_EXITED));
    // The next message is not typed into a dead pane.
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "after death");
    assert!(!r.success && !r.delivered(), "{r:?}");
}

/// The delivery half: a stalled session's delivery stays
/// `queued` (answered at once, "agent link stalled"), and is accepted after
/// the pane's next call.
#[test]
fn s4a_prd9a_a_stalled_sessions_delivery_stays_queued_then_is_accepted() {
    s4a();
    let p = Pane::start("s4a-9a", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    // Stalled once ready: a pane stopped before its `session` event
    // reached the daemon was never ready, and its delivery is
    // `starting` (S4a's rule), not `queued`.
    wait_until("the agent is ready", Duration::from_secs(10), || p.row().agent_ready_at.is_some());
    // SAFETY: STOP to the pane this test started (CONT below).
    unsafe { libc::kill(p.pid, libc::SIGSTOP) };
    let now = Instant::now();
    k2_daemon::pane_link::death::note_seen_at(&p.sid, now - Duration::from_secs(46));
    let checked = k2_daemon::pane_link::death::check_session(&p.sid, now, now - Duration::from_secs(3600), &k2_core::proc_ancestry::LiveProcessTable);
    assert_eq!(checked, Some("stalled"), "the check, {:?} after STOP; the row: {:?}", now.elapsed(), p.row().state);
    let t = Instant::now();
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "while stalled");
    assert!(t.elapsed() < Duration::from_secs(2), "no wait on a stalled link");
    assert!(r.success, "{r:?}");
    assert_eq!(
        (r.state.as_deref(), r.state_reason.as_deref()),
        (Some("queued"), Some("agent link stalled")),
        "sent {:?} after STOP, the call took {:?}; the row now: {:?}; the commands: {}",
        now.elapsed(),
        t.elapsed(),
        p.row().state,
        commands_seen(&p.sid)
    );
    let seq = newest_seq(&p.sid);
    // SAFETY: CONT to the pane this test stopped.
    unsafe { libc::kill(p.pid, libc::SIGCONT) };
    wait_until("accepted after the pane's next call", Duration::from_secs(30), || {
        matches!(state_of(&p.sid, seq), Some(k5_agent_link::DeliveryState::Accepted | k5_agent_link::DeliveryState::TurnStarted))
    });
}

/// Sent while the raw CLI is open, typed by the typed path; sent
/// after it closes, a command; and the `waiting_in_turn` case, typed by the
/// worker once the raw CLI opens.
#[test]
fn s4a_prd12_raw_is_typed_and_after_it_closes_it_is_a_command() {
    s4a();
    let p = Pane::start("s4a-12", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("\x0f");
    p.wait_screen("1 raw CLI", Duration::from_secs(5));
    p.type_text("1");
    p.wait_screen("RAW-CLI-RAN", Duration::from_secs(10));
    wait_until("the session is raw", Duration::from_secs(10), || p.row().state == PaneState::Raw);
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "typed while raw");
    assert!(r.success && r.state.is_none(), "a typed delivery: {r:?}");
    p.wait_screen("RAW-CLI-DONE", Duration::from_secs(10));
    wait_until("live again", Duration::from_secs(10), || p.row().state == PaneState::Live);
    p.wait_call("new_session", 2, Duration::from_secs(10));
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "after raw");
    assert!(r.state.is_some(), "a command again: {r:?}");
    let st = p.wait_call("start_turn", 1, Duration::from_secs(20));
    assert!(st[0]["delivery_id"].is_string());
}

#[test]
fn s4a_prd12_a_message_waiting_in_a_turn_is_typed_into_the_raw_cli_once_it_opens() {
    s4a();
    let p = Pane::start("s4a-12w", Opts { scenario: long_turn_then_quick(), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.record_message("m_s4a12first");
    p.deliver("m_s4a12first", "first");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "typed after the turn");
    assert_eq!(r.state.as_deref(), Some("waiting_in_turn"));
    // Open the raw CLI when the turn ends ("n": don't interrupt it).
    p.type_text("\x0f");
    p.wait_screen("1 raw CLI", Duration::from_secs(5));
    p.type_text("1");
    p.type_text("n");
    p.wait_screen("RAW-CLI-RAN", Duration::from_secs(20));
    // The worker types the kept text into the raw CLI.
    p.wait_screen("RAW-CLI-DONE", Duration::from_secs(30));
    assert!(p.history().iter().any(|l| l.contains("typed after the turn")), "typed into the raw CLI");
}

/// Sign-in: a message sent during sign-in is typed nowhere,
/// stays held, and is accepted after sign-in closes.
#[test]
fn s4a_a_message_during_sign_in_is_typed_nowhere_and_taken_after() {
    s4a();
    let launch = json!({"login_argv": ["/bin/sh", "-c", "echo LOGIN-RAN; read line; echo LOGIN-GOT:$line"]});
    let p = Pane::start("s4a-signin", Opts { launch, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    p.type_text("\x0f");
    p.wait_screen("2", Duration::from_secs(5));
    p.type_text("2");
    p.wait_screen("LOGIN-RAN", Duration::from_secs(10));
    wait_until("raw for sign-in", Duration::from_secs(10), || {
        k2_core::pane::sessions::pty_cache::entry(&p.sid).and_then(|e| e.raw_for) == Some(sessions::RawFor::SignIn)
    });
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "never into a login");
    assert!(r.success, "held: {r:?}");
    // S4b: sign-in cleared agent_ready_at, so it is held as starting until
    // the agent is open again.
    assert_eq!(r.state.as_deref(), Some("starting"));
    std::thread::sleep(Duration::from_secs(2));
    assert!(!p.history().iter().any(|l| l.contains("LOGIN-GOT") || l.contains("never into a login")), "typed into the login");
    let seq = newest_seq(&p.sid);
    assert_eq!(state_of(&p.sid, seq), Some(k5_agent_link::DeliveryState::Starting), "held as starting, unacked");
    p.type_text("\r");
    p.wait_screen("LOGIN-GOT:", Duration::from_secs(10));
    wait_until("accepted after sign-in", Duration::from_secs(30), || {
        matches!(state_of(&p.sid, seq), Some(k5_agent_link::DeliveryState::Accepted | k5_agent_link::DeliveryState::TurnStarted))
    });
}

/// The delivery half: a turn that ends `failed` leaves the
/// delivery `failed` with `delivered = 1`.
#[test]
fn s4a_prd29a_a_failed_turn_fails_the_delivery_and_keeps_delivered() {
    s4a();
    let p = Pane::start("s4a-29a", Opts { scenario: json!({"turns": [[{"end": "failed"}]]}), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.record_message("m_s4a29a0001");
    let seq = p.deliver("m_s4a29a0001", "this turn fails");
    wait_until("failed", Duration::from_secs(20), || state_of(&p.sid, seq) == Some(k5_agent_link::DeliveryState::Failed));
    let d = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::deliveries::get(&conn, "m_s4a29a0001").unwrap()
    };
    assert_eq!((d.state.as_deref(), d.delivered), (Some("failed"), true));
}

/// The delivery half: with no sign-in, a held delivery fails
/// with a reason that names sign-in.
#[test]
fn s4a_prd29e_with_no_sign_in_the_delivery_fails_naming_sign_in() {
    s4a();
    let scenario = json!({"open_error": {"kind": "sign_in_required", "message": "not signed in"}});
    let p = Pane::start("s4a-29e", Opts { scenario, ..Opts::default() });
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "needs a sign-in");
    assert!(!r.success, "{r:?}");
    assert_eq!(r.state.as_deref(), Some("failed"));
    let c = command(&p.sid, newest_seq(&p.sid));
    assert_eq!(c.error_kind.as_deref(), Some("sign_in_required"));
}

/// "No keys" per entry function: each public entry that reaches the
/// chokepoint queues a command for a pane session and types nothing.
#[test]
fn s4a_no_entry_function_types_into_a_pane_session() {
    use k2_core::awareness::InjectProvider;
    s4a();
    let p = Pane::start("s4a-nokeys", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.wait_screen("Idle", Duration::from_secs(10));
    let sid = SessionId::parse(&p.sid).unwrap();
    let before = newest_seq(&p.sid);
    let r = k2_daemon::workspace_msg::send_message_to_session(&p.sid, "alice", "compose");
    assert!(r.state.is_some(), "{r:?}");
    let profile = k2_core::workspace::provider_resume::injection_profile_for_provider("grok");
    assert!(k2_daemon::workspace_msg::inject_raw_into_session_with_profile(&sid, "raw entry", Duration::from_secs(2), &profile));
    assert!(k2_daemon::pane_deliveries::deliver_bypassing(&p.sid, "[from a] one[from b] two"));
    k2_daemon::providers::DaemonInjectProvider.inject(&p.tab, b"awareness").expect("inject");
    wait_until("four commands", Duration::from_secs(10), || newest_seq(&p.sid) >= before + 4);
    p.wait_call("start_turn", 4, Duration::from_secs(60));
    assert_no_keys(&p);
    // One turn: the drained signals arrived as one start.
    assert_eq!(p.calls("start_turn").iter().filter(|s| s["text"].as_str().is_some_and(|t| t.contains("one[from b] two"))).count(), 1);
    // Slash commands and /model: refused by name, nothing queued or typed.
    let n = newest_seq(&p.sid);
    let r = k2_daemon::workspace_msg::send_message_to_session_with_command(&p.sid, "alice", "x", "/compact").unwrap();
    assert_eq!(r.reason.as_deref(), Some(k2_daemon::pane_deliveries::SLASH_REFUSED));
    assert!(r.hint.as_deref().is_some_and(|h| h.starts_with("/compact isn't available")));
    assert_eq!(k2_daemon::workspace_msg::inject_cli_command(&sid, "/model opus"), Err(k2_daemon::pane_deliveries::SLASH_REFUSED));
    assert_eq!(newest_seq(&p.sid), n, "nothing queued");
    assert_no_keys(&p);
}

/// Every typed session: no pane-session cache entry, so the branch is never
/// taken and the plain bytes are typed.
#[test]
fn s4a_a_session_that_is_not_a_pane_session_gets_the_typed_bytes() {
    s4a();
    let _rt = rt().enter();
    let id = SessionId::new();
    let session = DaemonPtySession::spawn(DaemonPtyConfig {
        session_id: id,
        program: Some("/bin/cat".into()),
        cwd: Some(std::env::temp_dir()),
        cols: 100,
        rows: 20,
        ..DaemonPtyConfig::default()
    })
    .expect("a plain session");
    v2_session_map::register(format!("tab-s4a-typed-{id}"), Arc::clone(&session));
    assert_eq!(k2_daemon::pane_deliveries::route(&id.to_string()), k2_daemon::pane_deliveries::Route::Typed);
    let r = k2_daemon::workspace_msg::send_message_to_session(&id.to_string(), "alice", "typed bytes");
    assert!(r.success && r.state.is_none(), "{r:?}");
    wait_until("the bytes", Duration::from_secs(5), || session.visible_text_rows().join("\n").contains("typed bytes"));
    session.kill();
}

/// The interrupt is a command, answered by its ack: "no turn"
/// when idle, interrupted during a turn. No Esc or Ctrl-C byte.
#[test]
fn s4a_the_interrupt_is_a_command_for_a_pane_session() {
    use k2_daemon::pane_deliveries::{interrupt, InterruptAnswer};
    s4a();
    let scenario = json!({"turns": [[{"stream_until_interrupt": {"item": "$TURN:out", "command": "tail -f log", "every_ms": 20}}]]});
    let p = Pane::start("s4a-int", Opts { scenario, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    assert_eq!(interrupt(&p.sid, Duration::from_secs(10)), InterruptAnswer::NoTurn);
    p.deliver("m_s4aint", "run");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    assert_eq!(interrupt(&p.sid, Duration::from_secs(10)), InterruptAnswer::Interrupted);
    p.wait_call("interrupt", 1, Duration::from_secs(10));
}

/// PRD §6.3a (S5b), with the real pane: a person's dismiss of a pane mid
/// turn sends the protocol's interrupt, the turn ends `interrupted`, and
/// only then is the session ended `dismissed`; it never waits out the
/// cancel grace for a pane that answers.
#[test]
fn s5b_a_dismiss_mid_turn_ends_the_turn_interrupted_before_the_session() {
    s4a();
    let scenario = json!({"turns": [[{"stream_until_interrupt": {"item": "$TURN:out", "command": "tail -f log", "every_ms": 20}}]]});
    let p = Pane::start("s5b-dismiss", Opts { scenario, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_s5bdis", "run");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    wait_until("the turn is in flight", Duration::from_secs(10), || sessions::pty_cache::entry(&p.sid).is_some_and(|e| e.turn_in_flight));
    let started = Instant::now();
    let ended = k2_daemon::pane_link::dismiss::end_dismissed(&p.sid).expect("ended");
    assert!(ended, "this call ended it");
    assert!(started.elapsed() < k2_daemon::pane_link::dismiss::DEFAULT_CANCEL_GRACE, "the turn ended; the grace never ran out");
    p.wait_call("interrupt", 1, Duration::from_secs(10));
    let row = p.row();
    assert_eq!((row.state, row.state_reason.as_deref()), (PaneState::Dead, Some("dismissed")));
    let order: Vec<(&'static str, Value)> = recs().lock().unwrap().iter().filter(|r| r.sid == p.sid).map(|r| (r.what, r.body.clone())).collect();
    let interrupted = order
        .iter()
        .position(|(w, b)| *w == "event" && b["kind"] == "turn_ended" && b["outcome"] == "interrupted")
        .unwrap_or_else(|| panic!("the turn ended interrupted: {order:?}"));
    let dead = order.iter().position(|(w, _)| *w == "dead").unwrap_or_else(|| panic!("the session's death: {order:?}"));
    assert!(interrupted < dead, "interrupted before the session ended");
    assert_eq!(order[dead].1, json!("dismissed"));
}

/// §14.3: `POST /cli/workspace/msg`'s own function (`deliver_live`) to a
/// pane on the stub, then the delivery's state is read back.
#[test]
fn s4a_s14_3_workspace_msg_to_a_pane_then_its_state() {
    s4a();
    let p = Pane::start("s4a-143", Opts::default());
    p.wait_call("new_session", 1, Duration::from_secs(30));
    let path = p.dir.display().to_string();
    let pid = format!("p-s4a-{}", p.sid);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![pid, "s4a-143", path]).unwrap();
        // The workspace's session row first: the active terminal is a
        // column of it (an update, which needs the row).
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{}", p.sid), &pid, None, None, "grok", "system", "running").unwrap();
        k2_core::db::schema::WorkspaceSession::save_active_terminal_id(&conn, &pid, &p.sid).unwrap();
    }
    let r = k2_daemon::workspace_msg::deliver_live(&path, "hello pane", "alice", "", false, Duration::from_secs(20));
    assert!(r.success, "{r:?}");
    assert!(matches!(r.state.as_deref(), Some("accepted" | "turn_started")), "{r:?}");
    let st = p.wait_call("start_turn", 1, Duration::from_secs(20));
    let id = st[0]["delivery_id"].as_str().expect("an id").to_owned();
    let c = k2_core::pane::commands::state(&id).unwrap().expect("its command");
    assert!(matches!(c.state, k5_agent_link::DeliveryState::Accepted | k5_agent_link::DeliveryState::TurnStarted));
    assert_no_keys(&p);
}

/// A start that fails after the mint reports the death on the
/// spawning thread (under a door's spawn lock); the deliveries sink only
/// writes rows and wakes waiters, so the report returns.
#[test]
fn s4a_a_failed_start_after_the_mint_returns_with_the_sink_on() {
    s4a();
    let sid = SessionId::new().to_string();
    k2_core::pane::sessions::mint_claim(&sid).unwrap();
    k2_core::pane::commands::enqueue(&sid, &Command::Deliver { delivery_id: "m_s4adead01".into(), text: "x".into(), source: DeliverySource::Msg }).unwrap();
    let door_lock = Arc::new(Mutex::new(()));
    let (tx, rx) = std::sync::mpsc::channel();
    let (l, s) = (Arc::clone(&door_lock), sid.clone());
    std::thread::spawn(move || {
        let _door = l.lock().unwrap();
        let _ = tx.send(k2_daemon::pane_link::report_spawn_failed(&s));
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true), "the report returned (no deadlock)");
    assert_eq!(state_of(&sid, 1), Some(k5_agent_link::DeliveryState::Failed));
}

/// Decision 10, native Postal: held by the pane, its stored file stays and
/// nothing goes to the inbox; the pane dies, and the landing writes the
/// inbox item from the file, once.
#[test]
fn s4a_native_postal_held_then_failed_lands_in_the_inbox_once() {
    s4a();
    let p = Pane::start("s4a-postal", Opts { scenario: long_turn_then_quick(), ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_s4apfirst", "first");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    let ws_id = format!("p-postal-{}", p.sid);
    let ws = p.dir.display().to_string();
    let id = "m_s4apostal1";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![ws_id, "s4a-postal", ws]).unwrap();
        // The workspace's session row first: the active terminal is a
        // column of it (an update, which needs the row).
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{}", p.sid), &ws_id, None, None, "grok", "system", "running").unwrap();
        k2_core::db::schema::WorkspaceSession::save_active_terminal_id(&conn, &ws_id, &p.sid).unwrap();
        conn.execute(
            "INSERT INTO msg_deliveries (id, via, target, delivered, state, postal_msg_id, sender_address) VALUES (?1, 'postal', ?2, 0, 'pending', 'pm-1', 'alice::example.test')",
            rusqlite::params![id, ws],
        )
        .unwrap();
    }
    let inbound: k2_core::postal::files::Inbound = serde_json::from_value(json!({
        "deliveryId": id, "messageId": "pm-1", "workspaceId": ws_id, "to": "agent", "from": "alice::example.test",
        "badge": "p_00000000000000000000", "contentType": "text/plain", "bodyB64": "aGVsZCB0aGVuIGZhaWxlZA==",
        "held": false, "plan": {"targets": ["terminal"], "wake": false, "adjusted": []}
    }))
    .expect("an inbound message");
    k2_core::postal::files::save_inbound(&inbound).unwrap();
    k2_daemon::postal_net::receive::notify(&inbound);
    let d = |c: &rusqlite::Connection| k2_core::hire::deliveries::get(c, id).unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert_eq!((d(&conn).state.as_deref(), d(&conn).delivered), (Some("waiting_in_turn"), false), "held, never written 1");
    }
    assert!(k2_core::postal::files::inbound().iter().any(|i| i.delivery_id == id), "the stored file stays while held");
    assert!(k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty(), "no inbox item while held");
    // SAFETY: KILL to the pane this test started.
    unsafe { libc::kill(p.pid, libc::SIGKILL) };
    wait_until("the inbox item", Duration::from_secs(30), || !k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty());
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(k2_core::inbox::list_root(std::path::Path::new(&ws)).len(), 1, "once");
    assert!(!k2_core::postal::files::inbound().iter().any(|i| i.delivery_id == id), "the file is gone once landed");
}

// ── the busy gate ───────────────────────────────────────

/// A workspace at `ws` whose active terminal is `sid`, a Postal delivery
/// `id` to it stored and received (`notify`), as Postal's receive does.
fn postal_to(sid: &str, ws: &str, id: &str, body_b64: &str) {
    let ws_id = format!("p-busy-{id}");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![ws_id, format!("busy-{id}"), ws]).unwrap();
        k2_core::db::schema::WorkspaceSession::upsert(&conn, &format!("ws-{id}"), &ws_id, None, None, "grok", "system", "running").unwrap();
        k2_core::db::schema::WorkspaceSession::save_active_terminal_id(&conn, &ws_id, sid).unwrap();
        conn.execute(
            "INSERT INTO msg_deliveries (id, via, target, delivered, state, postal_msg_id, sender_address) VALUES (?1, 'postal', ?2, 0, 'pending', ?3, 'alice::example.test')",
            rusqlite::params![id, ws, format!("pm-{id}")],
        )
        .unwrap();
    }
    let inbound: k2_core::postal::files::Inbound = serde_json::from_value(json!({
        "deliveryId": id, "messageId": format!("pm-{id}"), "workspaceId": ws_id, "to": "agent", "from": "alice::example.test",
        "badge": "p_00000000000000000000", "contentType": "text/plain", "bodyB64": body_b64,
        "held": false, "plan": {"targets": ["terminal"], "wake": false, "adjusted": []}
    }))
    .expect("an inbound message");
    k2_core::postal::files::save_inbound(&inbound).unwrap();
    k2_daemon::postal_net::receive::notify(&inbound);
}

fn postal_row(id: &str) -> (Option<String>, bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let d = k2_core::hire::deliveries::get(&conn, id).unwrap();
    (d.state, d.delivered)
}

/// A busy pane session (mid-turn, its display busy) passes the busy gate on both paths
/// (`/v1`'s gate (3) and Postal's read the same reader): Postal's message
/// waits in the turn (`waiting_in_turn`), is never an inbox item, and is
/// delivered when the turn ends. No keys.
///
/// S5a: the pane is busy through its own protocol alone (its `turn_started`
/// reached the activity row); a forged hook changes nothing on its row.
#[test]
fn busy_gate_a_busy_pane_holds_the_message_in_its_turn_and_settles_it() {
    s4a();
    // A turn long enough for the activity display to call it busy.
    let scenario = json!({"turns": [[{"sleep_ms": 20_000}, agent_message("$TURN:a", "first")], [agent_message("$TURN:b", "second")]]});
    let p = Pane::start("busy-pane", Opts { scenario, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_busyfirst", "first");
    p.wait_call("start_turn", 1, Duration::from_secs(20));
    let ws = p.dir.display().to_string();
    // Busy through the protocol: the pane's `turn_started` made the row
    // working, with no hook, transcript or title.
    wait_until("the row busy from the protocol", Duration::from_secs(10), || {
        k2_daemon::activity_store::row_json(&p.sid).is_some_and(|r| r["display"] == "working" && r["evidenceSource"] == "protocol")
    });
    wait_until("the display busy", Duration::from_secs(10), || k2_daemon::v1_ws_message::busy_status_for_path(&ws).is_some());
    let before = k2_daemon::activity_store::row_json(&p.sid).expect("the row");
    k2_daemon::activity_store::apply(&p.sid, k2_core::activity::Evidence::LegacyHook("stop"));
    let after = k2_daemon::activity_store::row_json(&p.sid).expect("the row");
    assert_eq!((after["rev"].clone(), after["evidenceAt"].clone(), after["display"].clone()), (before["rev"].clone(), before["evidenceAt"].clone(), before["display"].clone()), "a forged hook changes nothing");
    let id = "m_busypostal1";
    postal_to(&p.sid, &ws, id, "aGVsZCBpbiB0aGUgdHVybg==");
    // The delivery's target (the workspace's active terminal) is this pane:
    // the gate reads no other session.
    assert_eq!(k2_daemon::v1_ws_message::busy_status_for_path_but_panes(&ws), None, "the gate passes a pane session");
    assert_eq!(postal_row(id), (Some("waiting_in_turn".into()), false), "held in the turn, not delivered");
    assert!(k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty(), "no inbox item while held");
    // `/v1`'s message door, the same busy pane: held in the turn too.
    k2_core::workspace::settings::update_project_setting(&ws, "allow_remote_instruct", "1").expect("consent on");
    let (status, body) = k2_daemon::v1_ws_message::handle_as_owner_for_tests(&format!("busy-{id}"), br#"{"text":"from v1","wake":false}"#);
    assert_eq!(status, "200 OK", "{body}");
    let v: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!((v["state"].as_str(), v["delivered"].as_bool()), (Some("waiting_in_turn"), Some(false)), "{body}");
    assert!(k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty(), "no inbox item for /v1 either");
    wait_until("delivered when the turn ends", Duration::from_secs(40), || {
        matches!(postal_row(id), (Some(ref s), true) if s == "accepted" || s == "turn_started")
    });
    assert!(k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty(), "never an inbox item");
    // The turn ended: the row is idle again, from the protocol.
    wait_until("the row settles", Duration::from_secs(20), || {
        k2_daemon::activity_store::row_json(&p.sid).is_some_and(|r| r["lead"]["state"] == "idle" && r["evidenceSource"] == "protocol")
    });
    assert_no_keys(&p);
}

/// A busy typed-keys session keeps the gate: Postal's message goes to
/// the inbox, nothing is typed, and `/v1`'s gate reads it busy.
#[test]
fn busy_gate_a_busy_typed_session_still_sends_the_message_to_the_inbox() {
    s4a();
    let _rt = rt().enter();
    let dir = std::env::temp_dir().join(format!("k2-busy-typed-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let ws = dir.display().to_string();
    let id = SessionId::new();
    let session = DaemonPtySession::spawn(DaemonPtyConfig {
        session_id: id,
        program: Some("/bin/cat".into()),
        cwd: Some(dir.clone()),
        cols: 100,
        rows: 20,
        ..DaemonPtyConfig::default()
    })
    .expect("a typed session");
    let key = format!("tab-busy-typed-{id}");
    v2_session_map::register(key.clone(), Arc::clone(&session));
    k2_daemon::activity_store::apply(&id.to_string(), k2_core::activity::Evidence::LegacyHook("start"));
    assert_eq!(k2_daemon::pane_deliveries::route(&id.to_string()), k2_daemon::pane_deliveries::Route::Typed);
    assert!(k2_daemon::v1_ws_message::busy_status_for_path_but_panes(&ws).is_some(), "a busy typed session is busy for the gate");
    let mid = "m_busytyped1";
    postal_to(&id.to_string(), &ws, mid, "dHlwZWQgaW4gdGhlIGluYm94");
    wait_until("the inbox item", Duration::from_secs(10), || !k2_core::inbox::list_root(std::path::Path::new(&ws)).is_empty());
    // The typed path: the typed owner's row as Record wrote it (`pending`),
    // never a pane state; its landing ends when the pointer goes (idle).
    assert_eq!(postal_row(mid), (Some("pending".to_owned()), false), "the typed path: no pane state");
    assert!(!session.visible_text_rows().join("\n").contains("typed in the inbox"), "nothing typed");
    v2_session_map::unregister(&key);
    session.kill();
}
