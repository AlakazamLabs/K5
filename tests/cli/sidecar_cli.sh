#!/usr/bin/env bash
# k2 sidecar v1 (prd-k2-sidecar-cli-v1 T2).
#
#   1. No daemon: help text; usage errors exit 2; both brief flags exit 2;
#      `k2 sessions spawn` is retired ("moved", exit 2); the tool catalog
#      lists `sidecar` as an `id` tool; schema and daily help list it.
#   2. A fake cell (K2_HOOK_SOCK + K2_HOOK_TOKEN set, owner token on disk)
#      against a stub daemon: the request carries the SCOPED token, never
#      the owner token; stdout is exactly the address; --json is the
#      route's JSON unchanged; `--brief -` reads stdin; refusals map to exit
#      codes (409 → 1, 403 → 3, 404 → 4, 413 → 2).
#      Workbench W1 (0.46.7): `new --worktree [--base]` bodies; review /
#      land / retire / interrupt request shapes; land and retire --discard
#      never act without a terminal or --yes; a refusal ends with the
#      permission card's Ask-with line when the daemon sends one.
#   3. A real headless daemon (temp HOME, claude shim): new / list / stop /
#      access end to end; BRIEF.md is 0600; the brief text never reaches
#      the daemon log.
# Build first for part 3: cargo build -p k2-daemon (CARGO_TARGET_DIR honoured).
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; BRAND_SHELL="$(cli_brand_shell)"; CLI_UNDER_TEST="$BRAND_SHELL"; cli_publish_port; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not found/executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
assert_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
assert_contains() { if <<<"$2" grep -Fq -- "$3"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }
assert_absent() { if <<<"$2" grep -Fq -- "$3"; then bad "$1 (unexpected $(printf %q "$3"))"; else ok "$1"; fi; }

WORK="$(mktemp -d -t k2-sidecar-cli-XXXXXX)"
STUB_PID=""
DAEMON_PID=""
cleanup() {
    [ -n "$STUB_PID" ] && kill "$STUB_PID" 2>/dev/null || true
    if [ -n "$DAEMON_PID" ]; then
        kill "$DAEMON_PID" 2>/dev/null || true
        sleep 0.3
        kill -9 "$DAEMON_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

# Never inherit a session's identity from the caller.
unset K2SO_PORT K2SO_HOOK_TOKEN K2_HOOK_SOCK K2SO_HOOK_SOCK K2_HOST \
    K2_PROJECT_PATH K2SO_PROJECT_PATH K2_CELL K2_API_CELL K2_PORT K2_HOOK_TOKEN || true

# ── 1. no daemon ─────────────────────────────────────────────────────
echo "== help + usage (no daemon) =="
HOME1="$WORK/home1"
mkdir -p "$HOME1"
nod() {
    env HOME="$HOME1" K2_PORT=1 K2_HOOK_TOKEN=test-token "$K2_CLI" "$@"
}
capture_nod() {
    set +e
    out="$(nod "$@" 2>&1)"
    rc=$?
    set -e
}

capture_nod sidecar --help
assert_eq "sidecar --help exit 0" "$rc" "0"
assert_contains "help: new" "$out" "$BRAND_CLI sidecar new <name> --harness <preset>"
assert_contains "help: list" "$out" "$BRAND_CLI sidecar list [--workspace <ws>] [--json]"
assert_contains "help: stop" "$out" "$BRAND_CLI sidecar stop <name> [--workspace <ws>] [--force] [--json]"
assert_contains "help: archive" "$out" "$BRAND_CLI sidecar archive <name>|--all-stopped [--workspace <ws>] [--json]"
assert_contains "help: access" "$out" "$BRAND_CLI sidecar access on|off|status [--workspace <ws>]"
assert_contains "help: harnesses" "$out" "$BRAND_CLI sidecar harnesses [--workspace <ws>] [--json]"
assert_contains "help: restart" "$out" "$BRAND_CLI sidecar restart <name>|<number> [--workspace <ws>] [--force] [--json]"
assert_contains "help: rename" "$out" "$BRAND_CLI sidecar rename <name>|<number> <new-name> [--workspace <ws>] [--json]"
assert_contains "help: any harness it lists" "$out" "--harness takes any id $BRAND_CLI sidecar harnesses lists"
assert_absent "help: no fixed list of harnesses" "$out" "agy (Antigravity), cursor-agent"
assert_contains "help: name vs tab label" "$out" "set-label sets only its tab's label"
assert_contains "help: secrets" "$out" "Do not put secrets in a brief."
assert_contains "help: study" "$out" "$BRAND_CLI study sidecars"
capture_nod sidecar
assert_eq "bare sidecar prints help" "$rc" "0"
assert_contains "bare sidecar help text" "$out" "open extra AI sessions"
# --help with no daemon at all (no port/token) still works.
set +e
out="$(env HOME="$HOME1" "$K2_CLI" sidecar --help 2>&1)"; rc=$?
set -e
assert_eq "sidecar --help needs no daemon" "$rc" "0"

capture_nod sidecar new
assert_eq "new without a name exit 2" "$rc" "2"
capture_nod sidecar new Gardens
assert_eq "new without --harness exit 2" "$rc" "2"
assert_contains "new usage text" "$out" "usage: $BRAND_CLI sidecar new <name> --harness <preset>"
printf 'x' > "$WORK/brief.md"
capture_nod sidecar new Gardens --harness claude --brief "$WORK/brief.md" --brief-text hi
assert_eq "both brief flags exit 2" "$rc" "2"
assert_contains "both brief flags say so" "$out" "not both"
capture_nod sidecar new Gardens --harness claude --brief "$WORK/nope.md"
assert_eq "missing brief file exit 2" "$rc" "2"
capture_nod sidecar new Gardens --harness claude --bogus
assert_eq "unknown flag exit 2" "$rc" "2"
capture_nod sidecar archive
assert_eq "archive with no name exit 2" "$rc" "2"
capture_nod sidecar archive one --all-stopped
assert_eq "archive with both exit 2" "$rc" "2"
capture_nod sidecar stop
assert_eq "stop without a name exit 2" "$rc" "2"
capture_nod sidecar rename one
assert_eq "rename without a new name exit 2" "$rc" "2"
capture_nod sidecar rename one Night Shift
assert_eq "rename with three names exit 2" "$rc" "2"
assert_contains "rename: a name with spaces is quoted" "$out" "a name with spaces goes in quotes"
capture_nod sidecar access maybe
assert_eq "access bad action exit 2" "$rc" "2"
capture_nod sidecar frobnicate
assert_eq "unknown verb exit 2" "$rc" "2"
# Workbench W1: the worktree verbs.
capture_nod sidecar --help
assert_contains "help: --worktree" "$out" "[--worktree [--base <ref>]]"
assert_contains "help: review" "$out" "$BRAND_CLI sidecar review <name>"
assert_contains "help: land" "$out" "$BRAND_CLI sidecar land <name> [--keep] [--yes]"
assert_contains "help: retire" "$out" "$BRAND_CLI sidecar retire <name> [--discard] [--keep-branch]"
assert_contains "help: interrupt" "$out" "$BRAND_CLI sidecar interrupt <name>"
assert_contains "help: agents ask" "$out" "permission request git.land sidecar=<name> tip=<sha>"
capture_nod sidecar new Fix --harness claude --base main
assert_eq "--base without --worktree exit 2" "$rc" "2"
capture_nod sidecar land
assert_eq "land without a name exit 2" "$rc" "2"
capture_nod sidecar retire fix --bogus
assert_eq "retire unknown flag exit 2" "$rc" "2"
capture_nod sidecar review a b
assert_eq "review with two names exit 2" "$rc" "2"

set +e
out="$(env HOME="$HOME1" "$K2_CLI" sessions spawn --agent foo 2>&1)"; rc=$?
set -e
assert_eq "sessions spawn retired exit 2" "$rc" "2"
assert_contains "sessions spawn says where it moved" "$out" "moved to: $BRAND_CLI sessions new"
# `k2 sessions new` has no worktree flag; it points at the sidecar verb.
for flag in --worktree --base; do
    capture_nod sessions new fix "$flag"
    assert_eq "sessions new $flag exit 2" "$rc" "2"
    assert_contains "sessions new $flag points at the sidecar verb" "$out" "$BRAND_CLI sidecar new <name> --harness <preset> --worktree"
    assert_contains "sessions new $flag names the flag" "$out" "$BRAND_CLI sessions new has no $flag."
done

eval "$(sed -n '/^# BEGIN_CLI_TOOL_POLICY/,/^# END_CLI_TOOL_POLICY/p' "$BRAND_SHELL")"
assert_eq "catalog: sidecar tool id" "$(_cli_tool_id_for_verb sidecar)" "sidecar"
assert_eq "catalog: sidecar is an id tool (SC35)" "$(_cli_tool_default_mode sidecar)" "id"

schema="$(env HOME="$HOME1" "$K2_CLI" --schema)"
# Over stdin, never argv: the whole schema as one argument is past Linux's
# per-argument limit ("Argument list too long").
printf '%s' "$schema" | python3 -c '
import json, sys
d = json.load(sys.stdin)
names = {c["name"] for c in d["commands"]}
for n in ("sidecar new", "sidecar list", "sidecar stop", "sidecar access"):
    assert n in names, n
assert "sessions spawn" not in names, "sessions spawn is retired"
' && ok "schema lists sidecar verbs, not sessions spawn" || bad "schema sidecar verbs"
help_daily="$(sed -n '/^cmd_help_v2_daily() {/,/^}/p' "$BRAND_SHELL")"
assert_contains "daily help lists sidecar" "$help_daily" "sidecar new <name> --harness <preset>"
assert_absent "internal help drops sessions spawn" "$(sed -n '/^cmd_help_internal() {/,/^}/p' "$BRAND_SHELL")" "sessions spawn"

# ── 2. fake cell → stub daemon ───────────────────────────────────────
echo "== fake cell: scoped token, stdout, --json, exit codes =="
OWNER="owner-disk-token-sidecar"
SCOPED="sess42.scoped-secret-sidecar"
HOME2="$WORK/home2"
mkdir -p "$HOME2/$BRAND_HOME"
echo "$OWNER" > "$HOME2/$BRAND_HOME/heartbeat.token"
chmod 600 "$HOME2/$BRAND_HOME/heartbeat.token"

python3 - "$WORK" <<'PYEOF' &
import json, os, sys, urllib.parse
import os as _os, re as _re
_BRAND = (_os.environ["BRAND_CLI"].encode(), _os.environ["BRAND_NAME"].encode())
def B(b):  # the answer in the words of the brand under test (as long as K2's)
    b = _re.sub(rb"(?<![\w./:$=-])k2(?= )", _BRAND[0], b)
    return _re.sub(rb"(?<![\w./$=-])K2(?![\w-])", _BRAND[1], b)
from http.server import BaseHTTPRequestHandler, HTTPServer

work = sys.argv[1]
REFUSE = {
    "live": (409, "sidecar_live"),
    "gated": (403, "gated"),
    "gone": (404, "no_such_sidecar"),
    "huge": (413, "brief_too_large"),
}

class H(BaseHTTPRequestHandler):
    def _go(self, method):
        length = int(self.headers.get("Content-Length", 0) or 0)
        body = self.rfile.read(length) if length else b""
        parsed = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(parsed.query)
        rec = {
            "method": method,
            "path": parsed.path,
            "token_query": (q.get("token") or [""])[0],
            "authorization": self.headers.get("Authorization") or "",
            "query": {k: v[0] for k, v in q.items()},
            "body": body.decode("utf-8", "replace"),
        }
        with open(os.path.join(work, "last_req.json"), "w") as f:
            json.dump(rec, f)
        status, out = 200, {}
        try:
            b = json.loads(body) if body else {}
        except ValueError:
            b = {k: v[0] for k, v in urllib.parse.parse_qs(body.decode("utf-8", "replace")).items()}
        with open(os.path.join(work, "seq.log"), "a") as f:
            f.write("%s %s %s\n" % (method, parsed.path, b.get("name") or b.get("workspace") or ""))
        name = (b.get("name") or "").lower()
        qname = (q.get("name") or [""])[0].lower()
        if name in REFUSE:
            status, code = REFUSE[name]
            out = {"error": {"code": code, "hint": "stub says " + code}}
        elif parsed.path == "/cli/sidecar/review":
            out = {"ok": True, "address": "k2/" + qname, "branch": "k2/" + qname, "dir": ".worktrees/k2-" + qname,
                   "onto": "main", "ontoHead": "0123456789abcdef", "tip": "abc1234def5678",
                   "commits": [{"sha": "abc1234def5678", "subject": "fix: it"}], "files": [{"status": "M", "path": "a.txt"}],
                   "dirty": [], "mainBranch": "main", "mainDirty": [], "canLand": True, "blocked": None, "taskState": "review"}
        elif parsed.path == "/cli/sidecar/land" and name == "asker":
            status = 403
            out = {"error": {"code": "land_needs_person", "hint": "only a person lands", "sidecar": "asker", "tip": "abc1234def5678"},
                   "permission": {"action": "git.land", "command": "k2 permission request git.land sidecar=asker tip=abc1234def5678 --why \"<what you need it for>\""}}
        elif parsed.path == "/cli/sidecar/land":
            out = {"ok": True, "address": "k2/" + name, "onto": "main", "from": "0123456789abcdef", "to": "fedcba9876543210",
                   "landed": [{"sha": "abc1234def5678", "subject": "fix: it"}], "count": 1,
                   "retired": {"ok": True, "how": "landed", "branchDeleted": True} if b.get("retire") else None, "retireError": None}
        elif parsed.path == "/cli/sidecar/retire":
            out = {"ok": True, "address": "k2/" + name, "retired": True, "how": "discarded" if b.get("discard") else "landed",
                   "branchDeleted": not b.get("keepBranch"), "discardedCommits": [], "discardedFiles": []}
        elif parsed.path == "/cli/sidecar/interrupt":
            out = {"ok": True, "address": "k2/" + name, "interrupted": True, "state": "live", "key": "esc"}
        elif parsed.path == "/cli/sidecar/new":
            out = {"ok": True, "address": "k2/" + name, "workspace": "k2", "handle": name,
                   "name": b.get("name"), "harness": "claude", "resumed": False,
                   "brief": {"path": ".k2/sidecars/%s/BRIEF.md" % name, "bytes": len(b.get("brief") or ""), "delivered": "launch_param"} if b.get("brief") is not None else None}
        elif parsed.path == "/cli/sidecar/stop":
            out = {"ok": True, "address": "k2/" + name, "stopped": name != "sleepy", "state": "asleep"}
        elif parsed.path == "/cli/sidecar/list" and (q.get("workspace") or [""])[0] == "restartws":
            rows = [{"address": "k2/" + h, "handle": h, "name": nm, "harness": hn, "state": "live", "resumable": res, "sessionId": "t-" + h, "conversationId": "c-" + h}
                    for h, nm, hn, res in (("gardens", "Gardens", "claude", True), ("39", None, "claude", True), ("40", "39", "plainbot", False),
                                           ("sleepy", "sleepy", "claude", True), ("nowake", "nowake", "claude", True), ("held", "held", "claude", True),
                                           ("fresh", "fresh", "plainbot", False), ("gone-preset", "gone-preset", "custom1", False),
                                           ("my-review", "My Review", "claude", True), ("live", "live", "claude", True))]
            rows.append({"address": "k2/oldsrv", "handle": "oldsrv", "name": "oldsrv", "harness": "plainbot", "state": "live"})
            out = {"ok": True, "workspace": "k2", "cap": 8, "live": 4, "agentsCanManage": True, "sidecars": rows}
        elif parsed.path == "/cli/sidecar/list":
            out = {"ok": True, "workspace": "k2", "cap": 8, "live": 0, "agentsCanManage": False, "sidecars": []}
        elif parsed.path == "/cli/sidecar/harnesses":
            out = {"ok": True, "harnesses": [{"id": "claude", "resumable": True}, {"id": "plainbot", "resumable": False}]}
        elif parsed.path == "/cli/sessions/roster":
            out = {"ok": True, "workspace": {"handle": "k2", "path": "/srv/k2", "id": "w1"}, "sessions": [
                {"role": "main", "address": "k2", "handle": None, "cli": "claude", "conversationId": "c-main"},
                {"role": "heartbeat", "address": None, "handle": "hb:daily", "cli": "claude", "conversationId": "c-hb"},
                {"role": "chat", "address": "k2/18", "handle": "18", "cli": "claude", "conversationId": "c-18", "paneGroupId": "p-18"},
                {"role": "sidecar", "address": "k2/my-review", "handle": "my-review", "cli": "codex", "conversationId": None, "paneGroupId": "p-mr"}]}
        elif parsed.path == "/cli/chat/rename" and b.get("custom_name") == "Taken":
            status, out = 400, {"error": "chat name slug 'taken' is already used by another session in this workspace"}
        elif parsed.path == "/cli/chat/rename":
            now = "k2/" + b["custom_name"].lower().replace(" ", "-")
            was = {"c-18": "k2/18", "p-mr": "k2/my-review"}[b["session_id"]]
            out = {"success": True, "conversationId": b["session_id"], "address": now}
            if now != was:
                out["previousAddress"] = was
        elif parsed.path == "/cli/workspace/msg":
            if b.get("workspace") == "k2/nowake":
                out = {"success": False, "error": {"code": "wake_failed", "hint": "stub says no"}}
            elif b.get("workspace") == "k2/held":
                out = {"success": True, "woke": False, "state": "starting"}
            else:
                out = {"success": True, "woke": True, "state": "accepted"}
        data = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(B(data))

    def do_GET(self):
        self._go("GET")

    def do_POST(self):
        self._go("POST")

    def log_message(self, *a):
        pass

srv = HTTPServer(("127.0.0.1", 0), H)
with open(os.path.join(work, "stub.port"), "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
disown "$STUB_PID" 2>/dev/null || true
for _ in $(seq 1 100); do [ -s "$WORK/stub.port" ] && break; sleep 0.05; done
STUB_PORT="$(cat "$WORK/stub.port")"

cell() {
    env HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_HOOK_TOKEN="$SCOPED" \
        K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" "$@"
}
last() { python3 -c "import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$WORK/last_req.json" "$1"; }

set +e
out="$(cell sidecar new Gardens --harness claude --brief-text 'do it' 2>"$WORK/err")"; rc=$?
set -e
assert_eq "new exit 0" "$rc" "0"
assert_eq "stdout is exactly the address" "$out" "k2/gardens"
assert_contains "stderr summary" "$(cat "$WORK/err")" "opened k2/gardens"
assert_eq "request carries the scoped token as Bearer" "$(last authorization)" "Bearer $SCOPED"
assert_eq "no token in the query" "$(last token_query)" ""
assert_absent "never the owner token" "$(cat "$WORK/last_req.json")" "$OWNER"
assert_eq "POST /cli/sidecar/new" "$(last path)" "/cli/sidecar/new"
python3 -c '
import json, sys
r = json.load(open(sys.argv[1])); b = json.loads(r["body"])
assert b == {"workspace": sys.argv[2], "name": "Gardens", "harness": "claude", "brief": "do it"}, b
' "$WORK/last_req.json" "$WORK/proj" && ok "new body shape" || bad "new body shape"

printf '# from stdin\nline two\n' | cell sidecar new Stdin --harness claude --brief - >/dev/null 2>&1
python3 -c '
import json, sys
b = json.loads(json.load(open(sys.argv[1]))["body"])
assert b["brief"] == "# from stdin\nline two\n", b
' "$WORK/last_req.json" && ok "--brief - reads stdin" || bad "--brief - reads stdin"

json_out="$(cell sidecar new Raw --harness claude --json 2>/dev/null)"
python3 -c '
import json, sys
v = json.loads(sys.argv[1])
assert v["address"] == "k2/raw" and v["ok"] is True and v["brief"] is None, v
' "$json_out" && ok "--json prints the route JSON" || bad "--json prints the route JSON ($json_out)"

list_json="$(cell sidecar list --json)"
assert_eq "list GET path" "$(last path)" "/cli/sidecar/list"
assert_eq "list sends the workspace" "$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['query']['workspace'])" "$WORK/last_req.json")" "$WORK/proj"
assert_eq "list scoped token as Bearer" "$(last authorization)" "Bearer $SCOPED"
assert_eq "list: no token in the query" "$(last token_query)" ""
python3 -c 'import json,sys; assert json.loads(sys.argv[1])["cap"] == 8' "$list_json" && ok "list --json shape" || bad "list --json shape"
assert_contains "list table empty state" "$(cell sidecar list)" "(no sidecars)"

stop_out="$(cell sidecar stop Gardens)"
assert_eq "stop prints stopped" "$stop_out" "stopped k2/gardens"
python3 -c '
import json, sys
b = json.loads(json.load(open(sys.argv[1]))["body"])
assert b == {"workspace": sys.argv[2], "name": "Gardens", "force": False}, b
' "$WORK/last_req.json" "$WORK/proj" && ok "stop body shape" || bad "stop body shape"

for pair in "live:1" "gated:3" "gone:4" "huge:2"; do
    nm="${pair%%:*}"; want="${pair##*:}"
    set +e
    err="$(cell sidecar new "$nm" --harness claude 2>&1 >/dev/null)"; rc=$?
    set -e
    assert_eq "refusal $nm exit $want" "$rc" "$want"
done
set +e
err="$(cell sidecar new live --harness claude 2>&1 >/dev/null)"
set -e
assert_contains "refusal prints code: hint" "$err" "sidecar_live: stub says sidecar_live"

echo "== Workbench W1 verbs (stub) =="
body_is() {
    python3 -c '
import json, sys
b = json.loads(json.load(open(sys.argv[1]))["body"])
want = json.loads(sys.argv[2])
assert b == want, (b, want)
' "$WORK/last_req.json" "$2" && ok "$1" || bad "$1 ($(last body))"
}
cell sidecar new Fix --harness claude --worktree --base develop >/dev/null 2>&1
body_is "new --worktree --base body" "{\"workspace\": \"$WORK/proj\", \"name\": \"Fix\", \"harness\": \"claude\", \"worktree\": true, \"base\": \"develop\"}"
cell sidecar new --worktree Fix2 --harness claude >/dev/null 2>&1
body_is "--worktree <name> names it" "{\"workspace\": \"$WORK/proj\", \"name\": \"Fix2\", \"harness\": \"claude\", \"worktree\": true}"

out="$(cell sidecar review fix)"
assert_eq "review GET path" "$(last path)" "/cli/sidecar/review"
assert_contains "review lists the commit" "$out" "abc1234def fix: it"
assert_contains "review says land is ready" "$out" "land: ready"

set +e
out="$(cell sidecar land fix </dev/null 2>&1)"; rc=$?
set -e
assert_eq "land with no terminal and no --yes exit 2" "$rc" "2"
assert_eq "land with no terminal only reviewed" "$(last path)" "/cli/sidecar/review"
assert_contains "land shows what would land" "$out" "abc1234def fix: it"
out="$(cell sidecar land fix --yes </dev/null 2>/dev/null)"
assert_eq "land POST path" "$(last path)" "/cli/sidecar/land"
body_is "land sends the reviewed tip and base" "{\"workspace\": \"$WORK/proj\", \"name\": \"fix\", \"expectTip\": \"abc1234def5678\", \"retire\": true, \"expectOnto\": \"0123456789abcdef\"}"
assert_contains "land prints what landed" "$out" "landed 1 commit from k2/fix on main"
assert_contains "land prints the retire" "$out" "retired k2/fix"
cell sidecar land fix --yes --keep </dev/null >/dev/null 2>&1
body_is "land --keep does not retire" "{\"workspace\": \"$WORK/proj\", \"name\": \"fix\", \"expectTip\": \"abc1234def5678\", \"retire\": false, \"expectOnto\": \"0123456789abcdef\"}"
set +e
err="$(cell sidecar land asker --yes </dev/null 2>&1 >/dev/null)"; rc=$?
set -e
assert_eq "land refused for an agent exit 3" "$rc" "3"
assert_contains "the refusal's code" "$err" "land_needs_person: only a person lands"
assert_contains "the refusal ends with the Ask-with line" "$err" "Ask with: $BRAND_CLI permission request git.land sidecar=asker tip=abc1234def5678"

cell sidecar retire fix >/dev/null 2>&1
body_is "retire body" "{\"workspace\": \"$WORK/proj\", \"name\": \"fix\", \"discard\": false, \"keepBranch\": false}"
set +e
cell sidecar retire fix --discard </dev/null >/dev/null 2>&1; rc=$?
set -e
assert_eq "retire --discard with no terminal and no --yes exit 2" "$rc" "2"
assert_eq "retire --discard with no terminal only reviewed" "$(last path)" "/cli/sidecar/review"
cell sidecar retire fix --discard --keep-branch --yes </dev/null >/dev/null 2>&1
body_is "retire --discard --keep-branch body" "{\"workspace\": \"$WORK/proj\", \"name\": \"fix\", \"discard\": true, \"keepBranch\": true}"

out="$(cell sidecar interrupt fix)"
body_is "interrupt body" "{\"workspace\": \"$WORK/proj\", \"name\": \"fix\"}"
assert_contains "interrupt prints it" "$out" "interrupted k2/fix (sent esc)"

echo "== restart: stop, then the wake in the same chat (stub) =="
# The stub stands in for the daemon; a real-daemon restart is not tested here.
TEXT="Your terminal was restarted; this is the same chat. No answer needed."
# The sidecar and msg requests, in order (others, such as /boot-status, left out).
seq_of() { grep -E ' /cli/(sidecar/(list|harnesses|stop)|workspace/msg) ' "$WORK/seq.log" | cut -d' ' -f1-3 | tr '\n' ';'; }
restart() {
    : > "$WORK/seq.log"
    set +e
    out="$(cell sidecar restart "$@" --workspace restartws 2>"$WORK/err")"; rc=$?
    set -e
    err="$(cat "$WORK/err")"
}
restart Gardens
assert_eq "restart exit 0" "$rc" "0"
assert_eq "restart says so" "$out" "restarted k2/gardens: a fresh terminal in the same chat"
assert_eq "restart: list, stop (the list's own handle), then the wake, in this order" "$(seq_of)" "GET /cli/sidecar/list ;POST /cli/sidecar/stop gardens;POST /cli/workspace/msg k2/gardens;"
python3 -c '
import json, sys, urllib.parse
r = json.load(open(sys.argv[1])); f = {k: v[0] for k, v in urllib.parse.parse_qs(r["body"]).items()}
assert r["path"] == "/cli/workspace/msg" and f["workspace"] == "k2/gardens" and f["text"] == sys.argv[2] and f["wake"] == "true", f
' "$WORK/last_req.json" "$TEXT" && ok "the wake is the one line, through the msg path, with wake on" || bad "wake message ($(last body))"
restart 39
assert_eq "restart by number exit 0" "$rc" "0"
assert_eq "a number is the number, never another sidecar's name" "$(seq_of)" "GET /cli/sidecar/list ;POST /cli/sidecar/stop 39;POST /cli/workspace/msg k2/39;"
restart "k2/My  Review"
assert_eq "ws/<display name> exit 0" "$rc" "0"
assert_contains "ws/<display name>: matched as stop matches it, its handle stopped" "$(seq_of)" "POST /cli/sidecar/stop my-review;POST /cli/workspace/msg k2/my-review;"
restart sleepy
assert_eq "an asleep one: exit 0" "$rc" "0"
assert_eq "an asleep one is only woken" "$out" "woke k2/sleepy (it was asleep): the same chat"
assert_contains "an asleep one: still woken" "$(seq_of)" "POST /cli/workspace/msg k2/sleepy;"
restart live
assert_eq "viewed (409): exit 1" "$rc" "1"
assert_contains "viewed: the refusal" "$err" "sidecar_live: stub says sidecar_live"
assert_absent "viewed: no wake" "$(seq_of)" "/cli/workspace/msg"
restart nowake
assert_eq "stop ok, wake failed: exit 1" "$rc" "1"
assert_contains "stop ok, wake failed: the reason, that it is asleep, and how to wake it" "$err" "stopped k2/nowake, but it did not wake (wake_failed: stub says no): it is asleep now. Wake it with: $BRAND_CLI msg -- k2/nowake"
restart nowake --json
assert_eq "--json on a failed wake: exit 1" "$rc" "1"
python3 -c '
import json, sys
lines = [l for l in sys.argv[1].splitlines() if l.strip()]
assert len(lines) == 1, lines
v = json.loads(lines[0])
assert v["ok"] is False and v["woke"] is False and v["stopped"] is True and v["wake"] == "failed" and v["reason"].startswith("wake_failed"), v
' "$out" && ok "--json on a failed wake is one object" || bad "--json failed wake ($out)"
restart held
assert_eq "a held wake: exit 0" "$rc" "0"
assert_contains "a held wake is said as it is" "$out" "stopped k2/held; it is starting (the wake message is held: starting"
restart held --json
python3 -c '
import json, sys
v = json.loads(sys.argv[1])
assert v["ok"] is True and v["woke"] is False and v["wake"] == "held" and v["state"] == "starting", v
' "$out" && ok "--json on a held wake: woke false" || bad "--json held ($out)"
restart Gardens --json
assert_eq "--json exit 0" "$rc" "0"
python3 -c '
import json, sys
lines = [l for l in sys.argv[1].splitlines() if l.strip()]
assert len(lines) == 1, lines
v = json.loads(lines[0])
assert v == {"ok": True, "address": "k2/gardens", "stopped": True, "woke": True}, v
' "$out" && ok "--json is one object" || bad "--json one object ($out)"
for m in main k2/primary; do
    restart "$m"
    assert_eq "Primary ($m) refused: exit 2" "$rc" "2"
    assert_contains "Primary ($m): the right way" "$err" "is the workspace's Primary, not a sidecar. Restart it with: $BRAND_CLI agent restart k2"
    assert_absent "Primary ($m): nothing stopped" "$(seq_of)" "/cli/sidecar/stop"
done
restart nobody
assert_eq "no such sidecar: exit 4" "$rc" "4"
assert_contains "no such sidecar: says so" "$err" "no_such_sidecar: no sidecar nobody in k2"
assert_absent "no such sidecar: nothing stopped" "$(seq_of)" "/cli/sidecar/stop"
for nm in fresh gone-preset; do
    restart "$nm"
    assert_eq "list says not resumable ($nm): exit 1" "$rc" "1"
    assert_contains "not resumable ($nm): says why" "$err" "can't resume its conversation, so a restart would start a fresh chat"
    assert_absent "not resumable ($nm): refused before the stop" "$(seq_of)" "/cli/sidecar/stop"
done
restart oldsrv
assert_eq "an older server (no resumable in the list): exit 1" "$rc" "1"
assert_eq "an older server: the harness list is asked, nothing stopped" "$(seq_of)" "GET /cli/sidecar/list ;GET /cli/sidecar/harnesses ;"
: > "$WORK/seq.log"
set +e
err="$(env K2_CELL=sidecar K2_SIDECAR_NAME=Gardens K2_PRIMARY=k2 HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_HOOK_TOKEN="$SCOPED" \
    K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" sidecar restart gardens --workspace restartws 2>&1 >/dev/null)"; rc=$?
set -e
assert_eq "a sidecar restarting itself: exit 2" "$rc" "2"
assert_contains "a sidecar restarting itself: says why" "$err" "a sidecar can't restart itself"
assert_absent "a sidecar restarting itself: nothing stopped" "$(seq_of)" "/cli/sidecar/stop"
: > "$WORK/seq.log"
set +e
out="$(env K2_CELL=sidecar K2_SIDECAR_NAME=Gardens K2_PRIMARY=other HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_HOOK_TOKEN="$SCOPED" \
    K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" sidecar restart gardens --workspace restartws 2>/dev/null)"; rc=$?
set -e
assert_eq "another workspace's sidecar of the same name is not itself" "$rc" "0"
# A chat renamed since it started: its ids say which it is, and its
# environment still has the name it started with.
as_cell() { # <K2_PANE_ID> <K2_SESSION_ID> <K2_SIDECAR_NAME>
    : > "$WORK/seq.log"
    set +e
    err="$(env K2_CELL=sidecar K2_PANE_ID="$1" K2_SESSION_ID="$2" K2_SIDECAR_NAME="$3" K2_PRIMARY=k2 HOME="$HOME2" K2_HOST=127.0.0.1 K2_PORT="$STUB_PORT" K2_HOOK_TOKEN="$SCOPED" \
        K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" sidecar restart gardens --workspace restartws 2>&1 >/dev/null)"; rc=$?
    set -e
}
itself() {
    assert_eq "itself, $1: exit 2" "$rc" "2"
    assert_contains "itself, $1: says why" "$err" "a sidecar can't restart itself"
    assert_absent "itself, $1: nothing stopped" "$(seq_of)" "/cli/sidecar/stop"
}
as_cell t-gardens c-before first-name; itself "by its terminal"
as_cell "" c-gardens first-name; itself "by its conversation"
as_cell "" t-gardens first-name; itself "by a terminal's id as its session"
as_cell t-other c-other Gardens
assert_eq "another terminal that started under this name restarts it" "$rc" "0"
restart Gardens --force
assert_contains "--force rides the stop" "$(cat "$WORK/seq.log")" "POST /cli/sidecar/stop gardens"
python3 -c '
import json, sys
r = json.load(open(sys.argv[1]))
' "$WORK/last_req.json" >/dev/null 2>&1 || true

echo "== rename: the roster, then the chat's rename (stub) =="
ren() {
    : > "$WORK/seq.log"
    set +e
    out="$(cell "$@" 2>"$WORK/err")"; rc=$?
    set -e
    err="$(cat "$WORK/err")"
}
sent() { grep -c ' /cli/chat/rename ' "$WORK/seq.log" || true; }
ren sidecar rename 18 Studio
assert_eq "rename exit 0" "$rc" "0"
assert_eq "rename says both addresses and the label" "$out" "renamed k2/18 to k2/studio (shown as Studio). Its old addresses still reach it."
body_is "rename body" '{"provider": "claude", "session_id": "c-18", "custom_name": "Studio", "project_path": "/srv/k2"}'
assert_eq "rename carries the scoped token" "$(last authorization)" "Bearer $SCOPED"
ren sessions rename k2/18 "Night Shift" --json
assert_eq "sessions rename is the same: exit 0" "$rc" "0"
assert_contains "--json is the route's own" "$out" '"previousAddress": "k2/18"'
ren sidecar rename "My Review" "MY REVIEW"
assert_eq "only the capitals: exit 0" "$rc" "0"
assert_eq "only the capitals: the address stays" "$out" "k2/my-review is shown as MY REVIEW now; its address is the same"
body_is "a chat with no conversation yet goes by its pane" '{"provider": "codex", "session_id": "p-mr", "custom_name": "MY REVIEW", "project_path": "/srv/k2"}'
ren sidecar rename 18 Taken
assert_eq "a taken name: exit 2" "$rc" "2"
assert_contains "a taken name: the daemon's words" "$err" "already used by another session"
for bad_new in 42 "a/b" "Gardens & Apps" k2 Main primary "" "$(printf 'x%.0s' $(seq 1 41))"; do
    ren sidecar rename 18 "$bad_new"
    assert_eq "new name '$bad_new' refused: exit 2" "$rc" "2"
    assert_contains "new name '$bad_new': says why" "$err" "bad_name: "
    assert_eq "new name '$bad_new': nothing sent" "$(sent)" "0"
done
ren sidecar rename 18 ""
assert_contains "no new name: says so" "$err" "give it a name"
for who in k2 primary; do
    ren sidecar rename "$who" Studio
    assert_eq "Primary ($who) is not renamed: exit 2" "$rc" "2"
    assert_eq "Primary ($who): nothing sent" "$(sent)" "0"
done
for who in nobody hb:daily; do
    ren sidecar rename "$who" Studio
    assert_eq "no such chat ($who): exit 4" "$rc" "4"
    assert_eq "no such chat ($who): nothing sent" "$(sent)" "0"
done

# ── 3. real headless daemon ──────────────────────────────────────────
echo "== real daemon: new / list / stop / access =="
DAEMON_BIN=""
for root in "${CARGO_TARGET_DIR:-}" "$PROJECT_ROOT/target"; do
    [ -n "$root" ] || continue
    for cand in "$root/debug/k2-daemon" "$root/release/k2-daemon"; do
        if [ -x "$cand" ]; then DAEMON_BIN="$cand"; break 2; fi
    done
done
[ -n "$DAEMON_BIN" ] || { echo "FAIL: k2-daemon not built (cargo build -p k2-daemon)" >&2; exit 1; }

SB="$WORK/sb"
# Own TMPDIR / XDG_RUNTIME_DIR: the daemon's private runtime dir (rendered
# frpc.toml) must never be the real one (2026-10-14 incident).
mkdir -p "$SB/$BRAND_HOME" "$SB/shim" "$SB/tmp" "$SB/run"
printf '#!/bin/sh\nprintf "%%s\\n" "$@" > "%s/claude.argv"\necho $$ >> "%s/claude.pids"\nexec /bin/cat\n' "$SB" "$SB" > "$SB/shim/claude"
chmod +x "$SB/shim/claude"
TMPDIR="$SB/tmp" XDG_RUNTIME_DIR="$SB/run" K2_RUNTIME_DIR= \
    HOME="$SB" K2_TEST_AGENT_SHIM_DIR="$SB/shim" K2SO_WATCHDOG_DISABLED=1 \
    K2_HEARTBEAT_NO_SELF_HEAL=1 K2_SUBSCRIPTION_PROBE=deny \
    "$DAEMON_BIN" >"$SB/daemon.log" 2>&1 &
DAEMON_PID=$!
disown "$DAEMON_PID" 2>/dev/null || true
for _ in $(seq 1 200); do
    [ -s "$SB/$BRAND_HOME/daemon.port" ] && [ -s "$SB/$BRAND_HOME/daemon.token" ] && break
    sleep 0.1
done
[ -s "$SB/$BRAND_HOME/daemon.port" ] || { echo "FAIL: daemon never wrote daemon.port" >&2; tail -30 "$SB/daemon.log" >&2; exit 1; }
DPORT="$(cat "$SB/$BRAND_HOME/daemon.port")"
DTOKEN="$(cat "$SB/$BRAND_HOME/daemon.token")"
phase=""
for _ in $(seq 1 300); do
    phase="$(curl -s "http://127.0.0.1:$DPORT/boot-status" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("phase",""))' 2>/dev/null || true)"
    [ "$phase" = "ready" ] && break
    sleep 0.1
done
[ "$phase" = "ready" ] || { echo "FAIL: daemon never reached ready" >&2; exit 1; }

WSP="$SB/sidews"
resp="$(curl -s -X POST "http://127.0.0.1:$DPORT/cli/workspace/create?token=$DTOKEN&path=$(python3 -c 'import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1], safe=""))' "$WSP")" --data-raw '')"
assert_contains "workspace registered" "$resp" "sidews"
assert_absent "workspace create did not refuse" "$resp" '"error"'

real() {
    env HOME="$SB" K2_HOST=127.0.0.1 K2_PORT="$DPORT" K2_HOOK_TOKEN="$DTOKEN" \
        K2_PROJECT_PATH="$WSP" "$K2_CLI" "$@"
}
MARKER="CLI-BRIEF-MARKER-$$-$RANDOM"
set +e
addr="$(printf '# brief\n%s\n' "$MARKER" | real sidecar new Gardens --harness claude --brief - 2>"$SB/new.err")"; rc=$?
set -e
assert_eq "real new exit 0" "$rc" "0"
assert_eq "real new prints the address" "$addr" "sidews/gardens"
[ "$rc" = "0" ] || cat "$SB/new.err" >&2
for _ in $(seq 1 100); do [ -s "$SB/claude.argv" ] && break; sleep 0.05; done
assert_contains "harness got the pointer" "$(cat "$SB/claude.argv" 2>/dev/null)" "Your brief is .k2/sidecars/gardens/BRIEF.md"
assert_absent "harness argv never holds the brief" "$(cat "$SB/claude.argv" 2>/dev/null)" "$MARKER"
mode="$(stat -c %a "$WSP/.k2/sidecars/gardens/BRIEF.md" 2>/dev/null || stat -f %Lp "$WSP/.k2/sidecars/gardens/BRIEF.md")"
assert_eq "BRIEF.md is 0600" "$mode" "600"
assert_contains "BRIEF.md content" "$(cat "$WSP/.k2/sidecars/gardens/BRIEF.md")" "$MARKER"

lst="$(real sidecar list)"
assert_contains "list table header" "$lst" "ADDRESS"
assert_contains "list row" "$lst" "sidews/gardens"
assert_contains "list row live" "$lst" "live"
real sidecar list --json | python3 -c '
import json, sys
v = json.load(sys.stdin)
assert v["live"] == 1 and v["sidecars"][0]["address"] == "sidews/gardens", v
assert v["sidecars"][0]["createdBy"] == "owner", v
' && ok "list --json live row" || bad "list --json live row"

# Renamed while it runs: the same process, conversation and Thread.
facts() { real sidecar list --json | python3 -c 'import json, sys; r = json.load(sys.stdin)["sidecars"][0]; print(r["address"], r["conversationId"], r["sessionId"], r["state"])'; }
thread_has() { real thread "$1" --json | python3 -c 'import json, sys; print(sum(1 for i in json.load(sys.stdin)["items"] if i["doc"].get("body") == sys.argv[1]))' "$2"; }
# The programs that run now (K2 also starts the tool for a moment to ask it things).
running() { local p; while read -r p; do kill -0 "$p" 2>/dev/null && echo "$p"; done < "$SB/claude.pids" || true; }
was="$(facts)"; pids="$(running)"
[ -n "$pids" ] && ok "the chat's program runs" || bad "the chat's program doesn't run ($(tr '\n' ' ' < "$SB/claude.pids"))"
real thread sidews/gardens "before the rename" >/dev/null 2>&1 || true
assert_eq "real rename" "$(real sidecar rename gardens Studio)" "renamed sidews/gardens to sidews/studio (shown as Studio). Its old addresses still reach it."
assert_eq "renamed: the same conversation and session, live" "$(facts)" "sidews/studio ${was#* }"
assert_eq "renamed: the same program runs, and no other" "$(running)" "$pids"
for to in gardens 1 studio Studio; do
    real thread "sidews/$to" "to $to" >/dev/null 2>&1 || true
    assert_eq "a post to sidews/$to is there once" "$(thread_has sidews/studio "to $to")" "1"
done
assert_eq "the Thread's history came along" "$(thread_has sidews/studio "before the rename")" "1"
titles="$(curl -s "http://127.0.0.1:$DPORT/cli/workspace/tab-titles?token=$DTOKEN&project=$(python3 -c 'import urllib.parse,sys; print(urllib.parse.quote(sys.argv[1], safe=""))' "$WSP")")"
assert_contains "the tab's title followed" "$titles" '"title":"Studio"'
set +e
real sidecar new Gardens --harness claude >/dev/null 2>"$SB/old.err"; rc=$?
set -e
assert_eq "its old name is not free: exit 1" "$rc" "1"
assert_contains "its old name is reserved" "$(cat "$SB/old.err")" "name_reserved"
assert_contains "renamed back" "$(real sessions rename sidews/studio Gardens)" "renamed sidews/studio to sidews/gardens"

set +e
real sidecar new Gardens --harness claude >/dev/null 2>"$SB/dup.err"; rc=$?
set -e
assert_eq "same name while live exit 1" "$rc" "1"
assert_contains "same name while live code" "$(cat "$SB/dup.err")" "sidecar_live"

set +e
real sidecar archive gardens >/dev/null 2>"$SB/live.err"; rc=$?
set -e
assert_eq "archive a live sidecar exit 1" "$rc" "1"
assert_contains "archive a live sidecar code" "$(cat "$SB/live.err")" "sidecar_live"
assert_eq "stop" "$(real sidecar stop gardens)" "stopped sidews/gardens"
assert_eq "stop again" "$(real sidecar stop gardens)" "sidews/gardens was already asleep"
assert_contains "archive" "$(real sidecar archive gardens)" "archived sidews/gardens"
assert_contains "archived: off the list" "$(real sidecar list --json)" '"sidecars":[]'
set +e
real sidecar archive gardens >/dev/null 2>"$SB/again.err"; rc=$?
set -e
assert_eq "archive again exit 4" "$rc" "4"
assert_contains "all-stopped with none" "$(real sidecar archive --all-stopped)" "archived 0 stopped sidecars"
# Back again: the name stays with its conversation.
real sidecar new Gardens --harness claude >/dev/null 2>"$SB/back.err" || { cat "$SB/back.err"; exit 1; }
assert_contains "new on an archived name resumes" "$(cat "$SB/back.err")" "resumed sidews/gardens"
assert_eq "stop the resumed one" "$(real sidecar stop gardens)" "stopped sidews/gardens"
assert_contains "all-stopped" "$(real sidecar archive --all-stopped)" "archived 1 stopped sidecar: sidews/gardens"
real sidecar new Gardens --harness claude >/dev/null 2>"$SB/back.err" || { cat "$SB/back.err"; exit 1; }
assert_eq "stop it for the checks below" "$(real sidecar stop gardens)" "stopped sidews/gardens"
assert_eq "still asleep" "$(real sidecar stop gardens)" "sidews/gardens was already asleep"
set +e
real sidecar stop nobody >/dev/null 2>"$SB/nob.err"; rc=$?
set -e
assert_eq "stop unknown exit 4" "$rc" "4"

assert_contains "access status off" "$(real sidecar access status)" "Let this agent manage its sidecars: off"
assert_contains "access on" "$(real sidecar access on)" "Let this agent manage its sidecars: on"
assert_contains "access status on" "$(real sidecar access status)" "Let this agent manage its sidecars: on"

assert_absent "brief text never in the daemon log" "$(cat "$SB/daemon.log")" "$MARKER"
assert_contains "audit has sidecar-new" "$(cat "$SB/$BRAND_HOME/auth-audit.jsonl")" '"event":"sidecar-new"'
assert_absent "audit never holds the brief" "$(cat "$SB/$BRAND_HOME/auth-audit.jsonl")" "$MARKER"

echo ""
echo "Results: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
