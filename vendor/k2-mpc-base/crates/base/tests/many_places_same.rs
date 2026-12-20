//! What a change of many places does, whole: what every subscriber is sent, what the log holds,
//! who owns each character and where it came from, what undo, redo and revert answer, and the
//! text a store opened again reads.
//!
//! One script, run twice in the same build with the same seeds: once on the kit's one-pass ways
//! (each loop over a change's hunks one pass, the engine's places opened in halves), once on the
//! old ways they replace (`differential::with_old_loops`: each loop place by place, the engine's
//! places one after another). The two digests must be equal, and so must how often each case
//! came up: several people and an agent, edits of up to 80 places (some touching, with
//! characters outside the BMP), late edits carried through others' changes, whole-text writes,
//! steps undone and done again with others' changes inside them.
//!
//! Plant: `MPC_MANY_PLANT=conflict-line-off` (the first conflict an undo step numbers is a line off,
//! on the one-pass way only) fails the row at its digest assert.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use rand::{rngs::SmallRng, Rng, SeedableRng};

use k2_mpc_base::differential::{with_old_loops, with_side, Path, Side};
use k2_mpc_base::session::{
    AuditEvent, ChangeEvent, Config, ConnId, EditOptions, Host, Participant, ParticipantKind,
    Rights, Session, SessionManager, Stay, TextFilePack, UndoMode, UndoOutcome, UndoRequest,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::{apply, Hunk};
use k2_mpc_base::Edit;

const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// FNV-1a over everything told to it.
struct Digest(u64);

impl Digest {
    fn bytes(&mut self, b: &[u8]) {
        for x in b.iter().chain((b.len() as u64).to_le_bytes().iter()) {
            self.0 = (self.0 ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn num(&mut self, n: u64) {
        self.bytes(&n.to_le_bytes());
    }
    fn hunks(&mut self, hs: &[Hunk]) {
        self.num(hs.len() as u64);
        for h in hs {
            self.num(h.start as u64);
            self.num(h.end as u64);
            self.bytes(h.insert.as_bytes());
        }
    }
    fn outcome(&mut self, o: &UndoOutcome) {
        let (kind, regions) = match o {
            UndoOutcome::Applied {
                steps,
                result,
                skipped,
                blocked,
            } => {
                self.num(*steps as u64);
                self.num(result.lines_added as u64);
                self.num(result.lines_removed as u64);
                for c in &result.changed {
                    self.num(c.first as u64);
                    self.num(c.last as u64);
                }
                let more = blocked.iter().flatten();
                (1, skipped.iter().chain(more).collect::<Vec<_>>())
            }
            UndoOutcome::Conflicts { step, conflicts } => {
                self.num(*step as u64);
                (2, conflicts.iter().collect())
            }
            UndoOutcome::Blocked { conflicts } => (3, conflicts.iter().collect()),
            UndoOutcome::Nothing => (4, Vec::new()),
            o => panic!("{o:?}"),
        };
        self.num(kind);
        for c in regions {
            self.num(c.range.start as u64);
            self.num(c.range.end as u64);
            self.num(c.lines.0 as u64);
            self.num(c.lines.1 as u64);
            for t in [&c.base, &c.ours, &c.theirs] {
                self.bytes(t.as_bytes());
            }
        }
    }
}

/// How often each thing the row is for came up.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Met {
    many: u64,
    late: u64,
    applied: u64,
    skipped: u64,
    conflicts: u64,
    lines_past_one: u64,
}

const PIECES: [&str; 12] = [
    "a",
    "word ",
    "two words, ",
    "\n",
    "é",
    "😀",
    "日本 ",
    ",",
    ". ",
    "x_1 ",
    "\n\n",
    "longer piece ",
];

fn piece(rng: &mut SmallRng, most: usize) -> String {
    (0..rng.gen_range(0..=most))
        .map(|_| PIECES[rng.gen_range(0..PIECES.len())])
        .collect()
}

/// Up to `most` hunks on `text`: in order, some touching the one before.
fn hunks(rng: &mut SmallRng, text: &str, most: usize) -> Vec<Hunk> {
    let at: Vec<usize> = text
        .char_indices()
        .map(|c| c.0)
        .chain([text.len()])
        .collect();
    let want = rng.gen_range(1..=most);
    let step = (at.len() / want).max(2);
    let mut out: Vec<Hunk> = Vec::new();
    let mut k = rng.gen_range(0..step);
    while k < at.len() && out.len() < want {
        let end = (k + rng.gen_range(0..6)).min(at.len() - 1);
        let insert = piece(rng, 2);
        let taken = out
            .last()
            .is_some_and(|h| h.is_insertion() && h.start == at[k]);
        if end > k || (!insert.is_empty() && !taken) {
            out.push(Hunk {
                start: at[k],
                end: at[end],
                insert,
            });
        }
        let gap = rng.gen_range(0..step);
        k = end + gap.max(usize::from(end == k));
    }
    out
}

struct Run {
    s: Arc<Session>,
    conns: Vec<ConnId>,
    events: Receiver<std::sync::Arc<ChangeEvent>>,
}

impl Run {
    fn read(&self) -> (u64, String) {
        let r = self.s.read(self.conns[0]).unwrap();
        (r.version, r.text_by_root[0].1.clone())
    }
    fn take(&self, d: &mut Digest) {
        while let Ok(e) = self.events.try_recv() {
            d.num(e.version);
            d.bytes(e.pid.as_bytes());
            d.num(e.client);
            d.bytes(e.kind.as_str().as_bytes());
            d.hunks(&e.hunks);
        }
    }
}

fn script(seed: u64, d: &mut Digest, met: &mut Met) {
    let dir = std::env::temp_dir().join(format!("k2mb-same-{}-{seed}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut rng = SmallRng::seed_from_u64(seed);
    let first: String = (0..300).map(|_| piece(&mut rng, 4)).collect();
    let store = Arc::new(DocStore::open(dir.join("d.redb")).unwrap());
    let host = Arc::new(H(AtomicU64::new(1_000_000)));
    let mut c = Config::default();
    c.edit_rate_per_s = 1_000_000;
    c.edit_burst = 1_000_000;
    c.idle_leave_ms = u64::MAX / 4;
    let mgr = SessionManager::new(store.clone(), host.clone(), c);
    let key = DocKey {
        space: "ws".into(),
        path: "same.md".into(),
    };
    let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
    let s = mgr
        .open(pack.clone(), &key, Some(first.as_bytes()))
        .unwrap();
    let conns: Vec<ConnId> = [("pat", false), ("robin", false), ("bot", true)]
        .into_iter()
        .map(|(p, agent)| {
            let kind = match agent {
                true => ParticipantKind::Agent,
                false => ParticipantKind::Person,
            };
            let who = Participant::new(p, p, "#2563eb", kind, "tab");
            s.join(who, Stay::Held).unwrap().conn
        })
        .collect();
    let events = s.subscribe(conns[0]).unwrap();
    let run = Run { s, conns, events };
    let mut texts = vec![run.read()];
    for _ in 0..40 {
        host.0.fetch_add(2_000, Ordering::SeqCst);
        let who = run.conns[rng.gen_range(0..run.conns.len())];
        let (version, text) = run.read();
        let most = if rng.gen_range(0..3) == 0 { 80 } else { 6 };
        match rng.gen_range(0..100) {
            0..=34 => {
                let hs = hunks(&mut rng, &text, most);
                met.many += u64::from(hs.len() > 30);
                let edits = vec![Edit::Text {
                    root: ROOT.into(),
                    hunks: hs.clone(),
                }];
                run.s.edit(who, edits, Some(version)).unwrap();
                assert_eq!(run.read().1, apply(&text, &hs), "seed {seed}: the edit");
            }
            35..=54 => {
                let back = rng.gen_range(1..=4).min(texts.len());
                let (base, old) = texts[texts.len() - back].clone();
                let hs = hunks(&mut rng, &old, most);
                met.late += u64::from(base < version && hs.len() > 10);
                let r = run.s.edit_at_base(who, ROOT, base, hs, &EditOptions::new());
                match r {
                    Ok(r) => d.hunks(&r.hunks),
                    Err(e) => d.bytes(e.to_json().as_bytes()),
                }
            }
            55..=62 => {
                let hs = hunks(&mut rng, &text, most);
                let r = run.s.replace_text(who, ROOT, &apply(&text, &hs)).unwrap();
                d.num(r.lines_added as u64);
                d.num(r.lines_removed as u64);
            }
            63..=94 => {
                let mut ask = UndoRequest::steps(rng.gen_range(1..=3));
                if rng.gen_range(0..2) == 0 {
                    ask = ask.mode(UndoMode::Partial);
                }
                let o = match rng.gen_range(0..3) {
                    0 => run.s.redo_with(who, &ask),
                    _ => run.s.undo_with(who, &ask),
                };
                let o = o.unwrap();
                match &o {
                    UndoOutcome::Applied { skipped, .. } => {
                        met.applied += 1;
                        met.skipped += skipped.len() as u64;
                    }
                    UndoOutcome::Conflicts { conflicts, .. } => {
                        met.conflicts += 1;
                        let far = conflicts.iter().filter(|c| c.lines.0 > 1);
                        met.lines_past_one += far.count() as u64;
                    }
                    _ => {}
                }
                d.outcome(&o);
            }
            _ => {
                let change = rng.gen_range(1..=version.max(1));
                match run.s.revert(who, change, true) {
                    Ok(o) => d.outcome(&o),
                    Err(e) => d.bytes(e.report().id().as_bytes()),
                }
            }
        }
        run.take(d);
        let now = run.read();
        d.bytes(now.1.as_bytes());
        if texts.last().map(|t| t.0) != Some(now.0) {
            texts.push(now);
        }
    }
    // who owns each character, and the element it came from
    for c in run.s.char_blame(ROOT).unwrap() {
        d.num(u64::from(u32::from(c.ch)));
        for n in [
            c.client,
            c.clock,
            c.change.unwrap_or(0),
            c.root_client,
            c.root_clock,
        ] {
            d.num(n);
        }
        d.bytes(c.pid.unwrap_or_default().as_bytes());
        d.bytes(c.root_pid.unwrap_or_default().as_bytes());
    }
    // the engine's own bytes, and the hunks each change holds
    let id = store.find(&key).unwrap().unwrap();
    let loaded = store.load(id).unwrap();
    if let Some((seq, state)) = &loaded.snapshot {
        d.num(*seq);
        d.bytes(state);
    }
    for u in loaded.yrs_updates().unwrap() {
        d.bytes(u);
    }
    let (last, text) = run.read();
    for seq in 1..=last {
        for (_, hs) in store.change_hunks(id, seq).unwrap().unwrap_or_default() {
            d.hunks(&hs);
        }
        d.num(u64::from(store.authored_hunks(id, seq).unwrap().is_some()));
    }
    // and opened again
    drop(run);
    mgr.release().unwrap();
    drop((mgr, store));
    let store = Arc::new(DocStore::open(dir.join("d.redb")).unwrap());
    let mgr = SessionManager::new(store, host, Config::default());
    let s = mgr.open(pack, &key, None).unwrap();
    let who = Participant::new("pat", "pat", "#2563eb", ParticipantKind::Person, "tab");
    let conn = s.join(who, Stay::Held).unwrap().conn;
    assert_eq!(s.read(conn).unwrap().text_by_root[0].1, text, "seed {seed}");
    drop((s, mgr));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The script over every seed: the digest, the digest after each seed, and how often each case
/// came up.
fn workload() -> (u64, Vec<u64>, Met) {
    let (mut d, mut met) = (Digest(0xcbf2_9ce4_8422_2325), Met::default());
    let mut each = Vec::new();
    for seed in 0..60 {
        let mut side = Side::new(Path::MainDoc).with_client_seed(seed);
        with_side(&mut side, || script(seed, &mut d, &mut met));
        each.push(d.0);
    }
    (d.0, each, met)
}

#[test]
fn changes_of_many_places_are_what_the_old_ways_make() {
    let plant = std::env::var("MPC_MANY_PLANT");
    println!("MPC_MANY_PLANT={}", plant.as_deref().unwrap_or("(unset)"));
    let (fast, fast_each, fast_met) = workload();
    let (old, old_each, old_met) = with_old_loops(workload);
    println!("MANY-SAME one-pass digest={fast:#018x} met={fast_met:?}");
    println!("MANY-SAME old-ways digest={old:#018x} met={old_met:?}");
    let first = fast_each.iter().zip(&old_each).position(|(a, b)| a != b);
    assert_eq!(
        fast, old,
        "row: a change of many places differs from what the old ways make (first at seed {first:?})"
    );
    assert_eq!(fast_met, old_met, "row: the cases came up as often");
    for met in [&fast_met, &old_met] {
        assert!(
            met.many > 50
                && met.late > 20
                && met.applied > 100
                && met.skipped > 20
                && met.conflicts > 20
                && met.lines_past_one > 20,
            "control: each case came up: {met:?}"
        );
    }
}
