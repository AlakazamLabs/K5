//! A large text undo's or redo's plan, off the session's lock (`docs/SESSIONS.md`, "Off the
//! lock"). A child of `live`, so it works on the session's own state.
//!
//! A request whose steps hold more regions than [`Config::undo_plan_locked_max`] is planned
//! against a copy of the texts and the provenance map as they stand ([`PlanJob`], taken under the
//! lock: the texts are shared, the map and the picked steps copied). Back under the lock the plan
//! is applied if nothing landed meanwhile. If something did, it is carried through it when that
//! gives the same plan exactly ([`Session::carry_planned`]): every change that landed is clear of
//! every window the plan read (a gap of at least one character on each side) and of every root
//! whose liveness it read, and the plan is applied as one change, or is one step. Otherwise it is
//! planned again; after [`PLAN_OFF_TRIES`] plans that could not stand, on the lock. A change made
//! under the writer the undoer writes under (another's, past the writers cap: the doc's shared
//! writer) moves that writer's next element, the plan's first new ID; it is carried as any
//! other's change is, since the plan names roots alone, not the IDs the engine gives what it puts
//! back, unless a step of it minted IDs a later step may read ([`undo::StepPlan::minted`]): then
//! it is planned again. Test builds plan every carried request again on the lock and compare.

use std::cell::RefCell;
use std::collections::BTreeMap;

use super::*;
use crate::engine::{IdOrder, Units};
use crate::session::prov::{ElemId, IdRun, Prov};
use crate::session::undo::{ConflictRegion, Made, MergedSteps, Plan, StepPlan};

/// Plans made off the lock before one is made on it: each one that could not stand (a change
/// landed that it could not be carried through) is made again.
pub(super) const PLAN_OFF_TRIES: u32 = 3;

/// What a request's plan came to.
#[derive(Debug)]
pub(super) enum Planned {
    /// An answer that changes nothing: a conflict, or (`--partial`) the first step blocked.
    Answer(UndoOutcome),
    /// Steps to apply. `merged`: the request as one change (its steps composed), when it is one.
    Steps {
        steps: Vec<StepPlan>,
        blocked: Option<Vec<ConflictRegion>>,
        merged: Option<MergedSteps>,
    },
}

/// Plan undoing (or redoing) `batches` (newest first) against `texts` and the map `prov` (the
/// plan's own copy); `asked` gets every run whose roots' liveness it read.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan_request(
    texts: &[(&'static str, crate::SharedText)],
    prov: Prov,
    next: ElemId,
    order: IdOrder,
    units: Units,
    batches: Vec<Batch>,
    mode: Mode,
    keep_run: bool,
    asked: &RefCell<Vec<IdRun>>,
) -> Planned {
    match undo::plan_asking(texts, prov, next, order, batches, mode, keep_run, asked) {
        Plan::Conflict { step, conflicts } => {
            Planned::Answer(UndoOutcome::Conflicts { step, conflicts })
        }
        Plan::Steps { steps, blocked } if steps.is_empty() => {
            Planned::Answer(UndoOutcome::Blocked {
                conflicts: blocked.unwrap_or_default(),
            })
        }
        Plan::Steps { steps, blocked } => {
            // the request is one change (U13) when it has several steps
            let one = steps.len() > 1 && !undo::steps_applied_separately();
            let merged = one.then(|| undo::merge_steps(units, texts, &steps));
            Planned::Steps {
                steps,
                blocked,
                merged,
            }
        }
    }
}

/// The picked steps of a request as they were when it was planned: the stack's length, and each
/// one's change and how it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Picked {
    pub pid: String,
    pub origin: Origin,
    pub at: Vec<usize>,
    stack_len: usize,
    ids: Vec<(Seq, Made)>,
    /// Whether each picked step went to the plan with its run's regions (U17, v1.20): the plan
    /// stands only while those runs hold.
    runs: Vec<bool>,
}

/// A plan to make off the session's lock: what it reads, taken under the lock.
pub(super) struct PlanJob {
    picked: Picked,
    version: Seq,
    next: ElemId,
    texts: crate::SharedTexts,
    prov: Prov,
    order: IdOrder,
    units: Units,
    batches: Vec<Batch>,
    mode: Mode,
}

/// A plan made off the lock, to apply under it ([`Session::take_planned`]).
pub(super) struct PlannedAt {
    picked: Picked,
    /// The version it was planned at, and the undoer's next element ID then.
    version: Seq,
    /// The provenance map it read (its lineage: a map rebuilt or dropped meanwhile is another).
    lineage: u64,
    next: ElemId,
    planned: Planned,
    /// The runs whose roots' liveness the plan read, joined by client (made off the lock: a step
    /// of 400,000 places reads as many).
    asked: RootRanges,
    /// By root, the windows the plan read and wrote, in the text it read: joined, in order.
    windows: BTreeMap<String, Vec<(usize, usize)>>,
    /// A step of it minted IDs a later step may read ([`undo::StepPlan::minted`]): the plan stands
    /// only while the writer's next element is `next`.
    minted: bool,
}

impl PlanJob {
    /// Plan, off the lock (`undo.plan.off`).
    pub(super) fn run(self) -> PlannedAt {
        timed!(UndoPlanOff);
        let PlanJob {
            picked,
            version,
            next,
            texts,
            prov,
            order,
            units,
            batches,
            mode,
        } = self;
        let mut windows: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
        for g in batches.iter().flat_map(|b| b.regions.iter()) {
            windows
                .entry(g.root.clone())
                .or_default()
                .push((g.start, g.end));
        }
        let lineage = prov.token().0;
        let asked = RefCell::default();
        let keep_run = picked.origin == Origin::Undo;
        let mut planned = plan_request(
            &texts, prov, next, order, units, batches, mode, keep_run, &asked,
        );
        if let Planned::Steps { steps, merged, .. } = &planned {
            for s in steps {
                for (g, w) in s.inverse.iter().zip(&s.windows) {
                    let (b, _) = w.request;
                    windows.entry(g.root.clone()).or_default().push(b);
                }
            }
            for e in applied_edits(steps, merged.as_ref()) {
                if let Edit::Text { root, hunks } = e {
                    let w = windows.entry(root.clone()).or_default();
                    w.extend(hunks.iter().map(|h| (h.start, h.end)));
                }
            }
        }
        for w in windows.values_mut() {
            w.sort_unstable();
            let mut joined: Vec<(usize, usize)> = Vec::with_capacity(w.len());
            for &(s, e) in w.iter() {
                match joined.last_mut() {
                    Some(last) if s <= last.1 => last.1 = last.1.max(e),
                    _ => joined.push((s, e)),
                }
            }
            *w = joined;
        }
        // the inverses trimmed here, off the lock, so their push needn't walk them under it
        if let Planned::Steps { steps, .. } = &mut planned {
            if !crate::beta_plant::planted("undo-batch-unshrunk") {
                for s in steps.iter_mut() {
                    s.inverse.shrink_to_fit();
                    s.inverse.iter_mut().for_each(undo::Region::shrink);
                    s.run.shrink_to_fit();
                    s.run.iter_mut().for_each(undo::Region::shrink);
                    s.shrunk = true;
                }
            }
        }
        let minted = match &planned {
            Planned::Steps { steps, .. } => steps.iter().any(|s| s.minted),
            Planned::Answer(_) => false,
        };
        PlannedAt {
            picked,
            version,
            lineage,
            next,
            planned,
            asked: {
                prof!("plan.asked_ranges");
                RootRanges::of(&asked.into_inner())
            },
            windows,
            minted,
        }
    }
}

/// The edits a plan applies: the request's composed edit when it is one change, else its one
/// step's.
fn applied_edits<'a>(steps: &'a [StepPlan], merged: Option<&'a MergedSteps>) -> &'a [Edit] {
    match merged {
        Some(m) => &m.edits,
        None => steps.first().map_or(&[], |s| &s.edits),
    }
}

/// What applying a plan uses of it, to compare a carried plan with one made again: for a request
/// as one change its composed edit and each step's inverse, windows (as the request) and flags;
/// for one step its edits and all of it.
#[cfg(test)]
fn applied_view(p: &Planned) -> String {
    // every field of each step named, none left to `..`: a field added later fails to compile
    // here until it is compared or said not to be
    let step = |s: &StepPlan, one: bool| {
        let StepPlan {
            edits,
            restores,
            inverse,
            skipped,
            windows,
            entangled,
            touched_later,
            // where the inverse was trimmed (off the lock or on it): not the plan's answer
            shrunk: _,
            run,
            on_run,
            // how its IDs were planned: not the plan's answer
            minted: _,
        } = s;
        match one {
            // as one change: the request's composed edit stands for the steps' edits and restores
            true => {
                let w: Vec<_> = windows.iter().map(|w| w.request).collect();
                format!(
                    "{inverse:?} {w:?} {skipped:?} {entangled} {touched_later} {run:?} {on_run}"
                )
            }
            false => format!(
                "{edits:?} {restores:?} {inverse:?} {skipped:?} {windows:?} {entangled} \
                 {touched_later} {run:?} {on_run}"
            ),
        }
    };
    match p {
        Planned::Answer(o) => format!("{o:?}"),
        Planned::Steps {
            steps,
            blocked,
            merged: Some(m),
        } => {
            let per: Vec<String> = steps.iter().map(|s| step(s, true)).collect();
            format!("{m:?} {per:?} {blocked:?}")
        }
        Planned::Steps {
            steps,
            blocked,
            merged: None,
        } => {
            let per: Vec<String> = steps.iter().map(|s| step(s, false)).collect();
            format!("{per:?} {blocked:?}")
        }
    }
}

/// Roots as joined clock ranges by client: whether a run meets any of them is one lookup.
#[derive(Default)]
struct RootRanges(BTreeMap<(u64, u64), u64>);

impl RootRanges {
    fn of(runs: &[IdRun]) -> Self {
        let mut by: Vec<(u64, u64, u64)> = runs
            .iter()
            .filter(|r| r.units > 0)
            .map(|r| (r.start.client, r.start.clock, r.start.clock + r.units))
            .collect();
        by.sort_unstable();
        let mut out = BTreeMap::new();
        let mut last: Option<(u64, u64, u64)> = None;
        for (c, s, e) in by {
            match &mut last {
                Some((lc, _, le)) if *lc == c && s <= *le => *le = (*le).max(e),
                _ => {
                    if let Some((lc, ls, le)) = last.take() {
                        out.insert((lc, ls), le);
                    }
                    last = Some((c, s, e));
                }
            }
        }
        if let Some((lc, ls, le)) = last {
            out.insert((lc, ls), le);
        }
        Self(out)
    }

    /// Whether the roots `(client, clock .. clock + units)` meet any of these.
    fn meets(&self, client: u64, clock: u64, units: u64) -> bool {
        if units == 0 {
            return false;
        }
        let end = clock + units;
        self.0
            .range(..(client, end))
            .next_back()
            .is_some_and(|(&(c, _), &e)| c == client && e > clock)
    }
}

/// The changes that landed on one root while a plan ran, in the text the plan read: each span
/// of it they replaced (`from .. to`, now `len` long), in order, apart.
#[derive(Default, Clone)]
struct Landed(Vec<(usize, usize, usize)>);

impl Landed {
    /// A hunk `start .. end` (inserting `ins`) of a change that landed, in the text as it stands:
    /// added, unless the span it meets in the text the plan read touches one of `windows` (or
    /// lies one character from it). Returns whether it was added.
    fn land(&mut self, start: usize, end: usize, ins: usize, windows: &[(usize, usize)]) -> bool {
        let seg = |k: usize| self.0[k];
        let grown = |(f, t, len): (usize, usize, usize)| len as isize - (t - f) as isize;
        let at = |p: usize, off: isize| (p as isize + off) as usize;
        // the first span that ends at or after `start` in the text as it stands
        let (mut k, mut off) = (0, 0isize);
        while k < self.0.len() && at(seg(k).0, off) + seg(k).2 < start {
            off += grown(seg(k));
            k += 1;
        }
        let (from, now_from) = match k < self.0.len() && at(seg(k).0, off) <= start {
            true => (seg(k).0, at(seg(k).0, off)),
            false => ((start as isize - off) as usize, start),
        };
        // every span that starts at or before `end` joins it
        let (mut j, mut off_j) = (k, off);
        while j < self.0.len() && at(seg(j).0, off_j) <= end {
            off_j += grown(seg(j));
            j += 1;
        }
        let (to, now_to) = match j > k {
            true => {
                let last = seg(j - 1);
                let last_end = at(last.0, off_j - grown(last)) + last.2;
                match end <= last_end {
                    true => (last.1, last_end),
                    false => ((end as isize - off_j) as usize, end),
                }
            }
            false => ((end as isize - off) as usize, end),
        };
        // a window the span touches: a change right beside a window can change its merge (a
        // region's ends, the end of the text)
        let w = windows.partition_point(|&(_, e)| e < from);
        if w < windows.len() && windows[w].0 <= to {
            return false;
        }
        let len = (now_to - now_from) - (end - start) + ins;
        self.0.splice(k..j, [(from, to, len)]);
        true
    }

    /// Where positions of the text the plan read now are: `p` plus what every span before it
    /// grew (no span meets a window, so none holds `p`).
    fn shift(&self) -> Shift {
        let mut sums = Vec::with_capacity(self.0.len());
        let mut acc = 0isize;
        for &(f, t, len) in &self.0 {
            acc += len as isize - (t - f) as isize;
            sums.push((t, acc));
        }
        Shift(sums)
    }

    /// The same spans in the text after the plan's edit `hunks` (in the text the plan read, in
    /// order, clear of every span).
    fn through(&self, hunks: &[crate::text::diff::Hunk]) -> Landed {
        let mut sums = Vec::with_capacity(hunks.len());
        let mut acc = 0isize;
        for h in hunks {
            acc += h.insert.len() as isize - (h.end - h.start) as isize;
            sums.push((h.end, acc));
        }
        let moved = Shift(sums);
        Landed(
            self.0
                .iter()
                .map(|&(f, t, len)| (moved.at(f), moved.at(t), len))
                .collect(),
        )
    }
}

/// Positions moved by spans before them: `(the span's end, the growth up to and with it)`.
struct Shift(Vec<(usize, isize)>);

impl Shift {
    fn at(&self, p: usize) -> usize {
        let k = self.0.partition_point(|&(t, _)| t <= p);
        self.moved(p, k)
    }

    /// [`Shift::at`] for positions that mostly come in order (a plan's regions, its hunks):
    /// `k` is where the last one was found; it walks on from there, and searches again for a
    /// position before it. The same answer as `at`, without a search a position.
    fn at_from(&self, p: usize, k: &mut usize) -> usize {
        if *k > 0 && self.0[*k - 1].0 > p {
            *k = self.0.partition_point(|&(t, _)| t <= p);
        } else {
            while *k < self.0.len() && self.0[*k].0 <= p {
                *k += 1;
            }
        }
        debug_assert_eq!(self.at(p), self.moved(p, *k));
        self.moved(p, *k)
    }

    /// `p` moved by the first `k` spans' growth.
    fn moved(&self, p: usize, k: usize) -> usize {
        match k {
            0 => p,
            _ => (p as isize + self.0[k - 1].1) as usize,
        }
    }
}

impl Session {
    /// Whether member `i`'s request for the `picked` steps of `pid`'s `origin` stack is planned
    /// off the lock ([`Config::undo_plan_locked_max`]).
    pub(super) fn plan_off(&self, st: &State, pid: &str, origin: Origin, picked: &[usize]) -> bool {
        if self.structured {
            return false;
        }
        let Some(h) = st.hist.get(pid) else {
            return false;
        };
        let stack = if origin == Origin::Undo {
            &h.undo
        } else {
            &h.redo
        };
        // (a redo entry whose run holds holds its run, not its carried regions: U17, v1.20)
        let held = |b: &Batch| match &b.run {
            undo::Run::Kept { regions, .. } => b.regions.len().max(regions.len()),
            _ => b.regions.len(),
        };
        let regions: usize = picked.iter().map(|&k| held(&stack[k])).sum();
        regions as u64 > self.config.undo_plan_locked_max
    }

    /// What a plan off the lock reads, taken under it.
    pub(super) fn plan_job(
        &self,
        st: &mut State,
        i: usize,
        pid: &str,
        req: &UndoRequest,
        origin: Origin,
        picked: &[usize],
    ) -> Result<PlanJob> {
        prof!("undo.plan_job");
        {
            prof!("plan_job.prov_build");
            self.prov(st)?;
        }
        // (plant `member-client`: the member's own client, a handle when they share)
        let client = match crate::beta_plant::planted("member-client") {
            true => st.members[i].client,
            false => self.engine_writer(st, i)?,
        };
        let next = ElemId::new(client, st.doc.clock_of(client));
        let h = st.hist.entry(pid.to_owned()).or_default();
        let stack = if origin == Origin::Undo {
            &h.undo
        } else {
            &h.redo
        };
        let mut batches: Vec<Batch> = {
            prof!("plan_job.steps");
            picked.iter().map(|&k| stack[k].clone()).collect()
        };
        // U17's run (v1.20): only a redo of the top entries, in turn, can be on it (their runs'
        // regions are held: `Session::ensure_regions` rebuilt those let go)
        let top = picked
            .iter()
            .enumerate()
            .all(|(j, &k)| k + 1 + j == stack.len());
        if origin != Origin::Redo || !top {
            batches.iter_mut().for_each(|b| b.run = undo::Run::Off);
        }
        let picked = Picked {
            pid: pid.to_owned(),
            origin,
            at: picked.to_vec(),
            stack_len: stack.len(),
            ids: batches.iter().map(|b| (b.seq, b.made.clone())).collect(),
            runs: batches
                .iter()
                .map(|b| matches!(b.run, undo::Run::Kept { .. }))
                .collect(),
        };
        let texts = {
            prof!("plan_job.texts");
            st.texts.clone()
        };
        let prov = {
            prof!("plan_job.prov");
            st.prov.clone().expect("just built")
        };
        let order = {
            prof!("plan_job.order");
            st.doc.id_order()
        };
        Ok(PlanJob {
            picked,
            version: st.version,
            next,
            texts,
            prov,
            order,
            units: st.doc.units(),
            batches,
            mode: if req.mode == UndoMode::Partial {
                Mode::Partial
            } else {
                Mode::All
            },
        })
    }

    /// Under the lock again: apply a plan made off it ([`PlannedAt`]) to member `i`'s request, if
    /// its steps are still where they were and it still stands (nothing landed meanwhile, or
    /// what landed carries it, [`Session::carry_planned`]). `None`: it doesn't; plan again.
    pub(super) fn take_planned(
        &self,
        st: &mut State,
        i: usize,
        req: &UndoRequest,
        mut p: PlannedAt,
        now: u64,
    ) -> Result<Option<UndoOutcome>> {
        prof!("undo.take_planned");
        let pid = p.picked.pid.clone();
        let origin = p.picked.origin;
        let Some(h) = st.hist.get(&pid) else {
            #[cfg(any(test, feature = "differential"))]
            crate::differential::count_loop_work("undo.plan.again.stack_moved", 1);
            return Ok(None);
        };
        let stack = if origin == Origin::Undo {
            &h.undo
        } else {
            &h.redo
        };
        let same = stack.len() == p.picked.stack_len
            && p.picked
                .at
                .iter()
                .zip(&p.picked.ids)
                .all(|(&k, (seq, made))| stack[k].seq == *seq && stack[k].made == *made);
        // a plan that read a run's regions (U17, v1.20) stands only while that run holds, and
        // is never carried: any change that landed meanwhile and isn't the pid's own run ended
        // it, and the pid's own changes move the stack
        let read_run = p.picked.runs.iter().any(|&r| r);
        let mut reads = p.picked.at.iter().zip(&p.picked.runs);
        let runs_hold = same && reads.all(|(&k, &r)| !r || stack[k].run.holds());
        // (plant `member-client`: the member's own client, a handle when they share)
        let client = match crate::beta_plant::planted("member-client") {
            true => st.members[i].client,
            false => self.engine_writer(st, i)?,
        };
        let lineage = st.prov.as_ref().map(|m| m.token().0);
        // the writer's next element moved: changes landed under the writer the undoer writes
        // under (another's, under the doc's shared writer). They are carried as anybody's
        // (below) when the plan names no ID it gave, only roots; else it is planned again
        let moved = ElemId::new(client, st.doc.clock_of(client)) != p.next;
        let move_carried = p.next.client == client
            && st.version != p.version
            && !p.minted
            && !crate::beta_plant::planted("plan-refuses-a-moved-writer");
        // why it doesn't stand, if it doesn't (counted by reason in test builds)
        let why = if !same {
            Some("undo.plan.again.stack_moved")
        } else if !runs_hold || (read_run && st.version != p.version) {
            Some("undo.plan.again.run_read")
        } else if moved && !move_carried {
            if p.minted && p.next.client == client && st.version != p.version {
                // a plan whose step minted IDs (`undo::StepPlan::minted`): the host sees how often
                st.undo_plans_minted_again += 1;
                Some("undo.plan.again.minted")
            } else {
                Some("undo.plan.again.writer_moved")
            }
        } else if lineage != Some(p.lineage) {
            Some("undo.plan.again.map_rebuilt")
        } else {
            None
        };
        if let Some(_why) = why {
            #[cfg(any(test, feature = "differential"))]
            crate::differential::count_loop_work(_why, 1);
            return Ok(None);
        }
        if st.version != p.version {
            if let Err(_why) = self.carry_planned(st, &mut p)? {
                #[cfg(any(test, feature = "differential"))]
                crate::differential::count_loop_work(_why, 1);
                return Ok(None);
            }
            // (carried through a move of the writer: counted, test builds)
            if moved {
                loop_work!("undo.plan.writer_moved", 1);
            }
            #[cfg(test)]
            self.check_carried(st, i, req, &p);
        }
        let out = match p.planned {
            Planned::Answer(o) => o,
            Planned::Steps {
                steps,
                blocked,
                merged,
            } => self.apply_planned(
                st,
                i,
                &pid,
                req,
                origin,
                &p.picked.at,
                (steps, blocked, merged),
                now,
            )?,
        };
        // a rebuilt step the request left on the stack (a conflict) is held as a cache again
        self.evict(st, &pid);
        Ok(Some(out))
    }

    /// Carry a plan made off the lock through the changes that landed since it was made, when
    /// that gives the plan made again exactly: it applies as one change (or is one step), skips
    /// nothing, and every change that landed has its record, with roots, none of them a root
    /// whose liveness the plan read, and is clear of every window the plan read (a character
    /// apart). `Err`: why it was not, the name it is counted by in test builds (`undo.plan.carry`).
    fn carry_planned(&self, st: &State, p: &mut PlannedAt) -> Result<Result<(), &'static str>> {
        prof!("undo.carry");
        timed!(UndoPlanCarry);
        let Planned::Steps {
            steps,
            blocked: None,
            merged,
        } = &mut p.planned
        else {
            return Ok(Err("undo.plan.again.answer"));
        };
        if (merged.is_none() && steps.len() != 1) || steps.iter().any(|s| !s.skipped.is_empty()) {
            return Ok(Err("undo.plan.again.not_one_change"));
        }
        let (v, landed, records) = {
            prof!("carry.read");
            let store = self.store(st)?;
            let v = st.version;
            let landed: Vec<(Seq, Vec<crate::store::RootShape>)> = store
                .change_shapes(self.doc_id, p.version)?
                .into_iter()
                .take_while(|(s, _)| *s <= v)
                .collect();
            if landed.len() as u64 != v - p.version {
                return Ok(Err("undo.plan.again.landed_unread"));
            }
            let seqs: Vec<Seq> = landed.iter().map(|(s, _)| *s).collect();
            let records = store.revert_records_of(self.doc_id, &seqs)?;
            (v, landed, records)
        };
        let asked = &p.asked;
        let mut moved: BTreeMap<String, Landed> = BTreeMap::new();
        for ((_, shapes), rec) in landed.iter().zip(&records) {
            let Some(rec) = rec else {
                return Ok(Err("undo.plan.again.no_record"));
            };
            if !rec.elems.is_empty() {
                return Ok(Err("undo.plan.again.elements"));
            }
            for h in rec.roots.iter().flat_map(|r| &r.hunks) {
                match &h.roots {
                    Some(r) => {
                        let meets =
                            r.inserted.iter().chain(&r.deleted).any(
                                |&(_, units, client, clock)| asked.meets(client, clock, units),
                            );
                        if meets {
                            return Ok(Err("undo.plan.again.asked_root"));
                        }
                    }
                    None if h.insert.is_empty() && h.deleted.is_empty() => {}
                    None => return Ok(Err("undo.plan.again.no_roots")),
                }
            }
            for s in shapes {
                let windows = p.windows.get(&s.root).map_or(&[][..], Vec::as_slice);
                #[cfg(test)]
                let windows = match super::steps::for_tests::CARRY_IGNORES_WINDOWS.with(|c| c.get())
                {
                    true => &[][..],
                    false => windows,
                };
                let m = moved.entry(s.root.clone()).or_default();
                // back to front: a hunk's position is in the text before its change's earlier ones
                for &(a, b, ins) in s.hunks.iter().rev() {
                    let (a, b, ins) = (a as usize, b as usize, ins as usize);
                    if !m.land(a, b, ins, windows) {
                        return Ok(Err("undo.plan.again.window"));
                    }
                }
            }
        }
        // an undo's runs (U17, v1.20): each step's inverse as it leaves the doc, in the text that
        // step leaves, where the changes that landed stand there (through the steps up to it)
        if steps.iter().any(|s| !s.run.is_empty()) {
            prof!("carry.run");
            let mut at: BTreeMap<String, Landed> = moved.clone();
            for s in steps.iter_mut() {
                for e in &s.edits {
                    if let Edit::Text { root, hunks } = e {
                        if let Some(m) = at.get_mut(root) {
                            *m = m.through(hunks);
                        }
                    }
                }
                let shifts: BTreeMap<&str, Shift> =
                    at.iter().map(|(r, m)| (r.as_str(), m.shift())).collect();
                for g in s.run.iter_mut() {
                    if let Some(sh) = shifts.get(g.root.as_str()) {
                        (g.start, g.end) = (sh.at(g.start), sh.at(g.end));
                    }
                }
            }
        }
        // the plan, where it is now: what it reads and writes in the text before it, and what it
        // leaves in the text after it (its edit read where it is, not copied: a step of 400,000
        // places has as many hunks)
        let after: Vec<(&str, Shift)> = {
            let edits: BTreeMap<&str, &[crate::text::diff::Hunk]> =
                applied_edits(steps, merged.as_ref())
                    .iter()
                    .filter_map(|e| match e {
                        Edit::Text { root, hunks } => Some((root.as_str(), hunks.as_slice())),
                        _ => None,
                    })
                    .collect();
            moved
                .iter()
                .map(|(r, m)| {
                    let hs = edits.get(r.as_str()).copied().unwrap_or(&[]);
                    (r.as_str(), m.through(hs).shift())
                })
                .collect()
        };
        // each root's shifts, before the plan's edit and after it, found once per run of a root
        // (a plan's regions and hunks come root by root)
        let shifts: Vec<(&str, Shift, &Shift)> = moved
            .iter()
            .zip(&after)
            .map(|((r, m), (_, a))| (r.as_str(), m.shift(), a))
            .collect();
        let of = |root: &str| {
            shifts
                .iter()
                .find(|(r, _, _)| *r == root)
                .map(|(_, b, a)| (b, *a))
        };
        let shift_edits = |es: &mut Vec<Edit>| {
            for e in es.iter_mut() {
                if let Edit::Text { root, hunks } = e {
                    let Some((before, _)) = of(root) else {
                        continue;
                    };
                    let mut k = 0;
                    for h in hunks.iter_mut() {
                        (h.start, h.end) = (
                            before.at_from(h.start, &mut k),
                            before.at_from(h.end, &mut k),
                        );
                    }
                }
            }
        };
        prof!("carry.shift");
        match merged {
            Some(m) => shift_edits(&mut m.edits),
            None => shift_edits(&mut steps[0].edits),
        }
        let one = merged.is_some();
        for s in steps.iter_mut() {
            // the shifts of the root of the run the region is in
            let mut run: Option<(String, Option<(&Shift, &Shift)>)> = None;
            // where the last bound was found: the region's, its window before and after
            let (mut kg, mut kb, mut ka) = (0, 0, 0);
            for (g, w) in s.inverse.iter_mut().zip(s.windows.iter_mut()) {
                if !matches!(&run, Some((r, _)) if *r == g.root) {
                    run = Some((g.root.clone(), of(&g.root)));
                    (kg, kb, ka) = (0, 0, 0);
                }
                if let Some((_, Some((before, after)))) = &run {
                    (g.start, g.end) = (
                        after.at_from(g.start, &mut kg),
                        after.at_from(g.end, &mut kg),
                    );
                    let ((b0, b1), (a0, a1)) = w.request;
                    w.request = (
                        (before.at_from(b0, &mut kb), before.at_from(b1, &mut kb)),
                        (after.at_from(a0, &mut ka), after.at_from(a1, &mut ka)),
                    );
                }
                if !one {
                    w.step = w.request;
                }
            }
        }
        p.version = v;
        Ok(Ok(()))
    }

    /// Test builds: a carried plan is the plan made again, on the lock, of the same steps as
    /// they stand.
    #[cfg(test)]
    fn check_carried(&self, st: &mut State, i: usize, req: &UndoRequest, p: &PlannedAt) {
        // (the carry's control turns it off: the oracle's twins must see the difference)
        if super::steps::for_tests::CARRY_IGNORES_WINDOWS.with(|c| c.get()) {
            loop_work!("undo.plan.carried.unchecked", 1);
            return;
        }
        let pid = &p.picked.pid;
        let job = self
            .plan_job(st, i, pid, req, p.picked.origin, &p.picked.at)
            .expect("the plan again");
        let again = plan_request(
            &job.texts,
            job.prov,
            job.next,
            job.order,
            job.units,
            job.batches,
            job.mode,
            job.picked.origin == Origin::Undo,
            &RefCell::default(),
        );
        assert_eq!(
            applied_view(&p.planned),
            applied_view(&again),
            "a plan carried through the changes that landed while it ran is the plan made again"
        );
        loop_work!("undo.plan.carried.checked", 1);
    }
}

impl PlanJob {
    /// Plan on the lock (a request small enough, or one whose plans off it could not stand).
    pub(super) fn run_here(self) -> Planned {
        plan_request(
            &self.texts,
            self.prov,
            self.next,
            self.order,
            self.units,
            self.batches,
            self.mode,
            self.picked.origin == Origin::Undo,
            &RefCell::default(),
        )
    }
}
