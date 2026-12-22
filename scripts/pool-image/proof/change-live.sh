#!/usr/bin/env bash
# change-live.sh HOST_ID IMAGE_DIR VER LIBTEST OTHER_NODE: what changes under
# running VMs (root; a test box with world.sh's k5up up). OTHER_NODE is the
# k2-node the box is put back to and forward again from: a released one.
# Sections (ONLY="nft back stall probe nonft quota netns" picks some):
#   nft    beside a VM with traffic, root's nft replaced by another copy, by one
#          of another version, and gone for a second: only root's service sees
#          it, by a bind mount in its unit; the box's own nft stays as it is
#   back   the lease file this k2-node writes, read by OTHER_NODE, and again
#   stall  a jailer that never forks, and won't stop when told
#   probe  a kernel that can't flush conntrack by mark
#   nonft  root with no nft, and with one whose kernel takes no arp table:
#          only root's service sees it, by a bind mount in its unit
#   quota  the root-only quota test on the data volume
#   netns  the VMM's network namespace
# Config, image and network as setup.sh makes them; all put back at the end.
set -uo pipefail
[ $# = 5 ] || { sed -n '2,16p' "$0"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd); host=$1 img=$2 ver=$3 lt=$4 other=$5; export STATE=${STATE:-/root/k5-proof} LIVE_HOST=$host LIVE_IMAGE=$ver
DATA=$(cd "$here" && python3 -B -c 'import testpins; print(testpins.data_dir())')
NODE=/usr/local/libexec/k2-node CFG=/etc/k2-node/jobs.toml bad=0; vms=()
on() { [ -z "${ONLY:-}" ] || [[ " $ONLY " == *" $1 "* ]]; }
row() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; bad=1; fi; [ -z "${3:-}" ] || echo "     $3"; }
say() { echo; echo "## $*"; }
restart() { systemctl restart k2-node-admin.service; sleep 1.5; }
node() { install -m 0755 -o root -g root "$1" $NODE.new && mv $NODE.new $NODE; restart; }
cursor() { journalctl -u k2-node-admin -n 0 --show-cursor -o cat --no-pager | sed -n 's/^-- cursor: //p'; }
since() { journalctl -u k2-node-admin --after-cursor "$1" --no-pager -o cat | sed 's/^\[k2-node [0-9]*\] admin executor: //'; }
put() { python3 -B -c "import sys; sys.path.insert(0,'$here'); import testpins; testpins.put(sys.stdin.read())"; }
ready() { python3 -B "$here/rootplay.py" ready | python3 -c 'import json,sys; m=json.load(sys.stdin)["microvm"]; print("public" in m["networks"], m.get("net_why") or m.get("why") or "")'; }
ask() { python3 -B -c "import json,sys,time; sys.path.insert(0,'$here'); import rootplay as r
own=dict(key='$2',account='acct-k5c-test',ws_key='0123456789abcdef'); t=time.time(); a=r.ask({'do':'$1',**({'key':'$2'} if '$1'=='vm_status' else own)}); print(round(time.time()-t,1), json.dumps(a))"; }
rel() { ask vm_stop "$1" > /dev/null; for _ in $(seq 200); do ask vm_release "$1" | grep -q stopping || return 0; sleep 0.1; done; return 1; }
vm() { # NETWORK TIMEOUT argv...
  VMO=$W/vm.$RANDOM; python3 -B "$here/livevm.py" "$1" "$2" -- "${@:3}" > "$VMO" 2>&1 & VMP=$!; vms+=($VMP)
  for _ in $(seq 600); do grep -q '^READY\|^NOT READY\|Refused\|Error' "$VMO" && break; sleep 0.1; done
  VMK=$(sed -n 's/^KEY //p' "$VMO"); grep -q '^READY' "$VMO"; }
done_vm() { while kill -0 $VMP 2>/dev/null; do sleep 0.1; done; grep -q '"code": 0' "$VMO" && grep -q '^RELEASED' "$VMO"; }
DROP=/run/systemd/system/k2-node-admin.service.d SEEN=/usr/local/libexec/k2-vm/proof-nft
sees() { # FILE: root's service finds it at /usr/sbin/nft; none: the box's own
  rm -f $DROP/k5proof.conf; [ $# = 0 ] || { mkdir -p $DROP; printf '[Service]\nBindReadOnlyPaths=%s:/usr/sbin/nft\n' "$1" > $DROP/k5proof.conf; }
  rmdir $DROP 2>/dev/null; systemctl daemon-reload; restart; }
finish() {
  trap '' HUP INT TERM; trap - EXIT
  # The box's own module rules, before root starts and loads what it needs.
  rm -f /etc/modprobe.d/k5proof.conf
  # Root up (probe stops it) and seeing the box's own nft, before anything is released.
  systemctl start k2-node-admin.socket k2-node-admin.service
  [ ! -e $DROP/k5proof.conf ] || sees; rm -rf $SEEN
  # livevm.py stops and releases its VM on TERM.
  # Only those still this shell's children: a PID that ended may be another's now.
  live=" $(jobs -p | tr '\n' ' ') "; for p in "${vms[@]}"; do [[ $live != *" $p "* ]] || kill -TERM "$p" 2>/dev/null; done; wait 2>/dev/null
  rm -rf /usr/local/libexec/k2-vm/jailer-stall "$DATA/k5vmq"
  cmp -s $W/this $NODE || node $W/this; cmp -s $W/this $NODE || { echo "FAIL $NODE isn't put back as it was"; bad=1; }
  say "put back: clear, net-off, unpin"
  "$here/setup.sh" clear || { echo "FAIL clear"; bad=1; }
  [ ! -d "$STATE/net" ] || "$here/setup.sh" net-off || { echo "FAIL net-off"; bad=1; }
  "$here/setup.sh" unpin "$host" "$ver" | grep -E '^(ok|FAIL)' || bad=1
  rm -rf "$W"; echo; echo "== change-live: $bad"; exit $bad
}
echo "== $(date -u +%FT%TZ) $(uname -nr) k2-node $(sha256sum < $NODE | cut -c1-16), the other $(sha256sum < "$other" | cut -c1-16)"
exec 9> /run/k5-proof.lock; flock -n 9 || { echo "FAIL refused: another proof is going"; exit 1; }
python3 -B "$here/testpins.py" check "$host" || exit 1
ip -d link show dev k5up 2>/dev/null | grep -q 'link-netns k5world' && ip -4 route get 1.2.3.4 | grep -q ' dev k5up ' || { echo "FAIL refused: no k5up into k5world (world.sh up): the traffic here is for this box only"; exit 1; }
# The k2-node the box is put back to at the end.
W=$(mktemp -d) && cp -a $NODE $W/this || { echo "FAIL a copy of $NODE"; [ -z "${W:-}" ] || rm -rf "$W"; exit 1; }
trap finish EXIT; trap 'echo "FAIL cut off"; bad=1; exit 1' HUP INT TERM
"$here/setup.sh" config "$host" > /dev/null && "$here/setup.sh" image "$img" "$ver" > /dev/null || { echo "FAIL config or image"; bad=1; exit 1; }
"$here/setup.sh" net-on k5up 203.0.113.10 203.0.113.0/24 > /dev/null || { echo "FAIL net-on"; bad=1; exit 1; }
row $([ "$(ready | cut -d' ' -f1)" = True ]; echo $?) "public is offered on k5up" "$(ready)"
LOOP='while :; do timeout 2 bash -c "exec 3<>/dev/tcp/1.2.3.4/5002" && echo ok || echo LOST; sleep 0.1; done'

if on nft; then
say "root's nft replaced beside a VM with traffic: nothing closes"
# Root's service alone sees the proof's wrapper at /usr/sbin/nft (sees): it
# logs each call and runs what $SEEN/cur points at. Each phase points it
# elsewhere, as an upgrade replaces the file; the box's own nft stays.
mkdir -p $SEEN; cp -p /usr/sbin/nft $SEEN/real; ln -sfn real $SEEN/cur; : > $SEEN/calls
printf '#!/bin/bash\necho "$*" >> %s/calls\nexec %s/cur "$@"\n' $SEEN $SEEN > $SEEN/nft
printf '#!/bin/bash\n%s/real "$@" | sed "s/\\"version\\": \\"[0-9.]*\\"/\\"version\\": \\"9.9.9\\"/"; exit ${PIPESTATUS[0]}\n' $SEEN > $SEEN/v999
chmod 755 $SEEN/nft $SEEN/v999
point() { ln -sfn "$1" $SEEN/cur.new && mv -T $SEEN/cur.new $SEEN/cur; }
h0=$(sha256sum < /usr/sbin/nft | cut -c1-64); sees $SEEN/nft
hr=$(nsenter -t "$(systemctl show -P MainPID k2-node-admin.service)" -m -- sha256sum /usr/sbin/nft | cut -c1-64); hb=$(sha256sum < /usr/sbin/nft | cut -c1-64)
row $([ -n "$hr" ] && [ "$hr" = "$(sha256sum < $SEEN/nft | cut -c1-64)" ] && [ "$hb" = "$h0" ] && [ "$hr" != "$hb" ]; echo $?) "root's service sees the wrapper as /usr/sbin/nft (${hr:0:16}), the box its own unchanged (${hb:0:16})"
vm public 600 bash -c "$LOOP" || row 1 "the VM came up" "$(cat $VMO)"; sleep 2
# Each phase: root ran nft during it, the VM's connections went on (none made
# is no proof), none were lost, and the watch never closed.
made() { grep -c '^ok' $VMO; }; calls() { wc -l < $SEEN/calls; }
phase() { # NAME, then what the phase does
  local c0 k0 n0 l k n; c0=$(cursor) k0=$(made) n0=$(calls); eval "$2"; l=$(since "$c0") k=$(made) n=$(calls)
  row $([ -n "$c0" ] && [ "$k" -gt "$k0" ] && [ "$n" -gt "$n0" ] && ! grep -q CLOSED <<<"$l" && ! grep -q LOST $VMO; echo $?) \
    "$1: root ran nft $((n - n0)) times; $(grep -c CLOSED <<<"$l") closings, $((k - k0)) connections made, $(grep -c LOST $VMO) lost" "$(grep -m2 . <<<"$l")"; }
phase "another copy of the same nft, as a reinstall leaves it" "cp -p $SEEN/real $SEEN/again; point again; sleep 7"
phase "an nft of another version" "point v999; sleep 8"
phase "no nft at all for a second, then the box's own" "point gone; sleep 1; point real; sleep 7"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$VMK"; sees; rm -rf $SEEN
fi

if on back; then
say "The lease file across a change of k2-node"
F=/var/lib/k2-node-admin/vm-leases.json
fields() { python3 -c "import json; f=json.load(open('$F')); print(len(f['leases']), 'leases, fields:', *sorted({k for l in f['leases'].values() for k in l}))"; }
vm public 60 true; row $(done_vm; echo $?) "this k2-node ran and released a VM" "$(fields)"
vm none 300 sleep 200; lk=$VMK lp=$VMP
node "$other"; echo "     the other k2-node: $(python3 -B "$here/rootplay.py" ready | tr -d ' \n' | cut -c1-120)"
vm none 60 true; row $(done_vm; echo $?) "the other k2-node reads the file and runs a VM" "$(tail -n1 $VMO)"
row $(grep -q '"loaded": *true' <<<"$(ask vm_status "$lk")" && kill -0 $lp; echo $?) "and a VM this one started still runs under it"
node $W/this; vm public 60 true; row $(done_vm; echo $?) "forward again: this one reads the file and runs a VM" "$(fields)"
kill -TERM $lp; wait $lp 2>/dev/null; row $(rel "$lk"; echo $?) "and releases the VM that ran through both changes"
fi

if on stall; then
say "A jailer that never forks and ignores a stop"
vm none 300 sleep 250; k=$VMK kp=$VMP; was=$(cat $CFG)
printf '#!/bin/bash\ntrap "" TERM\nwhile :; do sleep 1; done\n' > /usr/local/libexec/k2-vm/jailer-stall; chmod 755 /usr/local/libexec/k2-vm/jailer-stall
sed 's|^jailer = .*|jailer = "/usr/local/libexec/k2-vm/jailer-stall"|' <<<"$was" | put; t0=$(date +%s.%N)
# The start with the stalling jailer must be the one refused: its config in place, no READY, a refusal.
grep -qx 'jailer = "/usr/local/libexec/k2-vm/jailer-stall"' $CFG && js=named || js="NOT named"
python3 -B "$here/livevm.py" none 60 -- true > $W/stall 2>&1 & s=$!; vms+=($s); sleep 2; o=$(ask vm_release "$k"); wait $s; t=$(python3 -c "import time; print(round(time.time()-$t0,1))"); put <<<"$was"
row $([ "$js" = named ] && ! grep -q '^READY' $W/stall && grep -q 'Refused' $W/stall && python3 -c "import sys; sys.exit(not $t < 28)"; echo $?) "the start is given up after $t s (jobs.toml: the stalling jailer $js)" "$(grep -m1 -o 'start k2vm.*' $W/stall || grep -m1 -E 'Refused:|Error' $W/stall | cut -c1-160)"
row $(python3 -c "import sys; sys.exit(not ${o%% *} < 28)"; echo $?) "another VM's release, asked meanwhile, was answered in ${o%% *} s"
row $([ "$(systemctl list-units --all --plain --no-legend 'k2vm-*' | grep -vc "$k")" = 0 ] && ! pgrep -f jailer-stall > /dev/null; echo $?) "nothing of the stalled VM is left"
kill -TERM $kp 2>/dev/null; wait $kp 2>/dev/null; rel "$k"; rm /usr/local/libexec/k2-vm/jailer-stall
fi

if on probe; then
say "A kernel that can't flush conntrack by mark"
echo 'install nf_conntrack_netlink /bin/false' > /etc/modprobe.d/k5proof.conf; systemctl stop k2-node-admin.socket k2-node-admin.service; rmmod nf_conntrack_netlink
systemctl start k2-node-admin.socket; sleep 1.5; r=$(ready); row $(grep -q "^False.*flows couldn't be removed" <<<"$r"; echo $?) "public isn't offered, and Ready says why" "$r"
rm /etc/modprobe.d/k5proof.conf; r=$(ready); row $([ "${r%% *}" = True ]; echo $?) "with the module back, it is" "$r"
fi

if on nonft; then
none_ok() { # WHAT: a VM without a network, started before, goes; a new one runs and goes
  local t0=$(date +%s.%N) t; kill -TERM $kp; wait $kp 2>/dev/null; rel "$k"; local rc=$?; t=$(python3 -c "import time; print(round(time.time()-$t0,1))")
  row $rc "$1: a VM without a network that ran before is released in $t s" "$(ask vm_release "$k" | cut -c1-160)"
  vm none 60 true; row $(done_vm; echo $?) "$1: another starts, runs and is released" "$(tail -n1 $VMO | cut -c1-160)"; }
say "Root with no nft: VMs without a network come and go"
k= kp=; before() { vm none 600 sleep 500 || row 1 "the VM came up" "$(cat $VMO)"; k=$VMK kp=$VMP; }
before; sees /dev/null; r=$(ready); row $(grep -q "^False.*nft" <<<"$r"; echo $?) "[microvm.net] set, no nft: public isn't offered, and Ready says why" "$(cut -c1-200 <<<"$r")"; none_ok "[microvm.net] set, no nft"
sees; "$here/setup.sh" net-off > /dev/null; before; sees /dev/null; r=$(ready); row $(grep -q "^False" <<<"$r"; echo $?) "no [microvm.net], no nft: network none only" "$(cut -c1-200 <<<"$r")"; none_ok "no [microvm.net], no nft"
say "Root with an nft whose kernel takes no arp table"
sees; "$here/setup.sh" net-on k5up 203.0.113.10 203.0.113.0/24 > /dev/null || row 1 "net-on"; before
mkdir -p $SEEN; cp /usr/sbin/nft $SEEN/real; cat > $SEEN/nft <<'EOS'
#!/bin/bash
[ "$*" = "-f -" ] || exec /usr/local/libexec/k2-vm/proof-nft/real "$@"
s=$(cat); ! grep -q 'table arp' <<<"$s" || { echo "Error: Could not process rule: Operation not supported" >&2; exit 1; }
exec /usr/local/libexec/k2-vm/proof-nft/real -f - <<<"$s"
EOS
chmod 755 $SEEN/nft; sees $SEEN/nft; r=$(ready); row $(grep -q "^False nft can't load an arp table[^;]*Operation not supported)$" <<<"$r"; echo $?) "no arp tables: public isn't offered, for that alone" "$(cut -c1-200 <<<"$r")"; none_ok "no arp tables"
sees; rm -rf $SEEN; r=$(ready); row $([ "${r%% *}" = True ]; echo $?) "with the box's own nft again, public is offered" "$r"
vm public 60 true; row $(done_vm; echo $?) "and a VM with a network runs and is released" "$(tail -n1 $VMO | cut -c1-160)"
say "Half of a VM's table, left with no tap"
c0=$(cursor); nft add table arp k2v0123456789ab; restart; sleep 2; row $(! nft list tables | grep -q k2v0123456789ab; echo $?) "root's next start removes it" "$(since "$c0" | grep -m1 k2v0123456789ab)"
fi

if on quota; then
say "The VMM's limits on the real volume"
mkdir -p "$DATA/k5vmq"; K2_VMQ_DIR=$DATA/k5vmq "$lt" --exact admin::vmdisk::tests::as_root_the_real_quotas_hold --nocapture > $W/q 2>&1; rc=$?
row $([ $rc = 0 ] && grep -q 'test result: ok. 1 passed' $W/q; echo $?) "the root quota test, the file limit too" "$(grep -E 'panicked|own_files|^project' $W/q | tail -n 3)"; rm -rf "$DATA/k5vmq"
fi

if on netns; then
say "The VMM's network"
for n in none public; do vm $n 60 sleep 5; p=$(systemctl show -P MainPID k2vm-$VMK.service); [ "$(readlink /proc/$p/ns/net)" = "$(readlink /proc/1/ns/net)" ] && s=host || s=own; l=$(tail -n +3 /proc/$p/net/dev | awk '{print $1}' | tr -d ':' | tr '\n' ' ')
  want=own; [ $n = public ] && want=host; row $([ "$(cat /proc/$p/comm)" = firecracker ] && [ $s = $want ]; echo $?) "network $n: Firecracker is in the $s namespace, which has: $(cut -c1-60 <<<"$l")"; row $(done_vm; echo $?) "network $n: the VM ran"; done
fi
