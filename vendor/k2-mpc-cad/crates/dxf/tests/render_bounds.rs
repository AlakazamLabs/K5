//! `draw page`'s work on a hatch is bounded: its loops and its source objects by the entries present
//! in the file, its pattern's steps by `HATCH_STEPS_MAX`. Each row counts turns (`draw::turns`),
//! never time. Each row tests rising sizes so unbounded work fails at its own check.

use k2_mpc_base::errors::Value;
use k2_mpc_cad_model::draw::{page, turns};
use k2_mpc_dxf::draw::DxfDrawing;
use k2_mpc_dxf::testgen::{Ent, Spec, Ver};
use k2_mpc_dxf::Limits;

/// The pairs of a hatch of one square loop, 10 on a side, its loop count, its source count and its
/// pattern's one definition line as given.
fn hatch(loops: &str, sources: &str, base_x: &str, offset: &str, dashes: &[&str]) -> Ent {
    let mut p: Vec<(i32, &str)> = vec![
        (100, "AcDbHatch"),
        (10, "0.0"),
        (20, "0.0"),
        (30, "0.0"),
        (210, "0.0"),
        (220, "0.0"),
        (230, "1.0"),
        (2, "P"),
        (70, "0"),
        (71, "0"),
        (91, loops),
        (92, "3"),
        (72, "0"),
        (73, "1"),
        (93, "4"),
    ];
    for (x, y) in [
        ("0.0", "0.0"),
        ("10.0", "0.0"),
        ("10.0", "10.0"),
        ("0.0", "10.0"),
    ] {
        p.push((10, x));
        p.push((20, y));
    }
    p.push((97, sources));
    let n = dashes.len().to_string();
    p.extend([
        (75, "0"),
        (76, "1"),
        (52, "0.0"),
        (41, "1.0"),
        (77, "0"),
        (78, "1"),
    ]);
    p.extend([
        (53, "0.0"),
        (43, base_x),
        (44, "0.0"),
        (45, "0.0"),
        (46, offset),
    ]);
    p.push((79, n.as_str()));
    p.extend(dashes.iter().map(|d| (49, *d)));
    p.push((98, "0"));
    Ent::raw("HATCH", &p)
}

/// The turns `draw page` takes for a drawing of `ent` alone, its hatch's loops, and its pattern's
/// lines (`None`: dense).
fn hatched(row: &str, ent: Ent) -> (u64, usize, Option<usize>) {
    let b = Spec::new(Ver::R2018).model(ent).build();
    let d = DxfDrawing::open(&b.bytes, &Limits::default()).expect("the drawing reads");
    let before = turns();
    let o = page(&d, &["--version", "1", "--space", "model"]).expect("the page");
    let n = turns() - before;
    let Some(Value::List(rows)) = o.data.get("entities") else {
        panic!("{row}: no entities");
    };
    let g = rows[0]
        .get("geom")
        .unwrap_or_else(|| panic!("{row}: {:?}", rows[0]));
    let count = |v: Option<&Value>| match v {
        Some(Value::List(l)) => Some(l.len()),
        _ => None,
    };
    let loops = count(g.get("loops")).unwrap_or(0);
    let lines = count(g.get("pattern").and_then(|p| p.get("lines")));
    println!("{row}: {n} turns, {loops} loops, lines {lines:?}");
    (n, loops, lines)
}

/// draw_hatch_counts_bounded: a hatch reads the loops and the source objects present in the file,
/// and its pattern after them. Plants: `HatchSourcesTrusted`, `HatchLoopsTrusted`.
#[test]
pub fn draw_hatch_counts_bounded() {
    let row = "draw_hatch_counts_bounded";
    // ten rows of the pattern inside, and the row on the square's edge
    let (honest, loops, lines) = hatched(row, hatch("1", "0", "0.0", "1.0", &[]));
    assert_eq!(loops, 1, "{row}: as it is");
    assert!(
        lines.is_some_and(|n| n >= 9),
        "{row}: the pattern: {lines:?}"
    );
    for sources in ["1000000", "9223372036854775807", "99999999999999999999"] {
        let (n, l, p) = hatched(row, hatch("1", sources, "0.0", "1.0", &[]));
        assert!(n <= honest + 2, "{row}: {sources} sources: {n} turns");
        assert_eq!((l, p), (1, lines), "{row}: {sources} sources: the hatch");
    }
    let (n, l, p) = hatched(row, hatch("100000", "0", "0.0", "1.0", &[]));
    assert!(n <= honest + 2, "{row}: 100,000 loops: {n} turns");
    assert_eq!((l, p), (1, lines), "{row}: 100,000 loops: the one there is");
}

/// draw_hatch_steps_bounded: a pattern's steps are bounded, its gaps counted too: a line of gaps
/// alone draws nothing and takes no steps, and a pattern over the bound is `dense`. Plants:
/// `HatchGapsStepped`, `HatchStepsUncounted`.
#[test]
pub fn draw_hatch_steps_bounded() {
    use k2_mpc_cad_model::draw::HATCH_STEPS_MAX;
    let row = "draw_hatch_steps_bounded";
    for (gap, offset) in [("-0.001", "1.0"), ("-1e-300", "1.0"), ("-1.0", "2e-8")] {
        let (n, _, lines) = hatched(row, hatch("1", "0", "0.0", offset, &[gap]));
        assert!(n <= 10, "{row}: gaps of {gap}, {offset} apart: {n} turns");
        assert_eq!(lines, Some(0), "{row}: gaps of {gap}: nothing drawn");
    }
    let mut many = vec!["0.00001"];
    many.resize(5_001, "-0.00001");
    let (n, _, lines) = hatched(row, hatch("1", "0", "0.0", "1.0", &many));
    assert!(
        n <= HATCH_STEPS_MAX as u64 + 20,
        "{row}: one dash among 5,000 gaps: {n} turns"
    );
    assert_eq!(lines, None, "{row}: one dash among 5,000 gaps: dense");
    let (n, _, lines) = hatched(row, hatch("1", "0", "1e16", "1.0", &["0.5", "-0.25"]));
    assert!(
        n <= HATCH_STEPS_MAX as u64 + 20,
        "{row}: dashes lost in the numbers they are added to: {n} turns"
    );
    assert_eq!(lines, None, "{row}: dashes lost: dense");
    let (_, _, lines) = hatched(row, hatch("1", "0", "0.0", "1.0", &["0.5", "-0.5"]));
    assert!(
        lines.is_some_and(|n| n >= 90),
        "{row}: an ordinary dashed pattern gives its lines: {lines:?}"
    );
}
