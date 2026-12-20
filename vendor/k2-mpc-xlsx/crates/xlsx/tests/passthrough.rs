//! Byte-exact pass-through: an untouched workbook goes through the shared package layer and
//! comes back as the same bytes, stored or deflated, whatever it holds; and what the model
//! points at (row and cell byte ranges) is the part's own text.

mod support;

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::model::Value;
use k2_mpc_xlsx::{passthrough, read, Workbook, XlsxLimits};
use support::*;

fn books() -> Vec<(&'static str, Book)> {
    let mut full = Book::new(vec![
        SheetSpec::new(
            "Data",
            3,
            &[
                row(1, &[inline("A1", "Item"), inline("B1", "Qty"), sst("C1", 0)]),
                row(2, &[inline("A2", "x"), num("B2", "3"), fcell("C2", "B2*2", "6")]),
                "<row r=\"3\"><c r=\"C3\"><f t=\"shared\" ref=\"C3:C4\" si=\"0\">B3*2</f><v>0</v></c></row><row r=\"4\"><c r=\"C4\"><f t=\"shared\" si=\"0\"/><v>0</v></c></row>".into(),
            ]
            .concat(),
        ),
        SheetSpec::chart("Chart", 9),
        SheetSpec::new("Empty", 4, ""),
    ])
    .with_sst(&["shared"]);
    full.sheets[0].before =
        "<dimension ref=\"A1:C4\"/><cols><col min=\"1\" max=\"2\" width=\"12\"/></cols>".into();
    full.sheets[0].after = "<mergeCells count=\"1\"><mergeCell ref=\"E1:F2\"/></mergeCells>".into();
    full.sheets[0].tables = vec![table_xml(1, "T", "A1:B2", &["Item", "Qty"])];
    full.names = vec!["<definedName name=\"Q\">Data!$B$2</definedName>".into()];
    full.date1904 = true;
    vec![
        ("empty sheet", Book::one("")),
        ("one value", Book::one(&row(1, &[num("A1", "1")]))),
        ("full", full),
    ]
}

#[test]
fn an_untouched_workbook_writes_back_byte_for_byte() {
    let l = XlsxLimits::default();
    let mut n = 0;
    for (name, mut b) in books() {
        for deflate in [false, true] {
            b.deflate = deflate;
            let bytes = b.bytes();
            let back = passthrough(&bytes, &l).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(back == bytes, "{name} (deflate {deflate}): not byte-exact");
            assert_eq!(read(&back).unwrap(), read(&bytes).unwrap());
            n += 1;
        }
    }
    println!("passthrough: {n} generated workbooks byte-exact");
}

/// What a person sees in `wb`, a line each: per sheet its name, its cells (a formula as `=F ->
/// its result`), its merged ranges; then the tables, the names and the date system.
fn shown(wb: &Workbook) -> Vec<String> {
    let mut out = Vec::new();
    for s in &wb.sheets {
        out.push(format!("[{}]", s.name));
        for r in &s.rows {
            for c in &r.cells {
                let at = CellRef {
                    row: r.index,
                    col: c.col,
                };
                let v = match &c.value {
                    Value::Number(n) => n.clone(),
                    Value::Text { text, .. } => format!("{text:?}"),
                    v => format!("{v:?}"),
                };
                out.push(match &c.formula {
                    Some(f) => format!("{at} ={} -> {v}", f.text),
                    None => format!("{at} {v}"),
                });
            }
        }
        out.extend(s.merges.iter().map(|m| format!("merged {m}")));
    }
    out.extend(wb.tables.iter().map(|t| {
        let on = &wb.sheets[t.sheet].name;
        format!("table {} on {on} {}", t.display_name, t.area)
    }));
    out.extend(
        wb.names
            .iter()
            .map(|n| format!("name {} {}", n.name, n.text)),
    );
    if wb.date1904 {
        out.push("dates from 1904".to_owned());
    }
    out
}

/// What each generated workbook holds, written by hand from [`books`].
fn holds(name: &str) -> &'static [&'static str] {
    match name {
        "empty sheet" => &["[Sheet1]"],
        "one value" => &["[Sheet1]", "A1 1"],
        "full" => &[
            "[Data]",
            "A1 \"Item\"",
            "B1 \"Qty\"",
            "C1 \"shared\"",
            "A2 \"x\"",
            "B2 3",
            "C2 =B2*2 -> 6",
            "C3 =B3*2 -> 0",
            "C4 =B4*2 -> 0",
            "merged E1:F2",
            "[Empty]",
            "table T on Data A1:B2",
            "name Q Data!$B$2",
            "dates from 1904",
        ],
        _ => panic!("{name}: say here what it holds"),
    }
}

/// Writes our generated workbooks to files, opens each from the disk again and checks what it
/// holds against [`holds`]. With `XLSX_FIXTURES_OUT` the files stay there, for the shared external
/// checkers (a build node runs `../k2-mpc-ooxml/checkers/run.sh` on the folder; README); else
/// they go to a folder of their own, removed after. A chart sheet is left out: the generator
/// writes it without the drawing a real one has.
#[test]
fn generated_workbooks_for_the_external_checkers() {
    let keep = std::env::var_os("XLSX_FIXTURES_OUT").map(std::path::PathBuf::from);
    let dir = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("k2xlsx-generated-{}", std::process::id()))
    });
    std::fs::create_dir_all(&dir).expect("the folder the workbooks are written to");
    let mut n = 0;
    for (name, mut b) in books() {
        b.sheets.retain(|s| s.kind == Kind::Work);
        for deflate in [false, true] {
            b.deflate = deflate;
            let how = if deflate { "deflated" } else { "stored" };
            let file = dir.join(format!("{}-{how}.xlsx", name.replace(' ', "-")));
            std::fs::write(&file, b.bytes()).unwrap();
            let wb = read(&std::fs::read(&file).unwrap())
                .unwrap_or_else(|e| panic!("{}: doesn't open again: {e}", file.display()));
            assert_eq!(shown(&wb), holds(name), "{name}, {how}: what it holds");
            n += 1;
        }
    }
    if keep.is_none() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert_eq!(n, 6, "every generated workbook, stored and deflated");
    println!("passthrough: {n} generated workbooks written, opened again and as they should be");
}

#[test]
fn row_and_cell_ranges_are_the_parts_own_text() {
    let (_, b) = books().pop().unwrap();
    let bytes = b.bytes();
    let wb = read(&bytes).unwrap();
    let pkg = OpcPackage::open(&bytes, &XlsxLimits::default().package).unwrap();
    for s in &wb.sheets {
        let key = s.part.to_ascii_lowercase();
        let text = std::str::from_utf8(pkg.content(&key).unwrap()).unwrap();
        for r in &s.rows {
            let t = &text[r.range.clone()];
            assert!(t.starts_with("<row") && t.ends_with("</row>"), "{t}");
            for c in &r.cells {
                assert!(text[c.range.clone()].starts_with("<c "));
                assert!(r.range.start <= c.range.start && c.range.end <= r.range.end);
            }
        }
    }
}
