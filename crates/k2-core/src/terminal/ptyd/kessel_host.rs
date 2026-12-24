//! K5's terminal host (k2-ptyd) as a kessel-term [`PtyBackend`], so a
//! session on the new engine outlives the daemon as one on the old path
//! does.
//!
//! [`K5HostBackend`] drives k2-ptyd through K5's own owner connection
//! ([`client::Owner`]): one connection per daemon, never a second one that
//! would take k2-ptyd away from it. Every session it starts is a k2-ptyd
//! session like any other: the same spawn request the old path sends
//! ([`spawn_request`], [`host_child`]), the same cell listener, conversation
//! and exit bookkeeping, and the same identity meta, so a daemon with the
//! new engine off still adopts it on the old path.
//!
//! The output half reads the session's data stream ([`DataStream`]) with
//! its stream offsets: the backlog the attach found (capped so the one
//! `Live` falls exactly at the attach's end), then live output. When the
//! stream ends it asks what happened, in the old path's order: k2-ptyd
//! replacing its own binary (the owner reconnects; attach again at the next
//! unread byte), an overrun (attach again, saying what was lost), the
//! program's exit (from the owner's event, or from k2-ptyd's list when the
//! program exited before anyone watched), or the host gone.
//!
//! Letting go ([`PtyControl::release`]) ends this daemon's stream and
//! nothing else: the program keeps running for the next daemon.

use std::collections::HashMap;
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use k2_ptyd::client::DataStream;
use k2_ptyd::proto::{Reply, Request, SessionInfo, SessionState};
use kessel_term::backend::{OutputEvent, PtyControl, PtyOutput, SpawnedPty};
use kessel_term::{Error, ExitStatus, HostedSession, PtyBackend, SessionId, SpawnSpec};
use serde_json::Value;

use super::client::{self, Owner, Reconnect, SessionEvent};
use super::env::{self as penv, ShellUser};
use super::io::{attach_retrying, AttachGaveUp};
use crate::agent_cgroup::SessionIsolation;

/// [`K5HostBackend`]'s name ([`PtyBackend::name`], and
/// `kessel_term::Session::backend_name` for its sessions).
pub const BACKEND_NAME: &str = "k2-ptyd";

/// How long a reader waits for the owner to reconnect after k2-ptyd
/// replaced its binary (as the old path's IO loop).
const UPGRADE_WAIT: Duration = Duration::from_secs(25);
/// How long a reader waits for the owner's word on a stream that ended.
const EVENT_WAIT: Duration = Duration::from_secs(2);
const READ_CHUNK: usize = 64 * 1024;

/// What k2-ptyd starts for a session: the program, its complete
/// environment (k2-ptyd passes nothing of its own) and its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostChild {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<String>,
}

/// The child k2-ptyd starts, as the in-process path would start it: no
/// program is the user's login shell; the environment is the daemon's own
/// with `env` over it, as alacritty builds it (or exactly `env` when
/// `env_is_whole`: an isolated start's helper); a folder that isn't one
/// is ignored, as alacritty ignores it.
pub fn host_child(user: &ShellUser, argv: Vec<String>, env: &HashMap<String, String>, env_is_whole: bool, cwd: Option<&Path>) -> HostChild {
    let argv = if argv.is_empty() { penv::default_shell_argv(user) } else { argv };
    HostChild {
        argv,
        env: penv::start_env(std::env::vars_os(), user, env, env_is_whole),
        cwd: cwd.filter(|p| p.is_dir()).map(|p| p.to_string_lossy().into_owned()),
    }
}

/// The spawn request for session `sid` (both engines send this one).
pub fn spawn_request(sid: &str, child: HostChild, cols: u16, rows: u16, meta: Value, hold_pty: bool) -> Request {
    Request::Spawn {
        sid: sid.to_string(),
        argv: child.argv,
        env: child.env,
        cwd: child.cwd,
        cols,
        rows,
        // Debug builds only (tests): a small ring makes overruns certain.
        ring_bytes: if cfg!(debug_assertions) {
            std::env::var("K2_PTYD_TEST_RING_BYTES").ok().and_then(|v| v.parse().ok())
        } else {
            None
        },
        meta,
        hold_pty,
    }
}

/// Whether the daemon puts a started child into the agents' shared leaf: any
/// but one with the agent's own identity, which is in its own cgroup (moving
/// it to the shared leaf would undo that).
fn joins_shared_leaf(iso: Option<&SessionIsolation>) -> bool {
    !iso.is_some_and(|i| i.identity)
}

/// Right after k2-ptyd started `pid` (both engines), before anything else
/// knows the session: it joins the agents' memory budget (a no-op unless the
/// daemon's unit is delegated; what it forked before this move, and the
/// sessions an older ptyd kept across a restart, follow on agents_leaf's
/// sweep), or, with its agent's own identity, the root helper moves the
/// waiting exec helper into the agent's cgroup (M1b; ptyd is its parent; the
/// helper checks the process, never the parent). `Err`: it wasn't placed and
/// its waiting helper was killed, so the program never ran.
pub(crate) fn place_started(iso: Option<&SessionIsolation>, pid: i32, ptyd_start: Option<u64>) -> io::Result<()> {
    if let (true, Ok(p)) = (joins_shared_leaf(iso), u32::try_from(pid)) {
        crate::agents_leaf::join(p);
    }
    let Some(iso) = iso.filter(|i| i.root_placed) else { return Ok(()) };
    let p = u32::try_from(pid).map_err(|_| io::Error::other("agent isolation: no pid to place"))?;
    // ptyd is the parent: the start time it read at spawn, so a pid
    // reused after the helper died isn't placed (review B5). An
    // older ptyd sends none; the daemon reads it now, and says so
    // (that read can be late: the B5 window stays open until that
    // ptyd restarts).
    if ptyd_start.is_none() && iso.identity {
        crate::log_debug!(
            "[agents] pid {p}: k2-ptyd sent no start time (it started before this daemon version), \
             so the daemon reads it now; restart k2-ptyd to close that gap"
        );
    }
    crate::agent_cgroup::place_spawned(iso, p, ptyd_start)
}

/// The old path's word for a kessel-term label source.
fn classic_label_source(word: &str) -> &'static str {
    match word {
        "locked" => "Locked",
        "seed" => "Seed",
        _ => "Pty",
    }
}

/// `meta` with kessel-term's label, label source and pin copied to the top
/// level, where the old path keeps them (`label`, `label_source` as
/// `Pty`/`Seed`/`Locked`, `pin`): a daemon with the new engine off adopts
/// the session on the old path with the label and pin it has now. Every
/// other key is left as it is.
pub fn with_classic_keys(meta: &Value) -> Value {
    let mut out = meta.clone();
    let Some(state) = meta.get(kessel_term::session::META_KEY).and_then(Value::as_object) else { return out };
    let Some(obj) = out.as_object_mut() else { return out };
    if let Some(label) = state.get("label").and_then(Value::as_str) {
        obj.insert("label".into(), Value::String(label.to_string()));
    }
    if let Some(src) = state.get("label_source").and_then(Value::as_str) {
        obj.insert("label_source".into(), Value::String(classic_label_source(src).to_string()));
    }
    if let Some(pin) = state.get("pin") {
        obj.insert("pin".into(), pin.clone());
    }
    out
}

fn backend_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Backend(format!("{what}: {e}"))
}

/// K5's terminal host behind kessel-term's [`PtyBackend`]. Clones share
/// the owner connection.
#[derive(Clone)]
pub struct K5HostBackend {
    owner: Arc<Owner>,
    /// The session it starts runs through the exec helper with its agent's
    /// own identity ([`K5HostBackend::isolated`]).
    isolation: Option<Arc<SessionIsolation>>,
}

impl std::fmt::Debug for K5HostBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("K5HostBackend").field("boot_id", &self.owner.boot_id).finish_non_exhaustive()
    }
}

impl K5HostBackend {
    /// Over `owner` (the daemon's own connection: [`client::global`]).
    pub fn new(owner: Arc<Owner>) -> K5HostBackend {
        K5HostBackend { owner, isolation: None }
    }

    /// The backend for one session with isolation `iso`: its spec is the
    /// exec helper's start (`agent_cgroup::wrap`: that environment is passed
    /// whole), and the child is placed before anything else sees it, or the
    /// start fails.
    pub fn isolated(self, iso: SessionIsolation) -> K5HostBackend {
        K5HostBackend { isolation: Some(Arc::new(iso)), ..self }
    }

    /// Over the daemon's owner connection, connecting (and starting
    /// k2-ptyd) if needed.
    pub fn global() -> Result<K5HostBackend, String> {
        client::global().owner().map(K5HostBackend::new)
    }

    /// The owner connection it uses.
    pub fn owner(&self) -> &Arc<Owner> {
        &self.owner
    }

    fn sessions(&self) -> Result<Vec<SessionInfo>, Error> {
        match self.owner.request(Request::List) {
            Ok(Reply::Sessions { sessions }) => Ok(sessions),
            Ok(other) => Err(Error::Backend(format!("list: unexpected {other:?}"))),
            Err(e) => Err(Error::Io(e)),
        }
    }

    /// The reading and controlling halves over an attached stream.
    #[allow(clippy::too_many_arguments)]
    fn open(&self, sid: String, pid: i32, events: mpsc::Receiver<SessionEvent>, stream: DataStream, wanted: u64, gen: u64, cols: u16, rows: u16, meta: Value) -> Result<SpawnedPty, Error> {
        let (start, end) = (stream.start, stream.end);
        let (pending, sock) = stream.into_parts();
        let input = InputSlot::default();
        input.install(&sock).map_err(Error::Io)?;
        let shared = Arc::new(Shared { owner: Arc::clone(&self.owner), sid, pid, input, finished: AtomicBool::new(false) });
        let output = HostOutput { shared: Arc::clone(&shared), events, sock, pending, cursor: Cursor::new(wanted, start, end), gen, done: false };
        Ok(SpawnedPty { output: Box::new(output), control: Arc::new(HostControl { shared }), cols, rows, meta })
    }
}

impl PtyBackend for K5HostBackend {
    fn name(&self) -> &'static str {
        BACKEND_NAME
    }

    fn spawn(&self, id: &SessionId, spec: &SpawnSpec) -> Result<SpawnedPty, Error> {
        let sid = id.as_str().to_string();
        let user = ShellUser::from_env().map_err(Error::Io)?;
        let env: HashMap<String, String> = spec.env.iter().cloned().collect();
        let child = host_child(&user, spec.argv.clone(), &env, self.isolation.is_some(), spec.cwd.as_deref());
        let (cols, rows) = (spec.cols.max(1), spec.rows.max(1));
        let meta = with_classic_keys(&spec.meta);
        // Before the spawn: k2-ptyd says a session exited once, at its reap.
        let events = self.owner.watch(&sid);
        let (pid, ptyd_start) = match self.owner.request(spawn_request(&sid, child, cols, rows, meta.clone(), false)) {
            Ok(Reply::Spawned { pid, start, .. }) => (pid, start),
            Ok(Reply::Error { code, detail }) => {
                self.owner.unwatch(&sid);
                crate::log_debug!("[kessel-host] spawn failed session={sid} code={code}");
                return Err(if code == "enoent" {
                    Error::Io(io::Error::new(io::ErrorKind::NotFound, format!("ptyd spawn: {code}: {detail}")))
                } else {
                    Error::Backend(format!("ptyd spawn: {code}: {detail}"))
                });
            }
            Ok(other) => {
                self.owner.unwatch(&sid);
                return Err(Error::Backend(format!("ptyd spawn: unexpected {other:?}")));
            }
            Err(e) => {
                self.owner.unwatch(&sid);
                return Err(Error::Io(e));
            }
        };
        // As the old path: the shared leaf or the agent's own cgroup. Not
        // placed: nothing of it stays (its helper, k2-ptyd's record, the
        // watch), and the start fails; it is never tried another way.
        if let Err(e) = place_started(self.isolation.as_deref(), pid, ptyd_start) {
            let _ = self.owner.request(Request::Kill { sid: sid.clone(), grace_ms: Some(100) });
            super::finished(&self.owner, &sid, None);
            self.owner.unwatch(&sid);
            crate::log_debug!("[kessel-host] session={sid} not started: {e}");
            return Err(Error::Io(e));
        }
        // Then the vault binds this session's agent socket record to this
        // k2-ptyd instance and process.
        super::note_spawned(&sid, pid, &self.owner.boot_id);
        let gen = self.owner.generation();
        // A program that writes faster than an attach completes: retried as
        // the old path's first attach is.
        let stream = match attach_retrying(&self.owner, &sid, &events, 0) {
            Ok(s) => s,
            Err(gave_up) => {
                let why = gave_up.describe();
                // Only a live owner can stop the program: one that exited
                // needs no kill, and a lost owner can't send one.
                if matches!(gave_up, AttachGaveUp::Failed(_) | AttachGaveUp::Exhausted { .. }) {
                    let _ = self.owner.request(Request::Kill { sid: sid.clone(), grace_ms: Some(100) });
                }
                super::finished(&self.owner, &sid, None);
                self.owner.unwatch(&sid);
                crate::log_debug!("[kessel-host] session={sid}: the first attach didn't hold: {why}");
                return Err(Error::Backend(format!("ptyd: session {sid}'s first attach didn't hold: {why}")));
            }
        };
        match self.open(sid.clone(), pid, events, stream, 0, gen, cols, rows, meta) {
            Ok(p) => Ok(p),
            Err(e) => {
                // Nothing can drive it: end it, as a spawn whose first
                // attach didn't hold.
                let _ = self.owner.request(Request::Kill { sid: sid.clone(), grace_ms: Some(100) });
                super::finished(&self.owner, &sid, None);
                self.owner.unwatch(&sid);
                Err(e)
            }
        }
    }

    fn list(&self) -> Result<Vec<HostedSession>, Error> {
        Ok(self
            .sessions()?
            .into_iter()
            .filter_map(|s| {
                Some(HostedSession {
                    id: SessionId::new(s.sid.clone()).ok()?,
                    running: matches!(s.state, SessionState::Running),
                    start: s.ring_start,
                    end: s.ring_end,
                    cols: s.cols,
                    rows: s.rows,
                    meta: s.meta,
                    pid: Some(s.pid),
                })
            })
            .collect())
    }

    fn attach(&self, id: &SessionId, from: u64) -> Result<SpawnedPty, Error> {
        let sid = id.as_str().to_string();
        let info = self.sessions()?.into_iter().find(|s| s.sid == sid).ok_or_else(|| Error::Backend(format!("the host has no session {sid}")))?;
        let events = self.owner.watch(&sid);
        let gen = self.owner.generation();
        let stream = match attach_retrying(&self.owner, &sid, &events, from) {
            Ok(s) => s,
            Err(gave_up) => {
                self.owner.unwatch(&sid);
                return Err(Error::Backend(format!("ptyd: session {sid} couldn't be attached: {}", gave_up.describe())));
            }
        };
        // The program is the next daemon's still: only this watch goes.
        self.open(sid.clone(), info.pid, events, stream, from, gen, info.cols, info.rows, info.meta).inspect_err(|_| self.owner.unwatch(&sid))
    }
}

/// What both halves of one session share.
struct Shared {
    owner: Arc<Owner>,
    sid: String,
    pid: i32,
    /// The current stream's write side, and whether this daemon let go.
    input: InputSlot,
    /// The session's end was recorded (once).
    finished: AtomicBool,
}

impl Shared {
    fn released(&self) -> bool {
        self.input.is_released()
    }

    /// The session is over for this daemon (its exit, or the host gone):
    /// k2-ptyd's record, the cell listener it held, the event watch and the
    /// conversation it ran, as the old path's end. Never after a release.
    fn finish(&self) {
        if self.released() || self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        super::finished(&self.owner, &self.sid, None);
        self.owner.release_fd(&super::cell_listener_name(&self.sid));
        self.owner.unwatch(&self.sid);
        super::adopt::release_conversations_of(&self.sid);
    }
}

/// A session's input: the current stream's write side, and whether this
/// daemon let go. Its lock is only held to swap or clone the handle, never
/// across a write. A let-go is final: a stream attached after it is shut
/// down at once, never kept for input.
#[derive(Default)]
struct InputSlot {
    writer: Mutex<Option<Arc<UnixStream>>>,
    released: AtomicBool,
}

impl InputSlot {
    fn is_released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }

    /// Input goes to `sock` from now on. `Ok(false)`: this daemon let go
    /// meanwhile, and `sock` is shut down instead.
    fn install(&self, sock: &UnixStream) -> io::Result<bool> {
        let mut g = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        if self.is_released() {
            *g = None;
            let _ = sock.shutdown(std::net::Shutdown::Both);
            return Ok(false);
        }
        *g = writer_of(sock)?;
        Ok(true)
    }

    /// Let go: no more input, and the current stream is shut down. True the
    /// first time.
    fn release(&self) -> bool {
        if self.released.swap(true, Ordering::AcqRel) {
            return false;
        }
        if let Some(s) = self.writer.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        true
    }

    fn current(&self) -> Option<Arc<UnixStream>> {
        self.writer.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Where a session's output stands: the next offset, a gap to say, and the
/// one `Live`, which comes once every byte written before the attach (or
/// before an attach again that came first) was delivered.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cursor {
    /// The offset of the next byte delivered.
    pos: u64,
    /// Bytes from `.0` to `.1` are gone: said before the next byte.
    gap: Option<(u64, u64)>,
    /// Where the backlog ends: `Live` comes there.
    live_end: u64,
    live_told: bool,
}

impl Cursor {
    /// A first stream from `start` to `end`, asked for from `wanted`.
    fn new(wanted: u64, start: u64, end: u64) -> Cursor {
        Cursor { pos: start, gap: (start > wanted).then_some((wanted, start)), live_end: end, live_told: false }
    }

    /// A stream attached again, from `start` to `end`: bytes up to `start`
    /// are gone if it starts past the next one, and before `Live` its
    /// backlog is backlog too.
    fn reattached(&mut self, start: u64, end: u64) {
        if start > self.pos {
            self.gap = Some((self.pos, start));
            self.pos = start;
        }
        if !self.live_told {
            self.live_end = self.live_end.max(end);
        }
    }

    /// A `Gap` or the `Live` due before the next byte.
    fn marker(&mut self) -> Option<OutputEvent> {
        if let Some((wanted, first)) = self.gap.take() {
            return Some(OutputEvent::Gap { wanted, first });
        }
        if !self.live_told && self.pos >= self.live_end {
            self.live_told = true;
            return Some(OutputEvent::Live { next: self.pos });
        }
        None
    }

    /// The most bytes the next read may deliver: the backlog stops at its end.
    fn cap(&self) -> usize {
        if self.live_told {
            READ_CHUNK
        } else {
            READ_CHUNK.min((self.live_end - self.pos) as usize)
        }
    }

    /// `n` bytes delivered; their offset.
    fn advance(&mut self, n: usize) -> u64 {
        let at = self.pos;
        self.pos += n as u64;
        at
    }
}

/// The write side of a data stream: no SIGPIPE when its peer is gone (the
/// write fails instead). `None` when there is nothing to write to: macOS
/// refuses the option (EINVAL) on a socket whose peer already closed it,
/// as k2-ptyd does right after an exited session's backlog; its bytes are
/// still there to read.
fn writer_of(sock: &UnixStream) -> io::Result<Option<Arc<UnixStream>>> {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    {
        let one: libc::c_int = 1;
        // SAFETY: setsockopt on an open socket with a c_int option value.
        let rc = unsafe {
            libc::setsockopt(sock.as_raw_fd(), libc::SOL_SOCKET, libc::SO_NOSIGPIPE, (&one as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t)
        };
        if rc != 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EINVAL) {
                return Ok(None);
            }
            return Err(e);
        }
    }
    Ok(Some(Arc::new(sock.try_clone()?)))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
const SEND_FLAGS: libc::c_int = 0;

fn send_all(sock: &UnixStream, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        // SAFETY: `bytes` is a live slice; the fd is open for `sock`'s life.
        let n = unsafe { libc::send(sock.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(), SEND_FLAGS) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::WriteZero));
        }
        bytes = &bytes[n as usize..];
    }
    Ok(())
}

struct HostOutput {
    shared: Arc<Shared>,
    events: mpsc::Receiver<SessionEvent>,
    sock: UnixStream,
    /// Stream bytes read with the `attached` reply.
    pending: Vec<u8>,
    cursor: Cursor,
    /// The owner's connection generation the stream was attached under.
    gen: u64,
    done: bool,
}

/// What a stream's end turned out to be.
enum AtEnd {
    Reattached,
    Last(OutputEvent),
}

/// What k2-ptyd's list says about one session.
enum Listed {
    Running,
    Exited(ExitStatus),
    Missing,
    Unknown,
}

impl HostOutput {
    fn listed(&self) -> Listed {
        match self.shared.owner.request(Request::List) {
            Ok(Reply::Sessions { sessions }) => match sessions.into_iter().find(|s| s.sid == self.shared.sid) {
                Some(s) => match s.state {
                    SessionState::Running => Listed::Running,
                    SessionState::Exited { code, signal, .. } => Listed::Exited(ExitStatus { code, signal }),
                },
                None => Listed::Missing,
            },
            _ => Listed::Unknown,
        }
    }

    /// Swap in a stream attached again (its start past `pos`: bytes lost).
    fn take_stream(&mut self, stream: DataStream) -> AtEnd {
        let (start, end) = (stream.start, stream.end);
        let (pending, sock) = stream.into_parts();
        // A release while this attach ran wins: the new stream goes too.
        match self.shared.input.install(&sock) {
            Ok(true) => {}
            Ok(false) => return AtEnd::Last(OutputEvent::HostLost("released".into())),
            Err(e) => crate::log_debug!("[kessel-host] session={}: no input on the new stream: {e}", self.shared.sid),
        }
        self.cursor.reattached(start, end);
        self.sock = sock;
        self.pending = pending;
        AtEnd::Reattached
    }

    fn exited(&mut self, st: ExitStatus) -> AtEnd {
        if self.shared.released() {
            return AtEnd::Last(OutputEvent::HostLost("released".into()));
        }
        self.shared.finish();
        AtEnd::Last(OutputEvent::Exited(st))
    }

    fn lost(&mut self, why: impl Into<String>) -> AtEnd {
        if self.shared.released() {
            return AtEnd::Last(OutputEvent::HostLost("released".into()));
        }
        self.shared.finish();
        AtEnd::Last(OutputEvent::HostLost(why.into()))
    }

    /// The stream ended: what happened, in the old path's order.
    fn at_end(&mut self) -> AtEnd {
        if self.shared.released() {
            return AtEnd::Last(OutputEvent::HostLost("released".into()));
        }
        let owner = Arc::clone(&self.shared.owner);
        let sid = self.shared.sid.clone();
        // k2-ptyd is replacing its own binary: the program keeps running;
        // once the owner is back (same instance), attach again at the next
        // unread byte, losing nothing.
        if owner.upgrade_in_flight(self.gen) {
            match owner.wait_reconnected(self.gen, UPGRADE_WAIT) {
                Reconnect::Changed(g) => {
                    self.gen = g;
                    if self.shared.released() {
                        return AtEnd::Last(OutputEvent::HostLost("released".into()));
                    }
                    match owner.attach(&sid, self.cursor.pos) {
                        Ok(s) => return self.take_stream(s),
                        Err(e) => crate::log_debug!("[kessel-host] session={sid} reattach at {} after the upgrade failed: {e}", self.cursor.pos),
                    }
                }
                Reconnect::Unchanged => {}
                Reconnect::Dead => return self.lost("k2-ptyd did not come back from its upgrade"),
            }
        }
        // The owner's word on it. None yet: the list (a program that exited
        // before this daemon watched it is only there), then a short wait.
        let ev = match self.events.try_recv() {
            Ok(ev) => ev,
            Err(_) => match self.listed() {
                Listed::Exited(st) => return self.exited(st),
                Listed::Missing => return self.lost("the host no longer has the session"),
                Listed::Running | Listed::Unknown => match self.events.recv_timeout(EVENT_WAIT) {
                    Ok(ev) => ev,
                    Err(_) => match self.listed() {
                        Listed::Exited(st) => return self.exited(st),
                        _ => return self.lost("the stream ended"),
                    },
                },
            },
        };
        match ev {
            SessionEvent::Exited { code, signal } => self.exited(ExitStatus { code, signal }),
            SessionEvent::Overrun { lost_bytes } => {
                crate::log_debug!("[kessel-host] session={sid} overrun lost={lost_bytes}: attaching again");
                if self.shared.released() {
                    return AtEnd::Last(OutputEvent::HostLost("released".into()));
                }
                match attach_retrying(&owner, &sid, &self.events, self.cursor.pos) {
                    Ok(s) => self.take_stream(s),
                    Err(AttachGaveUp::Ended(SessionEvent::Exited { code, signal })) => self.exited(ExitStatus { code, signal }),
                    Err(AttachGaveUp::Ended(_)) => self.lost("k2-ptyd is gone"),
                    Err(gave_up) => self.lost(format!("no attach held: {}", gave_up.describe())),
                }
            }
            SessionEvent::OwnerLost => self.lost("k2-ptyd is gone, or replaced this daemon's connection"),
        }
    }
}

impl PtyOutput for HostOutput {
    fn next(&mut self) -> Result<OutputEvent, Error> {
        if self.done {
            return Err(Error::Closed);
        }
        loop {
            if let Some(ev) = self.cursor.marker() {
                return Ok(ev);
            }
            // The backlog ends exactly at its end: `Live` there.
            let cap = self.cursor.cap();
            if !self.pending.is_empty() {
                let n = cap.min(self.pending.len());
                let bytes: Vec<u8> = self.pending.drain(..n).collect();
                let offset = self.cursor.advance(n);
                return Ok(OutputEvent::Data { offset, bytes });
            }
            let mut buf = vec![0u8; cap];
            match (&self.sock).read(&mut buf) {
                Ok(0) => {}
                Ok(n) => {
                    buf.truncate(n);
                    let offset = self.cursor.advance(n);
                    return Ok(OutputEvent::Data { offset, bytes: buf });
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => crate::log_debug!("[kessel-host] session={} stream read: {e}", self.shared.sid),
            }
            match self.at_end() {
                AtEnd::Reattached => continue,
                AtEnd::Last(ev) => {
                    self.done = true;
                    return Ok(ev);
                }
            }
        }
    }
}

struct HostControl {
    shared: Arc<Shared>,
}

impl PtyControl for HostControl {
    fn write(&self, bytes: &[u8]) -> Result<(), Error> {
        match self.shared.input.current() {
            Some(s) => send_all(&s, bytes).map_err(Error::Io),
            None => Err(Error::Closed),
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), Error> {
        match self.shared.owner.request(Request::Resize { sid: self.shared.sid.clone(), cols, rows }) {
            Ok(Reply::Ok) => Ok(()),
            Ok(other) => Err(backend_err("ptyd resize", format!("{other:?}"))),
            Err(e) => Err(Error::Io(e)),
        }
    }

    /// A hangup to the program's group, a kill after `grace`; k2-ptyd
    /// answers once it reaped it. The end is recorded by the output half,
    /// once the program's last bytes are read.
    fn kill(&self, grace: Duration) -> Result<(), Error> {
        if self.shared.released() {
            return Ok(());
        }
        let grace_ms = u64::try_from(grace.as_millis()).unwrap_or(u64::MAX);
        match self.shared.owner.request(Request::Kill { sid: self.shared.sid.clone(), grace_ms: Some(grace_ms) }) {
            Ok(Reply::Ok) => Ok(()),
            Ok(other) => Err(backend_err("ptyd kill", format!("{other:?}"))),
            Err(e) => Err(Error::Io(e)),
        }
    }

    /// Let go without ending the program: stop hearing its events and end
    /// this daemon's stream (k2-ptyd keeps the program and its output for
    /// the next daemon). Not `release_pty`, which only closes a held
    /// terminal.
    fn release(&self) {
        if self.shared.input.release() {
            self.shared.owner.unwatch(&self.shared.sid);
        }
    }

    /// The whole meta (k2-ptyd replaces it), with the label and pin also
    /// where the old path reads them. Never waits for k2-ptyd's answer:
    /// kessel-term holds its meta lock across this call.
    fn update_meta(&self, meta: &Value) {
        if self.shared.released() {
            return;
        }
        self.shared.owner.send_nowait(Request::UpdateMeta { sid: self.shared.sid.clone(), meta: with_classic_keys(meta) });
    }

    fn pid(&self) -> Option<i32> {
        Some(self.shared.pid)
    }
}

#[cfg(test)]
#[path = "kessel_host_tests.rs"]
mod tests;
