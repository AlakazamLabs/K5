//! JPEG: the XMP a JPEG holds in its APP1 marker segments, found by our own small segment
//! walker (XMP Part 3, 1.1.3).
//!
//! **The walk** ([`Jpeg::parse`]): the start-of-image marker, then marker segments, each a
//! marker (`FF xx`, any fill `FF` bytes before it) and a big-endian length that counts itself.
//! The walk stops at the first start-of-scan marker: the scan header, the entropy-coded data
//! and everything after them are never read, only kept. Every length is checked against the
//! bytes there are; anything else (no start-of-image, a missing marker, a length under 2 or
//! past the end, a marker that has no place before the scan, the end before a scan) is a typed
//! [`JpegError`], never a guess.
//!
//! **The XMP**: the standard XMP segment is the APP1 segment whose payload starts with the
//! namespace header [`XMP_HEADER`]; its rest is one XMP packet. Extended XMP
//! ([`Jpeg::extended`]) is a series of APP1 segments under [`EXTENDED_HEADER`], each with a
//! GUID, the full length and its chunk's offset; the chunks are put back together only for the
//! GUID the standard packet names (`xmpNote:HasExtendedXMP`), with no gap, no overlap and the
//! full length capped.
//!
//! **The write** ([`Jpeg::with_packet`]): only the standard XMP segment is replaced (or, in a
//! JPEG with none, one is put in after the start-of-image, the APP0 segments and an Exif APP1
//! segment that lead the file). Every other byte stays exactly as it was: the other segments
//! (Extended XMP among them), fill bytes, the scan and everything after it ([`Jpeg::kept`]). A
//! packet over the [`STANDARD_MAX`] bytes one segment holds is refused: Extended XMP is not
//! written.

use std::fmt;
use std::io::{self, Read};
use std::ops::Range;

/// The standard XMP segment's namespace header, at the start of an APP1 payload.
pub const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
/// An Extended XMP segment's namespace header, at the start of an APP1 payload.
pub const EXTENDED_HEADER: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
/// The most bytes of packet one standard XMP segment holds (XMP Part 3, 1.1.3.1).
pub const STANDARD_MAX: usize = 65_502;

/// The Exif APP1 payload's header.
const EXIF_HEADER: &[u8] = b"Exif\0\0";
const SOI: u8 = 0xd8;
const EOI: u8 = 0xd9;
const SOS: u8 = 0xda;
const APP0: u8 = 0xe0;
const APP1: u8 = 0xe1;
/// An Extended XMP chunk's header after the namespace: a 32-digit GUID, the full length and
/// the chunk's offset (both big-endian `u32`).
const EXTENDED_FIELDS: usize = 32 + 4 + 4;

/// Why a JPEG's segments or its XMP can't be read or written. Fixed text and byte offsets,
/// never the file's content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum JpegError {
    #[error("not a JPEG: no start-of-image marker")]
    NotJpeg,
    #[error("no marker at byte {at}")]
    NoMarker { at: usize },
    /// A marker with no place before the first scan (a stuffed zero, a second start of
    /// image, a restart or a marker without a length).
    #[error("marker 0x{marker:02X} at byte {at} has no place before the scan")]
    BadMarker { at: usize, marker: u8 },
    #[error("the segment at byte {at} has a length under 2")]
    BadLength { at: usize },
    #[error("the segment at byte {at} runs past the end of the file")]
    Truncated { at: usize },
    #[error("the file ends before its first scan")]
    NoScan,
    #[error("two standard XMP segments")]
    TwoStandard,
    #[error("malformed Extended XMP: {0}")]
    Extended(&'static str),
    #[error("Extended XMP of {bytes} bytes, over the limit of {limit}")]
    ExtendedTooBig { bytes: u64, limit: usize },
    /// The new packet doesn't fit in one segment; Extended XMP is not written.
    #[error(
        "the XMP packet is {bytes} bytes, over the {limit} one JPEG segment holds; \
         Extended XMP is not written"
    )]
    PacketTooBig { bytes: usize, limit: usize },
}

/// One marker segment before the first scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Its marker code (the byte after `FF`).
    pub marker: u8,
    /// The whole segment, with the fill bytes before its marker.
    pub range: Range<usize>,
    /// Where its marker's `FF` is (after any fill bytes).
    pub marker_at: usize,
    /// Its payload, after the length.
    pub data: Range<usize>,
}

/// A JPEG's marker segments up to its first scan, over the file's bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Jpeg<'a> {
    bytes: &'a [u8],
    /// The segments after the start-of-image marker, in file order. They tile the bytes from
    /// 2 to [`Jpeg::scan`].
    pub segments: Vec<Segment>,
    /// Where the first scan's marker is (with the fill bytes before it): from here on, every
    /// byte is kept as it is.
    pub scan: usize,
}

impl fmt::Debug for Jpeg<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Jpeg")
            .field("len", &self.bytes.len())
            .field("segments", &self.segments)
            .field("scan", &self.scan)
            .finish()
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

impl<'a> Jpeg<'a> {
    /// Walk `bytes`' marker segments up to the first scan.
    pub fn parse(bytes: &'a [u8]) -> Result<Jpeg<'a>, JpegError> {
        let b = bytes;
        if b.len() < 2 || b[0] != 0xff || b[1] != SOI {
            return Err(JpegError::NotJpeg);
        }
        let mut segments = Vec::new();
        let mut at = 2;
        loop {
            let start = at;
            match b.get(at) {
                None => return Err(JpegError::NoScan),
                Some(0xff) => {}
                Some(_) => return Err(JpegError::NoMarker { at }),
            }
            // fill bytes: every FF but the last is one
            while b.get(at + 1) == Some(&0xff) {
                at += 1;
            }
            let marker_at = at;
            let Some(&marker) = b.get(at + 1) else {
                return Err(JpegError::NoScan);
            };
            match marker {
                SOS => {
                    return Ok(Jpeg {
                        bytes,
                        segments,
                        scan: start,
                    })
                }
                EOI => return Err(JpegError::NoScan),
                0x00 | 0x01 | SOI | 0xd0..=0xd7 => {
                    return Err(JpegError::BadMarker {
                        at: marker_at,
                        marker,
                    })
                }
                _ => {}
            }
            let len_at = marker_at + 2;
            let Some(l) = b.get(len_at..len_at + 2) else {
                return Err(JpegError::Truncated { at: marker_at });
            };
            let len = usize::from(u16::from_be_bytes([l[0], l[1]]));
            if len < 2 {
                return Err(JpegError::BadLength { at: marker_at });
            }
            let end = len_at + len;
            if end > b.len() {
                return Err(JpegError::Truncated { at: marker_at });
            }
            segments.push(Segment {
                marker,
                range: start..end,
                marker_at,
                data: len_at + 2..end,
            });
            at = end;
        }
    }

    /// The bytes walked.
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// A segment's payload.
    pub fn data(&self, s: &Segment) -> &'a [u8] {
        &self.bytes[s.data.clone()]
    }

    fn is_standard(&self, s: &Segment) -> bool {
        s.marker == APP1 && self.data(s).starts_with(XMP_HEADER)
    }

    /// The standard XMP segment's index in [`Jpeg::segments`], if there is one; two are
    /// refused.
    pub fn standard(&self) -> Result<Option<usize>, JpegError> {
        let mut found = None;
        for (i, s) in self.segments.iter().enumerate() {
            if self.is_standard(s) {
                if found.is_some() {
                    return Err(JpegError::TwoStandard);
                }
                found = Some(i);
            }
        }
        Ok(found)
    }

    /// The standard XMP packet's bytes (after the namespace header), if there is one.
    pub fn standard_packet(&self) -> Result<Option<&'a [u8]>, JpegError> {
        Ok(self
            .standard()?
            .map(|i| &self.data(&self.segments[i])[XMP_HEADER.len()..]))
    }

    /// The Extended XMP whose GUID is `guid` (the standard packet's `xmpNote:HasExtendedXMP`),
    /// put back together from its chunks in any order. Every chunk must name the same full
    /// length, at most `max`; the chunks must cover it from offset 0 with no gap and no
    /// overlap. Segments under another GUID are not this packet's: they are skipped (and kept
    /// by a write).
    pub fn extended(&self, guid: &str, max: usize) -> Result<Vec<u8>, JpegError> {
        let g = guid.as_bytes();
        if g.len() != 32 || !g.iter().all(u8::is_ascii_hexdigit) {
            return Err(JpegError::Extended(
                "xmpNote:HasExtendedXMP is not a 32-digit GUID",
            ));
        }
        let mut full: Option<u32> = None;
        let mut chunks: Vec<(u32, &[u8])> = Vec::new();
        for s in &self.segments {
            let d = self.data(s);
            if s.marker != APP1 || !d.starts_with(EXTENDED_HEADER) {
                continue;
            }
            let rest = &d[EXTENDED_HEADER.len()..];
            if rest.len() < EXTENDED_FIELDS {
                return Err(JpegError::Extended("a segment shorter than its header"));
            }
            if !rest[..32].iter().all(u8::is_ascii_hexdigit) {
                return Err(JpegError::Extended("a segment's GUID is not 32 hex digits"));
            }
            if rest[..32] != *g {
                continue;
            }
            let len = be32(&rest[32..36]);
            let off = be32(&rest[36..40]);
            match full {
                None => full = Some(len),
                Some(f) if f != len => {
                    return Err(JpegError::Extended(
                        "the chunks name different full lengths",
                    ))
                }
                Some(_) => {}
            }
            chunks.push((off, &rest[EXTENDED_FIELDS..]));
        }
        let Some(full) = full else {
            return Err(JpegError::Extended(
                "no segment holds the GUID the standard packet names",
            ));
        };
        if u64::from(full) > max as u64 {
            return Err(JpegError::ExtendedTooBig {
                bytes: u64::from(full),
                limit: max,
            });
        }
        let full = full as usize;
        chunks.sort_by_key(|(off, _)| *off);
        let mut out: Vec<u8> = Vec::with_capacity(full);
        for (off, chunk) in chunks {
            let off = off as usize;
            if chunk.is_empty() {
                return Err(JpegError::Extended("an empty chunk"));
            }
            if off < out.len() {
                return Err(JpegError::Extended("two chunks overlap"));
            }
            if off > out.len() {
                return Err(JpegError::Extended("a gap between chunks"));
            }
            if out.len() + chunk.len() > full {
                return Err(JpegError::Extended("a chunk runs past the full length"));
            }
            out.extend_from_slice(chunk);
        }
        if out.len() != full {
            return Err(JpegError::Extended("the chunks end before the full length"));
        }
        Ok(out)
    }

    /// Where a new standard XMP segment goes in a JPEG with none: after the start of image,
    /// the APP0 segments and an Exif APP1 segment that lead the file.
    fn insert_at(&self) -> usize {
        let mut at = 2;
        for s in &self.segments {
            let exif = s.marker == APP1 && self.data(s).starts_with(EXIF_HEADER);
            if s.marker == APP0 || exif {
                at = s.range.end;
            } else {
                break;
            }
        }
        at
    }

    /// The file with `packet` as its standard XMP packet: the standard XMP segment replaced
    /// (its fill bytes kept), or a new one put in after the start of image, the APP0 segments
    /// and an Exif APP1 segment that lead the file. Every other byte is as it was. A packet
    /// over [`STANDARD_MAX`] is refused ([`JpegError::PacketTooBig`]).
    pub fn with_packet(&self, packet: &[u8]) -> Result<Vec<u8>, JpegError> {
        if packet.len() > STANDARD_MAX {
            return Err(JpegError::PacketTooBig {
                bytes: packet.len(),
                limit: STANDARD_MAX,
            });
        }
        let len = 2 + XMP_HEADER.len() + packet.len();
        let len16 = u16::try_from(len).map_err(|_| JpegError::PacketTooBig {
            bytes: packet.len(),
            limit: STANDARD_MAX,
        })?;
        let (cut, resume) = match self.standard()? {
            Some(i) => {
                let s = &self.segments[i];
                (s.marker_at, s.range.end)
            }
            None => {
                let at = self.insert_at();
                (at, at)
            }
        };
        let b = self.bytes;
        let mut out = Vec::with_capacity(b.len() + len + 2);
        out.extend_from_slice(&b[..cut]);
        out.extend_from_slice(&[0xff, APP1]);
        out.extend_from_slice(&len16.to_be_bytes());
        out.extend_from_slice(XMP_HEADER);
        out.extend_from_slice(packet);
        out.extend_from_slice(&b[resume..]);
        Ok(out)
    }

    /// Every byte a write keeps, in order: the start of image, each segment but the standard
    /// XMP one (whose fill bytes are kept, when it has some), and everything from the scan on.
    /// Two versions of a file whose writes kept everything have equal lists.
    pub fn kept(&self) -> Vec<&'a [u8]> {
        let b = self.bytes;
        let mut out = vec![&b[..2]];
        for s in &self.segments {
            if self.is_standard(s) {
                if s.marker_at > s.range.start {
                    out.push(&b[s.range.start..s.marker_at]);
                }
            } else {
                out.push(&b[s.range.clone()]);
            }
        }
        out.push(&b[self.scan..]);
        out
    }
}

enum Step {
    Got,
    End,
    Over,
}

/// Read `n` more bytes of `src` onto `out`, unless that makes more than `max`; fewer at the
/// end of the input.
fn more(src: &mut dyn Read, out: &mut Vec<u8>, n: usize, max: usize) -> io::Result<Step> {
    if out.len().saturating_add(n) > max {
        return Ok(Step::Over);
    }
    let start = out.len();
    out.resize(start + n, 0);
    let mut filled = 0;
    while filled < n {
        match src.read(&mut out[start + filled..]) {
            Ok(0) => {
                out.truncate(start + filled);
                return Ok(Step::End);
            }
            Ok(k) => filled += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Step::Got)
}

/// A JPEG's bytes from `src` up to its first scan's marker (`FF DA`, included), and no
/// further: all [`Jpeg::parse`] needs to read its XMP, however large the image. `None` when
/// that is more than `max` bytes. Input that isn't a well-formed JPEG is read only as far as
/// its shape goes; [`Jpeg::parse`] then refuses it.
pub fn read_head(src: &mut dyn Read, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut out = Vec::new();
    macro_rules! get {
        ($n:expr) => {
            match more(src, &mut out, $n, max)? {
                Step::Got => {}
                Step::End => return Ok(Some(out)),
                Step::Over => return Ok(None),
            }
        };
    }
    get!(2);
    if out[..] != [0xff, SOI] {
        return Ok(Some(out));
    }
    loop {
        get!(1);
        if out[out.len() - 1] != 0xff {
            return Ok(Some(out));
        }
        loop {
            get!(1);
            if out[out.len() - 1] != 0xff {
                break;
            }
        }
        let marker = out[out.len() - 1];
        if matches!(marker, SOS | EOI | 0x00 | 0x01 | SOI | 0xd0..=0xd7) {
            return Ok(Some(out));
        }
        get!(2);
        let n = out.len();
        let len = usize::from(u16::from_be_bytes([out[n - 2], out[n - 1]]));
        if len < 2 {
            return Ok(Some(out));
        }
        get!(len - 2);
    }
}
