#!/bin/sh
# Self-test of the job harness (tools/job.sh) and of how the parts run tests (`tests` in
# tools/tests/full.sh): a job that checked nothing fails. No build: cargo is a stand-in that
# prints what it is told. A case runs the harness in a session of its own (setsid, Linux), since
# it stops the processes left in its session.
#
#   tools/test-job.sh      exit 0 every case as expected, 1 not
set -u
cd "$(dirname "$0")/.."
command -v setsid > /dev/null || { echo "test-job: setsid is missing (util-linux): nothing checked" >&2; exit 2; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir "$T/bin"
# the stand-in: `cargo nextest ...` as NT says (absent: no such command; else a test passed in each
# target of the errors part, TARGETS naming others), `cargo test ...` the same in its own form,
# PASSED tests each
cat > "$T/bin/cargo" <<'EOT'
#!/bin/sh
for t in ${TARGETS:-error_ids tools_session pack_verbs}; do
  case "${1:-} ${2:-} ${NT:-none}" in
    "nextest "*" none") echo "error: no such command: nextest" >&2; exit 101 ;;
    "nextest --version "*) echo "cargo-nextest 0.0.0 (stand-in)"; exit 0 ;;
    "nextest "*) echo "        PASS [   0.001s] (1/1) k2-mpc-base::$t a_test" ;;
    "test "*)
      case " $* " in *" --no-run "*) exit 0 ;; esac
      echo "     Running tests/$t.rs (target/debug/deps/$t-0f1e)"
      echo "test result: ok. ${PASSED:-0} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out" ;;
  esac
done
EOT
chmod +x "$T/bin/cargo"
N=0; BAD=0
# case_ NAME EXIT TEXT COMMANDS [VAR=VALUE...]: a job of COMMANDS ends with EXIT and prints TEXT
case_() {
  name=$1; want=$2; text=$3; printf '%s\n' "$4" > "$T/cmds"; shift 4
  out=$(env -u MPC_BLESS -u CONFORMANCE_BLESS -u CLIENT_VECTORS_WRITE -u LIVE_VECTORS_WRITE -u NEXTEST -u NT -u PASSED -u TARGETS \
    -u PART -u CUT_LINT -u KIT_DOC -u CHECKER_GROUP -u N1_PREV -u STEP_FILTER -u PL_SHARD \
    PATH="$T/bin:$PATH" CARGO_TARGET_DIR="$T/target" "$@" setsid -w sh tools/job.sh "$T/cmds" 2>&1); got=$?
  N=$((N + 1))
  if [ "$got" = "$want" ] && printf '%s\n' "$out" | grep -qF -- "$text"; then echo "ok   $name"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $name: exit $got, want $want and \"$text\""; printf '%s\n' "$out" | sed 's/^/     /'
}
case_ 'a step that passes'                   0 '=== a: exit 0'            'timed a true'
case_ 'a step that fails, one after it'      1 '=== b: exit 0'            'timed a false; timed b true'
case_ 'no step at all'                       1 'no step ran'              ':'
case_ 'a step with no command'               2 'timed: a names no command' 'timed a'
case_ 'a step whose variable is empty'       2 'timed: a names no command' 'CMD=; timed a $CMD'
case_ 'a step of settings alone'             2 'timed: a names no command' 'CMD=; timed a env X=1 $CMD'
case_ 'a run of no tests'                    1 'NO TESTS RAN'             'timed a ran cargo test nothing'
case_ 'a run of tests'                       0 '=== a: exit 0'            'timed a ran cargo test' PASSED=3
# a step its commands file leaves out (STEP_FILTER: tools/tests/plants.sh's shards) runs nothing and is no step
case_ 'a step the commands file leaves out'   0 ' rc 0 steps 1'             'skip_b() { [ "$1" = b ]; }; STEP_FILTER=skip_b; timed a true; timed b false'
case_ 'the filter never from the environment' 1 '=== b: exit 1'            'timed a true; timed b false' STEP_FILTER=true
# every variable that makes a golden test write its file, as the tests name them
VARS=$(grep -rhoE 'var(_os)?\("([A-Z_]*BLESS|[A-Z_]*VECTORS_WRITE)"' crates --include='*.rs' | sed 's/.*("//; s/"//' | sort -u)
[ -n "$VARS" ] || { echo "FAIL no golden test's variable found in crates/"; BAD=$((BAD + 1)); }
for v in $VARS; do
  case_ "$v set for the whole job"           2 "job.sh: $v is set"        'timed a true' "$v=1"
  case_ "$v set, empty"                      2 "job.sh: $v is set"        'timed a true' "$v="
  case_ "$v set on one step"                 0 '=== a: exit 0'            "timed a env $v=1 true"
done
P='PART=errors; . tools/tests/full.sh'
case_ 'a part with cargo-nextest'            0 '=== errors: exit 0'       "$P" NT=1
case_ 'a part without it'                    1 '=== errors: exit 1'       "$P" PASSED=3
case_ 'a part without it says why'           1 'cargo-nextest is missing' "$P" PASSED=3
case_ 'a part on cargo test, asked for'      0 '=== errors: exit 0'       "$P" NEXTEST=0 PASSED=3
case_ 'a part on cargo test that ran none'   1 'NO TESTS RAN'             "$P" NEXTEST=0
case_ 'a part whose one target ran none'     1 'pack_verbs|: part errors ran no test of it' "$P" NT=1 'TARGETS=error_ids tools_session'
case_ 'a shard of plants the list has not'  2 'unknown PART plants:9'    'PART=plants:9; . tools/tests/full.sh' NT=1
# the part's lines for tools/add-up.sh
case_ 'the begin line'                       0 '=== begin errors commit '   "$P" NT=1 PART=errors
case_ 'the end line, with its exit and steps' 1 ' rc 1 steps 2'             'timed a false; timed b true'
if [ "$BAD" = 0 ]; then echo "job self-test: ok ($N cases)"; exit 0; fi
echo "job self-test: $BAD of $N case(s) not as expected"; exit 1
