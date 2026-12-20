//! A doc a call holds never stops the holds index (v0.29.1). A flush tries each marked doc and
//! leaves a held one's rows for the next flush, counted (`HoldsCounts::held_waiting`,
//! `held_skips`): its rows lag by the hold, and are never lost. An end of an agent may wait
//! for a held doc (it is a call), but never holds the index while it waits, so a flush, and
//! another doc's change, go on; the end completes once the doc is free, as its one `Ended`.
//!
//! Plants: `holds-flush-waits` (a flush waits for the held doc), `holds-end-locks-first` (the
//! end holds the index while it waits).

use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use super::holds_test_kit::*;
use super::*;

/// How long the call holds the doc; a read answers in a small part of it.
const HOLD: Duration = Duration::from_millis(1500);
const QUICK: Duration = Duration::from_millis(500);

/// Hold `s`'s lock in a scoped thread for [`HOLD`], from when this returns.
fn hold<'scope>(scope: &'scope std::thread::Scope<'scope, '_>, s: Arc<Session>) {
    let there = Arc::new(Barrier::new(2));
    let here = there.clone();
    scope.spawn(move || {
        let g = s
            .ask_hold()
            .until(Instant::now() + Duration::from_secs(5))
            .unwrap();
        assert!(g.is_some(), "control: the doc was free");
        here.wait();
        std::thread::sleep(HOLD);
        drop(g);
    });
    there.wait();
}

#[test]
fn a_held_doc_never_stops_a_flush() {
    let f = fx("held-flush");
    let d = f.text("ws", "plan.md");
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let a = d.join(agent("a"), Stay::Held);
    f.flush();
    // a change marked, then the doc held before any flush reads it
    d.set_doing(a, Some("before the hold")).unwrap();
    // the premise, from the doc's own presence (whatever the index holds): a is there
    assert_eq!(f.mgr.holds_fold_for_tests().len(), 1, "a joined the doc");
    let all = HoldsFilter::all();
    std::thread::scope(|scope| {
        hold(scope, s.clone());
        let started = Instant::now();
        let rows = f.mgr.holds(&all).rows;
        let took = started.elapsed();
        assert!(
            took < QUICK,
            "the flush answered without waiting for the held doc: {took:?}"
        );
        let doing = rows
            .iter()
            .find(|r| r.pid == "a")
            .and_then(|r| r.doing.clone());
        assert_eq!(doing, None, "the held doc's row lags by the hold");
        let c = f.mgr.holds_counts(&all);
        assert_eq!(c.held_waiting, 1, "the held doc is counted: {c:?}");
        assert!(
            c.held_skips >= 2,
            "each flush that found it held is counted: {c:?}"
        );
    });
    // the hold over, the next flush brings the row: late, never lost
    let rows = f.mgr.holds(&all).rows;
    assert_eq!(
        rows[0].doing.as_deref(),
        Some("before the hold"),
        "the row came after the hold"
    );
    let c = f.mgr.holds_counts(&all);
    assert_eq!(
        c.held_waiting, 0,
        "nothing waits once the doc is free: {c:?}"
    );
    println!(
        "HOLDS-HELD-FLUSH hold_ms={} skips={}",
        HOLD.as_millis(),
        c.held_skips
    );
}

#[test]
fn an_end_waiting_on_a_held_doc_never_stops_a_flush() {
    let f = fx("held-end");
    let a_doc = f.text("ws", "a.md");
    let b_doc = f.text("ws", "b.md");
    let c_doc = f.text("ws", "c.md");
    let Doc::Text(held) = &a_doc else {
        unreachable!("a text doc")
    };
    a_doc.join(agent("a"), Stay::Held);
    let hc = a_doc.join(helper("h", "a"), Stay::Held);
    b_doc.join(agent("a"), Stay::Held);
    let p = c_doc.join(person("p"), Stay::Held);
    let all = HoldsFilter::all();
    let rx = f.mgr.subscribe_holds(all.clone());
    drain(&rx);
    // a change of the helper's, still pending when the doc is held and the end begins
    a_doc.set_doing(hc, Some("before the end")).unwrap();
    let out = std::thread::scope(|scope| {
        hold(scope, held.clone());
        let ender = scope.spawn(|| f.mgr.end_participant("a", LeaveReason::Ended));
        // the end is under way, waiting for the held doc
        std::thread::sleep(Duration::from_millis(100));
        // another doc's change, and a flush, go on meanwhile
        c_doc.set_doing(p, Some("still working")).unwrap();
        let started = Instant::now();
        let rows = f.mgr.holds(&all).rows;
        let took = started.elapsed();
        assert!(
            took < QUICK,
            "a flush during the end answered without waiting: {took:?}"
        );
        let p_doing = rows
            .iter()
            .find(|r| r.pid == "p")
            .and_then(|r| r.doing.as_deref());
        assert_eq!(p_doing, Some("still working"), "the other doc's change");
        ender.join().expect("the end")
    });
    // the end completed once the doc was free: one Ended, no leave for an ended pid
    let evs = drain(&rx);
    let ended: Vec<&HoldsEvent> = evs
        .iter()
        .filter(|e| matches!(e, HoldsEvent::Ended { .. }))
        .collect();
    assert_eq!(ended.len(), 1, "not exactly one end: {evs:?}");
    // the helper's change made before the end arrives, before the Ended, though its doc was
    // held when the end began
    let at = evs
        .iter()
        .position(|e| matches!(e, HoldsEvent::Ended { .. }))
        .expect("the end");
    let before = evs[..at].iter().any(|e| {
        matches!(e, HoldsEvent::Changed { pid, patch, .. }
            if pid == "h" && patch.doing == Some(Some("before the end".to_owned())))
    });
    assert!(
        before,
        "the helper's pending change didn't come before the end: {evs:?}"
    );
    assert!(
        !evs.iter()
            .any(|e| matches!(e, HoldsEvent::Left { pid, .. } if pid == "a" || pid == "h")),
        "a leave for an ended pid: {evs:?}"
    );
    let listed: Vec<(&str, usize)> = out
        .ended
        .iter()
        .map(|e| (e.pid.as_str(), e.keys.len()))
        .collect();
    assert_eq!(listed, [("a", 2), ("h", 1)], "the end's pids and docs");
    assert!(
        !f.rows().iter().any(|r| r.pid == "a" || r.pid == "h"),
        "rows outlived their agent"
    );
    println!("HOLDS-HELD-END ended={listed:?}");
}
