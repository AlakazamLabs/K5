//! `holds_behind_snapshot` (the agents-working contract r1, 6.3): a subscriber that stops
//! reading past its queue (`roster_queue`) loses the deltas it can't take and gets a fresh
//! `Snapshot` once it has room, never a gap without one; its table is the index again after it.
//!
//! Plant: `holds-behind-no-snapshot` (it just misses what it couldn't take).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_behind_snapshot() {
    let queue = 4;
    let f = fx_with("behind", |c| c.roster_queue = queue);
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    let mut table = Table::default();
    let mut got = drain(&rx);
    // the subscriber stops reading: 20 opens, more than its queue
    let docs: Vec<Doc> = (0..20).map(|i| f.text("ws", &format!("d{i}.md"))).collect();
    let conns: Vec<ConnId> = docs
        .iter()
        .map(|d| d.join(agent("a"), Stay::Held))
        .collect();
    f.flush();
    // and reads again; then one more change each
    got.extend(drain(&rx));
    f.flush();
    got.extend(drain(&rx));
    for (d, c) in docs.iter().zip(&conns).take(3) {
        d.set_doing(*c, Some("after falling behind")).unwrap();
    }
    f.flush();
    got.extend(drain(&rx));
    let mut last = 0;
    let mut snapshots = 0;
    for e in &got {
        match e {
            HoldsEvent::Snapshot { seq, .. } => {
                snapshots += 1;
                last = *seq;
            }
            e => {
                assert!(
                    e.seq() == last + 1,
                    "a gap without a snapshot: {} after {last} ({e:?})",
                    e.seq()
                );
                last = e.seq();
            }
        }
        table.apply(e);
    }
    assert!(
        snapshots >= 2,
        "the snapshot after falling behind never came: {got:?}"
    );
    assert_eq!(table.sorted(), f.rows(), "the table after falling behind");
    println!(
        "HOLDS-BEHIND queue={queue} events={} snapshots={snapshots}",
        got.len()
    );
}
