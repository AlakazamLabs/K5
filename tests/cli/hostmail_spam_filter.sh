#!/usr/bin/env bash
# k2 hostmail spam filter (0.47.1): the "Self-learning filter" switch —
# CLI wiring only, no daemon, no Stalwart. Static wiring + help + usage
# errors, then a local echo server checks the exact requests (GET show,
# POST {mode} for each mode) and the human output.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
K2="$PROJECT_ROOT/cli/k2"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }

[ -f "$K2" ] || fail "$K2 not found"
bash -n "$K2" || fail "bash -n cli/k2"
grep -q 'filter) cmd_hostmail_spam_filter' "$K2" || fail "cmd_hostmail_spam must route filter"
grep -A8 'verb == "spam_filter"' "$K2" | grep -q '"/cli/mail/spam-filter"' \
  || fail "spam_filter verb must use /cli/mail/spam-filter"

help="$("$K2" hostmail spam filter --help)"
for want in 'learning' 'start-over' 'before works only there' 'can send a message to Junk alone' 'never move mail' 'rule checks' '200' 'k2 mail import' 'by hand on the mail server' 'start-over --yes' 'nothing else here ever does' \
            'k2 permission request mail.spam-filter mode=<mode>'; do
  printf '%s' "$help" | grep -qF -- "$want" || fail "spam filter --help must mention '$want'"
done
"$K2" hostmail spam --help | grep -qF 'k2 hostmail spam filter [off|learning|on|before|start-over --yes]' \
  || fail "hostmail spam --help must list filter"

expect_usage() {
  set +e
  out="$("$K2" "$@" 2>&1)"
  rc=$?
  set -e
  [ "$rc" -eq 2 ] || fail "'k2 $*' must exit 2, got $rc: $out"
}
expect_usage hostmail spam filter auto
expect_usage hostmail spam filter on off
expect_usage hostmail spam filter --mode on
# A start-over restarts the mail server: said, and only with --yes.
expect_usage hostmail spam filter start-over
printf '%s' "$out" | grep -qF "mail can't be reached for some seconds" || fail "start-over must say what it costs: $out"
printf '%s' "$out" | grep -qF -- 'start-over --yes' || fail "start-over must name --yes: $out"

WORK="$(mktemp -d -t k2-hostmail-spam-filter-XXXXXX)"
SRV_PID=""
cleanup() {
  if [ -n "$SRV_PID" ]; then
    kill "$SRV_PID" 2>/dev/null || true
    wait "$SRV_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK"
  hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$WORK/srv.py" <<'PY'
import http.server, json, sys
log = open(sys.argv[1], "a")
SHOW = {"ok": True, "mode": "learning", "chosen": False, "default": "learning",
        "words": "learning: it learns from what people mark (Junk / Not junk) and never moves mail; the rule checks decide",
        "ruleChecks": "always on",
        "setByHand": ["PROB_SPAM_HIGH"], "unfinished": True,
        "counts": {"personHam": 103, "personSpam": 41, "earlierHam": 7, "earlierSpam": 2, "autoHam": 0, "autoSpam": 579,
                   "importedHam": 0, "importedSpam": 12},
        "floor": 200, "maxRatio": 3, "onAllowed": False,
        "onWhy": "the self-learning filter has 103 mail marked Not junk and 41 marked Junk by people; it needs 200 of each before it may move mail"}
class H(http.server.BaseHTTPRequestHandler):
    def _reply(self, body, reply):
        log.write("%s %s %s\n" % (self.command, self.path.split("?")[0], body))
        log.flush()
        out = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)
    def do_GET(self):
        self._reply("-", SHOW)
    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode()
        mode = json.loads(body).get("mode")
        self._reply(body, {"ok": True, "mode": "on" if mode == "start-over" else mode, "changed": True,
                           "hint": "set to %s (test)" % mode})
    def log_message(self, *a):
        pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
print(s.server_address[1], flush=True)
s.serve_forever()
PY
: >"$WORK/port"
: >"$WORK/requests"
python3 "$WORK/srv.py" "$WORK/requests" >"$WORK/port" &
SRV_PID=$!
for _ in $(seq 1 50); do [ -s "$WORK/port" ] && break; sleep 0.1; done
[ -s "$WORK/port" ] || fail "echo server never reported its port"
PORT="$(cat "$WORK/port")"

k2() {
  env -i PATH="$PATH" HOME="$K2_TEST_HOME" K2_PORT="$PORT" K2_HOOK_TOKEN=test-token \
    "$K2" "$@"
}

show="$(k2 hostmail spam filter)"
printf '%s' "$show" | grep -q '^self-learning filter: learning (nobody chose a mode)' || fail "show output: $show"
printf '%s' "$show" | grep -qF 'marked by people: 103 Not junk, 41 Junk' || fail "show counts: $show"
printf '%s' "$show" | grep -qF 'not counted: 9 from before it learned from marks only, 579 learned at delivery, 12 brought in or trained by command' || fail "show not-counted: $show"
printf '%s' "$show" | grep -qF 'set by hand on the mail server, left alone: PROB_SPAM_HIGH' || fail "show by hand: $show"
printf '%s' "$show" | grep -qF 'still being put on the mail server' || fail "show unfinished: $show"
printf '%s' "$show" | grep -qF 'on: not yet. ' || fail "show on: $show"
printf '%s' "$show" | grep -qF 'rule checks (DKIM, SPF, DMARC, lists, links) always run' || fail "show rule checks: $show"
k2 hostmail spam filter --json | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d["mode"]=="learning", d'
for m in learning on off before start-over; do
  out="$(k2 hostmail spam filter "$m" $([ "$m" = start-over ] && echo --yes))"
  printf '%s' "$out" | grep -qF "set to $m (test)" || fail "$m output: $out"
done

cat >"$WORK/check.py" <<'PY'
import json, sys
rows = [l.split(" ", 2) for l in open(sys.argv[1]).read().splitlines()]
want = [("GET", "/cli/mail/spam-filter", None), ("GET", "/cli/mail/spam-filter", None)] + [
    ("POST", "/cli/mail/spam-filter", {"mode": m}) for m in ["learning", "on", "off", "before"]] + [
    ("POST", "/cli/mail/spam-filter", {"mode": "start-over", "yes": True})]
if len(rows) != len(want):
    sys.exit("FAIL: expected %d requests, got %r" % (len(want), rows))
for (m, p, b), (wm, wp, wb) in zip(rows, want):
    if (m, p) != (wm, wp):
        sys.exit("FAIL: expected %s %s, got %s %s" % (wm, wp, m, p))
    if wb is not None and json.loads(b) != wb:
        sys.exit("FAIL: %s %s body must be %r, got %s" % (m, p, wb, b))
PY
python3 "$WORK/check.py" "$WORK/requests"

echo "OK: hostmail spam filter CLI wiring"
