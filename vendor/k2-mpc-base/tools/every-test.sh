#!/bin/sh
# Does every test of ours run somewhere? A test nobody runs passes forever: compiled only with a
# feature no part turns on, for another system, or left out of a plain run with "run by name" as
# its reason. This holds three lists against each other:
#   every test there is   the part every-test's log (tools/tests/every-test.sh: the compiler's own
#                         list, for every feature list), and every #[test] in the source
#   what ran              the gate's saved logs: each test that passed, by name
#   what need not         tools/not-in-gate.txt: the tests no gate runs, each with what runs it
#
#   tools/every-test.sh judge MODE LOG|FOLDER...    MODE: landing or release
#   tools/every-test.sh record LOG|FOLDER...        a run of something outside the gate: each test of
#                         tools/not-in-gate.txt that passed in it goes into the record of such runs,
#                         with the job, its commit and its day (each JOB.log beside its JOB.json)
#
# Run from the repo root of a checkout that has the commits. Red, each by name:
#   - a test that is in no log and not in tools/not-in-gate.txt;
#   - for a release, one the list says something else runs, with no run of it on record, or with
#     none since the release before (the commit tools/public-text-base names): a landing prints both;
#   - a row of the list that matches no test, or only tests the gate did run;
#   - a test of the source in no feature list (it is for another system) that the list doesn't say;
#   - a name the source holds more often than the lists do: a second test of that name is never
#     compiled, and the first one's runs would hide it.
# Exit 0 green, 1 red, 2 usage. POSIX sh, awk, sed and git only. tools/test-every-test.sh is its
# self-test.
set -u
export LC_ALL=C
LIST=tools/not-in-gate.txt; RUNS=docs/evidence/runs/elsewhere.tsv
usage() { echo "usage: every-test.sh judge landing|release LOG|FOLDER... | record LOG|FOLDER..." >&2; exit 2; }
M=${1:-}; case $M in judge) MODE=${2:-}; case $MODE in landing|release) ;; *) usage ;; esac; [ $# -ge 3 ] || usage; shift 2 ;; record) [ $# -ge 2 ] || usage; shift ;; *) usage ;; esac
[ -f "$LIST" ] || { echo "every-test: no $LIST (run from the repo root)" >&2; exit 2; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
for a in "$@"; do if [ -d "$a" ]; then ls "$a"/*.log 2>/dev/null; else echo "$a"; fi; done > "$T/logs"
[ -s "$T/logs" ] || { echo "every-test: no log given" >&2; exit 2; }
grep -vE '^[[:space:]]*(#|$)' "$LIST" > "$T/rows"
bad=$(awk -F'|' 'NF != 4 || $1 == "" || $2 == "" || $3 == "" || $4 == "" { print; exit }' "$T/rows")
[ -z "$bad" ] || { echo "every-test: $LIST: a row that can't be read: $bad" >&2; exit 2; }

# passed LOG: `ID TEST` of each test that passed, from a nextest run; `?TARGET TEST` from cargo test,
# whose log names the binary and not its package
passed() {
  sed 's/\x1b\[[0-9;]*m//g' "$1" | awk '
    # nextest prints SLOW for a test still running past its time, then PASS; with --status-level fail
    # only SLOW and the end: one with no FAIL line of its own passed
    /^ *(SLOW|FAIL|SIGSEGV|SIGABRT|TIMEOUT) +\[/ { s = $0; sub(/^[^]]*\] */, "", s); sub(/^\([ 0-9]+\/[0-9]+\) */, "", s); split(s, a, " "); if (a[2] != "") { if ($1 == "SLOW") slow[a[1] " " a[2]] = 1; else bad[a[1] " " a[2]] = 1 }; next }
    /^ *(PASS|LEAK) +\[/ { s = $0; sub(/^[^]]*\] */, "", s); sub(/^\([ 0-9]+\/[0-9]+\) */, "", s); split(s, a, " "); if (a[2] != "") print a[1] " " a[2]; next }
    /^ +Running / { src = $2 == "unittests" ? $3 : $2; b = $NF; sub(/\)$/, "", b); sub(/^.*[\/\\(]/, "", b); sub(/(\.exe)?$/, "", b); sub(/-[0-9a-f]+$/, "", b); t = (src ~ /(^|\/)lib\.rs$/ ? "lib=" : "bin=") b; next }
    /^ +Doc-tests / { t = ""; next }
    # under --nocapture with one thread a test prints between its name and its `ok`: what its binary
    # ended with says it passed
    /^test .* \.\.\. / && t != "" { if ($0 ~ /\.\.\. ok *$/) print "?" t " " $2; else if ($0 !~ /\.\.\. (FAILED|ignored.*) *$/) open[++n] = "?" t " " $2; next }
    /^test result: / { if ($3 == "ok.") for (i = 1; i <= n; i++) print open[i]; n = 0 }
    END { for (k in slow) if (!(k in bad)) print k }' | sort -u
}
# `ID TEST` for each line of passed, given the tests there are: a cargo test binary is the lib of the
# package of that name, else a test, bin or example of that name
resolve() { # EXISTS < passed
  awk -v all="$1" '
    BEGIN { while ((getline l < all) > 0) { split(l, a, " "); p = a[1]; k = p; if (p ~ /::/) { sub(/^.*::/, "", k); sub(/^.*\//, "", k); k = "bin=" k } else k = "lib=" p
      gsub(/-/, "_", k); key = k " " a[2]; n[key]++; id[key] = id[key] (id[key] == "" ? "" : "\n") l } }
    substr($1, 1, 1) != "?" { print; next }
    { k = substr($1, 2); gsub(/-/, "_", k); key = k " " $2; if (key in id) print id[key]; if (n[key] > 1) print "every-test: " key " could be any of " n[key] " tests: run it under cargo-nextest, which names its package" > "/dev/stderr" }' | sort -u
}
: > "$T/exists"
while IFS= read -r f; do [ -f "$f" ] || { echo "every-test: no log $f" >&2; exit 2; }; sed 's/\x1b\[[0-9;]*m//g' "$f" | sed -n 's/^=== exists \([^ ]* [^ ]*\)$/\1/p'; done < "$T/logs" | sort -u > "$T/exists"

# the rows as `ID TEST BY WHY`, each glob (`*`) turned into what it matches
match() { # EXISTS: `ID TEST|BY|ROW` for each test a row names
  awk -F'|' -v all="$1" '
    function rx(s) { gsub(/[.+?()\[\]{}^$\\]/, "\\\\&", s); gsub(/\*/, ".*", s); return "^" s "$" }
    BEGIN { while ((getline l < all) > 0) { e[++n] = l } }
    { r = rx($1); q = rx($2); hit = 0
      for (i = 1; i <= n; i++) { split(e[i], a, " "); if (a[1] ~ r && a[2] ~ q) { print e[i] "|" $3 "|" NR; hit = 1 } }
      if (!hit) print "|" $3 "|" NR }' "$T/rows"
}

if [ "$M" = record ]; then
  [ -f "$RUNS" ] || { mkdir -p "$(dirname "$RUNS")"; printf '# The last run of each test no gate runs (tools/not-in-gate.txt), kept by tools/every-test.sh record:\n# PACKAGE::TARGET, the test, the job, its commit, the day.\n' > "$RUNS"; }
  # no list of every test in such a run'"'"'s log: the recorded one is taken from the rows and the source
  [ -s "$T/exists" ] || { echo "every-test: give the part every-test's log too: it says which package a test is in" >&2; exit 2; }
  match "$T/exists" | awk -F'|' '$1 != "" { print $1 }' | sort -u > "$T/want"
  while IFS= read -r f; do
    passed "$f" > "$T/p"; resolve "$T/exists" < "$T/p" 2>/dev/null | awk 'NR == FNR { w[$0] = 1; next } $0 in w' "$T/want" - > "$T/got"
    [ -s "$T/got" ] || continue
    r=${f%.log}.json; j=$(basename "$f" .log)
    [ -f "$r" ] || { echo "every-test: no record beside $f" >&2; exit 2; }
    c=$(sed -n 's/^  "commit": "\([^"]*\)",*$/\1/p' "$r"); e=$(sed -n 's/^  "endedAt": \([0-9]*\),*$/\1/p' "$r")
    [ -n "$c" ] && [ -n "$e" ] || { echo "every-test: $r: no commit or no end" >&2; exit 2; }
    d=$(awk -v s="$e" 'BEGIN { z = int(s / 86400) + 719468; era = int(z / 146097); doe = z - era * 146097; yoe = int((doe - int(doe / 1460) + int(doe / 36524) - int(doe / 146096)) / 365); y = yoe + era * 400; doy = doe - (365 * yoe + int(yoe / 4) - int(yoe / 100)); mp = int((5 * doy + 2) / 153); dd = doy - int((153 * mp + 2) / 5) + 1; m = mp < 10 ? mp + 3 : mp - 9; if (m <= 2) y++; printf "%04d-%02d-%02d", y, m, dd }')
    awk -v j="$j" -v c="$c" -v d="$d" '{ print $1 "\t" $2 "\t" j "\t" c "\t" d }' "$T/got" > "$T/new"
    # one line a test: the later day's
    { grep '^#' "$RUNS"; { grep -v '^#' "$RUNS"; cat "$T/new"; } | sort -t"$(printf '\t')" -k1,2 -k5,5r -s | awk -F'\t' '!seen[$1 FS $2]++'; } > "$T/runs" && cat "$T/runs" > "$RUNS"
    echo "every-test: recorded $(wc -l < "$T/got" | tr -d ' ') test(s) of job $j"
  done < "$T/logs"
  exit 0
fi

RED=0; red() { RED=$((RED + 1)); echo "RED  $*"; }
[ -s "$T/exists" ] || { echo "RED  no list of every test in these logs (the part every-test)"; echo "=== EVERY TEST: RED"; exit 1; }
while IFS= read -r f; do passed "$f"; done < "$T/logs" | sort -u > "$T/p"
resolve "$T/exists" < "$T/p" 2> "$T/err" > "$T/ran"
# a test whose only run names no package, when two tests have the name: nothing says which ran
while IFS= read -r l; do echo "note $l"; done < "$T/err"
# the source's own tests, by name: FILE:LINE NAME
git ls-files '*.rs' | grep -v '^vendor/' | while IFS= read -r f; do
  awk -v f="$f" '/^[ \t]*#\[([a-z_]+::)*test(_case)?(\]|\()/ { t = FNR; next }
    t && /fn[ \t]+\$/ { t = 0; next }
    t && match($0, /fn[ \t]+[A-Za-z0-9_]+/) { n = substr($0, RSTART, RLENGTH); sub(/^fn[ \t]+/, "", n); print n " " f ":" t; t = 0 }' "$f"
done > "$T/src"
[ -s "$T/src" ] || red "no #[test] found in the source: the scan reads nothing"
awk 'NR == FNR { n = $2; sub(/^.*::/, "", n); c[n]++; next } { s[$1]++; w[$1] = w[$1] " " $2 } END { for (n in s) if (s[n] > c[n]) print n "|" s[n] "|" c[n] + 0 "|" w[n] }' "$T/exists" "$T/src" | sort > "$T/uncompiled"
# a row for a test of another system names it `source`
awk -F'|' '$1 == "source" { print $2 }' "$T/rows" | sort > "$T/other"
while IFS='|' read -r n s c w; do
  if [ "$c" = 0 ]; then grep -qxF -- "$n" "$T/other" || red "$n: in the source and in no feature list, so compiled for another system only; $LIST doesn't say what runs it:$w"
  else red "$n: $s tests of the source have this name and $c are compiled: one is never built, and the other's runs would hide it:$w"; fi
done < "$T/uncompiled"
awk -F'|' '$3 == 0 { print $1 }' "$T/uncompiled" | sort > "$T/un0"
while IFS= read -r n; do grep -qxF -- "$n" "$T/un0" || red "$LIST: source|$n: no such test, or it is compiled here"; done < "$T/other"

# the list's rows against what exists and ran
grep -v '^source|' "$T/rows" > "$T/r2"; cp "$T/rows" "$T/allrows"; mv "$T/r2" "$T/rows"
match "$T/exists" > "$T/named"
awk -F'|' '$1 == "" { print $3 }' "$T/named" | while read -r k; do echo "$k $(sed -n "${k}p" "$T/rows")"; done > "$T/dead"
while read -r k row; do red "$LIST: matches no test: $row"; done < "$T/dead"
awk -F'|' 'NR == FNR { ran[$0] = 1; next } $1 != "" { n[$3]++; if ($1 in ran) r[$3]++ } END { for (k in n) if (r[k] == n[k]) print k }' "$T/ran" "$T/named" | sort -n > "$T/needless"
while read -r k; do red "$LIST: the gate runs every test this row names, so it goes: $(sed -n "${k}p" "$T/rows")"; done < "$T/needless"
awk 'NR == FNR { ran[$0] = 1; next } !($0 in ran)' "$T/ran" "$T/exists" > "$T/notrun"
awk -F'|' 'NR == FNR { if ($1 != "" && !($1 in by)) by[$1] = $2; next } { print $0 "|" by[$0] }' "$T/named" "$T/notrun" > "$T/left"
# the tests of another system, as `source NAME`
awk -F'|' '$1 == "source" { print "source " $2 "|" $3 }' "$T/allrows" >> "$T/left"
BASE=$(awk '!/^[ \t]*(#|$)/ { print; exit }' tools/public-text-base 2>/dev/null)
[ -f "$RUNS" ] && grep -v '^#' "$RUNS" > "$T/elsewhere" || : > "$T/elsewhere"
awk -F'|' '$3 ~ /\// { print $3 }' "$T/allrows" | sort -u | while IFS= read -r p; do [ -f "$p" ] || echo "$p"; done > "$T/nofile"
while IFS= read -r p; do red "$LIST: no file $p"; done < "$T/nofile"
TAB=$(printf '\t'); N=0; OLD=0; NONE=0; WAIT=0
while IFS='|' read -r t by; do
  case $by in
    "") red "${t#* }: no part runs it, and $LIST doesn't name it (${t%% *})"; continue ;;
    waits|input) WAIT=$((WAIT + 1)); continue ;;
  esac
  l=$(grep -F "${t%% *}$TAB${t#* }$TAB" "$T/elsewhere" | head -1)
  if [ -z "$l" ]; then
    if [ "$MODE" = release ]; then red "${t#* }: $by runs it, they say, and no run of it is on record in $RUNS (${t%% *})"
    else NONE=$((NONE + 1)); echo "NO RUN ON RECORD  ${t#* }: $by runs it, they say (${t%% *}): red at the next release"; fi
    continue
  fi
  j=$(printf '%s' "$l" | cut -f3); c=$(printf '%s' "$l" | cut -f4); d=$(printf '%s' "$l" | cut -f5)
  if git merge-base --is-ancestor "$BASE" "$c" 2>/dev/null; then N=$((N + 1)); continue; fi
  if [ "$MODE" = release ]; then red "${t#* }: $by ran it last on $d (job $j), before the last release"
  else OLD=$((OLD + 1)); echo "OLD  ${t#* }: $by ran it last on $d (job $j), before the last release: red at the next one"; fi
done < "$T/left"
awk -F'|' '$3 ~ /^(waits|input)$/ { print "NOT RUN " $2 ": " $4 }' "$T/rows"
E=$(wc -l < "$T/exists" | tr -d ' '); R=$(awk 'NR == FNR { e[$0] = 1; next } $0 in e' "$T/exists" "$T/ran" | wc -l | tr -d ' ')
s="$E tests there are, $R ran in the gate, $N ran elsewhere since the last release, $OLD before it, $NONE with no run on record, $WAIT wait"
if [ "$RED" = 0 ]; then echo "=== EVERY TEST: GREEN, $s"; exit 0; fi
echo "=== EVERY TEST: RED, $RED finding(s); $s"; exit 1
