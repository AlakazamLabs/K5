//! The patch writer: changes named properties in a packet's original text and leaves every
//! other byte as it was.

use std::collections::BTreeMap;
use std::ops::Range;

use super::read::{indent_before, qname_at};
use super::NS_RDF;
use super::{
    preferred_prefix, ArrayKind, At, Item, ItemValue, Limits, Packet, Prop, ReadError, Value,
};
use crate::mutant;

/// A property's new value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewValue {
    /// A simple value.
    Text(String),
    /// An array of simple items, each with an optional `xml:lang` (a language alternative is
    /// an `Alt` whose items all have one).
    Array {
        kind: ArrayKind,
        items: Vec<(Option<String>, String)>,
    },
}

impl NewValue {
    /// The value it reads back as.
    pub fn as_value(&self) -> Value {
        match self {
            NewValue::Text(t) => Value::Text(t.clone()),
            NewValue::Array { kind, items } => Value::Array {
                kind: *kind,
                items: items
                    .iter()
                    .map(|(lang, t)| Item {
                        lang: lang.clone(),
                        value: ItemValue::Text(t.clone()),
                    })
                    .collect(),
            },
        }
    }
}

/// One change to a packet: set or remove one top-level property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Set {
        ns: String,
        name: String,
        value: NewValue,
    },
    Remove {
        ns: String,
        name: String,
    },
}

impl Change {
    /// The property it changes.
    pub fn key(&self) -> (&str, &str) {
        match self {
            Change::Set { ns, name, .. } | Change::Remove { ns, name } => (ns, name),
        }
    }
}

/// Why a patch was refused. Nothing is written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// A value holds a character XML can't carry (a control character other than tab and
    /// line breaks).
    #[error("a value holds a character XML can't carry")]
    BadChar,
    #[error("not a property name XMP can carry")]
    BadName,
    #[error("the same property is changed twice in one patch")]
    Twice,
    #[error("the packet has no rdf:Description to add a property to")]
    NoDescription,
    /// The patched text didn't read back as the expected packet: a bug, never written.
    #[error("the patched packet failed its check: {0}")]
    Check(&'static str),
    #[error("the patched packet can't be read: {0}")]
    Read(ReadError),
}

fn bad_char(c: char) -> bool {
    (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
}

fn name_ok(name: &str) -> bool {
    let mut cs = name.chars();
    matches!(cs.next(), Some(c) if c.is_alphabetic() || c == '_')
        && cs.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

fn esc_text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '\r' => o.push_str("&#xD;"),
            c => o.push(c),
        }
    }
    o
}

fn esc_attr(s: &str, quote: u8) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '"' if quote == b'"' => o.push_str("&quot;"),
            '\'' if quote == b'\'' => o.push_str("&apos;"),
            '\t' => o.push_str("&#x9;"),
            '\n' => o.push_str("&#xA;"),
            '\r' => o.push_str("&#xD;"),
            c => o.push(c),
        }
    }
    o
}

/// The start of the whitespace run that ends at `at`.
fn ws_start(text: &str, at: usize) -> usize {
    let b = text.as_bytes();
    let mut i = at;
    while i > 0 && matches!(b[i - 1], b' ' | b'\t' | b'\n' | b'\r') {
        i -= 1;
    }
    i
}

/// How one property element is spelled: its qualified name, a namespace declaration to put on
/// it, and the RDF prefix (with a declaration when none is in scope).
struct Spelling {
    qname: String,
    decl: String,
    rdf: String,
}

impl Packet {
    /// Apply `changes` to this packet's text: each named property is set (in place when it can
    /// be, else rewritten whole; new ones go into an `rdf:Description`) or removed, and nothing
    /// else changes. With a packet wrapper, the padding absorbs the change in size when it
    /// fits. The result is read back under `limits` and checked: every property not named is
    /// byte-identical, and every named one reads back as set. Removing an absent property
    /// changes nothing.
    pub fn patch(&self, changes: &[Change], limits: &Limits) -> Result<Vec<u8>, WriteError> {
        let text = self.text();
        let mut keys: Vec<(&str, &str)> = changes.iter().map(Change::key).collect();
        keys.sort_unstable();
        if keys.windows(2).any(|w| w[0] == w[1]) {
            return Err(WriteError::Twice);
        }
        for c in changes {
            let (ns, name) = c.key();
            if ns.is_empty() || !name_ok(name) {
                return Err(WriteError::BadName);
            }
            if let Change::Set { value, .. } = c {
                let bad = match value {
                    NewValue::Text(t) => t.chars().any(bad_char),
                    NewValue::Array { items, .. } => items.iter().any(|(l, t)| {
                        t.chars().any(bad_char)
                            || l.as_ref().is_some_and(|l| l.chars().any(bad_char))
                    }),
                };
                if bad {
                    return Err(WriteError::BadChar);
                }
            }
        }
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        // new property elements per description, in change order
        let mut inserts: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for c in changes {
            let (ns, name) = c.key();
            let existing = self.get(ns, name);
            match (c, existing) {
                (Change::Remove { .. }, None) => {}
                (Change::Remove { .. }, Some(p)) => {
                    let r = p.at.range();
                    edits.push((ws_start(text, r.start)..r.end, String::new()));
                }
                (Change::Set { value, .. }, Some(p)) => match (value, &p.at, &p.value) {
                    (NewValue::Text(t), At::Attr { value: v, .. }, _) => {
                        let quote = text.as_bytes()[v.end];
                        edits.push((v.clone(), esc_attr(t, quote)));
                    }
                    (
                        NewValue::Text(t),
                        At::Elem {
                            content: Some(cr), ..
                        },
                        Value::Text(_),
                    ) => {
                        edits.push((cr.clone(), esc_text(t)));
                    }
                    (_, At::Elem { range, .. }, _) => {
                        let d = &self.descriptions[p.desc];
                        let indent = indent_before(text, range.start)
                            .unwrap_or_else(|| d.child_indent.clone());
                        let unit = indent_unit(&d.indent, &d.child_indent);
                        let sp = Spelling {
                            qname: p.qname.clone(),
                            decl: String::new(),
                            rdf: rdf_spelling(d.rdf_prefix.as_deref()),
                        };
                        edits.push((range.clone(), element(&sp, value, &indent, unit, nl)));
                    }
                    (_, At::Attr { range, .. }, _) => {
                        // an array where an attribute was: the attribute goes, an element
                        // comes into the same description, with the same prefix
                        edits.push((ws_start(text, range.start)..range.end, String::new()));
                        let d = &self.descriptions[p.desc];
                        let unit = indent_unit(&d.indent, &d.child_indent);
                        let sp = Spelling {
                            qname: p.qname.clone(),
                            decl: String::new(),
                            rdf: rdf_spelling(d.rdf_prefix.as_deref()),
                        };
                        inserts.entry(p.desc).or_default().push(element(
                            &sp,
                            value,
                            &d.child_indent,
                            unit,
                            nl,
                        ));
                    }
                },
                (Change::Set { value, .. }, None) => {
                    if self.descriptions.is_empty() {
                        return Err(WriteError::NoDescription);
                    }
                    let bound = |d: usize| {
                        self.descriptions[d]
                            .scope
                            .iter()
                            .find(|(p, u)| u == ns && !p.is_empty())
                            .map(|(p, _)| p.clone())
                    };
                    let di = (0..self.descriptions.len())
                        .find(|&d| bound(d).is_some())
                        .unwrap_or(0);
                    let d = &self.descriptions[di];
                    let taken = |p: &str| d.scope.iter().any(|(q, _)| q == p);
                    let (prefix, decl) = match bound(di) {
                        Some(p) => (p, String::new()),
                        // the planted fault: a namespace's usual prefix, whatever it is bound to here
                        None if mutant::active("PrefixMixedUp") => (
                            preferred_prefix(ns).unwrap_or("ns1").to_owned(),
                            String::new(),
                        ),
                        None => {
                            let p = preferred_prefix(ns)
                                .filter(|p| !taken(p))
                                .map(str::to_owned)
                                .unwrap_or_else(|| {
                                    (1..)
                                        .map(|n| format!("ns{n}"))
                                        .find(|p| !taken(p))
                                        .expect("a free prefix")
                                });
                            let decl = format!(" xmlns:{p}=\"{}\"", esc_attr(ns, b'"'));
                            (p, decl)
                        }
                    };
                    let sp = Spelling {
                        qname: format!("{prefix}:{name}"),
                        decl,
                        rdf: rdf_spelling(d.rdf_prefix.as_deref()),
                    };
                    let unit = indent_unit(&d.indent, &d.child_indent);
                    inserts.entry(di).or_default().push(element(
                        &sp,
                        value,
                        &d.child_indent,
                        unit,
                        nl,
                    ));
                }
            }
        }
        // the planted fault: a write takes the first property it wasn't asked about out of the file
        if mutant::active("PropertyDropped") || mutant::active("PropertyDroppedAndUnchecked") {
            let named = |p: &Prop| {
                changes
                    .iter()
                    .any(|c| c.key() == (p.ns.as_str(), p.name.as_str()))
            };
            if let Some(p) = self.props.iter().find(|p| !named(p)) {
                edits.push((p.at.range(), String::new()));
            }
        }
        for (di, elems) in inserts {
            let d = &self.descriptions[di];
            let mut body = String::new();
            for e in &elems {
                body.push_str(nl);
                body.push_str(&d.child_indent);
                body.push_str(e);
            }
            match d.end_tag {
                Some(end) if !d.self_closing => {
                    let at = ws_start(text, end).max(d.start_tag_end + 1);
                    edits.push((at..at, body));
                }
                _ => {
                    let q = qname_at(text, d.range.start);
                    body.push_str(nl);
                    body.push_str(&d.indent);
                    edits.push((d.start_tag_end..d.range.end, format!(">{body}</{q}>")));
                }
            }
        }
        // the padding absorbs the change in size when it fits
        let delta: isize = edits
            .iter()
            .map(|(r, s)| s.len() as isize - r.len() as isize)
            .sum();
        // the planted fault: the padding left as it was, and the file grows or shrinks
        let kept = !mutant::active("PaddingNotKept");
        if let Some(pad) = self.wrapper.padding.as_ref().filter(|_| kept) {
            // spaces only, from the end, so line breaks (CR LF too) stay whole
            let b = text.as_bytes();
            let spaces = b[pad.clone()].iter().filter(|c| **c == b' ').count() as isize;
            if delta > 0 && spaces > delta {
                let mut left = delta as usize;
                let mut i = pad.end;
                while left > 0 && i > pad.start {
                    i -= 1;
                    if b[i] == b' ' {
                        let end = i + 1;
                        while left > 1 && i > pad.start && b[i - 1] == b' ' {
                            i -= 1;
                            left -= 1;
                        }
                        left -= 1;
                        edits.push((i..end, String::new()));
                    }
                }
            } else if delta < 0 {
                edits.push((pad.end..pad.end, " ".repeat((-delta) as usize)));
            }
        }
        edits.sort_by_key(|(r, _)| (r.start, r.end));
        let mut out = String::with_capacity(text.len() + delta.max(0) as usize);
        let mut at = 0;
        for (r, s) in &edits {
            if r.start < at {
                return Err(WriteError::Check("two changes overlap"));
            }
            out.push_str(&text[at..r.start]);
            out.push_str(s);
            at = r.end;
        }
        out.push_str(&text[at..]);
        let mut bytes = Vec::with_capacity(out.len() + 3);
        if self.bom() {
            bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
        }
        bytes.extend_from_slice(out.as_bytes());
        // two of the planted faults come with no read-back check: the tests' own rows see them
        if !mutant::active("PropertyDroppedAndUnchecked") && !mutant::active("PrefixMixedUp") {
            self.check(&bytes, changes, limits)?;
        }
        Ok(bytes)
    }

    /// The read-back check: named properties as set, every other one byte-identical.
    fn check(&self, bytes: &[u8], changes: &[Change], limits: &Limits) -> Result<(), WriteError> {
        let after = Packet::parse(bytes, limits).map_err(WriteError::Read)?;
        if after.about != self.about || after.descriptions.len() != self.descriptions.len() {
            return Err(WriteError::Check("the descriptions changed"));
        }
        for c in changes {
            let (ns, name) = c.key();
            match c {
                Change::Remove { .. } if after.get(ns, name).is_some() => {
                    return Err(WriteError::Check("a removed property is still there"))
                }
                Change::Set { value, .. } => match after.get(ns, name) {
                    Some(p) if p.value == value.as_value() => {}
                    _ => return Err(WriteError::Check("a set property reads back otherwise")),
                },
                _ => {}
            }
        }
        let named = |ns: &str, name: &str| changes.iter().any(|c| c.key() == (ns, name));
        for p in &self.props {
            if named(&p.ns, &p.name) {
                continue;
            }
            match after.get(&p.ns, &p.name) {
                Some(q) if q.value == p.value && after.source(q) == self.source(p) => {}
                _ => return Err(WriteError::Check("a property not named was changed")),
            }
        }
        // no property comes or goes but the named ones
        for q in &after.props {
            if self.get(&q.ns, &q.name).is_none() && !named(&q.ns, &q.name) {
                return Err(WriteError::Check("the patched packet has another property"));
            }
        }
        Ok(())
    }
}

fn rdf_spelling(prefix: Option<&str>) -> String {
    prefix.unwrap_or("").to_owned()
}

/// One step of indentation: the child indent beyond the description's, else one space.
fn indent_unit<'a>(indent: &str, child: &'a str) -> &'a str {
    match child.strip_prefix(indent) {
        Some(u) if !u.is_empty() => u,
        _ => " ",
    }
}

/// A property element for `value`, starting at the current position (the caller puts the
/// line break and `indent` before it).
fn element(sp: &Spelling, value: &NewValue, indent: &str, unit: &str, nl: &str) -> String {
    let q = &sp.qname;
    let decl = &sp.decl;
    match value {
        NewValue::Text(t) => format!("<{q}{decl}>{}</{q}>", esc_text(t)),
        NewValue::Array { kind, items } => {
            // the RDF prefix in scope, else a declaration on the array element
            let (r, rdecl) = if sp.rdf.is_empty() {
                (
                    "rdf".to_owned(),
                    format!(" xmlns:rdf=\"{}\"", esc_attr(NS_RDF, b'"')),
                )
            } else {
                (sp.rdf.clone(), String::new())
            };
            let a = kind.rdf_name();
            let i1 = format!("{indent}{unit}");
            let i2 = format!("{i1}{unit}");
            let mut s = format!("<{q}{decl}>{nl}{i1}");
            if items.is_empty() {
                s.push_str(&format!("<{r}:{a}{rdecl}/>"));
            } else {
                s.push_str(&format!("<{r}:{a}{rdecl}>"));
                for (lang, t) in items {
                    let l = lang
                        .as_ref()
                        .map(|l| format!(" xml:lang=\"{}\"", esc_attr(l, b'"')))
                        .unwrap_or_default();
                    s.push_str(&format!("{nl}{i2}<{r}:li{l}>{}</{r}:li>", esc_text(t)));
                }
                s.push_str(&format!("{nl}{i1}</{r}:{a}>"));
            }
            s.push_str(&format!("{nl}{indent}</{q}>"));
            s
        }
    }
}
