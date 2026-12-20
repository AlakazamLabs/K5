//! **An owner's purge by text of an any-file doc** (`docs/SESSIONS.md`, "A purge by text"):
//! [`BlobSession::purge_text`]. What the kit keeps about the doc in its own words loses the text:
//! its comments, the verb logs and the names of its versions (`store/purge_text.rs`). The content
//! of a version is bytes of a format the kit can't cut a text out of, so each kept version is
//! searched, and the answer lists the ones that hold it and the ones that couldn't be searched.
//! The owner may ask for the first to be purged whole in the same call. One rule says what holds a
//! text, everywhere ([`TextQuery`]).

use super::*;
pub use crate::store::TextRead;
use crate::store::{OtherSpellings, Spelling};

/// How often the versions made while the others were searched are searched too, before the rest
/// are told as not searched.
const SEARCH_ROUNDS: usize = 3;

/// [`BlobSession::purge_text`]'s request. Its `Debug` never prints the text.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeText {
    /// The text, as the owner wrote it ([`TextQuery`] has the rule for what holds it).
    pub text: String,
    /// Take copies in other letters' case too (`ANN` for `Ann`). Otherwise they stay, and the
    /// answer counts them.
    pub any_case: bool,
    /// Purge whole each version found to hold the text (but the current one). Otherwise they are
    /// listed, and stay.
    pub whole_versions: bool,
}

impl PurgeText {
    pub fn new(text: impl Into<String>) -> Self {
        PurgeText {
            text: text.into(),
            any_case: false,
            whole_versions: false,
        }
    }

    /// See [`PurgeText::any_case`].
    pub fn any_case(mut self, yes: bool) -> Self {
        self.any_case = yes;
        self
    }

    /// See [`PurgeText::whole_versions`].
    pub fn whole_versions(mut self, yes: bool) -> Self {
        self.whole_versions = yes;
        self
    }
}

impl std::fmt::Debug for PurgeText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PurgeText")
            .field("bytes", &self.text.len())
            .field("any_case", &self.any_case)
            .field("whole_versions", &self.whole_versions)
            .finish()
    }
}

/// Whether a version's content holds a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextSearch {
    /// It does.
    Found(FoundIn),
    /// The file type read all of it, its pictures aside ([`VersionSearch::pictures`]), and it
    /// doesn't ([`BlobPack::holds_text`]).
    Absent,
    /// Nothing that could be read holds it, and not all could: never to be told as "not found".
    NotSearched,
}

/// One version's content, and what the search of it said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct VersionSearch {
    pub version: VersionId,
    pub text: TextSearch,
    /// Where it holds the text in other letters' case.
    pub other: Option<FoundIn>,
    /// It holds pictures, whose text nothing here reads (the file type said so).
    pub pictures: bool,
    /// The text may be there as a date or a number in a cell looks, which no reading finds: the
    /// search is [`TextSearch::NotSearched`] for that alone (the file type said so).
    pub numbers: bool,
}

/// Where a search found the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FoundIn {
    /// The version's structure index: a node's name, text, attribute or address.
    Index,
    /// Its bytes, as UTF-8 or UTF-16.
    Bytes,
    /// The file type's own reading ([`BlobPack::holds_text`]).
    FileType,
}

/// What [`BlobSession::purge_text`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurgeTextOutcome {
    /// The counts, what wasn't reached and the store's rewrite. `live_matches` is 1 when the
    /// current version holds the text: a purge doesn't change it.
    pub purge: PurgeOutcome,
    /// Comments whose place in the file was named with the text: that name went
    /// ([`PurgeCounts::anchors`] also counts places that went with a version deleted whole).
    pub places: u64,
    /// Comments, logs and names that hold the text written differently, and stayed.
    pub other: OtherSpellings,
    /// What the owner has to know of how the text is stored ([`TextQuery::note`]).
    pub note: Option<&'static str>,
    /// Every version that had content, oldest first, and what the search of it said.
    pub versions: Vec<VersionSearch>,
    /// The ones purged whole, because the request asked.
    pub purged: Vec<VersionId>,
}

/// The planted fault [`crate::differential::Tier0VerbMutant::NumbersSaidAbsent`].
fn numbers_absent() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::NumbersSaidAbsent)
    )
}

fn found(s: &VersionSearch) -> bool {
    matches!(s.text, TextSearch::Found(_))
}

impl PurgeTextOutcome {
    /// The versions that hold the text and are still there, the current one among them.
    pub fn holding(&self) -> Vec<VersionId> {
        self.that(|s| found(s) && !self.purged.contains(&s.version))
    }

    /// The versions that hold it written differently only.
    pub fn holding_other(&self) -> Vec<VersionId> {
        self.that(|s| !found(s) && s.other.is_some())
    }

    /// The versions that may hold it: not all of their content could be read.
    pub fn not_searched(&self) -> Vec<VersionId> {
        self.that(|s| s.text == TextSearch::NotSearched)
    }

    fn that(&self, f: impl Fn(&VersionSearch) -> bool) -> Vec<VersionId> {
        let hit = self.versions.iter().filter(|s| f(s));
        hit.map(|s| s.version).collect()
    }

    /// What to tell the owner, a line each: what went, what still holds the text, and what couldn't
    /// be searched. The text itself is in none of them.
    pub fn describe(&self) -> Vec<String> {
        let s = |n: u64, one: &str, many: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {many}"),
        };
        // what there is of each, the zeros left out
        let of = |comments: u64, logs: u64, names: u64, versions: u64| {
            let all = [
                (comments, "comment", "comments"),
                (logs, "log", "logs"),
                (names, "version name", "version names"),
                (versions, "version", "versions"),
            ];
            let there = all.iter().filter(|x| x.0 > 0);
            let mut there: Vec<String> = there.map(|x| s(x.0, x.1, x.2)).collect();
            match there.pop() {
                None => None,
                Some(last) if there.is_empty() => Some(last),
                Some(last) => Some(format!("{} and {last}", there.join(", "))),
            }
        };
        let c = &self.purge.counts;
        let unread = self.not_searched().len() as u64;
        let mut out = Vec::new();
        let other = {
            let o = &self.other;
            of(
                o.comments,
                o.logs,
                o.names,
                self.holding_other().len() as u64,
            )
        };
        match of(c.comments, c.verb_logs, c.version_names, 0) {
            Some(gone) => out.push(format!("Removed from {gone}.")),
            // (a comment's place or a whole version went: their own lines say so)
            None if self.places > 0 || !self.purged.is_empty() => {}
            None if other.is_some() || !self.holding().is_empty() => {
                out.push("Nothing was removed.".to_owned());
            }
            None if unread > 0 => {
                out.push("Nothing that could be searched held this text.".to_owned());
            }
            None => out.push("Nothing held this text.".to_owned()),
        }
        if self.places > 0 {
            let n = s(self.places, "comment points", "comments point");
            out.push(format!(
                "{n} at something named with this text: that name was removed."
            ));
        }
        if c.version_names > 0 {
            out.push(
                "A version without its name stays, but it can be cleared away like any unnamed \
                 version."
                    .to_owned(),
            );
        }
        if !self.purged.is_empty() {
            let n = s(self.purged.len() as u64, "version", "versions");
            out.push(format!("{n} that held it: deleted for good."));
        }
        let old = self.holding().len() - self.purge.live_matches;
        if old > 0 {
            let n = s(old as u64, "older version holds", "older versions hold");
            out.push(format!("{n} it and stayed."));
        }
        if self.purge.live_matches > 0 {
            out.push(
                "The current version holds it: take it out there, then remove it again.".to_owned(),
            );
        }
        if let Some(other) = other {
            out.push(format!("Written differently, and not removed: {other}."));
        }
        if unread > 0 {
            let (n, which) = match unread {
                1 => ("1 version".to_owned(), "that version"),
                n => (format!("{n} versions"), "those versions"),
            };
            out.push(format!(
                "{n} couldn't be searched, and may hold it. To be sure, delete {which} or the whole \
                 history for good."
            ));
        }
        if self.versions.iter().any(|v| v.numbers) {
            out.push(
                "Dates and formatted numbers in cells can't be found by how they look.".to_owned(),
            );
        }
        if self.versions.iter().any(|v| v.pictures) {
            out.push("Text inside pictures isn't searched.".to_owned());
        }
        out.extend(self.note.map(str::to_owned));
        out
    }
}

/// What the search of one content said.
#[derive(Debug, Clone, Copy)]
struct Said {
    text: TextSearch,
    other: Option<FoundIn>,
    pictures: bool,
    numbers: bool,
}

impl Said {
    const NOTHING: Said = Said {
        text: TextSearch::NotSearched,
        other: None,
        pictures: false,
        numbers: false,
    };
}

impl BlobSession {
    /// **Purge a text from everything the kit keeps about this doc** (owner): its comments, with
    /// the node addresses that hold it, the verb logs and the names of every version. Each is held
    /// to the whole text ([`TextQuery`]: a short one has to be a word of its own), and what holds it
    /// goes whole: a comment's body, a log's argument, a name. A version that loses its name stays,
    /// and retention can take it from then on ([`PurgeCounts::version_names`] says how many did).
    /// Copies in other letters' case stay and are counted ([`PurgeTextOutcome::other`]), unless
    /// [`PurgeText::any_case`] asks for them.
    ///
    /// **A version's content isn't changed.** Each version that has content is searched: its
    /// structure index, its bytes, then the file type's own reading ([`BlobPack::holds_text`]);
    /// [`PurgeTextOutcome::versions`] says of each whether the text was found, isn't there, or
    /// couldn't be searched for (a compressed file no reading was given for). With
    /// [`PurgeText::whole_versions`] each version that holds it, but the current one, is purged
    /// whole, as [`BlobSession::purge`] does. [`PurgeOutcome::not_reached`] counts the versions
    /// that still hold it and the ones not searched; a purge of the whole history reaches both.
    ///
    /// Every kept version is read once, outside the session's lock, so it can take long on a doc
    /// with a long history. Refused [`SessionError::TextTooShort`] for one too short to say what it
    /// means ([`crate::store::ShortText`]), with what to do instead; nothing is purged then.
    /// Audited as [`AuditEvent::Purged`] with the text's length alone. The same call again
    /// completes one that was cut off.
    pub fn purge_text(&self, conn: ConnId, req: &PurgeText) -> Result<PurgeTextOutcome> {
        let text = TextQuery::new(&req.text)
            .map_err(SessionError::TextTooShort)?
            .any_case(req.any_case);
        let mut said: HashMap<BlobId, Said> = HashMap::new();
        for _ in 0..SEARCH_ROUNDS {
            let targets = self.unsearched(conn, &said)?;
            if targets.is_empty() {
                break;
            }
            for t in targets {
                let found = self.search(&t, &text);
                said.insert(t.ver.blob, found);
            }
        }
        let _doc = self.blobs.lock_doc(self.doc_id);
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        let i = self.admit(st, conn, Need::Owner, Action::Purge, now)?;
        let by = annot::attribution_of(&st.members[i].p, now)?;
        let store = Self::store(st)?;
        crate::session::purge_check::may_purge(&store, &*self.host)?;
        let mut not_reached = Vec::new();
        self.purge_file_first(st, now, &mut not_reached);
        let kept = store.blob_versions(self.doc_id)?;
        let versions: Vec<VersionSearch> = kept
            .iter()
            .filter(|(_, v)| !v.redacted)
            .map(|(id, v)| {
                let s = said.get(&v.blob).copied();
                let s = s.unwrap_or(Said::NOTHING);
                VersionSearch {
                    version: *id,
                    text: s.text,
                    other: s.other,
                    pictures: s.pictures,
                    numbers: s.numbers,
                }
            })
            .collect();
        let purged: Vec<VersionId> = match req.whole_versions {
            true => {
                let old = versions.iter().filter(|v| found(v) && v.version != st.vid);
                old.map(|v| v.version).collect()
            }
            false => Vec::new(),
        };
        // read before anything goes
        let gone = match purged.is_empty() {
            true => None,
            false => Some(self.addresses_gone(st, Some(&purged))?),
        };
        let words = |k: &NodeKey| self.pack.address_holds_words(k);
        let mut counts = store.blob_purge_text(self.doc_id, &text, &words, &by, st.wa())?;
        let places = counts.anchors;
        if let Some(gone) = gone {
            let rows = self.purge_rows(st, &store, &purged, &gone, now, &mut not_reached)?;
            counts.blob_versions = rows.blob_versions;
            counts.blobs_removed = rows.blobs_removed;
            counts.conflict_copies = rows.conflict_copies;
            counts.approvals = rows.approvals;
            counts.anchors += rows.anchors;
        }
        let holds_now = versions.iter().any(|v| v.version == st.vid && found(v));
        let mut out = PurgeTextOutcome {
            purge: PurgeOutcome::of_blobs(counts, Vec::new(), None),
            places,
            other: store.blob_other_spellings(self.doc_id, &text)?,
            note: text.note(),
            versions,
            purged,
        };
        let (holding, unread) = (out.holding().len() as u64, out.not_searched().len() as u64);
        if holding > 0 {
            not_reached.push(NotReached::VersionsHoldingText(holding));
        }
        if unread > 0 {
            not_reached.push(NotReached::VersionsNotSearched(unread));
        }
        not_reached.push(NotReached::SentNotifications);
        out.purge.rewrite = Self::purge_rewrite(&store, &st.key, &mut not_reached);
        out.purge.not_reached = not_reached;
        out.purge.live_matches = usize::from(holds_now);
        self.emit(AuditEvent::Purged {
            key: st.key.clone(),
            by: by.pid,
            scope: PurgedScope::Text {
                bytes: req.text.len(),
            },
            counts,
        });
        Ok(out)
    }

    /// The versions with content `said` doesn't cover yet, one for each content. The owner's call.
    fn unsearched(
        &self,
        conn: ConnId,
        said: &HashMap<BlobId, Said>,
    ) -> Result<Vec<struct_index::Target>> {
        let now = self.now();
        let mut st = self.lock()?;
        self.admit(&mut st, conn, Need::Owner, Action::Purge, now)?;
        let store = Self::store(&st)?;
        crate::session::purge_check::may_purge(&store, &*self.host)?;
        let mut seen: HashSet<BlobId> = said.keys().copied().collect();
        let mut out = Vec::new();
        for (id, v) in store.blob_versions(self.doc_id)? {
            if !v.redacted && seen.insert(v.blob) {
                out.push(self.target_of(&st, Some(id))?);
            }
        }
        Ok(out)
    }

    /// Whether `t`'s version holds `text`: its index, its bytes, then the file type's reading; and
    /// where it holds it written differently. A copy written the owner's way ends the search.
    fn search(&self, t: &struct_index::Target, text: &TextQuery) -> Said {
        let mut said = Said::NOTHING;
        for at in [FoundIn::Index, FoundIn::Bytes, FoundIn::FileType] {
            let read = match at {
                FoundIn::Index => self.search_index(t, text),
                FoundIn::Bytes => self.search_bytes(t, text),
                FoundIn::FileType => self.search_as_type(t, text),
            };
            said.pictures |= matches!(
                read,
                TextRead::AllButPictures(_) | TextRead::AllButNumbers { pictures: true, .. }
            );
            match read.found() {
                Some(Spelling::Same) => {
                    said.text = TextSearch::Found(at);
                    return said;
                }
                Some(_) => said.other = said.other.or(Some(at)),
                None => {}
            }
            // the file type alone can say that a text isn't there
            if at == FoundIn::FileType {
                match read {
                    TextRead::NotSearched => {}
                    TextRead::AllButNumbers { .. } if !numbers_absent() => {
                        said.numbers = true;
                    }
                    _ => said.text = TextSearch::Absent,
                }
            }
        }
        said
    }

    fn search_index(&self, t: &struct_index::Target, text: &TextQuery) -> TextRead {
        let spec = self.pack.index_spec();
        let Some(view) = spec.and_then(|s| self.load_view(t, &s).ok()) else {
            return TextRead::NotSearched;
        };
        let mut best = None;
        for n in &view.nodes {
            let words = n.key.words();
            let strings = std::iter::once(&n.name).chain(&n.text);
            for s in strings.chain(n.attrs.values()).chain(&words) {
                match text.find_in(s) {
                    Some(Spelling::Same) => return TextRead::All(Some(Spelling::Same)),
                    found => best = best.or(found),
                }
            }
        }
        TextRead::All(best)
    }

    fn search_bytes(&self, t: &struct_index::Target, text: &TextQuery) -> TextRead {
        let src = self.blobs.reader_of(&t.space, self.doc_id, &t.ver.blob);
        let read = src.ok().and_then(|mut b| text.find_in_bytes(&mut b).ok());
        read.unwrap_or(TextRead::NotSearched)
    }

    fn search_as_type(&self, t: &struct_index::Target, text: &TextQuery) -> TextRead {
        match self.blobs.reader_of(&t.space, self.doc_id, &t.ver.blob) {
            Ok(mut src) => self.pack.holds_text(&mut src, t.ver.size, text),
            Err(_) => TextRead::NotSearched,
        }
    }
}
