# The plants part's harness (tools/tests/full.sh, PART=plants), sourced by its arm. A plant is
# a test-only fault a feature or an environment variable switches on; the part runs each plant
# alone, over a suite, after a control of that suite with no plant, and names the rows it must
# fail. Under cargo-nextest only (its report names each failed row).
#
#   control LABEL -- CMD...
#       CMD with no plant: GREEN when it exits 0 with a Summary and no failed row.
#   plant NAME 'ROWS' AT 'MSG' [VAR=VALUE] -- CMD...
#       CMD with VAR=VALUE (if given) in its environment. ROWS: the rows the plant must fail,
#       space-separated, each BINARY/TEST as nextest names it (`k2-mpc-base/engine::x::tests::y`
#       for a lib row, `k2-mpc-base::roster/y` for an integration test's). CAUGHT only when the
#       failed rows are exactly ROWS and each failed at its own assertion: the row's last
#       failure is at a location holding AT (a path: a dependency's may print in full) with a
#       message holding MSG (any message when empty). Anything else is a FINDING, printed with each failed row's location and
#       message; a plant whose ROWS are empty is always one (no row is named to catch it).
#       A row with its own place: a line of ROWS of the form `ROW | AT | MSG` names one row
#       whose own assertion is at its own AT with its own MSG (a plant that reaches rows in two
#       files); the other rows keep the plant's AT and MSG. Every other line is plain rows.
#   plants_selftest
#       the harness's own cases, on canned nextest logs (no build): the plain form, the per-row
#       form, a per-row row caught at the wrong file, which must be a FINDING, and a row whose name
#       ends another row's, which must be CAUGHT at its own place; and the shards'
#       groups, on a made-up list of steps (each step in exactly one shard, a plant with its
#       control, the self-test in every shard).
#   plants_summary
#       the part's result line (`=== RESULT plants: ...`, a shard's `=== RESULT plants:K: ...`).
# Each prints `=== RESULT ...` lines and returns non-zero unless GREEN or CAUGHT, so the job
# fails on a red control or a finding.
#
# Shards: the part runs as N jobs, PART=plants:1 ... plants:N (a row of tools/gate-parts.txt each;
# tools/tests/full.sh sets PL_SHARD=K/N from it, N the number of those rows). Each `control` step
# starts a group: the control and the steps after it, up to the next control (steps before the
# first control are group 0). Shard K runs every group G with G mod N = K - 1 and leaves the others
# out through tools/job.sh's STEP_FILTER: a step left out runs nothing, prints nothing and counts
# as no step. plants_selftest runs in every shard. PART=plants (no shard) runs every group.
# tools/add-up.sh adds the shards up as one part: every shard green at the commit, their tests
# summed, and tools/each-target.sh's judge over the targets all of them ran.
PL_T=$(mktemp -d)
PL_CAUGHT=0; PL_FINDINGS=0; PL_GREEN=0; PL_RED=0
# the line that starts a test thread's failure report, and its location
PL_FAIL_RX="thread '[^']*' ([(][0-9]+[)] )?panicked at "
if [ "${NEXTEST:-1}" = 0 ]; then
  echo "plants: cargo-nextest is required (its report names each failed row)"; RC=1
fi
# the shard: PL_SHARD=K/N (tools/tests/full.sh, PART=plants:K), empty for the whole part
PL_K=1; PL_N=1; PL_NAME=plants; PL_GROUP=0; PL_GROUPS_RUN=0; PL_LEFT=0
if [ -n "${PL_SHARD:-}" ]; then
  PL_K=${PL_SHARD%%/*}; PL_N=${PL_SHARD#*/}
  case $PL_K/$PL_N in
    [1-9]*/[1-9]*) case $PL_K$PL_N in *[!0-9]*) PL_N=0 ;; esac ;;
    *) PL_N=0 ;;
  esac
  [ "$PL_N" -ge 1 ] && [ "$PL_K" -le "$PL_N" ] || { echo "plants: PL_SHARD=$PL_SHARD is not K/N with 1 <= K <= N" >&2; exit 2; }
  PL_NAME=plants:$PL_K; STEP_FILTER=pl_skip
  echo "plants: shard $PL_K of $PL_N: the groups G with G mod $PL_N = $((PL_K - 1)) (a group: a control and the steps after it)"
fi
# pl_skip LABEL CMD...: tools/job.sh's STEP_FILTER in a shard; 0 (leave the step out) for a step
# of another shard's group. A `control` step starts the next group; the self-test is every shard's.
pl_skip() {
  case ${2:-} in
    plants_selftest) return 1 ;;
    control) PL_GROUP=$((PL_GROUP + 1))
      [ $((PL_GROUP % PL_N)) -ne $((PL_K - 1)) ] || PL_GROUPS_RUN=$((PL_GROUPS_RUN + 1)) ;;
  esac
  [ $((PL_GROUP % PL_N)) -ne $((PL_K - 1)) ] || return 1
  PL_LEFT=$((PL_LEFT + 1)); return 0
}

# pl_failed LOG: the failed rows, BINARY/TEST, one per line
pl_failed() {
  grep -E '^ +(FAIL|SIGSEGV|SIGABRT|SIGKILL|SIGBUS|TIMEOUT|ABORT|LEAK-FAIL) \[' "$1" \
    | sed -E 's/^[^]]*\] +//; s/^\( *[0-9]+\/[0-9]+\) +//; s/ +$//; s/ /\//' | sort -u || true
}
pl_summaries() { grep -cE '^ +Summary \[' "$1" || true; }

control() {
  pl_label=$1; shift; [ "$1" = -- ] && shift
  pl_log=$PL_T/control-$pl_label.log
  "$@" > "$pl_log" 2>&1; pl_rc=$?
  pl_got=$(pl_failed "$pl_log")
  printf '%s\n' "$pl_got" | sed '/^$/d; s/^/[control '"$pl_label"'] failed: /'
  pl_sum=$(grep -E '^ +Summary \[' "$pl_log" | tail -1 | sed 's/^ *//')
  if [ "$pl_rc" = 0 ] && [ "$(pl_summaries "$pl_log")" -ge 1 ] && [ -z "$pl_got" ]; then
    PL_GREEN=$((PL_GREEN + 1)); echo "=== RESULT control $pl_label: GREEN, ${pl_sum:-no Summary}"; return 0
  fi
  tail -30 "$pl_log"
  PL_RED=$((PL_RED + 1)); echo "=== RESULT control $pl_label: RED (exit $pl_rc), ${pl_sum:-no Summary}"; return 1
}

plant() {
  pl_name=$1; pl_rows=$2; pl_at=$3; pl_msg=$4; shift 4
  pl_env=""
  if [ "$1" != -- ]; then pl_env=$1; shift; fi
  [ "$1" = -- ] && shift
  pl_log=$PL_T/plant-$pl_name.log
  echo "[$pl_name] ${pl_env:-(no variable)}: $*"
  # a subshell exports it: CMD may be a shell function (full.sh's `tests`), which `env` can't run
  if [ -n "$pl_env" ]; then (export "$pl_env"; "$@") > "$pl_log" 2>&1; else "$@" > "$pl_log" 2>&1; fi
  pl_rc=$?
  # ROWS: plain rows (whitespace-separated), or a line `ROW | AT | MSG` (a row with its own
  # place), kept as ROW<tab>AT<tab>MSG in spec
  : > "$PL_T/want.u"; : > "$PL_T/spec"
  printf '%s\n' "$pl_rows" > "$PL_T/rows"
  while IFS= read -r pl_l; do
    case $pl_l in
      *' | '*' | '*)
        pl_r=${pl_l%% | *}; pl_rest=${pl_l#* | }
        pl_ra=${pl_rest%% | *}; pl_rm=${pl_rest#* | }
        pl_r=$(printf '%s' "$pl_r" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
        pl_ra=$(printf '%s' "$pl_ra" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
        pl_rm=$(printf '%s' "$pl_rm" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
        printf '%s\n' "$pl_r" >> "$PL_T/want.u"
        printf '%s\t%s\t%s\n' "$pl_r" "$pl_ra" "$pl_rm" >> "$PL_T/spec" ;;
      *) printf '%s\n' $pl_l >> "$PL_T/want.u" ;;
    esac
  done < "$PL_T/rows"
  sed '/^$/d' "$PL_T/want.u" | sort -u > "$PL_T/want"
  pl_failed "$pl_log" > "$PL_T/got"
  pl_bad=""
  while IFS= read -r pl_row; do
    [ -n "$pl_row" ] || continue
    # the test, after the last /: a bin's binary ID holds one too (`k2-mpc-perf::bin/k2-mpc-perf`)
    pl_th=${pl_row##*/}
    pl_loc=$(grep -E "$PL_FAIL_RX" "$pl_log" | grep -F "thread '$pl_th' " | tail -1 | sed -E "s/.*$PL_FAIL_RX//; s/:\$//")
    pl_m=$(awk -v t="thread '$pl_th' " -v rx="$PL_FAIL_RX" 'index($0, t) && $0 ~ rx { getline m; last = m } END { print last }' "$pl_log" | sed 's/^ *//')
    # the row's own place when ROWS gives it one, else the plant's
    pl_ra=$pl_at; pl_rm=$pl_msg
    pl_sp=$(awk -F '\t' -v r="$pl_row" '$1 == r { print; exit }' "$PL_T/spec")
    if [ -n "$pl_sp" ]; then
      pl_ra=$(printf '%s\n' "$pl_sp" | cut -f2); pl_rm=$(printf '%s\n' "$pl_sp" | cut -f3-)
    fi
    pl_ok=yes
    case $pl_loc in *"$pl_ra"*) ;; *) pl_ok=no ;; esac
    if [ -n "$pl_rm" ]; then case $pl_m in *"$pl_rm"*) ;; *) pl_ok=no ;; esac; fi
    [ "$pl_ok" = yes ] || pl_bad="$pl_bad $pl_row"
    echo "[$pl_name] failed: $pl_row | at ${pl_loc:-(no location)} | ${pl_m:-(no message)} | its own assertion: $pl_ok" | cut -c1-400
  done < "$PL_T/got"
  pl_extra=$(comm -13 "$PL_T/want" "$PL_T/got" | tr '\n' ' ' | sed 's/ $//')
  pl_missing=$(comm -23 "$PL_T/want" "$PL_T/got" | tr '\n' ' ' | sed 's/ $//')
  pl_sum=$(grep -E '^ +Summary \[' "$pl_log" | tail -1 | sed 's/^ *//')
  pl_n=$(wc -l < "$PL_T/want" | tr -d ' '); pl_f=$(wc -l < "$PL_T/got" | tr -d ' ')
  if [ "$pl_n" -gt 0 ] && [ -z "$pl_extra$pl_missing$pl_bad" ] && [ "$(pl_summaries "$pl_log")" -ge 1 ]; then
    PL_CAUGHT=$((PL_CAUGHT + 1))
    echo "=== RESULT plant $pl_name: CAUGHT; named $pl_n, failed $pl_f; ${pl_sum:-no Summary}"; return 0
  fi
  [ "$(pl_summaries "$pl_log")" -ge 1 ] || tail -30 "$pl_log"
  PL_FINDINGS=$((PL_FINDINGS + 1))
  echo "=== RESULT plant $pl_name: FINDING (extra: ${pl_extra:-none}; missing: ${pl_missing:-none}; not at its own assertion:${pl_bad:- none}); named $pl_n, failed $pl_f, exit $pl_rc; ${pl_sum:-no Summary}"
  return 1
}

# plants_selftest: the harness on canned nextest logs (no build), each case with its expected
# verdict. The counters and the scratch dir are the part's own again afterwards, so the cases
# never count as plants; a case with the wrong verdict fails the step.
pl_canned() { # pl_canned 'ROW AT MSG;...': a failing nextest log for each row, then a Summary
  # each failure report's first line is built from PL_FAIL_RX itself (its text before the
  # thread name and after the optional thread id), so the cases read what the harness reads
  pl_c_pre=${PL_FAIL_RX%%'['*}; pl_c_post=${PL_FAIL_RX##*')?'}
  printf '%s\n' "$1" | tr ';' '\n' | while IFS=' ' read -r r a m; do
    [ -n "$r" ] || continue
    echo "        FAIL [   0.010s] ${r%%/*} ${r#*/}"
    echo "${pl_c_pre}${r#*/}' ${pl_c_post}$a:"
    echo "$m"
  done
  echo "     Summary [   0.100s] 3 tests run: 1 passed, 2 failed, 0 skipped"
  return 100
}
plants_selftest() {
  pl_s_c=$PL_CAUGHT; pl_s_f=$PL_FINDINGS; pl_s_bad=0; pl_s_log=$PL_T/selftest.log
  pl_case() { # pl_case WANT NAME ROWS AT MSG CANNED
    pl_w=$1; pl_c_rows=$3; pl_c_at=$4; pl_c_msg=$5; pl_c_can=$6
    if plant "selftest-$2" "$pl_c_rows" "$pl_c_at" "$pl_c_msg" -- pl_canned "$pl_c_can" >> "$pl_s_log" 2>&1; then pl_v=CAUGHT; else pl_v=FINDING; fi
    if [ "$pl_v" = "$pl_w" ]; then echo "plants selftest: $2: $pl_v, as expected"
    else echo "plants selftest: $2: $pl_v, expected $pl_w"; pl_s_bad=$((pl_s_bad + 1)); fi
  }
  pl_case CAUGHT plain 'b/m::t::one b/m::t::two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one;b/m::t::two src/a.rs:2:1 row: one'
  pl_case FINDING plain-wrong-file 'b/m::t::one' src/a.rs 'row: one' \
    'b/m::t::one src/b.rs:1:1 row: one'
  pl_case CAUGHT per-row 'b/m::t::one
     b/m::t::two | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one;b/m::t::two src/b.rs:9:1 row: two'
  pl_case FINDING per-row-wrong-file 'b/m::t::one
     b/m::t::two | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one;b/m::t::two src/a.rs:9:1 row: two'
  pl_case FINDING per-row-wrong-message 'b/m::t::one
     b/m::t::two | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one;b/m::t::two src/b.rs:9:1 row: one'
  pl_case FINDING per-row-keeps-the-plain-place 'b/m::t::one
     b/m::t::two | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/b.rs:1:1 row: two;b/m::t::two src/b.rs:9:1 row: two'
  # a row whose name ends another row's name, the other failing last: each row's place is its
  # own thread's, never the longer name's
  pl_case CAUGHT per-row-name-ends-another 'b/m::t::one
     b/am::t::one | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one;b/am::t::one src/b.rs:9:1 row: two'
  pl_case FINDING per-row-missing 'b/m::t::one
     b/m::t::two | src/b.rs | row: two' src/a.rs 'row: one' \
    'b/m::t::one src/a.rs:1:1 row: one'
  # the shards' groups, on made-up steps (LABEL CMD NAME): which steps shard K of N runs, each
  # step in exactly one shard, a plant with the control before it, the self-test in each
  pl_s_k=$PL_K; pl_s_n=$PL_N; pl_s_g=$PL_GROUP; pl_s_r=$PL_GROUPS_RUN; pl_s_l=$PL_LEFT
  pl_shard_case() { # pl_shard_case K N WANT: the names of the steps shard K of N runs, in order
    PL_K=$1; PL_N=$2; PL_GROUP=0; PL_GROUPS_RUN=0; PL_LEFT=0; pl_got=""
    for pl_st in 'selftest plants_selftest selftest' 'a plant p0' 'b control c1' 'c plant p1a' 'd kept p1b' \
        'e control c2' 'f plant p2' 'g control c3' 'h plant p3'; do
      # shellcheck disable=SC2086
      if ! pl_skip $pl_st; then pl_got="$pl_got ${pl_st##* }"; fi
    done
    if [ "$pl_got" = " $3" ]; then echo "plants selftest: shard $1 of $2: runs$pl_got, as expected"
    else echo "plants selftest: shard $1 of $2: runs$pl_got, expected $3"; pl_s_bad=$((pl_s_bad + 1)); fi
  }
  pl_shard_case 1 2 'selftest p0 c2 p2'
  pl_shard_case 2 2 'selftest c1 p1a p1b c3 p3'
  pl_shard_case 1 3 'selftest p0 c3 p3'
  pl_shard_case 2 3 'selftest c1 p1a p1b'
  pl_shard_case 3 3 'selftest c2 p2'
  pl_shard_case 1 1 'selftest p0 c1 p1a p1b c2 p2 c3 p3'
  PL_K=$pl_s_k; PL_N=$pl_s_n; PL_GROUP=$pl_s_g; PL_GROUPS_RUN=$pl_s_r; PL_LEFT=$pl_s_l
  PL_CAUGHT=$pl_s_c; PL_FINDINGS=$pl_s_f
  if [ "$pl_s_bad" = 0 ]; then echo "plants selftest: every case as expected"; return 0; fi
  sed 's/^/plants selftest log: /' "$pl_s_log"
  echo "plants selftest: $pl_s_bad case(s) not as expected"; return 1
}

plants_summary() {
  if [ "$PL_RED" = 0 ] && [ "$PL_FINDINGS" = 0 ]; then pl_v=GREEN; else pl_v=RED; fi
  pl_sh=""
  if [ -n "${PL_SHARD:-}" ]; then
    pl_sh=" shard $PL_K of $PL_N: $PL_GROUPS_RUN of $PL_GROUP groups, $PL_LEFT steps left to the other shards;"
    # a shard that ran no group checked nothing
    [ "$PL_GROUPS_RUN" -gt 0 ] || { pl_v=RED; RC=1; pl_sh="$pl_sh NO GROUP RAN;"; }
  fi
  echo "=== RESULT $PL_NAME: $pl_v;$pl_sh controls $PL_GREEN green, $PL_RED red; plants $PL_CAUGHT caught, $PL_FINDINGS findings"
  rm -rf "$PL_T"
  # the steps after the part (its targets, a runner's own checks) are every shard's
  STEP_FILTER=""
}
