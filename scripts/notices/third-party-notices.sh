#!/usr/bin/env bash
# third-party-notices.sh — the app's third-party notices: one plain-text
# list of every third-party crate in every Rust program K2 ships, made by
# cargo-about from Cargo.lock.
#
#   scripts/notices/third-party-notices.sh install <dir>
#         put the pinned cargo-about at <dir>/cargo-about (sha256 checked)
#   scripts/notices/third-party-notices.sh generate [<cargo-about>] [--out FILE] [--report FILE]
#         cargo fetch --locked, then one cargo-about run per shipped crate,
#         merged, gated and written to FILE (default: the placeholder's
#         place, cli/text/third-party-notices.txt; the release build only)
#   scripts/notices/third-party-notices.sh ci <dir>
#         install <dir>, then generate to <dir>/THIRD-PARTY-NOTICES.txt:
#         the gate, with nothing in the tree changed (checks.sh audit)
#   scripts/notices/third-party-notices.sh placeholder-check
#         no cargo: the committed file is the placeholder (checks.sh web)
#   scripts/notices/third-party-notices.sh release-check <notices> [--asset F] [--embedded BIN]...
#         the release's list is generated, the asset beside the release is
#         byte-identical to it, and each binary holds it and no placeholder
#
# Where the list goes. Each program K2 distributes on its own embeds it and
# prints it with --third-party-notices: k2-daemon (whose copy covers
# k2-ptyd, k2-export, k2-deskd and the pane, which ship inside it), k2-node
# and k5 (the bash CLI and the native front: the same file). The daemon
# serves its copy at GET /cli/third-party-notices (Settings, General). The
# release puts THIRD-PARTY-NOTICES.txt, unsigned, beside its assets.
# All of them read cli/text/third-party-notices.txt. Git holds only the
# placeholder there (its marker line is notices.py's MARKER); a release
# build generates the list into that file first, rebuilds cli/k2
# (scripts/build-cli.sh), builds, runs release-check on what it built, and
# puts the placeholder back. A release refuses to ship the placeholder.
#
# One source for everything:
#   - the programs: SHIPPED in scripts/ci/cargo-deny.sh (`shipped`);
#   - the licence allowlist, the exceptions and the targets: deny.toml,
#     turned into cargo-about's about.toml at run time (never committed);
#   - the fonts: NOTICE.md's Open Font License sections.
# Each run: --manifest-path <crate>/Cargo.toml (that crate the one root),
# its default features (the release's), the deny.toml targets, --frozen
# (Cargo.lock read, never updated; no network for cargo-about either, so
# no licence text is fetched from a crate's git repository: what is in the
# crate's own source is what is listed). cargo fetch --locked first gets
# every crate's source for every target.
#
# NOTICE files: cargo-about has none, so notices.py picks up NOTICE* from
# the top of each crate's source (Apache-2.0 §4(d)), verbatim.
#
# The gate (generate fails, naming each crate): no licence expression, no
# licence text, a licence that is neither on the allowlist nor the crate's
# recorded exception. cargo-about's own --fail refuses the same, first.
#
# cargo-about is a build-time tool (MIT OR Apache-2.0), never a dependency:
# scripts/ci/pane-dep-guard.sh checks no shipped tree has it. Bumping: pick
# a release at least two weeks old, take its four .tar.gz sums from
# https://github.com/EmbarkStudios/cargo-about/releases, check each against
# its .sha256 file there, and replace VERSION and the sums in one commit.
#
# Needs the internet: the release download and cargo fetch (crates.io).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
NOTICES="$ROOT/cli/text/third-party-notices.txt"
PY="$ROOT/scripts/notices/notices.py"
CARGO_ABOUT_VERSION="0.9.3"

asset() {
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64)  echo "x86_64-unknown-linux-musl 3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4" ;;
        Linux-aarch64) echo "aarch64-unknown-linux-musl eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e" ;;
        Darwin-arm64)  echo "aarch64-apple-darwin 45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349" ;;
        *) echo "third-party-notices: no pinned cargo-about $CARGO_ABOUT_VERSION build for $(uname -s)-$(uname -m)" >&2; return 1 ;;
    esac
}

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

install() {
    local dir="${1:?usage: third-party-notices.sh install <dir>}" target sum name tmp got
    read -r target sum < <(asset)
    name="cargo-about-$CARGO_ABOUT_VERSION-$target"
    mkdir -p "$dir"
    if [ -x "$dir/cargo-about" ] && [ -f "$dir/cargo-about.sha256" ] && [ "$(cat "$dir/cargo-about.sha256")" = "$sum" ] \
        && "$dir/cargo-about" --version | grep -qx "cargo-about $CARGO_ABOUT_VERSION"; then
        echo "third-party-notices: cargo-about $CARGO_ABOUT_VERSION already at $dir/cargo-about"
        return 0
    fi
    tmp="$(mktemp -d "$dir/.cargo-about.XXXXXX")"
    curl -fsSL --retry 3 -o "$tmp/$name.tar.gz" \
        "https://github.com/EmbarkStudios/cargo-about/releases/download/$CARGO_ABOUT_VERSION/$name.tar.gz"
    got="$(sha256 "$tmp/$name.tar.gz")"
    if [ "$got" != "$sum" ]; then
        rm -rf "$tmp"
        echo "third-party-notices: sha256 mismatch for $name.tar.gz: got $got, pinned $sum" >&2
        return 1
    fi
    tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
    if [ ! -f "$tmp/$name/cargo-about" ]; then
        rm -rf "$tmp"
        echo "third-party-notices: $name.tar.gz has no $name/cargo-about" >&2
        return 1
    fi
    chmod 0755 "$tmp/$name/cargo-about"
    mv "$tmp/$name/cargo-about" "$dir/cargo-about"
    printf '%s' "$sum" > "$dir/cargo-about.sha256"
    rm -rf "$tmp"
    "$dir/cargo-about" --version | grep -qx "cargo-about $CARGO_ABOUT_VERSION" \
        || { echo "third-party-notices: $dir/cargo-about is not version $CARGO_ABOUT_VERSION" >&2; return 1; }
    echo "third-party-notices: cargo-about $CARGO_ABOUT_VERSION ($target, sha256 ok) at $dir/cargo-about"
}

generate() {
    local about="cargo-about" out="$NOTICES" report="" a
    while [ $# -gt 0 ]; do
        case "$1" in
            --out) out="${2:?--out needs a file}"; shift ;;
            --report) report="${2:?--report needs a file}"; shift ;;
            -*) echo "third-party-notices generate: unknown option $1" >&2; return 2 ;;
            *) about="$1" ;;
        esac
        shift
    done
    "$about" --version | grep -qx "cargo-about $CARGO_ABOUT_VERSION" \
        || { echo "third-party-notices: $about is not cargo-about $CARGO_ABOUT_VERSION (install it: $0 install <dir>)" >&2; return 1; }
    local work runs=() s dir pkg n=0
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-notices.XXXXXX")"
    python3 "$PY" about-toml "$ROOT/deny.toml" "$work/about.toml"
    echo "── cargo fetch --locked (every target's sources) ──"
    (cd "$ROOT" && cargo fetch --locked)
    while IFS= read -r s; do
        dir="${s%%:*}" pkg="${s#*:}"
        [ -f "$ROOT/$dir/Cargo.toml" ] || { echo "third-party-notices: SHIPPED names $dir, which has no Cargo.toml" >&2; rm -rf "$work"; return 1; }
        echo "── cargo-about: $pkg ($dir, default features) ──"
        if ! "$about" --color never generate --frozen --fail --format json -c "$work/about.toml" \
                --manifest-path "$ROOT/$dir/Cargo.toml" -o "$work/$pkg.json"; then
            echo "third-party-notices: cargo-about failed for $pkg" >&2
            rm -rf "$work"
            return 1
        fi
        [ -s "$work/$pkg.json" ] || { echo "third-party-notices: cargo-about wrote nothing for $pkg" >&2; rm -rf "$work"; return 1; }
        runs+=("$pkg=$work/$pkg.json")
        n=$((n + 1))
    done < <(bash "$ROOT/scripts/ci/cargo-deny.sh" shipped)
    [ "$n" -gt 0 ] || { echo "third-party-notices: SHIPPED is empty" >&2; rm -rf "$work"; return 1; }
    a=(merge --root "$ROOT" --about-version "$CARGO_ABOUT_VERSION" --out "$out")
    [ -z "$report" ] || a+=(--report "$report")
    if ! python3 "$PY" "${a[@]}" "${runs[@]}"; then
        rm -rf "$work"
        return 1
    fi
    rm -rf "$work"
    echo "third-party-notices: $n shipped crates -> $out"
}

case "${1:-}" in
    install) shift; install "$@" ;;
    generate) shift; generate "$@" ;;
    ci) shift; d="${1:?usage: third-party-notices.sh ci <dir>}"; install "$d"
        generate "$d/cargo-about" --out "$d/THIRD-PARTY-NOTICES.txt" --report "$d/THIRD-PARTY-NOTICES.report.json"
        python3 "$PY" check-release "$d/THIRD-PARTY-NOTICES.txt" ;;
    placeholder-check) python3 "$PY" check-placeholder "$NOTICES" ;;
    release-check) shift; python3 "$PY" check-release "$@" ;;
    *) echo "usage: scripts/notices/third-party-notices.sh install <dir> | generate [<cargo-about>] [--out FILE] [--report FILE] | ci <dir> | placeholder-check | release-check <notices> [--asset F] [--embedded BIN]..." >&2; exit 2 ;;
esac
