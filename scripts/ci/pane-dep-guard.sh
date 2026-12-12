#!/usr/bin/env bash
# pane-dep-guard.sh — the pane's ACP crate and serde_json's preserve_order
# stay out of the daemon's trees, and cargo-about out of every tree. No
# build: `cargo tree` only resolves.
#
#   scripts/ci/pane-dep-guard.sh check      the guarded crates are clean
#   scripts/ci/pane-dep-guard.sh selftest   the scan finds both in k5-agent,
#                                           and the filter sees cargo-about
#   scripts/ci/pane-dep-guard.sh release [--expect workspace|daemon] <cargo build args...>
#                                           one release invocation, as cargo
#                                           resolves it: no preserve_order, no
#                                           pane crate, the pinned serde_json set
#   scripts/ci/pane-dep-guard.sh calls      every cargo build of k2-daemon or
#                                           k2-node in the tracked scripts is
#                                           classified (scripts/ci/pane_dep_calls.py)
#   scripts/ci/pane-dep-guard.sh ci         calls, and release on every
#                                           shipped daemon form (both check lists)
#
# Why: agent-client-protocol (the pane's ACP adapter, k5-agent-acp) turns on
# serde_json's `preserve_order`. Cargo unifies features across one
# invocation, so a crate that pulled the ACP crate in, or anything else that
# enabled `preserve_order`, would make every serde_json::Map in that tree
# keep insertion order instead of sorted order: snapshots, JSON hashes and
# signed payloads would change quietly. Every workspace member is guarded
# but the pane's own three (k5-agent, k5-agent-acp, k5-agent-fake), so a new
# crate is guarded by default; k5-agent-profiles (the daemon reads it from
# S8) is one of them.
# k2-daemon's own pin test (pane_link::tests::
# serde_json_maps_iterate_in_sorted_key_order) catches a leak at run time.
#
# cargo-about makes the third-party notices
# (scripts/notices/third-party-notices.sh): a build-time tool, installed
# pinned, never a dependency. Every workspace member's tree, the pane's
# three included, fails on a `cargo-about` line.
#
# The scan reads `cargo tree -e normal,build,dev,features` on every target for
# one crate at a time, twice: with its default features and with
# --all-features (CI builds k2-core and k2-daemon with airgap). It fails on
# any line naming agent-client-protocol or `serde_json feature
# "preserve_order"`. It sees trees, not invocations: one cargo run naming a
# pane crate and a daemon crate unifies the feature without either tree
# having it, which only k2-daemon's pin test catches. selftest
# runs the same scan over k5-agent, which has both, and fails if it finds
# either missing: a scan that can't see them guards nothing.
#
# release closes that gap for the shipped builds (S2b-2). Given the exact
# arguments of one release `cargo build`, it asks cargo itself what that
# call would compile: `cargo build <the same args> -Z unstable-options
# --unit-graph` (RUSTC_BOOTSTRAP=1 lets the pinned stable cargo print it;
# nothing compiles). That is cargo's own package selection (a `--bin` with
# no -p selects every workspace member: there are no default-members) and
# its own feature resolution, per unit and platform. It fails when any
# serde_json unit (library or build script, target or host) has
# preserve_order, when any agent-client-protocol unit is in the graph, and,
# with --expect, when serde_json's library for the shipped target is not
# the pinned set (below). calls checks the build files: each daemon build is an
# approved shape and runs release, with the same arguments, right before it.
#
# Today's serde_json feature sets for the shipped daemon builds: the
# library unit for x86_64-unknown-linux-gnu as cargo's unit graph gives it.
#   workspace  `--workspace --exclude <the pane crates> --bin k2-daemon
#              --bin k2-node` (build-linux-bins.sh, daemon-binaries.yml):
#              the set of serde_json features is
#              alloc,default,float_roundtrip,raw_value,std: no
#              preserve_order and no indexmap, which one call with both
#              binaries' other crates would add
#   daemon     `-p k2-daemon --bin k2-daemon` (the deb, the PKGBUILD)
EXPECT_workspace="alloc,default,float_roundtrip,raw_value,std"
EXPECT_daemon="alloc,default,float_roundtrip,std"
# The pane's crates, which the workspace form leaves out.
PANE_ONLY=(k5-agent k5-agent-acp k5-agent-fake)

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

ALLOWED=(k5-agent k5-agent-acp k5-agent-fake)
KNOWN_BAD=k5-agent

# Every workspace member's package name but the allowed ones.
guarded() {
    cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
allowed = set(sys.argv[1:])
meta = json.load(sys.stdin)
members = set(meta["workspace_members"])
for p in meta["packages"]:
    if p["id"] in members and p["name"] not in allowed:
        print(p["name"])
' "${ALLOWED[@]}" | sort -u
}

# scan <crate> [--all-features]: print the offending lines (sorted, unique);
# exit 2 when cargo tree itself fails.
scan() {
    local out
    if ! out="$(cargo tree --locked -q -e normal,build,dev,features -p "$@" --target all --prefix none 2>&1)"; then
        echo "pane-dep-guard: cargo tree failed for $*:" >&2
        echo "$out" >&2
        return 2
    fi
    filter <<<"$out"
}

# filter: the lines of a `cargo tree --prefix none` output that must stay
# out of a guarded tree.
filter() {
    { grep -E '^agent-client-protocol[ -]|^serde_json feature "preserve_order"|^cargo-about v' || true; } | sed 's/ (\*)$//' | sort -u
}

# Every workspace member's package name: the allowed ones too (cargo-about
# stays out of the pane's trees as well).
members() {
    cargo metadata --locked --no-deps --format-version 1 | python3 -c '
import json, sys
meta = json.load(sys.stdin)
members = set(meta["workspace_members"])
for p in meta["packages"]:
    if p["id"] in members:
        print(p["name"])
' | sort -u
}

check() {
    local c hits failed=0 n=0 list
    list="$(guarded)" || { echo "pane-dep-guard: cargo metadata failed" >&2; return 1; }
    [ -n "$list" ] || { echo "pane-dep-guard: no workspace members found" >&2; return 1; }
    for c in $list; do
        n=$((n + 1))
        for features in default all; do
            if [ "$features" = all ]; then hits="$(scan "$c" --all-features)" || return 1; else hits="$(scan "$c")" || return 1; fi
            if [ -n "$hits" ]; then
                echo "pane-dep-guard: $c's tree ($features features) has what must stay out of it:" >&2
                echo "$hits" | sed 's/^/  /' >&2
                failed=1
            fi
        done
        [ "$failed" = 1 ] || echo "pane-dep-guard: $c: clean (default and all features)"
    done
    local a m=0 all
    all="$(members)" || { echo "pane-dep-guard: cargo metadata failed" >&2; return 1; }
    for a in "${ALLOWED[@]}"; do
        grep -qx "$a" <<<"$all" || { echo "pane-dep-guard: $a is not a workspace member" >&2; return 1; }
        m=$((m + 1))
        for features in default all; do
            if [ "$features" = all ]; then hits="$(scan "$a" --all-features)" || return 1; else hits="$(scan "$a")" || return 1; fi
            hits="$(grep '^cargo-about v' <<<"$hits" || true)"
            if [ -n "$hits" ]; then
                echo "pane-dep-guard: $a's tree ($features features) has cargo-about (a build-time tool, never a dependency):" >&2
                echo "$hits" | sed 's/^/  /' >&2
                failed=1
            fi
        done
    done
    [ "$failed" = 0 ] || return 1
    echo "pane-dep-guard: $n crates clean, default and all features (allowed: ${ALLOWED[*]}); no cargo-about in those or the $m allowed"
}

# release [--expect workspace|daemon] <cargo build args...>: see above.
release() {
    local expect="" want="" graph err a lock=(--locked)
    if [ "${1:-}" = --expect ]; then
        expect="${2:-}"; shift 2 || true
        case "$expect" in workspace) want="$EXPECT_workspace" ;; daemon) want="$EXPECT_daemon" ;;
            *) echo "pane-dep-guard release: --expect is workspace or daemon (got '$expect')" >&2; return 2 ;; esac
    fi
    [ $# -gt 0 ] || { echo "pane-dep-guard release: give the release build's cargo arguments" >&2; return 2; }
    for a in "$@"; do case "$a" in --locked|--frozen) lock=() ;; esac; done
    # Its own throwaway target folder, and no cached rustc info, so nothing
    # this query (with RUSTC_BOOTSTRAP=1, for --unit-graph) leaves behind
    # can reach the real build after it; removed on every way out.
    local tdir rc=0
    tdir="$(mktemp -d "${TMPDIR:-/tmp}/pane-dep-guard.XXXXXX")"
    err="$tdir/err"
    trap 'rm -rf "$tdir"' EXIT
    graph="$(CARGO_TARGET_DIR="$tdir/target" CARGO_CACHE_RUSTC_INFO=0 RUSTC_BOOTSTRAP=1 \
        cargo build ${lock[@]+"${lock[@]}"} "$@" -Z unstable-options --unit-graph 2>"$err")" || rc=$?
    if [ "$rc" != 0 ]; then
        echo "pane-dep-guard release: cargo could not resolve the invocation ($*):" >&2
        cat "$err" >&2
        rm -rf "$tdir"; trap - EXIT
        return 1
    fi
    rm -rf "$tdir"; trap - EXIT
    python3 -c '
import json, sys
args, want = sys.argv[1], sys.argv[2]
g = json.loads(sys.stdin.read())
def name(u):
    return u["pkg_id"].split("#")[-1].split("@")[0].split("/")[-1]
sj = [u for u in g["units"] if name(u) == "serde_json"]
bad = []
for u in sj:
    if "preserve_order" in u["features"]:
        bad.append("serde_json (%s, %s) has preserve_order: %s" % (u.get("platform") or "host", u["mode"], ",".join(sorted(u["features"]))))
acp = sorted({u["pkg_id"].split("#")[-1] for u in g["units"] if name(u).startswith("agent-client-protocol")})
if acp:
    bad.append("the ACP crate is in the graph: " + ", ".join(acp))
# With no --target no unit has a platform: the shipped ones are then those the
# roots reach without going through a build script or a proc macro.
own, todo = set(), list(g.get("roots", []))
while todo:
    i = todo.pop()
    if i in own or {"custom-build", "proc-macro"} & set(g["units"][i]["target"]["kind"]):
        continue
    own.add(i)
    todo += [d["index"] for d in g["units"][i]["dependencies"]]
lib = [(i, u) for i, u in enumerate(g["units"]) if name(u) == "serde_json" and "lib" in u["target"]["kind"] and u["mode"] == "build"]
shipped = [u for _, u in lib if u.get("platform")] or [u for i, u in lib if i in own]
libs = sorted({",".join(sorted(u["features"])) for u in shipped})
roots = {name(g["units"][i]) for i in g.get("roots", [])}
if roots & {"k2-daemon", "k2-node"} and not libs:
    bad.append("it builds %s and the graph has no serde_json library unit: the check would read nothing" % ", ".join(sorted(roots & {"k2-daemon", "k2-node"})))
if want and libs != [want]:
    bad.append("serde_json for the shipped target is %s, the expected set is %s" % (libs or "absent", want))
for x in bad:
    print("pane-dep-guard release: %s (%s)" % (x, args), file=sys.stderr)
if bad:
    sys.exit(1)
print("pane-dep-guard release: clean (%s): serde_json %s, no preserve_order, no agent-client-protocol" % (args, " / ".join(libs) or "not built"))
' "$*" "$want" <<<"$graph"
}

# calls: every tracked shell script, workflow and PKGBUILD, read by
# scripts/ci/pane_dep_calls.py: each `cargo build` of k2-daemon or k2-node,
# in any spelling, is a debug build, an approved release shape guarded by
# release with the same arguments, or a failure (its docstring has the
# rules, and the listed exceptions).
calls() {
    python3 -I "$ROOT/scripts/ci/pane_dep_calls.py" "$ROOT" "${PANE_ONLY[@]}"
}

# ci: what both check lists run (scripts/ci/checks.sh, .github/workflows/
# checks.yml): calls, then release on every shipped daemon form: the
# workspace form for both Linux targets, the deb and PKGBUILD form (no
# --target, as they build), and the macOS sidecar array (read from
# scripts/macos-daemon-helper-app.sh; a failed read fails).
ci() {
    calls
    local t mac=() line
    for t in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
        # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
        release --expect workspace --release --target "$t" --workspace \
            --exclude k5-agent --exclude k5-agent-acp --exclude k5-agent-fake --bin k2-daemon --bin k2-node
    done
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    release --expect daemon --release -p k2-daemon --bin k2-daemon
    line="$(bash -c 'set -euo pipefail; source "$1/scripts/macos-daemon-helper-app.sh" >/dev/null
        [ "${#K2_MAC_SIDECAR_CARGO_ARGS[@]}" -gt 0 ]; printf "%s\n" "${K2_MAC_SIDECAR_CARGO_ARGS[@]}"' _ "$ROOT")"
    while IFS= read -r t; do mac+=("$t"); done <<<"$line"
    [ "${#mac[@]}" -gt 1 ] || { echo "pane-dep-guard ci: no K2_MAC_SIDECAR_CARGO_ARGS read from scripts/macos-daemon-helper-app.sh" >&2; return 1; }
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    release --release --target aarch64-apple-darwin "${mac[@]}"
}

selftest() {
    local hits
    hits="$(scan "$KNOWN_BAD")" || return 1
    grep -q '^agent-client-protocol ' <<<"$hits" || { echo "pane-dep-guard selftest: the scan did not see agent-client-protocol in $KNOWN_BAD" >&2; return 1; }
    grep -q '^serde_json feature "preserve_order"' <<<"$hits" || { echo "pane-dep-guard selftest: the scan did not see serde_json/preserve_order in $KNOWN_BAD" >&2; return 1; }
    # No tree has cargo-about, so the filter is checked on a tree line.
    [ "$(printf 'serde v1.0.0\ncargo-about v0.9.3 (*)\n' | filter)" = "cargo-about v0.9.3" ] \
        || { echo "pane-dep-guard selftest: the filter does not see a cargo-about line" >&2; return 1; }
    # release reads what cargo resolves: one call for both (a --bin
    # with no -p selects every member, the pane's crates too) and the pane
    # named beside the daemon both fail, and so does a set that isn't the
    # expected one; the approved shapes pass.
    local out
    if out="$(release --release --target x86_64-unknown-linux-gnu --bin k2-daemon --bin k2-node 2>&1)"; then
        echo "pane-dep-guard selftest: release passed the old Linux call shape (--bin with no -p): $out" >&2
        return 1
    fi
    grep -q 'serde_json .* has preserve_order' <<<"$out" \
        || { echo "pane-dep-guard selftest: release refused the old call shape, but not for preserve_order: $out" >&2; return 1; }
    if release -p k2-daemon -p k5-agent >/dev/null 2>&1; then
        echo "pane-dep-guard selftest: release passed an invocation with the pane and the daemon together" >&2
        return 1
    fi
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    if release --expect daemon --release --target x86_64-unknown-linux-gnu --workspace --exclude k5-agent --exclude k5-agent-acp --exclude k5-agent-fake --bin k2-daemon --bin k2-node >/dev/null 2>&1; then
        echo "pane-dep-guard selftest: release --expect passed a serde_json set that is not the expected one" >&2
        return 1
    fi
    # The same with no --target, where a build script's serde_json has no
    # platform either: refused, for the daemon's own set alone.
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    if out="$(release --expect workspace --release -p k2-daemon --bin k2-daemon 2>&1)"; then
        echo "pane-dep-guard selftest: release --expect passed a wrong serde_json set with no --target: $out" >&2
        return 1
    fi
    grep -qF "is ['$EXPECT_daemon'], the expected set is $EXPECT_workspace " <<<"$out" \
        || { echo "pane-dep-guard selftest: release refused a wrong set with no --target, but not for the daemon's own: $out" >&2; return 1; }
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    release --expect workspace --release --target x86_64-unknown-linux-gnu --workspace --exclude k5-agent --exclude k5-agent-acp --exclude k5-agent-fake --bin k2-daemon --bin k2-node >/dev/null \
        || { echo "pane-dep-guard selftest: release refused the compute Linux daemon call" >&2; return 1; }
    # release-why: cargo's unit graph of the shipped form is read; nothing compiles.
    release --expect daemon --release --target x86_64-unknown-linux-gnu -p k2-daemon --bin k2-daemon >/dev/null \
        || { echo "pane-dep-guard selftest: release refused the deb's daemon call" >&2; return 1; }
    echo "pane-dep-guard selftest: the scan finds both in $KNOWN_BAD, the filter a cargo-about line, and release (cargo's own unit graph) refuses the old --bin-only call, the pane beside the daemon and a set that isn't the expected one, so each would fail on such a tree"
}

case "${1:-}" in
    check) check ;;
    selftest) selftest ;;
    release) shift; release "$@" ;;
    calls) calls ;;
    ci) ci ;;
    *) echo "usage: scripts/ci/pane-dep-guard.sh check|selftest|calls|ci|release [--expect workspace|daemon] <cargo build args...>" >&2; exit 2 ;;
esac
