#!/usr/bin/env bash
# Real-Postgres drills of a database dump coming back, on Postgres 16 AND
# 17, on one Linux x86_64 compute node (never a Mac):
#
#   - `db dump` then `db restore` (k2-sql), on each major;
#   - the root helper's `pg move-dump 16 17` and `pg move-restore 17`, the
#     copy a major upgrade or a move between clusters makes;
#   - each workspace's login through sharing, App connects and binds, and
#     the one answer to which roles are K5's, in SQL and in Rust;
#   - `db migrate`, `db grant` and `db revoke` where another role than the
#     migrator owns tables (k2-sql), on each major;
#   - what each role may do through every way into a database, before and
#     after a restore (k2-daemon), on each major;
#   - `db create` with the id of a dropped database (k2-sql), on each major;
#   - `nomain`: named clusters and no 5432 cluster (enable, status, the
#     health poller, a plain create), on each major.
#
#   k2 compute run --sha <c> --os linux --needs cmake@3 --mem 40G \
#     -- bash scripts/test/db-restore-drills.sh [restore|move|groups|owner|roles|create|rolemove|nomain]...
#
# `many` measures times, so it is not in the usual set: run it alone on a node.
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
    if [ -x "$sys/initdb" ] && [ -x "$sys/pg_restore" ]; then echo "$sys"; return 0; fi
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
export REALPG_BIN16 REALPG_BIN17
# The newer libpq serves both majors' tools.
libdir="$(cd "$REALPG_BIN17/../../../.." && pwd)/lib/x86_64-linux-gnu"
[ -d "$libdir" ] && export LD_LIBRARY_PATH="$libdir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
"$REALPG_BIN16/pg_restore" --version && "$REALPG_BIN17/pg_restore" --version || exit 1
"$REALPG_BIN16/postgres" --version && "$REALPG_BIN17/postgres" --version || exit 1

fail=0
summary=""
out="$(mktemp)"
drill() {
    local name="$1"; shift
    local envs=()
    while [ "$1" != "--" ]; do envs+=("$1"); shift; done
    shift
    echo "=== $name"
    env "${envs[@]}" cargo "$@" >"$out" 2>&1
    local rc=$? ran
    grep -vE '^ *(Compiling|Downloaded|Downloading) ' "$out" | tail -"${DRILL_LINES:-400}"
    ran="$(grep -Eo 'test result: ok\. [0-9]+ passed' "$out" | awk '{s+=$4} END {print s+0}')"
    if [ "$rc" -ne 0 ] || [ "${ran:-0}" -lt 1 ]; then
        echo "--- $name FAILED (exit $rc, ran ${ran:-0})"; fail=1; summary="$summary\n  FAIL $name"
    else
        summary="$summary\n  ok   $name ($ran passed)"
    fi
}

for w in ${*:-restore move groups owner roles create rolemove nomain}; do
    case "$w" in
        restore)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "db dump and db restore on PG $m" REALPG_RESTORE=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 ops::restore_ --skip ::many::
            done
            # A point-in-time restore's drill, with its row counts.
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "the restore drill on PG $m" REALPG_DRILL=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 pitr::tests::counts_real_pg
            done
            ;;
        owner)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "tables of another role on PG $m" REALPG_OWNER=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 ops::owner_tables_real_pg
            done
            ;;
        many)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "a first start with many databases on PG $m" REALPG_MANY=1 REALPG_RESTORE=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 ops::restore_settle_real_pg::many
            done
            ;;
        create)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "the same id after a drop on PG $m" REALPG_CREATE=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 create_after_drop::
            done
            ;;
        move)
            drill "the helper's move from 16 to 17" REALPG_MOVE=1 -- \
                test --locked -p k2-root-helper --lib -- --ignored --nocapture --test-threads=1 move_real_pg
            # The daemon's side of it, by copy and live, with its row counts.
            drill "db upgrade from 16 to 17" REALPG_UPGRADE=1 -- \
                test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 real_pg_an_upgrade real_pg_a_live_upgrade
            ;;
        groups)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "logins and shared databases on PG $m" REALPG_GROUPS=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 ops::grant_groups_real_pg
                drill "which roles are K5's, SQL and Rust alike, on PG $m" REALPG_OWNROLES=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 ops::own_roles_real_pg
                drill "db migrate's folder in the workspace on PG $m" REALPG_MIGRATEDIR=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 tests::real_pg_migrate_dir
            done
            ;;
        roles)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "every role through every door on PG $m" REALPG_ROLES=1 "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-daemon --lib -- --ignored --nocapture --test-threads=1 restore_roles_real_pg
            done
            ;;
        nomain)
            for m in 16 17; do
                b="REALPG_BIN$m"
                drill "named clusters and no 5432 cluster on PG $m" REALPG_NOMAIN=1 "REALPG_MAJOR=$m" "REALPG_BIN=${!b}" -- \
                    test --locked -p k2-sql --lib -- --ignored --nocapture --test-threads=1 tests::real_pg_no_main
            done
            ;;
        rolemove)
            drill "a database with roles from 16 to 17 and back" REALPG_ROLEMOVE=1 -- \
                test --locked -p k2-daemon --lib -- --ignored --nocapture --test-threads=1 real_pg_a_database_with_roles_moves_there_and_back
            ;;
        *) echo "unknown drill: $w" >&2; exit 2 ;;
    esac
done
rm -f "$out"
printf "summary:%b\n" "$summary"
exit "$fail"
