#!/usr/bin/env bash
# The record-only header X-K5-Acting-Passport (an agent's passport on a
# request made with the owner token) goes only to this computer's own daemon:
# http://127.0.0.1 or localhost at the port the daemon published, and only
# with the owner token from disk. Never to another server on this computer
# (an App, a tunnel's end, a test server at another port), never with another
# credential: in the shell's requests (_k2_cfg_auth) and in its Python's
# (_K5Acting).
#
# A stand-in daemon at the published port and a decoy at another port, both
# on loopback, log what reaches them. No real daemon, no real home.
# Run with: bash tests/cli/acting_header_only_to_own_daemon.sh
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"
PY="$(command -v python3)"
pass=0; fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d)"
PIDS=()
trap 'for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done; rm -rf "$WORK"' EXIT
cat >"$WORK/stub.py" <<'PY'
import os, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
log = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        with open(log, "a") as f:
            f.write((self.headers.get("X-K5-Acting-Passport") or "-") + "\n")
        self.send_response(200); self.send_header("Content-Length", "2"); self.end_headers(); self.wfile.write(b"{}")
    def log_message(self, *a): pass
s = ThreadingHTTPServer(("127.0.0.1", 0), H)
open(sys.argv[2] + ".tmp", "w").write(str(s.server_port)); os.rename(sys.argv[2] + ".tmp", sys.argv[2])
s.serve_forever()
PY
serve() { : >"$WORK/$1.log"; "$PY" -I "$WORK/stub.py" "$WORK/$1.log" "$WORK/$1.port" & PIDS+=($!); for _ in $(seq 1 200); do [ -s "$WORK/$1.port" ] && return 0; sleep 0.05; done; echo "FAIL: no stand-in" >&2; exit 1; }
serve daemon; serve decoy
DAEMON="$(cat "$WORK/daemon.port")"; DECOY="$(cat "$WORK/decoy.port")"
export K2_HOME="$WORK/home"; mkdir -p "$K2_HOME"; printf '%s\n' "$DAEMON" >"$K2_HOME/heartbeat.port"
OWNER="owner-tok-acting-4411"; PASSPORT="sess9.passport-acting-77"; OTHER="app-tok-5512"

# The shell's functions, lifted from the CLI's source.
FNS="$("$PY" -I - "$CLI_BASH_SOURCE" <<'PY'
import re, sys
src = open(sys.argv[1]).read()
for name in ["_k2_url_is_literal_loopback", "_k2_cq", "_k2_cfg_add", "_k2_port_ok", "_k2_published_port", "_k2_is_own_daemon_url", "_k2_cfg_auth", "_k2_py_session_sock_lines", "_k5_headers", "_k2_codex_headers", "_cli_badge_can_go_on", "_k5_py_headers"]:
    m = re.search(r"\n%s\(\) \{\n.*?\n\}\n" % re.escape(name), src, re.S)
    if m:
        print(m.group(0))
PY
)"
_K2_CYGPATH=""
eval "$FNS"
_K2_CODEX_HDRS=(); _k2_codex_headers() { _K2_CODEX_HDRS=(); }; _cli_badge_can_go_on() { return 1; }

echo "== the shell's requests"
cfg() { # cfg <base> <token>: the header lines _k2_cfg_auth writes
    local _K2_CFG="" BASE_URL="$1" SCOPED_TOKEN="$PASSPORT" DISK_OWNER_TOKEN="$OWNER"
    _k2_cfg_auth "$2"
    printf '%s' "$_K2_CFG" | grep -c 'X-K5-Acting-Passport' || true
}
[ "$(cfg "http://127.0.0.1:$DAEMON" "$OWNER")" = 1 ] && ok "the daemon, the owner token: named" || bad "the daemon, the owner token: not named"
[ "$(cfg "http://localhost:$DAEMON" "$OWNER")" = 1 ] && ok "localhost, the daemon's port: named" || bad "localhost, the daemon's port"
[ "$(cfg "http://127.0.0.1:$DECOY" "$OWNER")" = 0 ] && ok "another port of this computer: not named" || bad "another port: named"
[ "$(cfg "http://127.0.0.2:$DAEMON" "$OWNER")" = 0 ] && ok "another loopback address: not named" || bad "127.0.0.2: named"
[ "$(cfg "http://127.0.0.1:$DAEMON" "$OTHER")" = 0 ] && ok "another credential: not named" || bad "another credential: named"

echo "== the Python's requests"
HDRS="$(SCOPED_TOKEN="$PASSPORT" DISK_OWNER_TOKEN="$OWNER" TOKEN="$OWNER" _K5_CLI_VIA="" _k5_py_headers)"
eval "$(sed -n "/^_K5_PY_HTTP='\$/,/^'\$/p" "$CLI_BASH_SOURCE")"
_K5_PY_HTTP="$_K5_PY_HTTP" _K5_PY_HEADERS="$HDRS" "$PY" -I - "$DAEMON" "$DECOY" "$OWNER" "$OTHER" <<'PY'
import os, urllib.request
exec(os.environ.pop("_K5_PY_HTTP"))
import sys
daemon, decoy, owner, other = sys.argv[1:5]
if urllib.request._opener is None:
    urllib.request.install_opener(urllib.request.build_opener())
for port, cred, how in [(decoy, owner, "bearer"), (daemon, owner, "bearer"), (daemon, other, "bearer"), (daemon, owner, "query"), (decoy, owner, "query")]:
    url = "http://127.0.0.1:%s/cli/x" % port + ("?token=" + cred if how == "query" else "")
    req = urllib.request.Request(url)
    if how == "bearer":
        req.add_header("Authorization", "Bearer " + cred)
    urllib.request.urlopen(k5_request(req), timeout=10).read()
PY
want_daemon="$(printf '%s\n-\n%s\n' "$PASSPORT" "$PASSPORT")"
[ "$(cat "$WORK/daemon.log")" = "$want_daemon" ] && ok "the daemon: named with the owner token only (header and ?token=)" || bad "the daemon got: $(tr '\n' ' ' <"$WORK/daemon.log")"
[ "$(cat "$WORK/decoy.log")" = "$(printf -- '-\n-\n')" ] && ok "the decoy: never named" || bad "the decoy got: $(tr '\n' ' ' <"$WORK/decoy.log")"

echo; echo "acting_header_only_to_own_daemon: $pass passed, $fail failed"
[ "$fail" = 0 ]
