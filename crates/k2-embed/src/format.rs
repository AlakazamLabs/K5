//! Versioned helper-set payload formats stored inside the Mach-O
//! `__K2EMBED,__payload` section: `K2_EMBED_V1` (the fixed pair) and
//! `K2_EMBED_V2` (a named helper set).
//!
//! The first 12 bytes are the magic, and the magic names the format. A reader
//! dispatches on it ([`decode_helpers`]) and refuses, loudly, a magic it does
//! not know, a `K2_EMBED_V<n>` it does not know, or a version field that does
//! not match the magic. It never reinterprets one format as another.
//!
//! The packer ([`encode_helpers`]) writes V1 when the set is exactly
//! {`k2-ptyd`, `k2-export`}, so signers and checkers that only know V1 keep
//! reading those builds, and V2 only when the set holds any other helper.
//!
//! # `K2_EMBED_V1` (the fixed pair)
//!
//! All integers little-endian.
//!
//! - Header (32 bytes, 16-byte aligned):
//!   - `0..12`:  magic `b"K2_EMBED_V1\0"`
//!   - `12..16`: version (`u32 = 1`)
//!   - `16..20`: flags (`u32 = 0`)
//!   - `20..24`: entry_count (`u32 = 2`)
//!   - `24..32`: total_len (`u64`, exact byte length of the blob)
//!
//! - Entries (each starts on a 16-byte boundary; `k2-ptyd` first):
//!   - `+0..4`:   kind (`u32`: `1` = `k2-ptyd`, `2` = `k2-export`)
//!   - `+4..8`:   reserved (`u32 = 0`)
//!   - `+8..16`:  payload_len (`u64`, strictly `> 4096`)
//!   - `+16..80`: sha256_hex (`[u8; 64]`, lowercase ASCII hex of payload)
//!   - `+80..80+payload_len`: raw signed Mach-O payload bytes (16-byte aligned)
//!   - trailing zero padding to the next 16-byte boundary (0..15 bytes)
//!
//! A V1 payload reads as the helper set {`k2-ptyd`, `k2-export`}.
//!
//! # `K2_EMBED_V2` (a named helper set)
//!
//! All integers little-endian.
//!
//! - Header (96 bytes):
//!   - `0..12`:  magic `b"K2_EMBED_V2\0"`
//!   - `12..16`: version (`u32 = 2`)
//!   - `16..20`: flags (`u32 = 0`)
//!   - `20..24`: entry_count (`u32`, `1..=`[`MAX_ENTRIES_V2`])
//!   - `24..32`: total_len (`u64`, exact byte length of the blob,
//!     at most [`MAX_TOTAL_LEN_V2`])
//!   - `32..96`: manifest_sha256_hex (`[u8; 64]`, lowercase ASCII hex of the
//!     SHA-256 of header bytes `0..32` followed by every entry's 112-byte
//!     entry header, in order)
//!
//! - Entries (each starts on a 16-byte boundary), sorted by name in strictly
//!   ascending byte order (so there is one encoding per set, and no duplicates):
//!   - `+0..4`:    name_len (`u32`, `1..=`[`NAME_FIELD_LEN`])
//!   - `+4..8`:    reserved (`u32 = 0`)
//!   - `+8..16`:   payload_len (`u64`, strictly `> 4096`)
//!   - `+16..80`:  sha256_hex (`[u8; 64]`, lowercase ASCII hex of payload)
//!   - `+80..112`: name (`[u8; 32]`: `name_len` bytes of `[a-z][a-z0-9-]*`,
//!     then zeros)
//!   - `+112..112+payload_len`: raw signed Mach-O payload bytes
//!   - trailing zero padding to the next 16-byte boundary (0..15 bytes)
//!
//! Entries are laid end to end from offset 96, so ranges cannot overlap;
//! the last entry's padding must end exactly at total_len (no trailing bytes).
//!
//! A reader checks, in order: the header and every entry header's structure
//! (bounds, names, order, lengths, padding, no trailing bytes), then the
//! manifest digest, then every payload's digest. It returns nothing unless
//! all of them hold.
//!
//! ## Trust model (V2)
//!
//! - **The manifest digest covers the set and the names:** the header (entry
//!   count, total length) and every entry header (name, payload length,
//!   payload digest). Swapping two payloads between names, renaming one, or
//!   adding or dropping a helper fails the manifest check, in any verify,
//!   signed or not.
//! - **The entry digests cover the bytes:** each payload against its own
//!   SHA-256. These stay per entry because `k2sign.py` finds embedded helpers
//!   by them.
//! - **codesign covers the whole section on signed releases.** Both digests
//!   are unkeyed: they catch corruption and any edit that doesn't also
//!   recompute them, not a deliberate forger. Authenticity is the outer
//!   signature's (Apple codesign over the daemon, which seals
//!   `__K2EMBED,__payload`), plus callers pinning the helpers they expect.
//!
//! V1 has no manifest: its two entries are fixed kinds, and its trust model is
//! its own (entry digests plus codesign).
//!
//! # Both versions
//!
//! Storing the raw signed Mach-O bytes alongside their lowercase 64-byte ASCII
//! hex SHA-256 preserves compatibility with `scripts/k2sign/k2sign.py`
//! (`embedded_signed_machos`, which finds every signed Mach-O whose hex digest
//! the file carries, in either version) and `scripts/linux-ptyd-embed.sh`
//! checks. A `k2-export` carrying the test-hostile marker is refused in both.

use std::fmt;

use sha2::{Digest, Sha256};

/// Magic bytes identifying a `K2_EMBED_V1` payload.
pub const MAGIC_V1: &[u8; 12] = b"K2_EMBED_V1\0";
/// Format version for `K2_EMBED_V1`.
pub const VERSION_V1: u32 = 1;
/// Exact entry count required in `K2_EMBED_V1` (`k2-ptyd` + `k2-export`).
pub const ENTRY_COUNT_V1: u32 = 2;
/// Fixed header size in bytes (multiple of 16).
pub const HEADER_LEN: usize = 32;
/// Fixed per-entry header size in bytes (multiple of 16).
pub const ENTRY_HEADER_LEN: usize = 80;
/// Alignment for entries and embedded payloads.
pub const ENTRY_ALIGN: usize = 16;
/// Minimum allowed payload length in bytes (matches `build.rs` and `k2sign.py`).
pub const MIN_PAYLOAD_LEN: usize = 4097;
/// Magic bytes identifying a `K2_EMBED_V2` payload.
pub const MAGIC_V2: &[u8; 12] = b"K2_EMBED_V2\0";
/// Format version for `K2_EMBED_V2`.
pub const VERSION_V2: u32 = 2;
/// Every known format's magic starts with this; any other `K2_EMBED_V<n>` is
/// an unknown version and is refused.
pub const MAGIC_FAMILY_PREFIX: &[u8] = b"K2_EMBED_V";
/// Fixed header size in `K2_EMBED_V2` (multiple of 16): the 32 bytes V1 also
/// has, then the 64-hex manifest digest.
pub const HEADER_LEN_V2: usize = 96;
/// Offset of the manifest digest in a `K2_EMBED_V2` header.
pub const MANIFEST_OFF_V2: usize = 32;
/// Fixed per-entry header size in `K2_EMBED_V2` (multiple of 16).
pub const ENTRY_HEADER_LEN_V2: usize = 112;
/// Bytes reserved for a helper name in a `K2_EMBED_V2` entry header.
pub const NAME_FIELD_LEN: usize = 32;
/// Most helpers one `K2_EMBED_V2` payload may carry.
pub const MAX_ENTRIES_V2: u32 = 16;
/// Largest `K2_EMBED_V2` payload accepted (encode and decode), in bytes.
pub const MAX_TOTAL_LEN_V2: u64 = 1 << 30;

/// Helper name of `k2-ptyd` in a helper set.
pub const NAME_PTYD: &str = "k2-ptyd";
/// Helper name of `k2-export` in a helper set.
pub const NAME_EXPORT: &str = "k2-export";

/// Marker present only in test-hostile `k2-export` builds; never embed.
pub const EXPORT_TEST_HOSTILE_MARKER: &[u8] = b"K2_EXPORT_TEST_HOSTILE_ENABLED";

/// Helper name of the agent pane in a `K2_EMBED_V2` helper set (the
/// standalone macOS daemon's `k5-agent`).
pub const NAME_PANE: &str = "k5-agent";
/// Marker present only in the agent pane's stub-driver test builds
/// (`k2_core::pane::binary::STUB_MARKER`, which k2-embed cannot link);
/// never embed.
pub const PANE_STUB_MARKER: &[u8] = b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91";

/// Entry kind discriminator for `k2-ptyd`.
pub const KIND_PTYD: u32 = 1;
/// Entry kind discriminator for `k2-export`.
pub const KIND_EXPORT: u32 = 2;

/// Which embedded helper binary to select from a decoded bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    Ptyd,
    Export,
}

impl EmbedKind {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Ptyd => KIND_PTYD,
            Self::Export => KIND_EXPORT,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ptyd => "k2-ptyd",
            Self::Export => "k2-export",
        }
    }

    pub fn from_u32(raw: u32) -> Option<Self> {
        match raw {
            KIND_PTYD => Some(Self::Ptyd),
            KIND_EXPORT => Some(Self::Export),
            _ => None,
        }
    }
}

/// One validated embedded helper entry borrowing directly from the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedEntry<'a> {
    pub kind: EmbedKind,
    pub bytes: &'a [u8],
    pub sha256_hex: &'a str,
}

/// Decoded and SHA-256-verified `K2_EMBED_V1` bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedBundle<'a> {
    pub ptyd: EmbeddedEntry<'a>,
    pub export: EmbeddedEntry<'a>,
}

impl<'a> EmbeddedBundle<'a> {
    pub fn get(&self, kind: EmbedKind) -> EmbeddedEntry<'a> {
        match kind {
            EmbedKind::Ptyd => self.ptyd,
            EmbedKind::Export => self.export,
        }
    }
}

/// One validated helper of a decoded helper set, borrowing from the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperEntry<'a> {
    pub name: &'a str,
    pub bytes: &'a [u8],
    pub sha256_hex: &'a str,
}

/// A decoded and SHA-256-verified helper set, from either format version.
/// Entries are in payload order (V1: `k2-ptyd`, `k2-export`; V2: by name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperSet<'a> {
    /// The format version the payload was written in (`1` or `2`).
    pub version: u32,
    pub entries: Vec<HelperEntry<'a>>,
}

impl<'a> HelperSet<'a> {
    /// The helper called `name`, if the set has one.
    pub fn get(&self, name: &str) -> Option<HelperEntry<'a>> {
        self.entries.iter().copied().find(|e| e.name == name)
    }

    /// The helper called `name`, or [`FormatError::MissingHelper`].
    pub fn require(&self, name: &str) -> Result<HelperEntry<'a>, FormatError> {
        self.get(name).ok_or_else(|| FormatError::MissingHelper(name.to_string()))
    }

    /// The format's name: `K2_EMBED_V1` or `K2_EMBED_V2`.
    pub fn format_name(&self) -> String {
        format!("K2_EMBED_V{}", self.version)
    }

    /// The set as the fixed pair, when it holds both `k2-ptyd` and `k2-export`.
    pub fn bundle(&self) -> Result<EmbeddedBundle<'a>, FormatError> {
        let as_entry = |kind: EmbedKind| -> Result<EmbeddedEntry<'a>, FormatError> {
            let e = self.require(kind.name())?;
            Ok(EmbeddedEntry { kind, bytes: e.bytes, sha256_hex: e.sha256_hex })
        };
        Ok(EmbeddedBundle { ptyd: as_entry(EmbedKind::Ptyd)?, export: as_entry(EmbedKind::Export)? })
    }
}

impl<'a> From<EmbeddedBundle<'a>> for HelperSet<'a> {
    fn from(b: EmbeddedBundle<'a>) -> Self {
        let entry = |e: EmbeddedEntry<'a>| HelperEntry { name: e.kind.name(), bytes: e.bytes, sha256_hex: e.sha256_hex };
        HelperSet { version: VERSION_V1, entries: vec![entry(b.ptyd), entry(b.export)] }
    }
}

/// Errors returned while encoding or decoding `K2_EMBED_V1` / `K2_EMBED_V2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    PayloadTooSmall { kind: &'static str, len: usize },
    HostileExportBuild,
    /// The agent pane is a stub-driver test build ([`PANE_STUB_MARKER`]).
    StubPaneBuild,
    /// `version` names the format being read in the message (`0`: not yet
    /// known, before the magic is read).
    Truncated { version: u32, context: &'static str, need: usize, have: usize },
    /// The magic is not the expected format's (`version`), or (`0`) not a
    /// `K2_EMBED` magic at all.
    BadMagic { version: u32 },
    UnsupportedVersion(u32),
    NonZeroFlags { version: u32, flags: u32 },
    BadEntryCount(u32),
    TotalLenMismatch { version: u32, declared: u64, actual: usize },
    NonZeroReserved { version: u32, entry: usize, reserved: u32 },
    UnknownKind { entry: usize, kind: u32 },
    DuplicateKind(EmbedKind),
    MissingKind(EmbedKind),
    InvalidSha256Hex { kind: EmbedKind },
    HashMismatch { kind: EmbedKind, expected: String, actual: String },
    NonZeroPadding { version: u32, entry: usize },
    TrailingBytes { version: u32, extra: usize },
    /// A `K2_EMBED_V<n>` magic this reader does not know.
    UnknownFormat { magic: String },
    /// `K2_EMBED_V2`: entry_count outside `1..=MAX_ENTRIES_V2`.
    BadEntryCountV2(u32),
    /// Payload larger than [`MAX_TOTAL_LEN_V2`].
    TooLarge { len: u64, max: u64 },
    /// A helper name outside the closed name set.
    InvalidName { name: String, reason: &'static str },
    DuplicateName(String),
    /// `K2_EMBED_V2` entries must be in strictly ascending name order.
    NamesOutOfOrder { entry: usize },
    HelperTooSmall { name: String, len: usize },
    HelperInvalidSha256Hex { name: String },
    HelperHashMismatch { name: String, expected: String, actual: String },
    /// The set has no helper of this name.
    MissingHelper(String),
    /// `K2_EMBED_V2`: the manifest field is not 64 lowercase hex characters.
    InvalidManifestHex,
    /// `K2_EMBED_V2`: the header or entry table differs from what the
    /// manifest digest was taken over.
    ManifestMismatch { expected: String, actual: String },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PayloadTooSmall { kind, len } => {
                write!(f, "{kind} payload is too small ({len} bytes; minimum is {MIN_PAYLOAD_LEN})")
            }
            Self::HostileExportBuild => {
                write!(f, "k2-export carries test-hostile marker; refusing to embed")
            }
            Self::StubPaneBuild => {
                write!(f, "k5-agent (the agent pane) is a stub-driver test build; refusing to embed")
            }
            Self::Truncated { version, context, need, have } => {
                write!(f, "{} truncated at {context}: need {need} bytes, have {have}", format_label(*version))
            }
            Self::BadMagic { version: 0 } => write!(f, "not a K2_EMBED payload: header magic mismatch"),
            Self::BadMagic { version } => write!(f, "{} header magic mismatch", format_label(*version)),
            Self::UnsupportedVersion(v) => write!(f, "unsupported K2_EMBED version field {v} for this magic"),
            Self::NonZeroFlags { version, flags } => {
                write!(f, "{} flags must be 0, got {flags:#x}", format_label(*version))
            }
            Self::BadEntryCount(n) => {
                write!(f, "K2_EMBED_V1 entry_count must be {ENTRY_COUNT_V1}, got {n}")
            }
            Self::TotalLenMismatch { version, declared, actual } => write!(
                f,
                "{} total_len mismatch: header declares {declared}, section has {actual}",
                format_label(*version)
            ),
            Self::NonZeroReserved { version, entry, reserved } => write!(
                f,
                "{} entry {entry} reserved field must be 0, got {reserved:#x}",
                format_label(*version)
            ),
            Self::UnknownKind { entry, kind } => {
                write!(f, "K2_EMBED_V1 entry {entry} has unknown kind {kind}")
            }
            Self::DuplicateKind(kind) => write!(f, "K2_EMBED_V1 contains duplicate {} entry", kind.name()),
            Self::MissingKind(kind) => write!(f, "K2_EMBED_V1 is missing required {} entry", kind.name()),
            Self::InvalidSha256Hex { kind } => {
                write!(f, "K2_EMBED_V1 {} sha256_hex is not 64 lowercase ASCII hex chars", kind.name())
            }
            Self::HashMismatch { kind, expected, actual } => {
                write!(f, "K2_EMBED_V1 {} SHA-256 mismatch: expected {expected}, computed {actual}", kind.name())
            }
            Self::NonZeroPadding { version, entry } => {
                write!(f, "{} entry {entry} has non-zero alignment padding", format_label(*version))
            }
            Self::TrailingBytes { version, extra } => {
                write!(f, "{} has {extra} unexpected trailing bytes", format_label(*version))
            }
            Self::UnknownFormat { magic } => {
                write!(f, "unknown K2_EMBED format {magic:?}; this reader knows K2_EMBED_V1 and K2_EMBED_V2 only")
            }
            Self::BadEntryCountV2(n) => {
                write!(f, "K2_EMBED_V2 entry_count must be 1..={MAX_ENTRIES_V2}, got {n}")
            }
            Self::TooLarge { len, max } => {
                write!(f, "K2_EMBED_V2 payload of {len} bytes exceeds the {max}-byte limit")
            }
            Self::InvalidName { name, reason } => {
                write!(f, "K2_EMBED_V2 helper name {name:?} is invalid: {reason}")
            }
            Self::DuplicateName(name) => write!(f, "K2_EMBED_V2 names helper {name:?} more than once"),
            Self::NamesOutOfOrder { entry } => {
                write!(f, "K2_EMBED_V2 entry {entry} is out of order (names must be strictly ascending)")
            }
            Self::HelperTooSmall { name, len } => {
                write!(f, "{name} payload is too small ({len} bytes; minimum is {MIN_PAYLOAD_LEN})")
            }
            Self::HelperInvalidSha256Hex { name } => {
                write!(f, "K2_EMBED_V2 {name} sha256_hex is not 64 lowercase ASCII hex chars")
            }
            Self::HelperHashMismatch { name, expected, actual } => {
                write!(f, "K2_EMBED_V2 {name} SHA-256 mismatch: expected {expected}, computed {actual}")
            }
            Self::MissingHelper(name) => write!(f, "embedded helper set has no {name} helper"),
            Self::InvalidManifestHex => write!(f, "K2_EMBED_V2 manifest is not 64 lowercase ASCII hex chars"),
            Self::ManifestMismatch { expected, actual } => write!(
                f,
                "K2_EMBED_V2 manifest SHA-256 mismatch (header or entry table changed): expected {expected}, computed {actual}"
            ),
        }
    }
}

impl std::error::Error for FormatError {}

/// `K2_EMBED_V<n>` for a known version, `K2_EMBED` before the magic is read.
fn format_label(version: u32) -> String {
    if version == 0 { "K2_EMBED".to_string() } else { format!("K2_EMBED_V{version}") }
}

/// Compute the lowercase 64-char ASCII hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

fn hex_lower(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn pad_to_align(len: usize, align: usize) -> usize {
    let rem = len % align;
    if rem == 0 { 0 } else { align - rem }
}

fn is_lower_hex_64(bytes: &[u8]) -> bool {
    bytes.len() == 64 && bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn read_u32_le(data: &[u8], off: usize, version: u32, context: &'static str) -> Result<u32, FormatError> {
    let end = off.checked_add(4).ok_or(FormatError::Truncated { version, context, need: usize::MAX, have: data.len() })?;
    let slice = data.get(off..end).ok_or(FormatError::Truncated { version, context, need: end, have: data.len() })?;
    let mut arr = [0u8; 4];
    arr.copy_from_slice(slice);
    Ok(u32::from_le_bytes(arr))
}

fn read_u64_le(data: &[u8], off: usize, version: u32, context: &'static str) -> Result<u64, FormatError> {
    let end = off.checked_add(8).ok_or(FormatError::Truncated { version, context, need: usize::MAX, have: data.len() })?;
    let slice = data.get(off..end).ok_or(FormatError::Truncated { version, context, need: end, have: data.len() })?;
    let mut arr = [0u8; 8];
    arr.copy_from_slice(slice);
    Ok(u64::from_le_bytes(arr))
}

/// Deterministically encode `ptyd` and `export` into a `K2_EMBED_V1` blob.
pub fn encode_v1(ptyd: &[u8], export: &[u8]) -> Result<Vec<u8>, FormatError> {
    if ptyd.len() < MIN_PAYLOAD_LEN {
        return Err(FormatError::PayloadTooSmall { kind: EmbedKind::Ptyd.name(), len: ptyd.len() });
    }
    if export.len() < MIN_PAYLOAD_LEN {
        return Err(FormatError::PayloadTooSmall { kind: EmbedKind::Export.name(), len: export.len() });
    }
    if export.windows(EXPORT_TEST_HOSTILE_MARKER.len()).any(|w| w == EXPORT_TEST_HOSTILE_MARKER) {
        return Err(FormatError::HostileExportBuild);
    }

    let ptyd_pad = pad_to_align(ptyd.len(), ENTRY_ALIGN);
    let export_pad = pad_to_align(export.len(), ENTRY_ALIGN);
    let total_len = HEADER_LEN
        + ENTRY_HEADER_LEN
        + ptyd.len()
        + ptyd_pad
        + ENTRY_HEADER_LEN
        + export.len()
        + export_pad;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC_V1);
    out.extend_from_slice(&VERSION_V1.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&ENTRY_COUNT_V1.to_le_bytes());
    out.extend_from_slice(&(total_len as u64).to_le_bytes());
    debug_assert_eq!(out.len(), HEADER_LEN);

    for (kind, payload, pad) in [
        (EmbedKind::Ptyd, ptyd, ptyd_pad),
        (EmbedKind::Export, export, export_pad),
    ] {
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        let sha = sha256_hex(payload);
        debug_assert_eq!(sha.len(), 64);
        out.extend_from_slice(&kind.as_u32().to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(sha.as_bytes());
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        out.extend_from_slice(payload);
        out.resize(out.len() + pad, 0);
    }

    debug_assert_eq!(out.len(), total_len);
    Ok(out)
}

/// Strictly decode and SHA-256 verify a `K2_EMBED_V1` blob.
pub fn decode_v1(data: &[u8]) -> Result<EmbeddedBundle<'_>, FormatError> {
    if data.len() < HEADER_LEN {
        return Err(FormatError::Truncated { version: VERSION_V1, context: "header", need: HEADER_LEN, have: data.len() });
    }
    if &data[0..12] != MAGIC_V1 {
        return Err(FormatError::BadMagic { version: VERSION_V1 });
    }
    let version = read_u32_le(data, 12, VERSION_V1, "version")?;
    if version != VERSION_V1 {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let flags = read_u32_le(data, 16, VERSION_V1, "flags")?;
    if flags != 0 {
        return Err(FormatError::NonZeroFlags { version: VERSION_V1, flags });
    }
    let entry_count = read_u32_le(data, 20, VERSION_V1, "entry_count")?;
    if entry_count != ENTRY_COUNT_V1 {
        return Err(FormatError::BadEntryCount(entry_count));
    }
    let total_len = read_u64_le(data, 24, VERSION_V1, "total_len")?;
    if total_len != data.len() as u64 {
        return Err(FormatError::TotalLenMismatch { version: VERSION_V1, declared: total_len, actual: data.len() });
    }

    let mut pos = HEADER_LEN;
    let mut ptyd: Option<EmbeddedEntry<'_>> = None;
    let mut export: Option<EmbeddedEntry<'_>> = None;

    for idx in 0..entry_count as usize {
        let entry_hdr_end = pos
            .checked_add(ENTRY_HEADER_LEN)
            .ok_or(FormatError::Truncated { version: VERSION_V1, context: "entry header", need: usize::MAX, have: data.len() })?;
        if entry_hdr_end > data.len() {
            return Err(FormatError::Truncated { version: VERSION_V1, context: "entry header", need: entry_hdr_end, have: data.len() });
        }

        let raw_kind = read_u32_le(data, pos, VERSION_V1, "entry kind")?;
        let kind = EmbedKind::from_u32(raw_kind).ok_or(FormatError::UnknownKind { entry: idx, kind: raw_kind })?;
        let reserved = read_u32_le(data, pos + 4, VERSION_V1, "entry reserved")?;
        if reserved != 0 {
            return Err(FormatError::NonZeroReserved { version: VERSION_V1, entry: idx, reserved });
        }
        let payload_len_u64 = read_u64_le(data, pos + 8, VERSION_V1, "entry payload_len")?;
        let payload_len = usize::try_from(payload_len_u64)
            .map_err(|_| FormatError::Truncated { version: VERSION_V1, context: "entry payload", need: usize::MAX, have: data.len() })?;
        if payload_len < MIN_PAYLOAD_LEN {
            return Err(FormatError::PayloadTooSmall { kind: kind.name(), len: payload_len });
        }

        let sha_bytes = &data[pos + 16..pos + 80];
        if !is_lower_hex_64(sha_bytes) {
            return Err(FormatError::InvalidSha256Hex { kind });
        }
        let sha_str = std::str::from_utf8(sha_bytes).map_err(|_| FormatError::InvalidSha256Hex { kind })?;

        let payload_start = entry_hdr_end;
        let payload_end = payload_start
            .checked_add(payload_len)
            .ok_or(FormatError::Truncated { version: VERSION_V1, context: "entry payload", need: usize::MAX, have: data.len() })?;
        if payload_end > data.len() {
            return Err(FormatError::Truncated { version: VERSION_V1, context: "entry payload", need: payload_end, have: data.len() });
        }
        let payload = &data[payload_start..payload_end];

        let actual_sha = sha256_hex(payload);
        if actual_sha != sha_str {
            return Err(FormatError::HashMismatch {
                kind,
                expected: sha_str.to_string(),
                actual: actual_sha,
            });
        }
        refuse_test_build(kind.name(), payload)?;

        let pad = pad_to_align(payload_len, ENTRY_ALIGN);
        let next_pos = payload_end
            .checked_add(pad)
            .ok_or(FormatError::Truncated { version: VERSION_V1, context: "entry padding", need: usize::MAX, have: data.len() })?;
        if next_pos > data.len() {
            return Err(FormatError::Truncated { version: VERSION_V1, context: "entry padding", need: next_pos, have: data.len() });
        }
        if data[payload_end..next_pos].iter().any(|&b| b != 0) {
            return Err(FormatError::NonZeroPadding { version: VERSION_V1, entry: idx });
        }

        let entry = EmbeddedEntry { kind, bytes: payload, sha256_hex: sha_str };
        match kind {
            EmbedKind::Ptyd => {
                if ptyd.is_some() {
                    return Err(FormatError::DuplicateKind(EmbedKind::Ptyd));
                }
                ptyd = Some(entry);
            }
            EmbedKind::Export => {
                if export.is_some() {
                    return Err(FormatError::DuplicateKind(EmbedKind::Export));
                }
                export = Some(entry);
            }
        }
        pos = next_pos;
    }

    if pos != data.len() {
        return Err(FormatError::TrailingBytes { version: VERSION_V1, extra: data.len() - pos });
    }

    let ptyd = ptyd.ok_or(FormatError::MissingKind(EmbedKind::Ptyd))?;
    let export = export.ok_or(FormatError::MissingKind(EmbedKind::Export))?;
    Ok(EmbeddedBundle { ptyd, export })
}

/// Check `name` against the closed helper-name set: 1..=[`NAME_FIELD_LEN`]
/// bytes of `[a-z][a-z0-9-]*`.
pub fn validate_helper_name(name: &str) -> Result<(), FormatError> {
    let bad = |reason: &'static str| Err(FormatError::InvalidName { name: name.to_string(), reason });
    let b = name.as_bytes();
    if b.is_empty() {
        return bad("empty");
    }
    if b.len() > NAME_FIELD_LEN {
        return bad("longer than 32 bytes");
    }
    if !b[0].is_ascii_lowercase() {
        return bad("must start with a-z");
    }
    if !b.iter().all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-')) {
        return bad("only a-z, 0-9 and '-' are allowed");
    }
    Ok(())
}

fn check_helper_payload(name: &str, payload: &[u8]) -> Result<(), FormatError> {
    if payload.len() < MIN_PAYLOAD_LEN {
        return Err(FormatError::HelperTooSmall { name: name.to_string(), len: payload.len() });
    }
    refuse_test_build(name, payload)
}

/// A test-hostile k2-export or a stub-driver agent pane is never packed and
/// never read: the encoders and both decoders refuse it, looking in that
/// helper's own bytes only.
fn refuse_test_build(name: &str, payload: &[u8]) -> Result<(), FormatError> {
    if name == NAME_EXPORT && payload.windows(EXPORT_TEST_HOSTILE_MARKER.len()).any(|w| w == EXPORT_TEST_HOSTILE_MARKER) {
        return Err(FormatError::HostileExportBuild);
    }
    if name == NAME_PANE && payload.windows(PANE_STUB_MARKER.len()).any(|w| w == PANE_STUB_MARKER) {
        return Err(FormatError::StubPaneBuild);
    }
    Ok(())
}

/// Validate a helper list (names, no duplicates, count, sizes) and return it
/// sorted by name.
fn checked_sorted<'h>(helpers: &[(&'h str, &'h [u8])]) -> Result<Vec<(&'h str, &'h [u8])>, FormatError> {
    if helpers.is_empty() || helpers.len() > MAX_ENTRIES_V2 as usize {
        return Err(FormatError::BadEntryCountV2(u32::try_from(helpers.len()).unwrap_or(u32::MAX)));
    }
    for (name, _) in helpers {
        validate_helper_name(name)?;
    }
    let mut sorted = helpers.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    for pair in sorted.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(FormatError::DuplicateName(pair[0].0.to_string()));
        }
    }
    for (name, payload) in &sorted {
        check_helper_payload(name, payload)?;
    }
    Ok(sorted)
}

/// Deterministically encode a named helper set as `K2_EMBED_V2`, whatever the
/// set. Most callers want [`encode_helpers`], which keeps the two-helper set
/// in V1.
pub fn encode_v2(helpers: &[(&str, &[u8])]) -> Result<Vec<u8>, FormatError> {
    encode_v2_sorted(&checked_sorted(helpers)?)
}

fn encode_v2_sorted(sorted: &[(&str, &[u8])]) -> Result<Vec<u8>, FormatError> {
    let mut total: u64 = HEADER_LEN_V2 as u64;
    for (_, payload) in sorted {
        let pad = pad_to_align(payload.len(), ENTRY_ALIGN);
        total = total.saturating_add((ENTRY_HEADER_LEN_V2 + payload.len() + pad) as u64);
    }
    if total > MAX_TOTAL_LEN_V2 {
        return Err(FormatError::TooLarge { len: total, max: MAX_TOTAL_LEN_V2 });
    }
    let total_len = total as usize;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC_V2);
    out.extend_from_slice(&VERSION_V2.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(sorted.len() as u32).to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    debug_assert_eq!(out.len(), MANIFEST_OFF_V2);
    // The manifest digest goes here once the entry headers are written.
    out.resize(HEADER_LEN_V2, 0);

    let mut manifest = Sha256::new();
    manifest.update(&out[..MANIFEST_OFF_V2]);
    for (name, payload) in sorted {
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        let hdr_start = out.len();
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
        out.extend_from_slice(sha256_hex(payload).as_bytes());
        let mut name_field = [0u8; NAME_FIELD_LEN];
        name_field[..name.len()].copy_from_slice(name.as_bytes());
        out.extend_from_slice(&name_field);
        manifest.update(&out[hdr_start..]);
        debug_assert_eq!(out.len() % ENTRY_ALIGN, 0);
        out.extend_from_slice(payload);
        out.resize(out.len() + pad_to_align(payload.len(), ENTRY_ALIGN), 0);
    }
    out[MANIFEST_OFF_V2..HEADER_LEN_V2].copy_from_slice(hex_lower(&manifest.finalize()).as_bytes());
    debug_assert_eq!(out.len(), total_len);
    Ok(out)
}

/// Strictly decode and SHA-256 verify a `K2_EMBED_V2` blob: the structure
/// first, then the manifest digest over the header and every entry header,
/// then every payload's digest. Nothing is returned unless all of them hold.
pub fn decode_v2(data: &[u8]) -> Result<HelperSet<'_>, FormatError> {
    if data.len() < HEADER_LEN_V2 {
        return Err(FormatError::Truncated { version: VERSION_V2, context: "header", need: HEADER_LEN_V2, have: data.len() });
    }
    if &data[0..12] != MAGIC_V2 {
        return Err(FormatError::BadMagic { version: VERSION_V2 });
    }
    let version = read_u32_le(data, 12, VERSION_V2, "version")?;
    if version != VERSION_V2 {
        return Err(FormatError::UnsupportedVersion(version));
    }
    let flags = read_u32_le(data, 16, VERSION_V2, "flags")?;
    if flags != 0 {
        return Err(FormatError::NonZeroFlags { version: VERSION_V2, flags });
    }
    let entry_count = read_u32_le(data, 20, VERSION_V2, "entry_count")?;
    if entry_count == 0 || entry_count > MAX_ENTRIES_V2 {
        return Err(FormatError::BadEntryCountV2(entry_count));
    }
    let total_len = read_u64_le(data, 24, VERSION_V2, "total_len")?;
    if total_len > MAX_TOTAL_LEN_V2 {
        return Err(FormatError::TooLarge { len: total_len, max: MAX_TOTAL_LEN_V2 });
    }
    if total_len != data.len() as u64 {
        return Err(FormatError::TotalLenMismatch { version: VERSION_V2, declared: total_len, actual: data.len() });
    }
    let manifest_bytes = &data[MANIFEST_OFF_V2..HEADER_LEN_V2];
    if !is_lower_hex_64(manifest_bytes) {
        return Err(FormatError::InvalidManifestHex);
    }
    let mut manifest = Sha256::new();
    manifest.update(&data[..MANIFEST_OFF_V2]);

    let mut pos = HEADER_LEN_V2;
    let mut entries: Vec<HelperEntry<'_>> = Vec::with_capacity(entry_count as usize);
    for idx in 0..entry_count as usize {
        let hdr_end = pos
            .checked_add(ENTRY_HEADER_LEN_V2)
            .filter(|&end| end <= data.len())
            .ok_or(FormatError::Truncated { version: VERSION_V2, context: "entry header", need: pos.saturating_add(ENTRY_HEADER_LEN_V2), have: data.len() })?;
        manifest.update(&data[pos..hdr_end]);

        let name_len = read_u32_le(data, pos, VERSION_V2, "entry name_len")? as usize;
        let reserved = read_u32_le(data, pos + 4, VERSION_V2, "entry reserved")?;
        if reserved != 0 {
            return Err(FormatError::NonZeroReserved { version: VERSION_V2, entry: idx, reserved });
        }
        let name_field = &data[pos + 80..pos + 80 + NAME_FIELD_LEN];
        if name_len == 0 || name_len > NAME_FIELD_LEN {
            return Err(FormatError::InvalidName {
                name: String::from_utf8_lossy(name_field).trim_end_matches('\0').to_string(),
                reason: "name_len must be 1..=32",
            });
        }
        let name = std::str::from_utf8(&name_field[..name_len]).map_err(|_| FormatError::InvalidName {
            name: String::from_utf8_lossy(&name_field[..name_len]).into_owned(),
            reason: "not ASCII",
        })?;
        validate_helper_name(name)?;
        if name_field[name_len..].iter().any(|&b| b != 0) {
            return Err(FormatError::InvalidName { name: name.to_string(), reason: "name field has bytes after name_len" });
        }
        if let Some(prev) = entries.last() {
            if prev.name == name {
                return Err(FormatError::DuplicateName(name.to_string()));
            }
            if prev.name > name {
                return Err(FormatError::NamesOutOfOrder { entry: idx });
            }
        }

        let payload_len = usize::try_from(read_u64_le(data, pos + 8, VERSION_V2, "entry payload_len")?)
            .map_err(|_| FormatError::Truncated { version: VERSION_V2, context: "entry payload", need: usize::MAX, have: data.len() })?;
        if payload_len < MIN_PAYLOAD_LEN {
            return Err(FormatError::HelperTooSmall { name: name.to_string(), len: payload_len });
        }
        let sha_bytes = &data[pos + 16..pos + 80];
        if !is_lower_hex_64(sha_bytes) {
            return Err(FormatError::HelperInvalidSha256Hex { name: name.to_string() });
        }
        let sha_str = std::str::from_utf8(sha_bytes).map_err(|_| FormatError::HelperInvalidSha256Hex { name: name.to_string() })?;

        let payload_end = hdr_end
            .checked_add(payload_len)
            .filter(|&end| end <= data.len())
            .ok_or(FormatError::Truncated { version: VERSION_V2, context: "entry payload", need: hdr_end.saturating_add(payload_len), have: data.len() })?;
        let pad = pad_to_align(payload_len, ENTRY_ALIGN);
        let next_pos = payload_end
            .checked_add(pad)
            .filter(|&end| end <= data.len())
            .ok_or(FormatError::Truncated { version: VERSION_V2, context: "entry padding", need: payload_end.saturating_add(pad), have: data.len() })?;
        if data[payload_end..next_pos].iter().any(|&b| b != 0) {
            return Err(FormatError::NonZeroPadding { version: VERSION_V2, entry: idx });
        }
        entries.push(HelperEntry { name, bytes: &data[hdr_end..payload_end], sha256_hex: sha_str });
        pos = next_pos;
    }
    if pos != data.len() {
        return Err(FormatError::TrailingBytes { version: VERSION_V2, extra: data.len() - pos });
    }

    // The table (header, names, lengths, payload digests) before any payload.
    let manifest_actual = hex_lower(&manifest.finalize());
    if manifest_actual.as_bytes() != manifest_bytes {
        return Err(FormatError::ManifestMismatch {
            expected: String::from_utf8_lossy(manifest_bytes).into_owned(),
            actual: manifest_actual,
        });
    }
    for e in &entries {
        let actual_sha = sha256_hex(e.bytes);
        if actual_sha != e.sha256_hex {
            return Err(FormatError::HelperHashMismatch { name: e.name.to_string(), expected: e.sha256_hex.to_string(), actual: actual_sha });
        }
        refuse_test_build(e.name, e.bytes)?;
    }
    Ok(HelperSet { version: VERSION_V2, entries })
}

/// Encode a named helper set the canonical way: `K2_EMBED_V1` (byte for byte
/// [`encode_v1`]'s) when the set is exactly {`k2-ptyd`, `k2-export`},
/// otherwise `K2_EMBED_V2`.
pub fn encode_helpers(helpers: &[(&str, &[u8])]) -> Result<Vec<u8>, FormatError> {
    let sorted = checked_sorted(helpers)?;
    if let [(NAME_EXPORT, export), (NAME_PTYD, ptyd)] = sorted.as_slice() {
        return encode_v1(ptyd, export);
    }
    encode_v2_sorted(&sorted)
}

/// Strictly decode and SHA-256 verify a helper payload of any known format
/// version, by its magic. A V1 payload reads as {`k2-ptyd`, `k2-export`}.
/// An unknown `K2_EMBED_V<n>` magic, or a version field that disagrees with
/// the magic, is refused.
pub fn decode_helpers(data: &[u8]) -> Result<HelperSet<'_>, FormatError> {
    let magic = data
        .get(0..12)
        .ok_or(FormatError::Truncated { version: 0, context: "magic", need: MAGIC_V1.len(), have: data.len() })?;
    if magic == MAGIC_V1 {
        decode_v1(data).map(HelperSet::from)
    } else if magic == MAGIC_V2 {
        decode_v2(data)
    } else if magic.starts_with(MAGIC_FAMILY_PREFIX) {
        Err(FormatError::UnknownFormat { magic: String::from_utf8_lossy(magic).trim_end_matches('\0').to_string() })
    } else {
        Err(FormatError::BadMagic { version: 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(tag: u8, len: usize) -> Vec<u8> {
        (0..len).map(|i| tag.wrapping_add((i % 251) as u8)).collect()
    }

    #[test]
    fn round_trip_is_deterministic_and_aligned() {
        let ptyd = sample(0x11, 5003);
        let export = sample(0x77, 6149);
        let blob1 = encode_v1(&ptyd, &export).expect("encode 1");
        let blob2 = encode_v1(&ptyd, &export).expect("encode 2");
        assert_eq!(blob1, blob2, "encoding must be deterministic");

        let bundle = decode_v1(&blob1).expect("decode");
        assert_eq!(bundle.ptyd.bytes, ptyd.as_slice());
        assert_eq!(bundle.ptyd.sha256_hex, sha256_hex(&ptyd));
        assert_eq!(bundle.export.bytes, export.as_slice());
        assert_eq!(bundle.export.sha256_hex, sha256_hex(&export));
        assert_eq!(blob1.len() % ENTRY_ALIGN, 0);
    }

    #[test]
    fn rejects_small_payloads_and_hostile_export() {
        let ok = sample(1, 5000);
        let tiny = vec![0u8; 4096];
        assert!(matches!(encode_v1(&tiny, &ok), Err(FormatError::PayloadTooSmall { kind: "k2-ptyd", .. })));
        assert!(matches!(encode_v1(&ok, &tiny), Err(FormatError::PayloadTooSmall { kind: "k2-export", .. })));

        let mut hostile = sample(2, 5000);
        hostile[100..100 + EXPORT_TEST_HOSTILE_MARKER.len()].copy_from_slice(EXPORT_TEST_HOSTILE_MARKER);
        assert_eq!(encode_v1(&ok, &hostile), Err(FormatError::HostileExportBuild));
    }

    #[test]
    fn rejects_one_bit_corruption_in_payload_or_hash() {
        let ptyd = sample(0x31, 4500);
        let export = sample(0x52, 4600);
        let mut blob = encode_v1(&ptyd, &export).expect("encode");

        // Flip 1 bit in ptyd payload.
        blob[HEADER_LEN + ENTRY_HEADER_LEN + 7] ^= 0x01;
        assert!(matches!(decode_v1(&blob), Err(FormatError::HashMismatch { kind: EmbedKind::Ptyd, .. })));

        // Restore ptyd, corrupt export payload.
        blob[HEADER_LEN + ENTRY_HEADER_LEN + 7] ^= 0x01;
        let export_payload_off = blob.len() - export.len() - pad_to_align(export.len(), ENTRY_ALIGN);
        blob[export_payload_off + 123] ^= 0x80;
        assert!(matches!(decode_v1(&blob), Err(FormatError::HashMismatch { kind: EmbedKind::Export, .. })));

        // Restore export, make hex uppercase (invalid).
        blob[export_payload_off + 123] ^= 0x80;
        let hex_off = HEADER_LEN + 16;
        blob[hex_off] = b'A';
        assert_eq!(decode_v1(&blob), Err(FormatError::InvalidSha256Hex { kind: EmbedKind::Ptyd }));
    }

    #[test]
    fn rejects_truncation_trailing_bytes_and_nonzero_padding() {
        let ptyd = sample(0x41, 4101); // needs 11 bytes of padding
        let export = sample(0x42, 4103); // needs 9 bytes of padding
        let blob = encode_v1(&ptyd, &export).expect("encode");

        // Truncated header.
        assert!(matches!(decode_v1(&blob[..10]), Err(FormatError::Truncated { .. })));

        // Truncated body.
        assert!(matches!(decode_v1(&blob[..blob.len() - 1]), Err(FormatError::TotalLenMismatch { .. })));

        // Trailing bytes (even if total_len is patched to match).
        let mut with_extra = blob.clone();
        with_extra.extend_from_slice(&[0u8; 16]);
        let new_len = with_extra.len() as u64;
        with_extra[24..32].copy_from_slice(&new_len.to_le_bytes());
        assert_eq!(decode_v1(&with_extra), Err(FormatError::TrailingBytes { version: 1, extra: 16 }));
        assert_eq!(decode_v1(&with_extra).unwrap_err().to_string(), "K2_EMBED_V1 has 16 unexpected trailing bytes");

        // Non-zero padding byte after ptyd payload.
        let mut bad_pad = blob.clone();
        bad_pad[HEADER_LEN + ENTRY_HEADER_LEN + ptyd.len()] = 0xff;
        assert_eq!(decode_v1(&bad_pad), Err(FormatError::NonZeroPadding { version: 1, entry: 0 }));
    }

    #[test]
    fn rejects_bad_magic_version_flags_and_duplicate_kind() {
        let ptyd = sample(0x10, 4200);
        let export = sample(0x20, 4200);
        let blob = encode_v1(&ptyd, &export).expect("encode");

        let mut bad = blob.clone();
        bad[0] = b'X';
        assert_eq!(decode_v1(&bad), Err(FormatError::BadMagic { version: 1 }));

        let mut bad = blob.clone();
        bad[12..16].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::UnsupportedVersion(2)));

        let mut bad = blob.clone();
        bad[16..20].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::NonZeroFlags { version: 1, flags: 1 }));

        // Duplicate KIND_PTYD on the second entry.
        let mut bad = blob.clone();
        let entry2_off = HEADER_LEN + ENTRY_HEADER_LEN + ptyd.len() + pad_to_align(ptyd.len(), ENTRY_ALIGN);
        bad[entry2_off..entry2_off + 4].copy_from_slice(&KIND_PTYD.to_le_bytes());
        assert_eq!(decode_v1(&bad), Err(FormatError::DuplicateKind(EmbedKind::Ptyd)));
    }

    // ---- K2_EMBED_V2 and the version dispatch ----

    /// sha256 of the V1 encoding of (sample(0x11, 5003), sample(0x77, 6149)),
    /// computed by an independent encoder written from the V1 layout.
    const V1_GOLDEN_SHA256: &str = "930ae549e58d32e24f51fe7687538518ac3e4dca70e0474f566482f6c39748dc";
    /// sha256 of the V2 encoding of {k2-ptyd: sample(0x11, 5003), k2-export:
    /// sample(0x77, 6149), k5-agent: sample(0x5a, 7001)}, computed by an
    /// independent encoder written from the V2 layout in this file's header.
    const V2_GOLDEN_SHA256: &str = "598c248fe8d5e7ebb637f9b3bc8151705419b08549f9d89f6eba832fd72ce746";

    fn three() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        (sample(0x11, 5003), sample(0x77, 6149), sample(0x5a, 7001))
    }

    fn v2_blob() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        let (p, e, a) = three();
        let blob = encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), ("k5-agent", &a[..])]).expect("encode v2");
        (blob, p, e, a)
    }

    /// Offset of V2 entry `idx`'s header in `blob`.
    fn v2_entry_off(blob: &[u8], idx: usize) -> usize {
        let mut pos = HEADER_LEN_V2;
        for _ in 0..idx {
            let len = u64::from_le_bytes(blob[pos + 8..pos + 16].try_into().unwrap()) as usize;
            pos += ENTRY_HEADER_LEN_V2 + len + pad_to_align(len, ENTRY_ALIGN);
        }
        pos
    }

    #[test]
    fn v1_is_byte_identical_to_its_golden_and_the_two_helper_set_writes_v1() {
        let (p, e, _) = three();
        let r4 = encode_v1(&p, &e).expect("encode_v1");
        assert_eq!(sha256_hex(&r4), V1_GOLDEN_SHA256, "V1 bytes drifted from the V1 layout");
        // Either order on the way in: the two-helper set is V1, byte for byte.
        let a = encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..])]).expect("encode_helpers");
        let b = encode_helpers(&[(NAME_EXPORT, &e[..]), (NAME_PTYD, &p[..])]).expect("encode_helpers swapped");
        assert_eq!(a, r4);
        assert_eq!(b, r4);
        assert_eq!(&a[0..12], MAGIC_V1);
    }

    #[test]
    fn v1_payload_reads_as_the_named_set() {
        let (p, e, _) = three();
        let blob = encode_v1(&p, &e).expect("encode_v1");
        let set = decode_helpers(&blob).expect("decode_helpers v1");
        assert_eq!(set.version, 1);
        assert_eq!(set.format_name(), "K2_EMBED_V1");
        let names: Vec<&str> = set.entries.iter().map(|x| x.name).collect();
        assert_eq!(names, [NAME_PTYD, NAME_EXPORT]);
        assert_eq!(set.get(NAME_PTYD).unwrap().bytes, p.as_slice());
        assert_eq!(set.get(NAME_EXPORT).unwrap().bytes, e.as_slice());
        assert_eq!(set.get(NAME_EXPORT).unwrap().sha256_hex, sha256_hex(&e));
        assert_eq!(set.get("k5-agent"), None);
        assert_eq!(set.require("k5-agent"), Err(FormatError::MissingHelper("k5-agent".into())));
        let bundle = set.bundle().expect("bundle");
        assert_eq!(bundle, decode_v1(&blob).expect("decode_v1"));
    }

    /// Recompute a V2 blob's manifest over its current header and entry
    /// headers, as a forger who edits the table would: the edit then has to
    /// be caught by the checks after the manifest.
    fn reseal(blob: &mut [u8]) {
        let count = u32::from_le_bytes(blob[20..24].try_into().unwrap()) as usize;
        let mut h = Sha256::new();
        h.update(&blob[..MANIFEST_OFF_V2]);
        for idx in 0..count {
            let off = v2_entry_off(blob, idx);
            h.update(&blob[off..off + ENTRY_HEADER_LEN_V2]);
        }
        let hex = hex_lower(&h.finalize());
        blob[MANIFEST_OFF_V2..HEADER_LEN_V2].copy_from_slice(hex.as_bytes());
    }

    #[test]
    fn v2_three_helpers_round_trip_deterministically() {
        let (blob, p, e, a) = v2_blob();
        assert_eq!(&blob[0..12], MAGIC_V2);
        assert_eq!(sha256_hex(&blob), V2_GOLDEN_SHA256, "V2 bytes drifted from the documented layout");
        // Input order does not matter.
        let again = encode_helpers(&[("k5-agent", &a[..]), (NAME_EXPORT, &e[..]), (NAME_PTYD, &p[..])]).expect("encode again");
        assert_eq!(again, blob);
        assert_eq!(blob.len() % ENTRY_ALIGN, 0);

        let set = decode_helpers(&blob).expect("decode v2");
        assert_eq!(set.version, 2);
        assert_eq!(set.format_name(), "K2_EMBED_V2");
        let names: Vec<&str> = set.entries.iter().map(|x| x.name).collect();
        assert_eq!(names, [NAME_EXPORT, NAME_PTYD, "k5-agent"]);
        for (name, want) in [(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), ("k5-agent", &a[..])] {
            let got = set.get(name).unwrap_or_else(|| panic!("{name} missing"));
            assert_eq!(got.bytes, want, "{name} bytes");
            assert_eq!(got.sha256_hex, sha256_hex(want), "{name} sha256");
        }
        let bundle = set.bundle().expect("bundle from v2");
        assert_eq!(bundle.ptyd.bytes, p.as_slice());
        assert_eq!(bundle.export.bytes, e.as_slice());
        assert_eq!(decode_v2(&blob).expect("decode_v2"), set);
    }

    #[test]
    fn v2_single_other_helper_is_v2_and_has_no_bundle() {
        let a = sample(0x5a, 7001);
        let blob = encode_helpers(&[("k5-agent", &a[..])]).expect("encode");
        assert_eq!(&blob[0..12], MAGIC_V2);
        let set = decode_helpers(&blob).expect("decode");
        assert_eq!(set.entries.len(), 1);
        assert_eq!(set.bundle(), Err(FormatError::MissingHelper(NAME_PTYD.into())));
        // The pair plus one: V2, never V1.
        let (p, e, _) = three();
        let blob = encode_helpers(&[(NAME_PTYD, &p[..]), ("k5-agent", &a[..])]).expect("encode");
        assert_eq!(&blob[0..12], MAGIC_V2);
        let _ = e;
    }

    #[test]
    fn v2_refuses_a_tampered_hash() {
        let (blob, ..) = v2_blob();
        // One hex digit of entry 1's digest (k2-ptyd), kept lowercase hex: the
        // manifest refuses it, and with the manifest resealed, the payload
        // digest does.
        let off = v2_entry_off(&blob, 1) + 16;
        let mut bad = blob.clone();
        bad[off] = if bad[off] == b'0' { b'1' } else { b'0' };
        assert!(matches!(decode_helpers(&bad), Err(FormatError::ManifestMismatch { .. })), "got {:?}", decode_helpers(&bad));
        reseal(&mut bad);
        assert!(
            matches!(decode_helpers(&bad), Err(FormatError::HelperHashMismatch { ref name, .. }) if name == NAME_PTYD),
            "got {:?}",
            decode_helpers(&bad)
        );
        // One payload bit of entry 2 (k5-agent).
        let mut bad = blob.clone();
        let off = v2_entry_off(&blob, 2) + ENTRY_HEADER_LEN_V2 + 99;
        bad[off] ^= 0x01;
        let err = decode_helpers(&bad).expect_err("payload bit flip");
        assert!(matches!(&err, FormatError::HelperHashMismatch { name, .. } if name == "k5-agent"), "got {err:?}");
        assert!(err.to_string().contains("SHA-256 mismatch"), "{err}");
        // An uppercase digit is not a digest.
        let mut bad = blob.clone();
        bad[v2_entry_off(&blob, 0) + 16] = b'A';
        assert_eq!(decode_helpers(&bad), Err(FormatError::HelperInvalidSha256Hex { name: NAME_EXPORT.into() }));
    }

    #[test]
    fn v2_refuses_a_tampered_length() {
        let (blob, ..) = v2_blob();
        for (idx, delta) in [(0usize, 1i64), (0, -1), (1, 16), (2, -16), (2, 1)] {
            let off = v2_entry_off(&blob, idx) + 8;
            let mut bad = blob.clone();
            let len = u64::from_le_bytes(bad[off..off + 8].try_into().unwrap());
            bad[off..off + 8].copy_from_slice(&((len as i64 + delta) as u64).to_le_bytes());
            assert!(decode_helpers(&bad).is_err(), "entry {idx} length {delta:+} must be refused");
        }
        // Length past the end of the blob: truncation, not a panic.
        let off = v2_entry_off(&blob, 2) + 8;
        let mut bad = blob.clone();
        bad[off..off + 8].copy_from_slice(&(blob.len() as u64).to_le_bytes());
        assert!(matches!(decode_helpers(&bad), Err(FormatError::Truncated { .. })), "got {:?}", decode_helpers(&bad));
        let mut bad = blob.clone();
        bad[off..off + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(decode_helpers(&bad).is_err());
        // total_len disagreeing with the section.
        let mut bad = blob.clone();
        bad[24..32].copy_from_slice(&(blob.len() as u64 + 16).to_le_bytes());
        assert!(matches!(decode_helpers(&bad), Err(FormatError::TotalLenMismatch { .. })));
    }

    #[test]
    fn v2_refuses_truncation_trailing_junk_and_bad_padding() {
        let (blob, ..) = v2_blob();
        assert!(matches!(decode_helpers(&blob[..10]), Err(FormatError::Truncated { .. })));
        assert!(matches!(decode_helpers(&blob[..20]), Err(FormatError::Truncated { .. })));
        let err = decode_helpers(&blob[..blob.len() - 1]).expect_err("truncated");
        assert!(matches!(err, FormatError::TotalLenMismatch { .. }), "got {err:?}");
        assert!(err.to_string().contains("total_len mismatch"));
        // Truncated with total_len patched to match: the entry itself is cut.
        let mut cut = blob[..blob.len() - 32].to_vec();
        let n = cut.len() as u64;
        cut[24..32].copy_from_slice(&n.to_le_bytes());
        assert!(matches!(decode_helpers(&cut), Err(FormatError::Truncated { .. })), "got {:?}", decode_helpers(&cut));
        // Trailing junk even with total_len patched.
        let mut extra = blob.clone();
        extra.extend_from_slice(&[0u8; 16]);
        let n = extra.len() as u64;
        extra[24..32].copy_from_slice(&n.to_le_bytes());
        assert_eq!(decode_helpers(&extra), Err(FormatError::TrailingBytes { version: 2, extra: 16 }));
        // Messages name the version being read.
        assert_eq!(decode_helpers(&extra).unwrap_err().to_string(), "K2_EMBED_V2 has 16 unexpected trailing bytes");
        assert!(err.to_string().starts_with("K2_EMBED_V2 total_len mismatch"), "{err}");
        assert!(decode_helpers(&blob[..20]).unwrap_err().to_string().starts_with("K2_EMBED_V2 truncated at header"));
        assert!(decode_helpers(&blob[..10]).unwrap_err().to_string().starts_with("K2_EMBED truncated at magic"));
        // Non-zero alignment padding after entry 0 (k2-export, 6149 bytes: 11 pad).
        let mut bad = blob.clone();
        let off = v2_entry_off(&blob, 0) + ENTRY_HEADER_LEN_V2 + 6149;
        bad[off] = 0xff;
        assert_eq!(decode_helpers(&bad), Err(FormatError::NonZeroPadding { version: 2, entry: 0 }));
        // Reserved and flags.
        let mut bad = blob.clone();
        bad[v2_entry_off(&blob, 1) + 4] = 1;
        assert!(matches!(decode_helpers(&bad), Err(FormatError::NonZeroReserved { version: 2, entry: 1, .. })));
        let mut bad = blob.clone();
        bad[16] = 1;
        assert_eq!(decode_helpers(&bad), Err(FormatError::NonZeroFlags { version: 2, flags: 1 }));
        // Entry count: zero, more than present, over the bound.
        for count in [0u32, 4, MAX_ENTRIES_V2 + 1] {
            let mut bad = blob.clone();
            bad[20..24].copy_from_slice(&count.to_le_bytes());
            assert!(decode_helpers(&bad).is_err(), "entry_count {count} must be refused");
        }
        // Over the size bound.
        let mut bad = blob.clone();
        bad[24..32].copy_from_slice(&(MAX_TOTAL_LEN_V2 + 1).to_le_bytes());
        assert!(matches!(decode_helpers(&bad), Err(FormatError::TooLarge { .. })));
    }

    #[test]
    fn unknown_versions_are_refused() {
        let (blob, ..) = v2_blob();
        // V2 magic with another version field.
        for v in [0u32, 1, 3, u32::MAX] {
            let mut bad = blob.clone();
            bad[12..16].copy_from_slice(&v.to_le_bytes());
            assert_eq!(decode_helpers(&bad), Err(FormatError::UnsupportedVersion(v)), "version {v}");
        }
        // V1 magic with version 2: never reread as V2.
        let (p, e, _) = three();
        let mut bad = encode_v1(&p, &e).unwrap();
        bad[12..16].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(decode_helpers(&bad), Err(FormatError::UnsupportedVersion(2)));
        // An unknown K2_EMBED_V<n> magic.
        let mut bad = blob.clone();
        bad[0..12].copy_from_slice(b"K2_EMBED_V3\0");
        bad[12..16].copy_from_slice(&3u32.to_le_bytes());
        let err = decode_helpers(&bad).expect_err("v3");
        assert_eq!(err, FormatError::UnknownFormat { magic: "K2_EMBED_V3".into() });
        assert!(err.to_string().contains("unknown K2_EMBED format"), "{err}");
        // Not ours at all.
        let mut bad = blob.clone();
        bad[0] = b'X';
        assert_eq!(decode_helpers(&bad), Err(FormatError::BadMagic { version: 0 }));
        // decode_v1 alone refuses V2.
        assert_eq!(decode_v1(&blob), Err(FormatError::BadMagic { version: 1 }));
    }

    #[test]
    fn duplicate_and_bad_names_are_refused() {
        let (p, e, a) = three();
        // Encoder: duplicates, including the pair's names.
        assert_eq!(
            encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), (NAME_PTYD, &a[..])]),
            Err(FormatError::DuplicateName(NAME_PTYD.into()))
        );
        assert_eq!(encode_v2(&[("k5-agent", &a[..]), ("k5-agent", &p[..])]), Err(FormatError::DuplicateName("k5-agent".into())));
        // Encoder: bad names.
        let long = "a".repeat(NAME_FIELD_LEN + 1);
        for bad in ["", "K5-agent", "k5_agent", "k5 agent", "-k5", "5k", "k5/agent", "k5.agent", "k5-agént", long.as_str()] {
            assert!(
                matches!(encode_helpers(&[(NAME_PTYD, &p[..]), (bad, &a[..])]), Err(FormatError::InvalidName { .. })),
                "name {bad:?} must be refused"
            );
        }
        let max = "a".repeat(NAME_FIELD_LEN);
        assert!(encode_helpers(&[(max.as_str(), &a[..])]).is_ok(), "a 32-byte name is allowed");
        // Encoder: count bounds.
        assert_eq!(encode_helpers(&[]), Err(FormatError::BadEntryCountV2(0)));
        let names: Vec<String> = (0..=MAX_ENTRIES_V2).map(|i| format!("h{i}")).collect();
        let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), a.as_slice())).collect();
        assert_eq!(encode_helpers(&many), Err(FormatError::BadEntryCountV2(MAX_ENTRIES_V2 + 1)));
        // Encoder: small payloads and the hostile export, in V2 too.
        assert!(matches!(encode_helpers(&[("k5-agent", &a[..4096])]), Err(FormatError::HelperTooSmall { .. })));
        let mut hostile = e.clone();
        hostile[100..100 + EXPORT_TEST_HOSTILE_MARKER.len()].copy_from_slice(EXPORT_TEST_HOSTILE_MARKER);
        assert_eq!(
            encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &hostile[..]), ("k5-agent", &a[..])]),
            Err(FormatError::HostileExportBuild)
        );
        // ... and a stub-driver pane, the same way; the marker under another
        // helper's name is that helper's business, not this refusal's.
        let mut stub = a.clone();
        stub[100..100 + PANE_STUB_MARKER.len()].copy_from_slice(PANE_STUB_MARKER);
        assert_eq!(encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), (NAME_PANE, &stub[..])]), Err(FormatError::StubPaneBuild));
        assert!(encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), ("k2-spare", &stub[..])]).is_ok());
        assert_eq!(PANE_STUB_MARKER, b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91", "k2-core's STUB_MARKER (pinned by k2-daemon's pane_embed test)");
        // Decoder: a payload made without the encoder's checks (a crafted
        // or pre-made blob) carrying a stub pane or a hostile export is
        // refused on read too, in V2 and in V1; the marker under another
        // helper's name is still that helper's business.
        let stub_v2 = encode_v2_sorted(&[(NAME_EXPORT, &e[..]), (NAME_PTYD, &p[..]), (NAME_PANE, &stub[..])]).unwrap();
        assert_eq!(decode_v2(&stub_v2), Err(FormatError::StubPaneBuild));
        assert_eq!(decode_helpers(&stub_v2), Err(FormatError::StubPaneBuild));
        let hostile_v2 = encode_v2_sorted(&[(NAME_EXPORT, &hostile[..]), (NAME_PTYD, &p[..]), (NAME_PANE, &a[..])]).unwrap();
        assert_eq!(decode_v2(&hostile_v2), Err(FormatError::HostileExportBuild));
        let spare_v2 = encode_v2_sorted(&[(NAME_EXPORT, &e[..]), (NAME_PTYD, &p[..]), ("k2-spare", &stub[..])]).unwrap();
        assert!(decode_v2(&spare_v2).is_ok());
        let mut near = hostile.clone();
        near[100 + EXPORT_TEST_HOSTILE_MARKER.len() - 1] ^= 0x20;
        let mut hostile_v1 = encode_v1(&p, &near).unwrap();
        let at = hostile_v1.windows(near.len()).position(|w| w == near.as_slice()).expect("the export payload");
        hostile_v1[at..at + near.len()].copy_from_slice(&hostile);
        let (old_sha, new_sha) = (sha256_hex(&near), sha256_hex(&hostile));
        let s = hostile_v1.windows(64).position(|w| w == old_sha.as_bytes()).expect("the export digest");
        hostile_v1[s..s + 64].copy_from_slice(new_sha.as_bytes());
        assert_eq!(decode_v1(&hostile_v1).map(|_| ()), Err(FormatError::HostileExportBuild));
        assert_eq!(decode_helpers(&hostile_v1).map(|_| ()), Err(FormatError::HostileExportBuild));
        assert!(decode_v1(&encode_v1(&p, &near).unwrap()).is_ok(), "the same V1 blob without the marker reads");

        // Decoder: rename entry 2 (k5-agent) to entry 1's name (k2-ptyd): duplicate.
        let (blob, ..) = v2_blob();
        let e1 = v2_entry_off(&blob, 1);
        let e2 = v2_entry_off(&blob, 2);
        let mut dup = blob.clone();
        let field: Vec<u8> = dup[e1 + 80..e1 + 112].to_vec();
        dup[e2 + 80..e2 + 112].copy_from_slice(&field);
        dup[e2..e2 + 4].copy_from_slice(&(NAME_PTYD.len() as u32).to_le_bytes());
        assert_eq!(decode_helpers(&dup), Err(FormatError::DuplicateName(NAME_PTYD.into())));
        // Decoder: out of order (entry 2 renamed to sort before entry 1).
        let mut ooo = blob.clone();
        ooo[e2 + 80..e2 + 88].copy_from_slice(b"k2-aaaa\0");
        ooo[e2..e2 + 4].copy_from_slice(&7u32.to_le_bytes());
        ooo[e2 + 88..e2 + 112].fill(0);
        assert_eq!(decode_helpers(&ooo), Err(FormatError::NamesOutOfOrder { entry: 2 }));
        // Decoder: bad characters, bad name_len, junk after the name.
        let mut bad = blob.clone();
        bad[e2 + 80] = b'K';
        assert!(matches!(decode_helpers(&bad), Err(FormatError::InvalidName { .. })));
        for name_len in [0u32, 33, u32::MAX] {
            let mut bad = blob.clone();
            bad[e2..e2 + 4].copy_from_slice(&name_len.to_le_bytes());
            assert!(matches!(decode_helpers(&bad), Err(FormatError::InvalidName { .. })), "name_len {name_len}");
        }
        let mut bad = blob.clone();
        bad[e2 + 80 + 20] = b'x';
        assert!(matches!(decode_helpers(&bad), Err(FormatError::InvalidName { .. })));
        let mut bad = blob.clone();
        bad[e2..e2 + 4].copy_from_slice(&4u32.to_le_bytes()); // "k5-a" + "gent" left in the field
        assert!(matches!(decode_helpers(&bad), Err(FormatError::InvalidName { .. })));
    }

    #[test]
    fn v2_manifest_refuses_swapped_entries_under_sorted_names() {
        // {k2-export: E, k2-ptyd: P} and the same payloads swapped between
        // the two names: same names, same order, same sizes, each payload
        // still matching its own digest.
        let (p, e, a) = three();
        let good = encode_helpers(&[(NAME_PTYD, &p[..]), (NAME_EXPORT, &e[..]), ("k5-agent", &a[..])]).unwrap();
        let swapped_sealed = encode_helpers(&[(NAME_PTYD, &e[..]), (NAME_EXPORT, &p[..]), ("k5-agent", &a[..])]).unwrap();
        assert_eq!(good.len(), swapped_sealed.len());
        // Sealed on its own it is a valid (different) set...
        let set = decode_helpers(&swapped_sealed).expect("a sealed swap is a well-formed set");
        assert_eq!(set.get(NAME_PTYD).unwrap().bytes, e.as_slice());
        // ...but under the original manifest, the swap is refused.
        let mut swapped = swapped_sealed.clone();
        swapped[MANIFEST_OFF_V2..HEADER_LEN_V2].copy_from_slice(&good[MANIFEST_OFF_V2..HEADER_LEN_V2]);
        let err = decode_helpers(&swapped).expect_err("swapped entries under the old manifest");
        assert!(matches!(err, FormatError::ManifestMismatch { .. }), "got {err:?}");
        assert!(err.to_string().contains("K2_EMBED_V2 manifest SHA-256 mismatch"), "{err}");

        // Renaming one entry (still sorted, still valid) is refused too.
        let mut renamed = good.clone();
        let e2 = v2_entry_off(&good, 2);
        renamed[e2 + 80..e2 + 88].copy_from_slice(b"k5-agenx");
        assert!(matches!(decode_helpers(&renamed), Err(FormatError::ManifestMismatch { .. })));
    }

    #[test]
    fn v2_tampered_manifest_is_refused() {
        let (blob, ..) = v2_blob();
        let mut bad = blob.clone();
        bad[MANIFEST_OFF_V2 + 5] = if bad[MANIFEST_OFF_V2 + 5] == b'0' { b'1' } else { b'0' };
        assert!(matches!(decode_helpers(&bad), Err(FormatError::ManifestMismatch { .. })), "got {:?}", decode_helpers(&bad));
        let mut bad = blob.clone();
        bad[MANIFEST_OFF_V2] = b'A';
        assert_eq!(decode_helpers(&bad), Err(FormatError::InvalidManifestHex));
        let mut bad = blob.clone();
        bad[MANIFEST_OFF_V2..HEADER_LEN_V2].fill(0);
        assert_eq!(decode_helpers(&bad), Err(FormatError::InvalidManifestHex));
        // The test's independent reseal reproduces the encoder's manifest.
        let mut resealed = blob.clone();
        reseal(&mut resealed);
        assert_eq!(resealed, blob, "reseal reproduces the encoder's manifest");
    }

    #[test]
    fn v2_wire_refuses_bad_names_counts_lengths_and_magic() {
        let (blob, ..) = v2_blob();
        let e2 = v2_entry_off(&blob, 2);
        // set_name: write `raw` as entry 2's name with name_len = raw.len(),
        // reseal, and expect InvalidName.
        let bad_name = |raw: &[u8]| {
            let mut bad = blob.clone();
            bad[e2 + 80..e2 + 112].fill(0);
            bad[e2 + 80..e2 + 80 + raw.len()].copy_from_slice(raw);
            bad[e2..e2 + 4].copy_from_slice(&(raw.len() as u32).to_le_bytes());
            reseal(&mut bad);
            let got = decode_helpers(&bad);
            assert!(matches!(got, Err(FormatError::InvalidName { .. })), "name {raw:?}: got {got:?}");
        };
        bad_name(b"k5-\xffgent"); // invalid UTF-8
        bad_name(b"k5\0agent"); // embedded NUL
        bad_name(b".."); // path parent
        bad_name(b"."); // path self
        bad_name(b"k5\\agent"); // backslash
        bad_name(b"\\"); // backslash alone
        bad_name(b"k5/agent"); // slash
        bad_name(b"k5-agent\n"); // control character
        bad_name(b"k5.agent"); // dot

        // entry_count = u32::MAX on a header-only slice: refused, no allocation.
        let mut tiny = blob[..HEADER_LEN_V2].to_vec();
        tiny[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_helpers(&tiny), Err(FormatError::BadEntryCountV2(u32::MAX)));
        let mut big = blob.clone();
        big[20..24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_helpers(&big), Err(FormatError::BadEntryCountV2(u32::MAX)));

        // payload_len 0 and 4096 on the wire (resealed over the entry headers
        // where they stand, since the edit moves where later ones would be).
        let offs: Vec<usize> = (0..3).map(|i| v2_entry_off(&blob, i)).collect();
        for len in [0u64, 4096] {
            let mut bad = blob.clone();
            bad[offs[0] + 8..offs[0] + 16].copy_from_slice(&len.to_le_bytes());
            let mut h = Sha256::new();
            h.update(&bad[..MANIFEST_OFF_V2]);
            for &off in &offs {
                h.update(&bad[off..off + ENTRY_HEADER_LEN_V2]);
            }
            let hex = hex_lower(&h.finalize());
            bad[MANIFEST_OFF_V2..HEADER_LEN_V2].copy_from_slice(hex.as_bytes());
            assert_eq!(
                decode_helpers(&bad),
                Err(FormatError::HelperTooSmall { name: NAME_EXPORT.into(), len: len as usize }),
                "payload_len {len}"
            );
        }

        // A magic one byte off V2's: K2_EMBED_V2X is unknown, not V2.
        let mut bad = blob.clone();
        bad[0..12].copy_from_slice(b"K2_EMBED_V2X");
        assert_eq!(decode_helpers(&bad), Err(FormatError::UnknownFormat { magic: "K2_EMBED_V2X".into() }));
        assert_eq!(decode_v2(&bad), Err(FormatError::BadMagic { version: 2 }));
    }
}
