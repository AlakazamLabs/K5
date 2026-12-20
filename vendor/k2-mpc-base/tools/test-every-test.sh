#!/bin/sh
# Self-test of tools/every-test.sh: a small repository whose tests each run somewhere is green, and
# each way a test can run nowhere is red on its own (compiled only with a feature nobody runs, in no
# list, left to a script with no run on record, or an old one, hidden by another of its name...).
# Made-up logs in a temporary folder. POSIX sh, awk, sed and git only.
#
#   tools/test-every-test.sh      exit 0 every case as expected, 1 not
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
R=$T/repo; L=$T/logs
mkdir -p "$R/tools" "$R/crates/a/src" "$R/crates/a/tests" "$R/docs/evidence/runs"
cd "$R" || exit 2
git init -q . && git config user.name t && git config user.email t@example.invalid && git config commit.gpgsign false
t() { printf '    #[test]\n    fn %s() {}\n' "$1"; }
{ t one; t two; printf '#[cfg(windows)]\n'; t far; } > crates/a/src/lib.rs
{ t one; t big; t behind; } > crates/a/tests/it.rs
echo 'echo' > tools/big.sh
cat > tools/not-in-gate.txt <<'EOT'
a::it|big|tools/big.sh|hours
source|far|elsewhere|another system
EOT
git add -A && git commit -qm old && OLD=$(git rev-parse HEAD)
git commit -q --allow-empty -m release && REL=$(git rev-parse HEAD)
echo "$REL" > tools/public-text-base; git add -A; git commit -qm now && NOW=$(git rev-parse HEAD)
RUNS=docs/evidence/runs/elsewhere.tsv; TAB=$(printf '\t')
N=0; BAD=0
exists() { printf '=== exists %s\n' 'a one' 'a two' 'a::it one' 'a::it big' 'a::it behind'; }
P='        PASS [   0.001s] (1/4)'
ran() { printf '%s a one\n%s a two\n%s a::it one\n' "$P" "$P" "$P"; printf '     Running tests/it.rs (target/debug/deps/it-0f1e2d)\ntest behind ... ok\n'; }
good() {
  git checkout -q .; rm -rf "$L"; mkdir "$L"; exists > "$L/j1.log"; ran > "$L/j2.log"
  printf 'a::it%sbig%sj9%s%s%s2026-01-02\nsource%sfar%sj8%s%s%s2026-01-02\n' "$TAB" "$TAB" "$TAB" "$NOW" "$TAB" "$TAB" "$TAB" "$TAB" "$REL" "$TAB" > "$RUNS"
}
# case_ NAME MODE EXIT TEXT: the logs judged in MODE end with EXIT, TEXT on a line; one finding when red
case_() {
  N=$((N + 1)); out=$(sh "$HERE/every-test.sh" judge "$2" "$L" 2>&1); got=$?
  reds=$(printf '%s\n' "$out" | grep -c '^RED ')
  if [ "$got" = "$3" ] && printf '%s\n' "$out" | grep -qF -- "$4" && [ "$reds" = "$3" ]; then echo "ok   $1"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $1: exit $got with $reds finding(s), want $3 and \"$4\""; printf '%s\n' "$out" | sed 's/^/     /'
}
good; case_ 'every test runs somewhere' landing 0 'GREEN, 5 tests there are, 4 ran in the gate, 2 ran elsewhere since the last release, 0 before it, 0 with no run on record, 0 wait'
good; grep -v behind "$L/j2.log" > "$T/x"; cp "$T/x" "$L/j2.log"
      case_ 'one compiled with a feature nobody runs' landing 1 'RED  behind: no part runs it'
good; sed 's/ a::it one$/ a::it other/' "$L/j2.log" > "$T/x"; cp "$T/x" "$L/j2.log"
      case_ 'one hidden by a test of its name in another file' landing 1 'RED  one: no part runs it, and tools/not-in-gate.txt doesn'"'"'t name it (a::it)'
good; grep -v 'big' "$RUNS" > "$T/x"; cp "$T/x" "$RUNS"
      case_ 'run by a script, no run on record, at a landing' landing 0 'NO RUN ON RECORD  big: tools/big.sh runs it, they say'
      case_ 'run by a script, no run on record, at a release' release 1 'RED  big: tools/big.sh runs it, they say, and no run of it is on record'
good; sed "s/$NOW/$OLD/" "$RUNS" > "$T/x"; cp "$T/x" "$RUNS"
      case_ 'an old run, at a landing' landing 0 'OLD  big: tools/big.sh ran it last on 2026-01-02 (job j9), before the last release: red at the next one'
      case_ 'an old run, at a release' release 1 'RED  big: tools/big.sh ran it last on 2026-01-02 (job j9), before the last release'
good; sed 's/^a::it|big.*/a::it|big|waits|its engine/' tools/not-in-gate.txt > "$T/x"; cp "$T/x" tools/not-in-gate.txt
      case_ 'one that waits, named with what for' release 0 'NOT RUN big: its engine'
good; sed 's/|far|/|fur|/' tools/not-in-gate.txt > "$T/x"; cp "$T/x" tools/not-in-gate.txt; t fur >> crates/a/src/lib.rs; sed 's/far/fur/' "$RUNS" > "$T/x"; cp "$T/x" "$RUNS"
      case_ 'a test of another system nobody names' landing 1 'RED  far: in the source and in no feature list'
good; t two >> crates/a/tests/it.rs
      case_ 'a second test of a name, never compiled' landing 1 'RED  two: 2 tests of the source have this name and 1 are compiled'
good; echo 'a|gone|tools/big.sh|why' >> tools/not-in-gate.txt
      case_ 'a row that matches no test' landing 1 'RED  tools/not-in-gate.txt: matches no test: a|gone|'
good; echo 'a|two|tools/big.sh|why' >> tools/not-in-gate.txt
      case_ 'a row for a test the gate runs' landing 1 'so it goes: a|two|'
good; sed 's#tools/big.sh#tools/none.sh#' tools/not-in-gate.txt > "$T/x"; cp "$T/x" tools/not-in-gate.txt
      case_ 'a script that is not there' landing 1 'RED  tools/not-in-gate.txt: no file tools/none.sh'
good; rm "$L/j1.log"; case_ 'no list of every test' landing 1 'RED  no list of every test in these logs'
# the record: a log of a run elsewhere gives its tests their job, commit and day
good; : > "$RUNS"; mkdir "$T/else"; cp "$L/j1.log" "$T/else/list.log"
printf '     Running tests/it.rs (target/debug/deps/it-0f1e2d)\ntest big ... a figure: 7\nok\n\ntest result: ok. 1 passed; 0 failed\n' > "$T/else/j7.log"
printf '{\n  "commit": "%s",\n  "endedAt": 1797282442,\n  "exit": 0\n}\n' "$NOW" > "$T/else/j7.json"
sh "$HERE/every-test.sh" record "$T/else" > "$T/out" 2>&1
N=$((N + 1)); if [ "$(grep -v '^#' "$RUNS")" = "a::it${TAB}big${TAB}j7${TAB}$NOW${TAB}2026-12-14" ]; then echo "ok   a run elsewhere recorded, only what the list names"; else BAD=$((BAD + 1)); echo "FAIL the record:"; cat "$T/out" "$RUNS"; fi
# a long test nextest names only as SLOW, with no FAIL line, passed; one with a FAIL line did not
good; : > "$RUNS"; rm -rf "$T/else"; mkdir "$T/else"; cp "$L/j1.log" "$T/else/list.log"
printf '        SLOW [  78.000s] (1/2) a::it big\n        SLOW [  80.000s] (2/2) a::it behind\n        FAIL [  81.000s] (2/2) a::it behind\n' > "$T/else/j6.log"
printf '{\n  "commit": "%s",\n  "endedAt": 1797282442,\n  "exit": 0\n}\n' "$NOW" > "$T/else/j6.json"
printf 'a::it|behind|tools/big.sh|why\n' >> tools/not-in-gate.txt
sh "$HERE/every-test.sh" record "$T/else" > "$T/out" 2>&1
N=$((N + 1)); if [ "$(grep -v '^#' "$RUNS" | cut -f1-3)" = "a::it${TAB}big${TAB}j6" ]; then echo "ok   a test named only as slow, and passed"; else BAD=$((BAD + 1)); echo "FAIL the slow record:"; cat "$T/out" "$RUNS"; fi
if [ "$BAD" = 0 ]; then echo "every-test self-test: ok ($N cases)"; exit 0; fi
echo "every-test self-test: $BAD of $N case(s) not as expected"; exit 1
