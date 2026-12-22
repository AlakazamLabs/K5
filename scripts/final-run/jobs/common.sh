# final-run job prelude: put in front of every job script by final-run.sh
# (a job runs `bash -c "<common.sh><job-*.sh>"` in its checkout at the commit
# under test, which need not hold these scripts).
#
# Every job: no K2_*/K5_*/K2SO_* settings but the node's own (K2_JOB_*,
# K2_COMPUTE_JOB, K2_NODE_*, K2_QUIET_*), its outputs in fr-out/ (kept with
# --artifact 'fr-out/*'), and "FR " lines in its log for the counter.
set -uo pipefail
umask 022
for _v in $(compgen -e); do
    case "$_v" in
        K2_JOB_*|K2_COMPUTE_JOB|K2_NODE_*|K2_QUIET_*|K2_GPU_*) ;;
        K2_*|K5_*|K2SO_*) unset "$_v" ;;
    esac
done
unset _v
FR_ROOT="$PWD"
FR_OUT="$FR_ROOT/fr-out"
mkdir -p "$FR_OUT"
FR_CPUS="${K2_JOB_CPUS:-4}"
fr_say() { echo "FR $*"; }
fr_die() { echo "FR FATAL $*"; exit 1; }
# fr_brand <k2|k5>: the build-time brand (K2_BRAND_DIR is read by build.rs).
fr_brand() {
    case "$1" in
        k5) export K2_BRAND_DIR="$FR_ROOT/brand/k5" ;;
        k2) unset K2_BRAND_DIR ;;
        *) fr_die "unknown brand '$1'" ;;
    esac
}
# Long steps write to files, not to the job's output (a cold archive build, a
# suite in one process). Every 5 minutes, a line only if those files grew since
# the last one: a working job never looks stalled, and a hung one still goes
# quiet and meets its --stall-timeout. Our own child, ended on the way out.
( n=0; last=-1
  while sleep 5; do
      n=$((n + 1)); [ $((n % 60)) = 0 ] || continue
      now=$(cat "$HOME"/*.log "$FR_OUT"/* 2>/dev/null | wc -c)
      [ "$now" != "$last" ] && echo "FR TICK (working: its logs grew)"
      last=$now
  done ) &
FR_TICKER=$!
trap 'kill "$FR_TICKER" 2>/dev/null' EXIT
fr_say "commit $(git rev-parse HEAD) node-os ${K2_NODE_OS:-?} cpus $FR_CPUS"
