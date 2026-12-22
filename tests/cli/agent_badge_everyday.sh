#!/usr/bin/env bash
# In an agent's session the everyday k2 commands show the agent's badge:
# they send the session's passport, so what they do is recorded as that
# agent's, and never the owner token first (_cli_verb_shows_badge). It is a
# badge, not a wall: what K2 refuses or doesn't find for the badge is asked
# once more with the owner token (_cli_badge_refused).
#
#   1. Every everyday verb: each request carries the passport, the owner
#      token is never sent, and stdout and the exit are what the owner
#      token's run gets.
#   2. The badge refused (a passport K2 doesn't know, a job's, a remote
#      shell's, another workspace's folder; a 404 for a workspace the agent
#      isn't connected to): every verb ends as the owner token's run,
#      same stdout, same exit, and nothing about a refusal on stderr.
#   3. What is never sent twice: a write K2 answered with a 500, a 400 or a
#      409, and a write that got no answer. There is at most one second
#      request, whatever the answer, and none when the passport is the owner
#      token itself or the daemon isn't at a loopback address.
#   4. Each kind of session with no badge sends the owner token: an old session
#      (the marker, no passport), a person's shell, a job on another
#      computer (no files at all). And those with one of another shape: a
#      session kept from before a switch of the app (the old variables'
#      names only), a sidecar, a heartbeat, a scheduled job (a passport and
#      no session socket).
#   5. The verbs that stay a person's, or that never go on to the owner
#      token, are unchanged: push e2e off, zen garden lock, a virtual
#      desktop's terminal (NO_OWNER_FALLBACK).
#
# The k5 program (K5_CLI_UNDER_TEST) already sends the passport on every
# verb and never the owner token beside it, refused or not: sections 2 and
# the owner half of 3 and 5 check that for it.
#
# Offline: a stub daemon on loopback, a temp HOME, a clean environment.
# Run with: bash tests/cli/agent_badge_everyday.sh
# cli-parity-timeout: 900
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; cli_publish_port; K2_CLI="$CLI_UNDER_TEST"
PY="$(command -v python3)" || { echo "FAIL: python3 is required for the stub daemon" >&2; exit 1; }
BINARY=0
[ "${K5_CLI_UNDER_TEST:-$CLI_BASH_SOURCE}" = "$CLI_BASH_SOURCE" ] || BINARY=1

pass=0
fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(cd "$(mktemp -d /tmp/k2badge-XXXXXX)" && pwd -P)"
STUB=""
cleanup() {
    if [ -n "$STUB" ]; then kill "$STUB" 2>/dev/null || true; wait "$STUB" 2>/dev/null || true; fi
    rm -rf "$WORK"
}
trap cleanup EXIT

OWNER="owner-tok-badge-5150"
PASSPORT="sessB.passport6160"
LOG="$WORK/log"
MODE="$WORK/mode"

# Modes: what the stub answers a request that carries the passport (the
# owner token always gets the route's answer). ok: the route's answer.
# none403, none404: that status to everyone. refuse: 403, the unknown passport's. other: 403 own_workspace_only with a
# permission card. nf: a GET 404, a write 403. person: a write 403, a read
# its answer. 500, 400, 409, close: a
# write gets that; a read its answer.
cat >"$WORK/stub.py" <<'PY'
import json, os, socketserver, threading
from http.server import BaseHTTPRequestHandler, HTTPServer
LOG, MODE, PASSPORT = os.environ["LOG_FILE"], os.environ["MODE_FILE"], os.environ["PASSPORT"]
LOCK = threading.Lock()
ANSWERS = {
    "/boot-status": {"view": "full", "phase": "ready", "features": [], "api": {"enabled": False}},
    "/cli/agent/conf": {"ok": True, "id": "p1", "name": "ws", "path": "/srv/ws", "handle": "ws", "mode": "custom", "enabled": True,
                        "connections": [], "projects": [], "live": {"active": False}},
    "/cli/agent/list": {"ok": True, "agents": []},
    "/cli/agent-templates": {"ok": True, "templates": []},
    "/cli/agent-templates/show": {"ok": True, "template": {"id": "coder", "name": "Coder"}},
    "/cli/agents/hire-root": {"ok": True, "root": "/srv"},
    "/cli/done": {"ok": True, "event": "task.done"},
    "/cli/feed": {"entries": []},
    "/cli/focus-groups/list": [{"id": "g1", "name": "Ops"}],
    "/cli/project-group/show": {"ok": True, "id": "pg1", "name": "Site", "members": [{"id": "p2"}]},
    "/cli/glossary/get": {"term": "pod", "definition": "a word"},
    "/cli/glossary/list": [{"term": "pod", "summary": "a word"}],
    "/cli/hooks/status": {"port": 1, "events": [], "injections": {}, "clis": {}},
    "/cli/presets/list": [{"id": "1", "label": "Claude", "command": "claude", "enabled": 1}],
    "/cli/push/devices": {"ok": True, "devices": []},
    "/cli/push/e2e": {"ok": True, "mode": "off", "modes": ["off"], "relaySealed": False},
    "/cli/push/log": {"ok": True, "cap": 1, "eventsCap": 1, "attempts": [], "events": []},
    "/cli/reviews": [],
    "/cli/settings": {"defaultModel": "m1", "forceModelOnResume": False, "designModeEnabled": True, "mobileTab": "auto", "mobileTabShown": False,
                      "holdMessagesAtPrompt": False, "apiGuestPolicy": "be kind", "apiSkipPermissions": False, "hostSessionCellCap": 4},
    "/cli/settings/get": {"apiEnabled": False, "federationEnabled": False},
    "/cli/whats_new": {"has_new": False, "content": "", "current_version": "9.9.9"},
    "/cli/whoami": {"workspace": "ws", "role": "canonical", "address": "ws", "primary": "ws", "session": "s1", "path": "/srv/ws"},
    "/cli/wiki/index": {"notes": [], "noteCount": 0},
    "/cli/wiki/location": {"ok": True, "location": "/srv/ws/.k2/wiki"},
    "/cli/wiki/note": {"id": "a", "title": "A", "body": "text"},
    "/cli/wiki/serve/status": {"enabled": False},
    "/cli/workspace/agent-display-name": {"display_name": "Ada"},
    "/cli/workspace/resolve": {"path": "/srv/ws"},
    "/cli/workspace/resume-chat-args": {"command": "claude", "args": []},
}
PERMISSION = {"command": "k2 permission request x.y --why \"...\"", "requestable": True}

class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.0"
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode("utf-8", "replace") if n else ""
        path = self.path.split("?")[0]
        auth = self.headers.get("Authorization") or "-"
        raw = self.requestline + "\n" + str(self.headers) + "\n" + body
        with LOCK, open(LOG, "a") as f:
            f.write(json.dumps({"m": self.command, "p": path, "a": auth, "raw": raw, "body": body, "url": self.path}) + "\n")
        mode, get = open(MODE).read().strip(), self.command == "GET"
        code, out = 200, ANSWERS.get(path, {"ok": True})
        if mode in ("none403", "none404") and path != "/boot-status":
            code, out = int(mode[4:]), {"error": {"code": "refused", "hint": "REFUSED-ALL"}}
        elif auth == "Bearer " + PASSPORT and path != "/boot-status":
            if mode == "refuse":
                code, out = 403, {"error": "Invalid or missing auth token"}
            elif mode == "other" or (mode in ("nf", "person") and not get):
                code, out = 403, {"error": {"code": "own_workspace_only", "hint": "REFUSED-HINT"}, "permission": PERMISSION}
            elif mode == "nf":
                code, out = 404, {"ok": False, "error": {"code": "not_found", "hint": "REFUSED-HINT"}}
            elif mode == "close" and not get:
                self.close_connection = True
                self.connection.close()
                return
            elif mode == "taken" and not get:
                code, out = 409, {"error": {"code": "name_taken", "hint": "REFUSED-HINT"}}
            elif mode in ("500", "400", "409") and not get:
                code, out = int(mode), {"error": "STOPPED-%s" % mode}
        data = json.dumps(out).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    do_GET = do_POST = _any
    def handle_one_request(self):
        try:
            super().handle_one_request()
        except (OSError, ValueError):
            self.close_connection = True
    def log_message(self, *_a):
        pass

class T(socketserver.ThreadingMixIn, HTTPServer):
    daemon_threads = True
    def handle_error(self, *_a):
        pass

s = T(("127.0.0.1", 0), H)
open(os.environ["PORT_FILE"] + ".tmp", "w").write(str(s.server_port))
os.rename(os.environ["PORT_FILE"] + ".tmp", os.environ["PORT_FILE"])
s.serve_forever()
PY

: >"$LOG"; echo ok >"$MODE"
LOG_FILE="$LOG" MODE_FILE="$MODE" PASSPORT="$PASSPORT" PORT_FILE="$WORK/port" "$PY" -I "$WORK/stub.py" &
STUB=$!
for _ in $(seq 1 100); do [ -s "$WORK/port" ] && break; sleep 0.05; done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon did not start" >&2; exit 1; }
PORT="$(cat "$WORK/port")"

HOMEDIR="$WORK/home"
EMPTY="$WORK/empty"
WS="$WORK/ws"
mkdir -p "$HOMEDIR/$BRAND_HOME" "$EMPTY" "$WS/.k2" "$WORK/tmp"
printf '%s\n' "$OWNER" >"$HOMEDIR/$BRAND_HOME/heartbeat.token"
printf '%s\n' "$OWNER" >"$HOMEDIR/$BRAND_HOME/daemon.token"
printf '# notes\n' >"$WS/CLAUDE.md"

OUT=""; ERR=""; RC=0
# run <home> <words> [env...]: one command in a clean environment.
run() {
    local home="$1" words="$2"
    shift 2
    : >"$LOG"
    RC=0
    # shellcheck disable=SC2086
    (cd "$WS" && env -i PATH="$PATH" HOME="$home" TMPDIR="$WORK/tmp" K2_PORT="$PORT" K2_PROJECT_PATH="$WS" "$@" \
        "$K2_CLI" $words >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
    OUT="$(cat "$WORK/out")"; ERR="$(cat "$WORK/err")"
}
# creds: each request's credential in order: B the badge, O the owner, - none, ? other.
creds() {
    "$PY" -I -c 'import json, sys
out = ""
for l in open(sys.argv[1]):
    r = json.loads(l)
    a = r["a"]
    out += "B" if a == "Bearer " + sys.argv[3] else "O" if a == "Bearer " + sys.argv[2] else "-" if a == "-" else "?"
    if sys.argv[2] in r["raw"].replace("Bearer " + sys.argv[2], ""):
        out += "!"
print(out)' "$LOG" "$OWNER" "$PASSPORT"
}

SESSION=(K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN="$PASSPORT" K2_AGENT_NAME=ada)

# The everyday verbs, with words that make them ask K2 something.
EVERYDAY=(
    "whoami" "whoami --json" "done" "done --blocked stuck" "activity" "glossary" "glossary pod" "reviews"
    "whats-new" "whats-new --all" "review approve bo agent/bo/t1" "review reject bo" "review feedback bo -m fix"
    "preset list" "preset show claude" "api status" "fed status" "hooks status" "git-tools" "git-tools status --json" "git-tools recheck"
    "push devices" "push e2e" "push log" "onboarding scan" "onboarding adopt CLAUDE.md" "onboarding defer" "onboarding start-fresh"
    "wiki status" "wiki index" "wiki note a" "wiki location"
    "agent conf ws" "agent get ws mode" "agent set ws --mode manager" "agent complete --agent ada --file t.md"
    "agent template list" "agent template show coder"
    "workspace agent-name ws" "workspace resume-chat-args ws"
    "workspace design-tab get ws" "workspace design-tab set ws off" "workspace mobile-tab get ws" "workspace mobile-tab set ws on"
    "workspace default-model get ws" "workspace default-model set ws m2"
    "workspace force-model-on-resume get ws" "workspace force-model-on-resume set ws on"
    "workspace api-guest-policy get ws" "workspace api-skip-permissions get ws" "workspace hold-messages get ws"
    "workspace host-session-cell-cap get ws"
    "zen validate" "zen doctor" "zen path" "zen links" "zen news" "zen sync" "zen inspect /tmp" "zen reload"
    "zen proposals" "zen proposals show p1" "zen theme list" "zen garden list"
    # A flag may stand anywhere.
    "push e2e --json" "wiki location --json" "zen sync --json" "zen news --json" "zen links --json g1" "zen validate --json --garden g1"
)
# What asks as the owner, with its flags in other places: a person's
# step, a shorter answer, or a refusal that leaves something behind (a card
# on a person's Thread, a line in the audit log).
AS_THE_OWNER=(
    "push e2e off" "push e2e --json off" "push e2e off --json" "agent hire-root" "agent hire-root --json"
    "zen sync g1 preview" "zen sync --json g1 preview" "zen sync --page --json g1 preview" "zen sync g1 --json preview --theme"
    "zen theme new dusk" "zen theme --json new" "zen theme new --json dusk" "zen garden new G" "zen garden new --json G"
    "zen widget errors w1" "zen widget errors --json w1" "zen history --json --garden g1"
)

echo "== 1. the everyday verbs show the badge (${#EVERYDAY[@]} forms)"
echo ok >"$MODE"
OWN_OUT=(); OWN_RC=(); OWN_REQS=()
shown=0
for i in "${!EVERYDAY[@]}"; do
    w="${EVERYDAY[$i]}"
    run "$HOMEDIR" "$w" K2_AGENT_NAME=ada
    o="$(creds)"
    OWN_OUT[i]="$OUT"; OWN_RC[i]="$RC"; OWN_REQS[i]="${#o}"
    case "$o" in ""|*[!O-]*) bad "$w as the owner: sent '$o' (exit $RC: $(head -c 200 "$WORK/err"))"; continue ;; esac
    run "$HOMEDIR" "$w" "${SESSION[@]}"
    c="$(creds)"
    if [ -n "$c" ] && [ -z "${c//B/}" ] && [ "$OUT" = "${OWN_OUT[i]}" ] && [ "$RC" = "${OWN_RC[i]}" ]; then
        shown=$((shown + 1))
    else
        bad "$w: sent '$c' (want only B), exit $RC (the owner's ${OWN_RC[i]}), stderr: $(head -c 200 "$WORK/err")"
    fi
done
[ "$shown" = "${#EVERYDAY[@]}" ] && ok "$shown forms: the passport on every request, the owner token on none, the same answer and exit"

echo "== 2. the badge refused: nothing stops working"
for mode in refuse nf other; do
    echo "$mode" >"$MODE"
    same=0
    ran=0
    for i in "${!EVERYDAY[@]}"; do
        w="${EVERYDAY[$i]}"
        # other is nf's refusal on the reads too: one form a family is enough.
        case "$mode $w" in
            "other activity"|"other preset list"|"other api status"|"other push log"|"other git-tools"|"other wiki index"|"other agent conf ws"|"other zen doctor") ;;
            other*) continue ;;
        esac
        ran=$((ran + 1))
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        c="$(creds)"
        if [ "$BINARY" = 1 ]; then
            case "$c" in ""|*[!B]*) bad "$mode: $w: the program sent '$c', want only the passport" ;; *) same=$((same + 1)) ;; esac
            continue
        fi
        case "$ERR" in
            *REFUSED-HINT*|*"Ask with"*|*"Invalid or missing"*|*"isn't valid on this daemon"*)
                bad "$mode: $w: a refusal shows on stderr: $(head -c 300 "$WORK/err")"; continue ;;
        esac
        # A verb that tries once and drops the error still ends the same way.
        if [ "$OUT" = "${OWN_OUT[i]}" ] && [ "$RC" = "${OWN_RC[i]}" ] && [[ "$c" == B* ]] && [[ "$c" != *'!'* ]]; then
            same=$((same + 1))
        else
            bad "$mode: $w: sent '$c', exit $RC (want ${OWN_RC[i]}), stdout $(printf %q "${OUT:0:160}") want $(printf %q "${OWN_OUT[i]:0:160}")"
        fi
    done
    [ "$ran" -ge 8 ] || bad "$mode: only $ran forms ran"
    [ "$same" != "$ran" ] || ok "$mode: $same forms end as they did with the owner token"
done
if [ "$BINARY" = 0 ]; then
    # The second request is the first, with the other credential.
    for w in "done --blocked a&b#c" "workspace default-model set ws m2" "agent set ws --mode manager" "push log" "git-tools recheck"; do
        echo refuse >"$MODE"
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        if "$PY" -I -c 'import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if "/boot-status" not in l]
assert rows and len(rows) % 2 == 0, len(rows)
for a, b in zip(rows[::2], rows[1::2]):
    assert (a["m"], a["url"], a["body"]) == (b["m"], b["url"], b["body"]), (a, b)
    assert a["a"] != b["a"], a' "$LOG" 2>"$WORK/why"; then
            ok "$w: the same request once more, nothing else"
        else
            bad "$w: $(tail -n 1 "$WORK/why")"
        fi
    done
    echo taken >"$MODE"
    run "$HOMEDIR" "agent set ws --name Bo" "${SESSION[@]}"
    c="$(creds)"
    [ "$c" = BBO ] && ok "a name only an agent may not take: set as before" || bad "agent set --name, the name taken: sent '$c' (exit $RC: $OUT $ERR)"
fi

echo "== 3. a write that ran, or may have, is never sent again"
for mode in 500 400 409 close; do
    echo "$mode" >"$MODE"
    for w in "done" "workspace default-model set ws m2" "agent set ws --mode manager" "review reject bo" "git-tools recheck"; do
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        writes="$("$PY" -I -c 'import json, sys
print(sum(1 for l in open(sys.argv[1]) if json.loads(l)["m"] == "POST"))' "$LOG")"
        c="$(creds)"
        if [ "$writes" = 1 ] && [ -z "${c//B/}" ]; then ok "$mode: $w: sent once, with the badge"; else
            bad "$mode: $w: $writes write(s), credentials '$c'"
        fi
    done
done

echo "== 3b. one second request at most, and only to this computer"
# The Python senders (preset list, agent set) and the curl ones.
ONCE=("preset list" "agent set ws --mode manager" "activity" "done" "push devices" "git-tools" "zen theme list" "workspace default-model set ws m2")
for mode in none403 none404; do
    echo "$mode" >"$MODE"
    for w in "${ONCE[@]}"; do
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        # No request of it goes out more than twice: once with each credential.
        if why="$("$PY" -I -c 'import json, sys, collections
n = collections.Counter((r["a"], r["m"], r["url"], r["body"]) for r in map(json.loads, open(sys.argv[1])) if r["p"] != "/boot-status")
assert n, "nothing sent"
over = [(k[1:], c) for k, c in n.items() if c > 1]
assert not over, "sent again: %s" % over[:2]' "$LOG" 2>&1)"; then ok "$mode: $w: $(creds)"; else bad "$mode: $w: $(tail -n 1 <<<"$why")"; fi
        # The passport is the owner token (a session of an old kind).
        run "$HOMEDIR" "$w" K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN="$OWNER" K2_AGENT_NAME=ada
        if why="$("$PY" -I -c 'import json, sys, collections
n = collections.Counter((r["m"], r["url"], r["body"]) for r in map(json.loads, open(sys.argv[1])) if r["p"] != "/boot-status")
assert n, "nothing sent"
assert max(n.values()) == 1, "the same request %d times" % max(n.values())' "$LOG" 2>&1)"; then ok "$mode: $w: the passport is the owner token: sent once"; else
            bad "$mode: $w: the passport is the owner token: $(tail -n 1 <<<"$why")"
        fi
    done
done
# 0.0.0.0 reaches the stub and is not written as this computer's address.
for mode in refuse nf; do
    echo "$mode" >"$MODE"
    for w in "${ONCE[@]}" "glossary missing" "review feedback bo -m fix"; do
        run "$HOMEDIR" "$w" "${SESSION[@]}" K2_HOST=0.0.0.0 K2_PLAIN_HTTP_OK=1
        c="$(creds)"
        if [ -n "$c" ] && [ -z "${c//B/}" ] && ! grep -qF "$OWNER" "$LOG"; then ok "$mode: another server: $w: the passport only"; else
            bad "$mode: another server: $w: the second try stays on this computer, sent '$c'"
        fi
    done
done

# The embedded Python reads an address as the shell does.
if why="$("$PY" -I - "$CLI_BASH_SOURCE" 2>&1 <<'EOF'
import re, subprocess, sys
src = open(sys.argv[1]).read()
py = re.search(r"\ndef k5_url_is_here\(url\):\n(?:    .*\n)+", src).group(0).replace("'\"'\"'", "'")
sh = re.search(r"\n_k2_url_is_literal_loopback\(\) \{\n.*?\n\}\n", src, re.S).group(0)
ns = {}
exec(py, ns)
here = ["http://127.0.0.1:1", "http://127.0.0.2:1/x", "http://127.255.255.255", "http://localhost:1", "http://LOCALHOST:1", "http://[::1]:1/x", "http://[::1]", "https://127.0.0.1"]
away = ["http://0.0.0.0:1", "http://127.0.0.256:1", "http://127.0.0.1.example.com", "http://127.example.com", "http://localhost.example.com", "http://x.localhost:1",
        "http://localhost@example.com", "http://example.com/127.0.0.1", "http://example.com?127.0.0.1", "http://128.0.0.1", "http://127.1", "http://127.0.0.01", "http://[::2]:1", "http://", ""]
for url, want in [(u, True) for u in here] + [(u, False) for u in away]:
    shell = subprocess.run(["bash", "-c", sh + '_k2_url_is_literal_loopback "$1"', "-", url]).returncode == 0
    assert (ns["k5_url_is_here"](url), shell) == (want, want), (url, "want", want, "python", ns["k5_url_is_here"](url), "shell", shell)
EOF
)"; then ok "an address is this computer's to the Python as to the shell"; else bad "this computer's address: $(tail -n 1 <<<"$why")"; fi

echo "== 3c. the owner token from a session names the agent, for the record"
# acting: per request, its credential and whether X-K5-Acting-Passport is the
# session's passport (+), something else (!) or absent.
acting() {
    "$PY" -I -c 'import json, sys
out = ""
for l in open(sys.argv[1]):
    r = json.loads(l)
    if r["p"] == "/boot-status":
        continue
    got = [h.split(": ", 1)[1].strip() for h in r["raw"].split("\n\n")[0].splitlines() if h.lower().startswith("x-k5-acting-passport: ")]
    out += ("B" if r["a"] == "Bearer " + sys.argv[3] else "O" if r["a"] == "Bearer " + sys.argv[2] else "-") + ("" if not got else "+" if got == [sys.argv[3]] else "!")
print(out)' "$LOG" "$OWNER" "$PASSPORT"
}
# only <allowed> <acting>: at least one request, each one of the allowed.
only() { [ -n "$2" ] && [ -z "$("$PY" -I -c 'import re, sys; print(re.sub("(?:%s)" % sys.argv[1], "", sys.argv[2]))' "$1" "$2")" ]; }
if [ "$BINARY" = 0 ]; then
    for w in "${ONCE[@]}"; do
        echo refuse >"$MODE"
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        a="$(acting)"
        only 'B|O\+' "$a" && [[ "$a" == *O+* ]] && ok "$w: the second request names the agent ($a)" || bad "$w: sent '$a', want B then O+"
    done
    echo ok >"$MODE"
    for w in "agent hire-root" "api on" "zen theme new dusk" "preset set claude --command c"; do
        run "$HOMEDIR" "$w" "${SESSION[@]}"
        a="$(acting)"
        only 'B|O\+' "$a" && [[ "$a" == *O+* ]] && ok "$w: asked as the owner, names the agent ($a)" || bad "$w: sent '$a', want O+"
    done
fi
echo ok >"$MODE"
for w in activity "preset list" "agent hire-root"; do
    run "$HOMEDIR" "$w" K2_AGENT_NAME=ada
    a="$(acting)"
    only O "$a" && ok "a person's shell: $w: no such header" || bad "a person's shell: $w: sent '$a'"
    run "$HOMEDIR" "$w" "${SESSION[@]}" K2_HOST=0.0.0.0 K2_PLAIN_HTTP_OK=1
    a="$(acting)"
    case "$a" in *[+!]*|"") bad "another server: $w: sent '$a'" ;; *) ok "another server: $w: the header never goes there" ;; esac
done

echo "== 4. each kind of session"
# all <credential> <creds>: at least one request, every one with it.
all() { [ -n "$2" ] && [ -z "${2//$1/}" ]; }
# expect <label> <badge|owner|both> <home> <words> [env...]: every request
# with the badge, every one with the owner token, or the badge first and
# then the owner token.
expect() {
    local label="$1" want="$2" home="$3" words="$4" c good=0
    shift 4
    run "$home" "$words" "$@"
    c="$(creds)"
    case "$want" in
        badge) all B "$c" && good=1 ;;
        owner) all O "$c" && good=1 ;;
        both) case "$c" in B*O) [ -z "${c//[BO]/}" ] && good=1 ;; esac ;;
    esac
    if [ "$good" = 1 ]; then ok "$label: $words"; else
        bad "$label: $words: sent '$c', want $want (exit $RC: $(head -c 200 "$WORK/err"))"
    fi
}
for mode in ok refuse; do
    echo "$mode" >"$MODE"
    for w in "done" activity "preset list" "workspace design-tab set ws off" "push devices"; do
        expect "$mode: an old session, the marker and no passport" owner "$HOMEDIR" "$w" K2_HOOK_SOCK="$WORK/no-socket" K2_AGENT_NAME=ada
        [ "$RC" = 0 ] || bad "$mode: an old session: $w: exit $RC"
        expect "$mode: a person's shell" owner "$HOMEDIR" "$w" K2_AGENT_NAME=ada
        # With a passport and no session socket k2 always sent the passport.
        expect "$mode: a scheduled job, a passport and no session socket" badge "$HOMEDIR" "$w" K2_HOOK_TOKEN="$PASSPORT" K2_AGENT_NAME=ada
    done
done
# A session the badge is good or not good for: both end well.
KEPT=(K2SO_HOOK_SOCK="$WORK/no-socket" K2SO_HOOK_TOKEN="$PASSPORT" K2_SESSION_BRAND=k2 K2_AGENT_NAME=ada)
SIDECAR=("${SESSION[@]}" K2_CELL=sidecar K2_SIDECAR_NAME=bo K2_PRIMARY=ws K2_SESSION_ID=s9)
BEAT=("${SESSION[@]}" K2_CELL=heartbeat K2_HEARTBEAT=daily)
for w in "done" activity whoami "workspace design-tab set ws off"; do
    echo ok >"$MODE"
    expect "a session kept from before the app switched" badge "$HOMEDIR" "$w" "${KEPT[@]}"
    expect "a sidecar" badge "$HOMEDIR" "$w" "${SIDECAR[@]}"
    expect "a heartbeat" badge "$HOMEDIR" "$w" "${BEAT[@]}"
    echo refuse >"$MODE"
    if [ "$BINARY" = 0 ]; then
        expect "a kept session whose passport this server doesn't know" both "$HOMEDIR" "$w" "${KEPT[@]}"
        [ "$RC" = 0 ] || bad "a kept session: $w: exit $RC"
        expect "a remote shell or a job, whose passport these routes refuse" both "$HOMEDIR" "$w" "${SESSION[@]}" K2_REMOTE_SESSION=1
        [ "$RC" = 0 ] || bad "a remote shell: $w: exit $RC"
    fi
done
# A job on another computer: no session, no token files there. Nothing is
# sent.
echo ok >"$MODE"
run "$EMPTY" activity
[ -z "$(creds)" ] && [ "$RC" = 1 ] && ok "a compute job's shell, no files: activity sends nothing (exit 1)" \
    || bad "a compute job's shell: sent '$(creds)', exit $RC"
# A badge with no owner token on this computer: refused is refused.
echo refuse >"$MODE"
run "$EMPTY" "done" "${SESSION[@]}"
all B "$(creds)" && ok "no owner token here: done goes with the badge only" || bad "no owner token here: sent '$(creds)'"

echo "== 5. unchanged: a person's steps and what never asks as the owner"
echo refuse >"$MODE"
run "$HOMEDIR" "zen garden lock g1" "${SESSION[@]}"
all B "$(creds)" && ok "zen garden lock: the passport only, refused" || bad "zen garden lock: sent '$(creds)'"
run "$HOMEDIR" "zen widget errors w1 --clear" "${SESSION[@]}"
all B "$(creds)" && ok "zen widget errors --clear: the passport only, refused" || bad "zen widget errors --clear: sent '$(creds)'"
# agent set's project and focus group changes: a person's when refused.
echo person >"$MODE"
for row in "--focus-group Ops|/cli/focus-groups/assign" "--add-project Site|/cli/project-group/add-member"; do
    run "$HOMEDIR" "agent set ws ${row%%|*}" "${SESSION[@]}"
    got="$("$PY" -I -c 'import json, sys
print("".join("B" if json.loads(l)["a"] == "Bearer " + sys.argv[2] else "O" for l in open(sys.argv[1]) if json.loads(l)["p"] == sys.argv[3]))' "$LOG" "$PASSPORT" "${row#*|}")"
    [ "$got" = B ] && [ "$RC" != 0 ] && ok "agent set ${row%%|*}: the change is asked with the passport only, refused" \
        || bad "agent set ${row%%|*}: ${row#*|} sent '$got', exit $RC ($(head -c 200 "$WORK/err"))"
done
echo refuse >"$MODE"
run "$HOMEDIR" "done" "${SESSION[@]}" K2_NO_OWNER_FALLBACK=1
all B "$(creds)" && ok "a virtual desktop's terminal: the passport only" || bad "NO_OWNER_FALLBACK: sent '$(creds)'"
echo ok >"$MODE"
# (A Garden read by its name asks as the owner: refused, K2 would put a card
# in front of the person.)
for w in "${AS_THE_OWNER[@]}" "api on" "agent list" "tunnel status" "zen history --garden g1" "zen widget show w1"; do
    run "$HOMEDIR" "$w" "${SESSION[@]}"
    c="$(creds)"
    # (A verb the usage check stops sends nothing.)
    if [ "$BINARY" = 1 ]; then want=B; else want=O; fi
    case "$c" in "$want"*|"") ok "$w: as before (${c:-nothing sent})" ;; *) bad "$w: sent '$c', want $want" ;; esac
done

echo
echo "agent_badge_everyday: $pass passed, $fail failed"
[ "$fail" = 0 ]
