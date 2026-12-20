# The workspace's tests, in parts (PART picks one), each a job of a few minutes. A part runs
# in a checkout of the repo shipped by the runner (tools/README.md, "Test jobs"):
#   k2 compute run <node> --repo <repo> [--sha REV] --needs rust@stable,cargo-nextest \
#     --cpus 4 --mem 8G --env PART=base-a1 -- sh tools/job.sh tools/tests/full.sh
# (the fallback, tools/test-bundle.sh, ships only what tools/tests/full-paths.sh lists for the
# part). Debug builds, as CI runs them (with the workspace's dev profile: tools/README.md,
# "Build settings"). fmt and clippy run as the `lint` part (a --repo job; the licence check
# stays in scripts/check.sh).
#   base-a1      the kit: unit tests and doctests
#   base-a2      the kit: every other integration test but tier 0's, base-c's, base-d's and errors' (client_vectors among them)
#   evidence     the evidence tools' self-test and check (tools/evidence/, mpc-tools evidence; the
#                check not in a public cut, which has no run records),
#                tools/check-private.sh (with its self-test), tools/check-windows-names.sh (with its self-test), the tag line check's self-test, the
#                engine-features check (cargo tree, no build; not in a public cut) on what the
#                part ships, tools/check-targets.sh (every test target, test-only feature and
#                #[ignore] accounted for in tools/targets.txt, each part named there checked to
#                run it; text only) with its self-test, and tools/oss-check.sh with its
#                self-test (both licence files, "MIT OR Apache-2.0" on our crates and
#                package.json files), the job harness's self-test (tools/test-job.sh: a job that
#                checked nothing fails), tools/test-each-target.sh and tools/test-add-up.sh (a target with no
#                test run, and a gate with a part missing, are red), tools/not-run.sh (every test left out, named; a test that returns
#                early refused) with its self-test, and the self-test of the pack template's carrier-row
#                check (scripts/pack-checks/carrier-row.sh)
#   base-c       the kit: soak (CI variant), edit_paths, edit_cost, history, presence, sessions, roster, app_view, overflow
#   base-d       the kit: disk, if_version, blame, blame_incremental (blame_cost is ignored: a
#                measurement), and position_index with its planted engine bugs (v0.9.7)
#   errors       the kit: error_ids (the registry snapshot, explain goldens, ERRORS.md, the walk), tools_session, pack_verbs, and the mpc example
#   base-b       the kit: tier 0's integration tests (tier0, tier0_large, tier0_verbs, tier0_outside, tier0_base, tier0_batch, tier0_floor, tier0_revert, tier0_holds_write, promote, demote), the parity harnesses (parity, parity_blob, parity_grid) and erasure
#   measures     the measurements (#[ignore]d: blame_cost, commit_cost, edit_cost, grid_cost, perf_kit,
#                person_writers_cost, version_storage), each once at a small size: ran, figures not
#                judged; and the harness's programs built (tools/perf with each feature,
#                tools/timers-check, which runs)
#   spec-undo    the undo spec suite, its mutant tests included
#   wire-guard   the untrusted-wire build guard (tools/tests/wire-guard.sh), and the native
#                engine's absence without its feature
#   native       the kit with the native engine (feature `native`): its unit tests and
#                clippy -D warnings with the feature on (on the kit's own tree, the conformance
#                part runs its column)
#   lint         fmt --check and clippy -D warnings of the kit's crates (scripts/check.sh's),
#                and of the tools binary (tools/mpc-tools, its own workspace)
#   tools        the tools binary's tests (tools/mpc-tools): its unit tests, and each port's
#                pin table against the old tool's outputs (tools/README.md, "mpc-tools")
#   plants       each test-only plant alone over the suite whose rows must catch it, after a
#                control of that suite with no plant (tools/tests/plants.sh): CAUGHT only when
#                exactly the named rows fail, each at its own assertion; a gate runs it as its
#                shards, PART=plants:1 and plants:2, a job each (tools/gate-parts.txt)
#   native-tests every integration test of the kit (base-a2's) with the native engine
#                (feature `native`), so the native legs in them run, and the native part's lib
#                suite and clippy
# Tests run under cargo-nextest (`--needs cargo-nextest`; its settings in .config/nextest.toml:
# no retries, every failure reported). Without it a step that runs tests fails: cargo test takes
# other filters. NEXTEST=0 asks for cargo test. nextest runs no doctests, so base-a1 runs them
# with cargo test. The build step is `cargo test --no-run` either way (nextest builds the same
# artifacts). Under either a step that ran no test fails, and each step notes the targets it ran a
# test of in RAN (tools/each-target.sh): a part's last step, each_target, fails for a target that
# tools/targets.txt says the part runs and that ran none.
settings PART NEXTEST=1
RAN=$(mktemp)
each() { sh tools/each-target.sh run "$RAN" "$@"; }
if [ "${NEXTEST:-1}" = 0 ]; then
  echo "tests: cargo test (NEXTEST=0)"
  tests() { each cargo test "$@"; }
elif cargo nextest --version >/dev/null 2>&1; then
  echo "tests: $(cargo nextest --version | head -1)"
  tests() { each cargo nextest run --no-tests=fail "$@"; }
else
  echo "tests: no cargo-nextest here: a step that needs it fails"
  tests() { echo "tests: cargo-nextest is missing (--needs cargo-nextest; NEXTEST=0 asks for cargo test): not run: $*"; return 1; }
fi
# the grouped-commit kill row (crates/base/src/session/grouped_commit_tests.rs): 50 kills at
# seeded points in a gate (the row's own default is 10)
export K2MB_GROUPED_KILLS=${K2MB_GROUPED_KILLS:-50}
# PART=plants:K: shard K of the plants part, which runs as N jobs (N: the rows plants:1 ...
# plants:N of tools/gate-parts.txt; tools/tests/plants.sh picks the shard's plants). The arm is
# plants's; the part's name on its begin and end lines stays plants:K (tools/job.sh), and its
# last step prints the targets it ran for tools/add-up.sh, which judges them with the other
# shards' (one shard alone runs only some of the part's targets). An `if`, not a `case` on PART:
# the readers of this file's parts (tools/add-up.sh, mpc-tools targets) take the first such case.
PL_SHARD=""; PL_PART=""
if [ "${PART:-}" != "${PART:+${PART#plants:}}" ]; then
  PL_PART=$PART; PL_K=${PART#plants:}
  PL_N=$(awk -F'|' '!/^[ \t]*(#|$)/ && $2 ~ /^plants:[0-9]+$/ { print $2 }' tools/gate-parts.txt | sort -u | wc -l | tr -d ' ')
  case $PL_K in ''|*[!0-9]*) PL_N=0 ;; esac
  { [ "$PL_N" -ge 1 ] && [ "$PL_K" -ge 1 ] && [ "$PL_K" -le "$PL_N" ]; } || { echo "unknown PART $PART: tools/gate-parts.txt has the shards plants:1 to plants:$PL_N" >&2; exit 2; }
  PL_SHARD=$PL_K/$PL_N; PART=plants
fi
case ${PART:?PART: base-a1, base-a2, base-b, base-c, base-d, errors, measures, spec-undo, wire-guard, native, native-tests, plants or a shard of it plants:K, lint, tools or evidence} in
  base-a1) timed build cargo test -p k2-mpc-base --lib --no-run
          timed base_a1 tests -p k2-mpc-base --lib
          timed doctests each cargo test -p k2-mpc-base --doc ;;
  # every integration test the part shipped (full-paths.sh base-a2 picks them); the kit
  # travels without its unit-test modules, so never --lib here
  base-a2) A2=$(for f in crates/base/tests/*.rs; do printf ' --test %s' "$(basename "$f" .rs)"; done)
          timed build cargo test -p k2-mpc-base $A2 --no-run
          timed base_a2 tests -p k2-mpc-base $A2 ;;
  evidence) timed evidence_selftest sh tools/evidence/test.sh
          timed private_selftest sh tools/test-check-private.sh
          timed private sh tools/check-private.sh .
          timed windows_names_selftest sh tools/test-windows-names.sh
          timed windows_names sh tools/check-windows-names.sh .
          # the public cut's tag line check (tools/check-tag-line.sh), self-test: plants in a temporary repo
          timed tag_line_selftest sh tools/test-check-tag-line.sh
          # every test target, test-only feature and #[ignore] accounted for (tools/targets.txt)
          timed targets sh tools/check-targets.sh .
          timed targets_selftest sh tools/test-check-targets.sh
          # every test a plain run leaves out, by name with its reason, and none that returns early
          timed not_run_selftest sh tools/test-not-run.sh
          timed not_run sh tools/not-run.sh
          timed job_selftest sh tools/test-job.sh
          # each target of a part judged on its own (tools/each-target.sh), and a gate's jobs added up
          # (tools/add-up.sh over tools/gate-parts.txt): their self-tests
          timed each_target_selftest sh tools/test-each-target.sh
          timed add_up_selftest sh tools/test-add-up.sh
          # every test there is against what ran (tools/every-test.sh): its self-test
          timed every_test_selftest sh tools/test-every-test.sh
          timed oss_selftest sh tools/test-oss-check.sh
          timed oss sh tools/oss-check.sh .
          # the pack template's carrier-row check (scripts/pack-checks/carrier-row.sh), self-test
          timed carrier_row_selftest sh tools/test-carrier-row.sh
          ;;
  base-b) timed build cargo test -p k2-mpc-base --test tier0 --test tier0_large --test tier0_verbs --test tier0_outside --test tier0_base --test tier0_batch --test tier0_floor --test tier0_revert --test tier0_holds_write --test promote --test demote --test parity --test parity_blob --test parity_grid --test erasure --test live_edit --no-run
          timed base_b tests -p k2-mpc-base --test tier0 --test tier0_large --test tier0_verbs --test tier0_outside --test tier0_base --test tier0_batch --test tier0_floor --test tier0_revert --test tier0_holds_write --test promote --test demote --test parity --test parity_blob --test parity_grid --test erasure --test live_edit ;;
  base-c) timed build cargo test -p k2-mpc-base --test soak --test edit_paths --test edit_cost --test history --test presence --test sessions --test roster --test app_view --test overflow --no-run
          timed base_c tests -p k2-mpc-base --test soak --test edit_paths --test edit_cost --test history --test presence --test sessions --test roster --test app_view --test overflow ;;
  base-d) timed build cargo test -p k2-mpc-base --test disk --test if_version --test blame --test blame_incremental --test blame_cost --no-run
          timed base_d tests -p k2-mpc-base --test disk --test if_version --test blame --test blame_incremental --test blame_cost
          timed position_index tests -p k2-mpc-base --features planted-position-bugs --test position_index ;;
  errors) timed build cargo test -p k2-mpc-base --test error_ids --test tools_session --test pack_verbs --no-run
          timed errors tests -p k2-mpc-base --test error_ids --test tools_session --test pack_verbs
          timed example cargo build -p k2-mpc-base --example mpc ;;
  # the measurements, each once at a small size (full size, in release: tools/perf/measure.sh and
  # tools/tests/grid.sh), with the native engine's arms: they build and run and pass their own
  # checks, so none rots; no figure is judged. Left out: measure_version_dir and
  # measure_edited_samples read folders of real files that a gate doesn't hold.
  # Then the harness's own programs (tools/perf with each of its features, tools/timers-check, each
  # a workspace of its own) at the kit's lock: built, and the timers check run.
  measures) export BLAME_COST_SIZES=300 EDIT_COST_SIZES=300 COMMIT_COST_CALLS=100 COMMIT_COST_ROUNDS=1 GRID_COST_ROWS=200
          export PERF_SIZES=300 PERF_ROUNDS=20 PERF_WINDOW=100 MPC_PW_LAT_N=50 VS_EDITS=2 MPC_TIMING_WRITES=20 FLOOR_COST_VERSIONS=20 MEASURE_SMALL=1
          settings BLAME_COST_SIZES EDIT_COST_SIZES COMMIT_COST_CALLS COMMIT_COST_ROUNDS GRID_COST_ROWS PERF_SIZES PERF_ROUNDS PERF_WINDOW MPC_PW_LAT_N VS_EDITS MPC_TIMING_WRITES FLOOR_COST_VERSIONS MEASURE_SMALL
          timed measures tests -p k2-mpc-base --features native --test blame_cost --test commit_cost --test edit_cost --test grid_cost --test perf_kit --test person_writers_cost --test version_storage --test chunked_timing --test tier0_floor --test open_cost --run-ignored only -E 'not test(measure_version_dir) and not test(measure_edited_samples)'
          # the native engine's, in the lib; and the kit lib's (a move's, the shared writer's and a version's authors')
          timed measures_native passed "switch_lock_time_sweep blame_check_cost native_open_cut_against_uncut native_open_parity_against_yrs native_open_phases
            writer_growth_per_session writer_growth_per_session_cut first_cut_sizing staged_generation_sizing the_opens_check_on_many_docs what_the_first_revert_after_a_load_costs
            move_timing move_timing_with_files turns_cost blame_cost_of_fifty_people_under_one_writer what_a_thousand_people_under_one_writer_cost
            what_the_authors_of_a_version_cost" \
            tests -p k2-mpc-base --features native --lib --run-ignored only -E 'test(/(switch_lock_time_sweep|blame_check_cost|native_open_(cut_against_uncut|parity_against_yrs|phases)|writer_growth_per_session(_cut)?|first_cut_sizing|staged_generation_sizing|the_opens_check_on_many_docs|what_the_first_revert_after_a_load_costs|move_timing(_with_files)?|turns_cost|blame_cost_of_fifty_people_under_one_writer|what_a_thousand_people_under_one_writer_cost|what_the_authors_of_a_version_cost)$/)'
          echo "=== measures: ran once at a small size, figures not judged"
          # the harness at the kit's lock, held to it (tools/tests/harness-lock.sh), then --locked
          . tools/tests/harness-lock.sh
          timed perf_lock harness_lock tools/perf k2-mpc-perf 0.0.0
          cp Cargo.lock tools/timers-check/Cargo.lock
          timed perf_plain cargo check --locked --manifest-path tools/perf/Cargo.toml
          timed perf_nosync cargo check --locked --manifest-path tools/perf/Cargo.toml --features nosync
          timed perf_hooks cargo check --locked --manifest-path tools/perf/Cargo.toml --features hooks
          timed perf_kit_timers cargo check --locked --manifest-path tools/perf/Cargo.toml --features kit-timers
          timed perf_native cargo check --locked --manifest-path tools/perf/Cargo.toml --features native
          # the harness's own rows, by name: every command refuses a flag it doesn't read, and every flag
          # its code reads is in its table; then every perf script's command line taken by the harness's
          # flag check, and a misspelt flag and another command's refused, named (tools/perf/flag-check.sh)
          timed perf_rows passed "every_command_refuses_a_flag_it_doesnt_read every_flag_the_code_reads_is_in_the_table the_bars_read_the_measured_rounds_alone" tests --locked --manifest-path tools/perf/Cargo.toml
          timed perf_build cargo build --locked --manifest-path tools/perf/Cargo.toml
          timed perf_flags sh tools/perf/flag-check.sh "$CARGO_TARGET_DIR/debug/k2-mpc-perf"
          timed timers_build cargo build --manifest-path tools/timers-check/Cargo.toml
          timed timers_check cargo run --manifest-path tools/timers-check/Cargo.toml
          rm -f tools/perf/Cargo.lock tools/timers-check/Cargo.lock ;;
  # the mutant tests, each required by name (tools/job.sh `passed`): every mutant fails its
  # rule, the oracle passes at each mutant's bound, and the harness's own checks
  spec-undo) timed build cargo test -p k2-mpc-spec-undo --no-run
          timed spec_undo tests -p k2-mpc-spec-undo
          # the skipped set is exactly the five #[ignore]d large trace runs and the three trace
          # replays run by name (tools/README.md, "One trace, by name"), by name
          timed spec_undo_ignored ignored_exactly "trace_equivalence_large d1_traces_large group_trace_equivalence_large
            group_traces_in_latin_letters_large
            end_break_trace_class_large replay_one grid_trace_one purge_leaves_nothing_of_the_text" cargo test -p k2-mpc-spec-undo --tests -- --list --ignored
          M="the_oracle_passes_at_the_tiny_bound the_oracle_passes_at_the_restart_bound the_oracle_passes_at_the_provenance_bound
            the_oracle_passes_at_the_no_o4a_bound the_oracle_passes_at_the_revert_bound the_oracle_passes_at_the_restorations_bound
            no_taint_fails_u9 partial_hides_taint_fails_u15 redo_retries_skipped_fails_u17
            o5_every_window_end_fails_o5 o5_region_base_fails_o5 skip_u19_fails_u19 rediff_fails_own_only restart_single_taint_fails_rt
            provenance_ignored_fails_i1 no_o4a_fails_i1 refused_revert_applies_fails_u13 redo_rewrites_window_fails_own_only_through_redo
            revert_rewrites_window_fails_own_only_through_revert i1_per_request_fails_i1_at_an_intermediate_step
            o5_every_window_end_fails_o5doc o5_region_base_fails_o5doc redo_retries_skipped_fails_u17doc
            every_mutant_has_its_test no_o4a_fails_i1_in_mid_text
            an_oracle_panic_ends_every_enumerator_mode_as_a_violation d1_mutants_are_caught_by_the_traces"
          if [ "${NEXTEST:-1}" = 0 ]; then timed mutants passed "$M" tests -p k2-mpc-spec-undo --features mutants --test mutants
          else timed mutants passed "$M" each cargo nextest run --profile mutants --no-tests=fail -p k2-mpc-spec-undo --features mutants --test mutants; fi
          # the three mutants of the authored ranges, which live beside the classes they must fail
          timed mutants_authored passed each_d1_mutant_fails_its_class tests -p k2-mpc-spec-undo --features mutants --test d1_authored_ranges ;;
  wire-guard) . tools/tests/wire-guard.sh
    ;;
  native) timed build cargo test -p k2-mpc-base --features native --lib --no-run
          timed native tests -p k2-mpc-base --features native --lib
          timed clippy_native lint cargo clippy -p k2-mpc-base --features native --all-targets -- -D warnings ;;
  # base-a2's integration tests with the native engine: the native legs in them run
  native-tests) A2=$(for f in crates/base/tests/*.rs; do printf ' --test %s' "$(basename "$f" .rs)"; done)
          timed build cargo test -p k2-mpc-base --features native $A2 --no-run
          timed native_tests tests -p k2-mpc-base --features native $A2
          # the kit's lib with the native engine (the native part's), so the kit gate runs it too
          timed build_native_lib cargo test -p k2-mpc-base --features native --lib --no-run
          timed native_lib tests -p k2-mpc-base --features native --lib
          timed clippy_native lint cargo clippy -p k2-mpc-base --features native --all-targets -- -D warnings
          ;;
  # each plant alone, after a control of its suite (tools/tests/plants.sh): ROWS are the rows
  # the plant must fail, AT and MSG where and how each fails (its own assertion)
  plants) . tools/tests/plants.sh
          # the harness's own cases first (canned logs, no build): a wrong verdict fails the part
          timed plants_selftest plants_selftest
          # planted-device-bugs: every connection of a person shows the most active one's caret
          # ("first connection only"), so the rows of tests/roster.rs that read each device's
          # caret fail (a consumer ignoring `client` reads the person's caret, which the plant
          # leaves as it is)
          timed control_roster control roster -- tests -p k2-mpc-base --test roster
          timed plant_device_first_connection plant device-first-connection \
            'k2-mpc-base::roster/two_connections_of_one_pid_each_get_their_own_device_caret
             k2-mpc-base::roster/a_caret_move_on_connection_2_emits_its_client' \
            crates/base/tests/roster.rs '' -- tests -p k2-mpc-base --features planted-device-bugs --test roster
          # the two line counts on a grid (docs/POSITIONS.md), MPC_LINE_MUTANT (the differential
          # feature's LineMutant), each plant over the suites whose arms take it (any other value
          # stops a suite): tests/grid_lines.rs, tests/resync_failure.rs, tests/refused_read.rs
          timed control_lines control lines -- tests -p k2-mpc-base --test grid_lines --test resync_failure --test refused_read
          # LN counts on the line map on a file holding a lone CR: the LN refusals, and the rows
          # whose refused LN edit or read is their premise
          timed plant_ln_keeps_line_map plant ln-keeps-line-map \
            "k2-mpc-base::grid_lines/a_refused_edit_leaves_its_owners_claim | crates/base/tests/grid_lines.rs | not refused
             k2-mpc-base::grid_lines/a_refused_edit_leaves_nothing_for_the_next_change | crates/base/tests/grid_lines.rs | not refused
             k2-mpc-base::grid_lines/a_refused_ln_read_is_no_activity | crates/base/tests/grid_lines.rs | the LN read is refused
             k2-mpc-base::grid_lines/a_refused_ln_read_keeps_who_changed_the_doc | crates/base/tests/grid_lines.rs | the LN read is refused
             k2-mpc-base::grid_lines/a_refused_read_after_a_reload_moves_nothing | crates/base/tests/grid_lines.rs | the read is refused
             k2-mpc-base::grid_lines/ln_follows_the_doc_as_it_changes | crates/base/tests/grid_lines.rs | not refused, it ran
             k2-mpc-base::grid_lines/ln_refuses_on_a_grid_holding_a_lone_cr | crates/base/tests/grid_lines.rs | not refused, it ran
             k2-mpc-base::grid_lines/ln_under_base_asks_the_base_version | crates/base/tests/grid_lines.rs | not refused, it ran
             k2-mpc-base::grid_lines/ln_under_base_asks_the_file_at_that_version | crates/base/tests/grid_lines.rs | LN at an all-CR base" \
            crates/base/tests/grid_lines.rs '' MPC_LINE_MUTANT=ln-keeps-line-map -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # --ids counts \n lines where the rows sit on rendered ones
          timed plant_ids_count_nl_lines plant ids-count-nl-lines \
            "k2-mpc-base::grid_lines/ids_name_every_row_a_line_holds | crates/base/tests/grid_lines.rs | left == right
             k2-mpc-base::grid_lines/ids_name_the_row_of_each_printed_line | crates/base/tests/grid_lines.rs | left == right" \
            crates/base/tests/grid_lines.rs '' MPC_LINE_MUTANT=ids-count-nl-lines -- tests -p k2-mpc-base --test grid_lines
          # the lines a read touched counted as \n lines: --for-edit, views, notes, claim --lines
          timed plant_touched_count_nl_lines plant touched-count-nl-lines \
            "k2-mpc-base::grid_lines/a_view_shows_the_rows_on_the_lines_it_printed | crates/base/tests/grid_lines.rs | rendered line
             k2-mpc-base::grid_lines/claim_lines_claims_the_line_cat_n_printed | crates/base/tests/grid_lines.rs | left == right
             k2-mpc-base::grid_lines/for_edit_claims_the_rows_on_the_lines_it_read | crates/base/tests/grid_lines.rs | --for-edit on
             k2-mpc-base::grid_lines/heads_up_notes_are_about_the_rows_on_the_lines_read | crates/base/tests/grid_lines.rs | r3 is claimed" \
            crates/base/tests/grid_lines.rs '' MPC_LINE_MUTANT=touched-count-nl-lines -- tests -p k2-mpc-base --test grid_lines
          # a refused read counted as a read (activity, who changed the doc since): two files
          timed plant_refused_read_is_a_read plant refused-read-is-a-read \
            "k2-mpc-base::grid_lines/a_refused_ln_read_is_no_activity | crates/base/tests/grid_lines.rs | left == right
             k2-mpc-base::grid_lines/a_refused_ln_read_keeps_who_changed_the_doc | crates/base/tests/grid_lines.rs | who changed it since the last real read
             k2-mpc-base::grid_lines/a_refused_read_after_a_reload_moves_nothing | crates/base/tests/grid_lines.rs | no activity
             k2-mpc-base::refused_read/a_refused_read_is_no_activity | crates/base/tests/refused_read.rs | a refused read logged activity
             k2-mpc-base::refused_read/a_refused_read_keeps_who_changed_the_doc | crates/base/tests/refused_read.rs | lost who changed the doc" \
            crates/base/tests/grid_lines.rs '' MPC_LINE_MUTANT=refused-read-is-a-read -- tests -p k2-mpc-base --test grid_lines --test refused_read
          # LN with its line counts unknown goes on: an edit by LN whose own render fails must
          # offer no line number and refuse (MPC-E177), each row at its "LN refuses"
          timed plant_ln_goes_on_unrendered plant ln-goes-on-unrendered \
            'k2-mpc-base::resync_failure/an_ln_edit_refuses_when_the_file_cannot_be_rendered
             k2-mpc-base::resync_failure/row_list_and_a_read_by_ln_when_the_file_cannot_be_rendered' \
            crates/base/tests/resync_failure.rs 'LN refuses' MPC_LINE_MUTANT=ln-goes-on-unrendered -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # claim --lines goes on with the line counts unknown
          timed plant_claim_lines_go_on_unrendered plant claim-lines-go-on-unrendered \
            'k2-mpc-base::resync_failure/a_claim_by_line_refuses_when_the_file_cannot_be_rendered' \
            crates/base/tests/resync_failure.rs 'a claim by line refuses' MPC_LINE_MUTANT=claim-lines-go-on-unrendered -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # a conflict report falls back to a line with the counts unknown
          timed plant_conflict_lines_fall_back plant conflict-lines-fall-back \
            'k2-mpc-base::resync_failure/a_conflict_report_gives_no_line_when_the_file_cannot_be_rendered' \
            crates/base/tests/resync_failure.rs "it can't tell, so no number" MPC_LINE_MUTANT=conflict-lines-fall-back -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # row list keeps its line numbers on a file holding a lone CR
          timed plant_row_list_keeps_lines plant row-list-keeps-lines \
            'k2-mpc-base::grid_lines/no_line_numbers_from_row_list_on_a_lone_cr_file' \
            crates/base/tests/grid_lines.rs 'left == right' MPC_LINE_MUTANT=row-list-keeps-lines -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # a conflict, its region and an overwrite note keep their line numbers there
          timed plant_conflict_keeps_lines plant conflict-keeps-lines \
            'k2-mpc-base::grid_lines/no_line_numbers_from_a_conflict_on_a_lone_cr_file
             k2-mpc-base::grid_lines/no_line_numbers_from_a_conflict_region_on_a_lone_cr_file
             k2-mpc-base::grid_lines/no_line_numbers_from_an_overwrite_note_on_a_lone_cr_file' \
            crates/base/tests/grid_lines.rs 'no rendered line' MPC_LINE_MUTANT=conflict-keeps-lines -- tests -p k2-mpc-base --test grid_lines --test resync_failure
          # the host's release after a native cut (MPC_BETA_PLANT, the kit's lib with the native
          # engine): the kit's own release instead of the host's fails the two host rows at their
          # call counts, the unload row, and the write-back tick's release row (v0.24) at its
          # host's-release assert; an unload's (and a host's close's) cut releasing nothing fails the unload
          # and close host rows and the default row at their unload asserts
          timed control_host_release control host-release -- tests -p k2-mpc-base --features native --lib release
          timed plant_host_release_skipped plant host-release-skipped \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_once_per_queued_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_an_unloads_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::release_tests::a_write_back_tick_releases_once_per_interval' \
            crates/base/src/session/ "the host's release" MPC_BETA_PLANT=host-release-skipped \
            -- tests -p k2-mpc-base --features native --lib release
          timed plant_unload_release_skipped plant unload-release-skipped \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_an_unloads_cut
             k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::native_beta_tests::the_kits_own_release_runs_after_both_cuts_by_default' \
            crates/base/src/session/native_beta_tests.rs "after the unload's cut" MPC_BETA_PLANT=unload-release-skipped \
            -- tests -p k2-mpc-base --features native --lib release
          # the text-only disk replica (v0.23, MPC_BETA_PLANT, the kit's lib): the synced state
          # an outside save the doc doesn't hold is stored on, made from the replica's texts on
          # fresh elements instead of decoded from the store (stale texts where the decoded state
          # was needed), fails both rows that compare it with the decoded replica's, at the
          # stored state's comparison
          timed control_text_replica control text-replica -- tests -p k2-mpc-base --lib writeback_diff_tests
          timed plant_text_replica_state plant yrs-replica-state-from-texts \
            'k2-mpc-base/session::writeback_diff_tests::the_text_replica_matches_the_decoded_replica
             k2-mpc-base/session::writeback_diff_tests::an_outside_save_the_doc_doesnt_hold_stores_what_the_decoded_replica_stored' \
            crates/base/src/session/writeback_diff_tests.rs "the stored synced states" MPC_BETA_PLANT=yrs-replica-state-from-texts \
            -- tests -p k2-mpc-base --lib text_replica_matches an_outside_save_the_doc_doesnt_hold
          # the release after a write-back tick (v0.24, MPC_BETA_PLANT, the kit's lib): a writing
          # tick that releases nothing fails the interval row at its first release assert and the
          # default row at its kit's-own assert
          timed control_write_release control write-release -- tests -p k2-mpc-base --lib release_tests
          timed plant_write_release_skipped plant write-release-skipped \
            'k2-mpc-base/session::release_tests::a_write_back_tick_releases_once_per_interval
             k2-mpc-base/session::release_tests::the_release_after_a_write_is_off_at_zero_and_the_kits_own_by_default' \
            crates/base/src/session/release_tests.rs "release" MPC_BETA_PLANT=write-release-skipped \
            -- tests -p k2-mpc-base --lib release_tests
          # the undo history at its real size (v0.24, MPC_BETA_PLANT, the kit's lib): a batch kept
          # as built (spare slots) fails the slot row at its slot assert
          timed control_undo_budget control undo-budget -- tests -p k2-mpc-base --lib undo_budget_tests
          timed plant_undo_batch_unshrunk plant undo-batch-unshrunk \
            'k2-mpc-base/session::undo_budget_tests::a_kept_batch_holds_only_what_it_needs' \
            crates/base/src/session/undo_budget_tests.rs "in one slot" MPC_BETA_PLANT=undo-batch-unshrunk \
            -- tests -p k2-mpc-base --lib undo_budget_tests
          # a redo right after its own undo (undo spec v1.20, U17's run; MPC_BETA_PLANT, the kit's
          # lib with the native engine, both columns): the run's regions never read fails the
          # mid-text and typing-order rows at a redo's assert and the end-of-doc row at its text's
          # (the second line comes back swapped); not read only where the carried region ends at
          # the doc's end fails the end-of-doc row alone, at its text's
          timed control_redo_run control redo-run -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_redo_run_ignored plant redo-run-ignored \
            'k2-mpc-base/session::redo_run_tests::a_redo_right_after_its_own_undo_applies
             k2-mpc-base/session::redo_run_tests::every_typing_order_redoes_what_it_undid
             k2-mpc-base/session::redo_run_tests::at_the_end_each_line_comes_back_in_its_place | crates/base/src/session/redo_run_tests.rs | the text is back as typed' \
            crates/base/src/session/redo_run_tests.rs "right after its own undo, applies" MPC_BETA_PLANT=redo-run-ignored \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_redo_run_ignored_at_the_end plant redo-run-ignored-at-the-end \
            'k2-mpc-base/session::redo_run_tests::at_the_end_each_line_comes_back_in_its_place' \
            crates/base/src/session/redo_run_tests.rs "the text is back as typed" MPC_BETA_PLANT=redo-run-ignored-at-the-end \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          # the run ends at any other change (undo spec v1.20; MPC_BETA_PLANT, the kit's lib and
          # the oracle's unit tests, one plant name): kept through another person's edit, the
          # kit's and the oracle's rows of a change between the undo and the redo fail at their
          # conflict assert, and the oracle's row of another person's text inside the run's window
          # at the oracle's own run check
          timed control_redo_run_oracle control redo-run-oracle -- tests -p k2-mpc-spec-undo --lib model::tests
          timed plant_run_not_ended_kit plant run-not-ended-by-a-change \
            'k2-mpc-base/session::redo_run_tests::anything_else_between_keeps_the_rules_before_the_run' \
            crates/base/src/session/redo_run_tests.rs "the redo conflicts where the step put back before it stands" MPC_BETA_PLANT=run-not-ended-by-a-change \
            -- tests -p k2-mpc-base --features native --lib redo_run_tests
          timed plant_run_not_ended_oracle plant run-not-ended-by-a-change \
            'k2-mpc-spec-undo/model::tests::anything_else_between_keeps_the_rules_before_the_run
             k2-mpc-spec-undo/model::tests::another_persons_text_inside_a_runs_window_ends_the_run | crates/spec-undo/src/model/mod.rs | a run'"'"'s window is as its undo left it' \
            crates/spec-undo/src/model/tests.rs "the redo conflicts where the step put back before it stands" MPC_BETA_PLANT=run-not-ended-by-a-change \
            -- tests -p k2-mpc-spec-undo --lib model::tests
          # a redo entry's run beside the undo cache (undo spec v1.20 with v1.19's U6;
          # MPC_BETA_PLANT, the kit's lib with the native engine, both columns): a copy an undo of
          # several steps kept, not let go when its run ends, fails the held-bytes row at its
          # held-bytes assert
          timed control_redo_run_cache control redo-run-cache -- tests -p k2-mpc-base --features native --lib redo_run_cache_tests
          timed plant_run_copy_kept_after_run plant run-copy-kept-after-run \
            'k2-mpc-base/session::redo_run_cache_tests::the_run_ends_and_its_copies_go' \
            crates/base/src/session/redo_run_cache_tests.rs "back to what they were before the run" MPC_BETA_PLANT=run-copy-kept-after-run \
            -- tests -p k2-mpc-base --features native --lib redo_run_cache_tests
          # one owner by the cache: a run copied at its push beside the step's carried regions (the
          # step keeping them) fails the two rows that count the copies, at their count's assert
          timed plant_run_copied_at_push plant run-copied-at-push \
            'k2-mpc-base/session::redo_run_cache_tests::a_run_let_go_is_rebuilt_and_redone
             k2-mpc-base/session::redo_run_cache_tests::the_run_ends_and_its_copies_go' \
            crates/base/src/session/redo_run_cache_tests.rs "a run copy beside its step's regions" MPC_BETA_PLANT=run-copied-at-push \
            -- tests -p k2-mpc-base --features native --lib redo_run_cache_tests
          # a change made under the writer the undoer writes under (a writers cap of 1: the shared
          # one) carried as anybody's (MPC_BETA_PLANT, the kit's lib with the native engine, both
          # columns): a plan refused on any move of that writer is made again, failing the carried
          # row at its made-again assert and the cap-1 oracle at its moved count
          timed control_shared_carry control shared-carry -- tests -p k2-mpc-base --features native --lib undo_rebuild_tests::sharers_
          timed plant_plan_refuses_a_moved_writer plant plan-refuses-a-moved-writer \
            'k2-mpc-base/session::undo_rebuild_tests::sharers_change_is_carried_not_planned_again
             k2-mpc-base/session::undo_rebuild_tests::sharers_plans_off_the_lock_answer_as_on_it | crates/base/src/session/undo_rebuild_tests.rs | plans carried through a sharer'"'"'s change that moved the writer' \
            crates/base/src/session/undo_rebuild_tests.rs "a sharer's change is carried, not planned again" MPC_BETA_PLANT=plan-refuses-a-moved-writer \
            -- tests -p k2-mpc-base --features native --lib undo_rebuild_tests::sharers_
          # the step bound's answer (undo spec U6, v1.19; MPC_BETA_PLANT, the kit's lib with the
          # native engine, both columns): the bound's mark on every stack fails the control row at
          # its first row assert (nothing was dropped) and the bound's row at bob's, who had no steps
          timed control_step_bound control step-bound -- tests -p k2-mpc-base --features native --lib undo_rebuild_tests::a_stack_run_out_with_nothing_dropped_says_nothing undo_rebuild_tests::the_step_bound_says_history_gone
          timed plant_history_lost_bound_everywhere plant history-lost-bound-everywhere \
            'k2-mpc-base/session::undo_rebuild_tests::a_stack_run_out_with_nothing_dropped_says_nothing
             k2-mpc-base/session::undo_rebuild_tests::the_step_bound_says_history_gone | crates/base/src/session/undo_rebuild_tests.rs | control: bob' \
            crates/base/src/session/undo_rebuild_tests.rs "nothing dropped, nothing to undo" MPC_BETA_PLANT=history-lost-bound-everywhere \
            -- tests -p k2-mpc-base --features native --lib undo_rebuild_tests::a_stack_run_out_with_nothing_dropped_says_nothing undo_rebuild_tests::the_step_bound_says_history_gone
          # a step of an undo of several steps whose one change changed nothing (undo spec v1.15,
          # U10a; MPC_BETA_PLANT, read by the trace harness, its scripted rows): read as having made
          # nothing, the redo of such a step fails the scripted row at the check by the reversed
          # changes, and the foreign-removal row, whose removal that check then catches first, at its
          # applied-regions assert
          timed control_trace_net_empty control trace-net-empty -- tests -p k2-mpc-spec-undo --test traces a_redo_of_a_step_whose_request_changed_nothing_removes_what_it_put_back a_redo_that_removes_what_its_undo_never_put_back_is_caught
          timed plant_trace_net_empty_as_nothing plant trace-net-empty-as-nothing \
            'k2-mpc-spec-undo::traces/a_redo_of_a_step_whose_request_changed_nothing_removes_what_it_put_back
             k2-mpc-spec-undo::traces/a_redo_that_removes_what_its_undo_never_put_back_is_caught | crates/spec-undo/tests/traces.rs | row: caught by the applied regions' \
            crates/spec-undo/tests/traces.rs "own_only (U10a by root) on the kit" MPC_BETA_PLANT=trace-net-empty-as-nothing \
            -- tests -p k2-mpc-spec-undo --test traces a_redo_of_a_step_whose_request_changed_nothing_removes_what_it_put_back a_redo_that_removes_what_its_undo_never_put_back_is_caught
          # the performance harness's flag refusal and its bars (MPC_PERF_PLANT; tools/perf, a workspace of
          # its own, at the kit's lock): refusal-off takes every flag, failing the refusal row at its own
          # assert; warmup-counted reads the warm-up rounds as measured ones, failing the bars row at its
          # own assert
          # (a plain call, not a step: every shard makes it; a lock not held to the kit's is removed,
          # so the --locked steps after it fail, naming the lock)
          . tools/tests/harness-lock.sh
          harness_lock tools/perf k2-mpc-perf 0.0.0 || rm -f tools/perf/Cargo.lock
          timed control_perf_flags control perf-flags -- tests --locked --manifest-path tools/perf/Cargo.toml
          timed plant_perf_refusal_off plant refusal-off \
            'k2-mpc-perf::bin/k2-mpc-perf/args_tests::every_command_refuses_a_flag_it_doesnt_read' \
            src/main.rs "refuses a flag it doesn't read, by name" MPC_PERF_PLANT=refusal-off \
            -- tests --locked --manifest-path tools/perf/Cargo.toml
          timed plant_perf_warmup_counted plant warmup-counted \
            'k2-mpc-perf::bin/k2-mpc-perf/manyplaces::bar_tests::the_bars_read_the_measured_rounds_alone' \
            src/manyplaces.rs "the bars read the measured rounds alone" MPC_PERF_PLANT=warmup-counted \
            -- tests --locked --manifest-path tools/perf/Cargo.toml
          rm -f tools/perf/Cargo.lock
          # the plan made with the member's own client, a handle the doc never holds when they share
          # (MPC_BETA_PLANT, train 8's b17eaf6d undone): the writer's move is never seen, so the
          # minted plan isn't made again and nothing is carried through a move; each row fails at
          # its own count of that
          timed plant_member_client plant member-client \
            'k2-mpc-base/session::undo_rebuild_tests::sharers_minted_ids_are_the_writers
             k2-mpc-base/session::undo_rebuild_tests::sharers_change_through_a_minted_plan_is_planned_again | crates/base/src/session/undo_rebuild_tests.rs | the minted plan is made again once
             k2-mpc-base/session::undo_rebuild_tests::sharers_change_is_carried_not_planned_again | crates/base/src/session/undo_rebuild_tests.rs | carried through the writer'"'"'s move and checked
             k2-mpc-base/session::undo_rebuild_tests::sharers_plans_off_the_lock_answer_as_on_it | crates/base/src/session/undo_rebuild_tests.rs | plans carried through a sharer'"'"'s change that moved the writer' \
            crates/base/src/session/undo_rebuild_tests.rs "made again for a minted ID when a sharer's change landed" MPC_BETA_PLANT=member-client \
            -- tests -p k2-mpc-base --features native --lib undo_rebuild_tests::sharers_
          # the write locks' bounded order (MPC_BETA_PLANT, the kit's lib): the session lock taken
          # as it comes free, whoever is first, and a person's call in the agents' lane each fail
          # the overtake row at its scripted overtake assert (a person's call waiting without
          # running while 30 agents go in turn: forced, never by luck of scheduling; MSG is that
          # assert's own text, so a catch by the flood after it would be a FINDING); the timed
          # typist rows and the store rows are left out of these runs
          timed control_fair_lock control fair-lock -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          timed plant_session_lock_barging plant session-lock-barging \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_at_most_once_each' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=session-lock-barging \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          timed plant_agents_wait_for_people plant agents-wait-for-people \
            'k2-mpc-base/session::fair_lock_tests::an_agent_gets_its_turn_between_two_people_typing_without_a_pause' \
            crates/base/src/session/fair_lock_tests.rs "row: an agent edit waited through" MPC_BETA_PLANT=agents-wait-for-people \
            -- tests -p k2-mpc-base --lib fair_lock_tests::an_agent_gets_its_turn
          timed plant_fair_lane_skipped plant fair-lane-skipped \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_at_most_once_each' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=fair-lane-skipped \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_at_most
          # the store's writer turn (MPC_BETA_PLANT, the kit's lib): the turn skipped (the store
          # library's own writer lock lets in whoever is first) fails the 31-docs row at its
          # scripted overtake assert (forced, as above)
          timed control_store_turn control store-turn -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_on_31
          timed plant_store_gate_barging plant store-gate-barging \
            'k2-mpc-base/session::fair_lock_tests::overtakes_a_person_behind_31_agents_on_31_other_docs' \
            crates/base/src/session/fair_lock_tests.rs "waited without running was overtaken" MPC_BETA_PLANT=store-gate-barging \
            -- tests -p k2-mpc-base --lib fair_lock_tests::overtakes_a_person_behind_31_agents_on_31
          # the agents' turn among people (MPC_BETA_PLANT, the kit's lib): an agent's wait at the store's
          # writer turn counting people's calls only while it is in the agents' lane (not while the prompt
          # lane is passed down to it) gives that turn to a later agent, a second agent overtake of an
          # agent that is due: the forced row fails at its overtake assert (scripted, never by luck)
          timed control_fair_passed_down control fair-passed-down -- tests -p k2-mpc-base --lib fair_tests::a_due_agent_is_not_passed
          timed plant_people_uncounted_passed_down plant people-uncounted-passed-down \
            'k2-mpc-base/fair_tests::a_due_agent_is_not_passed_by_a_later_agent_after_its_lane_was_passed_down' \
            crates/base/src/fair_tests.rs "overtaken 2 times by later agent calls" MPC_BETA_PLANT=people-uncounted-passed-down \
            -- tests -p k2-mpc-base --lib fair_tests::a_due_agent_is_not_passed
          # the session-owned texts (v0.24, MPC_BETA_PLANT, the kit's lib): an edit planned on a
          # stale copy of the session's text fails the lockstep against the engine's cache at
          # its first comparison
          timed control_owned_texts control owned-texts -- tests -p k2-mpc-base --lib owned_texts
          timed plant_session_text_stale plant session-text-stale \
            'k2-mpc-base/session::writeback_diff_tests::the_session_owned_texts_match_the_engines_cache' \
            crates/base/src/session/writeback_diff_tests.rs "differ" MPC_BETA_PLANT=session-text-stale \
            -- tests -p k2-mpc-base --lib owned_texts
          # the shared texts (v0.24, MPC_BETA_PLANT, the kit's lib): an edit of a shared live
          # text that reaches its other holders (the disk replica's, the read bases') fails the
          # rows that check those holders after sharing, each at its own assertion
          timed control_shared_texts control shared-texts -- tests -p k2-mpc-base --lib shared_texts
          timed plant_shared_text_written_in_place plant shared-text-written-in-place \
            'k2-mpc-base/session::writeback_diff_tests::shared_texts_are_one_allocation_until_an_edit
             k2-mpc-base/session::writeback_diff_tests::an_edit_after_shared_texts_leaves_the_replica_and_read_base_as_they_were
             k2-mpc-base/session::writeback_diff_tests::outside_saves_after_shared_texts_match_the_decoded_replica' \
            crates/base/src/session/writeback_diff_tests.rs "after sharing" MPC_BETA_PLANT=shared-text-written-in-place \
            -- tests -p k2-mpc-base --lib shared_texts
          # a committed text change's hunks, copied once (MPC_BETA_PLANT, the kit's lib): a second
          # copy for its event's applied form, or a copy to read the change by, fails the copies
          # row at its copies assert
          timed control_event_copy control event-copy -- tests -p k2-mpc-base --lib session::event_copy_tests
          timed plant_event_hunks_copied_twice plant event-hunks-copied-twice \
            'k2-mpc-base/session::event_copy_tests::a_change_copies_its_hunks_once' \
            crates/base/src/session/event_copy_tests.rs "copies of the hunks, one per root per change" MPC_BETA_PLANT=event-hunks-copied-twice \
            -- tests -p k2-mpc-base --lib session::event_copy_tests
          timed plant_told_hunks_copied plant told-hunks-copied \
            'k2-mpc-base/session::event_copy_tests::a_change_copies_its_hunks_once' \
            crates/base/src/session/event_copy_tests.rs "copies of the hunks, one per root per change" MPC_BETA_PLANT=told-hunks-copied \
            -- tests -p k2-mpc-base --lib session::event_copy_tests
          # every subscriber sent the one shared event (MPC_BETA_PLANT, the kit's lib): a copy of
          # the event for each fails the readers row at its copies assert
          timed plant_event_copied_per_subscriber plant event-copied-per-subscriber \
            'k2-mpc-base/session::event_copy_tests::every_subscriber_shares_one_event' \
            crates/base/src/session/event_copy_tests.rs "event copies for its readers" MPC_BETA_PLANT=event-copied-per-subscriber \
            -- tests -p k2-mpc-base --lib session::event_copy_tests
          # the store's plants (MPC_STORE_PLANT, test builds of the kit's lib): the cache size not
          # applied (the store library's default, 1 GiB) fails the cache rows that read the
          # library's evictions, each at its own assertion; the open with a wait letting the
          # store it found free go before opening it again fails the race row
          timed control_store_cache control store-cache -- tests -p k2-mpc-base --lib store::cache_tests
          timed plant_store_cache_ignored plant store-cache-ignored \
            'k2-mpc-base/store::cache_tests::the_cache_size_is_applied
             k2-mpc-base/store::cache_tests::a_rewrite_keeps_the_cache_size
             k2-mpc-base/store::cache_tests::an_open_with_a_wait_applies_the_cache_size' \
            crates/base/src/store/cache_tests.rs '(evictions 0)' MPC_STORE_PLANT=store-cache-ignored \
            -- tests -p k2-mpc-base --lib store::cache_tests
          # a change's author kind not written with it (MPC_STORE_PLANT, the kit's lib, with the
          # session's switch for recording kinds on): the three rows that read recorded kinds fail,
          # each at its "recorded kind" assert
          timed control_author_kinds control author-kinds -- tests -p k2-mpc-base --lib author_kind
          timed plant_kind_not_recorded plant kind-not-recorded \
            'k2-mpc-base/session::author_kind_tests::every_change_has_its_author_kind
             k2-mpc-base/session::author_kind_tests::a_store_keeps_its_author_kinds_through_purge_erasure_and_rewrite
             k2-mpc-base/session::author_kind_tests::a_demotion_carries_the_author_kinds' \
            crates/base/src/session/author_kind_tests.rs 'recorded kind' MPC_STORE_PLANT=kind-not-recorded \
            -- tests -p k2-mpc-base --lib author_kind
          # the person-writer row's retired bit (MPC_BETA_PLANT, the kit's lib): written without it,
          # the codec row fails at its retired round trip (the previous release's side of the same
          # plant is tools/n1/n1.sh node-retired's)
          timed control_store_rows control store-rows -- tests -p k2-mpc-base --lib store::tests
          timed plant_retired_bit_dropped plant retired-bit-dropped \
            'k2-mpc-base/store::tests::person_writer_rows' \
            crates/base/src/store/tests.rs 'a retired row keeps the rest of its row' MPC_BETA_PLANT=retired-bit-dropped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::person_writer_rows)'
          # a log entry of another engine than its doc's (MPC_BETA_PLANT, the kit's lib): the
          # store's check skipped (any entry logged, as before) fails the row of every log write
          # at its first refusal, the append's
          timed plant_append_engine_check_skipped plant append-engine-check-skipped \
            'k2-mpc-base/store::tests::an_entry_of_another_engine_is_refused_at_every_log_write' \
            crates/base/src/store/tests.rs 'appended to a Yrs doc is refused' MPC_BETA_PLANT=append-engine-check-skipped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::an_entry_of_another_engine_is_refused_at_every_log_write)'
          # an engine stamp of the other entry engine over a doc's rows (MPC_BETA_PLANT, the
          # kit's lib): the store's check skipped (any restamp written, as before) fails the
          # restamp row at its first refusal, put_meta's
          timed plant_restamp_engine_check_skipped plant restamp-engine-check-skipped \
            'k2-mpc-base/store::tests::an_engine_restamp_under_a_log_is_refused' \
            crates/base/src/store/tests.rs "a native stamp over a Yrs doc's log is refused" MPC_BETA_PLANT=restamp-engine-check-skipped \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::an_engine_restamp_under_a_log_is_refused)'
          timed control_store_lock control store-lock -- tests -p k2-mpc-base --lib store::lock_tests
          timed plant_retry_probe_then_open plant retry-probe-then-open \
            'k2-mpc-base/store::lock_tests::an_open_with_a_wait_keeps_the_store_it_found_free' \
            crates/base/src/store/lock_tests.rs 'the open with a wait opens' MPC_STORE_PLANT=retry-probe-then-open \
            -- tests -p k2-mpc-base --lib store::lock_tests
          # native writer reuse (MPC_BETA_PLANT, the kit's lib with the native engine): a copied
          # or restored store that keeps its incarnation and its reusable writers fails the three
          # restore rows of session/native_writer_seq_tests.rs at their seq asserts, its name row
          # at the fresh-writer assert, its grouped-rollback row at its seq assert (at cap 1: the
          # shared writer's row was durable before the lost group), and
          # session/native_writer_tests.rs's rotation row at the copy cell, and the failed-commit row
          # (session/native_writer_seq_tests/failed_commit.rs) at its new-writer assert: a commit failed at the
          # disk reopens the store, which retires its writers as a restore does
          timed control_native_writers control native-writers -- tests -p k2-mpc-base --features native --lib session::native_writer
          timed plant_no_rotation_on_restore plant no-rotation-on-restore \
            'k2-mpc-base/session::native_writer_seq_tests::a_store_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::an_agent_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::a_host_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::a_rotated_writer_is_fresh_and_keeps_its_name
             k2-mpc-base/session::native_writer_seq_tests::writers_after_a_grouped_rollback_take_only_new_seqs
             k2-mpc-base/session::native_writer_seq_tests::failed_commit::a_failed_commit_leaves_nothing_and_the_next_edit_takes_a_new_writer
             k2-mpc-base/session::native_writer_tests::a_copied_or_restored_store_rotates_its_writers' \
            crates/base/src/session/ 'row' MPC_BETA_PLANT=no-rotation-on-restore \
            -- tests -p k2-mpc-base --features native --lib session::native_writer
          # the store file read with no identity (MPC_BETA_PLANT, the kit's lib with the native
          # engine), as on Windows before the kit read file ids there: another file put at the
          # store's path keeps its incarnation. Caught at the three restore rows' cell of a
          # backup restored over the store (the open must rotate) and at the rotation row's cell
          # of another file at the store's path
          timed plant_store_file_no_identity plant store-file-no-identity \
            'k2-mpc-base/session::native_writer_seq_tests::a_store_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs | crates/base/src/session/native_writer_seq_tests.rs | restored over the store (a new file at its path): the open rotated
             k2-mpc-base/session::native_writer_seq_tests::an_agent_writer_after_a_copy_move_or_restore_takes_only_new_seqs | crates/base/src/session/native_writer_seq_tests.rs | restored over the store (a new file at its path): the open rotated
             k2-mpc-base/session::native_writer_seq_tests::a_host_device_writer_after_a_copy_move_or_restore_takes_only_new_seqs | crates/base/src/session/native_writer_seq_tests.rs | restored over the store (a new file at its path): the open rotated
             k2-mpc-base/session::native_writer_tests::a_copied_or_restored_store_rotates_its_writers | crates/base/src/session/native_writer_tests.rs | put at the store'"'"'s path: the open'"'"'s incarnation' \
            crates/base/src/session/ 'row' MPC_BETA_PLANT=store-file-no-identity \
            -- tests -p k2-mpc-base --features native --lib session::native_writer
          # a store file read by its path while a store holds it (MPC_BETA_PLANT, the kit's lib):
          # the check skipped (as before it was made: green here, os error 33 on Windows) fails
          # the open-file row at its first refusal
          timed control_closed_file control closed-file -- tests -p k2-mpc-base --lib store::closed_file_tests
          timed plant_closed_file_unchecked plant closed-file-unchecked \
            'k2-mpc-base/store::closed_file_tests::an_open_store_file_is_never_read_by_its_path' \
            crates/base/src/store/closed_file_tests.rs "open store's file is refused" MPC_BETA_PLANT=closed-file-unchecked \
            -- tests -p k2-mpc-base --lib store::closed_file_tests
          # a rewrite that leaves the first blob_verbs row out (MPC_STORE_PLANT, the kit's lib)
          # fails the row that holds every blob_verbs row to its bytes, at that row's assert
          timed control_store_verbs control store-verbs -- tests -p k2-mpc-base --lib store::verbs::tests
          timed plant_rewrite_drops_blob_verbs_row plant rewrite-drops-blob-verbs-row \
            'k2-mpc-base/store::verbs::tests::a_rewrite_keeps_every_blob_verbs_row_byte_for_byte' \
            crates/base/src/store/verbs.rs 'byte for byte' MPC_STORE_PLANT=rewrite-drops-blob-verbs-row \
            -- tests -p k2-mpc-base --lib store::verbs::tests
          # a rewrite that says it is done and leaves the old file (MPC_STORE_PLANT, the kit's
          # lib): the scan, with the store open, still finds the erased bytes in it
          timed control_store_rewrite control store-rewrite -- tests -p k2-mpc-base --lib store::rewrite::tests
          timed plant_rewrite_leaves_erased_bytes plant rewrite-leaves-erased-bytes \
            'k2-mpc-base/store::rewrite::tests::the_scan_finds_erased_bytes_while_the_store_is_open' \
            crates/base/src/store/rewrite.rs 'no erased byte is left' MPC_STORE_PLANT=rewrite-leaves-erased-bytes \
            -- tests -p k2-mpc-base --lib store::rewrite::tests::the_scan_finds_erased_bytes_while_the_store_is_open
          # a native doc's leftover generations and damage in one doc (MPC_NATIVE_PLANT, the kit's
          # lib with the native engine, store/native_sweep_tests.rs): a damaged doc's rows swept
          # (with no generation row, past the next one, its current not whole), served, or left by
          # its delete; the current generation swept with the others; no sweep at open or before a
          # rewrite, with and without the copy's own check; a piece that doesn't wait for the disk
          timed control_sweep control sweep -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_records_without_a_generation_swept plant records-without-a-generation-swept \
            'k2-mpc-base/store::native_sweep_tests::records_without_a_generation_row_are_the_docs_damage' \
            crates/base/src/store/native_sweep_tests.rs "leaves every row of the damaged doc" MPC_NATIVE_PLANT=records-without-a-generation-swept \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_any_generation_swept plant any-generation-swept \
            'k2-mpc-base/store::native_sweep_tests::a_generation_past_the_next_is_the_docs_damage' \
            crates/base/src/store/native_sweep_tests.rs "leaves every row of the damaged doc" MPC_NATIVE_PLANT=any-generation-swept \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_swept_unchecked plant swept-unchecked \
            'k2-mpc-base/store::native_sweep_tests::a_current_generation_not_whole_is_the_docs_damage' \
            crates/base/src/store/native_sweep_tests.rs "leaves every row of the damaged doc" MPC_NATIVE_PLANT=swept-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_damaged_doc_served plant damaged-doc-served \
            'k2-mpc-base/store::native_sweep_tests::records_without_a_generation_row_are_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_generation_past_the_next_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_current_generation_not_whole_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_generation_row_that_doesnt_decode_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_record_0_not_the_header_is_the_docs_damage' \
            crates/base/src/store/native_sweep_tests.rs "the damaged doc is refused" MPC_NATIVE_PLANT=damaged-doc-served \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_delete_keeps_engine_records plant delete-keeps-engine-records \
            'k2-mpc-base/store::native_sweep_tests::records_without_a_generation_row_are_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_generation_past_the_next_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_current_generation_not_whole_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_generation_row_that_doesnt_decode_is_the_docs_damage
             k2-mpc-base/store::native_sweep_tests::a_record_0_not_the_header_is_the_docs_damage' \
            crates/base/src/store/native_sweep_tests.rs "the delete clears the block" MPC_NATIVE_PLANT=delete-keeps-engine-records \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_current_generation_swept plant current-generation-swept \
            'k2-mpc-base/store::native_sweep_tests::a_next_generation_left_before_its_switch_is_swept
             k2-mpc-base/store::native_sweep_tests::an_older_generation_left_after_the_switch_is_swept' \
            crates/base/src/store/native_sweep_tests.rs "has every row of its current generation" MPC_NATIVE_PLANT=current-generation-swept \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_open_sweep_skipped plant open-sweep-skipped \
            'k2-mpc-base/store::native_sweep_tests::a_next_generation_left_before_its_switch_is_swept
             k2-mpc-base/store::native_sweep_tests::an_older_generation_left_after_the_switch_is_swept' \
            crates/base/src/store/native_sweep_tests.rs "no row of another generation is left" MPC_NATIVE_PLANT=open-sweep-skipped \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_rewrite_sweep_skipped plant rewrite-sweep-skipped \
            'k2-mpc-base/store::native_sweep_tests::a_purge_leaves_nothing_of_a_left_generation' \
            crates/base/src/store/native_sweep_tests.rs "the purge reports the store file rewritten" MPC_NATIVE_PLANT=rewrite-sweep-skipped \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_rewrite_carries_leftovers plant rewrite-carries-leftovers \
            'k2-mpc-base/store::native_sweep_tests::a_purge_leaves_nothing_of_a_left_generation' \
            crates/base/src/store/native_sweep_tests.rs "no byte of the line is in the file" MPC_NATIVE_PLANT=rewrite-carries-leftovers \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_sweep_not_durable plant sweep-not-durable \
            'k2-mpc-base/store::native_sweep_tests::a_power_loss_between_two_pieces_keeps_the_first' \
            crates/base/src/store/native_sweep_tests.rs "the pieces committed are on the disk" MPC_NATIVE_PLANT=sweep-not-durable \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          timed plant_sweep_newer_judged_damaged plant newer-judged-damaged \
            'k2-mpc-base/store::native_sweep_tests::a_doc_a_newer_version_wrote_is_refused_as_newer' \
            crates/base/src/store/native_sweep_tests.rs "the doc is named, as newer" MPC_NATIVE_PLANT=newer-judged-damaged \
            -- tests -p k2-mpc-base --features native --lib store::native_sweep_tests
          # a native doc's next generation written ahead of its switch (MPC_NATIVE_PLANT, and
          # MPC_BETA_PLANT for the barrier; the kit's lib with the native engine,
          # store/native_stage_tests.rs): a put that checks nothing, a switch blind to a rollback
          # or to an edit since, a switch that doesn't wait for the disk, a first put over an
          # earlier writer's rows, and a rewrite or a purge that leaves the stage as it was
          timed control_stage control stage -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_stage_put_unchecked plant stage-put-unchecked \
            'k2-mpc-base/store::native_stage_tests::what_makes_the_build_wrong_ends_the_stage' \
            crates/base/src/store/native_stage_tests.rs "the next put is refused" MPC_NATIVE_PLANT=stage-put-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_stage_keeps_stray_rows plant stage-keeps-stray-rows \
            'k2-mpc-base/store::native_stage_tests::a_stage_clears_what_an_earlier_one_left' \
            crates/base/src/store/native_stage_tests.rs "the next generation is whole" MPC_NATIVE_PLANT=stage-keeps-stray-rows \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_stage_switch_ignores_epoch plant stage-switch-ignores-epoch \
            'k2-mpc-base/store::native_stage_tests::a_failed_commit_leaves_one_whole_generation' \
            crates/base/src/store/native_stage_tests.rs "the stage's switch is refused" MPC_NATIVE_PLANT=stage-switch-ignores-epoch \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_stage_switch_ignores_edits plant stage-switch-ignores-edits \
            'k2-mpc-base/store::native_stage_tests::a_switch_that_would_lose_an_edit_is_refused' \
            crates/base/src/store/native_stage_tests.rs "a switch that would lose an edit is refused" MPC_NATIVE_PLANT=stage-switch-ignores-edits \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_barrier_skipped_stage_switch plant barrier-skipped-stage-switch \
            'k2-mpc-base/store::native_stage_tests::a_stop_at_any_point_leaves_one_whole_generation
             k2-mpc-base/store::native_stage_tests::a_failed_commit_leaves_one_whole_generation | crates/base/src/store/native_stage_tests.rs | waits for the disk, so it is what fails there' \
            crates/base/src/store/native_stage_tests.rs "the doc's generation" MPC_BETA_PLANT=barrier-skipped-stage-switch \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_rewrite_keeps_stages plant rewrite-keeps-stages \
            'k2-mpc-base/store::native_stage_tests::a_rewrite_of_the_file_starts_the_stage_again' \
            crates/base/src/store/native_stage_tests.rs "after the rewrite is refused" MPC_NATIVE_PLANT=rewrite-keeps-stages \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          timed plant_purge_keeps_stage plant purge-keeps-stage \
            'k2-mpc-base/store::native_stage_tests::purges::a_purge_at_any_phase_leaves_nothing_of_either_generation' \
            crates/base/src/store/native_stage_tests.rs "a put after the purge is refused" MPC_NATIVE_PLANT=purge-keeps-stage \
            -- tests -p k2-mpc-base --features native --lib store::native_stage_tests
          # what is under an id no doc has (`ownerless.rs`, MPC_BETA_PLANT)
          timed control_ownerless control ownerless -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          timed plant_erase_skips_a_table plant erase-skips-a-table \
            'k2-mpc-base/store::ownerless_tests::every_row_of_a_lost_doc_goes_and_none_of_the_next_ones' \
            crates/base/src/store/ownerless_tests.rs "nothing is left under its id" MPC_BETA_PLANT=erase-skips-a-table \
            -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          timed plant_ownerless_path_kept plant ownerless-path-kept \
            'k2-mpc-base/store::ownerless_tests::every_row_of_a_lost_doc_goes_and_none_of_the_next_ones' \
            crates/base/src/store/ownerless_tests.rs "nothing is left under its id" MPC_BETA_PLANT=ownerless-path-kept \
            -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          timed plant_ownerless_next_id_too plant ownerless-next-id-too \
            'k2-mpc-base/store::ownerless_tests::every_row_of_a_lost_doc_goes_and_none_of_the_next_ones' \
            crates/base/src/store/ownerless_tests.rs "every row of the next doc's stays" MPC_BETA_PLANT=ownerless-next-id-too \
            -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          timed plant_ownerless_spaces_unsearched plant ownerless-spaces-unsearched \
            'k2-mpc-base/store::ownerless_tests::every_row_of_a_lost_doc_goes_and_none_of_the_next_ones' \
            crates/base/src/store/ownerless_tests.rs "its blob references went" MPC_BETA_PLANT=ownerless-spaces-unsearched \
            -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          timed plant_ownerless_doc_unchecked plant ownerless-doc-unchecked \
            'k2-mpc-base/store::ownerless_tests::an_id_the_listing_doesnt_name_is_refused' \
            crates/base/src/store/ownerless_tests.rs "it says why" MPC_BETA_PLANT=ownerless-doc-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::ownerless_tests
          # a doc whose own row was lost, against the open's sweep of deleted docs
          timed control_orphan_sweep control orphan-sweep -- tests -p k2-mpc-base --features native --lib store::orphan_sweep_tests
          timed plant_sweep_takes_lost_docs plant sweep-takes-lost-docs \
            'k2-mpc-base/store::orphan_sweep_tests::an_open_sweeps_a_deleted_doc_and_keeps_a_lost_one' \
            crates/base/src/store/orphan_sweep_tests.rs "every row of the lost doc is kept" MPC_BETA_PLANT=sweep-takes-lost-docs \
            -- tests -p k2-mpc-base --features native --lib store::orphan_sweep_tests
          # one doc's damaged row against the paths that read every doc's rows (store/damaged_rows_tests.rs):
          # each plant is the path as it was
          timed control_damaged_rows_store control damaged-rows-store -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_orphan_ref_shuts_the_store plant orphan-ref-shuts-the-store \
            'k2-mpc-base/store::damaged_rows_tests::an_orphans_damaged_row_never_shuts_the_store
             k2-mpc-base/store::damaged_rows_tests::each_row_passed_over_is_told_to_the_host_once' \
            crates/base/src/store/damaged_rows_tests.rs "the store opens" MPC_BETA_PLANT=orphan-ref-shuts-the-store \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_orphan_blob_row_shuts_the_store plant orphan-blob-row-shuts-the-store \
            'k2-mpc-base/store::damaged_rows_tests::an_orphans_damaged_row_never_shuts_the_store' \
            crates/base/src/store/damaged_rows_tests.rs "the store opens" MPC_BETA_PLANT=orphan-blob-row-shuts-the-store \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_damaged_blob_row_stops_every_gc plant damaged-blob-row-stops-every-gc \
            'k2-mpc-base/store::damaged_rows_tests::one_damaged_row_never_stops_the_removal_of_another_blob' \
            crates/base/src/store/damaged_rows_tests.rs "the gc finds the others" MPC_BETA_PLANT=damaged-blob-row-stops-every-gc \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_damaged_ref_stops_every_removal plant damaged-ref-stops-every-removal \
            'k2-mpc-base/store::damaged_rows_tests::one_damaged_row_never_stops_the_removal_of_another_blob
             k2-mpc-base/store::damaged_rows_tests::each_row_passed_over_is_told_to_the_host_once' \
            crates/base/src/store/damaged_rows_tests.rs "the removal goes on" MPC_BETA_PLANT=damaged-ref-stops-every-removal \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_damaged_record_shuts_the_sweep plant damaged-record-shuts-the-sweep \
            'k2-mpc-base/store::damaged_rows_tests::one_docs_damaged_row_never_shuts_the_authored_sweep' \
            crates/base/src/store/damaged_rows_tests.rs "the store opens" MPC_BETA_PLANT=damaged-record-shuts-the-sweep \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_damaged_version_shuts_the_backfill plant damaged-version-shuts-the-backfill \
            'k2-mpc-base/store::damaged_rows_tests::one_damaged_version_never_shuts_the_approvals_backfill' \
            crates/base/src/store/damaged_rows_tests.rs "the store opens" MPC_BETA_PLANT=damaged-version-shuts-the-backfill \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          # and none of them silent: the manager tells none, or the store keeps none
          timed plant_passed_row_not_told plant passed-row-not-told \
            'k2-mpc-base/store::damaged_rows_tests::each_row_passed_over_is_told_to_the_host_once' \
            crates/base/src/store/damaged_rows_tests.rs "the open's is told" MPC_BETA_PLANT=passed-row-not-told \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_passed_row_not_noted plant passed-row-not-noted \
            'k2-mpc-base/store::damaged_rows_tests::an_orphans_damaged_row_never_shuts_the_store
             k2-mpc-base/store::damaged_rows_tests::one_damaged_row_never_stops_the_removal_of_another_blob
             k2-mpc-base/store::damaged_rows_tests::one_docs_damaged_row_never_shuts_the_authored_sweep
             k2-mpc-base/store::damaged_rows_tests::one_damaged_version_never_shuts_the_approvals_backfill
             k2-mpc-base/store::damaged_rows_tests::each_row_passed_over_is_told_to_the_host_once' \
            crates/base/src/store/damaged_rows_tests.rs "is told" MPC_BETA_PLANT=passed-row-not-noted \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          timed plant_orphan_carrier_row_silent plant orphan-carrier-row-silent \
            'k2-mpc-base/store::damaged_rows_tests::an_orphans_damaged_row_never_shuts_the_store' \
            crates/base/src/store/damaged_rows_tests.rs "it is told" MPC_BETA_PLANT=orphan-carrier-row-silent \
            -- tests -p k2-mpc-base --features native --lib store::damaged_rows_tests
          # the holds index and the doing line (the agents-working contract r1, 6.3; v0.29.1): each
          # plant against its own row's module, after that module's control (session/holds_*_tests.rs,
          # session/doing_bounds_tests.rs)
          timed control_holds_match control holds-match -- tests -p k2-mpc-base --lib session::holds_index_matches_rosters_tests
          timed plant_holds_skip_blob_docs plant holds-skip-blob-docs \
            'k2-mpc-base/session::holds_index_matches_rosters_tests::holds_index_matches_rosters' \
            crates/base/src/session/holds_index_matches_rosters_tests.rs "the index differs from the fold" MPC_BETA_PLANT=holds-skip-blob-docs \
            -- tests -p k2-mpc-base --lib session::holds_index_matches_rosters_tests
          timed control_holds_since control holds-since -- tests -p k2-mpc-base --lib session::holds_since_first_join_tests
          timed plant_holds_since_latest_join plant holds-since-latest-join \
            'k2-mpc-base/session::holds_since_first_join_tests::holds_since_first_join' \
            crates/base/src/session/holds_since_first_join_tests.rs "a second connection moved since" MPC_BETA_PLANT=holds-since-latest-join \
            -- tests -p k2-mpc-base --lib session::holds_since_first_join_tests
          timed control_holds_mode control holds-mode -- tests -p k2-mpc-base --lib session::holds_mode_rules_tests
          timed plant_holds_claim_over_edit plant holds-claim-over-edit \
            'k2-mpc-base/session::holds_mode_rules_tests::holds_mode_rules' \
            crates/base/src/session/holds_mode_rules_tests.rs "disagree" MPC_BETA_PLANT=holds-claim-over-edit \
            -- tests -p k2-mpc-base --lib session::holds_mode_rules_tests
          timed control_holds_watcher control holds-watcher -- tests -p k2-mpc-base --lib session::holds_watcher_listed_tests
          timed plant_holds_drop_watchers plant holds-drop-watchers \
            'k2-mpc-base/session::holds_watcher_listed_tests::holds_watcher_listed' \
            crates/base/src/session/holds_watcher_listed_tests.rs "a watcher has no row in the index" MPC_BETA_PLANT=holds-drop-watchers \
            -- tests -p k2-mpc-base --lib session::holds_watcher_listed_tests
          timed control_holds_seq control holds-seq -- tests -p k2-mpc-base --lib session::holds_seq_order_tests
          timed plant_holds_seq_reuse plant holds-seq-reuse \
            'k2-mpc-base/session::holds_seq_order_tests::holds_seq_order' \
            crates/base/src/session/holds_seq_order_tests.rs "repeated or lower" MPC_BETA_PLANT=holds-seq-reuse \
            -- tests -p k2-mpc-base --lib session::holds_seq_order_tests
          timed control_holds_end control holds-end -- tests -p k2-mpc-base --lib session::holds_end_one_event_tests
          timed plant_holds_end_per_doc plant holds-end-per-doc \
            'k2-mpc-base/session::holds_end_one_event_tests::holds_end_one_event' \
            crates/base/src/session/holds_end_one_event_tests.rs "not exactly one end" MPC_BETA_PLANT=holds-end-per-doc \
            -- tests -p k2-mpc-base --lib session::holds_end_one_event_tests
          # rows never outlive their agent (Q6): its helpers, and its watching connections
          timed control_holds_outlive control holds-outlive -- tests -p k2-mpc-base --lib session::holds_never_outlive_agent_tests
          timed plant_holds_end_skips_helpers plant holds-end-skips-helpers \
            'k2-mpc-base/session::holds_never_outlive_agent_tests::holds_never_outlive_agent' \
            crates/base/src/session/holds_never_outlive_agent_tests.rs "rows outlived their agent in the index" MPC_BETA_PLANT=holds-end-skips-helpers \
            -- tests -p k2-mpc-base --lib session::holds_never_outlive_agent_tests
          timed plant_holds_end_skips_watchers plant holds-end-skips-watchers \
            'k2-mpc-base/session::holds_never_outlive_agent_tests::holds_never_outlive_agent' \
            crates/base/src/session/holds_never_outlive_agent_tests.rs "rows outlived their agent in the index" MPC_BETA_PLANT=holds-end-skips-watchers \
            -- tests -p k2-mpc-base --lib session::holds_never_outlive_agent_tests
          timed control_holds_behind control holds-behind -- tests -p k2-mpc-base --lib session::holds_behind_snapshot_tests
          timed plant_holds_behind_no_snapshot plant holds-behind-no-snapshot \
            'k2-mpc-base/session::holds_behind_snapshot_tests::holds_behind_snapshot' \
            crates/base/src/session/holds_behind_snapshot_tests.rs "a gap without a snapshot" MPC_BETA_PLANT=holds-behind-no-snapshot \
            -- tests -p k2-mpc-base --lib session::holds_behind_snapshot_tests
          timed control_holds_coalesce control holds-coalesce -- tests -p k2-mpc-base --lib session::holds_coalesce_tests
          timed plant_holds_no_coalesce plant holds-no-coalesce \
            'k2-mpc-base/session::holds_coalesce_tests::holds_coalesce' \
            crates/base/src/session/holds_coalesce_tests.rs "not one change for the row in the flush" MPC_BETA_PLANT=holds-no-coalesce \
            -- tests -p k2-mpc-base --lib session::holds_coalesce_tests
          timed control_holds_cost control holds-cost -- tests -p k2-mpc-base --lib session::holds_flush_cost_tests
          timed plant_holds_scan_all plant holds-scan-all \
            'k2-mpc-base/session::holds_flush_cost_tests::holds_flush_cost' \
            crates/base/src/session/holds_flush_cost_tests.rs "rows of 1,000" MPC_BETA_PLANT=holds-scan-all \
            -- tests -p k2-mpc-base --lib session::holds_flush_cost_tests
          timed control_holds_moved control holds-moved -- tests -p k2-mpc-base --lib session::holds_closed_and_moved_tests
          timed plant_holds_rekey_no_move plant holds-rekey-no-move \
            'k2-mpc-base/session::holds_closed_and_moved_tests::holds_closed_and_moved' \
            crates/base/src/session/holds_closed_and_moved_tests.rs "the rename's events" MPC_BETA_PLANT=holds-rekey-no-move \
            -- tests -p k2-mpc-base --lib session::holds_closed_and_moved_tests
          # a doc a call holds never stops a flush, nor an end's wait on it (holds_held_doc_tests.rs)
          timed control_holds_held control holds-held -- tests -p k2-mpc-base --lib session::holds_held_doc_tests
          timed plant_holds_flush_waits plant holds-flush-waits \
            'k2-mpc-base/session::holds_held_doc_tests::a_held_doc_never_stops_a_flush
             k2-mpc-base/session::holds_held_doc_tests::an_end_waiting_on_a_held_doc_never_stops_a_flush | crates/base/src/session/holds_held_doc_tests.rs | a flush during the end answered without waiting' \
            crates/base/src/session/holds_held_doc_tests.rs "the flush answered without waiting for the held doc" MPC_BETA_PLANT=holds-flush-waits \
            -- tests -p k2-mpc-base --lib session::holds_held_doc_tests
          timed plant_holds_end_locks_first plant holds-end-locks-first \
            'k2-mpc-base/session::holds_held_doc_tests::an_end_waiting_on_a_held_doc_never_stops_a_flush' \
            crates/base/src/session/holds_held_doc_tests.rs "a flush during the end answered without waiting" MPC_BETA_PLANT=holds-end-locks-first \
            -- tests -p k2-mpc-base --lib session::holds_held_doc_tests
          timed control_doing_bounds control doing-bounds -- tests -p k2-mpc-base --lib session::doing_bounds_tests
          timed plant_doing_not_trimmed plant doing-not-trimmed \
            'k2-mpc-base/session::doing_bounds_tests::doing_bounds' \
            crates/base/src/session/doing_bounds_tests.rs "the line as kept" MPC_BETA_PLANT=doing-not-trimmed \
            -- tests -p k2-mpc-base --lib session::doing_bounds_tests
          # the native store's older plants (MPC_NATIVE_PLANT, MPC_ADAPTER_PLANT, MPC_FORMAT_PLANT, the
          # kit's lib), each alone against the rows its doc names and the rest of their module: one
          # control per build for all of them. The slow rows are left out (NS_SLOW, and the flipped
          # generation row, which gens-mac-unchecked names): the native-tests part runs them green
          NS_SLOW='test(the_byte_rule_is_read_from_the_store) or test(a_cut_stopped_by_removes) or test(a_cut_by_removes)'
          NC="test(store::native_cut_tests) and not ($NS_SLOW or test(a_flipped_generation_row))"
          timed control_native_store control native-store -- tests -p k2-mpc-base --features native --lib \
            -E "(test(/^store::(native_(tests|purge_tests|cut_tests|doc_tests)|features_tests)::/) or test(an_owners_purge_erases)) and not ($NS_SLOW or test(a_flipped_generation_row))"
          timed plant_native_native_bit_unset plant native-bit-unset \
            'k2-mpc-base/store::native_tests::format8_native_bit_matches_record0' \
            crates/base/src/store/native_tests.rs "the first engine store sets the native bit" MPC_NATIVE_PLANT=native-bit-unset \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_native_chunk_engine_records plant chunk-engine-records \
            'k2-mpc-base/store::native_tests::engine_records_are_never_chunked' \
            crates/base/src/store/native_tests.rs "one row per record" MPC_NATIVE_PLANT=chunk-engine-records \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_native_native_range_unchecked plant native-range-unchecked \
            'k2-mpc-base/store::native_tests::native_stamp_is_the_engines_and_its_format_range_is_checked' \
            crates/base/src/store/native_tests.rs "a format past the range is refused" MPC_NATIVE_PLANT=native-range-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_native_nonce_table_skipped plant nonce-table-skipped \
            'k2-mpc-base/store::native_tests::reused_nonce_in_one_store_is_refused' \
            crates/base/src/store/native_tests.rs "a reused nonce is refused" MPC_NATIVE_PLANT=nonce-table-skipped \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_native_nonce_check_skipped plant nonce-check-skipped \
            'k2-mpc-base/store::native_tests::reused_nonce_is_refused_at_open' \
            crates/base/src/store/native_tests.rs "two engine stores with one nonce" MPC_NATIVE_PLANT=nonce-check-skipped \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_native_purge_split_after_record plant purge-split-after-record \
            'k2-mpc-base/store::native_purge_tests::purge_interrupted_after_the_rewrites_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_before_the_commit_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_after_the_markers_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_after_its_record_leaves_nothing' \
            crates/base/src/store/native_purge_tests.rs "every engine row as before the purge" MPC_NATIVE_PLANT=purge-split-after-record \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_purge_split_after_rewrites plant purge-split-after-rewrites \
            'k2-mpc-base/store::native_purge_tests::purge_interrupted_after_the_rewrites_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_before_the_commit_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_after_the_markers_leaves_nothing' \
            crates/base/src/store/native_purge_tests.rs "every engine row as before the purge" MPC_NATIVE_PLANT=purge-split-after-rewrites \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_purge_split_after_markers plant purge-split-after-markers \
            'k2-mpc-base/store::native_purge_tests::purge_interrupted_after_the_markers_leaves_nothing
             k2-mpc-base/store::native_purge_tests::purge_interrupted_before_the_commit_leaves_nothing' \
            crates/base/src/store/native_purge_tests.rs "every engine row as before the purge" MPC_NATIVE_PLANT=purge-split-after-markers \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_purge_split_after_kit_rows plant purge-split-after-kit-rows \
            'k2-mpc-base/store::native_purge_tests::purge_interrupted_before_the_commit_leaves_nothing' \
            crates/base/src/store/native_purge_tests.rs "every engine row as before the purge" MPC_NATIVE_PLANT=purge-split-after-kit-rows \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_marker_before_rewrites plant marker-before-rewrites \
            'k2-mpc-base/store::native_purge_tests::purge_writes_in_the_ruled_order' \
            crates/base/src/store/native_purge_tests.rs "the purge's writes in the required order" MPC_NATIVE_PLANT=marker-before-rewrites \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_native_rows_redacted plant native-rows-redacted \
            'k2-mpc-base/store::native_purge_tests::purge_doc_counts_native_log_rows_and_writes_no_snapshot' \
            crates/base/src/store/native_purge_tests.rs "every native log row counted" MPC_NATIVE_PLANT=native-rows-redacted \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_native_snapshot_written plant native-snapshot-written \
            'k2-mpc-base/store::native_purge_tests::purge_doc_counts_native_log_rows_and_writes_no_snapshot' \
            crates/base/src/store/native_purge_tests.rs "no state snapshot for a native doc" MPC_NATIVE_PLANT=native-snapshot-written \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_open_check_skipped plant open-check-skipped \
            'k2-mpc-base/store::native_purge_tests::purge_of_a_doc_open_elsewhere_is_refused' \
            crates/base/src/store/native_purge_tests.rs "refused while another instance holds the doc" MPC_NATIVE_PLANT=open-check-skipped \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_cut_keeps_old_rows plant cut-keeps-old-rows \
            'k2-mpc-base/store::native_cut_tests::cut_switches_to_one_new_generation' \
            crates/base/src/store/native_cut_tests.rs "the old generation's rows are gone" MPC_NATIVE_PLANT=cut-keeps-old-rows \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_cut_keeps_stray_rows plant cut-keeps-stray-rows \
            'k2-mpc-base/store::native_cut_tests::a_cut_clears_rows_left_at_its_new_generations_place' \
            crates/base/src/store/native_cut_tests.rs "the new generation is the cut's records alone" MPC_NATIVE_PLANT=cut-keeps-stray-rows \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_cut_split_after_new_records plant cut-split-after-new-records \
            'k2-mpc-base/store::native_cut_tests::cut_interrupted_leaves_the_old_generation' \
            crates/base/src/store/native_cut_tests.rs "no row of the new generation" MPC_NATIVE_PLANT=cut-split-after-new-records \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_cut_drops_kit_rows plant cut-drops-kit-rows \
            'k2-mpc-base/store::native_cut_tests::a_cut_keeps_what_undo_reads' \
            crates/base/src/store/native_cut_tests.rs "the kit's log rows stay" MPC_NATIVE_PLANT=cut-drops-kit-rows \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_trim_drops_newest plant trim-drops-newest \
            'k2-mpc-base/store::native_cut_tests::a_native_cut_trims_the_kit_log_to_its_newest_rows' \
            crates/base/src/store/native_cut_tests.rs "the cut keeps the newest" MPC_NATIVE_PLANT=trim-drops-newest \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_cut_drops_writer plant cut-drops-writer \
            'k2-mpc-base/store::native_cut_tests::open_after_a_cut_is_checkpoint_and_tail' \
            crates/base/src/store/native_cut_tests.rs "the new generation keeps the writer's config" MPC_NATIVE_PLANT=cut-drops-writer \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_cut_open_check_skipped plant cut-open-check-skipped \
            'k2-mpc-base/store::native_cut_tests::cut_of_a_doc_open_elsewhere_is_refused' \
            crates/base/src/store/native_cut_tests.rs "a cut of a doc open elsewhere is refused" MPC_NATIVE_PLANT=cut-open-check-skipped \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_gens_mac_unchecked plant gens-mac-unchecked \
            'k2-mpc-base/store::native_cut_tests::a_flipped_generation_row_is_refused_or_reads_the_same' \
            crates/base/src/store/native_cut_tests.rs "every flip is refused at the open or the row's" MPC_NATIVE_PLANT=gens-mac-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_cut_tests::a_flipped_generation_row_is_refused_or_reads_the_same
          timed plant_native_gens_cross_check_skipped plant gens-cross-check-skipped \
            'k2-mpc-base/store::native_cut_tests::a_generation_row_unlike_its_records_is_refused' \
            crates/base/src/store/native_cut_tests.rs "is refused" MPC_NATIVE_PLANT=gens-cross-check-skipped \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_native_native_stamp_not_owned plant native-stamp-not-owned \
            'k2-mpc-base/store::native_doc_tests::a_native_doc_is_deleted_under_the_native_engine' \
            crates/base/src/store/native_doc_tests.rs "the store deletes a native doc" MPC_NATIVE_PLANT=native-stamp-not-owned \
            -- tests -p k2-mpc-base --features native --lib store::native_doc_tests
          timed plant_adapter_load_with_build_limits plant load-with-build-limits \
            'k2-mpc-base/store::native_tests::load_uses_writer_limits' \
            crates/base/src/store/native_tests.rs "the load used the stored writer's limits" MPC_ADAPTER_PLANT=load-with-build-limits \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_adapter_writer_drops_field plant writer-drops-field \
            'k2-mpc-base/store::native_tests::writer_config_round_trips' \
            crates/base/src/store/native_tests.rs "the config round-trips" MPC_ADAPTER_PLANT=writer-drops-field \
            -- tests -p k2-mpc-base --features native --lib store::native_tests
          timed plant_adapter_overlay_ignored plant overlay-ignored \
            'k2-mpc-base/store::native_purge_tests::purge_rewrites_read_from_the_overlay_before_the_commit' \
            crates/base/src/store/native_purge_tests.rs "reads as its new bytes before the commit" MPC_ADAPTER_PLANT=overlay-ignored \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_adapter_cut_drops_s_record plant cut-drops-s-record \
            'k2-mpc-base/store::native_cut_tests::cut_keeps_its_s_record' \
            crates/base/src/store/native_cut_tests.rs "the cut keeps its S record after the checkpoint" MPC_ADAPTER_PLANT=cut-drops-s-record \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_cut_ignores_pending plant cut-ignores-pending \
            'k2-mpc-base/store::native_cut_tests::cut_with_pending_changes_is_refused' \
            crates/base/src/store/native_cut_tests.rs "a cut with a change pending is refused" MPC_ADAPTER_PLANT=cut-ignores-pending \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_new_store_uncut plant new-store-uncut \
            'k2-mpc-base/store::native_cut_tests::every_new_stored_doc_starts_cut' \
            crates/base/src/store/native_cut_tests.rs "the store begins as a cut" MPC_ADAPTER_PLANT=new-store-uncut \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_purge_leaves_deleted plant purge-leaves-deleted \
            'k2-mpc-base/session::native_beta_tests::an_owners_purge_erases_a_native_docs_history' \
            crates/base/src/session/native_beta_tests.rs "no record of the doc holds the deleted text" MPC_ADAPTER_PLANT=purge-leaves-deleted \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::an_owners_purge_erases_a_native_docs_history
          timed plant_adapter_cadence_off plant cadence-off \
            'k2-mpc-base/store::native_cut_tests::cadence_keeps_doc_bytes_within_the_budget' \
            crates/base/src/store/native_cut_tests.rs "the doc's bytes within the budget after change" MPC_ADAPTER_PLANT=cadence-off \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_threshold_without_floor plant threshold-without-floor \
            'k2-mpc-base/store::native_cut_tests::cadence_cuts_at_its_threshold' \
            crates/base/src/store/native_cut_tests.rs "the threshold at" MPC_ADAPTER_PLANT=threshold-without-floor \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_hard_trigger_off plant hard-trigger-off \
            'k2-mpc-base/store::native_cut_tests::hard_trigger_cuts_at_the_next_step' \
            crates/base/src/store/native_cut_tests.rs "the doc past its budget is due forced" MPC_ADAPTER_PLANT=hard-trigger-off \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_live_cut_of_uncut_store plant live-cut-of-uncut-store \
            'k2-mpc-base/store::native_cut_tests::large_uncut_store_is_cut_at_idle' \
            crates/base/src/store/native_cut_tests.rs "a large uncut store is left to the idle slot" MPC_ADAPTER_PLANT=live-cut-of-uncut-store \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_no_cut_on_unload plant no-cut-on-unload \
            'k2-mpc-base/store::native_cut_tests::clean_unload_cuts' \
            crates/base/src/store/native_cut_tests.rs "a clean unload cuts" MPC_ADAPTER_PLANT=no-cut-on-unload \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_read_per_record plant read-per-record \
            'k2-mpc-base/store::native_cut_tests::an_open_and_a_cut_each_read_in_one_transaction' \
            crates/base/src/store/native_cut_tests.rs "an open reads its store in one read transaction" MPC_ADAPTER_PLANT=read-per-record \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_adapter_cut_skips_s_owner_check plant cut-skips-s-owner-check \
            'k2-mpc-base/store::native_cut_tests::cut_asserts_the_host_owns_s' \
            crates/base/src/store/native_cut_tests.rs "a cut on a doc whose S the sync layer owns trips" MPC_ADAPTER_PLANT=cut-skips-s-owner-check \
            -- tests -p k2-mpc-base --features native --lib -E "$NC"
          timed plant_format_native_unchecked plant native-unchecked \
            'k2-mpc-base/store::features_tests::format_8_native_without_an_engine_store_is_refused
             k2-mpc-base/store::native_tests::format8_native_bit_matches_record0' \
            crates/base/src/store/ "row" MPC_FORMAT_PLANT=native-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::features_tests store::native_tests
          timed control_native_absent control native-absent -- tests -p k2-mpc-base --lib store::features_tests store::native_absent_tests
          timed plant_format_format_7_read_only plant format-7-read-only \
            'k2-mpc-base/store::features_tests::format_7_is_refused_as_never_written' \
            crates/base/src/store/features_tests.rs "refused at open as never written" MPC_FORMAT_PLANT=format-7-read-only \
            -- tests -p k2-mpc-base --lib store::features_tests
          timed plant_format_unknown_feature_ignored plant unknown-feature-ignored \
            'k2-mpc-base/store::features_tests::format_8_unknown_feature_is_refused_by_name' \
            crates/base/src/store/features_tests.rs "an unknown feature bit beside chunked is refused" MPC_FORMAT_PLANT=unknown-feature-ignored \
            -- tests -p k2-mpc-base --lib store::features_tests
          timed plant_format_native_store_refused_whole plant native-store-refused-whole \
            'k2-mpc-base/store::native_absent_tests::a_native_doc_is_refused_per_doc_and_the_store_opens' \
            crates/base/src/store/native_absent_tests.rs "a store holding a native doc opens here" MPC_FORMAT_PLANT=native-store-refused-whole \
            -- tests -p k2-mpc-base --lib store::native_absent_tests
          timed plant_format_native_tables_dropped plant native-tables-dropped \
            'k2-mpc-base/store::native_absent_tests::a_rewrite_and_a_purge_copy_the_native_tables_through' \
            crates/base/src/store/native_absent_tests.rs "the rewrites copied the native doc's rows through" MPC_FORMAT_PLANT=native-tables-dropped \
            -- tests -p k2-mpc-base --lib store::native_absent_tests
          # what a text edit works out from its own lines, and the live text's index (MPC_BETA_PLANT,
          # the kit's lib): a break typed last read as the next line's; the widening's window cut at the
          # hunk; a character outside the BMP counted as one UTF-16 unit; a deleted line break left in
          # its block (the debug check every edited text passes); every count read from the text's
          # start, the index left out (the same answers); a line starting at the break before it; the line
          # after the last break left out of the count
          timed control_text_lines control text-lines -- tests -p k2-mpc-base --features native --lib session::line_work_tests session::text_index_tests
          timed plant_edited_span_takes_next_line plant edited-span-takes-next-line \
            'k2-mpc-base/session::line_work_tests::the_edited_span_is_the_whole_texts' \
            crates/base/src/session/line_work_tests.rs "row: the span of lines" MPC_BETA_PLANT=edited-span-takes-next-line \
            -- tests -p k2-mpc-base --features native --lib session::line_work_tests
          timed plant_widening_window_starts_at_hunk plant widening-window-starts-at-hunk \
            'k2-mpc-base/session::line_work_tests::the_widening_is_the_whole_texts' \
            crates/base/src/session/line_work_tests.rs "row: the widened hunks" MPC_BETA_PLANT=widening-window-starts-at-hunk \
            -- tests -p k2-mpc-base --features native --lib session::line_work_tests
          timed plant_utf16_counts_scalars plant utf16-counts-scalars \
            'k2-mpc-base/session::line_work_tests::the_index_gives_the_whole_texts_counts' \
            crates/base/src/session/line_work_tests.rs "row: the UTF-16 units before" MPC_BETA_PLANT=utf16-counts-scalars \
            -- tests -p k2-mpc-base --features native --lib session::line_work_tests
          timed plant_block_keeps_deleted plant block-keeps-deleted \
            'k2-mpc-base/session::line_work_tests::the_index_gives_the_whole_texts_counts
             k2-mpc-base/session::line_work_tests::the_lines_of_a_span_are_the_whole_texts' \
            crates/base/src/text/live.rs "index counts it" MPC_BETA_PLANT=block-keeps-deleted \
            -- tests -p k2-mpc-base --features native --lib session::line_work_tests
          timed plant_line_starts_at_its_break plant line-starts-at-its-break \
            'k2-mpc-base/session::line_work_tests::the_lines_of_a_span_are_the_whole_texts' \
            crates/base/src/session/line_work_tests.rs "row: the bytes of lines" MPC_BETA_PLANT=line-starts-at-its-break \
            -- tests -p k2-mpc-base --features native --lib session::line_work_tests
          timed plant_line_count_drops_the_last plant line-count-drops-the-last \
            'k2-mpc-base/session::text_index_tests::an_agents_edit_saves_a_version_first_at_the_same_size' \
            crates/base/src/session/text_index_tests.rs "10% the limit" MPC_BETA_PLANT=line-count-drops-the-last \
            -- tests -p k2-mpc-base --features native --lib session::text_index_tests
          timed plant_agent_version_by_lines_only plant agent-version-by-lines-only \
            'k2-mpc-base/session::text_index_tests::an_agents_small_edits_of_one_huge_line_save_no_version
             k2-mpc-base/session::text_index_tests::an_agents_small_edit_beside_one_huge_line_saves_no_version
             k2-mpc-base/session::text_index_tests::an_agents_edit_saves_a_version_first_at_each_limit
             k2-mpc-base/session::text_index_tests::a_one_line_edit_reads_as_much_of_any_text' \
            crates/base/src/session/text_index_tests.rs "row: native=" MPC_BETA_PLANT=agent-version-by-lines-only \
            -- tests -p k2-mpc-base --features native --lib session::text_index_tests
          timed plant_agent_version_misses_most_of_it plant agent-version-misses-most-of-it \
            'k2-mpc-base/session::text_index_tests::an_agents_edit_saves_a_version_first_at_each_limit' \
            crates/base/src/session/text_index_tests.rs "row: native=" MPC_BETA_PLANT=agent-version-misses-most-of-it \
            -- tests -p k2-mpc-base --features native --lib session::text_index_tests
          timed plant_counts_from_the_top plant counts-from-the-top \
            'k2-mpc-base/session::text_index_tests::a_one_line_edit_reads_as_much_of_any_text' \
            crates/base/src/session/text_index_tests.rs "bytes of text" MPC_BETA_PLANT=counts-from-the-top \
            -- tests -p k2-mpc-base --features native --lib session::text_index_tests
          # whose a word is after a change in it (MPC_BETA_PLANT, the kit's lib): the limit on how far a
          # change looks for its word's border left out, so a file without spaces is one person's
          timed control_word_author control word-author -- tests -p k2-mpc-base --features native --lib session::word_author_tests
          timed plant_word_reach_unbounded plant word-reach-unbounded \
            'k2-mpc-base/session::word_author_tests::a_character_typed_in_a_file_without_spaces_is_one_character
             k2-mpc-base/session::word_author_tests::a_whole_text_written_with_one_change_is_that_change
             k2-mpc-base/session::word_author_tests::undo_in_a_word_past_the_limit_never_takes_anothers_text
             k2-mpc-base/session::word_author_tests::a_word_is_taken_whole_up_to_the_limit
             k2-mpc-base/session::word_author_tests::words_under_the_limit_keep_the_old_rule' \
            crates/base/src/session/word_author_tests.rs "row: " MPC_BETA_PLANT=word-reach-unbounded \
            -- tests -p k2-mpc-base --features native --lib session::word_author_tests
          # who wrote a word, read by the writer's owner alone (the helper as it was): where everybody
          # shares (cap 1) nobody owns the writer, so the text is nobody's. Over its named rows
          # alone; the file-without-spaces row at "ann's file is hers", which at cap 1 is a row
          timed plant_authors_by_the_writer plant authors-by-the-writer \
            'k2-mpc-base/session::word_author_tests::a_whole_text_written_with_one_change_is_that_change
             k2-mpc-base/session::word_author_tests::undo_in_a_word_past_the_limit_never_takes_anothers_text
             k2-mpc-base/session::word_author_tests::a_word_is_taken_whole_up_to_the_limit
             k2-mpc-base/session::word_author_tests::a_character_typed_in_a_file_without_spaces_is_one_character' \
            crates/base/src/session/word_author_tests.rs "row: native=false cap=1" MPC_BETA_PLANT=authors-by-the-writer \
            -- tests -p k2-mpc-base --features native --lib session::word_author_tests::a_whole_text_written_with_one_change_is_that_change \
               session::word_author_tests::undo_in_a_word_past_the_limit_never_takes_anothers_text session::word_author_tests::a_word_is_taken_whole_up_to_the_limit \
               session::word_author_tests::a_character_typed_in_a_file_without_spaces_is_one_character
          # which versions retention keeps (MPC_BETA_PLANT, the kit's lib): each plant alone over
          # the one row named for its rule, which fails at a row assert (its message holds
          # "row: "); the control runs every row (session/versions_kept_tests.rs,
          # store/thin_tests.rs, store/names.rs)
          kept() { plant "$1" "k2-mpc-base/session::versions_kept_tests::$2" crates/base/src/session/versions_kept_tests.rs "row: " "MPC_BETA_PLANT=$1" -- tests -p k2-mpc-base --lib "session::versions_kept_tests::$2"; }
          thin() { plant "$1" "k2-mpc-base/store::thin_tests::$2" crates/base/src/store/thin_tests.rs "row: " "MPC_BETA_PLANT=$1" -- tests -p k2-mpc-base --lib "store::thin_tests::$2"; }
          timed control_versions_kept control versions-kept -- tests -p k2-mpc-base --lib session::versions_kept_tests store::thin_tests store::names::tests
          # the order: oldest first, as it was; the last before another author; a clock ahead; the
          # oldest left where the original is gone; small ones put back; the pass's bound
          timed plant_versions_oldest_first kept versions-oldest-first a_busy_day_keeps_last_month
          timed plant_authors_not_seen thin authors-not-seen the_last_version_before_another_author_stays
          timed plant_handovers_kept_outright thin handovers-kept-outright taking_turns_gains_nothing
          timed plant_future_not_now thin future-not-now a_clock_that_ran_ahead_takes_no_place
          timed plant_oldest_not_last thin oldest-not-last without_its_original_a_doc_keeps_its_oldest
          timed plant_small_not_put_back thin small-not-put-back small_versions_that_still_fit_go_back
          timed plant_pass_unbounded thin pass-unbounded a_pass_removes_a_bounded_number
          # what is never thinned
          timed plant_newest_not_kept thin newest-not-kept what_is_never_thinned_takes_no_place
          timed plant_names_counted kept names-counted names_never_push_out_the_newest
          timed plant_outside_save_not_kept kept outside-save-not-kept the_states_around_the_last_outside_save_stay
          timed plant_note_versions_not_passed kept note-versions-not-passed a_waiting_notes_version_stays
          timed plant_opened_not_kept kept opened-not-kept the_version_an_app_opened_stays
          timed plant_restores_not_kept kept restores-not-kept the_state_before_a_restore_stays
          # who gave a name
          timed plant_name_forgets_purge kept name-forgets-purge a_name_keeps_what_a_purge_cut
          timed plant_program_names_all_kept kept program-names-all-kept programs_names_past_a_hundred_compete
          timed plant_program_name_not_noted kept program-name-not-noted programs_names_past_a_hundred_compete
          timed plant_persons_name_unguarded kept persons-name-unguarded a_name_a_person_gave_is_a_persons_to_change
          # a minute with nothing to go
          timed plant_tick_looks_anyway kept tick-looks-anyway a_minute_with_nothing_to_go_reads_nothing
          timed plant_quiet_not_remembered kept quiet-not-remembered a_minute_with_nothing_to_go_reads_nothing
          timed plant_quiet_not_forgotten kept quiet-not-forgotten a_quiet_doc_is_read_again_when_something_moved
          # a doc's original version (session/original_tests.rs): removed and counted as any other, or
          # without the name older kits keep it by
          timed control_original control original -- tests -p k2-mpc-base --lib session::original_tests store::tests::retention_names_an_original_that_has_no_name store::thin_tests::thinning_leaves_the_original_out
          timed plant_original_not_kept plant original-not-kept \
            'k2-mpc-base/session::original_tests::the_original_outlives_every_other_version
             k2-mpc-base/store::thin_tests::thinning_leaves_the_original_out | crates/base/src/store/thin_tests.rs | row: ' \
            crates/base/src/session/original_tests.rs "row: " MPC_BETA_PLANT=original-not-kept \
            -- tests -p k2-mpc-base --lib session::original_tests store::thin_tests::thinning_leaves_the_original_out
          timed plant_purge_takes_the_kits_name plant purge-takes-the-kits-name \
            'k2-mpc-base/session::original_tests::a_purge_by_text_leaves_the_kits_name' \
            crates/base/src/session/original_tests.rs "the kit's name stays" MPC_BETA_PLANT=purge-takes-the-kits-name \
            -- tests -p k2-mpc-base --lib session::original_tests::a_purge_by_text_leaves_the_kits_name
          timed plant_original_unnamed plant original-unnamed \
            'k2-mpc-base/store::tests::retention_names_an_original_that_has_no_name' \
            crates/base/src/store/tests.rs "row: " MPC_BETA_PLANT=original-unnamed \
            -- tests -p k2-mpc-base --lib store::tests::retention_names_an_original_that_has_no_name
          # who wrote each version, kept beside it (MPC_BETA_PLANT, the kit's lib): stored without; text
          # put back given to who put it back; a writer several people wrote under taken for nobody's; a
          # removed person left in the list of people; and the names they gave versions left
          timed control_version_authors control version-authors -- tests -p k2-mpc-base --features native --lib session::version_author_tests store::version_authors::tests
          timed plant_version_without_authors plant version-without-authors \
            'k2-mpc-base/session::version_author_tests::every_version_knows_who_wrote_it' \
            crates/base/src/session/version_author_tests.rs "row: " MPC_BETA_PLANT=version-without-authors \
            -- tests -p k2-mpc-base --features native --lib session::version_author_tests::every_version_knows_who_wrote_it
          timed plant_version_authors_by_restorer plant version-authors-by-restorer \
            'k2-mpc-base/session::version_author_tests::text_put_back_stays_its_first_writers' \
            crates/base/src/session/version_author_tests.rs "ann's still" MPC_BETA_PLANT=version-authors-by-restorer \
            -- tests -p k2-mpc-base --features native --lib session::version_author_tests::text_put_back_stays_its_first_writers
          timed plant_version_authors_by_owner_alone plant version-authors-by-owner-alone \
            'k2-mpc-base/session::version_author_tests::shared_text_is_told_apart_by_its_changes
             k2-mpc-base/session::version_author_tests::text_under_the_shared_writer_is_told_apart_by_its_changes' \
            crates/base/src/session/version_author_tests.rs "each their own" MPC_BETA_PLANT=version-authors-by-owner-alone \
            -- tests -p k2-mpc-base --features native --lib session::version_author_tests::shared_text_is_told_apart_by_its_changes \
               session::version_author_tests::text_under_the_shared_writer_is_told_apart_by_its_changes
          timed plant_version_people_keep_the_name plant version-people-keep-the-name \
            'k2-mpc-base/session::version_author_tests::a_removed_person_is_the_pseudonym_in_every_version' \
            crates/base/src/session/version_author_tests.rs "the first" MPC_BETA_PLANT=version-people-keep-the-name \
            -- tests -p k2-mpc-base --features native --lib session::version_author_tests::a_removed_person_is_the_pseudonym_in_every_version
          timed plant_erasure_keeps_names_given plant erasure-keeps-names-given \
            'k2-mpc-base/session::version_author_tests::a_removed_persons_names_for_versions_go
             k2-mpc-base/session::version_author_tests::a_removed_persons_names_for_file_versions_go' \
            crates/base/src/session/version_author_tests.rs "row: " MPC_BETA_PLANT=erasure-keeps-names-given \
            -- tests -p k2-mpc-base --features native --lib session::version_author_tests::a_removed_persons_names
          # the history details' first row written without its required feature, which an older kit
          # would then open (MPC_BETA_PLANT, the kit's lib)
          timed plant_history_details_unstamped plant history-details-unstamped \
            'k2-mpc-base/store::version_authors::tests::the_first_row_stamps_the_bit_and_the_bit_keeps_them' \
            crates/base/src/store/version_authors.rs "stamped" MPC_BETA_PLANT=history-details-unstamped \
            -- tests -p k2-mpc-base --features native --lib store::version_authors::tests::the_first_row_stamps_the_bit_and_the_bit_keeps_them
          # what a whole-history purge leaves for the owner beyond the text (MPC_BETA_PLANT, the kit's
          # integration tests): a promoted doc's comments kept as the text purge leaves them; a
          # conflict copy somebody opened as a document deleted underneath it
          timed control_plain_file_comments control plain-file-comments -- tests -p k2-mpc-base --test promote a_history_purge_empties_a_promoted_docs_comments
          timed plant_purge_keeps_plain_file_comments plant purge-keeps-plain-file-comments \
            'k2-mpc-base::promote/a_history_purge_empties_a_promoted_docs_comments' \
            crates/base/tests/promote.rs "row: no body, author or name of the comments is left" MPC_BETA_PLANT=purge-keeps-plain-file-comments \
            -- tests -p k2-mpc-base --test promote a_history_purge_empties_a_promoted_docs_comments
          timed control_copy_documents control copy-documents -- tests -p k2-mpc-base --test keyed_live a_conflict_copy_that_is_a_document_stays
          timed plant_purge_deletes_copy_documents plant purge-deletes-copy-documents \
            'k2-mpc-base::keyed_live/a_conflict_copy_that_is_a_document_stays' \
            crates/base/tests/keyed_live.rs "row: the copy that is a document stays" MPC_BETA_PLANT=purge-deletes-copy-documents \
            -- tests -p k2-mpc-base --test keyed_live a_conflict_copy_that_is_a_document_stays
          timed control_copy_lookup control copy-lookup -- tests -p k2-mpc-base --test keyed_live a_copy_the_store_cant_tell_about_after_the_commit_stays_and_the_purge_finishes
          timed plant_copy_lookup_stops_the_purge plant copy-lookup-stops-the-purge \
            'k2-mpc-base::keyed_live/a_copy_the_store_cant_tell_about_after_the_commit_stays_and_the_purge_finishes' \
            crates/base/tests/keyed_live.rs "row: the purge answers Ok after its commit" MPC_BETA_PLANT=copy-lookup-stops-the-purge \
            -- tests -p k2-mpc-base --test keyed_live a_copy_the_store_cant_tell_about_after_the_commit_stays_and_the_purge_finishes
          # changes waiting for a yes or no at a purge (MPC_BETA_PLANT, the kit's lib): their record
          # taken whole; the answers saying nothing; the door left open; the token unchecked; a token
          # over how many wait instead of which
          timed control_purge_waiting control purge-waiting -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_purge_takes_waiting_whole plant purge-takes-waiting-whole \
            'k2-mpc-base/session::purge_waiting_tests::a_history_purge_keeps_what_a_waiting_change_wrote | crates/base/src/session/purge_waiting_tests.rs | the waiting change keeps what the agent wrote
             k2-mpc-base/session::purge_waiting_tests::a_no_after_the_purge_says_the_replaced_text_went | crates/base/src/session/purge_waiting_tests.rs | the question says the replaced text went
             k2-mpc-base/session::purge_waiting_tests::a_waiting_change_that_only_deleted_says_a_no_only_closes_it | crates/base/src/session/purge_waiting_tests.rs | the no says there is nothing to put back
             k2-mpc-base/session::purge_waiting_tests::a_text_purge_takes_the_replaced_side_of_a_waiting_change | crates/base/src/session/purge_waiting_tests.rs | what the agent wrote stays' \
            crates/base/src/session/purge_waiting_tests.rs "row: " MPC_BETA_PLANT=purge-takes-waiting-whole \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_waiting_no_says_nothing plant waiting-no-says-nothing \
            'k2-mpc-base/session::purge_waiting_tests::a_no_after_the_purge_says_the_replaced_text_went | crates/base/src/session/purge_waiting_tests.rs | the question says the replaced text went
             k2-mpc-base/session::purge_waiting_tests::a_waiting_change_that_only_deleted_says_a_no_only_closes_it | crates/base/src/session/purge_waiting_tests.rs | the no says there is nothing to put back' \
            crates/base/src/session/purge_waiting_tests.rs "row: " MPC_BETA_PLANT=waiting-no-says-nothing \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_purge_door_open plant purge-door-open \
            'k2-mpc-base/session::purge_waiting_tests::the_door_refuses_without_the_word_to_go_ahead | crates/base/src/session/purge_waiting_tests.rs | refused at the door
             k2-mpc-base/session::purge_waiting_tests::a_text_purge_takes_the_replaced_side_of_a_waiting_change | crates/base/src/session/purge_waiting_tests.rs | the door' \
            crates/base/src/session/purge_waiting_tests.rs "row: " MPC_BETA_PLANT=purge-door-open \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_erasure_leaves_their_waiting_open plant erasure-leaves-their-waiting-open \
            'k2-mpc-base/session::purge_waiting_tests::a_removal_goes_ahead_and_closes_the_persons_own_waiting_changes' \
            crates/base/src/session/purge_waiting_tests.rs "closed their waiting change" MPC_BETA_PLANT=erasure-leaves-their-waiting-open \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_revert_keeps_empty_piece plant revert-keeps-empty-piece \
            'k2-mpc-base/session::purge_waiting_tests::a_waiting_change_that_only_deleted_says_a_no_only_closes_it' \
            crates/base/src/session/purge_waiting_tests.rs "row: the revert of a change that only deleted says it was erased" MPC_BETA_PLANT=revert-keeps-empty-piece \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_purge_token_unchecked plant purge-token-unchecked \
            'k2-mpc-base/session::purge_waiting_tests::the_token_covers_the_set_of_waiting_changes' \
            crates/base/src/session/purge_waiting_tests.rs "refused to look again" MPC_BETA_PLANT=purge-token-unchecked \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          timed plant_purge_token_by_count plant purge-token-by-count \
            'k2-mpc-base/session::purge_waiting_tests::the_token_covers_the_set_of_waiting_changes' \
            crates/base/src/session/purge_waiting_tests.rs "same count: refused to look again" MPC_BETA_PLANT=purge-token-by-count \
            -- tests -p k2-mpc-base --features native --lib session::purge_waiting_tests
          # the walk back by character (MPC_BETA_PLANT, the kit's lib; the timing row left out): the
          # marks lost; a blanked character fitting nothing; versions cut by the string search alone;
          # no read-back; a read-back that keeps finding left standing; a version without authors
          # taken as clean; the places of a change's later hunks not moved by the undo of an earlier one
          timed control_walk control walk -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_and_remove_trims plant and-remove-trims \
            'k2-mpc-base/session::walk_tests::a_text_removed_with_its_line_break_takes_the_line_break' \
            crates/base/src/session/walk_tests.rs "row: and_remove takes the text asked" MPC_BETA_PLANT=and-remove-trims \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_text_removed_with_its_line_break_takes_the_line_break
          timed plant_walk_cuts_inside_characters plant walk-cuts-inside-characters \
            'k2-mpc-base/session::live::walk::tests::a_cut_is_widened_to_whole_characters
             k2-mpc-base/session::walk_pieces_tests::a_piece_starting_inside_a_character_is_cut_at_whole_characters | crates/base/src/session/walk_pieces_tests.rs | row: the purge cuts at whole characters' \
            crates/base/src/session/live/walk.rs "row: the spans are widened to whole characters" MPC_BETA_PLANT=walk-cuts-inside-characters \
            -- tests -p k2-mpc-base --features native --lib session::live::walk::tests session::walk_tests::a_multi_byte_text_is_never_cut_inside_a_character session::walk_pieces_tests::a_piece_starting_inside_a_character_is_cut_at_whole_characters
          timed plant_walk_marks_dropped plant walk-marks-dropped \
            'k2-mpc-base/session::walk_tests::a_purged_text_is_gone_whatever_pieces_it_was_written_in | crates/base/src/session/walk_tests.rs | the first pass found it all
             k2-mpc-base/session::walk_tests::a_removed_persons_text_is_gone_whatever_pieces | crates/base/src/session/walk_tests.rs | what still shows theirs
             k2-mpc-base/session::walk_tests::the_changes_that_wrote_it_take_it_everywhere | crates/base/src/session/walk_tests.rs | what still shows it' \
            crates/base/src/session/walk_tests.rs "row: " MPC_BETA_PLANT=walk-marks-dropped \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_blank_fits_nothing plant walk-blank-fits-nothing \
            'k2-mpc-base/session::walk_tests::a_text_partly_blanked_by_an_earlier_purge_is_still_found' \
            crates/base/src/session/walk_tests.rs "what still shows a piece of it" MPC_BETA_PLANT=walk-blank-fits-nothing \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_versions_by_string plant walk-versions-by-string \
            'k2-mpc-base/session::walk_tests::a_purged_text_is_gone_whatever_pieces_it_was_written_in | crates/base/src/session/walk_tests.rs | the first pass found it all
             k2-mpc-base/session::walk_tests::a_version_the_walk_cant_line_up_is_searched_and_told | crates/base/src/session/walk_tests.rs | told
             k2-mpc-base/session::walk_tests::the_changes_that_wrote_it_take_it_everywhere | crates/base/src/session/walk_tests.rs | what still shows it' \
            crates/base/src/session/walk_tests.rs "row: " MPC_BETA_PLANT=walk-versions-by-string \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_read_back_skipped plant walk-read-back-skipped \
            'k2-mpc-base/session::walk_tests::a_read_back_that_keeps_finding_takes_the_whole_history | crates/base/src/session/walk_tests.rs | went wider
             k2-mpc-base/session::walk_tests::a_version_the_walk_cant_line_up_is_searched_and_told | crates/base/src/session/walk_tests.rs | the version'"'"'s own text' \
            crates/base/src/session/walk_tests.rs "row: " MPC_BETA_PLANT=walk-read-back-skipped \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_stays_narrow plant walk-stays-narrow \
            'k2-mpc-base/session::walk_tests::a_read_back_that_keeps_finding_takes_the_whole_history' \
            crates/base/src/session/walk_tests.rs "went wider" MPC_BETA_PLANT=walk-stays-narrow \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_wider_for_live_copies plant walk-wider-for-live-copies \
            'k2-mpc-base/session::walk_tests::a_copy_split_in_the_document_is_told_and_takes_no_history' \
            crates/base/src/session/walk_tests.rs "takes no history" MPC_BETA_PLANT=walk-wider-for-live-copies \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_unknown_authors_clean plant walk-unknown-authors-clean \
            'k2-mpc-base/session::walk_tests::versions_are_cut_by_their_authors_and_one_without_is_searched_and_told' \
            crates/base/src/session/walk_tests.rs "told" MPC_BETA_PLANT=walk-unknown-authors-clean \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          timed plant_walk_made_ranges_stale plant walk-made-ranges-stale \
            'k2-mpc-base/session::walk_tests::a_change_of_two_hunks_is_looked_at_where_each_was_made' \
            crates/base/src/session/walk_tests.rs "what still shows it" MPC_BETA_PLANT=walk-made-ranges-stale \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_change_of_two_hunks_is_looked_at_where_each_was_made
          timed plant_walk_unchecked_untold plant walk-unchecked-untold \
            'k2-mpc-base/session::walk_tests::a_version_the_walk_cant_line_up_is_searched_and_told' \
            crates/base/src/session/walk_tests.rs "told" MPC_BETA_PLANT=walk-unchecked-untold \
            -- tests -p k2-mpc-base --features native --lib session::walk_tests::a_ session::walk_tests::the_changes session::walk_tests::versions_are session::walk_tests::the_walks_
          # pieces of a purged text in versions and records (MPC_BETA_PLANT, the kit's lib): versions
          # that tell the walk nothing; the versions cut before an agent's change left out of the walk;
          # the search by string cutting once; only the text as a whole looked for, not its pieces; a
          # piece's live characters marked too; a record that took a character of a live piece keeping it;
          # what a revert would put back left unread
          timed control_walk_pieces control walk-pieces -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_walk_versions_teach_nothing plant walk-versions-teach-nothing \
            'k2-mpc-base/session::walk_pieces_tests::no_piece_of_a_purged_text_survives_in_a_version' \
            crates/base/src/session/walk_pieces_tests.rs "row: what still shows a piece" MPC_BETA_PLANT=walk-versions-teach-nothing \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_walk_skips_agent_versions plant walk-skips-agent-versions \
            'k2-mpc-base/session::walk_pieces_tests::no_piece_of_a_purged_text_survives_in_a_version
             k2-mpc-base/session::walk_pieces_tests::no_piece_of_a_removed_persons_text_survives_in_a_version
             k2-mpc-base/session::walk_pieces_tests::a_piece_in_a_kept_version_is_cut_without_a_revert | crates/base/src/session/walk_pieces_tests.rs | row: what still keeps a piece' \
            crates/base/src/session/walk_pieces_tests.rs "row: what still shows a piece" MPC_BETA_PLANT=walk-skips-agent-versions \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_purge_cuts_once plant purge-cuts-once \
            'k2-mpc-base/session::walk_pieces_tests::a_version_holds_no_window_of_a_purged_text' \
            crates/base/src/session/walk_pieces_tests.rs "after the cut joined" MPC_BETA_PLANT=purge-cuts-once \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_walk_pieces_unmarked plant walk-pieces-unmarked \
            'k2-mpc-base/session::walk_pieces_tests::a_live_copy_beside_a_purged_piece_is_untouched | crates/base/src/session/walk_pieces_tests.rs | row: what still keeps a piece
             k2-mpc-base/session::walk_pieces_tests::a_piece_in_a_kept_version_is_cut_without_a_revert | crates/base/src/session/walk_pieces_tests.rs | row: what still keeps a piece
             k2-mpc-base/session::walk_pieces_tests::a_record_that_took_a_live_piece_of_a_purged_text_loses_it | crates/base/src/session/walk_pieces_tests.rs | row: what the record of the change that took it keeps' \
            crates/base/src/session/walk_pieces_tests.rs "row: what the revert puts back" MPC_BETA_PLANT=walk-pieces-unmarked \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_walk_pieces_mark_live plant walk-pieces-mark-live \
            'k2-mpc-base/session::walk_pieces_tests::a_live_copy_beside_a_purged_piece_is_untouched' \
            crates/base/src/session/walk_pieces_tests.rs "row: what is left of bob's change" MPC_BETA_PLANT=walk-pieces-mark-live \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_walk_pieces_took_live_kept plant walk-pieces-took-live-kept \
            'k2-mpc-base/session::walk_pieces_tests::a_record_that_took_a_live_piece_of_a_purged_text_loses_it' \
            crates/base/src/session/walk_pieces_tests.rs "row: what the record of the change that took it keeps" MPC_BETA_PLANT=walk-pieces-took-live-kept \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          timed plant_purge_put_back_unchecked plant purge-put-back-unchecked \
            'k2-mpc-base/session::walk_pieces_tests::no_revert_makes_a_piece_of_a_purged_text_again
             k2-mpc-base/session::walk_pieces_tests::the_put_back_rule_reads_in_proportion_to_the_records | crates/base/src/session/walk_pieces_tests.rs | control: the rule read something' \
            crates/base/src/session/walk_pieces_tests.rs "row: what the revert puts back" MPC_BETA_PLANT=purge-put-back-unchecked \
            -- tests -p k2-mpc-base --features native --lib session::walk_pieces_tests
          # words that are keys (MPC_BETA_PLANT, the kit's lib): a purge of the whole history that
          # skips the rebuild where the engine's state holds a deleted key's name; one that rebuilds
          # where nothing deleted is in the state; one that leaves the old provenance rows after a rebuild
          timed control_purge_keys control purge-keys -- tests -p k2-mpc-base --features native --lib session::purge_keys_tests
          timed plant_purge_keys_rebuild_skipped plant purge-keys-rebuild-skipped \
            'k2-mpc-base/session::purge_keys_tests::a_deleted_fields_name_goes_with_the_whole_history
             k2-mpc-base/session::purge_keys_tests::a_tab_from_before_the_rebuild_loads_the_doc_anew' \
            crates/base/src/session/purge_keys_tests.rs "reloads it" MPC_BETA_PLANT=purge-keys-rebuild-skipped \
            -- tests -p k2-mpc-base --features native --lib session::purge_keys_tests::a_
          # the overwritten value row can fail: a rewrite that leaves the old file (MPC_STORE_PLANT)
          timed plant_purge_keys_overwritten_left plant rewrite-leaves-erased-bytes \
            'k2-mpc-base/session::purge_keys_tests::an_overwritten_value_is_gone_from_the_store_file' \
            crates/base/src/session/purge_keys_tests.rs "row: the overwritten value is gone" MPC_STORE_PLANT=rewrite-leaves-erased-bytes \
            -- tests -p k2-mpc-base --features native --lib session::purge_keys_tests::an_overwritten_value_is_gone_from_the_store_file
          timed plant_purge_keys_old_provenance plant rebuild-keeps-old-provenance \
            'k2-mpc-base/session::purge_keys_tests::blame_after_a_rebuild_names_the_same_writers' \
            crates/base/src/session/purge_keys_tests.rs "row: blame after a rebuild" MPC_BETA_PLANT=rebuild-keeps-old-provenance \
            -- tests -p k2-mpc-base --features native --lib session::purge_keys_tests
          timed plant_purge_keys_rebuild_always plant purge-keys-rebuild-always \
            'k2-mpc-base/session::purge_keys_tests::a_doc_with_no_deleted_key_is_not_rebuilt' \
            crates/base/src/session/purge_keys_tests.rs "no reload line" MPC_BETA_PLANT=purge-keys-rebuild-always \
            -- tests -p k2-mpc-base --features native --lib session::purge_keys_tests
          # what a revert does with a promoted file's changes (MPC_BETA_PLANT, the kit's lib): the
          # record a second comparison of the texts; the check of stored records left out; and each of
          # the three signs the check goes by left out alone
          timed control_promoted_record control promoted-record -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          timed plant_promotion_records_second_diff plant promotion-records-second-diff \
            'k2-mpc-base/session::promoted_record_tests::a_promoted_change_is_reverted_as_the_line_it_was
             k2-mpc-base/session::promoted_record_tests::a_right_record_is_never_refused_as_a_wrong_one' \
            crates/base/src/session/promoted_record_tests.rs "row: " MPC_BETA_PLANT=promotion-records-second-diff \
            -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          timed plant_wrong_record_trusted plant wrong-record-trusted \
            'k2-mpc-base/session::promoted_record_tests::no_revert_goes_by_a_record_that_names_other_characters
             k2-mpc-base/session::promoted_record_tests::a_wrong_record_is_known_by_what_stands_what_went_later_and_who_made_it' \
            crates/base/src/session/promoted_record_tests.rs "row: " MPC_BETA_PLANT=wrong-record-trusted \
            -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          timed plant_record_standing_unasked plant record-standing-unasked \
            'k2-mpc-base/session::promoted_record_tests::no_revert_goes_by_a_record_that_names_other_characters
             k2-mpc-base/session::promoted_record_tests::a_wrong_record_is_known_by_what_stands_what_went_later_and_who_made_it' \
            crates/base/src/session/promoted_record_tests.rs "row: " MPC_BETA_PLANT=record-standing-unasked \
            -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          timed plant_record_deleted_again_unasked plant record-deleted-again-unasked \
            'k2-mpc-base/session::promoted_record_tests::no_revert_goes_by_a_record_that_names_other_characters
             k2-mpc-base/session::promoted_record_tests::a_wrong_record_is_known_by_what_stands_what_went_later_and_who_made_it' \
            crates/base/src/session/promoted_record_tests.rs "row: " MPC_BETA_PLANT=record-deleted-again-unasked \
            -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          timed plant_record_maker_unasked plant record-maker-unasked \
            'k2-mpc-base/session::promoted_record_tests::no_revert_goes_by_a_record_that_names_other_characters
             k2-mpc-base/session::promoted_record_tests::a_wrong_record_is_known_by_what_stands_what_went_later_and_who_made_it' \
            crates/base/src/session/promoted_record_tests.rs "row: " MPC_BETA_PLANT=record-maker-unasked \
            -- tests -p k2-mpc-base --features native --lib session::promoted_record_tests
          # what a purge leaves beside the content (MPC_BETA_PLANT, the kit's lib): the claims' notes
          # kept; the names given to versions kept at a purge of the whole history; the versions' exact
          # files kept at a person's removal, and none counted; the file type's settings kept in
          # versions a purge emptied
          timed control_purge_left control purge-left -- tests -p k2-mpc-base --features native --lib session::purge_left_tests
          timed plant_claim_notes_kept plant claim-notes-kept \
            'k2-mpc-base/session::purge_left_tests::a_history_purge_takes_every_claims_note
             k2-mpc-base/session::purge_left_tests::a_purge_by_text_takes_the_claims_notes_that_hold_it
             k2-mpc-base/session::purge_left_tests::a_persons_removal_takes_the_claims_notes_they_wrote' \
            crates/base/src/session/purge_left_tests.rs "row: " MPC_BETA_PLANT=claim-notes-kept \
            -- tests -p k2-mpc-base --features native --lib session::purge_left_tests
          timed plant_history_keeps_names plant history-keeps-names \
            'k2-mpc-base/session::purge_left_tests::a_history_purge_takes_every_name_given_to_a_version
             k2-mpc-base/session::purge_left_tests::a_history_purge_takes_the_names_a_promoted_files_versions_kept' \
            crates/base/src/session/purge_left_tests.rs "row: " MPC_BETA_PLANT=history-keeps-names \
            -- tests -p k2-mpc-base --features native --lib session::purge_left_tests
          timed plant_version_files_kept plant version-files-kept \
            'k2-mpc-base/session::purge_left_tests::a_history_purge_takes_every_versions_file_and_counts_them
             k2-mpc-base/session::purge_left_tests::a_persons_removal_takes_the_file_of_every_version_with_a_part_of_theirs' \
            crates/base/src/session/purge_left_tests.rs "row: " MPC_BETA_PLANT=version-files-kept \
            -- tests -p k2-mpc-base --features native --lib session::purge_left_tests
          timed plant_emptied_versions_keep_settings plant emptied-versions-keep-settings \
            'k2-mpc-base/session::purge_left_tests::a_history_purge_leaves_no_settings_in_an_emptied_version' \
            crates/base/src/session/purge_left_tests.rs "row: " MPC_BETA_PLANT=emptied-versions-keep-settings \
            -- tests -p k2-mpc-base --features native --lib session::purge_left_tests
          # Chinese and Japanese cut into words at blanks only: one typed character takes the paragraph
          timed plant_script_by_blanks plant script-by-blanks \
            k2-mpc-base/session::word_author_tests::a_character_typed_in_a_japanese_paragraph_is_one_character \
            crates/base/src/session/word_author_tests.rs "row: " MPC_BETA_PLANT=script-by-blanks \
            -- tests -p k2-mpc-base --features native --lib session::word_author_tests
          # what another program's save takes from a paragraph (MPC_BETA_PLANT, the kit's lib): the second
          # diff left out, so a paragraph changed at both ends is the file's; and its rule for short pieces
          # moved into the diff a merge is made from, so what a save decides changes
          timed control_save_author control save-author -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          timed plant_second_diff_left_out plant second-diff-left-out \
            'k2-mpc-base/session::save_author_tests::a_save_that_changes_both_ends_of_a_paragraph_leaves_its_middle
             k2-mpc-base/session::save_author_tests::a_deleted_blank_goes_with_the_word_before_it
             k2-mpc-base/session::save_author_tests::a_save_at_both_ends_of_a_japanese_paragraph_leaves_its_middle
             k2-mpc-base/session::save_author_tests::a_reflow_takes_the_words_beside_its_line_breaks
             k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_save_leaves_no_word_nobody_typed
             k2-mpc-base/session::save_author_tests::what_sits_on_the_words_a_save_left_stays_there
             k2-mpc-base/session::save_author_tests::a_deletion_is_answered_by_what_the_save_did
             k2-mpc-base/session::save_author_tests::a_reflow_asks_about_few_deletions
             k2-mpc-base/session::save_author_tests::an_edit_sent_again_after_a_reconnect_is_held_to_the_same_rule
             k2-mpc-base/session::save_author_tests::done_is_only_said_of_what_is_done
             k2-mpc-base/session::save_author_tests::a_keystroke_on_its_way_lands_in_the_words_a_save_left
             k2-mpc-base/session::save_author_tests::the_second_diff_has_one_limit_for_a_whole_save
             k2-mpc-base/session::save_author_tests::what_a_save_decides_is_the_same_with_the_second_diff_and_without
             k2-mpc-base/session::save_author_tests::what_is_left_of_a_deletion_never_joins_two_words' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=second-diff-left-out \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a text written whole told to the character: the edits that meet it leave halves of words
          timed plant_write_told_to_the_character plant write-told-to-the-character \
            'k2-mpc-base/session::save_author_tests::a_text_written_whole_is_told_by_the_words_it_changed
             k2-mpc-base/session::save_author_tests::a_write_is_told_from_a_words_end_and_never_past_its_limit
             k2-mpc-base/session::save_author_tests::an_agents_write_weighs_what_it_changed
             k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_write_leaves_no_word_nobody_typed
             k2-mpc-base/session::save_author_tests::typed_behind_a_changed_word_goes_there_when_the_edit_asks' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=write-told-to-the-character \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a purge that blanks a told row it can't keep, in place: the record beside it is whole
          timed plant_told_words_blanked plant told-words-blanked \
            k2-mpc-base/session::save_author_tests::a_purge_of_something_else_leaves_a_written_text_told \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=told-words-blanked \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests::a_purge_of
          # a purge that keeps a told row whatever it took
          timed plant_told_words_kept plant told-words-kept \
            k2-mpc-base/session::save_author_tests::a_purge_of_a_written_word_takes_it_from_what_is_told \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=told-words-kept \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests::a_purge_of
          # typed behind a changed word, joined to the word after it
          timed plant_typed_behind_joins plant typed-behind-joins \
            k2-mpc-base/session::rebase::tests::typed_behind_a_word_is_never_joined_to_the_next \
            crates/base/src/session/rebase.rs "row: " MPC_BETA_PLANT=typed-behind-joins \
            -- tests -p k2-mpc-base --features native --lib session::rebase::tests
          # a limit on the second diff's work for each block, not for the save
          timed plant_second_diff_unbounded plant second-diff-unbounded \
            k2-mpc-base/session::save_author_tests::the_second_diff_has_one_limit_for_a_whole_save \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=second-diff-unbounded \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a long text written whole (MPC_BETA_PLANT, the kit's lib with the native engine): a
          # changed stretch past 64 KiB compared whole, as it was, makes its writer the author of
          # every character there, at each long write's attribution assert (the long lines' too:
          # the plant takes the whole write's comparison back)
          timed plant_long_write_whole plant long-write-whole \
            'k2-mpc-base/session::save_author_tests::a_long_write_takes_only_what_it_changed
             k2-mpc-base/session::save_author_tests::a_long_line_written_whole_takes_only_what_it_changed
             k2-mpc-base/session::save_author_tests::a_long_line_of_repeated_words_is_matched_in_a_short_window' \
            crates/base/src/session/save_author_tests.rs "the writer's" MPC_BETA_PLANT=long-write-whole \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a long single line written whole (MPC_BETA_PLANT, the kit's lib with the native engine):
          # a changed line past 64 KiB compared whole, as it was, makes its writer the author of all
          # of it, at the long lines' attribution assert
          timed plant_long_line_whole plant long-line-whole \
            'k2-mpc-base/session::save_author_tests::a_long_line_written_whole_takes_only_what_it_changed
             k2-mpc-base/session::save_author_tests::a_long_line_of_repeated_words_is_matched_in_a_short_window' \
            crates/base/src/session/save_author_tests.rs "the writer's" MPC_BETA_PLANT=long-line-whole \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # the native engine's limit on one update's events (MPC_BETA_PLANT, the kit's lib with
          # the native engine): a change sent as it came, uncounted, is refused by the engine and
          # halved: the rows past the limit (the joined places, the one refused whole, the long
          # write's 40,000 places) fail at their one counted try
          timed plant_native_fit_uncounted plant native-fit-uncounted \
            'k2-mpc-base/session::save_author_tests::a_write_whose_places_cross_many_runs_is_joined_to_fit
             k2-mpc-base/session::save_author_tests::a_write_too_large_even_joined_is_refused_whole
             k2-mpc-base/session::save_author_tests::a_long_write_takes_only_what_it_changed' \
            crates/base/src/session/save_author_tests.rs "fit tries" MPC_BETA_PLANT=native-fit-uncounted \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # the versions' index (MPC_BETA_PLANT, the kit's lib with the native engine,
          # `store/version_index.rs`, in memory only): a cut that records no edit leaves the index
          # behind, so the next save reads the versions whole (the reads row fails on its count; a
          # full read makes it again, so the answers stay right); a lookup that doesn't check its
          # row answers from a stale index (the rows writing behind it fail at their answers); the
          # full read that doesn't make the index again leaves none held (the first-lookup row, at
          # its "filled" check)
          timed control_version_index control version-index -- tests -p k2-mpc-base --features native --lib session::save_author_tests session::live::heads_tests
          timed plant_index_skips_cut plant index-skips-cut \
            'k2-mpc-base/session::save_author_tests::an_outside_save_reads_few_versions_whatever_their_number
             k2-mpc-base/session::live::heads_tests::the_first_lookup_reads_whole_once_and_fills_the_index | crates/base/src/session/live/heads_tests.rs | a cut followed: the index holds
             k2-mpc-base/session::live::heads_tests::the_first_lookup_is_one_pass_over_the_versions | crates/base/src/session/live/heads_tests.rs | the next lookup reads none whole' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=index-skips-cut \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests session::live::heads_tests
          timed plant_index_check_skipped plant index-check-skipped \
            'k2-mpc-base/session::live::heads_tests::writes_behind_the_index_are_noticed_and_never_answered_from_it
             k2-mpc-base/session::live::heads_tests::an_unreadable_version_is_answered_as_a_full_read_answers_it' \
            crates/base/src/session/live/heads_tests.rs "row: " MPC_BETA_PLANT=index-check-skipped \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests session::live::heads_tests
          timed plant_index_not_filled plant index-not-filled \
            'k2-mpc-base/session::live::heads_tests::the_first_lookup_reads_whole_once_and_fills_the_index
             k2-mpc-base/session::live::heads_tests::the_first_lookup_is_one_pass_over_the_versions | crates/base/src/session/live/heads_tests.rs | the next lookup reads none whole
             k2-mpc-base/session::live::heads_tests::a_store_this_build_wrote_has_no_version_index_table | crates/base/src/session/live/heads_tests.rs | kept in memory: the index holds
             k2-mpc-base/session::live::heads_tests::a_purge_or_a_removal_leaves_the_index_the_stores | crates/base/src/session/live/heads_tests.rs | the index holds the store
             k2-mpc-base/session::live::heads_tests::an_unreadable_version_is_answered_as_a_full_read_answers_it | crates/base/src/session/live/heads_tests.rs | taken out whole: the index holds
             k2-mpc-base/session::live::heads_tests::writes_behind_the_index_are_noticed_and_never_answered_from_it | crates/base/src/session/live/heads_tests.rs | the index is held
             k2-mpc-base/session::save_author_tests::an_outside_save_reads_few_versions_whatever_their_number | crates/base/src/session/save_author_tests.rs | row: ' \
            crates/base/src/session/live/heads_tests.rs "filled: the index holds the store's versions" MPC_BETA_PLANT=index-not-filled \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests session::live::heads_tests
          # a save's change cut inside a word: the edits that meet it leave halves and joined words
          timed plant_save_cuts_inside_words plant save-cuts-inside-words \
            'k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_save_leaves_no_word_nobody_typed
             k2-mpc-base/session::save_author_tests::a_deleted_blank_goes_with_the_word_before_it
             k2-mpc-base/session::save_author_tests::a_deletion_a_save_wrote_back_is_said
             k2-mpc-base/session::save_author_tests::a_deletion_is_answered_by_what_the_save_did
             k2-mpc-base/session::save_author_tests::done_is_only_said_of_what_is_done
             k2-mpc-base/session::save_author_tests::a_text_written_whole_is_told_by_the_words_it_changed
             k2-mpc-base/session::save_author_tests::a_write_is_told_from_a_words_end_and_never_past_its_limit
             k2-mpc-base/session::save_author_tests::an_agents_write_weighs_what_it_changed
             k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_write_leaves_no_word_nobody_typed
             k2-mpc-base/session::save_author_tests::a_save_that_changes_both_ends_of_a_paragraph_leaves_its_middle
             k2-mpc-base/session::save_author_tests::what_is_left_of_a_deletion_never_joins_two_words
             k2-mpc-base/session::save_author_tests::typed_behind_a_changed_word_goes_there_when_the_edit_asks' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=save-cuts-inside-words \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a deletion of a word a save wrote again, called done
          timed plant_text_back_unsaid plant text-back-unsaid \
            'k2-mpc-base/session::save_author_tests::a_deletion_a_save_wrote_back_is_said
             k2-mpc-base/session::save_author_tests::a_deleted_blank_goes_with_the_word_before_it
             k2-mpc-base/session::save_author_tests::a_deletion_in_a_japanese_paragraph_is_answered_the_same_way
             k2-mpc-base/session::save_author_tests::a_deletion_is_answered_by_what_the_save_did
             k2-mpc-base/session::save_author_tests::a_keystroke_on_its_way_lands_in_the_words_a_save_left
             k2-mpc-base/session::save_author_tests::an_edit_sent_again_after_a_reconnect_is_held_to_the_same_rule
             k2-mpc-base/session::save_author_tests::done_is_only_said_of_what_is_done' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=text-back-unsaid \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # what is left of a deletion joins two words, with nothing said
          timed plant_joined_words_unsaid plant joined-words-unsaid \
            'k2-mpc-base/session::save_author_tests::what_is_left_of_a_deletion_never_joins_two_words
             k2-mpc-base/session::save_author_tests::a_purge_of_something_else_leaves_a_written_text_told
             k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_write_leaves_no_word_nobody_typed
             k2-mpc-base/session::save_author_tests::an_edit_that_meets_a_save_leaves_no_word_nobody_typed' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=joined-words-unsaid \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a deletion sent again after a lost answer, compared like any other
          timed plant_resent_deletion_compared plant resent-deletion-compared \
            k2-mpc-base/session::save_author_tests::a_deletion_sent_again_is_done \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=resent-deletion-compared \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # a word past the limit, taken whole where a block is compared word by word
          timed plant_long_word_taken_whole plant long-word-taken-whole \
            k2-mpc-base/session::save_author_tests::one_character_of_a_line_without_blanks_is_one_character \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=long-word-taken-whole \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # whether deleted text stands again, asked of every deletion
          timed plant_text_back_asked_always plant text-back-asked-always \
            k2-mpc-base/session::rebase::tests::a_deletion_costs_nothing_until_its_text_was_taken \
            crates/base/src/session/rebase.rs "row: " MPC_BETA_PLANT=text-back-asked-always \
            -- tests -p k2-mpc-base --features native --lib session::rebase
          timed plant_scraps_joined_for_the_merge plant scraps-joined-for-the-merge \
            'k2-mpc-base/session::save_author_tests::what_a_save_decides_is_the_same_with_the_second_diff_and_without
             k2-mpc-base/session::save_author_tests::a_long_line_of_repeated_words_is_matched_in_a_short_window' \
            crates/base/src/session/save_author_tests.rs "row: " MPC_BETA_PLANT=scraps-joined-for-the-merge \
            -- tests -p k2-mpc-base --features native --lib session::save_author_tests
          # what an outside save reuses instead of reading it again (session/outside_text_tests.rs):
          # the text from before the save at each place, and the new text with no index
          timed control_outside_text control outside-text -- tests -p k2-mpc-base --features native --lib session::outside_text_tests
          timed plant_held_asks_the_text_before plant held-asks-the-text-before \
            'k2-mpc-base/session::outside_text_tests::what_an_outside_save_reuses_is_the_docs' \
            crates/base/src/session/live.rs "a text compared with the file's is the doc's now" MPC_BETA_PLANT=held-asks-the-text-before \
            -- tests -p k2-mpc-base --features native --lib session::outside_text_tests
          timed plant_synced_state_of_the_text_before plant synced-state-of-the-text-before \
            'k2-mpc-base/session::outside_text_tests::what_an_outside_save_reuses_is_the_docs' \
            crates/base/src/session/live.rs "a text stored as the synced state is the doc's now" MPC_BETA_PLANT=synced-state-of-the-text-before \
            -- tests -p k2-mpc-base --features native --lib session::outside_text_tests
          timed plant_settle_renders_the_text_before plant settle-renders-the-text-before \
            'k2-mpc-base/session::outside_text_tests::what_an_outside_save_reuses_is_the_docs' \
            crates/base/src/session/live.rs "the content rendered to settle a save" MPC_BETA_PLANT=settle-renders-the-text-before \
            -- tests -p k2-mpc-base --features native --lib session::outside_text_tests
          timed plant_outside_save_counts_anew plant outside-save-counts-anew \
            'k2-mpc-base/session::outside_text_tests::what_an_outside_save_reuses_is_the_docs' \
            crates/base/src/session/outside_text_tests.rs "the index is there" MPC_BETA_PLANT=outside-save-counts-anew \
            -- tests -p k2-mpc-base --features native --lib session::outside_text_tests
          # what a call of a session costs (session/work_bars_tests.rs): each plant alone is over its
          # own call's bar
          timed control_work_bars control work-bars -- tests -p k2-mpc-base --features native --lib session::work_bars_tests
          timed plant_blame_rebuilds_the_map plant blame-rebuilds-the-map \
            'k2-mpc-base/session::work_bars_tests::a_blame_of_the_text_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=blame-rebuilds-the-map \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_blame_of_the_text_holds_its_bar
          timed plant_join_reads_the_text plant join-reads-the-text \
            'k2-mpc-base/session::work_bars_tests::a_join_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=join-reads-the-text \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_join_holds_its_bar
          timed plant_write_base_merges_twice plant write-base-merges-twice \
            'k2-mpc-base/session::work_bars_tests::a_write_on_a_base_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=write-base-merges-twice \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_write_on_a_base_holds_its_bar
          timed plant_merge_knows_too_much plant merge-knows-too-much \
            'k2-mpc-base/session::work_bars_tests::an_outside_save_holds_its_bar' \
            crates/base/src/text/diff.rs "the bytes given as the same are the same" MPC_BETA_PLANT=merge-knows-too-much \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::an_outside_save_holds_its_bar
          timed plant_outside_save_merges_twice plant outside-save-merges-twice \
            'k2-mpc-base/session::work_bars_tests::an_outside_save_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=outside-save-merges-twice \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::an_outside_save_holds_its_bar
          timed plant_write_back_renders_twice plant write-back-renders-twice \
            'k2-mpc-base/session::work_bars_tests::a_write_back_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=write-back-renders-twice \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_write_back_holds_its_bar
          timed plant_open_renders_to_compare plant open-renders-to-compare \
            'k2-mpc-base/session::work_bars_tests::an_open_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row " MPC_BETA_PLANT=open-renders-to-compare \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::an_open_holds_its_bar
          timed plant_undo_steps_on_the_first_text plant undo-steps-on-the-first-text \
            'k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one | crates/base/src/session/prov.rs | aligned with the text
             k2-mpc-base/session::undo_atomic_tests::a_request_over_a_pre_format_5_revert_is_one_change | crates/base/src/session/undo_atomic_tests.rs | row' \
            crates/base/src/session/undo_atomic_tests.rs "row" MPC_BETA_PLANT=undo-steps-on-the-first-text \
            -- tests -p k2-mpc-base --features native --lib session::undo_atomic_tests
          timed plant_undo_copies_the_text plant undo-copies-the-text \
            'k2-mpc-base/session::work_bars_tests::an_undo_holds_its_bar
             k2-mpc-base/session::work_bars_tests::a_redo_holds_its_bar
             k2-mpc-base/session::work_bars_tests::a_revert_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row" MPC_BETA_PLANT=undo-copies-the-text \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::an_undo_holds_its_bar session::work_bars_tests::a_redo_holds_its_bar session::work_bars_tests::a_revert_holds_its_bar
          timed plant_blame_reads_from_the_top plant blame-reads-from-the-top \
            'k2-mpc-base/session::work_bars_tests::a_blame_of_one_line_holds_its_bar' \
            crates/base/src/session/work_bars_tests.rs "row" MPC_BETA_PLANT=blame-reads-from-the-top \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_blame_of_one_line_holds_its_bar
          timed plant_blame_line_starts_at_its_break plant blame-line-starts-at-its-break \
            'k2-mpc-base/session::work_bars_tests::a_blame_of_some_lines_is_those_of_the_whole_text' \
            crates/base/src/session/work_bars_tests.rs "row" MPC_BETA_PLANT=line-starts-at-its-break \
            -- tests -p k2-mpc-base --features native --lib session::work_bars_tests::a_blame_of_some_lines_is_those_of_the_whole_text
          # switching a doc's engine, the store's half (MPC_BETA_PLANT, the kit's lib): each plant
          # alone fails the rows of store/engine_switch_tests.rs named, each at a row assert (its
          # message holds "row:"): a split switch at the rows after each interruption, a switch
          # reported before durable at the power cut, a changed row at the read-back, nothing
          # parked at the restore (and every row that needs the parked rows), a confirm that keeps
          # the copy at its parked rows (and the erasure, the last-table and the E169 rows), a second
          # switch
          # let through, the table off the sweep, a split revert, and an erasure that keeps the copy
          timed control_engine_switch_store control engine-switch-store -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_split_commit plant switch-split-commit \
            'k2-mpc-base/store::engine_switch_tests::switch_commit_is_one_transaction' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-split-commit \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_no_barrier plant switch-no-barrier \
            'k2-mpc-base/store::engine_switch_tests::switch_power_loss' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-no-barrier \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_writes_rebuilt_rows plant switch-writes-rebuilt-rows \
            'k2-mpc-base/store::engine_switch_tests::switch_read_back_catches_rebuilt_rows' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-writes-rebuilt-rows \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_drops_old_copy plant switch-drops-old-copy \
            'k2-mpc-base/store::engine_switch_tests::switch_restore_raw_is_byte_equal
             k2-mpc-base/store::engine_switch_tests::switch_confirm_drops_the_old_copy
             k2-mpc-base/store::engine_switch_tests::delete_while_pending
             k2-mpc-base/store::engine_switch_tests::switch_revert_writes_the_carry' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-drops-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_confirm_keeps_old_copy plant confirm-keeps-old-copy \
            'k2-mpc-base/store::engine_switch_tests::switch_confirm_drops_the_old_copy
             k2-mpc-base/store::engine_switch_tests::erasure_while_pending_confirms_first
             k2-mpc-base/store::engine_switch_tests::delete_while_pending
             k2-mpc-base/store::engine_switch_tests::one_way_rows::a_native_old_copy_without_the_engine_is_e169 | crates/base/src/store/engine_switch_tests/one_way_rows.rs | row:' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=confirm-keeps-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_pending_unchecked plant pending-unchecked \
            'k2-mpc-base/store::engine_switch_tests::switch_second_commit_refused_e193' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=pending-unchecked \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_switch_table_not_additive plant switch-table-not-additive \
            'k2-mpc-base/store::engine_switch_tests::delete_while_pending' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-table-not-additive \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_revert_split_commit plant revert-split-commit \
            'k2-mpc-base/store::engine_switch_tests::confirm_and_revert_interrupted' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-split-commit \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          timed plant_erasure_keeps_old_copy plant erasure-keeps-old-copy \
            'k2-mpc-base/store::engine_switch_tests::erasure_while_pending_confirms_first' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=erasure-keeps-old-copy \
            -- tests -p k2-mpc-base --lib store::engine_switch_tests
          # the native bit kept when a switch takes the store's last engine store
          # (MPC_FORMAT_PLANT, the kit's lib with the native engine) fails the bit row at its bit
          timed control_engine_switch_native control engine-switch-native -- tests -p k2-mpc-base --features native --lib store::engine_switch_tests
          timed plant_native_bit_kept plant native-bit-kept \
            'k2-mpc-base/store::engine_switch_tests::restore_over_the_last_native_doc_clears_the_bit' \
            crates/base/src/store/engine_switch_tests.rs 'row:' MPC_FORMAT_PLANT=native-bit-kept \
            -- tests -p k2-mpc-base --features native --lib store::engine_switch_tests
          # switching a doc's engine, the session's half (MPC_BETA_PLANT, the kit's lib with the
          # native engine): each plant alone fails the rows of session/live/engine_switch_tests.rs
          # named, each at a row assert (its message holds "row:")
          timed control_engine_switch_session control engine-switch-session -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (a switch that reports success uncommitted fails every row that reads the switched doc
          # back; a changed row in the write fails every switch at its read-back, E192 commit)
          timed plant_session_switch_skips_commit plant switch-skips-commit \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::confirm_unopened_and_edited
             k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_after_an_abrupt_stop
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_marker_gone_refuses_that_doc_alone
             k2-mpc-base/session::live::engine_switch_tests::second_switch_and_demote_while_pending
             k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_keeps_identity
             k2-mpc-base/session::live::engine_switch_tests::switch_post_commit_mismatch_restores
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_many_authors
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_plain
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_unicode
             k2-mpc-base/session::live::engine_switch_tests::switch_takes_outside_save_first
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_head_row
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-skips-commit \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_verify_skipped plant switch-verify-skipped \
            'k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::switch_verifies_before_commit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-verify-skipped \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_writes_rebuilt_rows plant switch-writes-rebuilt-rows \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::confirm_unopened_and_edited
             k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_marker_gone_refuses_that_doc_alone
             k2-mpc-base/session::live::engine_switch_tests::second_switch_and_demote_while_pending
             k2-mpc-base/session::live::engine_switch_tests::switch_base_after_switch
             k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_keeps_identity
             k2-mpc-base/session::live::engine_switch_tests::switch_keys_never_in_store
             k2-mpc-base/session::live::engine_switch_tests::switch_post_commit_mismatch_restores
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_many_authors
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_plain
             k2-mpc-base/session::live::engine_switch_tests::switch_round_trip_unicode
             k2-mpc-base/session::live::engine_switch_tests::switch_takes_outside_save_first
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_head_row
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-writes-rebuilt-rows \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_keeps_session plant switch-keeps-session \
            'k2-mpc-base/session::live::engine_switch_tests::switch_closes_the_session
             k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-keeps-session \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_unlocked_build plant switch-unlocked-build \
            'k2-mpc-base/session::live::engine_switch_tests::switch_waits_then_closes' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unlocked-build \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_gate_ignored plant switch-gate-ignored \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing
             k2-mpc-base/session::live::engine_switch_tests::switch_to_native_gate_and_limits' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-gate-ignored \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_revert_carry_drops_run plant revert-carry-drops-run \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_erasure_keeps_old_copy plant erasure-keeps-old-copy \
            'k2-mpc-base/session::live::engine_switch_tests::erasure_strong_form_reaches_every_copy' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=erasure-keeps-old-copy \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          timed plant_session_switch_unverified_served plant switch-unverified-served \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_after_an_abrupt_stop
             k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unverified-served \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (a restore on open that puts the old copy back without the edits made since fails
          # the older kit's edit at its restoring open)
          timed plant_session_switch_unverified_restore_drops_edits plant switch-unverified-restore-drops-edits \
            'k2-mpc-base/session::live::engine_switch_tests::restore_on_open_carries_an_older_kits_edit' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-unverified-restore-drops-edits \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # (refused means nothing written: the cap checked after the keys, which make a fresh store's
          # salt, fails the fresh-store row at its cap; the busy checks after them, at alone_only;
          # the write-back before the check before the commit, the refused-switch row at that check)
          timed plant_session_switch_cap_after_keys plant switch-cap-after-keys \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-cap-after-keys \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # the busy checks after the keys
          timed plant_session_switch_busy_after_keys plant switch-busy-after-keys \
            'k2-mpc-base/session::live::engine_switch_tests::refused_to_native_on_a_fresh_store_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-busy-after-keys \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # the write-back before the check before the commit
          timed plant_session_switch_check_after_write_back plant switch-check-after-write-back \
            'k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-check-after-write-back \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # a fresh store's salt written when the keys are asked, not in the switch's commit: the
          # fresh-store salt row fails at its first case's file, the refused-switch row at its
          # check before the commit to the native engine
          timed plant_session_switch_salt_before_commit plant switch-salt-before-commit \
            'k2-mpc-base/session::live::engine_switch_tests::a_fresh_stores_salt_is_written_by_the_switch_alone
             k2-mpc-base/session::live::engine_switch_tests::refused_switch_writes_nothing' \
            crates/base/src/session/live/engine_switch_tests.rs 'row:' MPC_BETA_PLANT=switch-salt-before-commit \
            -- tests -p k2-mpc-base --features native --lib session::live::engine_switch_tests
          # a commit that failed at the disk on a native doc (session/native_writer_seq_tests/failed_commit.rs):
          # the next edit under a new writer, and nothing of the failed change told before its commit
          timed control_failed_commit_native control failed-commit-native -- tests -p k2-mpc-base --features native --lib session::native_writer_seq_tests::failed_commit
          timed plant_reopen_keeps_writers plant reopen-keeps-writers \
            'k2-mpc-base/session::native_writer_seq_tests::failed_commit::a_failed_commit_leaves_nothing_and_the_next_edit_takes_a_new_writer' \
            crates/base/src/session/native_writer_seq_tests/failed_commit.rs 'a new writer' MPC_BETA_PLANT=reopen-keeps-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_writer_seq_tests::failed_commit
          timed plant_told_before_commit plant told-before-commit \
            'k2-mpc-base/session::native_writer_seq_tests::failed_commit::a_failed_commit_leaves_nothing_and_the_next_edit_takes_a_new_writer' \
            crates/base/src/session/native_writer_seq_tests/failed_commit.rs 'no subscriber was told' MPC_BETA_PLANT=told-before-commit \
            -- tests -p k2-mpc-base --features native --lib session::native_writer_seq_tests::failed_commit
          # grouped commits (MPC_BETA_PLANT, the kit's lib): each plant alone fails its row of
          # session/grouped_commit_tests.rs at that row's own assertion
          timed control_grouped control grouped -- tests -p k2-mpc-base --lib session::grouped_commit_tests
          timed plant_g_durable_claimed_early plant durable-claimed-early \
            'k2-mpc-base/session::grouped_commit_tests::grouped_commits_survive_a_kill_as_a_prefix' \
            crates/base/src/session/grouped_commit_tests.rs 'every change known durable is kept' MPC_BETA_PLANT=durable-claimed-early \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::grouped_commits_survive_a_kill_as_a_prefix
          timed plant_g_write_back_skips_barrier plant write-back-skips-barrier \
            'k2-mpc-base/session::grouped_commit_tests::a_write_back_is_never_ahead_of_the_store' \
            crates/base/src/session/grouped_commit_tests.rs 'ahead of the store' MPC_BETA_PLANT=write-back-skips-barrier \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_write_back_is_never_ahead_of_the_store
          timed plant_g_group_changes_ignored plant group-changes-ignored \
            'k2-mpc-base/session::grouped_commit_tests::the_group_bound_holds' \
            crates/base/src/session/grouped_commit_tests.rs 'the count bound' MPC_BETA_PLANT=group-changes-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::the_group_bound_holds
          timed plant_g_group_ms_ignored plant group-ms-ignored \
            'k2-mpc-base/session::grouped_commit_tests::the_group_bound_holds' \
            crates/base/src/session/grouped_commit_tests.rs 'the time bound at the tick' MPC_BETA_PLANT=group-ms-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::the_group_bound_holds
          timed plant_g_rollback_keeps_live_docs plant rollback-keeps-live-docs \
            'k2-mpc-base/session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests.rs 'left RolledBack' MPC_BETA_PLANT=rollback-keeps-live-docs \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc
          timed plant_g_rollback_skips_yrs plant rollback-skips-yrs \
            'k2-mpc-base/session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests.rs 'left RolledBack' MPC_BETA_PLANT=rollback-skips-yrs \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_failed_durable_commit_reloads_every_live_doc
          # a write failed at the disk at either durability (session/grouped_commit_tests/disk_full.rs):
          # recorded at Immediate too, and the store reopened at the tick
          timed plant_g_immediate_failure_not_recorded plant immediate-failure-not-recorded \
            'k2-mpc-base/session::grouped_commit_tests::disk_full::an_immediate_store_reopens_after_its_file_could_not_grow
             k2-mpc-base/session::grouped_commit_tests::disk_full::an_immediate_sync_failure_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests/disk_full.rs 'the failure is recorded' MPC_BETA_PLANT=immediate-failure-not-recorded \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::disk_full
          timed plant_g_failed_commit_not_reopened plant failed-commit-not-reopened \
            'k2-mpc-base/session::grouped_commit_tests::disk_full::an_immediate_store_reopens_after_its_file_could_not_grow
             k2-mpc-base/session::grouped_commit_tests::disk_full::a_grouped_store_reopens_after_its_file_could_not_grow
             k2-mpc-base/session::grouped_commit_tests::disk_full::an_immediate_sync_failure_reloads_every_live_doc' \
            crates/base/src/session/grouped_commit_tests/disk_full.rs 'one background reopen' MPC_BETA_PLANT=failed-commit-not-reopened \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::disk_full
          # a doc a call holds past the wait: taken out, and the tick answers without waiting for it
          timed plant_g_rollback_waits_for_each_doc plant rollback-waits-for-each-doc \
            'k2-mpc-base/session::grouped_commit_tests::a_rollback_takes_out_a_doc_held_past_its_wait' \
            crates/base/src/session/grouped_commit_tests.rs 'answers without waiting for the held doc' MPC_BETA_PLANT=rollback-waits-for-each-doc \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_rollback_takes_out_a_doc_held_past_its_wait
          # the tier-0 sessions closed before the reopen: closing them after the reloads (as
          # before) fails the tier-0 window row at the window read's refusal (the read served the
          # version the store lost)
          timed plant_g_rollback_closes_blobs_late plant rollback-closes-blobs-late \
            'k2-mpc-base/session::grouped_commit_tests::a_tier0_write_between_the_reopen_and_the_reload_is_refused' \
            crates/base/src/session/grouped_commit_tests.rs 'the tier-0 read in the window is refused' MPC_BETA_PLANT=rollback-closes-blobs-late \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_tier0_write_between_the_reopen_and_the_reload_is_refused
          # the rollback epoch: a change between the store's reopen and the doc's reload is
          # refused until the reload (a write by the store too); checking the reopen alone serves the
          # window's read: the Yrs row fails (and, with the native engine, the native row) there
          timed plant_g_rollback_epoch_skipped plant rollback-epoch-skipped \
            'k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs' \
            crates/base/src/session/grouped_commit_tests.rs 'the read in the window is refused' MPC_BETA_PLANT=rollback-epoch-skipped \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs
          timed control_grouped_native control grouped-native -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload
          timed plant_g_rollback_epoch_skipped_native plant rollback-epoch-skipped \
            'k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_yrs
             k2-mpc-base/session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload_is_refused_native' \
            crates/base/src/session/grouped_commit_tests.rs 'the read in the window is refused' MPC_BETA_PLANT=rollback-epoch-skipped \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_change_between_the_reopen_and_the_reload
          # a late commit: a call that took its doc before the failure commits after the store's
          # reopen; the store refuses a doc's write at an old epoch, whichever thread makes it
          # (`commit-skips-epoch`: every doc's write taken, a deck's kit change too), and an any-file
          # doc's writes are its doc's (`anyfile-commit-skips-epoch`: the kit's), each caught at its
          # row's refusal
          timed plant_g_commit_skips_epoch plant commit-skips-epoch \
            'k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_text_commit_is_refused_yrs | crates/base/src/session/grouped_commit_tests/late_commit.rs | late commit of the text doc is refused
             k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_anyfile_commit_is_refused | crates/base/src/session/grouped_commit_tests/late_commit.rs | late commit of the any-file doc is refused
             k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_write_from_another_thread_is_refused | crates/base/src/session/grouped_commit_tests/late_commit.rs | late write from another thread is refused
             k2-mpc-base/session::live::deck_drop_tests::a_late_counters_commit_is_refused | crates/base/src/session/live/deck_drop_tests.rs | late commit of the counters change is refused' \
            crates/base/src/session/grouped_commit_tests/late_commit.rs 'is refused' MPC_BETA_PLANT=commit-skips-epoch \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::late_commit session::live::deck_drop_tests::a_late_counters_commit_is_refused
          timed control_grouped_late_native control grouped-late-native -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::late_commit
          timed plant_g_commit_skips_epoch_native plant commit-skips-epoch \
            'k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_text_commit_is_refused_yrs | crates/base/src/session/grouped_commit_tests/late_commit.rs | late commit of the text doc is refused
             k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_text_commit_is_refused_native | crates/base/src/session/grouped_commit_tests/late_commit.rs | late commit of the text doc is refused
             k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_anyfile_commit_is_refused | crates/base/src/session/grouped_commit_tests/late_commit.rs | late commit of the any-file doc is refused
             k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_write_from_another_thread_is_refused | crates/base/src/session/grouped_commit_tests/late_commit.rs | late write from another thread is refused
             k2-mpc-base/session::live::deck_drop_tests::a_late_counters_commit_is_refused | crates/base/src/session/live/deck_drop_tests.rs | late commit of the counters change is refused' \
            crates/base/src/session/grouped_commit_tests/late_commit.rs 'is refused' MPC_BETA_PLANT=commit-skips-epoch \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::late_commit session::live::deck_drop_tests::a_late_counters_commit_is_refused
          timed plant_g_anyfile_commit_skips_epoch plant anyfile-commit-skips-epoch \
            'k2-mpc-base/session::grouped_commit_tests::late_commit::a_late_anyfile_commit_is_refused' \
            crates/base/src/session/grouped_commit_tests/late_commit.rs 'late commit of the any-file doc is refused' MPC_BETA_PLANT=anyfile-commit-skips-epoch \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::late_commit::a_late_anyfile_commit_is_refused
          timed plant_g_no_rotation_after_recovery plant no-rotation-after-recovery \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'writer after the loss is fresh' MPC_BETA_PLANT=no-rotation-after-recovery \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          # in the process, the connections left open on the text that held the lost changes
          timed plant_g_rollback_keeps_connections plant rollback-keeps-connections \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'made the lost changes was closed' MPC_BETA_PLANT=rollback-keeps-connections \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          timed plant_g_seq_floor_ignored plant seq-floor-ignored \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'is refused base_expired' MPC_BETA_PLANT=seq-floor-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued
          timed plant_g_blob_floor_ignored plant blob-floor-ignored \
            'k2-mpc-base/session::grouped_commit_tests::a_lost_blob_version_is_refused_and_no_blob_version_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'is refused base_expired' MPC_BETA_PLANT=blob-floor-ignored \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_lost_blob_version_is_refused_and_no_blob_version_is_reissued
          # a file of the blob store removed on a commit the disk may still lose (grouped commits):
          # each commit made one that doesn't wait, as it was; a compaction's files removed when its
          # commit fails at the disk (MPC_BETA_PLANT, the kit's lib, files_go.rs)
          timed control_files_go control files-go -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go
          timed plant_fg_barrier_skipped_compaction plant barrier-skipped-compaction \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_compaction_at_gc_never_loses_a_kept_version
             k2-mpc-base/session::grouped_commit_tests::files_go::a_version_retention_dropped_is_never_listed_without_its_content | crates/base/src/session/grouped_commit_tests/files_go.rs | listed without its content
             k2-mpc-base/session::grouped_commit_tests::files_go::only_the_commits_a_removal_stands_on_wait | crates/base/src/session/grouped_commit_tests/files_go.rs | a gc that removes waits' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'reads back byte for byte' MPC_BETA_PLANT=barrier-skipped-compaction \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_compaction_at_gc_never_loses_a_kept_version session::grouped_commit_tests::files_go::a_version_retention_dropped_is_never_listed_without_its_content session::grouped_commit_tests::files_go::only_the_commits_a_removal_stands_on_wait
          timed plant_fg_barrier_skipped_version_purge plant barrier-skipped-version-purge \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_purges_compaction_never_loses_a_kept_version' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'reads back byte for byte' MPC_BETA_PLANT=barrier-skipped-version-purge \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_purges_compaction_never_loses_a_kept_version
          timed plant_fg_barrier_skipped_blob_gc plant barrier-skipped-blob-gc \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_blob_gc_takes_at_once_was_let_go_for_good' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'listed without its content' MPC_BETA_PLANT=barrier-skipped-blob-gc \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_blob_gc
          timed plant_fg_barrier_skipped_rechunk plant barrier-skipped-rechunk \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_rechunk_never_loses_a_version_it_converts' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'reads back byte for byte' MPC_BETA_PLANT=barrier-skipped-rechunk \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_rechunk_never_loses_a_version_it_converts
          timed plant_fg_barrier_skipped_space_erase plant barrier-skipped-space-erase \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_spaces_key_is_gone_before_its_files_are' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'the key is destroyed' MPC_BETA_PLANT=barrier-skipped-space-erase \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_spaces_key_is_gone_before_its_files_are
          timed plant_fg_failed_compaction_removes_its_files plant failed-compaction-removes-its-files \
            'k2-mpc-base/session::grouped_commit_tests::files_go::a_compaction_whose_commit_fails_keeps_what_it_wrote' \
            crates/base/src/session/grouped_commit_tests/files_go.rs 'reads back byte for byte' MPC_BETA_PLANT=failed-compaction-removes-its-files \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::files_go::a_compaction_whose_commit_fails_keeps_what_it_wrote
          # the version numbers a stop lost (grouped commits): taken for changes, as they were; left
          # out of what a client counts one by one; a note naming one of them as its change
          # (MPC_BETA_PLANT, the kit's lib, lost_numbers.rs)
          timed control_lost_numbers control lost-numbers -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::lost_numbers
          timed plant_ln_taken_for_changes plant lost-numbers-taken-for-changes \
            'k2-mpc-base/session::grouped_commit_tests::lost_numbers::a_tab_back_after_two_stops_gets_every_change_and_its_own_once | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | are told across the lost numbers
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::five_stops_in_one_sleep_are_caught_up_with_one_question | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | are told across the lost numbers
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::an_edit_and_a_caret_from_before_a_stop_are_carried_over_it | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | the caret at the end
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::the_window_counts_changes | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | are in a window of three
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::the_oldest_change_of_the_window_is_still_its_connections | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | are told across the lost numbers
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::a_tables_revert_and_its_notes_step_over_a_stop | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | the whole row is put back
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::an_id_a_tab_may_still_be_told_stays_taken_after_lost_numbers | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | still gone by' \
            crates/base/src/session/grouped_commit_tests/lost_numbers.rs 'row ' MPC_BETA_PLANT=lost-numbers-taken-for-changes \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::lost_numbers
          timed plant_ln_not_filled plant lost-numbers-not-filled \
            'k2-mpc-base/session::grouped_commit_tests::lost_numbers::a_tab_back_after_two_stops_gets_every_change_and_its_own_once
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::five_stops_in_one_sleep_are_caught_up_with_one_question
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::the_window_counts_changes | crates/base/src/session/grouped_commit_tests/lost_numbers.rs | is over a limit of three
             k2-mpc-base/session::grouped_commit_tests::lost_numbers::the_oldest_change_of_the_window_is_still_its_connections' \
            crates/base/src/session/grouped_commit_tests/lost_numbers.rs 'is told, once, in order' MPC_BETA_PLANT=lost-numbers-not-filled \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::lost_numbers
          timed plant_ln_notes_count_by_one plant notes-count-by-one \
            'k2-mpc-base/session::grouped_commit_tests::lost_numbers::a_tables_revert_and_its_notes_step_over_a_stop' \
            crates/base/src/session/grouped_commit_tests/lost_numbers.rs 'names the change by its number' MPC_BETA_PLANT=notes-count-by-one \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::lost_numbers::a_tables_revert
          timed plant_ln_note_version plant note-version-by-number \
            'k2-mpc-base/session::grouped_commit_tests::lost_numbers::an_outside_saves_note_after_a_stop_names_the_version_that_holds_the_text' \
            crates/base/src/session/grouped_commit_tests/lost_numbers.rs 'the version before the save is named' MPC_BETA_PLANT=note-version-by-number \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::lost_numbers::an_outside_saves_note
          timed plant_g_barrier_skipped_host_batch plant barrier-skipped-host-batch \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'write is on disk when the call returns' MPC_BETA_PLANT=barrier-skipped-host-batch \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          # the keys under a path (store/by_path.rs): every key from there on read, those not under it
          # left out; a page starting with the last one's end
          # moving docs' keys with a folder (session/grouped_commit_tests/moves.rs): the host's writes in
          # a transaction of their own; the move left to its group; an open doc keeping its old key
          timed control_moves control moves -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::moves
          timed plant_mv_move_leaves_the_hosts_ops_behind plant move-leaves-the-hosts-ops-behind \
            'k2-mpc-base/session::grouped_commit_tests::moves::a_stop_never_parts_the_move_from_the_hosts_own_record_of_it' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'the intent goes with the move' MPC_BETA_PLANT=move-leaves-the-hosts-ops-behind \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::a_stop_never_parts_the_move_from_the_hosts_own_record_of_it
          timed plant_mv_barrier_skipped_move plant barrier-skipped-move \
            'k2-mpc-base/session::grouped_commit_tests::moves::a_stop_never_parts_the_move_from_the_hosts_own_record_of_it' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'the intent goes with the move' MPC_BETA_PLANT=barrier-skipped-move \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::a_stop_never_parts_the_move_from_the_hosts_own_record_of_it
          timed plant_mv_move_leaves_a_session_behind plant move-leaves-a-session-behind \
            'k2-mpc-base/session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'an open doc knows its key' MPC_BETA_PLANT=move-leaves-a-session-behind \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing
          timed plant_mv_move_not_announced plant move-not-announced \
            'k2-mpc-base/session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'it gets its turn: Busy' MPC_BETA_PLANT=move-not-announced \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing
          timed plant_mv_move_waits_alone plant move-waits-alone \
            'k2-mpc-base/session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'a move made a wait for the disk of its own' MPC_BETA_PLANT=move-waits-alone \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::nobody_notices_a_move_while_typing
          timed plant_mv_barrier_skipped_move_release plant barrier-skipped-move \
            'k2-mpc-base/session::grouped_commit_tests::moves::a_stop_after_the_release_keeps_the_move_with_what_followed_or_neither' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'answered means on disk' MPC_BETA_PLANT=barrier-skipped-move \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::a_stop_after_the_release
          timed plant_mv_unmove_puts_back_only plant unmove-puts-back-only \
            'k2-mpc-base/session::grouped_commit_tests::moves::a_move_the_disk_refuses_leaves_each_doc_with_the_manager_at_its_old_key' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'the doc and the manager on one key' MPC_BETA_PLANT=unmove-puts-back-only \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::a_move_the_disk_refuses
          timed plant_mv_move_releases_before_its_commit plant move-releases-before-its-commit \
            'k2-mpc-base/session::grouped_commit_tests::moves::a_stop_after_the_release_keeps_the_move_with_what_followed_or_neither' \
            crates/base/src/session/grouped_commit_tests/moves.rs 'the change is on disk without the move' MPC_BETA_PLANT=move-releases-before-its-commit \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::moves::a_stop_after_the_release
          timed control_keys_under control keys-under -- tests -p k2-mpc-base --lib store::by_path
          timed plant_keys_under_reads_the_rest plant keys-under-reads-the-rest \
            'k2-mpc-base/store::by_path::tests::only_the_rows_under_the_path_are_read' \
            crates/base/src/store/by_path.rs 'no other row' MPC_BETA_PLANT=keys-under-reads-the-rest \
            -- tests -p k2-mpc-base --lib store::by_path
          timed plant_keys_page_repeats_its_end plant keys-page-repeats-its-end \
            'k2-mpc-base/store::by_path::tests::the_keys_under_a_path_are_its_own_and_those_below_it' \
            crates/base/src/store/by_path.rs 'the pages of 1 end' MPC_BETA_PLANT=keys-page-repeats-its-end \
            -- tests -p k2-mpc-base --lib store::by_path
          # at a load, the ids of the live window taken over its changes, not its numbers (where
          # people share, an id a tab can still be told a change under is given again)
          timed plant_ln_logged_ids_by_changes plant logged-ids-by-changes \
            'k2-mpc-base/session::grouped_commit_tests::lost_numbers::an_id_a_tab_may_still_be_told_stays_taken_after_lost_numbers' \
            crates/base/src/session/grouped_commit_tests/lost_numbers.rs 'still gone by' MPC_BETA_PLANT=logged-ids-by-changes \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::lost_numbers::an_id_a_tab_may_still_be_told
          timed plant_g_barrier_skipped_flush plant barrier-skipped-flush \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier flush makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-flush \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_close plant barrier-skipped-close \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier close makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-close \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_unload plant barrier-skipped-unload \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier unload makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-unload \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_release plant barrier-skipped-release \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier release makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-release \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_delete plant barrier-skipped-delete \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier delete makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-delete \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_rewrite plant barrier-skipped-rewrite \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier rewrite makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-rewrite \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_purge plant barrier-skipped-purge \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier purge makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-purge \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_demote plant barrier-skipped-demote \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier demote makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-demote \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          timed plant_g_barrier_skipped_promote plant barrier-skipped-promote \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier promote makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-promote \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::barriers_make_the_group_durable
          # the live switch of the durability (SessionManager::set_commit_durability): its commit
          # made an ordinary one (the group left waiting) fails the switch-to-Immediate row at its
          # durable-at-once assert; the setting changed at once, with no flush and no writer held,
          # fails the race row at its switch assert
          timed plant_g_durability_switch_skips_flush plant durability-switch-skips-flush \
            'k2-mpc-base/session::grouped_commit_tests::a_switch_to_immediate_makes_the_group_durable_at_once' \
            crates/base/src/session/grouped_commit_tests.rs 'makes every change before it durable at once' MPC_BETA_PLANT=durability-switch-skips-flush \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_switch_to_immediate_makes_the_group_durable_at_once
          timed plant_g_durability_switch_mid_group plant durability-switch-mid-group \
            'k2-mpc-base/session::grouped_commit_tests::a_switch_racing_edits_loses_and_tears_nothing' \
            crates/base/src/session/grouped_commit_tests.rs 'every switch leaves every commit before it durable' MPC_BETA_PLANT=durability-switch-mid-group \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_switch_racing_edits_loses_and_tears_nothing
          # the switch in its caller's lane again (an agent's): it waits behind every person's
          # edit queued ahead at each release, so it goes in past K commits, caught at the row's
          # assert
          timed plant_g_durability_switch_agent_lane plant durability-switch-agent-lane \
            'k2-mpc-base/session::grouped_commit_tests::a_durability_switch_waits_a_bounded_number_of_commits' \
            crates/base/src/session/grouped_commit_tests.rs 'a durability switch waited' MPC_BETA_PLANT=durability-switch-agent-lane \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::a_durability_switch_waits_a_bounded_number_of_commits
          # whether one change is on disk (SessionManager::marked, commit_state), and a read with the
          # mark that covers it (session/grouped_commit_tests/commit_marks.rs): the mark's position
          # compared alone fails the rows whose change was lost, each at its answer; the counts read
          # once the call returned fail the row with another thread in between; a read begun with no
          # writer's turn held has a mark one commit short; and the two faults there were: a commit
          # made as the store reopens taken for one on disk, and a result saying durable of a change
          # lost before its call returned
          timed plant_g_mark_ignores_the_epoch plant mark-ignores-the-epoch \
            'k2-mpc-base/session::grouped_commit_tests::commit_marks::a_change_lost_at_the_disk_says_lost
             k2-mpc-base/session::grouped_commit_tests::commit_marks::a_blob_docs_version_lost_at_the_disk_says_lost | crates/base/src/session/grouped_commit_tests/commit_marks.rs | row: after the reopen
             k2-mpc-base/session::grouped_commit_tests::commit_marks::a_mark_is_the_changes_own_whatever_other_threads_do | crates/base/src/session/grouped_commit_tests/commit_marks.rs | own mark
             k2-mpc-base/session::grouped_commit_tests::commit_marks::a_read_and_its_mark_are_taken_together | crates/base/src/session/grouped_commit_tests/commit_marks.rs | what the read saw was lost' \
            crates/base/src/session/grouped_commit_tests/commit_marks.rs 'the lost change after the reopen' MPC_BETA_PLANT=mark-ignores-the-epoch \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::commit_marks
          timed plant_g_mark_read_after_the_change plant mark-read-after-the-change \
            'k2-mpc-base/session::grouped_commit_tests::commit_marks::a_mark_is_the_changes_own_whatever_other_threads_do' \
            crates/base/src/session/grouped_commit_tests/commit_marks.rs 'own mark' MPC_BETA_PLANT=mark-read-after-the-change \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::commit_marks
          timed plant_g_read_and_mark_apart plant read-and-mark-apart \
            'k2-mpc-base/session::grouped_commit_tests::commit_marks::a_read_and_its_mark_are_taken_together' \
            crates/base/src/session/grouped_commit_tests/commit_marks.rs 'covers what the read sees' MPC_BETA_PLANT=read-and-mark-apart \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::commit_marks
          timed plant_g_reopen_counts_late plant reopen-counts-late \
            'k2-mpc-base/session::grouped_commit_tests::commit_marks::a_commit_made_as_the_store_reopens_waits_for_the_disk' \
            crates/base/src/session/grouped_commit_tests/commit_marks.rs 'the commit waits for the disk' MPC_BETA_PLANT=reopen-counts-late \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::commit_marks
          timed plant_g_durable_ignores_the_epoch plant durable-ignores-the-epoch \
            'k2-mpc-base/session::grouped_commit_tests::commit_marks::a_change_lost_before_its_call_returns_is_not_said_durable' \
            crates/base/src/session/grouped_commit_tests/commit_marks.rs 'is not said durable' MPC_BETA_PLANT=durable-ignores-the-epoch \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::commit_marks
          # files under a doc root are opened without following links (session/beneath.rs): the
          # module opening with link-following (the folders by a plain openat, the file without
          # O_NOFOLLOW) reads a folder swapped for a link to a folder outside the root, caught at
          # the deterministic row's outside-byte assert
          timed control_open_beneath control open-beneath -- tests -p k2-mpc-base --lib session::open_beneath_tests session::beneath::tests
          timed plant_beneath_follows_links plant beneath-follows-links \
            'k2-mpc-base/session::open_beneath_tests::a_folder_swapped_for_a_link_before_the_first_read_is_refused' \
            crates/base/src/session/open_beneath_tests.rs 'an outside byte was read' MPC_BETA_PLANT=beneath-follows-links \
            -- tests -p k2-mpc-base --lib session::open_beneath_tests::a_folder_swapped_for_a_link_before_the_first_read_is_refused
          # only the path from the root to the file is checked: the module refusing a folder that
          # holds any link (the whole folder checked) refuses the documents of a root holding a
          # host's own links, caught at the guard row's first open
          timed plant_beneath_refuses_folder_links plant beneath-refuses-folder-links \
            'k2-mpc-base/session::open_beneath_tests::unrelated_links_in_the_root_refuse_no_document' \
            crates/base/src/session/open_beneath_tests.rs 'refused by a link elsewhere in the root' MPC_BETA_PLANT=beneath-refuses-folder-links \
            -- tests -p k2-mpc-base --lib session::open_beneath_tests::unrelated_links_in_the_root_refuse_no_document
          # a write-back never makes the file and never writes over another program's file put
          # in its place (session/beneath.rs, v0.28.4): the write letting a missing file be made
          # again brings back a file deleted in the save's gap, caught at the delete rows'
          # assert; the check of the file swapped out skipped writes over an app's rename-save,
          # caught at the app rows' assert
          timed control_writeback_missing control writeback-missing -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          timed plant_writeback_creates_missing plant writeback-creates-missing \
            'k2-mpc-base/session::writeback_missing_tests::a_delete_in_the_save_gap_stays_deleted
             k2-mpc-base/session::writeback_missing_tests::a_blob_delete_in_the_save_gap_stays_deleted
             k2-mpc-base/session::writeback_missing_tests::a_given_up_save_reports_as_a_delete_before_it
             k2-mpc-base/session::beneath::tests::a_write_back_replaces_only_the_file_it_looked_at | crates/base/src/session/beneath/tests.rs | a deleted file came back' \
            crates/base/src/session/writeback_missing_tests.rs 'a deleted file came back' MPC_BETA_PLANT=writeback-creates-missing \
            -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          timed plant_writeback_skips_identity plant writeback-skips-identity \
            'k2-mpc-base/session::writeback_missing_tests::an_app_rename_in_the_save_gap_is_kept
             k2-mpc-base/session::writeback_missing_tests::a_blob_app_rename_in_the_save_gap_is_kept
             k2-mpc-base/session::beneath::tests::a_write_back_replaces_only_the_file_it_looked_at | crates/base/src/session/beneath/tests.rs | the app'"'"'s file was lost' \
            crates/base/src/session/writeback_missing_tests.rs 'the app'"'"'s file was lost' MPC_BETA_PLANT=writeback-skips-identity \
            -- tests -p k2-mpc-base --lib session::writeback_missing_tests session::beneath::tests
          # grouped commits with the native engine: a native cut's barrier skipped
          timed control_grouped_native control grouped-native -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests
          timed plant_g_barrier_skipped_cut plant barrier-skipped-cut \
            'k2-mpc-base/session::grouped_commit_tests::barriers_make_the_group_durable' \
            crates/base/src/session/grouped_commit_tests.rs 'the barrier cut makes every commit before it durable' MPC_BETA_PLANT=barrier-skipped-cut \
            -- tests -p k2-mpc-base --features native --lib session::grouped_commit_tests::barriers_make_the_group_durable
          # the native Beta's plants that run without the engine (MPC_BETA_PLANT, the kit's lib):
          # the cut cadence's settings and rules (session/native_beta_tests.rs), the cut queue
          # (session/cut_queue_tests.rs), a native refusal's exit (errors/tests.rs) and the memory
          # release (memory.rs); each alone fails the rows its docs name, at their own assertions
          timed control_beta_cadence control beta-cadence -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_before_t plant bytes-before-t \
            'k2-mpc-base/session::native_beta_tests::the_cadence_above_30k_waits_for_the_bytes' \
            crates/base/src/session/native_beta_tests.rs 'never due before T(n)' MPC_BETA_PLANT=bytes-before-t \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_rule_below_30k plant bytes-rule-below-30k \
            'k2-mpc-base/session::native_beta_tests::the_cadence_below_30k_is_the_t_rule' \
            crates/base/src/session/native_beta_tests.rs 'whatever the tail'\''s bytes' MPC_BETA_PLANT=bytes-rule-below-30k \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_bytes_rule_ignored plant bytes-rule-ignored \
            'k2-mpc-base/session::native_beta_tests::forced_stays_live_above_30k
             k2-mpc-base/session::native_beta_tests::the_cadence_above_30k_waits_for_the_bytes' \
            crates/base/src/session/native_beta_tests.rs 'row: n=' MPC_BETA_PLANT=bytes-rule-ignored \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_cadence_unchecked plant cadence-unchecked \
            'k2-mpc-base/session::native_beta_tests::the_cadence_byte_settings_are_checked_and_listed
             k2-mpc-base/session::native_beta_tests::the_cut_cadence_is_checked_and_defaults_to_the_betas' \
            crates/base/src/session/native_beta_tests.rs 'is refused' MPC_BETA_PLANT=cadence-unchecked \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          timed plant_forced_dead_above_30k plant forced-dead-above-30k \
            'k2-mpc-base/session::native_beta_tests::forced_stays_live_above_30k' \
            crates/base/src/session/native_beta_tests.rs 'forced' MPC_BETA_PLANT=forced-dead-above-30k \
            -- tests -p k2-mpc-base --lib session::native_beta_tests
          # a person's save a stored file (a blob doc) couldn't record
          # (session/native_beta_tests/unrecorded_saves.rs): the file taken as seen all the same, as
          # it was, so the next write goes over the save; a conflict copy left beside the file by
          # each failed try
          timed control_unrecorded_saves control unrecorded-saves -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          timed plant_unrecorded_save_counts_as_seen plant unrecorded-save-counts-as-seen \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::no_write_goes_over_a_save_a_stored_file_couldnt_record
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::ten_failed_tries_leave_nothing_behind
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_stored_doc_that_leaves_its_version_unwritten_says_so
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::the_tick_tries_a_save_it_cant_record_ever_less_often
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_save_made_while_the_doc_was_closed_is_kept_too | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the first open gets in
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_full_disk_then_space_again_keeps_the_save | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save is in a version
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::the_host_sees_a_save_a_stored_file_couldnt_record | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | since the first failure
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_refused_write_says_why_and_what_to_do | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | row: refused' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'the save is in the file' MPC_BETA_PLANT=unrecorded-save-counts-as-seen \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          timed plant_conflict_copy_left_behind plant conflict-copy-left-behind \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::ten_failed_tries_leave_nothing_behind
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | one copy of the agent' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'no copy left by try' MPC_BETA_PLANT=conflict-copy-left-behind \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          # a live doc's purge taking whatever its file holds for the synced bytes, as it did: a save
          # whose merge failed, and a file the doc declined, are written over, on both engines
          timed plant_purge_names_any_bytes plant purge-names-any-bytes \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_an_unmerged_save_for_the_synced_bytes
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_a_declined_file_for_the_synced_bytes | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | never written over' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'the save survives the purge' MPC_BETA_PLANT=purge-names-any-bytes \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::unrecorded_saves
          # a merge over the size limit failing the look, as it did, instead of keeping both
          timed plant_merge_over_the_limit_fails plant merge-over-the-limit-fails \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_merge_over_the_limit_keeps_both' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'taken in, both kept' MPC_BETA_PLANT=merge-over-the-limit-fails \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          # an open over a save that can't be recorded refused, as it was; what the host sees of it
          # hidden while the doc has a version to write
          timed plant_stored_open_refuses plant open-refuses-an-unmerged-save \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_save_made_while_the_doc_was_closed_is_kept_too
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::nothing_the_kit_does_goes_over_a_save_a_stored_file_couldnt_record | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | row: a second open' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'the first open gets in' MPC_BETA_PLANT=open-refuses-an-unmerged-save \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          timed plant_stored_save_hidden plant unmerged-save-hidden-by-dirty \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::the_host_sees_a_save_a_stored_file_couldnt_record' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'since the first failure' MPC_BETA_PLANT=unmerged-save-hidden-by-dirty \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::unrecorded_saves
          # a close, a release and an unload saying nothing of a version they leave out of the file,
          # as it was: a stored doc, a live one on both engines, and a file in use
          timed plant_last_word_not_said plant last-word-not-said \
            'k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_stored_doc_that_leaves_its_version_unwritten_says_so
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_live_doc_that_leaves_its_version_unwritten_says_so
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_doc_that_leaves_while_its_file_is_in_use_says_so' \
            crates/base/src/session/native_beta_tests/unrecorded_saves.rs 'one more' MPC_BETA_PLANT=last-word-not-said \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::unrecorded_saves
          # a path in a message whole, as it was: in the tick's report, the host's event and the
          # calls' own errors (MPC_BETA_PLANT, the kit's lib)
          timed control_message_path control message-path -- tests -p k2-mpc-base --lib session::message_path_tests
          timed plant_message_path_whole plant message-path-whole \
            'k2-mpc-base/session::message_path_tests::a_live_docs_disk_error_names_its_file_in_the_root
             k2-mpc-base/session::message_path_tests::an_any_file_docs_disk_error_names_its_file_in_the_root
             k2-mpc-base/session::message_path_tests::a_write_refused_for_an_unrecorded_save_names_its_file_in_the_root' \
            crates/base/src/session/message_path_tests.rs 'a folder above the root is named' MPC_BETA_PLANT=message-path-whole \
            -- tests -p k2-mpc-base --lib session::message_path_tests
          # one file open as two docs (MPC_BETA_PLANT, the kit's lib, session/one_file_tests.rs): no
          # file anybody's, as it was; refused once the doc is made; found by its identity alone;
          # an identity written down taken for the file's; a closed session's entry kept
          timed control_one_file control one-file -- tests -p k2-mpc-base --lib session::one_file_tests
          timed plant_one_file_many_sessions plant one-file-many-sessions \
            'k2-mpc-base/session::one_file_tests::a_file_open_as_one_doc_is_refused_under_another_key' \
            crates/base/src/session/one_file_tests.rs 'a second session on one file' MPC_BETA_PLANT=one-file-many-sessions \
            -- tests -p k2-mpc-base --lib session::one_file_tests::a_file_open_as_one_doc_is_refused_under_another_key
          timed plant_one_file_refused_late plant one-file-refused-late \
            'k2-mpc-base/session::one_file_tests::a_file_open_as_one_doc_is_refused_under_another_key' \
            crates/base/src/session/one_file_tests.rs 'no doc made for it' MPC_BETA_PLANT=one-file-refused-late \
            -- tests -p k2-mpc-base --lib session::one_file_tests::a_file_open_as_one_doc_is_refused_under_another_key
          timed plant_open_files_by_identity_alone plant open-files-by-identity-alone \
            'k2-mpc-base/session::one_file_tests::a_file_an_app_just_saved_is_still_the_first_docs' \
            crates/base/src/session/one_file_tests.rs 'a second session on one file' MPC_BETA_PLANT=open-files-by-identity-alone \
            -- tests -p k2-mpc-base --lib session::one_file_tests::a_file_an_app_just_saved_is_still_the_first_docs
          timed plant_open_files_trusts_the_identity plant open-files-trusts-the-identity \
            'k2-mpc-base/session::one_file_tests::an_identity_on_another_file_refuses_nobody' \
            crates/base/src/session/one_file_tests.rs 'the other file opens' MPC_BETA_PLANT=open-files-trusts-the-identity \
            -- tests -p k2-mpc-base --lib session::one_file_tests::an_identity_on_another_file_refuses_nobody
          timed plant_open_files_keeps_a_closed_entry plant open-files-keeps-a-closed-entry \
            'k2-mpc-base/session::one_file_tests::a_session_gone_leaves_its_file_free' \
            crates/base/src/session/one_file_tests.rs 'the file is free' MPC_BETA_PLANT=open-files-keeps-a-closed-entry \
            -- tests -p k2-mpc-base --lib session::one_file_tests::a_session_gone_leaves_its_file_free
          # a connection's own id (session/native_beta_tests/connection_ids.rs), on both engines: the
          # writer's told instead, as it was; which connection made a change not stored; its marks
          # never dropped; a compacted change's writer guessed from its author, as it was, or not
          # kept at the compaction; a standard doc's writers retired by a stop, as they were
          timed control_connection_ids control connection-ids -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_wire_id_is_the_writers plant wire-id-is-the-writers \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own | crates/base/src/session/native_beta_tests/connection_ids.rs | change is not its own
             k2-mpc-base/session::native_beta_tests::connection_ids::the_command_lines_changes_are_not_a_sleeping_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | not the command line
             k2-mpc-base/session::native_beta_tests::connection_ids::carets_and_the_roster_name_the_connection | crates/base/src/session/native_beta_tests/connection_ids.rs | its own id
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else
             k2-mpc-base/session::native_beta_tests::connection_ids::a_reclaim_that_keeps_its_writer_keeps_its_id
             k2-mpc-base/session::native_beta_tests::connection_ids::a_writer_and_a_connections_id_are_never_the_same_number
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_purge_or_a_rewrite_no_change_is_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::from_before_the_window_a_tab_gets_the_whole_text
             k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year
             k2-mpc-base/session::native_beta_tests::connection_ids::a_deleted_docs_marks_go' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=wire-id-is-the-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_life_marks_not_stored plant life-marks-not-stored \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_sleeping_tab_never_takes_the_next_holders_changes_for_its_own | crates/base/src/session/native_beta_tests/connection_ids.rs | after a restart, its own
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else | crates/base/src/session/native_beta_tests/connection_ids.rs | its own edit alone
             k2-mpc-base/session::native_beta_tests::connection_ids::a_reclaim_that_keeps_its_writer_keeps_its_id
             k2-mpc-base/session::native_beta_tests::connection_ids::a_writer_and_a_connections_id_are_never_the_same_number
             k2-mpc-base/session::native_beta_tests::connection_ids::after_a_purge_or_a_rewrite_no_change_is_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year
             k2-mpc-base/session::native_beta_tests::connection_ids::a_deleted_docs_marks_go' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=life-marks-not-stored \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_life_marks_never_dropped plant life-marks-never-dropped \
            'k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'the marks after a year' MPC_BETA_PLANT=life-marks-never-dropped \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::connection_ids
          # (after_a_purge_or_a_rewrite_no_change_is_another_tabs caught it only in its native arm's
          # rewrite back to the standard engine, which the one-way switch retired: its purge arm and
          # the rewrite to the native engine never reach a compacted writer, so it is not named here)
          timed plant_compacted_writer_guessed plant compacted-writer-guessed \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | only its own' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'row: ' MPC_BETA_PLANT=compacted-writer-guessed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids
          timed plant_compacted_writers_not_kept plant compacted-writers-not-kept \
            'k2-mpc-base/session::native_beta_tests::connection_ids::a_compacted_change_is_never_another_tabs | crates/base/src/session/native_beta_tests/connection_ids.rs | what it deleted too
             k2-mpc-base/session::native_beta_tests::connection_ids::what_a_compaction_keeps_levels_off' \
            crates/base/src/session/native_beta_tests/connection_ids.rs 'one for each change of writer' MPC_BETA_PLANT=compacted-writers-not-kept \
            -- tests -p k2-mpc-base --lib session::native_beta_tests::connection_ids
          timed plant_standard_writers_retired plant standard-writers-retired \
            'k2-mpc-base/session::native_beta_tests::connection_ids::after_a_kill_a_tab_finds_its_own_edit_and_nothing_else | crates/base/src/session/native_beta_tests/connection_ids.rs | the writer
             k2-mpc-base/session::grouped_commit_tests::a_tab_that_saw_a_lost_change_takes_nothing_for_its_own | crates/base/src/session/grouped_commit_tests.rs | no new writer
             k2-mpc-base/session::grouped_commit_tests::a_lost_version_is_refused_and_no_id_is_reissued' \
            crates/base/src/session/grouped_commit_tests.rs 'keeps its writer' MPC_BETA_PLANT=standard-writers-retired \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::connection_ids session::grouped_commit_tests
          # a reader with a device key counted as a writer of the doc, as it was
          timed control_writers_cap control writers-cap -- tests -p k2-mpc-base --test writers_cap
          timed plant_reader_counts_writer plant reader-counts-writer \
            'k2-mpc-base::writers_cap/cap_a_reader_takes_no_room' \
            crates/base/tests/writers_cap.rs 'row: Tab: p2 may write, and can' MPC_STRUCT_MUTANT=reader-counts-writer \
            -- tests -p k2-mpc-base --test writers_cap
          # the shared writer (MPC_BETA_PLANT, the kit's lib with the native engine): a doc at its
          # writers cap, where everybody who comes after writes under its one shared writer
          # (session/native_beta_tests/shared_writer.rs); each plant alone over that module, but
          # shared-writer-owned, over its named rows alone (the rows that run a script in a full
          # doc and its twin stop at the twin's control, more writers owned than people who own one)
          timed control_shared_writer control shared-writer -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_shared_writer_not_stored plant shared-writer-not-stored \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_thousand_visits_to_a_full_doc_add_no_writer
             k2-mpc-base/session::native_beta_tests::shared_writer::a_copied_store_never_continues_a_native_shared_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | the one before is forgotten
             k2-mpc-base/session::native_beta_tests::shared_writer::a_damaged_shared_writer_row_costs_a_new_writer_alone | crates/base/src/session/native_beta_tests/shared_writer.rs | a row of 0: a new one
             k2-mpc-base/session::native_beta_tests::shared_writer::a_shared_writer_is_remembered_with_its_first_change | crates/base/src/session/native_beta_tests/shared_writer.rs | with the first change
             k2-mpc-base/session::native_beta_tests::shared_writer::a_shared_writer_near_the_end_of_its_clocks_is_followed_by_another | crates/base/src/session/native_beta_tests/shared_writer.rs | row: Yrs: [], []
             k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_finds_its_own_changes_alone_under_the_shared_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | compacted by an older kit: all nobody
             k2-mpc-base/session::native_beta_tests::shared_writer::a_year_of_weekly_stops_adds_a_shared_writer_a_stop_on_native_alone | crates/base/src/session/native_beta_tests/shared_writer.rs | after 52 stops
             k2-mpc-base/session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared | crates/base/src/session/native_beta_tests/shared_writer.rs | again at the next load
             k2-mpc-base/session::native_beta_tests::shared_writer::an_erasure_that_landed_before_a_failure_is_the_shared_writers_once | crates/base/src/session/native_beta_tests/shared_writer.rs | row written once
             k2-mpc-base/session::native_beta_tests::shared_writer::an_edit_that_landed_before_a_failure_is_the_shared_writers_once | crates/base/src/session/native_beta_tests/shared_writer.rs | row written once' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'row: Yrs: one shared writer' MPC_BETA_PLANT=shared-writer-not-stored \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_shared_writer_owned plant shared-writer-owned \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_thousand_visits_to_a_full_doc_add_no_writer
             k2-mpc-base/session::native_beta_tests::shared_writer::a_damaged_shared_writer_row_costs_a_new_writer_alone | crates/base/src/session/native_beta_tests/shared_writer.rs | row: Yrs, a row of 0
             k2-mpc-base/session::native_beta_tests::shared_writer::a_doc_with_a_hundred_writers_is_set_to_one_and_back | crates/base/src/session/native_beta_tests/shared_writer.rs | not one writer more
             k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_that_shared_is_told_its_changes_are_its_own | crates/base/src/session/native_beta_tests/shared_writer.rs | every change under its id is its own
             k2-mpc-base/session::native_beta_tests::shared_writer::a_year_of_weekly_stops_adds_a_shared_writer_a_stop_on_native_alone | crates/base/src/session/native_beta_tests/shared_writer.rs | row: Yrs
             k2-mpc-base/session::native_beta_tests::shared_writer::at_a_cap_of_one_everybody_shares_from_the_start | crates/base/src/session/native_beta_tests/shared_writer.rs | cap 1, cy first: no writer past the cap
             k2-mpc-base/session::native_beta_tests::shared_writer::past_the_cap_everybody_writes_under_one_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | cap 4, cy first: no writer past the cap
             k2-mpc-base/session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared | crates/base/src/session/native_beta_tests/shared_writer.rs | again at the next load
             k2-mpc-base/session::native_beta_tests::shared_writer::whoever_comes_back_to_a_full_doc_takes_no_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | not one writer more
             k2-mpc-base/session::native_beta_tests::shared_writer::two_people_in_one_word_under_one_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer
             k2-mpc-base/session::native_beta_tests::shared_writer::an_outside_save_tells_each_of_their_own_text | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer
             k2-mpc-base/session::native_beta_tests::shared_writer::one_of_two_people_under_one_writer_is_erased | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer
             k2-mpc-base/session::native_beta_tests::shared_writer::turns_inside_one_word_within_one_group_of_commits | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer
             k2-mpc-base/session::native_beta_tests::shared_writer::back_on_a_writer_of_ones_own_the_shared_text_stays_ones_own | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer
             k2-mpc-base/session::native_beta_tests::shared_writer::after_a_compaction_shared_text_is_still_each_persons | crates/base/src/session/native_beta_tests/shared_writer.rs | past the cap nobody owns a writer' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'row: Yrs: no writer more is owned' MPC_BETA_PLANT=shared-writer-owned \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer::a_thousand_visits_to_a_full_doc_add_no_writer \
               session::native_beta_tests::shared_writer::a_damaged_shared_writer_row_costs_a_new_writer_alone session::native_beta_tests::shared_writer::a_doc_with_a_hundred_writers_is_set_to_one_and_back \
               session::native_beta_tests::shared_writer::a_tab_that_shared_is_told_its_changes_are_its_own session::native_beta_tests::shared_writer::a_year_of_weekly_stops_adds_a_shared_writer_a_stop_on_native_alone \
               session::native_beta_tests::shared_writer::at_a_cap_of_one_everybody_shares_from_the_start session::native_beta_tests::shared_writer::past_the_cap_everybody_writes_under_one_writer \
               session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared session::native_beta_tests::shared_writer::whoever_comes_back_to_a_full_doc_takes_no_writer \
               session::native_beta_tests::shared_writer::two_people_in_one_word_under_one_writer session::native_beta_tests::shared_writer::an_outside_save_tells_each_of_their_own_text \
               session::native_beta_tests::shared_writer::one_of_two_people_under_one_writer_is_erased session::native_beta_tests::shared_writer::turns_inside_one_word_within_one_group_of_commits \
               session::native_beta_tests::shared_writer::back_on_a_writer_of_ones_own_the_shared_text_stays_ones_own session::native_beta_tests::shared_writer::after_a_compaction_shared_text_is_still_each_persons
          # a native change under the shared writer that landed before the session found the doc out
          # of step: kept as landed only after the check (as it was), so it is told and written again;
          # one plant for a purge's path and one for a change's commit
          timed plant_purge_shared_told_after_the_check plant purge-shared-told-after-the-check \
            'k2-mpc-base/session::native_beta_tests::shared_writer::an_erasure_that_landed_before_a_failure_is_the_shared_writers_once' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'told once' MPC_BETA_PLANT=purge-shared-told-after-the-check \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer::an_erasure_that_landed_before_a_failure
          timed plant_commit_shared_told_after_the_check plant commit-shared-told-after-the-check \
            'k2-mpc-base/session::native_beta_tests::shared_writer::an_edit_that_landed_before_a_failure_is_the_shared_writers_once' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'told once' MPC_BETA_PLANT=commit-shared-told-after-the-check \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer::an_edit_that_landed_before_a_failure
          timed plant_shared_writer_ignores_the_incarnation plant shared-writer-ignores-the-incarnation \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_copied_store_never_continues_a_native_shared_writer
             k2-mpc-base/session::native_beta_tests::shared_writer::a_year_of_weekly_stops_adds_a_shared_writer_a_stop_on_native_alone' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'row: Native' MPC_BETA_PLANT=shared-writer-ignores-the-incarnation \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_shared_writer_taken_unread plant shared-writer-taken-unread \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_damaged_shared_writer_row_costs_a_new_writer_alone' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'a row of 0: "s" is written, not refused' MPC_BETA_PLANT=shared-writer-taken-unread \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_sharing_untold plant sharing-untold \
            'k2-mpc-base/session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared
             k2-mpc-base/session::native_beta_tests::shared_writer::an_erasure_that_landed_before_a_failure_is_the_shared_writers_once
             k2-mpc-base/session::native_beta_tests::shared_writer::an_edit_that_landed_before_a_failure_is_the_shared_writers_once' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'once, with the first' MPC_BETA_PLANT=sharing-untold \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_sharing_told_at_one plant sharing-told-at-one \
            'k2-mpc-base/session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'silent at one' MPC_BETA_PLANT=sharing-told-at-one \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_shared_text_is_ones_own plant shared-text-is-ones-own \
            'k2-mpc-base/session::native_beta_tests::shared_writer::turns_inside_one_word_within_one_group_of_commits
             k2-mpc-base/session::native_beta_tests::shared_writer::after_a_compaction_shared_text_is_still_each_persons | crates/base/src/session/native_beta_tests/shared_writer.rs | cap 4: before the erasure
             k2-mpc-base/session::native_beta_tests::shared_writer::one_of_two_people_under_one_writer_is_erased | crates/base/src/session/native_beta_tests/shared_writer.rs | cap 4: the word is dee
             k2-mpc-base/session::native_beta_tests::shared_writer::only_a_full_doc_reads_authors_and_only_for_the_words_touched | crates/base/src/session/native_beta_tests/shared_writer.rs | full: one word of one change
             k2-mpc-base/session::native_beta_tests::shared_writer::two_people_in_one_word_under_one_writer | crates/base/src/session/native_beta_tests/shared_writer.rs | word is dee' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'cap 4: his word is hers now' MPC_BETA_PLANT=shared-text-is-ones-own \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_shared_run_is_its_first_authors plant shared-run-is-its-first-authors \
            'k2-mpc-base/session::native_beta_tests::shared_writer::two_people_in_one_word_under_one_writer
             k2-mpc-base/session::native_beta_tests::shared_writer::after_a_compaction_shared_text_is_still_each_persons | crates/base/src/session/native_beta_tests/shared_writer.rs | cap 4: before the erasure
             k2-mpc-base/session::native_beta_tests::shared_writer::back_on_a_writer_of_ones_own_the_shared_text_stays_ones_own | crates/base/src/session/native_beta_tests/shared_writer.rs | each goes on in their own word
             k2-mpc-base/session::native_beta_tests::shared_writer::one_of_two_people_under_one_writer_is_erased | crates/base/src/session/native_beta_tests/shared_writer.rs | as with a writer each' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'row: Yrs, cap 4' MPC_BETA_PLANT=shared-run-is-its-first-authors \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_log_names_the_shared_writer plant log-names-the-shared-writer \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_finds_its_own_changes_alone_under_the_shared_writer' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'row: Yrs: live: cy' MPC_BETA_PLANT=log-names-the-shared-writer \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_compacted_only_writer_guessed plant compacted-only-writer-guessed \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_finds_its_own_changes_alone_under_the_shared_writer' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'compacted by an older kit: all nobody' MPC_BETA_PLANT=compacted-only-writer-guessed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_handle_reclaim_untold plant handle-reclaim-untold \
            'k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_that_shared_is_told_its_changes_are_its_own' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'every change under its id is its own' MPC_BETA_PLANT=handle-reclaim-untold \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          timed plant_handles_are_writers plant handles-are-writers \
            'k2-mpc-base/session::native_beta_tests::shared_writer::whoever_comes_back_to_a_full_doc_takes_no_writer
             k2-mpc-base/session::native_beta_tests::shared_writer::a_tab_that_shared_is_told_its_changes_are_its_own | crates/base/src/session/native_beta_tests/shared_writer.rs | and shares as before
             k2-mpc-base/session::native_beta_tests::shared_writer::the_host_hears_that_a_doc_is_shared | crates/base/src/session/native_beta_tests/shared_writer.rs | row: Native: once, with the first' \
            crates/base/src/session/native_beta_tests/shared_writer.rs 'a device key true, leaves: visit' MPC_BETA_PLANT=handles-are-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::shared_writer
          # a reclaim and an erasure where people share (MPC_STRUCT_MUTANT, tests/person_writers.rs):
          # each erasure plant keeps less of the load's leases than the one after it (the handles
          # dropped, then only the rows never written kept, then only the changed ones), so it
          # fails its own row and the rows of the plants after it; a reclaim of an earlier load's
          # handle told the current version fails both rows that ask for the loaded one
          timed control_person_writers control person-writers -- tests -p k2-mpc-base --test person_writers
          timed plant_handle_reclaim_current_version plant handle-reclaim-current-version \
            'k2-mpc-base::person_writers/a_handle_from_an_earlier_load_is_told_the_version_the_doc_was_loaded_at
             k2-mpc-base::person_writers/r4_ended_process_then_expiry_tells_the_loaded_end | crates/base/tests/person_writers.rs | row: cap 1: told the version the doc was loaded at' \
            crates/base/tests/person_writers.rs 'row: cap 1: ada is told her lease ended at the version the doc was loaded at' MPC_STRUCT_MUTANT=handle-reclaim-current-version \
            -- tests -p k2-mpc-base --test person_writers
          timed plant_purge_drops_handles plant purge-drops-handles \
            'k2-mpc-base::person_writers/a_sharing_tab_reclaiming_after_an_erasure_is_told_its_own_lease_end
             k2-mpc-base::person_writers/a_tab_on_a_parked_writer_keeps_its_lease_through_an_erasure | crates/base/tests/person_writers.rs | row: B is told the version its own lease ended at
             k2-mpc-base::person_writers/a_tab_that_wrote_before_an_erasure_is_told_an_end_after_its_last_change | crates/base/tests/person_writers.rs | row: cap 0: ada is told an end after her own last change' \
            crates/base/tests/person_writers.rs 'row: cap 1: ada is told the version her own lease ended at' MPC_STRUCT_MUTANT=purge-drops-handles \
            -- tests -p k2-mpc-base --test person_writers
          timed plant_purge_keeps_only_unstored plant purge-keeps-only-unstored \
            'k2-mpc-base::person_writers/a_tab_on_a_parked_writer_keeps_its_lease_through_an_erasure
             k2-mpc-base::person_writers/a_tab_that_wrote_before_an_erasure_is_told_an_end_after_its_last_change | crates/base/tests/person_writers.rs | row: cap 0: ada is told an end after her own last change' \
            crates/base/tests/person_writers.rs 'row: B is told the version its own lease ended at' MPC_STRUCT_MUTANT=purge-keeps-only-unstored \
            -- tests -p k2-mpc-base --test person_writers
          timed plant_purge_keeps_only_dirty plant purge-keeps-only-dirty \
            'k2-mpc-base::person_writers/a_tab_that_wrote_before_an_erasure_is_told_an_end_after_its_last_change' \
            crates/base/tests/person_writers.rs 'row: cap 0: ada is told an end after her own last change' MPC_STRUCT_MUTANT=purge-keeps-only-dirty \
            -- tests -p k2-mpc-base --test person_writers
          # ids and tags where people share (MPC_STRUCT_MUTANT, tests/mint.rs)
          timed control_mint control mint -- tests -p k2-mpc-base --test mint
          timed plant_logged_ids_ignored plant logged-ids-ignored \
            'k2-mpc-base::mint/a_fresh_id_after_a_reload_is_never_an_owned_one' \
            crates/base/tests/mint.rs 'drawn again after a reload' MPC_STRUCT_MUTANT=logged-ids-ignored \
            -- tests -p k2-mpc-base --test mint
          timed plant_shared_writer_tag plant shared-writer-tag \
            'k2-mpc-base::mint/people_who_share_a_writer_mint_apart' \
            crates/base/tests/mint.rs 'row: a tag each' MPC_STRUCT_MUTANT=shared-writer-tag \
            -- tests -p k2-mpc-base --test mint
          # one document's damaged rows, or a later kit's keys, keeping the whole store shut
          # rows of a doc that follow from its other rows, or from its file, made again (damaged_rows.rs):
          # the call refused, as it was; what the file held taken as in step over somebody's save
          timed plant_rb_unread_version_shuts_the_doc plant unread-version-shuts-the-doc \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_unreadable_version_is_that_versions_alone' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the doc works' MPC_BETA_PLANT=unread-version-shuts-the-doc \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_unreadable_version_is_that_versions_alone
          timed plant_rb_unread_version_not_told_in_a_purge plant unread-version-not-told-in-a-purge \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_unreadable_version_is_that_versions_alone' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the purge says it' MPC_BETA_PLANT=unread-version-not-told-in-a-purge \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_unreadable_version_is_that_versions_alone
          # a purge whose listing of unreadable versions fails after its commit: the listing's
          # error made the purge's again, caught at the row's own assert
          timed control_purge_event control purge-event -- tests -p k2-mpc-base --lib purge_event_tests
          timed plant_purge_stops_at_unread_versions plant purge-stops-at-unread-versions \
            'k2-mpc-base/session::purge_event_tests::a_purge_whose_unread_listing_fails_after_its_commit_finishes' \
            crates/base/src/session/purge_event_tests.rs "answers Ok after its commit" MPC_BETA_PLANT=purge-stops-at-unread-versions \
            -- tests -p k2-mpc-base --lib purge_event_tests
          timed plant_rb_lost_provenance_forgotten plant lost-provenance-forgotten \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_persons_removal_says_what_lost_provenance_leaves_open' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'lost true' MPC_BETA_PLANT=lost-provenance-forgotten \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::a_persons_removal_says_what_lost_provenance_leaves_open
          timed plant_rb_counts_not_rebuilt plant counts-not-rebuilt \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_damaged_count_is_counted_again' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the doc opens' MPC_BETA_PLANT=counts-not-rebuilt \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::a_damaged_count_is_counted_again
          # an undo step rebuilt from the store (session/undo_rebuild_tests.rs): its cost read from the
          # revert window's index straight, not as its other readers read it
          timed plant_ur_rebuild_cost_uncounted plant rebuild-cost-uncounted \
            'k2-mpc-base/session::undo_rebuild_tests::a_rebuilt_steps_cost_reads_a_damaged_index_as_its_other_readers_do' \
            crates/base/src/session/undo_rebuild_tests.rs 'answers as the twin' MPC_BETA_PLANT=rebuild-cost-uncounted \
            -- tests -p k2-mpc-base --lib session::undo_rebuild_tests::a_rebuilt_steps_cost_reads_a_damaged_index_as_its_other_readers_do
          # the byte bound (live/steps.rs): every step's fixed part left out of the count, so a typing
          # group's change list grows past it
          timed plant_ur_undo_fixed_uncounted plant undo-fixed-uncounted \
            'k2-mpc-base/session::undo_rebuild_tests::a_typing_group_closes_at_the_byte_bound' \
            crates/base/src/session/undo_rebuild_tests.rs 'within the bound' MPC_BETA_PLANT=undo-fixed-uncounted \
            -- tests -p k2-mpc-base --lib session::undo_rebuild_tests::a_typing_group_closes_at_the_byte_bound
          timed plant_rb_sync_not_rebuilt plant sync-not-rebuilt \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'it goes on' MPC_BETA_PLANT=sync-not-rebuilt \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs
          timed plant_rb_sync_rebuilt_over_a_save plant sync-rebuilt-over-a-save \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the doc refuses' MPC_BETA_PLANT=sync-rebuilt-over-a-save \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::a_damaged_sync_row_is_made_again_only_where_the_file_is_the_docs
          timed plant_rb_damaged_provenance_refuses plant damaged-provenance-refuses \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_damaged_provenance_row_is_passed_over' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'it takes a change' MPC_BETA_PLANT=damaged-provenance-refuses \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::a_damaged_provenance_row_is_passed_over
          # packed provenance (store/prov_runs.rs): a row under another key than its value's, read
          timed plant_pr_packed_row_key_unchecked plant packed-row-key-unchecked \
            'k2-mpc-base/store::prov_runs_tests::a_packed_row_that_cant_be_used_is_passed_over' \
            crates/base/src/store/prov_runs_tests.rs 'answers as the twin' MPC_BETA_PLANT=packed-row-key-unchecked \
            -- tests -p k2-mpc-base --lib store::prov_runs_tests::a_packed_row_that_cant_be_used_is_passed_over
          # setting a damaged doc aside (session/grouped_commit_tests/damaged_rows/set_aside.rs): a
          # healthy one taken too; what its file never got told to nobody; a doc whose own row is
          # damaged deleted with nothing but that row; the move left to its group
          timed plant_sa_healthy_doc_set_aside plant healthy-doc-set-aside \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::set_aside::a_healthy_doc_is_never_set_aside' \
            crates/base/src/session/grouped_commit_tests/damaged_rows/set_aside.rs 'refused' MPC_BETA_PLANT=healthy-doc-set-aside \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::set_aside::a_healthy_doc_is_never_set_aside
          timed plant_sa_aside_drops_the_last_words plant aside-drops-the-last-words \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::set_aside::nobody_loses_a_word_typed_in_a_doc_set_aside' \
            crates/base/src/session/grouped_commit_tests/damaged_rows/set_aside.rs 'the word is in the answer' MPC_BETA_PLANT=aside-drops-the-last-words \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::set_aside::nobody_loses_a_word_typed_in_a_doc_set_aside
          timed plant_sa_damaged_doc_undeletable plant damaged-doc-undeletable \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::set_aside::a_space_with_a_damaged_doc_is_deleted_whole' \
            crates/base/src/session/grouped_commit_tests/damaged_rows/set_aside.rs 'the space goes' MPC_BETA_PLANT=damaged-doc-undeletable \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::set_aside::a_space_with_a_damaged_doc_is_deleted_whole
          timed plant_sa_barrier_skipped_set_aside plant barrier-skipped-set-aside \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::set_aside::a_file_set_aside_twice_has_two_entries_and_a_purge_names_them' \
            crates/base/src/session/grouped_commit_tests/damaged_rows/set_aside.rs 'on disk when the call returns' MPC_BETA_PLANT=barrier-skipped-set-aside \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::set_aside::a_file_set_aside_twice_has_two_entries_and_a_purge_names_them
          timed plant_sa_aside_copies_keep_the_old_name plant aside-copies-keep-the-old-name \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::set_aside::every_copy_of_a_file_is_found_and_goes_at_once' \
            crates/base/src/session/grouped_commit_tests/damaged_rows/set_aside.rs 'found by the file' MPC_BETA_PLANT=aside-copies-keep-the-old-name \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::set_aside::every_copy_of_a_file_is_found_and_goes_at_once
          timed plant_damaged_doc_shuts_the_store plant damaged-doc-shuts-the-store \
            'k2-mpc-base/store::tests::a_damaged_doc_never_shuts_the_store_after_a_stop | crates/base/src/store/tests.rs | the store opens
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'docs (its own), Garbage, stored false, after a stop: the store opens' MPC_BETA_PLANT=damaged-doc-shuts-the-store \
            -- tests -p k2-mpc-base --lib store::tests::a_damaged_doc_never_shuts_the_store_after_a_stop session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_damaged_snapshot_shuts_the_store plant damaged-snapshot-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | , after a stop: the store opens
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | : the store opens: Corrupt' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'snapshots (its own), Garbage, stored false, after a stop: the store opens' MPC_BETA_PLANT=damaged-snapshot-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_damaged_version_shuts_the_store plant damaged-version-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'blob_versions (its own), Garbage, stored true, after a close: the store opens' MPC_BETA_PLANT=damaged-version-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_damaged_removal_shuts_the_store plant damaged-removal-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'doc_removals (put there), Garbage, stored false, after a close: the store opens' MPC_BETA_PLANT=damaged-removal-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          # a doc the recovery couldn't read: given versions again, or its kept ones called lost
          timed plant_skipped_doc_loads plant skipped-doc-loads \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again
             k2-mpc-base/store::tests::a_doc_a_recovery_skipped_is_given_no_version_again | crates/base/src/store/tests.rs | row: no version' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'given out twice' MPC_BETA_PLANT=skipped-doc-loads \
            -- tests -p k2-mpc-base --lib store::tests::a_doc_a_recovery_skipped_is_given_no_version_again session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_skipped_doc_not_noted plant skipped-doc-not-noted \
            'k2-mpc-base/store::tests::a_doc_a_recovery_skipped_is_given_no_version_again' \
            crates/base/src/store/tests.rs 'row: no version' MPC_BETA_PLANT=skipped-doc-not-noted \
            -- tests -p k2-mpc-base --lib store::tests::a_doc_a_recovery_skipped_is_given_no_version_again session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_newest_not_from_changes plant newest-not-from-changes \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs ': after its last change' MPC_BETA_PLANT=newest-not-from-changes \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          # a removal list's entry that doesn't decode, and the file it names kept
          timed control_unread_removal control unread-removal -- tests -p k2-mpc-base --test chunked_versions an_unreadable_removal_entry_never_keeps_its_file
          timed plant_segments_not_swept_at_open plant segments-not-swept-at-open \
            'k2-mpc-base::chunked_versions/an_unreadable_removal_entry_never_keeps_its_file' \
            crates/base/tests/chunked_versions.rs 'row: the open deleted' MPC_CHUNK_PLANT=segments-not-swept-at-open \
            -- tests -p k2-mpc-base --test chunked_versions an_unreadable_removal_entry_never_keeps_its_file
          timed plant_unread_clock_refuses_the_catch_up plant unread-clock-refuses-the-catch-up \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs ': clocks, garbage: the tab is told' MPC_BETA_PLANT=unread-clock-refuses-the-catch-up \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          # an unreadable run refused where it is read: a load reads the runs too (the ids they name), so
          # the plant shuts the doc first, at each row's "the doc opens" (the doc it names)
          timed plant_unread_run_refuses_the_catch_up plant unread-run-refuses-the-catch-up \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | a later kit'\''s run: the doc opens
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut | crates/base/src/session/grouped_commit_tests/damaged_rows.rs | the doc it names: open: MPC-E503 store record is damaged: a run'\''s key' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'run: the tab is told' MPC_BETA_PLANT=unread-run-refuses-the-catch-up \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          # the same refusal in the catch-up's own read of the runs alone: the doc opens, and the
          # tab is refused what it missed
          timed plant_unread_run_refuses_only_the_catch_up plant unread-run-refuses-only-the-catch-up \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'a later kit'\''s run: the tab is told' MPC_BETA_PLANT=unread-run-refuses-only-the-catch-up \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_unread_run_stops_the_compaction plant unread-run-stops-the-compaction \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs ': the log is folded' MPC_BETA_PLANT=unread-run-stops-the-compaction \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_unread_floor_shuts_the_store plant unread-floor-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'seq_floor/later = 9, after a stop: the store opens' MPC_BETA_PLANT=unread-floor-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_unread_mark_shuts_the_store plant unread-mark-shuts-the-store \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'life/later = 9, after a stop: the store opens' MPC_BETA_PLANT=unread-mark-shuts-the-store \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_unread_mark_shuts_the_doc plant unread-mark-shuts-the-doc \
            'k2-mpc-base/session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut
             k2-mpc-base/session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again' \
            crates/base/src/session/grouped_commit_tests/damaged_rows.rs 'the doc it names: ' MPC_BETA_PLANT=unread-mark-shuts-the-doc \
            -- tests -p k2-mpc-base --lib session::grouped_commit_tests::damaged_rows::one_docs_damaged_rows_keep_no_other_doc_shut session::grouped_commit_tests::damaged_rows::keys_of_a_later_kit_keep_nothing_shut session::grouped_commit_tests::damaged_rows::a_number_no_doc_can_have_never_starts_its_versions_again session::grouped_commit_tests::damaged_rows::a_version_with_its_change_kept_is_never_called_lost session::grouped_commit_tests::damaged_rows::a_tab_catches_up_whatever_became_of_who_made_a_change
          timed plant_person_row_as_before plant person-row-as-before \
            'k2-mpc-base/store::tests::person_writer_rows' \
            crates/base/src/store/tests.rs 'read by this kit' MPC_BETA_PLANT=person-row-as-before \
            -- tests -p k2-mpc-base --lib -E 'test(=store::tests::person_writer_rows)'
          # a write-back an ended process left in flight, given up when the file couldn't be read at
          # the next open, as it was (MPC_BETA_PLANT, the kit's lib, session/unread_write_tests.rs)
          timed control_unread_write control unread-write -- tests -p k2-mpc-base --lib session::unread_write_tests
          timed plant_unread_write_given_up plant unread-write-given-up \
            'k2-mpc-base/session::unread_write_tests::a_text_write_is_recognised_after_a_failed_read
             k2-mpc-base/session::unread_write_tests::a_text_write_is_recognised_when_its_file_is_back
             k2-mpc-base/session::unread_write_tests::an_any_file_write_is_recognised_when_its_file_is_back | crates/base/src/session/unread_write_tests.rs | nobody else' \
            crates/base/src/session/unread_write_tests.rs 'is there once' MPC_BETA_PLANT=unread-write-given-up \
            -- tests -p k2-mpc-base --lib session::unread_write_tests
          # a file another program has (MPC_BETA_PLANT, the kit's lib, session/file_in_use_tests.rs):
          # an open that doesn't wait, a read that goes on where the refused one stood, the system's
          # error as it was
          timed control_file_in_use control file-in-use -- tests -p k2-mpc-base --lib session::file_in_use_tests
          timed plant_open_never_waits plant open-never-waits \
            'k2-mpc-base/session::file_in_use_tests::an_open_waits_a_moment_for_a_file_in_use' \
            crates/base/src/session/file_in_use_tests.rs 'it opens' MPC_BETA_PLANT=open-never-waits \
            -- tests -p k2-mpc-base --lib session::file_in_use_tests::an_open_waits_a_moment_for_a_file_in_use
          timed plant_read_goes_on_after_a_wait plant read-goes-on-after-a-wait \
            'k2-mpc-base/session::file_in_use_tests::an_open_waits_a_moment_for_a_file_in_use' \
            crates/base/src/session/file_in_use_tests.rs 'with no save besides' MPC_BETA_PLANT=read-goes-on-after-a-wait \
            -- tests -p k2-mpc-base --lib session::file_in_use_tests::an_open_waits_a_moment_for_a_file_in_use
          timed plant_in_use_said_raw plant in-use-said-raw \
            'k2-mpc-base/session::file_in_use_tests::a_file_that_stays_in_use_is_refused_in_plain_words' \
            crates/base/src/session/file_in_use_tests.rs 'in plain words' MPC_BETA_PLANT=in-use-said-raw \
            -- tests -p k2-mpc-base --lib session::file_in_use_tests::a_file_that_stays_in_use_is_refused_in_plain_words
          timed control_cut_queue control cut-queue -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_duty_ignored plant duty-ignored \
            'k2-mpc-base/session::cut_queue_tests::the_duty_gap_follows_a_measured_cut' \
            crates/base/src/session/cut_queue_tests.rs 'inside the gap' MPC_BETA_PLANT=duty-ignored \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_forced_waits_for_idle plant forced-waits-for-idle \
            'k2-mpc-base/session::cut_queue_tests::a_due_doc_is_queued_with_the_cadences_reason
             k2-mpc-base/session::cut_queue_tests::a_forced_cut_runs_while_editing_goes_on' \
            crates/base/src/session/cut_queue_tests.rs 'cut while not idle' MPC_BETA_PLANT=forced-waits-for-idle \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_idle_ignored plant idle-ignored \
            'k2-mpc-base/session::cut_queue_tests::a_due_doc_is_queued_with_the_cadences_reason
             k2-mpc-base/session::cut_queue_tests::the_queue_waits_for_idle' \
            crates/base/src/session/cut_queue_tests.rs 'row:' MPC_BETA_PLANT=idle-ignored \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_queue_runs_two plant queue-runs-two \
            'k2-mpc-base/session::cut_queue_tests::the_queue_hands_out_one_cut_at_a_time' \
            crates/base/src/session/cut_queue_tests.rs 'no second cut' MPC_BETA_PLANT=queue-runs-two \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed plant_refused_dropped plant refused-dropped \
            'k2-mpc-base/session::cut_queue_tests::a_refused_cut_stays_queued_and_is_retried' \
            crates/base/src/session/cut_queue_tests.rs 'stays queued' MPC_BETA_PLANT=refused-dropped \
            -- tests -p k2-mpc-base --lib session::cut_queue_tests
          timed control_native_exits control native-exits -- tests -p k2-mpc-base --lib errors::tests
          timed plant_native_exit_drift plant native-exit-drift \
            'k2-mpc-base/errors::tests::every_variant_maps_to_a_live_id_with_its_exit
             k2-mpc-base/errors::tests::native_refusals_exit_as_their_standard_twins' \
            crates/base/src/errors/tests.rs 'MPC-E721' MPC_BETA_PLANT=native-exit-drift \
            -- tests -p k2-mpc-base --lib errors::tests
          timed control_memory_release control memory-release -- tests -p k2-mpc-base --lib memory::tests
          timed plant_release_skipped plant release-skipped \
            'k2-mpc-base/memory::tests::freed_memory_leaves_the_process' \
            crates/base/src/memory.rs 'the freed memory left the process' MPC_BETA_PLANT=release-skipped \
            -- tests -p k2-mpc-base --lib memory::tests
          # undo --steps N as one change (undo spec v1.15; MPC_BETA_PLANT, the kit's lib):
          # session/undo_atomic_tests.rs, each plant alone over its module. A request's steps
          # committed one change each fails the one-change asserts (and the differential row's,
          # which sees no insertion a later step deleted left out); the merge dropping a hunk fails
          # the comparison with the steps one by one, and giving one restored character a wrong
          # root fails it and the first row's roots; the provenance map indexing a change hunk by
          # hunk fails I1 in its own row
          timed control_undo_atomic control undo-atomic -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed plant_steps_applied_separately plant steps-applied-separately \
            'k2-mpc-base/session::undo_atomic_tests::undo_and_redo_steps_are_one_change
             k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one
             k2-mpc-base/session::undo_atomic_tests::a_request_over_a_pre_format_5_revert_is_one_change' \
            crates/base/src/session/undo_atomic_tests.rs 'one change' MPC_BETA_PLANT=steps-applied-separately \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          # the two merge plants: a test build checks each undo step as it is pushed (rebuilt from
          # the store and compared, `live/steps.rs`), and the redo step a planted merge's change
          # makes is rebuilt otherwise than the plan held it, so that check is the first to fail
          # (rightly) in the rows that push one; the pre-format-5 row's step is held for good (its
          # record has no roots: nothing is rebuilt) and fails at its own assertion
          timed plant_merge_drops_hunk plant merge-drops-hunk \
            'k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one | crates/base/src/session/live/steps.rs | a step rebuilt otherwise than held' \
            crates/base/src/session/undo_atomic_tests.rs 'differs from the steps one by one' MPC_BETA_PLANT=merge-drops-hunk \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed plant_merge_wrong_root plant merge-wrong-root \
            'k2-mpc-base/session::undo_atomic_tests::undo_and_redo_steps_are_one_change | crates/base/src/session/live/steps.rs | a step rebuilt otherwise than held
             k2-mpc-base/session::undo_atomic_tests::merged_change_matches_steps_one_by_one | crates/base/src/session/live/steps.rs | a step rebuilt otherwise than held
             k2-mpc-base/session::undo_atomic_tests::a_request_over_a_pre_format_5_revert_is_one_change' \
            crates/base/src/session/undo_atomic_tests.rs 'differs' MPC_BETA_PLANT=merge-wrong-root \
            -- tests -p k2-mpc-base --lib session::undo_atomic_tests
          timed control_prov control prov -- tests -p k2-mpc-base --lib session::prov::tests
          timed plant_apply_runs_insert_before_remove plant apply-runs-insert-before-remove \
            'k2-mpc-base/session::prov::tests::a_change_moving_a_root_right_keeps_i1' \
            crates/base/src/session/prov.rs 'I1' MPC_BETA_PLANT=apply-runs-insert-before-remove \
            -- tests -p k2-mpc-base --lib session::prov::tests
          # the live size limit (Pack::max_file_bytes; MPC_BETA_PLANT, the kit's lib):
          # session/live_cap_tests.rs, each plant alone over its module. The check bypassed fails
          # every row that asserts a refusal past the cap (each write path, the fills, the doc
          # over the cap); the size counted as the text alone fails the CRLF rows with a BOM; a doc
          # at exactly the cap counted as past it fails the rows that land at exactly the cap
          timed control_live_cap control live-cap -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_skipped plant live-cap-skipped \
            'k2-mpc-base/session::live_cap_tests::lf_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::lf_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::edit_at_base_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::an_agent_verb_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::a_write_base_merge_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::an_undo_past_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::a_doc_over_the_cap_keeps_what_it_holds_and_can_shrink' \
            crates/base/src/session/live_cap_tests.rs 'refused past the cap' MPC_BETA_PLANT=live-cap-skipped \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_measures_text plant live-cap-measures-text \
            'k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_one_byte_over_the_cap_is_refused
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap' \
            crates/base/src/session/live_cap_tests.rs 'refused past the cap' MPC_BETA_PLANT=live-cap-measures-text \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          timed plant_live_cap_at_the_cap_refused plant live-cap-at-the-cap-refused \
            'k2-mpc-base/session::live_cap_tests::lf_a_change_to_exactly_the_cap_is_applied
             k2-mpc-base/session::live_cap_tests::crlf_bom_a_change_to_exactly_the_cap_is_applied
             k2-mpc-base/session::live_cap_tests::lf_filled_to_the_cap_reopens_live_with_its_file_at_the_cap
             k2-mpc-base/session::live_cap_tests::crlf_bom_filled_to_the_cap_reopens_live_with_its_file_at_the_cap' \
            crates/base/src/session/live_cap_tests.rs 'exactly the cap' MPC_BETA_PLANT=live-cap-at-the-cap-refused \
            -- tests -p k2-mpc-base --lib session::live_cap_tests
          # a keyed doc's deleted elements dropped at a tick, and a pack's key counters
          # (live/deck_drop.rs; MPC_BETA_PLANT, the kit's lib): session/live/deck_drop_tests.rs,
          # each plant alone over its module. no-kit-drop is the kit before the drop: every row
          # that needs one fails, the churn row and the marks-cap row at the limit. Each hold
          # bypassed fails its own row; a restore or a save without re-keying puts the dropped key
          # back; no retired mark lets the minter take the key again; an undo or revert of a field
          # of a dropped element answers something other than `dropped`; a counter checked at the
          # base refuses the second add; a counter lowered by a write goes down
          DT=crates/base/src/session/live/deck_drop_tests.rs
          DR=k2-mpc-base/session::live::deck_drop_tests
          timed control_deck_drop control deck-drop -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_no_kit_drop plant no-kit-drop \
            "$DR::undo_after_the_drop_answers_dropped | $DT | row undo: Yrs: no drop
             $DR::revert_after_the_drop_answers_dropped | $DT | row revert: Yrs: no drop
             $DR::an_outside_save_after_the_drop_rekeys | $DT | row save: Yrs: no drop
             $DR::a_restore_after_the_drop_rekeys | $DT | row restore: Yrs: no drop
             $DR::an_element_on_an_undo_stack_waits | $DT | not dropped once off every stack
             $DR::the_apps_open_version_holds_the_element | $DT | row bases: Yrs: not dropped
             $DR::a_read_base_holds_the_element | $DT | row bases: Yrs: not dropped
             $DR::a_dropped_key_is_never_inserted_again | $DT | row retired: Yrs: no drop
             $DR::a_pending_deletion_waits_for_its_approval | $DT | not dropped once approved
             $DR::a_root_not_opted_in_is_never_dropped | $DT | opt_in true
             $DR::sixty_days_of_rebuilds_stay_far_under_the_limit | $DT | KeyedAtLimit
             $DR::an_outside_save_leaves_the_retired_marks_alone | $DT | no drop, no mark
             $DR::a_dropped_element_that_cant_come_back_whole_is_refused_by_name | $DT | row cant-rekey: Yrs: no drop
             $DR::retired_marks_stay_within_the_writers_cap | $DT | KeyedAtLimit
             $DR::marks_fold_back_to_the_owned_writers_after_a_reload | $DT | row fold: Yrs: no drop before the reload
             $DR::a_re_let_handle_never_mints_a_dropped_key | $DT | row re-let: Yrs: no drop
             $DR::a_save_holding_an_unmarked_dropped_key_is_rekeyed | $DT | row save-rekey: Yrs unmarked: no drop
             $DR::a_save_holding_the_outside_participants_dropped_key_is_rekeyed | $DT | row save-own: Yrs: no drop" \
            "$DT" '' MPC_BETA_PLANT=no-kit-drop \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_drop_ignores_stacks plant drop-ignores-stacks \
            "$DR::an_element_on_an_undo_stack_waits" \
            "$DT" 'dropped while its delete is on a stack' MPC_BETA_PLANT=drop-ignores-stacks \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_drop_ignores_approvals plant drop-ignores-approvals \
            "$DR::a_pending_deletion_waits_for_its_approval" \
            "$DT" 'dropped while its deletion waits for approval' MPC_BETA_PLANT=drop-ignores-approvals \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_drop_ignores_bases plant drop-ignores-bases \
            "$DR::a_read_base_holds_the_element $DR::the_apps_open_version_holds_the_element" \
            "$DT" 'row bases: Yrs: dropped while' MPC_BETA_PLANT=drop-ignores-bases \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_restore_without_rekey plant restore-without-rekey \
            "$DR::a_restore_after_the_drop_rekeys | $DT | not re-keyed
             $DR::an_outside_save_after_the_drop_rekeys | $DT | not re-keyed
             $DR::a_dropped_element_that_cant_come_back_whole_is_refused_by_name | $DT | not refused by name
             $DR::a_save_holding_an_unmarked_dropped_key_is_rekeyed | $DT | row save-rekey: Yrs unmarked: not re-keyed
             $DR::a_save_holding_the_outside_participants_dropped_key_is_rekeyed | $DT | the first save wasn't re-keyed" \
            "$DT" '' MPC_BETA_PLANT=restore-without-rekey \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          # no retired mark: the minter takes a dropped key again (a present writer's, a re-let
          # handle's), and the one mark a save reads, the outside participant's own, is missing
          timed plant_drop_writes_no_marks plant drop-writes-no-marks \
            "$DR::a_dropped_key_is_never_inserted_again | $DT | after dropping
             $DR::an_element_on_an_undo_stack_waits | $DT | the retired mark are left
             $DR::an_outside_save_leaves_the_retired_marks_alone | $DT | no drop, no mark
             $DR::marks_fold_back_to_the_owned_writers_after_a_reload | $DT | row fold: Yrs: no mark of a handle before the reload
             $DR::a_re_let_handle_never_mints_a_dropped_key | $DT | a dropped key's number
             $DR::a_save_holding_an_unmarked_dropped_key_is_rekeyed | $DT | row save-rekey: Yrs folded: no mark while the walker is here
             $DR::a_save_holding_the_outside_participants_dropped_key_is_rekeyed | $DT | row save-own: Yrs: no mark for the outside participant" \
            "$DT" '' MPC_BETA_PLANT=drop-writes-no-marks \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          # the marks follow the writers that can still mint: marks-never-folded keeps a gone
          # handle's mark (past the bound, after a reload, after the next drop);
          # folds-a-mintable-tag takes a gone handle the load may still hand out for one that
          # can't mint, so a re-let tab mints a dropped key; save-rekeys-by-marks re-keys only a
          # key at or below its writer's mark, so a dropped key of an unmarked tag comes back
          timed plant_marks_never_folded plant marks-never-folded \
            "$DR::retired_marks_stay_within_the_writers_cap | $DT | marks, past the bound
             $DR::marks_fold_back_to_the_owned_writers_after_a_reload | $DT | marks of tags that can't mint
             $DR::a_save_holding_an_unmarked_dropped_key_is_rekeyed | $DT | row save-rekey: Yrs folded: the walker's mark stayed" \
            "$DT" '' MPC_BETA_PLANT=marks-never-folded \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_folds_a_mintable_tag plant folds-a-mintable-tag \
            "$DR::a_re_let_handle_never_mints_a_dropped_key" \
            "$DT" "a dropped key's number" MPC_BETA_PLANT=folds-a-mintable-tag \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_save_rekeys_by_marks plant save-rekeys-by-marks \
            "$DR::a_save_holding_an_unmarked_dropped_key_is_rekeyed" \
            "$DT" 'row save-rekey: Yrs unmarked: not re-keyed' MPC_BETA_PLANT=save-rekeys-by-marks \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_retired_key_reinserted plant retired-key-reinserted \
            "$DR::a_dropped_key_is_never_inserted_again" \
            "$DT" 'was inserted again' MPC_BETA_PLANT=retired-key-reinserted \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_undo_writes_orphan_field plant undo-writes-orphan-field \
            "$DR::undo_after_the_drop_answers_dropped $DR::revert_after_the_drop_answers_dropped" \
            "$DT" 'not a named `dropped`' MPC_BETA_PLANT=undo-writes-orphan-field \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_counter_checked_at_base plant counter-checked-at-base \
            "$DR::two_adds_from_one_read_both_land" \
            "$DT" 'an add from the same read was refused' MPC_BETA_PLANT=counter-checked-at-base \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          timed plant_counter_lowered plant counter-lowered \
            "$DR::a_counter_never_goes_down" \
            "$DT" 'the counter went down' MPC_BETA_PLANT=counter-lowered \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          # an outside save that takes a counter or a retired mark lower: kit:counters puts it
          # back right after the save; counters-not-put-back leaves it lowered. With it there is no
          # counters change at all, so the late-commit row (write-as-epoch, a_late_counters_commit_is_refused)
          # has nothing to commit late: its control "the call reached its first write" fails, loudly,
          # instead of the row passing having checked nothing; named here at that control
          timed plant_counters_not_put_back plant counters-not-put-back \
            "$DR::an_outside_save_leaves_the_retired_marks_alone | $DT | the save changed the retired marks
             $DR::an_outside_save_never_lowers_a_counter_the_file_carries | $DT | the save lowered the counter
             $DR::a_late_counters_commit_is_refused | $DT | control: the call reached its first write" \
            "$DT" '' MPC_BETA_PLANT=counters-not-put-back \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          # the writers cap under the marks-cap row (retired_marks_stay_within_the_writers_cap):
          # the cap's own plant, ClientMutant::CapUnchecked (MPC_STRUCT_MUTANT=cap-unchecked, as
          # tests/writers_cap.rs plants it), lets a newcomer at the cap take a writer of its own, so
          # the owned writers pass the cap
          timed plant_cap_unchecked_marks plant cap-unchecked \
            "$DR::retired_marks_stay_within_the_writers_cap" \
            "$DT" "owned writers not the kit's, past the cap 1" MPC_STRUCT_MUTANT=cap-unchecked \
            -- tests -p k2-mpc-base --lib session::live::deck_drop_tests
          # the native Beta's plants with the engine (MPC_BETA_PLANT, the kit's lib with the native
          # engine), each alone over its rows' module. Over its module a plant fails the rows its
          # docs name at their own assertions; five (salt-per-call, tick-skips-queue,
          # cut-due-check-skipped, unload-skips-cut, create-ignores-engine) also break other rows'
          # setup or controls (a doc that can't load, nothing queued), so they run over their
          # named rows alone
          timed control_beta_native control beta-native -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_beta_gate_open plant beta-gate-open \
            'k2-mpc-base/session::native_beta_tests::beta_off_refuses_a_native_create_e167' \
            crates/base/src/session/native_beta_tests.rs 'Beta off is refused' MPC_BETA_PLANT=beta-gate-open \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_beta_limits_changed plant beta-limits-changed \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped
             k2-mpc-base/session::native_beta_tests::native_docs_open_with_the_engines_default_limits' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=beta-limits-changed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_cadence_not_taken plant cadence-not-taken \
            'k2-mpc-base/session::native_beta_tests::a_hosts_cut_cadence_reaches_its_native_docs' \
            crates/base/src/session/native_beta_tests.rs 'host'\''s cadence' MPC_BETA_PLANT=cadence-not-taken \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_native_commit_drops_writers plant native-commit-drops-writers \
            'k2-mpc-base/session::native_beta_tests::person_writer_rows_ride_the_commit
             k2-mpc-base/session::native_beta_tests::connection_ids::the_marks_level_off_over_a_year | crates/base/src/session/native_beta_tests/connection_ids.rs | the marks after a year
             k2-mpc-base/session::native_beta_tests::shared_writer::a_doc_with_a_hundred_writers_is_set_to_one_and_back | crates/base/src/session/native_beta_tests/shared_writer.rs | old0 has their own' \
            crates/base/src/session/native_beta_tests.rs 'landed with its first change' MPC_BETA_PLANT=native-commit-drops-writers \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          # (its own rows alone, not engine_faults': those keep their docs in files too, so the plant
          # breaks their setup)
          timed plant_replica_stores_engine_state plant replica-stores-engine-state \
            'k2-mpc-base/session::native_beta_tests::outside_saves_merge_through_a_text_replica
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_live_docs_write_back_never_goes_over_an_unmerged_save | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save is merged
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_live_doc_that_leaves_its_version_unwritten_says_so | crates/base/src/session/native_beta_tests.rs | the stored text replica is unreadable
             k2-mpc-base/session::native_beta_tests::unrecorded_saves::a_purge_never_takes_an_unmerged_save_for_the_synced_bytes | crates/base/src/session/native_beta_tests/unrecorded_saves.rs | the save survives the purge' \
            crates/base/src/session/native_beta_tests.rs 'synced state is its texts' MPC_BETA_PLANT=replica-stores-engine-state \
            -- tests -p k2-mpc-base --features native --lib -E 'test(session::native_beta_tests) and not test(engine_faults)'
          timed plant_yjs_decoded_as_native plant yjs-decoded-as-native \
            'k2-mpc-base/session::native_beta_tests::sync_bytes_never_reach_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'a Yjs vector' MPC_BETA_PLANT=yjs-decoded-as-native \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_text_cap_off plant text-cap-off \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped' \
            crates/base/src/session/native_beta_tests.rs 'the cap'\''s own refusal' MPC_BETA_PLANT=text-cap-off \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_cap_code_borrowed plant cap-code-borrowed \
            'k2-mpc-base/session::native_beta_tests::a_native_docs_live_text_is_capped' \
            crates/base/src/session/native_beta_tests.rs 'the cap'\''s own refusal' MPC_BETA_PLANT=cap-code-borrowed \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_salt_per_call plant salt-per-call \
            'k2-mpc-base/session::native_beta_tests::a_hosts_keys_follow_the_doc_by_its_store_salt_and_id' \
            crates/base/src/session/native_beta_tests.rs 'one salt for the store'\''s docs' MPC_BETA_PLANT=salt-per-call \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_hosts_keys_follow_the_doc_by_its_store_salt_and_id)'
          timed plant_tick_skips_queue plant tick-skips-queue \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence
             k2-mpc-base/session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=tick-skips-queue \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence) | test(=session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail)'
          # the same through a session: a refused cut is tried again by a tick with no change since
          timed plant_refused_dropped_session plant refused-dropped-session \
            'k2-mpc-base/session::native_beta_tests::a_refused_native_cut_is_reported_and_the_doc_keeps_working' \
            crates/base/src/session/native_beta_tests.rs 'tries again' MPC_BETA_PLANT=refused-dropped \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_refused_native_cut_is_reported_and_the_doc_keeps_working)'
          timed plant_unload_skips_cut plant unload-skips-cut \
            'k2-mpc-base/session::native_beta_tests::a_clean_unload_cuts_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'the unload cut the doc' MPC_BETA_PLANT=unload-skips-cut \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_clean_unload_cuts_a_native_doc)'
          timed plant_cut_due_check_skipped plant cut-due-check-skipped \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence
             k2-mpc-base/session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=cut-due-check-skipped \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::a_native_doc_is_cut_through_its_session_at_its_cadence) | test(=session::native_beta_tests::a_cut_native_doc_reopens_from_its_checkpoint_and_a_short_tail)'
          timed plant_close_skips_cut plant close-skips-cut \
            'k2-mpc-base/session::native_beta_tests::a_host_release_runs_after_a_hosts_close_cut
             k2-mpc-base/session::native_beta_tests::a_hosts_close_cuts_a_native_doc' \
            crates/base/src/session/native_beta_tests.rs 'row' MPC_BETA_PLANT=close-skips-cut \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests
          timed plant_copy_via_yrs plant copy-via-yrs \
            'k2-mpc-base/session::native_beta_tests::the_blame_check_copies_on_the_docs_engine' \
            crates/base/src/session/native_beta_tests.rs 'a sampled blame' MPC_BETA_PLANT=copy-via-yrs \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_blame_check_copies_on_the_docs_engine
          # a native doc's failed store commit: keeping the doc
          # as the failure left it fails the row at the next edit (its records pending out of
          # step with the store are refused, and only then reloaded)
          timed plant_native_commit_skips_recover plant native-commit-skips-recover \
            'k2-mpc-base/session::native_beta_tests::a_failed_native_commit_reloads_the_doc_from_its_store' \
            crates/base/src/session/native_beta_tests.rs 'the next edit commits' MPC_BETA_PLANT=native-commit-skips-recover \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::a_failed_native_commit_reloads_the_doc_from_its_store
          # an engine failure in a native doc's session: the session taking the engine's refusal
          # as an ordinary one fails every row whose own call must reload the doc (the ones that
          # always did, a purge and an outside save, stay green, as does a read's, reloaded by
          # the next call); the faulted doc read before the reload fails the edit row at its
          # no-read assert; a read's fault left at the next call fails the read row
          timed control_engine_faults control engine-faults -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_engine_fault_not_reloaded plant engine-fault-not-reloaded \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_lost_stable_record_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::a_reload_that_fails_closes_the_session_with_a_typed_error
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_a_cut_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_a_redo_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_a_restore_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_a_revert_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_an_agents_write_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_an_edit_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_an_undo_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::every_refusal_the_engine_answers_with_a_reload_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::the_reload_after_a_lost_stable_record_writes_only_that_record' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'row' MPC_BETA_PLANT=engine-fault-not-reloaded \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_faulted_doc_read plant faulted-doc-read \
            'k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_an_edit_reloads_the_doc' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'nothing reads the faulted doc before its reload' MPC_BETA_PLANT=faulted-doc-read \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::engine_faults::an_engine_fault_in_an_edit_reloads_the_doc)'
          timed plant_lock_keeps_faulted_doc plant lock-keeps-faulted-doc \
            'k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_a_read_is_reloaded_by_the_next_call' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'row' MPC_BETA_PLANT=lock-keeps-faulted-doc \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          # an outside save whose merge failed: the failed look's stat kept, no look tries again
          # (every row with a failed merge fails at its second look); the tries without a limit, the
          # row that counts the reloads fails; a store reopened after a failed commit keeping the
          # try it cost, or a purge taking the unmerged file as synced, each fails its own row
          timed plant_save_not_read_again plant save-not-read-again \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_save_whose_merge_failed_to_commit_is_merged_by_the_next_look
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_in_an_outside_save_reloads_the_doc_and_the_save_is_merged_next
             k2-mpc-base/session::native_beta_tests::engine_faults::an_engine_fault_reading_a_merged_save_back_reloads_the_doc
             k2-mpc-base/session::native_beta_tests::engine_faults::a_merge_that_keeps_failing_is_tried_twice_by_the_stat_backup | crates/base/src/session/native_beta_tests/engine_faults.rs | the second look tries the merge again
             k2-mpc-base/session::native_beta_tests::engine_faults::a_tick_tries_a_failing_merge_twice_before_its_write_back | crates/base/src/session/native_beta_tests/engine_faults.rs | in all, after tick
             k2-mpc-base/session::native_beta_tests::engine_faults::the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped | crates/base/src/session/native_beta_tests/engine_faults.rs | since the first failure
             k2-mpc-base/session::native_beta_tests::engine_faults::a_store_waiting_to_be_reopened_costs_a_save_none_of_its_tries | crates/base/src/session/native_beta_tests/engine_faults.rs | the save still has its second try' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'the next look at the file merges the save' MPC_BETA_PLANT=save-not-read-again \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_merge_retries_without_limit plant merge-retries-without-limit \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_merge_that_keeps_failing_is_tried_twice_by_the_stat_backup
             k2-mpc-base/session::native_beta_tests::engine_faults::a_tick_tries_a_failing_merge_twice_before_its_write_back | crates/base/src/session/native_beta_tests/engine_faults.rs | in all, after tick
             k2-mpc-base/session::native_beta_tests::engine_faults::the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped | crates/base/src/session/native_beta_tests/engine_faults.rs | since the first failure' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'two reloads in all' MPC_BETA_PLANT=merge-retries-without-limit \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          # the tick's write-back trying a merge that keeps failing every time (as it was): the
          # row that counts the ticks' reloads fails
          timed plant_write_back_retries_without_limit plant write-back-retries-without-limit \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_tick_tries_a_failing_merge_twice_before_its_write_back
             k2-mpc-base/session::native_beta_tests::engine_faults::the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped | crates/base/src/session/native_beta_tests/engine_faults.rs | since the first failure' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'in all, after tick' MPC_BETA_PLANT=write-back-retries-without-limit \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          # an open over a save that can't be merged refused (as it was): each row that opens one
          # fails at its open; a write-back that goes on after its merge failed: the leaving row,
          # alone, at the save; the host's signal hidden while the doc is dirty, or its event sent
          # at every failure: the signal's row
          timed plant_open_refuses_an_unmerged_save plant open-refuses-an-unmerged-save \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_doc_that_leaves_memory_keeps_an_unmerged_save_for_the_next_open
             k2-mpc-base/session::native_beta_tests::engine_faults::a_clean_doc_opens_over_a_save_that_cant_be_merged | crates/base/src/session/native_beta_tests.rs | called' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'the open gets in' MPC_BETA_PLANT=open-refuses-an-unmerged-save \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_write_back_over_a_failed_merge plant write-back-over-a-failed-merge \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_doc_that_leaves_memory_keeps_an_unmerged_save_for_the_next_open' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'nothing is written over the save' MPC_BETA_PLANT=write-back-over-a-failed-merge \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults::a_doc_that_leaves_memory
          timed plant_unmerged_save_hidden_by_dirty plant unmerged-save-hidden-by-dirty \
            'k2-mpc-base/session::native_beta_tests::engine_faults::the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'since the first failure' MPC_BETA_PLANT=unmerged-save-hidden-by-dirty \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_left_alone_told_every_time plant left-alone-told-every-time \
            'k2-mpc-base/session::native_beta_tests::engine_faults::the_host_is_told_of_an_unmerged_save_and_once_that_the_kit_stopped' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'told once' MPC_BETA_PLANT=left-alone-told-every-time \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_rollback_keeps_the_tries plant rollback-keeps-the-tries \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_store_waiting_to_be_reopened_costs_a_save_none_of_its_tries' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'the save still has its second try' MPC_BETA_PLANT=rollback-keeps-the-tries \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          timed plant_purge_names_the_unmerged_save plant purge-names-any-bytes \
            'k2-mpc-base/session::native_beta_tests::engine_faults::a_purge_keeps_an_unmerged_save
             k2-mpc-base/session::native_beta_tests::engine_faults::a_purge_keeps_a_file_the_doc_declined | crates/base/src/session/native_beta_tests/engine_faults.rs | never written over' \
            crates/base/src/session/native_beta_tests/engine_faults.rs 'the save outlives the purge' MPC_BETA_PLANT=purge-names-any-bytes \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::engine_faults
          # a native commit naming a generation other than the store's: each append's
          # check skipped fails the stale-generation row at its refusal; the adapter's check of
          # the generation a commit wrote skipped fails the out-of-step row at its refusal
          timed control_native_stale control native-stale -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_native_append_ignores_gen plant native-append-ignores-gen \
            'k2-mpc-base/store::native_purge_tests::a_native_commit_on_a_stale_generation_is_refused' \
            crates/base/src/store/native_purge_tests.rs 'a commit naming a stale generation is refused' MPC_BETA_PLANT=native-append-ignores-gen \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_committed_count_unchecked plant committed-count-unchecked \
            'k2-mpc-base/store::native_purge_tests::an_out_of_step_commit_is_refused_by_the_doc' \
            crates/base/src/store/native_purge_tests.rs 'refused, out of step' MPC_BETA_PLANT=committed-count-unchecked \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests
          timed plant_create_ignores_engine plant create-ignores-engine \
            'k2-mpc-base/session::native_beta_tests::the_engine_is_chosen_only_at_create' \
            crates/base/src/session/native_beta_tests.rs 'the doc is stamped with the engine asked for at its create' MPC_BETA_PLANT=create-ignores-engine \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::the_engine_is_chosen_only_at_create)'
          # an erasure's owner taken by the position from before it removed the erased person's
          # connections: over its named row alone (the row whose erased person joined first and
          # no one after the owner stops at that position instead, out of range)
          timed plant_erasure_stale_member_index plant erasure-stale-member-index \
            'k2-mpc-base/session::native_beta_tests::an_erasure_is_logged_under_the_owner_who_erased' \
            crates/base/src/session/native_beta_tests.rs 'names the owner who erased' MPC_BETA_PLANT=erasure-stale-member-index \
            -- tests -p k2-mpc-base --features native --lib -E 'test(=session::native_beta_tests::an_erasure_is_logged_under_the_owner_who_erased)'
          # a purge that has committed finishes (MPC_BETA_PLANT, the kit's lib): the kept any-file
          # versions read strictly again after the commit, or the names a person's removal leaves
          # counted strictly, stop the removal at the row's own assert
          timed control_purge_finish control purge-finish -- tests -p k2-mpc-base --lib purge_finish_tests
          timed plant_purge_reads_kept_strictly plant purge-reads-kept-versions-strictly \
            'k2-mpc-base/session::purge_finish_tests::a_removal_and_a_purge_over_an_unreadable_kept_version_finish' \
            crates/base/src/session/purge_finish_tests.rs "a person's removal finishes" MPC_BETA_PLANT=purge-reads-kept-versions-strictly \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          timed plant_names_read_kept_strictly plant names-read-kept-versions-strictly \
            'k2-mpc-base/session::purge_finish_tests::a_removal_and_a_purge_over_an_unreadable_kept_version_finish' \
            crates/base/src/session/purge_finish_tests.rs "a person's removal finishes" MPC_BETA_PLANT=names-read-kept-versions-strictly \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          # a purge of the whole history forgetting the kept versions' names strictly (it stops on
          # the unreadable one), and a removed mark by nobody taken for a delete (the threads that
          # purge emptied count again): each caught at its row's own assert
          timed plant_whole_purge_names_strictly plant whole-purge-reads-kept-names-strictly \
            'k2-mpc-base/session::purge_finish_tests::a_removal_and_a_purge_over_an_unreadable_kept_version_finish' \
            crates/base/src/session/purge_finish_tests.rs "a purge of the whole history finishes" MPC_BETA_PLANT=whole-purge-reads-kept-names-strictly \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          timed plant_nobodys_removal_counts plant nobodys-removal-counts \
            'k2-mpc-base/session::purge_finish_tests::a_promoted_docs_threads_count_as_they_are_after_its_purges' \
            crates/base/src/session/purge_finish_tests.rs "threads that count" MPC_BETA_PLANT=nobodys-removal-counts \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          # a person's removal from a promoted doc leaving the any-file versions it kept (and their
          # approvals) as they were: caught at the rename row's own assert
          timed plant_removal_keeps_kept_authors plant removal-keeps-kept-version-authors \
            'k2-mpc-base/session::purge_finish_tests::a_removal_renames_the_person_in_the_kept_any_file_versions' \
            crates/base/src/session/purge_finish_tests.rs "names nobody removed" MPC_BETA_PLANT=removal-keeps-kept-version-authors \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          # a chunked purge's removals that fail after its commit made the purge's error again:
          # caught at the removals row's own assert
          timed plant_purge_fails_on_its_removals plant purge-fails-on-its-removals \
            'k2-mpc-base/session::purge_finish_tests::a_purge_whose_removals_fail_after_its_commit_finishes' \
            crates/base/src/session/purge_finish_tests.rs "answers Ok after its commit" MPC_BETA_PLANT=purge-fails-on-its-removals \
            -- tests -p k2-mpc-base --lib purge_finish_tests
          timed control_native_tier0 control native-tier0 -- tests -p k2-mpc-base --features native --lib session::native_
          timed plant_native_demotes plant native-demotes \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_neither_demotes_nor_promotes
             k2-mpc-base/session::native_writer_seq_tests::writers_after_a_refused_native_demote_or_promote_take_only_new_seqs' \
            crates/base/src/session/ 'a native doc'\''s demot' MPC_BETA_PLANT=native-demotes \
            -- tests -p k2-mpc-base --features native --lib session::native_
          timed plant_native_promotes plant native-promotes \
            'k2-mpc-base/session::native_beta_tests::a_native_doc_neither_demotes_nor_promotes
             k2-mpc-base/session::native_writer_seq_tests::writers_after_a_refused_native_demote_or_promote_take_only_new_seqs' \
            crates/base/src/session/ 'promot' MPC_BETA_PLANT=native-promotes \
            -- tests -p k2-mpc-base --features native --lib session::native_
          # the native cut's deletes (store/native_cut.rs): with retain_in, a page buffer copied
          # per deleted row and more; caught at the page-buffer bound alone
          timed control_native_cut_pages control native-cut-pages -- tests -p k2-mpc-base --features native --test native_cut_pages
          timed plant_cut_uses_retain plant planted-cut-uses-retain \
            'k2-mpc-base::native_cut_pages/a_native_cut_allocates_at_most_a_page_buffer_per_record_it_drops' \
            crates/base/tests/native_cut_pages.rs 'page buffer per record' \
            -- tests -p k2-mpc-base --features planted-cut-uses-retain --test native_cut_pages
          # the worst gap between two native cuts, a never-idle host's (tests/native_worst_gap.rs):
          # a forced cut that waits for idle never comes, caught at the row's gap assert alone
          timed control_native_worst_gap control native-worst-gap -- tests -p k2-mpc-base --features native --test native_worst_gap
          timed plant_forced_waits_for_idle_worst_gap plant forced-waits-for-idle-worst-gap \
            'k2-mpc-base::native_worst_gap/a_native_docs_worst_gap_stays_within_the_memory_bar' \
            crates/base/tests/native_worst_gap.rs 'a forced cut came within' \
            -- tests -p k2-mpc-base --features planted-forced-waits-for-idle --test native_worst_gap
          # the agent-result plants (differential::ErgoMutant, MPC_ERGO_MUTANT): each fails the rows
          # of tests/agent_results.rs that read what it breaks, at their own assertions. The
          # result written though not asked for changes every row's text, so its run is the one
          # row that holds text the default
          timed control_agent_results control agent-results -- tests -p k2-mpc-base --test agent_results
          timed plant_refusal_dropped plant refusal-dropped \
            'k2-mpc-base::agent_results/pack_refusal_has_report
             k2-mpc-base::agent_results/pack_refusal_stopgap_parses
             k2-mpc-base::agent_results/result_of_a_refusal' \
            crates/base/tests/agent_results.rs "a pack's refusal is a report" MPC_ERGO_MUTANT=refusal-dropped \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_units_drop_address plant units-drop-address \
            'k2-mpc-base::agent_results/result_of_an_edit
             k2-mpc-base::agent_results/changed_units_by_address' \
            crates/base/tests/agent_results.rs 'the changed units, by address' MPC_ERGO_MUTANT=units-drop-address \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_envelope_drops_base plant envelope-drops-base \
            'k2-mpc-base::agent_results/result_of_an_edit
             k2-mpc-base::agent_results/result_version_base
             k2-mpc-base::agent_results/result_of_a_refusal' \
            crates/base/tests/agent_results.rs 'version.base: the version computed on' MPC_ERGO_MUTANT=envelope-drops-base \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_data_spec_dropped plant data-spec-dropped \
            'k2-mpc-base::agent_results/result_of_a_typed_read' \
            crates/base/tests/agent_results.rs 'the typed data names its shape' MPC_ERGO_MUTANT=data-spec-dropped \
            -- tests -p k2-mpc-base --test agent_results
          timed plant_json_leaks_to_text plant json-leaks-to-text \
            'k2-mpc-base::agent_results/text_unchanged_with_json_off' \
            crates/base/tests/agent_results.rs 'text stays the default' MPC_ERGO_MUTANT=json-leaks-to-text \
            -- tests -p k2-mpc-base --test agent_results text_unchanged_with_json_off
          timed plant_next_call_dropped_in_text plant next-call-dropped-in-text \
            'k2-mpc-base::agent_results/paged_read_next_call_in_text' \
            crates/base/tests/agent_results.rs 'the next call, in text' MPC_ERGO_MUTANT=next-call-dropped-in-text \
            -- tests -p k2-mpc-base --test agent_results
          # the verb's base (differential::ErgoMutant, MPC_ERGO_MUTANT): VerbCtx::base gives the
          # live version where the call named an older --base, caught at the row's own assert
          # (a --base at the live version and --if-version read the same either way)
          timed control_verb_sync_point control verb-sync-point -- tests -p k2-mpc-base --test verb_sync_point
          timed plant_verb_base_live plant verb-base-live \
            'k2-mpc-base::verb_sync_point/a_verb_knows_its_base' \
            crates/base/tests/verb_sync_point.rs "an older base is the call's" MPC_ERGO_MUTANT=verb-base-live \
            -- tests -p k2-mpc-base --test verb_sync_point
          # the view plants (differential::ErgoMutant, MPC_ERGO_MUTANT): each fails the rows of
          # tests/view_address.rs that read what it breaks, at their own assertions
          timed control_view_address control view-address -- tests -p k2-mpc-base --test view_address
          timed plant_view_dropped plant view-dropped \
            'k2-mpc-base::view_address/edit_result_has_view
             k2-mpc-base::view_address/view_is_the_presence
             k2-mpc-base::view_address/view_on_delete
             k2-mpc-base::view_address/view_3d_is_the_unit
             k2-mpc-base::view_address/view_never_moves_a_person
             k2-mpc-base::view_address/view_time
             k2-mpc-base::view_address/view_address_is_grammar
             k2-mpc-base::view_address/view_text_lines
             k2-mpc-base::view_address/view_markdown_section
             k2-mpc-base::view_address/view_host_run
             k2-mpc-base::view_address/known_limits_of_the_view
             k2-mpc-base::view_address/view_multi_step_undo' \
            crates/base/tests/view_address.rs '' MPC_ERGO_MUTANT=view-dropped \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_first_container plant view-first-container \
            'k2-mpc-base::view_address/view_is_the_presence' \
            crates/base/tests/view_address.rs 'the view is the presence' MPC_ERGO_MUTANT=view-first-container \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_deleted_live plant view-deleted-live \
            'k2-mpc-base::view_address/view_on_delete' \
            crates/base/tests/view_address.rs 'a deleted unit is not live' MPC_ERGO_MUTANT=view-deleted-live \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_moves_person plant view-moves-person \
            'k2-mpc-base::view_address/view_never_moves_a_person' \
            crates/base/tests/view_address.rs "a person's view never moves" MPC_ERGO_MUTANT=view-moves-person \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_section_outer plant view-section-outer \
            'k2-mpc-base::view_address/view_markdown_section
             k2-mpc-base::view_address/view_host_run' \
            crates/base/tests/view_address.rs '' MPC_ERGO_MUTANT=view-section-outer \
            -- tests -p k2-mpc-base --test view_address
          timed plant_view_address_unchecked plant view-address-unchecked \
            'k2-mpc-base::view_address/view_address_is_grammar' \
            crates/base/tests/view_address.rs 'a view address the grammar refuses is left out' MPC_ERGO_MUTANT=view-address-unchecked \
            -- tests -p k2-mpc-base --test view_address
          # the tier-0 verb path's plants (differential::Tier0VerbMutant, MPC_T0V_MUTANT): each
          # fails the rows of tests/tier0_verbs.rs that read what it breaks, at their own
          # assertions
          timed control_tier0_verbs control tier0-verbs -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_applier_off_by_one plant t0v-applier-off-by-one \
            'k2-mpc-base::tier0_verbs/copy_exact
             k2-mpc-base::tier0_verbs/verb_log_purge_takes_old_addresses | crates/base/tests/tier0_verbs.rs | control: renamed
             k2-mpc-base::tier0_verbs/dry_run_matches_real
             k2-mpc-base::tier0_verbs/verb_knows_its_caller | crates/base/tests/tier0_verbs.rs | verb_knows_its_caller:
             k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time | crates/base/tests/tier0_verbs.rs | expect_keeps_the_previewed_time:
             k2-mpc-base::tier0_verbs/verb_warnings_reach_the_host | crates/base/tests/tier0_verbs.rs | verb_warnings_reach_the_host:
             k2-mpc-base::tier0_verbs/pack_check_refuses_every_writer | crates/base/tests/tier0_verbs.rs | pack_check_refuses_every_writer:
             k2-mpc-base::tier0_verbs/pack_check_of_outside_saves | crates/base/tests/tier0_verbs.rs | pack_check_of_outside_saves:' \
            crates/base/tests/tier0_verbs.rs "the bytes outside the spans are the input's" MPC_T0V_MUTANT=applier-off-by-one \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_plan_unchecked plant t0v-plan-unchecked \
            'k2-mpc-base::tier0_verbs/plan_checked' \
            crates/base/tests/tier0_verbs.rs 'is refused as a bad plan (E725)' MPC_T0V_MUTANT=plan-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_stray_unchecked plant t0v-stray-unchecked \
            'k2-mpc-base::tier0_verbs/strayed_refused' \
            crates/base/tests/tier0_verbs.rs "a neighbour's change refuses E726" MPC_T0V_MUTANT=stray-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_output_index_skipped plant t0v-output-index-skipped \
            'k2-mpc-base::tier0_verbs/output_checked' \
            crates/base/tests/tier0_verbs.rs 'an output the index refuses gives E727' MPC_T0V_MUTANT=output-index-skipped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_units_from_plan plant t0v-units-from-plan \
            'k2-mpc-base::tier0_verbs/units_from_index
             k2-mpc-base::tier0_verbs/dry_run_matches_real' \
            crates/base/tests/tier0_verbs.rs "the changed units are the index diff's" MPC_T0V_MUTANT=units-from-plan \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_lease_only_ignored plant t0v-lease-only-ignored \
            'k2-mpc-base::tier0_verbs/lease_only' \
            crates/base/tests/tier0_verbs.rs "without the caller's own lease, E718" MPC_T0V_MUTANT=lease-only-ignored \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_not_recorded_blob plant t0v-verb-not-recorded-blob \
            'k2-mpc-base::tier0_verbs/verb_recorded
             k2-mpc-base::tier0_verbs/a_purge_by_text_reaches_every_place | crates/base/tests/tier0_verbs.rs | control: the log is recorded
             k2-mpc-base::tier0_verbs/verb_log_purge_takes_old_addresses | crates/base/tests/tier0_verbs.rs | control: the log is recorded
             k2-mpc-base::tier0_verbs/verb_log_stored_and_read_back | crates/base/tests/tier0_verbs.rs | the log is stored and reads back
             k2-mpc-base::tier0_verbs/verb_log_purge_removes | crates/base/tests/tier0_verbs.rs | a purge leaves no verb-log argument behind
             k2-mpc-base::tier0_verbs/verb_log_erasure_removes | crates/base/tests/tier0_verbs.rs | leaves no verb-log argument of their versions behind
             k2-mpc-base::tier0_verbs/pack_check_refuses_every_writer | crates/base/tests/tier0_verbs.rs | pack_check_refuses_every_writer:' \
            crates/base/tests/tier0_verbs.rs "the verb's record holds" MPC_T0V_MUTANT=verb-not-recorded-blob \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_commit_without_recheck plant t0v-commit-without-recheck \
            'k2-mpc-base::tier0_verbs/head_moved_mid_plan
             k2-mpc-base::tier0_verbs/verb_knows_its_caller | crates/base/tests/tier0_verbs.rs | verb_knows_its_caller:
             k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time | crates/base/tests/tier0_verbs.rs | expect_keeps_the_previewed_time:' \
            crates/base/tests/tier0_verbs.rs 'one more plan, then stale (E110)' MPC_T0V_MUTANT=commit-without-recheck \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_claim_unchecked plant t0v-claim-unchecked \
            'k2-mpc-base::tier0_verbs/claims_respected' \
            crates/base/tests/tier0_verbs.rs 'refuses E301' MPC_T0V_MUTANT=claim-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_merge_note_missing plant t0v-merge-note-missing \
            'k2-mpc-base::tier0_verbs/merge_bound_shown' \
            crates/base/tests/tier0_verbs.rs 'merge_over_bound on a verb over the bound' MPC_T0V_MUTANT=merge-note-missing \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_commits plant t0v-commits \
            'k2-mpc-base::tier0_verbs/dry_run_matches_real
             k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace
             k2-mpc-base::tier0_verbs/dry_run_pack_is_pure
             k2-mpc-base::tier0_verbs/expect_takes_the_previewed_digest
             k2-mpc-base::tier0_verbs/view_on_blob_doc
             k2-mpc-base::tier0_verbs/verb_word
             k2-mpc-base::tier0_verbs/verbs_only_admits_verbs
             k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time | crates/base/tests/tier0_verbs.rs | expect_keeps_the_previewed_time:
             k2-mpc-base::tier0_verbs/verb_warnings_reach_the_host | crates/base/tests/tier0_verbs.rs | verb_warnings_reach_the_host:' \
            crates/base/tests/tier0_verbs.rs 'a dry run commits nothing' MPC_T0V_MUTANT=commits \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_takes_lease plant t0v-takes-lease \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace
             k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time | crates/base/tests/tier0_verbs.rs | expect_keeps_the_previewed_time:
             k2-mpc-base::tier0_verbs/pack_check_refuses_every_writer | crates/base/tests/tier0_verbs.rs | pack_check_refuses_every_writer:' \
            crates/base/tests/tier0_verbs.rs 'a dry run takes no lease' MPC_T0V_MUTANT=takes-lease \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_charges_rate plant t0v-charges-rate \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run is charged as a read' MPC_T0V_MUTANT=charges-rate \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_moves_presence plant t0v-moves-presence \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run moves no presence' MPC_T0V_MUTANT=moves-presence \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_stores_index plant t0v-stores-index \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run emits no event' MPC_T0V_MUTANT=stores-index \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_leaves_put plant t0v-leaves-put \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run leaves no open put' MPC_T0V_MUTANT=leaves-put \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_writes_back plant t0v-writes-back \
            'k2-mpc-base::tier0_verbs/dry_run_leaves_no_trace' \
            crates/base/tests/tier0_verbs.rs 'a dry run leaves the file as it was' MPC_T0V_MUTANT=writes-back \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_skips_guards plant t0v-skips-guards \
            'k2-mpc-base::tier0_verbs/dry_run_refuses_alike' \
            crates/base/tests/tier0_verbs.rs 'the dry run refuses as the real run does' MPC_T0V_MUTANT=skips-guards \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_pack_impure plant t0v-pack-impure \
            'k2-mpc-base::tier0_verbs/dry_run_pack_is_pure' \
            crates/base/tests/tier0_verbs.rs 'the pack is pure' MPC_T0V_MUTANT=pack-impure \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_registry_unchecked plant t0v-registry-unchecked \
            'k2-mpc-base::tier0_verbs/registry_rules
             k2-mpc-base::tier0_verbs/verb_word' \
            crates/base/tests/tier0_verbs.rs 'the registry refuses each bad pack' MPC_T0V_MUTANT=registry-unchecked \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_kept_on_erase plant t0v-verb-kept-on-erase \
            'k2-mpc-base::tier0_verbs/verb_recorded' \
            crates/base/tests/tier0_verbs.rs "the verb's record holds" MPC_T0V_MUTANT=verb-kept-on-erase \
            -- tests -p k2-mpc-base --test tier0_verbs
          # the verb log of a version (store/verb_logs.rs): stored and read back, gone with a
          # purge, an erasure, retention, and at the open when its version is gone
          timed plant_t0v_verb_log_not_stored plant t0v-verb-log-not-stored \
            'k2-mpc-base::tier0_verbs/verb_log_stored_and_read_back
             k2-mpc-base::tier0_verbs/a_purge_by_text_reaches_every_place | crates/base/tests/tier0_verbs.rs | control: the log of an earlier version
             k2-mpc-base::tier0_verbs/verb_log_purge_takes_old_addresses | crates/base/tests/tier0_verbs.rs | its log reads
             k2-mpc-base::tier0_verbs/verb_log_purge_removes | crates/base/tests/tier0_verbs.rs | a purge leaves no verb-log argument behind
             k2-mpc-base::tier0_verbs/verb_log_erasure_removes | crates/base/tests/tier0_verbs.rs | leaves no verb-log argument of their versions behind' \
            crates/base/tests/tier0_verbs.rs 'the log is stored and reads back' MPC_T0V_MUTANT=verb-log-not-stored \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_log_kept_on_purge plant t0v-verb-log-kept-on-purge \
            'k2-mpc-base::tier0_verbs/verb_log_purge_removes' \
            crates/base/tests/tier0_verbs.rs 'a purge leaves no verb-log argument behind' MPC_T0V_MUTANT=verb-log-kept-on-purge \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_log_keeps_addresses plant t0v-verb-log-keeps-addresses \
            'k2-mpc-base::tier0_verbs/verb_log_purge_takes_old_addresses
             k2-mpc-base::tier0_verbs/a_purge_by_text_reaches_every_place | crates/base/tests/tier0_verbs.rs | the answer'"'"'s numbers' \
            crates/base/tests/tier0_verbs.rs 'the call, without the old address' MPC_T0V_MUTANT=verb-log-keeps-addresses \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_purge_text_keeps_names plant t0v-purge-text-keeps-names \
            'k2-mpc-base::tier0_verbs/a_purge_by_text_reaches_a_live_docs_version_names
             k2-mpc-base::tier0_verbs/a_purge_by_text_of_a_name | crates/base/tests/tier0_verbs.rs | a name with it
             k2-mpc-base::tier0_verbs/a_purge_by_text_reaches_every_place | crates/base/tests/tier0_verbs.rs | the answer'"'"'s numbers
             k2-mpc-base::tier0_verbs/a_purge_by_text_says_which_versions_hold_it | crates/base/tests/tier0_verbs.rs | a name removed' \
            crates/base/tests/tier0_verbs.rs "the text is still in the version's name" MPC_T0V_MUTANT=purge-text-keeps-names \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_numbers_said_absent plant t0v-numbers-said-absent \
            'k2-mpc-base::tier0_verbs/a_purge_by_text_says_which_versions_hold_it' \
            crates/base/tests/tier0_verbs.rs "row: numbers, may be" MPC_T0V_MUTANT=numbers-said-absent \
            -- tests -p k2-mpc-base --test tier0_verbs
          # the characters that are each a word, one list for the purge and for who wrote a
          # character (MPC_T0V_MUTANT, the kit's lib): the purge's word rule without the phonetic
          # signs of Chinese fails their row at its first assert
          timed control_text_query control text-query -- tests -p k2-mpc-base --lib store::text_query
          timed plant_t0v_phonetic_signs_left_out plant t0v-phonetic-signs-left-out \
            'k2-mpc-base/store::text_query::tests::a_chinese_phonetic_sign_is_a_word_of_its_own' \
            crates/base/src/store/text_query.rs "a phonetic sign is a word of its own" MPC_T0V_MUTANT=phonetic-signs-left-out \
            -- tests -p k2-mpc-base --lib store::text_query
          # a node's address that is a word of the file's, left in the comments by a purge
          # (MPC_ANNOT_MUTANT, tests/annotations.rs): of a version, and by text
          timed control_purged_address control purged-address -- tests -p k2-mpc-base --test annotations
          timed plant_purge_keeps_addresses plant purge-keeps-addresses \
            'k2-mpc-base::annotations/a_version_purge_takes_an_address_that_is_a_name' \
            crates/base/tests/annotations.rs 'the name is gone' MPC_ANNOT_MUTANT=purge-keeps-addresses \
            -- tests -p k2-mpc-base --test annotations a_version_purge_takes_an_address_that_is_a_name
          timed plant_text_purge_keeps_addresses plant text-purge-keeps-addresses \
            'k2-mpc-base::annotations/a_purge_by_text_takes_an_address_that_holds_it' \
            crates/base/tests/annotations.rs 'no comment holds it' MPC_ANNOT_MUTANT=purge-keeps-addresses \
            -- tests -p k2-mpc-base --test annotations a_purge_by_text_takes_an_address_that_holds_it
          # the threads cap (MPC_ANNOT_MUTANT, tests/annotations.rs): counting every thread ever made,
          # deleted and purged ones too, fails the churn row, the purge row and the reopen row (which
          # reaches the cap through a deleted thread) at their own asserts
          timed plant_cap_counts_every_thread plant cap-counts-every-thread \
            'k2-mpc-base::annotations/a_doc_whose_threads_are_made_and_deleted_never_reaches_the_cap
             k2-mpc-base::annotations/a_purge_that_empties_a_thread_makes_it_stop_counting
             k2-mpc-base::annotations/the_threads_cap_counts_the_same_after_a_reopen' \
            crates/base/tests/annotations.rs 'row: ' MPC_ANNOT_MUTANT=cap-counts-every-thread \
            -- tests -p k2-mpc-base --test annotations
          timed plant_t0v_verb_log_kept_on_erase plant t0v-verb-log-kept-on-erase \
            'k2-mpc-base::tier0_verbs/verb_log_erasure_removes' \
            crates/base/tests/tier0_verbs.rs 'leaves no verb-log argument of their versions behind' MPC_T0V_MUTANT=verb-log-kept-on-erase \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed control_store_verb_logs control store-verb-logs -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_verb_log_kept_on_delete plant t0v-verb-log-kept-on-delete \
            'k2-mpc-base/store::verb_logs::tests::verb_log_retention_and_open' \
            crates/base/src/store/verb_logs.rs "row: retention removes the version's verb log with it" MPC_T0V_MUTANT=verb-log-kept-on-delete \
            -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_verb_log_stale_kept plant t0v-verb-log-stale-kept \
            'k2-mpc-base/store::verb_logs::tests::verb_log_retention_and_open' \
            crates/base/src/store/verb_logs.rs 'row: an open removes a log whose version is gone' MPC_T0V_MUTANT=verb-log-stale-kept \
            -- tests -p k2-mpc-base --lib store::verb_logs
          timed plant_t0v_version_made_hidden plant t0v-version-made-hidden \
            'k2-mpc-base::tier0_verbs/verb_version_event' \
            crates/base/tests/tier0_verbs.rs "a verb's version is told as a write's" MPC_T0V_MUTANT=version-made-hidden \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_next_page_dropped plant t0v-next-page-dropped \
            'k2-mpc-base::tier0_verbs/next_page_on_blob_doc' \
            crates/base/tests/tier0_verbs.rs 'the next call, in text and as data' MPC_T0V_MUTANT=next-page-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_caller_not_given plant t0v-caller-not-given \
            'k2-mpc-base::tier0_verbs/verb_knows_its_caller
             k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time | crates/base/tests/tier0_verbs.rs | stores the previewed bytes at the previewed time' \
            crates/base/tests/tier0_verbs.rs 'the verb is told who runs it and when' MPC_T0V_MUTANT=caller-not-given \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_expect_time_ignored plant t0v-expect-time-ignored \
            'k2-mpc-base::tier0_verbs/expect_keeps_the_previewed_time' \
            crates/base/tests/tier0_verbs.rs 'stores the previewed bytes at the previewed time' MPC_T0V_MUTANT=expect-time-ignored \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_refusal_details_dropped plant t0v-refusal-details-dropped \
            'k2-mpc-base::tier0_verbs/refusal_carries_details' \
            crates/base/tests/tier0_verbs.rs "the pack's typed details reach the report" MPC_T0V_MUTANT=refusal-details-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verb_warnings_dropped plant t0v-verb-warnings-dropped \
            'k2-mpc-base::tier0_verbs/verb_warnings_reach_the_host' \
            crates/base/tests/tier0_verbs.rs 'what the verb warned of, in text and as data' MPC_T0V_MUTANT=verb-warnings-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_change_check_dropped plant t0v-change-check-dropped \
            'k2-mpc-base::tier0_verbs/pack_check_refuses_every_writer
             k2-mpc-base::tier0_verbs/pack_check_of_outside_saves' \
            crates/base/tests/tier0_verbs.rs "the file type's check" MPC_T0V_MUTANT=change-check-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_view_first_node plant t0v-view-first-node \
            'k2-mpc-base::tier0_verbs/view_on_blob_doc' \
            crates/base/tests/tier0_verbs.rs "the view is the last changed node's place" MPC_T0V_MUTANT=view-first-node \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_seed_without_carry plant t0v-seed-without-carry \
            'k2-mpc-base::tier0_verbs/seeded_index_is_the_jobs' \
            crates/base/tests/tier0_verbs.rs 'the seeded index is the job' MPC_T0V_MUTANT=seed-without-carry \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_seed_skipped plant t0v-seed-skipped \
            'k2-mpc-base::tier0_verbs/seeded_index_is_the_jobs
             k2-mpc-base::tier0_verbs/next_verb_needs_no_job' \
            crates/base/tests/tier0_verbs.rs 'the seeded index' MPC_T0V_MUTANT=seed-skipped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_word_dropped plant t0v-word-dropped \
            'k2-mpc-base::tier0_verbs/verb_word' \
            crates/base/tests/tier0_verbs.rs 'the word is in capabilities and in the result' MPC_T0V_MUTANT=word-dropped \
            -- tests -p k2-mpc-base --test tier0_verbs
          timed plant_t0v_verbs_only_check_in_verb_path plant t0v-verbs-only-check-in-verb-path \
            'k2-mpc-base::tier0_verbs/verbs_only_admits_verbs' \
            crates/base/tests/tier0_verbs.rs 'its verb lands' MPC_T0V_MUTANT=verbs-only-check-in-verb-path \
            -- tests -p k2-mpc-base --test tier0_verbs
          # the reads across an outside save (tests/tier0_outside.rs): each plant alone
          timed control_tier0_outside control tier0-outside -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_reuse_reads_attached plant t0o-reuse-reads-attached \
            'k2-mpc-base::tier0_outside/outside_reuse_save
             k2-mpc-base::tier0_outside/outside_stored_state_matches_read
             k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs 'a reused key reads in doubt' MPC_T0V_MUTANT=reuse-reads-attached \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_judge_against_fingerprint plant t0o-judge-against-fingerprint \
            'k2-mpc-base::tier0_outside/outside_two_honest_edits
             k2-mpc-base::tier0_outside/outside_stored_state_matches_read' \
            crates/base/tests/tier0_outside.rs 'read no doubt' MPC_T0V_MUTANT=judge-against-fingerprint \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_keys_kept_uncounted plant t0o-keys-kept-uncounted \
            'k2-mpc-base::tier0_outside/outside_churn_save' \
            crates/base/tests/tier0_outside.rs 'keys_kept 0 of 3' MPC_T0V_MUTANT=keys-kept-uncounted \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_blame_label_missing plant t0o-blame-label-missing \
            'k2-mpc-base::tier0_outside/outside_kit_write_between' \
            crates/base/tests/tier0_outside.rs 'labels the rows that end on an outside save' MPC_T0V_MUTANT=blame-label-missing \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_reissues_answered plant t0o-reissues-answered \
            'k2-mpc-base::tier0_outside/outside_reissues_refuses' \
            crates/base/tests/tier0_outside.rs 'refuses E722' MPC_T0V_MUTANT=reissues-answered \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_stored_judge_by_fingerprint plant t0o-stored-judge-by-fingerprint \
            'k2-mpc-base::tier0_outside/outside_stored_state_matches_read
             k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs "the recorded state (and its event) is the read's" MPC_T0V_MUTANT=stored-judge-by-fingerprint \
            -- tests -p k2-mpc-base --test tier0_outside
          timed plant_t0o_stored_skips_unminted plant t0o-stored-skips-unminted \
            'k2-mpc-base::tier0_outside/outside_minted_keys_stored_matches_read' \
            crates/base/tests/tier0_outside.rs 'across a version whose keys were never recorded' MPC_T0V_MUTANT=stored-skips-unminted \
            -- tests -p k2-mpc-base --test tier0_outside
          # per-node --base, two agents and the seed gap (tests/tier0_base.rs): each plant alone
          timed control_tier0_base control tier0-base -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_whole_doc plant t0b-base-whole-doc \
            'k2-mpc-base::tier0_base/base_lands_untouched
             k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_field_level
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_created_keys_never_conflict
             k2-mpc-base::tier0_base/base_unproven_writer
             k2-mpc-base::tier0_base/weak_key_if_version
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_children_alone
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-whole-doc \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_ignored plant t0b-base-ignored \
            'k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-ignored \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_node_level_only plant t0b-base-node-level-only \
            'k2-mpc-base::tier0_base/base_field_level
             k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_children_alone' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-node-level-only \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_base_head_only plant t0b-base-head-only \
            'k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=base-head-only \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_created_keys_conflict plant t0b-created-keys-conflict \
            'k2-mpc-base::tier0_base/base_created_keys_never_conflict
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=created-keys-conflict \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_pairing_assumed plant t0b-pairing-assumed \
            'k2-mpc-base::tier0_base/base_unproven_writer
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=pairing-assumed \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_weak_key_guarded plant t0b-weak-key-guarded \
            'k2-mpc-base::tier0_base/weak_key_if_version
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=weak-key-guarded \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_plan_on_stale_head plant t0b-plan-on-stale-head \
            'k2-mpc-base::tier0_base/base_refuses_moved
             k2-mpc-base::tier0_base/base_selector_at_v
             k2-mpc-base::tier0_base/base_dry_run_refuses_alike
             k2-mpc-base::tier0_base/two_agents_one_drawing
             k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=plan-on-stale-head \
            -- tests -p k2-mpc-base --test tier0_base
          # a container's own record (index row format 3): the old count (every change to a
          # container its own) and the opposite fault (its own record not asked)
          timed plant_t0b_container_always_counted plant t0b-container-always-counted \
            'k2-mpc-base::tier0_base/base_container_children_alone' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=container-always-counted \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_container_never_counted plant t0b-container-never-counted \
            'k2-mpc-base::tier0_base/base_container_own_change_refused' \
            crates/base/tests/tier0_base.rs '--base per node' MPC_T0V_MUTANT=container-never-counted \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_seed_gap_loses plant t0b-seed-gap-loses \
            'k2-mpc-base::tier0_base/seed_gap_race
             k2-mpc-base::tier0_base/wait_and_retry_hides_gap' \
            crates/base/tests/tier0_base.rs 'never a lost edit' MPC_T0V_MUTANT=seed-gap-loses \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_reach_ignored plant t0b-reach-ignored \
            'k2-mpc-base::tier0_base/hold_layer_covers_members
             k2-mpc-base::tier0_base/hold_block_covers_subtree
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs "a hold's reach" MPC_T0V_MUTANT=reach-ignored \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_reach_at_hold_time plant t0b-reach-at-hold-time \
            'k2-mpc-base::tier0_base/hold_layer_covers_members' \
            crates/base/tests/tier0_base.rs "a hold's reach" MPC_T0V_MUTANT=reach-at-hold-time \
            -- tests -p k2-mpc-base --test tier0_base
          timed plant_t0b_lease_held_whole_verb plant t0b-lease-held-whole-verb \
            'k2-mpc-base::tier0_base/swarm_on_one_doc
             k2-mpc-base::tier0_base/two_agents_one_drawing' \
            crates/base/tests/tier0_base.rs 'no refusal for overlap in time' MPC_T0V_MUTANT=lease-held-whole-verb \
            -- tests -p k2-mpc-base --test tier0_base
          # a hold binds an agent's whole-file write (tests/tier0_holds_write.rs): each plant alone
          timed control_tier0_holds_write control tier0-holds-write -- tests -p k2-mpc-base --test tier0_holds_write
          timed plant_t0h_whole_write_skips_holds plant t0h-whole-write-skips-holds \
            'k2-mpc-base::tier0_holds_write/whole_write_respects_holds
             k2-mpc-base::tier0_holds_write/whole_write_hold_reach' \
            crates/base/tests/tier0_holds_write.rs 'binds a whole-file write' MPC_T0V_MUTANT=whole-write-skips-holds \
            -- tests -p k2-mpc-base --test tier0_holds_write
          timed plant_t0h_hold_during_upload_missed plant t0h-hold-during-upload-missed \
            'k2-mpc-base::tier0_holds_write/whole_write_hold_during_upload' \
            crates/base/tests/tier0_holds_write.rs 'while the write uploads' MPC_T0V_MUTANT=hold-during-upload-missed \
            -- tests -p k2-mpc-base --test tier0_holds_write
          # a tier-0 batch (tests/tier0_batch.rs): each plant alone fails the rows that read what
          # it breaks, at their own assertions
          timed control_tier0_batch control tier0-batch -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_commits_each plant t0batch-commits-each \
            'k2-mpc-base::tier0_batch/batch_one_version
             k2-mpc-base::tier0_batch/batch_all_or_nothing
             k2-mpc-base::tier0_batch/batch_strayed_union
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_claims_union
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_caps
             k2-mpc-base::tier0_batch/batch_seeds_index
             k2-mpc-base::tier0_batch/batch_race
             k2-mpc-base::tier0_batch/a_batch_commit_takes_the_group_durability' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-commits-each \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_plans_on_head plant t0batch-plans-on-head \
            'k2-mpc-base::tier0_batch/batch_sees_staged
             k2-mpc-base::tier0_batch/batch_exact
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-plans-on-head \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_compose_wrong plant t0batch-compose-wrong \
            'k2-mpc-base::tier0_batch/batch_sees_staged
             k2-mpc-base::tier0_batch/batch_exact
             k2-mpc-base::tier0_batch/batch_base_per_node
             k2-mpc-base::tier0_batch/batch_dry_run_matches_real
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-compose-wrong \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_base_last_call_only plant t0batch-base-last-call-only \
            'k2-mpc-base::tier0_batch/batch_base_per_node' \
            crates/base/tests/tier0_batch.rs '--base is checked per node over every call' MPC_T0V_MUTANT=batch-base-last-call-only \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_claims_first_call plant t0batch-claims-first-call \
            'k2-mpc-base::tier0_batch/batch_claims_union' \
            crates/base/tests/tier0_batch.rs 'a hold any call reaches refuses' MPC_T0V_MUTANT=batch-claims-first-call \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_lease_whole_run plant t0batch-lease-whole-run \
            'k2-mpc-base::tier0_batch/batch_lease_rules
             k2-mpc-base::tier0_batch/batch_race' \
            crates/base/tests/tier0_batch.rs 'batch_' MPC_T0V_MUTANT=batch-lease-whole-run \
            -- tests -p k2-mpc-base --test tier0_batch
          timed plant_t0batch_stray_unchecked plant t0batch-stray-unchecked \
            'k2-mpc-base::tier0_batch/batch_strayed_union' \
            crates/base/tests/tier0_batch.rs 'a node no call declared refuses the batch' MPC_T0V_MUTANT=stray-unchecked \
            -- tests -p k2-mpc-base --test tier0_batch
          # own records under the kit's offset format (tests/blob_index_v2.rs, MPC_INDEX_MUTANT):
          # with the pack's own format used instead, the same format without own digests (an
          # older kit's) reads the row of format 3
          timed control_blob_index_v2 control blob-index-v2 -- tests -p k2-mpc-base --test blob_index_v2
          timed plant_own_offset_skipped plant own-offset-skipped \
            'k2-mpc-base::blob_index_v2/own_records_live_out_of_an_older_kits_reach' \
            crates/base/tests/blob_index_v2.rs "out of an older kit's reach" MPC_INDEX_MUTANT=own-offset-skipped \
            -- tests -p k2-mpc-base --test blob_index_v2
          # attributes a pack leaves out (tests/index_defaults.rs, MPC_INDEX_MUTANT): not filled in
          # where a node is read, or filled in and not said so
          timed control_index_defaults control index-defaults -- tests -p k2-mpc-base --test index_defaults
          timed plant_ixdef_not_filled plant ixdef-not-filled \
            'k2-mpc-base::index_defaults/defaults_fill_a_node_read' \
            crates/base/tests/index_defaults.rs 'what was left out is shown, and named' MPC_INDEX_MUTANT=defaults-not-filled \
            -- tests -p k2-mpc-base --test index_defaults
          timed plant_ixdef_not_named plant ixdef-not-named \
            'k2-mpc-base::index_defaults/defaults_fill_a_node_read' \
            crates/base/tests/index_defaults.rs 'what was left out is shown, and named' MPC_INDEX_MUTANT=defaults-not-named \
            -- tests -p k2-mpc-base --test index_defaults
          # an index's memory per node (tests/index_mem.rs, MPC_INDEX_MUTANT): an index job that
          # holds a second copy of the draft is over the bound
          timed control_index_mem control index-mem -- tests -p k2-mpc-base --test index_mem
          timed plant_ixmem_draft_copied plant ixmem-draft-copied \
            'k2-mpc-base::index_mem/index_memory_per_node' \
            crates/base/tests/index_mem.rs 'within the bound' MPC_INDEX_MUTANT=draft-copied \
            -- tests -p k2-mpc-base --test index_mem
          # a node's attributes (index/attrs.rs, MPC_INDEX_MUTANT): held packed however many a pack
          # inserts, each insert copies them all
          timed control_index_attrs control index-attrs -- tests -p k2-mpc-base --lib index::attrs
          timed plant_ixattrs_always_packed plant ixattrs-always-packed \
            'k2-mpc-base/index::attrs::tests::many_inserts_take_a_bounded_step_each' \
            crates/base/src/index/attrs.rs 'walked and copied, at most' MPC_INDEX_MUTANT=attrs-always-packed \
            -- tests -p k2-mpc-base --lib index::attrs
          # a tier-0 revert, undo and redo (tests/tier0_revert.rs): each plant alone fails the
          # rows that read what it breaks, at their own assertions
          timed control_tier0_revert control tier0-revert -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_takes_whole_version plant t0rev-revert-takes-whole-version \
            'k2-mpc-base::tier0_revert/revert_one_version
             k2-mpc-base::tier0_revert/undo_own_only
             k2-mpc-base::tier0_revert/revert_stray_refused
             k2-mpc-base::tier0_revert/revert_container_children_alone
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge | crates/base/tests/tier0_revert.rs | redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'revert' MPC_T0V_MUTANT=revert-takes-whole-version \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_overwrites plant t0rev-revert-overwrites \
            'k2-mpc-base::tier0_revert/revert_conflict_names_who
             k2-mpc-base::tier0_revert/revert_container_own_change_refused
             k2-mpc-base::tier0_revert/revert_overlap_still_refused_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'since K refuses' MPC_T0V_MUTANT=revert-overwrites \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_container_always_counted plant t0rev-container-always-counted \
            'k2-mpc-base::tier0_revert/revert_container_children_alone' \
            crates/base/tests/tier0_revert.rs 'revert_container_children_alone' MPC_T0V_MUTANT=container-always-counted \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_container_never_counted plant t0rev-container-never-counted \
            'k2-mpc-base::tier0_revert/revert_container_own_change_refused' \
            crates/base/tests/tier0_revert.rs 'revert_container_own_change_refused' MPC_T0V_MUTANT=container-never-counted \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_ignores_author plant t0rev-revert-ignores-author \
            'k2-mpc-base::tier0_revert/revert_needs_author_or_owner' \
            crates/base/tests/tier0_revert.rs 'revert_needs_author_or_owner' MPC_T0V_MUTANT=revert-ignores-author \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_undo_latest_any plant t0rev-undo-latest-any \
            'k2-mpc-base::tier0_revert/undo_own_only
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge | crates/base/tests/tier0_revert.rs | redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs 'undo_own_only' MPC_T0V_MUTANT=undo-latest-any \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_redo_not_cleared plant t0rev-redo-not-cleared \
            'k2-mpc-base::tier0_revert/redo_cleared_by_new_edit' \
            crates/base/tests/tier0_revert.rs 'redo_cleared_by_new_edit' MPC_T0V_MUTANT=redo-not-cleared \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_skips_claims plant t0rev-revert-skips-claims \
            'k2-mpc-base::tier0_revert/revert_held_refused' \
            crates/base/tests/tier0_revert.rs 'revert_held_refused' MPC_T0V_MUTANT=revert-skips-claims \
            -- tests -p k2-mpc-base --test tier0_revert
          timed plant_t0rev_revert_head_merges plant t0rev-revert-head-merges \
            'k2-mpc-base::tier0_revert/revert_head_on_a_guarded_merge
             k2-mpc-base::tier0_revert/undo_head_on_a_guarded_merge
             k2-mpc-base::tier0_revert/redo_head_on_a_guarded_merge' \
            crates/base/tests/tier0_revert.rs '_head_on_a_guarded_merge' MPC_T0V_MUTANT=revert-head-merges \
            -- tests -p k2-mpc-base --test tier0_revert
          # a blob doc's markups (tests/tier0_markup.rs): each plant alone fails the rows that
          # read what it breaks, at their own assertions
          timed control_tier0_markup control tier0-markup -- tests -p k2-mpc-base --test tier0_markup
          timed plant_t0mark_markup_not_named plant t0mark-markup-not-named \
            'k2-mpc-base::tier0_markup/markup_named_in_the_log_and_blame | crates/base/tests/tier0_markup.rs | the log names the markup, and only it
             k2-mpc-base::tier0_markup/markup_named_by_undo | crates/base/tests/tier0_markup.rs | undo and redo name the markup they took away
             k2-mpc-base::tier0_markup/markup_batch_is_all_or_none | crates/base/tests/tier0_markup.rs | a batch is a markup when every call is one
             k2-mpc-base::tier0_markup/markup_of_versions_recorded_before' \
            crates/base/tests/tier0_markup.rs "the pack's verbs say what a recorded version is" MPC_T0V_MUTANT=markup-not-named \
            -- tests -p k2-mpc-base --test tier0_markup
          timed plant_t0mark_markup_any_call plant t0mark-markup-any-call \
            'k2-mpc-base::tier0_markup/markup_batch_is_all_or_none' \
            crates/base/tests/tier0_markup.rs 'a batch is a markup when every call is one' MPC_T0V_MUTANT=markup-any-call \
            -- tests -p k2-mpc-base --test tier0_markup
          # the mint floor and last_changed_by_caller (tests/tier0_floor.rs): each plant alone
          # fails the rows that read what it breaks, at their own assertions
          timed control_tier0_floor control tier0-floor -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_floor_ignored plant t0f-floor-ignored \
            'k2-mpc-base::tier0_floor/floor_kept_over_a_lower_save
             k2-mpc-base::tier0_floor/floor_never_lowered_by_history' \
            crates/base/tests/tier0_floor.rs 'never lower' MPC_T0V_MUTANT=floor-ignored \
            -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_floor_not_persisted plant t0f-floor-not-persisted \
            'k2-mpc-base::tier0_floor/floor_survives_a_reopen' \
            crates/base/tests/tier0_floor.rs 'row 2:' MPC_T0V_MUTANT=floor-not-persisted \
            -- tests -p k2-mpc-base --test tier0_floor
          timed plant_t0f_mine_counts_unsettled plant t0f-mine-counts-unsettled \
            'k2-mpc-base::tier0_floor/mine_unsettled_is_never_yours' \
            crates/base/tests/tier0_floor.rs 'row 6:' MPC_T0V_MUTANT=mine-counts-unsettled \
            -- tests -p k2-mpc-base --test tier0_floor
          # the opened-pin plants (differential::OpenedMutant, MPC_OPENED_MUTANT): each fails the
          # rows of tests/opened.rs that read what it breaks, at their own assertions
          timed control_opened control opened -- tests -p k2-mpc-base --test opened
          timed plant_opened_in_memory plant opened-in-memory \
            'k2-mpc-base::opened/opened_pin_persists
             k2-mpc-base::opened/pin_survives_rewrite
             k2-mpc-base::opened/live_opened_pin_persists' \
            crates/base/tests/opened.rs 'the pin outlives a restart' MPC_OPENED_MUTANT=opened-in-memory \
            -- tests -p k2-mpc-base --test opened
          timed plant_pin_unchecked plant pin-unchecked \
            'k2-mpc-base::opened/pin_checked_at_use' \
            crates/base/tests/opened.rs 'pin is dropped' MPC_OPENED_MUTANT=pin-unchecked \
            -- tests -p k2-mpc-base --test opened
          timed plant_pin_never_moves plant pin-never-moves \
            'k2-mpc-base::opened/pin_moves_with_outside_save
             k2-mpc-base::opened/live_pin_moves_with_outside_save' \
            crates/base/tests/opened.rs 'the pin follows the app' MPC_OPENED_MUTANT=pin-never-moves \
            -- tests -p k2-mpc-base --test opened
          timed plant_file_now_skips_check plant file-now-skips-check \
            'k2-mpc-base::opened/file_now_takes_in_first
             k2-mpc-base::opened/live_file_now_takes_in_first' \
            crates/base/tests/opened.rs 'not a stale one' MPC_OPENED_MUTANT=file-now-skips-check \
            -- tests -p k2-mpc-base --test opened
          timed plant_hold_ignored plant hold-ignored \
            'k2-mpc-base::opened/file_now_holds_write_backs
             k2-mpc-base::opened/live_file_now_holds_write_backs' \
            crates/base/tests/opened.rs 'held: the file waits' MPC_OPENED_MUTANT=hold-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_opened_ignored plant opened-ignored \
            'k2-mpc-base::opened/opened_save_merges
             k2-mpc-base::opened/text_save_merges_from_opened
             k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs
             k2-mpc-base::opened/grid_save_merges_from_opened
             k2-mpc-base::opened/keyed_save_merges_from_opened' \
            crates/base/tests/opened.rs 'merged from the opened version' MPC_OPENED_MUTANT=opened-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_base_is_always_known plant base-is-always-known \
            'k2-mpc-base::opened/no_pin_keeps_today' \
            crates/base/tests/opened.rs 'no pin keeps both' MPC_OPENED_MUTANT=base-is-always-known \
            -- tests -p k2-mpc-base --test opened
          timed plant_clash_merged plant clash-merged \
            'k2-mpc-base::opened/keyed_clash_keeps_both' \
            crates/base/tests/opened.rs 'a clash keeps both' MPC_OPENED_MUTANT=clash-merged \
            -- tests -p k2-mpc-base --test opened
          timed plant_view_check_skipped plant view-check-skipped \
            'k2-mpc-base::opened/keyed_merge_checks_pack_rules' \
            crates/base/tests/opened.rs 'the pack refused the merged doc' MPC_OPENED_MUTANT=view-check-skipped \
            -- tests -p k2-mpc-base --test opened
          timed plant_stamp_ignored plant stamp-ignored \
            'k2-mpc-base::opened/stamped_base_first
             k2-mpc-base::opened/unknown_stamp_keeps_both' \
            crates/base/tests/opened.rs 'stamp decides' MPC_OPENED_MUTANT=stamp-ignored \
            -- tests -p k2-mpc-base --test opened
          timed plant_text_base_synced plant text-base-synced \
            'k2-mpc-base::opened/text_save_merges_from_opened
             k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs' \
            crates/base/tests/opened.rs 'merged from the opened version' MPC_OPENED_MUTANT=text-base-synced \
            -- tests -p k2-mpc-base --test opened
          timed plant_kept_pairs_dropped plant kept-pairs-dropped \
            'k2-mpc-base::opened/text_clash_from_opened_reports_kept_pairs' \
            crates/base/tests/opened.rs 'kept pairs: the live line' MPC_OPENED_MUTANT=kept-pairs-dropped \
            -- tests -p k2-mpc-base --test opened
          # the host's count of the native engine's load-check bugs (NativeLoadChecks::p0, the plant
          # MPC_ADAPTER_PLANT): leaving out the write-back disagreements fails its sum row at the sum
          timed control_p0 control p0-count -- tests -p k2-mpc-base --features native --lib engine::native::tests::p0_counts_both_kinds_of_engine_bug
          timed plant_p0_ignores_disagreements plant p0-ignores-disagreements \
            'k2-mpc-base/engine::native::tests::p0_counts_both_kinds_of_engine_bug' \
            crates/base/src/engine/native.rs 'row: the P0 count sums both kinds' MPC_ADAPTER_PLANT=p0-ignores-disagreements \
            -- tests -p k2-mpc-base --features native --lib engine::native::tests::p0_counts_both_kinds_of_engine_bug
          # the lent record reads (MPC_ADAPTER_PLANT, the kit's lib with the native engine): each of
          # the adapter's record sources copying what it holds in memory, as a source that doesn't
          # lend does, fails its own row of store/native_lent_tests.rs at its lent assert
          timed control_lent_reads control lent-reads -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_records plant read-cow-default-on-records \
            'k2-mpc-base/store::native_lent_tests::in_memory_records_lend_every_record' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-records \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_stored_records plant read-cow-default-on-stored-records \
            'k2-mpc-base/store::native_lent_tests::stored_records_lend_their_pending_tail_and_rewrites' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-stored-records \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_pinned plant read-cow-default-on-pinned \
            'k2-mpc-base/store::native_lent_tests::a_loads_records_lend_what_the_doc_holds_in_memory' \
            crates/base/src/store/native_lent_tests.rs 'is lent in place' MPC_ADAPTER_PLANT=read-cow-default-on-pinned \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          timed plant_read_cow_default_on_backing plant read-cow-default-on-backing \
            'k2-mpc-base/store::native_lent_tests::a_docs_records_lend_what_their_variant_lends' \
            crates/base/src/store/native_lent_tests.rs 'is lent as its variant lends it' MPC_ADAPTER_PLANT=read-cow-default-on-backing \
            -- tests -p k2-mpc-base --features native --lib store::native_lent_tests
          # the native engine's single-writer mode (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): each fault fails its own row of store/native_mode_tests.rs (or the blame copy's
          # row) at that row's assert, the row alone selected
          timed control_mode_rows control mode-rows -- tests -p k2-mpc-base --features native --lib store::native_mode_tests
          timed plant_commit_s_record_dropped plant commit-s-record-dropped \
            'k2-mpc-base/store::native_mode_tests::every_commit_writes_its_s_record_with_it' \
            crates/base/src/store/native_mode_tests.rs 'the commit wrote the change and its S record' MPC_ADAPTER_PLANT=commit-s-record-dropped \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::every_commit_writes_its_s_record_with_it
          timed plant_purge_s_before_marker plant purge-s-before-marker \
            'k2-mpc-base/store::native_mode_tests::a_purge_keeps_its_s_record_after_its_markers' \
            crates/base/src/store/native_mode_tests.rs 'one S record for the purge' MPC_ADAPTER_PLANT=purge-s-before-marker \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::a_purge_keeps_its_s_record_after_its_markers
          timed plant_cut_sets_stable plant cut-sets-stable \
            'k2-mpc-base/store::native_mode_tests::a_cut_of_a_single_writer_doc_takes_no_s_step' \
            crates/base/src/store/native_mode_tests.rs 'the cut of a single-writer doc' MPC_ADAPTER_PLANT=cut-sets-stable \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::a_cut_of_a_single_writer_doc_takes_no_s_step
          timed plant_open_stable_not_written plant open-stable-not-written \
            'k2-mpc-base/store::native_mode_tests::an_open_that_lifts_s_writes_it_before_returning' \
            crates/base/src/store/native_mode_tests.rs 'the store holds the lifted S record' MPC_ADAPTER_PLANT=open-stable-not-written \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::an_open_that_lifts_s_writes_it_before_returning
          # the lift's generation check skipped: the open is still refused (the doc's own check of
          # what a commit wrote), so the row catches it where the lift's check is the only guard,
          # the store holding the lift's record too (the same property: nothing written on a
          # moved store)
          timed plant_lift_ignores_moved_gen plant lift-ignores-moved-gen \
            'k2-mpc-base/store::native_mode_tests::an_open_whose_store_moved_writes_nothing' \
            crates/base/src/store/native_mode_tests.rs 'only the other write is stored' MPC_ADAPTER_PLANT=lift-ignores-moved-gen \
            -- tests -p k2-mpc-base --features native --lib store::native_mode_tests::an_open_whose_store_moved_writes_nothing
          # the same lift fault met by a reload's next edit (store/native_purge_tests.rs): the torn
          # arm's edit after the reload is refused MPCE-E580, caught at that assert, the row alone
          timed plant_open_stable_not_written_reload plant open-stable-not-written-reload \
            'k2-mpc-base/store::native_purge_tests::a_reloaded_doc_edits_purges_and_reloads_with_no_e580' \
            crates/base/src/store/native_purge_tests.rs 'no MPCE-E580' MPC_ADAPTER_PLANT=open-stable-not-written \
            -- tests -p k2-mpc-base --features native --lib store::native_purge_tests::a_reloaded_doc_edits_purges_and_reloads_with_no_e580
          timed plant_copy_as_twin plant copy-as-twin \
            'k2-mpc-base/session::native_beta_tests::the_blame_checks_copy_is_independent_of_the_live_doc' \
            crates/base/src/session/native_beta_tests.rs 'the copy found' MPC_ADAPTER_PLANT=copy-as-twin \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_blame_checks_copy_is_independent_of_the_live_doc
          # the native engine's store switches (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): a purge's or a cut's switch never released, or released before the store's
          # commit, fails its own rows of store/native_switch_tests.rs at their own asserts (each
          # row runs under the plants that reach it), and the session's purge row
          timed control_switch_rows control switch-rows -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_purge_switch_never_released plant purge-switch-never-released \
            'k2-mpc-base/store::native_switch_tests::an_edit_between_a_purge_and_its_commit_is_refused_then_taken | crates/base/src/store/native_switch_tests.rs | commit is taken
             k2-mpc-base/store::native_switch_tests::a_purges_switch_is_released_after_its_commit | crates/base/src/store/native_switch_tests.rs | released once, after the store
             k2-mpc-base/store::native_switch_tests::a_purge_of_a_doc_no_store_holds_takes_the_next_edit | crates/base/src/store/native_switch_tests.rs | a doc no store holds is taken' \
            crates/base/src/store/native_switch_tests.rs 'row:' MPC_ADAPTER_PLANT=purge-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_purge_switch_released_at_stage plant purge-switch-released-at-stage \
            'k2-mpc-base/store::native_switch_tests::an_edit_between_a_purge_and_its_commit_is_refused_then_taken | crates/base/src/store/native_switch_tests.rs | commit is refused MPCE-E584
             k2-mpc-base/store::native_switch_tests::a_purges_switch_is_released_after_its_commit | crates/base/src/store/native_switch_tests.rs | released once, after the store' \
            crates/base/src/store/native_switch_tests.rs 'row:' MPC_ADAPTER_PLANT=purge-switch-released-at-stage \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_cut_switch_never_released plant cut-switch-never-released \
            'k2-mpc-base/store::native_switch_tests::a_new_doc_takes_edits_after_its_first_cut
             k2-mpc-base/store::native_switch_tests::a_stored_doc_takes_edits_after_each_kind_of_cut' \
            crates/base/src/store/native_switch_tests.rs 'cut is taken' MPC_ADAPTER_PLANT=cut-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed plant_cut_switch_released_before_commit plant cut-switch-released-before-commit \
            'k2-mpc-base/store::native_switch_tests::a_cuts_switch_is_released_after_the_stores_commit' \
            crates/base/src/store/native_switch_tests.rs 'switch released after the store' MPC_ADAPTER_PLANT=cut-switch-released-before-commit \
            -- tests -p k2-mpc-base --features native --lib store::native_switch_tests
          timed control_switch_session control switch-session -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken
          timed plant_purge_switch_never_released_session plant purge-switch-never-released-session \
            'k2-mpc-base/session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken' \
            crates/base/src/session/native_beta_tests.rs 'the next edit after the purge is taken' MPC_ADAPTER_PLANT=purge-switch-never-released \
            -- tests -p k2-mpc-base --features native --lib session::native_beta_tests::the_next_edit_after_a_native_purge_is_taken
          # list and map roots on a native store (MPC_ADAPTER_PLANT, the kit's lib with the native
          # engine): the kit's cut writing record 1 of a checkpoint that takes several records
          # without its parts fails the root-kinds row at its reload after the cut, the only row
          # of the native store's rows (every store::native module) to fail
          timed control_native_store_rows control native-store-rows -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_cut_drops_checkpoint_parts plant cut-drops-checkpoint-parts \
            'k2-mpc-base/store::native_root_kind_tests::list_and_map_roots_read_back_after_the_kits_cut' \
            crates/base/src/store/native_root_kind_tests.rs 'row: the cut store reloads' MPC_ADAPTER_PLANT=cut-drops-checkpoint-parts \
            -- tests -p k2-mpc-base --features native --lib store::native
          # the adapter's list and map roots (store::native_structured_tests, through the
          # test-only structured constructor): the no-op entries, the order of a mixed change's
          # edits, the holder contract and the check of a change's entries
          timed plant_no_op_entries_dropped plant no-op-entries-dropped \
            'k2-mpc-base/store::native_structured_tests::list_and_map_edits_and_reads_match_yrs' \
            crates/base/src/store/native_structured_tests.rs 'row: the applied entries' MPC_ADAPTER_PLANT=no-op-entries-dropped \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_structured_before_text plant structured-before-text \
            'k2-mpc-base/store::native_structured_tests::a_change_mixing_text_and_list_edits_reads_as_on_yrs' \
            crates/base/src/store/native_structured_tests.rs 'row: the mixed change applies' MPC_ADAPTER_PLANT=structured-before-text \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_winner_unmasked plant winner-unmasked \
            'k2-mpc-base/store::native_structured_tests::list_and_map_edits_and_reads_match_yrs k2-mpc-base/store::native_structured_tests::winner_keeps_the_kits_contract' \
            crates/base/src/store/native_structured_tests.rs 'row: winner' MPC_ADAPTER_PLANT=winner-unmasked \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_check_runs_skips_structured plant check-runs-skips-structured \
            'k2-mpc-base/store::native_structured_tests::a_wrong_list_entry_fails_the_adapters_check' \
            crates/base/src/store/native_structured_tests.rs 'catches a wrong list entry' MPC_ADAPTER_PLANT=check-runs-skips-structured \
            -- tests -p k2-mpc-base --features native --lib store::native
          # a merge's stream reading the kit's masked holder names no write for a restore or a map
          # delete; one that names an element's insert for any op names it for a move nobody made
          timed plant_stream_reads_masked plant stream-reads-masked \
            'k2-mpc-base/store::native_structured_tests::winner_and_the_streams_write_answer_different_questions' \
            crates/base/src/store/native_structured_tests.rs "row: the stream's writes" MPC_ADAPTER_PLANT=stream-reads-masked \
            -- tests -p k2-mpc-base --features native --lib store::native
          timed plant_stream_names_insert plant stream-names-insert \
            'k2-mpc-base/store::native_structured_tests::winner_and_the_streams_write_answer_different_questions' \
            crates/base/src/store/native_structured_tests.rs 'row: a move an insert holds names none' MPC_ADAPTER_PLANT=stream-names-insert \
            -- tests -p k2-mpc-base --features native --lib store::native
          # hunk parity (MPC_ADAPTER_PLANT, the kit's lib with the native engine): the kit's hunk
          # check skipped on the native path lets an empty insertion the kit refuses reach the
          # engine, which takes it: the shape row and the random row of
          # engine/hunk_parity_tests.rs each fail at their 'the engines end alike' assert
          timed control_hunk_parity control hunk-parity -- tests -p k2-mpc-base --features native --lib engine::hunk_parity_tests
          timed plant_hunk_check_skipped plant hunk-check-skipped \
            'k2-mpc-base/engine::hunk_parity_tests::each_hunk_shape_ends_alike_on_both_engines
             k2-mpc-base/engine::hunk_parity_tests::random_hunk_lists_end_alike_on_both_engines' \
            crates/base/src/engine/hunk_parity_tests.rs 'the engines end alike' MPC_ADAPTER_PLANT=hunk-check-skipped \
            -- tests -p k2-mpc-base --features native --lib engine::hunk_parity_tests
          # the hunks of a change (MPC_ADAPTER_PLANT), in a release build, where nothing reads them:
          # a text edit asking for them anyway fails at its count (a debug build's check reads them,
          # so its edits do ask, and the plant changes nothing there)
          timed control_hunks_release control hunks-release -- tests --release -p k2-mpc-base --features native --lib engine::hunk_parity_tests
          timed plant_hunks_left_on plant hunks-left-on \
            'k2-mpc-base/engine::hunk_parity_tests::a_text_edit_asks_for_hunks_only_where_they_are_read' \
            crates/base/src/engine/hunk_parity_tests.rs 'asks for hunks only where this build reads them' MPC_ADAPTER_PLANT=hunks-left-on \
            -- tests --release -p k2-mpc-base --features native --lib engine::hunk_parity_tests::a_text_edit_asks_for_hunks_only_where_they_are_read
          # switching a doc's engine, the re-mint (MPC_BETA_PLANT, the kit's lib): run lengths
          # taken as bytes put the target's IDs where its engine didn't, refused by the re-mint's
          # own ID check, at the Unicode row's re-mint (ASCII rows have bytes = units); one client
          # for all the text, or no provenance rows rebuilt, fail every row's attribution (each
          # row has several authors and restored text); the carry leaving a run out is refused by
          # its decode check as text; two runs' owners swapped in the rebuilt clients rows, or a
          # stand-in root's span naming the wrong change, keep every ID well formed (the ID check
          # passes) and fail the rows at their attribution asserts
          timed control_remint control remint -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_units_as_bytes plant switch-units-as-bytes \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode' \
            crates/base/src/session/live/remint_tests.rs 'the re-mint failed' MPC_BETA_PLANT=switch-units-as-bytes \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_blames_import plant switch-blames-import \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-blames-import \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_drops_provenance plant switch-drops-provenance \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-drops-provenance \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_revert_carry_drops_run plant revert-carry-drops-run \
            'k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs "the carry's decode check passes" MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_swaps_run_authors plant switch-swaps-run-authors \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-swaps-run-authors \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          timed plant_switch_stand_in_wrong_change plant switch-stand-in-wrong-change \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-stand-in-wrong-change \
            -- tests -p k2-mpc-base --lib session::live::remint_tests
          # the same plants with the native engine: each row goes standard -> native -> standard
          # and native -> standard -> native, and the carry runs to both engines
          timed control_remint_native control remint-native -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_units_as_bytes_native plant switch-units-as-bytes \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode' \
            crates/base/src/session/live/remint_tests.rs 'the re-mint failed' MPC_BETA_PLANT=switch-units-as-bytes \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_blames_import_native plant switch-blames-import \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-blames-import \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_drops_provenance_native plant switch-drops-provenance \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-drops-provenance \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_revert_carry_drops_run_native plant revert-carry-drops-run \
            'k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs "the carry's decode check passes" MPC_BETA_PLANT=revert-carry-drops-run \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_swaps_run_authors_native plant switch-swaps-run-authors \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-swaps-run-authors \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          timed plant_switch_stand_in_wrong_change_native plant switch-stand-in-wrong-change \
            'k2-mpc-base/session::live::remint_tests::remint_round_trip_plain
             k2-mpc-base/session::live::remint_tests::remint_round_trip_unicode
             k2-mpc-base/session::live::remint_tests::remint_round_trip_large
             k2-mpc-base/session::live::remint_tests::remint_carry_turns_the_restored_copy_into_the_current_text' \
            crates/base/src/session/live/remint_tests.rs 'attribution' MPC_BETA_PLANT=switch-stand-in-wrong-change \
            -- tests -p k2-mpc-base --features native --lib session::live::remint_tests
          # the targets check's model (MPC_TOOLS_PLANT, the tools binary's unit tests, src/
          # targets.rs): a test or bench target a command names (--test NAME, --bench NAME)
          # counted as only built when its `test` flag is off (the old rule) fails the two
          # named rows at their asserts; the unnamed `cargo test` row reads built either way.
          # The tools binary is its own workspace: --no-fail-fast (its own nextest settings)
          timed control_tools_targets control tools-targets -- tests --manifest-path tools/mpc-tools/Cargo.toml --lib targets::tests --no-fail-fast
          timed plant_named_test_false_as_build plant named-test-false-as-build \
            'mpc-tools/targets::tests::a_test_false_target_named_by_test_is_run
             mpc-tools/targets::tests::a_bench_false_target_named_by_bench_is_run' \
            src/targets.rs "is run" MPC_TOOLS_PLANT=named-test-false-as-build \
            -- tests --manifest-path tools/mpc-tools/Cargo.toml --lib targets::tests --no-fail-fast
          # a row that leaves a target out because it is "run by hand" accepted
          timed plant_by_hand_is_a_reason plant by-hand-is-a-reason \
            'mpc-tools/targets::tests::a_target_left_out_because_it_is_run_by_hand_is_refused' \
            src/targets.rs "run by hand is no reason" MPC_TOOLS_PLANT=by-hand-is-a-reason \
            -- tests --manifest-path tools/mpc-tools/Cargo.toml --lib targets::tests --no-fail-fast
          plants_summary ;;
  # scripts/check.sh's fmt and clippy, on a node (--needs rust@stable+clippy+rustfmt on k2-node
  # 0.46.7, else tools/job.sh's job-local toolchain); a --repo job only (the whole workspace)
  # first: the tree is the commit (tools/lint-guard.sh; its plants in tools/test-lint-guard.sh),
  # so every lint step below checks the committed files, never ones an earlier step changed
  lint) timed lint_guard_selftest sh tools/test-lint-guard.sh
          timed lint_guard sh tools/lint-guard.sh .
          timed fmt lint cargo fmt -p k2-mpc-base -p k2-mpc-spec-undo -- --check
          timed clippy lint cargo clippy -p k2-mpc-base -p k2-mpc-spec-undo --all-targets -- -D warnings
          # the kit alone with every target and no feature a workspace member turns on (the
          # conformance crate's turn on the native engine above): a host builds the kit without
          # it, so test-only code a native row alone uses shows as dead code here
          timed clippy_base_alone lint cargo clippy -p k2-mpc-base --all-targets -- -D warnings
          timed clippy_mutants lint cargo clippy -p k2-mpc-spec-undo --all-targets --features mutants -- -D warnings
          # the kit's lib alone, as a host builds it: no test cfg and no feature a workspace member
          # turns on, so a value read only by a test-build counter shows as dead code here
          timed clippy_lib lint cargo clippy -p k2-mpc-base --lib -- -D warnings
          # the tools binary (tools/mpc-tools): its own workspace and lock
          timed tools_fmt lint cargo fmt --manifest-path tools/mpc-tools/Cargo.toml -- --check
          timed tools_clippy lint cargo clippy --locked --manifest-path tools/mpc-tools/Cargo.toml --all-targets -- -D warnings
          # and still the commit after every step (none may format or edit what it checks)
          timed lint_guard_after sh tools/lint-guard.sh .
          ;;
  # --show-output: each pin test prints how many rows it checked (a pass that checked none fails)
  tools) timed tools_build cargo test --locked --manifest-path tools/mpc-tools/Cargo.toml --no-run
          timed tools each cargo test --locked --manifest-path tools/mpc-tools/Cargo.toml -- --show-output
          # every RustSec advisory for a crate in any tracked lock fails unless the repo's ignore
          # list (tools/advisories-ignore.txt) names it (tools/check-advisories.sh), and its
          # self-test (a lock at an advised version, an ignore entry matching nothing: each red
          # alone); cargo-deny installed once into the job's cache (the lane cache in a job)
          CD=${K2_JOB_CACHE:-$HOME/.cargo}/cargo-deny; PATH="$CD/bin:$PATH"; export PATH
          timed cargo_deny sh -c 'cargo deny --version > /dev/null 2>&1 || cargo install -q --locked --root "$1" cargo-deny' sh "$CD"
          timed advisories sh tools/check-advisories.sh
          timed advisories_selftest sh tools/test-check-advisories.sh
          ;;
  *) echo "unknown PART $PART" >&2; exit 2 ;;
esac
# every target the list says this part runs ran a test of its own (lint, evidence and wire-guard run
# none); a shard of a part runs only some of them: it prints those it ran (tools/each-target.sh
# show), and tools/add-up.sh judges them with the other shards'
case $PART in
  lint|evidence|wire-guard) ;;
  *) if [ -n "$PL_PART" ]; then timed each_target_shard sh tools/each-target.sh show "$PL_PART" "$RAN"
     else timed each_target sh tools/each-target.sh judge "$PART" "$RAN"; fi ;;
esac
rm -f "$RAN"
