#!/bin/sh
# Self-test of tools/add-up.sh: a gate of five jobs adds up, and each way one can be short of it
# is red on its own (a part left out, at another commit, with no test, cut off before its end line,
# on changed files...). A small repository and made-up logs in a temporary folder; the begin and
# end lines are tools/part-line.sh's own. A part run as two shards adds up as one, and is red with
# a shard in no log, a shard red, or a target in no shard; the plant MPC_ADDUP_PLANT=shard-missing-ok
# (add-up takes a part with a shard in no log) must be caught by the missing-shard case alone.
# POSIX sh, awk and git only.
#
#   tools/test-add-up.sh      exit 0 every case as expected, 1 not
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
R=$T/repo; L=$T/logs
mkdir -p "$R/tools/tests" "$R/crates" "$L"
cd "$R" || exit 2
git init -q . && git config user.name t && git config user.email t@example.invalid && git config commit.gpgsign false
printf 'a\n' > crates/a; printf 'x\n' > tools/x
printf 'k|test|t1||pl\nk|test|t2||pl\n' > tools/targets.txt
printf 'case ${PART:?} in\n  lint) timed l true ;;\n  base) timed b true ;;\nesac\n' > tools/tests/full.sh
cat > tools/gate-parts.txt <<'EOT'
landing|lint|steps|
landing|base|tests|
landing|old|tests|crates
landing|win|compiled|
landing|small|ran|
landing|far|not run: no machine takes it|
name|!words||doc notes
landing|slow|tests|!words
cut|cut-only|steps|
shards|pl
landing|pl:1|tests|
landing|pl:2|tests|
EOT
git add -A && git commit -qm one && OLD=$(git rev-parse HEAD)
printf 'y\n' > tools/x; git commit -qam two && AT=$(git rev-parse HEAD)
# a third commit, where the files `old` reads changed
printf 'b\n' > crates/a; git commit -qam three && NEW=$(git rev-parse HEAD)
# and two beside the second: only a file `slow` does not read changed, and one more
git checkout -q "$AT"; printf "w\n" > doc; git add doc; git commit -qm doc; DOC=$(git rev-parse HEAD)
printf "q\n" > crates/q; git add crates/q; git commit -qm more; MORE=$(git rev-parse HEAD)
N=0; BAD=0
# part NAME RC STEPS OUTPUT: a part's log at the commit checked out
part() { sh "$HERE/part-line.sh" begin "$1"; printf '%s\n' "$4"; sh "$HERE/part-line.sh" end "$1" "$2" "$3"; }
record() { printf '{\n  "commit": "%s",\n  "exit": %s,\n  "state": "done"\n}\n' "$2" "$3" > "$L/$1.json"; }
# shard PART OUTPUT RC TARGET...: a shard's log, the targets it ran shown as tools/each-target.sh shows them
shard() { sh "$HERE/part-line.sh" begin "$1"; printf '%s\n' "$2"; p=$1; r=$3; shift 3; for t in "$@"; do echo "=== ran $p |k|test|$t"; done; sh "$HERE/part-line.sh" end "$p" "$r" 1; }
NEXT='     Summary [   1.000s] 7 tests run: 7 passed, 2 skipped'
CARGO='test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s'
VI='      Tests  4 passed (4)'
good() {
  rm -rf "$L"; mkdir "$L"; git checkout -q "$AT"
  { part lint 0 2 ok; part base 0 1 "$NEXT"; } > "$L/j1.log"; record j1 "$AT" 0
  { part win 0 1 ok; part small 0 1 "$CARGO"; part slow 0 1 "$CARGO"; } > "$L/j2.log"; record j2 "$AT" 0
  git checkout -q "$OLD"; part old 0 1 "$VI" > "$L/j3.log"; record j3 "$OLD" 0
  git checkout -q "$AT"
  shard pl:1 "$NEXT" 0 t1 > "$L/j6.log"; record j6 "$AT" 0; shard pl:2 "$VI" 0 t2 > "$L/j7.log"; record j7 "$AT" 0
}
# case_ NAME EXIT TEXT: the logs add up to EXIT, TEXT on a line of their own; one finding when red
case_() {
  N=$((N + 1)); out=$(MPC_ADDUP_PLANT=${PLANT:-} sh "$HERE/add-up.sh" landing "$AT" "$L" 2>&1); got=$?
  reds=$(printf '%s\n' "$out" | grep -c '^RED ')
  if [ "$got" = "$2" ] && printf '%s\n' "$out" | grep -qF -- "$3" && [ "$reds" = "$2" ]; then echo "ok   $1"; return; fi
  # under a plant a case that fails is where the plant was caught
  if [ -n "${PLANT:-}" ]; then FELL="$FELL[$1]"; echo "plant $PLANT: caught by the case '$1'"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $1: exit $got with $reds finding(s), want $2 and \"$3\""; printf '%s\n' "$out" | sed 's/^/     /'
}
good; case_ 'the whole gate'                     0 "GREEN, 7 parts, 28 tests passed, 1 not run"
      case_ 'nextest counted'                    0 'ok   base: 7 tests passed (job j1, at '
      case_ 'vitest counted, and the same files at another commit said so' 0 "ok   old: 4 tests passed (job j3, at $(printf '%.9s' "$OLD"), same files: crates)"
      case_ 'built, not run, said so'            0 'ok   win: compiled, no test run (job j2'
      case_ 'a measurement said so'              0 'ok   small: 3 ran, figures not judged (job j2'
      case_ 'what is left out, with its reason'  0 'NOT RUN far: no machine takes it'
      case_ 'the jobs it was given, on the last line' 0 "1 not run; given 5 job(s): j1 j2 j3 j6 j7"
good; record j2 "$AT" 1;                         case_ 'the jobs it was given, when red' 1 'given 5 job(s): j1 j2 j3 j6 j7'
good; part lint 0 2 ok > "$L/j1.log";            case_ 'a part left out' 1 'RED  base: in no log'
good; rm "$L/j2.log" "$L/j2.json"; { part win 0 1 ok; part slow 0 1 "$CARGO"; } > "$L/j2.log"; record j2 "$AT" 0
                                                 case_ 'another part left out' 1 'RED  small: in no log'
good; git checkout -q "$NEW"; part base 0 1 "$NEXT" > "$L/j4.log"; record j4 "$NEW" 0; git checkout -q "$AT"; part lint 0 2 ok > "$L/j1.log"
                                                 case_ 'a part at another head' 1 "RED  base: ran at $(printf '%.9s' "$NEW"), not at $(printf '%.9s' "$AT") (job j4): it reads every file"
good; git checkout -q "$NEW"; part old 0 1 "$VI" > "$L/j3.log"; record j3 "$NEW" 0; git checkout -q "$AT"
                                                 case_ 'a part at another head, its files changed' 1 'crates differs'
good; { part lint 0 2 ok; part base 0 1 'no totals here'; } > "$L/j1.log"
                                                 case_ 'a part with no test' 1 'RED  base: ran no test (job j1)'
good; sed '$d' "$L/j1.log" > "$T/cut" && cp "$T/cut" "$L/j1.log"
                                                 case_ 'a log cut off before its end line' 1 'RED  base: began and has no end line'
good; { part lint 0 2 ok; part base 101 1 "$NEXT"; } > "$L/j1.log"; case_ 'a part that failed' 1 'RED  base: exit 101'
good; { part lint 0 0 ok; part base 0 1 "$NEXT"; } > "$L/j1.log";   case_ 'a part with no step' 1 'RED  lint: ran no step'
good; echo z > tools/x; { part lint 0 2 ok; } > "$L/j5.log"; git checkout -q tools/x; record j5 "$AT" 0
                                                 case_ 'a part on changed files' 1 'RED  lint: ran on 1 changed files (job j5)'
good; echo z > crates/new; { part lint 0 2 ok; } > "$L/j5.log"; rm crates/new; record j5 "$AT" 0
                                                 case_ 'a part with a file added' 1 'RED  lint: ran on 1 changed files (job j5)'
good; echo w > .mpc-engine-words; { part lint 0 2 ok; } > "$L/j5.log"; rm .mpc-engine-words; record j5 "$AT" 0
                                                 case_ 'the private word list is no change' 0 'GREEN, 7 parts'
good; part newpart 0 1 ok > "$L/j5.log"; record j5 "$AT" 0
                                                 case_ 'a part the list does not name' 1 'RED  newpart: not in tools/gate-parts.txt (job j5)'
good; part far 0 1 ok > "$L/j5.log"; record j5 "$AT" 0
                                                 case_ 'a part listed as not run that ran' 1 'RED  far: listed as not run, and a log has it'
good; record j1 "$AT" 1;                         case_ 'a record that is no exit of 0' 1 "RED  j1: its record's exit is 1, not 0"
good; record j2 "$OLD" 0;                        case_ 'a record at another commit than its log' 1 'RED  j2: its record says commit'
good; rm "$L/j3.json";                           case_ 'a log with no record' 1 'RED  j3: no record beside its log'
good; echo hello > "$L/j5.log"; record j5 "$AT" 0; case_ 'a log that names no part' 1 "RED  j5: its log holds no part's begin line"
good; printf 'case ${PART:?} in\n  lint) timed l true ;;\n  brand-new) timed b true ;;\nesac\n' > tools/tests/full.sh
                                                 case_ 'an arm the list does not name' 1 'RED  brand-new: an arm of tools/tests/full.sh, not in tools/gate-parts.txt'
git checkout -q tools/tests/full.sh
# a part that ran before a word changed, in a file it does not read
good; { part win 0 1 ok; part small 0 1 "$CARGO"; } > "$L/j2.log"; git checkout -q "$DOC"; part slow 0 1 "$CARGO" > "$L/j5.log"; record j5 "$DOC" 0; git checkout -q "$AT"
                                                 case_ 'a part at another head, its own files the same' 0 "ok   slow: 3 tests passed (job j5, at $(printf '%.9s' "$DOC"), only files it doesn't read differ (1 of words))"
good; { part win 0 1 ok; part small 0 1 "$CARGO"; } > "$L/j2.log"; git checkout -q "$MORE"; part slow 0 1 "$CARGO" > "$L/j5.log"; record j5 "$MORE" 0; git checkout -q "$AT"
                                                 case_ 'one more file changed than those' 1 'crates/q differs'
# a job with a red part, and that part green in a job of its own
good; git checkout -q "$DOC"; { part win 1 1 ok; echo '=== FAILED: part win'; part slow 0 1 "$CARGO"; } > "$L/j5.log"; record j5 "$DOC" 1; git checkout -q "$AT"; { part win 0 1 ok; part small 0 1 "$CARGO"; } > "$L/j2.log"
                                                 case_ 'a red job, its red part run again' 0 "note j5: its record's exit is 1, from its red parts: win"
good; { part win 1 1 ok; echo '=== FAILED: part win'; part small 0 1 "$CARGO"; part slow 0 1 "$CARGO"; } > "$L/j2.log"; record j2 "$AT" 1
                                                 case_ 'a red job, its red part not run again' 1 'RED  win: exit 1 (job j2)'
good; git checkout -q "$DOC"; { part win 1 1 ok; echo '=== FAILED: part win'; echo '=== FAILED: something else'; part slow 0 1 "$CARGO"; } > "$L/j5.log"; record j5 "$DOC" 1; git checkout -q "$AT"
                                                 case_ 'a red job with more wrong than its red part' 1 "RED  j5: its record's exit is 1, not 0"
# a part run as shards (pl: pl:1 in job j6, pl:2 in j7): one part, each shard green, every target in one
shard_cases() {
  good; case_ 'a part run as shards: one line, its tests summed' 0 "ok   pl: 11 tests passed in 2 shards (jobs j6 j7); each of its 2 targets ran a test, its shards' together"
  good; case_ 'each shard has a line of its own' 0 "ok   pl:2: 4 tests passed (job j7, at $(printf '%.9s' "$AT")); a shard of pl, added up below"
  # shard 1 ran both targets, so only the missing shard is wrong
  good; rm "$L/j7.log" "$L/j7.json"; shard pl:1 "$NEXT" 0 t1 t2 > "$L/j6.log"
  case_ 'a shard in no log' 1 'RED  pl:2: in no log: pl runs as 2 shards, a job each, and each must run (shard 2 of 2)'
  good; shard pl:2 "$VI" 101 t2 > "$L/j7.log"; record j7 "$AT" 1
  case_ 'a shard red' 1 'RED  pl:2: exit 101 (job j7)'
  good; shard pl:2 "$VI" 0 t1 > "$L/j7.log"
  case_ 'a target in no shard' 1 "RED  pl: its shards' targets together: each-target: part pl: 1 of 2 targets ran no test"
}
shard_cases
# the plant: add-up takes a part with a shard in no log (MPC_ADDUP_PLANT=shard-missing-ok); the shard
# cases again, and only the missing-shard one may fail, at its own assertion
PLANT=shard-missing-ok; FELL=""; shard_cases; PLANT=""
if [ "$FELL" = "[a shard in no log]" ]; then echo "ok   the plant shard-missing-ok: caught by the case 'a shard in no log' alone"
else BAD=$((BAD + 1)); echo "FAIL the plant shard-missing-ok: the cases that failed with it: ${FELL:-none}; want [a shard in no log] alone"; fi
if [ "$BAD" = 0 ]; then echo "add-up self-test: ok ($N cases)"; exit 0; fi
echo "add-up self-test: $BAD of $N case(s) not as expected"; exit 1
