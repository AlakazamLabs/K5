//! The reader: every RDF form, namespaces by URI, the wrappers, and a refusal row for each
//! malformed or unknown input.

mod support;

use k2_mpc_xmp::xmp::{
    ArrayKind, At, Item, ItemValue, Limits, Packet, ReadError, Value, NS_CRS, NS_DC, NS_LR, NS_XMP,
    NS_XMPMM,
};
use support::{plain, rich, sidecar, uri, Opts, P};

fn read(b: &[u8]) -> Packet {
    Packet::parse(b, &Limits::default()).expect("reads")
}

fn refused(s: &str) -> ReadError {
    Packet::parse(s.as_bytes(), &Limits::default()).expect_err("refused")
}

/// (namespace, name, value) of every property, sorted.
fn values(p: &Packet) -> Vec<(String, String, Value)> {
    let mut v: Vec<_> = p
        .props
        .iter()
        .map(|p| (p.ns.clone(), p.name.clone(), p.value.clone()))
        .collect();
    v.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    v
}

fn text_items(items: &[&str]) -> Vec<Item> {
    items
        .iter()
        .map(|t| Item {
            lang: None,
            value: ItemValue::Text((*t).to_owned()),
        })
        .collect()
}

#[test]
fn every_form_reads_to_the_same_properties_and_round_trips() {
    let props = rich();
    let first = values(&read(&plain(&props)));
    assert_eq!(first.len(), props.len());
    for o in Opts::all() {
        let bytes = sidecar(&o, &props);
        let p = read(&bytes);
        assert_eq!(values(&p), first, "{o:?}");
        assert_eq!(p.to_bytes(), bytes, "{o:?}: bytes round trip");
        assert_eq!(p.bom(), o.bom, "{o:?}");
        assert_eq!(p.crlf, o.crlf, "{o:?}");
        assert_eq!(p.wrapper.xpacket, o.xpacket, "{o:?}");
        assert_eq!(p.wrapper.meta, o.meta, "{o:?}");
        assert_eq!(p.wrapper.padding.is_some(), o.xpacket, "{o:?}");
        let groups = if o.split { 6 } else { 1 };
        assert_eq!(p.descriptions.len(), groups, "{o:?}");
        for prop in &p.props {
            let src = p.source(prop);
            match &prop.at {
                At::Attr { .. } => assert!(src.starts_with(&prop.qname), "{o:?}"),
                At::Elem { .. } => {
                    assert!(src.starts_with(&format!("<{}", prop.qname)), "{o:?}")
                }
            }
        }
    }
}

#[test]
fn each_value_form_reads_as_its_kind() {
    let p = read(&plain(&rich()));
    let get = |ns: &str, n: &str| p.get(ns, n).expect(n).value.clone();
    assert_eq!(get(NS_XMP, "Rating"), Value::Text("3".into()));
    assert_eq!(get(NS_CRS, "Exposure2012"), Value::Text("+0.30".into()));
    assert_eq!(
        get(uri("ex"), "Plain"),
        Value::Text("fish & chips <hot>".into()),
        "entities resolved"
    );
    assert_eq!(
        get(NS_DC, "subject"),
        Value::Array {
            kind: ArrayKind::Bag,
            items: text_items(&["alpha", "beta", "a & b"])
        }
    );
    assert_eq!(
        get(NS_LR, "hierarchicalSubject"),
        Value::Array {
            kind: ArrayKind::Bag,
            items: text_items(&["places|alpha", "beta"])
        }
    );
    assert_eq!(
        get(NS_CRS, "ToneCurvePV2012"),
        Value::Array {
            kind: ArrayKind::Seq,
            items: text_items(&["0, 0", "128, 140", "255, 255"])
        }
    );
    match get(NS_DC, "description") {
        Value::Array {
            kind: ArrayKind::Alt,
            items,
        } => {
            let langs: Vec<_> = items.iter().map(|i| i.lang.clone()).collect();
            assert_eq!(langs, vec![Some("x-default".into()), Some("de".into())]);
        }
        v => panic!("not an Alt: {v:?}"),
    }
    match get(NS_XMPMM, "History") {
        Value::Array {
            kind: ArrayKind::Seq,
            items,
        } => assert!(matches!(items[0].value, ItemValue::Complex(_))),
        v => panic!("not a Seq: {v:?}"),
    }
    for n in ["Struct", "Nested", "Short"] {
        assert!(matches!(get(uri("ex"), n), Value::Struct(_)), "{n}");
    }
    assert_eq!(
        get(uri("ex"), "Link"),
        Value::Uri("http://example.com/x".into())
    );
    assert_eq!(get(uri("ex"), "Empty"), Value::Text(String::new()));
}

#[test]
fn a_struct_reads_the_same_however_it_is_spaced_or_prefixed() {
    let a = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:e="urn:e"><e:S rdf:parseType="Resource"><e:a>1</e:a><e:b q:x="y" xmlns:q="urn:q">2</e:b></e:S></rdf:Description></rdf:RDF>"#;
    let b = "<r:RDF xmlns:r=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n <r:Description r:about=\"\" xmlns:f=\"urn:e\" xmlns:w=\"urn:q\">\n  <f:S r:parseType=\"Resource\">\n   <f:a>1</f:a>\n   <f:b w:x=\"y\">2</f:b>\n  </f:S>\n </r:Description>\n</r:RDF>\n";
    assert_eq!(values(&read(a.as_bytes())), values(&read(b.as_bytes())));
    let c = a.replace("<e:a>1</e:a>", "<e:a>9</e:a>");
    assert_ne!(values(&read(a.as_bytes())), values(&read(c.as_bytes())));
}

#[test]
fn namespaces_are_by_uri_never_by_prefix() {
    let a = plain(&[P::S("xmp", "Rating", "4".into())]);
    let b = String::from_utf8(a.clone())
        .unwrap()
        .replace("xmlns:xmp=", "xmlns:basic=")
        .replace("xmp:Rating", "basic:Rating");
    let pa = read(&a);
    let pb = read(b.as_bytes());
    assert_eq!(values(&pa), values(&pb));
    assert_eq!(pb.get(NS_XMP, "Rating").unwrap().qname, "basic:Rating");
    // the same prefix bound to another URI is another property
    let c = String::from_utf8(a).unwrap().replace(
        "xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"",
        "xmlns:xmp=\"urn:other\"",
    );
    assert!(read(c.as_bytes()).get(NS_XMP, "Rating").is_none());
}

#[test]
fn ranges_point_at_the_value() {
    let bytes = plain(&rich());
    let p = read(&bytes);
    let r = p.get(NS_XMP, "Rating").unwrap();
    match &r.at {
        At::Attr { value, .. } => assert_eq!(&p.text()[value.clone()], "3"),
        a => panic!("{a:?}"),
    }
    let o = Opts {
        elem: true,
        ..Opts::default()
    };
    let p = read(&sidecar(&o, &rich()));
    let r = p.get(NS_XMP, "Label").unwrap();
    match &r.at {
        At::Elem {
            content: Some(c), ..
        } => assert_eq!(&p.text()[c.clone()], "Red"),
        a => panic!("{a:?}"),
    }
}

const RDF: &str = "xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"";

fn doc(desc_body: &str) -> String {
    format!(
        "<rdf:RDF {RDF}><rdf:Description rdf:about=\"\" xmlns:e=\"urn:e\">{desc_body}</rdf:Description></rdf:RDF>"
    )
}

#[test]
fn refusals_each_have_their_own_reason() {
    assert!(matches!(refused("<a><b></a>"), ReadError::Xml { .. }));
    assert_eq!(
        refused("<!DOCTYPE r [<!ENTITY x \"y\">]><r>&x;</r>"),
        ReadError::Dtd
    );
    assert_eq!(refused("<r/>"), ReadError::NoRdf);
    assert_eq!(
        refused(&format!(
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF {RDF}/><rdf:RDF {RDF}/></x:xmpmeta>"
        )),
        ReadError::Malformed("two rdf:RDF elements")
    );
    assert!(matches!(
        refused(&format!(
            "<rdf:RDF {RDF} xmlns:e=\"urn:e\"><e:Photo rdf:about=\"\"/></rdf:RDF>"
        )),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&format!(
            "<rdf:RDF {RDF}><rdf:Description rdf:ID=\"a\"/></rdf:RDF>"
        )),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p rdf:parseType=\"Literal\"><b/></e:p>")),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p rdf:datatype=\"urn:int\">1</e:p>")),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p rdf:nodeID=\"n1\"/>")),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p><e:Thing/></e:p>")),
        ReadError::Unsupported(_)
    ));
    assert!(matches!(
        refused(&doc(
            "<e:p rdf:parseType=\"Resource\"><e:q rdf:ID=\"x\">1</e:q></e:p>"
        )),
        ReadError::Unsupported(_)
    ));
    assert_eq!(
        refused(&doc("<e:p>1</e:p><e:p>2</e:p>")),
        ReadError::Malformed("a property appears twice")
    );
    assert_eq!(
        refused(&doc("loose text<e:p>1</e:p>")),
        ReadError::Malformed("text beside the properties")
    );
    assert!(matches!(
        refused(&doc("<e:p><rdf:Bag><e:li>1</e:li></rdf:Bag></e:p>")),
        ReadError::Malformed(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p><rdf:Bag/><rdf:Bag/></e:p>")),
        ReadError::Malformed(_)
    ));
    assert!(matches!(
        refused(&doc("<e:p rdf:resource=\"urn:x\">text</e:p>")),
        ReadError::Malformed(_)
    ));
    assert!(matches!(
        refused(&format!(
            "<rdf:RDF {RDF}><rdf:Description rdf:about=\"\" plain=\"1\"/></rdf:RDF>"
        )),
        ReadError::Malformed(_)
    ));
    assert_eq!(
        refused(&format!("<rdf:RDF {RDF}><rdf:Description rdf:about=\"a\"/><rdf:Description rdf:about=\"b\"/></rdf:RDF>")),
        ReadError::Malformed("descriptions about different resources")
    );
    // not UTF-8, and UTF-16 by its byte-order mark
    let mut latin = doc("<e:p>caf</e:p>").into_bytes();
    let at = latin.windows(3).position(|w| w == b"caf").unwrap() + 3;
    latin.insert(at, 0xe9);
    assert_eq!(
        Packet::parse(&latin, &Limits::default()).unwrap_err(),
        ReadError::NotUtf8
    );
    assert_eq!(
        Packet::parse(&[0xff, 0xfe, b'<', 0], &Limits::default()).unwrap_err(),
        ReadError::NotUtf8
    );
}

#[test]
fn limits_refuse_before_and_while_reading() {
    let bytes = plain(&rich());
    let at = |l: Limits| Packet::parse(&bytes, &l).unwrap_err();
    let d = Limits::default();
    assert_eq!(
        at(Limits {
            max_bytes: 100,
            ..d
        }),
        ReadError::TooBig {
            bytes: bytes.len(),
            limit: 100
        }
    );
    assert_eq!(
        at(Limits { max_nodes: 10, ..d }),
        ReadError::TooManyNodes { limit: 10 }
    );
    assert!(matches!(
        at(Limits { max_depth: 3, ..d }),
        ReadError::TooDeep { limit: 3, .. }
    ));
    assert!(matches!(
        at(Limits { max_props: 5, ..d }),
        ReadError::TooMany {
            what: "properties",
            ..
        }
    ));
    assert!(matches!(
        at(Limits { max_items: 4, ..d }),
        ReadError::TooMany {
            what: "array items",
            ..
        }
    ));
    assert!(matches!(
        at(Limits {
            max_value_bytes: 8,
            ..d
        }),
        ReadError::TooMany { .. }
    ));
    // deep nesting refused, never a stack overflow
    let deep = format!("{}{}", "<a>".repeat(200_000), "</a>".repeat(200_000));
    assert!(matches!(
        Packet::parse(deep.as_bytes(), &d).unwrap_err(),
        ReadError::TooDeep { .. }
    ));
}

#[test]
fn errors_never_carry_the_file_s_text() {
    let secret = "a-private-keyword-xyz";
    let cases = [
        format!("<{secret}><b></{secret}x>"),
        doc(&format!(
            "<e:p><rdf:Bag><e:{secret}>1</e:{secret}></rdf:Bag></e:p>"
        )),
        doc(&format!(
            "<e:{secret}>1</e:{secret}><e:{secret}>2</e:{secret}>"
        )),
    ];
    for c in cases {
        let e = refused(&c);
        assert!(!e.to_string().contains(secret), "{e}");
        assert!(!format!("{e:?}").contains(secret), "{e:?}");
    }
}
