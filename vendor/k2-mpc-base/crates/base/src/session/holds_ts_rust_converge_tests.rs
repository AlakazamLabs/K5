//! `holds_ts_rust_converge` (the agents-working contract r1, 6.3): one recorded stream of the
//! holds index's events, from a real manager (opens, a helper's doing line, an edit and its
//! window running out, a lease, a rename, a leave, a close, an end of an agent and its helper),
//! filtered as a host subscribes (agents only). Folded by the Rust fold (`holds_test_kit::Table`)
//! it is the index's own snapshot; the client folds the same stream with `applyHolds`
//! (`client/test/holds.test.ts`) and must reach the same table. Both read one golden file,
//! `client/test/golden/holds-stream.json`, written from here (`MPC_BLESS=1` writes it;
//! otherwise it must match).
//!
//! Plant (client side): `holds-ts-ended-drops-one` (`applyHolds` leaves one ended row behind).

use std::path::PathBuf;

use super::holds_test_kit::*;
use super::*;
use crate::errors::Value;

fn golden() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../client/test/golden/holds-stream.json")
}

#[test]
fn holds_ts_rust_converge() {
    let f = fx_with("converge", |c| c.editor_window_ms = 10_000);
    let rx = f
        .mgr
        .subscribe_holds(HoldsFilter::all().kind(ParticipantKind::Agent));
    let plan = f.text("ws", "plan.md");
    let list = f.grid("ws", "list.csv");
    let deck = f.blob("ws", "deck.pdf");
    let other = f.text("atlas", "x.md");
    let mut events = Vec::new();
    let mut step = |f: &Fx, ms: u64| {
        f.advance(ms);
        f.flush();
        events.extend(drain(&rx));
    };
    step(&f, 0);
    // an agent and its helper hold docs; a person's row isn't the subscriber's
    let quill = plan.join(agent("quill"), Stay::Held);
    let side = list.join(helper("quill-side", "quill"), Stay::Held);
    list.set_doing(side, Some("checking the totals")).unwrap();
    plan.join(person("alice"), Stay::Held);
    step(&f, 1_000);
    // an edit, then its window runs out
    plan.edit(quill, 1);
    step(&f, 1_000);
    step(&f, 10_000);
    // a lease on a tier-0 doc
    let dq = deck.join(agent("quill"), Stay::Held);
    deck.edit(dq, 0);
    step(&f, 1_000);
    // a rename
    f.mgr
        .rekey(&key("ws", "plan.md"), key("ws", "plan-2.md"))
        .unwrap();
    step(&f, 1_000);
    // another agent comes and goes
    let h = list.join(agent("harbor"), Stay::Held);
    step(&f, 1_000);
    list.leave(h);
    step(&f, 1_000);
    // a core switched off closes the tier-0 doc
    f.mgr
        .close_where("core_off", |k, _| k.path == "deck.pdf")
        .unwrap();
    step(&f, 1_000);
    // one more agent stays; then the first one's session ends, its helper with it
    let a = other.join(agent("atlas"), Stay::Held);
    other.set_doing(a, Some("reading")).unwrap();
    step(&f, 1_000);
    f.mgr.end_participant("quill", LeaveReason::Ended);
    step(&f, 1_000);

    // the Rust fold of the stream is the index's own snapshot
    let mut table = Table::default();
    for e in &events {
        table.apply(e);
    }
    let snap = f
        .mgr
        .holds(&HoldsFilter::all().kind(ParticipantKind::Agent));
    assert_eq!(
        table.sorted(),
        snap.rows,
        "the fold of the stream isn't the index"
    );
    assert_eq!(table.seq, snap.seq, "the fold's number");
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| match e {
            HoldsEvent::Snapshot { .. } => "snapshot",
            HoldsEvent::Opened { .. } => "opened",
            HoldsEvent::Changed { .. } => "changed",
            HoldsEvent::Left { .. } => "left",
            HoldsEvent::Ended { .. } => "ended",
            HoldsEvent::Moved { .. } => "moved",
            HoldsEvent::Closed { .. } => "closed",
        })
        .collect();
    for k in [
        "snapshot", "opened", "changed", "left", "ended", "moved", "closed",
    ] {
        assert!(kinds.contains(&k), "the stream has no {k}: {kinds:?}");
    }

    // the golden both sides read
    let doc = Value::obj([
        (
            "events",
            Value::List(events.iter().map(HoldsEvent::to_json).collect()),
        ),
        (
            "table",
            Value::obj([
                ("seq", Value::from(snap.seq)),
                (
                    "rows",
                    Value::List(snap.rows.iter().map(HoldRow::to_json).collect()),
                ),
            ]),
        ),
    ]);
    let got = format!("{}\n", doc.to_json_pretty());
    let path = golden();
    if std::env::var_os("MPC_BLESS").is_some() {
        std::fs::write(&path, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        want,
        got,
        "{} differs from the stream the kit makes now (MPC_BLESS=1 writes it)",
        path.display()
    );
    println!(
        "HOLDS-CONVERGE events={} rows={}",
        events.len(),
        snap.rows.len()
    );
}
