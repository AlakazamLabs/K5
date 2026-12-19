#!/usr/bin/env bash
# Retiring an agent and bringing one back are a person's step. In an agent's
# session `k2 agent retire` and `k2 agent unretire` send the session's
# passport, which K2 refuses (person_only, exit 3) with the line that asks
# with a card, and never go on to the owner token on this computer. K2
# answers both on the session's socket; this holds too for a socket that
# says it doesn't serve them, where other commands go on over TCP as the
# owner (the stub's "notserved").
#
#   1. In a session: the owner token is never sent; exit 3 with K2's words
#      and the Ask line.
#   2. In a session with no passport: nothing is sent.
#   3. In a person's own terminal: the owner token, and it works.
#   4. Scripting: the old remove flags in either spelling point at
#      `agent remove`; --json never asks (it needs --yes); with input that
#      isn't a terminal it never waits on one, a controlling terminal or not.
#   5. An answer with no date says "retired earlier", never 1970.
#
# Bite: send with _sidecar_send instead of _retire_send.
# Offline: a stub daemon on loopback and a stub cell socket, a temp HOME.
# Run with: bash tests/cli/agent_retire_is_a_persons_step.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }
pass=0; fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(cd "$(mktemp -d /tmp/k2retp-XXXXXX)" && pwd -P)"
STUB=""
cleanup() {
    if [ -n "$STUB" ]; then kill "$STUB" 2>/dev/null || true; wait "$STUB" 2>/dev/null || true; fi
    rm -rf "$WORK"
}
trap cleanup EXIT
OWNER="owner-tok-retire-7171"
PASSPORT="sessR.passport8282"
LOG="$WORK/log"; SOCK="$WORK/cell.sock"
mkdir -p "$WORK/home/.k2" "$WORK/tmp"
: >"$LOG"

cat >"$WORK/stub.py" <<'PY'
import json, os, socketserver, threading
from http.server import BaseHTTPRequestHandler, HTTPServer
LOG, OWNER, LOCK = os.environ["LOG_FILE"], os.environ["OWNER"], threading.Lock()

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    door = "tcp"
    def address_string(self):
        return "stub"
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(n)
        path, auth = self.path.split("?")[0], self.headers.get("Authorization") or "-"
        with LOCK, open(LOG, "a") as f:
            f.write("%s %s %s\n" % (self.door, path, auth))
        if path == "/cli/workspace/msg":
            # A paired server's answer with no date in it.
            code, out = 200, {"success": False, "reason": "agent_retired", "retired": {"agent": "old", "at": 0, "note": "", "successor": ""}}
        elif not path.startswith("/cli/agent/retirement/"):
            code, out = 200, {"view": "full", "phase": "ready", "features": []}
        elif self.door == "uds" and open(os.environ["MODE_FILE"]).read().strip() == "notserved":
            code, out = 404, {"error": "route not served on cell socket"}
        elif auth == "Bearer " + OWNER:
            code, out = 200, {"ok": True, "agent": "old", "steps": [], "nothingRestored": "Nothing was restored"}
        else:
            code, out = 403, {"ok": False, "error": {"code": "person_only", "hint": "a person's step"}, "permission": {"requestable": True, "command": "k2 permission request agent.x agent=old", "tail": "permission request agent.x agent=old"}}
        data = json.dumps(out).encode()
        self.send_response(code)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = _any
    def log_message(self, *_a):
        pass

class U(H):
    door = "uds"

class T(socketserver.ThreadingMixIn, HTTPServer):
    daemon_threads = True

class S(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

u = S(os.environ["SOCK"], U)
threading.Thread(target=u.serve_forever, daemon=True).start()
t = T(("127.0.0.1", 0), H)
open(os.environ["PORT_FILE"] + ".tmp", "w").write(str(t.server_port))
os.rename(os.environ["PORT_FILE"] + ".tmp", os.environ["PORT_FILE"])
t.serve_forever()
PY
echo served >"$WORK/mode"
LOG_FILE="$LOG" MODE_FILE="$WORK/mode" OWNER="$OWNER" SOCK="$SOCK" PORT_FILE="$WORK/port" "$PY" -I "$WORK/stub.py" &
STUB=$!
for _ in $(seq 1 100); do [ -s "$WORK/port" ] && break; sleep 0.05; done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }
PORT="$(cat "$WORK/port")"
printf '%s\n' "$OWNER" >"$WORK/home/.k2/heartbeat.token"
printf '%s\n' "$OWNER" >"$WORK/home/.k2/daemon.token"
printf '%s\n' "$PORT" >"$WORK/home/.k2/heartbeat.port"
printf '%s\n' "$PORT" >"$WORK/home/.k2/daemon.port"

# run NAME=VALUE… -- <k2 args>: OUT, RC and SENT (the retirement requests).
run() {
    local env_args=()
    while [ "$1" != "--" ]; do env_args+=("$1"); shift; done
    shift
    : >"$LOG"; RC=0
    OUT="$(env -i HOME="$WORK/home" PATH="$PATH" TMPDIR="$WORK/tmp" TERM=dumb LC_ALL=C \
        ${env_args[@]+"${env_args[@]}"} "$K2_CLI" "$@" 2>&1 </dev/null)" || RC=$?
    SENT="$(grep ' /cli/agent/retirement/' "$LOG" || true)"
}

for verb in "retire old --yes" "unretire old"; do
    # shellcheck disable=SC2086
    set -- $verb
    echo "== k2 agent $verb"
    for mode in served notserved; do
        echo "$mode" >"$WORK/mode"
        run "K2_HOOK_SOCK=$SOCK" "K2_HOOK_TOKEN=$PASSPORT" -- agent "$@"
        [ -n "$SENT" ] || bad "in a session ($mode): no request reached the stub: $OUT"
        if printf '%s' "$SENT" | grep -q "$OWNER"; then
            bad "in a session ($mode): it went out as the owner: $SENT"
        elif [ "$RC" = 3 ] && [[ "$OUT" == *person_only* ]] && [[ "$OUT" == *"Ask with: "*" permission request agent.x agent=old"* ]]; then
            ok "in a session ($mode): the passport, refused person_only with the Ask line, exit 3"
        else
            bad "in a session ($mode): exit $RC: $OUT"
        fi
    done
    run "K2_HOOK_SOCK=$SOCK" -- agent "$@"
    if [ -z "$SENT" ] && [ "$RC" != 0 ]; then ok "in a session with no passport: nothing is sent"; else bad "no passport: exit $RC, sent: $SENT"; fi
    run -- agent "$@"
    if [ "$RC" = 0 ] && [ "$SENT" = "tcp /cli/agent/retirement/$([ "$1" = retire ] && echo set || echo clear) Bearer $OWNER" ]; then
        ok "a person's own terminal: the owner token, done"
    else
        bad "a person's own terminal: exit $RC, sent: $SENT: $OUT"
    fi
done
echo "== scripting"
run -- agent retire old --archive-to=/srv/old
if [ "$RC" = 2 ] && [ -z "$SENT" ] && [[ "$OUT" == *"agent remove old --archive-to /srv/old"* ]]; then ok "--archive-to=<dir> points at agent remove"; else bad "--archive-to=: exit $RC: $OUT"; fi
run -- agent retire old --archive-to --force
if [ "$RC" = 2 ] && [ -z "$SENT" ] && [[ "$OUT" == *"--archive-to <dir> --force"* ]]; then ok "--archive-to with no dir keeps --force"; else bad "--archive-to --force: exit $RC: $OUT"; fi
run -- agent retire old --json
if [ "$RC" = 2 ] && [ -z "$SENT" ] && [[ "$OUT" == *"--json doesn't ask"* ]]; then ok "--json without --yes asks nothing and sends nothing"; else bad "--json: exit $RC: $OUT"; fi
# A controlling terminal, input from /dev/null: never waits on the terminal.
"$PY" -I - "$K2_CLI" "$WORK/home" "$WORK/tmp" >"$WORK/tty.out" 2>&1 <<'PY' && TTY_RC=0 || TTY_RC=$?
import os, pty, select, sys, time, signal
cli, home, tmp = sys.argv[1:4]
pid, fd = pty.fork()
if pid == 0:
    os.execve("/bin/sh", ["sh", "-c", 'exec "$0" agent retire old </dev/null', cli], {"HOME": home, "PATH": os.environ["PATH"], "TMPDIR": tmp, "TERM": "dumb", "LC_ALL": "C"})
end, out = time.time() + 20, b""
while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try:
            out += os.read(fd, 4096)
        except OSError:
            pass
    done, status = os.waitpid(pid, os.WNOHANG)
    if done:
        sys.stdout.write(out.decode("utf-8", "replace"))
        sys.exit(os.waitstatus_to_exitcode(status))
os.kill(pid, signal.SIGKILL)
sys.stdout.write(out.decode("utf-8", "replace") + "\nHUNG")
sys.exit(99)
PY
if [ "$TTY_RC" = 2 ] && grep -q "Run it again with --yes" "$WORK/tty.out"; then ok "no terminal input: exit 2 with the --yes line, no wait"; else bad "no terminal input: exit $TTY_RC: $(cat "$WORK/tty.out")"; fi
echo "== an answer with no date"
run -- msg old hello
if [ "$RC" = 3 ] && [[ "$OUT" == *"no longer works here (retired earlier)"* ]] && [[ "$OUT" != *1970* ]]; then ok "no date: retired earlier"; else bad "no date: exit $RC: $OUT"; fi
echo "Results: $pass passed, $fail failed"
[ "$fail" = 0 ]
