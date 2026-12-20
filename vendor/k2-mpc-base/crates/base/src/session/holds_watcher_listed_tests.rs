//! `holds_watcher_listed` (the agents-working contract r1, 6.3): an agent that joins past
//! `participants_max` watches (no roster row), and has a row in the holds index all the same,
//! marked `watcher`: hidden is never invisible.
//!
//! Plant: `holds-drop-watchers` (the index skips watching connections).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_watcher_listed() {
    let f = fx_with("watcher", |c| c.participants_max = 2);
    for d in [f.text("ws", "plan.md"), f.grid("ws", "list.csv")] {
        let eye = d.join(person("p1"), Stay::Held);
        let _p2 = d.join(person("p2"), Stay::Held);
        let _a = d.join(agent("a"), Stay::Held);
        let k = d.key();
        assert!(
            !d.roster(eye).iter().any(|e| e.participant.pid == "a"),
            "a joined past participants_max has a roster row"
        );
        let rows: Vec<HoldRow> = f.rows_of("a").into_iter().filter(|r| r.key == k).collect();
        assert_eq!(rows.len(), 1, "a watcher has no row in the index: {k:?}");
        assert!(rows[0].watcher, "the row doesn't say it watches");
        assert!(rows[0].held, "the watcher's hold");
        assert_eq!(rows[0].mode, HoldMode::Viewing, "a watcher views");
    }
    let c = f.mgr.holds_counts(&HoldsFilter::all());
    assert_eq!(c.watchers, 2, "the counts: {c:?}");
    println!("HOLDS-WATCHER docs=2 watchers={}", c.watchers);
}
