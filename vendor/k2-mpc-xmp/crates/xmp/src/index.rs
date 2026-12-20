//! The index: sidecars and JPEGs in the kit's structure index, and which image each sidecar
//! belongs to.
//!
//! - [`crate::pack::XmpPack`] is the kit's `BlobPack` for one sidecar or JPEG: [`index_file`]
//!   reads a version into a `photo` node with its children, `keyword` and `keyword_path` (one
//!   per member), `develop` (one per understood develop unit: a coupled group, or one control)
//!   and `namespace` (one per carried namespace, by URI only: its values are withheld). A
//!   JPEG's XMP ([`crate::file`]) gives the same nodes as a sidecar with the same units.
//! - [`index_folder`] reads a folder's sidecars (or JPEGs) into one draft: a `folder` node and
//!   a `photo` node per file, keyed by the file's path, with the same data.
//! - [`pair`]: which sidecar goes with which image, under both naming styles.
//!
//! **What a photo node holds** ([`photo_node`]): attrs `rating`, `label`, `keywords` (joined,
//! cut to the kit's limit), `keyword_count`, `title` and `caption` (the default language),
//! `process_version`, `develop` (the controls set, `name=value`), `crop` (`yes`/`no`) and
//! `raw_file`; flags `already_applied` and `unknown_process`; weak IDs `document_id` and
//! `raw_file`. Its record digest covers the understood units; its content digest every unit
//! but the save stamps ([`crate::model::Fingerprint`]).

use std::collections::BTreeMap;

use k2_mpc_base::index::{
    cut_text, Attrs, Digest, DraftNode, IndexDraft, IndexLimits, IndexRefused, IndexVerbs,
    INDEX_ATTR_VALUE_MAX, INDEX_NAME_MAX,
};

use crate::develop;
use crate::file::{FileError, XmpFile};
use crate::model::{class, hex, Class, Fingerprint, MergeUnit, Model, Unit};
use crate::xmp::{Limits, ReadError, NS_CRS, NS_DC, NS_LR, NS_XMP};

/// The pack's name in the index's key.
pub const PACK: &str = "xmp";
/// The reader's output format: bump when what a file reads to changes.
pub const FORMAT: u32 = 1;
/// The index verbs' names.
pub const VERBS: IndexVerbs = IndexVerbs::new(
    "sidecar list",
    "sidecar show",
    "sidecar diff",
    "sidecar blame",
    None,
);

/// A reader's refusal as the kit's: fixed text, nothing from the file.
fn refusal(e: FileError) -> IndexRefused {
    match e {
        FileError::Read(ReadError::NoRdf) | FileError::Tiff => IndexRefused::Unsupported,
        e => IndexRefused::Unreadable { why: e.to_string() },
    }
}

fn attr(s: &str) -> String {
    cut_text(s, INDEX_ATTR_VALUE_MAX as u32).0.to_owned()
}

fn name(s: &str) -> String {
    cut_text(s, INDEX_NAME_MAX as u32).0.to_owned()
}

fn short(s: &str) -> String {
    hex(Digest::of(s.as_bytes()).as_bytes())[..16].to_owned()
}

/// The `develop` summary: each control the packet sets, `name=value`, in table order.
pub fn develop_summary(m: &Model) -> String {
    develop::CONTROLS
        .iter()
        .filter_map(|c| m.text(NS_CRS, c.field).map(|v| format!("{}={v}", c.name)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A photo node for `m` (no parent, no key).
pub fn photo_node(m: &Model) -> DraftNode {
    let fp = Fingerprint::of(m);
    let raw = fp.raw_file_name.clone();
    let mut node = DraftNode::new(
        "photo",
        name(raw.as_deref().unwrap_or("photo")),
        fp.understood,
    );
    node.content = Some(fp.content);
    let a = &mut node.attrs;
    if let Some(r) = m.text(NS_XMP, "Rating") {
        a.insert("rating".into(), attr(r));
    }
    if let Some(l) = m.label() {
        a.insert("label".into(), attr(l));
    }
    let kws = m.keywords();
    a.insert("keyword_count".into(), kws.len().to_string());
    if !kws.is_empty() {
        a.insert("keywords".into(), attr(&kws.join(", ")));
    }
    if let Some(t) = m.lang(NS_DC, "title", "x-default") {
        a.insert("title".into(), attr(t));
    }
    if let Some(t) = m.lang(NS_DC, "description", "x-default") {
        a.insert("caption".into(), attr(t));
    }
    if let Some(pv) = m.process_version() {
        a.insert("process_version".into(), attr(pv));
        if !develop::PROCESS_VERSIONS.contains(&pv) {
            node.flags.insert("unknown_process".into());
        }
    }
    let dev = develop_summary(m);
    if !dev.is_empty() {
        a.insert("develop".into(), attr(&dev));
    }
    let crop = m
        .text(NS_CRS, "HasCrop")
        .is_some_and(|t| t.eq_ignore_ascii_case("true"));
    a.insert("crop".into(), if crop { "yes" } else { "no" }.into());
    if let Some(r) = &raw {
        a.insert("raw_file".into(), attr(r));
        node.weak.insert("raw_file".into(), attr(r));
    }
    if let Some(d) = &fp.document_id {
        node.weak.insert("document_id".into(), attr(d));
    }
    if m.already_applied() {
        node.flags.insert("already_applied".into());
    }
    node
}

/// One version of a sidecar or a JPEG ([`XmpFile`]) into a draft under the kit's `limits`:
/// the photo, then its keywords, develop units and carried namespaces. The same units give
/// the same nodes whichever file holds them; a JPEG without XMP is a photo with none.
pub fn index_file(
    bytes: &[u8],
    reader: &Limits,
    limits: &IndexLimits,
) -> Result<IndexDraft, IndexRefused> {
    let file = XmpFile::read(bytes, reader).map_err(refusal)?;
    let m = file.model();
    let mut draft = IndexDraft::new("xmp-1");
    draft.nodes.push(photo_node(&m));
    let child = |kind: &str, n: &str, key: String, record: &str| {
        let mut node = DraftNode::new(kind, name(n), Digest::of(record.as_bytes()));
        node.key = Some(key);
        node.parent = Some(0);
        node
    };
    for kw in m.keywords() {
        draft
            .nodes
            .push(child("keyword", kw, format!("@kw:{}", short(kw)), kw));
    }
    for p in m.members(NS_LR, "hierarchicalSubject") {
        draft
            .nodes
            .push(child("keyword_path", p, format!("@kp:{}", short(p)), p));
    }
    // develop units: a coupled group as one node, else one node per control
    let mut seen: Vec<MergeUnit> = Vec::new();
    for (k, _) in m.units.iter().filter(|(k, _)| k.ns == NS_CRS) {
        if class(&k.ns, k.name()) != Class::Understood {
            continue;
        }
        let u = MergeUnit::of(k);
        if seen.contains(&u) {
            continue;
        }
        seen.push(u.clone());
        let fields = m.in_unit(&u);
        let (label, key) = match &u {
            MergeUnit::Group(g) => ((*g).to_owned(), format!("@dv:{g}")),
            MergeUnit::Key(k) => {
                let n = develop::control_of_field(k.name())
                    .map_or(k.name(), |c| c.name)
                    .to_owned();
                (n, format!("@dv:{}", k.name()))
            }
        };
        let mut record = String::new();
        let mut attrs = Attrs::new();
        for (fk, fv) in &fields {
            let v = match fv {
                Unit::Text(t) => t.clone(),
                _ => "(a list)".to_owned(),
            };
            record.push_str(&format!("{}={v}\n", fk.name()));
            let ak = develop::control_of_field(fk.name())
                .map_or_else(|| snake(fk.name()), |c| c.name.to_owned());
            if !ak.is_empty() && ak.len() <= k2_mpc_base::index::INDEX_ATTR_KEY_MAX {
                attrs.insert(ak, attr(&v));
            }
        }
        let mut node = child("develop", &label, key, &record);
        node.attrs = attrs;
        draft.nodes.push(node);
    }
    // carried namespaces, by URI only
    let mut carried: BTreeMap<&str, usize> = BTreeMap::new();
    for p in file.props() {
        if class(&p.ns, &p.name) == Class::Carried && p.ns != NS_CRS {
            *carried.entry(p.ns.as_str()).or_default() += 1;
        }
    }
    for (ns, n) in carried {
        let mut node = child("namespace", ns, format!("@ns:{}", short(ns)), ns);
        node.attrs.insert("properties".into(), n.to_string());
        draft.nodes.push(node);
    }
    check_count(&draft, limits)?;
    Ok(draft)
}

/// A field name as an attribute name: `WhiteBalance` is `white_balance`, `ToneCurvePV2012Red`
/// is `tone_curve_pv2012_red` (lower case, digits and `_` only).
fn snake(field: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in field.chars() {
        if c.is_ascii_uppercase() {
            if prev_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = false;
        } else if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            prev_lower = true;
        }
    }
    out
}

fn check_count(draft: &IndexDraft, limits: &IndexLimits) -> Result<(), IndexRefused> {
    if draft.nodes.len() as u64 > u64::from(limits.max_nodes) {
        return Err(IndexRefused::TooManyNodes {
            count: draft.nodes.len() as u64,
            limit: limits.max_nodes,
        });
    }
    Ok(())
}

/// A folder's sidecars (path relative to the folder, bytes) into one draft: a `folder` node
/// and a `photo` node per sidecar, in path order, keyed `@ph:<digest of the path>`. A sidecar
/// that can't be read is a photo node flagged `unreadable`, with the reader's reason (fixed
/// text) in `why`.
pub fn index_folder(
    sidecars: &[(String, Vec<u8>)],
    reader: &Limits,
    limits: &IndexLimits,
) -> Result<IndexDraft, IndexRefused> {
    let mut draft = IndexDraft::new("xmp-folder-1");
    draft
        .nodes
        .push(DraftNode::new("folder", ".", Digest::of(b"folder")));
    let mut order: Vec<&(String, Vec<u8>)> = sidecars.iter().collect();
    order.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, bytes) in order {
        let mut node = match XmpFile::read(bytes, reader) {
            Ok(f) => photo_node(&f.model()),
            Err(e) => {
                let mut n = DraftNode::new("photo", "", Digest::of(bytes));
                n.flags.insert("unreadable".into());
                n.attrs.insert("why".into(), attr(&e.to_string()));
                n
            }
        };
        node.name = name(path);
        node.key = Some(format!("@ph:{}", short(path)));
        node.parent = Some(0);
        draft.nodes.push(node);
        check_count(&draft, limits)?;
    }
    draft
        .attrs
        .insert("photos".into(), sidecars.len().to_string());
    Ok(draft)
}

/// Raw and image extensions a sidecar may belong to (lower case). Raw first in a stem.
pub const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "fff", "iiq", "kdc", "mos", "mrw",
    "nef", "nrw", "orf", "pef", "raf", "rw2", "rwl", "sr2", "srf", "srw", "x3f",
];
/// Rendered image extensions (lower case).
pub const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "tif", "tiff", "heic", "heif", "png", "psd", "psb", "avif", "jxl", "webp",
];

/// How a sidecar is named after its image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Naming {
    /// `IMG_0001.xmp`: the image's stem.
    Stem,
    /// `IMG_0001.CR3.xmp`: the image's whole name.
    Full,
}

/// One image and its sidecar, if it has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub image: String,
    pub sidecar: Option<(String, Naming)>,
}

/// What [`pair`] found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Paired {
    /// Every image, by name.
    pub photos: Vec<Pairing>,
    /// Sidecars no image claims: reported, never guessed.
    pub orphans: Vec<String>,
}

fn ext_of(name: &str) -> Option<String> {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())
}

fn stem_of(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Pairs the images among `names` (one folder's file names) with their sidecars.
///
/// A sidecar named after the whole image name (`IMG_0001.CR3.xmp`) belongs to that image. A
/// stem sidecar (`IMG_0001.xmp`) belongs to one image of that stem: a raw first, else the first
/// by name; the stem's other images have a sidecar only under their whole name, so a save for
/// one never lands in another's. Names compare case-insensitively for the `.xmp` extension.
pub fn pair(names: &[&str]) -> Paired {
    let sidecars: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| ext_of(n).as_deref() == Some("xmp"))
        .collect();
    let mut images: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| {
            ext_of(n).is_some_and(|e| {
                RAW_EXTENSIONS.contains(&e.as_str()) || IMAGE_EXTENSIONS.contains(&e.as_str())
            })
        })
        .collect();
    images.sort_unstable();
    let find = |want: &str| {
        sidecars
            .iter()
            .find(|s| stem_of(s) == want)
            .map(|s| (*s).to_owned())
    };
    let is_raw = |n: &str| ext_of(n).is_some_and(|e| RAW_EXTENSIONS.contains(&e.as_str()));
    let mut out = Paired::default();
    let mut used: Vec<String> = Vec::new();
    for img in &images {
        let stem = stem_of(img);
        let owner = images
            .iter()
            .filter(|o| stem_of(o) == stem)
            .find(|o| is_raw(o))
            .or_else(|| images.iter().find(|o| stem_of(o) == stem))
            .copied();
        let sidecar = if let Some(f) = find(img) {
            Some((f, Naming::Full))
        } else if owner == Some(*img) {
            find(stem).map(|s| (s, Naming::Stem))
        } else {
            None
        };
        if let Some((s, _)) = &sidecar {
            used.push(s.clone());
        }
        out.photos.push(Pairing {
            image: (*img).to_owned(),
            sidecar,
        });
    }
    let mut orphans: Vec<String> = sidecars
        .iter()
        .filter(|s| !used.iter().any(|u| u == *s))
        .map(|s| (*s).to_owned())
        .collect();
    orphans.sort_unstable();
    out.orphans = orphans;
    out
}
