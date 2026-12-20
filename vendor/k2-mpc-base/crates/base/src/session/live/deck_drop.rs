//! **Deleted elements of a keyed doc are dropped** (`docs/SESSIONS.md`, "Deleted elements of a
//! keyed doc are dropped"). A keyed doc that isn't a table counts every element of its list
//! roots, live or deleted, toward its live size limit ([`Config::keyed_max_entries`]), so a doc
//! whose parts are deleted and added again fills the limit with parts nobody sees. For the list
//! roots its pack opts in ([`Pack::droppable_roots`]), the kit drops them, as a table's owner does
//! with `rows drop-deleted`:
//!
//! - **When.** At a tick ([`Session::history_tick`], at [`Config::history_tick_ms`]), once the
//!   droppable elements and the fields keyed by them ([`Pack::composite`]) reach
//!   [`DROP_SHARE_PERCENT`] of the doc's limit. Each drop frees at least that share, so the drops
//!   a doc makes are at most its churn over that share, and so are the versions they cut.
//! - **Which.** A deleted element nothing in memory can bring back: on no one's undo or redo
//!   stack, not named by a change waiting for approval, and deleted no later than every base
//!   still held (a read base `write --base` may name, and the version an app has the file open
//!   at, an outside save's merge base). The others wait for a later tick.
//! - **How.** One change by `kit:drop` ([`DROP_PID`], a client of its own, member-less as an
//!   outside save's): each element's [`ListOp::Drop`], each of its fields deleted, and for a
//!   root with tagged keys the dropper's retired marks ([`crate::mint::marks_for_drops`]) of the
//!   tags that can still mint ([`mints_again`]), so a minter never takes a dropped key again. A
//!   dropped key of any other tag is marked nowhere, and the change deletes the mark of each tag
//!   that can't mint again (the **fold**): the marks follow the writers that can still mint,
//!   never every connection that ever did. A `BeforeDrop` version of the doc is cut first,
//!   under the ordinary retention. The change is on no stack; an undo or revert that would write
//!   under a dropped key answers `dropped`, naming the drop and that version.
//! - **Back again.** A version restore or an outside save that holds a dropped element gives it
//!   a fresh key ([`Pack::rekey_dropped`]): never an insert of the dropped key. A save finds one
//!   by the doc alone, a key the doc doesn't know ([`Session::rekey_save`]), and reads one mark
//!   only, the outside participant's own.
//!
//! **Key counters** ([`Pack::counter_keys`]) live here too: a raise is never refused by a
//! change's base, and never lowers the counter ([`Session::counters_up`]).

use std::collections::{BTreeMap, HashSet};

use super::grid::{befores_of, restore_edits, ElemRestores, Made};
use super::*;
use crate::elem::{Key, KeyedRoot, KeyedState, ListOp, MapOp, Value};
use crate::mint::{mark_tag, marks_for_drops, retired_mark, TaggedKey, WriterTag, MARK_PREFIX};
use crate::session::pack::{counter_value, elem_of_map_key, is_counter};
use crate::store::{ApprovalState, ElemFacet, ElemOpKind};
use crate::table;

/// The participant that drops a keyed doc's deleted elements: it has its own client per doc.
pub const DROP_PID: &str = "kit:drop";

/// The share of a keyed doc's live size limit, in percent, its droppable elements and their
/// fields reach before the kit drops them.
pub const DROP_SHARE_PERCENT: usize = 10;

/// Whether a key may still be minted under `tag` in this doc. The drop marks a dropped key of
/// such a tag (a minter never takes it again), and folds the mark of any other tag. The owners
/// must be built (`Session::owners`). True when any of these holds:
///
/// - **An owned writer's** (an owner row: the import, the outside participant, an agent, a
///   person with a writer of their own, the kit's own). A later connection may be handed it.
/// - **A present member holds it** (its handle, a writer of its own or shared): it mints now,
///   by itself, with no lock (`client/src/mint.ts`).
/// - **A row of this load's person-device writers, not retired**
///   (`Writers::may_hand_out`). Held, parked or free, it may go to a connection
///   again: a reclaim naming its lease keeps it whatever the park says (the kept branch of
///   [`Session::pick_person_writer`] checks no expiry), and a released row, or a parked one past
///   [`Config::person_writer_park_ms`], is re-let to its person's next tab on that device under
///   the same id, past the cap as a handle again.
///
/// Nothing else mints. [`Session::mint_key`] and the writer-tag rule need a present member whose
/// handle is that tag, and refuse another tag's insert (`KeyNotOwn`). A handle from an earlier
/// load is never kept: its row was never written and the load holds none, so its reclaim is
/// told the version the load began at and gets another id. A join with no device key gets a
/// fresh handle each time.
pub(super) fn mints_again(st: &State, tag: WriterTag) -> bool {
    let c = tag.client();
    let owned = st.owners.as_ref().is_some_and(|o| o.contains_key(&c));
    let present = st.members.iter().any(|m| m.client == c);
    owned || present || st.writers.may_hand_out(c)
}

/// Whether the drop folds (deletes) the mark of `tag`: it can't mint again ([`mints_again`]).
fn folds(st: &State, tag: WriterTag) -> bool {
    if crate::beta_plant::planted("folds-a-mintable-tag") {
        // the plant: a handle of this load that has left reads as one that can't mint
        let c = tag.client();
        return !st.owners.as_ref().is_some_and(|o| o.contains_key(&c))
            && !st.members.iter().any(|m| m.client == c);
    }
    !mints_again(st, tag)
}

/// Whether list `root` of `live` knows `k`, live or deleted: a key it doesn't was never in it,
/// or a drop forgot it.
fn knows(live: &KeyedState, root: &str, k: &Key) -> bool {
    live.roots.iter().any(|(r, x)| {
        r == root
            && matches!(x, KeyedRoot::List { live, hidden, .. }
                if hidden.contains_key(k) || live.iter().any(|(y, _)| y == k))
    })
}

/// Whether `edits` insert, into a list root `pick` takes, a key `hit` takes.
fn inserts_any(
    edits: &[Edit],
    pick: impl Fn(&str) -> bool,
    hit: impl Fn(&str, &Key) -> bool,
) -> bool {
    edits.iter().any(|e| match e {
        Edit::List { root, ops } if pick(root.as_str()) => ops
            .iter()
            .any(|o| matches!(o, ListOp::Insert { key, .. } if hit(root.as_str(), key))),
        _ => false,
    })
}

/// What a drop takes: elements by list root, and their fields by map root.
#[derive(Default)]
struct DropPlan {
    elems: Vec<(String, Key)>,
    fields: Vec<(String, String)>,
}

impl DropPlan {
    fn len(&self) -> usize {
        self.elems.len() + self.fields.len()
    }
}

impl Session {
    /// The tick's drop: deleted elements of the opted-in roots that nothing can bring back,
    /// once they and their fields reach [`DROP_SHARE_PERCENT`] of the doc's limit. Returns the
    /// drop's change, if it made one.
    pub(super) fn drop_tick(&self, st: &mut State, now: u64) -> Result<Option<Seq>> {
        let roots = self.pack.droppable_roots();
        if roots.is_empty()
            || !self.structured
            || table::is_table(&self.schema)
            || st.declined.is_some()
            || crate::beta_plant::planted("no-kit-drop")
        {
            return Ok(None);
        }
        let live = self.live_state(st)?;
        let mut plan = self.drop_candidates(&live, roots, |_, _| true);
        let share = self.keyed_limit().limit.saturating_mul(DROP_SHARE_PERCENT) / 100;
        let threshold = share.max(1);
        if plan.len() < threshold {
            return Ok(None);
        }
        // what may still come back stays
        let held = self.drop_holds(st, roots)?;
        let base = self.held_base(st, now)?;
        let store = self.store(st)?.clone();
        let mut keep: HashSet<(String, Key)> = HashSet::new();
        for (root, k) in &plan.elems {
            let named = held.contains(&(root.clone(), k.clone()));
            let deleted_at = store
                .elem_write(self.doc_id, root, k.as_str(), ElemFacet::Existence)?
                .map_or(0, |w| w.seq);
            let based = base.is_some_and(|b| deleted_at > b);
            if named || (based && !crate::beta_plant::planted("drop-ignores-bases")) {
                keep.insert((root.clone(), k.clone()));
            }
        }
        if !keep.is_empty() {
            plan = self.drop_candidates(&live, roots, |r, k| {
                !keep.contains(&(r.to_owned(), k.clone()))
            });
        }
        drop(live);
        if plan.len() < threshold || plan.elems.is_empty() {
            return Ok(None);
        }
        self.commit_drop(st, plan, now).map(Some)
    }

    /// The deleted elements of `roots` that `take` accepts, with every field keyed by them.
    fn drop_candidates(
        &self,
        live: &KeyedState,
        roots: &[&str],
        take: impl Fn(&str, &Key) -> bool,
    ) -> DropPlan {
        let mut plan = DropPlan::default();
        let mut gone: HashSet<(&str, &Key)> = HashSet::new();
        for (root, r) in &live.roots {
            let KeyedRoot::List { hidden, .. } = r else {
                continue;
            };
            if !roots.contains(&root.as_str()) {
                continue;
            }
            for k in hidden.keys().filter(|k| take(root, k)) {
                plan.elems.push((root.clone(), k.clone()));
                gone.insert((root.as_str(), k));
            }
        }
        let composite = self.pack.composite();
        for (root, r) in &live.roots {
            let KeyedRoot::Map(m) = r else {
                continue;
            };
            if !composite
                .iter()
                .any(|(mr, lr)| *mr == root.as_str() && roots.contains(lr))
            {
                continue;
            }
            for key in m.keys() {
                if let Some((list, k)) = elem_of_map_key(composite, root, key) {
                    if gone.contains(&(list, &k)) {
                        plan.fields.push((root.clone(), key.clone()));
                    }
                }
            }
        }
        plan
    }

    /// The elements of `roots` something in memory may still bring back: each one a change on
    /// an undo or redo stack, or a change waiting for approval, deleted. Reversing that change
    /// (an undo, a redo of an undo, a decline's revert) restores it. Any other op such a change
    /// made on it (its insert, a field) doesn't hold it: reversing that after the drop answers
    /// `dropped`.
    fn drop_holds(&self, st: &State, roots: &[&str]) -> Result<HashSet<(String, Key)>> {
        let store = self.store(st)?.clone();
        let mut seqs: Vec<Seq> = st
            .hist
            .values()
            .flat_map(|h| h.undo.iter().chain(h.redo.iter()).map(|b| b.seq))
            .filter(|_| !crate::beta_plant::planted("drop-ignores-stacks"))
            .collect();
        for (seq, a) in store.approvals(self.doc_id)? {
            if a.state == ApprovalState::Pending
                && !crate::beta_plant::planted("drop-ignores-approvals")
            {
                seqs.push(seq);
            }
        }
        seqs.sort_unstable();
        seqs.dedup();
        let mut out = HashSet::new();
        for seq in seqs {
            let Some(rec) = store.revert_record(self.doc_id, seq)? else {
                continue;
            };
            for r in rec
                .elems
                .iter()
                .filter(|r| roots.contains(&r.root.as_str()))
            {
                for o in r.ops.iter().filter(|o| o.kind == ElemOpKind::Delete) {
                    if let Ok(k) = Key::new(o.key.as_str()) {
                        out.insert((r.root.clone(), k));
                    }
                }
            }
        }
        Ok(out)
    }

    /// The oldest base still held: the read bases a `write --base` may name, and the version an
    /// app has the file open at (an outside save's merge base). An element deleted after it may
    /// be named live by it, so it waits.
    fn held_base(&self, st: &mut State, now: u64) -> Result<Option<Seq>> {
        self.prune_read_bases(st, now);
        let reads = st.read_bases.iter().map(|b| b.version).min();
        let pinned = self.pin_checked(st)?.map(|p| p.version);
        Ok(reads.into_iter().chain(pinned).min())
    }

    /// A kit participant's (`pid`'s) client in this doc, made once and owned in the store.
    fn kit_client(&self, st: &mut State, pid: &str) -> Result<ClientId> {
        let store = self.store(st)?.clone();
        let c = match store.client_owned_by(self.doc_id, pid)? {
            Some(c) => c,
            None => {
                let c = fresh_client(&store, self.doc_id, |c| Self::id_taken(st, c))?;
                store.set_client_as(self.doc_id, c, pid, st.wa())?;
                c
            }
        };
        if let Some(o) = st.owners.as_mut() {
            o.insert(c, pid.to_owned());
        }
        Ok(c)
    }

    /// The drop as one change by `kit:drop`, after a `BeforeDrop` version: the elements, their
    /// fields, the retired marks of the tags that can still mint and the fold of the others'.
    /// Committed as an outside save is, with no member: on no stack, its events, the live view,
    /// the size count and the replica kept in step.
    fn commit_drop(&self, st: &mut State, plan: DropPlan, now: u64) -> Result<Seq> {
        // the owners, for which tags can still mint ([`mints_again`])
        self.owners(st)?;
        let client = self.kit_client(st, DROP_PID)?;
        let dropper = WriterTag::of(client)
            .ok_or_else(|| SessionError::BadEdit(format!("client {client} has no writer tag")))?;
        let mut edits = Vec::new();
        let mut list_roots: Vec<&str> = plan.elems.iter().map(|(r, _)| r.as_str()).collect();
        list_roots.dedup();
        for root in &list_roots {
            let ops: Vec<ListOp> = plan
                .elems
                .iter()
                .filter(|(r, _)| r.as_str() == *root)
                .map(|(_, k)| ListOp::Drop { key: k.clone() })
                .collect();
            edits.push(Edit::List {
                root: (*root).to_owned(),
                ops,
            });
        }
        let mut by_map: BTreeMap<&str, Vec<MapOp>> = BTreeMap::new();
        for (root, key) in &plan.fields {
            by_map
                .entry(root.as_str())
                .or_default()
                .push(MapOp::Delete { key: key.clone() });
        }
        for (root, ops) in by_map {
            edits.push(Edit::Map {
                root: root.to_owned(),
                ops,
            });
        }
        // the dropper's retired marks, in the same change: a minter never takes a dropped key
        if let Some(m) = self.pack.mint_marks() {
            let marks = st.doc.map(m)?;
            let mut ops = Vec::new();
            if !crate::beta_plant::planted("drop-writes-no-marks") {
                for (root, _) in self.pack.tagged_keys() {
                    // only a tag that can still mint: any other never takes a key again
                    let keys = plan
                        .elems
                        .iter()
                        .filter(|(r, _)| r.as_str() == *root)
                        .map(|(_, k)| k)
                        .filter(|k| TaggedKey::parse(k).is_some_and(|t| mints_again(st, t.tag())));
                    ops.extend(marks_for_drops(
                        root,
                        keys,
                        dropper,
                        marks.iter().map(|(k, v)| (k.as_str(), v)),
                    ));
                }
            }
            // the fold: the mark of a tag that can't mint again goes, so the marks follow the
            // writers that can. One an outside save or a restore brings back (`counters_back`,
            // `counters_up` keep marks from going down) is folded again at the next drop: it
            // guards a tag that mints nothing, so until then it costs one entry. A mark this
            // change sets is never folded in it
            if !crate::beta_plant::planted("marks-never-folded") {
                let set: HashSet<String> = ops
                    .iter()
                    .filter_map(|o| match o {
                        MapOp::Set { key, .. } => Some(key.clone()),
                        _ => None,
                    })
                    .collect();
                for key in marks
                    .keys()
                    .filter(|k| k.starts_with(MARK_PREFIX) && !set.contains(*k))
                {
                    if mark_tag(key).is_some_and(|t| folds(st, t)) {
                        ops.push(MapOp::Delete { key: key.clone() });
                    }
                }
            }
            if !ops.is_empty() {
                edits.push(Edit::Map {
                    root: m.to_owned(),
                    ops,
                });
            }
        }
        let (elements, fields) = (plan.elems.len(), plan.fields.len());
        // the doc as it is, dropped elements' fields included: retention keeps it as it keeps
        // any version the kit cut
        let snap = self.snapshot(st)?;
        let version = Self::version_of(st, st.version, VersionReason::BeforeDrop, None, snap, now);
        let cut = self.cut_with_authors(st, version);
        let Some(seq) =
            self.commit_kit(st, DROP_PID, client, &edits, vec![cut], "drop-deleted", now)?
        else {
            return Ok(st.version);
        };
        self.emit(AuditEvent::DroppedDeleted {
            key: st.key.clone(),
            by: DROP_PID.to_owned(),
            seq,
            rows: elements,
            cols: 0,
            cells: fields,
        });
        Ok(seq)
    }

    /// One change by a kit participant (`pid`, its own `client`) with no member, committed as
    /// an outside save is: `edits` applied, the `versions` (cut of the doc as it is) with it, on
    /// no stack, its events, the live view, the size count and the replica kept in step.
    /// `None`: the edits changed nothing.
    #[allow(clippy::too_many_arguments)]
    fn commit_kit(
        &self,
        st: &mut State,
        pid: &str,
        client: ClientId,
        edits: &[Edit],
        versions: Vec<Cut>,
        verb: &str,
        now: u64,
    ) -> Result<Option<Seq>> {
        let before_seq = st.version;
        let befores = befores_of(&st.doc, edits)?;
        let made = match st.doc.edit_applied(client, edits) {
            Ok(m) => m,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        let Some(update) = made.update else {
            return Ok(None);
        };
        let a = self.structured_applied(
            st,
            Made {
                writer: pid,
                update,
                stream: made.applied,
            },
            edits,
            &befores,
            &ElemRestores::new(),
        );
        let a = match a {
            Ok(a) => a,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let native = match self.native_pending(st, 1) {
            Ok(n) => n,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let body = match native.as_ref().and_then(|(_, p)| p.first().copied()) {
            Some(at) => EntryBody::Native(crate::store::NativeRef { at }),
            None => EntryBody::Yrs(a.update.clone()),
        };
        let entry = LogEntry {
            author: pid.to_owned(),
            client,
            at_ms: now,
            via: "kit".to_owned(),
            body,
            on_behalf_of: None,
        };
        let mut info = ChangeInfo::new(ChangeKind::Edit, pid, "kit", now);
        info.elems = a.counts.clone();
        info.verb = Some(verb.to_owned());
        let change = NewChange {
            info,
            record: RevertRecord {
                author: pid.to_owned(),
                on_behalf_of: None,
                at_ms: now,
                roots: Vec::new(),
                elems: a.elems.clone(),
            },
            span: None,
            provenance: Vec::new(),
            authored: None,
            row_marks: Vec::new(),
            col_remap: false,
            note_rows: Vec::new(),
            blob_refs: BlobRefScan::of(self.pack.blob_ref_roots()),
            // on no stack: no undo step of its own
            step_windows: Vec::new(),
        };
        let records = native.map(|(r, _)| r);
        // a kit participant's own writer, member-less: no mark, never the shared writer
        let mut landed = false;
        let seqs = match self.commit_rows(
            st,
            std::slice::from_ref(&entry),
            std::slice::from_ref(&change),
            &versions,
            &[],
            crate::store::By::default(),
            records.as_deref(),
            &mut landed,
        ) {
            Ok(s) => s,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let seq = *seqs.first().expect("one change");
        if let Some(ix) = st.reverts.as_mut() {
            ix.bind(&seqs);
        }
        if let Some(c) = st.disk.as_mut().and_then(|d| d.catch_up.as_mut()) {
            c.push(a.update.clone());
        }
        for x in &a.stream {
            Self::broadcast(
                st,
                ChangeEvent {
                    version: seq,
                    pid: pid.to_owned(),
                    client,
                    via: "kit".to_owned(),
                    root: x.root().to_owned(),
                    hunks: Vec::new(),
                    at_ms: now,
                    on_behalf_of: None,
                    applied: x.clone(),
                    hidden: Vec::new(),
                    kind: ChangeKind::Edit,
                    turn: None,
                    verb: Some(verb.to_owned()),
                    kept_pairs: Vec::new(),
                },
            );
        }
        self.grid_size_after(st, &a.stream);
        st.version = seq;
        // the doc after a change that cut a version shows what that version shows (a version
        // holds the live elements): no idle version is owed for it
        if !versions.is_empty() {
            st.last_version_seq = seq;
        }
        st.log_entries += 1;
        st.log_bytes += entry.body.yrs_len();
        st.state_bytes += entry.body.yrs_len();
        st.authors.push_back((seq, pid.to_owned()));
        if st.authors.len() > AUTHORS_KEPT {
            st.authors.pop_front();
        }
        self.view_after(
            st,
            before_seq,
            seq,
            &a.stream,
            &[],
            super::verb_state::ChangeFrom::Outside,
        );
        self.flush_watch(st);
        self.grid_presence_after(st, None, &a.stream, now);
        self.elem_presence_after(st, Some(&a.stream));
        // a doc that rendered the file may still (a drop removes no shown element): the
        // replica follows it, else the next write-back finds out
        if let Err(e) = self.resync_if_synced(st) {
            self.disk_error(st, "re-syncing the disk replica", e);
        }
        Self::mark_dirty(st, now);
        self.maybe_compact(st);
        Ok(Some(seq))
    }

    /// Who dropped a keyed doc's element (`root`/`key`, or a field of it), and the version cut
    /// just before, for an undo's or revert's `dropped` conflict: `kit:drop in change N; version
    /// V holds the doc before it`. Empty when the records have left the window.
    pub(super) fn dropped_in(&self, st: &State, root: &str, key: &str) -> Result<String> {
        let (list, k) = match elem_of_map_key(self.pack.composite(), root, key) {
            Some((l, k)) => (l.to_owned(), k),
            None => match Key::new(key) {
                Ok(k) => (root.to_owned(), k),
                Err(_) => return Ok(String::new()),
            },
        };
        let store = self.store(st)?;
        let mut by = None;
        for (seq, rec) in store.revert_records(self.doc_id)? {
            let hit = rec.elems.iter().any(|r| {
                r.root == list
                    && r.ops
                        .iter()
                        .any(|o| o.kind == ElemOpKind::Drop && o.key == k.as_str())
            });
            if hit {
                by = Some((seq, rec.author));
                break;
            }
        }
        let Some((change, author)) = by else {
            return Ok(String::new());
        };
        let version = store
            .version_infos(self.doc_id)?
            .into_iter()
            .filter(|v| v.reason == VersionReason::BeforeDrop && v.seq < change)
            .max_by_key(|v| v.seq)
            .map(|v| v.id);
        Ok(match version {
            Some(v) => format!("{author} in change {change}; version {v} holds the doc before it"),
            None => format!("{author} in change {change}"),
        })
    }

    /// `content` (a version a restore brings back) with each element a drop removed under a
    /// fresh key ([`Pack::rekey_dropped`], minted by `client`): a key of an opted-in root the
    /// live doc doesn't know (a version holds no key the doc never had).
    pub(super) fn rekey_content(
        &self,
        live: &KeyedState,
        content: &mut [(String, Neutral)],
        client: ClientId,
    ) -> Result<Vec<(String, Key, Key)>> {
        let roots = self.pack.droppable_roots();
        if roots.is_empty() || crate::beta_plant::planted("restore-without-rekey") {
            return Ok(Vec::new());
        }
        let mut dropped = Vec::new();
        for (root, n) in content.iter() {
            if let (true, Neutral::List(l)) = (roots.contains(&root.as_str()), n) {
                for (k, _) in l {
                    if !knows(live, root, k) {
                        dropped.push((root.clone(), k.clone()));
                    }
                }
            }
        }
        if dropped.is_empty() {
            return Ok(Vec::new());
        }
        let minter = WriterTag::of(client)
            .ok_or_else(|| SessionError::BadEdit(format!("client {client} has no writer tag")))?;
        let view = View::new(live.clone());
        self.pack
            .rekey_dropped(&view, content, &dropped, minter)
            .map_err(SessionError::Declined)
    }

    /// An outside save's `edits` with each element a drop removed under a fresh key. A save
    /// holds one when it inserts, into an opted-in root with tagged keys, a key the doc doesn't
    /// know (neither live nor deleted: a drop forgot it), unless the key is the outside
    /// participant's own and above its retired mark. The save is made whole (the live doc with
    /// the edits), re-keyed ([`Pack::rekey_dropped`], minted by the outside participant), and
    /// made edits again by identity.
    ///
    /// **The doc decides, never the marks**, but for one tag. A dropped key of a tag that
    /// can't mint again has no mark ([`mints_again`]: the drop marks nothing for it, and folds its
    /// old mark), so a key the doc doesn't know is taken for a dropped one, whoever's tag it
    /// has (an untagged one too); re-keying a new one costs nothing but its key. The outside
    /// participant's own keys are the exception: they are what a save's new elements get, so a
    /// key of that tag the doc doesn't know is new unless at or below its mark. That one mark is
    /// exact: the outside participant's writer is owned, and an owned writer's marks never fold.
    pub(super) fn rekey_save(&self, st: &mut State, edits: Vec<Edit>) -> Result<Vec<Edit>> {
        let roots = self.pack.droppable_roots();
        if roots.is_empty() || crate::beta_plant::planted("restore-without-rekey") {
            return Ok(edits);
        }
        let tagged = self.pack.tagged_keys();
        let pick = |root: &str| roots.contains(&root) && tagged.iter().any(|(r, _)| *r == root);
        if !inserts_any(&edits, pick, |_, _| true) {
            return Ok(edits);
        }
        let live = st.doc.keyed_state()?;
        let marks = match self.pack.mint_marks() {
            Some(m) => st.doc.map(m)?,
            None => BTreeMap::new(),
        };
        let mark = |root: &str, t: &TaggedKey<'_>| {
            retired_mark(
                marks.iter().map(|(x, v)| (x.as_str(), v)),
                root,
                t.prefix(),
                t.tag(),
            )
        };
        // the outside participant's tag, when it has a writer (none yet: no key carries it)
        let external = match st.disk.as_ref().and_then(|d| d.external_client) {
            Some(c) => Some(c),
            None => {
                let store = self.store(st)?;
                store.client_owned_by(self.doc_id, crate::session::EXTERNAL_PID)?
            }
        };
        let external = external.and_then(WriterTag::of);
        let by_marks = crate::beta_plant::planted("save-rekeys-by-marks");
        let dropped = |root: &str, k: &Key| {
            let t = TaggedKey::parse(k);
            if by_marks {
                // the plant: a key at or below its writer's mark, as before the fold
                return t.is_some_and(|t| t.n() <= mark(root, &t));
            }
            if knows(&live, root, k) {
                return false;
            }
            match t {
                Some(t) if Some(t.tag()) == external => t.n() <= mark(root, &t),
                _ => true,
            }
        };
        if !inserts_any(&edits, pick, dropped) {
            return Ok(edits);
        }
        let mut whole = self.live_with(st, &edits)?;
        let client = self.external_client(st)?;
        self.rekey_content(&live, &mut whole, client)?;
        self.normalize(restore_edits(&live, &whole, false))
    }

    /// `edits` with each write that would lower a pack's key counter ([`Pack::counter_keys`],
    /// and the retired marks) kept from lowering it: a set to a value that isn't a decimal number
    /// above the live one sets the live value instead, and a delete is left out. Run under the
    /// session lock, on the doc about to apply them, so a counter only ever goes up whatever the
    /// change was computed on (one writer applies every change, on either engine:
    /// last-writer-wins never meets two raises at once). A set stays a set, so a change makes as
    /// many writes as it would have (a delete makes none). A member's change only: an outside
    /// save applies as it is (the disk replica takes its own edits, write for write).
    pub(super) fn counters_up(&self, doc: &Doc, edits: Vec<Edit>) -> Result<Vec<Edit>> {
        let decl = self.pack.counter_keys();
        // the retired marks are counters too: a restore of a version cut before a drop never
        // takes them back
        let marks = self.pack.mint_marks();
        if (decl.is_empty() && marks.is_none()) || crate::beta_plant::planted("counter-lowered") {
            return Ok(edits);
        }
        let counter = |root: &str, key: &str| marks == Some(root) || is_counter(decl, root, key);
        let mut out = Vec::with_capacity(edits.len());
        for e in edits {
            match e {
                Edit::Map { root, ops }
                    if marks == Some(root.as_str()) || decl.iter().any(|(r, _)| *r == root) =>
                {
                    let m = doc.map(&root)?;
                    let ops: Vec<MapOp> = ops
                        .into_iter()
                        .filter_map(|o| match o {
                            MapOp::Set { key, value } if counter(&root, &key) => {
                                let live = m.get(&key);
                                let value = match counter_value(Some(&value)) > counter_value(live)
                                {
                                    true => value,
                                    false => live.cloned().unwrap_or(value),
                                };
                                Some(MapOp::Set { key, value })
                            }
                            MapOp::Delete { key } if counter(&root, &key) => None,
                            o => Some(o),
                        })
                        .collect();
                    if !ops.is_empty() {
                        out.push(Edit::Map { root, ops });
                    }
                }
                e => out.push(e),
            }
        }
        Ok(out)
    }
}

/// The participant that puts back a key counter an outside save lowered: it has its own client
/// per doc.
pub const COUNTERS_PID: &str = "kit:counters";

impl Session {
    /// The doc's key counters ([`Pack::counter_keys`]) and retired marks ([`Pack::mint_marks`])
    /// with their values, as `(root, key, value)`: what an outside save must leave at least as
    /// high ([`Session::counters_back`]).
    pub(super) fn counters_now(&self, st: &State) -> Result<Vec<(String, String, Value)>> {
        let decl = self.pack.counter_keys();
        let marks = self.pack.mint_marks();
        if (decl.is_empty() && marks.is_none()) || table::is_table(&self.schema) {
            return Ok(Vec::new());
        }
        let mut roots: Vec<&str> = decl.iter().map(|(r, _)| *r).chain(marks).collect();
        roots.sort_unstable();
        roots.dedup();
        let mut out = Vec::new();
        for r in roots {
            for (k, v) in st.doc.map(r)? {
                if marks == Some(r) || is_counter(decl, r, &k) {
                    out.push((r.to_owned(), k, v));
                }
            }
        }
        Ok(out)
    }

    /// After an outside save: each counter the save took below its value before it (`before`,
    /// [`Session::counters_now`]), or took out, set back to that value, in one change by
    /// `kit:counters` ([`COUNTERS_PID`], member-less as the drop's). The save itself applies as
    /// it is (the disk replica takes its own edits, write for write); this change comes after it,
    /// so the doc is past the version the file was synced at and the next write-back follows.
    /// A file that carries a counter at an older value (an app that opened it before later adds)
    /// would otherwise take it back, and a minter would take its keys again; a save on unwritten
    /// changes would take the retired marks a drop wrote since.
    pub(super) fn counters_back(
        &self,
        st: &mut State,
        before: Vec<(String, String, Value)>,
        now: u64,
    ) -> Result<Option<Seq>> {
        if before.is_empty() || crate::beta_plant::planted("counters-not-put-back") {
            return Ok(None);
        }
        let mut by_root: BTreeMap<String, Vec<MapOp>> = BTreeMap::new();
        let mut maps: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
        for (root, key, value) in before {
            if !maps.contains_key(&root) {
                let m = st.doc.map(&root)?;
                maps.insert(root.clone(), m);
            }
            let now_v = maps[&root].get(&key);
            if now_v.is_none() || counter_value(now_v) < counter_value(Some(&value)) {
                by_root
                    .entry(root)
                    .or_default()
                    .push(MapOp::Set { key, value });
            }
        }
        if by_root.is_empty() {
            return Ok(None);
        }
        let edits: Vec<Edit> = by_root
            .into_iter()
            .map(|(root, ops)| Edit::Map { root, ops })
            .collect();
        let client = self.kit_client(st, COUNTERS_PID)?;
        self.commit_kit(
            st,
            COUNTERS_PID,
            client,
            &edits,
            Vec::new(),
            "counters-kept",
            now,
        )
    }
}
