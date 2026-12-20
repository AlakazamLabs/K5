//! The merge of an app's save: a clash, concurrent edits that merge, keyword sets, languages,
//! develop groups, the process version, the app rewriting the whole file, held conflicts; and
//! the same rows on a JPEG the app saves, every byte outside its XMP segment the app's.

mod support;

use k2_mpc_base::session::{BlobMerge, BlobPack};
use k2_mpc_xmp::file::XmpFile;
use k2_mpc_xmp::jpeg::{Jpeg, XMP_HEADER};
use k2_mpc_xmp::merge::{
    merge_app_save, ConflictWhy, Conflicts, MergeError, Side, TakeError, Which,
};
use k2_mpc_xmp::model::{Key, MergeUnit, Model, Unit};
use k2_mpc_xmp::pack::XmpPack;
use k2_mpc_xmp::verbs::{edit, Op};
use k2_mpc_xmp::xmp::{
    ArrayKind, Change, Limits, NewValue, Packet, NS_CRS, NS_DC, NS_XMP, NS_XMP_NOTE,
};
use support::{exif, ext_seg, jfif, jpeg, plain, sidecar, uri, xmp_seg, Opts, P};

fn l() -> Limits {
    Limits::default()
}

fn model(b: &[u8]) -> Model {
    Model::of(&Packet::parse(b, &l()).expect("reads"))
}

fn base_props() -> Vec<P> {
    vec![
        P::S("xmp", "Rating", "3".into()),
        P::S("xmp", "Label", "Red".into()),
        P::S("xmp", "MetadataDate", "2020-01-01T00:00:00Z".into()),
        P::S("xmpMM", "DocumentID", "xmp.did:0001".into()),
        P::S("crs", "ProcessVersion", "11.0".into()),
        P::S("crs", "Exposure2012", "+0.30".into()),
        P::S("crs", "WhiteBalance", "As Shot".into()),
        P::S("crs", "Temperature", "5200".into()),
        P::S("crs", "Tint", "+4".into()),
        P::S("crs", "RawFileName", "IMG_0001.CR3".into()),
        P::S("ex", "Plain", "keep me".into()),
        P::Bag("dc", "subject", vec!["alpha".into(), "beta".into()]),
        P::Alt("dc", "title", vec![("x-default".into(), "A title".into())]),
        P::Seq(
            "crs",
            "ToneCurvePV2012",
            vec!["0, 0".into(), "255, 255".into()],
        ),
    ]
}

/// The app's save: the whole file written fresh, in its own spelling (elements, a wrapper).
fn app(props: &[P]) -> Vec<u8> {
    sidecar(
        &Opts {
            elem: true,
            meta: true,
            xpacket: true,
            ..Opts::default()
        },
        props,
    )
}

fn set_s(mut v: Vec<P>, name: &str, value: &str) -> Vec<P> {
    let mut found = false;
    for p in v.iter_mut() {
        if let P::S(_, n, val) = p {
            if *n == name {
                *val = value.to_owned();
                found = true;
            }
        }
    }
    assert!(found, "{name}");
    v
}

fn with(mut v: Vec<P>, f: impl FnOnce(&mut Vec<P>)) -> Vec<P> {
    f(&mut v);
    v
}

/// The agent's edit: our write, patched onto `bytes`.
fn agent(bytes: &[u8], changes: &[Change]) -> Vec<u8> {
    Packet::parse(bytes, &l())
        .unwrap()
        .patch(changes, &l())
        .unwrap()
}

fn set(ns: &str, name: &str, v: &str) -> Change {
    Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Text(v.into()),
    }
}

fn keywords(items: &[&str]) -> Change {
    Change::Set {
        ns: NS_DC.into(),
        name: "subject".into(),
        value: NewValue::Array {
            kind: ArrayKind::Bag,
            items: items.iter().map(|i| (None, (*i).to_owned())).collect(),
        },
    }
}

#[test]
fn a_clash_keeps_the_person_s_value_and_holds_the_agent_s() {
    let b = app(&base_props());
    let o = agent(&b, &[set(NS_XMP, "Rating", "5")]);
    let t = app(&set_s(base_props(), "Rating", "2"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(
        model(&m.bytes).rating(),
        Some(2),
        "the file keeps the person's"
    );
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    assert_eq!(c.why, ConflictWhy::BothChanged);
    let k = Key::prop(NS_XMP, "Rating");
    assert_eq!(c.unit, MergeUnit::Key(k.clone()));
    assert_eq!(c.agent.get(&k), Some(&Unit::Text("5".into())));
    assert_eq!(c.person.get(&k), Some(&Unit::Text("2".into())));
    assert_eq!(c.base.get(&k), Some(&Unit::Text("3".into())));
    // the same clash, the same id
    let again = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(again.conflicts[0].id, c.id);
    // nothing else changed: the merge is the app's save, byte for byte
    assert_eq!(m.bytes, t);

    // take the agent's: the file gets 5, and the record goes
    let held = Conflicts::default();
    held.hold(m.conflicts.clone());
    held.hold(m.conflicts.clone());
    assert_eq!(held.list().len(), 1, "held once");
    let out = held
        .take(&c.id, Side::Agent, &m.bytes, &l())
        .unwrap()
        .expect("bytes");
    assert_eq!(model(&out).rating(), Some(5));
    assert!(held.list().is_empty());
    assert_eq!(
        held.take(&c.id, Side::Agent, &out, &l()),
        Err(TakeError::NotFound(c.id.clone()))
    );
    // take the person's: nothing to write
    held.hold(m.conflicts.clone());
    assert_eq!(held.take(&c.id, Side::Person, &m.bytes, &l()), Ok(None));
    // stale: the file moved on since the clash
    held.hold(m.conflicts.clone());
    let moved = app(&set_s(base_props(), "Rating", "1"));
    assert_eq!(
        held.take(&c.id, Side::Agent, &moved, &l()),
        Err(TakeError::Stale)
    );
}

#[test]
fn the_same_change_on_both_sides_is_no_conflict() {
    let b = app(&base_props());
    let o = agent(&b, &[set(NS_XMP, "Rating", "4")]);
    let t = app(&set_s(base_props(), "Rating", "4"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert!(m.conflicts.is_empty());
    assert_eq!(model(&m.bytes).rating(), Some(4));
}

#[test]
fn concurrent_edits_to_different_units_merge() {
    let b = app(&base_props());
    let o = agent(
        &b,
        &[
            set(NS_CRS, "Exposure2012", "+0.70"),
            set(NS_XMP, "Label", "Green"),
        ],
    );
    // the person: a rating, a white balance change, a caption
    let t = app(&with(
        set_s(set_s(base_props(), "Rating", "4"), "Temperature", "4800"),
        |v| {
            v.push(P::Alt(
                "dc",
                "description",
                vec![("x-default".into(), "Harbour".into())],
            ))
        },
    ));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = model(&m.bytes);
    assert_eq!(r.rating(), Some(4));
    assert_eq!(r.text(NS_CRS, "Temperature"), Some("4800"));
    assert_eq!(r.text(NS_CRS, "Exposure2012"), Some("+0.70"));
    assert_eq!(r.label(), Some("Green"));
    assert_eq!(r.lang(NS_DC, "description", "x-default"), Some("Harbour"));
    // carried and derived: the app's, untouched
    let pt = Packet::parse(&t, &l()).unwrap();
    let pm = Packet::parse(&m.bytes, &l()).unwrap();
    for (ns, n) in [
        (uri("ex"), "Plain"),
        (NS_XMP, "MetadataDate"),
        (NS_CRS, "ToneCurvePV2012"),
    ] {
        assert_eq!(
            pm.source(pm.get(ns, n).unwrap()),
            pt.source(pt.get(ns, n).unwrap()),
            "{n}"
        );
    }
}

#[test]
fn a_coupled_group_conflicts_as_one() {
    // agent: temperature; person: white balance mode to Auto. One group, one conflict.
    let b = app(&base_props());
    let o = agent(
        &b,
        &[
            set(NS_CRS, "Temperature", "6100"),
            set(NS_CRS, "WhiteBalance", "Custom"),
        ],
    );
    let t = app(&set_s(base_props(), "WhiteBalance", "Auto"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].unit, MergeUnit::Group("white_balance"));
    let r = model(&m.bytes);
    assert_eq!(r.text(NS_CRS, "WhiteBalance"), Some("Auto"));
    assert_eq!(
        r.text(NS_CRS, "Temperature"),
        Some("5200"),
        "no half-and-half"
    );
}

#[test]
fn keywords_merge_as_a_set() {
    let b = app(&base_props());
    // agent: adds gamma, removes beta; person: adds delta, removes alpha
    let o = agent(&b, &[keywords(&["alpha", "gamma"])]);
    let t = app(&with(base_props(), |v| {
        v.retain(|p| !matches!(p, P::Bag("dc", "subject", _)));
        v.push(P::Bag("dc", "subject", vec!["beta".into(), "delta".into()]));
    }));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert!(m.conflicts.is_empty());
    assert_eq!(model(&m.bytes).keywords(), vec!["delta", "gamma"]);
    // both add the same keyword: once
    let o = agent(&b, &[keywords(&["alpha", "beta", "same"])]);
    let t = app(&with(base_props(), |v| {
        v.retain(|p| !matches!(p, P::Bag("dc", "subject", _)));
        v.push(P::Bag(
            "dc",
            "subject",
            vec!["alpha".into(), "beta".into(), "same".into()],
        ));
    }));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(model(&m.bytes).keywords(), vec!["alpha", "beta", "same"]);
}

/// What the built merge does with a keyword one side adds and the other removes. Each keyword
/// is its own unit (present or absent), merged three-way, so an add and a removal of one
/// keyword never come from one base (an add needs it absent, a removal present) and never
/// clash. Neither "add wins" nor "the person's value wins" is a rule: the base decides which
/// side changed it, and an unsure base keeps both.
#[test]
fn a_keyword_added_and_removed_follows_the_base_never_a_side() {
    let s0 = app(&base_props()); // alpha, beta
    let kw = |items: &[&str]| {
        app(&with(base_props(), |v| {
            v.retain(|p| !matches!(p, P::Bag("dc", "subject", _)));
            v.push(P::Bag(
                "dc",
                "subject",
                items.iter().map(|s| (*s).to_owned()).collect(),
            ));
        }))
    };
    // the kit wrote nothing since the last outside save (s0, its base): the agent adds gamma
    // (not written back yet); the person, who never saw it, saves a rating. Gamma was never
    // theirs to remove: it is kept.
    let pack = XmpPack::default();
    let ours = agent(&s0, &[keywords(&["alpha", "beta", "gamma"])]);
    let rated = app(&set_s(base_props(), "Rating", "4"));
    match pack.merge3_bytes(&s0, &ours, &rated) {
        BlobMerge::Merged(b) => assert_eq!(model(&b).keywords(), ["alpha", "beta", "gamma"]),
        d => panic!("{d:?}"),
    }
    // the person removes alpha, which was in the base; the agent kept it: removed
    let removed = kw(&["beta"]);
    match pack.merge3_bytes(&s0, &ours, &removed) {
        BlobMerge::Merged(b) => assert_eq!(model(&b).keywords(), ["beta", "gamma"]),
        d => panic!("{d:?}"),
    }
    // the kit wrote gamma to the file (V1), and an agent's V2 is pending. The person's save has
    // no gamma: did they remove it after reading V1, or never read V1? The kit asks the pack from
    // both candidates, s0 and V1; they give different merges, so it keeps both: the file holds
    // the person's save (no gamma), the agent's version (gamma) is the conflict copy.
    let v1 = ours.clone();
    let v2 = agent(&v1, &[set(NS_XMP, "Label", "Green")]);
    let no_gamma = kw(&["alpha", "beta"]);
    let (from_s0, from_v1) = (
        pack.merge3_bytes(&s0, &v2, &no_gamma),
        pack.merge3_bytes(&v1, &v2, &no_gamma),
    );
    assert!(matches!(from_s0, BlobMerge::Merged(_)) && matches!(from_v1, BlobMerge::Merged(_)));
    assert_ne!(from_s0, from_v1, "the candidates disagree");
    // the two readings, each from an exact base
    let kept = merge_app_save(&s0, &v2, &no_gamma, &l()).unwrap();
    assert_eq!(model(&kept.bytes).keywords(), ["alpha", "beta", "gamma"]);
    let dropped = merge_app_save(&v1, &v2, &no_gamma, &l()).unwrap();
    assert_eq!(model(&dropped.bytes).keywords(), ["alpha", "beta"]);
    assert!(kept.conflicts.is_empty() && dropped.conflicts.is_empty());
}

#[test]
fn languages_merge_apart() {
    let b = app(&base_props());
    let o = agent(
        &b,
        &[Change::Set {
            ns: NS_DC.into(),
            name: "title".into(),
            value: NewValue::Array {
                kind: ArrayKind::Alt,
                items: vec![
                    (Some("x-default".into()), "A title".into()),
                    (Some("de".into()), "Ein Titel".into()),
                ],
            },
        }],
    );
    let t = app(&with(base_props(), |v| {
        v.retain(|p| !matches!(p, P::Alt("dc", "title", _)));
        v.push(P::Alt(
            "dc",
            "title",
            vec![("x-default".into(), "New".into())],
        ));
    }));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert!(m.conflicts.is_empty());
    let r = model(&m.bytes);
    assert_eq!(r.lang(NS_DC, "title", "x-default"), Some("New"));
    assert_eq!(r.lang(NS_DC, "title", "de"), Some("Ein Titel"));
}

#[test]
fn a_process_version_change_holds_every_develop_change() {
    let b = app(&base_props());
    let o = agent(
        &b,
        &[
            set(NS_CRS, "Exposure2012", "+0.70"),
            set(NS_XMP, "Rating", "5"),
        ],
    );
    let t = app(&set_s(base_props(), "ProcessVersion", "15.4"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].why, ConflictWhy::ProcessVersion);
    let r = model(&m.bytes);
    assert_eq!(r.text(NS_CRS, "Exposure2012"), Some("+0.30"));
    assert_eq!(r.rating(), Some(5), "a non-develop change still merges");
}

#[test]
fn an_unpatchable_agent_change_is_held_not_lost() {
    let b = app(&base_props());
    let o = agent(
        &b,
        &[Change::Set {
            ns: NS_CRS.into(),
            name: "ToneCurvePV2012".into(),
            value: NewValue::Array {
                kind: ArrayKind::Seq,
                items: vec![(None, "0, 10".into()), (None, "255, 255".into())],
            },
        }],
    );
    let t = app(&set_s(base_props(), "Rating", "4"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].why, ConflictWhy::NotPatchable);
    assert_eq!(m.conflicts[0].unit, MergeUnit::Group("tone_curve"));
    assert_eq!(model(&m.bytes).rating(), Some(4));
}

#[test]
fn carried_units_are_the_app_s() {
    let b = app(&base_props());
    let o = agent(
        &b,
        &[set(uri("ex"), "Plain", "an agent can't, but if it did")],
    );
    let t = app(&set_s(base_props(), "Rating", "4"));
    let m = merge_app_save(&b, &o, &t, &l()).unwrap();
    assert!(m.conflicts.is_empty());
    assert_eq!(model(&m.bytes).text(uri("ex"), "Plain"), Some("keep me"));
}

/// The key finding: the app rewrites the whole file from its catalog, so a field it didn't
/// touch still holds its old value. Against our write that reads as the person reverting the
/// agent; against the save the app made it on, it reads as nothing.
#[test]
fn the_app_rewriting_the_whole_file_diffs_against_the_save_it_was_made_on() {
    let save1 = app(&base_props());
    let ours = agent(&save1, &[set(NS_CRS, "Exposure2012", "+0.70")]);
    // the person rates; the app writes its catalog's stale exposure with it
    let save2 = app(&set_s(base_props(), "Rating", "4"));

    // against our write, the agent's exposure is lost
    let m = merge_app_save(&ours, &ours, &save2, &l()).unwrap();
    assert_eq!(model(&m.bytes).text(NS_CRS, "Exposure2012"), Some("+0.30"));

    // the kit wrote nothing to the file since the app's save (ours is not written back yet),
    // so it hands the pack that save as the base, and the agent's exposure stays
    match XmpPack::default().merge3_bytes(&save1, &ours, &save2) {
        BlobMerge::Merged(b) => {
            let r = model(&b);
            assert_eq!(r.text(NS_CRS, "Exposure2012"), Some("+0.70"));
            assert_eq!(r.rating(), Some(4));
        }
        d => panic!("{d:?}"),
    }
}

#[test]
fn the_pack_merges_through_the_kit_s_hook() {
    let pack = XmpPack::default();
    assert!(pack.can_merge());
    let save1 = app(&base_props());
    let ours = agent(&save1, &[set(NS_CRS, "Exposure2012", "+0.70")]);
    let save2 = app(&set_s(base_props(), "Rating", "4"));
    // from the base the kit hands in, with nothing handed over before: a new pack, as after a
    // restart, merges as any other
    let merged = match pack.merge3_bytes(&save1, &ours, &save2) {
        BlobMerge::Merged(b) => {
            let r = model(&b);
            assert_eq!(r.text(NS_CRS, "Exposure2012"), Some("+0.70"));
            assert_eq!(r.rating(), Some(4));
            b
        }
        m => panic!("{m:?}"),
    };
    // the same inputs, the same answer: the pack answers from its three inputs alone
    assert_eq!(
        pack.merge3_bytes(&save1, &ours, &save2),
        BlobMerge::Merged(merged.clone())
    );
    // a clash keeps both whole files: the person read the merge in and labelled the photo
    // Blue while an agent labelled it Green. The pack holds nothing a restart would lose
    let ours2 = agent(&merged, &[set(NS_XMP, "Label", "Green")]);
    let save3 = app(&set_s(
        set_s(set_s(base_props(), "Rating", "4"), "Label", "Blue"),
        "Exposure2012",
        "+0.70",
    ));
    assert!(!merge_app_save(&merged, &ours2, &save3, &l())
        .unwrap()
        .conflicts
        .is_empty());
    assert_eq!(
        pack.merge3_bytes(&merged, &ours2, &save3),
        BlobMerge::Conflict
    );
    // an unreadable save is kept beside, never merged
    assert_eq!(
        pack.merge3_bytes(&merged, &ours2, b"<not xmp"),
        BlobMerge::Conflict
    );
    assert!(matches!(
        merge_app_save(&ours, &ours, b"<not xmp", &l()),
        Err(MergeError::Read(Which::Theirs, _))
    ));
}

// The base is the kit's: it hands the pack the last outside save, and, when it wrote the file
// since, each image it wrote; it takes a merge only when every one gives the same bytes. These
// rows show what the pack answers from each; tests/kit_disk.rs runs the same under the kit.

/// The last outside save is the base, and content never elects: the person relabelled the
/// photo Blue (the last outside save, which the kit took in) and an agent set it back to Red.
/// The app's save is made on the person's save, so the agent's Red lands. An older save is no
/// base: diffed against it, the agent's Red would read as no change and be lost.
#[test]
fn the_last_outside_save_is_the_base() {
    let s1 = app(&base_props());
    let s2 = app(&set_s(base_props(), "Label", "Blue"));
    let ours = agent(&s2, &[set(NS_XMP, "Label", "Red")]);
    let s3 = app(&set_s(set_s(base_props(), "Label", "Blue"), "Rating", "4"));
    match XmpPack::default().merge3_bytes(&s2, &ours, &s3) {
        BlobMerge::Merged(b) => {
            let r = model(&b);
            assert_eq!(r.label(), Some("Red"), "the agent's");
            assert_eq!(r.rating(), Some(4), "the person's");
        }
        d => panic!("{d:?}"),
    }
    // the loss from an older base, for the record: diffed against s1, the agent's Red is dropped
    let lost = merge_app_save(&s1, &ours, &s3, &l()).unwrap();
    assert_eq!(model(&lost.bytes).label(), Some("Blue"));
}

/// The kit wrote V1 (an agent's exposure) since the last outside save, and an agent's V2 is
/// not written back yet. A save that read V1 in gives one merge from each candidate (the last
/// outside save, V1), so the kit takes it.
#[test]
fn a_save_that_read_the_kit_s_write_gives_one_merge_from_each_candidate() {
    let s0 = app(&base_props());
    let v1 = agent(&s0, &[set(NS_CRS, "Exposure2012", "+0.70")]);
    let v2 = agent(&v1, &[set(NS_XMP, "Label", "Green")]);
    let read_in = app(&set_s(
        set_s(base_props(), "Exposure2012", "+0.70"),
        "Rating",
        "4",
    ));
    let pack = XmpPack::default();
    let from_s0 = pack.merge3_bytes(&s0, &v2, &read_in);
    assert_eq!(from_s0, pack.merge3_bytes(&v1, &v2, &read_in));
    match from_s0 {
        BlobMerge::Merged(b) => {
            let r = model(&b);
            assert_eq!(r.text(NS_CRS, "Exposure2012"), Some("+0.70"));
            assert_eq!(r.label(), Some("Green"));
            assert_eq!(r.rating(), Some(4));
        }
        d => panic!("{d:?}"),
    }
}

/// The stale guard: the app never read V1 and saves its catalog's exposure. From the last
/// outside save the agent's exposure stays; from V1 it reads as reverted. The two merges
/// differ, so the kit keeps both: never a silent overwrite.
#[test]
fn a_stale_save_gives_different_merges_from_the_candidates() {
    let s0 = app(&base_props());
    let v1 = agent(&s0, &[set(NS_CRS, "Exposure2012", "+0.70")]);
    let v2 = agent(&v1, &[set(NS_XMP, "Label", "Green")]);
    let stale = app(&set_s(base_props(), "Rating", "4"));
    let pack = XmpPack::default();
    let (from_s0, from_v1) = (
        pack.merge3_bytes(&s0, &v2, &stale),
        pack.merge3_bytes(&v1, &v2, &stale),
    );
    let exposure = |m: &BlobMerge| match m {
        BlobMerge::Merged(b) => model(b).text(NS_CRS, "Exposure2012").map(str::to_owned),
        d => panic!("{d:?}"),
    };
    assert_eq!(exposure(&from_s0).as_deref(), Some("+0.70"));
    assert_eq!(exposure(&from_v1).as_deref(), Some("+0.30"));
}

// The rows on a JPEG: the person's app saves the JPEG (its XMP segment written again from the
// app's catalog), while an agent's change went in through the verbs.

/// A JPEG holding `props` in the app's spelling.
fn app_jpeg(props: &[P]) -> Vec<u8> {
    jpeg(&[jfif(), exif(), xmp_seg(&app(props))])
}

fn jmodel(b: &[u8]) -> Model {
    XmpFile::read(b, &l()).expect("reads").model()
}

/// Every byte but the standard XMP segment's: the start of image, each other segment, and the
/// scan (the entropy-coded data) to the end.
fn non_xmp(b: &[u8]) -> Vec<Vec<u8>> {
    let j = Jpeg::parse(b).expect("walks");
    let mut out = vec![b[..2].to_vec()];
    for s in &j.segments {
        if !(s.marker == 0xe1 && b[s.data.clone()].starts_with(XMP_HEADER)) {
            out.push(b[s.range.clone()].to_vec());
        }
    }
    out.push(b[j.scan..].to_vec());
    out
}

#[test]
fn a_jpeg_save_and_an_agent_s_change_to_another_property_both_land() {
    let save1 = app_jpeg(&base_props());
    // the agent labels the photo: only ours' XMP segment changes
    let ours = edit(&save1, &[Op::Label(Some("Green".into()))], &[], &l()).unwrap();
    assert_eq!(non_xmp(&ours), non_xmp(&save1));
    // the person rates in their app, which writes the whole packet again, and the image with it
    let mut save2 = app_jpeg(&set_s(base_props(), "Rating", "4"));
    save2.extend_from_slice(b" re-encoded by the app");
    let m = merge_app_save(&save1, &ours, &save2, &l()).unwrap();
    assert!(m.conflicts.is_empty(), "{:?}", m.conflicts);
    let r = jmodel(&m.bytes);
    assert_eq!(r.rating(), Some(4), "the person's");
    assert_eq!(r.label(), Some("Green"), "the agent's");
    // the merged file is the app's JPEG: every byte outside the XMP segment as it saved them
    assert_eq!(non_xmp(&m.bytes), non_xmp(&save2));
    assert_ne!(non_xmp(&m.bytes), non_xmp(&ours));
    // the units merged as they do in sidecars: the same result as the sidecar rows
    let side1 = app(&base_props());
    let side_ours = edit(&side1, &[Op::Label(Some("Green".into()))], &[], &l()).unwrap();
    let side2 = app(&set_s(base_props(), "Rating", "4"));
    let s = merge_app_save(&side1, &side_ours, &side2, &l()).unwrap();
    assert_eq!(model(&s.bytes), r);
    assert_eq!(
        Jpeg::parse(&m.bytes).unwrap().standard_packet(),
        Ok(Some(&s.bytes[..])),
        "the same packet, written the same way"
    );

    // through the pack's hook, with the app's previous save as the base
    let pack = XmpPack::default();
    match pack.merge3_bytes(&save1, &ours, &save2) {
        BlobMerge::Merged(b) => {
            let r = jmodel(&b);
            assert_eq!(r.rating(), Some(4));
            assert_eq!(r.label(), Some("Green"));
            assert_eq!(non_xmp(&b), non_xmp(&save2));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_jpeg_clash_keeps_the_person_s_value_and_holds_the_agent_s() {
    let save1 = app_jpeg(&base_props());
    let ours = edit(&save1, &[Op::Rating(5)], &[], &l()).unwrap();
    let save2 = app_jpeg(&set_s(base_props(), "Rating", "2"));
    let m = merge_app_save(&save1, &ours, &save2, &l()).unwrap();
    // the person's value is in the file: the app's JPEG, byte for byte
    assert_eq!(jmodel(&m.bytes).rating(), Some(2));
    assert_eq!(m.bytes, save2);
    // the agent's is held, never last-writer-wins
    assert_eq!(m.conflicts.len(), 1);
    let c = &m.conflicts[0];
    let k = Key::prop(NS_XMP, "Rating");
    assert_eq!(c.why, ConflictWhy::BothChanged);
    assert_eq!(c.unit, MergeUnit::Key(k.clone()));
    assert_eq!(c.agent.get(&k), Some(&Unit::Text("5".into())));
    assert_eq!(c.person.get(&k), Some(&Unit::Text("2".into())));
    assert_eq!(c.base.get(&k), Some(&Unit::Text("3".into())));
    // the same clash in sidecars: the same conflict, the same id
    let side1 = app(&base_props());
    let side = merge_app_save(
        &side1,
        &edit(&side1, &[Op::Rating(5)], &[], &l()).unwrap(),
        &app(&set_s(base_props(), "Rating", "2")),
        &l(),
    )
    .unwrap();
    assert_eq!(side.conflicts, m.conflicts);

    // taking the agent's writes it into the JPEG's XMP segment, nowhere else
    let held = Conflicts::default();
    held.hold(m.conflicts.clone());
    let out = held
        .take(&c.id, Side::Agent, &m.bytes, &l())
        .unwrap()
        .expect("bytes");
    assert_eq!(jmodel(&out).rating(), Some(5));
    assert_eq!(non_xmp(&out), non_xmp(&save2));
    assert!(held.list().is_empty());
    // the person's: nothing to write
    held.hold(m.conflicts.clone());
    assert_eq!(held.take(&c.id, Side::Person, &m.bytes, &l()), Ok(None));
    // the app saved again since: stale
    held.hold(m.conflicts.clone());
    let moved = app_jpeg(&set_s(base_props(), "Rating", "1"));
    assert_eq!(
        held.take(&c.id, Side::Agent, &moved, &l()),
        Err(TakeError::Stale)
    );

    // through the pack's hook: a clash keeps both whole files (the kit's conflict copy)
    let pack = XmpPack::default();
    assert_eq!(
        pack.merge3_bytes(&save1, &ours, &save2),
        BlobMerge::Conflict
    );
}

/// An agent's change to a property the app's JPEG holds in its Extended XMP can't be written
/// there: it is held as a conflict, never dropped and never written elsewhere.
#[test]
fn an_agent_s_change_held_in_extended_xmp_is_a_conflict() {
    const GUID: &str = "00112233445566778899AABBCCDDEEFF";
    let rdf = "xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"";
    let standard = |rating: &str| {
        format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF {rdf}><rdf:Description \
             rdf:about=\"\" xmlns:xmp=\"{NS_XMP}\" xmlns:xmpNote=\"{NS_XMP_NOTE}\" \
             xmp:Rating=\"{rating}\" xmpNote:HasExtendedXMP=\"{GUID}\"/></rdf:RDF></x:xmpmeta>"
        )
        .into_bytes()
    };
    let ext = format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF {rdf}><rdf:Description rdf:about=\"\" \
         xmlns:dc=\"{NS_DC}\"><dc:subject><rdf:Bag><rdf:li>far</rdf:li><rdf:li>near</rdf:li>\
         </rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"
    )
    .into_bytes();
    let with = |std_pk: Vec<u8>| {
        jpeg(&[
            jfif(),
            xmp_seg(&std_pk),
            ext_seg(GUID, ext.len() as u32, 0, &ext),
        ])
    };
    let base = with(standard("3"));
    let theirs = with(standard("4"));
    // ours: the same photo with a keyword more (as a sidecar: the units are the same units)
    let ours = plain(&[
        P::S("xmp", "Rating", "3".into()),
        P::Bag(
            "dc",
            "subject",
            vec!["far".into(), "near".into(), "mid".into()],
        ),
    ]);
    let m = merge_app_save(&base, &ours, &theirs, &l()).unwrap();
    assert_eq!(m.conflicts.len(), 1);
    assert_eq!(m.conflicts[0].why, ConflictWhy::NotPatchable);
    assert_eq!(
        m.conflicts[0].unit,
        MergeUnit::Key(Key::member(NS_DC, "subject", "mid"))
    );
    assert_eq!(m.bytes, theirs, "the app's JPEG as it saved it");
    let r = jmodel(&m.bytes);
    assert_eq!(r.rating(), Some(4));
    assert_eq!(r.keywords(), vec!["far", "near"]);
}
