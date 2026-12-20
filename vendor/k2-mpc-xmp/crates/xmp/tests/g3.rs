//! G3 rows: never a silent overwrite, never a lost change. Each row drives the pack only
//! through the kit's hook (`BlobPack::merge3_bytes`, as the kit calls it: `base` the base the kit
//! elects, `ours` the doc, `theirs` the save), so it reads the same against every version of the
//! pack. A row passes when the agent's change is either in the merged file or kept whole
//! (`BlobMerge::Conflict`: the kit keeps both); it fails when the merge drops it. The rows where
//! the kit chooses among bases (a stale save after its write, a restart) run under the kit
//! itself, in `tests/kit_disk.rs`.

mod support;

use k2_mpc_base::session::{BlobMerge, BlobPack};
use k2_mpc_xmp::model::Model;
use k2_mpc_xmp::pack::XmpPack;
use k2_mpc_xmp::xmp::{Change, Limits, NewValue, Packet, NS_CRS, NS_XMP};
use support::{sidecar, Opts, P};

fn l() -> Limits {
    Limits::default()
}

fn model(b: &[u8]) -> Model {
    Model::of(&Packet::parse(b, &l()).expect("reads"))
}

/// G3 holds for `ns` `name` = `value` (the agent's): the merged file has it, or the kit keeps
/// both. A merge without it is the loss. A failure is reported at the row's own line.
#[track_caller]
fn kept(out: &BlobMerge, ns: &str, name: &str, value: &str) {
    match out {
        BlobMerge::Conflict => {}
        BlobMerge::Merged(b) => assert_eq!(
            model(b).text(ns, name),
            Some(value),
            "the merge dropped the agent's {name}"
        ),
        BlobMerge::Unsupported => panic!("the pack merges"),
    }
}

fn props() -> Vec<P> {
    vec![
        P::S("xmp", "Rating", "3".into()),
        P::S("xmp", "Label", "Red".into()),
        P::S("xmpMM", "DocumentID", "xmp.did:0001".into()),
        P::S("crs", "ProcessVersion", "11.0".into()),
        P::S("crs", "Exposure2012", "+0.30".into()),
        P::S("crs", "RawFileName", "IMG_0001.CR3".into()),
        P::Bag("dc", "subject", vec!["alpha".into()]),
    ]
}

/// The app's save: the whole file from its catalog, in its own spelling.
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

fn with(mut v: Vec<P>, name: &str, value: &str) -> Vec<P> {
    let p = v
        .iter_mut()
        .find(|p| matches!(p, P::S(_, n, _) if *n == name))
        .expect("a simple property");
    if let P::S(_, _, val) = p {
        *val = value.to_owned();
    }
    v
}

/// The agent's edit (our write), patched onto `bytes`.
fn agent(bytes: &[u8], ns: &str, name: &str, value: &str) -> Vec<u8> {
    let c = Change::Set {
        ns: ns.into(),
        name: name.into(),
        value: NewValue::Text(value.into()),
    };
    Packet::parse(bytes, &l())
        .unwrap()
        .patch(&[c], &l())
        .unwrap()
}

/// A clash (the person and the agent changed one unit differently) is a whole-file conflict:
/// the agent's value is never held in pack memory alone, where a restart would lose it.
#[test]
fn g3_a_clash_keeps_both_whole_files() {
    let pack = XmpPack::default();
    let save1 = app(&props());
    let ours = agent(&save1, NS_XMP, "Rating", "5");
    let save2 = app(&with(props(), "Rating", "2"));
    assert_eq!(
        pack.merge3_bytes(&save1, &ours, &save2),
        BlobMerge::Conflict,
        "a clash held only in pack memory is lost on a restart"
    );
}

/// Content never elects the base. The pack once saw the app's save s1 (label Red). Later the
/// person relabelled the photo Blue (s2, which the kit took in without asking the pack), and
/// an agent set it back to Red. The app's next save is made on s2. A base chosen by the
/// photo's identity in the save's content is s1: against it the agent's Red reads as no
/// change, and the merge drops it.
#[test]
fn g3_a_base_elected_by_content_never_drops_a_change() {
    let pack = XmpPack::default();
    let s0 = app(&with(props(), "Rating", "1"));
    let o0 = agent(&s0, NS_CRS, "Exposure2012", "+0.50");
    let s1 = app(&props());
    // the first save the kit hands the pack: whatever it answers, it has now seen s1
    let _ = pack.merge3_bytes(&s0, &o0, &s1);
    let s2 = app(&with(props(), "Label", "Blue"));
    let ours = agent(&s2, NS_XMP, "Label", "Red");
    let s3 = app(&with(with(props(), "Label", "Blue"), "Rating", "4"));
    let out = pack.merge3_bytes(&s2, &ours, &s3);
    kept(&out, NS_XMP, "Label", "Red");
}
