#!/usr/bin/env bash
# change-live.sh HOST_ID IMAGE_DIR VER LIBTEST OTHER_NODE: what changes under
# running VMs (root; a test box with world.sh's k5up up). OTHER_NODE is the
# k2-node the box is put back to and forward again from: a released one.
# Sections (ONLY="nft back stall probe nonft quota netns" picks some):
#   nft    the nftables packages reinstalled, then another nft, beside a VM
#   back   the lease file this k2-node writes, read by OTHER_NODE, and again
#   stall  a jailer that never forks, and won't stop when told
#   probe  a kernel that can't flush conntrack by mark
#   nonft  root with no nft, and with one whose kernel takes no arp table:
#          only root's service sees it, by a bind mount in its unit
#   quota  the root-only quota test on the data volume
#   netns  the VMM's network namespace
# Config, image and network as setup.sh makes them; all put back at the end.
set -uo pipefail
[ $# = 5 ] || { sed -n '2,14p' "$0"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd); host=$1 img=$2 ver=$3 lt=$4 other=$5; export STATE=${STATE:-/root/k5-proof} LIVE_HOST=$host LIVE_IMAGE=$ver
DATA=$(cd "$here" && python3 -B -c 'import testpins; print(testpins.data_dir())')
NODE=/usr/local/libexec/k2-node CFG=/etc/k2-node/jobs.toml W=$(mktemp -d) bad=0; vms=(); cp -a $NODE $W/this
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
  [ ! -e $DROP/k5proof.conf ] || sees; rm -rf $SEEN
  # livevm.py stops and releases its VM on TERM.
  for p in "${vms[@]}"; do kill -TERM "$p" 2>/dev/null; done; wait 2>/dev/null
  [ ! -f /usr/sbin/nft.k5real ] || mv /usr/sbin/nft.k5real /usr/sbin/nft
  rm -f /etc/modprobe.d/k5proof.conf /usr/local/libexec/k2-vm/jailer-stall; cmp -s $W/this $NODE || node $W/this
  say "put back: clear, net-off, unpin"
  "$here/setup.sh" clear || { echo "FAIL clear"; bad=1; }
  [ ! -d "$STATE/net" ] || "$here/setup.sh" net-off || { echo "FAIL net-off"; bad=1; }
  "$here/setup.sh" unpin "$host" "$ver" | grep -E '^(ok|FAIL)' || bad=1
  rm -rf "$W"; echo; echo "== change-live: $bad"; exit $bad
}
echo "== $(date -u +%FT%TZ) $(uname -nr) k2-node $(sha256sum < $NODE | cut -c1-16), the other $(sha256sum < "$other" | cut -c1-16)"
exec 9> /run/k5-proof.lock; flock -n 9 || { echo "FAIL refused: another proof is going"; exit 1; }
python3 -B "$here/testpins.py" check "$host" || exit 1
trap finish EXIT; trap 'echo "FAIL cut off"; bad=1; exit 1' HUP INT TERM
"$here/setup.sh" config "$host" > /dev/null && "$here/setup.sh" image "$img" "$ver" > /dev/null || { echo "FAIL config or image"; exit 1; }
"$here/setup.sh" net-on k5up 203.0.113.10 203.0.113.0/24 > /dev/null || { echo "FAIL net-on"; exit 1; }
row $([ "$(ready | cut -d' ' -f1)" = True ]; echo $?) "public is offered on k5up" "$(ready)"
LOOP='while :; do timeout 2 bash -c "exec 3<>/dev/tcp/1.2.3.4/5002" && echo ok || echo LOST; sleep 0.1; done'

if on nft; then
say "nftables replaced beside a VM with traffic: nothing closes"
vm public 600 bash -c "$LOOP" || row 1 "the VM came up" "$(cat $VMO)"; sleep 2; c0=$(cursor); v0=$(dpkg -l nftables | tail -n1 | awk '{print $3}')
# Each phase: the VM's connections went on during it (none made is no proof), none lost, the watch never closed.
made() { grep -c '^ok' $VMO; }; k0=$(made)
DEBIAN_FRONTEND=noninteractive apt-get install -y --reinstall --allow-downgrades nftables libnftables1 > $W/apt 2>&1; rc=$?; sleep 7; l=$(since "$c0"); k1=$(made)
row $([ -n "$c0" ] && [ $rc = 0 ] && [ "$k1" -gt "$k0" ] && ! grep -q CLOSED <<<"$l" && ! grep -q LOST $VMO; echo $?) "the packages reinstalled ($v0, $(grep -c '^Unpacking' $W/apt) unpacked): $(grep -c CLOSED <<<"$l") closings, $((k1 - k0)) connections made, $(grep -c LOST $VMO) lost" "$(grep -m2 . <<<"$l")$([ $rc = 0 ] || tail -n 3 $W/apt)"
c0=$(cursor); mv /usr/sbin/nft /usr/sbin/nft.k5real; printf '#!/bin/bash\n/usr/sbin/nft.k5real "$@" | sed "s/\\"version\\": \\"[0-9.]*\\"/\\"version\\": \\"9.9.9\\"/"; exit ${PIPESTATUS[0]}\n' > /usr/sbin/nft; chmod 755 /usr/sbin/nft
sleep 8; l=$(since "$c0"); k2=$(made); row $([ -n "$c0" ] && [ "$k2" -gt "$k1" ] && ! grep -q CLOSED <<<"$l" && ! grep -q LOST $VMO; echo $?) "an nft of another version: $(grep -c CLOSED <<<"$l") closings, $((k2 - k1)) connections made, $(grep -c LOST $VMO) lost" "$(grep -m2 . <<<"$l")"
rm /usr/sbin/nft; sleep 1; mv /usr/sbin/nft.k5real /usr/sbin/nft; sleep 7; l=$(since "$c0"); k3=$(made)
row $([ -n "$c0" ] && [ "$k3" -gt "$k2" ] && ! grep -q CLOSED <<<"$l" && ! grep -q LOST $VMO; echo $?) "no nft at all for a second, then the box's own: $(grep -c CLOSED <<<"$l") closings, $((k3 - k2)) connections made, $(grep -c LOST $VMO) lost" "$(tail -n1 <<<"$l")"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$VMK"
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
row $([ "$js" = named ] && ! grep -q '^READY' $W/stall && grep -q 'Refused' $W/stall && python3 -c "import sys; sys.exit(not $t < 28)"; echo $?) "the start is given up after $t s (jobs.toml: the stalling jailer $js)" "$(grep -m1 -oE '(start k2vm|Refused|Error).*' $W/stall | cut -c1-160)"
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
