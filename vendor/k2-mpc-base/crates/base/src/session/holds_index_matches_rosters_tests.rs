//! `holds_index_matches_rosters` (the agents-working contract r1, 6.3): random joins, leaves,
//! edits, claims and doing lines over 50 text, keyed and tier-0 docs, watchers among them. After
//! every round the index equals the fold of every doc's presence (watchers included), a
//! subscriber's table equals the index, and every row agrees with its doc's roster: a roster row
//! exactly when not watching, editing exactly when the roster says editor.
//!
//! Plant: `holds-skip-blob-docs` (the tier-0 docs are never in the index).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_index_matches_rosters() {
    let f = fx_with("match", |c| c.participants_max = 4);
    let obs = person("obs");
    let docs: Vec<Doc> = (0..50).map(|i| f.mixed("ws", i)).collect();
    // an observer in every doc first (never a watcher), to read each roster
    let eyes: Vec<ConnId> = docs
        .iter()
        .map(|d| d.join(obs.clone(), Stay::Held))
        .collect();
    let pids = ["a1", "a2", "a3", "h1", "p1"];
    let who = |pid: &str| match pid {
        p if p.starts_with('h') => helper(p, "a1"),
        p if p.starts_with('p') => person(p),
        p => agent(p),
    };
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    let mut table = Table::default();
    let mut conns: Vec<(usize, ConnId)> = Vec::new();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut blob_rows, mut watcher_rows, mut grid_editing) = (0, 0, 0);
    for round in 0..40usize {
        for _ in 0..25 {
            let pick = |rng: &mut Rng, conns: &[(usize, ConnId)]| conns[rng.below(conns.len())];
            match rng.below(6) {
                0 | 1 => {
                    let d = rng.below(docs.len());
                    let stay = if rng.below(2) == 0 {
                        Stay::Held
                    } else {
                        Stay::UntilIdle
                    };
                    let c = docs[d].join(who(pids[rng.below(pids.len())]), stay);
                    conns.push((d, c));
                }
                2 if !conns.is_empty() => {
                    let (d, c) = conns.swap_remove(rng.below(conns.len()));
                    docs[d].leave(c);
                }
                3 if !conns.is_empty() => {
                    let (d, c) = pick(&mut rng, &conns);
                    docs[d].edit(c, round);
                }
                4 if !conns.is_empty() => {
                    let (d, c) = pick(&mut rng, &conns);
                    docs[d].claim(c);
                }
                5 if !conns.is_empty() => {
                    let (d, c) = pick(&mut rng, &conns);
                    let _ = docs[d].set_doing(c, Some(&format!("round {round}")));
                }
                _ => {}
            }
        }
        f.advance(rng.below(40_000) as u64);
        if round % 5 == 4 {
            f.mgr.expire_idle().unwrap();
        }
        f.flush();
        for e in drain(&rx) {
            table.apply(&e);
        }
        let index = f.rows();
        let fold = f.mgr.holds_fold_for_tests();
        assert_eq!(
            sans_all(&index),
            sans_all(&fold),
            "round {round}: the index differs from the fold of every doc's presence"
        );
        for (i, x) in index.iter().zip(&fold) {
            assert!(
                x.last_active_ms.saturating_sub(i.last_active_ms) < f.mgr.config().activity_step_ms,
                "round {round}: {}'s latest call lags past the step: {} vs {}",
                i.pid,
                i.last_active_ms,
                x.last_active_ms
            );
        }
        assert_eq!(
            table.sorted(),
            index,
            "round {round}: a subscriber's table differs from the index"
        );
        for (d, eye) in docs.iter().zip(&eyes) {
            let roster = d.roster(*eye);
            let k = d.key();
            for r in index.iter().filter(|r| r.key == k) {
                assert_eq!(r.tier, d.tier(), "round {round}: {} in {k:?}: tier", r.pid);
                let entry = roster.iter().find(|e| e.participant.pid == r.pid);
                match entry {
                    None => assert!(
                        r.watcher,
                        "round {round}: {} has a row in {k:?} but no roster row, not watching",
                        r.pid
                    ),
                    Some(e) => {
                        assert!(
                            !r.watcher,
                            "round {round}: a watcher {} on the roster",
                            r.pid
                        );
                        assert_eq!(
                            r.mode == HoldMode::Editing,
                            e.role == Role::Editor,
                            "round {round}: {} in {k:?}: the row says {:?}, the roster {:?}",
                            r.pid,
                            r.mode,
                            e.role
                        );
                        assert_eq!(r.since_ms, e.since_ms, "round {round}: {}: since", r.pid);
                    }
                }
                blob_rows += usize::from(r.tier == HoldTier::Blob);
                watcher_rows += usize::from(r.watcher);
                grid_editing +=
                    usize::from(r.tier == HoldTier::Keyed && r.mode == HoldMode::Editing);
            }
        }
    }
    // the rounds formed what they check
    // a grid doc reached editing through its own edit (`cell set`), as text and tier 0 do
    assert!(grid_editing > 0, "no grid row ever edited");
    assert!(
        blob_rows > 0 && watcher_rows > 0,
        "no tier-0 rows ({blob_rows}) or watchers ({watcher_rows})"
    );
    println!(
        "HOLDS-MATCH rounds=40 docs=50 blob_rows={blob_rows} watcher_rows={watcher_rows} \
         grid_editing={grid_editing}"
    );
}
