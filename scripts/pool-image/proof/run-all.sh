#!/usr/bin/env bash
# run-all.sh [--only ROW,...] HOST_ID IMAGE_DIR VER [UPLINK POOL_HOME INFRA...]: the whole
# proof on one test box: test config, the image in IMAGE_DIR as VER, matrix.py, unpin.
# Root. With UPLINK..., network public too (setup.sh net-on before the matrix,
# net-off after it, also when a step fails); without, network none only.
#
# It refuses, and changes nothing, where jobs.toml already pins a key that
# isn't `test-only-`, the node is enrolled, or a VM unit is loaded. Once it has
# begun it always ends with `setup.sh unpin`, also after a failed step, Ctrl-C,
# a kill or a lost connection; after a power cut, run `setup.sh unpin HOST_ID VER`.
# One log, $LOG. Exits 0 only if no line of it starts with FAIL.
set -uo pipefail -m
only=(); [ "${1:-}" != --only ] || { only=(--only "$2"); shift 2; }
[ $# = 3 ] || [ $# -ge 6 ] || { sed -n '2,11p' "$0"; exit 2; }
here=$(cd "$(dirname "$0")" && pwd); host=$1 img=$2 ver=$3; shift 3; net=("$@"); export STATE=${STATE:-/root/k5-proof}
LOG=${LOG:-$here/run-all-$(date -u +%Y%m%dT%H%M%SZ).log}
: > "$LOG" || exit 2
# Into the file, with a follower for whoever watches: losing them loses nothing.
echo "log: $LOG"; tail -f -n +1 --pid=$$ "$LOG" & exec > "$LOG" 2>&1
begun= child= bad=0
step() { echo "#### $1"; shift; "$@" & child=$!; wait "$child"; local rc=$?; child=; [ $rc = 0 ] || { echo "FAIL this step exited $rc"; return 1; }; }
finish() {
  trap '' HUP INT TERM; trap - EXIT
  # A step cut off gets TERM, its whole process group: matrix.py stops and
  # releases the VM it has, and is waited for.
  [ -z "$child" ] || { kill -TERM -- "-$child"; wait "$child"; } 2>/dev/null
  # VMs first, then the network, then the keys: net-off compares with no
  # VM tap left.
  if [ -n "$begun" ]; then echo "#### clear"; "$here/setup.sh" clear || echo "FAIL clear"; fi
  # Its notes are there only once net-on has made them whole.
  if [ -d "$STATE/net" ]; then echo "#### net-off"; "$here/setup.sh" net-off || echo "FAIL net-off"; fi
  if [ -n "$begun" ]; then echo "#### unpin"; "$here/setup.sh" unpin "$host" "$ver" || echo "FAIL unpin"; fi
  n=$(grep -c '^FAIL' "$LOG"); echo "#### run-all: $(grep -c '^ok' "$LOG") ok, $n FAIL"
  # An explicit status: in a trap, a bare exit gives the one before the trap.
  [ "$n" = 0 ] && [ -n "$begun" ] && exit 0; exit 1
}
exec 9> /run/k5-proof.lock; flock -n 9 || { echo "FAIL refused: another run-all is going"; exit 1; }
trap finish EXIT; trap 'echo "FAIL cut off"; exit 1' HUP INT TERM
echo "== $(date -u +%FT%TZ) $(uname -nr) run-all $host $ver"
step "may it run here" python3 -B "$here/testpins.py" check "$host" || exit 1
begun=1
step "config" "$here/setup.sh" config "$host" || exit 1
step "image" "$here/setup.sh" image "$img" "$ver" || exit 1
if [ ${#net[@]} -gt 0 ]; then step "network public on" "$here/setup.sh" net-on "${net[@]}" || exit 1; fi
step "matrix" python3 -B "$here/matrix.py" --host "$host" --image "$ver" "${only[@]}" || exit 1
