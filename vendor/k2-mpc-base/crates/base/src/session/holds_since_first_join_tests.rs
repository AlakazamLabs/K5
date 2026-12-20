//! `holds_since_first_join` (the agents-working contract r1, 6.3): a row's `since_ms` is the
//! earliest join among its pid's connections now in the doc. A second connection joining and
//! the first leaving don't move it; nor does a rollback's close of every connection when they
//! come back in time (a rollback is not a leave: the row stays), nor a rename. Only the last
//! connection leaving starts it again. The roster's since is the same.
//!
//! Plant: `holds-since-latest-join` (since is the latest join).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_since_first_join() {
    let f = fx("since");
    let d = f.text("ws", "plan.md");
    let eye = d.join(person("obs"), Stay::Held);
    let since = |f: &Fx| {
        let rows = f.rows_of("a");
        assert_eq!(rows.len(), 1, "one row for a: {rows:?}");
        rows[0].since_ms
    };
    let first = d.join(agent("a"), Stay::Held);
    let t0 = f.now();
    assert_eq!(since(&f), t0, "since is the first join");
    f.advance(5_000);
    let _second = d.join(agent("a"), Stay::Held);
    assert_eq!(since(&f), t0, "a second connection moved since");
    let entry = d
        .roster(eye)
        .into_iter()
        .find(|e| e.participant.pid == "a")
        .expect("a on the roster");
    assert_eq!(entry.since_ms, t0, "the roster's since moved");
    assert_eq!(entry.connections, 2);
    f.advance(5_000);
    d.leave(first);
    assert_eq!(since(&f), t0, "the first connection leaving moved since");

    // a rollback closes every connection; the row waits, and a rejoin in time keeps its since
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    s.close_for_rollback_for_tests();
    f.advance(1_000);
    f.flush();
    assert_eq!(since(&f), t0, "a rollback dropped or moved the row");
    let after: Vec<HoldsEvent> = drain(&rx);
    assert!(
        !after
            .iter()
            .any(|e| matches!(e, HoldsEvent::Left { pid, .. } if pid == "a")),
        "a rollback is not a leave: {after:?}"
    );
    let back = d.join(agent("a"), Stay::Held);
    assert_eq!(since(&f), t0, "a rolled-back rejoin moved since");

    // a rename keeps it
    f.mgr
        .rekey(&key("ws", "plan.md"), key("ws", "plan-2.md"))
        .unwrap();
    let rows = f.rows_of("a");
    assert_eq!(
        rows[0].key,
        key("ws", "plan-2.md"),
        "the row moved with the doc"
    );
    assert_eq!(rows[0].since_ms, t0, "a rename moved since");

    // the last connection leaving starts it again
    d.leave(back);
    f.advance(1_000);
    let _again = d.join(agent("a"), Stay::Held);
    assert_eq!(since(&f), f.now(), "since after the last connection left");
    println!("HOLDS-SINCE first={t0} kept_through=second,first_left,rollback,rename");
}

/// The rollback's wait ends: a pid that doesn't come back within an idle wait leaves the index
/// (`idle`), and a later join starts a new since.
#[test]
fn a_rollback_row_waits_an_idle_wait_at_most() {
    let f = fx("since-wait");
    let d = f.text("ws", "plan.md");
    let _eye = d.join(person("obs"), Stay::Held);
    let _a = d.join(agent("a"), Stay::Held);
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    s.close_for_rollback_for_tests();
    f.flush();
    assert_eq!(f.rows_of("a").len(), 1, "the row waits");
    f.advance(f.mgr.config().idle_leave_ms);
    f.flush();
    assert!(f.rows_of("a").is_empty(), "the wait never ended");
    let left: Vec<HoldsEvent> = drain(&rx)
        .into_iter()
        .filter(|e| matches!(e, HoldsEvent::Left { pid, .. } if pid == "a"))
        .collect();
    assert_eq!(left.len(), 1, "one leave when the wait ends: {left:?}");
    let _b = d.join(agent("a"), Stay::Held);
    assert_eq!(f.rows_of("a")[0].since_ms, f.now(), "a join after the wait");
}
