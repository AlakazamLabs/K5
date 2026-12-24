//! A session on kessel-term (the `terminal_engine` switch's new engine)
//! through `DaemonPtySession`: the child's environment both engines build,
//! input, size, labels, pins, the screen, OSC 7501, viewers, the exit and
//! the kill, on kessel-term's in-memory PTY host (no process runs), and
//! which sessions keep the classic path.

use super::*;
use kessel_term::backend::fake::FakePtyBackend;
use std::path::PathBuf;
use tokio::sync::broadcast::error::TryRecvError;

const WAIT: Duration = Duration::from_secs(10);

/// kessel-term's in-memory host, keeping the spec of the one spawn it sees.
#[derive(Clone)]
struct Recording {
    fake: FakePtyBackend,
    spec: Arc<Mutex<Option<kessel_term::SpawnSpec>>>,
    /// The program exits this way as soon as it starts.
    exit_at_once: Option<kessel_term::ExitStatus>,
}

impl kessel_term::PtyBackend for Recording {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn spawn(&self, id: &kessel_term::SessionId, spec: &kessel_term::SpawnSpec) -> Result<kessel_term::backend::SpawnedPty, kessel_term::Error> {
        *self.spec.lock() = Some(spec.clone());
        let spawned = self.fake.spawn(id, spec)?;
        if let Some(st) = self.exit_at_once {
            self.fake.exit(id, st);
        }
        Ok(spawned)
    }
}

struct Fake {
    s: Arc<DaemonPtySession>,
    host: Recording,
    id: kessel_term::SessionId,
}

impl Fake {
    fn output(&self, bytes: &[u8]) {
        self.host.fake.output(&self.id, bytes);
    }
}

fn plain() -> DaemonPtyConfig {
    DaemonPtyConfig { program: Some("cat".into()), cwd: Some(PathBuf::from("/tmp")), cols: 80, rows: 24, ..Default::default() }
}

fn spawn_fake(cfg: DaemonPtyConfig) -> Fake {
    spawn_fake_exiting(cfg, None)
}

fn spawn_fake_exiting(cfg: DaemonPtyConfig, exit_at_once: Option<kessel_term::ExitStatus>) -> Fake {
    let _env = crate::test_env::lock();
    let host = Recording { fake: FakePtyBackend::new(), spec: Arc::new(Mutex::new(None)), exit_at_once };
    let id = kessel_term::SessionId::new(cfg.session_id.to_string()).expect("a kessel-term id");
    let s = DaemonPtySession::spawn_kessel_on(cfg, Arc::new(host.clone())).expect("a kessel-term session");
    Fake { s, host, id }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn next_matching<T: Clone + std::fmt::Debug>(rx: &mut broadcast::Receiver<T>, what: &str, want: impl Fn(&T) -> bool) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        match rx.try_recv() {
            Ok(v) if want(&v) => return v,
            Ok(_) => {}
            Err(TryRecvError::Empty) => {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("{what}: {e:?}"),
        }
    }
}

/// Both engines build the child from the one shared function: the program
/// and arguments, and the whole environment (TERM, the sync-output flag, the
/// brand's session env, the locale, PATH), are exactly what
/// `prepare_child` builds for the classic path. Bite: give kessel-term
/// `cfg.env` instead.
#[cfg(unix)]
#[test]
fn a_plain_session_starts_on_kessel_term_with_the_classic_child() {
    let cfg = DaemonPtyConfig { env: HashMap::from([("K5_TEST_MARK".to_string(), "1".to_string())]), ..plain() };
    let want = {
        let _env = crate::test_env::lock();
        DaemonPtySession::prepare_child(&cfg).expect("the classic prelude")
    };
    let f = spawn_fake(cfg);
    assert_eq!(f.s.backend_name(), "kessel-term");
    assert!(f.s.kessel_session().is_some());
    let spec = f.host.spec.lock().clone().expect("kessel-term was asked to spawn");
    let mut got_env: HashMap<String, String> = spec.env.iter().cloned().collect();
    assert_eq!(got_env.remove(TERMINAL_ENGINE_ENV).as_deref(), Some("kessel-term"), "the engine it runs on");
    assert_eq!(got_env, want.child_env, "the classic child's environment, whole, besides the engine's name");
    assert_eq!(got_env.get("TERM").map(String::as_str), Some("xterm-256color"));
    assert_eq!(got_env.get("CLAUDE_CODE_FORCE_SYNC_OUTPUT").map(String::as_str), Some("1"));
    assert_eq!(got_env.get("K5_TEST_MARK").map(String::as_str), Some("1"));
    let shell = want.shell.expect("a program");
    let mut argv = vec![shell.program];
    argv.extend(shell.args);
    assert_eq!(spec.argv, argv);
    assert_eq!(spec.cwd, Some(PathBuf::from("/tmp")));
    assert_eq!((spec.cols, spec.rows), (80, 24));
    assert_eq!(f.s.child_pid(), f.s.kessel_session().and_then(kessel_term::Session::child_pid));
}

/// Input reaches the program. Bite: the kessel arm of `try_write` answers
/// Ok without queueing.
#[test]
fn input_reaches_the_program() {
    let f = spawn_fake(plain());
    assert_eq!(f.s.try_write(b"hi\n".to_vec()), Ok(()));
    assert!(f.host.fake.wait_input(&f.id, b"hi\n", WAIT), "the program read it");
}

/// A program that stops reading: input past kessel-term's budget is refused
/// whole as Busy (never queued without end, never waited on). Bite: map
/// kessel-term's Busy to Closed.
#[test]
fn input_past_the_budget_is_refused_as_busy() {
    let f = spawn_fake(plain());
    f.host.fake.stall_input(&f.id, true);
    let chunk = vec![b'x'; 64 << 10];
    let mut refused = None;
    for _ in 0..200 {
        if let Err(e) = f.s.try_write(chunk.clone()) {
            refused = Some(e);
            break;
        }
    }
    f.host.fake.stall_input(&f.id, false);
    assert_eq!(refused, Some(WriteRefused::Busy), "refused once the budget filled");
}

/// Resizes reach the PTY: at once, and through the debounce. Bite: the
/// kessel branch of `apply_resize_now` returns the request without
/// resizing.
#[test]
fn resizes_reach_the_pty() {
    let f = spawn_fake(plain());
    assert_eq!(DaemonPtySession::apply_resize_now(&f.s, 100, 30), (100, 30));
    assert_eq!(f.host.fake.size(&f.id), Some((100, 30)));
    assert_eq!(f.s.dims(), (100, 30));
    DaemonPtySession::request_resize(&f.s, 90, 20);
    until("the debounced resize", || f.host.fake.size(&f.id) == Some((90, 20)));
    until("the screen at the new size", || f.s.dims() == (90, 20));
    f.s.resize(70, 22);
    assert_eq!(f.host.fake.size(&f.id), Some((70, 22)));
}

/// Labels: an explicit one (locked), and a program's title while the
/// source lets it through; both reach `subscribe_labels`, and the title the
/// event subscribers. Bite: drop `LabelChanged` in the events bridge.
#[test]
fn labels_follow_titles_and_explicit_sets() {
    let f = spawn_fake(DaemonPtyConfig { label: "first".into(), label_source: LabelSource::Seed, ..plain() });
    assert_eq!(f.s.label(), "first");
    assert_eq!(f.s.label_source(), LabelSource::Seed);
    let mut labels = f.s.subscribe_labels();
    let mut events = f.s.subscribe_events();
    f.output(b"\x1b]2;from the program\x07");
    let t = next_matching(&mut events, "the title event", |e| matches!(e, AlacEvent::Title(_)));
    assert!(matches!(t, AlacEvent::Title(ref s) if s == "from the program"), "{t:?}");
    assert_eq!(next_matching(&mut labels, "the title as the label", |_| true), "from the program");
    assert_eq!(f.s.label(), "from the program");
    assert_eq!(f.s.set_label("pinned name".into(), true), "pinned name");
    assert_eq!(next_matching(&mut labels, "the explicit label", |_| true), "pinned name");
    assert_eq!(f.s.label_source(), LabelSource::Locked);
    f.output(b"\x1b]2;ignored\x07");
    let _ = next_matching(&mut events, "the second title", |e| matches!(e, AlacEvent::Title(s) if s == "ignored"));
    assert_eq!(f.s.label(), "pinned name", "a locked label keeps out titles");
    assert_eq!(f.s.try_set_label_from_pty("also ignored".into()), None);
}

/// A pin holds the PTY at its size and reaches `subscribe_pins`; an unpin
/// says so. Bite: drop `PinChanged` in the events bridge.
#[test]
fn a_pin_holds_the_size_and_is_announced() {
    let f = spawn_fake(plain());
    let mut pins = f.s.subscribe_pins();
    DaemonPtySession::set_pinned(&f.s, Some((100, 40)), Some("owner".into()));
    assert_eq!(next_matching(&mut pins, "the pin", |_| true), Some((100, 40)));
    assert_eq!(f.s.pinned(), Some((100, 40)));
    assert_eq!(f.s.pinned_set_by().as_deref(), Some("owner"));
    until("the pinned size", || f.host.fake.size(&f.id) == Some((100, 40)));
    assert_eq!(DaemonPtySession::apply_resize_now(&f.s, 80, 24), (100, 40), "clamped to the pin");
    DaemonPtySession::set_pinned(&f.s, None, None);
    assert_eq!(next_matching(&mut pins, "the unpin", |_| true), None);
    assert_eq!(f.s.pinned(), None);
}

/// The screen readers read kessel-term's screen. Bite: the kessel branch
/// of `visible_text_rows` reads the classic Term.
#[test]
fn the_screen_readers_read_kessel_terms_screen() {
    let f = spawn_fake(plain());
    f.output(b"hello there\r\n\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\\r\n");
    until("the text on screen", || f.s.visible_text_rows().first().map(String::as_str) == Some("hello there"));
    assert_eq!(f.s.visible_rows().first().map(|r| r.text.as_str()), Some("hello there"));
    let rows = f.s.scan_rows(10);
    assert!(rows.iter().any(|r| r.visible && r.links == vec!["https://example.com".to_string()]), "{rows:?}");
    let snap = f.s.grid_snapshot("unused");
    let first: String = snap.grid[0].iter().map(|run| run.text.as_str()).collect();
    assert_eq!(first.trim_end(), "hello there");
    assert!(!f.s.bracketed_paste_active());
    f.output(b"\x1b[?2004h");
    until("bracketed paste on", || f.s.bracketed_paste_active());
}

/// OSC 7501 is read from kessel-term's output by K5's own tap (Unix only,
/// as the classic path). Bite: feed the tap every byte as replayed.
#[cfg(unix)]
#[test]
fn osc_7501_is_read_through_the_tap() {
    let f = spawn_fake(plain());
    assert!(f.s.osc_status().summary().hint.is_none());
    f.output(b"\x1b]7501;state=working\x07");
    until("the OSC 7501 hint", || f.s.osc_status().summary().hint.is_some());
}

/// kessel-term's viewers count as the session's viewers (GH#22's reaper
/// and the never-attached cap read them); event subscribers never do.
/// Bite: `subscriber_count` counts only K5's own registrations.
#[test]
fn kessel_viewers_count_and_event_subscribers_do_not() {
    let f = spawn_fake(plain());
    let _events = f.s.subscribe_events();
    let _labels = f.s.subscribe_labels();
    assert_eq!(f.s.subscriber_count(), 0);
    assert!(!f.s.was_ever_attached());
    let k = f.s.kessel_session().expect("kessel-term");
    let viewer = k.attach_viewer(kessel_term::ViewerOptions::new(()), Arc::new(kessel_term::AllowAll)).expect("a viewer");
    assert_eq!(f.s.subscriber_count(), 1);
    assert!(f.s.was_ever_attached());
    drop(viewer);
    assert_eq!(f.s.subscriber_count(), 0);
    assert!(f.s.was_ever_attached(), "latched");
}

/// The program's exit reaches the event subscribers as `ChildExit` with its
/// code, and the session reads as ended. Bite: drop `Exited` in the bridge.
#[test]
fn the_exit_reaches_the_observers_with_its_code() {
    let f = spawn_fake(plain());
    let mut events = f.s.subscribe_events();
    assert!(f.s.is_child_alive(), "alive while it runs (no OS probe of another backend's pid)");
    f.host.fake.exit(&f.id, kessel_term::ExitStatus::code(3));
    let e = next_matching(&mut events, "the exit", |e| matches!(e, AlacEvent::ChildExit(_)));
    match e {
        AlacEvent::ChildExit(st) => assert_eq!(st.code(), Some(3)),
        other => panic!("{other:?}"),
    }
    assert!(!f.s.is_child_alive());
    assert_eq!(f.s.try_write(b"late".to_vec()), Err(WriteRefused::Closed));
}

/// The size the PTY took is what a reused session's fit reads back. Bite:
/// drop `Resized` in the bridge.
#[test]
fn the_pty_size_is_kept_as_the_claimer_fit() {
    let f = spawn_fake(plain());
    DaemonPtySession::apply_resize_now(&f.s, 120, 33);
    until("the fit", || {
        (f.s.active_cols.load(std::sync::atomic::Ordering::Relaxed), f.s.active_rows.load(std::sync::atomic::Ordering::Relaxed)) == (120, 33)
    });
}

/// `kill` ends the program through kessel-term (and so does dropping the
/// last handle). Bite: the kessel branch of `kill` returns first.
#[test]
fn kill_ends_the_program() {
    let f = spawn_fake(plain());
    f.s.kill();
    assert!(f.host.fake.was_killed(&f.id));
    let g = spawn_fake(plain());
    let (host, id) = (g.host.clone(), g.id.clone());
    drop(g);
    assert!(host.fake.was_killed(&id), "the last handle's drop kills it");
}

fn isolation() -> crate::agent_cgroup::SessionIsolation {
    crate::agent_cgroup::SessionIsolation {
        ws: "ws-1".into(),
        identity: true,
        root_placed: false,
        fence: false,
        workspace: Some(PathBuf::from("/w/example")),
        scope: None,
        secrets_dir: None,
        given: Default::default(),
        profile_reads: Vec::new(),
        start: None,
        record: false,
    }
}

fn fenced() -> crate::agent_cgroup::SessionIsolation {
    crate::agent_cgroup::SessionIsolation { fence: true, ..isolation() }
}

/// Of all isolation only the agent's own identity takes kessel-term: a
/// fence (whatever else is set), a scope, record mode and anything that
/// isn't the identity keep the classic path, each with its reason. Bites:
/// drop any one of the four checks.
#[test]
fn only_the_agents_own_identity_leaves_the_classic_path() {
    use crate::agent_cgroup::SessionIsolation as Iso;
    let reason = |iso: Iso| DaemonPtySession::kessel_fallback_reason(&DaemonPtyConfig { isolation: Some(iso), survive: true, ..plain() });
    let scope = |fenced| Some(crate::agent_scope::ScopePlan::new(fenced).expect("a scope id"));
    assert_eq!(reason(isolation()), None);
    assert_eq!(reason(Iso { root_placed: true, ..isolation() }), None, "whoever places it");
    assert_eq!(reason(Iso { fence: true, ..isolation() }), Some("isolation_fence"));
    assert_eq!(reason(Iso { fence: true, identity: false, ..isolation() }), Some("isolation_fence"));
    assert_eq!(reason(Iso { fence: true, scope: scope(true), record: true, ..isolation() }), Some("isolation_fence"));
    assert_eq!(reason(Iso { identity: false, ..isolation() }), Some("isolation"));
    assert_eq!(reason(Iso { scope: scope(false), ..isolation() }), Some("isolation_scope"));
    assert_eq!(reason(Iso { scope: scope(true), ..isolation() }), Some("isolation_scope"));
    assert_eq!(reason(Iso { scope: scope(false), record: true, ..isolation() }), Some("isolation_record"));
    assert_eq!(reason(Iso { record: true, ..isolation() }), Some("isolation_record"));
}

/// Outside K5's terminal host a session with its agent's own identity never
/// starts on kessel-term: in this process it goes to the classic path, which
/// here refuses it (the identity is off, whatever helper another test set)
/// in the classic path's words;
/// and any other backend is refused before it is asked. Bite: let it through
/// to the in-process PTY.
#[test]
fn an_identity_session_outside_the_terminal_host_is_never_kessel_terms() {
    let _env = crate::test_env::lock();
    let _off = crate::test_env::EnvVar::set(crate::agent_cgroup::ENV_SWITCH, "0");
    let cfg = || DaemonPtyConfig { isolation: Some(isolation()), survive: false, ..plain() };
    let e = DaemonPtySession::spawn_kessel(cfg()).err().expect("refused");
    assert!(e.to_string().contains("agent isolation") && !e.to_string().contains("kessel-term"), "the classic path's refusal: {e}");
    let host = Recording { fake: FakePtyBackend::new(), spec: Arc::new(Mutex::new(None)), exit_at_once: None };
    let e = DaemonPtySession::spawn_kessel_on(cfg(), Arc::new(host.clone())).err().expect("refused");
    assert!(e.to_string().contains("only on the terminal host"), "{e}");
    assert!(host.spec.lock().is_none(), "nothing was started");
}

/// Only a plain session takes kessel-term: a fenced one (never skip a
/// fence), a sandbox, an overlay, a cell uid and no drain on exit keep the
/// classic path, with the reason; and
/// `spawn_kessel` refuses them itself. Bite: drop the isolation check.
#[test]
fn sessions_that_need_the_classic_path_keep_it() {
    let reason = DaemonPtySession::kessel_fallback_reason;
    assert_eq!(reason(&plain()), None);
    assert_eq!(reason(&DaemonPtyConfig { isolation: Some(fenced()), ..plain() }), Some("isolation_fence"));
    assert_eq!(reason(&DaemonPtyConfig { sandbox: SandboxSpec::Microvm, ..plain() }), Some("sandbox"));
    // The door's pane mark is no reason: the launch's plan decides.
    let pane = crate::pane::launch::PaneLaunch { workspace_id: "ws-1".into(), identity_brief: None, first_prompt_line: None, env: Default::default() };
    assert_eq!(reason(&DaemonPtyConfig { pane: Some(pane), ..plain() }), None);
    let overlay = WorkspaceMountSpec {
        workspace_ro: PathBuf::from("/home/k2/ai"),
        sandbox_home_rw: PathBuf::from("/home/k2/.k2/sandbox-homes/ai/.claude"),
        canonical_memory_ro: None,
        work_rw: PathBuf::from("/home/k2/.k2/sandbox-overlays/ai/sid/work-scratch"),
        home: PathBuf::from("/home/k2"),
        slug: "-home-k2-ai".to_string(),
    };
    assert_eq!(reason(&DaemonPtyConfig { overlay: Some(overlay), ..plain() }), Some("overlay"));
    assert_eq!(reason(&DaemonPtyConfig { cell_uid: Some(61000), ..plain() }), Some("cell_uid"));
    assert_eq!(reason(&DaemonPtyConfig { drain_on_exit: false, ..plain() }), Some("no_drain_on_exit"));
    let err = DaemonPtySession::spawn_kessel(DaemonPtyConfig { isolation: Some(fenced()), ..plain() }).err().expect("refused");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert!(err.to_string().contains("isolation"), "{err}");
}

/// A `survive` session runs on kessel-term whether or not k2-ptyd hosts
/// it: on the host (k2-ptyd's switch on) it outlives a daemon restart
/// there, as a classic one does. Bite: put `survive` back on the list.
#[cfg(unix)]
#[test]
fn a_survivor_runs_on_kessel_term_with_k2_ptyd_on_or_off() {
    let survive = DaemonPtyConfig { survive: true, ..plain() };
    {
        let _on = crate::test_env::EnvVar::set("K2_PTYD", "on");
        assert_eq!(DaemonPtySession::kessel_fallback_reason(&survive), None);
    }
    let _off = crate::test_env::EnvVar::set("K2_PTYD", "off");
    assert_eq!(DaemonPtySession::kessel_fallback_reason(&survive), None);
}

/// The thread-local seams of this file, set for one test and cleared after.
struct Seams;

impl Seams {
    fn set(exit_before_subscribe: bool, defer_bridge: bool) -> Seams {
        tests_seam::EXIT_BEFORE_SUBSCRIBE.with(|c| c.set(exit_before_subscribe));
        tests_seam::DEFER_BRIDGE.with(|c| c.set(defer_bridge));
        Seams
    }
}

impl Drop for Seams {
    fn drop(&mut self) {
        tests_seam::EXIT_BEFORE_SUBSCRIBE.with(|c| c.set(false));
        tests_seam::DEFER_BRIDGE.with(|c| c.set(false));
        tests_seam::DEFERRED.with(|d| d.borrow_mut().take());
        tests_seam::BETWEEN_LABEL_CHECK_AND_SET.with(|h| h.borrow_mut().take());
    }
}

/// A child that exits before the bridge subscribes (its hub already closed)
/// still reaches the observers as `ChildExit` with its code. Bite: the
/// bridge returns on `Closed` without reading the exit status.
#[test]
fn a_child_that_exits_before_the_subscribe_still_reports_its_exit() {
    let _seams = Seams::set(true, true);
    let f = spawn_fake_exiting(plain(), Some(kessel_term::ExitStatus::code(7)));
    let mut events = f.s.subscribe_events();
    tests_seam::start_bridge(&f.s);
    let e = next_matching(&mut events, "the exit", |e| matches!(e, AlacEvent::ChildExit(_)));
    match e {
        AlacEvent::ChildExit(st) => assert_eq!(st.code(), Some(7)),
        other => panic!("{other:?}"),
    }
}

/// A bridge that lagged past the events (an output burst over kessel-term's
/// 4096) puts the size, the label and the pin back as they are, and wakes
/// the screen's readers. Bite: the bridge only logs a lag.
#[test]
fn a_lagged_bridge_resyncs_the_size_the_label_and_the_pin() {
    let _seams = Seams::set(false, true);
    let f = spawn_fake(plain());
    assert_eq!(f.s.set_label("named".into(), true), "named");
    DaemonPtySession::set_pinned(&f.s, Some((90, 25)), Some("owner".into()));
    until("the pinned size", || f.s.dims() == (90, 25));
    // More events than the bridge's subscription holds, after those three.
    let mut burst = Vec::new();
    for i in 0..5000 {
        burst.extend_from_slice(format!("\x1b]2;t{i}\x07").as_bytes());
    }
    burst.extend_from_slice(b"burst-done\r\n");
    f.output(&burst);
    until("the burst on screen", || f.s.visible_text_rows().iter().any(|r| r.contains("burst-done")));
    let mut labels = f.s.subscribe_labels();
    let mut pins = f.s.subscribe_pins();
    let mut events = f.s.subscribe_events();
    let generation = f.s.resize_generation();
    // The bridge waits after its resync, so the resync's own Wakeup is the
    // first event here (the titles it still holds come only after).
    let gate = tests_seam::ResyncGate::arm(&f.s.session_id);
    tests_seam::start_bridge(&f.s);
    assert!(matches!(next_matching(&mut events, "the resync's wakeup", |_| true), AlacEvent::Wakeup), "the first event after the lag is the resync's Wakeup");
    assert_eq!(next_matching(&mut labels, "the label after the lag", |_| true), "named");
    assert_eq!(next_matching(&mut pins, "the pin after the lag", |_| true), Some((90, 25)));
    let fit = (f.s.active_cols.load(std::sync::atomic::Ordering::Relaxed), f.s.active_rows.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(fit, (90, 25));
    assert!(f.s.resize_generation() > generation, "a resync moves the resize generation");
    gate.release();
}

/// A program's title and an explicit lock racing: the lock is never
/// overwritten by the title (the check and the set are one step against
/// `set_label`). Bite: `set_label`'s kessel branch doesn't take K5's label
/// lock.
#[test]
fn a_title_never_overwrites_a_lock_that_lands_during_its_check() {
    let _seams = Seams::set(false, false);
    let f = spawn_fake(plain());
    let other = Arc::clone(&f.s);
    let joined: Arc<Mutex<Option<std::thread::JoinHandle<()>>>> = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&joined);
    tests_seam::BETWEEN_LABEL_CHECK_AND_SET.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let s = Arc::clone(&other);
            *slot.lock() = Some(std::thread::spawn(move || {
                s.set_label("locked by a person".into(), true);
            }));
            // Long enough for an unserialized lock to land first.
            std::thread::sleep(Duration::from_millis(200));
        }));
    });
    let _ = f.s.try_set_label_from_pty("from the program".into());
    tests_seam::BETWEEN_LABEL_CHECK_AND_SET.with(|h| h.borrow_mut().take());
    joined.lock().take().expect("the lock ran").join().expect("the lock's thread");
    assert_eq!(f.s.label(), "locked by a person");
    assert_eq!(f.s.label_source(), LabelSource::Locked);
}

/// A login that may not type here writes nothing through the kessel-term
/// facade either (the write floor first). Bite: drop `try_write`'s
/// `may_write` check.
#[test]
fn the_write_floor_holds_on_kessel_term() {
    let f = spawn_fake(plain());
    let r = crate::terminal::write_floor::with_acting(Some("a-login-below-admin".into()), || f.s.try_write(b"refused\n".to_vec()));
    assert_eq!(r, Err(WriteRefused::NotAllowed));
    assert_eq!(f.s.try_write(b"allowed\n".to_vec()), Ok(()));
    assert!(f.host.fake.wait_input(&f.id, b"allowed\n", WAIT));
    assert!(!String::from_utf8_lossy(&f.host.fake.input(&f.id)).contains("refused"), "the refused input never reached the program");
}

/// A signal's exit reaches the observers as that signal. Bite: encode a
/// signal as a hangup.
#[cfg(unix)]
#[test]
fn a_signal_exit_reaches_the_observers_as_that_signal() {
    use std::os::unix::process::ExitStatusExt;
    let f = spawn_fake(plain());
    let mut events = f.s.subscribe_events();
    f.host.fake.exit(&f.id, kessel_term::ExitStatus::signal(9));
    match next_matching(&mut events, "the exit", |e| matches!(e, AlacEvent::ChildExit(_))) {
        AlacEvent::ChildExit(st) => {
            assert_eq!(st.signal(), Some(9));
            assert_eq!(st.code(), None);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(exit_status_of(kessel_term::ExitStatus { code: None, signal: Some(0) }).signal(), Some(libc::SIGHUP), "no signal 0");
    assert_eq!(exit_status_of(kessel_term::ExitStatus { code: None, signal: Some(127) }).signal(), Some(libc::SIGHUP), "no stop");
}

/// The program's exit clears a shown OSC 7501 hint (the tap's close).
/// Bite: the tap ignores `on_close`.
#[cfg(unix)]
#[test]
fn the_exit_clears_the_osc_7501_hint() {
    let f = spawn_fake(plain());
    f.output(b"\x1b]7501;state=working\x07");
    until("the hint", || f.s.osc_status().summary().hint.is_some());
    f.host.fake.exit(&f.id, kessel_term::ExitStatus::code(0));
    until("the hint cleared", || f.s.osc_status().summary().hint.is_none());
}

/// What a program sees: its terminal's name and the version, printed on
/// one line.
#[cfg(unix)]
fn printing(env: HashMap<String, String>) -> DaemonPtyConfig {
    DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "printf 'T=%s V=%s\\n' \"$TERM_PROGRAM\" \"$TERM_PROGRAM_VERSION\"; sleep 30".into()],
        env,
        ..plain()
    }
}

/// The classic engine's program: what it printed.
#[cfg(unix)]
fn classic_line(env: HashMap<String, String>) -> String {
    let s = {
        let _env = crate::test_env::lock();
        DaemonPtySession::spawn(printing(env)).expect("a classic session")
    };
    let mut line = String::new();
    until("the program's line", || {
        line = s.visible_text_rows().into_iter().find(|r| r.starts_with("T=")).unwrap_or_default();
        line.contains(" V=")
    });
    s.kill();
    line.trim_end().to_string()
}

/// Both engines name the terminal by the brand: TERM_PROGRAM is the
/// command's name in capitals and TERM_PROGRAM_VERSION this version. Bite:
/// name the terminal with a fixed word again.
#[cfg(unix)]
#[test]
fn both_engines_name_the_terminal_by_the_brand() {
    let want_name = crate::brand::CLI_NAME.to_ascii_uppercase();
    assert_eq!(crate::brand::TERM_PROGRAM, want_name, "the command's name in capitals");
    let version = env!("CARGO_PKG_VERSION");
    let f = spawn_fake(plain());
    let spec = f.host.spec.lock().clone().expect("kessel-term was asked to spawn");
    let env: HashMap<String, String> = spec.env.iter().cloned().collect();
    assert_eq!(env.get("TERM_PROGRAM").map(String::as_str), Some(want_name.as_str()));
    assert_eq!(env.get("TERM_PROGRAM_VERSION").map(String::as_str), Some(version));
    assert_eq!(classic_line(HashMap::new()), format!("T={want_name} V={version}"));
}

/// A terminal name the caller set is kept on both engines, with no version
/// of ours beside it.
#[cfg(unix)]
#[test]
fn a_terminal_name_the_caller_set_is_kept_on_both_engines() {
    let theirs = HashMap::from([("TERM_PROGRAM".to_string(), "TheirTerm".to_string())]);
    let f = spawn_fake(DaemonPtyConfig { env: theirs.clone(), ..plain() });
    let spec = f.host.spec.lock().clone().expect("kessel-term was asked to spawn");
    let env: HashMap<String, String> = spec.env.iter().cloned().collect();
    assert_eq!(env.get("TERM_PROGRAM").map(String::as_str), Some("TheirTerm"));
    assert_eq!(env.get("TERM_PROGRAM_VERSION"), None, "no version of ours for their terminal");
    assert_eq!(classic_line(theirs), "T=TheirTerm V=");
}

/// No source sets the terminal's name to a fixed word again: every place
/// names it by the brand (`brand::TERM_PROGRAM`). A line that mentions
/// TERM_PROGRAM next to the old literal fails here, with its file and line.
#[test]
fn no_source_sets_a_fixed_terminal_name() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Built here, so this test's own lines never hold the old word.
    let word = ["K", "2"].concat();
    let old = format!("\"{word}\"");
    let shell_old = [format!("TERM_PROGRAM={word}"), format!("TERM_PROGRAM=\"{word}")];
    let mut found = Vec::new();
    let mut stack = vec![root.join("crates"), root.join("cli/src"), root.join("src-tauri/src")];
    while let Some(dir) = stack.pop() {
        let rd = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "target") {
                    stack.push(p);
                }
                continue;
            }
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if !matches!(ext, "rs" | "sh") {
                continue;
            }
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            for (i, line) in text.lines().enumerate() {
                let rust = line.contains("TERM_PROGRAM") && line.contains(&old);
                let shell = shell_old.iter().any(|w| line.contains(w.as_str()));
                if rust || shell {
                    found.push(format!("{}:{}", p.display(), i + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "the terminal named by a fixed word: {found:?}");
}

/// Each engine names itself to the program it starts: K5_TERMINAL_ENGINE is
/// `kessel-term` on the new engine and `classic` on the classic path (a
/// caller's value never wins: the engine that starts it decides). Bite:
/// name it in the shared prelude instead.
#[cfg(unix)]
#[test]
fn each_engine_names_itself_to_its_program() {
    let theirs = HashMap::from([(TERMINAL_ENGINE_ENV.to_string(), "made-up".to_string())]);
    let f = spawn_fake(DaemonPtyConfig { env: theirs.clone(), ..plain() });
    let spec = f.host.spec.lock().clone().expect("kessel-term was asked to spawn");
    let env: HashMap<String, String> = spec.env.iter().cloned().collect();
    assert_eq!(env.get(TERMINAL_ENGINE_ENV).map(String::as_str), Some("kessel-term"));
    let cfg = DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "printf 'E=%s.\\n' \"$K5_TERMINAL_ENGINE\"; sleep 30".into()],
        env: theirs,
        ..plain()
    };
    let s = {
        let _env = crate::test_env::lock();
        DaemonPtySession::spawn(cfg).expect("a classic session")
    };
    let mut line = String::new();
    until("the program's line", || {
        line = s.visible_text_rows().into_iter().find(|r| r.starts_with("E=")).unwrap_or_default();
        line.ends_with('.')
    });
    s.kill();
    assert_eq!(line, "E=classic.");
}
