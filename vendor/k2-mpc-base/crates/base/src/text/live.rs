//! A doc's live text with an index of its line breaks and UTF-16 units, so an edit finds its line
//! number and its place in the engine's units without reading the text from the top.
//!
//! **The index** is a list of blocks, each a run of about [`TARGET`] bytes of the text with how
//! many line breaks and UTF-16 units it holds. A lookup adds up the blocks before it and reads the
//! text inside one.
//!
//! **It can't go stale: it belongs to one text, and a text never changes.** [`LiveText`] holds both. An edit
//! makes a new one ([`LiveText::edited`]), its blocks the old one's with the change counted in, and so
//! does an outside save, whose new text is also the engine's read back. Any other text a session takes
//! (a load, a reload after a fault, an outside save the engine's text disagrees with, the doc's text
//! taken back by the canary) is a new one with no index, built when one is first asked for. No
//! path carries an index from one text to another, so none has to remember to update it. Debug
//! builds count every edited text's blocks afresh ([`LiveText::edited`]).
//!
//! **Memory:** 12 bytes a block. Two neighbours always hold more than [`TARGET`] bytes between
//! them, so it is at most 0.6% of the text (0.3% as built), and one block for a small one.

use std::ops::{AddAssign, Deref, SubAssign};
use std::sync::OnceLock;

use super::diff::{self, Hunk};

/// A block's bytes as built.
const TARGET: usize = 4096;
/// A block larger than this is cut again.
const MOST: usize = 2 * TARGET;

/// A run of the text: its bytes, and the line breaks and UTF-16 units in them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Block {
    bytes: u32,
    breaks: u32,
    utf16: u32,
}

impl Block {
    /// `b` counted (whole characters of UTF-8, or a run cut inside one: each character is
    /// counted at its first byte).
    fn of(b: &[u8]) -> Self {
        text_work!(walked, b.len() as u64);
        Self::counted(b)
    }
    fn counted(b: &[u8]) -> Self {
        let n = |f: fn(u8) -> bool| b.iter().filter(|&&c| f(c)).count() as u32;
        let scalars = crate::beta_plant::planted("utf16-counts-scalars");
        Self {
            bytes: b.len() as u32,
            breaks: n(|c| c == b'\n'),
            // one unit a character, and a second outside the BMP (four bytes of UTF-8)
            utf16: n(|c| c & 0xC0 != 0x80) + if scalars { 0 } else { n(|c| c >= 0xF0) },
        }
    }
    fn bytes(self) -> usize {
        self.bytes as usize
    }
}

impl AddAssign for Block {
    fn add_assign(&mut self, o: Self) {
        self.bytes += o.bytes;
        self.breaks += o.breaks;
        self.utf16 += o.utf16;
    }
}

impl SubAssign for Block {
    fn sub_assign(&mut self, o: Self) {
        self.bytes -= o.bytes;
        self.breaks -= o.breaks;
        self.utf16 -= o.utf16;
    }
}

/// The index of one text (module docs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Blocks(Vec<Block>);

impl Blocks {
    fn of(s: &str) -> Self {
        let mut v = Vec::with_capacity(s.len() / (TARGET - 3) + 1);
        Self::cut(s, &mut v);
        v.shrink_to_fit();
        Self(v)
    }

    /// `s` as blocks of [`TARGET`] bytes (the last shorter), onto `out`.
    fn cut(s: &str, out: &mut Vec<Block>) {
        let mut at = 0;
        while at < s.len() {
            let mut end = (at + TARGET).min(s.len());
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            out.push(Block::of(&s.as_bytes()[at..end]));
            at = end;
        }
    }

    /// The index of `new`, which `hunks` (canonical) make of `old`, whose index this is: each
    /// hunk's text counted out of and into the blocks it meets, nothing else read (but a block
    /// grown past [`MOST`], cut again).
    fn after(&self, old: &str, hunks: &[Hunk], new: &str) -> Self {
        let (none, old) = ([Block::default()], old.as_bytes());
        let blocks = match self.0.is_empty() {
            true => &none[..],
            false => &self.0[..],
        };
        let keeps_deleted = crate::beta_plant::planted("block-keeps-deleted");
        let mut met: Vec<Block> = Vec::with_capacity(blocks.len());
        let mut hunks = hunks.iter().peekable();
        let mut from = 0;
        for (k, b) in blocks.iter().enumerate() {
            let (to, last) = (from + b.bytes(), k + 1 == blocks.len());
            let mut now = *b;
            while let Some(h) = hunks.peek() {
                // an insertion between two blocks is the second's
                if h.start > to || (h.start == to && !last) {
                    break;
                }
                let (lo, hi) = (h.start.max(from), h.end.min(to));
                if (lo, hi) == (from, to) {
                    now -= *b;
                } else if lo < hi {
                    let mut gone = Block::of(&old[lo..hi]);
                    if keeps_deleted {
                        gone.breaks = 0;
                    }
                    now -= gone;
                }
                if h.start >= from {
                    now += Block::of(h.insert.as_bytes());
                }
                if h.end > to {
                    break;
                }
                hunks.next();
            }
            if now.bytes > 0 {
                met.push(now);
            }
            from = to;
        }
        // cut what grew too large, join what shrank
        let mut out: Vec<Block> = Vec::with_capacity(met.len());
        let mut at = 0;
        for b in met {
            let end = at + b.bytes();
            match out.last_mut() {
                _ if b.bytes() > MOST => Self::cut(&new[at..end], &mut out),
                Some(p) if p.bytes() + b.bytes() <= TARGET => *p += b,
                _ => out.push(b),
            }
            at = end;
        }
        out.shrink_to_fit();
        Self(out)
    }

    /// Whether this is `s`'s index: every block counted afresh.
    fn holds(&self, s: &str) -> bool {
        let mut at = 0;
        self.0.iter().all(|b| {
            let run = s.as_bytes().get(at..at + b.bytes());
            at += b.bytes();
            b.bytes > 0 && s.is_char_boundary(at) && run.map(Block::counted) == Some(*b)
        }) && at == s.len()
    }
}

/// A text a session holds, and its index once something asked for it (module docs).
#[derive(Clone, Default)]
pub(crate) struct LiveText {
    text: String,
    blocks: OnceLock<Blocks>,
}

impl From<String> for LiveText {
    fn from(text: String) -> Self {
        Self {
            text,
            blocks: OnceLock::new(),
        }
    }
}

impl Deref for LiveText {
    type Target = String;
    fn deref(&self) -> &String {
        &self.text
    }
}

impl PartialEq for LiveText {
    fn eq(&self, o: &Self) -> bool {
        self.text == o.text
    }
}

impl std::fmt::Debug for LiveText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.text.fmt(f)
    }
}

impl LiveText {
    fn blocks(&self) -> &Blocks {
        self.blocks.get_or_init(|| Blocks::of(&self.text))
    }

    /// The text `hunks` (canonical, on this text) make, with its index.
    pub fn edited(&self, hunks: &[Hunk]) -> Self {
        let text = diff::apply(&self.text, hunks);
        let blocks = self.blocks().after(&self.text, hunks, &text);
        debug_assert!(blocks.holds(&text), "an edited text's index counts it");
        Self {
            text,
            blocks: OnceLock::from(blocks),
        }
    }

    /// The bytes its index holds (0: not built).
    pub fn index_bytes(&self) -> usize {
        let b = self.blocks.get();
        b.map_or(0, |b| b.0.capacity() * std::mem::size_of::<Block>())
    }

    /// Tests only: whether its index, if built, is the text's counted afresh.
    #[cfg(test)]
    pub fn index_holds(&self) -> Option<bool> {
        self.blocks.get().map(|b| b.holds(&self.text))
    }

    /// Its lines: one more than its line breaks, as [`crate::session::position::line_count`]
    /// counts them.
    pub fn line_count(&self) -> usize {
        let breaks: usize = self.blocks().0.iter().map(|b| b.breaks as usize).sum();
        breaks + usize::from(!crate::beta_plant::planted("line-count-drops-the-last"))
    }

    /// The 1-based line holding byte `at` (clamped to the text).
    pub fn line_of(&self, at: usize) -> usize {
        self.counts().breaks(at.min(self.text.len())) + 1
    }

    /// Where line `line` (1-based) starts, if the text has it.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        // past this many line breaks
        let nth = line.checked_sub(1)?;
        if nth == 0 {
            return Some(0);
        }
        let (mut at, mut seen) = (0, 0);
        for b in &self.blocks().0 {
            let breaks = b.breaks as usize;
            if seen + breaks >= nth {
                let run = &self.text.as_bytes()[at..at + b.bytes()];
                let mut ends = run.iter().enumerate().filter(|&(_, &c)| c == b'\n');
                let k = ends.nth(nth - seen - 1)?.0;
                text_work!(walked, k as u64);
                let past = usize::from(!crate::beta_plant::planted("line-starts-at-its-break"));
                return Some(at + k + past);
            }
            (at, seen) = (at + b.bytes(), seen + breaks);
        }
        None
    }

    /// Where the line byte `at` is in starts, reading only the blocks that hold its ends: a line
    /// longer than a block costs what a short one does.
    pub(crate) fn start_of_line(&self, at: usize) -> usize {
        self.start_of_line_from(at, &mut Seen::default())
    }

    /// [`LiveText::start_of_line`] of a place at or past every one asked with this `seen`: the
    /// index is read on from there.
    pub(crate) fn start_of_line_from(&self, at: usize, seen: &mut Seen) -> usize {
        let text = self.text.as_bytes();
        let blocks = &self.blocks().0;
        self.seek(at, seen);
        let Seen { mut k, mut from } = *seen;
        let mut to = at;
        loop {
            let found = text[from..to].iter().rposition(|&c| c == b'\n');
            text_work!(walked, (to - found.map_or(from, |j| from + j)) as u64);
            if let Some(j) = found {
                return from + j + 1;
            }
            // back to a block with a break in it
            loop {
                let Some(b) = k.checked_sub(1).map(|j| blocks[j]) else {
                    return 0;
                };
                (k, to) = (k - 1, from);
                from -= b.bytes();
                if b.breaks > 0 {
                    break;
                }
            }
        }
    }

    /// The first line break at or past byte `at`, if any, read as [`LiveText::start_of_line`] is.
    pub(crate) fn next_break(&self, at: usize) -> Option<usize> {
        self.next_break_from(at, &mut Seen::default())
    }

    /// [`LiveText::next_break`] of a place at or past every one asked with this `seen`.
    pub(crate) fn next_break_from(&self, at: usize, seen: &mut Seen) -> Option<usize> {
        let text = self.text.as_bytes();
        self.seek(at, seen);
        let mut from = seen.from;
        for b in &self.blocks().0[seen.k..] {
            loop_work!("lines: index blocks passed", 1);
            let to = from + b.bytes();
            if to > at && b.breaks > 0 {
                let lo = from.max(at);
                let found = text[lo..to].iter().position(|&c| c == b'\n');
                text_work!(walked, found.unwrap_or(to - lo) as u64);
                if let Some(j) = found {
                    return Some(lo + j);
                }
            }
            from = to;
        }
        None
    }

    /// On to the block that holds byte `at` (past the last one for the text's end).
    fn seek(&self, at: usize, seen: &mut Seen) {
        let blocks = &self.blocks().0;
        // the old way: from the text's start each time
        old_way! {
            let (mut k, mut from) = (0, 0);
            while k < blocks.len() && from + blocks[k].bytes() <= at {
                from += blocks[k].bytes();
                k += 1;
            }
            *seen = Seen { k, from };
            return;
        }
        while let Some(b) = blocks.get(seen.k).filter(|b| seen.from + b.bytes() <= at) {
            loop_work!("lines: index blocks passed", 1);
            seen.from += b.bytes();
            seen.k += 1;
        }
    }

    /// A reader of counts up to places in the text, each at or past the one before.
    pub fn counts(&self) -> Counts<'_> {
        Counts {
            text: self.text.as_bytes(),
            blocks: self.blocks().0.iter(),
            end: 0,
            through: Block::default(),
            now: Block::default(),
        }
    }
}

/// The block a search of a text's lines has come to, and where it starts.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Seen {
    k: usize,
    from: usize,
}

/// The line breaks and UTF-16 units before a place in a text ([`LiveText::counts`]): from the
/// last place asked for while the next is in the same block, so many places in a row cost one
/// read of the text between them at most.
pub(crate) struct Counts<'a> {
    text: &'a [u8],
    blocks: std::slice::Iter<'a, Block>,
    /// The end of the block `now` is in.
    end: usize,
    /// What the text up to `end` holds.
    through: Block,
    /// What the text up to the last place asked for holds.
    now: Block,
}

impl Counts<'_> {
    fn to(&mut self, at: usize) -> Block {
        debug_assert!(at >= self.now.bytes(), "asked in order");
        if crate::beta_plant::planted("counts-from-the-top") {
            return Block::of(&self.text[..at]);
        }
        while at > self.end {
            let Some(b) = self.blocks.next() else { break };
            self.now = self.through;
            self.through += *b;
            self.end = self.through.bytes();
        }
        if at == self.end {
            self.now = self.through;
        }
        self.now += Block::of(&self.text[self.now.bytes()..at]);
        self.now
    }

    /// Line breaks before byte `at`.
    pub fn breaks(&mut self, at: usize) -> usize {
        self.to(at).breaks as usize
    }

    /// UTF-16 units before byte `at` (a character boundary).
    pub fn utf16(&mut self, at: usize) -> u32 {
        self.to(at).utf16
    }
}
