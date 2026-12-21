#!/usr/bin/env bash
# `k2 db query` in front of a fake daemon: what is sent (POST /cli/db/sql,
# the values as they were given, the SQL on no helper's argv when it came
# from a file), what is printed where, and the exit code. The SQL itself is
# tested against real Postgres (crates/k2-sql/src/db_query/real_pg.rs).
#
# Hermetic: temp HOME, no network. Loud.
# Run with: bash tests/cli/db_query_cli.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }
CHECKS=0
ok() { CHECKS=$((CHECKS+1)); echo "ok   $1"; }

W="$(mktemp -d -t k2-db-query-XXXXXX)"
FAKE_PID=""
cleanup() {
    cd /
    if [ -n "$FAKE_PID" ]; then kill "$FAKE_PID" 2>/dev/null || true; wait "$FAKE_PID" 2>/dev/null || true; fi
    rm -rf "$W"
    hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$W/fake.py" <<'PY'
import http.server, json, sys
work = sys.argv[1]
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode()
        with open(work + "/log", "a") as f:
            f.write("%s %s %s\n" % (self.command, self.path.split("?")[0], body))
        try: status, out = json.load(open(work + "/answer"))
        except FileNotFoundError: status, out = 200, {"ok": True, "text": " n\n---\n 1\n(1 row)\n", "notes": [], "exit": 0}
        data = out.encode() if isinstance(out, str) else json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = _any
srv = http.server.HTTPServer(("127.0.0.1", 0), H)
open(work + "/port", "w").write(str(srv.server_address[1]))
srv.serve_forever()
PY
python3 -I "$W/fake.py" "$W" &
FAKE_PID=$!
for _ in $(seq 1 50); do [ -s "$W/port" ] && break; sleep 0.1; done
[ -s "$W/port" ] || fail "the fake daemon did not start"
export K2_PORT="$(cat "$W/port")" K2_HOOK_TOKEN=owner-token
mkdir -p "$W/ws"
cd "$W/ws"

# run <args…>: OUT, ERR, RC; stdin is $IN.
IN=""
run() {
    set +e
    printf '%s' "$IN" | "$CLI" db query "$@" >"$W/out" 2>"$W/err"
    RC=$?
    set -e
    OUT="$(cat "$W/out")" ERR="$(cat "$W/err")"
}
sent() { tail -n 1 "$W/log" | cut -d' ' -f3-; }
count() { if [ -f "$W/log" ]; then wc -l <"$W/log" | tr -d ' '; else echo 0; fi; }
want() { [ "$2" = "$3" ] || fail "$1
  got:  $2
  want: $3"; ok "$1"; }
has() { case "$2" in *"$3"*) ok "$1" ;; *) fail "$1: no '$3' in: $2" ;; esac; }
answer() { printf '%s' "$1" >"$W/answer"; }
# json <python expression on b, the body sent>
json() { sent | python3 -c 'import json,sys; b=json.load(sys.stdin); print(json.dumps(eval(sys.argv[1]), ensure_ascii=False))' "$1"; }

# ── what is sent ─────────────────────────────────────────────────────
run 'SELECT 1 AS n'
want "a table is printed as the daemon made it" "$OUT|$RC" " n
---
 1
(1 row)|0"
want "the route" "$(tail -n 1 "$W/log" | cut -d' ' -f1,2)" "POST /cli/db/sql"
want "nothing that wasn't asked" "$(json '[k for k in b if k != "project"]')" '["sql", "format"]'
run 'SELECT $1, $2, $3, $4' --param "Bob's"' \list; DROP TABLE t' --param-null --param=--write --param -5 --db jobs --json --limit 7 --timeout 5
want "values as they are, in order" "$(json 'b["params"]')" '["Bob'"'"'s \\list; DROP TABLE t", null, "--write", "-5"]'
want "the flags" "$(json '[b["db"], b["format"], b["limit"], b["timeout"], "write" in b]')" '["jobs", "json", 7, 5, false]'
run 'UPDATE t SET a = 1' --write --dry-run --test --actor migrator --csv --analyze
want "the switches" "$(json '[b["write"], b["dryRun"], b["test"], b["actor"], b["format"], b["analyze"]]')" '[true, true, true, "migrator", "csv", true]'
P="$(json 'b["project"]')"
run 'SELECT $1' --param --workspace=elsewhere --json
want "a value that looks like a workspace is a value" "$(json 'b["params"]')" '["--workspace=elsewhere"]'
want "and the workspace stays this one" "$(json 'b["project"]')" "$P"
printf 'SELECT 1;\nSELECT $$é$$;\n' >"$W/q.sql"
run --file "$W/q.sql"
want "a file's SQL, whole" "$(json '[b["sql"], b["file"]]')" '["SELECT 1;\nSELECT $$é$$;\n", true]'
IN=$'typed by someone else\n'
run 'INSERT INTO n VALUES ($1, $2)' --write --param-file - --param x
want "stdin as a value: one line break less" "$(json 'b["params"]')" '["typed by someone else", "x"]'
IN='SELECT 2'
run --file -
want "stdin as the SQL" "$(json 'b["sql"]')" '"SELECT 2"'
IN=""

# A file's SQL and value are on no helper's argv.
mkdir -p "$W/shim"
for t in curl python3; do
    printf '#!/bin/sh\nprintf "%%s\\n" "$*" >>"%s/argv"\nexec "%s" "$@"\n' "$W" "$(command -v $t)" >"$W/shim/$t"
    chmod +x "$W/shim/$t"
done
printf 'SELECT $1 /* MARKsql */' >"$W/secret.sql"; printf 'MARKvalue' >"$W/secret.txt"
PATH="$W/shim:$PATH" run --file "$W/secret.sql" --param-file "$W/secret.txt"
want "a file's SQL and value arrive" "$(json '["MARKsql" in b["sql"], b["params"]]')" '[true, ["MARKvalue"]]'
if [ -f "$W/argv" ] && grep -q MARK "$W/argv"; then fail "the SQL or a value is on a helper's argv: $(grep MARK "$W/argv" | head -1)"; fi
ok "a file's SQL and value are on no argv"

# ── what is printed, and the exit ────────────────────────────────────
answer '[200, {"ok": true, "text": "a\n1\n", "notes": ["customers has access rules: you see the rows they allow.", "é"], "exit": 1}]'
run 'SELECT 1' --csv
want "stdout is the text alone" "$OUT" "a
1"
want "notes go to stderr, and the daemon's exit counts" "$ERR|$RC" "customers has access rules: you see the rows they allow.
é|1"
answer '[400, {"ok": false, "error": {"code": "needs_write", "hint": "this would change data", "text": "Error: this would change data\nNothing was changed.", "exit": 2}}]'
run 'DELETE FROM t'
want "an error in words" "$OUT|$ERR|$RC" "|Error: this would change data
Nothing was changed.|2"
run 'DELETE FROM t' --json
want "an error as JSON, on stderr" "$OUT|$ERR|$RC" '|{"error":{"code":"needs_write","hint":"this would change data"}}|2'
answer '[403, {"ok": false, "error": {"code": "forbidden", "hint": "not yours"}}]'
run 'SELECT 1'
want "not allowed" "$ERR|$RC" '{"error":{"code":"forbidden","hint":"not yours"}}|3'
answer '[404, {"ok": false, "error": {"code": "not_found", "hint": "no database"}}]'
run 'SELECT 1'
want "no such database" "$ERR|$RC" '{"error":{"code":"not_found","hint":"no database"}}|1'

# ── usage: said before anything is sent ──────────────────────────────
n="$(count)"
usage() { local name="$1" word="$2"; shift 2; run "$@"; want "$name: exit" "$RC" 2; has "$name" "$ERR" "$word"; }
usage "no SQL" "give the SQL in single quotes"
usage "SQL in two words" "one pair of single quotes" "SELECT" "1"
usage "SQL and a file" "use one" 'SELECT 1' --file "$W/q.sql"
usage "a dash alone" "--file -" -
usage "an unknown flag" "unexpected '--bogus'" 'SELECT 1' --bogus
usage "two outputs" "use one" 'SELECT 1' --json --csv
usage "--limit in words" "takes a number" 'SELECT 1' --limit many
usage "--param at the end" "--param needs a value" 'SELECT 1' --param
usage "--db with no name" "--db needs a value" 'SELECT 1' --db --json
usage "stdin twice" "read once" --file - --param-file -
usage "no such file" "can't read the file" --file "$W/nothing.sql"
printf '\377' >"$W/bad.sql"
usage "not UTF-8" "isn't UTF-8 text" --file "$W/bad.sql"
usage "a device as the file" "/dev/zero is not a file" --file /dev/zero
usage "a device as a value" "/dev/zero is not a file" 'SELECT $1' --param-file /dev/zero
# A pipe is refused at once: without that, the read waits for a writer.
mkfifo "$W/pipe"
( sleep 3; exec 3>"$W/pipe"; echo 'SELECT 1' >&3 ) & WRITER=$!
usage "a pipe as the file" "is not a file" --file "$W/pipe"
kill "$WRITER" 2>/dev/null || true; wait "$WRITER" 2>/dev/null || true
IN="$(head -c 4194305 /dev/zero | tr '\0' x)"
usage "stdin with no end" "stdin is over 4 MB" --file -
IN=""
# Together: two values of 3 MB are each within the limit, the request isn't.
head -c 3145728 /dev/zero | tr '\0' x >"$W/three"
usage "the request together" "together are over 4 MB" 'SELECT $1, $2' --param-file "$W/three" --param-file "$W/three"
want "nothing was sent" "$(count)" "$n"

# ── help ─────────────────────────────────────────────────────────────
for h in "--help" "-h" "help"; do
    run "$h"
    has "db query $h" "$OUT" "db query — run SQL in your workspace's database"
done
rm -f "$W/answer"
run 'SELECT $1' --param --help
want "a value may be --help" "$(json 'b["params"]')" '["--help"]'
run 'SELECT $1' --param --
want "a value may be --" "$(json 'b["params"]')" '["--"]'
usage "a -- of its own" "unexpected '--'" 'SELECT 1' --
echo "db_query_cli: $CHECKS passed, 0 failed"
