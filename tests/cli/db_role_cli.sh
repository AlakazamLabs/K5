#!/usr/bin/env bash
# `k2 db role …` and `k2 db run --role` against a stand-in daemon: names and
# choices go out, never SQL; the lines the daemon answers are printed; a
# refusal ends with its own exit. `--passfile` keeps the password out of the
# command's environment and arguments, in a file only this user reads, which
# is gone when the command ends, also when it is told to stop.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }

DIR="$(mktemp -d -t k2-db-role-XXXXXX)"
FAKE_PID=""
cleanup() {
    if [ -n "$FAKE_PID" ]; then kill "$FAKE_PID" 2>/dev/null || true; wait "$FAKE_PID" 2>/dev/null || true; fi
    cd /
    rm -rf "$DIR"
    hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$DIR/fake.py" <<'PY'
import http.server, json, sys, urllib.parse
log_path, port_path = sys.argv[1], sys.argv[2]
class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        u = urllib.parse.urlsplit(self.path)
        q = {k: v for k, v in urllib.parse.parse_qsl(u.query) if k != "token"}
        n = int(self.headers.get("Content-Length") or 0)
        b = json.loads(self.rfile.read(n) or b"null") if n else None
        with open(log_path, "a") as f:
            f.write(json.dumps({"m": self.command, "p": u.path, "q": q, "b": b}, sort_keys=True) + "\n")
        status, out = 200, {"ok": True, "lines": ["line one", "line two"]}
        if u.path == "/cli/db/role/connection":
            out = {"ok": True, "db": "jobs", "role": "loader", "host": "127.0.0.1", "port": 5432, "user": "jobs__loader",
                   "password": "S3CRET:pw\\x", "dsn": "postgres://jobs__loader:S3CRET@127.0.0.1:5432/jobs"}
            if b.get("name") == "marker":
                status, out = 409, {"ok": False, "error": {"code": "no_login", "hint": "marker can't log in", "exit": 3}}
        elif b and b.get("name") == "agent":
            status, out = 400, {"ok": False, "error": {"code": "bad_role_name", "hint": "agent is taken", "exit": 2}}
        elif b and b.get("name") == "busy":
            status, out = 409, {"ok": False, "error": {"code": "db_busy", "hint": "in a moment", "exit": 1}}
        raw = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    do_GET = do_POST = _any
    def log_message(self, *a):
        pass
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(port_path, "w").write(str(srv.server_address[1]))
srv.serve_forever()
PY
python3 -I "$DIR/fake.py" "$DIR/requests.log" "$DIR/port" &
FAKE_PID=$!
for _ in $(seq 1 50); do [ -s "$DIR/port" ] && break; sleep 0.1; done
[ -s "$DIR/port" ] || fail "the stand-in daemon did not start"
export K2_PORT="$(cat "$DIR/port")"
export K2_HOOK_TOKEN=owner-token
mkdir -p "$DIR/ws" "$DIR/tmp"
cd "$DIR/ws"
export TMPDIR="$DIR/tmp"

run() {
    set +e
    OUT="$("$CLI" "$@" 2>"$DIR/stderr")"
    RC=$?
    ERR="$(cat "$DIR/stderr")"
    set -e
}
last() { tail -1 "$DIR/requests.log" | python3 -c "import json,sys; r=json.load(sys.stdin); print(repr(($1)))"; }

run db role add loader --login --bypass-rls --db jobs
[ "$RC" = 0 ] && [ "$OUT" = "line one
line two" ] || fail "add prints the daemon's lines: rc=$RC $OUT $ERR"
[ "$(last 'r["m"], r["p"], r["b"]["op"], r["b"]["name"], r["b"]["login"], r["b"]["bypassRls"], r["b"]["db"]')" = "('POST', '/cli/db/role', 'add', 'loader', True, True, 'jobs')" ] || fail "add's request: $(last r)"
run db role set app:shop --timeout statement=30s --timeout lock=off
[ "$(last 'r["b"]["timeouts"]')" = "{'lock': None, 'statement': '30s'}" ] || fail "the limits: $(last r)"
run db role list --check
[ "$(last 'r["m"], r["p"], r["q"]["check"]')" = "('GET', '/cli/db/roles', '1')" ] || fail "list: $(last r)"
run db role add agent; [ "$RC" = 2 ] || fail "a bad name ends with 2: $RC"
run db role add busy; [ "$RC" = 1 ] || fail "busy ends with 1: $RC"
run db role make x; [ "$RC" = 2 ] || fail "no such step: $RC"
run db role set rep --read all --write orders,lines --write app.x --no-access invoices
[ "$(last 'r["b"]["read"], r["b"]["write"], r["b"]["noAccess"]')" = "('all', 'orders,lines,app.x', 'invoices')" ] || fail "rights: $(last r)"
run db role join agent marker --no-set
[ "$(last 'r["b"]["op"], r["b"]["name"], r["b"]["group"], r["b"]["set"]')" = "('join', 'agent', 'marker', False)" ] || fail "join: $(last r)"
run db role leave app:shop pg_monitor
[ "$(last 'r["b"]["op"], r["b"]["name"], r["b"]["group"]')" = "('leave', 'app:shop', 'pg_monitor')" ] || fail "leave: $(last r)"
for w in "db role join x" "db dsn --role x" "db dsn --ref --role x --as Y"; do
    # shellcheck disable=SC2086
    run $w; [ "$RC" = 2 ] || fail "$w: $RC"
done
for w in "db role --help" "db role" "db role set x --help"; do
    # shellcheck disable=SC2086
    run $w; [ "$RC" = 0 ] || fail "$w: $RC"
    case "$OUT" in "k2 db role — "*"role add reporting --login --read all"*|"k5 db role — "*"role add reporting --login --read all"*) ;; *) fail "$w prints the roles' own page: $OUT" ;; esac
done
run db --help
for w in "role add <name>" "db role --help" "--passfile"; do
    case "$OUT" in *"$w"*) ;; *) fail "the help names $w" ;; esac
done

# Without --passfile: the URL is in the environment, nowhere else.
run db run --role loader -- sh -c 'echo "args:$*"; echo "url:$DATABASE_URL"; exit 5' sh a
[ "$RC" = 5 ] || fail "the command's own exit: $RC $ERR"
[ "$OUT" = "args:a
url:postgres://jobs__loader:S3CRET@127.0.0.1:5432/jobs" ] || fail "the URL is in its environment: $OUT"

run db run --role loader -- sh -c 'echo "$PGUSER $PGPASSWORD $PGHOST $PGPORT $PGDATABASE"'
[ "$OUT" = "jobs__loader S3CRET 127.0.0.1 5432 jobs" ] || fail "psql needs no URL: $OUT"
PGUSER=me run db run --role loader --as OTHER_URL -- sh -c 'echo "$PGUSER"'
[ "$OUT" = "me" ] || fail "--as leaves psql's variables alone: $OUT"

# With it: not in the environment, not in an argument; in a private file.
cat >"$DIR/look.sh" <<'SH'
#!/bin/sh
echo "url:$DATABASE_URL"
echo "psql:$PGUSER@$PGHOST:$PGPORT/$PGDATABASE"
env | grep -c 'S3CRET' | sed 's/^/env:/'
case "$*" in *S3CRET*) echo "args: a password" ;; *) echo "args: clean" ;; esac
python3 -c 'import os, stat, sys
p = os.environ["PGPASSFILE"]
print("file:%o folder:%o" % (stat.S_IMODE(os.stat(p).st_mode), stat.S_IMODE(os.stat(os.path.dirname(p)).st_mode)))
print("line:" + open(p).read().rstrip("\n"))'
read -r typed; echo "stdin:$typed"
echo "$PGPASSFILE" >"$1"
# What another process of this user sees of the whole family.
ps -o args= -p "$$" -p "$PPID" | grep -c S3CRET | sed 's/^/ps:/'
exit 6
SH
chmod +x "$DIR/look.sh"
set +e
OUT="$(echo hello | "$CLI" db run --role loader --passfile -- "$DIR/look.sh" "$DIR/where" 2>"$DIR/stderr")"
RC=$?
set -e
[ "$RC" = 6 ] || fail "the command's own exit with --passfile: $RC $(cat "$DIR/stderr")"
[ "$OUT" = 'url:postgres://jobs__loader@127.0.0.1:5432/jobs
psql:jobs__loader@127.0.0.1:5432/jobs
env:0
args: clean
file:600 folder:700
line:127.0.0.1:5432:jobs:jobs__loader:S3CRET\:pw\\x
stdin:hello
ps:0' ] || fail "with --passfile: $OUT"
[ ! -e "$(cat "$DIR/where")" ] || fail "the password file is still there"
[ -z "$(ls -A "$TMPDIR")" ] || fail "something is left in the temp folder: $(ls -A "$TMPDIR")"

# Told to stop: the command is too, and the file goes.
rm -f "$DIR/where"
"$CLI" db run --role loader --passfile -- sh -c 'trap "exit 9" TERM; echo "$PGPASSFILE" >"$0"; i=0; while [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done' "$DIR/where" &
PID=$!
for _ in $(seq 1 100); do [ -s "$DIR/where" ] && break; sleep 0.1; done
[ -s "$DIR/where" ] || fail "the command did not start"
kill -TERM "$PID"
set +e; wait "$PID"; RC=$?; set -e
[ "$RC" = 9 ] || fail "SIGTERM reaches the command, whose exit is passed on: $RC"
[ ! -e "$(cat "$DIR/where")" ] || fail "the password file is there after a SIGTERM"

run db run --role marker --passfile -- true
[ "$RC" = 3 ] && [ -z "$(ls -A "$TMPDIR")" ] || fail "a refusal runs nothing: $RC $ERR"
case "$ERR" in *no_login*) ;; *) fail "and says why: $ERR" ;; esac
run db run --passfile -- true; [ "$RC" = 2 ] || fail "--passfile needs --role: $RC"
run db run --role x --actor migrator -- true; [ "$RC" = 2 ] || fail "--role and --actor: $RC"

echo "PASS db_role_cli"
