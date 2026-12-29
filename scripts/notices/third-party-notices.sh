#!/usr/bin/env bash
# third-party-notices.sh — the app's third-party notices: one plain-text
# list of every third-party crate in every Rust program K2 ships, made by
# cargo-about from Cargo.lock.
#
#   scripts/notices/third-party-notices.sh install <dir>
#         put the pinned cargo-about at <dir>/cargo-about (sha256 checked)
#   scripts/notices/third-party-notices.sh generate [<cargo-about>] [--out FILE] [--report FILE]
#                                                [-p <package>]... [--source-contact <text>]
#         cargo fetch --locked, then one cargo-about run per shipped crate,
#         merged, gated and written to FILE (default: the placeholder's
#         place, resources/third-party-notices.txt; the release build only).
#         -p: only these SHIPPED programs (repeatable; --out required), and
#         the helpers k2-daemon embeds with it (scripts/linux-ptyd-embed.sh's
#         k2_<name>_build_for_embed functions and its helper lists): a list that names only what they ship (the
#         sections of NOTICE.md and the supplement by scripts/notices/
#         sections.toml). A partner brand's build (K2_BRAND_DIR) needs
#         --source-contact: who gives a copy of the source on request; its
#         list never names K2 or links K2's repository. scripts/notices/
#         OUTPUT.md says how a partner build uses it.
#   scripts/notices/third-party-notices.sh clarify <cargo-about> [<dir>]
#         network, once per new crate: the upstream licence files of the
#         crates that ship none, into scripts/notices/clarify (checked in)
#   scripts/notices/third-party-notices.sh ci <dir>
#         install <dir>, then generate to <dir>/THIRD-PARTY-NOTICES.txt:
#         the gate, with nothing in the tree changed (checks.sh audit), and
#         scripts/check-third-party-notices.sh --list on what it wrote
#   scripts/notices/third-party-notices.sh check-list <file>
#         scripts/check-third-party-notices.sh --list <file> --for-app: the
#         release's list as the one notices file (release.sh Step 1.7)
#   scripts/notices/third-party-notices.sh placeholder-check
#         no cargo: the committed file is the placeholder (checks.sh web)
#   scripts/notices/third-party-notices.sh release-check <notices> [--asset F] [--embedded BIN]...
#         the release's list is generated, the asset beside the release is
#         byte-identical to it, and each binary holds it and no placeholder
#   scripts/notices/third-party-notices.sh use <file> <sha256>
#         a build consumes the release's one list: <file> must have that
#         sha256 and be a generated list; it goes to the placeholder's place
#   scripts/notices/third-party-notices.sh fetch-release <tag> <sha256> [<repo>]
#         a GitHub workflow's `use`: the list from the (draft) release for
#         <tag> (gh release download), checked against <sha256>
#   scripts/notices/third-party-notices.sh check-tree <dir>...
#         every k2-daemon, k2-node and k5-cli (and .exe) under <dir> holds
#         the list now in resources/third-party-notices.txt; none found fails
#   scripts/notices/third-party-notices.sh print-check <notices> <program>...
#         each program's --third-party-notices prints the list byte for byte
#   scripts/notices/third-party-notices.sh linux-doc-config <out.json>
#         the Tauri config for /usr/share/doc/<the brand's package name>/
#   scripts/notices/third-party-notices.sh npm-modules <dir>
#         the renderer's production builds' module IDs (node, bun)
#   scripts/notices/third-party-notices.sh mode
#         generate (each build makes the list) or feed (one list fed in)
#   scripts/notices/third-party-notices.sh build <tools dir>
#         a build's notices step, by mode; prints given or none
#   scripts/notices/third-party-notices.sh features-check
#         no cargo: no release build command turns a feature on or off
#
# Where the list goes. Each program K2 distributes on its own embeds it and
# prints it with --third-party-notices: k2-daemon (whose copy covers
# k2-ptyd, k2-export, k2-deskd and the pane, which ship inside it), k2-node
# and k5. The bash CLI's `k2 --third-party-notices` runs
# `k2-daemon --third-party-notices`. The daemon serves its copy at
# GET /cli/third-party-notices (Settings, General). All of them embed
# resources/third-party-notices.txt; git holds only the placeholder there
# (its marker line is notices.py's MARKER).
#
# Generated once per release: release.sh Step 1.7, on the build Mac, is the
# only place cargo-about runs. Every build path consumes that one file and
# checks what it built holds it: the Mac builds (the file in the tree), the
# compute builds (`use`, the file shipped beside the commit), the GitHub
# workflows (`fetch-release`, from the draft release Step 1.7 uploads it
# to, with its sha256 in the repo variable THIRD_PARTY_NOTICES_SHA256), the
# Arch package (the workflow's tree) and Windows (scp'd with the git
# bundle). The draft's copy is the one beside the release: unsigned, with
# its .sha256. A release refuses to ship the placeholder.
#
# One source for everything:
#   - the programs: SHIPPED in scripts/ci/cargo-deny.sh (`shipped`);
#   - the licence allowlist, the exceptions and the targets: deny.toml,
#     turned into cargo-about's about.toml at run time (never committed);
#   - the project's own notices: NOTICE.md, and the notices no package's
#     own files supply: scripts/notices/supplement.md, both carried as they
#     are (sections 7 and 8; the one notices file);
#   - the upstream licence files of crates that ship none:
#     scripts/notices/clarify (fetched once with `clarify`, checked in).
# Each run: --manifest-path <crate>/Cargo.toml (that crate the one root),
# its default features (every shipped build uses them: features-check
# fails a release build command that adds --features, --all-features or
# --no-default-features), the deny.toml targets, --frozen (Cargo.lock
# read, never updated; no network for cargo-about either). cargo fetch
# --locked first gets every crate's source for every target.
#
# Every licence, copyright and NOTICE file a package ships, anywhere in
# it, goes in verbatim. A crate that ships none is covered by, in order: the
# licence files of the source-tree folder above it (a vendored path crate),
# its checked-in upstream files, a licence option that needs no copyright
# line (Apache-2.0, Zlib, 0BSD, MIT-0, CC0-1.0), or its Cargo authors when
# upstream has no file either (the report lists those).
#
# The gate (generate fails, naming each crate): no licence expression, no
# licence text, a licence that is neither on the allowlist nor the crate's
# recorded exception, a crate with no notice of its own by the order above.
# cargo-about's own --fail refuses the first three, first.
#
# cargo-about is a build-time tool (MIT OR Apache-2.0), never a dependency:
# scripts/ci/pane-dep-guard.sh checks no shipped tree has it. Each pinned
# build has two sums: its release tarball's, and the cargo-about binary's
# inside it. install checks the tarball, then the extracted binary, before
# using it; an install already there is re-hashed every time and refused
# (never replaced) when it is not the pinned binary. Bumping: pick a release
# at least two weeks old, take its three .tar.gz sums from
# https://github.com/EmbarkStudios/cargo-about/releases, check each against
# its .sha256 file there, extract each and hash its cargo-about, and replace
# VERSION and all six sums in one commit.
#
# Needs the internet: the release download and cargo fetch (crates.io).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
NOTICES="$ROOT/resources/third-party-notices.txt"
PY="$ROOT/scripts/notices/notices.py"
CARGO_ABOUT_VERSION="0.9.3"

# <target> <the release tarball's sha256> <its cargo-about binary's sha256>.
# The binary sums: each pinned tarball downloaded from
# https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/cargo-about-0.9.3-<target>.tar.gz,
# checked against the tarball sum here, extracted, and its
# cargo-about-0.9.3-<target>/cargo-about hashed (sha256sum): 16102728,
# 15205176 and 14222256 bytes.
asset() {
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64)  echo "x86_64-unknown-linux-musl 3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 e902609296601f873c08ca912acea0c37b375128ea3940eb307a76080afb8211" ;;
        Linux-aarch64) echo "aarch64-unknown-linux-musl eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e fcd4948a2b6bffbfc83112de0e6057ff664e23fb4da8fae37c51889e6770b792" ;;
        Darwin-arm64)  echo "aarch64-apple-darwin 45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349 d43f3ad43c48c36eb6c7a5abb2c7104396bea6117273cf0e6b74ad58add27af6" ;;
        *) echo "third-party-notices: no pinned cargo-about $CARGO_ABOUT_VERSION build for $(uname -s)-$(uname -m)" >&2; return 1 ;;
    esac
}

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

install() {
    local dir="${1:?usage: third-party-notices.sh install <dir>}" target sum binsum name tmp got
    read -r target sum binsum < <(asset)
    [ "${#sum}" = 64 ] && [ "${#binsum}" = 64 ] || { echo "third-party-notices: no tarball and binary sums pinned for $target" >&2; return 1; }
    name="cargo-about-$CARGO_ABOUT_VERSION-$target"
    mkdir -p "$dir"
    # A cargo-about already here is used only when it IS the pinned binary,
    # hashed now (before it runs); anything else is refused, never replaced:
    # someone who could write here put it there.
    if [ -e "$dir/cargo-about" ]; then
        got="$(sha256 "$dir/cargo-about")"
        if [ "$got" != "$binsum" ]; then
            echo "third-party-notices: REFUSED: $dir/cargo-about is not the pinned cargo-about $CARGO_ABOUT_VERSION ($target): its sha256 is $got, the pin is $binsum. Not using it and not replacing it: look at how it got there, then remove it by hand." >&2
            return 1
        fi
        [ -x "$dir/cargo-about" ] || { echo "third-party-notices: $dir/cargo-about is the pinned binary but not executable" >&2; return 1; }
        rm -f "$dir/cargo-about.sha256"
        echo "third-party-notices: cargo-about $CARGO_ABOUT_VERSION already at $dir/cargo-about (sha256 ok)"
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
    got="$(sha256 "$tmp/$name/cargo-about")"
    if [ "$got" != "$binsum" ]; then
        rm -rf "$tmp"
        echo "third-party-notices: REFUSED: the cargo-about in $name.tar.gz has sha256 $got, the pin is $binsum (the tarball matched its own pin); nothing installed" >&2
        return 1
    fi
    chmod 0755 "$tmp/$name/cargo-about"
    mv "$tmp/$name/cargo-about" "$dir/cargo-about"
    rm -f "$dir/cargo-about.sha256"
    rm -rf "$tmp"
    "$dir/cargo-about" --version | grep -qx "cargo-about $CARGO_ABOUT_VERSION" \
        || { echo "third-party-notices: $dir/cargo-about is not version $CARGO_ABOUT_VERSION" >&2; return 1; }
    echo "third-party-notices: cargo-about $CARGO_ABOUT_VERSION ($target, sha256 ok) at $dir/cargo-about"
}

# The helpers k2-daemon embeds, by their embed names
# (scripts/linux-ptyd-embed.sh), and the packages they are built from: a
# list for k2-daemon covers them too.
helper_package() {
    case "$1" in
        ptyd) echo k2-ptyd ;;
        export) echo k2-export ;;
        deskd) echo k2-deskd ;;
        pane) echo k5-agent ;;
        *) echo "third-party-notices: k2-daemon embeds a helper '$1' (scripts/linux-ptyd-embed.sh) the notices don't know: add it to helper_package" >&2; return 1 ;;
    esac
}

# The helpers k2-daemon embeds on any platform, each once: every
# k2_<name>_build_for_embed function scripts/linux-ptyd-embed.sh defines,
# and the names in its K2_HELPERS_LINUX and K2_HELPERS_MACOS lists (a tree
# without the named helpers has only the functions). A file that
# names none is refused.
daemon_helpers() {
    local f="$ROOT/scripts/linux-ptyd-embed.sh" h all
    all="$(sed -n -E 's/^k2_([a-z0-9]+)_build_for_embed\(\) *\{.*$/\1/p' "$f")
$(sed -n -E 's/^K2_HELPERS_(LINUX|MACOS)=\((.*)\)$/\2/p' "$f" | tr -d '"' | tr ' ' '\n')"
    all="$(printf '%s\n' $all | awk 'NF && !seen[$0]++')"
    [ -n "$all" ] || { echo "third-party-notices: scripts/linux-ptyd-embed.sh names no helper the daemon embeds (no k2_<name>_build_for_embed, no K2_HELPERS_LINUX or K2_HELPERS_MACOS)" >&2; return 1; }
    for h in $all; do
        helper_package "$h" || return 1
    done
}

generate() {
    local about="cargo-about" out="$NOTICES" report="" plan="" npm="" a contact="" outset=0
    local want=()
    while [ $# -gt 0 ]; do
        case "$1" in
            -p) want+=("${2:?-p needs a package}"); shift ;;
            --source-contact) contact="${2:?--source-contact needs a text}"; shift ;;
            --npm-modules) npm="${2:?--npm-modules needs the folder npm-modules wrote}"; shift ;;
            --out) out="${2:?--out needs a file}"; outset=1; shift ;;
            --report) report="${2:?--report needs a file}"; shift ;;
            --plan) plan="${2:?--plan needs a file}"; shift ;;
            -*) echo "third-party-notices generate: unknown option $1" >&2; return 2 ;;
            *) about="$1" ;;
        esac
        shift
    done
    "$about" --version | grep -qx "cargo-about $CARGO_ABOUT_VERSION" \
        || { echo "third-party-notices: $about is not cargo-about $CARGO_ABOUT_VERSION (install it: $0 install <dir>)" >&2; return 1; }
    local shipped picked=() w h
    shipped="$(bash "$ROOT/scripts/ci/cargo-deny.sh" shipped)" || return 1
    if [ "${#want[@]}" -gt 0 ]; then
        [ "$outset" = 1 ] || { echo "third-party-notices: -p needs --out (where this list goes)" >&2; return 1; }
        for w in "${want[@]}"; do
            printf '%s\n' "$shipped" | grep -q ":$w\$" \
                || { echo "third-party-notices: -p $w is not a shipped program (scripts/ci/cargo-deny.sh SHIPPED: $(printf '%s\n' "$shipped" | sed 's/.*://' | tr '\n' ' '))" >&2; return 1; }
            picked+=("$w")
            if [ "$w" = k2-daemon ]; then
                local helpers
                helpers="$(daemon_helpers)" || return 1
                for h in $helpers; do picked+=("$h"); done
            fi
        done
    fi
    local work runs=() s dir pkg n=0
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-notices.XXXXXX")"
    python3 "$PY" about-toml "$ROOT/deny.toml" "$work/about.toml" \
        || { echo "third-party-notices: notices.py about-toml failed (it needs a python3 with tomllib, 3.11 or newer; this one is $(python3 --version 2>&1))" >&2; rm -rf "$work"; return 1; }
    echo "── cargo fetch --locked (every target's sources) ──"
    (cd "$ROOT" && cargo fetch --locked)
    while IFS= read -r s; do
        dir="${s%%:*}" pkg="${s#*:}"
        if [ "${#picked[@]}" -gt 0 ] && ! grep -qx -- "$pkg" <<<"$(printf '%s\n' "${picked[@]}")"; then
            continue
        fi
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
    done < <(printf '%s\n' "$shipped")
    [ "$n" -gt 0 ] || { echo "third-party-notices: SHIPPED is empty" >&2; rm -rf "$work"; return 1; }
    # The resolved graph, for the bundled-code gate (which build tools each
    # crate really uses).
    (cd "$ROOT" && cargo metadata --locked --offline --format-version 1) > "$work/metadata.json"
    a=(merge --root "$ROOT" --about-version "$CARGO_ABOUT_VERSION" --out "$out" --metadata "$work/metadata.json")
    [ -z "$report" ] || a+=(--report "$report")
    [ -z "$plan" ] || a+=(--plan "$plan")
    [ -z "$contact" ] || a+=(--source-contact "$contact")
    # A list for part of the programs: the bundled-code rows of the others
    # are left out (named in the report), not refused as stale.
    [ "${#picked[@]}" -eq 0 ] || a+=(--partial yes)
    # The desktop app's program: SHIPPED's src-tauri entry.
    local appprog
    appprog="$(printf '%s\n' "$shipped" | awk -F: '$1 == "src-tauri" { print $2 }')"
    [ -z "$appprog" ] || a+=(--app-program "$appprog")
    if [ -n "$npm" ]; then
        [ -s "$npm/modules-desktop.json" ] && [ -s "$npm/modules-web.json" ] \
            || { echo "third-party-notices: $npm has no modules-desktop.json and modules-web.json (run npm-modules)" >&2; rm -rf "$work"; return 1; }
        a+=(--npm "desktop=$npm/modules-desktop.json" --npm "web=$npm/modules-web.json")
    fi
    if ! python3 "$PY" "${a[@]}" "${runs[@]}"; then
        rm -rf "$work"
        return 1
    fi
    rm -rf "$work"
    echo "third-party-notices: $n shipped crates -> $out"
}

# clarify <cargo-about> [<dir>]: fetch, once, the upstream licence files of
# the crates that ship none (scripts/notices/clarify.py; network, public
# repositories only) into <dir> (default scripts/notices/clarify, which is
# checked in), then generate again with them. The build never fetches.
clarify() {
    local about="${1:?usage: third-party-notices.sh clarify <cargo-about> [<dir>]}" dir="${2:-$ROOT/scripts/notices/clarify}" work
    work="$(mktemp -d "${TMPDIR:-/tmp}/k2-notices-clarify.XXXXXX")"
    generate "$about" ${K2_NOTICES_NPM_MODULES:+--npm-modules "$K2_NOTICES_NPM_MODULES"} --out "$work/first.txt" --plan "$work/plan.json" || true
    [ -s "$work/plan.json" ] || { echo "third-party-notices: generate wrote no plan (it failed before the clarification step)" >&2; rm -rf "$work"; return 1; }
    python3 "$ROOT/scripts/notices/clarify.py" "$work/plan.json" "$dir" || { rm -rf "$work"; return 1; }
    rm -rf "$work"
}

# use <file> <sha256>: put the release's one list in the placeholder's place.
use_list() {
    local file="${1:?usage: third-party-notices.sh use <file> <sha256>}" want="${2:?usage: third-party-notices.sh use <file> <sha256>}" got
    [ -s "$file" ] || { echo "third-party-notices: the release's list is missing: $file" >&2; return 1; }
    got="$(sha256 "$file")"
    [ "$got" = "$want" ] || { echo "third-party-notices: $file has sha256 $got, the release's list is $want" >&2; return 1; }
    python3 "$PY" check-release "$file" >/dev/null || { python3 "$PY" check-release "$file"; return 1; }
    cp "$file" "$NOTICES"
    echo "third-party-notices: the release's list ($want) is in $NOTICES"
}

# fetch-release <tag> <sha256> [<repo>]: the list from the release (a draft
# until Step 9 publishes it), then use.
fetch_release() {
    local tag="${1:?usage: third-party-notices.sh fetch-release <tag> <sha256> [<repo>]}" want="${2:-}" repo="${3:-${GITHUB_REPOSITORY:-}}" d
    [ -n "$want" ] || { echo "third-party-notices: no sha256 for the release's list (the repo variable THIRD_PARTY_NOTICES_SHA256, or the workflow input)" >&2; return 1; }
    [[ "$want" =~ ^[0-9a-f]{64}$ ]] || { echo "third-party-notices: not a sha256: $want" >&2; return 1; }
    d="$(mktemp -d "${TMPDIR:-/tmp}/k2-notices-fetch.XXXXXX")"
    gh release download "$tag" ${repo:+--repo "$repo"} --pattern THIRD-PARTY-NOTICES.txt --dir "$d" \
        || { echo "third-party-notices: the release $tag has no THIRD-PARTY-NOTICES.txt (release.sh Step 1.7 uploads it)" >&2; rm -rf "$d"; return 1; }
    use_list "$d/THIRD-PARTY-NOTICES.txt" "$want" || { rm -rf "$d"; return 1; }
    rm -rf "$d"
}

# check-tree <dir>...: every program under <dir> that prints the notices
# holds the list in the placeholder's place.
check_tree() {
    [ $# -gt 0 ] || { echo "usage: third-party-notices.sh check-tree <dir>..." >&2; return 2; }
    local args=() f n=0
    while IFS= read -r f; do args+=(--embedded "$f"); n=$((n + 1)); done < <(
        find "$@" -type f \( -name k2-daemon -o -name k2-node -o -name k5-cli -o -name 'k2-daemon-linux-*' -o -name 'k2-node-linux-*' \
            -o -name 'k5-cli-linux-*' -o -name k2-daemon.exe -o -name k5-cli.exe \) ! -name '*.sha256' ! -name '*.sig*' | sort)
    [ "$n" -gt 0 ] || { echo "third-party-notices: no k2-daemon, k2-node or k5-cli under $*" >&2; return 1; }
    python3 "$PY" check-release "$NOTICES" "${args[@]}"
}

# npm-modules <dir>: the renderer's two production builds (the app's,
# vite.config.ts, and the hosted web client's, vite.config.web.ts), each
# with Vite's own build into a scratch folder, and the module IDs each
# bundles (vite-modules.mjs) into <dir>/modules-{desktop,web}.json. Needs
# node and bun (bun install --frozen-lockfile first).
npm_modules() {
    local dir="${1:?usage: third-party-notices.sh npm-modules <dir>}"
    mkdir -p "$dir"
    (cd "$ROOT" && bun install --frozen-lockfile >/dev/null) || { echo "third-party-notices: bun install --frozen-lockfile failed" >&2; return 1; }
    # node where there is one; bun runs the same script where there isn't
    # (the k2-linux runners have bun and no node).
    local js=node
    command -v node >/dev/null 2>&1 || js=bun
    (cd "$ROOT" && "$js" scripts/notices/vite-modules.mjs vite.config.ts "$dir/build-desktop" "$dir/modules-desktop.json") || return 1
    (cd "$ROOT" && "$js" scripts/notices/vite-modules.mjs vite.config.web.ts "$dir/build-web" "$dir/modules-web.json") || return 1
    rm -rf "$dir/build-desktop" "$dir/build-web"
}

# mode: how builds get the list, from scripts/notices/mode (one word):
#   generate  each build makes it from the pinned tree (the default):
#             pinned, sha256-checked, offline cargo-about
#   feed      the build Mac's list (release.sh Step 1.7) is fed in and
#             checked by sha256 (the fallback)
# Switching is that one file.
mode() {
    local m
    m="$(tr -d '[:space:]' < "$ROOT/scripts/notices/mode")"
    case "$m" in
        generate|feed) printf '%s\n' "$m" ;;
        *) echo "third-party-notices: scripts/notices/mode is generate or feed, not '$m'" >&2; return 1 ;;
    esac
}

# release_mode <held 0|1> <parallel upload 0|1>: the mode, for release.sh.
# Feed puts the list on a draft release at Step 1.7, which neither a held
# release (promote publishes later) nor Step 9's parallel upload (it makes
# its own draft) expects: feed is refused with either, in one line.
release_mode() {
    local m held="${1:?usage: release-mode <held 0|1> <parallel 0|1>}" par="${2:?usage: release-mode <held 0|1> <parallel 0|1>}"
    m="$(mode)" || return 1
    if [ "$m" = feed ] && [ "$held" = 1 ]; then
        echo "third-party-notices: feed mode can't run with a held release (K2_RELEASE_HOLD=1): its Step 1.7 draft would be published before promote. Set scripts/notices/mode to generate, or release without the hold." >&2
        return 1
    fi
    if [ "$m" = feed ] && [ "$par" != 0 ]; then
        echo "third-party-notices: feed mode can't run with Step 9's parallel upload (K2_RELEASE_UPLOAD_PARALLEL, on by default), which makes its own draft: set K2_RELEASE_UPLOAD_PARALLEL=0, or set scripts/notices/mode to generate." >&2
        return 1
    fi
    printf '%s\n' "$m"
}

# build <tools dir>: what a build runs before it embeds the list, by mode:
# generate it here (generate), or take the fed file (feed: BUILD_NOTICES
# with BUILD_NOTICES_SHA256). Prints given or none.
build_step() {
    local tools="${1:?usage: third-party-notices.sh build <tools dir>}" m
    m="$(mode)" || return 1
    if [ "$m" = generate ]; then
        install "$tools" >&2 || return 1
        npm_modules "$tools/npm" >&2 || return 1
        generate "$tools/cargo-about" --npm-modules "$tools/npm" >&2 || return 1
        echo given
    elif [ -n "${BUILD_NOTICES_SHA256:-}" ]; then
        use_list "${BUILD_NOTICES:?BUILD_NOTICES_SHA256 is set but BUILD_NOTICES is not}" "$BUILD_NOTICES_SHA256" >&2 || return 1
        echo given
    else
        echo "third-party-notices: none fed to this build (feed mode, no BUILD_NOTICES_SHA256): it keeps the placeholder and can't be released" >&2
        echo none
    fi
}

# linux-doc-config <out.json>: the Tauri config the Linux app build adds
# (tauri build --config): the deb and rpm carry the list in
# /usr/share/doc/<the brand's package name>/, the package name being the
# brand's product name as the bundler writes it (lower case, words joined
# by -), from K2_BRAND_DIR's brand.toml (else brand/k2). Prints the folder.
linux_doc_config() {
    local out="${1:?usage: third-party-notices.sh linux-doc-config <out.json>}"
    python3 - "$ROOT" "$out" <<'PY'
import json, os, pathlib, re, sys, tomllib
root, out = pathlib.Path(sys.argv[1]), sys.argv[2]
brand = root / (os.environ.get("K2_BRAND_DIR") or "brand/k2") / "brand.toml"
doc = tomllib.loads(brand.read_text())
product = (doc.get("names") or {}).get("product")
if not product:
    sys.exit(f"third-party-notices: {brand} has no [names] product")
pkg = re.sub(r"[^a-z0-9.+-]+", "-", product.strip().lower()).strip("-")
if not pkg:
    sys.exit(f"third-party-notices: {brand}'s product name {product!r} makes no package name")
folder = f"/usr/share/doc/{pkg}"
files = {f"{folder}/THIRD-PARTY-NOTICES.txt": "../resources/third-party-notices.txt"}
cfg = {"bundle": {"linux": {"deb": {"files": files}, "rpm": {"files": files}}}}
pathlib.Path(out).write_text(json.dumps(cfg, indent=2) + "\n")
print(folder)
PY
}

# print-check <notices> <program>...: each program's --third-party-notices
# prints exactly the list (the daemon and k5 carry their own copies).
print_check() {
    local list="${1:?usage: third-party-notices.sh print-check <notices> <program>...}" p out
    shift
    [ $# -gt 0 ] || { echo "usage: third-party-notices.sh print-check <notices> <program>..." >&2; return 2; }
    out="$(mktemp "${TMPDIR:-/tmp}/k2-notices-print.XXXXXX")"
    for p in "$@"; do
        if ! "$p" --third-party-notices > "$out" || ! cmp -s "$out" "$list"; then
            echo "third-party-notices: $p --third-party-notices does not print $list byte for byte" >&2
            rm -f "$out"
            return 1
        fi
    done
    rm -f "$out"
    echo "third-party-notices: $# program(s) print the list byte for byte"
}

# features-check: the release build commands use each crate's default
# features, as the notices do. Reads the scripts cargo-deny.sh's offline
# check reads, and the workflows and PKGBUILD that build shipped programs.
features_check() {
    python3 - "$ROOT" <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
files = ["scripts/macos-daemon-helper-app.sh", "scripts/lib/build-binaries.sh", "scripts/ci/build-linux-bins.sh",
         "scripts/linux-ptyd-embed.sh", "scripts/windows/build-nsis-release.ps1", "scripts/package-daemon-deb.sh",
         "packaging/arch/PKGBUILD", ".github/workflows/daemon-binaries.yml", ".github/workflows/app-linux.yml",
         ".github/workflows/arch-package.yml", "scripts/ci/build-linux-app.sh"]
flag = re.compile(r"(?<![\w-])(--features|--all-features|--no-default-features)(?![\w-])")
# cargo's short -F (--features), alone or after other short flags (-rF):
# on a line that runs cargo, so grep -F and PowerShell's -Force are not it.
short = re.compile(r"(?<![\w-])-[A-Za-z]*F(?=[\s=\"']|$)")
# ... and -F with its feature attached (-Fairgap, -rFairgap), after a cargo
# subcommand in the same command, so a PowerShell -First on a line that
# names $cargo is not it.
attached = re.compile(r"(?<![\w$-])cargo\s+[\w-]+(?:\s+[^\s;|&()]+)*?\s+-[A-Za-z]*F\w")
cargo = re.compile(r"(?<![\w-])cargo(?![\w-])")
bad, n = [], 0
for rel in files:
    f = root / rel
    if not f.is_file():
        bad.append(f"{rel}: missing (the release build commands are read from it)")
        continue
    n += 1
    joined, cur, start = [], "", 0
    for i, line in enumerate(f.read_text().split("\n"), 1):
        if not cur:
            start = i
        cur += line.rstrip("\\` ") + " " if line.rstrip().endswith(("\\", "`")) else line
        if line.rstrip().endswith(("\\", "`")):
            continue
        joined.append((start, cur))
        cur = ""
    for no, line in joined:
        code = line.strip()
        if code.startswith("#") or re.match(r"^(echo|printf|die|fail|Write-Host|throw)\b", code):
            continue
        code = code.split(" #", 1)[0]
        if flag.search(code) or (cargo.search(code) and (short.search(code) or attached.search(code))):
            bad.append(f"{rel}:{no}: {code[:160]}")
for b in bad:
    print(f"notices features-check: {b}: a shipped build turns a feature on or off; the notices list default features only (add the features to the generator first)", file=sys.stderr)
if bad:
    sys.exit(1)
print(f"notices features-check: {n} release build files, no --features, -F, --all-features or --no-default-features")
PY
}

# Sourced (tests/packaging/third-party-notices-generator.sh): the functions only.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then return 0; fi

case "${1:-}" in
    install) shift; install "$@" ;;
    use) shift; use_list "$@" ;;
    fetch-release) shift; fetch_release "$@" ;;
    check-tree) shift; check_tree "$@" ;;
    features-check) features_check ;;
    print-check) shift; print_check "$@" ;;
    mode) mode ;;
    release-mode) shift; release_mode "$@" ;;
    npm-modules) shift; npm_modules "$@" ;;
    linux-doc-config) shift; linux_doc_config "$@" ;;
    build) shift; build_step "$@" ;;
    clarify) shift; clarify "$@" ;;
    generate) shift; generate "$@" ;;
    ci) shift; d="${1:?usage: third-party-notices.sh ci <dir>}"; install "$d"; npm_modules "$d/npm"
        generate "$d/cargo-about" --npm-modules "$d/npm" --out "$d/THIRD-PARTY-NOTICES.txt" --report "$d/THIRD-PARTY-NOTICES.report.json"
        python3 "$PY" check-release "$d/THIRD-PARTY-NOTICES.txt"
        bash "$ROOT/scripts/check-third-party-notices.sh" --list "$d/THIRD-PARTY-NOTICES.txt" ;;
    placeholder-check) python3 "$PY" check-placeholder "$NOTICES" ;;
    check-list) shift; bash "$ROOT/scripts/check-third-party-notices.sh" --list "${1:?usage: third-party-notices.sh check-list LIST}" --for-app ;;
    release-check) shift; python3 "$PY" check-release "$@" ;;
    *) echo "usage: scripts/notices/third-party-notices.sh install <dir> | generate [<cargo-about>] [--out FILE] [--report FILE] [--plan FILE] | clarify <cargo-about> [<dir>] | ci <dir> | placeholder-check | release-check <notices> [--asset F] [--embedded BIN]... | release-mode <held 0|1> <parallel 0|1> | use <file> <sha256> | fetch-release <tag> <sha256> [<repo>] | check-tree <dir>... | features-check" >&2; exit 2 ;;
esac
