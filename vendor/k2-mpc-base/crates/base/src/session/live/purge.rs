//! Erasure on a live text doc (undo spec U19, U20):
//! [`Session::purge`]. A child of `live`, so it works on the session's own state.
//!
//! **Purge removes history, not live text.** What the doc says now stays; every other copy
//! the kit holds goes. To take text out of the doc too, edit it out first, then purge (or
//! pass [`PurgeRequest::and_remove`] with a text scope: the session deletes every live
//! copy as an ordinary change by the owner, then purges, under one lock).
//!
//! **Structured docs** (grids, CSV seam design §7.4): content is values (cells,
//! hidden cells of deleted rows and columns, column names, any map or list value). Purge
//! reaches them in typed versions, revert records (version 3), the log, the snapshot, the
//! sync replica and the file, and redacts a value **whole** (a register has no sub-value
//! identity). Overwritten values are gone from the re-encoded state (GC on).
//! [`PurgeScope::Cell`] and [`PurgeScope::Row`] target a table's elements;
//! [`PurgeScope::Text`] matches every value, live or hidden, in every version and record;
//! `and_remove` sets each live or hidden value holding the text to that value without it.

use super::*;
use crate::elem::{Key, KeyedRoot, KeyedState, ListOp, MapOp, Value};
use crate::store::{
    fresh_key, DocPurge, ElemPick, Needles, Pick, PurgeCounts, Reach, RevertRecord, RewriteReport,
    TextQuery, VersionId,
};
use crate::table;

mod keys;

/// What a purge targets ([`PurgeRequest`]).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PurgeScope {
    /// The whole history before now: every change's content, every version's content, the
    /// log, snapshots, caches, undo stacks and the sync replica. Only the live text stays.
    History,
    /// The changes at log positions `from..=to`: their revert records whole, and every other
    /// copy of the text they inserted or deleted (8-byte windows of it) in versions and other
    /// changes' records. A piece shorter than 8 bytes is redacted in its own record only.
    Changes { from: Seq, to: Seq },
    /// Versions `from..=to` (ids): their content whole (entries and names stay), and the
    /// changes between them as [`PurgeScope::Changes`].
    Versions { from: VersionId, to: VersionId },
    /// A text the owner names (`purge --text`, read from stdin): wherever it stood, in whatever
    /// pieces it was written, in every version and change record. Nothing about it is kept after.
    /// A short one is taken as a word of its own; one letter is refused
    /// ([`SessionError::TextTooShort`], `MPC-E178`, exit 2).
    Text(String),
    /// Participant erasure: replace `pid` by `pseudonym` in attribution (log,
    /// changes, revert records, approvals, versions' authors, the client table), keeping
    /// counts, and purge the content of every change they authored, as
    /// [`PurgeScope::Changes`]. Present connections of `pid` are removed.
    Participant { pid: String, pseudonym: String },
    /// A table's cell (`purge --cell R,C`): every value it ever held, redacted whole in
    /// every version and change record, and every other copy of those values (8-byte
    /// windows) as [`PurgeScope::Changes`] finds them. Its live value stays.
    Cell { row: Key, col: Key },
    /// A table's row (`purge --row R`): as [`PurgeScope::Cell`] for every cell keyed by
    /// it, under any column, at any time.
    Row { row: Key },
}

/// Never prints the text of [`PurgeScope::Text`].
impl std::fmt::Debug for PurgeScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::History => f.write_str("History"),
            Self::Changes { from, to } => write!(f, "Changes {{ from: {from}, to: {to} }}"),
            Self::Versions { from, to } => write!(f, "Versions {{ from: {from}, to: {to} }}"),
            Self::Text(t) => write!(f, "Text(<{} bytes>)", t.len()),
            Self::Participant { pseudonym, .. } => {
                write!(
                    f,
                    "Participant {{ pid: <erased>, pseudonym: {pseudonym:?} }}"
                )
            }
            Self::Cell { row, col } => write!(f, "Cell {{ row: {row}, col: {col} }}"),
            Self::Row { row } => write!(f, "Row {{ row: {row} }}"),
        }
    }
}

/// [`Session::purge`]'s request.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeRequest {
    pub scope: PurgeScope,
    /// With [`PurgeScope::Text`] only: first delete every live copy of the text (an ordinary
    /// change by the purging owner, which needs edit too), then purge.
    pub and_remove: bool,
    /// What [`Session::purge_preview`] gave: the purge goes ahead only if what it would meet is
    /// still what the preview showed ([`SessionError::PurgeLookAgain`] otherwise, nothing
    /// deleted). `None`: no comparison, as before previews.
    pub token: Option<PurgeToken>,
    /// The owner chose to go ahead while changes still wait for a yes or no: what they replaced
    /// goes ([`SessionError::PurgeWaiting`] without it, nothing deleted).
    pub even_if_waiting: bool,
}

impl PurgeRequest {
    pub fn new(scope: PurgeScope) -> Self {
        Self {
            scope,
            and_remove: false,
            token: None,
            even_if_waiting: false,
        }
    }

    /// `purge --and-remove`.
    pub fn and_remove(self) -> Self {
        Self {
            and_remove: true,
            ..self
        }
    }

    /// The preview's token ([`PurgePreview::token`]).
    pub fn with_token(self, token: PurgeToken) -> Self {
        Self {
            token: Some(token),
            ..self
        }
    }

    /// Go ahead while changes still wait for a yes or no (the owner's "Delete the history
    /// anyway"; a host's flag, `--even-if-waiting`).
    pub fn even_if_waiting(self) -> Self {
        Self {
            even_if_waiting: true,
            ..self
        }
    }
}

/// One place where the text a purge looks for still stands in the document, split by later edits
/// ([`NotReached::SplitInDocument`]): its root and the byte spans of its characters in the live
/// text, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SplitCopy {
    pub root: String,
    pub spans: Vec<std::ops::Range<usize>>,
}

/// What [`Session::purge_preview`] shows before anything is deleted. It changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgePreview {
    /// The changes still waiting for a yes or no that the purge would reach, oldest first: what
    /// they replaced would go, and the question stays.
    pub waiting: Vec<Seq>,
    /// Pass it back with [`PurgeRequest::with_token`]: the purge then stops, with nothing deleted,
    /// if what it would meet changed since (the request, or the set of waiting changes).
    pub token: PurgeToken,
    /// Where the text still stands in the document, split by later edits: a purge leaves them
    /// ([`NotReached::SplitInDocument`]). Edit them out first.
    pub split: Vec<SplitCopy>,
}

impl PurgePreview {
    /// Test builds only: a preview with these waiting changes and token text.
    #[cfg(test)]
    pub(crate) fn for_tests(waiting: Vec<Seq>, token: &str) -> Self {
        Self {
            waiting,
            token: PurgeToken(token.to_owned()),
            split: Vec::new(),
        }
    }

    /// The owner's sentence about the waiting changes, word for word; `None` when there are none.
    pub fn waiting_line(&self) -> Option<String> {
        match self.waiting.len() {
            0 => None,
            1 => Some(
                "1 change is still waiting for a yes or no. Decide it first if you may want the \
                 old text back."
                    .to_owned(),
            ),
            n => Some(format!(
                "{n} changes are still waiting for a yes or no. Decide them first if you may \
                 want the old text back."
            )),
        }
    }
}

/// A preview's fingerprint ([`PurgePreview::token`]): keyed with the doc's own key, so it says
/// nothing of the request; a purge replaces that key, so no token fits after one. A host keeps
/// it as text ([`PurgeToken::as_str`], [`PurgeToken::from_text`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PurgeToken(String);

impl PurgeToken {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A token a host kept as text.
    pub fn from_text(text: impl Into<String>) -> Self {
        Self(text.into())
    }
}

/// What one run of the purge's steps gave: a preview stops at the door.
enum Ran {
    Done(Box<PurgeOutcome>),
    Looked(PurgePreview),
}

/// The bytes a token covers of a request: its scope (each part with its length), `and_remove`,
/// and the set of waiting changes it would reach.
fn token_bytes(req: &PurgeRequest, waiting: &[Seq]) -> Vec<u8> {
    let mut b: Vec<u8> = b"k2mpc purge preview 1\0".to_vec();
    let mut part = |x: &[u8]| {
        b.extend_from_slice(&(x.len() as u64).to_le_bytes());
        b.extend_from_slice(x);
    };
    match &req.scope {
        PurgeScope::History => part(b"history"),
        PurgeScope::Changes { from, to } => {
            part(b"changes");
            part(&from.to_le_bytes());
            part(&to.to_le_bytes());
        }
        PurgeScope::Versions { from, to } => {
            part(b"versions");
            part(&from.to_le_bytes());
            part(&to.to_le_bytes());
        }
        PurgeScope::Text(t) => {
            part(b"text");
            part(t.as_bytes());
        }
        PurgeScope::Participant { pid, pseudonym } => {
            part(b"participant");
            part(pid.as_bytes());
            part(pseudonym.as_bytes());
        }
        PurgeScope::Cell { row, col } => {
            part(b"cell");
            part(row.to_string().as_bytes());
            part(col.to_string().as_bytes());
        }
        PurgeScope::Row { row } => {
            part(b"row");
            part(row.to_string().as_bytes());
        }
    }
    part(&[u8::from(req.and_remove)]);
    let mut set = waiting.to_vec();
    set.sort_unstable();
    set.dedup();
    // the plant: the token covers how many wait, not which
    if crate::beta_plant::planted("purge-token-by-count") {
        part(&(set.len() as u64).to_le_bytes());
    } else {
        for s in set {
            part(&s.to_le_bytes());
        }
    }
    b
}

/// A place purge does not reach. Every purge returns the standing list
/// ([`NotReached::ALWAYS`]) plus what applies to this one; the host prints it with
/// [`NotReached::describe`] and tells the owner to **rotate the secret**.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotReached {
    /// The doc's file wasn't rewritten (missing, declined, unwritable, not attached to this
    /// session, or the pack couldn't render the doc): it, and the sync replica of it the kit
    /// keeps (and, for a pack that keeps one, its carrier: the file's bytes as last written),
    /// still hold its text as last written. Attach and flush the file, then purge again.
    File,
    /// This many targeted changes had already left the revert window: the text they changed
    /// is unknown, so copies of it elsewhere couldn't be found. Purge by text, or the whole
    /// history.
    ChangesOutsideWindow(u64),
    /// Rewriting the store file failed: freed pages of it may still hold purged bytes. Run
    /// [`crate::store::DocStore::rewrite_file`].
    StoreFile,
    /// This many purged blobs are still referenced elsewhere (another version or doc with the
    /// same bytes, another doc whose values name them, or a pack's retain): their bytes stay.
    SharedBlobs(u64),
    /// This many blobs a purge released have no reference left, but this session has no blob
    /// store to remove them with: their bytes stay until [`crate::blob::BlobStore::gc`] takes
    /// them, past its grace. Counted here too: blobs a purge couldn't remove after its commit,
    /// and the segment files of chunked versions its removal list couldn't delete then (the list
    /// keeps them: the next open, or `gc`, deletes them).
    LeftForBlobGc(u64),
    /// Tier 0: this many recorded conflict copies didn't match purged content (edited since,
    /// or holding the current content) and were left.
    ConflictCopies(u64),
    /// A doc promoted from tier 0 (v0.9.2): this many tier-0 versions it kept (content that
    /// didn't read as text) were not searched. Only [`PurgeScope::History`] reaches them, or
    /// [`Session::purge_tier0`]; also reported by a `History` purge whose released blobs
    /// couldn't be removed (no blob store): they go with the blob store's GC. Counted here too,
    /// by every scope: a tier-0 version whose record can't be read, and the versions of a
    /// tier-0 purge that couldn't finish (0: the tier-0 history couldn't be listed at all).
    Tier0History(u64),
    /// Tier 0, a purge by text: this many versions hold the text in their content and are still
    /// there, the current one among them. Edit it out of the current one; purge the others whole
    /// ([`crate::session::PurgeText::whole_versions`]), or the whole history.
    VersionsHoldingText(u64),
    /// Tier 0, a purge by text: this many versions couldn't be searched, or not all of them (a
    /// compressed file no reading was given for): they may hold the text. A purge of the whole
    /// history reaches them.
    VersionsNotSearched(u64),
    /// A person's removal: this many versions keep a name nobody is known to have given (it was
    /// given before the kit kept who did). A name the person is known to have given is gone, one
    /// somebody else gave stays and isn't counted.
    VersionNames(u64),
    /// This many versions the history couldn't line up character by character (older than what it
    /// keeps of its changes, or stored otherwise): they were searched for whole copies only. A
    /// purge of the whole history, or of these versions, reaches them.
    VersionsUnchecked(u64),
    /// A person's removal: this many versions the store can't say who wrote (no row of their authors):
    /// searched for what the person wrote, never taken as clean.
    VersionsNotCheckedByAuthor(u64),
    /// A purge by text: the text still stands in the document in this many places, split by later
    /// edits (a line break typed inside it, say). `--and-remove` takes only whole copies, and
    /// erasing the history can't change what the document holds now: edit them out, then purge
    /// again. Where they are: [`PurgeOutcome::split`].
    SplitInDocument(u64),
    /// Git history, if the file was ever committed.
    GitHistory,
    /// Agent transcripts and terminal scrollback.
    Transcripts,
    /// Spotlight's (or another indexer's) index.
    SearchIndex,
    /// APFS snapshots, Time Machine and other OS-level backups.
    OsSnapshots,
    /// Synced-folder history (iCloud Drive, Dropbox...).
    SyncedFolders,
    /// K2 backups made before the purge.
    BackupsBeforePurge,
    /// Clients and devices that haven't reconnected since.
    OfflineClients,
    /// Other apps that read the file, and sent notifications.
    OtherApps,
    /// The host's own rows in the store (`host_*`): the kit never reads them.
    HostRows,
    /// Disk blocks of the old store file, released to the file system, not overwritten.
    FreedDiskBlocks,
    /// Annotations: the notifications the host sent about the comments (their copies are the
    /// host's).
    SentNotifications,
    /// This many saved versions can't be read, so the purge couldn't search them for what it
    /// erases ([`PurgeOutcome::unreadable`] names them). A purge of such a version
    /// ([`PurgeScope::Versions`], from it to itself) takes it out whole, without reading it.
    UnreadableVersions(u64),
    /// A person's removal, on a doc that lost which earlier text a restored one was
    /// ([`crate::session::AuditEvent::Rebuilt`], `provenance`): text of theirs that somebody else
    /// put back is shown as that one's, so who looks for theirs by its writer doesn't find it.
    LostProvenance,
    /// This many documents set aside are older copies of this file's
    /// ([`crate::session::SessionManager::docs_aside_under`]): their history is a history of its
    /// own, which no purge and no removal of a person searches. Deleting them is what erases it, all
    /// at once with [`crate::session::SessionManager::delete_aside_of`].
    SetAside(u64),
}

/// What every purge of the doc at `key` adds last: the docs set aside that were there before, and
/// the standing list.
pub(crate) fn always(store: &DocStore, key: &DocKey, not_reached: &mut Vec<NotReached>) {
    match store.aside_from(key) {
        Ok(0) | Err(_) => {}
        Ok(n) => not_reached.push(NotReached::SetAside(n)),
    }
    not_reached.extend(NotReached::ALWAYS);
}

impl NotReached {
    /// What no purge reaches, ever.
    pub const ALWAYS: [NotReached; 10] = [
        NotReached::GitHistory,
        NotReached::Transcripts,
        NotReached::SearchIndex,
        NotReached::OsSnapshots,
        NotReached::SyncedFolders,
        NotReached::BackupsBeforePurge,
        NotReached::OfflineClients,
        NotReached::OtherApps,
        NotReached::HostRows,
        NotReached::FreedDiskBlocks,
    ];

    /// One line for the owner.
    pub fn describe(&self) -> &'static str {
        match self {
            NotReached::File => "the file on disk (not rewritten) and its last-written copy",
            NotReached::ChangesOutsideWindow(_) => {
                "changes older than the revert window (their text is unknown)"
            }
            NotReached::StoreFile => "freed pages of the store file (rewrite failed)",
            NotReached::SharedBlobs(_) => "blobs still used by other versions or docs",
            NotReached::LeftForBlobGc(_) => {
                "blobs nothing references, left for blob GC (no blob store on this session)"
            }
            NotReached::ConflictCopies(_) => "conflict copies that don't match purged content",
            NotReached::Tier0History(_) => {
                "non-text versions kept from before the doc read as text (purge_tier0)"
            }
            NotReached::VersionsHoldingText(_) => "versions whose content holds the text",
            NotReached::VersionsNotSearched(_) => {
                "versions that couldn't be searched (they may hold the text)"
            }
            NotReached::VersionsUnchecked(_) => {
                "versions older than the history can tell apart, searched for whole copies only"
            }
            NotReached::VersionsNotCheckedByAuthor(_) => {
                "versions that couldn't be checked by who wrote them, searched for what the person wrote"
            }
            NotReached::VersionNames(_) => "versions' names, where it isn't known who gave them",
            NotReached::SplitInDocument(_) => {
                "the text still stands in the document, split by later edits"
            }
            NotReached::GitHistory => "git history, if the file was committed",
            NotReached::Transcripts => "agent transcripts and terminal scrollback",
            NotReached::SearchIndex => "Spotlight and other search indexes",
            NotReached::OsSnapshots => "APFS snapshots, Time Machine and OS backups",
            NotReached::SyncedFolders => "synced-folder history",
            NotReached::BackupsBeforePurge => "K2 backups made before the purge",
            NotReached::OfflineClients => "devices that haven't reconnected",
            NotReached::OtherApps => "other apps that read the file; sent notifications",
            NotReached::HostRows => "the host's own records",
            NotReached::FreedDiskBlocks => "freed disk blocks of the old store file",
            NotReached::SentNotifications => "notifications already sent about the comments",
            NotReached::UnreadableVersions(_) => {
                "saved versions that can't be read, so they couldn't be searched: purge each one \
                 to take it out whole"
            }
            NotReached::LostProvenance => {
                "Text of theirs that somebody else put back may still be there; this document \
                 can't tell any more."
            }
            NotReached::SetAside(_) => {
                "damaged copies of this document set aside earlier: delete them to erase what they \
                 hold"
            }
        }
    }

    /// After a person's removal: [`NotReached::VersionNames`], when the doc has such names.
    pub(crate) fn names_left(store: &DocStore, id: DocId) -> Result<Option<Self>> {
        let n = store.names_of_nobody(id)?;
        Ok((n > 0).then_some(Self::VersionNames(n)))
    }
}

/// Returned by [`Session::purge`] (and the tier-0 purges).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeOutcome {
    pub counts: PurgeCounts,
    /// Spans of the live text the purged content still matches (whole or by 8-byte window).
    /// Purge doesn't change live text: edit them out, then purge again.
    pub live_matches: usize,
    /// `and_remove`'s change, when it removed anything.
    pub removed: Option<EditResult>,
    /// Where the purge didn't reach: [`NotReached::ALWAYS`] and more.
    pub not_reached: Vec<NotReached>,
    /// Where the text still stands in the document, split by later edits
    /// ([`NotReached::SplitInDocument`]).
    pub split: Vec<SplitCopy>,
    /// The store file's rewrite (`None` if it failed: see [`NotReached::StoreFile`]).
    pub rewrite: Option<RewriteReport>,
    /// The saved versions it couldn't search, oldest first ([`NotReached::UnreadableVersions`]);
    /// none named when they couldn't be listed after the purge's commit (the count says how many).
    pub unreadable: Vec<VersionId>,
}

impl PurgeOutcome {
    /// What the purge's answer says when it rebuilt the doc ([`PurgeOutcome::reloads`]).
    pub const RELOADS: &'static str = "Everyone with this document open reloads it.";
    /// What a preview of a purge says before one that will rebuild the doc.
    pub const WILL_RELOAD: &'static str = "Everyone with it open will reload it.";

    /// [`PurgeOutcome::RELOADS`] when the purge rebuilt the doc from its live content
    /// ([`PurgeCounts::rebuilt`]: its engine state held a deleted key's name): every open
    /// connection's subscriptions ended, and a tab that comes back reads the doc anew.
    pub fn reloads(&self) -> Option<&'static str> {
        self.counts.rebuilt.then_some(Self::RELOADS)
    }

    pub(crate) fn of_blobs(
        counts: PurgeCounts,
        not_reached: Vec<NotReached>,
        rewrite: Option<RewriteReport>,
    ) -> Self {
        Self {
            counts,
            live_matches: 0,
            removed: None,
            not_reached,
            split: Vec::new(),
            rewrite,
            unreadable: Vec::new(),
        }
    }
}

/// The walk's copies split in the document, as the answer and the preview give them.
fn split_copies(walked: Option<&walk::Walked>) -> Vec<SplitCopy> {
    walked.map_or_else(Vec::new, |w| {
        w.split
            .iter()
            .map(|(root, spans)| SplitCopy {
                root: root.clone(),
                spans: spans.clone(),
            })
            .collect()
    })
}

/// [`deletions`] as `and_remove` takes them: each copy with the space the owner asked for around it
/// (`asked`, the text as given: the query is it without that space), where `text` has that space
/// there. The word rule only widens what is taken, never narrows the asked text: a text asked with
/// its line break goes with it. The plant (`and-remove-trims`): the copies alone.
fn removals(text: &str, q: &TextQuery, asked: &str) -> Vec<Hunk> {
    let mut out = deletions(text, q);
    if crate::beta_plant::planted("and-remove-trims") {
        return out;
    }
    let lead = &asked[..asked.len() - asked.trim_start().len()];
    let trail = &asked[asked.trim_end().len()..];
    let mut taken = 0;
    for h in &mut out {
        if h.start >= taken + lead.len() && text[..h.start].ends_with(lead) {
            h.start -= lead.len();
        }
        if text[h.end..].starts_with(trail) {
            h.end += trail.len();
        }
        taken = h.end;
    }
    // two copies the space joined: one hunk
    let mut joined: Vec<Hunk> = Vec::with_capacity(out.len());
    for h in out {
        match joined.last_mut() {
            Some(l) if h.start <= l.end => l.end = l.end.max(h.end),
            _ => joined.push(h),
        }
    }
    // hunks a merge takes: in order, apart, within the text, at character boundaries
    debug_assert!(
        crate::text::diff::validate(text, &joined).is_ok(),
        "and_remove's hunks fit their text: {joined:?}"
    );
    joined
}

/// Every live copy of the text in `text`, left to right, as deletions: `q`'s rule, so a short one
/// only where it is a word of its own.
fn deletions(text: &str, q: &TextQuery) -> Vec<Hunk> {
    let (chars, at): (Vec<Option<char>>, Vec<usize>) =
        text.char_indices().map(|(i, c)| (Some(c), i)).unzip();
    let mut out: Vec<Hunk> = Vec::new();
    for p in q.places(&chars, false) {
        let (start, end) = (at[p.start], at.get(p.end).copied().unwrap_or(text.len()));
        if out.last().is_some_and(|h| start < h.end) {
            continue;
        }
        out.push(Hunk {
            start,
            end,
            insert: String::new(),
        });
    }
    out
}

/// Every value of a structured doc, live or hidden: `(root, key, value)` (a map's values, a
/// list's live and deleted elements' values).
fn live_values(k: &KeyedState) -> impl Iterator<Item = (&str, &str, &str)> + '_ {
    k.roots.iter().flat_map(|(root, r)| {
        let vals: Vec<(&str, &Value)> = match r {
            KeyedRoot::Map(m) => m.iter().map(|(k, v)| (k.as_str(), v)).collect(),
            KeyedRoot::List { live, hidden, .. } => live
                .iter()
                .map(|(k, v)| (k.as_str(), v))
                .chain(hidden.iter().map(|(k, v)| (k.as_str(), v)))
                .collect(),
            _ => Vec::new(),
        };
        vals.into_iter().filter_map(move |(k, v)| match v {
            Value::Str(s) => Some((root.as_str(), k, s.as_str())),
            Value::Null => None,
        })
    })
}

/// `and_remove` on structured roots: each value, live or hidden, holding the text (`q`'s rule) set to itself
/// without it (repeatedly, so a removal can't join two halves into a new copy).
fn value_removals(k: &KeyedState, q: &TextQuery, asked: &str) -> Vec<Edit> {
    let strip = |s: &str| {
        let mut s = s.to_owned();
        loop {
            let gone = removals(&s, q, asked);
            if gone.is_empty() {
                return s;
            }
            for h in gone.iter().rev() {
                s.replace_range(h.start..h.end, "");
            }
        }
    };
    let holds = |s: &str| !deletions(s, q).is_empty();
    let mut out = Vec::new();
    for (root, r) in &k.roots {
        match r {
            KeyedRoot::Map(m) => {
                let ops: Vec<MapOp> = m
                    .iter()
                    .filter_map(|(key, v)| match v {
                        Value::Str(s) if holds(s) => Some(MapOp::Set {
                            key: key.clone(),
                            value: Value::Str(strip(s)),
                        }),
                        _ => None,
                    })
                    .collect();
                if !ops.is_empty() {
                    out.push(Edit::Map {
                        root: root.clone(),
                        ops,
                    });
                }
            }
            KeyedRoot::List { live, hidden, .. } => {
                let ops: Vec<ListOp> = live
                    .iter()
                    .map(|(k, v)| (k, v))
                    .chain(hidden.iter())
                    .filter_map(|(key, v)| match v {
                        Value::Str(s) if holds(s) => Some(ListOp::Set {
                            key: key.clone(),
                            value: Value::Str(strip(s)),
                        }),
                        _ => None,
                    })
                    .collect();
                if !ops.is_empty() {
                    out.push(Edit::List {
                        root: root.clone(),
                        ops,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// The values a record's structured ops held (before and after) on the elements `pick`
/// takes.
fn op_values(rec: &RevertRecord, pick: impl Fn(&str, &str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    for root in &rec.elems {
        for o in root.ops.iter().filter(|o| pick(&root.root, &o.key)) {
            for v in [&o.value_before, &o.value_after] {
                if let Some(Value::Str(s)) = v {
                    if !s.is_empty() {
                        out.push(s.clone());
                    }
                }
            }
        }
    }
    out
}

impl Session {
    /// **Purge**: remove the content `req` targets from everything the kit
    /// holds for this doc, keeping change ids, authors, lengths and times as metadata. Owner
    /// only ([`Rights::owner`]; others get [`SessionError::Forbidden`] with [`Need::Owner`]
    /// and an [`AuditEvent::Refused`]). Live text is not changed (see
    /// [`PurgeRequest::and_remove`]).
    ///
    /// In order: the file is written back (so it holds the live text); every undo and redo
    /// stack of the doc is cleared (U19: holders see [`UndoOutcome::ClearedByPurge`]) and
    /// the read-base cache dropped; then **one store transaction** redacts the log (a
    /// snapshot re-encoded from the live doc replaces it), versions, revert records (a
    /// revert over them reports [`crate::session::ConflictKind::Erased`]) and the sync replica, and replaces
    /// the doc's hash key (old sync and own-write hashes mean nothing); the in-memory doc
    /// and replica are reloaded from what was stored; then the store file is rewritten
    /// ([`crate::store::DocStore::rewrite_file`]) so no freed page keeps a purged byte.
    /// A pending engine switch is confirmed first, in its own transaction, so its old copy
    /// goes before the purge's transaction ([`PurgeCounts::old_copy_dropped`]).
    /// Audited as [`AuditEvent::Purged`] (metadata only).
    ///
    /// **The door.** Before anything is touched, two checks: with a token
    /// ([`PurgeRequest::with_token`]), what the purge would meet must still be what its preview
    /// showed ([`SessionError::PurgeLookAgain`], with the new preview); and where it would reach
    /// changes still waiting for a yes or no, the owner must have said to go ahead anyway
    /// ([`PurgeRequest::even_if_waiting`]; [`SessionError::PurgeWaiting`] otherwise). A refusal
    /// there deletes nothing. Once past the door a purge never refuses: where it can't take a
    /// piece alone it goes wider.
    pub fn purge(&self, conn: ConnId, req: PurgeRequest) -> Result<PurgeOutcome> {
        match self.purge_run(conn, req, false)? {
            Ran::Done(out) => Ok(*out),
            Ran::Looked(_) => Err(SessionError::BadEdit(
                "a purge stopped at its preview".into(),
            )),
        }
    }

    /// What [`Session::purge`] with `req` would meet, before anything is deleted: the changes
    /// still waiting for a yes or no that it would reach, and the token to pass back. The same
    /// steps as the purge up to its door, under the same rights; it changes nothing.
    pub fn purge_preview(&self, conn: ConnId, req: &PurgeRequest) -> Result<PurgePreview> {
        match self.purge_run(conn, req.clone(), true)? {
            Ran::Looked(p) => Ok(p),
            Ran::Done(_) => Err(SessionError::BadEdit("a preview went past its door".into())),
        }
    }

    fn purge_run(&self, conn: ConnId, req: PurgeRequest, look: bool) -> Result<Ran> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let st = &mut *st;
        // the owner's position as it is now: an erasure below removes connections, after which
        // the owner is found again by `conn`, never by this position
        let i = self.admit(st, conn, Need::Owner, Action::Purge, now)?;
        let by = st.members[i].p.pid.clone();
        let store = self.store(st)?.clone();
        // a store holding a newer kit's data can't be rewritten: refuse before anything
        // changes (v0.9.5)
        crate::session::purge_check::may_purge(&store, &*self.host)?;
        // check the scope before anything changes
        let mut picks = (Pick::None, Pick::None);
        let mut erase: Option<(String, String)> = None;
        let mut elems: Option<ElemPick> = None;
        let mut summary = PurgedScope::History;
        match &req.scope {
            PurgeScope::History => picks = (Pick::All, Pick::All),
            PurgeScope::Changes { from, to } => {
                for c in [*from, *to] {
                    if c == 0 || c > st.version {
                        return Err(SessionError::NoSuchChange(c));
                    }
                }
                if from > to {
                    return Err(SessionError::NoSuchChange(*from));
                }
                picks.0 = Pick::Range(*from, *to);
                summary = PurgedScope::Changes {
                    from: *from,
                    to: *to,
                };
            }
            PurgeScope::Versions { from, to } => {
                let infos = store.version_infos(self.doc_id)?;
                let seq_of = |v: VersionId| -> Result<Seq> {
                    let it = infos.iter().find(|x| x.id == v);
                    let it = it.ok_or(SessionError::NoSuchChange(v))?;
                    // where one whose head doesn't decode stands isn't known: alone it needs no
                    // place, and the changes from or to it are never purged by a guess
                    if it.unreadable && it.seq == 0 && from != to {
                        return Err(store.version_unread(self.doc_id, v).into());
                    }
                    Ok(it.seq)
                };
                let (a, b) = (seq_of(*from)?, seq_of(*to)?);
                if from > to {
                    return Err(SessionError::NoSuchChange(*from));
                }
                picks = (
                    if a < b {
                        Pick::Range(a + 1, b)
                    } else {
                        Pick::None
                    },
                    Pick::Range(*from, *to),
                );
                summary = PurgedScope::Versions {
                    from: *from,
                    to: *to,
                };
            }
            PurgeScope::Text(t) => {
                // any length the word rule can tell (`TextQuery`): the walk finds it in whatever
                // pieces it was written
                if t.trim().is_empty() {
                    return Err(SessionError::BadEdit(
                        "an empty text purges nothing: give the text, or purge by \
                         change/version/participant"
                            .into(),
                    ));
                }
                if let Err(short) = TextQuery::new(t) {
                    return Err(SessionError::TextTooShort(short));
                }
                summary = PurgedScope::Text { bytes: t.len() };
            }
            PurgeScope::Participant { pid, pseudonym } => {
                let bad = |m: &str| Err(SessionError::BadParticipant(m.into()));
                if pid.is_empty() || pseudonym.is_empty() || pid == pseudonym {
                    return bad("erasure needs a pid and a different, non-empty pseudonym");
                }
                if pid.starts_with(RESERVED_PID_PREFIX)
                    || pseudonym.starts_with(RESERVED_PID_PREFIX)
                {
                    return bad("the kit's own pids can't be erased or used as pseudonyms");
                }
                if *pid == by {
                    return bad("an owner can't erase themselves");
                }
                let mut mine = std::collections::HashSet::new();
                store.scan_changes(self.doc_id, |c| {
                    if c.author == *pid {
                        mine.insert(c.seq);
                    }
                    true
                })?;
                picks.0 = Pick::Set(mine);
                erase = Some((pid.clone(), pseudonym.clone()));
                summary = PurgedScope::Participant {
                    pseudonym: pseudonym.clone(),
                };
            }
            PurgeScope::Cell { row, col } => {
                if !table::is_table(&self.schema) {
                    return Err(SessionError::BadEdit("purge --cell is for tables".into()));
                }
                elems = Some(ElemPick {
                    root: table::CELLS.to_owned(),
                    keys: vec![table::cell_key(row, col)],
                    prefixes: Vec::new(),
                });
                summary = PurgedScope::Cell {
                    row: row.to_string(),
                    col: col.to_string(),
                };
            }
            PurgeScope::Row { row } => {
                if !table::is_table(&self.schema) {
                    return Err(SessionError::BadEdit("purge --row is for tables".into()));
                }
                elems = Some(ElemPick {
                    root: table::CELLS.to_owned(),
                    keys: Vec::new(),
                    prefixes: vec![format!("{row}{}", table::CELL_SEP)],
                });
                summary = PurgedScope::Row {
                    row: row.to_string(),
                };
            }
        }
        if req.and_remove && !matches!(req.scope, PurgeScope::Text(_)) {
            return Err(SessionError::BadEdit(
                "and_remove needs a text scope (the live text to delete)".into(),
            ));
        }
        // the texts to look for outside the targeted records
        let mut texts: Vec<String> = Vec::new();
        let mut outside_window = 0;
        if let PurgeScope::Text(t) = &req.scope {
            texts.push(t.clone());
        } else if !matches!(picks.0, Pick::None | Pick::All) {
            let records = store.revert_records(self.doc_id)?;
            let pick = &picks.0;
            let held: std::collections::HashSet<Seq> = records.iter().map(|(s, _)| *s).collect();
            for (seq, rec) in &records {
                if !pick.has(*seq) {
                    continue;
                }
                for h in rec.roots.iter().flat_map(|r| &r.hunks) {
                    for t in [&h.insert, &h.deleted] {
                        if !t.is_empty() {
                            texts.push(t.clone());
                        }
                    }
                }
                texts.extend(op_values(rec, |_, _| true));
            }
            outside_window = match pick {
                Pick::Range(a, b) => (*a..=*b).filter(|s| !held.contains(s)).count() as u64,
                Pick::Set(set) => set.iter().filter(|s| !held.contains(s)).count() as u64,
                _ => 0,
            };
        }
        // a table's elements: every value they held, in every record and version
        if let Some(e) = &elems {
            for (_, rec) in store.revert_records(self.doc_id)? {
                texts.extend(op_values(&rec, |root, key| e.has(root, key)));
            }
            for info in store.version_infos(self.doc_id)? {
                // one that can't be read is counted below (`NotReached::UnreadableVersions`)
                let v = match store.version(self.doc_id, info.id) {
                    Err(crate::store::StoreError::VersionUnreadable(..)) => continue,
                    v => v?,
                };
                for (root, n) in &v.content {
                    let vals: Vec<(&str, &Value)> = match n {
                        Neutral::Map(m) => m.iter().map(|(k, x)| (k.as_str(), x)).collect(),
                        Neutral::List(l) => l.iter().map(|(k, x)| (k.as_str(), x)).collect(),
                        Neutral::Text(_) => Vec::new(),
                    };
                    for (k, x) in vals {
                        if let Value::Str(s) = x {
                            if e.has(root, k) && !s.is_empty() {
                                texts.push(s.clone());
                            }
                        }
                    }
                }
            }
        }
        // what whole strings beside the text are held to: its comments, its versions' names
        let query = match &req.scope {
            PurgeScope::Text(t) => TextQuery::new(t).ok(),
            _ => None,
        };
        // a text under 8 bytes is no needle: it is taken as a word of its own, by the walk in a text
        // doc and by `TextQuery` in a structured value, never as a part of a longer one
        let needles = Needles::new(texts.iter().map(|t| t.as_bytes()), false);
        // every undo and redo stack, steps and the regions they hold, before anything is purged
        // (U19), and again with the memory below
        let cleared_first = Self::clear_stacks(st);
        let mut not_reached: Vec<NotReached> = Vec::new();
        // the walk back by character (a text doc): what each scope takes, in whatever pieces it
        // was written, and the read-back that goes wider until nothing is left
        let mut removed = None;
        let waiting_reached: u64;
        let all = Pick::All;
        let walked = {
            let asked = match (&req.scope, &picks.0) {
                _ if self.structured => None,
                (PurgeScope::Text(_), _) => query.as_ref().map(walk::Asked::Text),
                (PurgeScope::Participant { pid, .. }, Pick::Set(mine)) => {
                    Some(walk::Asked::Wrote {
                        changes: mine.clone(),
                        pid,
                    })
                }
                (_, p @ (Pick::Range(..) | Pick::Set(_))) => Some(walk::Asked::Changed(p)),
                _ => None,
            };
            let mut walked = match &asked {
                Some(a) => Some(self.walk_for(st, a)?),
                None => None,
            };
            // the door, before anything is touched: the changes still waiting for a yes or no it
            // would reach, by the rule its records go by, and the token over them and the request
            let wider = walked.as_ref().is_some_and(|w| w.whole);
            let reach = Reach {
                changes: if wider { &all } else { &picks.0 },
                walked: walked.as_ref(),
                needles: &needles,
                text: query.as_ref(),
                elems: elems.as_ref(),
            };
            let waiting = store.waiting_reached(self.doc_id, &reach)?;
            let token = PurgeToken(crate::hash::hex(&crate::hash::file_hash(
                &st.hash_key,
                &token_bytes(&req, &waiting),
            )));
            let split = split_copies(walked.as_ref());
            let preview = PurgePreview {
                waiting,
                token,
                split,
            };
            if look {
                return Ok(Ran::Looked(preview));
            }
            if req.token.as_ref().is_some_and(|t| {
                *t != preview.token && !crate::beta_plant::planted("purge-token-unchecked")
            }) {
                return Err(SessionError::PurgeLookAgain {
                    preview: Box::new(preview),
                });
            }
            waiting_reached = preview.waiting.len() as u64;
            // a person's removal always goes ahead: erasing a person is the host's duty, and their
            // own waiting changes are closed with them
            let removal = matches!(req.scope, PurgeScope::Participant { .. });
            if !preview.waiting.is_empty()
                && !removal
                && !req.even_if_waiting
                && !crate::beta_plant::planted("purge-door-open")
            {
                return Err(SessionError::PurgeWaiting {
                    waiting: preview.waiting,
                });
            }
            // and_remove: delete every live copy, as the owner's own change, then walk again so
            // its record is walked too
            if let (true, PurgeScope::Text(t)) = (req.and_remove, &req.scope) {
                let q = TextQuery::new(t).map_err(SessionError::TextTooShort)?;
                let i = self.admit_edit(st, conn, Action::Purge, now)?;
                let mut edits: Vec<Edit> = st
                    .texts
                    .iter()
                    .map(|(root, text)| Edit::Text {
                        root: (*root).to_owned(),
                        hunks: removals(text, &q, t),
                    })
                    .filter(|e| matches!(e, Edit::Text { hunks, .. } if !hunks.is_empty()))
                    .collect();
                if self.structured {
                    edits.extend(value_removals(&st.doc.keyed_state()?, &q, t));
                }
                if !edits.is_empty() {
                    // a purge's removal is no authorship: roots given (none put back), so D1
                    // leaves it as it is (v0.9.7)
                    let none = vec![None; edits.len()];
                    // erasure always goes through: the pack's check isn't asked (`Pack::check_edit`)
                    st.unchecked = true;
                    removed = Some(self.commit_edit_restoring(
                        st,
                        i,
                        edits,
                        Some(none),
                        ChangeKind::Edit,
                        None,
                        now,
                        Vec::new(),
                    )?);
                    if let Some(a) = &asked {
                        walked = Some(self.walk_for(st, a)?);
                    }
                }
            }
            walked
        };
        if walked.as_ref().is_some_and(|w| w.whole) {
            picks = (Pick::All, Pick::All);
        }
        // the text still standing in the document, split by later edits: told, with its places
        let split = split_copies(walked.as_ref());
        if !split.is_empty() {
            not_reached.push(NotReached::SplitInDocument(split.len() as u64));
        }
        if let Some(w) = walked.as_ref().filter(|w| !w.whole) {
            let n = w.found.unchecked.len() as u64;
            // the plant: the versions the walk couldn't line up aren't told
            if n > 0 && !crate::beta_plant::planted("walk-unchecked-untold") {
                not_reached.push(NotReached::VersionsUnchecked(n));
            }
            let n = w.found.unknown_authors.len() as u64;
            if n > 0 {
                not_reached.push(NotReached::VersionsNotCheckedByAuthor(n));
            }
        }
        if outside_window > 0 {
            not_reached.push(NotReached::ChangesOutsideWindow(outside_window));
        }
        // the file first: write it back so it holds the live text (and the replica with it);
        // a purge doesn't wait for an app reading a pinned version
        if let Some(d) = st.disk.as_mut() {
            d.hold_until = None;
        }
        let file_holds_live = st.disk.is_some()
            && self.write_back(st, now).is_ok()
            && matches!(Self::disk_state(st), Some(DiskState::Clean));
        // memory that holds history: every undo and redo stack (U19), the read bases
        let undo_batches = cleared_first + Self::clear_stacks(st);
        let read_bases = st.read_bases.len() as u64;
        st.read_bases.clear();
        st.read_base_bytes = 0;
        // and the reverse of the changes they read before (a keyed doc's journal)
        st.undo_journal.clear();
        st.journal_bytes = 0;
        // the claims' notes the scope takes, the claims staying (`live/claims.rs`)
        Self::forget_claim_notes(st, &req.scope);
        if let Some((pid, ps)) = &erase {
            st.hist.remove(pid); // U20: the erased person's own history goes
            for (_, a) in st.authors.iter_mut() {
                if a == pid {
                    *a = ps.clone();
                }
            }
            self.remove_pid(st, pid, LeaveReason::Kicked);
            // the presence extras keep no trace of them either (activity, note dedupe)
            st.aware.forget(pid);
            st.handles.forget(pid);
        }
        // a text doc's waiting notes hold capped text (in memory): a purge takes it, and the
        // pushes not yet sent lose it too, keeping the fact and the count (a grid's are below)
        if !self.structured {
            self.withhold_notes(st);
        }
        // a doc that lost which text somebody put back can't say whose that text was: it remembers
        // it, whatever the purge leaves of the rows
        let lost_provenance = erase.is_some() && store.provenance_lost(self.doc_id)?;
        if lost_provenance {
            store.mark_provenance_lost(self.doc_id, st.wa())?;
        }
        // the new state: re-encoded from the live doc (GC on: no deleted content). A native
        // doc keeps no snapshot: its engine erases every deleted element in its own records,
        // in the store transaction below (`live/native_purge.rs`), and the doc stays as it is
        let native = st.doc.is_native();
        // words that are keys (`purge/keys.rs`): the map keys the history names that the live doc
        // holds no more go everywhere; when the engine's state holds one, the doc is rebuilt
        let keys_gone = match req.scope {
            PurgeScope::History if self.structured => self.keys_gone(st, &store)?,
            _ => Vec::new(),
        };
        let rebuild = !native && self.rebuild_for(st, &req.scope, &keys_gone)?;
        let (state, fresh) = if native {
            (Vec::new(), None)
        } else {
            let encoded = match rebuild {
                true => st.doc.rebuilt().and_then(|d| d.encode_state()),
                false => st.doc.encode_state(),
            };
            let state = match encoded {
                Ok(s) => s,
                Err(e) => {
                    self.recover(st, &e.to_string());
                    return Err(e.into());
                }
            };
            let doc = self.checked(Doc::load(self.schema, &state)?);
            (state, Some(doc))
        };
        if !file_holds_live {
            // the replica is kept below (re-encoded): if the doc still renders to the synced
            // bytes (the file missing, say), it must be the doc's elements, not an older copy
            // of its text, before the new key leaves the sync point unknown (v0.9.4). Failing
            // that is reported and the purge goes on: an erasure doesn't depend on rendering a
            // file, and `NotReached::File` below says what it leaves
            if let Err(e) = self.resync_if_synced(st) {
                #[cfg(any(test, feature = "differential"))]
                if crate::differential::resync_mutant()
                    == Some(crate::differential::ResyncMutant::PurgeStopsAtTheResync)
                {
                    return Err(e);
                }
                self.disk_error(st, "re-syncing the disk replica for a purge", e);
            }
        }
        let old_key = st.hash_key;
        let key = fresh_key()?;
        let sync = if file_holds_live {
            Some(SyncState {
                hash: file_hash(&key, &self.render(st)?),
                seq: st.version,
                state: if native {
                    self.replica_state(st)?
                } else {
                    state.clone()
                },
            })
        } else {
            let stored = store.sync_states(self.doc_id)?.0;
            if st.disk.is_some() || stored.is_some() {
                not_reached.push(NotReached::File);
            }
            match (st.disk.as_mut(), stored) {
                // the file's text stays (purge can't reach the file); its state is re-encoded
                (Some(d), stored) => {
                    let max = self.config.disk_read_max_bytes;
                    let bytes = match disk::open_read(&d.path, &d.root, max) {
                        Ok(Ok(ReadFile::Bytes(b, _))) => Some(b),
                        _ => None,
                    };
                    // only the synced bytes (or an older write of the kit's, an echo) are named by
                    // the new key: a save the doc doesn't hold stays unnamed, so the next look takes
                    // it in, never a write-back over it (the plant: whatever the file holds)
                    let any = crate::beta_plant::planted("purge-names-any-bytes");
                    let bytes = bytes.filter(|b| {
                        let h = file_hash(&old_key, b);
                        any || h == d.synced_hash || d.own.iter().any(|(x, _)| *x == h)
                    });
                    Some(SyncState {
                        hash: bytes.map_or_else(Vec::new, |b| file_hash(&key, &b)),
                        seq: d.synced_seq,
                        state: if native || !d.replica.is_text() {
                            match d.replica.texts()? {
                                // a native doc's replica is the file's texts: nothing to
                                // re-encode
                                Some(t) => text_replica::encode_texts(t),
                                // rebuilt as the doc is: no deleted key's name stays in it
                                None if rebuild => d.replica.get()?.rebuilt()?.encode_state()?,
                                None => d.replica.get()?.encode_state()?,
                            }
                        } else {
                            // a Yrs text doc's replica holds its texts (v0.23): the synced
                            // state the store keeps, decoded on demand, is re-encoded
                            self.synced_doc_of(d, stored)?.encode_state()?
                        },
                    })
                }
                (None, Some(s)) => Some(SyncState {
                    hash: Vec::new(),
                    seq: s.seq,
                    state: if native {
                        s.state
                    } else if rebuild {
                        Doc::load(self.schema, &s.state)?
                            .rebuilt()?
                            .encode_state()?
                    } else {
                        Doc::load(self.schema, &s.state)?.encode_state()?
                    },
                }),
                (None, None) => None,
            }
        };
        let mut live_matches: usize = st
            .texts
            .iter()
            // the text as written too: a short one, a word of its own, is no needle
            .map(|(_, t)| {
                let words = query.as_ref().map_or(0, |q| deletions(t, q).len());
                needles.text_spans(t).len().max(words)
            })
            .sum();
        if self.structured {
            live_matches += live_values(&st.doc.keyed_state()?)
                .filter(|(_, _, v)| {
                    needles.hits(v.as_bytes()) || query.as_ref().is_some_and(|q| q.takes(v))
                })
                .count();
        }
        // a rebuilt doc's text roots: their new identities keep the roots they had (`purge/keys.rs`)
        let prov_rows = match (&fresh, rebuild) {
            (Some(doc), true) => self.rebuilt_provenance(st, doc)?,
            _ => None,
        };
        let purge = DocPurge {
            head: st.version,
            state: &state,
            changes: picks.0,
            versions: picks.1,
            text: query.as_ref(),
            needles: &needles,
            sync: sync.clone(),
            key,
            erase: erase.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
            elems,
            ref_roots: self.pack.blob_ref_roots(),
            walked: walked.as_ref(),
            keys_gone: &keys_gone,
            prov_rows: prov_rows.as_deref(),
            live_refs: blob_refs::live_names(
                fresh.as_ref().unwrap_or(&st.doc),
                self.pack.blob_ref_roots(),
            )?,
            now,
        };
        // From here the purge's store part commits in steps (a grid's notes, a pending switch's
        // old copy, then the purge's own transaction). Before the last, an error is the purge's
        // answer, but whatever an earlier step erased is rewritten out of the store file first;
        // after it, **nothing stops the purge** before its rewrite and its `Purged` event: each
        // later step passes over what it can't do and says so in `not_reached`.
        let mut erased_before = false;
        let fail = |erased: bool, e: SessionError| -> SessionError {
            if erased {
                let _ = store.rewrite_file();
            }
            e
        };
        // a grid doc's waiting notes hold capped values: a purge takes them all, keeping the
        // fact and the count, before the file is rewritten (in the store too; a text doc's are
        // memory only, and never touch the store)
        if self.structured {
            self.load_notes(st, now)?;
            // the waiting notes, and the pushes not yet sent, as a text doc's
            self.withhold_notes(st);
            let rows: Vec<(String, Vec<u8>)> = st
                .aware
                .pending
                .iter()
                .map(|(pid, q)| (pid.clone(), Self::encode_notes(q)))
                .collect();
            store.set_overwrite_notes(self.doc_id, &rows, st.wa())?;
            erased_before = true;
        }
        // a keyed doc's conflict copies, with what each kept version renders before the purge
        let copies = match self.copies_before_purge(st) {
            Ok(c) => c,
            Err(e) => return Err(fail(erased_before, e)),
        };
        // the versions whose exact file goes: those taken whole, and at a person's removal every
        // one with a part of theirs (read before the store gives them the pseudonym)
        let whole_versions = match (&erase, &purge.versions) {
            (Some((pid, _)), Pick::None) => match self.carriers_of(st, pid) {
                Ok(v) => v,
                Err(e) => return Err(fail(erased_before, e)),
            },
            (_, v) => v.clone(),
        };
        // a pending engine switch's old copy first, in its own transaction: an erasure reaches
        // every copy, and the old engine's rows hold content and names (the switch is then
        // confirmed)
        let old_copy = match store.switch_drop_for_erasure(self.doc_id, st.wa()) {
            Ok(c) => c,
            Err(e) => return Err(fail(erased_before, e.into())),
        };
        erased_before |= old_copy.dropped_rows > 0;
        let stored = match fresh {
            Some(doc) => match store.purge_doc(self.doc_id, &purge, st.wa()) {
                Ok(out) => {
                    // memory follows the store
                    st.doc = doc;
                    let owned = st.texts_owned;
                    st.doc.set_session_texts(owned);
                    Ok(out)
                }
                Err(e) => Err(e.into()),
            },
            None => {
                // the owner's connection found again, by its id: the erasure above removed the
                // erased person's connections, which moves the members after them, so the
                // position `admit` gave would name another member (or none)
                let owner = if crate::beta_plant::planted("erasure-stale-member-index") {
                    Ok(i)
                } else {
                    Self::member(st, conn)
                };
                owner.and_then(|owner| self.purge_native_records(st, &store, owner, &purge, now))
            }
        };
        // the purge's own transaction: committed when this is `Ok`
        let (mut counts, released) = match stored {
            Ok(x) => x,
            Err(e) => return Err(fail(erased_before, e)),
        };
        counts.undo_batches = undo_batches;
        counts.waiting_changes = waiting_reached;
        if let Some(w) = &walked {
            counts.read_back_rounds = w.rounds as u64;
            counts.went_wider = w.whole;
        }
        counts.read_bases = read_bases;
        counts.old_copy_rows = old_copy.dropped_rows;
        counts.old_copy_bytes = old_copy.dropped_bytes;
        counts.rebuilt = rebuild;
        if rebuild {
            // every open connection loads it anew: its subscriptions and keyed watches end, as a
            // subscriber that fell behind is cut off (it re-reads and subscribes again)
            st.subs.clear();
            st.watch.clear();
        }
        // counted again on next need (the re-encoded doc's deleted elements may differ), and
        // a keyed doc's live view read afresh (values may be erased)
        st.keyed_size = None;
        Self::drop_live_view(st);
        st.synced_digest = None;
        st.hash_key = key;
        // the view index's carrier is named and its hashes keyed under the doc's key
        st.view_carrier = None;
        st.reverts = None;
        // the re-encoded doc keeps every live element's ID; rebuilt on next need anyway
        st.prov = None;
        // a participant purge renames client owners: they are read again (D1's owners and
        // the agent client IDs reused from them)
        st.owners = None;
        // and the person-writer rows: an erased person's writers are never picked again, the
        // rotated hash key leaves tags from before matching nothing, and every row of this load
        // stays as memory holds it (the handles of those who share, leases the store doesn't
        // name or end yet), but the erased person's. After the commit nothing stops the purge:
        // rows that can't be read again leave memory as it is but the erased person's rows (a
        // reset would lose the handles and leases only memory holds: `Writers::forget`)
        let erased = erase.as_ref().map(|(pid, _)| pid.as_str());
        if self.reload_writers(st, erased).is_err() {
            st.writers.forget(erased);
        }
        st.log_entries = 0;
        st.log_bytes = 0;
        st.state_bytes = if native {
            st.texts.iter().map(|(_, t)| t.len() as u64).sum()
        } else {
            state.len() as u64
        };
        let texts_only = st.disk.as_ref().is_some_and(|d| d.texts_only);
        // the disk replica, from the synced state just stored (only a doc with a file has one)
        let replica = match (&sync, st.disk.is_some()) {
            (Some(s), true) => match self.replica_loaded(st, &s.state, texts_only) {
                Ok(r) => Some(r),
                Err(e) => {
                    // the replica in memory stays as it was: the file isn't the kit's to vouch for
                    self.disk_error(st, "reloading the disk replica after a purge", e);
                    if !not_reached.contains(&NotReached::File) {
                        not_reached.push(NotReached::File);
                    }
                    None
                }
            },
            _ => None,
        };
        if let Some(d) = st.disk.as_mut() {
            if let (Some(s), Some(replica)) = (&sync, replica) {
                d.replica = replica;
                d.replica_bytes = s.state.len() as u64;
                d.synced_hash = s.hash.clone();
                d.synced_seq = s.seq;
                d.own.clear();
            }
            // it held the purged text: gone; the next write-back reloads the replica
            d.catch_up = None;
            d.echoed = None;
        }
        // a doc promoted from tier 0 (v0.9.2): the tier-0 versions it kept are history too
        // (an error only under its test plant)
        let whole = matches!(req.scope, PurgeScope::History);
        self.purge_kept_tier0(st, &store, whole, now, &mut counts, &mut not_reached)?;
        if erase.is_some() {
            // a count, nothing erased or left by it: a read that fails is passed over (the
            // plant reads strictly and stops, as before)
            match NotReached::names_left(&store, self.doc_id) {
                Ok(n) => not_reached.extend(n),
                Err(e) if crate::beta_plant::planted("names-read-kept-versions-strictly") => {
                    return Err(e);
                }
                Err(_) => {}
            }
        }
        // the conflict copies holding content the purge erased (`live/copies.rs`)
        // (an error only under the copy lookup's test plant: `copy-lookup-stops-the-purge`)
        self.purge_live_copies(st, &store, copies, &mut counts, &mut not_reached)?;
        // the carriers of the versions it erased (`live/carrier.rs`)
        self.purge_version_carriers(
            st,
            &store,
            &whole_versions,
            &needles,
            now,
            &mut counts,
            &mut not_reached,
        );
        self.remove_released_refs(&released, &mut counts, &mut not_reached, st.wa());
        let rewrite = match store.rewrite_file() {
            Ok(r) => Some(r),
            Err(_) => {
                not_reached.push(NotReached::StoreFile);
                None
            }
        };
        // (their numbers may be given again once they are gone). After the commit nothing stops
        // the purge: when they can't be listed now, its own count says how many it passed over
        // (the plant `purge-stops-at-unread-versions`: the listing's error is the purge's)
        let (unreadable, unlisted) = match counts.unreadable_versions + counts.versions {
            0 => (Vec::new(), 0),
            _ => match store.find_unread_versions(self.doc_id) {
                Ok(v) => (v, 0),
                Err(e) if crate::beta_plant::planted("purge-stops-at-unread-versions") => {
                    return Err(e.into());
                }
                Err(_) => (Vec::new(), counts.unreadable_versions),
            },
        };
        // the plant: nobody is told
        let told = !crate::beta_plant::planted("unread-version-not-told-in-a-purge");
        let left = unreadable.len() as u64 + unlisted;
        if left > 0 && told {
            not_reached.push(NotReached::UnreadableVersions(left));
        }
        if lost_provenance {
            not_reached.push(NotReached::LostProvenance);
        }
        always(&store, &st.key, &mut not_reached);
        self.emit(AuditEvent::Purged {
            key: st.key.clone(),
            by,
            scope: summary,
            counts,
        });
        Ok(Ran::Done(Box::new(PurgeOutcome {
            counts,
            live_matches,
            removed,
            not_reached,
            split,
            rewrite,
            unreadable,
        })))
    }
}
