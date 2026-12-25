#!/usr/bin/env bash
# Which addresses the owner token in ~/.k2 goes to (_k2_settle_owner_token;
# the k5 program's crates/k5-cli/src/owner_host.rs).
#
#   1. This computer as written (127.0.0.1, localhost): the token, no
#      question.
#   2. This computer's own name: the request goes to 127.0.0.1, with the port
#      in heartbeat.port. The server not running there: one line, nothing
#      sent. Its other names and addresses are other addresses.
#   3. Another address, no one to ask: exit 1, nothing sent, the two lines.
#      Allowed with `k2 daemon allow-host`: the token goes to exactly that
#      scheme, host and port.
#   4. Another address, a person at a terminal: asked once, nothing sent
#      before the answer. Yes: kept (0600), and the same command goes on.
#      No, or just Enter: as 3.
#   5. An agent's session: a passport goes as it is, never the owner token;
#      with none, the one line and no question, an allowed address too, and
#      allow-host refuses.
#   6. A token given with the command goes as it is.
#   7. Help and `k2 daemon …` ask nothing. A redirect gets no second request.
#
# 0.0.0.0 reaches the stand-in server and is no address of this computer.
# Offline, also when a row fails: a stand-in server on loopback, a temp HOME,
# a clean environment, and every name in our zones is an https address behind
# a proxy that isn't there (a loopback request never uses a proxy).
# Run with: bash tests/cli/owner_token_hosts.sh
# cli-parity-timeout: 900
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; CLI="$CLI_UNDER_TEST"
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }

pass=0; fail=0
ok()  { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(cd "$(mktemp -d /tmp/k2hosts-XXXXXX)" && pwd -P)"
PIDS=()
cleanup() { for p in ${PIDS[@]+"${PIDS[@]}"}; do kill "$p" 2>/dev/null || true; wait "$p" 2>/dev/null || true; done; rm -rf "$WORK"; }
trap cleanup EXIT

OWNER="owner-tok-hosts-7781"
cat >"$WORK/stub.py" <<'PY'
import json, os, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
LOG = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def _any(self):
        n = int(self.headers.get("Content-Length") or 0)
        self.rfile.read(n)
        p = self.path.split("?")[0]
        with open(LOG, "a") as f:
            f.write(json.dumps({"p": p, "a": self.headers.get("Authorization") or "-", "h": self.headers.get("Host"), "raw": self.path + str(self.headers)}) + "\n")
        if os.path.exists(LOG + ".redirect") and p != "/boot-status":
            self.send_response(302); self.send_header("Location", open(LOG + ".redirect").read().strip()); self.send_header("Content-Length", "0"); self.end_headers(); return
        answers = {"/cli/presets/list": [{"id": "1", "label": "Claude", "command": "claude", "enabled": 1}],
                   "/cli/glossary/list": [{"term": "pod", "summary": "a word"}], "/cli/daemon/restart": {"restarting": True}}
        b = json.dumps(answers.get(p, {"ok": True, "feed": [], "phase": "ready", "view": "full", "protocol": 1}), separators=(",", ":")).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    do_GET = do_POST = _any
    def log_message(self, *_a): pass
s = ThreadingHTTPServer(("0.0.0.0" if sys.argv[3:] else "127.0.0.1", 0), H)
open(sys.argv[2] + ".tmp", "w").write(str(s.server_port)); os.rename(sys.argv[2] + ".tmp", sys.argv[2])
s.serve_forever()
PY
serve() { : >"$WORK/$1.log"; "$PY" -I "$WORK/stub.py" "$WORK/$1.log" "$WORK/$1.port" & PIDS+=($!); for _ in $(seq 1 200); do [ -s "$WORK/$1.port" ] && return 0; sleep 0.05; done; echo "FAIL: no stand-in server" >&2; exit 1; }
serve here; serve there
HERE="$(cat "$WORK/here.port")"; THERE="$(cat "$WORK/there.port")"

HOMEDIR="$WORK/home"; mkdir -p "$HOMEDIR/.k2" "$WORK/ws/.k2" "$WORK/tmp"
for f in heartbeat.token daemon.token; do printf '%s\n' "$OWNER" >"$HOMEDIR/.k2/$f"; done
printf '%s\n' "$HERE" >"$HOMEDIR/.k2/heartbeat.port"
printf '{"subdomain": "acme", "server_addr": "x", "more": [{"subdomain":"acme-two"}]}\n' >"$HOMEDIR/.k2/tunnel.json"
HOSTS="$HOMEDIR/.k2/owner-token-hosts"

OUT=""; ERR=""; RC=0
# run <words> [env…]: one command in a clean environment, no terminal.
run() {
    local words="$1"; shift
    : >"$WORK/here.log"; : >"$WORK/there.log"; RC=0
    # shellcheck disable=SC2086
    (cd "$WORK/ws" && env -i PATH="$PATH" HOME="$HOMEDIR" TMPDIR="$WORK/tmp" K2_PROJECT_PATH="$WORK/ws" K2_PLAIN_HTTP_OK=1 https_proxy=http://127.0.0.1:1 HTTPS_PROXY=http://127.0.0.1:1 "$@" "$CLI" $words >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
    OUT="$(cat "$WORK/out")"; ERR="$(cat "$WORK/err")"
}
# sent <here|there>: each real request's credential, O the owner's, - none, ? other.
sent() { "$PY" -I -c 'import json, sys
print("".join("O" if r["a"] == "Bearer " + sys.argv[2] else "-" if r["a"] == "-" else "?" for r in map(json.loads, open(sys.argv[1])) if r["p"] != "/boot-status"))' "$WORK/$1.log" "$OWNER"; }
# no_owner <here|there>: the owner token is nowhere in what came.
no_owner() { ! grep -qF "$OWNER" "$WORK/$1.log"; }
# want <label> <here> <there> <exit>
want() { if [ "$(sent here)/$(sent there)/$RC" = "$2/$3/$4" ]; then ok "$1"; else bad "$1: here '$(sent here)', there '$(sent there)', exit $RC (want '$2', '$3', $4): $ERR"; fi; }
nothing() { if [ ! -s "$WORK/here.log" ] && [ ! -s "$WORK/there.log" ]; then ok "$1: nothing sent at all"; else bad "$1: something was sent: $(cat "$WORK/here.log" "$WORK/there.log")"; fi; }

# Senders of each kind: the shell's curl and the embedded Python.
SENDERS=("activity" "preset list" "glossary")

echo "== 1. this computer as written, at the published port"
for h in 127.0.0.1 localhost LOCALHOST 127.0.0.1/ http://127.0.0.1 http://localhost; do
    for w in "${SENDERS[@]}"; do run "$w" K2_HOST="$h" K2_PORT="$HERE"; want "$h: $w" O "" 0; done
done
for w in "${SENDERS[@]}" "heartbeat wake"; do run "$w"; [ "$(sent here)" ] && [ -z "$(sent here | tr -d O)" ] && [ ! -s "$WORK/there.log" ] && ok "no setting: $w" || bad "no setting: $w: exit $RC: $ERR"; done

echo "== 1b. another port of this computer (a tunnel to another server, an App)"
for h in 127.0.0.1 localhost; do
    for w in "${SENDERS[@]}" "heartbeat wake"; do
        run "$w" K2_HOST="$h" K2_PORT="$THERE"
        [ "$RC" = 1 ] && [[ "$ERR" == *"no token for http://$h:$THERE, so nothing was sent"*"daemon allow-host http://$h:$THERE"* ]] && ok "$h: $w: the two lines" || bad "$h: $w: exit $RC: $ERR"
        nothing "$h, another port: $w"
    done
done
run activity K2_PORT="$THERE"; want "K2_PORT alone, another port" "" "" 1
printf 'http://127.0.0.1:%s\n' "$THERE" >"$HOSTS"
run activity K2_PORT="$THERE"; want "another port, allowed" "" O 0
rm -f "$HOSTS"
run activity K2_PORT="$THERE" K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN=sessB.passport99; [ "$(sent there)" = "?" ] && no_owner there && ok "another port, a passport: it goes as it is" || bad "another port, a passport: there '$(sent there)' exit $RC: $ERR"
DEAD="$("$PY" -I -c 'import socket
s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
for w in "${SENDERS[@]}" "heartbeat wake"; do run "$w" K2_PORT="$DEAD"; [ "$RC" = 1 ] && [[ "$ERR" == *"no token for http://127.0.0.1:$DEAD, so nothing was sent"*"use 127.0.0.1 and no K2_PORT."* ]] && ok "a port nothing listens at: $w: the lines" || bad "a dead port: $w: exit $RC: $ERR"; nothing "a port nothing listens at: $w"; done
run "agent list" K2_PORT="$DEAD" K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN=sessB.passport99; [ "$(sent here)" ] && ok "a session opened before the server moved finds the published port" || bad "a session with a dead port: exit $RC: $ERR"

echo "== 2. this computer's own name"
NAMES=(https://acme.k2.dev https://acme.k5.dev https://ACME.k2.dev/ Https://acme.k5.dev https://acme.k5.dev:443 acme-two.k2.dev)
PORTS=(443 443 443 443 "$HERE" 443)
LABELS=("its label" "its label in the other zone" "its label in capitals" "its label, Https://" "its label with a port of its own" "its second label")
LAN="$("$PY" -I -c 'import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.connect(("192.0.2.1", 9)); print(s.getsockname()[0])
except OSError:
    print("")')"
for i in "${!NAMES[@]}"; do
    for w in "${SENDERS[@]}"; do run "$w" K2_HOST="${NAMES[$i]}" K2_PORT="${PORTS[$i]}"; want "${LABELS[$i]}: $w goes to loopback" O "" 0; done
done
for h in "$(hostname)" "$(hostname | cut -d. -f1)" ${LAN:+"$LAN"} ::1 '[::1]' 127.0.0.2 https://127.0.0.1 ::0 0:0:0:0:0:0:0:0 00.0.0.0 ::; do
    run activity K2_HOST="$h" K2_PORT="$HERE"; want "$h is another address" "" "" 1; nothing "$h"
done
printf '1\n' >"$HOMEDIR/.k2/heartbeat.port"
run activity K2_HOST=https://acme.k2.dev K2_PORT=443
[ "$RC" = 1 ] && [[ "$ERR" == *"isn't running on this computer"* ]] && ok "not running here: said so" || bad "not running here: exit $RC: $ERR"
nothing "not running here"
printf '%s\n' "$HERE" >"$HOMEDIR/.k2/heartbeat.port"
for h in other.k2.dev acme.k2.dev.example acme.example xacme.k2.dev; do
    run activity K2_HOST="https://$h" K2_PORT=1
    [ "$RC" = 1 ] && [[ "$ERR" == *"no token for https://$h:1,"* ]] && ok "$h is not this computer" || bad "$h: exit $RC: $ERR"
done

echo "== 3. another address, no one to ask"
for w in "${SENDERS[@]}" "done" "agent list" "fed enable" "heartbeat wake" "sudo ls -h"; do
    run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE"
    [ "$RC" = 1 ] && [[ "$ERR" == *"no token for http://0.0.0.0:$THERE, so nothing was sent"*"daemon allow-host http://0.0.0.0:$THERE"* ]] && ok "$w: the two lines" || bad "$w: exit $RC: $ERR"
    nothing "$w"
done
run "daemon allow-host"; [ "$RC" = 0 ] && [[ "$OUT" == "No address is allowed"* ]] && ok "allow-host lists none" || bad "allow-host: $OUT $ERR"
run "daemon allow-host HTTP://0.0.0.0:$THERE/x"; [ "$RC" = 0 ] && [ "$(cat "$HOSTS")" = "http://0.0.0.0:$THERE" ] && ok "allow-host keeps scheme, host and port" || bad "allow-host: exit $RC: $OUT $ERR"
printf 'http://named.example\033[2K:1\nhttp://b.example:1\r\nx\n' >>"$HOSTS"; run "daemon allow-host"
[ "$OUT" = "http://0.0.0.0:$THERE"$'\n'"http://b.example:1" ] && ok "allow-host lists only what can be an address" || bad "allow-host lists: $(printf %q "$OUT")"
printf 'http://0.0.0.0:%s\n' "$THERE" >"$HOSTS"
mode="$("$PY" -I -c 'import os, sys; print(oct(os.stat(sys.argv[1]).st_mode & 0o777))' "$HOSTS")"
[ "$mode" = 0o600 ] && ok "the file is the person's alone" || bad "the file's mode is $mode"
for w in "${SENDERS[@]}"; do run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE"; want "allowed: $w" "" O 0; done
run activity K2_HOST=0.0.0.0 K2_PORT="$HERE"; want "another port of that host: not allowed" "" "" 1
run activity K2_HOST=https://0.0.0.0 K2_PORT="$THERE"; want "https of that host: not allowed" "" "" 1
run "daemon restart --host http://0.0.0.0:$THERE"; [ "$RC" = 2 ] && no_owner there && ok "restart --host: plain http to another address stays refused" || bad "restart --host: exit $RC: $ERR"
run "daemon restart --host https://acme.k2.dev"; want "restart --host with its own address: loopback" O "" 0
run "daemon restart --host https://other.k2.dev:1"; [ "$RC" = 1 ] && [[ "$ERR" == *"no token for https://other.k2.dev:1,"* ]] && ok "restart --host, another server: the lines" || bad "restart --host, another server: exit $RC: $ERR"

run "heartbeat wake" K2_HOST=0.0.0.0 K2_PORT="$THERE"; [ "$RC" = 1 ] && [[ "$ERR" == *"this computer's server only"* ]] && nothing "heartbeat wake, another server allowed" || bad "heartbeat wake, another server allowed: exit $RC: $ERR"

echo "== 3b. the scheme and the address are read once, and only plain ones"
run "daemon allow-host http://my_server.local:38471"; [ "$RC" = 0 ] && grep -qxF "http://my_server.local:38471" "$HOSTS" && ok "a name with an underscore" || bad "a name with an underscore: exit $RC: $ERR"
run "daemon allow-host --remove http://my_server.local:38471"; ! grep -q my_server "$HOSTS" && ok "and removed again" || bad "not removed: $ERR"
run activity K2_HOST=my_server.local K2_PORT=1; [ "$RC" = 1 ] && [[ "$ERR" == *"no token for http://my_server.local:1,"* ]] && ok "K2_HOST with an underscore: the usual two lines" || bad "K2_HOST with an underscore: exit $RC: $ERR"
run "daemon restart --host Https://0.0.0.0:$THERE"; [ "$RC" = 1 ] && [[ "$ERR" == *"no token for https://0.0.0.0:$THERE,"* ]] && ok "Https:// is https, not the allowed http" || bad "Https://: exit $RC: $ERR"
nothing "Https://"
run activity K2_HOST=Http://0.0.0.0 K2_PORT="$THERE"; want "Http:// is the allowed http" "" O 0
ESC="$(printf '\033')"; KEPT="$(cat "$HOSTS")"
i=0
for h in "gopher://0.0.0.0" "0.0.0.0"$'\n'"http://0.0.0.0:$THERE" "http://0.0.0.0:$THERE"$'\n'"x" "named.example"$'\r'"127.0.0.1" "named.example${ESC}[2K${ESC}[8m" "named.example"$'\a' "a b" "u@0.0.0.0" "127.0.0.1@0.0.0.0" '127.0.0.1\@0.0.0.0' "0.0.0.0?x" "0.0.0.0#x" "0.0.0.0%41" "0.0.0.0/x"; do
    i=$((i + 1))
    run activity K2_HOST="$h" K2_PORT="$THERE"
    shown="$(printf '%s' "$ERR" | LC_ALL=C tr -d '\n' | LC_ALL=C grep -c '[[:cntrl:]]' || true)"
    [ "$RC" = 1 ] && [[ "$ERR" == "Error: K2_HOST isn't an address "* ]] && [ "$(printf '%s\n' "$ERR" | wc -l | tr -d ' ')" = 1 ] && [ "$shown" = 0 ] && [[ "$ERR" != *named.example* ]] && ok "K2_HOST, odd text $i: one sentence, without the text" || bad "K2_HOST, odd text $i: exit $RC: $(printf %q "$ERR")"
    nothing "K2_HOST, odd text $i"
    RC=0; (env -i PATH="$PATH" HOME="$HOMEDIR" TMPDIR="$WORK/tmp" "$CLI" daemon allow-host "http://$h:1" >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
    [ "$RC" = 2 ] && [ "$(cat "$HOSTS")" = "$KEPT" ] && ok "allow-host, odd text $i: refused, the list as it was" || bad "allow-host, odd text $i: exit $RC: $(printf %q "$(cat "$HOSTS" "$WORK/err")")"
done

echo "== 3c. allow-host where no server runs (a container)"
mkdir -p "$WORK/empty"
RC=0; (env -i PATH="$PATH" HOME="$WORK/empty" TMPDIR="$WORK/tmp" "$CLI" daemon allow-host http://192.0.2.10:38471 >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
MADE="$(find "$WORK/empty" -name owner-token-hosts)"
[ "$RC" = 0 ] && [ "$(cat "$MADE" 2>/dev/null)" = "http://192.0.2.10:38471" ] && ok "allow-host without a server here" || bad "allow-host without a server here: exit $RC: $(cat "$WORK/err")"
mode="$("$PY" -I -c 'import os, sys; print(oct(os.stat(os.path.dirname(sys.argv[1])).st_mode & 0o777))' "$MADE")"; [ "$mode" = 0o700 ] && ok "the folder it made is the person's alone" || bad "the folder's mode is $mode"
RC=0; (env -i PATH="$PATH" HOME="$WORK/empty" TMPDIR="$WORK/tmp" K2_NO_OWNER_FALLBACK=1 "$CLI" daemon allow-host http://192.0.2.11:1 >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
[ "$RC" = 3 ] && ! grep -q 192.0.2.11 "$MADE" && ok "allow-host on a virtual desktop: refused" || bad "allow-host on a virtual desktop: exit $RC: $(cat "$WORK/err")"

echo "== 7a. a redirect, and the person's own curl settings"
printf 'location\nlocation-trusted\nheader = "X-Curlrc: 1"\n' >"$HOMEDIR/.curlrc"; mkdir -p "$WORK/curlhome"; cp "$HOMEDIR/.curlrc" "$WORK/curlhome/.curlrc"
for w in "${SENDERS[@]}"; do run "$w" CURL_HOME="$WORK/curlhome"; [ "$(sent here)" = O ] && ! grep -qi x-curlrc "$WORK/here.log" && ok "$w: no curlrc is read" || bad "$w: a curlrc was read: $(cat "$WORK/here.log")"; done
printf 'http://127.0.0.1:%s/cli/feed\n' "$HERE" >"$WORK/there.log.redirect"
for w in "${SENDERS[@]}"; do run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE"; [ "$(sent there)" = O ] && [ ! -s "$WORK/here.log" ] && ok "$w: no request follows a redirect" || bad "$w: after a redirect: here '$(cat "$WORK/here.log")', there '$(sent there)'"; done
rm -f "$WORK/there.log.redirect" "$HOMEDIR/.curlrc"

# A list that can't be read is no empty one.
[ "$(id -u)" != 0 ] || { echo "FAIL: run it as a user, root may read everything" >&2; exit 1; }
KEPT="$(cat "$HOSTS")"
for w in "daemon allow-host http://192.0.2.12:1" "daemon allow-host --remove http://0.0.0.0:$THERE"; do
    chmod 000 "$HOSTS"; run "$w"; chmod 600 "$HOSTS"
    [ "$RC" = 1 ] && [ -z "$OUT" ] && [[ "$ERR" == *"couldn't read $HOSTS"* ]] && ok "$w, a list it can't read: exit 1, and it says so" || bad "$w, a list it can't read: exit $RC: $OUT $ERR"
    [ "$(cat "$HOSTS")" = "$KEPT" ] && [ -z "$(find "$HOMEDIR/.k2" -name 'owner-token-hosts.*')" ] && ok "$w, a list it can't read: as it was" || bad "$w, a list it can't read: now $(tr '\n' ' ' <"$HOSTS")"
done
# A list that can't be written whole: files are limited to 40 KB here, the list
# is 100 KB (more than a pipe holds, so bash puts the text into a file on its
# way, as an older bash always does).
cp "$HOSTS" "$WORK/short"; for i in $(seq 1 2500); do printf 'http://many-%s.box.example.invalid:38471\n' "$i"; done >>"$HOSTS"; cp "$HOSTS" "$WORK/long"
for w in "daemon allow-host http://192.0.2.12:1" "daemon allow-host --remove http://0.0.0.0:$THERE"; do
    # shellcheck disable=SC2086
    RC=0; (trap '' XFSZ; ulimit -f 40; env -i PATH="$PATH" HOME="$HOMEDIR" TMPDIR="$WORK/tmp" "$CLI" $w >"$WORK/out" 2>"$WORK/err" </dev/null) || RC=$?
    [ "$RC" = 1 ] && grep -q "couldn't write $HOSTS" "$WORK/err" && ok "$w, no room for the list: exit 1, and it says so" || bad "$w, no room for the list: exit $RC: $(cat "$WORK/out" "$WORK/err")"
    cmp -s "$HOSTS" "$WORK/long" && [ -z "$(find "$HOMEDIR/.k2" -name 'owner-token-hosts.*')" ] && ok "$w, no room for the list: as it was" || bad "$w, no room for the list: now $(wc -l <"$HOSTS") lines"
    cp "$WORK/long" "$HOSTS"
done
cp "$WORK/short" "$HOSTS"
run "daemon allow-host --remove http://0.0.0.0:$THERE"; [ "$RC" = 0 ] && [ ! -s "$HOSTS" ] && ok "allow-host --remove" || bad "allow-host --remove: exit $RC: $OUT $ERR"
run activity K2_HOST=0.0.0.0 K2_PORT="$THERE"; want "removed: not allowed" "" "" 1
for w in "daemon allow-host nope:x" "daemon allow-host gopher://box.example" "daemon allow-host u@box.example" "daemon allow-host http://box.example?x" "daemon allow-host --remove" "daemon allow-host https://" "daemon allow-host a b" "daemon allow-host --x"; do run "$w"; [ "$RC" = 2 ] && [ ! -s "$HOSTS" ] && ok "$w: exit 2" || bad "$w: exit $RC: $OUT $ERR"; done
ln -s "$WORK/elsewhere" "$HOSTS.l"; rm -f "$HOSTS"; mv "$HOSTS.l" "$HOSTS"; printf 'http://0.0.0.0:%s\n' "$THERE" >"$WORK/elsewhere"
run activity K2_HOST=0.0.0.0 K2_PORT="$THERE"; want "a link in the file's place allows nothing" "" "" 1
rm -f "$HOSTS"

echo "== 4. a person at a terminal"
# asked <answer> <words>: the command with a terminal on every stream.
asked() {
    : >"$WORK/here.log"; : >"$WORK/there.log"
    RC=0; OUT="$(cd "$WORK/ws" && "$PY" -I - "$1" "$WORK/there.log" "$CLI" $2 <<PY
import os, pty, select, sys, time
answer, log, argv = sys.argv[1], sys.argv[2], sys.argv[3:]
env = {"PATH": os.environ["PATH"], "HOME": "$HOMEDIR", "TMPDIR": "$WORK/tmp", "K2_PROJECT_PATH": "$WORK/ws", "K2_PLAIN_HTTP_OK": "1", "K2_HOST": "0.0.0.0", "K2_PORT": "$THERE", "TERM": "dumb"}
pid, fd = pty.fork()
if pid == 0:
    os.execve(argv[0], argv, env)
seen, answered, end = b"", False, time.time() + 60
while time.time() < end:
    if select.select([fd], [], [], 0.2)[0]:
        try:
            b = os.read(fd, 4096)
        except OSError:
            break
        if not b:
            break
        seen += b
    if not answered and b"[y/N] " in seen:
        assert os.path.getsize(log) == 0, "something was sent before the answer"
        os.write(fd, answer.encode() + b"\n"); answered = True
_, st = os.waitpid(pid, 0)
sys.stdout.write("ASKED %d\n" % answered + seen.decode("utf-8", "replace"))
sys.exit(os.waitstatus_to_exitcode(st))
PY
)" || RC=$?
    ERR="$OUT"
}
for a in "" n nope; do asked "$a" activity; [[ "$OUT" == "ASKED 1"*"to http://0.0.0.0:$THERE? Only if it's the same server."* ]] && want "asked, '$a'" "" "" 1 || bad "asked, '$a': $OUT"; [ ! -s "$HOSTS" ] || bad "'$a' was kept as a yes"; done
asked y "preset list"; want "asked, 'y': the same command goes on" "" O 0
[ "$(cat "$HOSTS" 2>/dev/null)" = "http://0.0.0.0:$THERE" ] && ok "the yes is kept" || bad "the yes is not kept: $(cat "$HOSTS" 2>/dev/null)"
asked n activity; [[ "$OUT" == "ASKED 0"* ]] && want "asked once only" "" O 0 || bad "asked again: $OUT"

echo "== 5. an agent's session (the address is allowed by the person)"
P="sessB.passport99"
for w in "${SENDERS[@]}" "agent list" "fed status"; do
    run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE" K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN="$P"
    s="$(sent there)"; [ -n "$s" ] && [ -z "${s//\?/}" ] && no_owner there && no_owner here && ok "a passport: $w: the passport only" || bad "a passport: $w: there '$s' (exit $RC): $ERR"
done
for w in activity "agent list"; do
    run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE" K2_HOOK_SOCK="$WORK/no-socket"
    [ "$RC" != 0 ] && [[ "$ERR" != *"allow-host"* ]] && no_owner there && ok "no passport: $w: nothing of the owner's" || bad "no passport: $w: exit $RC: $ERR"
    nothing "no passport: $w"
done
run "daemon allow-host http://192.0.2.10:1" K2_HOOK_SOCK="$WORK/no-socket" K2_HOOK_TOKEN="$P"; [ "$RC" = 3 ] && ! grep -q 192.0.2.10 "$HOSTS" && ok "allow-host is a person's" || bad "allow-host in a session: exit $RC: $OUT $ERR"
rm -f "$HOSTS"

echo "== 6. a token given with the command"
for w in "${SENDERS[@]}"; do run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE" K2_HOOK_TOKEN=given-tok; want "$w: the given token" "" "?" 0; no_owner there || bad "$w: the owner token went too"; done
printf 'given-tok\n' >"$WORK/tok"
run "daemon restart --host http://127.0.0.1:$THERE --token given-tok"; want "restart --host --token" "" "?" 0
for w in "postal send x --to y --text z" "postal route x"; do run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE"; [ "$RC" != 0 ] && nothing "$w, another address, no token" || bad "$w: exit $RC: $ERR"; done

echo "== 7. nothing is asked"
for extra in "" "K2_HOOK_SOCK=$WORK/no-socket"; do
    for w in "activity --agent -h" "activity --agent --help" "preset list -h" "msg someone -h" "glossary -h"; do
        # shellcheck disable=SC2086
        run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE" $extra; no_owner there && no_owner here && ok "$w${extra:+, a session}: without the key" || bad "$w${extra:+, a session}: the key went: $(cat "$WORK/there.log")"
    done
    run "activity --agent -h" K2_HOST=$'x\ny' K2_PORT="$THERE" $extra; no_owner there && no_owner here && ok "no address, a help line${extra:+, a session}" || bad "no address, a help line: the key went"
done
run "activity --agent -h"; [ "$(sent here)" = O ] && ok "activity --agent -h on this computer: as before" || bad "activity --agent -h on this computer: '$(sent here)' exit $RC: $ERR"
run "daemon restart --host https://other.k2.dev:1" K2_HOOK_SOCK="$WORK/no-socket"; [ "$RC" != 0 ] && [[ "$ERR" != *allow-host* ]] && ok "restart --host in a session without a passport" || bad "restart --host in a session: exit $RC: $ERR"
nothing "restart --host in a session without a passport"
for w in "--help" "activity --help" "study errors" "version"; do run "$w" K2_HOST=0.0.0.0 K2_PORT="$THERE"; [ "$RC" = 0 ] && [[ "$ERR" != *"no token for"* ]] && no_owner there && ok "$w" || bad "$w: exit $RC: $ERR"; done
run "daemon status" K2_HOST=0.0.0.0 K2_PORT="$THERE"; [[ "$ERR" != *"no token for"* ]] && no_owner there && ok "daemon status is about this computer" || bad "daemon status: exit $RC: $ERR"

echo; echo "owner_token_hosts: $pass passed, $fail failed"
[ "$fail" = 0 ]
