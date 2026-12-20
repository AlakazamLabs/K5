//! The structure index byte for byte: what a draft is stored as, sent as, read as and compared
//! as, held in a golden file (`crates/base/tests/golden/index_row.txt`, one `name value` a line)
//! written before a draft's attributes were stored any other way than as a map. However the kit
//! holds attributes in memory, these don't move: the stored row is keyed by the file's bytes and
//! read by other versions of the kit.

use super::draft::{DraftNode, IndexDraft, IndexOutcome, Shape};
use super::read::{diff, Walk};
use super::row::{
    build_row, dec_struct_row, enc_keys_row, enc_struct_row, view_of, ReadyRow, StructRow,
};
use super::{mint_keys, Digest, IndexLimits, IndexView, NodeRect};
use crate::errors::Value;

const GOLDEN: &str = include_str!("../../tests/golden/index_row.txt");

fn limits() -> IndexLimits {
    IndexLimits::new(1_000, 64, 1 << 20, 1 << 16)
}

/// Nodes with no attribute, few and many (set out of order), a name set twice, values that are
/// empty, long, outside ASCII or hold separators, weak IDs, flags, and a node with no native ID.
fn draft(second: bool) -> IndexDraft {
    let mut d = IndexDraft::new("gold-1");
    d.attrs.insert("units".into(), "mm".into());
    d.attrs.insert("format".into(), "gold".into());
    let mut root = DraftNode::new("drawing", "root", Digest::of(b"root"));
    root.key = Some("@doc:gold".into());
    d.nodes.push(root);

    let mut few = DraftNode::new("line", "LINE", Digest::of(b"few"));
    few.key = Some("@h:1A".into());
    few.parent = Some(0);
    few.content = Some(Digest::of(b"few content"));
    few.bounds = Some(NodeRect {
        left: -5,
        top: 1,
        right: 2,
        bottom: 3,
    });
    few.attrs.insert("layer".into(), "Wände / étage".into());
    few.attrs.insert("geom".into(), "00ff".into());
    few.attrs.insert("layer".into(), "壁 · 二階".into());
    few.attrs.insert("empty".into(), String::new());
    few.weak.insert("rec".into(), "beef".into());
    few.weak.insert("rec".into(), "cafe".into());
    d.nodes.push(few);

    let mut many = DraftNode::new("insert", "Tür", Digest::of(b"many"));
    many.parent = Some(0);
    many.text = Some("two\nlines".into());
    for k in [17, 3, 29, 0, 11, 23, 5, 8, 2, 26, 14, 20, 1, 9, 30, 6, 12] {
        many.attrs
            .insert(format!("f{k}"), format!("v{k}={}\0\n\"", "x".repeat(k)));
    }
    for k in [3, 29, 0] {
        many.attrs.insert(format!("f{k}"), format!("again {k}"));
    }
    many.attrs.insert("a".into(), "long ".repeat(800));
    many.attrs.insert("f1_x".into(), "after f1".into());
    many.attrs.insert("f1.x".into(), "before f1_x".into());
    many.flags.insert("text_truncated".into());
    many.flags.insert("no_box".into());
    many.weak.insert("b".into(), "2".into());
    many.weak.insert("a".into(), "1".into());
    d.nodes.push(many);

    if second {
        let n = &mut d.nodes[1];
        n.attrs.insert("geom".into(), "00fe".into());
        n.attrs.insert("color".into(), "7".into());
        n.record = Digest::of(b"few, edited");
        let mut more = DraftNode::new("line", "LINE", Digest::of(b"more"));
        more.key = Some("@h:1B".into());
        more.parent = Some(0);
        d.nodes.push(more);
    }
    d
}

/// A draft whose attribute names are outside ASCII: `IndexDraft::shape` refuses it, so no pack's
/// index holds one. The encoder orders names by their bytes all the same.
fn other_names() -> IndexDraft {
    let mut d = IndexDraft::new("gold-1");
    let mut n = DraftNode::new("line", "LINE", Digest::of(b"names"));
    for k in [
        "é",
        "z",
        "壁",
        "e",
        "É",
        "ab",
        "a",
        "a\u{0}",
        "\u{10348}",
        "\u{ffff}",
    ] {
        n.attrs.insert(k.into(), format!("<{k}>"));
        n.weak.insert(k.into(), k.into());
    }
    d.nodes.push(n);
    d
}

fn row_of(d: &IndexDraft, shape: &Shape) -> ReadyRow {
    build_row(d.clone(), shape, &[7; 32])
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The row of `d` as stored and read back, its index, and the keys minted for it.
fn stored(d: &IndexDraft, version: u64) -> (Vec<u8>, Vec<u8>, IndexView) {
    let shape = d.shape(&limits()).expect("a draft the kit takes");
    let row = row_of(d, &shape);
    let keys = mint_keys(version, &row, None, "gold", 1);
    let bytes = enc_struct_row(&StructRow::Ready(row));
    let Ok(StructRow::Ready(back)) = dec_struct_row(&bytes) else {
        panic!("the row reads back");
    };
    assert_eq!(
        enc_struct_row(&StructRow::Ready(back.clone())),
        bytes,
        "the row read and written again is the same bytes"
    );
    let view = view_of(version, back, &keys).expect("the row joins its keys");
    (bytes, enc_keys_row(&keys), view)
}

fn found() -> Vec<(&'static str, String)> {
    let (one, two) = (draft(false), draft(true));
    let (row1, keys1, view1) = stored(&one, 1);
    let (row2, _, view2) = stored(&two, 2);
    let wire = IndexOutcome::Draft(one).to_wire(&limits()).expect("sent");
    let back = match IndexOutcome::from_wire(&wire, &limits()).expect("taken off the wire") {
        IndexOutcome::Draft(d) => d,
        IndexOutcome::Refused(r) => panic!("refused: {r}"),
    };
    assert_eq!(
        stored(&back, 1).0,
        row1,
        "a worker's draft is stored as the same bytes"
    );
    let addrs: Vec<String> = ["#1", "#2", "#3"].map(str::to_owned).to_vec();
    let read = Walk::new(&view1).nodes(&addrs, 0).expect("the nodes read");
    let changes: Vec<Value> = diff(&view1, &view2).iter().map(|c| c.to_value()).collect();
    let names = other_names();
    assert!(names.shape(&limits()).is_err(), "a name outside ASCII");
    let shape = Shape {
        depth: vec![0],
        order: vec![0],
        tree_visible: vec![true],
    };
    vec![
        ("row_1", hex(&row1)),
        ("row_2", hex(&row2)),
        ("keys_1", hex(&keys1)),
        ("wire_1", hex(&wire)),
        (
            "row_other_names",
            hex(&enc_struct_row(&StructRow::Ready(row_of(&names, &shape)))),
        ),
        ("nodes_1", read.to_json(&addrs)),
        ("diff_1_2", Value::List(changes).to_json()),
    ]
}

/// index_bytes_are_the_golden: the stored row, the minted keys, a worker's result, the nodes as
/// read (hashes included) and the diff of two versions are the golden file's, byte for byte.
#[test]
fn index_bytes_are_the_golden() {
    let found = found();
    let want: Vec<(&str, &str)> = GOLDEN.lines().filter_map(|l| l.split_once(' ')).collect();
    let got: Vec<(&str, &str)> = found.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let off: Vec<&str> = got
        .iter()
        .enumerate()
        .filter(|(i, g)| want.get(*i) != Some(g))
        .map(|(_, g)| g.0)
        .collect();
    if !off.is_empty() {
        for (n, v) in &got {
            println!("GOLDEN {n} {v}");
        }
    }
    assert!(
        off.is_empty() && want.len() == got.len(),
        "index_bytes_are_the_golden: {off:?} differ from the golden file ({} of {} lines)",
        want.len(),
        got.len()
    );
}
