#!/usr/bin/env bash
# The Intel app's collect (scripts/lib/release-intel-compute.sh, _k2ic_fetch) when the compute node goes
# offline while its artifacts come over: the fetch is tried again into the same folder, where `k2 compute
# fetch` continues from what it has, up to 5 tries 120 s apart (at most 8 minutes); another error is not
# tried again; a node that never comes back ends in the local build, as before. Stand-ins only: a stub
# `k2` (K2_BIN) and a `sleep` that records instead of waiting. Never runs release.sh or the real CLI.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0; fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-intel-fetch-retry.XXXXXX")"; trap 'rm -rf "$tmp"' EXIT

# The stub CLI. STUB_MODE: once (the first fetch breaks off with node_offline after part of the archive,
# the second needs that part and finishes), never (node_offline every time), other (another error).
cat > "$tmp/k2" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$STUB_LOG"
case "$1 $2" in
  "compute wait"|"compute cancel") exit 0 ;;
  "compute receipt"|"compute get") exit 7 ;;
  "compute fetch") ;;
  *) echo "stub k2: unexpected: $*" >&2; exit 9 ;;
esac
out=""; while [ $# -gt 0 ]; do [ "$1" = --out ] && out="$2"; shift; done
n=$(( $(cat "$STUB_N" 2>/dev/null || echo 0) + 1 )); echo "$n" > "$STUB_N"
offline() { echo "dist-intel-unsigned/K5.app.tar.gz: 55 of 186 MB on the server so far" >&2
  echo '{"error": "node_offline", "hint": "the node went offline during the transfer; fetch again when it is back"}' >&2; exit 1; }
case "$STUB_MODE" in
  never) mkdir -p "$out/dist-intel-unsigned"; echo part >> "$out/dist-intel-unsigned/K5.app.tar.gz.part"; offline ;;
  other) echo '{"error": "not_found", "hint": "no such job"}' >&2; exit 1 ;;
  once) if [ "$n" = 1 ]; then mkdir -p "$out/dist-intel-unsigned"; echo part > "$out/dist-intel-unsigned/K5.app.tar.gz.part"; offline; fi
        [ -f "$out/dist-intel-unsigned/K5.app.tar.gz.part" ] || { echo '{"error": "started over"}' >&2; exit 3; }
        mv "$out/dist-intel-unsigned/K5.app.tar.gz.part" "$out/dist-intel-unsigned/K5.app.tar.gz"; echo '{"files": 1}'; exit 0 ;;
esac
STUB
chmod +x "$tmp/k2"

# run <mode> <shell code> [env…]: the lib sourced in a fresh bash with the stub; `sleep` records its seconds.
run() { local mode="$1" code="$2"; shift 2; rm -f "$tmp/n" "$tmp/log" "$tmp/sleeps"; rm -rf "$tmp/proj"; mkdir -p "$tmp/proj"
  env "$@" K2_BIN="$tmp/k2" STUB_LOG="$tmp/log" STUB_N="$tmp/n" STUB_MODE="$mode" PROJECT_DIR="$tmp/proj" SLEEPS="$tmp/sleeps" \
      bash -c 'set -euo pipefail; source "$1"; sleep() { echo "$1" >> "$SLEEPS"; }; eval "$2"' _ "$ROOT/scripts/lib/release-intel-compute.sh" "$code" \
      > "$tmp/out" 2>&1 && echo 0 || echo "$?"; }
fetches() { grep -c '^compute fetch' "$tmp/log" 2>/dev/null || true; }
sleeps() { tr '\n' ' ' 2>/dev/null < "$tmp/sleeps" | sed 's/ $//'; }
S="$tmp/stage"; FETCH='mkdir -p "'"$S"'"; _k2ic_fetch job1 "'"$S"'"'

echo "== the fetch on its own =="
rc=$(run once "rm -rf '$S'; $FETCH")
[ "$rc" = 0 ] && [ "$(fetches)" = 2 ] && [ -f "$S/dist-intel-unsigned/K5.app.tar.gz" ] && [ "$(sleeps)" = 120 ] \
  && grep -q "went offline during the fetch (try 1 of 5): trying again in 120s" "$tmp/out" \
  && ok "the node drops once: fetched again 120 s later into the same folder, which continues (2 fetches)" \
  || bad "drops once" "rc=$rc fetches=$(fetches) sleeps=$(sleeps) $(cat "$tmp/out")"
rc=$(run never "rm -rf '$S'; $FETCH")
[ "$rc" != 0 ] && [ "$(fetches)" = 5 ] && [ "$(sleeps)" = "120 120 120 120" ] && grep -q "still offline after 5 fetch tries" "$tmp/out" \
  && ok "the node never comes back: 5 tries, 4 waits of 120 s (8 minutes), then non-zero" \
  || bad "never back" "rc=$rc fetches=$(fetches) sleeps=$(sleeps) $(cat "$tmp/out")"
rc=$(run other "rm -rf '$S'; $FETCH")
[ "$rc" != 0 ] && [ "$(fetches)" = 1 ] && [ -z "$(sleeps)" ] && ok "another error: not tried again" \
  || bad "other error" "rc=$rc fetches=$(fetches) sleeps=$(sleeps) $(cat "$tmp/out")"
rc=$(run never "rm -rf '$S'; $FETCH" K2_INTEL_COMPUTE_FETCH_TRIES=2 K2_INTEL_COMPUTE_FETCH_WAIT_SECS=3)
[ "$rc" != 0 ] && [ "$(fetches)" = 2 ] && [ "$(sleeps)" = 3 ] && ok "K2_INTEL_COMPUTE_FETCH_TRIES / _WAIT_SECS set the tries and the wait" \
  || bad "settings" "rc=$rc fetches=$(fetches) sleeps=$(sleeps)"
rc=$(run once "rm -rf '$S'; $FETCH" K2_INTEL_COMPUTE_FETCH_TRIES=1)
[ "$rc" != 0 ] && [ "$(fetches)" = 1 ] && ok "one try (K2_INTEL_COMPUTE_FETCH_TRIES=1): as before, no second fetch" \
  || bad "one try" "rc=$rc fetches=$(fetches)"

echo "== in the collect (Step 7.2) =="
COLLECT='K2_INTEL_COMPUTE_JOB=job1 K2RN_APP=K5.app; k2_intel_compute_collect K5.app && echo COLLECTED || echo "COLLECT_RC=$?"'
run never "$COLLECT" >/dev/null
grep -q "COLLECT_RC=1" "$tmp/out" && grep -q "Could not fetch artifacts from Intel compute job job1; falling back to local build" "$tmp/out" && [ "$(fetches)" = 5 ] \
  && ok "never back: the collect falls back to the local build after the 5 tries, as before" || bad "collect never" "fetches=$(fetches) $(cat "$tmp/out")"
run once "$COLLECT" >/dev/null
grep -q "COLLECT_RC=1" "$tmp/out" && ! grep -q "Could not fetch artifacts" "$tmp/out" && grep -q "Could not read signed receipt for Intel compute job job1" "$tmp/out" && [ "$(fetches)" = 2 ] \
  && ok "drops once: the collect gets past the fetch to the receipt check (the stub refuses the receipt)" || bad "collect once" "fetches=$(fetches) $(cat "$tmp/out")"

echo "release-intel-fetch-retry: $pass passed, $fail failed"; [ "$fail" = 0 ]
