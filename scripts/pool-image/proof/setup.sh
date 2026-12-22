#!/usr/bin/env bash
# setup.sh: a box's TEST config for matrix.py. Root, on a test box with no
# tenants and no server, with k2-node installed (--vm-data-dir), Firecracker and
# the jailer in /usr/local/libexec/k2-vm, and the data volume mounted.
# run-all.sh does the whole proof; by hand:
#
#   setup.sh config HOST_ID           save the box's jobs.toml, make throwaway keys, pin them (testpins.py)
#   setup.sh image DIR VER            install DIR/{vmlinux,rootfs.ext4,toolchain.ext4,manifest.unsigned.json}
#                                     as VER, signed with the TEST image key, and the disk templates if missing
#   setup.sh clear                    stop and release the VMs a cut-off run left (the proof's account only), and
#                                     delete the proof's own tables and test link: before net-off and unpin
#   setup.sh unpin HOST_ID VER        clear, and net-off if its notes are still there; then show that unpinned
#                                     test keys are worth nothing (matrix.py unpin_*), put the box's jobs.toml
#                                     back, delete the keys and what they signed. Safe to run again, and after a
#                                     run that was cut off
#   setup.sh net-on UPLINK POOL_HOME INFRA...   [microvm.net]: notes the host's rules, routes and forwarding first
#   setup.sh net-off                  takes it away again and compares with those notes (after clear, before
#                                     unpin); says FAIL for each difference, and removes the notes all the same
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); CFG=/etc/k2-node/jobs.toml
export STATE=${STATE:-/root/k5-proof}; N=$STATE/net
play() { python3 -B "$here/rootplay.py" "$@"; }
pins() { python3 -B "$here/testpins.py" "$@"; }
restart() { systemctl restart k2-node-admin.service; sleep 1; systemctl is-active --quiet k2-node-admin.service; }
ready() { play ready | grep -A30 '"microvm"'; }
fwd() { grep -H . /proc/sys/net/ipv4/ip_forward /proc/sys/net/ipv[46]/conf/*/forwarding | grep -v /k2v; }
clear_left() {
  local bad=0 t
  pins release || bad=1
  # The proof's own names: matrix.py's trace table, live.sh's notrack table
  # and stale tap, change-live.sh's arp table with no tap.
  for t in 'inet k5proof' 'inet k5proofraw' 'arp k2v0123456789ab'; do
    nft list table $t > /dev/null 2>&1 || continue
    if nft delete table $t; then echo "ok   the proof's table $t, left by a cut-off run, deleted"; else echo "FAIL the proof's table $t stays"; bad=1; fi
  done
  if ip link show k2v0123456789ab > /dev/null 2>&1; then
    if ip link del k2v0123456789ab; then echo "ok   the proof's stale tap k2v0123456789ab deleted"; else echo "FAIL the proof's stale tap k2v0123456789ab stays"; bad=1; fi
  fi
  return $bad
}
case ${1:-} in
config) pins config "$2"; restart; ready;;
image)
  src=$2 ver=$3; DATA=$(cd "$here" && python3 -B -c 'import testpins; print(testpins.data_dir())'); d=$DATA/images/$ver
  # Never over an image someone else signed.
  [ ! -e "$d/manifest.json" ] || grep -q '"kid": *"test-only-' "$d/manifest.json" || { echo "FAIL refused: $d is there already and not signed by a test key"; exit 1; }
  install -d -o root -g root -m 0755 "$DATA/images" "$d" "$DATA/templates"
  for f in vmlinux rootfs.ext4 toolchain.ext4; do cp --sparse=always "$src/$f" "$d/$f.new"; chown root:root "$d/$f.new"; chmod 0644 "$d/$f.new"; mv "$d/$f.new" "$d/$f"; done
  play sign-image "$src/manifest.unsigned.json" > "$d/manifest.json"; chmod 0644 "$d/manifest.json"
  [ -f "$DATA/templates/cache.ext4" ] || bash "$here/../mk-templates.sh" "$DATA/templates"
  ls -las "$d" "$DATA/templates";;
unpin)
  host=$2 ver=$3 bad=0; trap '' HUP INT TERM
  [ -f "$STATE/jobs.toml" ] || { echo "FAIL unpin: nothing to put back ($STATE/jobs.toml isn't there)"; exit 1; }
  # VMs of a run that was cut off, released as the node would, and the
  # proof's tables: before net-off, which compares with no VM tap left.
  clear_left || bad=1
  [ ! -d "$N" ] || "$here/setup.sh" net-off || bad=1
  python3 -B "$here/matrix.py" --host "$host" --image "$ver" --only unpin_image,unpin_grant,unpin_all || bad=1
  # Whatever the rows did, from here on nothing of the proof's stays.
  pins restore || bad=1
  if cmp -s "$STATE/jobs.toml" "$CFG"; then echo "ok   $CFG is the box's own again: $(stat -c '%U:%G %a' "$CFG"), sha256 $(sha256sum < "$CFG" | cut -c1-64)"; saved=; else echo "FAIL $CFG isn't the saved one; $STATE/jobs.toml stays"; saved=1 bad=1; fi
  pins forget || bad=1
  rm -rf "$(cd "$here" && python3 -B -c 'import testpins; print(testpins.data_dir())')/images/2000.01.01-1" # matrix.py bad_images' copy
  [ ! -d "$N" ] || { echo "FAIL $N stays: net-off didn't put the network back"; saved=1 bad=1; }
  [ -n "$saved" ] || { rm -f "$STATE/jobs.toml"; rmdir "$STATE" || bad=1; }
  restart || { echo "FAIL k2-node-admin didn't come back"; bad=1; }
  if r=$(play ready) && ! grep -q '"ready": true' <<<"$r"; then echo "ok   root, restarted, is not ready: $(grep -o '"why": .*' <<<"$r" || echo 'no [microvm]')"; else echo "FAIL root's Ready: ${r:-no answer}"; bad=1; fi
  pins left || bad=1
  exit $bad;;
net-on)
  up=$2 home=$3; shift 3
  ! grep -q '^\[microvm.net\]' "$CFG" || { echo "FAIL net-on: [microvm.net] is on already"; exit 1; }
  [ ! -e "$N" ] || { echo "FAIL net-on: $N is there already"; exit 1; }
  # Notes made whole, or none: net-off puts back what they hold.
  trap 'rm -rf "$N.new"' EXIT; rm -rf "$N.new"; mkdir -m 0700 "$N.new"
  nft -s list ruleset > "$N.new/nft"; ip -4 route > "$N.new/route"; fwd > "$N.new/fwd"
  cp "$CFG" "$N.new/jobs.toml"; cmp -s "$CFG" "$N.new/jobs.toml"; mv "$N.new" "$N"; trap - EXIT
  # [microvm] max_vms (default 32) sizes the network, not the id range.
  { printf '[microvm.net]\nuplink = "%s"\nvm_range = "10.213.0.0/16"\npool_home = ["%s"]\ninfra = ["%s/32"' "$up" "$home" "$home"; [ $# = 0 ] || printf ', "%s"' "$@"; echo ']'; } >> "$CFG"
  restart; ready; nft list tables;;
net-off)
  # Once jobs.toml is back, every check runs and the notes go, whatever one of them says.
  bad=0; trap '' HUP INT TERM
  [ -f "$N/jobs.toml" ] || { echo "FAIL net-off: nothing to put back ($N/jobs.toml isn't there); $CFG is left as it is"; exit 1; }
  # Read whole before $CFG is opened: a failed read changes nothing.
  pins put "$N/jobs.toml" && cmp -s "$N/jobs.toml" "$CFG" || { echo "FAIL net-off: $CFG isn't the one noted at net-on; the notes stay in $N"; exit 1; }
  echo "ok   $CFG is the one noted at net-on"
  restart || { echo "FAIL k2-node-admin didn't come back"; bad=1; }
  ready || { echo "FAIL root's Ready"; bad=1; }
  # Root takes its host table away itself once [microvm.net] is gone and no
  # VM tap is left.
  if ! nft list table inet k2vm_host > /dev/null 2>&1; then echo "ok   root took its host table away itself"
  else nft delete table inet k2vm_host; echo "FAIL root left its host table: deleted here"; bad=1; fi
  if nft -s list ruleset | diff "$N/nft" -; then echo "ok   the host's ruleset is the one noted at net-on: sha256 $(sha256sum < "$N/nft" | cut -c1-64)"
  else echo "FAIL the host's ruleset isn't the one noted at net-on (the difference above)"; bad=1; fi
  if ip -4 route | diff "$N/route" -; then echo "ok   its routes are the ones noted"; else echo "FAIL its routes aren't the ones noted (above)"; bad=1; fi
  if fwd | diff "$N/fwd" -; then echo "ok   its forwarding is as noted (all off: $(grep -vc ':0$' "$N/fwd" || true) on)"; else echo "FAIL its forwarding isn't as noted (above)"; bad=1; fi
  if t=$(ls /sys/class/net | grep k2v); then echo "FAIL a tap is left: $t"; bad=1; else echo "ok   no tap left"; fi
  rm -rf "$N"; exit $bad;;
clear) trap '' HUP INT TERM; clear_left;;
*) sed -n '2,19p' "$0"; exit 2;;
esac
