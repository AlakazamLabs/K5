#!/bin/sh
# Self-test of tools/each-target.sh: the targets read from each runner's output, and a target the
# list says a part runs that ran no test is red. The runners are stand-ins that print their
# output's shape; no build. POSIX sh and awk only.
#
#   tools/test-each-target.sh      exit 0 every case as expected, 1 not
set -u
E=$(cd "$(dirname "$0")" && pwd)/each-target.sh
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
cat > "$T/rows" <<'EOT'
# a comment
k-a|lib|k_a||p1,p2
k-a|doctest|k_a||docs
k-a|test|one||p1
k-a|test|two||p1
k-a|test|cost||built-only:p1: needs a quiet machine
k-a|bin|k-a||built-only:p1: no tests of its own
k-a|test|gated|alpha-x,beta|p3
k-a|feature|beta||p3
EOT
pass() { printf '        PASS [   0.042s] (  1/3) %s a_test\n' "$@"; }
lib='k-a'; one='k-a::one'; two='k-a::two'
N=0; BAD=0
# case_ NAME EXIT TEXT PART LOG [CMD WORDS...]: a step that printed LOG, then the part judged
case_() {
  name=$1; want=$2; text=$3; part=$4; printf '%s\n' "$5" > "$T/log"; shift 5; N=$((N + 1)); : > "$T/ran"
  out=$(sh "$E" run "$T/ran" sh "$T/show" "$@" 2>&1; sh "$E" judge "$part" "$T/ran" "$T/rows" 2>&1); got=$?
  if [ "$got" = "$want" ] && printf '%s\n' "$out" | grep -qF -- "$text"; then echo "ok   $name"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $name: exit $got, want $want and \"$text\""; printf '%s\n' "$out" | sed 's/^/     /'
}
# step_ NAME EXIT TEXT CMD...: `run` alone
step_() {
  name=$1; want=$2; text=$3; shift 3; N=$((N + 1)); : > "$T/ran"
  out=$(sh "$E" run "$T/ran" "$@" 2>&1); got=$?
  if [ "$got" = "$want" ] && printf '%s\n' "$out" | grep -qF -- "$text"; then echo "ok   $name"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $name: exit $got, want $want and \"$text\""; printf '%s\n' "$out" | sed 's/^/     /'
}
printf 'cat "%s"\n' "$T/log" > "$T/show"
case_ 'each target of a part ran'           0 'part p1: each of its 3 targets ran a test' p1 "$(pass "$lib" "$one" "$two")"
case_ 'one whose tests are all ignored'     1 'k-a|test|two|: part p1 ran no test of it'  p1 "$(pass "$lib" "$one")"
case_ 'a lib with none'                     1 'k-a|lib|k_a|: part p1 ran no test of it'   p1 "$(pass "$one" "$two")"
case_ 'a failed test is a test that ran'    0 'ran a test' p1 "$(pass "$lib" "$one"; printf '        FAIL [   0.1s] (3/3) k-a::two b\n')"
case_ 'a slow warning is not'               1 'k-a|test|two|' p1 "$(pass "$lib" "$one"; printf '        SLOW [> 60.000s] (3/3) k-a::two b\n')"
case_ 'the features are the row'\''s'       0 'each of its 1 targets' p3 "$(pass k-a::gated)" --features beta,alpha-x
case_ 'another feature list is another row' 1 'k-a|test|gated|alpha-x,beta: part p3 ran no test of it' p3 "$(pass k-a::gated)" --features beta
case_ 'a part no row names'                 1 'names no target that part p9 runs' p9 "$(pass "$lib")"
C='     Running unittests src/lib.rs (/t/debug/deps/k_a-0f1e)
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out
     Running tests/one.rs (/t/debug/deps/one-0f1e)
test result: ok. 1 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out
     Running tests/two.rs (/t/debug/deps/two-0f1e)
test result: ok. 0 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out'
case_ 'cargo test: a target all ignored'    1 'k-a|test|two|: part p1 ran no test of it' p1 "$C"
case_ 'cargo test: each ran'                0 'each of its 3 targets' p1 "$(printf '%s\n' "$C" | sed 's/ 0 passed/ 4 passed/')"
case_ 'cargo test: the doc tests'           0 'each of its 1 targets' docs "$(printf '   Doc-tests k_a\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n')"
echo "$(pass "$lib")" > "$T/log"
step_ 'the step'\''s own exit'              3 'PASS' sh -c "cat '$T/log'; exit 3"
step_ 'a step that ran none'                1 'NO TESTS RAN' echo nothing
step_ 'cargo test -q names no target'       2 'names no target' cargo test -q
# a part in shards (PART=p1:K): each shard shows the targets it ran, and the judge reads them together
# shard_ NAME EXIT TEXT LOG1 LOG2: shard 1 printed LOG1, shard 2 LOG2; each shown, read back, judged
shard_() {
  name=$1; want=$2; text=$3; N=$((N + 1))
  printf '%s\n' "$4" > "$T/log"; : > "$T/ran"; sh "$E" run "$T/ran" sh "$T/show" > /dev/null 2>&1; sh "$E" show p1:1 "$T/ran" > "$T/shard1" 2>&1
  printf '%s\n' "$5" > "$T/log"; : > "$T/ran"; sh "$E" run "$T/ran" sh "$T/show" > /dev/null 2>&1; sh "$E" show p1:2 "$T/ran" > "$T/shard2" 2>&1
  sh "$E" ran p1:1 "$T/shard1" > "$T/both"; sh "$E" ran p1:2 "$T/shard1" "$T/shard2" >> "$T/both"
  out=$(cat "$T/shard1" "$T/shard2"; sh "$E" judge p1 "$T/both" "$T/rows" 2>&1); got=$?
  if [ "$got" = "$want" ] && printf '%s\n' "$out" | grep -qF -- "$text"; then echo "ok   $name"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $name: exit $got, want $want and \"$text\""; printf '%s\n' "$out" | sed 's/^/     /'
}
shard_ 'two shards, each target in one'      0 'part p1: each of its 3 targets ran a test' "$(pass "$lib" "$one")" "$(pass "$two")"
shard_ 'a shard shows its own lines'         0 "=== ran p1:2 |k-a|test|two" "$(pass "$lib" "$one")" "$(pass "$two")"
shard_ 'a target in neither shard'           1 'k-a|test|two|: part p1 ran no test of it' "$(pass "$lib" "$one")" "$(pass "$one")"
N=$((N + 1)); : > "$T/ran"; out=$(sh "$E" show p1:1 "$T/ran" 2>&1); got=$?
if [ "$got" = 1 ] && printf '%s\n' "$out" | grep -qF 'part p1:1 ran no target' && ! printf '%s\n' "$out" | grep -q '^=== ran '; then echo "ok   a shard that ran nothing shows nothing and fails"
else BAD=$((BAD + 1)); echo "FAIL a shard that ran nothing: exit $got, want 1, no line shown"; printf '%s\n' "$out" | sed 's/^/     /'; fi
if [ "$BAD" = 0 ]; then echo "each-target self-test: ok ($N cases)"; exit 0; fi
echo "each-target self-test: $BAD of $N case(s) not as expected"; exit 1
