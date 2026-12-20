//! Which connection made a change, for a writer more than one connection has had (person-writer
//! reuse; `docs/SESSIONS.md`, "Connection ids").
//!
//! A writer's first connection goes by the writer's own ID, so a doc from before this table, and a
//! host that reuses no writer, need no row here. Each later one has an ID of its own
//! ([`crate::session::Joined::wire_id`]), and its first change writes one **mark** in its own
//! transaction: `life/{doc}/{writer}/{version}` = the ID. From that version on, up to the writer's
//! next mark, its changes are that connection's.
//!
//! `meta` rows (u64 values), so no format bump and no table an older kit would refuse a rewrite for:
//! it copies them and never reads them. It hands out no writer this kit has leased either
//! ([`super::PersonWriterRow`]'s layout version), so it can make no change a mark would misname.
//!
//! **They don't pile up.** A mark whose changes are all older than the live window goes with the
//! next mark of the doc; per writer, what went leaves at most one row behind, with the ID 0 (no
//! connection anybody knows), so its old changes never read as the first connection's. So a doc
//! holds at most two marks a writer, and one for each connection with changes in the window.
//!
//! The writer itself is read from the change's log entry, and once that is compacted away from the
//! **runs** the compaction left ([`runs_in`]).
//!
//! Keys are zero-padded, so their string order is their number order.

use redb::{ReadableTable, WriteTransaction};

use super::{DocId, DocStore, Seq, StoreError, DOCS, META};
use crate::doc::{ClientId, MAX_CLIENT_ID};

const PREFIX: &str = "life/";
/// Right after every key of [`PREFIX`].
const END: &str = "life0";

fn doc_prefix(id: DocId) -> String {
    format!("{PREFIX}{id:020}/")
}

fn key(id: DocId, writer: ClientId, from: Seq) -> String {
    format!("{PREFIX}{id:020}/{writer:020}/{from:020}")
}

/// One mark: from version `.1` on, writer `.0`'s changes are connection `.2`'s.
pub(crate) type Mark = (ClientId, Seq, ClientId);

/// What a change's transaction writes of the connection that made it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct By<'a> {
    /// Its mark, when the writer's last change was another connection's.
    pub life: Option<&'a NewLife>,
    /// Made under the doc's shared writer, which nobody owns: no owner row.
    pub shared: bool,
    /// And the first change under it since it was drawn: where the store remembers it, and which it is.
    pub draws: Option<(SharedPlace, ClientId)>,
}

/// The mark a change's transaction writes: its connection's first change.
#[derive(Debug, Clone, Default)]
pub(crate) struct NewLife {
    pub writer: ClientId,
    /// The connection's ID.
    pub told: ClientId,
    /// The doc's marks the live window is past: to 0, or (`None`) gone.
    pub past: Vec<(ClientId, Seq, Option<ClientId>)>,
}

/// `new`'s mark in `w`, at `seqs`' first version, and the past ones dropped.
pub(super) fn put_in(
    w: &WriteTransaction,
    id: DocId,
    seqs: &[Seq],
    new: &NewLife,
) -> Result<(), StoreError> {
    // the plant: the mark never reaches the store
    if crate::beta_plant::planted("life-marks-not-stored") {
        return Ok(());
    }
    let Some(&first) = seqs.first() else {
        return Ok(());
    };
    let mut meta = w.open_table(META)?;
    for &(writer, from, to) in &new.past {
        match to {
            Some(told) => meta.insert(key(id, writer, from).as_str(), told)?,
            None => meta.remove(key(id, writer, from).as_str())?,
        };
    }
    meta.insert(key(id, new.writer, first).as_str(), new.told)?;
    Ok(())
}

/// Where the store remembers a doc's **shared writer**, the one everybody writes under who comes to a
/// doc at its writers cap (`session/live/shared.rs`): `life/{doc}/shared/{place}` = the writer.
/// Written by the first change under it, in that change's transaction, so a writer drawn and never
/// used leaves nothing.
///
/// **The row is all that says so.** The writer has no owner row and no kind row, so a kit before this
/// row never hands it to anybody, and reads who wrote from the change as it does for any writer
/// nobody owns. **A row this kit can't read costs nothing but a writer:** the next one is drawn.
///
/// A native doc's place is the store's incarnation: a store copied, restored or not closed cleanly has
/// another one, whichever kit opened it first, so the old writer's line is never continued there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedPlace {
    Standard,
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    Native([u8; 16]),
}

impl SharedPlace {
    fn name(self) -> String {
        match self {
            SharedPlace::Standard => "std".to_owned(),
            SharedPlace::Native(epoch) => crate::hash::hex(&epoch),
        }
    }
}

fn shared_prefix(id: DocId) -> String {
    format!("{}shared/", doc_prefix(id))
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the shared-writer rows this thread's commits wrote ([`put_shared_in`]).
    pub(crate) static SHARED_PUTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Doc `id`'s shared writer is `writer` from now on. The rows of the store's earlier incarnations go.
pub(super) fn put_shared_in(
    w: &WriteTransaction,
    id: DocId,
    place: SharedPlace,
    writer: ClientId,
) -> Result<(), StoreError> {
    // the plant: the store never hears of it, so each load draws another
    if crate::beta_plant::planted("shared-writer-not-stored") {
        return Ok(());
    }
    #[cfg(test)]
    SHARED_PUTS.with(|c| c.set(c.get() + 1));
    let p = shared_prefix(id);
    let mut meta = w.open_table(META)?;
    if matches!(place, SharedPlace::Native(_)) {
        let mut past = Vec::new();
        for kv in meta.range(p.as_str()..format!("{p}~").as_str())? {
            let (k, _) = kv?;
            let at = &k.value()[p.len()..];
            if at.len() == 32 && at != place.name() {
                past.push(k.value().to_owned());
            }
        }
        for k in past {
            meta.remove(k.as_str())?;
        }
    }
    meta.insert(format!("{p}{}", place.name()).as_str(), writer)?;
    Ok(())
}

/// The doc's marks erased in `w` (its delete, its demotion).
pub(super) fn erase_in(w: &WriteTransaction, id: DocId) -> Result<(), StoreError> {
    let p = doc_prefix(id);
    let end = format!("{p}~");
    let mut meta = w.open_table(META)?;
    let keys: Vec<String> = meta
        .range(p.as_str()..end.as_str())?
        .map(|kv| kv.map(|(k, _)| k.value().to_owned()))
        .collect::<Result<_, _>>()?;
    for k in keys {
        meta.remove(k.as_str())?;
    }
    Ok(())
}

/// The doc a row's key names; `None` for a key this kit can't read (a later kit's, or damage).
fn doc_of(k: &str) -> Option<DocId> {
    let rest = k.strip_prefix(PREFIX)?;
    let (id, _) = rest.split_once('/')?;
    number(id)
}

/// A zero-padded number of a key, as this kit writes them.
fn number(s: &str) -> Option<u64> {
    let digits = s.len() == 20 && s.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| s.parse().ok()).flatten()
}

/// What a mark's key names after its doc: the writer and the version, each `None` when this kit
/// can't read it.
fn parse(k: &str) -> (Option<ClientId>, Option<Seq>) {
    let (writer, from) = k.split_once('/').unwrap_or((k, ""));
    (number(writer), number(from))
}

/// Right after every mark of a doc, and before its runs.
const MARKS_END: &str = ":";

fn run_prefix(id: DocId) -> String {
    format!("{}run/", doc_prefix(id))
}

/// Versions `.0` to `.1`, all by writer `.2`.
pub(crate) type Run = (Seq, Seq, ClientId);

/// The log entries of doc `id` up to `upto` are about to go into its snapshot: who made those the
/// live window (`window` changes) still answers for, as **runs**: `life/{doc}/run/{from}/{to}` = the
/// writer. A change that only deleted leaves no other trace of its writer.
///
/// **At most `window` rows a doc** (1,000 by default, some 80 bytes each): runs are made only here,
/// never overlap, and those the window is past go here too. A doc nobody changes any more keeps
/// what its last compaction left: its window moves with its versions, not with time, so `since`
/// still answers for those changes and a tab may still come back to ask. They go with the doc.
pub(super) fn runs_in(
    w: &WriteTransaction,
    id: DocId,
    upto: Seq,
    window: u64,
) -> Result<(), StoreError> {
    // the plant: what the log knew is forgotten with it, as it was
    if window == 0 || crate::beta_plant::planted("compacted-writers-not-kept") {
        return Ok(());
    }
    let first = upto.saturating_sub(window) + 1;
    let mut runs: Vec<Run> = Vec::new();
    for kv in w
        .open_table(super::UPDATES)?
        .range((id, first)..=(id, upto))?
    {
        let (k, v) = kv?;
        let (seq, c) = (k.value().1, super::dec_entry_full(v.value())?.0.client);
        match runs.last_mut() {
            Some((_, to, of)) if *of == c && *to + 1 == seq => *to = seq,
            _ => runs.push((seq, seq, c)),
        }
    }
    let p = run_prefix(id);
    let mut meta = w.open_table(META)?;
    let mut past = Vec::new();
    for kv in meta.range(p.as_str()..format!("{p}~").as_str())? {
        let (k, _) = kv?;
        // one this kit can't read is left alone
        match parse_run(&k.value()[p.len()..]) {
            Some((_, to)) if to < first => past.push(k.value().to_owned()),
            // the plant: it stops the compaction
            None if crate::beta_plant::planted("unread-run-stops-the-compaction") => {
                return Err(StoreError::Corrupt("a run's key"));
            }
            _ => {}
        }
    }
    for k in past {
        meta.remove(k.as_str())?;
    }
    for (from, to, c) in runs {
        meta.insert(format!("{p}{from:020}/{to:020}").as_str(), c)?;
    }
    Ok(())
}

/// A run's versions, from its key; `None` when this kit can't read it.
fn parse_run(k: &str) -> Option<(Seq, Seq)> {
    let (from, to) = k.split_once('/')?;
    Some((number(from)?, number(to)?))
}

/// The marks of docs that aren't in `w` any more (an older kit's delete doesn't know them), erased:
/// an open. A key this kit can't read is left alone: these rows only tell tabs apart, so none of
/// them ever keeps a store or a doc shut.
pub(super) fn sweep_in(w: &WriteTransaction) -> Result<(), StoreError> {
    let mut from = PREFIX.to_owned();
    loop {
        let first = {
            let meta = w.open_table(META)?;
            let mut r = meta.range(from.as_str()..END)?;
            let first = r.next().transpose()?;
            first.map(|(k, _)| (doc_of(k.value()), k.value().to_owned()))
        };
        let Some((doc, k)) = first else {
            return Ok(());
        };
        let Some(next) = doc else {
            // the plant: one key this kit can't read keeps the store shut
            if crate::beta_plant::planted("unread-mark-shuts-the-store") {
                return Err(StoreError::Corrupt("a connection mark's key"));
            }
            from = format!("{k}\0");
            continue;
        };
        if w.open_table(DOCS)?.get(next)?.is_none() {
            erase_in(w, next)?;
        }
        from = format!("{}~", doc_prefix(next));
    }
}

impl DocStore {
    /// Doc `id`'s shared writer at `place`, `None` when it has none there. One that can't be a writer, or
    /// that somebody owns, is damage: `None` too.
    pub(crate) fn shared_writer(
        &self,
        id: DocId,
        place: SharedPlace,
    ) -> Result<Option<ClientId>, StoreError> {
        let key = format!("{}{}", shared_prefix(id), place.name());
        let r = self.begin_read()?;
        let Some(c) = r.open_table(META)?.get(key.as_str())?.map(|v| v.value()) else {
            return Ok(None);
        };
        // the plant: a damaged row is taken as it is
        let sound = crate::beta_plant::planted("shared-writer-taken-unread")
            || (crate::doc::check_client(c).is_ok()
                && r.open_table(super::CLIENTS)?.get((id, c))?.is_none());
        Ok(sound.then_some(c))
    }

    /// Whether doc `id` has, or ever had, a shared writer: a place's row goes only for the next's.
    pub(super) fn had_shared_writer(&self, id: DocId) -> Result<bool, StoreError> {
        let p = shared_prefix(id);
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        let mut rows = meta.range(p.as_str()..format!("{p}~").as_str())?;
        let first = rows.next().transpose()?;
        Ok(first.is_some())
    }

    /// The doc's marks, by writer, then by version. A writer with one this kit can't read (a later
    /// kit's, or damage) has 0 for each of them, and from its first version on: nobody can say whose
    /// its changes are.
    pub(crate) fn life_marks(&self, id: DocId) -> Result<Vec<Mark>, StoreError> {
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        let p = doc_prefix(id);
        let end = format!("{p}{MARKS_END}");
        let (mut out, mut unread) = (Vec::new(), std::collections::BTreeSet::new());
        for kv in meta.range(p.as_str()..end.as_str())? {
            let (k, v) = kv?;
            match parse(&k.value()[p.len()..]) {
                (Some(writer), Some(from)) if v.value() <= MAX_CLIENT_ID => {
                    out.push((writer, from, v.value()));
                }
                // the plant: it keeps the doc shut
                _ if crate::beta_plant::planted("unread-mark-shuts-the-doc") => {
                    return Err(StoreError::Corrupt("a connection mark's key"));
                }
                (Some(writer), _) => {
                    unread.insert(writer);
                }
                (None, _) => {}
            }
        }
        for mark in out.iter_mut().filter(|m| unread.contains(&m.0)) {
            mark.2 = 0;
        }
        out.extend(unread.into_iter().map(|writer| (writer, 0, 0)));
        out.sort_unstable();
        Ok(out)
    }

    /// Every id the doc's changes after `after` are logged under: their log entries' and, once the log
    /// is compacted, its runs' ([`runs_in`]). Under the shared writer that is the id of the connection
    /// that made the change, which no new connection may go by while a tab can still ask for the
    /// change (the live window). An entry or a run this kit can't read names nobody here.
    pub(crate) fn logged_ids(
        &self,
        id: DocId,
        after: Seq,
    ) -> Result<std::collections::HashSet<ClientId>, StoreError> {
        let mut out: std::collections::HashSet<ClientId> = self
            .compacted_runs(id, after)?
            .into_iter()
            .map(|r| r.2)
            .collect();
        let r = self.begin_read()?;
        let t = r.open_table(super::UPDATES)?;
        for kv in t.range((id, after.saturating_add(1))..=(id, u64::MAX))? {
            if let Ok(c) = super::dec_entry_client(kv?.1.value()) {
                out.insert(c);
            }
        }
        Ok(out)
    }

    /// The runs of doc `id` ([`runs_in`]) with a change after `after`, in version order.
    pub(crate) fn compacted_runs(&self, id: DocId, after: Seq) -> Result<Vec<Run>, StoreError> {
        self.runs_after(id, after, false)
    }

    /// [`Self::compacted_runs`], read for a tab's catch-up (who made the compacted changes it asks
    /// for): the same runs.
    pub(crate) fn compacted_runs_for_catch_up(
        &self,
        id: DocId,
        after: Seq,
    ) -> Result<Vec<Run>, StoreError> {
        self.runs_after(id, after, true)
    }

    fn runs_after(&self, id: DocId, after: Seq, catch_up: bool) -> Result<Vec<Run>, StoreError> {
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        let p = run_prefix(id);
        let mut out = Vec::new();
        for kv in meta.range(p.as_str()..format!("{p}~").as_str())? {
            let (k, v) = kv?;
            // one this kit can't read: who made its changes isn't known
            let Some((from, to)) = parse_run(&k.value()[p.len()..]) else {
                // the plant: no tab is told what it missed
                if crate::beta_plant::planted("unread-run-refuses-the-catch-up") {
                    return Err(StoreError::Corrupt("a run's key"));
                }
                // the plant: the same, where a tab's catch-up reads the runs only (a load opens)
                if catch_up && crate::beta_plant::planted("unread-run-refuses-only-the-catch-up") {
                    return Err(StoreError::Corrupt("a run's key"));
                }
                continue;
            };
            if to > after && v.value() <= MAX_CLIENT_ID {
                out.push((from, to, v.value()));
            }
        }
        Ok(out)
    }

    /// Test builds only (feature `differential`): every shared writer the store names for doc `id`.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn shared_writers_for_tests(&self, id: DocId) -> Result<Vec<ClientId>, StoreError> {
        let p = shared_prefix(id);
        let r = self.begin_read()?;
        let meta = r.open_table(META)?;
        let mut out = Vec::new();
        for kv in meta.range(p.as_str()..format!("{p}~").as_str())? {
            out.push(kv?.1.value());
        }
        Ok(out)
    }

    /// Test-only: every shared-writer row of the doc, or each of them set to `to`.
    #[cfg(test)]
    pub(crate) fn shared_rows_for_tests(&self, id: DocId, to: Option<u64>) -> Vec<(String, u64)> {
        let w = self.begin_write(crate::store::KIT).unwrap();
        let p = shared_prefix(id);
        let mut out = Vec::new();
        {
            let mut meta = w.open_table(META).unwrap();
            for kv in meta.range(p.as_str()..format!("{p}~").as_str()).unwrap() {
                let (k, v) = kv.unwrap();
                out.push((k.value().to_owned(), v.value()));
            }
            for (k, _) in to.iter().flat_map(|_| &out) {
                meta.insert(k.as_str(), to.unwrap()).unwrap();
            }
        }
        w.commit().unwrap();
        out
    }

    /// Test-only: the doc's runs gone, as when a kit before them compacted its log.
    #[cfg(test)]
    pub(crate) fn forget_runs_for_tests(&self, id: DocId) {
        let w = self.begin_write(super::WriteAs::Kit).unwrap();
        let p = run_prefix(id);
        w.open_table(META)
            .unwrap()
            .retain_in(p.as_str()..format!("{p}~").as_str(), |_, _| false)
            .unwrap();
        w.commit().unwrap();
    }
}
