//! `holds_seq_order` (the agents-working contract r1, 6.3): over interleaved docs, every event
//! after the first snapshot takes a higher number than the one before (never the same, never
//! lower), and one row's events keep their order: it opens, changes, leaves, and opens again.
//! A filtered subscriber sees gaps, never a lower number.
//!
//! Plant: `holds-seq-reuse` (a change reuses the last number).

use std::collections::HashMap;

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_seq_order() {
    let f = fx("seq");
    let docs: Vec<Doc> = (0..6).map(|i| f.mixed("ws", i)).collect();
    let other = f.text("other", "x.md");
    let all = f.mgr.subscribe_holds(HoldsFilter::all());
    let ws = f.mgr.subscribe_holds(HoldsFilter::all().space("ws"));
    let mut conns = Vec::new();
    for round in 0..5usize {
        for (i, d) in docs.iter().enumerate() {
            let pid = format!("a{}", (i + round) % 3);
            let c = d.join(agent(&pid), Stay::Held);
            let _ = d.set_doing(c, Some(&format!("round {round}")));
            conns.push((i, c));
        }
        let oc = other.join(agent("z"), Stay::Held);
        let _ = other.set_doing(oc, Some("elsewhere"));
        f.flush();
        // every other connection leaves, interleaved across the docs
        let mut k = 0;
        conns.retain(|(i, c)| {
            k += 1;
            if k % 2 == 0 {
                docs[*i].leave(*c);
                false
            } else {
                true
            }
        });
        other.leave(oc);
        f.flush();
    }
    // and one change at the end, on a row still here
    let (i, c) = conns[0];
    docs[i].set_doing(c, Some("the last line")).unwrap();
    f.flush();
    for (name, rx) in [("all", &all), ("ws", &ws)] {
        let evs = drain(rx);
        assert!(
            matches!(evs.first(), Some(HoldsEvent::Snapshot { .. })),
            "{name}: the first event isn't a snapshot"
        );
        // the run formed what it orders: opens, changes and leaves after the snapshot (a run with
        // none would pass the order checks below without checking anything)
        let count = |k: &str| {
            evs.iter()
                .filter(|e| match e {
                    HoldsEvent::Opened { .. } => k == "opened",
                    HoldsEvent::Changed { .. } => k == "changed",
                    HoldsEvent::Left { .. } => k == "left",
                    _ => false,
                })
                .count()
        };
        let (opened, changed, left) = (count("opened"), count("changed"), count("left"));
        assert!(
            opened > 0 && changed > 0 && left > 0,
            "{name}: no opens ({opened}), changes ({changed}) or leaves ({left}) to order"
        );
        let mut last = evs[0].seq();
        // per row: the state it was last left in
        let mut state: HashMap<(String, String), &str> = HashMap::new();
        for e in &evs[1..] {
            assert!(
                e.seq() > last,
                "{name}: number {} after {last}: repeated or lower ({e:?})",
                e.seq()
            );
            last = e.seq();
            let (k, p, to) = match e {
                HoldsEvent::Opened { row, .. } => (row.key.path.clone(), row.pid.clone(), "open"),
                HoldsEvent::Changed { key, pid, .. } => (key.path.clone(), pid.clone(), "changed"),
                HoldsEvent::Left { key, pid, .. } => (key.path.clone(), pid.clone(), "left"),
                other => panic!("{name}: an event this row makes none of: {other:?}"),
            };
            let was = state
                .get(&(k.clone(), p.clone()))
                .copied()
                .unwrap_or("left");
            let ok = matches!(
                (was, to),
                ("left", "open") | ("open" | "changed", "changed") | ("open" | "changed", "left")
            );
            assert!(ok, "{name}: {p} in {k}: {to} after {was}");
            state.insert((k, p), to);
        }
        if name == "ws" {
            assert!(
                evs.iter().all(|e| match e {
                    HoldsEvent::Opened { row, .. } => row.key.space == "ws",
                    HoldsEvent::Changed { key, .. } | HoldsEvent::Left { key, .. } =>
                        key.space == "ws",
                    _ => true,
                }),
                "ws: another space's event"
            );
        }
        println!(
            "HOLDS-SEQ {name} events={} opened={opened} changed={changed} left={left}",
            evs.len()
        );
    }
}
