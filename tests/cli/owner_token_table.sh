#!/usr/bin/env bash
# Where a run goes, and with which token: owner_token_table.tsv, one row a
# case, on the program under test. scripts/cli-parity.sh runs it on the shell
# CLI and on the k5 program, so the two decide every row alike.
#
# Two listeners stand at the published port on [::1] and 127.0.0.2, where the
# system has those addresses: only a row that names one may reach it (it isn't
# run where the listener can't be). No row's question about the server
# (/boot-status) may have a token in it.
#
# Every row has a home of its own. The service managers are stand-ins
# (_daemon_stand_ins.sh), and nothing leaves this computer: every proxy is a
# dead port.
# Run with: bash tests/cli/owner_token_table.sh
# cli-parity-timeout: 900
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
. "$SCRIPT_DIR/_daemon_stand_ins.sh"
ds_setup
ds_guard
W="$DS_WORK/table"; mkdir -p "$W"
cat >"$W/servers.py" <<'PY'
import hashlib, json, os, socket, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
w = sys.argv[1]
LISTS = {"/cli/agents/list": [], "/cli/inbox/list": [], "/rest/v1/subdomains": [{"label": "acme", "tunnel_token": "tun-tok-table-6620"}]}
def server(name, port=0):
    class H(BaseHTTPRequestHandler):
        def _any(self):
            data = self.rfile.read(int(self.headers.get("Content-Length") or 0))
            with open(w + "/" + name + ".body", "ab") as f: f.write(data + b"\n")
            path, auth = self.path.split("?")[0], self.headers.get("Authorization") or "-"
            mode = open(w + "/" + name + ".mode").read().strip()
            with open(w + "/" + name + ".log", "a") as f:
                f.write("%s\t%s\n" % ("ask" if path == "/boot-status" else "request", auth))
            code = {"redirect": 302, "fail": 500}.get(mode, 200)
            if mode == "other":
                body = b"<html>another server</html>"
            elif path == "/boot-status":
                body = json.dumps({"view": "public", "phase": mode if mode in ("starting", "error") else "ready", "protocol": 1}, separators=(",", ":")).encode()
            else:
                body = json.dumps(LISTS.get(path, {"ok": True, "feed": [], "stopping": True, "restarting": True}), separators=(",", ":")).encode()
            self.send_response(code)
            if code == 302: self.send_header("Location", "/elsewhere")
            self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
        do_GET = do_POST = _any
        def log_message(self, *a): pass
    s = ThreadingHTTPServer(("127.0.0.1", port), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_port
def silent(family, host, port):
    s = socket.socket(family, socket.SOCK_STREAM)
    try:
        s.bind((host, port)); s.listen(8)
    except OSError:
        return
    with open(w + "/beside", "a") as f: f.write(host + " ")
    def run():
        while True:
            c, _ = s.accept()
            with open(w + "/beside.log", "a") as f: f.write(host + "\n")
            c.close()
    threading.Thread(target=run, daemon=True).start()
here, there = server("here"), server("there")
silent(socket.AF_INET6, "::1", here); silent(socket.AF_INET, "127.0.0.2", here)
with open(w + "/ports.tmp", "w") as f: f.write("%d %d\n" % (here, there))
os.rename(w + "/ports.tmp", w + "/ports")
threading.Event().wait()
PY
for n in here there; do echo k2 >"$W/$n.mode"; : >"$W/$n.log"; done
: >"$W/beside"; : >"$W/beside.log"
python3 -I "$W/servers.py" "$W" &
SERVERS=$!
trap 'kill "$SERVERS" 2>/dev/null || true; wait "$SERVERS" 2>/dev/null || true; ds_cleanup' EXIT
for _ in $(seq 1 200); do [ -s "$W/ports" ] && break; sleep 0.05; done
read -r HERE THERE <"$W/ports"
echo "beside it at the published port: $(cat "$W/beside")"
# Below every system's range for a port given out: nothing gets it.
DEAD=1
OWNER=owner-tok-table-3391 GIVEN=given-tok-table-5512 PASSPORT=sessT.passport7713
FINGERPRINT="$(python3 -I -c 'import hashlib; print(hashlib.sha256(b"tunnel-tok").hexdigest())')"
fill() { local t="$1"; t="${t//\{here\}/$HERE}"; t="${t//\{there\}/$THERE}"; t="${t//\{dead\}/$DEAD}"; t="${t//\{hostname\}/$HOSTNAME_HERE}"; t="${t//\{given\}/$GIVEN}"; printf '%s' "$t"; }
HOSTNAME_HERE="$(hostname | tr '[:upper:]' '[:lower:]')"
SYS="$(uname -s)"

rows=0
while IFS=$'\t' read -r name host port token allowed here verb to with want says more; do
    case "$name" in ""|"#"*) continue ;; esac
    rows=$((rows + 1))
    names_owner="$FINGERPRINT"
    case " $more " in *" names=another "*) names_owner=0000 ;; esac
    if [ "$to" = beside ]; then
        want_beside="${host#\[}"; want_beside="${want_beside%\]}"
        case " $(cat "$W/beside")" in *" $want_beside "*) ;; *) echo "  (not run here, no listener on $want_beside: $name)"; continue ;; esac
    fi
    ds_reset
    rm -rf "$DS_K2HOME"; mkdir -p "$DS_K2HOME"
    if [ "$SYS" = Darwin ]; then ds_mac; else ds_unit user active enabled; fi
    printf '%s\n' "$OWNER" | tee "$DS_K2HOME/daemon.token" >"$DS_K2HOME/heartbeat.token"
    case "$here" in
        none) ;;
        closed) echo "$DEAD" | tee "$DS_K2HOME/daemon.port" >"$DS_K2HOME/heartbeat.port" ;;
        *) echo "$HERE" | tee "$DS_K2HOME/daemon.port" >"$DS_K2HOME/heartbeat.port"; echo "$here" >"$W/here.mode" ;;
    esac
    printf '{"subdomain": "acme", "token": "tunnel-tok"}\n' >"$DS_K2HOME/tunnel.json"
    printf '{"v": 1, "owner": "%s", "names": [{"zone": "box.example", "fqdn": "acme.box.example"}]}\n' "$names_owner" >"$DS_K2HOME/tunnel-names.json"
    [ "$allowed" = - ] || printf '%s\n' "$(fill "$allowed")" >"$DS_K2HOME/owner-token-hosts"
    : >"$W/here.log"; : >"$W/there.log"; : >"$W/beside.log"; : >"$W/here.body"; : >"$W/there.body"
    envs=()
    [ "$host" = - ] || envs+=(K2_HOST="$(fill "$host")")
    [ "$port" = - ] || envs+=(K2_PORT="$(fill "$port")")
    case "$token" in
        given) envs+=(K2_HOOK_TOKEN="$GIVEN") ;;
        session|named)
            envs+=(K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$W/no-socket" K2_AGENT_NAME=ada)
            if [ "$token" = named ]; then envs+=(K2SO_PORT="$HERE"); elif [ "$port" != - ]; then envs+=(K2SO_PORT="$(fill "$port")"); fi ;;
    esac
    : >"$W/stdin"
    for word in $more; do
        case "$word" in
            -|names=*) ;;
            stdin=given) printf '%s\n' "$GIVEN" >"$W/stdin" ;;
            *) envs+=("$(fill "$word")") ;;
        esac
    done
    read -r -a words <<<"$(fill "$verb")"
    mkdir -p "$W/ws/.k2"
    rc=0
    (cd "$W/ws" && env -i HOME="$DS_HOME" PATH="$DS_PATH" TMPDIR="$DS_WORK/tmp" LC_ALL=C K2_PROJECT_PATH="$W/ws" K2_PLAIN_HTTP_OK=1 \
        http_proxy=http://127.0.0.1:1 https_proxy=http://127.0.0.1:1 HTTPS_PROXY=http://127.0.0.1:1 ALL_PROXY=http://127.0.0.1:1 \
        ${envs[@]+"${envs[@]}"} "$K2" "${words[@]}" >"$W/out" 2>"$W/err" <"$W/stdin") || rc=$?
    got_to="" got_with=""
    for s in here there; do
        if grep -q '^request' "$W/$s.log"; then
            got_to="$got_to$s "
            got_with="$got_with$(awk -F'\t' -v o="Bearer $OWNER" -v g="Bearer $GIVEN" -v p="Bearer $PASSPORT" '$1 == "request" { print ($2 == o) ? "owner" : ($2 == g) ? "given" : ($2 == p) ? "passport" : $2 }' "$W/$s.log" | sort -u | tr '\n' ' ')"
        fi
    done
    if ds_calls | grep -qE '(stop|restart|start|kickstart|load|unload|disable|enable)( |$)'; then got_to="${got_to}service "; fi
    if [ -s "$W/beside.log" ]; then got_to="${got_to}beside "; fi
    got_to="${got_to:-nobody }"; got_with="${got_with:--}"
    why=""
    [ "${got_to% }" = "$to" ] || why="it went to ${got_to% }, want $to; "
    [ "${got_with% }" = "$with" ] || why="${why}with ${got_with% }, want $with; "
    case "$want" in \*) ;; !) [ "$rc" != 0 ] || why="${why}exit 0; " ;; *) [ "$rc" = "$want" ] || why="${why}exit $rc, want $want; " ;; esac
    [ "$says" = - ] || cat "$W/err" "$W/out" | grep -qF -- "$(fill "$says")" || why="${why}it doesn't say '$(fill "$says")'; "
    case "$here" in k2|starting|error) ;; *) if grep -q "tun-tok-table-6620" "$W/here.body"; then why="${why}the tunnel token went to what answers at the published port; "; fi ;; esac
    [ ! -e "$DS_K2HOME/run/stop-intent.json" ] || [ "$to" = service ] || why="${why}a note that the server is being stopped was written; "
    if awk -F'\t' '$1 == "ask" && $2 != "-" { found = 1 } END { exit !found }' "$W/here.log" "$W/there.log"; then why="${why}/boot-status was asked with a token; "; fi
    if [ -z "$why" ]; then ok "$name"; else bad "$name: $why$(head -c 300 "$W/err" | tr '\n' ' ')"; fi
done <"$SCRIPT_DIR/owner_token_table.tsv"
[ "$rows" -ge 100 ] || bad "only $rows rows in the table"

echo; echo "owner_token_table: $pass passed, $fail failed"
[ "$fail" = 0 ]
