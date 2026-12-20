//! A native doc's next generation, written ahead of its switch (feature `native`): what a sync
//! or a merge of a large doc needs, whose new records are too many for one transaction (a cut's
//! is one, `native_cut.rs`). Engine records only: the kit's own rows for what a merge brings in
//! are its caller's, and [`DocStore::switch_native_stage`] only leaves room for them.
//!
//! **Nothing in the kit makes these calls yet**: they are the store's half of a merge whose
//! engine half isn't built, so outside test builds they are unused, and no host can reach them. What
//! ends a stage does run in every build, at each place named below.
//!
//! 1. **Begin** ([`DocStore::begin_native_stage`]): a stage, in memory, one per doc. Begin it
//!    **before** the build reads the doc's records: from then on, whatever makes the build wrong
//!    ends the stage. A purge keeps the generation's number, so a build begun before one and a
//!    stage begun after it would bring the erased text back, with nothing to show it.
//! 2. **Put** ([`DocStore::put_native_stage`]): records at the next generation's number (the
//!    current one + 1), in order from 0, a piece of at most [`SWEEP_PIECE_BYTES`] a transaction
//!    (or one record, below). The doc stays on its current generation, and takes edits between
//!    two puts ("Cost" says whose).
//! 3. **Switch** ([`DocStore::switch_native_stage`]): one transaction, a barrier (durable before
//!    it returns, and every put with it): the last few records, the caller's own rows, the
//!    generation row. The caller releases the engine's store switch after it, as a cut does.
//! 4. **Drop old** ([`DocStore::drop_native_old`]): the rows of the generations the doc left, a
//!    piece of at most [`SWEEP_PIECE_BYTES`] a call.
//!
//! **The limit of a piece is a record.** A put (and a drop) is at most 1 MiB of rows or one
//! record, whichever is larger: a record is one row and is never split. The engine writes a
//! text's checkpoint as one record, up to its own limit for a record, so a doc of 8 million
//! characters has one put of 8 MB, and an edit that comes during it waits for all of it.
//!
//! # What a stop leaves
//!
//! | Stopped | The generation row names | The next open (`native_sweep.rs`) |
//! |---|---|---|
//! | after any put, or after all of them | the old one | serves it, removes the new rows |
//! | in the switch, before its commit | the old one | the same |
//! | after the switch | the new one | serves it, removes the old rows |
//! | partway through the drops | the new one | the same, with fewer rows to remove |
//!
//! Puts and drops are ordinary commits (`group.rs`): grouped, a power loss can take the last of
//! them, never one out of order, and never one the switch had after it.
//!
//! # What ends a stage
//!
//! Every put, and the switch, checks inside its own transaction that the stage is live and that
//! the doc's generation number is the one it was begun at. Without that, a slice that lands after
//! the doc's delete would be engine records no doc owns, and they refuse every purge. The number
//! is compared, never the whole row: an edit changes the row's count.
//!
//! A stage ends ([`StageStop::Ended`], [`StageEnd`]: the build is thrown away) with the
//! transaction of a cut, a purge of the doc, its delete, an engine switch or its revert, a demotion,
//! or another stage of the doc; when a commit of its own fails; and at the next call after a
//! grouped commit failed at the disk anywhere in the store (the rollback epoch moved: a put it
//! counts may be lost). Each of those that writes a new generation clears what is at its place
//! first, as a stage's own first put does; a purge is complete only with the rewrite of the file,
//! which sweeps.
//!
//! **A rewrite of the file isn't such an end.** It removes every stage's rows (a purge of another
//! doc rewrites the whole file), and the build is still good. The next put or switch is refused
//! once, [`StageStop::Swept`], nothing written, and the stage is at its beginning: the caller puts
//! its records again from the first. It is the same stage, so a purge of its own doc meanwhile
//! ends it.
//!
//! # Cost
//!
//! Until the drops are done the file holds both generations, and the pages each put copies; it
//! shrinks at a rewrite, not before. With every commit waiting for the disk, so does each put.
//!
//! **An edit waits for the call it comes during**, whatever its doc: the store has one writer at a
//! time. A person's goes in next (`fair.rs`). **An agent's may be passed over** by the calls after
//! it, as by any busy writer, up to that lock's bound, which is more calls than most stages make:
//! a caller that comes back with the next call at once holds an agent's edit for nearly the whole
//! of the puts. So a caller leaves agents a gap between two calls. A piece is bounded in bytes, not
//! in rows: 1 MiB of small records is thousands of rows, and several times slower than one record
//! of that size.
//!
//! The row `staged_generation_sizing` (`native_stage_tests.rs`) prints the file's peak, the switch's
//! time and the longest wait of a person's edit and of an agent's.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use redb::ReadableTable;

use super::native::{
    dec_gen, enc_gen, header_nonce, planted, put_record, GensKey, NativeGen, NativePlant, OpenMark,
    GEN_CUT, NATIVE_GENS, NATIVE_NONCES, NATIVE_RECORDS,
};
use super::native_sweep::{remove_piece, Piece};
use super::{DocId, DocStore, StoreError, WriteAs, Wtx};

#[cfg(doc)]
use super::native_sweep::SWEEP_PIECE_BYTES;

/// The refusal of a stage on a doc that holds no engine store.
pub(super) const NO_STORE: &str = "a next generation for a doc with no engine store";
/// The switch's refusal of a first record that isn't the doc's own header.
pub(super) const NOT_ITS_HEADER: &str =
    "a next generation whose first record isn't the doc's own header";
/// The switch's refusal of a generation whose put records aren't all there.
const NOT_ALL_THERE: &str = "a next generation some of whose records are missing";
/// A put's refusal of checkpoint records after others.
const CUT_AFTER_TAIL: &str = "a next generation's checkpoint records after the ones past it";

/// Why a stage ended (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageEnd {
    /// Its switch was made.
    Switched,
    /// A commit of its own failed.
    Failed,
    /// Another stage of the doc was begun.
    Replaced,
    /// The doc was cut.
    Cut,
    /// The doc was purged.
    Purged,
    /// The doc was deleted, or every row under its id removed.
    Deleted,
    /// The doc's engine was switched, or a switch of it reverted.
    EngineSwitched,
    /// The doc was demoted.
    Demoted,
    /// A grouped commit failed at the disk, and the store went back to what was on it.
    RolledBack,
    /// The doc's generation isn't the one the stage was begun at, with none of the above.
    Moved,
}

/// Why a put or a switch wrote nothing.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub(crate) enum StageStop {
    /// The stage is over: throw the build away, and begin again from the doc as it is.
    #[error("doc {doc}'s next generation was given up: {why:?}")]
    Ended { doc: DocId, why: StageEnd },
    /// The store's file was rewritten, which removed the records put so far. The build is still
    /// good: put its records again, from the first.
    #[error("doc {doc}'s next generation was swept by a rewrite of the store")]
    Swept { doc: DocId },
    /// The store's own refusal, or its failure.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What a stage's live handle and whatever ends it share.
#[derive(Debug, Default)]
pub(super) struct StageMark(Mutex<MarkState>);

#[derive(Debug, Default, Clone, Copy)]
struct MarkState {
    ended: Option<StageEnd>,
    /// How many times a rewrite of the file removed the stage's rows.
    sweeps: u64,
}

impl StageMark {
    fn lock(&self) -> MutexGuard<'_, MarkState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first end stays.
    fn end(&self, why: StageEnd) {
        self.lock().ended.get_or_insert(why);
    }
}

/// The store's stages, one per doc, kept weak: a stage its caller dropped is over.
pub(super) type Stages = Mutex<HashMap<DocId, Weak<StageMark>>>;

/// How much of the next generation the store holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Put {
    count: u64,
    bytes: u64,
    cut_count: u64,
    cut_bytes: u64,
}

impl Put {
    /// One more record, of `part`.
    fn take(&mut self, part: StagePart, record: &[u8]) -> Result<(), StoreError> {
        let bytes = record.len() as u64;
        if part == StagePart::Checkpoint {
            if self.cut_count != self.count {
                return Err(StoreError::Corrupt(CUT_AFTER_TAIL));
            }
            self.cut_count += 1;
            self.cut_bytes += bytes;
        }
        self.count += 1;
        self.bytes += bytes;
        Ok(())
    }
}

/// Which of a generation's records a put holds: the generation row counts the checkpoint's
/// apart ([`NativeGen::cut_count`]), and the cadence of the doc's cuts reads its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StagePart {
    /// The header, the checkpoint, its parts and the S record after them: the first ones.
    // a put's caller names it, and only the rows put today
    #[cfg_attr(not(test), allow(dead_code))]
    Checkpoint,
    /// The changes since the checkpoint, after all of those.
    Tail,
}

/// A doc's next generation under way (module docs).
#[derive(Debug)]
pub(crate) struct NativeStage {
    doc: DocId,
    key: GensKey,
    /// The generation the doc is on.
    from: u64,
    /// The rollback epoch it was begun in.
    epoch: u64,
    /// The sweeps its records were put again after.
    sweeps: u64,
    put: Put,
    mark: Arc<StageMark>,
}

impl NativeStage {
    /// How many records the store holds of it: the next one's index.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn count(&self) -> u64 {
        self.put.count
    }

    fn next(&self) -> u64 {
        self.from + 1
    }

    /// The stage ended: `why`, unless something ended it before.
    fn over(&self, why: StageEnd) -> StageStop {
        self.mark.end(why);
        let why = self.mark.lock().ended.unwrap_or(why);
        StageStop::Ended { doc: self.doc, why }
    }
}

/// What a stage's switch writes, but for the caller's own rows
/// ([`DocStore::switch_native_stage`]).
pub(crate) struct NativeStageSwitch<'a> {
    /// The doc's generation row as the switching instance last saw it: every record it counts is
    /// in the new generation. A change the instance doesn't know refuses the switch.
    pub from: &'a NativeGen,
    /// The apply position the new generation's checkpoint stands for.
    pub base: u64,
    /// The records not put yet, the generation's last: changes since the checkpoint.
    pub delta: &'a [&'a [u8]],
    /// The switching instance's hold on the doc: refused while another holds it.
    pub hold: &'a Arc<OpenMark>,
}

/// The points of a stage's transactions a row may stop at, each before its commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageStep {
    /// A put's piece of an earlier writer's rows removed.
    Cleared,
    /// A put's records written.
    Put,
    /// The switch's last records written.
    Delta,
    /// The caller's rows written.
    Extra,
    /// The generation row moved.
    Named,
    /// A drop's rows removed.
    Dropped,
}

/// Doc `id`'s generation row in `w`, its MAC checked under `key`.
fn gen_in(
    w: &redb::WriteTransaction,
    key: &GensKey,
    id: DocId,
) -> Result<Option<NativeGen>, StoreError> {
    let t = w.open_table(NATIVE_GENS)?;
    let row = t.get(id)?;
    row.map(|v| dec_gen(key, id, v.value())).transpose()
}

impl DocStore {
    fn stages(&self) -> MutexGuard<'_, HashMap<DocId, Weak<StageMark>>> {
        self.native_stages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// End doc `id`'s stage, if it has one (module docs): called in the transaction that makes its
    /// build wrong, before the commit, so a put is either before that transaction or refused. Ended
    /// though the transaction may fail: a build given up for nothing is made again.
    pub(super) fn end_native_stage(&self, id: DocId, why: StageEnd) {
        if why == StageEnd::Purged && planted(NativePlant::PurgeKeepsStage) {
            return;
        }
        let held = self.stages().remove(&id);
        if let Some(m) = held.and_then(|m| m.upgrade()) {
            m.end(why);
        }
    }

    /// Every stage's rows are about to be removed: a rewrite of the file holds the store alone,
    /// and sweeps.
    pub(super) fn native_stages_swept(&self) {
        if planted(NativePlant::RewriteKeepsStages) {
            return;
        }
        for m in self.stages().values().filter_map(Weak::upgrade) {
            m.lock().sweeps += 1;
        }
    }

    /// Begin doc `id`'s next generation (module docs): nothing is written. An earlier stage of
    /// the doc ends. Refused as damage when the doc holds no engine store. Taken in the writer's
    /// turn, so whatever is being committed is in the generation it reads, or ends it; never from
    /// a thread that holds a write transaction.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn begin_native_stage(
        &self,
        key: &GensKey,
        id: DocId,
        wa: WriteAs,
    ) -> Result<NativeStage, StoreError> {
        self.check_not_failed()?;
        let g = self.guard();
        let turn = self.writer_turn();
        // the write before this turn may have failed at the disk
        self.check_not_failed()?;
        // the doc's own epoch, checked in the turn as a write's is ([`DocStore::begin_write`]):
        // every put and the switch compare the store's with it ([`DocStore::check_stage`])
        self.check_write_as(wa)?;
        let epoch = match wa {
            WriteAs::Doc(e) => e,
            WriteAs::Kit => self.rollback_epoch(),
        };
        let r = g.begin_read()?;
        let gens = match r.open_table(NATIVE_GENS) {
            Ok(t) => t.get(id)?,
            Err(redb::TableError::TableDoesNotExist(_)) => None,
            Err(e) => return Err(e.into()),
        };
        let gens = gens.ok_or(StoreError::Corrupt(NO_STORE))?;
        let from = dec_gen(key, id, gens.value())?.gen;
        let mark = Arc::new(StageMark::default());
        {
            let mut all = self.stages();
            let earlier = all.insert(id, Arc::downgrade(&mark));
            if let Some(m) = earlier.and_then(|m| m.upgrade()) {
                m.end(StageEnd::Replaced);
            }
            // the ones their callers dropped go when a new one is made
            all.retain(|_, m| m.strong_count() > 0);
        }
        drop(turn);
        Ok(NativeStage {
            doc: id,
            key: key.clone(),
            from,
            epoch,
            sweeps: 0,
            put: Put::default(),
            mark,
        })
    }

    /// The check of every put and of the switch, inside its transaction `w` (module docs): the
    /// stage is live, no grouped commit failed since the doc it was begun for was loaded (the
    /// stage's epoch is the doc's, [`DocStore::begin_native_stage`]), its rows weren't swept, and
    /// the doc is on the generation it was begun at. Returns the doc's generation row.
    fn check_stage(
        &self,
        w: &Wtx<'_>,
        s: &mut NativeStage,
        epoch_matters: bool,
    ) -> Result<NativeGen, StageStop> {
        let mark = *s.mark.lock();
        if let Some(why) = mark.ended {
            return Err(StageStop::Ended { doc: s.doc, why });
        }
        if self.rollback_epoch() != s.epoch && epoch_matters {
            return Err(s.over(StageEnd::RolledBack));
        }
        if mark.sweeps != s.sweeps {
            s.sweeps = mark.sweeps;
            // (none put: nothing was swept)
            if std::mem::take(&mut s.put) != Put::default() {
                return Err(StageStop::Swept { doc: s.doc });
            }
        }
        match gen_in(w, &s.key, s.doc)? {
            Some(now) if now.gen == s.from => Ok(now),
            _ => Err(s.over(StageEnd::Moved)),
        }
    }

    /// Put the first of `records` in doc's next generation, after the ones put so far: as many as
    /// one piece holds (the first always), in one transaction. Returns how many; the caller comes
    /// back with the rest. The first put removes whatever an earlier writer left at the next
    /// generation's place, in pieces of its own.
    ///
    /// A refusal writes nothing ([`StageStop`]). A failure of the store ends the stage: a disk
    /// that reported one may still have kept the rows.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn put_native_stage(
        &self,
        s: &mut NativeStage,
        part: StagePart,
        records: &[&[u8]],
    ) -> Result<usize, StageStop> {
        while !records.is_empty() {
            // the stage's epoch is the doc's, checked against the store's in this transaction
            // ([`DocStore::check_stage`]), so the write itself is the kit's
            let w = self.begin_write(WriteAs::Kit)?;
            if !planted(NativePlant::StagePutUnchecked) {
                self.check_stage(&w, s, true)?;
            }
            match put_piece(w, s, part, records) {
                Ok(Some(n)) => return Ok(n),
                // a piece of what was there removed: its own transaction
                Ok(None) => {}
                Err(e) => {
                    s.over(StageEnd::Failed);
                    return Err(e.into());
                }
            }
        }
        Ok(0)
    }

    /// Switch the doc to its next generation (module docs), in one transaction, a barrier: the
    /// records of `c.delta` after the ones put, the caller's rows (`extra`, in the same
    /// transaction: it must commit nothing and leave the engine's tables alone), and the generation
    /// row, which keeps the writer's config as a cut does. Returns the generation the store now
    /// holds; the stage is over.
    ///
    /// Refused with nothing written, the stage as it was, while a live instance other than the
    /// switching one holds the doc ([`StoreError::CutDocOpen`], as a cut is: it reads the old
    /// generation's rows) and when the doc holds a change `c.from` doesn't count
    /// ([`StoreError::LogMoved`] at the record counts: that change would be lost). Any other
    /// refusal of the store's, or its failure, ends the stage, the doc on its old generation.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn switch_native_stage(
        &self,
        s: &mut NativeStage,
        c: &NativeStageSwitch<'_>,
        extra: impl FnOnce(&redb::WriteTransaction) -> Result<(), StoreError>,
    ) -> Result<NativeGen, StageStop> {
        // held until the commit, as a cut's: an instance that opens the doc meanwhile waits for
        // its mark, then reads the new generation
        let open = self
            .native_open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if super::native_cut::open_elsewhere(&open, s.doc, c.hold) {
            return Err(StoreError::CutDocOpen { doc: s.doc }.into());
        }
        // a barrier: every put is on the disk with it, and the caller releases the engine's
        // switch on its word
        // (the epoch: the stage's, the doc's, checked by [`DocStore::check_stage`] below)
        let w = self.begin_barrier("stage-switch", WriteAs::Kit)?;
        let epoch_matters = !planted(NativePlant::StageSwitchIgnoresEpoch);
        let now = self.check_stage(&w, s, epoch_matters)?;
        if now != *c.from && !planted(NativePlant::StageSwitchIgnoresEdits) {
            return Err(StoreError::LogMoved(s.doc, c.from.count, now.count).into());
        }
        let switched = switch_in(w, s, c, now, extra);
        s.over(match switched {
            Ok(_) => StageEnd::Switched,
            Err(_) => StageEnd::Failed,
        });
        drop(open);
        switched.map_err(StageStop::from)
    }

    /// Remove a piece of the rows of the generations doc `id` left (every one below its current
    /// generation), in one transaction; `true` once none is left. Only rows of a generation the
    /// doc's row doesn't name ever go, and the row is read in the same transaction, so this is
    /// right whatever happened since the switch; a stop, or a caller that never comes back, leaves
    /// the rest to the next open or rewrite.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn drop_native_old(&self, key: &GensKey, id: DocId) -> Result<bool, StoreError> {
        // the kit's: what goes is read from the generation row in this transaction, right
        // whatever happened since the switch, a rollback too
        let w = self.begin_write(WriteAs::Kit)?;
        // (no row: the doc was deleted, or is on the other engine)
        let current = gen_in(&w, key, id)?.map_or(0, |g| g.gen);
        let Some(last) = current.checked_sub(1) else {
            return Ok(true);
        };
        let below = (id, 0, 0)..=(id, last, u64::MAX);
        let (gone, whole) = remove_piece(&w, [below], &mut Piece::new())?;
        if gone == 0 {
            return Ok(true);
        }
        reached(StageStep::Dropped)?;
        w.commit()?;
        Ok(whole)
    }
}

/// A put's transaction `w`, once it is checked: the piece's records written and committed, and
/// counted; how many. `None`: the doc's next generation wasn't empty before the stage's first
/// record, and a piece of those rows was removed instead.
fn put_piece(
    w: Wtx<'_>,
    s: &mut NativeStage,
    part: StagePart,
    records: &[&[u8]],
) -> Result<Option<usize>, StoreError> {
    if s.put.count == 0 && !planted(NativePlant::StageKeepsStrayRows) {
        let next = (s.doc, s.next(), 0)..=(s.doc, s.next(), u64::MAX);
        if remove_piece(&w, [next], &mut Piece::new())?.0 > 0 {
            reached(StageStep::Cleared)?;
            w.commit()?;
            return Ok(None);
        }
    }
    let (mut piece, mut put, mut n) = (Piece::new(), s.put, 0);
    for r in records {
        if !piece.takes(r) {
            break;
        }
        put_record(&w, s.doc, s.next(), put.count, r)?;
        put.take(part, r)?;
        n += 1;
    }
    reached(StageStep::Put)?;
    w.commit()?;
    s.put = put;
    Ok(Some(n))
}

/// A switch's transaction `w`, once it is checked (`now`: the doc's generation row), to its
/// commit.
fn switch_in(
    w: Wtx<'_>,
    s: &NativeStage,
    c: &NativeStageSwitch<'_>,
    now: NativeGen,
    extra: impl FnOnce(&redb::WriteTransaction) -> Result<(), StoreError>,
) -> Result<NativeGen, StoreError> {
    check_put(&w, s)?;
    let mut put = s.put;
    for r in c.delta {
        put_record(&w, s.doc, s.next(), put.count, r)?;
        put.take(StagePart::Tail, r)?;
    }
    if put.cut_count == 0 {
        return Err(StoreError::Corrupt(GEN_CUT));
    }
    reached(StageStep::Delta)?;
    extra(&w)?;
    reached(StageStep::Extra)?;
    let new = NativeGen {
        gen: s.next(),
        count: put.count,
        bytes: put.bytes,
        base: c.base,
        cut_count: put.cut_count,
        cut_bytes: put.cut_bytes,
        writer: now.writer,
    };
    w.open_table(NATIVE_GENS)?
        .insert(s.doc, enc_gen(&s.key, s.doc, &new).as_slice())?;
    reached(StageStep::Named)?;
    w.commit()?;
    Ok(new)
}

/// The records put, as the switch finds them, by two seeks (reading them all would grow with the
/// doc): the first is a header with the doc's own nonce, and the last one put is the last there.
fn check_put(w: &Wtx<'_>, s: &NativeStage) -> Result<(), StoreError> {
    let t = w.open_table(NATIVE_RECORDS)?;
    let header = t.get((s.doc, s.next(), 0))?;
    let nonce = header
        .and_then(|h| header_nonce(h.value()))
        .ok_or(StoreError::Corrupt(NOT_ITS_HEADER))?;
    let owner = w
        .open_table(NATIVE_NONCES)?
        .get(nonce.as_slice())?
        .map(|v| v.value());
    if owner != Some(s.doc) {
        return Err(StoreError::Corrupt(NOT_ITS_HEADER));
    }
    let range = (s.doc, s.next(), 0)..=(s.doc, s.next(), u64::MAX);
    let last = t.range(range)?.next_back().transpose()?;
    if last.map(|(k, _)| k.value().2 + 1) != Some(s.put.count) {
        return Err(StoreError::Corrupt(NOT_ALL_THERE));
    }
    Ok(())
}

/// A transaction at `step`, not committed.
#[cfg(not(test))]
fn reached(_: StageStep) -> Result<(), StoreError> {
    Ok(())
}
#[cfg(test)]
use hooks::reached;

/// Test builds only: what a row does at this thread's steps.
#[cfg(test)]
pub(crate) mod hooks {
    use super::{StageStep, StoreError};
    use std::cell::RefCell;

    /// The error of a transaction a row stopped.
    pub(crate) const STOPPED: &str = "test: a stage's transaction stopped";

    /// Told the step; `true` stops there (the transaction dropped), as a process stopped there
    /// would.
    type At = Box<dyn FnMut(StageStep) -> bool>;

    thread_local! {
        /// Asked at every step of this thread's.
        pub(crate) static AT: RefCell<Option<At>> = const { RefCell::new(None) };
    }

    pub(super) fn reached(step: StageStep) -> Result<(), StoreError> {
        let stop = AT.with(|a| a.borrow_mut().as_mut().is_some_and(|f| f(step)));
        match stop {
            true => Err(StoreError::Corrupt(STOPPED)),
            false => Ok(()),
        }
    }
}
