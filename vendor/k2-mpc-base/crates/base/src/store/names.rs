//! Who gave a version its name: a person, or a program (an agent, an app). A person's name
//! protects a version until a person takes it off. Programs' names protect the last
//! [`PROGRAM_NAMES_KEPT`] of a doc, all programs together: a script that names a version at every
//! run would fill the store otherwise, and each run may be another participant. Past that the one
//! named longest ago competes with the rest, its name on it (`thin.rs`).
//!
//! The record says only *that* a program gave the name, never which: the versions' ids, oldest
//! name first, in slot [`PROGRAM_NAMES`] of the doc's `sync` rows (an any-file doc's `blob_sync`
//! rows: its versions are never thinned, so there it only says who may change the name), as the version an
//! app opened (`opened.rs`): no format bump, a kit that doesn't know the slot carries it through a
//! rewrite and erases it with the doc. A named version it doesn't hold counts as a person's:
//! one named before this record, by an older kit, or in a doc that was tier 0 then. An older kit
//! never thins a named version, so it keeps every one.

use redb::{ReadableTable, Table, TableDefinition};

use super::blob::{self, BLOB_SYNC, BLOB_VERSIONS};
use super::enc::{R, W};
use super::WriteAs;
use super::{dec_version_full, enc_version_redacted, VersionInfo};
use super::{thin::Kept, DocId, DocStore, StoreError, VersionId, SYNC, VERSIONS};
use crate::beta_plant::planted;

/// The `sync` table's slot of the record (0 to 2 disk sync, 3 the version an app opened).
pub(super) const PROGRAM_NAMES: u8 = 4;

/// How many versions programs' names protect, per doc.
pub(crate) const PROGRAM_NAMES_KEPT: usize = 100;

/// Who gives a name, or takes it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Namer {
    Person,
    /// An agent or an app.
    Program,
}

fn enc(ids: &[VersionId]) -> Vec<u8> {
    let mut w = W::default();
    w.u8(1).u32(ids.len() as u32);
    for id in ids {
        w.u64(*id);
    }
    w.0
}

/// A record this kit can't read (a later kit's) holds no name: each then counts as a person's, and
/// none is lost by it.
fn dec(b: &[u8]) -> Vec<VersionId> {
    let read = || -> Result<Vec<VersionId>, StoreError> {
        let mut r = R::new(b, "program names");
        if r.u8()? != 1 {
            return Err(StoreError::Corrupt("program names record version"));
        }
        let ids = (0..r.u32()?)
            .map(|_| r.u64())
            .collect::<Result<_, StoreError>>()?;
        r.end()?;
        Ok(ids)
    };
    read().unwrap_or_default()
}

/// The versions whose name a program gave and that lost its protection: all but the last
/// [`PROGRAM_NAMES_KEPT`] still there and named.
pub(super) fn lapsed(heads: &[VersionInfo], by_program: &[VersionId]) -> Kept {
    if planted("program-names-all-kept") {
        return Kept::new();
    }
    let named: Kept = heads
        .iter()
        .filter(|v| v.name.is_some())
        .map(|v| v.id)
        .collect();
    let there: Vec<_> = by_program.iter().filter(|v| named.contains(v)).collect();
    let past = there.len().saturating_sub(PROGRAM_NAMES_KEPT);
    there[..past].iter().map(|v| **v).collect()
}

/// Where a doc's record is: a live doc's `sync` rows, an any-file doc's `blob_sync` rows.
type Rows = TableDefinition<'static, (u64, u8), &'static [u8]>;
pub(super) const LIVE: Rows = SYNC;
const ANY_FILE: Rows = BLOB_SYNC;

fn rows_of(any_file: bool) -> Rows {
    match any_file {
        true => ANY_FILE,
        false => LIVE,
    }
}

/// Change doc `id`'s record in `w`; an empty one is no row.
pub(super) fn update_in(
    w: &redb::WriteTransaction,
    rows: Rows,
    id: DocId,
    change: impl FnOnce(&mut Vec<VersionId>),
) -> Result<(), StoreError> {
    let mut t = w.open_table(rows)?;
    let was = t
        .get((id, PROGRAM_NAMES))?
        .map(|b| dec(b.value()))
        .unwrap_or_default();
    let mut ids = was.clone();
    change(&mut ids);
    if ids.is_empty() && !was.is_empty() {
        t.remove((id, PROGRAM_NAMES))?;
    } else if ids != was {
        t.insert((id, PROGRAM_NAMES), enc(&ids).as_slice())?;
    }
    Ok(())
}

/// Note that `by` gave version `vid` its name, or took it off (`named` false).
pub(super) fn note_in(
    w: &redb::WriteTransaction,
    rows: Rows,
    id: DocId,
    vid: VersionId,
    by: Namer,
    named: bool,
) -> Result<(), StoreError> {
    update_in(w, rows, id, |ids| {
        ids.retain(|v| *v != vid);
        if named && by == Namer::Program && !planted("program-name-not-noted") {
            ids.push(vid);
        }
    })
}

/// Version `vid` under `name`, or none, all else as it is stored (the spans a purge removed too).
pub(super) fn set_name_in(
    t: &mut Table<(u64, u64), &'static [u8]>,
    id: DocId,
    vid: VersionId,
    name: Option<&str>,
) -> Result<(), StoreError> {
    let (mut v, redacted) = dec_version_full(
        t.get((id, vid))?
            .ok_or(StoreError::NoVersion(id, vid))?
            .value(),
    )
    .map_err(|_| StoreError::VersionUnreadable(id, vid))?;
    super::history::versions_written(id, false);
    v.name = name.map(str::to_owned);
    let b = match planted("name-forgets-purge") {
        true => enc_version_redacted(&v, &[]),
        false => enc_version_redacted(&v, &redacted),
    };
    t.insert((id, vid), b.as_slice())?;
    Ok(())
}

impl DocStore {
    /// The versions whose name a program gave, the oldest name first. May hold one that is gone.
    /// `any_file`: an any-file doc's.
    pub(crate) fn program_names(
        &self,
        id: DocId,
        any_file: bool,
    ) -> Result<Vec<VersionId>, StoreError> {
        let r = self.begin_read()?;
        let t = r.open_table(rows_of(any_file))?;
        let b = t.get((id, PROGRAM_NAMES))?;
        Ok(b.map(|b| dec(b.value())).unwrap_or_default())
    }

    /// Whether `by` may change the name version `vid` has: a person any, a program one that a
    /// program gave. A name nothing is noted for counts as a person's.
    pub(crate) fn may_rename(
        &self,
        id: DocId,
        vid: VersionId,
        any_file: bool,
        by: Namer,
    ) -> Result<bool, StoreError> {
        Ok(by == Namer::Person
            || self.program_names(id, any_file)?.contains(&vid)
            || planted("persons-name-unguarded"))
    }

    /// Name (or rename) a version, as a person.
    pub fn name_version(&self, id: DocId, vid: VersionId, name: &str) -> Result<(), StoreError> {
        self.set_version_name(id, vid, Some(name), Namer::Person, None, WriteAs::Kit)
    }

    /// Name a version, or take its name off (`None`), and note who did: whether a person or a
    /// program (`by`), and who (`pid`, kept beside the version: `version_authors.rs`). Whether they
    /// may is the caller's to ask ([`DocStore::may_rename`]).
    pub(crate) fn set_version_name(
        &self,
        id: DocId,
        vid: VersionId,
        name: Option<&str>,
        by: Namer,
        pid: Option<&str>,
        wa: WriteAs,
    ) -> Result<(), StoreError> {
        let w = self.begin_write(wa)?;
        let v = {
            let mut t = w.open_table(VERSIONS)?;
            set_name_in(&mut t, id, vid, name)?;
            let v = t.get((id, vid))?.ok_or(StoreError::NoVersion(id, vid))?;
            super::dec_version(v.value())?
        };
        note_in(&w, LIVE, id, vid, by, name.is_some())?;
        let pid = pid.filter(|_| name.is_some());
        super::version_authors::name_in(&w, id, vid, &v, pid, self.keeps_history_details())?;
        w.commit()?;
        self.versions_moved(id);
        Ok(())
    }
    /// Name (or rename) a blob doc's version, as a person.
    pub fn name_blob_version(
        &self,
        id: DocId,
        vid: VersionId,
        name: &str,
    ) -> Result<(), StoreError> {
        self.set_blob_version_name(id, vid, Some(name), Namer::Person, None, WriteAs::Kit)
    }

    /// [`DocStore::set_version_name`] for a blob doc's version.
    pub(crate) fn set_blob_version_name(
        &self,
        id: DocId,
        vid: VersionId,
        name: Option<&str>,
        by: Namer,
        pid: Option<&str>,
        wa: WriteAs,
    ) -> Result<(), StoreError> {
        let w = self.begin_write(wa)?;
        {
            let mut t = w.open_table(BLOB_VERSIONS)?;
            let mut v = blob::dec_version(
                t.get((id, vid))?
                    .ok_or(StoreError::NoVersion(id, vid))?
                    .value(),
            )?;
            v.name = name.map(str::to_owned);
            t.insert((id, vid), blob::enc_version(&v).as_slice())?;
        }
        note_in(&w, ANY_FILE, id, vid, by, name.is_some())?;
        match (name, pid) {
            (Some(name), Some(pid)) => {
                let keep = self.keeps_history_details();
                super::version_authors::name_blob_in(&w, id, vid, name, Some(pid), keep)?
            }
            _ => super::version_authors::drop_blob_in(&w, id, &[vid])?,
        }
        w.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record's layout, version 1, is frozen; one of another version, or cut short, reads as no
    /// name by a program, never as damage.
    #[test]
    fn the_record_is_read_back_and_an_unknown_one_is_empty() {
        let bytes = [
            1, 2, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(enc(&[7, 3]), bytes, "row: the layout");
        assert_eq!(dec(&bytes), [7, 3], "row: read back in order");
        assert_eq!(dec(&enc(&[])), [0u64; 0], "row: empty");
        let mut later = bytes;
        later[0] = 2;
        for b in [&later[..], &bytes[..20], &[1, 255, 255, 255, 255], &[]] {
            assert_eq!(dec(b), [0u64; 0], "row: {b:?}");
        }
    }
}
