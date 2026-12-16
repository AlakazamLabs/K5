// One embed scheme per OS, included by k2-daemon's build.rs, by
// k2-desktop's build.rs (which embeds deskd) and by k2-daemon's it_misc test
// (embed_scheme): a Linux daemon embeds its helpers with
// include_bytes! and names them in K5_HELPER_REC records; the standalone
// macOS daemon carries them in a __K2EMBED payload that
// scripts/macos-daemon-helper-app.sh packs after the build
// (crates/k2-embed), so no macOS build embeds a helper or writes a record.

/// The helper embed variables a macOS build must never be given.
const EMBED_VARS: [&str; 8] = [
    "K2_PTYD_EMBED",
    "K2_REQUIRE_PTYD_EMBED",
    "K2_EXPORT_EMBED",
    "K2_REQUIRE_EXPORT_EMBED",
    "K2_PANE_EMBED",
    "K2_REQUIRE_PANE_EMBED",
    "K2_DESKD_EMBED",
    "K2_REQUIRE_DESKD_EMBED",
];

/// Why a build for `target_os` with these environment values (`var`) must
/// fail, or None: on macOS, any helper embed file set, or any embed
/// required. Empty values (and `K2_REQUIRE_*=0`) count as unset, as
/// `embed_helper` reads them.
fn macos_embed_refusal(target_os: &str, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    if target_os != "macos" {
        return None;
    }
    let set: Vec<&str> = EMBED_VARS
        .iter()
        .copied()
        .filter(|v| var(v).is_some_and(|x| if v.starts_with("K2_REQUIRE_") { x == "1" } else { !x.is_empty() }))
        .collect();
    (!set.is_empty()).then(|| {
        format!(
            "{} set for a macOS k2-daemon build: the macOS daemon carries its helpers in __K2EMBED only (no include_bytes! embed, no K5_HELPER_REC record); use the default macho mode (scripts/macos-daemon-helper-app.sh packs them with k2-embed-pack)",
            set.join(", ")
        )
    })
}
