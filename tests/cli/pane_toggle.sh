#!/usr/bin/env bash
# S8a (§8): `k2 llm pane` and `k2 agent pane`, the agent pane's switches,
# against a stub daemon. No real daemon: the stub answers canned bodies and
# records every request (method, path, query and the Authorization header).
# Runs the same against the k5 binary (K5_CLI_UNDER_TEST,
# scripts/cli-parity.sh).
#
#   1. -h, --help and the word `help` print the page and send nothing;
#   2. the reads: every provider (one line each, "not supported yet"),
#      one provider, a workspace (the effective state, its source, the
#      provider), and --json passes the body through;
#   3. the sets: the query each sends, "saved" or "nothing changed (already
#      so)", inherit;
#   4. the errors: an unknown provider (not_found, exit 4, the daemon's
#      list in the hint), an unsupported provider set on (pane_unsupported,
#      exit 3, the plain sentence), a missing workspace and a bad value
#      (usage, exit 2, nothing sent), an answer that isn't JSON (exit 1);
#   5. in an agent's terminal (a hook socket, a passport, the owner token on
#      disk) both verbs send the passport, never the owner token; with no
#      passport they are refused (exit 3) and send nothing.
# Loud: every failure is named and the script exits 1.
# Run with: bash tests/cli/pane_toggle.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
eq() {
    if [ "$2" = "$3" ]; then ok "$1"; else
        bad "$1"; printf '      want: %s\n      got:  %s\n' "$3" "$2" >&2
    fi
}

WORK="$(mktemp -d -t k2-pane-toggle-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "${STUB_PID:-}" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
    hermetic_cli_cleanup
}
trap cleanup EXIT

REQ_LOG="$WORK/requests.log"
: >"$REQ_LOG"
mkdir -p "$WORK/proj/.k2" "$WORK/replies"

# The stub: $WORK/replies/<name> is the body for a path's last segment
# (support, provider, workspace), else {"ok":true}. /cli/whoami (the
# passport probe) is answered and not logged.
python3 - "$WORK" <<'PYEOF' &
import sys, urllib.parse, os
from http.server import BaseHTTPRequestHandler, HTTPServer
work = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def _handle(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        u = urllib.parse.urlparse(self.path)
        body = b'{"ok":true}'
        if u.path != "/cli/whoami":
            q = "&".join(sorted(p for p in u.query.split("&") if not p.startswith("project=")))
            with open(work + "/requests.log", "a") as f:
                f.write("%s %s %s auth=%s\n" % (self.command, u.path, q, self.headers.get("Authorization") or "-"))
            name = os.path.join(work, "replies", u.path.rsplit("/", 1)[-1])
            if os.path.exists(name):
                with open(name, "rb") as f:
                    body = f.read()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_GET(self):
        self._handle()
    def do_POST(self):
        self._handle()
srv = HTTPServer(("127.0.0.1", 0), H)
with open(work + "/port", "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 50); do
    [ -s "$WORK/port" ] && break
    sleep 0.1
done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
export K2_PORT="$(cat "$WORK/port")"
export K2_HOOK_TOKEN="owner-token-for-test"
export K2_PROJECT_PATH="$WORK/proj"
cd "$WORK/proj"

reply() { printf '%s' "$2" >"$WORK/replies/$1"; }

# run <args...>: OUT, ERR, RC; the requests it made in REQS.
run() {
    : >"$REQ_LOG"
    set +e
    OUT="$("$K2" "$@" </dev/null 2>"$WORK/err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/err")"
    REQS="$(cat "$REQ_LOG")"
}

LIST='{"providers":[{"provider":"grok","pane":false,"supported":false,"note":null},{"provider":"agy","pane":false,"supported":false,"note":null},{"provider":"claude","pane":true,"supported":true,"note":null},{"provider":"codex","pane":false,"supported":true,"note":"codex 0.9 is older than the pane needs"}],"presets":{"p1":"grok","p2":null}}'
UNSUPPORTED='{"error":{"code":"pane_unsupported","hint":"The K2 agent pane isn'"'"'t available for grok yet."}}'
NOT_FOUND='{"error":{"code":"not_found","hint":"providers: grok, agy, claude, codex (k2 llm pane)"}}'

echo "== help sends nothing =="
LLM_PAGE="$(cat "$ROOT/cli/text/help/llm/pane.txt")"
AGENT_PAGE="$(cat "$ROOT/cli/text/help/agent/pane.txt")"
for form in "llm pane -h" "llm pane --help" "llm pane help" "llm pane grok --help" "llm pane grok on -h" "llm pane --json -h"; do
    # shellcheck disable=SC2086
    run $form
    eq "k2 $form: exit 0" "$RC" 0
    eq "k2 $form: the page" "$OUT" "$LLM_PAGE"
    eq "k2 $form: nothing on stderr" "$ERR" ""
    eq "k2 $form: sends nothing" "$REQS" ""
done
for form in "agent pane -h" "agent pane --help" "agent pane help" "agent pane sales --help" "agent pane sales on -h"; do
    # shellcheck disable=SC2086
    run $form
    eq "k2 $form: exit 0" "$RC" 0
    eq "k2 $form: the page" "$OUT" "$AGENT_PAGE"
    eq "k2 $form: nothing on stderr" "$ERR" ""
    eq "k2 $form: sends nothing" "$REQS" ""
done

# With no connection details at all (no port, no token, nothing on disk)
# the help still prints: the connection gate knows these forms.
for form in "llm pane -h" "llm pane help" "agent pane --help" "agent pane help"; do
    : >"$REQ_LOG"
    set +e
    # shellcheck disable=SC2086
    OUT="$(env -u K2_PORT -u K2_HOOK_TOKEN "$K2" $form </dev/null 2>"$WORK/err")"
    RC=$?
    set -e
    eq "k2 $form, not connected: exit 0" "$RC" 0
    eq "k2 $form, not connected: nothing on stderr" "$(cat "$WORK/err")" ""
    case "$form" in llm*) page="$LLM_PAGE" ;; *) page="$AGENT_PAGE" ;; esac
    eq "k2 $form, not connected: the page" "$OUT" "$page"
    eq "k2 $form, not connected: sends nothing" "$(cat "$REQ_LOG")" ""
done

echo "== llm pane: the reads =="
reply support "$LIST"
# covers: llm pane
run llm pane
eq "llm pane: exit 0" "$RC" 0
eq "llm pane: one line per provider" "$OUT" "grok: off (not supported yet)
agy: off (not supported yet)
claude: on
codex: off (codex 0.9 is older than the pane needs)"
eq "llm pane: one GET of the support list" "$REQS" "GET /cli/pane/support  auth=Bearer owner-token-for-test"
# covers: llm pane --json
run llm pane --json
eq "llm pane --json: the body as it came" "$OUT" "$LIST"
reply support '{"provider":"grok","pane":false,"supported":false,"note":null}'
run llm pane grok
eq "llm pane grok: the line" "$OUT" "grok: off (not supported yet)"
eq "llm pane grok: asks for one" "$REQS" "GET /cli/pane/support provider=grok auth=Bearer owner-token-for-test"
reply support "$NOT_FOUND"
run llm pane cursor
eq "llm pane cursor: exit 4" "$RC" 4
eq "llm pane cursor: the daemon's list" "$ERR" '{"error":"not_found","hint":"providers: grok, agy, claude, codex (k2 llm pane)"}'
eq "llm pane cursor: nothing on stdout" "$OUT" ""

echo "== llm pane: the sets =="
reply provider "$UNSUPPORTED"
run llm pane grok on
eq "llm pane grok on: refused, exit 3" "$RC" 3
eq "llm pane grok on: the plain sentence" "$ERR" '{"error":"pane_unsupported","hint":"The K2 agent pane isn'"'"'t available for grok yet."}'
eq "llm pane grok on: one POST" "$REQS" "POST /cli/pane/provider pane=on&provider=grok auth=Bearer owner-token-for-test"
reply provider '{"provider":"grok","pane":false,"supported":false,"note":null,"changed":false}'
run llm pane grok off
eq "llm pane grok off: exit 0" "$RC" 0
eq "llm pane grok off: nothing changed" "$OUT" "grok: nothing changed (already so)
grok: off (not supported yet)"
reply provider '{"provider":"claude","pane":true,"supported":true,"note":null,"changed":true}'
run llm pane claude on --json
eq "llm pane claude on --json: the body" "$OUT" '{"provider":"claude","pane":true,"supported":true,"note":null,"changed":true}'
run llm pane claude on
eq "llm pane claude on: saved" "$OUT" "claude: saved
claude: on"
for form in "llm pane grok maybe" "llm pane grok on extra" "llm pane --yes" "llm pane ''" "llm pane grok ''" "llm pane grok on ''"; do
    eval "run $form"
    eq "k2 $form: usage, exit 2" "$RC" 2
    eq "k2 $form: the usage line" "$ERR" '{"error":"usage","hint":"usage: k2 llm pane [<provider> [on|off]] [--json]"}'
    eq "k2 $form: sends nothing" "$REQS" ""
done

echo "== agent pane =="
reply workspace '{"workspace":"alice-agent","override":null,"effective":false,"source":"provider","provider":"grok","provider_supported":true}'
# covers: agent pane
run agent pane alice-agent
eq "agent pane: exit 0" "$RC" 0
eq "agent pane: inherit, the provider" "$OUT" "alice-agent: off (inherit: the grok default)"
eq "agent pane: one GET" "$REQS" "GET /cli/pane/workspace workspace=alice-agent auth=Bearer owner-token-for-test"
# covers: agent pane --json
run agent pane alice-agent --json
eq "agent pane --json: exit 0" "$RC" 0
eq "agent pane --json: the body as it came" "$OUT" '{"workspace":"alice-agent","override":null,"effective":false,"source":"provider","provider":"grok","provider_supported":true}'
eq "agent pane --json: one GET" "$REQS" "GET /cli/pane/workspace workspace=alice-agent auth=Bearer owner-token-for-test"
reply workspace '{"workspace":"alice-agent","override":true,"effective":true,"source":"workspace","provider":"grok","provider_supported":true}'
run agent pane alice-agent
eq "agent pane: this workspace" "$OUT" "alice-agent: on (this workspace)"
reply workspace '{"workspace":"alice-agent","override":false,"effective":false,"source":"unsupported","provider":"grok","provider_supported":false}'
run agent pane alice-agent
eq "agent pane: not supported" "$OUT" "alice-agent: off (not supported yet for grok; this workspace says off)"
reply workspace '{"workspace":"bob","override":null,"effective":false,"source":"unsupported","provider":null,"provider_supported":false}'
run agent pane bob
eq "agent pane: none of the four" "$OUT" "bob: off (not supported yet for this workspace's agent)"
reply workspace '{"workspace":"alice-agent","override":null,"effective":false,"source":"unsupported","provider":"grok","provider_supported":false,"changed":true}'
run agent pane "alice agent/é" inherit
eq "agent pane inherit: exit 0" "$RC" 0
eq "agent pane inherit: saved" "$OUT" "alice-agent: saved
alice-agent: off (not supported yet for grok)"
eq "agent pane inherit: one POST, the name escaped" "$REQS" "POST /cli/pane/workspace pane=inherit&workspace=alice%20agent%2F%C3%A9 auth=Bearer owner-token-for-test"
reply workspace "$UNSUPPORTED"
run agent pane alice-agent on
eq "agent pane on: refused, exit 3" "$RC" 3
reply workspace '{"error":{"code":"not_found","hint":"workspace not found: nope (k2 agent list)"}}'
run agent pane nope
eq "agent pane nope: exit 4" "$RC" 4
eq "agent pane nope: the hint" "$ERR" '{"error":"not_found","hint":"workspace not found: nope (k2 agent list)"}'
reply workspace 'not json'
run agent pane alice-agent
eq "agent pane, an answer that isn't JSON: exit 1" "$RC" 1
eq "agent pane, an answer that isn't JSON: the line" "$ERR" "Error: the daemon gave no usable answer"
for form in "agent pane" "agent pane --json" "agent pane alice maybe" "agent pane alice on x" "agent pane alice ''"; do
    eval "run $form"
    eq "k2 $form: usage, exit 2" "$RC" 2
    eq "k2 $form: the usage line" "$ERR" '{"error":"usage","hint":"usage: k2 agent pane <workspace> [on|off|inherit] [--json]"}'
    eq "k2 $form: sends nothing" "$REQS" ""
done

echo "== an agent's terminal: the passport, never the owner token =="
mkdir -p "$HOME/.k2"
printf 'disk-owner-token\n' >"$HOME/.k2/heartbeat.token"
printf '%s\n' "$K2_PORT" >"$HOME/.k2/heartbeat.port"
reply provider "$UNSUPPORTED"
reply workspace '{"error":{"code":"pane_needs_person","hint":"a person sets it"}}'
in_cell() {
    K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_HOOK_TOKEN="$1" run "${@:2}"
}
in_cell "sess-1.passport-secret" agent pane alice-agent on
eq "agent pane in a cell: refused by the daemon, exit 3" "$RC" 3
eq "agent pane in a cell: sent with the passport" "$REQS" "POST /cli/pane/workspace pane=on&workspace=alice-agent auth=Bearer sess-1.passport-secret"
in_cell "sess-1.passport-secret" llm pane grok on
eq "llm pane in a cell: sent with the passport" "$REQS" "POST /cli/pane/provider pane=on&provider=grok auth=Bearer sess-1.passport-secret"
case "$REQS" in *disk-owner-token*) bad "llm pane in a cell sent the owner token" ;; *) ok "llm pane in a cell: never the owner token" ;; esac
(
    unset K2_HOOK_TOKEN
    export K2_HOOK_SOCK="$WORK/not-a-socket.sock"
    run agent pane alice-agent on
    printf '%s\n%s\n' "$RC" "$REQS" >"$WORK/nopass"
)
eq "agent pane in a cell with no passport: exit 3" "$(sed -n 1p "$WORK/nopass")" 3
eq "agent pane in a cell with no passport: sends nothing" "$(sed -n '2,$p' "$WORK/nopass")" ""

echo ""
echo "pane_toggle: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
