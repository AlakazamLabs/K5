#!/usr/bin/env bash
# Every Python a command starts is one with its own modules and settings
# (-I). Tried with commands of each kind (`python3 -c`, `python3 - <<`, the
# script on stdin beside its values, `python3 -m`): the python3 on PATH here
# writes down how it was started.
#
# Then the shell's python3 by itself: no python3 on PATH is still no python3,
# PYTHONUTF8 still counts, and what is started for the person has their
# PYTHON* settings as they were.
#
# Offline: a stand-in daemon on loopback, a throwaway HOME.
# Run with: bash tests/cli/python_own_path.sh
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }
for v in $(env | grep -E '^(K[25](SO)?_|PYTHON)' | cut -d= -f1); do unset "$v"; done
unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY ALL_PROXY all_proxy
export NO_PROXY="127.0.0.1,localhost" no_proxy="127.0.0.1,localhost"

pass=0; fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

W="$(cd "$(mktemp -d -t k2-ownpath-XXXXXX)" && pwd -P)"; PID=""
cleanup() { [ -z "$PID" ] || { kill "$PID" 2>/dev/null || true; wait "$PID" 2>/dev/null || true; }; rm -rf "$W"; }
trap cleanup EXIT

export HOME="$W/home"; H="$HOME/$BRAND_HOME"; STARTS="$W/starts"; export STARTS
mkdir -p "$H" "$W/plain/.k2" "$W/py"

printf '#!/bin/sh\nprintf "%%s\\n" "$1" >>"$STARTS"\nexec "%s" "$@"\n' "$PY" >"$W/py/python3"; chmod 755 "$W/py/python3"

cat >"$W/stub.py" <<'PY'
import http.server, json, os, sys
WORDS = "Grüße, 東京 \U0001f389"
A = {"ok": True, "phase": "ready", "protocol": 1, "version": "0", "features": [], "projects": [], "items": [], "rows": [], "groups": [{"id": "g1", "name": WORDS, "members": [], "memberCount": 0}], "agents": [],
     "domains": [], "inboxes": [], "messages": [], "stores": [], "tickets": [], "schedules": [], "calendars": [], "enabled": False, "count": 0}
class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        sent = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if sent:
            open(sys.argv[1] + ".sent", "ab").write(sent + b"\n")
        body = json.dumps(A).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = _any
    def log_message(self, *a): pass
s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1] + ".tmp", "w").write(str(s.server_port)); os.rename(sys.argv[1] + ".tmp", sys.argv[1])
s.serve_forever()
PY
"$PY" -I "$W/stub.py" "$W/port" & PID=$!
for _ in $(seq 1 200); do [ -s "$W/port" ] && break; sleep 0.05; done
[ -s "$W/port" ] || { echo "FAIL: no stand-in server" >&2; exit 1; }
cp "$W/port" "$H/heartbeat.port"; printf 'owner-tok' >"$H/heartbeat.token"; chmod 600 "$H/heartbeat.token"

# try WORDS…: whatever Python the command starts, it starts with -I.
all=0
try() {
    local n
    : >"$STARTS"
    ( cd "$W/plain" && PATH="$W/py:$PATH" "$CLI" "$@" ) >/dev/null 2>&1 </dev/null || true
    n="$(wc -l <"$STARTS" | tr -d ' ')"; all=$((all + n))
    if grep -qvx -e -I "$STARTS"; then bad "$*: a Python without -I"; else ok "$*: $n with -I"; fi
}
echo "== the commands"
try study errors --json
try feedback list
try project list
try preset list
try db list
try hostmail status
try mail list
try calendar list
try clone preview x --host http://127.0.0.1:1 --token-stdin
try domain list
try compute nodes
try compute run --plan -- true
try agent list
try agents list
try heartbeat list
try whoami

# The shell command starts one for most of these; k5 answers most by itself.
[ "$(head -c 2 "$CLI")" != '#!' ] || [ "$all" -gt 10 ] || bad "only $all Pythons were started: nothing is shown here"

echo "== the person's own settings"
mkdir "$W/no-python"
for c in "project list" "calendar list" "mail list"; do
    # shellcheck disable=SC2086
    want="$( cd "$W/plain" && "$CLI" $c 2>&1 </dev/null; echo "exit $?" )"
    # shellcheck disable=SC2086
    got="$( cd "$W/plain" && PYTHONHOME="$W/no-python" "$CLI" $c 2>&1 </dev/null; echo "exit $?" )"
    [ "$got" = "$want" ] && ok "$c: the same with a PYTHONHOME that has no Python in it" || bad "$c with a PYTHONHOME: $(printf '%s' "$got" | head -c 200 | tr '\n' ' ')"
done

# Words outside ASCII come whole in and out in every language setting, and a
# setting of Python's own (which it no longer reads) can't cut them.
echo "== Grüße, 東京 🎉"
WORDS="Grüße, 東京 🎉"
for how in LANG=C LC_ALL=C LC_ALL=POSIX LANG= LANG=C.UTF-8 PYTHONIOENCODING=ascii PYTHONIOENCODING=latin-1 PYTHONCOERCECLOCALE=0 PYTHONUTF8=1 PYTHONUTF8=0 "LC_ALL=C PYTHONUTF8=1"; do
    # shellcheck disable=SC2086
    got="$( cd "$W/plain" && env -u LANG -u LC_ALL -u LC_CTYPE $how "$CLI" project list 2>"$W/e1" </dev/null )" || true
    case "$got" in *"$WORDS"*) ok "$how: they are shown whole" ;; *) bad "$how: $(printf '%s' "$got" | head -c 200) $(tail -n 1 "$W/e1")" ;; esac
    rm -f "$W/port.sent"
    ( cd "$W/plain" && env -u LANG -u LC_ALL -u LC_CTYPE $how "$CLI" feedback ask "$WORDS" --body "$WORDS" ) >/dev/null 2>"$W/e1" </dev/null || true
    "$PY" -I -c 'import json, sys
said = [json.loads(l) for l in open(sys.argv[1], encoding="utf-8")]
sys.exit(0 if any(v.get("title") == sys.argv[2] for v in said) else 1)' "$W/port.sent" "$WORDS" 2>/dev/null && ok "$how: they are sent whole" || bad "$how: sent $(head -c 300 "$W/port.sent" 2>/dev/null) $(tail -n 1 "$W/e1")"
done

echo "== the shell's python3 by itself"
awk '/^if type -P python3 / { on = 1 } on; on && /^fi$/ { exit }' "$SCRIPT_DIR/../../cli/src/prelude.sh" >"$W/python3.sh"
grep -q 'command python3 -I' "$W/python3.sh" || { echo "FAIL: the shell's python3 was not found" >&2; exit 1; }
own() { ( cd "$W/plain"; . "$W/python3.sh"; "$@" ); }
[ "$(own python3 -c 'import json, sys; print(sys.flags.isolated, sys.argv[1])' 'a b')" = "1 a b" ] && [ "$(printf 'import json, sys\nprint(sys.argv)\n' | own python3 - x)" = "['-', 'x']" ] \
    && [ "$(printf '{}' | own python3 -m json.tool)" = "{}" ] && ok "-c, - and -m: isolated, the arguments as given" || bad "-c, - or -m"
got="$(for v in 1 0; do PYTHONUTF8=$v own python3 -c 'import sys; print(sys.flags.utf8_mode)'; done | tr '\n' ' ')"
[ "$got" = "1 0 " ] && ok "PYTHONUTF8 counts" || bad "PYTHONUTF8: $got"
theirs() { PYTHONPATH="$W/theirs" own sh -c 'printf %s "$PYTHONPATH"'; }
[ "$(theirs)" = "$W/theirs" ] && ok "a program that is started has the person's own settings" || bad "PYTHONPATH became: $(theirs)"
( PATH="$W/nothing"; . "$W/python3.sh"; ! command -v python3 >/dev/null ) && ok "no python3 on PATH: there is none" || bad "with no python3 on PATH there seems to be one"

# A value set for one call is that call's alone, with POSIXLY_CORRECT too: no
# later program has it. By itself with this bash, then through the command: a
# curl that writes its environment down. `compute logs` is the shell's in k5
# too under this setting; most others k5 answers itself, with no curl.
{ grep '^set [+]o posix$' "$SCRIPT_DIR/../../cli/src/prelude.sh" || true; cat "$W/python3.sh"; cat <<'SH'; } >"$W/posix.sh"
MADE_UP=value python3 -c 'import os; assert os.environ["MADE_UP"] == "value"'
printf x | MADE_UP=value python3 -c 'pass'
[ -z "${MADE_UP:-}" ] && ! env | grep -q '^MADE_UP='
SH
for b in "$BASH" /bin/bash; do
    POSIXLY_CORRECT=1 "$b" "$W/posix.sh" && ok "POSIXLY_CORRECT, bash $("$b" -c 'echo "${BASH_VERSION%%(*}"'): a value for one call is that call's alone" || bad "POSIXLY_CORRECT, $b: a value for one call is still there after it"
done
mkdir "$W/shim"; REAL_CURL="$(command -v curl)"
printf '#!/bin/sh\nenv | sed "s/=.*//" >>"%s"\nexec "%s" "$@"\n' "$W/env.names" "$REAL_CURL" >"$W/shim/curl"; chmod 755 "$W/shim/curl"
for c in "compute logs j1" "project list" "feedback list" "agents list" "mail list" "whoami"; do
    # shellcheck disable=SC2086
    ( cd "$W/plain" && PATH="$W/shim:$PATH" POSIXLY_CORRECT=1 "$CLI" $c ) </dev/null >"$W/o1" 2>"$W/e1" || true
    [ "$c" != "compute logs j1" ] || [ -s "$W/env.names" ] || { echo "FAIL: $c started no curl: nothing is proven here. It said: $(head -c 600 "$W/o1") $(head -c 600 "$W/e1")" >&2; exit 1; }
done
grep -E '^(ATOKEN|PTOKEN|_K5_PY_HEADERS|_K5_PY_HTTP|RESP)$' "$W/env.names" >"$W/left" && bad "POSIXLY_CORRECT: a later program has $(sort -u "$W/left" | tr '\n' ' ')" || ok "POSIXLY_CORRECT: no later program of a command has the values of an earlier call"

echo "$pass passed, $fail failed"
[ "$fail" = 0 ]
