//! Undo, redo and revert over text, to the undo spec v1.10 (`docs/SPEC-UNDO.md`).
//!
//! Undo is a three-way merge per **region** (U8): a region is one **canonical hunk** of a
//! change (sorted, non-overlapping, coalesced when touching), kept as its text before and
//! after the change. A `sed -i` touching lines 3 and 300 is two regions. Each region's
//! bounds are carried through every later change to its root, by anyone, like a caret: an
//! insertion exactly at its start or end is pulled inside it (start [`Bias::Before`], end
//! [`Bias::After`]). Two regions of one change can come to touch (someone deleted what
//! separated them); an insertion at their shared edge then goes to the **left** region
//! only (m-d). A later deletion across a region's edge **taints** it (U9): a tainted region
//! always conflicts.
//!
//! Undoing a region merges two **exact hunk sets** on its base (the text the change left,
//! `after`), never diffs of strings (U10, v1.7): **ours**, the inverse of the change's own
//! hunk (as made), and **theirs**, every later hunk that touched the region's carried
//! window, composed in base coordinates ([`super::foreign`]). `at_end` holds only when the
//! region ends at the root's end **and** the root was non-empty after the change being
//! undone (the merge's base, U10, v1.4 m11), so the end-of-text rule O5 fires exactly where
//! a whole-text merge would fire it (U12). A clean region applies **the merge's own hunks**
//! (offset by `s'`). In repeated text a diff can't tell another participant's identical
//! element from the region's own; exact sets can, so undo, redo and revert never remove an
//! element they didn't write (`hist.undo_own_only`).
//!
//! **By root** (v1.8, U8, U23): every element has a provenance root ([`super::prov`]), and a
//! region keeps the roots of its base's elements (`after`), of `before`'s, and of what each
//! ours hunk inserts. Theirs is read off the live window by root: scanning it left to right,
//! an element whose root is base element `i`'s counts as base element `i` when `i` is past
//! the last base element counted; every other element is foreign. So text someone removed
//! and put back (their undo, redo or revert) is the base's again, and an undo removes only
//! elements whose root the change it reverses inserted (U10a). O4 takes a hunk once when
//! both sides make it with the same range **and the same roots** (a fresh `X` typed where
//! the undo would put `X` back is not that `X`); O4a refuses (conflict, `Overlap`) to put
//! back a root that is live, so at most one live element has any root (I1). The v1.7
//! composition at element identity ([`super::foreign`]) stays as a debug cross-check (every
//! base element it says survives counts by root), and is the merge for a region whose
//! roots are unknown (a revert record written before store format 5): that region behaves
//! exactly as in v1.7, and what it puts back are fresh elements.
//!
//! Within one step, regions are applied **back to front**; the windows are disjoint, so each
//! region merges against the step's starting text and lower regions keep their bounds
//! (U10, m-d). A plan carries the regions of the later steps through each planned step, and
//! applies each planned step to a scratch copy of the texts and of the provenance map, so a
//! later step reads its windows' roots, and O4a the live roots, as they will be.
//!
//! Modes (U13–U15): all-or-nothing reports **every** conflicting region of the first
//! conflicting step and applies nothing; `--partial` applies every clean region, reports the
//! rest (the same set), and stops at a step whose every region conflicts (it stays on top).

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::Arc;

use super::foreign::{self, Moves, Shape};
use super::prov::{coalesce_with, ElemId, IdRun, Ids, Inserted, Prov, FRESH_CLIENT};
use crate::doc::Edit;
use crate::engine::{IdOrder, Units};
use crate::store::Seq;
use crate::text::diff::{self, Hunk};
use crate::text::merge::{self, Merge};

/// Why a region of an undo, redo or revert conflicts (U11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ConflictKind {
    /// Someone else changed text overlapping the region since (merge rules O1, O2, O5).
    Overlap,
    /// A later deletion crossed one of the region's edges (U9).
    Taint,
    /// The region overlaps content a purge redacted (revert only; v1.3 m-g).
    Erased,
}

/// One conflicting region of an undo, redo or revert, in **live** coordinates (U11): one
/// entry per region (= per canonical hunk of the change), never a sub-range of one.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConflictRegion {
    pub root: String,
    /// The region's live byte range `[s', e')`.
    pub range: Range<usize>,
    /// 1-based live lines (first, last), inclusive.
    pub lines: (usize, usize),
    pub kind: ConflictKind,
    /// The region's text as the change left it (the merge's base).
    pub base: String,
    /// What the undo wanted to put back.
    pub ours: String,
    /// The live text of the region now. For an element (a structured revert): who wrote
    /// it since (`pid in change N`), when known.
    pub theirs: String,
    /// A structured doc's element (`range` is empty): its key.
    pub key: Option<String>,
    /// Why it conflicts, in words: of an element `written since`, `moved since`, `deleted since`
    /// or `dropped from the live sheet`; of a text region only when the change's stored record
    /// can't be trusted (a file promoted by an older kit), and what to do instead.
    pub why: Option<String>,
}

impl ConflictRegion {
    /// An element's conflict (a structured revert): `lines` are its row's rendered lines
    /// (`(0, 0)` when unknown).
    pub(crate) fn element(root: String, key: String, lines: (usize, usize), why: String) -> Self {
        ConflictRegion {
            root,
            range: 0..0,
            lines,
            kind: ConflictKind::Overlap,
            base: String::new(),
            ours: String::new(),
            theirs: String::new(),
            key: Some(key),
            why: Some(why),
        }
    }
}

/// One region of a change: what to turn back (`after` into `before`) and where it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Region {
    pub root: String,
    /// Bounds in the current text (carried through every change).
    pub start: usize,
    pub end: usize,
    /// The text to restore.
    pub before: String,
    /// The text the change left (the merge's base).
    pub after: String,
    /// Ours: hunks on `after` that give `before` back, exactly as the change made them
    /// inverted (a change's region: one hunk over all of `after`; an undo's or redo's
    /// region: the inverse of the hunks it applied).
    pub ours: Vec<Hunk>,
    /// Theirs: every later hunk that touched the window, composed, in `after`'s
    /// coordinates (empty once tainted: a tainted region conflicts whatever they are).
    pub theirs: Vec<Shape>,
    pub tainted: bool,
    /// The root was empty right after the change (the whole doc's merge base): the
    /// end-of-text rule O5 then never applies (U10, v1.4 m11).
    pub base_doc_empty: bool,
    /// The region overlaps redacted content (revert records after a purge).
    pub erased: bool,
    /// The provenance roots of its texts (v1.8); `None`: unknown (a revert record written
    /// before store format 5), and the region merges as in v1.7.
    pub roots: Option<RegionRoots>,
}

/// A region's provenance roots (undo spec v1.8, U23), each aligned with its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegionRoots {
    /// The roots of the base's elements (`after`: what the change left).
    pub after: Ids,
    /// The roots of `before`'s elements (what the change removed).
    pub before: Ids,
    /// Per ours hunk, the roots of the elements it puts back (aligned with its insert).
    pub ours: Vec<Ids>,
}

impl RegionRoots {
    /// Its heap (capacities, v0.24): the three root lists and the per-hunk list's slots.
    fn mem(&self) -> usize {
        self.after.mem()
            + self.before.mem()
            + self.ours.capacity() * std::mem::size_of::<Ids>()
            + self.ours.iter().map(Ids::mem).sum::<usize>()
    }

    fn shrink(&mut self) {
        self.after.shrink();
        self.before.shrink();
        self.ours.shrink_to_fit();
        self.ours.iter_mut().for_each(Ids::shrink);
    }
}

/// A clean region: the merge, and per clean hunk the roots of what it puts back (`None`:
/// the region's roots are unknown, and its insertions are fresh elements).
#[derive(Debug, Clone)]
pub(crate) struct Merged {
    pub clean: merge::Clean,
    pub roots: Option<Vec<Ids>>,
}

/// Theirs read **by root** (U8, v1.8): the live `window`'s elements (roots `wroots`, one per
/// character) matched to the base `after` (roots `base`, one per character). Scanning the
/// window left to right, an element whose root is base element `i`'s counts as base element
/// `i` when `i` is greater than the last base index counted; every other element is
/// foreign. Returns theirs as canonical hunks on `after` (D2's form), the roots each one
/// inserts, and which base elements counted.
fn theirs_by_root(
    u: Units,
    after: &str,
    base: &[ElemId],
    window: &str,
    wroots: &[ElemId],
) -> (Vec<Hunk>, Vec<Ids>, Vec<bool>) {
    let bytes: Vec<usize> = after.char_indices().map(|(i, _)| i).collect();
    debug_assert_eq!(bytes.len(), base.len());
    let at_byte = |i: usize| bytes.get(i).copied().unwrap_or(after.len());
    // base roots are distinct: the base's elements were all live at once (I1)
    let index: HashMap<ElemId, usize> = base.iter().enumerate().map(|(i, r)| (*r, i)).collect();
    debug_assert_eq!(index.len(), base.len(), "I1: a base holds a root twice");
    let mut counted = vec![false; base.len()];
    let (mut hunks, mut roots) = (Vec::new(), Vec::new());
    let (mut next, mut last): (usize, Option<usize>) = (0, None);
    let (mut text, mut ids) = (String::new(), Vec::new());
    let mut flush = |upto: usize, text: &mut String, ids: &mut Vec<ElemId>, next: usize| {
        if upto > next || !text.is_empty() {
            let insert = std::mem::take(text);
            roots.push(Ids::from_chars(u, &insert, ids));
            ids.clear();
            hunks.push(Hunk {
                start: at_byte(next),
                end: at_byte(upto),
                insert,
            });
        }
    };
    for (ch, r) in window.chars().zip(wroots) {
        match index.get(r) {
            Some(&i) if last.map_or(true, |l| i > l) => {
                debug_assert_eq!(
                    after[at_byte(i)..].chars().next(),
                    Some(ch),
                    "an element counted by root holds its root's character"
                );
                flush(i, &mut text, &mut ids, next);
                counted[i] = true;
                (next, last) = (i + 1, Some(i));
            }
            _ => {
                text.push(ch);
                ids.push(*r);
            }
        }
    }
    flush(base.len(), &mut text, &mut ids, next);
    (hunks, roots, counted)
}

impl Region {
    /// The bounds [`Region::of_change`] gives its regions on `root`, without making them (an
    /// undo's or a redo's change needs only these: its steps come from its plan).
    pub fn bounds_of_change(root: &str, hunks: &[Hunk]) -> Vec<(String, usize, usize)> {
        // touching hunks as one, as `diff::coalesce` makes them: (start, end, inserted bytes)
        let mut merged: Vec<(usize, usize, usize)> = Vec::with_capacity(hunks.len());
        for h in hunks {
            match merged.last_mut() {
                Some(last) if last.1 == h.start => {
                    last.1 = h.end;
                    last.2 += h.insert.len();
                }
                _ => merged.push((h.start, h.end, h.insert.len())),
            }
        }
        let mut delta: isize = 0;
        merged
            .into_iter()
            .map(|(s, e, ins)| {
                let start = (s as isize + delta) as usize;
                delta += ins as isize - (e - s) as isize;
                (root.to_owned(), start, start + ins)
            })
            .collect()
    }

    /// One region per canonical hunk of a change: `hunks` (sorted, valid against
    /// `before_text`) applied to `before_text`. Touching hunks are coalesced first. Bounds
    /// are in the coordinates of the text after the change. `roots`: per hunk (already
    /// canonical), the roots of what it deleted and of what it inserted (v1.8).
    pub fn of_change(
        root: &str,
        before_text: &str,
        hunks: &[Hunk],
        roots: Option<Vec<(Ids, Ids)>>,
    ) -> Vec<Region> {
        let hunks = diff::coalesce(hunks.to_vec());
        debug_assert!(roots.as_ref().map_or(true, |r| r.len() == hunks.len()));
        let mut roots = roots.map(Vec::into_iter);
        let grow: isize = hunks
            .iter()
            .map(|h| h.insert.len() as isize - (h.end - h.start) as isize)
            .sum();
        let empty_after = (before_text.len() as isize + grow) == 0;
        let mut delta: isize = 0;
        hunks
            .into_iter()
            .map(|h| {
                let start = (h.start as isize + delta) as usize;
                delta += h.insert.len() as isize - (h.end - h.start) as isize;
                let before = before_text[h.start..h.end].to_owned();
                let roots = roots.as_mut().and_then(Iterator::next).map(|(b, a)| {
                    debug_assert_eq!((b.bytes(), a.bytes()), (before.len(), h.insert.len()));
                    RegionRoots {
                        after: a,
                        ours: vec![b.clone()],
                        before: b,
                    }
                });
                Region {
                    root: root.to_owned(),
                    start,
                    end: start + h.insert.len(),
                    ours: vec![Hunk {
                        start: 0,
                        end: h.insert.len(),
                        insert: before.clone(),
                    }],
                    theirs: Vec::new(),
                    before,
                    after: h.insert,
                    tainted: false,
                    base_doc_empty: empty_after,
                    erased: false,
                    roots,
                }
            })
            .collect()
    }

    /// A change's regions read back from its revert record (undo spec U6, v1.19): what
    /// [`Region::of_change`] made of the same hunks when the change landed (the record keeps
    /// them as the engine made them, D1's widened ones, with the text each deleted and the
    /// roots of what each inserted and deleted). `Err` when a hunk can't give them back: a
    /// purge blanked it (whole or in part: `redacted`, whatever text a pending record kept),
    /// or it has no roots.
    pub fn of_record(rr: &crate::store::RecordRoot) -> Result<Vec<Region>, super::rebuild::Lost> {
        use super::rebuild::Lost;
        let mut delta: isize = 0;
        let mut out = Vec::with_capacity(rr.hunks.len());
        for h in &rr.hunks {
            if h.redacted {
                return Err(Lost::Purged);
            }
            let Some(roots) = &h.roots else {
                return Err(Lost::NoRoots);
            };
            let start = (h.start as isize + delta) as usize;
            delta += h.insert.len() as isize - (h.end - h.start) as isize;
            let deleted = super::rebuild::ids_of(&roots.deleted);
            out.push(Region {
                root: rr.root.clone(),
                start,
                end: start + h.insert.len(),
                ours: vec![Hunk {
                    start: 0,
                    end: h.insert.len(),
                    insert: h.deleted.clone(),
                }],
                theirs: Vec::new(),
                before: h.deleted.clone(),
                after: h.insert.clone(),
                tainted: false,
                base_doc_empty: rr.empty_after,
                erased: false,
                roots: Some(RegionRoots {
                    after: super::rebuild::ids_of(&roots.inserted),
                    ours: vec![deleted.clone()],
                    before: deleted,
                }),
            });
        }
        Ok(out)
    }

    /// Carry the region through a later change to its root (U8, U9): its bounds, its taint,
    /// and the hunks inside its window composed into theirs. Whether any hunk was inside its
    /// window or touched it (U3 (g)).
    pub fn transform(&mut self, change: &Moves) -> bool {
        let (c, touched) = change.carry(
            &mut self.start,
            &mut self.end,
            &mut self.theirs,
            self.after.len(),
            !self.tainted,
        );
        if c.start || c.end {
            self.tainted = true;
        }
        self.end = self.end.max(self.start);
        // (the carry's control in test builds stands this check aside: a plan carried through a
        // change inside its windows breaks it first, and the control must be seen by the
        // oracle's own comparison of the twins)
        #[cfg(test)]
        let control = super::live::steps::for_tests::CARRY_IGNORES_WINDOWS.with(|c| c.get());
        #[cfg(not(test))]
        let control = false;
        debug_assert!(
            control
                || self.tainted
                || self.end - self.start == foreign::window_len(self.after.len(), &self.theirs),
            "a region's theirs must rebuild its window"
        );
        touched
    }

    /// Retained bytes (U6): what it holds on the heap, by capacity (v0.24: the bytes the
    /// budget bounds are the bytes held): its root's name, its texts, ours' hunks and their
    /// text, theirs' shapes and its roots. Its inline slot is its batch's
    /// ([`Batch::region_bytes`]).
    pub fn bytes(&self) -> usize {
        self.root.capacity()
            + self.before.capacity()
            + self.after.capacity()
            + self.ours.capacity() * std::mem::size_of::<Hunk>()
            + self.ours.iter().map(|h| h.insert.capacity()).sum::<usize>()
            + self.theirs.capacity() * std::mem::size_of::<Shape>()
            + self.roots.as_ref().map_or(0, RegionRoots::mem)
    }

    /// Every allocation trimmed to its contents (v0.24), when its batch is kept.
    pub fn shrink(&mut self) {
        self.root.shrink_to_fit();
        self.before.shrink_to_fit();
        self.after.shrink_to_fit();
        self.ours.shrink_to_fit();
        self.ours.iter_mut().for_each(|h| h.insert.shrink_to_fit());
        self.theirs.shrink_to_fit();
        if let Some(r) = self.roots.as_mut() {
            r.shrink();
        }
    }

    /// The region undone, merged with `live`: the clean merge (its text, **its own hunks**
    /// in window coordinates, and the roots each puts back), or the conflict (U10, U11).
    /// Both sides are exact hunk sets: ours, and theirs read from the live window **by
    /// root** (v1.8; `wroots`: the window's roots) or, for a region whose roots are unknown
    /// (or with no `wroots`), at element identity as composed (v1.7). The merge's hunks are
    /// what the step applies: they say which elements change (element identity, U10). O4 is
    /// judged on (position, root); O4a: a kept ours hunk putting back a root that `live_root`
    /// says is live conflicts.
    fn revert(
        &self,
        u: Units,
        live: &str,
        wroots: Option<&Ids>,
        live_root: &dyn Fn(&IdRun) -> bool,
    ) -> Result<Merged, Box<ConflictRegion>> {
        let theirs = match live.get(self.start..self.end) {
            Some(t) => t,
            None => return Err(self.conflict(live, ConflictKind::Taint).into()),
        };
        if self.erased {
            return Err(self.conflict(live, ConflictKind::Erased).into());
        }
        if self.tainted {
            return Err(self.conflict(live, ConflictKind::Taint).into());
        }
        let composed = foreign::materialize(&self.theirs, &self.after, theirs);
        let at_end = self.end == live.len() && !self.base_doc_empty;
        let (Some(roots), Some(wroots)) = (&self.roots, wroots) else {
            // roots unknown: v1.7, theirs at element identity as composed
            let Some(th) = composed else {
                // never on a correct stream: the carried theirs must rebuild the window
                debug_assert!(
                    false,
                    "theirs doesn't rebuild the window: {self:?} {theirs:?}"
                );
                return Err(self.conflict(live, ConflictKind::Overlap).into());
            };
            return match merge::merge3_hunks(&self.after, &self.ours, &th, at_end) {
                Merge::Clean(clean) => Ok(Merged { clean, roots: None }),
                Merge::Conflicts(_) => Err(self.conflict(live, ConflictKind::Overlap).into()),
            };
        };
        debug_assert_eq!(wroots.bytes(), theirs.len(), "the window's roots fit it");
        let base = roots.after.chars(u, &self.after);
        let (th, th_roots, counted) =
            theirs_by_root(u, &self.after, &base, theirs, &wroots.chars(u, theirs));
        // cross-check (debug): every base element the composition at element identity says
        // survives counts by root (a surviving element is its own base element, same root)
        #[cfg(debug_assertions)]
        match &composed {
            Some(hs) => {
                let mut at = 0;
                for (k, (b, _)) in self.after.char_indices().enumerate() {
                    while at < hs.len() && hs[at].end <= b {
                        at += 1;
                    }
                    let gone = hs.get(at).is_some_and(|h| h.start <= b && b < h.end);
                    debug_assert!(
                        gone || counted[k],
                        "base element {k} survives (element identity) but doesn't count by \
                         root: {self:?} {theirs:?}"
                    );
                }
            }
            None => debug_assert!(false, "theirs doesn't rebuild the window: {self:?}"),
        }
        let _ = (&composed, &counted);
        // O4 on (position, root): the same range (the merge checks it) and the same roots
        let same = |i: usize, j: usize| roots.ours[i] == th_roots[j];
        let clean = match merge::merge3_hunks_by(&self.after, &self.ours, &th, at_end, same) {
            Merge::Clean(c) => c,
            Merge::Conflicts(_) => return Err(self.conflict(live, ConflictKind::Overlap).into()),
        };
        // the ours hunks the merge kept (not taken once), in order
        let kept: Vec<usize> = (0..self.ours.len())
            .filter(|&i| {
                // the old way: every one of theirs read for each of ours
                if old_loops!() {
                    return !th.iter().enumerate().any(|(j, y)| {
                        y.start == self.ours[i].start && y.end == self.ours[i].end && same(i, j)
                    });
                }
                // theirs at the same place, if any: they are in order
                let at = self.ours[i].start;
                let from = th.partition_point(|y| y.start < at);
                let here = th[from..].iter().take_while(|y| y.start == at);
                !here
                    .enumerate()
                    .any(|(k, y)| y.end == self.ours[i].end && same(i, from + k))
            })
            .collect();
        // O4a: a root is put back at most once
        if kept
            .iter()
            .flat_map(|&i| roots.ours[i].runs())
            .any(live_root)
        {
            return Err(self.conflict(live, ConflictKind::Overlap).into());
        }
        // the clean hunks are the kept ones rebased and joined where they touch: their
        // roots, concatenated in order, cut at each clean hunk's insertion
        let mut all = Ids::default();
        for &i in &kept {
            all.extend(&roots.ours[i]);
        }
        let joined: String = kept.iter().map(|&i| self.ours[i].insert.as_str()).collect();
        let mut spans = Vec::with_capacity(clean.hunks.len());
        let mut at = 0;
        for h in &clean.hunks {
            spans.push((at, at + h.insert.len()));
            at += h.insert.len();
        }
        debug_assert_eq!(
            at,
            joined.len(),
            "the clean hunks insert exactly the kept ones'"
        );
        Ok(Merged {
            clean,
            roots: Some(all.slices(u, &joined, &spans)),
        })
    }

    fn conflict(&self, live: &str, kind: ConflictKind) -> ConflictRegion {
        let s = floor_char(live, self.start.min(live.len()));
        let e = floor_char(live, self.end.clamp(s, live.len()));
        let theirs = live[s..e].to_owned();
        // of its root's text once `number_lines` has counted up to it (the old way: here)
        let first = match old_loops!() {
            true => super::position::line_of(live, s),
            false => 1,
        };
        let spans = theirs
            .matches('\n')
            .count()
            .saturating_sub(usize::from(theirs.ends_with('\n')));
        ConflictRegion {
            root: self.root.clone(),
            range: s..e,
            lines: (first, first + spans),
            kind,
            base: self.after.clone(),
            ours: self.before.clone(),
            theirs,
            key: None,
            why: None,
        }
    }
}

fn floor_char(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The shared-edge rule (m-d): two regions of one change that came to touch keep a foreign
/// insertion at their shared edge in the left region only. `regions` are one change's, in
/// order (by root, then start); the clamp is idempotent and commutes with carrying. The
/// right region's window loses those elements from its front, so its theirs does too.
pub(crate) fn clamp_shared_edges(regions: &mut [Region]) {
    for k in 1..regions.len() {
        let (l, r) = regions.split_at_mut(k);
        let (prev, next) = (&l[k - 1], &mut r[0]);
        if prev.root == next.root && next.start < prev.end {
            let n = prev.end - next.start;
            // (an erased region conflicts whatever theirs is, and its text may be blanked)
            if !next.tainted
                && !next.erased
                && !foreign::trim_front(&mut next.theirs, n.min(next.end - next.start))
            {
                // never on a correct stream: what both windows hold is foreign
                debug_assert!(false, "a shared edge's elements aren't foreign: {next:?}");
                next.tainted = true;
                next.theirs.clear();
            }
            next.start = prev.end;
            next.end = next.end.max(next.start);
        }
    }
}

/// A record region carried from its change through every later change on its root (U22a):
/// each edge on its own with its own taint, and theirs (the later hunks inside its window,
/// composed). A pure function of the record and the later changes' shapes, so the same
/// after a host restart (restart transparency, v1.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Carried {
    pub root: String,
    pub start: usize,
    pub end: usize,
    pub start_taint: bool,
    pub end_taint: bool,
    pub theirs: Vec<Shape>,
}

impl Carried {
    /// As the revert index reports a record's edges.
    pub fn edges(&self) -> super::carry::Edges {
        (
            self.root.clone(),
            self.start,
            self.end.max(self.start),
            self.start_taint,
            self.end_taint,
        )
    }
}

/// Carry a change's regions (from its own shape, `own`) through `later` (the shapes of every
/// change after it, in log order; the store keeps them for the doc's life): the edges
/// exactly as the revert index carries them, and theirs. O(L) in the changes replayed;
/// revert time only. Shapes, not the record's text: a purge blanks a redacted record's text.
pub(crate) fn replay_record(
    own: &[crate::store::RootShape],
    later: &[(Seq, Vec<crate::store::RootShape>)],
) -> Vec<Carried> {
    let mut out: Vec<(Carried, usize)> = Vec::new();
    for rs in own {
        for (s, e) in super::carry::regions_of_shape(&rs.hunks) {
            out.push((
                Carried {
                    root: rs.root.clone(),
                    start: s,
                    end: e,
                    start_taint: false,
                    end_taint: false,
                    theirs: Vec::new(),
                },
                e - s,
            ));
        }
    }
    for (_, shape) in later {
        for rs in shape {
            let hunks = rs.hunks.iter();
            let change = Moves::new(
                hunks
                    .map(|&(s, e, n)| (s as usize, e as usize, n as usize))
                    .collect(),
            );
            for (c, base_len) in out.iter_mut().filter(|(c, _)| c.root == rs.root) {
                let keep = !(c.start_taint || c.end_taint);
                let (x, _) = change.carry(&mut c.start, &mut c.end, &mut c.theirs, *base_len, keep);
                c.start_taint |= x.start;
                c.end_taint |= x.end;
            }
        }
    }
    out.into_iter().map(|(c, _)| c).collect()
}

/// A revert's regions (U22): the record's hunks at their carried bounds with theirs
/// ([`replay_record`], in record order), with the shared-edge rule (m-d) applied, and at
/// least as conservative as undo on the same change and live text.
///
/// Undo clamps after **every** change, so once two regions of a change touch, the right
/// region's start *is* the left region's end, and a later deletion across that point taints
/// both. The carry tree moves each position on its own and the clamp runs only here, so the
/// right start it carries can sit behind the left end (a foreign insertion at the shared
/// edge pulls the left end forward and leaves the Before-biased start where it was), and
/// a deletion across the left end then misses it. Positions agree after the clamp (ends are
/// never moved by it, and carrying commutes with it); only that taint differs. So here: a
/// region whose carried start is at or before the previous region's end (they touch) takes
/// that end's taint. That is a superset of undo's taint (it also counts a deletion across
/// the left end from before the regions came to touch), never a subset: revert's
/// conflicts ⊇ undo's for the same change and live text.
pub(crate) fn revert_regions(
    rec: &crate::store::RevertRecord,
    carried: Vec<Carried>,
) -> Vec<Region> {
    let hunks = rec
        .roots
        .iter()
        .flat_map(|r| r.hunks.iter().map(move |h| (r, h)));
    let mut regions: Vec<Region> = Vec::with_capacity(carried.len());
    let mut prev: Option<(String, usize, bool)> = None; // root, end, end tainted
    for ((root, h), c) in hunks.zip(carried) {
        debug_assert_eq!(root.root, c.root);
        let (s, e, ts, te) = (c.start, c.end.max(c.start), c.start_taint, c.end_taint);
        let touches_tainted = prev
            .as_ref()
            .is_some_and(|(r, pe, pt)| *r == root.root && s <= *pe && *pt);
        prev = Some((root.root.clone(), e, te));
        let tainted = ts || te || touches_tainted;
        // the record's roots (v1.8, U22): base = the elements the change inserted, ours puts
        // back the elements it deleted; a redacted hunk's text is blank (it conflicts as
        // erased), so its roots aren't aligned with anything and aren't kept
        let roots = h.roots.as_ref().filter(|_| !h.redacted).map(|x| {
            let run = |r: &(u32, u64, u64, u64)| IdRun {
                bytes: r.0,
                units: r.1,
                start: ElemId::new(r.2, r.3),
            };
            let deleted = Ids::from_runs(x.deleted.iter().map(run));
            RegionRoots {
                after: Ids::from_runs(x.inserted.iter().map(run)),
                ours: vec![deleted.clone()],
                before: deleted,
            }
        });
        debug_assert!(roots
            .as_ref()
            .map_or(true, |r| r.after.bytes() == h.insert.len()
                && r.before.bytes() == h.deleted.len()));
        regions.push(Region {
            root: root.root.clone(),
            start: s,
            end: e,
            ours: vec![Hunk {
                start: 0,
                end: h.insert.len(),
                insert: h.deleted.clone(),
            }],
            theirs: if tainted { Vec::new() } else { c.theirs },
            before: h.deleted.clone(),
            after: h.insert.clone(),
            tainted,
            base_doc_empty: root.empty_after,
            // a piece whose replaced side a purge took and that inserted nothing: what it would put
            // back is gone, as for a piece the purge took whole (no empty hunk is merged). The plant:
            // it stays a region of its own
            erased: h.redacted
                || (h.replaced_gone
                    && h.insert.is_empty()
                    && !crate::beta_plant::planted("revert-keeps-empty-piece")),
            roots,
        });
    }
    clamp_shared_edges(&mut regions);
    regions
}

/// Where a text step's regions come from when it doesn't hold them (undo spec U6, v1.19): the
/// store, read by the change's number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Made {
    /// A change of its own (an edit, a write, a tool's, a restore, a revert): its revert
    /// record's hunks ([`Region::of_record`]).
    Change,
    /// A person's typing group (U3): its changes, oldest first (the last is the step's own),
    /// composed again as they joined ([`compose_group`]).
    Group(Vec<Seq>),
    /// Step `step` of the undo or redo change that made it: its windows' row
    /// (`store/step_windows.rs`) and the records since ([`super::rebuild`]).
    Step(u32),
    /// Its regions are kept for good: a structured doc's step (it has none; its record is read
    /// when it is used), a step of a request whose window another step of that request touched,
    /// a step whose regions' roots aren't known, or one whose check found its rebuild different.
    Held,
}

thread_local! {
    /// What an undo or a redo lets go of under the session's lock, freed when it ends
    /// ([`FreeLater`]).
    static LATER: std::cell::RefCell<Option<Vec<Box<dyn std::any::Any>>>> =
        const { std::cell::RefCell::new(None) };
}

/// While it lives (an undo or a redo, from before the session's lock to after it), what the call
/// lets go of under the lock through [`free_later`] (the steps it takes off a stack, the regions
/// the byte bound takes) is freed when it ends, off the lock: a step of 400,000 places holds
/// hundreds of thousands of allocations. Nested: the outermost frees.
pub(crate) struct FreeLater(bool);

impl FreeLater {
    pub(crate) fn new() -> Self {
        FreeLater(LATER.with(|l| {
            let mut l = l.borrow_mut();
            let outer = l.is_none();
            if outer {
                *l = Some(Vec::new());
            }
            outer
        }))
    }
}

impl Drop for FreeLater {
    fn drop(&mut self) {
        if self.0 {
            prof!("undo.free_later");
            let held = LATER.with(|l| l.borrow_mut().take());
            drop(held);
        }
    }
}

/// Free `x` when the call's [`FreeLater`] ends; outside one, now.
pub(crate) fn free_later<T: 'static>(x: T) {
    let now = LATER.with(|l| match l.borrow_mut().as_mut() {
        Some(v) => {
            v.push(Box::new(x));
            None
        }
        None => Some(x),
    });
    drop(now);
}

/// One change by one participant, as it can be undone (U1): its regions, in order. A text
/// step's regions are a cache (U6, v1.19): a step that doesn't hold them keeps its change's
/// number and how it was made ([`Made`]), and is rebuilt from the store when it is used.
#[derive(Debug, Clone)]
pub(crate) struct Batch {
    /// The change's log position (its stable change id). For an undo step that changed
    /// nothing, the version it was planned at.
    pub seq: Seq,
    /// The person an assistant made the change for (`undo --for`, U2).
    pub on_behalf_of: Option<String>,
    /// Ordered by root, then start. Empty while the step doesn't hold them (`cached` false).
    /// Shared: a plan off the lock takes the picked steps by a count, not a copy (a step of
    /// 400,000 places copied under the lock cost a tenth of a second there); a change carried
    /// through a step a plan still shares copies that step's regions then
    /// ([`Batch::regions_mut`]), under the lock, that step only.
    pub regions: Arc<Vec<Region>>,
    /// A later change landed inside one of its regions or touching one (U3 (g)): set by
    /// [`Batch::transform`], read only for a person's open undo group, which such a change
    /// closes. False when pushed (and while `regions` aren't held: a rebuild gives it).
    pub touched: bool,
    /// How to rebuild its regions.
    pub made: Made,
    /// A redo entry's run (undo spec U17, v1.20): its regions as its undo left them, while every
    /// change to the doc since is the pid's own run ([`Run`]). [`Run::Off`] on undo stacks.
    pub run: Run,
    /// Whether it holds its regions: always for [`Made::Held`]; otherwise until the byte
    /// bound takes them (U6, v1.19).
    pub cached: bool,
}

/// A redo entry's regions as its undo left them (undo spec U17's run, v1.20): kept while every
/// change to the doc since is the pid's own run (their undos of later steps, and the redos that
/// put those back whole), and ended by any other change (`Session::carry`), by a redo step
/// dropped unapplied, and by the person's own new edit (which empties the redo stack). While it
/// holds, a redo of the top entries, in turn, merges these, not the carried regions.
///
/// Its regions are never carried. Those of a step its own change made alone (an undo request of
/// one step: [`Made::Step`] of a change that is that step) are a cache with the step's own
/// regions: the byte bound lets them go with those ([`Run::LetGo`]), and they are rebuilt from
/// the store when the run is used (the step read back to right after its own change, carried
/// through nothing; `live/steps.rs`). Those of a step of a request of several steps (one
/// change: its windows place it after the whole request) can't be rebuilt that way: they are
/// kept while the run holds, beside the cache, and counted with the regions kept for good
/// (`undo_held_bytes`). That part is bounded by the redo stack's depth: at most one kept copy
/// per redo entry, and the redo stack holds at most [`crate::session::Config::undo_depth`]
/// entries. When the run ends, every copy goes, and its bytes leave the counts.
///
/// One owner by the cache: while its run holds, an entry whose carried regions the store gives
/// back lets them go at its push (they are rebuilt from the store when the run ends or a redo
/// needs them); the run is its one copy (for a request's last step and a step alone, the inverse
/// as pushed). Only a step that keeps its regions for good ([`Made::Held`]) keeps both, each such
/// copy counted (`undo.run.copied`).
#[derive(Debug, Clone, Default)]
pub(crate) enum Run {
    /// No run: an undo stack's step, a redo entry whose run ended.
    #[default]
    Off,
    /// The run holds, its regions held. `rebuilds`: the store gives them back (they are a cache
    /// with the step's regions); else they are kept while the run holds.
    Kept {
        regions: Arc<Vec<Region>>,
        rebuilds: bool,
    },
    /// The run holds; its regions were let go with the step's, and are rebuilt when it is used.
    LetGo,
}

impl Run {
    /// Whether the run holds (its regions held or let go).
    pub fn holds(&self) -> bool {
        !matches!(self, Run::Off)
    }

    /// The bytes its regions hold.
    fn region_bytes(&self) -> usize {
        match self {
            Run::Kept { regions, .. } => {
                regions.capacity() * std::mem::size_of::<Region>()
                    + regions.iter().map(Region::bytes).sum::<usize>()
            }
            _ => 0,
        }
    }
}

impl Batch {
    /// A step that holds its regions, as it is pushed.
    pub fn new(seq: Seq, on_behalf_of: Option<String>, regions: Vec<Region>, made: Made) -> Self {
        Batch {
            seq,
            on_behalf_of,
            regions: Arc::new(regions),
            touched: false,
            made,
            run: Run::Off,
            cached: true,
        }
    }

    /// End its run (U17, v1.20): the regions it kept go (freed when the call ends). Whether it
    /// held one.
    pub fn end_run(&mut self) -> bool {
        match std::mem::take(&mut self.run) {
            Run::Off => false,
            run => {
                // the plant: a kept copy not let go when its run ends (its bytes stay counted)
                if crate::beta_plant::planted("run-copy-kept-after-run")
                    && matches!(
                        run,
                        Run::Kept {
                            rebuilds: false,
                            ..
                        }
                    )
                {
                    self.run = run;
                    return false;
                }
                free_later(run);
                true
            }
        }
    }

    /// The bytes of its run's regions kept beside the cache while the run holds (they can't be
    /// rebuilt; [`Run`]).
    pub fn run_kept_bytes(&self) -> usize {
        match &self.run {
            Run::Kept {
                rebuilds: false, ..
            } => self.run.region_bytes(),
            _ => 0,
        }
    }

    /// Its regions to change: its own, or (shared with a plan still running off the lock) a
    /// copy made now, its own from then on (`undo.step.copied_on_write`, counted and timed).
    pub fn regions_mut(&mut self) -> &mut Vec<Region> {
        self.own_regions(true)
    }

    /// [`Batch::regions_mut`]; `count`: whether a copy is the session's (a plan's own copy of
    /// a later step, made off the lock, isn't).
    fn own_regions(&mut self, count: bool) -> &mut Vec<Region> {
        if count && Arc::get_mut(&mut self.regions).is_none() {
            loop_work!("undo.step.copied_on_write", 1);
            prof!("undo.step.copied_on_write");
            Arc::make_mut(&mut self.regions);
        }
        Arc::make_mut(&mut self.regions)
    }

    /// Its regions as a list of its own: taken when no one else holds them, else copied.
    pub fn into_regions(self) -> Vec<Region> {
        Arc::try_unwrap(self.regions).unwrap_or_else(|shared| (*shared).clone())
    }

    /// Whether the byte bound may take its regions (it can rebuild them): those it holds, or its
    /// run's when they are a cache (a redo entry whose run holds lets its own go at its push).
    pub fn evictable(&self) -> bool {
        !matches!(self.made, Made::Held)
            && (self.cached || matches!(self.run, Run::Kept { rebuilds: true, .. }))
    }

    /// Let its carried regions go and keep its run (U17, v1.20: one owner by the cache): they
    /// are rebuilt from the store when they are used.
    pub fn let_regions_go(&mut self) {
        free_later(std::mem::take(&mut self.regions));
        self.touched = false;
        self.cached = false;
    }

    /// Let its regions go: it keeps its change's number, and is rebuilt when it is used. Its
    /// run's regions go with them when the store gives them back (U17, v1.20: [`Run`]).
    pub fn evict(&mut self) {
        free_later(std::mem::take(&mut self.regions));
        if let Run::Kept { rebuilds: true, .. } = &self.run {
            free_later(std::mem::replace(&mut self.run, Run::LetGo));
        }
        self.touched = false;
        self.cached = false;
    }

    /// Retained bytes (U6, by capacity since v0.24): its fixed part, its regions and its run's.
    /// Test and `differential` builds only (the stacks' whole size in their reports).
    #[cfg(any(test, feature = "differential"))]
    pub fn bytes(&self) -> usize {
        self.fixed_bytes() + self.region_bytes() + self.run_kept_bytes()
    }

    /// Its fixed part (U6, v1.19): its own slot on its stack, the person it was made for, a typing
    /// group's changes. The byte bound counts it with the regions held: a step that lets its
    /// regions go keeps it, and a typing group's list grows with each keystroke (U3 (h) closes it
    /// at the bound).
    pub fn fixed_bytes(&self) -> usize {
        std::mem::size_of::<Batch>()
            + self.on_behalf_of.as_ref().map_or(0, String::capacity)
            + match &self.made {
                Made::Group(s) => s.capacity() * std::mem::size_of::<Seq>(),
                _ => 0,
            }
    }

    /// The bytes its regions hold (what the byte bound counts with its fixed part, U6), with its
    /// run's when they are a cache with them (U17, v1.20: [`Run`]).
    pub fn region_bytes(&self) -> usize {
        let run = match &self.run {
            Run::Kept { rebuilds: true, .. } => self.run.region_bytes(),
            _ => 0,
        };
        self.regions.capacity() * std::mem::size_of::<Region>()
            + self.regions.iter().map(Region::bytes).sum::<usize>()
            + run
    }

    /// Every allocation trimmed to its contents (v0.24): a batch is kept for as long as its
    /// owner's history holds it, and a list built by pushes keeps spare slots (a one-region
    /// batch held four region slots).
    pub fn shrink(&mut self) {
        let regions = self.regions_mut();
        regions.shrink_to_fit();
        regions.iter_mut().for_each(Region::shrink);
        if let Run::Kept { regions, .. } = &mut self.run {
            let regions = Arc::make_mut(regions);
            regions.shrink_to_fit();
            regions.iter_mut().for_each(Region::shrink);
        }
        if let Some(p) = self.on_behalf_of.as_mut() {
            p.shrink_to_fit();
        }
        if let Made::Group(m) = &mut self.made {
            m.shrink_to_fit();
        }
    }

    /// Carry its regions on `root` through a change there; whether the change touched any of
    /// them (a hunk inside one or touching it, U3 (g)).
    pub fn transform(&mut self, root: &str, change: &Moves) -> bool {
        self.carry_through(root, change, true)
    }

    /// [`Batch::transform`] on a plan's own copy of a later step of its request (off the lock
    /// when the plan is: its copy isn't the session's).
    fn transform_planned(&mut self, root: &str, change: &Moves) -> bool {
        self.carry_through(root, change, false)
    }

    fn carry_through(&mut self, root: &str, change: &Moves, count: bool) -> bool {
        // a step with no region there is left as it is (and, shared, isn't copied)
        if !self.regions.iter().any(|r| r.root == root) {
            return false;
        }
        let mut hit = false;
        let regions = self.own_regions(count);
        for r in regions.iter_mut().filter(|r| r.root == root) {
            if r.transform(change) {
                hit = true;
            }
        }
        clamp_shared_edges(regions);
        self.touched |= hit;
        hit
    }
}

/// Person grouping (U3): the open group's region `prev`, at bounds `a..b` in the text
/// just before the next edit, and that edit's only region `next` (made on that text), as
/// **one region**: what turns the text after `next` back into the text before the group,
/// over the union of their windows. Its ours is one hunk over the whole window, as a fresh
/// change's; its roots compose exactly (the window's elements before the group, and after
/// `next`), so the group undoes element for element what its edits did.
///
/// `None` (the group closes) when the two don't overlap or touch (a non-contiguous edit,
/// U3 (b)), are on different roots, or either is not a plain change's region with known
/// roots. The caller checks that nothing else touched `prev` since it was pushed (U3 (g)):
/// its window must still be exactly its `after`.
pub(crate) fn compose_group(
    u: Units,
    prev: &Region,
    a: usize,
    b: usize,
    next: &Region,
) -> Option<Region> {
    let plain = |r: &Region| {
        !r.tainted
            && !r.erased
            && r.theirs.is_empty()
            && r.ours.len() == 1
            && r.ours[0].start == 0
            && r.ours[0].end == r.after.len()
            && r.ours[0].insert == r.before
    };
    // `next` was carried through nothing yet; `prev` has been carried through `next` (its
    // theirs holds it, and `next` may have tainted it by deleting across an edge), so only
    // its own texts and roots are read: the caller checked its window before `next` landed
    if prev.root != next.root || !plain(next) {
        return None;
    }
    if prev.ours.len() != 1 || prev.ours[0].insert != prev.before || b - a != prev.after.len() {
        return None;
    }
    let (pr, nr) = (prev.roots.as_ref()?, next.roots.as_ref()?);
    // `next` replaced `c..d` of the text before it (one region: its start is the hunk's)
    let (c, d) = (next.start, next.start + next.before.len());
    if c > b || a > d {
        return None;
    }
    let s = a.min(c);
    // the window before `next`: `prev`'s after, and what `next` took on either side of it
    let lo = &next.before[..a.saturating_sub(c)];
    let hi = if d > b { &next.before[b - c..] } else { "" };
    let w = format!("{lo}{}{hi}", prev.after);
    let mut wroots = nr.before.slice(u, &next.before, 0, lo.len());
    wroots.extend(&pr.after);
    if d > b {
        wroots.extend(&nr.before.slice(u, &next.before, b - c, next.before.len()));
    }
    debug_assert_eq!(wroots.bytes(), w.len());
    let fwd = Hunk {
        start: c - s,
        end: d - s,
        insert: next.after.clone(),
    };
    let back = Hunk {
        start: a - s,
        end: b - s,
        insert: prev.before.clone(),
    };
    let after = diff::apply(&w, std::slice::from_ref(&fwd));
    let before = diff::apply(&w, std::slice::from_ref(&back));
    let after_roots = wroots.apply(u, &w, &[fwd], std::slice::from_ref(&nr.after));
    let before_roots = wroots.apply(u, &w, &[back], std::slice::from_ref(&pr.before));
    Some(Region {
        root: next.root.clone(),
        start: s,
        end: s + after.len(),
        ours: vec![Hunk {
            start: 0,
            end: after.len(),
            insert: before.clone(),
        }],
        theirs: Vec::new(),
        before,
        after,
        tainted: false,
        base_doc_empty: next.base_doc_empty,
        erased: false,
        roots: Some(RegionRoots {
            after: after_roots,
            ours: vec![before_roots.clone()],
            before: before_roots,
        }),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// All or nothing (U13).
    All,
    /// Apply every clean region; stop at a step whose every region conflicts (U14).
    Partial,
}

/// One planned step.
#[derive(Debug, PartialEq)]
pub(crate) struct StepPlan {
    /// The edits, one per touched root, in the coordinates of the text before the step
    /// (canonical hunks). Empty when every applied region was already as wanted.
    pub edits: Vec<Edit>,
    /// Per edit, per hunk, the roots of what it puts back (v1.8, U23); `None` for an edit of
    /// regions whose roots are unknown (its insertions are fresh elements).
    pub restores: Vec<Option<Vec<Ids>>>,
    /// The regions of the step for the opposite stack, in the coordinates after the step:
    /// one per **applied** region, turning the step back (U17: redo reapplies exactly these).
    pub inverse: Vec<Region>,
    /// Regions skipped as conflicts (`--partial` only).
    pub skipped: Vec<ConflictRegion>,
    /// Per region of `inverse`, its window: `(before, after)` bounds in the text before this
    /// step and after it (the request's steps one change each), and in the text before the
    /// request and after its last step (the request one change).
    pub windows: Vec<PlannedWindow>,
    /// Another step of the request touched this step's window (U6, v1.19): carried through a
    /// later step (its theirs or taint from inside the request), or its batch carried through
    /// an earlier one. Its change's record then doesn't give its regions back: it keeps them.
    pub entangled: bool,
    /// A later step of the request touched this step's inverse as it was carried through it (its
    /// step, once pushed, says so: [`Batch::touched`]).
    pub touched_later: bool,
    /// Its inverse was trimmed to what it holds where it was planned, off the session's lock: its
    /// push needn't walk it again under the lock.
    pub shrunk: bool,
    /// The inverse as this step leaves the doc, never carried, when a later step of the request
    /// carries `inverse` on (an undo's, `keep_run`): the run's regions of the redo entry it pushes
    /// (undo spec U17, v1.20), in the text after this step within the request. Empty for the
    /// request's last step: its run is `inverse`.
    pub run: Vec<Region>,
    /// The step redid the top redo entry by its run's regions, every region of it (U17, v1.20).
    pub on_run: bool,
    /// It put elements of no known root into the plan's map, named by the IDs the undoer's next
    /// clocks give them ([`IdOrder`]), and a later step of the request follows it: that step may
    /// read them, by those IDs, into its regions' roots and what it puts back. Only such a plan
    /// depends on the clock it was planned at (every other names roots alone: what the engine
    /// gives the elements a step puts back is read when the step is applied), so a plan made off
    /// the session's lock stands through a move of the undoer's writer (another's change under
    /// a shared writer) unless it minted (`live/plan_off.rs`).
    pub minted: bool,
}

/// Where one region of a planned step's inverse is ([`StepPlan::windows`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlannedWindow {
    pub step: ((usize, usize), (usize, usize)),
    pub request: ((usize, usize), (usize, usize)),
}

#[derive(Debug)]
pub(crate) enum Plan {
    /// Steps to apply, newest first. `blocked`: with `--partial`, the next step whose every
    /// region conflicts (it stays where it is; planning stopped there). `steps` is empty
    /// when the very first step was blocked.
    Steps {
        steps: Vec<StepPlan>,
        blocked: Option<Vec<ConflictRegion>>,
    },
    /// All or nothing: step `step` (1-based) conflicts; every conflicting region of it.
    Conflict {
        step: usize,
        conflicts: Vec<ConflictRegion>,
    },
}

/// Do two root runs share a root? (The old way of [`RootSet::meets`].)
#[cfg(any(test, feature = "differential"))]
fn meets(a: &IdRun, b: &IdRun) -> bool {
    a.start.client == b.start.client
        && a.start.clock < b.start.clock + b.units
        && b.start.clock < a.start.clock + a.units
}

/// Roots a step puts back, as joined ranges: whether a run meets any of them is one lookup.
#[derive(Debug, Default)]
struct RootSet(
    BTreeMap<ElemId, u64>,
    /// Every run added, in turn (the old way, `old_loops!`).
    #[cfg(any(test, feature = "differential"))]
    Vec<IdRun>,
);

impl RootSet {
    /// The range that a run starting at `x` could meet or continue from the left.
    fn before(&self, x: ElemId) -> Option<(ElemId, u64)> {
        let (s, n) = self.0.range(..=x).next_back()?;
        (s.client == x.client && s.clock + n >= x.clock).then_some((*s, *n))
    }

    /// Does `r` share a root with any run added?
    fn meets(&self, r: &IdRun) -> bool {
        // the old way: every run added read for each
        old_way! {
            return self.1.iter().any(|p| meets(p, r));
        }
        loop_work!("undo plan: places before each place", 1);
        let end = r.start.plus(r.units);
        self.before(r.start)
            .is_some_and(|(s, n)| r.units > 0 && s.clock + n > r.start.clock)
            || self.0.range(r.start..end).next().is_some()
    }

    fn add(&mut self, r: &IdRun) {
        old_way! {
            self.1.push(*r);
            return;
        }
        if r.units == 0 {
            return;
        }
        let (mut start, mut end) = (r.start, r.start.clock + r.units);
        if let Some((s, n)) = self.before(r.start) {
            (start, end) = (s, end.max(s.clock + n));
        }
        // the ranges it reaches are part of it now
        while let Some((s, n)) = self.0.range(start..=ElemId::new(start.client, end)).next() {
            let (s, e) = (*s, s.clock + n);
            end = end.max(e);
            self.0.remove(&s);
        }
        self.0.insert(start, end - start.clock);
    }
}

/// The 1-based line each conflict starts at, in the text of its root: counted once, from one
/// conflict to the next.
fn number_lines(texts: &[(&str, std::borrow::Cow<'_, str>)], conflicts: &mut [ConflictRegion]) {
    // the old way: each conflict counted from its text's start as it was made (`Region::conflict`)
    if old_loops!() {
        return;
    }
    // root, byte, line breaks before it
    let mut seen: Option<(&str, usize, usize)> = None;
    // planted: the first conflict a line off
    let mut off = usize::from(plant_on!(crate::differential::many_planted(
        "conflict-line-off"
    )));
    for c in conflicts {
        let Some((root, text)) = texts.iter().find(|(r, _)| *r == c.root) else {
            continue;
        };
        let (from, breaks) = match seen {
            Some((r, at, n)) if r == *root && at <= c.range.start => (at, n),
            _ => (0, 0),
        };
        let more = text.as_bytes()[from..c.range.start].iter();
        let breaks = breaks + more.filter(|&&b| b == b'\n').count();
        c.lines.0 += breaks + off;
        c.lines.1 += breaks + off;
        off = 0;
        seen = Some((root, c.range.start, breaks));
    }
}

/// Plan undoing `batches` (newest first) against `texts` in `mode`. Changes nothing.
/// `sprov` is a copy of the live provenance map, the plan's own (it names the windows' roots,
/// and the live roots for O4a); `next` is the undoer's next element ID (its client and clock):
/// the plan applies each step to scratch copies of the texts and to `sprov` as the step will
/// apply, so a later step sees what an earlier one put back.
pub(crate) fn plan(
    texts: &[(&'static str, crate::SharedText)],
    sprov: Prov,
    next: ElemId,
    order: IdOrder,
    batches: Vec<Batch>,
    mode: Mode,
) -> Plan {
    plan_asking(
        texts,
        sprov,
        next,
        order,
        batches,
        mode,
        false,
        &std::cell::RefCell::default(),
    )
}

/// [`plan`], saying in `asked` every run whose roots' liveness it read (O4a): what a change
/// made while a plan ran off the session's lock must leave alone for the plan to stand.
/// `keep_run`: each step's inverse as it leaves the doc is kept too ([`StepPlan::run`]: an
/// undo's, for its redo entry's run, U17, v1.20).
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_asking(
    texts: &[(&'static str, crate::SharedText)],
    mut sprov: Prov,
    next: ElemId,
    order: IdOrder,
    mut batches: Vec<Batch>,
    mode: Mode,
    keep_run: bool,
    asked: &std::cell::RefCell<Vec<IdRun>>,
) -> Plan {
    timed!(UndoPlan);
    // the session's own texts; a later step's is the text the steps before it leave
    let mut scratch: Vec<(&str, std::borrow::Cow<'_, str>)> = texts
        .iter()
        .filter(|(r, _)| {
            batches.iter().any(|b| {
                let run: &[Region] = match &b.run {
                    Run::Kept { regions, .. } => &regions[..],
                    _ => &[],
                };
                b.regions.iter().chain(run).any(|g| g.root == *r)
            })
        })
        .map(|(r, t)| (*r, t.as_str().into()))
        .collect();
    let u = sprov.units();
    let mut clock = next.clock;
    let mut steps = Vec::with_capacity(batches.len());
    // each batch's regions' bounds as given (in the text before the request), and whether an
    // earlier step of the request touched it (U6, v1.19: [`StepPlan::entangled`])
    let given: Vec<Vec<(usize, usize)>> = batches
        .iter()
        .map(|b| b.regions.iter().map(|g| (g.start, g.end)).collect())
        .collect();
    let mut touched_before = vec![false; batches.len()];
    // U17's run (v1.20): while every step so far redid its entry by its run's regions, whole,
    // the doc is as the next entry's undo left it, and it merges its run's regions too
    let mut run_holds = true;
    // each step's applied hunks so far, by root: what places a later step's run's regions (in
    // the text the steps before it leave) back in the text before the request
    let mut applied_so_far: Vec<AppliedHunks> = Vec::new();
    for k in 0..batches.len() {
        let carried = std::mem::take(&mut batches[k].regions);
        // plants (test builds): the run never read; the run not read where the carried region
        // ends at the doc's end (the case O5 got wrong silently)
        let run = match std::mem::take(&mut batches[k].run) {
            Run::Kept { regions, .. } => Some(regions),
            _ => None,
        };
        let run = run.filter(|_| {
            let at_end = |g: &Region| {
                let text = scratch.iter().find(|(n, _)| *n == g.root);
                text.is_some_and(|(_, t)| g.end == t.len())
            };
            run_holds
                && !crate::beta_plant::planted("redo-run-ignored")
                && !(crate::beta_plant::planted("redo-run-ignored-at-the-end")
                    && carried.iter().any(at_end))
        });
        let on_run = run.is_some();
        // the windows as given, in the text before the request: a run's placed back through the
        // steps before it, and a step of the request touching one entangles it (as a carried
        // batch's touch does)
        let ran = run.as_ref().map(|r| run_given(r, &applied_so_far));
        let entangled = ran.as_ref().map_or(touched_before[k], |(_, t)| *t);
        let given_k: &[(usize, usize)] = ran.as_ref().map_or(&given[k][..], |(g, _)| &g[..]);
        let regions = run.unwrap_or(carried);
        // every region merges against the step's starting text (windows are disjoint); O4a
        // also counts the roots the step's earlier regions put back
        let mut planned = RootSet::default();
        type Res = Result<Merged, Box<ConflictRegion>>;
        // the windows' live roots, every region's (also an unknown region's: its redo region's
        // roots), one pass per root
        let mut windows: Vec<Option<Ids>> = vec![None; regions.len()];
        for (name, live) in scratch
            .iter()
            .filter(|(n, _)| sprov.has(n) && !old_loops!())
        {
            timed!(ProvLookup);
            let of_root = regions.iter().enumerate().filter(|(_, r)| r.root == *name);
            let (at, spans): (Vec<usize>, Vec<(usize, usize)>) = of_root
                .filter(|(_, r)| r.start <= r.end && live.get(r.start..r.end).is_some())
                .map(|(i, r)| (i, (r.start, r.end)))
                .unzip();
            for (i, ids) in at.into_iter().zip(sprov.roots_of(name, live, &spans)) {
                windows[i] = Some(ids);
            }
        }
        let mut results: Vec<(usize, Res, Option<Ids>)> = Vec::new();
        for (idx, (r, wroots)) in regions.iter().zip(windows).enumerate() {
            let Some((_, live)) = scratch.iter().find(|(n, _)| *n == r.root) else {
                continue; // a root the schema no longer has: nothing to undo there
            };
            // the old way: each region's window looked up alone, in turn
            #[cfg(any(test, feature = "differential"))]
            let wroots = match crate::differential::old_loops() {
                true => {
                    (sprov.has(&r.root) && r.start <= r.end && live.get(r.start..r.end).is_some())
                        .then(|| sprov.roots(&r.root, live, r.start, r.end))
                }
                false => wroots,
            };
            // timed as one block (a lookup alone is about the cost of a running timer): the revert
            // asks which runs' roots are live
            let res = {
                timed!(ProvLookup);
                let live_root = |x: &IdRun| {
                    asked.borrow_mut().push(*x);
                    sprov.any_live(x) || planned.meets(x)
                };
                r.revert(
                    u,
                    live,
                    wroots.as_ref().filter(|_| r.roots.is_some()),
                    &live_root,
                )
            };
            if let Ok(Merged {
                roots: Some(rs), ..
            }) = &res
            {
                for ids in rs {
                    ids.runs().iter().for_each(|r| planned.add(r));
                }
            }
            results.push((idx, res, wroots));
        }
        let mut conflicts: Vec<ConflictRegion> = results
            .iter()
            .filter_map(|(_, r, _)| r.as_ref().err().map(|c| (**c).clone()))
            .collect();
        number_lines(&scratch, &mut conflicts);
        if !conflicts.is_empty() {
            match mode {
                Mode::All => {
                    return Plan::Conflict {
                        step: k + 1,
                        conflicts,
                    }
                }
                Mode::Partial if conflicts.len() == results.len() => {
                    return Plan::Steps {
                        steps: windows_after(steps),
                        blocked: Some(conflicts),
                    };
                }
                Mode::Partial => {}
            }
        }
        let whole = conflicts.is_empty();
        let mut step = StepPlan {
            edits: Vec::new(),
            restores: Vec::new(),
            inverse: Vec::new(),
            skipped: conflicts,
            windows: Vec::new(),
            entangled,
            touched_later: false,
            shrunk: false,
            run: Vec::new(),
            on_run: on_run && whole,
            minted: false,
        };
        // this step's applied hunks, by root, when a later step may read its run (U17, v1.20)
        let mut applied_here: AppliedHunks = Vec::new();
        for (root, live) in scratch.iter_mut() {
            // applied regions of this root, in order (regions are ordered by start)
            let applied: Vec<(&Region, &Merged, Option<&Ids>, usize)> = results
                .iter()
                .filter_map(|(i, r, w)| r.as_ref().ok().map(|m| (&regions[*i], m, w.as_ref(), *i)))
                .filter(|(g, _, _, _)| g.root == *root)
                .collect();
            if applied.is_empty() {
                continue;
            }
            let known = applied.iter().all(|(_, m, _, _)| m.roots.is_some());
            debug_assert!(
                known || applied.iter().all(|(_, m, _, _)| m.roots.is_none()),
                "one step's regions on a root are all of known roots or all unknown"
            );
            let mut hunks = Vec::new();
            let mut hroots: Vec<Ids> = Vec::new();
            let mut shift: isize = 0;
            let mut inverse = Vec::with_capacity(applied.len());
            for (g, m, wr, idx) in &applied {
                let clean = &m.clean;
                let theirs = &live[g.start..g.end];
                let merged = &clean.text;
                // the merge's own hunks, never a re-diff of the window (U10)
                for (j, h) in clean.hunks.iter().enumerate() {
                    hunks.push(Hunk {
                        start: h.start + g.start,
                        end: h.end + g.start,
                        insert: h.insert.clone(),
                    });
                    hroots.push(match &m.roots {
                        Some(rs) if known => rs[j].clone(),
                        _ => Ids::default(),
                    });
                }
                let start = (g.start as isize + shift) as usize;
                // the redo region (U17): ours is the inverse of exactly what was applied;
                // its base's roots are the merged window's, before's the window's (v1.8)
                let roots = match (wr, &m.roots) {
                    (Some(wr), Some(rs)) if known => Some(RegionRoots {
                        after: wr.apply(u, theirs, &clean.hunks, rs),
                        before: (*wr).clone(),
                        ours: {
                            let cuts = clean.hunks.iter().map(|h| (h.start, h.end));
                            wr.slices(u, theirs, &cuts.collect::<Vec<_>>())
                        },
                    }),
                    _ => None,
                };
                inverse.push(Region {
                    root: (*root).to_owned(),
                    start,
                    end: start + merged.len(),
                    ours: foreign::inverse(theirs, &clean.hunks),
                    theirs: Vec::new(),
                    before: theirs.to_owned(),
                    after: merged.clone(),
                    tainted: false,
                    base_doc_empty: false, // set below, once the step's text is known
                    erased: false,
                    roots,
                });
                // its window before and after this step; before and after the request (its
                // batch's bounds as given; the end's set once the request is planned)
                let at = ((g.start, g.end), (start, start + merged.len()));
                step.windows.push(PlannedWindow {
                    step: at,
                    request: (given_k[*idx], at.1),
                });
                shift += merged.len() as isize - (g.end - g.start) as isize;
            }
            let (hunks, hroots) = coalesce_with(hunks, hroots);
            if step.on_run && k + 1 < batches.len() {
                let at = hunks.iter().map(|h| (h.start, h.end, h.insert.len()));
                applied_here.push(((*root).to_owned(), at.collect()));
            }
            let written: usize = hunks.iter().map(|h| h.insert.len()).sum();
            let out: usize = hunks.iter().map(|h| h.end - h.start).sum();
            let empty = live.len() + written == out;
            // the text as this step leaves it: only a later step is planned on it
            let copies =
                k + 1 < batches.len() || crate::beta_plant::planted("undo-copies-the-text");
            let after = copies.then(|| diff::apply(live, &hunks));
            for g in &mut inverse {
                g.base_doc_empty = empty;
            }
            if keep_run && k + 1 < batches.len() {
                step.run.extend(inverse.iter().cloned());
            }
            step.inverse.extend(inverse);
            let change = Moves::of(&hunks);
            for (j, later) in batches[k + 1..].iter_mut().enumerate() {
                // (its own flag stays as the stack had it: only this request's touch is noted)
                let was = std::mem::take(&mut later.touched);
                if later.transform_planned(root, &change) {
                    touched_before[k + 1 + j] = true;
                }
                later.touched |= was;
            }
            // the redo regions of the steps already planned move with this one too
            for prev in &mut steps {
                let p: &mut StepPlan = prev;
                for g in p.inverse.iter_mut().filter(|g| g.root == *root) {
                    if g.transform(&change) {
                        (p.entangled, p.touched_later) = (true, true);
                    }
                }
                clamp_shared_edges(&mut p.inverse);
            }
            if !hunks.is_empty() {
                let edit = Edit::Text {
                    root: (*root).to_owned(),
                    hunks,
                };
                // the scratch map applies the step as the engine will: the undoer's next
                // clocks, in the engine's order (`IdOrder`: the one prediction left, checked
                // against what the engine applies)
                let Edit::Text { hunks, .. } = &edit else {
                    unreachable!("built just above")
                };
                let text_of = |_: &str| Some(&**live);
                let ids = order.plan(clock, std::slice::from_ref(&edit), &text_of);
                let firsts = &ids.firsts[0];
                let ins: Vec<Inserted> = hunks
                    .iter()
                    .zip(firsts)
                    .zip(&hroots)
                    .map(|((h, c), r)| Inserted {
                        id: ElemId::new(next.client, *c),
                        roots: (known && !h.insert.is_empty()).then(|| r.clone()),
                    })
                    .collect();
                clock = ids.next;
                if sprov.has(root) {
                    // what it inserts of no known root is its own root by the ID planned here: a
                    // later step may read it by that ID (`StepPlan::minted`)
                    step.minted |= k + 1 < batches.len()
                        && hunks
                            .iter()
                            .zip(&ins)
                            .any(|(h, x)| x.roots.is_none() && !h.insert.is_empty());
                    sprov.apply(root, live, hunks, &ins);
                }
                step.edits.push(edit);
                step.restores.push(known.then_some(hroots));
            }
            if let Some(after) = after {
                if !crate::beta_plant::planted("undo-steps-on-the-first-text") {
                    *live = after.into();
                }
            }
        }
        run_holds &= step.on_run;
        if run_holds {
            applied_so_far.push(applied_here);
        }
        steps.push(step);
    }
    Plan::Steps {
        steps: windows_after(steps),
        blocked: None,
    }
}

/// A planned step's applied hunks by root, each `(start, end, inserted)` in the text before that
/// step ([`run_given`]).
type AppliedHunks = Vec<(String, Vec<(usize, usize, usize)>)>;

/// A step's run's regions (U17, v1.20) as given, in the text before the request: their bounds,
/// in the text the request's steps before it leave, placed back through those steps' applied
/// hunks (`done`: per step, oldest first, by root, each hunk's `(start, end, inserted)` in the
/// text before that step); and whether one of those hunks touched one (inside it or at its edge:
/// the step is then entangled, as a carried batch that a step of its request touched is).
fn run_given(run: &[Region], done: &[AppliedHunks]) -> (Vec<(usize, usize)>, bool) {
    let mut out: Vec<(usize, usize)> = run.iter().map(|g| (g.start, g.end)).collect();
    let mut touched = false;
    for step in done.iter().rev() {
        for (root, hs) in step {
            // a walk over the hunks, by position in the text after the step: `k` the first hunk
            // not wholly before the last position, `grown` what the hunks before it grew the
            // text by
            let (mut k, mut grown, mut last) = (0, 0isize, 0);
            let walk = |p: usize, k: &mut usize, grown: &mut isize| {
                while let Some(&(a, b, ins)) = hs.get(*k) {
                    if (a as isize + *grown) as usize + ins >= p {
                        break;
                    }
                    *grown += ins as isize - (b - a) as isize;
                    *k += 1;
                }
            };
            for (g, (s, e)) in run.iter().zip(out.iter_mut()) {
                if g.root != *root {
                    continue;
                }
                // (regions come in order; one that doesn't walks again from the start)
                if *s < last {
                    (k, grown) = (0, 0);
                }
                last = *e;
                walk(*s, &mut k, &mut grown);
                let s0 = (*s as isize - grown) as usize;
                if let Some(&(a, _, ins)) = hs.get(k) {
                    let a2 = (a as isize + grown) as usize;
                    touched |= a2 <= *e && *s <= a2 + ins;
                }
                walk(*e, &mut k, &mut grown);
                let e0 = ((*e as isize - grown) as usize).max(s0);
                (*s, *e) = (s0, e0);
            }
        }
    }
    (out, touched)
}

/// Each planned step's windows after the request's last step (its inverse as carried through
/// the steps after it): where the request's one change leaves them.
fn windows_after(mut steps: Vec<StepPlan>) -> Vec<StepPlan> {
    for s in &mut steps {
        debug_assert_eq!(s.windows.len(), s.inverse.len(), "a window per region");
        for (w, g) in s.windows.iter_mut().zip(&s.inverse) {
            w.request.1 = (g.start, g.end);
        }
    }
    steps
}

/// Whether a request's steps commit one change each (test builds only): the reference the
/// differential row compares the merged change with ([`with_steps_applied_separately`]), or
/// the plant `steps-applied-separately`. Never in a build.
#[cfg(test)]
pub(crate) fn steps_applied_separately() -> bool {
    SEPARATELY.with(std::cell::Cell::get) || crate::beta_plant::planted("steps-applied-separately")
}

/// Outside test builds: a request is always one change.
#[cfg(not(test))]
#[inline]
pub(crate) fn steps_applied_separately() -> bool {
    false
}

#[cfg(test)]
thread_local! {
    static SEPARATELY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with this thread's requests committing one change per step, as before undo spec v1.15
/// (test builds: the differential row's reference session).
#[cfg(test)]
pub(crate) fn with_steps_applied_separately<R>(f: impl FnOnce() -> R) -> R {
    struct Back(bool);
    impl Drop for Back {
        fn drop(&mut self) {
            SEPARATELY.with(|c| c.set(self.0));
        }
    }
    let _back = Back(SEPARATELY.with(|c| c.replace(true)));
    f()
}

/// A request's planned steps as **one change** (U13: one log append): per root,
/// the edits [`merge_steps`] composed against the text before the request, and per edit, per
/// hunk, the roots its inserted characters put back (`None` for an edit whose every inserted
/// character is fresh). A run of fresh characters inside a hunk that also puts some back is a
/// [`Ids::fresh_piece`] (a region of unknown roots beside one of known roots).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct MergedSteps {
    pub edits: Vec<Edit>,
    pub restores: Vec<Option<Vec<Ids>>>,
}

/// One piece of a root's text while the steps are composed: a range of the text before the
/// request (`Orig`), or text a step inserted, with the root of each of its characters
/// (`New`; a fresh character's is a fresh piece).
#[derive(Debug, Clone)]
enum Seg {
    Orig(usize, usize),
    New(String, Ids),
}

impl Seg {
    fn len(&self) -> usize {
        match self {
            Seg::Orig(a, b) => b - a,
            Seg::New(t, _) => t.len(),
        }
    }

    /// Bytes `lo..hi` of it for each of `spans` (in order, on character boundaries; `None` for an
    /// empty one).
    fn cut(&self, u: Units, spans: &[(usize, usize)]) -> Vec<Option<Seg>> {
        match self {
            Seg::Orig(a, _) => spans
                .iter()
                .map(|&(lo, hi)| (lo < hi).then(|| Seg::Orig(a + lo, a + hi)))
                .collect(),
            Seg::New(t, ids) => spans
                .iter()
                .zip(ids.slices(u, t, spans))
                .map(|(&(lo, hi), ids)| (lo < hi).then(|| Seg::New(t[lo..hi].to_owned(), ids)))
                .collect(),
        }
    }

    /// Bytes `lo..hi` of it (`0 <= lo < hi <= len`, on character boundaries): the old way of
    /// [`Seg::cut`], one place.
    #[cfg(any(test, feature = "differential"))]
    fn cut_one(&self, u: Units, lo: usize, hi: usize) -> Seg {
        match self {
            Seg::Orig(a, _) => Seg::Orig(a + lo, a + hi),
            Seg::New(t, ids) => Seg::New(t[lo..hi].to_owned(), ids.slice(u, t, lo, hi)),
        }
    }
}

/// Replace bytes `start..end` of the text `segs` spell with `with` (when given): the old way of
/// [`splice_segs`], one place.
#[cfg(any(test, feature = "differential"))]
fn splice_one(u: Units, segs: &mut Vec<Seg>, start: usize, end: usize, with: Option<Seg>) {
    let mut pre: Vec<Seg> = Vec::with_capacity(segs.len() + 2);
    let mut post: Vec<Seg> = Vec::new();
    let mut at = 0usize;
    for s in segs.drain(..) {
        let (a, b) = (at, at + s.len());
        at = b;
        // the part before the range, and the part after it (both, for a piece spanning it)
        if a < start {
            let keep = start.min(b);
            pre.push(if keep == b {
                s.clone()
            } else {
                s.cut_one(u, 0, keep - a)
            });
        }
        if b > end {
            let from = end.max(a);
            post.push(if from == a {
                s
            } else {
                s.cut_one(u, from - a, b - a)
            });
        }
    }
    pre.extend(with);
    pre.extend(post);
    *segs = pre;
}

/// Replace places of the text `segs` spell: each of `cuts` (byte range, in order, not overlapping)
/// with its own piece (when given), in one pass over the pieces.
fn splice_segs(u: Units, segs: &mut Vec<Seg>, cuts: Vec<(usize, usize, Option<Seg>)>) {
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len() + 2 * cuts.len());
    let mut cuts = cuts.into_iter().peekable();
    // the end of the last cut taken: what is before it is gone
    let (mut gone, mut at) = (0usize, 0usize);
    for s in segs.drain(..) {
        let (a, b) = (at, at + s.len());
        at = b;
        // the parts of this piece that stay, and what goes in after each (`None`: the last)
        let mut parts: Vec<((usize, usize), Option<Seg>)> = Vec::new();
        let mut from = a.max(gone.min(b));
        while let Some((start, end, with)) = cuts.next_if(|c| c.0 < b) {
            loop_work!("undo steps: pieces and places", 1);
            parts.push(((from - a, start.max(from) - a), with));
            gone = end;
            from = end.min(b);
        }
        loop_work!("undo steps: pieces and places", 1);
        parts.push(((from - a, b - a), None));
        if let [((0, n), None)] = parts[..] {
            if n == b - a {
                out.push(s);
                continue;
            }
        }
        let kept: Vec<(usize, usize)> = parts.iter().map(|p| p.0).collect();
        for (piece, (_, with)) in s.cut(u, &kept).into_iter().zip(parts) {
            out.extend(piece);
            out.extend(with);
        }
    }
    // what goes in at the text's end
    out.extend(cuts.filter_map(|c| c.2));
    *segs = out;
}

/// Compose a request's planned `steps` (each one's edits canonical, in the coordinates of the
/// text before that step) into one change on `texts` (the text before the request): per root,
/// the canonical hunks that turn its text before the request into its text after the last
/// step, each inserted character carrying the root its step put back, or fresh. Text one step
/// inserts and a later step deletes is in neither (it never exists); everything else is
/// exactly what the steps applied one by one would leave, character for character and root
/// for root (`session::undo_atomic_tests`, the differential row).
pub(crate) fn merge_steps(
    u: Units,
    texts: &[(&'static str, crate::SharedText)],
    steps: &[StepPlan],
) -> MergedSteps {
    let mut out = MergedSteps::default();
    for (name, before) in texts {
        let touched = steps
            .iter()
            .any(|s| s.edits.iter().any(|e| e.root() == *name));
        if !touched {
            continue;
        }
        let mut segs = match before.is_empty() {
            true => Vec::new(),
            false => vec![Seg::Orig(0, before.len())],
        };
        for s in steps {
            for (e, restores) in s.edits.iter().zip(&s.restores) {
                let Edit::Text { root, hunks } = e else {
                    unreachable!("a text step's edits are text edits")
                };
                if root.as_str() != *name {
                    continue;
                }
                // every hunk's offsets are on the text before the step
                let mut cuts = Vec::with_capacity(hunks.len());
                for (k, h) in hunks.iter().enumerate() {
                    let with = (!h.insert.is_empty()).then(|| {
                        let given = restores.as_ref().map(|r| &r[k]);
                        let roots = match given {
                            Some(r) if !r.is_empty() => {
                                debug_assert_eq!(r.bytes(), h.insert.len(), "roots fit the insert");
                                r.clone()
                            }
                            _ => Ids::fresh_piece(u, &h.insert),
                        };
                        Seg::New(h.insert.clone(), roots)
                    });
                    cuts.push((h.start, h.end, with));
                }
                // the old way: back to front, each hunk spliced alone
                old_way! {
                    for (start, end, with) in cuts.into_iter().rev() {
                        splice_one(u, &mut segs, start, end, with);
                    }
                    continue;
                }
                splice_segs(u, &mut segs, cuts);
            }
        }
        // the hunks: between consecutive surviving pieces of the text before
        let mut hunks: Vec<Hunk> = Vec::new();
        let mut roots: Vec<Ids> = Vec::new();
        let (mut pos, mut text, mut ids) = (0usize, String::new(), Ids::default());
        let flush = |upto: usize,
                     pos: usize,
                     text: &mut String,
                     ids: &mut Ids,
                     hunks: &mut Vec<Hunk>,
                     roots: &mut Vec<Ids>| {
            if upto > pos || !text.is_empty() {
                hunks.push(Hunk {
                    start: pos,
                    end: upto,
                    insert: std::mem::take(text),
                });
                roots.push(std::mem::take(ids));
            }
        };
        for s in segs {
            match s {
                Seg::Orig(a, b) => {
                    flush(a, pos, &mut text, &mut ids, &mut hunks, &mut roots);
                    pos = b;
                }
                Seg::New(t, r) => {
                    text.push_str(&t);
                    ids.extend(&r);
                }
            }
        }
        flush(
            before.len(),
            pos,
            &mut text,
            &mut ids,
            &mut hunks,
            &mut roots,
        );
        if crate::beta_plant::planted("merge-drops-hunk") && hunks.len() >= 2 {
            hunks.pop();
            roots.pop();
        }
        if crate::beta_plant::planted("merge-wrong-root") {
            plant_wrong_root(u, &hunks, &mut roots);
        }
        if hunks.is_empty() {
            continue;
        }
        let known = roots.iter().any(|r| r.runs().iter().any(|x| !x.is_fresh()));
        out.edits.push(Edit::Text {
            root: (*name).to_owned(),
            hunks,
        });
        out.restores.push(known.then_some(roots));
    }
    out
}

/// The plant `merge-wrong-root` (test builds): the first character the merged change puts
/// back gets a root no element has.
fn plant_wrong_root(u: Units, hunks: &[Hunk], roots: &mut [Ids]) {
    for (h, r) in hunks.iter().zip(roots.iter_mut()) {
        let chars = r.chars(u, &h.insert);
        let Some(k) = chars.iter().position(|c| c.client != FRESH_CLIENT) else {
            continue;
        };
        let mut wrong = chars;
        wrong[k] = ElemId::new(wrong[k].client, wrong[k].clock + (1 << 30));
        *r = Ids::from_chars(u, &h.insert, &wrong);
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "r";

    /// `plan` with no provenance map and regions of unknown roots: v1.7's merge, which these
    /// tests pin (by root is the session's, `tests/history.rs`).
    fn plan_v17(
        texts: &[(&'static str, crate::SharedText)],
        batches: Vec<Batch>,
        mode: Mode,
    ) -> Plan {
        plan(
            texts,
            Prov::empty(Units::Utf16),
            ElemId::new(9, 0),
            IdOrder::Yrs,
            batches,
            mode,
        )
    }

    fn batch(before: &str, after: &str) -> Batch {
        let hs = diff::hunks(before, after);
        Batch {
            seq: 1,
            on_behalf_of: None,
            regions: Arc::new(Region::of_change(R, before, &hs, None)),
            touched: false,
            made: Made::Held,
            run: Run::Off,
            cached: true,
        }
    }

    fn carry(b: &mut Batch, old: &str, new: &str) {
        b.transform(R, &Moves::of(&diff::hunks(old, new)));
    }

    fn texts(t: &str) -> crate::SharedTexts {
        vec![(R, crate::shared_text(t.to_owned()))]
    }

    fn undone(live: &str, b: Batch, mode: Mode) -> (String, Vec<ConflictRegion>) {
        match plan_v17(&texts(live), vec![b], mode) {
            Plan::Steps { steps, blocked } => {
                assert!(blocked.is_none(), "blocked: {blocked:?}");
                let s = &steps[0];
                let out = match s.edits.first() {
                    Some(Edit::Text { hunks, .. }) => diff::apply(live, hunks),
                    None => live.to_owned(),
                    Some(e) => panic!("not a text edit: {e:?}"),
                };
                (out, s.skipped.clone())
            }
            Plan::Conflict { conflicts, .. } => (live.to_owned(), conflicts),
        }
    }

    fn step(root: &str, hunks: Vec<Hunk>, restores: Option<Vec<Ids>>) -> StepPlan {
        StepPlan {
            edits: vec![Edit::Text {
                root: root.into(),
                hunks,
            }],
            restores: vec![restores],
            inverse: Vec::new(),
            skipped: Vec::new(),
            windows: Vec::new(),
            entangled: false,
            touched_later: false,
            shrunk: false,
            run: Vec::new(),
            on_run: false,
            minted: false,
        }
    }

    fn h(start: usize, end: usize, insert: &str) -> Hunk {
        Hunk {
            start,
            end,
            insert: insert.into(),
        }
    }

    /// A step of known roots (it puts back `hello ` as elements 3:0..) and, after it, a step of
    /// unknown roots (its `WORLD` fresh) merge into one hunk on the text before both: the
    /// restored characters keep their roots, the fresh ones are a fresh piece.
    #[test]
    fn merge_keeps_fresh_pieces_beside_restored() {
        let u = Units::Utf16;
        let restored = Ids::fresh(u, "hello ", ElemId::new(3, 0));
        let steps = [
            step(R, vec![h(0, 0, "hello ")], Some(vec![restored])),
            step(R, vec![h(6, 11, "WORLD")], None),
        ];
        let m = merge_steps(u, &texts("world\n"), &steps);
        assert_eq!(
            m.edits,
            [Edit::Text {
                root: R.into(),
                hunks: vec![h(0, 5, "hello WORLD")],
            }]
        );
        let roots = m.restores[0]
            .as_ref()
            .expect("known: a character is put back");
        let runs = roots[0].runs();
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert_eq!((runs[0].bytes, runs[0].start), (6, ElemId::new(3, 0)));
        assert!(runs[1].is_fresh() && runs[1].bytes == 5, "{runs:?}");
    }

    /// Only a plan with a step that minted IDs depends on the undoer's next clock
    /// ([`StepPlan::minted`]): `def` made `XYZ` (B, client 8), then the space before it taken
    /// out (A), both undone in one request. With A's roots known, the space comes back as its
    /// root (7:3) and B's step reads that: the plan is the same from any clock, and minted
    /// nothing. With A's roots unknown, the space comes back fresh, its own root by the ID planned
    /// for it, at B's window's start (pulled in, O3: clean); B's step reads that ID into its
    /// regions' roots, so the plan moves with the clock, and its first step says it minted.
    #[test]
    fn only_a_plan_that_minted_ids_depends_on_the_clock() {
        use crate::session::prov::Run as Elems;
        let u = Units::Utf16;
        let id = ElemId::new;
        let (made, live) = ("abc XYZ\n", "abcXYZ\n");
        // the live text's elements: the import's (client 7) and B's (client 8), each its own root
        let run = |t: &str, at: ElemId| Elems {
            bytes: t.len() as u32,
            units: t.len() as u64,
            id: at,
            root: None,
        };
        let prov = Prov::build(
            u,
            vec![(
                R,
                live,
                vec![
                    run("abc", id(7, 0)),
                    run("XYZ", id(8, 0)),
                    run("\n", id(7, 7)),
                ],
            )],
        );
        let of = |seq, regions| Batch {
            seq,
            on_behalf_of: None,
            regions: Arc::new(regions),
            touched: false,
            made: Made::Held,
            run: Run::Off,
            cached: true,
        };
        let b_roots = (
            Ids::fresh(u, "def", id(7, 4)),
            Ids::fresh(u, "XYZ", id(8, 0)),
        );
        let mut b = of(
            1,
            Region::of_change(R, "abc def\n", &[h(4, 7, "XYZ")], Some(vec![b_roots])),
        );
        carry(&mut b, made, live);
        let a_roots = (Ids::fresh(u, " ", id(7, 3)), Ids::default());
        for known in [true, false] {
            let a = of(
                2,
                Region::of_change(
                    R,
                    made,
                    &[h(3, 4, "")],
                    known.then(|| vec![a_roots.clone()]),
                ),
            );
            let at = |clock| {
                let p = plan(
                    &texts(live),
                    prov.clone(),
                    id(9, clock),
                    IdOrder::Yrs,
                    vec![a.clone(), b.clone()],
                    Mode::All,
                );
                match p {
                    Plan::Steps {
                        steps,
                        blocked: None,
                    } if steps.len() == 2 => steps,
                    p => panic!("control: both steps planned, known {known}: {p:?}"),
                }
            };
            let (now, moved) = (at(0), at(5));
            let mut text = live.to_owned();
            for s in &now {
                if let Some(Edit::Text { hunks, .. }) = s.edits.first() {
                    text = diff::apply(&text, hunks);
                }
            }
            assert_eq!(
                text, "abc def\n",
                "control: the request undoes both, known {known}"
            );
            let minted: Vec<bool> = now.iter().map(|s| s.minted).collect();
            match known {
                true => {
                    assert_eq!(minted, [false, false], "row: known roots mint nothing");
                    assert_eq!(now, moved, "row: a plan that minted nothing is any clock's");
                }
                false => {
                    assert_eq!(minted, [true, false], "row: the fresh space is minted");
                    assert_ne!(now, moved, "control: a minted ID is read by the later step");
                }
            }
        }
    }

    /// Text one step inserts and a later step deletes is in no hunk; a merge of steps that
    /// leave the text as it was is no edit at all; a step's hunks far apart stay two hunks.
    #[test]
    fn merge_leaves_out_what_a_later_step_deleted() {
        let u = Units::Utf16;
        let x = Ids::fresh(u, "X", ElemId::new(9, 0));
        let steps = [
            step(R, vec![h(1, 1, "X")], Some(vec![x])),
            step(R, vec![h(1, 2, "")], None),
        ];
        let m = merge_steps(u, &texts("ab\n"), &steps);
        assert!(m.edits.is_empty(), "{m:?}");
        let steps = [
            step(R, vec![h(0, 1, "A")], None),
            step(R, vec![h(1, 2, "Z"), h(3, 4, "C")], None),
            step(R, vec![h(1, 2, "")], None),
        ];
        let m = merge_steps(u, &texts("abcd\n"), &steps);
        assert_eq!(
            m.edits,
            [Edit::Text {
                root: R.into(),
                hunks: vec![h(0, 2, "A"), h(3, 4, "C")],
            }]
        );
        assert!(m.restores[0].is_none(), "every character fresh: {m:?}");
    }

    #[test]
    fn a_region_per_canonical_hunk() {
        let b = batch("a\nb\nc\nd\ne\n", "a\nB\nc\nd\nE\n");
        assert_eq!(b.regions.len(), 2);
        assert_eq!((b.regions[0].start, b.regions[0].end), (2, 3));
        assert_eq!((b.regions[1].start, b.regions[1].end), (8, 9));
        assert_eq!(b.regions[1].before, "e");
    }

    #[test]
    fn partial_skips_exactly_what_all_or_nothing_reports() {
        let before = "one\ntwo\nthree\nfour\n";
        let after = "ONE\ntwo\nthree\nFOUR\n";
        let live = "ONE\ntwo\nthree\nFOxUR\n"; // someone edits inside the second region
        let mut b = batch(before, after);
        carry(&mut b, after, live);
        let all = match plan_v17(&texts(live), vec![b.clone()], Mode::All) {
            Plan::Conflict { step: 1, conflicts } => conflicts,
            p => panic!("{p:?}"),
        };
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].range, 14..19);
        assert_eq!(all[0].lines, (4, 4));
        let (out, skipped) = undone(live, b, Mode::Partial);
        assert_eq!(skipped, all);
        assert_eq!(out, "one\ntwo\nthree\nFOxUR\n");
        // an insertion touching a region's edge is O3: no conflict
        let mut b = batch(before, after);
        carry(&mut b, after, "ONE\ntwo\nthree\nFOUR!\n");
        let (out, skipped) = undone("ONE\ntwo\nthree\nFOUR!\n", b, Mode::All);
        assert!(skipped.is_empty());
        assert_eq!(out, "one\ntwo\nthree\nfour!\n");
    }

    #[test]
    fn eof_rule_uses_the_whole_doc_base() {
        // B deletes the last line, someone appends: undo lands, theirs first (U12)
        let mut b = batch("a\nx\n", "a\n");
        carry(&mut b, "a\n", "a\ny\n");
        assert_eq!(undone("a\ny\n", b, Mode::All).0, "a\ny\nx\n");
        // B deletes the whole doc, someone appends: the base is "", so it conflicts (m11)
        let mut b = batch("x\n", "");
        carry(&mut b, "", "y\n");
        let (out, c) = undone("y\n", b, Mode::All);
        assert_eq!(out, "y\n");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].kind, ConflictKind::Overlap);
    }

    #[test]
    fn shared_edge_insert_goes_to_the_left_region_only() {
        let mut b = batch("a\nX\nb\nY\nc\n", "a\n1\nb\n2\nc\n");
        assert_eq!(b.regions.len(), 2);
        // someone deletes what separated them: the regions touch at 3
        carry(&mut b, "a\n1\nb\n2\nc\n", "a\n12\nc\n");
        assert_eq!((b.regions[0].end, b.regions[1].start), (3, 3));
        assert!(!b.regions[0].tainted && !b.regions[1].tainted);
        // someone inserts "Z" at the shared edge: the left region takes it
        carry(&mut b, "a\n12\nc\n", "a\n1Z2\nc\n");
        assert_eq!((b.regions[0].start, b.regions[0].end), (2, 4));
        assert_eq!((b.regions[1].start, b.regions[1].end), (4, 5));
    }

    #[test]
    fn a_deletion_across_an_edge_taints() {
        let mut b = batch("abc def ghi", "abc DEF ghi");
        carry(&mut b, "abc DEF ghi", "abc DEghi");
        assert!(b.regions[0].tainted);
        let (_, c) = undone("abc DEghi", b, Mode::All);
        assert_eq!(c[0].kind, ConflictKind::Taint);
        assert_eq!(c[0].ours, "def");
    }

    #[test]
    fn inverse_regions_redo_exactly_what_was_undone() {
        let before = "one\ntwo\nthree\n";
        let after = "ONE\ntwo\nTHREE\n";
        let live = "ONE\ntwo\nTHxREE\n";
        let mut b = batch(before, after);
        carry(&mut b, after, live);
        let Plan::Steps { steps, .. } = plan_v17(&texts(live), vec![b], Mode::Partial) else {
            panic!()
        };
        let Edit::Text { hunks, .. } = &steps[0].edits[0] else {
            panic!("not a text edit")
        };
        let undone = diff::apply(live, hunks);
        assert_eq!(undone, "one\ntwo\nTHxREE\n");
        assert_eq!(steps[0].inverse.len(), 1); // the skipped region isn't redone
        let redo = Batch {
            seq: 2,
            on_behalf_of: None,
            regions: Arc::new(steps[0].inverse.clone()),
            touched: false,
            made: Made::Held,
            run: Run::Off,
            cached: true,
        };
        let Plan::Steps { steps, .. } = plan_v17(&texts(&undone), vec![redo], Mode::All) else {
            panic!()
        };
        let Edit::Text { hunks, .. } = &steps[0].edits[0] else {
            panic!("not a text edit")
        };
        assert_eq!(diff::apply(&undone, hunks), live);
    }

    // ----- revert is at least as conservative as undo -----

    use crate::session::carry::RevertIndex;
    use crate::store::{RecordHunk, RecordRoot, RevertRecord, RootShape};
    use proptest::prelude::*;

    /// The revert side of a change: its record, the revert index it is staged in, and the
    /// shapes of every later change (what the store keeps).
    struct Rev {
        rec: RevertRecord,
        ix: RevertIndex,
        log: Vec<(Seq, Vec<RootShape>)>,
    }

    /// The change `before -> hunks`, as an undo batch, a revert record, and staged in a
    /// fresh revert index as change 1 (as a session does).
    fn change(before: &str, hunks: &[Hunk]) -> (Batch, Rev) {
        let hunks = diff::coalesce(hunks.to_vec());
        let regions = Region::of_change(R, before, &hunks, None);
        let after = diff::apply(before, &hunks);
        let rec = RevertRecord {
            author: "a".into(),
            on_behalf_of: None,
            at_ms: 0,
            roots: vec![RecordRoot {
                root: R.into(),
                empty_after: after.is_empty(),
                hunks: hunks
                    .iter()
                    .map(|h| RecordHunk {
                        start: h.start as u64,
                        end: h.end as u64,
                        insert: h.insert.clone(),
                        deleted: before[h.start..h.end].to_owned(),
                        redacted: false,
                        replaced_gone: false,
                        roots: None,
                    })
                    .collect(),
            }],
            elems: Vec::new(),
        };
        let mut ix = RevertIndex::empty_for_tests();
        ix.stage(
            &regions
                .iter()
                .map(|g| (g.root.clone(), g.start, g.end))
                .collect::<Vec<_>>(),
        );
        ix.bind(&[1]);
        let b = Batch {
            seq: 1,
            on_behalf_of: None,
            regions: Arc::new(regions),
            touched: false,
            made: Made::Held,
            run: Run::Off,
            cached: true,
        };
        (
            b,
            Rev {
                rec,
                ix,
                log: Vec::new(),
            },
        )
    }

    /// Carry both through a later change to `live` (canonical hunks).
    fn later(b: &mut Batch, rv: &mut Rev, live: &mut String, hunks: &[Hunk]) {
        b.transform(R, &Moves::of(hunks));
        rv.ix.carry(R, hunks);
        let seq = rv.log.len() as Seq + 2;
        rv.log.push((
            seq,
            vec![RootShape {
                root: R.into(),
                hunks: hunks
                    .iter()
                    .map(|h| (h.start as u64, h.end as u64, h.insert.len() as u64))
                    .collect(),
            }],
        ));
        *live = diff::apply(live, hunks);
    }

    /// Conflicting regions of undoing `b` / reverting `rec` on `live` (all or nothing), as
    /// `(range, kind)`, or the edits when clean.
    fn outcome(live: &str, b: Batch) -> Result<Vec<Edit>, Vec<(Range<usize>, ConflictKind)>> {
        match plan_v17(&texts(live), vec![b], Mode::All) {
            Plan::Steps { mut steps, .. } => Ok(steps.pop().map(|s| s.edits).unwrap_or_default()),
            Plan::Conflict { conflicts, .. } => {
                Err(conflicts.into_iter().map(|c| (c.range, c.kind)).collect())
            }
        }
    }

    /// The revert of change 1, as a session plans it: replayed, and the edges checked
    /// against the index's.
    fn reverted(rv: &mut Rev) -> Batch {
        let carried = replay_record(&rv.rec.shape(), &rv.log);
        assert_eq!(
            carried.iter().map(Carried::edges).collect::<Vec<_>>(),
            rv.ix.edges(1).expect("record 1"),
            "replayed edges = the index's"
        );
        Batch {
            seq: 1,
            on_behalf_of: None,
            regions: Arc::new(revert_regions(&rv.rec, carried)),
            touched: false,
            made: Made::Held,
            run: Run::Off,
            cached: true,
        }
    }

    /// C7a's edge case: two regions of a change come to touch, someone inserts at the
    /// shared edge, then a deletion crosses the right region's (corrected) start without
    /// touching the rest of it. Undo taints both regions; revert must too.
    #[test]
    fn revert_taints_the_right_region_at_a_crossed_shared_edge() {
        // the right hunk is wider than the change (an explicit `edit`): "2abQ" -> "2abc"
        let before = "x--2abQ\n";
        let h = |s: usize, e: usize, t: &str| Hunk {
            start: s,
            end: e,
            insert: t.into(),
        };
        let (mut b, mut rv) = change(before, &[h(0, 1, "L"), h(3, 7, "2abc")]);
        let mut live = "L--2abc\n".to_owned();
        later(&mut b, &mut rv, &mut live, &[h(1, 3, "")]); // "L2abc": they touch
        later(&mut b, &mut rv, &mut live, &[h(1, 1, "Z")]); // "LZ2abc": at the shared edge
        later(&mut b, &mut rv, &mut live, &[h(1, 3, "")]); // "Labc": across it
        assert_eq!(live, "Labc\n");
        let undo = outcome(&live, b.clone()).unwrap_err();
        assert_eq!(
            undo,
            vec![(0..1, ConflictKind::Taint), (1..4, ConflictKind::Taint)]
        );
        let r = outcome(&live, reverted(&mut rv)).unwrap_err();
        assert_eq!(r, undo);
        // --partial: nothing is clean, so nothing applies (the right region was applied before)
        let p = plan_v17(&texts(&live), vec![reverted(&mut rv)], Mode::Partial);
        assert!(
            matches!(&p, Plan::Steps { steps, blocked: Some(c) } if steps.is_empty() && c.len() == 2),
            "{p:?}"
        );
    }

    /// One drawn later change: `(how, which, position, deleted, inserted)`. `how` 0: at a
    /// random position; 1: at an edge of one of the change's regions (± 1); 2: delete
    /// exactly what separates two regions (so they come to touch). The edges come from the
    /// undo batch's bounds, so histories reach touching regions, insertions at shared edges
    /// and deletions across them often.
    type Draw = (u8, u8, u16, u8, String);

    fn draws() -> impl Strategy<Value = Vec<Draw>> {
        prop::collection::vec(
            (0u8..3, any::<u8>(), any::<u16>(), 0u8..4, "[xyz\n]{0,2}"),
            1..3,
        )
    }

    /// Canonical hunks for `text` from draws, anchored on `regions` (none: all random).
    fn canonical(text: &str, regions: &[Region], raw: &[Draw]) -> Vec<Hunk> {
        let len = text.len();
        let n = regions.len().max(1);
        let mut pts: Vec<(usize, usize, String)> = Vec::new();
        for (how, which, pos, del, ins) in raw {
            let g = regions.get(*which as usize % n);
            let (s, e, ins) = match (how, g) {
                (1, Some(g)) => {
                    let edge = if pos % 2 == 0 { g.start } else { g.end };
                    let s = match pos % 3 {
                        0 => edge,
                        1 => edge.saturating_sub(1),
                        _ => edge + 1,
                    }
                    .min(len);
                    (s, (s + *del as usize).min(len), ins.clone())
                }
                (2, Some(g)) => match regions.get(*which as usize % n + 1) {
                    Some(next) if next.start > g.end => (g.end, next.start, String::new()),
                    _ => continue,
                },
                _ => {
                    let s = *pos as usize % (len + 1);
                    (s, (s + *del as usize).min(len), ins.clone())
                }
            };
            pts.push((s, e, ins));
        }
        pts.sort_by_key(|x| (x.0, x.1));
        let mut out: Vec<Hunk> = Vec::new();
        for (s, e, ins) in pts {
            if out.last().is_some_and(|l| s <= l.end) || (s == e && ins.is_empty()) {
                continue;
            }
            out.push(Hunk {
                start: s,
                end: e,
                insert: ins,
            });
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2048))]
        /// For random histories, reverting a change conflicts on every region undoing it
        /// conflicts on (same change, same live text), and when neither conflicts they
        /// make the same edit.
        #[test]
        fn revert_conflicts_are_a_superset_of_undos(
            before in "[ab\n]{0,10}",
            first in prop::collection::vec((any::<u16>(), 0u8..4, "[ab\n]{0,3}"), 1..4),
            rest in prop::collection::vec(draws(), 0..10),
        ) {
            let first: Vec<Draw> = first.into_iter().map(|(p, d, i)| (0, 0, p, d, i)).collect();
            let hunks = canonical(&before, &[], &first);
            prop_assume!(!hunks.is_empty());
            let (mut b, mut rv) = change(&before, &hunks);
            let mut live = diff::apply(&before, &diff::coalesce(hunks));
            for raw in &rest {
                let hs = canonical(&live, &b.regions, raw);
                later(&mut b, &mut rv, &mut live, &hs);
            }
            let undo = outcome(&live, b);
            let rv = outcome(&live, reverted(&mut rv));
            match (&undo, &rv) {
                (Ok(u), Ok(r)) => prop_assert_eq!(u, r),
                (Ok(_), Err(_)) => {}
                (Err(u), Ok(_)) => prop_assert!(false, "undo conflicts {:?}, revert is clean", u),
                (Err(u), Err(r)) => {
                    for (range, kind) in u {
                        prop_assert!(
                            r.iter().any(|(rr, rk)| rr == range && (rk == kind || *rk == ConflictKind::Taint)),
                            "undo conflict {:?} {:?} missing from revert's {:?}", range, kind, r
                        );
                    }
                }
            }
        }
    }
}
