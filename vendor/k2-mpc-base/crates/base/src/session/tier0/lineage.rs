//! The base of an outside save when the file holds the kit's write (`docs/SESSIONS.md`, "Tier
//! 0", "A save over the kit's write"): what the file held since the last outside save, read
//! from the doc's stored versions, so a restart changes nothing and nothing new is stored.
//!
//! An app that saves made its save on the last outside save or on an image the kit wrote after
//! it ("one outside writer at a time", the assumption the kit already makes when it merges a
//! save from what the file held). Which one is not known, so each is a candidate base: the pack
//! merges the save from every one ([`BlobPack::merge3_bytes`]), and the kit takes the merge only
//! when every candidate gives the same bytes. Then it is the merge from the save's real base,
//! whichever that was. A save that read the kit's writes in merges; a stale save disagrees on
//! exactly what the kit wrote, and keeps both.

use super::*;

/// The most distinct images the kit may have written to the file since the last outside save
/// for a save's base to be known from them; past it the save keeps both, as every save over the
/// kit's write did before. Used up by the kit's writes to the file (an agent's write, a restore,
/// a merge written back) while no outside save comes in; each costs one read of at most
/// [`Config::blob_merge_max_bytes`] and one merge by the pack, at that save only. Given back by
/// the next outside save taken in, whatever became of it: the lineage starts again from it.
pub(crate) const OUTSIDE_IMAGES_MAX: usize = 8;

/// What the file held since the last outside save, as the doc's versions say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Images {
    /// The file holds its own: the last outside save, or the first version read from it. The
    /// save's one base is what the file held, as ever.
    Outside,
    /// The file holds the kit's write: the last outside save, then each distinct image the kit
    /// wrote since, oldest first, the last being what the file holds.
    Since(Vec<BlobId>),
    /// Not known (no outside save among the versions read, a purged image, more than
    /// [`OUTSIDE_IMAGES_MAX`] of the kit's): the save keeps both.
    Unknown,
}

/// The planted fault [`crate::differential::LineageMutant::NewestOnly`].
fn newest_only() -> bool {
    plant_on!(
        crate::differential::lineage_mutant()
            == Some(crate::differential::LineageMutant::NewestOnly)
    )
}

/// The planted fault [`crate::differential::LineageMutant::OldestOnly`].
fn oldest_only() -> bool {
    plant_on!(
        crate::differential::lineage_mutant()
            == Some(crate::differential::LineageMutant::OldestOnly)
    )
}

/// The planted fault [`crate::differential::LineageMutant::CapIgnored`].
fn cap_ignored() -> bool {
    plant_on!(
        crate::differential::lineage_mutant()
            == Some(crate::differential::LineageMutant::CapIgnored)
    )
}

/// The planted fault [`crate::differential::LineageMutant::BoundaryIgnored`].
fn boundary_ignored() -> bool {
    plant_on!(
        crate::differential::lineage_mutant()
            == Some(crate::differential::LineageMutant::BoundaryIgnored)
    )
}

impl BlobSession {
    /// What the file held since the last outside save, when it holds `synced` and the doc's head
    /// is `head`: the doc's latest [`LINEAGE_VERSIONS_READ`] versions back from head, from the
    /// newest that holds `synced` (any above it never reached the file: a write-back waiting on
    /// a lease, a hold or a failed write) back to the last that is the file's own. A version the
    /// kit wrote but that never reached the file (one written over before its write-back) is one
    /// candidate more: a merge every candidate gives is still the merge from the real base.
    pub(super) fn file_images(
        &self,
        store: &DocStore,
        head: VersionId,
        synced: BlobId,
    ) -> Result<Images> {
        let versions = store.blob_versions_back(self.doc_id, head, LINEAGE_VERSIONS_READ)?;
        let mut held = versions
            .iter()
            .map(|(_, v)| v)
            .skip_while(|v| v.blob != synced);
        let Some(first) = held.next() else {
            return Ok(Images::Unknown);
        };
        if !kit_wrote(first) {
            return Ok(Images::Outside);
        }
        let mut images = vec![first.blob];
        for v in held {
            if v.redacted {
                return Ok(Images::Unknown);
            }
            let outside = !kit_wrote(v) && !boundary_ignored();
            if !images.contains(&v.blob) {
                if !outside && images.len() >= OUTSIDE_IMAGES_MAX && !cap_ignored() {
                    return Ok(Images::Unknown);
                }
                images.push(v.blob);
            }
            if outside {
                images.reverse();
                return Ok(Images::Since(images));
            }
        }
        Ok(Images::Unknown)
    }

    /// The save `theirs` merged with `ours` from each of `bases`, one read at a time: the merge
    /// when every base gives [`BlobMerge::Merged`] with the same bytes, else `None` (a base that
    /// can't be read, a conflict, an unsupported merge, or two merges that differ).
    pub(super) fn merge_from_each(
        &self,
        bases: &[BlobId],
        ours: &[u8],
        theirs: &[u8],
        read: &dyn Fn(&BlobId) -> std::result::Result<Vec<u8>, BlobError>,
    ) -> Option<Vec<u8>> {
        let last = bases.len().saturating_sub(1);
        let mut agreed: Option<Vec<u8>> = None;
        for (i, id) in bases.iter().enumerate() {
            if (newest_only() && i != last) || (oldest_only() && i != 0) {
                continue;
            }
            let base = read(id).ok()?;
            let BlobMerge::Merged(m) = self.pack.merge3_bytes(&base, ours, theirs) else {
                return None;
            };
            match &agreed {
                Some(a) if *a != m => return None,
                Some(_) => {}
                None => agreed = Some(m),
            }
        }
        agreed
    }
}
