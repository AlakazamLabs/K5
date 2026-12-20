//! A node's attributes as a pack hands them over ([`Attrs`]): a small map of text to text, in
//! one allocation however many it holds.

use std::collections::BTreeMap;
use std::fmt;

/// **A node's attributes** ([`super::DraftNode::attrs`], [`super::DraftNode::weak`]): names and
/// values, each name once, in order of the names' bytes, as a `BTreeMap<String, String>` holds
/// them. It is used like one (`insert`, `get`, `iter`, `remove`, `extend`, `collect`, `From` and
/// into a `BTreeMap`), and takes one allocation of about the text's own size where a map takes
/// hundreds of bytes before its first entry: an index of 100,000 nodes holds two per node.
///
/// Made for the few attributes a node has: past 256 of them, or 4 KiB in all, it holds a map
/// instead, so however many a file makes a pack insert, each costs a bounded step (the kit
/// refuses a draft with more than [`super::INDEX_ATTRS_MAX`] on a node, but only once the pack
/// hands it over).
///
/// ```
/// use k2_mpc_base::index::Attrs;
/// let mut a = Attrs::new();
/// a.insert("layer".into(), "Walls".into());
/// a.insert("color".into(), "7".into());
/// assert_eq!(a.insert("layer".into(), "Doors".into()).as_deref(), Some("Walls"));
/// assert_eq!(a.get("layer"), Some("Doors"));
/// assert_eq!(a.iter().collect::<Vec<_>>(), [("color", "7"), ("layer", "Doors")]);
/// ```
#[derive(Clone)]
pub struct Attrs(Held);

// boxed, so that both ways take two words: a node has two of these, and few are ever maps
#[derive(Clone)]
#[allow(clippy::box_collection)]
enum Held {
    /// Per entry, in order, the name's length and the value's (each a little-endian base-128
    /// number), then their bytes.
    Packed(Box<[u8]>),
    /// More than is held packed.
    Map(Box<BTreeMap<String, String>>),
}

/// The most entries held packed: as many as a node may have.
const PACKED_ENTRIES: usize = super::INDEX_ATTRS_MAX;
/// The most bytes held packed, names and values together: what one insert copies at most.
const PACKED_BYTES: usize = 4096;

/// Whether `entries` in `bytes` are too many to hold packed.
fn over(entries: usize, bytes: usize) -> bool {
    // the planted fault: packed however many there are
    let never = plant_on!(
        crate::differential::index_mutant()
            == Some(crate::differential::IndexMutant::AttrsAlwaysPacked)
    );
    !never && (entries > PACKED_ENTRIES || bytes > PACKED_BYTES)
}

#[cfg(test)]
thread_local! {
    /// What the packed form cost on this thread: entries walked and bytes copied.
    static WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Count `n` entries walked or bytes copied (tests only).
fn work(n: usize) {
    #[cfg(test)]
    WORK.with(|w| w.set(w.get() + n as u64));
    #[cfg(not(test))]
    let _ = n;
}

impl Default for Attrs {
    fn default() -> Self {
        Attrs(Held::Packed(Box::default()))
    }
}

impl PartialEq for Attrs {
    /// The same names and values, however each is held.
    fn eq(&self, o: &Self) -> bool {
        self.iter().eq(o.iter())
    }
}

impl Eq for Attrs {}

fn put_len(b: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        b.push((n & 0x7f) as u8 | 0x80);
        n >>= 7;
    }
    b.push(n as u8);
}

/// The number at `at`, and where it ends.
fn len_at(b: &[u8], mut at: usize) -> (usize, usize) {
    let (mut n, mut shift) = (0usize, 0u32);
    while let Some(x) = b.get(at) {
        n |= usize::from(x & 0x7f) << shift;
        at += 1;
        if x & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    (n, at)
}

/// The entry at `at`: where its name starts, its value starts, and it ends.
fn entry_at(b: &[u8], at: usize) -> (usize, usize, usize) {
    let (k, at) = len_at(b, at);
    let (v, at) = len_at(b, at);
    (at, at + k, at + k + v)
}

/// Text this type wrote from a `str`.
fn text(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap_or_default()
}

fn put_entry(b: &mut Vec<u8>, k: &str, v: &str) {
    put_len(b, k.len());
    put_len(b, v.len());
    b.extend_from_slice(k.as_bytes());
    b.extend_from_slice(v.as_bytes());
}

/// The bytes a length takes.
fn len_len(n: usize) -> usize {
    let mut b = 1;
    let mut n = n >> 7;
    while n > 0 {
        b += 1;
        n >>= 7;
    }
    b
}

impl Attrs {
    /// None: no allocation.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        match &self.0 {
            Held::Packed(b) => b.is_empty(),
            Held::Map(m) => m.is_empty(),
        }
    }

    pub fn len(&self) -> usize {
        match &self.0 {
            Held::Packed(_) => self.iter().count(),
            Held::Map(m) => m.len(),
        }
    }

    /// The names and values, in order of the names' bytes.
    pub fn iter(&self) -> AttrsIter<'_> {
        AttrsIter(match &self.0 {
            Held::Packed(b) => Entries::Packed(b, 0),
            Held::Map(m) => Entries::Map(m.iter()),
        })
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.iter().map(|(k, _)| k)
    }

    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.iter().map(|(_, v)| v)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        match &self.0 {
            Held::Packed(_) => self.iter().find(|(k, _)| *k == name).map(|(_, v)| v),
            Held::Map(m) => m.get(name).map(String::as_str),
        }
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Set `name` to `value`; returns the value it had.
    pub fn insert(&mut self, name: String, value: String) -> Option<String> {
        let held = match &mut self.0 {
            Held::Map(m) => return m.insert(name, value),
            Held::Packed(b) => b,
        };
        let p = place(held, &name);
        let entries = p.entries + usize::from(p.was.is_none());
        let size = len_len(name.len()) + len_len(value.len()) + name.len() + value.len();
        let bytes = held.len() - (p.to - p.from) + size;
        if over(entries, bytes) {
            work(held.len());
            let mut m = self.to_map();
            m.insert(name, value);
            self.0 = Held::Map(Box::new(m));
            return p.was;
        }
        let mut b = Vec::with_capacity(bytes);
        b.extend_from_slice(&held[..p.from]);
        put_entry(&mut b, &name, &value);
        b.extend_from_slice(&held[p.to..]);
        work(b.len());
        *held = b.into_boxed_slice();
        p.was
    }

    /// Take `name` out; returns the value it had.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        let held = match &mut self.0 {
            Held::Map(m) => return m.remove(name),
            Held::Packed(b) => b,
        };
        let p = place(held, name);
        if p.was.is_some() {
            let mut b = Vec::with_capacity(held.len() - (p.to - p.from));
            b.extend_from_slice(&held[..p.from]);
            b.extend_from_slice(&held[p.to..]);
            work(b.len());
            *held = b.into_boxed_slice();
        }
        p.was
    }

    fn to_map(&self) -> BTreeMap<String, String> {
        self.iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    /// Held packed, whatever its size: for a row, which is never changed again.
    pub(crate) fn packed(self) -> Attrs {
        match self.0 {
            Held::Packed(_) => self,
            Held::Map(m) => Gather {
                map: Some(*m),
                ..Gather::default()
            }
            .packed(),
        }
    }
}

/// Where a name's entry is in a packed run.
struct Place {
    /// The bytes it takes; with none, the empty place it goes at.
    from: usize,
    to: usize,
    was: Option<String>,
    /// The entries in the run.
    entries: usize,
}

fn place(b: &[u8], name: &str) -> Place {
    let mut p = Place {
        from: b.len(),
        to: b.len(),
        was: None,
        entries: 0,
    };
    let (mut at, mut found) = (0, false);
    while at < b.len() {
        let (k, v, end) = entry_at(b, at);
        p.entries += 1;
        if !found && b[k..v] >= *name.as_bytes() {
            found = true;
            let same = b[k..v] == *name.as_bytes();
            (p.from, p.to) = (at, if same { end } else { at });
            p.was = same.then(|| text(&b[v..end]).to_owned());
        }
        at = end;
    }
    work(p.entries);
    p
}

/// Attributes gathered one by one, in any order: while the names come in order each entry is
/// appended; from the first that doesn't, the rest go through a map, so no order costs more than
/// a sort.
#[derive(Default)]
pub(crate) struct Gather {
    b: Vec<u8>,
    entries: usize,
    /// The last entry's name.
    last: std::ops::Range<usize>,
    /// Every entry, once a name came out of order or again.
    map: Option<BTreeMap<String, String>>,
}

impl Gather {
    pub(crate) fn push(&mut self, name: &str, value: &str) {
        if self.map.is_none() && (self.b.is_empty() || self.b[self.last.clone()] < *name.as_bytes())
        {
            let at = self.b.len();
            put_entry(&mut self.b, name, value);
            let (k, v, _) = entry_at(&self.b, at);
            self.last = k..v;
            self.entries += 1;
            return;
        }
        let b = std::mem::take(&mut self.b);
        self.map
            .get_or_insert_with(|| Attrs(Held::Packed(b.into_boxed_slice())).to_map())
            .insert(name.to_owned(), value.to_owned());
    }

    fn of(a: Attrs) -> Self {
        let b = match a.0 {
            Held::Packed(b) => b.into_vec(),
            Held::Map(m) => {
                return Gather {
                    map: Some(*m),
                    ..Gather::default()
                }
            }
        };
        let (mut at, mut entries, mut last) = (0, 0, 0..0);
        while at < b.len() {
            let (k, v, end) = entry_at(&b, at);
            (at, last) = (end, k..v);
            entries += 1;
        }
        Gather {
            b,
            entries,
            last,
            map: None,
        }
    }

    /// What was gathered, to be used and changed as any [`Attrs`].
    pub(crate) fn done(self) -> Attrs {
        let (entries, bytes) = match &self.map {
            None => (self.entries, self.b.len()),
            Some(m) => (m.len(), m.iter().map(|(k, v)| k.len() + v.len() + 2).sum()),
        };
        if !over(entries, bytes) {
            return self.packed();
        }
        let map = match self.map {
            Some(m) => m,
            None => self.packed().to_map(),
        };
        Attrs(Held::Map(Box::new(map)))
    }

    /// [`Attrs::packed`] of what was gathered.
    pub(crate) fn packed(self) -> Attrs {
        let mut b = self.b;
        for (k, v) in self.map.iter().flatten() {
            put_entry(&mut b, k, v);
        }
        Attrs(Held::Packed(b.into_boxed_slice()))
    }
}

/// [`Attrs::iter`].
#[derive(Debug, Clone)]
pub struct AttrsIter<'a>(Entries<'a>);

#[derive(Debug, Clone)]
enum Entries<'a> {
    /// The run, and where the next entry starts.
    Packed(&'a [u8], usize),
    Map(std::collections::btree_map::Iter<'a, String, String>),
}

impl<'a> Iterator for AttrsIter<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let (b, at) = match &mut self.0 {
            Entries::Map(m) => return m.next().map(|(k, v)| (k.as_str(), v.as_str())),
            Entries::Packed(b, at) => (*b, at),
        };
        if *at >= b.len() {
            return None;
        }
        let (k, v, end) = entry_at(b, *at);
        *at = end;
        Some((text(&b[k..v]), text(&b[v..end])))
    }
}

impl<'a> IntoIterator for &'a Attrs {
    type Item = (&'a str, &'a str);
    type IntoIter = AttrsIter<'a>;

    fn into_iter(self) -> AttrsIter<'a> {
        self.iter()
    }
}

impl fmt::Debug for Attrs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl std::ops::Index<&str> for Attrs {
    type Output = str;

    /// The value of `name`, which must be there (as for a `BTreeMap`); [`Attrs::get`] asks.
    fn index(&self, name: &str) -> &str {
        match self.get(name) {
            Some(v) => v,
            None => panic!("no attribute {name:?}"),
        }
    }
}

impl<K: AsRef<str>, V: AsRef<str>> Extend<(K, V)> for Attrs {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, more: I) {
        let mut g = Gather::of(std::mem::take(self));
        for (k, v) in more {
            g.push(k.as_ref(), v.as_ref());
        }
        *self = g.done();
    }
}

impl<K: AsRef<str>, V: AsRef<str>> FromIterator<(K, V)> for Attrs {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(entries: I) -> Self {
        let mut a = Attrs::new();
        a.extend(entries);
        a
    }
}

impl From<BTreeMap<String, String>> for Attrs {
    fn from(m: BTreeMap<String, String>) -> Self {
        m.iter().collect()
    }
}

impl From<Attrs> for BTreeMap<String, String> {
    fn from(a: Attrs) -> Self {
        match a.0 {
            Held::Map(m) => *m,
            Held::Packed(_) => a.to_map(),
        }
    }
}

impl PartialEq<BTreeMap<String, String>> for Attrs {
    fn eq(&self, m: &BTreeMap<String, String>) -> bool {
        self.iter()
            .eq(m.iter().map(|(k, v)| (k.as_str(), v.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Names that collide, sort around each other, and are outside ASCII; values of every
    /// length class (empty, under and over the one-byte length).
    fn name() -> impl Strategy<Value = String> {
        prop_oneof!["[a-c]{0,3}", "[é壁a\u{0}\u{10348}]{0,2}", "[a-z]{120,140}",]
    }

    #[derive(Debug, Clone)]
    enum Op {
        Insert(String, String),
        Remove(String),
        Extend(Vec<(String, String)>),
    }

    fn op() -> impl Strategy<Value = Op> {
        let value = || prop_oneof!["[x-z]{0,4}", "壁{0,3}", "[x]{126,130}", "[x]{16380,16390}"];
        prop_oneof![
            4 => (name(), value()).prop_map(|(k, v)| Op::Insert(k, v)),
            1 => name().prop_map(Op::Remove),
            1 => prop::collection::vec((name(), value()), 0..6).prop_map(Op::Extend),
        ]
    }

    proptest! {
        /// attrs_are_a_map: any run of inserts, removes and extends leaves what a
        /// `BTreeMap<String, String>` holds, in the same order, with the same returns.
        #[test]
        fn attrs_are_a_map(ops in prop::collection::vec(op(), 0..24)) {
            let mut a = Attrs::new();
            let mut m: BTreeMap<String, String> = BTreeMap::new();
            for o in ops {
                match o {
                    Op::Insert(k, v) => {
                        prop_assert_eq!(a.insert(k.clone(), v.clone()), m.insert(k, v));
                    }
                    Op::Remove(k) => prop_assert_eq!(a.remove(&k), m.remove(&k)),
                    Op::Extend(e) => {
                        a.extend(e.clone());
                        m.extend(e);
                    }
                }
                prop_assert!(a == m, "attrs_are_a_map: {:?} is {:?}", a, m);
                prop_assert_eq!(a.len(), m.len());
                prop_assert_eq!(a.is_empty(), m.is_empty());
                prop_assert_eq!(format!("{a:?}"), format!("{m:?}"));
                for k in m.keys().map(String::as_str).chain(["", "a", "zz"]) {
                    prop_assert_eq!(a.get(k), m.get(k).map(String::as_str));
                }
            }
            prop_assert_eq!(&Attrs::from(m.clone()), &a, "the same buffer however it was built");
            let shuffled: Attrs = m.iter().rev().collect();
            prop_assert_eq!(&shuffled, &a);
            prop_assert_eq!(BTreeMap::from(a), m);
        }
    }

    /// many_inserts_take_a_bounded_step_each: a pack that inserts names taken from a file can be
    /// handed any number of them. However many there are, in either order, and however often one
    /// is set again, an insert walks and copies no more than a small run, and the result is the
    /// map's. Counted, not timed. Plant: `attrs-always-packed` (`MPC_INDEX_MUTANT`).
    #[test]
    fn many_inserts_take_a_bounded_step_each() {
        const N: u64 = 5_000;
        let step = (PACKED_BYTES + PACKED_ENTRIES) as u64;
        let cost = |f: &mut dyn FnMut()| {
            let was = WORK.with(std::cell::Cell::get);
            f();
            WORK.with(std::cell::Cell::get) - was
        };
        crate::differential::under_env_index_mutant(|| {
            let names: Vec<String> = (0..N).map(|i| format!("n{i:05}")).collect();
            let map: BTreeMap<String, String> =
                names.iter().map(|n| (n.clone(), "v".repeat(8))).collect();
            let (mut up, mut down, mut again) = (Attrs::new(), Attrs::new(), Attrs::new());
            let costs = [
                cost(&mut || {
                    for n in &names {
                        up.insert(n.clone(), "v".repeat(8));
                    }
                }),
                cost(&mut || {
                    for n in names.iter().rev() {
                        down.insert(n.clone(), "v".repeat(8));
                    }
                }),
                // one name over and over, its value as long as is still held packed
                cost(&mut || {
                    for i in 0..N as usize {
                        again.insert("a".into(), "v".repeat(PACKED_BYTES - 8 - i % 2));
                    }
                }),
            ];
            let most = [
                PACKED_ENTRIES as u64 * step,
                PACKED_ENTRIES as u64 * step,
                N * step,
            ];
            assert!(
                costs.iter().zip(&most).all(|(c, m)| *c > 0 && c <= m),
                "many_inserts_take_a_bounded_step_each: {costs:?} walked and copied, at most \
                 {most:?}"
            );
            assert!(up == map && down == map && again.len() == 1);
        });
    }

    /// Both ways of holding them take two words in a node, and past the limits, or back under
    /// them, they are the same attributes.
    #[test]
    fn packed_and_mapped_are_the_same_attributes() {
        assert_eq!(std::mem::size_of::<Attrs>(), 16);
        let many: Attrs = (0..PACKED_ENTRIES + 1)
            .map(|i| (format!("n{i}"), "v"))
            .collect();
        let long: Attrs = [("a", "v".repeat(PACKED_BYTES))].into_iter().collect();
        for a in [many, long] {
            assert!(matches!(a.0, Held::Map(_)));
            let p = a.clone().packed();
            assert!(matches!(p.0, Held::Packed(_)));
            assert_eq!(p, a);
            assert_eq!(BTreeMap::from(p), BTreeMap::from(a));
        }
    }

    #[test]
    #[should_panic(expected = "no attribute \"b\"")]
    fn an_index_of_no_attribute_stops() {
        let a: Attrs = [("a", "1")].into_iter().collect();
        assert_eq!(&a["a"], "1");
        let _ = &a["b"];
    }
}
