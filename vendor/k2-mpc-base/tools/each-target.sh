#!/bin/sh
# Judge a gate's tests target by target. A step over many targets passes when one of them ran
# something, so a target whose tests are all ignored, or which compiles to nothing without a
# feature, reads as run. Here every target the targets list says a part runs must have run at
# least one test in it.
#
#   tools/each-target.sh run RAN CMD...          runs CMD (`cargo nextest run ...` or `cargo test
#       ...`, without -q, which hides the targets' names), prints its output, adds the targets
#       it ran a test of to the file RAN, with CMD's features, and ends with CMD's exit. A CMD
#       that passed and ran no test at all fails.
#   tools/each-target.sh judge PART RAN [ROWS]   after a part's last step: fails for every row of
#       ROWS (default tools/targets.txt; its format: tools/check-targets.sh) that names PART as
#       running it and has no test of it in RAN. Such a row is wrong, or its tests went missing:
#       list a target that can't run in a gate as `built-only:PART: REASON`, the reason saying why.
#   tools/each-target.sh show PART RAN           a shard's last step, in place of judge (PART=plants:K,
#       which runs only some of the part's targets): prints each line of RAN as `=== ran PART LINE`
#       for tools/add-up.sh; fails when RAN is empty.
#   tools/each-target.sh ran PART LOG...         the lines `show` printed for PART in the LOGs, as
#       RAN holds them: tools/add-up.sh judges the part over its shards' lines together.
#
# The kit's parts (tools/tests/full.sh) and the packs' scripts/check.sh use it. POSIX sh and awk
# only. Exit: CMD's; judge: 0 every target ran, 1 not, 2 usage.
set -u
export LC_ALL=C
usage() { echo "usage: each-target.sh run RAN CMD... | judge PART RAN [ROWS] | show PART RAN | ran PART LOG..." >&2; exit 2; }
case ${1:-} in
run)
  [ $# -ge 3 ] || usage
  RAN=$2; shift 2
  # the features CMD asks for, as a row writes them: sorted, comma-separated, or `all`
  F=""; prev=""; harness=0; quiet=0; nextest=0
  for a in "$@"; do
    [ "$harness" = 0 ] || break
    case $prev in --features|-F) F="$F,$a"; prev=""; continue ;; esac
    case $a in
      --) harness=1 ;;
      --features=*) F="$F,${a#--features=}" ;;
      --all-features) F=all ;;
      nextest) nextest=1 ;;
      -q|--quiet) quiet=1 ;;
    esac
    prev=$a
  done
  if [ "$quiet" = 1 ] && [ "$nextest" = 0 ]; then
    echo "each-target: cargo test -q names no target: run it without -q: $*" >&2; exit 2
  fi
  F=$(printf '%s\n' "$F" | tr ', ' '\n\n' | sed '/^$/d' | sort -u | tr '\n' ',' | sed 's/,$//')
  LOG=$(mktemp); trap 'rm -f "$LOG" "$LOG.rc"' EXIT
  { "$@" 2>&1; echo $? > "$LOG.rc"; } | tee "$LOG"
  rc=$(cat "$LOG.rc")
  # one line a target: FEATURES|PACKAGE|KIND|NAME (`*` where the runner prints none: the package
  # under cargo test, a lib's name under nextest)
  sed 's/\x1b\[[0-9;]*m//g' "$LOG" | awk -v f="$F" '
    function put(p, k, n) { gsub(/-/, "_", n); if (!seen[p, k, n]++) print f "|" p "|" k "|" n }
    # nextest: `  PASS [   0.042s] (  1/241) PACKAGE::TARGET test`; a lib is PACKAGE alone, a bin
    # or an example PACKAGE::bin/NAME (SLOW lines give a limit, `[> 60.000s]`, and are no result)
    /^ +[A-Z][A-Z0-9 -]* +\[ *[0-9.]+s\] / {
      id = $0; sub(/^[^]]*\] +/, "", id); sub(/^\( *[0-9]+\/[0-9]+\) +/, "", id); sub(/ .*$/, "", id)
      i = index(id, "::")
      if (!i) { put(id, "lib", "*"); next }
      p = substr(id, 1, i - 1); n = substr(id, i + 2); k = "test"
      if ((j = index(n, "/"))) { k = substr(n, 1, j - 1); n = substr(n, j + 1) }
      put(p, k, n); next
    }
    # cargo test: `Running tests/NAME.rs (.../NAME-HASH)`, `Running unittests src/lib.rs (...)`,
    # `Doc-tests NAME`, then that target`s own result line
    /^ +Running / {
      src = $2 == "unittests" ? $3 : $2; n = $NF; sub(/\)$/, "", n); sub(/^.*[\/\\(]/, "", n); sub(/(\.exe)?$/, "", n); sub(/-[0-9a-f]+$/, "", n)
      k = "bin"; if (src ~ /(^|\/)lib\.rs$/) k = "lib"; else if (src ~ /(^|\/)tests\//) k = "test"
      else if (src ~ /(^|\/)examples\//) k = "example"; else if (src ~ /(^|\/)benches\//) k = "bench"
      next
    }
    /^ +Doc-tests / { k = "doctest"; n = $2; next }
    /^test result: / {
      c = 0; for (i = 2; i <= NF; i++) if ($i ~ /^(passed|failed);?$/) c += $(i - 1)
      if (n != "" && c > 0) put("*", k, n)
      n = ""
    }' > "$LOG.ran"
  some=$(grep -c . "$LOG.ran" || true); cat "$LOG.ran" >> "$RAN"; rm -f "$LOG.ran"
  [ "$rc" = 0 ] || exit "$rc"
  [ "$some" -gt 0 ] || { echo "each-target: NO TESTS RAN (a filter matched nothing, or every test is ignored): $*"; exit 1; }
  exit 0 ;;
judge)
  [ $# -eq 3 ] || [ $# -eq 4 ] || usage
  PART=$2; RAN=$3; ROWS=${4:-tools/targets.txt}
  [ -f "$ROWS" ] && [ -f "$RAN" ] || { echo "each-target: no file $ROWS or $RAN" >&2; exit 2; }
  awk -F'|' -v part="$PART" -v rows="$ROWS" '
    FILENAME != rows { ran[$0] = 1; next }
    /^[ \t]*(#|$)/ { next }
    $2 !~ /^(lib|doctest|bin|test|example|bench)$/ || $5 ~ /^(built-only|excluded|product):/ || $5 ~ /pending ruling/ { next }
    {
      here = 0; m = split($5, ps, ","); for (i = 1; i <= m; i++) { gsub(/^ +| +$/, "", ps[i]); if (ps[i] == part) here = 1 }
      if (!here) next
      n++; t = $3; gsub(/-/, "_", t)
      k = $4 "|" $1 "|" $2 "|"
      if ((k t) in ran || (k "*") in ran || ($4 "|*|" $2 "|" t) in ran) next
      bad++; print "each-target: " rows ":" FNR ": " $1 "|" $2 "|" $3 "|" $4 ": part " part " ran no test of it"
    }
    END {
      if (!n) { print "each-target: " rows " names no target that part " part " runs"; exit 1 }
      if (bad) { print "each-target: part " part ": " bad " of " n " targets ran no test"; exit 1 }
      print "each-target: part " part ": each of its " n " targets ran a test"
    }' "$RAN" "$ROWS" ;;
show)
  [ $# -eq 3 ] || usage
  [ -f "$3" ] || { echo "each-target: no file $3" >&2; exit 2; }
  n=$(sort -u "$3" | grep -c . || true)
  [ "$n" -gt 0 ] || { echo "each-target: part $2 ran no target: nothing to show"; exit 1; }
  sort -u "$3" | sed '/^$/d; s/^/=== ran '"$2"' /'
  echo "each-target: part $2 ran a test of $n target(s), shown for tools/add-up.sh" ;;
ran)
  [ $# -ge 3 ] || usage
  P=$2; shift 2
  for f in "$@"; do [ -f "$f" ] || { echo "each-target: no log $f" >&2; exit 2; }; done
  sed 's/\x1b\[[0-9;]*m//g' "$@" | awk -v p="$P" '$1 == "===" && $2 == "ran" && $3 == p && NF == 4 { print $4 }' | sort -u ;;
*) usage ;;
esac
