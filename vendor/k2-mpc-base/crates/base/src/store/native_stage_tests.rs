//! Rows of a native doc's next generation written ahead of its switch (`native_stage.rs`, feature
//! `native`). Nothing in the kit makes one yet, so the rows' new generation is the doc's own cut:
//! the cut's records, then the records the doc took since it, sealed again for their new place.
//!
//! Plants, each caught by its row at a `row:` assert: `MPC_NATIVE_PLANT` `stage-put-unchecked`,
//! `stage-keeps-stray-rows`, `stage-switch-ignores-epoch`, `stage-switch-ignores-edits`,
//! `rewrite-keeps-stages`, `purge-keeps-stage`; `MPC_BETA_PLANT=barrier-skipped-stage-switch`
//! (the switch an ordinary commit).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::native::{under, NativePlant};
use super::native_purge_tests::{commit_purge, kit_purge, log_head};
use super::native_stage::hooks::{AT, STOPPED};
use super::native_stage::{
    NativeStage, NativeStageSwitch, StageEnd, StagePart, StageStep, StageStop, NOT_ITS_HEADER,
    NO_STORE,
};
use super::native_sweep::hooks::PIECE_BYTES;
use super::native_sweep::SWEEP_PIECE_BYTES;
use super::native_tests::{commit_pending, gk, keys, native_meta, secret, text, TmpDir, KEY, S};
use super::power_loss::PowerLoss;
use super::*;
use crate::engine::{EngineDoc, NativeDoc};

/// A record row of one doc: its generation, index and bytes.
type Rec = (u64, u64, Vec<u8>);

/// The caller's own row a switch writes beside the engine's.
const EXTRA: (&str, &str, &[u8]) = ("rows", "extra", b"the switch's caller wrote this");

/// A closed store the kit wrote, holding native docs `a` (cut once, so on generation 1, with
/// changes since) and `b`, and `a`'s next generation whole: a cut of `a` made three changes before
/// its end, then those three.
struct Ready {
    t: TmpDir,
    file: Vec<u8>,
    a: DocId,
    b: DocId,
    /// `a`'s generation, and its rows.
    gen: NativeGen,
    old: Vec<Rec>,
    /// The next generation's records, the first `ckpt` of them its checkpoint's.
    next: Vec<Vec<u8>>,
    ckpt: usize,
    base: u64,
    text: String,
}

fn ready(tag: &str) -> Ready {
    let t = TmpDir::new(tag);
    let s = Arc::new(DocStore::open(t.db()).unwrap());
    let mut ids = Vec::new();
    for (k, path) in [(0u8, "a.txt"), (1, "b.txt")] {
        let id = s.create(&native_meta(path)).unwrap();
        let (key, secret) = keys(k);
        let mut d = NativeDoc::new_stored(&S, key, secret, s.clone(), id).unwrap();
        for i in 0..4u64 {
            type_one(&s, id, &mut d, &format!("{path} {i} "));
        }
        ids.push(id);
    }
    let (a, b) = (ids[0], ids[1]);
    let mut d = load(&s, a);
    d.cut().unwrap();
    for i in 4..9 {
        type_one(&s, a, &mut d, &format!("a.txt {i} "));
    }
    let mut ahead = d.cut_ahead().unwrap();
    for i in 9..12 {
        type_one(&s, a, &mut d, &format!("a.txt {i} "));
    }
    let mut next: Vec<Vec<u8>> = ahead.records().iter().map(|r| r.to_vec()).collect();
    let (ckpt, base) = (next.len(), ahead.base());
    let (tail, _) = d.adopt_ahead(&mut ahead).unwrap();
    assert_eq!(
        tail.len(),
        6,
        "control: three changes, each with its S record"
    );
    next.extend(tail);
    drop(d);
    let gen = gen_of(&s, a);
    assert_eq!(gen.gen, 1, "control: a was cut once");
    let old = s.native_records_for_tests(a).unwrap();
    let text = load(&s, a).text("t").unwrap();
    assert!(text.starts_with("a.txt 11 "), "control: {text}");
    drop(s);
    let file = crate::store::closed_file::read_closed(&t.db()).unwrap();
    Ready {
        t,
        file,
        a,
        b,
        gen,
        old,
        next,
        ckpt,
        base,
        text,
    }
}

/// One change at the start of `d`'s text, committed.
fn type_one(s: &DocStore, id: DocId, d: &mut NativeDoc, w: &str) {
    d.edit_as(2, &text(0, 0, w)).unwrap();
    commit_pending(s, id, d);
}

/// `a` loaded from `s`.
fn load(s: &Arc<DocStore>, id: DocId) -> NativeDoc {
    NativeDoc::from_store(&S, KEY, secret(), s.clone(), id)
        .unwrap_or_else(|e| panic!("row: the doc loads: {e:?}"))
}

/// `a`'s generation row in `s`.
fn gen_of(s: &DocStore, id: DocId) -> NativeGen {
    s.native_gen(&gk(), id).unwrap().expect("an engine store")
}

/// The two commit settings.
fn settings() -> [(&'static str, StoreSettings); 2] {
    let grouped = CommitDurability::grouped(1_000, 10_000).unwrap();
    [
        ("immediate", StoreSettings::DEFAULT),
        (
            "grouped",
            StoreSettings::DEFAULT.with_commit_durability(grouped),
        ),
    ]
}

impl Ready {
    /// The store open on a layer of its own over its file.
    fn open(&self, with: StoreSettings) -> (PowerLoss, Arc<DocStore>) {
        let layer = PowerLoss::from_image(self.file.clone());
        let s = self.open_on(&layer, with);
        (layer, s)
    }

    fn open_on(&self, layer: &PowerLoss, with: StoreSettings) -> Arc<DocStore> {
        let s = DocStore::open_on_backend_for_tests(layer.clone(), self.t.db(), with);
        Arc::new(s.expect("row: the store opens"))
    }

    fn records(&self) -> Vec<&[u8]> {
        self.next.iter().map(Vec::as_slice).collect()
    }

    /// A stage of `a`, the records before `upto` put, `after` told after each put how many are.
    fn put_upto(
        &self,
        s: &DocStore,
        upto: usize,
        mut after: impl FnMut(usize),
    ) -> Result<NativeStage, StageStop> {
        let mut stage = s.begin_native_stage(&gk(), self.a, crate::store::KIT)?;
        self.put_more(s, &mut stage, upto, &mut after)?;
        Ok(stage)
    }

    fn put_more(
        &self,
        s: &DocStore,
        stage: &mut NativeStage,
        upto: usize,
        after: &mut impl FnMut(usize),
    ) -> Result<(), StageStop> {
        let all = self.records();
        while (stage.count() as usize) < upto {
            let at = stage.count() as usize;
            let (part, end) = match at < self.ckpt {
                true => (StagePart::Checkpoint, self.ckpt.min(upto)),
                false => (StagePart::Tail, upto),
            };
            let n = s.put_native_stage(stage, part, &all[at..end])?;
            assert_eq!(stage.count() as usize, at + n, "row: the put is counted");
            after(at + n);
        }
        Ok(())
    }

    /// The switch, with the records not put and the caller's row ([`EXTRA`]).
    fn switch(&self, s: &Arc<DocStore>, stage: &mut NativeStage) -> Result<NativeGen, StageStop> {
        let hold = s.hold_native(self.a);
        let all = self.records();
        let c = NativeStageSwitch {
            from: &self.gen,
            base: self.base,
            delta: &all[stage.count() as usize..],
            hold: &hold,
        };
        s.switch_native_stage(stage, &c, |w| {
            let mut t = w.open_table(HOST)?;
            t.insert((EXTRA.0, EXTRA.1), EXTRA.2)?;
            Ok(())
        })
    }

    /// What `s`, opened again after a stop, must hold: `a` on one generation, whole, the old one
    /// or (`new`) the next, with the caller's row only beside the next; the same text either way;
    /// `b` as it was. Then `a` takes an edit and a cut.
    fn check(&self, s: &Arc<DocStore>, new: bool, what: &str) {
        let g = gen_of(s, self.a);
        let at = self.gen.gen + u64::from(new);
        assert_eq!(g.gen, at, "row: {what}: the doc's generation");
        let want: Vec<Rec> = match new {
            false => self.old.clone(),
            true => (0..)
                .zip(&self.next)
                .map(|(i, r)| (at, i, r.clone()))
                .collect(),
        };
        let got = s.native_records_for_tests(self.a).unwrap();
        assert!(
            got == want,
            "row: {what}: the rows are that generation's alone: {} rows of {}",
            got.len(),
            want.len()
        );
        if new {
            let ckpt: usize = self.next[..self.ckpt].iter().map(Vec::len).sum();
            let all: usize = self.next.iter().map(Vec::len).sum();
            assert_eq!(
                (g.count, g.bytes, g.base, g.cut_count, g.cut_bytes),
                (
                    self.next.len() as u64,
                    all as u64,
                    self.base,
                    self.ckpt as u64,
                    ckpt as u64
                ),
                "row: {what}: the generation row's figures"
            );
            assert_eq!(
                g.writer, self.gen.writer,
                "row: {what}: the writer's config"
            );
        }
        let extra = s.host_get(EXTRA.0, EXTRA.1).unwrap();
        assert_eq!(
            extra.as_deref(),
            new.then_some(EXTRA.2),
            "row: {what}: the caller's row is there with the switch only"
        );
        let mut d = load(s, self.a);
        assert_eq!(d.text("t").unwrap(), self.text, "row: {what}: the text");
        type_one(s, self.a, &mut d, "after ");
        d.cut()
            .unwrap_or_else(|e| panic!("row: {what}: the doc cuts: {e:?}"));
        assert_eq!(d.text("t").unwrap(), format!("after {}", self.text));
        let (key, secret) = keys(1);
        let b = NativeDoc::from_store(&S, key, secret, s.clone(), self.b);
        let b = b.unwrap_or_else(|e| panic!("row: {what}: the other doc loads: {e:?}"));
        assert!(b.text("t").unwrap().starts_with("b.txt 3 "), "row: {what}");
    }

    /// [`Ready::check`] of the file `image`, opened as any open does.
    fn check_image(&self, image: &[u8], new: bool, what: &str) {
        let p: PathBuf = self.t.db().with_file_name("stopped.redb");
        std::fs::write(&p, image).unwrap();
        let s = DocStore::open(&p);
        assert!(s.is_ok(), "row: {what}: it opens: {:?}", s.as_ref().err());
        self.check(&Arc::new(s.unwrap()), new, what);
    }
}

/// Small pieces while `f` runs: 300 bytes of rows each.
fn in_small_pieces<R>(f: impl FnOnce() -> R) -> R {
    in_pieces_of(300, f)
}

/// Pieces of `bytes` of rows while `f` runs.
fn in_pieces_of<R>(bytes: usize, f: impl FnOnce() -> R) -> R {
    let was = PIECE_BYTES.with(|p| p.replace(Some(bytes)));
    let r = f();
    PIECE_BYTES.with(|p| p.set(was));
    r
}

/// Drop what the doc left, `after` told after each piece how many went; how many pieces.
fn drop_old(s: &DocStore, id: DocId, mut after: impl FnMut(usize)) -> usize {
    let mut n = 0;
    loop {
        let done = s
            .drop_native_old(&gk(), id)
            .expect("row: a piece is dropped");
        n += 1;
        after(n);
        if done {
            return n;
        }
    }
}

/// `s` dropped as a process stopped there would leave it.
fn abandon(s: Arc<DocStore>) {
    let s = Arc::try_unwrap(s).unwrap_or_else(|_| panic!("control: the store's last handle"));
    s.drop_unclean_for_tests();
}

// ---- stops ---------------------------------------------------------------------------------------

/// A stage stopped at any point leaves a doc that opens whole, on the old generation up to the
/// switch's commit and on the new one from it: at every put, at each point of the switch and at
/// every drop, before the commit and after it, under both commit settings, the process stopped
/// (everything it wrote there) and the power lost (the writes in flight gone, and a random part
/// of them kept).
/// `MPC_BETA_PLANT=barrier-skipped-stage-switch` fails, grouped, at the doc's generation after the
/// switch.
#[test]
fn a_stop_at_any_point_leaves_one_whole_generation() {
    let r = ready("stage-stop");
    for (setting, with) in settings() {
        let (layer, s) = r.open(with);
        // each point's name, whether the switch was committed there, and the disk then
        type Shot = (String, bool, Vec<Vec<u8>>);
        let shots = Arc::new(std::sync::Mutex::new(Vec::<Shot>::new()));
        let switched = Arc::new(AtomicBool::new(false));
        let shoot = {
            let (layer, shots, switched) = (layer.clone(), shots.clone(), switched.clone());
            move |at: String| {
                let mut images = vec![layer.stopped(), layer.lose_power(0, true)];
                let seed = shots.lock().unwrap().len() as u64;
                images.extend([1, 2].map(|k| layer.lose_power(2 * seed + k, false)));
                let on_new = switched.load(Ordering::SeqCst);
                shots.lock().unwrap().push((at, on_new, images));
            }
        };
        let at_step = shoot.clone();
        AT.with(|a| {
            *a.borrow_mut() = Some(Box::new(move |step: StageStep| {
                at_step(format!("before a commit, at {step:?}"));
                false
            }))
        });
        let (puts, drops) = in_small_pieces(|| {
            let mut puts = 0;
            let mut stage = r
                .put_upto(&s, r.next.len() - 2, |n| {
                    puts += 1;
                    shoot(format!("after a put, {n} records"));
                })
                .expect("row: the records are put");
            let g = r.switch(&s, &mut stage).expect("row: the switch");
            switched.store(true, Ordering::SeqCst);
            shoot("after the switch".into());
            assert_eq!(gen_of(&s, r.a), g, "row: the switch returns what is stored");
            let drops = drop_old(&s, r.a, |n| shoot(format!("after drop {n}")));
            (puts, drops)
        });
        AT.with(|a| *a.borrow_mut() = None);
        assert!(
            puts >= 4 && drops >= 4,
            "control: {puts} puts, {drops} drops"
        );
        r.check(&s, true, &format!("{setting}, never stopped"));
        abandon(s);
        let shots = std::mem::take(&mut *shots.lock().unwrap());
        assert_eq!(
            shots.len(),
            2 * puts + 4 + 2 * drops,
            "control: {setting}: every point was seen"
        );
        for (at, on_new, images) in &shots {
            for (image, how) in images.iter().zip(["stopped", "power lost", "torn", "torn"]) {
                r.check_image(image, *on_new, &format!("{setting}, {how} {at}"));
            }
        }
        println!(
            "STAGE-STOP {setting}: puts={puts} drops={drops} points={} images={}",
            shots.len(),
            shots.len() * 4
        );
    }
}

/// A transaction of a stage that fails before its commit writes nothing, and ends the stage if it
/// had begun to write: the doc is on its old generation, and a new stage goes through in the same
/// store. (A drop's is made again.)
#[test]
fn a_transaction_that_fails_writes_nothing_and_ends_the_stage() {
    let r = ready("stage-fail");
    for step in [
        StageStep::Put,
        StageStep::Delta,
        StageStep::Extra,
        StageStep::Named,
        StageStep::Dropped,
    ] {
        in_small_pieces(|| {
            let (_layer, s) = r.open(StoreSettings::DEFAULT);
            let stop = move || {
                AT.with(|a| *a.borrow_mut() = Some(Box::new(move |at: StageStep| at == step)))
            };
            let clear = || AT.with(|a| *a.borrow_mut() = None);
            let mut stage = r.put_upto(&s, r.next.len() - 2, |_| {}).unwrap();
            let stopped = StoreError::Corrupt(STOPPED);
            if step == StageStep::Dropped {
                r.switch(&s, &mut stage).unwrap();
                let before = s.native_records_for_tests(r.a).unwrap();
                stop();
                assert_eq!(s.drop_native_old(&gk(), r.a), Err(stopped));
                clear();
                assert!(s.native_records_for_tests(r.a).unwrap() == before);
                drop_old(&s, r.a, |_| {});
                r.check(&s, true, "a drop made again");
                return;
            }
            let before = s.native_records_for_tests(r.a).unwrap();
            stop();
            let e = match step {
                StageStep::Put => r.put_more(&s, &mut stage, r.next.len() - 1, &mut |_| {}),
                _ => r.switch(&s, &mut stage).map(|_| ()),
            };
            clear();
            assert_eq!(e, Err(StageStop::Store(stopped)), "control: {step:?}");
            assert!(
                s.native_records_for_tests(r.a).unwrap() == before && gen_of(&s, r.a) == r.gen,
                "row: {step:?}: nothing is written"
            );
            assert_eq!(s.host_get(EXTRA.0, EXTRA.1).unwrap(), None);
            let ended = |e| assert_eq!(e, Err(over(&r, StageEnd::Failed)), "row: {step:?}: over");
            ended(r.put_more(&s, &mut stage, r.next.len() - 1, &mut |_| {}));
            ended(r.switch(&s, &mut stage).map(|_| ()));
            whole_stage(&r, &s, &format!("a new stage after {step:?} failed"));
        });
    }
}

/// `r`'s doc ended its stage, `why`.
fn over(r: &Ready, why: StageEnd) -> StageStop {
    StageStop::Ended { doc: r.a, why }
}

/// A whole stage of `a` from its beginning, in small pieces, the old generation dropped; then
/// what the store must hold.
fn whole_stage(r: &Ready, s: &Arc<DocStore>, what: &str) {
    in_small_pieces(|| {
        let mut stage = r
            .put_upto(s, r.next.len() - 2, |_| {})
            .unwrap_or_else(|e| panic!("row: {what}: the records are put: {e}"));
        r.switch(s, &mut stage)
            .unwrap_or_else(|e| panic!("row: {what}: it switches: {e}"));
        drop_old(s, r.a, |_| {});
    });
    r.check(s, true, what);
}

/// A commit that fails at the disk, at every put, at the switch and at every drop, under both
/// settings: the store opened again (or, grouped, reopened in place) has the doc whole, on its old
/// generation until the switch's commit and on the new one after it. Grouped, the failure is a later
/// commit's that waits, and takes the puts not yet on the disk: the stage and its switch are
/// refused as rolled back from then on, and a new stage goes through in the same store.
/// `stage-switch-ignores-epoch` fails at the switch after the rollback, and
/// `MPC_BETA_PLANT=barrier-skipped-stage-switch` at the switch the disk is to fail, which then
/// doesn't wait for it.
#[test]
fn a_failed_commit_leaves_one_whole_generation() {
    under(NativePlant::StageSwitchIgnoresEpoch, || {
        let r = ready("stage-disk");
        let upto = r.next.len() - 2;
        in_small_pieces(|| {
            // every commit waiting for the disk: the one that fails is the stage's own (each put
            // one record, so a call is a commit)
            let drops = {
                let (_l, s) = r.open(StoreSettings::DEFAULT);
                let mut stage = r.put_upto(&s, upto, |_| {}).unwrap();
                r.switch(&s, &mut stage).unwrap();
                drop_old(&s, r.a, |_| {})
            };
            let calls = upto + 1 + drops;
            for fail in 0..calls {
                let (layer, s) = r.open(StoreSettings::DEFAULT);
                let mut stage = s.begin_native_stage(&gk(), r.a, crate::store::KIT).unwrap();
                let mut call = 0;
                let mut arm = || {
                    if call == fail {
                        layer.fail_next_sync();
                    }
                    call += 1;
                };
                let mut failed = None;
                while failed.is_none() && (stage.count() as usize) < upto {
                    arm();
                    let one = stage.count() as usize + 1;
                    failed = r.put_more(&s, &mut stage, one, &mut |_| {}).err();
                }
                let mut new = false;
                if failed.is_none() {
                    arm();
                    failed = r.switch(&s, &mut stage).err();
                    new = failed.is_none();
                }
                while failed.is_none() {
                    arm();
                    match s.drop_native_old(&gk(), r.a) {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(e) => failed = Some(e.into()),
                    }
                }
                assert!(
                    matches!(failed, Some(StageStop::Store(_))),
                    "control: call {fail} of {calls} fails: {failed:?}"
                );
                assert_eq!(new, fail > upto, "control: call {fail}");
                abandon(s);
                let disk = PowerLoss::from_image(layer.stopped());
                let again = r.open_on(&disk, StoreSettings::DEFAULT);
                r.check(&again, new, &format!("the disk failed at call {fail}"));
            }
            // grouped: some puts on the disk, some waiting, then a commit that doesn't wait for
            // a group is the one that fails
            let (_, with) = settings()[1];
            for (which, why) in [
                ("a flush", StageEnd::RolledBack),
                ("its own switch", StageEnd::Failed),
            ] {
                for first in ["put", "switch"] {
                    let (layer, s) = r.open(with);
                    let mut stage = r.put_upto(&s, 2, |_| {}).unwrap();
                    s.flush().unwrap();
                    r.put_more(&s, &mut stage, upto, &mut |_| {}).unwrap();
                    layer.fail_next_sync();
                    let failed = match why {
                        StageEnd::RolledBack => s.flush().is_err(),
                        _ => r.switch(&s, &mut stage).is_err(),
                    };
                    assert!(
                        failed && s.rollback_pending(),
                        "row: {which} waits for the disk, so it is what fails there"
                    );
                    assert_eq!(
                        r.put_more(&s, &mut stage, upto + 1, &mut |_| {}),
                        Err(StageStop::Store(StoreError::Recovering)),
                        "row: {which}: refused until the store is reopened"
                    );
                    s.reopen_in_place().unwrap();
                    let now = match first {
                        "put" => r.put_more(&s, &mut stage, upto + 1, &mut |_| {}),
                        _ => r.switch(&s, &mut stage).map(|_| ()),
                    };
                    assert_eq!(
                        now,
                        Err(over(&r, why)),
                        "row: after {which} failed, the stage's {first} is refused"
                    );
                    assert!(
                        s.native_records_for_tests(r.a).unwrap() == r.old,
                        "row: {which}: the old generation alone"
                    );
                    whole_stage(&r, &s, &format!("a new stage after {which} failed"));
                }
            }
            println!("STAGE-DISK calls={calls} rollbacks=4");
        });
    });
}

// ---- what ends a stage ---------------------------------------------------------------------------

/// A way a stage ends: what it is, the reason it gives, and the store's own call that makes it.
type End = (&'static str, StageEnd, fn(&Ready, &Arc<DocStore>));

const ENDS: &[End] = &[
    ("a cut", StageEnd::Cut, |r, s| {
        load(s, r.a).cut().unwrap();
    }),
    ("a purge of text", StageEnd::Purged, |r, s| {
        let mut d = load(s, r.a);
        d.purge(4, &[("t", 0..5)]).unwrap();
        commit_purge(s, r.a, &mut d).unwrap();
    }),
    ("a purge of the kit's rows", StageEnd::Purged, |r, s| {
        let needles = Needles::new([&b"nothing-here"[..]], false);
        s.purge_doc(r.a, &kit_purge(s, r.a, &needles), crate::store::KIT)
            .unwrap();
    }),
    ("its delete", StageEnd::Deleted, |r, s| {
        s.delete_doc(r.a, 2_000).unwrap();
    }),
    ("its space's delete", StageEnd::Deleted, |_, s| {
        assert_eq!(s.delete_space("ws-1", 2_000).unwrap().len(), 2);
    }),
    (
        "the removal of a lost doc's rows",
        StageEnd::Deleted,
        |r, s| {
            s.lose_doc_for_tests(r.a, false);
            s.remove_ownerless_rows(r.a, 2_000).unwrap();
        },
    ),
    (
        "a switch of its engine",
        StageEnd::EngineSwitched,
        |r, s| {
            let head = log_head(s, r.a);
            let plan = super::engine_switch_tests::yrs_plan(s, r.a, head, 903);
            s.switch_commit(r.a, &plan, crate::store::KIT).unwrap();
        },
    ),
    ("its demotion", StageEnd::Demoted, |r, s| {
        s.blob_space_or_create("ws-1", [7; 32], crate::store::KIT)
            .unwrap();
        let mut meta = s.meta(r.a).unwrap();
        let pack = std::mem::replace(&mut meta.pack, BLOB_DOC_PACK.into());
        let rows = DemoteRows {
            pack: &pack,
            meta: &meta,
            versions: &[super::tests::blob_v(s, 2, "ada", None)],
            namers: &[],
            sync: None,
            changes: &[],
            now: 2_000,
        };
        s.demote_text_doc(r.a, &rows, crate::store::KIT).unwrap();
    }),
    ("another stage", StageEnd::Replaced, |r, s| {
        drop(s.begin_native_stage(&gk(), r.a, crate::store::KIT).unwrap());
    }),
];

/// Everything that makes a stage's build wrong ends it, whenever it comes: before the first put,
/// between two and after the last. The next put and the switch are refused with the reason,
/// nothing is written, no rows are left that no doc owns or that keep the file from being
/// rewritten, and the store opens.
/// `stage-put-unchecked` fails at the put after the first of them.
#[test]
fn what_makes_the_build_wrong_ends_the_stage() {
    under(NativePlant::StagePutUnchecked, || {
        let r = ready("stage-ends");
        let last = r.next.len() - 1;
        let mut n = 0;
        for (what, why, end) in ENDS {
            for (when, upto) in [
                ("before the first put", 0),
                ("between puts", 2),
                ("after", last),
            ] {
                let t = TmpDir::new("stage-ends-one");
                std::fs::write(t.db(), &r.file).unwrap();
                let s = Arc::new(DocStore::open(t.db()).unwrap());
                let mut stage = in_small_pieces(|| r.put_upto(&s, upto, |_| {})).unwrap();
                end(&r, &s);
                let rows = s.native_records_for_tests(r.a).unwrap();
                let put = r.put_more(&s, &mut stage, upto + 1, &mut |_| {});
                assert_eq!(
                    put,
                    Err(over(&r, *why)),
                    "row: {what}, {when}: the next put is refused"
                );
                let switch = r.switch(&s, &mut stage).map(|_| ());
                assert_eq!(
                    switch,
                    Err(over(&r, *why)),
                    "row: {what}, {when}: the switch is refused"
                );
                assert!(
                    s.native_records_for_tests(r.a).unwrap() == rows,
                    "row: {what}, {when}: neither wrote a row"
                );
                assert_eq!(s.rewrite_blockers().unwrap(), [], "row: {what}, {when}");
                s.rewrite_file()
                    .unwrap_or_else(|e| panic!("row: {what}, {when}: the rewrite runs: {e:?}"));
                assert_eq!(s.ownerless_rows().unwrap(), [], "row: {what}, {when}");
                let rows = s.native_records_for_tests(r.a).unwrap();
                assert!(
                    rows.windows(2).all(|w| w[0].0 == w[1].0),
                    "row: {what}, {when}: one generation is left at most"
                );
                drop(s);
                let s = Arc::new(DocStore::open(t.db()).expect("row: the store opens"));
                if !rows.is_empty() {
                    let d = load(&s, r.a);
                    assert!(d.text("t").unwrap().ends_with("a.txt 0 "), "row: {what}");
                }
                n += 1;
            }
        }
        println!("STAGE-ENDS cases={n}");
        assert_eq!(n, ENDS.len() * 3);
    });
}

/// A doc whose engine was switched and not confirmed: the revert ends a stage of the engine store
/// the switch made.
#[test]
fn a_reverted_engine_switch_ends_the_stage() {
    let r = ready("stage-revert");
    let (_l, s) = r.open(StoreSettings::DEFAULT);
    let id = s.create(&native_meta("c.txt")).unwrap();
    s.switch_commit(
        id,
        &super::engine_switch_tests::native_plan(&s, id, 0, 904),
        crate::store::KIT,
    )
    .unwrap();
    let mut stage = s.begin_native_stage(&gk(), id, crate::store::KIT).unwrap();
    s.switch_restore_raw(id, crate::store::KIT).unwrap();
    let put = s.put_native_stage(&mut stage, StagePart::Checkpoint, &[b"a header"]);
    let why = StageEnd::EngineSwitched;
    assert_eq!(put, Err(StageStop::Ended { doc: id, why }), "row: refused");
}

/// A rewrite of the file (a purge of another doc makes one) removes the records put so far, and
/// the stage goes on: its next call, a put or the switch, says so once and writes nothing, the
/// records are put again from the first, and the switch gives the whole generation. A purge of the
/// doc itself after the rewrite still ends it.
/// `rewrite-keeps-stages` fails at the call after the rewrite.
#[test]
fn a_rewrite_of_the_file_starts_the_stage_again() {
    under(NativePlant::RewriteKeepsStages, || {
        let r = ready("stage-rewrite");
        let last = r.next.len() - 1;
        for (first, upto) in [("put", 3), ("put", last - 1), ("switch", last)] {
            let t = TmpDir::new("stage-rewrite-one");
            std::fs::write(t.db(), &r.file).unwrap();
            let s = Arc::new(DocStore::open(t.db()).unwrap());
            let mut stage = in_small_pieces(|| r.put_upto(&s, upto, |_| {})).unwrap();
            s.rewrite_file().unwrap();
            let next = match first {
                "put" => r.put_more(&s, &mut stage, upto + 1, &mut |_| {}),
                _ => r.switch(&s, &mut stage).map(|_| ()),
            };
            assert_eq!(
                next,
                Err(StageStop::Swept { doc: r.a }),
                "row: the first {first} after the rewrite is refused"
            );
            assert_eq!(stage.count(), 0, "row: the stage is at its beginning");
            assert!(
                s.native_records_for_tests(r.a).unwrap() == r.old,
                "row: nothing written"
            );
            in_small_pieces(|| r.put_more(&s, &mut stage, last, &mut |_| {}))
                .expect("row: the records are put again");
            r.switch(&s, &mut stage).expect("row: it switches");
            drop_old(&s, r.a, |_| {});
            r.check(&s, true, "put again after a rewrite");
        }
        // swept, then purged: over
        let t = TmpDir::new("stage-rewrite-purge");
        std::fs::write(t.db(), &r.file).unwrap();
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let mut stage = r.put_upto(&s, 3, |_| {}).unwrap();
        s.rewrite_file().unwrap();
        let needles = Needles::new([&b"nothing-here"[..]], false);
        s.purge_doc(r.a, &kit_purge(&s, r.a, &needles), crate::store::KIT)
            .unwrap();
        assert_eq!(
            r.put_more(&s, &mut stage, 4, &mut |_| {}),
            Err(over(&r, StageEnd::Purged)),
            "row: a purge after the rewrite ends the stage"
        );
    });
}

// ---- purges ---------------------------------------------------------------------------------------

mod purges {
    use super::*;
    use crate::doc::Edit;
    use crate::schema::{Kind, Schema};
    use crate::session::{
        AuditEvent, Config, DocEngine, Host, NativeKeysFor, NotReached, OpenOptions, Participant,
        ParticipantKind, PurgeRequest, PurgeScope, Rights, Session, SessionManager, Stay,
        TextFilePack,
    };
    use crate::text::diff::Hunk;

    const MD: TextFilePack = TextFilePack::new("markdown", 1 << 20);
    const MD_SCHEMA: Schema = Schema {
        name: "markdown",
        roots: &[(TextFilePack::ROOT, Kind::Text)],
    };

    /// What the purge erases: a line typed and deleted before it.
    const GONE: &str = "QZX-9942-only-in-what-a-purge-erases\n";

    /// The host: every right, a clock that moves; `p.md`'s keys are the rows' first pair.
    struct H(AtomicU64);

    impl Host for H {
        fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
            Rights::full().with_owner(true)
        }
        fn now_ms(&self) -> u64 {
            self.0.fetch_add(10, Ordering::SeqCst)
        }
        fn on_event(&self, _: &AuditEvent) {}
    }

    struct HostKeys;

    impl NativeKeysFor for HostKeys {
        fn keys(&self, doc: &DocKey, _: &crate::NativeDocId) -> Option<crate::NativeKeys> {
            let (key, secret) = super::super::native_tests::key_bytes(match doc.path.as_str() {
                "p.md" => 0,
                _ => 5,
            });
            Some(crate::NativeKeys::new(key, secret))
        }
    }

    fn manager(s: &Arc<DocStore>) -> SessionManager {
        let c = Config {
            native_beta: true,
            ..Config::default()
        };
        let host = Arc::new(H(AtomicU64::new(1_000_000)));
        SessionManager::new(s.clone(), host, c).with_native_keys(Arc::new(HostKeys))
    }

    fn at(path: &str) -> DocKey {
        DocKey {
            space: "ws".into(),
            path: path.into(),
        }
    }

    fn join(sess: &Arc<Session>) -> crate::session::ConnId {
        let own = Participant::new("own", "own", "#123456", ParticipantKind::Person, "tab");
        sess.join(own, Stay::Held).unwrap().conn
    }

    /// Doc `path` made, the line [`GONE`] added to its text (and `deleted` again), and closed:
    /// cut, its records holding the line.
    fn make(m: &SessionManager, path: &str, deleted: bool) {
        let native = OpenOptions::new().engine(DocEngine::Native);
        let sess = m
            .open_with(Arc::new(MD), &at(path), Some(b"keep\n"), &native)
            .unwrap();
        let c = join(&sess);
        let root = TextFilePack::ROOT;
        sess.replace_text(c, root, &format!("keep\n{GONE}"))
            .unwrap();
        if deleted {
            sess.replace_text(c, root, "keep\n").unwrap();
        }
        drop(sess);
        m.close(&at(path), "row").unwrap();
    }

    fn found(s: &DocStore) -> usize {
        s.scan_for(&[GONE.as_bytes()]).unwrap().len()
    }

    /// A purge at any phase of the doc's stage, and after its switch with the old generation
    /// whole or partly dropped: it reports the file rewritten, no byte of what it erases is in
    /// the file, and the stage, whose records hold it, is over and can't bring it back.
    /// `purge-keeps-stage` fails at the put after the purge.
    #[test]
    fn a_purge_at_any_phase_leaves_nothing_of_either_generation() {
        under(NativePlant::PurgeKeepsStage, || {
            for (phase, after) in ["begun", "some put", "all put", "switched", "some dropped"]
                .into_iter()
                .enumerate()
            {
                let t = TmpDir::new(&format!("stage-purge-{phase}"));
                let s = Arc::new(DocStore::open(t.db()).unwrap());
                let m = manager(&s);
                make(&m, "p.md", false);
                let id = s.find(&at("p.md")).unwrap().expect("stored");
                // the next generation: a cut of the doc with the line in its text, then the
                // change that deletes it
                let mut d =
                    NativeDoc::from_store(&MD_SCHEMA, KEY, secret(), s.clone(), id).unwrap();
                let mut stage = s.begin_native_stage(&gk(), id, crate::store::KIT).unwrap();
                let mut ahead = d.cut_ahead().unwrap();
                let edit = [Edit::Text {
                    root: TextFilePack::ROOT.into(),
                    hunks: vec![Hunk {
                        start: 5,
                        end: 5 + GONE.len(),
                        insert: String::new(),
                    }],
                }];
                d.edit_as(2, &edit).unwrap();
                commit_pending(&s, id, &mut d);
                let records: Vec<Vec<u8>> = ahead.records().iter().map(|r| r.to_vec()).collect();
                let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
                let holds = |r: &[u8]| r.windows(GONE.len()).any(|w| w == GONE.as_bytes());
                assert!(
                    records.iter().any(|r| holds(r)),
                    "control: the next generation holds the line"
                );
                let put = |stage: &mut NativeStage, upto: usize| {
                    while (stage.count() as usize) < upto {
                        let at = stage.count() as usize;
                        s.put_native_stage(stage, StagePart::Checkpoint, &refs[at..upto])?;
                    }
                    Ok::<(), StageStop>(())
                };
                in_small_pieces(|| match phase {
                    0 => {}
                    1 => put(&mut stage, refs.len() - 1).unwrap(),
                    _ => put(&mut stage, refs.len()).unwrap(),
                });
                if phase >= 3 {
                    let from = d.stored_gen().unwrap();
                    let (delta, token) = d.adopt_ahead(&mut ahead).unwrap();
                    let delta: Vec<&[u8]> = delta.iter().map(Vec::as_slice).collect();
                    let c = NativeStageSwitch {
                        from: &from,
                        base: ahead.base(),
                        delta: &delta,
                        hold: d.stored_hold(),
                    };
                    let g = s.switch_native_stage(&mut stage, &c, |_| Ok(())).unwrap();
                    d.switched_to(g, token).unwrap();
                }
                if phase == 4 {
                    let done = in_pieces_of(1, || s.drop_native_old(&gk(), id)).unwrap();
                    assert!(!done, "control: some of the old generation is left");
                }
                drop(d);
                let all = s.native_records_for_tests(id).unwrap();
                let gens: std::collections::BTreeSet<u64> = all.iter().map(|r| r.0).collect();
                let want = 1 + usize::from(phase > 0);
                assert_eq!(gens.len(), want, "control: {after}: the generations there");
                assert!(found(&s) > 0, "control: {after}: the file holds the line");
                let sess = m.open(Arc::new(MD), &at("p.md"), None).unwrap();
                let c = join(&sess);
                let out = sess
                    .purge(c, PurgeRequest::new(PurgeScope::History))
                    .unwrap_or_else(|e| panic!("row: {after}: the purge runs: {e:?}"));
                assert!(
                    out.rewrite.is_some() && !out.not_reached.contains(&NotReached::StoreFile),
                    "row: {after}: the purge reports the store file rewritten: {:?}",
                    out.not_reached
                );
                assert_eq!(
                    found(&s),
                    0,
                    "row: {after}: no byte of the line is in the file"
                );
                if phase < 3 {
                    let again = s.put_native_stage(&mut stage, StagePart::Checkpoint, &refs);
                    let (doc, why) = (id, StageEnd::Purged);
                    assert_eq!(
                        again,
                        Err(StageStop::Ended { doc, why }),
                        "row: {after}: a put after the purge is refused, the stage over"
                    );
                }
                let gens = s.native_records_for_tests(id).unwrap();
                assert!(
                    gens.windows(2).all(|w| w[0].0 == w[1].0),
                    "row: {after}: one generation is left"
                );
                assert_eq!(sess.read(c).unwrap().text_by_root[0].1, "keep\n");
                drop(sess);
                m.release().unwrap();
                drop(m);
                drop(s);
                let s = Arc::new(DocStore::open(t.db()).unwrap());
                assert_eq!(found(&s), 0, "row: {after}: nor once it is opened again");
                println!("STAGE-PURGE {after}: 0 found");
            }
        });
    }

    /// A purge of another doc rewrites the whole file: the stage's records go with it, the stage
    /// doesn't, and nothing of what was purged comes back with the records put again.
    #[test]
    fn a_purge_of_another_doc_leaves_the_stage_to_start_again() {
        let t = TmpDir::new("stage-purge-other");
        let s = Arc::new(DocStore::open(t.db()).unwrap());
        let m = manager(&s);
        make(&m, "q.md", true);
        // a doc of the rows' own beside it
        let id = s.create(&native_meta("a.txt")).unwrap();
        let mut d = NativeDoc::new_stored(&S, KEY, secret(), s.clone(), id).unwrap();
        for i in 0..4 {
            type_one(&s, id, &mut d, &format!("a.txt {i} "));
        }
        let mut stage = s.begin_native_stage(&gk(), id, crate::store::KIT).unwrap();
        let mut ahead = d.cut_ahead().unwrap();
        let records: Vec<Vec<u8>> = ahead.records().iter().map(|r| r.to_vec()).collect();
        let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let mut put = || s.put_native_stage(&mut stage, StagePart::Checkpoint, &refs);
        assert_eq!(put(), Ok(refs.len()), "control: in one piece");
        let sess = m.open(Arc::new(MD), &at("q.md"), None).unwrap();
        let c = join(&sess);
        sess.purge(c, PurgeRequest::new(PurgeScope::History))
            .unwrap();
        assert_eq!(found(&s), 0, "row: the purge leaves no byte of its line");
        assert_eq!(put(), Err(StageStop::Swept { doc: id }), "row: told once");
        assert_eq!(put(), Ok(refs.len()), "row: put again");
        let from = d.stored_gen().unwrap();
        type_one(&s, id, &mut d, "typed since ");
        let (delta, token) = d.adopt_ahead(&mut ahead).unwrap();
        let delta: Vec<&[u8]> = delta.iter().map(Vec::as_slice).collect();
        let now = d.stored_gen().unwrap();
        assert_ne!(now, from, "control: an edit since");
        let switch = NativeStageSwitch {
            from: &now,
            base: ahead.base(),
            delta: &delta,
            hold: d.stored_hold(),
        };
        let g = s
            .switch_native_stage(&mut stage, &switch, |_| Ok(()))
            .unwrap();
        d.switched_to(g, token).unwrap();
        drop_old(&s, id, |_| {});
        assert_eq!(
            load(&s, id).text("t").unwrap(),
            "typed since a.txt 3 a.txt 2 a.txt 1 a.txt 0 ",
            "row: the doc is whole on its new generation"
        );
    }
}

// ---- edits ----------------------------------------------------------------------------------------

/// Edits while the next generation is put and the old one dropped, under both settings: the doc
/// takes one between every two puts and every two drops, then types on while another thread puts.
/// The records of the ones before the switch go into the new generation with it, sealed again by
/// the engine. Every edit is in the text, here and loaded again, with its log row, and the doc
/// refuses none.
#[test]
fn typing_during_a_stage_loses_nothing() {
    for (setting, with) in settings() {
        let t = TmpDir::new("stage-typing");
        let s = Arc::new(DocStore::open_with(t.db(), with).unwrap());
        let id = s.create(&native_meta("a.txt")).unwrap();
        let mut d = NativeDoc::new_stored(&S, KEY, secret(), s.clone(), id).unwrap();
        let mut want = String::new();
        let mut typed = 0u64;
        let mut one = |d: &mut NativeDoc| {
            let w = format!("{typed} ");
            type_one(&s, id, d, &w);
            want.insert_str(0, &w);
            typed += 1;
        };
        for _ in 0..40 {
            one(&mut d);
        }
        for round in 0..2 {
            let before = gen_of(&s, id).gen;
            let mut stage = s.begin_native_stage(&gk(), id, crate::store::KIT).unwrap();
            let mut ahead = d.cut_ahead().unwrap();
            let records: Vec<Vec<u8>> = ahead.records().iter().map(|r| r.to_vec()).collect();
            let put = |stage: &mut NativeStage| {
                let at = stage.count() as usize;
                s.put_native_stage(stage, StagePart::Checkpoint, &[records[at].as_slice()])
                    .expect("row: a put");
            };
            let (mut during, all) = (0, records.len() as u64);
            if round == 0 {
                // an edit between every two
                while stage.count() < all {
                    put(&mut stage);
                    one(&mut d);
                    during += 1;
                }
            } else {
                // the puts from another thread, each once the typing has gone on past the last
                let seen = AtomicU64::new(0);
                std::thread::scope(|sc| {
                    let (stage, seen) = (&mut stage, &seen);
                    let puts = sc.spawn(move || {
                        while stage.count() < all {
                            put(stage);
                            let at = seen.load(Ordering::SeqCst);
                            while seen.load(Ordering::SeqCst) < at + 5 {
                                std::thread::yield_now();
                            }
                        }
                    });
                    while !puts.is_finished() {
                        one(&mut d);
                        during += 1;
                        seen.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
            let least = [3, 15][round];
            assert!(during >= least, "control: {during} edits during the puts");
            assert_eq!(gen_of(&s, id).gen, before, "row: the doc is where it was");
            let from = d.stored_gen().unwrap();
            let (delta, token) = d.adopt_ahead(&mut ahead).unwrap();
            assert_eq!(
                delta.len(),
                2 * during,
                "control: each change and its S record"
            );
            let delta: Vec<&[u8]> = delta.iter().map(Vec::as_slice).collect();
            let c = NativeStageSwitch {
                from: &from,
                base: ahead.base(),
                delta: &delta,
                hold: d.stored_hold(),
            };
            let g = s
                .switch_native_stage(&mut stage, &c, |_| Ok(()))
                .unwrap_or_else(|e| panic!("row: {setting}: the switch: {e}"));
            d.switched_to(g, token).unwrap();
            assert_eq!(
                gen_of(&s, id).gen,
                before + 1,
                "row: on the next generation"
            );
            let drops = in_small_pieces(|| drop_old(&s, id, |_| one(&mut d)));
            assert!(drops > 2, "control: {drops} drops with an edit after each");
            println!("STAGE-TYPING {setting} round={round} during={during} drops={drops}");
        }
        let back = load(&s, id);
        for (which, d) in [("live", &d), ("loaded", &back)] {
            assert_eq!(
                d.text("t").unwrap(),
                want,
                "row: {setting}, {which}: every edit"
            );
        }
        assert_eq!(back.changes(), typed, "row: {setting}: every change");
        let log = s.load(id).unwrap().updates.len() as u64;
        assert_eq!(log, typed, "row: {setting}: a log row each");
        let rows = s.native_records_for_tests(id).unwrap();
        assert_eq!(
            rows.len() as u64,
            gen_of(&s, id).count,
            "row: one generation"
        );
    }
}

/// A switch whose caller doesn't know of a change the doc took since is refused, with nothing
/// written: the change isn't in the new generation, and would be gone with the old one. The stage
/// stays, and so do the doc and the change.
/// `stage-switch-ignores-edits` fails at the switch.
#[test]
fn a_switch_that_would_lose_an_edit_is_refused() {
    under(NativePlant::StageSwitchIgnoresEdits, || {
        let r = ready("stage-edit");
        let (_l, s) = r.open(StoreSettings::DEFAULT);
        let mut stage = r.put_upto(&s, r.next.len() - 2, |_| {}).unwrap();
        type_one(&s, r.a, &mut load(&s, r.a), "unknown to the caller ");
        let now = gen_of(&s, r.a);
        assert_eq!(
            r.switch(&s, &mut stage),
            Err(StageStop::Store(StoreError::LogMoved(
                r.a,
                r.gen.count,
                now.count
            ))),
            "row: a switch that would lose an edit is refused"
        );
        assert_eq!(gen_of(&s, r.a), now, "row: nothing written");
        assert_eq!(
            load(&s, r.a).text("t").unwrap(),
            format!("unknown to the caller {}", r.text)
        );
        // not ended: more records may still be put
        in_small_pieces(|| r.put_more(&s, &mut stage, r.next.len() - 1, &mut |_| {}))
            .expect("row: the stage goes on");
    });
}

// ---- a put and a switch ---------------------------------------------------------------------------

/// Rows an earlier writer left at the next generation's place, more than a piece of them: a
/// stage's first put removes them, in pieces, before it writes, and its generation is its own
/// records alone.
/// `stage-keeps-stray-rows` fails at the switch.
#[test]
fn a_stage_clears_what_an_earlier_one_left() {
    under(NativePlant::StageKeepsStrayRows, || {
        let r = ready("stage-stray");
        let (_l, s) = r.open(StoreSettings::DEFAULT);
        in_small_pieces(|| {
            let mut given_up = s.begin_native_stage(&gk(), r.a, crate::store::KIT).unwrap();
            let junk = vec![b"left".as_slice(); 40];
            let mut n = 0;
            while n < junk.len() {
                n += s
                    .put_native_stage(&mut given_up, StagePart::Checkpoint, &junk[n..])
                    .unwrap();
            }
        });
        let commits = s.commits();
        let mut stage = in_small_pieces(|| r.put_upto(&s, 1, |_| {})).unwrap();
        println!("STAGE-STRAY commits={}", s.commits() - commits);
        in_small_pieces(|| r.put_more(&s, &mut stage, r.next.len() - 2, &mut |_| {})).unwrap();
        let g = r.switch(&s, &mut stage);
        assert!(g.is_ok(), "row: the next generation is whole: {g:?}");
        drop_old(&s, r.a, |_| {});
        r.check(&s, true, "over an earlier stage's rows");
    });
}

/// A put writes at most a piece (1 MiB of rows), a larger record alone, and the drops go in the
/// same pieces: 4 MB in records of 100 KiB is ten to a transaction.
#[test]
fn a_put_and_a_drop_are_bounded() {
    let r = ready("stage-bound");
    let (_l, s) = r.open(StoreSettings::DEFAULT);
    let record = vec![7u8; 100 << 10];
    let large = vec![8u8; 3 << 20];
    let mut tail = vec![record.as_slice(); 40];
    tail.push(&large);
    assert_eq!(SWEEP_PIECE_BYTES / (record.len() + 24), 10, "control");
    let mut stage = r.put_upto(&s, r.ckpt, |_| {}).unwrap();
    let (mut at, mut puts) = (0, Vec::new());
    while at < tail.len() {
        let before = s.commits();
        let n = s
            .put_native_stage(&mut stage, StagePart::Tail, &tail[at..])
            .unwrap();
        assert_eq!(s.commits() - before, 1, "row: a put is one transaction");
        puts.push(n);
        at += n;
    }
    assert_eq!(puts, [10, 10, 10, 10, 1], "row: the records of each put");
    let hold = s.hold_native(r.a);
    let c = NativeStageSwitch {
        from: &r.gen,
        base: r.base,
        delta: &[],
        hold: &hold,
    };
    let g = s.switch_native_stage(&mut stage, &c, |_| Ok(())).unwrap();
    assert_eq!(g.count, r.ckpt as u64 + 41);
    drop_old(&s, r.a, |_| {});
    // the next one's drops, over those rows (the doc's records aren't an engine's any more)
    let mut stage = s.begin_native_stage(&gk(), r.a, crate::store::KIT).unwrap();
    s.put_native_stage(&mut stage, StagePart::Checkpoint, &r.records()[..r.ckpt])
        .unwrap();
    let c = NativeStageSwitch { from: &g, ..c };
    s.switch_native_stage(&mut stage, &c, |_| Ok(())).unwrap();
    assert_eq!(
        drop_old(&s, r.a, |_| {}),
        5,
        "row: four pieces, and the large record's"
    );
    assert_eq!(
        s.native_records_for_tests(r.a).unwrap().len(),
        r.ckpt,
        "row: the current generation alone"
    );
}

/// A switch is refused while another live instance holds the doc, nothing written and the stage
/// as it was; and over a first record that isn't the doc's own header, the doc on its old
/// generation. A checkpoint's record after a later one is refused too.
#[test]
fn a_switch_checks_what_a_cut_checks() {
    let r = ready("stage-checks");
    let (_l, s) = r.open(StoreSettings::DEFAULT);
    let mut stage = r.put_upto(&s, r.next.len() - 2, |_| {}).unwrap();
    let other = s.hold_native(r.a);
    assert_eq!(
        r.switch(&s, &mut stage),
        Err(StageStop::Store(StoreError::CutDocOpen { doc: r.a })),
        "row: refused while another instance holds the doc"
    );
    assert_eq!(gen_of(&s, r.a), r.gen);
    drop(other);
    r.switch(&s, &mut stage).expect("row: then it goes");
    assert_eq!(
        r.switch(&s, &mut stage),
        Err(over(&r, StageEnd::Switched)),
        "row: once"
    );
    // the other doc's header
    let (_l, s) = r.open(StoreSettings::DEFAULT);
    let header = s.native_record(r.b, 0, 0).unwrap().unwrap();
    let mut stage = s.begin_native_stage(&gk(), r.a, crate::store::KIT).unwrap();
    s.put_native_stage(&mut stage, StagePart::Checkpoint, &[header.as_slice()])
        .unwrap();
    assert_eq!(
        r.switch(&s, &mut stage),
        Err(StageStop::Store(StoreError::Corrupt(NOT_ITS_HEADER))),
        "row: another doc's header is refused"
    );
    assert_eq!(gen_of(&s, r.a), r.gen, "row: nothing written");
    let mut stage = r.put_upto(&s, r.ckpt + 1, |_| {}).unwrap();
    let late = s.put_native_stage(&mut stage, StagePart::Checkpoint, &[b"late"]);
    assert!(matches!(
        late,
        Err(StageStop::Store(StoreError::Corrupt(_)))
    ));
    whole_stage(&r, &s, "after them all");
    assert_eq!(
        s.begin_native_stage(&gk(), 999, crate::store::KIT).err(),
        Some(StoreError::Corrupt(NO_STORE))
    );
}

// ---- sizes ----------------------------------------------------------------------------------------

/// What a staged generation costs, printed and never gated: the file's size before (rewritten, so
/// with no room to spare), at its peak and rewritten again; the puts, the switch's transaction and
/// the drops; and the longest wait of an edit of another doc in the store (one writer at a time,
/// whatever the doc) while another thread puts, then drops, each call straight after the last:
/// a person's edits and, in runs of their own, an agent's (`fair.rs`: a person's goes in next, an
/// agent may be passed over), beside an edit's with nothing else running. On a small doc, one of a
/// million characters, that one with 20,000 changes since its checkpoint (a merge's shape), and one
/// of eight million; under both settings. By name, in release:
/// `cargo test -p k2-mpc-base --features native --release --lib staged_generation_sizing --
/// --ignored --nocapture`.
#[test]
#[ignore = "a measurement: tools/perf/measure.sh runs it (release, on a node); the measures part once, small: tools/tests/full.sh"]
fn staged_generation_sizing() {
    let grouped = CommitDurability::grouped(32, 100).unwrap();
    let grouped = StoreSettings::DEFAULT.with_commit_durability(grouped);
    let points = [
        ("small", 1, 10),
        ("1M", 100, 10),
        ("1M+20k", 100, 20_000),
        ("8M", 800, 10),
    ];
    let points = &points[..if crate::differential::small() {
        1
    } else {
        points.len()
    }];
    for &(size, pastes, since) in points {
        for (setting, with) in [("immediate", StoreSettings::DEFAULT), ("grouped", grouped)] {
            for person in [true, false] {
                sized(size, pastes, since, setting, with, person);
            }
        }
    }
}

/// One run of [`staged_generation_sizing`]: a doc of `pastes` pastes of 10,000 characters and
/// 2,000 edits over it, with `since` changes after the cut its next generation starts from.
fn sized(
    size: &str,
    pastes: usize,
    since: usize,
    setting: &str,
    with: StoreSettings,
    person: bool,
) {
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    let max = |v: &[Duration]| ms(v.iter().copied().max().unwrap_or_default());
    let t = TmpDir::new("stage-size");
    let s = Arc::new(DocStore::open_with(t.db(), with).unwrap());
    let id = s.create(&native_meta("a.txt")).unwrap();
    let mut d = NativeDoc::new_stored(&S, KEY, secret(), s.clone(), id).unwrap();
    for p in 0..pastes {
        let body: String = (0..1_000).map(|i| format!("{p:03}-{i:05}\n")).collect();
        type_one(&s, id, &mut d, &body);
    }
    let len = d.text("t").unwrap().len();
    let spread = |d: &mut NativeDoc, n: usize| {
        for i in 0..n {
            let at = i.wrapping_mul(7_919) % len;
            d.edit_as(2 + (i % 5) as u64, &text(at, at, "x")).unwrap();
            commit_pending(&s, id, d);
        }
    };
    spread(&mut d, 2_000);
    // the doc whose edits wait
    let other = s.create(&native_meta("b.txt")).unwrap();
    let (key, other_secret) = keys(1);
    let mut b = NativeDoc::new_stored(&S, key, other_secret, s.clone(), other).unwrap();
    let mut edit = || {
        let at = Instant::now();
        let mut one = || type_one(&s, other, &mut b, "y");
        match person {
            true => crate::fair::in_prompt_lane(one),
            false => one(),
        }
        at.elapsed()
    };
    let mut alone: Vec<Duration> = (0..200).map(|_| edit()).collect();
    alone.sort();
    let mut stage = s.begin_native_stage(&gk(), id, crate::store::KIT).unwrap();
    let mut ahead = d.cut_ahead().unwrap();
    spread(&mut d, since);
    let ckpt: Vec<Vec<u8>> = ahead.records().iter().map(|r| r.to_vec()).collect();
    let (tail, token) = d.adopt_ahead(&mut ahead).unwrap();
    let from = d.stored_gen().unwrap();
    let sum = |v: &[Vec<u8>]| v.iter().map(Vec::len).sum::<usize>();
    let bytes = sum(&ckpt) + sum(&tail);
    let largest = ckpt.iter().chain(&tail).map(Vec::len).max().unwrap_or(0);
    let (put, delta) = tail.split_at(tail.len().saturating_sub(128));
    let parts: [(StagePart, Vec<&[u8]>); 2] = [
        (
            StagePart::Checkpoint,
            ckpt.iter().map(Vec::as_slice).collect(),
        ),
        (StagePart::Tail, put.iter().map(Vec::as_slice).collect()),
    ];
    s.rewrite_file().unwrap();
    let file = || std::fs::metadata(t.db()).unwrap().len();
    let before = file();
    // `work` on a thread of its own once the typing has begun, and the waits of the edits
    // typed until it is done
    let mut beside = |work: &mut (dyn FnMut() -> Vec<Duration> + Send)| {
        let begun = AtomicBool::new(false);
        let mut waits = Vec::new();
        let calls = std::thread::scope(|sc| {
            let begun = &begun;
            let by = sc.spawn(move || {
                while !begun.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                work()
            });
            while !by.is_finished() {
                waits.push(edit());
                begun.store(true, Ordering::SeqCst);
            }
            by.join().unwrap()
        });
        (calls, waits)
    };
    let (puts, put_waits) = beside(&mut || {
        let mut took = Vec::new();
        for (part, records) in &parts {
            let mut at = 0;
            while at < records.len() {
                let now = Instant::now();
                at += s
                    .put_native_stage(&mut stage, *part, &records[at..])
                    .unwrap();
                took.push(now.elapsed());
            }
        }
        took
    });
    let mut peak = file();
    let delta: Vec<&[u8]> = delta.iter().map(Vec::as_slice).collect();
    let c = NativeStageSwitch {
        from: &from,
        base: ahead.base(),
        delta: &delta,
        hold: d.stored_hold(),
    };
    let at = Instant::now();
    let g = s.switch_native_stage(&mut stage, &c, |_| Ok(())).unwrap();
    let switch = at.elapsed();
    d.switched_to(g, token).unwrap();
    peak = peak.max(file());
    let (drops, drop_waits) = beside(&mut || {
        let mut took = Vec::new();
        loop {
            let now = Instant::now();
            let done = s.drop_native_old(&gk(), id).unwrap();
            took.push(now.elapsed());
            if done {
                return took;
            }
        }
    });
    s.flush().unwrap();
    peak = peak.max(file());
    s.rewrite_file().unwrap();
    println!(
        "STAGE-SIZE doc={size} chars={len} setting={setting} edits_of={} records={} \
         bytes={bytes} largest_record={largest} file_before={before} file_peak={peak} \
         file_after={} puts={} put_max_ms={:.2} delta_records={} switch_ms={:.2} drops={} \
         drop_max_ms={:.2} alone_median_ms={:.2} alone_max_ms={:.2} edits_in_puts={} \
         wait_puts_max_ms={:.2} edits_in_drops={} wait_drops_max_ms={:.2}",
        if person { "person" } else { "agent" },
        ckpt.len() + tail.len(),
        file(),
        puts.len(),
        max(&puts),
        delta.len(),
        ms(switch),
        drops.len(),
        max(&drops),
        ms(alone[alone.len() / 2]),
        max(&alone),
        put_waits.len(),
        max(&put_waits),
        drop_waits.len(),
        max(&drop_waits),
    );
    let back = load(&s, id);
    assert_eq!(
        back.text("t").unwrap(),
        d.text("t").unwrap(),
        "row: the doc is whole on its new generation"
    );
}
