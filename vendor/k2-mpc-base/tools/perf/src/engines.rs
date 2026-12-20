//! The two engines beside each other: the kit on the native engine and on Yrs, the same doc and
//! the same typing, judged on the native engine's bars (`tools/perf/engines.sh` runs it; native
//! build only).
//!
//!   k2-mpc-perf engines-grow --engine native|yrs --chars N --out DIR
//!   k2-mpc-perf engines --engine native|yrs --chars N --run K --fixture DIR --work DIR --tsv FILE
//!     [--edits 4000] [--opens 10]
//!   k2-mpc-perf engines-doc (the same arguments; the `native,nosync` build)
//!   k2-mpc-perf engines-prof (as `engines`, no `--tsv`; the `native,hooks` build)
//!   k2-mpc-perf engines-judge --tsv FILE --sizes 10000,100000,1000000 --runs R
//!     [--lower none|mean|p95|memory]
//!
//! **The doc** (`engines-grow`): N characters in lines of about 64, written through the session by
//! four people and four agents taking turns, one line a change: four in five a new line at a
//! random place, one in five a line replaced, so the doc has a history and many runs. The seed
//! is fixed: both engines get the same changes. A tick every 25 changes (a native doc is cut at
//! its cadence).
//!
//! **The typing:** one person, one character a change, the caret moved to another line every 40;
//! 400 to warm up, then `--edits` timed one by one.
//!
//! **One run** is two processes on a copy of the doc each.
//!
//! - `engines-doc`: the kit's doc alone, loaded from the store as a session loads it, edited in a
//!   loop with no session and no commit between two edits: the engine's work, warm. Its one row
//!   is `doc_edit`.
//! - `engines`: through a session, with a tick every 25 edits outside the timing (the write-back,
//!   the native cut), on commits in groups (`CommitDurability::grouped(32, 100)`: most don't wait
//!   for the disk). `edit`: the whole `Session::edit` call less its store commit; `engine_edit`:
//!   the engine's part of it (the kit's `edit_as` timer), after the rest of another change and
//!   its commit rather than after another edit of the doc. Then a quarter as many with every
//!   commit waiting for the disk (the kit's default): `*_after_save`, and `commit_after_save`, the
//!   commits. Then `--opens` more `open`s and `join`s. Times in ns.
//!   `mem_window`: the process's anonymous memory (`RssAnon`) over what it had before the store was
//!   opened, the mean of a read every 50 timed edits after the first quarter of the first pass;
//!   `mem_counted`: the requested heap bytes over the same base at the last of them (no allocator
//!   in it); `text_index`: what the session reports its texts' indexes hold (in both figures).
//!
//! **Where an edit's time goes** (`engines-prof`, printed, judged on nothing): the first pass again in
//! the kit's test-hook build, whose `prof!` spans time each step of `Session::edit`. `part=` lines are
//! the steps that don't overlap, and add up to `whole` but for `uncovered_pct`; `inside=` lines are
//! within one of them.
//!
//! **The bars** (`engines-judge`, on the medians of the runs, native at every size): the engine's,
//! `doc_edit` with a mean of at most 25 µs and a p95 of at most 1 ms, and `mem_window` at most 1 MiB
//! over Yrs's; and two targets of the kit's own (`set=kit-target`): the whole session edit, `edit`,
//! with a p95 of at most 1 ms, and `text_index` at most 1% of the text. It exits 1 past any of them,
//! and 2 for a missing run or one short of its samples. Yrs is printed beside, with each figure's
//! spread over the runs, and judged on nothing; so are the other rows. The mean's bar is absolute
//! and was set for one class of CPU (a Xeon E-2236): the CPU is printed, and a slower one can miss
//! it. `--lower BAR` is the control: that bar lowered under any honest figure, so the judge must
//! fail there and only there.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use k2_mpc_base::session::{
    ConnId, NativeKeysFor, OpenOptions, Participant, ParticipantKind, Session, SessionManager,
    Stay, TextFilePack,
};
use k2_mpc_base::store::{CommitDurability, DocKey, DocStore, StoreSettings};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::timers::{self, Path as Timer};
#[cfg(feature = "nosync")]
use k2_mpc_base::Doc;
use k2_mpc_base::{Edit, NativeDocId, NativeKeys};

use crate::pastemem::Keys;
use crate::{alloc, copy_dir, die, Args, PerfHost, Rng, ROOT};

const LIMIT: usize = 16 << 20;
/// A line's bytes, its newline among them.
const LINE: usize = 64;
const PEOPLE: usize = 4;
const WRITERS: usize = 8;
/// Keystrokes before the caret moves.
const CARET: u64 = 40;
/// Changes between ticks.
const TICK: u64 = 25;
const WARM: u64 = 400;
const MEM_EVERY: u64 = 50;

/// The bars.
const MEAN_NS: u64 = 25_000;
const P95_NS: u64 = 1_000_000;
const MEM_OVER: i64 = 1 << 20;
/// The whole session edit at [`P95_NS`]: the kit's own target, not a bar of the engine.
const KIT_TARGET: &str = "edit_p95";
/// The live text's index at most 1% of the text: the kit's own too.
const INDEX_TARGET: &str = "text_index";

/// The doc's text as the harness knows it: each line's length (the calls need only offsets).
struct Lines(Vec<usize>);

impl Lines {
    fn start(&self, n: usize) -> usize {
        self.0[..n].iter().sum()
    }
    fn len(&self) -> usize {
        self.0.iter().sum()
    }
}

/// The last native doc a session asked the host's keys for: `doc` opens it again without one.
static ASKED: Mutex<Option<NativeDocId>> = Mutex::new(None);

/// The harness's key service, noting who asked.
struct Noting;

impl NativeKeysFor for Noting {
    fn keys(&self, doc: &DocKey, id: &NativeDocId) -> Option<NativeKeys> {
        *ASKED.lock().expect("one thread") = Some(*id);
        Keys.keys(doc, id)
    }
}

struct Open {
    host: Arc<PerfHost>,
    mgr: SessionManager,
    s: Arc<Session>,
    conns: Vec<ConnId>,
    open_ns: u64,
    join_ns: Vec<u64>,
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "d.md".into(),
    }
}

fn ns(t: Instant) -> u64 {
    u64::try_from(t.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn engine(a: &Args) -> bool {
    match a.s("engine").as_str() {
        "native" => true,
        "yrs" => false,
        e => die(&format!("--engine native|yrs, got {e}")),
    }
}

fn open(dir: &Path, native: bool, d: CommitDurability, writers: usize) -> Open {
    let host = Arc::new(PerfHost {
        now: AtomicU64::new(clock_of(dir)),
    });
    let t = Instant::now();
    let settings = StoreSettings::DEFAULT.with_commit_durability(d);
    let store = DocStore::open_with(dir.join("docs.redb"), settings)
        .unwrap_or_else(|e| die(&format!("store: {e:?}")));
    let store = Arc::new(store);
    let mut config = crate::config();
    config.native_beta = true;
    let mgr =
        SessionManager::new(store.clone(), host.clone(), config).with_native_keys(Arc::new(Noting));
    let mut opts = OpenOptions::new();
    if native {
        opts = opts.engine(k2_mpc_base::session::DocEngine::Native);
    }
    let key = key();
    let s = mgr
        .open_file_with(
            Arc::new(TextFilePack::new("markdown", LIMIT)),
            &key,
            &dir.join("files").join("d.md"),
            &dir.join("files"),
            &opts,
        )
        .unwrap_or_else(|e| die(&format!("open: {e:?}")));
    let open_ns = ns(t);
    let id = store.find(&key).ok().flatten();
    let stamp = id.and_then(|id| store.meta(id).ok()).map(|m| m.engine);
    if stamp.as_ref().map(|e| e.starts_with("yrs")) != Some(!native) {
        die(&format!(
            "the doc is on {stamp:?}, not the engine asked for"
        ));
    }
    let (mut conns, mut join_ns) = (Vec::new(), Vec::new());
    for i in 0..writers {
        let kind = if i < PEOPLE {
            ParticipantKind::Person
        } else {
            ParticipantKind::Agent
        };
        let pid = format!("p{i}");
        let who = Participant::new(pid.clone(), pid, "#123456", kind, "tab");
        let t = Instant::now();
        let j = s
            .join(who, Stay::Held)
            .unwrap_or_else(|e| die(&format!("join: {e:?}")));
        join_ns.push(ns(t));
        conns.push(j.conn);
    }
    Open {
        host,
        mgr,
        s,
        conns,
        open_ns,
        join_ns,
    }
}

/// One change of one text hunk.
fn change(start: usize, end: usize, insert: String) -> Vec<Edit> {
    vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk { start, end, insert }],
    }]
}

impl Open {
    fn edit(&self, who: usize, edits: Vec<Edit>) {
        if let Err(e) = self.s.edit(self.conns[who], edits, None) {
            die(&format!("edit: {e:?}"));
        }
    }
    /// Two seconds later on the host's clock: idle, so the write-back and a due cut run.
    fn tick(&self) -> usize {
        self.host.now.fetch_add(2_000, Ordering::SeqCst);
        let r = self.mgr.tick();
        let r = r.unwrap_or_else(|e| die(&format!("tick: {e:?}")));
        if !r.errors.is_empty() {
            die(&format!("tick: {:?}", r.errors));
        }
        r.native_cuts.len()
    }
    fn text_len(&self) -> usize {
        let r = self.s.read(self.conns[0]);
        let r = r.unwrap_or_else(|e| die(&format!("read: {e:?}")));
        r.text_by_root[0].1.len()
    }
    fn close(self, dir: &Path) {
        drop(self.s);
        if let Err(e) = self.mgr.release() {
            die(&format!("release: {e:?}"));
        }
        let now = self.host.now.load(Ordering::SeqCst) + 1;
        std::fs::write(dir.join("clock"), now.to_string()).expect("clock");
    }
}

/// The host's clock as the last open of this doc left it.
fn clock_of(dir: &Path) -> u64 {
    std::fs::read_to_string(dir.join("clock"))
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000)
}

fn grouped() -> CommitDurability {
    CommitDurability::grouped(32, 100).unwrap_or_else(|e| die(&format!("grouped: {e:?}")))
}

pub fn grow(a: &Args) {
    let native = engine(a);
    let chars = a.u("chars", 10_000) as usize;
    let dir = PathBuf::from(a.s("out"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("files")).expect("out dir");
    std::fs::write(dir.join("files").join("d.md"), "# Plan\n").expect("file");
    let t = Instant::now();
    let o = open(&dir, native, grouped(), WRITERS);
    let mut rng = Rng::new(a.u("seed", 1));
    let mut lines = Lines(vec!["# Plan\n".len()]);
    let (mut total, mut changes, mut cuts) = (lines.len(), 0u64, 0);
    while total + LINE <= chars {
        let who = rng.below(WRITERS);
        let mut line = format!("{changes} by p{who} ");
        while line.len() < LINE - 1 {
            line.push((b'a' + (rng.next() % 26) as u8) as char);
        }
        line.push('\n');
        let n = rng.range(1, lines.0.len() + 1);
        let at = lines.start(n);
        if rng.below(5) == 0 && n < lines.0.len() {
            o.edit(who, change(at, at + lines.0[n], line));
        } else {
            o.edit(who, change(at, at, line));
            lines.0.insert(n, LINE);
            total += LINE;
        }
        changes += 1;
        if changes.is_multiple_of(TICK) {
            cuts += o.tick();
        }
    }
    if o.text_len() != total {
        die("the text isn't what the changes made");
    }
    cuts += o.tick();
    o.close(&dir);
    let sizes: Vec<String> = lines.0.iter().map(ToString::to_string).collect();
    std::fs::write(dir.join("lines"), sizes.join("\n")).expect("lines");
    println!(
        "ENGINES-GROW engine={} chars={total} lines={} changes={changes} native_cuts={cuts} wall_s={}",
        a.s("engine"),
        lines.0.len(),
        t.elapsed().as_secs()
    );
}

/// The process's anonymous memory in bytes, read without allocating.
fn rss_anon() -> u64 {
    let mut buf = [0u8; 8192];
    let n = std::fs::File::open("/proc/self/status")
        .and_then(|mut f| f.read(&mut buf))
        .unwrap_or(0);
    let key = b"RssAnon:";
    let at = buf[..n].windows(key.len()).position(|w| w == key);
    let Some(at) = at else {
        die("no RssAnon in /proc/self/status (Linux only)")
    };
    let digits = buf[at + key.len()..n]
        .iter()
        .skip_while(|b| !b.is_ascii_digit())
        .take_while(|b| b.is_ascii_digit());
    digits.fold(0, |x, b| x * 10 + u64::from(b - b'0')) * 1024
}

/// One person typing: one character a change, the caret moved every [`CARET`].
struct Caret {
    lines: Lines,
    rng: Rng,
    line: usize,
    at: usize,
    keys: u64,
}

impl Caret {
    fn new(dir: &Path, run: u64) -> Self {
        let lines = std::fs::read_to_string(dir.join("lines")).expect("lines");
        let lines = lines.lines().map(|l| l.parse().expect("lines"));
        Self {
            lines: Lines(lines.collect()),
            rng: Rng::new(0x7e0 + run),
            line: 0,
            at: 0,
            keys: 0,
        }
    }
    fn next(&mut self) -> Vec<Edit> {
        if self.keys.is_multiple_of(CARET) {
            self.line = self.rng.below(self.lines.0.len());
            // inside the line, before its newline
            let inside = self.rng.below(self.lines.0[self.line]);
            self.at = self.lines.start(self.line) + inside;
        }
        let ch = (b'a' + (self.rng.next() % 26) as u8) as char;
        let edits = change(self.at, self.at, ch.to_string());
        self.at += 1;
        self.keys += 1;
        self.lines.0[self.line] += 1;
        edits
    }
}

/// The calls of one pass through a session.
struct Typed {
    /// Per timed call: the engine's edit, the store's commit, the call.
    v: Vec<(u64, u64, u64)>,
    cuts: usize,
    tick_ns: u64,
}

impl Typed {
    fn new(cap: u64) -> Self {
        Self {
            v: Vec::with_capacity(cap as usize),
            cuts: 0,
            tick_ns: 0,
        }
    }
    fn key(&mut self, o: &Open, caret: &mut Caret, timed: bool) {
        let edits = caret.next();
        let read = || {
            let (edit, commit) = (Timer::EditAs, Timer::CommitStore);
            (timers::read(edit), timers::read(commit))
        };
        let (e0, c0) = read();
        let t = Instant::now();
        o.edit(0, edits);
        let wall = ns(t);
        let (e1, c1) = read();
        if (e1.0 - e0.0, c1.0 - c0.0) != (1, 1) {
            die("a keystroke is one engine edit and one commit");
        }
        if timed {
            self.v.push((e1.1 - e0.1, c1.1 - c0.1, wall));
        }
        if caret.keys.is_multiple_of(TICK) {
            let t = Instant::now();
            self.cuts += o.tick();
            self.tick_ns += ns(t);
        }
    }
}

struct Out {
    head: String,
    tsv: std::fs::File,
}

impl Out {
    fn new(a: &Args) -> Self {
        let mut tsv = std::fs::OpenOptions::new();
        let tsv = tsv.create(true).append(true).open(a.s("tsv"));
        Self {
            head: format!("{}\t{}\t{}", a.s("engine"), a.s("chars"), a.u("run", 1)),
            tsv: tsv.expect("tsv"),
        }
    }
    fn row(&mut self, row: &str, v: &mut [u64]) {
        v.sort_unstable();
        let n = v.len();
        if n == 0 {
            die(&format!("{row}: no samples"));
        }
        let q = |q: f64| v[((q * n as f64).ceil() as usize).clamp(1, n) - 1];
        let mean = v.iter().sum::<u64>() / n as u64;
        let (p50, p95) = (q(0.5), q(0.95));
        writeln!(self.tsv, "{}\t{row}\t{n}\t{mean}\t{p50}\t{p95}", self.head).expect("tsv");
    }
}

/// A copy of the fixture in `--work`.
fn fixture(a: &Args) -> PathBuf {
    let dir = PathBuf::from(a.s("work"));
    copy_dir(Path::new(&a.s("fixture")), &dir);
    dir
}

pub fn run(a: &Args) {
    let native = engine(a);
    let dir = fixture(a);
    let edits = a.u("edits", 4_000);
    let mut out = Out::new(a);
    let mut caret = Caret::new(&dir, a.u("run", 1));
    timers::reset();
    timers::set_enabled(true);

    // commits in groups: few changes wait for the disk
    let mut w = Typed::new(edits);
    let (rss0, live0) = (rss_anon(), alloc::live());
    let o = open(&dir, native, grouped(), 1);
    let (mut opens, mut joins) = (vec![o.open_ns], o.join_ns.clone());
    if o.text_len() != caret.lines.len() {
        die("the fixture's text isn't the one its lines say");
    }
    for _ in 0..WARM {
        w.key(&o, &mut caret, false);
    }
    let (mut mem, mut mem_n, mut counted) = (0u64, 0u64, 0u64);
    let mut index = 0;
    for k in 1..=edits {
        w.key(&o, &mut caret, true);
        if k > edits / 4 && k.is_multiple_of(MEM_EVERY) {
            mem += rss_anon().saturating_sub(rss0);
            mem_n += 1;
            counted = alloc::live().saturating_sub(live0);
            index = o.s.status().map_or(0, |s| s.text_index_bytes);
        }
    }
    if o.text_len() != caret.lines.len() {
        die("the text isn't what the typing made");
    }
    o.close(&dir);

    // every commit waits for the disk
    let mut b = Typed::new(edits / 4);
    let o = open(&dir, native, CommitDurability::Immediate, 1);
    for k in 0..WARM / 4 + edits / 4 {
        b.key(&o, &mut caret, k >= WARM / 4);
    }
    if o.text_len() != caret.lines.len() {
        die("the text isn't what the typing made");
    }
    o.close(&dir);
    for _ in 0..a.u("opens", 10) {
        let o = open(&dir, native, CommitDurability::Immediate, 1);
        opens.push(o.open_ns);
        joins.extend(&o.join_ns);
        o.close(&dir);
    }

    let col = |v: &[(u64, u64, u64)], f: fn(&(u64, u64, u64)) -> u64| v.iter().map(f).collect();
    let edit: fn(&(u64, u64, u64)) -> u64 = |x| x.2.saturating_sub(x.1);
    let mut rows: Vec<(&str, Vec<u64>)> = vec![
        ("engine_edit", col(&w.v, |x| x.0)),
        ("edit", col(&w.v, edit)),
        ("engine_edit_after_save", col(&b.v, |x| x.0)),
        ("edit_after_save", col(&b.v, edit)),
        ("commit_after_save", col(&b.v, |x| x.1)),
        ("open", opens),
        ("join", joins),
        ("mem_window", vec![mem / mem_n.max(1)]),
        ("mem_counted", vec![counted]),
        (INDEX_TARGET, vec![index]),
    ];
    for (row, v) in &mut rows {
        out.row(row, v);
    }
    println!(
        "ENGINES engine={} chars={} run={} typed={} native_cuts={}+{} mem_reads={mem_n} tick_mean_us={}",
        a.s("engine"),
        a.s("chars"),
        a.u("run", 1),
        caret.keys,
        w.cuts,
        b.cuts,
        (w.tick_ns + b.tick_ns) / 1_000 / (caret.keys / TICK)
    );
}

/// The kit's doc alone, opened from the store as a session's is (the `nosync` build).
#[cfg(feature = "nosync")]
pub fn doc(a: &Args) {
    let native = engine(a);
    let dir = fixture(a);
    let edits = a.u("edits", 4_000);
    let mut caret = Caret::new(&dir, a.u("run", 1));
    // a session first, for the id its keys are asked by
    open(&dir, native, CommitDurability::Immediate, 1).close(&dir);
    let store = DocStore::open(dir.join("docs.redb"));
    let store = Arc::new(store.unwrap_or_else(|e| die(&format!("store: {e:?}"))));
    let id = store.find(&key()).expect("find").expect("the doc");
    let schema = k2_mpc_base::session::Pack::schema(&TextFilePack::new("markdown", LIMIT));
    let d = if native {
        let asked = ASKED.lock().expect("one thread").expect("keys asked");
        let keys = Keys.keys(&key(), &asked).expect("keys");
        Doc::native_from_store_for_tests(schema, keys, store.clone(), id)
    } else {
        Doc::from_store(schema, &store.load(id).expect("load"))
    };
    let mut d = d.unwrap_or_else(|e| die(&format!("the doc: {e:?}")));
    let mut v = Vec::with_capacity(edits as usize);
    for k in 0..WARM + edits {
        let e = caret.next();
        let t = Instant::now();
        let r = d.edit_as(0x0012_3456_789a, &e);
        let took = ns(t);
        if !matches!(r, Ok(Some(_))) {
            die(&format!("edit_as: {r:?}"));
        }
        if k >= WARM {
            v.push(took);
        }
    }
    if d.text(ROOT).expect("text").len() != caret.lines.len() {
        die("the text isn't what the typing made");
    }
    Out::new(a).row("doc_edit", &mut v);
}

#[cfg(not(feature = "nosync"))]
pub fn doc(_: &Args) {
    die("engines-doc needs the nosync build");
}

/// One figure over the runs: its median, lowest and highest.
#[derive(Clone, Copy)]
struct Fig {
    mid: u64,
    lo: u64,
    hi: u64,
}

fn fig(mut v: Vec<u64>) -> Fig {
    v.sort_unstable();
    Fig {
        mid: crate::median(&mut v.clone()),
        lo: v[0],
        hi: v[v.len() - 1],
    }
}

/// `(engine, size, row)` to each run's `(samples, mean, p50, p95)`.
type Cells = BTreeMap<(String, u64, String), Vec<[u64; 4]>>;

const ROWS: [&str; 11] = [
    "doc_edit",
    "engine_edit",
    "edit",
    "engine_edit_after_save",
    "edit_after_save",
    "commit_after_save",
    "open",
    "join",
    "mem_window",
    "mem_counted",
    INDEX_TARGET,
];

pub fn judge(a: &Args) {
    let lower = a.s_or("lower", "none");
    if !["none", "mean", "p95", "memory"].contains(&lower.as_str()) {
        die("--lower none|mean|p95|memory");
    }
    let (runs, edits) = (a.u("runs", 5) as usize, a.u("edits", 4_000));
    let mut cells = Cells::new();
    for l in std::fs::read_to_string(a.s("tsv")).expect("tsv").lines() {
        let f: Vec<&str> = l.split('\t').collect();
        let n = |i: usize| f[i].parse().unwrap_or_else(|_| die("tsv: a number"));
        let key = (f[0].to_owned(), n(1), f[3].to_owned());
        cells.entry(key).or_default().push([n(4), n(5), n(6), n(7)]);
    }
    // past a bar of the engine, and past the kit's own target
    let (mut red, mut behind) = (0, 0);
    let mut judged = 0;
    let mut bar = |name: &str, chars: u64, got: Fig, most: i64, unit: &str| {
        judged += 1;
        let ok = i64::try_from(got.mid).unwrap_or(i64::MAX) <= most;
        // every run on the same side of the bar as their median
        let all = (i64::try_from(got.lo).unwrap_or(i64::MAX) <= most) == ok
            && (i64::try_from(got.hi).unwrap_or(i64::MAX) <= most) == ok;
        let kit = [KIT_TARGET, INDEX_TARGET].contains(&name);
        match kit {
            true => behind += usize::from(!ok),
            false => red += usize::from(!ok),
        }
        println!(
            "ENGINES-BAR {} bar={name} set={} chars={chars} native={} ({}..{}) most={most} {unit}{}",
            if ok { "GREEN" } else { "RED" },
            if kit { "kit-target" } else { "engine" },
            got.mid,
            got.lo,
            got.hi,
            if all { "" } else { " (the runs straddle it)" }
        );
    };
    println!("| chars | row | figure | native (lowest..highest) | yrs (lowest..highest) | native / yrs |");
    println!("|---|---|---|---|---|---|");
    for chars in a.list("sizes") {
        let get = |engine: &str, row: &str| {
            let v = cells.get(&(engine.to_owned(), chars, row.to_owned()));
            let v = v.map_or(&[][..], Vec::as_slice);
            let want = if row.ends_with("edit") { edits } else { 1 };
            if v.len() != runs || v.iter().any(|r| r[0] < want) {
                die(&format!(
                    "{engine} {chars} {row}: {} runs of {runs}, or one short of {want} samples",
                    v.len()
                ));
            }
            v.to_vec()
        };
        let of = |v: &[[u64; 4]], i: usize| fig(v.iter().map(|r| r[i]).collect());
        for row in ROWS {
            let (n, y) = (get("native", row), get("yrs", row));
            let figures: &[(&str, usize)] = if row.starts_with("mem") || row == INDEX_TARGET {
                &[("bytes", 1)]
            } else {
                &[("mean ns", 1), ("p50 ns", 2), ("p95 ns", 3)]
            };
            for (name, i) in figures {
                let (n, y) = (of(&n, *i), of(&y, *i));
                println!(
                    "| {chars} | {row} | {name} | {} ({}..{}) | {} ({}..{}) | {:.2} |",
                    n.mid,
                    n.lo,
                    n.hi,
                    y.mid,
                    y.lo,
                    y.hi,
                    n.mid as f64 / y.mid.max(1) as f64
                );
            }
        }
        let low = |b: &str, most: i64, lowered: i64| if lower == b { lowered } else { most };
        let doc = get("native", "doc_edit");
        let mean = low("mean", MEAN_NS as i64, 100);
        bar("doc_edit_mean", chars, of(&doc, 1), mean, "ns");
        let p95 = low("p95", P95_NS as i64, 100);
        bar("doc_edit_p95", chars, of(&doc, 3), p95, "ns");
        bar(KIT_TARGET, chars, of(&get("native", "edit"), 3), p95, "ns");
        let yrs = of(&get("yrs", "mem_window"), 1).mid as i64;
        let mem = low("memory", yrs + MEM_OVER, yrs / 100);
        let native = of(&get("native", "mem_window"), 1);
        bar("live_memory", chars, native, mem, "bytes");
        let index = of(&get("native", INDEX_TARGET), 1);
        bar(INDEX_TARGET, chars, index, chars as i64 / 100, "bytes");
    }
    if judged == 0 {
        die("nothing judged");
    }
    if red + behind > 0 {
        println!(
            "ENGINES-JUDGE RED: of {judged}, {red} past an engine bar and {behind} past a kit target (lowered: {lower})"
        );
        std::process::exit(1);
    }
    println!("ENGINES-JUDGE GREEN: {judged} of {judged} within their bar (lowered: {lower})");
}

/// The spans of one `Session::edit` that don't overlap, in the order they run: their sum is the
/// call, but for what no span covers (printed). A span the kit's `prof!` gives that isn't here is
/// inside one of these, and is printed under its own name.
#[cfg(feature = "hooks")]
const PARTS: [&str; 33] = [
    "session.lock",
    "session.admit",
    "session.normalize",
    "commit.check_edit",
    "session.validate",
    "session.prov_build",
    "session.widen",
    "session.caps",
    "session.engine_edit",
    "session.engine_checks",
    "session.new_text",
    "session.prov_roots",
    "session.prov_apply",
    "session.record",
    "session.claims",
    "session.carry",
    "session.summary",
    "session.install_text",
    "session.revert_stage",
    "commit.store",
    "commit.bind_reverts",
    "commit.bookkeeping",
    "commit.live_view",
    "commit.watch",
    "commit.grid_presence",
    "commit.elem_presence",
    "commit.verb_presence",
    "commit.edited_span",
    "commit.end_claims",
    "commit.activity",
    "commit.compact",
    "commit.view",
    "session.undo_stack",
];

/// Where a keystroke's time goes in a session: the kit's `prof!` spans (the `hooks` build), as
/// the mean per call over `--edits` calls of the typing, commits in groups.
#[cfg(feature = "hooks")]
pub fn prof(a: &Args) {
    use k2_mpc_base::differential::profile_take;
    let native = engine(a);
    let dir = fixture(a);
    let edits = a.u("edits", 4_000);
    let mut caret = Caret::new(&dir, a.u("run", 1));
    let o = open(&dir, native, grouped(), 1);
    let mut sum: BTreeMap<&'static str, (u64, f64)> = BTreeMap::new();
    let mut wall = 0;
    for k in 0..WARM + edits {
        let e = caret.next();
        profile_take();
        let t = Instant::now();
        o.edit(0, e);
        let took = ns(t);
        let spans = profile_take();
        if k >= WARM {
            wall += took;
            for (name, n, s) in spans {
                let x = sum.entry(name).or_default();
                (x.0, x.1) = (x.0 + n, x.1 + s);
            }
        }
        if caret.keys.is_multiple_of(TICK) {
            o.tick();
        }
    }
    let per = |s: f64| s * 1e6 / edits as f64;
    let get = |n: &str| sum.get(n).map_or(0.0, |x| per(x.1));
    let head = format!(
        "ENGINES-PROF engine={} chars={}",
        a.s("engine"),
        a.s("chars")
    );
    let whole = get("session.edit");
    let parts: f64 = PARTS.iter().map(|p| get(p)).sum();
    for p in PARTS.iter().filter(|p| get(p) >= 0.05) {
        println!("{head} part={p} us={:.2}", get(p));
    }
    for (name, (n, s)) in &sum {
        if !PARTS.contains(name) && *name != "session.edit" && per(*s) >= 0.05 {
            println!("{head} inside={name} us={:.2} times={n}", per(*s));
        }
    }
    println!(
        "{head} whole={whole:.2} parts={parts:.2} uncovered_pct={:.1} wall={:.2}",
        (whole - parts) * 100.0 / whole,
        wall as f64 / 1e3 / edits as f64
    );
    o.close(&dir);
}

#[cfg(not(feature = "hooks"))]
pub fn prof(_: &Args) {
    die("engines-prof needs the hooks build");
}
