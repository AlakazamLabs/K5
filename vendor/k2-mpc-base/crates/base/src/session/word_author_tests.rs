//! Whose a word is after someone else's change in it. A change is never built from another
//! person's word: it takes the word whole, so undo and "who wrote this" never split one. That
//! stops at [`WORD_REACH`] characters: in a file without spaces the whole file is one word, and
//! a typed character is then that character's author's alone.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::line_work_tests::{hunks, text, Met, Rng};
use super::*;
use crate::doc::Edit;
use crate::store::{DocKey, DocStore};
use crate::text::diff::{self, Hunk};
use crate::text::lines::{authored_hunks, authored_hunks_reach, authored_near, Tokens, WORD_REACH};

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

#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &crate::NativeDocId) -> Option<crate::NativeKeys> {
        let at = |label: &[u8]| crate::hash::sha256(&[label, &id.bytes()[..]].concat());
        Some(crate::NativeKeys::new(at(b"digest"), at(b"secret")))
    }
}

/// Every engine this build has: whether it is the native one.
pub(super) fn engines() -> &'static [bool] {
    match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    }
}

/// Every engine this build has (whether it is the native one), each with a writer for everybody (cap
/// 0) and with everybody but the import sharing one (cap 1): who wrote is the same question both ways,
/// read off the change where nobody owns the writer.
fn engines_and_caps() -> Vec<(bool, usize)> {
    let natives: &[bool] = match cfg!(feature = "native") {
        true => &[false, true],
        false => &[false],
    };
    let all = natives.iter().flat_map(|n| [(*n, 0), (*n, 1)]);
    all.collect()
}

/// An empty doc on one engine under the token rule `tokens`, with ann and bea in it.
pub(super) struct Fx {
    pub dir: PathBuf,
    pub mgr: SessionManager,
    pub s: Arc<Session>,
    pub ann: ConnId,
    pub bea: ConnId,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = self.mgr.release();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fx {
    pub fn new(native: bool, tokens: Tokens) -> Self {
        Self::with(native, tokens, |_| ())
    }
    /// [`Self::new`] at writers cap `cap`.
    fn at_cap(native: bool, cap: usize, tokens: Tokens) -> Self {
        Self::with(native, tokens, |c| c.writers_max = cap)
    }
    /// The same under the configuration as `set` leaves it.
    pub fn with(native: bool, tokens: Tokens, set: impl Fn(&mut Config)) -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let name = format!("k2mb-wordauthor-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ws")).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let root = dir.join("ws");
        std::fs::write(root.join("d.json"), "").unwrap();
        let store = Arc::new(DocStore::open(dir.join("docs.redb")).unwrap());
        let mut config = Config {
            edit_rate_per_s: 1_000_000,
            edit_burst: 1_000_000,
            native_beta: cfg!(feature = "native"),
            ..Config::default()
        };
        set(&mut config);
        let mgr = SessionManager::new(store, Arc::new(H(AtomicU64::new(1_000_000))), config);
        #[cfg(feature = "native")]
        let mgr = mgr.with_native_keys(Arc::new(Keys));
        #[allow(unused_mut)]
        let mut opts = OpenOptions::new();
        #[cfg(feature = "native")]
        if native {
            opts = opts.engine(DocEngine::Native);
        }
        let _ = native;
        let key = DocKey {
            space: "ws".into(),
            path: "d.json".into(),
        };
        let pack = TextFilePack::new("markdown", 16 << 20).with_tokens(tokens);
        let s = mgr.open_file_with(Arc::new(pack), &key, &root.join("d.json"), &root, &opts);
        let s = s.unwrap();
        let join = |pid: &str| {
            let who = Participant::new(pid, pid, "#123456", ParticipantKind::Person, "tab");
            s.join(who, Stay::Held).unwrap().conn
        };
        let (ann, bea) = (join("ann"), join("bea"));
        Fx {
            dir,
            mgr,
            s,
            ann,
            bea,
        }
    }
    pub fn edit(&self, c: ConnId, start: usize, end: usize, insert: &str) {
        let hunks = vec![Hunk {
            start,
            end,
            insert: insert.into(),
        }];
        let root = ROOT.to_owned();
        let r = self.s.edit(c, vec![Edit::Text { root, hunks }], None);
        r.unwrap();
    }
    /// Who each character is from, `a` ann's, `b` bea's (or the bot's), `f` a save of the file's and
    /// `?` anybody else's or nobody's, as runs.
    pub fn whose(&self) -> Vec<(char, usize)> {
        let all = self.s.authors_for_tests(ROOT).unwrap();
        let who = |pid: &str| match pid {
            EXTERNAL_PID => 'f',
            "ann" => 'a',
            "bea" | "bot" => 'b',
            // anybody else, or nobody: never in a row's want, so the row's own compare fails on it
            _ => '?',
        };
        all.iter().map(|(p, n)| (who(p), *n)).collect()
    }
}

/// One line of 1M characters without a space, ann's. Bea types a character into it, pastes, takes
/// characters out and replaces some: each time exactly what she wrote is hers and everything else
/// is still ann's, live, loaded again from the store, and after a cut (the native engine's), on
/// every engine. `MPC_BETA_PLANT=word-reach-unbounded` (the limit left out) fails at the typed
/// character: the whole file is hers. `authors-by-the-writer` (who wrote read by the writer's owner
/// alone) fails at cap 1 at "ann's file is hers": nobody owns the writer she shares.
#[test]
fn a_character_typed_in_a_file_without_spaces_is_one_character() {
    const N: usize = 1_000_000;
    for (native, cap) in engines_and_caps() {
        let f = Fx::at_cap(native, cap, Tokens::Words);
        f.edit(f.ann, 0, 0, &"{\"k\":1},".repeat(N / 8));
        // with a writer each, the setup; where everybody shares, already who wrote it is the
        // question: the writer is nobody's, so her change says she did
        let what = if cap == 0 { "control" } else { "row" };
        assert_eq!(
            f.whose(),
            [('a', N)],
            "{what}: native={native} cap={cap}: ann's file is hers"
        );
        let paste = "[\"pasted\",2],";
        let at = N / 2;
        let mut want = vec![];
        let steps: [(&str, usize, usize, &str); 4] = [
            ("types a character", at, at, "7"),
            ("pastes", at + 1_000, at + 1_000, paste),
            ("deletes", at + 5_000, at + 5_040, ""),
            ("replaces", at + 9_000, at + 9_010, "true"),
        ];
        for (k, (how, start, end, insert)) in steps.into_iter().enumerate() {
            f.edit(f.bea, start, end, insert);
            let p = paste.len();
            want = match k {
                0 => vec![('a', at), ('b', 1), ('a', N - at)],
                1 => vec![
                    ('a', at),
                    ('b', 1),
                    ('a', 999),
                    ('b', p),
                    ('a', N - at - 999),
                ],
                2 => vec![
                    ('a', at),
                    ('b', 1),
                    ('a', 999),
                    ('b', p),
                    ('a', N - at - 1_039),
                ],
                _ => {
                    // from the paste to where the four new ones are
                    let before = 9_000 - 1_000 - p;
                    let rest = N - at - 1_039 - before - 10;
                    let head = [('a', at), ('b', 1), ('a', 999), ('b', p)];
                    let tail = [('a', before), ('b', 4), ('a', rest)];
                    head.into_iter().chain(tail).collect()
                }
            };
            assert_eq!(
                f.whose(),
                want,
                "row: native={native} cap={cap}: bea {how}, live"
            );
            f.s.reload_for_tests().unwrap();
            let back = f.whose();
            assert_eq!(
                back, want,
                "row: native={native} cap={cap}: bea {how}, reloaded"
            );
        }
        assert_eq!(
            f.s.cut_for_tests(),
            native,
            "control: the native doc is cut"
        );
        assert_eq!(
            f.whose(),
            want,
            "row: native={native} cap={cap}: after the cut"
        );
        f.s.reload_for_tests().unwrap();
        let back = f.whose();
        assert_eq!(
            back, want,
            "row: native={native} cap={cap}: from the checkpoint"
        );
    }
}

/// A whole text written with one character typed in a file without spaces: by a person's or an
/// agent's `write`, `write --base`, and a save of the file by another program. Each goes through
/// the same rule, and the one character is the writer's.
#[test]
fn a_whole_text_written_with_one_change_is_that_change() {
    const N: usize = 100_000;
    for (native, cap) in engines_and_caps() {
        let f = Fx::at_cap(native, cap, Tokens::Words);
        f.edit(f.ann, 0, 0, &"{\"k\":1},".repeat(N / 8));
        let text = || f.s.read(f.ann).unwrap().text_by_root[0].1.to_string();
        let with = |at: usize| format!("{}7{}", &text()[..at], &text()[at..]);
        f.s.replace_text(f.bea, ROOT, &with(N / 2)).unwrap();
        let want = [('a', N / 2), ('b', 1), ('a', N / 2)];
        assert_eq!(f.whose(), want, "row: native={native} cap={cap}: write");
        let base = f.s.read(f.bea).unwrap().version;
        f.s.write_base(f.bea, ROOT, base, &with(1_000)).unwrap();
        let want = [('a', 1_000), ('b', 1), ('a', N / 2 - 1_000)];
        assert_eq!(
            f.whose()[..3],
            want,
            "row: native={native} cap={cap}: write --base"
        );
        f.s.flush(f.ann).unwrap();
        std::fs::write(f.dir.join("ws").join("d.json"), with(500)).unwrap();
        let got = f.s.file_changed().unwrap();
        let taken = matches!(got, DiskCheck::Ingested { .. });
        assert!(taken, "control: the save is taken: {got:?}");
        let want = [('a', 500), ('f', 1), ('a', 500), ('b', 1)];
        assert_eq!(
            f.whose()[..4],
            want,
            "row: native={native} cap={cap}: a save of the file"
        );
    }
}

/// The limit itself: a word of 127 and 128 characters is taken whole by a change at its end, one
/// of 129 not at all; a change inside a word is limited on each side, and a word too long on one
/// side is left whole, its short side too. Between two words, each side goes by its own.
#[test]
fn a_word_is_taken_whole_up_to_the_limit() {
    assert_eq!(WORD_REACH, 128, "control: the lengths below");
    let words = |n: usize| ('a', n);
    for (native, cap) in engines_and_caps() {
        let case_of =
            |rule, text: &str, at: usize, typed: &str, want: &[(char, usize)], how: &str| {
                let f = Fx::at_cap(native, cap, rule);
                f.edit(f.ann, 0, 0, text);
                f.edit(f.bea, at, at, typed);
                assert_eq!(
                    f.whose(),
                    want,
                    "row: native={native} cap={cap} {rule:?}: {how}"
                );
            };
        let case = |text: &str, at: usize, typed: &str, want: &[(char, usize)], how: &str| {
            case_of(Tokens::Words, text, at, typed, want, how)
        };
        // every rule a pack can have goes through the one limit
        let rules = [
            (Tokens::Words, " "),
            (Tokens::Code, "."),
            (Tokens::Cells, ","),
        ];
        let sizes = [127usize, 128, 129];
        for ((rule, gap), n) in rules.iter().flat_map(|r| sizes.map(|n| (*r, n))) {
            let t = format!("one{gap}{}{gap}two", "x".repeat(n));
            let whole = [words(4), ('b', n + 1), words(4)];
            let alone = [words(4 + n), ('b', 1), words(4)];
            let want = if n <= WORD_REACH { whole } else { alone };
            case_of(
                rule,
                &t,
                4 + n,
                "y",
                &want,
                &format!("a word of {n}, at its end"),
            );
            let alone = [words(4), ('b', 1), words(n + 4)];
            let want = if n <= WORD_REACH { whole } else { alone };
            case_of(
                rule,
                &t,
                4,
                "y",
                &want,
                &format!("a word of {n}, at its start"),
            );
        }
        let t = format!("one {} two", "x".repeat(256));
        let whole = [words(4), ('b', 257), words(4)];
        case(&t, 4 + 128, "y", &whole, "128 on each side");
        let t = format!("one {} two", "x".repeat(210));
        let alone = [words(4 + 200), ('b', 1), words(10 + 4)];
        case(
            &t,
            4 + 200,
            "y",
            &alone,
            "200 and 10: the word is left whole",
        );
        // a space typed in it: the long half is left, the short one joins what was typed
        let split = [words(4 + 200), ('b', 3 + 10), words(4)];
        case(
            &t,
            4 + 200,
            "y z",
            &split,
            "two words now, one within the limit",
        );
    }
}

/// Under the limit nothing changes: the authors of ordinary text and code are what the rule
/// without a limit gives, for every token rule, and reading only what a hunk can reach gives the
/// same as reading the whole text. Over it, a word is left whole.
#[test]
fn words_under_the_limit_keep_the_old_rule() {
    let (mut r, mut met, mut n) = (Rng(5), Met::default(), 0);
    let (mut under, mut over, mut widened) = (0, 0, 0);
    while n < 6_000 {
        let s = text(&mut r, 40);
        let hs = hunks(&mut r, &s);
        if hs.is_empty() {
            continue;
        }
        met.case(&s, &hs);
        let seed = r.below(usize::MAX);
        let owned = |at: usize| (at / 5).wrapping_mul(seed | 1) >> 7 & 3 == 0;
        let tokens = [Tokens::Words, Tokens::Code, Tokens::Cells, Tokens::Chars][n % 4];
        let new = diff::apply(&s, &hs);
        let (mut longest, mut run, mut last) = (0, 1, None);
        for c in new.chars() {
            run = match last.replace(c) {
                Some(a) if tokens.joins(a, c) => run + 1,
                _ => 1,
            };
            longest = longest.max(run);
        }
        let unlimited = authored_hunks_reach(&s, &hs, tokens, &owned, usize::MAX);
        let now = authored_hunks(&s, &hs, tokens, &owned);
        let near = authored_near(&s, &hs, tokens, &owned);
        assert_eq!(near, now, "row: read near the hunks, case {n}, {tokens:?}");
        if longest <= WORD_REACH {
            assert_eq!(
                now, unlimited,
                "row: the authors, case {n}, {tokens:?}: {hs:?}"
            );
            widened += u64::from(now != hs);
            under += 1;
        } else {
            over += u64::from(now != unlimited);
        }
        n += 1;
    }
    println!("WORD-AUTHORS under={under} widened={widened} over_and_different={over}");
    assert!(
        under > 3_000 && widened > 500,
        "control: {under}, {widened}"
    );
    assert!(
        over > 100,
        "row: words over the limit are left whole: {over}"
    );
    met.all();
}

/// In a word past the limit each person's characters are their own: bea's undo takes back her character
/// and no more, and ann's undo of the word, typed in since, conflicts and changes nothing.
#[test]
fn undo_in_a_word_past_the_limit_never_takes_anothers_text() {
    let long = "x".repeat(400);
    for (native, cap) in engines_and_caps() {
        let typed = || {
            let f = Fx::at_cap(native, cap, Tokens::Words);
            f.edit(f.ann, 0, 0, &long);
            f.edit(f.bea, 200, 200, "7");
            f
        };
        let text = |f: &Fx| f.s.read(f.ann).unwrap().text_by_root[0].1.to_string();
        let f = typed();
        f.s.undo(f.bea, 1).unwrap();
        assert_eq!(text(&f), long, "row: native={native} cap={cap}: bea's undo");
        assert_eq!(
            f.whose(),
            [('a', 400)],
            "row: native={native} cap={cap}: still ann's"
        );
        let f = typed();
        let got = f.s.undo(f.ann, 1).unwrap();
        let conflicts = matches!(got, UndoOutcome::Conflicts { .. });
        assert!(
            conflicts,
            "row: native={native} cap={cap}: ann's undo: {got:?}"
        );
        let both = format!("{}7{}", &long[200..], &long[200..]);
        assert_eq!(
            text(&f),
            both,
            "row: native={native} cap={cap}: nothing changed"
        );
        let want = [('a', 200), ('b', 1), ('a', 200)];
        assert_eq!(
            f.whose(),
            want,
            "row: native={native} cap={cap}: each their own"
        );
    }
}

/// Chinese and Japanese put no blanks between words, so every character is a word: someone who types
/// one into another person's paragraph is the author of that one. `MPC_BETA_PLANT=script-by-blanks`
/// (a word only between blanks) gives them the whole paragraph.
#[test]
fn a_character_typed_in_a_japanese_paragraph_is_one_character() {
    let was = "委員会は月曜日に提案の全文を確認し、金曜日までに二つの変更を求めた。";
    let n = was.chars().count();
    for &native in engines() {
        let f = Fx::new(native, Tokens::Words);
        f.edit(f.ann, 0, 0, &format!("{was}\n"));
        let at = was.find("全文").unwrap();
        let before = was[..at].chars().count();
        f.edit(f.bea, at, at, "新");
        let want = [('a', before), ('b', 1), ('a', n - before + 1)];
        assert_eq!(f.whose(), want, "row: native={native}: typed");
        f.edit(f.bea, at, at + "新全".len(), "本");
        let want = [('a', before), ('b', 1), ('a', n - before)];
        assert_eq!(f.whose(), want, "row: native={native}: replaced");
        f.s.reload_for_tests().unwrap();
        assert_eq!(f.whose(), want, "row: native={native}: reloaded");
    }
}
