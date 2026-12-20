//! The holds index (v0.29.1): one row per (doc, participant) across every loaded doc of a
//! [`super::SessionManager`], text, keyed and tier 0, watchers included. A host reads it now
//! ([`super::SessionManager::holds`]) or subscribes to it ([`super::SessionManager::subscribe_holds`]):
//! a [`HoldsEvent::Snapshot`] first, then numbered deltas in one order.
//!
//! Nothing here is a second copy of presence. A doc marks a participant when a call, a join or
//! a leave touched it; the manager's flush ([`super::SessionManager::flush_rosters`], `tick`)
//! reads only the marked rows, and the rows whose editor window or claim ran out (an expiry
//! set), from the doc's own presence, and compares each with what subscribers were last told.
//! So a flush costs the rows changed plus the expiries due, never every row, and a row changed
//! a thousand times between two flushes is one [`HoldsEvent::Changed`].
//!
//! **Memory only.** The index is never in the store, the log or the engine: a restart empties
//! it, and the next call of each participant fills it again. Its size is the held connections
//! that exist (one entry per (doc, pid)), counted, never capped
//! ([`super::SessionManager::holds_counts`]).
//!
//! A row carries who, where (the doc's key), how and since when, and the participant's own
//! doing line: never doc text, carets, line numbers, claim spans or notes.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use super::config::Config;
use super::host::LeaveReason;
use super::participant::{Participant, ParticipantKind, Role, Stay};
use super::presence::{self, Presence};
use crate::errors::Value;
use crate::store::DocKey;

/// Which kind of doc a row is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HoldTier {
    /// A text doc (every root text).
    Text,
    /// A structured doc: a keyed or grid root.
    Keyed,
    /// A tier-0 (any-file) doc.
    Blob,
}

impl HoldTier {
    /// `text`, `keyed`, `blob`.
    pub fn as_str(self) -> &'static str {
        match self {
            HoldTier::Text => "text",
            HoldTier::Keyed => "keyed",
            HoldTier::Blob => "blob",
        }
    }
}

/// What a participant is doing in a doc, in this order: `Editing` (the roster's editor role:
/// an edit or a caret move within [`Config::editor_window_ms`], or a tier-0 doc's lease), then
/// `Claiming` (a live claim, not editing), then `Viewing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HoldMode {
    Editing,
    Claiming,
    Viewing,
}

impl HoldMode {
    /// `editing`, `claiming`, `viewing`.
    pub fn as_str(self) -> &'static str {
        match self {
            HoldMode::Editing => "editing",
            HoldMode::Claiming => "claiming",
            HoldMode::Viewing => "viewing",
        }
    }
}

/// One participant in one doc: its connections there folded into one row, as the roster folds
/// them. Never doc text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldRow {
    pub key: DocKey,
    /// The pack's name: a text or structured pack's schema name, a tier-0 pack's
    /// [`super::BlobPack::pack_name`].
    pub pack: String,
    pub tier: HoldTier,
    pub pid: String,
    /// As the host stamped it (the most active connection's).
    pub name: String,
    pub colour: String,
    pub kind: ParticipantKind,
    /// [`Participant::part_of`]: the agent this helper works for.
    pub part_of: Option<String>,
    pub on_behalf_of: Option<String>,
    /// Any connection is held ([`Stay::Held`]).
    pub held: bool,
    /// Every connection joined past [`Config::participants_max`] (no roster row, but a row here).
    pub watcher: bool,
    pub connections: u32,
    pub mode: HoldMode,
    /// Live claims (text, element and cell claims; a tier-0 doc's node claims).
    pub claims: u32,
    /// Host clock: the earliest join among its connections now in the doc.
    pub since_ms: u64,
    /// Host clock: its latest call on any connection, as last sent (to
    /// [`Config::activity_step_ms`]).
    pub last_active_ms: u64,
    pub last_edit_ms: Option<u64>,
    /// Its own line ([`super::Session::set_doing`]), at most [`super::DOING_MAX`] characters.
    pub doing: Option<String>,
}

/// The fields of a row that changed ([`HoldsEvent::Changed`]): `Some` for each one that did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldPatch {
    pub name: Option<String>,
    pub colour: Option<String>,
    pub part_of: Option<Option<String>>,
    pub on_behalf_of: Option<Option<String>>,
    pub held: Option<bool>,
    pub watcher: Option<bool>,
    pub connections: Option<u32>,
    pub mode: Option<HoldMode>,
    pub claims: Option<u32>,
    pub last_active_ms: Option<u64>,
    pub last_edit_ms: Option<Option<u64>>,
    pub doing: Option<Option<String>>,
}

impl HoldPatch {
    /// `row` with this patch applied.
    pub fn apply(&self, row: &mut HoldRow) {
        let p = self.clone();
        if let Some(v) = p.name {
            row.name = v;
        }
        if let Some(v) = p.colour {
            row.colour = v;
        }
        if let Some(v) = p.part_of {
            row.part_of = v;
        }
        if let Some(v) = p.on_behalf_of {
            row.on_behalf_of = v;
        }
        if let Some(v) = p.held {
            row.held = v;
        }
        if let Some(v) = p.watcher {
            row.watcher = v;
        }
        if let Some(v) = p.connections {
            row.connections = v;
        }
        if let Some(v) = p.mode {
            row.mode = v;
        }
        if let Some(v) = p.claims {
            row.claims = v;
        }
        if let Some(v) = p.last_active_ms {
            row.last_active_ms = v;
        }
        if let Some(v) = p.last_edit_ms {
            row.last_edit_ms = v;
        }
        if let Some(v) = p.doing {
            row.doing = v;
        }
    }

    fn to_json(&self) -> Value {
        let mut o: Vec<(&str, Value)> = Vec::new();
        if let Some(v) = &self.name {
            o.push(("name", v.into()));
        }
        if let Some(v) = &self.colour {
            o.push(("colour", v.into()));
        }
        if let Some(v) = &self.part_of {
            o.push(("part_of", v.clone().into()));
        }
        if let Some(v) = &self.on_behalf_of {
            o.push(("on_behalf_of", v.clone().into()));
        }
        if let Some(v) = self.held {
            o.push(("held", v.into()));
        }
        if let Some(v) = self.watcher {
            o.push(("watcher", v.into()));
        }
        if let Some(v) = self.connections {
            o.push(("connections", v.into()));
        }
        if let Some(v) = self.mode {
            o.push(("mode", v.as_str().into()));
        }
        if let Some(v) = self.claims {
            o.push(("claims", v.into()));
        }
        if let Some(v) = self.last_active_ms {
            o.push(("last_active_ms", v.into()));
        }
        if let Some(v) = self.last_edit_ms {
            o.push(("last_edit_ms", v.into()));
        }
        if let Some(v) = &self.doing {
            o.push(("doing", v.clone().into()));
        }
        Value::obj(o)
    }
}

/// One participant [`HoldsEvent::Ended`] ended, and the docs it had connections or a row in.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndedPid {
    pub pid: String,
    /// Sorted by space, then path.
    pub keys: Vec<DocKey>,
}

/// One change to the holds index, as [`super::SessionManager::subscribe_holds`] delivers it.
/// Every event but `Snapshot` takes the next number of the manager's one counter (`seq`); a
/// filtered subscriber sees gaps, never a number again or a lower one. Events about one row
/// never pass each other; within a flush a doc's `Opened` come first, then its `Changed`, then
/// its `Left`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldsEvent {
    /// Every row the subscriber's filter takes, at `seq` (the last number given out): first,
    /// and again after the subscriber fell [`Config::roster_queue`] events behind. It replaces
    /// everything before it.
    Snapshot { seq: u64, rows: Vec<HoldRow> },
    /// A participant's first connection joined a doc.
    Opened { seq: u64, row: HoldRow },
    /// Its mode, hold, watching, connections, claims, doing line, name, colour or helper fields
    /// changed, or its latest call moved at least [`Config::activity_step_ms`] since sent: only
    /// the fields that changed.
    Changed {
        seq: u64,
        key: DocKey,
        pid: String,
        patch: HoldPatch,
    },
    /// Its last connection left one doc (`left`, `idle`, `kicked`, `rights_lost`).
    Left {
        seq: u64,
        key: DocKey,
        pid: String,
        reason: LeaveReason,
    },
    /// [`super::SessionManager::end_participant`]: `pid` and every participant whose `part_of`
    /// is `pid`, in every doc at once. One event however many helpers and docs; after it the
    /// index holds no row for any of them.
    Ended {
        seq: u64,
        pid: String,
        reason: LeaveReason,
        ended: Vec<EndedPid>,
    },
    /// A doc was renamed ([`super::SessionManager::rekey`]): its rows are at `to` now.
    Moved { seq: u64, from: DocKey, to: DocKey },
    /// A doc's session closed (the host's close, a core switched off, a rollback, a deletion):
    /// every row of it goes. `reason` is the host's code, or the kit's word.
    Closed {
        seq: u64,
        key: DocKey,
        reason: String,
    },
}

impl HoldsEvent {
    /// Its number (a `Snapshot`'s: the last number given out when it was taken).
    pub fn seq(&self) -> u64 {
        match self {
            HoldsEvent::Snapshot { seq, .. }
            | HoldsEvent::Opened { seq, .. }
            | HoldsEvent::Changed { seq, .. }
            | HoldsEvent::Left { seq, .. }
            | HoldsEvent::Ended { seq, .. }
            | HoldsEvent::Moved { seq, .. }
            | HoldsEvent::Closed { seq, .. } => *seq,
        }
    }

    /// The event as JSON (`docs/SESSIONS.md`, "The holds index"), tagged by `kind`: what the
    /// client's `HoldsEvent` type reads (`client/src/holds.ts`).
    pub fn to_json(&self) -> Value {
        let kind = |k: &str, seq: u64| -> Vec<(&'static str, Value)> {
            vec![("kind", k.into()), ("seq", seq.into())]
        };
        let o = match self {
            HoldsEvent::Snapshot { seq, rows } => {
                let mut o = kind("snapshot", *seq);
                o.push((
                    "rows",
                    Value::List(rows.iter().map(HoldRow::to_json).collect()),
                ));
                o
            }
            HoldsEvent::Opened { seq, row } => {
                let mut o = kind("opened", *seq);
                o.push(("row", row.to_json()));
                o
            }
            HoldsEvent::Changed {
                seq,
                key,
                pid,
                patch,
            } => {
                let mut o = kind("changed", *seq);
                o.push(("key", key_json(key)));
                o.push(("pid", pid.into()));
                o.push(("patch", patch.to_json()));
                o
            }
            HoldsEvent::Left {
                seq,
                key,
                pid,
                reason,
            } => {
                let mut o = kind("left", *seq);
                o.push(("key", key_json(key)));
                o.push(("pid", pid.into()));
                o.push(("reason", reason.as_str().into()));
                o
            }
            HoldsEvent::Ended {
                seq,
                pid,
                reason,
                ended,
            } => {
                let mut o = kind("ended", *seq);
                o.push(("pid", pid.into()));
                o.push(("reason", reason.as_str().into()));
                o.push((
                    "ended",
                    Value::List(
                        ended
                            .iter()
                            .map(|e| {
                                Value::obj([
                                    ("pid", Value::from(&e.pid)),
                                    ("keys", Value::List(e.keys.iter().map(key_json).collect())),
                                ])
                            })
                            .collect(),
                    ),
                ));
                o
            }
            HoldsEvent::Moved { seq, from, to } => {
                let mut o = kind("moved", *seq);
                o.push(("from", key_json(from)));
                o.push(("to", key_json(to)));
                o
            }
            HoldsEvent::Closed { seq, key, reason } => {
                let mut o = kind("closed", *seq);
                o.push(("key", key_json(key)));
                o.push(("reason", reason.into()));
                o
            }
        };
        Value::obj(o)
    }
}

fn key_json(k: &DocKey) -> Value {
    Value::obj([
        ("space", Value::from(&k.space)),
        ("path", Value::from(&k.path)),
    ])
}

fn kind_word(k: ParticipantKind) -> &'static str {
    match k {
        ParticipantKind::Person => "person",
        ParticipantKind::Agent => "agent",
        ParticipantKind::App => "app",
        ParticipantKind::External => "external",
        ParticipantKind::Restore => "restore",
        ParticipantKind::Import => "import",
    }
}

impl HoldRow {
    /// The row as JSON, every field always present (`null` when `None`).
    pub fn to_json(&self) -> Value {
        Value::obj([
            ("key", key_json(&self.key)),
            ("pack", Value::from(&self.pack)),
            ("tier", self.tier.as_str().into()),
            ("pid", Value::from(&self.pid)),
            ("name", Value::from(&self.name)),
            ("colour", Value::from(&self.colour)),
            ("kind", kind_word(self.kind).into()),
            ("part_of", self.part_of.clone().into()),
            ("on_behalf_of", self.on_behalf_of.clone().into()),
            ("held", self.held.into()),
            ("watcher", self.watcher.into()),
            ("connections", self.connections.into()),
            ("mode", self.mode.as_str().into()),
            ("claims", self.claims.into()),
            ("since_ms", self.since_ms.into()),
            ("last_active_ms", self.last_active_ms.into()),
            ("last_edit_ms", self.last_edit_ms.into()),
            ("doing", self.doing.clone().into()),
        ])
    }

    /// The fields that differ from `self` in `now`, and whether that is worth an event: any
    /// field but the times, or the latest call moved at least `step`.
    fn patch_to(&self, now: &HoldRow, step: u64) -> Option<HoldPatch> {
        fn differs<T: PartialEq + Clone>(was: &T, now: &T) -> Option<T> {
            (was != now).then(|| now.clone())
        }
        let p = HoldPatch {
            name: differs(&self.name, &now.name),
            colour: differs(&self.colour, &now.colour),
            part_of: differs(&self.part_of, &now.part_of),
            on_behalf_of: differs(&self.on_behalf_of, &now.on_behalf_of),
            held: differs(&self.held, &now.held),
            watcher: differs(&self.watcher, &now.watcher),
            connections: differs(&self.connections, &now.connections),
            mode: differs(&self.mode, &now.mode),
            claims: differs(&self.claims, &now.claims),
            doing: differs(&self.doing, &now.doing),
            last_active_ms: None,
            last_edit_ms: None,
        };
        // a change of anything but the times is sent; the latest call only past the step
        let due = p != HoldPatch::default()
            || now.last_active_ms.saturating_sub(self.last_active_ms) >= step.max(1);
        if !due {
            return None;
        }
        Some(HoldPatch {
            last_active_ms: differs(&self.last_active_ms, &now.last_active_ms),
            last_edit_ms: differs(&self.last_edit_ms, &now.last_edit_ms),
            ..p
        })
    }
}

/// Which rows a reader or subscriber takes: one space (a host's workspace) or all, and some
/// participant kinds or all (an empty list).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldsFilter {
    pub space: Option<String>,
    pub kinds: Vec<ParticipantKind>,
}

impl HoldsFilter {
    /// Every row.
    pub fn all() -> Self {
        Self::default()
    }

    /// Only the docs of `space`.
    pub fn space(mut self, space: impl Into<String>) -> Self {
        self.space = Some(space.into());
        self
    }

    /// Only participants of `kind` (with others given: any of them).
    pub fn kind(mut self, kind: ParticipantKind) -> Self {
        if !self.kinds.contains(&kind) {
            self.kinds.push(kind);
        }
        self
    }

    fn takes_key(&self, k: &DocKey) -> bool {
        self.space.as_ref().map_or(true, |s| *s == k.space)
    }

    fn takes_kind(&self, k: ParticipantKind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&k)
    }

    fn takes(&self, r: &HoldRow) -> bool {
        self.takes_key(&r.key) && self.takes_kind(r.kind)
    }
}

/// [`super::SessionManager::holds`]: the rows now, at `seq`, sorted by space, path and pid.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldsSnapshot {
    pub seq: u64,
    pub rows: Vec<HoldRow>,
}

/// What [`super::SessionManager::end_participant`] ended: the [`HoldsEvent::Ended`] it made
/// (`seq`; `None` when nothing was held, and then no event), and each participant with its docs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldsEnded {
    pub seq: Option<u64>,
    pub ended: Vec<EndedPid>,
}

/// The index counted ([`super::SessionManager::holds_counts`]): rows by what they are, and the
/// loaded docs a hold pins (a doc with a held connection never unloads).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HoldsCounts {
    pub rows: usize,
    pub held: usize,
    pub watchers: usize,
    pub editing: usize,
    pub claiming: usize,
    pub viewing: usize,
    /// Docs with at least one row.
    pub docs: usize,
    /// Docs with at least one held row.
    pub pinned_docs: usize,
    /// Docs whose marked rows the last flush couldn't read because a call held the doc: their
    /// rows wait (they lag by the hold, and are never lost) for the first flush after it.
    pub held_waiting: usize,
    /// How many times a flush found a doc held and left its rows for the next one, since the
    /// manager started: a doc held forever shows as this count growing.
    pub held_skips: u64,
}

// ----- what a doc tells the index -----

/// A participant's row as a doc reads it now.
pub(crate) enum Computed {
    /// The row, and when time alone changes it (its editor window or a claim ends).
    Row(Box<HoldRow>, Option<u64>),
    /// No connection here: its last one left, for this reason.
    Gone(LeaveReason),
    /// No connection here, but its row stays as it is until this time: a rollback closed its
    /// connections, and the kit expects them back (`HoldsLink::note_rollback`).
    Keep(u64),
}

/// A doc's answer to the flush.
pub(crate) enum SourceRows {
    Rows {
        key: DocKey,
        rows: Vec<(String, Computed)>,
    },
    /// A call holds the doc: nothing was read, its marks stay for the next flush.
    Held,
    /// The session closed, with its reason's word.
    Closed(String),
}

/// A loaded doc, as the index reads it.
pub(crate) trait HoldSource: Send + Sync {
    /// The rows of its marked pids, of `also`, and with `all` of every pid it has, read now; or
    /// [`SourceRows::Held`], its marks kept, when a call holds the doc (a flush never waits on
    /// a doc; the plant `holds-flush-waits` does).
    fn hold_rows(&self, also: &[String], all: bool, now: u64) -> SourceRows;
    /// The rows of `pids` alone, read now, its marks left as they are: an end's read, which may
    /// wait for the doc (the end is a call), and never holds the index while it does.
    fn end_rows(&self, pids: &[String], now: u64) -> SourceRows;
    /// Remove every connection of a participant `pick` takes (watchers included, unless the
    /// plant says otherwise), with `reason`, telling `noted` the pids before any leaves. May
    /// wait for the doc (the end is a call). Returns the pids removed, and their rows as they
    /// were just before (`None`: none here, or the doc closed).
    fn end_where(
        &self,
        pick: &dyn Fn(&Participant) -> bool,
        reason: LeaveReason,
        now: u64,
        noted: &mut dyn FnMut(&[String]),
    ) -> (Vec<String>, Option<SourceRows>);
}

/// The facts of a doc a row needs.
pub(crate) struct DocFacts<'a> {
    pub key: &'a DocKey,
    pub pack: &'a str,
    pub tier: HoldTier,
}

/// The row of `pid` among `members` (watchers included), or `None` with no connection.
/// `editing`: it holds the doc's lease (tier 0). `claims`: its live claims and the earliest
/// end among them.
pub(crate) fn row_of<M: Deref<Target = Presence>>(
    members: &[M],
    pid: &str,
    facts: &DocFacts<'_>,
    now: u64,
    c: &Config,
    editing: Option<u64>,
    claims: (u32, Option<u64>),
) -> Option<(HoldRow, Option<u64>)> {
    let drop_watchers = crate::beta_plant::planted("holds-drop-watchers");
    let mut conns: Vec<&M> = members
        .iter()
        .filter(|m| m.p.pid == pid && !(drop_watchers && m.watcher))
        .collect();
    if conns.is_empty() {
        return None;
    }
    let watcher = conns.iter().all(|m| m.watcher);
    // the roster's top connection: among those with presence (a pid's connections all watch,
    // or none does), most active first
    presence::activity_order(&mut conns);
    let top = conns
        .iter()
        .find(|m| !m.watcher)
        .copied()
        .unwrap_or(conns[0]);
    let (role, role_ends) = presence::role_of(top, now, c, editing.is_some());
    let since = if crate::beta_plant::planted("holds-since-latest-join") {
        conns.iter().map(|m| m.joined_ms).max()
    } else {
        conns.iter().map(|m| m.since_ms).min()
    }
    .unwrap_or(now);
    let (claims, claims_end) = claims;
    let mode = if crate::beta_plant::planted("holds-claim-over-edit") && claims > 0 {
        HoldMode::Claiming
    } else if role == Role::Editor {
        HoldMode::Editing
    } else if claims > 0 {
        HoldMode::Claiming
    } else {
        HoldMode::Viewing
    };
    // time alone changes it when its editor window, a claim or the lease ends
    let recheck = [role_ends, claims_end, editing]
        .into_iter()
        .flatten()
        .filter(|t| *t > now)
        .min();
    let row = HoldRow {
        key: facts.key.clone(),
        pack: facts.pack.to_owned(),
        tier: facts.tier,
        pid: pid.to_owned(),
        name: top.p.name.clone(),
        colour: top.p.colour.clone(),
        kind: top.p.kind,
        part_of: top.p.part_of.clone(),
        on_behalf_of: top.p.on_behalf_of.clone(),
        held: conns.iter().any(|m| m.stay == Stay::Held),
        watcher,
        connections: u32::try_from(conns.len()).unwrap_or(u32::MAX),
        mode,
        claims,
        since_ms: since,
        last_active_ms: conns.iter().map(|m| m.last_active_ms).max().unwrap_or(now),
        last_edit_ms: conns.iter().filter_map(|m| m.last_edit_ms).max(),
        doing: presence::doing_of(&conns),
    };
    Some((row, recheck))
}

/// The word a closed session's error closes its rows with: the host's code for its close, else
/// the error's registry name.
pub(crate) fn closed_word(e: &super::SessionError) -> String {
    match e {
        super::SessionError::Closed { reason } => (*reason).to_owned(),
        other => other.report().entry().name.to_owned(),
    }
}

// ----- a doc's link to the index -----

/// Marked pids, each with the reason its last connection left when one did.
pub(crate) type Marked = Vec<(String, Option<LeaveReason>)>;

/// The plant `holds-no-coalesce`'s rows, one a mark.
pub(crate) type Planted = Vec<(String, Computed)>;

/// A doc's link to its manager's index: set once, when the manager loads it. A doc loaded
/// without a manager has none, and marks nothing.
#[derive(Default)]
pub(crate) struct HoldsLink(OnceLock<Linked>);

struct Linked {
    index: Arc<HoldsIndex>,
    id: u64,
    marks: Mutex<Marks>,
}

#[derive(Default)]
struct Marks {
    /// Marked pids, each with the reason its last connection left when one did.
    pids: Marked,
    /// In the index's queue.
    queued: bool,
    /// A rollback's pids, expected back: since when they were here, and until when the row
    /// waits for them.
    rejoin: HashMap<String, (u64, u64)>,
    /// The plant `holds-no-coalesce`: every mark's row as it was then.
    planted: Planted,
}

impl HoldsLink {
    /// Link the doc to `index` (once; a second call does nothing).
    pub fn attach(&self, index: &Arc<HoldsIndex>, src: Weak<dyn HoldSource>) {
        let id = index.next_source.fetch_add(1, Ordering::Relaxed);
        let linked = Linked {
            index: index.clone(),
            id,
            marks: Mutex::new(Marks::default()),
        };
        if self.0.set(linked).is_ok() {
            index.register(id, src);
        }
    }

    fn marks(&self) -> Option<(&Linked, MutexGuard<'_, Marks>)> {
        let l = self.0.get()?;
        Some((l, l.marks.lock().unwrap_or_else(|p| p.into_inner())))
    }

    fn queue(l: &Linked, m: &mut Marks) {
        if !m.queued {
            m.queued = true;
            l.index.enqueue(l.id, None);
        }
    }

    /// `pid` changed here (`left`: its last connection left, why).
    pub fn mark(&self, pid: &str, left: Option<LeaveReason>) {
        let Some((l, mut m)) = self.marks() else {
            return;
        };
        match m.pids.iter_mut().find(|(p, _)| p == pid) {
            Some(e) => {
                if left.is_some() {
                    e.1 = left;
                }
            }
            None => m.pids.push((pid.to_owned(), left)),
        }
        Self::queue(l, &mut m);
    }

    /// The doc was renamed: the next flush reads its key again.
    pub fn mark_doc(&self) {
        if let Some((l, mut m)) = self.marks() {
            Self::queue(l, &mut m);
        }
    }

    /// The doc closed (`e`, why): every row of it goes at the next flush, with that reason,
    /// whether or not its session is still loaded then.
    pub fn mark_closed(&self, e: Option<&super::SessionError>) {
        if let Some((l, mut m)) = self.marks() {
            m.pids.clear();
            m.queued = true;
            let word = e.map_or_else(|| "closed".to_owned(), closed_word);
            l.index.enqueue(l.id, Some(word));
        }
    }

    /// The plant `holds-no-coalesce`: keep this mark's row as it is now.
    pub fn planted_push(&self, pid: &str, c: Computed) {
        if let Some((_, mut m)) = self.marks() {
            m.planted.push((pid.to_owned(), c));
        }
    }

    /// Whether the plant `holds-no-coalesce` is on and the doc is linked.
    pub fn plants_marks(&self) -> bool {
        self.0.get().is_some() && crate::beta_plant::planted("holds-no-coalesce")
    }

    /// The marked pids (and the planted rows), unqueued.
    fn take(&self) -> (Marked, Planted) {
        let Some((_, mut m)) = self.marks() else {
            return (Vec::new(), Vec::new());
        };
        m.queued = false;
        (std::mem::take(&mut m.pids), std::mem::take(&mut m.planted))
    }

    /// A rollback closed `pid`'s connections, here since `since`: its row waits for it until
    /// `until`.
    pub fn note_rollback(&self, pid: &str, since: u64, until: u64) {
        if let Some((_, mut m)) = self.marks() {
            let e = m.rejoin.entry(pid.to_owned()).or_insert((since, until));
            e.0 = e.0.min(since);
            e.1 = until;
        }
    }

    /// `pid` joins again: the since its row kept through a rollback, if it is back in time
    /// (the wait ends either way).
    pub fn rejoin_since(&self, pid: &str, now: u64) -> Option<u64> {
        let (_, mut m) = self.marks()?;
        let (since, until) = m.rejoin.remove(pid)?;
        (now < until).then_some(since)
    }

    /// `pid` ended: no wait for it.
    pub fn forget(&self, pid: &str) {
        if let Some((_, mut m)) = self.marks() {
            m.rejoin.remove(pid);
        }
    }

    /// The marks a doc's flush reads: its marked pids, `also` and (with `all`) `every`, each
    /// once with its latest leave reason, then the planted rows. Read under the doc's lock.
    pub fn pids_to_read<'a>(
        &self,
        also: &[String],
        all: bool,
        every: impl Iterator<Item = &'a str>,
    ) -> (Marked, Planted) {
        let (mut pids, planted) = self.take();
        let mut add = |p: &str| {
            if !pids.iter().any(|(q, _)| q == p) {
                pids.push((p.to_owned(), None));
            }
        };
        for p in also {
            add(p);
        }
        if all {
            for p in every {
                add(p);
            }
        }
        (pids, planted)
    }

    /// A marked pid with no row now: gone for its reason, or kept while a rollback's wait runs.
    pub fn gone_or_kept(&self, pid: &str, left: Option<LeaveReason>, now: u64) -> Computed {
        let gone = Computed::Gone(left.unwrap_or(LeaveReason::Left));
        let Some((_, mut m)) = self.marks() else {
            return gone;
        };
        match m.rejoin.get(pid).map(|w| w.1) {
            Some(until) if now < until => Computed::Keep(until),
            // it didn't come back in time: it left (idle)
            Some(_) => {
                m.rejoin.remove(pid);
                Computed::Gone(LeaveReason::Idle)
            }
            None => gone,
        }
    }
}

// ----- the index -----

/// One doc in the index.
struct Source {
    key: DocKey,
    rows: BTreeMap<String, HoldRow>,
}

/// One subscriber.
struct Sub {
    filter: HoldsFilter,
    tx: SyncSender<HoldsEvent>,
    /// Owes a fresh snapshot (it fell behind, or a move crossed its space).
    resync: bool,
}

/// An event made, with what its subscribers' filters need.
struct Out {
    ev: HoldsEvent,
    /// The kinds of the rows it is about (a `Moved` or `Closed`: every row of its doc).
    kinds: Vec<ParticipantKind>,
    /// An `Ended`'s pids' kinds.
    ended_kinds: HashMap<String, ParticipantKind>,
}

#[derive(Default)]
struct IndexState {
    seq: u64,
    sources: BTreeMap<u64, Source>,
    /// When time alone changes a row: (when, source, pid), one entry per row at most.
    expiry: BTreeSet<(u64, u64, String)>,
    due: HashMap<(u64, String), u64>,
    subs: Vec<Sub>,
    /// Docs the last flush found held (their rows wait for the next one), and how many times a
    /// flush has found a doc held since the start.
    held_waiting: usize,
    held_skips: u64,
    /// Pids an end is ending now: a flush meanwhile leaves their rows for the end to apply, so
    /// no `Left` comes for them before their one `Ended`.
    ending_pids: BTreeSet<String>,
}

/// The manager's holds index. Lock order: the index, then a doc, then the doc's marks, then the
/// queue (a doc marks under its own lock, never the index's).
pub(crate) struct HoldsIndex {
    state: Mutex<IndexState>,
    /// Docs with marks since the last flush.
    queue: Mutex<Vec<(u64, Option<String>)>>,
    /// Every linked doc, by its id here.
    reg: Mutex<HashMap<u64, Weak<dyn HoldSource>>>,
    /// When [`HoldsIndex::register`] drops the dead links next (twice the docs alive then).
    prune_at: std::sync::atomic::AtomicUsize,
    next_source: AtomicU64,
    config: Arc<Config>,
    /// Rows the flushes read (a count for the cost row, `holds_flush_cost_tests.rs`).
    looked: AtomicU64,
}

impl HoldsIndex {
    pub fn new(config: Arc<Config>) -> Self {
        Self {
            state: Mutex::new(IndexState::default()),
            queue: Mutex::new(Vec::new()),
            reg: Mutex::new(HashMap::new()),
            prune_at: std::sync::atomic::AtomicUsize::new(64),
            next_source: AtomicU64::new(1),
            config,
            looked: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> MutexGuard<'_, IndexState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn register(&self, id: u64, src: Weak<dyn HoldSource>) {
        let mut reg = self.reg.lock().unwrap_or_else(|p| p.into_inner());
        reg.insert(id, src);
        // a doc dropped without a close leaves a dead link: dropped whenever the map doubles, so
        // it holds at most twice the docs alive (amortised, never a scan per flush)
        if reg.len() >= self.prune_at.load(Ordering::Relaxed) {
            reg.retain(|_, w| w.strong_count() > 0);
            self.prune_at
                .store((reg.len() * 2).max(64), Ordering::Relaxed);
        }
    }

    fn enqueue(&self, id: u64, closed: Option<String>) {
        self.queue
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((id, closed));
    }

    fn source(&self, id: u64) -> Option<Weak<dyn HoldSource>> {
        self.reg
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&id)
            .cloned()
    }

    /// Rows the flushes read so far.
    #[cfg(test)]
    pub fn looked(&self) -> u64 {
        self.looked.load(Ordering::Relaxed)
    }

    /// Test builds: rows, expiry entries (each with its due entry), linked docs.
    #[cfg(test)]
    pub fn sizes(&self) -> (usize, usize, usize) {
        let s = self.lock();
        assert_eq!(
            s.expiry.len(),
            s.due.len(),
            "every expiry has its due entry"
        );
        let rows = s.sources.values().map(|x| x.rows.len()).sum();
        let reg = self.reg.lock().unwrap_or_else(|p| p.into_inner()).len();
        (rows, s.expiry.len(), reg)
    }

    /// Read the marked rows and the expiries due, and send what changed.
    pub fn flush(&self, now: u64) {
        let mut s = self.lock();
        let mut outs = Vec::new();
        self.flush_into(&mut s, now, &mut outs);
        Self::deliver(&mut s, &outs);
    }

    fn flush_into(&self, s: &mut IndexState, now: u64, outs: &mut Vec<Out>) {
        let scan_all = crate::beta_plant::planted("holds-scan-all");
        let mut held = 0;
        // each doc read: the pids to read besides its marks, and its close's reason when it closed
        let mut todo: BTreeMap<u64, (Vec<String>, Option<String>)> = BTreeMap::default();
        let queued = std::mem::take(&mut *self.queue.lock().unwrap_or_else(|p| p.into_inner()));
        for (id, closed) in queued {
            let e = todo.entry(id).or_default();
            if closed.is_some() {
                e.1 = closed;
            }
        }
        if scan_all {
            let ids: Vec<u64> = self
                .reg
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .keys()
                .copied()
                .collect();
            for id in ids {
                todo.entry(id).or_default();
            }
        }
        while let Some(first) = s.expiry.first().cloned() {
            if first.0 > now {
                break;
            }
            s.expiry.pop_first();
            s.due.remove(&(first.1, first.2.clone()));
            todo.entry(first.1).or_default().0.push(first.2);
        }
        for (id, (also, closed)) in todo {
            let found = self.source(id).and_then(|w| w.upgrade());
            let rows = match (closed, found) {
                // a doc closed: its reason, whether or not its session is still here
                (Some(reason), _) => SourceRows::Closed(reason),
                (None, Some(src)) => src.hold_rows(&also, scan_all, now),
                (None, None) => SourceRows::Closed("unloaded".to_owned()),
            };
            if matches!(rows, SourceRows::Held) {
                // a call holds the doc: its marks stay in it, it goes back on the queue for the
                // next flush, and the pids due by time with it. Counted, never waited on
                held += 1;
                s.held_skips += 1;
                self.enqueue(id, None);
                for pid in also {
                    Self::set_due(s, id, &pid, Some(now));
                }
                continue;
            }
            self.apply(s, id, rows, outs, None);
        }
        s.held_waiting = held;
    }

    /// Fold one doc's rows into the index, making its events.
    fn apply(
        &self,
        s: &mut IndexState,
        id: u64,
        rows: SourceRows,
        outs: &mut Vec<Out>,
        mut ending: Option<&mut Ending>,
    ) {
        let (key, rows) = match rows {
            // a held doc is never applied (the flush keeps it for the next one)
            SourceRows::Held => return,
            SourceRows::Closed(reason) => {
                self.reg
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .remove(&id);
                if let Some(src) = s.sources.remove(&id) {
                    for pid in src.rows.keys() {
                        Self::clear_due(s, id, pid);
                    }
                    if !src.rows.is_empty() {
                        let kinds = src.rows.values().map(|r| r.kind).collect();
                        let seq = Self::next(s);
                        outs.push(Out {
                            ev: HoldsEvent::Closed {
                                seq,
                                key: src.key,
                                reason,
                            },
                            kinds,
                            ended_kinds: HashMap::new(),
                        });
                    }
                }
                return;
            }
            SourceRows::Rows { key, rows } => (key, rows),
        };
        let step = self.config.activity_step_ms;
        let src = s.sources.entry(id).or_insert_with(|| Source {
            key: key.clone(),
            rows: BTreeMap::new(),
        });
        // a rename first: every later event of the doc names its new key
        if src.key != key {
            let from = std::mem::replace(&mut src.key, key.clone());
            for r in src.rows.values_mut() {
                r.key = key.clone();
            }
            let kinds = src.rows.values().map(|r| r.kind).collect();
            let seq = Self::next(s);
            outs.push(Out {
                ev: HoldsEvent::Moved {
                    seq,
                    from,
                    to: key.clone(),
                },
                kinds,
                ended_kinds: HashMap::new(),
            });
        }
        let (mut opened, mut changed, mut left) = (Vec::new(), Vec::new(), Vec::new());
        // a pid gone and back between two flushes: its leave, then its new row, before the rest
        let mut reopened: Vec<(String, ParticipantKind, HoldRow)> = Vec::new();
        for (pid, c) in rows {
            self.looked.fetch_add(1, Ordering::Relaxed);
            // an end is ending this pid: its leave is the end's to apply, as one `Ended`
            let deferred = ending.is_none() && s.ending_pids.contains(&pid);
            let src = s.sources.get_mut(&id).expect("inserted above");
            let had = src.rows.get(&pid).cloned();
            match (had, c) {
                (_, Computed::Keep(until)) => {
                    if src.rows.contains_key(&pid) {
                        Self::set_due(s, id, &pid, Some(until));
                    }
                }
                (None, Computed::Gone(_)) => {}
                (Some(_), Computed::Gone(_)) if deferred => {}
                (Some(old), Computed::Gone(reason)) => {
                    src.rows.remove(&pid);
                    Self::clear_due(s, id, &pid);
                    match ending.as_deref_mut() {
                        Some(e) if e.takes(&pid) => e.gone(&pid, old.kind, &key),
                        _ => left.push((pid, old.kind, reason)),
                    }
                }
                (None, Computed::Row(row, due)) => {
                    let row = *row;
                    src.rows.insert(pid.clone(), row.clone());
                    Self::set_due(s, id, &pid, due);
                    opened.push(row);
                }
                (Some(old), Computed::Row(row, due)) => {
                    let row = *row;
                    // the same pid gone and back between two flushes: it left, and opened again
                    if old.since_ms != row.since_ms || old.kind != row.kind {
                        src.rows.insert(pid.clone(), row.clone());
                        reopened.push((pid.clone(), old.kind, row));
                    } else if let Some(patch) = old.patch_to(&row, step) {
                        let mut new = old.clone();
                        patch.apply(&mut new);
                        src.rows.insert(pid.clone(), new);
                        changed.push((pid.clone(), old.kind, patch));
                    }
                    Self::set_due(s, id, &pid, due);
                }
            }
        }
        let src_key = key;
        for (pid, kind, row) in reopened {
            let seq = Self::next(s);
            outs.push(Out {
                ev: HoldsEvent::Left {
                    seq,
                    key: src_key.clone(),
                    pid,
                    reason: LeaveReason::Left,
                },
                kinds: vec![kind],
                ended_kinds: HashMap::new(),
            });
            let seq = Self::next(s);
            let kinds = vec![row.kind];
            outs.push(Out {
                ev: HoldsEvent::Opened { seq, row },
                kinds,
                ended_kinds: HashMap::new(),
            });
        }
        for row in opened {
            let seq = Self::next(s);
            let kinds = vec![row.kind];
            outs.push(Out {
                ev: HoldsEvent::Opened { seq, row },
                kinds,
                ended_kinds: HashMap::new(),
            });
        }
        for (pid, kind, patch) in changed {
            let seq = if crate::beta_plant::planted("holds-seq-reuse") {
                s.seq
            } else {
                Self::next(s)
            };
            outs.push(Out {
                ev: HoldsEvent::Changed {
                    seq,
                    key: src_key.clone(),
                    pid,
                    patch,
                },
                kinds: vec![kind],
                ended_kinds: HashMap::new(),
            });
        }
        for (pid, kind, reason) in left {
            let seq = Self::next(s);
            outs.push(Out {
                ev: HoldsEvent::Left {
                    seq,
                    key: src_key.clone(),
                    pid,
                    reason,
                },
                kinds: vec![kind],
                ended_kinds: HashMap::new(),
            });
        }
        if s.sources.get(&id).is_some_and(|x| x.rows.is_empty()) {
            // a doc with no rows keeps no entry; its key is read again with its next row
            s.sources.remove(&id);
        }
    }

    fn next(s: &mut IndexState) -> u64 {
        s.seq += 1;
        s.seq
    }

    fn set_due(s: &mut IndexState, id: u64, pid: &str, due: Option<u64>) {
        Self::clear_due(s, id, pid);
        if let Some(t) = due {
            s.expiry.insert((t, id, pid.to_owned()));
            s.due.insert((id, pid.to_owned()), t);
        }
    }

    fn clear_due(s: &mut IndexState, id: u64, pid: &str) {
        if let Some(t) = s.due.remove(&(id, pid.to_owned())) {
            s.expiry.remove(&(t, id, pid.to_owned()));
        }
    }

    /// Every row `f` takes, sorted by space, path and pid.
    fn rows_for(sources: &BTreeMap<u64, Source>, f: &HoldsFilter) -> Vec<HoldRow> {
        let mut rows: Vec<HoldRow> = sources
            .values()
            .flat_map(|s| s.rows.values())
            .filter(|r| f.takes(r))
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            (&a.key.space, &a.key.path, &a.pid).cmp(&(&b.key.space, &b.key.path, &b.pid))
        });
        rows
    }

    /// The rows now (after a flush).
    pub fn snapshot(&self, now: u64, f: &HoldsFilter) -> HoldsSnapshot {
        let mut s = self.lock();
        let mut outs = Vec::new();
        self.flush_into(&mut s, now, &mut outs);
        Self::deliver(&mut s, &outs);
        HoldsSnapshot {
            seq: s.seq,
            rows: Self::rows_for(&s.sources, f),
        }
    }

    /// The rows counted (after a flush).
    pub fn counts(&self, now: u64, f: &HoldsFilter) -> HoldsCounts {
        let rows = self.snapshot(now, f).rows;
        let mut c = HoldsCounts {
            rows: rows.len(),
            ..HoldsCounts::default()
        };
        let (mut docs, mut pinned) = (HashSet::new(), HashSet::new());
        for r in &rows {
            c.held += usize::from(r.held);
            c.watchers += usize::from(r.watcher);
            match r.mode {
                HoldMode::Editing => c.editing += 1,
                HoldMode::Claiming => c.claiming += 1,
                HoldMode::Viewing => c.viewing += 1,
            }
            docs.insert(&r.key);
            if r.held {
                pinned.insert(&r.key);
            }
        }
        c.docs = docs.len();
        c.pinned_docs = pinned.len();
        let s = self.lock();
        c.held_waiting = s.held_waiting;
        c.held_skips = s.held_skips;
        c
    }

    /// A new subscriber: the rows now first (after a flush), then the deltas.
    pub fn subscribe(&self, now: u64, f: HoldsFilter) -> Receiver<HoldsEvent> {
        let mut s = self.lock();
        let mut outs = Vec::new();
        self.flush_into(&mut s, now, &mut outs);
        Self::deliver(&mut s, &outs);
        let (tx, rx) = sync_channel(self.config.roster_queue.max(1));
        let first = HoldsEvent::Snapshot {
            seq: s.seq,
            rows: Self::rows_for(&s.sources, &f),
        };
        // the queue is empty: the first event always fits
        let _ = tx.try_send(first);
        s.subs.push(Sub {
            filter: f,
            tx,
            resync: false,
        });
        rx
    }

    /// End `pid` and every participant whose `part_of` is `pid`, in every linked doc: one
    /// [`HoldsEvent::Ended`], after everything pending is sent. The end is a call, and may wait
    /// for a doc a call holds; it never holds the index while it waits, so a flush meanwhile
    /// goes on (leaving the ending pids' rows for the end). It takes the index's lock only to
    /// apply what it gathered.
    pub fn end(&self, pid: &str, reason: LeaveReason, now: u64) -> HoldsEnded {
        let helpers_too = !crate::beta_plant::planted("holds-end-skips-helpers");
        let target = pid.to_owned();
        let pick = |p: &Participant| {
            p.pid == target || (helpers_too && p.part_of.as_deref() == Some(target.as_str()))
        };
        // the plant: the index is held from the start, through every wait on a doc
        if crate::beta_plant::planted("holds-end-locks-first") {
            let mut s = self.lock();
            let pids = self.end_begin(&mut s, pid, helpers_too, now);
            let (pids, read) =
                self.end_in_docs(pids, &pick, reason, now, |more| s.ending_pids.extend(more));
            return self.end_apply(s, pid, reason, now, pids, read);
        }
        let pids = self.end_begin(&mut self.lock(), pid, helpers_too, now);
        let (pids, read) = self.end_in_docs(pids, &pick, reason, now, |more| {
            self.lock().ending_pids.extend(more);
        });
        self.end_apply(self.lock(), pid, reason, now, pids, read)
    }

    /// The end's start, under the index's lock: every change already pending is sent first (the
    /// flush tries the docs, never waits on one), so whatever an ending participant did before
    /// the end arrives before its `Ended`; then the ending pids are marked.
    fn end_begin(
        &self,
        s: &mut IndexState,
        pid: &str,
        helpers_too: bool,
        now: u64,
    ) -> BTreeSet<String> {
        let mut outs = Vec::new();
        self.flush_into(s, now, &mut outs);
        Self::deliver(s, &outs);
        Self::ending_pids_of(s, pid, helpers_too)
    }

    /// The pids the index holds rows of for `pid` and (with `helpers_too`) its helpers, marked
    /// as ending: a flush leaves their rows for the end from now on.
    fn ending_pids_of(s: &mut IndexState, pid: &str, helpers_too: bool) -> BTreeSet<String> {
        // a rollback's waiting row has no connection: the index's rows name them too
        let mut pids: BTreeSet<String> = BTreeSet::from([pid.to_owned()]);
        for src in s.sources.values() {
            for r in src.rows.values() {
                if r.pid == pid || (helpers_too && r.part_of.as_deref() == Some(pid)) {
                    pids.insert(r.pid.clone());
                }
            }
        }
        s.ending_pids.extend(pids.iter().cloned());
        pids
    }

    /// The end in the docs, without the index: every connection `pick` takes leaves (a doc a
    /// call holds is waited for), then each doc's rows of the ending pids are read. `more` gets
    /// the helpers found in the docs, as they are found.
    fn end_in_docs(
        &self,
        mut pids: BTreeSet<String>,
        pick: &dyn Fn(&Participant) -> bool,
        reason: LeaveReason,
        now: u64,
        mut more: impl FnMut(Vec<String>),
    ) -> (BTreeSet<String>, Vec<EndRead>) {
        let docs: Vec<(u64, Weak<dyn HoldSource>)> = self
            .reg
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        let live: Vec<(u64, Arc<dyn HoldSource>)> = docs
            .into_iter()
            .filter_map(|(id, w)| w.upgrade().map(|s| (id, s)))
            .collect();
        let mut befores: HashMap<u64, SourceRows> = HashMap::new();
        for (id, src) in &live {
            // the pids a doc ends are marked as ending before any of them leaves it
            let mut noted = |found: &[String]| {
                let new: Vec<String> = found
                    .iter()
                    .filter(|p| !pids.contains(*p))
                    .cloned()
                    .collect();
                if !new.is_empty() {
                    more(new.clone());
                    pids.extend(new);
                }
            };
            if let (_, Some(before)) = src.end_where(pick, reason, now, &mut noted) {
                befores.insert(*id, before);
            }
        }
        let named: Vec<String> = pids.iter().cloned().collect();
        let read = live
            .into_iter()
            .map(|(id, src)| (id, befores.remove(&id), src.end_rows(&named, now)))
            .collect();
        (pids, read)
    }

    /// The end applied, under the index's lock: what is pending first, then each doc's rows of
    /// the ending pids, then the one `Ended`.
    fn end_apply(
        &self,
        mut s: MutexGuard<'_, IndexState>,
        pid: &str,
        reason: LeaveReason,
        now: u64,
        pids: BTreeSet<String>,
        read: Vec<EndRead>,
    ) -> HoldsEnded {
        let mut outs = Vec::new();
        // everything pending first: the end comes after every earlier event
        self.flush_into(&mut s, now, &mut outs);
        let per_doc = crate::beta_plant::planted("holds-end-per-doc");
        if per_doc {
            // the plant: a leave a doc, as a flush would make them
            for p in &pids {
                s.ending_pids.remove(p);
            }
        }
        let mut ending = Ending {
            pids,
            ended: BTreeMap::new(),
            kinds: HashMap::new(),
        };
        for (id, before, rows) in read {
            // what an ending participant did before the end, sent ahead of its `Ended` (a doc held
            // when the end began is read here, once the end has it)
            if let Some(before) = before {
                self.apply(&mut s, id, before, &mut outs, None);
            }
            // a rollback's waiting row of an ending pid goes with it
            let rows = match rows {
                SourceRows::Rows { key, rows } => SourceRows::Rows {
                    key,
                    rows: rows
                        .into_iter()
                        .map(|(p, c)| match c {
                            Computed::Keep(_) if ending.takes(&p) => (p, Computed::Gone(reason)),
                            c => (p, c),
                        })
                        .collect(),
                },
                other => other,
            };
            let ends = if per_doc { None } else { Some(&mut ending) };
            self.apply(&mut s, id, rows, &mut outs, ends);
        }
        for p in &ending.pids {
            s.ending_pids.remove(p);
        }
        let ended: Vec<EndedPid> = ending
            .ended
            .into_iter()
            .map(|(pid, mut keys)| {
                keys.sort_by(|a, b| (&a.space, &a.path).cmp(&(&b.space, &b.path)));
                EndedPid { pid, keys }
            })
            .collect();
        let seq = if ended.is_empty() {
            None
        } else {
            let seq = Self::next(&mut s);
            outs.push(Out {
                ev: HoldsEvent::Ended {
                    seq,
                    pid: pid.to_owned(),
                    reason,
                    ended: ended.clone(),
                },
                kinds: Vec::new(),
                ended_kinds: ending.kinds,
            });
            Some(seq)
        };
        Self::deliver(&mut s, &outs);
        HoldsEnded { seq, ended }
    }

    /// Send `outs` to every subscriber their filter takes; one that owes a snapshot gets it
    /// (with room) instead.
    fn deliver(s: &mut IndexState, outs: &[Out]) {
        let IndexState {
            seq, sources, subs, ..
        } = s;
        let (seq, sources): (u64, &BTreeMap<u64, Source>) = (*seq, sources);
        subs.retain_mut(|sub| {
            if !sub.resync {
                for o in outs {
                    let Some(ev) = Self::for_filter(o, &sub.filter) else {
                        continue;
                    };
                    let ev = match ev {
                        Filtered::Ev(e) => *e,
                        Filtered::Resync => {
                            sub.resync = true;
                            break;
                        }
                    };
                    match sub.tx.try_send(ev) {
                        Ok(()) => {}
                        Err(TrySendError::Full(_)) => {
                            // the plant: the subscriber just misses what it can't take
                            if !crate::beta_plant::planted("holds-behind-no-snapshot") {
                                sub.resync = true;
                            }
                            break;
                        }
                        Err(TrySendError::Disconnected(_)) => return false,
                    }
                }
            }
            if sub.resync {
                let snap = HoldsEvent::Snapshot {
                    seq,
                    rows: Self::rows_for(sources, &sub.filter),
                };
                match sub.tx.try_send(snap) {
                    Ok(()) => sub.resync = false,
                    Err(TrySendError::Full(_)) => {}
                    Err(TrySendError::Disconnected(_)) => return false,
                }
            }
            true
        });
    }

    /// `o` as a subscriber with filter `f` gets it: the event, nothing, or a fresh snapshot (a
    /// move into or out of its space).
    fn for_filter(o: &Out, f: &HoldsFilter) -> Option<Filtered> {
        let ev = || Filtered::Ev(Box::new(o.ev.clone()));
        let kinds = || o.kinds.iter().any(|k| f.takes_kind(*k));
        match &o.ev {
            HoldsEvent::Snapshot { .. } => None,
            HoldsEvent::Opened { row, .. } => f.takes(row).then(ev),
            HoldsEvent::Changed { key, .. } | HoldsEvent::Left { key, .. } => {
                (f.takes_key(key) && kinds()).then(ev)
            }
            HoldsEvent::Closed { key, .. } => (f.takes_key(key) && kinds()).then(ev),
            HoldsEvent::Moved { from, to, .. } => {
                if !kinds() {
                    return None;
                }
                match (f.takes_key(from), f.takes_key(to)) {
                    (true, true) => Some(ev()),
                    (false, false) => None,
                    _ => Some(Filtered::Resync),
                }
            }
            HoldsEvent::Ended {
                seq,
                pid,
                reason,
                ended,
            } => {
                let ended: Vec<EndedPid> = ended
                    .iter()
                    .filter(|e| o.ended_kinds.get(&e.pid).map_or(true, |k| f.takes_kind(*k)))
                    .map(|e| EndedPid {
                        pid: e.pid.clone(),
                        keys: e.keys.iter().filter(|k| f.takes_key(k)).cloned().collect(),
                    })
                    .filter(|e| !e.keys.is_empty())
                    .collect();
                (!ended.is_empty()).then(|| {
                    Filtered::Ev(Box::new(HoldsEvent::Ended {
                        seq: *seq,
                        pid: pid.clone(),
                        reason: *reason,
                        ended,
                    }))
                })
            }
        }
    }
}

enum Filtered {
    Ev(Box<HoldsEvent>),
    Resync,
}

/// One doc an end read: its id, the ending pids' rows just before the end (when it had
/// some), and their rows after it.
type EndRead = (u64, Option<SourceRows>, SourceRows);

/// The participants an end is ending, and what of them went.
struct Ending {
    pids: BTreeSet<String>,
    ended: BTreeMap<String, Vec<DocKey>>,
    kinds: HashMap<String, ParticipantKind>,
}

impl Ending {
    fn takes(&self, pid: &str) -> bool {
        self.pids.contains(pid)
    }

    fn gone(&mut self, pid: &str, kind: ParticipantKind, key: &DocKey) {
        self.kinds.insert(pid.to_owned(), kind);
        let keys = self.ended.entry(pid.to_owned()).or_default();
        if !keys.contains(key) {
            keys.push(key.clone());
        }
    }
}
