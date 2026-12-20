//! What a revert does with the changes a promotion recorded: a plain file's versions become a
//! live doc's changes, and each one's record names the characters the change had. Lines that
//! start alike are the hard case: "seed:2" taken out above "seed:3" reads, in a comparison of
//! the two texts, as "2", the line's end and the next line's "seed:" taken out.
//!
//! Kits from v0.9.7.1 until the one that added these rows recorded that comparison. Such records
//! stay in stores; no revert goes by one ([`super::record_check`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::line_work_tests::Rng;
use super::record_check::MISRECORDED;
use super::tier0::SECOND_DIFF;
use super::word_author_tests::{self, engines};
use super::*;
use crate::blob::{BlobConfig, BlobStore};
use crate::doc::Edit;
use crate::store::{scan_file, DocKey, DocStore, Seq};
use crate::text::diff::Hunk;
use crate::text::lines::Tokens;

const ROOT: &str = TextFilePack::ROOT;

struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full().with_owner(true)
    }
    fn now_ms(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

fn who(pid: &str, kind: ParticipantKind) -> Participant {
    Participant::new(pid, pid, "#123456", kind, "tab")
}

/// A file of `x\n` whose later versions (`who`, text) were promoted, with the change each became
/// and alice, its owner, in the live doc.
struct Fx {
    dir: PathBuf,
    store: Arc<DocStore>,
    mgr: SessionManager,
    s: Arc<Session>,
    alice: ConnId,
    changes: Vec<Seq>,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    /// `old`: recorded as a kit before this one did.
    fn new(steps: &[(&str, &str)], old: bool) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let name = format!("k2mb-promrec-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let host = Arc::new(H(AtomicU64::new(1_000_000)));
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let h = host.clone();
        let blobs = BlobStore::open(
            store.clone(),
            dir.join("blobs"),
            BlobConfig::default(),
            Arc::new(move || h.0.load(Ordering::SeqCst)),
        );
        let config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            ..Config::default()
        };
        let mgr = SessionManager::new(store.clone(), host, config)
            .with_blob_store(Arc::new(blobs.unwrap()));
        let key = DocKey {
            space: "ws".into(),
            path: "a.md".into(),
        };
        let b = mgr.open_blob(Arc::new(AnyFile), &key, Some(&mut &b"x\n"[..]));
        let b = b.unwrap();
        for (k, (pid, text)) in steps.iter().enumerate() {
            let c = b
                .join(who(pid, ParticipantKind::Agent), Stay::Held)
                .unwrap();
            b.write_bytes(c.conn, text.as_bytes(), k as u64 + 1)
                .unwrap();
        }
        SECOND_DIFF.with(|x| x.set(old));
        let pack = Arc::new(TextFilePack::new("markdown", 4 << 20));
        let done = mgr.promote_blob(pack, &key);
        SECOND_DIFF.with(|x| x.set(false));
        let (s, done) = done.unwrap();
        let changes = (2..2 + steps.len() as u64).map(|vid| {
            match done.versions.iter().find(|(v, _)| *v == vid).unwrap().1 {
                Promoted::Text { change, .. } => change.expect("a change"),
                ref p => panic!("control: {p:?}"),
            }
        });
        let changes = changes.collect();
        let alice = s.join(who("alice", ParticipantKind::Person), Stay::Held);
        Fx {
            dir,
            store,
            mgr,
            alice: alice.unwrap().conn,
            s,
            changes,
        }
    }

    fn text(&self) -> String {
        self.s.read(self.alice).unwrap().text_by_root[0].1.clone()
    }

    /// Alice makes the first `from` of the live text into `to`.
    fn edit(&self, from: &str, to: &str) {
        let live = self.text();
        assert!(live.contains(from), "control: {live:?} has {from:?}");
        let new = live.replacen(from, to, 1);
        self.s.replace_text(self.alice, ROOT, &new).unwrap();
        assert_eq!(self.text(), new, "control: the later edit");
    }

    /// Every change of the doc, the newest first.
    fn changes_made(&self) -> Vec<Seq> {
        let log = self.s.log(self.alice, &LogQuery::default()).unwrap();
        let change = |i: LogItem| match i {
            LogItem::Change { info, .. } => Some(info.seq),
            _ => None,
        };
        log.into_iter().filter_map(change).collect()
    }

    /// Revert `change`: whether it applied, else why its regions conflict.
    fn revert(&self, change: Seq, partial: bool) -> Result<(), Vec<Option<String>>> {
        match self.s.revert(self.alice, change, partial).unwrap() {
            UndoOutcome::Applied { .. } => Ok(()),
            UndoOutcome::Conflicts { conflicts, .. } | UndoOutcome::Blocked { conflicts } => {
                assert!(
                    !conflicts.is_empty(),
                    "control: a refusal names its regions"
                );
                Err(conflicts.into_iter().map(|c| c.why).collect())
            }
            o => panic!("control: {o:?}"),
        }
    }
}

/// "seed:2" taken out above "seed:3", and added above it.
const TAKEN: [(&str, &str); 3] = [
    ("p16", "x\nseed:2\n"),
    ("p14", "x\nseed:2\nseed:3\n"),
    ("p16", "x\nseed:3\n"),
];
const ADDED: [(&str, &str); 2] = [("p14", "x\nseed:3\n"), ("p16", "x\nseed:2\nseed:3\n")];

/// The line that starts alike, changed after the promotion.
const LATER: [(&str, &str); 5] = [
    ("seed:3", "sead:3"),
    ("seed:3", "seed:33"),
    ("seed:3", "my seed:3"),
    ("seed:3\n", ""),
    ("seed:3", "grain:3"),
];

/// A promoted line taken out or added beside one that starts alike is reverted as that line,
/// whatever became of the other one. The one refusal is an honest one: where the line stood,
/// somebody has typed. `MPC_BETA_PLANT=promotion-records-second-diff` (the record a second
/// comparison of the texts) fails.
#[test]
fn a_promoted_change_is_reverted_as_the_line_it_was() {
    for (from, to) in LATER {
        let at = format!("{from:?} made {to:?}");
        let f = Fx::new(&TAKEN, false);
        f.edit(from, to);
        let before = f.text();
        let said = f.revert(f.changes[2], false);
        if to == "my seed:3" {
            assert_eq!(said, Err(vec![None]), "row: taken out, {at}");
            assert_eq!(f.text(), before, "row: taken out, {at}");
        } else {
            assert_eq!(said, Ok(()), "row: taken out, {at}");
            let want = before.replacen("x\n", "x\nseed:2\n", 1);
            assert_eq!(f.text(), want, "row: taken out, {at}");
        }
        let f = Fx::new(&ADDED, false);
        f.edit(from, to);
        let want = f.text().replacen("seed:2\n", "", 1);
        let said = f.revert(f.changes[1], false);
        assert_eq!(said, Ok(()), "row: added, {at}");
        assert_eq!(f.text(), want, "row: added, {at}");
    }
}

/// No revert goes by a record that names other characters than its change had, whole or
/// partial, nor does the revert of an earlier change, which is carried through it: nothing is
/// written, and the refusal says why and what to do. What came after it is reverted as ever,
/// and restoring a version works. `MPC_BETA_PLANT=wrong-record-trusted` (the check left out)
/// writes into the next line.
#[test]
fn no_revert_goes_by_a_record_that_names_other_characters() {
    let more = [
        ("p16", "x\nseed:2\n"),
        ("p14", "x\nseed:2\nseed:3\n"),
        ("p16", "x\nseed:3\n"),
        ("p14", "x\nseed:3\nseed:4\n"),
        ("p16", "x\nseed:4\n"),
        ("p14", "x\nseed:4\nthe end\n"),
    ];
    // the last of the changes whose record is wrong
    for (steps, wrong) in [(&TAKEN[..], 2), (&ADDED[..], 1), (&more[..], 4)] {
        let line = steps[wrong].1.lines().last().unwrap();
        let edits: Vec<Vec<(String, String)>> = vec![
            vec![],
            vec![(line.to_owned(), format!("my {line}"))],
            vec![(line.to_owned(), line.replace("seed", "grain"))],
            vec![("x\n".to_owned(), "x\nnew\n".to_owned())],
        ];
        for edits in &edits {
            for partial in [false, true] {
                for k in (0..steps.len()).rev() {
                    let f = Fx::new(steps, true);
                    for (from, to) in edits {
                        f.edit(from, to);
                    }
                    let at = format!("{steps:?}, then {edits:?}, change {k}, partial {partial}");
                    let before = f.text();
                    let said = f.revert(f.changes[k], partial);
                    if k <= wrong {
                        let said = said.expect_err(&format!("row: refused: {at}"));
                        let all = said.iter().all(|w| w.as_deref() == Some(MISRECORDED));
                        assert!(all, "row: why: {said:?}: {at}");
                        assert_eq!(f.text(), before, "row: the text: {at}");
                    } else {
                        assert_eq!(said, Ok(()), "row: a right record: {at}");
                        assert_eq!(f.text(), before.replacen("the end\n", "", 1), "row: {at}");
                    }
                    // the way out the refusal names
                    let vs = f.s.versions(f.alice).unwrap();
                    f.s.restore(f.alice, vs[wrong].id).unwrap();
                    assert_eq!(f.text(), steps[wrong - 1].1, "row: restored: {at}");
                }
            }
        }
    }
}

/// Each way a wrong record shows, where it is the only one: a character it took out still
/// stands; somebody took that character out later; a character it put in is another change's.
/// The plants `record-standing-unasked`, `record-deleted-again-unasked` and
/// `record-maker-unasked` leave one out each, and fail at its own case.
#[test]
fn a_wrong_record_is_known_by_what_stands_what_went_later_and_who_made_it() {
    // "seed " of the line that stayed is what the record says went with "2"
    let spaced = [
        ("p16", "x\nseed 2\n"),
        ("p14", "x\nseed 2\nseed 3\n"),
        ("p16", "x\nseed 3\n"),
    ];
    let f = Fx::new(&spaced, true);
    let said = f.revert(f.changes[2], false);
    assert_eq!(
        said,
        Err(vec![Some(MISRECORDED.into())]),
        "row: still stands"
    );

    let f = Fx::new(&spaced, true);
    f.edit("seed 3", "3");
    f.edit("3", "my 3");
    let said = f.revert(f.changes[2], false);
    assert_eq!(said, Err(vec![Some(MISRECORDED.into())]), "row: went later");
    assert_eq!(f.text(), "x\nmy 3\n", "row: went later: the text");

    let f = Fx::new(&ADDED, true);
    let said = f.revert(f.changes[1], false);
    assert_eq!(said, Err(vec![Some(MISRECORDED.into())]), "row: another's");
}

/// A right record is never taken for a wrong one: what was taken out and put back by an undo, a
/// redo, a revert or a restore, and taken out again, in a doc loaded from its store each time.
#[test]
fn a_right_record_is_never_refused_as_a_wrong_one() {
    let f = Fx::new(&TAKEN, false);
    let load = |f: &Fx| f.s.reload_for_tests().unwrap();
    for round in 0..3 {
        f.edit("seed:3\n", "");
        f.s.undo(f.alice, 1).unwrap();
        load(&f);
        assert_eq!(f.text(), "x\nseed:3\n", "control: undone");
        f.edit("seed:3\n", "");
        load(&f);
        let gone = f.changes_made()[0];
        assert_eq!(f.revert(gone, false), Ok(()), "row: round {round}");
        load(&f);
        assert_eq!(f.text(), "x\nseed:3\n", "control: reverted");
    }
    let mut asked = 0;
    for c in f.changes_made() {
        if let Err(why) = f.revert(c, false) {
            assert!(why.iter().all(Option::is_none), "row: change {c}: {why:?}");
        }
        asked += 1;
    }
    assert!(asked >= 15, "control: {asked} changes asked");
}

/// A purge of a promoted doc leaves no byte of what it purges, by text, by person and of the
/// whole history, by a right record and by a wrong one, with lines that share no 8 bytes (what
/// the scan counts as a piece): in the store and in the stored file's versions.
#[test]
fn a_purge_after_a_promotion_leaves_nothing_whatever_was_recorded() {
    let steps = [
        ("p16", "x\nk=Q7QVZXJWHG\n"),
        ("p14", "x\nk=Q7QVZXJWHG\nk=mnbvcxzlkj\n"),
        ("p16", "x\nk=mnbvcxzlkj\n"),
    ];
    let gone: &[u8] = b"Q7QVZXJWHG";
    for old in [false, true] {
        for how in ["text", "person", "history"] {
            let f = Fx::new(&steps, old);
            let places = || {
                let mut n = f.store.scan_for(&[gone]).unwrap().len();
                let mut dirs = vec![f.dir.join("blobs")];
                while let Some(d) = dirs.pop() {
                    for e in std::fs::read_dir(d).unwrap() {
                        let p = e.unwrap().path();
                        match p.is_dir() {
                            true => dirs.push(p),
                            false => n += scan_file(&p, &[gone]).unwrap().len(),
                        }
                    }
                }
                n
            };
            assert!(places() > 0, "control: it is there");
            let scope = match how {
                "text" => PurgeScope::Text("Q7QVZXJWHG".into()),
                "history" => PurgeScope::History,
                _ => PurgeScope::Participant {
                    pid: "p16".into(),
                    pseudonym: "erased-1".into(),
                },
            };
            f.s.purge(f.alice, PurgeRequest::new(scope)).unwrap();
            assert_eq!(places(), 0, "row: {how}, an old record: {old}");
            assert_eq!(f.text(), "x\nk=mnbvcxzlkj\n", "row: the text: {how}");
        }
    }
}

/// A right record is never taken for a wrong one, whatever happened to the doc: 16 walks on every
/// engine of typing, agents' writes whole and on a base, another program's saves, undo, redo, reverts
/// of anyone's change, restores, purges by text, by person and of the history, records leaving the
/// window while a pending one stays, cuts and loads. After every step every record the doc still has
/// is judged, also those a revert wouldn't ask about, and none is wrong.
#[test]
fn no_record_of_a_doc_that_was_never_promoted_is_judged_wrong() {
    const DONE: [&str; 12] = [
        "type", "delete", "write", "base", "save", "undo", "redo", "revert", "restore", "purge",
        "window", "load",
    ];
    for &native in engines() {
        let mut did = [0usize; DONE.len()];
        let (mut judged, mut most, mut steps) = (0usize, 0usize, 0usize);
        for seed in 0..16u64 {
            let mut r = Rng(seed * 7_919 + 3);
            let f = word_author_tests::Fx::with(native, Tokens::Words, |c| {
                c.revert_keep_ms = 0;
                c.revert_keep_changes = 12;
                c.history_tick_ms = 0;
            });
            let mut bot = None;
            let words = [
                "seed:",
                "seed:2",
                "a",
                "the ",
                "\n",
                " ",
                "日本",
                "secret-of-bot ",
            ];
            for step in 0..80 {
                let who = who_of(&mut r, &f, &mut bot);
                let now = f.s.read(f.ann).unwrap().text_by_root[0].1.clone();
                let k = r.below(DONE.len());
                let ok = match DONE[k] {
                    "type" => {
                        let at = floor(&now, r.below(now.len() + 1));
                        f.s.edit(who, hunk(at, at, words[r.below(words.len())]), None)
                            .is_ok()
                    }
                    "delete" if !now.is_empty() => {
                        let at = floor(&now, r.below(now.len()));
                        let end = ceil(&now, (at + 1 + r.below(12)).min(now.len()));
                        f.s.edit(who, hunk(at, end, ""), None).is_ok()
                    }
                    "write" => {
                        f.s.replace_text(who, ROOT, &redrawn(&mut r, &now, &words))
                            .is_ok()
                    }
                    "base" => {
                        let vs = f.s.versions(f.ann).unwrap_or_default();
                        let base = f.s.read(who).map(|x| x.version).unwrap_or(0);
                        let new = redrawn(&mut r, &now, &words);
                        vs.len() < 1_000 && f.s.write_base(who, ROOT, base, &new).is_ok()
                    }
                    "save" => {
                        f.s.flush(f.ann).unwrap();
                        let new = redrawn(&mut r, &now, &words);
                        std::fs::write(f.dir.join("ws").join("d.json"), new).unwrap();
                        matches!(f.s.file_changed(), Ok(DiskCheck::Ingested { .. }))
                    }
                    "undo" => matches!(f.s.undo(who, 1), Ok(UndoOutcome::Applied { .. })),
                    "redo" => {
                        let _ = f.s.undo(who, 1);
                        matches!(f.s.redo(who, 1), Ok(UndoOutcome::Applied { .. }))
                    }
                    "revert" => {
                        let last = f.s.read(f.ann).unwrap().version.max(1);
                        let c = last - r.below(last.min(16) as usize) as u64;
                        let out = f.s.revert(f.ann, c, r.below(2) == 0);
                        if let Ok(UndoOutcome::Conflicts { conflicts, .. }) = &out {
                            let why = conflicts.iter().find_map(|x| x.why.clone());
                            assert_eq!(why, None, "row: a revert refused: {seed}, {step}");
                        }
                        matches!(out, Ok(UndoOutcome::Applied { .. }))
                    }
                    "restore" => {
                        let vs = f.s.versions(f.ann).unwrap();
                        !vs.is_empty() && f.s.restore(f.ann, vs[r.below(vs.len())].id).is_ok()
                    }
                    // now and then: it takes the stacks and the versions with it
                    "purge" if r.below(6) == 0 => {
                        let scope = match r.below(3) {
                            0 => PurgeScope::Text("secret-of-bot".into()),
                            1 => PurgeScope::History,
                            _ => PurgeScope::Participant {
                                pid: "bot".into(),
                                pseudonym: format!("erased-{seed}-{step}"),
                            },
                        };
                        bot = None;
                        f.s.purge(f.ann, PurgeRequest::new(scope).even_if_waiting())
                            .is_ok()
                    }
                    "window" => {
                        f.s.cut_for_tests();
                        f.mgr.tick().is_ok()
                    }
                    "load" => f.s.reload_for_tests().is_ok(),
                    _ => false,
                };
                did[k] += usize::from(ok);
                let (wrong, n) = f.s.misrecorded_for_tests().unwrap();
                let at = format!("native={native}, walk {seed}, step {step}, {}", DONE[k]);
                assert_eq!(wrong, Vec::<Seq>::new(), "row: {at}");
                (judged, most, steps) = (judged + n, most.max(n), steps + 1);
            }
        }
        let each: Vec<_> = DONE.iter().zip(did).collect();
        println!(
            "JUDGED native={native}: {judged} records in {steps} steps, at most {most}: {each:?}"
        );
        assert!(did.iter().all(|n| *n > 4), "control: {each:?}");
        assert!(judged > 10_000 && most >= 10, "control: {judged}, {most}");
    }
}

fn hunk(start: usize, end: usize, insert: &str) -> Vec<Edit> {
    let hunks = vec![Hunk {
        start,
        end,
        insert: insert.into(),
    }];
    let root = ROOT.to_owned();
    vec![Edit::Text { root, hunks }]
}

fn floor(t: &str, mut at: usize) -> usize {
    while !t.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil(t: &str, mut at: usize) -> usize {
    while !t.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// Ann, bea, or an agent writing for ann, whose changes wait for her word; it joins again after an
/// erasure removed it.
fn who_of(r: &mut Rng, f: &word_author_tests::Fx, bot: &mut Option<ConnId>) -> ConnId {
    match r.below(3) {
        0 => f.ann,
        1 => f.bea,
        _ => *bot.get_or_insert_with(|| {
            let p = who("bot", ParticipantKind::Agent).on_behalf_of("ann");
            f.s.join(p, Stay::Held).unwrap().conn
        }),
    }
}

/// `t` with some lines and words taken out, doubled, or put in: what a whole text written again is.
fn redrawn(r: &mut Rng, t: &str, words: &[&str]) -> String {
    let mut out = String::new();
    for w in t.split_inclusive([' ', '\n', ':']) {
        match r.below(12) {
            0 => {}
            1 => out.push_str(&[w, w].concat()),
            2 => {
                out.push_str(words[r.below(words.len())]);
                out.push_str(w);
            }
            _ => out.push_str(w),
        }
    }
    if out.len() < 40 || out == t {
        out.push_str(words[r.below(words.len())]);
    }
    out.truncate(floor(&out, out.len().min(1_500)));
    out
}

/// What the check adds to the first revert after a load, which holds the doc's lock: on the largest
/// window, 10,000 changes, with small records and with 64 MiB of them.
#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn what_the_first_revert_after_a_load_costs() {
    let sizes = [(1_000, 20), (10_000, 20), (10_000, 5_500)];
    for &(n, bytes) in &sizes[..if crate::differential::small() { 1 } else { 3 }] {
        let f = word_author_tests::Fx::new(false, Tokens::Words);
        let mut len = 0;
        for k in 0..n {
            // taken out again every other time, so the text stays small and the records don't
            let text = format!("{k:08} {}\n", "word ".repeat(bytes / 5));
            match k % 2 {
                0 => f.edit(f.ann, len, len, &text),
                _ => f.edit(f.ann, 0, len, ""),
            }
            len = if k % 2 == 0 { text.len() } else { 0 };
        }
        let last = f.s.read(f.ann).unwrap().version;
        for round in 0..7 {
            f.s.reload_for_tests().unwrap();
            let t = std::time::Instant::now();
            let (wrong, judged) = f.s.misrecorded_for_tests().unwrap();
            let cold = t.elapsed();
            let t = std::time::Instant::now();
            f.s.misrecorded_for_tests().unwrap();
            let warm = t.elapsed();
            f.s.reload_for_tests().unwrap();
            let t = std::time::Instant::now();
            f.s.revert(f.ann, last, true).unwrap();
            let first = t.elapsed();
            let t = std::time::Instant::now();
            f.s.revert(f.ann, last, true).unwrap();
            let next = t.elapsed();
            println!(
                "COST {n} changes of {bytes} bytes, {judged} judged, round {round}: the check {warm:?} \
                 (with the doc's map {cold:?}), the first revert {first:?}, the next {next:?}"
            );
            assert!(wrong.is_empty());
        }
    }
}
