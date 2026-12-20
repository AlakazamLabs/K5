//! Generated sidecars: our own, written from the RDF/XML forms XMP uses, in every combination
//! of form (attributes or elements, one description or several, wrapper or none, padding,
//! line endings, byte-order mark, comments, indentation). They are the default fixtures: no
//! third-party file is committed.
#![allow(dead_code)]

pub mod kit;
pub mod rows;

/// Namespaces the generator declares: (prefix, URI).
pub const NS: &[(&str, &str)] = &[
    ("xmp", "http://ns.adobe.com/xap/1.0/"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("crs", "http://ns.adobe.com/camera-raw-settings/1.0/"),
    ("lr", "http://ns.adobe.com/lightroom/1.0/"),
    ("xmpMM", "http://ns.adobe.com/xap/1.0/mm/"),
    ("stEvt", "http://ns.adobe.com/xap/1.0/sType/ResourceEvent#"),
    ("ex", "http://example.com/ns/unknown/1.0/"),
];

pub fn uri(prefix: &str) -> &'static str {
    NS.iter()
        .find(|(p, _)| *p == prefix)
        .map(|(_, u)| *u)
        .expect("a generator prefix")
}

/// One generated property.
#[derive(Debug, Clone)]
pub enum P {
    /// A simple value (an attribute, or an element with `Opts::elem`).
    S(&'static str, &'static str, String),
    Bag(&'static str, &'static str, Vec<String>),
    Seq(&'static str, &'static str, Vec<String>),
    /// A language alternative: (lang, text).
    Alt(&'static str, &'static str, Vec<(String, String)>),
    /// An element written as given (structs, URIs): `<prefix:name` + this.
    Raw(&'static str, &'static str, String),
}

impl P {
    fn prefix(&self) -> &'static str {
        match self {
            P::S(p, ..) | P::Bag(p, ..) | P::Seq(p, ..) | P::Alt(p, ..) | P::Raw(p, ..) => p,
        }
    }
}

/// How a sidecar is spelled.
#[derive(Debug, Clone, Copy, Default)]
pub struct Opts {
    /// Simple properties as elements, not attributes.
    pub elem: bool,
    /// One `rdf:Description` per namespace.
    pub split: bool,
    /// The `<?xpacket?>` wrapper, with padding.
    pub xpacket: bool,
    /// The `x:xmpmeta` wrapper (else `rdf:RDF` is the root).
    pub meta: bool,
    pub crlf: bool,
    pub bom: bool,
    /// A comment before every property element.
    pub comments: bool,
    /// Indent with tabs (else one space a level).
    pub tabs: bool,
}

impl Opts {
    /// Every combination of the eight switches.
    pub fn all() -> Vec<Opts> {
        (0u32..256)
            .map(|b| Opts {
                elem: b & 1 != 0,
                split: b & 2 != 0,
                xpacket: b & 4 != 0,
                meta: b & 8 != 0,
                crlf: b & 16 != 0,
                bom: b & 32 != 0,
                comments: b & 64 != 0,
                tabs: b & 128 != 0,
            })
            .collect()
    }
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The rich default set: every value form, keywords, captions in two languages, develop
/// settings, history, an unknown namespace.
pub fn rich() -> Vec<P> {
    vec![
        P::S("xmp", "Rating", "3".into()),
        P::S("xmp", "Label", "Red".into()),
        P::S("xmp", "CreatorTool", "test generator".into()),
        P::S("xmp", "MetadataDate", "2020-01-02T03:04:05Z".into()),
        P::S("xmpMM", "DocumentID", "xmp.did:0001".into()),
        P::S("xmpMM", "InstanceID", "xmp.iid:0001".into()),
        P::S("crs", "ProcessVersion", "11.0".into()),
        P::S("crs", "Exposure2012", "+0.30".into()),
        P::S("crs", "Contrast2012", "-12".into()),
        P::S("crs", "WhiteBalance", "As Shot".into()),
        P::S("crs", "Temperature", "5200".into()),
        P::S("crs", "Tint", "+4".into()),
        P::S("crs", "HasCrop", "False".into()),
        P::S("crs", "RawFileName", "IMG_0001.CR3".into()),
        P::S("crs", "Sharpness", "40".into()),
        P::S("ex", "Plain", "fish & chips <hot>".into()),
        P::Bag(
            "dc",
            "subject",
            vec!["alpha".into(), "beta".into(), "a & b".into()],
        ),
        P::Bag(
            "lr",
            "hierarchicalSubject",
            vec!["places|alpha".into(), "beta".into()],
        ),
        P::Alt("dc", "title", vec![("x-default".into(), "A title".into())]),
        P::Alt(
            "dc",
            "description",
            vec![
                ("x-default".into(), "A caption".into()),
                ("de".into(), "Eine Beschreibung".into()),
            ],
        ),
        P::Seq(
            "crs",
            "ToneCurvePV2012",
            vec!["0, 0".into(), "128, 140".into(), "255, 255".into()],
        ),
        P::Raw(
            "xmpMM",
            "History",
            "><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><stEvt:action>saved</stEvt:action>\
             <stEvt:when>2020-01-02T03:04:05Z</stEvt:when></rdf:li></rdf:Seq></xmpMM:History>"
                .into(),
        ),
        P::Raw(
            "ex",
            "Struct",
            " rdf:parseType=\"Resource\"><ex:a>1</ex:a><ex:b>two</ex:b></ex:Struct>".into(),
        ),
        P::Raw(
            "ex",
            "Nested",
            "><rdf:Description ex:c=\"3\"/></ex:Nested>".into(),
        ),
        P::Raw("ex", "Short", " ex:d=\"4\" ex:e=\"5\"/>".into()),
        P::Raw(
            "ex",
            "Link",
            " rdf:resource=\"http://example.com/x\"/>".into(),
        ),
        P::Raw("ex", "Empty", "/>".into()),
    ]
}

/// A sidecar holding `props`, spelled as `o` says.
pub fn sidecar(o: &Opts, props: &[P]) -> Vec<u8> {
    let nl = if o.crlf { "\r\n" } else { "\n" };
    let unit = if o.tabs { "\t" } else { " " };
    let ind = |d: usize| unit.repeat(d);
    let mut s = String::new();
    if o.xpacket {
        s.push_str("<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>");
        s.push_str(nl);
    }
    let base = usize::from(o.meta);
    if o.meta {
        s.push_str("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"test generator\">");
        s.push_str(nl);
    }
    s.push_str(&ind(base));
    s.push_str("<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">");
    s.push_str(nl);
    let groups: Vec<Vec<&P>> = if o.split {
        let mut order: Vec<&str> = Vec::new();
        for p in props {
            if !order.contains(&p.prefix()) {
                order.push(p.prefix());
            }
        }
        order
            .iter()
            .map(|pf| props.iter().filter(|p| p.prefix() == *pf).collect())
            .collect()
    } else {
        vec![props.iter().collect()]
    };
    let d1 = base + 1;
    for g in groups {
        s.push_str(&ind(d1));
        s.push_str("<rdf:Description rdf:about=\"\"");
        for (p, u) in NS {
            s.push_str(nl);
            s.push_str(&ind(d1 + 2));
            s.push_str(&format!("xmlns:{p}=\"{u}\""));
        }
        let mut elems = Vec::new();
        for p in g {
            match p {
                P::S(pf, n, v) if !o.elem => {
                    s.push_str(nl);
                    s.push_str(&ind(d1 + 2));
                    s.push_str(&format!("{pf}:{n}=\"{}\"", esc(v)));
                }
                p => elems.push(p),
            }
        }
        if elems.is_empty() {
            s.push_str("/>");
            s.push_str(nl);
            continue;
        }
        s.push('>');
        s.push_str(nl);
        let d2 = d1 + 1;
        for p in elems {
            if o.comments {
                s.push_str(&ind(d2));
                s.push_str("<!-- a comment -->");
                s.push_str(nl);
            }
            s.push_str(&ind(d2));
            match p {
                P::S(pf, n, v) => s.push_str(&format!("<{pf}:{n}>{}</{pf}:{n}>", esc(v))),
                P::Bag(pf, n, items) | P::Seq(pf, n, items) => {
                    let a = if matches!(p, P::Bag(..)) {
                        "Bag"
                    } else {
                        "Seq"
                    };
                    s.push_str(&format!("<{pf}:{n}>{nl}{}<rdf:{a}>", ind(d2 + 1)));
                    for i in items {
                        s.push_str(&format!("{nl}{}<rdf:li>{}</rdf:li>", ind(d2 + 2), esc(i)));
                    }
                    s.push_str(&format!(
                        "{nl}{}</rdf:{a}>{nl}{}</{pf}:{n}>",
                        ind(d2 + 1),
                        ind(d2)
                    ));
                }
                P::Alt(pf, n, items) => {
                    s.push_str(&format!("<{pf}:{n}>{nl}{}<rdf:Alt>", ind(d2 + 1)));
                    for (l, t) in items {
                        s.push_str(&format!(
                            "{nl}{}<rdf:li xml:lang=\"{}\">{}</rdf:li>",
                            ind(d2 + 2),
                            esc(l),
                            esc(t)
                        ));
                    }
                    s.push_str(&format!(
                        "{nl}{}</rdf:Alt>{nl}{}</{pf}:{n}>",
                        ind(d2 + 1),
                        ind(d2)
                    ));
                }
                P::Raw(pf, n, rest) => s.push_str(&format!("<{pf}:{n}{rest}")),
            }
            s.push_str(nl);
        }
        s.push_str(&ind(d1));
        s.push_str("</rdf:Description>");
        s.push_str(nl);
    }
    s.push_str(&ind(base));
    s.push_str("</rdf:RDF>");
    if o.meta {
        s.push_str(nl);
        s.push_str("</x:xmpmeta>");
    }
    if o.xpacket {
        s.push_str(nl);
        for _ in 0..20 {
            s.push_str(&" ".repeat(100));
            s.push_str(nl);
        }
        s.push_str("<?xpacket end=\"w\"?>");
    }
    s.push_str(nl);
    let mut out = Vec::new();
    if o.bom {
        out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
    }
    out.extend_from_slice(s.as_bytes());
    out
}

/// A small plain sidecar: attributes for the simple values, elements for the rest.
pub fn plain(props: &[P]) -> Vec<u8> {
    sidecar(
        &Opts {
            meta: true,
            ..Opts::default()
        },
        props,
    )
}

// Generated JPEGs: our own, segment by segment. They never decode as images: the walker reads
// markers and lengths, not pixels, and every byte outside the XMP is compared as it is.

/// The start-of-image marker.
pub const SOI: &[u8] = &[0xff, 0xd8];

/// One marker segment: `FF marker`, the length (counting itself), the payload.
pub fn seg(marker: u8, payload: &[u8]) -> Vec<u8> {
    let len = u16::try_from(payload.len() + 2).expect("a segment's payload fits");
    let mut s = vec![0xff, marker];
    s.extend_from_slice(&len.to_be_bytes());
    s.extend_from_slice(payload);
    s
}

/// A JFIF APP0 segment.
pub fn jfif() -> Vec<u8> {
    seg(0xe0, b"JFIF\0\x01\x02\0\0\x01\0\x01\0\0")
}

/// An Exif APP1 segment: the header and a tiny big-endian TIFF header with an empty IFD.
pub fn exif() -> Vec<u8> {
    seg(0xe1, b"Exif\0\0MM\0*\0\0\0\x08\0\0\0\0\0\0")
}

/// The standard XMP segment holding `packet`.
pub fn xmp_seg(packet: &[u8]) -> Vec<u8> {
    let mut p = k2_mpc_xmp::jpeg::XMP_HEADER.to_vec();
    p.extend_from_slice(packet);
    seg(0xe1, &p)
}

/// One Extended XMP segment: `guid`, the full length, this chunk's offset, the chunk.
pub fn ext_seg(guid: &str, full: u32, offset: u32, chunk: &[u8]) -> Vec<u8> {
    let mut p = k2_mpc_xmp::jpeg::EXTENDED_HEADER.to_vec();
    p.extend_from_slice(guid.as_bytes());
    p.extend_from_slice(&full.to_be_bytes());
    p.extend_from_slice(&offset.to_be_bytes());
    p.extend_from_slice(chunk);
    seg(0xe1, &p)
}

/// The tables and frame header after the metadata: a quantisation table, a baseline frame
/// header, a Huffman table and a comment.
pub fn tables() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend(seg(0xdb, &[0u8; 65]));
    v.extend(seg(0xc0, &[8, 0, 16, 0, 16, 1, 1, 0x11, 0]));
    v.extend(seg(0xc4, &[0u8; 17]));
    v.extend(seg(0xfe, b"a comment"));
    v
}

/// The scan and all after it: the scan header, entropy-coded bytes (a stuffed `FF 00`, a
/// restart marker, every byte value), the end of image and bytes after it.
pub fn scan() -> Vec<u8> {
    let mut v = seg(0xda, &[1, 1, 0, 0, 63, 0]);
    for b in 0u8..=255 {
        v.push(b);
        if b == 0xff {
            v.push(0x00);
        }
    }
    v.extend_from_slice(&[0x12, 0xff, 0x00, 0x34, 0xff, 0xd0, 0x56, 0xff, 0xd9]);
    v.extend_from_slice(b"bytes after the end of image");
    v
}

/// A JPEG: the start of image, `head` (the metadata segments, as given), the tables and the
/// scan.
pub fn jpeg(head: &[Vec<u8>]) -> Vec<u8> {
    let mut v = SOI.to_vec();
    for h in head {
        v.extend_from_slice(h);
    }
    v.extend(tables());
    v.extend(scan());
    v
}
