#!/usr/bin/env bash
# `k2 sources` (Garden v3 data sources, contract-sources-v1 §7): the noun
# is wired, help needs no daemon, the schema lists the
# verbs, and the CLI tool policy treats it as a locked `id` tool (inside a
# K2 terminal it sends the session passport, never the owner token).
#
# No daemon needed (one part talks to a stub on loopback). HOME is sandboxed. A missing python3 is a FAIL.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"

[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

WORK="$(mktemp -d -t k2-sources-cli-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
export HOME="$WORK/home"
mkdir -p "$HOME"
# No setting of the caller's: in a terminal of the app they name its real
# daemon, which the stub below must stand in for.
for v in $(env | sed -nE 's/^((K2|K5|K2SO)_[A-Za-z0-9_]*)=.*/\1/p'); do
    [ "$v" = K5_CLI_UNDER_TEST ] || unset "$v"
done

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

run() {
    set +e
    "$K2_CLI" "$@" >"$WORK/out" 2>"$WORK/err"
    rc=$?
    set -e
}

echo "== help without a daemon =="
for form in "sources" "sources --help" "sources help" "source -h" "sources list --help"; do
    # shellcheck disable=SC2086 # split the form into args on purpose
    run $form
    if [ "$rc" -eq 0 ] && grep -q "k2 sources list" "$WORK/out"; then
        ok "k2 $form prints the usage"
    else
        bad "k2 $form: exit $rc, out: $(head -c 200 "$WORK/out") err: $(head -c 200 "$WORK/err")"
    fi
done

echo "== schema lists the verbs =="
run --schema
if python3 - "$WORK/out" <<'PY'
import json, sys
doc = json.load(open(sys.argv[1], encoding="utf-8"))
names = {c["name"] for c in doc["commands"]}
need = {"sources list", "sources show", "sources read", "sources propose", "sources approve", "sources trigger"}
missing = sorted(need - names)
if missing:
    print("missing:", missing)
    sys.exit(1)
PY
then ok "schema has the sources verbs"; else bad "schema is missing sources verbs"; fi

echo "== tool policy: sources is a locked id tool =="
policy="$WORK/policy.sh"
sed -n '/^# BEGIN_CLI_TOOL_POLICY/,/^# END_CLI_TOOL_POLICY/p' "$CLI_BASH_SOURCE" >"$policy"
if [ -s "$policy" ]; then
    # shellcheck disable=SC1090
    . "$policy"
    if [ "$(_cli_tool_id_for_verb sources)" = "sources" ] \
        && [ "$(_cli_tool_id_for_verb source)" = "sources" ] \
        && [ "$(_cli_tool_default_mode sources)" = "id" ] \
        && _cli_tool_is_locked sources; then
        ok "sources → id, locked"
    else
        bad "sources tool policy: id=$(_cli_tool_id_for_verb sources) mode=$(_cli_tool_default_mode sources)"
    fi
else
    bad "tool policy markers not found"
fi

echo "== a source that uses a secret: how it gets approved =="
# The daemon still answers "needs_confirm" for one (older clients read it),
# but approving it takes no confirm since 0.47.0: the CLI must not say so.
cat >"$WORK/stub.py" <<'PY'
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def _send(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if self.path.split("?")[0] == "/cli/sources/edit":
            body = {"name": "db", "status": "proposed", "unbound": True, "warnings": []}
        else:
            body = {"name": "db", "status": "proposed", "approval": "needs_confirm", "warnings": []}
        raw = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    do_GET = do_POST = _send
    def log_message(self, *a): pass
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(sys.argv[1], "w").write(str(srv.server_port))
srv.serve_forever()
PY
python3 "$WORK/stub.py" "$WORK/port" &
stub=$!
trap 'kill "$stub" 2>/dev/null || true; rm -rf "$WORK"' EXIT
for _ in $(seq 1 100); do [ -s "$WORK/port" ] && break; sleep 0.1; done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }
mkdir -p "$HOME/.k2"
cp "$WORK/port" "$HOME/.k2/heartbeat.port"
printf 'stub-token' >"$HOME/.k2/heartbeat.token"
run sources propose --name db --label DB --url https://e.example/x --every 5m --secret API
if [ "$rc" -eq 0 ] && grep -q "Waiting for approval: a person approves it together with its secret" "$WORK/out" \
    && grep -q "sources approve --secret" "$WORK/out" && ! grep -qi "confirm" "$WORK/out"; then
    ok "propose says a person approves it with its secret, and no confirm"
else
    bad "propose: exit $rc, out: $(head -c 400 "$WORK/out") err: $(head -c 400 "$WORK/err")"
fi
run sources edit db --every 10m
if [ "$rc" -eq 0 ] && grep -q "The secret was unbound; a person approves it again" "$WORK/out" && ! grep -qi "confirm" "$WORK/out"; then
    ok "edit says the secret was unbound, and no confirm"
else
    bad "edit: exit $rc, out: $(head -c 400 "$WORK/out") err: $(head -c 400 "$WORK/err")"
fi

echo "== the help, the study page and the schema: no confirm for a secret =="
for args in "sources --help" "study data-sources"; do
    # shellcheck disable=SC2086
    run $args
    if [ "$rc" -eq 0 ] && [ -s "$WORK/out" ] && ! grep -qi "confirm" "$WORK/out"; then
        ok "$args says no confirm"
    else
        bad "$args: exit $rc, $(grep -i confirm "$WORK/out" | head -3) err: $(head -c 300 "$WORK/err")"
    fi
done
run schema
said=$(python3 -c '
import json, sys
d = json.load(open(sys.argv[1]))
def entries(x):
    if isinstance(x, dict):
        if str(x.get("name", "")).startswith("sources "):
            yield x
        for v in x.values():
            yield from entries(v)
    elif isinstance(x, list):
        for v in x:
            yield from entries(v)
found = list(entries(d))
assert len(found) > 10, len(found)
print("\n".join(e["name"] for e in found if "confirm" in json.dumps(e).lower()))
' "$WORK/out")
if [ "$rc" -eq 0 ] && [ -z "$said" ]; then
    ok "the schema's sources entries say no confirm"
else
    bad "schema: exit $rc, entries saying confirm: $said err: $(head -c 300 "$WORK/err")"
fi

echo
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
