//! The undo history at the size it holds (v0.24). Each kept batch is trimmed to what it holds,
//! and [`Config::undo_max_bytes`] bounds the bytes the steps' regions hold (capacities and slots),
//! not the texts' lengths alone; over it the oldest steps let their regions go (U6, v1.19).
//!
//! Plant (`MPC_BETA_PLANT`): `undo-batch-unshrunk` (a batch kept as built) fails
//! `a_kept_batch_holds_only_what_it_needs` at its slot assert.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::*;
use crate::store::{DocKey, DocStore};

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        1_000_000
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);

/// A session on a doc with no file, and one person in it.
fn open(tag: &str, c: Config) -> (std::path::PathBuf, SessionManager, Arc<Session>, ConnId) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-undo-budget-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let mgr = SessionManager::new(store, Arc::new(H), c);
    let k = DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    };
    let seed: String = (0..20)
        .map(|i| format!("line{i:02} {}\n", "x".repeat(100)))
        .collect();
    let s = mgr.open(Arc::new(MD), &k, Some(seed.as_bytes())).unwrap();
    let c = s
        .join(
            Participant::new("ann", "Ann", "#123456", ParticipantKind::Person, "tab"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    (dir, mgr, s, c)
}

fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        // every edit its own batch
        undo_group_idle_ms: 0,
        ..Config::default()
    }
}

/// Edit `i`: line `2i`'s word capitalised, the same size every time, with an untouched line
/// between any two edits (no edit carries another's region).
fn add(s: &Session, c: ConnId, i: u64) {
    let (from, to) = (format!("line{:02}", 2 * i), format!("LINE{:02}", 2 * i));
    s.edit_with(c, TextFilePack::ROOT, |t| {
        Ok::<_, ()>(t.replacen(&from, &to, 1))
    })
    .unwrap()
    .expect("the edit changes the text");
}

/// Every kept batch holds its regions exactly (no spare slots: a list built by pushes keeps
/// four for one), and its texts and hunk lists at their lengths.
#[test]
fn a_kept_batch_holds_only_what_it_needs() {
    let (dir, mgr, s, c) = open("slots", config());
    for i in 0..5 {
        add(&s, c, i);
    }
    let slots = s.undo_slots_for_tests("ann").unwrap();
    assert_eq!(slots.len(), 5, "control: five batches kept");
    for (k, (regions, cap, _, trimmed)) in slots.iter().enumerate() {
        assert_eq!(
            (regions, cap),
            (&1, &1),
            "row: batch {k} holds its one region in one slot"
        );
        assert!(trimmed, "row: batch {k}'s texts and hunk lists are trimmed");
    }
    mgr.release().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The budget bounds the regions held and every step's fixed part (U6, v1.19): the history's count
/// of regions is the sum of what its steps' regions hold (each at least its region's slot and its
/// texts' capacities); with the budget at the eight steps' fixed parts and four and a half steps'
/// regions, the four newest hold their regions and the oldest let theirs go, and every step stays:
/// undoing all of them gives the text before the first edit. (Before v1.19 the oldest steps were
/// dropped for bytes: that undo stopped at the fifth edit.)
#[test]
fn the_undo_budget_bounds_the_regions_held_and_drops_no_step() {
    // one step's bytes, from a probe with no byte bound
    let (dir, mgr, s, c) = open("probe", config());
    add(&s, c, 0);
    add(&s, c, 1);
    let one = s.undo_slots_for_tests("ann").unwrap()[1].2;
    assert_eq!(
        s.undo_bytes_for_tests("ann").unwrap(),
        s.undo_slots_for_tests("ann")
            .unwrap()
            .iter()
            .map(|b| b.2)
            .sum::<usize>(),
        "row: the history counts its steps' regions' bytes"
    );
    assert!(
        one > std::mem::size_of::<super::undo::Region>(),
        "row: a step counts its region's slot and what it holds: {one}"
    );
    mgr.release().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    // the bound at four and a half steps' regions, beside each step's fixed part (its slot: no
    // person it was made for, no typing group)
    let fixed = 8 * std::mem::size_of::<super::undo::Batch>();
    let bound = fixed + one * 9 / 2;
    let (dir, mgr, s, c) = open(
        "bound",
        Config {
            undo_max_bytes: bound,
            ..config()
        },
    );
    let mut after = vec![s.read(c).unwrap().text_by_root[0].1.clone()];
    for i in 0..8 {
        add(&s, c, i);
        after.push(s.read(c).unwrap().text_by_root[0].1.clone());
    }
    let held = s.undo_bytes_for_tests("ann").unwrap();
    assert!(
        held + fixed <= bound,
        "row: the history holds at most the bound: {held} and {fixed}"
    );
    let slots = s.undo_slots_for_tests("ann").unwrap();
    assert_eq!(slots.len(), 8, "row: every step stays on the stack");
    let holding: Vec<bool> = slots.iter().map(|b| b.0 > 0).collect();
    assert_eq!(
        holding,
        [false, false, false, false, true, true, true, true],
        "row: the oldest steps let their regions go first, the four newest hold theirs"
    );
    match s.undo(c, 100).unwrap() {
        UndoOutcome::Applied { steps, .. } => assert_eq!(steps, 8, "row: every step undone"),
        o => panic!("row: the steps undo: {o:?}"),
    }
    assert_eq!(
        s.read(c).unwrap().text_by_root[0].1,
        after[0],
        "row: undoing every step leaves the text before the first edit"
    );
    mgr.release().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
