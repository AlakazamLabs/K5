#!/usr/bin/env bash
# svc.sh: k5c-svc on a test box, run by root's node user (k2node), for the
# end-to-end cases (cases.py). Root, on a test box (setup.sh's rules).
#
#   svc.sh up HOST VER PORT   setup.sh config + image (test pins), then the service: binary, config,
#                             its grant key (the test grant key, 0600 k2node's), pepper, data dir,
#                             a transient unit as k2node on 127.0.0.1:PORT, open, one account and
#                             one token (into $TOKEN, 0600 $CLIENT's; never printed)
#   svc.sh start              start the unit again (after kill9)
#   svc.sh swap               stop, install $SRC_BIN again (a new build), start
#   svc.sh kill9              SIGKILL the service's process
#   svc.sh admin ARGS...      k5c-svc admin as k2node
#   svc.sh left [SECS]        nothing of a VM left (matrix.py leftovers), waiting up to SECS (30)
#   svc.sh ledger [RUN]       the service's records of each run as JSON lines: the run, its VM and its ledger rows
#   svc.sh vm VERB RUN [ARG]  act on the VM of a run that is running, from the host (left.py vm):
#                             kill SIGNAL its VMM, stop its unit, or squeeze its unit's memory limit to ARG
#   svc.sh root stop|start    stop root's executor (its socket starts it again when asked), or start it
#   svc.sh journal            the unit's log
#   svc.sh rootlog SINCE UNTIL  root's executor's log (k2-node-admin) between two times
#   svc.sh down HOST VER      stop the service, release what it left, remove it all, setup.sh unpin,
#                             and show nothing is left
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); P=$(dirname "$here")
ROOT=/opt/k5c-e2e UNIT=k5c-e2e USER_=k2node CLIENT=k5compute
CFG=$ROOT/etc/k5c.toml BIN=$ROOT/bin/k5c-svc
SRC_BIN=${SRC_BIN:-/opt/k5compute/e2e/bin/k5c-svc}
TOKEN=${TOKEN:-/opt/k5compute/e2e/token}
IMG=${IMG:-/opt/k5compute/img/repro}
py() { python3 -B "$here/left.py" "$@"; }
admin() { runuser -u "$USER_" -- "$BIN" admin --config "$CFG" "$@"; }
start() {
  systemctl reset-failed "$UNIT.service" 2>/dev/null || true
  systemd-run --quiet --unit="$UNIT" --uid="$USER_" --gid="$USER_" --collect -p Restart=no -p UMask=0077 \
    -p NoNewPrivileges=yes -p WorkingDirectory=/ "$BIN" serve --config "$CFG"
  for _ in $(seq 100); do
    if python3 -c "import socket,sys; socket.create_connection(('127.0.0.1', int(sys.argv[1])), 0.2)" "$(port)" 2>/dev/null; then
      echo "ok   $UNIT is up: pid $(systemctl show -P MainPID "$UNIT"), user $(ps -o user= -p "$(systemctl show -P MainPID "$UNIT")")"; return 0; fi
    systemctl is-active --quiet "$UNIT" || break
    sleep 0.1
  done
  echo "FAIL $UNIT didn't come up"; journalctl -u "$UNIT" --no-pager -n 30; return 1
}
port() { sed -n 's/^listen = "127.0.0.1:\([0-9]*\)"$/\1/p' "$CFG"; }
case ${1:-} in
up)
  host=$2 ver=$3 port=$4
  [ ! -e "$ROOT" ] || { echo "FAIL refused: $ROOT is there already (svc.sh down first)"; exit 1; }
  "$P/setup.sh" config "$host"
  "$P/setup.sh" image "$IMG" "$ver"
  install -d -o root -g root -m 0755 "$ROOT" "$ROOT/bin"
  install -o root -g root -m 0755 "$SRC_BIN" "$BIN"
  echo "k5c-svc: sha256 $(sha256sum < "$BIN" | cut -c1-64)"
  install -d -o "$USER_" -g "$USER_" -m 0700 "$ROOT/etc" "$ROOT/data"
  kid=$(cd "$P" && python3 -B -c 'import testpins; print(testpins.key("grant").kid)')
  pem=$(cd "$P" && python3 -B -c 'import testpins; print(testpins.key("grant").pem)')
  install -o "$USER_" -g "$USER_" -m 0600 "$pem" "$ROOT/etc/grant.pem"
  (umask 077; openssl rand -hex 32 > "$ROOT/etc/pepper"); chown "$USER_:$USER_" "$ROOT/etc/pepper"
  # 3 S VMs fit at once (4096 MiB + root's 128 each), never a 4th: the queue.
  cat > "$CFG" <<CONF
listen = "127.0.0.1:$port"
data_dir = "$ROOT/data"
executor_socket = "/run/k2-node-admin.sock"
host_id = "$host"
grant_key_file = "$ROOT/etc/grant.pem"
grant_kid = "$kid"
pepper_file = "$ROOT/etc/pepper"
image = "$ver"

[capacity]
# Room for three S VMs at root's overhead (4096 + 640 MiB each); an L never fits.
mem_mib = 14208
vcpus = 12
cpu_oversub = 2
vm_overhead_mib = 128

# A test box's disk is small: not the default's 64 GiB.
[limits]
min_free_bytes = 4294967296
CONF
  chown "$USER_:$USER_" "$CFG"; chmod 0600 "$CFG"
  ls -la "$ROOT/etc" "$ROOT/data"
  start
  admin open
  acct=$(admin account add --issuer e2e.test --id e2e-1)
  echo "account $acct"
  (umask 077; admin token mint --account "$acct" --expires-days 1 > "$ROOT/etc/token")
  install -o "$CLIENT" -g "$CLIENT" -m 0600 "$ROOT/etc/token" "$TOKEN"; rm -f "$ROOT/etc/token"
  echo "token: $TOKEN, $(stat -c '%U %a' "$TOKEN"), $(wc -c < "$TOKEN") bytes"
  admin token list;;
start) start;;
swap)
  # A new build, with no run going: stop, the new binary, start.
  systemctl stop "$UNIT"; install -o root -g root -m 0755 "$SRC_BIN" "$BIN"
  echo "k5c-svc: sha256 $(sha256sum < "$BIN" | cut -c1-64)"; start;;
kill9)
  pid=$(systemctl show -P MainPID "$UNIT"); [ "$pid" != 0 ] || { echo "FAIL no service process"; exit 1; }
  kill -KILL "$pid"; echo "killed pid $pid with SIGKILL"
  for _ in $(seq 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  ! kill -0 "$pid" 2>/dev/null && echo "ok   pid $pid is gone";;
admin) shift; admin "$@";;
left) py left "${2:-30}";;
ledger|vm) py "$@";;
root)
  case $2 in stop) systemctl stop k2-node-admin.service 2>&1 | grep -v "can still be activated\|socket$" || true;; start) systemctl start k2-node-admin.service;; esac
  echo "k2-node-admin: $(systemctl show -P ActiveState k2-node-admin.service)";;
journal) journalctl -u "$UNIT" --no-pager -o short-iso;;
rootlog) journalctl -u k2-node-admin --no-pager -o short-iso --since "$2" --until "$3";;
down)
  host=$2 ver=$3 bad=0; trap '' HUP INT TERM
  if systemctl is-active --quiet "$UNIT"; then systemctl stop "$UNIT"; fi
  systemctl reset-failed "$UNIT.service" 2>/dev/null || true
  # A VM the stopped service still held: stopped and released as it would.
  py release || bad=1
  rm -rf "$ROOT"; rm -f "$TOKEN"
  "$P/setup.sh" unpin "$host" "$ver" || bad=1
  py left 60 || bad=1
  py gone || bad=1
  exit $bad;;
*) sed -n '2,23p' "$0"; exit 2;;
esac
