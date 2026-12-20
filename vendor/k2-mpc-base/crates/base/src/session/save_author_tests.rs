//! What another program's save of the file takes from a paragraph it changed in two places. A
//! paragraph is one line, and a merge decides by whole lines, so the save's change is compared
//! again by words inside the lines it changed ([`diff::changes_inside`]): the words it left keep
//! their author and whatever sits on them. What a save's merge decides is the same with it and
//! without.

use super::line_work_tests::Rng;
use super::position::{transform, Bias};
use super::word_author_tests::{engines, Fx};
use super::*;
use crate::store::Seq;
use crate::text::diff::{self, without_second_diff, Hunk};
use crate::text::lines::Tokens;
use crate::text::merge;

const ROOT: &str = TextFilePack::ROOT;
const WAS: &str = "Top line.\n\
    Monday the committee reviewed the whole proposal and asked for two changes before Friday.\n\
    Last line.\n";
const NOW: &str = "Top line.\n\
    Tuesday the committee reviewed the whole proposal and asked for two changes before Sunday.\n\
    Last line.\n";
const KEPT: &str = " the committee reviewed the whole proposal and asked for two changes before ";
const REWRITTEN: &str = "Top line.\n\
    Nobody on the board had read the plan, and so a vote for it or not was put off to May.\n\
    Last line.\n";

fn text(f: &Fx) -> String {
    f.s.read(f.ann).unwrap().text_by_root[0].1.clone()
}

/// The file as another program leaves it, taken into the doc.
fn save(f: &Fx, now: &str) {
    f.s.flush(f.ann).unwrap();
    std::fs::write(f.dir.join("ws").join("d.json"), now).unwrap();
    let got = f.s.file_changed().unwrap();
    let taken = matches!(got, DiskCheck::Ingested { .. });
    assert!(taken, "control: the save is taken: {got:?}");
}

/// An agent in the doc.
fn bot(f: &Fx) -> ConnId {
    let kind = ParticipantKind::Agent;
    let who = Participant::new("bot", "bot", "#123456", kind, "cli");
    f.s.join(who, Stay::Held).unwrap().conn
}

/// Ann's `was`, on one engine, written to the file.
fn anns(native: bool, was: &str) -> Fx {
    let f = Fx::new(native, Tokens::Words);
    f.edit(f.ann, 0, 0, was);
    f
}

/// Another program changes the first and the last word of ann's paragraph: those two are the
/// file's and all between them is still hers, live and loaded again from the store, and what she
/// typed there she can still undo. `MPC_BETA_PLANT=second-diff-left-out` fails here: the whole
/// paragraph is the file's.
#[test]
fn a_save_that_changes_both_ends_of_a_paragraph_leaves_its_middle() {
    for &native in engines() {
        let f = anns(native, &WAS.replace("whole ", ""));
        let at = WAS.find("whole ").unwrap();
        f.s.flush(f.ann).unwrap();
        f.edit(f.ann, at, at, "whole ");
        save(&f, NOW);
        let n = KEPT.len();
        // a word goes with the blank after it
        let want = [('a', 10), ('f', 8), ('a', n - 1), ('f', 7), ('a', 12)];
        assert_eq!(f.whose(), want, "row: native={native}: live");
        f.s.reload_for_tests().unwrap();
        assert_eq!(f.whose(), want, "row: native={native}: reloaded");
        let f = anns(native, &WAS.replace("whole ", ""));
        f.s.flush(f.ann).unwrap();
        f.edit(f.ann, at, at, "whole ");
        save(&f, NOW);
        let got = f.s.undo(f.ann, 1).unwrap();
        let applied = matches!(got, UndoOutcome::Applied { .. });
        assert!(applied, "row: native={native}: her undo: {got:?}");
        assert_eq!(text(&f), NOW.replace("whole ", ""), "row: native={native}");
    }
}

/// What sits on the words a save left stays on them: a caret, a claim on the paragraph, and a
/// place a host keeps by carrying it through the change's hunks (a comment).
#[test]
fn what_sits_on_the_words_a_save_left_stays_there() {
    for &native in engines() {
        let f = anns(native, WAS);
        let at = WAS.find("whole").unwrap();
        let caret = |f: &Fx| {
            let all = f.s.roster(f.ann).unwrap();
            let me = all.iter().find(|e| e.participant.pid == "ann").unwrap();
            me.cursor.as_ref().map(|c| (c.cursor.anchor, c.cursor.head))
        };
        let (a, h) = (At::Byte(at), At::Byte(at + 5));
        f.s.set_cursor(f.ann, ROOT, a, h).unwrap();
        let lines = LineRange {
            root: ROOT.into(),
            first: 2,
            last: 2,
        };
        f.s.claim(f.ann, lines.clone(), None, None, false).unwrap();
        let before = f.s.read(f.ann).unwrap().version;
        save(&f, NOW);
        let now = NOW.find("whole").unwrap();
        assert_eq!(
            caret(&f),
            Some((now, now + 5)),
            "row: native={native}: caret"
        );
        let claims = f.s.claims(f.ann).unwrap();
        let held: Vec<_> = claims.iter().map(|c| (&*c.pid, &c.lines)).collect();
        assert_eq!(held, [("ann", &lines)], "row: native={native}: claim");
        let mut on = (at, at + 5);
        for e in f.s.events_since(f.ann, before).unwrap() {
            on.0 = transform(on.0, &e.hunks, Bias::After);
            on.1 = transform(on.1, &e.hunks, Bias::Before);
        }
        assert_eq!(&NOW[on.0..on.1], "whole", "row: native={native}: comment");
    }
}

/// A paragraph written anew is the writer's whole, the short words both texts happen to share
/// too: no scatter of kept pieces.
#[test]
fn a_rewritten_paragraph_has_one_author() {
    let new = REWRITTEN;
    for &native in engines() {
        let f = anns(native, WAS);
        save(&f, new);
        let n = new.len() - 10 - 11;
        let got = f.whose();
        let file: usize = got.iter().filter(|r| r.0 == 'f').map(|r| r.1).sum();
        assert_eq!(got.len(), 3, "row: native={native}: {got:?}");
        assert!(file >= n - 2, "row: native={native}: {got:?}");
        assert_eq!(text(&f), new, "row: native={native}");
    }
}

/// Keystrokes on their way while a save lands, made on the text before it: in the words it left,
/// each lands where it was typed, once, and nothing else moves. Without the second diff the save
/// writes the whole paragraph again, though only its first and last word changed: every word between
/// stands where it was, so each is refused, a deletion too (a conflict the client shows; "done" would
/// be said with the word still there). On a word the save did change, typing still is refused.
#[test]
fn a_keystroke_on_its_way_lands_in_the_words_a_save_left() {
    let middle = WAS.find("whole").unwrap();
    let first = WAS.find("Monday").unwrap();
    let short = WAS.find("and ").unwrap();
    // what is typed, and the text it should give
    let typed = [
        ("an insertion", middle, middle, "very "),
        ("inside a word", middle + 2, middle + 2, "-"),
        ("a deletion", middle, middle + 6, ""),
        ("a short word deleted", short, short + 4, ""),
        ("a replacement", middle, middle + 5, "entire"),
    ];
    for (&native, agent) in engines().iter().flat_map(|n| [(n, false), (n, true)]) {
        for (how, start, end, insert) in typed {
            let run = || {
                let f = anns(native, WAS);
                f.s.flush(f.ann).unwrap();
                let who = if agent { bot(&f) } else { f.ann };
                let base = f.s.read(f.ann).unwrap().version;
                save(&f, NOW);
                let h = Hunk {
                    start,
                    end,
                    insert: insert.into(),
                };
                let opts = EditOptions::new();
                let got = f.s.edit_at_base(who, ROOT, base, vec![h], &opts);
                (got.map(|_| ()).map_err(|e| e.id()), text(&f))
            };
            let (got, after) = run();
            let by = NOW.find("whole").unwrap() - middle;
            let mut want = NOW.to_owned();
            want.replace_range(start + by..end + by, insert);
            let (was, before) = without_second_diff(run);
            println!("KEYSTROKE native={native} {how}: before {was:?} {before:?}");
            println!("KEYSTROKE native={native} {how}: now {got:?} {after:?}");
            assert_eq!(got, Ok(()), "row: native={native}: {how}");
            assert_eq!(after, want, "row: native={native}: {how}");
            assert_eq!(
                was,
                Err("MPC-E111"),
                "row: native={native}: {how}, without it"
            );
            assert_eq!(before, NOW, "control: native={native}: {how}");
        }
        let f = anns(native, WAS);
        f.s.flush(f.ann).unwrap();
        let base = f.s.read(f.ann).unwrap().version;
        save(&f, NOW);
        let h = Hunk {
            start: first + 2,
            end: first + 2,
            insert: "x".into(),
        };
        let got =
            f.s.edit_at_base(f.ann, ROOT, base, vec![h], &EditOptions::new());
        assert_eq!(got.map(|_| ()).map_err(|e| e.id()), Err("MPC-E111"), "row");
        assert_eq!(text(&f), NOW, "row: native={native}: on a changed word");
    }
}

const WORDS: [&str; 12] = [
    "a",
    "of",
    "the",
    "and",
    "Monday",
    "proposal",
    "review",
    "naïve",
    "日本",
    "x,y",
    "{\"k\":1}",
    "",
];

/// A few lines of words.
fn draft(r: &mut Rng) -> String {
    let mut s = String::new();
    for _ in 0..1 + r.below(5) {
        for _ in 0..r.below(9) {
            s.push_str(WORDS[r.below(WORDS.len())]);
            s.push(' ');
        }
        s.push('\n');
    }
    if r.below(4) == 0 {
        s.pop();
    }
    s
}

/// `s` as someone else leaves it: words changed, added and taken out, lines added, taken out,
/// split and joined.
fn revised(r: &mut Rng, s: &str) -> String {
    revised_from(r, s).0
}

/// [`revised`], and for each byte of `s` whether the result holds it, put there from `s`.
fn revised_from(r: &mut Rng, s: &str) -> (String, Vec<bool>) {
    let mut held = vec![false; s.len()];
    let mut hold = |w: &str| {
        let at = w.as_ptr() as usize - s.as_ptr() as usize;
        held[at..at + w.len()].fill(true);
    };
    let mut out = String::new();
    for line in s.split_inclusive('\n') {
        match r.below(9) {
            0 => continue,
            1 => {
                out.push_str(WORDS[r.below(WORDS.len())]);
                out.push('\n');
            }
            2..=4 => {
                hold(line);
                out.push_str(line);
                continue;
            }
            _ => {}
        }
        for w in line.split_inclusive([' ', '\n']) {
            match r.below(10) {
                0 => {}
                1 => {
                    out.push_str(WORDS[r.below(WORDS.len())]);
                    out.push(if r.below(5) == 0 { '\n' } else { ' ' });
                    hold(w);
                    out.push_str(w);
                }
                2 => {
                    out.push_str(WORDS[r.below(WORDS.len())]);
                    out.push(' ');
                }
                _ => {
                    hold(w);
                    out.push_str(w);
                }
            }
        }
    }
    (out, held)
}

/// The second diff has one limit for a whole save, in counted work: a save that rewrites many long
/// paragraphs spends it on the first of them, the ones after are one change each, as a block over
/// 64 KiB is, and the text is the save's either way. A paragraph changed at both ends keeps its middle
/// before them and not after. `MPC_BETA_PLANT=second-diff-unbounded` (a limit for each block) fails.
#[test]
fn the_second_diff_has_one_limit_for_a_whole_save() {
    let mut r = Rng(9);
    let mut long = || {
        let w = |r: &mut Rng| format!("word{:04} ", r.below(5_000));
        let all: Vec<String> = (0..6_000).map(|_| w(&mut r)).collect();
        let mut turned = all.clone();
        turned.reverse();
        (all.concat() + "\n", turned.concat() + "\n")
    };
    let heavy: Vec<(String, String)> = (0..12).map(|_| long()).collect();
    let text = |now: bool| {
        let mut t = if now { NOW } else { WAS }.to_owned();
        for (was, new) in &heavy {
            t += if now { new } else { was };
            t += "Between.\n";
        }
        t + if now { NOW } else { WAS }
    };
    let (was, now) = (text(false), text(true));
    let hunks = diff::whole_line_hunks(&was, &now);
    assert_eq!(hunks.len(), 14, "control: one block a paragraph");
    let mut work = diff::save_budget();
    let hs = diff::changes_inside(&was, &hunks, &mut work);
    assert_eq!(diff::apply(&was, &hs), now, "row: the text");
    let (first, last) = (WAS.len(), was.len() - WAS.len());
    let in_first = hs.iter().filter(|h| h.start < first).count();
    let in_last = hs.iter().filter(|h| h.start >= last).count();
    println!(
        "SPENT {} of {} on {} bytes",
        work.spent(),
        diff::SAVE_WORK,
        was.len()
    );
    assert_eq!((in_first, in_last), (2, 1), "row: one limit, in order");
    let most = diff::SAVE_WORK + was.len() + now.len();
    assert!(work.spent() <= most, "row: the work: {}", work.spent());
}

/// An outside save that takes somebody's text reads few of the stored versions, whatever their
/// number: the bytes of version rows read by the save, its notes and its push to a subscriber,
/// over a doc of 1 MB with 10 versions and of 100 KB with 500, on both engines. The first save
/// after the doc loads makes the doc's first lookup, at most one pass over its versions (each row
/// read once: `live/heads.rs`), and at most three versions besides; each save after it reads the
/// index (in memory: `store/version_index.rs`), the newest version and the versions its lookups
/// answer: at most three versions, and none whole. It read every version whole at each of the
/// save's lookups. The index's entries are printed. `MPC_BETA_PLANT=index-skips-cut` (no entry
/// for a cut) reads them whole again at the second save, and fails here.
#[test]
fn an_outside_save_reads_few_versions_whatever_their_number() {
    let mut over = Vec::new();
    for &native in engines() {
        for (versions, size) in [(10usize, 1_000_000usize), (500, 100_000)] {
            let row = format!("row: native={native}: {versions} versions of {size} bytes");
            let line = "ann wrote this line of the document and it stays.\n";
            let was: String = line.repeat(size / line.len());
            let f = anns(native, &was);
            for k in 0..versions {
                f.edit(f.ann, 0, 0, "x");
                f.s.name_version(f.ann, &format!("v{k}"), None).unwrap();
            }
            let rx = f.s.subscribe(f.ann).unwrap();
            let mut seen = Vec::new();
            for (k, (from, to)) in [("stays", "goes"), ("stays", "went")]
                .into_iter()
                .enumerate()
            {
                let now = text(&f);
                crate::differential::take_version_reads();
                crate::differential::take_heads_read_whole();
                save(&f, &now.replacen(from, to, 1));
                let notes = f.s.take_notes(f.ann).unwrap();
                let r = crate::differential::take_version_reads();
                let passes = crate::differential::take_heads_read_whole();
                let pushed = rx.try_iter().count();
                assert!(
                    !notes.notes.is_empty() || pushed > 0,
                    "control: {row}: ann is told"
                );
                let calls: Vec<String> = r
                    .calls
                    .iter()
                    .map(|(at, b)| format!("{}:{} {b}", at.file(), at.line()))
                    .collect();
                println!(
                    "VREADS {row}, save {}: {} bytes in {} reads, {passes} passes {calls:?}",
                    k + 1,
                    r.bytes(),
                    calls.len()
                );
                assert!(
                    !r.calls.is_empty(),
                    "control: {row}: the save read its versions"
                );
                seen.push((r.bytes(), passes));
            }
            let (store, doc) = f.s.store_for_tests();
            let index = store.version_index_rows_for_tests(doc).len();
            println!("VINDEX {row}: the index holds {index} entries for {versions} versions");
            // a pass is at most every version's row (a version row is the text and its header)
            let each = store.version_infos(doc).unwrap();
            let all: u64 = each.iter().map(|v| v.bytes).sum();
            let each = each.iter().map(|v| v.bytes).max().unwrap_or(0);
            for (k, &(read, passes)) in seen.iter().enumerate() {
                let (most, whole) = match k {
                    0 => (all + 3 * each, 1),
                    _ => (3 * each, 0),
                };
                if read > most || passes > whole {
                    over.push(format!(
                        "{row}: save {}: {read} bytes read in {passes} passes",
                        k + 1
                    ));
                }
            }
        }
    }
    assert!(over.is_empty(), "row: {over:?}");
}

/// A save's merge decides by whole lines, and what it decided is the same with the second diff
/// and without: the same files, saved over the same docs, give the same text byte for byte, in
/// the merge and in a session on every engine, and the merged texts are the ones recorded before
/// the second diff was there (the digest). `MPC_BETA_PLANT=scraps-joined-for-the-merge` (its rule
/// for short pieces moved into the diff a merge is made from) fails at the digest.
#[test]
fn what_a_save_decides_is_the_same_with_the_second_diff_and_without() {
    const CASES: usize = 20_000;
    let (mut r, mut digest) = (Rng(41), 0xcbf2_9ce4_8422_2325_u64);
    let (mut finer, mut both, mut kept) = (0, 0, Vec::new());
    for n in 0..CASES {
        let base = draft(&mut r);
        let (file, live) = (revised(&mut r, &base), revised(&mut r, &base));
        let c = merge::merge3_keep_both(&base, &file, &live);
        for b in c.text.bytes().chain([0xff]) {
            digest = (digest ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        let inside = || diff::changes_inside(&live, &c.hunks, &mut diff::save_budget());
        let with = inside();
        let without = without_second_diff(inside);
        assert_eq!(diff::apply(&live, &with), c.text, "row: with, case {n}");
        assert_eq!(diff::apply(&live, &without), c.text, "row: without, {n}");
        finer += usize::from(with.len() > without.len());
        both += usize::from(file != base && live != base && file != live);
        // the ones a session plays, where both sides changed and the change is finer
        if kept.len() < 60 && with.len() > without.len() && live != base {
            kept.push((base, file, live, c.text));
        }
    }
    println!("SAVES cases={CASES} both_changed={both} finer={finer} digest={digest:#018x}");
    assert!(finer > 1_000, "row: the second diff is there: {finer}");
    assert!(both > 10_000 && kept.len() == 60, "control: {both}");
    assert_eq!(
        digest, DIGEST,
        "row: the merged texts are the recorded ones"
    );
    for &native in engines() {
        for (n, (base, file, live, want)) in kept.iter().enumerate() {
            let run = || {
                let f = anns(native, base);
                f.s.flush(f.ann).unwrap();
                f.s.replace_text(f.bea, ROOT, live).unwrap();
                std::fs::write(f.dir.join("ws").join("d.json"), file).unwrap();
                f.s.file_changed().unwrap();
                text(&f)
            };
            let (with, without) = (run(), without_second_diff(run));
            assert_eq!(with, without, "row: native={native}: case {n}");
            assert_eq!(&with, want, "row: native={native}: case {n}, the merge's");
        }
    }
}

/// The merged texts of the cases above, recorded with a save's change trimmed at its ends only.
const DIGEST: u64 = 0x1885_19d4_84de_70b9;

/// A Japanese paragraph, which has no blanks: a save that changes both its ends takes those
/// characters, and its middle stays ann's; also a clause of six characters between two changes, where
/// four are enough (each is a word), and three are written again.
#[test]
fn a_save_at_both_ends_of_a_japanese_paragraph_leaves_its_middle() {
    let long =
        "曜日に委員会は提案の全文を確認し、週末までに二つの変更を求めた上で、次の会議を来月に";
    // (the first characters changed, kept, the last changed), before and after
    for (middle, first, last, keeps) in [
        (long, ("月", "火"), ("開く", "行う"), true),
        ("は来週の月に", ("会議", "総会"), ("開く", "行う"), true),
        ("は来週", ("会議", "総会"), ("開く", "行う"), false),
    ] {
        let n = |t: &str| t.chars().count();
        let was = format!("{}{middle}{}。\n", first.0, last.0);
        let now = format!("{}{middle}{}。\n", first.1, last.1);
        let (a, k, b) = (n(first.1), n(middle), n(last.1));
        let want = match keeps {
            true => vec![('f', a), ('a', k), ('f', b), ('a', 2)],
            false => vec![('f', a + k + b), ('a', 2)],
        };
        for &native in engines() {
            let f = anns(native, &was);
            save(&f, &now);
            assert_eq!(f.whose(), want, "row: native={native}: {middle}");
            assert_eq!(text(&f), now, "row: native={native}: {middle}");
        }
    }
}

/// Paragraphs of the kit's own text, and its words.
const SAMPLE: &str = include_str!("save_author_sample.txt");

/// `s` with one word in `per` changed, taken out or put in (words of [`SAMPLE`]), and for each byte
/// of `s` whether the result holds it, put there from `s`.
fn touched(r: &mut Rng, s: &str, words: &[&str], per: usize) -> (String, Vec<bool>) {
    let mut held = vec![false; s.len()];
    let mut out = String::new();
    let some = |r: &mut Rng, out: &mut String| {
        for _ in 0..1 + r.below(3) {
            out.push_str(words[r.below(words.len())]);
            out.push(' ');
        }
    };
    for w in s.split_inclusive(char::is_whitespace) {
        let at = w.as_ptr() as usize - s.as_ptr() as usize;
        match r.below(per * 3) {
            0 => some(r, &mut out),
            1 => {}
            k => {
                if k == 2 {
                    some(r, &mut out);
                }
                held[at..at + w.len()].fill(true);
                out.push_str(w);
            }
        }
    }
    (out, held)
}

/// A save whose writer is known: the text before, the text saved, and what it held of the first.
type Save = (String, String, Vec<bool>);

/// Saves on three sets of text, by the set's name.
fn known_saves() -> Vec<(&'static str, Vec<Save>)> {
    let words: Vec<&str> = SAMPLE.split_whitespace().collect();
    let blocks: Vec<&str> = SAMPLE.split("\n\n").collect();
    let mut sets = Vec::new();
    for (set, per, n) in [
        ("a word in 12", 12, 1_200),
        ("a word in 4", 4, 1_200),
        ("twelve words", 0, 10_000),
    ] {
        let mut r = Rng(43);
        let one = |k: usize| {
            let was = match per {
                0 => draft(&mut r),
                _ => format!("{}\n", blocks[k % blocks.len()]),
            };
            let (now, held) = match per {
                0 => revised_from(&mut r, &was),
                _ => touched(&mut r, &was, &words, per),
            };
            (was, now, held)
        };
        sets.push((set, (0..n).map(one).collect()));
    }
    sets
}

/// The words of `t` that are in none of `others`.
fn new_words<'a>(t: &'a str, others: &[&str]) -> Vec<&'a str> {
    let known: std::collections::HashSet<&str> =
        others.iter().flat_map(|o| o.split_whitespace()).collect();
    t.split_whitespace()
        .filter(|w| !known.contains(w))
        .collect()
}

/// What becomes of an edit made on the text before a save and landing after it, at every word of
/// the text that the save's change touches: a word typed before it, after it and inside it, the word
/// replaced, and deleted, alone and with the blank after it, before it or both. None is called done and
/// gone; a word typed or replaced stands in the text
/// whole; and hardly a word appears that nobody typed, two joined or half a one, as a save cut
/// inside a word leaves them (`MPC_BETA_PLANT=save-cuts-inside-words`): at most 1 in 5,000 on the two
/// sets of the kit's own text; none of the deleted, since one that would join two words is asked about
/// (`MPC_BETA_PLANT=joined-words-unsaid` lets them through). The set of twelve words,
/// where everything repeats, is the worst case, printed and not judged.
#[test]
fn an_edit_that_meets_a_save_leaves_no_word_nobody_typed() {
    edits_meeting(|was, now| {
        let lines = diff::whole_line_hunks(was, now);
        diff::changes_inside(was, &lines, &mut diff::save_budget())
    });
}

/// The same for a text written whole (`write`, `write --base`, `sed`, a restore), by a person or
/// an agent, while somebody else types. Told to the character, as it was recorded, it left one in
/// three deletions with a word nobody typed (5,684 of 13,903, one word in 12 changed), and 1 of 15,398 to the word.
/// `MPC_BETA_PLANT=write-told-to-the-character` fails here.
#[test]
fn an_edit_that_meets_a_write_leaves_no_word_nobody_typed() {
    edits_meeting(|was, now| {
        let hunks = crate::text::lines::edit_hunks(was, now);
        diff::whole_words(was, now, &hunks)
    });
}

fn edits_meeting(changes: impl Fn(&str, &str) -> Vec<Hunk>) {
    let mut all = Vec::new();
    for (set, saves) in known_saves() {
        // per edit: met, refused, gone though called done, a word nobody typed
        let mut count = std::collections::BTreeMap::<&str, [usize; 4]>::new();
        let mut shown = 0;
        for (was, now, _) in &saves {
            let hs = changes(was, now);
            assert_eq!(&diff::apply(was, &hs), now, "row: {set}: the save's text");
            let since = [hs.clone()];
            let mut at = 0;
            for w in was.split_inclusive(char::is_whitespace) {
                let (s, e) = (at, at + w.trim_end().len());
                at += w.len();
                if s == e || !hs.iter().any(|h| h.start <= e && s <= h.end) {
                    continue;
                }
                let before = was[..s].trim_end_matches([' ', '\n']).len();
                let inside = s + w.chars().next().map_or(0, char::len_utf8);
                for (how, start, end, insert) in [
                    ("typed before", s, s, "Zq "),
                    ("typed after", e, e, " Zq"),
                    ("typed inside", inside, inside, "Zq"),
                    ("replaced", s, e, "Zq"),
                    ("deleted, the word", s, e, ""),
                    ("deleted, with the blank after", s, at, ""),
                    ("deleted, with the blank before", before, e, ""),
                    ("deleted, with both", before, at, ""),
                ] {
                    let ours = [Hunk {
                        start,
                        end,
                        insert: insert.into(),
                    }];
                    let n = count.entry(how).or_default();
                    n[0] += 1;
                    let asked = |landed: &[Hunk]| {
                        use super::rebase::{joins_words, text_back};
                        text_back(was, &ours, landed, &since).is_some()
                            || joins_words(was, &ours, landed, &since, now).is_some()
                    };
                    let landed = super::rebase::rebase_ours(&ours, &since).ok();
                    let Some(landed) = landed.filter(|l| !asked(l)) else {
                        n[1] += 1;
                        continue;
                    };
                    let after = diff::apply(now, &landed);
                    let typed = after.matches("Zq").count();
                    n[2] += usize::from(typed != usize::from(!insert.is_empty()));
                    let alone = diff::apply(was, &ours);
                    let new = new_words(&after, &[was, now, &alone, "Zq"]);
                    if !new.is_empty() {
                        n[3] += 1;
                        if shown < 6 {
                            shown += 1;
                            println!("NOBODY {set}: {how} at {w:?}: {new:?} in {after:?} of {was:?} and {now:?}");
                        }
                    }
                }
            }
        }
        for (how, n) in count {
            let [met, refused, gone, nobody] = n;
            println!(
                "EDITS {set}: {how}: met={met} refused={refused} gone={gone} nobody_typed={nobody}"
            );
            all.push((set, how, n));
        }
    }
    for (set, how, [met, _, gone, nobody]) in all {
        assert_eq!(gone, 0, "row: {set}: {how}: called done and gone, or twice");
        let few = set == "twelve words" || nobody * 5_000 <= met;
        assert!(few, "row: {set}: {how}: {nobody} of {met} nobody typed");
        assert!(met > 2_000, "control: {set}: {how}: {met}");
    }
}

/// Paragraphs of [`SAMPLE`] written again with their line breaks moved and nothing else: (before, as
/// another program wraps them).
fn reflowed() -> Vec<(String, String)> {
    let wrap = |t: &str, wide: usize| {
        let (mut out, mut line) = (String::new(), 0);
        for w in t.split_whitespace() {
            let n = w.chars().count();
            if line > 0 && line + 1 + n > wide {
                out.push('\n');
                line = 0;
            } else if line > 0 {
                out.push(' ');
                line += 1;
            }
            out.push_str(w);
            line += n;
        }
        out + "\n"
    };
    let long = SAMPLE.split("\n\n").filter(|p| p.len() > 400);
    long.map(|p| (wrap(p, 96), wrap(p, 72))).collect()
}

/// Another program moves the line breaks of ann's paragraph and nothing else: it takes the word
/// before each break it took out and before each it put in, at most two a line, and the rest is
/// still hers.
#[test]
fn a_reflow_takes_the_words_beside_its_line_breaks() {
    let all = reflowed();
    assert!(all.len() > 20, "control: {}", all.len());
    let (mut words, mut breaks, mut taken) = (0, 0, 0);
    for (was, now) in &all {
        let lines = diff::whole_line_hunks(was, now);
        let hs = diff::changes_inside(was, &lines, &mut diff::save_budget());
        assert_eq!(&diff::apply(was, &hs), now, "row: the text");
        words += was.split_whitespace().count();
        breaks += was.lines().count() + now.lines().count() - 2;
        taken += hs
            .iter()
            .map(|h| h.insert.split_whitespace().count())
            .sum::<usize>();
    }
    println!("REFLOW words={words} breaks_moved={breaks} words_taken={taken}");
    assert!(taken <= breaks, "row: {taken} words for {breaks} breaks");
    let (was, now) = &all[0];
    for &native in engines() {
        let f = anns(native, was);
        save(&f, now);
        let (mut at, mut whose) = (now.chars(), Vec::new());
        for (who, n) in f.whose() {
            let part: String = at.by_ref().take(n).collect();
            if who == 'f' {
                whose.push(part);
            }
        }
        println!("REFLOW native={native}: the file's: {whose:?} of {now:?}");
        let files: usize = whose.iter().map(|p| p.split_whitespace().count()).sum();
        let most = was.lines().count() + now.lines().count() - 2;
        assert!(
            // and now and then a short piece between two of them
            files * 4 <= most * 5,
            "row: native={native}: {files} of at most {most}"
        );
    }
}

/// A word deleted while a save lands, on the text before it: where the save wrote that word again
/// as part of what it changed (a piece too short to keep, a line too long to look inside), the
/// person is told, as a conflict with the region, and nothing is applied. It isn't called done with
/// the word back in the text. A word the save replaced is gone, and its deletion is done. For a
/// person and for an agent. `MPC_BETA_PLANT=text-back-unsaid` fails at the first.
#[test]
fn a_deletion_a_save_wrote_back_is_said() {
    let long = "word after word of it ".repeat(3_200);
    let long = |a: &str, b: &str| format!("{a} {long}the whole of {long}{b}\n");
    let line = |t: &str| format!("{t}\n");
    let cases = [
        (
            "a short piece",
            line("Monday of the Friday"),
            line("Tuesday of the Sunday"),
            "the ",
            Err("MPC-E111"),
        ),
        (
            "a short word alone",
            line("Monday of Friday"),
            line("Tuesday of Sunday"),
            "of ",
            Err("MPC-E111"),
        ),
        (
            "a line over 64 KiB",
            long("Monday", "Friday"),
            long("Tuesday", "Sunday"),
            "whole ",
            Err("MPC-E111"),
        ),
        (
            "a word it replaced",
            line("Monday of the Friday"),
            line("Tuesday of the Sunday"),
            "Monday",
            Ok(()),
        ),
    ];
    for &native in engines() {
        for (how, was, now, word, want) in &cases {
            for agent in [false, true] {
                let f = anns(native, was);
                f.s.flush(f.ann).unwrap();
                let who = match agent {
                    true => bot(&f),
                    false => f.ann,
                };
                let base = f.s.read(who).unwrap().version;
                save(&f, now);
                let at = was.find(word).unwrap();
                let h = Hunk {
                    start: at,
                    end: at + word.len(),
                    insert: String::new(),
                };
                let opts = EditOptions::new();
                let got = f.s.edit_at_base(who, ROOT, base, vec![h], &opts);
                let got = got.map(|_| ()).map_err(|e| e.id());
                let row = format!("row: native={native}: {how}, an agent's: {agent}");
                assert_eq!(got, *want, "{row}");
                assert_eq!(&text(&f), now, "{row}: the save's text");
            }
        }
    }
}

/// An agent's `write --base` on the text before a save: it merges by whole lines, so on a line the
/// save changed it is a conflict and changes nothing, whatever it did there, a deletion too.
#[test]
fn an_agents_write_on_the_text_before_a_save_is_a_conflict_there() {
    for &native in engines() {
        for mine in [WAS.replace("whole ", ""), WAS.replace("whole", "entire")] {
            let f = anns(native, WAS);
            f.s.flush(f.ann).unwrap();
            let who = bot(&f);
            let base = f.s.read(who).unwrap().version;
            save(&f, NOW);
            let got = f.s.write_base(who, ROOT, base, &mine).unwrap();
            let refused = matches!(got, WriteOutcome::Conflicts(_));
            assert!(refused, "row: native={native}: {got:?}");
            assert_eq!(text(&f), NOW, "row: native={native}");
        }
    }
}

/// A person back after a lost connection sends the edit again as it was, on the text it was made
/// on, with other people's changes before the save and after it: a deletion in the words the save
/// left lands, one the save wrote back is said, and the words of that refusal name the save.
#[test]
fn an_edit_sent_again_after_a_reconnect_is_held_to_the_same_rule() {
    let was = "Top line.\nMonday the committee reviewed the whole plan of the Friday\nEnd.\n";
    let now = "Top line.\nTuesday the committee reviewed the whole plans of the Sunday\nEnd.\n";
    for &native in engines() {
        for (word, lands) in [("whole ", true), ("of ", false)] {
            let f = anns(native, was);
            f.s.flush(f.ann).unwrap();
            let base = f.s.read(f.ann).unwrap().version;
            f.edit(f.bea, 0, 0, "First. ");
            save(&f, &format!("First. {now}"));
            f.edit(f.bea, 0, 5, "1st");
            f.edit(f.bea, 4, 4, " ");
            let before = text(&f);
            let at = was.find(word).unwrap();
            let h = Hunk {
                start: at,
                end: at + word.len(),
                insert: String::new(),
            };
            let got =
                f.s.edit_at_base(f.ann, ROOT, base, vec![h], &EditOptions::new());
            let row = format!("row: native={native}: {word:?}");
            if lands {
                assert!(got.is_ok(), "{row}: {got:?}");
                assert_eq!(text(&f), before.replacen(word, "", 1), "{row}");
            } else {
                let e = got.expect_err(&row);
                assert_eq!(e.id(), "MPC-E111", "{row}");
                let said = e.message();
                println!("REFUSED {said}");
                let by = said.contains("written back by a save of the file by another program");
                assert!(by && said.contains("delete it again"), "{row}: {said}");
                // what a client tells this refusal by
                assert!(
                    e.to_json().contains("deleted_text_back"),
                    "{row}: the reason"
                );
                assert_eq!(text(&f), before, "{row}");
            }
        }
    }
}

/// Where a deletion on its way and what others did meet, answer by answer: "done" only when it is.
/// Two people delete a word and a save made from an older text writes it back; one of two equal
/// words is deleted and the save has one; a word is replaced while the save writes it again; its
/// paragraph is moved (a known limit: the word lives on in the new place, and the deletion is done).
#[test]
fn done_is_only_said_of_what_is_done() {
    for &native in engines() {
        let at_base = |f: &Fx, base: Seq, was: &str, word: &str, insert: &str, nth: usize| {
            let at = was.match_indices(word).nth(nth).unwrap().0;
            let h = Hunk {
                start: at,
                end: at + word.len(),
                insert: insert.into(),
            };
            let got =
                f.s.edit_at_base(f.ann, ROOT, base, vec![h], &EditOptions::new());
            got.map(|_| ()).map_err(|e| e.id())
        };
        // two delete it, a save from an older text writes it back
        let f = anns(native, WAS);
        f.s.flush(f.ann).unwrap();
        let base = f.s.read(f.ann).unwrap().version;
        let at = WAS.find("whole ").unwrap();
        f.edit(f.bea, at, at + 6, "");
        save(&f, NOW);
        assert_eq!(text(&f), NOW, "control: the save wrote it back");
        let got = at_base(&f, base, WAS, "whole ", "", 0);
        assert_eq!(
            got,
            Err("MPC-E111"),
            "row: native={native}: written back by a third"
        );
        assert_eq!(
            text(&f),
            NOW,
            "row: native={native}: written back by a third"
        );
        // one of two equal words: the save took the one she deletes, and the other stays; or each
        // took another; and where the save wrote one of them again in that very place, she is asked
        let line = |t: &str| format!("Top line.\n{t}\nLast line.\n");
        for (was, now, nth, want, after) in [
            (
                "A very very good day",
                "One very good night",
                0,
                Ok(()),
                "One very good night",
            ),
            (
                "A very very good day",
                "One very good night",
                1,
                Ok(()),
                "One good night",
            ),
            (
                "A so so day",
                "One so night",
                0,
                Err("MPC-E111"),
                "One so night",
            ),
        ] {
            let f = anns(native, &line(was));
            f.s.flush(f.ann).unwrap();
            let base = f.s.read(f.ann).unwrap().version;
            save(&f, &line(now));
            let word = if was.contains("very") { "very " } else { "so " };
            let got = at_base(&f, base, &line(was), word, "", nth);
            assert_eq!(
                got, want,
                "row: native={native}: one of two: {was:?}, {nth}"
            );
            assert_eq!(
                text(&f),
                line(after),
                "row: native={native}: {was:?}, {nth}"
            );
        }
        // a replacement is refused whole
        let (was, now) = (line("Monday a cat Friday"), line("Tuesday a cat Sunday"));
        let f = anns(native, &was);
        f.s.flush(f.ann).unwrap();
        let base = f.s.read(f.ann).unwrap().version;
        save(&f, &now);
        let got = at_base(&f, base, &was, "cat", "dog", 0);
        assert_eq!(got, Err("MPC-E111"), "row: native={native}: a replacement");
        assert_eq!(text(&f), now, "row: native={native}: a replacement");
        // a moved paragraph
        let was = format!("{WAS}Middle line.\n");
        let now = "Top line.\nLast line.\nMiddle line.\n\
            Monday the committee reviewed the whole proposal and asked for two changes before Friday.\n";
        let f = anns(native, &was);
        f.s.flush(f.ann).unwrap();
        let base = f.s.read(f.ann).unwrap().version;
        save(&f, now);
        let got = at_base(&f, base, &was, "whole ", "", 0);
        assert_eq!(got, Ok(()), "row: native={native}: a moved paragraph");
        assert_eq!(text(&f), now, "row: native={native}: a moved paragraph");
    }
}

/// A deletion sent again because its answer was lost is done, and changes nothing more: also when
/// the person undid it since, or someone typed the word again. That is decided by the change
/// itself, before any text is compared: `MPC_BETA_PLANT=resent-deletion-compared` (compared like
/// any other) refuses it here.
#[test]
fn a_deletion_sent_again_is_done() {
    let at = WAS.find("whole ").unwrap();
    for &native in engines() {
        for how in ["undone", "typed again", "nothing since"] {
            let f = anns(native, WAS);
            let base = f.s.read(f.ann).unwrap().version;
            let send = || {
                let h = Hunk {
                    start: at,
                    end: at + 6,
                    insert: String::new(),
                };
                f.s.edit_at_base(f.ann, ROOT, base, vec![h], &EditOptions::new())
            };
            f.edit(f.bea, 0, 0, "1. ");
            assert_eq!(send().unwrap().hunks.len(), 1, "control: it landed");
            match how {
                "undone" => drop(f.s.undo(f.ann, 1).unwrap()),
                "typed again" => f.edit(f.bea, at + 3, at + 3, "whole "),
                _ => {}
            }
            let before = text(&f);
            assert_eq!(before.contains("whole "), how != "nothing since", "control");
            let got = send().map(|a| a.hunks.len()).map_err(|e| e.id());
            assert_eq!(got, Ok(0), "row: native={native}: {how}");
            assert_eq!(text(&f), before, "row: native={native}: {how}");
        }
    }
}

/// How often the answer to a deletion on its way is wrong, over saves whose writer is known, of every
/// word of the text. Done although the save wrote the word again and it stands there (one of several
/// equal words aside, where the text has one fewer): at most 1 in a thousand. A conflict although the
/// writer took that word out: at most 10 in a thousand. On the two sets of the kit's own text; the
/// set of twelve words, where everything repeats, is the worst case, printed and not judged.
/// `MPC_BETA_PLANT=text-back-unsaid` (no such conflict) fails here.
#[test]
fn a_deletion_is_answered_by_what_the_save_did() {
    let mut all = Vec::new();
    for (set, saves) in known_saves() {
        // deleted, met a change, refused, wrongly done, wrongly refused
        let mut n = [0usize; 5];
        let mut shown = [0; 2];
        for (was, now, held) in &saves {
            let lines = diff::whole_line_hunks(was, now);
            let hs = diff::changes_inside(was, &lines, &mut diff::save_budget());
            let since = [hs.clone()];
            let mut at = 0;
            for w in was.split_inclusive(char::is_whitespace) {
                let (s, e) = (at, at + w.trim_end().len());
                at += w.len();
                if s == e {
                    continue;
                }
                n[0] += 1;
                if !hs.iter().any(|h| h.start < e && s < h.end) {
                    continue;
                }
                n[1] += 1;
                let gone = [Hunk {
                    start: s,
                    end: at,
                    insert: String::new(),
                }];
                let refused = super::rebase::brought_back(was, &gone, &since).is_some();
                n[2] += usize::from(refused);
                let many = |t: &str| t.split_whitespace().filter(|x| *x == w.trim()).count();
                let wrong = match (held[s], refused) {
                    (true, false) if many(now) >= many(was) => 3,
                    (false, true) => 4,
                    _ => continue,
                };
                n[wrong] += 1;
                if shown[wrong - 3] < 5 {
                    shown[wrong - 3] += 1;
                    let how = ["DONE", "REFUSED"][wrong - 3];
                    println!("WRONGLY {how} {set}: {w:?} at {s}: {was:?} -> {now:?}");
                }
            }
        }
        let [words, met, refused, done, conflict] = n;
        println!(
            "ANSWERS {set}: words={words} met={met} refused={refused} \
             wrongly_done={done} wrongly_refused={conflict}"
        );
        all.push((set, n));
    }
    for (set, [words, met, refused, done, conflict]) in all {
        assert!(met > 2_000, "control: {set}: {met}");
        if set != "twelve words" {
            assert!(
                done * 1_000 <= words,
                "row: {set}: wrongly done: {done} of {words}"
            );
            let few = conflict * 100 <= words;
            assert!(few, "row: {set}: wrongly refused: {conflict} of {words}");
            assert!(
                refused > 100,
                "row: {set}: text written back is said: {refused}"
            );
        }
    }
}

/// The same in Chinese and Japanese, where a word is a character: deleted characters that stand side
/// by side in the text the save wrote in their place are said, and others are done.
#[test]
fn a_deletion_in_a_japanese_paragraph_is_answered_the_same_way() {
    let line = ("月曜全文を確認。\n", "火曜全文も承認。\n");
    // the same characters on two lines
    let two = ("月曜\n全文を確認。\n", "火曜\n全文も承認。\n");
    for &native in engines() {
        for ((was, now), del, want) in [
            (line, "全文", Err("MPC-E111")),
            (line, "月", Ok(())),
            (line, "確", Ok(())),
            (two, "曜\n全", Err("MPC-E111")),
        ] {
            let f = anns(native, was);
            f.s.flush(f.ann).unwrap();
            let base = f.s.read(f.ann).unwrap().version;
            save(&f, now);
            let at = was.find(del).unwrap();
            let h = Hunk {
                start: at,
                end: at + del.len(),
                insert: String::new(),
            };
            let got =
                f.s.edit_at_base(f.ann, ROOT, base, vec![h], &EditOptions::new());
            let got = got.map(|_| ()).map_err(|e| e.id());
            assert_eq!(got, want, "row: native={native}: {del}");
            assert_eq!(text(&f), now, "row: native={native}: {del}");
        }
    }
}

/// A paragraph another program only wraps differently doesn't turn every backspace into a question:
/// of the deletions on their way over it, a word or a blank beside a break it moved is asked about,
/// and everything else lands. Deleted blanks and line breaks are counted apart.
#[test]
fn a_reflow_asks_about_few_deletions() {
    // per kind: deleted, refused
    let mut count = std::collections::BTreeMap::<&str, [usize; 2]>::new();
    for (was, now) in reflowed() {
        let lines = diff::whole_line_hunks(&was, &now);
        let hs = diff::changes_inside(&was, &lines, &mut diff::save_budget());
        let since = [hs];
        let mut at = 0;
        for w in was.split_inclusive(char::is_whitespace) {
            let (s, e) = (at, at + w.trim_end().len());
            at += w.len();
            let blank = match w.ends_with('\n') {
                true => "line break",
                false => "space",
            };
            for (kind, s, e) in [("word", s, at), (blank, e, at)] {
                let gone = [Hunk {
                    start: s,
                    end: e,
                    insert: String::new(),
                }];
                let n = count.entry(kind).or_default();
                n[0] += 1;
                n[1] += usize::from(super::rebase::brought_back(&was, &gone, &since).is_some());
            }
        }
    }
    for (kind, [deleted, refused]) in &count {
        println!("REFLOW {kind}: deleted={deleted} refused={refused}");
    }
    let [words, refused] = count["word"];
    assert!(refused * 4 <= words, "row: words: {refused} of {words}");
    let [blanks, refused] = count["space"];
    assert!(refused * 10 <= blanks, "row: blanks: {refused} of {blanks}");
}

/// A deleted blank goes with the word before it: it is asked about when the save wrote that word
/// again, and done with one it replaced. How often that is a question, of all the blanks in the text:
/// at most 20 in a thousand with one word in 12 changed. The answer is wrong when the writer kept
/// that blank and it is called done (at most 1 in a thousand), or took it and it is asked about.
#[test]
fn a_deleted_blank_goes_with_the_word_before_it() {
    let words: Vec<&str> = SAMPLE.split_whitespace().collect();
    let mut all = Vec::new();
    for per in [30, 12, 4] {
        let mut r = Rng(47);
        // deleted, met a change, refused, wrongly done, wrongly refused
        let mut n = [0usize; 5];
        for p in SAMPLE.split("\n\n").cycle().take(800) {
            let was = format!("{p}\n");
            let (now, held) = touched(&mut r, &was, &words, per);
            let lines = diff::whole_line_hunks(&was, &now);
            let hs = diff::changes_inside(&was, &lines, &mut diff::save_budget());
            let since = [hs.clone()];
            let mut at = 0;
            for w in was.split_inclusive(char::is_whitespace) {
                let (s, e) = (at + w.trim_end().len(), at + w.len());
                let word = at < s;
                at = e;
                if !word {
                    continue;
                }
                n[0] += 1;
                if !hs.iter().any(|h| h.start < e && s < h.end) {
                    continue;
                }
                n[1] += 1;
                let gone = [Hunk {
                    start: s,
                    end: e,
                    insert: String::new(),
                }];
                let refused = super::rebase::brought_back(&was, &gone, &since).is_some();
                n[2] += usize::from(refused);
                n[3] += usize::from(held[s] && !refused);
                n[4] += usize::from(!held[s] && refused);
            }
        }
        let [blanks, met, refused, done, conflict] = n;
        println!(
            "BLANKS a word in {per}: deleted={blanks} met={met} refused={refused} \
             wrongly_done={done} wrongly_refused={conflict}"
        );
        all.push((per, n));
    }
    for (per, [blanks, met, refused, done, conflict]) in all {
        assert!(met > 500, "control: {per}: {met}");
        let few = done * 1_000 <= blanks;
        assert!(few, "row: {per}: wrongly done: {done} of {blanks}");
        let few = conflict * 100 <= blanks;
        assert!(few, "row: {per}: wrongly refused: {conflict} of {blanks}");
        let few = per < 12 || refused * 50 <= blanks;
        assert!(few, "row: {per}: asked about: {refused} of {blanks}");
    }
}

/// The limit of a word holds for a text written whole and for a save, as it does for typing: in a
/// file without blanks one changed character is the writer's and nothing else. In minified JSON a
/// changed value is (a name changed in the middle is taken as the word it is); in base64, where the
/// whole line is one name, the character itself, also near its ends. For an agent's `sed` and `write
/// --base` and another program's save; under the size where a block is compared word by word and at
/// 1 MB, whose work stays in step with the text. `MPC_BETA_PLANT=long-word-taken-whole` (the limit
/// left out of the word by word comparison) fails at the small base64.
#[test]
fn one_character_of_a_line_without_blanks_is_one_character() {
    use crate::differential::take_text_work;
    let json = |n: usize| "{\"k\":1},".repeat(n / 8);
    let base64 = |n: usize| {
        let mut r = Rng(71);
        let set = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        (0..n).map(|_| set[r.below(62)] as char).collect::<String>()
    };
    for (what, line, at) in [
        ("JSON, 40 KB", json(40_000), 20_005),
        ("JSON, 1 MB", json(1_000_000), 500_005),
        ("base64, 40 KB", base64(40_000), 20_005),
        ("base64, 40 KB, near its start", base64(40_000), 5),
        ("base64, 40 KB, near its end", base64(40_000), 39_990),
        ("base64, 1 MB", base64(1_000_000), 500_005),
    ] {
        let was = format!("{line}\n");
        let mut now = was.clone();
        now.replace_range(at..at + 1, if what.starts_with("JSON") { "2" } else { "-" });
        for &native in engines() {
            for how in ["sed", "write --base", "save"] {
                let f = anns(native, &was);
                f.s.flush(f.ann).unwrap();
                let who = bot(&f);
                let base = f.s.read(who).unwrap().version;
                take_text_work();
                match how {
                    "sed" => {
                        let to = |_: &str| Ok::<_, ()>(now.clone());
                        drop(f.s.edit_with(who, ROOT, to).unwrap());
                    }
                    "write --base" => drop(f.s.write_base(who, ROOT, base, &now).unwrap()),
                    _ => save(&f, &now),
                }
                let work = take_text_work();
                let times = (work.walked + work.copied) / was.len() as u64;
                println!("ONE LINE {what}, native={native}, {how}: {times} times the text");
                let row = format!("row: native={native}: {what}: {how}");
                let whose: Vec<usize> = f.whose().iter().map(|w| w.1).collect();
                assert_eq!(whose, [at, 1, was.len() - at - 1], "{row}: whose");
                assert_eq!(text(&f), now, "{row}: the text");
                assert!(times <= 40, "{row}: the work: {times} times the text");
            }
        }
    }
}

/// Somebody deletes a word, with the blank after it, before it or both, while a save changes that
/// word. What would be left to delete is a blank alone, and the save's word would stand joined to the
/// one beside it: that is asked, and nothing is applied. Joining two words on purpose is done, also
/// while somebody types in one of them. The same with a tab and a line break, at the start and the end
/// of a line. `MPC_BETA_PLANT=joined-words-unsaid` fails at the first one asked about.
#[test]
fn what_is_left_of_a_deletion_never_joins_two_words() {
    let asked = None;
    for &native in engines() {
        for (was, now, del, want) in [
            (
                "one two three\n",
                "one TWO three\n",
                "two",
                Some("one TWO three\n"),
            ),
            (
                "one two three\n",
                "one TWO three\n",
                "two ",
                Some("one TWO three\n"),
            ),
            ("one two three\n", "one TWO three\n", " two", asked),
            ("one two three\n", "one TWO three\n", " two ", asked),
            ("one\ttwo three\n", "one\tTWO three\n", "\ttwo", asked),
            (
                "one two\tthree\n",
                "one TWO\tthree\n",
                "two\t",
                Some("one TWO\tthree\n"),
            ),
            // at the start of a line, and at the end of one
            (
                "one\ntwo three\n",
                "one\nTWO three\n",
                "two ",
                Some("one\nTWO three\n"),
            ),
            ("one\ntwo three\n", "one\nTWO three\n", "\ntwo", asked),
            ("one two\nthree\n", "one TWO\nthree\n", " two", asked),
            ("one two\nthree\n", "one TWO\nthree\n", "two\n", asked),
            (
                "one two\n\nthree\n",
                "one TWO\n\nthree\n",
                "two\n",
                Some("one TWO\nthree\n"),
            ),
            // each took one of the two blanks around the word
            ("one two three\n", "one three\n", " two", asked),
            // a blank alone, on purpose: the two words that stood there, or another one now
            (
                "a note book here\n",
                "a note book there\n",
                " book",
                Some("a note there\n"),
            ),
            (
                "a note book here\n",
                "A note book here\n",
                "te bo",
                Some("A nook here\n"),
            ),
            ("a note book here\n", "a note pan here\n", "e b", asked),
        ] {
            let row = format!("row: native={native}: {del:?} of {was:?}, saved {now:?}");
            let f = anns(native, was);
            f.s.flush(f.ann).unwrap();
            let base = f.s.read(f.ann).unwrap().version;
            save(&f, now);
            let got = deleted(&f, base, was, del);
            let why = got
                .as_ref()
                .err()
                .map(|e| e.contains("would join two words"));
            assert_eq!(why, want.is_none().then_some(true), "{row}: {got:?}");
            assert_eq!(text(&f), want.unwrap_or(now), "{row}: the text");
        }
        // bea types into one of the two words ann joins, or takes a part of it
        let was = "a note book here\n";
        for (start, end, insert, want) in [
            (6, 6, "s", "a notesbook here\n"),
            (7, 7, "e", "a noteebook here\n"),
            (7, 9, "", "a noteok here\n"),
            (0, 1, "the", "the notebook here\n"),
        ] {
            let f = anns(native, was);
            let base = f.s.read(f.ann).unwrap().version;
            f.edit(f.bea, start, end, insert);
            let at = was.find(" book").unwrap();
            let gone = Hunk {
                start: at,
                end: at + 1,
                insert: String::new(),
            };
            let opts = EditOptions::new();
            let got = f.s.edit_at_base(f.ann, ROOT, base, vec![gone], &opts);
            let row = format!("row: native={native}: {start}..{end} {insert:?}");
            assert!(
                got.is_ok(),
                "{row}: on purpose: {:?}",
                got.map_err(|e| e.plain())
            );
            assert_eq!(text(&f), want, "{row}");
        }
    }
}

/// Ann deletes the first `del` of `was`, the text at `base`: what she is told.
fn deleted(f: &Fx, base: Seq, was: &str, del: &str) -> std::result::Result<(), String> {
    let at = was.find(del).expect("control: it is there");
    let gone = Hunk {
        start: at,
        end: at + del.len(),
        insert: String::new(),
    };
    let opts = EditOptions::new();
    let got = f.s.edit_at_base(f.ann, ROOT, base, vec![gone], &opts);
    got.map(drop).map_err(|e| e.plain())
}

/// A text written whole is told to others by the words it changed, and whose its characters are is
/// decided as before, to the character: `write`, `write --base`, an edit given as a text (`sed`) and
/// a restore. So ann's deletion of a word, on its way while bea changed that word, takes nothing of
/// bea's and leaves nothing of it. A verb that names its place is told to the character.
/// `MPC_BETA_PLANT=write-told-to-the-character` fails.
#[test]
fn a_text_written_whole_is_told_by_the_words_it_changed() {
    let at = WAS.find("Friday.").unwrap();
    let told = [(10, 17, "Tuesday "), (at, at + 7, "Sunday.")];
    let exact = |x: &Hunk| (x.start, x.end, x.insert.clone());
    for &native in engines() {
        for how in ["write", "write --base", "as a text", "restore", "named"] {
            let f = anns(native, if how == "restore" { NOW } else { WAS });
            let v = f.s.name_version(f.ann, "v", None).unwrap();
            if how == "restore" {
                // ann's paragraph over the version bea restores
                f.edit(f.ann, 0, NOW.len(), WAS);
            }
            let base = f.s.read(f.ann).unwrap().version;
            match how {
                "write" => drop(f.s.replace_text(f.bea, ROOT, NOW).unwrap()),
                "write --base" => drop(f.s.write_base(f.bea, ROOT, base, NOW).unwrap()),
                "restore" => drop(f.s.restore(f.bea, v).unwrap()),
                "named" => f.edit(f.bea, 10, 13, "Tues"),
                _ => {
                    let to = |_: &str| Ok::<_, ()>(NOW.to_owned());
                    drop(f.s.edit_with(f.bea, ROOT, to).unwrap())
                }
            }
            let row = format!("row: native={native}: {how}");
            let events = f.s.events_since(f.ann, base).unwrap();
            let got: Vec<_> = events.iter().flat_map(|e| &e.hunks).map(exact).collect();
            if how == "named" {
                assert_eq!(got, [(10, 13, "Tues".to_owned())], "{row}: told");
                continue;
            }
            assert_eq!(
                got,
                told.map(|(s, e, t)| (s, e, t.to_owned())),
                "{row}: told"
            );
            let want = [('a', 10), ('b', 7), ('a', KEPT.len()), ('b', 7), ('a', 12)];
            assert_eq!(f.whose(), want, "{row}: whose");
            let gone = Hunk {
                start: 10,
                end: 17,
                insert: String::new(),
            };
            let opts = EditOptions::new();
            f.s.edit_at_base(f.ann, ROOT, base, vec![gone], &opts)
                .unwrap();
            assert_eq!(
                text(&f),
                NOW,
                "{row}: the word she deleted is gone, bea's stays"
            );
        }
    }
}

/// `to` written over ann's text by bea in one of the ways a text is written whole, or by a save.
fn write_whole(f: &Fx, how: &str, base: Seq, to: &str) {
    match how {
        "write" => drop(f.s.replace_text(f.bea, ROOT, to).unwrap()),
        "write --base" => drop(f.s.write_base(f.bea, ROOT, base, to).unwrap()),
        "save" => save(f, to),
        _ => {
            let to = |_: &str| Ok::<_, ()>(to.to_owned());
            drop(f.s.edit_with(f.bea, ROOT, to).unwrap())
        }
    }
}

/// What a tab shows that had the text `was` at `base` and comes back now: the changes since put on
/// it, as the client library does. `None`: it is told to load the doc again.
fn comes_back(f: &Fx, base: Seq, was: &str) -> Option<String> {
    let events = f.s.events_since(f.ann, base);
    if let Err(e) = &events {
        assert!(e.plain().contains("MPC-E112"), "control: {}", e.plain());
    }
    Some(
        events
            .ok()?
            .iter()
            .fold(was.to_owned(), |t, e| diff::apply(&t, &e.hunks)),
    )
}

/// A text written whole is told by its words, which reach past the pieces its record keeps. A purge
/// of something else in the doc leaves what is told whole: a tab that was away has the doc's text
/// when it comes back, and an edit made before the write is done whole or refused.
/// `MPC_BETA_PLANT=told-words-blanked` (a told row the purge can't keep loses its text and stays)
/// fails.
#[test]
fn a_purge_of_something_else_leaves_a_written_text_told() {
    const OTHER: &str = "a line nobody needs to keep\n";
    for &native in engines() {
        for how in ["write", "write --base", "as a text", "restore", "save"] {
            let row = format!("row: native={native}: {how}");
            let f = anns(native, if how == "restore" { NOW } else { WAS });
            let v = f.s.name_version(f.ann, "v", None).unwrap();
            if how == "restore" {
                f.edit(f.ann, 0, NOW.len(), WAS);
            }
            f.edit(f.ann, 0, 0, OTHER);
            f.edit(f.ann, 0, OTHER.len(), "");
            let base = f.s.read(f.ann).unwrap().version;
            match how {
                "restore" => drop(f.s.restore(f.bea, v).unwrap()),
                _ => write_whole(&f, how, base, NOW),
            }
            let told = |f: &Fx| {
                let events = f.s.events_since(f.ann, base).unwrap();
                diff::apply(WAS, &events[0].hunks)
            };
            assert_eq!(told(&f), NOW, "{row}: before the purge");
            let (store, doc) = f.s.store_for_tests();
            let row_of = || store.authored_hunks(doc, base + 1).unwrap();
            let before = row_of();
            let other = PurgeRequest::new(PurgeScope::Text(OTHER.trim().to_owned()));
            f.s.purge(f.ann, other).unwrap();
            let after = row_of();
            assert!(
                after.is_none() || after == before,
                "{row}: the told row is whole or gone: {after:?}"
            );
            let back = comes_back(&f, base, WAS);
            assert_eq!(back.as_deref(), Some(NOW), "{row}: the tab that came back");
            let gone = Hunk {
                start: 10,
                end: 17,
                insert: String::new(),
            };
            let opts = EditOptions::new();
            // the record tells the letters: taking the word then is asked about, not done by half
            if let Err(e) = f.s.edit_at_base(f.ann, ROOT, base, vec![gone], &opts) {
                assert_eq!(e.id(), "MPC-E111", "{row}: {}", e.plain());
            }
            assert_eq!(text(&f), NOW, "{row}: an edit from before");
        }
    }
}

/// The same where the purge takes the written word: nothing of it is told, or in the row of what was
/// told, or in the store's file, and the tab is told to load the doc again or ends with its text.
/// Also where the word is only whole in what was told: the record has the one letter bea changed.
#[test]
fn a_purge_of_a_written_word_takes_it_from_what_is_told() {
    const WORD: &str = "hunter2-and-more";
    let with = |w: &str| WAS.replace("Friday", w);
    for &native in engines() {
        for how in ["write", "write --base", "as a text", "save"] {
            for part in [false, true] {
                let row = format!("row: native={native}: {how}, one letter of it: {part}");
                let f = anns(native, WAS);
                let mut was = WAS.to_owned();
                if part {
                    // the word but for its last letter, bea's own
                    was = with("hunter2-and-morX");
                    f.s.replace_text(f.bea, ROOT, &was).unwrap();
                }
                let base = f.s.read(f.ann).unwrap().version;
                write_whole(&f, how, base, &with(WORD));
                let seq = f.s.read(f.ann).unwrap().version;
                let held = |f: &Fx| {
                    let (store, doc) = f.s.store_for_tests();
                    let row = store.authored_hunks(doc, seq).unwrap();
                    let row = row.iter().flatten().flat_map(|(_, h)| h);
                    let row = row.filter(|h| h.insert.contains(&WORD[..8])).count();
                    (row, store.scan_for(&[WORD.as_bytes()]).unwrap().len())
                };
                assert!(held(&f).1 > 0, "control: the store holds it");
                let mut purge = PurgeRequest::new(PurgeScope::Text(WORD.to_owned()));
                purge = purge.and_remove();
                f.s.purge(f.ann, purge).unwrap();
                assert_eq!(held(&f), (0, 0), "{row}: told, and in the store's file");
                for from in [base, seq] {
                    let events = f.s.events_since(f.ann, from).unwrap_or_default();
                    let all = events.iter().flat_map(|e| &e.hunks);
                    let left = all.filter(|h| h.insert.contains(&WORD[..8])).count();
                    assert_eq!(left, 0, "{row}: in the changes since");
                }
                if let Some(back) = comes_back(&f, base, &was) {
                    assert_eq!(back, text(&f), "{row}: the tab that came back");
                }
            }
        }
    }
}

/// A purge by an earlier kit blanked such a told row in place and left the record whole. It isn't
/// told: the record is, and a tab that was away has the doc's text.
#[test]
fn a_told_row_an_earlier_kit_blanked_is_not_told() {
    for &native in engines() {
        let f = anns(native, WAS);
        let base = f.s.read(f.ann).unwrap().version;
        f.s.replace_text(f.bea, ROOT, NOW).unwrap();
        let (store, doc) = f.s.store_for_tests();
        store.blank_told_for_tests(doc, base + 1);
        let back = comes_back(&f, base, WAS);
        let row = format!("row: native={native}");
        assert_eq!(back.as_deref(), Some(NOW), "{row}: the tab that came back");
    }
}

/// What is typed right behind a word a write changes at that moment, a blank or a comma first,
/// goes behind the new word when the edit asks for it (`EditOptions::behind_words`, the wire's
/// `behind_words`), on both engines; an edit that doesn't ask (every client before it) is refused
/// as before (`MPC-E111`, `insert_inside_deleted`), so no client sees a refusal it foresaw go
/// through.
#[test]
fn typed_behind_a_changed_word_goes_there_when_the_edit_asks() {
    for &native in engines() {
        for (typed, asks, want) in [
            (" more", true, Some("one TWO more three\n")),
            (",", true, Some("one TWO, three\n")),
            ("s", true, None),
            (" more", false, None),
        ] {
            let row = format!("row: native={native}: {typed:?}, asks={asks}");
            let f = anns(native, "one two three\n");
            let base = f.s.read(f.ann).unwrap().version;
            f.s.replace_text(f.bea, ROOT, "one TWO three\n").unwrap();
            let mut opts = EditOptions::new();
            if asks {
                opts = opts.behind_words();
            }
            let ours = vec![Hunk {
                start: 7,
                end: 7,
                insert: typed.to_owned(),
            }];
            let got = f.s.edit_at_base(f.ann, ROOT, base, ours, &opts);
            match want {
                Some(w) => {
                    got.unwrap_or_else(|e| panic!("{row}: {}", e.plain()));
                    assert_eq!(text(&f), w, "{row}");
                }
                None => {
                    let e = got.err().unwrap_or_else(|| panic!("{row}: went through"));
                    assert_eq!(e.id(), "MPC-E111", "{row}: {}", e.plain());
                    let why = format!("{e:?}");
                    assert!(why.contains("insert_inside_deleted"), "{row}: {why}");
                    assert_eq!(text(&f), "one TWO three\n", "{row}: the text");
                }
            }
        }
    }
}

/// Where a word ends for others, by fixed texts: text put after a word that has no blank after it
/// (at a line's end, and before a Japanese character) leaves that word out, and in a word longer
/// than a word's limit a write is told to the character, or to the punctuation around it where it has
/// some (text without blanks, as minified JSON). `MPC_BETA_PLANT=write-told-to-the-character`
/// fails at the fourth.
#[test]
fn a_write_is_told_from_a_words_end_and_never_past_its_limit() {
    let long = "n".repeat(300);
    let cut = format!("a {}X{} b\n", &long[..150], &long[..149]);
    let was = format!("a {long} b\n");
    let json = |w: &str| format!("a {}:{w}:{} b\n", &long[..150], &long[..150]);
    type Told<'a> = &'a [(usize, usize, &'a str)];
    let (named, renamed) = (json("abcdefgh"), json("abcDefgh"));
    let cases: [(&str, &str, Told); 6] = [
        ("one two\n", "one two three\n", &[(7, 7, " three")]),
        ("ab日c\n", "ab cd 日c\n", &[(2, 2, " cd ")]),
        ("ab cd 日c\n", "ab日c\n", &[(2, 6, "")]),
        ("ab日c\n", "abx日c\n", &[(0, 2, "abx")]),
        (&was, &cut, &[(152, 153, "X")]),
        (&named, &renamed, &[(153, 161, "abcDefgh")]),
    ];
    for &native in engines() {
        for (from, to, told) in cases {
            let f = anns(native, from);
            let base = f.s.read(f.ann).unwrap().version;
            f.s.replace_text(f.bea, ROOT, to).unwrap();
            let events = f.s.events_since(f.ann, base).unwrap();
            let hunks = events.iter().flat_map(|e| &e.hunks);
            let got: Vec<_> = hunks.map(|h| (h.start, h.end, &h.insert[..])).collect();
            assert_eq!(got, told, "row: native={native}: {to:?}: told");
        }
    }
}

/// An agent's write saves a version first by what it changed, not by the words it is told by: one
/// letter in each of 5 of 40 lines, every line one word of 100 letters.
#[test]
fn an_agents_write_weighs_what_it_changed() {
    let line = |k: usize, x: char| format!("{x}{k:02}{}\n", "n".repeat(97));
    let was: String = (0..40).map(|k| line(k, 'a')).collect();
    let now: String = (0..40)
        .map(|k| line(k, if k % 8 == 0 { 'b' } else { 'a' }))
        .collect();
    for &native in engines() {
        let f = anns(native, &was);
        let who = bot(&f);
        let versions = || f.s.versions(f.ann).unwrap().len();
        let (had, base) = (versions(), f.s.read(f.ann).unwrap().version);
        f.s.replace_text(who, ROOT, &now).unwrap();
        let told = f.s.events_since(f.ann, base).unwrap();
        let words: usize = told
            .iter()
            .flat_map(|e| &e.hunks)
            .map(|h| h.insert.len())
            .sum();
        assert!(words * 10 > was.len(), "row: told by its words, {words}");
        assert_eq!(versions(), had, "row: native={native}: no version first");
    }
}

/// A text written whole that changes a word on many lines of a long text (more than 64 KiB
/// changed in a row): its writer is the author of the words it changed and of nothing else, the
/// rest keeps its author. 10,000 and 40,000 places in 3.6 MB, both engines, and a re-indented
/// file (two blanks put before every line of 1 MB). It was one change over the whole stretch, its
/// writer the author of every character there. `MPC_BETA_PLANT=long-write-whole` (the stretch
/// compared whole) fails here. On the native engine, 40,000 places are past its limit on one
/// update's events: the closest are joined in one counted pass (the gaps joined are the writer's
/// too), and the row prints the try and the hunks the comparison found for the places.
#[test]
fn a_long_write_takes_only_what_it_changed() {
    let line = |k: usize| format!("ann wrote line {k:06} of the long text and it stays here.\n");
    let lines: Vec<String> = (0..64_000).map(line).collect();
    let was: String = lines.concat();
    let mut cases = Vec::new();
    for places in [10_000usize, 40_000] {
        let step = lines.len() / places;
        let now: String = lines
            .iter()
            .enumerate()
            .map(|(k, l)| match k % step == 0 && k / step < places {
                true => l.replacen("stays", "STAYS", 1),
                false => l.clone(),
            })
            .collect();
        let gap = step * line(0).len();
        cases.push((
            format!("{places} places in {} bytes", was.len()),
            was.clone(),
            now,
            places,
            places * 5,
            gap,
        ));
    }
    let short: String = lines[..17_000].concat();
    let indented: String = short.lines().map(|l| format!("  {l}\n")).collect();
    cases.push((
        "a re-indented file".into(),
        short.clone(),
        indented,
        17_000,
        17_000 * 2,
        line(0).len() + 2,
    ));
    for &native in engines() {
        for (what, was, now, places, changed, gap) in &cases {
            let row = format!("row: native={native}: {what}");
            let f = anns(native, was);
            let who = bot(&f);
            let c = std::time::Instant::now();
            let hunks = crate::text::lines::edit_hunks(was, now).len();
            let compared = c.elapsed();
            let before = f.s.read(f.ann).unwrap().version;
            #[cfg(feature = "native")]
            let _ = crate::differential::take_fit_tries();
            let t = std::time::Instant::now();
            let joined = f.s.replace_text(who, ROOT, now).unwrap().joined;
            let took = t.elapsed();
            assert_eq!(
                f.s.read(f.ann).unwrap().version,
                before + 1,
                "{row}: one change"
            );
            // each try at fitting the native engine's limit on one update's events, timed: the
            // first counted pass fits, the engine never refuses what it made (none on Yrs)
            #[cfg(feature = "native")]
            let tries = crate::differential::take_fit_tries();
            #[cfg(not(feature = "native"))]
            let tries: Vec<()> = Vec::new();
            assert_eq!(
                tries.len(),
                usize::from(native),
                "{row}: fit tries {tries:?}"
            );
            assert_eq!(text(&f), *now, "control: {row}: the text");
            let whose = f.whose();
            let bots: usize = whose.iter().filter(|w| w.0 == 'b').map(|w| w.1).sum();
            // what it changed, and the gaps it joined to fit the engine (the native one alone)
            assert!(native || joined == 0, "{row}: Yrs never joins: {joined}");
            println!("LONGWRITE {row}: the writer's {bots} bytes of {} ({changed} changed), {} runs, {took:?}, the comparison {compared:?} ({hunks} hunks for {places} places), {joined} gaps joined, fit tries {tries:?}", now.len(), whose.len());
            assert!(
                bots <= *changed + joined * *gap,
                "{row}: the writer's {bots} bytes, {changed} changed, {joined} gaps joined"
            );
        }
    }
}
/// A text of one line of 160 KB (10,000 words, no line break but the last) written whole that
/// changes a word in 3,120 places: its writer is the author of those words and of nothing else, the
/// rest keeps its author, on both engines. So many places run the comparison past its budget, and
/// the line is matched word by word (`diff::paired_words`, counted). The line compared whole, as it
/// was, made its writer the author of all of it. `MPC_BETA_PLANT=long-line-whole` (the line
/// compared whole) fails here.
#[test]
fn a_long_line_written_whole_takes_only_what_it_changed() {
    let word = |k: usize, w: &str| format!("word{k:05} {w} ");
    let places = 3_120;
    let step = 10_000 / places;
    let was: String = (0..10_000).map(|k| word(k, "stays")).collect::<String>() + "\n";
    let now: String = (0..10_000)
        .map(|k| match k % step == 0 && k / step < places {
            true => word(k, "STAYS"),
            false => word(k, "stays"),
        })
        .collect::<String>()
        + "\n";
    assert!(
        was.len() > 160_000,
        "control: one line of {} bytes",
        was.len()
    );
    long_line_row("unique words, replaced", &was, &now, places, places * 5, 0);
}

/// A line of 50,000 words written whole, with words replaced, put in and taken out in about 480
/// scattered places, the line the same few words over and over ("the the the of the a b a b the"),
/// and as a control each word its own. Past the comparison's budget the line is matched word by
/// word: a difference closes at the nearest place within [`diff::PAIR_REACH`] tokens on each side
/// where 8 tokens in a row (4 words and their blanks) are the same again. The bound, from this
/// line's words: they repeat every 10 words, and no shift of fewer than 10 words makes 4 of them in
/// a row the same again (the longest such run is 3, "the the the" against itself shifted by one
/// word or nine), so a difference never closes at a wrong place; it closes where its change ends,
/// unless the next change is at most 4 words further on, and then the two close as one and the
/// writer owns what lies between them too: at most 4 words and 4 blanks, `4 * (longest word + 1)`
/// bytes for each such pair of places (16 here, 28 in the control). So the writer owns at most the
/// changed bytes and that much for each close pair, and the row prints what it owned past them.
#[test]
fn a_long_line_of_repeated_words_is_matched_in_a_short_window() {
    let repeated = ["the", "the", "the", "of", "the", "a", "b", "a", "b", "the"];
    for unique in [false, true] {
        let word = |k: usize| match unique {
            true => format!("w{k:05}"),
            false => repeated[k % repeated.len()].to_owned(),
        };
        let (mut was, mut now, mut places, mut changed) = (String::new(), String::new(), 0, 0);
        // the changes at most 4 words after the one before, and where that one was
        let (mut close, mut last) = (0, None::<usize>);
        let mut at = |k: usize| {
            if last.is_some_and(|l| k - l <= 4) {
                close += 1;
            }
            last = Some(k);
        };
        for k in 0..50_000 {
            let w = word(k);
            was.push_str(&w);
            was.push(' ');
            if k % 331 == 0 {
                now.push_str("new ");
                (places, changed) = (places + 1, changed + 4);
                at(k);
            }
            if k % 313 == 0 {
                places += 1;
                at(k);
            } else if k % 293 == 0 {
                now.push_str(&w.to_uppercase());
                now.push(' ');
                (places, changed) = (places + 1, changed + w.len());
                at(k);
            } else {
                now.push_str(&w);
                now.push(' ');
            }
        }
        was.push('\n');
        now.push('\n');
        let longest = (0..50_000).map(|k| word(k).len()).max().unwrap_or(0);
        let slack = close * 4 * (longest + 1);
        let what = match unique {
            true => format!("every word its own (control), {close} close pairs"),
            false => format!("repeated words, {close} close pairs"),
        };
        long_line_row(&what, &was, &now, places, changed, slack);
    }
}

/// One of the long-line rows, on both engines: `now` written whole over ann's `was` (one line), its
/// writer the author of at most `changed + slack` bytes, the line matched word by word.
fn long_line_row(what: &str, was: &str, now: &str, places: usize, changed: usize, slack: usize) {
    for &native in engines() {
        let row = format!(
            "row: native={native}: {what}: {places} places in one line of {} bytes",
            was.len()
        );
        let f = anns(native, was);
        let who = bot(&f);
        let _ = diff::take_paired_words();
        let hunks = crate::text::lines::edit_hunks(was, now).len();
        let paired = diff::take_paired_words();
        let t = std::time::Instant::now();
        f.s.replace_text(who, ROOT, now).unwrap();
        let took = t.elapsed();
        assert_eq!(text(&f), now, "control: {row}: the text");
        let whose = f.whose();
        let bots: usize = whose.iter().filter(|w| w.0 == 'b').map(|w| w.1).sum();
        println!("LONGLINE {row}: the writer's {bots} bytes ({changed} changed, {} past it, {slack} allowed), {} runs, {took:?}, {hunks} hunks, matched word by word {paired} times", bots.saturating_sub(changed), whose.len());
        assert!(
            bots <= changed + slack,
            "{row}: the writer's {bots} bytes, {changed} changed, {slack} allowed past it"
        );
        // past the comparison's budget (after the attribution, so a plant fails there first), each
        // changed place closed in one difference at most
        assert!(paired > 0, "control: {row}: matched word by word");
        assert!(hunks <= places, "{row}: {hunks} hunks for {places} places");
    }
}

/// The native engine's worst case for a place: what it deletes crosses many runs of elements, one
/// event each. Ann's text is `places` stretches of 20 `a`s, 20 `g`s after each (and 200 `g`s
/// before the first and after the last: past the word reach, D1). Bea's one edit puts a `b` after
/// every second `a`, so the 30 letters a place writes over cross 20 runs, 21 events with what it
/// inserts, and the `g`s between two places are one run of ann's that the next place's first `a`s
/// continue: two places joined count one event less. Returns the doc, its text, the bot's edit of
/// every place (its hunks given, one a place: what a text compared whole gives may differ), the
/// text after it, the engine's limit on one update's events, and the version before the edit.
#[cfg(feature = "native")]
fn places_across_runs(places: usize) -> (Fx, String, Vec<crate::Edit>, String, usize, Seq) {
    const EDGE: usize = 200;
    let block = "a".repeat(20) + &"g".repeat(20);
    let edge = "g".repeat(EDGE);
    let f = anns(true, &(edge.clone() + &block.repeat(places) + &edge + "\n"));
    let hunks: Vec<Hunk> = (0..places)
        .flat_map(|j| (1..=10).map(move |i| EDGE + j * 40 + 2 * i))
        .map(|at| Hunk {
            start: at,
            end: at,
            insert: "b".into(),
        })
        .collect();
    let bea = vec![crate::Edit::Text {
        root: ROOT.into(),
        hunks,
    }];
    f.s.edit(f.bea, bea, None).unwrap();
    let base = text(&f);
    let place = "aab".repeat(10) + &"g".repeat(20);
    assert_eq!(
        &base[EDGE..EDGE + 50],
        place,
        "control: a place and the gap after it"
    );
    let hunks: Vec<Hunk> = (0..places)
        .map(|j| Hunk {
            start: EDGE + j * 50,
            end: EDGE + j * 50 + 30,
            insert: "c".repeat(30),
        })
        .collect();
    let now = diff::apply(&base, &hunks);
    let edit = vec![crate::Edit::Text {
        root: ROOT.into(),
        hunks,
    }];
    let limits = f.s.native_limits_for_tests().unwrap();
    let limit = limits.expect("a native doc").events_per_update as usize;
    let before = f.s.read(f.ann).unwrap().version;
    (f, base, edit, now, limit, before)
}

/// [`places_across_runs`] under the engine's limit and past it (each count from the limit read
/// from the engine): under it, nothing is joined; past it, the closest places are joined in one
/// counted pass until it fits (`21 * places - limit` of them, each one event less), and it is one
/// change, never refused. The hunks a comparison of the whole text finds for the same write are
/// printed against the places.
#[cfg(feature = "native")]
#[test]
fn a_write_whose_places_cross_many_runs_is_joined_to_fit() {
    let limit = places_across_runs(1).4;
    // the most places under the limit, and the most that fit joined (20 places + 1 at most)
    let (under, most) = (limit / 21, (limit - 1) / 20);
    assert!(21 * most > limit, "control: past the limit as they are");
    for (places, want) in [(under, 0), (most, 21 * most - limit)] {
        let row = format!("row: {places} places of 30 letters (limit {limit})");
        let (f, base, edit, now, _, before) = places_across_runs(places);
        let compared = crate::text::lines::edit_hunks(&base, &now).len();
        let who = bot(&f);
        let _ = crate::differential::take_fit_tries();
        let got = f.s.edit(who, edit, None);
        let tries = crate::differential::take_fit_tries();
        let joined = got.unwrap_or_else(|e| panic!("{row}: refused: {e}")).joined;
        println!("CROSSRUNS {row}: {joined} gaps joined, fit tries {tries:?}; the whole text compared: {compared} hunks for {places} places");
        // one counted pass, of 21 events a place: the engine never refuses what it made
        let counted: Vec<_> = tries.iter().map(|t| t.counted).collect();
        assert_eq!(
            counted,
            [Some((21 * places, 21 * places - want))],
            "{row}: fit tries"
        );
        assert_eq!(joined, want, "{row}: gaps joined");
        assert_eq!(text(&f), now, "{row}: the text");
        let v = f.s.read(f.ann).unwrap().version;
        assert_eq!(v, before + 1, "{row}: one change");
    }
}

/// [`places_across_runs`] with one place more than any joining fits: even all of them joined, what
/// they delete crosses more runs than the engine takes in one update, so it can't be one change.
/// It is refused whole (`MPCE-E980`, its next step: smaller changes), nothing applied, the text as
/// it was, after one counted pass (no halving: the count said nothing fits). The engine's edits of
/// any size (sent in parts) lift this: this row then flips to "taken as one change".
#[cfg(feature = "native")]
#[test]
fn a_write_too_large_even_joined_is_refused_whole() {
    let limit = places_across_runs(1).4;
    let places = (limit - 1) / 20 + 1;
    let row = format!("row: {places} places of 30 letters (limit {limit})");
    let (f, base, edit, _, _, before) = places_across_runs(places);
    let least = 20 * places + 1;
    assert!(least > limit, "control: past the limit however joined");
    let who = bot(&f);
    let _ = crate::differential::take_fit_tries();
    let got = f.s.edit(who, edit, None);
    let tries = crate::differential::take_fit_tries();
    let e = got.expect_err("refused").report();
    println!(
        "CROSSRUNS {row}: refused {}, fit tries {tries:?}",
        e.plain()
    );
    assert_eq!(e.id(), "MPCE-E980", "{row}: refused as too large");
    assert!(e.next().contains("smaller changes"), "{row}: {}", e.next());
    let counted: Vec<_> = tries.iter().map(|t| t.counted).collect();
    assert_eq!(
        counted,
        [Some((21 * places, 21 * places))],
        "{row}: fit tries"
    );
    assert_eq!(text(&f), base, "{row}: nothing applied");
    let v = f.s.read(f.ann).unwrap().version;
    assert_eq!(v, before, "{row}: no change");
}
