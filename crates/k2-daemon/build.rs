//! Build script for `k2-daemon`.
//!
//! Two jobs. (1) k2-ptyd P84: generate `ptyd_embed.rs` — the embedded
//! k2-ptyd binary when `K2_PTYD_EMBED` is set, `None` otherwise (see
//! `embed_ptyd`) — and the same for k2-export and the agent pane (k2-deskd's
//! is k2-desktop's build.rs), plus `embed_records.rs`: one record per embedded
//! helper (see `write_records`). Linux only: a macOS build given a helper to
//! embed fails (`embed_scheme.rs`; its standalone daemon carries them in
//! `__K2EMBED`). (2) Link libkrun for the `k2-vmm-worker` binary — and only
//! on a Linux build with the `sandbox-microvm` feature on. On every other
//! build (the default daemon, any macOS build, feature-off) it emits nothing,
//! so the normal build is completely unaffected and no libkrun is required.
//!
//! libkrun installs into `/usr/local/lib64` on the on-box build host
//! (`k2-sandbox-01`, per `.k2/notes/p2b-onbox-bootstrap.md` §4). We add it to
//! the link search path, link `dylib=krun`, and bake an rpath so the worker
//! finds `libkrun.so` at runtime without `LD_LIBRARY_PATH`.

include!("../../scripts/notices/rust/build_embed.rs");

fn main() {
    // Re-run only when the gating inputs change.
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=helper_embed.rs");
    println!("cargo:rerun-if-changed=embed_scheme.rs");
    // The third-party notices, compressed (src/third_party_notices.rs).
    embed_third_party_notices();
    // Mail OAuth defaults are option_env! in mail/oauth/mod.rs — without
    // these, cargo will not rebuild when CI/.env injects the real clients
    // and a prior compile with REPLACE_ME can stick in the incremental cache.
    println!("cargo:rerun-if-env-changed=K2_GMAIL_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=K2_GMAIL_CLIENT_SECRET");
    println!("cargo:rerun-if-env-changed=K2_MICROSOFT_CLIENT_ID");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let feature_on = std::env::var("CARGO_FEATURE_SANDBOX_MICROVM").is_ok();

    // One embed scheme per OS (embed_scheme.rs): a macOS build given a
    // helper to embed fails; its helpers are packed into __K2EMBED after
    // the build, so it embeds none and writes no record.
    for v in EMBED_VARS {
        println!("cargo:rerun-if-env-changed={v}");
    }
    if let Some(why) = macos_embed_refusal(&target_os, |v| std::env::var(v).ok()) {
        panic!("{why}");
    }
    // k2-deskd's record is k2-desktop's (its build.rs embeds deskd).
    let records = [embed_ptyd(), embed_export(), embed_pane()];
    write_records(&records);
    // The switch to K5: the K2 side (arm, serve, retire modes, the refusal
    // while a switch is pending) only in a brand-k2 build.
    k2_brand::bridge::print_cargo_cfgs();

    // Reserve 1 KiB of Mach-O header padding in `k2-daemon` on macOS so
    // post-link `__K2EMBED,__payload` segment injection (152 B + 16 B for
    // `codesign`'s `LC_CODE_SIGNATURE`) always fits before `__TEXT,__text`
    // without a second compile or link.
    if target_os == "macos" {
        println!("cargo:rustc-link-arg-bin=k2-daemon=-Wl,-headerpad,400");
    }

    // Link libkrun ONLY for linux + sandbox-microvm. Anywhere else: do nothing.
    if target_os != "linux" || !feature_on {
        return;
    }

    // libkrun lib location on the on-box build host. Kept in sync with the
    // LIBKRUN_LIBDIR constant in src/bin/k2-vmm-worker.rs.
    const LIBKRUN_LIBDIR: &str = "/usr/local/lib64";

    // Search path so the linker finds libkrun.so. The actual `-lkrun` is
    // emitted by the `#[link(name = "krun")]` attribute on the worker's extern
    // block (which positions it correctly past the default `--as-needed`); a
    // build-script `rustc-link-lib` lands too early and gets silently dropped.
    println!("cargo:rustc-link-search=native={LIBKRUN_LIBDIR}");
    // rpath so the worker resolves libkrun.so at runtime without env wiring.
    println!("cargo:rustc-link-arg=-Wl,-rpath,{LIBKRUN_LIBDIR}");
}

include!("helper_embed.rs");
include!("embed_scheme.rs");

/// k2-ptyd P84: embed the release-built `k2-ptyd` (path in `K2_PTYD_EMBED`)
/// and its sha256 so the Linux self-update and headless installers deliver
/// ptyd with no new asset. Without the env var the daemon embeds nothing
/// (dev builds use `K2_PTYD_BIN` or the binary beside the daemon).
/// `K2_REQUIRE_PTYD_EMBED=1` (release builds) makes a missing or unreadable
/// binary a build failure.
fn embed_ptyd() -> Option<Embedded> {
    embed_helper("ptyd", "K2_PTYD_EMBED", "K2_REQUIRE_PTYD_EMBED", "ptyd_embed.rs", "PTYD_EMBED", "P84", None)
}

/// Exports (vs-live §3.1): embed the release-built `k2-export` worker (path
/// in `K2_EXPORT_EMBED`) and its sha256, exactly as `embed_ptyd` does, so
/// the Linux daemon downloads carry it with no new asset (the standalone
/// macOS daemon gets it packed into `__K2EMBED` after the build). `K2_REQUIRE_EXPORT_EMBED=1` (release builds) makes
/// a missing or unreadable binary a build failure; a test-hostile build is
/// never embedded.
fn embed_export() -> Option<Embedded> {
    embed_helper(
        "export",
        "K2_EXPORT_EMBED",
        "K2_REQUIRE_EXPORT_EMBED",
        "export_embed.rs",
        "EXPORT_EMBED",
        "vs-live §3.1",
        Some(&b"K2_EXPORT_TEST_HOSTILE_ENABLED"[..]),
    )
}
/// The agent pane (§3.2, S2b-2): embed the release-built pane (path in `K2_PANE_EMBED`: `k5-agent`,
/// built in its own cargo invocation by `k2_pane_build_for_embed`) and its sha256, as `embed_ptyd`
/// does, so the Linux daemons carry it with no new asset (the standalone macOS daemon gets it
/// packed into `__K2EMBED` after the build); k2-core places a hash-checked copy under
/// `~/.k2/bin/<PANE_BINARY_NAME>/`. The macOS app nests it beside the daemon instead and never sets
/// it; Windows has no pane. `K2_REQUIRE_PANE_EMBED=1` (release builds) makes a missing file a build
/// failure, and a stub-driver test build is never embedded: its marker is
/// `k2_core::pane::binary::STUB_MARKER` (pinned by pane_embed.rs's test).
fn embed_pane() -> Option<Embedded> {
    embed_helper(
        "pane",
        "K2_PANE_EMBED",
        "K2_REQUIRE_PANE_EMBED",
        "pane_embed.rs",
        "PANE_EMBED",
        "a release build carries the agent pane",
        Some(&b"PANE_STUB_DRIVER_TEST_BUILD_7f3a91"[..]),
    )
}

/// `OUT_DIR/embed_records.rs`: `EMBED_RECORDS`, one record per embedded
/// helper, `K5_HELPER_REC v=1 name=<name> sha256=<64 hex>;`, in embed order
/// (empty when nothing is embedded: dev builds, the app's daemon). main.rs
/// keeps it in the binary the way it keeps the build marker; the release
/// checkers (k2-signer's k2daemon.rs, check-daemon-asset.py,
/// compute_release.py, linux-ptyd-embed.sh, k2sign.py) read it without
/// running anything. The name comes from the helper's own mark, checked in
/// `embed_helper`; the daemon never holds a mark string itself, so this
/// format shares no text with the mark's.
fn write_records(records: &[Option<Embedded>]) {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("embed_records.rs");
    let text: String = records.iter().flatten().map(record).collect();
    std::fs::write(&out, format!("pub static EMBED_RECORDS: &str = {text:?};\n")).expect("write embed_records.rs");
}
