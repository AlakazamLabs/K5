//! What a text edit works out from the lines it touches, each against the whole-text way it
//! replaced (kept here and nowhere else): random texts and random edits, with every ending,
//! every edge of the text, characters outside the BMP, combining marks and words longer than a
//! block of the text's index. The answers are the same; only the characters read differ.

use std::collections::BTreeMap;

use super::summary;
use crate::session::awareness;
use crate::session::position::{self, LineRange};
use crate::text::diff::{self, Hunk};
use crate::text::live::LiveText;
use crate::text::myers;

/// SplitMix64.
pub(super) struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n.max(1) as u64) as usize
    }
}

const PIECES: [&str; 18] = [
    "\n",
    "\n",
    "\r\n",
    "\r",
    "a",
    "word",
    "two words",
    "é",
    "e\u{301}",
    "😀",
    "𝒳y",
    " ",
    "  ",
    ",",
    "\t",
    "x_1",
    "日本",
    "\u{200d}",
];

/// A random text of up to `most` pieces; now and then a word longer than a block.
pub(super) fn text(r: &mut Rng, most: usize) -> String {
    let mut s = String::new();
    for _ in 0..r.below(most + 1) {
        s.push_str(PIECES[r.below(PIECES.len())]);
    }
    if r.below(12) == 0 {
        let at = boundary(&s, r.below(s.len() + 1));
        s.insert_str(at, &"long".repeat(2_300 + r.below(400)));
    }
    s
}

pub(super) fn boundary(s: &str, mut at: usize) -> usize {
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Canonical random hunks on `s`: one to four, at its edges too.
pub(super) fn hunks(r: &mut Rng, s: &str) -> Vec<Hunk> {
    let mut at: Vec<usize> = Vec::new();
    for _ in 0..2 * (1 + r.below(4)) {
        let p = match r.below(8) {
            0 => 0,
            1 => s.len(),
            // near another one: hunks in one line, or touching
            2 | 3 if !at.is_empty() => at[r.below(at.len())] + r.below(6),
            _ => r.below(s.len() + 1),
        };
        at.push(boundary(s, p.min(s.len())));
    }
    at.sort_unstable();
    let mut out = Vec::new();
    for p in at.chunks(2) {
        let end = if r.below(2) == 0 { p[0] } else { p[1] };
        let insert = if r.below(4) == 0 {
            String::new()
        } else {
            text(r, 3)
        };
        if p[0] == end && insert.is_empty() {
            continue;
        }
        // two insertions at one place aren't canonical
        if out.last().is_some_and(|h: &Hunk| p[0] <= h.end) {
            continue;
        }
        out.push(Hunk {
            start: p[0],
            end,
            insert,
        });
    }
    out
}

/// What the cases drawn covered: a row that never met one of these checked less than it says.
#[derive(Default)]
pub(super) struct Met(BTreeMap<&'static str, u64>);

impl Met {
    pub fn case(&mut self, s: &str, hs: &[Hunk]) {
        let new = diff::apply(s, hs);
        let joins = |h: &Hunk| s[h.start..h.end].contains('\n') && !h.insert.contains('\n');
        let lone = |t: &str| t.replace("\r\n", "").contains('\r');
        for (what, met) in [
            ("crlf", s.contains("\r\n")),
            ("lone cr", lone(s)),
            ("no final break", !s.is_empty() && !s.ends_with('\n')),
            ("a final break", s.ends_with('\n')),
            ("empty before", s.is_empty()),
            ("empty after", new.is_empty()),
            ("at the start", hs[0].start == 0),
            ("at the end", hs[hs.len() - 1].end == s.len()),
            ("several hunks", hs.len() > 1),
            ("lines joined", hs.iter().any(joins)),
            ("a line split", hs.iter().any(|h| h.insert.contains('\n'))),
            (
                "a break typed last",
                hs[hs.len() - 1].insert.ends_with('\n'),
            ),
            ("outside the bmp", new.contains('😀') || new.contains('𝒳')),
            ("a combining mark", new.contains('\u{301}')),
            ("a long word", new.len() > 9_000),
        ] {
            *self.0.entry(what).or_default() += u64::from(met);
        }
    }
    pub fn all(&self) {
        println!("LINE-WORK cases met: {:?}", self.0);
        for (what, n) in &self.0 {
            assert!(*n >= 10, "control: {what}: {n} cases");
        }
        assert_eq!(self.0.len(), 15, "control: every kind counted");
    }
}

const CASES: usize = 4_000;

/// [`summary::changed_lines`] as it was: every line break before the edit counted.
fn changed_lines_walked(after: &str, hunks: &[Hunk]) -> Vec<LineRange> {
    let newlines = |b: &[u8]| b.iter().filter(|&&c| c == b'\n').count();
    let a = after.as_bytes();
    let mut out: Vec<LineRange> = Vec::new();
    let (mut delta, mut counted, mut line) = (0isize, 0usize, 1usize);
    for h in hunks {
        let ns = (h.start as isize + delta) as usize;
        let ne = ns + h.insert.len();
        delta += h.insert.len() as isize - (h.end - h.start) as isize;
        line += newlines(&a[counted..ns]);
        counted = ns;
        let last = match ne > ns {
            true => line + newlines(&a[ns..ne - 1]),
            false => line,
        };
        match out.last_mut() {
            Some(prev) if prev.last + 1 >= line => prev.last = prev.last.max(last),
            _ => out.push(LineRange {
                root: "t".into(),
                first: line,
                last,
            }),
        }
    }
    out
}

/// [`summary::line_counts`] as it was: each group of hunks' lines, whole, through the line diff.
fn line_counts_walked(before: &str, after: &str, hunks: &[Hunk]) -> (usize, usize) {
    let next = |p: usize| before.as_bytes()[p..].iter().position(|&c| c == b'\n');
    let line_end = |p: usize| next(p).map_or(before.len(), |k| p + k + 1);
    // groups of hunks over disjoint line spans: (old start, old end, shift before, own shift)
    let mut groups: Vec<(usize, usize, isize, isize)> = Vec::new();
    let mut delta = 0isize;
    for h in hunks {
        let s = before[..h.start].rfind('\n').map_or(0, |k| k + 1);
        let e = line_end(if h.end > h.start { h.end - 1 } else { h.start });
        let grow = h.insert.len() as isize - (h.end - h.start) as isize;
        match groups.last_mut() {
            Some(g) if s < g.1 => {
                g.1 = g.1.max(e);
                g.3 += grow;
            }
            _ => groups.push((s, e, delta, grow)),
        }
        delta += grow;
    }
    let (mut added, mut removed) = (0, 0);
    // One work budget for the whole count, so it is deterministic and O(input) (see text/myers.rs).
    let mut budget = myers::Budget::for_input(before.len() + after.len());
    for (s, e, d0, d) in groups {
        let old = &before[s..e];
        let new = &after[(s as isize + d0) as usize..(e as isize + d0 + d) as usize];
        for c in myers::diff(&diff::lines(old), &diff::lines(new), &mut budget) {
            added += c.new.len();
            removed += c.old.len();
        }
    }
    (added, removed)
}

/// [`awareness::line_span`] as it was: the text's lines counted, then read to the first and the last.
fn line_span_walked(text: &str, first: usize, last: usize) -> Option<(usize, usize, usize)> {
    let count = position::line_count(text);
    if first == 0 || first > last || first > count {
        return None;
    }
    let last = last.min(count);
    let s = position::line_start(text, first)?;
    let e = position::line_end_from(text, position::line_start(text, last)?);
    Some((s, e, last))
}

/// The bytes of the lines an edit touched, from its hunks, are the ones counting the whole
/// text's lines gives. `MPC_BETA_PLANT=edited-span-takes-next-line` (a break typed last read as
/// the next line's) fails at the span.
#[test]
fn the_edited_span_is_the_whole_texts() {
    let (mut r, mut met, mut n) = (Rng(1), Met::default(), 0);
    while n < CASES {
        let s = text(&mut r, 40);
        let hs = hunks(&mut r, &s);
        if hs.is_empty() {
            continue;
        }
        met.case(&s, &hs);
        let before = LiveText::from(s);
        let after = LiveText::from(diff::apply(&before, &hs));
        let lines = changed_lines_walked(&after, &hs);
        let (first, last) = (
            lines.iter().map(|l| l.first).min().unwrap(),
            lines.iter().map(|l| l.last).max().unwrap(),
        );
        let (a, b, _) = line_span_walked(&after, first, last).unwrap();
        assert_eq!(
            summary::edited_span(&after, &hs),
            Some((a, b)),
            "row: the span of lines {first}..={last}, case {n}: {hs:?}"
        );
        assert_eq!(
            summary::line_counts(&before, &after, &hs),
            line_counts_walked(&before, &after, &hs),
            "row: the lines added and removed, case {n}: {hs:?}"
        );
        n += 1;
    }
    met.all();
}

/// D1's widening from the edit's own lines is the whole text's, for every token rule a pack can
/// give and any owners. `MPC_BETA_PLANT=widening-window-starts-at-hunk` (the window cut at the
/// hunk, so the word before it isn't seen) fails at the hunks.
#[test]
fn the_widening_is_the_whole_texts() {
    use crate::text::lines::{authored_hunks, authored_near, Tokens};
    let (mut r, mut met, mut n, mut widened) = (Rng(2), Met::default(), 0, 0);
    while n < CASES {
        let s = text(&mut r, 40);
        let hs = hunks(&mut r, &s);
        if hs.is_empty() {
            continue;
        }
        met.case(&s, &hs);
        // whose each character is: runs of a few, anyone's
        let seed = r.below(usize::MAX);
        let owned = |at: usize| (at / 5).wrapping_mul(seed | 1) >> 7 & 3 == 0;
        let tokens = [Tokens::Words, Tokens::Code, Tokens::Cells, Tokens::Chars][n % 4];
        let whole = authored_hunks(&s, &hs, tokens, &owned);
        widened += u64::from(whole != hs);
        assert_eq!(
            authored_near(&s, &hs, tokens, &owned),
            whole,
            "row: the widened hunks, case {n}, {tokens:?}: {hs:?}"
        );
        n += 1;
    }
    println!("LINE-WORK widened {widened} of {n}");
    assert!(widened > 500, "control: {widened} cases widened");
    met.all();
}

/// A text edited again and again, its index carried through every change: its line numbers and
/// UTF-16 places are the ones reading it from the top gives, and its index is its text's counted
/// afresh. `MPC_BETA_PLANT=utf16-counts-scalars` (a character outside the BMP counted as one
/// unit) fails at the UTF-16 places; `MPC_BETA_PLANT=block-keeps-deleted` (a deleted line break
/// left in its block) fails at the debug check every edited text passes (`text/live.rs`).
#[test]
fn the_index_gives_the_whole_texts_counts() {
    let (mut r, mut met, mut n, mut blocks) = (Rng(3), Met::default(), 0, 0);
    while n < CASES {
        // long texts too: many blocks, cut and joined as they grow and shrink
        let most = if r.below(8) == 0 { 9_000 } else { 40 };
        let mut live: LiveText = text(&mut r, most).into();
        for _ in 0..8 {
            let hs = hunks(&mut r, &live);
            if hs.is_empty() {
                continue;
            }
            met.case(&live, &hs);
            let units = |at: usize| live[..at].encode_utf16().count() as u32;
            let mut counts = live.counts();
            for at in hs.iter().flat_map(|h| [h.start, h.end]) {
                assert_eq!(
                    counts.utf16(at),
                    units(at),
                    "row: the UTF-16 units before byte {at}, case {n}"
                );
            }
            let after = live.edited(&hs);
            assert_eq!(
                summary::changed_lines("t", &after, &hs),
                changed_lines_walked(&after, &hs),
                "row: the changed lines, case {n}: {hs:?}"
            );
            assert_eq!(after.index_holds(), Some(true), "row: the index, case {n}");
            assert!(
                after.index_bytes() * 100 <= after.len() + 64 * 100,
                "row: at most 1% of the text and one block: {} bytes for {}",
                after.index_bytes(),
                after.len()
            );
            blocks = blocks.max(after.index_bytes() / 12);
            live = after;
            n += 1;
        }
    }
    println!("LINE-WORK most blocks {blocks}");
    assert!(blocks >= 8, "control: texts of many blocks: {blocks}");
    met.all();
}

/// The lines a note, a claim and a last edit name, and where lines start, from the index: what
/// reading the text from the top gives, for texts edited again and again and for any lines and
/// bytes asked, past the end too. `MPC_BETA_PLANT=line-starts-at-its-break` (a line starting at the
/// break before it) fails at the lines' bytes.
#[test]
fn the_lines_of_a_span_are_the_whole_texts() {
    let (mut r, mut met, mut n, mut none) = (Rng(4), Met::default(), 0, 0);
    while n < CASES {
        let most = if r.below(8) == 0 { 9_000 } else { 40 };
        let mut live: LiveText = text(&mut r, most).into();
        for _ in 0..4 {
            let hs = hunks(&mut r, &live);
            if hs.is_empty() {
                continue;
            }
            met.case(&live, &hs);
            live = live.edited(&hs);
            let count = position::line_count(&live);
            assert_eq!(live.line_count(), count, "row: the lines, case {n}");
            for _ in 0..4 {
                let (first, last) = (r.below(count + 2), r.below(count + 3));
                let was = line_span_walked(&live, first, last);
                none += u64::from(was.is_none());
                assert_eq!(
                    awareness::line_span(&live, first, last),
                    was,
                    "row: the bytes of lines {first}..={last} of {count}, case {n}"
                );
                let (s, e) = (r.below(live.len() + 3), r.below(live.len() + 3));
                let (s, e) = (s.min(e), s.max(e));
                let line = |at| position::line_of(&live, at);
                let lines = |l: LineRange| (l.first, l.last);
                assert_eq!(
                    lines(awareness::span_lines("t", &live, s, e)),
                    (line(s), line(e)),
                    "row: the lines of bytes {s}..{e}, case {n}"
                );
                // a last edit's: never the empty line after a final break
                let most = count - usize::from(live.ends_with('\n'));
                let first = line(s).min(most);
                let edited = (!live.is_empty()).then(|| (first, line(e).clamp(first, most)));
                assert_eq!(
                    awareness::edit_span_lines("t", &live, s, e).map(lines),
                    edited,
                    "row: the edited lines of bytes {s}..{e}, case {n}"
                );
            }
            n += 1;
        }
    }
    assert!(
        none > 100,
        "control: lines the text hasn't asked for: {none}"
    );
    met.all();
}
