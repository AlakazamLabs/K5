#!/usr/bin/env bash
# scripts/ci/vitest.sh's K2_VITEST_RERUN_ONE=1 (the release gates' vitest): exactly one red file
# runs once more alone; green alone passes, loudly; red again, two red files, an error outside the
# tests beside the red file, a killed run, or the switch off fail.
# Offline: a stand-in bunx writes vitest's JSON result and counts its calls.
set -euo pipefail
unset K2_VITEST_RERUN_ONE || true
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"; ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
pass=0; fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }
TMP="$(mktemp -d "${TMPDIR:-/tmp}/k2-vitest-rerun.XXXXXX")"; trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/repo/scripts/ci" "$TMP/bin"; cp "$ROOT/scripts/ci/vitest.sh" "$TMP/repo/scripts/ci/vitest.sh"
# FIRST: the red files of the whole run (space list, empty = green); ALONE: rc of the run alone
cat > "$TMP/bin/bunx" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$CALLS"
if [ -n "${UNHANDLED:-}" ]; then echo "$UNHANDLED" >&2; fi
out=""; for a in "$@"; do case "$a" in --outputFile.json=*) out="${a#--outputFile.json=}";; esac; done
if [ -z "$out" ]; then exit "${ALONE:-1}"; fi
{ printf '{"testResults":['; sep=""
  for f in $FIRST; do printf '%s{"name":"%s/%s","status":"failed","assertionResults":[{"status":"failed","fullName":"t","failureMessages":["boom"]}]}' "$sep" "$PWD" "$f"; sep=","; done
  printf '%s{"name":"%s/src/green.test.ts","status":"passed","assertionResults":[]}]}' "$sep" "$PWD"; } > "$out"
if [ -n "${KILLED:-}" ]; then exit 137; fi
[ -z "$FIRST" ]
SH
chmod +x "$TMP/bin/bunx"
run() { # <switch> <first> <alone>: prints rc, calls, output
  : > "$TMP/calls"; set +e
  out="$(cd "$TMP/repo" && env PATH="$TMP/bin:$PATH" CALLS="$TMP/calls" FIRST="$2" ALONE="$3" K2_VITEST_RERUN_ONE="$1" bash scripts/ci/vitest.sh --minWorkers=1 2>&1)"; rc=$?
  set -e; calls=$(grep -c . "$TMP/calls" || true); last=$(tail -1 "$TMP/calls")
}
run 1 "src/a.test.ts" 0
if [ $rc = 0 ] && [ "$calls" = 2 ] && [[ "$last" == *" src/a.test.ts" ]] && grep -q 'src/a.test.ts was red once, green alone' <<<"$out"; then ok "one red file, green alone: passes, says so, ran it alone once"; else bad "one red, green alone" "rc=$rc calls=$calls last=$last"; fi
run 1 "src/a.test.ts" 1
if [ $rc != 0 ] && [ "$calls" = 2 ] && grep -q 'src/a.test.ts is red again alone' <<<"$out"; then ok "one red file, red again alone: fails"; else bad "red twice" "rc=$rc calls=$calls"; fi
run 1 "src/a.test.ts src/b.test.ts" 0
if [ $rc != 0 ] && [ "$calls" = 1 ] && ! grep -q 'run once more alone' <<<"$out"; then ok "two red files: fails, nothing run again"; else bad "two red" "rc=$rc calls=$calls"; fi
export UNHANDLED="Vitest caught 1 unhandled error during the test run."
run 1 "src/a.test.ts" 0
if [ $rc != 0 ] && [ "$calls" = 1 ] && grep -q 'an unhandled error, above' <<<"$out"; then ok "one red file and an unhandled error: fails, nothing run again"; else bad "one red and an unhandled error" "rc=$rc calls=$calls"; fi
for line in "Unhandled Error" "     Errors  2 errors"; do
  UNHANDLED="$line"; run 1 "src/a.test.ts" 0
  if [ $rc != 0 ] && [ "$calls" = 1 ]; then ok "one red file and the line '$line': fails, nothing run again"; else bad "one red and '$line'" "rc=$rc calls=$calls"; fi
done
unset UNHANDLED
export KILLED=1
run 1 "src/a.test.ts" 0
if [ $rc = 137 ] && [ "$calls" = 1 ] && grep -q "didn't end by itself" <<<"$out"; then ok "one red file in a killed run: fails, nothing run again"; else bad "a killed run" "rc=$rc calls=$calls"; fi
unset KILLED
run 0 "src/a.test.ts" 0
if [ $rc != 0 ] && [ "$calls" = 1 ]; then ok "switch off (as in CI): one red file fails, nothing run again"; else bad "switch off" "rc=$rc calls=$calls"; fi
run 1 "" 0
if [ $rc = 0 ] && [ "$calls" = 1 ]; then ok "all green: passes, nothing run again"; else bad "green" "rc=$rc calls=$calls"; fi
n=$(grep -c 'K2_VITEST_RERUN_ONE=1 bash scripts/ci/vitest.sh' "$ROOT/scripts/lib/release-gates.sh" || true)
if [ "$n" = 2 ]; then ok "release-gates.sh turns it on in both vitest gates"; else bad "release-gates.sh" "found $n of 2"; fi
if ! grep -q 'K2_VITEST_RERUN_ONE' "$ROOT/scripts/ci/checks.sh"; then ok "CI (checks.sh) leaves it off"; else bad "checks.sh" "names K2_VITEST_RERUN_ONE"; fi
echo "vitest-rerun-one: $pass passed, $fail failed"; [ "$fail" = 0 ]
