//! `holds_index_flat_soak` and `holds_coalesce_soak` (the agents-working contract r1, 3.3 and
//! 6.3): rounds of join, edit, doing and leave churn over many docs. After every round the
//! index's own sizes are back where they started (no row, no expiry entry, one link a loaded
//! doc): nothing grows with time. And a flush sends at most one change a row, however many calls
//! the round made. Counts, never timings or memory readings. The rounds and docs are the gate's
//! (`K2MB_HOLDS_SOAK_ROUNDS`, `K2MB_HOLDS_SOAK_DOCS`; longer for a soak run by hand).

use std::collections::HashMap;

use super::holds_test_kit::*;
use super::*;

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[test]
fn holds_index_flat_soak() {
    let rounds = env("K2MB_HOLDS_SOAK_ROUNDS", 20);
    let n = env("K2MB_HOLDS_SOAK_DOCS", 120);
    let f = fx("flat-soak");
    let docs: Vec<Doc> = (0..n).map(|i| f.mixed("ws", i)).collect();
    f.flush();
    let base = f.mgr.holds_sizes_for_tests();
    assert_eq!(
        base,
        (0, 0, n),
        "the start: no row, no expiry, one link a doc"
    );
    let mut most = 0;
    for round in 0..rounds {
        let mut conns = Vec::new();
        for (i, d) in docs.iter().enumerate() {
            let c = d.join(agent(&format!("a{}", i % 7)), Stay::Held);
            d.edit(c, round);
            let _ = d.set_doing(c, Some(&format!("round {round}")));
            conns.push((d, c));
        }
        f.advance(1_000);
        f.flush();
        let mid = f.mgr.holds_sizes_for_tests();
        most = most.max(mid.0);
        assert_eq!(mid.0, n, "round {round}: a row a doc while held");
        for (d, c) in conns {
            d.leave(c);
        }
        // past every editor window and lease
        f.advance(f.mgr.config().editor_window_ms + f.mgr.config().claim_max_ms);
        f.flush();
        assert_eq!(
            f.mgr.holds_sizes_for_tests(),
            base,
            "round {round}: the index grew with time"
        );
    }
    println!("HOLDS-FLAT-SOAK rounds={rounds} docs={n} most_rows={most}");
}

#[test]
fn holds_coalesce_soak() {
    let rounds = env("K2MB_HOLDS_SOAK_ROUNDS", 20);
    let n = env("K2MB_HOLDS_SOAK_DOCS", 120).min(200);
    let f = fx("coalesce-soak");
    let docs: Vec<Doc> = (0..n).map(|i| f.text("ws", &format!("d{i}.md"))).collect();
    let conns: Vec<ConnId> = docs
        .iter()
        .map(|d| d.join(agent("a"), Stay::Held))
        .collect();
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    f.flush();
    drain(&rx);
    let mut total = 0;
    for round in 0..rounds {
        for (d, c) in docs.iter().zip(&conns) {
            for k in 0..20 {
                d.set_doing(*c, Some(&format!("round {round} call {k}")))
                    .unwrap();
            }
        }
        f.advance(1_000);
        f.flush();
        let mut per_row: HashMap<String, usize> = HashMap::new();
        let evs = drain(&rx);
        assert!(
            !evs.iter().any(|e| matches!(e, HoldsEvent::Snapshot { .. })),
            "round {round}: the subscriber fell behind"
        );
        for e in &evs {
            if let HoldsEvent::Changed { key, .. } = e {
                *per_row.entry(key.path.clone()).or_default() += 1;
            }
        }
        assert_eq!(per_row.len(), n, "round {round}: every row changed");
        assert!(
            per_row.values().all(|c| *c == 1),
            "round {round}: more than one change a row in a flush"
        );
        total += evs.len();
    }
    assert_eq!(f.mgr.holds_sizes_for_tests().0, n, "the rows");
    println!("HOLDS-COALESCE-SOAK rounds={rounds} docs={n} calls_per_row=20 events={total}");
}
