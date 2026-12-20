//! The patch writer on any packet that reads: a rating set, a keyword set written and the
//! first property removed. The patch must succeed or refuse for a stated reason; its own
//! read-back check failing, or a result that doesn't read, is a finding.
#![no_main]

use k2_mpc_xmp::model::Model;
use k2_mpc_xmp::xmp::{ArrayKind, Change, Limits, NewValue, Packet, WriteError, NS_DC, NS_XMP};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits::new(1 << 20, 50_000, 64, 5_000, 5_000, 1 << 16);
    let Ok(p) = Packet::parse(data, &limits) else {
        return;
    };
    let mut changes = vec![
        Change::Set {
            ns: NS_XMP.into(),
            name: "Rating".into(),
            value: NewValue::Text("4".into()),
        },
        Change::Set {
            ns: NS_DC.into(),
            name: "subject".into(),
            value: NewValue::Array {
                kind: ArrayKind::Bag,
                items: vec![(None, "fuzz & <keyword>".into())],
            },
        },
    ];
    if let Some(first) = p.props.first() {
        if !(first.ns == NS_XMP && first.name == "Rating")
            && !(first.ns == NS_DC && first.name == "subject")
        {
            changes.push(Change::Remove {
                ns: first.ns.clone(),
                name: first.name.clone(),
            });
        }
    }
    match p.patch(&changes, &limits) {
        Ok(out) => {
            let back = Packet::parse(&out, &limits).expect("a patched packet reads");
            let m = Model::of(&back);
            assert_eq!(m.rating(), Some(4));
            assert_eq!(m.keywords(), vec!["fuzz & <keyword>"]);
        }
        Err(WriteError::NoDescription | WriteError::BadName) => {}
        Err(e) => panic!("the patch failed: {e}"),
    }
});
