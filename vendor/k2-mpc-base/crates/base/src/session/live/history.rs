//! History on a live text doc: versions (automatic cuts, named, retention), the
//! history reads (`log`, `diff --version`, `show --version`), `restore`, and `revert` with
//! its window. A child of `live`, so it works on the session's own state.
//!
//! These are session methods, not tool verbs: they return structured values (a host's CLI
//! renders `log` its own way) and need rights the text tools don't (history, owner). The
//! `tools` module stays the pure text verbs.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::super::record_check;
use super::*;
use crate::beta_plant::planted;
use crate::store::{
    window_plan_keeping, Carry, Namer, Order, Retention, RevertWindow, StoreError, VersionId,
    VersionInfo,
};

/// From how many names in a doc [`Named::many`] says how many there are.
pub const MANY_NAMES: usize = 100;

/// What naming a version gave ([`Session::name_version_counted`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Named {
    pub version: VersionId,
    /// The doc's named versions, this one included, when there are [`MANY_NAMES`] or more: they
    /// stay until somebody takes the name off ([`Session::remove_version_name`]), so a host may
    /// want to say so. Never a refusal.
    pub many: Option<ManyNames>,
}

/// A doc's named versions ([`Named::many`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ManyNames {
    pub count: usize,
    /// What they take in the store.
    pub bytes: u64,
}

/// `log` filters. `Default` lists everything, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LogQuery {
    /// `--by <pid>`: changes by this participant, versions with them among the authors.
    pub by: Option<String>,
    /// `--since`: items at or after this time (host clock, ms).
    pub since_ms: Option<u64>,
    /// `-n`: at most this many items.
    pub limit: Option<usize>,
    /// `--on-behalf-of <pid>`: changes made for this person (versions are left out).
    pub on_behalf_of: Option<String>,
    /// `--pending`: on-behalf changes still waiting for approval (versions are left out).
    pub pending: bool,
    /// `--pending --all` (`approvals --all`, v0.9.2): with `pending`, every on-behalf
    /// change with an approval record, settled ones too (approved, declined).
    pub settled: bool,
}

impl LogQuery {
    pub fn by(self, pid: impl Into<String>) -> Self {
        Self {
            by: Some(pid.into()),
            ..self
        }
    }
    pub fn since_ms(self, at: u64) -> Self {
        Self {
            since_ms: Some(at),
            ..self
        }
    }
    pub fn limit(self, n: usize) -> Self {
        Self {
            limit: Some(n),
            ..self
        }
    }
    pub fn on_behalf_of(self, pid: impl Into<String>) -> Self {
        Self {
            on_behalf_of: Some(pid.into()),
            ..self
        }
    }
    pub fn pending(self) -> Self {
        Self {
            pending: true,
            ..self
        }
    }
    /// `--pending --all`: every approval record, pending or settled ([`LogQuery::settled`]).
    pub fn with_settled(self) -> Self {
        Self {
            pending: true,
            settled: true,
            ..self
        }
    }
}

/// One `log` line: a change or a version.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LogItem {
    Change {
        info: ChangeInfo,
        /// The approval state of an on-behalf change.
        approval: Option<ApprovalState>,
    },
    Version(VersionInfo),
    /// An outside save that changed only the file's codec settings: the version that
    /// holds them (reason `External`, by [`EXTERNAL_PID`]), and how they changed from the
    /// version before it ([`super::super::Pack::describe_codec_change`], computed here).
    Settings {
        version: VersionInfo,
        description: String,
    },
}

impl LogItem {
    fn key(&self) -> (Seq, u8, VersionId) {
        match self {
            // a version at position S reflects the doc after change S: list it first; of
            // several versions at one position (an outside settings change after another),
            // the newest first
            LogItem::Change { info, .. } => (info.seq, 0, 0),
            LogItem::Version(v) | LogItem::Settings { version: v, .. } => (v.seq, 1, v.id),
        }
    }
}

/// Returned by [`Session::diff_version`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiffOutput {
    /// A unified diff (`diff -u`), empty when the texts are the same.
    pub text: String,
    pub differs: bool,
}

impl DiffOutput {
    /// 0 when the same, 1 when different.
    pub fn exit(&self) -> u8 {
        if self.differs {
            crate::tools::exit::NO
        } else {
            crate::tools::exit::OK
        }
    }
}

/// What one retention pass did (for [`super::super::TickReport`]).
#[derive(Debug, Default)]
pub(crate) struct HistoryTick {
    pub cut: Option<VersionId>,
    pub thinned: usize,
    pub reverts_dropped: u64,
}

fn no_version(vid: VersionId) -> impl FnOnce(StoreError) -> SessionError {
    move |e| match e {
        StoreError::NoVersion(..) => SessionError::NoSuchChange(vid),
        e => e.into(),
    }
}

impl Session {
    fn admit_history(&self, st: &mut State, conn: ConnId, now: u64) -> Result<usize> {
        self.admit(st, conn, Need::Read, Action::History, now)?;
        self.admit(st, conn, Need::History, Action::History, now)
    }

    /// Every version of the doc, oldest first, without content. Needs history.
    pub fn versions(&self, conn: ConnId) -> Result<Vec<VersionInfo>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        Ok(self.store(&st)?.version_infos(self.doc_id)?)
    }

    /// `show --version V`: each root's text at version `vid`. Needs history.
    pub fn show(&self, conn: ConnId, vid: VersionId) -> Result<Vec<(String, String)>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        let v = self
            .store(&st)?
            .version(self.doc_id, vid)
            .map_err(no_version(vid))?;
        Ok(v.content
            .into_iter()
            .filter_map(|(r, n)| Some((r, n.into_text()?)))
            .collect())
    }

    /// **The file at version `vid`** (exports): the bytes a write-back of that version's
    /// content would write (the pack's encoding, with the doc's codec settings), its doc
    /// version ([`FileBytes::version`]) and how the codec was applied ([`FileCodec`]: today's
    /// settings; exact for the latest content). Reads only: no version, change, lease, claim
    /// or read base. Needs history, like `show`; an unknown `vid` is
    /// [`SessionError::NoSuchChange`].
    ///
    /// For a pack that keeps a carrier it is the version's content spliced into the
    /// carrier as of that version, the file then byte for byte; a version with no carrier (cut
    /// by an older kit or before this build, or one a purge erased) is refused,
    /// [`SessionError::VersionNoCarrier`] (`MPC-E208`), never `encode`'s file without its
    /// opaque bytes.
    pub fn file_at(&self, conn: ConnId, vid: VersionId) -> Result<FileBytes> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        let v = self
            .store(&st)?
            .version(self.doc_id, vid)
            .map_err(no_version(vid))?;
        if self.pack.wants_carrier() && !planted_file_at_uses_encode() {
            return match self.version_file(&st, vid, &v, false)? {
                Some(bytes) => Ok(FileBytes {
                    bytes,
                    version: v.seq,
                    codec: FileCodec::Exact,
                }),
                None => Err(SessionError::VersionNoCarrier { version: vid }),
            };
        }
        let (bytes, codec) = match &v.codec {
            // a structured doc's version holds the codec settings it was cut with
            // (format 6): the file then, exactly
            Some(c) => (self.pack.encode(&v.content, c)?, FileCodec::Exact),
            None => {
                let bytes = self.pack.encode(&v.content, &st.codec)?;
                let current = v.seq == st.version
                    && v.content
                        .iter()
                        .zip(st.texts.iter())
                        .all(|((r, n), (lr, lt))| r == lr && n.as_text() == Some(lt.as_str()))
                    && v.content.len() == st.texts.len();
                let codec = if current {
                    FileCodec::Exact
                } else {
                    FileCodec::Current
                };
                (bytes, codec)
            }
        };
        Ok(FileBytes {
            bytes,
            version: v.seq,
            codec,
        })
    }

    /// **The file now** (exports: "now" resolved first): the current doc's bytes, as a
    /// write-back writes them, and the doc version they are. Needs read only. Reads only: no
    /// read base is recorded and "contributors since last read" doesn't move.
    pub fn file_now(&self, conn: ConnId) -> Result<FileBytes> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit(&mut st, conn, Need::Read, Action::Read, now)?;
        Ok(FileBytes {
            bytes: self.render(&st)?,
            version: st.version,
            codec: FileCodec::Exact,
        })
    }

    /// [`Session::file_at`], written to `out` ([`FileCopy`]: on an error, discard what was
    /// written). A live doc is rendered whole first (its size is bounded by the pack).
    pub fn file_at_to(
        &self,
        conn: ConnId,
        vid: VersionId,
        out: &mut dyn std::io::Write,
    ) -> Result<FileCopy> {
        copy_file(self.file_at(conn, vid)?, out)
    }

    /// [`Session::file_now`], written to `out` ([`FileCopy`]).
    pub fn file_now_to(&self, conn: ConnId, out: &mut dyn std::io::Write) -> Result<FileCopy> {
        copy_file(self.file_now(conn)?, out)
    }

    /// `diff --version V [--to W]`: a unified diff of `root` from version `from` to version
    /// `to` (`None`: the live text), with `context` lines. Exit 0 when the same, 1 when
    /// different ([`DiffOutput::exit`]). Needs history.
    pub fn diff_version(
        &self,
        conn: ConnId,
        root: &str,
        from: VersionId,
        to: Option<VersionId>,
        context: usize,
    ) -> Result<DiffOutput> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        let name = st.key.path.clone();
        let store = self.store(&st)?.clone();
        if self.is_grid() {
            // a grid: the unified diff of the rendered file (CSV contract §5.2)
            let render = |content: &[(String, Neutral)], codec: &[u8]| -> Result<String> {
                Ok(String::from_utf8_lossy(&self.pack.encode(content, codec)?).into_owned())
            };
            let at = |vid: VersionId| -> Result<String> {
                let v = store.version(self.doc_id, vid).map_err(no_version(vid))?;
                render(&v.content, v.codec.as_deref().unwrap_or(&st.codec))
            };
            let old = at(from)?;
            let (new, to_label) = match to {
                Some(v) => (at(v)?, format!("{name} (version {v})")),
                None => (
                    render(&self.content(&st)?, &st.codec)?,
                    format!("{name} (live)"),
                ),
            };
            let differs = old != new;
            let text = if differs {
                crate::tools::unified(
                    &old,
                    &new,
                    context,
                    &format!("{name} (version {from})"),
                    &to_label,
                )
            } else {
                String::new()
            };
            return Ok(DiffOutput { text, differs });
        }
        let text_at = |vid: VersionId| -> Result<String> {
            let v = store.version(self.doc_id, vid).map_err(no_version(vid))?;
            Ok(v.content
                .into_iter()
                .find(|(r, _)| r == root)
                .and_then(|(_, n)| n.into_text())
                .unwrap_or_default())
        };
        let old = text_at(from)?;
        let (new, to_label) = match to {
            Some(v) => (text_at(v)?, format!("{name} (version {v})")),
            None => (
                self.text_of(&st, root)?.1.as_str().to_owned(),
                format!("{name} (live)"),
            ),
        };
        let differs = old != new;
        let text = if differs {
            crate::tools::unified(
                &old,
                &new,
                context,
                &format!("{name} (version {from})"),
                &to_label,
            )
        } else {
            String::new()
        };
        Ok(DiffOutput { text, differs })
    }

    /// `log`: changes and versions, newest first, filtered by `q`. Each
    /// change has its author, via, time, ± lines, kind and approval state. Needs history.
    pub fn log(&self, conn: ConnId, q: &LogQuery) -> Result<Vec<LogItem>> {
        // an App viewer filters by its handles (`--by p2`): the pid behind each
        let q = self.unhandle_query(conn, q);
        let out = self.log_inner(conn, &q);
        self.for_viewer(conn, out, |l, items| {
            items.into_iter().map(|i| l.log_item(i)).collect()
        })
    }

    fn log_inner(&self, conn: ConnId, q: &LogQuery) -> Result<Vec<LogItem>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        let store = self.store(&st)?.clone();
        let approvals: HashMap<Seq, ApprovalState> = store
            .approvals(self.doc_id)?
            .into_iter()
            .map(|(s, a)| (s, a.state))
            .collect();
        let limit = q.limit.unwrap_or(usize::MAX);
        let mut items = Vec::new();
        store.scan_changes(self.doc_id, |c| {
            let approval = approvals.get(&c.seq).copied();
            let keep = q.by.as_ref().map_or(true, |b| *b == c.author)
                && q.since_ms.map_or(true, |t| c.at_ms >= t)
                && q.on_behalf_of
                    .as_ref()
                    .map_or(true, |p| c.on_behalf_of.as_ref() == Some(p))
                && (!q.pending
                    || approval == Some(ApprovalState::Pending)
                    || (q.settled && approval.is_some()));
            if keep {
                items.push(LogItem::Change { info: c, approval });
            }
            items.len() < limit
        })?;
        if q.on_behalf_of.is_none() && !q.pending {
            let infos = store.version_infos(self.doc_id)?;
            let mut settings = self.settings_changes(&store, &infos)?;
            for v in infos {
                if q.by.as_ref().map_or(true, |b| v.authors.contains(b))
                    && q.since_ms.map_or(true, |t| v.at_ms >= t)
                {
                    items.push(match settings.remove(&v.id) {
                        Some(description) => LogItem::Settings {
                            version: v,
                            description,
                        },
                        None => LogItem::Version(v),
                    });
                }
            }
        }
        items.sort_by_key(|x| std::cmp::Reverse(x.key()));
        items.truncate(limit);
        Ok(items)
    }

    /// `show --version V`'s note: when version `vid` is an outside save that changed only the
    /// file's codec settings, how they changed ([`LogItem::Settings`]); `None` for any
    /// other version. Needs history.
    pub fn settings_change(&self, conn: ConnId, vid: VersionId) -> Result<Option<String>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit_history(&mut st, conn, now)?;
        let store = self.store(&st)?.clone();
        let infos = store.version_infos(self.doc_id)?;
        if !infos.iter().any(|v| v.id == vid) {
            return Err(SessionError::NoSuchChange(vid));
        }
        Ok(self.settings_changes(&store, &infos)?.remove(&vid))
    }

    /// The versions that are outside settings changes, with their descriptions: an
    /// `External` version by [`EXTERNAL_PID`] with no outside change at its position (or a
    /// later one at the position of another), whose codec settings differ from the version
    /// before it. Reads only those candidates' versions (an outside save that changed the
    /// content too is a change of its own, listed as such).
    fn settings_changes(
        &self,
        store: &DocStore,
        infos: &[VersionInfo],
    ) -> Result<HashMap<VersionId, String>> {
        let mut out = HashMap::new();
        if !self.structured {
            return Ok(out);
        }
        let external: Vec<&VersionInfo> = infos
            .iter()
            .filter(|v| {
                v.reason == VersionReason::External && v.authors == [EXTERNAL_PID.to_owned()]
            })
            .collect();
        if external.is_empty() {
            return Ok(out);
        }
        let seqs: std::collections::BTreeSet<Seq> = external.iter().map(|v| v.seq).collect();
        let changes = store.change_infos(self.doc_id, &seqs)?;
        let mut seen_at: HashSet<Seq> = HashSet::new();
        let mut by_id: Vec<&VersionInfo> = external.clone();
        by_id.sort_by_key(|v| v.id);
        for v in by_id {
            let outside_change = changes
                .get(&v.seq)
                .is_some_and(|c| c.kind == ChangeKind::External);
            let first_at = seen_at.insert(v.seq);
            if outside_change && first_at {
                continue;
            }
            // the version just before, its id one less: with one gone in between, the change since
            // an older one isn't this save's, and it gets no label
            let prev = v.id.saturating_sub(1);
            if !infos.iter().any(|w| w.id == prev) {
                continue;
            }
            // (one that can't be read says nothing of its settings, and the log goes on)
            let codec_of = |vid| match store.version(self.doc_id, vid) {
                Err(StoreError::VersionUnreadable(..)) => Ok(None),
                v => v.map(|v| v.codec),
            };
            let (new, old) = (codec_of(v.id)?, codec_of(prev)?);
            if let (Some(new), Some(old)) = (new, old) {
                if new != old {
                    out.insert(v.id, self.pack.describe_codec_change(&old, &new));
                }
            }
        }
        Ok(out)
    }

    /// `version --name N`: name version `vid`, or (`None`) cut a named version of the live
    /// doc. A person's name keeps a version from retention; those that programs (agents and apps)
    /// give, the last 100 of the doc . Needs edit. Refused: an agent or
    /// an app over a name a person gave ([`SessionError::NamedByPerson`]).
    pub fn name_version(
        &self,
        conn: ConnId,
        name: &str,
        vid: Option<VersionId>,
    ) -> Result<VersionId> {
        Ok(self.name_version_counted(conn, name, vid)?.version)
    }

    /// [`Session::name_version`], and where the doc has many names now, how many: for a host to say
    /// so ([`Named::many`]). Nobody is refused a name for it.
    pub fn name_version_counted(
        &self,
        conn: ConnId,
        name: &str,
        vid: Option<VersionId>,
    ) -> Result<Named> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Edit, Action::Versions, now)?;
        let pid = st.members[i].p.pid.clone();
        if name.is_empty() || name.len() > 256 {
            return Err(SessionError::BadEdit(
                "a version name is 1 to 256 bytes".into(),
            ));
        }
        let store = self.store(&st)?.clone();
        let by = Namer::from(st.members[i].p.kind);
        let version = match vid {
            Some(v) => {
                self.name_is_theirs(&store, v, by)?;
                store
                    .set_version_name(self.doc_id, v, Some(name), by, Some(&pid), st.wa())
                    .map_err(no_version(v))?;
                v
            }
            None => {
                let snap = self.snapshot(&st)?;
                let v = Self::version_of(
                    &st,
                    st.version,
                    VersionReason::Named,
                    Some(name.to_owned()),
                    snap,
                    now,
                );
                let v = Cut {
                    named_by: Some(pid),
                    ..self.cut_with_authors(&mut st, v)
                };
                let id = store.put_cut_by(self.doc_id, v, by, st.wa())?;
                st.last_version_seq = st.version;
                id
            }
        };
        let named = store.version_infos(self.doc_id)?;
        let named = named.iter().filter(|v| v.name.is_some() && !v.kit_name);
        let many = ManyNames {
            count: named.clone().count(),
            bytes: named.map(|v| v.bytes).sum(),
        };
        Ok(Named {
            version,
            many: (many.count >= MANY_NAMES).then_some(many),
        })
    }

    /// `version --unname --version V`: take the name off version `vid`. The version stays, and
    /// competes with the others in retention from then on. `Ok(false)`: it had none. Needs edit.
    /// Refused: an agent or an app taking off a name a person gave
    /// ([`SessionError::NamedByPerson`]).
    pub fn remove_version_name(&self, conn: ConnId, vid: VersionId) -> Result<bool> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Edit, Action::Versions, now)?;
        let store = self.store(&st)?.clone();
        let by = Namer::from(st.members[i].p.kind);
        if !self.name_is_theirs(&store, vid, by)? {
            return Ok(false);
        }
        store
            .set_version_name(self.doc_id, vid, None, by, None, st.wa())
            .map_err(no_version(vid))?;
        Ok(true)
    }

    /// Whether version `vid` has a name somebody gave, which `by` may replace or take off. Refused
    /// when `by` is a program and no program gave it: a person's, one nothing is noted for, and the
    /// kit's own for the original, which is nobody's.
    fn name_is_theirs(&self, store: &DocStore, vid: VersionId, by: Namer) -> Result<bool> {
        let all = store.version_infos(self.doc_id)?;
        let Some(v) = all.iter().find(|v| v.id == vid) else {
            return Err(SessionError::NoSuchChange(vid));
        };
        if v.name.is_none() {
            return Ok(false);
        }
        if !store.may_rename(self.doc_id, vid, false, by)? {
            return Err(SessionError::NamedByPerson { version: vid });
        }
        Ok(!v.kit_name)
    }

    /// `restore --version V`: make the doc equal version `vid` again as a **new change by
    /// the caller** (history is never rewritten), after cutting a version of the doc as it
    /// is. The restore is the caller's batch: their `undo` reverses it. Needs
    /// edit and history.
    pub fn restore(&self, conn: ConnId, vid: VersionId) -> Result<EditResult> {
        self.restore_with(conn, vid, &HistoryOptions::new())
    }

    /// [`Session::restore`] with the host's [`HistoryOptions`]: the change it makes carries the
    /// host-given turn ([`ChangeInfo::turn`], [`ChangeEvent::turn`]).
    pub fn restore_with(
        &self,
        conn: ConnId,
        vid: VersionId,
        opts: &HistoryOptions,
    ) -> Result<EditResult> {
        let turn = history_turn(opts);
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit_edit(&mut st, conn, Action::Restore, now)?;
        self.admit(&mut st, conn, Need::History, Action::Restore, now)?;
        self.check_backlog(&st, i)?;
        let target = self
            .store(&st)?
            .version(self.doc_id, vid)
            .map_err(no_version(vid))?;
        if self.structured {
            // by identity: revive, delete, move, set. Its change takes the call's turn;
            // none is left for a later change when it stops before committing
            st.next_turn = turn;
            let out = self.restore_structured(&mut st, i, target, vid, now);
            st.next_turn = None;
            return out;
        }
        let mut edits = Vec::new();
        let mut words = Vec::new();
        for (root, live) in &st.texts {
            let Some(t) = target
                .content
                .iter()
                .find(|(r, _)| r == root)
                .and_then(|(_, n)| n.as_text())
            else {
                continue;
            };
            let t = self.pack.normalize_input(root, t);
            let hunks = lines::edit_hunks(live, &t);
            if !hunks.is_empty() {
                words.push(Some(crate::text::diff::whole_words(live, &t, &hunks)));
                edits.push(Edit::Text {
                    root: (*root).to_owned(),
                    hunks,
                });
            }
        }
        let mut versions = Vec::new();
        if !edits.is_empty() && st.last_version_seq != st.version {
            let snap = self.snapshot(&st)?;
            versions.push(Self::version_of(
                &st,
                st.version,
                VersionReason::BeforeRestore,
                None,
                snap,
                now,
            ));
        }
        st.next_turn = turn;
        self.commit_written(
            &mut st,
            i,
            edits,
            words,
            ChangeKind::Restore,
            Some(vid),
            now,
            versions,
        )
    }

    /// `revert <change>` (undo spec U22): reverse one named change from its
    /// persisted revert record, whoever made it and however long ago, **inside the revert
    /// window** (older: [`SessionError::RevertTooOld`], exit 8). Its regions are carried to
    /// the live text and merged as `undo`'s are: all or nothing, or with `partial` every
    /// clean region (a fully conflicting revert applies nothing either way). Allowed for the
    /// change's author, the person it was made for, and an owner ([`Rights::owner`]); needs
    /// edit. The revert is a new change by the caller, on their undo stack. Works after a
    /// restart: records and their carried bounds live in the store.
    ///
    /// **By root** (undo spec v1.8, U22): the record keeps the roots of the elements its
    /// change inserted and deleted, so the revert acts on the live elements whose root the
    /// change inserted (a change undone and redone has its roots live again: its revert
    /// applies), and what it puts back records the roots it restores. A record written
    /// before store format 5, or of an outside edit, has no roots: it is reverted as in v1.7.
    pub fn revert(&self, conn: ConnId, change: Seq, partial: bool) -> Result<UndoOutcome> {
        self.revert_with(conn, change, partial, &HistoryOptions::new())
    }

    /// [`Session::revert`] with the host's [`HistoryOptions`]: the change it makes carries the
    /// host-given turn ([`ChangeInfo::turn`], [`ChangeEvent::turn`]).
    pub fn revert_with(
        &self,
        conn: ConnId,
        change: Seq,
        partial: bool,
        opts: &HistoryOptions,
    ) -> Result<UndoOutcome> {
        let turn = history_turn(opts);
        timed!(Revert);
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit_edit(&mut st, conn, Action::Revert, now)?;
        let st = &mut *st;
        let store = self.store(st)?.clone();
        let Some(rec) = store.revert_record(self.doc_id, change)? else {
            return Err(if change >= 1 && change <= st.version {
                SessionError::RevertTooOld { seq: change }
            } else {
                SessionError::NoSuchChange(change)
            });
        };
        let pid = st.members[i].p.pid.clone();
        let allowed = rec.author == pid
            || rec.on_behalf_of.as_deref() == Some(pid.as_str())
            || st.members[i].rights.owner;
        if !allowed {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid,
                action: Action::Revert,
                need: Need::AuthorOrOwner,
            });
            return Err(SessionError::Forbidden {
                need: Need::AuthorOrOwner,
            });
        }
        // a change whose replaced text a purge took while it waited: the revert says so
        let purged = rec.waiting_purged();
        if !rec.elems.is_empty() || self.structured {
            // by key, from the record's ops (v3): no carrying. Its change takes the call's
            // turn; none is left for a later change when it stops before committing
            st.next_turn = turn;
            let out = self.revert_structured(st, i, change, rec, partial, now);
            st.next_turn = None;
            return out;
        }
        let edges = self
            .revert_index(st)?
            .edges(change)
            .ok_or(SessionError::RevertTooOld { seq: change })?;
        // theirs (U10, v1.7): the record's regions replayed through every later change's
        // shape, which the store keeps for the doc's life (the change's own shape too: a
        // purge blanks a redacted record's text, never its shape); the edges are the index's
        let shapes = store.change_shapes(self.doc_id, change.saturating_sub(1))?;
        let carried = match shapes.split_first() {
            Some(((seq, own), later)) if *seq == change => undo::replay_record(own, later),
            _ => Vec::new(),
        };
        debug_assert_eq!(
            carried.iter().map(undo::Carried::edges).collect::<Vec<_>>(),
            edges,
            "the replayed edges are the revert index's"
        );
        // a promotion by an older kit may have recorded other characters than it changed: no
        // revert by such a record, nor by an earlier one carried through it
        let misrecorded = self.misrecorded_from(st, change)? && !planted("wrong-record-trusted");
        let carried = if !misrecorded
            && carried
                .iter()
                .map(undo::Carried::edges)
                .eq(edges.iter().cloned())
        {
            carried
        } else {
            // a record that isn't to be trusted, or never on a correct store: the index's
            // bounds, and theirs unknown, so every
            // region conflicts (as tainted) rather than guess which elements are whose
            edges
                .into_iter()
                .map(|(root, start, end, _, _)| undo::Carried {
                    root,
                    start,
                    end,
                    start_taint: true,
                    end_taint: true,
                    theirs: Vec::new(),
                })
                .collect()
        };
        let batch = Batch {
            seq: change,
            on_behalf_of: None,
            regions: Arc::new(undo::revert_regions(&rec, carried)),
            touched: false,
            made: undo::Made::Held,
            run: undo::Run::Off,
            cached: true,
        };
        let mode = if partial { Mode::Partial } else { Mode::All };
        self.prov(st)?;
        let client = self.engine_writer(st, i)?;
        let next = ElemId::new(client, st.doc.clock_of(client));
        let prov = st.prov.as_ref().expect("just built");
        let order = st.doc.id_order();
        let say = |conflicts: &mut Vec<undo::ConflictRegion>| {
            for c in conflicts.iter_mut().filter(|_| misrecorded) {
                c.why = Some(record_check::MISRECORDED.to_owned());
            }
        };
        let step = match undo::plan(&st.texts, prov.clone(), next, order, vec![batch], mode) {
            Plan::Conflict {
                step,
                mut conflicts,
            } => {
                say(&mut conflicts);
                return Ok(UndoOutcome::Conflicts { step, conflicts });
            }
            Plan::Steps {
                mut steps,
                mut blocked,
            } => match steps.pop() {
                Some(s) => s,
                None => {
                    blocked.iter_mut().for_each(say);
                    return Ok(UndoOutcome::Blocked {
                        conflicts: blocked.unwrap_or_default(),
                    });
                }
            },
        };
        // what it puts back records the roots it restores (U23); it takes the call's turn
        st.next_turn = turn;
        let mut result = self.commit_edit_restoring(
            st,
            i,
            step.edits,
            Some(step.restores),
            ChangeKind::Revert,
            Some(change),
            now,
            Vec::new(),
        )?;
        result.waiting_purged = purged;
        Ok(UndoOutcome::Applied {
            steps: 1,
            result,
            skipped: step.skipped,
            blocked: None,
        })
    }

    /// The revert index, built from the store on first use.
    pub(super) fn revert_index<'a>(&self, st: &'a mut State) -> Result<&'a mut RevertIndex> {
        if st.reverts.is_none() {
            let ix = RevertIndex::build(self.store(st)?, self.doc_id)?;
            st.reverts = Some(ix);
        }
        Ok(st.reverts.as_mut().expect("just built"))
    }

    /// Does the record of `change`, or of a change after it, name other characters than that
    /// change had ([`super::super::record_check`])? Read off the records once per load.
    fn misrecorded_from(&self, st: &mut State, change: Seq) -> Result<bool> {
        if self.revert_index(st)?.wrong.is_none() {
            let store = self.store(st)?.clone();
            let until = store.first_put_back(self.doc_id)?.unwrap_or(Seq::MAX);
            let (wrong, _) = self.judge_records(st, &store, until)?;
            self.revert_index(st)?.wrong = Some(wrong);
        }
        let wrong = self.revert_index(st)?.wrong.as_ref().expect("just read");
        Ok(wrong.range(change..).next().is_some())
    }

    /// [`record_check::misrecorded`] of the doc, the changes before `until` judged.
    pub(super) fn judge_records(
        &self,
        st: &mut State,
        store: &DocStore,
        until: Seq,
    ) -> Result<(BTreeSet<Seq>, usize)> {
        self.prov(st)?;
        let prov = st.prov.as_ref().expect("just built");
        let mut live = Vec::new();
        for (root, t) in &st.texts {
            let runs = prov.query(root, t, 0, t.len());
            let own = runs.iter().filter(|r| r.root.is_none());
            live.extend(own.map(|r| (r.id, r.units)));
        }
        let clock = st.doc.max_clock();
        let judged = record_check::misrecorded(store, self.doc_id, clock, live.into_iter(), until)?;
        Ok(judged)
    }

    /// The history duties of [`super::super::SessionManager::tick`]: an idle version
    /// ([`Config::idle_version_ms`] after the last change), and every
    /// [`Config::history_tick_ms`] version retention and the revert window.
    pub(crate) fn history_tick(&self) -> Result<HistoryTick> {
        let now = self.host.now_ms();
        prof!("history.tick");
        let mut st = self.lock()?;
        let st = &mut *st;
        let c = self.config.clone();
        let store = self.store(st)?.clone();
        let mut rep = HistoryTick::default();
        if st.version != st.last_version_seq
            && now.saturating_sub(st.last_change_ms) >= c.idle_version_ms
        {
            let snap = self.snapshot(st)?;
            let v = Self::version_of(st, st.version, VersionReason::Idle, None, snap, now);
            let v = self.cut_with_authors(st, v);
            rep.cut = Some(store.put_cut(self.doc_id, v, st.wa())?);
            st.last_version_seq = st.version;
        }
        if now < st.next_history_ms {
            return Ok(rep);
        }
        st.next_history_ms = now.saturating_add(c.history_tick_ms);
        let retention = Retention {
            keep_all_ms: c.version_keep_all_ms,
            hourly_until_ms: c.version_hourly_until_ms,
            max_count: c.version_max_count,
            max_bytes: c.version_max_bytes,
            order: match self.structured {
                true => Order::OldestFirst,
                false => Order::SmallestHole,
            },
        };
        // the versions waiting notes name stay while the notes wait; when that list changes, a doc
        // found with nothing to go is read again
        let waiting = match planted("note-versions-not-passed") {
            true => crate::store::Kept::new(),
            false => self.waiting_note_versions(st, now),
        };
        if waiting != st.waiting_note_versions {
            store.versions_moved(self.doc_id);
            st.waiting_note_versions = waiting;
        }
        rep.thinned = {
            prof!("history.thin_versions");
            store
                .thin_versions(
                    self.doc_id,
                    now,
                    &retention,
                    &st.waiting_note_versions,
                    st.wa(),
                )?
                .len()
        };
        rep.reverts_dropped = {
            prof!("history.prune_reverts");
            self.prune_reverts(st, now)?
        };
        // deleted elements nothing can bring back, dropped once they hold a share of the limit
        {
            prof!("history.drop_deleted");
            self.drop_tick(st, now)?;
        }
        Ok(rep)
    }

    /// Move the revert window: drop the records outside it, persisting the carried bounds
    /// of the pending records older than the cut, each edge's taint apart (so a rebuild
    /// never replays past it, and equals the live index).
    fn prune_reverts(&self, st: &mut State, now: u64) -> Result<u64> {
        let c = &self.config;
        let store = self.store(st)?.clone();
        let wa = st.wa();
        let stats = store.revert_stats(self.doc_id)?;
        // in numbers: the ones a stop lost aren't changes
        let keep_changes = st.lost.reach(st.version, c.revert_keep_changes);
        if stats.count <= c.revert_keep_changes && stats.bytes <= c.revert_max_bytes {
            st.steps_kept_bytes = 0;
            return Ok(0);
        }
        // v0.9.8: within the byte bound, `window_plan` cuts nothing when the oldest record it
        // looks at (the oldest not pending) is inside the window (it stops there), so check
        // that one first instead of reading every record each tick (O(the history) a minute
        // while a doc is edited within `revert_keep_ms`). The same rule and the same totals
        // as the full plan below (the stats are what the early return above reads).
        if stats.bytes <= c.revert_max_bytes {
            // within the byte bound nothing is kept for steps alone
            st.steps_kept_bytes = 0;
            let first = counted(&*self.host, &store, self.doc_id, &st.key, st.wa(), || {
                store.first_revert(self.doc_id, |seq| {
                    Ok(store
                        .approval(self.doc_id, seq)?
                        .is_some_and(|a| a.state == ApprovalState::Pending))
                })
            })?;
            let inside = |seq: Seq, at: u64| {
                seq > st.version.saturating_sub(keep_changes)
                    || at.saturating_add(c.revert_keep_ms) >= now
            };
            match first {
                None => return Ok(0),
                Some((seq, at, _)) if inside(seq, at) => return Ok(0),
                Some(_) => {}
            }
        }
        let index = {
            prof!("history.revert_index_read");
            counted(&*self.host, &store, self.doc_id, &st.key, st.wa(), || {
                store.revert_index(self.doc_id)
            })?
        };
        let pending: HashSet<Seq> = store
            .approvals(self.doc_id)?
            .into_iter()
            .filter(|(_, a)| a.state == ApprovalState::Pending)
            .map(|(s, _)| s)
            .collect();
        let window = RevertWindow {
            keep_ms: c.revert_keep_ms,
            keep_changes,
            max_bytes: c.revert_max_bytes,
        };
        // the records live undo steps need: the size rule skips them (as it skips pending ones);
        // the age rule still takes them (U6, v1.19: `live/steps.rs`)
        let (own, oldest) = Self::step_records(st);
        let for_steps = |s: Seq| own.contains(&s) || oldest.is_some_and(|o| s >= o);
        let (drop, kept) =
            window_plan_keeping(&index, &pending, &for_steps, st.version, now, &window);
        st.steps_kept_bytes = kept;
        let Some(&cut) = drop.iter().max() else {
            return Ok(0);
        };
        let head = st.version;
        let ix = self.revert_index(st)?;
        let mut carries = Vec::new();
        for &(seq, ..) in index
            .iter()
            .filter(|(s, ..)| *s < cut && (pending.contains(s) || for_steps(*s)))
        {
            // each edge's taint apart (U22a): a rebuild from it equals the live index, so
            // a restart changes no revert's outcome
            if let Some(b) = ix.edges(seq) {
                let regions = b
                    .into_iter()
                    .map(|(r, s, e, ts, te)| (r, s as u64, e as u64, ts, te))
                    .collect();
                carries.push((
                    seq,
                    Carry {
                        carried_to: head,
                        regions,
                    },
                ));
            }
        }
        let (n, _) = store.prune_reverts(self.doc_id, &drop, &carries, wa)?;
        ix.remove(&drop);
        Ok(n)
    }
}

/// The turn a revert or restore gives its change: the host's ([`HistoryOptions::turn`]), or none
/// under the planted fault [`crate::differential::ContractMutant::RevertDropsTurn`].
fn history_turn(opts: &HistoryOptions) -> Option<crate::turn::Turn> {
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::contract_mutant()
        == Some(crate::differential::ContractMutant::RevertDropsTurn)
    {
        return None;
    }
    opts.turn
}

fn copy_file(f: FileBytes, out: &mut dyn std::io::Write) -> Result<FileCopy> {
    out.write_all(&f.bytes)
        .and_then(|()| out.flush())
        .map_err(|e| {
            SessionError::Blob(crate::blob::BlobError::Io(format!("writing the copy: {e}")))
        })?;
    Ok(FileCopy {
        version: f.version,
        bytes: f.bytes.len() as u64,
        codec: f.codec,
    })
}

/// The planted fault [`crate::differential::KeyedMutant::FileAtUsesEncode`].
fn planted_file_at_uses_encode() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::FileAtUsesEncode)
    )
}
