//! A photo's XMP as a file holds it: a sidecar (the file is the packet) or a JPEG (the packet
//! in its APP1 segments, [`crate::jpeg`]). The index, the merge and the verbs read and write
//! through [`XmpFile`], so a unit is the same unit, with the same key and version, whichever
//! holds it.
//!
//! - **Reading** ([`XmpFile::read`]): the holder is told by the first bytes ([`sniff`]). A
//!   JPEG's model is its standard packet's units and its Extended XMP's, together, without
//!   `xmpNote:HasExtendedXMP` (XMP Part 3, 1.1.3.1); a property in both is refused. A JPEG
//!   without XMP reads as no units.
//! - **Writing** ([`XmpFile::write_model`]): one change per property whose units differ,
//!   patched into the packet ([`crate::xmp::Packet::patch`]); in a JPEG, only the standard XMP
//!   segment is replaced (or put in), and a property held in the Extended XMP is refused. The
//!   result is read back and checked: it reads as the units asked for, and a JPEG's other
//!   bytes are as they were.
//! - **Never written**: DNG, TIFF and other raw files ([`FileError::Dng`]). They are read and
//!   paired with their sidecars ([`crate::index::pair`]); their XMP is the sidecar's.
//! - **On disk** ([`write_atomic`]): a temporary file beside the target, synced, then renamed
//!   over it, so a failure never leaves the file replaced or cut short. [`write_target`] says
//!   which files may be written.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::index::RAW_EXTENSIONS;
use crate::jpeg::{Jpeg, JpegError};
use crate::model::{Key, Model, Path as UnitPath, Unit, KEYWORD_SETS};
use crate::xmp::{
    ArrayKind, Change, ItemValue, Limits, NewValue, Packet, Prop, ReadError, Value, WriteError,
    NS_XMP_NOTE,
};

/// What a file's first bytes say it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sniffed {
    /// `FF D8`: a JPEG.
    Jpeg,
    /// A TIFF header (`II*\0`, `MM\0*`, or BigTIFF's `II+\0`, `MM\0+`): a DNG, a TIFF, or a
    /// raw built on TIFF. Never written.
    Tiff,
    /// Anything else: read as a sidecar's text.
    Text,
}

/// What `bytes` are, by their first bytes.
pub fn sniff(bytes: &[u8]) -> Sniffed {
    if bytes.starts_with(&[0xff, 0xd8]) {
        Sniffed::Jpeg
    } else if [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"]
        .iter()
        .any(|m| bytes.starts_with(&m[..]))
    {
        Sniffed::Tiff
    } else {
        Sniffed::Text
    }
}

/// Which kind of file holds the XMP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// An XMP sidecar: the file is the packet.
    Sidecar,
    /// A JPEG: the packet is in its APP1 segments.
    Jpeg,
}

/// Why a file's XMP can't be read or written. Fixed text, never the file's content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FileError {
    /// The packet (a sidecar, or a JPEG's) can't be read.
    #[error(transparent)]
    Read(ReadError),
    #[error("the JPEG can't be read or written: {0}")]
    Jpeg(JpegError),
    /// A DNG, TIFF or raw built on TIFF read as a holder: its XMP is read from its sidecar.
    #[error("a DNG or TIFF file: its XMP is read from its sidecar")]
    Tiff,
    /// A write into a DNG, a TIFF or another raw file: never done.
    #[error("writes into DNG files are not allowed; use the sidecar")]
    Dng,
    /// A file that is neither a sidecar nor a JPEG (by its name, or its name and its content
    /// disagree): never written.
    #[error("not an XMP sidecar or a JPEG: never written")]
    NotWritable,
    #[error("a property is in both the standard and the Extended XMP")]
    Both,
    /// A change to a property the JPEG holds in its Extended XMP: writing Extended XMP is not
    /// done.
    #[error("a property held in the JPEG's Extended XMP: Extended XMP is not written")]
    InExtended,
    #[error("the XMP can't be written: {0}")]
    Write(WriteError),
    /// The written file didn't read back as it should: a bug, never written.
    #[error("the written file failed its check: {0}")]
    Check(&'static str),
}

/// A packet for a JPEG with no XMP yet: one empty description to add properties to.
const NEW_PACKET: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
<rdf:Description rdf:about=\"\"/>\n \
</rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>";

/// One file's XMP, read.
#[derive(Clone)]
pub struct XmpFile<'a> {
    bytes: &'a [u8],
    holder: Holder,
    jpeg: Option<Jpeg<'a>>,
    /// The packet: a sidecar's text, a JPEG's standard XMP. `None`: a JPEG with no XMP.
    packet: Option<Packet>,
    /// A JPEG's Extended XMP, put back together and read.
    extended: Option<Packet>,
}

impl fmt::Debug for XmpFile<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XmpFile")
            .field("holder", &self.holder)
            .field("len", &self.bytes.len())
            .field("packet", &self.packet.is_some())
            .field("extended", &self.extended.is_some())
            .finish()
    }
}

fn has_extended(p: &Packet) -> Option<&Prop> {
    p.get(NS_XMP_NOTE, "HasExtendedXMP")
}

impl<'a> XmpFile<'a> {
    /// Read `bytes` under `limits`: a JPEG, or else a sidecar. A DNG or TIFF is refused
    /// ([`FileError::Tiff`]).
    pub fn read(bytes: &'a [u8], limits: &Limits) -> Result<XmpFile<'a>, FileError> {
        match sniff(bytes) {
            Sniffed::Tiff => Err(FileError::Tiff),
            Sniffed::Jpeg => Self::read_jpeg(bytes, limits),
            Sniffed::Text => Ok(XmpFile {
                bytes,
                holder: Holder::Sidecar,
                jpeg: None,
                packet: Some(Packet::parse(bytes, limits).map_err(FileError::Read)?),
                extended: None,
            }),
        }
    }

    fn read_jpeg(bytes: &'a [u8], limits: &Limits) -> Result<XmpFile<'a>, FileError> {
        let j = Jpeg::parse(bytes).map_err(FileError::Jpeg)?;
        let packet = match j.standard_packet().map_err(FileError::Jpeg)? {
            Some(b) => Some(Packet::parse(b, limits).map_err(FileError::Read)?),
            None => None,
        };
        let mut extended = None;
        if let Some(p) = &packet {
            if let Some(prop) = has_extended(p) {
                let Value::Text(guid) = &prop.value else {
                    return Err(FileError::Jpeg(JpegError::Extended(
                        "xmpNote:HasExtendedXMP is not a 32-digit GUID",
                    )));
                };
                let ext = j
                    .extended(guid, limits.max_bytes)
                    .map_err(FileError::Jpeg)?;
                let e = Packet::parse(&ext, limits).map_err(FileError::Read)?;
                if e.props.iter().any(|q| p.get(&q.ns, &q.name).is_some()) {
                    return Err(FileError::Both);
                }
                extended = Some(e);
            }
        }
        Ok(XmpFile {
            bytes,
            holder: Holder::Jpeg,
            jpeg: Some(j),
            packet,
            extended,
        })
    }

    /// Which kind of file it is.
    pub fn holder(&self) -> Holder {
        self.holder
    }

    /// The bytes read.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// The packet: a sidecar's, or a JPEG's standard XMP (`None`: a JPEG with no XMP).
    pub fn packet(&self) -> Option<&Packet> {
        self.packet.as_ref()
    }

    /// A JPEG's Extended XMP, when it has some.
    pub fn extended(&self) -> Option<&Packet> {
        self.extended.as_ref()
    }

    /// A JPEG's segments.
    pub fn jpeg(&self) -> Option<&Jpeg<'a>> {
        self.jpeg.as_ref()
    }

    /// Every top-level property, the Extended XMP's after the standard packet's; without
    /// `xmpNote:HasExtendedXMP` when the Extended XMP was read.
    pub fn props(&self) -> impl Iterator<Item = &Prop> {
        let joined = self.extended.is_some();
        self.packet
            .iter()
            .flat_map(|p| p.props.iter())
            .filter(move |q| !(joined && q.ns == NS_XMP_NOTE && q.name == "HasExtendedXMP"))
            .chain(self.extended.iter().flat_map(|e| e.props.iter()))
    }

    /// The units: the packet's, with a JPEG's Extended XMP joined to them.
    pub fn model(&self) -> Model {
        let mut m = self.packet.as_ref().map(Model::of).unwrap_or_default();
        if let Some(e) = &self.extended {
            m.units.remove(&Key::prop(NS_XMP_NOTE, "HasExtendedXMP"));
            m.units.extend(Model::of(e).units);
        }
        m
    }

    /// Whether the property `ns` `name` is held in a JPEG's Extended XMP (never written).
    pub fn in_extended(&self, ns: &str, name: &str) -> bool {
        self.extended
            .as_ref()
            .is_some_and(|e| e.get(ns, name).is_some())
    }

    /// The file with its XMP brought from `now` (this file's [`XmpFile::model`]) to `want`:
    /// one change per property whose units differ, patched into the packet; in a JPEG, only
    /// the standard XMP segment changes (a JPEG without XMP gets one). Checked: the result
    /// reads back as `want` exactly, and a JPEG's other bytes are byte-identical.
    pub fn write_model(
        &self,
        now: &Model,
        want: &Model,
        limits: &Limits,
    ) -> Result<Vec<u8>, FileError> {
        let mut props: BTreeSet<(String, String)> = BTreeSet::new();
        for k in now.units.keys().chain(want.units.keys()) {
            if now.get(k) != want.get(k) {
                props.insert((k.ns.clone(), k.name().to_owned()));
            }
        }
        if props.is_empty() {
            return Ok(self.bytes.to_vec());
        }
        if props.iter().any(|(ns, name)| self.in_extended(ns, name)) {
            return Err(FileError::InExtended);
        }
        let fresh;
        let p = match &self.packet {
            Some(p) => p,
            None => {
                fresh = Packet::parse(NEW_PACKET.as_bytes(), limits).map_err(FileError::Read)?;
                &fresh
            }
        };
        let mut changes = Vec::with_capacity(props.len());
        for (ns, name) in &props {
            changes.push(
                change_for(p, want, ns, name)
                    .ok_or(FileError::Check("a unit the writer can't write"))?,
            );
        }
        let packet = p.patch(&changes, limits).map_err(FileError::Write)?;
        let out = match &self.jpeg {
            None => packet,
            Some(j) => j.with_packet(&packet).map_err(FileError::Jpeg)?,
        };
        let back = XmpFile::read(&out, limits)
            .map_err(|_| FileError::Check("the written file can't be read"))?;
        if back.holder != self.holder || back.model() != *want {
            return Err(FileError::Check("the written file reads back otherwise"));
        }
        if let (Some(a), Some(b)) = (&self.jpeg, &back.jpeg) {
            if a.kept() != b.kept() {
                return Err(FileError::Check("a byte outside the XMP changed"));
            }
        }
        Ok(out)
    }
}

/// Refuse a write into `bytes` that are a DNG or a TIFF ([`FileError::Dng`]).
pub fn writable(bytes: &[u8]) -> Result<(), FileError> {
    match sniff(bytes) {
        Sniffed::Tiff => Err(FileError::Dng),
        _ => Ok(()),
    }
}

/// The holder a file on disk may be written as, by its name: `.xmp` a sidecar; `.jpg`,
/// `.jpeg` or `.jpe` a JPEG (case aside). A DNG, a TIFF or any raw file is
/// [`FileError::Dng`]; anything else [`FileError::NotWritable`].
pub fn write_target(path: &Path) -> Result<Holder, FileError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "xmp" => Ok(Holder::Sidecar),
        "jpg" | "jpeg" | "jpe" => Ok(Holder::Jpeg),
        "tif" | "tiff" => Err(FileError::Dng),
        e if RAW_EXTENSIONS.contains(&e) => Err(FileError::Dng),
        _ => Err(FileError::NotWritable),
    }
}

/// Write `bytes` to `path` atomically: a temporary file in the same folder (so the rename
/// stays on one file system), written, given the target's permissions and synced, then
/// renamed over `path`. On any failure the temporary file is removed and `path` is as it was.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static N: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    let tmp = dir.join(format!(
        ".{}.xmp-write-{}-{}",
        name.to_string_lossy(),
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fn put(tmp: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(tmp)?;
        f.write_all(bytes)?;
        if let Ok(meta) = fs::metadata(path) {
            f.set_permissions(meta.permissions())?;
        }
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, path)
    }
    match put(&tmp, path, bytes) {
        Ok(()) => {
            // the rename made durable, where the platform can sync a folder
            if let Ok(d) = File::open(dir) {
                let _ = d.sync_all();
            }
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The change that brings property `ns` `name` of `p` to its units in `want`; `None` when
/// the units can't be written (a whole value).
pub(crate) fn change_for(p: &Packet, want: &Model, ns: &str, name: &str) -> Option<Change> {
    let units: Vec<(&Key, &Unit)> = want.of_prop(ns, name).collect();
    let set = |value| Change::Set {
        ns: ns.to_owned(),
        name: name.to_owned(),
        value,
    };
    if units.is_empty() {
        return Some(Change::Remove {
            ns: ns.to_owned(),
            name: name.to_owned(),
        });
    }
    if let [(k, u)] = units.as_slice() {
        if let UnitPath::Prop(_) = k.path {
            return match u {
                Unit::Text(t) => Some(set(NewValue::Text(t.clone()))),
                _ => None,
            };
        }
    }
    let members: Vec<&str> = units
        .iter()
        .filter_map(|(k, _)| match &k.path {
            UnitPath::Member(_, i) => Some(i.as_str()),
            _ => None,
        })
        .collect();
    let langs: Vec<(&str, &str)> = units
        .iter()
        .filter_map(|(k, u)| match (&k.path, u) {
            (UnitPath::Lang(_, l), Unit::Text(t)) => Some((l.as_str(), t.as_str())),
            _ => None,
        })
        .collect();
    // the file's own order first, new entries after
    let order: Vec<(Option<String>, String)> = match p.get(ns, name).map(|x| &x.value) {
        Some(Value::Array { items, .. }) => items
            .iter()
            .filter_map(|i| match &i.value {
                ItemValue::Text(t) => Some((i.lang.clone(), t.clone())),
                ItemValue::Complex(_) => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if members.len() == units.len() && KEYWORD_SETS.contains(&(ns, name)) {
        let mut items: Vec<String> = Vec::new();
        for (_, t) in &order {
            if members.contains(&t.as_str()) && !items.contains(t) {
                items.push(t.clone());
            }
        }
        for m in members {
            if !items.iter().any(|i| i == m) {
                items.push(m.to_owned());
            }
        }
        return Some(set(NewValue::Array {
            kind: ArrayKind::Bag,
            items: items.into_iter().map(|i| (None, i)).collect(),
        }));
    }
    if langs.len() == units.len() {
        let mut items: Vec<(Option<String>, String)> = Vec::new();
        for (l, _) in &order {
            if let Some((l, t)) = langs.iter().find(|(x, _)| Some(*x) == l.as_deref()) {
                items.push((Some((*l).to_owned()), (*t).to_owned()));
            }
        }
        let mut new: Vec<&(&str, &str)> = langs
            .iter()
            .filter(|(l, _)| !items.iter().any(|(x, _)| x.as_deref() == Some(*l)))
            .collect();
        // a new default language goes first, as XMP asks
        new.sort_by_key(|(l, _)| *l != "x-default");
        if new.first().is_some_and(|(l, _)| *l == "x-default") {
            let (l, t) = new.remove(0);
            items.insert(0, (Some((*l).to_owned()), (*t).to_owned()));
        }
        for (l, t) in new {
            items.push((Some((*l).to_owned()), (*t).to_owned()));
        }
        return Some(set(NewValue::Array {
            kind: ArrayKind::Alt,
            items,
        }));
    }
    None
}
