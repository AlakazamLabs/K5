#!/usr/bin/env bash
# `k2 daemon …` with K2_HOST set never does to one computer what was meant
# for another (_daemon_only_here).
#
#   1. status and log are about this computer: with nothing else named they
#      work as before.
#   2. Every form, status and log too, works on this computer only: with another address named,
#      allowed (k2 daemon allow-host) or not: exit 1, one line, nothing sent,
#      nothing changed here (no stop intent, no service call).
#   3. This computer under another name: it goes to loopback, with the port in
#      heartbeat.port.
#   4. A token given with the command changes nothing of that.
#
# Every service manager is a stand-in (_daemon_stand_ins.sh): no row can touch
# a real service. 0.0.0.0 reaches the stub and is no address of this computer.
# Run with: bash tests/cli/daemon_named_address.sh
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
. "$SCRIPT_DIR/_daemon_stand_ins.sh"
BINARY=0
[ "$K2" = "$CLI_BASH_SOURCE" ] || BINARY=1
ds_setup

OWNER="owner-disk-5151"
NAMED="http://0.0.0.0:$DS_PORT"
# fresh: ds_reset with the owner token and a published port on disk.
fresh() {
    ds_reset
    printf '%s\n' "$OWNER" | tee "$DS_K2HOME/daemon.token" >"$DS_K2HOME/heartbeat.token"
    printf '1\n' >"$DS_K2HOME/heartbeat.port"
    printf '{"subdomain": "acme"}\n' >"$DS_K2HOME/tunnel.json"
    rm -f "$DS_K2HOME/owner-token-hosts"
    export DS_CONN="K2_HOST=0.0.0.0 K2_PORT=$DS_PORT K2_PLAIN_HTTP_OK=1 https_proxy=http://127.0.0.1:1"
}
allow() { printf '%s\n' "$NAMED" >"$DS_K2HOME/owner-token-hosts"; }
# acted: the service calls that change something.
acted() { ds_calls | grep -E '(stop|restart|start|kickstart|load|unload|disable)( |$)' || true; }
intent() { [ -e "$DS_K2HOME/run/stop-intent.json" ] && echo yes || echo no; }
sent() { grep -v ' /boot-status' "$DS_REQS" | awk '{print $1" "$2}' | tr '\n' ';'; }
# The binary knows its own system: a row of the other one is bash's alone.
here="$(uname -s)"
can() { [ "$BINARY" = 0 ] || [ "$here" = "$1" ]; }

echo "== 1. status and log: about this computer, and only with nothing else named"
for v in "" status "status --json" "log --tail 1"; do
    fresh
    export DS_CONN="K2_PORT=1"
    # shellcheck disable=SC2086
    ds_run $v
    eq "daemon $v, nothing else named: exit" "$RC" 0
    case "$ERR" in *"another server"*) bad "daemon $v, nothing else named: $ERR" ;; *) ok "daemon $v, nothing else named: no refusal" ;; esac
done

FORMS=("status" "log --tail 1" "restart --sessions" "survive" "survive status" "survive off" "host-restart" "host-restart status" "stop" "stop --keep-agents" "restart" "restart --wait" "start" "uninstall --yes" "install --dry-run")
# as KIND: this computer has that kind of service (a stand-in's).
SVC=("no service"); can Linux && SVC+=("a unit"); can Darwin && SVC+=("a Mac")
as() { case "$1" in "a unit") ds_unit user active enabled ;; "a Mac") ds_mac ;; esac; }

echo "== 2. another address, allowed or not, with a token or without"
for f in "${FORMS[@]}"; do for k in "${SVC[@]}"; do for how in "" allowed given; do
    fresh; as "$k"
    case "$how" in allowed) allow ;; given) export DS_CONN="$DS_CONN K2_HOOK_TOKEN=given" ;; esac
    # shellcheck disable=SC2086
    ds_run $f
    row="$f, $k${how:+, $how}"
    eq "$row: exit" "$RC" 1
    eq "$row: the line" "$ERR" "Error: K2_HOST or K2_PORT names another server ($NAMED), and $BRAND_CLI daemon ${f%% *} works on this computer only, so nothing was done. For this computer, run it without them."
    eq "$row: nothing sent, nothing done here" "$(cat "$DS_REQS")$(acted)/$(intent)" "/no"
done; done; done

for f in "install --version" "install --what"; do
    fresh
    # shellcheck disable=SC2086
    ds_run $f
    case "$RC/$ERR" in 2/*"another server"*) bad "$f: $ERR" ;; 2/*) ok "$f: the usage error comes first" ;; *) bad "$f: exit $RC: $ERR" ;; esac
done

echo "== 3. this computer under another name"
for f in "restart --sessions" "survive status"; do
    fresh; printf '%s\n' "$DS_PORT" >"$DS_K2HOME/heartbeat.port"
    export DS_CONN="K2_HOST=https://acme.k2.dev K2_PORT=443 https_proxy=http://127.0.0.1:1"
    printf '{"restarting":true,"terminal":{"ptyd":"on"}}' >"$DS_WORK/reply"
    # shellcheck disable=SC2086
    ds_run $f
    eq "$f, this computer's label: exit" "$RC" 0
    case "$(sent)" in "") bad "$f, this computer's label: nothing sent: $ERR" ;; *) ok "$f, this computer's label: it goes to loopback" ;; esac
done

echo "== 4. a given token, this computer named as it is"
fresh; printf '%s\n' "$DS_PORT" >"$DS_K2HOME/heartbeat.port"
export DS_CONN="K2_PORT=$DS_PORT K2_HOOK_TOKEN=given-tok"
printf '{"restarting":true}' >"$DS_WORK/reply"
ds_run restart --sessions
eq "restart --sessions, a given token: exit" "$RC" 0
eq "restart --sessions, a given token: it alone" "$(sort -u "$DS_AUTH")" "Bearer given-tok"

echo; echo "daemon_named_address: $pass passed, $fail failed"
[ "$fail" = 0 ]
