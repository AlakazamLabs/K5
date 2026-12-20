//! The live-edit rebase (E-LIVE, `edit_at_base`; kit v0.9.7): carry a text change made at an
//! older version through the changes applied since, positionally, with deterministic
//! tie-breaks. The server ([`crate::session::Session::edit_at_base`]) and the JS client
//! (`client/`) apply the same rules, so both compute the same text. Pure functions over
//! [`Hunk`]s (canonical, UTF-8 byte offsets); shared test vectors pin them for the client.
//!
//! **Roles.** A change is carried through another one that was applied first:
//! - [`rebase_ours`] (the server, and the client for its own pending change): ours was made
//!   later, so at a tie ours goes **after** theirs (rule 3: the change the server applied
//!   first stays on the left). A conflict (rule 4 (b)) refuses ours.
//! - [`rebase_incoming`] (the client mirror): an incoming server change carried through the
//!   client's own pending change. The incoming one was applied first on the server, so at a
//!   tie it goes **before** (Bias::Before, "left"). Never refuses (a pending change that
//!   conflicts is refused by the server, and the client rolls it back).
//!
//! **The rules** (amendment E-LIVE r2):
//! - two inserts at one point: the first applied stays left (rule 3);
//! - deletion vs deletion: no conflict; what the other already deleted is a no-op (4 (a));
//! - a conflict only when ours' **replacement** (a delete plus an insert) intersects a range
//!   the other deleted (or replaced), or ours **inserts strictly inside** a range the other
//!   deleted (4 (b)), under **both** tie-break placements (r2.3 S3: wherever a tie put it
//!   among others' insertions at its point; an insertion at either edge never conflicts);
//! - others' inserted text is never deleted: a deletion over it is split around it, and a
//!   replacement's text goes at the **left end** of its original range, before the
//!   surviving insertions (rule 5).
//!
//! Positions of surviving characters move as [`super::position::transform`] moves them; the
//! points and ranges of a change move by [`map_point`] and [`map_range`], defined from it.
//!
//! **Each hunk is carried as sent (r2.3; r2.2's rule (1) withdrawn).** A change keeps its
//! hunks' identities through every step ([`Carried`]): an insertion that comes to touch a
//! deletion of the same change stays an insertion, and the pieces of a replacement that
//! rule 5 split stay that replacement's. Rule 4 judges each hunk by what it was when sent,
//! so a deletion of text someone else replaced never bounces because ours' own insertion came
//! to touch it, and a split replacement still competes with a replacement of its split-off
//! part. Only the result is made canonical, to be applied. The server and the client mirror
//! must both carry this way: re-canonicalizing on one side only makes them disagree.

use std::collections::HashSet;

use crate::text::diff::{self, Hunk};
use crate::text::lines;

/// Where a rebase found competing text (rule 4 (b)): our hunk's range (in the coordinates
/// of the text before the change it met), and the other change's hunk it met.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveConflict {
    /// Which of ours: its index among our hunks as sent (canonical; r2.3: hunks keep their
    /// identities through every step).
    pub ours: usize,
    /// Our hunk's deleted range (or insertion point, `start == end`) where it met theirs, in
    /// the coordinates of the text before theirs, and the text it inserts.
    pub start: usize,
    pub end: usize,
    pub insert: String,
    /// Theirs: the step (index of the change, from 0) and the hunk's range.
    pub step: usize,
    pub theirs_start: usize,
    pub theirs_end: usize,
    /// `replacement` (4 (b) i), `insert_inside_deleted` (4 (b) ii), or `deleted_text_back` or
    /// `deletion_joins_words` (the
    /// server's check of deletions).
    pub why: &'static str,
}

/// One of our hunks while it is carried: its insertion point (the left end of its original
/// range) and text, and what is left of its deleted range, as pieces.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    at: usize,
    /// Where its insertion would be with the other tie-break (`Bias::Left`, before others'
    /// insertions at its point), carried the same way (r2.3 S3); `at` is its placement.
    lo: usize,
    insert: String,
    dels: Vec<(usize, usize)>,
    /// Both a deletion and an insertion originally (rule 4 (b) i).
    replacement: bool,
    /// Its index in the hunks given.
    index: usize,
}

/// The planted faults (`crate::differential::LiveMutant`): never compiled into a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mutant {
    TieLeftForOurs,
    DeleteSwallowsInsert,
    O5ForLive,
    ReplacementTextPlacedRight,
    DeleteDeleteConflicts,
    RecanonServerOnly,
    RecanonBothSides,
    InsideByTieBreak,
    TextBackUnsaid,
    JoinedWordsUnsaid,
}

#[cfg(any(test, feature = "differential"))]
fn mutant() -> Option<Mutant> {
    use crate::differential::LiveMutant as L;
    crate::differential::live_mutant().and_then(|m| match m {
        L::TieLeftForOurs => Some(Mutant::TieLeftForOurs),
        L::DeleteSwallowsInsert => Some(Mutant::DeleteSwallowsInsert),
        L::O5ForLive => Some(Mutant::O5ForLive),
        L::ReplacementTextPlacedRight => Some(Mutant::ReplacementTextPlacedRight),
        L::DeleteDeleteConflicts => Some(Mutant::DeleteDeleteConflicts),
        L::RecanonServerOnly => Some(Mutant::RecanonServerOnly),
        L::RecanonBothSides => Some(Mutant::RecanonBothSides),
        L::InsideByTieBreak => Some(Mutant::InsideByTieBreak),
        L::TextBackUnsaid => Some(Mutant::TextBackUnsaid),
        L::JoinedWordsUnsaid => Some(Mutant::JoinedWordsUnsaid),
        // the client model's and the window's, not the rebase's
        L::OwnChangeInWindow | L::WindowHoldsExpandedHunks => None,
    })
}

#[cfg(not(any(test, feature = "differential")))]
#[inline(always)]
fn mutant() -> Option<Mutant> {
    None
}

/// Where an insertion point `at` (of the text before `theirs`) goes when `theirs` (canonical)
/// is applied. `after`: at a tie (theirs inserts at `at`, or replaces a range starting at
/// `at`), ours goes after theirs' inserted text; else before it. A point strictly inside a
/// range theirs deleted goes after theirs' inserted text there (the server puts a
/// replacement's text at the left end, before what others inserted: rule 5).
pub fn map_point(at: usize, theirs: &[Hunk], after: bool) -> usize {
    let mut delta: isize = 0;
    let shift = |p: usize, d: isize| (p as isize + d) as usize;
    for t in theirs {
        let (ts, te, j) = (t.start, t.end, t.insert.len());
        if at < ts {
            break;
        }
        if ts == te {
            // a pure insertion at `at`: the tie
            if at == ts && !after {
                break;
            }
            delta += j as isize;
            continue;
        }
        if at == ts {
            return if after {
                shift(ts, delta) + j
            } else {
                shift(ts, delta)
            };
        }
        if at < te {
            return shift(ts, delta) + j;
        }
        delta += j as isize - (te - ts) as isize;
    }
    shift(at, delta)
}

/// What survives of the deleted range `[a, b)` (of the text before `theirs`) once `theirs`
/// is applied: the characters theirs didn't delete, as ranges of the text after it, split
/// around every insertion of theirs, which they never cover (rule 5; 4 (a): a part theirs
/// already deleted is gone).
pub fn map_range(a: usize, b: usize, theirs: &[Hunk]) -> Vec<(usize, usize)> {
    let shift = |p: usize, d: isize| (p as isize + d) as usize;
    let swallow = mutant() == Some(Mutant::DeleteSwallowsInsert);
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut delta: isize = 0;
    // the next character of [a, b) not yet placed, and (planted only) the start of a piece
    // kept open across an insertion
    let mut cur = a;
    let mut open: Option<usize> = None;
    for t in theirs {
        let (ts, te) = (t.start, t.end);
        let grow = t.insert.len() as isize - (te - ts) as isize;
        if te <= cur && (ts < cur || ts == te) {
            // wholly before what's left (an insertion at `cur` lands before it)
            delta += grow;
            continue;
        }
        if ts >= b {
            break;
        }
        if swallow && ts == te {
            // planted: the deletion runs on over the insertion
            open.get_or_insert(shift(cur, delta));
            delta += grow;
            continue;
        }
        // theirs meets [cur, b): the part before it survives; its deletion is gone, its
        // insertion stays out of ours
        let start = open.take().unwrap_or(shift(cur, delta));
        if ts > cur || start < shift(cur, delta) {
            out.push((start, shift(ts.max(cur), delta)));
        }
        delta += grow;
        cur = cur.max(te);
    }
    if cur < b || open.is_some() {
        let start = open.take().unwrap_or(shift(cur, delta));
        out.push((start, shift(b.max(cur), delta)));
    }
    out.retain(|(s, e)| s < e);
    // adjacent pieces (no insertion between them) are one
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (s, e) in out {
        match merged.last_mut() {
            Some(l) if l.1 == s => l.1 = e,
            _ => merged.push((s, e)),
        }
    }
    merged
}

fn pieces(hunks: &[Hunk]) -> Vec<Piece> {
    hunks
        .iter()
        .enumerate()
        .map(|(index, h)| Piece {
            at: h.start,
            lo: h.start,
            insert: h.insert.clone(),
            dels: if h.start < h.end {
                vec![(h.start, h.end)]
            } else {
                Vec::new()
            },
            replacement: h.start < h.end && !h.insert.is_empty(),
            index,
        })
        .collect()
}

/// Back to canonical hunks: each piece's insertion at its point (joined with a deletion
/// starting there), its other deletions as their own hunks; sorted, touching hunks joined.
fn hunks_of(ps: Vec<Piece>) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    for p in ps {
        let mut dels = p.dels.into_iter().peekable();
        if !p.insert.is_empty() {
            let end = match dels.peek() {
                Some(&(s, e)) if s == p.at => {
                    dels.next();
                    e
                }
                _ => p.at,
            };
            out.push(Hunk {
                start: p.at,
                end,
                insert: p.insert,
            });
        }
        for (s, e) in dels {
            out.push(Hunk {
                start: s,
                end: e,
                insert: String::new(),
            });
        }
    }
    // stable: pieces are in order, and a piece's own hunks are; ties keep that order
    out.sort_by_key(|h| (h.start, h.end > h.start));
    diff::coalesce(out)
}

/// Point `x` (of the text before `theirs`) is strictly inside a range `theirs` deletes: the
/// characters on both sides of it are deleted.
fn inside_deleted(x: usize, theirs: &[Hunk]) -> bool {
    theirs.iter().any(|t| t.start < x && x < t.end)
}

/// The other change's hunks, laid out so each piece of ours reads only the ones near it, found by a
/// search, and takes how far all the ones before moved it as one sum.
struct Theirs<'a> {
    hunks: &'a [Hunk],
    /// `[k]`: how far the first `k` move what is after them.
    moved: Vec<isize>,
    /// Every hunk starts and ends at or past the one before (else the whole list is read).
    in_order: bool,
}

impl<'a> Theirs<'a> {
    fn new(hunks: &'a [Hunk]) -> Self {
        let mut moved = Vec::with_capacity(hunks.len() + 1);
        let mut sum = 0;
        moved.push(0);
        for h in hunks {
            sum += h.insert.len() as isize - (h.end - h.start) as isize;
            moved.push(sum);
        }
        let pairs = hunks.windows(2);
        // the old way reads them all, as when they are not in order
        let in_order = !old_loops!()
            && pairs.clone().all(|w| w[0].start <= w[1].start)
            && pairs.clone().all(|w| w[0].end <= w[1].end);
        Self {
            hunks,
            moved,
            in_order,
        }
    }

    /// The ones that overlap or touch `a..=b`, and how far the ones before them moved it.
    fn near(&self, a: usize, b: usize) -> (&'a [Hunk], isize) {
        if !self.in_order {
            return (self.hunks, 0);
        }
        let lo = self.hunks.partition_point(|h| h.end < a);
        let n = self.hunks[lo..].partition_point(|h| h.start <= b);
        loop_work!("rebase: hunks read per hunk", n + 1);
        (&self.hunks[lo..lo + n], self.moved[lo])
    }

    /// The first of them that overlaps or touches `a..=b`. Right only with the hunks in order:
    /// out of order, [`Theirs::near`] gives them all and the first need not touch. A change's
    /// hunks come in order; test builds assert it here, where it is relied on.
    fn first_near(&self, a: usize, b: usize) -> Option<&'a Hunk> {
        #[cfg(any(test, feature = "differential"))]
        assert!(
            self.in_order,
            "a change's hunks are in order where the first near one is read"
        );
        self.near(a, b).0.first()
    }

    /// [`map_point`] through them all.
    fn point(&self, at: usize, after: bool) -> usize {
        let (near, by) = self.near(at, at);
        (map_point(at, near, after) as isize + by) as usize
    }

    /// [`map_range`] through them all, onto `out`.
    fn range(&self, a: usize, b: usize, out: &mut Vec<(usize, usize)>) {
        let (near, by) = self.near(a, b);
        let to = |p: usize| (p as isize + by) as usize;
        out.extend(
            map_range(a, b, near)
                .into_iter()
                .map(|(s, e)| (to(s), to(e))),
        );
    }
}

/// One step: carry `ps` (in the coordinates before `theirs`) through `theirs`. `after`: the
/// server's role (ours later); `check`: refuse per rule 4 (b). `before`: the text before `theirs`, when
/// the edit asks for what is typed behind a changed word to be placed ([`behind_word`]).
fn carry(
    ps: Vec<Piece>,
    theirs: &[Hunk],
    after: bool,
    check: Option<usize>,
    before: Option<&str>,
) -> Result<Vec<Piece>, LiveConflict> {
    let m = mutant();
    let all = Theirs::new(theirs);
    let mut out = Vec::with_capacity(ps.len());
    for p in ps {
        let mut placed = None;
        if let Some(step) = check {
            // the ones near any part of it
            let (first, last) = (p.dels.first(), p.dels.last());
            let from = first.map_or(usize::MAX, |d| d.0).min(p.at).min(p.lo);
            let to = last.map_or(0, |d| d.1).max(p.at).max(p.lo);
            let (theirs, _) = all.near(from, to);
            for t in theirs {
                let (ts, te) = (t.start, t.end);
                let conflict = |start, end, why| LiveConflict {
                    ours: p.index,
                    start,
                    end,
                    insert: p.insert.clone(),
                    step,
                    theirs_start: ts,
                    theirs_end: te,
                    why,
                };
                // the first part it deletes that theirs meets (the parts are in order)
                let k = p.dels.partition_point(|d| d.1 <= ts);
                let deleting = match old_loops!() {
                    // the old way: every part read
                    true => p.dels.iter().find(|(s, e)| s.max(&ts) < e.min(&te)),
                    false => p.dels.get(k).filter(|(s, e)| s.max(&ts) < e.min(&te)),
                };
                if ts < te {
                    if p.replacement {
                        if let Some(&(s, e)) = deleting {
                            return Err(conflict(s, e, "replacement"));
                        }
                    } else if p.dels.is_empty()
                        && !p.insert.is_empty()
                        && ts < p.at
                        && p.at < te
                        && (inside_deleted(p.lo, theirs)
                            || mutant() == Some(Mutant::InsideByTieBreak))
                    {
                        // r2.3 S3: strictly inside under both tie-break placements; placed behind a
                        // changed word where the edit asks for it and it has a clear place
                        match before.and_then(|b| behind_word(b, t, p.at, &p.insert)) {
                            Some(off) => placed = Some(all.point(ts, false) + off),
                            None => return Err(conflict(p.at, p.at, "insert_inside_deleted")),
                        }
                    }
                    if m == Some(Mutant::DeleteDeleteConflicts) && t.insert.is_empty() {
                        if let Some(&(s, e)) = deleting {
                            return Err(conflict(s, e, "planted: deletion vs deletion"));
                        }
                    }
                }
                if m == Some(Mutant::O5ForLive)
                    && ts == te
                    && !t.insert.is_empty()
                    && !p.insert.is_empty()
                    && p.at == ts
                {
                    return Err(conflict(p.at, p.at, "planted: inserts at one point"));
                }
            }
        }
        let at_after = if m == Some(Mutant::TieLeftForOurs) && check.is_some() {
            false
        } else {
            after
        };
        let mut at = all.point(p.at, at_after);
        if let Some(x) = placed {
            at = x;
        }
        let lo = all.point(p.lo, false).min(at);
        let mut dels: Vec<(usize, usize)> = Vec::new();
        for &(s, e) in &p.dels {
            all.range(s, e, &mut dels);
        }
        if m == Some(Mutant::ReplacementTextPlacedRight)
            && p.replacement
            && check.is_some()
            && dels.len() > 1
        {
            // planted: the replacement's text after the surviving insertions
            at = dels.last().expect("two or more").0;
        }
        out.push(Piece { at, lo, dels, ..p });
    }
    Ok(out)
}

/// The gap form: each piece's insertion at its point and its deletions, as hunks in order,
/// not joined (an insertion at the end of another piece's deletion stays after it).
fn gaps_of(ps: &[Piece]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::new();
    for p in ps {
        if !p.insert.is_empty() {
            out.push(Hunk {
                start: p.at,
                end: p.at,
                insert: p.insert.clone(),
            });
        }
        for &(s, e) in &p.dels {
            out.push(Hunk {
                start: s,
                end: e,
                insert: String::new(),
            });
        }
    }
    // stable: at one point, insertions in the pieces' order, before a deletion from there
    out.sort_by_key(|h| (h.start, h.end > h.start));
    // insertions at one point are one (a valid hunk set; the same for carrying through)
    let mut joined: Vec<Hunk> = Vec::with_capacity(out.len());
    for h in out {
        match joined.last_mut() {
            Some(l) if l.start == l.end && h.start == h.end && l.start == h.start => {
                l.insert.push_str(&h.insert)
            }
            _ => joined.push(h),
        }
    }
    joined
}

/// **A change while it is carried** (E-LIVE r2.3): its hunks as sent, each keeping its
/// identity through every step (module docs). The server carries ours through the changes
/// since its base ([`rebase_ours`]); the client carries its own pending change through each
/// incoming one as it arrives ([`Carried::through`], the same steps, so the same result) and
/// an incoming change through its pending ones ([`Carried::mirrored`], against their
/// [`Carried::gaps`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Carried {
    ps: Vec<Piece>,
}

impl Carried {
    /// A change as sent: `hunks` made canonical (sorted, touching hunks joined). Hunk `k` of
    /// that is "ours `k`" in a [`LiveConflict`].
    pub fn new(hunks: &[Hunk]) -> Self {
        Carried {
            ps: pieces(&diff::coalesce(hunks.to_vec())),
        }
    }

    /// One step in the server's role (ours was made later): carried through `theirs` (a
    /// change applied first, in the coordinates of the text before it), at a tie after it;
    /// competing text refuses (rule 4 (b)), reported at `step`.
    pub fn through(&self, theirs: &[Hunk], step: usize) -> Result<Carried, LiveConflict> {
        self.through_on(theirs, step, None)
    }

    /// [`Carried::through`], with what is typed behind a changed word placed where it has a clear
    /// place ([`behind_word`]): `before` is the text before `theirs`.
    pub fn through_on(
        &self,
        theirs: &[Hunk],
        step: usize,
        before: Option<&str>,
    ) -> Result<Carried, LiveConflict> {
        let ps = carry(self.ps.clone(), theirs, true, Some(step), before)?;
        if mutant() == Some(Mutant::RecanonBothSides) {
            // planted: r2.2's rule (1), on every side
            return Ok(Carried::new(&hunks_of(ps)));
        }
        Ok(Carried { ps })
    }

    /// The client mirror's role (rule 3): this incoming change carried through the client's
    /// own `pending` change (the server applies it later; its [`Carried::gaps`]), at a tie
    /// before it. Never refuses.
    pub fn mirrored(&self, pending: &[Hunk]) -> Carried {
        Carried {
            ps: carry(self.ps.clone(), pending, false, None, None)
                .expect("the mirror never refuses"),
        }
    }

    /// The change as applied: canonical hunks, in the coordinates of the text after the
    /// last step.
    pub fn hunks(&self) -> Vec<Hunk> {
        hunks_of(self.ps.clone())
    }

    /// The change in gap form, for carrying other changes through it: the same text as
    /// [`Carried::hunks`], but each piece's insertion at its own point, not joined with a
    /// deletion it touches (a valid hunk set: sorted, insertions at one point joined).
    pub fn gaps(&self) -> Vec<Hunk> {
        gaps_of(&self.ps)
    }

    /// It changes nothing (every deletion already done, nothing to insert).
    pub fn is_empty(&self) -> bool {
        self.ps
            .iter()
            .all(|p| p.insert.is_empty() && p.dels.is_empty())
    }
}

/// **The server's rebase** (rules 2–5): carry `ours` (canonical hunks in the coordinates of
/// the base version's text) through `since` (each change applied after the base, in server
/// order, each canonical in its own pre-change coordinates). At a tie ours goes after;
/// competing text refuses (rule 4 (b)), with where. Each hunk is carried as sent (r2.3), and
/// overlap is checked stepwise (rule 4); the result is canonical, in the coordinates of the
/// text after the last change. A client carrying its pending change one step at a time
/// ([`Carried::through`]) computes the same.
pub fn rebase_ours(ours: &[Hunk], since: &[Vec<Hunk>]) -> Result<Vec<Hunk>, LiveConflict> {
    rebase_ours_on(ours, since, None)
}

/// [`rebase_ours`] for an edit that asks for what is typed behind a changed word to be placed
/// there ([`behind_word`]), where `base` is the text of its base version: what it otherwise refuses
/// as inserted inside what another change replaced, it puts behind that word's new text.
pub fn rebase_ours_on(
    ours: &[Hunk],
    since: &[Vec<Hunk>],
    base: Option<&str>,
) -> Result<Vec<Hunk>, LiveConflict> {
    let mut text = base.map(str::to_owned);
    let server_only = mutant() == Some(Mutant::RecanonServerOnly);
    let mut c = Carried::new(ours);
    for (step, theirs) in since.iter().enumerate() {
        c = c.through_on(theirs, step, text.as_deref())?;
        text = text.map(|t| diff::apply(&t, theirs));
        if server_only {
            // planted: r2.2's rule (1) on the server only
            c = Carried::new(&c.hunks());
        }
    }
    Ok(c.hunks())
}

/// **Typed behind a word that changed** (an edit that asks for it: [`rebase_ours_on`]). `typed`, at
/// `at` of `before`, is strictly inside what `t` (one hunk of a change applied first) replaced:
/// where in `t`'s new text it goes, as an offset into `t.insert`, or `None` (it stays refused).
///
/// It goes when it starts a word of its own (a blank, a stop or a comma first), `at` is the end of
/// a word of what `t` took (a run between blanks, a Chinese or Japanese character
/// alone), and that word has a clear place in `t`'s new text: behind its last word when it was the
/// last word taken, else behind the word in the same place when `t` has as many words as it took.
/// And never where it would be joined to what follows it.
pub fn behind_word(before: &str, t: &Hunk, at: usize, typed: &str) -> Option<usize> {
    let first = typed.chars().next()?;
    if !(first.is_whitespace() || lines::is_punctuation(first)) || t.start >= at || at >= t.end {
        return None;
    }
    // the ends of a text's words, as offsets into it
    let ends = |s: &str| -> Vec<usize> {
        let mut at = 0;
        diff::units(s)
            .into_iter()
            .filter_map(|u| {
                let w = diff::word_of(u);
                let end = at + w.len();
                at += u.len();
                (!w.trim().is_empty()).then_some(end)
            })
            .collect()
    };
    let took = ends(&before[t.start..t.end]);
    let k = took.iter().position(|e| t.start + e == at)?;
    let put = ends(&t.insert);
    let off = if k + 1 == took.len() {
        *put.last()?
    } else if put.len() == took.len() {
        put[k]
    } else {
        return None;
    };
    // never joined to what follows: a word starts there (or the text ends)
    let last = typed.chars().next_back()?;
    let next = t.insert[off..]
        .chars()
        .next()
        .or_else(|| before[t.end..].chars().next());
    let apart =
        |n: char| n.is_whitespace() || lines::is_punctuation(n) || diff::starts_word(last, n);
    let joins = next.is_some_and(|n| !apart(n));
    (!joins || crate::beta_plant::planted("typed-behind-joins")).then_some(off)
}

/// [`brought_back`], asked only when some of what `ours` deletes was taken out by the changes since:
/// `rebased`, the same edit carried through them ([`rebase_ours`]), deletes less then. Where nobody
/// touched what it deletes, a deletion costs nothing more here, however many changes there were.
pub(crate) fn text_back(
    base: &str,
    ours: &[Hunk],
    rebased: &[Hunk],
    since: &[Vec<Hunk>],
) -> Option<LiveConflict> {
    let deleted = |hs: &[Hunk]| hs.iter().map(|h| h.end - h.start).sum::<usize>();
    let always = crate::beta_plant::planted("text-back-asked-always");
    if deleted(rebased) == deleted(ours) && !always {
        return None;
    }
    brought_back(base, ours, since)
}

/// **A deletion whose text stands there still** (the server's check, after [`rebase_ours`] accepted
/// `ours`): others took the text out and wrote in its place, a save of the file by another program most
/// often. Rule 4 (a) would call the deletion done, and the person would see the text back with nothing
/// said, so it is a conflict (`why`: `deleted_text_back`), at the change that wrote there last, unless
/// the deleted text is clearly gone ([`clearly_gone`]).
///
/// **The limit:** only the deletion's own place is looked at, up to the nearest text on either side that
/// stayed. In a paragraph that was moved, or where the same line stands twice and the other one stayed,
/// the deletion is done while the word lives on past that text.
pub(crate) fn brought_back(base: &str, ours: &[Hunk], since: &[Vec<Hunk>]) -> Option<LiveConflict> {
    let deletes = |p: &&Piece| p.insert.is_empty() && !p.dels.is_empty();
    let mut c = Carried::new(ours);
    let ours: Vec<Piece> = c.ps.iter().filter(deletes).cloned().collect();
    let unsaid =
        crate::beta_plant::planted("text-back-unsaid") || mutant() == Some(Mutant::TextBackUnsaid);
    if since.is_empty() || ours.is_empty() || unsaid {
        return None;
    }
    let mut now = Now::new(base.len(), since);
    let (p, step) = ours.iter().find_map(|p| {
        let step = now.written_at(p.dels[0])?.step;
        (!clearly_gone(base, &mut now, p.dels[0])).then_some((p.index, step))
    })?;
    // where it met that change
    for theirs in &since[..step] {
        c = c.through(theirs, 0).ok()?;
    }
    let met = c.ps.iter().find(|x| x.index == p)?;
    let start = met.dels.first().map_or(met.at, |d| d.0);
    let end = met.dels.last().map_or(met.at, |d| d.1);
    let by = since[step].iter().find(|t| t.end >= start);
    Some(LiveConflict {
        ours: p,
        start,
        end,
        insert: String::new(),
        step,
        theirs_start: by.map_or(start, |t| t.start),
        theirs_end: by.map_or(end, |t| t.end),
        why: "deleted_text_back",
    })
}

/// **What is left of a deletion would join two words its author didn't join** (the server's check,
/// after [`rebase_ours`] accepted `ours`, `live` the text now): somebody deleted a word with the blank
/// before it, and a save wrote another word there. The old word is gone, so only the blank is left to
/// delete, and the new word would stand joined to the one before. It is a conflict (`why`:
/// `deletion_joins_words`), at the last change that touched the place.
///
/// It is asked of what is left when that takes out a blank or a line break and the characters on
/// either side would be one word. Joining the two words that stood on either side of the deletion is
/// what its author asked for ("note book" to "notebook"), also when somebody typed in one of them
/// or took a part of it; they are known by a character of theirs that still stands there.
pub(crate) fn joins_words(
    base: &str,
    ours: &[Hunk],
    rebased: &[Hunk],
    since: &[Vec<Hunk>],
    live: &str,
) -> Option<LiveConflict> {
    let before = |t: &str, at: usize| t[..at].chars().next_back();
    let after = |t: &str, at: usize| t[at..].chars().next();
    let joins = |h: &&Hunk| {
        let (l, r) = (before(live, h.start), after(live, h.end));
        h.insert.is_empty()
            && l.zip(r).is_some_and(|(l, r)| diff::one_word(l, r))
            && live[h.start..h.end].contains(char::is_whitespace)
    };
    let left: Vec<&Hunk> = rebased.iter().filter(joins).collect();
    let unsaid = crate::beta_plant::planted("joined-words-unsaid")
        || mutant() == Some(Mutant::JoinedWordsUnsaid);
    if left.is_empty() || unsaid {
        return None;
    }
    let mut c = Carried::new(ours);
    for theirs in since {
        c = c.through(theirs, 0).ok()?;
    }
    // each change since, laid out for searches; the pieces in order, for one (else all are read)
    let laid: Vec<Theirs> = since.iter().map(|t| Theirs::new(t)).collect();
    let key = |p: &Piece| {
        (
            p.dels.first().map_or(p.at, |d| d.0),
            p.dels.last().map_or(p.at, |d| d.1),
        )
    };
    // the old way reads them all, as when they are not in order
    let sorted = !old_loops!() && c.ps.windows(2).all(|w| key(&w[0]).1 <= key(&w[1]).0);
    for h in left {
        // the deletions it is left of, the first and the last
        let inside = |p: &&Piece| p.dels.iter().any(|d| h.start <= d.0 && d.1 <= h.end);
        let from = match sorted {
            true => c.ps.partition_point(|p| key(p).1 < h.start),
            false => 0,
        };
        let near = c.ps[from..]
            .iter()
            .take_while(|p| !sorted || key(p).0 < h.end);
        let near = near.inspect(|_| {
            loop_work!("late edit: pieces read per joined place", 1);
        });
        let of: Vec<&Hunk> = near.filter(inside).map(|p| &ours[p.index]).collect();
        let (Some(first), Some(last)) = (of.first(), of.last()) else {
            continue;
        };
        let (s, e) = (first.start, last.end);
        // the words of the base on either side, and what of them stands now
        let reach = lines::WORD_REACH;
        let word = |t: char| !t.is_whitespace();
        let back = base[..s].chars().rev().take(reach).take_while(|c| word(*c));
        let on = base[e..].chars().take(reach).take_while(|c| word(*c));
        let l = s - back.map(char::len_utf8).sum::<usize>();
        let r = e + on.map(char::len_utf8).sum::<usize>();
        let now = |from: usize, to: usize| {
            laid.iter().fold(vec![(from, to)], |at, t| {
                let mut out = Vec::new();
                at.iter().for_each(|x| t.range(x.0, x.1, &mut out));
                out
            })
        };
        let same = |a: usize, b: usize| !live[a..b].contains(char::is_whitespace);
        let left = now(l, s).last().is_some_and(|x| same(x.1, h.start));
        let right = now(e, r).first().is_some_and(|x| same(h.end, x.0));
        if left && right {
            continue;
        }
        // where it met the last change that touched the place
        let (mut lo, mut hi) = (l, r);
        let mut met = None;
        for (step, theirs) in laid.iter().enumerate() {
            let touched = match old_loops!() {
                // the old way: every one of theirs read
                true => theirs.hunks.iter().find(|t| t.start <= hi && lo <= t.end),
                false => theirs.first_near(lo, hi),
            };
            if let Some(t) = touched {
                met = Some((step, lo, hi, t));
            }
            (lo, hi) = (theirs.point(lo, false), theirs.point(hi, true));
        }
        let (step, start, end, t) = met?;
        return Some(LiveConflict {
            ours: ours.iter().position(|o| o.start == s).unwrap_or(0),
            start,
            end,
            insert: String::new(),
            step,
            theirs_start: t.start,
            theirs_end: t.end,
            why: "deletion_joins_words",
        });
    }
    None
}

/// A part of the text as it stands after the changes since a base: a range of the base's text, or
/// text written by change `step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part<'a> {
    Base(usize, usize),
    New(&'a str, usize),
}

impl<'a> Part<'a> {
    fn len(&self) -> usize {
        match self {
            Part::Base(s, e) => e - s,
            Part::New(t, _) => t.len(),
        }
    }
    fn cut(&self, from: usize, to: usize) -> Self {
        match *self {
            Part::Base(s, _) => Part::Base(s + from, s + to),
            Part::New(t, k) => Part::New(&t[from..to], k),
        }
    }
}

/// `p` at the end of `parts`; two ranges of the base that meet are one.
fn push<'a>(parts: &mut Vec<Part<'a>>, p: Part<'a>) {
    match (parts.last_mut(), p) {
        (_, p) if p.len() == 0 => {}
        (Some(Part::Base(_, end)), Part::Base(s, e)) if *end == s => *end = e,
        _ => parts.push(p),
    }
}

/// The text after `since`, in order, as parts of a base of `len` bytes and of what was written. The
/// changes are joined two by two, and those again, so each is read once a round: a window of many
/// changes costs little more than all their hunks (and not their number times the parts).
fn compose(mut len: usize, since: &[Vec<Hunk>]) -> Vec<Part<'_>> {
    let mut all: Vec<Vec<Part>> = Vec::with_capacity(since.len());
    for (step, theirs) in since.iter().enumerate() {
        let mut parts = Vec::with_capacity(2 * theirs.len() + 1);
        let mut at = 0;
        for t in theirs {
            push(&mut parts, Part::Base(at, t.start));
            push(&mut parts, Part::New(&t.insert, step));
            at = t.end;
        }
        push(&mut parts, Part::Base(at, len));
        len = parts.iter().map(Part::len).sum();
        all.push(parts);
    }
    while all.len() > 1 {
        let mut rest = all.into_iter();
        let mut round = Vec::new();
        while let Some(first) = rest.next() {
            round.push(match rest.next() {
                Some(next) => join(&first, &next),
                None => first,
            });
        }
        all = round;
    }
    all.pop().unwrap_or_default()
}

/// `next`, whose base is the text `first` makes, as parts of `first`'s base.
fn join<'a>(first: &[Part<'a>], next: &[Part<'a>]) -> Vec<Part<'a>> {
    text_work!(walked, (first.len() + next.len()) as u64);
    let mut out = Vec::with_capacity(first.len() + next.len());
    // the part of `first` that `from`, a place in its text, is the start of
    let (mut k, mut from) = (0, 0);
    for p in next {
        let Part::Base(s, e) = *p else {
            push(&mut out, *p);
            continue;
        };
        let mut at = s;
        while at < e {
            let part = first[k];
            let end = from + part.len();
            if at < end {
                push(&mut out, part.cut(at - from, e.min(end) - from));
                at = e.min(end);
            }
            if at >= end {
                (k, from) = (k + 1, end);
            }
        }
    }
    out
}

/// The text as it stands after the changes since a base, to ask about places of the base.
struct Now<'a> {
    parts: Vec<Part<'a>>,
    /// The base's ranges still there, in order, each with its part.
    still: Vec<(usize, usize, usize)>,
    /// What stands in the place last asked about (a deletion of many words asks about one again).
    last: Option<Written>,
}

/// What others wrote in one place of the base.
struct Written {
    /// The parts it is between.
    at: (usize, usize),
    text: String,
    /// The last change that wrote there.
    step: usize,
    words: HashSet<String>,
    /// Its words that stand side by side, punctuation aside.
    pairs: HashSet<(String, String)>,
}

impl<'a> Now<'a> {
    fn new(len: usize, since: &'a [Vec<Hunk>]) -> Self {
        let parts = compose(len, since);
        let still = parts.iter().enumerate().filter_map(|(k, p)| match *p {
            Part::Base(s, e) => Some((s, e, k)),
            Part::New(..) => None,
        });
        Now {
            still: still.collect(),
            parts,
            last: None,
        }
    }

    /// Whether all of the base's `s..e` is still there (others may have written inside it).
    fn holds(&self, (s, e): (usize, usize)) -> bool {
        let first = self.still.partition_point(|x| x.1 <= s);
        let here = self.still[first..].iter().take_while(|x| x.0 < e);
        here.map(|x| x.1.min(e) - x.0.max(s)).sum::<usize>() == e - s
    }

    /// What others wrote in the place of the base's `s..e` when they took out any of it, between the
    /// nearest characters on either side that are still there, whatever the number and order of the
    /// changes between. `None` when they took nothing of it, or wrote nothing.
    fn written_at(&mut self, (s, e): (usize, usize)) -> Option<&Written> {
        if self.holds((s, e)) {
            return None;
        }
        let before = self.still.partition_point(|x| x.0 < s).checked_sub(1);
        let after = self.still.partition_point(|x| x.1 <= e);
        let at = (
            before.map_or(0, |k| self.still[k].2),
            self.still.get(after).map_or(self.parts.len(), |x| x.2),
        );
        if !self.last.as_ref().is_some_and(|w| w.at == at) {
            let (mut text, mut step) = (String::new(), 0);
            for p in &self.parts[at.0..at.1] {
                if let Part::New(t, k) = p {
                    text.push_str(t);
                    step = step.max(*k);
                }
            }
            text_work!(walked, (at.1 - at.0 + text.len()) as u64);
            let words = bare_words(&text).into_iter().filter(|w| !w.is_empty());
            let words: Vec<String> = words.collect();
            // side by side whatever blanks, line breaks or punctuation part them, as in the deletion
            let signs: Vec<&String> = words.iter().filter(|w| !is_sign(w)).collect();
            let pairs = signs.windows(2).map(|w| (w[0].clone(), w[1].clone()));
            self.last = Some(Written {
                at,
                pairs: pairs.collect(),
                words: words.into_iter().collect(),
                text,
                step,
            });
        }
        self.last.as_ref().filter(|w| !w.text.is_empty())
    }
}

/// The words of `t` ([`diff::units`]), punctuation around each aside: a piece of punctuation alone is
/// itself, blanks alone are empty. An accent or an emoji is part of its word.
fn bare_words(t: &str) -> Vec<String> {
    let bare = |u: &str| {
        let w = u.trim().trim_matches(lines::is_punctuation);
        if w.is_empty() { u.trim() } else { w }.to_owned()
    };
    diff::units(t).iter().map(|u| bare(u)).collect()
}

/// Whether the word `w` is punctuation alone.
fn is_sign(w: &str) -> bool {
    w.chars().all(lines::is_punctuation)
}

/// Whether the text ours deletes, `base[s..e]`, is clearly gone from a place others wrote in: none of
/// the words it touches that they took out is in what they wrote there ([`Now::written_at`]),
/// punctuation around a word aside. Nothing is asked about where in that text the word stands, so one
/// that was really replaced while the same word came in beside it counts as standing: one more look
/// for the person, where the other mistake is a deletion lost unseen. In Chinese and Japanese, where a
/// word is one character, two that stand side by side as before count, or the one that was deleted. In
/// a word past the limit ([`diff::to_words`]) the deleted characters themselves are looked for.
///
/// **A deleted blank goes with the word before it:** it is asked about when that word stands there and
/// what was written holds such a blank, and gone with a word that was replaced.
fn clearly_gone(base: &str, now: &mut Now, (s, e): (usize, usize)) -> bool {
    let text = &base[s..e];
    let blank = text.trim().is_empty();
    let (mut a, mut b) = (s, s + text.trim_end().len());
    if blank {
        let new = now.written_at((s, e)).map_or("", |w| &w.text);
        if !text.chars().any(|c| new.contains(c)) {
            return true;
        }
        let before = base[..s].chars().next_back();
        let Some(c) = before.filter(|c| !c.is_whitespace()) else {
            return false;
        };
        (a, b) = (s - c.len_utf8(), s);
    }
    // the words it touches, whole
    let ((back, on), whole) = diff::to_words(&[(base, a, b)]);
    (a, b) = (a - back, b + on);
    b = a + base[a..b].trim_end().len();
    if blank && now.holds((a, b)) {
        return false;
    }
    let mut at = a;
    let mut taken = Vec::new();
    for (u, w) in diff::units(&base[a..b]).iter().zip(bare_words(&base[a..b])) {
        if !w.is_empty() && !now.holds((at, at + u.trim_end().len())) {
            taken.push(w);
        }
        at += u.len();
    }
    // punctuation counts where nothing else was taken: a full stop stands in nearly every text
    if !taken.iter().all(|w| is_sign(w)) {
        taken.retain(|w| !is_sign(w));
    }
    let Some(new) = now.written_at((a, b)) else {
        return true;
    };
    if !whole {
        return !new.text.contains(&base[a..b]);
    }
    let one = |w: &String| w.chars().next().is_some_and(lines::stands_alone);
    let alone = taken.len() == 1;
    let word = |w: &String| (alone || !one(w)) && new.words.contains(w);
    let side = |w: &[String]| new.pairs.contains(&(w[0].clone(), w[1].clone()));
    let pair = |w: &[String]| one(&w[0]) && one(&w[1]) && side(w);
    !(taken.iter().any(word) || taken.windows(2).any(pair))
}

/// **The client mirror** (rule 3): carry an `incoming` change (canonical, in the coordinates
/// before the client's own `pending` change) through `pending`, which the client applied
/// locally first but the server will apply after: at a tie the incoming one goes before
/// (left). Never refuses. The result is canonical, in the coordinates of the client's text
/// with `pending` applied. A pending change being carried is passed in gap form
/// ([`Carried::gaps`]).
pub fn rebase_incoming(incoming: &[Hunk], pending: &[Hunk]) -> Vec<Hunk> {
    Carried::new(incoming).mirrored(pending).hunks()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(start: usize, end: usize, insert: &str) -> Hunk {
        Hunk {
            start,
            end,
            insert: insert.into(),
        }
    }

    fn apply(t: &str, hs: &[Hunk]) -> String {
        diff::validate(t, hs).unwrap();
        diff::apply(t, hs)
    }

    /// Server: theirs applied first, ours rebased. Client (who sent ours): its text with ours
    /// applied, theirs carried through ours. Both must read the same.
    fn both(base: &str, ours: &[Hunk], theirs: &[Hunk]) -> String {
        let server = apply(
            &apply(base, theirs),
            &rebase_ours(ours, &[theirs.to_vec()]).unwrap(),
        );
        let client = apply(&apply(base, ours), &rebase_incoming(theirs, ours));
        assert_eq!(server, client, "server and client mirror differ");
        server
    }

    /// Rule 3: two inserts at one point: the one applied first (theirs) stays left.
    #[test]
    fn tie_server_first_stays_left() {
        assert_eq!(both("ab", &[h(1, 1, "X")], &[h(1, 1, "Y")]), "aYXb");
        // the same at the start and the end of the text
        assert_eq!(both("ab", &[h(0, 0, "X")], &[h(0, 0, "Y")]), "YXab");
        assert_eq!(both("ab", &[h(2, 2, "X")], &[h(2, 2, "Y")]), "abYX");
        // an insert at the start of a range theirs replaced goes after their text
        assert_eq!(both("abcd", &[h(1, 1, "X")], &[h(1, 3, "Y")]), "aYXd");
        // ... and at its end, after it too
        assert_eq!(both("abcd", &[h(3, 3, "X")], &[h(1, 3, "Y")]), "aYXd");
    }

    /// Rule 4 (a): deletion vs deletion never conflicts; the overlap is a no-op.
    #[test]
    fn delete_delete_is_idempotent() {
        assert_eq!(both("abcdef", &[h(1, 4, "")], &[h(2, 5, "")]), "af");
        // the same character twice (two backspaces)
        assert_eq!(both("abc", &[h(1, 2, "")], &[h(1, 2, "")]), "ac");
        // a shared select-all-and-delete
        assert_eq!(both("abc", &[h(0, 3, "")], &[h(0, 3, "")]), "");
        // ours' pure deletion over theirs' replacement: what theirs deleted is gone, its
        // text stays
        assert_eq!(both("abcdef", &[h(1, 5, "")], &[h(2, 4, "XY")]), "aXYf");
    }

    /// Rule 4 (b) i: ours' replacement meeting a range theirs deleted or replaced refuses.
    #[test]
    fn competing_replacement_conflicts() {
        let e = rebase_ours(&[h(1, 4, "X")], &[vec![h(2, 5, "")]]).unwrap_err();
        assert_eq!((e.why, e.start, e.end), ("replacement", 1, 4));
        let e = rebase_ours(&[h(1, 4, "X")], &[vec![h(3, 3, ""), h(3, 6, "Y")]]);
        assert!(e.is_err());
        // touching is not intersecting
        assert_eq!(both("abcdef", &[h(1, 3, "X")], &[h(3, 5, "Y")]), "aXYf");
        assert_eq!(both("abcdef", &[h(3, 5, "X")], &[h(1, 3, "Y")]), "aYXf");
    }

    /// Rule 4 (b) ii: ours inserting strictly inside a range theirs deleted refuses; at its
    /// edges it doesn't.
    #[test]
    fn insert_into_deleted_context_conflicts() {
        let e = rebase_ours(&[h(2, 2, "X")], &[vec![h(1, 4, "")]]).unwrap_err();
        assert_eq!((e.why, e.start, e.step), ("insert_inside_deleted", 2, 0));
        assert_eq!(both("abcde", &[h(1, 1, "X")], &[h(1, 4, "")]), "aXe");
        assert_eq!(both("abcde", &[h(4, 4, "X")], &[h(1, 4, "")]), "aXe");
    }

    /// Rule 5: others' inserted text is never deleted: a deletion over it is split around it.
    #[test]
    fn deletion_splits_around_others_inserts() {
        assert_eq!(both("abcdef", &[h(1, 5, "")], &[h(3, 3, "XY")]), "aXYf");
        let r = rebase_ours(&[h(1, 5, "")], &[vec![h(3, 3, "XY")]]).unwrap();
        assert_eq!(r, vec![h(1, 3, ""), h(5, 7, "")]);
    }

    /// Rule 5: a replacement over others' insertion puts its text at the left end of its
    /// original range, before the surviving insertion.
    #[test]
    fn replacement_text_at_the_left_end() {
        assert_eq!(both("abcdef", &[h(1, 5, "Z")], &[h(3, 3, "XY")]), "aZXYf");
        let r = rebase_ours(&[h(1, 5, "Z")], &[vec![h(3, 3, "XY")]]).unwrap();
        assert_eq!(r, vec![h(1, 3, "Z"), h(5, 7, "")]);
    }

    /// Rule 2: ours is carried through every change since its base, in order, and each
    /// step's conflict is judged in that step's coordinates.
    #[test]
    fn stepwise_through_several_changes() {
        let base = "hello world";
        let c1 = vec![h(0, 0, ">> ")];
        let c2 = vec![h(9, 14, "there")]; // "world" -> "there", in c1's after-coordinates
        let ours = vec![h(5, 5, ",")];
        let r = rebase_ours(&ours, &[c1.clone(), c2.clone()]).unwrap();
        let t = apply(&apply(&apply(base, &c1), &c2), &r);
        assert_eq!(t, ">> hello, there");
        // a replacement that met step 2's replaced range: refused at step 1 (0-based)
        let e = rebase_ours(&[h(6, 11, "all")], &[c1, c2]).unwrap_err();
        assert_eq!((e.step, e.why), (1, "replacement"));
    }

    /// Multi-byte text: positions are UTF-8 byte offsets on character boundaries.
    #[test]
    fn utf8_offsets() {
        // "é" is 2 bytes, "日" 3
        assert_eq!(both("aé日b", &[h(1, 1, "X")], &[h(3, 6, "Y")]), "aXéYb");
        assert_eq!(both("aé日b", &[h(1, 6, "")], &[h(3, 3, "Z")]), "aZb");
    }

    /// r2.3, K2 Engine's no-false-refusal counterexample to r2.2's rule (1): ours types `C`
    /// after `a` and deletes the separator, in one change; others replace `b`, then the
    /// separator. Carried past the first, `C` touches ours' own deletion; as sent it is still
    /// an insertion, so only the deletion meets the second replacement, and deleting what
    /// another replaced is no conflict (rule 4 (a), S5).
    #[test]
    fn r23_insertion_touching_own_deletion_stays_an_insertion() {
        let ours = [h(1, 1, "C"), h(2, 3, "")];
        let since = [vec![h(1, 2, "A")], vec![h(2, 3, "B")]];
        let r = rebase_ours(&ours, &since).unwrap();
        let t = apply(&apply(&apply("ab ", &since[0]), &since[1]), &r);
        assert_eq!(t, "aABC");
        // the server as it was (rule (1)) refused it
        let recanon = crate::differential::with_live_mutant(
            crate::differential::LiveMutant::RecanonBothSides,
            || rebase_ours(&ours, &since),
        );
        assert!(recanon.is_err(), "{recanon:?}");
    }

    /// r2.3, K2 Engine's split-replacement counterexample: ours replaces `ab`; another types
    /// `C` inside it, then replaces `b`. Rule 5 splits ours around `C`; the piece over `b` is
    /// still ours' replacement, so it competes with theirs (rule 4 (b) i) and is refused at
    /// step 1.
    #[test]
    fn r23_split_replacement_still_competes() {
        let ours = [h(0, 2, "B")];
        let since = [vec![h(1, 1, "C")], vec![h(2, 3, "D")]];
        let e = rebase_ours(&ours, &since).unwrap_err();
        assert_eq!((e.ours, e.step, e.why), (0, 1, "replacement"));
        let recanon = crate::differential::with_live_mutant(
            crate::differential::LiveMutant::RecanonBothSides,
            || rebase_ours(&ours, &since),
        );
        assert!(recanon.is_ok(), "{recanon:?}");
    }

    /// S3: an insertion exactly at either edge of a range theirs deleted is no conflict; one
    /// strictly inside is, on a single step whichever edge it starts nearer.
    #[test]
    fn s3_edges_are_symmetric() {
        for (at, refused) in [(1, false), (2, true), (3, true), (4, false)] {
            let r = rebase_ours(&[h(at, at, "X")], &[vec![h(1, 4, "")]]);
            assert_eq!(r.is_err(), refused, "at {at}: {r:?}");
        }
        // and with a replacement's deleted range
        for (at, refused) in [(1, false), (2, true), (4, false)] {
            let r = rebase_ours(&[h(at, at, "X")], &[vec![h(1, 4, "Y")]]);
            assert_eq!(r.is_err(), refused, "at {at}: {r:?}");
        }
    }

    /// S3 (r2.3), across steps: an insertion tied with another at its point is strictly
    /// inside a later deletion only if it is under both placements (before and after the
    /// other's text).
    #[test]
    fn s3_inside_under_both_placements() {
        // K2 Engine's case: ours `A` at 0; `B` at 0 first (ours goes after it); then `Ba`
        // deleted: ours' left placement (before `B`) is at the deleted range's edge
        let r = rebase_ours(&[h(0, 0, "A")], &[vec![h(0, 0, "B")], vec![h(0, 2, "")]]);
        assert_eq!(r, Ok(vec![h(0, 0, "A")]));
        // both sides of both placements deleted: refused
        let e = rebase_ours(&[h(1, 1, "X")], &[vec![h(1, 1, "Y")], vec![h(0, 3, "")]]);
        assert_eq!(
            e.map_err(|e| (e.why, e.step)),
            Err(("insert_inside_deleted", 1))
        );
        // the other side: the left neighbour and Y deleted, X's right one kept
        let r = rebase_ours(&[h(1, 1, "X")], &[vec![h(1, 1, "Y")], vec![h(0, 2, "")]]);
        assert!(r.is_ok(), "{r:?}");
        // Y and the right neighbour deleted, the left one kept: X's left placement is at the
        // edge
        let r = rebase_ours(&[h(1, 1, "X")], &[vec![h(1, 1, "Y")], vec![h(1, 3, "")]]);
        assert!(r.is_ok(), "{r:?}");
        // planted: the right placement alone (r2.3's withdrawn reading)
        let planted = crate::differential::with_live_mutant(
            crate::differential::LiveMutant::InsideByTieBreak,
            || rebase_ours(&[h(1, 1, "X")], &[vec![h(1, 1, "Y")], vec![h(1, 3, "")]]),
        );
        assert!(planted.is_err());
    }

    /// S4: a change fully absorbed (it deletes only what theirs already deleted) rebases to
    /// nothing; the session acks it with no new version.
    #[test]
    fn s4_absorbed_change_is_empty() {
        let c = Carried::new(&[h(1, 3, "")])
            .through(&[h(0, 4, "")], 0)
            .unwrap();
        assert!(c.is_empty() && c.hunks().is_empty());
        assert_eq!(
            rebase_ours(&[h(1, 3, "")], &[vec![h(0, 4, "")]]).unwrap(),
            vec![]
        );
    }

    /// Random hunks on `t` (canonical).
    pub(super) fn random_hunks(rng: &mut impl rand::Rng, t: &str, max: usize) -> Vec<Hunk> {
        let bits = ["a", "b", "\n", "é", "日", "XY", ""];
        let b = |rng: &mut dyn rand::RngCore, t: &str| {
            let mut x = rand::Rng::gen_range(rng, 0..=t.len());
            while !t.is_char_boundary(x) {
                x -= 1;
            }
            x
        };
        let n = rng.gen_range(1..=max);
        let mut cuts: Vec<usize> = (0..2 * n).map(|_| b(rng, t)).collect();
        cuts.sort_unstable();
        let mut out: Vec<Hunk> = Vec::new();
        for c in cuts.chunks(2) {
            let (s, mut e) = (c[0], c[1]);
            if rng.gen_bool(0.4) {
                e = s;
            }
            if out.last().is_some_and(|l: &Hunk| s < l.end) {
                continue;
            }
            let ins: String = (0..rng.gen_range(0..3))
                .map(|_| bits[rng.gen_range(0..bits.len())])
                .collect();
            if s == e && ins.is_empty() {
                continue;
            }
            out.push(h(s, e, &ins));
        }
        diff::coalesce(out)
    }

    /// TP1 along a history (r2.3): ours carried step by step as the client carries its
    /// pending change ([`Carried::through`]) and each incoming change carried through ours'
    /// gap form ([`Carried::mirrored`]): after every step the client's text (base, ours,
    /// every incoming as mirrored) is the server's (base, the changes since, ours rebased),
    /// and the client's carried ours is the server's [`rebase_ours`].
    #[test]
    fn carried_client_and_server_agree_along_histories() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::SmallRng::seed_from_u64(11);
        let (mut steps, mut refused) = (0, 0);
        for _ in 0..20_000 {
            let base: String = (0..rng.gen_range(0..8))
                .map(|_| ["a", "b", "c", "\n", "é", "日"][rng.gen_range(0..6)])
                .collect();
            let ours = random_hunks(&mut rng, &base, 3);
            let mut c = Carried::new(&ours);
            let (mut server, mut client) = (base.clone(), apply(&base, &ours));
            let mut since: Vec<Vec<Hunk>> = Vec::new();
            for step in 0..rng.gen_range(1..4) {
                let theirs = random_hunks(&mut rng, &server, 3);
                let shown = Carried::new(&theirs).mirrored(&c.gaps()).hunks();
                let next = c.through(&theirs, step);
                server = apply(&server, &theirs);
                since.push(theirs);
                match next {
                    Ok(n) => {
                        client = apply(&client, &shown);
                        c = n;
                        steps += 1;
                        assert_eq!(
                            apply(&server, &c.hunks()),
                            client,
                            "base {base:?} ours {ours:?} since {since:?}"
                        );
                        assert_eq!(apply(&server, &c.gaps()), client, "the gap form");
                        assert_eq!(rebase_ours(&ours, &since).as_ref(), Ok(&c.hunks()));
                    }
                    Err(e) => {
                        refused += 1;
                        assert_eq!(rebase_ours(&ours, &since), Err(e));
                        break;
                    }
                }
            }
        }
        assert!(
            steps > 20_000 && refused > 100,
            "{steps} steps, {refused} refused"
        );
    }

    /// TP1 on random pairs: wherever the server accepts ours, the server's text (theirs, then
    /// ours rebased) is the client's (ours, then theirs through ours).
    #[test]
    fn server_and_client_mirror_agree_on_random_pairs() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::SmallRng::seed_from_u64(7);
        let (mut accepted, mut refused) = (0, 0);
        for _ in 0..20_000 {
            let base: String = (0..rng.gen_range(0..8))
                .map(|_| ["a", "b", "c", "\n", "é", "日"][rng.gen_range(0..6)])
                .collect();
            let ours = random_hunks(&mut rng, &base, 3);
            let theirs = random_hunks(&mut rng, &base, 3);
            match rebase_ours(&ours, std::slice::from_ref(&theirs)) {
                Ok(r) => {
                    accepted += 1;
                    let server = apply(&apply(&base, &theirs), &r);
                    let client = apply(&apply(&base, &ours), &rebase_incoming(&theirs, &ours));
                    assert_eq!(
                        server, client,
                        "base {base:?} ours {ours:?} theirs {theirs:?} rebased {r:?}"
                    );
                }
                Err(_) => refused += 1,
            }
        }
        assert!(
            accepted > 10_000 && refused > 100,
            "{accepted} accepted, {refused} refused"
        );
    }

    /// The changes since, one after another: what [`compose`] is checked against.
    fn in_turn(len: usize, since: &[Vec<Hunk>]) -> Vec<Part<'_>> {
        let mut parts = vec![Part::Base(0, len)];
        for (step, theirs) in since.iter().enumerate() {
            let mut rest = std::mem::take(&mut parts).into_iter();
            let (mut head, mut at) = (rest.next(), 0);
            // the parts up to `to`, the last one cut there
            let mut upto = |to: usize| {
                let mut out = Vec::new();
                while let Some(p) = head.filter(|_| at < to) {
                    let n = p.len().min(to - at);
                    at += n;
                    if n == p.len() {
                        out.push(p);
                        head = rest.next();
                    } else {
                        let (a, b) = (p.cut(0, n), p.cut(n, p.len()));
                        out.push(a);
                        head = Some(b);
                    }
                }
                out
            };
            for t in theirs {
                parts.extend(upto(t.start));
                if !t.insert.is_empty() {
                    parts.push(Part::New(&t.insert, step));
                }
                upto(t.end);
            }
            parts.extend(upto(usize::MAX));
        }
        parts
    }

    /// The changes since joined two by two are the changes since: the same parts as one after
    /// another, and the text the last one left.
    #[test]
    fn changes_joined_two_by_two_are_the_changes_in_turn() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::SmallRng::seed_from_u64(29);
        let mut most = 0;
        for _ in 0..4_000 {
            let base = ["ab\né日 cd"; 3][..rng.gen_range(0..=3)].concat();
            let mut t = base.clone();
            let mut since = Vec::new();
            for _ in 0..rng.gen_range(1..12) {
                let theirs = random_hunks(&mut rng, &t, 4);
                t = apply(&t, &theirs);
                since.push(theirs);
            }
            // origin by origin of each byte: the parts may be cut elsewhere
            let origins = |parts: Vec<Part>| -> Vec<(Option<usize>, usize)> {
                let one = |p: &Part| match *p {
                    Part::Base(s, e) => (s..e).map(|b| (None, b)).collect::<Vec<_>>(),
                    Part::New(t, k) => t.bytes().map(|b| (Some(k), b as usize)).collect(),
                };
                parts.iter().flat_map(one).collect()
            };
            let want = origins(in_turn(base.len(), &since));
            let got = compose(base.len(), &since);
            let same = origins(got.clone());
            assert_eq!(same, want, "row: the parts: {base:?} {since:?}");
            let text = got.iter().map(|p| match *p {
                Part::Base(s, e) => &base[s..e],
                Part::New(t, _) => t,
            });
            assert_eq!(text.collect::<String>(), t, "row: the text: {base:?}");
            most = most.max(got.len());
        }
        assert!(most > 12, "control: {most}");
    }

    /// What "the deleted text is back" means in every writing: what parts two signs, and which signs
    /// are one. A deletion whose text others took out and wrote again is refused, whatever blank, line
    /// break or punctuation it runs over, and one whose words were replaced is done.
    #[test]
    fn deleted_text_is_back_in_every_writing() {
        let back = |was: &str, now: &str, del: &str| {
            let at = was.find(del).expect("control: it is there");
            let ours = [h(at, at + del.len(), "")];
            brought_back(was, &ours, &[vec![h(0, was.len(), now)]]).is_some()
        };
        // two signs that are each a word, parted by each kind of blank, break or punctuation
        for gap in [
            "", " ", "\t", "\n", "\r\n", "\u{3000}", "、", "。\n", "」「",
        ] {
            let (was, del) = (format!("月曜{gap}全文。"), format!("曜{gap}全"));
            let again = back(&was, &format!("火曜{gap}全部。"), &del);
            assert!(again, "row: written again, {gap:?}");
            for now in [format!("火曜{gap}前部。"), format!("全{gap}の曜。")] {
                assert!(!back(&was, &now, &del), "row: replaced, {gap:?}: {now}");
            }
        }
        // one sign of several characters, and what differs from it by one of them
        for (sign, other) in [
            ("👍🏽", "👍🏿"),
            ("👍", "👍🏿"),
            ("👩\u{200D}👧", "👩"),
            ("e\u{301}", "e"),
            ("cafe\u{301}", "cafe"),
            ("か\u{3099}", "か"),
        ] {
            let was = format!("one {sign}! two");
            for now in [
                format!("1 {sign}! 2"),
                format!("1 {sign} 2"),
                format!("1 ({sign}), 2"),
            ] {
                assert!(back(&was, &now, sign), "row: {sign}: written again: {now}");
                let with = format!("{sign}! ");
                assert!(back(&was, &now, &with), "row: {sign}: with its sign: {now}");
            }
            let now = format!("1 {other}! 2");
            assert!(!back(&was, &now, sign), "row: {sign}: replaced by {other}");
        }
        // punctuation asks only where nothing else was deleted
        assert!(
            !back("月 全。", "火 本。", "全。"),
            "row: a full stop beside a word"
        );
        assert!(back("月 全。", "火 本。", "。"), "row: a full stop alone");
    }

    /// A deletion in a place nobody else changed is never refused, whatever it takes out: blanks, line
    /// breaks, a part of a word, two words joined on purpose. Others changed the text elsewhere, up to
    /// the words on either side of the two it stands between. It lands as its author sees it.
    #[test]
    fn a_deletion_where_nobody_else_changed_is_never_refused() {
        use rand::{Rng, SeedableRng};
        let mut rng = rand::rngs::SmallRng::seed_from_u64(29);
        let words = ["one", "two", "a", "日本", "café", "👍🏽", "x1.", "a"];
        let gaps = [" ", " ", "\n", "\t", "  ", "\u{3000}"];
        let (mut joined, mut met) = (0, 0);
        for _ in 0..20_000 {
            let mut text = |n: usize| {
                let one = |_| [words[rng.gen_range(0..8)], gaps[rng.gen_range(0..6)]].concat();
                (0..n).map(one).collect::<String>()
            };
            // theirs may change `left` and `right`; the deletion is in `mine`, a word kept at each end
            let (left, mine, right) = (text(3), text(5), text(3));
            let ends: Vec<usize> = mine.char_indices().map(|(k, _)| k).skip(1).collect();
            let (a, b) = (
                ends[rng.gen_range(0..ends.len())],
                ends[rng.gen_range(0..ends.len())],
            );
            let lo = left.len();
            let ours = [h(lo + a.min(b), lo + a.max(b), "")];
            if a == b {
                continue;
            }
            let base = [left.as_str(), &mine, &right].concat();
            let (mut now, mut since) = (base.clone(), Vec::new());
            let (mut l, mut r) = (left.clone(), right.clone());
            for _ in 0..rng.gen_range(1..4) {
                // whole words of one side, written again, put in or taken out
                let on_left = rng.gen_bool(0.5);
                let l_len = l.len();
                let side = if on_left { &mut l } else { &mut r };
                let at: Vec<usize> = std::iter::once(0)
                    .chain(diff::units(side).iter().scan(0, |at, u| {
                        *at += u.len();
                        Some(*at)
                    }))
                    .collect();
                let (x, y) = (
                    at[rng.gen_range(0..at.len())],
                    at[rng.gen_range(0..at.len())],
                );
                let insert = ["", "new ", "two "][rng.gen_range(0..3)];
                let (x, y) = (x.min(y), x.max(y));
                if x == y && insert.is_empty() {
                    continue;
                }
                let from = if on_left { 0 } else { l_len + mine.len() };
                let theirs = vec![h(from + x, from + y, insert)];
                now = apply(&now, &theirs);
                since.push(theirs);
                side.replace_range(x..y, insert);
            }
            let want = [l.as_str(), &apply(&mine, &[h(a.min(b), a.max(b), "")]), &r].concat();
            let landed = rebase_ours(&ours, &since).expect("row: nobody met it");
            assert_eq!(
                text_back(&base, &ours, &landed, &since),
                None,
                "row: {base:?} {ours:?}"
            );
            let said = joins_words(&base, &ours, &landed, &since, &now);
            assert_eq!(said, None, "row: {base:?} {ours:?} {since:?}");
            assert_eq!(apply(&now, &landed), want, "row: where it lands");
            let cut = &base[ours[0].start..ours[0].end];
            joined += usize::from(cut.contains(char::is_whitespace));
            met += usize::from(!since.is_empty());
        }
        assert!(joined > 5_000 && met > 10_000, "control: {joined}, {met}");
    }

    /// What one deletion costs after many changes by others, in parts of the text and bytes looked
    /// at, up to the most changes a live window holds. Where nobody touched what it deletes:
    /// nothing (`MPC_BETA_PLANT=text-back-asked-always` asks every time). Where somebody wrote the
    /// word again: in step with the changes, where one after another it grows with their square.
    #[test]
    fn a_deletion_costs_nothing_until_its_text_was_taken() {
        use crate::differential::take_text_work;
        let most = crate::session::Config::default().live_window_events as usize;
        assert_eq!(most, 1_000, "control: the largest window");
        let base = "word ".repeat(4_000);
        let ours = [h(10_000, 10_005, "")];
        let mut cost = Vec::new();
        for n in [1usize, 100, most] {
            // a letter typed in another word each time, none near the one deleted
            let at = |k: usize| (k * 7 % 1_900) * 5 + if k % 2 == 0 { 0 } else { 10_500 };
            let elsewhere: Vec<Vec<Hunk>> = (0..n).map(|k| vec![h(at(k), at(k), "x")]).collect();
            let ask = |since: &[Vec<Hunk>]| {
                let rebased = rebase_ours(&ours, since).unwrap();
                take_text_work();
                let said = text_back(&base, &ours, &rebased, since).map(|c| c.step);
                (said, take_text_work().walked)
            };
            let (said, free) = ask(&elsewhere);
            let mut since = elsewhere;
            let place = map_range(10_000, 10_005, &since[0])[0].0;
            since.insert(1, vec![h(place, place + 5, "word ")]);
            since.truncate(n.max(2));
            let (again, work) = ask(&since);
            println!("DELETION after {n} changes: untouched {free}, written again {work}");
            assert_eq!((said, again), (None, Some(1)), "row: {n}: the answers");
            assert_eq!(free, 0, "row: {n}: an untouched deletion asks nothing");
            cost.push(work);
        }
        assert!(cost[2] <= 60_000, "row: {most} changes cost {cost:?}");
    }

    /// What is typed behind a changed word is never joined to what follows it: "two " became "TWO"
    /// (its blank gone), so " more" behind it would end in "morethree", and stays refused.
    /// `MPC_BETA_PLANT=typed-behind-joins` fails here.
    #[test]
    fn typed_behind_a_word_is_never_joined_to_the_next() {
        let was = "one two three\n";
        assert_eq!(
            behind_word(was, &h(4, 8, "TWO "), 7, " more"),
            Some(3),
            "control"
        );
        assert_eq!(
            behind_word(was, &h(4, 8, "TWO"), 7, " more"),
            None,
            "row: joined"
        );
        assert_eq!(
            behind_word(was, &h(4, 8, "TWO"), 7, " more "),
            Some(3),
            "row: apart"
        );
    }

    /// What is typed behind a changed word goes behind it also when a part of the same change
    /// before it moved the text: "one" became "ONE!!" (two longer), so " more" goes behind "TWO"
    /// at 9, never at 7, inside it.
    #[test]
    fn typed_behind_a_word_counts_what_came_before_it() {
        let was = "one two three\n";
        let theirs = vec![vec![h(0, 3, "ONE!!"), h(4, 8, "TWO ")]];
        let control = rebase_ours_on(&[h(7, 7, " more")], &[vec![h(4, 8, "TWO ")]], Some(was));
        assert_eq!(
            control.expect("control").as_slice(),
            &[h(7, 7, " more")],
            "control"
        );
        let got = rebase_ours_on(&[h(7, 7, " more")], &theirs, Some(was)).expect("placed");
        assert_eq!(
            apply(&apply(was, &theirs[0]), &got),
            "ONE!! TWO more three\n",
            "row: behind the word"
        );
    }
}
