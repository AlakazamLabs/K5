//! A check's neighbours ([`crate::session::View::neighbours`], for a pack that asks through
//! [`crate::session::Pack::checks_edit_neighbours`]): where each `Restore` and `Move` of a change
//! leaves its element, its nearest live neighbours just after the op, worked out **before** the
//! change applies, from the doc as it is and the change's own ops.
//!
//! Per list root the change restores or moves on (other roots cost nothing):
//!
//! 1. **The keys the change names** on the root (each op's key and its anchor's), except keys it
//!    inserts before naming them.
//! 2. **Their places, from the engine**, in one read for the list ([`crate::doc::Doc::places_of`]:
//!    O(log n) a key; an engine reads the list whole at most once a call where its own index
//!    can't answer, so a change step reads a list whole at most once, however many ops it has).
//! 3. **A small copy of the list's order** holding only those keys, in place order, and for each
//!    stretch between two of them that holds live elements the change doesn't name, the
//!    stretch's first and last live element (from the live order the check's view holds, by
//!    index). Nothing else of the list can change in this step: an element the change doesn't
//!    name keeps its place and stays shown or hidden as it is.
//! 4. **The change's ops replayed on it**, in order, by the kit's placement rule (an insert or a
//!    move's new place right after (before) its anchor's current place; `Start` first, `End`
//!    last; a move leaves its old place behind, hidden), then the shown elements counted in one
//!    pass over the result (a Fenwick tree over its order): each restore's and move's
//!    neighbours are the shown elements just before and after it at that op. O(ops log ops).
//!
//! An op the change can't apply (an unknown or dropped key, an element anchored to itself, an
//! insert of a key the list holds, a drop of a shown element) ends the root's replay: the change
//! is refused when it applies, and its ops from there get no neighbours.

use std::collections::{HashMap, HashSet};

use crate::doc::{DocError, Edit};
use crate::elem::{Anchor, Key, ListOp, Value};
use crate::engine::Place;
use crate::session::Neighbours;

/// Each restore's and move's neighbours, by (edit, op) of the change's edits.
pub(crate) type Found = HashMap<(usize, usize), Neighbours>;

/// Whether `op` gets neighbours.
fn asks(op: &ListOp) -> bool {
    matches!(op, ListOp::Restore { .. } | ListOp::Move { .. })
}

/// Whether `edits` hold a restore or a move of a list element (else there is nothing to read).
pub(crate) fn wanted(edits: &[Edit]) -> bool {
    edits
        .iter()
        .any(|e| matches!(e, Edit::List { ops, .. } if ops.iter().any(asks)))
}

/// The planted fault [`crate::differential::KeyedMutant::NeighboursAfterIsBefore`].
fn planted_after_is_before() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::NeighboursAfterIsBefore)
    )
}

/// The planted fault [`crate::differential::KeyedMutant::NeighboursGapDropped`].
fn planted_gap_dropped() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::NeighboursGapDropped)
    )
}

/// The planted fault [`crate::differential::KeyedMutant::NeighboursReadPerOp`].
fn planted_read_per_op() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::NeighboursReadPerOp)
    )
}

/// The neighbours of every restore and move in `edits`, the doc as it is before them: `live`
/// gives a list root's live order (the check's view), `places` the engine's places of a list's
/// keys ([`crate::doc::Doc::places_of`]), called once a list root.
pub(crate) fn of<'v>(
    edits: &[Edit],
    live: impl Fn(&str) -> Option<&'v [(Key, Value)]>,
    mut places: impl FnMut(&str, &[Key]) -> Result<Vec<Option<Place>>, DocError>,
) -> Result<Found, DocError> {
    let mut found = Found::new();
    let mut roots: Vec<&str> = Vec::new();
    for e in edits {
        if let Edit::List { root, ops } = e {
            if ops.iter().any(asks) && !roots.contains(&root.as_str()) {
                roots.push(root.as_str());
            }
        }
    }
    for root in roots {
        let Some(shown) = live(root) else {
            continue;
        };
        let ops: Vec<(usize, usize, &ListOp)> = edits
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                Edit::List { root: r, ops } if r == root => Some((i, ops)),
                _ => None,
            })
            .flat_map(|(i, ops)| ops.iter().enumerate().map(move |(j, o)| (i, j, o)))
            .collect();
        one_root(root, &ops, shown, &mut places, &mut found)?;
    }
    Ok(found)
}

/// The places read for `root` don't fit its live order (a kit bug): loud in test builds, and
/// no neighbours for the root elsewhere (a pack that needs them refuses the change).
fn disagree(root: &str, what: String) -> Result<(), DocError> {
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::view_checks() {
        panic!("the places read for {root:?} fit its live order: {what}");
    }
    let _ = (root, what);
    Ok(())
}

fn anchor_key(at: &Anchor) -> Option<&Key> {
    match at {
        Anchor::After(k) | Anchor::Before(k) => Some(k),
        Anchor::Start | Anchor::End => None,
    }
}

const NIL: usize = usize::MAX;
/// The overlay's two ends.
const HEAD: usize = 0;
const TAIL: usize = 1;

/// Where a new place goes: right after or right before a node.
#[derive(Clone, Copy)]
enum Spot {
    After(usize),
    Before(usize),
}

/// The list's order, as far as the change can see it: a linked list of nodes, each an element's
/// place (a place the change names, a stretch's first or last live element, a place the change
/// makes) between two ends.
struct Overlay {
    key: Vec<Option<Key>>,
    next: Vec<usize>,
    prev: Vec<usize>,
    /// Shown before the change.
    start: Vec<bool>,
}

impl Overlay {
    fn new() -> Self {
        Self {
            key: vec![None, None],
            next: vec![TAIL, NIL],
            prev: vec![NIL, HEAD],
            start: vec![false, false],
        }
    }

    /// A node, not yet linked.
    fn add(&mut self, key: Key, start: bool) -> usize {
        self.key.push(Some(key));
        self.next.push(NIL);
        self.prev.push(NIL);
        self.start.push(start);
        self.key.len() - 1
    }

    fn link_after(&mut self, x: usize, a: usize) {
        let b = self.next[a];
        self.next[a] = x;
        self.prev[x] = a;
        self.next[x] = b;
        self.prev[b] = x;
    }

    fn link(&mut self, x: usize, at: Spot) {
        match at {
            Spot::After(a) => self.link_after(x, a),
            Spot::Before(b) => self.link_after(x, self.prev[b]),
        }
    }

    /// A node at the end (before `TAIL`).
    fn push(&mut self, key: Key, start: bool) -> usize {
        let x = self.add(key, start);
        self.link(x, Spot::Before(TAIL));
        x
    }

    /// The nodes in order, the ends left out.
    fn linear(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.key.len() - 2);
        let mut x = self.next[HEAD];
        while x != TAIL {
            out.push(x);
            x = self.next[x];
        }
        out
    }

    /// Where `at` puts a new place for `moving` (`None`: an insert): `None` when the change
    /// can't apply it (its anchor unknown, or the element itself).
    fn spot(&self, at: &Anchor, cur: &HashMap<Key, usize>, moving: Option<&Key>) -> Option<Spot> {
        let node = |k: &Key| -> Option<usize> {
            match Some(k) == moving {
                true => None,
                false => cur.get(k).copied(),
            }
        };
        Some(match at {
            Anchor::Start => Spot::After(HEAD),
            Anchor::End => Spot::Before(TAIL),
            Anchor::After(k) if planted_after_is_before() => Spot::Before(node(k)?),
            Anchor::After(k) => Spot::After(node(k)?),
            Anchor::Before(k) => Spot::Before(node(k)?),
        })
    }

    /// The first and last live elements of the live order's `lo..hi` (a stretch between two
    /// places the change names), as nodes at the end; `false` when the range doesn't fit.
    fn stretch(&mut self, shown: &[(Key, Value)], lo: usize, hi: usize) -> bool {
        if lo > hi || hi > shown.len() {
            return false;
        }
        if hi > lo && !planted_gap_dropped() {
            self.push(shown[lo].0.clone(), true);
            if hi - 1 > lo {
                self.push(shown[hi - 1].0.clone(), true);
            }
        }
        true
    }
}

/// What the replay did, in order: a node shown or hidden, a restore's or move's question.
enum Ev {
    Live(usize, bool),
    Ask(usize, usize, usize),
}

/// Counts of shown nodes by position, with the k-th shown found in O(log n).
struct Fenwick {
    tree: Vec<i64>,
}

impl Fenwick {
    fn new(n: usize) -> Self {
        Self {
            tree: vec![0; n + 1],
        }
    }

    fn add(&mut self, at: usize, d: i64) {
        let mut i = at + 1;
        while i < self.tree.len() {
            self.tree[i] += d;
            i += i & i.wrapping_neg();
        }
    }

    /// Shown nodes before position `at`.
    fn before(&self, at: usize) -> usize {
        let (mut i, mut s) = (at, 0i64);
        while i > 0 {
            s += self.tree[i];
            i &= i - 1;
        }
        s as usize
    }

    /// The position of the `k`-th shown node (from 1; `k` at most the shown count).
    fn select(&self, k: usize) -> usize {
        let n = self.tree.len() - 1;
        let (mut pos, mut k) = (0usize, k as i64);
        let mut step = 1usize;
        while step * 2 <= n {
            step *= 2;
        }
        while step > 0 {
            if pos + step <= n && self.tree[pos + step] < k {
                pos += step;
                k -= self.tree[pos];
            }
            step /= 2;
        }
        pos
    }
}

/// [`of`] for one list root: `ops` its ops across the change's edits, in order, each with its
/// (edit, op); `shown` its live order.
fn one_root(
    root: &str,
    ops: &[(usize, usize, &ListOp)],
    shown: &[(Key, Value)],
    places: &mut impl FnMut(&str, &[Key]) -> Result<Vec<Option<Place>>, DocError>,
    found: &mut Found,
) -> Result<(), DocError> {
    // 1. the keys the change names before it inserts them
    let mut inserted: HashSet<&Key> = HashSet::new();
    let mut named: HashSet<&Key> = HashSet::new();
    let mut want: Vec<Key> = Vec::new();
    for (_, _, op) in ops {
        let anchor = match op {
            ListOp::Insert { at, .. } => anchor_key(at),
            ListOp::Move { to, .. } => anchor_key(to),
            _ => None,
        };
        for k in [Some(op.key()), anchor].into_iter().flatten() {
            if !inserted.contains(k) && named.insert(k) {
                want.push(k.clone());
            }
        }
        if let ListOp::Insert { key, .. } = op {
            inserted.insert(key);
        }
    }
    // 2. their places: one read for the list
    let got = match planted_read_per_op() {
        true => {
            let mut g = Vec::with_capacity(want.len());
            for k in &want {
                g.extend(places(root, std::slice::from_ref(k))?);
            }
            g
        }
        false => places(root, &want)?,
    };
    if got.len() != want.len() {
        return disagree(
            root,
            format!("{} places for {} keys", got.len(), want.len()),
        );
    }
    // 3. the overlay: the named places in place order, with each stretch of live elements
    // between them as its first and last
    let mut base: Vec<(Place, &Key)> = want
        .iter()
        .zip(&got)
        .filter_map(|(k, p)| p.map(|p| (p, k)))
        .collect();
    base.sort_by_key(|(p, _)| p.order);
    let mut ov = Overlay::new();
    let mut cur: HashMap<Key, usize> = HashMap::new();
    let mut dead: HashSet<Key> = HashSet::new();
    let mut from = 0usize;
    for (p, k) in &base {
        if !ov.stretch(shown, from, p.live_before) {
            return disagree(root, format!("{k} has {} live before it", p.live_before));
        }
        if p.live && shown.get(p.live_before).map(|(s, _)| s) != Some(*k) {
            return disagree(root, format!("{k} isn't live at {}", p.live_before));
        }
        if !p.live {
            dead.insert((*k).clone());
        }
        let x = ov.push((*k).clone(), p.live);
        cur.insert((*k).clone(), x);
        from = p.live_before + usize::from(p.live);
    }
    if !ov.stretch(shown, from, shown.len()) {
        return disagree(root, format!("{from} live before the end"));
    }
    // 4. the replay: the overlay's order and each op's events
    let mut evs: Vec<Ev> = Vec::new();
    let mut dropped: HashSet<&Key> = HashSet::new();
    for &(e, i, op) in ops {
        let applies = match op {
            ListOp::Insert { key, at, .. } => {
                match (
                    cur.contains_key(key) || dropped.contains(key),
                    ov.spot(at, &cur, None),
                ) {
                    (false, Some(spot)) => {
                        let x = ov.add(key.clone(), false);
                        ov.link(x, spot);
                        cur.insert(key.clone(), x);
                        evs.push(Ev::Live(x, true));
                        true
                    }
                    _ => false,
                }
            }
            ListOp::Move { key, to } => {
                match (cur.get(key).copied(), ov.spot(to, &cur, Some(key))) {
                    (Some(old), Some(spot)) => {
                        let x = ov.add(key.clone(), false);
                        ov.link(x, spot);
                        evs.push(Ev::Live(old, false));
                        evs.push(Ev::Live(x, !dead.contains(key)));
                        cur.insert(key.clone(), x);
                        evs.push(Ev::Ask(e, i, x));
                        true
                    }
                    _ => false,
                }
            }
            ListOp::Delete { key } => match cur.get(key) {
                Some(&x) => {
                    dead.insert(key.clone());
                    evs.push(Ev::Live(x, false));
                    true
                }
                None => false,
            },
            ListOp::Restore { key } => match cur.get(key) {
                Some(&x) => {
                    if dead.remove(key) {
                        evs.push(Ev::Live(x, true));
                    }
                    evs.push(Ev::Ask(e, i, x));
                    true
                }
                None => false,
            },
            ListOp::Set { key, .. } => cur.contains_key(key),
            ListOp::Drop { key } => match cur.contains_key(key) && dead.contains(key) {
                true => {
                    cur.remove(key);
                    dead.remove(key);
                    dropped.insert(key);
                    true
                }
                false => false,
            },
        };
        if !applies {
            break;
        }
    }
    // 5. the shown elements counted along the replay
    let order = ov.linear();
    let mut pos = vec![NIL; ov.key.len()];
    for (p, &x) in order.iter().enumerate() {
        pos[x] = p;
    }
    let mut fen = Fenwick::new(order.len());
    let mut on = vec![false; ov.key.len()];
    for (p, &x) in order.iter().enumerate() {
        if ov.start[x] {
            fen.add(p, 1);
            on[x] = true;
        }
    }
    let mut total = fen.before(order.len());
    let key_at = |p: usize| ov.key[order[p]].clone();
    for ev in evs {
        match ev {
            Ev::Live(x, v) => {
                if on[x] != v {
                    fen.add(pos[x], if v { 1 } else { -1 });
                    on[x] = v;
                    total = if v { total + 1 } else { total - 1 };
                }
            }
            Ev::Ask(e, i, x) => {
                let r = fen.before(pos[x]);
                let me = usize::from(on[x]);
                let before = match r {
                    0 => None,
                    r => key_at(fen.select(r)),
                };
                let after = match r + me < total {
                    true => key_at(fen.select(r + me + 1)),
                    false => None,
                };
                found.insert((e, i), Neighbours::new(before, after));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fenwick_tree_finds_the_kth_shown() {
        let mut f = Fenwick::new(10);
        for p in [1, 4, 5, 9] {
            f.add(p, 1);
        }
        assert_eq!(f.before(5), 2);
        assert_eq!(f.before(10), 4);
        assert_eq!(
            (1..=4).map(|k| f.select(k)).collect::<Vec<_>>(),
            vec![1, 4, 5, 9]
        );
        f.add(4, -1);
        assert_eq!(f.select(2), 5);
    }
}
