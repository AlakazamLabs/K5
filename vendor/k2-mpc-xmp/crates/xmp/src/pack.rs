//! The pack: the kit's `BlobPack` for XMP sidecars and JPEGs.

use std::io::Read;

use k2_mpc_base::index::{IndexDraft, IndexLimits, IndexRefused, IndexSpec};
use k2_mpc_base::session::{AgentWrites, BlobMerge, BlobPack};

use crate::index::{index_file, FORMAT, PACK, VERBS};
use crate::jpeg::read_head;
use crate::merge::merge_app_save;
use crate::mutant;
use crate::xmp::Limits;

/// The pack for XMP sidecars and JPEGs: one per doc.
///
/// It indexes, merges an app's save per unit ([`crate::merge`]) and lets agents write; a host
/// sends their edits through the verbs ([`crate::verbs`]), which patch the XMP and check the
/// result. In a JPEG only the XMP segment is ever rewritten. A save that can't be read or
/// merged, or that clashes with an agent's change, is kept beside: the kit keeps both (the
/// file holds the person's save, and the doc's version before it is a version and the
/// conflict copy). A host opens a DNG, TIFF or raw file with another pack: they are never
/// written into, and their XMP is their sidecar's.
///
/// **The base of a merge is the kit's.** The pack holds nothing between saves: the kit elects
/// the base from the doc's stored versions, so a restart changes nothing, and a host hands the
/// pack no facts ([`crate::merge`], the module's head).
///
/// **A clash is a whole-file conflict.** Where the person and an agent changed one unit
/// differently, the pack doesn't hold the agent's value in its memory, which a restart would
/// lose: the whole save is a conflict, and the kit keeps both. The held-conflict code
/// ([`crate::merge::Conflicts`]) is not wired into the pack; it waits for the kit's durable
/// held conflicts.
#[derive(Debug, Clone, Default)]
pub struct XmpPack {
    /// The reader's limits.
    pub limits: Limits,
}

impl BlobPack for XmpPack {
    fn can_merge(&self) -> bool {
        true
    }

    /// The app's save (`theirs`) merged with the doc (`ours`) from `base`, the base the kit
    /// elects ([`merge_app_save`]). A clash on any unit, or a save that can't be read or merged,
    /// is [`BlobMerge::Conflict`]: the kit keeps both. From its three inputs alone, as the kit
    /// asks it once per candidate base.
    fn merge3_bytes(&self, base: &[u8], ours: &[u8], theirs: &[u8]) -> BlobMerge {
        // (the plant: the doc's own version taken as the base, the stale save's loss)
        let base = if mutant::active("MergeFromOurs") {
            ours
        } else {
            base
        };
        match merge_app_save(base, ours, theirs, &self.limits) {
            Ok(m) if m.conflicts.is_empty() => BlobMerge::Merged(m.bytes),
            // (the plant: a clash merged, the person's value over the agent's)
            Ok(m) if mutant::active("ClashMerged") => BlobMerge::Merged(m.bytes),
            _ => BlobMerge::Conflict,
        }
    }

    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new(PACK, FORMAT, &VERBS))
    }

    /// A sidecar is read whole (up to the reader's limit); a JPEG only up to its first scan
    /// ([`read_head`]), however large its image.
    fn index(
        &self,
        src: &mut dyn Read,
        _size: u64,
        limits: &IndexLimits,
    ) -> Result<IndexDraft, IndexRefused> {
        let max = self.limits.max_bytes;
        let mut first = Vec::new();
        (&mut *src)
            .take(2)
            .read_to_end(&mut first)
            .map_err(IndexRefused::Read)?;
        let mut rest = (&first[..]).chain(src);
        let bytes = if first[..] == [0xff, 0xd8] {
            read_head(&mut rest, max)
                .map_err(IndexRefused::Read)?
                .ok_or_else(|| over(max))?
        } else {
            read_capped(&mut rest, max)?
        };
        index_file(&bytes, &self.limits, limits)
    }

    fn agent_writes(&self) -> AgentWrites {
        AgentWrites::Allowed
    }
}

fn over(max: usize) -> IndexRefused {
    IndexRefused::Unreadable {
        why: format!("over the reader's limit of {max} bytes"),
    }
}

/// Up to `max` bytes of `src`; more is a refusal, read no further.
fn read_capped(src: &mut dyn Read, max: usize) -> Result<Vec<u8>, IndexRefused> {
    let mut out = Vec::new();
    src.take(max as u64 + 1)
        .read_to_end(&mut out)
        .map_err(IndexRefused::Read)?;
    if out.len() > max {
        return Err(over(max));
    }
    Ok(out)
}
