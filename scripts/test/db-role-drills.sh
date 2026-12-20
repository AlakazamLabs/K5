#!/usr/bin/env bash
# Real-Postgres drills of the roles of a database, on Postgres 16 AND 17, on
# one Linux x86_64 compute node (never a Mac):
#
#   rules   the Postgres rules they rest on;
#   own     the logins made beside them leave no password behind;
#   roles   `db role …` end to end (k2-sql);
#   edges   whose database, whose role, which rows, which moment;
#   aftermath  cut-off steps, look-alikes, a server that doesn't answer;
#   kept    what the records keep through K2's own passes.
#
#   k2 compute run --sha <c> --os linux --needs cmake@3 --mem 48G \
#     -- bash scripts/test/db-role-drills.sh [rules|own|roles|edges|aftermath|kept]...
#
# Postgres: the node's own /usr/lib/postgresql/<M>/bin when it has one, else
# PGDG's packages unpacked under the job cache without root. Test rigs only:
# never shipped. Each drill must run every one of its tests, as counted here,
# or the script fails; every drill runs even after one fails.
set -uo pipefail
for v in $(env | grep -oE '^(K2|K2SO|K5)_[A-Za-z0-9_]*' | grep -v '^K2_JOB' | grep -v '^K2_BRAND_DIR$'); do unset "$v"; done
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

pgbin() {
    local m="$1" sys root b base codename p f
    sys="/usr/lib/postgresql/$m/bin"
    if [ -x "$sys/initdb" ] && [ -f "/usr/lib/postgresql/$m/lib/pg_stat_statements.so" ]; then echo "$sys"; return 0; fi
    root="${K2_JOB_CACHE:-${TMPDIR:-/tmp}}/pgdg$m"
    b="$root/usr/lib/postgresql/$m/bin"
    if [ ! -x "$b/pg_restore" ] || [ ! -x "$b/initdb" ]; then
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
trap 'rm -f "$out"' EXIT
drill() {
    local name="$1" want="$2"; shift 2
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    echo "=== $name"
    env "${envs[@]}" cargo "$@" >"$out" 2>&1
    local rc=$? ran
    grep -vE '^ *(Compiling|Downloaded|Downloading) ' "$out" | tail -"${DRILL_LINES:-400}"
    ran="$(grep -Eo 'test result: ok\. [0-9]+ passed' "$out" | awk '{s+=$4} END {print s+0}')"
    if [ "$rc" -ne 0 ] || [ "${ran:-0}" -ne "$want" ] || ! grep -q "test result: ok\. $want passed; 0 failed; 0 ignored" "$out"; then
        echo "--- $name FAILED (exit $rc, ran ${ran:-0} of $want)"; fail=1; summary="$summary\n  FAIL $name"
    else
        summary="$summary\n  ok   $name ($ran passed)"
    fi
}

for w in ${*:-rules own roles edges aftermath kept}; do
    case "$w" in
        rules) t=db_roles::pg_rules_real_pg n=1 ;;
        own) t=db_roles::own_logins_real_pg n=1 ;;
        roles) t=db_roles::real_pg n=6 ;;
        aftermath) t=db_roles::aftermath_real_pg n=11 ;;
        edges) t=db_roles::edges_real_pg n=9 ;;
        kept) t=db_roles::kept_real_pg n=3 ;;
        *) echo "unknown drill: $w" >&2; exit 2 ;;
    esac
    for m in 16 17; do
        b="REALPG_BIN$m"
        drill "$w on Postgres $m" "$n" REALPG_DBROLES=1 "REALPG_BIN=${!b}" -- \
            test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 "$t"
    done
done
printf "summary:%b\n" "$summary"
exit "$fail"
