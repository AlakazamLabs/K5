//! The attributes a pack leaves out of its nodes ([`AttrDefault`],
//! [`crate::session::BlobPack::attr_defaults`]), and how a read gives them back.

use std::collections::BTreeMap;

/// One attribute a pack doesn't store on a node when it has its usual value: the kit fills it in
/// when a node is read (`docs/SESSIONS.md`, "Attributes left out"), so the index stays small
/// and a reader still sees it. Never stored, hashed or compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttrDefault {
    /// The attribute's name.
    pub name: &'static str,
    /// Its value on a node that has none.
    pub value: AttrValue,
    /// Only on a node with this attribute stored (what tells the nodes it applies to from the
    /// others); `None`: every node.
    pub when: Option<&'static str>,
}

/// What an attribute left out reads as ([`AttrDefault::value`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttrValue {
    /// This text.
    Is(&'static str),
    /// The node's own name.
    NodeName,
}

impl AttrDefault {
    /// `name` reads as `value` on every node that has none stored.
    pub const fn new(name: &'static str, value: AttrValue) -> Self {
        AttrDefault {
            name,
            value,
            when: None,
        }
    }

    /// Only on nodes with the attribute `attr` stored.
    pub const fn when_has(mut self, attr: &'static str) -> Self {
        self.when = Some(attr);
        self
    }

    /// What it reads as on a node named `node_name` with `stored` attributes; `None` when the
    /// node stores it, or isn't one it applies to.
    fn on(&self, node_name: &str, stored: &BTreeMap<String, String>) -> Option<String> {
        if stored.contains_key(self.name) || self.when.is_some_and(|w| !stored.contains_key(w)) {
            return None;
        }
        Some(match self.value {
            AttrValue::Is(v) => v.to_owned(),
            AttrValue::NodeName => node_name.to_owned(),
        })
    }
}

/// Fill in `attrs`, a node's stored attributes (its name `node_name`), from `defaults`: what a
/// read shows. Returns the names filled in, sorted: an attribute stored with the same value
/// isn't among them, so a reader can still tell the two apart. The first default of a name
/// counts.
pub fn fill_attrs(
    defaults: &[AttrDefault],
    node_name: &str,
    attrs: &mut BTreeMap<String, String>,
) -> Vec<String> {
    let found: Vec<(&'static str, String)> = defaults
        .iter()
        .filter_map(|d| Some((d.name, d.on(node_name, attrs)?)))
        .collect();
    let mut filled = Vec::new();
    for (name, value) in found {
        if !attrs.contains_key(name) {
            attrs.insert(name.to_owned(), value);
            filled.push(name.to_owned());
        }
    }
    filled.sort();
    filled
}

/// The two sides of a changed attribute as an edit's result shows them: a side that has none
/// stored reads as its default, unless the other side stores that very value (then the change
/// is that it was set, or cleared, and the empty side stays empty).
pub(crate) fn fill_change(
    defaults: &[AttrDefault],
    attr: &str,
    was: Option<(&str, &BTreeMap<String, String>)>,
    now: Option<(&str, &BTreeMap<String, String>)>,
) -> (Option<String>, Option<String>) {
    let stored = |n: Option<(&str, &BTreeMap<String, String>)>| n?.1.get(attr).cloned();
    let left_out = |n: Option<(&str, &BTreeMap<String, String>)>| {
        let (name, attrs) = n?;
        defaults
            .iter()
            .filter(|d| d.name == attr)
            .find_map(|d| d.on(name, attrs))
    };
    let (b, a) = (stored(was), stored(now));
    let fb = b.clone().or_else(|| left_out(was));
    let fa = a.clone().or_else(|| left_out(now));
    if fb == fa {
        (b, a)
    } else {
        (fb, fa)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &[AttrDefault] = &[
        AttrDefault::new("edit", AttrValue::Is("1")).when_has("geom"),
        AttrDefault::new("kind", AttrValue::NodeName).when_has("geom"),
        AttrDefault::new("unit", AttrValue::Is("mm")),
    ];

    fn map(m: &[(&str, &str)]) -> BTreeMap<String, String> {
        m.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn a_node_reads_with_what_was_left_out() {
        let mut a = map(&[("geom", "ff"), ("unit", "mm")]);
        let filled = fill_attrs(D, "LINE", &mut a);
        assert_eq!(
            (a, filled),
            (
                map(&[
                    ("edit", "1"),
                    ("geom", "ff"),
                    ("kind", "LINE"),
                    ("unit", "mm")
                ]),
                vec!["edit".to_owned(), "kind".to_owned()]
            ),
            "a stored value stands and isn't named as filled in"
        );
        let mut layer = map(&[("edit", "0")]);
        assert_eq!(
            (fill_attrs(D, "Walls", &mut layer), layer),
            (
                vec!["unit".to_owned()],
                map(&[("edit", "0"), ("unit", "mm")])
            ),
            "a node without `geom` gets only what applies to every node"
        );
    }

    #[test]
    fn a_change_shows_a_default_unless_it_would_hide_the_change() {
        let none = map(&[("geom", "ff")]);
        let (zero, one) = (
            map(&[("geom", "ff"), ("edit", "0")]),
            map(&[("geom", "ff"), ("edit", "1")]),
        );
        let of = |a, b| fill_change(D, "edit", Some(("LINE", a)), Some(("LINE", b)));
        let s = |x: &str| Some(x.to_owned());
        assert_eq!(
            [of(&none, &zero), of(&zero, &none), of(&none, &one)],
            [(s("1"), s("0")), (s("0"), s("1")), (None, s("1"))]
        );
    }
}
