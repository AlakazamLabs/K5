//! **Markups** of a blob doc (`docs/SESSIONS.md`, "Markups"): a file type's verb that serves
//! [`PersonAction::Annotate`] marks the file up (a highlight, a note on a page) rather than
//! changing what it says, and the log, blame and undo name its versions so.
//!
//! Nothing is stored for it: a version's record has its verb's name (`blob_verbs`), and the
//! file type says what that verb is. So versions an older kit recorded are named too, and an
//! older kit reads a store written here as it always did.

use std::collections::BTreeSet;

use super::*;
use crate::parity::PersonAction;

impl BlobVerb {
    /// Whether what it makes is a **markup**: an edit verb that serves
    /// [`PersonAction::Annotate`], and no other action but [`PersonAction::Mention`]. A verb
    /// that also rewrites is not one.
    pub fn is_markup(&self) -> bool {
        self.kind == BlobVerbKind::Edit
            && self.serves.contains(&PersonAction::Annotate)
            && self
                .serves
                .iter()
                .all(|a| matches!(a, PersonAction::Annotate | PersonAction::Mention))
    }
}

/// The markups among `versions` (a blob doc's, oldest first), by `pack`'s verbs: a version a
/// markup verb made; a batch whose every call is one; a revert, an undo or a redo of a markup.
/// A verb `pack` doesn't have is none.
pub(super) fn markups(
    pack: &dyn BlobPack,
    versions: &[(VersionId, BlobVersion)],
) -> BTreeSet<VersionId> {
    let mut out = BTreeSet::new();
    let verbs = pack.verbs();
    // the planted fault: a markup is named as any other write
    if !verbs.iter().any(BlobVerb::is_markup)
        || plant_on!(
            crate::differential::tier0_verb_mutant()
                == Some(crate::differential::Tier0VerbMutant::MarkupNotNamed)
        )
    {
        return out;
    }
    // the planted fault: one markup makes the whole batch one
    let any_call = plant_on!(
        crate::differential::tier0_verb_mutant()
            == Some(crate::differential::Tier0VerbMutant::MarkupAnyCall)
    );
    let marks = |name: &str| verbs.iter().any(|v| v.name == name && v.is_markup());
    for (vid, v) in versions {
        let is = match (v.revert, v.verb.as_deref()) {
            (Some(r), _) => out.contains(&r.version),
            (None, Some(_)) if !v.calls.is_empty() => {
                if any_call {
                    v.calls.iter().any(|c| marks(c))
                } else {
                    v.calls.iter().all(|c| marks(c))
                }
            }
            (None, Some(verb)) => marks(verb),
            (None, None) => false,
        };
        if is {
            out.insert(*vid);
        }
    }
    out
}
