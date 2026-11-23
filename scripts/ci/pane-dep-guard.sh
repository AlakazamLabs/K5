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
# signed payloads would change quietly. The guarded crates are the daemon
# and its siblings, and k5-agent-profiles (the daemon reads it from S8).
# k2-daemon's own pin test (pane_link::tests::
# serde_json_maps_iterate_in_sorted_key_order) catches a leak at run time.
#
# The scan reads `cargo tree -e features` (normal, build and dev edges, every
# target) for one crate at a time, and fails on any line naming
# agent-client-protocol or `serde_json feature "preserve_order"`. selftest
# runs the same scan over k5-agent, which has both, and fails if it finds
# either missing: a scan that can't see them guards nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

GUARDED=(k2-core k2-daemon k2-node k5-cli k5-agent-profiles)
KNOWN_BAD=k5-agent

# scan <crate>: print the offending lines (sorted, unique); exit 2 when cargo
# tree itself fails.
scan() {
    local out
    if ! out="$(cargo tree --locked -q -e features -p "$1" --target all --prefix none 2>&1)"; then
        echo "pane-dep-guard: cargo tree failed for $1:" >&2
        echo "$out" >&2
        return 2
    fi
    { grep -E '^agent-client-protocol[ -]|^serde_json feature "preserve_order"' <<<"$out" || true; } | sed 's/ (\*)$//' | sort -u
}

check() {
    local c hits failed=0
    for c in "${GUARDED[@]}"; do
        hits="$(scan "$c")" || return 1
        if [ -n "$hits" ]; then
            echo "pane-dep-guard: $c's tree has what must stay out of it:" >&2
            echo "$hits" | sed 's/^/  /' >&2
            failed=1
        else
            echo "pane-dep-guard: $c: no agent-client-protocol, no serde_json/preserve_order"
        fi
    done
    [ "$failed" = 0 ] || return 1
    echo "pane-dep-guard: ${#GUARDED[@]} crates clean"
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
