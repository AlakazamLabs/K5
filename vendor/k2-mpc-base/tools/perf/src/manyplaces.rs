//! One very large edit, timed and weighed: what the kit on the engine in use today needs for a
//! change of tens or hundreds of thousands of places, so another engine has a figure to be held
//! against. Run by `tools/perf/many-places.sh`, one process per row:
//!
//!   k2-mpc-perf manyplaces --edit NAME --way WAY [--places N] [--units U] [--engine yrs|native]
//!     [--rounds 3] [--undo 1] [--poscheck K] --work DIR
//!   k2-mpc-perf manyplaces-limits --find outcomes|undo|refused [--engine yrs|native] ...
//!
//! **The edits** (`--edit`; every text is ASCII):
//! - `a`: select all and delete, in a text left in N separate live characters (2 N were typed and
//!   every second one deleted); `a-words`: the same with words (N live words of 7 characters,
//!   the 5 characters after each deleted). One hunk.
//! - `word`: `the` replaced by `that` in N places, spread evenly over a text of U units of 9
//!   characters (`--units`, default 400,000: 3.6 MB, in lines of 5 units, every line distinct).
//!   N hunks. At N = 40,000 every second line holds a place; at 400,000 every line holds five.
//! - `comma`: a `,` at the end of a word replaced by `;;`, the same spread. The new characters
//!   are part of a word someone else wrote, so the session rewrites each word whole (the undo
//!   spec's D1): the same edit costs a session more than `word` does.
//!
//! The typed texts (`a`, `a-words`) are the editing person's own; the other two are an import,
//! as a file a host opened is.
//!
//! **The ways** (`--way`):
//! - `engine`: the kit's `Doc` alone, one `edit_as` with every hunk: no session, no store. Its
//!   undo is the same call with the inverse hunks (the engine has no undo of its own);
//! - `hunks`: a person's `Session::edit` with every hunk, on a doc in a `DocStore` on disk, every
//!   change synced (the kit's default);
//! - `replace`: an agent's `Session::replace_text` with the whole new text (what `sed -i` and
//!   every edit verb come to: the kit finds the hunks);
//! - `writebase`: an agent's `Session::write_base` on the version it read.
//!   The sessions' undo is `Session::undo` of one step by the same participant.
//!
//! **What is measured.** The call alone, from a settled, trimmed heap, with the input already
//! built: its wall time; the counted live heap at its peak, over the live heap just before
//! (`alloc.rs`: requested bytes; a buffer that grows counts old and new together while it moves);
//! the same after it, its result dropped and the input it took given back; and beside them the
//! peak resident memory (`VmHWM`, Linux). Sizes: the update one `Doc` made (`engine`), the doc's
//! stored snapshot and log, and the store's file.
//!
//! **Checked every time:** the doc's text after the edit and after the undo against the expected
//! text, built here without the kit; for a session also the store opened again; that the change
//! holds the hunks it should; and that a fragmented text really was left in N pieces. A row that
//! isn't right stops the run with exit 2.
//!
//! **Settings**: the measured rows run at the kit's defaults (from undo spec v1.19 a step over
//! the undo limit keeps its change's number and is rebuilt when it is undone). `manyplaces-limits`
//! runs with them too: `outcomes` says what each edit comes to, `undo` from what size a change is
//! applied and can't be undone (none, from v1.19), `refused` (with the undo limit raised) from
//! what size an edit is refused, and how. `manyplaces-rebuild` times the undo of a step rebuilt
//! from the store ([`rebuild`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Instant;

use k2_mpc_base::session::{
    Config, ConnId, LineRange, OpenOptions, Pack, Participant, ParticipantKind, Session,
    SessionError, SessionManager, Stay, TextFilePack, UndoMode, UndoOutcome, UndoRequest,
    WriteOutcome,
};
use k2_mpc_base::store::{DocId, DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::text::lines::edit_hunks;
use k2_mpc_base::{Doc, Edit};

use crate::pastemem::{release_free, reset_hwm, rss, settle};
use crate::{alloc, die, file_len, Args, PerfHost, LIMIT, ROOT};

const CLOCK0: u64 = 1_000_000;
/// The undo limit the measured rows run with.
const UNDO_RAISED: usize = 4 << 30;
/// The writers of the `engine` way: who wrote the text, and who edits it.
const TYPIST: u64 = 1001;
const EDITOR: u64 = 1002;
/// The most deletions one change of the setup makes.
const CUT_AT_ONCE: usize = 20_000;

/// An edit on a text, with what it must leave.
struct Case {
    /// The doc's text before anything.
    seed: String,
    /// The person who edits typed it (else it is an import).
    own: bool,
    /// The deletions that leave the text in pieces, made before the edit.
    cut: Vec<Hunk>,
    before: String,
    hunks: Vec<Hunk>,
    after: String,
}

fn hunk(start: usize, end: usize, insert: &str) -> Hunk {
    Hunk {
        start,
        end,
        insert: insert.to_owned(),
    }
}

/// `n` lower-case letters that differ from one `k` to the next.
fn letters(k: usize, n: usize, out: &mut String) {
    let mut v = k.wrapping_mul(7_919) + 12_345;
    for _ in 0..n {
        out.push(char::from(b'a' + (v % 26) as u8));
        v /= 26;
    }
}

fn pieces(n: usize, words: bool) -> Case {
    let (mut seed, mut before, mut cut) = (String::new(), String::new(), Vec::new());
    for k in 0..n {
        let mut live = String::new();
        if words {
            letters(k, 6, &mut live);
            live.push(if k % 8 == 7 { '\n' } else { ' ' });
        } else if k % 64 == 63 {
            live.push('\n');
        } else {
            letters(k, 1, &mut live);
        }
        seed.push_str(&live);
        before.push_str(&live);
        let at = seed.len();
        seed.push_str(if words { "gone " } else { "." });
        cut.push(hunk(at, seed.len(), ""));
    }
    let hunks = vec![hunk(0, before.len(), "")];
    Case {
        seed,
        own: true,
        cut,
        before,
        hunks,
        after: String::new(),
    }
}

/// `places` of `units` hold what is replaced; `grow`: that much more text per place.
fn replaces(places: usize, units: usize, comma: bool, grow: usize) -> Case {
    if places == 0 || places > units {
        die("--places: from 1 to --units");
    }
    let (mut before, mut after) = (String::new(), String::new());
    let mut hunks = Vec::with_capacity(places);
    let new = format!("{}{}", if comma { ";;" } else { "that" }, "x".repeat(grow));
    for k in 0..units {
        // the k-th unit, spread evenly
        let here = (k + 1) * places / units > k * places / units;
        let mut word = String::new();
        let old = if comma {
            letters(k, 7, &mut word);
            if here {
                ","
            } else {
                "."
            }
        } else {
            letters(k, 4, &mut word);
            word.push(' ');
            if here {
                "the"
            } else {
                "and"
            }
        };
        before.push_str(&word);
        after.push_str(&word);
        let at = before.len();
        before.push_str(old);
        if here {
            hunks.push(hunk(at, before.len(), &new));
            after.push_str(&new);
        } else {
            after.push_str(old);
        }
        let end = if k % 5 == 4 { '\n' } else { ' ' };
        before.push(end);
        after.push(end);
    }
    Case {
        seed: before.clone(),
        own: false,
        cut: Vec::new(),
        before,
        hunks,
        after,
    }
}

/// One hunk over `n` bytes: put in, taken out, or all of them replaced by as many others.
fn block(n: usize, edit: &str) -> Case {
    let lines = |from: usize| {
        let mut s = String::with_capacity(n + 16);
        let mut k = from;
        while s.len() < n {
            letters(k, 9, &mut s);
            s.push(if k % 5 == 4 { '\n' } else { ' ' });
            k += 1;
        }
        s.truncate(n);
        s
    };
    let (before, hunks, after) = match edit {
        "put-in" => (String::new(), vec![hunk(0, 0, &lines(0))], lines(0)),
        "take-out" => (lines(0), vec![hunk(0, n, "")], String::new()),
        _ => (lines(0), vec![hunk(0, n, &lines(n))], lines(n)),
    };
    Case {
        seed: before.clone(),
        own: false,
        cut: Vec::new(),
        before,
        hunks,
        after,
    }
}

fn case(edit: &str, places: usize, units: usize, grow: usize) -> Case {
    match edit {
        "a" => pieces(places, false),
        "a-words" => pieces(places, true),
        "word" => replaces(places, units, false, grow),
        "comma" => replaces(places, units, true, grow),
        "put-in" | "take-out" | "rewrite" => block(places, edit),
        e => die(&format!(
            "--edit a|a-words|word|comma|put-in|take-out|rewrite, got {e}"
        )),
    }
}

fn text_edit(hunks: &[Hunk]) -> Vec<Edit> {
    vec![Edit::Text {
        root: ROOT.to_owned(),
        hunks: hunks.to_vec(),
    }]
}

/// The hunks that put `before` back, on the text `hunks` made of it.
fn inverse(before: &str, hunks: &[Hunk]) -> Vec<Hunk> {
    let mut shift = 0isize;
    hunks
        .iter()
        .map(|h| {
            let start = h.start.wrapping_add_signed(shift);
            shift += h.insert.len() as isize - (h.end - h.start) as isize;
            hunk(start, start + h.insert.len(), &before[h.start..h.end])
        })
        .collect()
}

/// One call's cost. Heap figures are over the live heap just before it.
#[derive(Clone, Copy)]
struct Cost {
    ms: f64,
    peak: i64,
    after: i64,
    rss_peak: i64,
}

/// Run `f` (which takes an input of `takes` counted bytes), then drop what `keep` doesn't keep of
/// its result.
fn measured<T, K>(takes: i64, f: impl FnOnce() -> T, keep: impl FnOnce(T) -> K) -> (Cost, K) {
    release_free();
    settle();
    let (rss0, _) = rss();
    if cfg!(target_os = "linux") && !reset_hwm() {
        die("the peak RSS couldn't be reset (/proc/self/clear_refs)");
    }
    let live0 = alloc::live() as i64;
    alloc::reset_peak();
    let t = Instant::now();
    let r = f();
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let peak = alloc::peak() as i64 - live0;
    let (_, hwm) = rss();
    let k = keep(r);
    let cost = Cost {
        ms,
        peak,
        after: alloc::live() as i64 - live0 + takes,
        rss_peak: (hwm as i64 - rss0 as i64) * 1024,
    };
    (cost, k)
}

fn mib(b: i64) -> f64 {
    b as f64 / f64::from(1 << 20)
}

/// What one step of one round came to.
struct Step {
    name: &'static str,
    cost: Cost,
    sizes: String,
}

fn same(what: &str, got: &str, want: &str) {
    if got != want {
        let at = got.bytes().zip(want.bytes()).take_while(|(a, b)| a == b);
        die(&format!(
            "{what}: the text is not what it should be ({} bytes for {}, first difference at {})",
            got.len(),
            want.len(),
            at.count()
        ));
    }
}

// ---------------------------------------------------------------- the engine alone

fn engine_round(c: &Case, undo: bool, poscheck: Option<u32>) -> Vec<Step> {
    let no = |what: &str, e: k2_mpc_base::DocError| -> ! { die(&format!("{what}: {e:?}")) };
    let schema = TextFilePack::new("markdown", LIMIT).schema();
    let mut d = Doc::new(schema).unwrap_or_else(|e| no("doc", e));
    if let Some(k) = poscheck {
        d.set_position_check_every(k);
    }
    let typist = if c.own { EDITOR } else { TYPIST };
    for (what, hunks) in [("seed", vec![hunk(0, 0, &c.seed)]), ("cut", c.cut.clone())] {
        if !hunks.is_empty() {
            d.edit_as(typist, &text_edit(&hunks))
                .unwrap_or_else(|e| no(what, e));
        }
    }
    let text = |d: &Doc| d.text(ROOT).unwrap_or_else(|e| no("text", e));
    let state = |d: &Doc| d.encode_state().unwrap_or_else(|e| no("state", e)).len();
    same("before the edit", &text(&d), &c.before);
    let mut steps = Vec::new();
    let mut made = vec![("edit", text_edit(&c.hunks), &c.after)];
    if undo {
        made.push(("undo", text_edit(&inverse(&c.before, &c.hunks)), &c.before));
    }
    for (name, edits, want) in made {
        let state0 = state(&d);
        let (cost, update) = measured(
            0,
            || d.edit_as(EDITOR, &edits),
            |r| r.unwrap_or_else(|e| no(name, e)).map_or(0, |u| u.len()),
        );
        same(name, &text(&d), want);
        steps.push(Step {
            name,
            cost,
            sizes: format!(
                "update_bytes={update} state_before={state0} state_after={}",
                state(&d)
            ),
        });
    }
    steps
}

// ---------------------------------------------------------------- through a session

struct Open {
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    id: DocId,
}

fn no(what: &str, e: &SessionError) -> ! {
    die(&format!("{what}: {}", why(e)))
}

fn why(e: &SessionError) -> String {
    let r = e.report();
    format!("{} exit={} \"{}\"", r.id(), r.exit(), r.message())
}

fn open(dir: &Path, native: bool, config: &Config, initial: Option<&str>) -> Open {
    let host = Arc::new(PerfHost {
        now: AtomicU64::new(CLOCK0),
    });
    let store = DocStore::open(dir.join("docs.redb"));
    let store = Arc::new(store.unwrap_or_else(|e| die(&format!("store: {e:?}"))));
    #[allow(unused_mut)]
    let (mut config, mut opts) = (config.clone(), OpenOptions::new());
    #[cfg(feature = "native")]
    if native {
        config.native_beta = true;
        opts = opts.engine(k2_mpc_base::session::DocEngine::Native);
    }
    if native && !cfg!(feature = "native") {
        die("--engine native needs the native build");
    }
    #[allow(unused_mut)]
    let mut mgr = SessionManager::new(store.clone(), host, config);
    #[cfg(feature = "native")]
    if native {
        mgr = mgr.with_native_keys(Arc::new(crate::pastemem::Keys));
    }
    let key = DocKey {
        space: "ws".into(),
        path: "many.md".into(),
    };
    let pack = Arc::new(TextFilePack::new("markdown", LIMIT));
    let s = mgr
        .open_with(pack, &key, initial.map(str::as_bytes), &opts)
        .unwrap_or_else(|e| no("open", &e));
    let id = store.find(&key).ok().flatten();
    let id = id.unwrap_or_else(|| die("the store has no doc"));
    let stamp = store.meta(id).map(|m| m.engine).unwrap_or_default();
    if stamp.starts_with("yrs") == native {
        die(&format!(
            "the doc is on {stamp:?}, not the engine asked for"
        ));
    }
    Open { store, mgr, s, id }
}

impl Open {
    fn join(&self, pid: &str, kind: ParticipantKind) -> ConnId {
        let who = Participant::new(pid, pid, "#123456", kind, "tab");
        let j = self.s.join(who, Stay::Held);
        j.unwrap_or_else(|e| no("join", &e)).conn
    }
    /// A person's join under the writers cap `writers` (`--writers-max`): at 1 everybody but the
    /// import shares the doc's one writer, and a join that doesn't stops the run.
    fn join_sharing(&self, pid: &str, writers: Option<usize>) -> ConnId {
        let who = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
        let j = self.s.join(who, Stay::Held);
        let j = j.unwrap_or_else(|e| no("join", &e));
        if writers == Some(1) && !j.shared_writer {
            die(&format!(
                "{pid} holds a writer of their own at a writers cap of 1"
            ));
        }
        j.conn
    }
    fn read(&self, conn: ConnId) -> (u64, String) {
        let r = self.s.read(conn).unwrap_or_else(|e| no("read", &e));
        let t = r.text_by_root.into_iter().find(|(r, _)| r == ROOT);
        (r.version, t.map_or_else(String::new, |(_, t)| t))
    }
    /// The stored snapshot and log, and the store's file.
    fn sizes(&self, dir: &Path) -> String {
        let l = self.store.load(self.id);
        let l = l.unwrap_or_else(|e| die(&format!("load: {e:?}")));
        let log: u64 = l.updates.iter().map(|(_, e)| e.body.yrs_len()).sum();
        format!(
            "snapshot={} log={log}/{} file={}",
            l.snapshot.as_ref().map_or(0, |(_, s)| s.len()),
            l.updates.len(),
            file_len(&dir.join("docs.redb"))
        )
    }
    /// The hunks change `seq` holds, as its author wrote them, and whether the session widened it.
    fn stored(&self, seq: u64) -> (usize, bool) {
        let h = self.store.change_hunks(self.id, seq);
        let h = h.unwrap_or_else(|e| die(&format!("change_hunks: {e:?}")));
        let wide = self.store.authored_hunks(self.id, seq);
        let wide = wide.unwrap_or_else(|e| die(&format!("authored_hunks: {e:?}")));
        let n = h.map_or(0, |roots| roots.iter().map(|(_, h)| h.len()).sum());
        (n, wide.is_some())
    }
}

/// A doc of `c` in a fresh store in `dir`, its pieces cut, and who edits it `way`.
fn ready(c: &Case, way: &str, native: bool, config: &Config, dir: &Path) -> (Open, ConnId) {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("work dir");
    let o = open(dir, native, config, Some(if c.own { "" } else { &c.seed }));
    let person = o.join("pat", ParticipantKind::Person);
    if c.own {
        let typed = text_edit(&[hunk(0, 0, &c.seed)]);
        let r = o.s.edit(person, typed, None);
        r.unwrap_or_else(|e| no("typing the text", &e));
        // a part at a time, the last part first (its offsets stay good)
        for part in c.cut.chunks(CUT_AT_ONCE).rev() {
            let r = o.s.edit(person, text_edit(part), None);
            let r = r.unwrap_or_else(|e| no("cutting the text in pieces", &e));
            let (n, wide) = o.stored(r.version);
            if n != part.len() || wide {
                die(&format!(
                    "the text isn't cut (a part of {} holds {n} hunks, widened {wide})",
                    part.len()
                ));
            }
        }
        // the edit is measured with no earlier change waiting to be undone
        let r = o.s.clear_undo_history();
        r.unwrap_or_else(|e| no("clearing the undo history", &e));
    }
    let conn = match way {
        "hunks" => person,
        "replace" | "writebase" => o.join("robin", ParticipantKind::Agent),
        w => die(&format!("--way engine|hunks|replace|writebase, got {w}")),
    };
    (o, conn)
}

type Done = Result<u64, SessionError>;

/// The edit itself, `way`: the version it made. `edits` is the `hunks` way's input.
fn make(s: &Session, conn: ConnId, way: &str, at: u64, edits: Vec<Edit>, after: &str) -> Done {
    match way {
        "hunks" => Ok(s.edit(conn, edits, Some(at))?.version),
        "replace" => Ok(s.replace_text(conn, ROOT, after)?.version),
        _ => match s.write_base(conn, ROOT, at, after)? {
            WriteOutcome::Applied(r) => Ok(r.version),
            o => die(&format!("write_base not applied: {}", o.exit())),
        },
    }
}

fn session_round(c: &Case, way: &str, native: bool, undo: bool, dir: &Path) -> Vec<Step> {
    let config = Config::default();
    // the kit's own undo limit: a step over it keeps its change's number (U6, v1.19)
    let (o, conn) = ready(c, way, native, &config, dir);
    let (at, text) = o.read(conn);
    same("before the edit", &text, &c.before);
    drop(text);
    let live = alloc::live() as i64;
    let edits = if way == "hunks" {
        text_edit(&c.hunks)
    } else {
        Vec::new()
    };
    let takes = alloc::live() as i64 - live;
    let sizes0 = o.sizes(dir);
    #[cfg(feature = "hooks")]
    {
        k2_mpc_base::differential::profile_take();
        k2_mpc_base::differential::take_loop_work();
    }
    let (cost, version) = measured(
        takes,
        || make(&o.s, conn, way, at, edits, &c.after),
        |r| r.unwrap_or_else(|e| no("the edit", &e)),
    );
    spans("edit", cost.ms);
    #[cfg(feature = "hooks")]
    {
        let sizes = o.s.perf_sizes_for_tests();
        let sizes = sizes.unwrap_or_else(|e| no("sizes", &e));
        let line: Vec<String> = sizes.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!("MANY-HELD after the edit: {}", line.join(" "));
    }
    same("after the edit", &o.read(conn).1, &c.after);
    let (held, wide) = o.stored(version);
    if way == "hunks" && held != c.hunks.len() {
        die(&format!(
            "the change holds {held} hunks, not {}",
            c.hunks.len()
        ));
    }
    let mut steps = vec![Step {
        name: "edit",
        cost,
        sizes: format!(
            "input={takes} held_hunks={held} words_rewritten={wide} before[{sizes0}] after[{}]",
            o.sizes(dir)
        ),
    }];
    let mut want = &c.after;
    if undo {
        let sizes0 = o.sizes(dir);
        let (cost, ok) = measured(
            0,
            || o.s.undo(conn, 1),
            |r| match r.unwrap_or_else(|e| no("the undo", &e)) {
                UndoOutcome::Applied {
                    steps: 1,
                    ref skipped,
                    ..
                } => skipped.is_empty(),
                _ => false,
            },
        );
        spans("undo", cost.ms);
        if !ok {
            die("the undo wasn't applied whole");
        }
        want = &c.before;
        same("after the undo", &o.read(conn).1, want);
        steps.push(Step {
            name: "undo",
            cost,
            sizes: format!("before[{sizes0}] after[{}]", o.sizes(dir)),
        });
    }
    // what the store holds, opened again
    let Open { store, mgr, s, .. } = o;
    drop(s);
    mgr.release().unwrap_or_else(|e| no("release", &e));
    drop((mgr, store));
    let t = Instant::now();
    let o = open(dir, native, &config, None);
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let conn = o.join("pat", ParticipantKind::Person);
    same("opened again", &o.read(conn).1, want);
    let last = steps.last_mut().expect("a step");
    last.sizes.push_str(&format!(" reopen_ms={ms:.0}"));
    steps
}

/// Where the call's time went: the kit's own spans of at least 2% of it (the `hooks` build;
/// spans nest, so they don't add up).
#[cfg(feature = "hooks")]
fn spans(step: &str, ms: f64) {
    spans_at(step, ms, 0.02);
}

/// [`spans`], those of at least `share` of the call's time.
#[cfg(feature = "hooks")]
fn spans_at(step: &str, ms: f64, share: f64) {
    for (name, n) in k2_mpc_base::differential::take_loop_work() {
        println!("MANY-COUNT step={step} steps={n} loop=\"{name}\"");
    }
    for (name, n, s) in k2_mpc_base::differential::profile_take() {
        if s * 1e3 >= ms * share {
            println!(
                "MANY-SPAN step={step} span={name} times={n} ms={:.0}",
                s * 1e3
            );
        }
    }
}

#[cfg(not(feature = "hooks"))]
fn spans(_: &str, _: f64) {}

fn native(a: &Args) -> bool {
    match a.s_or("engine", "yrs").as_str() {
        "native" => true,
        "yrs" => false,
        e => die(&format!("--engine native|yrs, got {e}")),
    }
}

pub fn run(a: &Args) {
    let (edit, way, native) = (a.s("edit"), a.s("way"), native(a));
    let places = a.u(
        "places",
        if edit.starts_with('a') {
            70_000
        } else {
            40_000
        },
    ) as usize;
    let c = case(&edit, places, a.u("units", 400_000) as usize, 0);
    let rounds = a.u("rounds", 3);
    let undo = a.u("undo", 0) == 1;
    let poscheck = a.has("poscheck").then(|| a.u("poscheck", 0) as u32);
    let dir = PathBuf::from(a.s("work"));
    let head = format!(
        "edit={edit} places={places} way={way} engine={}",
        a.s_or("engine", "yrs")
    );
    println!(
        "MANY-TEXT {head} bytes_before={} bytes_after={} hunks={} hunks_the_kit_finds={}",
        c.before.len(),
        c.after.len(),
        c.hunks.len(),
        edit_hunks(&c.before, &c.after).len()
    );
    let mut all: Vec<Step> = Vec::new();
    for round in 1..=rounds {
        let steps = match way.as_str() {
            "engine" if !native => engine_round(&c, undo, poscheck),
            "engine" => die("the engine alone runs on yrs only"),
            _ => session_round(&c, &way, native, undo, &dir),
        };
        for s in &steps {
            let x = s.cost;
            println!(
                "MANY {head} step={} round={round} ms={:.1} peak_mib={:.1} after_mib={:.1} rss_peak_mib={:.1} text=ok {}",
                s.name, x.ms, mib(x.peak), mib(x.after), mib(x.rss_peak), s.sizes
            );
        }
        all.extend(steps);
    }
    let _ = std::fs::remove_dir_all(&dir);
    for name in ["edit", "undo"] {
        let of = |f: fn(&Cost) -> f64| {
            let mut v: Vec<f64> = all
                .iter()
                .filter(|s| s.name == name)
                .map(|s| f(&s.cost))
                .collect();
            v.sort_by(f64::total_cmp);
            (v.len() as u64 == rounds).then(|| (v[v.len() / 2], v[0], v[v.len() - 1]))
        };
        let (Some(ms), Some(peak), Some(after), Some(rss)) = (
            of(|c| c.ms),
            of(|c| mib(c.peak)),
            of(|c| mib(c.after)),
            of(|c| mib(c.rss_peak)),
        ) else {
            continue;
        };
        println!(
            "MANY-MID {head} step={name} rounds={rounds} ms={:.1} ms_spread={:.1}-{:.1} peak_mib={:.1} after_mib={:.1} rss_peak_mib={:.1}",
            ms.0, ms.1, ms.2, peak.0, after.0, rss.0
        );
    }
}

// ---------------------------------------------------------------- what is refused or lost

enum Came {
    Refused(String),
    NotUndoable(String),
    Undone,
}

/// The edit under `config`, then its undo.
fn comes_to(
    c: &Case,
    way: &str,
    native: bool,
    config: &Config,
    dir: &Path,
    ask_only: bool,
) -> Came {
    let (o, conn) = ready(c, way, native, config, dir);
    let (at, _) = o.read(conn);
    let edits = text_edit(&c.hunks);
    if let Err(e) = make(&o.s, conn, way, at, edits, &c.after) {
        same("after the refusal", &o.read(conn).1, &c.before);
        return Came::Refused(why(&e));
    }
    same("after the edit", &o.read(conn).1, &c.after);
    if ask_only {
        let ask = UndoRequest::steps(1).mode(UndoMode::Drop);
        return match o.s.undo_with(conn, &ask) {
            Ok(UndoOutcome::Dropped { .. }) => Came::Undone,
            other => Came::NotUndoable(format!("{other:?}")),
        };
    }
    match o.s.undo(conn, 1) {
        Ok(UndoOutcome::Applied { .. }) => {
            same("after the undo", &o.read(conn).1, &c.before);
            Came::Undone
        }
        Ok(u) => {
            same("after no undo", &o.read(conn).1, &c.after);
            Came::NotUndoable(format!("{u:?}"))
        }
        Err(e) => Came::NotUndoable(why(&e)),
    }
}

pub fn limits(a: &Args) {
    let (find, native) = (a.s("find"), native(a));
    let engine = a.s_or("engine", "yrs");
    let dir = PathBuf::from(a.s("work"));
    let defaults = Config::default();
    if find == "outcomes" {
        let (units, grow) = (a.u("units", 400_000) as usize, a.u("grow", 0) as usize);
        let (edit, way) = (a.s("edit"), a.s("way"));
        let places = a.u("places", 40_000) as usize;
        let c = case(&edit, places, units, grow);
        let came = match comes_to(&c, &way, native, &defaults, &dir, false) {
            Came::Refused(e) => format!("refused {e}"),
            Came::NotUndoable(u) => format!("applied, undo={u}"),
            Came::Undone => "applied, undo=applied".to_owned(),
        };
        println!(
            "MANY-DEFAULTS edit={edit} places={places} way={way} engine={engine} bytes_before={} bytes_after={} came_to: {came}",
            c.before.len(),
            c.after.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    // the smallest size at which it stops working: doubled up to it, then halved between
    let mut config = defaults;
    if find == "refused" {
        config.undo_max_bytes = UNDO_RAISED;
    } else if find != "undo" {
        die("--find outcomes|undo|refused");
    }
    let (edit, way) = (a.s("edit"), a.s("way"));
    let most = a.u("most", 400_000) as usize;
    // a text of one size with more and more places in it, or (none given) as many units as places
    let units = a.has("units").then(|| a.u("units", 0) as usize);
    let most = units.map_or(most, |u| u.min(most));
    let mut said = String::new();
    let mut bytes = 0;
    let mut fails = |n: usize| {
        let c = case(&edit, n, units.unwrap_or(n), 0);
        let (no, what) = match comes_to(&c, &way, native, &config, &dir, true) {
            Came::Refused(e) => (true, e),
            Came::NotUndoable(u) if find == "undo" => (true, u),
            Came::NotUndoable(u) => die(&format!("{n}: not undone ({u})")),
            Came::Undone => (false, String::new()),
        };
        if no {
            (said, bytes) = (what, c.before.len());
        }
        no
    };
    let (mut good, mut bad) = (0, 500.min(most));
    while !fails(bad) {
        good = bad;
        if bad == most {
            break;
        }
        bad = (bad * 2).min(most);
    }
    if good == most {
        println!("MANY-LIMIT find={find} edit={edit} way={way} engine={engine}: none up to {most} places");
        return;
    }
    while bad - good > 1 {
        let mid = good + (bad - good) / 2;
        if fails(mid) {
            bad = mid;
        } else {
            good = mid;
        }
    }
    println!(
        "MANY-LIMIT find={find} edit={edit} way={way} engine={engine}: works at {good} places, not at {bad} ({bytes} bytes of text): {said}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- how it grows

/// One edit at the kit's defaults, in a fresh store: its time, the hunks the change holds, and
/// whether its participant has a step to undo (asked by dropping it, which undoes nothing).
fn probe(c: &Case, way: &str, native: bool, dir: &Path) -> (f64, usize, bool) {
    let (o, conn) = ready(c, way, native, &Config::default(), dir);
    let (at, _) = o.read(conn);
    let edits = text_edit(&c.hunks);
    let t = Instant::now();
    let r = make(&o.s, conn, way, at, edits, &c.after);
    let ms = t.elapsed().as_secs_f64() * 1e3;
    let version = r.unwrap_or_else(|e| no("the edit", &e));
    same("after the edit", &o.read(conn).1, &c.after);
    let ask = UndoRequest::steps(1).mode(UndoMode::Drop);
    let kept = match o.s.undo_with(conn, &ask) {
        Ok(UndoOutcome::Dropped { .. }) => true,
        Ok(UndoOutcome::Nothing) => false,
        other => die(&format!("asked for the undo step: {other:?}")),
    };
    (ms, o.stored(version).0, kept)
}

/// [`probe`], the middle of three by time (one, when it takes more than 5 s).
fn middle(c: &Case, way: &str, native: bool, dir: &Path) -> (f64, usize, bool) {
    let mut v = vec![probe(c, way, native, dir)];
    while v[0].0 < 5e3 && v.len() < 3 {
        v.push(probe(c, way, native, dir));
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v[v.len() / 2]
}

/// `--at N,N,..`: one line per count of places in a text of `--units`; then, for `--over MS,MS`,
/// the count from which the edit takes longer (to 3%).
pub fn scan(a: &Args) {
    let (edit, way, native) = (a.s("edit"), a.s("way"), native(a));
    let units = a.u("units", 400_000) as usize;
    let dir = PathBuf::from(a.s("work"));
    let mut seen: Vec<(usize, f64)> = Vec::new();
    for n in a.list("at").into_iter().map(|n| n as usize) {
        if n > units {
            continue;
        }
        let c = case(&edit, n, units, 0);
        let (ms, held, kept) = middle(&c, &way, native, &dir);
        println!(
            "MANY-SCAN edit={edit} way={way} bytes={} places={n} held_hunks={held} ms={ms:.1} can_be_undone={kept}",
            c.before.len()
        );
        seen.push((n, ms));
    }
    let over = a.s_or("over", "");
    for ms in over.split(',').filter(|m| !m.is_empty()) {
        let ms: f64 = ms.parse().unwrap_or_else(|_| die("--over: milliseconds"));
        let Some(k) = seen.iter().position(|s| s.1 > ms) else {
            println!("MANY-OVER edit={edit} way={way} units={units} over_ms={ms}: none");
            continue;
        };
        let (mut good, mut bad) = (if k == 0 { 0 } else { seen[k - 1].0 }, seen[k].0);
        while bad - good > (bad / 33).max(1) {
            let mid = good + (bad - good) / 2;
            let c = case(&edit, mid, units, 0);
            if middle(&c, &way, native, &dir).0 > ms {
                bad = mid;
            } else {
                good = mid;
            }
        }
        println!("MANY-OVER edit={edit} way={way} units={units} over_ms={ms}: within it at {good} places, over it at {bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// What people feel around such an edit: a text just opened, its first character typed, the ones
/// after it, the edit of many places, and the characters typed after that by its author and by
/// someone else. One line each, the middle of `--rounds` fresh docs. The kit's defaults, but for the
/// edit rate (a person's ten a second).
pub fn around(a: &Args) {
    let (edit, way, native) = (a.s("edit"), a.s("way"), native(a));
    let (places, units) = (a.u("places", 40) as usize, a.u("units", 400_000) as usize);
    let dir = PathBuf::from(a.s("work"));
    let c = case(&edit, places, units, 0);
    let mut all: Vec<(&'static str, Vec<f64>)> = Vec::new();
    for _ in 0..a.u("rounds", 5) {
        let mut note = |what: &'static str, ms: f64| match all.iter_mut().find(|x| x.0 == what) {
            Some(x) => x.1.push(ms),
            None => all.push((what, vec![ms])),
        };
        let (o, conn) = ready(&c, &way, native, &crate::config(), &dir);
        let other = o.join("sam", ParticipantKind::Person);
        // typed at the end: the places of the edit stay where they are
        let mut typed = 0;
        let mut key = |len: usize, who: ConnId| {
            let at = len + typed;
            typed += 1;
            let e = text_edit(&[hunk(at, at, "x")]);
            let t = Instant::now();
            let r = o.s.edit(who, e, None);
            let ms = t.elapsed().as_secs_f64() * 1e3;
            r.unwrap_or_else(|e| no("a character", &e));
            ms
        };
        note("1 first character", key(c.before.len(), other));
        note("2 second character", key(c.before.len(), other));
        for _ in 0..20 {
            note("3 characters 3 to 22", key(c.before.len(), other));
        }
        let (at, _) = o.read(conn);
        let after = format!("{}{}", c.after, "x".repeat(22));
        let t = Instant::now();
        let r = make(&o.s, conn, &way, at, text_edit(&c.hunks), &after);
        note("4 the edit", t.elapsed().as_secs_f64() * 1e3);
        r.unwrap_or_else(|e| no("the edit", &e));
        for _ in 0..20 {
            note("5 a character after it", key(c.after.len(), conn));
            note("6 someone else's after it", key(c.after.len(), other));
        }
        let want = format!("{}{}", c.after, "x".repeat(62));
        same("at the end", &o.read(conn).1, &want);
    }
    for (what, mut v) in all {
        v.sort_by(f64::total_cmp);
        println!(
            "MANY-AROUND edit={edit} way={way} places={places} bytes={} what=\"{what}\" n={} ms={:.2} most={:.2}",
            c.before.len(),
            v.len(),
            v[v.len() / 2],
            v[v.len() - 1]
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- a step rebuilt from the store

/// What undoing a step costs when it let its regions go (undo spec U6, v1.19: a step over the
/// undo limit keeps its change's number and is rebuilt from the store when it is undone), after
/// `--later` small changes by someone else, beside the same undo of the step held:
///
///   k2-mpc-perf manyplaces-rebuild [--places 1,1000,400000] [--later 10000] [--units 400000] [--typist 1]
///     [--wait-bar-ms 1000] [--wait-cap-ms 2000] [--rounds 5] [--warmup 1] [--parts 1] [--reads 1] [--unpacked 1] [--subs 4] [--engine yrs|native]
///     [--writers-max 1] --work DIR
///
/// The doc is `word`'s text (`--units` of 9 characters: 3.6 MB at 400,000); a person's step
/// replaces `the` by `that` in `--places` places; then another person types `z` and a line break
/// at the start of `--later` lines spread over the text (never in a place). The undo is timed
/// with the step held (the undo limit raised) and let go (the limit at 0: every step lets its
/// regions go), each in a fresh doc; both must leave the text before the step, the later lines
/// kept. A `MANY-REBUILD` line per run. With `--typist 1` a third person types at the text's start
/// every 3 ms during the undo, and a `MANY-REBUILD-LOCK` line says how long their keystrokes
/// waited, how many passes the undo took under the session's lock, their time and the longest,
/// the rebuild's time, the plans made off the lock and the carries of one through what landed
/// meanwhile (the kit's timers `undo.locked`, `undo.rebuild`, `undo.plan.off`,
/// `undo.plan.carry`). With a typist, `--rounds` rounds of each step kind (default 1), each an
/// edit then its undo in a fresh doc, a `MANY-REBUILD-LOCK` line each. Its bars, each a `MANY-BAR`
/// line once every round of a step kind ran, the run failing after both kinds when one is not met:
/// the median of the undo's time under the lock, every pass, at most the median of the step's own
/// edit's (timed alone, all of it under the lock) plus 20 %, each side's spread printed; with
/// `--wait-bar-ms`, the median of the rounds' longest typist waits under that and no round's over
/// `--wait-cap-ms` (2000), each round's beside its edit's lock time. With `--warmup N` (default 0;
/// a typist only), N rounds of each step kind run first, the same work, their lines marked
/// `warmup=1` and never read by the bars (a machine's first round can read high); the `MANY-BAR`
/// lines say `warmup=N`. With
/// `--conflict 1` someone changes a letter of the first place first: the undo rebuilds and plans,
/// finds the conflict and applies nothing, so its peak is the rebuild's and the plan's alone.
/// With `--subs N`, N readers subscribed to the doc's changes (each drained on its own thread):
/// what the copies of each change's event for its subscribers add to the times under the lock.
/// With `--parts 1` a `MANY-LOCK-PARTS` line per timed path of the kit (its count, total and
/// longest) during the step's own edit and during the undo: where the undo's locked time goes.
/// With `--reads 1` a `MANY-READS` line per run: blame of the whole doc and of a line from a fresh
/// session (its provenance map built from the store), then again; with `--unpacked 1` (the hooks
/// build) the runs an undo puts back are written a row each, as before they were packed.
/// With `--writers-max N` the doc's writers cap is N (`Config::writers_max`; at 1 everybody shares
/// the doc's one shared writer, the typist and the person who undoes too: each person's join is
/// checked to share): the lines say `writers_max=N`. Every `MANY-REBUILD-LOCK` line also says how
/// many plans the undo made (`plans`, the kit's timer `undo.plan`), how many of them were made
/// again (`replans`: every plan after the first) and how many were made on the lock after the
/// plans off it could not stand (`on_lock`: the plans that weren't `undo.plan.off`).
pub fn rebuild(a: &Args) {
    let units = a.u("units", 400_000) as usize;
    let later = a.u("later", 10_000) as usize;
    let typist = a.u("typist", 0) == 1;
    let conflict = a.u("conflict", 0) == 1;
    let wait_bar = a.u("wait-bar-ms", 0);
    let rounds = a.u("rounds", 1).max(1) as usize;
    let warmup = a.u("warmup", 0) as usize;
    if warmup > 0 && !typist {
        die("--warmup: rounds before the measured ones, with --typist 1 only (the bar runs)");
    }
    let wait_cap = a.u("wait-cap-ms", 2000);
    let parts = a.u("parts", 0) == 1;
    let reads = a.u("reads", 0) == 1;
    let commits = a.u("commits", 0) == 1;
    let unpacked = a.u("unpacked", 0) == 1;
    let subs = a.u("subs", 0) as usize;
    // the writers cap, when one is asked for (else the kit's default), and what the lines say of it
    let writers = a.has("writers-max").then(|| a.u("writers-max", 0) as usize);
    let shared = writers.map_or(String::new(), |w| format!(" writers_max={w}"));
    // the restored runs a row each, as before packing: the kit's test hooks only
    #[cfg(feature = "hooks")]
    k2_mpc_base::store::set_provenance_unpacked(unpacked);
    if unpacked && !cfg!(feature = "hooks") {
        die("--unpacked 1 needs the hooks build");
    }
    let native = native(a);
    let dir = PathBuf::from(a.s("work"));
    let list = a.s_or("places", "1,1000,400000");
    for places in list.split(',') {
        let places: usize = places
            .trim()
            .parse()
            .unwrap_or_else(|_| die("--places: numbers, with commas"));
        let c = replaces(places, units, false, 0);
        // the line starts the later changes type at, in the text after the step
        let starts: Vec<usize> = std::iter::once(0)
            .chain(c.after.match_indices('\n').map(|(i, _)| i + 1))
            .filter(|&i| i < c.after.len())
            .collect();
        let every = (starts.len() / later.max(1)).max(1);
        let at: Vec<usize> = starts.iter().step_by(every).take(later).copied().collect();
        if at.len() < later {
            die("--later: more than the text has lines");
        }
        let mut want = String::with_capacity(c.before.len() + 2 * later);
        let mut from = 0;
        for &p in &at {
            want.push_str(&c.before[from..before_at(&c, p)]);
            want.push_str("z\n");
            from = before_at(&c, p);
        }
        want.push_str(&c.before[from..]);
        // with a typist, `--warmup` rounds then `--rounds` rounds of each step kind (an edit then
        // its undo each, in a fresh doc): the bars judge the medians of the measured ones
        let mut taken: Vec<BarRound> = Vec::new();
        let mut not_met = false;
        let each = if typist { warmup + rounds } else { 1 };
        let runs = [true, false]
            .into_iter()
            .flat_map(move |h| (0..each).map(move |i| (h, i)));
        for (held, i) in runs {
            // a warm-up round: the same work, its lines marked, never read by the bars
            let warming = i < warmup;
            let round = if warming { i } else { i - warmup };
            let warm = if warming { " warmup=1" } else { "" };
            let mut config = Config::default();
            config.undo_max_bytes = if held { UNDO_RAISED } else { 0 };
            // the later changes come as fast as they can be made
            (config.edit_rate_per_s, config.edit_burst) = (1_000_000, 1_000_000);
            // the bars compare like with like: a change this large trips the log's compaction
            // (its bytes), and the doc's state is larger at the undo (its deletions), so with a
            // typist (the bar runs) or the parts neither the edit nor the undo compacts, said in the
            // bar's line
            if typist || parts {
                (config.compact_bytes, config.compact_entries) = (u64::MAX, u64::MAX / 16);
            }
            if let Some(w) = writers {
                config.writers_max = w;
            }
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("work dir");
            let o = open(&dir, native, &config, Some(&c.before));
            let (pat, robin) = (
                o.join_sharing("pat", writers),
                o.join_sharing("robin", writers),
            );
            // with `--subs N`, N readers subscribed to the doc's changes, each drained on a thread
            // of its own: every change's event is copied for each, under the session's lock
            for k in 0..subs {
                let r = o.join(&format!("reader{k}"), ParticipantKind::Person);
                let rx = o.s.subscribe(r).unwrap_or_else(|e| no("a subscriber", &e));
                std::thread::spawn(move || rx.into_iter().for_each(drop));
            }
            // the step's own edit: all of it under the session's lock (nothing else runs now)
            k2_mpc_base::timers::reset();
            k2_mpc_base::timers::set_enabled(parts);
            // with the kit's test hooks (the `spans` build): its profile scopes too, per part
            #[cfg(feature = "hooks")]
            if parts {
                k2_mpc_base::differential::profile_take();
                k2_mpc_base::differential::take_loop_work();
            }
            let t = Instant::now();
            let r = o.s.edit(pat, text_edit(&c.hunks), None);
            r.unwrap_or_else(|e| no("the step", &e));
            let edit_ms = t.elapsed().as_secs_f64() * 1e3;
            let edit_parts = k2_mpc_base::timers::snapshot();
            #[cfg(feature = "hooks")]
            if parts {
                let step = if held { "held" } else { "rebuilt" };
                let span = if warming { "-warmup" } else { "" };
                spans_at(&format!("edit-{places}-{step}{span}"), edit_ms, 0.002);
            }
            k2_mpc_base::timers::set_enabled(false);
            let t = Instant::now();
            for (k, &p) in at.iter().enumerate() {
                let r =
                    o.s.edit(robin, text_edit(&[hunk(p + 2 * k, p + 2 * k, "z\n")]), None);
                r.unwrap_or_else(|e| no("a later change", &e));
            }
            let later_s = t.elapsed().as_secs_f64();
            // with `--conflict 1`, someone changes a letter of the first place: the undo plans,
            // finds the conflict and applies nothing (its peak is the rebuild's and the plan's)
            if conflict {
                let first = c.hunks[0].start;
                let shift = 2 * at.iter().filter(|&&p| p <= first).count();
                let r = o.s.edit(
                    robin,
                    text_edit(&[hunk(first + shift + 1, first + shift + 2, "X")]),
                    None,
                );
                r.unwrap_or_else(|e| no("the conflicting change", &e));
            }
            // with `--typist 1`, someone else types at the text's start every 3 ms while the undo
            // runs, each keystroke timed: what the undo's hold of the session's lock costs them
            let sam = o.join_sharing("sam", writers);
            #[cfg(feature = "hooks")]
            if parts {
                k2_mpc_base::differential::profile_take();
                k2_mpc_base::differential::take_loop_work();
            }
            // with `--commits 1`: the undo's own store commit, the bytes it wrote, and the typist's
            // commits beside it (the file's growth and the undo's version, read after the call)
            let file0 = file_len(&dir.join("docs.redb"));
            let undo_v = std::cell::Cell::new(0u64);
            #[cfg(feature = "hooks")]
            if commits {
                k2_mpc_base::differential::profile_take();
            }
            let done = std::sync::atomic::AtomicBool::new(false);
            k2_mpc_base::timers::reset();
            k2_mpc_base::timers::set_enabled(true);
            let (cost, ok, typed) = std::thread::scope(|sc| {
                let typing = typist.then(|| {
                    sc.spawn(|| {
                        let (mut longest, mut n, mut total) = (0f64, 0usize, 0f64);
                        while !done.load(std::sync::atomic::Ordering::SeqCst) {
                            let t = Instant::now();
                            let r = o.s.edit(sam, text_edit(&[hunk(0, 0, "y")]), None);
                            r.unwrap_or_else(|e| no("typing beside the undo", &e));
                            let ms = t.elapsed().as_secs_f64() * 1e3;
                            (longest, n, total) = (longest.max(ms), n + 1, total + ms);
                            std::thread::sleep(std::time::Duration::from_millis(3));
                        }
                        (longest, n, total)
                    })
                });
                let (cost, ok) = measured(
                    0,
                    || o.s.undo(pat, 1),
                    |r| {
                        if let Ok(UndoOutcome::Applied { result, .. }) = &r {
                            undo_v.set(result.version);
                        }
                        match conflict {
                            false => matches!(r, Ok(UndoOutcome::Applied { steps: 1, .. })),
                            true => matches!(r, Ok(UndoOutcome::Conflicts { .. })),
                        }
                    },
                );
                done.store(true, std::sync::atomic::Ordering::SeqCst);
                let typed = typing.map(|h| h.join().unwrap_or_else(|_| die("the typist")));
                (cost, ok, typed)
            });
            k2_mpc_base::timers::set_enabled(false);
            if !ok {
                die("the undo didn't answer as it should (applied; with --conflict, a conflict)");
            }
            let n = typed.map_or(0, |t| t.1);
            if !conflict {
                same(
                    "after the undo",
                    &o.read(pat).1,
                    &format!("{}{want}", "y".repeat(n)),
                );
            }
            let snap = k2_mpc_base::timers::snapshot();
            if commits {
                // the undo thread's own scopes (the hooks build): its store commit alone
                #[allow(unused_mut)]
                let (mut txn_ms, mut txns, mut store_ms) = (-1f64, 0u64, -1f64);
                #[cfg(feature = "hooks")]
                for (name, k, s) in k2_mpc_base::differential::profile_take() {
                    match name {
                        "store.txn_commit" => (txn_ms, txns) = (s * 1e3, k),
                        "commit.store" => store_ms = s * 1e3,
                        _ => {}
                    }
                }
                let v = undo_v.get();
                let l = o.store.load(o.id);
                let l = l.unwrap_or_else(|e| die(&format!("load: {e:?}")));
                let update: u64 = l
                    .updates
                    .iter()
                    .filter(|(s, _)| *s == v)
                    .map(|(_, e)| e.body.yrs_len())
                    .sum();
                let (all_txns, all_ns, _) = snap
                    .get(k2_mpc_base::timers::Path::StoreTxnCommit)
                    .map_or((0, 0, 0), |s| (s.count, s.total_ns, s.max_ns));
                println!(
                    "MANY-COMMIT places={places}{shared} step={} round={round}{warm} undo_version={v} undo_txn_ms={txn_ms:.1} undo_txns={txns} undo_commit_store_ms={store_ms:.1} undo_update_bytes={update} file_growth_bytes={} typed_during_undo={n} all_txns_during_undo={all_txns} all_txn_ms={:.1} undo_ms={:.1}",
                    if held { "held" } else { "rebuilt" },
                    file_len(&dir.join("docs.redb")).saturating_sub(file0),
                    all_ns as f64 / 1e6,
                    cost.ms,
                );
            }
            #[cfg(feature = "hooks")]
            if parts {
                let step = if held { "held" } else { "rebuilt" };
                let span = if warming { "-warmup" } else { "" };
                spans_at(&format!("undo-{places}-{step}{span}"), cost.ms, 0.002);
            }
            // with `--parts 1`: every timed path of the kit, during the step's own edit and during
            // the undo (a typist's edits count in the undo's: run it without one)
            if parts {
                for (what, s) in [("edit", &edit_parts), ("undo", &snap)] {
                    for p in s.paths.iter().filter(|p| p.count > 0) {
                        println!(
                            "MANY-LOCK-PARTS places={places} step={}{warm} during={what} path={} count={} total_ms={:.1} longest_ms={:.1}",
                            if held { "held" } else { "rebuilt" },
                            p.name,
                            p.count,
                            p.total_ns as f64 / 1e6,
                            p.max_ns as f64 / 1e6,
                        );
                    }
                }
            }
            let path = |p| {
                snap.get(p)
                    .map_or((0, 0, 0), |s| (s.count, s.total_ns, s.max_ns))
            };
            let (passes, locked_ns, locked_max) = path(k2_mpc_base::timers::Path::UndoLocked);
            let (rebuilds, rebuild_ns, _) = path(k2_mpc_base::timers::Path::UndoRebuild);
            let (plans_off, plan_off_ns, _) = path(k2_mpc_base::timers::Path::UndoPlanOff);
            let (carries, carry_ns, _) = path(k2_mpc_base::timers::Path::UndoPlanCarry);
            // every plan the undo made, off the lock or on it: each after the first was made
            // again, and those not off it were made on the lock once the plans off it couldn't stand
            let (plans, _, _) = path(k2_mpc_base::timers::Path::UndoPlan);
            if let Some((longest, n, total)) = typed {
                let ms = |ns: u64| ns as f64 / 1e6;
                println!(
                    "MANY-REBUILD-LOCK places={places}{shared} later={later} step={} round={round}{warm} edit_lock_ms={edit_ms:.1} undo_ms={:.1} locked_passes={passes} locked_ms={:.1} longest_locked_pass_ms={:.1} rebuilds={rebuilds} rebuild_ms={:.1} plans_off={plans_off} plan_off_ms={:.1} carries={carries} carry_ms={:.1} typed={n} typist_longest_wait_ms={longest:.1} typist_mean_wait_ms={:.2} plans={plans} replans={} on_lock={}",
                    if held { "held" } else { "rebuilt" },
                    cost.ms,
                    ms(locked_ns),
                    ms(locked_max),
                    ms(rebuild_ns),
                    ms(plan_off_ns),
                    ms(carry_ns),
                    total / n.max(1) as f64,
                    plans.saturating_sub(1),
                    plans.saturating_sub(plans_off),
                );
                taken.push(BarRound {
                    warmup: warming,
                    edit_ms,
                    undo_ms: ms(locked_ns),
                    wait_ms: longest,
                });
                // the bars, once every round of this step kind ran (the warm-ups too, which they
                // never read): the median of the undo's time under the lock (every pass) at most
                // the median of the same edit's own plus 20 % (one draw of the store's commit,
                // under the lock in both, swings tenfold); and with `--wait-bar-ms`, the typist's
                // (`bars`). Not with `--parts 1` (a diagnosis: the hooks build's scopes slow both
                // sides)
                if i + 1 == each && !parts {
                    let step = if held { "held" } else { "rebuilt" };
                    let b = bars(&taken, wait_bar, wait_cap);
                    println!(
                        "MANY-BAR undo-lock places={places}{shared} step={step} compaction=off-in-both rounds={} warmup={warmup} edit_lock_ms={:.1} edit_lock_spread_ms={} undo_locked_ms={:.1} undo_locked_spread_ms={} bar_ms={:.1} within={}",
                        b.rounds,
                        b.edit_med,
                        b.edit_spread,
                        b.undo_med,
                        b.undo_spread,
                        b.lock_bar,
                        if b.lock_ok { "yes" } else { "no" }
                    );
                    // the typist: each measured round's wait beside its edit's lock time, to see
                    // whether a spike follows the disk
                    if wait_bar > 0 {
                        println!(
                            "MANY-BAR typist-wait places={places}{shared} step={step} rounds={} warmup={warmup} typist_longest_wait_ms={:.1} worst_round_ms={:.1} bar_ms={wait_bar} cap_ms={wait_cap} rounds_wait_over_edit_lock_ms=[{}] within={}",
                            b.rounds,
                            b.wait_med,
                            b.worst,
                            b.per.join(","),
                            if b.wait_ok { "yes" } else { "no" }
                        );
                    }
                    not_met |= !b.lock_ok || !b.wait_ok;
                    taken.clear();
                }
            }
            println!(
                "MANY-REBUILD places={places}{shared} later={later} text_bytes={} engine={} step={}{warm} conflict={conflict} undo_ms={:.1} peak_mib={:.1} after_mib={:.1} later_changes_s={later_s:.1}",
                c.before.len(),
                if native { "native" } else { "yrs" },
                if held { "held" } else { "rebuilt" },
                cost.ms,
                mib(cost.peak),
                mib(cost.after),
            );
            let Open { store, mgr, s, .. } = o;
            drop(s);
            mgr.release().unwrap_or_else(|e| no("release", &e));
            drop((mgr, store));
            // with `--reads 1`: the reads of the runs the undo put back, from a fresh session (its
            // provenance map built from the store by the first blame), then warm: the whole doc
            // and one line
            if reads && !conflict {
                let o = open(&dir, native, &config, None);
                let conn = o.join("reader", ParticipantKind::Person);
                let blame = |lines: Option<LineRange>| {
                    let t = Instant::now();
                    o.s.blame(conn, ROOT, lines)
                        .unwrap_or_else(|e| no("blame", &e));
                    t.elapsed().as_secs_f64() * 1e3
                };
                let line = || {
                    Some(LineRange {
                        root: ROOT.into(),
                        first: 2,
                        last: 2,
                    })
                };
                let (first, line_first) = (blame(None), blame(line()));
                let (doc, one) = (blame(None), blame(line()));
                println!(
                    "MANY-READS places={places} step={}{warm} packed={} first_blame_ms={first:.1} first_line_ms={line_first:.1} blame_ms={doc:.1} line_ms={one:.1}",
                    if held { "held" } else { "rebuilt" },
                    if unpacked { "no" } else { "yes" },
                );
                let Open { store, mgr, s, .. } = o;
                drop(s);
                mgr.release().unwrap_or_else(|e| no("release", &e));
                drop((mgr, store));
            }
        }
        // both step kinds judged and printed, then a bar not met fails the run
        if not_met {
            die("a bar not met (MANY-BAR above)");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// One round of a step kind with a typist, as the bars take it: its edit's own time under the
/// lock, the undo's time under the lock (every pass), the typist's longest wait, and whether it
/// was a warm-up round (`--warmup`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarRound {
    warmup: bool,
    edit_ms: f64,
    undo_ms: f64,
    wait_ms: f64,
}

/// What a step kind's bars read of its rounds, and their verdicts.
#[derive(Debug, PartialEq)]
struct Bars {
    /// How many rounds the bars read.
    rounds: usize,
    edit_med: f64,
    edit_spread: String,
    undo_med: f64,
    undo_spread: String,
    /// The undo's bar: the edit's median plus 20 %.
    lock_bar: f64,
    lock_ok: bool,
    wait_med: f64,
    worst: f64,
    /// Each round's longest wait over its edit's lock time.
    per: Vec<String>,
    wait_ok: bool,
}

/// A step kind's bars over `all` its rounds: the measured rounds alone, never a warm-up. The
/// median of the undo's time under the lock at most the median of the edit's own plus 20 %; and
/// with `wait_bar` (ms; 0: none), the median of the rounds' longest typist waits under it and no
/// round's over `wait_cap`. (Plant `warmup-counted`, `MPC_PERF_PLANT`: the warm-ups read as
/// measured rounds: caught by the row `bar_tests::the_bars_read_the_measured_rounds_alone`.)
fn bars(all: &[BarRound], wait_bar: u64, wait_cap: u64) -> Bars {
    let counted = std::env::var("MPC_PERF_PLANT").as_deref() == Ok("warmup-counted");
    let m: Vec<&BarRound> = all.iter().filter(|r| counted || !r.warmup).collect();
    let (edit_med, edit_spread) = med_spread(m.iter().map(|r| r.edit_ms));
    let (undo_med, undo_spread) = med_spread(m.iter().map(|r| r.undo_ms));
    let lock_bar = edit_med * 1.2;
    let (wait_med, _) = med_spread(m.iter().map(|r| r.wait_ms));
    let worst = m.iter().map(|r| r.wait_ms).fold(0f64, f64::max);
    Bars {
        rounds: m.len(),
        edit_med,
        edit_spread,
        undo_med,
        undo_spread,
        lock_bar,
        lock_ok: undo_med <= lock_bar,
        wait_med,
        worst,
        per: m
            .iter()
            .map(|r| format!("{:.1}/{:.1}", r.wait_ms, r.edit_ms))
            .collect(),
        wait_ok: wait_bar == 0 || (wait_med < wait_bar as f64 && worst < wait_cap as f64),
    }
}

/// The median of `v`, and its spread: `min..max` and every value, in the order taken.
fn med_spread(v: impl Iterator<Item = f64>) -> (f64, String) {
    let taken: Vec<f64> = v.collect();
    let mut s = taken.clone();
    s.sort_unstable_by(f64::total_cmp);
    let n = s.len();
    let med = match n {
        0 => 0.0,
        _ if n % 2 == 1 => s[n / 2],
        _ => (s[n / 2 - 1] + s[n / 2]) / 2.0,
    };
    let all: Vec<String> = taken.iter().map(|x| format!("{x:.1}")).collect();
    let spread = match n {
        0 => "none".to_owned(),
        _ => format!("{:.1}..{:.1}[{}]", s[0], s[n - 1], all.join(",")),
    };
    (med, spread)
}

/// Where position `p` of the text after `c`'s step is in the text before it (`p` outside every
/// place).
fn before_at(c: &Case, p: usize) -> usize {
    // each place's hunk, where it is after the step: growth of the ones before it added
    let mut grown = 0;
    for h in &c.hunks {
        if h.start + grown >= p {
            break;
        }
        grown += h.insert.len() - (h.end - h.start);
    }
    p - grown
}

// ---------------------------------------------------------------- an undo of several large steps

/// What an undo of several large steps as one request holds while its run holds (undo spec U17,
/// v1.20: each redo entry keeps its run, one owner by the cache), and the redo of them all:
///
///   k2-mpc-perf manyplaces-multi [--places 400000] [--steps 4] [--units 400000] [--rounds 5]
///     [--engine yrs|native] --work DIR
///
/// The doc is `word`'s text; `--steps` edits by one person each replace `the` by `that` in every
/// `--steps`-th of `--places` places (apart: no step touches another's window). Then one undo of
/// them all, as one request, and one redo of them all: each timed, its peak and what it leaves
/// counted, with the held bytes (`Status::undo_held_bytes`, the runs kept beside the cache) after
/// the undo, after the redo, and after someone else's change ends the run (back to before). A
/// `MANY-MULTI` line a round, and a `MANY-MULTI-MID` line of the medians.
pub fn multi(a: &Args) {
    let units = a.u("units", 400_000) as usize;
    let places = a.u("places", 400_000) as usize;
    let k = a.u("steps", 4).max(2) as usize;
    let rounds = a.u("rounds", 5).max(1) as usize;
    let native = native(a);
    let dir = PathBuf::from(a.s("work"));
    let c = replaces(places, units, false, 0);
    // step j: the places j, j + k, j + 2k, ..., where the text stands after the steps before it
    let edits: Vec<Vec<Hunk>> = (0..k)
        .map(|j| {
            let mut shift = 0isize;
            let mut out = Vec::new();
            for (i, h) in c.hunks.iter().enumerate() {
                let grow = h.insert.len() as isize - (h.end - h.start) as isize;
                match (i % k).cmp(&j) {
                    std::cmp::Ordering::Less => shift += grow,
                    std::cmp::Ordering::Equal => out.push(Hunk {
                        start: (h.start as isize + shift) as usize,
                        end: (h.end as isize + shift) as usize,
                        insert: h.insert.clone(),
                    }),
                    std::cmp::Ordering::Greater => {}
                }
            }
            out
        })
        .collect();
    let mut taken: Vec<[f64; 6]> = Vec::new();
    for round in 0..rounds {
        let mut config = Config::default();
        config.undo_max_bytes = UNDO_RAISED;
        (config.edit_rate_per_s, config.edit_burst) = (1_000_000, 1_000_000);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("work dir");
        let o = open(&dir, native, &config, Some(&c.before));
        let (pat, robin) = (
            o.join("pat", ParticipantKind::Person),
            o.join("robin", ParticipantKind::Person),
        );
        for e in &edits {
            o.s.edit(pat, text_edit(e), None)
                .unwrap_or_else(|e| no("a step", &e));
        }
        same("the steps", &o.read(pat).1, &c.after);
        let before = held_bytes(&o);
        let (undo, ok) = measured(
            0,
            || o.s.undo(pat, k),
            |r| matches!(r, Ok(UndoOutcome::Applied { steps, .. }) if steps == k),
        );
        if !ok {
            die("the undo of the steps didn't apply");
        }
        same("the undo of the steps", &o.read(pat).1, &c.before);
        let during = held_bytes(&o);
        let (redo, ok) = measured(
            0,
            || o.s.redo(pat, k),
            |r| matches!(r, Ok(UndoOutcome::Applied { steps, .. }) if steps == k),
        );
        if !ok {
            die("the redo of the steps, right after their undo, didn't apply");
        }
        same("the redo of the steps", &o.read(pat).1, &c.after);
        let after_redo = held_bytes(&o);
        // undone again, then someone else's change ends the run
        if !matches!(o.s.undo(pat, k), Ok(UndoOutcome::Applied { .. })) {
            die("the second undo didn't apply");
        }
        let z = vec![Hunk {
            start: 0,
            end: 0,
            insert: "z\n".to_owned(),
        }];
        o.s.edit(robin, text_edit(&z), None)
            .unwrap_or_else(|e| no("someone else's change", &e));
        let ended = held_bytes(&o);
        println!(
            "MANY-MULTI places={places} steps={k} text_bytes={} engine={} round={round} undo_ms={:.1} undo_peak_mib={:.1} undo_after_mib={:.1} held_before_mib={:.2} held_during_run_mib={:.2} redo_ms={:.1} redo_peak_mib={:.1} held_after_redo_mib={:.2} held_after_run_ended_mib={:.2}",
            c.before.len(),
            if native { "native" } else { "yrs" },
            undo.ms,
            mib(undo.peak),
            mib(undo.after),
            mib(before as i64),
            mib(during as i64),
            redo.ms,
            mib(redo.peak),
            mib(after_redo as i64),
            mib(ended as i64),
        );
        if ended != before {
            die("the held bytes are not back to what they were before the run once it ended");
        }
        taken.push([
            undo.ms,
            mib(undo.peak),
            mib(during as i64),
            redo.ms,
            mib(redo.peak),
            mib(undo.after),
        ]);
        let Open { store, mgr, s, .. } = o;
        drop(s);
        mgr.release().unwrap_or_else(|e| no("release", &e));
        drop((mgr, store));
    }
    let med = |i: usize| {
        let mut v: Vec<f64> = taken.iter().map(|t| t[i]).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    println!(
        "MANY-MULTI-MID places={places} steps={k} engine={} rounds={rounds} undo_ms={:.1} undo_peak_mib={:.1} undo_after_mib={:.1} held_during_run_mib={:.2} redo_ms={:.1} redo_peak_mib={:.1}",
        if native { "native" } else { "yrs" },
        med(0),
        med(1),
        med(5),
        med(2),
        med(3),
        med(4),
    );
}

/// The bytes of the regions `o`'s undo steps keep beside the cache (`Status::undo_held_bytes`).
fn held_bytes(o: &Open) -> u64 {
    let st = o.s.status();
    st.unwrap_or_else(|e| no("status", &e)).undo_held_bytes
}

#[cfg(test)]
mod bar_tests {
    use super::*;

    fn round(warmup: bool, edit_ms: f64, undo_ms: f64, wait_ms: f64) -> BarRound {
        BarRound {
            warmup,
            edit_ms,
            undo_ms,
            wait_ms,
        }
    }

    /// The bars read the measured rounds alone: warm-up rounds of extreme values, first as
    /// `--warmup` runs them, change no median, spread or verdict. Control: the same values read
    /// as measured rounds turn both verdicts, so the row can fail. Plant `warmup-counted`
    /// (`MPC_PERF_PLANT`) is caught at the row's assert.
    #[test]
    fn the_bars_read_the_measured_rounds_alone() {
        let measured = [
            round(false, 100.0, 105.0, 50.0),
            round(false, 110.0, 115.0, 60.0),
            round(false, 120.0, 125.0, 70.0),
        ];
        let warm = [round(true, 1.0, 5000.0, 9000.0); 2];
        let mixed: Vec<BarRound> = warm.iter().chain(measured.iter()).copied().collect();
        let alone = bars(&measured, 1000, 2000);
        let as_measured: Vec<BarRound> = mixed
            .iter()
            .map(|r| BarRound {
                warmup: false,
                ..*r
            })
            .collect();
        let wrong = bars(&as_measured, 1000, 2000);
        assert!(
            wrong != alone && wrong.rounds == 5 && !wrong.lock_ok && !wrong.wait_ok,
            "control: a warm-up's values read as measured change the bars: {wrong:?}"
        );
        assert_eq!(
            bars(&mixed, 1000, 2000),
            alone,
            "row: the bars read the measured rounds alone, never a warm-up"
        );
        assert_eq!(
            (alone.rounds, alone.edit_med, alone.undo_med),
            (3, 110.0, 115.0),
            "row: the measured rounds' medians"
        );
        assert_eq!(
            (alone.wait_med, alone.worst),
            (60.0, 70.0),
            "row: the measured rounds' typist waits"
        );
        assert_eq!(
            (alone.edit_spread.as_str(), alone.undo_spread.as_str()),
            (
                "100.0..120.0[100.0,110.0,120.0]",
                "105.0..125.0[105.0,115.0,125.0]"
            ),
            "row: the measured rounds' spreads"
        );
        assert_eq!(
            alone.per,
            ["50.0/100.0", "60.0/110.0", "70.0/120.0"],
            "row: each measured round's wait over its edit"
        );
        assert!(
            alone.lock_ok && alone.wait_ok,
            "row: the measured rounds are within both bars: {alone:?}"
        );
    }
}
