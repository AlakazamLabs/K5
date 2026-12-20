//! `holds_closed_and_moved` (the agents-working contract r1, 6.3): a doc renamed (`rekey`) makes
//! one `Moved {from, to}` and its rows are at the new key, none at the old; a doc the host closes
//! (`close_where`: a core switched off) makes one `Closed` with the host's reason, and every row
//! of it goes. A tier-0 doc does the same.
//!
//! Plant: `holds-rekey-no-move` (the index isn't told of the rename).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_closed_and_moved() {
    let f = fx("moved");
    let docs = [
        f.text("ws", "a.md"),
        f.text("ws", "b.md"),
        f.blob("ws", "c.pdf"),
        f.blob("ws", "d.pdf"),
    ];
    for d in &docs {
        d.join(agent("a"), Stay::Held);
        d.join(person("p"), Stay::Held);
    }
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    drain(&rx);
    for (from, to) in [("a.md", "a-2.md"), ("c.pdf", "c-2.pdf")] {
        f.mgr.rekey(&key("ws", from), key("ws", to)).unwrap();
        f.flush();
        let evs = drain(&rx);
        assert_eq!(
            evs,
            [HoldsEvent::Moved {
                seq: evs.first().map_or(0, HoldsEvent::seq),
                from: key("ws", from),
                to: key("ws", to),
            }],
            "the rename's events"
        );
        let rows = f.rows();
        assert!(
            !rows.iter().any(|r| r.key.path == from),
            "a row at the old key"
        );
        assert_eq!(
            rows.iter().filter(|r| r.key.path == to).count(),
            2,
            "the rows at the new key"
        );
    }
    let closed = f
        .mgr
        .close_where("core_off", |k, _| k.path == "b.md" || k.path == "d.pdf")
        .unwrap();
    assert_eq!(closed.len(), 2);
    f.flush();
    let evs = drain(&rx);
    let mut got: Vec<(String, String)> = evs
        .iter()
        .map(|e| match e {
            HoldsEvent::Closed { key, reason, .. } => (key.path.clone(), reason.clone()),
            other => panic!("a close made {other:?}"),
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("b.md".to_owned(), "core_off".to_owned()),
            ("d.pdf".to_owned(), "core_off".to_owned())
        ],
        "one close per doc, with the host's reason"
    );
    let rows = f.rows();
    assert!(
        !rows
            .iter()
            .any(|r| r.key.path == "b.md" || r.key.path == "d.pdf"),
        "rows of a closed doc"
    );
    assert_eq!(rows.len(), 4, "the open docs' rows");
    println!(
        "HOLDS-CLOSED-MOVED moved=2 closed=2 rows_left={}",
        rows.len()
    );
}
