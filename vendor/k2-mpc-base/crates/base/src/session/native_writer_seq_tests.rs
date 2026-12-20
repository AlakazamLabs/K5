//! A reused native writer writes only new seqs (feature `native`): after every path that
//! chooses or reuses a native doc's writer, every `(writer, seq)` the writer then writes is
//! new to the doc, past every seq of that writer the doc ever held.
//!
//! Why rows and not the engine: the native engine refuses a re-emitted `(writer, seq)` with
//! other parents or content only above a peer's stable point (`MPC-E183`
//! `native_equivocation`, `engine/native.rs`); at or below it the change is taken as already
//! known. Nothing in the kit refuses a reused writer's own edit either: the engine places each
//! edit at the writer's next seq in the session's doc. So what must hold is that the kit never
//! lets a writer write from a point behind what the doc held, on any path.
//!
//! **The ledger.** A doc's changes are read from its store's change clocks: every change's
//! writer and its seqs `start..end`, as the engine placed them. A row's known ledger is every
//! span the doc ever held, in every store that held it (a copy's original as it went on) and
//! every change acknowledged before a stop (a killed child's, a group lost). After the path,
//! the writer's next changes must start at or past the end of every known span of that
//! writer. Each row prints the writer and its seqs (`WRITER-SEQS`).
//!
//! Rows, each for a person with no host device key (the store is its device,
//! `store/incarnation.rs`) and an agent (`Config::reuse_agent_clients`), with the paths:
//! - a clean reopen, a clean rewrite, a stateful join after a clean release and after the park;
//! - a kill (`SIGKILL` of a child process, this binary run again, mid-edits: the incarnation's
//!   open mark stays set), then a reopen;
//! - a commit cut short: the commit's sync fails, the disk drops it, and the store reopens on
//!   its durable image;
//! - grouped commits: a group lost in the process (the tick's reload) and in a power loss;
//! - a copy, a move, an older backup restored as a new file and over the store, a backup taken
//!   while open restored after the store went on, the incarnation's rows removed;
//! - a native demotion and promotion, each refused `MPC-E721` before anything changes.
//!
//! A rotation (a copy, a move, a restore, an unclean close) retires every reusable writer, so
//! each person and agent takes one fresh writer after it, under the same name: a row shows
//! the fresh writers and that blame and the owner rows still name the same participants.
//!
//! **Both writer caps** (`Config::writers_max`). Every row runs at cap 0 (no cap: each person and
//! agent has a writer of their own, as above) and at cap 1, where everybody but the import writes
//! under the doc's one shared writer (`live/shared.rs`): a join's `Joined::client` is then its
//! handle, never a writer, so the writer a row checks is the shared one (the session's, and the
//! only writer of the spans the edits added). The ledger holds every writer's spans, owned or not
//! (the shared writer has no owner row). By design, on a native doc the shared writer is the same
//! after a clean reopen and a new one after a kill, a cut-short commit, a copy, a move or a
//! restore; at each path its next seqs must be past every seq it held.
//!
//! Plant (`MPC_BETA_PLANT`), one per run: `no-rotation-on-restore` (a restored store keeps its
//! incarnation and its reusable writers, so they continue the older line) caught at the three
//! restore rows' seq asserts and the name row's fresh-writer assert; `store-file-no-identity` (the
//! store file read with no identity, as on Windows before the kit read file ids there) caught at
//! the three restore rows' cell of an older backup restored over the store, where the open must
//! rotate.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::doc::{ClientId, Edit};
use crate::store::power_loss::PowerLoss;
use crate::store::{CommitDurability, DocKey, DocStore, Rotation, StoreSettings};
use crate::text::diff::Hunk;

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
const ROOT: &str = TextFilePack::ROOT;

struct H {
    now: AtomicU64,
    /// The writers cap of every manager on this host ([`config`]).
    cap: usize,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// A host whose managers have writers cap `cap` (0: none; 1: everybody but the import shares).
fn host(cap: usize) -> Arc<H> {
    Arc::new(H {
        now: AtomicU64::new(1_000_000),
        cap,
    })
}

/// The host's keys, from the doc's id alone, so a copy of the store opens under the same keys.
struct Keys;

impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// The rows' config at writers cap `cap`, set here and never read from the environment.
fn config(cap: usize) -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        reuse_person_writers: true,
        reuse_agent_clients: true,
        writers_max: cap,
        ..Config::default()
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

fn dir(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let d = std::env::temp_dir().join(format!(
        "k2mb-wseq-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d).unwrap()
}

/// Who writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Who {
    /// A person with no host device key: the store is its device (stateless joins).
    Person,
    /// An agent: its writer reused through the session alone.
    Agent,
    /// A person whose host sends a device key (stateless joins).
    Device,
}

fn participant(who: Who) -> Participant {
    match who {
        Who::Person | Who::Device => {
            Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "cli")
        }
        Who::Agent => Participant::new("bot", "Bot", "#0a0a0a", ParticipantKind::Agent, "cli"),
    }
}

fn join(s: &Session, who: Who) -> Joined {
    match who {
        Who::Person => s.join_shared(participant(who), Stay::Held),
        Who::Agent => s.join(participant(who), Stay::Held),
        Who::Device => s.join_with(
            participant(who),
            Stay::Held,
            &JoinOptions::new().device_stateless(b"host device 1"),
        ),
    }
    .unwrap()
}

/// The line `line` appended to `s`'s text by `c`.
fn append(s: &Session, c: ConnId, line: &str) -> std::result::Result<EditResult, SessionError> {
    let at = s.read(c)?.text_by_root[0].1.len();
    s.edit(
        c,
        vec![Edit::Text {
            root: ROOT.into(),
            hunks: vec![Hunk {
                start: at,
                end: at,
                insert: format!("{line}\n"),
            }],
        }],
        None,
    )
}

/// One change's writer and the seqs it took, `start..end`.
type Span = (ClientId, u64, u64);

/// The doc's ledger in `store`: every change's span its change clocks hold, for every writer of
/// the doc, with an owner row or not (the shared writer has none).
fn ledger(store: &DocStore) -> BTreeSet<Span> {
    let Some(id) = store.find(&key()).unwrap() else {
        return BTreeSet::new();
    };
    store
        .clock_rows_for_tests(id)
        .unwrap()
        .into_iter()
        .collect()
}

/// The check: the spans `writer` wrote after the path (in `after`, not in `before`) start at
/// or past the end of every span of `writer` in `known`, so no `(writer, seq)` the doc held is
/// written again. Prints the writer and its seqs; returns the failure, if any.
fn check_new(
    what: &str,
    who: Who,
    writer: ClientId,
    known: &BTreeSet<Span>,
    before: &BTreeSet<Span>,
    after: &BTreeSet<Span>,
) -> Option<String> {
    let wrote: Vec<Span> = after
        .difference(before)
        .filter(|s| s.0 == writer)
        .copied()
        .collect();
    assert!(
        !wrote.is_empty(),
        "control {what} {who:?}: writer {writer} wrote after the path"
    );
    let first = wrote.iter().map(|s| s.1).min().expect("one span");
    let last = wrote.iter().map(|s| s.2).max().expect("one span");
    let held = known.iter().filter(|s| s.0 == writer).map(|s| s.2).max();
    println!(
        "WRITER-SEQS {what} | who={who:?} agent={writer} seqs={first}..{last} known_through={}",
        held.map_or_else(
            || "none (a writer the doc never held)".to_owned(),
            |m| m.to_string()
        )
    );
    match held {
        Some(m) if first < m => Some(format!(
            "{what} ({who:?}): agent {writer} wrote seqs {first}..{last}, the doc held its \
             seqs through {m}"
        )),
        _ => None,
    }
}

/// A store and its manager, at the host's writers cap.
struct Fx {
    store: Arc<DocStore>,
    mgr: SessionManager,
    cap: usize,
}

fn open_at(path: &Path, h: &Arc<H>) -> Fx {
    on(Arc::new(DocStore::open(path).unwrap()), h)
}

fn on(store: Arc<DocStore>, h: &Arc<H>) -> Fx {
    let mgr = SessionManager::new(store.clone(), h.clone(), config(h.cap))
        .with_native_keys(Arc::new(Keys));
    Fx {
        store,
        mgr,
        cap: h.cap,
    }
}

impl Fx {
    /// The native doc, made the first time.
    fn doc(&self) -> Arc<Session> {
        match self.store.find(&key()).unwrap() {
            Some(_) => self.mgr.open(Arc::new(MD), &key(), None).unwrap(),
            None => self
                .mgr
                .open_with(
                    Arc::new(MD),
                    &key(),
                    Some(b"x\n"),
                    &OpenOptions::new().engine(DocEngine::Native),
                )
                .unwrap(),
        }
    }

    /// One session of `who`: joined, `n` edits, left (a stateless end frees the writer), the
    /// doc closed. Returns the writer ([`Fx::writer_of`]).
    fn write(&self, who: Who, n: usize, tag: &str) -> ClientId {
        let s = self.doc();
        let before = ledger(&self.store);
        let j = join(&s, who);
        for i in 0..n {
            append(&s, j.conn, &format!("{tag} {i}")).unwrap();
        }
        let w = self.writer_of(&s, &j, &before, tag);
        s.leave(j.conn).unwrap();
        drop(s);
        self.mgr.close(&key(), "session end").unwrap();
        w
    }

    /// A stateful join of the person (a tab), two edits, then a release (`release`) or a
    /// leave (an unclean end: its writer parked); the doc closed.
    fn write_stateful(&self, release: bool, tag: &str) -> ClientId {
        let s = self.doc();
        let before = ledger(&self.store);
        let j = s.join(participant(Who::Person), Stay::Held).unwrap();
        for i in 0..2 {
            append(&s, j.conn, &format!("{tag} {i}")).unwrap();
        }
        let w = self.writer_of(&s, &j, &before, tag);
        if release {
            s.release(j.conn).unwrap();
        } else {
            s.leave(j.conn).unwrap();
        }
        drop(s);
        self.mgr.close(&key(), "session end").unwrap();
        w
    }

    /// The writer `j`'s edits since `before` went in under. At cap 0 its own, `Joined::client`,
    /// as ever. At cap 1 the doc's shared writer (`Joined::client` is the join's handle): the
    /// session's, the one writer of every span the edits added, owned by nobody, and named by
    /// the store as the doc's shared writer.
    fn writer_of(&self, s: &Session, j: &Joined, before: &BTreeSet<Span>, tag: &str) -> ClientId {
        if self.cap == 0 {
            return j.client;
        }
        let what = format!("cap {}: {tag}", self.cap);
        assert!(j.shared_writer, "control {what}: the join shares");
        let w = s.shared_writer_for_tests().unwrap();
        let added: BTreeSet<ClientId> = ledger(&self.store)
            .difference(before)
            .map(|sp| sp.0)
            .collect();
        let Some(w) = w.filter(|w| added == BTreeSet::from([*w])) else {
            panic!("control {what}: the edits went in under the shared writer {w:?}: {added:?}");
        };
        let id = self.store.find(&key()).unwrap().unwrap();
        let owners = self.store.clients_of(id).unwrap();
        assert!(
            w != j.client && !owners.iter().any(|(c, _)| *c == w),
            "control {what}: the shared writer {w} is nobody's, never the handle {}: {owners:?}",
            j.client
        );
        assert!(
            self.store
                .shared_writers_for_tests(id)
                .unwrap()
                .contains(&w),
            "control {what}: the store names {w} the doc's shared writer"
        );
        w
    }

    fn rotation(&self) -> Option<Rotation> {
        self.store.incarnation().map(|i| i.rotation)
    }

    /// Every session released and the store dropped by its last holder: a clean close.
    fn close(self) {
        self.close_with(false);
    }

    /// [`Fx::close`], or with `abrupt` none: the incarnation's open mark stays set, as after
    /// a stop.
    fn close_with(self, abrupt: bool) {
        self.mgr.release().unwrap();
        drop(self.mgr);
        let store = Arc::try_unwrap(self.store)
            .ok()
            .expect("the row holds the store's last reference");
        if abrupt {
            store.drop_unclean_for_tests();
        } else {
            drop(store);
        }
    }
}

fn union(a: &BTreeSet<Span>, b: &BTreeSet<Span>) -> BTreeSet<Span> {
    a.union(b).copied().collect()
}

/// A clean reopen, a clean rewrite, and the person's stateful joins (after a clean release;
/// after the park): each writer is the one it had (the reuse under test), and its next seqs
/// are past every one the doc held. At cap 1 the writer is the doc's shared one, everybody's:
/// the same after each of these paths (a clean reopen keeps it), and its next seqs are past
/// every one it held.
#[test]
fn writers_after_a_clean_reopen_take_only_new_seqs() {
    for cap in [0, 1] {
        let h = host(cap);
        let d = dir("clean");
        let path = d.join("docs.redb");
        let mut o = open_at(&path, &h);
        let t = o.write(Who::Person, 2, "person");
        let a = o.write(Who::Agent, 2, "agent");
        let mut bad = Vec::new();
        let mut checked = 0;
        for what in [
            "a clean reopen",
            "a clean rewrite",
            "a stateful join after a clean release",
            "a stateful join after the park",
        ] {
            let at = format!("cap {cap}: {what}");
            match what {
                "a clean reopen" => {
                    o.close();
                    o = open_at(&path, &h);
                    assert_eq!(o.rotation(), Some(Rotation::Kept), "control {at}");
                }
                "a clean rewrite" => {
                    o.store.rewrite_file().unwrap();
                }
                "a stateful join after the park" => {
                    // the person's unclean end parks its writer; past the park it is let again
                    let known = ledger(&o.store);
                    let w = o.write_stateful(false, "parked");
                    assert_eq!(w, t, "control {at}: the stateful join took the writer");
                    bad.extend(check_new(
                        &format!("cap {cap}: a stateful join before its park"),
                        Who::Person,
                        w,
                        &known,
                        &known,
                        &ledger(&o.store),
                    ));
                    checked += 1;
                    h.now
                        .fetch_add(config(cap).person_writer_park_ms + 1, Ordering::SeqCst);
                }
                _ => {}
            }
            for who in [Who::Person, Who::Agent] {
                let known = ledger(&o.store);
                let w = if who == Who::Person && what.starts_with("a stateful") {
                    o.write_stateful(true, &at)
                } else {
                    o.write(who, 2, &at)
                };
                let want = if who == Who::Person { t } else { a };
                assert_eq!(w, want, "control {at} {who:?}: the writer was reused");
                bad.extend(check_new(&at, who, w, &known, &known, &ledger(&o.store)));
                checked += 1;
            }
        }
        o.close();
        assert_eq!(checked, 9, "control: cap {cap}: every cell ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}

const CHILD: &str = "K2MB_WSEQ_CHILD";
/// The kill row's child's writers cap.
const CHILD_CAP: &str = "K2MB_WSEQ_CHILD_CAP";

/// The kill row's child: the native doc on `d`'s store at writers cap `cap`, the person and the
/// agent each editing in turn until the parent kills it, each change acknowledged on stdout with
/// its span.
fn kill_child(d: &Path, cap: usize) {
    let h = host(cap);
    let o = open_at(&d.join("docs.redb"), &h);
    let s = o.doc();
    let p = join(&s, Who::Person);
    let a = join(&s, Who::Agent);
    let mut seen = ledger(&o.store);
    println!("WSEQ-CHILD READY {} {}", p.client, a.client);
    for i in 0..1_000_000u64 {
        for c in [p.conn, a.conn] {
            append(&s, c, &format!("k {i}")).unwrap();
            let now = ledger(&o.store);
            for sp in now.difference(&seen) {
                println!("WSEQ-CHILD ACK {} {} {}", sp.0, sp.1, sp.2);
            }
            seen = now;
        }
    }
}

/// A kill: a child process (this binary run again) edits the native doc as the person and the
/// agent until the parent kills it (`SIGKILL`) after 4, 9 and 15 acknowledged changes, so
/// the store's incarnation keeps its open mark. The store reopens (rotated: an unclean close),
/// every acknowledged change is in it, and each writer's next seqs are past every one
/// acknowledged (each writer a fresh one: the rotation retired them). At cap 1 the person and
/// the agent write under the doc's shared writer, in the child and after the kill (by design a
/// new one after it), and its next seqs are past every one acknowledged.
#[test]
fn writers_after_a_kill_take_only_new_seqs() {
    if let Ok(d) = std::env::var(CHILD) {
        let cap = std::env::var(CHILD_CAP).unwrap().parse().unwrap();
        kill_child(Path::new(&d), cap);
        return;
    }
    for cap in [0, 1] {
        let h = host(cap);
        let mut bad = Vec::new();
        let mut kills = 0;
        for after in [4usize, 9, 15] {
            let d = dir("kill");
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "session::native_writer_seq_tests::writers_after_a_kill_take_only_new_seqs",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, &d)
                .env(CHILD_CAP, cap.to_string())
                .stdout(std::process::Stdio::piped())
                .stderr(std::fs::File::create(d.join("child.err")).unwrap())
                .spawn()
                .unwrap();
            let out = BufReader::new(child.stdout.take().unwrap());
            let (mut acked, mut writers) = (BTreeSet::new(), None);
            for line in out.lines() {
                let line = line.unwrap();
                let mut f = match line.find("WSEQ-CHILD ") {
                    Some(at) => line[at + "WSEQ-CHILD ".len()..].split(' '),
                    None => continue,
                };
                let mut num = || f.next().and_then(|v| v.parse::<u64>().ok());
                match line.contains("READY") {
                    true => {
                        let _ = num();
                        writers = Some((num().unwrap(), num().unwrap()));
                    }
                    false => {
                        let _ = num();
                        acked.insert((num().unwrap(), num().unwrap(), num().unwrap()));
                    }
                }
                if acked.len() >= after {
                    break;
                }
            }
            child.kill().unwrap();
            let _ = child.wait();
            assert!(
                acked.len() >= after,
                "control cap {cap}: kill {after}: the child acknowledged changes before its \
                 kill ({acked:?}; its stderr: {})",
                std::fs::read_to_string(d.join("child.err")).unwrap_or_default()
            );
            let (mut person, mut agent) = writers.expect("the child's writers");
            if cap == 1 {
                // the child's joins share: what it printed are handles; its edits' writer is
                // the one of every span it acknowledged
                let by: BTreeSet<ClientId> = acked.iter().map(|s| s.0).collect();
                assert!(
                    by.len() == 1 && !by.contains(&person) && !by.contains(&agent),
                    "control cap {cap}: kill {after}: one shared writer, no handle, wrote the \
                     acknowledged changes: {by:?} (handles {person}, {agent})"
                );
                person = *by.iter().next().unwrap();
                agent = person;
            }
            let o = open_at(&d.join("docs.redb"), &h);
            assert_eq!(
                o.rotation(),
                Some(Rotation::Unclean),
                "control cap {cap}: kill {after}: the open mark stayed set"
            );
            let held = ledger(&o.store);
            assert!(
                acked.is_subset(&held),
                "control cap {cap}: kill {after}: every acknowledged change is in the store"
            );
            for (who, had) in [(Who::Person, person), (Who::Agent, agent)] {
                let what = format!("cap {cap}: a kill after {after} changes, then a reopen");
                let known = union(&acked, &ledger(&o.store));
                let before = ledger(&o.store);
                let w = o.write(who, 2, &what);
                println!(
                    "WRITER-PICK {what} | who={who:?} before={had} after={w} ({})",
                    if w == had { "kept" } else { "rotated" }
                );
                bad.extend(check_new(&what, who, w, &known, &before, &ledger(&o.store)));
            }
            o.close();
            let _ = std::fs::remove_dir_all(&d);
            kills += 1;
        }
        assert_eq!(kills, 3, "control: cap {cap}: every kill ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
    }
}

/// A commit cut short: the person and the agent edit the native doc on a store on the test
/// storage layer (`store/power_loss.rs`, commits that wait for the disk); one more change's
/// sync fails, so the disk drops that commit, and the store reopens on its durable image
/// (rotated: an unclean close). Every acknowledged change is kept, and each writer's next seqs
/// are past every one acknowledged. Four seeds; the failing change is the person's or the
/// agent's in turn. At cap 1 both write under the doc's shared writer, before the cut and after
/// it (by design a new one after it), and its next seqs are past every one acknowledged.
#[test]
fn writers_after_a_commit_cut_short_take_only_new_seqs() {
    for cap in [0, 1] {
        let h = host(cap);
        let d = dir("midcommit");
        let mut bad = Vec::new();
        let mut runs = 0;
        for seed in 0..4u64 {
            let path = d.join(format!("docs-{seed}.redb"));
            let layer = PowerLoss::default();
            let o = on(
                Arc::new(
                    DocStore::open_on_backend_for_tests(
                        layer.clone(),
                        path.clone(),
                        StoreSettings::DEFAULT,
                    )
                    .unwrap(),
                ),
                &h,
            );
            let s = o.doc();
            let p = join(&s, Who::Person);
            let a = join(&s, Who::Agent);
            for i in 0..3 {
                append(&s, p.conn, &format!("p {i}")).unwrap();
                append(&s, a.conn, &format!("a {i}")).unwrap();
            }
            let (mut ph, mut ah) = (p.client, a.client);
            if cap == 1 {
                // their joins share: the writer their edits went in under is the doc's
                let sh = s.shared_writer_for_tests().unwrap();
                let sh = sh.expect("control: cap 1: the doc's shared writer");
                (ph, ah) = (sh, sh);
            }
            let acked = ledger(&o.store);
            layer.fail_next_sync();
            let failing = if seed % 2 == 0 { p.conn } else { a.conn };
            let r = append(&s, failing, "lost");
            assert!(
                r.is_err(),
                "control cap {cap}: seed {seed}: the commit failed at the disk: {r:?}"
            );
            let image = layer.lose_power(seed, false);
            drop(s);
            drop(o);
            let o = on(
                Arc::new(
                    DocStore::open_on_backend_for_tests(
                        PowerLoss::from_image(image),
                        path,
                        StoreSettings::DEFAULT,
                    )
                    .unwrap(),
                ),
                &h,
            );
            assert_eq!(
                o.rotation(),
                Some(Rotation::Unclean),
                "control cap {cap}: seed {seed}: the open mark stayed set"
            );
            assert!(
                acked.is_subset(&ledger(&o.store)),
                "control cap {cap}: seed {seed}: every acknowledged change is kept"
            );
            for (who, had) in [(Who::Person, ph), (Who::Agent, ah)] {
                let what = format!("cap {cap}: a commit cut short (seed {seed})");
                let before = ledger(&o.store);
                let w = o.write(who, 2, &what);
                println!(
                    "WRITER-PICK {what} | who={who:?} before={had} after={w} ({})",
                    if w == had { "kept" } else { "rotated" }
                );
                bad.extend(check_new(
                    &what,
                    who,
                    w,
                    &union(&acked, &before),
                    &before,
                    &ledger(&o.store),
                ));
            }
            drop(o);
            runs += 1;
        }
        assert_eq!(runs, 4, "control: cap {cap}: every seed ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Grouped commits (`store/seq_floor.rs`): the person and the agent make changes grouped at
/// 1,024 changes and 10 s (none durable yet), and the group is lost: in the process (the
/// group's commit fails at the disk and the tick reloads the doc) and in a power loss. The
/// known ledger is the store's as the session read it before the loss, the lost changes in
/// it: each writer's next seqs are past every one of them, the lost ones too. At cap 1 both
/// write under the doc's shared writer; one change lands durably before the group, so the store
/// already remembers that writer when its line goes on in the lost group (a reload that took it
/// back at the durable clock would write the lost seqs again), and its next seqs after the loss
/// are past every one of them.
#[test]
fn writers_after_a_grouped_rollback_take_only_new_seqs() {
    let settings = StoreSettings::DEFAULT
        .with_commit_durability(CommitDurability::grouped(1024, 10_000).unwrap());
    for cap in [0, 1] {
        let h = host(cap);
        let mut bad = Vec::new();
        let mut arms = 0;
        for arm in [
            "a group lost in the process",
            "a group lost in a power loss",
        ] {
            let at = format!("cap {cap}: {arm}");
            let d = dir("grouped");
            let path = d.join("docs.redb");
            let layer = PowerLoss::default();
            let mut o = on(
                Arc::new(
                    DocStore::open_on_backend_for_tests(layer.clone(), path.clone(), settings)
                        .unwrap(),
                ),
                &h,
            );
            let s = o.doc();
            let p = join(&s, Who::Person);
            let a = join(&s, Who::Agent);
            if cap == 1 {
                // the shared writer and the store's row of it, durable before the group
                append(&s, p.conn, "p before").unwrap();
                let sh = s.shared_writer_for_tests().unwrap();
                let id = o.store.find(&key()).unwrap().unwrap();
                assert!(
                    sh.is_some_and(|c| o.store.shared_writers_for_tests(id).unwrap() == [c]),
                    "control {at}: the store remembers the shared writer {sh:?}"
                );
            }
            o.store.flush().unwrap();
            for i in 0..3 {
                append(&s, p.conn, &format!("p {i}")).unwrap();
                append(&s, a.conn, &format!("a {i}")).unwrap();
            }
            assert!(
                o.store.durable_through() < o.store.commits(),
                "control {at}: the changes wait for the disk"
            );
            let known = ledger(&o.store);
            if arm == "a group lost in the process" {
                layer.fail_next_sync();
                assert!(o.mgr.flush().is_err(), "control {at}: the flush failed");
                o.mgr.tick().unwrap();
                assert!(
                    s.read(p.conn).is_err() && s.read(a.conn).is_err(),
                    "control {at}: the connections of the lost changes' writers closed"
                );
                drop(s);
            } else {
                let image = layer.lose_power(0, true);
                drop(s);
                drop(o);
                o = on(
                    Arc::new(
                        DocStore::open_on_backend_for_tests(
                            PowerLoss::from_image(image),
                            path,
                            settings,
                        )
                        .unwrap(),
                    ),
                    &h,
                );
            }
            assert!(
                !known.is_subset(&ledger(&o.store)),
                "control {at}: some of the changes were lost"
            );
            for who in [Who::Person, Who::Agent] {
                let before = ledger(&o.store);
                let w = o.write(who, 2, &format!("{at}: after the loss"));
                bad.extend(check_new(
                    &at,
                    who,
                    w,
                    &union(&known, &before),
                    &before,
                    &ledger(&o.store),
                ));
            }
            drop(o);
            let _ = std::fs::remove_dir_all(&d);
            arms += 1;
        }
        assert_eq!(arms, 2, "control: cap {cap}: every arm ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
    }
}

/// The copy, move and restore cells for `who` (module docs): each writes the doc on a store,
/// does something to the store file, opens the result and writes again. The known ledger is
/// every span the doc held in every store before the last open (the original's as it went on
/// after a backup). At writers cap `cap` (at 1 the writer is the doc's shared one). Returns the
/// cells run and the failures.
fn restore_cells(who: Who, cap: usize) -> (usize, Vec<String>) {
    let h = host(cap);
    let mut bad = Vec::new();
    let mut cells = 0;
    for what in [
        "a copy opened as another file",
        "a move",
        "an older backup restored as a new file",
        "an older backup restored over the store (a new file at its path)",
        "a backup taken while open, restored after the store went on",
        "the incarnation's rows removed",
    ] {
        let at = format!("cap {cap}: {what}");
        let d = dir("restore");
        let path = d.join("docs.redb");
        let backup = d.join("backup.redb");
        let o = open_at(&path, &h);
        let had = o.write(who, 2, "one");
        let (reopen, known) = match what {
            "a copy opened as another file" => {
                let l = ledger(&o.store);
                o.close();
                std::fs::copy(&path, &backup).unwrap();
                (backup.clone(), l)
            }
            "a move" => {
                let l = ledger(&o.store);
                o.close();
                let moved = d.join("moved.redb");
                std::fs::rename(&path, &moved).unwrap();
                (moved, l)
            }
            "an older backup restored as a new file"
            | "an older backup restored over the store (a new file at its path)" => {
                o.close();
                std::fs::copy(&path, &backup).unwrap();
                // the store goes on after the backup
                let o = open_at(&path, &h);
                assert_eq!(
                    o.write(who, 2, "two"),
                    had,
                    "control {at}: the writer went on"
                );
                let l = ledger(&o.store);
                o.close();
                if what.contains("over the store") {
                    // the old file kept aside, so the restored one is a new file
                    std::fs::rename(&path, d.join("old.redb")).unwrap();
                    std::fs::copy(&backup, &path).unwrap();
                    (path.clone(), l)
                } else {
                    (backup.clone(), l)
                }
            }
            "a backup taken while open, restored after the store went on" => {
                std::fs::write(&backup, o.store.file_bytes_for_tests().unwrap()).unwrap();
                assert_eq!(
                    o.write(who, 2, "two"),
                    had,
                    "control {at}: the writer went on"
                );
                let l = ledger(&o.store);
                o.close();
                (backup.clone(), l)
            }
            _ => {
                let l = ledger(&o.store);
                o.close();
                let db = redb::Database::open(&path).unwrap();
                let w = db.begin_write().unwrap();
                {
                    let mut meta = w
                        .open_table(redb::TableDefinition::<&str, u64>::new("meta"))
                        .unwrap();
                    meta.remove("writer_epoch_lo").unwrap();
                    meta.remove("writer_epoch_hi").unwrap();
                }
                w.commit().unwrap();
                drop(db);
                (path.clone(), l)
            }
        };
        let o = open_at(&reopen, &h);
        let r = o.rotation();
        assert!(
            r.is_some_and(|r| r != Rotation::Kept),
            "control {at}: the open rotated: {r:?}"
        );
        let before = ledger(&o.store);
        let w = o.write(who, 2, "next");
        println!(
            "WRITER-PICK {at} | who={who:?} rotation={r:?} before={had} after={w} ({})",
            if w == had { "reused" } else { "fresh" }
        );
        bad.extend(check_new(
            &at,
            who,
            w,
            &union(&known, &before),
            &before,
            &ledger(&o.store),
        ));
        o.close();
        let _ = std::fs::remove_dir_all(&d);
        cells += 1;
    }
    (cells, bad)
}

/// The copy, move and restore cells for a person with no host device key: its writer rotates
/// with the store's incarnation, so its next seqs are new to the doc. Plant
/// `no-rotation-on-restore`: the person continues the older line, caught at the restore cells.
#[test]
fn a_store_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    for cap in [0, 1] {
        let (cells, bad) = restore_cells(Who::Person, cap);
        assert_eq!(cells, 6, "control: cap {cap}: every cell ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
    }
}

/// The copy, move and restore cells for an agent's writer (reused through the session alone).
#[test]
fn an_agent_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    for cap in [0, 1] {
        let (cells, bad) = restore_cells(Who::Agent, cap);
        assert_eq!(cells, 6, "control: cap {cap}: every cell ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
    }
}

/// The copy, move and restore cells for a person whose host sends a device key.
#[test]
fn a_host_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs() {
    for cap in [0, 1] {
        let (cells, bad) = restore_cells(Who::Device, cap);
        assert_eq!(cells, 6, "control: cap {cap}: every cell ran");
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
    }
}

/// A rotation's writers are fresh, under the same names (`store/incarnation.rs`, the
/// retirement in `store/seq_floor.rs`): after an unclean close and after an older backup is
/// restored as a new file, the person (the store its device), the agent and the person on a
/// host's device each take a writer the doc never held, and the doc's authorship still names
/// the same participant: every line of each, before and after, blames to its pid, and each
/// pid owns its old writer and its new one. Plant `no-rotation-on-restore` fails at the
/// fresh-writer assert. At cap 1 all three write under the doc's shared writer: after the
/// rotation one shared writer the doc never held, the same for all three; nobody owns the old
/// one or the new one, and no owned writer is added; blame names each line's participant, read
/// from its change.
#[test]
fn a_rotated_writer_is_fresh_and_keeps_its_name() {
    for cap in [0, 1] {
        rotated_writer_is_fresh(cap);
    }
}

fn rotated_writer_is_fresh(cap: usize) {
    let h = host(cap);
    let all = [Who::Person, Who::Agent, Who::Device];
    let pid = |who: Who| participant(who).pid;
    let mut cells = 0;
    for what in ["an unclean close", "an older backup restored as a new file"] {
        let what = format!("cap {cap}: {what}");
        let d = dir("names");
        let path = d.join("docs.redb");
        let o = open_at(&path, &h);
        let old: Vec<ClientId> = all
            .iter()
            .map(|w| o.write(*w, 1, &format!("{w:?} before")))
            .collect();
        let reopen = if what.ends_with("an unclean close") {
            o.close_with(true);
            path.clone()
        } else {
            o.close();
            let backup = d.join("backup.redb");
            std::fs::copy(&path, &backup).unwrap();
            let o = open_at(&path, &h);
            for w in all {
                o.write(w, 1, &format!("{w:?} went on"));
            }
            o.close();
            backup
        };
        let o = open_at(&reopen, &h);
        let r = o.rotation();
        assert!(
            r.is_some_and(|r| r != Rotation::Kept),
            "control {what}: the open rotated: {r:?}"
        );
        let id = o.store.find(&key()).unwrap().unwrap();
        let owned_before = o.store.clients_of(id).unwrap();
        // the writers the doc held: at cap 1 every writer of its changes, owned or not
        let held: Vec<ClientId> = match cap {
            0 => owned_before.iter().map(|(c, _)| *c).collect(),
            _ => ledger(&o.store).into_iter().map(|s| s.0).collect(),
        };
        let mut new = Vec::new();
        for (i, who) in all.into_iter().enumerate() {
            let w = o.write(who, 1, &format!("{who:?} after"));
            println!(
                "WRITER-NAME {what} | who={who:?} pid={} before={} after={w}",
                pid(who),
                old[i]
            );
            assert!(
                w != old[i] && !held.contains(&w),
                "row {what} ({who:?}): a fresh writer after the rotation: {w} (before {}, the \
                 doc held {held:?})",
                old[i]
            );
            new.push(w);
            let owners = o.store.clients_of(id).unwrap();
            if cap == 0 {
                for c in [old[i], w] {
                    assert!(
                        owners.iter().any(|(oc, op)| *oc == c && *op == pid(who)),
                        "row {what} ({who:?}): writer {c} is owned by {}: {owners:?}",
                        pid(who)
                    );
                }
                continue;
            }
            assert_eq!(
                new[0], w,
                "row {what} ({who:?}): one shared writer for everybody after the rotation"
            );
            assert!(
                owners == owned_before && !owners.iter().any(|(oc, _)| [old[i], w].contains(oc)),
                "row {what} ({who:?}): nobody owns the shared writers {} and {w}, and no owned \
                 writer is added: {owners:?} (before {owned_before:?})",
                old[i]
            );
        }
        let s = o.doc();
        let reader = s
            .join(
                Participant::new("reader", "Reader", "#999999", ParticipantKind::Agent, "cli"),
                Stay::Held,
            )
            .unwrap();
        let blame = s.blame(reader.conn, ROOT, None).unwrap();
        for who in all {
            let mine: Vec<&BlameLine> = blame
                .lines
                .iter()
                .filter(|l| {
                    l.text == format!("{who:?} before 0") || l.text == format!("{who:?} after 0")
                })
                .collect();
            assert_eq!(
                mine.len(),
                2,
                "control {what} ({who:?}): its lines: {blame:?}"
            );
            for l in mine {
                assert_eq!(
                    l.author,
                    pid(who),
                    "row {what} ({who:?}): line {:?} blames to its participant",
                    l.text
                );
            }
        }
        s.leave(reader.conn).unwrap();
        drop(s);
        o.mgr.close(&key(), "measured").unwrap();
        o.close();
        let _ = std::fs::remove_dir_all(&d);
        cells += 1;
    }
    assert_eq!(cells, 2, "control: cap {cap}: every cell ran");
}

/// A native doc's demotion and its promotion are each refused `MPC-E721` `native_no_tier0`
/// before anything changes: the doc's writers stay, and their next seqs are new to the doc. At
/// cap 1 the writer that stays is the doc's shared one, everybody's.
#[test]
fn writers_after_a_refused_native_demote_or_promote_take_only_new_seqs() {
    for cap in [0, 1] {
        let h = host(cap);
        let d = dir("tier0");
        let store = Arc::new(DocStore::open(d.join("docs.redb")).unwrap());
        let hc = h.clone();
        let blobs = crate::blob::BlobStore::open(
            store.clone(),
            d.join("blobs"),
            crate::blob::BlobConfig::default(),
            Arc::new(move || hc.now.load(Ordering::SeqCst)),
        )
        .unwrap();
        let mut o = on(store, &h);
        o.mgr = o.mgr.with_blob_store(Arc::new(blobs));
        let t = o.write(Who::Person, 2, "person");
        let a = o.write(Who::Agent, 2, "agent");
        let mut bad = Vec::new();
        for verb in ["demote", "promote"] {
            let known = ledger(&o.store);
            let e = match verb {
                "demote" => o
                    .mgr
                    .demote_text(Arc::new(MD), Arc::new(AnyFile), &key())
                    .err(),
                _ => o.mgr.promote_blob(Arc::new(MD), &key()).err(),
            };
            assert!(
                matches!(e, Some(SessionError::NativeNoTier0 { verb: v }) if v == verb),
                "row: cap {cap}: a native doc's {verb} is refused: {e:?}"
            );
            assert_eq!(
                ledger(&o.store),
                known,
                "row: cap {cap}: the {verb} changed nothing"
            );
            let what = format!("cap {cap}: a refused native {verb}");
            for (who, had) in [(Who::Person, t), (Who::Agent, a)] {
                let before = ledger(&o.store);
                let w = o.write(who, 2, &what);
                assert_eq!(w, had, "control {what}: the writer reused");
                bad.extend(check_new(
                    &what,
                    who,
                    w,
                    &before,
                    &before,
                    &ledger(&o.store),
                ));
            }
        }
        o.close();
        assert!(
            bad.is_empty(),
            "row: cap {cap}: every writer's next seqs are new to the doc: {bad:#?}"
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// A commit that failed at the disk on a native doc: nothing of it seen, and the next edit under a
/// new writer.
mod failed_commit;
