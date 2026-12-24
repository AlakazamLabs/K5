#!/usr/bin/env bash
# The release scripts' checks on a CLI's help text hold for any length. Since
# 0.47.6 `k5 compute --help` is over 64 KB: `printf '%s' "$help" | grep -q`
# under pipefail then reads "not found" whenever grep stops at its match
# before printf has written the rest (printf gets SIGPIPE, the pipe fails).
# A stub CLI prints the flags first and then 300 KB more; 20 rounds each of:
#   compute-tier.sh  k2_compute_cli_has_tier, k2_compute_avoid_args
#   release-gates.sh _k2rg_vitest_placement's --avoid check
# Run with: bash tests/packaging/release-help-pipe.sh  (ROOT=<tree> tests another tree)
set -euo pipefail
ROOT="${ROOT:-$(cd "$(dirname "$0")/../.." && pwd)}"
pass=0; fail=0
ok() { pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/k2" <<'STUB'
#!/usr/bin/env bash
case "$1 $2" in
  "compute --help")
    printf 'k2 compute — help\n  [--tier standard|priority|batch|ci]\n  [--avoid <node>]...\n'
    awk 'BEGIN { for (i = 0; i < 4000; i++) printf "  line %05d of a long help text that keeps going past the pipe buffer\n", i }' ;;
  "compute nodes") echo '{"nodes":[{"name":"node-a"},{"name":"node-b"}]}' ;;
  *) exit 0 ;;
esac
STUB
chmod +x "$tmp/k2"
[ "$("$tmp/k2" compute --help | wc -c)" -gt 65536 ] || { echo "the stub's help is not over 64 KB" >&2; exit 1; }
for i in $(seq 1 20); do
    ( set -o pipefail; K2_BIN="$tmp/k2"; unset K2_COMPUTE_CLI_HAS_TIER; . "$ROOT/scripts/lib/compute-tier.sh"; k2_compute_cli_has_tier ) \
        && ok || bad "round $i: k2_compute_cli_has_tier took a help with --tier for an older CLI"
    out="$( set -o pipefail; K2_BIN="$tmp/k2" K2_COMPUTE_AVOID=node-b; . "$ROOT/scripts/lib/compute-tier.sh"; K2_BIN="$tmp/k2" K2_COMPUTE_AVOID=node-b k2_compute_avoid_args )"
    [ "$out" = "$(printf -- '--avoid\nnode-b')" ] && ok || bad "round $i: k2_compute_avoid_args printed '$out', not --avoid node-b"
    err="$( set -o pipefail; K2_BIN="$tmp/k2"; . "$ROOT/scripts/lib/release-gates.sh" >/dev/null 2>&1 || true; K2_BIN="$tmp/k2" K2_RELEASE_VITEST_BUSY_WAIT_SECS=0 _k2rg_vitest_placement 2>&1 >/dev/null || true )"
    case "$err" in *"has no --avoid"*) bad "round $i: _k2rg_vitest_placement said the CLI has no --avoid" ;; *) ok ;; esac
done
echo "release-help-pipe: $pass passed, $fail failed"
[ "$fail" = 0 ]
