//! A pack's check of every live change ([`Pack::check_edit`]; docs/SESSIONS.md, "A pack's
//! check of every live change"): asked by [`Session::commit`] for each step of every change,
//! whoever makes it, before the step applies. A child of `live`, so it works on the session's
//! own state.

use super::*;

/// The planted fault [`crate::differential::KeyedMutant::EditCheckDropped`].
fn planted_edit_check_dropped() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::EditCheckDropped)
    )
}

/// The planted fault [`crate::differential::KeyedMutant::NeighboursOptInIgnored`].
fn planted_neighbours_opt_in_ignored() -> bool {
    plant_on!(
        crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::NeighboursOptInIgnored)
    )
}

impl Session {
    /// The pack's verdict on `edits`, one step of a change about to apply, on the doc as it is
    /// now (for a later step of a change, after the steps before it): a refusal is
    /// [`SessionError::PackRefused`] (`MPC-E823`). Nothing is asked of a pack that doesn't opt
    /// in ([`Pack::checks_edits`]), and no view is built for it. A pack that asks for them
    /// ([`Pack::checks_edit_neighbours`]) gets each restore's and move's neighbours on the view
    /// (`crate::neighbours`: the engine's places of the keys the step names, one read a list,
    /// before the step applies); any other pack's view carries none and nothing is read.
    pub(super) fn check_edit(&self, st: &mut State, edits: &[Edit]) -> Result<()> {
        if !self.pack.checks_edits() || planted_edit_check_dropped() {
            return Ok(());
        }
        prof!("commit.check_edit");
        // the live view (no copy) of a keyed doc that isn't a table; dropped before the step
        // applies, which keeps the live view in step (holding it would copy it)
        let mut view = self.verb_view(st)?;
        let asks = self.pack.checks_edit_neighbours() || planted_neighbours_opt_in_ignored();
        if asks && crate::neighbours::wanted(edits) {
            prof!("commit.check_edit_neighbours");
            let found = crate::neighbours::of(
                edits,
                |root| view.list(root),
                |root, keys| st.doc.places_of(root, keys),
            )?;
            view = view.with_neighbours(found);
        }
        self.pack
            .check_edit(&view, edits)
            .map_err(SessionError::PackRefused)
    }
}
