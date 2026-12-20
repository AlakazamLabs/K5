# Every test there is, as the compiler lists them, for tools/job.sh: the part `every-test` of
# tools/gate-parts.txt. tools/every-test.sh then holds the list against what the gate's jobs ran.
# Nothing runs here: each package of ours is built and listed (cargo nextest list, the #[ignore]d
# ones too) with no feature, with each feature its manifest declares, with every feature list
# tools/targets.txt names, and with all of them. A test compiled only with a feature nobody runs
# it with is then in the list, which no plain run would show.
#   === exists ID TEST      one line a test, the first time a feature list has it
#   === exists-in SET N     how many tests each feature list has
# A test no list holds (compiled only on another system) is found by tools/every-test.sh, in the
# source. The doc examples are not here: tools/each-target.sh judges them.
# PACKAGE|ITS MANIFEST|THE MANIFEST THAT BUILDS IT|ITS TARGETS (default --all-targets): the fuzz crate's
# bins are libFuzzer's, which take no --list
ET_D=$(mktemp -d); : > "$ET_D/all"
ET_PKGS="k2-mpc-base|crates/base/Cargo.toml|Cargo.toml
k2-mpc-spec-undo|crates/spec-undo/Cargo.toml|Cargo.toml
mpc-tools|tools/mpc-tools/Cargo.toml|tools/mpc-tools/Cargo.toml
k2-mpc-perf|tools/perf/Cargo.toml|tools/perf/Cargo.toml"
et_sets() { # PKG MANIFEST: its feature lists, one a line (none: `-`)
  echo -
  awk '/^\[features\]/ { f = 1; next } /^\[/ { f = 0 } f && /^[a-z0-9_-]+ *=/ { sub(/ *=.*/, ""); if ($0 != "default") print }' "$2"
  awk -F'|' -v p="$1" '$1 == p && $2 ~ /^(lib|test|bin|example|bench)$/ && $4 != "" { print $4 }' tools/targets.txt
  grep -q '^\[features\]' "$2" && echo all || true
}
et_list() { # PKG MANIFEST TARGETS SET
  case $4 in -) set -- "$1" "$2" "$3" "$4" ;; all) set -- "$1" "$2" "$3" "$4" --all-features ;; *) set -- "$1" "$2" "$3" "$4" --features "$4" ;; esac
  et_p=$1; et_m=$2; et_t=$3; et_s=$4; shift 4
  cargo nextest list --color never --locked --manifest-path "$et_m" -p "$et_p" $et_t --run-ignored all "$@" > "$ET_D/out" 2> "$ET_D/err" || { tail -40 "$ET_D/err"; return 1; }
  # `ID TEST` a line (what nextest prints into a file), or `ID:` at the margin and its tests indented
  awk '/^[^ ].*:$/ { id = $0; sub(/:$/, "", id); next } /^[^ ]+ [^ ]+$/ { print; next } /^    [^ ]/ && id != "" { print id " " $1; next } NF { print "every-test: a line of the list that cannot be read: " $0 > "/dev/stderr"; bad = 1 } END { exit bad }' "$ET_D/out" > "$ET_D/set" || return 1
  [ -s "$ET_D/set" ] || { echo "every-test: $et_p with $et_s lists no test"; return 1; }
  echo "=== exists-in $et_p|$et_s $(wc -l < "$ET_D/set" | tr -d ' ')"
  # (a file of no lines read first would be taken for the second: read the first in BEGIN)
  awk -v had="$ET_D/all" 'BEGIN { while ((getline l < had) > 0) h[l] = 1 } !($0 in h) { print "=== exists " $0 }' "$ET_D/set"
  cat "$ET_D/set" >> "$ET_D/all"
}
# the performance harness builds at the kit's lock (a workspace of its own, with none of its own):
# copied in, resolved once and held to the kit's by tools/tests/harness-lock.sh, as the gate's other
# perf steps are. Then each list is --locked to that
. tools/tests/harness-lock.sh
timed "perf lock" harness_lock tools/perf k2-mpc-perf 0.0.0
echo "$ET_PKGS" | while IFS='|' read -r p m w t; do et_sets "$p" "$m" | awk '!seen[$0]++' | sed "s#^#$p|$w|${t:---all-targets}|#"; done > "$ET_D/sets"
while IFS='|' read -r p w t s <&3; do timed "list $p [$s]" et_list "$p" "$w" "$t" "$s"; done 3< "$ET_D/sets"
echo "=== every-test: $(sort -u "$ET_D/all" | wc -l | tr -d ' ') tests in $(wc -l < "$ET_D/sets" | tr -d ' ') feature lists"
rm -f tools/perf/Cargo.lock
rm -rf "$ET_D"
