//! `holds_never_outlive_agent` (the agents-working contract r1, 6.3, Q6): an agent and two
//! helpers hold 30 docs of every tier: some as watchers, some held, some through one-shot
//! editing calls, one helper with two connections in a doc. After `end_participant` on the
//! agent, no row remains for any of them: not in the index, not in a new subscriber's first
//! snapshot, not on any doc's roster, and not in a fold of every doc's presence (which sees
//! watchers, who have no roster row).
//!
//! Plants: `holds-end-skips-helpers` (only the named pid ends), `holds-end-skips-watchers`
//! (watching connections stay).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_never_outlive_agent() {
    let f = fx_with("outlive", |c| c.participants_max = 3);
    let docs: Vec<Doc> = (0..30).map(|i| f.mixed("ws", i)).collect();
    let mut eyes = Vec::new();
    let (mut watching, mut one_shot) = (0, 0);
    let mut edited_tiers = std::collections::HashSet::new();
    let mut refused_first = 0;
    for (i, d) in docs.iter().enumerate() {
        eyes.push(d.join(person("p1"), Stay::Held));
        // every fifth text or keyed doc is full: the agent and its helpers watch there
        let full = i % 5 == 0 && !matches!(d, Doc::Blob(_));
        if full {
            d.join(person("p2"), Stay::Held);
            d.join(person("p3"), Stay::Held);
        }
        // each tier takes each role in turn (docs are text, keyed, tier 0 by i % 3)
        match (i / 3) % 3 {
            // held
            0 => {
                d.join(agent("a"), Stay::Held);
                d.join(helper("h1", "a"), Stay::Held);
            }
            // one-shot calls that edit (no hold)
            1 => {
                let c = d.join_shared(agent("a"), Stay::UntilIdle);
                // on a grid, first the edit an agent mustn't make (no base): refused, and it
                // never marks the agent as editing
                if matches!(d, Doc::Grid(_)) {
                    let refused = d.cell_set_without_base(c);
                    assert_eq!(
                        refused,
                        Some(("MPC-E801", 2)),
                        "an agent's base-less grid edit"
                    );
                    // the refused call marks nobody as editing: in the doc's own presence (the
                    // premise, whatever the index does), and in the index when it has the row
                    let k = d.key();
                    let mine = |r: &&HoldRow| r.pid == "a" && r.key == k;
                    let fold = f.mgr.holds_fold_for_tests();
                    let here = fold.iter().find(mine).expect("a joined the grid");
                    assert_ne!(
                        here.mode,
                        HoldMode::Editing,
                        "a refused grid edit marked the agent as editing"
                    );
                    if let Some(row) = f.rows().iter().find(mine) {
                        assert_ne!(
                            row.mode,
                            HoldMode::Editing,
                            "a refused grid edit marked the agent as editing in the index"
                        );
                    }
                    refused_first += 1;
                }
                if d.edit(c, i) {
                    one_shot += 1;
                    edited_tiers.insert(d.tier());
                }
                let h = d.join_shared(helper("h2", "a"), Stay::UntilIdle);
                d.edit(h, i + 100);
            }
            // a helper with two connections
            _ => {
                d.join(helper("h2", "a"), Stay::Held);
                d.join(helper("h2", "a"), Stay::Held);
                d.join(agent("a"), Stay::UntilIdle);
            }
        }
        if full {
            watching += 1;
        }
    }
    let ours = |p: &str| ["a", "h1", "h2"].contains(&p);
    // the set-up formed what it ends: premises read from the docs' own presence (the fold),
    // whatever the index holds
    let before = f.mgr.holds_fold_for_tests();
    let watchers = before.iter().filter(|r| ours(&r.pid) && r.watcher).count();
    let tiers: std::collections::HashSet<HoldTier> = before
        .iter()
        .filter(|r| ours(&r.pid))
        .map(|r| r.tier)
        .collect();
    assert!(watchers > 0 && watching > 0, "no watcher rows to end");
    assert!(one_shot > 0, "no one-shot edit");
    assert!(refused_first > 0, "no base-less grid edit was tried");
    // a grid doc too, by its own verb (`cell set`), and its row edits
    assert!(
        edited_tiers.contains(&HoldTier::Keyed),
        "no one-shot edit landed on a grid: {edited_tiers:?}"
    );
    let grid_editing = |r: &HoldRow| {
        r.pid == "a" && r.tier == HoldTier::Keyed && !r.held && r.mode == HoldMode::Editing
    };
    assert!(
        before.iter().any(grid_editing),
        "no grid row of a one-shot edit is editing"
    );
    assert_eq!(tiers.len(), 3, "not every tier: {tiers:?}");
    assert!(
        before.iter().any(|r| r.pid == "h2" && r.connections == 2),
        "no helper with two connections"
    );
    // the row's own: the index held them before the end
    let held: Vec<HoldRow> = f.rows().into_iter().filter(|r| ours(&r.pid)).collect();
    let made: Vec<HoldRow> = before.iter().filter(|r| ours(&r.pid)).cloned().collect();
    assert_eq!(
        sans_all(&held),
        sans_all(&made),
        "the index didn't hold them before the end"
    );

    f.mgr.end_participant("a", LeaveReason::Ended);

    let left: Vec<HoldRow> = f.rows().into_iter().filter(|r| ours(&r.pid)).collect();
    assert!(
        left.is_empty(),
        "rows outlived their agent in the index: {left:?}"
    );
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    match rx.try_recv() {
        Ok(HoldsEvent::Snapshot { rows, .. }) => {
            let left: Vec<&HoldRow> = rows.iter().filter(|r| ours(&r.pid)).collect();
            assert!(
                left.is_empty(),
                "rows outlived their agent in a new snapshot: {left:?}"
            );
        }
        other => panic!("a new subscriber's first event: {other:?}"),
    }
    for (d, eye) in docs.iter().zip(&eyes) {
        let on: Vec<String> = d
            .roster(*eye)
            .into_iter()
            .map(|e| e.participant.pid)
            .filter(|p| ours(p))
            .collect();
        assert!(on.is_empty(), "{:?}: still on the roster: {on:?}", d.key());
    }
    let fold: Vec<HoldRow> = f
        .mgr
        .holds_fold_for_tests()
        .into_iter()
        .filter(|r| ours(&r.pid))
        .collect();
    assert!(
        fold.is_empty(),
        "connections outlived their agent: {fold:?}"
    );
    println!(
        "HOLDS-OUTLIVE docs=30 rows_before={} watchers={watchers}",
        before.len()
    );
}
