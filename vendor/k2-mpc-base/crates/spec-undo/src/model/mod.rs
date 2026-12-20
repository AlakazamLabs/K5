//! `spec_undo::model`: the oracle of record for the undo spec (`docs/SPEC-UNDO.md`, v1.10),
//! over plain strings and hunks. No engine, no store, no clock.
//!
//! **What it calls from the kit:** only the diff pipeline, D1–D2, where the spec still uses
//! it: `diff::whole_line_hunks` on the closed texts for `write --base`'s sides
//! ([`merge::sides`], v0.9.7.1) and `lines::edit_hunks` for edits given as a new text
//! (`replace`, `restore`, a clean `write --base`'s edits). Undo, redo and revert merge **exact edit sets** (U10, v1.7): ours, the
//! inverse of the change's own edits, and theirs, the later edits inside the region's
//! window at element identity ([`window`]); nothing there is diffed. Everything else is
//! written from the spec text: the merge's pair rules (O1–O5) and its placement of ours on
//! theirs, the canonical form (D2's "coalesced when touching"), the caret carry (U8), taint
//! (U9), the window flag `at_end` (U10), the reports (U11), the modes (U13–U17), revert
//! (U22), purge (U19) and the bounds (U6). **`hist.undo_own_only` is enforced** here
//! ([`Hits::foreign_deleted`]), by root since v1.8 (U10a).
//!
//! **Provenance (v1.8, U23).** Every live character is an [`Elem`]: its owner, its own id
//! and its provenance root ([`Prov`]: change id and ordinal; the import's elements are
//! change 0). An undo, redo or revert inserts only what the reversed change removed, and
//! each character it inserts records the root of the one it puts back (copied, so never a
//! chain). Regions keep the roots of their `before` (what ours puts back) and `after` (the
//! base) characters: a change region, the roots of what the change deleted and inserted; a
//! redo region, the roots of the window the undo saw and of what it left; a revert record
//! the same as its change's. The rules read roots:
//! - **U8 by root:** at merge time the live window is read against the base's roots with
//!   the greedy rule ([`window::read`]); theirs is read off it, so the window is no longer
//!   carried for the merge. The v1.7 carry (at element identity) is kept as a cross-check:
//!   on the oracle of record, a window read by element id gives exactly the carried theirs
//!   (a debug assertion), and a window character counted as base by root only is a case
//!   class ([`Hits::base_by_root`]).
//! - **O4 on (range, roots)** ([`merge::Same::Root`]); `write --base` keeps hunk equality.
//! - **O4a:** after O4, a kept ours edit that would put back a root live in its root's
//!   text as the step merges it (after earlier steps of the request), window included,
//!   makes the region conflict (overlap). Wording v1.9; the rule is v1.8's.
//! - **U10a by root:** a step removes only characters whose root is one the change it
//!   reverses inserted **in the regions the step applies** (v1.9; v1.8 took every region of
//!   the batch, skipped ones included, which only I1 made the same): the base roots their
//!   ours deletes (an undo of a batch, its inserted roots; a redo, the roots the undo put
//!   back; a revert, the change's inserted roots).
//! - **I1:** at most one live element per root, checked after **every step** of an undo or
//!   redo (each step is its own change, in the kit too) and after every revert
//!   ([`Model::i1`], [`Hits::i1_violated`]).
//!
//! **State** ([`Model`]) is plain data, `Clone + Eq + Hash`, and every operation is a
//! deterministic function of it and its arguments, so an enumerator can explore it. Each
//! operation returns an [`Outcome`] and the [`Hits`] it saw (the trace runner's case
//! classes; not part of the state).
//!
//! **Readings** (where the spec text leaves a choice; each is flagged in the trace report):
//! - **R1** (U8/U9): a bound strictly inside a range a later change deletes or replaces (the
//!   region is then tainted) moves to where that range was. A replacement *starting* at a
//!   region's end is "entirely after" it and an insertion inside a replacement is not "an
//!   insertion exactly at" an edge: hunks are taken as the canonical stream reports them
//!   (an insertion next to a deletion is one replacement hunk).
//! - **R2** (U8, U10): within one step every region merges against the step's starting
//!   text (the windows are disjoint and applied back to front), and a step's own changes
//!   at a shared edge belong to the region that made them; "carrying the regions not yet
//!   applied" never moves them (nothing is applied before them).
//! - **R3** (U10): a clean region's applied change is the **merge's own hunks** ("a clean
//!   merge gives the inverse hunks (offset by s')"): ours' changes placed in theirs'
//!   coordinates, not a fresh diff of the window. They are the step's hunk stream, which
//!   carries every other region (U8) and is the step's revert record (U22).
//! - **R4** (U17): a redo region is the undo region as the undo left it: bounds of its
//!   merged text, base = the merged text, ours = the **inverse of the edits the undo
//!   applied there** (v1.7), theirs empty; one per **applied** region (a clean region that
//!   changed nothing included: its ours is empty). The whole-doc flag for its `at_end` is
//!   whether the root was non-empty after the undo step.
//! - **R11** (U8, U10; v1.7): a later edit is inside a region's window when it lies within
//!   the carried bounds, a pure insertion exactly at an edge included; at a shared edge the
//!   right region drops the elements the left one took (they are at its window's front, and
//!   foreign). A tainted region keeps no theirs (it conflicts whatever they are).
//! - **R5** (U6): the bound counts both stacks together (an undo or redo moves a batch, so
//!   the count only grows by a new batch, after U7 has emptied redo); the oldest undo batch
//!   goes first. The byte bound counts region text (before + after). U6 bounds each stack;
//!   counting both is the same bound, since redo is empty whenever the count grows. A batch the
//!   step bound drops marks its stack (U6, v1.19; the byte bound's drops mark nothing).
//! - **R6** (U18, U19; settled in v1.5): "cleared by purge" is said once, on the holder's
//!   next undo or redo that finds nothing, and is withdrawn when the holder records a new
//!   batch (then plain "nothing to undo"); "history lost" is said on an undo that finds an
//!   empty stack, by a pid that made a change before the last restart, and (v1.19, U6) on an
//!   undo or redo that finds its stack run out where the step bound dropped older batches of
//!   it. A purge or a restart takes the marks with the stacks; a new batch takes redo's (U7).
//! - **R7** (U13): `--steps N` with fewer than N batches undoes what there is.
//! - **U22a** (v1.5, v1.6), exactly: a record's region edges are carried each on its own (no
//!   shared-edge clamp while carrying), each with its own taint; at revert time a region
//!   whose carried start is at or before the previous region's carried end (same root)
//!   inherits that end's taint, then the shared-edge clamp applies. [`Record::regions`]
//!   also keeps undo's carry of the same change, so every revert checks U22a's property:
//!   revert's conflicts ⊇ undo's on the same state, and the regions both apply give the
//!   same text ([`Hits::revert_superset_ok`]). v1.6: a carry persisted when the window
//!   moves keeps each edge's taint, so a restart touches no record ([`Model::restart`]):
//!   revert is restart-transparent.
//! - **R8** (U22): a revert is planned as one step of undo (U13/U14 with N = 1); a fully
//!   conflicting `revert --partial` is reported like a blocked step and applies nothing;
//!   an erased region conflicts before a tainted one (`erased` wins).
//! - **R9** (U19, U22): a purge by text redacts, whole, a record region that wrote or took
//!   any character of a copy of the text: the trimmed text standing in the live text or in
//!   any state on the walk back (`Model::purge_walk`: each change undone, newest first,
//!   by its record, or by its shape once the record has left the window, what it took then
//!   unknown; a character by its root). In that first pass an unknown character fits any of
//!   the text (one too many, never one too few). Then the read-back walks again over what
//!   would remain, for the text as written: while it still stands somewhere, the regions
//!   holding it go too, and after three rounds every record region goes (the purge went
//!   wider). A place made only of characters that are live now is no reason to go on (r10:
//!   erasing history can't change it; the kit tells it as split in the document; `--and-remove`
//!   takes only whole copies). As before, a region whose before or after text holds any 8-byte
//!   window of the text goes too. A text under 8 bytes is a word to the kit (or refused): no
//!   trace purges one, and the bounded world's one-letter purge marks no copy, as before.
//!   `--and-remove` deletes every live copy, left to right without overlaps, as one batch by
//!   the owner, before the stacks are cleared.
//!   v1.22: a version the kit keeps that lines up with a state on the walk tells the bytes of
//!   characters there the history has lost, in every state they stand in (the walk runs
//!   again with them until they tell nothing new; `Model::purge_text_with` takes the kit's
//!   versions). Besides each place of the whole text, each 8-byte piece of it standing with a
//!   character of history in it marks those characters of history only, and a record region that
//!   took a character of such a piece made only of live characters goes. A region the walk leaves
//!   whose taken text, put back where a revert puts it (its edges), makes a piece of the text with
//!   the bytes beside it that the live text doesn't hold goes too. These are the kit's own
//!   rules, so model and kit agree on them by construction: the byte-level purge check every
//!   trace runs (no 8-byte window of the text in a record, a kept version, a told hunk or what a
//!   revert of a waiting change puts back), not the model, referees these rules.
//! - **R12** (U3, person grouping): a joined group is one region read off the text, and the
//!   word and boundary characters are the kit's table ([`group`]).
//! - **R10** (U22 window): a record is outside the window when it is not pending on-behalf
//!   and its change is older than the last `keep_changes` changes; the window moves when
//!   [`Model::tick`] says so (time is the caller's).

pub mod group;
pub mod hunk;
pub mod merge;
pub mod mutant;
pub mod window;

use std::collections::{BTreeMap, BTreeSet};

use k2_mpc_base::text::{diff, lines};

pub use group::{Closer, GroupNote, OpenGroup};
use hunk::Side;
pub use hunk::{Edit, Prov};
use merge::Merged;
use mutant::Mutant;

/// A participant id (U2: stacks are per pid, not per connection).
pub type Pid = String;
/// A change's stable id (U1): its log position.
pub type ChangeId = u64;

/// Why a region conflicts (U11, U22).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Overlap,
    Taint,
    Erased,
}

/// One conflicting region, as reported (U11): its root, live range `[s', e')`, live lines
/// (first, last; 1-based) and kind. One per region, never a sub-range.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Report {
    pub root: usize,
    pub start: usize,
    pub end: usize,
    pub lines: (usize, usize),
    pub kind: Kind,
}

/// One conflicting region of a refused `write --base` (O1–O5;
/// [`merge::write_base_regions`]): its root, its byte range `[start, end)` in the **base**,
/// and its 1-based lines (first, last) in the base, in the writer's text (`ours_lines`) and
/// in the live text (`theirs_lines`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WriteRegion {
    pub root: usize,
    pub start: usize,
    pub end: usize,
    pub lines: (usize, usize),
    pub ours_lines: (usize, usize),
    pub theirs_lines: (usize, usize),
}

/// One live character (v1.8): who inserted it, its own id, and its provenance root (U23).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Elem {
    /// An index into [`Model::who`] (0: the import).
    pub owner: u16,
    pub id: Prov,
    pub prov: Prov,
}

/// One region (U8): a canonical hunk of a change, carried.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Region {
    pub root: usize,
    /// Carried bounds in the current text.
    pub start: usize,
    pub end: usize,
    /// What undoing it puts back (`R_before`).
    pub before: String,
    /// What the change left (`R_after`; the merge's base).
    pub after: String,
    /// Ours (U10, v1.7): edits on `after` giving `before`, the change's own inverted.
    pub ours: Vec<Edit>,
    /// Theirs as v1.7 carried it: the later edits inside the window, at element identity,
    /// in `after`'s coordinates (empty once tainted). Since v1.8 the merge reads theirs off
    /// the live window by root (U8); this is a cross-check only.
    pub theirs: Vec<Edit>,
    /// The provenance roots of `before`'s characters (U23): what ours puts back.
    pub before_roots: Vec<Prov>,
    /// The provenance roots of `after`'s characters (U23): the base a window is read
    /// against (U8 by root).
    pub after_roots: Vec<Prov>,
    /// The element ids of `after`'s characters: the v1.7 reading, a cross-check only.
    pub after_ids: Vec<Prov>,
    /// U9.
    pub tainted: bool,
    /// The whole root was non-empty right after the change (the merge's base; U10).
    pub base_doc_nonempty: bool,
    /// Redacted by a purge (revert records only; U22).
    pub erased: bool,
}

/// One batch on a stack (U1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Batch {
    /// The person an assistant made it for (`undo --for`, U2).
    pub on_behalf_of: Option<Pid>,
    /// Ordered by root, then start.
    pub regions: Vec<Region>,
    /// A redo entry made by a step that skipped regions (a case class, U17).
    pub after_partial: bool,
    /// A redo entry's regions as its undo left them (U17's run, v1.20), kept while every
    /// change since is the pid's own run: their undos (entries pushed above this one) and the
    /// redos that put those back whole. Any other change drops it. `None` on the undo stack.
    pub run: Option<Vec<Region>>,
}

/// One pid's stacks (U2), oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Stacks {
    pub undo: Vec<Batch>,
    pub redo: Vec<Batch>,
    /// A purge cleared them; said once, on the next undo or redo that finds nothing, unless a
    /// new batch came first (U19).
    pub cleared: bool,
    /// The step bound dropped older batches of `undo` (U6, v1.19): an undo that finds it run
    /// out says the history is gone. Gone with the stacks (a purge, a restart).
    pub undo_lost_to_the_bound: bool,
    /// The same of `redo`: a redo that finds it run out says the history is gone. A new batch
    /// empties redo (U7), and with it this.
    pub redo_lost_to_the_bound: bool,
    /// The person's open undo group (U3; [`Model::edit_grouped`]): the top of `undo` while it
    /// is set. Any other batch of the pid, an undo or redo, a purge or a restart closes it.
    pub open: Option<OpenGroup>,
}

/// A change's revert record (U22): its regions, carried, and who made it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Record {
    pub author: Pid,
    pub on_behalf_of: Option<Pid>,
    /// The change's hunks as it was made (per root, against the text before it): at
    /// element identity, D1's widened hunks for a fresh change (v1.10).
    pub hunks: Vec<(usize, Vec<Edit>)>,
    /// The hunks its author wrote, before D1 widened them: what the change reports (the
    /// kit's hunk channel, E-LIVE r2.1). Equal to `hunks` unless D1 widened them.
    pub authored: Vec<(usize, Vec<Edit>)>,
    /// Its regions as undo carries them (U8, U9: shared-edge clamp after every change,
    /// one taint per region): what undo of the same change would see.
    pub regions: Vec<Region>,
    /// The same regions' edges as revert carries them (U22a): each edge on its own, its
    /// taint included, across restarts (v1.6).
    pub edges: Vec<Edges>,
}

/// A record region's edges as revert carries them (U22a), and its theirs (U10, v1.7) over
/// the window those edges bound.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Edges {
    pub start: usize,
    pub end: usize,
    /// A later hunk deleted across the start (U9).
    pub start_taint: bool,
    /// A later hunk deleted across the end (U9).
    pub end_taint: bool,
    /// The later edits inside `[start, end]` (empty once either edge is tainted), at element
    /// identity: the v1.7 carry, a cross-check only since v1.8 (U8 by root).
    pub theirs: Vec<Edit>,
}

/// The bounds (U6) and the revert window (U22), as knobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bounds {
    /// Batches per pid (U6: 100).
    pub depth: usize,
    /// Retained region text per pid, bytes (U6: 4 MiB).
    pub max_bytes: usize,
    /// The window's change count (U22: 10,000).
    pub keep_changes: u64,
    /// U3 (a): a person's group closes after this long with no edit (500 ms).
    pub group_idle_ms: u64,
    /// How text splits into tokens for D1 (v1.10): the kit's markdown and text packs use
    /// words (the default). The model check's single-letter alphabets use characters, under
    /// which D1 is the identity, so the full-bound evidence stands as taken.
    pub tokens: lines::Tokens,
}

impl Default for Bounds {
    fn default() -> Self {
        Bounds {
            depth: 100,
            max_bytes: 4 << 20,
            keep_changes: 10_000,
            group_idle_ms: 500,
            tokens: lines::Tokens::Words,
        }
    }
}

/// How an undo, redo or revert treats conflicts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// U13.
    All,
    /// U14.
    Partial,
    /// U14's escape: remove the top step unapplied.
    Drop,
}

/// An undo or redo request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Request {
    pub steps: usize,
    pub mode: Mode,
    /// `--for <person>` (U2).
    pub for_person: Option<Pid>,
}

impl Request {
    pub fn new(steps: usize, mode: Mode) -> Self {
        Request {
            steps,
            mode,
            for_person: None,
        }
    }
}

/// What a "nothing" reply says (U18, U19; R6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Notice {
    Plain,
    HistoryLost,
    ClearedByPurge,
}

/// The outcome of one operation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// An edit, replace, restore, `write --base` or purge removal: the change it made, if
    /// any.
    Changed(Option<ChangeId>),
    /// `write --base` overlapped (O1, O2, O5); nothing applied. Its regions, sorted.
    WriteConflict(Vec<WriteRegion>),
    /// Undo, redo or revert applied `steps` steps (U13–U17, U22). `skipped`: regions
    /// `--partial` left; `blocked`: the next step's regions, all conflicting, which stays on
    /// top. Sorted.
    Applied {
        steps: usize,
        skipped: Vec<Report>,
        blocked: Option<Vec<Report>>,
    },
    /// All or nothing: step `step` (1-based) conflicts in these regions; nothing applied.
    Conflicts { step: usize, regions: Vec<Report> },
    /// `--partial`: the top step's every region conflicts; nothing applied, it stays on top
    /// (for a revert: nothing applied).
    Blocked { regions: Vec<Report> },
    /// `--drop` removed the top step.
    Dropped,
    /// Nothing to undo or redo.
    Nothing(Notice),
    /// The change is outside the revert window (U22, exit 8).
    TooOld,
}

/// One region merged against the live text (U10), as the operation saw it: what the model
/// check's transition invariants read ([`crate::bounded`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegionNote {
    pub root: usize,
    pub start: usize,
    pub end: usize,
    /// The live text of its root (the window is `live[start..end]`).
    pub live: String,
    pub before: String,
    pub after: String,
    /// The merge's exact sides (v1.7): theirs read by root (v1.8), and the roots of what
    /// each side's edits insert.
    pub ours: Vec<Edit>,
    pub theirs: Vec<Edit>,
    pub ours_roots: Vec<Vec<Prov>>,
    pub theirs_roots: Vec<Vec<Prov>>,
    pub tainted: bool,
    pub erased: bool,
    pub base_doc_nonempty: bool,
    /// Merged cleanly (and so applied, unless all or nothing refused the step).
    pub clean: bool,
    /// The `at_end` it was merged with (U10).
    pub at_end: bool,
    /// O5 landed in it.
    pub o5_landed: bool,
    /// Two different insertions at its end conflicted because `at_end` was false.
    pub same_point_end: bool,
    /// O4a made it conflict: a kept ours edit would put back a live root (v1.8).
    pub o4a: bool,
}

/// One planned undo or redo step (U13–U17): what it applied, what it reported, and how
/// many regions it pushed on the opposite stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepNote {
    /// Indices (in the batch) of the regions applied.
    pub applied: Vec<usize>,
    /// The conflicting regions as reported (U11; skipped, blocked, or all or nothing's).
    pub reports: Vec<Report>,
    /// Regions pushed on the opposite stack (none when nothing was applied).
    pub pushed: usize,
}

/// The case classes an operation hit (§8 Volume; the trace runner counts them).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits {
    /// `write --base` at the end of the text: its case (A–D; [`merge::Rules::end_break`]).
    pub end_break: Option<merge::EndBreak>,
    /// A clean `write --base` a character diff reads one line off ([`merge::Rules::shared_start`]).
    pub shared_start: bool,
    /// ... where v0.9.7's character-trimmed sides conflicted. Clean writes only (set after
    /// `merge::classes`'s `if !clean { return; }`), never a refused one.
    pub shared_start_was_conflict: bool,
    /// A `write --base` refused over two different changes of one line.
    pub words_same_line: bool,
    /// A `write --base` where a line rewritten into several met the other side's change.
    pub multiline_rewrite: bool,
    /// O5 landed in an undo, redo or revert region.
    pub eof_append_undo: bool,
    /// O5 landed in `write --base`.
    pub eof_append_write: bool,
    /// O2: an insertion strictly inside the other side's range.
    pub insert_inside: bool,
    /// O1 in an undo, redo or revert region.
    pub overlap: bool,
    /// A taint conflict (U9).
    pub taint: bool,
    /// An erased conflict (U22).
    pub erased: bool,
    /// `--partial` applied a step with several regions and skipped some (U14).
    pub multi_hunk_partial: bool,
    /// `--partial` left an all-conflicting step on top (U14).
    pub stays_on_top: bool,
    /// A redo of a step whose undo skipped regions (U17).
    pub redo_after_partial: bool,
    /// An undo or redo with `--steps N`, N ≥ 2, applied ≥ 2 steps (U13).
    pub steps_n: bool,
    /// `undo --for` applied (U2).
    pub undo_for: bool,
    /// `--drop` (U14).
    pub dropped: bool,
    /// Nothing, with "cleared by purge" (U19).
    pub cleared_by_purge: bool,
    /// Nothing, with "history lost" (U18).
    pub history_lost: bool,
    /// Nothing, with "history lost": the stack ran out and the step bound had dropped its
    /// older batches (U6, v1.19).
    pub history_lost_to_the_bound: bool,
    /// Two `write --base` insertions at one point of an empty doc conflicted (O5).
    pub empty_base_double_write: bool,
    /// O5 landed for a region whose own base is empty (U12's worked case).
    pub last_line_after_append: bool,
    /// Same-point insertions at the doc's end conflicted because the whole doc was empty
    /// in the merge's base (U10).
    pub whole_doc_delete_then_append: bool,
    /// A planned step had two regions touching on one root (U8, U10).
    pub touching_regions: bool,
    /// A revert's change was outside the window.
    pub too_old: bool,
    /// A clean region whose merge hunks differ from a fresh diff of its window: repeated
    /// text, where only element identity (U10) says which characters change.
    pub identity_case: bool,
    /// A merged region whose exact sides differ from the sides a diff of strings would
    /// give (`diff(after, before)`, `diff(after, window)`): finding F3's class (v1.7).
    pub rediff_differs: bool,
    /// A merged region whose theirs holds an insertion at the window's start or end (U8:
    /// pulled inside).
    pub edge_insert: bool,
    /// An undo, redo or revert deleted a character whose root is not one the change it
    /// reverses inserted (U10a by root, v1.8). `hist.undo_own_only`, enforced.
    pub foreign_deleted: bool,
    /// The roots an applied undo, redo or revert may remove (U10a, v1.9): over its steps, the
    /// base roots the ours of each **applied** region deletes. Empty otherwise. The trace
    /// test checks the kit's removals against it.
    pub own_roots: BTreeSet<Prov>,
    /// v1.8: O4 took once an ours edit that inserts (two restorations of one root met).
    pub o4_restore: bool,
    /// v1.8: O4a made a region conflict (a kept ours edit would put back a live root).
    pub o4a: bool,
    /// v1.8: a merged window held a character counted as base by root only (by element
    /// identity it is foreign: someone removed the base's element and put it back).
    pub base_by_root: bool,
    /// The case class "concurrent restores of one root" (§8, v1.8): any of the three above.
    pub concurrent_restore: bool,
    /// I1 failed after the operation, or after any step of an undo or redo (v1.9): two live
    /// elements share a root (v1.8).
    pub i1_violated: bool,
    /// A revert: U22a's property held (conflicts ⊇ undo's on the same state, same bounds,
    /// same text where both apply). `false` on anything but a revert.
    pub revert_superset_ok: bool,
    /// A revert: its regions, and how many conflict where undo would apply (U22a's cost).
    pub revert_regions: usize,
    pub revert_extra_conflicts: usize,
    /// Every region merged (U10), in order.
    pub notes: Vec<RegionNote>,
    /// Every undo or redo step planned, in order.
    pub steps: Vec<StepNote>,
}

/// The oracle's state.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Model {
    /// Every root's text.
    pub texts: Vec<String>,
    /// Every root's characters (owner, id, provenance root; v1.8), one per character of
    /// its text.
    pub elems: Vec<Vec<Elem>>,
    /// Owner names (`who[0]` is the import's, empty).
    pub who: Vec<Pid>,
    /// The newest change's id.
    pub head: ChangeId,
    pub stacks: BTreeMap<Pid, Stacks>,
    /// Revert records in the window (U22).
    pub records: BTreeMap<ChangeId, Record>,
    /// Pids that made any change.
    pub authors: BTreeSet<Pid>,
    /// Pids that made a change before the last restart (U18).
    pub authors_before_restart: BTreeSet<Pid>,
    pub bounds: Bounds,
    /// Who made each change (an index into [`Model::who`]): a provenance root's author, for
    /// D1. Kept only when D1 can widen (`bounds.tokens` isn't characters), so the model
    /// check's states under single-letter alphabets are as before. Absent: the import (0).
    pub change_owner: BTreeMap<ChangeId, u16>,
    /// The authored hunks of the change being made, handed from D1 to its commit (always
    /// `None` between operations).
    authored_next: Option<Vec<(usize, Vec<Edit>)>>,
    /// The pid whose run (U17, v1.20) the change being committed is: their redo entries keep
    /// their run's regions through it (always `None` between operations).
    run_of: Option<Pid>,
    /// The hunks of changes whose records left the window ([`Model::tick`]): where they wrote and
    /// how much, for R9's walk back (the kit keeps a change's shape for the doc's life). Only a
    /// tick fills it.
    pub shapes_gone: BTreeMap<ChangeId, Vec<(usize, Vec<Edit>)>>,
}

/// A merged clean region: (index in the batch, merged window text, its edits in window
/// coordinates, the roots of what each inserts).
type Clean = (usize, String, Vec<Edit>, Vec<Vec<Prov>>);

/// One change's edits per root, canonical, with the roots of what each edit inserts: `None`
/// for fresh text (every element its own root), else one root per inserted character (a
/// restoration, U23).
type Change = Vec<(usize, Vec<Edit>, Option<Vec<Vec<Prov>>>)>;

impl Model {
    /// A doc whose roots hold `texts`, its newest change being `head` (an import is no
    /// participant's batch, U4).
    pub fn new(texts: Vec<String>, head: ChangeId, bounds: Bounds) -> Self {
        let mut k = 0;
        let elems = texts
            .iter()
            .map(|t| {
                t.chars()
                    .map(|_| {
                        k += 1;
                        let p = Prov(0, k - 1);
                        Elem {
                            owner: 0,
                            id: p,
                            prov: p,
                        }
                    })
                    .collect()
            })
            .collect();
        Model {
            elems,
            who: vec![String::new()],
            texts,
            head,
            stacks: BTreeMap::new(),
            records: BTreeMap::new(),
            authors: BTreeSet::new(),
            authors_before_restart: BTreeSet::new(),
            bounds,
            change_owner: BTreeMap::new(),
            authored_next: None,
            run_of: None,
            shapes_gone: BTreeMap::new(),
        }
    }

    /// D1 (v1.10, the authored-ranges amendment): a diff-based change by `pid` to `root`
    /// (`es`, canonical, its authored ranges) is never built from someone else's text. Each
    /// hunk is widened to the tokens it touches; inside, a kept character stays only if its
    /// provenance root's author is `pid` ([`lines::authored_hunks`], the kit's own function).
    /// `extra`: ranges of the live text the `rewrite-merged-ranges` mutant also takes.
    fn d1(&self, pid: &str, root: usize, es: Vec<Edit>, extra: &[(usize, usize)]) -> Vec<Edit> {
        let m = mutant::active();
        if es.is_empty() || m == Mutant::D1ReuseForeign {
            return es;
        }
        let tokens = if m == Mutant::D1RewriteWholeLine {
            lines::Tokens::Lines
        } else {
            self.bounds.tokens
        };
        let old = &self.texts[root];
        let me = self.who.iter().position(|w| w == pid).map(|k| k as u16);
        // byte offset -> the character's provenance root's author
        let starts: Vec<usize> = old.char_indices().map(|(b, _)| b).collect();
        let els = &self.elems[root];
        let owned = |at: usize| -> bool {
            let Ok(i) = starts.binary_search(&at) else {
                return false;
            };
            let owner = self.change_owner.get(&els[i].prov.0).copied().unwrap_or(0);
            owner != 0 && Some(owner) == me
        };
        let mut hunks: Vec<diff::Hunk> = es.into_iter().map(diff::Hunk::from).collect();
        // the mutant: theirs' merged ranges join the authored ones, as same-text rewrites
        for &(lo, hi) in extra {
            if lo < hi && !hunks.iter().any(|h| h.start < hi && lo < h.end) {
                hunks.push(diff::Hunk {
                    start: lo,
                    end: hi,
                    insert: old[lo..hi].to_owned(),
                });
            }
        }
        hunks.sort_by_key(|h| (h.start, h.end));
        let hunks = canonical_hunks(hunks);
        lines::authored_hunks(old, &hunks, tokens, &owned)
            .into_iter()
            .map(Edit::from)
            .collect()
    }

    /// `(undo, redo)` depths of `pid`.
    pub fn depths(&self, pid: &str) -> (usize, usize) {
        self.stacks
            .get(pid)
            .map_or((0, 0), |s| (s.undo.len(), s.redo.len()))
    }

    // ---------- changes ----------

    /// `edit`: explicit hunks per root (sorted, non-overlapping, valid), one batch (U1).
    pub fn edit(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        edits: Vec<(usize, Vec<Edit>)>,
    ) -> Outcome {
        let authored: Vec<(usize, Vec<Edit>)> = edits
            .into_iter()
            .map(|(r, es)| (r, hunk::canonical(es)))
            .collect();
        let edits = authored
            .iter()
            .map(|(r, es)| (*r, self.d1(pid, *r, es.clone(), &[])))
            .collect();
        self.authored_next = Some(authored);
        self.new_batch(pid, obo, edits)
    }

    /// `replace_text`: the root becomes `new`, through the kit's pipeline (D1).
    pub fn replace(&mut self, pid: &str, obo: Option<&str>, root: usize, new: &str) -> Outcome {
        let authored = pipeline(&self.texts[root], new);
        let edits = self.d1(pid, root, authored.clone(), &[]);
        self.authored_next = Some(vec![(root, authored)]);
        self.new_batch(pid, obo, vec![(root, edits)])
    }

    /// `restore`: every root becomes `targets`' text, as one batch of the caller (U5, D1).
    pub fn restore(&mut self, pid: &str, obo: Option<&str>, targets: &[String]) -> Outcome {
        let edits = targets
            .iter()
            .enumerate()
            .map(|(r, t)| (r, pipeline(&self.texts[r], t)))
            .collect::<Vec<_>>();
        let authored = edits.clone();
        let edits = edits
            .into_iter()
            .map(|(r, es)| (r, self.d1(pid, r, es, &[])))
            .collect();
        self.authored_next = Some(authored);
        self.new_batch(pid, obo, edits)
    }

    /// `write --base`: what the caller changed from `base` to `ours`, merged onto root
    /// `root` (§4).
    pub fn write_base(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        root: usize,
        base: &str,
        ours: &str,
    ) -> (Outcome, Hits) {
        let mut hits = Hits::default();
        let (m, rules) = merge::merge3(base, ours, &self.texts[root]);
        hits.eof_append_write = rules.o5_landed;
        hits.insert_inside = rules.o2;
        hits.end_break = rules.end_break;
        hits.shared_start = rules.shared_start;
        hits.shared_start_was_conflict = rules.shared_start_was_conflict;
        hits.words_same_line = rules.words_same_line;
        hits.multiline_rewrite = rules.multiline_rewrite;
        match m {
            Merged::Clean { edits, .. } => {
                // the authored ranges are ours' hunks; the mutant also takes theirs' ranges
                let theirs = if mutant::active() == Mutant::D1RewriteMergedRanges {
                    let live = &self.texts[root];
                    pipeline(base, live)
                        .into_iter()
                        .scan(0isize, |shift, e| {
                            let at = (e.start as isize + *shift) as usize;
                            *shift += e.growth();
                            Some((at, at + e.insert.len()))
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let authored = edits.clone();
                let edits = self.d1(pid, root, edits, &theirs);
                self.authored_next = Some(vec![(root, authored)]);
                (self.new_batch(pid, obo, vec![(root, edits)]), hits)
            }
            Merged::Conflict => {
                hits.empty_base_double_write = base.is_empty() && rules.same_point_at_window_end;
                let regions = merge::write_base_regions(root, base, ours, &self.texts[root]);
                debug_assert!(!regions.is_empty(), "a conflict has a region");
                (Outcome::WriteConflict(regions), hits)
            }
        }
    }

    /// A participant's batch: applied, recorded, on their undo stack; it empties their redo
    /// stack (U7). A change that changes nothing is no batch.
    fn new_batch(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        edits: Vec<(usize, Vec<Edit>)>,
    ) -> Outcome {
        let edits = edits.into_iter().map(|(r, es)| (r, es, None)).collect();
        self.new_batch_del(pid, obo, edits).0
    }

    /// [`Model::new_batch`] for a change with roots (a revert's), and the elements it
    /// deleted.
    fn new_batch_del(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        edits: Change,
    ) -> (Outcome, Vec<Elem>) {
        match self.commit(pid, obo, edits) {
            Some((id, regions, deleted)) => {
                let st = self.stacks.entry(pid.to_owned()).or_default();
                st.redo.clear();
                st.redo_lost_to_the_bound = false;
                st.cleared = false;
                // any other batch of the person closes their open group (U3 (e))
                st.open = None;
                st.undo.push(Batch {
                    on_behalf_of: obo.map(str::to_owned),
                    regions,
                    after_partial: false,
                    run: None,
                });
                self.bound(pid);
                (Outcome::Changed(Some(id)), deleted)
            }
            None => (Outcome::Changed(None), Vec::new()),
        }
    }

    /// U6 (R5): at most `depth` batches and `max_bytes` of region text per pid, both stacks
    /// together; the oldest go first.
    fn bound(&mut self, pid: &str) {
        let b = self.bounds;
        let Some(st) = self.stacks.get_mut(pid) else {
            return;
        };
        let bytes = |st: &Stacks| -> usize {
            st.undo
                .iter()
                .chain(&st.redo)
                // a redo entry's run regions (v1.20) are region text it holds too
                .flat_map(|b| b.regions.iter().chain(b.run.iter().flatten()))
                .map(|r| {
                    r.before.len()
                        + r.after.len()
                        + r.theirs.iter().map(|e| e.insert.len()).sum::<usize>()
                })
                .sum()
        };
        while st.undo.len() + st.redo.len() > b.depth || bytes(st) > b.max_bytes {
            // the step bound's drop loses history (U6, v1.19: said when the stack runs out)
            let stepped = st.undo.len() + st.redo.len() > b.depth;
            if !st.undo.is_empty() {
                st.undo.remove(0);
                st.undo_lost_to_the_bound |= stepped;
            } else if !st.redo.is_empty() {
                st.redo.remove(0);
                st.redo_lost_to_the_bound |= stepped;
            } else {
                break;
            }
        }
    }

    /// Apply one change (canonical edits per root) by `author`: carry every region held
    /// (stacks and records) through it, record it (U22). `None` when it changes nothing.
    /// Returns its id, its regions (U8: one per canonical hunk) and the elements it
    /// deleted. Its new elements get ids `(id, ordinal)`, front to back across roots; each
    /// is its own root, or the root `edits` gives it (a restoration, U23).
    fn commit(
        &mut self,
        author: &str,
        obo: Option<&str>,
        mut edits: Change,
    ) -> Option<(ChangeId, Vec<Region>, Vec<Elem>)> {
        let authored_next = self.authored_next.take();
        edits.retain(|(_, es, _)| !es.is_empty());
        edits.sort_by_key(|(r, _, _)| *r);
        if edits.is_empty() {
            return None;
        }
        let me = match self.who.iter().position(|w| w == author) {
            Some(k) => k as u16,
            None => {
                self.who.push(author.to_owned());
                (self.who.len() - 1) as u16
            }
        };
        let mut regions = Vec::new();
        let mut deleted = Vec::new();
        let hunks: Vec<(usize, Vec<Edit>)> =
            edits.iter().map(|(r, es, _)| (*r, es.clone())).collect();
        let id = self.head + 1;
        let mut ord: u32 = 0;
        for (root, es, provs) in edits {
            let before = std::mem::take(&mut self.texts[root]);
            let after = hunk::apply(&before, &es);
            // the new elements, front to back: ids in order, roots their own or given (U23)
            let new: Vec<Vec<Elem>> = es
                .iter()
                .enumerate()
                .map(|(k, e)| {
                    let n = e.insert.chars().count();
                    let given = provs.as_ref().map(|p| &p[k]);
                    debug_assert!(given.map_or(true, |p| p.len() == n), "a root per char");
                    let v = (0..n)
                        .map(|j| {
                            let me_id = Prov(id, ord + j as u32);
                            Elem {
                                owner: me,
                                id: me_id,
                                prov: given.map_or(me_id, |p| p[j]),
                            }
                        })
                        .collect();
                    ord += n as u32;
                    v
                })
                .collect();
            // spliced in, edit by edit, back to front (character indices)
            let els = &mut self.elems[root];
            let mut gone: Vec<Vec<Elem>> = vec![Vec::new(); es.len()];
            for (k, e) in es.iter().enumerate().rev() {
                let r = hunk::chars_in(&before, e.start, e.end);
                gone[k] = els.splice(r, new[k].iter().copied()).collect();
            }
            debug_assert_eq!(els.len(), after.chars().count());
            let mut delta: isize = 0;
            for (k, e) in es.iter().enumerate() {
                let start = (e.start as isize + delta) as usize;
                delta += e.growth();
                let was = before[e.start..e.end].to_owned();
                regions.push(Region {
                    root,
                    start,
                    end: start + e.insert.len(),
                    ours: vec![Edit {
                        start: 0,
                        end: e.insert.len(),
                        insert: was.clone(),
                    }],
                    theirs: Vec::new(),
                    before_roots: gone[k].iter().map(|x| x.prov).collect(),
                    after_roots: new[k].iter().map(|x| x.prov).collect(),
                    after_ids: new[k].iter().map(|x| x.id).collect(),
                    before: was,
                    after: e.insert.clone(),
                    tainted: false,
                    base_doc_nonempty: !after.is_empty(),
                    erased: false,
                });
            }
            deleted.extend(gone.into_iter().flatten());
            self.carry_all(root, &es);
            self.texts[root] = after;
        }
        self.head += 1;
        if self.bounds.tokens != lines::Tokens::Chars {
            self.change_owner.insert(self.head, me);
        }
        self.authors.insert(author.to_owned());
        self.records.insert(
            self.head,
            Record {
                author: author.to_owned(),
                on_behalf_of: obo.map(str::to_owned),
                authored: authored_next
                    .map(|mut a| {
                        a.retain(|(_, es)| !es.is_empty());
                        a.sort_by_key(|(r, _)| *r);
                        a
                    })
                    .unwrap_or_else(|| hunks.clone()),
                hunks,
                edges: regions
                    .iter()
                    .map(|r| Edges {
                        start: r.start,
                        end: r.end,
                        start_taint: false,
                        end_taint: false,
                        theirs: Vec::new(),
                    })
                    .collect(),
                regions: regions.clone(),
            },
        );
        Some((self.head, regions, deleted))
    }

    /// Carry every held region through a change to `root` (U8, U9).
    fn carry_all(&mut self, root: usize, es: &[Edit]) {
        for (pid, st) in self.stacks.iter_mut() {
            group::touch(st, root, es);
            for b in st.undo.iter_mut().chain(st.redo.iter_mut()) {
                carry_regions(&mut b.regions, root, es);
            }
            // U17's run (v1.20): a change that isn't the pid's own run ends it for every
            // redo entry of theirs; their run's regions are never carried (the kit's plant
            // `run-not-ended-by-a-change`, the oracle's unit tests: the run kept through any change)
            if self.run_of.as_ref() != Some(pid) && !planted("run-not-ended-by-a-change") {
                st.redo.iter_mut().for_each(|b| b.run = None);
            }
        }
        for rec in self.records.values_mut() {
            carry_regions(&mut rec.regions, root, es);
            for (r, ed) in rec.regions.iter().zip(rec.edges.iter_mut()) {
                if r.root != root {
                    continue;
                }
                // each edge on its own (U22a); theirs over the window they bound (R11)
                ed.theirs = if ed.start_taint || ed.end_taint {
                    Vec::new()
                } else {
                    window::carry_theirs(ed.start, ed.end, &r.after, &ed.theirs, es)
                        .unwrap_or_default()
                };
                ed.start_taint |= hunk::crosses(ed.start, es);
                ed.end_taint |= hunk::crosses(ed.end, es);
                ed.start = hunk::carry(ed.start, es, Side::Start);
                ed.end = hunk::carry(ed.end, es, Side::End);
            }
        }
    }

    // ---------- undo, redo, revert ----------

    /// `undo` (U13, U14; `--for`, U2).
    pub fn undo(&mut self, pid: &str, obo: Option<&str>, req: &Request) -> (Outcome, Hits) {
        if mutant::active() == mutant::Mutant::OraclePanics && self.depths(pid).0 > 0 {
            panic!("harness mutant: the oracle panics on an undo");
        }
        self.undo_redo(pid, obo, req, false)
    }

    /// `redo` (U17).
    pub fn redo(&mut self, pid: &str, obo: Option<&str>, req: &Request) -> (Outcome, Hits) {
        self.undo_redo(pid, obo, req, true)
    }

    fn undo_redo(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        req: &Request,
        redo: bool,
    ) -> (Outcome, Hits) {
        // mutant i1-per-request: the request judged as one change (v1.8's I1). O4a waived on
        // every step but the last when the request, so planned all or nothing, applies and
        // leaves each root live at most once (the same plan for both modes: no conflict)
        if mutant::active() == Mutant::I1PerRequest && req.mode != Mode::Drop {
            let mut w = self.clone();
            let all = Request {
                mode: Mode::All,
                ..req.clone()
            };
            let (o, h) = w.plan_steps(pid, obo, &all, redo, true);
            if matches!(o, Outcome::Applied { .. }) && w.i1() {
                *self = w;
                return (o, h);
            }
        }
        self.plan_steps(pid, obo, req, redo, false)
    }

    /// [`Model::undo_redo`]'s plan (U13, U14, U17; R7). `waive`: mutant i1-per-request's
    /// waiver of O4a on every step but the last (false on the oracle of record).
    fn plan_steps(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        req: &Request,
        redo: bool,
        waive: bool,
    ) -> (Outcome, Hits) {
        let mut hits = Hits::default();
        let st = self.stacks.entry(pid.to_owned()).or_default();
        // an undo or redo closes the person's open group (U3 (f)), whatever it finds
        st.open = None;
        let cleared = st.cleared;
        let lost_to_the_bound = if redo {
            st.redo_lost_to_the_bound
        } else {
            st.undo_lost_to_the_bound
        };
        let src = if redo { &st.redo } else { &st.undo };
        let want = if req.mode == Mode::Drop {
            1
        } else {
            req.steps.max(1)
        };
        let picked: Vec<usize> = (0..src.len())
            .rev()
            .filter(|&k| match &req.for_person {
                Some(p) => src[k].on_behalf_of.as_ref() == Some(p),
                None => true,
            })
            .take(want)
            .collect();
        if picked.is_empty() {
            let notice = if cleared {
                hits.cleared_by_purge = true;
                self.stacks.get_mut(pid).expect("entry made above").cleared = false;
                Notice::ClearedByPurge
            } else if src.is_empty() && lost_to_the_bound {
                // U6 (v1.19): the stack ran out, and the bound had dropped older batches
                hits.history_lost_to_the_bound = true;
                Notice::HistoryLost
            } else if !redo && src.is_empty() && self.authors_before_restart.contains(pid) {
                hits.history_lost = true;
                Notice::HistoryLost
            } else {
                Notice::Plain
            };
            return (Outcome::Nothing(notice), hits);
        }
        if req.mode == Mode::Drop {
            let st = self.stacks.get_mut(pid).expect("entry made above");
            if redo {
                st.redo.remove(picked[0]);
                // a redo step dropped unapplied: the doc now differs from what the undos of
                // the entries below it left (U17's run, v1.20)
                st.redo.iter_mut().for_each(|b| b.run = None);
            } else {
                st.undo.remove(picked[0]);
            }
            hits.dropped = true;
            return (Outcome::Dropped, hits);
        }
        // plan on a scratch copy (U13): every step applied to it, carrying the rest
        let mut work = self.clone();
        let mut foreign = false;
        let mut i1_failed = false;
        let mut own_all = BTreeSet::new();
        let mut done = 0;
        let mut skipped = Vec::new();
        let mut blocked = None;
        // U17's run (v1.20): it holds while every step so far redid the top entry by its
        // run's regions, whole; `all_run`: every step of the request is the pid's own run
        let (mut run_holds, mut all_run) = (true, true);
        for (k, &idx) in picked.iter().enumerate() {
            let batch = {
                let st = &work.stacks[pid];
                if redo {
                    st.redo[idx].clone()
                } else {
                    st.undo[idx].clone()
                }
            };
            // the top redo entry while its run holds: the doc is as its undo left it, so it
            // merges its regions as they were then (U17, v1.20)
            let on_run =
                redo && run_holds && batch.run.is_some() && idx + 1 == work.stacks[pid].redo.len();
            let batch = match on_run {
                true => Batch {
                    regions: batch.run.clone().expect("on the run: its regions"),
                    ..batch
                },
                false => batch,
            };
            if redo && batch.after_partial {
                hits.redo_after_partial = true;
            }
            if touching(&batch.regions) {
                hits.touching_regions = true;
            }
            let last = k + 1 == picked.len();
            let (clean, conflicts) =
                work.merge_regions(&batch.regions, &mut hits, waive && !last, on_run);
            let applied: Vec<usize> = clean.iter().map(|c| c.0).collect();
            // mutant (iii): --partial reports a different set (it leaves taints out)
            let reported: Vec<Report> =
                if req.mode == Mode::Partial && mutant::active() == Mutant::PartialHidesTaint {
                    conflicts
                        .iter()
                        .filter(|c| c.kind != Kind::Taint)
                        .cloned()
                        .collect()
                } else {
                    conflicts.clone()
                };
            if !conflicts.is_empty() {
                match req.mode {
                    Mode::All => {
                        hits.steps.push(StepNote {
                            applied: Vec::new(),
                            reports: sorted(reported.clone()),
                            pushed: 0,
                        });
                        return (
                            Outcome::Conflicts {
                                step: k + 1,
                                regions: sorted(conflicts),
                            },
                            hits,
                        );
                    }
                    _ if clean.is_empty() => {
                        hits.stays_on_top = true;
                        hits.steps.push(StepNote {
                            applied: Vec::new(),
                            reports: sorted(reported.clone()),
                            pushed: 0,
                        });
                        blocked = Some(sorted(reported));
                        break;
                    }
                    _ => {
                        if batch.regions.len() > 1 {
                            hits.multi_hunk_partial = true;
                        }
                    }
                }
            }
            let partial = !conflicts.is_empty();
            let skipped_idx: Vec<usize> = (0..batch.regions.len())
                .filter(|i| !applied.contains(i))
                .collect();
            skipped.extend(reported.iter().cloned());
            // mutant r3-redo-rewrites-window: a redo rewrites each clean region's window whole
            let clean = if redo && mutant::active() == Mutant::RedoRewritesWindow {
                work.rewrite_windows(&batch.regions, clean)
            } else {
                clean
            };
            let edits = step_edits(&work.texts, &batch.regions, &clean);
            // the step is the pid's own run: an undo, or a redo by its run's regions applied
            // whole; any other ends the run for the steps still to come
            let own_run = !redo || (on_run && !partial);
            run_holds &= own_run;
            all_run &= own_run;
            work.run_of = own_run.then(|| pid.to_owned());
            let (mut inverse, gone) = work.apply_step(pid, obo, &batch.regions, &clean);
            work.run_of = None;
            // U10a by root (v1.8; v1.9: over the regions applied): only roots the change
            // this step reverses inserted there
            let own = own_roots(&batch.regions, &applied);
            foreign |= gone.iter().any(|x| !own.contains(&x.prov));
            own_all.extend(own);
            // I1 after every step (v1.9): each step is its own change
            i1_failed |= !work.i1();
            // mutant (iv): the redo entry also carries the skipped regions (redo retries them)
            if !redo && mutant::active() == Mutant::RedoRetriesSkipped {
                for &i in &skipped_idx {
                    let r = &batch.regions[i];
                    let es: &[Edit] = edits
                        .iter()
                        .find(|(root, _, _)| *root == r.root)
                        .map_or(&[], |(_, es, _)| es);
                    let start = hunk::carry(r.start, es, Side::Start);
                    let end = hunk::carry(r.end, es, Side::End).max(start);
                    inverse.push(Region {
                        start,
                        end,
                        before: r.after.clone(),
                        after: r.before.clone(),
                        ours: vec![Edit {
                            start: 0,
                            end: r.before.len(),
                            insert: r.after.clone(),
                        }],
                        theirs: Vec::new(),
                        before_roots: r.after_roots.clone(),
                        after_roots: r.before_roots.clone(),
                        after_ids: r.before_roots.clone(),
                        ..r.clone()
                    });
                }
            }
            hits.steps.push(StepNote {
                applied,
                reports: sorted(reported),
                pushed: inverse.len(),
            });
            let st = work.stacks.get_mut(pid).expect("entry made above");
            // a new batch on the pid's stacks withdraws the purge notice (U19)
            st.cleared = false;
            let (from, to) = if redo {
                (&mut st.redo, &mut st.undo)
            } else {
                (&mut st.undo, &mut st.redo)
            };
            // picked is newest first: removing idx moves none of the indices still to come
            from.remove(idx);
            to.push(Batch {
                on_behalf_of: batch.on_behalf_of.clone(),
                // an undo's redo entry: its regions as this step leaves them (U17's run)
                run: (!redo).then(|| inverse.clone()),
                regions: inverse,
                after_partial: partial,
            });
            work.bound(pid);
            done += 1;
        }
        if done == 0 {
            let regions = blocked.unwrap_or_default();
            return (Outcome::Blocked { regions }, hits);
        }
        self.commit_request(pid, obo, &work, &picked[..done], redo, all_run);
        // hist.undo_own_only (enforced; U10a by root, v1.8; over applied regions, v1.9)
        hits.foreign_deleted = foreign;
        hits.own_roots = own_all;
        // I1 after every step applied (v1.9), judged in the plan; the request's one change
        // leaves the last step's text and roots
        debug_assert!(
            self.i1() || i1_failed,
            "the last step's state is the request's"
        );
        hits.i1_violated = i1_failed;
        if done >= 2 {
            hits.steps_n = true;
        }
        if req.for_person.is_some() && !redo {
            hits.undo_for = true;
        }
        (
            Outcome::Applied {
                steps: done,
                skipped: sorted(skipped),
                blocked,
            },
            hits,
        )
    }

    /// The request as **one change** (U13; spec v1.15). `work` holds its steps
    /// committed one by one, each planned and judged on the state the steps before it left
    /// (O4a per step, I1 after each): the oracle's own composition of them, at element
    /// identity, is committed here as one change on the state before the request, which
    /// carries every region held through it once. An element a step inserted and a later step
    /// deleted is never made. The request's new stack entries (`work`'s last `steps.len()` on
    /// the opposite stack, in order) replace the batches it consumed (`steps`, newest first),
    /// each pushed as the kit pushes it, with the step changes' element names renamed to the
    /// one change's (and an element that is never made to a name no element has).
    fn commit_request(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        work: &Model,
        steps: &[usize],
        redo: bool,
        run: bool,
    ) {
        let head0 = self.head;
        let id = head0 + 1;
        let mut change: Change = Vec::new();
        let mut rename: BTreeMap<Prov, Prov> = BTreeMap::new();
        let mut ord: u32 = 0;
        for root in 0..self.texts.len() {
            let (text, els) = (&self.texts[root], &self.elems[root]);
            let at: Vec<usize> = text
                .char_indices()
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            let index: BTreeMap<Prov, usize> =
                els.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
            let (mut es, mut ps) = (Vec::new(), Vec::new());
            let (mut next, mut ins, mut ip) = (0usize, String::new(), Vec::new());
            for (w, ch) in work.elems[root].iter().zip(work.texts[root].chars()) {
                match index.get(&w.id) {
                    // a survivor: what was deleted or inserted since the last one is a hunk
                    Some(&i) => {
                        if i > next || !ins.is_empty() {
                            es.push(Edit {
                                start: at[next],
                                end: at[i],
                                insert: std::mem::take(&mut ins),
                            });
                            ps.push(std::mem::take(&mut ip));
                        }
                        next = i + 1;
                    }
                    // a new element: its own root (renamed), or the root a step put back
                    None => {
                        let me = Prov(id, ord);
                        ord += 1;
                        rename.insert(w.id, me);
                        ins.push(ch);
                        ip.push(if w.prov == w.id { me } else { w.prov });
                    }
                }
            }
            if next < els.len() || !ins.is_empty() {
                es.push(Edit {
                    start: at[next],
                    end: text.len(),
                    insert: ins,
                });
                ps.push(ip);
            }
            if !es.is_empty() {
                change.push((root, es, Some(ps)));
            }
        }
        // the request is the pid's own run (U17, v1.20): their redo entries keep their run
        self.run_of = run.then(|| pid.to_owned());
        self.commit(pid, obo, change);
        self.run_of = None;
        debug_assert_eq!(
            self.texts, work.texts,
            "the one change leaves the steps' text"
        );
        // the step changes' names: a made element's, the one change's; any other, none
        let mut spare = u32::MAX;
        let made_by_steps = |p: &Prov| p.0 > head0 && p.0 <= work.head;
        let mut name = |p: &mut Prov| {
            if made_by_steps(p) {
                *p = *rename.entry(*p).or_insert_with(|| {
                    spare -= 1;
                    Prov(id, spare)
                });
            }
        };
        let fresh: Vec<Batch> = {
            let st = &work.stacks[pid];
            let to = if redo { &st.undo } else { &st.redo };
            to[to.len().saturating_sub(steps.len())..].to_vec()
        };
        // consumed: `steps` is newest first, so removing one moves none still to come
        {
            let st = self
                .stacks
                .get_mut(pid)
                .expect("the request's pid has stacks");
            st.cleared = false;
            let from = if redo { &mut st.redo } else { &mut st.undo };
            for &idx in steps {
                from.remove(idx);
            }
        }
        for mut b in fresh {
            for r in &mut b.regions {
                r.before_roots.iter_mut().for_each(&mut name);
                r.after_roots.iter_mut().for_each(&mut name);
                r.after_ids.iter_mut().for_each(&mut name);
            }
            for r in b.run.iter_mut().flatten() {
                r.before_roots.iter_mut().for_each(&mut name);
                r.after_roots.iter_mut().for_each(&mut name);
                r.after_ids.iter_mut().for_each(&mut name);
            }
            let st = self
                .stacks
                .get_mut(pid)
                .expect("the request's pid has stacks");
            if redo {
                st.undo.push(b);
            } else {
                st.redo.push(b);
            }
            self.bound(pid);
        }
    }

    /// `revert <change>` (U22): the record's regions merged as one undo step (R8); a new
    /// batch of the reverter.
    pub fn revert(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        change: ChangeId,
        partial: bool,
    ) -> (Outcome, Hits) {
        let mut hits = Hits::default();
        let Some(rec) = self.records.get(&change) else {
            hits.too_old = true;
            return (Outcome::TooOld, hits);
        };
        let regions = revert_regions(rec);
        let undo_regions = rec.regions.clone();
        if touching(&regions) {
            hits.touching_regions = true;
        }
        let (clean, conflicts) = self.merge_regions(&regions, &mut hits, false, false);
        // U22a's property, against undo of the same change on the same state
        let mut probe = Hits::default();
        let (u_clean, u_conflicts) = self.merge_regions(&undo_regions, &mut probe, false, false);
        let bounds = |r: &Region| (r.root, r.start, r.end);
        let same_bounds = regions.len() == undo_regions.len()
            && regions
                .iter()
                .zip(&undo_regions)
                .all(|(a, b)| bounds(a) == bounds(b));
        let u_conflicting: BTreeSet<usize> = (0..undo_regions.len())
            .filter(|i| !u_clean.iter().any(|c| c.0 == *i))
            .collect();
        let r_conflicting: BTreeSet<usize> = (0..regions.len())
            .filter(|i| !clean.iter().any(|c| c.0 == *i))
            .collect();
        let same_text = clean.iter().all(|(i, text, _, _)| {
            u_clean
                .iter()
                .find(|c| c.0 == *i)
                .map_or(true, |c| c.1 == *text)
        });
        hits.revert_superset_ok =
            same_bounds && r_conflicting.is_superset(&u_conflicting) && same_text;
        hits.revert_regions = regions.len();
        hits.revert_extra_conflicts = r_conflicting.difference(&u_conflicting).count();
        debug_assert_eq!(u_conflicts.len(), u_conflicting.len());
        // mutant u13-refused-revert-applies: a refused all-or-nothing revert still applies
        // its clean regions (and reports the conflict)
        let leaks = !conflicts.is_empty()
            && !partial
            && !clean.is_empty()
            && mutant::active() == Mutant::RefusedRevertApplies;
        if !conflicts.is_empty() && !leaks {
            if !partial {
                let regions = sorted(conflicts);
                return (Outcome::Conflicts { step: 1, regions }, hits);
            }
            if clean.is_empty() {
                let regions = sorted(conflicts);
                return (Outcome::Blocked { regions }, hits);
            }
        }
        // mutant r3-revert-rewrites-window: each clean region's window rewritten whole
        let clean = if mutant::active() == Mutant::RevertRewritesWindow {
            self.rewrite_windows(&regions, clean)
        } else {
            clean
        };
        let edits = step_edits(&self.texts, &regions, &clean);
        let (_, deleted) = self.new_batch_del(pid, obo, edits);
        // hist.undo_own_only (enforced; U10a by root, v1.8): only roots the change inserted,
        // in the regions applied (v1.9)
        let applied: Vec<usize> = clean.iter().map(|c| c.0).collect();
        let own = own_roots(&regions, &applied);
        hits.foreign_deleted = deleted.iter().any(|x| !own.contains(&x.prov));
        hits.own_roots = own;
        hits.i1_violated = !self.i1();
        if leaks {
            let regions = sorted(conflicts);
            return (Outcome::Conflicts { step: 1, regions }, hits);
        }
        (
            Outcome::Applied {
                steps: 1,
                skipped: sorted(conflicts),
                blocked: None,
            },
            hits,
        )
    }

    /// Merge each region against the live text (U10): the clean ones, and the reports of
    /// the conflicting ones (U11). The window is read by root (U8, v1.8); O4 on (range,
    /// roots); then O4a against the live text.
    /// `waive_o4a`: mutant i1-per-request's waiver (always false on the oracle of record).
    fn merge_regions(
        &self,
        regions: &[Region],
        hits: &mut Hits,
        waive_o4a: bool,
        on_run: bool,
    ) -> (Vec<Clean>, Vec<Report>) {
        let mut clean = Vec::new();
        let mut conflicts = Vec::new();
        for (i, r) in regions.iter().enumerate() {
            let live = &self.texts[r.root];
            let report = |kind| report(live, r, kind);
            let mut note = RegionNote {
                root: r.root,
                start: r.start,
                end: r.end,
                live: live.clone(),
                before: r.before.clone(),
                after: r.after.clone(),
                ours: r.ours.clone(),
                theirs: Vec::new(),
                ours_roots: Vec::new(),
                theirs_roots: Vec::new(),
                tainted: r.tainted,
                erased: r.erased,
                base_doc_nonempty: r.base_doc_nonempty,
                clean: false,
                at_end: false,
                o5_landed: false,
                same_point_end: false,
                o4a: false,
            };
            if r.erased {
                hits.erased = true;
                conflicts.push(report(Kind::Erased));
                hits.notes.push(note);
                continue;
            }
            // mutant (i): no taint rule
            if r.tainted && mutant::active() != Mutant::NoTaint {
                hits.taint = true;
                conflicts.push(report(Kind::Taint));
                hits.notes.push(note);
                continue;
            }
            let theirs = &live[r.start..r.end];
            let wels = &self.elems[r.root][hunk::chars_in(live, r.start, r.end)];
            let wroots: Vec<Prov> = wels.iter().map(|x| x.prov).collect();
            // U10: the live doc's end, and the whole doc non-empty in the base
            let at_end = match mutant::active() {
                // mutant (vi): O5 at every window end
                Mutant::O5EveryWindowEnd => true,
                // mutant (vii): O5 conditioned on the region's base, not the whole doc's
                Mutant::O5RegionBase => r.end == live.len() && !r.after.is_empty(),
                _ => r.end == live.len() && r.base_doc_nonempty,
            };
            let rediff = |a: &str, b: &str| -> Vec<Edit> {
                diff::hunks(a, b).into_iter().map(Edit::from).collect()
            };
            // U8 by root (v1.8): theirs read off the live window against the base's roots; a
            // tainted region keeps no theirs, and only mutant (i) merges one, on a diff
            let (exact, exact_roots) = if r.tainted {
                let d = rediff(&r.after, theirs);
                let p = hunk::provs_of(&r.after, &d, &wroots);
                (d, p)
            } else {
                let (th, p, by_root) =
                    window::read(&r.after, &r.after_roots, theirs, &wroots, &wroots);
                // the v1.7 reading at element identity: exactly the carried theirs on the
                // oracle of record; where it differs from the reading by root, a window
                // character is the base's by root only (a class)
                let wids: Vec<Prov> = wels.iter().map(|x| x.id).collect();
                let (by_id_th, _, by_id) =
                    window::read(&r.after, &r.after_ids, theirs, &wids, &wroots);
                // a run's regions (U17, v1.20) are not carried: the run's redos put back
                // elements of their own (U23: new elements, the same roots), so the doc stands as
                // the undo left it by root, and theirs read by root is empty
                if mutant::active() == Mutant::None && on_run {
                    debug_assert!(th.is_empty(), "a run's window is as its undo left it");
                } else if mutant::active() == Mutant::None {
                    debug_assert_eq!(by_id_th, r.theirs, "the identity reading is the carry");
                }
                if by_id != by_root {
                    hits.base_by_root = true;
                }
                (th, p)
            };
            debug_assert_eq!(
                hunk::apply(&r.after, &exact),
                theirs,
                "theirs rebuilds the window"
            );
            debug_assert_eq!(
                hunk::apply(&r.after, &r.ours),
                r.before,
                "ours gives before"
            );
            let ours_roots = hunk::provs_of(&r.after, &r.ours, &r.before_roots);
            if rediff(&r.after, &r.before) != r.ours || rediff(&r.after, theirs) != exact {
                hits.rediff_differs = true;
            }
            let n = r.after.len();
            if exact
                .iter()
                .any(|e| !e.insert.is_empty() && (e.start == 0 || e.end == n))
            {
                hits.edge_insert = true;
            }
            // O4 (v1.8): on (range, roots); mutant (x): on element identity
            let same = if mutant::active() == Mutant::ProvenanceIgnored {
                merge::Same::Identity
            } else {
                merge::Same::Root
            };
            // U10 (v1.7): the exact sets; mutant f3-rediff: sides found by diffing strings
            let (m, rules) = if mutant::active() == Mutant::Rediff {
                let a = rediff(&r.after, &r.before);
                let ap = hunk::provs_of(&r.after, &a, &r.before_roots);
                let b = rediff(&r.after, theirs);
                let bp = hunk::provs_of(&r.after, &b, &wroots);
                merge::merge_edits(&r.after, &a, &ap, &b, &bp, at_end, same)
            } else {
                merge::merge_edits(
                    &r.after,
                    &r.ours,
                    &ours_roots,
                    &exact,
                    &exact_roots,
                    at_end,
                    same,
                )
            };
            note.theirs = exact;
            note.ours_roots = ours_roots;
            note.theirs_roots = exact_roots;
            // O4a (v1.8): a root is put back at most once, against the live text as the step
            // merges it (after earlier steps), window included; mutants (x), (xi) have no O4a
            let m = match m {
                Merged::Clean { provs, .. }
                    if same == merge::Same::Root
                        && mutant::active() != Mutant::NoO4a
                        && !waive_o4a
                        && provs.iter().flatten().any(|p| self.live(r.root, *p)) =>
                {
                    note.o4a = true;
                    hits.o4a = true;
                    Merged::Conflict
                }
                m => m,
            };
            if rules.o4_insert {
                hits.o4_restore = true;
            }
            let ok = matches!(m, Merged::Clean { .. });
            note.at_end = at_end;
            note.o5_landed = rules.o5_landed && ok;
            note.same_point_end = rules.same_point_at_window_end;
            note.clean = ok;
            hits.notes.push(note);
            hits.insert_inside |= rules.o2;
            hits.overlap |= rules.o1;
            if rules.o5_landed && ok {
                hits.eof_append_undo = true;
                if r.after.is_empty() {
                    hits.last_line_after_append = true;
                }
            }
            if rules.same_point_at_window_end && r.end == live.len() && !r.base_doc_nonempty {
                hits.whole_doc_delete_then_append = true;
            }
            match m {
                Merged::Clean { text, edits, provs } => {
                    // the N4 case: a re-diff of the window would change other elements
                    let rediff: Vec<Edit> = diff::hunks(theirs, &text)
                        .into_iter()
                        .map(Edit::from)
                        .collect();
                    if rediff != edits {
                        hits.identity_case = true;
                    }
                    clean.push((i, text, edits, provs))
                }
                Merged::Conflict => conflicts.push(report(Kind::Overlap)),
            }
        }
        hits.concurrent_restore = hits.o4_restore || hits.o4a || hits.base_by_root;
        (clean, conflicts)
    }

    /// Mutants r3-redo-rewrites-window and r3-revert-rewrites-window: each clean region applied
    /// by rewriting its whole window (every window element deleted, the merged text put back,
    /// each character with the root the merge gives it) instead of the merge's own hunks
    /// (R3, U10). The text and its roots come out the same; the elements don't.
    fn rewrite_windows(&self, regions: &[Region], clean: Vec<Clean>) -> Vec<Clean> {
        clean
            .into_iter()
            .map(|(i, text, edits, provs)| {
                let r = &regions[i];
                let live = &self.texts[r.root];
                let window = &live[r.start..r.end];
                let wroots: Vec<Prov> = self.elems[r.root][hunk::chars_in(live, r.start, r.end)]
                    .iter()
                    .map(|x| x.prov)
                    .collect();
                // the merged text's roots: the window's, the merge's edits applied
                let mut roots = Vec::new();
                let mut at = 0;
                for (e, p) in edits.iter().zip(&provs) {
                    roots.extend(&wroots[hunk::chars_in(window, at, e.start)]);
                    roots.extend(p.iter().copied());
                    at = e.end;
                }
                roots.extend(&wroots[hunk::chars_in(window, at, window.len())]);
                debug_assert_eq!(roots.len(), text.chars().count(), "a root per character");
                let whole = Edit {
                    start: 0,
                    end: window.len(),
                    insert: text.clone(),
                };
                (i, text, vec![whole], vec![roots])
            })
            .collect()
    }

    /// A live element of `root` has provenance root `p` (O4a).
    fn live(&self, root: usize, p: Prov) -> bool {
        self.elems[root].iter().any(|x| x.prov == p)
    }

    /// I1 (v1.8): at most one live element per provenance root, over every root's text.
    pub fn i1(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.elems.iter().flatten().all(|x| seen.insert(x.prov))
    }

    /// Apply one undo or redo step's clean regions as one change by `pid` (each inserted
    /// character with the root it puts back, U23); returns the regions for the opposite
    /// stack (R4), in the coordinates after the step, and the elements it deleted.
    fn apply_step(
        &mut self,
        pid: &str,
        obo: Option<&str>,
        regions: &[Region],
        clean: &[Clean],
    ) -> (Vec<Region>, Vec<Elem>) {
        let edits = step_edits(&self.texts, regions, clean);
        let mut inverse = Vec::with_capacity(clean.len());
        let mut shift: BTreeMap<usize, isize> = BTreeMap::new();
        for (i, merged, applied, _) in clean {
            let r = &regions[*i];
            let s = shift.entry(r.root).or_insert(0);
            let start = (r.start as isize + *s) as usize;
            *s += merged.len() as isize - (r.end - r.start) as isize;
            let live = &self.texts[r.root];
            let window = live[r.start..r.end].to_owned();
            let wroots = self.elems[r.root][hunk::chars_in(live, r.start, r.end)]
                .iter()
                .map(|x| x.prov)
                .collect();
            inverse.push(Region {
                root: r.root,
                start,
                end: start + merged.len(),
                // R4 (v1.7): ours is the inverse of exactly what the step applied here
                ours: window::inverse(&window, applied),
                theirs: Vec::new(),
                // v1.8: the window's roots (what a redo puts back is read off them); the
                // base's are set below, from the text the step leaves
                before_roots: wroots,
                after_roots: Vec::new(),
                after_ids: Vec::new(),
                before: window,
                after: merged.clone(),
                tainted: false,
                base_doc_nonempty: true, // set below
                erased: false,
            });
        }
        let deleted = self
            .commit(pid, obo, edits)
            .map(|c| c.2)
            .unwrap_or_default();
        for g in &mut inverse {
            g.base_doc_nonempty = !self.texts[g.root].is_empty();
            let els = &self.elems[g.root][hunk::chars_in(&self.texts[g.root], g.start, g.end)];
            g.after_roots = els.iter().map(|x| x.prov).collect();
            g.after_ids = els.iter().map(|x| x.id).collect();
        }
        (inverse, deleted)
    }

    // ---------- purge, restart, window ----------

    /// Purge by text with `--and-remove` (U19, R9): every live copy deleted as one batch by
    /// `owner`; then every stack of the doc cleared (holders get the notice once) and every
    /// record region holding the text redacted.
    pub fn purge_text(&mut self, owner: &str, obo: Option<&str>, secret: &str) -> Outcome {
        self.purge_text_with(owner, obo, secret, &[])
    }

    /// [`Model::purge_text`], with the versions the kit keeps (R9, v1.22: a version that lines up
    /// tells the walk what the history has lost).
    pub fn purge_text_with(
        &mut self,
        owner: &str,
        obo: Option<&str>,
        secret: &str,
        versions: &[ModelVersion],
    ) -> Outcome {
        let edits: Vec<(usize, Vec<Edit>)> = self
            .texts
            .iter()
            .enumerate()
            .map(|(r, t)| {
                let es = t
                    .match_indices(secret)
                    .map(|(i, m)| Edit {
                        start: i,
                        end: i + m.len(),
                        insert: String::new(),
                    })
                    .collect();
                // copies that touch are one hunk (D2's canonical form), as every change is
                (r, hunk::canonical(es))
            })
            .collect();
        let out = self.new_batch(owner, obo, edits);
        // mutant skip-U19: the stacks are not cleared
        if mutant::active() != Mutant::SkipU19 {
            for st in self.stacks.values_mut() {
                if !st.undo.is_empty() || !st.redo.is_empty() {
                    st.cleared = true;
                }
                st.undo.clear();
                st.redo.clear();
                // the batches the bound dropped went with the stacks (U19 says the rest)
                st.undo_lost_to_the_bound = false;
                st.redo_lost_to_the_bound = false;
                st.open = None;
            }
        }
        let windows: Vec<&[u8]> = secret.as_bytes().windows(8).collect();
        let holds = |t: &str| {
            windows
                .iter()
                .any(|w| t.as_bytes().windows(8).any(|x| x == *w))
        };
        // R9: the walk back marks every character of each copy and takes, whole, each region
        // that wrote or took one; the read-back goes wider while a state still shows the text
        let text = secret.trim();
        if text.len() >= 8 {
            let first = self.purge_walk(text, true, versions);
            self.take(&first.taken, &first.inserted);
            // the read-back walks the versions as the first pass leaves them
            let mut vs = first.versions;
            let mut rounds = 0;
            loop {
                let again = self.purge_walk(text, false, &vs);
                if again.places == 0 {
                    break;
                }
                rounds += 1;
                if rounds >= READ_BACK_ROUNDS {
                    // the whole history goes: a waiting change keeps what it inserted, always
                    for rec in self.records.values_mut() {
                        let waiting = rec.on_behalf_of.is_some();
                        for r in &mut rec.regions {
                            take_region(r, waiting);
                        }
                    }
                    break;
                }
                self.take(&again.taken, &again.inserted);
                vs = again.versions;
            }
            // v1.22: what a revert would put back. A record region the walk left whose taken text,
            // put back where a revert puts it (its edges' place in the live text), makes a piece
            // of the text with the bytes beside it that the live text doesn't hold goes too. The
            // kit's own rule: the byte-level purge check, not the model, referees it
            if rounds < READ_BACK_ROUNDS {
                let pieces: BTreeSet<&[u8]> = text.as_bytes().windows(8).collect();
                let held: Vec<BTreeSet<&[u8]>> = self
                    .texts
                    .iter()
                    .map(|t| {
                        t.as_bytes()
                            .windows(8)
                            .filter(|w| pieces.contains(w))
                            .collect()
                    })
                    .collect();
                let mut goes: Vec<(ChangeId, usize)> = Vec::new();
                for (id, rec) in &self.records {
                    for (k, (r, ed)) in rec.regions.iter().zip(&rec.edges).enumerate() {
                        if r.erased || r.before.is_empty() {
                            continue;
                        }
                        let live = &self.texts[r.root];
                        if puts_back_a_piece(
                            live,
                            &held[r.root],
                            ed.start,
                            ed.end,
                            &r.before,
                            &pieces,
                        ) {
                            goes.push((*id, k));
                        }
                    }
                }
                for (id, k) in goes {
                    if let Some(rec) = self.records.get_mut(&id) {
                        let waiting = rec.on_behalf_of.is_some();
                        take_region(&mut rec.regions[k], waiting);
                    }
                }
            }
        }
        // and, as before, a region holding an 8-byte window of the text (a waiting change's keeps
        // what it inserted unless that holds one)
        for rec in self.records.values_mut() {
            let waiting = rec.on_behalf_of.is_some();
            for r in &mut rec.regions {
                if holds(&r.before) || holds(&r.after) {
                    take_region(r, waiting && !holds(&r.after));
                }
            }
        }
        out
    }

    /// Take these record regions (change, index) of a purge (R9): erased, but a region of a change
    /// waiting for a yes or no (an on-behalf change: every one is pending in a trace) none of whose
    /// inserted characters the walk marked (`inserted`) keeps what it inserted and loses what it
    /// replaced (U19, v1.21).
    fn take(&mut self, regions: &Taken, inserted: &Taken) {
        for &(id, i) in regions {
            let Some(rec) = self.records.get_mut(&id) else {
                continue;
            };
            let waiting = rec.on_behalf_of.is_some();
            if let Some(r) = rec.regions.get_mut(i) {
                take_region(r, waiting && !inserted.contains(&(id, i)));
            }
        }
    }

    /// R9's walk back, by character: from the live text, each change undone, newest first (its
    /// record's text while it is held and not erased; else its shape, with the bytes it took
    /// unknown), until a change with neither. Each character is known by its root; an unknown
    /// byte is a character of its own. `fits`: an unknown character fits any of the text (the
    /// first pass; the read-back looks for the text as written). Returns the held record
    /// regions (change, index) that wrote or took a character of a place where the text
    /// stands, in any state on the way, and the number of such places, but those made only of
    /// characters that are live now (r10 (a): no erase can change them), and of the regions those
    /// that wrote a character of such a place (what a waiting change keeps unless it wrote one).
    fn purge_walk(&self, text: &str, fits: bool, versions: &[ModelVersion]) -> Walked {
        // what versions tell (R9, v1.22): the walk runs again with each character's byte a version
        // told, until they tell nothing new (the numbers of unknown characters are the same in
        // every run)
        let mut learned: BTreeMap<WalkId, u8> = BTreeMap::new();
        loop {
            let known = learned.len();
            let out = self.purge_walk_once(text, fits, versions, &mut learned);
            if learned.len() == known {
                return out;
            }
        }
    }

    /// One run of [`Model::purge_walk`] with the bytes versions told (`learned`), and what this
    /// run's versions tell added to them.
    ///
    /// The model's three rules here are the kit's own (R9, v1.22: versions teach, pieces of the
    /// text, a record that took a live piece's character): model and kit agree on them by
    /// construction, so the model can't catch a fault in them. Their referee is the byte-level
    /// purge check every trace runs (`tests/trace/kit.rs`, `purge_leaks` and `put_back_leaks`): it
    /// stays in every large run and in the purge check of named traces.
    fn purge_walk_once(
        &self,
        text: &str,
        fits: bool,
        versions: &[ModelVersion],
        learned: &mut BTreeMap<WalkId, u8>,
    ) -> Walked {
        let want: Vec<char> = text.chars().collect();
        let pieces: BTreeSet<&[u8]> = text.as_bytes().windows(8).collect();
        let mut fresh = 0usize;
        let mut marked: BTreeSet<WalkId> = BTreeSet::new();
        let mut took_live: BTreeSet<WalkId> = BTreeSet::new();
        let mut places = 0;
        // r10 (a): a place made only of characters that are live now is no place for the
        // read-back: erasing history can't change it
        let live: BTreeSet<Prov> = self.elems.iter().flatten().map(|e| e.prov).collect();
        let is_live = |x: &WalkId| matches!(x, WalkId::Root(p) if live.contains(p));
        let mut look = |states: &[(Vec<u8>, Vec<WalkId>)],
                        marked: &mut BTreeSet<WalkId>,
                        took_live: &mut BTreeSet<WalkId>| {
            for (bytes, ids) in states {
                for r in walk_places(bytes, &want, fits) {
                    let ids = &ids[r];
                    if !ids.iter().all(is_live) {
                        places += 1;
                    }
                    marked.extend(ids.iter().copied());
                }
                // each piece of the text (8 bytes, the search's) standing with a character of
                // history in it marks those characters of history; one made only of live
                // characters makes a record that took one of them lose it
                for (a, w) in bytes.windows(8).enumerate() {
                    if !pieces.contains(w) {
                        continue;
                    }
                    let ids = &ids[a..a + 8];
                    if ids.iter().all(is_live) {
                        took_live.extend(ids.iter().copied());
                        continue;
                    }
                    places += 1;
                    marked.extend(ids.iter().copied().filter(|x| !is_live(x)));
                }
            }
        };
        let mut states: Vec<(Vec<u8>, Vec<WalkId>)> = self
            .texts
            .iter()
            .zip(&self.elems)
            .map(|(t, els)| {
                let mut ids = Vec::with_capacity(t.len());
                for (c, e) in t.chars().zip(els) {
                    ids.extend(std::iter::repeat(WalkId::Root(e.prov)).take(c.len_utf8()));
                }
                (t.as_bytes().to_vec(), ids)
            })
            .collect();
        // each version lined up: its index, and its states' characters there
        let mut lined: Vec<(usize, Vec<Vec<WalkId>>)> = Vec::new();
        look(&states, &mut marked, &mut took_live);
        if teach(versions, self.head, &mut states, learned, &mut lined) {
            look(&states, &mut marked, &mut took_live);
        }
        let mut regions: Vec<((ChangeId, usize), usize, Vec<WalkId>)> = Vec::new();
        let mut id = self.head;
        loop {
            let rec = self.records.get(&id);
            let Some(hunks) = rec.map(|r| &r.hunks).or_else(|| self.shapes_gone.get(&id)) else {
                break;
            };
            let mut k = 0;
            for (root, es) in hunks {
                let (bytes, ids) = &mut states[*root];
                let mut at = Vec::with_capacity(es.len());
                let mut delta: isize = 0;
                for e in es {
                    at.push((e.start as isize + delta) as usize);
                    delta += e.growth();
                }
                for (j, e) in es.iter().enumerate().rev() {
                    let (a, b) = (at[j], at[j] + e.insert.len());
                    let wrote: Vec<WalkId> = ids[a..b].to_vec();
                    // a region whose replaced side a purge took (U19, v1.21): what it took is unknown
                    let known = rec
                        .map(|r| &r.regions[k + j])
                        .filter(|r| !r.erased && r.before.len() == e.end - e.start);
                    let (back, back_ids): (Vec<u8>, Vec<WalkId>) = match known {
                        Some(r) => (
                            r.before.as_bytes().to_vec(),
                            r.before
                                .chars()
                                .zip(&r.before_roots)
                                .flat_map(|(c, p)| {
                                    std::iter::repeat(WalkId::Root(*p)).take(c.len_utf8())
                                })
                                .collect(),
                        ),
                        None => {
                            let ids: Vec<WalkId> = (0..e.end - e.start)
                                .map(|_| {
                                    fresh += 1;
                                    WalkId::Fresh(fresh)
                                })
                                .collect();
                            // unknown, but a version may have told what they are
                            let bytes = ids
                                .iter()
                                .map(|x| learned.get(x).copied().unwrap_or(WALK_UNKNOWN))
                                .collect();
                            (bytes, ids)
                        }
                    };
                    bytes.splice(a..b, back);
                    ids.splice(a..b, back_ids.iter().copied());
                    if rec.is_some() {
                        let n = wrote.len();
                        regions.push(((id, k + j), n, [wrote, back_ids].concat()));
                    }
                }
                k += es.len();
            }
            look(&states, &mut marked, &mut took_live);
            let Some(older) = id.checked_sub(1) else {
                break;
            };
            if teach(versions, older, &mut states, learned, &mut lined) {
                look(&states, &mut marked, &mut took_live);
            }
            id = older;
        }
        let goes = |x: &WalkId, took: bool| marked.contains(x) || (took && took_live.contains(x));
        let taken = regions
            .iter()
            .filter(|(_, n, ids)| {
                ids[..*n].iter().any(|x| goes(x, false)) || ids[*n..].iter().any(|x| goes(x, true))
            })
            .map(|(key, _, _)| *key)
            .collect();
        let inserted = regions
            .iter()
            .filter(|(_, n, ids)| ids[..*n].iter().any(|x| goes(x, false)))
            .map(|(key, _, _)| *key)
            .collect();
        // each version lined up loses its marked characters (as the kit cuts it); the others stay
        let mut cut: Vec<ModelVersion> = versions.to_vec();
        for (i, roots) in lined {
            for ((_, bytes), ids) in cut[i].roots.iter_mut().zip(roots) {
                for (b, x) in bytes.iter_mut().zip(ids) {
                    if marked.contains(&x) {
                        *b = WALK_UNKNOWN;
                    }
                }
            }
        }
        Walked {
            taken,
            places,
            inserted,
            versions: cut,
        }
    }

    /// A host restart (U6, U18): every stack is lost; records stay (U22), each edge's
    /// carried taint included (U22a, v1.6: restart transparency).
    pub fn restart(&mut self) {
        self.stacks.clear();
        self.authors_before_restart = self.authors.clone();
        // mutant restart-single-taint (v0.8.1's persisted carry): one flag per region, read
        // back at both edges
        if mutant::active() == Mutant::RestartSingleTaint {
            for rec in self.records.values_mut() {
                for ed in &mut rec.edges {
                    if ed.start_taint || ed.end_taint {
                        ed.start_taint = true;
                        ed.end_taint = true;
                        ed.theirs.clear();
                    }
                }
            }
        }
    }

    /// The revert window moves (R10): records older than the last `keep_changes` changes go,
    /// except pending on-behalf ones (no approval is ever settled in a trace, so every
    /// on-behalf change is pending).
    pub fn tick(&mut self) {
        let cut = self.head.saturating_sub(self.bounds.keep_changes);
        let dropped: Vec<ChangeId> = self
            .records
            .iter()
            .filter(|(id, rec)| **id <= cut && rec.on_behalf_of.is_none())
            .map(|(id, _)| *id)
            .collect();
        for id in dropped {
            if let Some(rec) = self.records.remove(&id) {
                self.shapes_gone.insert(id, rec.hunks);
            }
        }
    }
}

/// D1: the edit pipeline for a new text.
/// Join hunks that touch (D2's canonical form).
fn canonical_hunks(v: Vec<diff::Hunk>) -> Vec<diff::Hunk> {
    let mut out: Vec<diff::Hunk> = Vec::with_capacity(v.len());
    for h in v {
        match out.last_mut() {
            Some(last) if last.end == h.start => {
                last.end = h.end;
                last.insert.push_str(&h.insert);
            }
            _ => out.push(h),
        }
    }
    out
}

fn pipeline(old: &str, new: &str) -> Vec<Edit> {
    // the kit's edit pipeline: lines paired first (v0.9.7.1, `lines::edit_hunks`)
    lines::edit_hunks(old, new)
        .into_iter()
        .map(Edit::from)
        .collect()
}

/// Carry one batch's (or record's) regions through a change to `root` (U8, U9), then the
/// shared-edge rule (U8): two regions of it that touch keep an insertion at the shared
/// edge in the left one only.
fn carry_regions(regions: &mut [Region], root: usize, es: &[Edit]) {
    let mut any = false;
    for r in regions.iter_mut().filter(|r| r.root == root) {
        if !r.tainted {
            match window::carry_theirs(r.start, r.end, &r.after, &r.theirs, es) {
                Some(t) => r.theirs = t,
                None => {
                    r.tainted = true;
                    r.theirs.clear();
                }
            }
        }
        r.start = hunk::carry(r.start, es, Side::Start);
        r.end = hunk::carry(r.end, es, Side::End);
        any = true;
    }
    if any {
        clamp(regions);
    }
}

/// The shared-edge clamp (U8): a region starting before the previous one's end (same
/// root) starts there; the elements it gave up are dropped from its theirs (R11).
fn clamp(regions: &mut [Region]) {
    for k in 1..regions.len() {
        let (l, rest) = regions.split_at_mut(k);
        let (prev, next) = (&l[k - 1], &mut rest[0]);
        if prev.root == next.root && next.start < prev.end {
            if !next.tainted {
                let n = (prev.end - next.start).min(next.end - next.start);
                next.theirs = window::drop_front(&next.after, &next.theirs, n);
            }
            next.start = prev.end;
            next.end = next.end.max(next.start);
        }
    }
}

/// A record's regions as revert sees them (U22a): its own carried edges and taints; a
/// region whose start is at or before the previous region's end (same root) takes that
/// end's taint; then the shared-edge clamp.
/// Record regions a purge takes, by (change, index).
type Taken = BTreeSet<(ChangeId, usize)>;

/// Whether `deleted`, put back in place of `live[start..end]`, makes a piece of the text (`pieces`,
/// 8 bytes each) with the bytes beside it that `live` doesn't hold (`held`) (R9, v1.22). A place
/// that isn't on characters of `live` is taken as making one.
fn puts_back_a_piece(
    live: &str,
    held: &BTreeSet<&[u8]>,
    start: usize,
    end: usize,
    deleted: &str,
    pieces: &BTreeSet<&[u8]>,
) -> bool {
    if pieces.is_empty() || deleted.is_empty() {
        return false;
    }
    if start > end
        || end > live.len()
        || !live.is_char_boundary(start)
        || !live.is_char_boundary(end)
    {
        return true;
    }
    let mut lo = start.saturating_sub(7);
    while !live.is_char_boundary(lo) {
        lo -= 1;
    }
    let mut hi = (end + 7).min(live.len());
    while !live.is_char_boundary(hi) {
        hi += 1;
    }
    let around = [
        &live.as_bytes()[lo..start],
        deleted.as_bytes(),
        &live.as_bytes()[end..hi],
    ]
    .concat();
    let (a, b) = (start - lo, start - lo + deleted.len());
    around
        .windows(8)
        .enumerate()
        .any(|(p, w)| p < b && p + 8 > a && pieces.contains(w) && !held.contains(w))
}

/// A purge takes record region `r` (U19, v1.21): erased; but when it `keeps` what it inserted (a
/// change waiting for a yes or no whose inserted side holds nothing the purge takes), only what it
/// replaced goes: undoing it then takes out what it inserted and puts nothing back, and one that
/// inserted nothing is erased.
fn take_region(r: &mut Region, keeps: bool) {
    if r.erased {
        return;
    }
    if !keeps || r.after.is_empty() {
        r.erased = true;
        return;
    }
    r.before.clear();
    r.before_roots.clear();
    r.ours = vec![Edit {
        start: 0,
        end: r.after.len(),
        insert: String::new(),
    }];
}

fn revert_regions(rec: &Record) -> Vec<Region> {
    let mut out: Vec<Region> = Vec::with_capacity(rec.regions.len());
    let mut prev: Option<(usize, usize, bool)> = None;
    for (g, ed) in rec.regions.iter().zip(&rec.edges) {
        let inherits = prev.is_some_and(|(root, end, t)| root == g.root && ed.start <= end && t);
        prev = Some((g.root, ed.end, ed.end_taint));
        let tainted = ed.start_taint || ed.end_taint || inherits;
        out.push(Region {
            start: ed.start,
            end: ed.end.max(ed.start),
            tainted,
            // the change's own ours (as made), theirs over revert's window
            ours: vec![Edit {
                start: 0,
                end: g.after.len(),
                insert: g.before.clone(),
            }],
            theirs: if tainted {
                Vec::new()
            } else {
                ed.theirs.clone()
            },
            ..g.clone()
        });
    }
    clamp(&mut out);
    out
}

/// Two regions of one batch touch on a root.
/// The kit's plant switch (`MPC_BETA_PLANT`), read by the oracle's own unit tests alone, so
/// one plant name runs the kit's rows and the oracle's: never in a build, the trace tests or
/// the model check.
#[cfg(test)]
fn planted(name: &str) -> bool {
    std::env::var("MPC_BETA_PLANT").as_deref() == Ok(name)
}

/// Outside the oracle's unit tests: nothing is planted.
#[cfg(not(test))]
fn planted(_: &str) -> bool {
    false
}

fn touching(regions: &[Region]) -> bool {
    regions
        .windows(2)
        .any(|w| w[0].root == w[1].root && w[0].end == w[1].start)
}

/// A step's change: each clean region's merged edits offset by its start, per root,
/// canonical (readings R2, R3), with the roots each puts back (U23).
fn step_edits(texts: &[String], regions: &[Region], clean: &[Clean]) -> Change {
    let mut per: BTreeMap<usize, Vec<(Edit, Vec<Prov>)>> = BTreeMap::new();
    for (i, _, edits, provs) in clean {
        let r = &regions[*i];
        per.entry(r.root)
            .or_default()
            .extend(edits.iter().zip(provs).map(|(e, p)| {
                (
                    Edit {
                        start: e.start + r.start,
                        end: e.end + r.start,
                        insert: e.insert.clone(),
                    },
                    p.clone(),
                )
            }));
    }
    per.into_iter()
        .map(|(root, es)| {
            let (es, ps): (Vec<Edit>, Vec<Vec<Prov>>) =
                hunk::canonical_provs(es).into_iter().unzip();
            debug_assert!(es.iter().all(|e| e.end <= texts[root].len()));
            (root, es, Some(ps))
        })
        .collect()
}

/// U10a by root (v1.8): the roots a step reversing these regions may remove, the base
/// roots their ours deletes: what the change it reverses inserted (an undo of a batch, its
/// inserted roots; a redo, the roots the undo put back; a revert, the change's). Over the
/// regions the step **applied** only (`applied`, indices into `regions`; v1.9), so a skipped
/// region's roots never excuse a removal elsewhere (v1.8 took every region, which only I1
/// made the same).
fn own_roots(regions: &[Region], applied: &[usize]) -> BTreeSet<Prov> {
    let mut out = BTreeSet::new();
    for r in applied.iter().map(|&i| &regions[i]) {
        for e in &r.ours {
            out.extend(&r.after_roots[hunk::chars_in(&r.after, e.start, e.end)]);
        }
    }
    out
}

/// U11's report for region `r` of `live`.
fn report(live: &str, r: &Region, kind: Kind) -> Report {
    let first = hunk::line_at(live, r.start);
    let last = if r.end > r.start {
        hunk::line_at(live, r.end - 1)
    } else {
        first
    };
    Report {
        root: r.root,
        start: r.start,
        end: r.end,
        lines: (first, last),
        kind,
    }
}

fn sorted(mut v: Vec<Report>) -> Vec<Report> {
    v.sort();
    v
}

#[cfg(test)]
mod tests;

/// R9: the read-back's rounds before a purge goes wider, to every record (the kit's).
const READ_BACK_ROUNDS: usize = 3;

/// A byte R9's walk doesn't know (a record erased, or one that left the window).
const WALK_UNKNOWN: u8 = 0xff;

/// A version's text root as stored: its index, its text, and the spans a purge cut from it as
/// `(start, len)` in the text before any purge ([`ModelVersion::from_stored`]).
pub type StoredRoot = (usize, String, Vec<(u64, u64)>);

/// A version the kit keeps, as R9's walk reads it (v1.22): its log position, and each of its text
/// roots (by index) as it was before any purge, what a purge cut from it as unknown bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelVersion {
    pub seq: ChangeId,
    pub roots: Vec<(usize, Vec<u8>)>,
}

impl ModelVersion {
    /// From a version's text roots as stored: (root index, text, the spans a purge cut from it as
    /// `(start, len)` in the text before any purge).
    pub fn from_stored(seq: ChangeId, roots: Vec<StoredRoot>) -> Self {
        let roots = roots
            .into_iter()
            .map(|(r, text, mut cuts)| {
                cuts.sort_unstable();
                let (mut full, mut i, mut o) = (Vec::new(), 0usize, 0u64);
                for (s, l) in cuts {
                    while o < s && i < text.len() {
                        full.push(text.as_bytes()[i]);
                        i += 1;
                        o += 1;
                    }
                    full.extend(std::iter::repeat(WALK_UNKNOWN).take(l as usize));
                    o += l;
                }
                full.extend_from_slice(&text.as_bytes()[i..]);
                (r, full)
            })
            .collect();
        ModelVersion { seq, roots }
    }
}

/// What R9's walk found ([`Model::purge_walk`]): the record regions it takes, how many places
/// with a character of history it found, the regions with a marked character on the side they
/// inserted, and the versions as it leaves them (each lined up loses its marked characters).
struct Walked {
    taken: Taken,
    places: usize,
    inserted: Taken,
    versions: Vec<ModelVersion>,
}

/// The versions at log position `seq` that line up with `states` (R9, v1.22): each one whose every
/// root is its state's (the same length, the same byte wherever both know it) tells the bytes of
/// the characters there the states don't know, and is noted in `lined` with its states'
/// characters. Returns whether one told anything.
fn teach(
    versions: &[ModelVersion],
    seq: ChangeId,
    states: &mut [(Vec<u8>, Vec<WalkId>)],
    learned: &mut BTreeMap<WalkId, u8>,
    lined: &mut Vec<(usize, Vec<Vec<WalkId>>)>,
) -> bool {
    let mut told = false;
    for (i, v) in versions.iter().enumerate().filter(|(_, v)| v.seq == seq) {
        let fits = v.roots.len() == states.len()
            && v.roots.iter().all(|(r, full)| {
                states.get(*r).is_some_and(|(bytes, _)| {
                    full.len() == bytes.len()
                        && full
                            .iter()
                            .zip(bytes)
                            .all(|(a, b)| *a == WALK_UNKNOWN || *b == WALK_UNKNOWN || a == b)
                })
            });
        if !fits {
            continue;
        }
        for (r, full) in &v.roots {
            let (bytes, ids) = &mut states[*r];
            for (k, b) in full.iter().enumerate() {
                if *b != WALK_UNKNOWN && bytes[k] == WALK_UNKNOWN {
                    bytes[k] = *b;
                    learned.insert(ids[k], *b);
                    told = true;
                }
            }
        }
        lined.push((
            i,
            v.roots.iter().map(|(r, _)| states[*r].1.clone()).collect(),
        ));
    }
    told
}

/// A character on R9's walk: its root, or, for an unknown byte, a number of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WalkId {
    Root(Prov),
    Fresh(usize),
}

/// Where `want` stands in `bytes` (byte ranges): character after character, each the text's or,
/// with `fits`, an unknown byte (a character of its own), never all of them unknown. An
/// unknown byte, or bytes that aren't a character, are one unknown character.
fn walk_places(bytes: &[u8], want: &[char], fits: bool) -> Vec<std::ops::Range<usize>> {
    let mut cs: Vec<(Option<char>, usize)> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let w = match bytes[i] {
            0x00..=0x7f => 1,
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            _ => 4,
        };
        let c = (bytes[i] != WALK_UNKNOWN)
            .then(|| bytes.get(i..i + w))
            .flatten()
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| s.chars().next());
        cs.push((c, i));
        i += if c.is_some() { w } else { 1 };
    }
    let n = want.len();
    let mut out = Vec::new();
    if n == 0 || cs.len() < n {
        return out;
    }
    for a in 0..=cs.len() - n {
        let w = &cs[a..a + n];
        if w.iter().all(|(c, _)| c.is_none()) {
            continue;
        }
        let fit = w.iter().zip(want).all(|((c, _), x)| match c {
            Some(c) => c == x,
            None => fits,
        });
        if fit {
            let end = cs.get(a + n).map_or(bytes.len(), |(_, at)| *at);
            out.push(w[0].1..end);
        }
    }
    out
}
