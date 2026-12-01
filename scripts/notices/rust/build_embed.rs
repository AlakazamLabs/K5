// The third-party notices, compressed for the binary (included by the
// build scripts of k2-daemon, k2-node and k5-cli; the binaries decompress
// it with embedded_text.rs). resources/third-party-notices.txt is about
// 3 MB of text: zlib (flate2, already the crates' own dependency) takes it
// to a fraction of that in each of the three.
//
// The blob: "THIRD-PARTY-NOTICES-Z1:", the compressed length as 8 bytes
// little-endian, then the zlib stream. scripts/notices/notices.py
// check-release finds it in a built binary by that header, decompresses it
// and compares it with the release's list byte for byte.
fn embed_third_party_notices() {
    use std::io::Write;
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let src = manifest.join("../../resources/third-party-notices.txt");
    println!("cargo:rerun-if-changed={}", src.display());
    let text = std::fs::read(&src).unwrap_or_else(|e| panic!("the third-party notices, {}: {e}", src.display()));
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&text).expect("compress the third-party notices");
    let body = z.finish().expect("compress the third-party notices");
    let mut blob = Vec::with_capacity(body.len() + 31);
    blob.extend_from_slice(b"THIRD-PARTY-NOTICES-Z1:");
    blob.extend_from_slice(&(body.len() as u64).to_le_bytes());
    blob.extend_from_slice(&body);
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("third-party-notices.z");
    std::fs::write(&out, blob).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}
