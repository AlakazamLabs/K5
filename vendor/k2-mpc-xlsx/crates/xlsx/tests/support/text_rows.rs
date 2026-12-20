//! The legs for the pack's reading of a whole workbook ([`BlobPack::holds_text`]), shared by
//! `tests/holds_text.rs` and the mutants. Where each text can stand in a file is the package
//! layer's own rows (`k2_mpc_opc::strings`); these show what the pack answers.

use k2_mpc_base::session::{BlobPack, TextRead};
use k2_mpc_base::store::{Spelling, TextQuery};
use k2_mpc_xlsx::XlsxPack;

use super::{inline, num, row, sst, Book, SheetSpec, MAIN};

type Leg = Result<(), String>;

const SAME: Option<Spelling> = Some(Spelling::Same);
/// What somebody typed in a cell, which the file keeps as a number.
pub const DATE: &str = "2 January 2024";

/// A workbook with `cells` in its first row, whose style 1 shows a date.
pub fn dated(cells: &[String]) -> Book {
    let mut b = Book::one(&row(1, cells));
    let xml = format!("<styleSheet xmlns=\"{MAIN}\"><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"15\"/></cellXfs></styleSheet>");
    b.styles_xml = Some(xml);
    b
}

/// A cell that holds the 2nd of January 2024.
pub fn date(r: &str) -> String {
    format!("<c r=\"{r}\" s=\"1\"><v>45293</v></c>")
}

fn with(mut b: Book, name: &str, ct: &str, content: &[u8]) -> Book {
    b.extra
        .push((name.into(), Some(ct.into()), content.to_vec()));
    b
}

pub fn says(bytes: &[u8], text: &str) -> TextRead {
    let q = TextQuery::new(text).expect("long enough");
    XlsxPack.holds_text(&mut &bytes[..], bytes.len() as u64, &q)
}

/// What the pack says of a text, a row each.
pub fn answers() -> Leg {
    let cell = |t: &str| Book::one(&row(1, &[inline("A1", t)]));
    let mut cut = Book::one(&row(1, &[sst("A1", 0)]));
    cut.sst = Some(vec!["<si><r><t>An</t></r><r><t>n</t></r></si>".into()]);
    let named = Book::new(vec![SheetSpec::new("Ann", 1, "")]);
    let core = "application/vnd.openxmlformats-package.core-properties+xml";
    let by = b"<c:coreProperties xmlns:c=\"c\" xmlns:d=\"d\"><d:creator>Ann Lee</d:creator></c:coreProperties>";
    let vba = "application/vnd.ms-office.vbaProject";
    let digits = Book::one(&row(1, &[num("A1", "5551234567")]));
    let hidden = TextRead::AllButNumbers {
        found: None,
        pictures: false,
    };
    let rows: Vec<(&str, Vec<u8>, &str, TextRead)> = vec![
        (
            "a cell",
            cell("For Ann Lee").bytes(),
            "Ann",
            TextRead::All(SAME),
        ),
        ("a name cut in two", cut.bytes(), "Ann", TextRead::All(SAME)),
        ("a sheet's name", named.bytes(), "Ann", TextRead::All(SAME)),
        (
            "the author",
            with(cell("x"), "docProps/core.xml", core, by).bytes(),
            "Ann",
            TextRead::All(SAME),
        ),
        (
            "a longer word",
            cell("Annex").bytes(),
            "Ann",
            TextRead::All(None),
        ),
        (
            "in capitals",
            cell("ANN").bytes(),
            "Ann",
            TextRead::All(Some(Spelling::Different)),
        ),
        ("digits", digits.bytes(), "5551234567", TextRead::All(SAME)),
        (
            "other digits",
            digits.bytes(),
            "5559999999",
            TextRead::All(None),
        ),
        (
            "a date, no cell shows one",
            digits.bytes(),
            DATE,
            TextRead::All(None),
        ),
        (
            "a date in a cell",
            dated(&[date("A1")]).bytes(),
            DATE,
            hidden,
        ),
        (
            "a name beside a date",
            dated(&[date("A1")]).bytes(),
            "Ann Lee",
            TextRead::All(None),
        ),
        (
            "a date typed as text",
            dated(&[date("A1"), inline("B1", DATE)]).bytes(),
            DATE,
            TextRead::All(SAME),
        ),
        (
            "macros",
            with(cell("x"), "xl/vbaProject.bin", vba, b"\xD0\xCF").bytes(),
            "Ann",
            TextRead::NotSearched,
        ),
        (
            "a name beside macros",
            with(cell("Ann"), "xl/vbaProject.bin", vba, b"\xD0\xCF").bytes(),
            "Ann",
            TextRead::All(SAME),
        ),
        (
            "a picture",
            with(cell("x"), "xl/media/i.png", "image/png", b"\x89PNG").bytes(),
            "Ann",
            TextRead::AllButPictures(None),
        ),
        (
            "no workbook",
            b"plain text with Ann".to_vec(),
            "Ann",
            TextRead::NotSearched,
        ),
    ];
    for (what, bytes, text, want) in &rows {
        let got = says(bytes, text);
        if got != *want {
            return Err(format!("{what}: {got:?}, want {want:?}"));
        }
    }
    println!("holds_text: {} rows", rows.len());
    Ok(())
}
