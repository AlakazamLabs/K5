//! Text undo steps held by their change (undo spec U6, v1.19; `docs/SESSIONS.md`, "Undo steps
//! held by their change"). A child of `live`, so it works on the session's own state.
//!
//! A text step's regions are a cache, bounded per person by [`Config::undo_max_bytes`]: over
//! it, the oldest steps let their regions go and stay on the stack ([`Session::evict`]), and no
//! step is dropped for bytes. A step without its regions is rebuilt from the store when it is
//! used ([`crate::session::rebuild`]): on the session's lock when it is small, off it when it
//! costs more than [`Config::undo_rebuild_locked_max`] (then applied only if it is still on its
//! holder's stack, carried through the changes that landed meanwhile). A step is checked as it
//! is pushed, sampled ([`Config::undo_check_every`]): rebuilt at once and compared with what it
//! holds; a difference keeps its regions for good and is reported. And the revert window's
//! cleanup keeps what the live steps need ([`Session::step_records`]).
//!
//! A redo entry's run (undo spec U17, v1.20: [`undo::Run`]) made by an undo of one step is a
//! cache with the step's regions: let go with them, and rebuilt with them, read back to right
//! after the step's own change and carried through nothing (whatever version it is rebuilt at,
//! that is as its undo left the doc). The push check compares that rebuild with the run held,
//! as it does the regions; a difference keeps the run for good.

use std::collections::HashSet;

use super::*;
use crate::engine::Units;
use crate::session::rebuild::{self, Lost, StepInput};
use crate::session::undo::{free_later, Made, Run};
use crate::store::RootShape;

/// What a change since adds to a rebuild's cost, in record bytes
/// ([`Config::undo_rebuild_locked_max`]): carrying a step through a change costs about as much as
/// reading 160 bytes of record.
const REBUILD_CHANGE_COST: u64 = 160;

/// A step rebuilt from the store: its regions, whether a change since touched one, and (asked
/// for a redo entry whose run holds and was let go, U17, v1.20) its run's regions.
pub(crate) type Rebuilt = (Vec<Region>, bool, Option<Vec<Region>>);

/// What [`Session::ensure_regions`] found for a request's picked steps.
pub(super) enum Ready {
    /// Every picked step holds its regions (the first `n`: the next one's history is gone).
    Upto(usize),
    /// The top picked step's history is gone: it left the stack.
    Lost,
    /// The next picked step to rebuild costs more than the lock allows: rebuild it off the lock.
    Off(Box<Unlocked>),
}

/// A rebuild to run off the session's lock: what it reads, taken under the lock, and which
/// step it is for.
pub(super) struct Unlocked {
    store: Arc<DocStore>,
    id: DocId,
    u: Units,
    pid: String,
    origin: Origin,
    seq: Seq,
    made: Made,
    /// Its run's regions are rebuilt too (U17, v1.20: let go with the step's).
    run: bool,
    /// Only its run is installed: a redo reads it, and the carried regions stay let go.
    run_only: bool,
    /// The version it is rebuilt at: the doc's when it was taken.
    version: Seq,
    texts: SharedTexts,
    prov: Option<Prov>,
}

impl Unlocked {
    /// Rebuild it (off the lock).
    pub(super) fn run(&self) -> Result<RebuiltAt> {
        let r = rebuild_with_run(
            &self.store,
            self.id,
            self.u,
            self.seq,
            &self.made,
            self.version,
            &self.texts,
            self.prov.as_ref(),
            self.run,
        )?;
        Ok(RebuiltAt {
            pid: self.pid.clone(),
            origin: self.origin,
            seq: self.seq,
            made: self.made.clone(),
            run_only: self.run_only,
            version: self.version,
            result: r,
        })
    }
}

/// A step rebuilt off the lock, at `version`.
pub(super) struct RebuiltAt {
    pid: String,
    origin: Origin,
    seq: Seq,
    made: Made,
    run_only: bool,
    version: Seq,
    result: std::result::Result<Rebuilt, Lost>,
}

/// A step's regions rebuilt from the store at `version` (the doc's version that `texts` and
/// `prov` are of; a change's own step and a typing group read neither), with whether a change
/// since touched one; or why its history is gone.
#[allow(clippy::too_many_arguments)]
pub(super) fn rebuild_at(
    store: &DocStore,
    id: DocId,
    u: Units,
    seq: Seq,
    made: &Made,
    version: Seq,
    texts: &[(&'static str, SharedText)],
    prov: Option<&Prov>,
) -> Result<std::result::Result<(Vec<Region>, bool), Lost>> {
    let got = rebuild_with_run(store, id, u, seq, made, version, texts, prov, false)?;
    Ok(got.map(|(regions, touched, _)| (regions, touched)))
}

/// [`rebuild_at`], and (`run`) with it the step's run's regions (U17, v1.20): a step an undo or a
/// redo made ([`Made::Step`]) read back to right after its own change, as for its regions, and
/// carried through nothing. For a step that is its change alone, that is its inverse as that
/// change left the doc: its run. `None` when not asked, or for another step.
#[allow(clippy::too_many_arguments)]
pub(super) fn rebuild_with_run(
    store: &DocStore,
    id: DocId,
    u: Units,
    seq: Seq,
    made: &Made,
    version: Seq,
    texts: &[(&'static str, SharedText)],
    prov: Option<&Prov>,
    run: bool,
) -> Result<std::result::Result<Rebuilt, Lost>> {
    timed!(UndoRebuild);
    let mut got = rebuild_from(store, id, u, seq, made, version, texts, prov, run)?;
    if let Ok((regions, _, run)) = &mut got {
        planted_rebuild_differs(regions);
        if let Some(run) = run {
            planted_run_rebuild_differs(run);
        }
    }
    Ok(got)
}

/// A step's regions rebuilt from the store at `version` (the doc's version that `texts` and
/// `prov` are of; a change's own step and a typing group read neither), with whether a change
/// since touched one, and (`run`, a step an undo or a redo made) its regions read back and
/// carried through nothing; or why its history is gone.
#[allow(clippy::too_many_arguments)]
fn rebuild_from(
    store: &DocStore,
    id: DocId,
    u: Units,
    seq: Seq,
    made: &Made,
    version: Seq,
    texts: &[(&'static str, SharedText)],
    prov: Option<&Prov>,
    run: bool,
) -> Result<std::result::Result<Rebuilt, Lost>> {
    let upto = |v: Vec<(Seq, Vec<RootShape>)>| -> Vec<(Seq, Vec<RootShape>)> {
        v.into_iter().take_while(|(s, _)| *s <= version).collect()
    };
    Ok(match made {
        Made::Change => {
            let Some(rec) = store.revert_record(id, seq)? else {
                return Ok(Err(Lost::NoRecord));
            };
            match rebuild::change_regions(&rec) {
                Ok(regions) => {
                    let (r, t) = rebuild::carry(regions, &upto(store.change_shapes(id, seq)?));
                    Ok((r, t, None))
                }
                Err(l) => Err(l),
            }
        }
        Made::Group(members) => {
            let Some(&first) = members.first() else {
                return Ok(Err(Lost::NoRecord));
            };
            let recs = store.revert_records_of(id, members)?;
            let m: Vec<(Seq, Option<RevertRecord>)> = members.iter().copied().zip(recs).collect();
            rebuild::group_regions(u, &m, &upto(store.change_shapes(id, first)?))
                .map(|(r, t)| (r, t, None))
        }
        Made::Step(step) => {
            let Some(windows) = store.step_windows(id, seq, *step)? else {
                return Ok(Err(Lost::NoWindows));
            };
            let Some(own) = store.revert_record(id, seq)? else {
                return Ok(Err(Lost::NoRecord));
            };
            let Some(prov) = prov else {
                return Ok(Err(Lost::NoRoots));
            };
            let later = upto(store.change_shapes(id, seq)?);
            let (needed, touches, now) = rebuild::step_touches(&windows, &later);
            let seqs: Vec<Seq> = needed.iter().map(|&c| later[c].0).collect();
            let records: HashMap<usize, Option<RevertRecord>> = needed
                .into_iter()
                .zip(store.revert_records_of(id, &seqs)?)
                .collect();
            let inp = StepInput {
                u,
                windows: &windows,
                own: &own,
                later: &later,
                texts,
                prov,
            };
            match rebuild::step_regions(&inp, &touches, &now, &records) {
                Ok(regions) => {
                    // its run: as the change left them, before any carry
                    let kept = run.then(|| regions.clone());
                    let (r, t) = rebuild::carry(regions, &later);
                    Ok((r, t, kept))
                }
                Err(l) => Err(l),
            }
        }
        // never rebuilt: it holds them
        Made::Held => Err(Lost::NoRecord),
    })
}

/// The plant `undo-rebuild-differs` (or, test builds, the oracle's control switch): a rebuilt
/// step's first region tainted (it always conflicts). The push check must catch it and keep the
/// held regions; the oracle must see it.
fn planted_rebuild_differs(regions: &mut [Region]) {
    #[cfg(test)]
    let on = for_tests::REBUILD_DIFFERS.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let on = false;
    if on || crate::beta_plant::planted("undo-rebuild-differs") {
        if let Some(r) = regions.first_mut() {
            (r.tainted, r.theirs) = (true, Vec::new());
        }
    }
}

/// Test builds, the switch [`for_tests::RUN_REBUILD_DIFFERS`]: a rebuilt run's first region
/// tainted (U17, v1.20). The push check must catch it and keep the held run for good.
#[cfg(test)]
fn planted_run_rebuild_differs(regions: &mut [Region]) {
    if for_tests::RUN_REBUILD_DIFFERS.with(std::cell::Cell::get) {
        if let Some(r) = regions.first_mut() {
            (r.tainted, r.theirs) = (true, Vec::new());
        }
    }
}

/// Outside test builds: a rebuilt run is as rebuilt.
#[cfg(not(test))]
#[inline]
fn planted_run_rebuild_differs(_: &mut [Region]) {}

impl History {
    /// The stack a push of `origin` goes onto (an undo's onto the redo stack).
    fn stack_mut(&mut self, origin: Origin) -> &mut VecDeque<Batch> {
        if origin == Origin::Undo {
            &mut self.redo
        } else {
            &mut self.undo
        }
    }
}

impl Session {
    /// A redo entry's run at its undo's push (undo spec U17, v1.20), one owner by the cache:
    /// `planned` is the plan's copy of the step's inverse as it left the doc, for a step of a
    /// request before its last (empty for a request's last step and a step alone: the run is the
    /// inverse as pushed). A step whose carried regions the store gives back lets them go right
    /// after its push check (`Session::let_go_beside_run`) and the run owns the one copy; a step
    /// that keeps its regions for good ([`Made::Held`]) keeps both, each such copy counted
    /// (`undo.run.copied`). `shrink`: the plan's copy wasn't trimmed off the lock.
    pub(super) fn run_at_push(batch: &mut Batch, planned: Vec<Region>, one: bool, shrink: bool) {
        let rebuilds = !one && matches!(batch.made, Made::Step(_));
        let keeps = !Self::lets_go_beside_run(batch);
        let regions = match planned.is_empty() {
            // the inverse as pushed: one Vec, the run's once the step lets its own go
            true if !keeps => batch.regions.clone(),
            true => {
                if !batch.regions.is_empty() {
                    loop_work!("undo.run.copied", 1);
                }
                Arc::new((*batch.regions).clone())
            }
            false => {
                let mut p = planned;
                if shrink && !crate::beta_plant::planted("undo-batch-unshrunk") {
                    p.shrink_to_fit();
                    p.iter_mut().for_each(Region::shrink);
                }
                if keeps {
                    loop_work!("undo.run.copied", 1);
                }
                Arc::new(p)
            }
        };
        batch.run = Run::Kept { regions, rebuilds };
    }

    /// Whether a redo entry with a run lets its carried regions go at its push: the store gives
    /// them back ([`Made::Held`] steps can't). The plant `run-copied-at-push` (and, test builds,
    /// the held twin's switch `KEEP_CARRIED_WITH_RUN`) keeps them: the run a copy.
    fn lets_go_beside_run(b: &Batch) -> bool {
        #[cfg(test)]
        if for_tests::KEEP_CARRIED_WITH_RUN.with(std::cell::Cell::get) {
            return false;
        }
        !matches!(b.made, Made::Held) && !crate::beta_plant::planted("run-copied-at-push")
    }

    /// After its push check: the top redo entry of `pid`, its run holding, lets its carried
    /// regions go when the store gives them back (one owner by the cache, U17 v1.20).
    pub(super) fn let_go_beside_run(st: &mut State, pid: &str) {
        let Some(b) = st.hist.get_mut(pid).and_then(|h| h.redo.back_mut()) else {
            return;
        };
        if b.cached && b.run.holds() && Self::lets_go_beside_run(b) {
            b.let_regions_go();
        }
    }

    /// The byte bound (U6, v1.19): the regions `pid`'s steps hold, both stacks, as the cache
    /// counts them, and every step's fixed part ([`Batch::fixed_bytes`]); over
    /// [`Config::undo_max_bytes`], the oldest steps (either stack) let their regions go and stay
    /// on the stack. Steps kept for good ([`Made::Held`]) are counted apart. Over it with no
    /// region left, only fixed parts: a typing group closes at its next keystroke (U3 (h),
    /// [`Session::push_grouped`]).
    pub(super) fn evict(&self, st: &mut State, pid: &str) {
        let max = self.config.undo_max_bytes;
        let Some(h) = st.hist.get_mut(pid) else {
            return;
        };
        h.count_bytes();
        while h.bytes + h.fixed > max {
            let first = |q: &VecDeque<Batch>| q.iter().position(Batch::evictable);
            let (u, r) = (first(&h.undo), first(&h.redo));
            let from_undo = match (u, r) {
                (Some(a), Some(b)) => h.undo[a].seq <= h.redo[b].seq,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let b = match from_undo {
                true => &mut h.undo[u.expect("found")],
                false => &mut h.redo[r.expect("found")],
            };
            h.bytes -= b.region_bytes().min(h.bytes);
            b.evict();
        }
    }

    /// A rebuild's cost, as [`Config::undo_rebuild_locked_max`] counts it: its records' bytes
    /// and 160 a change since (as measured: `manyplaces-rebuild`).
    fn rebuild_cost(&self, st: &State, seq: Seq, made: &Made) -> Result<u64> {
        let store = self.store(st)?;
        let (first, recs): (Seq, Vec<Seq>) = match made {
            Made::Group(m) => (m.first().copied().unwrap_or(seq), m.clone()),
            _ => (seq, vec![seq]),
        };
        // from the window's index: one that doesn't decode is made again from the records, as
        // every reader of it has it (`counted`; the plant `rebuild-cost-uncounted`: read straight)
        let read = || store.revert_record_bytes(self.doc_id, &recs);
        let bytes = match crate::beta_plant::planted("rebuild-cost-uncounted") {
            true => read()?,
            false => super::counted(&*self.host, store, self.doc_id, &st.key, st.wa(), read)?,
        };
        let since = st.version.saturating_sub(first);
        Ok(bytes.saturating_add(since.saturating_mul(REBUILD_CHANGE_COST)))
    }

    /// The regions of the steps a request picked (`picked`, newest first, indices into `pid`'s
    /// `origin` stack: an undo's the undo stack), rebuilt where a step doesn't hold them, on the
    /// lock while each is small. A step whose history is gone stops the request there; on top,
    /// it leaves the stack. `reads_run`: a redo that reads the runs of its top entries, in turn
    /// (U17, v1.20): such an entry needs only its run (rebuilt when let go), not its carried
    /// regions.
    pub(super) fn ensure_regions(
        &self,
        st: &mut State,
        pid: &str,
        origin: Origin,
        picked: &[usize],
        reads_run: bool,
    ) -> Result<Ready> {
        for (n, &k) in picked.iter().enumerate() {
            let (seq, made, run, run_only) = {
                let h = st.hist.entry(pid.to_owned()).or_default();
                let q = if origin == Origin::Undo {
                    &h.undo
                } else {
                    &h.redo
                };
                match q.get(k) {
                    // a run let go with its step's regions is rebuilt with them (U17, v1.20);
                    // read, it is all the entry needs, and one held needs nothing
                    Some(b) if !b.cached => {
                        let only = reads_run && k + 1 + n == q.len() && b.run.holds();
                        if only && !matches!(b.run, Run::LetGo) {
                            continue;
                        }
                        (b.seq, b.made.clone(), matches!(b.run, Run::LetGo), only)
                    }
                    _ => continue,
                }
            };
            let step = matches!(made, Made::Step(_));
            if step {
                self.prov(st)?;
            }
            let u = st.doc.units();
            let off = self.rebuild_cost(st, seq, &made)? > self.config.undo_rebuild_locked_max;
            if off {
                return Ok(Ready::Off(Box::new(Unlocked {
                    store: self.store(st)?.clone(),
                    id: self.doc_id,
                    u,
                    pid: pid.to_owned(),
                    origin,
                    seq,
                    made,
                    run,
                    run_only,
                    version: st.version,
                    texts: st.texts.clone(),
                    prov: if step { st.prov.clone() } else { None },
                })));
            }
            let store = self.store(st)?.clone();
            let got = rebuild_with_run(
                &store,
                self.doc_id,
                u,
                seq,
                &made,
                st.version,
                &st.texts,
                st.prov.as_ref(),
                run,
            )?;
            let h = st.hist.entry(pid.to_owned()).or_default();
            let q = if origin == Origin::Undo {
                &mut h.undo
            } else {
                &mut h.redo
            };
            match got {
                Ok((regions, touched, got_run)) => {
                    let b = &mut q[k];
                    match run_only {
                        // (its carried regions as rebuilt: freed after the lock)
                        true => free_later(regions),
                        false => {
                            loop_work!("undo.step.rebuilt", 1);
                            b.regions = Arc::new(regions);
                            b.touched = touched;
                            b.cached = true;
                        }
                    }
                    if run {
                        b.run = got_run.map_or(Run::Off, |r| Run::Kept {
                            regions: Arc::new(r),
                            rebuilds: true,
                        });
                    }
                }
                Err(_) if n == 0 => {
                    q.remove(k);
                    h.count_bytes();
                    return Ok(Ready::Lost);
                }
                Err(_) => return Ok(Ready::Upto(n)),
            }
        }
        Ok(Ready::Upto(picked.len()))
    }

    /// Put a step rebuilt off the lock back on its stack, carried from the version it was
    /// rebuilt at through the changes that landed meanwhile: when it is still there (a purge,
    /// a drop or another undo by its holder takes it off: then `false`, and the request says its
    /// history is gone). A step whose history was gone leaves the stack.
    pub(super) fn install(&self, st: &mut State, r: RebuiltAt) -> Result<bool> {
        let later = match r.version < st.version {
            true => {
                let v = st.version;
                let all = self.store(st)?.change_shapes(self.doc_id, r.version)?;
                all.into_iter().take_while(|(s, _)| *s <= v).collect()
            }
            false => Vec::new(),
        };
        let Some(h) = st.hist.get_mut(&r.pid) else {
            return Ok(false);
        };
        let q = if r.origin == Origin::Undo {
            &mut h.undo
        } else {
            &mut h.redo
        };
        let Some(k) = q
            .iter()
            .position(|b| !b.cached && b.seq == r.seq && b.made == r.made)
        else {
            return Ok(false);
        };
        match r.result {
            Ok((regions, touched, got_run)) => {
                let b = &mut q[k];
                // its run, as its undo left the doc whatever landed since (U17, v1.20)
                if matches!(b.run, Run::LetGo) {
                    b.run = got_run.map_or(Run::Off, |r| Run::Kept {
                        regions: Arc::new(r),
                        rebuilds: true,
                    });
                }
                // a redo reads its run: the carried regions stay let go
                if r.run_only {
                    free_later(regions);
                    return Ok(true);
                }
                loop_work!("undo.step.rebuilt", 1);
                let (regions, more) = rebuild::carry(regions, &later);
                b.regions = Arc::new(regions);
                b.touched = touched || more;
                b.cached = true;
                Ok(true)
            }
            Err(_) => {
                q.remove(k);
                h.count_bytes();
                Ok(false)
            }
        }
    }

    /// The check of a step as it is pushed (the newest of `pid`'s `origin` stack): sampled
    /// ([`Config::undo_check_every`]; every push in test builds), it rebuilds the step from the
    /// store at once and compares. A difference, or a history the rebuild says is gone, keeps
    /// the step's regions for good and is reported ([`AuditEvent::UndoStepMismatch`]). A run that
    /// is a cache with them (U17, v1.20) is rebuilt and compared too; a difference keeps it for
    /// good.
    pub(super) fn check_pushed(&self, st: &mut State, pid: &str, origin: Origin) {
        if self.structured {
            return;
        }
        let Some(b) = st
            .hist
            .get_mut(pid)
            .and_then(|h| h.stack_mut(origin).back())
            .filter(|b| b.evictable())
        else {
            return;
        };
        let (seq, made, places) = (b.seq, b.made.clone(), b.regions.len() as u64);
        // a run that is a cache with the step's regions is checked with them (U17, v1.20)
        let run = matches!(b.run, Run::Kept { rebuilds: true, .. });
        if !self.sampled_push(st, places) {
            return;
        }
        let Ok(store) = self.store(st).cloned() else {
            return;
        };
        let got = rebuild_with_run(
            &store,
            self.doc_id,
            st.doc.units(),
            seq,
            &made,
            st.version,
            &st.texts,
            st.prov.as_ref(),
            run,
        );
        let Some(b) = st
            .hist
            .get_mut(pid)
            .and_then(|h| h.stack_mut(origin).back_mut())
        else {
            return;
        };
        let same = match &got {
            Ok(Ok((regions, touched, _))) => *regions == *b.regions && *touched == b.touched,
            // a store that couldn't be read says nothing about the step
            Err(_) => return,
            // nor does a store without its record (a group of commits lost, a window moved): the
            // session reloads, or the step's undo says its history is gone
            Ok(Err(Lost::NoRecord)) => return,
            Ok(Err(_)) => false,
        };
        // the run's rebuild, beside the run held
        let same_run = match (&got, &b.run) {
            (Ok(Ok((_, _, Some(rebuilt)))), Run::Kept { regions, .. }) => *rebuilt == **regions,
            _ => true,
        };
        // test builds: every push of every row is checked, and a difference no switch planted
        // fails the row that made it
        #[cfg(test)]
        assert!(
            same || for_tests::REBUILD_DIFFERS.with(std::cell::Cell::get)
                || crate::beta_plant::planted("undo-rebuild-differs")
                // (a provenance map planted wrong: the check finds it)
                || crate::differential::prov_mutant().is_some(),
            "a step rebuilt otherwise than held: change {seq} ({made:?}):\n  held: {:?}\n  rebuilt: {got:?}",
            b.regions
        );
        #[cfg(test)]
        assert!(
            same_run
                || for_tests::RUN_REBUILD_DIFFERS.with(std::cell::Cell::get)
                || crate::differential::prov_mutant().is_some(),
            "a run rebuilt otherwise than held: change {seq} ({made:?}):\n  held: {:?}\n  rebuilt: {got:?}",
            b.run
        );
        if !same || !same_run {
            if !same {
                b.made = Made::Held;
            }
            // its run kept for good too: never let go with the step's regions
            if let Run::Kept { rebuilds, .. } = &mut b.run {
                *rebuilds = false;
            }
            let step = match &made {
                Made::Step(s) => *s,
                _ => 0,
            };
            let regions = b.regions.len() as u64;
            st.undo_step_mismatches += 1;
            self.emit(AuditEvent::UndoStepMismatch {
                key: st.key.clone(),
                change: seq,
                step,
                regions,
            });
        }
    }

    /// Whether this push is checked: one in `every x max(1, places / scale)` in the long run,
    /// each push adding its share to a running count placed from the doc, so steps of every size
    /// are sampled at their rate. Test builds check every push (unless the check is off).
    fn sampled_push(&self, st: &mut State, places: u64) -> bool {
        let c = &self.config;
        if c.undo_check_every == 0 {
            return false;
        }
        if cfg!(test) {
            return true;
        }
        const WHOLE: u64 = 1 << 32;
        let scale = c.undo_check_scale_places.max(1);
        let n = u64::from(c.undo_check_every).saturating_mul((places / scale).max(1));
        st.undo_check_due = st.undo_check_due.saturating_add(WHOLE / n.max(1));
        if st.undo_check_due >= WHOLE {
            st.undo_check_due -= WHOLE;
            return true;
        }
        false
    }

    /// The revert records the live text steps need, which the window's size rule skips (as it
    /// skips pending records; its age rule still takes them): each step's own change's record,
    /// a typing group's changes', and every record from the oldest step an undo or a redo made
    /// on (its way back reads the changes since). Also that oldest step's change.
    pub(super) fn step_records(st: &State) -> (HashSet<Seq>, Option<Seq>) {
        let mut own = HashSet::new();
        let mut oldest: Option<Seq> = None;
        for h in st.hist.values() {
            for b in h.undo.iter().chain(&h.redo) {
                match &b.made {
                    Made::Change => {
                        own.insert(b.seq);
                    }
                    Made::Group(m) => own.extend(m.iter().copied()),
                    Made::Step(_) => {
                        own.insert(b.seq);
                        oldest = Some(oldest.map_or(b.seq, |o| o.min(b.seq)));
                    }
                    Made::Held => {}
                }
            }
        }
        (own, oldest)
    }
}

/// Test builds: switches the oracle rows turn on, on this thread (`undo_rebuild_tests.rs`).
#[cfg(test)]
pub(crate) mod for_tests {
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// Every step lets its regions go before each undo or redo (each is rebuilt).
        pub(crate) static EVICT_BEFORE_UNDO: Cell<bool> = const { Cell::new(false) };
        /// A rebuilt step comes out one byte off (the oracle's control).
        pub(crate) static REBUILD_DIFFERS: Cell<bool> = const { Cell::new(false) };
        /// A rebuilt run (U17, v1.20) comes out one region tainted (the push check's control).
        pub(crate) static RUN_REBUILD_DIFFERS: Cell<bool> = const { Cell::new(false) };
        /// A redo entry keeps its carried regions beside its run (a copy), carried with every
        /// change: the held twin the one owner by the cache answers as (U17, v1.20).
        pub(crate) static KEEP_CARRIED_WITH_RUN: Cell<bool> = const { Cell::new(false) };
        /// A plan made off the lock is carried through changes that touch its windows (the
        /// carry's control: it then differs from the plan made again).
        pub(crate) static CARRY_IGNORES_WINDOWS: Cell<bool> = const { Cell::new(false) };
        /// Run once, off the lock, between a step's rebuild and its install, or a plan made off
        /// the lock and its apply (a purge there, a change landing).
        pub(crate) static BETWEEN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
        /// [`BETWEEN`] runs, for a plan off the lock, while the plan still holds the steps it
        /// took (before it is made, not after): a change landing then is carried through steps
        /// the plan shares, and copies them (`undo.step.copied_on_write`).
        pub(crate) static BETWEEN_WHILE_PLAN_HOLDS: Cell<bool> = const { Cell::new(false) };
    }

    /// Run `f` with `cell` on, then off.
    pub(crate) fn with(cell: &'static std::thread::LocalKey<Cell<bool>>, f: impl FnOnce()) {
        struct Off(&'static std::thread::LocalKey<Cell<bool>>);
        impl Drop for Off {
            fn drop(&mut self) {
                self.0.with(|c| c.set(false));
            }
        }
        cell.with(|c| c.set(true));
        let _off = Off(cell);
        f()
    }
}

/// One text step as it is held, beside its rebuild from the store now (the oracle's pair).
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct StepPair {
    pub seq: Seq,
    pub made: Made,
    pub held: Rebuilt,
    pub rebuilt: std::result::Result<Rebuilt, Lost>,
}

#[cfg(test)]
impl Session {
    /// Every text step of `pid` that holds its regions and can rebuild them (its undo stack then
    /// its redo stack, oldest first), as held beside its rebuild from the store at this
    /// version. Changes nothing.
    pub(crate) fn steps_rebuilt_for_tests(&self, pid: &str) -> Result<Vec<StepPair>> {
        let mut g = self.lock()?;
        let st = &mut *g;
        self.prov(st)?;
        let store = self.store(st)?.clone();
        let Some(h) = st.hist.get(pid) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for b in h.undo.iter().chain(&h.redo).filter(|b| b.evictable()) {
            // its run beside, when it is a cache with its regions (U17, v1.20)
            let run = match &b.run {
                Run::Kept {
                    regions,
                    rebuilds: true,
                } => Some(regions.to_vec()),
                _ => None,
            };
            let rebuilt = rebuild_with_run(
                &store,
                self.doc_id,
                st.doc.units(),
                b.seq,
                &b.made,
                st.version,
                &st.texts,
                st.prov.as_ref(),
                run.is_some(),
            )?;
            // a step that let its carried regions go beside its run: only its run is compared
            let held = match (&rebuilt, b.cached) {
                (_, true) => (b.regions.to_vec(), b.touched, run),
                (Ok((regions, touched, _)), false) => (regions.clone(), *touched, run),
                (Err(_), false) => continue,
            };
            out.push(StepPair {
                seq: b.seq,
                made: b.made.clone(),
                held,
                rebuilt,
            });
        }
        Ok(out)
    }

    /// `pid`'s redo entries' runs (U17, v1.20), oldest first: `off` (none, or ended), `cache`
    /// (held, a cache with the step's regions), `kept` (held beside the cache while it holds) or
    /// `let go` (with the step's regions).
    pub(crate) fn runs_for_tests(&self, pid: &str) -> Result<Vec<&'static str>> {
        let st = self.lock()?;
        let Some(h) = st.hist.get(pid) else {
            return Ok(Vec::new());
        };
        Ok(h.redo
            .iter()
            .map(|b| match &b.run {
                Run::Off => "off",
                Run::Kept { rebuilds: true, .. } => "cache",
                Run::Kept {
                    rebuilds: false, ..
                } => "kept",
                Run::LetGo => "let go",
            })
            .collect())
    }

    /// `pid`'s steps: (stack, change, how it was made, holds its regions), undo stack then redo,
    /// oldest first.
    pub(crate) fn steps_for_tests(&self, pid: &str) -> Result<Vec<(bool, Seq, Made, bool)>> {
        let st = self.lock()?;
        let Some(h) = st.hist.get(pid) else {
            return Ok(Vec::new());
        };
        Ok(h.undo
            .iter()
            .map(|b| (false, b))
            .chain(h.redo.iter().map(|b| (true, b)))
            .map(|(redo, b)| (redo, b.seq, b.made.clone(), b.cached))
            .collect())
    }
}

#[cfg(test)]
impl Session {
    /// The oracle's switch ([`for_tests::EVICT_BEFORE_UNDO`]): every step of `pid` lets its
    /// regions go before an undo or a redo, so each is rebuilt.
    pub(super) fn evict_for_tests(&self, st: &mut State, pid: &str) {
        if !for_tests::EVICT_BEFORE_UNDO.with(std::cell::Cell::get) {
            return;
        }
        if let Some(h) = st.hist.get_mut(pid) {
            for b in h.undo.iter_mut().chain(h.redo.iter_mut()) {
                if b.evictable() {
                    b.evict();
                }
            }
            h.count_bytes();
        }
    }
}

#[cfg(test)]
impl Session {
    /// Every step of every participant lets its regions go (the oracle's evicting twin, before
    /// each call: a typing group's open step is rebuilt when an edit may join it).
    pub(crate) fn evict_all_for_tests(&self) -> Result<()> {
        let mut st = self.lock()?;
        for h in st.hist.values_mut() {
            for b in h.undo.iter_mut().chain(h.redo.iter_mut()) {
                if b.evictable() {
                    b.evict();
                }
            }
            h.count_bytes();
        }
        Ok(())
    }
}

impl Session {
    /// What an undo or redo says when the step it rebuilt (or planned) off the lock has left
    /// its holder's stack: a purge cleared the stacks meanwhile ([`UndoOutcome::ClearedByPurge`],
    /// said once, U19), or its history is gone (a drop, another undo of theirs, a record lost).
    pub(super) fn left_meanwhile(st: &mut State, i: usize) -> UndoOutcome {
        let pid = st.members[i].p.pid.clone();
        match st.hist.get_mut(&pid) {
            Some(h) if h.cleared => {
                h.cleared = false;
                UndoOutcome::ClearedByPurge
            }
            _ => UndoOutcome::HistoryLost,
        }
    }
}
