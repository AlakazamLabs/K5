#!/usr/bin/env bash
# Real-Postgres drills of K2's identity helpers in an App's database
# (k2.skin_uid() and friends, k2.claims()), on Postgres 16 AND 17, on one
# Linux x86_64 compute node (never a Mac):
#
#   answers  this build's text and 0.47.6's, side by side in the same
#            sessions: every answer and every error is the same;
#   speed    a policy that calls a helper once per row, held to a ratio of
#            the least a policy function costs (never milliseconds);
#   warn     db migrate and db doctor name a policy that calls a function
#            bare; every fix they print is run and shows the same rows;
#   seal     the policy on K2's own tables, altered once by the boot pass;
#   rights   the older drills of the same helpers (the principal lock, the
#            server login's grant, a guest's principal).
#
#   k2 compute run --sha <c> --os linux --needs cmake@3 --mem 40G \
#     -- bash scripts/test/db-helper-drills.sh [answers|speed|seal|warn|rights]...
#
# HELPER_SPEED_RUNS=10 repeats the speed drill; HELPER_SPEED_LOAD=1 keeps
# every core busy while it runs (is the limit flaky on a loaded node?);
# HELPER_MAJORS=17 runs on one Postgres only.
#
# Postgres: the node's own /usr/lib/postgresql/<M>/bin when it has one, else
# PGDG's packages unpacked under the job cache without root. Test rigs only:
# never shipped. Each drill must report "test result: ok" with at least one
# test run, or the script fails; every drill runs even after one fails.
set -uo pipefail
for v in $(env | grep -o '^K2_[A-Za-z0-9_]*' | grep -v '^K2_JOB' | grep -v '^K2_BRAND_DIR$'); do unset "$v"; done
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

pgbin() {
    local m="$1" sys root b base codename p f
    sys="/usr/lib/postgresql/$m/bin"
    if [ -x "$sys/initdb" ] && [ -x "$sys/psql" ]; then echo "$sys"; return 0; fi
    root="${K2_JOB_CACHE:-${TMPDIR:-/tmp}}/pgdg$m"
    b="$root/usr/lib/postgresql/$m/bin"
    if [ ! -x "$b/psql" ] || [ ! -x "$b/initdb" ]; then
        # shellcheck disable=SC1091
        codename="$(. /etc/os-release && echo "${VERSION_CODENAME:-noble}")"
        base="https://apt.postgresql.org/pub/repos/apt"
        mkdir -p "$root/debs"
        curl -fsSL "$base/dists/$codename-pgdg/main/binary-amd64/Packages.gz" | gunzip >"$root/Packages" || return 1
        for p in "postgresql-$m" "postgresql-client-$m" libpq5; do
            f="$(awk -v p="$p" '$1=="Package:"{cur=$2} $1=="Filename:" && cur==p {print $2}' "$root/Packages" | sort -V | tail -1)"
            [ -n "$f" ] || { echo "pg$m: $p is not in PGDG's $codename list" >&2; return 1; }
            curl -fsSL -o "$root/debs/$p.deb" "$base/$f" || return 1
            dpkg-deb -x "$root/debs/$p.deb" "$root" || return 1
        done
    fi
    echo "$b"
}

REALPG_BIN16="$(pgbin 16)" || { echo "no Postgres 16 binaries" >&2; exit 1; }
REALPG_BIN17="$(pgbin 17)" || { echo "no Postgres 17 binaries" >&2; exit 1; }
# The newer libpq serves both majors' tools.
libdir="$(cd "$REALPG_BIN17/../../../.." && pwd)/lib/x86_64-linux-gnu"
[ -d "$libdir" ] && export LD_LIBRARY_PATH="$libdir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
"$REALPG_BIN16/postgres" --version && "$REALPG_BIN17/postgres" --version || exit 1

fail=0
summary=""
out="$(mktemp)"
drill() {
    local name="$1"; shift
    local envs=() n rc
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    echo "=== $name"
    env "${envs[@]}" cargo test --locked -p k2-sql --lib "$@" -- --ignored --nocapture --test-threads=1 >"$out" 2>&1
    rc=$?
    grep -E "^(warning|error)(\[|:)|^ *--> |^test |test result|panicked|FAIL|PASS|^CPU ms|[0-9] +[0-9.]+$|questions|^a list of|^server:" "$out" | head -300
    n="$(grep -oE "test result: ok\. [0-9]+ passed" "$out" | grep -oE "[0-9]+" | awk '{s+=$1} END {print s+0}')"
    if [ $rc -ne 0 ]; then
        echo "--- $name exited $rc; last lines:"; tail -60 "$out"; fail=1; summary="$summary\n$name: FAILED (exit $rc)"; return
    fi
    if [ "${n:-0}" -lt 1 ]; then
        echo "--- $name: no test ran"; fail=1; summary="$summary\n$name: NO TEST RAN"; return
    fi
    summary="$summary\n$name: ok ($n passed)"
}

what=("$@")
[ ${#what[@]} -gt 0 ] || what=(answers speed seal warn rights)
for m in ${HELPER_MAJORS:-16 17}; do
    b="REALPG_BIN$m"
    b="${!b}"
    for w in "${what[@]}"; do
        case "$w" in
            answers) drill "answers on PG $m" REALPG_HELPERS=1 "REALPG_BIN=$b" -- tests::real_pg_helpers::real_pg_helpers_answer_as_before ;;
            warn) drill "the warning about bare policy calls on PG $m" REALPG_HELPERS=1 "REALPG_BIN=$b" -- tests::real_pg_helpers::real_pg_migrate_warns_of_bare_policy_calls
                drill "every printed fix shows the same rows on PG $m" REALPG_HELPERS=1 "REALPG_BIN=$b" -- tests::real_pg_helpers::policy_fixes:: ;;
            seal) drill "the seal on PG $m" REALPG_HELPERS=1 "REALPG_BIN=$b" -- tests::real_pg_helpers::real_pg_the_seal_is_altered_once ;;
            speed)
                pids=()
                if [ "${HELPER_SPEED_LOAD:-0}" = 1 ]; then
                    for _ in $(seq "$(($(nproc) * 2))"); do sh -c 'while :; do :; done' & pids+=($!); done
                fi
                for i in $(seq "${HELPER_SPEED_RUNS:-1}"); do
                    drill "speed on PG $m${HELPER_SPEED_LOAD:+ (loaded)} run $i" REALPG_HELPERS=1 "REALPG_BIN=$b" -- tests::real_pg_helpers::real_pg_helpers_stay_cheap
                done
                [ ${#pids[@]} -eq 0 ] || kill "${pids[@]}"
                ;;
            rights)
                drill "the principal lock on PG $m" REALPG_LOCK=1 "REALPG_BIN=$b" -- tests::real_pg_lock::
                drill "the server login's grant on PG $m" REALPG_SRVROLE=1 "REALPG_BIN=$b" "REALPG_MAJOR=$m" -- tests::real_pg_server_role::
                drill "a guest's principal on PG $m" REALPG_GUESTP=1 "REALPG_BIN=$b" "REALPG_MAJOR=$m" -- tests::real_pg_guest_principal::
                ;;
            *) echo "unknown drill: $w (answers, speed, seal, warn, rights)" >&2; exit 2 ;;
        esac
    done
done

printf "=== summary%b\n" "$summary"
exit $fail
