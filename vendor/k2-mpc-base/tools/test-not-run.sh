#!/bin/sh
# Self-test of tools/not-run.sh: what it names, what it counts, and a test that returns early
# refused, in a small tree of its own. POSIX sh, find and awk only.
#
#   tools/test-not-run.sh      exit 0 every case as expected, 1 not
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/a/tests" "$T/vendor/v/tests"
printf '[package]\nname = "a"\n\n[[test]]\nname = "off"\ntest = false\n\n[[test]]\nname = "gated"\nrequired-features = ["slow"]\n' > "$T/a/Cargo.toml"
printf '#[test]\nfn plain() {}\n\n#[test]\n#[ignore = "a measurement: run by measure.sh"]\nfn sizes() {}\n' > "$T/a/tests/one.rs"
printf '#[test]\nfn o() {}\n' | tee "$T/a/tests/off.rs" "$T/a/tests/gated.rs" > /dev/null
printf '#![cfg(feature = "mutants")]\n#[test]\nfn m() {}\n' > "$T/a/tests/mutants.rs"
printf '#[test]\n#[ignore]\nfn theirs() {}\n' > "$T/vendor/v/tests/x.rs"
BAD=0; N=0
# case_ NAME EXIT TEXT [ARGS...]: the run ends with EXIT and prints TEXT as a whole line
case_() {
  name=$1; want=$2; text=$3; shift 3; N=$((N + 1))
  out=$(sh "$HERE/not-run.sh" "$@" "$T" 2>&1); got=$?
  if [ "$got" = "$want" ] && printf '%s\n' "$out" | grep -qxF -- "$text"; then echo "ok   $name"; return; fi
  BAD=$((BAD + 1)); echo "FAIL $name: exit $got, want $want and the line \"$text\""; printf '%s\n' "$out" | sed 's/^/     /'
}
case_ 'an ignored test, with its reason' 0 'NOT RUN: a/tests/one.rs::sizes: a measurement: run by measure.sh'
case_ 'a file behind a feature'          0 'NOT RUN: a/tests/mutants.rs (1 test(s)): needs --features mutants'
case_ 'a file the manifest gates'        0 'NOT RUN: a/tests/gated.rs (1 test(s)): needs --features slow'
case_ 'a file the manifest switches off' 0 'NOT RUN: a/tests/off.rs (1 test(s)): test = false in its manifest: run by name'
case_ 'the counts (vendor/ left out)'    0 'not-run: 1 ignored test(s) and 3 test file(s) NOT RUN here'
case_ 'what this run did run'            0 'not-run: 0 ignored test(s) and 2 test file(s) NOT RUN here, 2 run by name' --ran sizes --ran mutants
printf '#[test]\nfn early() {\n    let Some(_d) = std::env::var_os("DIR") else {\n        return;\n    };\n}\n' > "$T/a/tests/two.rs"
case_ 'a test that returns early'        1 'not-run: a/tests/two.rs:3: a test returns early here, and cargo counts it as passed: #[ignore] it'
if [ "$BAD" = 0 ]; then echo "not-run self-test: ok ($N cases)"; exit 0; fi
echo "not-run self-test: $BAD of $N case(s) not as expected"; exit 1
