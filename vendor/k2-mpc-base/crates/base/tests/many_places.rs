//! One edit of many places: what its loops take grows with the places, never with their square.
//!
//! A replace-all in the app's editor is one edit with a hunk per place, and the session is locked
//! while it is applied. Every loop of the session such an edit, its undo or its redo runs over
//! something besides its own place counts its steps (`differential::take_loop_work`): the same
//! change with four times the places, in a text four times as long, must take at most about four
//! times the steps of each, and copy at most about four times the bytes (the engine's included: what
//! the thread asks the allocator for). Counted, so it is the same on every machine. Each change is
//! checked against the text it must leave.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::differential::{in_store, take_loop_work};
use k2_mpc_base::session::{
    AuditEvent, Config, ConnId, EditOptions, Host, Participant, ParticipantKind, Rights, Session,
    SessionError, SessionManager, Stay, TextFilePack, UndoOutcome,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::{apply, Hunk};
use k2_mpc_base::Edit;

thread_local! {
    /// Bytes asked for by the change but the store, and by the store, by the size asked for (its
    /// power of two).
    static ASKED: Cell<[[u64; 40]; 2]> = const { Cell::new([[0; 40]; 2]) };
}

/// The system allocator, counting the bytes this thread asks for: what a change copies, whoever
/// copies it (the engine too, which has no counters of the kit's).
struct Counting;

fn asked(n: usize) {
    let _ = ASKED.try_with(|a| {
        let mut by = a.get();
        by[usize::from(in_store())][(usize::BITS - n.leading_zeros()) as usize] += n as u64;
        a.set(by);
    });
}

// SAFETY: every call is the system allocator's own; the count is a thread's cell, which never
// allocates
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        asked(l.size());
        System.alloc(l)
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        asked(l.size());
        System.alloc_zeroed(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        asked(new);
        System.realloc(p, l, new)
    }
}

#[global_allocator]
static A: Counting = Counting;

const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1_000, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Doc {
    _mgr: SessionManager,
    /// The store file.
    file: PathBuf,
    s: Arc<Session>,
    people: Vec<ConnId>,
    text: String,
}

/// A doc of `text` in a fresh store, a file type of `limit` bytes, a person's undo holding `undo`
/// bytes.
fn open(text: &str, limit: usize, undo: usize) -> Doc {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("k2mb-many-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    open_in(&dir.join("d.redb"), "many.md", text, limit, undo)
}

/// [`open`], the doc at `path` in the store file `file` (a store that may hold others).
fn open_in(file: &Path, path: &str, text: &str, limit: usize, undo: usize) -> Doc {
    let store = Arc::new(DocStore::open(file).unwrap());
    let host = Arc::new(H(AtomicU64::new(1_000_000)));
    let mut c = Config::default();
    c.idle_leave_ms = u64::MAX / 4;
    c.undo_max_bytes = undo;
    // the sampled check of an undo step as it is pushed reads the store when its count comes
    // round: a cost of its own, measured apart (`manyplaces-rebuild`), never inside a row's
    c.undo_check_every = 0;
    let mgr = SessionManager::new(store, host, c);
    let key = DocKey {
        space: "ws".into(),
        path: path.into(),
    };
    let pack = Arc::new(TextFilePack::new("markdown", limit));
    let s = mgr.open(pack, &key, Some(text.as_bytes())).unwrap();
    let people = ["pat", "robin"].map(|p| {
        let who = Participant::new(p, p, "#2563eb", ParticipantKind::Person, "tab");
        s.join(who, Stay::Held).unwrap().conn
    });
    Doc {
        _mgr: mgr,
        file: file.to_owned(),
        s,
        people: people.to_vec(),
        text: text.to_owned(),
    }
}

/// `n` units of "wwww, THE AND." and a line break after every third: the words are lower case, so
/// the upper-case ones are found only where they were put.
fn text(n: usize) -> String {
    let mut s = String::new();
    for k in 0..n {
        let mut v = k * 7_919 + 12_345;
        for _ in 0..4 {
            s.push(char::from(b'a' + (v % 26) as u8));
            v /= 26;
        }
        s.push_str(", THE AND.");
        s.push(if k % 3 == 2 { '\n' } else { ' ' });
    }
    s
}

/// Every `from` in `text` replaced by `to`.
fn all(text: &str, from: &str, to: &str) -> Vec<Hunk> {
    text.match_indices(from)
        .map(|(start, m)| Hunk {
            start,
            end: start + m.len(),
            insert: to.into(),
        })
        .collect()
}

/// Per change: its steps by loop, the bytes asked for ([`ASKED`]), and whether the store file grew.
type Steps = BTreeMap<&'static str, (BTreeMap<&'static str, u64>, [[u64; 40]; 2], bool)>;

/// At the kit's own undo limit (4 MiB a person): how many of a person's two steps of `n` places
/// it keeps. Every one (U6, v1.19): a step over the limit lets its regions go and keeps its
/// change's number.
fn steps_kept_at_the_default(n: usize) -> usize {
    let t0 = text(n);
    let d = open(&t0, 64 << 20, Config::default().undo_max_bytes);
    let pat = d.people[0];
    let edit = |hunks: Vec<Hunk>| {
        vec![Edit::Text {
            root: ROOT.into(),
            hunks,
        }]
    };
    let hs = all(&t0, "THE", "THAT");
    let t1 = apply(&t0, &hs);
    d.s.edit(pat, edit(hs), None).unwrap();
    d.s.edit(pat, edit(all(&t1, "AND", "OR")), None).unwrap();
    d.s.undo_depths("pat").unwrap().0
}
impl Doc {
    fn step(
        &mut self,
        steps: &mut Steps,
        name: &'static str,
        f: impl FnOnce(&Session),
        want: &str,
    ) {
        let size = || std::fs::metadata(&self.file).unwrap().len();
        let before = size();
        take_loop_work();
        ASKED.set([[0; 40]; 2]);
        f(&self.s);
        let asked = ASKED.get();
        let work = take_loop_work();
        let grew = size() > before;
        println!("MANY-PLACES {name}: {work:?}");
        steps.insert(name, (work, asked, grew));
        let got = self.s.read(self.people[0]).unwrap().text_by_root[0]
            .1
            .clone();
        assert_eq!(got.len(), want.len(), "{name}: the text's length");
        assert!(got == want, "{name}: the text");
        self.text = got;
    }
}

fn undo(s: &Session, conn: ConnId, n: usize) {
    match s.undo(conn, n).unwrap() {
        UndoOutcome::Applied { steps, skipped, .. } => {
            assert_eq!((steps, skipped.len()), (n, 0), "undone whole")
        }
        o => panic!("not undone: {o:?}"),
    }
}

/// Every kind of change of `n` places, each counted, in a fresh store; or with `again`, a second
/// doc in that store file (one a run made: its file already grown). Returns the store file too.
fn run(n: usize, again: Option<&Path>) -> (Steps, PathBuf) {
    let mut steps = Steps::new();
    let t0 = text(n);
    // at the kit's own undo limit: a step over it keeps its change's number and is rebuilt when
    // it is undone (U6, v1.19)
    let bytes = Config::default().undo_max_bytes;
    let mut d = match again {
        None => open(&t0, 64 << 20, bytes),
        Some(file) => open_in(file, "again.md", &t0, 64 << 20, bytes),
    };
    let (pat, robin) = (d.people[0], d.people[1]);
    let edit = |hunks: &[Hunk]| {
        vec![Edit::Text {
            root: ROOT.into(),
            hunks: hunks.to_vec(),
        }]
    };
    // a word by a longer one: each hunk stands between spaces
    let hs = all(&t0, "THE", "THAT");
    assert_eq!(hs.len(), n, "control: a hunk a place");
    let t1 = apply(&t0, &hs);
    d.step(
        &mut steps,
        "words",
        |s| drop(s.edit(pat, edit(&hs), None).unwrap()),
        &t1,
    );
    // at the version before, as someone's editor sends what they did meanwhile; the new
    // characters are part of words someone else wrote, which are rewritten whole
    let hs = all(&t0, ",", ";;");
    let t2 = apply(&t1, &all(&t1, ",", ";;"));
    let base = d.s.status().unwrap().version - 1;
    let late = |s: &Session| {
        let r = s.edit_at_base(robin, ROOT, base, hs, &EditOptions::new());
        assert_eq!(r.unwrap().hunks.len(), n, "control: a hunk a place");
    };
    d.step(
        &mut steps,
        "words rewritten, at an older version",
        late,
        &t2,
    );
    // undone with the other's change made since, and done again
    let t3 = apply(&t2, &all(&t2, "THAT", "THE"));
    d.step(&mut steps, "undo", |s| undo(s, pat, 1), &t3);
    let redo = |s: &Session| {
        let r = s.redo(pat, 1).unwrap();
        assert!(matches!(r, UndoOutcome::Applied { steps: 1, .. }), "{r:?}");
    };
    d.step(&mut steps, "redo", redo, &t2);
    // two steps in one request
    let hs = all(&t2, "AND", "OR");
    let t4 = apply(&t2, &hs);
    d.step(
        &mut steps,
        "another",
        |s| drop(s.edit(pat, edit(&hs), None).unwrap()),
        &t4,
    );
    d.step(&mut steps, "undo of two", |s| undo(s, pat, 2), &t3);
    // the whole text as one: someone else's many changes lie inside it
    let hs = [Hunk {
        start: 0,
        end: t3.len(),
        insert: t0.clone(),
    }];
    d.step(
        &mut steps,
        "all of it",
        |s| drop(s.edit(pat, edit(&hs), None).unwrap()),
        &t0,
    );
    let hs = all(&t0, "AND", "OR");
    let t5 = apply(&t0, &hs);
    d.step(
        &mut steps,
        "inside it",
        |s| drop(s.edit(robin, edit(&hs), None).unwrap()),
        &t5,
    );
    // the blank after every comma taken out, at the version before the other's change: a late
    // deletion that joins two words, which the session asks about place by place
    let base = d.s.status().unwrap().version - 1;
    let blanks = |t: &str| -> Vec<Hunk> {
        let commas = t.match_indices(", ").map(|(at, _)| at + 1);
        commas
            .map(|at| Hunk {
                start: at,
                end: at + 1,
                insert: String::new(),
            })
            .collect()
    };
    let hs = blanks(&t0);
    let t6 = apply(&t5, &blanks(&t5));
    let late = |s: &Session| {
        let r = s.edit_at_base(pat, ROOT, base, hs, &EditOptions::new());
        assert_eq!(r.unwrap().hunks.len(), n, "control: a hunk a place");
    };
    d.step(
        &mut steps,
        "blanks taken out, at an older version",
        late,
        &t6,
    );
    (steps, d.file.clone())
}

#[test]
fn many_places_cost_their_number_and_never_its_square() {
    let (small, large) = (run(800, None), run(3_200, None));
    let mut bad = Vec::new();
    let mut loops = 0;
    for (name, (work, _, _)) in &large.0 {
        for (l, n) in work {
            let before = small.0[name].0.get(l).copied().unwrap_or(0);
            loops += 1;
            // four times the places: four times the steps, and a little for a search among more
            // of them; the square would be sixteen
            if *n > 6 * before + 400 {
                bad.push(format!("{name}: {l}: {before} steps, then {n}"));
            }
        }
    }
    assert!(loops > 10, "control: the loops are counted ({loops})");
    assert!(
        bad.is_empty(),
        "row: steps that grow faster than the places:\n{}",
        bad.join("\n")
    );
}

#[test]
fn a_refusal_for_size_comes_before_the_work() {
    let t0 = text(1_000);
    let d = open(&t0, t0.len() + 999, Config::default().undo_max_bytes);
    take_loop_work();
    let edits = vec![Edit::Text {
        root: ROOT.into(),
        hunks: all(&t0, "THE", "THAT"),
    }];
    let r = d.s.edit(d.people[0], edits, None);
    let work = take_loop_work();
    println!("MANY-PLACES refused: {work:?}");
    assert!(
        matches!(r, Err(SessionError::LiveFileCap { .. })),
        "control: one byte too many is refused: {r:?}"
    );
    assert_eq!(d.s.read(d.people[0]).unwrap().text_by_root[0].1, t0);
    assert!(
        work.is_empty(),
        "row: refused before any of the work: {work:?}"
    );
}

/// What a change asks the allocator for, the engine's copies included: the session's and the
/// engine's part, and the store's (one transaction, and a compaction's) apart, at three sizes.
#[test]
fn a_changes_bytes_grow_with_its_places() {
    let sizes = [400, 1_600, 6_400];
    let runs = sizes.map(|n| run(n, None));
    for n in sizes {
        let kept = steps_kept_at_the_default(n);
        println!(
            "MANY-BYTES at the kit's default undo limit, {n} places: {kept} of a person's 2 steps kept, {} dropped",
            2 - kept
        );
        assert_eq!(
            kept, 2,
            "row: at the default undo limit no step of {n} places is dropped"
        );
    }
    let sum = |by: &[u64; 40]| by.iter().sum::<u64>();
    let mut bad = Vec::new();
    for name in runs[0].0.keys() {
        for (part, what) in ["the rest", "the store"].iter().enumerate() {
            let n: Vec<u64> = runs.iter().map(|r| sum(&r.0[name].1[part])).collect();
            let times = |k: usize| n[k + 1] as f64 / n[k].max(1) as f64;
            println!(
                "MANY-BYTES {what}: {name}: {n:?} at {sizes:?} places: {:.1} times, then {:.1}",
                times(0),
                times(1)
            );
            // the rest (the session and the engine): about four times for four times the places
            if part == 0 && n.windows(2).any(|w| w[1] > 6 * w[0]) {
                bad.push(format!("{name}: {what}: {n:?}"));
            }
            // the store: what it writes is what the session made (the change's record and log row,
            // its provenance rows), each page copied once in its transaction, and a compaction's
            // snapshot when one is due; it asks for pages in steps of a power of two, so from one
            // size to the next it jumps and flattens (a step, not a curve). Bounded by the rest at
            // the same size, twice it and a megabyte: a square in the store passes that bound as the
            // places grow, a page step doesn't
            if part == 1 {
                for (k, (s, r)) in runs
                    .iter()
                    .enumerate()
                    .map(|(k, r)| (k, (sum(&r.0[name].1[1]), sum(&r.0[name].1[0]))))
                {
                    if s <= 2 * r + (1 << 20) {
                        continue;
                    }
                    // over it in a step that grew the store file: the store's database copies its
                    // page allocator's state as the file takes a new region (buffers of 64 KiB to
                    // 1 MiB, about 10 MB at these sizes), once per region, in whichever change
                    // first needs it. The same changes again in the same store, its file grown
                    // already, must be within the bound in that step, without growing it
                    if !runs[k].0[name].2 {
                        bad.push(format!("{name}: {what}: {n:?}, over twice the rest"));
                        continue;
                    }
                    let (again, _) = run(sizes[k], Some(&runs[k].1));
                    let (s2, r2) = (sum(&again[name].1[1]), sum(&again[name].1[0]));
                    let grew = again[name].2;
                    println!(
                        "MANY-BYTES the store: {name} at {}: {s} as the store file grew; the same changes again in that store: {s2} (twice the rest and a megabyte: {}), the file grew: {grew}",
                        sizes[k],
                        2 * r2 + (1 << 20)
                    );
                    if grew || s2 > 2 * r2 + (1 << 20) {
                        bad.push(format!(
                            "{name}: {what} at {}: {s} as the file grew, {s2} again",
                            sizes[k]
                        ));
                    }
                }
            }
        }
        for (r, size) in runs.iter().zip(sizes) {
            let by = &r.0[name].1[1];
            let large: Vec<String> = (16..40)
                .filter(|&k| by[k] > 0)
                .map(|k| format!("{}K: {}K", (1u64 << k) >> 10, by[k] >> 10))
                .collect();
            println!(
                "MANY-BYTES   the store at {size}, by size asked for: {}",
                large.join(", ")
            );
        }
    }
    assert!(
        bad.is_empty(),
        "row: bytes that grow faster than the places:\n{}",
        bad.join("\n")
    );
}
