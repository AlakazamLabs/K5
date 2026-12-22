#!/usr/bin/env bash
# k2 daemon host-restart against a stub daemon (0.47.6). `status` is one GET
# of /cli/daemon/host-restart and prints who started the terminal host, the
# daemon's Accessibility and the last restart. The bare verb POSTs
# {drainSeconds, anyway}, then GETs the run until it ended and says what
# happened. A refusal exits 3, a failed run 1, a word it doesn't take 2 with
# nothing sent, and --help prints the help with nothing sent.
# Never touches the real ~/.k2 or the running daemon (HOME is a temp dir).

set -euo pipefail


pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }

WORK="$(mktemp -d -t k2-daemon-host-restart-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT
# Every K2_/K5_ setting goes, but the parity rig's choice of program.
for v in $(env | grep -oE '^(K2|K2SO|K5)_[A-Z0-9_]+' | grep -vx 'K5_CLI_UNDER_TEST' || true); do unset "$v"; done
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }

export HOME="$WORK/home"
mkdir -p "$HOME/$BRAND_HOME"
GET_FILE="$WORK/get"    # GET /cli/daemon/host-restart's answer
POST_FILE="$WORK/post"  # POST's answer
LOG_FILE="$WORK/log"

cat >"$WORK/stub.py" <<'PY'
import os
from http.server import BaseHTTPRequestHandler, HTTPServer
class H(BaseHTTPRequestHandler):
    def _send(self, code, data):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        path = self.path.split("?")[0]
        with open(os.environ["LOG_FILE"], "a") as f:
            f.write("GET %s\n" % path)
        if path == "/cli/daemon/host-restart":
            self._send(200, open(os.environ["GET_FILE"], "rb").read())
        else:
            self._send(200, b'{"phase":"ready","version":"0.0.0-test"}')
    def do_POST(self):
        path = self.path.split("?")[0]
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with open(os.environ["LOG_FILE"], "a") as f:
            f.write("POST %s %s\n" % (path, body.decode()))
        self._send(200, open(os.environ["POST_FILE"], "rb").read())
    def log_message(self, *_a):
        pass
HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
PY

PORT="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
printf '{}' >"$GET_FILE"
printf '{}' >"$POST_FILE"
GET_FILE="$GET_FILE" POST_FILE="$POST_FILE" LOG_FILE="$LOG_FILE" PORT="$PORT" python3 "$WORK/stub.py" &
STUB_PID=$!
for _i in $(seq 1 50); do
    curl -sf --connect-timeout 1 "http://127.0.0.1:${PORT}/boot-status" >/dev/null 2>&1 && break
    sleep 0.1
done
printf '%s\n' "$PORT" >"$HOME/$BRAND_HOME/daemon.port"

run() { : >"$LOG_FILE"; rc=0; out="$(env HOME="$HOME" K2_PORT="$PORT" K2_HOOK_TOKEN=test-token "$K2_CLI" daemon host-restart "$@" 2>"$WORK/err")" || rc=$?; err="$(cat "$WORK/err")"; }
requests() { tr '\n' ';' <"$LOG_FILE"; }

# ── status ────────────────────────────────────────────────────────────
printf '%s' '{"restartNeeded":true,"origin":"before_switch","agentsAccessibility":false,"running":false,"run":{"state":"done","resumed":["p1","p2"],"sessionsEnded":5,"warnings":["the old host held no main listener"]}}' >"$GET_FILE"
run status
assert_eq "status: exit 0" "$rc" "0"
assert_eq "status: the lines" "$out" "$(printf '%s\n%s\n%s\n%s' \
    "Terminal host: started by another app (before_switch). Agents can't get Accessibility or Screen Recording until it restarts: $BRAND_CLI daemon host-restart" \
    "Agents' Accessibility: not allowed. In System Settings → Privacy & Security → Accessibility, turn on $BRAND_NAME Daemon." \
    "Last restart: done (2 main agent(s) resumed, 5 session(s) ended)." \
    "Note: the old host held no main listener")"
assert_eq "status: one GET" "$(requests)" "GET /cli/daemon/host-restart;"

printf '%s' '{"restartNeeded":false,"origin":"same_app","agentsAccessibility":true,"running":false,"run":null}' >"$GET_FILE"
run status
assert_eq "status, this app's host" "$out" "$(printf '%s\n%s' "Terminal host: started by this app." "Agents' Accessibility: allowed.")"

printf '%s' '{"restartNeeded":false,"origin":"no_host","agentsAccessibility":null,"run":null}' >"$GET_FILE"
run status
assert_eq "status, no host, not a Mac" "$out" "Terminal host: not running (the next agent starts it)."

printf '%s' '{"restartNeeded":false,"origin":"unknown","detail":"no_launch_record"}' >"$GET_FILE"
run status
assert_eq "status, unknown" "$out" "Terminal host: nothing to fix (unknown)."

printf '%s' '{"error":{"code":"owner_only","hint":"a person restarts the terminal host"}}' >"$GET_FILE"
run status
assert_eq "status refused: exit 3" "$rc" "3"
assert_eq "status refused: the hint" "$err" "Error: a person restarts the terminal host"

printf '%s' 'not json' >"$GET_FILE"
run status
assert_eq "status, no usable answer: exit 1" "$rc" "1"
assert_eq "status, no usable answer: the line" "$err" "Error: the $BRAND_NAME daemon gave no usable answer"

# ── restart ───────────────────────────────────────────────────────────
printf '%s' '{"started":true,"drainSeconds":30,"run":{"state":"draining"}}' >"$POST_FILE"
printf '%s' '{"restartNeeded":false,"origin":"same_app","running":false,"run":{"state":"done","newPtydPid":4321,"resumed":["p1"],"cutMidTurn":1,"leftForLater":2,"resumeFailed":[["p9","the workspace is gone"]],"warnings":["the new host didn'"'"'t take the main listener"],"sessionsEnded":4}}' >"$GET_FILE"
run
assert_eq "restart: exit 0" "$rc" "0"
assert_eq "restart: the lines" "$out" "$(printf '%s\n%s\n%s\n%s\n%s\n%s' \
    "Restarting the terminal host. Agents get up to 30 s to finish their turn; then every agent and terminal tab ends." \
    "Done. The new terminal host is pid 4321. 1 main agent(s) resumed their conversation." \
    "1 turn(s) were cut; those agents resume the conversation, not the turn." \
    "2 other session(s) come back when their tab opens or their heartbeat fires." \
    "Not resumed: p9: the workspace is gone" \
    "Note: the new host didn't take the main listener")"
assert_eq "restart: POST, then GET" "$(requests)" 'POST /cli/daemon/host-restart {"drainSeconds":30,"anyway":false};GET /cli/daemon/host-restart;'

printf '%s' '{"started":true,"drainSeconds":0,"run":{"state":"draining"}}' >"$POST_FILE"
printf '%s' '{"running":false,"run":{"state":"done","newPtydPid":7,"resumed":[]}}' >"$GET_FILE"
run --wait 0 --anyway
assert_eq "restart --wait 0 --anyway: exit 0" "$rc" "0"
assert_eq "restart --wait 0 --anyway: the body" "$(requests)" 'POST /cli/daemon/host-restart {"drainSeconds":0,"anyway":true};GET /cli/daemon/host-restart;'
assert_eq "restart, nothing resumed: the lines" "$out" "$(printf '%s\n%s' \
    "Restarting the terminal host. Agents get up to 0 s to finish their turn; then every agent and terminal tab ends." \
    "Done. The new terminal host is pid 7. 0 main agent(s) resumed their conversation.")"

printf '%s' '{"running":false,"run":{"state":"failed","error":"the old terminal host (pid 9) is still running"}}' >"$GET_FILE"
run --wait 5
assert_eq "a failed run: exit 1" "$rc" "1"
assert_eq "a failed run: the error" "$err" "Error: the old terminal host (pid 9) is still running"

printf '%s' '{"error":{"code":"not_needed","hint":"x"}}' >"$POST_FILE"
run
assert_eq "not needed: exit 0" "$rc" "0"
assert_eq "not needed: the line" "$out" "Nothing to fix: this app started the terminal host. --anyway restarts it all the same."
assert_eq "not needed: only the POST" "$(requests)" 'POST /cli/daemon/host-restart {"drainSeconds":30,"anyway":false};'

printf '%s' '{"error":{"code":"owner_only","hint":"a person restarts the terminal host"}}' >"$POST_FILE"
run
assert_eq "refused: exit 3" "$rc" "3"
assert_eq "refused: the hint" "$err" "Error: a person restarts the terminal host"

printf '%s' '{"error":{"code":"already_running","hint":"a terminal host restart is under way"}}' >"$POST_FILE"
run
assert_eq "already running: exit 1" "$rc" "1"
assert_eq "already running: the hint" "$err" "Error: a terminal host restart is under way"

# ── words it doesn't take: exit 2, nothing sent ─────────────────────────
for words in "--wait 91" "--wait abc" "--wait" "--wait -1" "now"; do
    # shellcheck disable=SC2086
    run $words
    assert_eq "'$words': exit 2" "$rc" "2"
    assert_eq "'$words': nothing sent" "$(requests)" ""
done

# ── nothing listening: curl's exit code (7), nothing on stdout ─────────
CLOSED="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')"
mkdir -p "$WORK/closed-home/$BRAND_HOME"
printf '%s\n' "$CLOSED" >"$WORK/closed-home/$BRAND_HOME/daemon.port"
for words in "status" ""; do
    # shellcheck disable=SC2086
    rc=0; out="$(env HOME="$WORK/closed-home" K2_PORT="$CLOSED" K2_HOOK_TOKEN=test-token "$K2_CLI" daemon host-restart $words 2>/dev/null)" || rc=$?
    assert_eq "'$words' with nothing listening: curl's exit 7" "$rc" "7"
    assert_eq "'$words' with nothing listening: nothing on stdout" "$out" ""
done

# ── help ──────────────────────────────────────────────────────────────
for words in "--help" "-h" "status --help" "--anyway -h"; do
    # shellcheck disable=SC2086
    run $words
    assert_eq "'$words': exit 0" "$rc" "0"
    assert_eq "'$words': the help's first line" "$(printf '%s\n' "$out" | head -n 1)" "Usage: $BRAND_CLI daemon host-restart [status] [--wait <seconds>] [--anyway]"
    assert_eq "'$words': nothing sent" "$(requests)" ""
done

echo ""
echo "daemon_host_restart: $pass passed, $fail failed"
[ "$fail" = 0 ]
