#!/usr/bin/env bash
# linux-ptyd-embed.sh — Linux release daemons carry k2-ptyd inside them
# (PRD prd-k2-ptyd-v1 P84). The headless installer (install-daemon.sh) and
# the daemon self-updater only ever fetch `k2-daemon`, so ptyd rides in the
# daemon binary: crates/k2-daemon/build.rs embeds the file named by
# K2_PTYD_EMBED (and its sha256); K2_REQUIRE_PTYD_EMBED=1 makes a missing
# file a build failure. At run time the daemon writes the embedded bytes to
# ~/.k2/bin/ptyd/<ver>-<sha12>/k2-ptyd (hash-checked) and launches that.
#
# Usage (any Linux daemon build: CI release assets, Arch PKGBUILD, .deb):
#   source scripts/linux-ptyd-embed.sh
#   k2_ptyd_build_for_embed [<rust target triple>]   # builds + exports
#   cargo build --release [--target <triple>] -p k2-daemon --bin k2-daemon
#   assert_daemon_embeds_ptyd path/to/k2-daemon
#
# The export worker rides the same way (prd-k2-core-exports-v1, vs-live
# §3.1): k2_export_build_for_embed exports K2_EXPORT_EMBED (+
# K2_REQUIRE_EXPORT_EMBED=1) and assert_daemon_embeds_export checks the
# daemon carries it; the daemon places it at
# ~/.k2/bin/export/<ver>-<sha12>/k2-export.
#   k2_export_build_for_embed [<rust target triple>]
#   assert_daemon_embeds_export path/to/k2-daemon
#
# The remote desktop helper rides the same way on Linux
# (prd-remote-desktop-tab-v1 D3, vs-live R8b): k2_deskd_build_for_embed
# exports K2_DESKD_EMBED (+ K2_REQUIRE_DESKD_EMBED=1) and
# assert_daemon_embeds_deskd checks it; the daemon places it at
# ~/.k2/bin/deskd/<ver>-<sha12>/k2-deskd and runs it as the console
# session's child. (macOS ships it in K2.app's K2 Screen.app instead.)
#   k2_deskd_build_for_embed [<rust target triple>]
#   assert_daemon_embeds_deskd path/to/k2-daemon
#
# The agent pane rides the same way (§3.2, S2b-2) on Linux (the standalone
# macOS daemon carries the k2_pane_build output in its __K2EMBED payload
# instead): k2_pane_build_for_embed exports K2_PANE_EMBED (+
# K2_REQUIRE_PANE_EMBED=1) and assert_daemon_embeds_pane checks it; the
# daemon places it at
# ~/.k2/bin/<PANE_BINARY_NAME>/<ver>-<sha12>/<PANE_BINARY_NAME>. It is the
# ONLY way any release build makes the pane: its own `cargo build -p
# k5-agent`, never in one invocation with the daemon or another helper (the
# pane's ACP crate turns on serde_json's preserve_order, and cargo unifies
# features across one invocation; scripts/ci/pane-dep-guard.sh release
# checks the shipped daemon's set). Default features only: never the
# stub-driver test build, which build.rs also refuses by its marker.
#   k2_pane_build_for_embed [<rust target triple>]
#   assert_daemon_embeds_pane path/to/k2-daemon
#
# Every embedded helper is named and hashed (crates/k2-daemon/build.rs):
# each assert_daemon_embeds_<x> also checks that the file carries exactly
# one K5HELPER:v1:<x> mark and that the daemon carries exactly one record
# `K5_HELPER_REC v=1 name=<x> sha256=<its sha256>;`; then
#   assert_daemon_helper_set path/to/k2-daemon linux
# checks the daemon's records name exactly the Linux helpers (below) and that
# it holds no mark beyond one per helper. Records are Linux-only: a macOS
# daemon (its helpers in its __K2EMBED payload) is refused here.
#
# Sourced: sets no shell options (the PKGBUILD runs with nounset off).

# K2_HELPERS_BEGIN: the helpers a Linux daemon names in its K5_HELPER_REC
# records. Inline in each of the five checkers
# (crates/k2-signer/src/k2daemon.rs, scripts/lib/check-daemon-asset.py,
# scripts/ci/compute_release.py, this file, scripts/k2sign/k2sign.py);
# tests/release/embedded-helpers.sh fails when they differ. Records are
# Linux-only: the standalone macOS daemon carries ptyd, export and the pane
# in its __K2EMBED payload (scripts/macos-daemon-helper-app.sh packs it),
# and the macOS app's daemon embeds nothing. This file checks a daemon this
# tree just built, so it always expects the pane (no version line).
K2_HELPERS_LINUX=("ptyd" "export" "deskd" "pane")
# K2_HELPERS_END

# Build k2-ptyd (release, optional target) and export K2_PTYD_EMBED (an
# absolute path: build.rs hands it to include_bytes! from OUT_DIR) plus
# K2_REQUIRE_PTYD_EMBED=1 for the daemon build that follows.
k2_ptyd_build_for_embed() {
    local target="${1:-}" dir
    if [ -n "$target" ]; then
        cargo build --release --target "$target" -p k2-ptyd --bin k2-ptyd \
            || { echo "FATAL: k2-ptyd build failed ($target)" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/$target/release"
    else
        cargo build --release -p k2-ptyd --bin k2-ptyd \
            || { echo "FATAL: k2-ptyd build failed" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/release"
    fi
    [ -x "$dir/k2-ptyd" ] || { echo "FATAL: k2-ptyd missing at $dir/k2-ptyd after cargo build" >&2; return 1; }
    K2_PTYD_EMBED="$(cd "$dir" && pwd)/k2-ptyd"
    K2_REQUIRE_PTYD_EMBED=1
    export K2_PTYD_EMBED K2_REQUIRE_PTYD_EMBED
    echo "  k2-ptyd built for embedding: $K2_PTYD_EMBED"
}

# Build k2-export (release, optional target; never --features
# test-hostile) and export K2_EXPORT_EMBED + K2_REQUIRE_EXPORT_EMBED=1.
k2_export_build_for_embed() {
    local target="${1:-}" dir
    if [ -n "$target" ]; then
        cargo build --release --target "$target" -p k2-export --bin k2-export \
            || { echo "FATAL: k2-export build failed ($target)" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/$target/release"
    else
        cargo build --release -p k2-export --bin k2-export \
            || { echo "FATAL: k2-export build failed" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/release"
    fi
    [ -x "$dir/k2-export" ] || { echo "FATAL: k2-export missing at $dir/k2-export after cargo build" >&2; return 1; }
    if grep -a -q K2_EXPORT_TEST_HOSTILE_ENABLED "$dir/k2-export"; then
        echo "FATAL: $dir/k2-export is a test-hostile build; never embed it" >&2
        return 1
    fi
    K2_EXPORT_EMBED="$(cd "$dir" && pwd)/k2-export"
    K2_REQUIRE_EXPORT_EMBED=1
    export K2_EXPORT_EMBED K2_REQUIRE_EXPORT_EMBED
    echo "  k2-export built for embedding: $K2_EXPORT_EMBED"
}

# Build k2-deskd (release, optional target; never --features xvfb-tests)
# and export K2_DESKD_EMBED + K2_REQUIRE_DESKD_EMBED=1.
k2_deskd_build_for_embed() {
    local target="${1:-}" dir
    if [ -n "$target" ]; then
        cargo build --release --target "$target" -p k2-deskd --bin k2-deskd \
            || { echo "FATAL: k2-deskd build failed ($target)" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/$target/release"
    else
        cargo build --release -p k2-deskd --bin k2-deskd \
            || { echo "FATAL: k2-deskd build failed" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/release"
    fi
    [ -x "$dir/k2-deskd" ] || { echo "FATAL: k2-deskd missing at $dir/k2-deskd after cargo build" >&2; return 1; }
    K2_DESKD_EMBED="$(cd "$dir" && pwd)/k2-deskd"
    K2_REQUIRE_DESKD_EMBED=1
    export K2_DESKD_EMBED K2_REQUIRE_DESKD_EMBED
    echo "  k2-deskd built for embedding: $K2_DESKD_EMBED"
}

# The marker every stub-driver test build of the pane carries
# (crates/k5-agent/src/driver/stub.rs, k2_core::pane::binary::STUB_MARKER;
# crates/k2-daemon/build.rs refuses it too).
K2_PANE_STUB_MARKER="PANE_STUB_DRIVER_TEST_BUILD_7f3a91"

# k2_pane_build [<rust target triple>]: THE one way any build makes the
# agent pane (release, its own cargo invocation, default features).
# Refuses a stub-driver test build. Sets K2_PANE_BUILT to the file.
#
# The release path maps (scripts/lib/build-paths.sh): used when the caller
# set them up (k2_release_path_maps: K2_RELEASE_RUSTFLAGS and the
# K2_RELEASE_CC_DIR wrappers, as the macOS app build does), never merely
# because k2_path_mapped is defined (build-linux-bins.sh and build-local.sh
# source build-paths.sh for its build-path check and map their own way).
# Half set up (one of the two) is a caller's mistake: refused, loudly.
k2_pane_build() {
    local target="${1:-}" dir run=()
    if [ -n "${K2_RELEASE_RUSTFLAGS:-}" ] && [ -d "${K2_RELEASE_CC_DIR:-}" ]; then
        run=(k2_path_mapped)
    elif [ -n "${K2_RELEASE_RUSTFLAGS:-}" ] || [ -n "${K2_RELEASE_CC_DIR:-}" ]; then
        echo "FATAL: k2_pane_build: the release path maps are half set up (K2_RELEASE_RUSTFLAGS $([ -n "${K2_RELEASE_RUSTFLAGS:-}" ] && echo set || echo unset), K2_RELEASE_CC_DIR '${K2_RELEASE_CC_DIR:-}'); call k2_release_path_maps first, or neither" >&2
        return 1
    fi
    if [ -n "$target" ]; then
        ${run[@]+"${run[@]}"} cargo build --release --target "$target" -p k5-agent --bin k5-agent \
            || { echo "FATAL: the agent pane (k5-agent) build failed ($target)" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/$target/release"
    else
        ${run[@]+"${run[@]}"} cargo build --release -p k5-agent --bin k5-agent \
            || { echo "FATAL: the agent pane (k5-agent) build failed" >&2; return 1; }
        dir="${CARGO_TARGET_DIR:-target}/release"
    fi
    [ -x "$dir/k5-agent" ] || { echo "FATAL: k5-agent missing at $dir/k5-agent after cargo build" >&2; return 1; }
    if grep -a -q "$K2_PANE_STUB_MARKER" "$dir/k5-agent"; then
        echo "FATAL: $dir/k5-agent is a stub-driver test build; it never ships" >&2
        return 1
    fi
    K2_PANE_BUILT="$(cd "$dir" && pwd)/k5-agent"
    echo "  the agent pane built: $K2_PANE_BUILT"
}

# Build the agent pane (k2_pane_build) and export K2_PANE_EMBED +
# K2_REQUIRE_PANE_EMBED=1 for the daemon build that follows.
k2_pane_build_for_embed() {
    k2_pane_build "${1:-}" || return 1
    K2_PANE_EMBED="$K2_PANE_BUILT"
    K2_REQUIRE_PANE_EMBED=1
    export K2_PANE_EMBED K2_REQUIRE_PANE_EMBED
    echo "  the agent pane built for embedding: $K2_PANE_EMBED"
}

# _k2_count_of FILE ERE: how many times ERE occurs in FILE's bytes.
_k2_count_of() {
    { LC_ALL=C grep -a -o -E "$2" "$1" || true; } | wc -l | tr -d ' '
}

# _k2_helper_named DAEMON FILE NAME SHA: FILE (a helper the daemon embeds)
# carries exactly one name mark, K5HELPER:v1:NAME NUL-ended, and DAEMON
# carries exactly one record for NAME, with SHA.
_k2_helper_named() {
    local daemon="$1" file="$2" name="$3" sha="$4" n marks recs flag
    n="$(_k2_count_of "$file" 'K5HELPER:')"
    # Real newlines out of the way, then each NUL ends a line: a mark is a
    # line that ends in K5HELPER:v1:<name> (the \001 after the file: a mark
    # at its very end, with no NUL, ends no line).
    marks="$({ cat "$file"; printf '\001'; } | LC_ALL=C tr '\n\000' '\001\n' | { LC_ALL=C grep -a -o -E 'K5HELPER:v1:[a-z0-9-]{1,32}$' || true; })"
    if [ "$n" != 1 ] || [ "$marks" != "K5HELPER:v1:$name" ]; then
        echo "FATAL: $file carries $n K5HELPER marks (${marks:-none well-formed}), not exactly one K5HELPER:v1:$name" >&2
        return 1
    fi
    # A test build is never embedded (the helper's own bytes only; k2-core
    # in the daemon defines the pane's stub marker).
    case "$name" in
        pane) flag=PANE_STUB_DRIVER_TEST_BUILD_7f3a91 ;;
        export) flag=K2_EXPORT_TEST_HOSTILE_ENABLED ;;
        *) flag="" ;;
    esac
    if [ -n "$flag" ] && LC_ALL=C grep -a -q -F "$flag" "$file"; then
        echo "FATAL: $file is a test build ($flag): never embedded as k2-$name" >&2
        return 1
    fi
    recs="$(_k2_count_of "$daemon" "K5_HELPER_REC v=1 name=$name sha256=$sha;")"
    if [ "$recs" != 1 ] || [ "$(_k2_count_of "$daemon" "K5_HELPER_REC v=[0-9]+ name=$name ")" != 1 ]; then
        echo "FATAL: $daemon does not carry exactly one record K5_HELPER_REC v=1 name=$name sha256=${sha:0:12}… (found $recs)" >&2
        return 1
    fi
}

# Fail unless DAEMON's records name exactly the Linux helpers
# (K2_HELPERS_LINUX), each once, every record is well formed, and its bytes
# hold one name mark per helper and no other (each embedded file was
# checked to carry exactly one). PLATFORM is linux: records are Linux-only
# (the macOS daemon's helpers are in its __K2EMBED payload, checked by
# tests/release/own-daemon-checkers.sh macos).
assert_daemon_helper_set() {
    local daemon="$1" platform="$2" want sorted got total marks
    case "$platform" in
        linux) want="${K2_HELPERS_LINUX[*]}" ;;
        macos) echo "FATAL: assert_daemon_helper_set: a macOS daemon carries no K5_HELPER_REC records: it names its helpers in its __K2EMBED payload only (use the default macho mode; tests/release/own-daemon-checkers.sh macos checks it)" >&2; return 1 ;;
        *) echo "FATAL: assert_daemon_helper_set: platform is linux (got '$platform')" >&2; return 1 ;;
    esac
    [ -f "$daemon" ] || { echo "FATAL: daemon binary missing at $daemon" >&2; return 1; }
    total="$(_k2_count_of "$daemon" 'K5_HELPER_REC ')"
    got="$({ LC_ALL=C grep -a -o -E 'K5_HELPER_REC v=1 name=[a-z0-9-]{1,32} sha256=[0-9a-f]{64};' "$daemon" || true; } | sed -E 's/^K5_HELPER_REC v=1 name=([a-z0-9-]+) .*/\1/' | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')"
    sorted="$(printf '%s\n' $want | LC_ALL=C sort | tr '\n' ' ' | sed 's/ $//')"
    if [ "$got" != "$sorted" ] || [ "$total" != "$(printf '%s\n' $want | wc -l | tr -d ' ')" ]; then
        echo "FATAL: $daemon names helpers [${got}] in $total K5_HELPER_REC record(s); a $platform daemon names exactly [$sorted], one well-formed record each" >&2
        return 1
    fi
    marks="$(_k2_count_of "$daemon" 'K5HELPER:')"
    if [ "$marks" != "$total" ]; then
        echo "FATAL: $daemon holds $marks K5HELPER marks for $total embedded helpers: a mark outside the helpers (or a helper with two)" >&2
        return 1
    fi
    echo "  ✓ $daemon names and hashes its $platform helpers ($want)."
}

_k2_sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# Fail unless DAEMON carries the k2-ptyd that K2_PTYD_EMBED names (build.rs
# stores its sha256 hex next to the bytes).
assert_daemon_embeds_ptyd() {
    local daemon="$1" sha
    [ -n "${K2_PTYD_EMBED:-}" ] && [ -f "$K2_PTYD_EMBED" ] \
        || { echo "FATAL: K2_PTYD_EMBED is not set to a file (run k2_ptyd_build_for_embed first)" >&2; return 1; }
    [ -f "$daemon" ] || { echo "FATAL: daemon binary missing at $daemon" >&2; return 1; }
    sha="$(_k2_sha256_of "$K2_PTYD_EMBED")"
    [ "${#sha}" -eq 64 ] || { echo "FATAL: could not hash $K2_PTYD_EMBED" >&2; return 1; }
    if ! grep -a -q "$sha" "$daemon"; then
        echo "FATAL: $daemon does not embed k2-ptyd (sha256 $sha not found; P84)" >&2
        return 1
    fi
    _k2_helper_named "$daemon" "$K2_PTYD_EMBED" ptyd "$sha" || return 1
    echo "  ✓ $daemon embeds k2-ptyd (sha256 ${sha:0:12}…)."
}

# Fail unless DAEMON carries the k2-export that K2_EXPORT_EMBED names.
assert_daemon_embeds_export() {
    local daemon="$1" sha
    [ -n "${K2_EXPORT_EMBED:-}" ] && [ -f "$K2_EXPORT_EMBED" ] \
        || { echo "FATAL: K2_EXPORT_EMBED is not set to a file (run k2_export_build_for_embed first)" >&2; return 1; }
    [ -f "$daemon" ] || { echo "FATAL: daemon binary missing at $daemon" >&2; return 1; }
    sha="$(_k2_sha256_of "$K2_EXPORT_EMBED")"
    [ "${#sha}" -eq 64 ] || { echo "FATAL: could not hash $K2_EXPORT_EMBED" >&2; return 1; }
    if ! grep -a -q "$sha" "$daemon"; then
        echo "FATAL: $daemon does not embed k2-export (sha256 $sha not found)" >&2
        return 1
    fi
    _k2_helper_named "$daemon" "$K2_EXPORT_EMBED" export "$sha" || return 1
    echo "  ✓ $daemon embeds k2-export (sha256 ${sha:0:12}…)."
}

# Fail unless DAEMON carries the agent pane that K2_PANE_EMBED names.
assert_daemon_embeds_pane() {
    local daemon="$1" sha
    [ -n "${K2_PANE_EMBED:-}" ] && [ -f "$K2_PANE_EMBED" ] \
        || { echo "FATAL: K2_PANE_EMBED is not set to a file (run k2_pane_build_for_embed first)" >&2; return 1; }
    [ -f "$daemon" ] || { echo "FATAL: daemon binary missing at $daemon" >&2; return 1; }
    sha="$(_k2_sha256_of "$K2_PANE_EMBED")"
    [ "${#sha}" -eq 64 ] || { echo "FATAL: could not hash $K2_PANE_EMBED" >&2; return 1; }
    if ! grep -a -q "$sha" "$daemon"; then
        echo "FATAL: $daemon does not embed the agent pane (sha256 $sha not found)" >&2
        return 1
    fi
    _k2_helper_named "$daemon" "$K2_PANE_EMBED" pane "$sha" || return 1
    echo "  ✓ $daemon embeds the agent pane (sha256 ${sha:0:12}…)."
}

# Fail unless DAEMON carries the k2-deskd that K2_DESKD_EMBED names.
assert_daemon_embeds_deskd() {
    local daemon="$1" sha
    [ -n "${K2_DESKD_EMBED:-}" ] && [ -f "$K2_DESKD_EMBED" ] \
        || { echo "FATAL: K2_DESKD_EMBED is not set to a file (run k2_deskd_build_for_embed first)" >&2; return 1; }
    [ -f "$daemon" ] || { echo "FATAL: daemon binary missing at $daemon" >&2; return 1; }
    sha="$(_k2_sha256_of "$K2_DESKD_EMBED")"
    [ "${#sha}" -eq 64 ] || { echo "FATAL: could not hash $K2_DESKD_EMBED" >&2; return 1; }
    if ! grep -a -q "$sha" "$daemon"; then
        echo "FATAL: $daemon does not embed k2-deskd (sha256 $sha not found; vs-live R8b)" >&2
        return 1
    fi
    _k2_helper_named "$daemon" "$K2_DESKD_EMBED" deskd "$sha" || return 1
    echo "  ✓ $daemon embeds k2-deskd (sha256 ${sha:0:12}…)."
}
