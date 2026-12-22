#!/usr/bin/env bash
# live.sh HOST_ID IMAGE_DIR VER LIBTEST UPLINK POOL_HOME INFRA...: what root
# keeps true on a live host while VMs come and go. Root, on a test box: it
# restarts k2-node-admin, edits jobs.toml and the host's nft tables. UPLINK is
# world.sh's k5up, so the VMs' traffic stays on the box. LIBTEST is
# k2-node's library test binary of the same commit as the installed k2-node
# (`cargo test -p k2-node --lib --no-run`), for the network proof steps.
# GOLDENS: the folder with vm-net-*.nft (default: the repo's
# crates/k2-node/tests/golden, else ./golden). LIVE_ONLY="watch retire" runs
# only those sections (sudo resets the environment: `sudo env LIVE_ONLY=...
# live.sh ...`). Test config, image and network as setup.sh makes them; net-off
# and unpin at the end, whatever happened. Prints ok or FAIL a row; exits 1 on
# any FAIL.
set -uo pipefail
[ $# -ge 7 ] || { sed -n '2,13p' "$0"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd); host=$1 img=$2 ver=$3 lt=$4; shift 4; net=("$@")
export STATE=${STATE:-/root/k5-proof} LIVE_HOST=$host LIVE_IMAGE=$ver; CFG=/etc/k2-node/jobs.toml; G=${GOLDENS:-$here/../../../crates/k2-node/tests/golden}; [ -d "$G" ] || G=$here/golden
bad=0; bg=() # bg: what runs in the background (livevm.py, tcpdump), each stopped at the end
DATA=$(cd "$here" && python3 -B -c 'import testpins; print(testpins.data_dir())')
# Sections: offer goldens watch policy sweep worker retire reuse starts status edits.
on() { [ -z "${LIVE_ONLY:-}" ] || [[ " $LIVE_ONLY " == *" $1 "* ]]; }
row() { if [ "$1" = 0 ]; then echo "ok   $2"; else echo "FAIL $2"; bad=1; fi; [ -z "${3:-}" ] || echo "     $3"; }
say() { echo; echo "## $*"; }
step() { # STEP: its K2VMNET lines; one more, that says so, unless the step passed (so nothing printed means it ran)
  local o; o=$(K2_VMNET_PROOF=$1 K2_VMNET_TOML=$W/net.toml K2_VMNET_KEY=00000000000000000000000000000000-g1 K2_VMNET_INDEX=0 K2_VMNET_STATE=$W/st K2_VMNET_LINK=tap \
    "$lt" --exact admin::vmnethost::tests::as_root_the_vm_network_proof_step --nocapture --test-threads 1 2>&1)
  grep -o 'K2VMNET.*' <<<"$o"; grep -q '^test result: ok. 1 passed' <<<"$o" || echo "K2VMNET $1: the proof step didn't pass: $(grep -m1 -E 'panicked|error|FAILED|0 passed' <<<"$o" || tail -n1 <<<"$o")"; }
holds() { step holds | sed 's/^K2VMNET holds: //'; }
qlimits() { # the projects with a hard block limit on the data volume; fails when xfs_quota does, or lists no project 0
  local o; o=$(xfs_quota -x -c 'report -p -n -b -N' "$DATA") && grep -q '^#0 ' <<<"$o" || { echo "xfs_quota failed: $o"; return 1; }
  awk 'NF >= 4 && $4 != 0 {print $1}' <<<"$o" | tr '\n' ' '; }
listening() { grep -q 'listening on' "$1"; } # a tcpdump's stderr: it captured
ready() { python3 -B "$here/rootplay.py" ready; }
offers_public() { ready | python3 -c 'import json,sys; m=json.load(sys.stdin)["microvm"]; print("public" in m["networks"], m.get("net_why",""))'; }
restart() { systemctl restart k2-node-admin.service; sleep 1.5; }
logsince() { journalctl -u k2-node-admin --since "$1" --no-pager -o cat | sed 's/^\[k2-node [0-9]*\] admin executor: //'; }
vm() { # NETWORK TIMEOUT argv...: a VM in the background; sets VMK (key), VMP (pid), VMO (output)
  VMO=$W/vm.$RANDOM; python3 -B "$here/livevm.py" "$1" "$2" -- "${@:3}" > "$VMO" 2>&1 & VMP=$!; bg+=($VMP)
  for _ in $(seq 600); do grep -q '^READY\|^NOT READY\|Refused\|Error' "$VMO" && break; sleep 0.1; done
  VMK=$(sed -n 's/^KEY //p' "$VMO"); grep -q '^READY' "$VMO"; }
tapof() { python3 -c "import hashlib,sys;print('k2v'+hashlib.sha256(b'k2-vm-tap-v1\0'+sys.argv[1].encode()).hexdigest()[:12])" "$1"; }
link_up() { ip -br link show dev "$1" 2>/dev/null | grep -qE '\bUP\b|UNKNOWN'; }
cursor() { journalctl -u k2-node-admin -n 0 --show-cursor -o cat --no-pager | sed -n 's/^-- cursor: //p'; }
quiet() { for _ in $(seq 100); do [ -z "$(holds)" ] && link_up $tap && return 0; sleep 0.2; done; return 1; }
brk() { # name, the change: the watch must close, reload and reopen, each from the journal after the change
  quiet || echo "     (not quiet before the change)"; local c0; c0=$(cursor); eval "$2" || { row 1 "$1: the change itself"; return; }
  local l c=0 u=0; for _ in $(seq 150); do l=$(journalctl -u k2-node-admin --after-cursor "$c0" --no-pager -o cat | sed 's/^\[k2-node [0-9]*\] admin executor: //')
    grep -q 'CLOSED' <<<"$l" && c=1; [ $c = 1 ] && grep -qE 'tap\(s\) up' <<<"$l" && { u=1; break; }; sleep 0.1; done
  row $([ $c = 1 ]; echo $?) "$1: the watch closed" "$(grep -m1 CLOSED <<<"$l")"
  quiet; row $([ $u = 1 ] && link_up $tap && [ "$(cat /proc/sys/net/ipv4/conf/$tap/forwarding)" = 1 ] && [ -z "$(holds)" ]; echo $?) "$1: reloaded and reopened (tap up, forwarding on, holds quiet)" "$(grep -m1 -E 'tap\(s\) up' <<<"$l")"; }
put() { python3 -B -c "import sys; sys.path.insert(0,'$here'); import testpins; testpins.put(sys.stdin.read())"; }
since() { journalctl -u k2-node-admin --after-cursor "$1" --no-pager -o cat | sed 's/^\[k2-node [0-9]*\] admin executor: //'; }
ct() { python3 -B "$here/ctdump.py" "$@"; }
rel() { # KEY: stop and release it as its node would
  python3 -B -c "import json,sys,time; sys.path.insert(0,'$here'); import rootplay as r
own=dict(key='$1',account='acct-k5c-test',ws_key='0123456789abcdef'); r.ask({'do':'vm_stop',**own}); t=time.time()
while 'stopping' in json.dumps(a:=r.ask({'do':'vm_release',**own})) and time.time()-t<90: time.sleep(.05)
print(json.dumps(a))"; }
status() { python3 -B -c "import sys; sys.path.insert(0,'$here'); import rootplay as r
a=r.ask({'do':'vm_status','key':'$1'}); print(*(f'{k}={r.find(a,k)}' for k in ('loaded','active_state','result','main_code','main_status','oom_kills')))"; }
finish() {
  trap '' HUP INT TERM; trap - EXIT
  # Root up (policy stops it) before anything is released.
  systemctl start k2-node-admin.socket k2-node-admin.service
  # livevm.py stops and releases its VM on TERM; timeout passes it on to tcpdump.
  # Only those still this shell's children: a PID that ended may be another's now.
  live=" $(jobs -p | tr '\n' ' ') "; for p in "${bg[@]}"; do [[ $live != *" $p "* ]] || kill -TERM "$p" 2>/dev/null; done; wait 2>/dev/null
  say "put back: clear, net-off, unpin"
  "$here/setup.sh" clear || { echo "FAIL clear"; bad=1; }
  [ ! -d "$STATE/net" ] || "$here/setup.sh" net-off || { echo "FAIL net-off"; bad=1; }
  "$here/setup.sh" unpin "$host" "$ver" | grep -E '^(ok|FAIL)' || bad=1
  rm -rf "$W"; echo; echo "== live: $bad"; exit $bad
}
echo "== $(date -u +%FT%TZ) $(uname -nr) k2-node $(sha256sum < /usr/local/libexec/k2-node | cut -c1-16) libtest $(sha256sum < "$lt" | cut -c1-16)"
exec 9> /run/k5-proof.lock; flock -n 9 || { echo "FAIL refused: another proof is going"; exit 1; }
# A refused check has changed nothing, so it puts nothing back.
python3 -B "$here/testpins.py" check "$host" || exit 1
[ "${net[0]}" = k5up ] && ip -d link show dev k5up 2>/dev/null | grep -q 'link-netns k5world' && ip -4 route get 1.2.3.4 | grep -q ' dev k5up ' || { echo "FAIL refused: UPLINK must be k5up, into k5world (world.sh up): the traffic here is for this box only"; exit 1; }
W=$(mktemp -d) || { echo "FAIL a folder for the run"; exit 1; }
trap finish EXIT; trap 'echo "FAIL cut off"; bad=1; exit 1' HUP INT TERM
"$here/setup.sh" config "$host" > /dev/null && "$here/setup.sh" image "$img" "$ver" > /dev/null || { echo "FAIL config or image"; bad=1; exit 1; }
"$here/setup.sh" net-on "${net[@]}" > /dev/null || { echo "FAIL net-on"; bad=1; exit 1; }
python3 -c "import re,sys; t=open('$CFG').read(); print(re.search(r'^\[microvm\.net\]\n(.*?)(?=^\[|\Z)', t, re.S|re.M)[1])" > $W/net.toml; mkdir -p $W/st; chmod 700 $W/st

if on offer; then
say "offer: Ready on the default [microvm] (max_vms 32, ids untouched) offers public"
r=$(offers_public); row $([ "${r%% *}" = True ]; echo $?) "public offered: $r" "nf_conntrack_max $(cat /proc/sys/net/netfilter/nf_conntrack_max); needed 32 x 4096 + 65536 = 196608; jobs.toml has max_vms: $(grep -c '^max_vms' $CFG)"
fi

if on goldens; then
say "goldens: the four goldens load (nft -c, then nft -f) in a network namespace of their own"
for g in host masquerade snat remove; do [ -f "$G/vm-net-$g.nft" ] || { row 1 "golden vm-net-$g.nft is there"; continue; }; done
o=$(unshare -n bash -s "$G" <<'U' 2>&1
for g in host masquerade snat remove; do f=$1/vm-net-$g.nft; nft -c -f "$f" && nft -f "$f" && echo "$g loaded" || echo "$g FAILED"; done; echo "tables left: $(nft list tables | tr '\n' ' ')"
U
)
row $([ "$(grep -c '^[a-z]* loaded$' <<<"$o")" = 4 ] && ! grep -q FAILED <<<"$o"; echo $?) "the four goldens: $(grep -o '[a-z]* loaded' <<<"$o" | tr '\n' ' ')" "$(grep -v loaded <<<"$o")"
fi

if on watch; then
say "watch: a public VM's tables hold what root loads, through a minute of its traffic"
vm public 300 bash -c 'for i in $(seq 700); do echo x > /dev/udp/10.0.0.1/53; echo x > /dev/udp/169.254.169.254/53; sleep 0.1; done; sleep 600' || row 1 "the VM came up" "$(cat $VMO)"
tap=$(tapof "$VMK"); echo "     VM $VMK, tap $tap"
h=$(holds); row $([ -z "$h" ]; echo $?) "right after the VM's network came up, holds says nothing" "$h"
q=0; for i in 1 2 3 4 5 6; do sleep 10; h=$(holds); [ -z "$h" ] || { q=1; echo "     at ${i}0 s: $h"; }; done
row $q "a minute of traffic: holds says nothing each 10 s ($(nft list ruleset | grep -c "k2vm $tap") log rules; counters move: $(nft list chain inet $tap from_vm | grep -c counter) counters)"
brk "flush chain from_vm" "nft flush chain inet $tap from_vm"
brk "flush set blocked4" "nft flush set inet $tap blocked4"
brk "delete 10.0.0.0/8 from blocked4" "nft delete element inet $tap blocked4 '{ 10.0.0.0/8 }'"
brk "k2vm_host forward policy accept" "nft chain inet k2vm_host forward '{ policy accept; }'"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$VMK" > /dev/null
fi

if on policy; then
say "policy: Ready, with root stopped so its watch can't put it back first"
systemctl stop k2-node-admin.socket k2-node-admin.service; nft chain inet k2vm_host forward '{ policy accept; }'
r=$(step ready); row $(grep -q "k2vm_host" <<<"$r" && ! grep -q 'public offered' <<<"$r"; echo $?) "the host table at policy accept: not offered" "$r"
systemctl start k2-node-admin.socket; sleep 0.5; r=$(offers_public); row $([ "${r%% *}" = True ]; echo $?) "root started again: its table reloaded, public offered" "$(nft list chain inet k2vm_host forward | grep -o 'policy [a-z]*')"
fi

if on sweep; then
say "sweep: the node goes away for good (root restarted, so its link is gone too): the sweep releases the VM"
vm public 300 sleep 280 || row 1 "the VM came up"; k=$VMK; tap=$(tapof "$k"); restart
qb=$(qlimits)
t0=$(date +%s); kill -KILL $VMP; wait $VMP 2>/dev/null
seen=; for _ in $(seq 600); do s="$(systemctl show -P ActiveState k2vm-$k.service)/$(systemctl show -P SubState k2vm-$k.service) $(systemctl show -P ActiveState k2vmw-$k.service)"; [ "$s" = "$(tail -n1 <<<"$seen")" ] || seen+=$'\n'"$s"; [[ $s == active/exited* ]] && break; sleep 0.1; done
row $(grep -q '^active/exited' <<<"$seen"; echo $?) "the VMM exited, its unit stays: ActiveState=active SubState=exited" "states seen (vm unit, worker): $(tr '\n' ';' <<<"$seen")"
# Its lease must be there, and released: none at all is no proof.
rel=; for _ in $(seq 84); do [ -n "$k" ] && python3 -c "import json,sys;l=json.load(open('/var/lib/k2-node-admin/vm-leases.json'))['leases'];m=[v for v in l.values() if v['key']=='$k'];sys.exit(0 if m and all(v.get('released') for v in m) else 1)" && { rel=$(( $(date +%s) - t0 )); break; }; sleep 5; done
qa=$(qlimits); qok=$?
row $([ -n "$rel" ] && [ $qok = 0 ] && [ "$(systemctl show -P LoadState k2vm-$k.service)" = not-found ] && ! ip link show $tap >/dev/null 2>&1 && ! nft list table inet $tap >/dev/null 2>&1 && [ -z "$qa" ]; echo $?) \
  "released by the sweep with no node: ${rel:-not within 420} s after the kill (300 s grace from its lease, a sweep a minute)" "unit $(systemctl show -P LoadState k2vm-$k.service); tap $(ip -br link show $tap 2>/dev/null || echo gone); table $(nft list table inet $tap >/dev/null 2>&1 && echo there || echo gone); quota limits before [$qb] after [$qa]"
logsince "@$t0" | grep -E "$k" | sed 's/^/     /'
fi

if on worker; then
say "worker: the worker ends: both units go"
vm public 120 true; sleep 3; while kill -0 $VMP 2>/dev/null; do sleep 0.2; done
row $(grep -q '^RELEASED' $VMO && [ "$(systemctl show -P LoadState k2vm-$VMK.service)" = not-found ] && [ "$(systemctl show -P LoadState k2vmw-$VMK.service)" = not-found ]; echo $?) "a VM that ran true: both units unloaded, released" "$(grep '^END' $VMO)"
fi

if on retire; then
say "retire: root without [microvm.net], then without [microvm], retires the network; a live VM's tap keeps it"
withnet=$(cat $CFG); nonet=$(cat "$STATE/net/jobs.toml")
stale() { ip tuntap add dev k2v0123456789ab mode tap; }
gone() { ! nft list table inet k2vm_host >/dev/null 2>&1 && ! ip link show k2v0123456789ab >/dev/null 2>&1; }
# Both there first: what never was there isn't shown gone.
there() { nft list table inet k2vm_host >/dev/null 2>&1 && ip link show k2v0123456789ab >/dev/null 2>&1 && echo both || echo "not both"; }
restart; stale; b=$(there)
put <<<"$nonet"; restart; row $([ "$b" = both ] && gone; echo $?) "[microvm.net] removed, root restarted: k2vm_host and a stale tap gone (before: $b there)" "$(nft list tables | tr '\n' ' ')"
put <<<"$withnet"; restart; stale; b=$(there)
put <<<'job_user = "k2job"'; restart; row $([ "$b" = both ] && gone; echo $?) "[microvm] removed, root restarted: the same (before: $b there)" "$(nft list tables | tr '\n' ' ')"
put <<<"$withnet"; restart; vm public 120 sleep 40 || row 1 "the VM came up"; tap=$(tapof "$VMK")
put <<<"$nonet"; restart; row $(nft list table inet k2vm_host >/dev/null 2>&1 && ip link show $tap >/dev/null 2>&1; echo $?) "a live VM's tap: k2vm_host and the tap stay" "$(nft list tables | tr '\n' ' ')"
while kill -0 $VMP 2>/dev/null; do sleep 0.5; done
row $(! nft list table inet k2vm_host >/dev/null 2>&1; echo $?) "the VM released, root NOT restarted: k2vm_host went with it"; restart
row $(gone && ! ip link show $tap >/dev/null 2>&1; echo $?) "the VM released, root restarted: all gone" "$(nft list tables | tr '\n' ' '); $(grep -E '^(END|RELEASED)' $VMO | tr '\n' ' ')"
put <<<"$withnet"; restart
fi

if on reuse; then
say "reuse: an ended VM's flows and the next VM on its /30 (max_vms 2 and one VM beside them, so it gets the same one)"
withnet=$(cat $CFG); sed 's/^\[microvm\]$/[microvm]\nmax_vms = 2/' <<<"$withnet" | put; restart

guest() { ip -4 -br addr show dev "$1" | grep -oE '10\.213\.[0-9.]+' | awk -F. '{print $1"."$2"."$3"."$4+1}'; }
# A VM beside them all along: with none, the kernel drops its NAT hooks with
# A's table and the host itself resets A's peers, so nothing could reach B.
vm public 600 sleep 580 || row 1 "the VM beside them came up"; y=$VMP yk=$VMK
vm public 300 bash -c "for i in 1 2 3 4; do (exec 3<>/dev/tcp/1.2.3.4/5001; while head -c 30000 <&3 > /dev/null; do sleep 0.1; done) & done; for i in \$(seq 5); do echo x > /dev/udp/1.2.3.4/5004; done; sleep 280" || row 1 "VM A came up" "$(cat $VMO)"
a=$VMK; ta=$(tapof "$a"); g=$(guest $ta); sleep 6; l=$(ct --src $g); n=$(sed -n 's/^entries //p' <<<"$l")
row $([ "$n" -ge 5 ]; echo $?) "VM A ($ta, $g) has $n flows" "$(sed -n 1,2p <<<"$l")"
m=0x${ta:3:8}; row $([ "$(ct --src $g --mark $m | tail -n1)" = "entries $n" ]; echo $?) "every one carries A's mark $m"
# Its VMM is killed under it, as an OOM kill would: the guest closes nothing
# (a stop lets it reset its connections first).
systemctl kill -s KILL k2vm-$a.service 2>/dev/null; r=$(rel "$a"); echo "     A's VMM killed mid-download; released: $r"; wait $VMP 2>/dev/null
n=$(ct --src $g | sed -n 's/^entries //p'); row $([ "$n" = 0 ]; echo $?) "after A's release: $n flows of $g left"
timeout 45 tcpdump -nn -l -i any "dst host $g and not arp" > $W/cap 2> $W/cap.err & td=$!; bg+=($td); sleep 1
vm public 300 sleep 60 || row 1 "VM B came up" "$(cat $VMO)"; tb=$(tapof "$VMK"); b=$VMK
row $(ip -4 -br addr show dev $tb | grep -q . && [ "$(guest $tb)" = "$g" ]; echo $?) "VM B ($tb) has A's /30: $(ip -4 -br addr show dev $tb | tr -s ' ')"
wait $td; n=$(grep -c " $tb .* IP " $W/cap)
row $([ -n "$g" ] && [ -n "$tb" ] && listening $W/cap.err && [ "$n" = 0 ]; echo $?) "45 s, from before idle B's tap came up: $n packets of A's peers reached B" "$(grep -m2 " $tb .* IP " $W/cap; listening $W/cap.err || echo "tcpdump didn't capture: $(cat $W/cap.err)")"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$b" >/dev/null
# The mark alone, with no flush in play: B's own flow given another mark is
# what a flow A left looks like. It must stop, both ways; new ones must not.
vm public 300 bash -c "(exec 3<>/dev/tcp/1.2.3.4/5001; while head -c 20000 <&3 >> /tmp/f; do sleep 0.1; done) & while :; do echo \"size \$(stat -c %s /tmp/f 2>/dev/null) new \$(timeout 3 bash -c 'exec 3<>/dev/tcp/1.2.3.4/5002' && echo ok || echo LOST)\"; sleep 1; done" || row 1 "VM C came up"
c=$VMK; m=0x$(tapof "$c" | cut -c4-11); g=$(guest $(tapof "$c")); sleep 8; s1=$(tail -n1 $VMO); ct --src $g --mark $m --remark 0x0badf10e | grep -c remarked | sed 's/^/     entries given another mark: /'
# The reader still gets what the guest had already taken in: let that run out.
sleep 45; s2=$(grep ^size $VMO | tail -n1) c2=$(grep -c ^size $VMO); sleep 10; s3=$(grep ^size $VMO | tail -n1) c3=$(grep -c ^size $VMO); z() { cut -d' ' -f2 <<<"$1"; }
# The VM printed all along: a size that stays is the flow's, not the VM's end.
row $([ "$(z "$s1")" -gt 0 ] && [ "$(z "$s2")" = "$(z "$s3")" ] && [ "$c3" -gt "$c2" ]; echo $?) "a flow with another mark stops: before [$s1], then [$s2], 10 s later [$s3] ($((c3 - c2)) lines in those 10 s)"
row $(grep -q 'new ok' <<<"$s3"; echo $?) "new flows of the same VM go on"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$c" > /dev/null; kill -TERM $y; wait $y 2>/dev/null; rel "$yk" > /dev/null; put <<<"$withnet"; restart
seats=; for i in 1 2 3; do vm public 60 sleep 1; seats+=" $(guest $(tapof "$VMK"))"; while kill -0 $VMP 2>/dev/null; do sleep 0.1; done; done
row $([ "$(tr ' ' '\n' <<<"$seats" | sed '/^$/d' | sort -u | wc -l)" = 3 ]; echo $?) "at the default max_vms, three VMs one after another, at$seats"
fi

if on starts; then
say "starts: ${STARTS:=60} VMs start, 4 at a time, while another VM has traffic: the watch must never close"
vm public 900 bash -c 'while :; do timeout 3 bash -c "exec 3<>/dev/tcp/1.2.3.4/5002" && echo ok || echo LOST; sleep 0.2; done' || row 1 "the VM came up"
x=$VMP xo=$VMO xk=$VMK; sleep 3; c0=$(cursor); t0=$(date +%s); fails=0
for _ in $(seq $((STARTS / 4))); do ps=(); for i in 1 2 3 4; do python3 -B "$here/livevm.py" public 60 -- true > "$W/s.$i" 2>&1 & ps+=($!); bg+=($!); done
  for i in 1 2 3 4; do wait "${ps[i-1]}"; grep -q '^RELEASED' "$W/s.$i" || { fails=$((fails + 1)); sed 's/^/     /' "$W/s.$i" | tail -n 2; }; done; done
# No cursor: nothing is read from the journal, and none closing proves nothing.
l=; [ -z "$c0" ] || l=$(since "$c0"); n=$(grep -c CLOSED <<<"$l")
row $([ -n "$c0" ] && [ "$n" = 0 ]; echo $?) "$STARTS starts and releases in $(( $(date +%s) - t0 )) s: the watch closed every VM's network $n times" "$([ -n "$c0" ] || echo "no journal cursor before the starts"; grep -m2 CLOSED <<<"$l")"
row $([ "$fails" = 0 ]; echo $?) "every one of them ran and was released ($fails not)"
row $([ "$(grep -c ^ok $xo)" -ge 20 ] && ! grep -q LOST $xo; echo $?) "the other VM's new connections: $(grep -c ^ok $xo) made, $(grep -c LOST $xo) lost"
kill -TERM $x; wait $x 2>/dev/null; rel "$xk" > /dev/null
fi

if on status; then
say "status: VmStatus still says how the VMM ended, after its units are gone"
# Five times: the node's own VmStop comes right after the link closes, so it
# races the VMM's end.
kept=0 o=; for i in 1 2 3 4 5; do
  vm none 300 bash -c 'sleep 2; head -c 1500M /dev/zero | tail' || row 1 "the VM came up"; k=$VMK
  systemctl set-property --runtime k2vm-$k.service MemoryMax=400M MemorySwapMax=0
  while kill -0 $VMP 2>/dev/null; do sleep 0.1; done; s=$(status "$k")
  [ "$(systemctl show -P LoadState k2vm-$k.service)" = not-found ] && grep -q 'result=oom-kill' <<<"$s" && kept=$((kept + 1)); o+="$s; "; done
row $([ $kept = 5 ]; echo $?) "the VMM OOM-killed, released, its unit gone, $kept of 5 times: VmStatus: $s" "$([ $kept = 5 ] || echo "$o") $(journalctl -u k2-node-admin -n 40 --no-pager -o cat | grep "k2vm-$k.* ended (" | tail -n1)"
vm none 60 true; k=$VMK; while kill -0 $VMP 2>/dev/null; do sleep 0.1; done; echo "     a VM whose guest reported its Exit and whose node then stopped it: $(status "$k")"
vm none 60 sleep 30; k=$VMK; echo "     while it runs: $(status "$k") main pid $(ps -o comm= -p "$(systemctl show -P MainPID k2vm-$k.service)")"; kill -KILL $VMP; wait $VMP 2>/dev/null; sleep 5; echo "     its node killed, the guest powered itself off: $(status "$k")"; rel "$k" > /dev/null; echo "     and after the release: $(status "$k")"
python3 -B - "$here" > $W/n3 2>&1 <<'P'
import os, sys
sys.path.insert(0, sys.argv[1]); import rootplay as r, testpins
v = r.Vm(r.make_grant(testpins.key('grant'), os.environ['LIVE_HOST'], os.environ['LIVE_IMAGE'], max_secs=60))
print('KEY', v.key, flush=True); print('END', v.job(['sleep', '500'], timeout=400), round(v.t_end), 's'); v.release()
P
k=$(sed -n 's/^KEY //p' $W/n3); s=$(status "$k")
row $([ "$(systemctl show -P LoadState k2vm-$k.service)" = not-found ] && grep -q 'result=timeout' <<<"$s"; echo $?) "the VMM past RuntimeMaxSec: VmStatus: $s" "$(grep -v ^KEY $W/n3 | tail -n 2 | tr '\n' ' ')"
fi

if on edits; then
say "edits: a rule changed in place, the host's address unblocked, a chain added, a notrack rule"
vm public 300 sleep 280 || row 1 "the VM came up"; k=$VMK tap=$(tapof "$VMK"); up=${net[0]}; hip=$(ip -4 -o addr show dev $up scope global | awk '{sub("/.*","",$4); print $4; exit}')
h=$(nft -a list chain inet $tap from_vm | sed -n 's/.*tcp dport .* handle //p')
brk "one rule replaced in place (mail ports: 25 only)" "nft replace rule inet $tap from_vm handle $h tcp dport 25 drop"
brk "the host's own address out of blocked4" "nft delete element inet $tap blocked4 '{ $hip }'"
brk "a chain added" "nft add chain inet $tap sneak"
kill -TERM $VMP; wait $VMP 2>/dev/null; rel "$k" > /dev/null
nft 'add table inet k5proofraw; add chain inet k5proofraw pre { type filter hook prerouting priority raw; }; add rule inet k5proofraw pre iifname "k2v*" notrack'
timeout 14 tcpdump -nn -l -i $up 'src net 10.213.0.0/16' > $W/raw 2> $W/raw.err & td=$!; bg+=($td)
vm public 60 bash -c 'for i in 1 2 3; do timeout 3 bash -c "exec 3<>/dev/tcp/1.2.3.4/5002" 2>/dev/null && echo THROUGH; done; echo tried'; while kill -0 $VMP 2>/dev/null; do sleep 0.2; done; wait $td
nft delete table inet k5proofraw
row $(listening $W/raw.err && ! grep -q ' IP ' $W/raw && grep -q tried $VMO && ! grep -q THROUGH $VMO; echo $?) "a VM's packets under a notrack rule: none left un-NATted ($(grep -c ' IP ' $W/raw)), none got through" "$(listening $W/raw.err || echo "tcpdump didn't capture: $(cat $W/raw.err)")"
fi
