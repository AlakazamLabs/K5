//! `aw_join_parity`'s kit half (the agents-working contract r1, 4.9; the standing parity rule):
//! a person's join of a doc and an agent's make the same change to the holds index, an
//! `Opened` row by the same mode rules, and their doing lines (`set_doing`, a call any
//! participant may make) show the same way, on the roster and on the row, pushed to the doc's
//! roster subscribers as `Doing` events. The kit adds no person action of its own here.

use super::holds_test_kit::*;
use super::*;

#[test]
fn a_persons_join_and_an_agents_make_the_same_index_change() {
    let f = fx("join-parity");
    let d = f.text("ws", "plan.md");
    let Doc::Text(s) = &d else {
        unreachable!("a text doc")
    };
    let rx = f.mgr.subscribe_holds(HoldsFilter::all());
    drain(&rx);
    let eye = d.join(person("obs"), Stay::Held);
    f.flush();
    let roster = s.subscribe_roster(eye).unwrap();
    drain(&rx);
    let mut rows = Vec::new();
    for p in [person("alice"), agent("quill")] {
        let pid = p.pid.clone();
        let c = d.join(p, Stay::Held);
        f.flush();
        let opened: Vec<HoldRow> = drain(&rx)
            .into_iter()
            .filter_map(|e| match e {
                HoldsEvent::Opened { row, .. } if row.pid == pid => Some(row),
                _ => None,
            })
            .collect();
        assert_eq!(opened.len(), 1, "{pid}'s join: one opened row");
        assert_eq!(opened[0].mode, HoldMode::Viewing, "{pid}: a join views");
        s.set_cursor(c, TextFilePack::ROOT, At::Byte(0), At::Byte(0))
            .unwrap();
        d.set_doing(c, Some("reading the plan")).unwrap();
        f.advance(f.mgr.config().roster_interval_ms);
        f.flush();
        let row = f.rows_of(&pid).remove(0);
        assert_eq!(row.mode, HoldMode::Editing, "{pid}: a caret move edits");
        assert_eq!(
            row.doing.as_deref(),
            Some("reading the plan"),
            "{pid}: the row's line"
        );
        let doing: Vec<Option<String>> = std::iter::from_fn(|| roster.try_recv().ok())
            .filter_map(|e| match e {
                RosterEvent::Doing { who, doing, .. } if who.to_string() == pid => Some(doing),
                _ => None,
            })
            .collect();
        assert_eq!(
            doing.last(),
            Some(&Some("reading the plan".to_owned())),
            "{pid}: the roster's Doing events: {doing:?}"
        );
        rows.push(row);
    }
    // the same row but for who it is
    let same = |r: &HoldRow| {
        let mut r = sans_times(r);
        r.since_ms = 0;
        r.pid.clear();
        r.name.clear();
        r.colour.clear();
        r.kind = ParticipantKind::Person;
        r
    };
    assert_eq!(
        same(&rows[0]),
        same(&rows[1]),
        "a person's row and an agent's differ"
    );
    println!("HOLDS-JOIN-PARITY kinds=person,agent");
}
