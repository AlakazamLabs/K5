//! A purge of one text doc in the store: one transaction over every kit table that holds
//! its content. The session decides what is targeted and supplies
//! the re-encoded state; [`super::DocStore::rewrite_file`] then leaves no bytes behind.
//!
//! - **Log** (`updates`): every entry up to the purge's head becomes `redacted {byte
//!   length}`; its author, client, time, surface and `on_behalf_of` stay. A new snapshot at
//!   the head (the state re-encoded from the live doc, so no deleted content rides along as
//!   CRDT tombstones) replaces what they held. A native doc's log rows hold no content (its
//!   change's apply position only): they are counted ([`PurgeCounts::native_log_rows`]) and
//!   kept, and it gets no snapshot; the engine's own purge rewrites its records
//!   (`native_purge.rs`).
//! - **Snapshot**: that new snapshot.
//! - **Versions**: the targeted ones lose all their content, the others the spans the
//!   needles cover; entries stay, with their [`Redaction`]s. A purge of the whole history takes
//!   every name given to a version (the kit's own for the original stays), and a version left
//!   holding nothing loses its file type's settings ([`super::Version::codec`]).
//! - **Revert records**: the targeted changes' hunks, and every other hunk whose inserted or
//!   deleted text a needle matches, are blanked and marked `redacted` (a revert over them
//!   reports `erased`). Change ids, authors, times and lengths stay (`changes` keeps each
//!   change's hunk positions and lengths).
//! - **Structured roots** (CSV seam design §7.4): content is values (a map's values,
//!   a list's element values: a table's cells, hidden ones too, its column names). A value
//!   is redacted **whole**, never in part (a register has no sub-value identity): in a typed
//!   version it becomes empty, with a [`Redaction`] `{root}/{key}` of its byte length; in a
//!   record version 3 the op's values before and after become empty and the op is marked
//!   `redacted` (a revert or undo over it reports `erased`). Keys, writes, effects and
//!   places stay. Targeted whole: the picked changes' and versions' values, and the
//!   elements [`ElemPick`] names (a cell, a row's cells); elsewhere, any value a needle
//!   matches.
//! - **Authored hunks** (v0.9.7, the `authored` rows: what others were told of a change, where that
//!   isn't its record): a row is removed when its change is taken whole, a needle matches an insert of
//!   it, or no hunk of the record the purge left whole holds one. The change is then told by its
//!   record. A row whose record is gone is deleted.
//! - **Sync table**: the replica and its hash as the session gives them; any write-back in
//!   flight is dropped.
//! - **Hash key**: replaced, so every earlier keyed hash of this doc means nothing.
//! - **Participant erasure**: the pid is replaced by the pseudonym in the log, changes,
//!   revert records, approvals, versions' authors and the client table, and the turns and
//!   verbs of the changes they made or that were made on their behalf are removed (`turns.rs`,
//!   `verbs.rs`).
//! - **Blob references** (`doc_blob_refs`): recomputed from what's left once the above is done.
//!   A blob no record names any more loses the doc's row (a blob id is a digest of the content)
//!   and its count; the session then removes it if nothing else references it.

use std::collections::{BTreeSet, HashSet};
use std::ops::Range;

use redb::{ReadableTable, WriteTransaction};

use super::blob::PurgedBlob;
use super::history::{
    dec_authored, dec_change, dec_pair, dec_record, enc_authored, enc_change, enc_pair, enc_record,
    enc_stats, stats_in, RevertRecord, CHANGES, REVERTS, REVERT_INDEX, REVERT_STATS,
};
use super::version_authors::{self, Namers};
use super::WriteAs;
use crate::blob::BlobId;
use crate::elem::Value;
use crate::text::diff::Hunk;

use super::{
    dec_approval, dec_entry_full, dec_meta, dec_version_full, enc_approval, enc_doc_key,
    enc_entry_as, enc_meta, enc_snapshot, enc_sync, enc_version_redacted, ApprovalState, DocId,
    DocStore, EntryBody, EntryEngine, Needles, Neutral, Redaction, Seq, StoreError, SyncState,
    TextQuery, APPROVALS, CLIENTS, DOCS, DOC_KEYS, PENDING, SNAPSHOTS, SYNC, SYNCED, UPDATES,
    VERSIONS,
};

/// Which records a purge takes whole (by change seq, or by version id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pick {
    None,
    All,
    Range(u64, u64),
    Set(HashSet<u64>),
}

impl Pick {
    pub(crate) fn has(&self, x: u64) -> bool {
        match self {
            Pick::None => false,
            Pick::All => true,
            Pick::Range(a, b) => (*a..=*b).contains(&x),
            Pick::Set(s) => s.contains(&x),
        }
    }
}

/// Elements whose every value in history is redacted whole (`purge --cell`, `--row`): by
/// root, exact keys and key prefixes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ElemPick {
    pub root: String,
    pub keys: Vec<String>,
    pub prefixes: Vec<String>,
}

impl ElemPick {
    pub(crate) fn has(&self, root: &str, key: &str) -> bool {
        root == self.root
            && (self.keys.iter().any(|k| k == key)
                || self.prefixes.iter().any(|p| key.starts_with(p.as_str())))
    }
}

/// A version's redaction of a structured value: root `{root}/{key}` (root names never hold
/// `/`), start 0, the value's byte length.
pub(crate) fn value_redaction(root: &str, key: &str, len: usize) -> Redaction {
    Redaction {
        root: format!("{root}/{key}"),
        start: 0,
        len: len as u64,
    }
}

/// What a purge reaches of a change record: the rule [`purge_in`] goes by, shared with the list
/// of changes still waiting for a yes or no that a purge would reach
/// ([`DocStore::waiting_reached`]), so the two never differ.
pub(crate) struct Reach<'a> {
    /// The changes taken whole.
    pub changes: &'a Pick,
    pub walked: Option<&'a crate::session::Walked>,
    pub needles: &'a Needles,
    pub text: Option<&'a TextQuery>,
    pub elems: Option<&'a ElemPick>,
}

impl Reach<'_> {
    /// Whether hunk `i` of root `root` of change `seq` goes (whole, or its replaced side).
    fn hunk(&self, seq: Seq, root: &str, i: usize, h: &super::history::RecordHunk) -> bool {
        !h.redacted
            && (self.changes.has(seq)
                || self.walked.is_some_and(|w| w.takes_hunk(seq, root, i))
                || self.needles.hits(h.insert.as_bytes())
                || self.needles.hits(h.deleted.as_bytes()))
    }

    /// Of a hunk that goes, of a change waiting for a yes or no: whether what it inserted stays
    /// (no character of it marked, no copy of the text in it).
    fn keeps_inserted(
        &self,
        seq: Seq,
        root: &str,
        i: usize,
        h: &super::history::RecordHunk,
    ) -> bool {
        !self.walked.is_some_and(|w| w.takes_inserted(seq, root, i))
            && !self.needles.hits(h.insert.as_bytes())
    }

    /// Whether a structured op of change `seq` goes.
    fn op(&self, seq: Seq, root: &str, o: &super::structured::ElemOpRecord) -> bool {
        !o.redacted
            && (self.changes.has(seq)
                || self.elems.is_some_and(|e| e.has(root, &o.key))
                || [&o.value_before, &o.value_after]
                    .iter()
                    .any(|v| matches!(v, Some(Value::Str(s)) if self.value(s))))
    }

    fn value(&self, s: &str) -> bool {
        self.needles.hits(s.as_bytes()) || self.text.is_some_and(|q| q.takes(s))
    }
}

impl DocStore {
    /// The changes still waiting for a yes or no whose record a purge reaching `reach` would
    /// change, oldest first: a purge's door and its preview
    /// ([`crate::session::Session::purge_preview`]). A waiting change whose replaced side is
    /// already gone, and that the purge would leave as it is, isn't one.
    pub(crate) fn waiting_reached(
        &self,
        id: DocId,
        reach: &Reach<'_>,
    ) -> Result<Vec<Seq>, StoreError> {
        let r = self.begin_read()?;
        let mut pending = Vec::new();
        for kv in r.open_table(APPROVALS)?.range((id, 0)..=(id, u64::MAX))? {
            let (k, v) = kv?;
            if dec_approval(v.value())?.state == ApprovalState::Pending {
                pending.push(k.value().1);
            }
        }
        let t = r.open_table(REVERTS)?;
        let mut out = Vec::new();
        for seq in pending {
            let Some(v) = t.get((id, seq))? else {
                continue;
            };
            let rec = dec_record(v.value())?;
            let text = rec.roots.iter().any(|root| {
                root.hunks.iter().enumerate().any(|(i, h)| {
                    reach.hunk(seq, &root.root, i, h)
                        && (!reach.keeps_inserted(seq, &root.root, i, h)
                            || !(h.replaced_gone || (h.deleted.is_empty() && h.start == h.end)))
                })
            });
            let ops = rec
                .elems
                .iter()
                .any(|root| root.ops.iter().any(|o| reach.op(seq, &root.root, o)));
            if text || ops {
                out.push(seq);
            }
        }
        Ok(out)
    }
}

/// What to purge from one doc.
pub(crate) struct DocPurge<'a> {
    /// The doc's version now: entries up to it are redacted, the snapshot is taken at it.
    pub head: Seq,
    /// The live doc's state, re-encoded (GC on: no deleted content).
    pub state: &'a [u8],
    /// Revert records redacted whole.
    pub changes: Pick,
    /// Versions whose content is redacted whole.
    pub versions: Pick,
    /// A purge by text: the versions' names that hold it go too, and, in what a doc promoted from
    /// tier 0 kept, its versions' names and verb logs. Whole strings are held to the whole text;
    /// the needles' windows are for change records and versions' content.
    pub text: Option<&'a TextQuery>,
    /// Matched in every record not taken whole.
    pub needles: &'a Needles,
    /// The new synced state, when the doc has one.
    pub sync: Option<SyncState>,
    /// The doc's new hash key.
    pub key: [u8; 32],
    /// Participant erasure: `(pid, pseudonym)`.
    pub erase: Option<(&'a str, &'a str)>,
    /// Structured elements whose values are redacted whole everywhere.
    pub elems: Option<ElemPick>,
    /// The roots whose values can name blobs ([`crate::session::Pack::blob_ref_roots`]).
    pub ref_roots: &'static [&'static str],
    /// The blobs the live doc names in them (the re-encoded state, hidden elements included).
    pub live_refs: BTreeSet<BlobId>,
    /// What the walk back by character takes (`session/live/walk.rs`): record hunks, and versions'
    /// texts as they go into the store. `None`: no walk (a structured doc, the whole history).
    pub walked: Option<&'a crate::session::Walked>,
    /// A purge of the whole history of a structured doc: the map keys `(root, key)` its history
    /// names that the live doc holds no more. Their names go from the versions, the change
    /// records and the element rows (`session/live/purge/keys.rs`).
    pub keys_gone: &'a [(String, String)],
    /// A rebuilt doc's provenance: the rows that replace all of its own, `(client, start, end,
    /// root)` (`session/live/purge/keys.rs`). `None`: its rows stay as they are.
    pub prov_rows: Option<&'a [super::history::ProvRowAt]>,
    /// The host's clock: when a blob this purge released lost its last reference.
    pub now: u64,
}

impl DocPurge<'_> {
    /// The rule its records go by ([`Reach`]).
    pub(crate) fn reach(&self) -> Reach<'_> {
        Reach {
            changes: &self.changes,
            walked: self.walked,
            needles: self.needles,
            text: self.text,
            elems: self.elems.as_ref(),
        }
    }
}

/// What a purge did (metadata only: counts and sizes, never content).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeCounts {
    /// Log entries whose update became `redacted {byte length}`.
    pub log_entries: u64,
    /// Versions whose content lost spans (their entries stay), and unreadable ones taken out
    /// whole.
    pub versions: u64,
    /// Versions that can't be read ([`super::VersionInfo::unreadable`]), so they weren't searched:
    /// left as they are. A purge of such a version takes it out whole.
    pub unreadable_versions: u64,
    /// Revert-record hunks blanked.
    pub revert_hunks: u64,
    /// Content bytes taken out of versions and revert records.
    pub bytes: u64,
    /// Structured values redacted whole, in versions and revert records.
    pub values: u64,
    /// Rows where participant erasure replaced the pid.
    pub attributions: u64,
    /// Undo and redo batches cleared (every stack of the doc, spec U19).
    pub undo_batches: u64,
    /// Cached read bases dropped.
    pub read_bases: u64,
    /// Tier 0: blob versions purged, blobs removed, conflict copies removed.
    pub blob_versions: u64,
    pub blobs_removed: u64,
    pub conflict_copies: u64,
    /// Tier 0: approval records of the purged blob versions (on-behalf writes). Reached and
    /// kept: they are metadata (agent, person, state, settler, time) and hold no content
    /// or blob id, like the version's entry that stays.
    pub approvals: u64,
    /// Annotations: comment bodies cleared (an annotation purge, or an erased participant's).
    pub comments: u64,
    /// Of [`PurgeCounts::comments`]: those of a doc that was an any-file doc before, which a purge of
    /// the whole history empties ([`PurgeCounts::plain_file_comments_gone`]).
    pub plain_file_comments: u64,
    /// Annotations: anchors that lost their copy of a node's name or the pack's hint (a
    /// version purge, an annotation purge).
    pub anchors: u64,
    /// Tier 0: verb logs of kept versions that lost an argument or an address to a purge by text
    /// (their versions stay).
    pub verb_logs: u64,
    /// Names of versions that went: at a purge of the whole history every one given, at a purge
    /// by text those that held it, at a person's removal those they gave
    /// ([`crate::session::NotReached::VersionNames`]: the ones nobody is known to have given). Never
    /// the kit's own name for the original ([`super::VersionInfo::kit_name`]). The versions stay,
    /// without the protection from retention their names gave them.
    pub version_names: u64,
    /// Versions whose exact file, kept beside them (a pack that keeps the file's own bytes), went:
    /// with the whole history, with the versions a purge took, and at a person's removal for every
    /// version with a part of theirs ([`PurgeCounts::files_gone`] says it to the owner).
    pub version_files: u64,
    /// A native doc's log rows reached and kept: a native row holds no content (the engine's
    /// records do, rewritten by the engine's own purge), so it is counted, never redacted.
    pub native_log_rows: u64,
    /// The walk's read-back (`session/live/walk.rs`): the rounds in which it still found what the
    /// purge takes, after the first pass; and whether it then took the whole history before now.
    pub read_back_rounds: u64,
    pub went_wider: bool,
    /// Changes whose record lost a piece of text the purge didn't ask for: a piece it asked for
    /// sat in it among other text, and a record's piece goes whole
    /// ([`PurgeCounts::went_whole`] says it to the owner).
    pub whole_changes: u64,
    /// Changes still waiting for a yes or no that the purge reached: what they replaced went,
    /// and their question stays, except a removed person's own, which the removal closed
    /// ([`crate::store::Approval::is_erased`]).
    pub waiting_changes: u64,
    /// A pending engine switch's old copy, dropped first (the switch confirmed, in its own
    /// transaction, before the purge's): its rows and their bytes. An erasure reaches every
    /// copy, and the old engine's rows hold content and authors' names. 0 when none was
    /// pending ([`PurgeCounts::old_copy_dropped`]).
    pub old_copy_rows: u64,
    pub old_copy_bytes: u64,
    /// A purge of the whole history of a structured doc: the names of keys the live doc holds no
    /// more, taken out of versions, change records and element rows (one a place).
    pub keys: u64,
    /// The doc was rebuilt from its live content: its engine state held a deleted key's name.
    /// Everyone with it open reloads it (`crate::session::PurgeOutcome::reloads`).
    pub rebuilt: bool,
}

impl PurgeCounts {
    /// Whether the purge dropped a pending engine switch's old copy first (the switch is then
    /// confirmed: there is nothing to revert).
    pub fn old_copy_dropped(&self) -> bool {
        self.old_copy_rows > 0
    }

    /// [`PurgeCounts::version_files`] for the owner, when there are any.
    pub fn files_gone(&self) -> Option<String> {
        match self.version_files {
            0 => None,
            1 => Some("The exact file of 1 version is gone.".into()),
            n => Some(format!("The exact files of {n} versions are gone.")),
        }
    }

    /// [`PurgeCounts::whole_changes`] for the owner, when there are any.
    pub fn went_whole(&self) -> Option<String> {
        match self.whole_changes {
            0 => None,
            1 => Some(
                "1 change's text went whole because a piece of it couldn't be told apart".into(),
            ),
            n => Some(format!(
                "{n} changes' text went whole because a piece of each couldn't be told apart"
            )),
        }
    }

    /// [`PurgeCounts::plain_file_comments`] for the owner, when there are any.
    pub fn plain_file_comments_gone(&self) -> Option<String> {
        match self.plain_file_comments {
            0 => None,
            1 => Some("1 comment from when this was a plain file is gone.".into()),
            n => Some(format!(
                "{n} comments from when this was a plain file are gone."
            )),
        }
    }
}

/// The plant `native-rows-redacted` (a native build's test plant; never otherwise).
#[cfg(feature = "native")]
fn native_rows_redacted() -> bool {
    super::native::planted(super::native::NativePlant::NativeRowsRedacted)
}

/// Without the native engine: never planted.
#[cfg(not(feature = "native"))]
fn native_rows_redacted() -> bool {
    false
}

/// The plant `native-snapshot-written` (a native build's test plant; never otherwise).
#[cfg(feature = "native")]
fn native_snapshot_written() -> bool {
    super::native::planted(super::native::NativePlant::NativeSnapshotWritten)
}

/// Without the native engine: never planted.
#[cfg(not(feature = "native"))]
fn native_snapshot_written() -> bool {
    false
}

/// Replace `pid` by the pseudonym in `s`; returns whether it did.
fn rename(s: &mut String, erase: Option<(&str, &str)>) -> bool {
    match erase {
        Some((pid, ps)) if s == pid => {
            *s = ps.to_owned();
            true
        }
        _ => false,
    }
}

fn rename_opt(s: &mut Option<String>, erase: Option<(&str, &str)>) -> bool {
    s.as_mut().is_some_and(|s| rename(s, erase))
}

/// Cut the `spans` (in `text`'s own coordinates, sorted, disjoint) out of `text`; add them,
/// in original coordinates, to `red` (this root's earlier redactions, original coordinates,
/// sorted). Returns the new text.
pub(crate) fn cut(
    text: &str,
    spans: &[Range<usize>],
    root: &str,
    red: &mut Vec<Redaction>,
) -> String {
    let mut gaps: Vec<(u64, u64)> = red
        .iter()
        .filter(|r| r.root == root)
        .map(|r| (r.start, r.len))
        .collect();
    gaps.sort_unstable();
    // a position of the cut text in original coordinates: past every gap at or before it
    // (`incl`), or strictly before it (an end)
    let orig = |x: usize, incl: bool| -> u64 {
        let mut o = x as u64;
        for &(s, l) in &gaps {
            if s < o || (incl && s == o) {
                o += l;
            } else {
                break;
            }
        }
        o
    };
    let mut new: Vec<(u64, u64)> = gaps.clone();
    for sp in spans {
        let (s, e) = (orig(sp.start, true), orig(sp.end, false));
        new.push((s, e.saturating_sub(s)));
    }
    new.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (s, l) in new {
        match merged.last_mut() {
            Some((ms, ml)) if s <= *ms + *ml => *ml = (*ml).max(s + l - *ms),
            _ => merged.push((s, l)),
        }
    }
    red.retain(|r| r.root != root);
    red.extend(merged.into_iter().map(|(start, len)| Redaction {
        root: root.to_owned(),
        start,
        len,
    }));
    red.sort_by(|a, b| (&a.root, a.start).cmp(&(&b.root, b.start)));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for sp in spans {
        out.push_str(&text[at..sp.start]);
        at = sp.end;
    }
    out.push_str(&text[at..]);
    out
}

impl DocStore {
    /// Purge doc `id` as `p` says, in one durable transaction (module docs). Also returns the
    /// blobs no record of the doc names any more, with the references each still has.
    pub(crate) fn purge_doc(
        &self,
        id: DocId,
        p: &DocPurge<'_>,
        wa: WriteAs,
    ) -> Result<(PurgeCounts, Vec<PurgedBlob>), StoreError> {
        // a full barrier (grouped commits, `group.rs`)
        let w = self.begin_barrier("purge", wa)?;
        #[cfg(feature = "native")]
        self.end_native_stage(id, super::native_stage::StageEnd::Purged);
        let c = purge_in(&w, &self.threads_live, id, p)?;
        let released = super::blob_refs::recompute_in(&w, id, p.ref_roots, &p.live_refs, p.now)?;
        w.commit()?;
        self.versions_moved(id);
        Ok((c, released))
    }
}

/// The purge's kit rows in `w` (module docs). A native doc's log rows are counted, never
/// redacted, and it gets no state snapshot: its content is the engine's records, which its
/// purge rewrites in the same transaction (`native_purge.rs`).
pub(super) fn purge_in(
    w: &super::Wtx<'_>,
    live: &super::annot::LiveThreads,
    id: DocId,
    p: &DocPurge<'_>,
) -> Result<PurgeCounts, StoreError> {
    let mut c = PurgeCounts::default();
    let er = p.erase;
    let mut meta = {
        let docs = w.open_table(DOCS)?;
        let m = docs.get(id)?.ok_or(StoreError::NoDoc(id))?;
        dec_meta(m.value())?
    };
    // another engine's doc: its rows aren't all this build's to reach (v0.10.1)
    let engine = EntryEngine::of(&meta)?;
    // the log: metadata only from here on
    {
        let mut t = w.open_table(UPDATES)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, p.head))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let (mut e, red) = dec_entry_full(&b)?;
            // every entry is of the doc's engine (as at load)
            engine.check(&e.body)?;
            let native = matches!(e.body, EntryBody::Native(_));
            // a native row holds no content: counted and kept as it is
            let counted = native && !native_rows_redacted();
            let mut changed = !counted && red.is_none();
            if counted {
                c.native_log_rows += 1;
            } else if changed {
                c.log_entries += 1;
            }
            let n = (!native).then(|| red.unwrap_or(e.body.yrs_len()));
            if rename(&mut e.author, er) | rename_opt(&mut e.on_behalf_of, er) {
                c.attributions += 1;
                changed = true;
            }
            if changed {
                t.insert((id, seq), enc_entry_as(&e, n).as_slice())?;
            }
        }
    }
    if engine != EntryEngine::Native || native_snapshot_written() {
        w.open_table(SNAPSHOTS)?
            .insert(id, enc_snapshot(p.head, p.state).as_slice())?;
    }
    // versions
    {
        // who named which, read before the list of people takes the pseudonym
        let namers = match er.filter(|_| !version_authors::names_kept()) {
            Some(_) => Some(Namers::read(w, id)?),
            None => None,
        };
        let mut nameless = Vec::new();
        super::history::versions_written(id, false);
        let mut t = w.open_table(VERSIONS)?;
        let rows: Vec<(u64, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (k, (vid, b)) in rows.into_iter().enumerate() {
            let first = k == 0;
            let whole = p.versions.has(vid);
            let (mut v, mut red) = match dec_version_full(&b) {
                Ok(v) => v,
                // it can't be searched: taken out whole, or left and counted
                Err(_) if whole => {
                    t.remove((id, vid))?;
                    version_authors::drop_in(w, id, &[vid])?;
                    super::version_index::remove_in(w, id, vid);
                    c.versions += 1;
                    continue;
                }
                Err(_) => {
                    c.unreadable_versions += 1;
                    continue;
                }
            };
            let mut cut_any = false;
            for (root, val) in &mut v.content {
                let text = match val {
                    Neutral::Text(text) => text,
                    Neutral::List(items) => {
                        for (k, x) in items.iter_mut() {
                            cut_any |=
                                redact_value(p, whole, root, k.as_str(), x, &mut red, &mut c);
                        }
                        continue;
                    }
                    Neutral::Map(m) => {
                        for (k, x) in m.iter_mut() {
                            cut_any |= redact_value(p, whole, root, k, x, &mut red, &mut c);
                        }
                        // a key the live doc holds no more goes, with its redaction's name
                        let gone = |k: &str| super::purge_keys::gone(p.keys_gone, root.as_str(), k);
                        let n = m.len();
                        m.retain(|k, _| !gone(k.as_str()));
                        red.retain(|x| {
                            !x.root
                                .strip_prefix(root.as_str())
                                .and_then(|r| r.strip_prefix('/'))
                                .is_some_and(&gone)
                        });
                        if m.len() < n {
                            c.keys += 1;
                            cut_any = true;
                        }
                        continue;
                    }
                };
                // the walk's cut first: what it found, by character, of this root
                if !whole {
                    if let Some((t, r)) = p.walked.and_then(|w| w.version_root(vid, root)) {
                        c.bytes += text.len().saturating_sub(t.len()) as u64;
                        cut_any |= *t != *text;
                        *text = t.clone();
                        red.retain(|x| x.root != *root);
                        red.extend(r.iter().filter(|x| x.root == *root).cloned());
                        red.sort_by(|a, b| (&a.root, a.start).cmp(&(&b.root, b.start)));
                    }
                }
                if whole {
                    if !text.is_empty() {
                        c.bytes += text.len() as u64;
                        let all: Vec<Range<usize>> = std::iter::once(0..text.len()).collect();
                        *text = cut(text, &all, root, &mut red);
                        cut_any = true;
                    }
                    continue;
                }
                // what the search finds, until it finds nothing: a cut joins what was on either
                // side of it, and the two can make a window of a needle again. The plant: one cut
                loop {
                    let spans = p.needles.text_spans(text);
                    if spans.is_empty() {
                        break;
                    }
                    c.bytes += spans.iter().map(|s| (s.end - s.start) as u64).sum::<u64>();
                    *text = cut(text, &spans, root, &mut red);
                    cut_any = true;
                    if crate::beta_plant::planted("purge-cuts-once") {
                        break;
                    }
                }
            }
            let mut renamed = false;
            for a in &mut v.authors {
                renamed |= rename(a, er);
            }
            if renamed {
                // two authors may now be one pseudonym: keep the list a set
                let mut seen = HashSet::new();
                v.authors.retain(|a| seen.insert(a.clone()));
                c.attributions += 1;
            }
            if cut_any {
                c.versions += 1;
            }
            // a version the purge left holding nothing keeps no settings of its file type either
            let emptied = (whole || cut_any)
                && v.codec.is_some()
                && holds_nothing(&v.content)
                && !crate::beta_plant::planted("emptied-versions-keep-settings");
            if emptied {
                v.codec = None;
            }
            // the kit's own name for the original says nothing of the text: it stays
            let kits = first
                && v.reason == super::VersionReason::Import
                && v.name.as_deref() == Some(super::ORIGINAL_NAME)
                && !crate::beta_plant::planted("purge-takes-the-kits-name");
            // a name that holds the text, and one the removed person gave (they typed it)
            let held = p.text.filter(|_| !kits && !super::purge_text::names_kept());
            let held = held.is_some_and(|q| v.name.as_deref().is_some_and(|n| q.takes(n)));
            let theirs = match (er, &namers) {
                (Some((pid, _)), Some(n)) => n.of_version(vid, &v) == Some(pid),
                _ => false,
            };
            // a purge of the whole history takes every name given to a version
            let given = history_names(p) && !kits && v.name.is_some();
            let unnamed = held || theirs || given;
            if unnamed {
                v.name = None;
                c.version_names += 1;
                nameless.push(vid);
            }
            if cut_any || renamed || unnamed || emptied {
                t.insert((id, vid), enc_version_redacted(&v, &red).as_slice())?;
            }
            // its index entry says a purge cut spans from it (`version_index.rs`)
            if cut_any {
                super::version_index::redacted_in(w, id, vid);
            }
        }
        drop(t);
        version_authors::forget_namers(w, id, &nameless)?;
    }
    // revert records, their index sizes and the doc's totals
    {
        let pending: HashSet<Seq> = {
            let t = w.open_table(APPROVALS)?;
            let mut s = HashSet::new();
            for kv in t.range((id, 0)..=(id, u64::MAX))? {
                let (k, v) = kv?;
                if dec_approval(v.value())?.state == ApprovalState::Pending {
                    s.insert(k.value().1);
                }
            }
            s
        };
        let mut rt = w.open_table(REVERTS)?;
        let mut it = w.open_table(REVERT_INDEX)?;
        let mut st = w.open_table(REVERT_STATS)?;
        let mut stats = stats_in(&st, id)?;
        let rows: Vec<(Seq, Vec<u8>)> = rt
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        let reach = p.reach();
        let mut for_a_piece: HashSet<Seq> = HashSet::new();
        for (seq, b) in rows {
            let mut rec = dec_record(&b)?;
            let whole = p.changes.has(seq);
            // the plant: a waiting change's record goes whole, as any other
            let waiting =
                pending.contains(&seq) && !crate::beta_plant::planted("purge-takes-waiting-whole");
            let mut changed = false;
            for r in rec.roots.iter_mut() {
                for (i, h) in r.hunks.iter_mut().enumerate() {
                    if h.redacted {
                        continue;
                    }
                    if !reach.hunk(seq, &r.root, i, h) {
                        continue;
                    }
                    // a change still waiting for a yes or no is a wish for the present: what it
                    // inserted stays (the question with it), unless the purge marks a character of
                    // it or it holds a copy of the text; what it replaced goes
                    let keeps = waiting && reach.keeps_inserted(seq, &r.root, i, h);
                    if keeps {
                        if h.replaced_gone || (h.deleted.is_empty() && h.start == h.end) {
                            continue;
                        }
                        c.bytes += h.deleted.len() as u64;
                        c.revert_hunks += 1;
                        if p.walked
                            .is_some_and(|w| w.replaced_for_a_piece(seq, &r.root, i))
                        {
                            for_a_piece.insert(seq);
                        }
                        h.deleted.clear();
                        if let Some(x) = h.roots.as_mut() {
                            x.deleted.clear();
                        }
                        h.replaced_gone = true;
                        changed = true;
                        continue;
                    }
                    c.bytes += (h.insert.len() + h.deleted.len()) as u64;
                    c.revert_hunks += 1;
                    if !whole
                        && p.walked
                            .is_some_and(|w| w.takes_hunk_for_a_piece(seq, &r.root, i))
                    {
                        for_a_piece.insert(seq);
                    }
                    h.insert.clear();
                    h.deleted.clear();
                    h.redacted = true;
                    h.replaced_gone = false;
                    changed = true;
                }
            }
            for root in rec.elems.iter_mut() {
                for o in root.ops.iter_mut() {
                    // a key the live doc holds no more: its name goes, the op stays (redacted
                    // with the whole history: a revert or undo over it is erased)
                    if !root.list && super::purge_keys::gone(p.keys_gone, &root.root, &o.key) {
                        o.key.clear();
                        c.keys += 1;
                        changed = true;
                    }
                    if o.redacted {
                        continue;
                    }
                    if !reach.op(seq, &root.root, o) {
                        continue;
                    }
                    for v in [&mut o.value_before, &mut o.value_after] {
                        if let Some(Value::Str(s)) = v {
                            c.bytes += s.len() as u64;
                            s.clear();
                        }
                    }
                    o.redacted = true;
                    c.values += 1;
                    changed = true;
                }
            }
            if rename(&mut rec.author, er) | rename_opt(&mut rec.on_behalf_of, er) {
                c.attributions += 1;
                changed = true;
            }
            if !changed {
                continue;
            }
            let nb = enc_record(&rec)?;
            let (old, new) = (b.len() as u64, nb.len() as u64);
            rt.insert((id, seq), nb.as_slice())?;
            let at = it
                .get((id, seq))?
                .map(|v| dec_pair(v.value()))
                .transpose()?
                .map_or(rec.at_ms, |x| x.0);
            it.insert((id, seq), enc_pair(at, new).as_slice())?;
            stats.bytes = stats.bytes.saturating_sub(old) + new;
            if pending.contains(&seq) {
                stats.pending_bytes = stats.pending_bytes.saturating_sub(old) + new;
            }
        }
        st.insert(id, enc_stats(&stats).as_slice())?;
        c.whole_changes = for_a_piece.len() as u64;
    }
    redact_authored(w, id, p)?;
    c.keys += super::purge_keys::forget_rows(w, id, p.keys_gone)?;
    if let Some(rows) = p.prov_rows {
        super::history::replace_provenance(w, id, rows)?;
    }
    if let Some((pid, ps)) = er {
        // the turns of the erased participant's changes (and of those made on their behalf)
        // go: a turn links changes into one agent run. Their verbs go with them, on the same
        // terms. Found before the summaries are renamed
        let theirs = super::turns::changes_of(w, id, pid)?;
        super::turns::erase_in(w, super::turns::CHANGE_TURNS, id, &theirs)?;
        super::turns::remove_in(w, super::verbs::CHANGE_VERBS, id, &theirs)?;
        c.attributions += rename_rows(w, id, er, p.now)?;
        // the live log of an earlier demotion (a doc demoted, then promoted again)
        c.attributions += super::demoted::erase_in(w, id, pid, ps)?;
        // the names they gave the any-file versions the doc kept, then the one row that names them
        if !version_authors::names_kept() {
            c.version_names += version_authors::forget_blob_names(w, id, pid)?;
        }
        version_authors::rename_in(w, id, pid, ps)?;
        // the any-file versions a promotion kept, and their approvals, as a blob doc's own
        // erasure renames them (one that doesn't read is counted after the commit:
        // `NotReached::Tier0History`)
        if !crate::beta_plant::planted("removal-keeps-kept-version-authors") {
            c.attributions += super::annot::erase_blob_rows_in(w, id, pid, ps, true)?;
        }
    }
    // comment threads a promoted doc kept from tier 0 (v0.9.2 keeps the doc id): bodies and
    // anchor copies the needles match, the erasure, and a whole-history purge's anchor copies
    {
        // a comment is a string of its own: held to the whole text, or to a whole changed piece
        let hits = |s: &str| match p.text {
            Some(q) => q.takes(s),
            None => p.needles.holds_whole(s.as_bytes()),
        };
        let a = super::annot::text_doc_purge(w, live, id, &hits, er, p.versions == Pick::All)?;
        c.comments += a.comments;
        c.plain_file_comments += a.plain_file_comments;
        c.anchors += a.anchors;
        c.attributions += a.attributions;
    }
    if let Some(q) = p.text {
        c.version_names += super::purge_text::forget_names(w, id, q, true)?;
        let hits = |s: &str| q.takes(s);
        let goes = |k: &crate::index::NodeKey, _: Option<super::VersionId>| {
            !k.is_minted() && super::annot::address_hits(k, &hits)
        };
        c.verb_logs += super::verb_logs::forget_text(w, id, q, &goes)?;
    }
    // and the names of the any-file versions a doc promoted from tier 0 kept
    if history_names(p) {
        c.version_names += super::purge_text::forget_every_name(w, id)?;
    }
    // the sync table
    {
        let mut t = w.open_table(SYNC)?;
        t.remove((id, PENDING))?;
        match &p.sync {
            Some(s) => {
                t.insert((id, SYNCED), enc_sync(s).as_slice())?;
            }
            None => {
                t.remove((id, SYNCED))?;
            }
        }
    }
    meta.synced_hash = p
        .sync
        .as_ref()
        .map(|s| s.hash.clone())
        .filter(|h| !h.is_empty());
    if let Some(s) = &p.sync {
        meta.synced_seq = s.seq;
    }
    w.open_table(DOCS)?.insert(id, enc_meta(&meta).as_slice())?;
    w.open_table(DOC_KEYS)?
        .insert(id, enc_doc_key(&p.key).as_slice())?;
    Ok(c)
}

/// Redact one structured value of a version whole if `whole` (the version is targeted), its
/// element is picked, or a needle matches it: emptied, with its [`value_redaction`] (unless
/// an earlier purge already redacted it). Returns whether it did.
fn redact_value(
    p: &DocPurge<'_>,
    whole: bool,
    root: &str,
    key: &str,
    x: &mut Value,
    red: &mut Vec<Redaction>,
    c: &mut PurgeCounts,
) -> bool {
    let Value::Str(s) = x else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    let hit = whole || p.elems.as_ref().is_some_and(|e| e.has(root, key)) || value_hit(p, s);
    if !hit {
        return false;
    }
    let r = value_redaction(root, key, s.len());
    if !red.iter().any(|x| x.root == r.root) {
        red.push(r);
        red.sort_by(|a, b| (&a.root, a.start).cmp(&(&b.root, b.start)));
    }
    c.bytes += s.len() as u64;
    c.values += 1;
    s.clear();
    true
}

/// The authored hunks (v0.9.7) of the doc's changes that keep a row of them, after their records
/// were redacted above. A row is **removed** when an insert of it can't stay as it is: its change is
/// taken whole, a needle matches it, or no unredacted hunk of its record holds it, so what else it
/// holds isn't known. Then the change is told by its record's own hunks, which give the same text,
/// blanked by their own rule where the purge reached them. Never blanked in place: a text written
/// whole is told by its words, which reach past its record's hunks, so most such rows are in the
/// third case whatever was purged, and a blanked insert beside a whole record told every later
/// reader that the word was gone. A row whose record is gone (never expected: they leave the window
/// together) is deleted.
fn redact_authored(w: &WriteTransaction, id: DocId, p: &DocPurge<'_>) -> Result<(), StoreError> {
    let Some(mut at) = super::history::authored_table(w)? else {
        return Ok(()); // no widened change ever: nothing to remove (the table stays absent)
    };
    let rt = w.open_table(REVERTS)?;
    let rows: Vec<(Seq, Vec<u8>)> = at
        .range((id, 0)..=(id, u64::MAX))?
        .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
        .collect::<Result<_, _>>()?;
    for (seq, b) in rows {
        let Some(rec) = rt
            .get((id, seq))?
            .map(|v| dec_record(v.value()))
            .transpose()?
        else {
            at.remove((id, seq))?;
            continue;
        };
        let whole = p.changes.has(seq);
        let goes = |root: &str, h: &Hunk| {
            !h.insert.is_empty()
                && (whole
                    || p.needles.hits(h.insert.as_bytes())
                    || !kept_by(&rec, root, h.start as u64, h.end as u64))
        };
        let mut roots = dec_authored(&b)?;
        if !roots.iter().any(|(r, hs)| hs.iter().any(|h| goes(r, h)))
            || crate::beta_plant::planted("told-words-kept")
        {
            continue;
        }
        if crate::beta_plant::planted("told-words-blanked") {
            for (root, hunks) in &mut roots {
                for h in hunks.iter_mut() {
                    if goes(root, h) {
                        h.insert.clear();
                    }
                }
            }
            at.insert((id, seq), enc_authored(&roots).as_slice())?;
            continue;
        }
        at.remove((id, seq))?;
    }
    Ok(())
}

/// Whether an unredacted hunk of `rec`'s root `root` holds `start..end`.
pub(super) fn kept_by(rec: &RevertRecord, root: &str, start: u64, end: u64) -> bool {
    rec.roots
        .iter()
        .filter(|r| r.root == root)
        .flat_map(|r| &r.hunks)
        .any(|h| !h.redacted && h.start <= start && end <= h.end)
}

/// Participant erasure in the tables without content: change summaries, approvals and the
/// client table. Returns the rows changed.
fn rename_rows(
    w: &WriteTransaction,
    id: DocId,
    er: Option<(&str, &str)>,
    now: u64,
) -> Result<u64, StoreError> {
    let mut n = 0;
    {
        let mut t = w.open_table(CHANGES)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let (mut info, shape) = dec_change(seq, &b, true)?;
            if rename(&mut info.author, er) | rename_opt(&mut info.on_behalf_of, er) {
                t.insert((id, seq), enc_change(&info, &shape).as_slice())?;
                n += 1;
            }
        }
    }
    {
        let mut t = w.open_table(APPROVALS)?;
        let rows: Vec<(Seq, Vec<u8>)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_vec())))
            .collect::<Result<_, _>>()?;
        for (seq, b) in rows {
            let mut a = dec_approval(&b)?;
            // a waiting change of the person removed (theirs as the agent, or made for them) is
            // closed: settled by the kit's erasure, never left open with nobody to answer it
            let theirs = er.is_some_and(|(pid, _)| a.author == pid || a.on_behalf_of == pid);
            let closed = theirs
                && a.state == ApprovalState::Pending
                && !crate::beta_plant::planted("erasure-leaves-their-waiting-open");
            if closed {
                a = a.settled(ApprovalState::Declined, super::ERASURE_PID, now);
            }
            if closed
                | rename(&mut a.author, er)
                | rename(&mut a.on_behalf_of, er)
                | rename_opt(&mut a.by, er)
            {
                t.insert((id, seq), enc_approval(&a).as_slice())?;
                n += 1;
                if closed {
                    super::history::settle_pending(w, id, seq)?;
                }
            }
        }
    }
    {
        let mut t = w.open_table(CLIENTS)?;
        let rows: Vec<(u64, String)> = t
            .range((id, 0)..=(id, u64::MAX))?
            .map(|kv| kv.map(|(k, v)| (k.value().1, v.value().to_owned())))
            .collect::<Result<_, _>>()?;
        for (client, mut pid) in rows {
            if rename(&mut pid, er) {
                t.insert((id, client), pid.as_str())?;
                n += 1;
            }
        }
    }
    Ok(n)
}

/// Whether a version's content holds nothing: every text empty, every value empty (a list's keys
/// are identities, not content).
fn holds_nothing(content: &[(String, Neutral)]) -> bool {
    fn empty(x: &Value) -> bool {
        match x {
            Value::Str(s) => s.is_empty(),
            Value::Null => true,
        }
    }
    content.iter().all(|(_, n)| match n {
        Neutral::Text(t) => t.is_empty(),
        Neutral::List(items) => items.iter().all(|(_, x)| empty(x)),
        Neutral::Map(m) => m.values().all(empty),
    })
}

/// Whether `p` takes every name given to a version, the kit's own for the original aside: a purge of
/// the whole history (every version taken whole) does. The versions stay.
fn history_names(p: &DocPurge<'_>) -> bool {
    p.versions == Pick::All && !crate::beta_plant::planted("history-keeps-names")
}

/// Whether a structured value holds what a purge takes: by the needles' windows, or, a purge by
/// text, by its rule ([`TextQuery::takes`]: a short text as a word of its own).
fn value_hit(p: &DocPurge<'_>, s: &str) -> bool {
    p.needles.hits(s.as_bytes()) || p.text.is_some_and(|q| q.takes(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // one span each
    fn cut_keeps_original_coordinates_across_purges() {
        let mut red = Vec::new();
        let t0 = "aaaSECRETbbbOTHERccc";
        // first purge: SECRET (3..9)
        let t1 = cut(t0, &[3..9], "r", &mut red);
        assert_eq!(t1, "aaabbbOTHERccc");
        assert_eq!((red[0].start, red[0].len), (3, 6));
        // second purge: OTHER, at 6..11 in the cut text, 12..17 originally
        let t2 = cut(&t1, &[6..11], "r", &mut red);
        assert_eq!(t2, "aaabbbccc");
        assert_eq!(
            red.iter().map(|r| (r.start, r.len)).collect::<Vec<_>>(),
            vec![(3, 6), (12, 5)]
        );
        // a span across an earlier gap merges with it
        let t3 = cut(&t2, &[2..4], "r", &mut red);
        assert_eq!(t3, "aabbccc");
        assert_eq!(
            red.iter().map(|r| (r.start, r.len)).collect::<Vec<_>>(),
            vec![(2, 8), (12, 5)]
        );
    }
}
