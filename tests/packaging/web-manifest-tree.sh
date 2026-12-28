#!/usr/bin/env bash
# web-manifest-tree.sh: the tree and manifest the relays get
# (scripts/web-bundle-manifest.py, scripts/brand-values.mjs web-loader).
#
#  - the page at / carries the brand pack's product name, for ours and for a
#    partner; for brand k2 it is the source with its script inlined.
#  - the manifest lists app/<release>/current.json, and the signer's own check
#    of a manifest (k2sign.py web_manifest_evidence) takes every name in it.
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
icons() { cmp -s "$tmp/tree-$1/loader/favicon.ico" "$2/favicon.ico" && cmp -s "$tmp/tree-$1/loader/favicon-32.png" "$2/favicon-32.png"; }
check 'icons k5 "$ROOT/brand/k5/icons/web" && icons k2 "$ROOT/web/loader" && [ "$(ls "$tmp/tree-k5")" = loader ]' \
    "each brand's own tab icons stand beside it, and nothing else in the tree" "$(ls "$tmp/tree-k5/loader")"
check '! page k5 | grep -o "href=\"/[^\"]*\.\(png\|ico\)\"" | sed "s|href=\"/||; s|\"||" | while read -r f; do [ -s "$tmp/tree-k5/loader/$f" ] || echo missing; done | grep -q missing' \
    "every icon the page names is there"

echo "== the manifest =="
V=0.47.8
T="$tmp/tree-k5"
mkdir -p "$T/app/$V/assets"
echo '<html>app</html>' > "$T/app/$V/index.html"
echo 'x' > "$T/app/$V/assets/index-abc123.js"
serial="$(python3 -I "$PY" serial "$V")"
make() { python3 -I "$PY" make "$T" --brand k5 --serial "$serial" --release "$V" > "$tmp/m.json" 2> "$tmp/m.err"; }
# The signer's check of the manifest's content: no key, no state, nothing signed.
signer() {
    python3 -I -B - "$ROOT/scripts/k2sign/k2sign.py" "$1" "$V" <<'EOF'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
k = importlib.util.module_from_spec(spec)
sys.path.insert(0, sys.argv[1].rsplit("/", 1)[0])
spec.loader.exec_module(k)
k.web_last = lambda ctx, brand: None
try:
    print("%s %d %d" % k.web_manifest_evidence(None, "web-bundle-manifest-k5.json", sys.argv[3], sys.argv[2], "0" * 64))
except k.Refused as e:
    print("refused: %s" % e)
EOF
}
rc=0; make || rc=$?
check '[ "$rc" != 0 ] && grep -q "app/$V/current.json" "$tmp/m.err"' "no current.json in the version's folder: no manifest" "rc=$rc $(cat "$tmp/m.err")"
for bad in '{"version":"0.47.7","protocol":1}' '{"version":"0.47.8","protocol":0}' '{"version":"0.47.8"}' '{"version":"0.47.8","protocol":1,"x":1}' '[]' 'x'; do
    printf '%s' "$bad" > "$T/app/$V/current.json"
    rc=0; make || rc=$?
    check '[ "$rc" != 0 ] && [ ! -s "$tmp/m.json" ]' "refused: current.json is $bad" "rc=$rc"
done
printf '{"version":"%s","protocol":1}' "$V" > "$T/app/$V/current.json"
rc=0; make || rc=$?
sum="$(shasum -a 256 "$T/app/$V/current.json" | awk '{print $1}')"
check '[ "$rc" = 0 ] && python3 -I -c "import json,sys; f={e[\"path\"]: e for e in json.load(open(sys.argv[1]))[\"files\"]}; e=f[sys.argv[2]]; assert e[\"sha256\"]==sys.argv[3]; assert \"app/current.json\" not in f" "$tmp/m.json" "app/$V/current.json" "$sum"' \
    "the manifest lists app/$V/current.json with its sum, and no app/current.json" "rc=$rc $(cat "$tmp/m.err")"
got="$(signer "$tmp/m.json")"
n="$(python3 -I -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["files"]))' "$tmp/m.json")"
check '[ "$got" = "k5 $serial $n" ]' "the signer's check takes every name in it ($n files)" "$got"
sed "s|\"app/$V/current.json\"|\"app/current.json\"|" "$tmp/m.json" > "$tmp/top.json"
got="$(signer "$tmp/top.json")"
check 'grep -q "^refused: .*app files must be app/<version>/.*app/current.json" <<<"$got"' "and not a file straight under app/" "$got"

echo ""
echo "web-manifest-tree: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
