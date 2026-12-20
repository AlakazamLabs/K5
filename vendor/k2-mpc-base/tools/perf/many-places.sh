# One very large edit, timed and weighed (tools/perf/src/manyplaces.rs: the edits, the ways, what
# is measured and what is checked). A commands file for tools/job.sh, on one Linux node with as
# little else running on it as can be had:
#
#   sh tools/job.sh tools/perf/many-places.sh
#
# Builds tools/perf in release (the kit's Cargo.lock copied in): the plain build, as a host builds
# the kit, for every Yrs row; a native one for the native rows and the Yrs rows beside them; and
# one with the kit's test hooks for `spans` alone, whose times are no measurement. Then one
# process per row. Every row checks the text it leaves, and one that is wrong, refused or past
# MANY_CAP fails the job; the rows after it still run.
#
# Env (all optional):
#   MANY_PARTS   any of: check scan around outcomes limits engine rows native spans rebuild
#                lockparts typistparts typistshared reads
#                (default: all but check, rebuild, lockparts, typistparts, typistshared and reads)
#   MANY_ROUNDS  rounds per row (default 3)
#   MANY_BAR_ROUNDS  rounds of each step kind the bars take the medians of (default 5)
#   MANY_CAP     the most seconds a row may take (default 1800; the 400,000-place bar rows: below)
#   MANY_ROWS    "EDIT:PLACES ..." for the rows; MANY_SPANS "EDIT:PLACES[:WAY] ..." for the spans
#   MANY_NATIVE  "EDIT:PLACES ..." for the native rows (default: see below)
settings MANY_PARTS="outcomes limits engine rows native spans" MANY_ROUNDS=3 MANY_BAR_ROUNDS=5 MANY_CAP=1800 MANY_ROWS MANY_SPANS MANY_NATIVE
M_PARTS=${MANY_PARTS:-outcomes limits engine rows native spans}
M_ROWS=${MANY_ROWS:-a:70000 a-words:70000 word:40000 word:400000 comma:40000 comma:400000}
M_SPANS=${MANY_SPANS:-a:70000 word:40000 word:400000 comma:400000}
M_ROUNDS=${MANY_ROUNDS:-3}
M_BAR_ROUNDS=${MANY_BAR_ROUNDS:-5}
M_CAP=${MANY_CAP:-1800}
# the 400,000-place bar rows: 2 step kinds x (MANY_BAR_ROUNDS + 1 warm-up) runs, each ~150-170 s
# measured (the 5-round rows, 10 runs, took 1466-1698 s); at 200 s a run: 2 x (5 + 1) x 200 = 2400 s by
# default. Every other row keeps MANY_CAP, so a hang elsewhere is caught as fast as before
M_BAR_CAP=$((2 * (M_BAR_ROUNDS + 1) * 200))
M_NATIVE=${MANY_NATIVE:-a:60000 word:20000}
M_OUT=$ROOT/many-out
rm -rf "$M_OUT"; mkdir -p "$M_OUT"
export RUSTFLAGS="--cfg k2_mpc_untrusted_wire_ack"
M_M=$ROOT/tools/perf/Cargo.toml
cp "$ROOT/Cargo.lock" "$ROOT/tools/perf/Cargo.lock"
m_on() { case " $M_PARTS " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
m_build() { # NAME FEATURES
  # the kit and the harness compiled in this job, whatever a warm target dir holds
  touch "$ROOT/crates/base/src/lib.rs" "$ROOT/tools/perf/src/main.rs"
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR/many" cargo build --release --features "$2" --manifest-path "$M_M" &&
    cp "$CARGO_TARGET_DIR/many/release/k2-mpc-perf" "$M_OUT/$1"
}
if m_on check; then
  timed fmt rustfmt --check --edition 2021 --config skip_children=true "$ROOT/tools/perf/src/manyplaces.rs"
  timed clippy env CARGO_TARGET_DIR="$CARGO_TARGET_DIR/many" cargo clippy --release --features native --manifest-path "$M_M"
fi
M_CHECK=$RC; RC=0 # a format or lint finding fails the job at its end, not the rows
timed build m_build plain ""
if m_on native || m_on limits; then timed build_native m_build native native; fi
if m_on spans || m_on lockparts || m_on typistparts || m_on reads; then timed build_spans m_build spans hooks; fi
rm -f "$ROOT/tools/perf/Cargo.lock"
M_N=0; M_BAD=0
m_run() { # BUILD COMMAND ARGS...
  m_b=$1; shift
  echo "many: load $(cut -d' ' -f1-3 /proc/loadavg) at $(date -u +%H:%M:%S), cap ${M_RUN_CAP:-$M_CAP} s"
  timeout "${M_RUN_CAP:-$M_CAP}" "$M_OUT/$m_b" "$@" --work "$M_OUT/work"
  m_rc=$?
  M_N=$((M_N + 1)); [ "$m_rc" = 0 ] || M_BAD=$((M_BAD + 1))
  rm -rf "$M_OUT/work"
  return $m_rc
}
if [ "$RC" = 0 ]; then
  echo "many: cpu $(sed -n 's/^model name[^:]*: //p' /proc/cpuinfo | head -1), $(nproc) threads, $(sed -n 's/^MemTotal: *//p' /proc/meminfo)"
  echo "many: disk $(df -T "$M_OUT" | tail -1 | awk '{ print $2 }')"
  # what each edit comes to at the kit's defaults, then the sizes at which that changes
  # how the time grows and where undo is lost, at the kit's defaults: a text of 100 KB, one of 3.6 MB
  if m_on scan; then
    for u in 11200 400000; do
      for e in word comma; do
        timed "scan $e hunks $u" m_run plain manyplaces-scan --edit $e --way hunks --units $u --at 1,250,500,1000,2000,4000,8000,11200,16000 --over 200,1000
        timed "undo-limit $e hunks $u" m_run plain manyplaces-limits --find undo --edit $e --way hunks --units $u --most 16000
      done
      timed "scan word replace $u" m_run plain manyplaces-scan --edit word --way replace --units $u --at 1,250,500,1000,2000,3000,4000,6000,8000,10000,11200,16000,40000
    done
    # one hunk, sized in bytes
    for e in put-in take-out rewrite; do
      timed "undo-limit $e hunks" m_run plain manyplaces-limits --find undo --edit $e --way hunks --most 4194304
      timed "undo-limit $e replace" m_run plain manyplaces-limits --find undo --edit $e --way replace --most 4194304
    done
  fi
  # what is felt around an edit of a few places and of many, in a text of 100 KB and of 3.6 MB
  if m_on around; then
    for u in 11200 400000; do for n in 1 40 1000 10000; do
      timed "around word:$n $u" m_run plain manyplaces-around --edit word --places "$n" --units "$u" --way hunks
    done; done
  fi
  if m_on outcomes; then
    for e in a:70000 a-words:70000 word:40000 word:400000 comma:40000 comma:400000; do
      for w in hunks replace writebase; do
        timed "outcome $e $w" m_run plain manyplaces-limits --find outcomes --edit "${e%:*}" --places "${e#*:}" --way "$w"
      done
    done
    # the same 400,000 places, two characters longer each: over the pack's size limit
    for w in hunks replace; do
      timed "outcome too-long $w" m_run plain manyplaces-limits --find outcomes --edit word --places 400000 --grow 1 --way "$w"
    done
  fi
  if m_on limits; then
    for e in word comma a a-words; do
      timed "undo-limit $e hunks" m_run plain manyplaces-limits --find undo --edit "$e" --way hunks --most 100000
    done
    timed "undo-limit word replace" m_run plain manyplaces-limits --find undo --edit word --way replace
    for e in word comma a; do
      timed "native-limit $e hunks" m_run native manyplaces-limits --find refused --engine native --edit "$e" --way hunks --most 80000
    done
  fi
  if m_on engine; then
    for e in $M_ROWS; do
      timed "row $e engine" m_run plain manyplaces --edit "${e%:*}" --places "${e#*:}" --way engine --undo 1 --rounds "$M_ROUNDS"
    done
    # the share of the engine's own spot checks of its position index (one lookup in 1,000)
    timed "row word:400000 engine, no index checks" m_run plain manyplaces --edit word --places 400000 --way engine --undo 1 --poscheck 0 --rounds "$M_ROUNDS"
  fi
  if m_on rows; then
    for e in $M_ROWS; do
      for w in hunks replace writebase; do
        timed "row $e $w" m_run plain manyplaces --edit "${e%:*}" --places "${e#*:}" --way "$w" --undo 1 --rounds "$M_ROUNDS"
      done
    done
  fi
  if m_on native; then
    for e in $M_NATIVE; do
      for g in yrs native; do
        timed "row $e hunks $g" m_run native manyplaces --engine "$g" --edit "${e%:*}" --places "${e#*:}" --way hunks --undo 1 --rounds "$M_ROUNDS"
      done
    done
  fi
  # what undoing a step that let its regions go costs after 10,000 later changes, in a text of
  # 3.6 MB, beside the same undo of the step held (undo spec U6, v1.19)
  if m_on rebuild; then
    timed "rebuild word 400000" m_run plain manyplaces-rebuild --places 1,1000,40000,400000 --later 10000 --units 400000
    # an undo of several large steps as one request: its runs held while they hold (undo spec v1.20,
    # one owner by the cache), its redo, and the held bytes back once the run ends
    timed "multi word 400000, 4 steps (medians)" m_run plain manyplaces-multi --places 400000 --steps 4 --units 400000 --rounds "$M_BAR_ROUNDS"
    # and someone typing in the doc while the undo runs (a character every 3 ms), the bars: at
    # 40,000 places their longest wait under a second; at any size the undo's time under the
    # lock at most the step's own edit's plus 20 % (each run fails when a bar is not met)
    # (medians of MANY_BAR_ROUNDS rounds, default 5: one draw of the store's commit swings tenfold;
    # after a warm-up round of each step kind the bars never read: a machine's first round can read high)
    timed "rebuild word 40000, a typist (bars)" m_run plain manyplaces-rebuild --places 40000 --later 10000 --units 400000 --typist 1 --rounds "$M_BAR_ROUNDS" --warmup 1 --wait-bar-ms 1000
    M_RUN_CAP=$M_BAR_CAP
    timed "rebuild word 400000, a typist (bar)" m_run plain manyplaces-rebuild --places 400000 --later 10000 --units 400000 --typist 1 --rounds "$M_BAR_ROUNDS" --warmup 1
    M_RUN_CAP=
    # and the same undo finding a conflict (it plans and applies nothing): its peak without the change
    timed "rebuild word 400000, a conflict" m_run plain manyplaces-rebuild --places 400000 --later 10000 --units 400000 --conflict 1
  fi
  # where an undo's time under the lock goes, path by path, beside the step's own edit (no typist:
  # its keystrokes would count in the undo's); no bar, a diagnosis
  if m_on lockparts; then
    timed "rebuild word 40000/400000, parts" m_run plain manyplaces-rebuild --places 40000,400000 --later 10000 --units 400000 --parts 1
    # and the same with the kit's test hooks: its profile scopes, part by part (MANY-SPAN; the hooks
    # slow it, so the parts are compared with each other, not timed)
    timed "rebuild word 40000/400000, spans" m_run spans manyplaces-rebuild --places 40000,400000 --later 10000 --units 400000 --parts 1
  fi
  # with a typist: the undo thread's own scopes (each thread keeps its own; the typist's keystrokes
  # and the copies they make stay out), its locked passes beside what landed meanwhile; no bar
  if m_on typistparts; then
    timed "rebuild word 40000/400000, a typist, spans" m_run spans manyplaces-rebuild --places 40000,400000 --later 10000 --units 400000 --typist 1 --parts 1
  fi
  # the typist bars with everybody sharing the doc's one writer (a writers cap of 1): the typist's
  # keystrokes move the writer the undo plans with, and must be carried as anybody's are; the same
  # bars, each round's plans made again and made on the lock in its MANY-REBUILD-LOCK line
  if m_on typistshared; then
    timed "rebuild word 40000, a typist sharing (bars)" m_run plain manyplaces-rebuild --places 40000 --later 10000 --units 400000 --typist 1 --writers-max 1 --rounds "$M_BAR_ROUNDS" --warmup 1 --wait-bar-ms 1000
    M_RUN_CAP=$M_BAR_CAP
    timed "rebuild word 400000, a typist sharing (bar)" m_run plain manyplaces-rebuild --places 400000 --later 10000 --units 400000 --typist 1 --writers-max 1 --rounds "$M_BAR_ROUNDS" --warmup 1
    M_RUN_CAP=
  fi
  # the reads of an undo's restored runs (blame from a fresh session, then warm), packed and a row
  # each as before packing: the hooks build, the same binary both ways, alternating, twice
  if m_on reads; then
    for r in 1 2; do
      timed "reads, a row each ($r)" m_run spans manyplaces-rebuild --places 1000,400000 --later 0 --units 400000 --reads 1 --unpacked 1
      timed "reads, packed ($r)" m_run spans manyplaces-rebuild --places 1000,400000 --later 0 --units 400000 --reads 1
    done
  fi
  if m_on spans; then
    for e in $M_SPANS; do
      s_w=hunks; case $e in *:*:*) s_w=${e##*:}; e=${e%:*} ;; esac
      timed "spans $e $s_w" m_run spans manyplaces --edit "${e%:*}" --places "${e#*:}" --way "$s_w" --undo 1 --rounds 1
    done
  fi
  echo "many: load $(cut -d' ' -f1-3 /proc/loadavg) at $(date -u +%H:%M:%S), cap ${M_RUN_CAP:-$M_CAP} s"
  echo "=== RESULT many-places: $M_N rows ran, $M_BAD failed"
fi
[ "$M_CHECK" = 0 ] || RC=$M_CHECK
