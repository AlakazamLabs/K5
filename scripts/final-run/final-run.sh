#!/usr/bin/env bash
# final-run.sh: the release's final run as one command. It builds each brand
# once per node, splits the tests across the free compute nodes, counts the
# results itself (JUnit, vitest JSON, tests/cli rows; never an exit code),
# repeats only what failed, alone, and writes one report.
#
#   scripts/final-run/final-run.sh [--sha REV] [--brands "k2 k5"] [--slots 3]
#       [--shards-per-slot 2] [--cli-parts 6] [--web-shards 4]
#       [--parts rust,oneproc,cli,web,mac] [--tier standard|batch]
#       [--web-base BRAND=FILE]... [--out DIR] [--keep-caches|--clear-caches] [--plan]
#   scripts/final-run/final-run.sh --sha REV [--brands k5] [--rust FILTERSET]
#       [--crate NAME]... [--cli SCRIPT]... [--web FILE]... [--warm-from REV]
#                            a targeted run: only what is named, on the build
#                            this commit already has (slot 1's cache), else one
#                            build first: on the node of --warm-from's build, in
#                            its warm target folder (incremental), when given
#   scripts/final-run/final-run.sh --report DIR     count an earlier run again
#
# Nothing runs on this machine but `k5 compute` calls and the counter: every
# build and test is a compute job at --sha (a commit need not be pushed).
#
# How it runs (per brand; K2_BRAND_DIR is compiled in, so each brand builds):
#   build    one job per slot (--slots nodes, placed by K5), each with its own
#            --cache: two nextest archives (the workspace without src-tauri;
#            the test-hostile/test-signer/testkit suites) and the programs
#            tests/cli starts. Each node builds once; every later job of that
#            slot runs there (--cache-required) on what it built. Every job
#            checks out at the same path, so paths compiled into the tests hold.
#   shards   slots x shards-per-slot jobs, nextest --partition hash:I/N over
#            both archives, profile ci, one process per test, JUnit kept.
#   oneproc  slot 1: k2-daemon's lib+bins and k2-core's lib each started ONCE
#            with all their tests in one process (as cargo test runs them),
#            reds then run alone twice; red-only-in-one-process is its own list.
#   retry    after a brand's shards: each red test alone, twice:
#            red alone (real), green alone (interference), or flaky.
#   cli      tests/cli in --cli-parts jobs on the slots, each script with its
#            own HOME and its own fresh copy of the brand's programs (one
#            script rebuilding the server can't change what the next one runs).
#            The help-page suites (*study*) are left out: run by a person.
#   web      vitest --shard I/N in each brand (K5 writes the renderer's brand
#            file first and checks it), typecheck on shard 1.
#   mac      k2-core whole on a Mac node (the Trash and keychain tests).
#
# Local settings (not committed): .k2/final-run.conf, sourced if present:
#   AVOID=(node-a node-b)   nodes to keep off (one --avoid each; never a list)
#   MAC_NODE=node-m         the Mac for the mac part (else --os macos)
#   FR_COPY_LABELS='a|b'    extra federation labels for the K5 copies of tests/cli
#
# Known reds: scripts/final-run/known-reds.tsv (part, brand, name, reason, the
# item that fixes it, the release it must be gone by); shown, not counted as
# new while the commit's version is below that release. Web reds are compared
# with a base run instead (--web-base k5=FILE: a K5 suite result.json, or any
# {commit, failed: [[file, test, message]...]}): new = red now, not on the base.
# Anything else red is new. Parts this tool does not run are listed by name as
# left out, and the verdict then says the run is not complete.
#
# Caches: a full run keeps each brand's slot-1 build (fr-<sha8>-<brand>-1) for
# targeted runs on that commit and clears the others; --keep-caches keeps all,
# --clear-caches none. K5 evicts idle caches when a node needs the disk.
#
# Out: <out>/report.md (the table, time per part, slowest 20 tests, every
# red), <out>/report.json, and each job's log and files under <out>/jobs/.
# Exit: 0 green (every shard counted, no new red), 1 not green, 2 usage.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
K5="${FR_K5:-k5}"

usage() { sed -n '2,12p' "$0" >&2; exit 2; }
SHA=HEAD BRANDS="k2 k5" SLOTS=3 SPS=2 CLI_PARTS=6 WEB_SHARDS=4 PARTS="rust,oneproc,cli,web,mac"
TIER=standard OUT="" KEEP=0 PLAN=0 REPORT="" WEB_BASE=()
ONLY=0 ONLY_RUST="" ONLY_CLI=() ONLY_WEB=() WARM_FROM=""
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="$2"; shift 2 ;;
        --brands) BRANDS="$2"; shift 2 ;;
        --slots) SLOTS="$2"; shift 2 ;;
        --shards-per-slot) SPS="$2"; shift 2 ;;
        --cli-parts) CLI_PARTS="$2"; shift 2 ;;
        --web-shards) WEB_SHARDS="$2"; shift 2 ;;
        --parts) PARTS="$2"; shift 2 ;;
        --tier) TIER="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        --keep-caches) KEEP=1; shift ;;
        --clear-caches) KEEP=-1; shift ;;
        --rust) ONLY=1; ONLY_RUST="${ONLY_RUST:+($ONLY_RUST) | }($2)"; shift 2 ;;
        --crate) ONLY=1; ONLY_RUST="${ONLY_RUST:+$ONLY_RUST | }package($2)"; shift 2 ;;
        --cli) ONLY=1; ONLY_CLI+=("${2##*/}"); shift 2 ;;
        --web) ONLY=1; ONLY_WEB+=("$2"); shift 2 ;;
        --warm-from) WARM_FROM="$2"; shift 2 ;;
        --web-base) WEB_BASE+=("$2"); shift 2 ;;
        --plan) PLAN=1; shift ;;
        --report) REPORT="$2"; shift 2 ;;
        -h|--help) usage ;;
        *) echo "final-run: unknown argument $1" >&2; usage ;;
    esac
done
[ -n "$REPORT" ] && exec python3 "$HERE/count.py" report "$REPORT"
case "$TIER" in standard|batch) ;; *) echo "final-run: --tier standard or batch (Priority is for release-path jobs, at most 2 a workspace)" >&2; exit 2 ;; esac
has() { case ",$PARTS," in *",$1,"*) return 0 ;; esac; return 1; }

AVOID=() MAC_NODE="" FR_COPY_LABELS=""
[ -f "$ROOT/.k2/final-run.conf" ] && . "$ROOT/.k2/final-run.conf"
SHA="$(git -C "$ROOT" rev-parse --verify "$SHA^{commit}")" || { echo "final-run: no commit $SHA" >&2; exit 2; }
S8="${SHA:0:8}"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT="${OUT:-$ROOT/.k2/out/final-run/$S8-$STAMP}"
mkdir -p "$OUT/jobs"
printf '# name\tid\tkind\tbrand\tpart\tslot\tsubmitted\n' > "$OUT/jobs.tsv"
NSH=$((SLOTS * SPS))
for wb in ${WEB_BASE[@]+"${WEB_BASE[@]}"}; do
    b="${wb%%=*}"; f="${wb#*=}"
    [ -f "$f" ] || { echo "final-run: --web-base $wb: no such file" >&2; exit 2; }
    cp "$f" "$OUT/web-base-$b.json"
done
VERSION="$(git -C "$ROOT" show "$SHA:package.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["version"])')"
# What a release's final run also covers and this tool does not run (yet): named,
# so a green report never reads as a complete final run.
LEFT_OUT=(
    "Windows: the Windows build and its tests (the release assembler's Windows node)"
    "Linux ARM (aarch64): no ARM node is granted to this workspace"
    "macOS: k2-daemon's Mac-only tests and k5-cli on the Mac lane (only k2-core runs on the Mac here)"
    "DB drills: Postgres restore (two halves and many), roles and kept roles, by-name, the database drill, Supabase and PostgREST on PG 16 and PG 17"
    "Fence: the vendor CLIs inside the fence, and the fence kernel tests (they need a VM or root)"
    "Live suites: mail live, desktop live and the virtual desktop (xvfb), daemon extras (go), the airgap feature check, the root helper suite, the pane sweeps"
    "Gates: the CI quick gates, third-party notices, dependency-guard calls, packaging notices"
    "k2-sql's real-Postgres tests: they skip without a server (counted as ignored)"
    "src-tauri (package k2): the GUI shell crate is not in the archives"
)
has mac || LEFT_OUT+=("macOS k2-core: --parts left mac out")
# Every job the run means to have, so one never sent (a build that didn't
# start, a submit refused) counts as missing, never as absent from the table.
PLANNED=()
if [ "$ONLY" = 1 ]; then
    PARTS=""; LEFT_OUT=("everything not named: this is a targeted run")
    for b in $BRANDS; do
        [ -n "$ONLY_RUST" ] && PLANNED+=("only-rust-$b|shard|$b|filter")
        [ ${#ONLY_CLI[@]} -gt 0 ] && PLANNED+=("only-cli-$b|cli|$b|list")
        [ ${#ONLY_WEB[@]} -gt 0 ] && PLANNED+=("only-web-$b|web|$b|files")
    done
fi
for b in $BRANDS; do
    if has rust || has oneproc || has cli; then for k in $(seq 1 "$SLOTS"); do PLANNED+=("build-$b-$k|build|$b|build"); done; fi
    if has rust; then for i in $(seq 1 "$NSH"); do PLANNED+=("shard-$b-$i|shard|$b|$i/$NSH"); done; fi
    if has oneproc; then PLANNED+=("oneproc-$b-daemon|oneproc|$b|daemon" "oneproc-$b-core|oneproc|$b|core"); fi
    if has cli; then for i in $(seq 1 "$CLI_PARTS"); do PLANNED+=("cli-$b-$i|cli|$b|$i/$CLI_PARTS"); done; fi
    if has web; then for i in $(seq 1 "$WEB_SHARDS"); do PLANNED+=("web-$b-$i|web|$b|$i/$WEB_SHARDS"); done; fi
done
has mac && PLANNED+=("mac-k5|mac|k5|core")
python3 - "$OUT/run.json" "$SHA" "$STAMP" "$VERSION" "${#LEFT_OUT[@]}" "${LEFT_OUT[@]}" "${PLANNED[@]}" <<'PY'
import json, sys, time
n = int(sys.argv[5]); left = sys.argv[6:6 + n]
planned = [dict(zip(("name", "kind", "brand", "part"), x.split("|"))) for x in sys.argv[6 + n:]]
json.dump(dict(sha=sys.argv[2], started=int(time.time()), startedIso=sys.argv[3], version=sys.argv[4], leftOut=left, planned=planned), open(sys.argv[1], "w"))
PY
log() { echo "[final-run $(date -u +%H:%M:%S)] $*" | tee -a "$OUT/final-run.log" >&2; }
log "commit $SHA, brands $BRANDS, $SLOTS slots x $SPS shards, cli $CLI_PARTS parts, web $WEB_SHARDS shards, tier $TIER, out $OUT"

AV=(); for n in ${AVOID[@]+"${AVOID[@]}"}; do AV+=(--avoid "$n"); done
script() { cat "$HERE/jobs/common.sh" "$HERE/jobs/$1"; }
COPY_B64="$(base64 < "$HERE/cli_brand_copy.py" | tr -d '\n')"

# submit <name> <kind> <brand> <part> <slot> <expect> <job script> <env K=V,...> -- <compute options...>
submit() {
    local name="$1" kind="$2" brand="$3" part="$4" slot="$5" expect="$6" js="$7" envs="$8"; shift 9
    local ev=() out id
    # "FR_A=1,FR_B=x" — split only where a new FR_ setting starts, so a value
    # (a nextest filter, a file list) may hold commas.
    envs="${envs//,FR_/$'\x1f'FR_}"
    IFS=$'\x1f' read -r -a ev <<< "$envs"
    if [ "$PLAN" = 1 ]; then
        log "PLAN $name: $* -- env ${ev[*]} bash -c <$js>"
        printf '%s\tplan\t%s\t%s\t%s\t%s\t%s\n' "$name" "$kind" "$brand" "$part" "$slot" "$(date +%s)" >> "$OUT/jobs.tsv"
        echo plan; return 0
    fi
    out=$("$K5" compute run "$@" --detach --sha "$SHA" --tier "$TIER" --expect "$expect" --tag "fr-$S8-$name" \
        --stall-timeout 45m --artifact 'fr-out/*' -- env "${ev[@]}" bash -c "$(script "$js")" 2>&1 </dev/null)
    id=$(printf '%s\n' "$out" | grep -oE '^[0-9a-f]{8}$' | tail -1)
    if [ -z "$id" ]; then
        log "NOT SUBMITTED $name: $(printf '%s' "$out" | tr '\n' ' ' | cut -c1-300)"
        return 1
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$id" "$kind" "$brand" "$part" "$slot" "$(date +%s)" >> "$OUT/jobs.tsv"
    log "submitted $name $id ($(printf '%s\n' "$out" | grep -m1 -E 'placed on|held' | cut -c1-120))"
    echo "$id"
}

# collect <name> <id> <wait minutes>: ONE blocking wait, then one get, one
# logs and one fetch. A wait that runs out leaves the job alone and its
# results missing (the counter then says so).
collect() {
    local name="$1" id="$2" mins="$3" d="$OUT/jobs/$1" rc
    mkdir -p "$d"
    [ "$id" = plan ] && return 0
    "$K5" compute wait "$id" --quiet --timeout "${mins}m" >/dev/null 2>&1; rc=$?
    "$K5" compute get "$id" --json > "$d/get.json" 2>/dev/null
    "$K5" compute logs "$id" > "$d/log.txt" 2>&1
    [ "$rc" = 124 ] || "$K5" compute fetch "$id" --out "$d/files" --over-relay > "$d/fetch.txt" 2>&1
    log "ended $name $id wait=$rc $(python3 -c 'import json,sys;g=json.load(open(sys.argv[1]));print(g.get("node"),g.get("state"),"exit",g.get("exit"),"ran",g.get("durationSecs"),"s")' "$d/get.json" 2>/dev/null)"
    return "$rc"
}

# slot <brand> <k>: build on one node, then everything that runs on it.
slot() {
    local b="$1" k="$2" cache="fr-$S8-$1-$2" id pids=() i
    local on=(--cache "$cache" --cache-required)
    id=$(submit "build-$b-$k" build "$b" build "$k" 60m build.sh "FR_BRAND=$b" -- \
        --os linux --cache "$cache" --needs cmake@3,cargo-nextest --cpus 8 --mem 32G --timeout 2h ${AV[@]+"${AV[@]}"}) || return 1
    echo "$cache" >> "$OUT/caches.txt"
    collect "build-$b-$k" "$id" 200 || { log "build-$b-$k did not finish: its slot's jobs are not sent (the counter shows them missing)"; return 1; }
    [ "$PLAN" = 1 ] || grep -q 'FR BUILD DONE' "$OUT/jobs/build-$b-$k/log.txt" || { log "build-$b-$k failed"; return 1; }
    if has rust; then
        for i in $(seq "$k" "$SLOTS" "$NSH"); do
            ( id=$(submit "shard-$b-$i" shard "$b" "$i/$NSH" "$k" 40m rust.sh "FR_BRAND=$b,FR_MODE=shard,FR_PART=$i/$NSH" -- \
                "${on[@]}" --needs cmake@3,cargo-nextest --cpus 6 --mem 24G --timeout 2h) && collect "shard-$b-$i" "$id" 200 ) &
            pids+=($!)
        done
    fi
    # The daemon's one-process run on slot 1, k2-core's on slot 2 (1 when there is one slot).
    local core_slot=2; [ "$SLOTS" -ge 2 ] || core_slot=1
    if has oneproc && [ "$k" = 1 ]; then
        ( id=$(submit "oneproc-$b-daemon" oneproc "$b" daemon "$k" 75m rust.sh "FR_BRAND=$b,FR_MODE=oneproc,FR_BINARIES=k2-daemon k2-daemon::bin/k2-daemon" -- \
            "${on[@]}" --needs cmake@3,cargo-nextest --cpus 8 --mem 24G --timeout 2h) && collect "oneproc-$b-daemon" "$id" 200 ) &
        pids+=($!)
    fi
    if has oneproc && [ "$k" = "$core_slot" ]; then
        ( id=$(submit "oneproc-$b-core" oneproc "$b" core "$k" 40m rust.sh "FR_BRAND=$b,FR_MODE=oneproc,FR_BINARIES=k2-core" -- \
            "${on[@]}" --needs cmake@3,cargo-nextest --cpus 6 --mem 16G --timeout 2h) && collect "oneproc-$b-core" "$id" 200 ) &
        pids+=($!)
    fi
    if has cli; then
        for i in $(seq "$k" "$SLOTS" "$CLI_PARTS"); do
            ( id=$(submit "cli-$b-$i" cli "$b" "$i/$CLI_PARTS" "$k" 50m cli.sh "FR_BRAND=$b,FR_PART=$i/$CLI_PARTS,FR_COPY_PY_B64=$COPY_B64,FR_COPY_LABELS=$FR_COPY_LABELS" -- \
                "${on[@]}" --needs cmake@3,cargo-nextest,node@22,bun --cpus 3 --mem 12G --timeout 2h) && collect "cli-$b-$i" "$id" 200 ) &
            pids+=($!)
        done
    fi
    for p in ${pids[@]+"${pids[@]}"}; do wait "$p"; done
}

# brand <b>: its slots, then the retry of its red Rust tests on slot 1.
brand() {
    local b="$1" k pids=() list id
    for k in $(seq 1 "$SLOTS"); do slot "$b" "$k" & pids+=($!); done
    for p in "${pids[@]}"; do wait "$p"; done
    has rust && [ "$PLAN" = 0 ] || return 0
    list=$(python3 "$HERE/count.py" failed "$OUT" "$b")
    if [ -z "$list" ]; then log "$b: no red Rust test to retry"; return 0; fi
    if [ "$(printf '%s\n' "$list" | wc -l)" -gt 200 ]; then log "$b: over 200 red tests: no retry (a broken build, not single tests)"; return 0; fi
    grep -q 'FR BUILD DONE' "$OUT/jobs/build-$b-1/log.txt" 2>/dev/null || { log "$b: slot 1 has no build: no retry"; return 0; }
    id=$(submit "retry-$b" retry "$b" retry 1 30m rust.sh "FR_BRAND=$b,FR_MODE=retry,FR_TESTS_B64=$(printf '%s\n' "$list" | base64 | tr -d '\n')" -- \
        --cache "fr-$S8-$b-1" --cache-required --needs cmake@3,cargo-nextest --cpus 4 --mem 16G --timeout 2h) && collect "retry-$b" "$id" 200
}

web() {
    local b="$1" i pids=()
    for i in $(seq 1 "$WEB_SHARDS"); do
        ( id=$(submit "web-$b-$i" web "$b" "$i/$WEB_SHARDS" - 25m web.sh "FR_BRAND=$b,FR_PART=$i/$WEB_SHARDS" -- \
            --os linux --needs node@22,bun --cpus 4 --mem 10G --timeout 2h ${AV[@]+"${AV[@]}"}) && collect "web-$b-$i" "$id" 150 ) &
        pids+=($!)
    done
    for p in "${pids[@]}"; do wait "$p"; done
}

mac() {
    local where=(--os macos) id
    [ -n "$MAC_NODE" ] && where=("$MAC_NODE")
    id=$(submit "mac-k5" mac k5 core - 70m mac.sh "FR_BRAND=k5" -- "${where[@]}" --needs cmake@3,cargo-nextest --cpus 7 --mem 12G --timeout 2h) \
        && collect "mac-k5" "$id" 240
}

# cache_node <cache name>: the node that holds it, or nothing.
cache_node() {
    "$K5" compute cache list --name "$1" --json 2>/dev/null | python3 -c '
import json, sys
for n in json.load(sys.stdin).get("nodes", []):
    if any(c.get("name") == sys.argv[1] for c in n.get("caches") or []):
        print(n["node"]); break' "$1"
}

# only_brand <b>: a targeted run's Rust and tests/cli jobs for one brand, on the
# commit's slot-1 build; built first when no node holds it (incremental on the
# node and warm folder of --warm-from's build when given).
only_brand() {
    local b="$1" cache="fr-$S8-$1-1" node where id pids=()
    { [ -n "$ONLY_RUST" ] || [ ${#ONLY_CLI[@]} -gt 0 ]; } || return 0
    node=$(cache_node "$cache")
    if [ -n "$node" ]; then
        log "$b: the build of this commit is on $node ($cache): no build"
    else
        where=(--os linux ${AV[@]+"${AV[@]}"})
        if [ -n "$WARM_FROM" ]; then
            local w; w="$(git -C "$ROOT" rev-parse --verify "$WARM_FROM^{commit}")" || { log "no commit $WARM_FROM"; return 1; }
            node=$(cache_node "fr-${w:0:8}-$b-1")
            if [ -n "$node" ]; then where=("$node"); log "$b: building on $node, where ${w:0:10} was built (its warm target folder)"
            else log "$b: no node holds ${w:0:10}'s build: building where K5 places it"; fi
        fi
        id=$(submit "build-$b-1" build "$b" build 1 30m build.sh "FR_BRAND=$b" -- \
            "${where[@]}" --cache "$cache" --needs cmake@3,cargo-nextest --cpus 8 --mem 32G --timeout 2h) || return 1
        echo "$cache" >> "$OUT/caches.txt"
        collect "build-$b-1" "$id" 200 && grep -q 'FR BUILD DONE' "$OUT/jobs/build-$b-1/log.txt" || { log "build-$b-1 failed"; return 1; }
    fi
    local on=(--cache "$cache" --cache-required)
    if [ -n "$ONLY_RUST" ]; then
        ( id=$(submit "only-rust-$b" shard "$b" filter 1 10m rust.sh "FR_BRAND=$b,FR_MODE=shard,FR_FILTER=$ONLY_RUST" -- \
            "${on[@]}" --needs cmake@3,cargo-nextest --cpus 6 --mem 24G --timeout 2h) && collect "only-rust-$b" "$id" 150 ) &
        pids+=($!)
    fi
    if [ ${#ONLY_CLI[@]} -gt 0 ]; then
        ( id=$(submit "only-cli-$b" cli "$b" list 1 10m cli.sh "FR_BRAND=$b,FR_LIST=${ONLY_CLI[*]},FR_COPY_PY_B64=$COPY_B64,FR_COPY_LABELS=$FR_COPY_LABELS" -- \
            "${on[@]}" --needs cmake@3,cargo-nextest,node@22,bun --cpus 3 --mem 12G --timeout 2h) && collect "only-cli-$b" "$id" 150 ) &
        pids+=($!)
    fi
    for p in ${pids[@]+"${pids[@]}"}; do wait "$p"; done
}

only_web() {
    local b="$1" id
    id=$(submit "only-web-$b" web "$b" files - 5m web.sh "FR_BRAND=$b,FR_FILES=${ONLY_WEB[*]}" -- \
        --os linux --needs node@22,bun --cpus 4 --mem 10G --timeout 2h ${AV[@]+"${AV[@]}"}) && collect "only-web-$b" "$id" 60
}

T0=$SECONDS
all=()
if [ "$ONLY" = 1 ]; then
    for b in $BRANDS; do
        only_brand "$b" & all+=($!)
        [ ${#ONLY_WEB[@]} -gt 0 ] && { only_web "$b" & all+=($!); }
    done
fi
for b in $BRANDS; do
    if has rust || has oneproc || has cli; then brand "$b" & all+=($!); fi
    if has web; then web "$b" & all+=($!); fi
done
has mac && { mac & all+=($!); }
for p in ${all[@]+"${all[@]}"}; do wait "$p"; done
log "all jobs ended after $(( (SECONDS - T0) / 60 ))m"
if [ "$KEEP" != 1 ] && [ "$PLAN" = 0 ] && [ -f "$OUT/caches.txt" ]; then
    while IFS= read -r c; do
        # Slot 1's build stays for targeted runs on this commit (unless --clear-caches).
        case "$c" in *-1) [ "$KEEP" = -1 ] || { log "cache $c kept for targeted runs"; continue; } ;; esac
        "$K5" compute cache clear --name "$c" >/dev/null 2>&1 && log "cache $c cleared" || log "cache $c: clear refused or gone"
    done < "$OUT/caches.txt"
fi
[ "$PLAN" = 1 ] && exit 0
python3 "$HERE/count.py" report "$OUT"
rc=$?
log "report: $OUT/report.md (exit $rc)"
exit $rc
