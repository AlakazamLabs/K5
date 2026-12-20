//! A reference live host (client/WIRE.md) over the real session of the kit it is built on
//! (`../kit`: an older tag's `git archive`, laid out by tools/xver/xver.sh), for the client's
//! cross-version rows (client/test/xver.test.ts).
//!
//! It plays the host's part for one Markdown doc and the connections a test asks for, over
//! stdin and stdout, one JSON object per line:
//!
//! - in: `{"conn": N, "frame": {...}}` (a client frame on connection N), or a control line
//!   `{"ctl": ...}`: `connect {conn, pid, name, resume?, prev?}` (join, subscribe, read, then
//!   `welcome`), `close {conn}` (the socket drops: the connection leaves, no frame), `agent_write
//!   {insert}` (an agent appends to the doc through the session), `read` (the doc's text and
//!   version), `stats` (the client frames each connection sent, by type), `quit`;
//! - out: `{"conn": N, "frame": {...}}` (a host frame), `{"conn": N, "dropped": true}` (after
//!   `close`), or a control reply `{"ctl": ...}`. The first line is `{"ctl": "ready", "kit":
//!   <the kit's version>, "wire": <its wire, or null before wire 3>}`.
//!
//! What a client sees follows the kit's spec at that tag and what K2's live host does, where a
//! client can tell: `welcome {root, version, text?, client, self, rights, wire?, features?}`
//! (`wire` from the kit's `session::WIRE_VERSION`, absent before wire 3; `features`
//! `["view_address"]` for a text doc on wire 3, none before); changes and roster events in the
//! kit's JSON encodings (client/WIRE.md, JSON encodings), roster kinds it doesn't serve left out;
//! a frame of a type it doesn't take answered `refused {op, error}` (with an op) or `error
//! {error}` with `MPC-E113`, the connection kept; the keyed watch's `watch` / `report` on a text
//! doc answered `error` with `MPC-E113`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use k2_mpc_base::errors::ErrorReport;
use k2_mpc_base::session::{
    At, AuditEvent, ChangeEvent, Config, ConnId, CursorAt, EditOptions, Host, LeaveReason,
    Participant, ParticipantKind, Rights, Role, RosterEvent, RosterMember, Session, SessionManager,
    Stay, TextFilePack, Who,
};
use k2_mpc_base::store::{DocKey, DocStore, Seq};
use k2_mpc_base::text::diff::Hunk;
use serde_json::{json, Map, Value as J};

const KIT: &str = env!("XVER_KIT_VERSION");
const ROOT: &str = TextFilePack::ROOT;
const DOC: &str = "# Notes\n\none\ntwo\nthree\n";

/// The wire this host's kit speaks: its `session::WIRE_VERSION`; `None` before wire 3.
#[cfg(not(feature = "wire2"))]
fn wire() -> Option<u32> {
    Some(k2_mpc_base::session::WIRE_VERSION)
}
#[cfg(feature = "wire2")]
fn wire() -> Option<u32> {
    None
}

/// The part of a host that outlives its process (feature `stop`): the store in `XVER_DIR`, commits
/// grouped as a host groups them (32 changes, 100 ms), and the native engine with `XVER_NATIVE=1`.
#[cfg(feature = "stop")]
mod stop {
    use super::*;
    use k2_mpc_base::session::{DocEngine, JoinOptions, Joined, NativeKeysFor, OpenOptions};
    use k2_mpc_base::store::{CommitDurability, StoreSettings};
    use k2_mpc_base::{NativeDocId, NativeKeys};

    struct Keys;

    impl NativeKeysFor for Keys {
        fn keys(&self, _: &DocKey, _: &NativeDocId) -> Option<NativeKeys> {
            Some(NativeKeys::new([7; 32], [9; 32]))
        }
    }

    pub fn dir() -> std::path::PathBuf {
        let d = std::env::var("XVER_DIR").expect("XVER_DIR: the store's folder");
        std::fs::create_dir_all(&d).expect("the store's folder");
        d.into()
    }

    fn native() -> bool {
        std::env::var("XVER_NATIVE").is_ok_and(|v| v == "1")
    }

    pub fn open(
        dir: &std::path::Path,
        mut config: Config,
        key: &DocKey,
    ) -> (SessionManager, Arc<Session>) {
        let file = dir.join("docs.redb");
        let there = file.exists();
        config.native_beta = native();
        let group = CommitDurability::grouped(32, 100).expect("in range");
        let settings = StoreSettings::DEFAULT.with_commit_durability(group);
        let store = Arc::new(DocStore::open_with(file, settings).expect("the store"));
        let mgr = SessionManager::new(store, Arc::new(ClockHost), config)
            .with_native_keys(Arc::new(Keys));
        let opts = match native() && !there {
            true => OpenOptions::new().engine(DocEngine::Native),
            false => OpenOptions::new(),
        };
        let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
        let s = mgr
            .open_with(pack, key, (!there).then_some(DOC.as_bytes()), &opts)
            .expect("the doc");
        (mgr, s)
    }

    pub fn join(
        s: &Session,
        p: Participant,
    ) -> Result<Joined, k2_mpc_base::session::SessionError> {
        let device = JoinOptions::new().device(&p.pid);
        s.join_with(p, Stay::Held, &device)
    }
}

struct ClockHost;

impl Host for ClockHost {
    fn rights(&self, _who: &Participant, _key: &DocKey) -> Rights {
        Rights::editor()
    }
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
    fn on_event(&self, _ev: &AuditEvent) {}
}

/// A change as the kit sends it: shared (an `Arc`, the kits that send one event to every
/// subscriber) or owned (the older kits this host is also built on).
trait Sent {
    fn event(self) -> ChangeEvent;
}

impl Sent for ChangeEvent {
    fn event(self) -> ChangeEvent {
        self
    }
}

impl Sent for std::sync::Arc<ChangeEvent> {
    fn event(self) -> ChangeEvent {
        std::sync::Arc::unwrap_or_clone(self)
    }
}

/// One client connection: its kit connection, its streams, and the frames it sent.
struct Conn {
    conn: ConnId,
    client: u64,
    /// The next change queued for it, if any (owned: [`Sent`]).
    changes: Box<dyn Fn() -> Option<ChangeEvent> + Send>,
    roster: Receiver<RosterEvent>,
    /// Versions of this connection's own changes, already answered by an `ack`.
    own: HashSet<Seq>,
    /// The client frames it sent, by type (`stats`).
    received: BTreeMap<String, u64>,
}

struct HostState {
    mgr: SessionManager,
    s: Arc<Session>,
    conns: HashMap<u64, Conn>,
    agent: Option<ConnId>,
    /// The connections that joined under the doc's shared writer (`stats`; feature `shares`).
    shared: u64,
    out: std::io::Stdout,
}

fn main() {
    let mut config = Config::default();
    config.edit_rate_per_s = 1_000_000;
    config.edit_burst = 1_000_000;
    #[cfg(feature = "shares")]
    if let Ok(v) = std::env::var("XVER_WRITERS_MAX") {
        config.writers_max = v.parse().expect("XVER_WRITERS_MAX is a number");
    }
    let key = DocKey {
        space: "ws".into(),
        path: "notes.md".into(),
    };
    #[cfg(feature = "stop")]
    let (mgr, s) = stop::open(&stop::dir(), config, &key);
    #[cfg(not(feature = "stop"))]
    let dir = std::env::temp_dir().join(format!("xver-host-{}", std::process::id()));
    #[cfg(not(feature = "stop"))]
    let (mgr, s) = {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temp dir");
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).expect("the store"));
        let mgr = SessionManager::new(store, Arc::new(ClockHost), config);
        let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
        let s = mgr.open(pack, &key, Some(DOC.as_bytes())).expect("the doc");
        (mgr, s)
    };
    let mut h = HostState {
        mgr,
        s,
        conns: HashMap::new(),
        agent: None,
        shared: 0,
        out: std::io::stdout(),
    };
    h.line(json!({"ctl": "ready", "kit": KIT, "wire": wire()}));

    // stdin on its own thread: the loop below also pumps the session's streams
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines() {
            match l {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut flushed = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(5)) {
            Ok(l) => {
                if !h.input(&l) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if flushed.elapsed() >= Duration::from_millis(50) {
            h.mgr.flush_rosters();
            // a group that waited long enough goes to disk
            #[cfg(feature = "stop")]
            let _ = h.mgr.tick();
            flushed = Instant::now();
        }
        h.pump();
    }
    #[cfg(feature = "stop")]
    let _ = h.mgr.release();
    #[cfg(not(feature = "stop"))]
    let _ = std::fs::remove_dir_all(&dir);
}

impl HostState {
    fn line(&mut self, v: J) {
        let mut o = self.out.lock();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }

    fn frame(&mut self, conn: u64, f: J) {
        self.line(json!({"conn": conn, "frame": f}));
    }

    /// One input line; `false` ends the host.
    fn input(&mut self, l: &str) -> bool {
        let v: J = match serde_json::from_str(l) {
            Ok(v) => v,
            Err(e) => {
                self.line(json!({"ctl": "bad_line", "message": e.to_string()}));
                return true;
            }
        };
        if let Some(ctl) = v.get("ctl").and_then(J::as_str) {
            return self.control(ctl, &v);
        }
        let Some(conn) = v.get("conn").and_then(J::as_u64) else {
            self.line(json!({"ctl": "bad_line", "message": "no conn"}));
            return true;
        };
        let f = v.get("frame").cloned().unwrap_or(J::Null);
        self.client_frame(conn, &f);
        true
    }

    fn control(&mut self, ctl: &str, v: &J) -> bool {
        match ctl {
            "connect" => self.connect(v),
            "close" => {
                let conn = v.get("conn").and_then(J::as_u64).unwrap_or(0);
                if let Some(c) = self.conns.remove(&conn) {
                    let _ = self.s.leave(c.conn);
                }
                self.line(json!({"conn": conn, "dropped": true}));
            }
            "agent_write" => {
                let insert = v.get("insert").and_then(J::as_str).unwrap_or("").to_owned();
                let agent = self.agent();
                let (text, version) = self.text_of(agent);
                let hunks = vec![Hunk {
                    start: text.len(),
                    end: text.len(),
                    insert,
                }];
                match self
                    .s
                    .edit_at_base(agent, ROOT, version, hunks, &EditOptions::new())
                {
                    Ok(r) => self.line(json!({"ctl": "agent_wrote", "version": r.result.version})),
                    Err(e) => self.line(json!({"ctl": "agent_refused", "error": report(&e)})),
                }
            }
            "read" => {
                // through a connection already there (the lowest-numbered one), so a read joins
                // no one to the roster; the agent only when there is none
                let by = match self.conns.iter().min_by_key(|(n, _)| **n) {
                    Some((_, c)) => c.conn,
                    None => self.agent(),
                };
                let (text, version) = self.text_of(by);
                self.line(json!({"ctl": "text", "text": text, "version": version}));
            }
            "stats" => {
                let mut by = Map::new();
                for (n, c) in &self.conns {
                    by.insert(n.to_string(), json!(c.received));
                }
                self.line(json!({"ctl": "stats", "received": by, "shared": self.shared}));
            }
            "quit" => return false,
            other => {
                self.line(json!({"ctl": "bad_line", "message": format!("no control {other}")}))
            }
        }
        true
    }

    /// The agent the host writes as (`agent_write`, `read`): joined once.
    fn agent(&mut self) -> ConnId {
        if let Some(a) = self.agent {
            return a;
        }
        let j = self
            .s
            .join(
                Participant::new("agent-1", "Agent", "#0ea5e9", ParticipantKind::Agent, "cli"),
                Stay::Held,
            )
            .expect("the agent joins");
        self.agent = Some(j.conn);
        j.conn
    }

    fn text_of(&self, conn: ConnId) -> (String, Seq) {
        let r = self.s.read(conn).expect("read");
        let text = r
            .text_by_root
            .into_iter()
            .find(|(root, _)| root == ROOT)
            .map(|(_, t)| t)
            .unwrap_or_default();
        (text, r.version)
    }

    fn connect(&mut self, v: &J) {
        let n = v.get("conn").and_then(J::as_u64).unwrap_or(0);
        let pid = v.get("pid").and_then(J::as_str).unwrap_or("p").to_owned();
        let name = v.get("name").and_then(J::as_str).unwrap_or("P").to_owned();
        // the previous connection leaves first (WIRE.md, Reconnecting)
        if let Some(prev) = v.get("prev").and_then(J::as_u64) {
            let gone: Vec<u64> = self
                .conns
                .iter()
                .filter(|(_, c)| c.client == prev)
                .map(|(k, _)| *k)
                .collect();
            for k in gone {
                if let Some(c) = self.conns.remove(&k) {
                    let _ = self.s.leave(c.conn);
                }
            }
        }
        let who = Participant::new(&pid, &name, "#7c3aed", ParticipantKind::Person, "tab");
        #[cfg(feature = "stop")]
        let joined = stop::join(&self.s, who).map(|j| (j.conn, j.wire_id));
        #[cfg(not(feature = "stop"))]
        let joined = self.s.join(who, Stay::Held).map(|j| (j.conn, j.client));
        let (conn, client) = match joined {
            Ok(j) => j,
            Err(e) => {
                self.frame(
                    n,
                    json!({"type": "closed", "reason": "declined", "error": report(&e.report())}),
                );
                return;
            }
        };
        #[cfg(feature = "shares")]
        {
            self.shared += u64::from(j.shared_writer);
        }
        // subscribe first, then read (WIRE.md, Connecting)
        let changes = self.s.subscribe(conn).expect("subscribe");
        let changes: Box<dyn Fn() -> Option<ChangeEvent> + Send> =
            Box::new(move || changes.try_recv().ok().map(Sent::event));
        let roster = self.s.subscribe_roster(conn).expect("subscribe_roster");
        let (text, version) = self.text_of(conn);
        let resumed = v
            .get("resume")
            .and_then(J::as_u64)
            .map(|r| self.s.events_since(conn, r).is_ok())
            .unwrap_or(false);
        let mut w = Map::new();
        w.insert("type".into(), json!("welcome"));
        w.insert("root".into(), json!(ROOT));
        w.insert("version".into(), json!(version));
        if !resumed {
            w.insert("text".into(), json!(text));
        }
        w.insert("client".into(), json!(client));
        w.insert("self".into(), json!(pid));
        w.insert("rights".into(), json!("edit"));
        if let Some(wv) = wire() {
            w.insert("wire".into(), json!(wv));
            w.insert("features".into(), json!(["view_address"]));
        }
        self.conns.insert(
            n,
            Conn {
                conn,
                client,
                changes,
                roster,
                own: HashSet::new(),
                received: BTreeMap::new(),
            },
        );
        self.frame(n, J::Object(w));
    }

    fn client_frame(&mut self, n: u64, f: &J) {
        let ty = f.get("type").and_then(J::as_str).unwrap_or("").to_owned();
        let op = f.get("op").and_then(J::as_u64);
        let Some(c) = self.conns.get_mut(&n) else {
            return;
        };
        *c.received.entry(ty.clone()).or_insert(0) += 1;
        let conn = c.conn;
        match ty.as_str() {
            "edit" => self.edit(n, conn, f, op.unwrap_or(0)),
            "since" => {
                let version = f.get("version").and_then(J::as_u64).unwrap_or(0);
                match self.s.events_since(conn, version) {
                    Ok(evs) => {
                        // the plant: the numbers a stop lost left out, as a kit did that didn't
                        // fill them (the client asks again, without end)
                        #[cfg(feature = "stop")]
                        let keep = |e: &&ChangeEvent| {
                            !e.is_filler()
                                || std::env::var("XVER_PLANT").as_deref() != Ok("lost-not-filled")
                        };
                        #[cfg(not(feature = "stop"))]
                        let keep = |_: &&ChangeEvent| true;
                        let events: Vec<J> = evs.iter().filter(keep).map(change).collect();
                        self.frame(n, json!({"type": "events", "op": op, "events": events}));
                    }
                    Err(e) => {
                        self.frame(n, json!({"type": "refused", "op": op, "error": report(&e)}))
                    }
                }
            }
            "snapshot" => {
                let (text, version) = self.text_of(conn);
                self.frame(
                    n,
                    json!({"type": "snapshot", "op": op, "text": text, "version": version}),
                );
            }
            "cursor" => {
                // a caret at the doc's version goes in as it is; one at another version is
                // dropped (the client re-sends after its next change)
                let version = f.get("version").and_then(J::as_u64).unwrap_or(0);
                let (_, now) = self.text_of(conn);
                if version == now {
                    let a = f.get("anchor").and_then(J::as_u64).unwrap_or(0) as usize;
                    let hd = f.get("head").and_then(J::as_u64).unwrap_or(0) as usize;
                    let _ = self.s.set_cursor(conn, ROOT, At::Byte(a), At::Byte(hd));
                }
            }
            // taken, no reply
            "visible" | "view" | "hello" => {}
            // the keyed watch on a text doc: not listed in this socket's welcome
            "watch" | "report" => {
                self.frame(n, json!({"type": "error", "error": bad_frame(&format!("`{ty}`: this connection's welcome doesn't list keyed_watch"))}));
            }
            other => {
                let e = bad_frame(&format!("unknown frame type `{other}`"));
                match op {
                    Some(op) => self.frame(n, json!({"type": "refused", "op": op, "error": e})),
                    None => self.frame(n, json!({"type": "error", "error": e})),
                }
            }
        }
    }

    fn edit(&mut self, n: u64, conn: ConnId, f: &J, op: u64) {
        let base = f.get("base").and_then(J::as_u64).unwrap_or(0);
        let root = f.get("root").and_then(J::as_str).unwrap_or(ROOT).to_owned();
        let hunks: Vec<Hunk> = f
            .get("hunks")
            .and_then(J::as_array)
            .map(|hs| {
                hs.iter()
                    .map(|h| Hunk {
                        start: h.get("start").and_then(J::as_u64).unwrap_or(0) as usize,
                        end: h.get("end").and_then(J::as_u64).unwrap_or(0) as usize,
                        insert: h.get("insert").and_then(J::as_str).unwrap_or("").to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        match self
            .s
            .edit_at_base(conn, &root, base, hunks, &EditOptions::new())
        {
            Ok(r) => {
                let v = r.result.version;
                // everything queued for this connection first, its own change at V skipped
                if let Some(c) = self.conns.get_mut(&n) {
                    c.own.insert(v);
                }
                self.pump_changes(n);
                let applied: Vec<J> = r.hunks.iter().map(hunk).collect();
                self.frame(
                    n,
                    json!({"type": "ack", "op": op, "version": v, "hunks": applied}),
                );
            }
            Err(e) => {
                self.pump_changes(n);
                self.frame(n, json!({"type": "refused", "op": op, "error": report(&e)}));
            }
        }
    }

    fn pump_changes(&mut self, n: u64) {
        let mut frames = Vec::new();
        if let Some(c) = self.conns.get_mut(&n) {
            while let Some(e) = (c.changes)() {
                if c.own.remove(&e.version) {
                    continue;
                }
                frames.push(json!({"type": "change", "event": change(&e)}));
            }
        }
        for f in frames {
            self.frame(n, f);
        }
    }

    fn pump(&mut self) {
        let ns: Vec<u64> = self.conns.keys().copied().collect();
        for n in ns {
            self.pump_changes(n);
            let mut frames = Vec::new();
            if let Some(c) = self.conns.get_mut(&n) {
                while let Ok(e) = c.roster.try_recv() {
                    if let Some(ev) = roster_event(&e) {
                        frames.push(json!({"type": "roster_event", "event": ev}));
                    }
                }
            }
            for f in frames {
                self.frame(n, f);
            }
        }
    }
}

// ---------- the encodings (client/WIRE.md, JSON encodings) ----------

fn report(e: &ErrorReport) -> J {
    serde_json::from_str(&e.to_json()).unwrap_or(J::Null)
}

/// `MPC-E113` for a frame this host doesn't take (as K2's live host words it: an id and a
/// message).
fn bad_frame(message: &str) -> J {
    json!({"id": "MPC-E113", "message": message})
}

fn hunk(h: &Hunk) -> J {
    json!({"start": h.start, "end": h.end, "insert": h.insert})
}

fn change(e: &ChangeEvent) -> J {
    let mut o = Map::new();
    o.insert("version".into(), json!(e.version));
    o.insert("pid".into(), json!(e.pid));
    o.insert("client".into(), json!(e.client));
    o.insert("via".into(), json!(e.via));
    o.insert("kind".into(), json!(e.kind.as_str()));
    o.insert("root".into(), json!(e.root));
    o.insert("hunks".into(), J::Array(e.hunks.iter().map(hunk).collect()));
    o.insert("at_ms".into(), json!(e.at_ms));
    o.insert("on_behalf_of".into(), json!(e.on_behalf_of));
    change_wire3(e, &mut o);
    J::Object(o)
}

#[cfg(not(feature = "wire2"))]
fn change_wire3(e: &ChangeEvent, o: &mut Map<String, J>) {
    o.insert(
        "turn".into(),
        json!(e.turn.as_ref().map(|t| t.as_str().to_owned())),
    );
    o.insert("verb".into(), json!(e.verb));
}
#[cfg(feature = "wire2")]
fn change_wire3(_e: &ChangeEvent, _o: &mut Map<String, J>) {}

fn rights(r: Rights) -> &'static str {
    if r.read && r.edit {
        "edit"
    } else if r.read {
        "read"
    } else {
        "none"
    }
}

#[allow(unreachable_patterns)]
fn role(r: Role) -> &'static str {
    match r {
        Role::Editor => "editor",
        _ => "viewer",
    }
}

#[allow(unreachable_patterns)]
fn kind(k: ParticipantKind) -> &'static str {
    match k {
        ParticipantKind::Person => "person",
        ParticipantKind::Agent => "agent",
        ParticipantKind::App => "app",
        _ => "external",
    }
}

#[allow(unreachable_patterns)]
fn reason(r: LeaveReason) -> &'static str {
    match r {
        LeaveReason::Left => "left",
        LeaveReason::Idle => "idle",
        LeaveReason::Kicked => "kicked",
        LeaveReason::RightsLost => "rights_lost",
        _ => "left",
    }
}

fn who(w: &Who) -> J {
    json!(w.to_string())
}

fn caret(c: &CursorAt, version: Seq) -> J {
    json!({
        "root": c.cursor.root,
        "anchor": c.cursor.anchor,
        "head": c.cursor.head,
        "version": version,
        "anchor_lc": format!("{}:{}", c.anchor.line, c.anchor.col),
        "head_lc": format!("{}:{}", c.head.line, c.head.col),
    })
}

fn member(m: &RosterMember, version: Seq) -> J {
    let p = &m.entry.participant;
    let mut o = Map::new();
    o.insert("handle".into(), who(&m.who));
    o.insert("name".into(), json!(p.name));
    o.insert("colour".into(), json!(p.colour));
    o.insert("kind".into(), json!(kind(p.kind)));
    o.insert("role".into(), json!(role(m.entry.role)));
    o.insert("away".into(), json!(m.entry.away));
    o.insert(
        "cursor".into(),
        m.entry
            .cursor
            .as_ref()
            .map_or(J::Null, |c| caret(c, version)),
    );
    o.insert("rights".into(), json!(rights(m.rights)));
    if !m.entry.devices.is_empty() {
        let devices: Vec<J> = m
            .entry
            .devices
            .iter()
            .map(|d| {
                json!({
                    "client": d.client,
                    "cursor": d.cursor.as_ref().map_or(J::Null, |c| caret(c, version)),
                })
            })
            .collect();
        o.insert("devices".into(), J::Array(devices));
    }
    J::Object(o)
}

/// The roster kinds this host serves (snapshot, joined, left, away, cursor); others left out,
/// as K2's live host leaves out kinds it doesn't relay.
fn roster_event(e: &RosterEvent) -> Option<J> {
    Some(match e {
        RosterEvent::Snapshot {
            version,
            members,
            watching,
            ..
        } => json!({
            "kind": "snapshot",
            "version": version,
            "members": members.iter().map(|m| member(m, *version)).collect::<Vec<J>>(),
            "watching": watching,
        }),
        RosterEvent::Joined {
            who: w,
            participant: p,
            rights: r,
            ..
        } => json!({
            "kind": "joined",
            "who": who(w),
            "participant": {"name": p.name, "colour": p.colour, "kind": kind(p.kind), "via": p.via},
            "rights": rights(*r),
        }),
        RosterEvent::Left {
            who: w, reason: r, ..
        } => {
            json!({"kind": "left", "who": who(w), "reason": reason(*r)})
        }
        RosterEvent::Away { who: w, away, .. } => {
            json!({"kind": "away", "who": who(w), "away": away})
        }
        RosterEvent::Cursor {
            who: w,
            cursor,
            version,
            client,
            ..
        } => {
            let mut o = Map::new();
            o.insert("kind".into(), json!("cursor"));
            o.insert("who".into(), who(w));
            o.insert(
                "cursor".into(),
                cursor.as_ref().map_or(J::Null, |c| caret(c, *version)),
            );
            o.insert("version".into(), json!(version));
            if let Some(c) = client {
                o.insert("client".into(), json!(c));
            }
            J::Object(o)
        }
        _ => return None,
    })
}
