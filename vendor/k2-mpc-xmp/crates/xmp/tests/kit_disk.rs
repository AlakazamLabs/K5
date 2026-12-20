//! The pack under the kit's disk sync, on a real temp folder: an app's save of a sidecar while
//! an agent writes through the kit. The kit elects each save's base from the doc's stored
//! versions; the host hands the pack no facts, and a restart changes nothing. The rows are in
//! `tests/support/kit.rs`, shared with the planted bugs (`tests/mutants.rs`).

mod support;

use support::kit::*;

#[test]
fn a_save_racing_an_agent_s_write_merges() {
    row_a_save_racing_an_agent_s_write_merges().unwrap();
}

#[test]
fn a_save_that_read_the_agent_s_write_merges() {
    row_a_save_that_read_the_agent_s_write_merges().unwrap();
}

#[test]
fn a_stale_save_after_a_write_back_keeps_the_agent_s_change() {
    row_a_stale_save_after_a_write_back_keeps_the_agent_s_change().unwrap();
}

#[test]
fn g3_a_stale_save_under_a_lease_never_drops_the_kit_s_write() {
    row_g3_a_stale_save_under_a_lease_never_drops_the_kit_s_write().unwrap();
}

#[test]
fn the_base_survives_a_restart() {
    row_the_base_survives_a_restart().unwrap();
}

#[test]
fn a_clash_keeps_both() {
    row_a_clash_keeps_both().unwrap();
}
