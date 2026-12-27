#!/usr/bin/env bash
# The full renderer suite, as CI runs it. When it fails, the names of the
# failing tests are the last lines: vitest prints them above its error
# blocks, and the log of a run this size is often read (or kept) from its
# end only.
#
#   bash scripts/ci/vitest.sh [vitest arguments...]
#
# Exits as vitest does. Run by checks.sh's web part and checks.yml.
set -euo pipefail
cd "$(dirname "$0")/../.."
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
set +e
bunx vitest run --reporter=dot --reporter=json --outputFile.json="$T/result.json" "$@" 2>&1 | tee "$T/out"
st=("${PIPESTATUS[@]}")
set -e
rc="${st[0]}"
[ "$rc" != 0 ] || exit 0
echo ""
python3 -I - "$T/result.json" "$PWD" <<'PY' || true
import json, os, sys
try:
    doc = json.load(open(sys.argv[1], encoding="utf-8"))
except (OSError, ValueError) as e:
    sys.exit(f"vitest failed and left no result file ({e}): its own lines above say why")
rows = []
for f in doc.get("testResults", []):
    name = os.path.relpath(f.get("name", "?"), sys.argv[2])
    failed = [t for t in f.get("assertionResults", []) if t.get("status") == "failed"]
    for t in failed:
        why = ((t.get("failureMessages") or [""])[0].strip().splitlines() or [""])[0]
        rows.append(f"{name} > {t.get('fullName', '?')}\n      {why[:300]}")
    if not failed and f.get("status") == "failed":
        why = ((f.get("message") or "").strip().splitlines() or [""])[0]
        rows.append(f"{name} (the file itself failed)\n      {why[:300]}")
print(f"vitest: {len(rows)} failing:" if rows else "vitest failed with no failing test: an unhandled error, above")
for r in rows:
    print(f"  FAIL {r}")
PY
# K2_VITEST_RERUN_ONE=1 (the release gates only; off in CI): when exactly ONE
# file failed, it runs once more alone. Green alone, the gate passes and says so.
# Nothing runs again when the run ended with anything but vitest's own 1 (a
# killed run may leave a result file with one red file in it), or when an error
# outside the tests failed it too: the result file doesn't have those, only
# vitest's own lines do.
if [ "${K2_VITEST_RERUN_ONE:-0}" = 1 ] && [ "${st[*]}" != "1 0" ]; then
    echo "vitest: the run didn't end by itself (exit ${st[*]}): nothing is run once more, the gate fails"
elif [ "${K2_VITEST_RERUN_ONE:-0}" = 1 ] && grep -qE 'Unhandled (Source )?Error|Unhandled Rejection|caught [0-9]+ unhandled error|^ *(Type )?Errors +[0-9]+ error' "$T/out"; then
    echo "vitest: an unhandled error, above: nothing is run once more, the gate fails"
elif [ "${K2_VITEST_RERUN_ONE:-0}" = 1 ]; then
    one="$(python3 -I -c 'import json, os, sys
f = [os.path.relpath(t.get("name", "?"), sys.argv[2]) for t in json.load(open(sys.argv[1], encoding="utf-8")).get("testResults", []) if t.get("status") == "failed"]
print(f[0] if len(f) == 1 else "")' "$T/result.json" "$PWD" 2>/dev/null || true)"
    if [ -n "$one" ]; then
        echo "vitest: one file red ($one): run once more alone (K2_VITEST_RERUN_ONE=1)"
        if bunx vitest run --reporter=dot "$one"; then echo "vitest: $one was red once, green alone (a timing red): the gate passes"; exit 0; fi
        echo "vitest: $one is red again alone: the gate fails"
    fi
fi
exit "$rc"
