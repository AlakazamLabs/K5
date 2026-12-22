#!/usr/bin/env bash
# Check that compiled ignored tests across the crates already built whole by
# scripts/ci/checks.sh rust-test match scripts/ci/ignored-tests.tsv exactly.
# Runs on shard 1 of rust-test right after those crates are compiled so
# `cargo nextest list` hits the warm build cache with zero extra builds.
#
# Pass --workspace to check the entire workspace (excluding the desktop Tauri
# crate k2) with Cargo workspace feature unification resolved automatically
# (for example k2-daemon's dev-dependency enabling k2-rest/testkit).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

TMP="$(mktemp -d "${TMPDIR:-/tmp}/k2-ignored-compiled.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

if [ "${1:-}" = "--workspace" ]; then
    # Exclude the pane crates from the unified workspace call so
    # agent-client-protocol's serde_json/preserve_order never unifies into
    # the daemon build cache; check each excluded pane crate on its own below.
    cargo nextest list --locked --workspace \
        --exclude k2 --exclude k5-agent --exclude k5-agent-acp --exclude k5-agent-fake \
        --run-ignored only --message-format json > "$TMP/workspace.json"
    python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
        --nextest-json "$TMP/workspace.json" \
        --workspace \
        --exclude-packages k2,k5-agent,k5-agent-acp,k5-agent-fake
    for p in k5-agent-fake k5-agent-acp k5-agent; do
        cargo nextest list --locked --run-ignored only --message-format json \
            -p "$p" > "$TMP/$p.json"
        python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
            --nextest-json "$TMP/$p.json" \
            --packages "$p"
    done
    exit 0
fi

if [ $# -gt 0 ]; then
    echo "usage: $0 [--workspace]" >&2
    exit 2
fi

DEFAULT_PKGS=(
    k2-client k2-brand k2-daemon-ctx k2-docs k2-sql k2-desktop k2-embed
    kessel-pty k2-ptyd kessel-grid kessel-wire k2-deskd-proto k2-deskd
    k2-release-keys k2-root-helper k2-node-proto k2-node k2-redact
    k2-app-engine k5-agent-proto k5-agent-link
)
DEFAULT_P_ARGS=()
for p in "${DEFAULT_PKGS[@]}"; do
    DEFAULT_P_ARGS+=(-p "$p")
done
DEFAULT_CSV="$(IFS=,; echo "${DEFAULT_PKGS[*]}")"

cargo nextest list --locked --run-ignored only --message-format json \
    "${DEFAULT_P_ARGS[@]}" > "$TMP/default.json"
python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
    --nextest-json "$TMP/default.json" \
    --packages "$DEFAULT_CSV"

cargo nextest list --locked --run-ignored only --message-format json \
    -p k2-export -p k2-deckrender -p k2-scenerender --features test-hostile \
    > "$TMP/hostile.json"
python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
    --nextest-json "$TMP/hostile.json" \
    --packages k2-export,k2-deckrender,k2-scenerender \
    --features test-hostile

# Check each pane crate in its own cargo invocation (matching checks.sh) so
# serde_json/preserve_order never unifies into other crates.
for p in k5-agent-fake k5-agent-profiles k5-agent-acp k5-agent; do
    cargo nextest list --locked --run-ignored only --message-format json \
        -p "$p" > "$TMP/$p.json"
    python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
        --nextest-json "$TMP/$p.json" \
        --packages "$p"
done

cargo nextest list --locked --run-ignored only --message-format json \
    -p k2-root-proto --features test-signer > "$TMP/root-proto.json"
python3 -B scripts/ci/ignored-tests-gate.py check-compiled \
    --nextest-json "$TMP/root-proto.json" \
    --packages k2-root-proto \
    --features test-signer
