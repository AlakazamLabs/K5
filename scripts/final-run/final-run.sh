#!/usr/bin/env bash
# final-run.sh: the release's final run as one command. It builds each brand
# once per node, splits the tests across the free compute nodes, counts the
# results itself (JUnit, vitest JSON, tests/cli rows; never an exit code),
# repeats only what failed, alone, and writes one report.
#
#   scripts/final-run/final-run.sh [--sha REV] [--brands "k2 k5"]
#       [--groups "daemon:3:4 k5cli:1:2 core:1:3"] [--cli-parts 12] [--web-shards 4]
#       [--parts rust,oneproc,cli,web,mac] [--tier standard|batch]
#       [--avoid NODE]... [--no-avoid] [--web-base BRAND=FILE]...
#       [--out DIR] [--keep-caches|--clear-caches] [--plan]
#   scripts/final-run/final-run.sh --sha REV [--brands k5] [--rust FILTERSET]
#       [--crate NAME]... [--group daemon|k5cli|core]... [--cli SCRIPT]...
#       [--web FILE]... [--warm-from REV | --node NODE [--warm]]
#                            a targeted run: only what is named (a --rust filter
#                            looks in every group's build unless --group or
#                            --crate names where; --rust and --crate filters are
#                            OR'ed: to narrow, use --group), on the build
#                            this commit already has (a kept slot-1 cache), else
#                            one build first: on the node of --warm-from's build,
#                            in its warm target folder (incremental, FR_WARM=1:
#                            jobs/build.sh says what decides "unchanged"), when
#                            given (no node holds one: cold). --node builds there
#                            on purpose; --warm asks for an incremental build in
#                            that node's folder. A full run always builds cold.
#   scripts/final-run/final-run.sh --report DIR     count an earlier run again
#
# Nothing runs on this machine but `k5 compute` calls and the counter: every
# build and test is a compute job at --sha (a commit need not be pushed).
#
# How it runs (per brand; K2_BRAND_DIR is compiled in, so each brand builds):
#   build    the workspace in three groups (jobs/build.sh): daemon (k2-daemon
#            and the programs tests/cli starts), k5cli (k5-cli), core (every
#            other crate, and the test-hostile/test-signer/testkit suites).
#            --groups name:replicas:shards: a group is built once on each of
#            its replica nodes (placed one at a time, each kept off the nodes
#            of the builds before it), each with its own --cache. Every later
#            job of that replica runs there (--cache-required) on what it built.
#            Every job checks out at the same path, so paths compiled in hold.
#   shards   per group, nextest --partition hash:I/N over its archives, the
#            shards round-robin on its replicas; profile ci, one process per
#            test, JUnit kept.
#   oneproc  test binaries started ONCE with all their tests in one process (as
#            cargo test runs them): k2-daemon lib+bins, k2-core (lib + tests),
#            k2-daemon's integration binaries, k5-cli, the other crates; reds
#            then run alone twice. Judged against every shard of the brand.
#   retry    after a brand's shards: each NEW red test alone, twice:
#            red alone (real), green alone twice (not reproduced), or flaky.
#   cli      tests/cli in --cli-parts jobs on the slots, each script with its
#            own HOME and its own fresh copy of the brand's programs, the
#            brand set (a script that builds, builds this brand).
#            The help-page suites (*study*) are left out: run by a person.
#   web      vitest --shard I/N in each brand (K5 writes the renderer's brand
#            file first and checks it), typecheck on shard 1.
#   mac      k2-core whole on a Mac node, each brand (Trash and keychain tests).
#
# Nodes to keep off: --avoid NODE (one per node), and AVOID=(...) in the local
# settings; a run with neither refuses to start unless --no-avoid says so.
# Local settings (not committed): .k2/final-run.conf, sourced if present:
#   AVOID=(node-a node-b)   nodes to keep off (release nodes while an rc builds)
#   MAC_NODE=node-m         the Mac for the mac part (else --os macos)
#   FR_COPY_LABELS='a|b'    extra federation labels for the K5 copies of tests/cli
#
# Known reds: scripts/final-run/known-reds.tsv (part, brand, name, reason, the
# item that fixes it, the release X.Y.Z it must be gone by; a pre-release of
# X.Y.Z already counts as X.Y.Z). A row past its release makes the run RED.
# Web reds are compared with a base run (--web-base k5=FILE, a K5 suite
# result.json): new = red now and not red on the base for the same first error
# line. Parts this tool does not run are listed as left out, and the verdict
# says so. count.py selftest (run first, every time) feeds every known way a
# part can fail or go unrun and checks each comes out RED.
#
# Caches: names carry a run nonce (fr-<sha8>-<nonce>-<brand>-<slot>), so two
# runs of one commit never share or clear each other's. A finished full run
# keeps each brand's slot-1 build for targeted runs and clears the rest;
# --keep-caches keeps all, --clear-caches none. Stopped (INT/TERM), the run
# cancels its unfinished jobs and clears its caches.
#
# Out: <out>/report.md (the table, time per phase, slowest 20 tests, every
# red), <out>/report.json, and each job's log and files under <out>/jobs/.
# Exit: 0 green, 1 red, 2 usage.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
K5="${FR_K5:-k5}"

usage() { sed -n '2,20p' "$0" >&2; exit 2; }
SHA=HEAD BRANDS="k2 k5" WS_GROUPS="daemon:3:4 k5cli:1:2 core:1:3" CLI_PARTS=12 WEB_SHARDS=4 PARTS="rust,oneproc,cli,web,mac,gates"
TIER=standard OUT="" KEEP=0 PLAN=0 REPORT="" WEB_BASE=() CLI_AVOID=() NO_AVOID=0
ONLY=0 ONLY_RUST="" ONLY_CLI=() ONLY_WEB=() WARM_FROM="" ONLY_GROUPS="" WARM=0 ON_NODE=""
group_of() { case "$1" in k2-daemon) echo daemon ;; k5-cli) echo k5cli ;; *) echo core ;; esac; }
while [ $# -gt 0 ]; do
    case "$1" in
        --sha) SHA="$2"; shift 2 ;;
        --brands) BRANDS="$2"; shift 2 ;;
        --groups) WS_GROUPS="$2"; shift 2 ;;
        --cli-parts) CLI_PARTS="$2"; shift 2 ;;
        --web-shards) WEB_SHARDS="$2"; shift 2 ;;
        --parts) PARTS="$2"; shift 2 ;;
        --tier) TIER="$2"; shift 2 ;;
        --out) OUT="$2"; shift 2 ;;
        --avoid) CLI_AVOID+=("$2"); shift 2 ;;
        --no-avoid) NO_AVOID=1; shift ;;
        --keep-caches) KEEP=1; shift ;;
        --clear-caches) KEEP=-1; shift ;;
        --web-base) WEB_BASE+=("$2"); shift 2 ;;
        --rust) ONLY=1; ONLY_RUST="${ONLY_RUST:+($ONLY_RUST) | }($2)"; shift 2 ;;
        --crate) ONLY=1; ONLY_RUST="${ONLY_RUST:+$ONLY_RUST | }package($2)"; ONLY_GROUPS="$ONLY_GROUPS $(group_of "$2")"; shift 2 ;;
        --group) case "$2" in daemon|k5cli|core) ONLY_GROUPS="$ONLY_GROUPS $2" ;; *) echo "final-run: --group daemon, k5cli or core" >&2; exit 2 ;; esac; shift 2 ;;
        --cli) ONLY=1; ONLY_CLI+=("${2##*/}"); shift 2 ;;
        --web) ONLY=1; ONLY_WEB+=("$2"); shift 2 ;;
        --warm-from) WARM_FROM="$2"; shift 2 ;;
        --warm) WARM=1; shift ;;
        --node) ON_NODE="$2"; shift 2 ;;
        --plan) PLAN=1; shift ;;
        --report) REPORT="$2"; shift 2 ;;
        -h|--help) usage ;;
        *) echo "final-run: unknown argument $1" >&2; usage ;;
    esac
done
[ -n "$REPORT" ] && exec python3 "$HERE/count.py" report "$REPORT"
# Combinations that would quietly do something else are refused.
[ -z "$ONLY_GROUPS" ] || [ -n "$ONLY_RUST" ] || { echo "final-run: --group narrows a --rust (or --crate) run; give one" >&2; exit 2; }
[ -z "$ON_NODE" ] || [ -z "$WARM_FROM" ] || { echo "final-run: --node and --warm-from both say where to build: give one" >&2; exit 2; }
[ -z "$WARM_FROM" ] || [ "$ONLY" = 1 ] || { echo "final-run: --warm-from is for targeted runs (a full run builds cold)" >&2; exit 2; }
[ -z "$ON_NODE" ] || [ "$ONLY" = 1 ] || { echo "final-run: --node is for targeted runs" >&2; exit 2; }
[ -z "$WARM_FROM" ] || git -C "$ROOT" rev-parse --verify -q "$WARM_FROM^{commit}" >/dev/null || { echo "final-run: --warm-from $WARM_FROM is no commit" >&2; exit 2; }
die() { echo "final-run: $*" >&2; exit 2; }
case "$TIER" in standard|batch) ;; *) die "--tier standard or batch (Priority is for release-path jobs, at most 2 a workspace)" ;; esac
for b in $BRANDS; do case "$b" in k2|k5) ;; *) die "--brands: '$b' is not k2 or k5" ;; esac; done
[ -n "$BRANDS" ] || die "--brands is empty"
IFS=',' read -r -a _parts <<< "$PARTS"
for p in ${_parts[@]+"${_parts[@]}"}; do case "$p" in rust|oneproc|cli|web|mac|gates) ;; *) die "--parts: '$p' is not one of rust,oneproc,cli,web,mac,gates" ;; esac; done
for n in "$CLI_PARTS" "$WEB_SHARDS"; do case "$n" in ''|*[!0-9]*|0) die "--cli-parts and --web-shards are whole numbers above 0" ;; esac; done
seen_g=""
for g in $WS_GROUPS; do
    IFS=: read -r gn gr gs <<< "$g"
    case "$gn" in daemon|k5cli|core) ;; *) die "--groups: '$gn' is not daemon, k5cli or core" ;; esac
    case "$gr$gs" in ''|*[!0-9]*) die "--groups: $g is name:replicas:shards" ;; esac
    [ "$gr" -ge 1 ] && [ "$gs" -ge 1 ] || die "--groups: $g needs at least one replica and one shard"
    seen_g="$seen_g $gn"
done
for gn in daemon k5cli core; do case " $seen_g " in *" $gn "*) ;; *) die "--groups must name daemon, k5cli and core (each part of the workspace is built somewhere)" ;; esac; done
# The groups a targeted --rust filter looks in: those --group/--crate named, else all three.
rust_groups() { if [ -n "$ONLY_GROUPS" ]; then printf '%s\n' $ONLY_GROUPS | sort -u | tr '\n' ' '; else echo "daemon k5cli core"; fi; }
grp() { local g; for g in $WS_GROUPS; do [ "${g%%:*}" = "$1" ] && { IFS=: read -r _ GR GS <<< "$g"; return 0; }; done; return 1; }   # sets GR, GS
has() { case ",$PARTS," in *",$1,"*) return 0 ;; esac; return 1; }

AVOID=() MAC_NODE="" FR_COPY_LABELS=""
[ -f "$ROOT/.k2/final-run.conf" ] && . "$ROOT/.k2/final-run.conf"
AVOID+=(${CLI_AVOID[@]+"${CLI_AVOID[@]}"})
for n in ${AVOID[@]+"${AVOID[@]}"}; do [ "$n" = "$ON_NODE" ] && die "--node $ON_NODE is on the avoid list"; done
[ "$WARM" = 0 ] || [ -n "$ON_NODE" ] || die "--warm needs --node (or use --warm-from REV)"
[ ${#AVOID[@]} -gt 0 ] || [ "$NO_AVOID" = 1 ] || die "no node to keep off: give --avoid NODE (release nodes while an rc may build), AVOID=(...) in .k2/final-run.conf, or --no-avoid"
SHA="$(git -C "$ROOT" rev-parse --verify "$SHA^{commit}")" || die "no commit $SHA"
S8="${SHA:0:8}"
NONCE="$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
OUT="${OUT:-$ROOT/.k2/out/final-run/$S8-$STAMP}"
mkdir -p "$OUT/jobs"
printf '# name\tid\tkind\tbrand\tpart\tslot\tsubmitted\n' > "$OUT/jobs.tsv"
: > "$OUT/caches.txt"
log() { echo "[final-run $(date -u +%H:%M:%S)] $*" | tee -a "$OUT/final-run.log" >&2; }
echo $$ > "$OUT/final-run.pid"   # to stop the run: kill -TERM "$(cat <out>/final-run.pid)" (its trap cancels and clears)

# The counter proves itself first, and the known-red list must be valid.
python3 "$HERE/count.py" selftest > "$OUT/selftest.txt" 2>&1 || { cat "$OUT/selftest.txt" >&2; die "count.py selftest failed: the counter can't be trusted"; }
cp "$HERE/known-reds.tsv" "$OUT/known-reds.tsv"
cp "$HERE/oneproc-baseline.tsv" "$OUT/oneproc-baseline.tsv"
VERSION="$(git -C "$ROOT" show "$SHA:package.json" | python3 -c 'import json,sys;print(json.load(sys.stdin)["version"])')" || die "no version in package.json at $SHA"
# Bad or expired rows fail here, in a second, not after hours of compute.
python3 "$HERE/count.py" check-known "$OUT/known-reds.tsv" "$VERSION" >&2 || die "known-reds.tsv has bad or expired rows for $VERSION"
python3 "$HERE/lint_tables.py" "$HERE/gates.tsv" "$HERE/feature-sets.tsv" >&2 || die "gates.tsv or feature-sets.tsv has bad rows"
cp "$HERE/gates.tsv" "$HERE/feature-sets.tsv" "$OUT/"
for wb in ${WEB_BASE[@]+"${WEB_BASE[@]}"}; do
    b="${wb%%=*}"; f="${wb#*=}"
    [ -f "$f" ] || die "--web-base $wb: no such file"
    cp "$f" "$OUT/web-base-$b.json"
done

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
    "Doc tests: cargo test --doc (k5-agent-proto, kessel-grid, kessel-wire); nextest runs none"
    "k2-sql's real-Postgres tests: they skip without a server (counted as ignored)"
    "src-tauri (package k2): the GUI shell crate is not in the archives"
)
for p in rust oneproc cli web mac gates; do has "$p" || LEFT_OUT+=("$p: --parts left it out"); done

# Every job the run means to have, so one never sent (a build that didn't
# start, a submit refused) counts as missing, never as absent from the table.
# tag|group|replica|binaries|left out: the one-process runs, each on a replica of the group that built its binaries.
ONEPROC_SETS=("daemon|daemon|1|k2-daemon k2-daemon::bin/*|" "it|daemon|2|k2-daemon::*|k2-daemon::bin/*"
              "core|core|1|k2-core k2-core::*|"
              # harness = false targets (k2-ptyd::restart_k5, kessel-pty::restart, kessel-term::restart_survival) list their own entries
              # and run each scenario as its own role: they have no one-process form; their shards run them.
              "crates|core|1|*|k2-core k2-core::* k2-ptyd::restart_k5 kessel-pty::restart kessel-term::restart_survival" "k5cli|k5cli|1|k5-cli k5-cli::*|")
PLANNED=()
MODE=full
if [ "$ONLY" = 1 ]; then
    MODE=targeted; PARTS=""; LEFT_OUT=("everything not named: this is a targeted run")
    for b in $BRANDS; do
        [ -n "$ONLY_RUST" ] && for gn in $(rust_groups); do PLANNED+=("only-rust-$b-$gn|shard|$b|filter"); done
        [ ${#ONLY_CLI[@]} -gt 0 ] && PLANNED+=("only-cli-$b|cli|$b|list")
        [ ${#ONLY_WEB[@]} -gt 0 ] && PLANNED+=("only-web-$b|web|$b|files")
    done
fi
for b in $BRANDS; do
    if has rust; then for g in $WS_GROUPS; do IFS=: read -r gn gr gs <<< "$g"; for i in $(seq 1 "$gs"); do PLANNED+=("shard-$b-$gn-$i|shard|$b|$i/$gs"); done; done; fi
    if has oneproc; then for s in "${ONEPROC_SETS[@]}"; do PLANNED+=("oneproc-$b-${s%%|*}|oneproc|$b|${s%%|*}"); done; fi
    if has cli; then for i in $(seq 1 "$CLI_PARTS"); do PLANNED+=("cli-$b-$i|cli|$b|$i/$CLI_PARTS"); done; fi
    if has web; then for i in $(seq 1 "$WEB_SHARDS"); do PLANNED+=("web-$b-$i|web|$b|$i/$WEB_SHARDS"); done; PLANNED+=("web-$b-1|typecheck|$b|1/$WEB_SHARDS"); fi
    if has mac; then PLANNED+=("mac-$b|mac|$b|core"); fi
done
# The gates (gates.tsv) once per lane, in the K5 brand.
# The msrv lane runs on the crate's own rust-version (kessel-term's, from its Cargo.toml at the commit).
MSRV=$(git -C "$ROOT" show "$SHA:crates/kessel-term/Cargo.toml" 2>/dev/null | sed -nE 's/^rust-version *= *"([0-9.]+)".*/\1/p' | head -1)
if has gates; then
    PLANNED+=("gates-linux|gates|k5|linux"); has mac && PLANNED+=("gates-mac|gates|k5|mac")
    if [ -n "$MSRV" ]; then PLANNED+=("gates-msrv|gates|k5|msrv"); else LEFT_OUT+=("gates msrv lane: no rust-version for kessel-term at this commit"); fi
    LEFT_OUT+=("osc-5377 minimum Rust (1.81): standalone-check.sh writes resolver 3, which cargo reads only from 1.84; checked in osc-5377's own repository")
fi
[ ${#PLANNED[@]} -gt 0 ] || die "nothing to run: check --parts, --brands and the targeted flags"
python3 - "$OUT/run.json" "$SHA" "$STAMP" "$VERSION" "$MODE" "$NONCE" "${#LEFT_OUT[@]}" "${LEFT_OUT[@]}" "${PLANNED[@]}" <<'PY'
import json, sys, time
a = sys.argv
n = int(a[7]); left = a[8:8 + n]
planned = [dict(zip(("name", "kind", "brand", "part"), x.split("|"))) for x in a[8 + n:]]
json.dump(dict(sha=a[2], started=int(time.time()), startedIso=a[3], version=a[4], mode=a[5], nonce=a[6], leftOut=left, planned=planned), open(a[1], "w"))
PY
log "commit $SHA ($VERSION), $MODE run, nonce $NONCE, brands $BRANDS, ${#PLANNED[@]} jobs planned, tier $TIER, out $OUT"

AV=(); for n in ${AVOID[@]+"${AVOID[@]}"}; do AV+=(--avoid "$n"); done
# Each node's share for this server (its grant's maxParallel): no more of this run's jobs go to a
# node at once than that (the rest wait here, not in the node's queue behind each other).
mkdir -p "$OUT/slots"
[ "$PLAN" = 1 ] || "$K5" compute nodes --json > "$OUT/nodes.json" 2>/dev/null || log "no node list: every node counts as 1 slot"
. "$HERE/slots.sh"
# Nodes that give this server fewer than 2 slots: a build (3 to 18 jobs read it, one at a time there) goes elsewhere when it can.
LOW_SHARE=(); [ -f "$OUT/nodes.json" ] && while read -r n; do [ -n "$n" ] && LOW_SHARE+=(--avoid "$n"); done < <(python3 -c '
import json, sys
for x in json.load(open(sys.argv[1])).get("nodes", []):
    if int((x.get("grant") or {}).get("maxParallel") or 1) < 2: print(x.get("name"))' "$OUT/nodes.json" 2>/dev/null)
script() { cat "$HERE/jobs/common.sh" "$HERE/jobs/$1"; }
COPY_B64="$(base64 < "$HERE/cli_brand_copy.py" | tr -d '\n')"
FEAT_B64="$(base64 < "$HERE/feature-sets.tsv" | tr -d '\n')"
GATES_B64="$(base64 < "$HERE/gates.tsv" | tr -d '\n')"

# Stopped half way: cancel what this run sent and hasn't finished, clear its caches.
on_stop() {
    trap - INT TERM
    log "stopped: cancelling this run's unfinished jobs and clearing its caches"
    # Our own background workers first (by pid), so none sends a job after this.
    # The whole tree of each, deepest first (by pid: only this run's own processes).
    tree() { local c; for c in $(pgrep -P "$1" 2>/dev/null); do tree "$c"; done; echo "$1"; }
    for p in ${all[@]+"${all[@]}"}; do for q in $(tree "$p"); do kill -TERM "$q" 2>/dev/null; done; done
    awk -F'\t' '!/^#/ && $2 != "plan" {print $1 "\t" $2}' "$OUT/jobs.tsv" | while IFS=$'\t' read -r n id; do
        [ -s "$OUT/jobs/$n/get.json" ] && continue
        "$K5" compute cancel "$id" --force --why "final-run stopped" >/dev/null 2>&1 && log "cancelled $n $id"
    done
    while IFS=$'\t' read -r c _; do [ -n "$c" ] && "$K5" compute cache clear --name "$c" >/dev/null 2>&1 && log "cache $c cleared"; done < "$OUT/caches.txt"
    exit 130
}
all=()
trap on_stop INT TERM

# submit <name> <kind> <brand> <part> <slot> <expect> <job script> <env FR_K=V,...> -- <compute options...>
submit() {
    local name="$1" kind="$2" brand="$3" part="$4" slot="$5" expect="$6" js="$7" envs="$8"; shift 9
    local ev=() out id
    # "FR_A=1,FR_B=x": split only where a new FR_ setting starts, so a value
    # (a nextest filter, a file list) may hold commas.
    envs="${envs//,FR_/$'\x1f'FR_}"
    IFS=$'\x1f' read -r -a ev <<< "$envs"
    if [ "$PLAN" = 1 ]; then
        log "PLAN $name: $* -- env ${ev[*]:0:3} bash -c <$js>"
        printf '%s\tplan\t%s\t%s\t%s\t%s\t%s\n' "$name" "$kind" "$brand" "$part" "$slot" "$(date +%s)" >> "$OUT/jobs.tsv"
        echo "plan node-planned"; return 0
    fi
    out=$("$K5" compute run "$@" --detach --sha "$SHA" --tier "$TIER" --expect "$expect" --tag "fr-$S8-$NONCE-$name" \
        --stall-timeout 45m --artifact 'fr-out/*' -- env "${ev[@]}" bash -c "$(script "$js")" 2>&1 </dev/null)
    id=$(printf '%s\n' "$out" | grep -oE '^[0-9a-f]{8}$' | tail -1)
    if [ -z "$id" ]; then
        log "NOT SUBMITTED $name: $(printf '%s' "$out" | tr '\n' ' ' | cut -c1-300)"
        return 1
    fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$id" "$kind" "$brand" "$part" "$slot" "$(date +%s)" >> "$OUT/jobs.tsv"
    log "submitted $name $id ($(printf '%s\n' "$out" | grep -m1 -E 'placed on|planned for|held' | cut -c1-120))"
    # The id, and the node K5 placed or plans it on (for spreading the builds).
    echo "$id $(printf '%s\n' "$out" | grep -m1 -oE '(placed on|planned for) [A-Za-z0-9_.-]+' | awk '{print $3}')"
}

# collect <name> <id> <wait minutes>: ONE blocking wait, then one get, one
# logs and one fetch. The wait covers the queue too, so it is long (FR_WAIT_MIN,
# default 1440): on a busy fleet a job may wait hours for a slot, and the job's
# own --timeout bounds its run. A wait that still runs out cancels the job (it
# is this run's), and the counter shows its results missing.
collect() {
    local name="$1" id="$2" mins="$3" d="$OUT/jobs/$1" rc
    mkdir -p "$d"
    [ "$id" = plan ] && return 0
    mins="${FR_WAIT_MIN:-1440}"   # (the third argument is kept for callers; the wait covers the queue)
    "$K5" compute wait "$id" --quiet --timeout "${mins}m" >/dev/null 2>&1; rc=$?
    [ "$rc" = 124 ] && "$K5" compute cancel "$id" --force --why "final-run: no result after ${mins} min" >/dev/null 2>&1 && log "cancelled $name $id: no result after ${mins} min"
    "$K5" compute get "$id" --json > "$d/get.json" 2>/dev/null
    "$K5" compute logs "$id" > "$d/log.txt" 2>&1
    if [ "$rc" != 124 ]; then
        "$K5" compute fetch "$id" --out "$d/files" --over-relay > "$d/fetch.txt" 2>&1
        echo $? > "$d/fetch.rc"   # the counter refuses a job whose files didn't all arrive
    fi
    log "ended $name $id wait=$rc $(python3 -c 'import json,sys;g=json.load(open(sys.argv[1]));print(g.get("node"),g.get("state"),"exit",g.get("exit"),"ran",g.get("durationSecs"),"s")' "$d/get.json" 2>/dev/null)"
    return "$rc"
}

# A job pinned to its build's node (--cache-required) that hasn't started after
# about the time a cold build of its group takes would cost more waiting than
# building: it is taken back (only while still queued) and sent to a spare
# build of the group on another node, built once for every job that moves
# (FR_PIN_WAIT_MIN overrides the wait; 0 turns moving off). Measured on the
# fleet (12-22): cold builds daemon ~51 min, core ~13-15, k5cli ~13; pinned
# jobs waited 15-40 min behind other workspaces' jobs on their cache's node.
pin_wait() { [ -n "${FR_PIN_WAIT_MIN:-}" ] && { echo "$FR_PIN_WAIT_MIN"; return; }; case "$1" in daemon) echo 50 ;; *) echo 15 ;; esac; }

# spare_cache <brand> <group> <busy node>: one spare build of the group per run,
# kept off the busy node; every job that moves waits for it. Prints its cache, or nothing.
spare_cache() {
    local b="$1" g="$2" busy="$3" f="$OUT/spare-$1-$2" cache="fr-$S8-$NONCE-$1-${2}9" r i
    if mkdir "$f.lock" 2>/dev/null; then
        log "$b $g: a spare build off $busy, for the jobs that waited too long there"
        r=$(submit "build-$b-${g}9" build "$b" build "$g" 60m build.sh "FR_BRAND=$b,FR_GROUP=$g$(build_jobs "$g"),FR_FEATSETS_B64=$FEAT_B64" -- \
            --os linux --cache "$cache" --needs cmake@3,cargo-nextest,node@22 $(build_size "$g") --timeout 2h ${AV[@]+"${AV[@]}"} ${busy:+--avoid "$busy"}) || { echo FAILED > "$f"; return 1; }
        printf '%s\tbuild-%s-%s9\n' "$cache" "$b" "$g" >> "$OUT/caches.txt"
        if collect "build-$b-${g}9" "${r%% *}" 0 && grep -q '^FR BUILD DONE' "$OUT/jobs/build-$b-${g}9/log.txt"; then echo "$cache" > "$f"; else echo FAILED > "$f"; fi
    fi
    # The others wait for the first one's build (a local file, no compute call).
    for i in $(seq 1 $(( ${FR_WAIT_MIN:-1440} * 4 + 240 ))); do [ -s "$f" ] && break; sleep 15; done   # as long as the spare's own wait
    [ "$(cat "$f" 2>/dev/null)" = FAILED ] || cat "$f" 2>/dev/null
}

run_on() { # run_on <name> <kind> <brand> <part> <group> <expect> <script> <envs> <cache> <wait> <compute options...>
    local name="$1" kind="$2" brand="$3" part="$4" slot="$5" expect="$6" js="$7" envs="$8" cache="$9" wait="${10}" r id pw rc st node spare; shift 10
    r=$(submit "$name" "$kind" "$brand" "$part" "$slot" "$expect" "$js" "$envs" -- --cache "$cache" --cache-required "$@") || return 1
    id="${r%% *}"
    pw=$(pin_wait "$slot")
    if [ "$PLAN" = 0 ] && [ "$pw" -gt 0 ] && [ "$kind" != retry ]; then
        "$K5" compute wait "$id" --quiet --timeout "${pw}m" >/dev/null 2>&1; rc=$?
        if [ "$rc" = 124 ]; then
            st=$("$K5" compute get "$id" --json 2>/dev/null | python3 -c 'import json,sys;g=json.load(sys.stdin);print(g.get("state",""),g.get("node") or "")' 2>/dev/null)
            node="${st#* }"
            if [ "${st%% *}" = queued ]; then
                "$K5" compute cancel "$id" --if-queued --why "final-run: waited ${pw} min on its build's node; moved to a spare build" >/dev/null 2>&1
                # A cancel on a shared node's queue can take a moment: one short blocking wait for
                # the job to end (cancelled), or to have started after all (then it runs on).
                "$K5" compute wait "$id" --quiet --timeout 3m >/dev/null 2>&1
                st="$("$K5" compute get "$id" --json 2>/dev/null | python3 -c 'import json,sys;print(json.load(sys.stdin).get("state",""))' 2>/dev/null) $node"
            fi
            # Moved only if it is now cancelled (never a started job); anything else is collected as usual.
            if [ "${st%% *}" = cancelled ]; then
                printf '%s\t%s\t%s\n' "$id" "$name" "$((pw * 60))" >> "$OUT/moved.tsv"
                log "$name $id waited ${pw} min on $node without starting: moved to a spare build"
                spare=$(spare_cache "$brand" "$slot" "$node")
                [ -n "$spare" ] || { log "$name: no spare build; its results stay missing"; return 1; }
                r=$(submit "$name" "$kind" "$brand" "$part" "$slot" "$expect" "$js" "$envs" -- --cache "$spare" --cache-required "$@") || return 1
                id="${r%% *}"
            fi
        fi
    fi
    collect "$name" "$id" "$wait"
}

# The jobs that read a group's build go in one pool per brand and group, longest first; every
# finished build of the group (its replicas) takes them from it, as many at once as its node gives
# this server slots (slot_take), so no node gets more of them than its share, and a node that
# finishes early takes more.
pool_init() { # pool_init <brand> <group>: the pool's lines: name|kind|part|expect|script|envs|options
    local b="$1" g="$2" f="$OUT/pool/$1-$2" i s GR GS
    grp "$g"; mkdir -p "$OUT/pool" "$f.claims"; : > "$f"
    if has oneproc; then
        for s in "${ONEPROC_SETS[@]}"; do
            IFS='|' read -r tag og orep bins excl <<< "$s"
            [ "$og" = "$g" ] || continue
            echo "oneproc-$b-$tag|oneproc|$tag|75m|rust.sh|FR_BRAND=$b,FR_MODE=oneproc,FR_BINARIES=$bins,FR_EXCLUDE=$excl|--needs cmake@3,cargo-nextest,node@22 --cpus 8 --mem 24G --timeout 2h" >> "$f"
        done
    fi
    if has rust; then
        for i in $(seq 1 "$GS"); do
            echo "shard-$b-$g-$i|shard|$i/$GS|40m|rust.sh|FR_BRAND=$b,FR_MODE=shard,FR_PART=$i/$GS|--needs cmake@3,cargo-nextest,node@22 --cpus 6 --mem 24G --timeout 2h" >> "$f"
        done
    fi
    if has cli && [ "$g" = daemon ]; then
        for i in $(seq 1 "$CLI_PARTS"); do
            echo "cli-$b-$i|cli|$i/$CLI_PARTS|50m|cli.sh|FR_BRAND=$b,FR_PART=$i/$CLI_PARTS,FR_COPY_PY_B64=$COPY_B64,FR_COPY_LABELS=$FR_COPY_LABELS|--needs cmake@3,cargo-nextest,node@22,bun --cpus 3 --mem 12G --timeout 2h" >> "$f"
        done
    fi
}
# pool_worker <brand> <group> <cache> <node> <n>: the build's slot n: takes jobs until the pool is empty.
pool_worker() {
    local b="$1" g="$2" cache="$3" node="$4" line name kind part expect js envs opts o
    local w="slot-${cache#fr-}-$5" t0
    while :; do
        # The slot first, then the job: a worker waiting on a busy node holds no job another
        # build could have run (no head-of-line wait); an empty pool gives the slot back.
        t0=$SECONDS
        [ "$PLAN" = 1 ] || FR_HOLD_LOG=0 slot_take "$node" "$w" >/dev/null
        line=$(pool_take "$b" "$g") || { slot_give "$w"; break; }
        IFS='|' read -r name kind part expect js envs opts <<< "$line"
        [ $((SECONDS - t0)) -gt 0 ] && printf '%s\t%s\t%s\n' "$name" "$node" "$((SECONDS - t0))" >> "$OUT/holds.tsv"
        read -r -a o <<< "$opts"
        run_on "$name" "$kind" "$b" "$part" "$g" "$expect" "$js" "$envs" "$cache" 200 "${o[@]}"
        slot_give "$w"
    done
    return 0
}
# replica_jobs <brand> <group> <replica> <build id>: wait for that build, then take its share of the pool.
replica_jobs() {
    local b="$1" g="$2" r="$3" bid="$4" cache="fr-$S8-$NONCE-$1-$2$3" pids=() node k share
    collect "build-$b-$g$r" "$bid" 200; local rc=$?
    slot_give "build-$b-$g$r"
    [ "$rc" = 0 ] || { log "build-$b-$g$r did not finish: its jobs go to the group's other builds (the counter shows any left missing)"; return 1; }
    [ "$PLAN" = 1 ] || grep -q '^FR BUILD DONE' "$OUT/jobs/build-$b-$g$r/log.txt" || { log "build-$b-$g$r failed"; return 1; }
    node=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("node") or "")' "$OUT/jobs/build-$b-$g$r/get.json" 2>/dev/null)
    [ -n "$node" ] || node=unknown   # (slot_take "" would count every node's entries)
    share=1; [ "$PLAN" = 1 ] || share=$(node_share "$node")
    log "build-$b-$g$r on ${node:-?}: $share slot(s) there for this server: takes jobs from the $b $g pool"
    for k in $(seq 1 "$share"); do pool_worker "$b" "$g" "$cache" "$node" "$k" & pids+=($!); done
    for p in ${pids[@]+"${pids[@]}"}; do wait "$p"; done
}

# retry_new <brand> <cache-of-group function>: after the brand's shards, each new red
# Rust test alone, twice, on replica 1 of the group whose build it came from.
retry_new() {
    local b="$1" list g cache
    list=$(python3 "$HERE/count.py" failed "$OUT" "$b")
    if [ -z "$list" ]; then log "$b: no new red Rust test to retry"; return 0; fi
    if [ "$(printf '%s\n' "$list" | wc -l)" -gt 200 ]; then log "$b: over 200 new red tests: no retry (a broken build, not single tests)"; return 0; fi
    for g in $(printf '%s\n' "$list" | cut -f1 | sort -u); do
        cache=$(group_cache "$b" "$g")
        [ -n "$cache" ] || { log "$b: no build of group $g to retry on"; continue; }
        run_on "retry-$b-$g" retry "$b" retry "$g" 30m rust.sh "FR_BRAND=$b,FR_MODE=retry,FR_TESTS_B64=$(printf '%s\n' "$list" | awk -F'\t' -v g="$g" '$1==g' | cut -f2- | base64 | tr -d '\n')" \
            "$cache" 200 --needs cmake@3,cargo-nextest,node@22 --cpus 4 --mem 16G --timeout 2h &
    done
    wait
}
# group_cache <brand> <group>: replica 1's cache of this run (full runs), or the one a targeted run uses.
group_cache() {
    if [ "$PLAN" = 1 ]; then echo "fr-$S8-$NONCE-$1-${2}1"
    elif [ -f "$OUT/use-caches.txt" ]; then awk -v k="$1-$2" '$1==k{print $2}' "$OUT/use-caches.txt"
    else grep -q '^FR BUILD DONE' "$OUT/jobs/build-$1-${2}1/log.txt" 2>/dev/null && echo "fr-$S8-$NONCE-$1-${2}1"; fi
}

web_jobs() {
    local b="$1" i pids=() r
    for i in $(seq 1 "$WEB_SHARDS"); do
        ( r=$(submit "web-$b-$i" web "$b" "$i/$WEB_SHARDS" - 25m web.sh "FR_BRAND=$b,FR_PART=$i/$WEB_SHARDS" -- \
            --os linux --needs node@22,bun --cpus 4 --mem 10G --timeout 2h ${AV[@]+"${AV[@]}"}) && collect "web-$b-$i" "${r%% *}" 150 ) &
        pids+=($!)
    done
    for p in "${pids[@]}"; do wait "$p"; done
}

mac_job() {
    local b="$1" where=(--os macos ${AV[@]+"${AV[@]}"}) r
    # A Mac named in the settings is pinned on purpose (the fast Mac lane): --avoid can't go with a named node.
    [ -n "$MAC_NODE" ] && where=("$MAC_NODE")
    r=$(submit "mac-$b" mac "$b" core - 20m mac.sh "FR_BRAND=$b,FR_FEATSETS_B64=$FEAT_B64" -- "${where[@]}" --needs cmake@3,cargo-nextest,node@22 --cpus 7 --mem 12G --timeout 2h) \
        && collect "mac-$b" "${r%% *}" 240
}

# The kept builds, by what they hold: builds-index.tsv (local, beside the runs) has one line per kept
# cache: commit, brand, group, cache, node, when. A cache is named by the run that made it, but a warm
# build can make it hold a later commit; the index says what it holds now, and the reader's own
# COMMIT check in the job has the last word.
INDEX="$ROOT/.k2/out/final-run/builds-index.tsv"
# find_build <commit> <brand> <group>: "node cache" of a kept build of that commit, if its cache is
# still there on a node this run may use.
find_build() {
    [ -f "$INDEX" ] || return 0
    local line; line=$(awk -F'\t' -v c="$1" -v b="$2" -v g="$3" '$1==c && $2==b && $3==g' "$INDEX" | tail -1)
    [ -n "$line" ] || return 0
    local cache node; cache=$(printf '%s' "$line" | cut -f4); node=$(printf '%s' "$line" | cut -f5)
    "$K5" compute cache list --json 2>/dev/null | python3 -c '
import json, sys
cache, node, avoid = sys.argv[1], sys.argv[2], set(sys.argv[3:])
for n in json.load(sys.stdin).get("nodes", []):
    if n["node"] == node and n["node"] not in avoid and n.get("online", True) and any(c.get("name") == cache for c in n.get("caches") or []):
        print(node, cache); sys.exit(0)' "$cache" "$node" ${AVOID[@]+"${AVOID[@]}"}
}
# index_build <cache> <brand> <group> <job>: record that this cache (on its build job's node) holds this commit.
index_build() {
    local node; node=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1])).get("node") or "")' "$OUT/jobs/$4/get.json" 2>/dev/null)
    [ -n "$node" ] || return 0
    mkdir -p "$(dirname "$INDEX")"; touch "$INDEX"
    # One line per (cache, node): the older one goes; written whole, then renamed into place.
    python3 - "$INDEX" "$1" "$node" "$SHA" "$2" "$3" "$(date -u +%FT%TZ)" <<'PY'
import os, sys
p, cache, node, sha, brand, group, when = sys.argv[1:8]
keep = [l for l in open(p) if l.rstrip("\n").split("\t")[3:5] != [cache, node]]
keep.append("\t".join([sha, brand, group, cache, node, when]) + "\n")
tmp = f"{p}.tmp.{os.getpid()}"
open(tmp, "w").writelines(keep)
os.replace(tmp, p)
PY
}

# only_brand <b>: a targeted run's Rust and tests/cli jobs for one brand, on a kept
# replica-1 build of each group of this commit; a group with none is built first
# (on the node, and in the warm target folder, of --warm-from's build when given).
only_brand() {
    local b="$1" g found cache where r pids=() groups="" warm
    [ -n "$ONLY_RUST" ] && groups="$(rust_groups)"
    [ ${#ONLY_CLI[@]} -gt 0 ] && case " $groups " in *" daemon "*) ;; *) groups="$groups daemon" ;; esac
    [ -n "$groups" ] || return 0
    for g in $groups; do
        # --node builds there on purpose, whatever builds of this commit exist elsewhere.
        found=""; [ -n "$ON_NODE" ] || found=$(find_build "$SHA" "$b" "$g")
        if [ -n "$found" ]; then
            cache="${found#* }"; log "$b $g: this commit's build is on ${found%% *} ($cache): no build"
        else
            cache="fr-$S8-$NONCE-$b-${g}1"; where=(--os linux ${AV[@]+"${AV[@]}"}); warm=0
            if [ -n "$ON_NODE" ]; then
                where=("$ON_NODE"); warm=$WARM
                # A warm build on a named node keeps one cache per brand and group there.
                [ "$warm" = 1 ] && cache="fr-warm-$b-${g}1"
                log "$b $g: building on $ON_NODE as asked ($([ "$warm" = 1 ] && echo "warm, cache $cache" || echo cold))"
            elif [ -n "$WARM_FROM" ]; then
                local w; w="$(git -C "$ROOT" rev-parse --verify "$WARM_FROM^{commit}")" || { log "no commit $WARM_FROM"; return 1; }
                found=$(find_build "$w" "$b" "$g")
                # Warm only on the node that holds that build (its folder's tree says brand, group and commit).
                # The earlier build's own cache (its target is in it) becomes this commit's: built on in place.
                if [ -n "$found" ]; then where=("${found%% *}"); cache="${found#* }"; warm=1; log "$b $g: building on ${found%% *} in ${w:0:10}'s cache $cache (warm; it now holds this commit)"
                else log "$b $g: no node holds a build of ${w:0:10}: building cold where K5 places it"; fi
            fi
            r=$(submit "build-$b-${g}1" build "$b" build "$g" 30m build.sh "FR_BRAND=$b,FR_GROUP=$g$(build_jobs "$g"),FR_FEATSETS_B64=$FEAT_B64$([ "$warm" = 1 ] && echo ",FR_WARM=1")" -- \
                "${where[@]}" --cache "$cache" --needs cmake@3,cargo-nextest,node@22 $(build_size "$g") --timeout 2h) || return 1
            printf '%s\tbuild-%s-%s1\n' "$cache" "$b" "$g" >> "$OUT/caches.txt"
            ( collect "build-$b-${g}1" "${r%% *}" 200 ) || true
            [ "$PLAN" = 1 ] || grep -q '^FR BUILD DONE' "$OUT/jobs/build-$b-${g}1/log.txt" || { log "build-$b-${g}1 failed"; continue; }
        fi
        echo "$b-$g $cache" >> "$OUT/use-caches.txt"
    done
    for g in $groups; do
        cache=$(group_cache "$b" "$g"); [ -n "$cache" ] || continue
        if [ -n "$ONLY_RUST" ] && case " $(rust_groups) " in *" $g "*) true ;; *) false ;; esac; then
            run_on "only-rust-$b-$g" shard "$b" filter "$g" 10m rust.sh "FR_BRAND=$b,FR_MODE=shard,FR_FILTER=$ONLY_RUST" "$cache" 150 \
                --needs cmake@3,cargo-nextest,node@22 --cpus 6 --mem 24G --timeout 2h & pids+=($!)
        fi
        if [ ${#ONLY_CLI[@]} -gt 0 ] && [ "$g" = daemon ]; then
            run_on "only-cli-$b" cli "$b" list "$g" 10m cli.sh "FR_BRAND=$b,FR_LIST=${ONLY_CLI[*]},FR_COPY_PY_B64=$COPY_B64,FR_COPY_LABELS=$FR_COPY_LABELS" "$cache" 150 \
                --needs cmake@3,cargo-nextest,node@22,bun --cpus 3 --mem 12G --timeout 2h & pids+=($!)
        fi
    done
    for p in ${pids[@]+"${pids[@]}"}; do wait "$p"; done
    [ -n "$ONLY_RUST" ] && retry_new "$b"
}

# The size of a group's build job, and its cargo jobs (the daemon's ~115 test
# binaries each link the whole daemon: fewer at once keeps the links in memory).
build_size() { case "$1" in daemon) echo "--cpus 8 --mem 36G" ;; core) echo "--cpus 8 --mem 32G" ;; *) echo "--cpus 8 --mem 24G" ;; esac; }
build_jobs() { case "$1" in daemon) echo ",FR_BUILD_JOBS=6" ;; *) echo "" ;; esac; }

only_web() {
    local b="$1" r
    r=$(submit "only-web-$b" web "$b" files - 5m web.sh "FR_BRAND=$b,FR_FILES=${ONLY_WEB[*]}" -- \
        --os linux --needs node@22,bun --cpus 4 --mem 10G --timeout 2h ${AV[@]+"${AV[@]}"}) && collect "only-web-$b" "${r%% *}" 60
}

gates_job() {
    local lane="$1" where r needs=cmake@3,cargo-nextest,node@22
    if [ "$lane" = mac ]; then where=(--os macos ${AV[@]+"${AV[@]}"}); [ -n "$MAC_NODE" ] && where=("$MAC_NODE")
    else where=(--os linux ${AV[@]+"${AV[@]}"}); fi
    # The msrv lane: that Rust for the whole job (RUSTUP_TOOLCHAIN over the repo's pin).
    [ "$lane" = msrv ] && needs="cmake@3,rust@$MSRV"
    r=$(submit "gates-$lane" gates k5 "$lane" - 60m gates.sh "FR_BRAND=k5,FR_LANE=$lane,FR_MSRV=$MSRV,FR_GATES_B64=$GATES_B64" -- \
        "${where[@]}" --needs "$needs" --cpus 6 --mem 12G --timeout 2h) && collect "gates-$lane" "${r%% *}" 0
}

T0=$SECONDS
if [ "$ONLY" = 1 ]; then
    for b in $BRANDS; do
        only_brand "$b" & all+=($!)
        [ ${#ONLY_WEB[@]} -gt 0 ] && { only_web "$b" & all+=($!); }
    done
else
    for b in $BRANDS; do has web && { web_jobs "$b" & all+=($!); }; has mac && { mac_job "$b" & all+=($!); }; done
    has gates && { gates_job linux & all+=($!); }
    has gates && [ -n "$MSRV" ] && { gates_job msrv & all+=($!); }
    has gates && has mac && { gates_job mac & all+=($!); }
    if has rust || has oneproc || has cli; then
        # The builds go out one at a time, each kept off the nodes the earlier
        # ones were placed or planned on, so the slots land on different nodes.
        used=()   # (bash 3.2 here: no associative arrays; the ids go to builds.tsv)
        : > "$OUT/builds.tsv"
        maxr=1; for g in $WS_GROUPS; do IFS=: read -r _ gr _ <<< "$g"; [ "$gr" -gt "$maxr" ] && maxr=$gr; done
        for r in $(seq 1 "$maxr"); do
            for g in $WS_GROUPS; do
                IFS=: read -r gn gr _ <<< "$g"
                [ "$r" -le "$gr" ] || continue
                for b in $BRANDS; do
                    cache="fr-$S8-$NONCE-$b-$gn$r"; spread=(); mine=()
                    for n in ${used[@]+"${used[@]}"}; do spread+=(--avoid "${n#*=}"); done
                    # The fallback still keeps a replica off the nodes of its own group's earlier replicas.
                    for n in ${used[@]+"${used[@]}"}; do [ "${n%%=*}" = "$b-$gn" ] && mine+=(--avoid "${n#*=}"); done
                    opts=(--os linux --cache "$cache" --needs cmake@3,cargo-nextest,node@22 $(build_size "$gn") --timeout 2h ${AV[@]+"${AV[@]}"})
                    low=(${LOW_SHARE[@]+"${LOW_SHARE[@]}"})
                    out=$(submit "build-$b-$gn$r" build "$b" build "$gn" 60m build.sh "FR_BRAND=$b,FR_GROUP=$gn$(build_jobs "$gn"),FR_FEATSETS_B64=$FEAT_B64" -- "${opts[@]}" ${spread[@]+"${spread[@]}"} ${low[@]+"${low[@]}"}) \
                        || out=$(submit "build-$b-$gn$r" build "$b" build "$gn" 60m build.sh "FR_BRAND=$b,FR_GROUP=$gn$(build_jobs "$gn"),FR_FEATSETS_B64=$FEAT_B64" -- "${opts[@]}" ${spread[@]+"${spread[@]}"}) \
                        || out=$(submit "build-$b-$gn$r" build "$b" build "$gn" 60m build.sh "FR_BRAND=$b,FR_GROUP=$gn$(build_jobs "$gn"),FR_FEATSETS_B64=$FEAT_B64" -- "${opts[@]}" ${mine[@]+"${mine[@]}"}) \
                        || { log "build-$b-$gn$r not sent"; continue; }
                    printf '%s\tbuild-%s-%s%s\n' "$cache" "$b" "$gn" "$r" >> "$OUT/caches.txt"
                    n="${out#* }"; [ -n "$n" ] && [ "$n" != "$out" ] && [ "$n" != node-planned ] && { used+=("$b-$gn=$n"); slot_mark "$n" "build-$b-$gn$r"; }
                    printf '%s %s %s %s\n' "$b" "$gn" "$r" "${out%% *}" >> "$OUT/builds.tsv"
                done
            done
        done
        for b in $BRANDS; do for g in $WS_GROUPS; do pool_init "$b" "${g%%:*}"; done; done
        for b in $BRANDS; do
            ( pids=()
              while read -r bb g r id; do [ "$bb" = "$b" ] && { replica_jobs "$b" "$g" "$r" "$id" & pids+=($!); }; done < "$OUT/builds.tsv"
              for p in ${pids[@]+"${pids[@]}"}; do wait "$p"; done
              has rust && retry_new "$b" ) &
            all+=($!)
        done
    fi
fi
for p in ${all[@]+"${all[@]}"}; do wait "$p"; done
log "all jobs ended after $(( (SECONDS - T0) / 60 ))m"
trap - INT TERM
# --keep-caches keeps every cache; its finished replica-1 builds still go in the index.
if [ "$KEEP" = 1 ] && [ "$PLAN" = 0 ]; then
    while IFS=$'\t' read -r c job; do
        case "$job" in build-*-daemon1|build-*-k5cli1|build-*-core1)
            grep -q '^FR BUILD DONE' "$OUT/jobs/$job/log.txt" 2>/dev/null || continue
            bg="${job#build-}"; index_build "$c" "${bg%%-*}" "$(g="${bg#*-}"; echo "${g%1}")" "$job" ;;
        esac
    done < "$OUT/caches.txt"
fi
if [ "$KEEP" != 1 ] && [ "$PLAN" = 0 ]; then
    while IFS=$'\t' read -r c job; do
        [ -n "$c" ] || continue
        # Each group's replica-1 build (and a warm build's cache) stays for targeted runs, when its own
        # build job finished (a broken cache would stop the next targeted run); it goes in the index.
        case "$job" in build-*-daemon1|build-*-k5cli1|build-*-core1)
            if [ "$KEEP" != -1 ] && grep -q '^FR BUILD DONE' "$OUT/jobs/$job/log.txt" 2>/dev/null; then
                bg="${job#build-}"; bb="${bg%%-*}"; gg="${bg#*-}"; gg="${gg%1}"
                index_build "$c" "$bb" "$gg" "$job"
                log "cache $c kept for targeted runs (k5 compute cache clear --name $c)"; continue
            fi ;;
        esac
        "$K5" compute cache clear --name "$c" >/dev/null 2>&1 && log "cache $c cleared" || log "cache $c: clear refused or gone"
    done < "$OUT/caches.txt"
fi
[ "$PLAN" = 1 ] && exit 0
python3 "$HERE/count.py" report "$OUT"
rc=$?
log "report: $OUT/report.md (exit $rc)"
exit $rc
