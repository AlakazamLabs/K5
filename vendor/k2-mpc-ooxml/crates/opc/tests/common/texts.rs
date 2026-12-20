//! The rows for [`strings`]: a name is found wherever a person can put one, however the format
//! cuts it up, and what can't be read is said. Each leg returns `Err` with what failed, so a planted
//! bug can be shown caught by the leg written to catch it.

use std::ops::ControlFlow;

use k2_mpc_opc::strings::{strings, Reading, Unread};
use k2_mpc_opc::{Limits, OpcPackage};

use super::{limits, package, Layout, A, PKG_TYPES, R, S, W};

type Leg = Result<(), String>;

const MAIN: &str = "application/vnd.openxmlformats-officedocument";

/// A package of `parts` (name, content type, content).
fn pkg(parts: &[(&str, &str, &[u8])]) -> Vec<u8> {
    let mut types = format!("<Types xmlns=\"{PKG_TYPES}\">");
    for (n, ct, _) in parts {
        types.push_str(&format!(
            "<Override PartName=\"/{n}\" ContentType=\"{ct}\"/>"
        ));
    }
    types.push_str("</Types>");
    let mut all = vec![("[Content_Types].xml".to_owned(), types.into_bytes())];
    all.extend(parts.iter().map(|(n, _, c)| ((*n).to_owned(), c.to_vec())));
    package(&all, Layout::Plain, 0)
}

/// Every string of the package, and what the reading says of itself.
fn read_with(bytes: &[u8], l: &Limits) -> Result<(Vec<String>, Reading), String> {
    let p = OpcPackage::open(bytes, l).map_err(|e| format!("control: it opens: {e}"))?;
    let mut all = Vec::new();
    let r = strings(&p, l, &mut |s| {
        all.push(s.to_owned());
        ControlFlow::Continue(())
    });
    Ok((all, r))
}

fn read(bytes: &[u8]) -> Result<(Vec<String>, Reading), String> {
    read_with(bytes, &limits())
}

/// Whether a string holds `name` as a word of its own: nothing beside it is a letter or a digit.
fn word(all: &[String], name: &str) -> bool {
    all.iter().any(|s| {
        s.match_indices(name).any(|(i, _)| {
            let before = s[..i].chars().next_back();
            let after = s[i + name.len()..].chars().next();
            ![before, after]
                .iter()
                .flatten()
                .any(|c| c.is_alphanumeric())
        })
    })
}

fn docx(body: &str) -> Vec<u8> {
    let x = format!("<w:document xmlns:w=\"{W}\" xmlns:a=\"{A}\" xmlns:r=\"{R}\" xmlns:mc=\"urn:mc\"><w:body>{body}</w:body></w:document>");
    let ct = format!("{MAIN}.wordprocessingml.document.main+xml");
    pkg(&[("word/document.xml", &ct, x.as_bytes())])
}

fn sheet(xml: &str) -> Vec<u8> {
    let x = format!("<root xmlns=\"{S}\" xmlns:r=\"{R}\">{xml}</root>");
    pkg(&[("xl/part.xml", "application/xml", x.as_bytes())])
}

/// A name cut up by the format is one string; a part of another word never stands alone.
pub fn joined() -> Leg {
    let t = |s: &str| format!("<w:r><w:t xml:space=\"preserve\">{s}</w:t></w:r>");
    let p = |s: &str| format!("<w:p>{s}</w:p>");
    let (an, n, ann, ex) = (t("An"), t("n"), t("Ann"), t("ex"));
    let rows: Vec<(&str, Vec<u8>, bool)> = vec![
        ("two runs", docx(&p(&format!("{an}{n}"))), true),
        (
            "a run in a link",
            docx(&p(&format!("{an}<w:hyperlink r:id=\"rId1\">{n}</w:hyperlink>"))),
            true,
        ),
        (
            "a run in a control, a smart tag and a field's result",
            docx(&p(&format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt><w:smartTag>{}</w:smartTag><w:fldSimple w:instr=\"X\">{}</w:fldSimple>", t("A"), t("n"), t("n")))),
            true,
        ),
        (
            "a bookmark and a spelling mark between",
            docx(&p(&format!("{an}<w:proofErr w:type=\"spellStart\"/><w:bookmarkEnd w:id=\"0\"/>{n}"))),
            true,
        ),
        ("a longer word in two runs", docx(&p(&format!("{ann}{ex}"))), false),
        ("two paragraphs", docx(&format!("{}{}", p(&ann), p(&ex))), true),
        (
            "a tab and a line break between",
            docx(&p(&format!("{}<w:r><w:tab/></w:r>{ann}<w:r><w:br/></w:r>{ex}", t("x")))),
            true,
        ),
        (
            "a picture between",
            docx(&p(&format!("{ann}<w:r><w:drawing><a:x/></w:drawing></w:r>{ex}"))),
            true,
        ),
        (
            "a text box in the line, whose own text is apart",
            docx(&p(&format!("{}<w:r><w:pict><w:txbxContent>{}</w:txbxContent></w:pict></w:r>{}", t("x"), p(&ann), t("y")))),
            true,
        ),
        (
            "an insertion between",
            docx(&p(&format!("{an}<w:ins w:author=\"x\">{}</w:ins>{n}", t("QQ")))),
            true,
        ),
        (
            "a deletion between",
            docx(&p(&format!("{an}<w:del w:author=\"x\"><w:r><w:delText>QQ</w:delText></w:r></w:del>{n}"))),
            true,
        ),
        (
            "a name taken out",
            docx(&p(&format!("{}<w:del w:author=\"x\"><w:r><w:delText>Ann</w:delText></w:r></w:del>{}", t("to "), t(" Lee")))),
            true,
        ),
        (
            "a field's instruction in two pieces",
            docx(&p("<w:r><w:instrText>AUTHOR \"An</w:instrText></w:r><w:r><w:instrText>n\"</w:instrText></w:r>")),
            true,
        ),
        (
            "a slide's paragraph",
            pkg(&[("ppt/slides/slide1.xml", "application/x+xml", format!("<s xmlns:a=\"{A}\"><a:p><a:r><a:t>An</a:t></a:r><a:r><a:t>n</a:t></a:r></a:p></s>").as_bytes())]),
            true,
        ),
        (
            "a cell's rich text",
            sheet("<si><r><t>An</t></r><r><rPr><b/></rPr><t>n</t></r></si>"),
            true,
        ),
        (
            "a reading aid beside it",
            sheet("<si><t>Ann</t><rPh sb=\"0\" eb=\"1\"><t>ex</t></rPh></si>"),
            true,
        ),
        (
            "an old comment",
            sheet("<comments><commentList><comment ref=\"A1\"><text><r><t>An</t></r><r><t>n</t></r></text></comment></commentList></comments>"),
            true,
        ),
        (
            "a comment box of a legacy drawing, its breaks not closed",
            pkg(&[("xl/drawings/v.vml", "application/vnd.openxmlformats-officedocument.vmlDrawing", b"<xml><div style='x'>one<br><font>An</font><b>n</b></div></xml>")]),
            true,
        ),
    ];
    for (what, bytes, want) in &rows {
        let (all, r) = read(bytes)?;
        if word(&all, "Ann") != *want {
            return Err(format!("{what}: found {}, want {want}: {all:?}", !want));
        }
        if !r.unread.is_empty() || r.stopped {
            return Err(format!("{what}: all of it is read: {r:?}"));
        }
    }
    println!("joined: {} rows", rows.len());
    Ok(())
}

/// Every place a person can put a name, one a row.
pub fn places() -> Leg {
    let core = |x: &str| {
        pkg(&[(
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
            format!("<cp:coreProperties xmlns:cp=\"c\" xmlns:dc=\"d\">{x}</cp:coreProperties>")
                .as_bytes(),
        )])
    };
    let rels = |target: &str| {
        pkg(&[("word/_rels/document.xml.rels", super::CT_RELS, format!("<Relationships xmlns=\"{}\"><Relationship Id=\"rId1\" Type=\"t\" TargetMode=\"External\" Target=\"{target}\"/></Relationships>", super::PKG_RELS).as_bytes())])
    };
    let utf16 = |s: &str, from: usize| -> Vec<u8> {
        let mut b = vec![0u8; from];
        b.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
        b
    };
    let printer = "application/vnd.openxmlformats-officedocument.spreadsheetml.printerSettings";
    let rows: Vec<(&str, Vec<u8>)> = vec![
        ("the author", core("<dc:creator>Ann Lee</dc:creator>")),
        ("who saved it last", core("<cp:lastModifiedBy>Ann</cp:lastModifiedBy>")),
        ("title, subject, keywords", core("<dc:title>For Ann</dc:title>")),
        (
            "the company and the manager",
            pkg(&[("docProps/app.xml", "application/x+xml", b"<Properties><Manager>Ann</Manager></Properties>")]),
        ),
        (
            "a custom property and its name",
            pkg(&[("docProps/custom.xml", "application/x+xml", b"<Properties><property name=\"Seen by Ann\"><lpwstr>yes</lpwstr></property></Properties>")]),
        ),
        ("a comment's author", docx("<w:comment w:author=\"Ann\" w:initials=\"A\"/>")),
        (
            "a tracked change's author",
            docx("<w:p><w:ins w:author=\"Ann\"><w:r><w:t>x</w:t></w:r></w:ins></w:p>"),
        ),
        (
            "a paragraph mark's change",
            docx("<w:p><w:pPr><w:rPr><w:ins w:author=\"Ann\"/></w:rPr></w:pPr></w:p>"),
        ),
        (
            "a picture's alternative text",
            docx("<w:p><w:r><w:drawing><a:docPr descr=\"Ann at sea\"/></w:drawing></w:r></w:p>"),
        ),
        ("a sheet's name", sheet("<sheets><sheet name=\"Ann\" sheetId=\"1\"/></sheets>")),
        ("a defined name", sheet("<definedName name=\"Pay_x002E_x\">'Ann'!$A$1</definedName>")),
        ("a formula", sheet("<c r=\"A1\"><f>IF(B1=\"Ann\",1,0)</f><v>0</v></c>")),
        ("a value stored beside its formula", sheet("<c t=\"str\"><f>B1&amp;C1</f><v>Ann</v></c>")),
        ("a list of allowed values", sheet("<dataValidation><formula1>\"Ann,Bob\"</formula1></dataValidation>")),
        ("a prompt", sheet("<dataValidation prompt=\"Ask Ann\"/>")),
        ("a number format", sheet("<numFmt numFmtId=\"164\" formatCode=\"0&quot; Ann&quot;\"/>")),
        ("a table's column", sheet("<tableColumn id=\"1\" name=\"Ann\"/>")),
        ("a page header", sheet("<oddHeader>&amp;L&amp;\"Arial,Bold\"&amp;12Ann&amp;Rpage &amp;P</oddHeader>")),
        ("a page footer, right after its code", sheet("<oddFooter>&amp;CAnn</oddFooter>")),
        ("a page footer, coloured", sheet("<evenFooter>&amp;R&amp;KFF0000Ann</evenFooter>")),
        ("a character written by its number", sheet("<si><t>_x0041_nn</t></si>")),
        ("a link", rels("mailto:Ann@example.com")),
        ("a link's spaces", rels("file:///Letters%20for%20Ann%2fold.docx")),
        (
            "custom XML",
            pkg(&[("customXml/item1.xml", "application/xml", b"<a><who>Ann</who></a>")]),
        ),
        (
            "a drawing's text that isn't a picture",
            pkg(&[("word/media/i.svg", "image/svg+xml", b"<svg><text>An<tspan>n</tspan></text></svg>")]),
        ),
        ("the printer's name", pkg(&[("xl/printerSettings/p.bin", printer, &utf16("Ann's printer", 4))])),
        ("the printer's name, at an odd byte", pkg(&[("xl/printerSettings/p.bin", printer, &utf16("Ann's printer", 3))])),
        (
            "a signature's certificate",
            // a string "Ann" in its envelope, another one's first byte (a `0`) right after it
            pkg(&[("_xmlsignatures/sig1.xml", "application/x+xml", b"<S><X509Certificate>MAUMA0\nFubjA=</X509Certificate></S>")]),
        ),
        ("a part's name", pkg(&[("word/media/Ann.png", "image/png", b"\x89PNG")])),
    ];
    for (what, bytes) in &rows {
        let (all, r) = read(bytes)?;
        if !word(&all, "Ann") {
            return Err(format!("{what}: not found: {all:?}"));
        }
        if !r.unread.is_empty() {
            return Err(format!("{what}: all of it is read: {r:?}"));
        }
    }
    println!("places: {} rows", rows.len());
    Ok(())
}

/// What can't be read is said, each kind as what it is, and pictures apart; a package without any of
/// it says nothing.
pub fn said() -> Leg {
    let x: (&str, &str, &[u8]) = ("word/document.xml", "application/xml", b"<a/>");
    let one = |n, ct, c| pkg(&[x, (n, ct, c)]);
    let rows: Vec<(&str, Vec<u8>, Option<Unread>, bool)> = vec![
        ("nothing", pkg(&[x]), None, false),
        (
            "a font",
            one(
                "word/fonts/f.odttf",
                "application/vnd.openxmlformats-officedocument.obfuscatedFont",
                b"\x01\x02",
            ),
            None,
            false,
        ),
        (
            "macros",
            one(
                "word/vbaProject.bin",
                "application/vnd.ms-office.vbaProject",
                b"\xD0\xCF",
            ),
            Some(Unread::Macros),
            false,
        ),
        (
            "a video",
            one("ppt/media/m.mp4", "video/mp4", b"\x00\x01"),
            Some(Unread::Recording),
            false,
        ),
        (
            "another program's object",
            one(
                "word/embeddings/oleObject1.bin",
                "application/vnd.openxmlformats-officedocument.oleObject",
                b"\xD0\xCF",
            ),
            Some(Unread::Embedded),
            false,
        ),
        (
            "a page pasted whole",
            one("word/afchunk.mht", "message/rfc822", b"MIME"),
            Some(Unread::Embedded),
            false,
        ),
        (
            "broken XML",
            one("customXml/item1.xml", "application/xml", b"<a><b></a>"),
            Some(Unread::Other),
            false,
        ),
        (
            "a picture",
            one("word/media/i.png", "image/png", b"\x89PNG"),
            None,
            true,
        ),
        (
            "a picture by its name alone",
            one("word/media/i.EMF", "application/octet-stream", b"\x01"),
            None,
            true,
        ),
    ];
    for (what, bytes, want, pictures) in &rows {
        let (_, r) = read(bytes)?;
        let got: Vec<Unread> = r.unread.iter().copied().collect();
        if got != want.iter().copied().collect::<Vec<_>>() || r.pictures != *pictures {
            return Err(format!("{what}: said {r:?}"));
        }
    }
    println!("said: {} rows", rows.len());
    Ok(())
}

/// A workbook of `cells`, whose styles show a number: 0 by its digits, 1 as a date, 2 grouped, 3 as a
/// percentage, 4 as text, 5 with zeros before it, 6 with a word, 7 in red, 8 and 9 as dates with a
/// month's name, 10 as a date of digits alone.
fn book(cells: &str) -> Vec<u8> {
    let codes = [
        (164, "#,##0.00"),
        (165, "0000000"),
        // (three letters of a month's in a quoted text are no name's)
        (166, "0&quot; summmer&quot;"),
        (167, "[Red]0.0"),
        (168, "[$-409]dddd, d mmmm yyyy"),
        (169, "yyyy-mm-dd hh:mm"),
    ];
    let mut s = format!("<styleSheet xmlns=\"{S}\"><numFmts>");
    for (id, code) in codes {
        s.push_str(&format!(
            "<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>"
        ));
    }
    // (another list of styles, which no cell names)
    s.push_str("</numFmts><cellStyleXfs><xf numFmtId=\"14\"/></cellStyleXfs><cellXfs>");
    for id in [0, 14, 164, 9, 49, 165, 166, 167, 168, 15, 169] {
        s.push_str(&format!("<xf numFmtId=\"{id}\"/>"));
    }
    s.push_str("</cellXfs></styleSheet>");
    let x =
        format!("<worksheet xmlns=\"{S}\"><sheetData><row>{cells}</row></sheetData></worksheet>");
    let ct = |k: &str| format!("{MAIN}.spreadsheetml.{k}+xml");
    pkg(&[
        ("xl/worksheets/sheet1.xml", &ct("worksheet"), x.as_bytes()),
        ("xl/styles.xml", &ct("styles"), s.as_bytes()),
    ])
}

/// Numbers and dates: digits are found where they are, and a text that may be how a number looks is
/// said to be possibly there, in a workbook that has such cells and in no other. A row: what is in
/// the file, the text, whether it is found, and whether it could hide.
pub fn numbers() -> Leg {
    let n = |style: u32, v: &str| format!("<c s=\"{style}\"><v>{v}</v></c>");
    let text = |t: &str| format!("<c t=\"inlineStr\"><is><t>{t}</t></is></c>");
    let field = |x: &str| {
        let ct = "application/x+xml";
        let x = format!("<s xmlns:a=\"{A}\" xmlns:w=\"{W}\">{x}</s>");
        pkg(&[("part.xml", ct, x.as_bytes())])
    };
    let date = book(&n(9, "45293"));
    let digits = book(&(n(1, "45293") + &n(10, "45293.5")));
    let price = book(&n(2, "1234.5"));
    let plain = book(&(n(0, "5551234567") + "<c><v>7</v></c>" + &n(4, "12")));
    let long = book(&n(0, "1.2345678901234568E+16"));
    let chart = field(
        "<a:numCache><a:formatCode>d-mmm</a:formatCode><a:pt><a:v>45293</a:v></a:pt></a:numCache>",
    );
    let rows: Vec<(&str, &[u8], &str, bool, bool)> = vec![
        ("digits", &plain, "5551234567", true, false),
        ("other digits", &plain, "5559999999", false, false),
        (
            "a date, no cell shows one",
            &plain,
            "2 January 2024",
            false,
            false,
        ),
        (
            "a number with a sign, the same",
            &plain,
            "555-1234",
            false,
            false,
        ),
        ("a month, the same", &plain, "January", false, false),
        ("a year, the same", &plain, "2024", false, false),
        (
            "too long, the same",
            &plain,
            "12345678901234567",
            false,
            false,
        ),
        (
            "a date in a date's cell",
            &date,
            "2 January 2024",
            false,
            true,
        ),
        ("its month", &date, "January", false, true),
        ("its day, in German", &date, "Dienstag", false, true),
        ("its year", &date, "2024", false, true),
        ("a person called as a month", &date, "June", false, true),
        ("the same, dates in digits", &digits, "June", false, false),
        (
            "a date, dates in digits",
            &digits,
            "2 January 2024",
            false,
            true,
        ),
        (
            "a month in another language",
            &date,
            "tammikuu",
            false,
            false,
        ),
        ("a name beside it", &date, "Ann", false, false),
        ("a long number beside it", &date, "5551234567", false, false),
        ("a price", &price, "1,234.50", false, true),
        ("the price as typed", &price, "1234.5", true, true),
        ("a month beside a price", &price, "January", false, false),
        (
            "too long for a cell",
            &long,
            "12345678901234567",
            false,
            true,
        ),
    ];
    let mut count = rows.len();
    let check = |what: &str, bytes: &[u8], text: &str, found: bool, hide: bool| -> Leg {
        let (all, r) = read(bytes)?;
        let got = (word(&all, text), r.could_hide(text));
        match got == (found, hide) {
            true => Ok(()),
            false => Err(format!("{what}: {text:?}: {got:?}: {r:?}: {all:?}")),
        }
    };
    for (what, bytes, text, found, hide) in rows {
        check(what, bytes, text, found, hide)?;
    }
    let more = [
        ("the machine's nearest number", book(&n(0, "1.1000000000000001")), "1.1", true, false),
        ("a number by its power", book(&n(0, "1.23456789E+8")), "123456789", true, false),
        ("a percentage", book(&n(3, "0.12")), "12 %", false, true),
        ("a zero before it", book(&n(5, "123456")), "0123456", false, true),
        ("a word in the format", book(&n(6, "30")), "30 summmer", false, true),
        ("a word in the format is no date", book(&n(6, "30")), "January", false, false),
        ("a colour is no date", book(&n(7, "1.25")), "Monday", false, false),
        ("a day's name in a format of its own", book(&n(8, "45293")), "Tuesday", false, true),
        ("a style the workbook doesn't have", book(&n(99, "5")), "5 kg", false, true),
        ("a date typed as text", book(&text("2 January 2024")), "2 January 2024", true, false),
        ("a chart's dates", chart, "January", false, true),
        (
            "a slide's date field",
            field("<a:p><a:fld type=\"datetime4\"><a:t>2 January 2024</a:t></a:fld></a:p>"),
            "2 January 2024",
            true,
            false,
        ),
        (
            "a document's date field",
            field("<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText>DATE</w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>2 January</w:t></w:r><w:r><w:t xml:space=\"preserve\"> 2024</w:t></w:r></w:p>"),
            "2 January 2024",
            true,
            false,
        ),
    ];
    count += more.len();
    for (what, bytes, text, found, hide) in &more {
        check(what, bytes, text, *found, *hide)?;
    }
    println!("numbers: {count} rows");
    Ok(())
}

/// A package in a package is read the same way, a few deep and within the limits; past them it is
/// said. The copy a legacy drawing carries of itself is one.
pub fn inside() -> Leg {
    let ct = "application/vnd.openxmlformats-officedocument.package";
    let mut b = sheet("<si><r><t>An</t></r><r><t>n</t></r></si>");
    for deep in 1..=4 {
        b = pkg(&[("word/embeddings/b.xlsx", ct, &b)]);
        let (all, r) = read(&b)?;
        let (found, said) = (word(&all, "Ann"), r.unread.contains(&Unread::Embedded));
        if (found, said) != (deep <= 3, deep > 3) {
            return Err(format!("{deep} deep: found {found}, said {r:?}"));
        }
    }
    // two inside that are within the limit each and over it together
    let big = pkg(&[(
        "a.xml",
        "application/xml",
        format!("<a>{}</a>", "x ".repeat(40_000)).as_bytes(),
    )]);
    let two = pkg(&[("e/1.xlsx", ct, &big), ("e/2.xlsx", ct, &big)]);
    let l = Limits {
        max_total: 100_000,
        ..limits()
    };
    let (_, r) = read_with(&two, &l)?;
    if !r.unread.contains(&Unread::Embedded) {
        return Err(format!("over the limit together: said {r:?}"));
    }
    if !read(&two)?.1.unread.is_empty() {
        return Err("control: both are read under the usual limits".into());
    }
    // in an attribute, packed
    let copy = base64(&docx("<w:p><w:r><w:t>Ann</w:t></w:r></w:p>"));
    let drawing = docx(&format!(
        "<w:p><w:r><w:pict><w:shape w:gfxdata=\"{copy}\"/></w:pict></w:r></w:p>"
    ));
    let (all, r) = read(&drawing)?;
    if !word(&all, "Ann") || !r.unread.is_empty() {
        return Err(format!("a drawing's own copy: {r:?}"));
    }
    println!("inside: read 3 deep, said past it and past the limits");
    Ok(())
}

/// The reading ends where the caller has enough.
pub fn stops() -> Leg {
    let b = docx("<w:p><w:r><w:t>one</w:t></w:r></w:p><w:p><w:r><w:t>two</w:t></w:r></w:p>");
    let l = limits();
    let p = OpcPackage::open(&b, &l).map_err(|e| e.to_string())?;
    let mut all = Vec::new();
    let r = strings(&p, &l, &mut |s| {
        all.push(s.to_owned());
        match s {
            "one" => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        }
    });
    match r.stopped && all.last().is_some_and(|s| s == "one") {
        true => Ok(()),
        false => Err(format!("it went on: {r:?}: {all:?}")),
    }
}

fn base64(b: &[u8]) -> String {
    const D: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = c.iter().fold(0u32, |n, x| (n << 8) | u32::from(*x)) << (8 * (3 - c.len()));
        for k in 0..4 {
            match k <= c.len() {
                true => s.push(D[(n >> (18 - 6 * k)) as usize & 63] as char),
                false => s.push('='),
            }
        }
    }
    s
}
