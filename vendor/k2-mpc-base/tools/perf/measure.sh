# The kit's measurements: the #[ignore]d tests whose figures a design note or an evidence note
# cites, one cell per job, in release, on a node. A commands file for tools/job.sh, CELL picks one:
#   k2 compute run --repo <repo> --needs rust@stable --cpus 4 --mem 20G \
#     --env CELL=blame-sizes -- sh tools/job.sh tools/perf/measure.sh
# Each cell prints its command, builds, then runs exactly its test (`ran`: a filter matching no
# test fails the cell). A measurement prints figures; it passes or fails only on its own checks.
#   blame-sizes     tests/blame_cost.rs blame_cost_at_sizes (docs/evidence/v0.9.7-blame.md)
#   blame-check     tests/blame_cost.rs blame_check_cost (docs/evidence/v0.9.7-blame.md)
#   edit-sizes      tests/edit_cost.rs edit_cost_at_sizes (docs/evidence/v0.9.3-edit-path.md;
#                   EDIT_COST_SIZES)
#   commit-cost     tests/commit_cost.rs commit_cost_grouped_against_immediate, with the native engine
#                   (COMMIT_COST_CALLS, COMMIT_COST_ROUNDS)
#   chunked-timing  tests/chunked_timing.rs a_history_only_chunk_against_a_brand_new_one_wall_time
#                   (docs/evidence/chunked-write-timing.md; MPC_TIMING_WRITES, MPC_TIMING_SEED)
#   removal         tests/outside_removal_notes.rs removal_cost_on_a_whole_document_delete
#                   (docs/evidence/v0.9.7.2-outside-removal.md)
#   perf-kit        tests/perf_kit.rs perf_kit_at_sizes (docs/evidence/perf-kit-v0.9.8.md; PERF_SIZES)
#   carry           the lib's revert_carry_per_apply_r1e5 (docs/SESSIONS.md, the revert carry)
#   writers-bytes   tests/person_writers_cost.rs measure_bytes_per_writer
#   writers-latency tests/person_writers_cost.rs measure_join_leave_latency (MPC_PW_LAT_N)
#   zip-shape       tests/version_storage.rs measure_zip_shape (docs/design/version-storage-r2.md,
#                   section 13: the deck-shaped series)
#   vs-dir          tests/version_storage.rs measure_version_dir over the versions in VS_DIR
#                   (docs/design/version-storage-r2.md, sections 14 and 15)
#   vs-samples      tests/version_storage.rs measure_edited_samples over the samples in VS_SAMPLES
#                   (the same sections)
#   floor-mine      tests/tier0_floor.rs floor_and_mine_cost (what BlobVerbCtx::mint_floor and
#                   last_changed_by_caller cost; FLOOR_COST_VERSIONS)
#   open-cost       tests/open_cost.rs an_open_with_one_and_with_a_thousand_docs_open (what an
#                   open's looks for another doc on its file cost, docs/SESSIONS.md, "One file,
#                   one session"; MPC_OPEN_COST_DIR: the files in another folder)
#   first-revert    the lib's what_the_first_revert_after_a_load_costs (a promoted doc's check of its
#                   records, on the largest window)
#   native-NAME     the native engine's, in the lib: switch-lock, blame-check, open-cut, open-parity (its rule,
#                   r95 >= 0.90, is judged here), open-phases, writers, writers-cut, first-cut,
#                   staged, opens-check (each test's doc says what it prints)
# vs-dir and vs-samples run only where their files are: the job that holds them sets the
# folder, and the cell fails without it. They print counts and sizes only, never a path, a
# file's name or its content.
settings CELL EDIT_COST_SIZES COMMIT_COST_CALLS COMMIT_COST_ROUNDS PERF_SIZES FLOOR_COST_VERSIONS MPC_TIMING_WRITES MPC_TIMING_SEED MPC_PW_LAT_N VS_EDITS VS_MIN_FILE
# the person-writer measurements' features: the native engine's leg runs with them (its docs
# are built in memory by relaying a state: the replica side, feature native-replicas)
PW=""
# one CELL: TARGET TEST (TARGET a test binary's name, or --lib)
case ${CELL:?CELL: blame-sizes, blame-check, edit-sizes, commit-cost, chunked-timing, removal, perf-kit, carry, writers-bytes, writers-latency, zip-shape, vs-dir, vs-samples, floor-mine, open-cost, first-revert or native-NAME (the head of this file)} in
  blame-sizes) T="--test blame_cost"; N=blame_cost_at_sizes ;;
  blame-check) T="--test blame_cost"; N=blame_check_cost ;;
  edit-sizes) T="--test edit_cost"; N=edit_cost_at_sizes ;;
  commit-cost) T="--features native --test commit_cost"; N=commit_cost_grouped_against_immediate ;;
  chunked-timing) T="--test chunked_timing"; N=a_history_only_chunk_against_a_brand_new_one_wall_time ;;
  removal) T="--test outside_removal_notes"; N=removal_cost_on_a_whole_document_delete ;;
  perf-kit) T="--test perf_kit"; N=perf_kit_at_sizes ;;
  carry) T="--lib"; N=revert_carry_per_apply_r1e5 ;;
  writers-bytes) T="$PW --test person_writers_cost"; N=measure_bytes_per_writer ;;
  writers-latency) T="$PW --test person_writers_cost"; N=measure_join_leave_latency ;;
  zip-shape) T="--test version_storage"; N=measure_zip_shape ;;
  vs-dir) [ -n "${VS_DIR:-}" ] || { echo "measure: vs-dir needs VS_DIR, the folder of versions"; exit 2; }
          T="--test version_storage"; N=measure_version_dir ;;
  vs-samples) [ -n "${VS_SAMPLES:-}" ] || { echo "measure: vs-samples needs VS_SAMPLES, the folder of samples"; exit 2; }
          T="--test version_storage"; N=measure_edited_samples ;;
  floor-mine) T="--test tier0_floor"; N=floor_and_mine_cost ;;
  open-cost) T="--test open_cost"; N=an_open_with_one_and_with_a_thousand_docs_open ;;
  first-revert) T="--lib"; N=what_the_first_revert_after_a_load_costs ;;
  native-switch-lock) T="--features native --lib"; N=switch_lock_time_sweep ;;
  native-blame-check) T="--features native --lib"; N=native_beta_tests::blame_check_cost ;;
  native-open-cut) T="--features native --lib"; N=native_open_cut_against_uncut ;;
  native-open-parity) T="--features native --lib"; N=native_open_parity_against_yrs ;;
  native-open-phases) T="--features native --lib"; N=native_open_phases ;;
  native-writers) T="--features native --lib"; N=writer_growth_per_session; X="--skip writer_growth_per_session_cut" ;;
  native-writers-cut) T="--features native --lib"; N=writer_growth_per_session_cut ;;
  native-first-cut) T="--features native --lib"; N=first_cut_sizing ;;
  native-staged) T="--features native --lib"; N=staged_generation_sizing ;;
  native-opens-check) T="--features native --lib"; N=the_opens_check_on_many_docs ;;
  *) echo "unknown CELL $CELL" >&2; exit 2 ;;
esac
echo "measure: cargo test --release -p k2-mpc-base $T $N -- --ignored --nocapture --test-threads 1 ${X:-}"
timed build cargo test --release -p k2-mpc-base $T --no-run
timed "$CELL" ran cargo test --release -p k2-mpc-base $T $N -- --ignored --nocapture --test-threads 1 ${X:-}
