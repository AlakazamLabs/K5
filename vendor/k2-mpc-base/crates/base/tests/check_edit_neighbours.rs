//! A pack's check that asks where a change's restores and moves leave their elements
//! (`Pack::checks_edit_neighbours`, `View::neighbours`; docs/SESSIONS.md "A pack's check of
//! every live change"), through the session's own paths. The test pack `nb-rows` holds one
//! list, one key a line; its check records, for every restore and move it is asked about, the
//! neighbours its view gives.
//!
//! Each row holds the recorded neighbours to the list's own places: the doc's places and live
//! order before the change (`Session::keyed_state_for_tests`), the change's ops replayed on
//! them one at a time, each restore's and move's live neighbours read after its op; and the
//! replay's end held to the doc's places and live order after the change, so the replay is
//! the engine's.
//!
//! - an undo of a 20-row delete (its restores, last row first);
//! - a redo of an insert (its restore);
//! - a person's moves: one anchored to a deleted row, one of a deleted row, one to the end;
//! - a pack that doesn't ask: its view carries none, and no place is read for it.
//!
//! On the standard engine: a host opens no structured doc on the native engine (`MPC-E162`);
//! the rows of both engines are the kit's lib rows `store::neighbours_engine_tests`.
//!
//! Plant (`KeyedMutant::NeighboursOptInIgnored`: the view carries neighbours, read, for a pack
//! that didn't ask): caught by the last row alone, by name.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use k2_mpc_base::differential::{self, KeyedMutant};
use k2_mpc_base::doc::{Edit, Neutral};
use k2_mpc_base::elem::{Anchor, Key, KeyedRoot, ListOp, Value};
use k2_mpc_base::schema::{Kind, Schema};
use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, Declined, EditOptions, Host, Pack, PackContent, PackError,
    PackRefusal, Participant, ParticipantKind, Rights, Session, SessionManager, Stay, View,
};
use k2_mpc_base::store::{DocKey, DocStore};

const ROWS: &str = "rows";

/// One check: each restore's and move's (edit, op), its key and kind, and the neighbours the
/// view gave (before, after), `None` when it gave none.
type Asked = Vec<((usize, usize), ListOp, Option<(Option<Key>, Option<Key>)>)>;

struct RowsPack {
    asks: AtomicBool,
    seen: Mutex<Vec<(Vec<Edit>, Asked)>>,
}

impl RowsPack {
    fn new(asks: bool) -> Arc<Self> {
        Arc::new(Self {
            asks: AtomicBool::new(asks),
            seen: Mutex::new(Vec::new()),
        })
    }
    fn take(&self) -> Vec<(Vec<Edit>, Asked)> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

impl Pack for RowsPack {
    fn schema(&self) -> Schema {
        Schema {
            name: "nb-rows",
            roots: &[(ROWS, Kind::MovableList)],
        }
    }
    fn decode(&self, b: &[u8]) -> Result<PackContent, Declined> {
        let s = std::str::from_utf8(b).map_err(|e| Declined {
            code: "malformed",
            message: e.to_string(),
        })?;
        let rows = s
            .lines()
            .map(|l| {
                Key::new(l).map(|k| (k, Value::Null)).map_err(|e| Declined {
                    code: "malformed",
                    message: e.to_string(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PackContent {
            roots: vec![(ROWS.into(), Neutral::List(rows))],
            codec: Vec::new(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> Result<Vec<u8>, PackError> {
        let mut out = String::new();
        for (_, n) in c {
            if let Neutral::List(rows) = n {
                for (k, _) in rows {
                    out.push_str(k.as_str());
                    out.push('\n');
                }
            }
        }
        Ok(out.into_bytes())
    }
    fn checks_edits(&self) -> bool {
        true
    }
    fn checks_edit_neighbours(&self) -> bool {
        self.asks.load(Ordering::SeqCst)
    }
    fn check_edit(&self, view: &View, edits: &[Edit]) -> Result<(), PackRefusal> {
        let mut asked = Asked::new();
        for (e, edit) in edits.iter().enumerate() {
            let Edit::List { ops, .. } = edit else {
                continue;
            };
            for (i, op) in ops.iter().enumerate() {
                if matches!(op, ListOp::Restore { .. } | ListOp::Move { .. }) {
                    let n = view
                        .neighbours(e, i)
                        .map(|n| (n.before.clone(), n.after.clone()));
                    asked.push(((e, i), op.clone(), n));
                }
            }
        }
        self.seen.lock().unwrap().push((edits.to_vec(), asked));
        Ok(())
    }
}

struct H;

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Fx {
    dir: std::path::PathBuf,
    _mgr: SessionManager,
    s: Arc<Session>,
    p: ConnId,
    pack: Arc<RowsPack>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A doc of `rows`, opened by the pack (asking for neighbours or not), a person joined.
fn fx(tag: &str, rows: &[String], asks: bool) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-nb-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = Arc::new(DocStore::open(dir.join("d.redb")).unwrap());
    let mut c = Config::default();
    c.edit_rate_per_s = 1 << 30;
    c.edit_burst = 1 << 30;
    let mgr = SessionManager::new(store, Arc::new(H), c);
    let pack = RowsPack::new(asks);
    let bytes: String = rows.iter().map(|r| format!("{r}\n")).collect();
    let key = DocKey {
        space: "ws".into(),
        path: "a.rows".into(),
    };
    let s = mgr
        .open(pack.clone(), &key, Some(bytes.as_bytes()))
        .unwrap();
    let p = s
        .join(
            Participant::new("ann", "ann", "#123456", ParticipantKind::Person, "app"),
            Stay::Held,
        )
        .unwrap()
        .conn;
    Fx {
        dir,
        _mgr: mgr,
        s,
        p,
        pack,
    }
}

fn rows(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("r{i:02}")).collect()
}

fn k(s: &str) -> Key {
    Key::new(s).unwrap()
}

fn list(ops: Vec<ListOp>) -> Vec<Edit> {
    vec![Edit::List {
        root: ROWS.into(),
        ops,
    }]
}

/// The list's places and live keys, as the doc holds them.
fn places(s: &Session) -> (Vec<Key>, HashSet<Key>) {
    let st = s.keyed_state_for_tests().unwrap();
    match st.roots.iter().find(|(r, _)| r == ROWS) {
        Some((_, KeyedRoot::List { live, places, .. })) => (
            places.clone(),
            live.iter().map(|(k, _)| k.clone()).collect(),
        ),
        other => panic!("premise: the rows root: {other:?}"),
    }
}

/// `op` on the list's places (the kit's placement rule: an anchored place right after or
/// before its anchor).
fn replay(places: &mut Vec<Key>, live: &mut HashSet<Key>, op: &ListOp) {
    let at = |places: &[Key], to: &Anchor| match to {
        Anchor::Start => 0,
        Anchor::End => places.len(),
        Anchor::After(a) => places.iter().position(|p| p == a).expect("anchored") + 1,
        Anchor::Before(a) => places.iter().position(|p| p == a).expect("anchored"),
    };
    match op {
        ListOp::Insert { key, at: to, .. } => {
            let p = at(places, to);
            places.insert(p, key.clone());
            live.insert(key.clone());
        }
        ListOp::Move { key, to } => {
            places.retain(|p| p != key);
            let p = at(places, to);
            places.insert(p, key.clone());
        }
        ListOp::Delete { key } => {
            live.remove(key);
        }
        ListOp::Restore { key } => {
            live.insert(key.clone());
        }
        ListOp::Drop { key } => {
            places.retain(|p| p != key);
            live.remove(key);
        }
        _ => {}
    }
}

/// `key`'s nearest live neighbours in `places`.
fn around(places: &[Key], live: &HashSet<Key>, key: &Key) -> (Option<Key>, Option<Key>) {
    let at = places.iter().position(|p| p == key).expect("placed");
    (
        places[..at]
            .iter()
            .rev()
            .find(|p| live.contains(*p))
            .cloned(),
        places[at + 1..].iter().find(|p| live.contains(*p)).cloned(),
    )
}

/// Every check the pack recorded since `before` (the doc's places then), replayed in order:
/// each restore's and move's recorded neighbours must be the replay's; the replay's end must
/// be the doc's. Returns how many were held.
fn hold(
    row: &str,
    f: &Fx,
    before: (Vec<Key>, HashSet<Key>),
    seen: &[(Vec<Edit>, Asked)],
) -> Result<usize, String> {
    let (mut places_now, mut live) = before;
    let mut held = 0;
    for (edits, asked) in seen {
        for (e, edit) in edits.iter().enumerate() {
            let Edit::List { ops, .. } = edit else {
                continue;
            };
            for (i, op) in ops.iter().enumerate() {
                replay(&mut places_now, &mut live, op);
                if let Some((_, _, got)) = asked.iter().find(|(at, _, _)| *at == (e, i)) {
                    let want = around(&places_now, &live, op.key());
                    if got.as_ref() != Some(&want) {
                        return Err(format!(
                            "{row}: op {e}.{i} {op:?}: given {got:?}, the list's {want:?}"
                        ));
                    }
                    held += 1;
                }
            }
        }
    }
    let (end_places, end_live) = places(&f.s);
    if end_places != places_now || end_live != live {
        return Err(format!(
            "{row}: premise: the replay ends where the doc is: {places_now:?} / {end_places:?}"
        ));
    }
    Ok(held)
}

/// The undo of a person's delete of 20 rows (`r05`..`r24` of 40): every restore of it has the
/// list's neighbours.
fn row_undo_of_a_delete() -> Result<(), String> {
    const ROW: &str = "row_undo_of_a_delete";
    let f = fx("undo", &rows(40), true);
    let gone: Vec<ListOp> = (5..25)
        .map(|i| ListOp::Delete {
            key: k(&format!("r{i:02}")),
        })
        .collect();
    f.s.edit_ops(f.p, list(gone), &EditOptions::new())
        .map_err(|e| format!("{ROW}: premise: the delete: {e}"))?;
    let before = places(&f.s);
    f.pack.take();
    f.s.undo(f.p, 1)
        .map_err(|e| format!("{ROW}: premise: the undo: {e}"))?;
    let seen = f.pack.take();
    let held = hold(ROW, &f, before, &seen)?;
    match held {
        20 => Ok(()),
        n => Err(format!("{ROW}: {n} restores held, not 20")),
    }
}

#[test]
fn an_undo_of_a_delete_gives_each_restore_its_neighbours() {
    row_undo_of_a_delete().unwrap();
}

/// A person's insert of `x` after `r03`, undone, then redone: the redo's restore has the
/// list's neighbours (`r03`, `r04`).
#[test]
fn a_redo_of_an_insert_gives_its_restore_its_neighbours() {
    const ROW: &str = "redo";
    let f = fx("redo", &rows(10), true);
    let x = list(vec![ListOp::Insert {
        key: k("x"),
        at: Anchor::After(k("r03")),
        value: Value::Null,
    }]);
    f.s.edit_ops(f.p, x, &EditOptions::new()).unwrap();
    f.s.undo(f.p, 1).unwrap();
    let before = places(&f.s);
    f.pack.take();
    f.s.redo(f.p, 1).unwrap();
    let seen = f.pack.take();
    let restore = seen
        .iter()
        .flat_map(|(_, a)| a)
        .find(|(_, op, _)| matches!(op, ListOp::Restore { key } if key.as_str() == "x"));
    assert_eq!(
        restore.map(|(_, _, n)| n.clone()),
        Some(Some((Some(k("r03")), Some(k("r04"))))),
        "row: the redo's restore of x has its neighbours"
    );
    assert_eq!(hold(ROW, &f, before, &seen).unwrap(), 1);
}

/// A person's change of three moves on `r00`..`r09` with `r05` deleted: `r07` after `r05`
/// (anchored to a deleted row), `r05` to the start (a deleted row: where it would show), `r01`
/// to the end. Each has the list's neighbours.
#[test]
fn a_persons_moves_get_their_neighbours() {
    const ROW: &str = "moves";
    let f = fx("moves", &rows(10), true);
    f.s.edit_ops(
        f.p,
        list(vec![ListOp::Delete { key: k("r05") }]),
        &EditOptions::new(),
    )
    .unwrap();
    let before = places(&f.s);
    f.pack.take();
    let moves = list(vec![
        ListOp::Move {
            key: k("r07"),
            to: Anchor::After(k("r05")),
        },
        ListOp::Move {
            key: k("r05"),
            to: Anchor::Start,
        },
        ListOp::Move {
            key: k("r01"),
            to: Anchor::End,
        },
    ]);
    f.s.edit_ops(f.p, moves, &EditOptions::new()).unwrap();
    let seen = f.pack.take();
    let given: Vec<_> = seen
        .iter()
        .flat_map(|(_, a)| a)
        .map(|(_, _, n)| n.clone())
        .collect();
    let n = |b: Option<&str>, a: Option<&str>| Some((b.map(k), a.map(k)));
    assert_eq!(
        given,
        vec![
            n(Some("r04"), Some("r06")),
            n(None, Some("r00")),
            n(Some("r09"), None)
        ],
        "row: each move's neighbours"
    );
    assert_eq!(hold(ROW, &f, before, &seen).unwrap(), 3);
}

/// A pack that doesn't ask: the undo of a delete is checked, its view carries no neighbours,
/// and no place is read for it.
fn row_opt_out() -> Result<(), String> {
    const ROW: &str = "row_opt_out";
    let f = fx("off", &rows(12), false);
    let gone: Vec<ListOp> = (3..8)
        .map(|i| ListOp::Delete {
            key: k(&format!("r{i:02}")),
        })
        .collect();
    f.s.edit_ops(f.p, list(gone), &EditOptions::new())
        .map_err(|e| format!("{ROW}: premise: the delete: {e}"))?;
    f.pack.take();
    let reads = differential::place_reads();
    f.s.undo(f.p, 1)
        .map_err(|e| format!("{ROW}: premise: the undo: {e}"))?;
    let seen = f.pack.take();
    let asked: Vec<_> = seen.iter().flat_map(|(_, a)| a).collect();
    if asked.len() != 5 {
        return Err(format!(
            "{ROW}: premise: the check saw {} restores, not 5",
            asked.len()
        ));
    }
    if let Some((at, op, n)) = asked.iter().find(|(_, _, n)| n.is_some()) {
        return Err(format!(
            "{ROW}: the view carries neighbours for {at:?} {op:?}: {n:?}"
        ));
    }
    let read = differential::place_reads() - reads;
    match read {
        0 => Ok(()),
        n => Err(format!("{ROW}: {n} place reads for a pack that didn't ask")),
    }
}

#[test]
fn a_pack_that_doesnt_ask_gets_none_and_nothing_is_read() {
    row_opt_out().unwrap();
}

#[test]
fn the_planted_opt_in_ignored_is_caught_by_name() {
    differential::with_keyed_mutant(KeyedMutant::NeighboursOptInIgnored, || {
        let e = row_opt_out().expect_err("planted, row_opt_out must fail");
        assert!(
            e.starts_with("row_opt_out: the view carries neighbours"),
            "{e}"
        );
    });
}
