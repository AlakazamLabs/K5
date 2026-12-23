#!/usr/bin/env bash
# Fenced session starts over the terminal host on a real kernel: runs the
# ignored tests of crates/k2-daemon/tests/fenced_start_over_ptyd_integration.rs
# (the daemon's spawn path, k2-ptyd, the exec helper and a real Landlock
# fence), in one process, as cargo test runs them.
#
# It lists the tests first and passes only when each of the four below is
# listed and ends "ok", and the run ends "test result: ok. N passed;
# 0 failed; 0 ignored" with N the number listed. A test that isn't there,
# fails, or doesn't run, fails it.
#
# Needs: Linux with Landlock, cargo, git (the worktree tests make
# repositories). The brand is the caller's (K2_BRAND_DIR).
#
#   scripts/ci/fence-worktree-start-run.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
[ "$(uname -s)" = Linux ] || { echo "fence-worktree-start-run: Linux only" >&2; exit 2; }
grep -q landlock /sys/kernel/security/lsm || { echo "fence-worktree-start-run: Landlock is not on in this kernel (lsm=$(cat /sys/kernel/security/lsm))" >&2; exit 2; }
command -v git >/dev/null || { echo "fence-worktree-start-run: missing: git" >&2; exit 2; }
tests=(
    a_chat_in_a_fenced_worktree_is_saved_and_resumed
    a_fenced_session_gets_its_environment_and_nothing_of_the_helpers
    a_session_in_a_worktree_is_fenced_and_works_however_it_starts
    everyday_work_in_a_worktree_tab_and_what_the_fence_closes
)
run=(cargo test --locked -p k2-daemon --test fenced_start_over_ptyd_integration)
"${run[@]}" --no-run
listed="$("${run[@]}" -- --ignored --list 2>/dev/null | sed -n 's/: test$//p')"
want="$(printf '%s\n' "$listed" | grep -c . || true)"
for t in "${tests[@]}"; do
    printf '%s\n' "$listed" | grep -qx "$t" || { echo "fence-worktree-start-run: not in the test binary: $t" >&2; exit 1; }
done
[ "$want" -ge "${#tests[@]}" ] || { echo "fence-worktree-start-run: $want tests listed, at least ${#tests[@]} wanted" >&2; exit 1; }
echo "fence-worktree-start-run: tests to run: $want"
# The harness's lines (stdout) are checked; the daemon's log, which it
# writes to stderr, is kept apart and shown when the run fails.
log="$(mktemp)"; err="$(mktemp)"
trap 'rm -f "$log" "$err"' EXIT
set +e
"${run[@]}" -- --ignored --test-threads=1 >"$log" 2>"$err"
rc=$?
set -e
cat "$log"
[ "$rc" -eq 0 ] || { tail -60 "$err" >&2; echo "fence-worktree-start-run: FAIL: exit $rc" >&2; exit "$rc"; }
for t in "${tests[@]}"; do
    grep -Eq "^test $t \.\.\. ok$" "$log" || { echo "fence-worktree-start-run: FAIL: $t didn't pass" >&2; exit 1; }
done
grep -Eq "^test result: ok\. $want passed; 0 failed; 0 ignored" "$log" || {
    echo "fence-worktree-start-run: FAIL: expected $want passed: $(grep '^test result' "$log" || echo 'no test result line')" >&2
    exit 1
}
echo "fence-worktree-start-run: $want of $want passed"
