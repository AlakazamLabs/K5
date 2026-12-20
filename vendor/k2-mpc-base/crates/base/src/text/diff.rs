//! Text diff to minimal edits.
//!
//! An edit (CLI verb, external file change, restore) arrives as "old text -> new text".
//! [`hunks`] turns that into the smallest set of replacements, so the CRDT only touches
//! what changed and concurrent typing elsewhere (even in the same line) survives:
//!
//! 1. trim the common prefix and suffix, to the character (agent edits are usually local);
//! 2. a line diff of the middle;
//! 3. inside each changed group of lines, trim again to the character, then:
//!    - a character diff when the region is only insertions or only deletions
//!      ("bc" -> "1bc2" is two insertions, not a replace);
//!    - otherwise a word diff. A char diff of "brown" -> "red" keeps the shared "r" and
//!      splits the change in two, which merges badly ("rEDown").
//!
//! `hunks` is a pure function of its input: the three-way merge relies on two diffs of the
//! same text being identical. So the diffs are bounded by counted work, never by a clock:
//! one `Budget` per call, `BUDGET_BASE + BUDGET_PER_BYTE * (old.len() + new.len())` units
//! (see `text/myers.rs`), shared by the line diff and every region's char and word diff,
//! so the worst case is O(input) work. When it runs out the result is still a correct diff,
//! just a coarser one, and the same one every time.
//!
//! Ties (several minimal diffs) are broken the same way every time: the common prefix is
//! trimmed first, so a change inside a repeated run sits after the run's shared start; inside
//! the middle, Myers' bisect decides. `tie_break_is_pinned` fixes the choice (undo spec D2).

use super::lines::{is_mark, stands_alone};
use super::myers::{self, Budget, Change};

/// Replace `old[start..end]` (byte offsets, on char boundaries) with `insert`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub start: usize,
    pub end: usize,
    pub insert: String,
}

impl Hunk {
    pub fn is_insertion(&self) -> bool {
        self.start == self.end
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HunkError {
    #[error("hunk {index} is out of order or overlaps the previous one")]
    Order { index: usize },
    #[error("hunk {index} is out of range or not on a character boundary")]
    Range { index: usize },
    #[error("hunk {index} changes nothing")]
    Empty { index: usize },
}

/// Above this, a changed group of lines is replaced whole instead of word-diffed.
const WORD_DIFF_MAX: usize = 64 * 1024;

/// The minimal hunks turning `old` into `new`: sorted, non-overlapping, never empty.
pub fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    hunks_with(old, new, false, (0, 0), false)
}

/// [`hunks`], with the line diff made on whole lines: the common prefix and suffix are
/// trimmed to line boundaries of both texts before it (each changed group is still trimmed
/// to the character), so lines that share a start or an end are never paired one shifted.
pub fn line_hunks(old: &str, new: &str) -> Vec<Hunk> {
    hunks_with(old, new, true, (0, 0), false)
}

/// [`line_hunks`] of two texts known to share their first `same.0` bytes and their last `same.1`
/// (either may count bytes of the other's share too): the same hunks, with only the rest compared.
pub(crate) fn line_hunks_past(old: &str, new: &str, same: (usize, usize)) -> Vec<Hunk> {
    hunks_with(old, new, true, same, false)
}

/// The outside-save merge's sides (v0.9.7): [`line_hunks`], its pure line insertions and
/// deletions slid to line boundaries where they can be ([`super::lines::align_insertions`],
/// [`super::lines::align_deletions`]), then every hunk grown to whole lines
/// ([`super::lines::to_whole_lines`]): it starts at a line start, ends at a line start or at
/// the end of the text, and writes whole lines (its text ends with "\n" unless it runs to the
/// end). Two changes in one line are one hunk; changes of different lines stay apart where
/// they only meet at a line start. Deterministic, valid, and gives `new`; [`hunks`] and
/// [`line_hunks`] are unchanged.
pub fn whole_line_hunks(old: &str, new: &str) -> Vec<Hunk> {
    whole_line_hunks_past(old, new, (0, 0))
}

/// [`whole_line_hunks`] of two texts known to share their first `same.0` bytes and their last
/// `same.1`: the same hunks, with only the rest compared.
pub(crate) fn whole_line_hunks_past(old: &str, new: &str, same: (usize, usize)) -> Vec<Hunk> {
    use super::lines;
    let h = line_hunks_past(old, new, same);
    let h = lines::align_deletions(old, lines::align_insertions(old, h));
    lines::to_whole_lines(old, &h)
}

/// `hunks` (whole changed lines of `old`) as the changes inside them: the text a block of lines
/// keeps stays in place, with its author and whatever sits on it. Each block is compared word by
/// word ([`units`]), up to 64 KiB of it and while `budget` lasts ([`save_budget`], one for a whole
/// save, its blocks in order); a block past either is one hunk, less the words it starts and ends
/// with in both texts. A piece kept between two changes stays only when [`worth_keeping`], so a
/// rewritten paragraph doesn't become a scatter of kept letters and short words.
///
/// **A hunk takes whole words, each with the blanks after it**, never a part of one: someone else's
/// deletion of a word, made meanwhile, meets all of the word or none, so the two can't leave half of
/// it or join its neighbours.
///
/// The result gives the same text, and each of its hunks lies inside one of `hunks`. **For a text
/// already decided only**: a merge's sides are whole lines, made without this.
pub(crate) fn changes_inside(old: &str, hunks: &[Hunk], budget: &mut Budget) -> Vec<Hunk> {
    if left_out() {
        return trim_hunks(old, hunks);
    }
    let mut out = Vec::new();
    for h in hunks {
        let (was, now) = (&old[h.start..h.end], h.insert.as_str());
        // the changed lines, by line here and each changed block by word below
        text_work!(walked, (was.len() + now.len()) as u64);
        if crate::beta_plant::planted("second-diff-unbounded") {
            *budget = save_budget();
        }
        let mut inside = Vec::new();
        let (ol, nl) = (lines(was), lines(now));
        let (os, ns) = (offsets(&ol), offsets(&nl));
        for c in myers::diff(&ol, &nl, budget) {
            let (from, o) = (os[c.old.start], &was[os[c.old.start]..os[c.old.end]]);
            let n = &now[ns[c.new.start]..ns[c.new.end]];
            text_work!(walked, (o.len() + n.len()) as u64);
            if !budget.exhausted() {
                budget.spend(PER_BYTE * (o.len() + n.len()));
            }
            if o.len().max(n.len()) > WORD_DIFF_MAX || budget.exhausted() {
                inside.extend(trim_words(o, n, from));
            } else {
                by_words(o, n, from, &mut inside, budget);
            }
        }
        let inside = join_scraps(was, coalesce(inside));
        out.extend(inside.into_iter().map(|x| Hunk {
            start: h.start + x.start,
            end: h.start + x.end,
            ..x
        }));
    }
    out
}

/// `hunks` (a change made from a whole text, to the character, turning `old` into `new`) as what
/// others are told of it: each hunk widened to the ends of the words it touches ([`to_words`]), two
/// that share a word or come to touch joined, and inside those the words both texts keep left out. So
/// it names the words that changed and nothing beside them, and an edit on its way
/// meets all of a word or none: it can't leave half of one or join two. Whose a character is isn't
/// decided by these.
///
/// The comparison inside reads only those words, at most 64 KiB of them at a time and under a save's
/// limit of counted work ([`save_budget`]), which one write has for itself; past either, a hunk is
/// only freed of the words both its texts begin and end with.
pub(crate) fn whole_words(old: &str, new: &str, hunks: &[Hunk]) -> Vec<Hunk> {
    if hunks.is_empty() || crate::beta_plant::planted("write-told-to-the-character") {
        return hunks.to_vec();
    }
    #[cfg(any(test, feature = "differential"))]
    match crate::differential::told_mutant() {
        Some(crate::differential::ToldMutant::Characters) => return hunks.to_vec(),
        Some(crate::differential::ToldMutant::WholeLines) => {
            return super::lines::to_whole_lines(old, hunks)
        }
        None => {}
    }
    // each: from and to in `old`, from and to in `new`
    let mut spans: Vec<[usize; 4]> = Vec::with_capacity(hunks.len());
    let mut shift = 0isize;
    for (k, h) in hunks.iter().enumerate() {
        let from = (h.start as isize + shift) as usize;
        shift += h.insert.len() as isize - (h.end - h.start) as isize;
        let next = hunks.get(k + 1).map_or(old.len(), |n| n.start);
        let next = [next, (next as isize + shift) as usize];
        let mut at = [h.start, h.end, from, from + h.insert.len()];
        loop {
            // the text both share on either side, up to the changes beside this one
            let last = spans.last().map_or([0, 0], |s| [s[1], s[3]]);
            let (was, now) = (&old[last[0]..next[0]], &new[last[1]..next[1]]);
            let ((back, on), _) = to_words(&[
                (was, at[0] - last[0], at[1] - last[0]),
                (now, at[2] - last[1], at[3] - last[1]),
            ]);
            at = [at[0] - back, at[1] + on, at[2] - back, at[3] + on];
            match spans.pop() {
                Some(s) if s[1] == at[0] => at = [s[0], at[1], s[2], at[3]],
                Some(s) => {
                    spans.push(s);
                    break;
                }
                None => break,
            }
        }
        spans.push(at);
    }
    let mut budget = save_budget();
    let mut told = Vec::new();
    for [a, b, c, d] in spans {
        let (was, now) = (&old[a..b], &new[c..d]);
        budget.spend(PER_BYTE * (was.len() + now.len()));
        if was.len().max(now.len()) > WORD_DIFF_MAX || budget.exhausted() {
            told.extend(trim_words(was, now, a));
            continue;
        }
        let (ou, nu) = (units(was), units(now));
        let (os, ns) = (offsets(&ou), offsets(&nu));
        for x in myers::diff(&ou, &nu, &mut budget) {
            let (mut start, end) = (os[x.old.start], os[x.old.end]);
            let mut insert = &now[ns[x.new.start]..ns[x.new.end]];
            // text put after a word that had no blank after it, as at a line's end, or taken from there,
            // leaves that word out
            if let (Some(&o), Some(&n)) = (ou[x.old.clone()].first(), nu[x.new.clone()].first()) {
                let word = word_of(o);
                let put = o == word && x.old.len() == 1;
                let took = n == word && x.new.len() == 1;
                if word == word_of(n) && (put || took) {
                    start += word.len();
                    insert = &insert[word.len()..];
                }
            }
            told.push(Hunk {
                start: a + start,
                end: a + end,
                insert: insert.to_owned(),
            });
        }
    }
    told
}

/// The counted work [`changes_inside`] may do for one save of the file, all its blocks together.
pub(crate) const SAVE_WORK: usize = 6 << 20;

/// What reading one byte of a block costs of it, before any comparing.
const PER_BYTE: usize = 2;

/// The budget of one save.
pub(crate) fn save_budget() -> Budget {
    Budget::new(SAVE_WORK)
}

/// The hunks turning `o` (at `base`) into `n`, word by word. A word whose blanks alone changed is
/// written again with them, so a change never starts between a word and its blanks; except where
/// blanks are only put after it or only taken from it, at a line's end most often (text put after the
/// last word of a line doesn't take that word). A word past the limit ([`to_words`]) is never taken whole:
/// only its blanks are, and of a change in it only what changed.
fn by_words(o: &str, n: &str, base: usize, out: &mut Vec<Hunk>, budget: &mut Budget) {
    let (ou, nu) = (units(o), units(n));
    let (os, ns) = (offsets(&ou), offsets(&nu));
    let ow: Vec<&str> = ou.iter().map(|u| word_of(u)).collect();
    let nw: Vec<&str> = nu.iter().map(|u| word_of(u)).collect();
    let mut changes = myers::diff(&ow, &nw, budget);
    // the end of both, as a change of nothing
    changes.push(Change {
        old: ou.len()..ou.len(),
        new: nu.len()..nu.len(),
    });
    let hunk = |start: usize, end: usize, insert: &str| Hunk {
        start: base + start,
        end: base + end,
        insert: insert.to_owned(),
    };
    let (mut i, mut j) = (0, 0);
    for c in changes {
        while i < c.old.start {
            let (was, now) = (&ou[i][ow[i].len()..], &nu[j][nw[j].len()..]);
            let last = i + 1 == c.old.start;
            let long = past_reach(ow[i]);
            let put = was.is_empty() && !(last && !c.old.is_empty());
            let took = now.is_empty() && !(last && !c.new.is_empty());
            if was != now && (put || took || long) {
                out.push(hunk(os[i] + ow[i].len(), os[i + 1], now));
            } else if was != now {
                out.push(hunk(os[i], os[i + 1], nu[j]));
            }
            (i, j) = (i + 1, j + 1);
        }
        if !(c.old.is_empty() && c.new.is_empty()) {
            let (from, o) = (os[i], &o[os[i]..os[c.old.end]]);
            let n = &n[ns[j]..ns[c.new.end]];
            let mut words = ou[c.old.clone()].iter().chain(&nu[c.new.clone()]);
            let long = words.any(|u| past_reach(u));
            match long && !crate::beta_plant::planted("long-word-taken-whole") {
                true => out.extend(trim_words(o, n, base + from)),
                false => out.push(hunk(from, from + o.len(), n)),
            }
        }
        (i, j) = (c.old.end, c.new.end);
    }
}

/// `o` (at `base`) to `n` as one hunk, less the whole words both start and end with ([`to_words`]).
fn trim_words(o: &str, n: &str, base: usize) -> Option<Hunk> {
    let pre = common_prefix(o, n, 0);
    let suf = common_suffix(&o[pre..], &n[pre..], 0);
    let (oe, ne) = (o.len() - suf, n.len() - suf);
    let ((back, on), _) = to_words(&[(o, pre, oe), (n, pre, ne)]);
    let (pre, oe, ne) = (pre - back, oe + on, ne + on);
    (pre < oe || pre < ne).then(|| Hunk {
        start: base + pre,
        end: base + oe,
        insert: n[pre..ne].to_owned(),
    })
}

/// How far back from `lo` and on from `hi` the whole words lie that a change of `text[lo..hi]`
/// touches, each `(text, lo, hi)` the same change in another text (the bytes around it are shared);
/// and whether both ends were found.
///
/// A word's end is looked for at most [`super::lines::WORD_REACH`] characters off, the limit a
/// typed character's word has too. In text without blanks, as minified JSON, its punctuation counts
/// when no blank is near. A word with an end out of reach (base64, say) isn't cut at the other one:
/// the change is then what it is, to the character.
pub(crate) fn to_words(texts: &[(&str, usize, usize)]) -> ((usize, usize), bool) {
    let reach = super::lines::WORD_REACH;
    let Some(&(s, lo, hi)) = texts.first() else {
        return ((0, 0), true);
    };
    let back = s[..lo].char_indices().rev().map(|(k, _)| lo - k);
    let back: Vec<usize> = std::iter::once(0).chain(back).take(reach + 1).collect();
    let on = s[hi..].char_indices().map(|(k, c)| k + c.len_utf8());
    let on: Vec<usize> = std::iter::once(0).chain(on).take(reach + 1).collect();
    let (mut left, mut right) = (None, None);
    for may in [starts_word, parts_name] {
        let cut = |s: &str, p: usize| {
            let (a, b) = (s[..p].chars().next_back(), s[p..].chars().next());
            a.zip(b).map_or(true, |(a, b)| may(a, b))
        };
        let l = back
            .iter()
            .find(|&d| texts.iter().all(|t| cut(t.0, t.1 - d)));
        let r = on.iter().find(|&d| texts.iter().all(|t| cut(t.0, t.2 + d)));
        let one_word = |t: &(&str, usize, usize)| {
            let middle = &t.0[t.1..t.2];
            let next = middle.chars().skip(1);
            !middle.chars().zip(next).any(|(a, b)| may(a, b))
        };
        if l.is_some() != r.is_some() && texts.iter().all(one_word) {
            continue;
        }
        (left, right) = (left.or(l), right.or(r));
        if left.is_some() && right.is_some() {
            break;
        }
    }
    let found = left.is_some() && right.is_some();
    ((*left.unwrap_or(&0), *right.unwrap_or(&0)), found)
}

/// Whether `u`, a piece of [`units`], is a name longer than a word's limit.
fn past_reach(u: &str) -> bool {
    u.chars().nth(super::lines::WORD_REACH).is_some()
}

/// Whether text without blanks may be cut between `a` and `b`: not inside a name or a number, nor
/// before blanks.
fn parts_name(a: char, b: char) -> bool {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    !(b.is_whitespace() || is_mark(b) || name(a) && name(b))
}

/// `s` cut at the start of each word ([`starts_word`]): each piece is a word with the blanks after it,
/// or blanks that follow none, or a line break. A piece over [`super::lines::WORD_REACH`] characters
/// (text without blanks, as minified JSON) is cut at its punctuation too.
pub(crate) fn units(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut last: Option<char> = None;
    // (asked once: a test build reads the plant from its environment)
    let anywhere = crate::beta_plant::planted("save-cuts-inside-words");
    for (i, c) in s.char_indices() {
        if last
            .replace(c)
            .is_some_and(|a| anywhere || starts_word(a, c))
        {
            out.push(&s[start..i]);
            start = i;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    if out.iter().all(|u| u.len() <= super::lines::WORD_REACH) {
        return out;
    }
    let mut cut = Vec::with_capacity(out.len());
    for u in out {
        if !past_reach(u) {
            cut.push(u);
            continue;
        }
        let (mut start, mut last) = (0, None);
        for (i, c) in u.char_indices() {
            if last.replace(c).is_some_and(|a| parts_name(a, c)) {
                cut.push(&u[start..i]);
                start = i;
            }
        }
        cut.push(&u[start..]);
    }
    cut
}

/// Whether `a` and `b`, put side by side, are of one word.
pub(crate) fn one_word(a: char, b: char) -> bool {
    !a.is_whitespace() && !b.is_whitespace() && !starts_word(a, b)
}

/// Whether a word starts at `b` after `a`: after blanks, at and after a line break, and, in writing
/// that puts no blanks between words (Chinese, Japanese), at every character. An accent or another
/// mark goes with the character before it.
pub(crate) fn starts_word(a: char, b: char) -> bool {
    match (a, b) {
        (a, b) if is_mark(b) => a.is_whitespace(),
        ('\r', '\n') => false,
        ('\n' | '\r', _) | (_, '\n' | '\r') => true,
        (_, b) if b.is_whitespace() => false,
        (a, b) => a.is_whitespace() || stands_alone(a) || stands_alone(b),
    }
}

/// The word of a piece of [`units`], without the blanks after it (blanks or a line break alone: all).
pub(crate) fn word_of(u: &str) -> &str {
    match u.trim_end() {
        "" => u,
        w => w,
    }
}

/// Whether [`changes_inside`] is left out: the plant `second-diff-left-out`, or on this thread
/// inside [`without_second_diff`].
fn left_out() -> bool {
    #[cfg(test)]
    if LEFT_OUT.with(std::cell::Cell::get) {
        return true;
    }
    crate::beta_plant::planted("second-diff-left-out")
}

#[cfg(test)]
thread_local!(static LEFT_OUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// Run `f` with a block of changed lines only trimmed at its ends, as it was before
/// [`changes_inside`] (a row compares the two).
#[cfg(test)]
pub(crate) fn without_second_diff<R>(f: impl FnOnce() -> R) -> R {
    LEFT_OUT.with(|l| l.set(true));
    let r = f();
    LEFT_OUT.with(|l| l.set(false));
    r
}

/// Whether text kept between two changes is worth keeping in place: it holds a whole line, or a
/// word of 4 or more letters or digits and, with it, a second word or 12 letters or digits in all, or
/// 4 characters of Chinese or Japanese, where each is a word (two words, about).
/// `starts_line`: the piece starts a line.
fn worth_keeping(kept: &str, starts_line: bool) -> bool {
    let first = if starts_line { 1 } else { 2 };
    if kept.matches('\n').nth(first - 1).is_some() {
        return true;
    }
    if kept.chars().filter(|&c| stands_alone(c)).nth(3).is_some() {
        return true;
    }
    let long = |w: &str| w.chars().count() >= 4;
    let some = kept.split(|c: char| !c.is_alphanumeric()).any(long);
    some && (kept.split_whitespace().nth(1).is_some()
        || kept.chars().filter(|c| c.is_alphanumeric()).count() >= 12)
}

/// `hunks` (canonical, on `old`, which starts a line) with each pair joined whose kept text
/// between them isn't [`worth_keeping`]: that text is then written again as part of the change.
fn join_scraps(old: &str, hunks: Vec<Hunk>) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::with_capacity(hunks.len());
    for h in hunks {
        if let Some(last) = out.last_mut() {
            let kept = &old[last.end..h.start];
            let starts_line = last.end == 0 || old.as_bytes()[last.end - 1] == b'\n';
            if !worth_keeping(kept, starts_line) {
                last.insert.push_str(kept);
                last.insert.push_str(&h.insert);
                last.end = h.end;
                continue;
            }
        }
        out.push(h);
    }
    out
}

/// `same`: the bytes at the start and at the end the caller knows to be the same in both.
fn hunks_with(
    old: &str,
    new: &str,
    whole_lines: bool,
    same: (usize, usize),
    pair: bool,
) -> Vec<Hunk> {
    let (o, n) = (old.as_bytes(), new.as_bytes());
    let least = o.len().min(n.len());
    let same_pre = same.0.min(least);
    let same_suf = same.1.min(least - same_pre);
    debug_assert!(
        o[..same_pre] == n[..same_pre] && o[o.len() - same_suf..] == n[n.len() - same_suf..],
        "the bytes given as the same are the same"
    );
    let (om, nm) = (
        &o[same_pre..o.len() - same_suf],
        &n[same_pre..n.len() - same_suf],
    );
    text_work!(walked, (om.len() + nm.len()) as u64);
    if om == nm {
        return Vec::new();
    }
    let pre = common_prefix(old, new, same_pre);
    let suf = common_suffix(&old[pre..], &new[pre..], same_suf);
    let (om, nm) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    let mut out = Vec::new();
    let mut budget = Budget::for_input(old.len() + new.len());
    if !whole_lines
        && (om.is_empty() || nm.is_empty() || (!om.contains('\n') && !nm.contains('\n')))
    {
        region_hunks(om, nm, pre, &mut out, &mut budget);
    } else if whole_lines {
        // (v0.9.7: whole_lines always trims to line starts first, even when the changed
        // middle is one-sided or within a line: a text kept after the change stays kept)
        let lpre = old[..pre].rfind('\n').map_or(0, |k| k + 1);
        // the suffix from a line start of **both** texts (v0.9.7): a boundary that starts a
        // line of `old` but not of `new` would leave the middle's new text ending inside a
        // line, kept text then read as part of a change; past the first "\n" inside the
        // suffix both texts agree
        let line_start = |t: &str, p: usize| p == 0 || t.as_bytes()[p - 1] == b'\n';
        let mut lsuf = suf;
        while lsuf > 0 && !(line_start(old, old.len() - lsuf) && line_start(new, new.len() - lsuf))
        {
            let s = old.len() - lsuf;
            lsuf = old[s..].find('\n').map_or(0, |k| lsuf - (k + 1));
        }
        let (om, nm) = (&old[lpre..old.len() - lsuf], &new[lpre..new.len() - lsuf]);
        line_then_words(om, nm, lpre, &mut out, &mut budget, pair);
        if crate::beta_plant::planted("scraps-joined-for-the-merge") {
            return join_scraps(old, coalesce(out));
        }
    } else {
        line_then_words(om, nm, pre, &mut out, &mut budget, pair);
    }
    coalesce(out)
}

/// The length of a text of `len` bytes once `hunks` (on it) are applied.
pub(crate) fn grown(len: usize, hunks: &[Hunk]) -> usize {
    let written: usize = hunks.iter().map(|h| h.insert.len()).sum();
    let out: usize = hunks.iter().map(|h| h.end - h.start).sum();
    len + written - out
}

/// Whether `hunks` applied to `old` give `new`, with no copy made of either (for assertions).
pub(crate) fn gives(old: &str, hunks: &[Hunk], new: &str) -> bool {
    let (old, mut rest) = (old.as_bytes(), new.as_bytes());
    let mut at = 0;
    for h in hunks {
        for part in [&old[at..h.start], h.insert.as_bytes()] {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        }
        at = h.end;
    }
    &old[at..] == rest
}

/// Apply hunks to `old`. Panics on invalid hunks; call [`validate`] first for untrusted input.
pub fn apply(old: &str, hunks: &[Hunk]) -> String {
    text_work!(copied, old.len() as u64);
    let mut s =
        String::with_capacity(old.len() + hunks.iter().map(|h| h.insert.len()).sum::<usize>());
    let mut at = 0;
    for h in hunks {
        s.push_str(&old[at..h.start]);
        s.push_str(&h.insert);
        at = h.end;
    }
    s.push_str(&old[at..]);
    s
}

/// Check hunks against `old`: in order, non-overlapping, in range, on char boundaries, non-empty.
pub fn validate(old: &str, hunks: &[Hunk]) -> Result<(), HunkError> {
    validate_by(old.len(), |at| Ok(old.is_char_boundary(at)), hunks)
}

/// [`validate`] for a text known by its length `len` in bytes and a check of its char
/// boundaries, `boundary(at)` (asked only for `at <= len`, once a hunk's range is in order and
/// within the text), so a caller can check hunks without the whole text: the same rules, in
/// the same order, with the same [`HunkError`]s. An error of the check itself is returned as
/// it is.
pub(crate) fn validate_by<E: From<HunkError>>(
    len: usize,
    mut boundary: impl FnMut(usize) -> Result<bool, E>,
    hunks: &[Hunk],
) -> Result<(), E> {
    let mut prev_end = 0usize;
    let mut prev_insert_at = None;
    for (index, h) in hunks.iter().enumerate() {
        if h.start > h.end || h.end > len || !boundary(h.start)? || !boundary(h.end)? {
            return Err(HunkError::Range { index }.into());
        }
        if index > 0
            && (h.start < prev_end || (h.is_insertion() && prev_insert_at == Some(h.start)))
        {
            return Err(HunkError::Order { index }.into());
        }
        if h.is_insertion() && h.insert.is_empty() {
            return Err(HunkError::Empty { index }.into());
        }
        prev_insert_at = h.is_insertion().then_some(h.start);
        prev_end = h.end;
    }
    Ok(())
}

/// The bytes `a` and `b` share at their start, to a character boundary; `known` of them at least.
fn common_prefix(a: &str, b: &str, known: usize) -> usize {
    let rest = a.as_bytes()[known..].iter().zip(&b.as_bytes()[known..]);
    let n = known + rest.take_while(|(x, y)| x == y).count();
    floor_boundary(a, n)
}

/// The bytes `a` and `b` share at their end, to a character boundary; `known` of them at least, as
/// far as either goes.
fn common_suffix(a: &str, b: &str, known: usize) -> usize {
    let known = known.min(a.len()).min(b.len());
    let rest = a.as_bytes()[..a.len() - known].iter().rev();
    let rest = rest.zip(b.as_bytes()[..b.len() - known].iter().rev());
    let n = known + rest.take_while(|(x, y)| x == y).count();
    let mut n = n;
    while n > 0 && !a.is_char_boundary(a.len() - n) {
        n -= 1;
    }
    n
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// A long changed stretch of a text written whole (more than [`WORD_DIFF_MAX`] on a side), line by
/// line: the old and the new lines taken in pairs, in order, each pair compared to the word with a
/// budget of its own ([`long_line`]); the lines one side has beyond the other's, one hunk at the
/// end. A re-indented file, or a name changed on every line, so changes each line where it changed
/// and keeps the rest of it, where the stretch compared whole was one hunk over all of it (its
/// writer the author of every character). `at` is where `old`'s first line starts.
fn paired_lines(old: &[&str], new: &[&str], at: usize, out: &mut Vec<Hunk>) {
    let mut pos = at;
    for (o, n) in old.iter().zip(new) {
        // each pair with a budget of its own, and word by word where it runs out
        long_line(o, n, pos, out);
        pos += o.len();
    }
    let k = old.len().min(new.len());
    let (gone, put): (String, String) = (old[k..].concat(), new[k..].concat());
    if !gone.is_empty() || !put.is_empty() {
        out.push(Hunk {
            start: pos,
            end: pos + gone.len(),
            insert: put,
        });
    }
}

/// [`line_hunks`] for a text written whole (`write`, `sed`, a restore): a long changed stretch is
/// compared line by line, each changed line with its own (`paired_lines`), and one that is a
/// single line on a side to the word (`long_line`), where [`line_hunks`] replaces it whole. Only
/// for what a write changes: a merge's own comparisons keep [`line_hunks`].
pub fn write_hunks(old: &str, new: &str) -> Vec<Hunk> {
    hunks_with(
        old,
        new,
        true,
        (0, 0),
        !crate::beta_plant::planted("long-write-whole"),
    )
}

/// [`write_hunks`] of two texts known to share their first `same.0` bytes and their last `same.1`
/// (either may count bytes of the other's share too): the same hunks, with only the rest compared.
pub(crate) fn write_hunks_past(old: &str, new: &str, same: (usize, usize)) -> Vec<Hunk> {
    hunks_with(
        old,
        new,
        true,
        same,
        !crate::beta_plant::planted("long-write-whole"),
    )
}

fn line_then_words(
    om: &str,
    nm: &str,
    base: usize,
    out: &mut Vec<Hunk>,
    budget: &mut Budget,
    pair: bool,
) {
    let (ol, nl) = (lines(om), lines(nm));
    let (ostart, nstart) = (offsets(&ol), offsets(&nl));
    for c in myers::diff(&ol, &nl, budget) {
        let o = &om[ostart[c.old.start]..ostart[c.old.end]];
        let n = &nm[nstart[c.new.start]..nstart[c.new.end]];
        let at = base + ostart[c.old.start];
        let long = o.len() > WORD_DIFF_MAX || n.len() > WORD_DIFF_MAX;
        if pair && long && c.old.len() > 1 && c.new.len() > 1 {
            paired_lines(&ol[c.old.clone()], &nl[c.new.clone()], at, out);
        } else if pair && long && !crate::beta_plant::planted("long-line-whole") {
            long_line(o, n, at, out);
        } else {
            region_hunks(o, n, at, out, budget);
        }
    }
}

/// Lines, each with its `\n`.
pub(crate) fn lines(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

/// Characters.
fn chars(s: &str) -> Vec<&str> {
    s.char_indices()
        .map(|(i, c)| &s[i..i + c.len_utf8()])
        .collect()
}

/// Runs of whitespace and runs of everything else.
fn words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut last_ws = None;
    for (i, c) in s.char_indices() {
        let ws = c.is_whitespace();
        if last_ws.is_some_and(|l| l != ws) {
            out.push(&s[start..i]);
            start = i;
        }
        last_ws = Some(ws);
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Byte offset of each token start, plus the total at the end.
fn offsets(tokens: &[&str]) -> Vec<usize> {
    let mut v = Vec::with_capacity(tokens.len() + 1);
    let mut at = 0;
    for t in tokens {
        v.push(at);
        at += t.len();
    }
    v.push(at);
    v
}

/// A changed stretch of a text written whole that is one line on a side (past [`WORD_DIFF_MAX`]: a
/// one-line file, a paragraph without line breaks), or one pair of [`paired_lines`], compared to
/// the word with a budget of its own; where the budget runs out (many places: the comparison's work
/// grows with the places times the line), word by word in order ([`paired_words`]). Its writer is
/// the author of the words it changed there, where a long line compared whole was one hunk over all
/// of it.
fn long_line(o: &str, n: &str, at: usize, out: &mut Vec<Hunk>) {
    let mut budget = Budget::for_input(o.len() + n.len());
    let mut mine = Vec::new();
    region_hunks_within(o, n, at, &mut mine, &mut budget, usize::MAX);
    match budget.exhausted() {
        false => out.extend(mine),
        true => paired_words(o, n, at, out),
    }
}

/// How far [`paired_words`] looks on each side, in tokens, for where two texts meet again.
pub(crate) const PAIR_REACH: usize = 32;

/// How many tokens in a row [`paired_words`] needs the same on both sides to take a place as
/// where the two texts meet again: four words and their blanks, so a word or two that repeat
/// nearby ("the the") are not taken for it.
const PAIR_MEET: usize = 8;

#[cfg(test)]
thread_local! {
    static PAIRED_WORDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How often [`paired_words`] ran on this thread since the last call (a row checks its text took
/// that way).
#[cfg(test)]
pub(crate) fn take_paired_words() -> usize {
    PAIRED_WORDS.with(|c| c.replace(0))
}

/// `o` and `n` compared token by token in order ([`words`]): equal tokens are kept; at a
/// difference, the nearest place within [`PAIR_REACH`] tokens on each side where the two texts meet
/// again ([`PAIR_MEET`] tokens in a row the same, or the same rest of both) ends one hunk, the
/// tokens between replaced. Where none is within reach, the rest is one hunk. Linear in the tokens
/// (at most `PAIR_REACH²` places tried at each difference), the same text, not always the fewest
/// bytes. `at` is where `o` starts.
fn paired_words(o: &str, n: &str, at: usize, out: &mut Vec<Hunk>) {
    #[cfg(test)]
    PAIRED_WORDS.with(|c| c.set(c.get() + 1));
    let (ot, nt) = (words(o), words(n));
    let (os, ns) = (offsets(&ot), offsets(&nt));
    let meet = |i: usize, j: usize| {
        if i > ot.len() || j > nt.len() {
            return false;
        }
        let r = PAIR_MEET.min(ot.len() - i).min(nt.len() - j);
        let ends = i + r == ot.len() && j + r == nt.len();
        (r == PAIR_MEET || ends) && ot[i..i + r] == nt[j..j + r]
    };
    let mut put = |i0: usize, i1: usize, j0: usize, j1: usize| {
        if i0 < i1 || j0 < j1 {
            out.push(Hunk {
                start: at + os[i0],
                end: at + os[i1],
                insert: n[ns[j0]..ns[j1]].to_owned(),
            });
        }
    };
    let (mut i, mut j) = (0, 0);
    while i < ot.len() && j < nt.len() {
        if ot[i] == nt[j] {
            (i, j) = (i + 1, j + 1);
            continue;
        }
        // the nearest meeting place: the fewest tokens skipped on both sides together
        let found = (1..=2 * PAIR_REACH).find_map(|d| {
            (d.saturating_sub(PAIR_REACH)..=d.min(PAIR_REACH))
                .map(|a| (a, d - a))
                .find(|&(a, b)| meet(i + a, j + b))
        });
        match found {
            Some((a, b)) => {
                put(i, i + a, j, j + b);
                (i, j) = (i + a, j + b);
            }
            None => break,
        }
    }
    put(i, ot.len(), j, nt.len());
}

fn region_hunks(o: &str, n: &str, base: usize, out: &mut Vec<Hunk>, budget: &mut Budget) {
    region_hunks_within(o, n, base, out, budget, WORD_DIFF_MAX);
}

/// [`region_hunks`], each side compared to the word up to `max` bytes (longer: one hunk).
fn region_hunks_within(
    o: &str,
    n: &str,
    base: usize,
    out: &mut Vec<Hunk>,
    budget: &mut Budget,
    max: usize,
) {
    if o == n {
        return;
    }
    // Trim to the character at both edges.
    let pre = common_prefix(o, n, 0);
    let suf = common_suffix(&o[pre..], &n[pre..], 0);
    let (o, n, base) = (&o[pre..o.len() - suf], &n[pre..n.len() - suf], base + pre);
    let whole = |out: &mut Vec<Hunk>| {
        out.push(Hunk {
            start: base,
            end: base + o.len(),
            insert: n.to_owned(),
        })
    };
    if o.is_empty() || n.is_empty() || o.len() > max || n.len() > max {
        return whole(out);
    }
    let (oc, nc) = (chars(o), chars(n));
    let changes = myers::diff(&oc, &nc, budget);
    let one_sided =
        changes.iter().all(|c| c.old.is_empty()) || changes.iter().all(|c| c.new.is_empty());
    let single_token = |s: &str| !s.contains(char::is_whitespace);
    if !one_sided && single_token(o) && single_token(n) {
        return whole(out);
    }
    let (ot, nt, changes) = if one_sided {
        (oc, nc, changes)
    } else {
        let (ow, nw) = (words(o), words(n));
        let changes = myers::diff(&ow, &nw, budget);
        (ow, nw, changes)
    };
    let (ostart, nstart) = (offsets(&ot), offsets(&nt));
    out.extend(changes.into_iter().map(|Change { old, new }| Hunk {
        start: base + ostart[old.start],
        end: base + ostart[old.end],
        insert: n[nstart[new.start]..nstart[new.end]].to_owned(),
    }));
}

/// `h` (on `old`) trimmed to the characters it changes: the common prefix and suffix of the
/// text it deletes and the text it inserts are left out (prefix first, never past a character
/// boundary). `None` when nothing is left (it would write what is already there). Applying
/// the result gives the same text; its range lies within `h`'s.
pub fn trim_hunk(old: &str, h: &Hunk) -> Option<Hunk> {
    let del = &old[h.start..h.end];
    let ins = h.insert.as_str();
    let pre: usize = del
        .chars()
        .zip(ins.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let (del, ins) = (&del[pre..], &ins[pre..]);
    let suf: usize = del
        .chars()
        .rev()
        .zip(ins.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let (start, end) = (h.start + pre, h.end - suf);
    let insert = &ins[..ins.len() - suf];
    (start != end || !insert.is_empty()).then(|| Hunk {
        start,
        end,
        insert: insert.to_owned(),
    })
}

/// Every hunk of `hunks` (on `old`) [`trim_hunk`]ed; the ones that change nothing dropped.
pub fn trim_hunks(old: &str, hunks: &[Hunk]) -> Vec<Hunk> {
    hunks.iter().filter_map(|h| trim_hunk(old, h)).collect()
}

/// Merge hunks that touch, so the result is canonical.
pub(crate) fn coalesce(v: Vec<Hunk>) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::with_capacity(v.len());
    for h in v {
        if let Some(last) = out.last_mut() {
            if last.end == h.start {
                last.end = h.end;
                last.insert.push_str(&h.insert);
                continue;
            }
        }
        out.push(h);
    }
    out
}

/// `hunks` (canonical, on `old`) as at most `most` hunks: where there are more, the hunks closest
/// to each other are joined, the smallest kept gap first (a tie: the earlier), the text between them
/// written again as part of the change. The same text; returns the hunks and how many gaps were
/// joined. For an engine that takes a change of at most so many places in one piece: what it
/// joins becomes its writer's.
#[cfg(feature = "native")]
pub(crate) fn join_closest(old: &str, hunks: Vec<Hunk>, most: usize) -> (Vec<Hunk>, usize) {
    let most = most.max(1);
    if hunks.len() <= most {
        return (hunks, 0);
    }
    let need = hunks.len() - most;
    let mut join = vec![false; hunks.len()];
    for (_, k) in closest_gaps(&hunks).into_iter().take(need) {
        join[k] = true;
    }
    (joined_where(old, hunks, &join), need)
}

/// What [`join_to_fit`] makes of a change that fits: its hunks, how many gaps were joined, and the
/// count.
#[cfg(feature = "native")]
pub(crate) type Fitted = (Vec<Hunk>, usize, usize);

/// `hunks` (canonical, on `old`) with the closest of them joined, the smallest gap first (a tie:
/// the earlier), until what the change counts is at most `limit`: one for each hunk that inserts,
/// and `pieces(lo, hi)` for what it deletes from `old[lo..hi]` (`0` for nothing). That is the
/// native engine's count of one update's events, `pieces` the runs of elements a delete crosses,
/// each one writer's with its IDs in a row. A join that would not lower the count is passed over:
/// it fits nothing and only widens what the writer wrote. One pass over the gaps, each join's
/// count from `pieces` once. The same text; returns the hunks, how many gaps were joined and the
/// count, or `Err` with `hunks` as they were and the least count joining reaches when nothing fits
/// (the change as it is is then what the engine is asked for, and refuses).
#[cfg(feature = "native")]
pub(crate) fn join_to_fit(
    old: &str,
    hunks: Vec<Hunk>,
    pieces: impl Fn(usize, usize) -> usize,
    limit: usize,
) -> std::result::Result<Fitted, (Vec<Hunk>, usize)> {
    let alone: Vec<usize> = hunks
        .iter()
        .map(|h| usize::from(!h.insert.is_empty()) + pieces(h.start, h.end))
        .collect();
    let mut count: usize = alone.iter().sum();
    if count <= limit {
        return Ok((hunks, 0, count));
    }
    // the groups joined so far, each a run of hunks: its count at its first hunk, its first hunk
    // at its last and its last at its first (the other entries are stale)
    let n = hunks.len();
    let mut of_group = alone;
    let (mut first_of, mut last_of): (Vec<usize>, Vec<usize>) =
        ((0..n).collect(), (0..n).collect());
    let mut join = vec![false; n];
    let mut joined = 0;
    for (_, k) in closest_gaps(&hunks) {
        let (l, r) = (first_of[k], last_of[k + 1]);
        // a group of more than one hunk inserts (canonical hunks never touch: the gap has text)
        let both = 1 + pieces(hunks[l].start, hunks[r].end);
        let apart = of_group[l] + of_group[k + 1];
        if both >= apart {
            continue;
        }
        join[k] = true;
        joined += 1;
        of_group[l] = both;
        (first_of[r], last_of[l]) = (l, r);
        count -= apart - both;
        if count <= limit {
            return Ok((joined_where(old, hunks, &join), joined, count));
        }
    }
    Err((hunks, count))
}

/// The gaps between `hunks`, closest first (a tie: the earlier): (its bytes, the hunk before it).
#[cfg(feature = "native")]
fn closest_gaps(hunks: &[Hunk]) -> Vec<(usize, usize)> {
    let mut gaps: Vec<(usize, usize)> = hunks
        .windows(2)
        .enumerate()
        .map(|(k, w)| (w[1].start - w[0].end, k))
        .collect();
    gaps.sort_unstable();
    gaps
}

/// `hunks` (on `old`) with each one whose `join` is set joined with the next, the text between
/// them written again as part of the change.
#[cfg(feature = "native")]
fn joined_where(old: &str, hunks: Vec<Hunk>, join: &[bool]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::with_capacity(hunks.len() - join.iter().filter(|j| **j).count());
    let mut open = false;
    for (k, h) in hunks.into_iter().enumerate() {
        match (open, out.last_mut()) {
            (true, Some(last)) => {
                last.insert.push_str(&old[last.end..h.start]);
                last.insert.push_str(&h.insert);
                last.end = h.end;
            }
            _ => out.push(h),
        }
        open = join[k];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn check(old: &str, new: &str) -> Vec<Hunk> {
        let h = hunks(old, new);
        validate(old, &h).unwrap();
        assert_eq!(apply(old, &h), new, "apply(hunks) must reproduce new");
        h
    }

    #[test]
    fn one_word_change_is_one_small_hunk() {
        let old = "# Title\n\nThe quick brown fox jumps.\nSecond line.\n";
        let new = "# Title\n\nThe quick red fox jumps.\nSecond line.\n";
        let h = check(old, new);
        assert_eq!(h.len(), 1);
        assert!(
            h[0].end - h[0].start <= 5 && h[0].insert.len() <= 3,
            "{h:?}"
        );
    }

    #[test]
    fn identical_is_empty_and_edges() {
        assert!(check("same", "same").is_empty());
        check("", "new\n");
        check("old\n", "");
        check("a🎉b", "a🎊b");
        check("日本語\n", "日本\n語\n");
    }

    #[test]
    fn multi_line_edit_keeps_untouched_lines_out() {
        let old = "a\nb\nc\nd\ne\n";
        let new = "a\nB!\nc\nd\nE\n";
        let h = check(old, new);
        assert_eq!(h.len(), 2, "{h:?}");
        assert!(h.iter().all(|x| !x.insert.contains("c\nd")));
    }

    #[test]
    fn validate_rejects_bad_hunks() {
        let s = "héllo";
        assert!(validate(
            s,
            &[Hunk {
                start: 2,
                end: 2,
                insert: "x".into()
            }]
        )
        .is_err()); // inside é
        assert!(validate(
            s,
            &[Hunk {
                start: 0,
                end: 9,
                insert: String::new()
            }]
        )
        .is_err());
        assert!(validate(
            s,
            &[
                Hunk {
                    start: 3,
                    end: 4,
                    insert: String::new()
                },
                Hunk {
                    start: 1,
                    end: 2,
                    insert: String::new()
                }
            ]
        )
        .is_err());
        assert!(validate(
            s,
            &[Hunk {
                start: 1,
                end: 1,
                insert: String::new()
            }]
        )
        .is_err());
        assert!(validate(
            s,
            &[
                Hunk {
                    start: 1,
                    end: 1,
                    insert: "a".into()
                },
                Hunk {
                    start: 1,
                    end: 1,
                    insert: "b".into()
                }
            ]
        )
        .is_err());
    }

    #[test]
    fn large_inputs_stay_correct() {
        let old: String = (0..20_000)
            .map(|i| format!("line {i} lorem ipsum\n"))
            .collect();
        let mut new = old
            .replace("line 777 ", "LINE 777 ")
            .replace("line 15000 lorem", "x");
        new.insert_str(0, "# head\n");
        let h = check(&old, &new);
        // a big doc with three small edits stays three small hunks (the budget scales with input)
        assert_eq!(h.len(), 3, "{h:?}");
        assert!(h.iter().all(|x| x.end - x.start <= 32), "{h:?}");
    }

    /// No clock: a worst case for the line diff (every line moved) finishes on counted work
    /// alone, and gives a correct diff that is the same on every call.
    #[test]
    fn pathological_input_is_bounded_correct_and_deterministic() {
        let lines: Vec<String> = (0..30_000).map(|i| format!("{i} lorem\n")).collect();
        let old = lines.concat();
        let new: String = lines.iter().rev().map(String::as_str).collect();
        let h = check(&old, &new);
        assert_eq!(hunks(&old, &new), h);
    }

    /// Undo spec D2: where several minimal diffs exist, the choice is fixed. These cases pin
    /// it; changing any of them is a spec change. The common prefix is trimmed first, so a
    /// change inside a repeated run lands after the run's shared start (an appended copy of
    /// the last line is an append at the end); inside the middle, Myers' bisect decides.
    #[test]
    fn tie_break_is_pinned() {
        let h = |start, end, insert: &str| Hunk {
            start,
            end,
            insert: insert.into(),
        };
        let cases: &[(&str, &str, Vec<Hunk>)] = &[
            ("aa", "aaa", vec![h(2, 2, "a")]),
            ("xaay", "xay", vec![h(2, 3, "")]),
            ("ab\n", "ab\nab\n", vec![h(3, 3, "ab\n")]),
            (
                "p a a q\n",
                "r a a a s\n",
                vec![h(0, 1, "r"), h(6, 7, "a s")],
            ),
            (
                "x\na\na\ny\n",
                "z\na\na\na\nw\n",
                vec![h(0, 1, "z\na"), h(6, 7, "w")],
            ),
            ("c a b\n", "a b c\n", vec![h(0, 2, ""), h(5, 5, " c")]),
            ("1 2\n", "2 1\n", vec![h(0, 2, ""), h(3, 3, " 1")]),
        ];
        for (o, n, want) in cases {
            assert_eq!(&check(o, n), want, "{o:?} -> {n:?}");
        }
    }

    /// D2 for `write --base`'s sides (v0.9.8): `line_hunks` pairs whole lines first, so where
    /// `hunks`' character trim reads a change one line off (the next line shares its first
    /// characters), `line_hunks` reads the line that changed. These cases pin its choices;
    /// changing any of them is a spec change (undo spec D2, O0).
    #[test]
    fn line_tie_break_is_pinned() {
        let h = |start, end, insert: &str| Hunk {
            start,
            end,
            insert: insert.into(),
        };
        let cases: &[(&str, &str, Vec<Hunk>, Vec<Hunk>)] = &[
            // (old, new, line_hunks, hunks)
            ("aa", "aaa", vec![h(2, 2, "a")], vec![h(2, 2, "a")]),
            (
                "ab\n",
                "ab\nab\n",
                vec![h(3, 3, "ab\n")],
                vec![h(3, 3, "ab\n")],
            ),
            // a line inserted before a line with the same start
            (
                "ab\n",
                "aX\nab\n",
                vec![h(0, 0, "aX\n")],
                vec![h(1, 1, "X\na")],
            ),
            // a line deleted before a line with the same start
            (
                "p22:2150\np10:2205\n",
                "p10:2205\n",
                vec![h(0, 9, "")],
                vec![h(1, 10, "")],
            ),
            // a word inside a line: the same as hunks
            (
                "alpha beta\ngamma\n",
                "alpha BETA\ngamma\n",
                vec![h(6, 10, "BETA")],
                vec![h(6, 10, "BETA")],
            ),
        ];
        for (o, n, want_line, want) in cases {
            let l = line_hunks(o, n);
            validate(o, &l).unwrap();
            assert_eq!(apply(o, &l), *n);
            assert_eq!(&l, want_line, "line_hunks {o:?} -> {n:?}");
            assert_eq!(&check(o, n), want, "hunks {o:?} -> {n:?}");
        }
    }

    /// `PROPTEST_CASES` overrides the default count (`with_cases` alone would ignore it).
    fn cases(default: u32) -> u32 {
        crate::differential::runs("PROPTEST_CASES", default)
    }

    fn text() -> impl Strategy<Value = String> {
        proptest::string::string_regex("([ab日🎉\n é]|ab|\n\n){0,40}").unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases(2000)))]
        #[test]
        fn hunks_round_trip(old in text(), new in text()) {
            let h = hunks(&old, &new);
            prop_assert!(validate(&old, &h).is_ok());
            prop_assert_eq!(apply(&old, &h), new);
        }

        /// `line_hunks` (the outside-save merge's sides): valid, a round trip, deterministic
        /// and canonical, as `hunks` is.
        #[test]
        fn line_hunks_round_trip(old in text(), new in text()) {
            let h = line_hunks(&old, &new);
            prop_assert!(validate(&old, &h).is_ok());
            prop_assert_eq!(apply(&old, &h), new.clone());
            prop_assert_eq!(&line_hunks(&old, &new), &h);
            for w in h.windows(2) {
                prop_assert!(w[0].end < w[1].start, "touching hunks {:?}", w);
            }
        }

        /// `whole_line_hunks` (the outside-save merge's sides, v0.9.7): valid, a round trip,
        /// deterministic; every hunk whole lines (starts at a line start, ends at one or at
        /// the end, writes whole lines), none overlapping, no two insertions at one point.
        #[test]
        fn whole_line_hunks_are_whole_lines(old in text(), new in text()) {
            let h = whole_line_hunks(&old, &new);
            prop_assert!(validate(&old, &h).is_ok(), "{:?}", h);
            prop_assert_eq!(apply(&old, &h), new.clone());
            prop_assert_eq!(&whole_line_hunks(&old, &new), &h);
            for x in &h {
                prop_assert!(super::super::lines::is_whole_lines(&old, x), "{:?} of {:?}", x, h);
            }
        }

        #[test]
        fn hunks_stay_inside_the_changed_middle(core in text(), pre in text(), suf in text(), x in text()) {
            let old = format!("{pre}{core}{suf}");
            let new = format!("{pre}{x}{suf}");
            let p = common_prefix(&old, &new, 0);
            let s = common_suffix(&old[p..], &new[p..], 0);
            for h in hunks(&old, &new) {
                prop_assert!(h.start >= p, "hunk {:?} starts inside the common prefix ({})", h, p);
                prop_assert!(h.end <= old.len() - s, "hunk {:?} ends inside the common suffix ({})", h, s);
            }
        }

        /// D2 for `write --base`'s sides (v0.9.8, [`line_hunks`]): every hunk lies inside the
        /// changed middle widened to whole lines: it starts at or after the line start at or
        /// before the common prefix's end, and ends at or before the common suffix's largest
        /// part that starts a line of both texts. So a line both texts keep whole around the
        /// change is never in a hunk (`hunks` keeps its own property above).
        #[test]
        fn line_hunks_stay_inside_the_line_aligned_middle(core in text(), pre in text(), suf in text(), x in text()) {
            let old = format!("{pre}{core}{suf}");
            let new = format!("{pre}{x}{suf}");
            let p = common_prefix(&old, &new, 0);
            let s = common_suffix(&old[p..], &new[p..], 0);
            let lp = old[..p].rfind('\n').map_or(0, |k| k + 1);
            let starts = |t: &str, q: usize| q == 0 || t.as_bytes()[q - 1] == b'\n';
            let ls = (0..=s)
                .rev()
                .find(|&k| k == 0 || (starts(&old, old.len() - k) && starts(&new, new.len() - k)))
                .unwrap_or(0);
            for h in line_hunks(&old, &new) {
                prop_assert!(h.start >= lp, "hunk {:?} starts before the line of the common prefix's end ({})", h, lp);
                prop_assert!(h.end <= old.len() - ls, "hunk {:?} ends inside the common suffix's whole lines ({})", h, ls);
            }
        }

        /// The merge compares hunks from two diffs of the same base, so `hunks` must be a pure
        /// function (same input, same hunks) and canonical (no two hunks touch).
        #[test]
        fn hunks_are_deterministic_and_canonical(old in text(), new in text()) {
            let h = hunks(&old, &new);
            prop_assert_eq!(&hunks(&old, &new), &h);
            for w in h.windows(2) {
                prop_assert!(w[0].end < w[1].start, "touching hunks {:?}", w);
            }
        }
    }

    /// The closest places joined until a change has at most so many: the same text, the smallest
    /// kept gaps first, and nothing joined where it has no more than that.
    #[test]
    #[cfg(feature = "native")]
    fn the_closest_places_are_joined_first() {
        let old = "aa bb cc dd ee\n";
        let at = |k: usize| Hunk {
            start: k,
            end: k + 1,
            insert: "X".into(),
        };
        let hunks = vec![at(0), at(3), at(4), at(9), at(12)];
        let new = apply(old, &hunks);
        for most in [5, 9] {
            assert_eq!(
                join_closest(old, hunks.clone(), most),
                (hunks.clone(), 0),
                "{most}"
            );
        }
        let (h, n) = join_closest(old, hunks.clone(), 3);
        assert_eq!(n, 2);
        assert_eq!(apply(old, &h), new, "the same text");
        // the gaps: 3-1=2, 4-4=0, 9-5=4, 12-10=2: the 0 first, then the first 2
        assert_eq!(
            h.iter().map(|h| (h.start, h.end)).collect::<Vec<_>>(),
            [(0, 5), (9, 10), (12, 13)]
        );
        let (h, n) = join_closest(old, hunks, 1);
        assert_eq!((h.len(), n), (1, 4));
        assert_eq!(apply(old, &h), new);
    }

    /// Joined to fit a count, in one pass: the closest places first, a join that wouldn't lower
    /// the count passed over, nothing joined under the limit, and `Err` with the least count
    /// joining reaches where nothing fits. A run of one letter stands for one writer's elements.
    #[test]
    #[cfg(feature = "native")]
    fn places_are_joined_until_the_count_fits() {
        let at = |k: usize| Hunk {
            start: k,
            end: k + 1,
            insert: "X".into(),
        };
        let fit = |old: &str, hunks: &[Hunk], limit: usize| {
            let runs = |lo: usize, hi: usize| -> usize {
                let b = &old.as_bytes()[lo..hi];
                (0..b.len()).filter(|&i| i == 0 || b[i - 1] != b[i]).count()
            };
            let got = join_to_fit(old, hunks.to_vec(), runs, limit);
            if let Ok((h, _, _)) = &got {
                assert_eq!(apply(old, h), apply(old, hunks), "the same text");
            }
            got.map(|(h, n, c)| (h.iter().map(|h| (h.start, h.end)).collect::<Vec<_>>(), n, c))
                .map_err(|(h, c)| {
                    assert_eq!(h, hunks, "nothing joined where nothing fits");
                    c
                })
        };
        // one writer's text: each place counts 2 (its insert, the run it deletes), a join saves 2
        let old = "aaaaaaaaaaaaaaa";
        let hunks = vec![at(0), at(2), at(5), at(9), at(12)];
        let alone = vec![(0, 1), (2, 3), (5, 6), (9, 10), (12, 13)];
        assert_eq!(fit(old, &hunks, 10), Ok((alone, 0, 10)));
        // the gaps: 1, 2, 3, 2: the 1 first, then the first 2
        let want = vec![(0, 6), (9, 10), (12, 13)];
        assert_eq!(fit(old, &hunks, 7), Ok((want, 2, 6)));
        // the closer gap crosses another writer's text: joined, it counts more than apart
        let old = "aXYXaaaaaaaa";
        let hunks = vec![at(0), at(4), at(10)];
        assert_eq!(fit(old, &hunks, 4), Ok((vec![(0, 1), (4, 11)], 1, 4)));
        assert_eq!(fit(old, &hunks, 3), Err(4));
    }

    /// A long line matched word by word: equal words kept, each difference closed at the nearest
    /// place two tokens meet again, the same text, and where none is within reach the rest as one.
    #[test]
    fn a_long_line_is_matched_word_by_word() {
        let paired = |o: &str, n: &str| {
            let mut out = Vec::new();
            paired_words(o, n, 0, &mut out);
            assert_eq!(apply(o, &out), n, "the same text");
            out.into_iter()
                .map(|h| (h.start, h.end, h.insert))
                .collect::<Vec<_>>()
        };
        let h = |s: usize, e: usize, i: &str| (s, e, i.to_owned());
        assert_eq!(paired("a b c d e f", "a B c d e f"), [h(2, 3, "B")]);
        assert_eq!(paired("a b c d", "a x b c d"), [h(2, 2, "x ")]);
        assert_eq!(paired("a b c d e", "a c d e"), [h(2, 4, "")]);
        assert_eq!(paired("a b c", "x y z"), [h(0, 5, "x y z")]);
        assert!(paired("a b c", "a b c").is_empty());
    }
}
