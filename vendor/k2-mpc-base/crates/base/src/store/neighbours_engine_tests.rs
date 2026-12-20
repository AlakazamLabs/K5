//! The neighbours a pack's check of a change is given (`crate::neighbours`, `View::neighbours`)
//! held to each engine's own answer. A host opens no structured doc on the native engine
//! (`MPC-E162`): these rows reach one through the adapter's test-only structured constructor,
//! as `native_structured_tests.rs` does, and run every row on both engines.
//!
//! - **The oracle row** (`the_neighbours_are_the_engines_on_random_changes`): random lists with
//!   runs of deleted elements, short and longer than any chain an engine walks, and random
//!   changes of inserts, moves, deletes, restores, sets and drops, anchored on live and deleted
//!   elements, at the start and the end. Each change's neighbours are worked out before it
//!   applies; then its ops are applied one at a time, and after each restore or move the
//!   element's live neighbours are read from the engine's own place order and live order and
//!   must be the ones given. The places each read gives are held to a full read too
//!   (`Doc::places_of`'s test-build check). It prints the ops checked and the full reads made.
//! - **Fixed rows**: moves and inserts anchored after and before; a restore between two stretches
//!   of live elements the change doesn't name; a restore behind a run of deleted elements longer
//!   than any chain (the native engine reads the list, once).
//! - **The cost row** (`a_block_restore_of_1000_rows_reads_the_list_once`): an undo-shaped
//!   change restoring 1,000 deleted rows, last first, reads the engine's places once for the
//!   list and the whole list at most once; its neighbours exact.
//!
//! Plants (`differential::KeyedMutant`), each caught at its row's own assert, by name:
//! `NeighboursAfterIsBefore` (the anchors row), `NeighboursGapDropped` (the stretches row),
//! `NeighboursLongRunAsFirst` (the long-run row, native), `NeighboursReadPerOp` (the cost row).

use std::collections::HashSet;

use crate::differential::{self, KeyedMutant};
use crate::doc::{ClientId, Doc, Edit};
use crate::elem::{Anchor, Key, ListOp, Value};
use crate::neighbours::Found;
use crate::schema::{Kind, Schema};
use crate::session::Neighbours;

const SL: Schema = Schema {
    name: "t",
    roots: &[("l", Kind::MovableList)],
};

const C: ClientId = 2;

fn k(s: &str) -> Key {
    Key::new(s).expect("a list key")
}

fn list(ops: Vec<ListOp>) -> Edit {
    Edit::List {
        root: "l".into(),
        ops,
    }
}

fn ins(key: &str, at: Anchor) -> ListOp {
    ListOp::Insert {
        key: k(key),
        at,
        value: Value::Null,
    }
}

fn mv(key: &str, to: Anchor) -> ListOp {
    ListOp::Move { key: k(key), to }
}

fn del(key: &str) -> ListOp {
    ListOp::Delete { key: k(key) }
}

fn res(key: &str) -> ListOp {
    ListOp::Restore { key: k(key) }
}

fn after(key: &str) -> Anchor {
    Anchor::After(k(key))
}

fn before(key: &str) -> Anchor {
    Anchor::Before(k(key))
}

fn nb(before: Option<&str>, after: Option<&str>) -> Neighbours {
    Neighbours::new(before.map(k), after.map(k))
}

/// An engine's doc for a row, with what keeps it (a native doc's store).
struct Arm {
    name: &'static str,
    d: Doc,
    _keep: Option<Box<dyn std::any::Any>>,
}

/// Each engine this build has: Yrs, and the native engine with feature `native`.
fn arms(tag: &str) -> Vec<Arm> {
    let out = vec![Arm {
        name: "yrs",
        d: Doc::new(SL).unwrap(),
        _keep: None,
    }];
    #[cfg(feature = "native")]
    let out = {
        let mut out = out;
        out.push(native_arm(tag));
        out
    };
    let _ = tag;
    out
}

#[cfg(feature = "native")]
fn native_arm(tag: &str) -> Arm {
    use super::native_tests::{native_meta, secret, TmpDir, KEY};
    use crate::engine::{Engine, NativeDoc};
    use std::sync::Arc;
    let t = TmpDir::new(&format!("nbr-{tag}"));
    let s = Arc::new(super::DocStore::open(t.db()).unwrap());
    let id = s.create(&native_meta("a.json")).unwrap();
    let n = NativeDoc::new_stored_structured_for_tests(&SL, KEY, secret(), s.clone(), id, None)
        .unwrap();
    Arm {
        name: "native",
        d: Doc::on_engine_for_tests(SL, Engine::Native(n)),
        _keep: Some(Box::new((s, t))),
    }
}

fn apply(d: &mut Doc, edits: &[Edit]) {
    d.edit_applied(C, edits)
        .expect("premise: the setup change applies");
}

/// The neighbours of `edits`' restores and moves, worked out on the doc as it is.
fn given(d: &mut Doc, edits: &[Edit]) -> Found {
    let shown = d.list("l").unwrap();
    crate::neighbours::of(
        edits,
        |r| (r == "l").then_some(shown.as_slice()),
        |r, keys| d.places_of(r, keys),
    )
    .expect("the neighbours are read")
}

/// The engine's answer: `key`'s nearest live neighbours in the doc's place order now.
fn truth(d: &Doc, key: &Key) -> Neighbours {
    let places = d.places("l").unwrap();
    let live: HashSet<Key> = d.list("l").unwrap().into_iter().map(|(k, _)| k).collect();
    let at = places
        .iter()
        .position(|p| p == key)
        .expect("premise: the element has a place");
    let before = places[..at]
        .iter()
        .rev()
        .find(|p| live.contains(*p))
        .cloned();
    let after = places[at + 1..].iter().find(|p| live.contains(*p)).cloned();
    Neighbours::new(before, after)
}

/// `edits`' neighbours given before they apply, then their ops applied one at a time, each
/// restore's and move's neighbours held to the engine's after it, until an op the engine
/// refuses (the change would be refused there). Returns the ops checked.
fn check_change(row: &str, d: &mut Doc, edits: &[Edit]) -> Result<usize, String> {
    let want = given(d, edits);
    let mut checked = 0;
    for (e, edit) in edits.iter().enumerate() {
        let Edit::List { root, ops } = edit else {
            continue;
        };
        for (i, op) in ops.iter().enumerate() {
            let one = [Edit::List {
                root: root.clone(),
                ops: vec![op.clone()],
            }];
            if d.edit_applied(C, &one).is_err() {
                return Ok(checked);
            }
            if matches!(op, ListOp::Restore { .. } | ListOp::Move { .. }) {
                let got = want.get(&(e, i));
                let t = truth(d, op.key());
                if got != Some(&t) {
                    return Err(format!(
                        "{row}: op {e}.{i} {op:?}: given {got:?}, the engine's {t:?}"
                    ));
                }
                checked += 1;
            }
        }
    }
    Ok(checked)
}

// ---------- the oracle row ----------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, of: &'a [Key]) -> Option<&'a Key> {
        match of.is_empty() {
            true => None,
            false => Some(&of[self.below(of.len())]),
        }
    }
}

/// The doc's live and deleted keys.
fn keys(d: &Doc) -> (Vec<Key>, Vec<Key>) {
    let live: Vec<Key> = d.list("l").unwrap().into_iter().map(|(k, _)| k).collect();
    let set: HashSet<&Key> = live.iter().collect();
    let hidden = d
        .places("l")
        .unwrap()
        .into_iter()
        .filter(|p| !set.contains(p))
        .collect();
    (live, hidden)
}

/// A random anchor among `known` (or the start or end).
fn anchor(r: &mut Rng, known: &[Key]) -> Anchor {
    match (r.below(6), r.pick(known)) {
        (0, _) | (_, None) => Anchor::Start,
        (1, _) => Anchor::End,
        (2 | 3, Some(a)) => Anchor::After(a.clone()),
        (_, Some(a)) => Anchor::Before(a.clone()),
    }
}

/// One random change on the doc as it is: 1 to 8 ops.
fn random_change(r: &mut Rng, d: &Doc, fresh: &mut u32) -> Vec<Edit> {
    let (live, hidden) = keys(d);
    let mut known: Vec<Key> = live.iter().chain(&hidden).cloned().collect();
    let mut ops = Vec::new();
    for _ in 0..1 + r.below(8) {
        let op = match r.below(12) {
            0..=2 => r.pick(&hidden).map(|h| ListOp::Restore { key: h.clone() }),
            3..=5 => r.pick(&known).cloned().map(|m| ListOp::Move {
                to: anchor(r, &known),
                key: m,
            }),
            6 | 7 => r.pick(&live).map(|l| ListOp::Delete { key: l.clone() }),
            8 | 9 => {
                *fresh += 1;
                let key = k(&format!("n{fresh}"));
                let at = anchor(r, &known);
                known.push(key.clone());
                Some(ListOp::Insert {
                    key,
                    at,
                    value: Value::Null,
                })
            }
            10 => r.pick(&known).map(|s| ListOp::Set {
                key: s.clone(),
                value: Value::str("v"),
            }),
            _ => r.pick(&hidden).map(|h| ListOp::Drop { key: h.clone() }),
        };
        ops.extend(op);
    }
    // sometimes split over two edits of the list
    match ops.len() > 2 && r.below(3) == 0 {
        true => {
            let rest = ops.split_off(ops.len() / 2);
            vec![list(ops), list(rest)]
        }
        false => vec![list(ops)],
    }
}

/// One seed on one engine: a list of 24 to 47 elements, runs of them deleted (one longer than
/// any chain), a few moved, then ten random changes, each checked. Returns the ops checked.
fn seed_row(seed: u64, d: &mut Doc) -> Result<usize, String> {
    let mut r = Rng(0x9e37_79b9_7f4a_7c15 ^ seed.wrapping_mul(0x2545_f491_4f6c_dd1d));
    let n = 24 + r.below(24);
    let names: Vec<Key> = (0..n).map(|i| k(&format!("e{i:03}"))).collect();
    apply(
        d,
        &[list(
            names.iter().map(|x| ins(x.as_str(), Anchor::End)).collect(),
        )],
    );
    // a run longer than any chain, and two short ones
    let long = r.below(n - 12);
    let mut gone: Vec<ListOp> = (long..long + 12)
        .map(|i| ListOp::Delete {
            key: names[i].clone(),
        })
        .collect();
    for _ in 0..2 {
        let at = r.below(n - 3);
        gone.extend((at..at + 3).map(|i| ListOp::Delete {
            key: names[i].clone(),
        }));
    }
    apply(d, &[list(gone)]);
    let moved: Vec<ListOp> = (0..3)
        .map(|_| ListOp::Move {
            key: names[r.below(n)].clone(),
            to: anchor(&mut r, &names),
        })
        .collect();
    // a move anchored to itself is refused: the setup takes the change only if it applies
    let _ = d.edit_applied(C, &[list(moved)]);
    let mut fresh = 0;
    let mut checked = 0;
    for step in 0..10 {
        let edits = random_change(&mut r, d, &mut fresh);
        checked += check_change(&format!("seed {seed} change {step}"), d, &edits)?;
    }
    Ok(checked)
}

/// The oracle row, on each engine: 40 seeds.
#[test]
fn the_neighbours_are_the_engines_on_random_changes() {
    for arm in ["yrs", "native"] {
        if arm == "native" && !cfg!(feature = "native") {
            continue;
        }
        let full0 = differential::place_full_reads();
        let mut checked = 0;
        for seed in 0..40u64 {
            let mut a = arms(&format!("oracle-{seed}"))
                .into_iter()
                .find(|a| a.name == arm)
                .expect("the arm is built");
            checked += seed_row(seed, &mut a.d).unwrap_or_else(|e| panic!("row: {arm}: {e}"));
        }
        let full = differential::place_full_reads() - full0;
        println!(
            "NEIGHBOURS-ORACLE {arm}: {checked} restores and moves checked, {full} full reads"
        );
        assert!(
            checked >= 400,
            "control: {arm}: the row checks restores and moves ({checked})"
        );
        if arm == "native" {
            assert!(
                full > 0,
                "control: native: a run longer than any chain made a full read"
            );
        }
    }
}

// ---------- fixed rows ----------

/// Five elements `a`..`e`, `c` deleted; then a change that inserts after `b`, moves `e` after
/// `a` and before `x`, restores `c`: each anchored op's neighbours exact.
fn row_anchors(d: &mut Doc) -> Result<(), String> {
    const ROW: &str = "row_anchors";
    apply(
        d,
        &[list(
            ["a", "b", "c", "d", "e"]
                .iter()
                .map(|x| ins(x, Anchor::End))
                .collect(),
        )],
    );
    apply(d, &[list(vec![del("c")])]);
    let edits = [list(vec![
        ins("x", after("b")),
        mv("e", after("a")),
        mv("d", before("x")),
        res("c"),
    ])];
    let got = given(d, &edits);
    let want = [
        ((0, 1), nb(Some("a"), Some("b"))),
        ((0, 2), nb(Some("b"), Some("x"))),
        ((0, 3), nb(Some("x"), None)),
    ];
    for (at, w) in want {
        if got.get(&at) != Some(&w) {
            return Err(format!(
                "{ROW}: op {at:?}: given {:?}, want {w:?}",
                got.get(&at)
            ));
        }
    }
    let checked = check_change(ROW, d, &edits)?;
    match checked {
        3 => Ok(()),
        n => Err(format!("{ROW}: {n} ops checked, not 3")),
    }
}

#[test]
fn anchored_moves_and_inserts_are_exact() {
    for mut a in arms("anchors") {
        row_anchors(&mut a.d).unwrap_or_else(|e| panic!("{}: {e}", a.name));
    }
}

#[test]
fn the_planted_after_is_before_is_caught_by_name() {
    differential::with_keyed_mutant(KeyedMutant::NeighboursAfterIsBefore, || {
        for mut a in arms("anchors-plant") {
            let e = row_anchors(&mut a.d).expect_err("planted, row_anchors must fail");
            assert!(e.starts_with("row_anchors: op (0, 1)"), "{}: {e}", a.name);
        }
    });
}

/// Eight elements `a`..`h`, `d` deleted; a change restoring `d` alone: its neighbours are the
/// live elements the change doesn't name on either side.
fn row_stretches(d: &mut Doc) -> Result<(), String> {
    const ROW: &str = "row_stretches";
    let all = ["a", "b", "c", "d", "e", "f", "g", "h"];
    apply(
        d,
        &[list(all.iter().map(|x| ins(x, Anchor::End)).collect())],
    );
    apply(d, &[list(vec![del("d")])]);
    let edits = [list(vec![res("d")])];
    let got = given(d, &edits);
    let w = nb(Some("c"), Some("e"));
    if got.get(&(0, 0)) != Some(&w) {
        return Err(format!(
            "{ROW}: the restore: given {:?}, want {w:?}",
            got.get(&(0, 0))
        ));
    }
    check_change(ROW, d, &edits).map(|_| ())
}

#[test]
fn a_restore_between_stretches_the_change_doesnt_name_is_exact() {
    for mut a in arms("stretches") {
        row_stretches(&mut a.d).unwrap_or_else(|e| panic!("{}: {e}", a.name));
    }
}

#[test]
fn the_planted_gap_dropped_is_caught_by_name() {
    differential::with_keyed_mutant(KeyedMutant::NeighboursGapDropped, || {
        for mut a in arms("stretches-plant") {
            let e = row_stretches(&mut a.d).expect_err("planted, row_stretches must fail");
            assert!(
                e.starts_with("row_stretches: the restore"),
                "{}: {e}",
                a.name
            );
        }
    });
}

/// `p`, then 20 elements, then `q`, the 20 deleted; a change restoring the last of them: its
/// neighbours are `p` and `q` (the native engine's chain stops short of `p`: the list is read,
/// once). Run with the view checks off, so the row's own assert is the one that speaks.
fn row_long_run(d: &mut Doc) -> Result<(), String> {
    const ROW: &str = "row_long_run";
    let mid: Vec<String> = (0..20).map(|i| format!("m{i:02}")).collect();
    let mut all = vec!["p".to_owned()];
    all.extend(mid.iter().cloned());
    all.push("q".into());
    apply(
        d,
        &[list(all.iter().map(|x| ins(x, Anchor::End)).collect())],
    );
    apply(d, &[list(mid.iter().map(|x| del(x.as_str())).collect())]);
    let edits = [list(vec![res("m19")])];
    let checks = differential::set_view_checks(false);
    let got = given(d, &edits);
    differential::set_view_checks(checks);
    let w = nb(Some("p"), Some("q"));
    match got.get(&(0, 0)) == Some(&w) {
        true => Ok(()),
        false => Err(format!(
            "{ROW}: the restore: given {:?}, want {w:?}",
            got.get(&(0, 0))
        )),
    }
}

#[test]
fn a_restore_behind_a_long_run_of_deleted_elements_is_exact() {
    for mut a in arms("long-run") {
        row_long_run(&mut a.d).unwrap_or_else(|e| panic!("{}: {e}", a.name));
    }
}

#[cfg(feature = "native")]
#[test]
fn the_planted_long_run_as_first_is_caught_by_name() {
    differential::with_keyed_mutant(KeyedMutant::NeighboursLongRunAsFirst, || {
        let mut a = native_arm("long-run-plant");
        let e = row_long_run(&mut a.d).expect_err("planted, row_long_run must fail");
        assert!(e.starts_with("row_long_run: the restore"), "native: {e}");
    });
}

// ---------- the cost row ----------

/// 1,100 rows, rows 50 to 1049 deleted in one change; then a change restoring those 1,000 last
/// first (an undo's order): one place read for the list, the list read whole at most once (on
/// the native engine exactly once: every chain but the first rows' passes its cap), and each
/// restore's neighbours exact (row 49 before it; after it the row after it, row 1050 for the
/// first). The view checks are off: their own full reads aren't the row's.
fn row_block_restore(name: &str, d: &mut Doc) -> Result<(), String> {
    const ROW: &str = "row_block_restore";
    let rows: Vec<String> = (0..1100).map(|i| format!("r{i:04}")).collect();
    apply(
        d,
        &[list(rows.iter().map(|x| ins(x, Anchor::End)).collect())],
    );
    apply(d, &[list((50..1050).map(|i| del(&rows[i])).collect())]);
    let edits = [list((50..1050).rev().map(|i| res(&rows[i])).collect())];
    let checks = differential::set_view_checks(false);
    let (reads0, full0) = (
        differential::place_reads(),
        differential::place_full_reads(),
    );
    let got = given(d, &edits);
    let (reads, full) = (
        differential::place_reads() - reads0,
        differential::place_full_reads() - full0,
    );
    differential::set_view_checks(checks);
    println!("NEIGHBOURS-BLOCK {name}: 1000 restores: {reads} place reads, {full} full reads");
    if reads != 1 {
        return Err(format!(
            "{ROW}: {name}: {reads} place reads for one list, not 1"
        ));
    }
    let full_ok = match name {
        "native" => full == 1,
        _ => full <= 1,
    };
    if !full_ok {
        return Err(format!("{ROW}: {name}: {full} full reads of the list"));
    }
    for (i, j) in (50..1050).rev().enumerate() {
        let w = Neighbours::new(Some(k("r0049")), Some(k(&rows[j + 1])));
        if got.get(&(0, i)) != Some(&w) {
            return Err(format!(
                "{ROW}: {name}: restore of {}: given {:?}, want {w:?}",
                rows[j],
                got.get(&(0, i))
            ));
        }
    }
    Ok(())
}

#[test]
fn a_block_restore_of_1000_rows_reads_the_list_once() {
    for mut a in arms("block") {
        row_block_restore(a.name, &mut a.d).unwrap();
    }
}

#[test]
fn the_planted_read_per_op_is_caught_by_name() {
    differential::with_keyed_mutant(KeyedMutant::NeighboursReadPerOp, || {
        for mut a in arms("block-plant") {
            let e = row_block_restore(a.name, &mut a.d).expect_err("planted, the row must fail");
            assert!(
                e.starts_with(&format!(
                    "row_block_restore: {}: 1000 place reads for one list",
                    a.name
                )),
                "{e}"
            );
        }
    });
}
