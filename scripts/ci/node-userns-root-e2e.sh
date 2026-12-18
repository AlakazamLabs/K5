#!/usr/bin/env bash
# node-userns-root-e2e.sh — the job wall's root tests (user namespaces, the
# per-job namespace limit, the denylist, each job's own /run, --userns and
# --no-addr-filter) on a Linux box, leaving the box as it found it.
#
#   scripts/ci/node-userns-root-e2e.sh <ssh-host> [--sha REV] [--tenant-tests]
#   scripts/ci/node-userns-root-e2e.sh --bundle DIR [--sha REV]
#
# 1. Builds k2-node and the three test binaries (job_wall_linux,
#    job_userns_linux, tenant_wall_linux) for x86_64 Linux on K2 Compute
#    (never on this Mac): one job at REV (default HEAD) on a node of
#    NODE_E2E_DISTRO (default ubuntu@24.04, so glibc matches the box), kept
#    as artifacts and fetched, beside the box script and SHA256SUMS.
# 2. Copies that folder to <ssh-host> and runs node-userns-root-box.sh
#    there as root (the ssh user needs passwordless sudo). That script
#    says what it needs, what it changes and what it removes.
#
# --bundle stops after the fetch: DIR holds everything the box needs, for
# someone else to copy there and run.
#
# WHERE IT MAY RUN: only on a node with NO tenant slot, paused, with no job
# unit running. The box script checks that, here before the build and again
# as the run's first step, and there is no flag past it.
#
# Exit status: the box script's. Inside the compute job this same script
# runs with --build-job.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="node-userns-root-e2e"
TESTS=(job_wall_linux tenant_wall_linux job_userns_linux)
BOX=node-userns-root-box.sh

build_job() {
    cd "$ROOT"
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    cargo build --locked -p k2-node --bin k2-node
    rm -rf "$OUT_REL"
    mkdir -p "$OUT_REL"
    local t exe
    for t in "${TESTS[@]}"; do
        exe="$(cargo test --locked -p k2-node --test "$t" --no-run --message-format=json \
            | python3 -c 'import json,sys
want = sys.argv[1]
for l in sys.stdin:
    try: m = json.loads(l)
    except ValueError: continue
    if m.get("reason") == "compiler-artifact" and m.get("target", {}).get("name") == want and m.get("executable"):
        print(m["executable"])' "$t")"
        [ -n "$exe" ] && [ -x "$exe" ] || { echo "FATAL: no $t test binary" >&2; exit 1; }
        cp "$exe" "$OUT_REL/$t"
    done
    cp "${CARGO_TARGET_DIR:-target}/debug/k2-node" "$OUT_REL/k2-node"
    if command -v strip >/dev/null; then
        strip --strip-debug "$OUT_REL"/*
    fi
    cp "$ROOT/scripts/ci/$BOX" "$OUT_REL/$BOX"
    git rev-parse HEAD > "$OUT_REL/COMMIT"
    (cd "$OUT_REL" && sha256sum -- * > "$tmp_sums" && cat "$tmp_sums" > SHA256SUMS && cat SHA256SUMS)
    rm -f "$tmp_sums"
}

if [ "${1:-}" = "--build-job" ]; then
    tmp_sums="$(mktemp)"
    build_job
    exit 0
fi

usage() { echo "usage: scripts/ci/node-userns-root-e2e.sh <ssh-host> [--sha REV] [--tenant-tests] | --bundle DIR [--sha REV]" >&2; exit 2; }
HOST=""
BUNDLE=""
SHA="HEAD"
BOX_ARGS=""
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="${2:?}"; shift 2 ;;
        --bundle) BUNDLE="${2:?}"; shift 2 ;;
        --tenant-tests) BOX_ARGS="--tenant-tests"; shift ;;
        -*) echo "unknown argument $1" >&2; usage ;;
        *) [ -z "$HOST" ] || usage; HOST="$1"; shift ;;
    esac
done
if [ -n "$BUNDLE" ]; then
    [ -z "$HOST" ] && [ -z "$BOX_ARGS" ] && [ ! -e "$BUNDLE" ] || { echo "--bundle takes a folder that isn't there yet, and no host" >&2; usage; }
else
    [ -n "$HOST" ] || usage
fi
DISTRO="${NODE_E2E_DISTRO-ubuntu@24.04}"
CLI="$(command -v k5 || command -v k2)" || { echo "FATAL: no k5 CLI" >&2; exit 1; }

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-node-userns-e2e.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

if [ -n "$HOST" ]; then
    echo "== check $HOST (no tenants, no running jobs, paused)"
    ssh "$HOST" "sudo bash -s -- --check" < "$ROOT/scripts/ci/$BOX" || { echo "FATAL: $HOST isn't fit for the root e2e (see above); nothing was built or changed" >&2; exit 3; }
fi

echo "== build on K2 Compute (${DISTRO:-any distro}, $SHA)"
distro_arg=()
[ -n "$DISTRO" ] && distro_arg=(--distro "$DISTRO")
if ! "$CLI" compute run --sha "$SHA" ${distro_arg[@]+"${distro_arg[@]}"} --needs cmake@3 --cpus 4 --mem 16G \
    --stall-timeout off --artifact "$OUT_REL/*" \
    -- bash scripts/ci/node-userns-root-e2e.sh --build-job 2>&1 | tee "$tmp/build.log"; then
    echo "FATAL: the build job didn't run or failed" >&2
    exit 1
fi
# The CLI names itself k2 or k5 in its lines.
job="$(sed -n -E 's/^\[k[25] compute\] job ([0-9a-f]+) on .*/\1/p' "$tmp/build.log" | head -1)"
[ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
mkdir -p "$tmp/out"
"$CLI" compute fetch "$job" --out "$tmp/out" --over-relay
dir="$(dirname "$(find "$tmp/out" -name SHA256SUMS -type f | head -1)")"
for f in k2-node "${TESTS[@]}" "$BOX" COMMIT SHA256SUMS; do
    [ -f "$dir/$f" ] || { echo "FATAL: fetched artifacts lack $f" >&2; exit 1; }
done

if [ -n "$BUNDLE" ]; then
    mkdir -p "$BUNDLE"
    cp "$dir"/* "$BUNDLE/"
    echo "== bundle: $BUNDLE (job $job, commit $(cat "$BUNDLE/COMMIT"))"
    exit 0
fi

echo "== copy to $HOST"
remote="$(ssh "$HOST" "mktemp -d /tmp/k2-node-userns-e2e.XXXXXX")"
case "$remote" in /tmp/k2-node-userns-e2e.*) ;; *) echo "FATAL: no folder on $HOST" >&2; exit 1 ;; esac
scp -q "$dir"/* "$HOST:$remote/"
echo "== run on $HOST (root)"
rc=0
ssh "$HOST" "sudo bash $remote/$BOX $BOX_ARGS" || rc=$?
ssh "$HOST" "rm -rf -- $remote" || { echo "FATAL: couldn't remove $remote on $HOST" >&2; rc=1; }
exit $rc
