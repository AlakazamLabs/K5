//! Build script for `k2-desktop`.
//!
//! Embeds the release-built `k2-deskd` binary (path in `K2_DESKD_EMBED`) and
//! its sha256 into `OUT_DIR/deskd_embed.rs`, so a Linux daemon's self-update
//! never leaves deskd a version behind, and its record into
//! `OUT_DIR/deskd_record.rs` (the shared code: ../k2-daemon/helper_embed.rs).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../k2-daemon/helper_embed.rs");
    println!("cargo:rerun-if-changed=../k2-daemon/embed_scheme.rs");
    // One embed scheme per OS (../k2-daemon/embed_scheme.rs): a macOS build
    // given deskd (or any helper) to embed fails; macOS ships deskd in
    // K2 Screen.app and the daemon writes no K5_HELPER_REC record there.
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    for v in EMBED_VARS {
        println!("cargo:rerun-if-env-changed={v}");
    }
    if let Some(why) = macos_embed_refusal(&target_os, |v| std::env::var(v).ok()) {
        panic!("{why}");
    }
    embed_deskd();
    k2_brand::bridge::print_cargo_cfgs();
}

include!("../k2-daemon/helper_embed.rs");
include!("../k2-daemon/embed_scheme.rs");

/// Remote desktop (prd-remote-desktop-tab-v1 D3, vs-live R8b): embed the
/// release-built `k2-deskd` (path in `K2_DESKD_EMBED`) and its sha256, as
/// k2-daemon's build.rs embeds k2-ptyd, so a Linux daemon's self-update
/// (which fetches only `k2-daemon`) never leaves deskd a version behind.
/// macOS ships deskd in `K2 Screen.app` instead and never sets it.
/// `K2_REQUIRE_DESKD_EMBED=1` (Linux release builds) makes a missing binary
/// a build failure. Its record (`deskd_record.rs`: `DESKD_RECORD`, empty
/// when nothing is embedded) goes into the daemon with it; k2-daemon's
/// main.rs keeps it in the binary beside the daemon's own records.
fn embed_deskd() {
    let e = embed_helper("deskd", "K2_DESKD_EMBED", "K2_REQUIRE_DESKD_EMBED", "deskd_embed.rs", "DESKD_EMBED", "vs-live R8b", None);
    let text = e.as_ref().map(record).unwrap_or_default();
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("deskd_record.rs");
    std::fs::write(&out, format!("pub static DESKD_RECORD: &str = {text:?};\n")).expect("write deskd_record.rs");
}
