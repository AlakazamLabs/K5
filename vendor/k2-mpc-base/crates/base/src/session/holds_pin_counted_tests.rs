//! `holds_pin_counted` (the agents-working contract r1, 3.3): a held doc never unloads, so the
//! loaded docs holds pin are counted, never capped: `holds_counts` gives the rows by mode, held
//! and watching, the docs with rows, and the docs a hold pins, and they go back to 0 when the
//! holds let go. An agent holding many docs is a fact the counts show whole.

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_pin_counted() {
    let f = fx("pin");
    let docs: Vec<Doc> = (0..12).map(|i| f.mixed("ws", i)).collect();
    let mut conns = Vec::new();
    for (i, d) in docs.iter().enumerate() {
        // held in 8 docs, one-shot in 4
        let stay = if i < 8 { Stay::Held } else { Stay::UntilIdle };
        conns.push((d, d.join(agent("quill"), stay)));
    }
    let only = HoldsFilter::all().kind(ParticipantKind::Agent);
    let c = f.mgr.holds_counts(&only);
    assert_eq!(
        (c.rows, c.docs, c.held, c.pinned_docs),
        (12, 12, 8, 8),
        "{c:?}"
    );
    assert_eq!(c.viewing, 12, "{c:?}");
    // the one-shot rows idle out; the held ones stay, and pin their docs
    f.advance(
        f.mgr
            .config()
            .idle_unload_ms
            .max(f.mgr.config().idle_leave_ms)
            + 1,
    );
    f.mgr.expire_idle().unwrap();
    f.mgr.unload_idle().unwrap();
    let c = f.mgr.holds_counts(&only);
    assert_eq!(
        (c.rows, c.pinned_docs),
        (8, 8),
        "after the one-shot rows idled out: {c:?}"
    );
    for (d, c) in conns.into_iter().take(8) {
        d.leave(c);
    }
    let c = f.mgr.holds_counts(&only);
    assert_eq!(
        c,
        HoldsCounts::default(),
        "the counts after every hold let go"
    );
    println!("HOLDS-PIN docs=12 held=8");
}
