//! The packed provenance table (`prov_runs.rs`): every lookup answers as a twin store written
//! the old way (a row a run), with both kinds in one store; which changes pack, at the
//! threshold; the feature bit with the first packed row; a rewrite and a delete.

use redb::Value;

use super::history::switch_rows::BlameRows;
use super::history::PROVENANCE;
use super::prov_runs::{NEVER_PACK, PACK_ROW_RUNS, PACK_RUNS_OVER, PROVENANCE_RUNS};
use super::tests::{meta, TmpDir};
use super::*;
use super::{NewChange, ProvRow, RevertRecord};

const Y: u64 = u32::MAX as u64;

/// A change of kind undo whose provenance rows are `runs`.
fn change(runs: Vec<ProvRow>) -> (LogEntry, NewChange) {
    let entry = LogEntry {
        author: "a".into(),
        client: 1,
        at_ms: 5,
        via: "cli".into(),
        body: EntryBody::Yrs(vec![1]),
        on_behalf_of: None,
    };
    let change = NewChange {
        info: ChangeInfo::new(ChangeKind::Undo, "a", "cli", 5),
        record: RevertRecord {
            author: "a".into(),
            on_behalf_of: None,
            at_ms: 5,
            roots: Vec::new(),
            elems: Vec::new(),
        },
        span: None,
        provenance: runs,
        authored: None,
        row_marks: Vec::new(),
        col_remap: false,
        note_rows: Vec::new(),
        step_windows: Vec::new(),
        blob_refs: Default::default(),
    };
    (entry, change)
}

fn commit(s: &DocStore, id: DocId, runs: Vec<ProvRow>) {
    let (e, c) = change(runs);
    s.commit_changes(id, &[e], &[c], &[]).unwrap();
}

/// The store's required-features word.
fn word(s: &DocStore) -> u64 {
    let r = s.begin_read().unwrap();
    let Ok(m) = r.open_table(META) else {
        return 0;
    };
    let w = m.get(super::features::REQUIRED_FEATURES).unwrap();
    w.map_or(0, |v| v.value())
}

/// How many rows doc `id` has in the old table.
fn old_rows(s: &DocStore, id: DocId) -> usize {
    let r = s.begin_read().unwrap();
    let t = r.open_table(PROVENANCE).unwrap();
    t.range((id, 0, 0)..=(id, u64::MAX, u64::MAX))
        .unwrap()
        .count()
}

/// A small seeded generator (the test's own: its histories are the same on every machine).
struct Gen(u64);

impl Gen {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

const CLIENTS: [u64; 3] = [11, 12, 13];

/// One seeded history: changes putting back runs of the three clients, each change for each
/// client 0 to 1,500 runs (the threshold's neighbours often), in clock order, some adjacent,
/// some with gaps, roots anywhere. Returns each change's runs and each client's last clock.
fn history(seed: u64) -> (Vec<Vec<ProvRow>>, [u64; 3]) {
    let mut g = Gen(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut clock = [0u64; 3];
    let mut out = Vec::new();
    for _ in 0..12 {
        let mut runs = Vec::new();
        for (k, &client) in CLIENTS.iter().enumerate() {
            let sizes = [
                0,
                1,
                7,
                300,
                PACK_RUNS_OVER - 1,
                PACK_RUNS_OVER,
                PACK_RUNS_OVER + 1,
                900,
            ];
            let n = sizes[g.below(sizes.len() as u64) as usize];
            for _ in 0..n {
                let start = clock[k] + [0, 0, 1, 3][g.below(4) as usize];
                let end = start + 1 + g.below(4);
                let root = (
                    CLIENTS[g.below(3) as usize] + g.below(2) * 80,
                    g.below(10_000),
                );
                runs.push(ProvRow {
                    client,
                    start,
                    end,
                    root,
                });
                clock[k] = end;
            }
        }
        // the change's runs in no particular client order (the write packs per client)
        if g.below(2) == 0 {
            runs.reverse();
        }
        out.push(runs);
    }
    (out, clock)
}

/// Every lookup of `a` (packed) is `b`'s (rows): each client's whole range, every point, and
/// ranges at random, in one read each; and blame's whole read, from the store and from its
/// tables' own bytes.
fn same_reads(a: &DocStore, b: &DocStore, id: (DocId, DocId), clock: [u64; 3], seed: u64) -> u64 {
    let mut g = Gen(seed | 1);
    let mut asked = Vec::new();
    for (k, &client) in CLIENTS.iter().enumerate() {
        let top = clock[k] + 3;
        asked.push((client, 0, top));
        for at in (0..top).step_by(3) {
            asked.push((client, at, at + 1));
        }
        for _ in 0..400 {
            let from = g.below(top + 1);
            asked.push((client, from, from + g.below(top + 2 - from)));
        }
    }
    asked.push((99, 0, 9));
    let got = a.provenance_rows(id.0, &asked, Y).unwrap();
    let want = b.provenance_rows(id.1, &asked, Y).unwrap();
    for ((q, x), y) in asked.iter().zip(&got).zip(&want) {
        assert_eq!(x, y, "row: lookup {q:?}: packed {x:?}, rows {y:?}");
    }
    let (ra, rb) = (
        a.blame_rows(id.0, Y).unwrap(),
        b.blame_rows(id.1, Y).unwrap(),
    );
    assert_eq!(ra.prov, rb.prov, "row: blame's provenance");
    // the same rows decoded from their tables' own bytes (a switch's parked rows)
    let bytes = |k: (u64, u64, u64)| {
        let b = <(u64, u64, u64) as Value>::as_bytes(&k);
        let s: &[u8] = b.as_ref();
        s.to_vec()
    };
    let r = a.begin_read().unwrap();
    let mut raw: Vec<(&str, Vec<u8>, Vec<u8>)> = Vec::new();
    for (t, name) in [
        (PROVENANCE, "provenance"),
        (PROVENANCE_RUNS, "provenance_runs"),
    ] {
        let Ok(t) = r.open_table(t) else { continue };
        for kv in t.range((id.0, 0, 0)..=(id.0, u64::MAX, u64::MAX)).unwrap() {
            let (k, v) = kv.unwrap();
            raw.push((name, bytes(k.value()), v.value().to_vec()));
        }
    }
    drop(r);
    let decoded = BlameRows::from_table_rows(
        id.0,
        Y,
        raw.iter().map(|(t, k, v)| (*t, k.as_slice(), v.as_slice())),
    )
    .unwrap();
    assert_eq!(decoded.prov, ra.prov, "row: the rows from their own bytes");
    got.iter().filter(|x| !x.is_empty()).count() as u64
}

/// The oracle: seeded histories written to a store that packs and to a twin that writes a row a
/// run (`NEVER_PACK`); every lookup answers alike, before and after a rewrite of the packed
/// store, and its delete leaves no packed row. Controls: the packed store holds both kinds,
/// with the bit; the twin neither the table nor the bit; lookups found rows.
#[test]
fn packed_runs_read_as_rows() {
    let mut found = 0;
    for seed in 0..6 {
        let (changes, clock) = history(seed);
        let (da, db) = (TmpDir::new("prov-packed"), TmpDir::new("prov-rows"));
        let (a, b) = (
            DocStore::open(da.db()).unwrap(),
            DocStore::open(db.db()).unwrap(),
        );
        let (ia, ib) = (
            a.create(&meta("p.md")).unwrap(),
            b.create(&meta("p.md")).unwrap(),
        );
        for runs in changes {
            commit(&a, ia, runs.clone());
            NEVER_PACK.with(|n| n.set(true));
            commit(&b, ib, runs);
            NEVER_PACK.with(|n| n.set(false));
        }
        let packed = a.packed_provenance_rows_for_tests(ia).unwrap();
        assert!(
            packed > 0 && old_rows(&a, ia) > 0,
            "control: seed {seed}: the packed store holds both kinds ({packed} packed rows)"
        );
        assert_ne!(
            word(&a) & FEATURE_PACKED_PROVENANCE,
            0,
            "row: the bit, with them"
        );
        assert_eq!(b.packed_provenance_rows_for_tests(ib).unwrap(), 0);
        assert_eq!(
            word(&b) & FEATURE_PACKED_PROVENANCE,
            0,
            "control: the twin's word"
        );
        found += same_reads(&a, &b, (ia, ib), clock, seed);
        a.rewrite_file().unwrap();
        assert_eq!(
            a.packed_provenance_rows_for_tests(ia).unwrap(),
            packed,
            "row: rewritten"
        );
        assert_ne!(
            word(&a) & FEATURE_PACKED_PROVENANCE,
            0,
            "row: the bit, rewritten"
        );
        found += same_reads(&a, &b, (ia, ib), clock, seed + 100);
        assert!(a.tables_holding(ia).unwrap().contains(&"provenance_runs"));
        a.delete_doc(ia, 100).unwrap();
        assert!(
            a.tables_holding(ia).unwrap().is_empty(),
            "row: a delete erases them"
        );
    }
    println!("PROV-PACKED: 6 seeds, {found} lookups that found rows, every one as the twin's");
    assert!(found > 1_000, "control: lookups found rows ({found})");
}

/// The threshold: a change putting back 511 or 512 runs of one client writes them a row each,
/// the store's word unchanged; 513 packs them, `PACK_ROW_RUNS` to a row, and stamps the bit.
/// Another client's few runs in the same change stay rows.
#[test]
fn a_change_packs_past_512_runs_of_one_client() {
    assert_eq!(PACK_RUNS_OVER, 512);
    for n in [511usize, 512, 513] {
        let d = TmpDir::new("prov-threshold");
        let s = DocStore::open(d.db()).unwrap();
        let id = s.create(&meta("p.md")).unwrap();
        let mut runs: Vec<ProvRow> = (0..n as u64)
            .map(|k| ProvRow {
                client: 5,
                start: 2 * k,
                end: 2 * k + 1,
                root: (9, k),
            })
            .collect();
        runs.extend((0..3).map(|k| ProvRow {
            client: 6,
            start: k,
            end: k + 1,
            root: (9, 100 + k),
        }));
        commit(&s, id, runs);
        let packs = n > PACK_RUNS_OVER;
        let (packed, old) = (
            s.packed_provenance_rows_for_tests(id).unwrap(),
            old_rows(&s, id),
        );
        println!("PROV-THRESHOLD {n} runs: {packed} packed rows, {old} rows");
        let want_packed = if packs { n.div_ceil(PACK_ROW_RUNS) } else { 0 };
        assert_eq!(packed, want_packed, "row: {n} runs: packed rows");
        assert_eq!(old, if packs { 3 } else { n + 3 }, "row: {n} runs: rows");
        assert_eq!(
            word(&s) & FEATURE_PACKED_PROVENANCE != 0,
            packs,
            "row: {n} runs: the bit"
        );
        let all = s
            .provenance_rows(id, &[(5, 0, 2 * n as u64), (6, 0, 9)], Y)
            .unwrap();
        assert_eq!(
            (all[0].len(), all[1].len()),
            (n, 3),
            "row: {n} runs: all read back"
        );
    }
}

/// A packed row that can't be used is passed over, as a `provenance` row that doesn't decode is:
/// one that doesn't decode, and one whose value names another key than its own (runs of another
/// client, another first clock). Never half-used: every lookup answers as a twin store where that
/// row was never written (its elements are their own roots), the read counts it, and the doc's
/// provenance is lost from then on. A run past the engine's clocks is still refused. The plant
/// `packed-row-key-unchecked` (a row read whatever key it is under) fails at "answers as the twin".
#[test]
fn a_packed_row_that_cant_be_used_is_passed_over() {
    let runs: Vec<ProvRow> = (0..600u64)
        .map(|k| ProvRow {
            client: 5,
            start: 2 * k,
            end: 2 * k + 1,
            root: (9, k),
        })
        .collect();
    // another client's runs from clock 512: a value of a row of (6, 512), not (5, 512)
    let other: Vec<ProvRow> = (0..PACK_ROW_RUNS as u64)
        .map(|k| ProvRow {
            client: 6,
            start: 512 + 2 * k,
            end: 513 + 2 * k,
            root: (8, k),
        })
        .collect();
    let asks = [
        (5, 0, 1_200),
        (5, 600, 700),
        (5, 512, 513),
        (5, 1_100, 1_200),
    ];
    for (kind, value) in [
        ("undecodable", vec![0xffu8; 3]),
        ("another key's", super::prov_runs::enc_runs(&other)),
    ] {
        let store = |name: &str| {
            let d = TmpDir::new(name);
            let s = DocStore::open(d.db()).unwrap();
            let id = s.create(&meta("p.md")).unwrap();
            commit(&s, id, runs.clone());
            (d, s, id)
        };
        // the damaged store, and its twin without the second packed row (runs 256 to 511, first
        // clock 512)
        let (_da, a, ia) = store("prov-unread");
        let (_db, b, ib) = store("prov-unread-twin");
        let (all, unread) = a.provenance_rows_read(ia, &asks, Y).unwrap();
        assert_eq!(
            (all[0].len(), unread, a.provenance_lost(ia).unwrap()),
            (600, 0, false),
            "control: {kind}: every run read"
        );
        for (s, id, v) in [(&a, ia, Some(&value)), (&b, ib, None)] {
            let w = s.begin_write(crate::store::KIT).unwrap();
            let mut t = w.open_table(PROVENANCE_RUNS).unwrap();
            assert!(t.get((id, 5, 512)).unwrap().is_some(), "control: the row");
            match v {
                Some(v) => drop(t.insert((id, 5, 512), v.as_slice()).unwrap()),
                None => drop(t.remove((id, 5, 512)).unwrap()),
            }
            drop(t);
            w.commit().unwrap();
        }
        let (got, unread) = a.provenance_rows_read(ia, &asks, Y).unwrap();
        let (twin, twin_unread) = b.provenance_rows_read(ib, &asks, Y).unwrap();
        let rows = |x: &Vec<Vec<ProvRow>>| x.iter().map(Vec::len).collect::<Vec<_>>();
        println!(
            "PROV-UNREAD {kind}: rows per lookup {:?} (the twin's {:?}), passed over {unread} (the \
             twin's {twin_unread}), lost {}",
            rows(&got),
            rows(&twin),
            a.provenance_lost(ia).unwrap()
        );
        assert_eq!(
            got, twin,
            "row: {kind}: answers as the twin without the row"
        );
        assert_eq!(
            (rows(&got)[0], rows(&got)[1], rows(&got)[2]),
            (600 - PACK_ROW_RUNS, 0, 0),
            "row: {kind}: its range is its own roots"
        );
        assert_eq!((unread, twin_unread), (1, 0), "row: {kind}: counted");
        assert!(
            a.provenance_lost(ia).unwrap(),
            "row: {kind}: the doc's provenance is lost"
        );
        assert!(
            matches!(
                a.provenance_rows_read(ia, &asks, 100),
                Err(StoreError::Corrupt("provenance row"))
            ),
            "row: {kind}: a run past the engine's clocks is refused"
        );
    }
}

/// A purge's rebuild of a doc's provenance (`history::replace_provenance`, the whole history's
/// purge) leaves no packed run from before it: the rows it writes are the doc's whole provenance,
/// so a run kept from before can't name a root the purge took away. The control: the runs were
/// packed, and a twin doc's are left alone.
#[test]
fn a_rebuilt_provenance_keeps_no_packed_run() {
    let d = TmpDir::new("prov-runs-rebuilt");
    let s = DocStore::open(d.db()).unwrap();
    let id = s.create(&meta("p.md")).unwrap();
    let twin = s.create(&meta("q.md")).unwrap();
    let runs = || -> Vec<ProvRow> {
        (0..(PACK_RUNS_OVER as u64 + 40))
            .map(|k| ProvRow {
                client: 5,
                start: 2 * k,
                end: 2 * k + 1,
                root: (9, k),
            })
            .collect()
    };
    commit(&s, id, runs());
    commit(&s, twin, runs());
    let packed = |doc| s.packed_provenance_rows_for_tests(doc).unwrap();
    assert!(
        packed(id) > 0 && packed(twin) > 0,
        "control: the runs are packed"
    );
    // the rebuilt map: one run of its own
    let rebuilt: Vec<ProvRowAt> = vec![(5, 0, 1, (9, 0))];
    let w = s.begin_write(crate::store::KIT).unwrap();
    super::history::replace_provenance(&w, id, &rebuilt).unwrap();
    w.commit().unwrap();
    assert_eq!(
        packed(id),
        0,
        "row: no packed run is left from before the rebuild"
    );
    assert!(packed(twin) > 0, "control: another doc's runs stay");
    let read = s.provenance_rows(id, &[(5, 0, 4)], Y).unwrap();
    assert_eq!(
        read[0].len(),
        1,
        "row: the doc's provenance is the rebuilt map alone"
    );
}
