//! Person-writer reuse (`Config::reuse_person_writers`, v0.14.0): one writer per person per device.
//!
//! The rows, each on Yrs through sessions; the text rows' writer schedules are also replayed on
//! the native engine (feature `native`), and every text row's store log is replayed through the
//! client admission with a check that no entry reuses a clock of its writer:
//! - `r1_two_tabs` (R1), `r2_reconnect_half_open` (R2), `r3_crash_with_pending_edits` (R3),
//!   `r4_offline_device_after_reload` (R4), `r5_stale_lease_after_expiry`,
//!   `r5_returning_tab_after_expiry_lands_its_hunks_once` and
//!   `r5_stale_reclaim_never_takes_its_writer_back_unkept` (R5),
//!   `r4_ended_process_then_expiry_tells_the_loaded_end` (R4 with an expiry; on a native doc
//!   `r4_native_ended_process_then_expiry_retires_the_writer`), `r6_*` (R6),
//!   `r7_*` (the in-crate N−1 view; the cross-kit run is `tools/n1`), `r8_long_history` and
//!   `r8_long_history_with_expiry` (R8), `defaults_reuse_person_writers_with_a_days_park`,
//!   `r10_one_store_one_session` (R10), `r12_tag_keys_across_hand_over` (R12).
//!
//! Planted faults (`MPC_STRUCT_MUTANT`, the setting echoed), each caught by name:
//! - `reuse-person-held` (R9, `ClientMutant::ReusePersonHeld`): `r1_two_tabs` fails at "two
//!   tabs of one device hold distinct writers";
//! - `reuse-parked` (R11, `ClientMutant::ReuseParked`): `r3_crash_with_pending_edits` fails at
//!   "a parked writer never goes to another connection";
//! - `handover-without-close` (R13, `ClientMutant::HandoverWithoutClose`):
//!   `r2_reconnect_half_open` fails at "the old connection is closed by the hand-over";
//! - `stale-reclaim-takes-own` (`ClientMutant::StaleReclaimTakesOwn`):
//!   `r5_stale_reclaim_never_takes_its_writer_back_unkept` fails at its row assert;
//! - `expiry-without-cap` (`ClientMutant::ExpiryWithoutCap`): `r5_stale_lease_after_expiry`,
//!   `r5_stale_reclaim_never_takes_its_writer_back_unkept` and
//!   `r4_ended_process_then_expiry_tells_the_loaded_end` fail at the assert that the stale
//!   lease is told when it ended;
//! - `no-load-end` (`ClientMutant::NoLoadEnd`):
//!   `r4_ended_process_then_expiry_tells_the_loaded_end` fails at its first row assert;
//! - `expiry-ignored` (`ClientMutant::ExpiryIgnored`): every row with an expiry fails at its
//!   row assert that the expired writer is let go (`r5_*`, `r4_ended_process_then_expiry_*`,
//!   `r8_long_history_with_expiry`, `r12_tag_keys_across_hand_over`).
//!   The soak fails too, at its row assert that the park expiry bounds the writers.
//! - `cap-unchecked` (`ClientMutant::CapUnchecked`): `soak_reconnects_one_person_ids_bounded`
//!   fails at its row assert that the cap holds the doc's writers;
//! - `reclaim-never-keeps` (`ClientMutant::ReclaimNeverKeeps`): every row whose reclaim takes its
//!   writer back fails at its row assert that it does (`r2_reconnect_half_open`, R3,
//!   `r4_offline_device_after_reload`, `r12_tag_keys_across_hand_over`, the soak), and both
//!   `r8_*` rows at their bound;
//! - `handle-reclaim-current-version` (`ClientMutant::HandleReclaimCurrentVersion`):
//!   `a_handle_from_an_earlier_load_is_told_the_version_the_doc_was_loaded_at` and
//!   `r4_ended_process_then_expiry_tells_the_loaded_end` fail at their row asserts that the
//!   loaded version is told, at cap 1;
//! - `purge-drops-handles` (`ClientMutant::PurgeDropsHandles`):
//!   `a_sharing_tab_reclaiming_after_an_erasure_is_told_its_own_lease_end` fails at its row
//!   assert, at cap 1; it keeps less than the two plants below, so their rows fail too;
//! - `purge-keeps-only-unstored` (`ClientMutant::PurgeKeepsOnlyUnstored`):
//!   `a_tab_on_a_parked_writer_keeps_its_lease_through_an_erasure` fails at its last row assert;
//!   it keeps less than the plant below, so its row fails too;
//! - `purge-keeps-only-dirty` (`ClientMutant::PurgeKeepsOnlyDirty`):
//!   `a_tab_that_wrote_before_an_erasure_is_told_an_end_after_its_last_change` fails at its row
//!   assert, at cap 0.
//!
//! The soak, `soak_reconnects_one_person_ids_bounded`: one person reconnects 200 times with an
//! edit each time, five ways, and the doc's writers are counted.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, EditOptions, Host, JoinOptions, Joined, Pack, Participant,
    ParticipantKind, Rights, Session, SessionManager, Stay, TextFilePack, WriterLease,
};
use k2_mpc_base::store::{DocId, DocKey, DocStore, EntryBody};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::{ClientId, Doc, Edit};

fn under_mutant<R>(f: impl FnOnce() -> R) -> R {
    use k2_mpc_base::differential::{with_client_mutant, ClientMutant};
    let m = std::env::var("MPC_STRUCT_MUTANT");
    println!("MPC_STRUCT_MUTANT={}", m.as_deref().unwrap_or("(unset)"));
    match m.as_deref() {
        Ok("reuse-person-held") => with_client_mutant(ClientMutant::ReusePersonHeld, f),
        Ok("reuse-parked") => with_client_mutant(ClientMutant::ReuseParked, f),
        Ok("handover-without-close") => with_client_mutant(ClientMutant::HandoverWithoutClose, f),
        Ok("stale-reclaim-takes-own") => with_client_mutant(ClientMutant::StaleReclaimTakesOwn, f),
        Ok("expiry-without-cap") => with_client_mutant(ClientMutant::ExpiryWithoutCap, f),
        Ok("no-load-end") => with_client_mutant(ClientMutant::NoLoadEnd, f),
        Ok("expiry-ignored") => with_client_mutant(ClientMutant::ExpiryIgnored, f),
        Ok("cap-unchecked") => with_client_mutant(ClientMutant::CapUnchecked, f),
        Ok("reclaim-never-keeps") => with_client_mutant(ClientMutant::ReclaimNeverKeeps, f),
        Ok("handle-reclaim-current-version") => {
            with_client_mutant(ClientMutant::HandleReclaimCurrentVersion, f)
        }
        Ok("purge-drops-handles") => with_client_mutant(ClientMutant::PurgeDropsHandles, f),
        Ok("purge-keeps-only-unstored") => {
            with_client_mutant(ClientMutant::PurgeKeepsOnlyUnstored, f)
        }
        Ok("purge-keeps-only-dirty") => with_client_mutant(ClientMutant::PurgeKeepsOnlyDirty, f),
        Ok(other) => panic!("MPC_STRUCT_MUTANT={other}: not a mutant this suite plants"),
        Err(_) => f(),
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;
const START: &str = "# Title\n\nbody\n";

/// A clock the rows can move on (park expiry). Everybody may edit; `OWNER` owns the doc too (the
/// erasure rows).
struct H(AtomicU64);
impl Host for H {
    fn rights(&self, p: &Participant, _: &DocKey) -> Rights {
        match p.pid.as_str() {
            OWNER => Rights::full().with_owner(true),
            _ => Rights::full(),
        }
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// The pid of the doc's owner, who erases a participant in the erasure rows.
const OWNER: &str = "owner";

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn config(park_ms: u64) -> Config {
    let mut c = unlimited();
    c.reuse_person_writers = true;
    c.person_writer_park_ms = park_ms;
    c
}

/// The defaults, without the edit rate limit (the rows edit fast, on a clock of their own), and
/// without person-writer reuse (the rows that compare with it off).
fn unlimited() -> Config {
    let mut c = Config::default();
    c.edit_rate_per_s = 1 << 30;
    c.edit_burst = 1 << 30;
    c.reuse_person_writers = false;
    c.person_writer_park_ms = 0;
    c
}

/// The keys of the one native doc a row makes.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl k2_mpc_base::session::NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, _: &k2_mpc_base::NativeDocId) -> Option<k2_mpc_base::NativeKeys> {
        Some(k2_mpc_base::NativeKeys::new([7; 32], [9; 32]))
    }
}

/// Every edit a row made, as the session applied it: the writer and the applied hunks (the
/// writer schedule the native column replays).
#[derive(Default)]
struct Trace(Vec<(ClientId, Vec<Hunk>)>);

struct Fx {
    dir: std::path::PathBuf,
    host: Arc<H>,
    config: Config,
    mgr: Option<SessionManager>,
    st: Option<Arc<DocStore>>,
    trace: Trace,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if let Some(m) = self.mgr.take() {
            let _ = m.release();
        }
        self.st = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fx(name: &str, config: Config) -> Fx {
    let dir = std::env::temp_dir().join(format!("k2mpc-pw-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let host = Arc::new(H(AtomicU64::new(1)));
    let mut f = Fx {
        dir,
        host,
        config,
        mgr: None,
        st: None,
        trace: Trace::default(),
    };
    f.start();
    f
}

impl Fx {
    fn start(&mut self) {
        let store = Arc::new(DocStore::open(self.dir.join("d.redb")).unwrap());
        self.st = Some(store.clone());
        let m = SessionManager::new(store, self.host.clone(), self.config.clone());
        #[cfg(feature = "native")]
        let m = m.with_native_keys(Arc::new(Keys));
        self.mgr = Some(m);
    }

    /// The doc made on the native engine (every other row makes a standard one).
    #[cfg(feature = "native")]
    fn make_native(&self) {
        use k2_mpc_base::session::{DocEngine, OpenOptions};
        let o = OpenOptions::new().engine(DocEngine::Native);
        let start = Some(START.as_bytes());
        let s = self.mgr().open_with(Arc::new(MD), &key(), start, &o);
        assert!(s.is_ok(), "control: made: {:?}", s.err());
    }

    fn mgr(&self) -> &SessionManager {
        self.mgr.as_ref().unwrap()
    }

    fn s(&self) -> Arc<Session> {
        self.mgr()
            .open(Arc::new(MD), &key(), Some(START.as_bytes()))
            .unwrap()
    }

    /// The host closes the doc's session (an unload): every lease ends.
    fn close(&self) {
        self.mgr().close(&key(), "test").unwrap();
    }

    /// A new process: the manager goes, the store file is opened again.
    fn restart(&mut self) {
        self.close();
        self.mgr.take().unwrap().release().unwrap();
        self.st = None;
        self.start();
    }

    /// The process ends without closing anything, right after `snap` was the store file: a new
    /// process opens the store as `snap` holds it (every lease's end unwritten).
    fn restart_from(&mut self, snap: Vec<u8>) {
        self.mgr.take().unwrap().release().unwrap();
        self.st = None;
        std::fs::write(self.dir.join("d.redb"), snap).unwrap();
        self.start();
    }

    /// The store file's bytes now (after a commit: as a process that ended here leaves it).
    fn snapshot(&self) -> Vec<u8> {
        self.store().file_bytes_for_tests().unwrap()
    }

    fn store(&self) -> Arc<DocStore> {
        self.st.clone().expect("the store is open")
    }

    fn doc_id(&self) -> DocId {
        self.store()
            .find(&key())
            .unwrap()
            .expect("the doc is stored")
    }

    fn clock_skip(&self, ms: u64) {
        self.host.0.fetch_add(ms, Ordering::SeqCst);
    }

    /// Append `text` at the end of the root as `conn` (writer `client`), at the version it
    /// read: the trace records the hunks as applied.
    fn type_at_end(&mut self, s: &Session, conn: ConnId, client: ClientId, text: &str) -> u64 {
        let r = s.read(conn).unwrap();
        let now = &r.text_by_root.iter().find(|(x, _)| x == ROOT).unwrap().1;
        let at = now.len();
        self.edit_at(s, conn, client, r.version, at, text)
    }

    /// Insert `text` at byte `at` of the text at `base` as `conn` (writer `client`).
    fn edit_at(
        &mut self,
        s: &Session,
        conn: ConnId,
        client: ClientId,
        base: u64,
        at: usize,
        text: &str,
    ) -> u64 {
        let out = s
            .edit_at_base(
                conn,
                ROOT,
                base,
                vec![Hunk {
                    start: at,
                    end: at,
                    insert: text.to_owned(),
                }],
                &EditOptions::new(),
            )
            .unwrap_or_else(|e| panic!("edit as {client}: {e:?}"));
        if !out.hunks.is_empty() {
            self.trace.0.push((client, out.hunks.clone()));
        }
        out.result.version
    }
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#7c3aed", ParticipantKind::Person, "tab")
}

fn tab(s: &Session, pid: &str, dev: &str) -> Joined {
    s.join_with(person(pid), Stay::Held, &JoinOptions::new().device(dev))
        .unwrap()
}

fn reclaim(s: &Session, pid: &str, dev: &str, lease: WriterLease) -> Joined {
    s.join_with(
        person(pid),
        Stay::Held,
        &JoinOptions::new().device(dev).reclaim(lease),
    )
    .unwrap()
}

fn text(s: &Session, conn: ConnId) -> String {
    let r = s.read(conn).unwrap();
    r.text_by_root
        .into_iter()
        .find(|(x, _)| x == ROOT)
        .unwrap()
        .1
}

/// No two present connections hold one writer.
fn one_holder_each(s: &Session) -> bool {
    let m = s.member_clients_for_tests().unwrap();
    let set: BTreeSet<ClientId> = m.iter().map(|(_, c)| *c).collect();
    set.len() == m.len()
}

/// The writers the doc's log holds changes of (the import's included), by the store's log.
fn log_writers(store: &DocStore, id: DocId) -> BTreeSet<ClientId> {
    store
        .load(id)
        .unwrap()
        .updates
        .iter()
        .map(|(_, e)| e.client)
        .collect()
}

/// `c` at writers cap `cap` (0: no cap), set here: never the test build's environment.
fn at_cap(mut c: Config, cap: usize) -> Config {
    c.writers_max = cap;
    c
}

/// The doc's writers that have an owner row (the import's among them).
fn owned(f: &Fx) -> usize {
    f.store().clients_of(f.doc_id()).unwrap().len()
}

/// The writers past the import's, where people share: those with an owner row, and the engine
/// writers of the live text (`char_blame`), each once.
fn grown(f: &Fx, s: &Session) -> (usize, usize) {
    let live: BTreeSet<ClientId> = s
        .char_blame(ROOT)
        .unwrap()
        .iter()
        .map(|c| c.client)
        .collect();
    (owned(f) - 1, live.len() - 1)
}

/// Every change since `from` as a tab is told of it (`events_since`, through `conn`): the id
/// of the connection that made it, and who.
fn told_since(s: &Session, conn: ConnId, from: u64) -> Vec<(ClientId, String)> {
    let evs = s.events_since(conn, from).unwrap();
    evs.into_iter().map(|e| (e.client, e.pid)).collect()
}

/// `ids` paired with `who`: what [`told_since`] gives for changes all by one person.
fn all_by(who: &str, ids: &[ClientId]) -> Vec<(ClientId, String)> {
    ids.iter().map(|c| (*c, who.to_owned())).collect()
}

/// The writer a change of `c` went in under: `c`, or for an id nobody owns (a log entry's
/// connection, or the handle of one who shares) the doc's shared writer.
fn writer_of(store: &DocStore, id: DocId, c: ClientId) -> ClientId {
    let shared = store.shared_writers_for_tests(id).unwrap();
    match (store.client_owner(id, c).unwrap(), shared.first()) {
        (None, Some(w)) => *w,
        _ => c,
    }
}

/// A Yrs v1 state vector: client → clock.
fn sv(doc: &Doc) -> BTreeMap<u64, u64> {
    let b = doc.try_state_vector().unwrap();
    let mut i = 0;
    let mut var = || {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let x = b[i];
            i += 1;
            v |= u64::from(x & 0x7f) << shift;
            if x & 0x80 == 0 {
                return v;
            }
            shift += 7;
        }
    };
    let n = var();
    (0..n).map(|_| (var(), var())).collect()
}

/// The doc's whole store log replayed into a fresh Yrs doc through the client admission
/// (each entry as the writer it was made under: the client its entry names, or, for one nobody
/// owns, the doc's shared writer, whose entries name the connection that made them): every entry
/// is accepted, every entry that inserts moves its own writer's clock forward and no other's (a
/// clock reused under a writer would be skipped as known: caught here), and the replica ends at
/// the session's text.
fn yrs_log_replay(store: &DocStore, id: DocId, expect: &str) {
    let loaded = store.load(id).unwrap();
    let shared = store.shared_writers_for_tests(id).unwrap();
    assert!(
        shared.len() <= 1,
        "control: a Yrs doc has one shared writer: {shared:?}"
    );
    let mut doc = match &loaded.snapshot {
        Some((_, state)) => Doc::load(MD.schema(), state).unwrap(),
        None => Doc::new(MD.schema()).unwrap(),
    };
    for (seq, e) in &loaded.updates {
        let EntryBody::Yrs(bytes) = &e.body else {
            panic!("entry {seq}: a Yrs doc's log holds Yrs entries");
        };
        let writer = writer_of(store, id, e.client);
        let before = sv(&doc);
        let info = doc
            .apply_client_update(bytes, writer)
            .unwrap_or_else(|err| panic!("entry {seq} under {}: refused: {err}", e.client));
        let after = sv(&doc);
        if info.inserts_from.contains(&writer) {
            assert!(
                after.get(&writer).copied().unwrap_or(0)
                    > before.get(&writer).copied().unwrap_or(0),
                "entry {seq} under {}: its clocks were already known (a forked line)",
                e.client
            );
        }
        for (c, k) in &before {
            if *c != writer {
                assert_eq!(
                    after.get(c),
                    Some(k),
                    "entry {seq} moved writer {c}'s clock"
                );
            }
        }
    }
    assert_eq!(doc.text(ROOT).unwrap(), expect, "the Yrs replay's text");
}

/// The row's writer schedule (the import, then each edit as its writer, with the hunks the
/// session applied) made on a fresh doc of `engine`, and each change delivered to a second one
/// through the client admission as its writer's (Yrs: no skip, no foreign content; native:
/// contiguity and E195): both end at the session's text. A native doc keeps one replica (the
/// Beta: its public sync calls refuse, `MPC-E166`), so the native column delivers through the
/// conformance hook that runs the same admission code ([`replica::deliver_from`]).
fn schedule_replay(engine: &str, new: impl Fn() -> Doc, trace: &Trace, expect: &str) {
    use k2_mpc_base::conformance::replica;
    let deliver = |b: &mut Doc, u: &[u8], client: ClientId| match engine {
        "native" => replica::deliver_from(b, u, client),
        _ => b.apply_client_update(u, client),
    };
    let (mut a, mut b) = (new(), new());
    const IMPORT: ClientId = 3;
    let import = vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: 0,
            end: 0,
            insert: START.into(),
        }],
    }];
    let u = a
        .edit_as(IMPORT, &import)
        .unwrap()
        .expect("the import changes");
    deliver(&mut b, &u, IMPORT).unwrap();
    for (n, (client, hunks)) in trace.0.iter().enumerate() {
        let e = vec![Edit::Text {
            root: ROOT.into(),
            hunks: hunks.clone(),
        }];
        let u = a
            .edit_as(*client, &e)
            .unwrap_or_else(|err| panic!("{engine}: edit {n} as {client}: {err}"))
            .expect("a change");
        deliver(&mut b, &u, *client)
            .unwrap_or_else(|err| panic!("{engine}: admission of edit {n} as {client}: {err}"));
    }
    assert_eq!(a.text(ROOT).unwrap(), expect, "{engine}: the doc's text");
    assert_eq!(
        b.text(ROOT).unwrap(),
        expect,
        "{engine}: the replica's text"
    );
}

/// Every engine column at the end of a row: the store log's Yrs replay, and the writer
/// schedule on Yrs and (feature `native-replicas`: a replica admitting each change, the native
/// engine's replica side) on the native engine. The schedule is the engine's: the edits of one
/// who shares (traced by their handle) under the doc's shared writer, in order.
fn engines(f: &Fx, s: &Session, conn: ConnId) {
    let t = text(s, conn);
    let (store, id) = (f.store(), f.doc_id());
    yrs_log_replay(&store, id, &t);
    let made_as = |(c, h): &(ClientId, Vec<Hunk>)| (writer_of(&store, id, *c), h.clone());
    let trace = Trace(f.trace.0.iter().map(made_as).collect());
    schedule_replay("yrs", || Doc::new(MD.schema()).unwrap(), &trace, &t);
}

// ---------------------------------------------------------------------------------------------

/// R1: two tabs of one person on one device hold distinct writers; a released tab's writer
/// goes to the next tab of that device; every change is the person's. Where everybody shares
/// (cap 1) no tab holds a writer: each goes by an id of its own, mints under a tag of its own, and
/// every change is ada's and its own tab's; nobody's writer is added.
#[test]
fn r1_two_tabs() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r1-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            let t2 = tab(&s, "ada", "laptop");
            assert_eq!(
                (t1.shared_writer, t2.shared_writer),
                (cap == 1, cap == 1),
                "control: cap {cap}: who shares"
            );
            // a handle is let as a writer is, sharing or not (only what the edits go in under
            // differs): these hold at both caps
            assert_ne!(
                t1.client, t2.client,
                "cap {cap}: two tabs of one device hold distinct handles"
            );
            assert!(
                one_holder_each(&s),
                "cap {cap}: two tabs of one device hold distinct handles"
            );
            if cap == 1 {
                assert_ne!(
                    t1.wire_id, t2.wire_id,
                    "row: cap {cap}: two tabs of one device go by distinct ids"
                );
            }
            assert_ne!(
                s.writer_tag(t1.conn).unwrap(),
                s.writer_tag(t2.conn).unwrap(),
                "cap {cap}: two tabs mint under distinct tags"
            );
            assert!(t1.lease.is_some() && t2.lease.is_some(), "cap {cap}");
            f.type_at_end(&s, t1.conn, t1.client, "one ");
            f.type_at_end(&s, t2.conn, t2.client, "two ");
            assert!(s.release(t2.conn).unwrap());
            let t3 = tab(&s, "ada", "laptop");
            assert_eq!(
                t3.client, t2.client,
                "cap {cap}: the released handle goes to the next tab"
            );
            if cap == 1 {
                assert!(
                    ![t1.wire_id, t2.wire_id].contains(&t3.wire_id),
                    "row: cap {cap}: the next tab goes by an id of its own"
                );
            }
            assert!(!t3.kept, "cap {cap}: a plain join keeps nothing");
            f.type_at_end(&s, t3.conn, t3.client, "three ");
            // another device of the same person, and another person, never get it
            let p1 = tab(&s, "ada", "phone");
            let b1 = tab(&s, "bea", "laptop");
            assert!(![t1.client, t3.client].contains(&p1.client), "cap {cap}");
            assert!(
                ![t1.client, t3.client, p1.client].contains(&b1.client),
                "cap {cap}"
            );
            if cap == 0 {
                let store = f.store();
                let owners: BTreeMap<ClientId, String> =
                    store.clients_of(f.doc_id()).unwrap().into_iter().collect();
                assert_eq!(owners.get(&t1.client).map(String::as_str), Some("ada"));
                assert_eq!(owners.get(&t2.client).map(String::as_str), Some("ada"));
                let ws = log_writers(&store, f.doc_id());
                assert_eq!(ws.len(), 3, "the import's and ada's two writers: {ws:?}");
            } else {
                let ids = [t1, t2, t3, p1, b1].map(|j| j.wire_id);
                let distinct: BTreeSet<ClientId> = ids.into();
                assert_eq!(
                    distinct.len(),
                    ids.len(),
                    "row: cap {cap}: no connection goes by another's id: {ids:?}"
                );
                assert_eq!(
                    owned(&f),
                    owned0,
                    "row: cap {cap}: nobody who shares owns a writer"
                );
                assert_eq!(
                    told_since(&s, t1.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2.wire_id, t3.wire_id]),
                    "row: cap {cap}: every change is ada's, and its own tab's"
                );
            }
            engines(&f, &s, t1.conn);
        }
    });
}

/// R2: a reconnect names its lease while its old connection is still present (a half-open
/// socket): the writer is handed over under the lock, the old connection is closed (nothing of
/// it lands after), the line goes on, and the roster shows one device for it. Where everybody
/// shares (cap 1) the same hand-over keeps the tab's handle and its id: both its changes are its
/// own, under the one id its client knows, and no writer is added.
#[test]
fn r2_reconnect_half_open() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r2-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            let v = f.type_at_end(&s, t1.conn, t1.client, "before ");
            let t1b = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(t1b.kept, "row: cap {cap}: the reclaim keeps its writer");
            assert_eq!(t1b.client, t1.client, "cap {cap}");
            assert_eq!(t1b.replaced, Some(t1.conn), "cap {cap}");
            assert_ne!(
                t1b.lease.unwrap().token,
                t1.lease.unwrap().token,
                "cap {cap}: a new token"
            );
            if cap == 1 {
                assert!(
                    t1b.shared_writer && t1b.wire_id == t1.wire_id,
                    "row: cap {cap}: it shares as before, under the id its client knows: {t1b:?}"
                );
            }
            // the old connection's edit in flight, arriving after the hand-over
            let late = s.edit_at_base(
                t1.conn,
                ROOT,
                v,
                vec![Hunk {
                    start: 0,
                    end: 0,
                    insert: "late ".into(),
                }],
                &EditOptions::new(),
            );
            assert!(
                late.is_err(),
                "cap {cap}: the old connection is closed by the hand-over (its edit landed: \
                 {late:?})"
            );
            assert!(one_holder_each(&s), "cap {cap}");
            f.type_at_end(&s, t1b.conn, t1b.client, "after ");
            let roster = s.roster(t1b.conn).unwrap();
            let ada = roster
                .iter()
                .find(|e| e.participant.pid == "ada")
                .expect("ada is present");
            // a device goes by the connection's id; the first connection's is its writer's
            let id = if cap == 0 { t1.client } else { t1b.wire_id };
            assert_eq!(
                ada.devices.iter().filter(|d| d.client == id).count(),
                1,
                "cap {cap}: one device for the writer"
            );
            if cap == 0 {
                assert_eq!(log_writers(&f.store(), f.doc_id()).len(), 2);
            } else {
                assert_eq!(
                    told_since(&s, t1b.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t1.wire_id]),
                    "row: cap {cap}: both changes are ada's, under the one id its client knows"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            engines(&f, &s, t1b.conn);
        }
    });
}

/// R3: a tab's socket dies with an edit in flight and edits queued (an unclean end): its writer
/// is parked; another tab of the device gets another writer; the tab reclaims its own and its
/// queued edits land under it, once; the line is continuous on both engines. Where everybody
/// shares (cap 1) the same: the sibling goes by an id of its own, the tab takes back its handle
/// and the id its client knows, its queued edit lands once and is its own, and the sibling's is
/// the sibling's.
#[test]
fn r3_crash_with_pending_edits() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r3-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            let v = f.type_at_end(&s, t1.conn, t1.client, "landed ");
            assert!(s.leave(t1.conn).unwrap()); // the socket went: no release
            let t2 = tab(&s, "ada", "laptop");
            assert_ne!(
                t2.client, t1.client,
                "cap {cap}: a parked writer never goes to another connection"
            );
            if cap == 1 {
                assert_ne!(
                    t2.wire_id, t1.wire_id,
                    "row: cap {cap}: the sibling never goes by the parked tab's id"
                );
            }
            f.type_at_end(&s, t2.conn, t2.client, "sibling ");
            let t1b = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(
                t1b.kept && t1b.client == t1.client,
                "row: cap {cap}: the tab takes its writer back"
            );
            assert_eq!(
                t1b.replaced, None,
                "cap {cap}: nothing to close: it had left"
            );
            if cap == 1 {
                assert_eq!(
                    t1b.wire_id, t1.wire_id,
                    "row: cap {cap}: and the id its client knows"
                );
            }
            // its queued edit, made at the version it had: lands once, under its own writer
            let at = START.len();
            f.edit_at(&s, t1b.conn, t1b.client, v, at, "queued ");
            let now = text(&s, t1b.conn);
            assert_eq!(now.matches("queued ").count(), 1, "cap {cap}: {now:?}");
            if cap == 0 {
                let rows = s.person_writers_for_tests().unwrap();
                assert!(rows.iter().all(|(_, o, _, _)| o == "ada"));
            } else {
                assert_eq!(
                    told_since(&s, t1b.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2.wire_id, t1.wire_id]),
                    "row: cap {cap}: each change is ada's and its own tab's"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            engines(&f, &s, t1b.conn);
        }
    });
}

/// R4: the device was offline while the doc's session closed and the process restarted: the
/// tab's lease is parked in the store; its reclaim takes the writer back; a reclaim with a
/// wrong token closes nothing and gets another writer. Where everybody shares (cap 1) the store
/// holds no person writer at all, so after the restart the tab keeps nothing: it goes by a new
/// id, is told its lease ended at or after its last change, and what it sends lands as its own
/// change, never under another tab's id.
#[test]
fn r4_offline_device_after_reload() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r4-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            let other = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            let v = f.type_at_end(&s, t1.conn, t1.client, "before ");
            let last = f.type_at_end(&s, other.conn, other.client, "other ");
            drop(s);
            f.restart();
            let s = f.s();
            if cap == 0 {
                let rows = s.person_writers_for_tests().unwrap();
                assert!(
                    rows.iter().all(|(_, _, r, held)| r.leased && !held),
                    "both leases are parked after the restart: {rows:?}"
                );
            } else {
                assert!(
                    f.store().person_writers(f.doc_id()).unwrap().is_empty(),
                    "row: cap {cap}: no person-writer row: nobody who shares owns a writer"
                );
            }
            let wrong = WriterLease {
                client: t1.client,
                token: t1.lease.unwrap().token ^ 1,
            };
            let x = reclaim(&s, "ada", "laptop", wrong);
            assert!(!x.kept, "cap {cap}: a wrong token keeps nothing");
            assert_ne!(x.client, t1.client, "cap {cap}");
            assert_ne!(
                x.client, other.client,
                "cap {cap}: a parked writer stays parked"
            );
            assert_eq!(x.replaced, None, "cap {cap}");
            let t1b = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            if cap == 0 {
                assert!(
                    t1b.kept && t1b.client == t1.client,
                    "row: the offline device takes its writer back"
                );
            } else {
                assert!(
                    !t1b.kept && t1b.shared_writer,
                    "row: cap {cap}: nothing of a handle outlives its load: {t1b:?}"
                );
                let old = [t1, other, x].map(|j| j.wire_id);
                assert!(
                    !old.contains(&t1b.wire_id),
                    "row: cap {cap}: a new id, nobody else's: {t1b:?}"
                );
                assert_eq!(
                    t1b.prev_ended,
                    Some(last),
                    "row: cap {cap}: told the version at the reclaim: {t1b:?}"
                );
            }
            // its hunk made offline, at its old base: lands, or asks for a reload
            let landed = match s.edit_at_base(
                t1b.conn,
                ROOT,
                v,
                vec![Hunk {
                    start: 0,
                    end: 0,
                    insert: "offline ".into(),
                }],
                &EditOptions::new(),
            ) {
                Ok(out) => {
                    f.trace.0.push((t1b.client, out.hunks));
                    true
                }
                Err(e) => {
                    assert_eq!(e.id(), "MPC-E112", "cap {cap}: only base_expired: {e:?}");
                    false
                }
            };
            if cap == 1 {
                let mut ids = vec![t1.wire_id, other.wire_id];
                if landed {
                    ids.push(t1b.wire_id);
                }
                assert_eq!(
                    told_since(&s, t1b.conn, t1.version),
                    all_by("ada", &ids),
                    "row: cap {cap}: each change is ada's and its own tab's"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            engines(&f, &s, t1b.conn);
        }
    });
}

/// R5: with a park expiry, a parked writer goes to the next tab of the device after it; the
/// returning tab's stale lease closes nothing, gets another writer, and is told the version
/// its lease ended at. A bare `prev` with a device key closes nothing. Where everybody shares
/// (cap 1) the tab's handle goes the same way, and what matters is what the returning tab takes
/// for its own: under its old id its one change alone, never the sibling's, and it goes by a new
/// id nobody else had.
#[test]
fn r5_stale_lease_after_expiry() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r5-{cap}"), at_cap(config(1_000), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            f.type_at_end(&s, t1.conn, t1.client, "one ");
            let ended = s.read(t1.conn).unwrap().version;
            assert!(s.leave(t1.conn).unwrap());
            // before the expiry: parked
            let early = tab(&s, "ada", "laptop");
            assert_ne!(
                early.client, t1.client,
                "cap {cap}: parked until the expiry"
            );
            assert!(s.release(early.conn).unwrap());
            f.clock_skip(2_000);
            let t2 = tab(&s, "ada", "laptop");
            // the lowest free writer: the parked one is free after the expiry, the released one too
            let free: BTreeSet<ClientId> = [t1.client, early.client].into();
            assert!(free.contains(&t2.client), "cap {cap}");
            let t2b = if t2.client == t1.client {
                t2
            } else {
                let t3 = tab(&s, "ada", "laptop");
                assert_eq!(
                    t3.client, t1.client,
                    "row: cap {cap}: the expired writer is free"
                );
                t3
            };
            f.type_at_end(&s, t2b.conn, t2b.client, "sibling ");
            let back = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(!back.kept, "cap {cap}: a stale lease keeps nothing");
            assert_ne!(back.client, t1.client, "cap {cap}");
            assert_eq!(back.replaced, None, "cap {cap}: the sibling is untouched");
            assert_eq!(
                back.prev_ended,
                Some(ended),
                "row: cap {cap}: a stale lease is told when it ended"
            );
            if cap == 1 {
                let before = [t1, early, t2, t2b].map(|j| j.wire_id);
                assert!(
                    !before.contains(&back.wire_id),
                    "row: cap {cap}: the returning tab goes by an id nobody had: {back:?}"
                );
                assert_eq!(
                    told_since(&s, back.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2b.wire_id]),
                    "row: cap {cap}: under its old id its own change alone, the sibling's not"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            assert!(
                s.read(t2b.conn).is_ok(),
                "cap {cap}: the sibling is still present"
            );
            let bare = s
                .join_with(
                    person("ada"),
                    Stay::Held,
                    &JoinOptions::new().device("laptop").replacing(t1.client),
                )
                .unwrap();
            assert_eq!(bare.replaced, None, "cap {cap}: a bare prev closes nothing");
            assert!(
                s.read(t2b.conn).is_ok(),
                "cap {cap}: the sibling is still present"
            );
            engines(&f, &s, t2b.conn);
        }
    });
}

/// R5 (the ruling's row): a tab returning after its writer was let go gets a new writer, and
/// its pending hunks land exactly once. Where everybody shares (cap 1): the tab's handle went to
/// the sibling as its writer would; the returning tab goes by a new id, and its pending hunks
/// land exactly once, as its own change, beside the sibling's and its own first one.
#[test]
fn r5_returning_tab_after_expiry_lands_its_hunks_once() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r5b-{cap}"), at_cap(config(1_000), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            let v = f.type_at_end(&s, t1.conn, t1.client, "one ");
            assert!(s.leave(t1.conn).unwrap());
            f.clock_skip(2_000);
            let t2 = tab(&s, "ada", "laptop");
            assert_eq!(
                t2.client, t1.client,
                "row: cap {cap}: re-let after the expiry"
            );
            f.type_at_end(&s, t2.conn, t2.client, "two ");
            let back = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(!back.kept, "cap {cap}");
            assert_ne!(back.client, t1.client, "cap {cap}: a new writer");
            // its pending edit, made at the version it had, sent once on its new connection
            f.edit_at(&s, back.conn, back.client, v, START.len(), "pending ");
            let now = text(&s, back.conn);
            assert_eq!(now.matches("pending ").count(), 1, "cap {cap}: {now:?}");
            let id = f.doc_id();
            let store = f.store();
            // the id a log entry names: the writer's, or where people share the connection's
            let mine = if cap == 0 { back.client } else { back.wire_id };
            let with: Vec<_> = store
                .load(id)
                .unwrap()
                .updates
                .iter()
                .filter(|(_, e)| e.client == mine)
                .map(|(s, _)| *s)
                .collect();
            assert_eq!(
                with.len(),
                1,
                "cap {cap}: one change of the returning tab: {with:?}"
            );
            if cap == 1 {
                assert!(
                    ![t1.wire_id, t2.wire_id].contains(&back.wire_id),
                    "row: cap {cap}: the returning tab goes by an id nobody had: {back:?}"
                );
                assert_eq!(
                    told_since(&s, back.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2.wire_id, back.wire_id]),
                    "row: cap {cap}: its pending hunks land once, as its own change"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            engines(&f, &s, back.conn);
        }
    });
}

/// R5 (a stale reclaim never gets its own writer back unkept): after the expiry a sibling tab
/// took the writer, made the same change the returning tab had in flight, and released it, so
/// the writer is free again. The returning tab's reclaim keeps nothing, and gets another
/// writer: its client still watches its old changes under that writer, and would read the
/// sibling's change as its own. Where everybody shares (cap 1) its client watches its old id:
/// the sibling's same change is under the sibling's id, the returning tab goes by a new one, and
/// under its old id there is its own change alone.
#[test]
fn r5_stale_reclaim_never_takes_its_writer_back_unkept() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r5c-{cap}"), at_cap(config(1_000), cap));
            let s = f.s();
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            f.type_at_end(&s, t1.conn, t1.client, "one ");
            let ended = s.read(t1.conn).unwrap().version;
            assert!(s.leave(t1.conn).unwrap());
            f.clock_skip(2_000);
            let t2 = tab(&s, "ada", "laptop");
            assert_eq!(
                t2.client, t1.client,
                "row: cap {cap}: re-let after the expiry"
            );
            f.type_at_end(&s, t2.conn, t2.client, "one ");
            assert!(s.release(t2.conn).unwrap());
            let back = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(!back.kept, "cap {cap}: a stale lease keeps nothing");
            assert_eq!(
                back.prev_ended,
                Some(ended),
                "row: cap {cap}: a stale lease is told when it ended"
            );
            assert_ne!(
                back.client, t1.client,
                "row: cap {cap}: a stale reclaim never gets its old writer back unkept"
            );
            if cap == 1 {
                assert!(
                    ![t1.wire_id, t2.wire_id].contains(&back.wire_id),
                    "row: cap {cap}: the returning tab goes by an id nobody had: {back:?}"
                );
                assert_eq!(
                    told_since(&s, back.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2.wire_id]),
                    "row: cap {cap}: the sibling's same change is never under its old id"
                );
            }
            engines(&f, &s, back.conn);
        }
    });
}

/// R4 with a park expiry: the process ends with a lease held and its end never written; the
/// next load ends it at the loaded version. On the standard engine the writer it left leased goes
/// to another tab of the device after the expiry, with the native engine built in too: nobody
/// outside the store holds that engine's changes (`store/seq_floor.rs`). The tab's late reclaim
/// keeps nothing and is told that version. Where everybody shares (cap 1) the ended process left
/// no writer, only a handle the store never held: the next tab and the late reclaim each go by a
/// new id, the reclaim is told the version the doc was loaded at (a handle lasts one load), and
/// each change is its own tab's.
#[test]
fn r4_ended_process_then_expiry_tells_the_loaded_end() {
    r4_ended_process(false);
}

/// The same on a native doc: that open is an unclean close of the store (its writer incarnation
/// rotates, as after a copy or a restore), so the writer the ended process left leased is retired:
/// after the expiry another tab of the device takes a fresh writer, the same person's, never the
/// retired one. Where everybody shares (cap 1), as on the standard engine.
#[cfg(feature = "native")]
#[test]
fn r4_native_ended_process_then_expiry_retires_the_writer() {
    r4_ended_process(true);
}

fn r4_ended_process(native: bool) {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut c = at_cap(config(1_000), cap);
            c.native_beta = native;
            let mut f = fx(&format!("r4e{native}-{cap}"), c);
            #[cfg(feature = "native")]
            if native {
                f.make_native();
            }
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            f.type_at_end(&s, t1.conn, t1.client, "one ");
            let at = s.read(t1.conn).unwrap().version;
            let snap = f.snapshot();
            drop(s);
            f.restart_from(snap);
            let s = f.s();
            f.clock_skip(2_000);
            let t2 = tab(&s, "ada", "laptop");
            if cap == 1 {
                assert!(
                    t2.shared_writer && t2.wire_id != t1.wire_id,
                    "row: cap {cap}: the next tab shares, under an id of its own: {t2:?}"
                );
            } else if native {
                assert_ne!(
                    t2.client, t1.client,
                    "row: the writer the ended process left leased is retired, \
                     even after the expiry"
                );
                let rows = s.person_writers_for_tests().unwrap();
                assert!(
                    rows.iter()
                        .any(|(c, o, _, _)| *c == t2.client && o == "ada"),
                    "row: the fresh writer is the same person's: {rows:?}"
                );
            } else {
                assert_eq!(
                    t2.client, t1.client,
                    "row: the writer the ended process left leased goes after the expiry"
                );
            }
            let last = f.type_at_end(&s, t2.conn, t2.client, "two ");
            assert!(
                last > at,
                "control: cap {cap}: the doc moved on in this load"
            );
            let back = reclaim(&s, "ada", "laptop", t1.lease.unwrap());
            assert!(!back.kept && back.client != t1.client, "cap {cap}");
            if cap == 0 {
                assert_eq!(
                    back.prev_ended,
                    Some(at),
                    "row: the late reclaim is told the loaded version"
                );
            } else {
                assert_eq!(
                    back.prev_ended,
                    Some(at),
                    "row: cap {cap}: told the version the doc was loaded at: {back:?}"
                );
                assert!(
                    ![t1.wire_id, t2.wire_id].contains(&back.wire_id),
                    "row: cap {cap}: the late reclaim goes by an id nobody had: {back:?}"
                );
                assert_eq!(
                    told_since(&s, back.conn, t1.version),
                    all_by("ada", &[t1.wire_id, t2.wire_id]),
                    "row: cap {cap}: each change is ada's and its own tab's"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
            }
            // the replays read a standard doc's log
            if !native {
                engines(&f, &s, t2.conn);
            }
        }
    });
}

/// R6: without a device key, or with reuse off, a join is as before: a fresh writer per
/// connection, `prev` closes its connection, no lease, no kind-2 rows.
#[test]
fn r6_no_device_key_is_as_before() {
    under_mutant(|| {
        let mut f = fx("r6", config(0));
        let s = f.s();
        let a = s.join(person("ada"), Stay::Held).unwrap();
        assert!(a.lease.is_none() && !a.kept && a.prev_ended.is_none());
        f.type_at_end(&s, a.conn, a.client, "a ");
        assert!(
            s.release(a.conn).unwrap(),
            "release is a leave without a lease"
        );
        let b = s.join(person("ada"), Stay::Held).unwrap();
        assert_ne!(b.client, a.client, "fresh per connection");
        let c = s
            .join_replacing(person("ada"), Stay::Held, b.client)
            .unwrap();
        assert_eq!(c.replaced, Some(b.conn), "prev closes its connection");
        assert!(f.store().person_writers(f.doc_id()).unwrap().is_empty());
    });
}

#[test]
fn r6_reuse_off_ignores_the_device_key() {
    under_mutant(|| {
        let mut f = fx("r6off", unlimited());
        let s = f.s();
        let a = tab(&s, "ada", "laptop");
        assert!(a.lease.is_none());
        f.type_at_end(&s, a.conn, a.client, "a ");
        assert!(s.release(a.conn).unwrap());
        let b = tab(&s, "ada", "laptop");
        assert_ne!(b.client, a.client, "off: fresh per connection");
        drop(s);
        f.close();
        assert!(f.store().person_writers(f.doc_id()).unwrap().is_empty());
    });
}

/// Agents and own replicas keep their own rules with a device key: an agent's reuse
/// (`reuse_agent_clients`), an own replica never reused.
#[test]
fn r6_agents_and_own_replicas_keep_their_rules() {
    under_mutant(|| {
        let f = fx("r6agent", config(0));
        let s = f.s();
        let agent = Participant::new("bot", "bot", "#000000", ParticipantKind::Agent, "cli");
        let a = s
            .join_with(
                agent.clone(),
                Stay::Held,
                &JoinOptions::new().device("laptop"),
            )
            .unwrap();
        assert!(a.lease.is_none(), "an agent takes no person lease");
        let rep = person("ada").own_replica();
        let r1 = s
            .join_with(
                rep.clone(),
                Stay::Held,
                &JoinOptions::new().device("laptop"),
            )
            .unwrap();
        assert!(r1.lease.is_none(), "an own replica takes no person lease");
        assert!(s.release(r1.conn).unwrap());
        let r2 = s
            .join_with(rep, Stay::Held, &JoinOptions::new().device("laptop"))
            .unwrap();
        assert_ne!(
            r2.client, r1.client,
            "an own replica's writer is never reused"
        );
    });
}

/// R7 (the store's side; the cross-kit run is `tools/n1`): kind-2 rows are never in the agent
/// reuse list an older kit reads, their owner rows attribute them, and they survive a store
/// reopen; a row of an unknown layout is never reused. Where everybody shares (cap 1) the store
/// holds no kind-2 row and no owner row for the tab: what an older kit reads is the one shared
/// writer's row and the change, which names ada and the tab's connection; after the reopen the
/// next tab shares under an id of its own.
#[test]
fn r7_rows_as_an_older_kit_reads_them() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("r7-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let owned0 = owned(&f);
            let t1 = tab(&s, "ada", "laptop");
            assert_eq!(t1.shared_writer, cap == 1, "control: cap {cap}");
            f.type_at_end(&s, t1.conn, t1.client, "one ");
            assert!(s.release(t1.conn).unwrap());
            drop(s);
            f.restart();
            let store = f.store();
            let id = f.doc_id();
            assert!(
                !store.reusable_clients(id).unwrap().contains(&t1.client),
                "cap {cap}: never in the agent reuse list"
            );
            if cap == 0 {
                let pw = store.person_writers(id).unwrap();
                assert_eq!(pw.len(), 1);
                assert_eq!(pw[0].0, t1.client);
                assert_eq!(pw[0].1, "ada");
                assert!(!pw[0].2.leased, "the release is in the store");
            } else {
                assert!(
                    store.person_writers(id).unwrap().is_empty(),
                    "row: cap {cap}: no person-writer row: nobody who shares owns a writer"
                );
                assert_eq!(
                    store.client_owner(id, t1.client).unwrap(),
                    None,
                    "row: cap {cap}: the tab's handle is nobody's writer"
                );
                assert_eq!(owned(&f), owned0, "row: cap {cap}: no writer is added");
                let shared = store.shared_writers_for_tests(id).unwrap();
                assert_eq!(
                    shared.len(),
                    1,
                    "row: cap {cap}: the store names one shared writer: {shared:?}"
                );
                // what an older kit reads of the change: the person, and the connection
                let ada: Vec<ClientId> = store
                    .load(id)
                    .unwrap()
                    .updates
                    .iter()
                    .filter(|(_, e)| e.author == "ada")
                    .map(|(_, e)| e.client)
                    .collect();
                assert_eq!(
                    ada,
                    [t1.wire_id],
                    "row: cap {cap}: ada's one change names her tab's connection"
                );
            }
            let s = f.s();
            let t2 = tab(&s, "ada", "laptop");
            if cap == 0 {
                assert_eq!(t2.client, t1.client, "reused across a restart");
            } else {
                assert!(
                    t2.shared_writer && t2.wire_id != t1.wire_id,
                    "row: cap {cap}: after a reopen the next tab shares, under an id of its own: \
                     {t2:?}"
                );
            }
        }
    });
}

/// R8: a long simulated history (seeded): people with devices open tabs, reconnect, release,
/// and drop without a release; the session unloads now and then. Writers in the log, with and
/// without reuse; with reuse at most the most tabs each person-device had open at once, plus
/// the parked ones never taken back. Where everybody shares (cap 1) the log names connections,
/// so the writers are counted as the doc holds them: with reuse or without, the whole history
/// adds no owned writer, and the live text has one engine writer past the import's, the shared
/// one: nothing grows.
#[test]
fn r8_long_history() {
    under_mutant(|| {
        let sessions: u64 = k2_mpc_base::differential::runs("MPC_PW_SESSIONS", 120);
        for cap in [0, 1] {
            let off_c = at_cap(unlimited(), cap);
            let (off, _, off_grown) = simulate(&format!("r8off-{cap}"), off_c, sessions, 0);
            let on_c = at_cap(config(0), cap);
            let (on, bound, on_grown) = simulate(&format!("r8on-{cap}"), on_c, sessions, 0);
            if cap == 1 {
                println!(
                    "MEASURE r8 cap=1 sessions={sessions} grown_off={off_grown:?} \
                     grown_on={on_grown:?}"
                );
                assert_eq!(
                    (off_grown, on_grown),
                    ((0, 1), (0, 1)),
                    "row: cap {cap}: (owned, live engine writers) past the import's"
                );
                continue;
            }
            println!(
                "MEASURE r8 sessions={sessions} writers_off={off} writers_on={on} bound_on={bound}"
            );
            assert!(
                on <= bound,
                "row: writers with reuse {on} over the bound {bound}"
            );
            assert!(
                on * 5 <= off,
                "reuse cuts writers at least five times here: {on} of {off}"
            );
        }
    });
}

/// R8 with a park expiry (a day, the clock moving a quarter of it per session): the parked
/// writers that were never taken back go to the device's next tabs, so the doc holds fewer
/// writers than without the expiry, and never more than the bound. Where everybody shares
/// (cap 1), as R8 there: with the expiry or without, nothing grows.
#[test]
fn r8_long_history_with_expiry() {
    under_mutant(|| {
        let sessions: u64 = 120;
        let day = 86_400_000;
        for cap in [0, 1] {
            let (never, bound, never_grown) = simulate(
                &format!("r8never-{cap}"),
                at_cap(config(0), cap),
                sessions,
                day / 4,
            );
            let (expiring, _, expiring_grown) = simulate(
                &format!("r8day-{cap}"),
                at_cap(config(day), cap),
                sessions,
                day / 4,
            );
            if cap == 1 {
                println!(
                    "MEASURE r8e cap=1 sessions={sessions} grown_park_never={never_grown:?} \
                     grown_park_day={expiring_grown:?}"
                );
                assert_eq!(
                    (never_grown, expiring_grown),
                    ((0, 1), (0, 1)),
                    "row: cap {cap}: (owned, live engine writers) past the import's"
                );
                continue;
            }
            println!(
                "MEASURE r8e sessions={sessions} writers_park_never={never} \
                 writers_park_day={expiring} bound={bound}"
            );
            assert!(
                expiring <= bound,
                "row: over the bound: {expiring} of {bound}"
            );
            assert!(
                expiring < never,
                "row: the expiry lets parked writers go: {expiring} with it, {never} without"
            );
        }
    });
}

/// The defaults: person-writer reuse is on, with a day's park. A host that sends no device key
/// sees nothing of it (a fresh writer per connection, as `r6_no_device_key_is_as_before`).
#[test]
fn defaults_reuse_person_writers_with_a_days_park() {
    let c = Config::default();
    assert!(
        c.reuse_person_writers,
        "row: person-writer reuse is on by default"
    );
    assert_eq!(
        c.person_writer_park_ms, 86_400_000,
        "row: a parked writer goes after a day by default"
    );
}

/// One seeded history; returns (writers in the log, the reuse bound, [`grown`]: the owned and
/// the live text's engine writers past the import's).
fn simulate(name: &str, c: Config, sessions: u64, skip_ms: u64) -> (usize, usize, (usize, usize)) {
    let mut f = fx(name, c);
    let mut rng = 0x7077_5f72_3830_3031u64;
    let mut next = move |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    let people = ["ada", "bea", "cyd"];
    let devices = ["laptop", "phone"];
    let mut max_open: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut leaked = 0usize;
    for round in 0..sessions {
        let s = f.s();
        let p = next(3) as usize;
        let d = if next(10) < 7 { 0 } else { 1 };
        let tabs = if next(20) == 0 { 2 } else { 1 };
        let mut open: Vec<Joined> = (0..tabs).map(|_| tab(&s, people[p], devices[d])).collect();
        let e = max_open.entry((p, d)).or_default();
        *e = (*e).max(tabs);
        for j in &mut open {
            f.type_at_end(&s, j.conn, j.client, "x");
            // reconnects in the session, with an edit after each
            while next(3) == 0 {
                let back = match j.lease {
                    Some(l) => reclaim(&s, people[p], devices[d], l),
                    None => s
                        .join_replacing(person(people[p]), Stay::Held, j.client)
                        .unwrap(),
                };
                *j = back;
                f.type_at_end(&s, j.conn, j.client, "y");
            }
        }
        for j in open {
            if next(20) == 0 {
                s.leave(j.conn).unwrap(); // never comes back
                leaked += 1;
            } else {
                s.release(j.conn).unwrap();
            }
        }
        drop(s);
        if round % 25 == 24 {
            f.close();
        }
        f.clock_skip(skip_ms);
    }
    let n = log_writers(&f.store(), f.doc_id()).len() - 1; // the import's
    let g = grown(&f, &f.s());
    (n, max_open.values().sum::<usize>() + leaked, g)
}

/// R10: one store file is open once; a doc has one session in a manager (the held set is one
/// set).
#[test]
fn r10_one_store_one_session() {
    under_mutant(|| {
        let f = fx("r10", config(0));
        let s1 = f.s();
        let s2 = f.s();
        assert!(Arc::ptr_eq(&s1, &s2), "one session per doc");
        assert!(
            DocStore::open(f.dir.join("d.redb")).is_err(),
            "a second open of an open store is refused"
        );
    });
}

// ---- R12: tagged keys across a hand-over (a keyed pack, as `tests/mint.rs`'s)

/// A MovableList `items` with tagged keys (prefix `i`); the file is one key per line.
struct ItemsPack;

impl Pack for ItemsPack {
    fn schema(&self) -> k2_mpc_base::Schema {
        k2_mpc_base::Schema {
            name: "items",
            roots: &[("items", k2_mpc_base::Kind::MovableList)],
        }
    }
    fn decode(
        &self,
        b: &[u8],
    ) -> Result<k2_mpc_base::session::PackContent, k2_mpc_base::session::Declined> {
        let items = std::str::from_utf8(b)
            .unwrap()
            .lines()
            .map(|k| (k2_mpc_base::Key::new(k).unwrap(), k2_mpc_base::Value::Null))
            .collect();
        Ok(k2_mpc_base::session::PackContent {
            roots: vec![("items".into(), k2_mpc_base::Neutral::List(items))],
            codec: Vec::new(),
        })
    }
    fn encode(
        &self,
        c: &[(String, k2_mpc_base::Neutral)],
        _: &[u8],
    ) -> Result<Vec<u8>, k2_mpc_base::session::PackError> {
        let mut out = String::new();
        for (_, n) in c {
            if let k2_mpc_base::Neutral::List(es) = n {
                for (k, _) in es {
                    out.push_str(&format!("{k}\n"));
                }
            }
        }
        Ok(out.into_bytes())
    }
    fn tagged_keys(&self) -> &'static [(&'static str, &'static [&'static str])] {
        &[("items", &["i"])]
    }
}

fn insert(key: &k2_mpc_base::Key) -> Vec<Edit> {
    vec![Edit::List {
        root: "items".into(),
        ops: vec![k2_mpc_base::elem::ListOp::Insert {
            key: key.clone(),
            at: k2_mpc_base::elem::Anchor::End,
            value: k2_mpc_base::Value::Null,
        }],
    }]
}

fn items(s: &Session) -> Vec<String> {
    let st = s.keyed_state_for_tests().unwrap();
    match st.roots.iter().find(|(r, _)| r == "items") {
        Some((_, k2_mpc_base::elem::KeyedRoot::List { live, .. })) => {
            live.iter().map(|(k, _)| k.to_string()).collect()
        }
        other => panic!("items: {other:?}"),
    }
}

/// R12: a key a tab minted under its writer's tag and hadn't sent: (a) the tab reclaims its
/// writer, and the insert is its own; (b) after an expiry the writer went to a sibling, which
/// minted and inserted the same key; the returning tab's insert is refused, and the list holds
/// the key once.
#[test]
fn r12_tag_keys_across_hand_over() {
    under_mutant(|| {
        let f = fx("r12", config(1_000));
        let ikey = DocKey {
            space: "ws".into(),
            path: "a.items".into(),
        };
        let s = f.mgr().open(Arc::new(ItemsPack), &ikey, Some(b"")).unwrap();
        let ana = |o: JoinOptions| {
            let p = Participant::new("ana", "ana", "#000000", ParticipantKind::Person, "app");
            s.join_with(p, Stay::Held, &o).unwrap()
        };
        // (a) kept: the minted key is still its own
        let t1 = ana(JoinOptions::new().device("tablet"));
        let k1 = s.mint_key(t1.conn, "items", "i").unwrap();
        assert!(s.leave(t1.conn).unwrap());
        let t1b = ana(JoinOptions::new()
            .device("tablet")
            .reclaim(t1.lease.unwrap()));
        assert!(t1b.kept, "row: the hand-over keeps the writer");
        s.edit_ops(t1b.conn, insert(&k1), &EditOptions::new())
            .expect("a kept writer's minted key is its own");
        // (b) let go after the expiry: a sibling mints the same next key and inserts it
        let k2 = s.mint_key(t1b.conn, "items", "i").unwrap();
        assert!(s.leave(t1b.conn).unwrap());
        f.clock_skip(2_000);
        let sib = ana(JoinOptions::new().device("tablet"));
        assert_eq!(
            sib.client, t1.client,
            "row: the expired writer goes to the sibling"
        );
        assert_ne!(
            sib.wire_id, t1b.wire_id,
            "control: another connection, on the same tag"
        );
        let k2s = s.mint_key(sib.conn, "items", "i").unwrap();
        assert_eq!(k2s, k2, "the same tag mints the same next key");
        s.edit_ops(sib.conn, insert(&k2s), &EditOptions::new())
            .unwrap();
        // and the next key under that tag is new, whoever made the last
        let k3 = s.mint_key(sib.conn, "items", "i").unwrap();
        assert!(k3 != k2 && k3 != k1, "row: never minted twice: {k3}");
        let back = ana(JoinOptions::new()
            .device("tablet")
            .reclaim(t1b.lease.unwrap()));
        assert!(!back.kept && back.client != t1.client);
        assert!(
            s.edit_ops(back.conn, insert(&k2), &EditOptions::new())
                .is_err(),
            "the returning tab's stale key is refused"
        );
        let live = items(&s);
        assert_eq!(
            live.iter().filter(|k| **k == k2.to_string()).count(),
            1,
            "{live:?}"
        );
    });
}

/// Rounds of the soak.
const SOAK: usize = 200;

/// Replace the root's text with itself and `more` as `conn`: the refusal's id on an error.
fn try_type(s: &Session, conn: ConnId, more: &str) -> Result<u64, String> {
    let t = text(s, conn);
    s.replace_text(conn, ROOT, &format!("{t}{more}"))
        .map(|r| r.version)
        .map_err(|e| e.report().id().to_owned())
}

/// The soak: one person reconnects `SOAK` times with an edit each time. The doc's writers:
/// (a) no device key (a reconnect closes the old connection): one per connection; (b) a device
/// key and a reclaim each time, a release at the end: one; (c) every end unclean, then a
/// reclaim: one; (d) every end unclean and no reclaim, with a park expiry passed each time: at
/// most two; (e) as (a) with a cap of 64: the cap and the one writer every later round shares, none
/// refused. Arms (a) to (d) run again where everybody shares (cap 1): there the log names
/// connections, so the writers are counted as the doc holds them (the owned ones, and the engine
/// writers of the live text), and nothing grows: no owned writer past the import's, one engine
/// writer past it (the shared one), none refused.
#[test]
fn soak_reconnects_one_person_ids_bounded() {
    under_mutant(|| {
        // the writers past the import's
        let writers = |f: &Fx| log_writers(&f.store(), f.doc_id()).len() - 1;
        for cap in [0, 1] {
            let arm = |name: &str, c: Config| fx(&format!("soak-{name}-{cap}"), at_cap(c, cap));
            // (a)
            let f = arm("a", config(0));
            let s = f.s();
            let mut j = s.join(person("ada"), Stay::Held).unwrap();
            try_type(&s, j.conn, "a").unwrap();
            for _ in 1..SOAK {
                j = s
                    .join_replacing(person("ada"), Stay::Held, j.client)
                    .unwrap();
                try_type(&s, j.conn, "a").unwrap();
            }
            let (a, a1) = (writers(&f), grown(&f, &s));
            drop((s, f));
            // (b)
            let f = arm("b", config(0));
            let s = f.s();
            let mut j = tab(&s, "ada", "laptop");
            try_type(&s, j.conn, "b").unwrap();
            for _ in 1..SOAK {
                j = reclaim(&s, "ada", "laptop", j.lease.unwrap());
                try_type(&s, j.conn, "b").unwrap();
            }
            assert!(s.release(j.conn).unwrap());
            let (b, b1) = (writers(&f), grown(&f, &s));
            drop((s, f));
            // (c)
            let f = arm("c", config(0));
            let s = f.s();
            let mut j = tab(&s, "ada", "laptop");
            try_type(&s, j.conn, "c").unwrap();
            for _ in 1..SOAK {
                assert!(s.leave(j.conn).unwrap());
                j = reclaim(&s, "ada", "laptop", j.lease.unwrap());
                try_type(&s, j.conn, "c").unwrap();
            }
            let (c, c1) = (writers(&f), grown(&f, &s));
            drop((s, f));
            // (d)
            let f = arm("d", config(1_000));
            let s = f.s();
            let mut j = tab(&s, "ada", "laptop");
            try_type(&s, j.conn, "d").unwrap();
            for _ in 1..SOAK {
                assert!(s.leave(j.conn).unwrap());
                f.clock_skip(2_000);
                j = tab(&s, "ada", "laptop");
                try_type(&s, j.conn, "d").unwrap();
            }
            let (d, d1) = (writers(&f), grown(&f, &s));
            drop((s, f));
            if cap == 1 {
                let all = [a1, b1, c1, d1];
                println!("MEASURE soak cap=1 rounds={SOAK} grown_owned_live_a_to_d={all:?}");
                assert_eq!(
                    all,
                    [(0, 1); 4],
                    "row: cap {cap}: (owned, live engine writers) past the import's, (a) to (d)"
                );
                continue;
            }
            // (e)
            let mut cfg = config(0);
            cfg.writers_max = 64;
            let f = fx("soak-e", cfg);
            let s = f.s();
            let mut j = s.join(person("ada"), Stay::Held).unwrap();
            let (mut refused, mut shared) = (usize::from(try_type(&s, j.conn, "e").is_err()), 0);
            for _ in 1..SOAK {
                j = s
                    .join_replacing(person("ada"), Stay::Held, j.client)
                    .unwrap();
                shared += usize::from(j.shared_writer);
                refused += usize::from(try_type(&s, j.conn, "e").is_err());
            }
            let e = f.store().clients_of(f.doc_id()).unwrap().len() - 1;
            drop((s, f));
            println!(
                "MEASURE soak rounds={SOAK} writers_no_key={a} writers_reclaim={b} \
                 writers_unclean_reclaim={c} writers_expiry={d} writers_cap64={e} \
                 refused_cap64={refused}"
            );
            assert_eq!(
                a, SOAK,
                "row: without a device key, one writer per connection"
            );
            assert_eq!(b, 1, "row: reclaims keep one writer");
            assert_eq!(c, 1, "row: a reclaim after an unclean end keeps one writer");
            assert!(d <= 2, "row: the park expiry bounds the writers: {d}");
            assert_eq!(
                e, 63,
                "row: the cap holds the doc's writers (the import's is one)"
            );
            assert_eq!(shared, SOAK - 63, "row: every later round shares");
            assert_eq!(refused, 0, "row: and none is refused");
        }
    });
}

/// A tab that held an id before a reload comes back after it. From a base older than the live
/// window it is told to reload (`MPC-E112`), as any client is. From a base inside the window it
/// is never told a change made after the reload is its own, even when it wrote nothing in the
/// window and a newcomer is offered the very id it held first (forced draws): the id isn't drawn
/// again, or the reclaim's end (`prev_ended`) is before the newcomer's change. At no cap an id
/// with a change is an owned writer; where everybody shares (cap 1) nothing of a handle is
/// stored, and the log holds no entry of an id that wrote nothing in the window.
#[test]
fn a_reconnect_after_a_reload_never_takes_a_newcomers_change_for_its_own() {
    use k2_mpc_base::differential::with_client_draws;
    under_mutant(|| {
        for cap in [0, 1] {
            let mut c = at_cap(config(0), cap);
            c.live_window_events = 4;
            let mut f = fx(&format!("reload-reconnect-{cap}"), c);
            let s = f.s();
            let t = tab(&s, "ada", "laptop");
            let w = tab(&s, "bea", "desk");
            let early = f.type_at_end(&s, w.conn, w.client, "0 ");
            let mut base = early;
            for k in 1..8 {
                base = f.type_at_end(&s, w.conn, w.client, &format!("{k} "));
            }
            // ada wrote nothing and has seen every change: her base is the doc's version
            assert!(
                base - early > 4,
                "control: cap {cap}: `early` is past the window"
            );
            drop(s);
            f.restart();
            let s = f.s();
            // (a) from a base past the window: reload
            let v = tab(&s, "vic", "desk");
            let e = s.events_since(v.conn, early).unwrap_err();
            assert_eq!(
                e.id(),
                "MPC-E112",
                "row: cap {cap}: a base past the window: {e:?}"
            );
            // (b) a newcomer, offered ada's id first
            let held = t.client;
            let n = with_client_draws([held, 9_999], || tab(&s, "cy", "phone"));
            assert!(
                [held, 9_999].contains(&n.client),
                "control: cap {cap}: the draw was forced: {n:?}"
            );
            let first = f.type_at_end(&s, n.conn, n.client, "cy ");
            assert!(s.leave(n.conn).unwrap());
            let back = reclaim(&s, "ada", "laptop", t.lease.unwrap());
            println!(
                "cap {cap}: the newcomer went by {} (ada held {held}); its change {first}; \
                 ada's reclaim: kept {}, prev_ended {:?}",
                n.client, back.kept, back.prev_ended
            );
            assert!(
                !(back.kept && n.client == held),
                "row: cap {cap}: ada took back an id a newcomer had: {back:?}"
            );
            if n.client == held {
                assert!(
                    told_since(&s, back.conn, base).contains(&(held, "cy".to_owned())),
                    "control: cap {cap}: the newcomer's change is told under ada's old id"
                );
                assert!(
                    back.prev_ended.map_or(true, |e| e < first),
                    "row: cap {cap}: ada is told the newcomer's change ({first}) is her own: \
                     {back:?}"
                );
            }
        }
    });
}

/// `OWNER`, through `conn`, erases participant `pid` (pseudonym `erased-1`).
fn erase(s: &Session, conn: ConnId, pid: &str) {
    use k2_mpc_base::session::{PurgeRequest, PurgeScope};
    let scope = PurgeScope::Participant {
        pid: pid.into(),
        pseudonym: "erased-1".into(),
    };
    s.purge(conn, PurgeRequest::new(scope))
        .unwrap_or_else(|e| panic!("control: the erasure of {pid}: {e:?}"));
}

/// As `a_reconnect_after_a_reload_never_takes_a_newcomers_change_for_its_own`, with the owner's
/// erasure of another participant between the newcomer's leave and the reclaim: an erasure reads
/// the writer rows again, and the tab that held the id before the reload is still never told the
/// newcomer's change is its own. Where everybody shares (cap 1) the newcomer's id is a handle,
/// stored nowhere: the session keeps its row through the erasure, so the reclaim finds the id is
/// somebody else's. At no cap the id is a stored writer, never drawn again.
#[test]
fn a_reconnect_after_an_erasure_never_takes_a_newcomers_change_for_its_own() {
    use k2_mpc_base::differential::with_client_draws;
    under_mutant(|| {
        for cap in [0, 1] {
            let mut c = at_cap(config(0), cap);
            c.live_window_events = 4;
            let mut f = fx(&format!("erase-reconnect-{cap}"), c);
            let s = f.s();
            let t = tab(&s, "ada", "laptop");
            let w = tab(&s, "bea", "desk");
            let mut base = f.type_at_end(&s, w.conn, w.client, "0 ");
            for k in 1..3 {
                base = f.type_at_end(&s, w.conn, w.client, &format!("{k} "));
            }
            drop(s);
            f.restart();
            let s = f.s();
            let o = tab(&s, OWNER, "office");
            // the participant the owner erases: she joins and writes
            let eve = tab(&s, "eve", "pad");
            f.type_at_end(&s, eve.conn, eve.client, "eve ");
            // a newcomer, offered ada's id first
            let held = t.client;
            let n = with_client_draws([held, 9_999], || tab(&s, "cy", "phone"));
            assert!(
                [held, 9_999].contains(&n.client),
                "control: cap {cap}: the draw was forced: {n:?}"
            );
            let first = f.type_at_end(&s, n.conn, n.client, "cy ");
            assert!(s.leave(n.conn).unwrap());
            if n.client == held {
                assert!(
                    told_since(&s, o.conn, base).contains(&(held, "cy".to_owned())),
                    "control: cap {cap}: the newcomer's change is told under ada's old id"
                );
            }
            erase(&s, o.conn, "eve");
            let back = reclaim(&s, "ada", "laptop", t.lease.unwrap());
            println!(
                "cap {cap}: the newcomer went by {} (ada held {held}); its change {first}; \
                 after the erasure ada's reclaim: kept {}, prev_ended {:?}",
                n.client, back.kept, back.prev_ended
            );
            assert!(
                !(back.kept && n.client == held),
                "row: cap {cap}: ada took back an id a newcomer had: {back:?}"
            );
            if n.client == held {
                assert!(
                    back.prev_ended.map_or(true, |e| e < first),
                    "row: cap {cap}: after the erasure ada is told the newcomer's change \
                     ({first}) is her own: {back:?}"
                );
            }
        }
    });
}

/// A tab that shares (cap 1) types a change that lands, leaves, and reclaims after the owner
/// erased another participant who shares and wrote: the erasure keeps the handles of the load but
/// the erased person's, so the reclaim is told the version the tab's own lease ended at (at or
/// after its change: its client finds its landed edit), not the version the load began at. And
/// after it nothing in memory names the erased person: no writer row of hers, and not her handle
/// (the control: her row was there before). At no cap the tab's writer is its own, its row
/// stored with its change.
#[test]
fn a_sharing_tab_reclaiming_after_an_erasure_is_told_its_own_lease_end() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("erase-tab-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let o = tab(&s, OWNER, "office");
            let eve = tab(&s, "eve", "pad");
            f.type_at_end(&s, eve.conn, eve.client, "eve ");
            let t = tab(&s, "ada", "laptop");
            let v = f.type_at_end(&s, t.conn, t.client, "ada ");
            assert!(s.leave(t.conn).unwrap());
            // the version ada's lease ended at: the doc's when she left
            let ended = s.read(o.conn).unwrap().version;
            assert!(ended >= v, "control: cap {cap}: {ended} >= {v}");
            assert_eq!(
                (t.shared_writer, eve.shared_writer),
                (cap == 1, cap == 1),
                "control: cap {cap}: ada and eve share where everybody does"
            );
            let rows = s.person_writers_for_tests().unwrap();
            assert!(
                rows.iter()
                    .any(|(c, who, _, _)| who == "eve" && *c == eve.client),
                "control: cap {cap}: eve's row is in memory before the erasure: {rows:?}"
            );
            erase(&s, o.conn, "eve");
            let rows = s.person_writers_for_tests().unwrap();
            assert!(
                !rows.iter().any(|(_, who, _, _)| who == "eve"),
                "row: cap {cap}: no writer row names eve after her erasure: {rows:?}"
            );
            if eve.shared_writer {
                assert!(
                    !rows.iter().any(|(c, _, _, _)| *c == eve.client),
                    "row: cap {cap}: eve's handle went with her: {rows:?}"
                );
            }
            let back = reclaim(&s, "ada", "laptop", t.lease.unwrap());
            println!(
                "cap {cap}: ada's change {v}, her lease ended at {ended}; after the erasure her \
                 reclaim: kept {}, prev_ended {:?}",
                back.kept, back.prev_ended
            );
            assert_eq!(
                back.prev_ended,
                Some(ended),
                "row: cap {cap}: ada is told the version her own lease ended at: {back:?}"
            );
        }
    });
}

/// As `a_sharing_tab_reclaiming_after_an_erasure_is_told_its_own_lease_end`, with the writer rows
/// unreadable when the erasure reads them again after its commit (a purge that has committed
/// finishes): memory's rows stay but the erased person's (`Writers::forget`). So the sharing
/// tab's reclaim is still told the version its own lease ended at, a join is handed no writer or
/// handle a present connection holds, and nothing names the erased person, in memory or in the
/// store. A reset of the rows instead (the plant: memory's rows dropped) tells the reclaim the
/// version the load began at.
#[test]
fn an_erasure_whose_rows_cant_be_read_again_keeps_memorys_but_hers() {
    use k2_mpc_base::differential::with_writers_unread;
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("erase-unread-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let o = tab(&s, OWNER, "office");
            let eve = tab(&s, "eve", "pad");
            f.type_at_end(&s, eve.conn, eve.client, "eve ");
            let t = tab(&s, "ada", "laptop");
            let v = f.type_at_end(&s, t.conn, t.client, "ada ");
            assert!(s.leave(t.conn).unwrap());
            let ended = s.read(o.conn).unwrap().version;
            assert!(ended >= v, "control: cap {cap}: {ended} >= {v}");
            assert_eq!(
                (t.shared_writer, eve.shared_writer),
                (cap == 1, cap == 1),
                "control: cap {cap}: ada and eve share where everybody does"
            );
            with_writers_unread(|| erase(&s, o.conn, "eve"));
            let rows = s.person_writers_for_tests().unwrap();
            assert!(
                !rows.iter().any(|(_, who, _, _)| who == "eve"),
                "row: cap {cap}: no writer row in memory names eve: {rows:?}"
            );
            let back = reclaim(&s, "ada", "laptop", t.lease.unwrap());
            println!(
                "cap {cap}: rows unread after the erasure: ada's change {v}, her lease ended at \
                 {ended}; her reclaim: kept {}, prev_ended {:?}",
                back.kept, back.prev_ended
            );
            assert_eq!(
                back.prev_ended,
                Some(ended),
                "row: cap {cap}: ada is told the version her own lease ended at: {back:?}"
            );
            let fay = tab(&s, "fay", "phone");
            assert!(
                fay.client != o.client && fay.client != back.client,
                "row: cap {cap}: fay is handed nothing a present connection holds: {fay:?}"
            );
            let (store, id) = (f.store(), f.doc_id());
            let stored = store.person_writers(id).unwrap();
            let owners = store.clients_of(id).unwrap();
            assert!(
                !stored.iter().any(|(_, who, _)| who == "eve")
                    && !owners.iter().any(|(_, who)| who == "eve"),
                "row: cap {cap}: the store names eve nowhere: {stored:?} {owners:?}"
            );
        }
    });
}

/// A tab that shared in an earlier load (cap 1: its id a handle, stored nowhere) reclaims after a
/// reload, once somebody else wrote in this load: nobody of this load took its id, and it is told
/// its lease ended at the version the doc was loaded at, exactly (every change of its client's is
/// at or before it; one after it is somebody else's). At no cap its writer is its own, stored, and
/// its reclaim takes it back.
#[test]
fn a_handle_from_an_earlier_load_is_told_the_version_the_doc_was_loaded_at() {
    use k2_mpc_base::differential::with_client_draws;
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("earlier-handle-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let t = tab(&s, "ada", "laptop");
            let mine = f.type_at_end(&s, t.conn, t.client, "ada ");
            drop(s);
            f.restart();
            let s = f.s();
            let w = with_client_draws([9_999], || tab(&s, "bea", "desk"));
            // nobody wrote in this load yet: bea joined at the version the doc was loaded at
            let loaded = w.version;
            assert!(
                w.client != t.client && loaded >= mine,
                "control: cap {cap}: bea has an id of her own, at the loaded version: {w:?}"
            );
            let later = f.type_at_end(&s, w.conn, w.client, "bea ");
            assert!(
                later > loaded,
                "control: cap {cap}: the doc moved on in this load"
            );
            let back = reclaim(&s, "ada", "laptop", t.lease.unwrap());
            println!(
                "cap {cap}: ada's change {mine}, loaded at {loaded}, bea's change {later}; \
                 ada's reclaim: kept {}, prev_ended {:?}",
                back.kept, back.prev_ended
            );
            if cap == 0 {
                assert!(
                    back.kept,
                    "row: cap 0: ada's own writer comes back: {back:?}"
                );
                continue;
            }
            assert!(
                t.shared_writer,
                "control: cap 1: ada shared in the earlier load"
            );
            assert_eq!(
                back.prev_ended,
                Some(loaded),
                "row: cap 1: ada is told her lease ended at the version the doc was loaded at: \
                 {back:?}"
            );
        }
    });
}

/// A person writer's row.
type Row = k2_mpc_base::store::PersonWriterRow;

/// Writer `c`'s row as the session holds it, and as the store does.
fn row_of(f: &Fx, s: &Session, c: ClientId) -> [Option<Row>; 2] {
    let mem = s.person_writers_for_tests().unwrap();
    let stored = f.store().person_writers(f.doc_id()).unwrap();
    [
        mem.iter().find(|r| r.0 == c).map(|r| r.2),
        stored.iter().find(|r| r.0 == c).map(|r| r.2),
    ]
}

/// At a cap of two, ada's tab A writes and leaves (its writer parked, the end in memory only: no
/// change has landed since), and her tab B on another device takes that writer, let go early at
/// the cap. The owner erases eve; then B writes, and A reclaims. A is never told B's change is
/// its own. And B's lease goes on through the erasure: its reclaim once it has left is told the
/// version its own lease ended at (the store's row, which the erasure reads, still names A's
/// lease).
#[test]
fn a_tab_on_a_parked_writer_keeps_its_lease_through_an_erasure() {
    under_mutant(|| {
        let mut f = fx("erase-parked", at_cap(config(0), 2));
        let s = f.s();
        let a = tab(&s, "ada", "laptop");
        let o = tab(&s, OWNER, "office");
        let eve = tab(&s, "eve", "pad");
        f.type_at_end(&s, eve.conn, eve.client, "eve ");
        let va = f.type_at_end(&s, a.conn, a.client, "laptop ");
        assert!(s.leave(a.conn).unwrap());
        let b = tab(&s, "ada", "phone");
        assert!(
            !a.shared_writer && o.shared_writer && !b.shared_writer && b.client == a.client,
            "control: A has a writer of its own, the doc is then full, and B takes A's: {b:?}"
        );
        let (al, bl) = (a.lease.unwrap(), b.lease.unwrap());
        let [mem, stored] = row_of(&f, &s, a.client);
        let (mem, stored) = (mem.unwrap(), stored.unwrap());
        assert!(
            mem.token == bl.token && mem.ended_token == al.token && mem.ended_seq == va,
            "control: in memory B holds the writer, and A's lease ended at {va}: {mem:?}"
        );
        assert!(
            stored.token == al.token && stored.ended_token != al.token,
            "control: the store's row names A's lease, its end not written: {stored:?}"
        );
        erase(&s, o.conn, "eve");
        let vb = f.type_at_end(&s, b.conn, b.client, "phone ");
        let back_a = reclaim(&s, "ada", "laptop", al);
        assert!(s.leave(b.conn).unwrap());
        let ended_b = s.read(o.conn).unwrap().version;
        let back_b = reclaim(&s, "ada", "phone", bl);
        println!(
            "A's change {va}, B's {vb}, B's lease ended at {ended_b}; A's reclaim: kept {}, \
             prev_ended {:?}; B's: kept {}, prev_ended {:?}",
            back_a.kept, back_a.prev_ended, back_b.kept, back_b.prev_ended
        );
        assert!(
            !back_a.kept && back_a.prev_ended.map_or(true, |e| e < vb),
            "row: A is never told B's change ({vb}) is its own: {back_a:?}"
        );
        assert!(
            back_b.kept || back_b.prev_ended == Some(ended_b),
            "row: B is told the version its own lease ended at ({ended_b}): {back_b:?}"
        );
    });
}

/// A tab that wrote before an erasure (its row written, unchanged since) writes again after it,
/// and the process ends before its lease's end is written. The erasure never takes the tab's
/// lease for one that ended: its reclaim after the next load is told the loaded version, after
/// its own last change, never the erasure's. Where everybody shares (cap 1) its handle is kept
/// through the erasure, and the next load tells it the loaded version too.
#[test]
fn a_tab_that_wrote_before_an_erasure_is_told_an_end_after_its_last_change() {
    under_mutant(|| {
        for cap in [0, 1] {
            let mut f = fx(&format!("erase-then-end-{cap}"), at_cap(config(0), cap));
            let s = f.s();
            let o = tab(&s, OWNER, "office");
            let eve = tab(&s, "eve", "pad");
            f.type_at_end(&s, eve.conn, eve.client, "eve ");
            let p = tab(&s, "ada", "laptop");
            let v1 = f.type_at_end(&s, p.conn, p.client, "one ");
            if cap == 0 {
                let [mem, stored] = row_of(&f, &s, p.client);
                assert!(
                    mem.is_some() && mem == stored,
                    "control: cap 0: ada's row is written, unchanged since: {mem:?}"
                );
            }
            erase(&s, o.conn, "eve");
            let last = f.type_at_end(&s, p.conn, p.client, "two ");
            assert!(last > v1, "control: cap {cap}: ada wrote after the erasure");
            let snap = f.snapshot();
            drop(s);
            f.restart_from(snap);
            let s = f.s();
            let back = reclaim(&s, "ada", "laptop", p.lease.unwrap());
            println!(
                "cap {cap}: ada's changes {v1} and {last}; after the erasure and a process end \
                 her reclaim: kept {}, prev_ended {:?}",
                back.kept, back.prev_ended
            );
            assert_eq!(
                back.prev_ended,
                Some(last),
                "row: cap {cap}: ada is told an end after her own last change: {back:?}"
            );
        }
    });
}
