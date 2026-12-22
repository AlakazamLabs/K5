# final-run tests/cli job: one share of the tests/cli scripts in one brand,
# on the programs build.sh left in this node's --cache (sent with
# --cache-required).
#
# env FR_BRAND=k2|k5, FR_PART=I/N (every Nth script of the sorted list,
#     helpers `_*` and the help-page suites left out) or FR_LIST="a.sh b.sh"
#     (a targeted run: only those), FR_TIMEOUT (900),
#     FR_COPY_PY_B64 (k5: base64 of cli_brand_copy.py).
#
# Every run of every script gets its own HOME and its own fresh copy of the
# brand's programs (CARGO_TARGET_DIR and ./target point at that copy), so a
# script that rebuilds the server (in whatever brand) changes only its own
# copy, never what the next script runs.
#
# Modes, as scripts/cli-parity.sh runs them (K2_BRAND_DIR = the lane's brand):
#   k2: "bash" (the shell CLI, cli/k2) for every script, and "binary"
#       (K5_CLI_UNDER_TEST = a link named k2 to k5-cli) for every script not
#       marked "# bash-only".
#   k5: the K5 server; the scripts first turned into their K5 copies
#       (cli_brand_copy.py: K5's home folder and name); "binary" with a link
#       named k5 for every script not marked "# bash-only", "bash" for those.
# Out: fr-out/cli.tsv (script, mode, result, seconds) and "FR CLI" lines.
CACHE="${K2_JOB_CACHE:-}"
# The shared lock first (the build holds it alone while it writes; wait up to 2 h), then the checks,
# so what is checked is what stays there while this job reads it.
[ -n "$CACHE" ] || fr_die "no finished build in this node's cache (no cache)"
[ -f "$CACHE/.lock" ] || fr_die "no finished build in this node's cache: it is empty ($(du -sh "$CACHE" 2>/dev/null | cut -f1)) (dropped by the node, e.g. over its disk share, or the job ran away from its build's node)"
exec 9< "$CACHE/.lock" && flock -s -w 7200 9 || fr_die "the cache's build still holds it after 2 h"
[ -f "$CACHE/DONE" ] || fr_die "no finished build in this node's cache (the build failed or is unfinished)"
[ "$(cat "$CACHE/COMMIT" 2>/dev/null)" = "$(git rev-parse HEAD)" ] || fr_die "the cache holds a build of $(cat "$CACHE/COMMIT" 2>/dev/null || echo 'no recorded commit'), not of this job's commit (another commit)"
[ "$(cat "$CACHE/BRAND" 2>/dev/null)" = "${FR_BRAND:-}" ] || fr_die "the cache holds a build of brand $(cat "$CACHE/BRAND" 2>/dev/null || echo '(none recorded)'), not ${FR_BRAND:-}"
BR="${FR_BRAND:?}"; LIMIT="${FR_TIMEOUT:-900}"
# The brand stays set while the scripts run: one that builds the daemon or the
# CLI itself (cargo build -p k2-daemon) builds this lane's brand, never K2's in
# the K5 lane. Nothing reads K2_BRAND_DIR at run time; build.rs reads it.
fr_brand "$BR"
FR_PART="${FR_PART:-1/1}"; I="${FR_PART%%/*}"; N="${FR_PART##*/}"
command -v timeout >/dev/null || fr_die "no timeout(1) here"
bun install --frozen-lockfile > "$HOME/i.log" 2>&1 || { tail -5 "$HOME/i.log"; fr_die "bun install failed"; }
ALL=(); LEFT=()
while IFS= read -r p; do
    t="${p##*/}"
    case "$t" in _*) continue ;; *study*) LEFT+=("$t"); continue ;; esac
    ALL+=("$t")
done < <(find tests/cli -maxdepth 1 -name '*.sh' -type f | LC_ALL=C sort)
MINE=(); k=0
if [ -n "${FR_LIST:-}" ]; then
    set -f; read -r -a _list <<< "$FR_LIST"; set +f
    for t in "${_list[@]}"; do
        t="${t##*/}"
        case "$t" in *study*) fr_say "CLI LEFTOUT $t | a help-page suite: run by a person"; continue ;; esac
        [ -f "tests/cli/$t" ] || fr_die "no tests/cli/$t"
        MINE+=("$t")
    done
    LEFT=()
else
    for t in "${ALL[@]}"; do k=$((k + 1)); [ $(( (k - 1) % N + 1 )) -eq "$I" ] && MINE+=("$t"); done
fi
[ "$I" = 1 ] && for t in ${LEFT[@]+"${LEFT[@]}"}; do fr_say "CLI LEFTOUT $t | a help-page suite: run by a person"; done
[ ${#MINE[@]} -gt 0 ] || fr_die "no script to run in this share (part $FR_PART${FR_LIST:+, list $FR_LIST})"
# Every run this share makes (a script in each of its modes), for the counter to check against.
RUNS=0
for t in "${MINE[@]}"; do
    if grep -q '^# bash-only' "tests/cli/$t" || [ "$BR" = k5 ]; then RUNS=$((RUNS + 1)); else RUNS=$((RUNS + 2)); fi
done
fr_say "CLI RUNS $RUNS"
fr_say "CLI $BR part $FR_PART: ${#MINE[@]} of ${#ALL[@]} scripts"
if [ "$BR" = k5 ]; then
    printf '%s' "${FR_COPY_PY_B64:?}" | base64 -d > "$HOME/bc.py" || fr_die "FR_COPY_PY_B64 is not base64"
    copy=(tests/cli/_cli_under_test.sh tests/cli/_daemon_stand_ins.sh tests/cli/_hermetic_cli.sh)
    for t in "${MINE[@]}"; do
        case "$t" in skill_flags_in_help.sh) continue ;; esac  # reads the help text as written
        grep -q '^# bash-only' "tests/cli/$t" || copy+=("tests/cli/$t")
    done
    python3 "$HOME/bc.py" "${copy[@]}" | sed 's/^/FR CLI /' || fr_die "brand copy failed"
    # The shell CLI's source stays cli/k2 (there is no cli/k5 to read).
    sed -i 's#CLI_BASH_SOURCE="$_cut_root/cli/k5"#CLI_BASH_SOURCE="$_cut_root/cli/k2"#' tests/cli/_cli_under_test.sh
    for f in "${copy[@]}"; do bash -n "$f" || { fr_say "CLI COPYBROKEN ${f##*/}"; fr_red; }; done
fi
# What the tree looks like before any script: a script that changes it is
# named, and the change undone before the next one.
cp -a tests/cli "$HOME/cli-pristine"
git status --porcelain 2>/dev/null | grep -vE '^.. fr-out(/|$)' > "$HOME/tree0"
restore() {
    git status --porcelain 2>/dev/null | grep -vE '^.. fr-out(/|$)' > "$HOME/tree1"
    cmp -s "$HOME/tree0" "$HOME/tree1" && return 0
    fr_say "CLI TREECHANGED $1 | $(comm -13 <(sort "$HOME/tree0") <(sort "$HOME/tree1") | head -5 | tr '\n' ';')"
    comm -13 <(sort "$HOME/tree0") <(sort "$HOME/tree1") | while IFS= read -r l; do
        f="${l:3}"
        # The job's own results folder is not the script's change (git shows it once it has a file).
        case "$f" in fr-out|fr-out/*) continue ;; esac
        case "$l" in
            '??'*) rm -rf -- "$f" ;;
            *) case "$f" in tests/cli/*) cp "$HOME/cli-pristine/${f#tests/cli/}" "$f" ;; *) git show "HEAD:$f" > "$f" ;; esac ;;
        esac
    done
    for f in "$HOME"/cli-pristine/*; do cmp -s "$f" "tests/cli/${f##*/}" || cp "$f" "tests/cli/${f##*/}"; done
}
: > "$FR_OUT/cli.tsv"
run() { # run <script> <mode>
    local t="$1" mode="$2" h own lim="$LIMIT" r s src="$CACHE/bins" res
    own=$(sed -n 's/^# cli-parity-timeout: *\([0-9][0-9]*\) *$/\1/p' "tests/cli/$t" | head -1)
    [ -n "$own" ] && [ "$own" -gt "$lim" ] && lim=$own
    [ "$t" = mail_calendar_providers.sh ] && src="$CACHE/fakes"
    h=$(mktemp -d "${TMPDIR:-/tmp}/fr-cli.XXXXXX")
    mkdir -p "$h/home" "$h/bin"
    cp -a "$src" "$h/target" || fr_die "copy the programs"
    ln -s "$h/target/debug/k5-cli" "$h/bin/k2"; ln -s "$h/target/debug/k5-cli" "$h/bin/k5"
    rm -f target; ln -s "$h/target" target
    s=$SECONDS
    (
        export HOME="$h/home" CARGO_TARGET_DIR="$h/target" K2_APPROVE_BIN="$h/target/debug/k2-approve"
        [ "$mode" = binary ] && export K5_CLI_UNDER_TEST="$h/bin/$BR"
        exec timeout -k 10 "$lim" bash "tests/cli/$t"
    ) > "$HOME/o.log" 2>&1 < /dev/null
    r=$?
    if [ $r = 0 ]; then res=pass
    elif [ $r = 124 ] || [ $r = 137 ]; then res=timeout
    else res=fail; fi
    [ "$res" = pass ] || fr_red
    printf '%s\t%s\t%s\t%s\t%s\n' "$t" "$mode" "$res" "$((SECONDS - s))" "$r" >> "$FR_OUT/cli.tsv" \
        || fr_die "the results table $FR_OUT/cli.tsv can't be written (after $t, $mode)"
    fr_say "CLI RESULT $t | $BR $mode | $res | exit $r | $((SECONDS - s))s"
    if [ "$res" != pass ]; then
        { grep -E '^ *(FAIL|not ok)|FAIL:|FAILED:' "$HOME/o.log" | head -10; echo "... last lines:"; tail -4 "$HOME/o.log"; } \
            | cut -c1-300 | sed "s/^/FR CLI WHY $t | /"
    fi
    rm -f target; rm -rf "$h"
    restore "$t"
}
for t in "${MINE[@]}"; do
    if grep -q '^# bash-only' "tests/cli/$t"; then run "$t" bash
    elif [ "$BR" = k2 ]; then run "$t" bash; run "$t" binary
    else run "$t" binary; fi
done
# The table must hold every run this share made: a lost or short table is the job's failure.
rows=$(wc -l < "$FR_OUT/cli.tsv" 2>/dev/null | tr -d ' ')
[ "${rows:-0}" = "$RUNS" ] || fr_die "the results table has ${rows:-no} rows of $RUNS runs ($FR_OUT/cli.tsv)"
fr_say "JOB DONE cli after ${SECONDS}s (exit $FR_RC)"
exit "$FR_RC"
