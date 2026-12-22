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
                status, out = 200, {"ok": True, "on": on}
            else:
                # What a route that does not exist answers a passport.
                status, out = 403, {"error": "Invalid or missing auth token"}
        elif path == "/boot-status":
            status, out = 200, {"ready": True, "features": ["cards-v3"] + (["admin-agents-v1"] if on else [])}
        elif not on and os.path.exists(on_path + ".can") and path == "/cli/admin-agent/beta" and self.command == "GET":
            status, out = 200, {"ok": True, "on": False, "available": True}
        elif not on and not (os.path.exists(on_path + ".can") and path in ("/cli/admin-agent/switch", "/cli/admin-agent/setup")) and path.startswith("/cli/admin-agent/"):
            status, out = off
        elif path == "/cli/admin-agent/beta":
            own = {"workspace": "w-kessel", "name": "Kessel", "handle": "kessel", "on": os.path.exists(on_path + ".own"), "suggested": True}
            status, out = 200, {"ok": True, "on": True, "available": True, "suggested": own}
        elif path == "/cli/admin-agent/list":
            status, out = 200, {"ok": True, "on": True, "agents": [{"workspace": "w-bee", "direct": []}],
                                "choices": [{"workspace": "w-kessel", "name": "Kessel", "handle": "kessel", "on": False, "suggested": True},
                                            {"workspace": "w-bee", "name": "Bee", "handle": "bee", "on": True, "suggested": False}]}
        elif path == "/cli/admin-agent/switch":
            if b.get("mode") == "on" and b.get("confirmToken") == "tok-1":
                status, out = 200, dict({"ok": True, "workspace": "kessel", "on": True, "changed": True, "direct": []}, **about)
            elif b.get("mode") == "on":
                status, out = 403, {"ok": False, "error": {"code": "vault_presence_required", "hint": "run k2 admin-agent on yourself"},
                                    "confirm": {"action": "admin-agent", "secretId": "7c9e6679-7425-40de-944b-e07fc1f90ae7:on"}}
            else:
                status, out = 200, {"ok": True, "workspace": "kessel", "on": False, "changed": True}
        elif path == "/cli/admin-agent/setup":
            status, out = 200, {"ok": True, "adminAgent": dict({"on": True, "workspace": "w-kessel"}, **about)}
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
  on   bee" ] || fail "on: list, the server's own agent first: $RC $OUT $ERR"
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
run admin-agent maybe
[ "$RC" -eq 2 ] || fail "on: an unknown verb is a usage error: $RC"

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
for sock in "" "$CELL" "$STAND_DIR/gone.sock"; do
    for token in sess.other ""; do
        [ -n "$token$sock" ] || continue   # neither: a terminal outside K2
        as "$token" "$sock" no-such-word-here
        want_out="$OUT"; want_err="${ERR//no-such-word-here/admin-agent}"; want_rc="$RC"
        for args in "admin-agent" "admin-agent --help" "admin-agent beta status" "admin-agent beta on" "admin-agent on kessel" "admin-agent agents" "admin-agent list" "admin-agent set bee sim on --why x"; do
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
        for args in "list" "list --json" "beta status" "beta" "beta on" "on kessel" "off kessel" "setup" "undo 3" "release bee"; do
            # shellcheck disable=SC2086
            as "$token" "$sock" admin-agent $args
            [ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "$token ('$sock'): $args: $RC $OUT $ERR"
            if [ -s "$STAND_DIR/on.key" ]; then fail "$token ('$sock'): $args sent the owner key: $(cat "$STAND_DIR/on.key")"; fi
        done
    done
done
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
as sess.person "" admin-agent on kessel
[ "$RC" -eq 3 ] && grep -qF "admin_agent_person_only" <<<"$ERR" || fail "in a $BRAND_NAME terminal: refused: $RC $ERR"
if grep -E '^POST ' "$STAND_DIR/requests.log" | grep -q .; then fail "in a $BRAND_NAME terminal: it sent a change: $(cat "$STAND_DIR/requests.log")"; fi

echo "PASS admin_agent_cli"
