//! One embed scheme per OS (crates/k2-daemon/embed_scheme.rs, which
//! build.rs runs before it embeds anything): a macOS k2-daemon build given
//! a helper to embed fails, naming the fix; a plain macOS build (nothing
//! set, the app's daemon and dev builds) and every Linux build go on.

include!("../../embed_scheme.rs");

fn one(k: &'static str, x: &'static str) -> impl Fn(&str) -> Option<String> {
    move |v: &str| (v == k).then(|| x.to_string())
}

#[test]
fn a_macos_build_given_a_helper_to_embed_is_refused_naming_the_fix() {
    for (k, x) in [
        ("K2_PTYD_EMBED", "/x/k2-ptyd"),
        ("K2_EXPORT_EMBED", "/x/k2-export"),
        ("K2_PANE_EMBED", "/x/k5-agent"),
        ("K2_REQUIRE_PTYD_EMBED", "1"),
        ("K2_REQUIRE_EXPORT_EMBED", "1"),
        ("K2_REQUIRE_PANE_EMBED", "1"),
        ("K2_DESKD_EMBED", "/x/k2-deskd"),
        ("K2_REQUIRE_DESKD_EMBED", "1"),
    ] {
        let why = macos_embed_refusal("macos", one(k, x)).unwrap_or_else(|| panic!("{k}={x} was not refused"));
        assert!(
            why.starts_with(&format!("{k} set for a macOS k2-daemon build: the macOS daemon carries its helpers in __K2EMBED only"))
                && why.contains("use the default macho mode"),
            "{why}"
        );
        assert_eq!(macos_embed_refusal("linux", one(k, x)), None, "Linux embeds with {k}");
    }
    let all = macos_embed_refusal("macos", |v| Some(if v.starts_with("K2_REQUIRE_") { "1" } else { "/x" }.to_string())).unwrap();
    assert!(all.starts_with(&format!("{} set for a macOS", EMBED_VARS.join(", "))), "{all}");
}

#[test]
fn a_plain_macos_build_goes_on() {
    assert_eq!(macos_embed_refusal("macos", |_| None), None);
    // Empty values and K2_REQUIRE_*=0 count as unset, as embed_helper reads them.
    assert_eq!(macos_embed_refusal("macos", |v| Some(if v.starts_with("K2_REQUIRE_") { "0" } else { "" }.to_string())), None);
}

#[test]
fn the_build_script_refuses_before_it_embeds() {
    let build = include_str!("../../build.rs");
    let refuse = build.find("macos_embed_refusal(&target_os, |v| std::env::var(v).ok())").expect("build.rs runs macos_embed_refusal");
    let embed = build.find("let records = [embed_ptyd(), embed_export(), embed_pane()];").expect("build.rs embeds");
    assert!(refuse < embed, "build.rs embeds before it refuses a macOS embed");
    assert!(build.contains("include!(\"embed_scheme.rs\");"), "build.rs does not include embed_scheme.rs");
}

#[test]
fn k2_desktops_build_script_refuses_before_it_embeds_deskd() {
    // k2-desktop's build.rs embeds deskd into the daemon (DESKD_RECORD): the
    // same refusal runs there first, over the same list, deskd's two in it.
    assert!(EMBED_VARS.contains(&"K2_DESKD_EMBED") && EMBED_VARS.contains(&"K2_REQUIRE_DESKD_EMBED"));
    let build = include_str!("../../../k2-desktop/build.rs");
    let refuse = build
        .find("macos_embed_refusal(&target_os, |v| std::env::var(v).ok())")
        .expect("k2-desktop's build.rs runs macos_embed_refusal");
    let embed = build.find("    embed_deskd();").expect("k2-desktop's build.rs embeds deskd");
    assert!(refuse < embed, "k2-desktop's build.rs embeds deskd before it refuses a macOS embed");
    assert!(build.contains("include!(\"../k2-daemon/embed_scheme.rs\");"), "k2-desktop's build.rs does not include embed_scheme.rs");
    assert!(build.contains("let target_os = std::env::var(\"CARGO_CFG_TARGET_OS\")"), "k2-desktop's build.rs reads the target OS, not the host");
}
