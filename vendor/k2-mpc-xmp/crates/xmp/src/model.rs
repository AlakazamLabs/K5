//! The model: a packet as keyed units, the photo's fingerprint, and the kit Map it maps to.
//!
//! **Keys.** A unit is keyed by (namespace URI, property path), never by prefix:
//! - [`Path::Prop`]: a whole property (a simple value, or an array or struct carried whole);
//! - [`Path::Lang`]: one language of a language alternative (`dc:title`, `dc:description`...),
//!   so a German caption and the default one merge apart;
//! - [`Path::Member`]: one keyword of a keyword set (`dc:subject`, `lr:hierarchicalSubject`),
//!   so keywords merge as a set.
//!
//! **Classes** ([`class`]): the pack *understands* ratings, labels, keywords, titles, captions
//! and the develop fields in [`crate::develop`]; it merges those per unit. Save stamps (the
//! metadata date, the instance ID, the creator tool) are *derived*: each save makes its own,
//! never an edit. Everything else is *carried*: unknown namespaces, history, regions, masks,
//! every other develop field. Carried units are never written by the pack; the app's latest
//! save keeps them byte-exact.
//!
//! **The kit Map.** [`Model::map_ops`] writes a model as one kit Map root ([`SCHEMA`]), one
//! key per unit: `uri \x1f name` with `\x1f lang:<l>` or `\x1f item:<keyword>` after it.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Read};

use k2_mpc_base::elem::MapOp;
use k2_mpc_base::index::Digest;
use k2_mpc_base::{Kind, Schema};

use crate::develop;
use crate::xmp::{ArrayKind, ItemValue, Packet, Value, NS_CRS, NS_DC, NS_LR, NS_XMP, NS_XMPMM};

/// The kit schema a sidecar's model lives in: one Map root of units.
pub const SCHEMA: Schema = Schema {
    name: "xmp",
    roots: &[(ROOT, Kind::Map)],
};
/// The Map root's name.
pub const ROOT: &str = "props";
/// The kit's longest map key, in bytes.
pub const MAP_KEY_MAX: usize = 256;

/// The keyword sets: merged by member.
pub const KEYWORD_SETS: &[(&str, &str)] = &[(NS_DC, "subject"), (NS_LR, "hierarchicalSubject")];

/// Where a unit sits within its property.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Path {
    /// The whole property.
    Prop(String),
    /// One language (`xml:lang`) of a language alternative.
    Lang(String, String),
    /// One member of a keyword set.
    Member(String, String),
}

impl Path {
    /// The property's local name.
    pub fn name(&self) -> &str {
        match self {
            Path::Prop(n) | Path::Lang(n, _) | Path::Member(n, _) => n,
        }
    }
}

/// A unit's key: (namespace URI, property path).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub ns: String,
    pub path: Path,
}

impl Key {
    /// A whole property.
    pub fn prop(ns: &str, name: &str) -> Self {
        Key {
            ns: ns.to_owned(),
            path: Path::Prop(name.to_owned()),
        }
    }

    /// One language of a language alternative.
    pub fn lang(ns: &str, name: &str, lang: &str) -> Self {
        Key {
            ns: ns.to_owned(),
            path: Path::Lang(name.to_owned(), lang.to_owned()),
        }
    }

    /// One member of a keyword set.
    pub fn member(ns: &str, name: &str, item: &str) -> Self {
        Key {
            ns: ns.to_owned(),
            path: Path::Member(name.to_owned(), item.to_owned()),
        }
    }

    /// The property's local name.
    pub fn name(&self) -> &str {
        self.path.name()
    }

    /// Its kit Map key, or `None` when that would be longer than [`MAP_KEY_MAX`].
    pub fn map_key(&self) -> Option<String> {
        let k = match &self.path {
            Path::Prop(n) => format!("{}\x1f{n}", self.ns),
            Path::Lang(n, l) => format!("{}\x1f{n}\x1flang:{l}", self.ns),
            Path::Member(n, i) => format!("{}\x1f{n}\x1fitem:{i}", self.ns),
        };
        (k.len() <= MAP_KEY_MAX && !k.contains('\0')).then_some(k)
    }

    /// [`Key::map_key`] read back.
    pub fn from_map_key(k: &str) -> Option<Self> {
        let mut parts = k.splitn(3, '\x1f');
        let ns = parts.next()?.to_owned();
        let name = parts.next()?.to_owned();
        let path = match parts.next() {
            None => Path::Prop(name),
            Some(rest) => {
                if let Some(l) = rest.strip_prefix("lang:") {
                    Path::Lang(name, l.to_owned())
                } else {
                    Path::Member(name, rest.strip_prefix("item:")?.to_owned())
                }
            }
        };
        Some(Key { ns, path })
    }
}

impl fmt::Display for Key {
    /// `{uri}name`, `{uri}name[lang=de]`, `{uri}name[item=…]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.path {
            Path::Prop(n) => write!(f, "{{{}}}{n}", self.ns),
            Path::Lang(n, l) => write!(f, "{{{}}}{n}[lang={l}]", self.ns),
            Path::Member(n, i) => write!(f, "{{{}}}{n}[item={i}]", self.ns),
        }
    }
}

/// A unit's value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Unit {
    /// A simple value, or one language's text.
    Text(String),
    /// An array or struct carried whole, in a canonical form (two spellings of one value are
    /// equal).
    Whole(String),
    /// A keyword set's member is there.
    Present,
}

impl Unit {
    /// The text of a [`Unit::Text`].
    pub fn text(&self) -> Option<&str> {
        match self {
            Unit::Text(t) => Some(t),
            _ => None,
        }
    }

    fn map_value(&self) -> String {
        match self {
            Unit::Text(t) => format!("t:{t}"),
            Unit::Whole(c) => format!("w:{c}"),
            Unit::Present => "p".to_owned(),
        }
    }

    fn from_map_value(v: &str) -> Option<Self> {
        if let Some(t) = v.strip_prefix("t:") {
            Some(Unit::Text(t.to_owned()))
        } else if let Some(c) = v.strip_prefix("w:") {
            Some(Unit::Whole(c.to_owned()))
        } else {
            (v == "p").then_some(Unit::Present)
        }
    }
}

/// How the pack treats a property ([`class`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Merged per unit; agents write it through the verbs.
    Understood,
    /// A save stamp: each save makes its own, never an edit.
    Derived,
    /// Carried byte-exact; the app's latest save wins.
    Carried,
}

/// How the pack treats the property `ns` `name`.
pub fn class(ns: &str, name: &str) -> Class {
    match (ns, name) {
        (NS_XMP, "Rating" | "Label") => Class::Understood,
        (NS_XMP, "MetadataDate" | "ModifyDate" | "CreatorTool") => Class::Derived,
        (NS_XMPMM, "InstanceID") => Class::Derived,
        (NS_DC, "subject" | "title" | "description") => Class::Understood,
        (NS_LR, "hierarchicalSubject") => Class::Understood,
        (NS_CRS, f) if develop::understood(f) => Class::Understood,
        _ => Class::Carried,
    }
}

/// The merge unit a key belongs to: its develop group, else the key itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MergeUnit {
    /// A coupled develop group ([`develop::GROUPS`]).
    Group(&'static str),
    /// One key.
    Key(Key),
}

impl MergeUnit {
    /// The unit `key` merges in.
    pub fn of(key: &Key) -> Self {
        if key.ns == NS_CRS {
            if let Path::Prop(f) = &key.path {
                if let Some(g) = develop::group_of(f) {
                    return MergeUnit::Group(g);
                }
            }
        }
        MergeUnit::Key(key.clone())
    }
}

impl fmt::Display for MergeUnit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeUnit::Group(g) => write!(f, "develop:{g}"),
            MergeUnit::Key(k) => k.fmt(f),
        }
    }
}

/// A packet as units.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Model {
    pub units: BTreeMap<Key, Unit>,
}

impl Model {
    /// The units of `p`.
    pub fn of(p: &Packet) -> Model {
        let mut units = BTreeMap::new();
        for prop in &p.props {
            let (ns, name) = (prop.ns.as_str(), prop.name.as_str());
            match &prop.value {
                Value::Text(t) => {
                    units.insert(Key::prop(ns, name), Unit::Text(t.clone()));
                }
                Value::Uri(u) => {
                    units.insert(Key::prop(ns, name), Unit::Whole(format!("uri {u}")));
                }
                Value::Struct(c) => {
                    units.insert(Key::prop(ns, name), Unit::Whole(c.clone()));
                }
                Value::Array { kind, items } => {
                    let texts: Option<Vec<(&Option<String>, &str)>> = items
                        .iter()
                        .map(|i| match &i.value {
                            ItemValue::Text(t) => Some((&i.lang, t.as_str())),
                            ItemValue::Complex(_) => None,
                        })
                        .collect();
                    let set = KEYWORD_SETS.contains(&(ns, name)) && *kind == ArrayKind::Bag;
                    match texts {
                        Some(t) if set && t.iter().all(|(l, _)| l.is_none()) => {
                            for (_, item) in t {
                                units.insert(Key::member(ns, name, item), Unit::Present);
                            }
                        }
                        Some(t) if *kind == ArrayKind::Alt && langs_unique(&t) => {
                            for (l, text) in t {
                                let l = l.as_deref().unwrap_or_default();
                                units.insert(Key::lang(ns, name, l), Unit::Text(text.to_owned()));
                            }
                        }
                        _ => {
                            units.insert(
                                Key::prop(ns, name),
                                Unit::Whole(array_canon(*kind, items)),
                            );
                        }
                    }
                }
            }
        }
        Model { units }
    }

    /// The unit at `key`.
    pub fn get(&self, key: &Key) -> Option<&Unit> {
        self.units.get(key)
    }

    /// A simple property's text.
    pub fn text(&self, ns: &str, name: &str) -> Option<&str> {
        self.get(&Key::prop(ns, name)).and_then(Unit::text)
    }

    /// The rating (`xmp:Rating`): -1 rejected, 0 unrated, 1 to 5.
    pub fn rating(&self) -> Option<i64> {
        self.text(NS_XMP, "Rating")
            .and_then(|t| t.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .map(|v| v as i64)
    }

    /// The label (`xmp:Label`).
    pub fn label(&self) -> Option<&str> {
        self.text(NS_XMP, "Label")
    }

    /// The members of a keyword set, sorted.
    pub fn members(&self, ns: &str, name: &str) -> Vec<&str> {
        self.units
            .keys()
            .filter(|k| k.ns == ns)
            .filter_map(|k| match &k.path {
                Path::Member(n, i) if n == name => Some(i.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The keywords (`dc:subject`), sorted.
    pub fn keywords(&self) -> Vec<&str> {
        self.members(NS_DC, "subject")
    }

    /// One language of a language alternative.
    pub fn lang(&self, ns: &str, name: &str, lang: &str) -> Option<&str> {
        self.get(&Key::lang(ns, name, lang)).and_then(Unit::text)
    }

    /// Every unit of the property `ns` `name` (all its languages or members, or itself).
    pub fn of_prop<'a>(
        &'a self,
        ns: &'a str,
        name: &'a str,
    ) -> impl Iterator<Item = (&'a Key, &'a Unit)> {
        self.units
            .iter()
            .filter(move |(k, _)| k.ns == ns && k.name() == name)
    }

    /// The units of one merge unit.
    pub fn in_unit(&self, u: &MergeUnit) -> BTreeMap<Key, Unit> {
        self.units
            .iter()
            .filter(|(k, _)| MergeUnit::of(k) == *u)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// A unit's version: the first 12 hex digits of its value's digest, `none` when absent.
    /// A verb's `--if-version` names it.
    pub fn version(&self, key: &Key) -> String {
        match self.get(key) {
            None => "none".to_owned(),
            Some(u) => {
                let mut s = String::new();
                canon_unit(&mut s, key, u);
                hex(Digest::of(s.as_bytes()).as_bytes())[..12].to_owned()
            }
        }
    }

    /// The process version (`crs:ProcessVersion`).
    pub fn process_version(&self) -> Option<&str> {
        self.text(NS_CRS, "ProcessVersion")
    }

    /// Whether the develop settings say they are already applied to the pixels.
    pub fn already_applied(&self) -> bool {
        self.text(NS_CRS, "AlreadyApplied")
            .is_some_and(|t| t.eq_ignore_ascii_case("true"))
    }

    /// The model as kit Map ops on [`ROOT`]: one set per unit. `Err` names the first key over
    /// the kit's key length.
    pub fn map_ops(&self) -> Result<Vec<MapOp>, Key> {
        self.units
            .iter()
            .map(|(k, u)| {
                Ok(MapOp::Set {
                    key: k.map_key().ok_or_else(|| k.clone())?,
                    value: k2_mpc_base::Value::Str(u.map_value()),
                })
            })
            .collect()
    }

    /// A model read back from the kit Map's entries; `None` if one isn't the pack's.
    pub fn from_map(map: &BTreeMap<String, k2_mpc_base::Value>) -> Option<Model> {
        let mut units = BTreeMap::new();
        for (k, v) in map {
            let key = Key::from_map_key(k)?;
            let unit = Unit::from_map_value(v.as_str()?)?;
            units.insert(key, unit);
        }
        Some(Model { units })
    }
}

fn langs_unique(t: &[(&Option<String>, &str)]) -> bool {
    let mut ls: Vec<&str> = Vec::with_capacity(t.len());
    for (l, _) in t {
        match l {
            Some(l) if !ls.contains(&l.as_str()) => ls.push(l),
            _ => return false,
        }
    }
    true
}

fn array_canon(kind: ArrayKind, items: &[crate::xmp::Item]) -> String {
    let mut s = format!("{}[", kind.rdf_name());
    for i in items {
        if let Some(l) = &i.lang {
            s.push_str(&format!("@{}:{l}", l.len()));
        }
        match &i.value {
            ItemValue::Text(t) => s.push_str(&format!("t{}:{t}", t.len())),
            ItemValue::Complex(c) => s.push_str(&format!("c{}:{c}", c.len())),
        }
    }
    s.push(']');
    s
}

fn canon_unit(s: &mut String, k: &Key, u: &Unit) {
    let ks = k.to_string();
    let us = u.map_value();
    s.push_str(&format!("{}:{ks}{}:{us}\n", ks.len(), us.len()));
}

/// Lower-case hex.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// What identifies a photo's sidecar across saves and moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    /// `xmpMM:DocumentID`: a hint only; not every writer sets it.
    pub document_id: Option<String>,
    /// `xmpMM:OriginalDocumentID`.
    pub original_document_id: Option<String>,
    /// `crs:RawFileName`: the raw file the sidecar names (no path).
    pub raw_file_name: Option<String>,
    /// The understood units, digested: equal when ratings, labels, keywords, titles, captions
    /// and the understood develop fields are.
    pub understood: Digest,
    /// Every unit, digested (save stamps aside).
    pub content: Digest,
}

impl Fingerprint {
    /// The fingerprint of `m`.
    pub fn of(m: &Model) -> Self {
        let mut und = String::new();
        let mut all = String::new();
        for (k, u) in &m.units {
            match class(&k.ns, k.name()) {
                Class::Understood => {
                    canon_unit(&mut und, k, u);
                    canon_unit(&mut all, k, u);
                }
                Class::Carried => canon_unit(&mut all, k, u),
                Class::Derived => {}
            }
        }
        Fingerprint {
            document_id: m.text(NS_XMPMM, "DocumentID").map(str::to_owned),
            original_document_id: m.text(NS_XMPMM, "OriginalDocumentID").map(str::to_owned),
            raw_file_name: m.text(NS_CRS, "RawFileName").map(str::to_owned),
            understood: Digest::of(und.as_bytes()),
            content: Digest::of(all.as_bytes()),
        }
    }
}

/// The durable photo key: the raw file's content digest, streamed (raw files are never
/// rewritten, so it survives a rename or a move).
pub fn photo_key(raw: &mut dyn Read) -> io::Result<Digest> {
    let mut d = Digest::stream();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match raw.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => d.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(d.finish())
}
