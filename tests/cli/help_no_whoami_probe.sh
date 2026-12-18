#!/usr/bin/env bash
# Help forms must never send the /cli/whoami stale-passport probe, even in an
# agent session whose cell socket is missing and whose K2_HOST is unroutable.
# Non-help commands (including -h/--help after `--`, `app exec <app> cmd -h`,
# `sudo cmd -h`, `K2_SUDO_SHIM=1 sudo help`, and live families where `help` is
# data such as `thread help`, `respond help`, `inbox help`) must still run the
# stale-passport check and fail with exit 3 on a rejected passport.
#
# Hermetic: temp HOME, env -i, canary curl + loopback python stub daemon.
# Never touches ~/.k2, ~/.k5, or any live daemon.
# Run with: bash tests/cli/help_no_whoami_probe.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
[ -x "$K2" ] || { echo "FAIL: $K2 not found/executable" >&2; exit 1; }
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }

for v in $(env | grep -oE '^K[25](SO)?_[A-Z0-9_]+' || true); do
    [ "$v" = K5_CLI_UNDER_TEST ] || unset "$v"
done

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

finished=0
WORK="$(mktemp -d /tmp/k2-help-nowhoami-XXXXXX)"
STUB_PID=""
cleanup() {
    local rc=$?
    trap - EXIT
    if [ -n "${STUB_PID:-}" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    [ -n "${WORK:-}" ] && rm -rf "$WORK"
    if [ "$rc" -eq 0 ] && [ "$finished" -ne 1 ]; then
        rc=1
    fi
    exit "$rc"
}
trap cleanup EXIT

mkdir -p "$WORK/home/.k2" "$WORK/bin"
PASSPORT="sessA.secret7272"
MISSING_SOCK="$WORK/missing.sock"
CANARY_LOG="$WORK/canary.log"

cat >"$WORK/bin/curl" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$CANARY_LOG"
exit 99
SH
chmod +x "$WORK/bin/curl"

# ── 1. Help forms: unroutable host + missing socket + canary curl ────────
echo "== help forms skip /cli/whoami (canary curl + unroutable K2_HOST) =="

check_help() {
    local label="$1" want_rc="${2:-0}" mode="${3:-zero}"; shift 3
    : >"$CANARY_LOG"
    local t0 t1 elapsed rc=0 out err
    t0="$("$PY" -c 'import time; print(f"{time.monotonic():.6f}")')"
    set +e
    out="$(env -i PATH="$WORK/bin:/usr/bin:/bin" HOME="$WORK/home" CANARY_LOG="$CANARY_LOG" \
        K2_HOST=10.255.255.1 K2_PORT=19999 K2_PLAIN_HTTP_OK=1 \
        K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$MISSING_SOCK" \
        "$K2" "$@" </dev/null 2>"$WORK/err")"
    rc=$?
    set -e
    t1="$("$PY" -c 'import time; print(f"{time.monotonic():.6f}")')"
    err="$(cat "$WORK/err")"
    elapsed="$("$PY" -c "print(f'{float(\"$t1\") - float(\"$t0\"):.3f}')")"

    if [ "$rc" -ne "$want_rc" ]; then
        bad "$label: exit $rc (want $want_rc); stderr=$(printf '%s' "$err" | head -n 2)"
        return
    fi
    if [ "$mode" = "zero" ] && [ -s "$CANARY_LOG" ]; then
        bad "$label: curl was called: $(cat "$CANARY_LOG")"
        return
    fi
    if [ "$mode" = "no-whoami" ] && grep -q '/cli/whoami' "$CANARY_LOG"; then
        bad "$label: /cli/whoami was called: $(cat "$CANARY_LOG")"
        return
    fi
    if [ -z "$out$err" ]; then
        bad "$label: empty help output"
        return
    fi
    local max_secs="1.5"
    if [ "$mode" = "no-whoami" ]; then
        # Forms that still run the 1s permission-cards probe (Option B) must
        # still finish well below the 3s /cli/whoami connect timeout.
        max_secs="2.5"
    fi
    if ! "$PY" -c "import sys; sys.exit(0 if float('$elapsed') < float('$max_secs') else 1)"; then
        bad "$label: took ${elapsed}s (want < ${max_secs}s)"
        return
    fi
    ok "$label (exit $want_rc, no whoami, ${elapsed}s)"
}

check_help "msg --help" 0 zero msg --help
check_help "msg -h" 0 zero msg -h
check_help "mail --help" 0 zero mail --help
check_help "mail send --help" 0 zero mail send --help
check_help "mail status --help" 2 zero mail status --help
check_help "heartbeat --help" 0 zero heartbeat --help
check_help "heartbeat -h" 0 zero heartbeat -h
check_help "heartbeat help" 0 zero heartbeat help
check_help "heartbeat remind help" 0 zero heartbeat remind help
check_help "daemon --help" 0 zero daemon --help
check_help "daemon survive help" 0 zero daemon survive help
check_help "vault --help" 0 zero vault --help
check_help "vault help" 0 zero vault help
check_help "vault run --help -- grep" 0 zero vault run --help -- grep
check_help "vault ssh-key help" 0 zero vault ssh-key help
check_help "compute --help" 0 zero compute --help
check_help "compute help" 0 zero compute help
check_help "compute run -h -- ls" 0 zero compute run -h -- ls
check_help "compute node admin help" 0 zero compute node admin help
check_help "connections --help" 0 zero connections --help
check_help "connections help" 0 zero connections help
check_help "chat --help" 0 zero chat --help
check_help "chat -h" 0 zero chat -h
check_help "chat help" 0 zero chat help
# app exec/shell help prints the family usage (which still checks permission
# cards in this slice), so assert specifically that /cli/whoami is never called.
check_help "app exec --help" 0 no-whoami app exec --help
check_help "app exec web --help" 0 no-whoami app exec web --help
check_help "app exec web help" 0 no-whoami app exec web help
check_help "app auth help" 0 zero app auth help
check_help "hostchat media --help" 0 zero hostchat media --help
check_help "hostchat help" 0 zero hostchat help
check_help "agent team help" 0 zero agent team help
check_help "agent harness --help" 0 zero agent harness --help
check_help "sudo --help" 0 zero sudo --help
check_help "sudo -h" 0 zero sudo -h
check_help "sudo help" 0 zero sudo help
check_help "sudo whoami --json -h" 0 zero sudo whoami --json -h
check_help "sudo log --limit -h" 0 zero sudo log --limit -h
check_help "respond -h" 0 zero respond -h
check_help "respond --help" 0 zero respond --help
check_help "respond --final -h" 0 zero respond --final -h
check_help "respond --final --help" 0 zero respond --final --help
check_help "help msg" 0 zero help msg
check_help "help mail" 0 zero help mail

# daemon install with -h/--help (even after a value flag like --bin-dir):
# must print help, exit 0, never call curl, and never create a ./-h directory.
echo "== daemon install help forms never download or create -h =="
for pair in \
    "daemon|install|--help" \
    "daemon|install|--bin-dir|-h" \
    "daemon|install|--bin-dir|--help" \
    "daemon|install|--version|-h" \
    "daemon|install|--manifest-url|-h"; do
    IFS='|' read -r -a argv <<<"$pair"
    : >"$CANARY_LOG"
    rm -rf "$WORK/install-cwd" "$WORK/home/.local"
    mkdir -p "$WORK/install-cwd"
    rc=0
    set +e
    out="$(cd "$WORK/install-cwd" && env -i PATH="$WORK/bin:/usr/bin:/bin" HOME="$WORK/home" CANARY_LOG="$CANARY_LOG" \
        K2_HOST=10.255.255.1 K2_PORT=19999 K2_PLAIN_HTTP_OK=1 \
        K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$MISSING_SOCK" \
        "$K2" "${argv[@]}" </dev/null 2>"$WORK/err")"
    rc=$?
    set -e
    err="$(cat "$WORK/err")"
    if [ "$rc" -ne 0 ]; then
        bad "${argv[*]}: exit $rc (want 0); stderr=$(printf '%s' "$err" | head -n 2)"
    elif [ -s "$CANARY_LOG" ]; then
        bad "${argv[*]}: curl was called: $(cat "$CANARY_LOG")"
    elif [ -n "$(ls -A "$WORK/install-cwd")" ] || [ -e "$WORK/home/.local" ]; then
        bad "${argv[*]}: unexpectedly created files: $(ls -A "$WORK/install-cwd")"
    elif [[ "$out" != *"Usage:"* ]] || [[ "$out" != *"daemon install"* ]]; then
        bad "${argv[*]}: unexpected stdout: $(printf '%s' "$out" | head -n 2)"
    else
        ok "${argv[*]} (exit 0, 0 curl, no files created)"
    fi
done

# Real curl (no canary) against unroutable host: must finish well under 1.5s,
# proving it never waits on curl's 3s connect timeout.
echo "== real curl against unroutable K2_HOST finishes fast =="
for pair in "msg|--help" "mail|send|--help" "heartbeat|help"; do
    IFS='|' read -r -a argv <<<"$pair"
    t0="$("$PY" -c 'import time; print(f"{time.monotonic():.6f}")')"
    rc=0
    env -i PATH="/usr/bin:/bin" HOME="$WORK/home" \
        K2_HOST=10.255.255.1 K2_PORT=19999 K2_PLAIN_HTTP_OK=1 \
        K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$MISSING_SOCK" \
        "$K2" "${argv[@]}" </dev/null >/dev/null 2>"$WORK/err" || rc=$?
    t1="$("$PY" -c 'import time; print(f"{time.monotonic():.6f}")')"
    elapsed="$("$PY" -c "print(f'{float(\"$t1\") - float(\"$t0\"):.3f}')")"
    if [ "$rc" -eq 0 ] && "$PY" -c "import sys; sys.exit(0 if float('$elapsed') < 1.5 else 1)"; then
        ok "real curl: ${argv[*]} (exit 0, ${elapsed}s)"
    else
        bad "real curl: ${argv[*]} (exit $rc, ${elapsed}s; stderr=$(head -n 2 "$WORK/err"))"
    fi
done

# ── 2. Security invariant: non-help commands still run stale-passport check ──
echo "== non-help commands still run /cli/whoami stale-passport check =="
REQ_LOG="$WORK/requests.log"
: >"$REQ_LOG"
cat >"$WORK/stub.py" <<'PY'
import json, os, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

LOG = sys.argv[1]
PORT_FILE = sys.argv[2]

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def _handle(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        with open(LOG, "a") as f:
            f.write("%s %s\n" % (self.command, self.path))
        body = json.dumps({"error": "Invalid or missing auth token"}).encode()
        self.send_response(401)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = do_PUT = do_DELETE = _handle

srv = HTTPServer(("127.0.0.1", 0), H)
with open(PORT_FILE, "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PY

"$PY" "$WORK/stub.py" "$REQ_LOG" "$WORK/port" &
STUB_PID=$!
for _ in $(seq 1 50); do [ -s "$WORK/port" ] && break; sleep 0.1; done
[ -s "$WORK/port" ] || { echo "FAIL: stub daemon did not start" >&2; exit 1; }
STUB_PORT="$(cat "$WORK/port")"

check_stale() {
    local label="$1" extra_env="$2"; shift 2
    : >"$REQ_LOG"
    local rc=0 err
    local envs=(K2_HOST=127.0.0.1 "K2_PORT=$STUB_PORT" "K2_HOOK_TOKEN=$PASSPORT" "K2_HOOK_SOCK=$MISSING_SOCK")
    if [ -n "$extra_env" ]; then envs+=("$extra_env"); fi
    set +e
    env -i PATH="/usr/bin:/bin" HOME="$WORK/home" "${envs[@]}" \
        "$K2" "$@" </dev/null >/dev/null 2>"$WORK/err"
    rc=$?
    set -e
    err="$(cat "$WORK/err")"
    local reqs
    reqs="$(cat "$REQ_LOG")"
    if [ "$rc" -ne 3 ]; then
        bad "$label: exit $rc (want 3); reqs=$(printf %q "$reqs"); stderr=$(printf '%s' "$err" | head -n 2)"
        return
    fi
    if [[ "$err" != *"credentials are stale"* ]]; then
        bad "$label: missing stale-passport error; stderr=$err"
        return
    fi
    if [ "$reqs" != "GET /cli/whoami" ]; then
        bad "$label: requests=$(printf %q "$reqs") (want 'GET /cli/whoami')"
        return
    fi
    ok "$label (exit 3, stale error, 1 GET /cli/whoami)"
}

check_stale "msg acme -- --help" "" msg acme -- --help
check_stale "msg -- --help" "" msg -- --help
check_stale "app exec web ls -h" "" app exec web ls -h
check_stale "app exec web ls help" "" app exec web ls help
check_stale "vault run --secret A -- grep --help" "" vault run --secret A -- grep --help
check_stale "compute run -- ls -h" "" compute run -- ls -h
check_stale "thread help" "" thread help
check_stale "respond help" "" respond help
check_stale "respond hello -h" "" respond hello -h
check_stale "respond --final run -h" "" respond --final run -h
check_stale "respond -- -h" "" respond -- -h
check_stale "respond -x -h" "" respond -x -h
check_stale "inbox help" "" inbox help
check_stale "sudo ls -h" "" sudo ls -h
check_stale "sudo log -- -h" "" sudo log -- -h
check_stale "sudo whoami -- -h" "" sudo whoami -- -h
check_stale "K2_SUDO_SHIM=1 sudo help" "K2_SUDO_SHIM=1" sudo help
check_stale "chat (bare)" "" chat
check_stale "mail send" "" mail send
check_stale "daemon install --bin-dir <dir>" "" daemon install --bin-dir "$WORK/no-install"
if [ -e "$WORK/no-install" ]; then
    bad "daemon install --bin-dir <dir>: unexpectedly created target dir"
fi

# daemon takes no '--': `daemon install --bin-dir <dir> -- -h` must refuse
# (exit 2) before any network call or install under a dead passport.
: >"$REQ_LOG"
rc=0
set +e
env -i PATH="/usr/bin:/bin" HOME="$WORK/home" \
    K2_HOST=127.0.0.1 "K2_PORT=$STUB_PORT" "K2_HOOK_TOKEN=$PASSPORT" "K2_HOOK_SOCK=$MISSING_SOCK" \
    "$K2" daemon install --bin-dir "$WORK/no-install-dd" -- -h </dev/null >/dev/null 2>"$WORK/err"
rc=$?
set -e
err="$(cat "$WORK/err")"
if [ "$rc" -eq 2 ] && [[ "$err" == *"takes no '--'"* ]] && [ ! -s "$REQ_LOG" ] && [ ! -e "$WORK/no-install-dd" ]; then
    ok "daemon install --bin-dir <dir> -- -h (exit 2, stray -- refused, 0 requests)"
else
    bad "daemon install --bin-dir <dir> -- -h: exit $rc, reqs=$(cat "$REQ_LOG"), stderr=$err"
fi

# Local-only missing-passport check still refuses id-tool help when no passport
# is present (0 network requests).
echo "== missing passport still refused locally on id-tool help (0 requests) =="
printf 'owner-tok-local\n' >"$WORK/home/.k2/heartbeat.token"
printf '%s\n' "$STUB_PORT" >"$WORK/home/.k2/heartbeat.port"
for pair in "msg|--help" "mail|send|--help"; do
    IFS='|' read -r -a argv <<<"$pair"
    : >"$REQ_LOG"
    rc=0
    env -i PATH="/usr/bin:/bin" HOME="$WORK/home" "K2_HOOK_SOCK=$MISSING_SOCK" \
        "$K2" "${argv[@]}" </dev/null >/dev/null 2>"$WORK/err" || rc=$?
    err="$(cat "$WORK/err")"
    if [ "$rc" -eq 3 ] && [[ "$err" == *"requires session ID (passport)"* ]] && [ ! -s "$REQ_LOG" ]; then
        ok "no passport: ${argv[*]} (exit 3, 0 requests)"
    else
        bad "no passport: ${argv[*]} (exit $rc, reqs=$(cat "$REQ_LOG"), stderr=$err)"
    fi
done

echo
echo "help_no_whoami_probe: $pass passed, $fail failed"
finished=1
[ "$fail" -eq 0 ]
