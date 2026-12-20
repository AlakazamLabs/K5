//! The walk back through a live text doc's history, by character (`docs/SESSIONS.md`, "What a purge
//! finds"): what a purge takes, wherever and in whatever pieces it was written.
//!
//! **How.** From the text as it is now, each change is undone in memory, newest first: what it put in
//! is taken out, what it took out comes back. Every character gets a number when it first appears
//! on the way, and keeps it: text an undo, a redo or a revert put back keeps the number of the
//! character it restores (the record's roots name it). So for each character the walk knows which
//! change first wrote it, which changes took it away, and in which states and versions it stood.
//!
//! **What a step needs.** A change's revert record gives the text it wrote and took; once the record
//! has left the window, or a purge blanked it, its shape (kept for the doc's life) gives where and how
//! much, and the characters stand there as unknown. An unknown character fits any one of a text
//! looked for, and a word's border too: one too many is taken, never one too few.
//!
//! **What it marks** ([`Ask`]): by text, every character of each place where the text stands, in any
//! state on the way, and of each piece of it the search by string looks for (`MIN_MATCH` bytes)
//! that stands there with a character of history in it (only places a change made or unmade can be
//! new, so only around each change is looked again); by person, every character a change of theirs
//! first wrote; by changes, every character those changes wrote or took. **What it gives**
//! ([`Found`]): the hunks of the records that wrote or took a marked character, each version's
//! marked characters (where the version is the state the walk reached there), and the versions it
//! couldn't line up.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::engine::Units;
use crate::store::{
    RecordHunk, RevertRecord, RootRuns, RootShape, Seq, TextQuery, VersionId, MIN_MATCH,
};

/// A byte of a state that isn't known (a blanked record, or one that left the window).
const UNKNOWN: u8 = 0xff;

/// Each version's marked characters: per root, byte spans of its text as stored.
pub(crate) type Spans = Vec<(String, Vec<Range<usize>>)>;

/// A live text root: its name, its text, and each character's root (client, clock).
pub(crate) type LiveRoot<'a> = (&'a str, &'a str, Vec<(u64, u64)>);

/// A version's text roots, as a purge would leave them: (root, text, the version's cuts).
type VersionTexts = Vec<(
    VersionId,
    Seq,
    Vec<(String, String, Vec<crate::store::Redaction>)>,
)>;

/// What to mark.
pub(crate) enum Ask<'a> {
    /// Where the text stands. `unknown_fits`: an unknown character fits (the first pass); the
    /// read-back looks for the text as it is written only.
    Text {
        query: &'a TextQuery,
        unknown_fits: bool,
    },
    /// What these changes first wrote (a person's).
    Wrote(&'a HashSet<Seq>),
    /// What these changes wrote or took.
    Changed(&'a dyn Fn(Seq) -> bool),
}

/// One change, as the walk reads it: its record while there is one, and its shape always.
pub(crate) struct Step<'a> {
    pub seq: Seq,
    pub record: Option<&'a RevertRecord>,
    pub shape: &'a [RootShape],
}

/// One root of a version: its text as stored, and the spans a purge took from it, in the
/// coordinates of the text before any purge.
pub(crate) struct VersionRoot<'a> {
    pub root: &'a str,
    pub text: &'a str,
    pub cut: Vec<(u64, u64)>,
}

/// A version the walk lines up with the state at its log position.
pub(crate) struct VersionAt<'a> {
    pub id: VersionId,
    pub seq: Seq,
    pub roots: Vec<VersionRoot<'a>>,
}

/// Each record hunk the walk undid (change, root, hunk index), with the ids of its characters (those
/// it inserted first) and how many it inserted.
type HunkIds = Vec<((Seq, String, usize), Vec<u32>, usize)>;

/// What the walk found.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// Record hunks that wrote or took a marked character: (change, root, hunk index).
    pub hunks: HashSet<(Seq, String, usize)>,
    /// Of [`Found::hunks`], those that went whole for a marked character among others that weren't:
    /// a record hunk is blanked whole, so the others go with it (the purge went wider).
    pub mixed: HashSet<(Seq, String, usize)>,
    /// Of [`Found::hunks`], those with a marked character on the side the change inserted: a hunk
    /// of a change waiting for a yes or no keeps that side unless it is one of these.
    pub inserted: HashSet<(Seq, String, usize)>,
    /// Of [`Found::hunks`], those whose replaced side holds a marked character among others: when
    /// only that side goes, the others go with it.
    pub replaced_mixed: HashSet<(Seq, String, usize)>,
    /// Each version's marked characters, as byte spans of its text as stored.
    pub versions: HashMap<VersionId, Spans>,
    /// Versions whose text the walk couldn't line up with a state: what they hold isn't known by
    /// character (older than the shapes, or stored otherwise).
    pub unchecked: Vec<VersionId>,
    /// Where the walk lost its step, if it did: the changes up to it weren't walked.
    pub stopped_at: Option<Seq>,
    /// Places where the text stands (the read-back: there must be none), but those made only of
    /// characters that are live now ([`Found::live_only`]).
    pub places: usize,
    /// A person's removal: the strings they wrote, as they stood (in the live text, at each
    /// version, in their records): what a version that can't be checked by author is searched for.
    pub written: Vec<String>,
    /// A person's removal: the versions whose authors the store can't tell (no row): searched for
    /// [`Found::written`], and said, never taken as clean.
    pub unknown_authors: Vec<VersionId>,
    /// Places made only of characters that are live now, each as its characters' numbers (sorted):
    /// erasing history can't change them, so the read-back doesn't go wider for them.
    pub live_only: HashSet<Vec<u32>>,
    /// Of [`Found::live_only`], the copies split in the live text (by later edits): each its root
    /// and the byte spans of its characters there. One standing whole there isn't listed.
    pub split: Spans,
}

/// What the walk knows of one character.
#[derive(Clone, Default)]
struct Char {
    /// The oldest change seen writing it (the walk goes back, so the last one met).
    wrote: Option<Seq>,
    /// The changes that took it away.
    took: Vec<Seq>,
}

/// One root's text at a point of the walk: its bytes, and each byte's character number.
#[derive(Clone)]
struct State {
    bytes: Vec<u8>,
    ids: Vec<u32>,
}

struct Walker {
    units: Units,
    chars: Vec<Char>,
    by_root: HashMap<(u64, u64), u32>,
    marked: HashSet<u32>,
    /// The numbers of the characters that are live now.
    live: HashSet<u32>,
    /// What versions told of characters the walk doesn't know otherwise: each one's byte, by its
    /// number ([`walk`], "What versions teach").
    learned: HashMap<u32, u8>,
    /// A text asked for: each piece of it the search by string looks for (`MIN_MATCH` bytes), when
    /// it has one (empty otherwise, and with the plant `walk-pieces-unmarked`).
    pieces: HashSet<[u8; MIN_MATCH]>,
    /// Characters of pieces of a text asked for made only of characters live now ([`look`]): a record
    /// hunk that took one goes.
    took_live: HashSet<u32>,
}

impl Walker {
    fn fresh(&mut self) -> u32 {
        self.chars.push(Char::default());
        (self.chars.len() - 1) as u32
    }

    fn of_root(&mut self, id: (u64, u64)) -> u32 {
        if let Some(n) = self.by_root.get(&id) {
            return *n;
        }
        let n = self.fresh();
        self.by_root.insert(id, n);
        n
    }

    /// The numbers of `text`'s bytes (`len` unknown bytes when there is no text), each character's
    /// from its root in `runs` where they say, else a fresh one.
    fn ids(&mut self, text: Option<&str>, len: usize, runs: Option<&RootRuns>) -> Vec<u32> {
        let Some(text) = text else {
            return (0..len).map(|_| self.fresh()).collect();
        };
        let mut out = Vec::with_capacity(text.len());
        let mut roots = runs.map(|r| {
            r.iter()
                .flat_map(|&(_, units, client, clock)| (0..units).map(move |k| (client, clock + k)))
        });
        for c in text.chars() {
            // a character's root is that of its first unit
            let root = roots.as_mut().and_then(|r| {
                let first = r.next();
                for _ in 1..self.units.of_char(c) {
                    r.next();
                }
                first
            });
            let n = match root {
                Some(id) => self.of_root(id),
                None => self.fresh(),
            };
            out.extend(std::iter::repeat(n).take(c.len_utf8()));
        }
        out
    }
}

/// `bytes` as characters, an unknown byte one unknown character; and each character's first byte.
fn chars_of(bytes: &[u8]) -> (Vec<Option<char>>, Vec<usize>) {
    let (mut out, mut at) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < bytes.len() {
        at.push(i);
        if bytes[i] == UNKNOWN {
            out.push(None);
            i += 1;
            continue;
        }
        let w = utf8_width(bytes[i]);
        match bytes
            .get(i..i + w)
            .and_then(|b| std::str::from_utf8(b).ok())
        {
            Some(s) => {
                out.push(s.chars().next());
                i += w;
            }
            None => {
                out.push(None);
                i += 1;
            }
        }
    }
    (out, at)
}

fn utf8_width(b: u8) -> usize {
    match b {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

/// The walk (module docs). `live`: each text root's live text and each character's root, as the
/// provenance map has it. `steps`: the doc's changes, newest first. `versions`: newest first.
///
/// **What versions teach.** A version is the doc's text at its log position, so where it lines up
/// with a state the walk doesn't know (a change whose record left the window, or a purge blanked),
/// its own text tells those characters. A character's bytes never change while it lives, so what
/// one version tells of it holds in every state it stands in, newer ones too: the walk runs again
/// with what the versions told, until they tell nothing new (each run tells at least one character
/// more, so it ends). So a piece of the text a version kept is found where the text stood whole,
/// though no record of the changes between is left. The plant (`walk-versions-teach-nothing`): a
/// version tells nothing.
pub(crate) fn walk(
    units: Units,
    live: &[LiveRoot<'_>],
    steps: &[Step<'_>],
    versions: &[VersionAt<'_>],
    ask: &Ask<'_>,
) -> Found {
    let mut learned: HashMap<u32, u8> = HashMap::new();
    loop {
        let known = learned.len();
        let found = walk_once(units, live, steps, versions, ask, &mut learned);
        if learned.len() == known {
            return found;
        }
    }
}

/// One run of [`walk`], with the bytes the versions told of characters it doesn't know otherwise
/// (`learned`, by character number: the numbers are the same in every run), and what this run's
/// versions tell added to them.
fn walk_once(
    units: Units,
    live: &[LiveRoot<'_>],
    steps: &[Step<'_>],
    versions: &[VersionAt<'_>],
    ask: &Ask<'_>,
    learned: &mut HashMap<u32, u8>,
) -> Found {
    let mut w = Walker {
        units,
        chars: Vec::new(),
        by_root: HashMap::new(),
        marked: HashSet::new(),
        live: HashSet::new(),
        learned: std::mem::take(learned),
        pieces: pieces_of(ask),
        took_live: HashSet::new(),
    };
    let mut found = Found::default();
    let mut states: Vec<(String, State)> = Vec::new();
    for (root, text, roots) in live {
        let mut ids = Vec::with_capacity(text.len());
        for (c, id) in text.chars().zip(roots.iter()) {
            let n = w.of_root(*id);
            ids.extend(std::iter::repeat(n).take(c.len_utf8()));
        }
        // (a map that doesn't cover the text: the rest gets fresh numbers)
        while ids.len() < text.len() {
            let n = w.fresh();
            ids.push(n);
        }
        w.live.extend(ids.iter().copied());
        let s = State {
            bytes: text.as_bytes().to_vec(),
            ids,
        };
        look(&mut w, &mut found, ask, &s, 0..s.bytes.len());
        states.push(((*root).to_owned(), s));
    }
    // the live characters' numbers, by root: where a copy made only of them stands now
    let live_now: Vec<(String, Vec<u32>)> = states
        .iter()
        .map(|(r, s)| (r.clone(), s.ids.clone()))
        .collect();
    // each hunk's characters, for the second pass: (change, root, hunk) -> (written, taken)
    let mut hunk_ids: HunkIds = Vec::new();
    // the states each version is compared with, by its index in `versions`
    let mut at_version: Vec<Option<Vec<(String, State)>>> = versions.iter().map(|_| None).collect();
    let mut next_version = 0;
    // the versions at log position `seq`, lined up with `states`: each teaches what it knows
    // that the states don't, then the states there are kept for it
    let line_up = |w: &mut Walker,
                   found: &mut Found,
                   seq: Seq,
                   states: &mut [(String, State)],
                   at: &mut Vec<Option<Vec<(String, State)>>>,
                   next: &mut usize| {
        while *next < versions.len() && versions[*next].seq >= seq {
            if versions[*next].seq == seq {
                if !crate::beta_plant::planted("walk-versions-teach-nothing") {
                    teach(w, found, ask, &versions[*next], states);
                }
                at[*next] = Some(states.to_vec());
            }
            *next += 1;
        }
    };
    #[cfg(test)]
    let live_ids: Vec<(String, Vec<u32>)> = states
        .iter()
        .map(|(r, s)| (r.clone(), s.ids.clone()))
        .collect();
    let live_states = match ask {
        Ask::Wrote(_) => states.clone(),
        _ => Vec::new(),
    };
    let head = steps.first().map_or(0, |s| s.seq);
    line_up(
        &mut w,
        &mut found,
        head,
        &mut states,
        &mut at_version,
        &mut next_version,
    );
    'steps: for step in steps {
        for (root, state) in states.iter_mut() {
            let rec = step
                .record
                .and_then(|r| r.roots.iter().find(|x| &x.root == root));
            let shape = step.shape.iter().find(|x| &x.root == root);
            let Some(shape) = shape else {
                if rec.is_some() {
                    found.stopped_at = Some(step.seq);
                    break 'steps;
                }
                continue;
            };
            let hunks: Vec<(u64, u64, u64, Option<&RecordHunk>)> = shape
                .hunks
                .iter()
                .enumerate()
                .map(|(i, &(s, e, ins))| (s, e, ins, rec.and_then(|r| r.hunks.get(i))))
                .collect();
            // where each hunk's inserted text is in the state after the change
            let mut delta: i64 = 0;
            let mut after = Vec::with_capacity(hunks.len());
            for &(s, e, ins, _) in &hunks {
                after.push((s as i64 + delta) as usize);
                delta += ins as i64 - (e - s) as i64;
            }
            if (state.bytes.len() as i64 - delta) < 0 {
                found.stopped_at = Some(step.seq);
                break 'steps;
            }
            // undone from the last hunk to the first, so the earlier positions stay; the ranges
            // already made, all after this hunk, move with what it puts back
            let mut made: Vec<Range<usize>> = Vec::new();
            for (i, &(s, e, ins, h)) in hunks.iter().enumerate().rev() {
                let (a, ins) = (after[i], ins as usize);
                if a + ins > state.bytes.len() {
                    found.stopped_at = Some(step.seq);
                    break 'steps;
                }
                let gone: Vec<u32> = state.ids[a..a + ins].to_vec();
                for n in &gone {
                    w.chars[*n as usize].wrote = Some(step.seq);
                }
                // a hunk whose replaced side a purge took (a change waiting for a yes or no): blanks
                let known = h.filter(|h| !h.redacted && !h.replaced_gone);
                let back_text = known.map(|h| h.deleted.as_str());
                let back_runs = known.and_then(|h| h.roots.as_ref()).map(|r| &r.deleted);
                let len = (e - s) as usize;
                let back_ids = w.ids(back_text, len, back_runs);
                let back_bytes: Vec<u8> = match back_text {
                    Some(t) if t.len() == len => t.as_bytes().to_vec(),
                    // unknown here, but a version may have told what they are
                    _ if back_ids.len() == len => back_ids
                        .iter()
                        .map(|n| w.learned.get(n).copied().unwrap_or(UNKNOWN))
                        .collect(),
                    _ => vec![UNKNOWN; len],
                };
                for n in &back_ids {
                    w.chars[*n as usize].took.push(step.seq);
                }
                state.bytes.splice(a..a + ins, back_bytes);
                state.ids.splice(a..a + ins, back_ids.iter().copied());
                let (mut all, inserted) = (gone, ins);
                all.extend(back_ids);
                hunk_ids.push(((step.seq, root.clone(), i), all, inserted));
                // the plant: the ranges of the later hunks stay where they were before this one
                // was undone (a hunk that put back other than it took moves them)
                if !crate::beta_plant::planted("walk-made-ranges-stale") {
                    for r in made.iter_mut() {
                        *r = r.start + len - ins..r.end + len - ins;
                    }
                }
                made.push(a..a + len);
            }
            // a text that stands now and didn't after the change stands where it was made
            if let Ask::Text { query, .. } = ask {
                let reach = query.as_str().len() * 4 + 8;
                for r in made {
                    let lo = r.start.saturating_sub(reach);
                    let hi = (r.end + reach).min(state.bytes.len());
                    look(&mut w, &mut found, ask, state, lo..hi);
                }
            }
        }
        line_up(
            &mut w,
            &mut found,
            step.seq.saturating_sub(1),
            &mut states,
            &mut at_version,
            &mut next_version,
        );
    }
    // what a person's or the changes' marks are, now that each character's writer is known
    match ask {
        Ask::Wrote(theirs) => {
            for (n, c) in w.chars.iter().enumerate() {
                if c.wrote.is_some_and(|s| theirs.contains(&s)) {
                    w.marked.insert(n as u32);
                }
            }
        }
        Ask::Changed(pick) => {
            for (n, c) in w.chars.iter().enumerate() {
                if c.wrote.is_some_and(pick) || c.took.iter().any(|s| pick(*s)) {
                    w.marked.insert(n as u32);
                }
            }
        }
        Ask::Text { .. } => {}
    }
    // the plant: the first pass's marks are lost
    if crate::beta_plant::planted("walk-marks-dropped") {
        w.marked.clear();
    }
    // the second pass: each record hunk and version with a marked character, and each record hunk
    // that took a character of a piece of the text made only of characters live now (one that a
    // later change put back: what the record took is a copy of it)
    for (key, ids, inserted) in hunk_ids {
        let (wrote, took) = ids.split_at(inserted);
        let goes_wrote: Vec<bool> = wrote.iter().map(|n| w.marked.contains(n)).collect();
        let goes_took: Vec<bool> = took
            .iter()
            .map(|n| w.marked.contains(n) || w.took_live.contains(n))
            .collect();
        let any = |g: &[bool]| g.iter().any(|x| *x);
        let all = |g: &[bool]| g.iter().all(|x| *x);
        if any(&goes_wrote) || any(&goes_took) {
            if !all(&goes_wrote) || !all(&goes_took) {
                found.mixed.insert(key.clone());
            }
            if any(&goes_wrote) {
                found.inserted.insert(key.clone());
            }
            if any(&goes_took) && !all(&goes_took) {
                found.replaced_mixed.insert(key.clone());
            }
            found.hunks.insert(key);
        }
    }
    // a person's removal: what they wrote as it stood (the strings a version that can't be checked
    // by author is searched for), from the live text, each version's state and their records
    if let Ask::Wrote(theirs) = ask {
        let mut seen: HashSet<String> = HashSet::new();
        let lined = at_version.iter().flatten().flat_map(|v| v.iter());
        for (_, s) in live_states.iter().chain(lined) {
            let mut run: Vec<u8> = Vec::new();
            for (b, n) in s.bytes.iter().zip(&s.ids) {
                if *b != UNKNOWN && w.marked.contains(n) {
                    run.push(*b);
                } else if !run.is_empty() {
                    seen.insert(String::from_utf8_lossy(&run).into_owned());
                    run.clear();
                }
            }
            if !run.is_empty() {
                seen.insert(String::from_utf8_lossy(&run).into_owned());
            }
        }
        let theirs_steps = steps.iter().filter(|s| theirs.contains(&s.seq));
        for r in theirs_steps.filter_map(|s| s.record).flat_map(|r| &r.roots) {
            for h in r
                .hunks
                .iter()
                .filter(|h| !h.redacted && !h.insert.is_empty())
            {
                seen.insert(h.insert.clone());
            }
        }
        let mut written: Vec<String> = seen.into_iter().collect();
        written.sort();
        found.written = written;
    }
    #[cfg(test)]
    VERSION_WRITERS.with(|l| {
        *l.borrow_mut() = versions
            .iter()
            .zip(&at_version)
            .filter_map(|(v, states)| {
                let states = states.as_ref()?;
                let roots = states
                    .iter()
                    .map(|(root, s)| {
                        let wrote = s.ids.iter().map(|n| w.chars[*n as usize].wrote).collect();
                        (root.clone(), s.bytes.clone(), wrote)
                    })
                    .collect();
                Some((v.id, roots))
            })
            .collect();
    });
    for (v, states) in versions.iter().zip(at_version) {
        let Some(states) = states else {
            found.unchecked.push(v.id);
            continue;
        };
        // the plant: versions are cut by the string search alone
        if crate::beta_plant::planted("walk-versions-by-string") {
            continue;
        }
        match cut_of(&w, v, &states) {
            Some(spans) => {
                if spans.iter().any(|(_, s)| !s.is_empty()) {
                    found.versions.insert(v.id, spans);
                }
            }
            None => found.unchecked.push(v.id),
        }
    }
    // the read-back holds each version's own text to the text as written, lined up or not
    if let Ask::Text {
        query,
        unknown_fits: false,
    } = ask
    {
        for v in versions {
            for r in &v.roots {
                let chars: Vec<Option<char>> = r.text.chars().map(Some).collect();
                let at: Vec<usize> = r.text.char_indices().map(|(i, _)| i).collect();
                let places = query.places(&chars, false);
                if places.is_empty() {
                    continue;
                }
                found.places += places.len();
                let spans = places
                    .into_iter()
                    .map(|p| at[p.start]..at.get(p.end).copied().unwrap_or(r.text.len()));
                let entry = found.versions.entry(v.id).or_default();
                match entry.iter_mut().find(|(root, _)| root == r.root) {
                    Some((_, s)) => s.extend(spans),
                    None => entry.push((r.root.to_owned(), spans.collect())),
                }
            }
        }
        for v in found.versions.values_mut() {
            for (_, s) in v.iter_mut() {
                s.sort_by_key(|r| r.start);
                let mut merged: Vec<Range<usize>> = Vec::new();
                for r in s.drain(..) {
                    match merged.last_mut() {
                        Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
                        _ => merged.push(r),
                    }
                }
                *s = merged;
            }
        }
    }
    found.split = split_in(&live_now, &found.live_only);
    #[cfg(test)]
    LIVE_WRITERS.with(|l| {
        *l.borrow_mut() = live_ids
            .iter()
            .map(|(root, ids)| {
                let wrote = ids.iter().map(|n| w.chars[*n as usize].wrote).collect();
                (root.clone(), wrote)
            })
            .collect();
    });
    *learned = std::mem::take(&mut w.learned);
    found
}

/// What version `v` tells of the characters in `states` the walk doesn't know (an unknown byte where
/// its text, as it was before any purge, has one), when its text is the state's: each is learned
/// (`Walker::learned`) and written into the state, and a text asked for is looked for again around
/// them. A version whose text isn't the state's tells nothing (it isn't lined up, [`cut_of`]).
fn teach(
    w: &mut Walker,
    found: &mut Found,
    ask: &Ask<'_>,
    v: &VersionAt<'_>,
    states: &mut [(String, State)],
) {
    for r in &v.roots {
        let Some((_, state)) = states.iter().find(|(root, _)| root == r.root) else {
            return;
        };
        let (full, _) = before_purges(r);
        if !text_fits(&full, &state.bytes) {
            return;
        }
    }
    for r in &v.roots {
        let Some((_, state)) = states.iter_mut().find(|(root, _)| root == r.root) else {
            continue;
        };
        let (full, _) = before_purges(r);
        let mut told: Vec<Range<usize>> = Vec::new();
        for (k, b) in full.iter().enumerate() {
            if *b == UNKNOWN || state.bytes[k] != UNKNOWN {
                continue;
            }
            state.bytes[k] = *b;
            w.learned.insert(state.ids[k], *b);
            match told.last_mut() {
                Some(l) if l.end == k => l.end = k + 1,
                _ => told.push(k..k + 1),
            }
        }
        if let Ask::Text { query, .. } = ask {
            let reach = query.as_str().len() * 4 + 8;
            for t in told {
                let lo = t.start.saturating_sub(reach);
                let hi = (t.end + reach).min(state.bytes.len());
                look(w, found, ask, state, lo..hi);
            }
        }
    }
}

/// A version root's text as it was before any purge: what a purge cut from it stands as unknown
/// bytes. With each byte's place in the text as stored (`None` for a cut one).
fn before_purges(r: &VersionRoot<'_>) -> (Vec<u8>, Vec<Option<usize>>) {
    let mut full: Vec<u8> = Vec::new();
    let mut stored_at: Vec<Option<usize>> = Vec::new();
    let mut cut = r.cut.clone();
    cut.sort_unstable();
    let (mut i, mut o) = (0usize, 0u64);
    for (s, l) in cut {
        while o < s && i < r.text.len() {
            full.push(r.text.as_bytes()[i]);
            stored_at.push(Some(i));
            i += 1;
            o += 1;
        }
        for _ in 0..l {
            full.push(UNKNOWN);
            stored_at.push(None);
        }
        o += l;
    }
    while i < r.text.len() {
        full.push(r.text.as_bytes()[i]);
        stored_at.push(Some(i));
        i += 1;
    }
    (full, stored_at)
}

/// Whether a version's text before any purge (`full`) is the state's: the same length, and the same
/// byte wherever both know it.
fn text_fits(full: &[u8], state: &[u8]) -> bool {
    full.len() == state.len()
        && full
            .iter()
            .zip(state)
            .all(|(a, b)| *a == UNKNOWN || *b == UNKNOWN || a == b)
}

/// Mark every character of each place where the text stands in `state[range]` (a text asked for).
fn look(w: &mut Walker, found: &mut Found, ask: &Ask<'_>, state: &State, range: Range<usize>) {
    let Ask::Text {
        query,
        unknown_fits,
    } = ask
    else {
        return;
    };
    let (chars, at) = chars_of(&state.bytes[range.clone()]);
    // the plant: an unknown character fits nothing (a blanked record hides what stood beside it)
    let fits = *unknown_fits && !crate::beta_plant::planted("walk-blank-fits-nothing");
    for p in query.places(&chars, fits) {
        let a = range.start + at[p.start];
        let b = range.start + at.get(p.end).copied().unwrap_or(range.end - range.start);
        let ids = &state.ids[a..b];
        // made only of characters that are live now: erasing history can't change it (told, and
        // no reason to go wider). The plant: it counts as any other place too.
        if ids.iter().all(|n| w.live.contains(n)) {
            let mut own: Vec<u32> = ids.to_vec();
            own.sort_unstable();
            own.dedup();
            found.live_only.insert(own);
            if crate::beta_plant::planted("walk-wider-for-live-copies") {
                found.places += 1;
            }
        } else {
            found.places += 1;
        }
        w.marked.extend(ids.iter().copied());
    }
    // a piece of the text the search by string looks for (8 bytes, `store::MIN_MATCH`) standing
    // with a character of history in it: its characters of history go too, so no revert puts a
    // short piece back between others into such a piece again. One made only of characters live now
    // is the document's own: nothing to erase, and not the text itself, so not told either. The
    // plant (`walk-pieces-unmarked`): only the text as a whole is looked for.
    let bytes = &state.bytes[range.clone()];
    if w.pieces.is_empty() || bytes.len() < MIN_MATCH {
        return;
    }
    for p in 0..=bytes.len() - MIN_MATCH {
        let piece: [u8; MIN_MATCH] = bytes[p..p + MIN_MATCH].try_into().expect("piece size");
        if !w.pieces.contains(&piece) {
            continue;
        }
        let ids = &state.ids[range.start + p..range.start + p + MIN_MATCH];
        if ids.iter().all(|n| w.live.contains(n)) {
            // the document's own; a record that took one of its characters (put back since) took a
            // copy of it, so loses what it took (the plant `walk-pieces-took-live-kept`: it keeps it)
            if !crate::beta_plant::planted("walk-pieces-took-live-kept") {
                w.took_live.extend(ids.iter().copied());
            }
            continue;
        }
        found.places += 1;
        // its characters of history only: the live ones, and the changes that wrote them, stay (the
        // plant `walk-pieces-mark-live`: they are marked too)
        let all = crate::beta_plant::planted("walk-pieces-mark-live");
        for n in ids {
            if all || !w.live.contains(n) {
                w.marked.insert(*n);
            }
        }
    }
}

/// The pieces of a text asked for that the search by string looks for: each `MIN_MATCH` bytes of it
/// (none for a shorter one, or with the plant `walk-pieces-unmarked`).
fn pieces_of(ask: &Ask<'_>) -> HashSet<[u8; MIN_MATCH]> {
    let Ask::Text { query, .. } = ask else {
        return HashSet::new();
    };
    if crate::beta_plant::planted("walk-pieces-unmarked") {
        return HashSet::new();
    }
    text_pieces(query)
}

/// Each `MIN_MATCH` bytes of `query` (none for a shorter one).
fn text_pieces(query: &TextQuery) -> HashSet<[u8; MIN_MATCH]> {
    query
        .as_str()
        .as_bytes()
        .windows(MIN_MATCH)
        .map(|w| <[u8; MIN_MATCH]>::try_from(w).expect("piece size"))
        .collect()
}

/// Of `pieces`, those `text` holds.
fn held_pieces(text: &str, pieces: &HashSet<[u8; MIN_MATCH]>) -> HashSet<[u8; MIN_MATCH]> {
    if pieces.is_empty() {
        return HashSet::new();
    }
    text.as_bytes()
        .windows(MIN_MATCH)
        .filter_map(|w| <[u8; MIN_MATCH]>::try_from(w).ok())
        .filter(|w| pieces.contains(w))
        .collect()
}

/// Whether a record hunk still holds what a revert of its change would put back.
fn put_back_open(h: &RecordHunk, waiting: bool) -> bool {
    !h.redacted && !h.deleted.is_empty() && !(waiting && h.replaced_gone)
}

/// Whether `deleted`, put back in place of `live[start..end]` (where a revert of its change puts
/// it), makes a piece of the text (`pieces`) with the bytes beside it that `live` doesn't hold
/// (`held`: the pieces it holds). It reads the piece and `MIN_MATCH - 1` bytes on each side only.
/// A place that isn't on characters of `live` is taken as making one (one too many).
fn puts_back_a_piece(
    live: &str,
    held: &HashSet<[u8; MIN_MATCH]>,
    start: usize,
    end: usize,
    deleted: &str,
    pieces: &HashSet<[u8; MIN_MATCH]>,
) -> bool {
    if pieces.is_empty() || deleted.is_empty() {
        return false;
    }
    if start > end
        || end > live.len()
        || !live.is_char_boundary(start)
        || !live.is_char_boundary(end)
    {
        return true;
    }
    let mut lo = start.saturating_sub(MIN_MATCH - 1);
    while !live.is_char_boundary(lo) {
        lo -= 1;
    }
    let mut hi = (end + MIN_MATCH - 1).min(live.len());
    while !live.is_char_boundary(hi) {
        hi += 1;
    }
    let mut around: Vec<u8> = Vec::with_capacity(start - lo + deleted.len() + hi - end);
    around.extend_from_slice(&live.as_bytes()[lo..start]);
    around.extend_from_slice(deleted.as_bytes());
    around.extend_from_slice(&live.as_bytes()[end..hi]);
    #[cfg(test)]
    PUT_BACK_WORK.with(|c| c.set(c.get() + around.len()));
    let (a, b) = (start - lo, start - lo + deleted.len());
    around.windows(MIN_MATCH).enumerate().any(|(p, w)| {
        let w = <[u8; MIN_MATCH]>::try_from(w).expect("piece size");
        p < b && p + MIN_MATCH > a && pieces.contains(&w) && !held.contains(&w)
    })
}

#[cfg(test)]
thread_local! {
    /// Tests: the bytes the put-back rule read on this thread ([`puts_back_a_piece`]).
    static PUT_BACK_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tests: the bytes the put-back rule read on this thread so far.
#[cfg(test)]
pub(crate) fn put_back_work() -> usize {
    PUT_BACK_WORK.with(std::cell::Cell::get)
}

/// Of `live_only`'s copies, those split in the live text: each its root and the byte spans its
/// characters take there, in order. A copy standing whole there (one span) isn't one.
fn split_in(live_now: &[(String, Vec<u32>)], live_only: &HashSet<Vec<u32>>) -> Spans {
    let mut out: Spans = Vec::new();
    for own in live_only {
        for (root, ids) in live_now {
            let mut spans: Vec<Range<usize>> = Vec::new();
            for (b, n) in ids.iter().enumerate() {
                if own.binary_search(n).is_err() {
                    continue;
                }
                match spans.last_mut() {
                    Some(l) if l.end == b => l.end = b + 1,
                    _ => spans.push(b..b + 1),
                }
            }
            if spans.len() > 1 {
                out.push((root.clone(), spans));
            }
        }
    }
    out.sort_by(|x, y| (&x.0, x.1[0].start).cmp(&(&y.0, y.1[0].start)));
    out
}

/// Version `v`'s marked characters, as byte spans of its text as stored, if its text is the state's
/// (an unknown byte fits any; what a purge cut from it stands as unknown bytes): `None` when it
/// isn't.
/// `spans` of `text` (byte offsets) widened to whole characters, and merged: the walk knows a blank
/// (what a purge took from a record) only by its bytes, so a mark can cover a part of a character
/// a version holds there; the character then goes whole (one too many, never one too few). The
/// plant (`walk-cuts-inside-characters`): the bytes as they are.
fn on_characters(text: &str, spans: Vec<Range<usize>>) -> Vec<Range<usize>> {
    if crate::beta_plant::planted("walk-cuts-inside-characters") {
        return spans;
    }
    let mut out: Vec<Range<usize>> = Vec::with_capacity(spans.len());
    for mut r in spans {
        r.end = r.end.min(text.len());
        while r.start > 0 && !text.is_char_boundary(r.start) {
            r.start -= 1;
        }
        while !text.is_char_boundary(r.end) {
            r.end += 1;
        }
        match out.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

fn cut_of(w: &Walker, v: &VersionAt<'_>, states: &[(String, State)]) -> Option<Spans> {
    let mut out = Vec::new();
    for r in &v.roots {
        let (_, state) = states.iter().find(|(root, _)| root == r.root)?;
        // the version's text before any purge: its cut spans as unknown bytes
        let (full, stored_at) = before_purges(r);
        if !text_fits(&full, &state.bytes) {
            return None;
        }
        let mut spans: Vec<Range<usize>> = Vec::new();
        for (k, n) in state.ids.iter().enumerate() {
            let Some(at) = stored_at[k] else { continue };
            if !w.marked.contains(n) {
                continue;
            }
            match spans.last_mut() {
                Some(l) if l.end == at => l.end = at + 1,
                _ => spans.push(at..at + 1),
            }
        }
        out.push((r.root.to_owned(), on_characters(r.text, spans)));
    }
    Some(out)
}

/// A person's removal, by the versions' authors: a version whose row names `pid` loses those runs
/// (with what the walk lined up); a version with no row can't be checked by author, so it is
/// searched for what they wrote ([`Found::written`]) and listed ([`Found::unknown_authors`]),
/// never taken as clean.
fn by_author(
    found: &mut Found,
    texts: &VersionTexts,
    contents: &HashMap<VersionId, crate::store::Version>,
    authors: &HashMap<VersionId, crate::store::Authors>,
    pid: &str,
) {
    let queries: Vec<TextQuery> = found
        .written
        .iter()
        .filter_map(|s| TextQuery::new(s).ok())
        .collect();
    for (vid, _, roots) in texts {
        let Some(v) = contents.get(vid) else { continue };
        // the plant: a version without authors is taken as clean
        let known = authors.get(vid);
        if known.is_none() && crate::beta_plant::planted("walk-unknown-authors-clean") {
            found.unchecked.retain(|x| x != vid);
            continue;
        }
        let runs = known.map(|a| a.runs());
        let mut add: Spans = Vec::new();
        for (root, text, red) in roots {
            let spans: Vec<Range<usize>> = match &runs {
                Some(runs) => {
                    let Some(at) = v.content.iter().position(|(r, _)| r == root) else {
                        continue;
                    };
                    let Some(runs) = runs.get(at) else { continue };
                    let cuts: Vec<(u64, u64)> = red
                        .iter()
                        .filter(|x| &x.root == root)
                        .map(|x| (x.start, x.len))
                        .collect();
                    let mut o = 0u64;
                    let mut out = Vec::new();
                    for (len, who) in runs {
                        if *who == Some(pid) {
                            out.extend(stored_spans(&cuts, o, o + len, text.len()));
                        }
                        o += len;
                    }
                    out
                }
                None => {
                    let chars: Vec<Option<char>> = text.chars().map(Some).collect();
                    let at: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
                    let mut out = Vec::new();
                    for q in &queries {
                        for p in q.places(&chars, false) {
                            out.push(at[p.start]..at.get(p.end).copied().unwrap_or(text.len()));
                        }
                    }
                    out
                }
            };
            if !spans.is_empty() {
                add.push((root.clone(), on_characters(text, spans)));
            }
        }
        found.unchecked.retain(|x| x != vid);
        if known.is_none() {
            found.unknown_authors.push(*vid);
        }
        if add.is_empty() {
            continue;
        }
        let entry = found.versions.entry(*vid).or_default();
        for (root, spans) in add {
            match entry.iter_mut().find(|(r, _)| *r == root) {
                Some((_, s)) => s.extend(spans),
                None => entry.push((root, spans)),
            }
        }
        for (_, s) in entry.iter_mut() {
            s.sort_by_key(|r| r.start);
            let mut merged: Vec<Range<usize>> = Vec::new();
            for r in s.drain(..) {
                match merged.last_mut() {
                    Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
                    _ => merged.push(r),
                }
            }
            *s = merged;
        }
    }
}

/// `lo..hi` of a version's text before any purge, as byte spans of its text as stored (`cuts`: what
/// purges took, `(start, len)` in the text before any purge; a part inside one is gone already).
fn stored_spans(cuts: &[(u64, u64)], lo: u64, hi: u64, stored_len: usize) -> Vec<Range<usize>> {
    let mut cuts = cuts.to_vec();
    cuts.sort_unstable();
    // the parts of the text before any purge that stand, each with where it starts as stored
    let mut kept: Vec<(u64, u64, u64)> = Vec::new();
    let (mut at, mut gone) = (0u64, 0u64);
    for (s, l) in cuts {
        if s > at {
            kept.push((at, s, at - gone));
        }
        let end = s + l;
        if end > at {
            gone += end - s.max(at);
            at = end;
        }
    }
    kept.push((at, u64::MAX, at - gone));
    let mut out = Vec::new();
    for (a, b, st) in kept {
        let (x, y) = (lo.max(a), hi.min(b));
        if x < y {
            let (x, y) = ((st + x - a) as usize, (st + y - a) as usize);
            if x < stored_len {
                out.push(x..y.min(stored_len));
            }
        }
    }
    out
}

/// What a purge asks the walk ([`Session::walk_for`]).
pub(super) enum Asked<'a> {
    Text(&'a TextQuery),
    /// A person's removal: their changes, and their id (as versions' authors name them).
    Wrote {
        changes: HashSet<Seq>,
        pid: &'a str,
    },
    Changed(&'a crate::store::Pick),
}

/// The read-back's rounds before the purge goes wider, to the whole history before now.
pub(super) const READ_BACK_ROUNDS: usize = 3;

/// What a purge takes, by the walk ([`Session::walk_for`]).
#[derive(Debug, Default)]
pub(crate) struct Walked {
    pub found: Found,
    /// The read-back still found the text after its rounds: the whole history before now goes.
    pub whole: bool,
    /// How many rounds the read-back took to find nothing more.
    pub rounds: usize,
    /// The versions' roots the walk cut: (version, root) -> the text as it goes into the store, and
    /// its root's cuts in the coordinates of the text before any purge.
    pub versions: HashMap<(VersionId, String), (String, Vec<crate::store::Redaction>)>,
    /// Where the text still stands in the document split by later edits, as the walk over what
    /// remains found it ([`Found::split`]).
    pub split: Spans,
}

impl Walked {
    /// Whether hunk `i` of root `root` of change `seq`'s record goes.
    pub(crate) fn takes_hunk(&self, seq: Seq, root: &str, i: usize) -> bool {
        self.found.hunks.contains(&(seq, root.to_owned(), i))
    }

    /// Whether that hunk goes whole for a piece of it: a marked character among others.
    pub(crate) fn takes_hunk_for_a_piece(&self, seq: Seq, root: &str, i: usize) -> bool {
        self.found.mixed.contains(&(seq, root.to_owned(), i))
    }

    /// Whether that hunk has a marked character on the side its change inserted.
    pub(crate) fn takes_inserted(&self, seq: Seq, root: &str, i: usize) -> bool {
        self.found.inserted.contains(&(seq, root.to_owned(), i))
    }

    /// Whether that hunk's replaced side holds a marked character among others.
    pub(crate) fn replaced_for_a_piece(&self, seq: Seq, root: &str, i: usize) -> bool {
        self.found
            .replaced_mixed
            .contains(&(seq, root.to_owned(), i))
    }

    /// Version `vid`'s root `root` as the walk cut it, if it did.
    pub(crate) fn version_root(
        &self,
        vid: VersionId,
        root: &str,
    ) -> Option<&(String, Vec<crate::store::Redaction>)> {
        self.versions.get(&(vid, root.to_owned()))
    }
}

impl super::Session {
    /// The walk for a purge of a live text doc: what it takes, then the read-back, which walks
    /// again over what will remain with the text as written only, and takes what it still finds;
    /// after [`READ_BACK_ROUNDS`] rounds that still find something, the whole history before now.
    pub(super) fn walk_for(
        &self,
        st: &mut super::State,
        asked: &Asked<'_>,
    ) -> super::Result<Walked> {
        use crate::store::cut_version_text;
        let store = self.store(st)?.clone();
        // the map from scratch (what blame's own check compares with), never the kept one: what
        // a purge takes agrees with blame even if the kept map has drifted
        #[cfg(test)]
        let started = std::time::Instant::now();
        let prov = self.rebuild_prov(st)?;
        #[cfg(test)]
        let map = started.elapsed();
        let prov = &prov;
        let units = st.doc.units();
        let mut live: Vec<LiveRoot<'_>> = Vec::new();
        for (root, text) in &st.texts {
            let text = text.as_str();
            let mut ids = Vec::with_capacity(text.len());
            let mut at = 0;
            for r in prov.query(root, text, 0, text.len()) {
                let first = r.root.unwrap_or(r.id);
                let mut k = 0;
                for c in text[at..at + r.bytes as usize].chars() {
                    ids.push((first.client, first.clock + k));
                    k += units.of_char(c);
                }
                at += r.bytes as usize;
            }
            live.push((root, text, ids));
        }
        let shapes = store.change_shapes(self.doc_id, 0)?;
        // changes waiting for a yes or no: what they inserted stays unless a marked character is in it
        let waiting: HashSet<Seq> = store
            .approvals(self.doc_id)?
            .into_iter()
            .filter(|(_, a)| a.state == crate::store::ApprovalState::Pending)
            .map(|(s, _)| s)
            .collect();
        let mut records: HashMap<Seq, RevertRecord> =
            store.revert_records(self.doc_id)?.into_iter().collect();
        let infos = store.version_infos(self.doc_id)?;
        let contents: HashMap<VersionId, crate::store::Version> =
            store.versions(self.doc_id)?.into_iter().collect();
        let mut texts: VersionTexts = Vec::new();
        for info in infos.iter().rev() {
            let Some(v) = contents.get(&info.id) else {
                continue;
            };
            // the plant: the versions cut before an agent's change are left out of the walk
            if info.reason == crate::store::VersionReason::BeforeAgent
                && crate::beta_plant::planted("walk-skips-agent-versions")
            {
                continue;
            }
            let roots = v
                .content
                .iter()
                .filter_map(|(r, n)| {
                    Some((r.clone(), n.as_text()?.to_owned(), info.redacted.clone()))
                })
                .collect();
            texts.push((info.id, info.seq, roots));
        }
        texts.sort_by_key(|v| std::cmp::Reverse((v.1, v.0)));
        let run = |records: &HashMap<Seq, RevertRecord>, texts: &VersionTexts, ask: &Ask<'_>| {
            let steps: Vec<Step<'_>> = shapes
                .iter()
                .rev()
                .map(|(seq, shape)| Step {
                    seq: *seq,
                    record: records.get(seq),
                    shape,
                })
                .collect();
            let versions: Vec<VersionAt<'_>> = texts
                .iter()
                .map(|(id, seq, roots)| VersionAt {
                    id: *id,
                    seq: *seq,
                    roots: roots
                        .iter()
                        .map(|(root, text, red)| VersionRoot {
                            root,
                            text,
                            cut: red
                                .iter()
                                .filter(|x| &x.root == root)
                                .map(|x| (x.start, x.len))
                                .collect(),
                        })
                        .collect(),
                })
                .collect();
            walk(units, &live, &steps, &versions, ask)
        };
        let pick_of;
        let ask = match asked {
            Asked::Text(q) => Ask::Text {
                query: q,
                unknown_fits: true,
            },
            Asked::Wrote { changes, .. } => Ask::Wrote(changes),
            Asked::Changed(p) => {
                pick_of = |s: Seq| p.has(s);
                Ask::Changed(&pick_of)
            }
        };
        let mut out = Walked {
            found: run(&records, &texts, &ask),
            ..Walked::default()
        };
        if let Asked::Wrote { pid, .. } = asked {
            let vs: Vec<(VersionId, &crate::store::Version)> =
                contents.iter().map(|(k, v)| (*k, v)).collect();
            let authors = store.versions_authors(self.doc_id, &vs)?;
            by_author(&mut out.found, &texts, &contents, &authors, pid);
        }
        out.split = out.found.split.clone();
        let orig = texts.clone();
        let exact = match asked {
            Asked::Text(query) => Some(Ask::Text {
                query,
                unknown_fits: false,
            }),
            _ => None,
        };
        // the read-back: what will remain, walked again for the text as written
        loop {
            for (seq, root, i) in &out.found.hunks {
                let h = records
                    .get_mut(seq)
                    .and_then(|r| r.roots.iter_mut().find(|x| &x.root == root))
                    .and_then(|r| r.hunks.get_mut(*i));
                if let Some(h) = h {
                    let key = (*seq, root.clone(), *i);
                    if waiting.contains(seq) && !out.found.inserted.contains(&key) {
                        h.deleted.clear();
                        if let Some(r) = h.roots.as_mut() {
                            r.deleted.clear();
                        }
                        h.replaced_gone = true;
                    } else {
                        h.insert.clear();
                        h.deleted.clear();
                        h.redacted = true;
                    }
                }
            }
            for (vid, _, roots) in texts.iter_mut() {
                let Some(cuts) = out.found.versions.get(vid) else {
                    continue;
                };
                for (root, text, red) in roots.iter_mut() {
                    let Some((_, spans)) = cuts.iter().find(|(r, _)| r == root) else {
                        continue;
                    };
                    if spans.is_empty() {
                        continue;
                    }
                    *text = cut_version_text(text, spans, root, red);
                }
            }
            out.found.versions.clear();
            let Some(exact) = &exact else { break };
            // the plant: nothing is read back
            if crate::beta_plant::planted("walk-read-back-skipped") {
                break;
            }
            let again = run(&records, &texts, exact);
            out.split = again.split.clone();
            // (tests: a read-back that always finds more, to reach what comes after its rounds)
            #[cfg(test)]
            let finds = again.places > 0 || FIND_ALWAYS.with(std::cell::Cell::get);
            #[cfg(not(test))]
            let finds = again.places > 0;
            if !finds {
                break;
            }
            out.rounds += 1;
            if out.rounds >= READ_BACK_ROUNDS {
                // the plant: what is left stands, nothing goes wider
                out.whole = !crate::beta_plant::planted("walk-stays-narrow");
                break;
            }
            out.found.hunks.extend(again.hunks);
            out.found.mixed.extend(again.mixed);
            out.found.inserted.extend(again.inserted);
            out.found.replaced_mixed.extend(again.replaced_mixed);
            out.found.versions = again.versions;
        }
        // what a revert would put back: a record's piece put back where the revert puts it, between
        // the characters of today's text, that makes a piece of the text the live text doesn't hold
        // goes too (by bytes: the characters beside it now may be others, with the same letters).
        // One look a record hunk, at its own place: the work grows with the records, not the text
        if let (Asked::Text(query), false) = (asked, out.whole) {
            if !crate::beta_plant::planted("purge-put-back-unchecked") {
                let mut edges: HashMap<Seq, Vec<crate::session::carry::Edges>> = HashMap::new();
                let ix = self.revert_index(st)?;
                for (seq, rec) in &records {
                    let open = rec.roots.iter().any(|r| {
                        r.hunks
                            .iter()
                            .any(|h| put_back_open(h, waiting.contains(seq)))
                    });
                    if open {
                        if let Some(e) = ix.edges(*seq) {
                            edges.insert(*seq, e);
                        }
                    }
                }
                let pieces = text_pieces(query);
                let lives: HashMap<&str, (&str, HashSet<[u8; MIN_MATCH]>)> = st
                    .texts
                    .iter()
                    .map(|(r, t)| (*r, (t.as_str(), held_pieces(t.as_str(), &pieces))))
                    .collect();
                for (seq, rec) in &records {
                    let Some(edges) = edges.get(seq) else {
                        continue;
                    };
                    for r in &rec.roots {
                        let mut at = edges.iter().filter(|e| e.0 == r.root);
                        for (i, h) in r.hunks.iter().enumerate() {
                            let Some((_, start, end, _, _)) = at.next() else {
                                break;
                            };
                            let key = (*seq, r.root.clone(), i);
                            if !put_back_open(h, waiting.contains(seq))
                                || out.found.hunks.contains(&key)
                            {
                                continue;
                            }
                            let Some((live, held)) = lives.get(r.root.as_str()) else {
                                continue;
                            };
                            if puts_back_a_piece(live, held, *start, *end, &h.deleted, &pieces) {
                                if !h.insert.is_empty() && !waiting.contains(seq) {
                                    out.found.mixed.insert(key.clone());
                                }
                                out.found.hunks.insert(key);
                            }
                        }
                    }
                }
            }
        }
        for ((vid, _, roots), (_, _, was)) in texts.into_iter().zip(orig) {
            for ((root, text, red), (_, before, _)) in roots.into_iter().zip(was) {
                if text != before {
                    out.versions.insert((vid, root), (text, red));
                }
            }
        }
        #[cfg(test)]
        TIMES.with(|t| t.set((map, started.elapsed() - map)));
        Ok(out)
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the last walk's time on this thread, (the map built from scratch, the walk).
    static TIMES: std::cell::Cell<(std::time::Duration, std::time::Duration)> =
        const { std::cell::Cell::new((std::time::Duration::ZERO, std::time::Duration::ZERO)) };
}

/// Tests: the last walk's time on this thread: (the map built from scratch, the walk after it).
#[cfg(test)]
pub(crate) fn last_walk_times() -> (std::time::Duration, std::time::Duration) {
    TIMES.with(|t| t.get())
}

#[cfg(test)]
thread_local! {
    /// Tests: the read-back finds more every round ([`read_back_always_finds`]).
    static FIND_ALWAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Tests: on this thread, the read-back finds more every round, so a purge reaches what comes
/// after its rounds (the whole history before now).
#[cfg(test)]
pub(crate) fn read_back_always_finds(on: bool) {
    FIND_ALWAYS.with(|f| f.set(on));
}

/// Tests: each root of the live text, and each of its bytes' writer as the last walk on this thread
/// found it (the change that first wrote it; `None` if the walk didn't reach it).
#[cfg(test)]
type LiveWriters = Vec<(String, Vec<Option<Seq>>)>;

#[cfg(test)]
thread_local! {
    static LIVE_WRITERS: std::cell::RefCell<LiveWriters> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Tests: [`LIVE_WRITERS`], as the last walk on this thread left it.
#[cfg(test)]
pub(crate) fn last_live_writers() -> LiveWriters {
    LIVE_WRITERS.with(|l| l.borrow().clone())
}

/// Tests: each version the walk lined up, each of its roots' bytes as it stood there (unknown where a
/// purge took them), and each byte's writer.
#[cfg(test)]
type VersionWriters = Vec<(VersionId, Vec<(String, Vec<u8>, Vec<Option<Seq>>)>)>;

#[cfg(test)]
thread_local! {
    static VERSION_WRITERS: std::cell::RefCell<VersionWriters> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Tests: [`VERSION_WRITERS`], as the last walk on this thread left it.
#[cfg(test)]
pub(crate) fn last_version_writers() -> VersionWriters {
    VERSION_WRITERS.with(|l| l.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::on_characters;

    /// A version's marked bytes go at whole characters: a span that starts or ends inside a
    /// character longer than a byte is widened to the whole character (one too many), never cut
    /// inside it. The walk's cuts of versions (by character and by authors) all pass here.
    /// `MPC_BETA_PLANT=walk-cuts-inside-characters` (the spans left at bytes) fails at the row's
    /// assert.
    #[test]
    fn a_cut_is_widened_to_whole_characters() {
        // a: 0, é: 1..3, 日: 3..6, 😀: 6..10, e: 10, a combining mark: 11..13, b: 13
        let text = "aé日😀e\u{301}b";
        let spans = vec![2..3, 4..5, 7..8, 12..13];
        let got = on_characters(text, spans);
        assert_eq!(
            got,
            vec![1..10, 11..13],
            "row: the spans are widened to whole characters"
        );
        assert!(
            got.iter()
                .all(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end)),
            "control: every span is on characters: {got:?}"
        );
    }
}
