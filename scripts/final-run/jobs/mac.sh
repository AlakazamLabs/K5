# final-run macOS job: the Mac-only part, k2-core whole (its Trash and keychain
# tests run only on a Mac, and never on the release Mac), built and run here.
# A test that waits on a prompt is ended by the ci profile's slow-timeout and
# named TIMEOUT, never answered.
#
# env FR_BRAND=k2|k5. Out: junit-mac.xml, "FR SUMMARY mac" and keychain lines.
[ "$(uname -s)" = Darwin ] || fr_die "not a Mac"
fr_brand "${FR_BRAND:?}"
# A target folder per brand in the warm slot (the brand is compiled in).
[ -n "${CARGO_TARGET_DIR:-}" ] && export CARGO_TARGET_DIR="$CARGO_TARGET_DIR/final-run-$FR_BRAND"
# 4 cargo jobs: a cold k2-core test build with 7 went past the Mac share's 12 GB.
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS="${FR_BUILD_JOBS:-4}"
FRPC_SRC=/usr/bin/true ./scripts/fetch-frpc.sh >/dev/null 2>&1 || fr_die "frpc stand-in failed"
# shellcheck disable=SC1091
source scripts/lib/build-binaries.sh
k2_mac_build_env
k2_clear_failed_cmake_dirs
K="$(security list-keychains -d user 2>/dev/null)"
t=$SECONDS
cargo build --locked -p k2-ptyd --bins > "$HOME/p.log" 2>&1 || { tail -20 "$HOME/p.log"; fr_die "k2-ptyd build failed"; }
fr_say "STEP build-ptyd ok $((SECONDS - t))s"
touch "$HOME/run-start"; t=$SECONDS
cargo nextest list --locked -p k2-core --message-format oneline > "$FR_OUT/expected-mac.txt" 2> "$HOME/l.log" \
    || { tail -30 "$HOME/l.log"; fr_die "k2-core build failed"; }
fr_say "STEP build-core ok $((SECONDS - t))s"
cargo nextest list --locked -p k2-core --run-ignored only --message-format oneline > "$FR_OUT/ignored-mac.txt" 2>/dev/null
t=$SECONDS
cargo nextest run --locked -p k2-core --profile ci --test-threads "$FR_CPUS" --no-tests=fail \
    --status-level pass --final-status-level fail > "$HOME/run.log" 2>&1
rc=$?
[ "$rc" = 0 ] || fr_red
f=$(find "$FR_ROOT/target" "${CARGO_TARGET_DIR:-/nonexistent}" -name junit.xml -newer "$HOME/run-start" 2>/dev/null | head -1)
[ -n "$f" ] && cp "$f" "$FR_OUT/junit-mac.xml" || fr_say "NO JUNIT mac"
fr_say "SUMMARY mac rc=$rc secs=$((SECONDS - t)) | $(grep -E '^ *Summary \[' "$HOME/run.log" | tail -1 | sed -E 's/^ +//')"
grep -E '^ *(FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGKILL|LEAK) \[' "$HOME/run.log" | sed -E 's/^ +//' | sort -u | sed 's/^/FR RED mac | /'
grep -vE "^ *PASS \[" "$HOME/run.log" > "$FR_OUT/run-mac.log"
# Counted from the JUnit: every test that ran is in it.
fr_say "KEYCHAIN tests run: $(grep -cE '<testcase name="[^"]*macos_keychain_tests::' "$FR_OUT/junit-mac.xml" 2>/dev/null), failed: $(grep -cE ' (FAIL|TIMEOUT) .*macos_keychain_tests::' "$HOME/run.log")"
fr_say "TRASH tests run: $(grep -cE '<testcase name="[^"]*(safe_delete|trash)' "$FR_OUT/junit-mac.xml" 2>/dev/null)"
[ "$(security list-keychains -d user 2>/dev/null)" = "$K" ] && fr_say "KEYCHAIN search list unchanged" || { fr_say "KEYCHAIN SEARCH LIST CHANGED"; fr_red; }
kc=$(ls "${TMPDIR:-/tmp}" | grep -c '^k2-kc-'); fr_say "KEYCHAIN temporary ones left: $kc"; [ "$kc" = 0 ] || fr_red
fr_say "JOB DONE mac after ${SECONDS}s (exit $FR_RC)"
exit "$FR_RC"
