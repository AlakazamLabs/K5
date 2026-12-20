//! The text an owner purges, and the one rule for what holds it (`docs/SESSIONS.md`, "A purge by
//! text"): the **whole** text, in whole strings (a comment, a name, an argument, an address) and in
//! an any-file version's content. Part of it is never enough. The 8-byte windows of
//! [`super::Needles`] are for change records, where an edit can have cut a text in pieces, and for
//! the byte scan, which looks for pieces of 8 bytes and more.
//!
//! - **A short text is a word.** Under [`MIN_MATCH`] bytes it has to stand alone, between anything
//!   that is neither a letter nor a digit: `Ann` is in `Ann's` and `Ann-Marie`, not in `Annex`.
//!   In a script that doesn't mark where a word ends, two characters or more are found anywhere.
//!   One letter, and one character of such a script, say too little: refused ([`ShortText`]).
//! - **Case counts.** A copy in other letters' case is [`Spelling::Different`]: told, and taken only
//!   when the owner asks ([`TextQuery::any_case`]).

use std::io::Read;
use std::ops::Range;

use super::MIN_MATCH;
use crate::text::lines::stands_alone;

/// How a copy of the text is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Spelling {
    /// As the owner wrote it (or, with [`TextQuery::any_case`], in any case).
    Same,
    /// In other case only (`ANN` for `Ann`).
    Different,
}

/// What a reading of a whole file says of a text ([`crate::session::BlobPack::holds_text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TextRead {
    /// All of it was read: how the text is written there, or `None`: it isn't.
    All(Option<Spelling>),
    /// The same for a file with pictures in it: a text inside one can't be read, and the owner is
    /// told so.
    AllButPictures(Option<Spelling>),
    /// All of it was read, and it may still be there as it looks, though no string of the file shows
    /// it: a spreadsheet keeps a date or a price as a number, whatever somebody typed. Not found, it
    /// counts as [`TextRead::NotSearched`], and the owner is told why. For a text that can be how a
    /// number looks, in a file with such numbers, and for no other.
    AllButNumbers {
        found: Option<Spelling>,
        /// As [`TextRead::AllButPictures`].
        pictures: bool,
    },
    /// The file type doesn't search its files, or couldn't read all of this one.
    NotSearched,
}

/// Why a text is too short to purge by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ShortText {
    /// Fewer than two letters or digits.
    Letters,
    /// One character of a script that doesn't mark where a word ends: it is part of many.
    OneCharacter,
}

impl TextRead {
    /// How the text was found to be written, if it was.
    pub fn found(self) -> Option<Spelling> {
        match self {
            TextRead::All(found)
            | TextRead::AllButPictures(found)
            | TextRead::AllButNumbers { found, .. } => found,
            TextRead::NotSearched => None,
        }
    }
}

impl ShortText {
    /// What to tell the owner.
    pub fn describe(self) -> &'static str {
        match self {
            ShortText::Letters => {
                "A text to remove needs at least two letters or digits. Give more of the text, or \
                 delete the comment, the version or the whole history for good"
            }
            ShortText::OneCharacter => {
                "A single character is part of many words here, and the script doesn't show where a \
                 word ends. Give at least two, or delete the comment, the version or the whole \
                 history for good"
            }
        }
    }
}

/// A text to purge (module docs). Its `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct TextQuery {
    text: String,
    folded: String,
    word: bool,
    any_case: bool,
}

impl std::fmt::Debug for TextQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextQuery")
            .field("bytes", &self.text.len())
            .field("word", &self.word)
            .field("any_case", &self.any_case)
            .finish()
    }
}

/// `s` in lower case, letter by letter.
fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

/// A script written without spaces between words, or with endings joined to them: Chinese and
/// Japanese ([`stands_alone`], the list that says who wrote a character has too), Korean, Thai, Lao,
/// Burmese, Khmer.
fn unspaced(c: char) -> bool {
    (stands_alone(c) && !phonetic_left_out(c))
        || matches!(u32::from(c),
            0x0e00..=0x0eff | 0x1000..=0x109f | 0x1100..=0x11ff | 0x1780..=0x17ff
            | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xffa0..=0xffdc)
}

/// The planted fault [`crate::differential::Tier0VerbMutant::PhoneticSignsLeftOut`]: a phonetic
/// sign of Chinese is read as a letter of a longer word.
fn phonetic_left_out(c: char) -> bool {
    matches!(c, '\u{3100}'..='\u{312F}' | '\u{31A0}'..='\u{31BF}')
        && plant_on!(
            crate::differential::tier0_verb_mutant()
                == Some(crate::differential::Tier0VerbMutant::PhoneticSignsLeftOut)
        )
}

/// A letter, a digit, or a mark that belongs to the letter before it.
fn in_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(u32::from(c),
            0x0300..=0x036f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff | 0xfe20..=0xfe2f)
}

/// Whether a word goes on from `edge`, the text's own last (or first) character, to its neighbour.
/// Never where either is of a script that doesn't show it.
fn goes_on(edge: Option<char>, next: Option<char>) -> bool {
    let shows = |c: char| in_word(c) && !unspaced(c);
    edge.is_some_and(shows) && next.is_some_and(shows)
}

/// A letter that can also be stored as a plain letter and a mark, or is such a mark: Latin, Greek
/// and Cyrillic letters with an accent.
fn accented(c: char) -> bool {
    let plain = matches!(
        c,
        'Æ' | 'Ð'
            | '×'
            | 'Ø'
            | 'Þ'
            | 'ß'
            | 'æ'
            | 'ð'
            | '÷'
            | 'ø'
            | 'þ'
            | 'Đ'
            | 'đ'
            | 'Ħ'
            | 'ħ'
            | 'ı'
            | 'ĸ'
            | 'Ŀ'
            | 'ŀ'
            | 'Ł'
            | 'ł'
            | 'ŉ'
            | 'Ŋ'
            | 'ŋ'
            | 'Œ'
            | 'œ'
            | 'Ŧ'
            | 'ŧ'
            | 'ſ'
    );
    !plain
        && matches!(u32::from(c),
            0x00c0..=0x017f | 0x01cd..=0x01dc | 0x01de..=0x01e3 | 0x01e6..=0x01f0 | 0x01f4..=0x01f5
            | 0x01f8..=0x021b | 0x021e..=0x021f | 0x0226..=0x0233 | 0x0300..=0x036f
            | 0x0386..=0x0390 | 0x03aa..=0x03b0 | 0x03ca..=0x03ce | 0x0400..=0x0401 | 0x0403
            | 0x0407 | 0x040c..=0x040e | 0x0419 | 0x0439 | 0x0450..=0x0451 | 0x0453 | 0x0457
            | 0x045c..=0x045e | 0x04c1..=0x04c2 | 0x04d0..=0x04f9 | 0x1e00..=0x1eff
            | 0x1f00..=0x1fff)
}

/// The same for a Korean syllable (its parts) and a voiced Japanese kana (its mark).
fn composed(c: char) -> bool {
    let kana = "がぎぐげござじずぜぞだぢづでどばびぶべぼぱぴぷぺぽゔガギグゲゴザジズゼゾダヂヅデドバビブベボパピプペポヴ";
    matches!(u32::from(c), 0x1100..=0x11ff | 0xac00..=0xd7a3 | 0x3099..=0x309a) || kana.contains(c)
}

impl TextQuery {
    /// `text` without the space around it. Refused when it is too short to say what it means.
    pub fn new(text: &str) -> Result<Self, ShortText> {
        let text = text.trim().to_owned();
        let word = text.len() < MIN_MATCH;
        let letters = text.chars().filter(|c| c.is_alphanumeric());
        let letters: Vec<char> = letters.take(2).collect();
        if word && letters.len() < 2 {
            return Err(match letters.first() {
                Some(c) if unspaced(*c) => ShortText::OneCharacter,
                _ => ShortText::Letters,
            });
        }
        Ok(TextQuery {
            folded: fold(&text),
            text,
            word,
            any_case: false,
        })
    }

    /// Take copies in any case, too.
    pub fn any_case(mut self, yes: bool) -> Self {
        self.any_case = yes;
        self
    }

    /// What the owner has to know of how this text is stored, if anything: a letter with an accent
    /// can be one character or two, and a copy stored the other way isn't found.
    pub fn note(&self) -> Option<&'static str> {
        if self.text.chars().any(accented) {
            return Some(
                "Letters with accents can be stored in two ways; only the one you gave was looked \
                 for.",
            );
        }
        self.text.chars().any(composed).then_some(
            "Letters of this script can be stored in two ways; only the one you gave was looked for.",
        )
    }

    /// The text, as given.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether `s` holds the text, and how it is written there (the owner's way, if it is there
    /// both ways).
    pub fn find_in(&self, s: &str) -> Option<Spelling> {
        if self.is_in(s, &self.text) {
            return Some(Spelling::Same);
        }
        self.is_in(&fold(s), &self.folded).then(|| self.other())
    }

    /// Whether a purge takes the string `s` for it.
    pub(crate) fn takes(&self, s: &str) -> bool {
        self.find_in(s) == Some(Spelling::Same)
    }

    fn other(&self) -> Spelling {
        match self.any_case {
            true => Spelling::Same,
            false => Spelling::Different,
        }
    }

    fn is_in(&self, s: &str, text: &str) -> bool {
        let mut from = 0;
        while let Some(i) = s[from..].find(text) {
            let (a, b) = (from + i, from + i + text.len());
            let alone = || {
                !goes_on(text.chars().next(), s[..a].chars().next_back())
                    && !goes_on(text.chars().next_back(), s[b..].chars().next())
            };
            if !self.word || alone() {
                return true;
            }
            from = a + s[a..].chars().next().map_or(1, char::len_utf8);
        }
        false
    }

    /// Where the text stands in `s`, a text of which some characters aren't known any more (`None`:
    /// a purge took it). An unknown character fits any of the text's, and is taken for a word's
    /// border too: so a place is said to hold it where it may, never missed where it does. A place
    /// made of unknown characters alone is no place: something of it must be known. Positions are
    /// indexes into `s`. In any case only where [`TextQuery::any_case`] says so.
    pub(crate) fn places(&self, s: &[Option<char>], unknown_fits: bool) -> Vec<Range<usize>> {
        let want: Vec<char> = self.text.chars().collect();
        let low: Vec<String> = want.iter().map(|c| c.to_lowercase().collect()).collect();
        let fits = |c: Option<char>, k: usize| match c {
            None => unknown_fits,
            Some(c) if c == want[k] => true,
            Some(c) => self.any_case && c.to_lowercase().collect::<String>() == low[k],
        };
        let mut out = Vec::new();
        if want.is_empty() || s.len() < want.len() {
            return out;
        }
        for a in 0..=s.len() - want.len() {
            let b = a + want.len();
            if !(a..b).all(|i| fits(s[i], i - a)) || s[a..b].iter().all(Option::is_none) {
                continue;
            }
            let alone = || {
                let before = if a == 0 { None } else { s[a - 1] };
                let after = s.get(b).copied().flatten();
                !goes_on(want.first().copied(), before) && !goes_on(want.last().copied(), after)
            };
            if !self.word || alone() {
                out.push(a..b);
            }
        }
        out
    }

    /// [`TextQuery::find_in`] for the bytes `src` gives: the text as UTF-8, and as UTF-16 either way
    /// round. A short text is looked for in plain text only (UTF-8 to its end): two or three bytes
    /// turn up by chance in any other file, so there it is [`TextRead::NotSearched`].
    pub fn find_in_bytes(&self, src: &mut dyn Read) -> std::io::Result<TextRead> {
        Bytes::of(self).find(src)
    }
}

/// Bytes read at a time.
const READ: usize = 1 << 16;
/// The bytes on either side of a copy that say whether a word goes on: a character of UTF-8, or two
/// units of UTF-16.
const SIDE: usize = 4;

/// The encodings a file's bytes are searched in.
#[derive(Clone, Copy)]
enum Enc {
    Utf8,
    Utf16(fn([u8; 2]) -> u16),
}

impl Enc {
    fn write(self, s: &str) -> Vec<u8> {
        match self {
            Enc::Utf8 => s.as_bytes().to_vec(),
            Enc::Utf16(read) => {
                let le = read([1, 0]) == 1;
                let unit = |u: u16| if le { u.to_le_bytes() } else { u.to_be_bytes() };
                s.encode_utf16().flat_map(unit).collect()
            }
        }
    }

    /// Whether `a` is `b` but for the case of ASCII letters.
    fn same_letters(self, a: &[u8], b: &[u8]) -> bool {
        let low = |u: u16| match u8::try_from(u) {
            Ok(b) => u16::from(b.to_ascii_lowercase()),
            Err(_) => u,
        };
        match self {
            Enc::Utf8 => a.eq_ignore_ascii_case(b),
            Enc::Utf16(read) => {
                let units = |x: &[u8]| -> Vec<u16> {
                    x.chunks_exact(2).map(|p| low(read([p[0], p[1]]))).collect()
                };
                units(a) == units(b)
            }
        }
    }

    /// The character that ends right before `at`, and the one that starts at `at`.
    fn before(self, b: &[u8], at: usize) -> Option<char> {
        match self {
            Enc::Utf8 => (1..=SIDE.min(at)).find_map(|n| {
                let s = std::str::from_utf8(&b[at - n..at]).ok()?;
                s.chars().next_back()
            }),
            Enc::Utf16(read) => {
                let p = b[..at].last_chunk::<2>()?;
                char::from_u32(read(*p).into())
            }
        }
    }

    fn after(self, b: &[u8], at: usize) -> Option<char> {
        match self {
            Enc::Utf8 => (1..=SIDE.min(b.len() - at)).find_map(|n| {
                let s = std::str::from_utf8(&b[at..at + n]).ok()?;
                s.chars().next()
            }),
            Enc::Utf16(read) => {
                let p = b[at..].first_chunk::<2>()?;
                char::from_u32(read(*p).into())
            }
        }
    }
}

/// Whether the bytes given so far are plain text: UTF-8, with no zero byte.
struct Plain {
    ok: bool,
    /// A character cut by the end of the last piece.
    cut: Vec<u8>,
}

impl Plain {
    fn push(&mut self, piece: &[u8]) {
        if !self.ok {
            return;
        }
        self.cut.extend_from_slice(piece);
        let (good, cut) = match std::str::from_utf8(&self.cut) {
            Ok(_) => (true, self.cut.len()),
            Err(e) => (e.error_len().is_none(), e.valid_up_to()),
        };
        self.ok = good && !self.cut.contains(&0);
        self.cut.drain(..cut);
    }

    fn at_end(&self) -> bool {
        self.ok && self.cut.is_empty()
    }
}

/// A query's text as a file's bytes may hold it.
struct Bytes<'a> {
    q: &'a TextQuery,
    /// Each encoding with the text as given first, then in lower and in upper case.
    forms: Vec<(Enc, Vec<u8>)>,
    /// The first bytes a copy can have.
    first: [bool; 256],
    longest: usize,
}

impl<'a> Bytes<'a> {
    fn of(q: &'a TextQuery) -> Self {
        let upper: String = q.text.chars().flat_map(char::to_uppercase).collect();
        let mut forms = Vec::new();
        let mut first = [false; 256];
        let wide = [
            Enc::Utf16(u16::from_le_bytes),
            Enc::Utf16(u16::from_be_bytes),
        ];
        let wide = wide.into_iter().filter(|_| !q.word);
        for enc in std::iter::once(Enc::Utf8).chain(wide) {
            for s in [&q.text, &q.folded, &upper] {
                let b = enc.write(s);
                first[usize::from(b[0].to_ascii_lowercase())] = true;
                first[usize::from(b[0].to_ascii_uppercase())] = true;
                forms.push((enc, b));
            }
        }
        let longest = forms.iter().map(|f| f.1.len()).max().unwrap_or(0);
        Bytes {
            q,
            forms,
            first,
            longest,
        }
    }

    fn find(&self, src: &mut dyn Read) -> std::io::Result<TextRead> {
        // what is kept from one read for the next: a copy cut by its end, with what is beside it
        let keep = self.longest + 2 * SIDE;
        let mut buf = vec![0u8; keep + READ];
        let (mut have, mut start) = (0, true);
        let mut plain = Plain {
            ok: true,
            cut: Vec::new(),
        };
        let mut best: Option<Spelling> = None;
        loop {
            let n = match src.read(&mut buf[have..]) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if self.q.word {
                plain.push(&buf[have..have + n]);
                if !plain.ok {
                    return Ok(TextRead::NotSearched);
                }
            }
            have += n;
            let end = n == 0;
            if best != Some(Spelling::Same) {
                best = self.look(&buf[..have], start, end).or(best);
            }
            // (a short text's file is read to its end: is it plain text?)
            if best == Some(Spelling::Same) && !self.q.word {
                return Ok(TextRead::All(best));
            }
            if end {
                return Ok(match !self.q.word || plain.at_end() {
                    true => TextRead::All(best),
                    false => TextRead::NotSearched,
                });
            }
            let tail = have.min(keep);
            buf.copy_within(have - tail..have, 0);
            start &= have == tail;
            have = tail;
        }
    }

    /// A copy in `b`: the file's `start` and `end` are in it or not. One too close to an end that
    /// isn't the file's is left to the next look, which has what is beside it.
    fn look(&self, b: &[u8], start: bool, end: bool) -> Option<Spelling> {
        let mut other = None;
        for i in 0..b.len() {
            if !self.first[usize::from(b[i])] || (i < SIDE && !start) {
                continue;
            }
            for (n, (enc, form)) in self.forms.iter().enumerate() {
                let to = i + form.len();
                if to > b.len() || (to + SIDE > b.len() && !end) {
                    continue;
                }
                let same = n % 3 == 0 && &b[i..to] == form.as_slice();
                if !same && !enc.same_letters(&b[i..to], form) {
                    continue;
                }
                let (first, last) = (self.q.text.chars().next(), self.q.text.chars().next_back());
                let goes_on = goes_on(first, enc.before(b, i)) || goes_on(last, enc.after(b, to));
                if self.q.word && goes_on {
                    continue;
                }
                let found = if same { Spelling::Same } else { self.q.other() };
                if found == Spelling::Same {
                    return Some(found);
                }
                other = Some(found);
            }
        }
        other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str) -> TextQuery {
        TextQuery::new(text).unwrap()
    }

    const SAME: Option<Spelling> = Some(Spelling::Same);
    const OTHER: Option<Spelling> = Some(Spelling::Different);

    /// The phonetic signs of Chinese are each a word, as its characters are: a text of them is held
    /// inside a longer run of them. The same list says who wrote a character.
    #[test]
    fn a_chinese_phonetic_sign_is_a_word_of_its_own() {
        let rows = [
            ("\u{3105}\u{3106}", "\u{3105}\u{3106}\u{3107}", SAME),
            ("\u{3105}\u{3106}", "\u{738b}\u{3105}\u{3106}", SAME),
            ("\u{31a0}\u{31a1}", "\u{31a0}\u{31a1}\u{31a2}", SAME),
        ];
        for (text, hay, want) in rows {
            assert_eq!(
                q(text).find_in(hay),
                want,
                "row: {text:?} in {hay:?}: a phonetic sign is a word of its own"
            );
            assert_eq!(
                q(text).find_in_bytes(&mut hay.as_bytes()).unwrap(),
                TextRead::All(want),
                "row: {text:?} in {hay:?}, the bytes: a phonetic sign is a word of its own"
            );
        }
    }

    /// What holds a text: the whole of it, alone where it is short, the case told apart. The same
    /// in a string and in a file's bytes, in UTF-8 and UTF-16.
    #[test]
    fn a_text_is_held_whole_and_a_short_one_as_a_word() {
        let rows = [
            ("Ann", "ask Ann", SAME),
            ("Ann", "Ann", SAME),
            ("Ann", "Ann's plan", SAME),
            ("Ann", "Ann-Marie", SAME),
            ("Ann", "the Annex", None),
            ("Ann", "JoAnn", None),
            ("Ann", "Ann2", None),
            ("Ann", "Annex, Ann", SAME),
            ("Ann", "ann and ANN", OTHER),
            ("Ann", "annex", None),
            ("Ann", "Ann\u{301}", None),
            ("Ann", "Ann\u{3055}\u{3093}", SAME),
            (" Ann ", "Ann.", SAME),
            ("Zoë", "Zoë!", SAME),
            ("Zoë", "ZOË", OTHER),
            ("Zoë", "Zoëy", None),
            ("a-a", "ba-a-a", SAME),
            ("Ann Example", "for Example this", None),
            ("Ann Example", "JoAnn Examples", SAME),
            ("Ann Example", "ANN EXAMPLE", OTHER),
            (
                "\u{738b}\u{5c0f}\u{660e}",
                "\u{6211}\u{738b}\u{5c0f}\u{660e}",
                SAME,
            ),
            ("\u{738b}\u{82b3}", "\u{6211}\u{738b}\u{82b3}\u{540c}", SAME),
            ("\u{bbfc}\u{c218}", "\u{bbfc}\u{c218}\u{b294}", SAME),
            ("\u{bbfc}\u{c218}", "\u{bbfc}\u{c815}", None),
            ("Ann\u{738b}", "JoAnn\u{738b}", None),
            ("Ann\u{738b}", "Ann\u{738b}\u{82b3}", SAME),
        ];
        for (text, hay, want) in rows {
            assert_eq!(q(text).find_in(hay), want, "row: {text:?} in {hay:?}");
            let wide = |f: fn(u16) -> [u8; 2]| hay.encode_utf16().flat_map(f).collect::<Vec<_>>();
            let got = |b: &[u8]| q(text).find_in_bytes(&mut &b[..]).unwrap();
            assert_eq!(
                got(hay.as_bytes()),
                TextRead::All(want),
                "row: {text:?} in {hay:?}"
            );
            // a short text is looked for in plain text alone
            let in_wide = match text.trim().len() < MIN_MATCH {
                true => TextRead::NotSearched,
                false => TextRead::All(want),
            };
            for b in [wide(u16::to_le_bytes), wide(u16::to_be_bytes)] {
                assert_eq!(got(&b), in_wide, "row: {text:?} in {hay:?}, wide");
            }
            let any = q(text).any_case(true).find_in(hay);
            assert_eq!(any, want.map(|_| Spelling::Same), "row: in any case");
        }
    }

    /// A few bytes turn up by chance in a file that isn't text: a short text isn't looked for
    /// there, also when the file starts as text. A longer one is.
    #[test]
    fn a_short_text_is_not_looked_for_in_other_files() {
        for file in [
            &b"\x89PNG Ann "[..],
            b"Ann \x00",
            b"Ann \xff",
            b"Ann \xe7\x8e",
        ] {
            let got = q("Ann").find_in_bytes(&mut &file[..]).unwrap();
            assert_eq!(got, TextRead::NotSearched, "row: {file:?}");
        }
        let got = q("Ann Example").find_in_bytes(&mut &b"\x00\xffAnn Example"[..]);
        assert_eq!(got.unwrap(), TextRead::All(SAME), "row: a longer one");
    }

    /// One letter says too little, and so does one character of a script that shows no words.
    #[test]
    fn a_text_too_short_to_mean_one_thing_is_refused() {
        for (text, want) in [
            ("", ShortText::Letters),
            ("A", ShortText::Letters),
            (" - ", ShortText::Letters),
            ("\u{738b}", ShortText::OneCharacter),
            ("\u{bbfc}", ShortText::OneCharacter),
        ] {
            assert_eq!(TextQuery::new(text), Err(want), "row: {text:?}");
        }
        assert!(!format!("{:?}", q("Ann")).contains("Ann"));
    }

    /// A text whose letters can be stored in two ways says so, and no other.
    #[test]
    fn a_text_stored_in_two_ways_says_so() {
        let accents = |t: &str| q(t).note().map(|n| n.contains("accents"));
        for (text, want) in [
            ("Ann", None),
            ("Søren Ørsted", None),
            ("Łódka", Some(true)),
            ("Zoë", Some(true)),
            ("Zoe\u{308}", Some(true)),
            ("Йорк", Some(true)),
            ("Анна", None),
            ("\u{bbfc}\u{c218}", Some(false)),
            ("がく", Some(false)),
            ("\u{738b}\u{82b3}", None),
        ] {
            assert_eq!(accents(text), want, "row: {text}");
        }
        // what the note is about: the other way isn't found
        assert_eq!(q("Zoë").find_in("Zoe\u{308}"), None);
    }

    /// A reader that gives its bytes `n` at a time.
    struct Slow<'a>(&'a [u8], usize);

    impl Read for Slow<'_> {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            let n = self.1.min(self.0.len()).min(b.len());
            b[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    /// A copy is found, and a word told from a longer one, wherever the reads cut the file.
    #[test]
    fn a_copy_is_found_wherever_the_reads_fall() {
        let mut far = vec![b'.'; READ + 5];
        far.extend_from_slice(b"Annex Ann");
        let mut near = vec![b'.'; READ + 5];
        near.extend_from_slice(b"Annex JoAnn");
        for (hay, want) in [(&far, SAME), (&near, None)] {
            for n in [1, 3, 7, READ - 1, READ] {
                let got = q("Ann").find_in_bytes(&mut Slow(hay, n)).unwrap();
                assert_eq!(got, TextRead::All(want), "row: {n} bytes at a time");
            }
        }
    }
}
