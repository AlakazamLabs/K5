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

/// The text, byte for byte resources/third-party-notices.txt as built.
pub static TEXT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use std::io::Read;
    let len = u64::from_le_bytes(NOTICES_BLOB[23..NOTICES_HEAD].try_into().expect("the notices blob's length field")) as usize;
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(&NOTICES_BLOB[NOTICES_HEAD..NOTICES_HEAD + len])
        .read_to_string(&mut text)
        .expect("the embedded third-party notices decompress to UTF-8 text");
    text
});

/// How many bytes the notices take in the binary (compressed, with header).
pub fn compressed_len() -> usize {
    NOTICES_BLOB.len()
}
