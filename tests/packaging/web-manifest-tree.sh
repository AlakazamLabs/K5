#!/usr/bin/env bash
# web-manifest-tree.sh: the tree and manifest the relays get
# (scripts/web-bundle-manifest.py, scripts/brand-values.mjs web-loader).
#
#  - the page at / carries the brand pack's product name, for ours and for a
#    partner; for brand k2 it is the source with its script inlined.
#
# The real scripts on a small tree; no network, no keys, nothing is signed.
# Run with: bash tests/packaging/web-manifest-tree.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

for v in $(env | grep -E '^K[25](SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-web-tree-test.XXXXXX")"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT
. "$ROOT/tests/packaging/_shasum.sh"; need_shasum "$tmp"
PY="$ROOT/scripts/web-bundle-manifest.py"

echo "== the page at / in the brand's name =="
for b in k2 k5 xy; do
    K2_BRAND_DIR="$ROOT/brand/$b" node "$ROOT/scripts/brand-values.mjs" web-loader --out "$tmp/branded-$b" > /dev/null
    python3 -I "$PY" loader "$ROOT" "$tmp/branded-$b" "$tmp/tree-$b"
done
page() { cat "$tmp/tree-$1/loader/index.html"; }
check '[ "$(page k5 | grep -c "<title>K5</title>")" = 1 ] && [ "$(page xy | grep -c "<title>Globex Desk</title>")" = 1 ]' \
    "the title is the brand's product name (k5, a partner)" "$(page k5 | grep "<title>") $(page xy | grep "<title>")"
check '! page k5 | grep -Eq "(^|[^A-Za-z0-9_.])K2([^A-Za-z0-9_]|$)" && ! page xy | grep -Eq "(^|[^A-Za-z0-9_.])K[25]([^A-Za-z0-9_]|$)"' \
    "no other product is named anywhere in the page" "$(page k5 | grep -En "(^|[^A-Za-z0-9_.])K2([^A-Za-z0-9_]|$)" | head -3)"
check 'page k2 | grep -q "<title>K2</title>" && ! page k2 | grep -q "src=.*loader.js" && page k2 | grep -q "root.K2Loader = api"' \
    "brand k2: the source page with its script inlined"
check '[ -s "$tmp/tree-k5/loader/favicon.ico" ] && [ "$(ls "$tmp/tree-k5")" = loader ]' "the tab icon stands beside it, and nothing else in the tree"

echo ""
echo "web-manifest-tree: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
