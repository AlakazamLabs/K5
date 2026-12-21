#!/usr/bin/env bash
# world.sh up|down: an outside world on this box (root), for proofs that send
# what no outside host should get. A veth, k5up, stands in for the uplink; its
# far end is a network namespace, k5world, with 1.2.3.4 and world.py's
# servers. Only 1.2.3.0/24 is routed there. With k5up as [microvm.net]'s
# uplink, root's own rules let a VM's traffic out by it alone, so nothing a VM
# sends leaves the box.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
case ${1:-} in
up)
  ip netns add k5world; ip link add k5up type veth peer name eth0 netns k5world
  ip addr add 1.2.3.1/24 dev k5up; ip link set k5up up
  ip -n k5world link set lo up; ip -n k5world link set eth0 up
  for i in $(seq 4 60); do ip -n k5world addr add 1.2.3.$i/24 dev eth0; done
  setsid ip netns exec k5world python3 -B "$here/world.py" serve > /run/k5world.log 2>&1 < /dev/null & echo $! > /run/k5world.pid
  sleep 1; grep -q serving /run/k5world.log;;
down)
  [ ! -f /run/k5world.pid ] || { for p in $(ip netns pids k5world 2>/dev/null); do kill "$p"; done; rm -f /run/k5world.pid; }
  ip link del k5up 2>/dev/null || true; ip netns del k5world 2>/dev/null || true; rm -f /run/k5world.log
  ! ip link show k5up 2>/dev/null && ! ip netns list | grep k5world;;
*) sed -n '2,7p' "$0"; exit 2;;
esac
