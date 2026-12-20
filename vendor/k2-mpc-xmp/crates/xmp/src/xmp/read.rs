//! The reader: one packet's text into properties with their byte ranges.

use std::ops::Range;

use roxmltree::{Document, Node, ParsingOptions};

use super::{NS_META, NS_RDF, NS_XML};

/// The bounds on one packet. Every input is untrusted: a sidecar comes from whatever program
/// wrote it last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes in one packet (sidecars with many masks run to megabytes).
    pub max_bytes: usize,
    /// Most XML nodes (elements, text, comments...).
    pub max_nodes: u32,
    /// Deepest element nesting.
    pub max_depth: u32,
    /// Most top-level properties.
    pub max_props: usize,
    /// Most array items, over the whole packet.
    pub max_items: usize,
    /// Most bytes in one value (a simple value, or a struct's canonical form).
    pub max_value_bytes: usize,
}

impl Limits {
    /// Limits of your own.
    pub const fn new(
        max_bytes: usize,
        max_nodes: u32,
        max_depth: u32,
        max_props: usize,
        max_items: usize,
        max_value_bytes: usize,
    ) -> Self {
        Self {
            max_bytes,
            max_nodes,
            max_depth,
            max_props,
            max_items,
            max_value_bytes,
        }
    }
}

impl Default for Limits {
    /// 32 MiB, a million nodes, 64 deep, 100,000 properties and items, 8 MiB per value.
    fn default() -> Self {
        Self::new(32 << 20, 1_000_000, 64, 100_000, 100_000, 8 << 20)
    }
}

/// Why a packet can't be read. The text is fixed: never the file's content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    #[error("{bytes} bytes, over the limit of {limit}")]
    TooBig { bytes: usize, limit: usize },
    #[error("not UTF-8 text")]
    NotUtf8,
    /// A document type declaration: entities are never read.
    #[error("a DTD, refused")]
    Dtd,
    #[error("over the limit of {limit} XML nodes")]
    TooManyNodes { limit: u32 },
    #[error("not well-formed XML at line {line}, column {column}")]
    Xml { line: u32, column: u32 },
    #[error("elements nested {depth} deep, over the limit of {limit}")]
    TooDeep { depth: u32, limit: u32 },
    #[error("no rdf:RDF element")]
    NoRdf,
    /// An RDF form XMP doesn't use; the reader never guesses at it.
    #[error("an RDF form this reader refuses: {0}")]
    Unsupported(&'static str),
    #[error("malformed XMP: {0}")]
    Malformed(&'static str),
    #[error("over the limit of {limit} {what}")]
    TooMany { what: &'static str, limit: usize },
}

/// An array's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ArrayKind {
    /// Unordered (`rdf:Bag`).
    Bag,
    /// Ordered (`rdf:Seq`).
    Seq,
    /// Alternatives (`rdf:Alt`), language alternatives among them.
    Alt,
}

impl ArrayKind {
    /// Its local name in the RDF namespace.
    pub fn rdf_name(self) -> &'static str {
        match self {
            ArrayKind::Bag => "Bag",
            ArrayKind::Seq => "Seq",
            ArrayKind::Alt => "Alt",
        }
    }
}

/// One array item's value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ItemValue {
    /// A simple text item.
    Text(String),
    /// A struct, a qualified value or a nested array: its canonical form ([`Value::Struct`]).
    Complex(String),
}

/// One array item.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Item {
    /// Its `xml:lang`, in a language alternative.
    pub lang: Option<String>,
    pub value: ItemValue,
}

/// A property's value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Value {
    /// A simple value: the text, entities resolved.
    Text(String),
    /// A URI (`rdf:resource`).
    Uri(String),
    /// An array.
    Array { kind: ArrayKind, items: Vec<Item> },
    /// A struct or a qualified value, as one canonical string: namespaces by URI, attributes
    /// sorted, whitespace between elements dropped. Two spellings of the same value are equal.
    Struct(String),
}

/// Where a property sits in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum At {
    /// An attribute of its `rdf:Description`: the whole attribute and its value (no quotes).
    Attr {
        range: Range<usize>,
        value: Range<usize>,
    },
    /// An element: the whole element, and its content (between the tags), `None` when the
    /// element closes itself.
    Elem {
        range: Range<usize>,
        content: Option<Range<usize>>,
    },
}

impl At {
    /// The whole attribute or element.
    pub fn range(&self) -> Range<usize> {
        match self {
            At::Attr { range, .. } | At::Elem { range, .. } => range.clone(),
        }
    }
}

/// One top-level property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prop {
    /// Its namespace URI.
    pub ns: String,
    /// Its local name.
    pub name: String,
    /// Its name as written (`prefix:name`).
    pub qname: String,
    pub value: Value,
    pub at: At,
    /// Its `rdf:Description` ([`Packet::descriptions`]).
    pub desc: usize,
}

/// One `rdf:Description` directly under `rdf:RDF`: where new properties can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub range: Range<usize>,
    /// Where its start tag's `>` is (for `/>`, the `/`).
    pub start_tag_end: usize,
    /// Whether it closes itself (`<rdf:Description .../>`).
    pub self_closing: bool,
    /// Where its end tag starts (`</`), when it has one.
    pub end_tag: Option<usize>,
    /// The whitespace before it on its line.
    pub indent: String,
    /// The whitespace before its first property element, else its own indent and one space.
    pub child_indent: String,
    /// The namespaces in scope on it: (prefix, URI), `""` for the default namespace.
    pub scope: Vec<(String, String)>,
    /// Its `rdf:` prefix as written.
    pub rdf_prefix: Option<String>,
}

/// The wrappers around the RDF.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wrapper {
    /// `<?xpacket begin=...?>` ... `<?xpacket end=...?>`.
    pub xpacket: bool,
    /// `x:xmpmeta` (or the older `x:xapmeta`) around `rdf:RDF`.
    pub meta: bool,
    /// The whitespace padding before `<?xpacket end`, when there is some.
    pub padding: Option<Range<usize>>,
}

/// One XMP packet, read: its text and its properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    text: String,
    bom: bool,
    /// `rdf:about` (the same on every description; usually empty).
    pub about: String,
    /// Top-level properties, in file order.
    pub props: Vec<Prop>,
    pub descriptions: Vec<Description>,
    pub wrapper: Wrapper,
    /// Whether the text's lines end with CR LF.
    pub crlf: bool,
}

impl Packet {
    /// Read `bytes` (UTF-8, with or without a byte-order mark) under `limits`.
    pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Packet, ReadError> {
        if bytes.len() > limits.max_bytes {
            return Err(ReadError::TooBig {
                bytes: bytes.len(),
                limit: limits.max_bytes,
            });
        }
        if bytes.starts_with(&[0xfe, 0xff]) || bytes.starts_with(&[0xff, 0xfe]) {
            return Err(ReadError::NotUtf8);
        }
        let (bom, body) = match bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
            Some(b) => (true, b),
            None => (false, bytes),
        };
        let text = std::str::from_utf8(body).map_err(|_| ReadError::NotUtf8)?;
        let mut p = parse_text(text, limits)?;
        p.bom = bom;
        Ok(p)
    }

    /// The packet's text (after a byte-order mark, if it had one).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the bytes began with a UTF-8 byte-order mark.
    pub fn bom(&self) -> bool {
        self.bom
    }

    /// The packet as bytes: exactly what was read.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.text.len() + 3);
        if self.bom {
            out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
        }
        out.extend_from_slice(self.text.as_bytes());
        out
    }

    /// The property `ns` `name`, if the packet has it.
    pub fn get(&self, ns: &str, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.ns == ns && p.name == name)
    }

    /// A property's text as written.
    pub fn source(&self, prop: &Prop) -> &str {
        &self.text[prop.at.range()]
    }
}

fn is(n: Node, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(ns) && n.tag_name().name() == name
}

fn ws(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
}

fn xml_error(e: roxmltree::Error) -> ReadError {
    match e {
        roxmltree::Error::DtdDetected => ReadError::Dtd,
        roxmltree::Error::NodesLimitReached => ReadError::TooManyNodes { limit: 0 },
        e => {
            let pos = e.pos();
            ReadError::Xml {
                line: pos.row,
                column: pos.col,
            }
        }
    }
}

fn parse_text(text: &str, limits: &Limits) -> Result<Packet, ReadError> {
    let opt = ParsingOptions {
        allow_dtd: false,
        nodes_limit: limits.max_nodes,
        ..ParsingOptions::default()
    };
    let doc = Document::parse_with_options(text, opt).map_err(|e| match xml_error(e) {
        ReadError::TooManyNodes { .. } => ReadError::TooManyNodes {
            limit: limits.max_nodes,
        },
        e => e,
    })?;
    check_depth(&doc, limits)?;

    let root = doc.root_element();
    let meta = root.tag_name().namespace() == Some(NS_META)
        && matches!(root.tag_name().name(), "xmpmeta" | "xapmeta");
    let rdf = if is(root, NS_RDF, "RDF") {
        root
    } else if meta {
        let mut found = root.children().filter(|c| is(*c, NS_RDF, "RDF"));
        let rdf = found.next().ok_or(ReadError::NoRdf)?;
        if found.next().is_some() {
            return Err(ReadError::Malformed("two rdf:RDF elements"));
        }
        rdf
    } else {
        return Err(ReadError::NoRdf);
    };

    let mut st = State { limits, items: 0 };
    let mut props = Vec::new();
    let mut descriptions = Vec::new();
    let mut about: Option<String> = None;
    for child in rdf.children() {
        if child.is_text() {
            if !ws(child.text().unwrap_or("")) {
                return Err(ReadError::Malformed("text beside the descriptions"));
            }
            continue;
        }
        if !child.is_element() {
            continue; // comments and processing instructions stay where they are
        }
        if !is(child, NS_RDF, "Description") {
            return Err(ReadError::Unsupported(
                "a typed node in place of rdf:Description",
            ));
        }
        let desc = descriptions.len();
        let mut this_about = String::new();
        for a in child.attributes() {
            match (a.namespace(), a.name()) {
                (Some(NS_RDF), "about") => this_about = a.value().to_owned(),
                (Some(NS_RDF), _) => {
                    return Err(ReadError::Unsupported(
                        "an rdf: attribute other than rdf:about on a description",
                    ))
                }
                (Some(NS_XML), _) => {
                    return Err(ReadError::Unsupported("an xml: attribute on a description"))
                }
                (None, _) => return Err(ReadError::Malformed("a property without a namespace")),
                (Some(ns), name) => {
                    st.value_len(a.value().len())?;
                    props.push(Prop {
                        ns: ns.to_owned(),
                        name: name.to_owned(),
                        qname: text[a.range_qname()].to_owned(),
                        value: Value::Text(a.value().to_owned()),
                        at: At::Attr {
                            range: a.range(),
                            value: a.range_value(),
                        },
                        desc,
                    });
                }
            }
        }
        match &about {
            None => about = Some(this_about),
            Some(a) if *a != this_about => {
                return Err(ReadError::Malformed(
                    "descriptions about different resources",
                ))
            }
            Some(_) => {}
        }
        let mut first_child: Option<usize> = None;
        for p in child.children() {
            if p.is_text() {
                if !ws(p.text().unwrap_or("")) {
                    return Err(ReadError::Malformed("text beside the properties"));
                }
                continue;
            }
            if !p.is_element() {
                continue;
            }
            let ns = p
                .tag_name()
                .namespace()
                .ok_or(ReadError::Malformed("a property without a namespace"))?;
            first_child.get_or_insert(p.range().start);
            let value = st.prop_value(p)?;
            let range = p.range();
            let (tag_end, self_closing) = start_tag_end(text, range.clone());
            let content = if self_closing {
                None
            } else {
                Some(tag_end + 1..end_tag_start(text, range.clone()))
            };
            props.push(Prop {
                ns: ns.to_owned(),
                name: p.tag_name().name().to_owned(),
                qname: qname_at(text, range.start),
                value,
                at: At::Elem { range, content },
                desc,
            });
        }
        if props.len() > limits.max_props {
            return Err(ReadError::TooMany {
                what: "properties",
                limit: limits.max_props,
            });
        }
        let range = child.range();
        let (tag_end, self_closing) = start_tag_end(text, range.clone());
        let indent = indent_before(text, range.start).unwrap_or_default();
        let child_indent = first_child
            .and_then(|at| indent_before(text, at))
            .unwrap_or_else(|| format!("{indent} "));
        let scope: Vec<(String, String)> = child
            .namespaces()
            .map(|n| (n.name().unwrap_or("").to_owned(), n.uri().to_owned()))
            .collect();
        let rdf_prefix = scope
            .iter()
            .find(|(p, u)| u == NS_RDF && !p.is_empty())
            .map(|(p, _)| p.clone());
        descriptions.push(Description {
            end_tag: (!self_closing).then(|| end_tag_start(text, range.clone())),
            range,
            start_tag_end: tag_end,
            self_closing,
            indent,
            child_indent,
            scope,
            rdf_prefix,
        });
    }
    // The same property twice is not one property: refused rather than picked.
    let mut seen: Vec<(&str, &str)> = props
        .iter()
        .map(|p| (p.ns.as_str(), p.name.as_str()))
        .collect();
    seen.sort_unstable();
    if seen.windows(2).any(|w| w[0] == w[1]) {
        return Err(ReadError::Malformed("a property appears twice"));
    }

    let wrapper = wrapper_of(&doc, text, meta);
    Ok(Packet {
        text: text.to_owned(),
        bom: false,
        about: about.unwrap_or_default(),
        props,
        descriptions,
        wrapper,
        crlf: text.contains("\r\n"),
    })
}

/// Depth of every element, walked with an explicit stack (no recursion, however deep).
fn check_depth(doc: &Document, limits: &Limits) -> Result<(), ReadError> {
    let mut stack: Vec<(Node, u32)> = vec![(doc.root(), 0)];
    while let Some((n, d)) = stack.pop() {
        if d > limits.max_depth {
            return Err(ReadError::TooDeep {
                depth: d,
                limit: limits.max_depth,
            });
        }
        for c in n.children().filter(Node::is_element) {
            stack.push((c, d + 1));
        }
    }
    Ok(())
}

struct State<'t> {
    limits: &'t Limits,
    items: usize,
}

impl State<'_> {
    fn value_len(&self, n: usize) -> Result<(), ReadError> {
        if n > self.limits.max_value_bytes {
            return Err(ReadError::TooMany {
                what: "bytes in one value",
                limit: self.limits.max_value_bytes,
            });
        }
        Ok(())
    }

    fn text_of(&self, n: Node) -> Result<String, ReadError> {
        let mut s = String::new();
        for c in n.children().filter(Node::is_text) {
            s.push_str(c.text().unwrap_or(""));
            self.value_len(s.len())?;
        }
        Ok(s)
    }

    /// A property element's value.
    fn prop_value(&mut self, node: Node) -> Result<Value, ReadError> {
        let mut lang = false;
        let mut parse_type: Option<&str> = None;
        let mut resource: Option<&str> = None;
        let mut fields = false;
        for a in node.attributes() {
            match (a.namespace(), a.name()) {
                (Some(NS_RDF), "resource") => resource = Some(a.value()),
                (Some(NS_RDF), "parseType") => parse_type = Some(a.value()),
                (Some(NS_RDF), _) => {
                    return Err(ReadError::Unsupported(
                        "an rdf: attribute other than rdf:resource or rdf:parseType on a property",
                    ))
                }
                (Some(NS_XML), "lang") => lang = true,
                (Some(NS_XML), _) => {
                    return Err(ReadError::Unsupported(
                        "an xml: attribute other than xml:lang",
                    ))
                }
                (None, _) => return Err(ReadError::Malformed("an attribute without a namespace")),
                _ => fields = true,
            }
        }
        let elems: Vec<Node> = node.children().filter(Node::is_element).collect();
        let has_text = node
            .children()
            .any(|c| c.is_text() && !ws(c.text().unwrap_or("")));
        if let Some(r) = resource {
            if !elems.is_empty() || has_text || parse_type.is_some() {
                return Err(ReadError::Malformed(
                    "rdf:resource on a property with content",
                ));
            }
            if fields || lang {
                return Ok(Value::Struct(self.canon(node)?));
            }
            self.value_len(r.len())?;
            return Ok(Value::Uri(r.to_owned()));
        }
        match parse_type {
            Some("Resource") => {
                if has_text {
                    return Err(ReadError::Malformed("text in a struct"));
                }
                return Ok(Value::Struct(self.canon(node)?));
            }
            Some(_) => {
                return Err(ReadError::Unsupported(
                    "an rdf:parseType other than \"Resource\"",
                ))
            }
            None => {}
        }
        if fields {
            if !elems.is_empty() || has_text {
                return Err(ReadError::Malformed("a struct's short form with content"));
            }
            return Ok(Value::Struct(self.canon(node)?));
        }
        match elems.as_slice() {
            [] if lang => Ok(Value::Struct(self.canon(node)?)),
            [] => Ok(Value::Text(self.text_of(node)?)),
            [e] => {
                if has_text {
                    return Err(ReadError::Malformed("text beside an element in a property"));
                }
                let kind = match (e.tag_name().namespace(), e.tag_name().name()) {
                    (Some(NS_RDF), "Bag") => Some(ArrayKind::Bag),
                    (Some(NS_RDF), "Seq") => Some(ArrayKind::Seq),
                    (Some(NS_RDF), "Alt") => Some(ArrayKind::Alt),
                    (Some(NS_RDF), "Description") => None,
                    _ => return Err(ReadError::Unsupported("a typed node as a property's value")),
                };
                match kind {
                    Some(kind) if !lang => Ok(Value::Array {
                        kind,
                        items: self.items_of(*e)?,
                    }),
                    _ => Ok(Value::Struct(self.canon(node)?)),
                }
            }
            _ => Err(ReadError::Malformed(
                "several elements in a property without rdf:parseType=\"Resource\"",
            )),
        }
    }

    fn items_of(&mut self, array: Node) -> Result<Vec<Item>, ReadError> {
        if array.attributes().next().is_some() {
            return Err(ReadError::Malformed("attributes on an array"));
        }
        let mut items = Vec::new();
        for c in array.children() {
            if c.is_text() {
                if !ws(c.text().unwrap_or("")) {
                    return Err(ReadError::Malformed("text beside an array's items"));
                }
                continue;
            }
            if !c.is_element() {
                continue;
            }
            if !is(c, NS_RDF, "li") {
                return Err(ReadError::Malformed("an array item that is not rdf:li"));
            }
            self.items += 1;
            if self.items > self.limits.max_items {
                return Err(ReadError::TooMany {
                    what: "array items",
                    limit: self.limits.max_items,
                });
            }
            let mut lang = None;
            let mut simple = true;
            for a in c.attributes() {
                match (a.namespace(), a.name()) {
                    (Some(NS_XML), "lang") => lang = Some(a.value().to_owned()),
                    (Some(NS_XML), _) => {
                        return Err(ReadError::Unsupported(
                            "an xml: attribute other than xml:lang",
                        ))
                    }
                    (None, _) => {
                        return Err(ReadError::Malformed("an attribute without a namespace"))
                    }
                    _ => simple = false,
                }
            }
            if c.children().any(|n| n.is_element()) {
                simple = false;
            }
            let value = if simple {
                ItemValue::Text(self.text_of(c)?)
            } else {
                ItemValue::Complex(self.canon(c)?)
            };
            items.push(Item { lang, value });
        }
        Ok(items)
    }

    /// The canonical form of a struct or qualified value (its element and everything in it):
    /// `<{uri}name @{uri}attr="v"... children>`, attributes sorted, text quoted, whitespace
    /// between elements dropped. Walked with an explicit stack. The RDF forms are checked on
    /// the way, as for top-level properties.
    fn canon(&self, node: Node) -> Result<String, ReadError> {
        enum Step<'a, 'i> {
            Open(Node<'a, 'i>),
            Close,
        }
        let mut out = String::new();
        let mut stack = vec![Step::Open(node)];
        while let Some(step) = stack.pop() {
            match step {
                Step::Close => out.push('>'),
                Step::Open(n) if n.is_text() => {
                    let t = n.text().unwrap_or("");
                    if !ws(t) {
                        quote(&mut out, t);
                    }
                }
                Step::Open(n) if n.is_element() => {
                    out.push('<');
                    expanded(&mut out, n.tag_name().namespace(), n.tag_name().name());
                    let mut attrs: Vec<(String, &str)> = Vec::new();
                    for a in n.attributes() {
                        match (a.namespace(), a.name()) {
                            (Some(NS_RDF), "ID" | "nodeID" | "datatype" | "about") => {
                                return Err(ReadError::Unsupported(
                                    "rdf:ID, rdf:nodeID, rdf:datatype or rdf:about inside a value",
                                ))
                            }
                            (Some(NS_RDF), "parseType") if a.value() != "Resource" => {
                                return Err(ReadError::Unsupported(
                                    "an rdf:parseType other than \"Resource\"",
                                ))
                            }
                            (None, _) => {
                                return Err(ReadError::Malformed(
                                    "an attribute without a namespace",
                                ))
                            }
                            (ns, name) => {
                                let mut k = String::new();
                                expanded(&mut k, ns, name);
                                attrs.push((k, a.value()));
                            }
                        }
                    }
                    attrs.sort();
                    for (k, v) in attrs {
                        out.push_str(" @");
                        out.push_str(&k);
                        out.push('=');
                        quote(&mut out, v);
                    }
                    out.push(' ');
                    stack.push(Step::Close);
                    let kids: Vec<Node> = n.children().collect();
                    for k in kids.into_iter().rev() {
                        stack.push(Step::Open(k));
                    }
                }
                Step::Open(_) => {} // comments and processing instructions
            }
            self.value_len(out.len())?;
        }
        Ok(out)
    }
}

fn expanded(out: &mut String, ns: Option<&str>, name: &str) {
    out.push('{');
    out.push_str(ns.unwrap_or(""));
    out.push('}');
    out.push_str(name);
}

fn quote(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Where an element's start tag ends (its `>`, or the `/` of `/>`), skipping quoted values.
pub(crate) fn start_tag_end(text: &str, range: Range<usize>) -> (usize, bool) {
    let b = text.as_bytes();
    let mut quote: Option<u8> = None;
    for i in range.clone() {
        match (quote, b[i]) {
            (None, q @ (b'"' | b'\'')) => quote = Some(q),
            (Some(q), c) if c == q => quote = None,
            (None, b'>') => {
                return if i > range.start && b[i - 1] == b'/' {
                    (i - 1, true)
                } else {
                    (i, false)
                }
            }
            _ => {}
        }
    }
    (range.end, true)
}

/// Where an element's end tag starts (`</`): the last one in its range.
pub(crate) fn end_tag_start(text: &str, range: Range<usize>) -> usize {
    text[range.clone()]
        .rfind("</")
        .map_or(range.end, |i| range.start + i)
}

/// The qualified name of the element starting at `at` (`<prefix:name`).
pub(crate) fn qname_at(text: &str, at: usize) -> String {
    text[at + 1..]
        .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .next()
        .unwrap_or("")
        .to_owned()
}

/// The whitespace between the line's start and `at`, if only whitespace is there.
pub(crate) fn indent_before(text: &str, at: usize) -> Option<String> {
    let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let s = &text[line..at];
    (s.bytes().all(|b| b == b' ' || b == b'\t')).then(|| s.to_owned())
}

fn wrapper_of(doc: &Document, text: &str, meta: bool) -> Wrapper {
    let root = doc.root_element();
    let mut xpacket_begin = false;
    let mut end: Option<usize> = None;
    let mut before = true;
    for n in doc.root().children() {
        if n.id() == root.id() {
            before = false;
            continue;
        }
        if let Some(pi) = n.pi() {
            if pi.target == "xpacket" {
                if before {
                    xpacket_begin = true;
                } else if end.is_none() {
                    end = Some(n.range().start);
                }
            }
        }
    }
    let padding = end.and_then(|e| {
        let start = root.range().end;
        (e > start && ws(&text[start..e])).then_some(start..e)
    });
    Wrapper {
        xpacket: xpacket_begin && end.is_some(),
        meta,
        padding,
    }
}
