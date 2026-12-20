//! A document at its writers cap ([`Config::writers_max`]): everybody who comes after writes under
//! the document's one shared writer, and nobody is read-only (`live/shared.rs`).
//!
//! Two people under one writer are told apart by their changes, never by the writer. So each row
//! that asks who wrote what also runs where everybody has a writer of their own (no cap), and both
//! runs must say the same.

use super::*;

/// The people and the agent who fill a doc of four writers (the import's is the first).
const FIRST: [&str; 3] = ["ada", "bob", "bot"];

fn capped(cap: usize) -> Config {
    Config {
        writers_max: cap,
        ..config(true)
    }
}

/// `who` (an agent when they're the bot) in the doc.
fn joined(s: &Session, who: &str) -> ConnId {
    let p = match who {
        "bot" => agent(who),
        _ => person(who),
    };
    s.join(p, Stay::Held).unwrap().conn
}

/// One edit by `c` at byte `at`: its version, or why it was refused.
fn put(s: &Session, c: ConnId, at: usize, t: &str) -> std::result::Result<u64, String> {
    let e = Edit::Text {
        root: ROOT.into(),
        hunks: vec![ins(at, t)],
    };
    s.edit(c, vec![e], None)
        .map(|r| r.version)
        .map_err(|e| crate::errors::Refusal::report(&e).id().to_owned())
}

/// [`put`], which must land.
fn write(s: &Session, c: ConnId, at: usize, t: &str, what: &str) -> u64 {
    let r = put(s, c, at, t);
    assert!(
        r.is_ok(),
        "row: {what}: {t:?} is written, not refused: {r:?}"
    );
    r.unwrap()
}

/// The doc filled to four writers; then `cy` and `dee`.
fn filled(s: &Session, what: &str) -> [ConnId; 2] {
    for who in FIRST {
        let c = joined(s, who);
        write(s, c, 0, &format!("{who} first\n"), what);
    }
    ["cy", "dee"].map(|who| joined(s, who))
}

/// Every live character: itself, who wrote it and in which change; then the same of its root.
type Char = (
    char,
    Option<String>,
    Option<u64>,
    Option<String>,
    Option<u64>,
);
fn chars(s: &Session) -> Vec<Char> {
    let all = s.char_blame(ROOT).unwrap().into_iter();
    all.map(|c| (c.ch, c.pid, c.change, c.root_pid, c.root_change))
        .collect()
}

/// Who wrote the `n` characters from `at` on, each once.
fn by(s: &Session, at: usize, n: usize) -> Vec<String> {
    let mut who: Vec<String> = chars(s)[at..at + n]
        .iter()
        .map(|c| c.1.clone().unwrap_or_default())
        .collect();
    who.dedup();
    who
}

/// The doc's writers that have an owner (the cap counts them).
fn owned(f: &Fx) -> usize {
    f.store.clients_of(f.id(&key("a.md"))).unwrap().len()
}

/// `script` on each engine, in a full doc and in its twin, where everybody has a writer of their
/// own: what it gives is the same in both, and in the full doc nobody owns a writer past the cap
/// (plant `shared-writer-owned` caught there, in every row on this helper).
fn twins(tag: &str, script: impl Fn(&mut Fx, Col, &str) -> String) {
    let mut ran = 0;
    for col in cols() {
        let [own, shared] = [0, 4].map(|cap| {
            let mut f = fx(tag, capped(cap));
            let what = format!("{col:?}, cap {cap}");
            let out = script(&mut f, col, &what);
            let want = if cap == 0 { 6 } else { cap };
            assert!(
                owned(&f) >= want,
                "control: {what}: {} writers have an owner",
                owned(&f)
            );
            // in the full doc, the writer the rest share is nobody's
            assert!(
                cap == 0 || owned(&f) < 6,
                "row: {what}: past the cap nobody owns a writer: {} writers have an owner",
                owned(&f)
            );
            out
        });
        assert_eq!(shared, own, "row: {col:?}: as with a writer each");
        ran += 1;
    }
    assert_eq!(ran, cols().len());
}

/// Each line of the doc begins with who wrote it, and blame says so.
fn blamed(s: &Session, c: ConnId, what: &str) -> usize {
    let b = s.blame(c, ROOT, None).unwrap();
    for l in &b.lines {
        let who = match l.text.split(' ').next().unwrap() {
            "#" => IMPORT_PID,
            w => w,
        };
        assert_eq!(l.author, who, "row: {what}: blame of {:?}", l.text);
    }
    b.lines.len()
}

/// The lines of `who`, as they stand in the doc.
fn lines_of(s: &Session, c: ConnId, who: &str) -> Vec<String> {
    let t = text(s, c);
    let mine = t.lines().filter(|l| l.starts_with(who));
    mine.map(str::to_owned).collect()
}

/// The main row, in a doc of `cap` writers: two people and an agent, then two people more, who type
/// in turns, cy first and dee first (each order its own doc). Every edit lands; blame names each;
/// undo takes back one's own alone. After a restart too, where undo has nothing left for anybody
/// (as ever) and a revert takes back one's own change alone. The turns are taken one by one: typed
/// from two threads at once, the order the scheduler gave decided what a redo met (which gives the
/// same answers at cap 0 and 1 in every order: no writer's lines are lost to sharing).
fn everybody_writes(cap: usize) {
    const TURNS: usize = 6;
    const ALL: usize = 26;
    let mut ran = 0;
    for (col, cy_first) in cols().into_iter().flat_map(|c| [(c, true), (c, false)]) {
        let order = if cy_first { "cy first" } else { "dee first" };
        let what = format!("{col:?}, cap {cap}, {order}");
        let mut f = fx("shared-main", capped(cap));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, &what);
        for k in 0..TURNS {
            write(&s, cy, 0, &format!("cy {k}\n"), &what);
            write(&s, dee, 0, &format!("dee {k}\n"), &what);
        }
        for k in TURNS..ALL {
            let turn = [(cy, "cy"), (dee, "dee")];
            let turn = if cy_first { turn } else { [turn[1], turn[0]] };
            for (c, who) in turn {
                write(&s, c, 0, &format!("{who} {k}\n"), &what);
            }
        }
        let want = |who: &str, n: usize| -> Vec<String> {
            (0..n).rev().map(|k| format!("{who} {k}")).collect()
        };
        assert_eq!(lines_of(&s, dee, "cy"), want("cy", ALL), "row: {what}");
        assert_eq!(lines_of(&s, cy, "dee"), want("dee", ALL), "row: {what}");
        assert_eq!(blamed(&s, cy, &what), 1 + FIRST.len() + 2 * ALL, "{what}");
        assert_eq!(
            owned(&f),
            cap,
            "row: {what}: no writer past the cap's is owned"
        );

        // undo: cy's last, then all of hers, and back
        let undone = |n: usize| {
            for _ in 0..n {
                let o = s.undo(cy, 1).unwrap();
                assert!(
                    matches!(o, UndoOutcome::Applied { .. }),
                    "row: {what}: {o:?}"
                );
            }
        };
        undone(1);
        assert_eq!(lines_of(&s, cy, "cy"), want("cy", ALL - 1), "row: {what}");
        assert_eq!(lines_of(&s, cy, "dee"), want("dee", ALL), "row: {what}");
        undone(ALL - 1);
        assert_eq!(lines_of(&s, cy, "cy"), want("cy", 0), "row: {what}: hers");
        assert_eq!(lines_of(&s, cy, "dee"), want("dee", ALL), "row: {what}");
        assert!(matches!(s.undo(cy, 1).unwrap(), UndoOutcome::Nothing));
        for _ in 0..ALL {
            let o = s.redo(cy, 1).unwrap();
            assert!(
                matches!(o, UndoOutcome::Applied { .. }),
                "row: {what}: {o:?}"
            );
        }
        assert_eq!(lines_of(&s, cy, "cy"), want("cy", ALL), "row: {what}: back");
        blamed(&s, cy, &what);
        let before = chars(&s);
        let last = [
            write(&s, cy, 0, "cy late\n", &what),
            write(&s, dee, 0, "dee late\n", &what),
        ];

        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let what = format!("{what}, after a restart");
        let s = f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap();
        let [cy, dee] = ["cy", "dee"].map(|who| joined(&s, who));
        assert_eq!(chars(&s)[17..], before, "row: {what}: who wrote what");
        blamed(&s, dee, &what);
        for c in [cy, dee] {
            let o = s.undo(c, 1).unwrap();
            assert!(matches!(o, UndoOutcome::HistoryLost), "row: {what}: {o:?}");
        }
        let r = s.revert(dee, last[0], false);
        assert!(
            matches!(r, Err(SessionError::Forbidden { .. })),
            "row: {what}: cy's change is not dee's to take back: {r:?}"
        );
        let r = s.revert(dee, last[1], false).unwrap();
        assert!(
            matches!(r, UndoOutcome::Applied { .. }),
            "row: {what}: {r:?}"
        );
        assert_eq!(lines_of(&s, cy, "dee"), want("dee", ALL), "row: {what}");
        assert_eq!(lines_of(&s, cy, "cy").len(), ALL + 1, "row: {what}");
        for k in 0..TURNS {
            write(&s, cy, 0, &format!("cy again {k}\n"), &what);
            write(&s, dee, 0, &format!("dee again {k}\n"), &what);
        }
        assert_eq!(
            blamed(&s, cy, &what),
            2 + FIRST.len() + 2 * (ALL + TURNS),
            "row: {what}"
        );
        assert_eq!(owned(&f), cap, "row: {what}");
        ran += 1;
    }
    assert_eq!(ran, 2 * cols().len());
}

#[test]
fn past_the_cap_everybody_writes_under_one_writer() {
    everybody_writes(4);
}

/// A cap of one: everybody but the import shares from the start.
#[test]
fn at_a_cap_of_one_everybody_shares_from_the_start() {
    everybody_writes(1);
}

/// Two people inside one word: what one writes into the other's word makes the word theirs, and
/// one's own word stays one's own, character for character (D1). An undo then leaves the other's
/// word as it is.
#[test]
fn two_people_in_one_word_under_one_writer() {
    twins("shared-word", |f, col, what| {
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, what);
        let first = write(&s, cy, 0, "alpha beta gamma\n", what);
        write(&s, dee, 5, "X", what);
        assert_eq!(by(&s, 0, 6), ["dee"], "row: {what}: cy's word is dee's now");
        assert_eq!(by(&s, 6, 11), ["cy"], "row: {what}: the rest is cy's");
        let z = write(&s, cy, 11, "Z", what);
        assert_eq!(text(&s, cy)[..18], *"alphaX betaZ gamma", "control: {what}");
        let cs = chars(&s);
        assert_eq!(
            (cs[7].2, cs[11].2),
            (Some(first), Some(z)),
            "row: {what}: cy's own word keeps its characters"
        );
        // a word of both: typed by cy, then dee right behind it, then cy again
        write(&s, cy, 0, "one", what);
        write(&s, dee, 3, "two", what);
        assert_eq!(by(&s, 0, 6), ["dee"], "row: {what}");
        write(&s, dee, 6, " ", what);
        write(&s, cy, 7, "three\n", what);
        assert_eq!(by(&s, 7, 5), ["cy"], "row: {what}");
        write(&s, dee, 9, "-", what);
        assert_eq!(by(&s, 7, 6), ["dee"], "row: {what}");
        let mut out = vec![format!("{:?}", chars(&s))];
        for _ in 0..4 {
            out.push(format!("{:?}", s.undo(cy, 1).unwrap()));
            out.push(format!("{:?}", chars(&s)));
        }
        for c in [dee, dee, cy] {
            out.push(format!("{:?}", s.undo(c, 1).unwrap()));
            out.push(format!("{:?}", s.redo(cy, 1).unwrap()));
            out.push(format!("{:?}", chars(&s)));
        }
        out.join("\n")
    });
}

/// An outside save takes both people's text: each is told of their own alone.
#[test]
fn an_outside_save_tells_each_of_their_own_text() {
    twins("shared-notes", |f, col, what| {
        fs::write(f.file("a.md"), "# T\n").unwrap();
        let s = f.make_file(&key("a.md"), "a.md", col);
        let [cy, dee] = filled(&s, what);
        for (c, t) in [
            (cy, "cy's plums "),
            (dee, "dee's pears "),
            (cy, "cy's figs\n"),
        ] {
            let at = text(&s, c).len();
            write(&s, c, at, t, what);
        }
        s.flush(cy).unwrap();
        f.advance(10_000);
        fs::write(f.file("a.md"), "ada first\n# T\n").unwrap();
        s.file_changed().unwrap();
        let [hers, his] = [cy, dee].map(|c| {
            let out = s.run_tool(c, ROOT, &["cat".to_owned()], b"").unwrap();
            out.notes.lines().join("\n")
        });
        assert!(
            hers.contains("plums") && hers.contains("figs") && !hers.contains("pears"),
            "row: {what}: cy is told of her text: {hers:?}"
        );
        assert!(
            his.contains("pears") && !his.contains("plums") && !his.contains("figs"),
            "row: {what}: dee of his: {his:?}"
        );
        // another save, inside a word of cy's: the word is the saver's
        s.flush(cy).unwrap();
        write(&s, cy, 0, "apricot\n", what);
        s.flush(cy).unwrap();
        f.advance(10_000);
        let t = text(&s, cy).replace("apricot", "apricots");
        fs::write(f.file("a.md"), t).unwrap();
        s.file_changed().unwrap();
        assert_eq!(by(&s, 0, 8), [EXTERNAL_PID], "row: {what}");
        format!("{hers}\n{his}\n{:?}", chars(&s))
    });
}

/// One of two people under the shared writer is erased: their text is the pseudonym's, the other's
/// is untouched, and the other writes on.
#[test]
fn one_of_two_people_under_one_writer_is_erased() {
    twins("shared-erase", |f, col, what| {
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [_, dee] = filled(&s, what);
        let gone = joined(&s, GONE);
        write(&s, gone, 0, "first ", what);
        write(&s, dee, 6, "second ", what);
        write(&s, gone, 13, "third\n", what);
        let own = joined(&s, "own");
        let who = PurgeScope::Participant {
            pid: GONE.into(),
            pseudonym: PSEUDONYM.into(),
        };
        s.purge(own, PurgeRequest::new(who)).unwrap();
        let after = |s: &Session, what: &str| {
            assert_eq!(by(s, 0, 6), [PSEUDONYM], "row: {what}");
            assert_eq!(by(s, 6, 7), ["dee"], "row: {what}");
            assert_eq!(by(s, 13, 6), [PSEUDONYM], "row: {what}");
        };
        after(&s, what);
        write(&s, dee, 12, "s", what);
        let mut out = format!("{:?}", chars(&s));
        drop(s);
        let c = f.config.clone();
        f.restart(c);
        let s = f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap();
        let dee = joined(&s, "dee");
        assert_eq!(by(&s, 0, 6), [PSEUDONYM], "row: {what}: after a restart");
        write(&s, dee, 5, "!", what);
        assert_eq!(by(&s, 0, 6), ["dee"], "row: {what}: the word is dee's now");
        out.push_str(&format!("{:?}", chars(&s)));
        assert!(
            in_store(f, &[GONE]).is_empty(),
            "row: {what}: the store names the erased person nowhere"
        );
        out
    });
}

// ---------------------------------------------------------------------------------------------
// The shared writer in the store

/// The writers the live text stands under, in order, each once.
fn made_under(s: &Session) -> Vec<u64> {
    let mut seen = Vec::new();
    for c in s.char_blame(ROOT).unwrap() {
        if !seen.contains(&c.client) {
            seen.push(c.client);
        }
    }
    seen
}

/// What the store says the doc's shared writer is: every row of it.
fn remembered(f: &Fx) -> Vec<u64> {
    let rows = f.store.shared_rows_for_tests(f.id(&key("a.md")), None);
    rows.into_iter().map(|(_, c)| c).collect()
}

fn reopened(f: &mut Fx) -> Arc<Session> {
    let c = f.config.clone();
    f.restart(c);
    f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap()
}

/// A full doc has one shared writer, however often it is loaded and whoever comes: 1,000 visits by
/// new people leave it the writers it had, and blame names each of them. Plant
/// `shared-writer-not-stored` (a new one at each load).
#[test]
fn a_thousand_visits_to_a_full_doc_add_no_writer() {
    for col in cols() {
        let what = format!("{col:?}");
        let mut c = capped(4);
        c.live_window_events = 50;
        let mut f = fx("shared-visits", c);
        let mut s = f.make(&key("a.md"), b"# T\n", col);
        filled(&s, &what);
        for k in 0..1_000 {
            if k % 100 == 50 {
                drop(s);
                s = reopened(&mut f);
            }
            let who = format!("guest{k}");
            let c = joined(&s, &who);
            write(&s, c, 0, &format!("{who} was here\n"), &what);
            assert!(s.leave(c).unwrap());
        }
        assert_eq!(owned(&f), 4, "row: {what}: no writer more is owned");
        assert_eq!(remembered(&f).len(), 1, "row: {what}: one shared writer");
        let marks = s.life_marks_for_tests().unwrap().len();
        assert_eq!(marks, 0, "row: {what}: nor a mark for a turn");
        let shared = remembered(&f)[0];
        assert_eq!(made_under(&s).first(), Some(&shared), "row: {what}: theirs");
        assert!(
            made_under(&s).len() <= 5,
            "row: {what}: {:?}",
            made_under(&s)
        );
        let c = joined(&s, "eve");
        assert_eq!(blamed(&s, c, &what), 1_000 + 4, "row: {what}");
    }
}

/// The store hears of a shared writer with the first change under it, in that change's transaction:
/// somebody who only joins leaves nothing, nor does a first change the store refuses, and the next
/// one lands.
#[test]
fn a_shared_writer_is_remembered_with_its_first_change() {
    use crate::store::{CommitInterrupt, INTERRUPT_COMMIT};
    for col in cols() {
        let what = format!("{col:?}");
        let mut f = fx("shared-first", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, _] = filled(&s, &what);
        assert!(
            remembered(&f).is_empty(),
            "row: {what}: a join leaves nothing"
        );
        INTERRUPT_COMMIT.with(|i| i.set(Some(CommitInterrupt::Before)));
        let r = put(&s, cy, 0, "lost\n");
        INTERRUPT_COMMIT.with(|i| i.set(None));
        assert!(r.is_err(), "control: {what}: {r:?}");
        assert!(
            remembered(&f).is_empty(),
            "row: {what}: nor a change that failed"
        );
        drop(s);
        // as after a stop between the two
        let s = reopened(&mut f);
        assert!(remembered(&f).is_empty(), "row: {what}: after a stop");
        let [cy2, dee2] = ["cy", "dee"].map(|who| joined(&s, who));
        write(&s, cy2, 0, "cy first\n", &what);
        let one = remembered(&f);
        assert_eq!(one.len(), 1, "row: {what}: with the first change");
        write(&s, dee2, 0, "dee first\n", &what);
        assert_eq!(
            remembered(&f),
            one,
            "row: {what}: and the same for the next"
        );
        assert_eq!(blamed(&s, cy2, &what), 6, "row: {what}");
    }
}

/// Near the end of its clocks the next load draws another, remembered with the first change under
/// it; what was typed under the one before keeps its authors, for blame and for D1.
#[test]
fn a_shared_writer_near_the_end_of_its_clocks_is_followed_by_another() {
    use crate::session::live::CLOCKS_MAX_FOR_TESTS;
    for col in cols() {
        let what = format!("{col:?}");
        let mut f = fx("shared-clocks", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, &what);
        write(&s, cy, 0, "apple ", &what);
        write(&s, dee, 6, "pear\n", &what);
        let old = remembered(&f);
        drop(s);
        CLOCKS_MAX_FOR_TESTS.with(|n| n.set(Some(11)));
        let s = reopened(&mut f);
        CLOCKS_MAX_FOR_TESTS.with(|n| n.set(None));
        assert_eq!(
            remembered(&f),
            old,
            "row: {what}: a load alone writes nothing"
        );
        let cy = joined(&s, "cy");
        let typed = write(&s, cy, 5, "s", &what);
        let new = remembered(&f);
        assert!(
            new.len() == 1 && new != old,
            "row: {what}: {old:?}, {new:?}"
        );
        let cs = chars(&s);
        assert!(
            cs[0].2 < Some(typed) && cs[5].2 == Some(typed),
            "row: {what}: her word is still hers: {:?}",
            &cs[..6]
        );
        assert_eq!(by(&s, 0, 7), ["cy"], "row: {what}");
        assert_eq!(by(&s, 7, 5), ["dee"], "row: {what}");
    }
}

/// A store opened again after a copy, as a stop or a restored backup leaves it: a native doc's shared
/// writer is drawn anew (the copy's line is never continued), a standard one's goes on. Plant
/// `shared-writer-ignores-the-incarnation`.
#[test]
fn a_copied_store_never_continues_a_native_shared_writer() {
    for col in cols() {
        let what = format!("{col:?}");
        let f = fx("shared-copy", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, _] = filled(&s, &what);
        write(&s, cy, 0, "cy before\n", &what);
        let was = remembered(&f);
        let left = f.dir.join("left.redb");
        fs::write(&left, f.store.file_bytes_for_tests().unwrap()).unwrap();
        let store = Arc::new(DocStore::open(&left).unwrap());
        let m = manager(&store, &f.host, f.config.clone());
        let t = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
        let dee = joined(&t, "dee");
        write(&t, dee, 0, "dee after\n", &what);
        let id = store.find(&key("a.md")).unwrap().unwrap();
        let now = store.shared_rows_for_tests(id, None);
        assert_eq!(
            now.len(),
            1,
            "row: {what}: the one before is forgotten: {now:?}"
        );
        assert_eq!(now[0].1 == was[0], !col.native(), "row: {what}");
        assert_eq!(blamed(&t, dee, &what), 6, "row: {what}");
        drop(t);
        m.release().unwrap();
    }
}

/// A row of the shared writer that is damage (no writer's number, or a writer somebody owns) costs
/// that doc another shared writer and nothing else: the store opens, the doc loads, everybody
/// writes, and the other doc keeps its own. Plant `shared-writer-taken-unread`.
#[test]
fn a_damaged_shared_writer_row_costs_a_new_writer_alone() {
    for col in cols() {
        let mut f = fx("shared-damage", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, "a.md");
        let anns = f.store.clients_of(f.id(&key("a.md"))).unwrap()[0].0;
        write(&s, cy, 0, "apple ", "a.md");
        write(&s, dee, 6, "pear\n", "a.md");
        let other = f.make(&key("b.md"), b"# T\n", col);
        filled(&other, "b.md");
        let c = joined(&other, "cy");
        write(&other, c, 0, "cy\n", "b.md");
        let b = f.store.shared_rows_for_tests(f.id(&key("b.md")), None);
        drop((s, other));
        for (k, bad) in [0, 1, u64::MAX, anns].into_iter().enumerate() {
            let what = format!("{col:?}, a row of {bad}");
            let was = remembered(&f);
            f.store.shared_rows_for_tests(f.id(&key("a.md")), Some(bad));
            let s = reopened(&mut f);
            let [cy, dee] = ["cy", "dee"].map(|who| joined(&s, who));
            write(&s, cy, 5, "s", &what);
            let at = text(&s, dee).find('\n').unwrap();
            write(&s, dee, at, "s", &what);
            let now = remembered(&f);
            assert!(
                now.len() == 1 && now[0] != bad && now != was,
                "row: {what}: a new one: {now:?}"
            );
            assert_eq!(by(&s, 0, 7 + k), ["cy"], "row: {what}");
            assert_eq!(by(&s, 7 + k, 5 + k), ["dee"], "row: {what}");
            assert_eq!(owned(&f), 4, "row: {what}");
        }
        let after = f.store.shared_rows_for_tests(f.id(&key("b.md")), None);
        assert_eq!(after, b, "row: {col:?}: the other doc's is its own");
    }
}

/// The host hears once a load that a doc is full and people share its writer, who the first was, and
/// whether the shared writer is new; never of a doc with room, nor where everybody shares by design.
/// Plants `sharing-untold`, `sharing-told-at-one`.
#[test]
fn the_host_hears_that_a_doc_is_shared() {
    let told = |f: &Fx| -> Vec<(String, bool, u64, u64)> {
        let evs = std::mem::take(&mut *f.host.events.lock().unwrap());
        let of = evs.into_iter().filter_map(|e| match e {
            AuditEvent::WriterShared {
                pid,
                first,
                writers,
                max,
                ..
            } => Some((pid, first, writers, max)),
            _ => None,
        });
        of.collect()
    };
    for col in cols() {
        let what = format!("{col:?}");
        let mut f = fx("shared-told", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, &what);
        assert_eq!(told(&f), [], "row: {what}: not before somebody shares");
        for c in [cy, dee, cy] {
            write(&s, c, 0, "x\n", &what);
        }
        let first = ("cy".to_owned(), true, 4, 4);
        assert_eq!(told(&f), [first], "row: {what}: once, with the first");
        drop(s);
        let s = reopened(&mut f);
        let dee = joined(&s, "dee");
        write(&s, dee, 0, "x\n", &what);
        write(&s, dee, 0, "x\n", &what);
        let again = ("dee".to_owned(), false, 4, 4);
        assert_eq!(told(&f), [again], "row: {what}: again at the next load");
        let roomy = fx("shared-untold", config(true));
        let s = roomy.make(&key("a.md"), b"# T\n", col);
        filled(&s, &what);
        let cy = joined(&s, "cy");
        write(&s, cy, 0, "x\n", &what);
        assert_eq!(told(&roomy), [], "row: {what}: never of a doc with room");
        // at a cap of one everybody shares by design: neither notice, however often it is loaded
        let mut one = fx("shared-one", capped(1));
        let mut s = one.make(&key("a.md"), b"# T\n", col);
        for who in ["ada", "bob", "cy"] {
            let c = joined(&s, who);
            write(&s, c, 0, "x\n", &what);
            drop(s);
            s = reopened(&mut one);
        }
        let evs = one.host.events.lock().unwrap();
        let said = evs.iter().filter(|e| {
            matches!(
                e,
                AuditEvent::WriterShared { .. } | AuditEvent::WritersNearCap { .. }
            )
        });
        assert_eq!(said.count(), 0, "row: {what}: silent at one");
    }
}

// ---------------------------------------------------------------------------------------------
// Who wrote what, in the harder orders

/// Two people take turns inside one word, letter by letter, while no change of either has reached
/// the disk (one group of commits): each change sees who wrote every letter before it, as it does
/// with a writer each. Plant `shared-text-is-ones-own`; `shared-run-is-its-first-authors` leaves
/// this row green, and the rows of two people in one word, of an erasure, of coming back to a
/// writer of one's own and after a compaction catch it.
#[test]
fn turns_inside_one_word_within_one_group_of_commits() {
    twins("shared-group", |f, col, what| {
        let grouped = crate::store::CommitDurability::grouped(1_024, 10_000).unwrap();
        f.store.set_commit_durability(grouped).unwrap();
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, what);
        let mut out = Vec::new();
        let mut ingroup = 0;
        let mut turn = |c: ConnId, at: usize, t: &str| {
            let hunks = vec![ins(at, t)];
            let r = edit(&s, c, hunks);
            ingroup += usize::from(!r.durable);
            out.push(format!("{:?}", chars(&s)));
            r.version
        };
        // two words side by side, typed in turns: neither touches the other's
        turn(cy, 0, "ab kl\n");
        turn(dee, 2, " yz ");
        assert_eq!(by(&s, 3, 2), ["dee"], "row: {what}");
        // cy goes on in her own word, then in the middle of his
        let v = turn(cy, 2, "c");
        let cs = chars(&s);
        assert!(
            cs[0].2 < Some(v) && cs[2].2 == Some(v),
            "row: {what}: her own letters stay: {:?}",
            &cs[..3]
        );
        turn(cy, 5, "w");
        assert_eq!(by(&s, 4, 3), ["cy"], "row: {what}: his word is hers now");
        turn(dee, 6, "v");
        assert_eq!(by(&s, 4, 4), ["dee"], "row: {what}: and his again");
        for k in 0..6 {
            turn(if k % 2 == 0 { cy } else { dee }, 5 + k, "n");
            let who = if k % 2 == 0 { "cy" } else { "dee" };
            assert_eq!(by(&s, 4, 5 + k), [who], "row: {what}: turn {k}");
        }
        assert_eq!(ingroup, 11, "control: {what}: all in the open group");
        for c in [cy, dee, dee, cy] {
            out.push(format!("{:?}", s.undo(c, 1)));
            out.push(format!("{:?}", chars(&s)));
        }
        out.join("\n")
    });
}

/// Somebody who shared comes back to a writer of their own (an agent whose own one is free again, a
/// person whose device's is): they share no more, and what they typed under the shared writer is
/// still theirs, to blame, to D1 and to their undo.
#[test]
fn back_on_a_writer_of_ones_own_the_shared_text_stays_ones_own() {
    twins("shared-back", |f, col, what| {
        let shares = f.config.writers_max > 0;
        let s = f.make(&key("a.md"), b"# T\n", col);
        // an agent, and a person with a device: each has a writer of their own, held
        let dev = || JoinOptions::new().device("laptop");
        let ada = || s.join_with(person("ada"), Stay::Held, &dev()).unwrap();
        let bot = || s.join(agent("bot"), Stay::Held).unwrap();
        let (a1, b1) = (ada(), bot());
        write(&s, a1.conn, 0, "ada ", what);
        write(&s, b1.conn, 4, "bot\n", what);
        let bob = joined(&s, "bob");
        write(&s, bob, 8, "bob\n", what);
        // their second connection, while the first is there
        let (a2, b2) = (ada(), bot());
        assert_eq!((a2.shared_writer, b2.shared_writer), (shares, shares));
        write(&s, a2.conn, 0, "apple ", what);
        write(&s, b2.conn, 6, "banana ", what);
        for c in [a1.conn, a2.conn, b1.conn, b2.conn] {
            s.release(c).unwrap();
        }
        let (a3, b3) = (ada(), bot());
        let own = !shares || b3.client == b1.client;
        assert!(own, "row: {what}: the agent has its own again");
        assert!(!a3.shared_writer && !b3.shared_writer, "row: {what}");
        let va = write(&s, a3.conn, 5, "s", what);
        let vb = write(&s, b3.conn, 13, "s", what);
        let cs = chars(&s);
        assert!(
            cs[0].2 < Some(va) && cs[7].2 < Some(vb),
            "row: {what}: each goes on in their own word: {:?}",
            &cs[..15]
        );
        assert_eq!(by(&s, 0, 7), ["ada"], "row: {what}");
        assert_eq!(by(&s, 7, 8), ["bot"], "row: {what}");
        let mut out = vec![format!("{cs:?}")];
        for c in [a3.conn, a3.conn, b3.conn, b3.conn] {
            out.push(format!("{:?}", s.undo(c, 1).unwrap()));
            out.push(text(&s, bob));
        }
        assert_eq!(text(&s, bob), "ada bot\nbob\n# T\n", "row: {what}");
        // the twin needs its six owners for the count
        for who in ["u", "v", "w"] {
            let c = joined(&s, who);
            write(&s, c, 0, who, what);
        }
        out.join("\n")
    });
}

/// A tab never takes a change of somebody else under its writer for its own, in what `since` says,
/// after a restart, and once the log is compacted. Where a kit up to v0.28.1 compacted it, which
/// connection it was is nobody's to say. Plants `log-names-the-shared-writer`,
/// `compacted-only-writer-guessed`.
#[test]
fn a_tab_finds_its_own_changes_alone_under_the_shared_writer() {
    for col in cols() {
        let what = format!("{col:?}");
        let mut c = capped(4);
        c.unload_compact_entries = 1;
        let mut f = fx("shared-since", c);
        let s = f.make(&key("a.md"), b"# T\n", col);
        for who in FIRST {
            let c = joined(&s, who);
            write(&s, c, 0, &format!("{who} first\n"), &what);
            s.leave(c).unwrap();
        }
        let from = s.status().unwrap().version;
        // ada has a writer of her own, and is here again beside it under the shared one
        let j = |who: &str| s.join(person(who), Stay::Held).unwrap();
        let (cy, dee, ada) = (j("cy"), j("dee"), j("ada"));
        let sharing = (cy.shared_writer, dee.shared_writer, ada.shared_writer);
        // (a native doc gives her the one she parked)
        assert_eq!(sharing, (true, true, !col.native()), "control: {what}");
        let cut = |c: ConnId| {
            let insert = String::new();
            let (start, end) = (0, 1);
            edit(&s, c, vec![Hunk { start, end, insert }]).version
        };
        let mine = [
            write(&s, cy.conn, 0, "cy one\n", &what),
            write(&s, cy.conn, 0, "cy two\n", &what),
        ];
        let his = write(&s, dee.conn, 0, "dee\n", &what);
        let cuts = [cut(cy.conn), cut(ada.conn)];
        let hers = write(&s, ada.conn, 0, "ada\n", &what);
        let of = |s: &Session, id: u64| -> Vec<u64> {
            let bob = joined(s, "bob");
            let evs = s.events_since(bob, from).unwrap();
            s.leave(bob).unwrap();
            assert_eq!(evs.len(), 6, "control: {what}");
            let own = evs.iter().filter(|e| e.client == id);
            own.map(|e| e.version).collect()
        };
        let all = |s: &Session, when: &str| {
            let want = vec![mine[0], mine[1], cuts[0]];
            assert_eq!(of(s, cy.wire_id), want, "row: {what}: {when}: cy's");
            assert_eq!(of(s, dee.wire_id), [his], "row: {what}: {when}: dee's");
            let want = vec![cuts[1], hers];
            assert_eq!(of(s, ada.wire_id), want, "row: {what}: {when}: ada's");
        };
        all(&s, "live");
        for c in [cy.conn, dee.conn, ada.conn] {
            s.leave(c).unwrap();
        }
        drop(s);
        let s = reopened(&mut f);
        all(&s, "after a restart");
        drop(s);
        f.advance(f.config.idle_unload_ms);
        f.mgr.unload_idle().unwrap();
        let s = f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap();
        let left = s.status().unwrap().log_entries;
        assert_eq!(left == 0, !col.native(), "control: {what}: {left} log rows");
        all(&s, "compacted");
        if col.native() {
            continue;
        }
        drop(s);
        f.store.forget_runs_for_tests(f.id(&key("a.md")));
        let s = reopened(&mut f);
        let when = "compacted by an older kit";
        // its log is gone, and nothing else names a connection: nobody's, never somebody else's
        for j in [&cy, &dee, &ada] {
            assert!(of(&s, j.wire_id).is_empty(), "row: {what}: {when}");
        }
        assert_eq!(of(&s, 0).len(), 6, "row: {what}: {when}: all nobody's");
    }
}

/// A tab that shared comes back, its last edit perhaps unanswered: the lease it names is told to have
/// ended, so what landed under its id is its own. In this load it is the same connection still.
/// Plant `handle-reclaim-untold`.
#[test]
fn a_tab_that_shared_is_told_its_changes_are_its_own() {
    for col in cols() {
        let what = format!("{col:?}");
        let mut f = fx("shared-reclaim", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        filled(&s, &what);
        let dev = JoinOptions::new().device("laptop");
        let a = s.join_with(person("eve"), Stay::Held, &dev).unwrap();
        assert!(a.shared_writer && !a.writers_full, "control: {what}");
        write(&s, a.conn, 0, "eve\n", &what);
        let back = |s: &Session, l: WriterLease| {
            let o = dev.clone().reclaim(l).replacing(a.wire_id);
            s.join_with(person("eve"), Stay::Held, &o).unwrap()
        };
        let b = back(&s, a.lease.unwrap());
        assert!(
            b.kept && b.wire_id == a.wire_id,
            "row: {what}: itself: {b:?}"
        );
        assert_eq!(b.replaced, Some(a.conn), "row: {what}");
        assert!(b.shared_writer, "row: {what}: and shares as before: {b:?}");
        let landed = write(&s, b.conn, 0, "eve again\n", &what);
        drop(s);
        let s = reopened(&mut f);
        let c = back(&s, b.lease.unwrap());
        assert!(!c.kept && c.wire_id != a.wire_id, "row: {what}: {c:?}");
        assert!(c.shared_writer, "row: {what}: {c:?}");
        assert!(
            c.prev_ended.is_some_and(|v| v >= landed),
            "row: {what}: every change under its id is its own: {c:?}"
        );
        write(&s, c.conn, 0, "eve after\n", &what);
        assert_eq!(owned(&f), 4, "row: {what}: no writer more");
    }
}

/// The same people again and again, in a full doc, however they left and however they ask to come
/// back: they type each time and take no writer, in this load and in the next ones. Plant
/// `handles-are-writers` (what a connection that shares goes by counts as a writer of the doc, so
/// its next one takes it for its own: one writer more for every such visitor).
#[test]
fn whoever_comes_back_to_a_full_doc_takes_no_writer() {
    for col in cols() {
        for key_sent in [true, false] {
            for end in ["leaves", "releases", "drops"] {
                let what = format!("{col:?}, a device key {key_sent}, {end}");
                let mut f = fx("shared-again", capped(4));
                let mut s = f.make(&key("a.md"), b"# T\n", col);
                filled(&s, &what);
                let mut last: Vec<Option<Joined>> = vec![None; 3];
                for k in 0..36 {
                    if k % 12 == 11 {
                        drop(s);
                        s = reopened(&mut f);
                    }
                    let who = ["eve", "fay", "gus"][k % 3];
                    let mut o = JoinOptions::new();
                    if key_sent {
                        o = o.device(format!("{who} laptop"));
                    }
                    // one that dropped comes back as a client does, the old connection still there
                    if let ("drops", Some(j)) = (end, last[k % 3]) {
                        o = o.replacing(j.wire_id);
                        if let (true, Some(l)) = (key_sent, j.lease) {
                            o = o.reclaim(l);
                        }
                    }
                    let j = s.join_with(person(who), Stay::Held, &o).unwrap();
                    assert!(j.shared_writer, "row: {what}: visit {k}: {j:?}");
                    write(&s, j.conn, 0, &format!("{who} {k}\n"), &what);
                    last[k % 3] = Some(j);
                    match end {
                        "leaves" => assert!(s.leave(j.conn).unwrap()),
                        "releases" => assert!(s.release(j.conn).unwrap()),
                        _ => {}
                    }
                    f.advance(25 * 3_600_000);
                }
                assert_eq!(owned(&f), 4, "row: {what}: not one writer more");
                let c = joined(&s, "eve");
                assert_eq!(blamed(&s, c, &what), 36 + 4, "row: {what}");
            }
        }
    }
}

/// An own replica can't share (its replica writes as its ID too): it has a writer of its own past the
/// cap, counted, and the host hears of the cap as ever.
#[test]
fn an_own_replica_has_a_writer_of_its_own_past_the_cap() {
    for col in cols() {
        let what = format!("{col:?}");
        let f = fx("shared-replica", capped(4));
        let s = f.make(&key("a.md"), b"# T\n", col);
        filled(&s, &what);
        let j = s.join(agent("rep").own_replica(), Stay::Held).unwrap();
        assert!(!j.shared_writer, "row: {what}");
        write(&s, j.conn, 0, "rep\n", &what);
        assert_eq!(owned(&f), 5, "row: {what}");
        assert_eq!(made_under(&s).first(), Some(&j.client), "row: {what}");
    }
}

/// What D1 reads to tell people apart: nothing in a doc with room, however many edit it; in a full
/// one, one read for an edit, and one question for each change in the word it touches, never for the
/// rest of a long line.
#[test]
fn only_a_full_doc_reads_authors_and_only_for_the_words_touched() {
    use crate::store::AUTHORS_READ;
    let asked = |f: &mut dyn FnMut()| {
        AUTHORS_READ.with(|n| n.set((0, 0)));
        f();
        AUTHORS_READ.with(std::cell::Cell::get)
    };
    for col in cols() {
        for (cap, name) in [(0, "room"), (4, "full")] {
            let what = format!("{col:?}, {name}");
            let f = fx("shared-reads", capped(cap));
            let s = f.make(&key("a.md"), b"# T\n", col);
            let [cy, dee] = filled(&s, &what);
            let n = asked(&mut || {
                // one long line of 400 words, in turns
                for k in 0..400 {
                    write(&s, if k % 2 == 0 { cy } else { dee }, 0, "word ", &what);
                }
            });
            if cap == 0 {
                assert_eq!(n, (0, 0), "row: {what}: no read");
            }
            let n = asked(&mut || {
                write(&s, cy, 1_004, "s", &what);
            });
            let want = if cap == 0 { (0, 0) } else { (1, 1) };
            assert_eq!(n, want, "row: {what}: one word of one change");
        }
    }
}

/// A doc whose log was compacted into its snapshot, and opened again: whose a shared character is
/// is still read from its change (the changes and their clocks stay for the doc's life, only the log
/// goes). One's own word stays one's own; another's becomes one's own when one types in it, and the
/// space after it stays theirs, being no part of a word; blame names each of them; an erasure finds
/// all of the erased person's text. All as where everybody has a writer of their own.
#[test]
fn after_a_compaction_shared_text_is_still_each_persons() {
    twins("shared-compacted", |f, col, what| {
        f.config.unload_compact_entries = 1;
        let c = f.config.clone();
        f.restart(c);
        let s = f.make(&key("a.md"), b"# T\n", col);
        let [cy, dee] = filled(&s, what);
        let gone = joined(&s, GONE);
        write(&s, dee, 0, "dee\n", what);
        write(&s, cy, 0, "apple ", what);
        write(&s, gone, 6, "pear ", what);
        write(&s, cy, 11, "plum ", what);
        write(&s, gone, 16, "fig\n", what);
        let before = chars(&s);
        for who in ["ada", "bob", "bot", "cy", "dee", GONE] {
            assert_eq!(s.kick(who).unwrap(), 1, "control: {what}: {who} was here");
        }
        drop(s);
        f.advance(f.config.idle_unload_ms);
        assert_eq!(f.mgr.unload_idle().unwrap(), 1, "control: {what}: unloaded");
        let s = reopened(f);
        let left = s.status().unwrap().log_entries;
        assert_eq!(left == 0, !col.native(), "control: {what}: {left} log rows");
        assert_eq!(chars(&s), before, "row: {what}: who wrote what");
        // her own word goes on as hers, letter by letter; his becomes hers
        let cy = joined(&s, "cy");
        let typed = write(&s, cy, 5, "s", what);
        let cs = chars(&s);
        assert!(
            cs[0].2 < Some(typed) && cs[5].2 == Some(typed),
            "row: {what}: her word keeps its letters: {:?}",
            &cs[..6]
        );
        write(&s, cy, 11, "s", what);
        let t = text(&s, cy);
        assert_eq!(t[..22], *"apples pears plum fig\n", "control: {what}");
        let whose = |him: &str, when: &str| {
            let each = [(0, 12, "cy"), (12, 1, him), (13, 5, "cy"), (18, 4, him)];
            for (at, n, who) in each {
                let part = &t[at..at + n];
                assert_eq!(by(&s, at, n), [who], "row: {what}: {when}: {part:?}");
            }
        };
        whose(GONE, "before the erasure");
        let mut out = format!("{:?}", chars(&s));
        // and an erasure reaches what he typed before the compaction
        let own = joined(&s, "own");
        let who = PurgeScope::Participant {
            pid: GONE.into(),
            pseudonym: PSEUDONYM.into(),
        };
        s.purge(own, PurgeRequest::new(who)).unwrap();
        whose(PSEUDONYM, "after it");
        out.push_str(&format!("{:?}", chars(&s)));
        assert!(
            in_store(f, &[GONE]).is_empty(),
            "row: {what}: the store names him nowhere"
        );
        out
    });
}

/// A doc that has a hundred writers when its host turns sharing on (a cap of one), and off again. A
/// thousand people who come meanwhile add no writer; the hundred keep their names and, back on their
/// device, the writer they had; and off again, the next newcomer has a writer of their own, with
/// everybody's text still under their name.
#[test]
fn a_doc_with_a_hundred_writers_is_set_to_one_and_back() {
    for col in cols() {
        let what = format!("{col:?}");
        let mut f = fx("shared-hundred", capped(0));
        let cap = |f: &mut Fx, cap: usize| {
            f.restart(capped(cap));
            f.mgr.open(Arc::new(MD), &key("a.md"), None).unwrap()
        };
        let dev = |who: &str| JoinOptions::new().device(format!("{who}'s laptop"));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let mut had = Vec::new();
        for k in 0..99 {
            let who = format!("old{k}");
            let j = s.join_with(person(&who), Stay::Held, &dev(&who)).unwrap();
            write(&s, j.conn, 0, &format!("{who} one\n"), &what);
            had.push(j.client);
            assert!(s.release(j.conn).unwrap());
        }
        assert_eq!(owned(&f), 100, "control: {what}");
        drop(s);
        let s = cap(&mut f, 1);
        for k in 0..1_000 {
            let who = format!("new{k}");
            let j = s.join_with(person(&who), Stay::Held, &dev(&who)).unwrap();
            assert!(j.shared_writer, "row: {what}: {who} shares");
            write(&s, j.conn, 0, &format!("{who} here\n"), &what);
            s.leave(j.conn).unwrap();
        }
        for k in [0, 50, 98] {
            let who = format!("old{k}");
            let j = s.join_with(person(&who), Stay::Held, &dev(&who)).unwrap();
            assert!(!j.shared_writer, "row: {what}: {who} has their own");
            assert_eq!(j.client, had[k], "row: {what}: {who}'s own writer");
            write(&s, j.conn, 0, &format!("{who} two\n"), &what);
            assert!(s.release(j.conn).unwrap());
        }
        assert_eq!(owned(&f), 100, "row: {what}: not one writer more");
        let c = joined(&s, "cy");
        assert_eq!(blamed(&s, c, &what), 1 + 99 + 1_000 + 3, "row: {what}");
        write(&s, c, 0, "cy here\n", &what);
        drop(s);
        let s = cap(&mut f, 0);
        let j = s.join(person("zoe"), Stay::Held).unwrap();
        assert!(!j.shared_writer, "row: {what}: off again");
        write(&s, j.conn, 0, "zoe here\n", &what);
        assert_eq!(owned(&f), 101, "row: {what}: a writer of her own");
        // cy's word is still hers, though nobody shares any more
        let cy = joined(&s, "cy");
        let typed = write(&s, cy, 16, "s", &what);
        let cs = chars(&s);
        assert!(
            cs[12].2 < Some(typed) && cs[16].2 == Some(typed),
            "row: {what}: {:?}",
            &cs[9..17]
        );
        assert_eq!(blamed(&s, cy, &what), 1 + 99 + 1_000 + 3 + 2, "row: {what}");
    }
}

/// The engine switch to the native engine (it goes one way) of a doc on the standard engine whose
/// people share a writer: who wrote each character is the same after it, one's own word stays one's
/// own, an erasure still finds its text, and nobody who shares is given a writer of their own.
#[cfg(feature = "native")]
#[test]
fn the_engine_switch_keeps_who_wrote_shared_text() {
    let whose = |s: &Session| -> Vec<(char, Option<String>, Option<String>)> {
        let all = chars(s).into_iter();
        all.map(|c| (c.0, c.1, c.3)).collect()
    };
    {
        let start = Col::Yrs;
        let what = format!("from {start:?}");
        let mut f = fx("shared-switch", capped(4));
        let k = key("a.md");
        let s = f.make(&k, b"# T\n", start);
        let [cy, _] = filled(&s, &what);
        let gone = joined(&s, GONE);
        for (c, at, t) in [
            (cy, 0, "apple "),
            (gone, 6, "pear "),
            (cy, 11, "plum "),
            (gone, 16, "fig\n"),
        ] {
            write(&s, c, at, t, &what);
        }
        // a word put back by an undo is its first author's still
        let cut = Hunk {
            start: 0,
            end: 5,
            insert: String::new(),
        };
        edit(&s, cy, vec![cut]);
        assert!(matches!(
            s.undo(cy, 1).unwrap(),
            UndoOutcome::Applied { .. }
        ));
        let want = whose(&s);
        // who owns writers, each name once: a switch gives each owned one a fresh one beside it
        let owners = |f: &Fx| -> std::collections::BTreeSet<String> {
            let all = f.store.clients_of(f.id(&k)).unwrap().into_iter();
            all.map(|(_, who)| who).collect()
        };
        let (had, names) = (owned(&f), owners(&f));
        drop(s);
        {
            let hop = 0;
            let what = format!("{what}, hop {hop}");
            let opts = SwitchOptions::new();
            let done = f.mgr.switch_to_native(Arc::new(MD), &k, "own", &opts);
            assert!(!done.unwrap().already, "control: {what}");
            let s = reopened(&mut f);
            assert_eq!(
                s.is_native_for_tests().unwrap(),
                !start.native(),
                "control: {what}"
            );
            assert_eq!(whose(&s), want, "row: {what}: who wrote what");
            let cy = joined(&s, "cy");
            let typed = write(&s, cy, 5, "s", &what);
            let cs = chars(&s);
            assert!(
                cs[0].2 < Some(typed) && cs[5].2 == Some(typed),
                "row: {what}: her own word: {:?}",
                &cs[..6]
            );
            assert_eq!(owners(&f), names, "row: {what}: nobody who shares owns one");
            let now = owned(&f);
            let most = had * (hop + 2);
            assert!(now <= most, "row: {what}: {now} owned, {had} before");
            drop(s);
            f.mgr.confirm_switch(&k, "own").unwrap();
        }
        let s = reopened(&mut f);
        let own = joined(&s, "own");
        let who = PurgeScope::Participant {
            pid: GONE.into(),
            pseudonym: PSEUDONYM.into(),
        };
        s.purge(own, PurgeRequest::new(who)).unwrap();
        let t = text(&s, own);
        let at = t.find("pear").expect("control: his word");
        assert_eq!(by(&s, at, 5), [PSEUDONYM], "row: {what}: erased");
        assert_eq!(by(&s, 0, 6), ["cy"], "row: {what}: hers is untouched");
    }
}

/// A store that stops without a clean close once a week for a year, a person typing after each: a
/// native doc has one shared writer more for each stop (its line is never continued there), a
/// standard one the same all year. Printed: what the year costs an open.
#[test]
fn a_year_of_weekly_stops_adds_a_shared_writer_a_stop_on_native_alone() {
    for col in cols() {
        let what = format!("{col:?}");
        let f = fx("shared-year", capped(1));
        let s = f.make(&key("a.md"), b"# T\n", col);
        let c = joined(&s, "cy");
        write(&s, c, 0, "cy 0\n", &what);
        let mut held = (f.store.clone(), None, s);
        for week in 1..=52 {
            // as a killed process leaves it: copied while it is open, and opened
            let to = f.dir.join(format!("week{week}.redb"));
            fs::write(&to, held.0.file_bytes_for_tests().unwrap()).unwrap();
            let store = Arc::new(DocStore::open(&to).unwrap());
            let m = manager(&store, &f.host, f.config.clone());
            let t = std::time::Instant::now();
            let s = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
            if week % 26 == 0 || week == 1 {
                println!("MEASURE {what}: week {week}: opens in {:?}", t.elapsed());
            }
            let c = joined(&s, "cy");
            write(&s, c, 0, &format!("cy {week}\n"), &what);
            drop(std::mem::replace(&mut held, (store, Some(m), s)));
        }
        let (store, _, s) = &held;
        let writers = made_under(s).len();
        println!("MEASURE {what}: {writers} writers after the year, the import's one of them");
        let want = if col.native() { 54 } else { 2 };
        assert_eq!(writers, want, "row: {what}: after 52 stops");
        let id = store.find(&key("a.md")).unwrap().unwrap();
        assert_eq!(store.clients_of(id).unwrap().len(), 1, "row: {what}");
        assert_eq!(blamed(s, joined(s, "eve"), &what), 54, "row: {what}");
    }
}

// ---------------------------------------------------------------------------------------------
// An older kit in between (tools/n1/n1.sh node-shared)

fn n1_out() -> PathBuf {
    PathBuf::from(std::env::var("K2MB_N1_OUT").expect("K2MB_N1_OUT"))
}

/// `name` in `$K2MB_N1_OUT`, as a host with a cap of four opens it.
fn n1_open(name: &str) -> (Arc<DocStore>, SessionManager) {
    let store = DocStore::open(n1_out().join(name)).expect("row: this build opens it");
    let store = Arc::new(store);
    let host = Arc::new(H {
        now: AtomicU64::new(1_900_000_000_000),
        events: std::sync::Mutex::new(Vec::new()),
    });
    let m = manager(&store, &host, capped(4));
    (store, m)
}

/// A full doc where two people share, for an older kit to open: `shared.redb`, the shared writer in
/// `shared.writer`.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-shared"]
fn n1_shared_producer() {
    let _ = fs::remove_file(n1_out().join("shared.redb"));
    let (store, m) = n1_open("shared.redb");
    let s = m.open(Arc::new(MD), &key("a.md"), Some(b"# T\n")).unwrap();
    filled(&s, "producer");
    // each change under the shared writer: its version, its connection's id, its author
    let ids = |who: &str| {
        let j = s.join(person(who), Stay::Held).unwrap();
        assert!(j.shared_writer, "control: {who} shares");
        (j.conn, j.wire_id)
    };
    let ((cy, cy_id), (gone, gone_id)) = (ids("cy"), ids(GONE));
    let from = s.status().unwrap().version;
    let made = [
        (write(&s, cy, 0, "apple ", "producer"), cy_id, "cy"),
        (write(&s, gone, 6, "pear\n", "producer"), gone_id, GONE),
        (write(&s, cy, 0, "cy one\n", "producer"), cy_id, "cy"),
    ];
    let lines = made.map(|(v, id, who)| format!("{v} {id} {who}\n"));
    fs::write(
        n1_out().join("shared.ids"),
        format!("{from}\n{}", lines.concat()),
    )
    .unwrap();
    let id = store.find(&key("a.md")).unwrap().unwrap();
    let rows = store.shared_rows_for_tests(id, None);
    assert_eq!(rows.len(), 1, "control: one shared writer");
    fs::write(n1_out().join("shared.writer"), rows[0].1.to_string()).unwrap();
    drop(s);
    m.release().unwrap();
    println!("N1-SHARED produced: the shared writer is {}", rows[0].1);
}

/// After the older kit: `shared.redb`, where people typed, and `erased.redb`, its copy, where it
/// erased one of the two who shared.
#[test]
#[ignore = "N-1: tools/n1/n1.sh node-shared"]
fn n1_shared_after() {
    let shared = fs::read_to_string(n1_out().join("shared.writer")).unwrap();
    let shared: u64 = shared.trim().parse().unwrap();
    for name in ["shared.redb", "erased.redb"] {
        let (store, m) = n1_open(name);
        let id = store.find(&key("a.md")).unwrap().unwrap();
        let owners = store.clients_of(id).unwrap();
        assert!(
            owners.iter().all(|(c, _)| *c != shared),
            "row: {name}: the older kit gave the shared writer to nobody: {owners:?}"
        );
        assert!(
            owners.iter().any(|(_, o)| o == "eve"),
            "control: {name}: somebody new typed there"
        );
        let s = m.open(Arc::new(MD), &key("a.md"), None).unwrap();
        let t = || text(&s, joined(&s, "cy"));
        let at = t().find("apple").expect("control: the line is there");
        let his = match name {
            "shared.redb" => GONE,
            _ => PSEUDONYM,
        };
        assert_eq!(by(&s, at, 5), ["cy"], "row: {name}: her word");
        assert_eq!(by(&s, at + 6, 4), [his], "row: {name}: his word");
        // they go on under the one they shared, and D1 knows each one's own word
        let j = s.join(person("fay"), Stay::Held).unwrap();
        assert!(j.shared_writer, "control: {name}: full");
        let v = write(&s, j.conn, 0, "fay here\n", name);
        let rows = store.shared_rows_for_tests(id, None);
        assert!(
            rows.len() == 1 && rows[0].1 == shared,
            "row: {name}: the same shared writer: {rows:?}"
        );
        let under = s.char_blame(ROOT).unwrap()[0].client;
        assert_eq!(under, shared, "row: {name}: under it, v{v}");
        let cy = joined(&s, "cy");
        let at = t().find("apple").unwrap();
        let typed = write(&s, cy, at + 5, "s", name);
        let cs = chars(&s);
        assert!(
            cs[at].2 < Some(typed) && cs[at + 5].2 == Some(typed),
            "row: {name}: her own word stays her own: {:?}",
            &cs[at..at + 6]
        );
        // an erasure here finds what he typed before the older kit
        if name == "shared.redb" {
            let own = joined(&s, "own");
            let who = PurgeScope::Participant {
                pid: GONE.into(),
                pseudonym: PSEUDONYM.into(),
            };
            s.purge(own, PurgeRequest::new(who)).unwrap();
            assert_eq!(by(&s, at + 7, 4), [PSEUDONYM], "row: {name}: erased");
        }
        let found = store.scan_for(&[GONE.as_bytes()]).unwrap();
        assert!(found.is_empty(), "row: {name}: the store names him nowhere");
        drop(s);
        m.release().unwrap();
        println!("N1-SHARED {name}: the shared writer {shared} goes on; every name right");
    }
}

// ---------------------------------------------------------------------------------------------
// What it costs (measurements, printed; run alone, in release)

/// The middle of `t`, in microseconds.
fn median(mut t: Vec<std::time::Duration>) -> f64 {
    t.sort_unstable();
    t[t.len() / 2].as_secs_f64() * 1e6
}

/// An edit in a full doc beside the same in a doc with room, the window full of connection marks, and
/// where the difference comes from: two people in turns, each on a line of their own (a mark each
/// time, nobody's word touched); one person going on in their own word (no mark, the own-text rule
/// asks); two in turns inside one word (both). Commits are grouped, so the disk's wait doesn't hide
/// the difference; and each waiting, the default. The measures part runs it once small
/// (`MEASURE_SMALL`): grouped commits only, a tenth of the edits.
#[test]
#[ignore = "a measurement: alone, in release, run by name; the measures part once, small: tools/tests/full.sh"]
fn turns_cost() {
    let small = crate::differential::small();
    let (fill, rounds) = if small { (120, 200) } else { (1_200, 2_000) };
    let commits = [
        crate::store::CommitDurability::grouped(64, 10_000).unwrap(),
        crate::store::CommitDurability::Immediate,
    ];
    let commits = &commits[..if small { 1 } else { 2 }];
    // what it is, whether two take turns, what is typed, how often a new line starts
    let kinds = [
        ("turns, a line each", true, "a\n"),
        ("one person's own word", false, "a"),
        ("turns inside one word", true, "a"),
    ];
    for col in cols() {
        for &commit in commits {
            for (kind, turns, t) in kinds {
                // in turns between the two docs, so a busy machine slows both
                let docs = [0, 4].map(|cap| {
                    let mut c = capped(cap);
                    c.undo_depth = 50;
                    let f = fx("shared-cost", c);
                    f.store.set_commit_durability(commit).unwrap();
                    let s = f.make(&key("a.md"), b"# T\n", col);
                    let who = filled(&s, "cost");
                    (f, s, who)
                });
                for (_, s, [cy, dee]) in &docs {
                    for k in 0..fill {
                        write(s, if k % 2 == 0 { *cy } else { *dee }, 0, "word ", "cost");
                    }
                }
                let mut took = [(); 2].map(|()| Vec::new());
                for k in 0..rounds {
                    for (n, (_, s, [cy, dee])) in docs.iter().enumerate() {
                        let c = if turns && k % 2 == 0 { *cy } else { *dee };
                        let h = vec![ins(0, if k % 10 == 9 { "\n" } else { t })];
                        let at = std::time::Instant::now();
                        edit(s, c, h);
                        took[n].push(at.elapsed());
                    }
                }
                let [room, full] = took.map(median);
                println!(
                    "MEASURE {kind}, {col:?} {commit:?}: room {room:.1} us, full {full:.1} us, \
                     {:+.1} us, {:+.1}%",
                    full - room,
                    (full / room - 1.0) * 100.0
                );
            }
        }
    }
}

/// Blame of 100,000 characters by fifty people in 5,000 changes, under one shared writer and with a
/// writer each: time, and what it looked up. The measures part runs it once small
/// (`MEASURE_SMALL`): 500 changes, 3 blames.
#[test]
#[ignore = "a measurement: alone, in release, run by name; the measures part once, small: tools/tests/full.sh"]
fn blame_cost_of_fifty_people_under_one_writer() {
    use crate::store::BLAME_READ;
    let small = crate::differential::small();
    let (changes, runs) = if small { (500, 3) } else { (5_000, 15) };
    for col in cols() {
        let mut texts = Vec::new();
        for cap in [0, 1] {
            let mut c = capped(cap);
            c.participants_max = 64;
            let f = fx("shared-blame", c);
            let grouped = crate::store::CommitDurability::grouped(1_000, 10_000).unwrap();
            f.store.set_commit_durability(grouped).unwrap();
            let s = f.make(&key("a.md"), b"# T\n", col);
            let who: Vec<ConnId> = (0..50).map(|k| joined(&s, &format!("p{k}"))).collect();
            let mut at = 0;
            for k in 0..changes {
                // two words and a line's end now and then, one after another
                let t = format!(
                    "{:>9} {:>9}{}",
                    k,
                    k * 7,
                    if k % 4 == 3 { '\n' } else { ' ' }
                );
                write(&s, who[(k * 17) % 50], at, &t, "blame");
                at += t.len();
            }
            s.blame(who[0], ROOT, None).unwrap(); // the map is built
            let mut took = Vec::new();
            let mut read = (0, 0);
            for _ in 0..runs {
                BLAME_READ.with(|n| n.set((0, 0)));
                let t = std::time::Instant::now();
                let b = s.blame(who[0], ROOT, None).unwrap();
                took.push(t.elapsed());
                read = BLAME_READ.with(std::cell::Cell::get);
                // a line's end every fourth change, and the title's line
                assert_eq!(b.lines.len(), changes / 4 + 1, "control");
            }
            let b = s.blame(who[0], ROOT, None).unwrap().lines;
            texts.push(
                b.into_iter()
                    .map(|l| (l.text, l.author))
                    .collect::<Vec<_>>(),
            );
            println!(
                "MEASURE blame {col:?} cap {cap}: {at} characters, {:.0} us, {} runs and {} changes \
                 looked up",
                median(took),
                read.0,
                read.1
            );
        }
        assert_eq!(texts[0], texts[1], "row: {col:?}: the same blame");
    }
}

/// A doc a thousand people have typed in, one after another, all under one writer (a cap of one)
/// and with a writer each: what one keystroke then costs, and one blame. The measures part runs it
/// once small (`MEASURE_SMALL`): a hundred people, a tenth of the keystrokes, 3 blames.
#[test]
#[ignore = "a measurement: alone, in release, run by name; the measures part once, small: tools/tests/full.sh"]
fn what_a_thousand_people_under_one_writer_cost() {
    let small = crate::differential::small();
    let (people, keys, runs) = if small {
        (100, 200, 3)
    } else {
        (1_000, 2_000, 15)
    };
    for col in cols() {
        let docs = [0, 1].map(|cap| {
            let f = fx("shared-thousand", capped(cap));
            let grouped = crate::store::CommitDurability::grouped(64, 10_000).unwrap();
            f.store.set_commit_durability(grouped).unwrap();
            let s = f.make(&key("a.md"), b"# T\n", col);
            for k in 0..people {
                let c = joined(&s, &format!("p{k}"));
                for n in 0..5 {
                    write(&s, c, 0, &format!("p{k} line {n}\n"), "cost");
                }
                s.leave(c).unwrap();
            }
            let c = [joined(&s, "cy"), joined(&s, "dee")];
            s.blame(c[0], ROOT, None).unwrap(); // the map is built
            (f, s, c)
        });
        let mut took = [(); 2].map(|()| Vec::new());
        for k in 0..keys {
            for (n, (_, s, c)) in docs.iter().enumerate() {
                let t = std::time::Instant::now();
                edit(
                    s,
                    c[k % 2],
                    vec![ins(0, if k % 10 == 9 { "\n" } else { "a" })],
                );
                took[n].push(t.elapsed());
            }
        }
        let [own, shared] = took.map(median);
        println!(
            "MEASURE thousand {col:?} keystroke: own {own:.1} us, shared {shared:.1} us, {:+.1}%",
            (shared / own - 1.0) * 100.0
        );
        let mut took = [(); 2].map(|()| Vec::new());
        for _ in 0..runs {
            for (n, (_, s, c)) in docs.iter().enumerate() {
                let t = std::time::Instant::now();
                let b = s.blame(c[0], ROOT, None).unwrap();
                took[n].push(t.elapsed());
                // five lines each, a line's end every tenth keystroke, and the title's line
                assert_eq!(b.lines.len(), people * 5 + keys / 10 + 1, "control");
            }
        }
        let [own, shared] = took.map(median);
        println!(
            "MEASURE thousand {col:?} blame: own {own:.0} us, shared {shared:.0} us, {:+.1}%; \
             writers owned {} and {}",
            (shared / own - 1.0) * 100.0,
            owned(&docs[0].0),
            owned(&docs[1].0)
        );
    }
}

/// A native doc's erasure by the owner, the first change under the shared writer, lands in the
/// store, and then the session finds the doc out of step with it and loads it again: the session
/// keeps that it landed. Told once, with it; the shared writer's row written once; the next
/// changes under it told nothing and write no row. Plant `purge-shared-told-after-the-check` (the
/// purge's record kept only after the check, as it was) caught at "told once".
#[cfg(feature = "native")]
#[test]
fn an_erasure_that_landed_before_a_failure_is_the_shared_writers_once() {
    landed_before_a_failure("an erasure");
}

/// [`an_erasure_that_landed_before_a_failure_is_the_shared_writers_once`] for an edit by cy, the
/// first change under the shared writer. Plant `commit-shared-told-after-the-check` (a change's
/// record kept only on its success, as it was) caught at "told once".
#[cfg(feature = "native")]
#[test]
fn an_edit_that_landed_before_a_failure_is_the_shared_writers_once() {
    landed_before_a_failure("an edit");
}

/// The two rows above: `arm` is "an erasure" or "an edit".
#[cfg(feature = "native")]
fn landed_before_a_failure(arm: &str) {
    use crate::session::live::FAIL_NEXT_COMMITTED;
    use crate::store::SHARED_PUTS;
    let what = format!("Native: {arm}");
    let f = fx("shared-landed", capped(4));
    let s = f.make(&key("a.md"), b"# T\n", Col::Native);
    // the doc at its cap (the import and three writers of their own), with text ada took out
    // under her own writer: a native purge has deleted bytes to erase, so it commits a change
    let ada = joined(&s, "ada");
    write(&s, ada, 0, "ada first\n", &what);
    let cut = Hunk {
        start: 0,
        end: 4,
        insert: String::new(),
    };
    edit(&s, ada, vec![cut]);
    for who in ["bob", "bot"] {
        let c = joined(&s, who);
        write(&s, c, 0, &format!("{who} first\n"), &what);
    }
    let [cy, dee] = ["cy", "dee"].map(|who| joined(&s, who));
    let none = s.shared_writer_for_tests().unwrap().is_none();
    assert!(none, "control: {what}: nobody shared yet");
    f.host.events.lock().unwrap().clear();
    SHARED_PUTS.with(|c| c.set(0));
    FAIL_NEXT_COMMITTED.with(|c| c.set(true));
    // an erasure is an owner's, who shares too; an edit cy's
    let first = match arm {
        "an erasure" => "own",
        _ => "cy",
    };
    let own = joined(&s, "own");
    let failed = match arm {
        "an erasure" => {
            let who = PurgeScope::Participant {
                pid: "ada".into(),
                pseudonym: "user-9".into(),
            };
            s.purge(own, PurgeRequest::new(who)).is_err()
        }
        _ => put(&s, cy, 0, "cy\n").is_err(),
    };
    // an edit is refused, out of step; a purge that committed goes on (purge-finish)
    let refused = arm != "an erasure";
    assert_eq!(failed, refused, "control: {what}: refused, out of step");
    assert!(
        !FAIL_NEXT_COMMITTED.with(std::cell::Cell::get),
        "control: {what}: the check met the failure"
    );
    write(&s, dee, 0, "dee\n", &what);
    write(&s, cy, 0, "cy again\n", &what);
    let evs = std::mem::take(&mut *f.host.events.lock().unwrap());
    let told: Vec<(String, bool)> = evs
        .into_iter()
        .filter_map(|e| match e {
            AuditEvent::WriterShared { pid, first, .. } => Some((pid, first)),
            _ => None,
        })
        .collect();
    assert_eq!(
        told,
        [(first.to_owned(), true)],
        "row: {what}: told once, with the first"
    );
    assert_eq!(
        SHARED_PUTS.with(std::cell::Cell::get),
        1,
        "row: {what}: the shared writer's row written once"
    );
}

/// An undo planned off the lock by one who shares, while another who shares writes (cap 1): the
/// plan is made with the writer the doc holds for them, the shared one, whose next element the
/// other's change moves (carried through as anybody's change is, when clear of the plan's
/// windows: `undo_rebuild_tests::sharers_change_is_carried_not_planned_again`); it puts back the
/// text it took out, as that person's, and the other's line stays. (Planned with the person's
/// own client, a handle the doc never holds, the plan's next element never moved and the plan
/// was carried as if nothing had landed.)
#[test]
fn an_undo_planned_off_the_lock_by_one_who_shares_while_another_writes() {
    for col in cols() {
        let what = format!("{col:?}, cap 1");
        let mut c = capped(1);
        c.undo_plan_locked_max = 0;
        c.undo_check_every = 0;
        let f = fx("shared-plan-off", c);
        let s = f.make(&key("a.md"), b"# T\n", col);
        let pat = joined(&s, "pat");
        let bob = joined(&s, "bob");
        let line = "pat's line\n";
        write(&s, pat, 4, line, &what);
        let gone = Edit::Text {
            root: ROOT.into(),
            hunks: vec![Hunk {
                start: 4,
                end: 4 + line.len(),
                insert: String::new(),
            }],
        };
        s.edit(pat, vec![gone], None).unwrap();
        let s2 = s.clone();
        let landed = move || {
            let e = Edit::Text {
                root: ROOT.into(),
                hunks: vec![ins(0, "bob's line\n")],
            };
            s2.edit(bob, vec![e], None).unwrap();
        };
        let out = crate::differential::with_undo_plan_hook(landed, || s.undo(pat, 1)).unwrap();
        assert!(
            matches!(out, UndoOutcome::Applied { .. }),
            "row: {what}: the undo applies: {out:?}"
        );
        let want = format!("bob's line\n# T\n{line}");
        assert_eq!(
            text(&s, pat),
            want,
            "row: {what}: pat's line back, bob's kept"
        );
        let at = "bob's line\n# T\n".len();
        assert_eq!(
            by(&s, at, line.len()),
            ["pat"],
            "row: {what}: the line put back is pat's"
        );
    }
}
