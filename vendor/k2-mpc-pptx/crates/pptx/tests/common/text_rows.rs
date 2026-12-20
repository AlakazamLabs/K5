//! The legs for the pack's reading of a whole deck (`BlobPack::holds_text`), shared by
//! `tests/holds_text.rs` and the mutants. Where each text can stand in a file is the package
//! layer's own rows (`k2_mpc_opc::strings`); these show what the pack answers.

use k2_mpc_base::session::{BlobPack, TextRead};
use k2_mpc_base::store::{Spelling, TextQuery};
use k2_mpc_pptx::testgen::{self, DeckSpec, Slide};
use k2_mpc_pptx::PptxPack;

use super::deflated;

type Parts = Vec<(String, Vec<u8>)>;

const SAME: Option<Spelling> = Some(Spelling::Same);
const DATE: &str = "2 January 2024";

fn parts(title: &str, notes: Option<&str>) -> Parts {
    let mut s = Slide::titled(256, title, "Text");
    s.notes = notes.map(str::to_owned);
    testgen::parts(&DeckSpec::new(vec![s]))
}

/// The deck with its slide's XML changed: `from` is there once, and `to` in its place.
fn slide(title: &str, from: &str, to: &str) -> Result<Parts, String> {
    let mut all = parts(title, None);
    let of_slide = |n: &str| n.starts_with("ppt/slides/slide");
    let part = all.iter_mut().find(|(n, _)| of_slide(n));
    let (_, xml) = part.ok_or("control: a slide")?;
    let was = String::from_utf8(xml.clone()).map_err(|e| e.to_string())?;
    if was.matches(from).count() != 1 {
        return Err(format!("control: {from:?} once in {was}"));
    }
    *xml = was.replace(from, to).into_bytes();
    Ok(all)
}

fn and(mut p: Parts, name: &str, content: &[u8]) -> Parts {
    p.push((name.to_owned(), content.to_vec()));
    p
}

/// A workbook with one cell that shows a date, as a chart in a deck carries one.
fn workbook() -> Vec<u8> {
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let file = |n: &str, x: String| (n.to_owned(), x.into_bytes());
    deflated(&[
        file("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"xml\" ContentType=\"application/xml\"/></Types>".into()),
        file("xl/worksheets/sheet1.xml", format!("<worksheet xmlns=\"{ns}\"><sheetData><row><c r=\"A1\" s=\"1\"><v>45293</v></c></row></sheetData></worksheet>")),
        file("xl/styles.xml", format!("<styleSheet xmlns=\"{ns}\"><cellXfs><xf numFmtId=\"0\"/><xf numFmtId=\"15\"/></cellXfs></styleSheet>")),
    ])
}

/// What the pack says of a text, a row each.
pub fn answers() -> Result<(), String> {
    let two = slide(
        "Plan",
        "<a:t>Plan</a:t></a:r>",
        "<a:t>An</a:t></a:r><a:r><a:t>n</a:t></a:r>",
    )?;
    let field = format!(
        "<a:t>Plan</a:t></a:r><a:fld id=\"{{1}}\" type=\"datetime4\"><a:t>{DATE}</a:t></a:fld>"
    );
    let dated = slide("Plan", "<a:t>Plan</a:t></a:r>", &field)?;
    let plain = || parts("Plan", None);
    let hidden = TextRead::AllButNumbers {
        found: None,
        pictures: false,
    };
    let rows: Vec<(&str, Parts, &str, TextRead)> = vec![
        (
            "a title",
            parts("For Ann Lee", None),
            "Ann",
            TextRead::All(SAME),
        ),
        ("a name cut in two", two, "Ann", TextRead::All(SAME)),
        (
            "a longer word",
            parts("Annex", None),
            "Ann",
            TextRead::All(None),
        ),
        (
            "the notes",
            parts("Plan", Some("Ask Ann")),
            "Ann",
            TextRead::All(SAME),
        ),
        (
            "in capitals",
            parts("ANN", None),
            "Ann",
            TextRead::All(Some(Spelling::Different)),
        ),
        (
            "who changed it last",
            and(
                plain(),
                "docProps/who.xml",
                b"<p xmlns:c=\"c\"><c:lastModifiedBy>Ann</c:lastModifiedBy></p>",
            ),
            "Ann",
            TextRead::All(SAME),
        ),
        ("a date's field", dated, DATE, TextRead::All(SAME)),
        ("a date, nowhere", plain(), DATE, TextRead::All(None)),
        (
            "a date in a chart's workbook",
            and(plain(), "ppt/embeddings/book1.xlsx", &workbook()),
            DATE,
            hidden,
        ),
        (
            "a picture",
            and(plain(), "ppt/media/extra.png", b"\x89PNG"),
            "Ann",
            TextRead::AllButPictures(None),
        ),
        (
            "a video",
            and(plain(), "ppt/media/extra.mp4", b"\x00\x01"),
            "Ann",
            TextRead::NotSearched,
        ),
        (
            "macros",
            and(plain(), "ppt/vbaProject.bin", b"\xD0\xCF"),
            "Ann",
            TextRead::NotSearched,
        ),
    ];
    for (what, p, text, want) in &rows {
        let bytes = deflated(p);
        let q = TextQuery::new(text).expect("long enough");
        let got = PptxPack::default().holds_text(&mut &bytes[..], bytes.len() as u64, &q);
        if got != *want {
            return Err(format!("{what}: {got:?}, want {want:?}"));
        }
    }
    println!("holds_text: {} rows", rows.len());
    Ok(())
}
