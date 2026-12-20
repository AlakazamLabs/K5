//! The planted bugs (`--features mutants`): each plants one bug in the writer or the merge, and
//! the row written for it must pass without it and fail under it. A plant no row catches fails
//! the run, so these rows are shown to be able to fail.
#![cfg(feature = "mutants")]

mod support;

use k2_mpc_xmp::mutant;
use support::kit;
use support::rows::*;

type Row = fn() -> Result<(), String>;

/// Each plant, its row, and what the row must say under it: a row that fails for another reason
/// hasn't caught it.
const PLANTS: &[(&str, Row, &str)] = &[
    // a write that loses a property it wasn't asked about: the writer's read-back check stops it
    (
        "PropertyDropped",
        row_a_write_keeps_every_other_property,
        "a property not named was changed",
    ),
    // ... and the row itself sees it where the check is gone too
    (
        "PropertyDroppedAndUnchecked",
        row_a_write_keeps_every_other_property,
        "isn't in the written file",
    ),
    // a new property under its namespace's usual prefix, which the file binds to another one
    (
        "PrefixMixedUp",
        row_a_new_property_is_in_its_own_namespace,
        "in the namespace its usual prefix names here",
    ),
    // a change in length that the packet's padding doesn't take
    (
        "PaddingNotKept",
        row_the_padding_takes_a_change_in_length,
        "before, with the label",
    ),
    // the merge from the doc's own version, not the base the kit hands in: a stale save taken
    // whole, the agent's change gone from the file with no conflict
    (
        "MergeFromOurs",
        kit::row_g3_a_stale_save_under_a_lease_never_drops_the_kit_s_write,
        "the agent's exposure dropped with no conflict",
    ),
    (
        "MergeFromOurs",
        kit::row_a_stale_save_after_a_write_back_keeps_the_agent_s_change,
        "expected a conflict, got Merged",
    ),
    // a clash answered as a merge: the person's value over the agent's, with no copy
    (
        "ClashMerged",
        kit::row_a_clash_keeps_both,
        "the agent's version is the conflict copy",
    ),
];

#[test]
fn every_plant_is_caught_by_its_row() {
    let mut missed = Vec::new();
    for (name, row, says) in PLANTS {
        if let Err(e) = row() {
            panic!("{name}'s row fails without the plant: {e}");
        }
        match mutant::with(name, *row) {
            Err(e) if e.contains(says) => println!("plant {name}: caught ({e})"),
            Err(e) => missed.push(format!("{name}: its row fails of something else: {e}")),
            Ok(()) => missed.push(format!("{name}: its row passes")),
        }
    }
    assert!(missed.is_empty(), "plants no row caught: {missed:?}");
    println!("mutants: {} planted, {} caught", PLANTS.len(), PLANTS.len());
}
