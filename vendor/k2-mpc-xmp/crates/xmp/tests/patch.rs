//! The patch writer: untouched bytes stay exact, only named properties change, in every form.

mod support;

use k2_mpc_xmp::xmp::{
    ArrayKind, Change, Limits, NewValue, Packet, Value, WriteError, NS_CRS, NS_DC, NS_XMP,
};
use support::{plain, rich, sidecar, uri, Opts, P};

fn read(b: &[u8]) -> Packet {
    Packet::parse(b, &Limits::default()).expect("reads")
}

fn patch(b: &[u8], changes: &[Change]) -> Vec<u8> {
    read(b).patch(changes, &Limits::default()).expect("patches")
}

fn set(ns: &str, name: &str, v: &str) -> Change {
    Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Text(v.into()),
    }
}

fn bag(ns: &str, name: &str, items: &[&str]) -> Change {
    Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Array {
            kind: ArrayKind::Bag,
            items: items.iter().map(|i| (None, (*i).to_owned())).collect(),
        },
    }
}

fn remove(ns: &str, name: &str) -> Change {
    Change::Remove {
        ns: ns.into(),
        name: name.into(),
    }
}

/// The differing window of two byte strings: (common prefix, common suffix) lengths.
fn window(a: &[u8], b: &[u8]) -> (usize, usize) {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max = a.len().min(b.len()) - pre;
    let suf = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max)
        .take_while(|(x, y)| x == y)
        .count();
    (pre, suf)
}

#[test]
fn no_change_is_the_same_bytes_in_every_form() {
    for o in Opts::all() {
        let b = sidecar(&o, &rich());
        assert_eq!(patch(&b, &[]), b, "{o:?}");
        // removing an absent property changes nothing
        assert_eq!(patch(&b, &[remove(NS_XMP, "Nothing")]), b, "{o:?}");
    }
}

#[test]
fn one_property_edit_changes_only_that_property_s_bytes() {
    for o in Opts::all() {
        let b = sidecar(&o, &rich());
        let before = read(&b);
        let off = usize::from(o.bom) * 3;
        let r = before.get(NS_XMP, "Rating").unwrap().at.range();
        let out = patch(&b, &[set(NS_XMP, "Rating", "5")]);
        let after = read(&out);
        assert_eq!(
            after.get(NS_XMP, "Rating").unwrap().value,
            Value::Text("5".into())
        );
        if let Some(pad) = &before.wrapper.padding {
            // the padding absorbs the size: same length; only the value and the padding differ
            assert_eq!(out.len(), b.len(), "{o:?}");
            for i in 0..b.len() {
                let in_value = (off + r.start..off + r.end).contains(&i);
                let in_pad = (off + pad.start..off + pad.end).contains(&i);
                if !in_value && !in_pad {
                    assert_eq!(out[i], b[i], "{o:?}: byte {i}");
                }
            }
        } else {
            let (pre, suf) = window(&b, &out);
            assert!(
                pre >= off + r.start,
                "{o:?}: change starts before the property"
            );
            assert!(
                b.len() - suf <= off + r.end,
                "{o:?}: change ends after the property"
            );
        }
        // every other property: the same text, the same value
        for p in &before.props {
            if p.name == "Rating" {
                continue;
            }
            let q = after.get(&p.ns, &p.name).unwrap();
            assert_eq!(after.source(q), before.source(p), "{o:?} {}", p.name);
        }
    }
}

#[test]
fn every_change_kind_in_every_form() {
    let changes = vec![
        set(NS_XMP, "Rating", "-1"),
        set(NS_XMP, "Label", "Green & \"blue\" <x>"),
        set(NS_CRS, "Exposure2012", "+0.70"),
        remove(NS_CRS, "Sharpness"),
        remove(uri("ex"), "Struct"),
        bag(NS_DC, "subject", &["alpha", "gamma", "c < d"]),
        set(NS_CRS, "Dehaze", "+10"),
        set(NS_DC, "format", "image/x-raw"),
        set("urn:new-namespace", "Thing", "tab\there, cr\r\nand lf"),
        bag(uri("ex"), "Plain", &["now", "a bag"]),
        set(uri("ex"), "Empty", "filled"),
        Change::Set {
            ns: NS_DC.into(),
            name: "title".into(),
            value: NewValue::Array {
                kind: ArrayKind::Alt,
                items: vec![
                    (Some("x-default".into()), "New".into()),
                    (Some("fr".into()), "Nouveau".into()),
                ],
            },
        },
        set(uri("xmpMM"), "History", "replaced by text"),
    ];
    for o in Opts::all() {
        let b = sidecar(&o, &rich());
        let before = read(&b);
        let out = patch(&b, &changes);
        let after = read(&out);
        assert_eq!(after.bom(), o.bom);
        for c in &changes {
            let (ns, name) = c.key();
            match c {
                Change::Set { value, .. } => {
                    assert_eq!(
                        after.get(ns, name).unwrap().value,
                        value.as_value(),
                        "{o:?}"
                    )
                }
                Change::Remove { .. } => assert!(after.get(ns, name).is_none(), "{o:?}"),
            }
        }
        assert_eq!(after.props.len(), before.props.len() + 3 - 2, "{o:?}");
        if o.crlf {
            let text = std::str::from_utf8(&out).unwrap();
            assert_eq!(
                text.matches('\n').count(),
                text.matches("\r\n").count() + 1,
                "{o:?}: new lines use CR LF (the value's own LF aside)"
            );
        }
    }
}

#[test]
fn a_new_namespace_gets_a_declaration_and_a_free_prefix() {
    let b = plain(&[P::S("xmp", "Rating", "1".into())]);
    let out = patch(&b, &[set("urn:new", "A", "1")]);
    let text = String::from_utf8(out.clone()).unwrap();
    assert!(
        text.contains("<ns1:A xmlns:ns1=\"urn:new\">1</ns1:A>"),
        "{text}"
    );
    // a known namespace takes its usual prefix when it is free
    let out = patch(&b, &[set(NS_CRS, "Exposure2012", "+1.00")]);
    assert!(String::from_utf8(out)
        .unwrap()
        .contains("<crs:Exposure2012>+1.00</crs:Exposure2012>"));
    // ...and another when the file binds that prefix to something else
    let taken = String::from_utf8(b).unwrap().replace(
        "xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"",
        "xmlns:crs=\"urn:not-it\"",
    );
    let out = patch(taken.as_bytes(), &[set(NS_CRS, "Exposure2012", "+1.00")]);
    let t = String::from_utf8(out).unwrap();
    assert!(
        t.contains("<ns1:Exposure2012 xmlns:ns1=\"http://ns.adobe.com/camera-raw-settings/1.0/\">"),
        "{t}"
    );
}

#[test]
fn a_self_closing_description_takes_a_new_property() {
    let o = Opts {
        split: true,
        meta: true,
        ..Opts::default()
    };
    let b = sidecar(&o, &[P::S("xmp", "Rating", "1".into())]);
    assert!(String::from_utf8(b.clone()).unwrap().contains("/>"));
    let out = patch(&b, &[bag(NS_DC, "subject", &["k"])]);
    let after = read(&out);
    assert_eq!(after.descriptions.len(), 1);
    assert!(!after.descriptions[0].self_closing);
    assert!(after.get(NS_DC, "subject").is_some());
}

#[test]
fn refusals_write_nothing() {
    let b = plain(&rich());
    let p = read(&b);
    let l = Limits::default();
    assert_eq!(
        p.patch(&[set(NS_XMP, "Label", "bell\u{7}")], &l)
            .unwrap_err(),
        WriteError::BadChar
    );
    assert_eq!(
        p.patch(&[set(NS_XMP, "Rating", "1"), remove(NS_XMP, "Rating")], &l)
            .unwrap_err(),
        WriteError::Twice
    );
    assert_eq!(
        p.patch(&[set(NS_XMP, "1bad", "1")], &l).unwrap_err(),
        WriteError::BadName
    );
    assert_eq!(
        p.patch(&[set("", "Rating", "1")], &l).unwrap_err(),
        WriteError::BadName
    );
    let empty = format!("<rdf:RDF xmlns:rdf=\"{}\"/>", k2_mpc_xmp::xmp::NS_RDF);
    assert_eq!(
        read(empty.as_bytes())
            .patch(&[set(NS_XMP, "Rating", "1")], &l)
            .unwrap_err(),
        WriteError::NoDescription
    );
}

#[test]
fn growing_past_the_padding_grows_the_file() {
    let o = Opts {
        xpacket: true,
        meta: true,
        ..Opts::default()
    };
    let b = sidecar(&o, &rich());
    let big = "x".repeat(5000);
    let out = patch(&b, &[set(NS_XMP, "Label", &big)]);
    assert!(out.len() > b.len());
    assert_eq!(
        read(&out).get(NS_XMP, "Label").unwrap().value,
        Value::Text(big)
    );
    // shrinking pads back to the same length
    let out = patch(&b, &[remove(uri("ex"), "Plain")]);
    assert_eq!(out.len(), b.len());
}

#[test]
fn a_write_keeps_every_other_property() {
    support::rows::row_a_write_keeps_every_other_property().unwrap();
}

#[test]
fn a_new_property_is_in_its_own_namespace() {
    support::rows::row_a_new_property_is_in_its_own_namespace().unwrap();
}

#[test]
fn the_padding_takes_a_change_in_length() {
    support::rows::row_the_padding_takes_a_change_in_length().unwrap();
}
