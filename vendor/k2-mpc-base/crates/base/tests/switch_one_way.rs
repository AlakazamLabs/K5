//! The engine switch goes one way, to the native engine (v0.29.0): the calls back to the
//! standard engine and the revert are gone with their agent verbs, and the two refusals only the
//! revert gave are retired, never given out again.

use std::sync::Arc;

use k2_mpc_base::errors::{entries, lookup, Status};
use k2_mpc_base::parity::Registry;
use k2_mpc_base::session::{Pack, TextFilePack};

/// The verbs that are gone.
const GONE: [&str; 2] = ["switch_to_standard", "revert_switch"];

/// The kit's registry for a text pack holds no verb back to the standard engine and no revert:
/// an agent's `switch_to_standard` or `revert_switch` is a verb not in the registry, which the
/// parity harness refuses as such (`verb ... is not in the registry`). The one-way verbs stay.
#[test]
fn the_switch_back_verbs_are_not_in_the_registry() {
    let pack: Arc<dyn Pack> = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let r = Registry::for_pack(pack.as_ref()).expect("the registry");
    for kept in ["switch_to_native", "confirm_switch", "engine_info"] {
        assert!(r.get(kept).is_some(), "control: {kept} is a registry verb");
    }
    for gone in GONE {
        assert!(
            r.get(gone).is_none(),
            "row: {gone} is still a registry verb"
        );
    }
}

/// `MPC-E194` and `MPC-E195`, the revert's refusals, are retired at 0.29.0 and still explained
/// (never reused); no entry names a verb that is gone; and `MPC-E169`, which an open's restore of
/// an old copy on the native engine gives on a build without it, names its next step: an open
/// with a build that has the engine.
#[test]
fn the_revert_refusals_are_retired() {
    for id in ["MPC-E194", "MPC-E195"] {
        let e = lookup(id).unwrap_or_else(|| panic!("row: {id} is gone from the registry"));
        assert_eq!(e.status, Status::Retired("0.29.0"), "row: {id} is retired");
    }
    let mut seen = 0;
    for e in entries() {
        for gone in GONE {
            assert!(!e.verbs.contains(&gone), "row: {} names {gone}", e.id);
        }
        seen += 1;
    }
    assert!(seen > 100, "control: entries walked: {seen}");
    let e = lookup("MPC-E169").expect("MPC-E169");
    let step = e.step.expect("row: MPC-E169 has a next step");
    assert_eq!(step.verb, "open", "row: MPC-E169's step is an open");
    assert!(
        step.why.contains("a build that has the native engine"),
        "row: MPC-E169's step says with what: {:?}",
        step.why
    );
}
