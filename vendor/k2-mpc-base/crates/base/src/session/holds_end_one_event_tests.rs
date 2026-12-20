//! `holds_end_one_event` (the agents-working contract r1, 6.3): `end_participant` on an agent
//! with two helpers (`part_of`), across 40 docs of every tier, makes exactly one `Ended` on the
//! holds feed, listing the three pids and each one's docs, after every earlier event about
//! them, and no `Left` for any of them. Another agent is untouched. Each doc's roster still gets
//! its own leave, `ended`.
//!
//! Plant: `holds-end-per-doc` (a leave per doc instead of one end).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_end_one_event() {
    let f = fx("end-one");
    let docs: Vec<Doc> = (0..40).map(|i| f.mixed("ws", i)).collect();
    let eyes: Vec<ConnId> = docs
        .iter()
        .map(|d| d.join(person("obs"), Stay::Held))
        .collect();
    for (i, d) in docs.iter().enumerate() {
        d.join(agent("a"), Stay::Held);
        d.join(helper(if i < 20 { "h1" } else { "h2" }, "a"), Stay::Held);
        if i % 4 == 0 {
            d.join(agent("z"), Stay::Held);
        }
    }
    let rosters: Vec<std::sync::mpsc::Receiver<RosterEvent>> = docs
        .iter()
        .zip(&eyes)
        .filter_map(|(d, e)| match d {
            Doc::Text(s) | Doc::Grid(s) => Some(s.subscribe_roster(*e).unwrap()),
            Doc::Blob(_) => None,
        })
        .collect();
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    let before = drain(&rx);
    assert!(matches!(before.as_slice(), [HoldsEvent::Snapshot { .. }]));
    // something pending about a helper: it must come before the end
    let _ = docs[0].set_doing(
        docs[0].join(helper("h1", "a"), Stay::Held),
        Some("about to end"),
    );
    let out = f.mgr.end_participant("a", LeaveReason::Ended);
    // the rosters deliver at their interval
    f.advance(f.mgr.config().roster_interval_ms);
    f.flush();
    let evs = drain(&rx);
    let ended: Vec<&HoldsEvent> = evs
        .iter()
        .filter(|e| matches!(e, HoldsEvent::Ended { .. }))
        .collect();
    assert_eq!(ended.len(), 1, "not exactly one end: {evs:?}");
    let ours = |p: &str| ["a", "h1", "h2"].contains(&p);
    assert!(
        !evs.iter()
            .any(|e| matches!(e, HoldsEvent::Left { pid, .. } if ours(pid))),
        "a leave on the holds feed for an ended pid"
    );
    let HoldsEvent::Ended {
        seq,
        pid,
        reason,
        ended,
    } = ended[0]
    else {
        unreachable!("filtered above")
    };
    assert_eq!((pid.as_str(), *reason), ("a", LeaveReason::Ended));
    assert_eq!(out.seq, Some(*seq), "the call's answer names the event");
    assert_eq!(
        &out.ended, ended,
        "the call's answer lists what the event lists"
    );
    let listed: Vec<(&str, usize)> = ended
        .iter()
        .map(|e| (e.pid.as_str(), e.keys.len()))
        .collect();
    assert_eq!(
        listed,
        [("a", 40), ("h1", 20), ("h2", 20)],
        "the end's pids and docs"
    );
    // everything about them before it came first
    let at = evs.iter().position(|e| e.seq() == *seq).unwrap();
    assert!(
        evs[..at].iter().any(|e| matches!(e,
            HoldsEvent::Changed { pid, .. } | HoldsEvent::Opened { row: HoldRow { pid, .. }, .. }
            if pid == "h1")),
        "the helper's pending change didn't come before the end: {evs:?}"
    );
    assert!(
        evs[at + 1..].iter().all(|e| match e {
            HoldsEvent::Changed { pid, .. } | HoldsEvent::Left { pid, .. } => !ours(pid),
            HoldsEvent::Opened { row, .. } => !ours(&row.pid),
            _ => true,
        }),
        "an event about an ended pid after the end"
    );
    // the other agent is untouched, and every roster said `ended`
    assert_eq!(f.rows_of("z").len(), 10, "the other agent's rows");
    for r in &rosters {
        let left: Vec<LeaveReason> = std::iter::from_fn(|| r.try_recv().ok())
            .filter_map(|e| match e {
                RosterEvent::Left { who, reason } if ours(&who.to_string()) => Some(reason),
                _ => None,
            })
            .collect();
        assert!(
            !left.is_empty() && left.iter().all(|r| *r == LeaveReason::Ended),
            "a roster's leaves: {left:?}"
        );
    }
    println!(
        "HOLDS-END-ONE ended={} docs=40 events_after={}",
        ended.len(),
        evs.len() - at - 1
    );
}
