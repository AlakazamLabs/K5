//! kessel-term sessions on K5's terminal host (k2-ptyd), on the facade:
//! which sessions the host keeps, their adoption after a restart, and the
//! identity meta both terminal engines record there.

use super::*;

/// The identity half of a kessel-term session (started, or adopted).
pub(super) struct KesselParts {
    pub(super) session_id: SessionId,
    pub(super) cwd: Option<PathBuf>,
    pub(super) program: Option<String>,
    pub(super) sandbox: SandboxSpec,
    pub(super) args: Vec<String>,
    pub(super) label: String,
    pub(super) label_source: LabelSource,
}

/// Whether a kessel-term backend named `name` is K5's terminal host
/// (k2-ptyd: the session outlives this daemon).
pub(super) fn is_host_backend(name: &str) -> bool {
    #[cfg(unix)]
    {
        name == crate::terminal::ptyd::kessel_host::BACKEND_NAME
    }
    #[cfg(not(unix))]
    {
        let _ = name;
        false
    }
}

/// Where a kessel-term session on K5's terminal host saves its screen for
/// the next daemon (`<home>/run/term`); none for a session that can't
/// outlive this one.
pub(super) fn kessel_screen_store(hosted: bool) -> Option<Arc<dyn kessel_term::SnapshotStore>> {
    #[cfg(unix)]
    if hosted {
        return Some(Arc::new(crate::terminal::ptyd::term_store::TermSnapshotStore::new()));
    }
    let _ = hosted;
    None
}

impl DaemonPtySession {
    /// The child's exit as it was sent to the session's event subscribers,
    /// once one was: an observer that subscribed after it (the child ended
    /// at once) still sees it here. Both engines and every backend keep it,
    /// set before the event goes out.
    pub fn exit_seen(&self) -> Option<std::process::ExitStatus> {
        self.exit_latch.get().copied()
    }

    /// Send the child's exit to the event subscribers, kept first for
    /// [`Self::exit_seen`].
    pub(super) fn send_child_exit(&self, st: std::process::ExitStatus) {
        let _ = self.exit_latch.set(st);
        let _ = self.events_tx.send(AlacEvent::ChildExit(st));
    }

    /// A session kessel-term started on K5's terminal host
    /// ([`Self::spawn_kessel`]), left running by a previous daemon, taken
    /// back on kessel-term: its saved screen (or the host's ring), label,
    /// pin and size come back ([`kessel_term::Session::adopt`]), and the
    /// program is untouched. OSC 7501 reports count only once the caller
    /// marks it ready ([`Self::mark_osc_ready`]), as for a classic adoption.
    /// Returns once the replay reached the live offset (bounded by
    /// `replay_wait`).
    #[cfg(unix)]
    pub fn adopt_kessel(
        info: &k2_ptyd::proto::SessionInfo,
        owner: Arc<crate::terminal::ptyd::client::Owner>,
        replay_wait: std::time::Duration,
    ) -> Result<Arc<Self>, io::Error> {
        let m = &info.meta;
        let session_id = SessionId::parse(&info.sid)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("adopt: sid {} is not a session id", info.sid)))?;
        let id = kessel_term::SessionId::new(info.sid.clone()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        let str_of = |k: &str| m.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let args: Vec<String> = m
            .get("durable_args")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        // Fenced until the caller says the session is ready; nothing below
        // the host's end at the listing is live.
        let osc = OscStatus::new(false);
        let taps: Vec<Arc<dyn kessel_term::ByteTap>> =
            vec![Arc::new(super::kessel::OscByteTap(Mutex::new(crate::terminal::osc_status::OscTap::new(Arc::clone(&osc), info.ring_end))))];
        let opts = kessel_term::SessionOptions {
            kill_grace: Duration::from_millis(100),
            pane_id: Some(format!("kessel-{session_id}")),
            taps,
            snapshots: kessel_screen_store(true),
            checkpoint_every: crate::terminal::ptyd::io::checkpoint_every(),
            replay_wait,
            ..kessel_term::SessionOptions::default()
        };
        let backend: Arc<dyn kessel_term::PtyBackend> = Arc::new(crate::terminal::ptyd::kessel_host::K5HostBackend::new(owner));
        let kessel = kessel_term::Session::adopt(id, backend, opts).map_err(|e| io::Error::other(format!("kessel-term: {e}")))?;
        let screen = kessel.adopted_screen();
        let events = kessel.subscribe_events();
        let (label, source) = kessel.label();
        let label_source = match source {
            kessel_term::LabelSource::Locked => LabelSource::Locked,
            kessel_term::LabelSource::Seed => LabelSource::Seed,
            _ => LabelSource::Pty,
        };
        let session = Self::from_kessel(
            kessel,
            KesselParts {
                session_id,
                cwd: str_of("cwd").map(PathBuf::from),
                program: str_of("program"),
                sandbox: SandboxSpec::Passthrough,
                args,
                label,
                label_source,
            },
            osc,
        );
        if let Err(e) = Self::bridge_kessel_events(&session, events) {
            // Nothing else can end it from here: hand it back to the host
            // untouched (the classic path may still take it).
            if let Some(k) = session.kessel_session() {
                let _ = k.detach();
            }
            return Err(e);
        }
        log_debug!(
            "[ptyd] adopted session={} pid={} ring={}..{} screen={:?} engine=kessel-term",
            info.sid,
            info.pid,
            info.ring_start,
            info.ring_end,
            screen
        );
        Ok(session)
    }

    /// Whether k2-ptyd hosts this session (it outlives this daemon): a
    /// classic k2-ptyd session, or a kessel-term one on K5's terminal host.
    pub fn is_ptyd_hosted(&self) -> bool {
        match &self.pty_io {
            #[cfg(unix)]
            PtyIo::Ptyd(_) => true,
            PtyIo::Kessel(k) => is_host_backend(k.backend_name()),
            _ => false,
        }
    }

    /// The kessel-term session on K5's terminal host, if this is one.
    pub(super) fn hosted_kessel(&self) -> Option<&kessel_term::Session> {
        self.kessel_session().filter(|k| is_host_backend(k.backend_name()))
    }

    /// [`Self::ptyd_meta`] of a kessel-term session on K5's terminal host:
    /// the meta it keeps there, with the label and pin also where the
    /// classic path reads them (as the host has it).
    pub(super) fn hosted_kessel_meta(&self) -> Option<serde_json::Value> {
        #[cfg(unix)]
        {
            self.hosted_kessel().map(|k| crate::terminal::ptyd::kessel_host::with_classic_keys(&k.metadata()))
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    /// [`Self::detach`] of a kessel-term session on K5's terminal host: its
    /// screen saved at the safe offset and the stream let go; the program
    /// keeps running for the next daemon. False for any other session.
    pub(super) fn detach_hosted_kessel(&self) -> bool {
        let Some(k) = self.hosted_kessel() else { return false };
        match k.detach() {
            Ok(r) => log_debug!("[ptyd] detach session={}: kessel-term let go at offset {} (screen saved: {})", self.session_id, r.safe_offset, r.saved),
            Err(e) => log_debug!("[ptyd] detach session={}: kessel-term: {e}", self.session_id),
        }
        k.is_detached()
    }

    /// The meta a k2-ptyd session records (both terminal engines): identity
    /// only, never env values, tokens or keys (P28/P72), and the daemon's
    /// identity fields so a restarted daemon can adopt it (S3; the fields
    /// here win), and a held terminal's scope.
    #[cfg(unix)]
    pub(super) fn ptyd_spawn_meta(cfg: &DaemonPtyConfig, store_args: &[String], pty_hold: Option<&crate::agent_pty_hold::HoldKey>) -> serde_json::Value {
        let mut meta = serde_json::json!({
            "session_id": cfg.session_id.to_string(),
            "cwd": cfg.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            "program": cfg.program,
            "durable_args": store_args,
            "label": cfg.label,
            "label_source": format!("{:?}", cfg.label_source),
            "sandbox": "passthrough",
            "spawned_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        });
        if let (Some(extra), Some(obj)) = (cfg.ptyd_meta.as_ref(), meta.as_object_mut()) {
            for (k, v) in extra {
                obj.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if let (Some(k), Some(obj)) = (pty_hold, meta.as_object_mut()) {
            obj.insert(crate::agent_pty_hold::META_KEY.into(), crate::agent_pty_hold::to_meta(k));
        }
        meta
    }
}
