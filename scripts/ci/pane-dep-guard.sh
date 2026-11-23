#!/usr/bin/env bash
# pane-dep-guard.sh — the pane's ACP crate and serde_json's preserve_order
# stay out of the daemon's trees. No build: `cargo tree` only resolves.
#
#   scripts/ci/pane-dep-guard.sh check      the guarded crates are clean
#   scripts/ci/pane-dep-guard.sh selftest   the scan finds both in k5-agent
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
# The scan reads `cargo tree -e normal,build,dev,features` on every target for
# one crate at a time, twice: with its default features and with
# --all-features (CI builds k2-core and k2-daemon with airgap). It fails on
# any line naming agent-client-protocol or `serde_json feature
# "preserve_order"`. It sees trees, not invocations: one cargo run naming a
# pane crate and a daemon crate unifies the feature without either tree
# having it, which only k2-daemon's pin test catches. selftest
# runs the same scan over k5-agent, which has both, and fails if it finds
# either missing: a scan that can't see them guards nothing.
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
    { grep -E '^agent-client-protocol[ -]|^serde_json feature "preserve_order"' <<<"$out" || true; } | sed 's/ (\*)$//' | sort -u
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
    [ "$failed" = 0 ] || return 1
    echo "pane-dep-guard: $n crates clean, default and all features (allowed: ${ALLOWED[*]})"
}

selftest() {
    local hits
    hits="$(scan "$KNOWN_BAD")" || return 1
    grep -q '^agent-client-protocol ' <<<"$hits" || { echo "pane-dep-guard selftest: the scan did not see agent-client-protocol in $KNOWN_BAD" >&2; return 1; }
    grep -q '^serde_json feature "preserve_order"' <<<"$hits" || { echo "pane-dep-guard selftest: the scan did not see serde_json/preserve_order in $KNOWN_BAD" >&2; return 1; }
    echo "pane-dep-guard selftest: the scan finds both in $KNOWN_BAD, so check would fail on such a tree"
}

case "${1:-}" in
    check) check ;;
    selftest) selftest ;;
    *) echo "usage: scripts/ci/pane-dep-guard.sh check|selftest" >&2; exit 2 ;;
esac
