//! A purge by text's reach beside a doc's content (`docs/SESSIONS.md`, "A purge by text"): what
//! the kit keeps about an any-file doc's versions in its own words. Its comments (`annot.rs`),
//! its verb logs (`verb_logs.rs`) and the names its versions were given. The content is bytes of a
//! format the kit can't cut a text out of: the session finds the versions that hold it, and purges
//! them whole when the owner asks.

use redb::{ReadableTable, TableHandle, WriteTransaction};

use super::annot::{address_hits, purge_in};
use super::blob::{dec_version, enc_version, BLOB_VERSIONS};
use super::WriteAs;
use super::{DocId, DocStore, PurgeCounts, Spelling, StoreError, TextQuery, VersionId};
use crate::annot::{AnnotPurge, Attribution};
use crate::index::NodeKey;

/// How many of a doc's comments, verb logs and versions' names hold a purged text in other letters'
/// case: told, and not taken ([`crate::session::PurgeText::any_case`] takes them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OtherSpellings {
    pub comments: u64,
    pub logs: u64,
    pub names: u64,
}

/// The planted fault [`crate::differential::Tier0VerbMutant::PurgeTextKeepsNames`].
pub(super) fn names_kept() -> bool {
    plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::PurgeTextKeepsNames)
    )
}

/// The names of doc `id`'s any-file versions that hold the text go, in `w`. Returns how many. A
/// version without its name stays, but retention can take it from then on.
/// `kept`: the versions a doc promoted from tier 0 kept, where a record that doesn't read is passed
/// over (the purge counts it with the tier-0 history it didn't reach); else it is the error.
pub(super) fn forget_names(
    w: &WriteTransaction,
    id: DocId,
    text: &TextQuery,
    kept: bool,
) -> Result<u64, StoreError> {
    if names_kept() {
        return Ok(0);
    }
    forget_names_by(w, id, &|n| text.takes(n), kept)
}

/// Every name of doc `id`'s any-file versions goes, in `w` (a purge of the whole history of a doc
/// promoted from tier 0: the versions it kept stay). Returns how many. A kept version whose record
/// doesn't read is passed over: the purge has it counted with the tier-0 history it didn't reach.
pub(super) fn forget_every_name(w: &WriteTransaction, id: DocId) -> Result<u64, StoreError> {
    forget_names_by(w, id, &|_| true, true)
}

/// The names of doc `id`'s any-file versions that `goes` takes, in `w`. Returns how many. `kept`:
/// a record that doesn't read is passed over (see [`forget_names`]). The plant
/// `whole-purge-reads-kept-names-strictly`: it is the error again.
fn forget_names_by(
    w: &WriteTransaction,
    id: DocId,
    goes: &dyn Fn(&str) -> bool,
    kept: bool,
) -> Result<u64, StoreError> {
    if !super::history::has_table(w, BLOB_VERSIONS.name())? {
        return Ok(0);
    }
    let mut t = w.open_table(BLOB_VERSIONS)?;
    let mut rows: Vec<(VersionId, Vec<u8>)> = Vec::new();
    for kv in t.range((id, 0)..=(id, u64::MAX))? {
        let (k, v) = kv?;
        let pass = kept && !crate::beta_plant::planted("whole-purge-reads-kept-names-strictly");
        let mut ver = match dec_version(v.value()) {
            Ok(x) => x,
            Err(_) if pass => continue,
            Err(e) => return Err(e),
        };
        let name = ver.name.take_if(|n| goes(n));
        if name.is_some() {
            rows.push((k.value().1, enc_version(&ver)));
        }
    }
    for (vid, b) in &rows {
        t.insert((id, *vid), b.as_slice())?;
    }
    drop(t);
    let vids: Vec<VersionId> = rows.iter().map(|(vid, _)| *vid).collect();
    super::version_authors::drop_blob_in(w, id, &vids)?;
    Ok(rows.len() as u64)
}

impl DocStore {
    /// An owner's purge by text of what the kit keeps beside an any-file doc's content, in one
    /// transaction: its comments with the addresses the text is in, its verb logs in every version,
    /// and its versions' names. `words`: whether an address can hold a word of the file's
    /// ([`crate::session::BlobPack::address_holds_words`]).
    pub(crate) fn blob_purge_text(
        &self,
        id: DocId,
        text: &TextQuery,
        words: &dyn Fn(&NodeKey) -> bool,
        by: &Attribution,
        wa: WriteAs,
    ) -> Result<PurgeCounts, StoreError> {
        let w = self.begin_write(wa)?;
        let what = AnnotPurge::Text(text.as_str().to_owned());
        let (annot, named) =
            match purge_in(&w, &self.threads_live, id, &what, Some(text), words, by)? {
                Ok(x) => x,
                Err(_) => {
                    return Err(StoreError::Corrupt(
                        "annotation thread gone under its purge",
                    ))
                }
            };
        let hits = |s: &str| text.takes(s);
        let goes = |k: &NodeKey, _: Option<VersionId>| {
            words(k) && (named.contains(k) || address_hits(k, &hits))
        };
        let counts = PurgeCounts {
            comments: annot.comments,
            anchors: annot.anchors,
            verb_logs: super::verb_logs::forget_text(&w, id, text, &goes)?,
            version_names: forget_names(&w, id, text, false)?,
            ..PurgeCounts::default()
        };
        w.commit()?;
        Ok(counts)
    }

    /// Where the doc's comments, logs and version names hold the text written differently
    /// ([`Spelling::Different`]): what a purge of the same text in any case would take.
    pub(crate) fn blob_other_spellings(
        &self,
        id: DocId,
        text: &TextQuery,
    ) -> Result<OtherSpellings, StoreError> {
        let other = |s: &str| text.find_in(s) == Some(Spelling::Different);
        let r = self.begin_read()?;
        let names = match super::turns::open_read(&r, BLOB_VERSIONS)? {
            None => 0,
            Some(t) => {
                let mut n = 0;
                for kv in t.range((id, 0)..=(id, u64::MAX))? {
                    let name = dec_version(kv?.1.value())?.name;
                    n += u64::from(name.is_some_and(|x| other(&x)));
                }
                n
            }
        };
        Ok(OtherSpellings {
            comments: super::annot::count_comments(&r, id, &other)?,
            logs: super::verb_logs::count_logs(&r, id, &other)?,
            names,
        })
    }
}
