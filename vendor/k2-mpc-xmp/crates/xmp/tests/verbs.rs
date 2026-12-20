//! The verbs: their registry, the filter, and each edit on one sidecar, with its refusals and
//! a parity row per person action (the agent's verb leaves the same unit the person's app
//! writes).

mod support;

use k2_mpc_base::parity::{Source, VerbKind};
use k2_mpc_base::tools::exit::{NO, USAGE};
use k2_mpc_xmp::model::{Key, Model};
use k2_mpc_xmp::verbs::{
    edit, matches, registry, Amount, Cond, Flag, Guard, Op, VerbRefused, ROWS, VERBS,
};
use k2_mpc_xmp::xmp::{Limits, Packet, NS_CRS, NS_DC, NS_LR, NS_XMP};
use support::{plain, rich, sidecar, uri, Opts, P};

fn l() -> Limits {
    Limits::default()
}

fn model(b: &[u8]) -> Model {
    Model::of(&Packet::parse(b, &l()).expect("reads"))
}

fn run(b: &[u8], ops: &[Op]) -> Result<Vec<u8>, VerbRefused> {
    edit(b, ops, &[], &l())
}

fn ok(b: &[u8], ops: &[Op]) -> Model {
    model(&run(b, ops).expect("edits"))
}

#[test]
fn the_registry_lists_every_verb_and_row() {
    let r = registry().expect("a valid file registry");
    for v in VERBS {
        let spec = r.get(v.name).expect(v.name);
        assert_eq!(spec.source, Source::File);
        for s in v.serves {
            assert!(ROWS.contains(s), "{}: {s} is not a row", v.name);
        }
    }
    for row in ROWS {
        assert!(
            VERBS.iter().any(|v| v.serves.contains(row)),
            "no verb serves {row}"
        );
    }
    let edits = VERBS.iter().filter(|v| v.kind == VerbKind::Edit).count();
    assert_eq!(edits, 10);
}

#[test]
fn the_filter() {
    let m = model(&plain(&rich()));
    let c = |s: &str| Cond::parse(s).expect(s);
    assert!(matches(
        &[c("rating>=3"), c("label=Red"), c("keyword=alpha")],
        &m
    ));
    assert!(!matches(&[c("rating>=4")], &m));
    assert!(matches(
        &[c("rating<=3"), c("rating=3"), c("edited=yes")],
        &m
    ));
    assert!(!matches(&[c("keyword=nope")], &m));
    assert!(!matches(&[c("flag=reject")], &m));
    assert!(matches(&[], &m));
    let bare = model(&plain(&[]));
    assert!(matches(&[c("rating=0"), c("edited=no")], &bare));
    for bad in ["rating>x", "colour=red", "keyword=", ""] {
        assert!(Cond::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn ratings_flags_and_labels() {
    let b = plain(&rich());
    assert_eq!(ok(&b, &[Op::Rating(5)]).rating(), Some(5));
    assert_eq!(run(&b, &[Op::Rating(6)]), Err(VerbRefused::Range("rating")));
    assert_eq!(
        run(&b, &[Op::Rating(-1)]),
        Err(VerbRefused::Range("rating"))
    );
    let rejected = run(&b, &[Op::Flag(Flag::Reject)]).unwrap();
    assert_eq!(model(&rejected).rating(), Some(-1));
    assert_eq!(ok(&rejected, &[Op::Flag(Flag::None)]).rating(), Some(0));
    assert_eq!(
        ok(&b, &[Op::Flag(Flag::None)]).rating(),
        Some(3),
        "not rejected: kept"
    );
    assert_eq!(
        ok(&b, &[Op::Label(Some("Green".into()))]).label(),
        Some("Green")
    );
    assert_eq!(ok(&b, &[Op::Label(None)]).label(), None);
    assert_eq!(
        run(&b, &[Op::Label(Some(String::new()))]),
        Err(VerbRefused::Bad("label"))
    );
}

#[test]
fn keywords_keep_the_hierarchy_in_step() {
    let b = plain(&rich());
    let m = ok(
        &b,
        &[Op::KeywordAdd {
            keyword: "harbour".into(),
            parent: Some("places|coast".into()),
        }],
    );
    assert!(m.keywords().contains(&"harbour"));
    assert!(m
        .members(NS_LR, "hierarchicalSubject")
        .contains(&"places|coast|harbour"));
    // no parent, a photo with a hierarchy: a top-level path too
    let m = ok(
        &b,
        &[Op::KeywordAdd {
            keyword: "gull".into(),
            parent: None,
        }],
    );
    assert!(m.members(NS_LR, "hierarchicalSubject").contains(&"gull"));
    // no hierarchy: none is made
    let flat = plain(&[P::Bag("dc", "subject", vec!["a".into()])]);
    let m = ok(
        &flat,
        &[Op::KeywordAdd {
            keyword: "b".into(),
            parent: None,
        }],
    );
    assert_eq!(m.keywords(), vec!["a", "b"]);
    assert!(m.members(NS_LR, "hierarchicalSubject").is_empty());
    // remove: the keyword and every path ending in it
    let m = ok(
        &b,
        &[Op::KeywordRemove {
            keyword: "alpha".into(),
        }],
    );
    assert!(!m.keywords().contains(&"alpha"));
    assert_eq!(m.members(NS_LR, "hierarchicalSubject"), vec!["beta"]);
    for bad in ["", "a|b"] {
        assert_eq!(
            run(
                &b,
                &[Op::KeywordAdd {
                    keyword: bad.into(),
                    parent: None
                }]
            ),
            Err(VerbRefused::Bad("keyword"))
        );
    }
}

#[test]
fn titles_and_captions_by_language() {
    let b = plain(&rich());
    let m = ok(
        &b,
        &[
            Op::Title {
                lang: "fr".into(),
                text: "Un titre".into(),
            },
            Op::Caption {
                lang: "x-default".into(),
                text: "New caption".into(),
            },
        ],
    );
    assert_eq!(m.lang(NS_DC, "title", "fr"), Some("Un titre"));
    assert_eq!(m.lang(NS_DC, "title", "x-default"), Some("A title"));
    assert_eq!(
        m.lang(NS_DC, "description", "x-default"),
        Some("New caption")
    );
    assert_eq!(
        m.lang(NS_DC, "description", "de"),
        Some("Eine Beschreibung")
    );
}

#[test]
fn develop_absolute_relative_and_refused() {
    let b = plain(&rich());
    let dev = |sets: &[(&str, Amount)]| {
        Op::Develop(sets.iter().map(|(n, a)| ((*n).to_owned(), *a)).collect())
    };
    let m = ok(
        &b,
        &[dev(&[
            ("exposure", Amount::To(0.7)),
            ("clarity", Amount::To(15.0)),
        ])],
    );
    assert_eq!(m.text(NS_CRS, "Exposure2012"), Some("+0.70"));
    assert_eq!(m.text(NS_CRS, "Clarity2012"), Some("+15"));
    // relative: from the value read (+0.30)
    let m = ok(&b, &[dev(&[("exposure", Amount::By(0.3))])]);
    assert_eq!(m.text(NS_CRS, "Exposure2012"), Some("+0.60"));
    assert_eq!(
        run(&b, &[dev(&[("dehaze", Amount::By(5.0))])]),
        Err(VerbRefused::NoValue("dehaze".into()))
    );
    assert_eq!(
        run(&b, &[dev(&[("exposure", Amount::By(9.0))])]),
        Err(VerbRefused::Range("exposure"))
    );
    assert_eq!(
        run(&b, &[dev(&[("sharpness", Amount::To(10.0))])]),
        Err(VerbRefused::UnknownControl("sharpness".into()))
    );
    assert_eq!(
        run(&b, &[dev(&[("crop_top", Amount::To(0.1))])]),
        Err(VerbRefused::UnknownControl("crop_top".into())),
        "crop goes through crop set"
    );
    // temperature: white balance becomes custom (one group)
    let m = ok(&b, &[dev(&[("temperature", Amount::To(6100.0))])]);
    assert_eq!(m.text(NS_CRS, "Temperature"), Some("6100"));
    assert_eq!(m.text(NS_CRS, "WhiteBalance"), Some("Custom"));
    // an unknown or missing process version, or applied settings: read only
    let mut v = rich();
    for p in v.iter_mut() {
        if let P::S("crs", "ProcessVersion", val) = p {
            *val = "99.0".into();
        }
    }
    assert_eq!(
        run(&plain(&v), &[dev(&[("exposure", Amount::To(0.1))])]),
        Err(VerbRefused::ProcessVersion)
    );
    assert_eq!(
        run(&plain(&[]), &[dev(&[("exposure", Amount::To(0.1))])]),
        Err(VerbRefused::ProcessVersion)
    );
    let mut v = rich();
    v.push(P::S("crs", "AlreadyApplied", "True".into()));
    assert_eq!(
        run(&plain(&v), &[dev(&[("exposure", Amount::To(0.1))])]),
        Err(VerbRefused::AlreadyApplied)
    );
}

#[test]
fn crop() {
    let b = plain(&rich());
    let m = ok(
        &b,
        &[Op::Crop {
            top: 0.1,
            left: 0.05,
            bottom: 0.9,
            right: 0.95,
            angle: Some(-1.5),
        }],
    );
    assert_eq!(m.text(NS_CRS, "HasCrop"), Some("True"));
    assert_eq!(m.text(NS_CRS, "CropTop"), Some("0.100000"));
    assert_eq!(m.text(NS_CRS, "CropRight"), Some("0.950000"));
    assert_eq!(m.text(NS_CRS, "CropAngle"), Some("-1.50"));
    let bad = Op::Crop {
        top: 0.9,
        left: 0.0,
        bottom: 0.1,
        right: 1.0,
        angle: None,
    };
    assert_eq!(run(&b, &[bad]), Err(VerbRefused::Range("crop")));
}

#[test]
fn guards_refuse_a_moved_unit() {
    let b = plain(&rich());
    let k = Key::prop(NS_XMP, "Rating");
    let read = model(&b).version(&k);
    let g = Guard {
        key: k.clone(),
        version: read.clone(),
    };
    let after = edit(&b, &[Op::Rating(4)], std::slice::from_ref(&g), &l()).unwrap();
    // the person moved the rating since: the agent's guarded edit is refused
    let e = edit(&after, &[Op::Rating(1)], &[g], &l()).unwrap_err();
    assert_eq!(e, VerbRefused::Stale(k.to_string()));
    assert_eq!(e.exit(), NO);
    assert_eq!(VerbRefused::Range("rating").exit(), USAGE);
}

#[test]
fn an_edit_leaves_every_other_unit_byte_exact() {
    for o in [
        Opts::default(),
        Opts {
            elem: true,
            split: true,
            xpacket: true,
            meta: true,
            ..Opts::default()
        },
    ] {
        let b = sidecar(&o, &rich());
        let out = run(
            &b,
            &[
                Op::Rating(1),
                Op::KeywordAdd {
                    keyword: "new".into(),
                    parent: None,
                },
            ],
        )
        .unwrap();
        let (p, q) = (
            Packet::parse(&b, &l()).unwrap(),
            Packet::parse(&out, &l()).unwrap(),
        );
        for prop in &p.props {
            if matches!(
                (prop.ns.as_str(), prop.name.as_str()),
                (NS_XMP, "Rating") | (NS_DC, "subject") | (NS_LR, "hierarchicalSubject")
            ) {
                continue;
            }
            let after = q.get(&prop.ns, &prop.name).unwrap();
            assert_eq!(q.source(after), p.source(prop), "{o:?} {}", prop.name);
        }
        assert!(q.get(uri("ex"), "Plain").is_some());
    }
}

/// Parity: each person action in the app and the agent's verb leave the same unit.
#[test]
fn parity_rows() {
    let base = rich();
    let person = |name: &str, value: &str| {
        let mut v = base.clone();
        for p in v.iter_mut() {
            if let P::S(_, n, val) = p {
                if *n == name {
                    *val = value.to_owned();
                }
            }
        }
        model(&sidecar(
            &Opts {
                elem: true,
                ..Opts::default()
            },
            &v,
        ))
    };
    let b = plain(&base);
    let rows: Vec<(&str, Op, Model)> = vec![
        ("rate a photo", Op::Rating(4), person("Rating", "4")),
        (
            "reject a photo",
            Op::Flag(Flag::Reject),
            person("Rating", "-1"),
        ),
        (
            "label a photo",
            Op::Label(Some("Blue".into())),
            person("Label", "Blue"),
        ),
        (
            "develop a photo",
            Op::Develop(vec![("exposure".into(), Amount::To(1.0))]),
            person("Exposure2012", "+1.00"),
        ),
    ];
    for (row, op, want) in rows {
        assert!(ROWS.contains(&row));
        assert_eq!(ok(&b, &[op]), want, "{row}");
    }
}
