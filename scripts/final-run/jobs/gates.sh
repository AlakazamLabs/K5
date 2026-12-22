# final-run gates job: the commands of gates.tsv for this lane (FR_LANE=linux|mac), each one a
# counted result. env FR_BRAND, FR_LANE, FR_GATES_B64 (base64 of gates.tsv).
# Out: fr-out/gates.tsv (name, pass|fail|notrun, seconds, exit, why) and "FR GATE" lines.
fr_brand "${FR_BRAND:?}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS="${FR_BUILD_JOBS:-$FR_CPUS}"
[ -n "${CARGO_TARGET_DIR:-}" ] && export CARGO_TARGET_DIR="$CARGO_TARGET_DIR/final-run-$FR_BRAND-gates"
if [ "$(uname -s)" = Darwin ]; then
    FRPC_SRC=/usr/bin/true ./scripts/fetch-frpc.sh >/dev/null 2>&1 || fr_die "frpc stand-in failed"
    # shellcheck disable=SC1091
    source scripts/lib/build-binaries.sh; k2_mac_build_env
fi
printf '%s' "${FR_GATES_B64:?}" | base64 -d | grep -vE '^#|^$' > "$HOME/gates.tsv" || fr_die "FR_GATES_B64"
cargo metadata --locked --no-deps --format-version 1 > "$HOME/meta.json" 2>/dev/null
has_crate() { python3 -c 'import json,sys;m=json.load(open(sys.argv[1]));ws=set(m["workspace_members"]);sys.exit(0 if any(p["name"]==sys.argv[2] and p["id"] in ws for p in m["packages"]) else 1)' "$HOME/meta.json" "$1"; }
: > "$FR_OUT/gates.tsv"; n=0
while IFS=$'\t' read -r lane name cmd; do
    case "$lane" in both|"$FR_LANE") ;; *) continue ;; esac
    n=$((n + 1))
    crate="${name%% *}"
    if ! has_crate "$crate"; then
        printf '%s\tnotrun\t0\t-\t%s\n' "$name" "no crate $crate in this commit" >> "$FR_OUT/gates.tsv"
        fr_say "GATE $name | notrun | no crate $crate in this commit"; continue
    fi
    t=$SECONDS
    bash -c "set -o pipefail; $cmd" > "$HOME/gate.log" 2>&1 < /dev/null; r=$?
    res=pass; why=""
    if [ "$r" = 77 ]; then res=notrun; why=$(tail -1 "$HOME/gate.log" | cut -c1-160)
    elif [ "$r" != 0 ]; then res=fail; why="exit $r"
    fi
    # Counts beat exits: a test run that ran 0 tests or failed any is red.
    s=$(grep -E '^ *Summary \[' "$HOME/gate.log" | tail -1)
    if [ -n "$s" ] && [ "$res" = pass ]; then
        echo "$s" | grep -qE ' ([1-9][0-9]*) tests? run: \1 passed' || { res=fail; why="nextest: $(echo "$s" | sed -E 's/^ +//')"; }
    fi
    if grep -qE '^test result: ' "$HOME/gate.log" && [ "$res" = pass ]; then
        grep -E '^test result: ' "$HOME/gate.log" | grep -qvE '^test result: ok\.' && { res=fail; why="a test result was not ok"; }
        [ "$(grep -E '^test result: ok\. [1-9]' "$HOME/gate.log" | wc -l)" -gt 0 ] || { res=fail; why="0 tests passed"; }
    fi
    [ "$res" = fail ] && { fr_red; grep -E '^(error|warning)|FAIL|panicked' "$HOME/gate.log" | head -12 | sed "s/^/FR GATE WHY $name | /"; tail -5 "$HOME/gate.log" | sed "s/^/FR GATE TAIL $name | /"; }
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$res" "$((SECONDS - t))" "$r" "$why" >> "$FR_OUT/gates.tsv"
    fr_say "GATE $name | $res | $((SECONDS - t))s${why:+ | $why}"
done < "$HOME/gates.tsv"
fr_say "GATES $FR_LANE: $n commands"
fr_say "JOB DONE gates after ${SECONDS}s (exit $FR_RC)"
exit "$FR_RC"
