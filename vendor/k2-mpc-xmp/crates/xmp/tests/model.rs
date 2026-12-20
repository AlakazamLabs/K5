//! The model: keys by (namespace URI, property path), keyword sets, language units, classes,
//! merge units, versions, the fingerprint, and the kit Map it maps onto.

mod support;

use k2_mpc_base::{Doc, Edit};
use k2_mpc_xmp::develop::{self, spell};
use k2_mpc_xmp::model::{
    class, photo_key, Class, Fingerprint, Key, MergeUnit, Model, Path, Unit, ROOT, SCHEMA,
};
use k2_mpc_xmp::xmp::{Limits, Packet, NS_CRS, NS_DC, NS_LR, NS_XMP, NS_XMPMM};
use support::{plain, rich, sidecar, uri, Opts, P};

fn model(b: &[u8]) -> Model {
    Model::of(&Packet::parse(b, &Limits::default()).expect("reads"))
}

fn with(props: &[P], change: impl Fn(&mut Vec<P>)) -> Vec<u8> {
    let mut v = props.to_vec();
    change(&mut v);
    plain(&v)
}

fn replace(v: &mut [P], name: &str, value: &str) {
    for p in v.iter_mut() {
        if let P::S(_, n, val) = p {
            if *n == name {
                *val = value.to_owned();
            }
        }
    }
}

#[test]
fn units_are_keyed_by_uri_and_path() {
    let m = model(&plain(&rich()));
    assert_eq!(m.rating(), Some(3));
    assert_eq!(m.label(), Some("Red"));
    assert_eq!(m.keywords(), vec!["a & b", "alpha", "beta"]);
    assert_eq!(
        m.members(NS_LR, "hierarchicalSubject"),
        vec!["beta", "places|alpha"]
    );
    assert_eq!(m.lang(NS_DC, "title", "x-default"), Some("A title"));
    assert_eq!(
        m.lang(NS_DC, "description", "de"),
        Some("Eine Beschreibung")
    );
    assert!(m.get(&Key::member(NS_DC, "subject", "alpha")) == Some(&Unit::Present));
    for (ns, n) in [
        (NS_CRS, "ToneCurvePV2012"),
        (NS_XMPMM, "History"),
        (uri("ex"), "Struct"),
        (uri("ex"), "Nested"),
        (uri("ex"), "Short"),
        (uri("ex"), "Link"),
    ] {
        assert!(
            matches!(m.get(&Key::prop(ns, n)), Some(Unit::Whole(_))),
            "{n}"
        );
    }
    assert_eq!(
        m.get(&Key::prop(NS_DC, "subject")),
        None,
        "a set has no whole key"
    );
}

#[test]
fn every_form_is_the_same_model() {
    let first = model(&plain(&rich()));
    for o in Opts::all() {
        assert_eq!(model(&sidecar(&o, &rich())), first, "{o:?}");
    }
}

#[test]
fn only_simple_bags_of_the_keyword_properties_are_sets() {
    let seq = plain(&[P::Seq("dc", "subject", vec!["a".into(), "b".into()])]);
    assert!(matches!(
        model(&seq).get(&Key::prop(NS_DC, "subject")),
        Some(Unit::Whole(_))
    ));
    let other = plain(&[P::Bag("ex", "Tags", vec!["a".into()])]);
    assert!(model(&other).get(&Key::prop(uri("ex"), "Tags")).is_some());
    let dup = plain(&[P::Alt(
        "dc",
        "title",
        vec![("en".into(), "a".into()), ("en".into(), "b".into())],
    )]);
    assert!(matches!(
        model(&dup).get(&Key::prop(NS_DC, "title")),
        Some(Unit::Whole(_))
    ));
    // a repeated keyword is one member
    let rep = plain(&[P::Bag("dc", "subject", vec!["a".into(), "a".into()])]);
    assert_eq!(model(&rep).keywords(), vec!["a"]);
}

#[test]
fn classes_and_merge_units() {
    assert_eq!(class(NS_XMP, "Rating"), Class::Understood);
    assert_eq!(class(NS_XMP, "Label"), Class::Understood);
    assert_eq!(class(NS_DC, "subject"), Class::Understood);
    assert_eq!(class(NS_LR, "hierarchicalSubject"), Class::Understood);
    assert_eq!(class(NS_CRS, "Exposure2012"), Class::Understood);
    assert_eq!(class(NS_CRS, "WhiteBalance"), Class::Understood);
    assert_eq!(class(NS_CRS, "ToneCurvePV2012"), Class::Understood);
    assert_eq!(class(NS_XMP, "MetadataDate"), Class::Derived);
    assert_eq!(class(NS_XMPMM, "InstanceID"), Class::Derived);
    assert_eq!(class(NS_XMPMM, "History"), Class::Carried);
    assert_eq!(class(NS_CRS, "Sharpness"), Class::Carried);
    assert_eq!(class(NS_CRS, "MaskGroupBasedCorrections"), Class::Carried);
    assert_eq!(class(uri("ex"), "Plain"), Class::Carried);
    let wb = MergeUnit::Group("white_balance");
    assert_eq!(MergeUnit::of(&Key::prop(NS_CRS, "Temperature")), wb);
    assert_eq!(MergeUnit::of(&Key::prop(NS_CRS, "WhiteBalance")), wb);
    assert_eq!(
        MergeUnit::of(&Key::prop(NS_CRS, "CropAngle")),
        MergeUnit::Group("crop")
    );
    let k = Key::prop(NS_CRS, "Exposure2012");
    assert_eq!(MergeUnit::of(&k), MergeUnit::Key(k.clone()));
    let m = model(&plain(&rich()));
    let unit = m.in_unit(&wb);
    assert_eq!(unit.len(), 3, "WhiteBalance, Temperature, Tint");
}

#[test]
fn versions_follow_the_value_not_the_spelling() {
    let a = model(&plain(&rich()));
    let b = model(&sidecar(
        &Opts {
            elem: true,
            split: true,
            ..Opts::default()
        },
        &rich(),
    ));
    let k = Key::prop(NS_XMP, "Rating");
    assert_eq!(a.version(&k), b.version(&k));
    assert_eq!(a.version(&k).len(), 12);
    let c = model(&with(&rich(), |v| replace(v, "Rating", "4")));
    assert_ne!(a.version(&k), c.version(&k));
    assert_eq!(a.version(&Key::prop(NS_XMP, "Nope")), "none");
}

#[test]
fn the_model_round_trips_through_a_kit_map() {
    let m = model(&plain(&rich()));
    let mut doc = Doc::new(SCHEMA).expect("doc");
    let ops = m.map_ops().expect("keys fit");
    assert_eq!(ops.len(), m.units.len());
    doc.edit_as(
        7,
        &[Edit::Map {
            root: ROOT.into(),
            ops,
        }],
    )
    .expect("edit");
    let back = Model::from_map(&doc.map(ROOT).expect("map")).expect("ours");
    assert_eq!(back, m);
    for k in m.units.keys() {
        assert_eq!(Key::from_map_key(&k.map_key().unwrap()).as_ref(), Some(k));
    }
    // a key over the kit's length is named, never cut
    let long = "n".repeat(300);
    let mut big = Model::default();
    big.units
        .insert(Key::prop("urn:x", &long), Unit::Text("1".into()));
    assert_eq!(big.map_ops().unwrap_err(), Key::prop("urn:x", &long));
}

#[test]
fn the_fingerprint_ignores_save_stamps() {
    let base = Fingerprint::of(&model(&plain(&rich())));
    assert_eq!(base.document_id.as_deref(), Some("xmp.did:0001"));
    assert_eq!(base.raw_file_name.as_deref(), Some("IMG_0001.CR3"));
    let stamped = Fingerprint::of(&model(&with(&rich(), |v| {
        replace(v, "MetadataDate", "2030-01-01T00:00:00Z");
        replace(v, "InstanceID", "xmp.iid:9999");
        replace(v, "CreatorTool", "another tool");
    })));
    assert!(stamped.understood == base.understood && stamped.content == base.content);
    let rated = Fingerprint::of(&model(&with(&rich(), |v| replace(v, "Rating", "5"))));
    assert!(rated.understood != base.understood && rated.content != base.content);
    let carried = Fingerprint::of(&model(&with(&rich(), |v| replace(v, "Sharpness", "41"))));
    assert!(carried.understood == base.understood && carried.content != base.content);
}

#[test]
fn the_photo_key_is_the_raw_content() {
    let a = vec![7u8; 1 << 20];
    let mut b = a.clone();
    b[123_456] = 8;
    let ka = photo_key(&mut a.as_slice()).unwrap();
    assert_eq!(ka, photo_key(&mut a.as_slice()).unwrap());
    assert_ne!(ka, photo_key(&mut b.as_slice()).unwrap());
}

#[test]
fn develop_values_are_spelled_and_range_checked() {
    let c = |n| develop::control(n).expect(n);
    assert_eq!(spell(c("exposure"), 0.7).as_deref(), Some("+0.70"));
    assert_eq!(spell(c("exposure"), -1.234).as_deref(), Some("-1.23"));
    assert_eq!(spell(c("exposure"), 0.0).as_deref(), Some("0.00"));
    assert_eq!(spell(c("exposure"), 5.01), None);
    assert_eq!(spell(c("exposure"), f64::NAN), None);
    assert_eq!(spell(c("contrast"), 12.0).as_deref(), Some("+12"));
    assert_eq!(spell(c("contrast"), -100.0).as_deref(), Some("-100"));
    assert_eq!(spell(c("contrast"), 101.0), None);
    assert_eq!(spell(c("temperature"), 5200.0).as_deref(), Some("5200"));
    assert_eq!(spell(c("temperature"), 1999.0), None);
    assert_eq!(spell(c("crop_top"), 0.1).as_deref(), Some("0.100000"));
    assert_eq!(develop::number("+0.30"), Some(0.3));
    assert_eq!(develop::number("abc"), None);
    assert_eq!(develop::group_of("Tint"), Some("white_balance"));
    assert!(develop::understood("Exposure2012"));
    assert!(!develop::understood("Sharpness"));
    // every control's field is understood, and names are unique
    for (i, ctl) in develop::CONTROLS.iter().enumerate() {
        assert!(develop::understood(ctl.field));
        assert!(develop::CONTROLS[..i]
            .iter()
            .all(|o| o.name != ctl.name && o.field != ctl.field));
    }
    let k = Key::prop(NS_CRS, "Exposure2012");
    assert!(matches!(k.path, Path::Prop(_)));
}
