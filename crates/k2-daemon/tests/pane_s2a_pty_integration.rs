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
            "protocol_argv": ["/bin/sh", "-c", format!("env > '{}/child_env'; exec sleep 600", dir.display())],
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
        env.insert("K2_HOOK_SOCK".to_owned(), sock.display().to_string());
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
        wait_until(&format!("{n} stub call(s) {call}"), within, || self.calls(call).len() >= n);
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
    find("  all done here", at).expect("the agent's message after the output");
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
    let seq = p.deliver("m_raw", "while raw");
    wait_until("the delivery acked while raw", Duration::from_secs(30), || !p.acks_for(seq).is_empty());
    let ack = &p.acks_for(seq)[0];
    assert_eq!((ack["kind"].as_str(), ack["reason"].as_str()), (Some("refused"), Some("the raw CLI is open")));
    let closed_after = k2_core::pane::now_ms();
    p.type_text("\r");
    wait_until("raw_closed stored", Duration::from_secs(10), || p.event_kinds().iter().any(|k| k == "raw_closed"));
    wait_until("the session is live again", Duration::from_secs(10), || p.row().state == PaneState::Live);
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
        &Command::Answer { request_id: "req-1".into(), option_id: Some("b".into()), text: None },
    )
    .expect("enqueue the Thread's answer");
    let r = p.wait_call("respond", 1, Duration::from_secs(20));
    assert_eq!((r[0]["request_id"].as_str(), r[0]["option_id"].as_str()), (Some("req-1"), Some("b")));
    wait_until("the answer acked", Duration::from_secs(10), || p.acks_for(seq).iter().any(|a| a["kind"] == "accepted"));
    p.wait_call("turn_ended", 1, Duration::from_secs(10));
    wait_until("the answered line", Duration::from_secs(10), || {
        p.history().iter().any(|r| r == "▌ Answered: Always allow (in the Thread)")
    });
    assert!(!p.screen_text().contains("Waiting on you"), "the band closed");
    let again = k2_core::pane::commands::enqueue(
        &p.sid,
        &Command::Answer { request_id: "req-1".into(), option_id: Some("a".into()), text: None },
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

/// A resize redraws the live region only: what was printed into scrollback
/// stays exactly as it was. (K2's own terminal clears the *visible* screen
/// on a real resize and expects the program to repaint: `DaemonPtySession::
/// resize`. So only rows already in scrollback are checked here; printed
/// rows still on the visible screen are lost to that clear, which the
/// handback raises with K2.)
#[test]
fn a_resize_leaves_printed_history_alone() {
    let text: Vec<String> = (1..=60).map(|i| format!("printed line {i}")).collect();
    let scenario = json!({"turns": [[agent_message("$TURN:a", &text.join("\n"))]]});
    let p = Pane::start("resize", Opts { scenario, cols: 100, rows: 30, ..Opts::default() });
    p.wait_call("new_session", 1, Duration::from_secs(30));
    p.deliver("m_rs", "print sixty lines");
    p.wait_call("turn_ended", 1, Duration::from_secs(20));
    p.wait_screen("printed line 60", Duration::from_secs(10));
    p.wait_screen("Idle", Duration::from_secs(10));
    let scrollback = |rows: Vec<k2_core::terminal::ScanRow>, history_only: bool| -> Vec<String> {
        rows.into_iter()
            .filter(|r| !history_only || !r.visible)
            .map(|r| r.text.trim_end().to_owned())
            .filter(|t| t.starts_with("› print") || t.contains("printed line"))
            .collect()
    };
    let before = scrollback(p.session.scan_rows(6000), true);
    assert!(before.len() >= 30, "most of the lines are in scrollback before the resize: {before:?}");
    assert_eq!(before[0], "› print sixty lines");
    assert_eq!(before[1], "  printed line 1");
    for (w, h) in [(60, 24), (90, 30)] {
        p.session.resize(w, h);
        std::thread::sleep(Duration::from_millis(800));
        p.wait_screen("Idle", Duration::from_secs(10));
        let after = scrollback(p.session.scan_rows(6000), false);
        assert!(after.starts_with(&before), "printed history changed after a resize to {w}x{h}:\n{}", after.join("\n"));
        let idle_rows = p.screen().iter().filter(|r| r.starts_with("Idle")).count();
        assert_eq!(idle_rows, 1, "one status line, redrawn:\n{}", p.screen_text());
    }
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
