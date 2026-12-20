//! Our own XMP reader and patch writer, on `roxmltree`.
//!
//! **Reading** ([`Packet::parse`]): one XMP packet as text, a sidecar file or a packet found
//! inside another file. The RDF/XML forms XMP uses are read: properties as attributes of an
//! `rdf:Description` or as elements; `rdf:Bag`, `rdf:Seq` and `rdf:Alt` arrays; language
//! alternatives (`xml:lang` on an `rdf:li`); structs (`rdf:parseType="Resource"`, a nested
//! `rdf:Description`, or the attribute shorthand); `rdf:resource` URIs; several
//! `rdf:Description`s; the `x:xmpmeta` wrapper and the `<?xpacket?>` packet wrapper with its
//! padding. Namespaces are always by URI: a prefix is only how one file spells it. Anything
//! outside those forms (`rdf:ID`, `rdf:nodeID`, `rdf:datatype`, other `rdf:parseType`s, typed
//! nodes, a DTD) is refused with a [`ReadError`], never guessed.
//!
//! **Writing** ([`Packet::patch`]) patches the original text. Only the properties a
//! [`Change`] names are rewritten; every other byte (other properties, namespaces, comments,
//! whitespace, ordering, the wrapper) stays as it was, and the result is read back and checked
//! before it is returned.
//!
//! Limits ([`Limits`]) bound every input: its size, its node count and depth, the number of
//! properties and array items, and each value's size. Errors carry fixed text and positions,
//! never the file's content.

mod read;
mod write;

pub use read::{
    ArrayKind, At, Description, Item, ItemValue, Limits, Packet, Prop, ReadError, Value, Wrapper,
};
pub use write::{Change, NewValue, WriteError};

/// The RDF namespace.
pub const NS_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// The XML namespace (`xml:lang`).
pub const NS_XML: &str = "http://www.w3.org/XML/1998/namespace";
/// The `x:xmpmeta` wrapper's namespace.
pub const NS_META: &str = "adobe:ns:meta/";
/// The basic namespace (`xmp:Rating`, `xmp:Label`).
pub const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
/// Dublin Core (`dc:subject`, `dc:title`, `dc:description`).
pub const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
/// Media management (`xmpMM:DocumentID`, `xmpMM:InstanceID`).
pub const NS_XMPMM: &str = "http://ns.adobe.com/xap/1.0/mm/";
/// Develop settings (`crs:`).
pub const NS_CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
/// Hierarchical keywords (`lr:hierarchicalSubject`).
pub const NS_LR: &str = "http://ns.adobe.com/lightroom/1.0/";
/// The note namespace (`xmpNote:HasExtendedXMP`, a JPEG's Extended XMP GUID).
pub const NS_XMP_NOTE: &str = "http://ns.adobe.com/xmp/note/";

/// The prefix a new property of `uri` is written with when the file has none bound: the
/// conventional one, else `ns1`, `ns2`... (chosen in [`Packet::patch`]).
pub fn preferred_prefix(uri: &str) -> Option<&'static str> {
    Some(match uri {
        NS_RDF => "rdf",
        NS_XMP => "xmp",
        NS_DC => "dc",
        NS_XMPMM => "xmpMM",
        NS_CRS => "crs",
        NS_LR => "lr",
        _ => return None,
    })
}
