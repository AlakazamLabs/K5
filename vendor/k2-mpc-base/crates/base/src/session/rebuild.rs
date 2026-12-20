//! Text undo steps rebuilt from the store (undo spec U6, v1.19).
//!
//! A text step's regions are a cache: a step that doesn't hold them keeps its change's number
//! and how it was made ([`Made`]), and is rebuilt here when it is used, exactly as it would
//! stand had it been held all along:
//!
//! - **A change's own step** (an edit, a write, a tool's, a restore, a revert): its regions are
//!   its revert record's hunks ([`Region::of_record`]), as the engine made them;
//! - **a typing group** (U3): its changes' records composed again as they joined
//!   ([`compose_group`]), the group carried between them;
//! - **a step an undo or a redo made** (U17): its windows' bounds (`store/step_windows.rs`)
//!   give where each region's window was before that change and after it. Its text and roots
//!   after the change are read back from the live text through the records of the changes
//!   since that touched it (the text each deleted, the roots of what it deleted); before the
//!   change, through the change's own record; the hunks the undo applied in it are the record's
//!   inside it ([`step_regions`]).
//!
//! Then the regions are carried through the shapes of every change since, as a held step is
//! carried ([`Batch::transform`] on each, the shared-edge clamp included), each change's hunks
//! finding the regions they touch by search ([`carry`]).
//!
//! **History gone** ([`Lost`]): a record the rebuild needs is out of the window, a purge
//! redacted one of its hunks (whole or in part: its `redacted` mark, whatever text a pending
//! record kept), or it has no roots (written before store format 5, or an outside save made
//! without a provenance map). The step answers that its history is gone, and nothing is put
//! back.

use std::collections::HashMap;

use super::foreign::{self, Moves, Shape};
use super::position::Bias;
use super::prov::{ElemId, IdRun, Ids, Prov};
use super::undo::{clamp_shared_edges, compose_group, Batch, Made, Region, RegionRoots};
use crate::engine::Units;
use crate::store::{RecordRoot, RevertRecord, RootRuns, RootShape, Seq, StepWindow};
use crate::text::diff::Hunk;

/// Why a step can't be rebuilt: its history is gone (`UndoOutcome::HistoryLost`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lost {
    /// A record it needs left the window (the age rule), or never was.
    NoRecord,
    /// A purge redacted a hunk it needs.
    Purged,
    /// A record it needs has no roots.
    NoRoots,
    /// Its windows' row is missing.
    NoWindows,
}

/// Roots as the store keeps them, as [`Ids`].
pub(crate) fn ids_of(runs: &RootRuns) -> Ids {
    Ids::from_runs(runs.iter().map(|&(bytes, units, client, clock)| IdRun {
        bytes,
        units,
        start: ElemId::new(client, clock),
    }))
}

/// A change's shape on one root as [`Shape`]s.
fn shapes_of(rs: &RootShape) -> Vec<Shape> {
    rs.hunks
        .iter()
        .map(|&(s, e, n)| (s as usize, e as usize, n as usize))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Sorted windows carried lazily

/// Bounds of sorted windows (starts in order, ends in order) carried through changes: each
/// change's hunks find the windows near them by search, and every window after a hunk moves by
/// its growth as one sum, in a tree of offsets (O(log n) a hunk).
struct Spans {
    s: Vec<isize>,
    e: Vec<isize>,
    /// Fenwick tree: `off(i)` is the sum of what was added at or before `i`.
    fen: Vec<isize>,
}

impl Spans {
    fn new(bounds: impl Iterator<Item = (usize, usize)>) -> Self {
        let (s, e): (Vec<isize>, Vec<isize>) =
            bounds.map(|(a, b)| (a as isize, b as isize)).unzip();
        let n = s.len();
        Spans {
            s,
            e,
            fen: vec![0; n + 1],
        }
    }

    fn len(&self) -> usize {
        self.s.len()
    }

    fn off(&self, i: usize) -> isize {
        let (mut j, mut sum) = (i + 1, 0);
        while j > 0 {
            sum += self.fen[j];
            j &= j - 1;
        }
        sum
    }

    /// Every window from `i` on moves by `d`.
    fn shift_from(&mut self, i: usize, d: isize) {
        let mut j = i + 1;
        while j < self.fen.len() {
            self.fen[j] += d;
            j += j & j.wrapping_neg();
        }
    }

    fn get(&self, i: usize) -> (usize, usize) {
        let o = self.off(i);
        ((self.s[i] + o) as usize, (self.e[i] + o) as usize)
    }

    fn set(&mut self, i: usize, (a, b): (usize, usize)) {
        let o = self.off(i);
        self.s[i] = a as isize - o;
        self.e[i] = b as isize - o;
    }

    /// The first window whose end is at or after `p`.
    fn first_ending_from(&self, p: usize) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let m = (lo + hi) / 2;
            if self.get(m).1 < p {
                lo = m + 1;
            } else {
                hi = m;
            }
        }
        lo
    }

    /// The first window whose start is after `p`.
    fn first_starting_after(&self, p: usize) -> usize {
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let m = (lo + hi) / 2;
            if self.get(m).0 <= p {
                lo = m + 1;
            } else {
                hi = m;
            }
        }
        lo
    }

    /// The windows `hs` (one change's hunks on their root, canonical) overlap or touch, in
    /// order, as [`Moves`] finds the hunks near a window; and for each hunk with a growth, the
    /// first window after it (all from there move by it).
    fn near(&self, hs: &[Shape]) -> (Vec<usize>, Vec<(usize, isize)>) {
        let mut touched = Vec::new();
        let mut moves = Vec::new();
        for &(s, e, n) in hs {
            let hi = self.first_starting_after(e);
            let lo = self.first_ending_from(s).min(hi);
            touched.extend(lo..hi);
            let d = n as isize - (e - s) as isize;
            if d != 0 && hi < self.len() {
                moves.push((hi, d));
            }
        }
        touched.sort_unstable();
        touched.dedup();
        (touched, moves)
    }
}

/// Windows ordered (starts and ends each in order), so a search finds them.
fn ordered(b: &[(usize, usize)]) -> bool {
    b.windows(2).all(|w| w[0].0 <= w[1].0 && w[0].1 <= w[1].1)
}

// ---------------------------------------------------------------------------------------------
// Carrying regions as a held step is carried

/// Carry `regions` (a step's, at some version) through `later` (the shapes of every change after
/// it, in order) exactly as a held step is carried ([`Batch::transform`] on every change): its
/// bounds, theirs, taint and the shared-edge clamp. Returns them and whether any change touched
/// one (U3 (g)). Each change finds the regions it touches by search: O(log n) a hunk, plus the
/// regions it touches, plus what the clamp moves.
pub(crate) fn carry(
    mut regions: Vec<Region>,
    later: &[(Seq, Vec<RootShape>)],
) -> (Vec<Region>, bool) {
    // one run of regions per root, in order: else the plain way, change by change
    let mut runs: Vec<(String, usize, usize)> = Vec::new();
    for (i, r) in regions.iter().enumerate() {
        match runs.last_mut() {
            Some((root, _, end)) if *root == r.root => *end = i + 1,
            _ => runs.push((r.root.clone(), i, i + 1)),
        }
    }
    let one_run_each = {
        let mut seen: Vec<&str> = runs.iter().map(|(r, _, _)| r.as_str()).collect();
        seen.sort_unstable();
        seen.windows(2).all(|w| w[0] != w[1])
    };
    let in_order = runs.iter().all(|(_, a, b)| {
        let bs: Vec<(usize, usize)> = regions[*a..*b].iter().map(|g| (g.start, g.end)).collect();
        ordered(&bs)
    });
    if !one_run_each || !in_order || planted_plain_carry() {
        let mut b = Batch::new(0, None, regions, Made::Held);
        let mut touched = false;
        for (_, shape) in later {
            for rs in shape {
                touched |= b.transform(&rs.root, &Moves::new(shapes_of(rs)));
            }
        }
        return (b.into_regions(), touched);
    }
    let mut touched = false;
    for (root, a, b) in runs {
        let regs = &mut regions[a..b];
        let mut spans = Spans::new(regs.iter().map(|g| (g.start, g.end)));
        for (_, shape) in later {
            for rs in shape.iter().filter(|rs| rs.root == root) {
                let hs = shapes_of(rs);
                let (near, moves) = spans.near(&hs);
                if near.is_empty() {
                    for (i, d) in moves {
                        spans.shift_from(i, d);
                    }
                    continue;
                }
                let change = Moves::new(hs);
                // the regions it touches, carried at their bounds before it
                for &i in &near {
                    let (s, e) = spans.get(i);
                    (regs[i].start, regs[i].end) = (s, e);
                    touched |= regs[i].transform(&change);
                }
                for (i, d) in moves {
                    spans.shift_from(i, d);
                }
                for &i in &near {
                    spans.set(i, (regs[i].start, regs[i].end));
                }
                clamp_near(regs, &mut spans, &near);
            }
        }
        for (i, g) in regs.iter_mut().enumerate() {
            (g.start, g.end) = spans.get(i);
        }
    }
    (regions, touched)
}

/// The shared-edge clamp ([`clamp_shared_edges`]) where a change touched: every other pair was
/// clamped already and kept its order (a hunk between two regions touches neither), so the
/// clamp of the whole step changes only these and what they push.
fn clamp_near(regs: &mut [Region], spans: &mut Spans, near: &[usize]) {
    let n = regs.len();
    let mut k = 0;
    while k < near.len() {
        // a run of touched regions, with the one before it
        let a = near[k].saturating_sub(1);
        let mut b = near[k] + 1;
        k += 1;
        while k < near.len() && near[k] <= b {
            b = near[k] + 1;
            k += 1;
        }
        loop {
            for (i, g) in regs.iter_mut().enumerate().take(b).skip(a) {
                (g.start, g.end) = spans.get(i);
            }
            clamp_shared_edges(&mut regs[a..b]);
            for (i, g) in regs.iter().enumerate().take(b).skip(a) {
                spans.set(i, (g.start, g.end));
            }
            // what the last one's end pushes
            if b < n && spans.get(b).0 < regs[b - 1].end {
                b += 1;
                while k < near.len() && near[k] <= b {
                    b = near[k] + 1;
                    k += 1;
                }
                continue;
            }
            break;
        }
    }
}

/// The plant `undo-rebuild-carries-plainly`: carry change by change (the reference the fast
/// carry must equal; test builds).
fn planted_plain_carry() -> bool {
    crate::beta_plant::planted("undo-rebuild-carries-plainly")
}

// ---------------------------------------------------------------------------------------------
// A change's own step, a typing group

/// A change's regions from its record: every root's, in record order.
pub(crate) fn change_regions(rec: &RevertRecord) -> Result<Vec<Region>, Lost> {
    let mut out = Vec::new();
    for rr in &rec.roots {
        out.extend(Region::of_record(rr)?);
    }
    Ok(out)
}

/// A typing group's region, composed again from its changes' records (`members`, oldest first)
/// as they joined (U3): the group's region carried through the changes between them
/// (`between`: the shapes of every change after the first, in order, up to the version the
/// step is rebuilt at), then carried on past the last.
pub(crate) fn group_regions(
    u: Units,
    members: &[(Seq, Option<RevertRecord>)],
    between: &[(Seq, Vec<RootShape>)],
) -> Result<(Vec<Region>, bool), Lost> {
    let rec = |m: &(Seq, Option<RevertRecord>)| -> Result<Region, Lost> {
        let r = m.1.as_ref().ok_or(Lost::NoRecord)?;
        let mut regions = change_regions(r)?;
        // a group's changes each have one region (U3 (b)): else it never joined
        match (regions.pop(), regions.is_empty()) {
            (Some(g), true) => Ok(g),
            _ => Err(Lost::NoRecord),
        }
    };
    let Some(first) = members.first() else {
        return Err(Lost::NoRecord);
    };
    let mut region = rec(first)?;
    let mut at = 0;
    for m in &members[1..] {
        let upto = between.partition_point(|(s, _)| *s < m.0);
        let (carried, _) = carry(vec![region], &between[at..upto]);
        let [prev] = <[Region; 1]>::try_from(carried).map_err(|_| Lost::NoRecord)?;
        let next = rec(m)?;
        // its own change isn't carried through: the group's region is composed with it
        region = compose_group(u, &prev, prev.start, prev.end, &next).ok_or(Lost::NoRecord)?;
        at = upto + usize::from(between.get(upto).is_some_and(|(s, _)| *s == m.0));
    }
    Ok(carry(vec![region], &between[at..]))
}

// ---------------------------------------------------------------------------------------------
// A step an undo or a redo made

/// Where a piece of a window's text comes from.
#[derive(Debug, Clone, Copy)]
enum Src {
    /// The live text, from this byte.
    Live(usize),
    /// What hunk `hunk` of root `root` of record `rec` deleted, from this byte.
    Rec {
        rec: usize,
        root: usize,
        hunk: usize,
        from: usize,
    },
}

/// A piece of a window's text at some version: `len` bytes at `at` in that version's text.
#[derive(Debug, Clone, Copy)]
struct Piece {
    at: usize,
    len: usize,
    src: Src,
}

impl Piece {
    fn cut(&self, from: usize, to: usize) -> Piece {
        let d = from - self.at;
        Piece {
            at: from,
            len: to - from,
            src: match self.src {
                Src::Live(b) => Src::Live(b + d),
                Src::Rec {
                    rec,
                    root,
                    hunk,
                    from,
                } => Src::Rec {
                    rec,
                    root,
                    hunk,
                    from: from + d,
                },
            },
        }
    }
}

/// The pieces of `q` (in order, joined) covering `[a, b)` of their version's text, moved to
/// start at `to`.
fn slice(q: &[Piece], a: usize, b: usize, to: usize, out: &mut Vec<Piece>) {
    if a >= b {
        return;
    }
    let mut k = q.partition_point(|p| p.at + p.len <= a);
    while k < q.len() && q[k].at < b {
        let p = &q[k];
        let (x, y) = (p.at.max(a), (p.at + p.len).min(b));
        if x < y {
            let mut c = p.cut(x, y);
            c.at = x - a + to;
            out.push(c);
        }
        k += 1;
    }
}

/// One change on one root, as the way back reads it: its hunks' shapes (canonical, in the text
/// before it) and the running growth before each.
struct Back {
    hs: Vec<Shape>,
    /// `[j]`: the growth of the hunks before `j`.
    grown: Vec<isize>,
}

impl Back {
    fn new(hs: Vec<Shape>) -> Self {
        let mut grown = Vec::with_capacity(hs.len() + 1);
        let mut g = 0isize;
        grown.push(0);
        for &(s, e, n) in &hs {
            g += n as isize - (e - s) as isize;
            grown.push(g);
        }
        Back { hs, grown }
    }

    /// Where position `pos` of the text before the change is after it, as a caret with `bias`
    /// moves ([`foreign::transform_shape`], by search): a position inside a deleted range goes
    /// to its start.
    fn moved(&self, pos: usize, bias: Bias) -> usize {
        let k = self.hs.partition_point(|h| h.1 < pos);
        let at = |g: isize| (pos as isize + g) as usize;
        match self.hs.get(k) {
            Some(&(s, e, _)) if s < pos && pos < e => (s as isize + self.grown[k]) as usize,
            Some(&(s, e, _)) if s < pos && e == pos => at(self.grown[k + 1]),
            Some(&(s, e, _)) if s == pos && e == pos && bias == Bias::After => {
                at(self.grown[k + 1])
            }
            _ => at(self.grown[k]),
        }
    }

    /// Where the text before the change at `x` (a character there the change kept) is after it.
    fn after(&self, x: usize) -> usize {
        let k = self.hs.partition_point(|h| h.1 <= x);
        (x as isize + self.grown[k]) as usize
    }

    /// The text before the change in `[ws, we)` from `q`, the pieces of the text after it that
    /// hold every character it kept there: what it kept, from `q`, and what it deleted there,
    /// from its record (`del(hunk, from, to)` names the piece, or says why it can't).
    fn before(
        &self,
        q: &[Piece],
        (ws, we): (usize, usize),
        mut del: impl FnMut(usize, usize, usize) -> Result<Src, Lost>,
    ) -> Result<Vec<Piece>, Lost> {
        let mut out = Vec::new();
        let mut x = ws;
        let mut k = self.hs.partition_point(|h| h.1 < ws);
        while k < self.hs.len() && self.hs[k].0 <= we {
            let (s, e, _) = self.hs[k];
            if s > x {
                let y = s.min(we);
                slice(q, self.after(x), self.after(x) + (y - x), x, &mut out);
            }
            let (ds, de) = (s.max(ws), e.min(we));
            if de > ds {
                out.push(Piece {
                    at: ds,
                    len: de - ds,
                    src: del(k, ds - s, de - s)?,
                });
            }
            x = x.max(e.min(we));
            k += 1;
        }
        if x < we {
            slice(q, self.after(x), self.after(x) + (we - x), x, &mut out);
        }
        debug_assert_eq!(
            out.iter().map(|p| p.len).sum::<usize>(),
            we - ws,
            "the way back covers the window"
        );
        Ok(out)
    }
}

/// A record's root by name.
fn root_of<'r>(rec: &'r RevertRecord, root: &str) -> Option<(usize, &'r RecordRoot)> {
    rec.roots.iter().enumerate().find(|(_, r)| r.root == root)
}

/// What a step an undo or a redo made needs from the store and the live doc.
pub(crate) struct StepInput<'a> {
    pub u: Units,
    /// Its windows (its row).
    pub windows: &'a [StepWindow],
    /// The change that made it: its record.
    pub own: &'a RevertRecord,
    /// The shapes of every change after it, in order, up to `texts`' version.
    pub later: &'a [(Seq, Vec<RootShape>)],
    /// The live texts and provenance map at the version it is rebuilt at.
    pub texts: &'a [(&'static str, crate::SharedText)],
    pub prov: &'a Prov,
}

/// A later change that touched a window: its index in `later`, and the window's bounds (as a
/// caret pair: start [`Bias::Before`], end [`Bias::After`], never crossing) just before it and
/// just after it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Touch {
    change: usize,
    before: (usize, usize),
    after: (usize, usize),
}

/// What [`step_touches`] finds: the later changes whose records the way back reads (by index in
/// `later`), each window's touches, and each window's bounds now.
pub(crate) type StepTouches = (Vec<usize>, Vec<Vec<Touch>>, Vec<(usize, usize)>);

/// Which later changes the way back needs records of: those whose hunks reach into a window
/// (their index in `later`), per window the changes that touched it, oldest first
/// ([`Touch`]), and each window's bounds now. Positions only (the shapes).
pub(crate) fn step_touches(windows: &[StepWindow], later: &[(Seq, Vec<RootShape>)]) -> StepTouches {
    let mut touches: Vec<Vec<Touch>> = vec![Vec::new(); windows.len()];
    let mut now: Vec<(usize, usize)> = windows
        .iter()
        .map(|w| (w.after.0 as usize, w.after.1 as usize))
        .collect();
    let mut runs: Vec<(String, usize, usize)> = Vec::new();
    for (i, w) in windows.iter().enumerate() {
        match runs.last_mut() {
            Some((r, _, end)) if **r == *w.root => *end = i + 1,
            _ => runs.push((w.root.to_string(), i, i + 1)),
        }
    }
    let mut needed = vec![false; later.len()];
    for (root, a, b) in runs {
        let raw: Vec<(usize, usize)> = now[a..b].to_vec();
        let mut spans = Spans::new(raw.iter().copied());
        let plain = !ordered(&raw);
        for (c, (_, shape)) in later.iter().enumerate() {
            for rs in shape.iter().filter(|rs| rs.root == root) {
                let hs = shapes_of(rs);
                let (near, moves): (Vec<usize>, Vec<(usize, isize)>) = if plain {
                    ((0..b - a).collect(), Vec::new())
                } else {
                    spans.near(&hs)
                };
                let back = Back::new(hs);
                let mut moved = Vec::with_capacity(near.len());
                for &i in &near {
                    let (s, e) = if plain { now[a + i] } else { spans.get(i) };
                    let s2 = back.moved(s, Bias::Before);
                    let e2 = back.moved(e, Bias::After).max(s2);
                    let first = back.hs.partition_point(|h| h.1 < s);
                    if back.hs.get(first).is_some_and(|h| h.0 <= e) {
                        touches[a + i].push(Touch {
                            change: c,
                            before: (s, e),
                            after: (s2, e2),
                        });
                        needed[c] = true;
                    }
                    moved.push((i, (s2, e2)));
                }
                if plain {
                    for (i, p) in moved {
                        now[a + i] = p;
                    }
                    continue;
                }
                for (i, d) in moves {
                    spans.shift_from(i, d);
                }
                for (i, p) in moved {
                    spans.set(i, p);
                }
            }
        }
        if !plain {
            for i in 0..b - a {
                now[a + i] = spans.get(i);
            }
        }
    }
    let needed = needed
        .iter()
        .enumerate()
        .filter(|(_, n)| **n)
        .map(|(c, _)| c)
        .collect();
    (needed, touches, now)
}

/// The regions of a step an undo or a redo made, as they stood right after its change (to be
/// carried through `later` by [`carry`]): each window's text and roots after the change read
/// back from the live text through the changes since that touched it (`touches`, `now`: from
/// [`step_touches`]; `records`: the records of those changes, by their index in `later`), and
/// before it through the change's own record.
pub(crate) fn step_regions(
    inp: &StepInput<'_>,
    touches: &[Vec<Touch>],
    now: &[(usize, usize)],
    records: &HashMap<usize, Option<RevertRecord>>,
) -> Result<Vec<Region>, Lost> {
    let u = inp.u;
    // the own record: nothing of it redacted or without roots
    for rr in &inp.own.roots {
        for h in &rr.hunks {
            if h.redacted {
                return Err(Lost::Purged);
            }
            if h.roots.is_none() {
                return Err(Lost::NoRoots);
            }
        }
    }
    // the records' text and roots are named by index: 0 is the own record, then `records`
    let mut recs: Vec<&RevertRecord> = vec![inp.own];
    let mut rec_no: HashMap<usize, usize> = HashMap::new();
    for (&c, r) in records {
        if let Some(r) = r {
            rec_no.insert(c, recs.len());
            recs.push(r);
        }
    }
    // a piece of what a later change deleted, by its hunk's index on the root
    let deleted = |c: usize, root: &str, hunk: usize, from: usize| -> Result<Src, Lost> {
        let &no = rec_no.get(&c).ok_or(Lost::NoRecord)?;
        let (ri, rr) = root_of(recs[no], root).ok_or(Lost::NoRecord)?;
        let h = rr.hunks.get(hunk).ok_or(Lost::NoRecord)?;
        if h.redacted {
            return Err(Lost::Purged);
        }
        if h.roots.is_none() {
            return Err(Lost::NoRoots);
        }
        Ok(Src::Rec {
            rec: no,
            root: ri,
            hunk,
            from,
        })
    };
    // each later change's shapes on a root, read once (only those the way back reads)
    let mut backs: HashMap<(usize, &str), Back> = HashMap::new();
    for (i, w) in inp.windows.iter().enumerate() {
        for t in &touches[i] {
            backs.entry((t.change, &*w.root)).or_insert_with(|| {
                let hs = inp.later[t.change]
                    .1
                    .iter()
                    .find(|rs| *rs.root == *w.root)
                    .map_or_else(Vec::new, shapes_of);
                Back::new(hs)
            });
        }
    }
    // each window right after the change: back from the live text, newest change first. The
    // pieces are placed in the text they describe; between two changes that touched the window
    // it only moved, so they move with it
    let mut afters: Vec<Vec<Piece>> = Vec::with_capacity(inp.windows.len());
    for (i, w) in inp.windows.iter().enumerate() {
        let (s, e) = now[i];
        let mut q = Vec::new();
        if e > s {
            q.push(Piece {
                at: s,
                len: e - s,
                src: Src::Live(s),
            });
        }
        let mut at = s;
        for t in touches[i].iter().rev() {
            let back = &backs[&(t.change, &*w.root)];
            move_to(&mut q, at, t.after.0);
            q = back.before(&q, t.before, |k, from, _| {
                deleted(t.change, &w.root, k, from)
            })?;
            at = t.before.0;
        }
        move_to(&mut q, at, w.after.0 as usize);
        debug_assert_eq!(
            q.iter().map(|p| p.len).sum::<usize>() as u64,
            w.after.1 - w.after.0,
            "the way back gives the window its length"
        );
        afters.push(q);
    }
    // per root: the live text, the own record's hunks there (none on a root it left as it was:
    // every region there was already as wanted), and its length right after the change
    struct Own<'r> {
        live: &'r str,
        ri: usize,
        rr: Option<&'r RecordRoot>,
        back: Back,
        empty: bool,
    }
    let mut owns: HashMap<&str, Own<'_>> = HashMap::new();
    for w in inp.windows {
        if owns.contains_key(&*w.root) {
            continue;
        }
        let Some((_, lt)) = inp.texts.iter().find(|(r, _)| *r == &*w.root) else {
            return Err(Lost::NoRecord);
        };
        if !inp.prov.has(&w.root) {
            return Err(Lost::NoRoots);
        }
        let own = root_of(inp.own, &w.root);
        let hs = own.map_or_else(Vec::new, |(_, rr)| {
            rr.hunks
                .iter()
                .map(|h| (h.start as usize, h.end as usize, h.insert.len()))
                .collect()
        });
        owns.insert(
            &*w.root,
            Own {
                live: lt.as_str(),
                ri: own.map_or(usize::MAX, |(ri, _)| ri),
                rr: own.map(|(_, rr)| rr),
                back: Back::new(hs),
                empty: root_len(inp, &w.root, lt.len()) == 0,
            },
        );
    }
    // each window before the change: its own record's hunks there
    let mut befores: Vec<Vec<Piece>> = Vec::with_capacity(inp.windows.len());
    for (i, w) in inp.windows.iter().enumerate() {
        let own = &owns[&*w.root];
        let ri = own.ri;
        let bq = own.back.before(
            &afters[i],
            (w.before.0 as usize, w.before.1 as usize),
            |k, from, _| {
                Ok(Src::Rec {
                    rec: 0,
                    root: ri,
                    hunk: k,
                    from,
                })
            },
        )?;
        befores.push(bq);
    }
    // the live pieces' roots, per root in one pass over its map (the windows are in order)
    let mut live_after = live_roots(inp, &afters);
    let mut live_before = live_roots(inp, &befores);
    let mut out = Vec::with_capacity(inp.windows.len());
    for (i, w) in inp.windows.iter().enumerate() {
        let own = &owns[&*w.root];
        let q = &afters[i];
        let (after, after_roots) = materialise(u, q, own.live, &mut live_after[i], &recs);
        let (ws, we) = (w.before.0 as usize, w.before.1 as usize);
        let (qs, qe) = (w.after.0 as usize, w.after.1 as usize);
        let (before, before_roots) =
            materialise(u, &befores[i], own.live, &mut live_before[i], &recs);
        // the hunks the change applied in the window, in the window's coordinates before it:
        // the record's there (a hunk two touching windows share is cut at their bounds, its
        // deleted text at those before the change, its insert at those after)
        let mut clean = Vec::new();
        let hunks = own.rr.map_or(&[][..], |rr| &rr.hunks[..]);
        let first = own.back.hs.partition_point(|h| h.1 < ws);
        for (k, h) in hunks.iter().enumerate().skip(first) {
            let (s, e) = (h.start as usize, h.end as usize);
            if s > we {
                break;
            }
            let s2 = (s as isize + own.back.grown[k]) as usize;
            let n = h.insert.len();
            let (ds, de) = (s.max(ws), e.min(we));
            let (is, ie) = (s2.max(qs), (s2 + n).min(qe));
            let deletes = de > ds;
            let inserts = ie > is;
            if !deletes && !inserts {
                continue;
            }
            let (ds, de) = if deletes {
                (ds, de)
            } else {
                (ds.min(we), ds.min(we))
            };
            let insert = if inserts {
                h.insert[is - s2..ie - s2].to_owned()
            } else {
                String::new()
            };
            clean.push(Hunk {
                start: ds - ws,
                end: de - ws,
                insert,
            });
        }
        let cuts: Vec<(usize, usize)> = clean.iter().map(|h| (h.start, h.end)).collect();
        let ours_roots = before_roots.slices(u, &before, &cuts);
        out.push(Region {
            root: w.root.to_string(),
            start: qs,
            end: qe,
            ours: foreign::inverse(&before, &clean),
            theirs: Vec::new(),
            before,
            after,
            tainted: false,
            base_doc_empty: own.empty,
            erased: false,
            roots: Some(RegionRoots {
                after: after_roots,
                before: before_roots,
                ours: ours_roots,
            }),
        });
    }
    Ok(out)
}

/// Move a window's pieces with it: from starting at `from` to starting at `to`.
fn move_to(q: &mut [Piece], from: usize, to: usize) {
    if from != to {
        for p in q {
            p.at = p.at - from + to;
        }
    }
}

/// A root's length right after the change that made the step: its live length less what every
/// later change on it grew it by.
fn root_len(inp: &StepInput<'_>, root: &str, live_len: usize) -> usize {
    let grown: isize = inp
        .later
        .iter()
        .flat_map(|(_, sh)| sh.iter().filter(|rs| rs.root == root))
        .flat_map(|rs| rs.hunks.iter())
        .map(|&(s, e, n)| n as isize - (e as isize - s as isize))
        .sum();
    (live_len as isize - grown) as usize
}

/// The roots of every window's live pieces (`windows[i]`: window `i`'s pieces), per window in
/// order: each root's windows read in one pass over its provenance map when their pieces are in
/// order (else one lookup each).
fn live_roots(inp: &StepInput<'_>, windows: &[Vec<Piece>]) -> Vec<std::vec::IntoIter<Ids>> {
    let mut out: Vec<Vec<Ids>> = vec![Vec::new(); windows.len()];
    let mut roots: Vec<&str> = inp.windows.iter().map(|w| &*w.root).collect();
    roots.dedup();
    for root in roots {
        let Some((_, live)) = inp.texts.iter().find(|(r, _)| *r == root) else {
            continue;
        };
        let (mut spans, mut owner) = (Vec::new(), Vec::new());
        for (i, _) in inp
            .windows
            .iter()
            .enumerate()
            .filter(|(_, w)| &*w.root == root)
        {
            for p in &windows[i] {
                if let Src::Live(b) = p.src {
                    spans.push((b, b + p.len));
                    owner.push(i);
                }
            }
        }
        for (i, ids) in owner
            .into_iter()
            .zip(inp.prov.roots_of(root, live.as_str(), &spans))
        {
            out[i].push(ids);
        }
    }
    out.into_iter().map(Vec::into_iter).collect()
}

/// A window's text and roots from its pieces: the live ones' roots as [`live_roots`] read them
/// (`live`, in order), the others' from their records.
fn materialise(
    u: Units,
    q: &[Piece],
    live: &str,
    live_roots: &mut std::vec::IntoIter<Ids>,
    recs: &[&RevertRecord],
) -> (String, Ids) {
    let mut text = String::with_capacity(q.iter().map(|p| p.len).sum());
    let mut roots = Ids::default();
    for p in q {
        match p.src {
            Src::Live(b) => {
                text.push_str(&live[b..b + p.len]);
                if let Some(r) = live_roots.next() {
                    roots.extend(&r);
                }
            }
            Src::Rec {
                rec,
                root: ri,
                hunk,
                from,
            } => {
                let h = &recs[rec].roots[ri].hunks[hunk];
                text.push_str(&h.deleted[from..from + p.len]);
                let ids = ids_of(&h.roots.as_ref().expect("checked: roots").deleted);
                roots.extend(&ids.slice(u, &h.deleted, from, from + p.len));
            }
        }
    }
    (text, roots)
}
