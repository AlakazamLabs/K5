# The kit on the native engine beside the kit on Yrs, judged on the native engine's bars
# (tools/perf/src/engines.rs: the doc, the typing, the rows and the bars). A commands file for
# tools/job.sh, on one Linux node with nothing else running on it:
#
#   sh tools/job.sh tools/perf/engines.sh
#
# Builds tools/perf twice, in release with the native engine (the kit's Cargo.lock copied in): the
# plain build, and one with the harness's `nosync` feature, for the doc alone only (opening a
# native doc without a session is a test hook of the kit's). Each runs both engines. Each engine
# grows its own doc of each size from the same changes; then ENGINES_RUNS runs a size, on fresh
# copies, one process per build, the engine that goes first changing every run. The judge prints
# both engines' medians and spreads and fails past a bar. Then the controls: each bar lowered under
# any honest figure, alone, must fail there and change no other bar's line.
#
# Env (all optional):
#   ENGINES_SIZES  characters (default 10000,100000,1000000)
#   ENGINES_RUNS   runs per engine and size (default 5)
#   ENGINES_EDITS  timed keystrokes per run (default 4000)
#   ENGINES_PROF   1: no judging; per size and engine, one run of where a session edit's time goes
#                  (engines-prof, a build of its own with the kit's test hooks)
settings ENGINES_SIZES=10000,100000,1000000 ENGINES_RUNS=5 ENGINES_EDITS=4000 ENGINES_PROF=0
E_SIZES=${ENGINES_SIZES:-10000,100000,1000000}
E_RUNS=${ENGINES_RUNS:-5}
E_EDITS=${ENGINES_EDITS:-4000}
E_OUT=$ROOT/engines-out
E_TSV=$E_OUT/engines.tsv
E_TD=$CARGO_TARGET_DIR/engines
rm -rf "$E_OUT"; mkdir -p "$E_OUT"
# the repo's own cargo flags (tools/perf is nested: given explicitly, as pair.sh does)
export RUSTFLAGS="--cfg k2_mpc_untrusted_wire_ack"
E_M=$ROOT/tools/perf/Cargo.toml
cp "$ROOT/Cargo.lock" "$ROOT/tools/perf/Cargo.lock"
# the kit and the harness compiled in this job, whatever a warm target dir holds
touch "$ROOT/crates/base/src/lib.rs" "$ROOT/tools/perf/src/main.rs"
e_build() { # NAME FEATURES
  CARGO_TARGET_DIR="$E_TD" cargo build --release --features "$2" --manifest-path "$E_M" &&
    cp "$E_TD/release/k2-mpc-perf" "$E_OUT/$1"
}
if [ "${ENGINES_PROF:-0}" = 1 ]; then
  timed build e_build plain native,hooks
else
  timed build_doc e_build doc native,nosync
  touch "$ROOT/crates/base/src/lib.rs" "$ROOT/tools/perf/src/main.rs"
  timed build e_build plain native
fi
rm -f "$ROOT/tools/perf/Cargo.lock"
E_BIN=$E_OUT/plain
e_load() { echo "engines: load $(cut -d' ' -f1-3 /proc/loadavg)"; }
e_runs() {
  for n in $(echo "$E_SIZES" | tr ',' ' '); do
    for e in yrs native; do
      "$E_BIN" engines-grow --engine $e --chars "$n" --out "$E_OUT/$e-$n" || return 1
    done
    if [ "${ENGINES_PROF:-0}" = 1 ]; then
      for e in yrs native; do
        "$E_BIN" engines-prof --engine $e --chars "$n" --edits "$E_EDITS" \
          --fixture "$E_OUT/$e-$n" --work "$E_OUT/work" || return 1
      done
      continue
    fi
    k=1
    while [ "$k" -le "$E_RUNS" ]; do
      if [ $((k % 2)) = 1 ]; then order="yrs native"; else order="native yrs"; fi
      for e in $order; do
        e_load
        set -- --engine $e --chars "$n" --run "$k" --edits "$E_EDITS" \
          --fixture "$E_OUT/$e-$n" --work "$E_OUT/work" --tsv "$E_TSV"
        "$E_OUT/doc" engines-doc "$@" || return 1
        "$E_BIN" engines "$@" || return 1
      done
      k=$((k + 1))
    done
    rm -rf "$E_OUT/yrs-$n" "$E_OUT/native-$n"
  done
  rm -rf "$E_OUT/work"
  e_load
}
e_judge() { # LOWER
  "$E_BIN" engines-judge --tsv "$E_TSV" --sizes "$E_SIZES" --runs "$E_RUNS" --edits "$E_EDITS" --lower "$1"
}
# a lowered bar (its lines' names: a pattern) fails at every size, and no other bar's line changes
e_control() { # LOWER PATTERN LINES-A-SIZE
  e_judge "$1" > "$E_OUT/control"; e_rc=$?
  grep '^ENGINES-BAR' "$E_OUT/control" | grep -E "bar=($2) "
  tail -1 "$E_OUT/control"
  e_want=$(($(echo "$E_SIZES" | tr ',' '\n' | grep -c .) * $3))
  e_red=$(grep -E "^ENGINES-BAR RED bar=($2) " "$E_OUT/control" | grep -c .)
  grep '^ENGINES-BAR' "$E_OUT/control" | grep -vE "bar=($2) " > "$E_OUT/others"
  grep '^ENGINES-BAR' "$E_OUT/judge" | grep -vE "bar=($2) " > "$E_OUT/others-honest"
  if [ "$e_rc" = 1 ] && [ "$e_red" = "$e_want" ] && [ -s "$E_OUT/others" ] && cmp -s "$E_OUT/others" "$E_OUT/others-honest"; then
    echo "engines: control $1: RED at its own bar ($e_red of $e_want), the others unchanged"
  else
    echo "engines: control $1: NOT as it must be (exit $e_rc, red $e_red of $e_want)"; return 1
  fi
}
if [ "$RC" = 0 ]; then
  echo "engines: cpu $(sed -n 's/^model name[^:]*: //p' /proc/cpuinfo | head -1)"
  timed runs e_runs
fi
if [ "$RC" = 0 ] && [ "${ENGINES_PROF:-0}" != 1 ]; then
  e_judged() { e_judge none > "$E_OUT/judge"; e_rc=$?; cat "$E_OUT/judge"; return "$e_rc"; }
  timed judge e_judged
  timed control_mean e_control mean doc_edit_mean 1
  timed control_p95 e_control p95 "doc_edit_p95|edit_p95" 2
  timed control_memory e_control memory live_memory 1
fi
