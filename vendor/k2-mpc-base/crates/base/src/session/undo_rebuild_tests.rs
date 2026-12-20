//! Text undo steps held by their change (undo spec U6, v1.19; `live/steps.rs`,
//! `session/rebuild.rs`): a step's regions are a cache, and a step that let them go is rebuilt
//! from the store when it is used, **exactly** as it would stand had it been held.
//!
//! - [`rebuilt_steps_equal_held_ones`] (the oracle): over seeded histories with two people and
//!   an agent (edits of one place and of many, typing groups, outside saves, reverts, undo and
//!   redo of one step and of several in one request, `--partial`, `replace_text`,
//!   `write --base`, `sed`, a restore), on each engine: after every call, every held step of
//!   every participant equals its rebuild from the store (its regions, field for field, and
//!   whether a change touched it); and a twin session whose steps all let their regions go
//!   before each undo and redo (rebuilt on the lock, or off it on odd seeds) answers every call
//!   as the held one does, with the same text, the same change events and the same stacks. A
//!   third twin checks every push ([`Config::undo_check_every`]) and finds no difference.
//!   Seeds and counts are printed (`UNDO-REBUILD`); [`a_planted_difference_fails_the_oracle`]
//!   is its control.
//! - [`plans_off_the_lock_answer_as_on_it`]: an undo or redo planned off the session's lock
//!   while someone else's change lands answers as the same request planned on the lock after
//!   that change (carried through it, or planned again); [`a_carry_through_a_touching_change_fails_the_oracle`]
//!   is its control.
//! - Rows: windows that touch, split by both bounds; steps of one request that touch each
//!   other's windows, either way; a redacted hunk (blanked, or a pending record's kept text);
//!   a purge between a rebuild off the lock and its install; a record without roots on the
//!   way back; the revert window kept for live steps past its size rule, the age rule winning;
//!   the step bound's honest answer and its control (plant `history-lost-bound-everywhere`); the
//!   edit's `undoable`; the push check; two people in one word; a deleted doc's rows.
//!
//! Two people writing under **one shared writer** (a writers cap of 1), where another's change
//! moves the writer a plan off the lock was made with: [`sharers_plans_off_the_lock_answer_as_on_it`]
//! (the plan-off oracle at cap 1), [`sharers_undo_off_the_lock_answers_as_on_it`] (twins, by shape,
//! held and rebuilt, one step and two) and [`sharers_change_is_carried_not_planned_again`] (carried,
//! never made again; plant `plan-refuses-a-moved-writer`), [`sharers_change_through_a_minted_plan_is_planned_again`]
//! (the one plan made again for it, constructed). [`two_people_in_one_word_undo_in_turn`]
//! keeps one writer each.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};

use super::live::steps::for_tests::{
    self, BETWEEN, BETWEEN_WHILE_PLAN_HOLDS, CARRY_IGNORES_WINDOWS, EVICT_BEFORE_UNDO,
    KEEP_CARRIED_WITH_RUN, REBUILD_DIFFERS,
};
use super::undo::Made;
use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore, Seq};
use crate::text::diff::Hunk;

struct H {
    now: AtomicU64,
    events: Mutex<Vec<AuditEvent>>,
}

impl Host for H {
    /// Everyone an owner: a revert of someone else's change, a purge.
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
    fn on_event(&self, e: &AuditEvent) {
        self.events.lock().unwrap().push(e.clone());
    }
}

const MD: TextFilePack = TextFilePack::new("markdown", 1 << 22);
const ROOT: &str = TextFilePack::ROOT;

/// An engine column: the same row on each engine a doc can be made on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Yrs,
    #[cfg(feature = "native")]
    Native,
}

fn cols() -> Vec<Col> {
    #[cfg(feature = "native")]
    return vec![Col::Yrs, Col::Native];
    #[cfg(not(feature = "native"))]
    vec![Col::Yrs]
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

/// The host's native keys (a build with the native engine).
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

fn base_config() -> Config {
    Config {
        edit_rate_per_s: 1_000_000,
        edit_burst: 1_000_000,
        idle_leave_ms: u64::MAX / 4,
        native_beta: true,
        // the oracle compares steps as they were made: no push check turns one held
        undo_check_every: 0,
        ..Config::default()
    }
}

struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    host: Arc<H>,
    mgr: SessionManager,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A store with the history details on (`details`: a step an undo or a redo made is held by its
/// change) or off, and a manager over it.
fn fx_details(tag: &str, c: Config, details: bool) -> Fx {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2mb-undo-rebuild-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ws")).unwrap();
    let settings = crate::store::StoreSettings::DEFAULT.with_history_details(details);
    let path = dir.join("docs.redb");
    let store = Arc::new(DocStore::open_with(path, settings).unwrap());
    let host = Arc::new(H {
        now: AtomicU64::new(1_000_000),
        events: Mutex::new(Vec::new()),
    });
    let mgr = SessionManager::new(store.clone(), host.clone(), c);
    #[cfg(feature = "native")]
    let mgr = mgr.with_native_keys(Arc::new(Keys));
    Fx {
        dir,
        store,
        host,
        mgr,
    }
}

fn key() -> DocKey {
    DocKey {
        space: "ws".into(),
        path: "a.md".into(),
    }
}

/// A doc: its session, its file, and ann, bob (people) and bot (an agent).
struct Doc {
    fx: Fx,
    s: Arc<Session>,
    file: PathBuf,
    ann: ConnId,
    bob: ConnId,
    bot: ConnId,
    events: std::sync::mpsc::Receiver<std::sync::Arc<ChangeEvent>>,
}

impl Doc {
    fn open(tag: &str, c: Config, text: &str, col: Col) -> Doc {
        Self::open_details(tag, c, text, col, true)
    }

    /// [`Doc::open`], the store's history details on (`details`) or off.
    fn open_details(tag: &str, c: Config, text: &str, col: Col, details: bool) -> Doc {
        let fx = fx_details(tag, c, details);
        let file = fx.dir.join("ws").join("a.md");
        fs::write(&file, text).unwrap();
        let s = fx
            .mgr
            .open_file_with(Arc::new(MD), &key(), &file, &fx.dir.join("ws"), &col.opts())
            .unwrap();
        let p = |pid: &str, kind| Participant::new(pid, pid, "#123456", kind, "tab");
        let ann = s
            .join(p("ann", ParticipantKind::Person), Stay::Held)
            .unwrap()
            .conn;
        let bob = s
            .join(p("bob", ParticipantKind::Person), Stay::Held)
            .unwrap()
            .conn;
        let bot = s
            .join(
                p("bot", ParticipantKind::Agent).on_behalf_of("ann"),
                Stay::Held,
            )
            .unwrap()
            .conn;
        let events = s.subscribe(ann).unwrap();
        Doc {
            fx,
            s,
            file,
            ann,
            bob,
            bot,
            events,
        }
    }

    fn text(&self) -> String {
        self.s.read(self.ann).unwrap().text_by_root[0].1.clone()
    }

    fn version(&self) -> Seq {
        self.s.status().unwrap().version
    }

    fn id(&self) -> u64 {
        self.fx.store.find(&key()).unwrap().expect("stored")
    }

    /// The change events since the last call: (version, pid, kind, hunks).
    fn events(&self) -> Vec<(Seq, String, ChangeKind, Vec<Hunk>)> {
        self.events
            .try_iter()
            .map(std::sync::Arc::unwrap_or_clone)
            .map(|e| (e.version, e.pid, e.kind, e.hunks))
            .collect()
    }

    /// An outside save: the file written back, then changed by `f`, and read.
    fn outside(&self, f: impl FnOnce(&str) -> String) -> String {
        self.s.flush(self.ann).unwrap();
        let now = fs::read_to_string(&self.file).unwrap();
        fs::write(&self.file, f(&now)).unwrap();
        format!("{:?}", self.s.check_disk().map(|_| ()))
    }

    fn conn(&self, who: usize) -> ConnId {
        [self.ann, self.bob, self.bot][who]
    }
}

const PIDS: [&str; 3] = ["ann", "bob", "bot"];

fn hunk(start: usize, end: usize, insert: &str) -> Vec<Edit> {
    vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }],
    }]
}

/// A character boundary of `t`, at random.
fn at(rng: &mut SmallRng, t: &str) -> usize {
    let b: Vec<usize> = t.char_indices().map(|(i, _)| i).chain([t.len()]).collect();
    b[rng.gen_range(0..b.len())]
}

/// A range of `t` on character boundaries, at most `max` characters long.
fn range(rng: &mut SmallRng, t: &str, max: usize) -> (usize, usize) {
    let s = at(rng, t);
    let n = rng.gen_range(0..=max);
    let e = t[s..].char_indices().nth(n).map_or(t.len(), |(i, _)| s + i);
    (s, e)
}

fn word(rng: &mut SmallRng) -> String {
    const W: [&str; 8] = ["ab", "cd", "x", "é", "中文", "fox ", "\n", "the"];
    W[rng.gen_range(0..W.len())].to_owned()
}

/// Hunks at several places of `t`, sorted and apart.
fn many(rng: &mut SmallRng, t: &str) -> Vec<Hunk> {
    let mut hs: Vec<Hunk> = Vec::new();
    for _ in 0..rng.gen_range(2..5) {
        let (s, e) = range(rng, t, 3);
        if hs.iter().any(|h| s <= h.end + 1 && h.start <= e + 1) {
            continue;
        }
        hs.push(Hunk {
            start: s,
            end: e,
            insert: word(rng),
        });
    }
    hs.sort_by_key(|h| h.start);
    hs
}

/// One call of a history, drawn from the held twin's text (every twin's is the same).
#[derive(Debug, Clone)]
enum Op {
    Edit(usize, Vec<Hunk>),
    Type(usize, usize, Vec<String>),
    Outside(usize, usize, String),
    Revert(Seq, bool),
    Undo(usize, usize, bool),
    Redo(usize, usize, bool),
    Replace(usize, usize, usize, String),
    WriteBase(Seq, String),
    Sed(char, char),
    Name,
    Restore(usize),
    Idle,
}

fn draw(rng: &mut SmallRng, d: &Doc, texts_at: &[(Seq, String)], named: usize) -> Op {
    let t = d.text();
    let v = d.version();
    match rng.gen_range(0..100) {
        0..=17 => {
            let who = rng.gen_range(0..3);
            let hs = if rng.gen_bool(0.3) {
                many(rng, &t)
            } else {
                let (s, e) = range(rng, &t, 4);
                vec![Hunk {
                    start: s,
                    end: e,
                    insert: if rng.gen_bool(0.7) {
                        word(rng)
                    } else {
                        String::new()
                    },
                }]
            };
            Op::Edit(who, hs)
        }
        18..=27 => {
            let keys = (0..rng.gen_range(1..5))
                .map(|_| ["a", "b", "c", "\u{8}"][rng.gen_range(0..4)].to_owned())
                .collect();
            Op::Type(rng.gen_range(0..2), at(rng, &t), keys)
        }
        28..=33 => {
            let (s, e) = range(rng, &t, 3);
            Op::Outside(s, e, word(rng))
        }
        34..=38 => Op::Revert(
            v.saturating_sub(rng.gen_range(0..8)).max(1),
            rng.gen_bool(0.5),
        ),
        39..=58 => Op::Undo(rng.gen_range(0..3), rng.gen_range(1..4), rng.gen_bool(0.3)),
        59..=73 => Op::Redo(rng.gen_range(0..3), rng.gen_range(1..4), rng.gen_bool(0.3)),
        74..=79 => {
            let (s, e) = range(rng, &t, 5);
            Op::Replace(rng.gen_range(0..2), s, e, word(rng))
        }
        80..=85 => {
            let back = rng.gen_range(0..texts_at.len().min(6));
            let (base, bt) = &texts_at[texts_at.len() - 1 - back];
            let (s, e) = range(rng, bt, 3);
            Op::WriteBase(*base, format!("{}{}{}", &bt[..s], word(rng), &bt[e..]))
        }
        86..=89 => {
            let from = ['a', 'o', 'e', 'x'][rng.gen_range(0..4)];
            let to = ['A', 'O', 'E', 'X'][rng.gen_range(0..4)];
            Op::Sed(from, to)
        }
        90..=92 => Op::Name,
        93..=95 if named > 0 => Op::Restore(rng.gen_range(0..named)),
        _ => Op::Idle,
    }
}

/// Apply `op` to `d` (`vids`: its named versions, in order); what it answered, as text.
fn apply(d: &Doc, op: &Op, vids: &mut Vec<crate::store::VersionId>) -> String {
    let s = &d.s;
    match op {
        Op::Edit(who, hs) => format!(
            "{:?}",
            s.edit(
                d.conn(*who),
                vec![Edit::Text {
                    root: ROOT.into(),
                    hunks: hs.clone(),
                }],
                None
            )
        ),
        Op::Type(who, at, keys) => {
            let mut out = String::new();
            let mut at = *at;
            for k in keys {
                let opts = EditOptions::new().group("typing");
                let r = s.edit_with_options(d.conn(*who), ROOT, &opts, |t: &str| {
                    let mut t = t.to_owned();
                    if k == "\u{8}" {
                        if let Some((i, _)) = t[..at.min(t.len())].char_indices().next_back() {
                            t.replace_range(i..at, "");
                            at = i;
                        }
                    } else if t.is_char_boundary(at) {
                        t.insert_str(at, k);
                        at += k.len();
                    }
                    Ok::<_, ()>(t)
                });
                out.push_str(&format!("{:?};", r.map(|o| o.map(|e| e.version))));
                d.fx.host.now.fetch_add(10, Ordering::SeqCst);
            }
            out
        }
        Op::Outside(a, b, w) => d.outside(|t| {
            let (a, b) = ((*a).min(t.len()), (*b).min(t.len()));
            match (t.is_char_boundary(a), t.is_char_boundary(b)) {
                (true, true) => format!("{}{w}{}", &t[..a], &t[b..]),
                _ => format!("{t}{w}"),
            }
        }),
        Op::Revert(c, partial) => format!("{:?}", s.revert(d.ann, *c, *partial)),
        Op::Undo(who, n, partial) | Op::Redo(who, n, partial) => {
            let mut req = UndoRequest::steps(*n);
            if *partial {
                req = req.mode(UndoMode::Partial);
            }
            let r = match op {
                Op::Undo(..) => s.undo_with(d.conn(*who), &req),
                _ => s.redo_with(d.conn(*who), &req),
            };
            format!("{r:?}")
        }
        Op::Replace(who, a, b, w) => {
            let t = d.text();
            let (a, b) = ((*a).min(t.len()), (*b).min(t.len()));
            let new = match (t.is_char_boundary(a), t.is_char_boundary(b)) {
                (true, true) => format!("{}{w}{}", &t[..a], &t[b..]),
                _ => format!("{t}{w}"),
            };
            format!("{:?}", s.replace_text(d.conn(*who), ROOT, &new))
        }
        Op::WriteBase(base, new) => format!("{:?}", s.write_base(d.bot, ROOT, *base, new)),
        Op::Sed(from, to) => {
            let argv = vec![
                "sed".to_owned(),
                "-i".to_owned(),
                format!("s/{from}/{to}/g"),
            ];
            format!(
                "{:?}",
                s.run_tool(d.bot, ROOT, &argv, b"")
                    .map(|o| (o.exit, o.stdout.len()))
            )
        }
        Op::Name => {
            let r = s.name_version(d.ann, &format!("v{}", vids.len()), None);
            if let Ok(v) = &r {
                vids.push(*v);
            }
            format!("{:?}", r.map(|_| ()))
        }
        Op::Restore(k) => format!("{:?}", s.restore(d.ann, vids[*k])),
        Op::Idle => {
            d.fx.host.now.fetch_add(2_000, Ordering::SeqCst);
            "idle".into()
        }
    }
}

/// What the oracle counted.
#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    ops: usize,
    /// Held steps compared with their rebuild.
    compared: usize,
    /// Of which steps an undo or a redo made, and typing groups.
    compared_made_by_undo: usize,
    compared_groups: usize,
    /// Rebuilds that differed from the held step (regions or touch), or said history gone.
    differed: usize,
    /// Undo and redo calls applied with every step rebuilt.
    undos_rebuilt: usize,
    /// Pushes the checking twin found rebuilt otherwise.
    check_found: usize,
    /// Calls whose answer, text, events or stacks differed between the twins.
    twins_differ: usize,
}

/// One seeded history on `col`: the held twin (every step holds its regions, each compared
/// with its rebuild after every call), the evicting twin (every step lets its regions go before
/// each undo and redo; `off`: rebuilt off the lock) and the checking twin (every push checked).
fn run_case(seed: u64, col: Col, ops: usize, off: bool) -> Counts {
    let start = "the quick brown fox\njumps over the lazy dog\n".repeat(3);
    let held = Doc::open(
        "held",
        Config {
            undo_max_bytes: usize::MAX / 4,
            ..base_config()
        },
        &start,
        col,
    );
    let evicting = Doc::open(
        "evicting",
        Config {
            undo_rebuild_locked_max: if off { 0 } else { u64::MAX },
            ..base_config()
        },
        &start,
        col,
    );
    let checking = Doc::open(
        "checking",
        Config {
            undo_check_every: 1,
            ..base_config()
        },
        &start,
        col,
    );
    let twins = [&held, &evicting, &checking];
    let mut vids: [Vec<crate::store::VersionId>; 3] = Default::default();
    let mut rng = SmallRng::seed_from_u64(seed);
    let mut texts_at = vec![(held.version(), held.text())];
    let mut c = Counts::default();
    for k in 0..ops {
        let op = draw(&mut rng, &held, &texts_at, vids[0].len());
        let mut answers = Vec::new();
        for (t, d) in twins.iter().enumerate() {
            if t == 1 {
                // every step lets its regions go before every call: each use rebuilds it
                d.s.evict_all_for_tests().unwrap();
            }
            let evict = t == 1 && matches!(op, Op::Undo(..) | Op::Redo(..));
            let vt = &mut vids[t];
            let a = match evict {
                true => {
                    let mut a = None;
                    for_tests::with(&EVICT_BEFORE_UNDO, || a = Some(apply(d, &op, vt)));
                    a.expect("ran")
                }
                false => apply(d, &op, vt),
            };
            answers.push((a, d.text(), d.events(), steps_shape(d)));
        }
        c.ops += 1;
        if matches!(op, Op::Undo(..) | Op::Redo(..)) && answers[1].0.contains("Applied") {
            c.undos_rebuilt += 1;
        }
        for t in 1..3 {
            if answers[t] != answers[0] {
                c.twins_differ += 1;
                eprintln!(
                    "UNDO-REBUILD seed {seed} col {col:?} call {k} {op:?}: twin {t} differs:\n  held: {:?}\n  twin: {:?}",
                    answers[0], answers[t]
                );
            }
        }
        // every held step equals its rebuild
        for pid in PIDS {
            for p in held.s.steps_rebuilt_for_tests(pid).unwrap() {
                c.compared += 1;
                match &p.made {
                    Made::Step(_) => c.compared_made_by_undo += 1,
                    Made::Group(_) => c.compared_groups += 1,
                    _ => {}
                }
                if p.rebuilt.as_ref().ok() != Some(&p.held) {
                    c.differed += 1;
                    eprintln!(
                        "UNDO-REBUILD seed {seed} col {col:?} call {k} {op:?}: {pid}'s step {} ({:?}) rebuilt other than held:\n  held: {:?}\n  rebuilt: {:?}",
                        p.seq, p.made, p.held, p.rebuilt
                    );
                }
            }
        }
        texts_at.push((held.version(), held.text()));
        texts_at.dedup_by_key(|x| x.0);
    }
    let found: usize = checking
        .fx
        .host
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, AuditEvent::UndoStepMismatch { .. }))
        .count();
    c.check_found = found;
    c
}

/// Each participant's stacks: (redo stack, change, how it was made), whether or not it holds
/// its regions.
fn steps_shape(d: &Doc) -> Vec<(String, bool, Seq, String)> {
    PIDS.iter()
        .flat_map(|pid| {
            d.s.steps_for_tests(pid)
                .unwrap()
                .into_iter()
                .map(move |(redo, seq, made, _)| (pid.to_string(), redo, seq, format!("{made:?}")))
        })
        .collect()
}

fn cases() -> u64 {
    std::env::var("UNDO_REBUILD_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24)
}

/// The oracle (module docs).
#[test]
fn rebuilt_steps_equal_held_ones() {
    let n = cases();
    let ops = 60;
    for col in cols() {
        let mut all = Counts::default();
        for seed in 0..n {
            let c = run_case(seed, col, ops, seed % 2 == 1);
            all.ops += c.ops;
            all.compared += c.compared;
            all.compared_made_by_undo += c.compared_made_by_undo;
            all.compared_groups += c.compared_groups;
            all.differed += c.differed;
            all.undos_rebuilt += c.undos_rebuilt;
            all.twins_differ += c.twins_differ;
            all.check_found += c.check_found;
        }
        println!(
            "UNDO-REBUILD {col:?}: seeds 0..{n}, {} calls, {} held steps compared with their rebuild ({} made by an undo or a redo, {} typing groups), {} differed; {} undos and redos applied with every step rebuilt; twins differing: {}",
            all.ops, all.compared, all.compared_made_by_undo, all.compared_groups, all.differed, all.undos_rebuilt, all.twins_differ
        );
        assert!(
            all.compared_made_by_undo > 0 && all.compared_groups > 0 && all.undos_rebuilt > 0,
            "control: the histories made every kind of step and rebuilt undos: {all:?}"
        );
        assert_eq!(
            all.differed, 0,
            "row: every rebuilt step equals the held one ({col:?})"
        );
        assert_eq!(
            all.twins_differ, 0,
            "row: the twins answer every call alike ({col:?})"
        );
        assert_eq!(
            all.check_found, 0,
            "row: the push check found no step rebuilt otherwise ({col:?})"
        );
    }
}

/// The oracle's control: with a rebuilt step one byte off (the switch the plant
/// `undo-rebuild-differs` also turns), the oracle sees it.
#[test]
fn a_planted_difference_fails_the_oracle() {
    let mut c = Counts::default();
    for_tests::with(&REBUILD_DIFFERS, || c = run_case(3, Col::Yrs, 40, false));
    println!("UNDO-REBUILD control: {c:?}");
    assert!(
        c.differed > 0,
        "control: a planted difference is seen: {c:?}"
    );
    assert!(
        c.twins_differ > 0,
        "control: the twins differ with it: {c:?}"
    );
}

/// Why a plan made off the lock was made again (`live/plan_off.rs`, counted by these names).
const AGAIN: [&str; 13] = [
    "stack_moved",
    "run_read",
    "minted",
    "writer_moved",
    "map_rebuilt",
    "answer",
    "not_one_change",
    "landed_unread",
    "no_record",
    "elements",
    "asked_root",
    "no_roots",
    "window",
];

impl PlanCounts {
    /// Add one call's loop work: the plans made again by why, the plans on the lock.
    fn take(&mut self, work: &std::collections::BTreeMap<&'static str, u64>) {
        for (k, w) in AGAIN.iter().enumerate() {
            let key = format!("undo.plan.again.{w}");
            self.why[k] += work.get(key.as_str()).copied().unwrap_or(0);
        }
        self.tries_spent += work.get("undo.plan.tries_spent").copied().unwrap_or(0);
    }

    fn add(&mut self, c: &PlanCounts) {
        for k in 0..AGAIN.len() {
            self.why[k] += c.why[k];
        }
        self.tries_spent += c.tries_spent;
    }

    /// The plans made again by why, each named with its count (those of none left out).
    fn why_line(&self) -> String {
        let named: Vec<String> = AGAIN
            .iter()
            .zip(self.why)
            .filter(|(_, n)| *n > 0)
            .map(|(w, n)| format!("{w} {n}"))
            .collect();
        format!(
            "made again by why: {} (sum {}); on the lock after the tries: {}",
            named.join(", "),
            self.why.iter().sum::<u64>(),
            self.tries_spent
        )
    }
}

/// What the plan-off oracle counted.
#[derive(Debug, Default, Clone, Copy)]
struct PlanCounts {
    calls: usize,
    /// Undos and redos planned off the lock with a change landing meanwhile.
    landed: usize,
    /// Of the plans off the lock: carried through what landed (each checked against the plan made
    /// again on the lock), and made again.
    carried: u64,
    /// Carried with the check off (the carry's control only).
    carried_unchecked: u64,
    again: u64,
    plans_off: u64,
    /// Steps a landing change copied, under the lock, because a plan still shared them
    /// ([`BETWEEN_WHILE_PLAN_HOLDS`]).
    copied: u64,
    /// Carried through a move of the undoer's writer (another's change under the shared one).
    moved: u64,
    /// Each plan made again, by why (`AGAIN`'s order), and the plans made on the lock once the
    /// plans off it were spent.
    why: [u64; AGAIN.len()],
    tries_spent: u64,
    /// Calls whose answer, text, events or stacks differed between the twins.
    twins_differ: usize,
}

/// One seeded history on `col` for the plan off the lock: the off twin plans every undo and redo
/// off the lock ([`Config::undo_plan_locked_max`] 0) while someone else's change lands, at
/// random (beside the undone places, inside them or far from them); the on twin plans on the
/// lock with the same change made just before. Both must answer alike, with the same text, the
/// same change events and the same stacks: a plan carried through the change, or made again,
/// is the plan made after it. `cap`: a writers cap (`None`: the default).
fn run_plan_off_case(seed: u64, col: Col, ops: usize, cap: Option<usize>) -> PlanCounts {
    let start = "the quick brown fox\njumps over the lazy dog\n".repeat(3);
    let mut held = Config {
        undo_max_bytes: usize::MAX / 4,
        ..base_config()
    };
    // a writers cap: at 1 everybody but the import shares the doc's one writer
    if let Some(w) = cap {
        held.writers_max = w;
    }
    let off = Doc::open(
        "plan-off",
        Config {
            undo_plan_locked_max: 0,
            ..held.clone()
        },
        &start,
        col,
    );
    let on = Doc::open(
        "plan-on",
        Config {
            undo_plan_locked_max: u64::MAX,
            ..held
        },
        &start,
        col,
    );
    let mut vids: [Vec<crate::store::VersionId>; 2] = Default::default();
    let mut rng = SmallRng::seed_from_u64(seed);
    let mut texts_at = vec![(off.version(), off.text())];
    let mut c = PlanCounts::default();
    for k in 0..ops {
        let op = draw(&mut rng, &off, &texts_at, vids[0].len());
        let undoer = match op {
            Op::Undo(who, ..) | Op::Redo(who, ..) => Some(who),
            _ => None,
        };
        // someone else's change, drawn from the text before the call
        let landing = undoer.map(|who| {
            let other = (who + 1 + rng.gen_range(0..2)) % 3;
            let t = off.text();
            let (s, e) = range(&mut rng, &t, 3);
            let ins = if rng.gen_bool(0.7) {
                word(&mut rng)
            } else {
                String::new()
            };
            (other, hunk(s, e, &ins))
        });
        c.calls += 1;
        let _ = crate::differential::take_loop_work();
        // the off twin: the change lands while the plan runs off the lock (when it does)
        let said: Arc<Mutex<Option<String>>> = Arc::default();
        if let Some((who, edit)) = landing.clone() {
            let (s, conn, said) = (off.s.clone(), off.conn(who), said.clone());
            BETWEEN.with(|b| {
                *b.borrow_mut() = Some(Box::new(move || {
                    *said.lock().unwrap() = Some(format!("{:?}", s.edit(conn, edit, None)));
                }))
            });
        }
        let a_off = apply(&off, &op, &mut vids[0]);
        let work = crate::differential::take_loop_work();
        let between_ran = said.lock().unwrap().is_some();
        if !between_ran {
            // planned on the lock (nothing to plan): the change lands after the call
            BETWEEN.with(|b| b.borrow_mut().take());
            if let Some((who, edit)) = landing.clone() {
                let r = off.s.edit(off.conn(who), edit, None);
                *said.lock().unwrap() = Some(format!("{r:?}"));
            }
        } else {
            c.landed += 1;
        }
        c.carried += work.get("undo.plan.carried.checked").copied().unwrap_or(0);
        c.carried_unchecked += work
            .get("undo.plan.carried.unchecked")
            .copied()
            .unwrap_or(0);
        c.again += work.get("undo.plan.again").copied().unwrap_or(0);
        c.plans_off += work.get("undo.plan.off").copied().unwrap_or(0);
        c.copied += work.get("undo.step.copied_on_write").copied().unwrap_or(0);
        c.moved += work.get("undo.plan.writer_moved").copied().unwrap_or(0);
        c.take(&work);
        // the on twin: the same change, before the call when it landed during it, else after
        let mut said_on = None;
        if between_ran {
            if let Some((who, edit)) = &landing {
                said_on = Some(format!(
                    "{:?}",
                    on.s.edit(on.conn(*who), edit.clone(), None)
                ));
            }
        }
        let a_on = apply(&on, &op, &mut vids[1]);
        if !between_ran {
            if let Some((who, edit)) = &landing {
                said_on = Some(format!(
                    "{:?}",
                    on.s.edit(on.conn(*who), edit.clone(), None)
                ));
            }
        }
        let got = (
            a_off,
            said.lock().unwrap().clone(),
            off.text(),
            off.events(),
            steps_shape(&off),
        );
        let want = (a_on, said_on, on.text(), on.events(), steps_shape(&on));
        if got != want {
            c.twins_differ += 1;
            eprintln!(
                "UNDO-PLAN-OFF seed {seed} col {col:?} call {k} {op:?}, landing {landing:?}: the twins differ:\n  off: {got:?}\n  on:  {want:?}"
            );
        }
        texts_at.push((off.version(), off.text()));
        texts_at.dedup_by_key(|x| x.0);
    }
    c
}

/// The plan off the lock: over seeded histories, on each engine, an undo or a redo planned off
/// the lock while someone else's change lands answers as the same request planned on the lock
/// after that change ([`run_plan_off_case`]); a plan carried through the change is also checked
/// against the plan made again on the lock (test builds). Seeds and counts are printed
/// (`UNDO-PLAN-OFF`); [`a_carry_through_a_touching_change_fails_the_oracle`] is its control.
#[test]
fn plans_off_the_lock_answer_as_on_it() {
    let n = cases();
    for col in cols() {
        let mut all = PlanCounts::default();
        // odd seeds: the change lands while the plan still holds the steps it took (shared
        // with the stack: the change copies each step it carries, under the lock)
        let (mut holding, mut copied_odd, mut copied_even) = (0, 0, 0);
        for seed in 0..n {
            let mut c = PlanCounts::default();
            if seed % 2 == 1 {
                for_tests::with(&BETWEEN_WHILE_PLAN_HOLDS, || {
                    c = run_plan_off_case(seed, col, 60, None)
                });
                holding += c.landed;
                copied_odd += c.copied;
            } else {
                c = run_plan_off_case(seed, col, 60, None);
                copied_even += c.copied;
            }
            all.calls += c.calls;
            all.landed += c.landed;
            all.carried += c.carried;
            all.again += c.again;
            all.plans_off += c.plans_off;
            all.copied += c.copied;
            all.twins_differ += c.twins_differ;
            all.add(&c);
        }
        println!(
            "UNDO-PLAN-OFF {col:?}: seeds 0..{n}, {} calls, {} undos and redos planned off the lock with a change landing; {} plans off the lock, {} carried (each checked against the plan made again), {} made again, {}; twins differing: {}",
            all.calls, all.landed, all.plans_off, all.carried, all.again, all.why_line(), all.twins_differ
        );
        println!(
            "UNDO-PLAN-OFF {col:?} copy-on-write: {holding} changes landed while a plan held its steps, {copied_odd} steps copied under the lock then; landed after the plan: {copied_even} copied"
        );
        assert_eq!(
            all.why.iter().sum::<u64>(),
            all.again,
            "control: every plan made again has its why ({col:?}): {}",
            all.why_line()
        );
        assert!(
            all.landed > 0 && all.carried > 0 && all.again > 0,
            "control: plans carried and plans made again: {all:?}"
        );
        assert!(
            holding > 0 && copied_odd > 0,
            "control: a change landed while a plan held its steps, and copied them: {all:?}"
        );
        assert_eq!(
            copied_even, 0,
            "row: a change landing after the plan let its steps go copies none ({col:?})"
        );
        assert_eq!(
            all.twins_differ, 0,
            "row: an undo planned off the lock answers as on it ({col:?})"
        );
    }
}

/// The plan-off oracle's control: a carry that ignores the windows (a change inside the undone
/// places carried as one beside them) makes the twins differ. Under it a region's own check
/// (`Region::transform`: its theirs rebuilds its window) stands aside, as it would see the carry
/// first: the row is the twins' comparison.
#[test]
fn a_carry_through_a_touching_change_fails_the_oracle() {
    let mut c = PlanCounts::default();
    for_tests::with(&CARRY_IGNORES_WINDOWS, || {
        for seed in 0..8 {
            let one = run_plan_off_case(seed, Col::Yrs, 60, None);
            c.twins_differ += one.twins_differ;
            c.carried += one.carried;
            c.carried_unchecked += one.carried_unchecked;
            c.plans_off += one.plans_off;
            c.again += one.again;
            c.landed += one.landed;
        }
    });
    println!("UNDO-PLAN-OFF control: {c:?}");
    assert!(
        c.landed > 0,
        "control: changes landed while plans ran: {c:?}"
    );
    assert!(
        c.carried_unchecked > 0,
        "control: plans were carried through what landed: {c:?}"
    );
    assert!(
        c.twins_differ > 0,
        "control: a carry through a touching change is seen: {c:?}"
    );
}

/// An undo's steps lend their regions to it while its change is made (the change isn't carried
/// through them): a change refused with the doc kept gives them back, and the undo then
/// applies; a change whose store write fails reloads the doc, which clears the stacks, and
/// nothing comes back to them.
#[test]
fn a_failed_undo_gives_its_steps_their_regions_back() {
    use crate::differential::{with_apply_fault, ApplyFault};
    for col in cols() {
        let d = Doc::open("lend", base_config(), "one two three\n", col);
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        d.s.edit(d.ann, hunk(8, 13, "THREE"), None).unwrap();
        assert_eq!(d.text(), "ONE two THREE\n", "control: both steps made");
        let held = d.s.undo_regions_for_tests("ann", false, 2).unwrap();
        assert_eq!(held.len(), 2, "control: two steps, a region each: {held:?}");
        let r = with_apply_fault(ApplyFault::TextRefused, || d.s.undo(d.ann, 2));
        assert!(r.is_err(), "control: the undo's change is refused: {r:?}");
        assert_eq!(d.text(), "ONE two THREE\n", "control: nothing applied");
        assert_eq!(
            d.s.undo_regions_for_tests("ann", false, 2).unwrap(),
            held,
            "row: the steps hold their regions again ({col:?})"
        );
        let u = d.s.undo(d.ann, 2).unwrap();
        assert!(matches!(u, UndoOutcome::Applied { steps: 2, .. }), "{u:?}");
        assert_eq!(
            d.text(),
            "one two three\n",
            "row: the undo then applies ({col:?})"
        );
        // the store's write fails: the doc reloads, its stacks cleared
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        let r = with_apply_fault(ApplyFault::StoreCommitFails, || d.s.undo(d.ann, 1));
        assert!(r.is_err(), "control: the undo's store write fails: {r:?}");
        assert_eq!(d.text(), "ONE two three\n", "control: the doc as stored");
        assert_eq!(
            d.s.undo_regions_for_tests("ann", false, 1).unwrap(),
            Vec::<(String, String)>::new(),
            "row: a stack the reload cleared gets nothing back ({col:?})"
        );
    }
}
// ---------------------------------------------------------------------------------------------
// Rows

/// The held and rebuilt steps of `pid` compared, and that there was one.
fn assert_rebuilt(d: &Doc, pid: &str, what: &str) {
    let pairs = d.s.steps_rebuilt_for_tests(pid).unwrap();
    assert!(!pairs.is_empty(), "control: {what}: {pid} holds a step");
    for p in pairs {
        assert_eq!(
            p.rebuilt.as_ref().ok(),
            Some(&p.held),
            "row: {what}: {pid}'s step {} ({:?}) rebuilt as held",
            p.seq,
            p.made
        );
    }
}

/// Two regions of one change that came to touch (what separated them deleted): the undo's
/// change joins their hunks in one record hunk, and its redo step is rebuilt equal to the held
/// one, split by each window's bounds before and after the change.
#[test]
fn touching_windows_split_by_both_bounds() {
    for col in cols() {
        // words apart, so no change is widened to another's word
        let d = Doc::open("bounds", base_config(), "s 123 XY e\n", col);
        // ann: `ab ` inserted, `XY` replaced by `cd`
        d.s.edit(
            d.ann,
            vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![
                    Hunk {
                        start: 2,
                        end: 2,
                        insert: "ab ".into(),
                    },
                    Hunk {
                        start: 6,
                        end: 8,
                        insert: "cd".into(),
                    },
                ],
            }],
            None,
        )
        .unwrap();
        assert_eq!(d.text(), "s ab 123 cd e\n");
        // bob deletes what was between them: the regions touch
        d.s.edit(d.bob, hunk(5, 9, ""), None).unwrap();
        assert_eq!(d.text(), "s ab cd e\n");
        match d.s.undo(d.ann, 1).unwrap() {
            UndoOutcome::Applied { .. } => {}
            o => panic!("control: the undo applies: {o:?}"),
        }
        assert_eq!(d.text(), "s XY e\n", "control: the undo");
        let id = d.id();
        let v = d.version();
        let rec = d.fx.store.revert_record(id, v).unwrap().unwrap();
        assert_eq!(
            rec.roots[0].hunks.len(),
            1,
            "control: the record joins the two hunks"
        );
        let steps = d.s.steps_for_tests("ann").unwrap();
        assert!(
            steps.iter().any(|s| s.0 && s.2 == Made::Step(0)),
            "control: the redo step is held by its change: {steps:?}"
        );
        assert_rebuilt(&d, "ann", "touching windows");
        // and redone from the rebuild as from the held step
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert!(matches!(
                d.s.redo(d.ann, 1).unwrap(),
                UndoOutcome::Applied { .. }
            ));
        });
        assert_eq!(
            d.text(),
            "s ab cd e\n",
            "row: the redo from the rebuilt step"
        );
    }
}

/// Steps of one request whose windows another step of it touched, either way: `abcdef` typed,
/// then `cd` replaced by `XY`, both undone in one request. Both steps keep their regions (their
/// change's record doesn't give them back), and the redo, from a session whose other steps
/// were all let go, answers as the held one does.
#[test]
fn steps_one_request_touched_keep_their_regions() {
    for col in cols() {
        let run = |evict: bool| {
            let d = Doc::open("both-ways", base_config(), "0 \n", col);
            d.s.edit(d.ann, hunk(2, 2, "abcdef"), None).unwrap();
            d.s.edit(d.ann, hunk(4, 6, "XY"), None).unwrap();
            assert_eq!(d.text(), "0 abXYef\n");
            let mut out = Vec::new();
            let mut go = || {
                out.push(format!("{:?}", d.s.undo(d.ann, 2).unwrap()));
                out.push(d.text());
                let steps = d.s.steps_for_tests("ann").unwrap();
                out.push(format!("{steps:?}"));
                out.push(format!("{:?}", d.s.redo(d.ann, 2).unwrap()));
                out.push(d.text());
                out.push(format!("{:?}", d.events()));
            };
            if evict {
                for_tests::with(&EVICT_BEFORE_UNDO, go);
            } else {
                go();
            }
            let steps = d.s.steps_for_tests("ann").unwrap();
            (out, steps)
        };
        let (held, _) = run(false);
        let (evicted, after) = run(true);
        assert_eq!(held[1], "0 \n", "control: both undone");
        assert!(
            held[2].contains("Held") && !held[2].contains("Step("),
            "row: both steps of the request keep their regions: {}",
            held[2]
        );
        assert_eq!(
            evicted, held,
            "row: the request and its redo answer as held ({col:?})"
        );
        assert_eq!(after.len(), 2, "control: two steps again after the redo");
    }
}

/// A step whose record has one redacted hunk among whole ones: its history is gone and nothing
/// is put back, whether the purge blanked the hunk or (a pending record) kept its text. The same
/// for a step an undo made, through its change's record.
#[test]
fn a_redacted_hunk_means_history_gone() {
    for col in cols() {
        for keep_text in [false, true] {
            let d = Doc::open("redacted", base_config(), "one two three\n", col);
            let two = vec![Edit::Text {
                root: ROOT.into(),
                hunks: vec![
                    Hunk {
                        start: 0,
                        end: 3,
                        insert: "ONE".into(),
                    },
                    Hunk {
                        start: 8,
                        end: 13,
                        insert: "THREE".into(),
                    },
                ],
            }];
            let v = d.s.edit(d.ann, two, None).unwrap().version;
            d.fx.store.redact_hunk_for_tests(d.id(), v, 0, 1, keep_text);
            let before = d.text();
            for_tests::with(&EVICT_BEFORE_UNDO, || {
                assert_eq!(
                    d.s.undo(d.ann, 1).unwrap(),
                    UndoOutcome::HistoryLost,
                    "row: a redacted hunk (text kept: {keep_text}): history gone"
                );
            });
            assert_eq!(d.text(), before, "row: nothing put back");
            assert!(
                d.s.steps_for_tests("ann").unwrap().is_empty(),
                "row: the step left the stack"
            );
        }
        // a step an undo made: its change's record
        let d = Doc::open("redacted-undo", base_config(), "one two three\n", col);
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        assert!(matches!(
            d.s.undo(d.ann, 1).unwrap(),
            UndoOutcome::Applied { .. }
        ));
        let v = d.version();
        d.fx.store.redact_hunk_for_tests(d.id(), v, 0, 0, true);
        let before = d.text();
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert_eq!(
                d.s.redo(d.ann, 1).unwrap(),
                UndoOutcome::HistoryLost,
                "row: the undo's redacted record: history gone"
            );
        });
        assert_eq!(d.text(), before, "row: nothing put back");
    }
}
/// A purge between a step's rebuild off the lock and its install takes it off the stack: the
/// undo stops, puts nothing back and says the purge cleared it, as any purge says (once); so does
/// a purge between a plan made off the lock and its apply; and a purge before a step's undo
/// clears it.
#[test]
fn a_purge_between_rebuild_and_install() {
    for col in cols() {
        let d = Doc::open(
            "purge-between",
            Config {
                undo_rebuild_locked_max: 0,
                ..base_config()
            },
            "one two three\n",
            col,
        );
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        let before = d.text();
        let s = d.s.clone();
        let bob = d.bob;
        BETWEEN.with(|b| {
            *b.borrow_mut() = Some(Box::new(move || {
                s.purge(bob, PurgeRequest::new(PurgeScope::History))
                    .unwrap();
            }))
        });
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert_eq!(
                d.s.undo(d.ann, 1).unwrap(),
                UndoOutcome::ClearedByPurge,
                "row: purged between the rebuild and its install: the purge's answer"
            );
        });
        assert!(
            BETWEEN.with(|b| b.borrow().is_none()),
            "control: the purge ran between"
        );
        assert_eq!(d.text(), before, "row: nothing put back");
        // a purge before an undo: the stack was cleared
        d.s.edit(d.ann, hunk(0, 3, "1"), None).unwrap();
        d.s.purge(d.bob, PurgeRequest::new(PurgeScope::History))
            .unwrap();
        assert_eq!(d.s.undo(d.ann, 1).unwrap(), UndoOutcome::ClearedByPurge);
        // a purge between a plan made off the lock and its apply: the same answer
        let d = Doc::open(
            "purge-between-plan",
            Config {
                undo_plan_locked_max: 0,
                ..base_config()
            },
            "one two three\n",
            col,
        );
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        let before = d.text();
        let s = d.s.clone();
        let bob = d.bob;
        BETWEEN.with(|b| {
            *b.borrow_mut() = Some(Box::new(move || {
                s.purge(bob, PurgeRequest::new(PurgeScope::History))
                    .unwrap();
            }))
        });
        assert_eq!(
            d.s.undo(d.ann, 1).unwrap(),
            UndoOutcome::ClearedByPurge,
            "row: purged between the plan off the lock and its apply: the purge's answer"
        );
        assert!(
            BETWEEN.with(|b| b.borrow().is_none()),
            "control: the purge ran between the plan and its apply"
        );
        assert_eq!(d.text(), before, "row: nothing put back after the plan");
    }
}

/// A step whose way back runs through a record without roots says its history is gone: a later
/// change's (an outside save made without a provenance map), or its own.
#[test]
fn a_record_without_roots_on_the_way_back() {
    for col in cols() {
        let d = Doc::open("no-roots", base_config(), "one two three\n", col);
        d.s.edit(d.ann, hunk(4, 7, "TWO"), None).unwrap();
        assert!(matches!(
            d.s.undo(d.ann, 1).unwrap(),
            UndoOutcome::Applied { .. }
        ));
        // bob deletes inside the redo step's window: the way back reads his record
        let v = d.s.edit(d.bob, hunk(5, 6, ""), None).unwrap().version;
        d.fx.store.strip_revert_roots(d.id(), v);
        let before = d.text();
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert_eq!(
                d.s.redo(d.ann, 1).unwrap(),
                UndoOutcome::HistoryLost,
                "row: a later record without roots: history gone"
            );
        });
        assert_eq!(d.text(), before, "row: nothing put back");
        // a change's own record without roots
        let v = d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap().version;
        d.fx.store.strip_revert_roots(d.id(), v);
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert_eq!(d.s.undo(d.ann, 1).unwrap(), UndoOutcome::HistoryLost);
        });
    }
}

/// The revert window keeps what live steps need past its size rule, and says so in the doc's
/// status; the age rule still takes a step's record, and that step says its history is gone.
/// Once the step leaves the stack (an edit clears the redo stack, `--drop`, a clear), the next
/// cleanup is back to normal.
#[test]
fn the_window_keeps_records_for_live_steps() {
    for col in cols() {
        for leave in ["edit", "drop", "clear"] {
            let c = Config {
                revert_max_bytes: 2_000,
                revert_keep_changes: 1,
                revert_keep_ms: u64::MAX / 4,
                history_tick_ms: 0,
                ..base_config()
            };
            let d = Doc::open("window", c, "one two three\n", col);
            d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
            // the row's subject is the window's records: under one owner (undo spec v1.20) a redo
            // entry made by an undo lets its carried regions go at its push, and the 40 outside
            // saves below end its run, so without the held twin's switch the step would hold
            // nothing to compare with its rebuild
            for_tests::with(&KEEP_CARRIED_WITH_RUN, || {
                assert!(matches!(
                    d.s.undo(d.ann, 1).unwrap(),
                    UndoOutcome::Applied { .. }
                ));
            });
            let step = d.version();
            // outside saves: changes no stack takes, so only the step keeps their records
            for i in 0..40 {
                d.outside(|t| format!("{}{i:02}-padding-padding {}", &t[..4], &t[4..]));
            }
            d.fx.host.now.fetch_add(1, Ordering::SeqCst);
            d.s.history_tick().unwrap();
            let st = d.s.status().unwrap();
            println!("UNDO-REBUILD window {col:?} {leave}: {st:?}");
            assert_eq!(
                st.undo_records_kept_from,
                Some(step),
                "row: the oldest step named"
            );
            assert!(
                st.undo_records_kept_bytes > 0,
                "row: the bytes kept for it: {st:?}"
            );
            let id = d.id();
            assert!(
                d.fx.store.revert_record(id, step).unwrap().is_some()
                    && d.fx.store.revert_record(id, d.version()).unwrap().is_some(),
                "row: the step's record and every one after it kept"
            );
            assert!(
                d.fx.store.revert_record(id, step - 1).unwrap().is_none(),
                "row: a record before the step left the window"
            );
            // the step rebuilt from them as held
            assert_rebuilt(&d, "ann", "past the size rule");
            match leave {
                "edit" => {
                    d.s.edit(d.ann, hunk(0, 0, "x"), None).unwrap();
                }
                "drop" => {
                    let r =
                        d.s.redo_with(d.ann, &UndoRequest::steps(1).mode(UndoMode::Drop));
                    assert!(matches!(r.unwrap(), UndoOutcome::Dropped { .. }));
                }
                _ => d.s.clear_undo_history().unwrap(),
            }
            d.fx.host.now.fetch_add(1, Ordering::SeqCst);
            d.s.history_tick().unwrap();
            let st = d.s.status().unwrap();
            assert_eq!(
                st.undo_records_kept_bytes, 0,
                "row: back to normal ({leave})"
            );
            assert!(
                d.fx.store.revert_record(id, step).unwrap().is_none(),
                "row: the step's record left the window once the step left ({leave})"
            );
        }
        // the default path (one owner, undo spec v1.20): the step lets its carried regions go at
        // its push and the outside saves end its run; its redo rebuilds it from the window's
        // records when it is used, and answers as the held twin does (the switch above)
        let redone = |held: bool| {
            let c = Config {
                revert_max_bytes: 2_000,
                revert_keep_changes: 1,
                revert_keep_ms: u64::MAX / 4,
                history_tick_ms: 0,
                ..base_config()
            };
            let d = Doc::open("window-redo", c, "one two three\n", col);
            d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
            let undo = || {
                assert!(matches!(
                    d.s.undo(d.ann, 1).unwrap(),
                    UndoOutcome::Applied { .. }
                ));
            };
            match held {
                true => for_tests::with(&KEEP_CARRIED_WITH_RUN, undo),
                false => undo(),
            }
            for i in 0..40 {
                d.outside(|t| format!("{}{i:02}-padding-padding {}", &t[..4], &t[4..]));
            }
            d.fx.host.now.fetch_add(1, Ordering::SeqCst);
            d.s.history_tick().unwrap();
            let steps = d.s.steps_for_tests("ann").unwrap();
            let cached: Vec<bool> = steps.iter().filter(|s| s.0).map(|s| s.3).collect();
            crate::differential::take_loop_work();
            let o = format!("{:?}", d.s.redo(d.ann, 1).unwrap());
            let work = crate::differential::take_loop_work();
            let rebuilt = work.get("undo.step.rebuilt").copied().unwrap_or(0);
            (cached, o, rebuilt, d.text(), d.events())
        };
        let (held, let_go) = (redone(true), redone(false));
        assert_eq!(
            held.0,
            [true],
            "control: {col:?}: the held twin's step holds its regions"
        );
        assert_eq!(
            held.2, 0,
            "control: {col:?}: the held twin's redo rebuilt nothing"
        );
        assert_eq!(
            let_go.0,
            [false],
            "control: {col:?}: the step let its regions go"
        );
        assert!(
            let_go.1.starts_with("Applied"),
            "row: {col:?}: the let-go step's redo applies: {}",
            let_go.1
        );
        assert_eq!(
            let_go.2, 1,
            "row: {col:?}: the redo rebuilt the step from the window's records"
        );
        let got = (&let_go.1, &let_go.3, &let_go.4);
        let want = (&held.1, &held.3, &held.4);
        assert_eq!(
            got, want,
            "row: {col:?}: the rebuilt step's redo answers as the held twin's"
        );
        // the age rule wins: past both 30 days and the last changes, the record goes
        let c = Config {
            revert_keep_changes: 2,
            revert_keep_ms: 1_000,
            history_tick_ms: 0,
            ..base_config()
        };
        let d = Doc::open("age", c, "one two three\n", col);
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        for i in 0..5 {
            d.s.edit(d.bob, hunk(4, 4, &format!("{i}")), None).unwrap();
        }
        d.fx.host.now.fetch_add(10_000, Ordering::SeqCst);
        d.s.history_tick().unwrap();
        let before = d.text();
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert_eq!(
                d.s.undo(d.ann, 1).unwrap(),
                UndoOutcome::HistoryLost,
                "row: past the age rule, the step's history is gone"
            );
        });
        assert_eq!(d.text(), before, "row: nothing put back");
    }
}

/// The step bound (100 a stack, here 3): once a person's stack has run out and older steps were
/// taken by the bound, undo says the history is gone (before v1.19: "nothing to undo").
#[test]
fn the_step_bound_says_history_gone() {
    for col in cols() {
        let d = Doc::open(
            "depth",
            Config {
                undo_depth: 3,
                ..base_config()
            },
            "a b c d e f g h\n",
            col,
        );
        for i in 0..5 {
            d.s.edit(d.ann, hunk(2 * i, 2 * i + 1, "X"), None).unwrap();
        }
        match d.s.undo(d.ann, 10).unwrap() {
            UndoOutcome::Applied { steps, .. } => assert_eq!(steps, 3, "control: three kept"),
            o => panic!("{o:?}"),
        }
        assert_eq!(
            d.s.undo(d.ann, 1).unwrap(),
            UndoOutcome::HistoryLost,
            "row: the bound's answer"
        );
        // bob, whose stack the bound never took: nothing
        assert_eq!(
            d.s.undo(d.bob, 1).unwrap(),
            UndoOutcome::Nothing,
            "control: bob"
        );
    }
}

/// The step bound's control: a stack that ran out with nothing taken by the bound says
/// "nothing to undo", and so does redo (the plant `history-lost-bound-everywhere`, the bound's
/// mark on every stack, fails it at its first row).
#[test]
fn a_stack_run_out_with_nothing_dropped_says_nothing() {
    for col in cols() {
        let d = Doc::open(
            "depth-kept",
            Config {
                undo_depth: 3,
                ..base_config()
            },
            "a b c d e f g h\n",
            col,
        );
        for i in 0..2 {
            d.s.edit(d.ann, hunk(2 * i, 2 * i + 1, "X"), None).unwrap();
        }
        match d.s.undo(d.ann, 10).unwrap() {
            UndoOutcome::Applied { steps, .. } => assert_eq!(steps, 2, "control: both kept"),
            o => panic!("{o:?}"),
        }
        assert_eq!(
            d.s.undo(d.ann, 1).unwrap(),
            UndoOutcome::Nothing,
            "row: nothing dropped, nothing to undo"
        );
        match d.s.redo(d.ann, 10).unwrap() {
            UndoOutcome::Applied { steps, .. } => assert_eq!(steps, 2, "control: both redone"),
            o => panic!("{o:?}"),
        }
        assert_eq!(
            d.s.redo(d.ann, 1).unwrap(),
            UndoOutcome::Nothing,
            "row: nothing dropped, nothing to redo"
        );
        assert_eq!(d.text(), "X X c d e f g h\n", "control: the text");
    }
}

/// An edit says its maker can undo it; a call that changed nothing doesn't.
#[test]
fn an_edit_says_it_can_be_undone() {
    let d = Doc::open("undoable", base_config(), "one\n", Col::Yrs);
    assert!(
        d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap().undoable,
        "row: an edit"
    );
    assert!(
        !d.s.edit(d.ann, hunk(0, 0, ""), None).unwrap().undoable,
        "row: no change"
    );
    match d.s.undo(d.ann, 1).unwrap() {
        UndoOutcome::Applied { result, .. } => assert!(result.undoable, "row: an undo (redo it)"),
        o => panic!("{o:?}"),
    }
}

/// The push check: a step rebuilt otherwise than held (planted) keeps its regions for good, is
/// reported, and undoes as held.
#[test]
fn the_push_check_keeps_a_step_it_finds_different() {
    for col in cols() {
        let d = Doc::open(
            "push-check",
            Config {
                undo_check_every: 1,
                ..base_config()
            },
            "one two\n",
            col,
        );
        assert_eq!(
            d.s.status().unwrap().undo_step_mismatches,
            0,
            "control: none counted before"
        );
        for_tests::with(&REBUILD_DIFFERS, || {
            d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
        });
        let ev = d.fx.host.events.lock().unwrap().clone();
        assert!(
            ev.iter().any(|e| matches!(e, AuditEvent::UndoStepMismatch { change, step: 0, regions: 1, .. } if *change == d.version())),
            "row: the difference reported: {ev:?}"
        );
        assert_eq!(
            d.s.status().unwrap().undo_step_mismatches,
            1,
            "row: counted in the status, with the event"
        );
        let steps = d.s.steps_for_tests("ann").unwrap();
        assert_eq!(
            steps[0].2,
            Made::Held,
            "row: the step keeps its regions for good"
        );
        assert!(
            d.s.status().unwrap().undo_held_bytes > 0,
            "row: counted apart"
        );
        for_tests::with(&EVICT_BEFORE_UNDO, || {
            assert!(matches!(
                d.s.undo(d.ann, 1).unwrap(),
                UndoOutcome::Applied { .. }
            ));
        });
        assert_eq!(d.text(), "one two\n", "row: undone as held");
    }
}

/// Two people in one word, each undoing in turn (one writer each on this kit; module docs): the
/// rebuilt steps answer as held ones.
#[test]
fn two_people_in_one_word_undo_in_turn() {
    for col in cols() {
        let run = |evict: bool| {
            let d = Doc::open("one-word", base_config(), "a word here\n", col);
            let mut out = Vec::new();
            d.s.edit(d.ann, hunk(2, 6, "wOrd"), None).unwrap();
            d.s.edit(d.bob, hunk(4, 5, "R"), None).unwrap();
            d.s.edit(d.ann, hunk(5, 6, "D"), None).unwrap();
            let go = |out: &mut Vec<String>| {
                for who in [d.bob, d.ann, d.ann, d.bob] {
                    out.push(format!("{:?}", d.s.undo(who, 1).unwrap()));
                    out.push(d.text());
                }
                out.push(format!("{:?}", d.s.redo(d.ann, 2).unwrap()));
                out.push(d.text());
                out.push(format!("{:?}", d.events()));
            };
            if evict {
                for_tests::with(&EVICT_BEFORE_UNDO, || go(&mut out));
            } else {
                go(&mut out);
            }
            out
        };
        assert_eq!(
            run(true),
            run(false),
            "row: in one word, rebuilt as held ({col:?})"
        );
    }
}

/// A deleted doc leaves no row of its steps' windows.
#[test]
fn a_deleted_doc_leaves_no_step_windows() {
    let d = Doc::open("deleted", base_config(), "one two\n", Col::Yrs);
    d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
    assert!(matches!(
        d.s.undo(d.ann, 1).unwrap(),
        UndoOutcome::Applied { .. }
    ));
    let id = d.id();
    assert_eq!(
        d.fx.store.step_window_rows_for_tests(id).unwrap(),
        1,
        "control: one row"
    );
    d.fx.mgr.delete_doc(&key()).unwrap();
    assert_eq!(
        d.fx.store.step_window_rows_for_tests(id).unwrap(),
        0,
        "row: the delete took its rows"
    );
}

/// The history details on and off (`StoreSettings::with_history_details`), on each engine, and
/// again after the doc is loaded anew: on, the redo step an undo makes is held by its change (one
/// row of its windows, the store stamped with the bit) and redone from its rebuild; off, the
/// store gets no row and no bit, and the step keeps its regions in memory for good, counted in
/// `undo_held_bytes`, and is redone from them as the held one is. The plant
/// `history-details-unstamped` fails it at "the bit".
#[test]
fn a_redo_step_is_held_by_its_change_only_with_the_history_details() {
    use crate::store::FEATURE_HISTORY_DETAILS;
    for col in cols() {
        for details in [true, false] {
            let what = format!("{col:?}, details {details}");
            let d = Doc::open_details("details", base_config(), "one two\n", col, details);
            let id = d.id();
            for round in ["first", "loaded anew"] {
                if round == "loaded anew" {
                    d.s.reload_for_tests().unwrap();
                }
                let what = format!("{what}, {round}");
                d.s.edit(d.ann, hunk(0, 3, "ONE"), None).unwrap();
                assert!(
                    matches!(d.s.undo(d.ann, 1).unwrap(), UndoOutcome::Applied { .. }),
                    "control: {what}: the undo applies"
                );
                assert_eq!(d.text(), "one two\n", "control: {what}: the undo");
                let steps = d.s.steps_for_tests("ann").unwrap();
                let redo: Vec<&Made> = steps.iter().filter(|s| s.0).map(|s| &s.2).collect();
                let want = match details {
                    true => Made::Step(0),
                    false => Made::Held,
                };
                assert_eq!(redo, [&want], "row: {what}: the redo step: {steps:?}");
                let held = d.s.status().unwrap().undo_held_bytes;
                assert_eq!(held > 0, !details, "row: {what}: held in memory: {held}");
                let rows = d.fx.store.step_window_rows_for_tests(id).unwrap();
                assert_eq!(rows > 0, details, "row: {what}: its windows' rows: {rows}");
                let word = d.fx.store.required_features().unwrap();
                assert_eq!(
                    word & FEATURE_HISTORY_DETAILS != 0,
                    details,
                    "row: {what}: the bit ({word:#x})"
                );
                // redone from its rebuild (on) or its regions (off: never let go)
                for_tests::with(&EVICT_BEFORE_UNDO, || {
                    assert!(
                        matches!(d.s.redo(d.ann, 1).unwrap(), UndoOutcome::Applied { .. }),
                        "row: {what}: the redo applies"
                    );
                });
                assert_eq!(d.text(), "ONE two\n", "row: {what}: redone");
                d.s.edit(d.ann, hunk(0, 3, "one"), None).unwrap();
            }
            let tables = d.fx.store.history_detail_tables_for_tests();
            let want: &[&str] = match details {
                true => &["undo_step_windows"],
                false => &[],
            };
            assert_eq!(tables, want, "row: {what}: the tables in the store's file");
        }
    }
}

/// A rebuilt step's cost reads the revert window's index (`live/steps.rs`, `rebuild_cost`): a row
/// of it that doesn't decode is made again from the records, as the index's other readers do
/// (`counted`), and the undo answers as a twin without the damage, with the same text; the host is
/// told once (`AuditEvent::Rebuilt`, "revert counts"). The plant `rebuild-cost-uncounted` (the
/// index read straight, so the undo refuses) fails it at "answers as the twin".
#[test]
fn a_rebuilt_steps_cost_reads_a_damaged_index_as_its_other_readers_do() {
    for col in cols() {
        let run = |damaged: bool| {
            let d = Doc::open("cost-index", base_config(), "one two three\n", col);
            d.s.edit(d.ann, hunk(4, 7, "TWO"), None).unwrap();
            let seq = d.version();
            if damaged {
                // the edit's row of the index, bytes no kit wrote
                let store = &d.fx.store;
                store.put_revert_index_for_tests(d.id(), seq, &[0xff; 3]);
            }
            d.fx.host.events.lock().unwrap().clear();
            let mut out = None;
            for_tests::with(&EVICT_BEFORE_UNDO, || out = Some(d.s.undo(d.ann, 1)));
            let out = match out.expect("the undo ran") {
                Ok(UndoOutcome::Applied { steps, result, .. }) => {
                    format!("applied {steps} at {}", result.version)
                }
                o => format!("{o:?}"),
            };
            let events = d.fx.host.events.lock().unwrap();
            let told: Vec<&str> = events
                .iter()
                .filter_map(|e| match e {
                    AuditEvent::Rebuilt { what, .. } => Some(*what),
                    _ => None,
                })
                .collect();
            drop(events);
            let index = d.fx.store.revert_index(d.id());
            (out, d.text(), told, index.map(|ix| ix.len()).ok())
        };
        let (twin, got) = (run(false), run(true));
        println!(
            "UNDO-COST-INDEX {col:?}: {} / {:?} told {:?}, index rows {:?} (the twin: {} / {:?}, \
             told {:?}, index rows {:?})",
            got.0, got.1, got.2, got.3, twin.0, twin.1, twin.2, twin.3
        );
        assert_eq!(
            (&got.0, &got.1),
            (&twin.0, &twin.1),
            "row: {col:?}: answers as the twin without the damage"
        );
        assert!(
            twin.0.starts_with("applied 1 at "),
            "control: {col:?}: the twin's undo applied ({})",
            twin.0
        );
        assert_eq!(
            (got.2, twin.2),
            (vec!["revert counts"], Vec::<&str>::new()),
            "row: {col:?}: the counts made again, the host told once"
        );
        assert_eq!(got.3, twin.3, "row: {col:?}: the index made again whole");
    }
}

/// U3 (h), the byte bound: one person typing with no pause, no newline and no word boundary (a
/// run of letters, and one of CJK characters, which are alphanumeric: only (h) can close the
/// group) past a small `undo_max_bytes`. Every step's fixed part counts (a typing group's change
/// list grows 8 bytes a keystroke): the total stays within the bound at every keystroke, the group
/// closes at N keystrokes and the next one starts a step of its own, and both undo, the text
/// coming back each time. The plant `undo-fixed-uncounted` (the fixed parts left out of the count)
/// fails it at "within the bound".
#[test]
fn a_typing_group_closes_at_the_byte_bound() {
    const LIMIT: usize = 4_000;
    let limit = LIMIT;
    for col in cols() {
        for key in ["a", "字"] {
            let c = Config {
                undo_max_bytes: LIMIT,
                ..base_config()
            };
            let d = Doc::open("group-bound", c, "\n", col);
            let opts = EditOptions::new().group("typing");
            let total = |d: &Doc| -> u64 {
                let sizes = d.s.perf_sizes_for_tests().unwrap();
                let undo = sizes.iter().find(|(n, _)| *n == "undo_bytes");
                undo.expect("the stacks' size").1
            };
            let (mut at, mut closed_at) = (0, None);
            let mut texts = vec![d.text()];
            for k in 1..=2_000usize {
                let typed = d.s.edit_with_options(d.ann, ROOT, &opts, |t: &str| {
                    let mut t = t.to_owned();
                    t.insert_str(at, key);
                    Ok::<_, ()>(t)
                });
                typed.unwrap().expect("a keystroke");
                at += key.len();
                texts.push(d.text());
                let got = total(&d);
                assert!(
                    got <= LIMIT as u64,
                    "row: {col:?} {key}: keystroke {k}: {got} bytes counted, within the bound {limit}"
                );
                let steps = d.s.steps_for_tests("ann").unwrap();
                if steps.len() > 1 {
                    let Made::Group(members) = &steps[0].2 else {
                        panic!(
                            "row: {col:?} {key}: the first step a group: {:?}",
                            steps[0].2
                        )
                    };
                    assert_eq!(
                        (members.len(), steps.len()),
                        (k - 1, 2),
                        "row: {col:?} {key}: the group closed at the keystroke before, this one a step"
                    );
                    closed_at = Some(k - 1);
                    break;
                }
            }
            let n = closed_at.expect("control: the group closed within 2,000 keystrokes");
            println!(
                "UNDO-GROUP-BOUND {col:?} {key}: the group closed at {n} keystrokes (bound {limit} \
                 bytes)"
            );
            assert!(n > 10, "control: {col:?} {key}: a group of {n} keystrokes");
            // the next keystroke's step, then the closed group
            let undone = d.s.undo(d.ann, 1).unwrap();
            assert!(
                matches!(undone, UndoOutcome::Applied { steps: 1, .. }),
                "{undone:?}"
            );
            assert_eq!(
                d.text(),
                texts[n],
                "row: {col:?} {key}: the next step undone"
            );
            let undone = d.s.undo(d.ann, 1).unwrap();
            assert!(
                matches!(undone, UndoOutcome::Applied { steps: 1, .. }),
                "{undone:?}"
            );
            assert_eq!(
                d.text(),
                texts[0],
                "row: {col:?} {key}: the closed group undone, the text back"
            );
        }
    }
}

/// A large undo's restored runs are packed (`provenance_runs`: 600 runs of one client) and read
/// as a twin's written a row a run (`NEVER_PACK`), the same client IDs drawn for both; every
/// purge scope leaves them as it leaves the rows (element IDs only, no content), so the reads
/// after it are the reads before, in both.
#[test]
fn packed_provenance_through_every_purge_scope() {
    let text: String = (0..700).map(|i| format!("w{i} apple\n")).collect();
    for col in cols() {
        for scope in ["history", "changes", "text", "participant"] {
            let run = |never: bool| {
                crate::store::NEVER_PACK.with(|n| n.set(never));
                let out = crate::differential::with_client_draws(1_000..1_100, || {
                    let d = Doc::open("packed-purge", base_config(), &text, col);
                    // ann changes "apple" in 600 lines, then undoes it: 600 runs put back
                    let hunks: Vec<Hunk> = d
                        .text()
                        .match_indices("apple")
                        .take(600)
                        .map(|(at, _)| Hunk {
                            start: at,
                            end: at + 5,
                            insert: "pear".into(),
                        })
                        .collect();
                    let edit = vec![Edit::Text {
                        root: ROOT.into(),
                        hunks,
                    }];
                    d.s.edit(d.ann, edit, None).unwrap();
                    let seq = d.version();
                    let undone = d.s.undo(d.ann, 1).unwrap();
                    assert!(matches!(undone, UndoOutcome::Applied { .. }), "{undone:?}");
                    let id = d.fx.store.find(&key()).unwrap().expect("the doc");
                    let prov = || d.fx.store.blame_rows(id, u64::MAX).unwrap().prov;
                    let (before, packed) = (
                        prov(),
                        d.fx.store.packed_provenance_rows_for_tests(id).unwrap(),
                    );
                    let scope = match scope {
                        "history" => PurgeScope::History,
                        "changes" => PurgeScope::Changes { from: seq, to: seq },
                        "text" => PurgeScope::Text("w10 apple".into()),
                        _ => PurgeScope::Participant {
                            pid: "ann".into(),
                            pseudonym: "p1".into(),
                        },
                    };
                    d.s.purge(d.bob, PurgeRequest::new(scope)).unwrap();
                    (before, prov(), packed)
                });
                crate::store::NEVER_PACK.with(|n| n.set(false));
                out
            };
            let (packed, rows) = (run(false), run(true));
            assert!(
                packed.2 > 0 && rows.2 == 0,
                "control: {col:?} {scope}: packed rows {} and {}",
                packed.2,
                rows.2
            );
            assert!(
                packed.0.len() >= 600,
                "control: {col:?} {scope}: the undo put back runs ({})",
                packed.0.len()
            );
            assert_eq!(packed.0, rows.0, "row: {col:?} {scope}: read as the twin's");
            assert_eq!(
                packed.1, rows.1,
                "row: {col:?} {scope}: after the purge, as the twin's"
            );
            assert_eq!(
                packed.1, packed.0,
                "row: {col:?} {scope}: the purge leaves them"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// One who shares: the writers cap at 1, everybody but the import under the doc's one writer

/// A doc at a writers cap of 1, its steps held (`held`) or let go and rebuilt when used, each
/// request planned off the lock (`off`) or on it.
fn sharing(tag: &str, held: bool, off: bool, col: Col) -> Doc {
    let c = Config {
        writers_max: 1,
        undo_max_bytes: if held { usize::MAX / 4 } else { 0 },
        undo_plan_locked_max: if off { 0 } else { u64::MAX },
        ..base_config()
    };
    Doc::open(tag, c, SHARED_TEXT, col)
}

const SHARED_TEXT: &str = "one the two\nthree the four\nfive the six\nseven the eight\n";

/// Where bob writes, in the text ann's steps leave: before the first place, after the last (both
/// clear of every window the plan reads), right beside the first place, inside it.
const SHAPES: [&str; 4] = ["before", "after", "beside", "inside"];

/// bob's change of `shape` on `t` (ann's places are `THAT`).
fn bobs(shape: &str, t: &str) -> Vec<Edit> {
    let first = t.find("THAT").expect("a place");
    match shape {
        "before" => hunk(0, 0, "zero\n"),
        "after" => hunk(t.len(), t.len(), "nine\n"),
        "beside" => hunk(first + 4, first + 4, "x"),
        _ => hunk(first + 1, first + 2, "h"),
    }
}

/// ann's steps: `the` made `THAT` in every place in one (`steps` 1), or in the first and third,
/// then in the second and fourth (`steps` 2).
fn anns_steps(d: &Doc, steps: usize) {
    let all: Vec<usize> = SHARED_TEXT
        .match_indices(" the ")
        .map(|(i, _)| i + 1)
        .collect();
    let parts: Vec<Vec<usize>> = match steps {
        1 => vec![all.clone()],
        _ => vec![vec![all[0], all[2]], vec![all[1], all[3]]],
    };
    let mut done: Vec<usize> = Vec::new();
    for part in parts {
        // each place where it is now: every place made before it grew by one
        let hunks = part
            .iter()
            .map(|&p| {
                let at = p + done.iter().filter(|&&q| q < p).count();
                Hunk {
                    start: at,
                    end: at + 3,
                    insert: "THAT".into(),
                }
            })
            .collect();
        let e = Edit::Text {
            root: ROOT.into(),
            hunks,
        };
        d.s.edit(d.ann, vec![e], None).unwrap();
        done.extend(part);
    }
    assert_eq!(
        d.text().matches("THAT").count(),
        4,
        "control: ann's places made"
    );
}

/// What one request came to in a doc: its answer, bob's change's, the text, the change events,
/// the stacks, and each character as the provenance map has it (who wrote it, in which change,
/// its element's clock, its root's writer, change and clock, and whether it is its own root).
type Came = (
    String,
    String,
    String,
    Vec<(Seq, String, ChangeKind, Vec<Hunk>)>,
    Vec<(String, bool, Seq, String)>,
    Vec<String>,
);

/// ann's `steps` steps, then her undo of them all as one request, with bob's change of `shape`
/// (both under the doc's one writer): in the doc that plans off the lock (`off`) it lands while
/// the plan is made, in the other just before the undo. What it came to, the undo's plan-off
/// counts, and that the provenance map is its rebuild from the store.
fn shared_case(
    shape: &str,
    held: bool,
    steps: usize,
    off: bool,
    col: Col,
    forget: bool,
) -> (Came, std::collections::BTreeMap<&'static str, u64>) {
    let tag = if off { "share-off" } else { "share-on" };
    let d = sharing(tag, held, off, col);
    anns_steps(&d, steps);
    // a newer step made as before roots were kept: its undo mints the IDs it plans
    if forget {
        assert!(
            d.s.forget_undo_roots_for_tests("ann").unwrap() > 0,
            "control: the newer step's roots forgotten"
        );
    }
    let edit = bobs(shape, &d.text());
    let said: Arc<Mutex<Option<String>>> = Arc::default();
    let _ = crate::differential::take_loop_work();
    let undo = match off {
        true => {
            let (s, bob, said) = (d.s.clone(), d.bob, said.clone());
            let landed = move || {
                *said.lock().unwrap() = Some(format!("{:?}", s.edit(bob, edit, None)));
            };
            crate::differential::with_undo_plan_hook(landed, || d.s.undo(d.ann, steps))
        }
        false => {
            *said.lock().unwrap() = Some(format!("{:?}", d.s.edit(d.bob, edit, None)));
            d.s.undo(d.ann, steps)
        }
    };
    let mut work = crate::differential::take_loop_work();
    // the host's count of plans made again for a minted ID
    work.insert(
        "status.undo_plans_minted_again",
        d.s.status().unwrap().undo_plans_minted_again,
    );
    let bob = said.lock().unwrap().clone().unwrap_or_default();
    assert!(
        !bob.is_empty(),
        "control: bob's change landed ({shape}, off {off}, {col:?})"
    );
    assert_eq!(
        d.s.prov_differs_for_tests().unwrap(),
        None,
        "row: the provenance map is its rebuild from the store ({shape}, held {held}, {steps} steps, off {off}, {col:?})"
    );
    let chars: Vec<String> =
        d.s.char_blame(ROOT)
            .unwrap()
            .into_iter()
            .map(|c| {
                format!(
                    "{:?} {:?} {:?} {} {:?} {:?} {} {}",
                    c.ch,
                    c.pid,
                    c.change,
                    c.clock,
                    c.root_pid,
                    c.root_change,
                    c.root_clock,
                    c.root_client == c.client
                )
            })
            .collect();
    let came = (
        format!("{undo:?}"),
        bob,
        d.text(),
        d.events(),
        steps_shape(&d),
        chars,
    );
    (came, work)
}

/// The counts of one plan-off run: (plans off the lock, made again, carried and checked against
/// the plan made again on the lock, carried through a move of the writer).
fn plan_counts(work: &std::collections::BTreeMap<&'static str, u64>) -> [u64; 4] {
    [
        "undo.plan.off",
        "undo.plan.again",
        "undo.plan.carried.checked",
        "undo.plan.writer_moved",
    ]
    .map(|k| work.get(k).copied().unwrap_or(0))
}

/// One who shares undoes while another who shares writes (a writers cap of 1: both under the
/// doc's one writer, whose next element the other's change moves): the undo planned off the lock
/// with that change landing while it is planned answers as the same undo planned on the lock
/// after it, with the same text, change events, stacks, and each character's writer, change,
/// clock and root, and a provenance map equal to its rebuild in both. Bob writes before the
/// first place, after the last, right beside the first, inside it; ann's step is held or let go
/// (rebuilt when undone); one step, or two undone as one request; each engine.
#[test]
fn sharers_undo_off_the_lock_answers_as_on_it() {
    let mut cases = 0;
    for col in cols() {
        for held in [true, false] {
            for steps in [1, 2] {
                for shape in SHAPES {
                    let (off, work) = shared_case(shape, held, steps, true, col, false);
                    let (on, _) = shared_case(shape, held, steps, false, col, false);
                    let [plans_off, ..] = plan_counts(&work);
                    assert!(
                        plans_off >= 1,
                        "control: planned off the lock ({shape}, held {held}, {steps} steps, {col:?}): {work:?}"
                    );
                    assert_eq!(
                        off, on,
                        "row: planned off the lock with a sharer's change landing, as on it after the change ({shape}, held {held}, {steps} steps, {col:?})"
                    );
                    cases += 1;
                }
            }
        }
    }
    println!("SHARED-CARRY compare: {cases} cases, each as its twin");
}

/// A sharer's change clear of every window the plan reads moves only the shared writer's next
/// element: the plan made off the lock is carried through it (checked, in test builds, against
/// the plan made again on the lock), never made again. Bob writes before the first place and
/// after the last; held and rebuilt steps; one step and two as one request; each engine.
/// Plant `plan-refuses-a-moved-writer` (any move of the writer makes the plan again, as before)
/// is caught at this row's own assert.
#[test]
fn sharers_change_is_carried_not_planned_again() {
    for col in cols() {
        for held in [true, false] {
            for steps in [1, 2] {
                for shape in ["before", "after"] {
                    let what = format!("{shape}, held {held}, {steps} steps, {col:?}");
                    let (came, work) = shared_case(shape, held, steps, true, col, false);
                    let [plans_off, again, checked, moved] = plan_counts(&work);
                    assert_eq!(
                        again, 0,
                        "row: a sharer's change is carried, not planned again ({what}): {work:?}"
                    );
                    assert_eq!(
                        (plans_off, checked, moved),
                        (1, 1, 1),
                        "row: one plan off the lock, carried through the writer's move and checked ({what})"
                    );
                    assert!(
                        came.0.starts_with("Ok(Applied {"),
                        "control: the undo applies ({what}): {}",
                        came.0
                    );
                    assert_eq!(
                        came.2.matches("THAT").count(),
                        0,
                        "control: every place undone ({what})"
                    );
                }
            }
        }
    }
}

/// The one plan that depends on the writer's clock, constructed (`undo::StepPlan::minted`): ann's
/// two steps, the newer with its roots forgotten (as a step made before roots were kept: its undo
/// puts back fresh text, its own roots by the IDs planned for it), undone as one request while
/// bob, who shares, writes clear of every place. The plan is made again, counted by why
/// (`undo.plan.again.minted`) and for the host (`Status::undo_plans_minted_again`), and answers as
/// the same request planned on the lock after bob's change: answer, text, events, stacks, each
/// character's writer, change, clock and root, the provenance map its rebuild. A held step (one
/// let go is rebuilt from its change's record, which keeps its roots); each engine.
#[test]
fn sharers_change_through_a_minted_plan_is_planned_again() {
    for col in cols() {
        {
            let held = true;
            let what = format!("held {held}, {col:?}");
            let (off, work) = shared_case("before", held, 2, true, col, true);
            let (on, on_work) = shared_case("before", held, 2, false, col, true);
            let n = |w: &std::collections::BTreeMap<&'static str, u64>, k: &str| {
                w.get(k).copied().unwrap_or(0)
            };
            assert_eq!(
                (
                    n(&work, "undo.plan.again.minted"),
                    n(&work, "status.undo_plans_minted_again")
                ),
                (1, 1),
                "row: the minted plan is made again once, and the host's count says so ({what}): {work:?}"
            );
            assert_eq!(
                n(&work, "undo.plan.writer_moved"),
                0,
                "row: a minted plan is never carried through the writer's move ({what}): {work:?}"
            );
            assert_eq!(
                n(&on_work, "status.undo_plans_minted_again"),
                0,
                "control: planned on the lock, nothing made again ({what})"
            );
            assert!(
                off.0.starts_with("Ok(Applied {"),
                "control: the undo applies ({what}): {}",
                off.0
            );
            assert_eq!(
                off, on,
                "row: made again, as planned on the lock after the change ({what})"
            );
        }
    }
}

/// The plan-off oracle ([`run_plan_off_case`]) at a writers cap of 1: ann, bob and the agent all
/// write under the doc's one writer, so a change that lands while a plan is made moves the writer
/// the plan was made with (on Yrs, one that inserts: deletes take no clock there). Every undo and
/// redo answers as its twin planned on the lock; the plans carried through such a move (each
/// checked against the plan made again on the lock) are counted, and there are some. Plant
/// `plan-refuses-a-moved-writer` is caught here too, at the moved count's assert.
#[test]
fn sharers_plans_off_the_lock_answer_as_on_it() {
    let n = cases();
    for col in cols() {
        let mut all = PlanCounts::default();
        for seed in 0..n {
            let c = run_plan_off_case(seed, col, 60, Some(1));
            all.calls += c.calls;
            all.landed += c.landed;
            all.carried += c.carried;
            all.again += c.again;
            all.plans_off += c.plans_off;
            all.moved += c.moved;
            all.twins_differ += c.twins_differ;
            all.add(&c);
        }
        println!(
            "SHARED-CARRY oracle {col:?}: seeds 0..{n}, {} calls, {} undos and redos planned off the lock with a sharer's change landing; {} plans off the lock, {} carried ({} through the writer's move), {} made again, {}; twins differing: {}",
            all.calls, all.landed, all.plans_off, all.carried, all.moved, all.again, all.why_line(), all.twins_differ
        );
        assert!(
            all.landed > 0 && all.again > 0,
            "control: changes landed while plans ran, some made again: {all:?}"
        );
        assert!(
            all.moved > 0,
            "row: plans carried through a sharer's change that moved the writer ({col:?}): {all:?}"
        );
        assert_eq!(
            all.why.iter().sum::<u64>(),
            all.again,
            "control: every plan made again has its why ({col:?}): {}",
            all.why_line()
        );
        let at = |w: &str| all.why[AGAIN.iter().position(|x| *x == w).expect("a why")];
        assert_eq!(
            (at("writer_moved"), at("minted")),
            (0, 0),
            "row: no plan made again for the writer's move alone ({col:?}): {}",
            all.why_line()
        );
        assert_eq!(
            all.twins_differ, 0,
            "row: an undo planned off the lock by one who shares answers as on it ({col:?})"
        );
    }
}

/// ann's two steps where the newer one's text comes back at the older one's windows: `the` made
/// `THAT` in every place, then the space before each taken out, its roots forgotten (as a step
/// made before roots were kept); her undo of both as one request puts each space back fresh, its
/// own root by the ID planned for it, at the start of the older step's window (pulled in, O3:
/// clean), so the older step's redo entry keeps that ID among its window's roots. With bob's
/// change landing (`land`, as [`shared_case`]). What it came to, the undo's counts, and the redo
/// entry's roots against the live map's ([`Session::redo_roots_differ_for_tests`]).
#[allow(clippy::type_complexity)]
fn minted_edge_case(
    off: bool,
    land: bool,
    col: Col,
) -> (
    Came,
    std::collections::BTreeMap<&'static str, u64>,
    (usize, Vec<String>, Vec<String>),
) {
    let tag = if off { "edge-off" } else { "edge-on" };
    let d = sharing(tag, true, off, col);
    let step = |find: &str, at: usize, len: usize, insert: &str| {
        let t = d.text();
        let hunks: Vec<Hunk> = t
            .match_indices(find)
            .map(|(i, _)| Hunk {
                start: i + at,
                end: i + at + len,
                insert: insert.into(),
            })
            .collect();
        assert_eq!(hunks.len(), 4, "control: four places");
        let e = Edit::Text {
            root: ROOT.into(),
            hunks,
        };
        d.s.edit(d.ann, vec![e], None).unwrap();
    };
    step(" the ", 1, 3, "THAT");
    step(" THAT", 0, 1, "");
    assert!(
        d.s.forget_undo_roots_for_tests("ann").unwrap() > 0,
        "control: the newer step's roots forgotten"
    );
    let said: Arc<Mutex<Option<String>>> = Arc::default();
    let _ = crate::differential::take_loop_work();
    let undo = match (off, land) {
        (true, true) => {
            let (s, bob, said) = (d.s.clone(), d.bob, said.clone());
            let landed = move || {
                let r = s.edit(bob, hunk(0, 0, "zero\n"), None);
                *said.lock().unwrap() = Some(format!("{r:?}"));
            };
            crate::differential::with_undo_plan_hook(landed, || d.s.undo(d.ann, 2))
        }
        (false, true) => {
            let r = d.s.edit(d.bob, hunk(0, 0, "zero\n"), None);
            *said.lock().unwrap() = Some(format!("{r:?}"));
            d.s.undo(d.ann, 2)
        }
        _ => d.s.undo(d.ann, 2),
    };
    let mut work = crate::differential::take_loop_work();
    work.insert(
        "status.undo_plans_minted_again",
        d.s.status().unwrap().undo_plans_minted_again,
    );
    let ids = d.s.redo_roots_differ_for_tests("ann").unwrap();
    // the spaces the undo put back are fresh (their step's roots unknown): each its own root,
    // by the ID the engine gave it (a minted ID is the writer's, or it names an element that
    // isn't this one)
    let blame = d.s.char_blame(ROOT).unwrap();
    let t = d.text();
    let spaces: Vec<usize> = t.match_indices(" the ").map(|(i, _)| i).collect();
    assert_eq!(spaces.len(), 4, "control: the four spaces back: {t:?}");
    let fresh: Vec<String> = spaces
        .iter()
        .map(|&i| &blame[t[..i].chars().count()])
        .filter(|c| c.ch != ' ' || c.root_client != c.client || c.root_clock != c.clock)
        .map(|c| {
            format!(
                "{:?} {}:{} rooted at {}:{}",
                c.ch, c.client, c.clock, c.root_client, c.root_clock
            )
        })
        .collect();
    let ids = (ids.0, ids.1, fresh);
    let chars: Vec<String> =
        d.s.char_blame(ROOT)
            .unwrap()
            .into_iter()
            .map(|c| {
                format!(
                    "{:?} {:?} {:?} {} {:?} {:?} {}",
                    c.ch, c.pid, c.change, c.clock, c.root_pid, c.root_change, c.root_clock
                )
            })
            .collect();
    let bob = said.lock().unwrap().clone().unwrap_or_default();
    let came = (
        format!("{undo:?}"),
        bob,
        d.text(),
        d.events(),
        steps_shape(&d),
        chars,
    );
    (came, work, ids)
}

/// A minted plan's IDs are the writer's: after an undo of a request whose earlier step mints IDs
/// a later step reads ([`minted_edge_case`]), each space it put back fresh is its own root (by the
/// ID the engine gave it), and the older step's redo entry keeps its window's roots as the live
/// map has them; planned off the lock (nothing landing, and a sharer's change landing: made again)
/// and on it; both answer alike. Each engine. Plant `member-client` (the plan made with the
/// member's own client, a handle the doc never holds) is caught at the own-root assert.
#[test]
fn sharers_minted_ids_are_the_writers() {
    for col in cols() {
        for land in [false, true] {
            let what = format!("land {land}, {col:?}");
            let (off, work, ids_off) = minted_edge_case(true, land, col);
            let (on, _, ids_on) = minted_edge_case(false, land, col);
            assert_eq!(
                (ids_off.2.clone(), ids_on.2.clone()),
                (Vec::<String>::new(), Vec::<String>::new()),
                "row: each space put back fresh is its own root: a minted ID is the writer's ({what})"
            );
            assert!(
                ids_off.0 > 0 && ids_on.0 > 0,
                "control: the redo entry's regions with roots compared ({what}): {} and {}",
                ids_off.0,
                ids_on.0
            );
            assert_eq!(
                (ids_off.1.clone(), ids_on.1.clone()),
                (Vec::<String>::new(), Vec::<String>::new()),
                "row: the redo entry keeps its window's live roots: a minted ID is the writer's ({what})"
            );
            assert!(
                off.0.starts_with("Ok(Applied {"),
                "control: the undo applies ({what}): {}",
                off.0
            );
            let minted = work
                .get("status.undo_plans_minted_again")
                .copied()
                .unwrap_or(0);
            assert_eq!(
                minted,
                u64::from(land),
                "row: made again for a minted ID when a sharer's change landed ({what}): {work:?}"
            );
            assert_eq!(off, on, "row: as planned on the lock ({what})");
        }
    }
}
