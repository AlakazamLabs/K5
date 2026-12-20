//! Rows of the sweep of a native doc's leftover generations (`native_sweep.rs`, feature
//! `native`). Each store is one the kit wrote, closed, and given rows of another generation by
//! hand, as a writer stopped between two generations leaves them: a doc's older generation is
//! the one its cut dropped, put back; its next one is the one a cut of a copy of the store made.
//!
//! Plants (`MPC_NATIVE_PLANT`), one per run, each caught at a `row:` assert of the rows that
//! name it, alone in the plants part (`tools/tests/full.sh`):
//! `records-without-a-generation-swept`, `any-generation-swept`, `swept-unchecked`,
//! `current-generation-swept`, `open-sweep-skipped`, `rewrite-sweep-skipped`,
//! `rewrite-carries-leftovers`, `damaged-doc-served`, `delete-keeps-engine-records` and
//! `sweep-not-durable`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::native::{
    under, NativePlant, GEN_BYTES, GEN_COUNT, GEN_MAC, NATIVE_GENS, NATIVE_RECORDS, NO_HEADER,
};
use super::native_sweep::hooks::{Stop, AT_STOP, PIECES, PIECE_BYTES, SEEKS, STOP, STOPPED};
use super::native_sweep::{BLOCKED, LEFTOVERS, NOT_A_LEFTOVER, NO_GENERATION, SWEEP_PIECE_BYTES};
use super::native_tests::{commit_pending, entry_positions, keys, native_meta, text, TmpDir, S};
use super::power_loss::PowerLoss;
use super::*;
use crate::engine::{native_gens_key, EngineDoc, NativeDoc};
use crate::session::{
    AuditEvent, Config, DocEngine, Host, NativeKeysFor, NotReached, OpenOptions, Participant,
    ParticipantKind, PurgeRequest, PurgeScope, Rights, SessionError, SessionManager, Stay,
    TextFilePack,
};

/// What no live doc of a row holds: only leftovers, or text a purge erases.
const GONE: &str = "QZX-7731-only-in-a-left-generation\n";

/// A record row of one doc: its generation, index and bytes.
type Rec = (u64, u64, Vec<u8>);

/// A closed store the kit wrote, holding two native docs: `a`, cut once (its current generation
/// is 1) with a change after the cut, and `b`, never cut; and what a stop would leave of `a`.
struct Made {
    t: TmpDir,
    a: DocId,
    b: DocId,
    /// `a`'s generation 0, every row, as its cut dropped it.
    older: Vec<Rec>,
    /// `a`'s generation 2, every row, as a cut of a copy of this store wrote it.
    next: Vec<Rec>,
    /// What an open must give back.
    kept: Kept,
}

/// Everything a sweep must leave as it was: both docs' generation rows and records, their texts
/// and their versions (every log row's position).
#[derive(Debug, PartialEq, Clone)]
struct Kept {
    gens: Vec<NativeGen>,
    records: Vec<Vec<Rec>>,
    texts: Vec<String>,
    versions: Vec<Vec<u64>>,
}

/// Doc `k` of a [`Made`] (0: `a`, 1: `b`) loaded from `s`, under its own keys.
fn load(s: &Arc<DocStore>, k: u8, id: DocId) -> NativeDoc {
    let (key, secret) = keys(k);
    NativeDoc::from_store(&S, key, secret, s.clone(), id)
        .unwrap_or_else(|e| panic!("row: doc {k} loads: {e:?}"))
}

/// What `s` holds of the docs `ids` ([`Made`]'s `a` and `b`, in that order).
fn kept(s: &Arc<DocStore>, ids: [DocId; 2]) -> Kept {
    let mut out = Kept {
        gens: Vec::new(),
        records: Vec::new(),
        texts: Vec::new(),
        versions: Vec::new(),
    };
    for (k, id) in (0u8..).zip(ids) {
        let g = s.native_gen(&native_gens_key(&keys(k).0), id);
        out.gens.push(g.unwrap().expect("an engine store"));
        out.records.push(s.native_records_for_tests(id).unwrap());
        out.texts.push(load(s, k, id).text("t").unwrap());
        out.versions.push(entry_positions(s, id));
    }
    out
}

fn made(tag: &str) -> Made {
    let t = TmpDir::new(tag);
    let (a, b, older) = {
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let mut ids = Vec::new();
        let mut older = Vec::new();
        for k in 0..2u8 {
            let id = s
                .create(&native_meta(["a.txt", "b.txt"][k as usize]))
                .unwrap();
            let (key, secret) = keys(k);
            let mut d = NativeDoc::new_stored(&S, key, secret, s.clone(), id).unwrap();
            for (c, w) in [(2, "one "), (3, "two "), (2, "three ")] {
                d.edit_as(c, &text(0, 0, w)).unwrap();
                commit_pending(&s, id, &mut d);
            }
            if k == 0 {
                older = s.native_records_for_tests(id).unwrap();
                d.cut().unwrap();
                d.edit_as(3, &text(0, 0, "four ")).unwrap();
                commit_pending(&s, id, &mut d);
            }
            ids.push(id);
        }
        (ids[0], ids[1], older)
    };
    let next = {
        let c = TmpDir::new(&format!("{tag}-next"));
        crate::store::closed_file::copy_closed(&t.db(), &c.db()).unwrap();
        let s = Arc::new(DocStore::open(c.db()).unwrap());
        load(&s, 0, a).cut().unwrap();
        s.native_records_for_tests(a).unwrap()
    };
    let kept = {
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        kept(&s, [a, b])
    };
    assert!(
        older.len() > 2 && older.iter().all(|r| r.0 == 0),
        "control: a's rows of generation 0"
    );
    assert!(
        next.len() > 2 && next.iter().all(|r| r.0 == 2),
        "control: a's rows of generation 2"
    );
    assert_eq!(
        (kept.gens[0].gen, kept.gens[1].gen),
        (1, 0),
        "control: the docs' current generations"
    );
    assert_eq!(kept.texts, ["four three two one ", "three two one "]);
    Made {
        t,
        a,
        b,
        older,
        next,
        kept,
    }
}

/// Insert `rows` of doc `id` into the closed store at `path`, by redb alone.
fn put(path: &Path, id: DocId, rows: &[Rec]) {
    let db = Database::open(path).unwrap();
    let w = db.begin_write().unwrap();
    {
        let mut t = w.open_table(NATIVE_RECORDS).unwrap();
        for (gen, i, b) in rows {
            t.insert((id, *gen, *i), b.as_slice()).unwrap();
        }
    }
    w.commit().unwrap();
}

/// A store's engine records, and its generation rows, each with its doc, in key order.
type Stored = (Vec<(DocId, Rec)>, Vec<(DocId, Vec<u8>)>);

/// Every engine record and generation row of the closed store at `path`, read by redb alone.
fn rows_at(path: &Path) -> Stored {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let records = r.open_table(NATIVE_RECORDS).unwrap();
    let records = records
        .range::<(u64, u64, u64)>(..)
        .unwrap()
        .map(|kv| {
            let (k, v) = kv.unwrap();
            let (doc, gen, i) = k.value();
            (doc, (gen, i, v.value().to_vec()))
        })
        .collect();
    let gens = r.open_table(NATIVE_GENS).unwrap();
    let gens = gens
        .range::<u64>(..)
        .unwrap()
        .map(|kv| {
            let (k, v) = kv.unwrap();
            (k.value(), v.value().to_vec())
        })
        .collect();
    (records, gens)
}

/// A copy of `m`'s closed store, in a directory of its own.
fn copy_of(m: &Made, tag: &str) -> TmpDir {
    let t = TmpDir::new(tag);
    crate::store::closed_file::copy_closed(&m.t.db(), &t.db()).unwrap();
    t
}

/// The closed store at `t` opens, gives back all of `m.kept` and nothing else, and takes an edit
/// and a cut of `a`, whose new generation has the number the leftovers may have had.
fn opens_swept(m: &Made, t: &TmpDir, what: &str) {
    let s = DocStore::open(t.db());
    assert!(
        s.is_ok(),
        "row: {what}: the store opens: {:?}",
        s.as_ref().err()
    );
    let s = Arc::new(s.unwrap());
    for (k, id) in [m.a, m.b].into_iter().enumerate() {
        let all = s.native_records_for_tests(id).unwrap();
        let g = m.kept.gens[k].gen;
        let (own, others): (Vec<Rec>, Vec<Rec>) = all.into_iter().partition(|r| r.0 == g);
        assert!(
            own == m.kept.records[k],
            "row: {what}: doc {k} has every row of its current generation: {} of {}",
            own.len(),
            m.kept.records[k].len()
        );
        assert_eq!(
            others.len(),
            0,
            "row: {what}: no row of another generation is left"
        );
    }
    assert!(
        kept(&s, [m.a, m.b]) == m.kept,
        "row: {what}: both docs' rows, texts and versions are the current generations'"
    );
    let mut d = load(&s, 0, m.a);
    d.edit_as(2, &text(0, 0, "five ")).unwrap();
    commit_pending(&s, m.a, &mut d);
    let cut = d.cut();
    assert!(
        cut.is_ok(),
        "row: {what}: the doc's next generation is written: {:?}",
        cut.err()
    );
    drop(d);
    drop(s);
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    assert_eq!(
        load(&s, 0, m.a).text("t").unwrap(),
        "five four three two one ",
        "row: {what}: and loads"
    );
}

/// Run `f` under each of `plants` (each planted only when `MPC_NATIVE_PLANT` names it).
fn under_each(plants: &[NativePlant], f: impl FnOnce()) {
    match plants {
        [] => f(),
        [p, rest @ ..] => under(*p, || under_each(rest, f)),
    }
}

/// The parts of `rows` a stop may leave: all of them, the first ones (written so far), the last
/// ones (not dropped yet), and some from the middle.
fn parts(rows: &[Rec]) -> Vec<(&'static str, Vec<Rec>)> {
    let n = rows.len();
    vec![
        ("whole", rows.to_vec()),
        ("its first row", rows[..1].to_vec()),
        ("all but its last row", rows[..n - 1].to_vec()),
        ("its last row", rows[n - 1..].to_vec()),
        ("a row from the middle", rows[1..2].to_vec()),
    ]
}

/// A writer stopped while it wrote a doc's next generation, before the switch: the store opens,
/// the doc is its current generation's and the other doc untouched, and the rows are gone.
/// `current-generation-swept` fails at the count of the current generation's own rows,
/// `open-sweep-skipped` at the count of the others, after it.
#[test]
fn a_next_generation_left_before_its_switch_is_swept() {
    under_each(
        &[
            NativePlant::OpenSweepSkipped,
            NativePlant::CurrentGenerationSwept,
        ],
        || {
            let m = made("sweep-next");
            for (k, (what, rows)) in parts(&m.next).into_iter().enumerate() {
                let t = copy_of(&m, &format!("sweep-next-{k}"));
                put(&t.db(), m.a, &rows);
                opens_swept(&m, &t, &format!("the next generation, {what}"));
                println!("SWEEP-ROW next: {what}: {} rows swept", rows.len());
            }
        },
    );
}

/// A writer stopped after a doc's switch, while it dropped the generation the doc left: as
/// above. The generation left needn't be the one just before: with the doc two further on, and
/// with a next one left too, the same.
/// `open-sweep-skipped` and `current-generation-swept` fail as above.
#[test]
fn an_older_generation_left_after_the_switch_is_swept() {
    under_each(
        &[
            NativePlant::OpenSweepSkipped,
            NativePlant::CurrentGenerationSwept,
        ],
        || {
            let m = made("sweep-older");
            for (k, (what, rows)) in parts(&m.older).into_iter().enumerate() {
                let t = copy_of(&m, &format!("sweep-older-{k}"));
                put(&t.db(), m.a, &rows);
                opens_swept(&m, &t, &format!("the older generation, {what}"));
                println!("SWEEP-ROW older: {what}: {} rows swept", rows.len());
            }
            let t = copy_of(&m, "sweep-both");
            put(&t.db(), m.a, &m.older);
            put(&t.db(), m.a, &m.next[..2]);
            opens_swept(&m, &t, "an older and the next generation");
            // two further on: generation 3 the doc's, 0 and 1 left
            let t = copy_of(&m, "sweep-further");
            let want = {
                let s = Arc::new(DocStore::open(t.db()).unwrap());
                let mut d = load(&s, 0, m.a);
                for _ in 0..2 {
                    d.edit_as(2, &text(0, 0, "x")).unwrap();
                    commit_pending(&s, m.a, &mut d);
                    d.cut().unwrap();
                }
                drop(d);
                kept(&s, [m.a, m.b])
            };
            assert_eq!(want.gens[0].gen, 3, "control: the doc is two further on");
            put(&t.db(), m.a, &m.older);
            put(&t.db(), m.a, &m.kept.records[0]);
            let s = Arc::new(DocStore::open(t.db()).expect("row: two older ones: it opens"));
            assert!(
                kept(&s, [m.a, m.b]) == want,
                "row: two older ones: both docs as they were, the leftovers gone"
            );
            println!("SWEEP-ROW older: with a next one; two of them: swept");
        },
    );
}

/// A sweep stopped at any piece, its transaction committed or not, has removed only leftovers,
/// and the next open goes on from there to the same store. Pieces of 300 bytes over leftovers of
/// both docs; every piece is stopped once, before and after its commit, and then a store is
/// opened with every open stopped after one piece until one goes through.
#[test]
fn a_sweep_stopped_at_any_piece_goes_on_at_the_next_open() {
    let m = made("sweep-stop");
    put(&m.t.db(), m.a, &m.older);
    put(&m.t.db(), m.a, &m.next);
    // b, on generation 0, with a next one left: any bytes do, they are never read
    let b_next: Vec<Rec> = (0..5).map(|i| (1, i, vec![i as u8; 100])).collect();
    put(&m.t.db(), m.b, &b_next);
    let left = m.older.len() + m.next.len() + b_next.len();
    let own = m.kept.records.iter().map(Vec::len).sum::<usize>();
    let others = |t: &TmpDir| rows_at(&t.db()).0.len() - own;
    assert_eq!(others(&m.t), left, "control: the leftovers");
    PIECE_BYTES.with(|p| p.set(Some(300)));
    let stopped_at = |t: &TmpDir, stop: Option<(Stop, u64)>| {
        PIECES.with(|p| p.set(0));
        STOP.with(|s| s.set(stop));
        let e = DocStore::open(t.db()).err();
        STOP.with(|s| s.set(None));
        e
    };
    let pieces = {
        let t = copy_of(&m, "sweep-stop-none");
        assert_eq!(stopped_at(&t, None), None, "row: the store opens");
        PIECES.with(std::cell::Cell::get)
    };
    assert!(pieces >= 4, "control: {pieces} pieces");
    let mut stops = 0;
    for n in 1..=pieces {
        let mut after = Vec::new();
        for stop in [Stop::Before, Stop::After] {
            let t = copy_of(&m, &format!("sweep-stop-{n}-{stop:?}"));
            assert_eq!(
                stopped_at(&t, Some((stop, n))),
                Some(StoreError::Corrupt(STOPPED)),
                "control: the open stops at piece {n}, {stop:?} its commit"
            );
            after.push(others(&t));
            let rows = rows_at(&t.db()).0;
            for (k, id) in [m.a, m.b].into_iter().enumerate() {
                let g = m.kept.gens[k].gen;
                let now: Vec<&Rec> = rows
                    .iter()
                    .filter(|(d, r)| *d == id && r.0 == g)
                    .map(|(_, r)| r)
                    .collect();
                assert!(
                    now.iter().copied().eq(m.kept.records[k].iter()),
                    "row: piece {n}, {stop:?}: the current generation is whole"
                );
            }
            opens_swept(
                &m,
                &t,
                &format!("stopped at piece {n}, {stop:?} its commit"),
            );
            stops += 1;
        }
        assert!(
            after[1] < after[0],
            "row: piece {n}: its rows go with its commit, not before ({after:?})"
        );
    }
    let t = copy_of(&m, "sweep-stop-each");
    let mut opens = 1;
    let mut last = left;
    while let Some(e) = stopped_at(&t, Some((Stop::After, 1))) {
        assert_eq!(e, StoreError::Corrupt(STOPPED));
        let now = others(&t);
        assert!(
            now < last,
            "row: each open removes some ({last} then {now})"
        );
        last = now;
        opens += 1;
    }
    assert!(opens >= 4, "row: it took {opens} opens");
    PIECE_BYTES.with(|p| p.set(None));
    opens_swept(&m, &t, "one piece an open");
    println!("SWEEP-STOP pieces={pieces} stops={stops} opens={opens}");
}

/// A power loss right after a piece's commit keeps that piece (it waited for the disk), whatever
/// the disk made of the writes in flight, and the next open on that disk goes on.
/// `sweep-not-durable` (a piece that doesn't wait for the disk) fails at the pieces on the disk.
#[test]
fn a_power_loss_between_two_pieces_keeps_the_first() {
    under(NativePlant::SweepNotDurable, || {
        let m = made("sweep-power");
        put(&m.t.db(), m.a, &m.older);
        put(&m.t.db(), m.a, &m.next);
        let file = crate::store::closed_file::read_closed(&m.t.db()).unwrap();
        let mut losses = 0;
        for seed in 0..8u64 {
            let layer = PowerLoss::from_image(file.clone());
            let image = Arc::new(std::sync::Mutex::new(None));
            let (disk, out) = (layer.clone(), image.clone());
            PIECE_BYTES.with(|p| p.set(Some(300)));
            PIECES.with(|p| p.set(0));
            STOP.with(|s| s.set(Some((Stop::After, 2))));
            AT_STOP.with(|f| {
                f.set(Some(Box::new(move || {
                    *out.lock().unwrap() = Some(disk.lose_power(seed, seed == 0));
                })))
            });
            let e =
                DocStore::open_on_backend_for_tests(layer, m.t.db(), StoreSettings::DEFAULT).err();
            STOP.with(|s| s.set(None));
            PIECE_BYTES.with(|p| p.set(None));
            assert_eq!(e, Some(StoreError::Corrupt(STOPPED)), "control: it stops");
            let image = image.lock().unwrap().take().expect("control: the image");
            let t = TmpDir::new(&format!("sweep-power-{seed}"));
            std::fs::write(t.db(), image).unwrap();
            let left = rows_at(&t.db()).0.len();
            let all =
                m.older.len() + m.next.len() + m.kept.records.iter().map(Vec::len).sum::<usize>();
            assert!(left < all, "row: the pieces committed are on the disk");
            opens_swept(&m, &t, &format!("power lost after two pieces, seed {seed}"));
            losses += 1;
        }
        println!("SWEEP-POWER losses={losses}");
    });
}

/// The sweep's transactions are bounded: 4 MB of leftovers in rows of 100 KiB go in pieces of
/// ten rows, no more than 1 MiB each, and a row larger than a piece goes alone.
#[test]
fn a_sweeps_pieces_are_bounded() {
    let m = made("sweep-bound");
    let rows: Vec<Rec> = (0..40).map(|i| (2, i, vec![7u8; 100 << 10])).collect();
    let of_100_kib = SWEEP_PIECE_BYTES / ((100 << 10) + 24);
    assert_eq!(of_100_kib, 10, "control: the rows a piece holds");
    put(&m.t.db(), m.a, &rows);
    put(&m.t.db(), m.a, &[(2, 40, vec![7u8; 3 << 20])]);
    PIECES.with(|p| p.set(0));
    let s = Arc::new(DocStore::open(m.t.db()).expect("row: it opens"));
    assert_eq!(
        PIECES.with(std::cell::Cell::get),
        5,
        "row: four pieces of ten rows, and the large row's"
    );
    assert!(
        kept(&s, [m.a, m.b]) == m.kept,
        "row: both docs as they were"
    );
}

/// An open a rewrite is owed at (a purge's, or an older kit's sweep) removes the leftovers before
/// it rewrites the file: nothing of what they hold is in the new one.
#[test]
fn an_open_sweeps_before_the_rewrite_it_owes() {
    let m = made("sweep-owed");
    let holds: Vec<Rec> = (0..3)
        .map(|i| (2, i, GONE.repeat(40).into_bytes()))
        .collect();
    put(&m.t.db(), m.a, &holds);
    let db = Database::open(m.t.db()).unwrap();
    let w = db.begin_write().unwrap();
    w.open_table(META)
        .unwrap()
        .insert(REWRITE_PENDING, 1)
        .unwrap();
    w.commit().unwrap();
    drop(db);
    let found = |t: &TmpDir| super::scan_file(&t.db(), &[GONE.as_bytes()]).unwrap().len();
    assert!(
        found(&m.t) > 0,
        "control: the file holds the leftover's text"
    );
    let s = Arc::new(DocStore::open(m.t.db()).expect("row: it opens"));
    assert!(
        kept(&s, [m.a, m.b]) == m.kept,
        "row: both docs as they were"
    );
    drop(s);
    assert_eq!(found(&m.t), 0, "row: the rewritten file holds none of it");
}

// ---- a purge -----------------------------------------------------------------------------------

/// The host: every right, a clock that moves, and the events it was told.
struct H(AtomicU64, std::sync::Mutex<Vec<AuditEvent>>);

impl Default for H {
    fn default() -> Self {
        H(AtomicU64::new(1_000_000), Default::default())
    }
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(10, Ordering::SeqCst)
    }
    fn on_event(&self, ev: &AuditEvent) {
        self.1.lock().unwrap().push(ev.clone());
    }
}

/// The host's keys: each doc's derived from its id.
struct HostKeys;

impl NativeKeysFor for HostKeys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);

fn manager(s: &Arc<DocStore>) -> SessionManager {
    manager_of(s, Arc::new(H::default()))
}

fn manager_of(s: &Arc<DocStore>, host: Arc<H>) -> SessionManager {
    let c = Config {
        native_beta: true,
        ..Config::default()
    };
    SessionManager::new(s.clone(), host, c).with_native_keys(Arc::new(HostKeys))
}

/// A purge that reports the store file rewritten has left nothing of a generation the doc isn't
/// on. A doc holds a line, is cut, and the line is deleted; then the rows of its older
/// generation are put back and its current ones written again as its next (both hold the line),
/// in the open store. The owner's purge of the history runs whole, only the current
/// generation's rows are left, and no byte of the line is in the file.
/// `rewrite-sweep-skipped` fails at the purge's report (the copy refuses the leftovers);
/// `rewrite-carries-leftovers` at the search of the file.
#[test]
fn a_purge_leaves_nothing_of_a_left_generation() {
    under_each(
        &[
            NativePlant::RewriteSweepSkipped,
            NativePlant::RewriteCarriesLeftovers,
        ],
        || {
            let t = TmpDir::new("sweep-purge");
            let s = Arc::new(DocStore::open(t.db()).unwrap());
            let m = manager(&s);
            let key = DocKey {
                space: "ws".into(),
                path: "p.md".into(),
            };
            let own = || Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
            let root = TextFilePack::ROOT;
            let native = OpenOptions::new().engine(DocEngine::Native);
            let sess = m
                .open_with(Arc::new(MD), &key, Some(b"keep\n"), &native)
                .unwrap();
            let c = sess.join(own(), Stay::Held).unwrap().conn;
            sess.replace_text(c, root, &format!("keep\n{GONE}"))
                .unwrap();
            let id = s.find(&key).unwrap().expect("the doc is stored");
            let older = s.native_records_for_tests(id).unwrap();
            drop(sess);
            m.close(&key, "row").unwrap();
            let sess = m.open(Arc::new(MD), &key, None).unwrap();
            let c = sess.join(own(), Stay::Held).unwrap().conn;
            sess.replace_text(c, root, "keep\n").unwrap();
            let now = s.native_records_for_tests(id).unwrap();
            let (was, gen) = (older[0].0, now[0].0);
            assert!(gen > was, "control: the close cut the doc ({was}, {gen})");
            assert!(now.iter().all(|r| r.0 == gen), "control: one generation");
            let next: Vec<Rec> = now.iter().map(|r| (gen + 1, r.1, r.2.clone())).collect();
            for (what, rows) in [("older", &older), ("next", &next)] {
                assert!(
                    rows.iter()
                        .any(|r| r.2.windows(GONE.len()).any(|w| w == GONE.as_bytes())),
                    "control: the {what} generation holds the line"
                );
                let w = s.begin_write(crate::store::KIT).unwrap();
                {
                    let mut t = w.open_table(NATIVE_RECORDS).unwrap();
                    for (g, i, b) in rows {
                        t.insert((id, *g, *i), b.as_slice()).unwrap();
                    }
                }
                w.commit().unwrap();
            }
            let needles = [GONE.as_bytes()];
            assert!(
                !s.scan_for(&needles).unwrap().is_empty(),
                "control: the file holds the line"
            );
            let out = sess
                .purge(c, PurgeRequest::new(PurgeScope::History))
                .expect("row: the purge runs");
            assert!(
                out.rewrite.is_some() && !out.not_reached.contains(&NotReached::StoreFile),
                "row: the purge reports the store file rewritten: {:?}",
                out.not_reached
            );
            assert_eq!(
                s.scan_for(&needles).unwrap().len(),
                0,
                "row: no byte of the line is in the file"
            );
            let after = s.native_records_for_tests(id).unwrap();
            assert!(
                after.iter().all(|r| r.0 == gen),
                "row: only the current generation's rows are left"
            );
            assert_eq!(sess.read(c).unwrap().text_by_root[0].1, "keep\n");
            drop(sess);
            m.release().unwrap();
            drop(m);
            drop(s);
            let s = Arc::new(DocStore::open(t.db()).unwrap());
            let m = manager(&s);
            let sess = m.open(Arc::new(MD), &key, None).unwrap();
            let c = sess.join(own(), Stay::Held).unwrap().conn;
            assert_eq!(
                sess.read(c).unwrap().text_by_root[0].1,
                "keep\n",
                "row: the purged doc opens again"
            );
            drop(sess);
            m.release().unwrap();
            println!(
                "SWEEP-PURGE older={} next={} rows, 0 found in the file",
                older.len(),
                next.len()
            );
        },
    );
}

// red-first: begin
/// The copy refuses a store with a leftover in it even when no sweep ran, with the store left as
/// it was: nothing puts a leftover into a new file.
#[test]
fn a_rewrites_copy_refuses_a_leftover() {
    let m = made("sweep-copy");
    put(&m.t.db(), m.a, &m.next);
    let db = Database::open(m.t.db()).unwrap();
    let r = db.begin_read().unwrap();
    assert_eq!(
        super::native_sweep::check_none_left(&r),
        Err(StoreError::Corrupt(LEFTOVERS)),
        "row: refused"
    );
    assert_eq!(
        super::native_sweep::check_rewritable(&r),
        Ok(()),
        "row: what a rewrite sweeps doesn't stop a purge before it starts"
    );
}

// red-first: end

// ---- damage ------------------------------------------------------------------------------------

/// Three native docs a session made, each cut at its close, and changed since: a healthy one, one
/// given leftovers on both sides, and one to damage, whose text holds [`GONE`]. The store closed.
struct Three {
    t: TmpDir,
    healthy: DocId,
    left: DocId,
    bad: DocId,
    /// The damaged doc's current generation, and its rows.
    gen: u64,
    own: Vec<Rec>,
}

/// The engine records and the generation row of doc `id` in the closed store at `path`.
fn of(path: &Path, id: DocId) -> (Vec<Rec>, Option<Vec<u8>>) {
    let (records, gens) = rows_at(path);
    let records = records.into_iter().filter(|(d, _)| *d == id);
    (
        records.map(|(_, r)| r).collect(),
        gens.into_iter().find(|(d, _)| *d == id).map(|(_, g)| g),
    )
}

/// `rows` as generation `gen`'s.
fn as_gen(rows: &[Rec], gen: u64) -> Vec<Rec> {
    rows.iter().map(|r| (gen, r.1, r.2.clone())).collect()
}

fn at(path: &str) -> DocKey {
    DocKey {
        space: "ws".into(),
        path: path.into(),
    }
}

fn own() -> Participant {
    Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab")
}

/// What doc `path`'s text ends as, its text written first as `text`.
fn write(m: &SessionManager, path: &str, text: &str) {
    let native = OpenOptions::new().engine(DocEngine::Native);
    let s = m
        .open_with(Arc::new(MD), &at(path), Some(b"keep\n"), &native)
        .unwrap();
    let c = s.join(own(), Stay::Held).unwrap().conn;
    s.replace_text(c, TextFilePack::ROOT, text).unwrap();
}

fn three(tag: &str) -> Three {
    let t = TmpDir::new(tag);
    let ids = {
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let m = manager(&s);
        for (path, text) in [
            ("healthy.md", "healthy\n"),
            ("left.md", "left\n"),
            ("bad.md", GONE),
        ] {
            write(&m, path, text);
            m.close(&at(path), "row").unwrap();
            write(&m, path, &format!("more\n{text}"));
        }
        m.release().unwrap();
        ["healthy.md", "left.md", "bad.md"].map(|p| s.find(&at(p)).unwrap().expect("stored"))
    };
    let [healthy, left, bad] = ids;
    let (rows, _) = of(&t.db(), left);
    let gen = rows[0].0;
    assert!(gen >= 1, "control: the closes cut the docs");
    put(&t.db(), left, &as_gen(&rows, gen - 1));
    put(&t.db(), left, &as_gen(&rows, gen + 1));
    let (own, _) = of(&t.db(), bad);
    let gen = own[0].0;
    assert!(own.iter().all(|r| r.0 == gen) && own.len() > 2);
    Three {
        t,
        healthy,
        left,
        bad,
        gen,
        own,
    }
}

/// The closed store at `t` changed by `f` through redb alone.
fn raw(t: &TmpDir, f: impl FnOnce(&redb::WriteTransaction)) {
    let db = Database::open(t.db()).unwrap();
    let w = db.begin_write().unwrap();
    f(&w);
    w.commit().unwrap();
}

/// Remove doc `id`'s generation row.
fn drop_gens_row(t: &TmpDir, id: DocId) {
    raw(t, |w| {
        w.open_table(NATIVE_GENS).unwrap().remove(id).unwrap();
    });
}

/// Doc `id`'s generation row replaced by `row`.
fn put_gens_row(t: &TmpDir, id: DocId, row: &[u8]) {
    raw(t, |w| {
        w.open_table(NATIVE_GENS).unwrap().insert(id, row).unwrap();
    });
}

/// Remove rows `gone` of generation `gen` of doc `id`.
fn drop_rows(t: &TmpDir, id: DocId, gen: u64, gone: &[u64]) {
    raw(t, |w| {
        let mut r = w.open_table(NATIVE_RECORDS).unwrap();
        for i in gone {
            r.remove((id, gen, *i)).unwrap();
        }
    });
}

/// What damage in `f`'s third doc does, whatever it is (`want`, the kit's words for it):
/// - the store opens, and again at the next open; the healthy doc opens, edits, saves and
///   reloads; the doc with leftovers is swept and reads as it was;
/// - the damaged doc is refused, `MPC-E503`, by its session's open and by the store's own load
///   (also with content to make it from: nothing new is started over its rows), and not one of
///   its rows goes or changes;
/// - a rewrite, a purge of another doc and a space key's destruction are refused with nothing
///   changed, the host told which doc is in the way;
/// - deleting the doc clears that, and a purge then leaves none of its text in the file.
fn damage_is_the_docs_own(f: &Three, want: &'static str, what: &str) {
    let damaged = of(&f.t.db(), f.bad);
    let bad = at("bad.md");
    for n in 0..2 {
        let s = DocStore::open(f.t.db());
        assert!(
            s.is_ok(),
            "row: {what}: the store opens (open {n}): {:?}",
            s.as_ref().err()
        );
        let s = Arc::new(s.unwrap());
        assert!(
            s.native_records_for_tests(f.bad).unwrap() == damaged.0,
            "row: {what}: the open leaves every row of the damaged doc (open {n})"
        );
        let rows = s.native_records_for_tests(f.left).unwrap();
        assert!(
            !rows.is_empty() && rows.iter().all(|r| r.0 == rows[0].0),
            "row: {what}: the other doc's leftovers are swept (open {n})"
        );
        let host = Arc::new(H::default());
        let m = manager_of(&s, host.clone());
        for import in [None, Some(b"new\n".as_slice())] {
            let e = m.open(Arc::new(MD), &bad, import).err();
            let Some(e) = e else {
                panic!("row: {what}: the damaged doc is refused, not served");
            };
            assert_eq!(
                e,
                SessionError::Store(StoreError::Corrupt(want)),
                "row: {what}: the damaged doc is refused as the damage it is"
            );
            assert_eq!(e.report().id(), "MPC-E503");
        }
        let any_key = native_gens_key(&[0; 32]);
        assert!(
            s.native_snapshot(&any_key, f.bad).err() == Some(StoreError::Corrupt(want)),
            "row: {what}: the store's own load is refused"
        );
        let read = |path: &str| {
            let d = m.open(Arc::new(MD), &at(path), None).unwrap();
            let c = d.join(own(), Stay::Held).unwrap().conn;
            let text = d.read(c).unwrap().text_by_root[0].1.clone();
            (d, c, text)
        };
        let (d, c, text) = read("healthy.md");
        assert_eq!(text, format!("{}more\nhealthy\n", "again\n".repeat(n)));
        let text = format!("again\n{text}");
        d.replace_text(c, TextFilePack::ROOT, &text).unwrap();
        drop(d);
        m.close(&at("healthy.md"), "row").unwrap();
        let (d, c, back) = read("healthy.md");
        assert_eq!(back, text, "row: {what}: the healthy doc's edit is kept");
        assert_eq!(read("left.md").2, "more\nleft\n", "row: {what}");
        // the file: no rewrite, no purge, no key destroyed, and the doc is named
        let named = RewriteBlocker {
            doc: f.bad,
            key: Some(bad.clone()),
            what: want,
            newer: false,
        };
        assert_eq!(
            s.rewrite_blockers().unwrap(),
            [named],
            "row: {what}: the doc in the way is named"
        );
        let blocked = StoreError::Corrupt(BLOCKED);
        let blobs = crate::blob::BlobStore::open(
            s.clone(),
            f.t.db().with_file_name("blobs"),
            Default::default(),
            Arc::new(|| 1),
        );
        assert_eq!(
            blobs.unwrap().purge_space_key("ws").err(),
            Some(crate::blob::BlobError::Store(blocked.clone())),
            "row: {what}: a space key is not destroyed"
        );
        let before = d.read(c).unwrap().version;
        assert_eq!(
            s.rewrite_file().err(),
            Some(blocked.clone()),
            "row: {what}: a rewrite is refused"
        );
        assert_eq!(
            d.purge(c, PurgeRequest::new(PurgeScope::History)).err(),
            Some(SessionError::Store(blocked)),
            "row: {what}: a purge of another doc is refused"
        );
        assert!(
            host.1.lock().unwrap().contains(&AuditEvent::PurgeBlocked {
                doc: f.bad,
                key: Some(bad.clone()),
                what: want,
                newer: false,
            }),
            "row: {what}: the host is told which doc"
        );
        assert_eq!(d.read(c).unwrap().version, before, "row: {what}: no change");
        drop(d);
        m.release().unwrap();
        drop(m);
        drop(s);
        assert!(
            of(&f.t.db(), f.bad) == damaged,
            "row: {what}: the damaged doc's rows are byte for byte as they were (open {n})"
        );
    }
    let found = || scan_file(&f.t.db(), &[GONE.as_bytes()]).unwrap().len();
    assert!(
        found() > 0,
        "control: the file holds the damaged doc's text"
    );
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let m = manager(&s);
    m.delete_doc(&bad)
        .unwrap_or_else(|e| panic!("row: {what}: the damaged doc is deleted: {e:?}"));
    assert_eq!(
        s.rewrite_blockers().unwrap(),
        [],
        "row: {what}: the delete clears the block"
    );
    let d = m.open(Arc::new(MD), &at("healthy.md"), None).unwrap();
    let c = d.join(own(), Stay::Held).unwrap().conn;
    let out = d
        .purge(c, PurgeRequest::new(PurgeScope::History))
        .unwrap_or_else(|e| panic!("row: {what}: a purge runs after the delete: {e:?}"));
    assert!(
        out.rewrite.is_some() && !out.not_reached.contains(&NotReached::StoreFile),
        "row: {what}: the purge completes: {:?}",
        out.not_reached
    );
    drop(d);
    m.release().unwrap();
    drop(m);
    drop(s);
    assert_eq!(found(), 0, "row: {what}: none of its text is in the file");
    let s = DocStore::open(f.t.db()).expect("row: the store opens after it all");
    assert!(s.native_records_for_tests(f.healthy).unwrap().len() > 1);
    println!("SWEEP-DAMAGE {what}: {want}");
}

/// The plants every damage row names: a damaged doc served, and a delete that leaves the rows in
/// the way.
fn damage_row(swept: &[NativePlant], f: impl FnOnce()) {
    under(NativePlant::DamagedServed, || {
        under(NativePlant::DeleteKeepsRecords, || under_each(swept, f))
    });
}

/// Engine records of a doc with no generation row: which generation is the doc's is nowhere
/// written. Of two generations, and of one.
/// `records-without-a-generation-swept` fails at the damaged doc's rows, `damaged-doc-served` at
/// its refusal, `delete-keeps-engine-records` at the block.
#[test]
fn records_without_a_generation_row_are_the_docs_damage() {
    damage_row(&[NativePlant::UnnamedRecordsSwept], || {
        let f = three("damage-unnamed-two");
        put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
        drop_gens_row(&f.t, f.bad);
        damage_is_the_docs_own(&f, NO_GENERATION, "no generation row, two generations");
        let f = three("damage-unnamed-one");
        drop_gens_row(&f.t, f.bad);
        damage_is_the_docs_own(&f, NO_GENERATION, "no generation row, one generation");
    });
}

/// A generation past the doc's next one is no writer's leftover: the row may have been damaged
/// back to an older number, so the generation it names isn't served either.
/// `any-generation-swept` fails at the damaged doc's rows, and the two others as above.
#[test]
fn a_generation_past_the_next_is_the_docs_damage() {
    damage_row(&[NativePlant::AnyGenerationSwept], || {
        for (k, far) in [2, 3, u64::MAX].into_iter().enumerate() {
            let f = three(&format!("damage-past-{k}"));
            let far = f.gen.saturating_add(far);
            put(&f.t.db(), f.bad, &as_gen(&f.own, far));
            if k == 1 {
                put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
            }
            let what = format!("current {}, rows of {far}", f.gen);
            damage_is_the_docs_own(&f, NOT_A_LEFTOVER, &what);
        }
    });
}

/// Beside other rows the current generation must be all there, as its row counts it: a missing
/// row (one in the middle, the last, the first, every one) or a changed length. The row itself
/// damaged into naming another generation is caught the same way.
/// `swept-unchecked` fails at the damaged doc's rows, and the two others as above.
#[test]
fn a_current_generation_not_whole_is_the_docs_damage() {
    damage_row(&[NativePlant::SweptUnchecked], || {
        let n = three("damage-count").own.len() as u64;
        for (k, (gone, what)) in [
            (vec![1], "a middle row of the current missing"),
            (vec![n - 1], "its last row missing"),
            (vec![0], "its first row missing"),
            ((0..n).collect(), "every one of its rows missing"),
        ]
        .into_iter()
        .enumerate()
        {
            let f = three(&format!("damage-partial-{k}"));
            put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen - 1));
            put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
            drop_rows(&f.t, f.bad, f.gen, &gone);
            damage_is_the_docs_own(&f, GEN_COUNT, what);
        }
        let f = three("damage-longer");
        put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
        let mut longer = f.own[1].clone();
        longer.2.push(0);
        put(&f.t.db(), f.bad, &[longer]);
        damage_is_the_docs_own(&f, GEN_BYTES, "a row of the current longer than it was");
        // the generation is the eight bytes after the row's version
        let f = three("damage-renamed");
        put(&f.t.db(), f.bad, &as_gen(&f.own[..2], f.gen - 1));
        let row = of(&f.t.db(), f.bad).1.expect("control: its row");
        let older = (f.gen - 1).to_le_bytes();
        put_gens_row(&f.t, f.bad, &[&row[..1], &older, &row[9..]].concat());
        damage_is_the_docs_own(&f, GEN_COUNT, "a generation row naming the older one");
    });
}

/// Beside other rows, a generation row that doesn't decode: an older version, or cut short.
/// `damaged-doc-served` and `delete-keeps-engine-records` fail as above.
#[test]
fn a_generation_row_that_doesnt_decode_is_the_docs_damage() {
    damage_row(&[], || {
        for (k, want) in ["native generation version", GEN_MAC]
            .into_iter()
            .enumerate()
        {
            let f = three(&format!("damage-row-{k}"));
            put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
            let row = of(&f.t.db(), f.bad).1.expect("control: its row");
            let new = match k {
                0 => [&[row[0] - 1], &row[1..]].concat(),
                _ => row[..20].to_vec(),
            };
            put_gens_row(&f.t, f.bad, &new);
            let what = ["of an older version", "cut short"][k];
            damage_is_the_docs_own(&f, want, &format!("a generation row {what}"));
        }
    });
}

/// The native bit stays with a damaged doc that has no generation row: with the store's other
/// native docs deleted it still opens, the doc still refused and its rows there, and the bit goes
/// with the doc.
#[test]
fn the_native_bit_stays_while_a_damaged_doc_does() {
    let f = three("damage-bit");
    drop_gens_row(&f.t, f.bad);
    let bit = |s: &DocStore| s.required_features().unwrap() & FEATURE_NATIVE != 0;
    {
        let s = Arc::new(DocStore::open(f.t.db()).expect("row: it opens"));
        let m = manager(&s);
        m.delete_doc(&at("healthy.md")).unwrap();
        m.delete_doc(&at("left.md")).unwrap();
        assert!(bit(&s), "row: the bit stays for the damaged doc's records");
        m.release().unwrap();
    }
    assert!(of(&f.t.db(), f.bad).0 == f.own, "row: its rows are there");
    {
        let s = DocStore::open(f.t.db()).expect("row: the store opens with that doc alone");
        assert_eq!(s.rewrite_blockers().unwrap().len(), 1);
        let s = Arc::new(s);
        let m = manager(&s);
        m.delete_doc(&at("bad.md")).expect("row: it is deleted");
        assert!(!bit(&s), "row: the bit goes with the last engine record");
        s.rewrite_file().expect("row: the store is rewritten");
        m.release().unwrap();
    }
    drop(DocStore::open(f.t.db()).expect("row: and opens"));
}

/// A rewrite the store owes doesn't keep it shut: with a damaged doc in the way the open leaves it
/// owed, and the first open after the doc's delete does it.
#[test]
fn an_owed_rewrite_waits_for_the_damaged_doc_to_go() {
    let f = three("damage-owed");
    drop_gens_row(&f.t, f.bad);
    raw(&f.t, |w| {
        let mut m = w.open_table(META).unwrap();
        m.insert(REWRITE_PENDING, 1).unwrap();
    });
    let owed = |s: &DocStore| {
        let r = s.begin_read().unwrap();
        let m = r.open_table(META).unwrap();
        let mark = m.get(REWRITE_PENDING).unwrap();
        mark.is_some()
    };
    let s = Arc::new(DocStore::open(f.t.db()).expect("row: the store opens"));
    assert!(owed(&s), "row: the rewrite is still owed");
    let m = manager(&s);
    m.delete_doc(&at("bad.md")).unwrap();
    m.release().unwrap();
    drop(m);
    drop(s);
    let s = DocStore::open(f.t.db()).expect("row: it opens");
    assert!(!owed(&s), "row: done at the open after the delete");
    drop(s);
    assert_eq!(scan_file(&f.t.db(), &[GONE.as_bytes()]).unwrap().len(), 0);
}

/// No generation 0 is started over engine records that have no generation row: the store's first
/// write of a doc's engine store refuses them, and so does switching a Yrs doc to the native
/// engine, with every row left as it was.
#[test]
fn nothing_is_started_over_records_without_a_generation() {
    let m = made("damage-over");
    let s = Arc::new(DocStore::open(m.t.db()).unwrap());
    let id = s.create(&native_meta("new.txt")).unwrap();
    let mgr = manager(&s);
    drop(mgr.open(Arc::new(MD), &at("y.md"), Some(b"yrs\n")).unwrap());
    mgr.release().unwrap();
    let y = s.find(&at("y.md")).unwrap().unwrap();
    drop(mgr);
    drop(s);
    for doc in [id, y] {
        put(&m.t.db(), doc, &as_gen(&m.older, 3));
    }
    let s = Arc::new(DocStore::open(m.t.db()).expect("row: it opens"));
    let (key, secret) = keys(5);
    let d = NativeDoc::new_detached(&S, key, secret).unwrap().0;
    let e = s
        .put_native_store(
            &native_gens_key(&key),
            id,
            &[d.header().as_slice()],
            &d.writer_config(),
            0,
            crate::store::KIT,
        )
        .err();
    assert_eq!(e, Some(StoreError::Corrupt(NO_GENERATION)), "row: refused");
    let mgr = manager(&s);
    let opts = crate::session::SwitchOptions::new();
    let e = mgr
        .switch_to_native(Arc::new(MD), &at("y.md"), "own", &opts)
        .err();
    assert_eq!(
        e,
        Some(SessionError::Store(StoreError::Corrupt(NO_GENERATION))),
        "row: the switch is refused"
    );
    for doc in [id, y] {
        assert!(
            s.native_records_for_tests(doc).unwrap() == as_gen(&m.older, 3),
            "row: every row is there"
        );
    }
    mgr.release().unwrap();
}

/// Engine records under an id no doc has: the store opens and serves its docs, the rows stay, and
/// a rewrite is refused naming the id, with no key (there is no doc to delete).
#[test]
fn records_of_no_doc_are_named_by_their_id() {
    let m = made("damage-nobody");
    put(&m.t.db(), 900, &m.next[..1]);
    let s = Arc::new(DocStore::open(m.t.db()).expect("row: it opens"));
    assert!(
        kept(&s, [m.a, m.b]) == m.kept,
        "row: both docs as they were"
    );
    assert_eq!(
        s.rewrite_blockers().unwrap(),
        [RewriteBlocker {
            doc: 900,
            key: None,
            what: NO_GENERATION,
            newer: false,
        }],
    );
    assert_eq!(s.rewrite_file().err(), Some(StoreError::Corrupt(BLOCKED)));
    assert_eq!(s.native_records_for_tests(900).unwrap(), m.next[..1]);
}

/// A doc whose next generation is being written stays open: with rows of it beside the current
/// one, put there after the store opened, a load reads the current generation.
#[test]
fn a_load_beside_a_next_generation_reads_the_current() {
    let m = made("damage-beside");
    let s = Arc::new(DocStore::open(m.t.db()).unwrap());
    let w = s.begin_write(crate::store::KIT).unwrap();
    {
        let mut t = w.open_table(NATIVE_RECORDS).unwrap();
        for (g, i, b) in &m.next[..2] {
            t.insert((m.a, *g, *i), b.as_slice()).unwrap();
        }
    }
    w.commit().unwrap();
    assert_eq!(load(&s, 0, m.a).text("t").unwrap(), m.kept.texts[0]);
}

/// A current generation whose record 0 isn't the engine's header, one generation or several:
/// bytes that aren't a record, another record of the doc's own, record 0 missing, or a generation
/// row with no records left at all.
/// `damaged-doc-served` and `delete-keeps-engine-records` fail as above.
#[test]
fn a_record_0_not_the_header_is_the_docs_damage() {
    damage_row(&[], || {
        for (k, what) in ["not a record", "a later record", "missing", "no records"]
            .into_iter()
            .enumerate()
        {
            for several in [false, true] {
                if several && k > 1 {
                    // beside others a missing row is the count's to find
                    continue;
                }
                let f = three(&format!("damage-header-{k}-{several}"));
                let row = |b: Vec<u8>| put(&f.t.db(), f.bad, &[(f.gen, 0, b)]);
                let len = f.own[0].2.len();
                match k {
                    0 => row(vec![0; len]),
                    1 => row(f.own[1].2.clone()),
                    2 => drop_rows(&f.t, f.bad, f.gen, &[0]),
                    _ => drop_rows(&f.t, f.bad, f.gen, &(0..20).collect::<Vec<_>>()),
                }
                if several {
                    put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
                }
                // (beside others, another length is the byte total's to find)
                let want = if several && k == 1 {
                    GEN_BYTES
                } else {
                    NO_HEADER
                };
                let what = format!("record 0 {what}, several generations: {several}");
                damage_is_the_docs_own(&f, want, &what);
            }
        }
    });
}

/// With one generation there is nothing to sweep, and a doc whose rows aren't what its row says
/// is refused alone, as before: the store opens, the other doc loads, the doc's load is
/// `MPC-E503`, and nothing is removed. When the rows are another generation's, they may be a
/// leftover's, so a rewrite (a purge's) is refused too, before anything changes.
#[test]
fn a_lone_generation_unlike_its_row_is_refused_by_its_doc() {
    let m = made("sweep-lone");
    for (what, rows, rewrites) in [
        ("the next generation's rows alone", m.next.clone(), false),
        ("the older generation's rows alone", m.older.clone(), false),
        (
            "the current's, its last row missing",
            m.kept.records[0][..m.kept.records[0].len() - 1].to_vec(),
            true,
        ),
    ] {
        let t = copy_of(&m, "sweep-lone-one");
        let db = Database::open(t.db()).unwrap();
        let w = db.begin_write().unwrap();
        w.open_table(NATIVE_RECORDS)
            .unwrap()
            .retain_in((m.a, 0, 0)..=(m.a, u64::MAX, u64::MAX), |_, _| false)
            .unwrap();
        w.commit().unwrap();
        drop(db);
        put(&t.db(), m.a, &rows);
        let before = rows_at(&t.db());
        let s = Arc::new(DocStore::open(t.db()).expect("row: the store opens"));
        let e = s.native_snapshot(&native_gens_key(&keys(0).0), m.a).err();
        assert_eq!(
            e,
            Some(StoreError::Corrupt(GEN_COUNT)),
            "row: {what}: the doc's load is refused"
        );
        assert_eq!(load(&s, 1, m.b).text("t").unwrap(), m.kept.texts[1]);
        assert_eq!(
            s.check_rewritable().is_ok(),
            rewrites,
            "row: {what}: whether a purge may start"
        );
        assert_eq!(
            s.rewrite_file().is_ok(),
            rewrites,
            "row: {what}: whether a rewrite runs"
        );
        drop(s);
        assert!(rows_at(&t.db()) == before, "row: {what}: every row is kept");
        println!("SWEEP-LONE {what}: the store opens, the doc refused");
    }
}

// ---- records no doc has ------------------------------------------------------------------------

/// Every nonce row of the closed store at `path`: the nonce and the id it is listed for.
fn nonces_at(path: &Path) -> Vec<(Vec<u8>, DocId)> {
    let db = Database::open(path).unwrap();
    let r = db.begin_read().unwrap();
    let t = r.open_table(super::native::NATIVE_NONCES).unwrap();
    let rows = t.range::<&[u8]>(..).unwrap();
    rows.map(|kv| {
        let (k, v) = kv.unwrap();
        (k.value().to_vec(), v.value())
    })
    .collect()
}

/// [`three`] with the damaged doc gone but for its engine records (its generation row and a next
/// generation beside, a record of its current missing): they are under an id no doc has. The same
/// records, with no generation row, are under ids 900 and 901 too, each with a nonce of its own.
fn three_with_orphans(tag: &str) -> Three {
    let f = three(tag);
    put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
    drop_rows(&f.t, f.bad, f.gen, &[1]);
    let (rows, gens) = of(&f.t.db(), f.bad);
    let s = DocStore::open(f.t.db()).unwrap();
    s.delete_doc(f.bad, 1).unwrap();
    drop(s);
    put(&f.t.db(), f.bad, &rows);
    put_gens_row(&f.t, f.bad, &gens.expect("control: its row"));
    put(&f.t.db(), 900, &f.own);
    put(&f.t.db(), 901, &f.own);
    raw(&f.t, |w| {
        let mut n = w.open_table(super::native::NATIVE_NONCES).unwrap();
        n.insert([90u8; 16].as_slice(), 900).unwrap();
        n.insert([91u8; 16].as_slice(), 901).unwrap();
    });
    f
}

/// A host removes the engine records of one id no doc has: that id's records, generation row and
/// nonce, and not a row of anything else (the next id's records the nearest), durable when the
/// call returns under grouped saves too, with one event of counts. The other ids stay in the way
/// until they are removed as well; then a purge completes and the records' text is nowhere in
/// the file.
#[test]
fn records_no_doc_has_are_removed_one_id_at_a_time() {
    let f = three_with_orphans("orphan-remove");
    let path = f.t.db();
    let grouped = StoreSettings::DEFAULT
        .with_commit_durability(CommitDurability::grouped(1_024, 10_000).unwrap());
    let names = |s: &DocStore| -> Vec<(DocId, bool)> {
        let b = s.rewrite_blockers().unwrap();
        b.iter().map(|b| (b.doc, b.key.is_some())).collect()
    };
    let mut left = vec![(f.bad, false), (900, false), (901, false)];
    for id in [900, f.bad, 901] {
        // (the open sweeps the healthy docs' leftovers)
        drop(DocStore::open(&path).unwrap());
        let (records, gens) = rows_at(&path);
        let nonces = nonces_at(&path);
        let (own, own_gens) = of(&path, id);
        let (gone, events, in_the_way) = {
            let s = Arc::new(DocStore::open_with(&path, grouped).unwrap());
            assert_eq!(names(&s), left, "row: {id}: the ids in the way");
            let host = Arc::new(H::default());
            let m = manager_of(&s, host.clone());
            let gone = m.remove_ownerless_rows(id);
            let gone = gone.unwrap_or_else(|e| panic!("row: {id}: removed: {e:?}"));
            assert_eq!(
                s.durable_through(),
                s.commits(),
                "row: {id}: on the disk when the call returns"
            );
            let events = host.1.lock().unwrap().clone();
            let in_the_way = names(&s);
            m.release().unwrap();
            (gone, events, in_the_way)
        };
        let others = |(d, _): &&(DocId, Rec)| *d != id;
        let (now, now_gens) = rows_at(&path);
        assert!(
            now.iter().eq(records.iter().filter(others)),
            "row: {id}: every other record is where it was"
        );
        assert!(
            now_gens.iter().eq(gens.iter().filter(|(d, _)| *d != id)),
            "row: {id}: every other generation row"
        );
        let kept: Vec<_> = nonces.into_iter().filter(|(_, d)| *d != id).collect();
        assert_eq!(nonces_at(&path), kept, "row: {id}: every other nonce");
        // (its records, and its generation row when it has one)
        let sizes = own
            .iter()
            .map(|r| r.2.len())
            .chain(own_gens.map(|g| g.len()));
        let (rows, bytes) = sizes.fold((0, 0), |n, b| (n.0 + 1, n.1 + b as u64));
        assert_eq!(
            (gone.id, gone.rows, gone.bytes),
            (id, rows, bytes),
            "row: {id}: what it removed"
        );
        let key = None;
        let told = AuditEvent::OwnerlessRowsRemoved {
            id,
            key,
            rows,
            bytes,
        };
        assert_eq!(events, [told], "row: {id}: one event");
        left.retain(|(d, _)| *d != id);
        assert_eq!(in_the_way, left, "row: {id}: not in the way any more");
    }
    let found = || scan_file(&path, &[GONE.as_bytes()]).unwrap().len();
    assert!(found() > 0, "control: freed pages still hold the text");
    let s = Arc::new(DocStore::open(&path).unwrap());
    let m = manager(&s);
    let d = m.open(Arc::new(MD), &at("healthy.md"), None).unwrap();
    let c = d.join(own(), Stay::Held).unwrap().conn;
    let out = d.purge(c, PurgeRequest::new(PurgeScope::History)).unwrap();
    assert!(out.rewrite.is_some(), "row: a purge completes");
    drop(d);
    m.release().unwrap();
    drop(m);
    drop(s);
    assert_eq!(found(), 0, "row: none of the text is in the file");
}

/// The removal is refused, with nothing written, for an id a doc has, also one whose engine store
/// is damaged (it is in the way of a rewrite too: that doc is deleted instead), and for an id
/// nothing is under.
#[test]
fn a_docs_engine_records_are_not_removed() {
    let f = three_with_orphans("orphan-refuse");
    drop(DocStore::open(f.t.db()).unwrap());
    put(&f.t.db(), f.left, &as_gen(&f.own, f.gen + 5));
    let before = (rows_at(&f.t.db()), nonces_at(&f.t.db()));
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let host = Arc::new(H::default());
    let m = manager_of(&s, host.clone());
    for (id, what, names) in [
        (f.left, "a damaged doc's id", "left.md"),
        (f.healthy, "a healthy doc's id", "healthy.md"),
        (12_345, "an id with nothing under it", "no rows"),
    ] {
        let e = m.remove_ownerless_rows(id).err();
        let Some(SessionError::BadEdit(why)) = &e else {
            panic!("row: {what}: refused: {e:?}");
        };
        assert!(why.contains(names), "row: {what}: it says why: {why}");
        assert_eq!(e.unwrap().report().id(), "MPC-E113");
    }
    assert!(host.1.lock().unwrap().is_empty(), "row: no event");
    m.release().unwrap();
    drop(m);
    drop(s);
    assert!(
        (rows_at(&f.t.db()), nonces_at(&f.t.db())) == before,
        "row: every row is where it was"
    );
}

/// A native doc whose own row alone is lost: its engine store is whole, so nothing is in the way
/// of a rewrite, and it is listed with its key and every table it has rows in. The removal takes
/// all of them and its nonces, and the other docs' rows stay.
#[test]
fn a_lost_native_docs_rows_are_listed_and_removed() {
    let f = three("orphan-whole");
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let others = |s: &DocStore| [f.left, f.bad].map(|d| s.tables_holding(d).unwrap());
    let (mut held, kept) = (s.tables_holding(f.healthy).unwrap(), others(&s));
    s.lose_doc_for_tests(f.healthy, false);
    assert_eq!(s.rewrite_blockers().unwrap(), [], "row: not in the way");
    let listed = s.ownerless_rows().unwrap();
    assert_eq!(listed.len(), 1, "row: the lost doc alone: {listed:?}");
    assert_eq!(
        (listed[0].id, &listed[0].key, listed[0].newer),
        (f.healthy, &Some(at("healthy.md")), false),
        "row: the lost doc, with its key"
    );
    let mut tables = listed[0].tables.clone();
    tables.sort_unstable();
    held.retain(|t| !["docs", "paths"].contains(t));
    assert!(held.contains(&"native_records"), "control: {held:?}");
    assert_eq!(tables, held, "row: every table it has rows in");
    let m = manager(&s);
    m.remove_ownerless_rows(f.healthy).unwrap();
    assert!(
        s.tables_holding(f.healthy).unwrap().is_empty(),
        "row: nothing under its id"
    );
    assert_eq!(others(&s), kept, "row: the others' rows");
    m.release().unwrap();
    drop(m);
    drop(s);
    let nonces = nonces_at(&f.t.db());
    assert!(
        !nonces.is_empty() && nonces.iter().all(|(_, d)| *d != f.healthy),
        "row: its nonces went, the others' stay: {nonces:?}"
    );
}

/// A removal stopped before its commit changes nothing, and the next one goes through.
#[test]
fn a_removal_stopped_before_its_commit_changes_nothing() {
    let f = three_with_orphans("orphan-stop");
    drop(DocStore::open(f.t.db()).unwrap());
    let before = (rows_at(&f.t.db()), nonces_at(&f.t.db()));
    {
        let s = Arc::new(DocStore::open(f.t.db()).unwrap());
        let host = Arc::new(H::default());
        let m = manager_of(&s, host.clone());
        ownerless::hooks::STOP.with(|s| s.set(true));
        let e = m.remove_ownerless_rows(900).err();
        assert_eq!(
            e,
            Some(SessionError::Store(StoreError::Corrupt(
                ownerless::hooks::STOPPED
            )))
        );
        assert!(host.1.lock().unwrap().is_empty(), "row: no event");
        m.release().unwrap();
    }
    assert!(
        (rows_at(&f.t.db()), nonces_at(&f.t.db())) == before,
        "row: every row is where it was"
    );
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let m = manager(&s);
    m.remove_ownerless_rows(900)
        .expect("row: the next one runs");
    m.release().unwrap();
}

/// The native bit goes with the last engine record in the store, removed this way too, and not
/// before.
#[test]
fn the_native_bit_goes_with_the_last_records_removed() {
    let f = three_with_orphans("orphan-bit");
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let m = manager(&s);
    m.delete_doc(&at("healthy.md")).unwrap();
    m.delete_doc(&at("left.md")).unwrap();
    for (k, id) in [f.bad, 900, 901].into_iter().enumerate() {
        m.remove_ownerless_rows(id).unwrap();
        let bit = s.required_features().unwrap() & FEATURE_NATIVE != 0;
        assert_eq!(bit, k < 2, "row: after {} of the three", k + 1);
    }
    s.rewrite_file().expect("row: the store is rewritten");
    m.release().unwrap();
    drop(m);
    drop(s);
    drop(DocStore::open(f.t.db()).expect("row: and opens"));
}

// ---- a newer version's -------------------------------------------------------------------------

/// CRC-32C of `b`, as the engine's records end with it.
fn crc32c(b: &[u8]) -> u32 {
    !b.iter().fold(!0u32, |c, b| {
        (0..8).fold(c ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0x82f6_3b78 & (c & 1).wrapping_neg())
        })
    })
}

/// How a newer version's record 0 differs from the header `h` of this build's engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Newer {
    /// A higher format number.
    Format,
    /// A required feature bit this build's engine doesn't know, the header otherwise as it was.
    Feature,
    /// A whole record (its checksum right) this build's engine can't read.
    Layout,
}

fn newer_header(h: &[u8], how: Newer) -> Vec<u8> {
    use kessel_crdt::codec::{encode, Codec, Door as _, RecordBody, Untrusted};
    let limits = kessel_crdt::DEFAULT_LIMITS;
    if how == Newer::Feature {
        let rs = Codec::decode_records(Untrusted(h), &limits).unwrap();
        let mut one = rs.as_slice()[0].clone();
        let RecordBody::Header(b) = &mut one.body else {
            panic!("control: record 0 is the header");
        };
        b.required |= 1 << 62;
        assert_ne!(b.unknown_required(), 0, "control: a bit the engine lacks");
        return encode::record(&one, &limits).unwrap().into_vec();
    }
    let mut b = h[..h.len() - 4].to_vec();
    match how {
        // the number after the four magic bytes
        Newer::Format => b[4] += 1,
        // the kind, after the number, the engine's name and the epoch
        _ => b[11] = 0x7e,
    }
    let crc = crc32c(&b);
    b.extend_from_slice(&crc.to_le_bytes());
    b
}

/// What a doc a newer version wrote is to this build (`f`'s third doc, at `path`): the store
/// opens, its other docs work and are swept; the doc is refused as newer (`MPC-E502`: use the
/// newer build), none of its rows goes or changes, a rewrite and a purge are refused the same
/// way and name it; and nothing the host gets says damage or offers a delete.
fn newer_is_not_damage(f: &Three, what: &str) {
    let rows = of(&f.t.db(), f.bad);
    for n in 0..2 {
        let s = DocStore::open(f.t.db());
        let s = Arc::new(s.unwrap_or_else(|e| panic!("row: {what}: the store opens: {e:?}")));
        let left = s.native_records_for_tests(f.left).unwrap();
        assert!(
            left.iter().all(|r| r.0 == left[0].0),
            "row: {what}: the other doc's leftovers are swept (open {n})"
        );
        let host = Arc::new(H::default());
        let m = manager_of(&s, host.clone());
        let open = m.open(Arc::new(MD), &at("bad.md"), None).err();
        let open = open.unwrap_or_else(|| panic!("row: {what}: the doc is refused"));
        let d = m.open(Arc::new(MD), &at("healthy.md"), None).unwrap();
        let c = d.join(own(), Stay::Held).unwrap().conn;
        let text = format!("{n}\n{}", d.read(c).unwrap().text_by_root[0].1);
        d.replace_text(c, TextFilePack::ROOT, &text).unwrap();
        let purge = d.purge(c, PurgeRequest::new(PurgeScope::History)).err();
        let purge = purge.unwrap_or_else(|| panic!("row: {what}: a purge is refused"));
        let rewrite = SessionError::Store(s.rewrite_file().expect_err("row: a rewrite too"));
        let named = s.rewrite_blockers().unwrap();
        assert_eq!(named.len(), 1, "row: {what}: the doc is named");
        assert_eq!(
            (named[0].doc, &named[0].key, named[0].newer),
            (f.bad, &Some(at("bad.md")), true),
            "row: {what}: the doc is named, as newer"
        );
        let events = host.1.lock().unwrap().clone();
        let told = |e: &AuditEvent| matches!(e, AuditEvent::PurgeBlocked { newer: true, .. });
        assert_eq!(events.iter().filter(|e| told(e)).count(), 1, "row: {what}");
        let mut said = format!("{named:?} {events:?}");
        for e in [&open, &purge, &rewrite] {
            let r = e.report();
            assert_eq!(r.id(), "MPC-E502", "row: {what}: refused as newer: {e:?}");
            said.push_str(&format!(" {e} {r:?} {}", r.next()));
        }
        let said = said.to_lowercase();
        for word in ["delet", "damage", "corrupt"] {
            assert!(!said.contains(word), "row: {what}: {word:?} is in: {said}");
        }
        assert!(said.contains("update"), "row: {what}: it says to update");
        drop(d);
        m.release().unwrap();
    }
    assert!(
        of(&f.t.db(), f.bad) == rows,
        "row: {what}: every row of the doc is as it was"
    );
    println!("SWEEP-NEWER {what}");
}

/// A doc whose record 0 a newer engine wrote (a higher format, a required feature this build's
/// engine lacks, a layout it can't read), alone or beside leftovers, or whose generation row is
/// a newer kit's: refused as newer, never as damage. Nothing else tells an older build: the kit's
/// own format and feature bits don't move with the engine's (`features.rs`).
/// `newer-judged-damaged` fails at the first doc's naming.
#[test]
fn a_doc_a_newer_version_wrote_is_refused_as_newer() {
    under(NativePlant::NewerJudgedDamaged, || {
        for how in [Newer::Format, Newer::Feature, Newer::Layout] {
            for several in [false, true] {
                let f = three(&format!("newer-{how:?}-{several}"));
                let header = newer_header(&f.own[0].2, how);
                if several {
                    put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
                    put(&f.t.db(), f.bad, &[(f.gen + 1, 0, header)]);
                    // the doc on it, its older generation left
                    let row = of(&f.t.db(), f.bad).1.expect("control: its row");
                    let gen = (f.gen + 1).to_le_bytes();
                    let len = f.own[0].2.len() as u64;
                    let now = of(&f.t.db(), f.bad).0;
                    let new = now.iter().find(|r| (r.0, r.1) == (f.gen + 1, 0)).unwrap();
                    let more = new.2.len() as u64 - len;
                    let mut row = [&row[..1], &gen, &row[9..]].concat();
                    // (the byte total, and the cut's, follow the longer header)
                    for at in [17, 41] {
                        let n = u64::from_le_bytes(row[at..at + 8].try_into().unwrap());
                        row[at..at + 8].copy_from_slice(&(n + more).to_le_bytes());
                    }
                    put_gens_row(&f.t, f.bad, &row);
                } else {
                    put(&f.t.db(), f.bad, &[(f.gen, 0, header)]);
                }
                let what = format!("record 0: {how:?}, beside others: {several}");
                newer_is_not_damage(&f, &what);
            }
        }
        for several in [false, true] {
            let f = three(&format!("newer-row-{several}"));
            if several {
                put(&f.t.db(), f.bad, &as_gen(&f.own, f.gen + 1));
            }
            let row = of(&f.t.db(), f.bad).1.expect("control: its row");
            put_gens_row(&f.t, f.bad, &[&[row[0] + 1], &row[1..]].concat());
            newer_is_not_damage(&f, &format!("the generation row, beside others: {several}"));
        }
    });
}

/// Engine records a newer version wrote, under an id no doc has, aren't removed either: refused
/// as newer, every row where it was.
#[test]
fn a_newer_versions_records_are_not_removed() {
    let f = three("newer-orphan");
    let mut rows = f.own.clone();
    rows[0].2 = newer_header(&rows[0].2, Newer::Feature);
    put(&f.t.db(), 900, &rows);
    let before = of(&f.t.db(), 900);
    let s = Arc::new(DocStore::open(f.t.db()).unwrap());
    let host = Arc::new(H::default());
    let m = manager_of(&s, host.clone());
    let e = m.remove_ownerless_rows(900).err();
    let e = e.expect("row: a newer version's records aren't removed");
    assert_eq!(e.report().id(), "MPC-E502", "row: refused as newer: {e:?}");
    assert!(host.1.lock().unwrap().is_empty(), "row: no event");
    m.release().unwrap();
    drop(m);
    drop(s);
    assert!(of(&f.t.db(), 900) == before, "row: every row is there");
}

// ---- no leftovers, read-only, in place ---------------------------------------------------------

// red-first: begin
/// With no leftovers the open's check and sweep write nothing: no transaction, and not a byte of
/// the file. Its cost is one seek per doc and one more, whatever the docs hold.
#[test]
fn a_store_without_leftovers_is_checked_by_seeks_alone() {
    let m = made("sweep-none");
    let before = crate::store::closed_file::read_closed(&m.t.db()).unwrap();
    let db = Database::open(m.t.db()).unwrap();
    PIECES.with(|p| p.set(0));
    SEEKS.with(|n| n.set(0));
    let stamp = super::features::check_stamp(&db).unwrap();
    assert!(stamp.leftovers.is_empty(), "row: no leftovers");
    super::native_sweep::sweep_at_open(&db, &stamp.leftovers).unwrap();
    assert_eq!(
        (
            PIECES.with(std::cell::Cell::get),
            SEEKS.with(std::cell::Cell::get)
        ),
        (0, 3),
        "row: no piece written, three seeks for two docs"
    );
    drop(db);
    assert!(
        crate::store::closed_file::read_closed(&m.t.db()).unwrap() == before,
        "row: the file is unchanged"
    );
}

/// An open that only reads (a format this build reads but doesn't write; none today, so the row
/// calls that open itself) reads the docs' current generations and leaves the leftovers where
/// they are.
#[test]
fn a_read_only_open_leaves_the_leftovers() {
    let m = made("sweep-read-only");
    put(&m.t.db(), m.a, &m.next);
    put(&m.t.db(), m.a, &m.older);
    let before = rows_at(&m.t.db());
    let db = Database::open(m.t.db()).unwrap();
    let stamp = super::features::check_stamp(&db).unwrap();
    assert_eq!(stamp.leftovers.len(), 1, "control: a doc with leftovers");
    PIECES.with(|p| p.set(0));
    let s = DocStore::open_newer(
        db.into(),
        m.t.db(),
        StoreSettings::DEFAULT,
        STORE_FORMAT_READ + 1,
    );
    let s = Arc::new(s.expect("row: it opens"));
    let now = kept(&s, [m.a, m.b]);
    assert_eq!(
        (&now.gens, &now.texts, &now.versions),
        (&m.kept.gens, &m.kept.texts, &m.kept.versions),
        "row: the docs are their current generations'"
    );
    drop(s);
    assert_eq!(PIECES.with(std::cell::Cell::get), 0, "row: nothing swept");
    assert!(
        rows_at(&m.t.db()) == before,
        "row: every row is where it was"
    );
}

// red-first: end

/// The reopen in place after a grouped commit failed at the disk is an open like any other: what
/// was left of a generation under way is gone before the store takes a transaction again.
#[test]
fn a_reopen_in_place_sweeps_too() {
    let m = made("sweep-in-place");
    let layer = PowerLoss::from_image(crate::store::closed_file::read_closed(&m.t.db()).unwrap());
    let grouped =
        StoreSettings::DEFAULT.with_commit_durability(CommitDurability::grouped(32, 100).unwrap());
    let s = DocStore::open_on_backend_for_tests(layer.clone(), m.t.db(), grouped).unwrap();
    let s = Arc::new(s);
    let w = s.begin_write(crate::store::KIT).unwrap();
    {
        let mut t = w.open_table(NATIVE_RECORDS).unwrap();
        for (g, i, b) in &m.next {
            t.insert((m.a, *g, *i), b.as_slice()).unwrap();
        }
    }
    w.commit().unwrap();
    s.flush().unwrap();
    s.begin_write(crate::store::KIT).unwrap().commit().unwrap();
    layer.fail_next_sync();
    assert!(s.flush().is_err(), "control: the commit fails at the disk");
    assert!(
        s.rollback_pending(),
        "control: the store waits to be reopened"
    );
    // stopped in its sweep, the store still waits to be reopened: the sweep is done before any
    // thread can write to it again
    PIECES.with(|p| p.set(0));
    STOP.with(|s| s.set(Some((Stop::After, 1))));
    let e = s.reopen_in_place().err();
    STOP.with(|s| s.set(None));
    assert_eq!(e, Some(StoreError::Corrupt(STOPPED)), "control: it stops");
    assert!(
        s.rollback_pending(),
        "row: the sweep is before the reopen counts"
    );
    assert_eq!(
        s.begin_write(crate::store::KIT).err(),
        Some(StoreError::Recovering)
    );
    PIECES.with(|p| p.set(0));
    s.reopen_in_place().expect("row: the next one goes on");
    let pieces = PIECES.with(std::cell::Cell::get);
    assert_eq!(pieces, 0, "control: the stopped one had swept them");
    assert!(
        kept(&s, [m.a, m.b]) == m.kept,
        "row: both docs as they were, the leftovers gone"
    );
}

/// The open's check timed on many docs (`MPC_SWEEP_DOCS`, default 2,000) of `MPC_SWEEP_RECORDS`
/// records of 1 KiB each (default 50), no leftovers: run alone, on two builds, to compare them.
#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn the_opens_check_on_many_docs() {
    let (docs, records) = (
        crate::differential::runs(
            "MPC_SWEEP_DOCS",
            if crate::differential::small() {
                20
            } else {
                2_000u64
            },
        ),
        crate::differential::runs("MPC_SWEEP_RECORDS", 50u64),
    );
    let t = TmpDir::new("sweep-cost");
    // one real engine store's rows under every id: the check reads no key, only the shapes; each
    // doc's own nonce is the one thing that must differ, so each gets a header of its own
    let grouped = StoreSettings::DEFAULT
        .with_commit_durability(CommitDurability::grouped(64, 1_000).unwrap());
    let s = Arc::new(DocStore::open_with(t.db(), grouped).unwrap());
    for i in 0..docs {
        let id = s.create(&native_meta(&format!("{i}.txt"))).unwrap();
        let (mut key, mut secret) = ([1u8; 32], [2u8; 32]);
        key[..8].copy_from_slice(&i.to_le_bytes());
        secret[..8].copy_from_slice(&i.to_le_bytes());
        let secret = kessel_crdt::admit::StoreSecret::from_bytes(secret);
        let d = NativeDoc::new_detached(&S, key, secret).unwrap().0;
        let header = d.header();
        let body = vec![5u8; 1 << 10];
        let mut rows: Vec<&[u8]> = vec![header.as_slice()];
        rows.extend((0..records).map(|_| body.as_slice()));
        s.put_native_store(
            &native_gens_key(&key),
            id,
            &rows,
            &d.writer_config(),
            0,
            crate::store::KIT,
        )
        .unwrap();
    }
    drop(s);
    let bytes = std::fs::metadata(t.db()).unwrap().len();
    let mut ms: Vec<f64> = Vec::new();
    for _ in 0..30 {
        let db = Database::open(t.db()).unwrap();
        let at = std::time::Instant::now();
        super::features::check_stamp(&db).unwrap();
        ms.push(at.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    println!(
        "SWEEP-COST docs={docs} records={records} file={bytes} check_ms min={:.3} median={:.3} max={:.3}",
        ms[0], ms[15], ms[29]
    );
}
