//! The kit's drop of a keyed doc's deleted elements (`live/deck_drop.rs`) and its pack's key
//! counters, on the standard engine (a keyed doc that isn't text opens there only: [`cols`]).
//! The test pack, `slides-lite`: a MovableList `slides` with tagged keys (prefix `s`) that it
//! opts in to the drop, their titles in the composite Map `props` (`<slide>\x1ftitle`), the
//! retired marks in `marks`, a MovableList `plain` that isn't opted in (keys `p<n>`, minted from
//! the counter `counters`/`n`, which the pack declares). The file is a line per element and per
//! map entry, but for the retired marks, which never travel in a file.
//!
//! Plants (`MPC_BETA_PLANT`, `crate::beta_plant`), one per run, each caught at its rows'
//! asserts: `drop-ignores-stacks`, `drop-ignores-approvals`, `drop-ignores-bases` (the holds
//! bypassed), `restore-without-rekey` (a dropped element comes back under its own key),
//! `drop-writes-no-marks` (the drop writes no retired mark), `retired-key-reinserted` (an insert
//! at or below a retired mark is taken), `undo-writes-orphan-field` (an undo or revert writes a
//! field of a dropped element), `counter-checked-at-base` (a counter raised since the base
//! refuses the change), `counter-lowered` (a write may lower a counter), `marks-never-folded`
//! (a tag that can't mint again keeps its mark), `folds-a-mintable-tag` (a gone handle the load
//! may still hand out reads as one that can't mint, and its mark folds), `save-rekeys-by-marks`
//! (an outside save re-keys only a key at or below its writer's mark, as before the fold).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;
use crate::doc::Edit;
use crate::elem::{Anchor, ElemState, Key, KeyedRoot, ListOp, MapOp, Value};
use crate::mint::{TaggedKey, WriterTag};
use crate::schema::{Kind, Schema};
use crate::session::*;
use crate::store::{ApprovalState, DocKey, DocStore};
use crate::table::CELL_SEP;

type R<T> = std::result::Result<T, SessionError>;

const SLIDES: &str = "slides";
const PLAIN: &str = "plain";
const PROPS: &str = "props";
const MARKS: &str = "marks";
const COUNTERS: &str = "counters";

const SCHEMA: Schema = Schema {
    name: "slides-lite",
    roots: &[
        (SLIDES, Kind::MovableList),
        (PLAIN, Kind::MovableList),
        (PROPS, Kind::Map),
        (MARKS, Kind::Map),
        (COUNTERS, Kind::Map),
    ],
};

/// The test pack; `opt_in`: `slides` is dropped (`plain` never is, unless `untagged`: then it
/// is too, with the kit's default re-keying, which refuses an untagged root).
struct Slides {
    opt_in: bool,
    untagged: bool,
}

fn value_text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_owned()
}

fn decode_lines(b: &[u8]) -> Result<Vec<(String, Neutral)>, Declined> {
    let bad = |message: String| Declined {
        code: "malformed",
        message,
    };
    let s = std::str::from_utf8(b).map_err(|e| bad(e.to_string()))?;
    let mut lists: BTreeMap<&str, Vec<(Key, Value)>> = BTreeMap::new();
    let mut maps: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for line in s.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.as_slice() {
            ["L", root, key] => {
                let k = Key::new(*key).map_err(|e| bad(e.to_string()))?;
                lists.entry(root).or_default().push((k, Value::Null));
            }
            ["M", root, key, value] => {
                maps.entry(root)
                    .or_default()
                    .insert((*key).to_owned(), Value::str(*value));
            }
            _ => return Err(bad(format!("line {line:?}"))),
        }
    }
    Ok(SCHEMA
        .roots
        .iter()
        .map(|(r, k)| {
            let n = match k {
                Kind::MovableList => Neutral::List(lists.remove(r).unwrap_or_default()),
                _ => Neutral::Map(maps.remove(r).unwrap_or_default()),
            };
            ((*r).to_owned(), n)
        })
        .collect())
}

impl Pack for Slides {
    fn schema(&self) -> Schema {
        SCHEMA
    }
    fn decode(&self, b: &[u8]) -> Result<PackContent, Declined> {
        Ok(PackContent {
            roots: decode_lines(b)?,
            codec: Vec::new(),
        })
    }
    fn encode(&self, c: &[(String, Neutral)], _: &[u8]) -> Result<Vec<u8>, PackError> {
        let mut out = String::new();
        for (root, n) in c {
            // the retired marks are the kit's bookkeeping: they never travel in the file
            if root == MARKS {
                continue;
            }
            match n {
                Neutral::List(l) => {
                    for (k, _) in l {
                        out.push_str(&format!("L\t{root}\t{k}\n"));
                    }
                }
                Neutral::Map(m) => {
                    for (k, v) in m {
                        out.push_str(&format!("M\t{root}\t{k}\t{}\n", value_text(v)));
                    }
                }
                Neutral::Text(_) => return Err(PackError("no text roots".into())),
            }
        }
        Ok(out.into_bytes())
    }
    fn reconcile(&self, synced: &View, bytes: &[u8], _: &[u8]) -> Result<Reconciled, Declined> {
        let new = decode_lines(bytes)?;
        let mut edits = Vec::new();
        for (root, n) in &new {
            // the file carries no retired marks: the save leaves them alone
            if root == MARKS {
                continue;
            }
            match n {
                Neutral::List(l) => {
                    let old: &[(Key, Value)] = synced.list(root).unwrap_or(&[]);
                    let hidden = synced.hidden(root);
                    let keep: Vec<&Key> = l.iter().map(|(k, _)| k).collect();
                    let mut ops = Vec::new();
                    for (k, _) in old.iter().filter(|(k, _)| !keep.contains(&k)) {
                        ops.push(ListOp::Delete { key: k.clone() });
                    }
                    let mut prev: Option<Key> = None;
                    for (k, _) in l {
                        if !old.iter().any(|(x, _)| x == k) {
                            if hidden.is_some_and(|h| h.contains_key(k)) {
                                ops.push(ListOp::Restore { key: k.clone() });
                            } else {
                                ops.push(ListOp::Insert {
                                    key: k.clone(),
                                    at: prev.clone().map_or(Anchor::Start, Anchor::After),
                                    value: Value::Null,
                                });
                            }
                        }
                        prev = Some(k.clone());
                    }
                    if !ops.is_empty() {
                        edits.push(Edit::List {
                            root: root.clone(),
                            ops,
                        });
                    }
                }
                Neutral::Map(m) => {
                    let empty = BTreeMap::new();
                    let old = synced.map(root).unwrap_or(&empty);
                    let mut ops = Vec::new();
                    for (k, v) in m {
                        if old.get(k) != Some(v) {
                            ops.push(MapOp::Set {
                                key: k.clone(),
                                value: v.clone(),
                            });
                        }
                    }
                    for k in old.keys().filter(|k| !m.contains_key(*k)) {
                        ops.push(MapOp::Delete { key: k.clone() });
                    }
                    if !ops.is_empty() {
                        edits.push(Edit::Map {
                            root: root.clone(),
                            ops,
                        });
                    }
                }
                Neutral::Text(_) => {}
            }
        }
        Ok(Reconciled {
            edits,
            ..Reconciled::default()
        })
    }
    fn tagged_keys(&self) -> &'static [(&'static str, &'static [&'static str])] {
        &[(SLIDES, &["s"])]
    }
    fn mint_marks(&self) -> Option<&'static str> {
        Some(MARKS)
    }
    fn composite(&self) -> &'static [(&'static str, &'static str)] {
        &[(PROPS, SLIDES)]
    }
    fn droppable_roots(&self) -> &'static [&'static str] {
        match (self.opt_in, self.untagged) {
            (true, false) => &[SLIDES],
            (true, true) => &[SLIDES, PLAIN],
            (false, _) => &[],
        }
    }
    fn counter_keys(&self) -> &'static [(&'static str, &'static str)] {
        &[(COUNTERS, "n")]
    }
}

// ---------- harness ----------

struct H {
    now: AtomicU64,
    events: Mutex<Vec<AuditEvent>>,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

/// The engine column. A keyed doc that isn't text is made on the standard engine only: the
/// native engine takes text roots only (`DocError::RootKindNotNative`), so every row runs on
/// it, with feature `native` or without. The kit's refusal of a dropped key runs before any
/// engine, so it would be the same on both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
}

fn cols() -> Vec<Col> {
    vec![Col::Yrs]
}

impl Col {
    fn opts(self) -> OpenOptions {
        match self {
            Col::Yrs => OpenOptions::new(),
        }
    }
}

/// The rows' limit: 20 elements and fields, so a drop is due at 2 ([`DROP_SHARE_PERCENT`]).
const LIMIT: usize = 20;
/// Past a read base's keep (30 min): a row's reads hold nothing.
const PAST_READS: u64 = 31 * 60 * 1000;
const NAME: &str = "talk.slides";
const START: &str = "L\tplain\tp0\nM\tcounters\tn\t0\n";

fn config(limit: usize) -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        keyed_max_entries: limit,
        ..Config::default()
    }
}

struct Fx {
    dir: PathBuf,
    host: Arc<H>,
    store: Arc<DocStore>,
    mgr: SessionManager,
    col: Col,
    opt_in: bool,
    untagged: bool,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn manager(store: &Arc<DocStore>, host: &Arc<H>, limit: usize) -> SessionManager {
    SessionManager::new(store.clone(), host.clone(), config(limit))
}

fn fx_with(tag: &str, col: Col, opt_in: bool, limit: usize) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-deckdrop-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let dir = fs::canonicalize(dir).unwrap();
    fs::write(dir.join("ws").join(NAME), START).unwrap();
    let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000_000),
        events: Mutex::new(Vec::new()),
    });
    let mgr = manager(&store, &host, limit);
    Fx {
        dir,
        host,
        store,
        mgr,
        col,
        opt_in,
        untagged: false,
    }
}

fn fx(tag: &str, col: Col) -> Fx {
    fx_with(tag, col, true, LIMIT)
}

impl Fx {
    fn path(&self) -> PathBuf {
        self.dir.join("ws").join(NAME)
    }
    fn open(&self) -> Arc<Session> {
        let key = DocKey {
            space: "ws".into(),
            path: NAME.into(),
        };
        let ws = self.dir.join("ws");
        self.mgr
            .open_file_with(
                Arc::new(Slides {
                    opt_in: self.opt_in,
                    untagged: self.untagged,
                }),
                &key,
                &self.path(),
                &ws,
                &self.col.opts(),
            )
            .unwrap()
    }
    /// A restart: what the old process held in memory (undo stacks, read bases) is gone.
    fn restart(&mut self, limit: usize) {
        let _ = self.mgr.release();
        self.mgr = manager(&self.store, &self.host, limit);
    }
    fn advance(&self, ms: u64) {
        self.host.now.fetch_add(ms, Ordering::SeqCst);
    }
    /// Past every read base, then the host's tick (a retention pass is due): no tick error.
    fn tick(&self) {
        self.advance(PAST_READS);
        let rep = self.mgr.tick().unwrap();
        assert!(rep.errors.is_empty(), "tick errors: {:?}", rep.errors);
    }
    fn drops(&self) -> usize {
        self.host
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, AuditEvent::DroppedDeleted { by, .. } if by == DROP_PID))
            .count()
    }
}

fn person(s: &Session, pid: &str) -> ConnId {
    let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
    s.join(p, Stay::Held).unwrap().conn
}

fn agent(s: &Session, pid: &str, for_person: Option<&str>) -> ConnId {
    let mut p = Participant::new(pid, pid, "#654321", ParticipantKind::Agent, "cli");
    if let Some(o) = for_person {
        p = p.on_behalf_of(o);
    }
    s.join(p, Stay::Held).unwrap().conn
}

fn ver(s: &Session) -> Seq {
    s.lock().unwrap().version
}

fn based(s: &Session) -> EditOptions {
    let mut o = EditOptions::new();
    o.base = Some(ver(s));
    o
}

fn title_key(k: &Key) -> String {
    format!("{k}{CELL_SEP}title")
}

/// Add slide `key` titled `title` at the end, as `c`.
fn add(s: &Session, c: ConnId, key: &Key, title: &str) -> R<EditResult> {
    s.edit_ops(
        c,
        vec![
            Edit::List {
                root: SLIDES.into(),
                ops: vec![ListOp::Insert {
                    key: key.clone(),
                    at: Anchor::End,
                    value: Value::Null,
                }],
            },
            Edit::Map {
                root: PROPS.into(),
                ops: vec![MapOp::Set {
                    key: title_key(key),
                    value: Value::str(title),
                }],
            },
        ],
        &based(s),
    )
}

fn set_title(s: &Session, c: ConnId, key: &Key, title: &str) -> R<EditResult> {
    s.edit_ops(
        c,
        vec![Edit::Map {
            root: PROPS.into(),
            ops: vec![MapOp::Set {
                key: title_key(key),
                value: Value::str(title),
            }],
        }],
        &based(s),
    )
}

fn delete(s: &Session, c: ConnId, root: &str, key: &Key) -> R<EditResult> {
    s.edit_ops(
        c,
        vec![Edit::List {
            root: root.into(),
            ops: vec![ListOp::Delete { key: key.clone() }],
        }],
        &based(s),
    )
}

/// Take `c`'s top undo entry off its stack, unapplied (`undo --drop`).
fn forget_top(s: &Session, c: ConnId) {
    let req = UndoRequest {
        mode: UndoMode::Drop,
        ..UndoRequest::default()
    };
    assert!(matches!(
        s.undo_with(c, &req).unwrap(),
        UndoOutcome::Dropped { .. }
    ));
}

fn state(s: &Session, root: &str, k: &Key) -> ElemState {
    let st = s.keyed_state_for_tests().unwrap();
    match st.roots.iter().find(|(r, _)| r == root) {
        Some((_, KeyedRoot::List { live, hidden, .. })) => {
            if let Some(i) = live.iter().position(|(x, _)| x == k) {
                ElemState::Live(i)
            } else if hidden.contains_key(k) {
                ElemState::Deleted
            } else {
                ElemState::Unknown
            }
        }
        _ => ElemState::Unknown,
    }
}

fn map_of(s: &Session, root: &str) -> BTreeMap<String, Value> {
    let st = s.keyed_state_for_tests().unwrap();
    match st.roots.iter().find(|(r, _)| r == root) {
        Some((_, KeyedRoot::Map(m))) => m.clone(),
        _ => BTreeMap::new(),
    }
}

/// The live slides, `(key, title)`.
fn slides(s: &Session) -> Vec<(Key, String)> {
    let st = s.keyed_state_for_tests().unwrap();
    let props = map_of(s, PROPS);
    match st.roots.iter().find(|(r, _)| r == SLIDES) {
        Some((_, KeyedRoot::List { live, .. })) => live
            .iter()
            .map(|(k, _)| {
                let t = props.get(&title_key(k)).map(value_text).unwrap_or_default();
                (k.clone(), t)
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Elements (live and deleted) and map entries: what the limit counts.
fn entries(s: &Session) -> usize {
    keyed_view::keyed_entries(&s.keyed_state_for_tests().unwrap())
}

fn doc_id(s: &Session) -> crate::store::DocId {
    s.doc_id
}

fn before_drop_versions(f: &Fx, s: &Session) -> usize {
    f.store
        .version_infos(doc_id(s))
        .unwrap()
        .iter()
        .filter(|v| v.reason == VersionReason::BeforeDrop)
        .count()
}

/// A slide added by person `ana`, deleted by her and taken off her stack, then dropped by a
/// tick: the doc, her connection, the slide's key and the change that set its title.
fn dropped_slide(f: &Fx) -> (Arc<Session>, ConnId, Key, Seq, Seq) {
    let s = f.open();
    let ana = person(&s, "ana");
    let x = s.mint_key(ana, SLIDES, "s").unwrap();
    add(&s, ana, &x, "A").unwrap();
    let titled = set_title(&s, ana, &x, "B").unwrap().version;
    let deleted = delete(&s, ana, SLIDES, &x).unwrap().version;
    forget_top(&s, ana);
    f.tick();
    (s, ana, x, titled, deleted)
}

fn named_drop(c: &ConflictRegion) -> bool {
    c.why.as_deref() == Some("dropped")
        && c.theirs.contains("kit:drop in change")
        && c.theirs.contains("holds the doc before it")
}

// ---------- the rows ----------

/// The churn row: an agent rebuilding 20 slides a day (deleting the day's 20 and adding 20
/// new, one change) for 60 days of the host's clock, the doc unloaded between days, with the
/// host's tick: the doc never holds more than a few days' deleted slides, far under its limit
/// (1,000 here: a drop is due at 100). Prints the drops made, the `BeforeDrop` versions cut and
/// how many retention keeps.
#[test]
fn sixty_days_of_rebuilds_stay_far_under_the_limit() {
    const ROW: &str = "row sixty_days";
    const DAY: u64 = 24 * 60 * 60 * 1000;
    const CHURN_LIMIT: usize = 1_000;
    for col in cols() {
        let mut f = fx_with("churn", col, true, CHURN_LIMIT);
        let mut live: Vec<Key> = Vec::new();
        let mut most = 0;
        let mut ever: std::collections::HashSet<Key> = std::collections::HashSet::new();
        let mut last = None;
        for _day in 0..60 {
            drop(last.take());
            f.advance(DAY);
            f.restart(CHURN_LIMIT);
            let s = f.open();
            let bot = agent(&s, "bot", None);
            let first = s.mint_key(bot, SLIDES, "s").unwrap();
            let t = TaggedKey::parse(&first).unwrap();
            let fresh: Vec<Key> = (0..20)
                .map(|i| {
                    TaggedKey::new("s", t.n() + i, t.tag())
                        .and_then(|k| k.to_key())
                        .unwrap()
                })
                .collect();
            let mut list: Vec<ListOp> = live
                .iter()
                .map(|k| ListOp::Delete { key: k.clone() })
                .collect();
            let mut map = Vec::new();
            for k in &fresh {
                assert!(ever.insert(k.clone()), "{ROW}: {k} minted twice");
                list.push(ListOp::Insert {
                    key: k.clone(),
                    at: Anchor::End,
                    value: Value::Null,
                });
                map.push(MapOp::Set {
                    key: title_key(k),
                    value: Value::str("t"),
                });
            }
            s.edit_ops(
                bot,
                vec![
                    Edit::List {
                        root: SLIDES.into(),
                        ops: list,
                    },
                    Edit::Map {
                        root: PROPS.into(),
                        ops: map,
                    },
                ],
                &based(&s),
            )
            .unwrap();
            live = fresh;
            most = most.max(entries(&s));
            f.tick();
            most = most.max(entries(&s));
            last = Some(s);
        }
        let s = last.expect("a day");
        let cut = f.drops();
        let kept = before_drop_versions(&f, &s);
        println!(
            "DROPS {col:?}: 60 days, 20 slides a day: drops {cut}, BeforeDrop versions cut {cut}, \
             kept after retention {kept}; most entries {most} (limit {CHURN_LIMIT}), now {}",
            entries(&s)
        );
        assert!(cut > 0, "{ROW}: {col:?}: no drop in 60 days");
        assert!(
            most <= CHURN_LIMIT * 3 / 10,
            "{ROW}: {col:?}: the doc held {most} entries (limit {CHURN_LIMIT})"
        );
        assert!(
            kept <= cut,
            "{ROW}: {col:?}: {kept} BeforeDrop versions for {cut} drops"
        );
        assert_eq!(slides(&s).len(), 20, "{ROW}: {col:?}: the day's slides");
    }
}

/// A drop waits for every undo or redo stack that could put the element back: deleted by a
/// person, it stays while the delete is on her stack, and goes once it is off.
#[test]
fn an_element_on_an_undo_stack_waits() {
    for col in cols() {
        let f = fx("stack", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        delete(&s, ana, SLIDES, &x).unwrap();
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Deleted,
            "row stack: {col:?}: dropped while its delete is on a stack"
        );
        assert_eq!(
            f.drops(),
            0,
            "row stack: {col:?}: dropped while its delete is on a stack"
        );
        forget_top(&s, ana);
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row stack: {col:?}: not dropped once off every stack"
        );
        // its field went with it, and the count with both
        assert!(!map_of(&s, PROPS).contains_key(&title_key(&x)));
        assert_eq!(
            entries(&s),
            3,
            "row stack: {col:?}: p0, n and the retired mark are left"
        );
        assert_eq!(before_drop_versions(&f, &s), 1);
    }
}

/// An undo after the drop that would write under the dropped key answers `dropped`, naming the
/// drop's change and the `BeforeDrop` version, and writes no orphan field.
#[test]
fn undo_after_the_drop_answers_dropped() {
    for col in cols() {
        let f = fx("undo", col);
        let (s, ana, x, _, _) = dropped_slide(&f);
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row undo: {col:?}: no drop"
        );
        match s.undo(ana, 1).unwrap() {
            UndoOutcome::Conflicts { conflicts, .. } => assert!(
                conflicts.iter().any(named_drop),
                "row undo: {col:?}: not a named `dropped`: {conflicts:?}"
            ),
            other => panic!("row undo: {col:?}: the undo wasn't refused as dropped: {other:?}"),
        }
        assert!(
            !map_of(&s, PROPS).contains_key(&title_key(&x)),
            "row undo: {col:?}: an orphan field"
        );
    }
}

/// A revert of the old deletion, and of the field write, after the drop: `dropped`, named.
#[test]
fn revert_after_the_drop_answers_dropped() {
    for col in cols() {
        let f = fx("revert", col);
        let (s, ana, x, titled, deleted) = dropped_slide(&f);
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row revert: {col:?}: no drop"
        );
        for change in [deleted, titled] {
            match s.revert(ana, change, false).unwrap() {
                UndoOutcome::Conflicts { conflicts, .. } => assert!(
                    conflicts.iter().any(named_drop),
                    "row revert: {col:?}: change {change}: not a named `dropped`: {conflicts:?}"
                ),
                other => panic!(
                    "row revert: {col:?}: change {change}: not refused as dropped: {other:?}"
                ),
            }
        }
        assert_eq!(state(&s, SLIDES, &x), ElemState::Unknown);
        assert!(
            !map_of(&s, PROPS).contains_key(&title_key(&x)),
            "row revert: {col:?}: an orphan field"
        );
    }
}

/// A version restore after the drop brings the slide back under a fresh key, its title with it.
#[test]
fn a_restore_after_the_drop_rekeys() {
    for col in cols() {
        let f = fx("restore", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        // a version with the slide live (the idle version)
        f.tick();
        let v = f
            .store
            .version_infos(doc_id(&s))
            .unwrap()
            .into_iter()
            .rfind(|v| v.seq == ver(&s))
            .map(|v| v.id)
            .expect("a version of the live slide");
        delete(&s, ana, SLIDES, &x).unwrap();
        forget_top(&s, ana);
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row restore: {col:?}: no drop"
        );
        let r = s.restore(ana, v);
        assert!(r.is_ok(), "row restore: {col:?}: not re-keyed: {r:?}");
        let now = slides(&s);
        assert!(
            now.len() == 1 && now[0].0 != x && now[0].1 == "A",
            "row restore: {col:?}: not re-keyed: the slides are {now:?} (dropped {x})"
        );
        assert_eq!(state(&s, SLIDES, &x), ElemState::Unknown);
    }
}

/// An outside save holding the dropped slide (the app opened the file before the delete) brings
/// it back under a fresh key, its title with it.
#[test]
fn an_outside_save_after_the_drop_rekeys() {
    for col in cols() {
        let f = fx("save", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        s.flush(ana).unwrap();
        let old = fs::read(f.path()).unwrap();
        assert!(String::from_utf8_lossy(&old).contains(x.as_str()));
        delete(&s, ana, SLIDES, &x).unwrap();
        forget_top(&s, ana);
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row save: {col:?}: no drop"
        );
        let tmp = f.path().with_file_name(".app.tmp");
        fs::write(&tmp, &old).unwrap();
        fs::rename(&tmp, f.path()).unwrap();
        let r = s.file_changed();
        assert!(r.is_ok(), "row save: {col:?}: not re-keyed: {r:?}");
        let now = slides(&s);
        assert!(
            now.len() == 1 && now[0].0 != x && now[0].1 == "A",
            "row save: {col:?}: not re-keyed: the slides are {now:?} (dropped {x})"
        );
        assert_eq!(state(&s, SLIDES, &x), ElemState::Unknown);
    }
}

/// A deletion waiting for approval is never dropped until it is settled.
#[test]
fn a_pending_deletion_waits_for_its_approval() {
    for col in cols() {
        let f = fx("approval", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let bot = agent(&s, "bot", Some("ana"));
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        let seq = delete(&s, bot, SLIDES, &x).unwrap().version;
        forget_top(&s, bot);
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Deleted,
            "row approval: {col:?}: dropped while its deletion waits for approval"
        );
        s.set_approval(ana, seq, ApprovalState::Approved).unwrap();
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row approval: {col:?}: not dropped once approved"
        );
    }
}

/// A read base older than the deletion holds the element (a `write --base` may name it live).
#[test]
fn a_read_base_holds_the_element() {
    for col in cols() {
        let f = fx("readbase", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let bot = agent(&s, "bot", None);
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        // the agent reads with the slide live, then it is deleted
        s.read(bot).unwrap();
        delete(&s, ana, SLIDES, &x).unwrap();
        forget_top(&s, ana);
        f.advance(60_000);
        let rep = f.mgr.tick().unwrap();
        assert!(rep.errors.is_empty(), "{:?}", rep.errors);
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Deleted,
            "row bases: {col:?}: dropped while a read base names it"
        );
        // the read base's keep passes
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row bases: {col:?}: not dropped"
        );
    }
}

/// The version an app has the file open at (an outside save's merge base) holds the element
/// while it names it live.
#[test]
fn the_apps_open_version_holds_the_element() {
    for col in cols() {
        let f = fx("pin", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        s.note_opened(ana, OpenedAt::FileNow).unwrap();
        delete(&s, ana, SLIDES, &x).unwrap();
        forget_top(&s, ana);
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Deleted,
            "row bases: {col:?}: dropped while the app's open version names it"
        );
        // the app opens the file again, without the slide
        s.note_opened(ana, OpenedAt::FileNow).unwrap();
        f.tick();
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row bases: {col:?}: not dropped"
        );
    }
}

/// A dropped key is never inserted again: the minter mints past it, and an insert of it is
/// refused (`key_dropped`), on either engine.
#[test]
fn a_dropped_key_is_never_inserted_again() {
    for col in cols() {
        let f = fx("reinsert", col);
        let (s, ana, x, _, _) = dropped_slide(&f);
        assert_eq!(
            state(&s, SLIDES, &x),
            ElemState::Unknown,
            "row retired: {col:?}: no drop"
        );
        let next = s.mint_key(ana, SLIDES, "s").unwrap();
        let n = |k: &Key| TaggedKey::parse(k).unwrap().n();
        assert!(
            n(&next) > n(&x),
            "row retired: {col:?}: minted {next} after dropping {x}"
        );
        let e = add(&s, ana, &x, "again");
        assert!(
            matches!(
                &e,
                Err(SessionError::Doc(crate::doc::DocError::Op {
                    refusal: crate::elem::OpRefusal::KeyDropped(_),
                    ..
                }))
            ),
            "row retired: {col:?}: the dropped key {x} was inserted again: {e:?}"
        );
        assert_eq!(state(&s, SLIDES, &x), ElemState::Unknown);
        let tag = WriterTag::of(s.lock().unwrap().members[0].client).unwrap();
        assert_eq!(TaggedKey::parse(&x).unwrap().tag(), tag);
    }
}

/// A root the pack doesn't opt in, and a pack that opts none in: never dropped.
#[test]
fn a_root_not_opted_in_is_never_dropped() {
    for col in cols() {
        for opt_in in [false, true] {
            let f = fx_with("optout", col, opt_in, LIMIT);
            let s = f.open();
            let ana = person(&s, "ana");
            let x = s.mint_key(ana, SLIDES, "s").unwrap();
            add(&s, ana, &x, "A").unwrap();
            delete(&s, ana, SLIDES, &x).unwrap();
            forget_top(&s, ana);
            let p0 = Key::new("p0").unwrap();
            delete(&s, ana, PLAIN, &p0).unwrap();
            forget_top(&s, ana);
            f.tick();
            f.tick();
            assert_eq!(
                state(&s, PLAIN, &p0),
                ElemState::Deleted,
                "row opt-in: {col:?}: a root not opted in was dropped"
            );
            let want = match opt_in {
                true => ElemState::Unknown,
                false => ElemState::Deleted,
            };
            assert_eq!(
                state(&s, SLIDES, &x),
                want,
                "row opt-in: {col:?}: opt_in {opt_in}"
            );
        }
    }
}

/// `p<n>` past the counter `n`, under the lock: the edit an agent's verb would make.
fn mint_plain(s: &Session, c: ConnId, base: Seq) -> std::result::Result<Key, String> {
    let mut opts = EditOptions::new();
    opts.base = Some(base);
    let made = std::cell::RefCell::new(None);
    let r = s.edit_ops_with(c, &opts, |v: &View| {
        let n = crate::session::pack::counter_value(v.map(COUNTERS).and_then(|m| m.get("n"))) + 1;
        let k = Key::new(format!("p{n}")).unwrap();
        *made.borrow_mut() = Some(k.clone());
        Ok::<_, std::convert::Infallible>(vec![
            Edit::List {
                root: PLAIN.into(),
                ops: vec![ListOp::Insert {
                    key: k,
                    at: Anchor::End,
                    value: Value::Null,
                }],
            },
            Edit::Map {
                root: COUNTERS.into(),
                ops: vec![MapOp::Set {
                    key: "n".into(),
                    value: Value::str(n.to_string()),
                }],
            },
        ])
    });
    match r {
        Ok(Some(_)) => Ok(made.into_inner().expect("minted")),
        other => Err(format!("{other:?}")),
    }
}

/// Two agents adding from the same read both land, with distinct keys, and the counter ends at
/// the higher.
#[test]
fn two_adds_from_one_read_both_land() {
    for col in cols() {
        let f = fx("counter", col);
        let s = f.open();
        let a = agent(&s, "a", None);
        let b = agent(&s, "b", None);
        let read = ver(&s);
        let ka = mint_plain(&s, a, read);
        let kb = mint_plain(&s, b, read);
        assert!(
            ka.is_ok() && kb.is_ok(),
            "row counter: {col:?}: an add from the same read was refused: {ka:?} {kb:?}"
        );
        let (ka, kb) = (ka.unwrap(), kb.unwrap());
        assert_ne!(ka, kb, "row counter: {col:?}: one key minted twice");
        assert_eq!(
            map_of(&s, COUNTERS).get("n").map(value_text).as_deref(),
            Some("2"),
            "row counter: {col:?}: the counter isn't the higher"
        );
    }
}

/// A write that would lower a counter, or delete it, leaves it as it is.
#[test]
fn a_counter_never_goes_down() {
    for col in cols() {
        let f = fx("lower", col);
        let s = f.open();
        let a = agent(&s, "a", None);
        mint_plain(&s, a, ver(&s)).unwrap();
        mint_plain(&s, a, ver(&s)).unwrap();
        for op in [
            MapOp::Set {
                key: "n".into(),
                value: Value::str("1"),
            },
            MapOp::Delete { key: "n".into() },
        ] {
            let _ = s.edit_ops(
                a,
                vec![Edit::Map {
                    root: COUNTERS.into(),
                    ops: vec![op],
                }],
                &based(&s),
            );
            assert_eq!(
                map_of(&s, COUNTERS).get("n").map(value_text).as_deref(),
                Some("2"),
                "row lower: {col:?}: the counter went down"
            );
        }
        // and the next mint goes on from it
        assert_eq!(mint_plain(&s, a, ver(&s)).unwrap().as_str(), "p3");
    }
}

/// An app's save, with an element of its own, of a file opened before a drop leaves the retired
/// marks as they were. With no pin (the plain path) the save never touches them: they never
/// travel in a file. With the app's open version pinned the save lands on changes the replica
/// hasn't got (the drop's, its marks included) and takes them out, and `kit:counters` puts them
/// back right after it.
#[test]
fn an_outside_save_leaves_the_retired_marks_alone() {
    for col in cols() {
        for pinned in [false, true] {
            let f = fx("save-marks", col);
            let s = f.open();
            let ana = person(&s, "ana");
            let x = s.mint_key(ana, SLIDES, "s").unwrap();
            add(&s, ana, &x, "A").unwrap();
            if pinned {
                // deleted before the app opens the file, so the pin doesn't hold it
                delete(&s, ana, SLIDES, &x).unwrap();
                forget_top(&s, ana);
                s.note_opened(ana, OpenedAt::FileNow).unwrap();
            } else {
                s.flush(ana).unwrap();
            }
            let mut old = fs::read(f.path()).unwrap();
            old.extend_from_slice(b"L\tplain\tq1\n");
            if !pinned {
                delete(&s, ana, SLIDES, &x).unwrap();
                forget_top(&s, ana);
            }
            f.tick();
            let before = map_of(&s, MARKS);
            let tmp = f.path().with_file_name(".app.tmp");
            fs::write(&tmp, &old).unwrap();
            fs::rename(&tmp, f.path()).unwrap();
            s.file_changed().unwrap();
            let after = map_of(&s, MARKS);
            println!(
                "MARKS-SAVE {col:?} pinned {pinned}: before {before:?}, after {after:?}, plain {:?}",
                state(&s, PLAIN, &Key::new("q1").unwrap())
            );
            assert!(
                !before.is_empty(),
                "row save-marks: {col:?}: no drop, no mark"
            );
            assert!(
                matches!(
                    state(&s, PLAIN, &Key::new("q1").unwrap()),
                    ElemState::Live(_)
                ),
                "row save-marks: {col:?}: the save wasn't taken in"
            );
            assert_eq!(
                after, before,
                "row save-marks: {col:?} pinned {pinned}: the save changed the retired marks"
            );
        }
    }
}

/// An app's save of a file that carries a pack counter (this pack's file holds `counters`),
/// opened before two more adds were written to the file: the counter stays where the adds took
/// it, and the next mint goes on from there.
#[test]
fn an_outside_save_never_lowers_a_counter_the_file_carries() {
    for col in cols() {
        let f = fx("save-counter", col);
        let s = f.open();
        let a = agent(&s, "a", None);
        mint_plain(&s, a, ver(&s)).unwrap();
        s.flush(a).unwrap();
        let mut old = fs::read(f.path()).unwrap();
        old.extend_from_slice(b"L\tplain\tq1\n");
        mint_plain(&s, a, ver(&s)).unwrap();
        mint_plain(&s, a, ver(&s)).unwrap();
        s.flush(a).unwrap();
        let before = map_of(&s, COUNTERS).get("n").map(value_text);
        let tmp = f.path().with_file_name(".app.tmp");
        fs::write(&tmp, &old).unwrap();
        fs::rename(&tmp, f.path()).unwrap();
        s.file_changed().unwrap();
        // the tick after the save (as a host's)
        f.tick();
        let after = map_of(&s, COUNTERS).get("n").map(value_text);
        println!("COUNTER-SAVE {col:?}: n before {before:?}, after {after:?}");
        assert_eq!(before.as_deref(), Some("3"));
        assert_eq!(
            after.as_deref(),
            Some("3"),
            "row save-counter: {col:?}: the save lowered the counter"
        );
        assert_eq!(mint_plain(&s, a, ver(&s)).unwrap().as_str(), "p4");
    }
}

/// A version restore holding a dropped element its file type can't bring back whole (here a
/// root without tagged keys, which the kit's default re-keying refuses) is refused by name,
/// `MPC-E825` `dropped_not_restorable`, and nothing is applied.
#[test]
fn a_dropped_element_that_cant_come_back_whole_is_refused_by_name() {
    for col in cols() {
        let mut f = fx("cant-rekey", col);
        f.untagged = true;
        let s = f.open();
        let ana = person(&s, "ana");
        // the original version holds p0
        let original = f
            .store
            .version_infos(doc_id(&s))
            .unwrap()
            .into_iter()
            .find(|v| v.original)
            .map(|v| v.id)
            .expect("the original");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        let p0 = Key::new("p0").unwrap();
        for (root, k) in [(SLIDES, &x), (PLAIN, &p0)] {
            delete(&s, ana, root, k).unwrap();
            forget_top(&s, ana);
        }
        f.tick();
        assert_eq!(
            state(&s, PLAIN, &p0),
            ElemState::Unknown,
            "row cant-rekey: {col:?}: no drop"
        );
        let at = ver(&s);
        let r = s.restore(ana, original);
        let named = match &r {
            Err(e @ SessionError::Declined(d)) => {
                d.code == "cannot_rekey" && e.report().id() == "MPC-E825"
            }
            _ => false,
        };
        assert!(named, "row cant-rekey: {col:?}: not refused by name: {r:?}");
        assert_eq!(ver(&s), at, "row cant-rekey: {col:?}: something applied");
        assert_eq!(state(&s, PLAIN, &p0), ElemState::Unknown);
    }
}

/// The plant this row reads (`MPC_STRUCT_MUTANT`, as `tests/writers_cap.rs` reads it):
/// `cap-unchecked` is `ClientMutant::CapUnchecked`, the writers cap not checked, so a newcomer
/// at the cap takes a fresh writer. Unset, the row runs as is.
fn under_struct_mutant<T>(f: impl FnOnce() -> T) -> T {
    use crate::differential::{with_client_mutant, ClientMutant};
    let m = std::env::var("MPC_STRUCT_MUTANT");
    println!("MPC_STRUCT_MUTANT={}", m.as_deref().unwrap_or("(unset)"));
    match m.as_deref() {
        Ok("cap-unchecked") => with_client_mutant(ClientMutant::CapUnchecked, f),
        Ok(other) => panic!("MPC_STRUCT_MUTANT={other}: not a mutant this module plants"),
        Err(_) => f(),
    }
}

// ---------- the marks follow the writers that can still mint ----------

/// The park of a person-device writer in the rows below: every tick (31 minutes) passes it.
const PARK_MS: u64 = 1_000;

/// The rows' config at the writers cap 1, where everybody shares by design: every person's
/// connection is a handle under the shared writer, and a person's tab with a device key holds a
/// row of this load's person-device writers.
fn shared_config() -> Config {
    let mut cfg = config(LIMIT);
    cfg.writers_max = 1;
    cfg.reuse_person_writers = true;
    cfg.person_writer_park_ms = PARK_MS;
    cfg.reuse_agent_clients = false;
    cfg
}

impl Fx {
    /// A restart under `cfg`: what the old process held in memory (the person-device rows of the
    /// load among it) is gone.
    fn restart_with(&mut self, cfg: Config) {
        let _ = self.mgr.release();
        self.mgr = SessionManager::new(self.store.clone(), self.host.clone(), cfg);
    }
    /// The doc's owned writers (owner rows), and how many of them are the kit's own.
    fn owned(&self, s: &Session) -> (usize, usize) {
        let owners = self.store.clients_of(doc_id(s)).unwrap();
        let kit = owners
            .iter()
            .filter(|(_, p)| p.starts_with(RESERVED_PID_PREFIX))
            .count();
        (owners.len(), kit)
    }
    /// The tags of the retired marks that aren't an owned writer's.
    fn unowned_marks(&self, s: &Session) -> Vec<WriterTag> {
        let owners: std::collections::BTreeSet<WriterTag> = self
            .store
            .clients_of(doc_id(s))
            .unwrap()
            .iter()
            .filter_map(|(c, _)| WriterTag::of(*c))
            .collect();
        mark_tags(s)
            .into_iter()
            .filter(|t| !owners.contains(t))
            .collect()
    }
    /// The outside participant's tag, once it has a writer.
    fn external_tag(&self, s: &Session) -> Option<WriterTag> {
        let c = self
            .store
            .client_owned_by(doc_id(s), EXTERNAL_PID)
            .unwrap()?;
        WriterTag::of(c)
    }
}

/// A person's tab on a device (person-writer reuse).
fn tab(s: &Session, pid: &str, device: &str) -> Joined {
    let p = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
    s.join_with(p, Stay::Held, &JoinOptions::new().device(device))
        .unwrap()
}

/// `c` adds a slide under a key it mints, then deletes it and takes the delete off its stack:
/// the key, its element deleted and nothing holding it.
fn add_and_delete(s: &Session, c: ConnId, title: &str) -> Key {
    let x = s.mint_key(c, SLIDES, "s").unwrap();
    add(s, c, &x, title).unwrap();
    delete(s, c, SLIDES, &x).unwrap();
    forget_top(s, c);
    x
}

/// The retired marks, by key.
fn marks(s: &Session) -> BTreeMap<String, Value> {
    map_of(s, MARKS)
        .into_iter()
        .filter(|(k, _)| k.starts_with(crate::mint::MARK_PREFIX))
        .collect()
}

/// The tags the retired marks are for.
fn mark_tags(s: &Session) -> std::collections::BTreeSet<WriterTag> {
    marks(s)
        .keys()
        .filter_map(|k| crate::mint::mark_tag(k))
        .collect()
}

/// Each pack's (root, prefix) pairs: a writer's marks are at most one per pair.
fn pairs() -> usize {
    let pack = Slides {
        opt_in: true,
        untagged: false,
    };
    pack.tagged_keys().iter().map(|(_, p)| p.len()).sum()
}

fn n_of(k: &Key) -> u64 {
    TaggedKey::parse(k).unwrap().n()
}

/// The retired marks stay within the writers that can still mint, where everybody shares
/// (`Config::writers_max` 1): 3 people with a device key visit 50 times each (a tab that adds a
/// slide, deletes it and closes, released or dropped and parked past the expiry, so the next
/// tab is re-let the same handle), and 50 people with no device key come and go, each a fresh
/// handle (a third of them still present at the tick that follows). A drop pass runs after each
/// round. At every pass:
///
/// - the load's person-device rows stay at 3: a person's next tab takes the row its last one
///   held, never a new one;
/// - the marks are at most (owned writers + present members + 3) × the (root, prefix) pairs: a
///   gone handle's mark folds at the next drop;
/// - the owned writers that aren't the kit's stay within the cap: a newcomer at the cap shares.
///
/// Prints the numbers at each pass and the most each reached.
#[test]
fn retired_marks_stay_within_the_writers_cap() {
    const ROW: &str = "row marks-cap";
    const PEOPLE: usize = 3;
    const VISITS: usize = 50;
    under_struct_mutant(|| {
        for col in cols() {
            let mut f = fx("marks-cap", col);
            f.restart_with(shared_config());
            let s = f.open();
            let pairs = pairs();
            let mut stayed: Option<ConnId> = None;
            let (mut most_rows, mut most_marks, mut most_bound) = (0, 0, 0);
            for v in 0..VISITS {
                for p in 0..PEOPLE {
                    let t = tab(&s, &format!("person{p}"), "laptop");
                    add_and_delete(&s, t.conn, "p");
                    match (v + p) % 2 {
                        0 => assert!(s.release(t.conn).unwrap()),
                        _ => assert!(s.leave(t.conn).unwrap()),
                    }
                }
                let w = person(&s, &format!("walker{v}"));
                add_and_delete(&s, w, "w");
                // a third of them are still here at the pass, and go after it
                if v % 3 == 0 {
                    stayed = Some(w);
                } else {
                    assert!(s.leave(w).unwrap());
                }
                f.tick();
                let rows = s.person_writers_for_tests().unwrap().len();
                let present = s.member_clients_for_tests().unwrap().len();
                let (owned, kit) = f.owned(&s);
                let n = marks(&s).len();
                let bound = (owned + present + PEOPLE) * pairs;
                println!(
                    "MARKS-CAP {col:?} pass {v}: drops {}, person-device rows {rows}, owned \
                     {owned} ({kit} the kit's), present {present}, pairs {pairs}, marks {n}, \
                     bound {bound}",
                    f.drops()
                );
                most_rows = most_rows.max(rows);
                most_marks = most_marks.max(n);
                most_bound = most_bound.max(bound);
                assert!(
                    rows <= PEOPLE,
                    "{ROW}: {col:?}: pass {v}: {rows} person-device rows for {PEOPLE} people"
                );
                assert!(
                    n <= bound,
                    "{ROW}: {col:?}: pass {v}: {n} marks, past the bound {bound} = (owned \
                     {owned} + present {present} + {PEOPLE}) x {pairs} pairs"
                );
                assert!(
                    owned - kit <= 1,
                    "{ROW}: {col:?}: pass {v}: {} owned writers not the kit's, past the cap 1",
                    owned - kit
                );
                // the walker that stayed through the pass goes after it
                if let Some(w) = stayed.take() {
                    assert!(s.leave(w).unwrap());
                }
            }
            println!(
                "MARKS-CAP {col:?}: {VISITS} rounds of {PEOPLE} people and a walker: drops {}, \
                 most person-device rows {most_rows}, most marks {most_marks} (bound at most \
                 {most_bound})",
                f.drops()
            );
            assert!(f.drops() > 0, "{ROW}: {col:?}: no drop");
        }
    })
}

/// After a reload the marks fold back to the owned writers': two people's tabs (device keys)
/// each drop a slide's key, and a walker's too while it is still here, so the drop marks the
/// three handles. The doc reloads; the load's handles are gone (their rows were never written),
/// so at the first drop after it every mark left is an owned writer's, at most owned × pairs.
#[test]
fn marks_fold_back_to_the_owned_writers_after_a_reload() {
    const ROW: &str = "row fold";
    for col in cols() {
        let mut f = fx("fold", col);
        f.restart_with(shared_config());
        let s = f.open();
        for p in ["ana", "bea"] {
            let t = tab(&s, p, "laptop");
            add_and_delete(&s, t.conn, p);
            assert!(s.leave(t.conn).unwrap());
        }
        let w = person(&s, "walker");
        add_and_delete(&s, w, "w");
        f.tick();
        assert!(f.drops() == 1, "{ROW}: {col:?}: no drop before the reload");
        let (owned, _) = f.owned(&s);
        let before = f.unowned_marks(&s);
        println!(
            "FOLD {col:?}: before the reload: owned {owned}, marks {}, of tags not owned \
             {before:?}",
            marks(&s).len()
        );
        assert!(
            !before.is_empty(),
            "{ROW}: {col:?}: no mark of a handle before the reload: {:?}",
            marks(&s)
        );
        drop(s);
        f.restart_with(shared_config());
        let s = f.open();
        let w = person(&s, "walker2");
        add_and_delete(&s, w, "w2");
        assert!(s.leave(w).unwrap());
        f.tick();
        assert!(f.drops() == 2, "{ROW}: {col:?}: no drop after the reload");
        let (owned, _) = f.owned(&s);
        let after = marks(&s).len();
        let left = f.unowned_marks(&s);
        println!(
            "FOLD {col:?}: the first drop after the reload: owned {owned}, pairs {}, marks \
             {after}, of tags not owned {left:?}",
            pairs()
        );
        assert!(
            left.is_empty() && after <= owned * pairs(),
            "{ROW}: {col:?}: {after} marks after the reload's first drop (owned {owned} x {} \
             pairs); marks of tags that can't mint: {left:?}",
            pairs()
        );
    }
}

/// A person's next tab re-let the same handle never mints a dropped key: the tab adds two
/// slides, deletes them and closes (parked); a drop takes them (the handle may still be handed
/// out, so marked), and another drop follows. After the park the person's next tab gets the same
/// id, and mints past the dropped keys.
#[test]
fn a_re_let_handle_never_mints_a_dropped_key() {
    const ROW: &str = "row re-let";
    for col in cols() {
        let mut f = fx("re-let", col);
        f.restart_with(shared_config());
        let s = f.open();
        let t1 = tab(&s, "ana", "laptop");
        assert!(t1.shared_writer, "control: {col:?}: the tab shares");
        let gone = [
            add_and_delete(&s, t1.conn, "a"),
            add_and_delete(&s, t1.conn, "b"),
        ];
        assert!(s.leave(t1.conn).unwrap());
        f.tick();
        assert!(f.drops() == 1, "{ROW}: {col:?}: no drop");
        for x in &gone {
            assert_eq!(state(&s, SLIDES, x), ElemState::Unknown, "{ROW}: {col:?}");
        }
        // another drop, by somebody else's churn
        let w = person(&s, "walker");
        add_and_delete(&s, w, "w");
        assert!(s.leave(w).unwrap());
        f.tick();
        assert!(f.drops() == 2, "{ROW}: {col:?}: no second drop");
        let t2 = tab(&s, "ana", "laptop");
        assert_eq!(
            t2.client, t1.client,
            "control: {col:?}: the next tab is re-let the same handle"
        );
        let y = s.mint_key(t2.conn, SLIDES, "s").unwrap();
        let high = gone.iter().map(n_of).max().unwrap();
        println!("RE-LET {col:?}: dropped {gone:?}, then the re-let tab minted {y}");
        assert!(
            n_of(&y) > high && !gone.contains(&y),
            "{ROW}: {col:?}: the re-let tab minted {y}, a dropped key's number ({gone:?})"
        );
        assert!(add(&s, t2.conn, &y, "c").is_ok(), "{ROW}: {col:?}");
    }
}

/// An app's save holding a dropped key of a tag with no mark is re-keyed under the outside
/// participant, never put back under its old key. Two arms, at the writers cap 1:
/// - **unmarked:** a walker (a handle of its own, no device key) adds a slide, the file is
///   written, it deletes it and goes; the drop marks nothing for it;
/// - **folded:** the walker is still here at the drop (marked), goes, and the next drop folds
///   its mark.
#[test]
fn a_save_holding_an_unmarked_dropped_key_is_rekeyed() {
    const ROW: &str = "row save-rekey";
    for col in cols() {
        for folded in [false, true] {
            let arm = if folded { "folded" } else { "unmarked" };
            let mut f = fx("save-rekey", col);
            f.restart_with(shared_config());
            let s = f.open();
            let w = person(&s, "walker");
            let x = s.mint_key(w, SLIDES, "s").unwrap();
            add(&s, w, &x, "A").unwrap();
            s.flush(w).unwrap();
            let old = fs::read(f.path()).unwrap();
            assert!(String::from_utf8_lossy(&old).contains(x.as_str()));
            delete(&s, w, SLIDES, &x).unwrap();
            forget_top(&s, w);
            let tag = TaggedKey::parse(&x).unwrap().tag();
            if !folded {
                assert!(s.leave(w).unwrap());
            }
            f.tick();
            assert!(f.drops() == 1, "{ROW}: {col:?} {arm}: no drop");
            if folded {
                assert!(
                    mark_tags(&s).contains(&tag),
                    "{ROW}: {col:?} {arm}: no mark while the walker is here"
                );
                assert!(s.leave(w).unwrap());
                let w2 = person(&s, "walker2");
                add_and_delete(&s, w2, "w2");
                assert!(s.leave(w2).unwrap());
                f.tick();
                assert!(f.drops() == 2, "{ROW}: {col:?} {arm}: no second drop");
            }
            assert!(
                !mark_tags(&s).contains(&tag),
                "{ROW}: {col:?} {arm}: the walker's mark stayed: {:?}",
                marks(&s)
            );
            let tmp = f.path().with_file_name(".app.tmp");
            fs::write(&tmp, &old).unwrap();
            fs::rename(&tmp, f.path()).unwrap();
            let r = s.file_changed();
            assert!(r.is_ok(), "{ROW}: {col:?} {arm}: not re-keyed: {r:?}");
            let now = slides(&s);
            let ext = f.external_tag(&s);
            println!("SAVE-REKEY {col:?} {arm}: dropped {x}; after the save {now:?}");
            assert!(
                now.len() == 1
                    && now[0].0 != x
                    && now[0].1 == "A"
                    && TaggedKey::parse(&now[0].0).map(|t| t.tag()) == ext,
                "{ROW}: {col:?} {arm}: not re-keyed under the outside participant ({ext:?}): \
                 the slides are {now:?} (dropped {x})"
            );
            assert_eq!(state(&s, SLIDES, &x), ElemState::Unknown);
        }
    }
}

/// The one mark a save reads, the outside participant's own: a save re-keys a dropped slide
/// under the outside participant (`x2`), the file is written with it, `x2` is deleted and
/// dropped (the outside participant's writer is owned, so marked), and an app saves the file
/// holding `x2` again: it comes back under a fresh key, never as `x2`.
#[test]
fn a_save_holding_the_outside_participants_dropped_key_is_rekeyed() {
    const ROW: &str = "row save-own";
    for col in cols() {
        let f = fx("save-own", col);
        let s = f.open();
        let ana = person(&s, "ana");
        let x = s.mint_key(ana, SLIDES, "s").unwrap();
        add(&s, ana, &x, "A").unwrap();
        s.flush(ana).unwrap();
        let old = fs::read(f.path()).unwrap();
        delete(&s, ana, SLIDES, &x).unwrap();
        forget_top(&s, ana);
        f.tick();
        assert!(f.drops() == 1, "{ROW}: {col:?}: no drop");
        let save = |bytes: &[u8]| {
            let tmp = f.path().with_file_name(".app.tmp");
            fs::write(&tmp, bytes).unwrap();
            fs::rename(&tmp, f.path()).unwrap();
            s.file_changed()
        };
        save(&old).unwrap();
        let x2 = match slides(&s).as_slice() {
            [(k, t)] if *k != x && t == "A" => k.clone(),
            other => panic!("{ROW}: {col:?}: the first save wasn't re-keyed: {other:?}"),
        };
        let ext = f
            .external_tag(&s)
            .expect("the outside participant has a writer");
        assert_eq!(TaggedKey::parse(&x2).map(|t| t.tag()), Some(ext));
        s.flush(ana).unwrap();
        let held = fs::read(f.path()).unwrap();
        assert!(String::from_utf8_lossy(&held).contains(x2.as_str()));
        delete(&s, ana, SLIDES, &x2).unwrap();
        forget_top(&s, ana);
        f.tick();
        assert!(f.drops() == 2, "{ROW}: {col:?}: no second drop");
        assert!(
            mark_tags(&s).contains(&ext),
            "{ROW}: {col:?}: no mark for the outside participant: {:?}",
            marks(&s)
        );
        let r = save(&held);
        assert!(r.is_ok(), "{ROW}: {col:?}: not re-keyed: {r:?}");
        let now = slides(&s);
        println!("SAVE-OWN {col:?}: dropped {x2}; after the save {now:?}");
        assert!(
            now.len() == 1 && now[0].0 != x2 && now[0].0 != x && now[0].1 == "A",
            "{ROW}: {col:?}: not re-keyed: the slides are {now:?} (dropped {x2})"
        );
        assert_eq!(state(&s, SLIDES, &x2), ElemState::Unknown);
    }
}

/// A `kit:counters` change (the counters an outside save lowered put back, `counters_back`, a
/// member-less change committed as an outside save is) whose call took the doc before a commit
/// failed at the disk and commits after the store's reopen (`store/group.rs`, the rollback
/// epoch): the call's first write runs what another thread does as it begins (the flush fails at
/// the disk, the store is reopened). Refused `MPC-E526` by the store, and nothing of the change
/// in the store, the kit participant's owner row neither. Plant: `commit-skips-epoch` caught at
/// the refusal.
#[test]
fn a_late_counters_commit_is_refused() {
    use crate::store::power_loss::PowerLoss;
    use crate::store::{steps, CommitDurability, Step, StoreSettings};
    let mut f = fx("late-counters", Col::Yrs);
    let layer = PowerLoss::default();
    let grouped = CommitDurability::grouped(1024, 10_000).unwrap();
    let settings = StoreSettings::DEFAULT.with_commit_durability(grouped);
    let _ = f.mgr.release();
    let path = f.dir.join("late.redb");
    f.store = Arc::new(DocStore::open_on_backend_for_tests(layer.clone(), path, settings).unwrap());
    f.mgr = manager(&f.store, &f.host, LIMIT);
    let s = f.open();
    let a = agent(&s, "a", None);
    for _ in 0..3 {
        mint_plain(&s, a, ver(&s)).unwrap();
    }
    assert!(
        f.store.durable_through() < f.store.commits(),
        "control: a change waits for the disk"
    );
    let at = Arc::new(AtomicU64::new(0));
    {
        let (store, layer, at) = (f.store.clone(), layer.clone(), at.clone());
        steps::at(Step::Checked, move || {
            layer.fail_next_sync();
            assert!(
                store.flush().is_err(),
                "control: the flush failed at the disk"
            );
            store.reopen_in_place().unwrap();
            at.store(store.commits(), Ordering::SeqCst);
        });
    }
    let now = f.host.now_ms();
    let late = {
        let mut g = s.lock().unwrap();
        let back = vec![(COUNTERS.to_owned(), "n".to_owned(), Value::str("9"))];
        s.counters_back(&mut g, back, now)
    };
    assert!(steps::ran(), "control: the call reached its first write");
    let shown = late.as_ref().map_err(|e| e.report().id().to_owned());
    println!(
        "LATE-COMMIT-ROW counters: the change after the reopen: {shown:?}; commits {} at the reopen, {} after",
        at.load(Ordering::SeqCst),
        f.store.commits()
    );
    assert!(
        late.as_ref().is_err_and(|e| e.report().id() == "MPC-E526"),
        "row: the late commit of the counters change is refused MPC-E526: {shown:?}"
    );
    assert_eq!(
        f.store.commits(),
        at.load(Ordering::SeqCst),
        "row: nothing of the late counters change is in the store"
    );
    assert_eq!(
        f.store.client_owned_by(doc_id(&s), COUNTERS_PID).unwrap(),
        None,
        "row: no owner row of the late counters change is in the store"
    );
}
