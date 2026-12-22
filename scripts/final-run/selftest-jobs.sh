#!/usr/bin/env bash
# selftest-jobs.sh: the job scripts' own refusals, run here with bash and git only. A fake cargo
# (and k5, nextest) is first on PATH and fails the case if anything calls it: every case must end
# before any build or test runs. Each case must exit non-zero and say why.
#   - a build job without --cache (no K2_JOB_CACHE) refuses;
#   - a reader (shard, retry, one-process, tests/cli) on a cache that holds another commit's build
#     (the stale-slot case: a cache, or before dd441a99d2 a warm slot, left by an earlier build)
#     refuses, never runs it;
#   - a reader on a cache whose build didn't finish (no DONE) refuses;
#   - a reader with no cache at all refuses.
# Exit 0 only when every case refused for its own reason.
set -uo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/repo" "$T/home"
for tool in cargo k5 k2 cargo-nextest; do
    printf '#!/bin/sh\necho "CALLED %s $*" >> "%s/called"\nexit 99\n' "$tool" "$T" > "$T/bin/$tool"; chmod +x "$T/bin/$tool"
done
# flock (Linux's util-linux; none on macOS): a stand-in that takes the lock at once, so the cases
# test what the scripts check once they hold it.
printf '#!/bin/sh\n[ -n "$FR_FAKE_FLOCK_FAIL" ] && exit 1\nexit 0\n' > "$T/bin/flock"; chmod +x "$T/bin/flock"
( cd "$T/repo" && git init -q && git -c user.email=t@example.invalid -c user.name=t commit -q --allow-empty -m one \
  && git -c user.email=t@example.invalid -c user.name=t commit -q --allow-empty -m two ) || { echo "selftest-jobs: git setup failed"; exit 1; }
HEAD=$(git -C "$T/repo" rev-parse HEAD); OLD=$(git -C "$T/repo" rev-parse HEAD~1)
mkcache() { # mkcache <dir> <commit or -> <done 0|1> [brand]
    rm -rf "$1"; mkdir -p "$1/target"; : > "$1/.lock"; echo "main" > "$1/ARCHIVES"; echo "${4:-k5}" > "$1/BRAND"
    [ "$2" = - ] || echo "$2" > "$1/COMMIT"; [ "$3" = 1 ] && date > "$1/DONE"; return 0
}
bad=0; n=0
case_() { # case_ <title> <expect text> <script> <env K=V...>
    local title="$1" want="$2" js="$3"; shift 3
    n=$((n + 1)); rm -f "$T/called"
    out=$(cd "$T/repo" && env -i PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" TMPDIR="$T" FR_NO_TICKER=1 "$@" bash -c "$(cat "$HERE/jobs/common.sh" "$HERE/jobs/$js")" 2>&1 </dev/null); rc=$?
    if [ "$rc" != 0 ] && printf '%s' "$out" | grep -q -- "$want" && [ ! -s "$T/called" ]; then echo "ok   $title"
    else bad=$((bad + 1)); echo "FAIL $title (exit $rc; $(printf '%s' "$out" | grep 'FR FATAL' | head -1)$( [ -s "$T/called" ] && echo "; it ran: $(head -1 "$T/called")"))"; fi
}
case_ "a build job without --cache refuses" "no --cache" build.sh FR_BRAND=k5 FR_GROUP=core FR_FEATSETS_B64=Cg==
mkcache "$T/c1" "$OLD" 1
case_ "a shard on a cache holding another commit's build refuses" "not of this job's commit" rust.sh K2_JOB_CACHE="$T/c1" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
case_ "a one-process run on a cache holding another commit's build refuses" "not of this job's commit" rust.sh K2_JOB_CACHE="$T/c1" FR_BRAND=k5 FR_MODE=oneproc FR_BINARIES=x
case_ "a retry on a cache holding another commit's build refuses" "not of this job's commit" rust.sh K2_JOB_CACHE="$T/c1" FR_BRAND=k5 FR_MODE=retry FR_TESTS_B64=
case_ "a tests/cli job on a cache holding another commit's build refuses" "another commit" cli.sh K2_JOB_CACHE="$T/c1" FR_BRAND=k5 FR_PART=1/1 FR_COPY_PY_B64=Cg==
mkcache "$T/c2" - 1
case_ "a shard on a cache with no recorded commit refuses" "not of this job's commit" rust.sh K2_JOB_CACHE="$T/c2" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
mkcache "$T/c3" "$HEAD" 0
case_ "a shard on a cache whose build didn't finish refuses" "no finished build" rust.sh K2_JOB_CACHE="$T/c3" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
case_ "a shard with no cache refuses" "no finished build" rust.sh FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
mkcache "$T/c4" "$HEAD" 1 k2
case_ "a shard on a cache holding the other brand's build refuses" "brand k2, not k5" rust.sh K2_JOB_CACHE="$T/c4" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
case_ "a tests/cli job on a cache holding the other brand's build refuses" "brand k2, not k5" cli.sh K2_JOB_CACHE="$T/c4" FR_BRAND=k5 FR_PART=1/1 FR_COPY_PY_B64=Cg==
case_ "a reader takes the shared lock before it checks the build (a held lock wins over a missing DONE)" "still holds it" rust.sh K2_JOB_CACHE="$T/c3" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1 FR_FAKE_FLOCK_FAIL=1
mkdir -p "$T/c5"; mkdir -p "$T/c6"
case_ "a shard on a cache the node emptied (dropped over its disk share) refuses and says so" "it is empty" rust.sh K2_JOB_CACHE="$T/c6" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
case_ "a tests/cli job on a cache the node emptied refuses and says so" "it is empty" cli.sh K2_JOB_CACHE="$T/c6" FR_BRAND=k5 FR_PART=1/1 FR_COPY_PY_B64=Cg==
case_ "a shard on a cache no build ever held (no lock file) refuses" "no finished build" rust.sh K2_JOB_CACHE="$T/c5" FR_BRAND=k5 FR_MODE=shard FR_PART=1/1
case_ "a tests/cli job with no cache refuses" "no finished build" cli.sh FR_BRAND=k5 FR_PART=1/1 FR_COPY_PY_B64=Cg==
# A tests/cli job that runs: a script that leaves a stray file behind is undone, and the job's own
# results table survives it (the undo removed fr-out/ and every result after the first).
mkdir -p "$T/repo2/tests/cli"
printf '#!/bin/bash\necho stray > stray.txt\nexit 0\n' > "$T/repo2/tests/cli/a_leaves_a_file.sh"
printf '#!/bin/bash\nexit 0\n' > "$T/repo2/tests/cli/b_ok.sh"
( cd "$T/repo2" && git init -q && git add -A && git -c user.email=t@example.invalid -c user.name=t commit -q -m one ) || { echo "selftest-jobs: git setup failed"; exit 1; }
printf '#!/bin/sh\nexit 0\n' > "$T/bin/bun"; chmod +x "$T/bin/bun"
printf '#!/bin/sh\n[ "$1" = -k ] && shift 2\nshift\nexec "$@"\n' > "$T/bin/timeout"; chmod +x "$T/bin/timeout"
mkcache "$T/c7" "$(git -C "$T/repo2" rev-parse HEAD)" 1 k2; mkdir -p "$T/c7/bins/debug"
n=$((n + 1)); rm -f "$T/called"
out=$(cd "$T/repo2" && env -i PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" TMPDIR="$T" FR_NO_TICKER=1 K2_JOB_CACHE="$T/c7" FR_BRAND=k2 FR_PART=1/1 bash -c "$(cat "$HERE/jobs/common.sh" "$HERE/jobs/cli.sh")" 2>&1 </dev/null); rc=$?
rows=$(wc -l < "$T/repo2/fr-out/cli.tsv" 2>/dev/null | tr -d ' ')
printf "%s\n" "$out" | tail -5 >&2
if [ "$rc" = 0 ] && [ "$rows" = 4 ] && [ ! -e "$T/repo2/stray.txt" ] && ! printf '%s' "$out" | grep -q 'No such file'; then
    echo "ok   a tests/cli job keeps its results table when a script leaves files behind (4 rows of 4 runs, the stray file undone)"
else bad=$((bad + 1)); echo "FAIL a tests/cli job keeps its results table (exit $rc, rows ${rows:-none}; $(printf '%s' "$out" | grep -E 'FATAL|No such' | head -2 | tr '\n' ' '))"; fi
# A table that can't be written is the job's failure at once, never a quiet loss.
printf '#!/bin/bash\nrm -rf fr-out; : > fr-out\nexit 0\n' > "$T/repo2/tests/cli/a_leaves_a_file.sh"; git -C "$T/repo2" -c user.email=t@example.invalid -c user.name=t commit -qam two
echo "$(git -C "$T/repo2" rev-parse HEAD)" > "$T/c7/COMMIT"
n=$((n + 1))
out=$(cd "$T/repo2" && env -i PATH="$T/bin:/usr/bin:/bin" HOME="$T/home" TMPDIR="$T" FR_NO_TICKER=1 K2_JOB_CACHE="$T/c7" FR_BRAND=k2 FR_PART=1/1 bash -c "$(cat "$HERE/jobs/common.sh" "$HERE/jobs/cli.sh")" 2>&1 </dev/null); rc=$?
if [ "$rc" != 0 ] && printf '%s' "$out" | grep -q "results table"; then echo "ok   a tests/cli job whose results table can't be written fails loudly"
else bad=$((bad + 1)); echo "FAIL a tests/cli job whose results table can't be written (exit $rc; $(printf '%s' "$out" | grep FATAL | head -1))"; fi
# The slots: two groups' builds on node-a (2 slots for this server) and one on node-b (1 slot), 4 + 1
# workers taking 12 jobs from two pools: never more at once on a node than its share, each job once.
n=$((n + 1))
(
    OUT="$T/slotrun"; mkdir -p "$OUT/slots" "$OUT/pool/k5-g1.claims" "$OUT/pool/k5-g2.claims" "$OUT/busy"
    log() { :; }; FR_SLOT_POLL=0.1
    printf '{"nodes":[{"name":"node-a","grant":{"maxParallel":2}},{"name":"node-b","grant":{"maxParallel":1}}]}' > "$OUT/nodes.json"
    . "$HERE/slots.sh"
    for i in 1 2 3 4 5 6; do echo "j1-$i|x"; done > "$OUT/pool/k5-g1"
    for i in 1 2 3 4 5 6; do echo "j2-$i|x"; done > "$OUT/pool/k5-g2"
    work() { # work <group> <node>
        local line name
        while line=$(pool_take k5 "$1"); do
            name="${line%%|*}"; slot_take "$2" "$name" >/dev/null
            echo "$name" >> "$OUT/ran"
            ls "$OUT/slots/$2" | wc -l | tr -d ' ' | sed "s/^/$2 /" >> "$OUT/seen"
            sleep 0.3; slot_give "$name"
        done
    }
    work g1 node-a & work g1 node-a & work g2 node-a & work g2 node-a & work g2 node-b & wait
    [ "$(sort "$OUT/ran" | uniq | wc -l | tr -d ' ')" = 12 ] && [ "$(wc -l < "$OUT/ran" | tr -d ' ')" = 12 ] || exit 1
    awk '$1=="node-a" && $2>2 {e=1} $1=="node-b" && $2>1 {e=1} END {exit e}' "$OUT/seen"
) && echo "ok   no node runs more of the run's jobs at once than its share, and every pooled job runs once" \
  || { bad=$((bad + 1)); echo "FAIL the slots: a node ran more than its share at once, or a job ran twice or never"; }
echo "selftest-jobs: $((n - bad)) of $n as expected"
[ "$bad" = 0 ]
