//! A session on kessel-term (the `terminal_engine` switch's new engine)
//! through `DaemonPtySession`: which sessions take it
//! ([`DaemonPtySession::kessel_fallback_reason`]), their start on the
//! classic path's own prelude ([`DaemonPtySession::spawn_kessel`]), the
//! events bridge to K5's observers and the OSC 7501 tap. The facade's
//! branch in each method is beside the classic code in `daemon_pty.rs`.

use super::*;

/// OSC 7501 for a kessel-term session: kessel-term hands every byte it
/// feeds its screen to this tap, in order, live or replayed, and K5's
/// [`crate::terminal::osc_status::OscTap`] reads it as the classic path's
/// interceptor does. Unix only, as that interceptor.
#[cfg(unix)]
pub(super) struct OscByteTap(pub(super) Mutex<crate::terminal::osc_status::OscTap>);

#[cfg(unix)]
impl kessel_term::ByteTap for OscByteTap {
    fn on_bytes(&self, offset: u64, bytes: &[u8], is_live: bool) {
        self.0.lock().feed(offset, bytes, !is_live);
    }

    fn on_reattach(&self, gapped: bool, live_end: u64) {
        self.0.lock().reattach(gapped, live_end);
    }

    fn on_close(&self) {
        self.0.lock().close();
    }
}

/// The environment naming a file where a test build writes one line per
/// session start or adoption: `<engine> <sid> <why>` (a suite run on the
/// new engine counts what ran where). Test builds only: a release build has
/// neither the name nor any write.
#[cfg(any(test, feature = "test-util"))]
pub const TEST_ENGINE_TRACE_ENV: &str = "K5_TEST_ENGINE_TRACE";

/// One line of [`TEST_ENGINE_TRACE_ENV`]'s file (test builds only).
pub fn trace_engine(session_id: &str, engine: &str, why: &str) {
    #[cfg(any(test, feature = "test-util"))]
    if let Some(path) = std::env::var_os(TEST_ENGINE_TRACE_ENV).filter(|p| !p.is_empty()) {
        use std::io::Write;
        let line = format!("{engine} {session_id} {why}\n");
        let written = std::fs::OpenOptions::new().create(true).append(true).open(&path).and_then(|mut f| f.write_all(line.as_bytes()));
        // A trace that can't be written is said, never a panic: a start or
        // an adoption on another thread may outlive a test's temp folder.
        if let Err(e) = written {
            log_debug!("[terminal-engine] WARN the engine trace {} can't be written: {e}", std::path::Path::new(&path).display());
        }
    }
    #[cfg(not(any(test, feature = "test-util")))]
    let _ = (session_id, engine, why);
}

/// What [`DaemonPtySession::plan_child`] decided, before anything is
/// armed: the engine is chosen by its pane plan.
pub(crate) struct Planned {
    pub(super) spawn_args: Vec<String>,
    pub(super) store_args: Vec<String>,
    pub(super) child_env: HashMap<String, String>,
    pub(super) path_for_resolve: String,
    pub(super) sid_text: String,
    /// [`crate::pane::launch::Plan::Pane`] starts the agent pane, which only
    /// the classic path runs; typed keys or no pane at all run here too.
    pub(super) pane_plan: crate::pane::launch::Plan,
}

/// Why isolation `iso` keeps a session on the classic path, or `None` for
/// the one kind kessel-term starts: the agent's own identity and nothing
/// else. Every field is named, so a new one doesn't compile until it is
/// decided here.
fn isolation_reason(iso: &crate::agent_cgroup::SessionIsolation) -> Option<&'static str> {
    let crate::agent_cgroup::SessionIsolation {
        ws: _,
        identity,
        // Who places it: the helper waits for either, on both engines.
        root_placed: _,
        fence,
        // The fence's view only (nothing without one).
        workspace: _,
        start: _,
        secrets_dir: _,
        profile_reads: _,
        given: _,
        scope,
        record,
    } = iso;
    if *fence {
        return Some("isolation_fence");
    }
    if !*identity {
        return Some("isolation");
    }
    // Record mode lets a session run unplaced: classic only.
    if *record {
        return Some("isolation_record");
    }
    if scope.is_some() {
        return Some("isolation_scope");
    }
    None
}

impl DaemonPtySession {
    /// The part of a spawn both terminal engines share ([`Self::spawn`] and
    /// [`Self::spawn_kessel`]): the hand-off and `--resume` checks, the
    /// child's environment (PATH, the agent-spawn guard, Codex
    /// `--no-daemon`, the tab marker, the agent's process name, TERM, the
    /// brand's session env, the locale, the browser and git shims) and the
    /// pane launch. Nothing is started here. The engines call its two halves
    /// ([`Self::plan_child`], then `finish_child`); tests call it whole.
    #[cfg(test)]
    pub(super) fn prepare_child(cfg: &DaemonPtyConfig) -> Result<Prepared, io::Error> {
        let planned = Self::plan_child(cfg)?;
        Self::finish_child(cfg, planned)
    }

    /// Why the session `cfg` describes doesn't start on kessel-term (it starts
    /// on the classic path, [`Self::spawn`], instead), or `None` for a
    /// session that does. A session that needs what only the classic path
    /// gives keeps it. Never skips a fence: of all isolation only the agent's
    /// own identity runs here, and only on K5's terminal host
    /// ([`Self::spawn_kessel`] starts one in this process classic). The
    /// agent pane is no field here: [`Self::spawn_kessel`] decides it by the
    /// launch's plan (a pane plan starts on the classic path).
    pub fn kessel_fallback_reason(cfg: &DaemonPtyConfig) -> Option<&'static str> {
        if let Some(why) = cfg.isolation.as_ref().and_then(isolation_reason) {
            return Some(why);
        }
        if !matches!(cfg.sandbox, SandboxSpec::Passthrough) {
            return Some("sandbox");
        }
        if cfg.overlay.is_some() {
            return Some("overlay");
        }
        if cfg.cell_uid.is_some() {
            return Some("cell_uid");
        }
        if !cfg.drain_on_exit {
            return Some("no_drain_on_exit");
        }
        None
    }

    /// Start the session `cfg` describes on kessel-term (the
    /// `terminal_engine` switch's new engine): the child's environment and
    /// program exactly as [`Self::spawn`] builds them
    /// (the shared prelude, [`Self::plan_child`] and `finish_child`), on
    /// kessel-term's in-process PTY or K5's terminal host. Refused
    /// for a session [`Self::kessel_fallback_reason`] names: the caller
    /// starts that one with [`Self::spawn`].
    /// A `survive` session the classic path would give to k2-ptyd runs on
    /// kessel-term on that host ([`crate::terminal::ptyd::kessel_host`]), so
    /// it outlives a daemon restart; any other on the in-process PTY.
    ///
    /// The agent pane runs only on the classic path: a launch the plan
    /// gives the pane (the user chose the pane for that provider) starts
    /// there, planned once ([`Self::spawn_planned`]); typed keys or no pane
    /// at all (the vendor's own program) run here.
    pub fn spawn_kessel(cfg: DaemonPtyConfig) -> Result<Arc<Self>, io::Error> {
        let planned = match Self::plan_kessel(&cfg)? {
            Ok(planned) => planned,
            Err(planned) => return Self::spawn_planned(cfg, *planned),
        };
        // Nothing is started or connected for a session that isn't kessel-term's.
        #[cfg(unix)]
        if cfg.survive && Self::choose_backend(&cfg).0 == crate::terminal::ptyd::Backend::Ptyd {
            let host = crate::terminal::ptyd::kessel_host::K5HostBackend::global().map_err(io::Error::other)?;
            let host = match cfg.isolation.clone() {
                Some(iso) => host.isolated(iso),
                None => host,
            };
            return Self::spawn_kessel_planned(cfg, planned, Arc::new(host));
        }
        // In this process a session with its agent's own identity can't be
        // placed before its first byte is read: the classic path starts it.
        if cfg.isolation.is_some() {
            log_debug!("[terminal-engine] session={} starts on the classic path: isolation_in_process", cfg.session_id);
            trace_engine(&cfg.session_id.to_string(), "classic", "isolation_in_process");
            return Self::spawn_planned(cfg, planned);
        }
        Self::spawn_kessel_planned(cfg, planned, Arc::new(kessel_term::backend::local::LocalPtyBackend::new()))
    }

    /// [`Self::spawn_kessel`] on `backend` (tests give kessel-term's
    /// in-memory one).
    #[cfg(test)]
    pub(crate) fn spawn_kessel_on(cfg: DaemonPtyConfig, backend: Arc<dyn kessel_term::PtyBackend>) -> Result<Arc<Self>, io::Error> {
        match Self::plan_kessel(&cfg)? {
            Ok(planned) => Self::spawn_kessel_planned(cfg, planned, backend),
            Err(planned) => Self::spawn_planned(cfg, *planned),
        }
    }

    /// The child planned for kessel-term: `Ok` to start it here, `Err` with
    /// the same plan when the agent pane starts it (the classic path). A
    /// session kessel-term doesn't take is refused before anything is planned.
    fn plan_kessel(cfg: &DaemonPtyConfig) -> Result<Result<Planned, Box<Planned>>, io::Error> {
        if let Some(why) = Self::kessel_fallback_reason(cfg) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("kessel-term doesn't start this session (it has {why})")));
        }
        let planned = Self::plan_child(cfg)?;
        // Whatever changes from here on (the agent pane's switch turned on or
        // off), this start goes the way its plan says, whole.
        #[cfg(test)]
        seam::after_plan();
        if matches!(planned.pane_plan, crate::pane::launch::Plan::Pane(_)) {
            log_debug!("[terminal-engine] session={} starts on the classic path: the agent pane", cfg.session_id);
            trace_engine(&cfg.session_id.to_string(), "classic", "pane");
            return Ok(Err(Box::new(planned)));
        }
        Ok(Ok(planned))
    }

    /// Start a child planned for kessel-term (typed keys or no pane) on `backend`.
    fn spawn_kessel_planned(cfg: DaemonPtyConfig, planned: Planned, backend: Arc<dyn kessel_term::PtyBackend>) -> Result<Arc<Self>, io::Error> {
        let Prepared { mut child_env, shell, store_args, pane_guard, pane_spec } = Self::finish_child(&cfg, planned)?;
        child_env.insert(TERMINAL_ENGINE_ENV.to_string(), "kessel-term".to_string());
        // The plan was no pane, so nothing was minted or armed.
        if pane_guard.is_some() || pane_spec.is_some() {
            return Err(io::Error::other("kessel-term: a pane launch starts on the classic path"));
        }
        // On K5's terminal host: the identity a restarted daemon adopts it
        // by (the classic spawn's), and its screen saved for that daemon.
        let hosted = super::hosted::is_host_backend(backend.name());
        // Only that host places a session in its agent's cgroup.
        if cfg.isolation.is_some() && !hosted {
            return Err(io::Error::other("kessel-term: an isolated session starts only on the terminal host"));
        }
        crate::agent_pty_hold::settle_before_spawn().map_err(io::Error::other)?;
        trace_engine(&cfg.session_id.to_string(), "kessel-term", backend.name());
        let id = kessel_term::SessionId::new(cfg.session_id.to_string()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        let spawn_prog = shell.as_ref().map(|s| s.program.clone()).unwrap_or_else(|| "(login-shell)".to_string());
        let path_entries = login_path::env_path_entry(&child_env).map(|(_, v)| crate::terminal::path_env::entry_count(v)).unwrap_or(0);
        // The classic path's own wrap: the exec helper in front of an
        // isolated session's program (never the fenced device mode here, so
        // no terminal to hold).
        let IsolatedChild { shell, child_env, helper_spec: _, pty_hold } = Self::isolate_child(&cfg, shell, child_env, None, false, false)?;
        if pty_hold.is_some() {
            return Err(io::Error::other("kessel-term: a session whose terminal is held starts on the classic path"));
        }
        let argv: Vec<String> = match shell {
            Some(s) => std::iter::once(s.program).chain(s.args).collect(),
            None => Vec::new(),
        };
        // As the classic passthrough backend: on Windows a folder that isn't
        // there starts the program in the daemon's own.
        #[cfg(windows)]
        let cwd = cfg.cwd.clone().filter(|p| p.is_dir());
        #[cfg(not(windows))]
        let cwd = cfg.cwd.clone();
        #[cfg(unix)]
        let meta = if hosted { Self::ptyd_spawn_meta(&cfg, &store_args, None) } else { serde_json::Value::Null };
        #[cfg(not(unix))]
        let meta = serde_json::Value::Null;
        let spec = kessel_term::SpawnSpec {
            argv,
            env: child_env.into_iter().collect(),
            cwd,
            cols: cfg.cols.max(1),
            rows: cfg.rows.max(1),
            meta,
        };
        // OSC 7501: live from the first byte, as the classic in-process path,
        // and like it on Unix only (ConPTY's passthrough and exit order are
        // the PRD's Windows gate): on Windows the status is never fed.
        let osc = OscStatus::new(true);
        #[cfg(unix)]
        let taps: Vec<Arc<dyn kessel_term::ByteTap>> = vec![Arc::new(OscByteTap(Mutex::new(crate::terminal::osc_status::OscTap::new(Arc::clone(&osc), 0))))];
        #[cfg(not(unix))]
        let taps: Vec<Arc<dyn kessel_term::ByteTap>> = Vec::new();
        let local = backend.name() == "local";
        let opts = kessel_term::SessionOptions {
            label: cfg.label.clone(),
            label_source: match cfg.label_source {
                LabelSource::Pty => kessel_term::LabelSource::Pty,
                LabelSource::Seed => kessel_term::LabelSource::Seed,
                LabelSource::Locked => kessel_term::LabelSource::Locked,
            },
            // The classic kill's grace between the hangup and the kill.
            kill_grace: Duration::from_millis(100),
            // The pane id the grid socket stamps on its snapshots.
            pane_id: Some(format!("kessel-{}", cfg.session_id)),
            taps,
            snapshots: super::hosted::kessel_screen_store(hosted),
            // The classic path's checkpoint period (and its debug builds'
            // test knob), so both engines save a running screen alike.
            #[cfg(unix)]
            checkpoint_every: crate::terminal::ptyd::io::checkpoint_every(),
            ..kessel_term::SessionOptions::default()
        };
        let kessel = match kessel_term::Session::spawn(id, spec, backend, opts) {
            Ok(k) => k,
            Err(e) => {
                log_debug!(
                    "[daemon_pty] spawn failed session={} engine=kessel-term program={} path_entries={} err={}",
                    cfg.session_id,
                    spawn_prog,
                    path_entries,
                    e
                );
                let kind = match &e {
                    kessel_term::Error::Io(io) => io.kind(),
                    _ => io::ErrorKind::Other,
                };
                return Err(io::Error::new(kind, format!("kessel-term: {e}")));
            }
        };
        #[cfg(test)]
        tests_seam::wait_for_exit_before_subscribe(&kessel);
        // The bridge below hands every event on to K5's observers. A child
        // that exited before this subscribe is caught there (its hub is
        // already closed: the bridge reads the exit status).
        let events = kessel.subscribe_events();
        let child_pid = kessel.child_pid();
        // As the classic path: the child joins the agents' memory budget
        // (only a real process: another backend's pid is its own).
        if let Some(pid) = child_pid.and_then(|p| u32::try_from(p).ok()).filter(|_| local) {
            crate::agents_leaf::join(pid);
        }

        let parts = super::hosted::KesselParts { session_id: cfg.session_id, cwd: cfg.cwd, program: cfg.program, sandbox: cfg.sandbox, args: store_args, label: cfg.label, label_source: cfg.label_source };
        let session = Self::from_kessel(kessel, parts, osc);
        #[cfg(test)]
        let events = match tests_seam::defer_bridge(events) {
            Some(events) => events,
            None => return Ok(session),
        };
        Self::bridge_kessel_events(&session, events)?;
        log_debug!("[terminal-engine] session={} started on kessel-term pid={:?}", session.session_id, session.pid);
        Ok(session)
    }

    /// The facade over a kessel-term session (started, or adopted from
    /// K5's terminal host).
    pub(super) fn from_kessel(kessel: kessel_term::Session, parts: super::hosted::KesselParts, osc: Arc<OscStatus>) -> Arc<Self> {
        let (events_tx, initial_rx) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        drop(initial_rx);
        let listener = DaemonEventListener::new(events_tx.clone(), Arc::new(std::sync::OnceLock::new()));
        let active_subscriber = Arc::clone(&listener.active);
        let exit_latch = Arc::clone(&listener.exited);
        let clipboard_tx = listener.clip_tx.clone();
        // Never fed: kessel-term keeps the screen. Only the classic grid
        // socket and emitter read `term()`, and a kessel-term session never
        // reaches them (its socket is `kessel_ws`).
        let term = Arc::new(FairMutex::new(Term::new(TermConfig::default(), &TermSize { cols: 1, rows: 1 }, listener)));
        let (label_tx, label_rx) = broadcast::channel::<String>(16);
        drop(label_rx);
        let (pin_tx, pin_rx) = broadcast::channel::<Option<(u16, u16)>>(16);
        drop(pin_rx);
        Arc::new(Self {
            started: Instant::now(),
            session_id: parts.session_id,
            cwd: parts.cwd,
            program: parts.program,
            sandbox: parts.sandbox,
            pid: kessel.child_pid(),
            killed: std::sync::atomic::AtomicBool::new(false),
            args: parts.args,
            term,
            pty_io: PtyIo::Kessel(kessel),
            events_tx,
            child_exited: std::sync::atomic::AtomicBool::new(false),
            active_subscriber,
            exit_latch,
            clipboard_tx,
            ever_attached: std::sync::atomic::AtomicBool::new(false),
            viewer_count: std::sync::atomic::AtomicUsize::new(0),
            active_cols: std::sync::atomic::AtomicU16::new(0),
            active_rows: std::sync::atomic::AtomicU16::new(0),
            pinned_cols: std::sync::atomic::AtomicU16::new(0),
            pinned_rows: std::sync::atomic::AtomicU16::new(0),
            pinned_set_by: Mutex::new(None),
            pin_tx,
            ephemeral_pin_owner: std::sync::atomic::AtomicU64::new(0),
            viewports: Mutex::new(HashMap::new()),
            viewport_clock: std::sync::atomic::AtomicU64::new(0),
            resize_gate: Mutex::new(ResizeGate { pending: None, deadline: Instant::now(), flusher_live: false, last_applied: None }),
            resizes_applied: std::sync::atomic::AtomicU64::new(0),
            resize_generation: std::sync::atomic::AtomicU64::new(0),
            before_resize: Mutex::new(None),
            keep_screen_on_resize: std::sync::atomic::AtomicBool::new(false),
            label: std::sync::RwLock::new(parts.label),
            label_source: std::sync::RwLock::new(parts.label_source),
            label_tx,
            osc,
        })
    }

    /// The events bridge of a kessel-term session: one thread hands
    /// kessel-term's events to K5's observers, as the classic path's
    /// listener does: the screen, titles and the bell on
    /// [`Self::subscribe_events`], the exit as `ChildExit`, labels on
    /// [`Self::subscribe_labels`], pins on [`Self::subscribe_pins`].
    /// Neither side counts it as a viewer (GH#22). It holds the session
    /// weakly and ends with the program's exit, or once the session is
    /// gone.
    pub(super) fn bridge_kessel_events(session: &Arc<Self>, events: kessel_term::EventSubscription) -> Result<(), io::Error> {
        let weak = Arc::downgrade(session);
        std::thread::Builder::new()
            .name(format!("k5-kt-events {}", session.session_id))
            .spawn(move || loop {
                let ev = match events.recv_timeout(Duration::from_secs(1)) {
                    Ok(ev) => ev,
                    Err(kessel_term::RecvError::Lagged(n)) => {
                        if let Some(s) = weak.upgrade() {
                            log_debug!("[terminal-engine] session={} events bridge lagged {n} events: resynced", s.session_id);
                            s.resync_from_kessel();
                        }
                        continue;
                    }
                    // The hub closed without an exit or a let-go reaching this
                    // bridge (the child exited before the subscribe, or the exit
                    // was among events it lagged past): the exit, from its status.
                    Err(kessel_term::RecvError::Closed) => {
                        if let Some(s) = weak.upgrade() {
                            if let Some(st) = s.kessel_session().and_then(kessel_term::Session::exit_status) {
                                s.send_child_exit(exit_status_of(st));
                            }
                        }
                        return;
                    }
                    Err(_) => {
                        if weak.strong_count() == 0 {
                            return;
                        }
                        continue;
                    }
                };
                let Some(s) = weak.upgrade() else { return };
                if !s.forward_kessel_event(ev) {
                    return;
                }
            })
            .map(drop)
    }

    /// After the bridge lagged past events: what they would have said, as it
    /// is now (the size, the label, the pin), and a Wakeup for the screen.
    fn resync_from_kessel(&self) {
        use std::sync::atomic::Ordering;
        let Some(k) = self.kessel_session() else { return };
        let (cols, rows) = k.dims();
        self.active_cols.store(cols, Ordering::Relaxed);
        self.active_rows.store(rows, Ordering::Relaxed);
        self.resize_generation.fetch_add(1, Ordering::Release);
        let _ = self.label_tx.send(k.label().0);
        let _ = self.pin_tx.send(k.pinned());
        let _ = self.events_tx.send(AlacEvent::Wakeup);
        #[cfg(test)]
        tests_seam::after_resync(&self.session_id);
    }

    /// One kessel-term event to K5's channels. False after the last one
    /// (the exit, or a let-go): nothing follows it.
    fn forward_kessel_event(&self, ev: kessel_term::SessionEvent) -> bool {
        use kessel_term::SessionEvent as E;
        use std::sync::atomic::Ordering;
        match ev {
            E::Wakeup => {
                let _ = self.events_tx.send(AlacEvent::Wakeup);
            }
            E::Title(t) => {
                let _ = self.events_tx.send(AlacEvent::Title(t));
            }
            E::ResetTitle => {
                let _ = self.events_tx.send(AlacEvent::ResetTitle);
            }
            E::Bell => {
                let _ = self.events_tx.send(AlacEvent::Bell);
            }
            E::LabelChanged(label) => {
                let _ = self.label_tx.send(label);
            }
            E::PinChanged(dims) => {
                let _ = self.pin_tx.send(dims);
            }
            // The size the PTY took: what a reused session's fit and a
            // pinned chat's fit read back (`active_cols`/`active_rows`).
            E::Resized { cols, rows } => {
                self.active_cols.store(cols, Ordering::Relaxed);
                self.active_rows.store(rows, Ordering::Relaxed);
                self.resize_generation.fetch_add(1, Ordering::Release);
            }
            E::Exited(st) => {
                self.send_child_exit(exit_status_of(st));
                return false;
            }
            E::Detached => return false,
            // A lost host is followed by `Exited`; anything newer is not
            // one of K5's events.
            _ => {}
        }
        true
    }

    /// The kessel-term session, when this one runs on kessel-term (its grid
    /// socket attaches viewers to it: `kessel_ws`).
    pub fn kessel_session(&self) -> Option<&kessel_term::Session> {
        match &self.pty_io {
            PtyIo::Kessel(k) => Some(k),
            _ => None,
        }
    }

    /// The screen size.
    pub fn dims(&self) -> (u16, u16) {
        Self::current_dims(self)
    }

    /// A full grid snapshot of the screen and its scrollback. `pane_id` is
    /// stamped on a classic session's snapshot; a kessel-term session stamps
    /// its own.
    pub fn grid_snapshot(&self, pane_id: &str) -> crate::terminal::TermGridSnapshot {
        match &self.pty_io {
            PtyIo::Kessel(k) => k.snapshot(),
            _ => crate::terminal::snapshot_term(pane_id, &*self.term.lock(), 0),
        }
    }

    /// Whether a viewer ever attached (the never-attached bare-shell cap):
    /// a grid-socket registration ([`Self::attach_viewer`]), or a kessel-term
    /// viewer.
    pub fn was_ever_attached(&self) -> bool {
        self.ever_attached.load(std::sync::atomic::Ordering::Relaxed) || self.kessel_session().is_some_and(kessel_term::Session::ever_attached)
    }

    /// [`Self::label_source`] of a kessel-term session.
    pub(super) fn kessel_label_source(&self) -> Option<LabelSource> {
        Some(match self.kessel_session()?.label().1 {
            kessel_term::LabelSource::Pty => LabelSource::Pty,
            kessel_term::LabelSource::Seed => LabelSource::Seed,
            kessel_term::LabelSource::Locked => LabelSource::Locked,
        })
    }

    /// [`Self::try_set_label_from_pty`] of a kessel-term session. K5's own
    /// label lock (unused otherwise for a kessel-term session) makes the
    /// check and the set one step against `set_label`: a lock that lands in
    /// between waits, and is never overwritten.
    pub(super) fn kessel_title_label(&self, title: String) -> Option<String> {
        let k = self.kessel_session()?;
        let _one = self.label.write().expect("label rwlock poisoned");
        if matches!(k.label().1, kessel_term::LabelSource::Locked) || k.label().0 == title {
            return None;
        }
        #[cfg(test)]
        tests_seam::between_label_check_and_set();
        k.set_label(title.clone(), false);
        Some(title)
    }

    /// [`Self::is_child_alive`] of a kessel-term session where no OS probe
    /// applies: `Some(false)` once it ended, `Some(true)` on another
    /// backend (its pid is no process here: its word is final), `None` for
    /// the local PTY (the caller probes the pid as for a classic session).
    pub(super) fn kessel_alive_without_probe(&self) -> Option<bool> {
        let k = self.kessel_session()?;
        if !k.is_child_alive() {
            return Some(false);
        }
        // K5's terminal host runs it here: probed as a classic session.
        (k.backend_name() != "local" && !super::hosted::is_host_backend(k.backend_name())).then_some(true)
    }

    /// [`Self::kill`] of a kessel-term session (true: it was one): the same
    /// hangup to the child's process group, the kill after the grace (100 ms,
    /// `spawn_kessel`) and the reap, by its PTY's own thread. Returns once
    /// the child is reaped.
    pub(super) fn kill_kessel(&self) -> bool {
        let Some(k) = self.kessel_session() else { return false };
        // Windows: closing the ConPTY alone leaves an agent CLI's node and
        // tool children running; end the tree first, as the classic kill.
        #[cfg(windows)]
        if let Some(p) = self.pid.and_then(|p| u32::try_from(p).ok()).filter(|p| *p > 0 && k.backend_name() == "local") {
            crate::win_proc::terminate_tree(p);
        }
        match k.kill() {
            Ok(()) => log_debug!("[v2-kill] session={} kessel-term reaped child pid={:?}", self.session_id, self.pid),
            Err(e) => log_debug!("[v2-kill] session={} kessel-term kill pid={:?}: {e}", self.session_id, self.pid),
        }
        true
    }

    /// [`Self::set_label`] of a kessel-term session (true: it was one).
    /// kessel-term keeps the label; its change reaches every viewer and
    /// `subscribe_labels` through the events bridge.
    pub(super) fn kessel_set_label(&self, label: &str, lock: bool) -> bool {
        let Some(k) = self.kessel_session() else { return false };
        let _one = self.label.write().expect("label rwlock poisoned");
        k.set_label(label.to_owned(), lock);
        true
    }
}

/// [`DaemonPtySession::try_write`] on kessel-term. Never waits: over
/// kessel-term's input budget (its program isn't reading) it is refused
/// whole, as Busy.
pub(super) fn try_write(k: &kessel_term::Session, bytes: Cow<'static, [u8]>) -> Result<(), WriteRefused> {
    k.try_write(&bytes).map_err(|e| match e {
        kessel_term::WriteRefused::Busy { .. } => WriteRefused::Busy,
        _ => WriteRefused::Closed,
    })
}

/// A kessel-term exit as the `ChildExit` status K5's observers read: the
/// code, or the signal that ended it. An exit nothing could read (the
/// child was gone before its status was taken) reads as a hangup, as the
/// classic path's kill of a ptyd session reports it.
#[cfg(unix)]
pub(super) fn exit_status_of(st: kessel_term::ExitStatus) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    match (st.code, st.signal) {
        (Some(code), _) => std::process::ExitStatus::from_raw((code & 0xff) << 8),
        // A real signal number only (1..=126): 0 would read as exit 0, 127 as
        // a stop.
        (None, Some(sig)) if (1..=126).contains(&sig) => std::process::ExitStatus::from_raw(sig),
        _ => std::process::ExitStatus::from_raw(libc::SIGHUP),
    }
}

/// See the Unix one: on Windows the code (1 when none was read).
#[cfg(windows)]
pub(super) fn exit_status_of(st: kessel_term::ExitStatus) -> std::process::ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(st.code.map_or(1, |c| c as u32))
}

#[cfg(test)]
pub(crate) mod seam {
    use std::cell::{Cell, RefCell};
    thread_local! {
        /// A kessel-term spawn on this thread waits for its child's exit
        /// before it subscribes (the race of a child that exits at once).
        pub(crate) static EXIT_BEFORE_SUBSCRIBE: Cell<bool> = const { Cell::new(false) };
        /// A kessel-term spawn on this thread keeps its events here instead
        /// of starting the bridge (`start_bridge` starts it).
        pub(crate) static DEFER_BRIDGE: Cell<bool> = const { Cell::new(false) };
        pub(crate) static DEFERRED: RefCell<Option<kessel_term::EventSubscription>> = const { RefCell::new(None) };
        /// Run between `try_set_label_from_pty`'s check and its set.
        pub(crate) static BETWEEN_LABEL_CHECK_AND_SET: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
        /// Run once a kessel-term start has its plan, before it acts on it.
        pub(crate) static AFTER_PLAN: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    }

    pub(crate) fn after_plan() {
        AFTER_PLAN.with(|f| {
            if let Some(f) = f.borrow().as_ref() {
                f();
            }
        });
    }

    pub(crate) fn wait_for_exit_before_subscribe(k: &kessel_term::Session) {
        if EXIT_BEFORE_SUBSCRIBE.with(Cell::get) {
            let t0 = std::time::Instant::now();
            // Exited and its hub closed: a new subscription starts closed.
            while k.exit_status().is_none() || k.subscribe_events().try_recv() != Err(kessel_term::RecvError::Closed) {
                assert!(t0.elapsed() < std::time::Duration::from_secs(10), "the child never exited");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    /// `Some(events)`: start the bridge now; `None`: kept for `start_bridge`.
    pub(crate) fn defer_bridge(events: kessel_term::EventSubscription) -> Option<kessel_term::EventSubscription> {
        if !DEFER_BRIDGE.with(Cell::get) {
            return Some(events);
        }
        DEFERRED.with(|d| *d.borrow_mut() = Some(events));
        None
    }

    pub(crate) fn start_bridge(s: &std::sync::Arc<crate::terminal::daemon_pty::DaemonPtySession>) {
        let events = DEFERRED.with(|d| d.borrow_mut().take()).expect("a deferred bridge");
        crate::terminal::daemon_pty::DaemonPtySession::bridge_kessel_events(s, events).expect("the bridge");
    }

    /// Gates a test armed, by session: that session's bridge waits after
    /// a resync until the test lets it go (so the resync's own events can
    /// be read alone). Keyed by session, so tests in one process never take
    /// each other's.
    static RESYNC_GATES: std::sync::Mutex<Vec<(String, std::sync::mpsc::Receiver<()>)>> = std::sync::Mutex::new(Vec::new());

    /// An armed gate. Dropping it (or `release`) lets the bridge go and
    /// clears the slot, whatever the test did.
    pub(crate) struct ResyncGate {
        session: String,
        go: Option<std::sync::mpsc::Sender<()>>,
    }

    impl ResyncGate {
        pub(crate) fn arm(session: &crate::session::SessionId) -> ResyncGate {
            let (go, rx) = std::sync::mpsc::channel();
            let session = session.to_string();
            RESYNC_GATES.lock().unwrap_or_else(|e| e.into_inner()).push((session.clone(), rx));
            ResyncGate { session, go: Some(go) }
        }

        pub(crate) fn release(mut self) {
            self.open();
        }

        fn open(&mut self) {
            RESYNC_GATES.lock().unwrap_or_else(|e| e.into_inner()).retain(|(s, _)| *s != self.session);
            if let Some(go) = self.go.take() {
                let _ = go.send(());
            }
        }
    }

    impl Drop for ResyncGate {
        fn drop(&mut self) {
            self.open();
        }
    }

    pub(crate) fn after_resync(session: &crate::session::SessionId) {
        let key = session.to_string();
        let gate = {
            let mut gates = RESYNC_GATES.lock().unwrap_or_else(|e| e.into_inner());
            gates.iter().position(|(s, _)| *s == key).map(|i| gates.remove(i).1)
        };
        if let Some(rx) = gate {
            // Let go by the test, or by its guard's drop (a closed channel).
            let _ = rx.recv_timeout(std::time::Duration::from_secs(20));
        }
    }

    pub(crate) fn between_label_check_and_set() {
        BETWEEN_LABEL_CHECK_AND_SET.with(|h| {
            if let Some(f) = h.borrow().as_ref() {
                f();
            }
        });
    }
}
