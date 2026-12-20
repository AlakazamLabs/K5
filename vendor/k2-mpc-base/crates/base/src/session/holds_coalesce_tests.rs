//! `holds_coalesce` (the agents-working contract r1, 6.3): 1,000 calls on one row inside one
//! flush interval, each changing its doing line, make one `Changed` at the flush, holding the
//! latest line; and nothing before it.
//!
//! Plant: `holds-no-coalesce` (each call's row is sent).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_coalesce() {
    let f = fx("coalesce");
    let d = f.text("ws", "plan.md");
    let a = d.join(agent("a"), Stay::Held);
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    drain(&rx);
    for i in 0..1_000 {
        d.set_doing(a, Some(&format!("step {i}"))).unwrap();
    }
    assert!(drain(&rx).is_empty(), "an event before the flush");
    f.flush();
    let evs = drain(&rx);
    let changed: Vec<&HoldsEvent> = evs
        .iter()
        .filter(|e| matches!(e, HoldsEvent::Changed { pid, .. } if pid == "a"))
        .collect();
    assert_eq!(
        changed.len(),
        1,
        "not one change for the row in the flush: {}",
        changed.len()
    );
    let HoldsEvent::Changed { patch, .. } = changed[0] else {
        unreachable!("filtered above")
    };
    assert_eq!(
        patch.doing,
        Some(Some("step 999".to_owned())),
        "the change holds the latest line"
    );
    println!("HOLDS-COALESCE calls=1000 changed={}", changed.len());
}
