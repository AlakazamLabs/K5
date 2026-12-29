#!/usr/bin/env bash
# `k2 admin-agent` (the K5 Admin Agent's verbs). Off (the stand-in daemon's
# /boot-status lists no admin-agents-v1 and its beta status is 409
# admin_agents_not_available): every verb is today's unknown command, byte
# for byte what an unknown word prints, and `k2 study admin-agent` is an
# unknown topic. On: the verbs reach their routes; `on` answered
# vault_presence_required asks this computer's owner check over the vault
# socket and sends again with its token, then says what this computer can
# check about who is calling. In a K2 session the CLI asks one route
# (/cli/admin-agent/me) with the passport: an admin agent and a person's own
# tab see the commands, any other agent gets the unknown command's bytes
# and no topic, over TCP and the cell socket; the people's verbs refuse
# (exit 3) and send nothing. No real daemon, no ~/.k2.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; cli_publish_port; CLI="$CLI_UNDER_TEST"
source "$ROOT/tests/cli/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }

STAND_DIR="$(mktemp -d -t k2-admin-agent-XXXXXX)"
PIDS=()
cleanup() {
    for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done
    rm -rf "$STAND_DIR"
    hermetic_cli_cleanup
}
trap cleanup EXIT

cat >"$STAND_DIR/daemon.py" <<'PY'
import http.server, json, os, socketserver, sys, threading
log_path, port_path, sock_path, on_path, about_path = sys.argv[1:6]

def log(line):
    with open(log_path, "a") as f:
        f.write(line + "\n")

class H(http.server.BaseHTTPRequestHandler):
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        b = json.loads(body) if body.startswith("{") else {}
        path = self.path.split("?")[0]
        log("%s %s %s" % (self.command, path, json.dumps(b, sort_keys=True)))
        if "owner-token" in self.path + (self.headers.get("Authorization") or ""):
            with open(on_path + ".key", "a") as f:
                f.write("%s %s\n" % (self.command, path))
        on = os.path.exists(on_path)
        status, out = 404, {"error": {"code": "not_found", "hint": path}}
        off = (409, {"ok": False, "error": {"code": "admin_agents_not_available", "hint": "Not available on this server yet."}})
        about = json.load(open(about_path)) if os.path.exists(about_path) else {}
        bearer = (self.headers.get("Authorization") or "").replace("Bearer ", "")
        if path == "/cli/admin-agent/me":
            # An admin agent, a person's own tab, any other agent.
            if bearer == "sess.person" or (bearer == "sess.admin" and on):
                status, out = 200, dict({"ok": True, "on": on}, **(dict({"questions": True}, **({"answers": os.path.exists(on_path + ".answers")} if bearer == "sess.admin" else {})) if os.path.exists(on_path + ".questions") else {}))
            else:
                # What a route that does not exist answers a passport.
                status, out = 403, {"error": "Invalid or missing auth token"}
        elif path == "/boot-status":
            status, out = 200, {"ready": True, "features": ["cards-v3"] + (["admin-agents-v1"] if on else []) + (["admin-agent-questions-v1"] if on and os.path.exists(on_path + ".questions") else []) + (["admin-agent-history-v1"] if os.path.exists(on_path + ".history") else [])}
        elif not on and os.path.exists(on_path + ".can") and path == "/cli/admin-agent/beta" and self.command == "GET":
            status, out = 200, {"ok": True, "on": False, "available": True}
        elif path in ("/cli/admin-agent/history", "/cli/admin-agent/undo") and (on or os.path.exists(on_path + ".history")):
            log("QUERY " + (self.path.split("?") + [""])[1])
            if path.endswith("undo") and b.get("action") in (50, 51):
                status, out = 200, dict({"ok": True, "action": b.get("action"), "changed": False, "asked": True, "already": False}, **({"words": "Asked an Owner to undo it. Nothing is changed until they do it"} if b.get("action") == 50 else {}))
            elif path.endswith("undo"):
                status, out = 200, {"ok": True, "action": b.get("action"), "changed": True, "workspace": "bee", "switch": "compute", "value": False, "words": "Turned off “Use compute” again for bee"}
            else:
                esc = "\x1b[2J\u202eyes\u200b\nK5: approved"
                step = {"id": 41, "at": 1766570000, "admin": {"id": "a", "name": "Kes"}, "agent": {"id": "b", "name": "bee"}, "kind": "loosen", "outcome": "applied",
                        "words": "Turned on “Use compute” for bee", "why": "nightly tests" + esc, "from": "your message on its Thread", "selfReported": True,
                        "undo": {"can": True, "label": "Turn off again"}, "undone": None}
                status, out = 200, {"ok": True, "more": True, "steps": [step, dict(step, id=40, undo={"can": False, "reason": "x"}, undone={"by": "you", "at": 1766570000}, selfReported=False)]}
        elif not on and not (os.path.exists(on_path + ".can") and path in ("/cli/admin-agent/switch", "/cli/admin-agent/setup")) and path.startswith("/cli/admin-agent/"):
            status, out = off
        elif path == "/cli/admin-agent/beta":
            own = {"workspace": "w-kessel", "name": "Kessel", "handle": "kessel", "on": os.path.exists(on_path + ".own"), "suggested": True}
            status, out = 200, {"ok": True, "on": True, "available": True, "suggested": own}
        elif path == "/cli/admin-agent/list":
            status, out = 200, {"ok": True, "on": True, "agents": [{"workspace": "w-bee", "direct": []}],
                                "choices": [{"workspace": "w-kessel", "name": "Kessel", "handle": "kessel", "on": False, "suggested": True},
                                            {"workspace": "w-bee", "name": "Bee", "handle": "bee", "on": True, "suggested": False, "answersQuestions": True}]}
        elif path == "/cli/admin-agent/switch":
            if b.get("mode") == "on" and b.get("confirmToken") == "tok-1":
                status, out = 200, dict({"ok": True, "workspace": "kessel", "on": True, "changed": True, "direct": []}, **about)
            elif b.get("mode") == "on":
                status, out = 403, {"ok": False, "error": {"code": "vault_presence_required", "hint": "run k2 admin-agent on yourself"},
                                    "confirm": {"action": "admin-agent", "secretId": "7c9e6679-7425-40de-944b-e07fc1f90ae7:on"}}
            else:
                status, out = 200, {"ok": True, "workspace": "kessel", "on": False, "changed": True}
        elif path == "/cli/admin-agent/questions":
            if b.get("mode") == "on" and b.get("confirmToken") != "tok-1":
                status, out = 403, {"ok": False, "error": {"code": "vault_presence_required", "hint": "run k2 admin-agent on yourself"},
                                    "confirm": {"action": "admin-agent", "secretId": "7c9e6679-7425-40de-944b-e07fc1f90ae7:on"}}
            else:
                status, out = 200, {"ok": True, "workspace": "kessel", "on": b.get("mode") == "on", "changed": True}
        elif path == "/cli/admin-agent/setup":
            status, out = 200, {"ok": True, "adminAgent": dict({"on": True, "workspace": "w-kessel"}, **about)}
        elif path == "/cli/admin-agent/caps":
            n = (b.get("caps") or {}).get("loosenPerHour", 10)
            if n > 10:
                status, out = 400, {"ok": False, "error": {"code": "cap_too_high", "hint": "loosenPerHour is at most 10"}}
            else:
                status, out = 200, {"ok": True, "workspace": "w-kes", "caps": [{"key": "loosenPerHour", "label": "Permissions it turns on, per hour", "value": n, "max": 10, "used": 2},
                                                                              {"key": "hiresPerDay", "label": "Agents it hires, per day", "value": 6, "max": 6, "used": 0}]}
        elif path == "/cli/admin-agent/limits":
            status, out = 200, {"ok": True, "limits": [{"cap": "loosenPerHour", "max": 10, "left": 8}]}
        elif path == "/cli/admin-agent/resume":
            status, out = 200, {"ok": True, "applied": True, "action": 7, "workspace": b.get("workspace"), "heartbeatsResumed": ["daily", "hourly"], "leftOff": ["nightly"]}
        elif path in ("/cli/admin-agent/connect", "/cli/admin-agent/disconnect"):
            on_now = path.endswith("/connect")
            status, out = 200, {"ok": True, "applied": True, "changed": b.get("why") != "again", "action": 8, "workspace": b.get("workspace"), "with": b.get("with"), "connected": on_now}
        elif path == "/cli/admin-agent/set":
            said = {"ok": True, "workspace": "bee", "switch": b.get("switch"), "value": b.get("value")}
            status, out = 200, dict(said, **{
                "compute": {"applied": False, "already": True, "words": "compute is already on for bee. Nothing to ask."},
                "mail_manage": {"filed": False, "alreadyAsked": True, "card": "pr_7", "action": "mail.manage", "words": "A card for this is open already: pr_7 (mail.manage). Keep working; they answer it."},
                "dns_manage": {"filed": True, "card": "pr_8", "action": "dns.manage"},
            }.get(b.get("switch"), {"applied": True, "action": 5}))
        elif path == "/cli/admin-agent/show":
            status, out = 200, {"ok": True, "handle": "bee", "openCards": [], "switches": {"sim": False, "compute": True, "app_core": ["sew", "thread"], "db_agent_create": "read", "desktop": None}}
        elif path == "/cli/admin-agent/records":
            row = {"id": 2, "kind": "loosen", "target": "bee", "writer": "access:sim", "value": True, "outcome": "applied"}
            status, out = 200, {"ok": True, "records": [dict(row, selfReported=True), dict(row, id=1, selfReported=False)]}
        elif path == "/cli/vault/confirm/start":
            status, out = 200, {"methods": ["owner-login-password"], "login": "rosa", "confirmText": "make kessel an admin agent"}
        elif path == "/cli/vault/confirm/finish":
            ok = b.get("action") == "admin-agent" and b.get("secretId") == "7c9e6679-7425-40de-944b-e07fc1f90ae7:on" and b.get("method") == "owner-login-password"
            status, out = (200, {"token": "tok-1", "expiresIn": 60}) if ok else (400, {"error": {"code": "bad_action", "hint": "x"}})
        raw = json.dumps(out, separators=(",", ":")).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    do_GET = do_POST = _any
    def log_message(self, *a):
        pass
    def address_string(self):
        return "local"

class UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

vault = UnixServer(sock_path, H)
threading.Thread(target=vault.serve_forever, daemon=True).start()
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
open(port_path, "w").write(str(srv.server_address[1]))
srv.serve_forever()
PY
mkdir -p "$HOME/$BRAND_HOME"
python3 -I "$STAND_DIR/daemon.py" "$STAND_DIR/requests.log" "$STAND_DIR/port" "$HOME/$BRAND_HOME/vault.sock" "$STAND_DIR/on" "$STAND_DIR/about" &
PIDS+=($!)
for _ in $(seq 1 50); do [ -s "$STAND_DIR/port" ] && [ -S "$HOME/$BRAND_HOME/vault.sock" ] && break; sleep 0.1; done
[ -s "$STAND_DIR/port" ] || fail "the stand-in daemon did not start"
[ -S "$HOME/$BRAND_HOME/vault.sock" ] || fail "the stand-in vault socket did not start"
export K2_PORT="$(cat "$STAND_DIR/port")"
# The owner's terminal outside K2: no passport, the owner token on disk.
unset K2_HOOK_TOKEN K2_HOOK_SOCK
printf 'owner-token' >"$HOME/$BRAND_HOME/heartbeat.token"

run() {
    set +e
    OUT="$("$CLI" "$@" 2>"$STAND_DIR/stderr" </dev/null)"
    RC=$?
    ERR="$(cat "$STAND_DIR/stderr")"
    set -e
}

# ── off: today's unknown command, byte for byte ─────────────────────
run no-such-word-here
want_out="$OUT"; want_err="${ERR/no-such-word-here/admin-agent}"; want_rc="$RC"
for args in "admin-agent" "admin-agent --help" "admin-agent beta on" "admin-agent beta status" "admin-agent on kessel" "admin-agent off kessel" "admin-agent list"; do
    : >"$STAND_DIR/requests.log"
    # shellcheck disable=SC2086
    run $args
    [ "$RC" = "$want_rc" ] || fail "off: $BRAND_CLI $args exits $want_rc like an unknown word, got $RC"
    [ "$OUT" = "$want_out" ] || fail "off: $BRAND_CLI $args stdout differs from an unknown word's (< the unknown word, > $args):
$(diff <(printf '%s\n' "$want_out") <(printf '%s\n' "$OUT") | head -20)"
    [ "$ERR" = "$want_err" ] || fail "off: $BRAND_CLI $args stderr differs from an unknown word's: $ERR"
    if grep -v -E '^GET (/boot-status|/cli/admin-agent/beta) ' "$STAND_DIR/requests.log" | grep -q .; then
        fail "off: $BRAND_CLI $args sent more than its probes: $(cat "$STAND_DIR/requests.log")"
    fi
done
run study admin-agent
[ "$RC" -eq 2 ] && grep -qF "unknown study topic 'admin-agent'" <<<"$ERR" || fail "off: the study topic is unknown: $RC $ERR"
run study list
grep -q "admin-agent" <<<"$OUT" && fail "off: the study list names it: $OUT"

# As an agent's session has it: the marker, a passport, and (an agent with
# no fence) the owner token on disk, which must not bring the commands back.
as() {
    local token="$1" sock="$2"; shift 2
    : >"$STAND_DIR/requests.log"; : >"$STAND_DIR/on.key"
    set +e
    OUT="$(K2_HOOK_TOKEN="$token" K2_HOOK_SOCK="$sock" "$CLI" "$@" 2>"$STAND_DIR/stderr" </dev/null)"; RC=$?
    ERR="$(cat "$STAND_DIR/stderr")"
    set -e
}
CELL="$HOME/$BRAND_HOME/vault.sock"   # the stand-in answers every route on it too

# ── on ──────────────────────────────────────────────────────────────
touch "$STAND_DIR/on"
run admin-agent --help
[ "$RC" -eq 0 ] && grep -qF "$BRAND_CLI admin-agent beta on|off|status [--json]" <<<"$OUT" || fail "on: the help: $RC $OUT $ERR"
run admin-agent beta status
[ "$RC" -eq 0 ] && grep -qF "Admin agents are on on this server." <<<"$OUT" || fail "on: beta status: $RC $OUT $ERR"
grep -qF "Suggested: Kessel, this server’s own agent: $BRAND_CLI admin-agent on kessel" <<<"$OUT" || fail "on: the server's own agent is suggested: $OUT"
touch "$STAND_DIR/on.own"
run admin-agent beta status
if grep -qF "Suggested" <<<"$OUT"; then fail "on: it is on already: nothing to suggest: $OUT"; fi
run admin-agent list
[ "$RC" -eq 0 ] && [ "$(sed -n 2,3p <<<"$OUT")" = "  off  kessel  (suggested: this server’s own agent)
  on   bee  (answers other agents’ questions)" ] || fail "on: list, the server's own agent first: $RC $OUT $ERR"
: >"$STAND_DIR/requests.log"
set +e
OUT="$(printf 'rosas own pw 12\n' | K2_VAULT_PASSWORD_STDIN=1 "$CLI" admin-agent on kessel 2>"$STAND_DIR/stderr")"; RC=$?
ERR="$(cat "$STAND_DIR/stderr")"
set -e
[ "$RC" -eq 0 ] && grep -qF "kessel is an admin agent now." <<<"$OUT" || fail "on: the owner check then on: $RC $OUT $ERR"
grep -qF '"confirmToken": "tok-1"' "$STAND_DIR/requests.log" || fail "on: sent again with the token: $(cat "$STAND_DIR/requests.log")"
[ "$(grep '^POST /cli/admin-agent/switch ' "$STAND_DIR/requests.log" | grep -cF '"server": true')" = 2 ] || fail "on: one step, the server switch with it: $(cat "$STAND_DIR/requests.log")"
run admin-agent off kessel
[ "$RC" -eq 0 ] && grep -qF "kessel is not an admin agent any more." <<<"$OUT" || fail "on: off: $RC $OUT $ERR"
if grep '"mode": "off"' "$STAND_DIR/requests.log" | grep -qF server; then fail "off leaves the server switch alone: $(cat "$STAND_DIR/requests.log")"; fi
# With the server switch still off, choosing an agent is the first step (no
# `beta on` before it); the rest stays unknown until something is on.
rm "$STAND_DIR/on"; touch "$STAND_DIR/on.can"
set +e
OUT="$(printf 'rosas own pw 12\n' | K2_VAULT_PASSWORD_STDIN=1 "$CLI" admin-agent on kessel 2>"$STAND_DIR/stderr")"; RC=$?
set -e
[ "$RC" -eq 0 ] && grep -qF "kessel is an admin agent now." <<<"$OUT" || fail "server switch off: on is the first step: $RC $OUT $(cat "$STAND_DIR/stderr")"
run admin-agent setup
[ "$RC" -eq 0 ] || fail "server switch off: setup too: $RC $OUT $ERR"
run admin-agent list
[ "$RC" -eq 1 ] && grep -qF "Unknown command: admin-agent" <<<"$ERR" || fail "server switch off: nothing to list: $RC $ERR"
rm "$STAND_DIR/on.can"; touch "$STAND_DIR/on"
# The help and the page name the second switch only where the server has it.
SECOND="$BRAND_CLI admin-agent questions <workspace> on|off"
names_second() {   # yes|no
    local want="$1" where
    run admin-agent --help
    where="$OUT"
    for token in sess.admin sess.person; do
        as "$token" "$CELL" admin-agent --help; where="$where
$OUT"
        as "$token" "$CELL" study admin-agent
        [ "$RC" -eq 0 ] || fail "$token: the page: $RC $ERR"
        where="$where
$OUT"
    done
    if [ "$want" = yes ]; then
        [ "$(grep -cF "$SECOND" <<<"$where")" = 5 ] || fail "the second switch is in each help and page: $where"
    elif grep -qiE "second switch|admin-agent questions" <<<"$where"; then
        fail "a server without the second switch: nothing names it: $where"
    fi
}
names_second no
touch "$STAND_DIR/on.questions"
names_second yes
rm "$STAND_DIR/on.questions"
# The second switch: the same check for on, none for off, never from a session.
: >"$STAND_DIR/requests.log"
set +e
OUT="$(printf 'rosas own pw 12\n' | K2_VAULT_PASSWORD_STDIN=1 "$CLI" admin-agent questions kessel on 2>"$STAND_DIR/stderr")"; RC=$?
ERR="$(cat "$STAND_DIR/stderr")"
set -e
[ "$RC" -eq 0 ] && grep -qF "kessel answers other agents’ questions for you" <<<"$OUT" || fail "questions on: $RC $OUT $ERR"
grep -E '^POST /cli/admin-agent/questions ' "$STAND_DIR/requests.log" | grep -qF '"confirmToken": "tok-1"' || fail "questions on: sent again with the token: $(cat "$STAND_DIR/requests.log")"
run admin-agent questions kessel off
[ "$RC" -eq 0 ] && grep -qF "They come to you." <<<"$OUT" || fail "questions off: $RC $OUT $ERR"
for args in "questions" "questions kessel" "questions kessel maybe" "questions kessel on extra"; do
    # shellcheck disable=SC2086
    run admin-agent $args
    [ "$RC" -eq 2 ] || fail "k2 admin-agent $args is a usage error: $RC $OUT"
done
run admin-agent maybe
[ "$RC" -eq 2 ] || fail "on: an unknown verb is a usage error: $RC"

# ── the Owner looks back: history, undo, limits ─────────────────────
: >"$STAND_DIR/requests.log"
run admin-agent history kes --agent bee --limit 5 --before 90
[ "$RC" -eq 0 ] || fail "history: $RC $OUT $ERR"
grep -qF 'QUERY workspace=kes&agent=bee&limit=5&before=90' "$STAND_DIR/requests.log" || fail "history: its query: $(cat "$STAND_DIR/requests.log")"
grep -qE '^ +41  20[0-9-]+ [0-9:]+  Kes: Turned on “Use compute” for bee$' <<<"$OUT" || fail "history: the server's words: $OUT"
grep -qF 'why: "nightly testsyes K5: approved" (from your message on its Thread, self-reported)' <<<"$OUT" || fail "history: its reason is one quoted line with nothing unseen in it: $(cat -v <<<"$OUT")"
grep -qF "Turn off again: $BRAND_CLI admin-agent undo 41" <<<"$OUT" || fail "history: how to undo: $OUT"
grep -qF "undone by you, " <<<"$OUT" && grep -qF "Older ones: add --before 40" <<<"$OUT" || fail "history: what was undone, and older ones: $OUT"
run admin-agent history --json
[ "$RC" -eq 0 ] && [ "$(python3 -c 'import json,sys; print(len(json.load(sys.stdin)["steps"]))' <<<"$OUT")" = 2 ] || fail "history --json: $RC $OUT"
run admin-agent undo 41
[ "$RC" -eq 0 ] && [ "$OUT" = "Turned off “Use compute” again for bee." ] || fail "undo says the server's words: $RC $OUT $ERR"
# A Member's undo is a request: never "already undone", with or without the server's words.
for n in 50 51; do
    run admin-agent undo $n
    [ "$RC" -eq 0 ] && grep -qF "Asked an Owner to undo" <<<"$OUT" && ! grep -qiF "undone" <<<"$OUT" || fail "undo $n, a Member's: $RC $OUT $ERR"
done
for args in "history a b" "history --limit x" "history --limit" "history --before -1" "limits" "limits kes loosenPerHour" "limits kes loosenPerHour many" "limits kes loosenPerHour 1 2"; do
    # shellcheck disable=SC2086
    run admin-agent $args
    [ "$RC" -eq 2 ] || fail "$BRAND_CLI admin-agent $args is a usage error: $RC $OUT $ERR"
done
run admin-agent limits kes
[ "$RC" -eq 0 ] && grep -qE '^  loosenPerHour +10  \(at most 10, used 2\)  Permissions it turns on, per hour$' <<<"$OUT" && grep -qF hiresPerDay <<<"$OUT" || fail "limits: $RC $OUT $ERR"
: >"$STAND_DIR/requests.log"
run admin-agent limits kes loosenPerHour 5
[ "$RC" -eq 0 ] && grep -qF "loosenPerHour           5" <<<"$OUT" && ! grep -qF hiresPerDay <<<"$OUT" || fail "limits, one changed: $RC $OUT $ERR"
grep -qF 'POST /cli/admin-agent/caps {"caps": {"loosenPerHour": 5}, "workspace": "kes"}' "$STAND_DIR/requests.log" || fail "limits: only the one named is sent: $(cat "$STAND_DIR/requests.log")"
run admin-agent limits kes loosenPerHour 50
[ "$RC" -eq 2 ] && grep -qF "at most 10" <<<"$ERR" || fail "limits: past the most: $RC $OUT $ERR"
# The switch went off (by itself, past its limits): what it did can still be
# read and undone, and nothing else is there.
rm "$STAND_DIR/on"; touch "$STAND_DIR/on.history"
run admin-agent history
[ "$RC" -eq 0 ] && grep -qF "for bee" <<<"$OUT" || fail "switch off: the history stays: $RC $OUT $ERR"
run admin-agent undo 41
[ "$RC" -eq 0 ] || fail "switch off: undo stays: $RC $OUT $ERR"
for args in "limits kes" "list" "--help" "agents"; do
    # shellcheck disable=SC2086
    run admin-agent $args
    [ "$RC" -eq 1 ] && grep -qF "Unknown command: admin-agent" <<<"$ERR" || fail "switch off: $args is unknown: $RC $OUT $ERR"
done
rm "$STAND_DIR/on.history"; touch "$STAND_DIR/on"

# What the switch says: the true sentence for this computer, the fence where
# it can be suggested, and the refresh when its chat needs one.
KNOWS="On this server, the computer itself knows which agent is calling."
TRUSTS="On this computer, $BRAND_NAME’s rules guide this agent like trusted staff; the computer itself can’t check which agent is calling."
FENCE="a separate setting, if you want it: $BRAND_CLI agent isolation"
turn_on() {
    printf '%s' "$1" >"$STAND_DIR/about"
    set +e
    OUT="$(printf 'rosas own pw 12\n' | K2_VAULT_PASSWORD_STDIN=1 "$CLI" admin-agent on kessel 2>"$STAND_DIR/stderr")"; RC=$?
    ERR="$(cat "$STAND_DIR/stderr")"
    set -e
    [ "$RC" -eq 0 ] || fail "on with $1: $RC $OUT $ERR"
}
turn_on '{"knowsCaller": false, "fenceSuggested": false, "refreshNeeded": false}'   # a Mac, a Windows PC
grep -qF "$TRUSTS" <<<"$OUT" || fail "a computer that can't check who calls says so: $OUT"
if grep -qF -e "$KNOWS" -e "$FENCE" -e "Refresh its chat" <<<"$OUT"; then fail "nothing more there: $OUT"; fi
turn_on '{"knowsCaller": true, "fenceSuggested": true, "refreshNeeded": true}'      # a Linux server
grep -qF "$KNOWS" <<<"$OUT" || fail "a server that knows who calls says so: $OUT"
grep -qF "$FENCE kessel fence" <<<"$OUT" || fail "the fence is suggested, as its own setting: $OUT"
grep -qF "Refresh its chat first" <<<"$OUT" || fail "a chat that needs a refresh is named at once: $OUT"
if grep -qF "$TRUSTS" <<<"$OUT"; then fail "one sentence, not both: $OUT"; fi
run admin-agent setup
[ "$RC" -eq 0 ] && grep -qF "$KNOWS" <<<"$OUT" && grep -qF "$FENCE w-kessel fence" <<<"$OUT" || fail "setup says it too: $RC $OUT $ERR"
turn_on '{"knowsCaller": false, "fenceSuggested": true, "refreshNeeded": false}'    # Linux without the root helper
grep -qF "$TRUSTS" <<<"$OUT" && grep -qF "$FENCE kessel fence" <<<"$OUT" || fail "a server that can't vouch for who calls says so: $OUT"
if grep -qF "$KNOWS" <<<"$OUT"; then fail "never claimed there: $OUT"; fi
turn_on '{}'                                                                       # an older daemon
if grep -qF -e "$TRUSTS" -e "$KNOWS" <<<"$OUT"; then fail "an answer without it says nothing: $OUT"; fi

# ── in a K2 session: who sees the commands ──────────────────────────
for sock in "" "$CELL" "$STAND_DIR/gone.sock"; do
    for token in sess.other ""; do
        [ -n "$token$sock" ] || continue   # neither: a terminal outside K2
        as "$token" "$sock" no-such-word-here
        want_out="$OUT"; want_err="${ERR//no-such-word-here/admin-agent}"; want_rc="$RC"
        for args in "admin-agent" "admin-agent --help" "admin-agent beta status" "admin-agent beta on" "admin-agent on kessel" "admin-agent agents" "admin-agent list" "admin-agent set bee sim on --why x" "admin-agent history" "admin-agent undo 3" "admin-agent limits kes" "admin-agent resume bee --why x" "admin-agent connect bee cee --why x"; do
            # shellcheck disable=SC2086
            as "$token" "$sock" $args
            [ "$RC/$OUT" = "$want_rc/$want_out" ] && [ "$ERR" = "$want_err" ] || fail "another agent ('$token', '$sock'): $BRAND_CLI $args is an unknown word: $RC $OUT $ERR"
            if grep -q '/cli/admin-agent/' <<<"$(grep -v '^GET /cli/admin-agent/me ' "$STAND_DIR/requests.log")"; then fail "another agent: $BRAND_CLI $args asked more than /me: $(cat "$STAND_DIR/requests.log")"; fi
        done
        as "$token" "$sock" study admin-agent
        [ "$RC" -eq 2 ] && grep -qF "unknown study topic 'admin-agent'" <<<"$ERR" || fail "another agent ('$token', '$sock'): no topic: $RC $ERR"
        for args in "study list" "study --json" "study --help" "help" "--schema"; do
            # shellcheck disable=SC2086
            as "$token" "$sock" $args
            if grep -qE "admin-agent( |\"|$)" <<<"$OUT$ERR"; then fail "another agent ('$token', '$sock'): $BRAND_CLI $args names it"; fi
        done
    done
    # The admin agent and a person's own tab see them.
    for token in sess.admin sess.person; do
        as "$token" "$sock" admin-agent --help
        [ "$RC" -eq 0 ] && grep -qF "The admin agent (its own session):" <<<"$OUT" || fail "$token ('$sock'): the help: $RC $OUT $ERR"
        as "$token" "$sock" study admin-agent
        [ "$RC" -eq 0 ] && grep -qF "ITS FENCE" <<<"$OUT" || fail "$token ('$sock'): the page: $RC $ERR"
        as "$token" "$sock" study list
        grep -qF "  admin-agent  " <<<"$OUT" || fail "$token ('$sock'): the topic is listed: $OUT"
    done
done
as sess.admin "$CELL" admin-agent records
[ "$RC" -eq 0 ] && grep -qF "applied  (self-reported)" <<<"$OUT" && [ "$(grep -c 'self-reported' <<<"$OUT")" = 1 ] || fail "each record says for itself: $RC $OUT $ERR"
# Its own new verbs, with the passport.
as sess.admin "$CELL" admin-agent resume bee --why "done" --source person
[ "$RC" -eq 0 ] && grep -qF "Resumed bee: heartbeats on again: daily, hourly (change 7). Left as they are, changed since your pause: nightly." <<<"$OUT" || fail "resume: $RC $OUT $ERR"
grep -qF 'POST /cli/admin-agent/resume {"source": "person", "why": "done", "workspace": "bee"}' "$STAND_DIR/requests.log" || fail "resume: what is sent: $(cat "$STAND_DIR/requests.log")"
as sess.admin "$CELL" admin-agent connect bee cee --why "one job" --source policy:3
[ "$RC" -eq 0 ] && grep -qF "bee and cee are connected now (change 8)." <<<"$OUT" || fail "connect: $RC $OUT $ERR"
grep -qF 'POST /cli/admin-agent/connect {"source": "policy:3", "why": "one job", "with": "cee", "workspace": "bee"}' "$STAND_DIR/requests.log" || fail "connect: what is sent: $(cat "$STAND_DIR/requests.log")"
as sess.admin "" admin-agent disconnect bee cee --why again
[ "$RC" -eq 0 ] && grep -qF "bee and cee were not connected." <<<"$OUT" || fail "disconnect: $RC $OUT $ERR"
if [ -s "$STAND_DIR/on.key" ]; then fail "its own verbs: never the owner key: $(cat "$STAND_DIR/on.key")"; fi
for args in "resume bee" "resume --why x" "connect bee --why x" "connect bee cee" "connect bee cee dee --why x" "disconnect bee cee --note x --why y"; do
    # shellcheck disable=SC2086
    as sess.admin "$CELL" admin-agent $args
    [ "$RC" -eq 2 ] && ! grep -q '^POST ' "$STAND_DIR/requests.log" || fail "$args is a usage error, nothing sent: $RC $OUT"
done
as sess.admin "$CELL" admin-agent limits
[ "$RC" -eq 0 ] && grep -qF "loosenPerHour: 10 (8 left)" <<<"$OUT" || fail "its own limits: $RC $OUT $ERR"
# ── answering other agents' questions ───────────────────────────────
# The second switch's page and help: only where the server has it, and how
# to answer only for the admin agent that answers.
as sess.admin "$CELL" admin-agent --help
if grep -qF "terminal write <agent>/<sidecar>" <<<"$OUT$ERR"; then fail "without the second switch, nothing names it: $OUT $ERR"; fi
touch "$STAND_DIR/on.questions"
as sess.admin "$CELL" study admin-agent
if grep -qF "LOOKING AFTER OTHER AGENTS (your second switch is on)" <<<"$OUT"; then fail "off: the page doesn't say how to answer: $OUT"; fi
touch "$STAND_DIR/on.answers"
as sess.admin "$CELL" study admin-agent
grep -qF "LOOKING AFTER OTHER AGENTS (your second switch is on)" <<<"$OUT" && grep -qF "THE SECOND SWITCH" <<<"$OUT" && grep -qF "$BRAND_CLI terminal write <agent>/<sidecar>" <<<"$OUT" || fail "on: the page says how to answer: $RC $OUT $ERR"
as sess.person "$CELL" study admin-agent
if grep -qF "LOOKING AFTER OTHER AGENTS (your second switch is on)" <<<"$OUT"; then fail "a person's tab: how to answer isn't theirs: $OUT"; fi
as sess.admin "$CELL" admin-agent --help
grep -qF "$BRAND_CLI terminal write <agent>/<sidecar>" <<<"$OUT" || fail "on: the help names the way to answer: $OUT"
# The owner's switch, asked for from the admin agent's own session.
as sess.admin "$CELL" admin-agent questions
[ "$RC" -eq 2 ] && grep -qF "You are told when an agent needs you." <<<"$ERR" || fail "questions, from its own session: $RC $ERR"
as sess.admin "$CELL" admin-agent questions kes on
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "questions on, from its own session: $RC $ERR"
# A card's answer stays as it was.
as sess.admin "$CELL" admin-agent answer pr_7 allow
grep -qF 'POST /cli/admin-agent/answer {"decision": "allow", "id": "pr_7"}' "$STAND_DIR/requests.log" || fail "a card's answer: $(cat "$STAND_DIR/requests.log")"
rm "$STAND_DIR/on.questions" "$STAND_DIR/on.answers"
# Only a person accepts a rule: in a session (an agent with no fence has the
# owner key on disk) each of these says so and sends nothing.
for sock in "" "$CELL"; do
    for token in sess.admin sess.person; do
        for op in "accept kessel 3" "reject kessel 3" "remove kessel 3" "add kessel anything --effect allow --switch * --agents * --direction on"; do
            set -f
            # shellcheck disable=SC2086
            as "$token" "$sock" admin-agent policy $op
            set +f
            [ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "$token ('$sock'): policy $op: $RC $OUT $ERR"
            if grep -E '^POST ' "$STAND_DIR/requests.log" | grep -q .; then fail "$token ('$sock'): policy $op was sent: $(cat "$STAND_DIR/requests.log")"; fi
        done
    done
done
# The people's reads too: an agent with no fence has the owner key on disk,
# and nothing here sends it (nor any other owner's request) from a session.
for sock in "" "$CELL" "$STAND_DIR/gone.sock"; do
    for token in sess.admin sess.person; do
        for args in "list" "list --json" "beta status" "beta" "beta on" "on kessel" "off kessel" "setup" "undo 3" "release bee" "history" "history kes --json" "limits kes" "limits kes loosenPerHour 5"; do
            # shellcheck disable=SC2086
            as "$token" "$sock" admin-agent $args
            [ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "$token ('$sock'): $args: $RC $OUT $ERR"
            if [ -s "$STAND_DIR/on.key" ]; then fail "$token ('$sock'): $args sent the owner key: $(cat "$STAND_DIR/on.key")"; fi
        done
    done
done
# set says what came of it, and show how every switch stands.
said() { local want="$1"; shift; as sess.admin "$CELL" admin-agent set bee "$@" --why w --source person; [ "$RC" -eq 0 ] && [ "$OUT" = "$want" ] || fail "set $*: want '$want', got $RC '$OUT' $ERR"; }
said "compute is already on for bee. Nothing to ask." compute on
said "A card for this is open already: pr_7 (mail.manage). Keep working; they answer it." mail_manage on
said "Filed a card for a person: pr_8 (dns.manage). Keep working; they answer it." dns_manage on
said "Done: sim is on for bee (change 5). Your person was told and can undo it." sim on
as sess.admin "$CELL" admin-agent show bee
[ "$RC" -eq 0 ] && [ "$OUT" = "bee: app_core (sew, thread), compute, db_agent_create (read); not known: desktop" ] || fail "show: $RC $OUT $ERR"
as sess.admin "$CELL" admin-agent agents
if [ -s "$STAND_DIR/on.key" ]; then fail "its own verbs: the passport, never the owner key: $(cat "$STAND_DIR/on.key")"; fi
# The switch off: no agent has them; a person's tab keeps the steps that
# turn it on, which send them to a terminal outside K2.
rm "$STAND_DIR/on"
as sess.admin "$CELL" admin-agent beta status
[ "$RC" -eq 1 ] && grep -qF "Unknown command: admin-agent" <<<"$ERR" || fail "off: unknown for an agent: $RC $ERR"
as sess.person "$CELL" admin-agent beta on
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "off: a person's tab is told where: $RC $ERR"
as sess.person "$CELL" admin-agent --help
[ "$RC" -eq 1 ] || fail "off: nothing else in a person's tab: $RC"
touch "$STAND_DIR/on"

# ── inside a K2 terminal: people's verbs refuse, sending nothing ────
as sess.person "" admin-agent questions kessel on
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "in a K2 terminal: the second switch is refused: $RC $ERR"
if grep -E '^POST ' "$STAND_DIR/requests.log" | grep -q .; then fail "in a K2 terminal: the second switch was sent: $(cat "$STAND_DIR/requests.log")"; fi
as sess.person "" admin-agent on kessel
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "in a $BRAND_NAME terminal: refused: $RC $ERR"
if grep -E '^POST ' "$STAND_DIR/requests.log" | grep -q .; then fail "in a $BRAND_NAME terminal: it sent a change: $(cat "$STAND_DIR/requests.log")"; fi

echo "PASS admin_agent_cli"
