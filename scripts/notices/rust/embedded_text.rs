// The third-party notices this binary carries, as built: the generated
// list in a release, the placeholder in any other build. Stored compressed
// (scripts/notices/rust/build_embed.rs writes it at build time) and
// decompressed once, on first read, to the file's exact bytes. Included by
// k2-daemon, k2-node and k5-cli.

/// The blob the build script wrote: a header, the compressed length, the
/// zlib stream.
static NOTICES_BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/third-party-notices.z"));
/// The header's length ("THIRD-PARTY-NOTICES-Z1:", 23 bytes) and the
/// length field's (8).
const NOTICES_HEAD: usize = 23 + 8;

/// The text, byte for byte resources/third-party-notices.txt as built. A
/// broken blob (the build and the release check make one very unlikely)
/// panics on first read naming this program; the lock stays poisoned.
pub static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use std::io::Read;
    let field: [u8; 8] = NOTICES_BLOB
        .get(23..NOTICES_HEAD)
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .expect(concat!(env!("CARGO_PKG_NAME"), ": the embedded third-party notices blob has no length field (a broken build)"));
    let len = u64::from_le_bytes(field) as usize;
    let body = NOTICES_BLOB
        .get(NOTICES_HEAD..NOTICES_HEAD.saturating_add(len))
        .expect(concat!(env!("CARGO_PKG_NAME"), ": the embedded third-party notices blob is shorter than its length field (a broken build)"));
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(body)
        .read_to_string(&mut text)
        .expect(concat!(env!("CARGO_PKG_NAME"), ": the embedded third-party notices decompress to UTF-8 text"));
    text
});

/// How many bytes the notices take in the binary (compressed, with header).
pub fn compressed_len() -> usize {
    NOTICES_BLOB.len()
}
