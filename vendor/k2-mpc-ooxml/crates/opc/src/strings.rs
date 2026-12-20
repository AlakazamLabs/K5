//! Every string a person could have put in a package, for a search of the whole file: a text
//! someone asks to find, or to be rid of, is looked for in each one ([`strings`]).
//!
//! A format stores what a person typed in pieces, and in many places. Here the pieces are joined
//! as they read, and every place is gone through:
//!
//! - **Text as it reads.** A paragraph (Word, slides, charts, diagrams, text boxes), a cell's rich
//!   text and a comment are each one string, whatever runs, links, fields' results or controls their
//!   text is spread over. A tab, a line break and an object in the line stand between the words
//!   beside them. A part of it alone is never given: `Ann` at the end of a run isn't said to stand
//!   alone when the next run goes on with `ex`.
//! - **Tracked changes** three ways: all of it, without what was taken out, without what was put in.
//! - **Every attribute and every other element's text**, whatever the format calls it: the author,
//!   the person who saved last, company, manager, titles, keywords, the custom properties; the
//!   authors of comments and tracked changes; the names of sheets, defined names, tables, shapes and
//!   sections; the alternative text of pictures; formulas, cached values, number formats and lists of
//!   allowed values; links and their tips; the fields' instructions; custom XML.
//! - **A page header or footer** of a sheet without its codes, its sections apart.
//! - **As written and as meant**: a spreadsheet's `_x0041_` and a link's `%20` are given both ways.
//! - **The names of the parts**, the printer's saved name, the names in a signature's certificates.
//! - **A package in the package** (a workbook in a slide), a few deep, the same way.
//!
//! What can't be read is said in the [`Reading`], never left out in silence: macros, recordings,
//! objects of other programs, a part that isn't well-formed. Pictures are said apart: a text in one
//! is a shape, not a string.
//!
//! **Numbers.** A spreadsheet keeps a number by its digits (`5551234567`, given as it would be typed
//! too, where the file has the machine's nearest one), and a date as a number: `2 January 2024` isn't
//! in the file of somebody who typed it in a cell, and neither is `1,234.50` nor `12 %`. The reading
//! notes such cells, and [`Reading::could_hide`] says whether a text that wasn't found can be in one.
//! A date's field in a slide or a document has its text stored beside it, and that is given.
//!
//! **Formulas.** A text a formula puts together is found only in the value stored beside it, if the
//! app that saved the file stored one.

use std::collections::BTreeSet;
use std::ops::ControlFlow;

use roxmltree::Node;

use crate::limits::Limits;
use crate::mutant;
use crate::name::CONTENT_TYPES;
use crate::package::{OpcPackage, Part};
use crate::xml;

/// Something in a package whose strings can't be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Unread {
    /// Macros: their source is kept packed, in a format of its own.
    Macros,
    /// A sound or a video.
    Recording,
    /// An object of another program, or a package too deep or too big to go through.
    Embedded,
    /// XML that doesn't parse, or a part of a kind this reading doesn't know.
    Other,
}

/// What a reading of every string went through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// There are pictures in it.
    pub pictures: bool,
    /// What was there and couldn't be read. Empty: every string was given.
    pub unread: BTreeSet<Unread>,
    /// A cell (or a chart) has a number that is shown another way than by its digits: a date, a
    /// price, a percentage.
    pub formatted: bool,
    /// One of them is a date shown with the name of its month or its day (`2 January`, `Tue`).
    pub date_names: bool,
    /// A cell has a number of more than 15 digits: a spreadsheet keeps 15 of them.
    pub long_numbers: bool,
    /// The caller had enough before the end.
    pub stopped: bool,
}

impl Reading {
    /// Whether somebody can have typed `text` in a cell and no string of the file shows it, as the
    /// file keeps the number and not how it looks. For a text that wasn't found: whoever asked is
    /// then told so, not that it isn't there.
    ///
    /// - Digits alone are the number's own, so they are found where they are; but not more than 15,
    ///   which a spreadsheet rounds, nor up to four, which may be a date's year or a percentage, nor
    ///   with a zero before them, which is only shown.
    /// - Digits with anything else (`2 January 2024`, `1,234.50`, `555-1234`) may be a number's look.
    /// - The name of a month or a day may be a date's, where a date is shown with one, in the
    ///   languages of [`DATE_WORDS`]. In another language a month's name isn't known for one, and the
    ///   answer is `false`.
    pub fn could_hide(&self, text: &str) -> bool {
        let text = text.trim();
        let digits = text.chars().filter(|c| c.is_numeric()).count();
        if digits == 0 {
            let words = text.split(|c: char| !c.is_alphabetic());
            let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
            return self.date_names && !words.is_empty() && words.into_iter().all(is_date_word);
        }
        if digits < text.chars().count() {
            return self.formatted;
        }
        match digits {
            1..=4 => self.formatted,
            5..=15 => self.formatted && text.starts_with('0'),
            _ => self.long_numbers,
        }
    }
}

/// The names of the months and the days of the week, whole, in English, German, French, Spanish,
/// Italian, Portuguese and Dutch: what [`Reading::could_hide`] takes for a part of a date. English
/// has its short ones too.
pub const DATE_WORDS: &str = "january february march april may june july august september october \
     november december jan feb mar apr jun jul aug sep sept oct nov dec \
     monday tuesday wednesday thursday friday saturday sunday mon tue wed thu fri sat sun \
     januar jänner februar märz mai juni juli oktober dezember \
     montag dienstag mittwoch donnerstag freitag samstag sonnabend sonntag \
     janvier février mars avril juin juillet août septembre octobre novembre décembre \
     lundi mardi mercredi jeudi vendredi samedi dimanche \
     enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre \
     lunes martes miércoles jueves viernes sábado domingo \
     gennaio febbraio aprile maggio giugno luglio settembre ottobre dicembre \
     lunedì martedì mercoledì giovedì venerdì sabato domenica \
     janeiro fevereiro março maio junho julho setembro outubro novembro dezembro \
     segunda terça quarta quinta sexta \
     januari februari maart mei augustus \
     maandag dinsdag woensdag donderdag vrijdag zaterdag zondag";

fn is_date_word(w: &str) -> bool {
    let w = w.to_lowercase();
    DATE_WORDS.split_whitespace().any(|d| d == w)
}

/// How a cell's number is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// By its digits.
    Plain,
    /// Another way: grouped, rounded, with a sign of money or a percentage, as a date in digits.
    Formatted,
    /// As a date with the name of its month or its day.
    DateName,
}

/// How a number format (its id, and its code where the workbook has one of its own) shows a number.
fn shown(id: u32, code: Option<&str>) -> Shown {
    let Some(code) = code else {
        return match id {
            0 | 49 => Shown::Plain,
            // `d-mmm-yy`, `d-mmm`, `mmm-yy`
            15..=17 => Shown::DateName,
            _ => Shown::Formatted,
        };
    };
    if code.eq_ignore_ascii_case("general") || code == "@" {
        return Shown::Plain;
    }
    // three or more of a month's or a day's letter are its name, outside a quoted text, a bracket (a
    // colour, a language) and an escape
    let (mut quoted, mut bracket, mut run, mut last) = (false, false, 0, ' ');
    let mut it = code.chars();
    while let Some(c) = it.next() {
        let c = c.to_ascii_lowercase();
        match c {
            '"' => quoted = !quoted,
            '\\' | '_' | '*' if !quoted => {
                it.next();
            }
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            _ => {}
        }
        run = match c {
            'm' | 'd' if !quoted && !bracket && c == last => run + 1,
            _ => 1,
        };
        last = c;
        if run == 3 {
            return Shown::DateName;
        }
    }
    Shown::Formatted
}

/// How each cell style of a workbook shows a number, from its styles part.
fn cell_styles(doc: &roxmltree::Document<'_>) -> Vec<Shown> {
    let number = |n: Node<'_, '_>, a: &str| n.attribute(a).and_then(|v| v.parse::<u32>().ok());
    let mut codes = std::collections::BTreeMap::new();
    let mut styles = Vec::new();
    for n in doc.descendants() {
        match n.tag_name().name() {
            "numFmt" => {
                if let (Some(id), Some(code)) = (number(n, "numFmtId"), n.attribute("formatCode")) {
                    codes.insert(id, code);
                }
            }
            "xf" if n.parent().is_some_and(|p| p.tag_name().name() == "cellXfs") => {
                styles.push(number(n, "numFmtId").unwrap_or(0));
            }
            _ => {}
        }
    }
    let of = |id: &u32| shown(*id, codes.get(id).copied());
    styles.iter().map(of).collect()
}

/// A number as it would be typed, of the 15 digits a spreadsheet keeps: `1.1` for the file's
/// `1.1000000000000001`, `1234567` for its `1.234567E+6`.
fn as_typed(v: f64) -> Option<String> {
    let v: f64 = format!("{v:.14e}").parse().ok()?;
    (v.is_finite() && v.abs() < 1e21).then(|| v.to_string())
}

/// How many packages deep a package in a package is read.
const MAX_INSIDE: usize = 3;
/// What stands for an object in a line of text.
const OBJECT: char = '\u{FFFC}';

/// Give `each` every string of `pkg` a person could have put there (the module's documentation),
/// until it breaks. A string may come more than once.
pub fn strings(
    pkg: &OpcPackage<'_>,
    limits: &Limits,
    each: &mut dyn FnMut(&str) -> ControlFlow<()>,
) -> Reading {
    let mut out = Out {
        each,
        limits: *limits,
        reading: Reading::default(),
        left: limits.max_total,
        styles: Vec::new(),
    };
    out.package(pkg, 0);
    out.reading
}

struct Out<'f> {
    each: &'f mut dyn FnMut(&str) -> ControlFlow<()>,
    limits: Limits,
    reading: Reading,
    /// How each cell style of the workbook being read shows a number.
    styles: Vec<Shown>,
    /// Bytes left for the packages inside, all of them together.
    left: u64,
}

/// What a part is, for the reading.
enum What {
    Xml,
    Picture,
    Macros,
    Recording,
    Printer,
    Plain,
    /// Nothing a person types: a font.
    Nothing,
    Other,
}

fn what(part: &Part, content_type: &str) -> What {
    let name = part.name.to_ascii_lowercase();
    let ct = content_type.to_ascii_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    if ct.contains("vbaproject") || name.ends_with("vbaproject.bin") {
        return What::Macros;
    }
    if xml::is_xml_name(&name) || ct.ends_with("xml") || ct.contains("vmldrawing") || ext == "vml" {
        return What::Xml;
    }
    if ct.starts_with("image/") || PICTURES.contains(&ext) {
        return What::Picture;
    }
    if ct.starts_with("audio/") || ct.starts_with("video/") {
        return What::Recording;
    }
    if ct.contains("printersettings") {
        return What::Printer;
    }
    if ct.contains("font") || matches!(ext, "odttf" | "fntdata" | "ttf" | "otf") {
        return What::Nothing;
    }
    if ct.starts_with("text/plain") || ext == "txt" {
        return What::Plain;
    }
    What::Other
}

const PICTURES: [&str; 13] = [
    "png", "jpg", "jpeg", "jfif", "jpe", "gif", "bmp", "tif", "tiff", "emf", "wmf", "wdp", "ico",
];

impl Out<'_> {
    fn give(&mut self, s: &str) {
        if !self.reading.stopped && !s.trim().is_empty() && (self.each)(s).is_break() {
            self.reading.stopped = true;
        }
    }

    /// A string as it is stored, and as it is meant where the format writes a character by its
    /// number (`_x0041_`).
    fn text(&mut self, s: &str) {
        self.give(s);
        if let Some(meant) = by_number(s) {
            self.give(&meant);
        }
    }

    fn unread(&mut self, what: Unread) {
        self.reading.unread.insert(what);
    }

    fn package(&mut self, pkg: &OpcPackage<'_>, inside: usize) {
        // a workbook inside has its own styles
        let styles = pkg.parts.iter().find(|(key, _)| {
            let ct = pkg.content_type(key).unwrap_or("");
            ct.contains("spreadsheetml.styles") || key.as_str() == "xl/styles.xml"
        });
        let parsed = styles.and_then(|(_, p)| {
            let doc = xml::parse_part(&p.name, &p.content, &self.limits).ok()?;
            Some(cell_styles(&doc))
        });
        let outer = std::mem::replace(&mut self.styles, parsed.unwrap_or_default());
        self.parts(pkg, inside);
        self.styles = outer;
    }

    fn parts(&mut self, pkg: &OpcPackage<'_>, inside: usize) {
        for (key, part) in &pkg.parts {
            if self.reading.stopped {
                return;
            }
            if key == CONTENT_TYPES || key.ends_with('/') || part.content.is_empty() {
                continue;
            }
            self.link(&part.name);
            let ct = pkg.content_type(key).unwrap_or("");
            match what(part, ct) {
                What::Xml => {
                    self.reading.pictures |= ct.to_ascii_lowercase().starts_with("image/");
                    self.xml(part, inside);
                }
                What::Picture => self.reading.pictures = true,
                What::Macros if mutant::active("strings_macros_unsaid") => {}
                What::Macros => self.unread(Unread::Macros),
                What::Recording => self.unread(Unread::Recording),
                What::Printer => self.utf16(&part.content),
                What::Plain => match std::str::from_utf8(&part.content) {
                    Ok(s) => self.text(s),
                    Err(_) => self.unread(Unread::Other),
                },
                What::Nothing => {}
                What::Other => self.other(&part.content, inside),
            }
        }
    }

    /// A part of another kind: a package of its own, or something that can't be read.
    fn other(&mut self, bytes: &[u8], inside: usize) {
        if !bytes.starts_with(b"PK\x03\x04") || mutant::active("strings_inside_unread") {
            return self.unread(Unread::Embedded);
        }
        let limits = Limits {
            max_total: self.left,
            ..self.limits
        };
        let opened = match inside < MAX_INSIDE {
            true => OpcPackage::open(bytes, &limits).ok(),
            false => None,
        };
        let Some(pkg) = opened else {
            return self.unread(Unread::Embedded);
        };
        let size: u64 = pkg.parts.values().map(|p| p.content.len() as u64).sum();
        self.left = self.left.saturating_sub(size);
        self.package(&pkg, inside + 1);
    }

    /// UTF-16 text somewhere in a binary part, whichever byte it starts at.
    fn utf16(&mut self, bytes: &[u8]) {
        for from in [0, 1] {
            let units = bytes.get(from..).unwrap_or_default().as_chunks::<2>().0;
            let units: Vec<u16> = units.iter().map(|c| u16::from_le_bytes(*c)).collect();
            self.give(&String::from_utf16_lossy(&units));
        }
    }

    fn xml(&mut self, part: &Part, inside: usize) {
        let limits = self.limits;
        if let Ok(doc) = xml::parse_part(&part.name, &part.content, &limits) {
            return self.element(doc.root_element(), &mut Line::default(), Side::Both, inside);
        }
        // a legacy drawing's comment boxes hold HTML, whose `<br>` isn't closed
        let closed = std::str::from_utf8(&part.content).map(|s| s.replace("<br>", "<br/>"));
        match closed.as_deref().map(|s| xml::parse_xml(s, &limits)) {
            Ok(Ok(doc)) => {
                self.element(doc.root_element(), &mut Line::default(), Side::Both, inside)
            }
            _ => self.unread(Unread::Other),
        }
    }

    /// An element (with everything in it) that stands in `line`.
    fn element(&mut self, e: Node<'_, '_>, line: &mut Line, side: Side, inside: usize) {
        if self.reading.stopped {
            return;
        }
        self.attributes(e, inside);
        match e.tag_name().name() {
            // text of its own, read by itself
            "p" | "si" | "is" | "rPh" | "Fallback" | "txbxContent" => {
                self.own_line(e, Line::default(), inside);
            }
            "text" | "div" => self.own_line(e, Line::loose(), inside),
            "drawing" | "pict" | "object" => {
                line.push(OBJECT.encode_utf8(&mut [0; 4]), Side::Both);
                self.own_line(e, Line::default(), inside);
            }
            // how it looks, not what it says: its own `tab` and `ins` aren't the text's
            "pPr" | "rPr" => self.own_line(e, Line::default(), inside),
            "oddHeader" | "evenHeader" | "firstHeader" | "oddFooter" | "evenFooter"
            | "firstFooter" => {
                let s = own_text(e);
                self.text(&s);
                self.text(&header_text(&s));
            }
            "c" if is_sheets(e) => {
                self.cell(e);
                self.children(e, line, side, inside);
            }
            // a date in a pivot table's records
            "d" if is_sheets(e) && e.attribute("v").is_some() => self.number(Shown::Formatted),
            // a chart's copy of the cells it draws
            "formatCode" => {
                let code = own_text(e);
                self.number(shown(0, Some(&code)));
                self.text(&code);
            }
            "X509Certificate" => {
                for s in base64(&own_text(e)).iter().flat_map(|der| der_strings(der)) {
                    self.give(&s);
                }
            }
            "t" | "delText" => line.push(&own_text(e), side),
            "instrText" | "delInstrText" => line.field.push_str(&own_text(e)),
            "tab" | "ptab" => line.push("\t", side),
            "br" | "cr" => line.push("\n", side),
            "noBreakHyphen" => line.push("-", side),
            "footnoteReference" | "endnoteReference" => {
                line.push(OBJECT.encode_utf8(&mut [0; 4]), side);
            }
            name => {
                let side = match name {
                    "ins" | "moveTo" => side.and(Side::Added),
                    "del" | "moveFrom" => side.and(Side::Removed),
                    _ => side,
                };
                self.children(e, line, side, inside);
            }
        }
    }

    fn children(&mut self, e: Node<'_, '_>, line: &mut Line, side: Side, inside: usize) {
        if !line.loose {
            self.text(&own_text(e));
        }
        for c in e.children() {
            if c.is_element() {
                self.element(c, line, side, inside);
            } else if line.loose && c.is_text() {
                line.push(c.text().unwrap_or_default(), side);
            }
        }
    }

    /// A cell's number: as it would be typed, and whether it is shown another way.
    fn cell(&mut self, e: Node<'_, '_>) {
        let kind = e.attribute("t").unwrap_or("n");
        let value = e.children().find(|c| c.tag_name().name() == "v");
        let Some(value) = value.map(own_text).filter(|v| !v.trim().is_empty()) else {
            return;
        };
        match kind {
            "d" => return self.number(Shown::Formatted),
            "n" => {}
            _ => return,
        }
        // (a style the workbook doesn't have is taken for one that shows it another way)
        self.number(match e.attribute("s").map(str::parse::<usize>) {
            None => self.styles.first().copied().unwrap_or(Shown::Plain),
            Some(s) => s
                .ok()
                .and_then(|s| self.styles.get(s).copied())
                .unwrap_or(Shown::Formatted),
        });
        let Ok(v) = value.trim().parse::<f64>() else {
            return;
        };
        self.reading.long_numbers |= v.abs() >= 1e15;
        if let Some(typed) = as_typed(v) {
            self.give(&typed);
        }
    }

    fn number(&mut self, how: Shown) {
        if mutant::active("strings_numbers_unsaid") {
            return;
        }
        self.reading.formatted |= how != Shown::Plain;
        self.reading.date_names |= how == Shown::DateName;
    }

    /// What is in `e`, read as a line of its own.
    fn own_line(&mut self, e: Node<'_, '_>, mut line: Line, inside: usize) {
        self.children(e, &mut line, Side::Both, inside);
        if mutant::active("strings_no_joining") {
            return line.pieces.iter().for_each(|p| self.text(p));
        }
        self.text(&line.all);
        if line.changed {
            self.text(&line.now);
            self.text(&line.was);
        }
        self.text(&line.field);
    }

    fn attributes(&mut self, e: Node<'_, '_>, inside: usize) {
        for a in e.attributes() {
            // a copy of the drawing beside it, packed
            if a.name() == "gfxdata" {
                match base64(a.value()) {
                    Some(bytes) => self.other(&bytes, inside),
                    None => self.unread(Unread::Embedded),
                }
            } else if !mutant::active("strings_no_attributes") {
                self.link(a.value());
            }
        }
    }

    /// A string that may be a link: as it is stored, and with its `%20`s read.
    fn link(&mut self, s: &str) {
        self.text(s);
        if let Some(meant) = percent(s) {
            self.give(&meant);
        }
    }
}

/// A line of text put together from its pieces.
#[derive(Default)]
struct Line {
    /// Every text in it is the line's, not a `t` element's alone (an old comment, HTML).
    loose: bool,
    all: String,
    /// Without what a tracked change took out.
    now: String,
    /// Without what a tracked change put in.
    was: String,
    changed: bool,
    /// The fields' instructions.
    field: String,
    /// (The planted fault: the pieces, each by itself.)
    pieces: Vec<String>,
}

impl Line {
    fn loose() -> Self {
        Line {
            loose: true,
            ..Line::default()
        }
    }

    fn push(&mut self, s: &str, side: Side) {
        self.all.push_str(s);
        if side != Side::Removed {
            self.now.push_str(s);
        }
        if side != Side::Added {
            self.was.push_str(s);
        }
        self.changed |= side != Side::Both;
        if mutant::active("strings_no_joining") {
            self.pieces.push(s.to_owned());
        }
    }
}

/// Which side of a tracked change a text is on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Both,
    Added,
    Removed,
}

impl Side {
    /// A change in a change: what was put in and then taken out is in neither text.
    fn and(self, other: Side) -> Side {
        match self {
            Side::Both => other,
            _ => self,
        }
    }
}

/// Whether the element is a spreadsheet's (`c` is a cell there, and other things elsewhere).
fn is_sheets(e: Node<'_, '_>) -> bool {
    const MAIN: [&str; 2] = [
        "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
        "http://purl.oclc.org/ooxml/spreadsheetml/main",
    ];
    e.tag_name().namespace().is_some_and(|n| MAIN.contains(&n))
}

/// The element's own text, whatever comments or sections it is split by.
fn own_text(e: Node<'_, '_>) -> String {
    e.children()
        .filter(Node::is_text)
        .filter_map(|c| c.text())
        .collect()
}

/// A sheet's header or footer without its codes: `&L`, `&C` and `&R` start a section, `&"Arial,Bold"`,
/// `&12` and `&Kff0000` say how it looks, `&P` and the like stand for a number, `&&` is one `&`.
fn header_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('&') => out.push('&'),
            Some('"') => while it.next().is_some_and(|c| c != '"') {},
            Some('K') => {
                // six hexadecimal digits, or a theme's two digits, a sign and three
                for _ in 0..6 {
                    it.next_if(|c| c.is_ascii_hexdigit() || matches!(c, '+' | '-'));
                }
            }
            Some(d) if d.is_ascii_digit() => while it.next_if(char::is_ascii_digit).is_some() {},
            // a switch of a look (bold, italics, underlined, struck, raised...) parts no word
            Some('B' | 'I' | 'U' | 'E' | 'S' | 'X' | 'Y' | 'O' | 'H') => {}
            Some('L' | 'C' | 'R') => out.push('\n'),
            Some(_) => out.push(OBJECT),
            None => {}
        }
    }
    out
}

/// `s` with each `_x0041_` read as the character it names, when there is one.
fn by_number(s: &str) -> Option<String> {
    let mut units: Vec<u16> = Vec::new();
    let (mut rest, mut any) = (s, false);
    while let Some(at) = rest.find("_x") {
        let code = rest.get(at + 2..at + 7).filter(|c| c.ends_with('_'));
        let code = code.and_then(|c| u16::from_str_radix(&c[..4], 16).ok());
        let (text, after) = match code {
            Some(_) => (&rest[..at], at + 7),
            None => (&rest[..at + 2], at + 2),
        };
        units.extend(text.encode_utf16());
        units.extend(code);
        any |= code.is_some();
        rest = &rest[after..];
    }
    units.extend(rest.encode_utf16());
    any.then(|| String::from_utf16_lossy(&units))
}

/// `s` with each `%41` read, when there is one and the result is text.
fn percent(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let (mut out, mut i, mut any) = (Vec::with_capacity(b.len()), 0, false);
    while i < b.len() {
        let hex = |k: usize| b.get(i + k).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(1), hex(2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                (i, any) = (i + 3, true);
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok().filter(|_| any)
}

/// The bytes of a base64 text, its white space left out. `None`: it isn't one.
fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The strings of a certificate (DER): whatever follows a string's tag and its length, wherever one
/// stands. Some of them are no strings at all; a name in it is always among them.
fn der_strings(der: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for at in 0..der.len() {
        let wide = match der[at] {
            // UTF-8, printable, teletex and IA5 strings; a string of two-byte characters
            0x0C | 0x13 | 0x14 | 0x16 => false,
            0x1E => true,
            _ => continue,
        };
        let (from, len) = match der.get(at + 1..at + 4) {
            Some([0x82, h, l]) => (at + 4, (usize::from(*h) << 8) | usize::from(*l)),
            Some([0x81, l, _]) => (at + 3, usize::from(*l)),
            _ => (at + 2, usize::from(*der.get(at + 1).unwrap_or(&0))),
        };
        let Some(b) = der.get(from..from + len) else {
            continue;
        };
        if wide {
            let units = b.as_chunks::<2>().0.iter();
            let units: Vec<u16> = units.map(|c| u16::from_be_bytes(*c)).collect();
            out.extend(String::from_utf16(&units).ok());
        } else {
            out.extend(std::str::from_utf8(b).ok().map(str::to_owned));
        }
    }
    out
}
