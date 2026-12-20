//! `holds_flush_cost` (the agents-working contract r1, 6.3; an operation count, never a time):
//! with 1,000 rows in the index and 3 of them touched, a flush reads 3 rows, plus the
//! expiries due (none here: nobody edits). The flush costs the rows changed, never every row.
//!
//! Plant: `holds-scan-all` (the flush reads every row of every doc).

use super::holds_test_kit::*;
use super::*;

#[test]
fn holds_flush_cost() {
    let f = fx("cost");
    let docs: Vec<Doc> = (0..100)
        .map(|i| f.text("ws", &format!("d{i}.md")))
        .collect();
    let mut conns = Vec::new();
    for d in &docs {
        for a in 0..10 {
            conns.push((d.clone(), d.join(agent(&format!("a{a}")), Stay::Held)));
        }
    }
    f.flush();
    // the premise, from the docs' own presence (whatever the index holds)
    assert_eq!(f.mgr.holds_fold_for_tests().len(), 1_000, "the rows");
    let before = f.mgr.holds_looked_for_tests();
    for (d, c) in conns.iter().step_by(333).take(3) {
        d.touch(*c);
    }
    f.flush();
    let looked = f.mgr.holds_looked_for_tests() - before;
    assert!(
        looked <= 3,
        "a flush after 3 rows were touched read {looked} rows of 1,000"
    );
    assert!(
        looked > 0,
        "the flush read nothing: the touches weren't seen"
    );
    println!("HOLDS-FLUSH-COST rows=1000 touched=3 looked={looked}");
}
