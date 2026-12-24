//! kessel-term sessions on K5's terminal host (`K5HostBackend`): they
//! outlive the daemon that started them, and the next daemon takes them
//! back with their screen, label, pin and size, through the one owner
//! connection a daemon has.
//!
//! Needs the `k2-ptyd` binaries: `K2_PTYD_BIN`, else this test builds them
//! (`k2_core::test_env::workspace_bin`). A failed build fails loudly. Each
//! test runs its own k2-ptyd in its own temp home, and this binary sets a
//! temp `HOME` for itself only: it never touches the real `~/.k2` or a
//! running daemon.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{DaemonPtyConfig, DaemonPtySession};
use k2_core::terminal::ptyd::client::{Owner, Ptyd};
use k2_core::terminal::ptyd::kessel_host::{K5HostBackend, BACKEND_NAME};
use k2_core::terminal::ptyd::term_store::TermSnapshotStore;
use k2_ptyd::proto::{Reply, Request};
use kessel_term::{AdoptedScreen, LabelSource, PtyBackend, Session, SessionId, SessionOptions, SnapshotStore, SpawnSpec};

static SETUP: Once = Once::new();
static SERIAL: Mutex<()> = Mutex::new(());

fn ptyd_bin() -> PathBuf {
    k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd")
}

fn setup() -> std::sync::MutexGuard<'static, ()> {
    let g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    SETUP.call_once(|| {
        let bin = ptyd_bin();
        let home = k2_core::test_env::short_tmp(format!("k2kh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).unwrap();
        for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
            std::env::remove_var(k);
        }
        // Not under the daemon's systemd unit (see tests/ptyd_backend.rs).
        std::env::remove_var("INVOCATION_ID");
        std::env::set_var("HOME", &home);
        std::env::set_var("K2_PTYD", "1");
        std::env::set_var("K2_PTYD_BIN", &bin);
        k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::home_in_use(&home));
    });
    g
}

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: probe only.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// A k2-ptyd of a test's own, in its own home. Dropped: it and its
/// sessions end and the home goes, also when the test fails.
struct OwnHost {
    home: PathBuf,
}

impl OwnHost {
    fn start(tag: &str) -> OwnHost {
        let home = k2_core::test_env::short_tmp(format!("k2kh{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        k2_ptyd::launch::spawn_detached(&ptyd_bin(), &home, &[]).expect("launch k2-ptyd");
        OwnHost { home }
    }

    /// A daemon's owner connection (a new one replaces the one before, as
    /// a restarted daemon's does).
    fn daemon(&self) -> Arc<Owner> {
        let ptyd = Ptyd::for_home(&self.home);
        wait_for("an owner connection", Duration::from_secs(10), || ptyd.connect_existing().ok())
    }

    fn store(&self) -> Arc<TermSnapshotStore> {
        Arc::new(TermSnapshotStore::at(self.home.join("run").join("term")))
    }
}

impl Drop for OwnHost {
    fn drop(&mut self) {
        let paths = k2_ptyd::paths::Paths::from_home(&self.home, &k2_ptyd::NAMES);
        if let Ok(mut c) = k2_ptyd::client::Client::connect_owner(&paths, "test-cleanup", true) {
            let _ = c.request(Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn new_id() -> SessionId {
    SessionId::new(k2_core::session::SessionId::new().to_string()).unwrap()
}

/// K5's identity fields, as a spawn site records them.
fn identity(id: &SessionId, cwd: &Path) -> serde_json::Value {
    serde_json::json!({
        "session_id": id.as_str(),
        "key": "kessel-host-test",
        "workspace_uuid": "ws-kessel-host",
        "cwd": cwd.to_string_lossy(),
        "program": "/bin/sh",
        "durable_args": ["-c", "x"],
        "label": "Start",
        "label_source": "Pty",
        "sandbox": "passthrough",
    })
}

fn spec(id: &SessionId, script: &str, cwd: &Path) -> SpawnSpec {
    SpawnSpec {
        argv: vec!["/bin/sh".into(), "-c".into(), script.into()],
        env: vec![("PATH".into(), "/usr/bin:/bin".into())],
        cwd: Some(cwd.to_path_buf()),
        cols: 80,
        rows: 24,
        meta: identity(id, cwd),
    }
}

fn opts(store: &Arc<TermSnapshotStore>) -> SessionOptions {
    SessionOptions {
        label: "Start".into(),
        snapshots: Some(Arc::clone(store) as Arc<dyn SnapshotStore>),
        replay_wait: Duration::from_secs(5),
        kill_grace: Duration::from_millis(100),
        ..SessionOptions::default()
    }
}

fn on_screen(s: &Session, needle: &str) -> bool {
    s.visible_text_rows().iter().any(|r| r.contains(needle))
}

fn wait_screen(s: &Session, needle: &str) {
    wait_for(&format!("{needle:?} on the screen"), Duration::from_secs(10), || on_screen(s, needle).then_some(()));
}

fn listed(owner: &Owner, id: &SessionId) -> Option<k2_ptyd::proto::SessionInfo> {
    let Ok(Reply::Sessions { sessions }) = owner.request(Request::List) else { panic!("list") };
    sessions.into_iter().find(|s| s.sid == id.as_str())
}

/// The program prints, then echoes each line it reads; the session is
/// renamed, pinned and sized, the daemon lets go and a new daemon adopts
/// it: the same screen (from the saved one), label, pin and size, the
/// same program, still taking input; K5's identity fields are still in
/// the host's meta after the label and pin changes went to it.
#[test]
fn a_session_on_the_host_comes_back_after_a_restart_with_its_screen_label_pin_and_size() {
    let _g = setup();
    let host = OwnHost::start("a");
    let store = host.store();
    let id = new_id();
    let d1 = host.daemon();
    let backend1: Arc<dyn PtyBackend> = Arc::new(K5HostBackend::new(Arc::clone(&d1)));
    let script = "stty -echo; printf 'MARK-ONE\\n'; while read l; do printf 'got:%s\\n' \"$l\"; done";
    let s1 = Session::spawn(id.clone(), spec(&id, script, &host.home), backend1, opts(&store)).expect("spawn");
    assert_eq!(s1.backend_name(), BACKEND_NAME);
    let pid = s1.child_pid().expect("pid");
    wait_screen(&s1, "MARK-ONE");
    s1.write(b"hello\n").unwrap();
    wait_screen(&s1, "got:hello");
    s1.set_label("Renamed".into(), true);
    s1.set_pinned(Some((100, 30)), Some("phone".into()));
    wait_for("the pinned size", Duration::from_secs(10), || (s1.dims() == (100, 30)).then_some(()));
    s1.write(b"sized\n").unwrap();
    wait_screen(&s1, "got:sized");
    let before = s1.visible_text_rows();
    let dims = s1.dims();

    let done = s1.detach().expect("detach");
    assert!(done.saved, "the screen is saved at detach");
    drop(s1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "letting go never ends the program");

    // The next daemon.
    let d2 = host.daemon();
    let info = listed(&d2, &id).expect("the host still has the session");
    for (k, v) in [("key", "kessel-host-test"), ("workspace_uuid", "ws-kessel-host"), ("program", "/bin/sh")] {
        assert_eq!(info.meta[k], v, "{k} kept through the meta updates: {}", info.meta);
    }
    assert_eq!(info.meta["cwd"], host.home.to_string_lossy().as_ref());
    assert_eq!(info.meta["kessel_term"]["label"], "Renamed");
    assert_eq!(info.meta["label"], "Renamed", "the old path's label too");
    assert_eq!(info.meta["label_source"], "Locked");
    assert_eq!(info.meta["pin"]["cols"], 100);

    let backend2: Arc<dyn PtyBackend> = Arc::new(K5HostBackend::new(Arc::clone(&d2)));
    let s2 = Session::adopt(id.clone(), backend2, opts(&store)).expect("adopt");
    assert_eq!(s2.adopted_screen(), Some(AdoptedScreen::Restored), "from the saved screen");
    assert_eq!(s2.child_pid(), Some(pid), "the same program");
    assert_eq!(s2.visible_text_rows(), before, "the same screen");
    assert_eq!(s2.label(), ("Renamed".to_string(), LabelSource::Locked));
    assert_eq!(s2.pinned(), Some((100, 30)));
    assert_eq!(s2.pinned_set_by().as_deref(), Some("phone"));
    assert_eq!(s2.dims(), dims);
    s2.write(b"again\n").unwrap();
    wait_screen(&s2, "got:again");

    // Its end: reaped through the host, its saved screen and host record go.
    s2.kill().expect("kill");
    wait_for("the exit", Duration::from_secs(10), || s2.exit_status());
    assert!(!alive(pid));
    wait_for("the saved screen removed", Duration::from_secs(10), || store.load(&id).unwrap().is_none().then_some(()));
    wait_for("the host record dropped", Duration::from_secs(10), || listed(&d2, &id).is_none().then_some(()));
}

/// One owner connection: a session on the old path streams on the same
/// host the whole time a kessel-term session is started, let go and taken
/// back there. The owner connection is never replaced or lost.
#[test]
fn a_kessel_session_uses_the_daemons_own_owner_connection() {
    let _g = setup();
    let ptyd = k2_core::terminal::ptyd::client::global();
    let owner = ptyd.owner().expect("owner");
    let gen = owner.generation();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let classic = DaemonPtySession::spawn(DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "i=0; while true; do printf 'tick=%d\\n' $i; i=$((i+1)); sleep 0.05; done".into()],
        cwd: Some(home.clone()),
        survive: true,
        ..DaemonPtyConfig::default()
    })
    .expect("old-path spawn");
    assert_eq!(classic.backend_name(), "ptyd");
    let ticks = |s: &DaemonPtySession| s.visible_text_rows().iter().filter_map(|r| r.trim().strip_prefix("tick=").and_then(|n| n.parse::<u64>().ok())).max();
    let first = wait_for("the old-path session's output", Duration::from_secs(10), || ticks(&classic));

    let store = Arc::new(TermSnapshotStore::at(home.join("run-one-owner").join("term")));
    let id = new_id();
    let backend: Arc<dyn PtyBackend> = Arc::new(K5HostBackend::new(Arc::clone(&owner)));
    let s1 = Session::spawn(id.clone(), spec(&id, "printf 'ONE-OWNER\\n'; while read l; do printf 'got:%s\\n' \"$l\"; done", &home), Arc::clone(&backend), opts(&store)).expect("spawn");
    wait_screen(&s1, "ONE-OWNER");
    s1.detach().expect("detach");
    drop(s1);
    let s2 = Session::adopt(id.clone(), backend, opts(&store)).expect("adopt");
    s2.write(b"still\n").unwrap();
    wait_screen(&s2, "got:still");

    assert!(!owner.is_dead(), "the daemon's owner connection is still the host's owner");
    assert_eq!(owner.generation(), gen, "never reconnected");
    assert!(ptyd.current_owner().is_some_and(|o| Arc::ptr_eq(&o, &owner)), "the same connection");
    let later = first + 10;
    wait_for("the old-path session still streaming", Duration::from_secs(10), || ticks(&classic).filter(|n| *n >= later));
    assert!(classic.is_child_alive());

    s2.kill().expect("kill");
    classic.kill();
}

/// A program that exits while no daemon holds it: the next daemon's
/// adoption reports its exit with its code, once, and the host forgets it.
#[test]
fn a_program_that_exited_while_no_daemon_held_it_is_reported_with_its_code() {
    let _g = setup();
    let host = OwnHost::start("c");
    let store = host.store();
    let id = new_id();
    let d1 = host.daemon();
    let s1 = Session::spawn(id.clone(), spec(&id, "printf 'BYE-SOON\\n'; sleep 1; exit 7", &host.home), Arc::new(K5HostBackend::new(d1)), opts(&store)).expect("spawn");
    wait_screen(&s1, "BYE-SOON");
    s1.detach().expect("detach before the exit");
    drop(s1);
    let d2 = host.daemon();
    wait_for("the exit while away", Duration::from_secs(10), || listed(&d2, &id).filter(|i| !matches!(i.state, k2_ptyd::proto::SessionState::Running)));

    let s2 = Session::adopt(id.clone(), Arc::new(K5HostBackend::new(Arc::clone(&d2))), opts(&store)).expect("adopt");
    let events = s2.subscribe_events();
    let st = wait_for("the reported exit", Duration::from_secs(10), || s2.exit_status());
    assert_eq!(st.code, Some(7));
    assert!(on_screen(&s2, "BYE-SOON"), "its output up to the exit: {:?}", s2.visible_text_rows());
    wait_for("the host record dropped", Duration::from_secs(10), || listed(&d2, &id).is_none().then_some(()));
    wait_for("the saved screen removed", Duration::from_secs(10), || store.load(&id).unwrap().is_none().then_some(()));
    let mut exits = 0;
    while let Ok(ev) = events.recv_timeout(Duration::from_millis(300)) {
        if matches!(ev, kessel_term::SessionEvent::Exited(_)) {
            exits += 1;
        }
    }
    assert!(exits <= 1, "the exit is said at most once after the subscribe");
}

/// A daemon lets go, then the program writes far more than the host's
/// ring holds: the next daemon keeps the saved screen's text and
/// scrollback and replays the whole ring on top. The ring really passed
/// the saved offset, so the test can't pass without proving it.
#[test]
fn the_scrollback_comes_back_after_the_ring_wrapped_past_the_saved_screen() {
    let _g = setup();
    let host = OwnHost::start("d");
    let store = host.store();
    let id = new_id();
    let go = host.home.join("go");
    let done = host.home.join("done");
    let script = format!(
        "pad=$(head -c 60 /dev/zero | tr '\\0' x); i=0; while [ $i -lt 100 ]; do printf 'hist=%d\\r\\n' $i; i=$((i+1)); done; \
         while [ ! -e '{go}' ]; do sleep 0.05; done; \
         i=0; while [ $i -lt 15000 ]; do printf 'flood=%d %s\\r\\n' $i \"$pad\"; i=$((i+1)); done; \
         printf 'flood-done\\r\\n'; echo 1 > '{done}'; sleep 120",
        go = go.display(),
        done = done.display()
    );
    // Spawned with the smallest ring (the old path's test does the same).
    let d1 = host.daemon();
    let mut meta = identity(&id, &host.home);
    meta["kessel_term"] = serde_json::json!({"label": "Wrap", "label_source": "locked", "pin": null});
    match d1
        .request(Request::Spawn {
            sid: id.as_str().into(),
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: Some(k2_ptyd::ring::MIN_RING as u64),
            meta,
            hold_pty: false,
        })
        .unwrap()
    {
        Reply::Spawned { .. } => {}
        other => panic!("{other:?}"),
    }
    let s1 = Session::adopt(id.clone(), Arc::new(K5HostBackend::new(Arc::clone(&d1))), opts(&store)).expect("daemon 1 adopts");
    let all_hist = |s: &Session| {
        let rows: Vec<String> = s.scan_rows(6000).into_iter().map(|r| r.text.trim_end().to_string()).collect();
        (0..100).all(|i| rows.iter().any(|r| r == &format!("hist={i}")))
    };
    wait_for("hist=0..99 on daemon 1", Duration::from_secs(10), || all_hist(&s1).then_some(()));
    let saved_at = s1.detach().expect("detach").safe_offset;
    drop(s1);

    std::fs::write(&go, "1").unwrap();
    wait_for("the flood", Duration::from_secs(60), || done.exists().then_some(()));
    let d2 = host.daemon();
    let info = listed(&d2, &id).expect("still running");
    assert!(info.ring_start > saved_at, "the ring passed the saved offset ({} <= {saved_at})", info.ring_start);

    let s2 = Session::adopt(id.clone(), Arc::new(K5HostBackend::new(d2)), opts(&store)).expect("daemon 2 adopts");
    assert_eq!(s2.adopted_screen(), Some(AdoptedScreen::Scrollback));
    wait_for("flood-done on daemon 2", Duration::from_secs(10), || on_screen(&s2, "flood-done").then_some(()));
    assert!(all_hist(&s2), "the history from before the wrap is kept");
    s2.kill().expect("kill");
}

/// The facade end to end: with the new engine, a survive session starts on
/// kessel-term on the host, is let go (kill and Drop then leave it alone),
/// and is taken back on kessel-term with its screen and label, as the same
/// program still taking input.
#[test]
fn a_survive_session_on_the_new_engine_is_let_go_and_taken_back_through_the_facade() {
    let _g = setup();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let cfg = DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), "stty -echo; printf 'FACADE-ONE\\n'; while read l; do printf 'got:%s\\n' \"$l\"; done".into()],
        cwd: Some(home.clone()),
        survive: true,
        label: "Facade".into(),
        ..DaemonPtyConfig::default()
    };
    let s1 = DaemonPtySession::spawn_kessel(cfg).expect("spawn on kessel-term");
    assert_eq!(s1.backend_name(), "kessel-term");
    assert!(s1.is_ptyd_hosted(), "a survive session runs on the host");
    let pid = s1.child_pid().expect("pid");
    let sid = s1.session_id.to_string();
    wait_for("the first line", Duration::from_secs(10), || s1.visible_text_rows().iter().any(|r| r.contains("FACADE-ONE")).then_some(()));
    s1.set_label("Renamed".into(), true);
    let meta = s1.ptyd_meta().expect("the host's meta");
    assert_eq!(meta["kessel_term"]["label"], "Renamed");
    assert_eq!(meta["label"], "Renamed", "the classic path's label too");
    let before = s1.visible_text_rows();

    assert!(s1.detach(), "let go");
    assert!(s1.is_detached());
    s1.kill();
    drop(s1);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "a let-go session is the next daemon's");

    let owner = k2_core::terminal::ptyd::client::global().owner().expect("owner");
    let info = wait_for("the host's record", Duration::from_secs(10), || {
        let Ok(Reply::Sessions { sessions }) = owner.request(Request::List) else { panic!("list") };
        sessions.into_iter().find(|s| s.sid == sid)
    });
    let s2 = DaemonPtySession::adopt_kessel(&info, owner, Duration::from_secs(5)).expect("adopt on kessel-term");
    assert_eq!(s2.backend_name(), "kessel-term");
    assert!(s2.is_ptyd_hosted() && s2.is_ptyd_adopted());
    assert_eq!(s2.child_pid(), Some(pid), "the same program");
    assert_eq!(s2.session_id.to_string(), sid);
    assert_eq!(s2.label(), "Renamed");
    assert_eq!(s2.visible_text_rows(), before, "the same screen");
    s2.mark_osc_ready();
    s2.write(b"back\n".to_vec());
    wait_for("input after the adoption", Duration::from_secs(10), || s2.visible_text_rows().iter().any(|r| r.contains("got:back")).then_some(()));
    s2.kill();
    wait_for("the program's end", Duration::from_secs(10), || (!alive(pid)).then_some(()));
}

/// What the test's placer saw and answers (one placer per process). Linux
/// only, as the placement is: elsewhere no process has a start time to place by.
#[cfg(target_os = "linux")]
static PLACED: Mutex<Vec<(String, u32, u64)>> = Mutex::new(Vec::new());
#[cfg(target_os = "linux")]
static PLACE_FAILS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The sessions the spawn hook was told of, with whether they were placed.
#[cfg(target_os = "linux")]
static TOLD: Mutex<Vec<(String, i32, bool)>> = Mutex::new(Vec::new());

#[cfg(target_os = "linux")]
fn install_placer() {
    k2_core::agent_cgroup::set_placer(Box::new(|ws, pid, start| {
        PLACED.lock().unwrap().push((ws.to_string(), pid, start));
        if PLACE_FAILS.load(std::sync::atomic::Ordering::SeqCst) {
            Err("refused by the test".into())
        } else {
            Ok(format!("/agents/a-{ws}"))
        }
    }));
    k2_core::terminal::ptyd::set_spawned_hook(|sid, pid, _| {
        let placed = PLACED.lock().unwrap().iter().any(|(_, p, _)| *p as i32 == pid);
        TOLD.lock().unwrap().push((sid.to_string(), pid, placed));
    });
}

#[cfg(target_os = "linux")]
fn identity_of(ws: &str) -> k2_core::agent_cgroup::SessionIsolation {
    k2_core::agent_cgroup::SessionIsolation {
        ws: ws.into(),
        identity: true,
        root_placed: true,
        fence: false,
        workspace: None,
        start: None,
        scope: None,
        secrets_dir: None,
        profile_reads: Vec::new(),
        given: Default::default(),
        record: false,
    }
}

/// A session with its agent's own identity is placed right after k2-ptyd
/// started it, by the start time k2-ptyd read, and only then told to the
/// vault; its environment is exactly the one given. Bites: tell the
/// vault first; skip the placement; add the daemon's environment.
#[cfg(target_os = "linux")]
#[test]
fn an_identity_session_is_placed_by_its_start_time_before_anything_knows_it() {
    let _g = setup();
    install_placer();
    PLACE_FAILS.store(false, std::sync::atomic::Ordering::SeqCst);
    let host = OwnHost::start("p");
    let owner = host.daemon();
    let id = new_id();
    let ws = format!("ws-{id}");
    let out = host.home.join("env");
    let script = format!("env > '{0}.part'; mv '{0}.part' '{0}'; exec sleep 60", out.display());
    let backend = K5HostBackend::new(Arc::clone(&owner)).isolated(identity_of(&ws));
    let s = Session::spawn(id.clone(), spec(&id, &script, &host.home), Arc::new(backend), opts(&host.store())).expect("placed: it starts");
    let pid = s.child_pid().expect("pid");
    let placed: Vec<_> = PLACED.lock().unwrap().iter().filter(|(w, ..)| *w == ws).cloned().collect();
    assert_eq!(placed.len(), 1, "placed once: {placed:?}");
    assert_eq!(placed[0].1 as i32, pid);
    assert_eq!(Some(placed[0].2), k2_core::agent_cgroup::proc_start_time(pid as u32), "k2-ptyd's own reading");
    let told: Vec<_> = TOLD.lock().unwrap().iter().filter(|(s, ..)| s == id.as_str()).cloned().collect();
    assert_eq!(told, vec![(id.to_string(), pid, true)], "the vault is told once, after the placement");
    let env = wait_for("the program's environment", Duration::from_secs(10), || std::fs::read_to_string(&out).ok());
    assert!(env.lines().any(|l| l == "PATH=/usr/bin:/bin"), "what the start was given: {env}");
    assert!(!env.lines().any(|l| l.starts_with("HOME=")), "nothing but what the start was given: {env}");
    s.kill().expect("kill");
}

/// A session that can't be placed doesn't start: the error says so and keeps
/// its kind, the process is gone, k2-ptyd has no record of it (nothing for a
/// restarted daemon to adopt), and the vault never hears of it. Bites: leave
/// k2-ptyd's record; go on after the refusal.
#[cfg(target_os = "linux")]
#[test]
fn an_identity_session_that_cannot_be_placed_leaves_nothing() {
    let _g = setup();
    install_placer();
    PLACE_FAILS.store(true, std::sync::atomic::Ordering::SeqCst);
    let host = OwnHost::start("r");
    let owner = host.daemon();
    let id = new_id();
    let ws = format!("ws-{id}");
    let backend = K5HostBackend::new(Arc::clone(&owner)).isolated(identity_of(&ws));
    let e = Session::spawn(id.clone(), spec(&id, "sleep 60", &host.home), Arc::new(backend), opts(&host.store())).err().expect("not placed: it doesn't start");
    PLACE_FAILS.store(false, std::sync::atomic::Ordering::SeqCst);
    match &e {
        kessel_term::Error::Io(io) => assert_eq!(io.kind(), std::io::ErrorKind::PermissionDenied, "{e}"),
        other => panic!("not the placement's refusal: {other}"),
    }
    assert!(e.to_string().contains("refused by the test"), "{e}");
    let pid = PLACED.lock().unwrap().iter().find(|(w, ..)| *w == ws).expect("the placement was asked for").1 as i32;
    wait_for("the helper's end", Duration::from_secs(10), || (!alive(pid)).then_some(()));
    wait_for("k2-ptyd to have no record", Duration::from_secs(10), || listed(&owner, &id).is_none().then_some(()));
    let Ok(Reply::Sessions { sessions }) = owner.request(Request::List) else { panic!("list") };
    assert!(sessions.is_empty(), "nothing left on the host: {sessions:?}");
    assert!(!TOLD.lock().unwrap().iter().any(|(s, ..)| s == id.as_str()), "the vault was never told");
}
