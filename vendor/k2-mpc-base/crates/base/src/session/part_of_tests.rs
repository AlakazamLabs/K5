//! `Participant::part_of` (the agents-working contract r1, 6.1 item 2): the agent a helper works
//! for, host-stamped and checked as `on_behalf_of` is (not empty, not reserved, not itself), on
//! the roster's participant and its `Joined` event, on the holds row, and never shown to an App
//! viewer as a pid (its handle instead).

use super::holds_test_kit::*;
use super::*;

#[test]
fn part_of_is_checked_carried_and_lensed() {
    let f = fx("part-of");
    let d = f.text("ws", "plan.md");
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    for bad in ["", "kit:import", "side"] {
        let r = s.join(helper("side", bad), Stay::Held).map(|j| j.conn);
        assert!(
            matches!(&r, Err(SessionError::BadParticipant(m)) if m.contains("part_of")),
            "part_of {bad:?}: {r:?}"
        );
    }
    let p = d.join(person("p"), Stay::Held);
    let roster = s.subscribe_roster(p).unwrap();
    let _ = std::iter::from_fn(|| roster.try_recv().ok()).count();
    let _side = d.join(helper("side", "quill"), Stay::Held);
    f.advance(f.mgr.config().roster_interval_ms);
    f.flush();
    let joined = std::iter::from_fn(|| roster.try_recv().ok()).find_map(|e| match e {
        RosterEvent::Joined { participant, .. } if participant.pid == "side" => Some(participant),
        _ => None,
    });
    assert_eq!(
        joined.and_then(|p| p.part_of).as_deref(),
        Some("quill"),
        "the Joined event's part_of"
    );
    let e = d
        .roster(p)
        .into_iter()
        .find(|e| e.participant.pid == "side")
        .expect("on the roster");
    assert_eq!(e.participant.part_of.as_deref(), Some("quill"));
    assert_eq!(
        f.rows_of("side")[0].part_of.as_deref(),
        Some("quill"),
        "the row's part_of"
    );
    // an App viewer sees handles, never pids
    let app = Participant::new("guest-1", "Guest", "#000000", ParticipantKind::App, "app");
    let g = d.join(app, Stay::Held);
    // the agent it is part of is in the doc too, so the viewer has a handle for it
    d.join(agent("quill"), Stay::Held);
    let seen = d
        .roster(g)
        .into_iter()
        .find(|e| e.participant.part_of.is_some())
        .expect("the helper, lensed");
    let lensed = seen.participant.part_of.unwrap();
    assert_ne!(lensed, "quill", "an App viewer saw a pid in part_of");
    println!("HOLDS-PART-OF checked=3 lensed={lensed}");
}
