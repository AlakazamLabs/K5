#!/bin/sh
# Add up a gate that ran as several jobs: every part the list names, at one commit, each green
# and with its count. A person reading job after job misses the one that never ran, or the one that
# ran somewhere else; this reads the saved logs.
#
#   tools/add-up.sh SET COMMIT LOG...     SET: landing, release or cut (tools/gate-parts.txt).
#       LOG: a job's whole saved log, JOB.log, with the runner's record of the job beside it,
#       JOB.json (`k2 compute logs JOB > JOB.log`, `k2 compute get JOB --json > JOB.json`); or a
#       folder of them.
#
# It can only judge the jobs it is given: a red job nobody hands it stays unknown to it, so its last
# line names every job it read, and the release note lists every job sent for the release, the red
# ones with their reason.
#
# Run from a checkout that has the commits (nothing is built or fetched). What a part ran on comes
# from its own begin and end lines (tools/part-line.sh). Red, each with its reason:
#   - a part of the set in no log; one that began and never ended (a log cut off, a job stopped);
#   - one whose exit isn't 0, whose job's record isn't at the same commit or isn't an exit of 0 (but
#     for a job with red parts of its own: its other parts count, and the red ones need a green run), or that
#     ran no step;
#   - one that ran on changed files;
#   - one that ran at another commit, unless every file it reads (the list's last field) is the
#     same at both: then its line says so;
#   - one that ran no test, where the list counts tests;
#   - a part in a log, or an arm of tools/tests/full.sh or tools/tests/public-cut-gate.sh, that the
#     list doesn't name; a part listed as not run that did run.
# A part listed as not run is printed as NOT RUN with its reason, and counted.
# A part run as shards (the list's `shards|X` row: the rows X:1 to X:N are one part, a job each;
# tools/tests/plants.sh) is one part: each shard is judged as above and printed with an ok line of
# its own, then the part's line names every shard's job, with the shards' tests summed; green only
# when every shard is. A shard in no log is red, by name, and so are the part's targets when one the
# targets list (at COMMIT) says it runs ran in no shard (tools/each-target.sh judge, over the
# targets each shard printed: one shard runs only some).
# Exit 0 green, 1 red, 2 usage. POSIX sh, awk and git only. tools/test-add-up.sh is its self-test.
set -u
export LC_ALL=C
[ $# -ge 3 ] || { echo "usage: add-up.sh landing|release|cut COMMIT LOG|FOLDER..." >&2; exit 2; }
SET=$1; LIST=tools/gate-parts.txt
[ -f "$LIST" ] || { echo "add-up: no $LIST (run from the repo root)" >&2; exit 2; }
AT=$(git rev-parse --verify --quiet "$2^{commit}") || { echo "add-up: no commit $2 here" >&2; exit 2; }
shift 2
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
grep -vE '^[[:space:]]*(#|$)' "$LIST" > "$T/list"
# a list of files a part doesn't read, by name, for READS; the parts run as shards
grep '^name|' "$T/list" > "$T/names-of"; grep '^shards|' "$T/list" | cut -d'|' -f2 | sort -u > "$T/sharded"
grep -vE '^(name|shards)\|' "$T/list" > "$T/rows"; mv "$T/rows" "$T/list"
bad=$(awk -F'|' 'NF != 4 || $1 !~ /^[a-z,]+$/ || $2 == "" || $3 !~ /^(tests|steps|ran|compiled|not run: .+)$/' "$T/list")
[ -z "$bad" ] || { echo "add-up: $LIST: a row that can't be read: $bad" >&2; exit 2; }
for n in $(cut -d'|' -f4 "$T/list" | grep '^!'); do grep -qF "name|$n|" "$T/names-of" || { echo "add-up: $LIST: no list named $n" >&2; exit 2; }; done
awk -F'|' -v s="$SET" '{ n = split($1, a, ","); for (i = 1; i <= n; i++) if (a[i] == s) print }' "$T/list" > "$T/set"
[ -s "$T/set" ] || { echo "add-up: $LIST names no part of $SET" >&2; exit 2; }
# a part run as shards: its rows are X:1 to X:N, a set holds all of them or none, and X has no row
while IFS= read -r x; do
  a=$(awk -F'|' -v x="$x" 'index($2, x ":") == 1 { print substr($2, length(x) + 2) }' "$T/list" | sort -un | tr '\n' ' ')
  w=$(awk -v n="$(echo $a | wc -w)" 'BEGIN { for (i = 1; i <= n; i++) printf "%d ", i }')
  [ -n "$a" ] && [ "$a" = "$w" ] || { echo "add-up: $LIST: the shards of $x are not $x:1 to $x:N: ${a:-none}" >&2; exit 2; }
  s=$(awk -F'|' -v x="$x" 'index($2, x ":") == 1 { print $2 }' "$T/set" | sort -u | wc -l | tr -d ' ')
  [ "$s" = 0 ] || [ "$s" = "$(echo $a | wc -w | tr -d ' ')" ] || { echo "add-up: $LIST: $SET has $s of the shards of $x, not all" >&2; exit 2; }
  ! awk -F'|' -v x="$x" '$2 == x' "$T/list" | grep -q . || { echo "add-up: $LIST: $x has a row of its own and is run as shards" >&2; exit 2; }
done < "$T/sharded"
: > "$T/sh-missing"; : > "$T/sh-ok"
RED=0; OK=0; TESTS=0; LEFT=0
red() { RED=$((RED + 1)); echo "RED  $*"; }
short() { printf '%.9s' "$1"; }

# every run of a part in the logs: JOB PART COMMIT CHANGED RC STEPS TESTS, RC `-` with no end line
: > "$T/runs"
for a in "$@"; do if [ -d "$a" ]; then ls "$a"/*.log 2>/dev/null; else echo "$a"; fi; done > "$T/logs"
[ -s "$T/logs" ] || red "no log given"
while IFS= read -r f; do
  j=$(basename "$f" .log); r=${f%.log}.json
  [ -f "$f" ] || { red "$j: no log $f"; continue; }
  sed 's/\x1b\[[0-9;]*m//g' "$f" | awk -v j="$j" '
    function cut() { if (part != "") print j, part, commit, changed, "-", "-", tests }
    /^=== begin [^ ]+ commit [^ ]+ tree [^ ]+ changed [^ ]+$/ { cut(); part = $3; commit = $5; changed = $9; tests = 0; next }
    /^=== end [^ ]+ commit [^ ]+ tree [^ ]+ changed [^ ]+ rc [0-9]+ steps [0-9]+$/ && $3 == part {
      if ($9 != 0) changed = $9
      print j, part, ($5 == commit ? commit : commit "-then-" $5), changed, $11, $13, tests; part = ""; next
    }
    # the runners` own totals: nextest, cargo test, vitest
    /Summary \[.*tests? run: / { s = $0; sub(/^.*run: /, "", s); if (s ~ /^[0-9]+ passed/) tests += s + 0; next }
    /^test result: [a-zA-Z]+\. [0-9]+ passed/ { tests += $4; next }
    /^ +Tests +.*[0-9]+ passed/ { s = $0; sub(/ passed.*$/, "", s); sub(/^.* /, "", s); tests += s; next }
    END { cut() }' > "$T/one"
  [ -s "$T/one" ] || { red "$j: its log holds no part's begin line"; continue; }
  if [ ! -f "$r" ]; then red "$j: no record beside its log ($r)"
  else
    x=$(sed -n 's/^  "exit": \([^,]*\),*$/\1/p' "$r"); c=$(sed -n 's/^  "commit": "\([^"]*\)",*$/\1/p' "$r")
    # an exit that is the red parts' own is judged there: each must be green in another job
    from=$(awk '$5 != "-" && $5 != 0 { printf " %s", $2 }' "$T/one")
    if [ "$x" != 0 ]; then
      if [ -n "$x" ] && [ "$x" != null ] && [ -n "$from" ] && ! grep -a '^=== FAILED: ' "$f" | grep -qv '^=== FAILED: part '; then echo "note $j: its record's exit is $x, from its red parts:$from"
      else red "$j: its record's exit is ${x:-missing}, not 0"; fi
    fi
    o=$(awk -v c="$c" '$3 != c { printf "%s%s at %s", (n++ ? ", " : ""), $2, substr($3, 1, 9) }' "$T/one")
    [ -z "$o" ] || red "$j: its record says commit ${c:-none}, its log: $o"
  fi
  cat "$T/one" >> "$T/runs"
done < "$T/logs"

# what is wrong with one run, as words (none: nothing)
wrong() { # RC CHANGED STEPS
  [ "$1" != - ] || { echo "began and has no end line: its log is cut off or its job was stopped"; return; }
  [ "$1" = 0 ] || { echo "exit $1"; return; }
  [ "$2" = 0 ] || { echo "ran on $2 changed files"; return; }
  [ "$3" -gt 0 ] || echo "ran no step"
}
# `same files (PATHS)` when every path PART reads is one object at both commits; else the first
# that isn't. No paths: the whole tree.
same() { # COMMIT READS
  git rev-parse --verify --quiet "$1^{commit}" > /dev/null || { echo "that commit isn't here to compare"; return 1; }
  if [ -z "$2" ]; then
    [ "$(git rev-parse "$1^{tree}")" = "$(git rev-parse "$AT^{tree}")" ] || { echo "it reads every file, and the trees differ"; return 1; }
    echo "same tree"; return 0
  fi
  case $2 in !*)
    d=$(git diff --no-renames --name-only "$1" "$AT" | while IFS= read -r p; do awk -F'|' -v n="$2" '$2 == n { print $4 }' "$T/names-of" | tr ' ' '\n' | grep -qxF -- "$p" || echo "$p"; done | head -1)
    [ -z "$d" ] || { echo "$d differs"; return 1; }
    echo "only files it doesn't read differ ($(git diff --no-renames --name-only "$1" "$AT" | wc -l | tr -d ' ') of ${2#!})"; return 0 ;;
  esac
  for p in $2; do
    a=$(git rev-parse --verify --quiet "$1:$p" || echo none); b=$(git rev-parse --verify --quiet "$AT:$p" || echo none)
    [ "$a" = "$b" ] || { echo "$p differs"; return 1; }
    [ "$a" != none ] || { echo "it reads $p, which is at neither"; return 1; }
  done
  echo "same files: $2"
}

while IFS='|' read -r sets part count reads; do
  case $count in "not run: "*)
    if grep -q "^[^ ]* $part " "$T/runs"; then red "$part: listed as not run, and a log has it: give its row a count"
    else LEFT=$((LEFT + 1)); echo "NOT RUN $part: ${count#not run: }"; fi
    continue ;;
  esac
  # a shard of a part run as shards: added up with the others below
  sh_of=""; case $part in *:*) ! grep -qxF -- "${part%:*}" "$T/sharded" || sh_of=${part%:*} ;; esac
  how="at $(short "$AT")"
  awk -v p="$part" -v c="$AT" '$2 == p && $3 == c' "$T/runs" > "$T/here"
  if [ ! -s "$T/here" ]; then
    awk -v p="$part" '$2 == p' "$T/runs" | tail -1 > "$T/here"
    [ -s "$T/here" ] || { if [ -n "$sh_of" ]; then echo "$part" >> "$T/sh-missing"; else red "$part: in no log"; fi; continue; }
    read -r j x c rest < "$T/here"
    s=$(same "$c" "$reads") || { red "$part: ran at $(short "$c"), not at $(short "$AT") (job $j): $s"; continue; }
    how="at $(short "$c"), $s"
  fi
  w=""
  while read -r a x c changed rc b n; do j=$a; steps=$b; tests=$n; w=$(wrong "$rc" "$changed" "$steps"); [ -z "$w" ] || { red "$part: $w (job $j)"; break; }; done < "$T/here"
  [ -z "$w" ] || continue
  case $count in
    tests) [ "$tests" -gt 0 ] || { red "$part: ran no test (job $j)"; continue; }; n="$tests tests passed" ;;
    steps) n="$steps steps" ;;
    ran) [ "$tests" -gt 0 ] || { red "$part: ran nothing (job $j)"; continue; }; n="$tests ran, figures not judged" ;;
    compiled) n="compiled, no test run" ;;
  esac
  if [ -n "$sh_of" ]; then
    echo "$part $tests $(awk '{ print $1 }' "$T/here" | sort -u | tr "\n" " ")" >> "$T/sh-ok"
    echo "ok   $part: $n (job $j, $how); a shard of $sh_of, added up below"; continue
  fi
  OK=$((OK + 1)); TESTS=$((TESTS + tests)); echo "ok   $part: $n (job $j, $how)"
done < "$T/set"

# a part run as shards (a `shards|X` row; tools/tests/plants.sh): one part, X:1 to X:N, a job each.
# Green only when every shard has a green run here (or at a commit its files are the same at): a
# shard in no log is red, by name. Its tests are the shards' summed, and its targets are judged over
# every shard's together (tools/each-target.sh judge, on the lines each shard's `show` printed), by
# the targets list at COMMIT. The plant MPC_ADDUP_PLANT=shard-missing-ok drops the check that every
# shard ran (tools/test-add-up.sh must catch it at its missing-shard case).
while IFS= read -r x; do
  n=$(awk -F'|' -v x="$x" 'index($2, x ":") == 1 { print $2 }' "$T/set" | sort -u | wc -l | tr -d ' ')
  [ "$n" -gt 0 ] || continue
  k=1; whole=yes; sum=0; js=""; : > "$T/sh-ran"
  while [ "$k" -le "$n" ]; do
    l=$(awk -v p="$x:$k" '$1 == p' "$T/sh-ok")
    if grep -qxF -- "$x:$k" "$T/sh-missing"; then
      [ "${MPC_ADDUP_PLANT:-}" = shard-missing-ok ] || { red "$x:$k: in no log: $x runs as $n shards, a job each, and each must run (shard $k of $n)"; whole=no; }
    elif [ -n "$l" ]; then
      sum=$((sum + $(echo "$l" | cut -d' ' -f2)))
      for j in $(echo "$l" | cut -d' ' -f3-); do
        js="$js $j"
        while IFS= read -r g; do [ "$(basename "$g" .log)" != "$j" ] || sh "$HERE/each-target.sh" ran "$x:$k" "$g" < /dev/null >> "$T/sh-ran"; done < "$T/logs"
      done
    else whole=no; fi
    k=$((k + 1))
  done
  [ "$whole" = yes ] || continue
  git show "$AT:tools/targets.txt" > "$T/targets" 2>/dev/null || { red "$x: no tools/targets.txt at $(short "$AT") to judge its shards' targets by"; continue; }
  sort -u "$T/sh-ran" > "$T/sh-ran.u"
  if v=$(sh "$HERE/each-target.sh" judge "$x" "$T/sh-ran.u" "$T/targets" < /dev/null 2>&1); then
    OK=$((OK + 1)); TESTS=$((TESTS + sum))
    echo "ok   $x: $sum tests passed in $n shards (jobs$js); $(printf '%s\n' "$v" | tail -1 | sed 's/^each-target: part [^:]*: //'), its shards' together"
  else
    printf '%s\n' "$v" | sed 's/^/     /'
    red "$x: its shards' targets together: $(printf '%s\n' "$v" | tail -1)"
  fi
done < "$T/sharded"

# a part the list doesn't name: in a log, or an arm of a runner
cut -d'|' -f2 "$T/list" | sort -u > "$T/names"
while read -r j part rest; do grep -qxF -- "$part" "$T/names" || red "$part: not in $LIST (job $j)"; done < "$T/runs"
for f in tools/tests/full.sh tools/tests/public-cut-gate.sh; do
  [ -f "$f" ] || continue
  awk '/^case \$\{PART/ { on = 1; next } /^esac/ { on = 0 } on && /^  [a-z0-9|-]+\)/ { s = $1; sub(/\).*$/, "", s); gsub(/\|/, "\n", s); print s }' "$f" | sort -u \
    | while read -r p; do grep -qE "^$p(:|$)" "$T/names" || echo "$p"; done > "$T/arms"
  while read -r p; do red "$p: an arm of $f, not in $LIST"; done < "$T/arms"
done
# every test there is against what these jobs ran, when the set has that list
if grep -q "|every-test|" "$T/set"; then
  sh tools/every-test.sh judge "$SET" "$@" > "$T/every" 2>&1; r=$?; cat "$T/every"
  [ "$r" = 0 ] || RED=$((RED + $(grep -c "^RED " "$T/every" | awk "{ print (\$1 > 0 ? \$1 : 1) }")))
fi
jobs=$(while IFS= read -r f; do basename "$f" .log; done < "$T/logs" | sort | tr "\n" " ")
if [ "$RED" = 0 ]; then r=0; w="GREEN, $OK parts"; else r=1; w="RED, $RED finding(s); $OK parts ok"; fi
echo "=== ADD-UP $SET at $AT: $w, $TESTS tests passed, $LEFT not run; given $(echo $jobs | wc -w | tr -d " ") job(s): ${jobs% }"; exit $r
