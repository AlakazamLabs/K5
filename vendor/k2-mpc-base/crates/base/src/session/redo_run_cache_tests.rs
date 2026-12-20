//! A redo entry's run (undo spec v1.20, U17) beside v1.19's cache (U6, `live/steps.rs`): a redo
//! right after its own undo applies whether its step's regions were held, let go and rebuilt on
//! the session's lock, or rebuilt and planned off it.
//!
//! An undo of one step keeps its entry's run as a cache with the step's regions: let go with them
//! and rebuilt with them (read back to right after the step's own change, carried through
//! nothing). An undo of several steps (one change) keeps each entry's run beside the cache while
//! the run holds, counted with the regions kept for good (`undo_held_bytes`); when the run ends,
//! by another person's change or the person's own new edit, those copies go.
//!
//! Every row runs on each engine a doc can be made on (the columns, [`cols`]):
//!
//! - [`a_run_let_go_is_rebuilt_and_redone`]: one person's two lines in mid-text and at the end of
//!   the doc, the same word changed twice, and two people typing lines in blocks; undone one step
//!   at a time and as one request; with every step's regions held, let go as it is pushed
//!   (rebuilt on the lock), and let go and rebuilt and planned off the lock. Every redo right
//!   after its own undo applies, the text is back as typed, and the push check found every run's
//!   rebuild as held.
//! - [`the_run_ends_and_its_copies_go`]: the held bytes are back to what they were before the run
//!   once it ends, by another person's edit or the person's own; no copy is kept after it; while
//!   it holds, at most one copy an entry of a redo stack of at most `undo_depth` entries.
//! - [`a_run_rebuilt_otherwise_is_kept_for_good`]: the push check's control: a run rebuilt
//!   otherwise than held is found, counted, and kept for good; the redo still applies.
//!
//! Plant (`MPC_BETA_PLANT`, `crate::beta_plant`): `run-copy-kept-after-run` (a kept copy not let
//! go when its run ends) fails [`the_run_ends_and_its_copies_go`] at its held-bytes assert.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::live::steps::for_tests::{self, KEEP_CARRIED_WITH_RUN, RUN_REBUILD_DIFFERS};
use super::undo::Made;
use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore};
use crate::text::diff::Hunk;

struct H {
    now: AtomicU64,
}

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;

/// The host's keys (a build with the native engine): per doc, two values derived from its id.
#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _doc: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &str| {
            let mut m = b"host master".to_vec();
            m.extend_from_slice(label.as_bytes());
            m.extend_from_slice(&id.bytes());
            crate::hash::sha256(&m)
        };
        Some(crate::NativeKeys::new(at("digest"), at("secret")))
    }
}

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
    #[cfg(feature = "native")]
    Native,
}

/// Every column this build has: Yrs, and with feature `native` the native engine.
fn cols() -> Vec<Col> {
    let yrs = [Col::Yrs];
    #[cfg(feature = "native")]
    return yrs.into_iter().chain([Col::Native]).collect();
    #[cfg(not(feature = "native"))]
    yrs.to_vec()
}

impl Col {
    fn opts(self) -> OpenOptions {
        #[cfg(feature = "native")]
        if self == Col::Native {
            return OpenOptions::new().engine(DocEngine::Native);
        }
        OpenOptions::new()
    }
}

fn config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        ..Config::default()
    }
}

/// The byte bound's cases: every step's regions held; every step's let go as it is pushed (a
/// bound of one byte: rebuilt on the lock when used); and let go, rebuilt and planned off the
/// lock.
fn bounds() -> Vec<(&'static str, Config)> {
    vec![
        ("held", config()),
        (
            "let go, rebuilt on the lock",
            Config {
                undo_max_bytes: 1,
                ..config()
            },
        ),
        (
            "let go, rebuilt and planned off the lock",
            Config {
                undo_max_bytes: 1,
                undo_rebuild_locked_max: 0,
                undo_plan_locked_max: 0,
                ..config()
            },
        ),
    ]
}

/// `m` with the host's native keys ([`Keys`]) in a build with the native engine.
#[cfg(feature = "native")]
fn with_keys(m: SessionManager) -> SessionManager {
    m.with_native_keys(Arc::new(Keys))
}

/// `m` as it is: a build without the native engine has no keys to give.
#[cfg(not(feature = "native"))]
fn with_keys(m: SessionManager) -> SessionManager {
    m
}

struct Fx {
    dir: PathBuf,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A store and a manager of their own (configured `c`), and doc `a.md` made from `seed` on
/// `col`'s engine.
fn doc(tag: &str, seed: &str, col: Col, c: Config) -> (Fx, Arc<Session>) {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-redo-run-cache-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // the history details on: a step an undo or a redo made is held by its change, and the
    // byte bound can let its regions go (off, it keeps them in memory: `undo_rebuild_tests`)
    let on = crate::store::StoreSettings::DEFAULT.with_history_details(true);
    let store = Arc::new(DocStore::open_with(dir.join("docs.redb"), on).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
    });
    let mgr = with_keys(SessionManager::new(store, host, c));
    let key = DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    };
    let s = mgr
        .open_with(Arc::new(MD), &key, Some(seed.as_bytes()), &col.opts())
        .unwrap();
    (Fx { dir, mgr }, s)
}

fn person(pid: &str) -> Participant {
    Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab")
}

fn text(s: &Session, c: ConnId) -> String {
    s.read(c).unwrap().text_by_root[0].1.clone()
}

/// `c` types `t` at byte `at`.
fn typed(s: &Session, c: ConnId, at: usize, t: &str) {
    replaced(s, c, at, at, t);
}

/// `c` replaces bytes `at..end` with `t`.
fn replaced(s: &Session, c: ConnId, at: usize, end: usize, t: &str) {
    let e = Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: at,
            end,
            insert: t.into(),
        }],
    };
    s.edit(c, vec![e], None).unwrap();
}

/// How a person's steps are undone and redone: one step a request, or all as one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    OneByOne,
    OneRequest,
}

/// `c` undoes `n` steps in `shape`: each request applies.
fn undone(s: &Session, c: ConnId, n: usize, shape: Shape, what: &str) {
    match shape {
        Shape::OneByOne => {
            for i in 0..n {
                let o = s.undo(c, 1).unwrap();
                assert!(
                    matches!(o, UndoOutcome::Applied { steps: 1, .. }),
                    "{what}: undo {i} of {n}: {o:?}"
                );
            }
        }
        Shape::OneRequest => {
            let o = s.undo(c, n).unwrap();
            assert!(
                matches!(o, UndoOutcome::Applied { steps, .. } if steps == n),
                "{what}: the undo of {n} steps: {o:?}"
            );
        }
    }
}

/// `c` redoes `n` steps in `shape`, right after their undo: each request applies (U17's run).
fn redone(s: &Session, c: ConnId, n: usize, shape: Shape, what: &str) {
    match shape {
        Shape::OneByOne => {
            for i in 0..n {
                let o = s.redo(c, 1).unwrap();
                assert!(
                    matches!(o, UndoOutcome::Applied { steps: 1, .. }),
                    "row: {what}: redo {i} of {n}, right after its own undo, applies: {o:?}"
                );
            }
        }
        Shape::OneRequest => {
            let o = s.redo(c, n).unwrap();
            assert!(
                matches!(o, UndoOutcome::Applied { steps, .. } if steps == n),
                "row: {what}: the redo of {n} steps, right after their undo, applies: {o:?}"
            );
        }
    }
}

/// The runs `pid`'s redo entries hold after their undo in `shape` under bound `bound`: one an
/// entry, each a cache with its step's regions (one step a request; let go with them under a
/// bound that lets every step's go), or kept beside the cache (an undo of several steps).
fn runs_after_undo(s: &Session, pid: &str, n: usize, shape: Shape, bound: &str, what: &str) {
    let want = match (shape, bound) {
        (Shape::OneRequest, _) => "kept",
        (Shape::OneByOne, "held") => "cache",
        (Shape::OneByOne, _) => "let go",
    };
    assert_eq!(
        s.runs_for_tests(pid).unwrap(),
        vec![want; n],
        "control: {what}: the redo entries' runs after the undo"
    );
}

/// This thread's counts of the kit's loops set to nothing (`loop_work!`).
fn reset_work() {
    crate::differential::take_loop_work();
}

/// The run copies kept beside their steps' carried regions since [`reset_work`]
/// (`undo.run.copied`).
fn run_copies() -> u64 {
    let work = crate::differential::take_loop_work();
    work.get("undo.run.copied").copied().unwrap_or(0)
}

/// `copied` run copies (since the undos began) against `pid`'s redo entries that keep their
/// regions for good ([`Made::Held`]): one owner by the cache (U17, v1.20) keeps a copy beside a
/// step's carried regions only there, one each.
fn copies_after_undo(s: &Session, pid: &str, copied: u64, what: &str) {
    let steps = s.steps_for_tests(pid).unwrap();
    let held = steps.iter().filter(|x| x.0 && x.2 == Made::Held).count() as u64;
    assert_eq!(
        copied, held,
        "row: {what}: a run copy beside its step's regions only where the step keeps them for \
         good ({held} such)"
    );
}

/// The case's end: the text back as typed, and the push check found every run's rebuild as
/// held.
fn back_as_typed(s: &Session, c: ConnId, as_typed: &str, what: &str) {
    assert_eq!(
        text(s, c),
        as_typed,
        "row: {what}: the text is back as typed"
    );
    assert_eq!(
        s.status().unwrap().undo_step_mismatches,
        0,
        "row: {what}: the push check found every step and run rebuilt as held"
    );
}

/// One person's two lines, typed in mid-text or at the end of the doc (in reading order or each
/// above the last), undone and redone one by one and as one request, under every bound: every
/// redo right after its own undo applies, and the text is back as typed. Where the bound lets
/// every step's regions go, an undo of one step lets its entry's run go with them, and the redo
/// rebuilds it (on the lock, or off it): before the meeting of the run with the cache that redo
/// read the run let go as none. Then one person changing the same word twice (the first redo puts
/// back elements of its own inside the second's window: its run is read by root, as the undo
/// left it), and two people typing lines at the top in blocks, one undoing all of theirs and
/// redoing them.
#[test]
fn a_run_let_go_is_rebuilt_and_redone() {
    let lines = [
        ("mid-text, in reading order", "x\ny\n", [2, 4]),
        ("mid-text, each above the last", "x\ny\n", [2, 2]),
        ("at the end, each above the last", "x\n", [2, 2]),
        ("at the end, in reading order", "x\n", [2, 4]),
    ];
    let shapes = [Shape::OneByOne, Shape::OneRequest];
    let mut ran = 0;
    for col in cols() {
        for (bound, c) in bounds() {
            for shape in shapes {
                for &(case, seed, at) in &lines {
                    let what = format!("{col:?}, {bound}, {shape:?}, two lines {case}");
                    let (_f, s) = doc("two", seed, col, c.clone());
                    let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
                    typed(&s, cy, at[0], "a\n");
                    typed(&s, cy, at[1], "b\n");
                    let as_typed = text(&s, cy);
                    reset_work();
                    undone(&s, cy, 2, shape, &what);
                    copies_after_undo(&s, "cy", run_copies(), &what);
                    runs_after_undo(&s, "cy", 2, shape, bound, &what);
                    redone(&s, cy, 2, shape, &what);
                    back_as_typed(&s, cy, &as_typed, &what);
                    ran += 1;
                }
                // one person changes the same word twice: the first redo puts back elements of
                // its own inside the window the second's undo left (its run read by root)
                let what = format!("{col:?}, {bound}, {shape:?}, the same word changed twice");
                let (_f, s) = doc("same", "x two y\n", col, c.clone());
                let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
                replaced(&s, cy, 2, 5, "2");
                replaced(&s, cy, 2, 3, "II");
                let as_typed = text(&s, cy);
                assert_eq!(as_typed, "x II y\n", "{what}: as typed");
                reset_work();
                undone(&s, cy, 2, shape, &what);
                copies_after_undo(&s, "cy", run_copies(), &what);
                assert_eq!(text(&s, cy), "x two y\n", "{what}: both undone");
                runs_after_undo(&s, "cy", 2, shape, bound, &what);
                redone(&s, cy, 2, shape, &what);
                back_as_typed(&s, cy, &as_typed, &what);
                ran += 1;
                // two people, each typing N lines at the top, in blocks
                const N: usize = 4;
                for cy_first in [true, false] {
                    let order = if cy_first {
                        "cy's first"
                    } else {
                        "dee's first"
                    };
                    let what = format!("{col:?}, {bound}, {shape:?}, block typing, {order}");
                    let (_f, s) = doc("blocks", "# T\n", col, c.clone());
                    let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
                    let dee = s.join(person("dee"), Stay::Held).unwrap().conn;
                    for turn in 0..2 * N {
                        let cy_turn = (turn < N) == cy_first;
                        let (who, name) = if cy_turn { (cy, "cy") } else { (dee, "dee") };
                        typed(&s, who, 0, &format!("{name} {turn}\n"));
                    }
                    let as_typed = text(&s, cy);
                    reset_work();
                    undone(&s, cy, N, shape, &what);
                    copies_after_undo(&s, "cy", run_copies(), &what);
                    assert!(!text(&s, cy).contains("cy "), "{what}: cy's lines undone");
                    runs_after_undo(&s, "cy", N, shape, bound, &what);
                    redone(&s, cy, N, shape, &what);
                    back_as_typed(&s, cy, &as_typed, &what);
                    ran += 1;
                }
            }
        }
    }
    assert_eq!(
        ran,
        cols().len() * bounds().len() * shapes.len() * (lines.len() + 3),
        "every case ran"
    );
}

/// The run's held part (U17, v1.20; `undo_held_bytes`): an undo of two steps as one request
/// keeps both entries' runs beside the cache while the run holds, one copy an entry, on a redo
/// stack of at most `undo_depth` entries; an undo of one step a request keeps them in the cache
/// (nothing held). Once the run ends, by another person's edit or the person's own new edit,
/// the held bytes are what they were before the run and no copy is kept. The lines are apart
/// (no step touches another's window: nothing else is held).
#[test]
fn the_run_ends_and_its_copies_go() {
    let depth = config().undo_depth;
    let mut ran = 0;
    for col in cols() {
        for shape in [Shape::OneByOne, Shape::OneRequest] {
            for end in ["another person's edit", "their own new edit"] {
                let what = format!("{col:?}, {shape:?}, the run ended by {end}");
                let (_f, s) = doc("ends", "x\ny\nz\n", col, config());
                let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
                let dee = s.join(person("dee"), Stay::Held).unwrap().conn;
                typed(&s, cy, 2, "a\n");
                typed(&s, cy, 6, "b\n");
                assert_eq!(text(&s, cy), "x\na\ny\nb\nz\n", "{what}: typed apart");
                let before = s.status().unwrap().undo_held_bytes;
                reset_work();
                undone(&s, cy, 2, shape, &what);
                copies_after_undo(&s, "cy", run_copies(), &what);
                let during = s.status().unwrap().undo_held_bytes;
                let runs = s.runs_for_tests("cy").unwrap();
                let kept = runs.iter().filter(|r| **r == "kept").count();
                assert!(
                    kept <= runs.len() && runs.len() <= depth,
                    "row: {what}: one kept copy an entry at most, {depth} entries: {runs:?}"
                );
                match shape {
                    Shape::OneRequest => {
                        assert_eq!(kept, 2, "control: {what}: both runs' copies kept");
                        assert!(
                            during > before,
                            "row: {what}: the kept copies count while the run holds: \
                             {during} after {before}"
                        );
                    }
                    Shape::OneByOne => {
                        assert_eq!(runs, ["cache", "cache"], "control: {what}: runs cached");
                        assert_eq!(
                            during, before,
                            "row: {what}: a run in the cache is not counted held"
                        );
                    }
                }
                match end {
                    "another person's edit" => typed(&s, dee, 0, "q\n"),
                    _ => typed(&s, cy, 0, "n\n"),
                }
                assert_eq!(
                    s.status().unwrap().undo_held_bytes,
                    before,
                    "row: {what}: the held bytes are back to what they were before the run"
                );
                let runs = s.runs_for_tests("cy").unwrap();
                assert!(
                    runs.iter().all(|r| *r == "off"),
                    "row: {what}: no run is kept after it ends: {runs:?}"
                );
                ran += 1;
            }
        }
    }
    assert_eq!(ran, cols().len() * 4, "every case ran");
}

/// The push check covers a run's rebuild (U17, v1.20): with the switch that taints a rebuilt
/// run, the undo's push finds it rebuilt otherwise than held, counts it, and keeps the run for
/// good (not let go with its step's regions, under a bound that lets every step's go); the
/// next undo's run, without the switch, is let go. Both redos still apply, and the text is back
/// as typed.
#[test]
fn a_run_rebuilt_otherwise_is_kept_for_good() {
    let mut ran = 0;
    for col in cols() {
        let what = format!("{col:?}, a run rebuilt otherwise");
        let c = Config {
            undo_max_bytes: 1,
            ..config()
        };
        let (_f, s) = doc("differs", "x\ny\n", col, c);
        let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
        typed(&s, cy, 2, "a\n");
        typed(&s, cy, 4, "b\n");
        let as_typed = text(&s, cy);
        for_tests::with(&RUN_REBUILD_DIFFERS, || {
            undone(&s, cy, 1, Shape::OneByOne, &what)
        });
        assert_eq!(
            s.status().unwrap().undo_step_mismatches,
            1,
            "row: {what}: the push check finds the run rebuilt otherwise than held"
        );
        assert_eq!(
            s.runs_for_tests("cy").unwrap(),
            ["kept"],
            "row: {what}: the run is kept for good, not let go with its step's regions"
        );
        undone(&s, cy, 1, Shape::OneByOne, &what);
        assert_eq!(
            s.runs_for_tests("cy").unwrap(),
            ["kept", "let go"],
            "control: {what}: the next undo's run is let go with its step's regions"
        );
        redone(&s, cy, 2, Shape::OneByOne, &what);
        assert_eq!(
            text(&s, cy),
            as_typed,
            "row: {what}: the text is back as typed"
        );
        ran += 1;
    }
    assert_eq!(ran, cols().len(), "every case ran");
}

/// A step that keeps its regions for good ([`Made::Held`]: two steps of one request that touched
/// each other's windows, `abcdef` typed and `cd` replaced) keeps both copies, its carried regions
/// and its run, each counted (`undo.run.copied`); the redo of both still applies, and the text is
/// back as typed.
#[test]
fn an_entangled_step_keeps_both_copies_counted() {
    let mut ran = 0;
    for col in cols() {
        let what = format!("{col:?}, two steps of one request that touched");
        let (_f, s) = doc("entangled", "0 \n", col, config());
        let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
        typed(&s, cy, 2, "abcdef");
        replaced(&s, cy, 4, 6, "XY");
        let as_typed = text(&s, cy);
        assert_eq!(as_typed, "0 abXYef\n", "{what}: as typed");
        reset_work();
        undone(&s, cy, 2, Shape::OneRequest, &what);
        let copied = run_copies();
        let steps = s.steps_for_tests("cy").unwrap();
        let held = steps.iter().filter(|x| x.0 && x.2 == Made::Held).count();
        assert_eq!(held, 2, "control: {what}: both steps keep their regions");
        assert_eq!(copied, 2, "row: {what}: each one's run copy counted");
        redone(&s, cy, 2, Shape::OneRequest, &what);
        back_as_typed(&s, cy, &as_typed, &what);
        ran += 1;
    }
    assert_eq!(ran, cols().len(), "every case ran");
}

/// The answers of `cy`'s run that another person's edit ends mid-way: three lines apart typed,
/// all undone in `shape`, one redone (on the run), `dee`'s edit at the top (the run ends with
/// two steps still undone), the other two redone in `shape`; then the text.
fn ended_mid_way(col: Col, c: Config, shape: Shape) -> Vec<String> {
    let (_f, s) = doc("mid-way", "x\ny\nz\n", col, c);
    let cy = s.join(person("cy"), Stay::Held).unwrap().conn;
    let dee = s.join(person("dee"), Stay::Held).unwrap().conn;
    typed(&s, cy, 2, "a\n");
    typed(&s, cy, 6, "b\n");
    typed(&s, cy, 10, "c\n");
    let kind = |o: UndoOutcome| match o {
        UndoOutcome::Applied { steps, .. } => format!("applied {steps}"),
        o => format!("{o:?}"),
    };
    let mut out = Vec::new();
    match shape {
        Shape::OneByOne => {
            for _ in 0..3 {
                out.push(kind(s.undo(cy, 1).unwrap()));
            }
        }
        Shape::OneRequest => out.push(kind(s.undo(cy, 3).unwrap())),
    }
    out.push(kind(s.redo(cy, 1).unwrap()));
    typed(&s, dee, 0, "q\n");
    out.push(text(&s, cy));
    match shape {
        Shape::OneByOne => {
            for _ in 0..2 {
                out.push(kind(s.redo(cy, 1).unwrap()));
            }
        }
        Shape::OneRequest => out.push(kind(s.redo(cy, 2).unwrap())),
    }
    out.push(text(&s, cy));
    out
}

/// The run ends mid-way (another person's edit while two of the person's steps are still
/// undone): the steps that let their carried regions go beside their runs are rebuilt from the
/// store when the redo needs them, and every answer, and the text, is the held twin's (a twin
/// that keeps the carried regions beside each run and carries them with every change); under
/// every bound, one step a request and one request.
#[test]
fn the_run_ended_mid_way_answers_as_held() {
    let mut ran = 0;
    for col in cols() {
        for (bound, c) in bounds() {
            for shape in [Shape::OneByOne, Shape::OneRequest] {
                let what = format!("{col:?}, {bound}, {shape:?}, the run ended mid-way");
                let cache = ended_mid_way(col, c.clone(), shape);
                let mut held = Vec::new();
                for_tests::with(&KEEP_CARRIED_WITH_RUN, || {
                    held = ended_mid_way(col, c.clone(), shape)
                });
                assert!(
                    held.iter().filter(|a| a.starts_with("applied")).count() >= 2,
                    "control: {what}: the held twin's undos and redo applied: {held:?}"
                );
                assert_eq!(cache, held, "row: {what}: every answer is the held twin's");
                ran += 1;
            }
        }
    }
    assert_eq!(ran, cols().len() * bounds().len() * 2, "every case ran");
}
