#!/usr/bin/env bash
# Offline self-test for scripts/ci/ignored-tests-gate.py and
# scripts/ci/ignored-tests.tsv. Zero cargo, zero network, zero git calls.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$ROOT/scripts/ci/ignored-tests-gate.py"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1

echo "real repository (without git):"
mkdir -p "$tmp/nogit"
printf '#!/bin/sh\necho "fatal: detected dubious ownership in repository" >&2\nexit 128\n' > "$tmp/nogit/git"
chmod +x "$tmp/nogit/git"
rc=0
out="$(cd / && PATH="$tmp/nogit:$PATH" python3 -B "$GATE" check-offline --root "$ROOT" --today 2026-12-20 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"ignored-tests-gate: OK"* ]]; then
    pass "real repo passes check-offline without git ($out)"
else
    fail "real repo check-offline" "rc=$rc $out"
fi

bash -n "$ROOT/scripts/ci/check-compiled-ignored.sh" \
    && pass "scripts/ci/check-compiled-ignored.sh parses cleanly" \
    || fail "check-compiled-ignored.sh syntax" "bash -n failed"

# Helper: build a clean multi-crate scratch repo fixture with every kind.
make_clean_fixture() {
    local d="$tmp/fx-$1"
    rm -rf "$d"
    mkdir -p "$d/crates/k2-core/src" \
             "$d/crates/k2-sql/src" \
             "$d/crates/k2-daemon/src" \
             "$d/crates/k2-daemon/tests" \
             "$d/crates/alpha/src" \
             "$d/scripts/ci" \
             "$d/scripts/test"

    cat > "$d/Cargo.toml" <<'TOML'
[workspace]
resolver = "2"
members = [
    "crates/k2-core",
    "crates/k2-sql",
    "crates/k2-daemon",
    "crates/alpha",
]
TOML

    cat > "$d/crates/k2-core/Cargo.toml" <<'TOML'
[package]
name = "k2-core"
version = "0.1.0"
edition = "2021"
[features]
opt-live = []
TOML
    cat > "$d/crates/k2-core/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "scripted linux test"]
    fn scripted_linux_case() {}

    #[test]
    #[ignore = "child process helper"]
    fn helper_child() {}

    #[test]
    fn parent_spawns_helper() {
        let _ = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::helper_child", "--ignored"])
            .status();
    }

    #[test]
    #[ignore = "manual benchmark"]
    fn perf_bench() {}

    #[test]
    #[ignore = "fixture generator"]
    fn dump_tool() {}

    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "physical camera"]
    fn mac_camera_manual() {}

    #[test]
    #[cfg(feature = "opt-live")]
    #[ignore = "optional feature test"]
    fn feature_gated_case() {}

    #[test]
    #[cfg_attr(not(target_os = "linux"), ignore = "linux only check")]
    fn linux_only_cfg_attr() {}
}
RS

    cat > "$d/crates/k2-sql/Cargo.toml" <<'TOML'
[package]
name = "k2-sql"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/k2-sql/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "real pg legacy gap"]
    fn sql_legacy_gap() {}
}
RS

    cat > "$d/crates/k2-daemon/Cargo.toml" <<'TOML'
[package]
name = "k2-daemon"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/k2-daemon/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "known broken test"]
    fn tracked_known_bug() {}
}
RS
    cat > "$d/crates/k2-daemon/tests/kernel_it.rs" <<'RS'
#[test]
#[ignore = "kernel integration suite"]
fn kernel_it_case() {}
RS

    cat > "$d/crates/alpha/Cargo.toml" <<'TOML'
[package]
name = "alpha"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/alpha/src/lib.rs" <<'RS'
pub fn ok() {}
RS

    cat > "$d/scripts/test/run-scripted.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo test -p k2-core --lib tests::scripted_linux_case -- --ignored
SH
    cat > "$d/scripts/test/run-kernel-it.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo test -p k2-daemon --test kernel_it -- --ignored
SH
    chmod +x "$d/scripts/test/run-scripted.sh" "$d/scripts/test/run-kernel-it.sh"

    cat > "$d/scripts/ci/ignored-tests.tsv" <<'TSV'
crate	target	test_path	cfg	kind	runner	owner	last_run	why
k2-core	lib	tests::dump_tool	any	tool	-	-	-	fixture generator helper
k2-core	lib	tests::feature_gated_case	feature:opt-live	manual-hw	-	k2-core	2026-12-10	optional feature live check
k2-core	lib	tests::helper_child	any	child-helper	parent_spawns_helper	-	-	child process for parent_spawns_helper
k2-core	lib	tests::linux_only_cfg_attr	not-linux	cfg-attr	-	-	-	runs on linux and skipped off linux
k2-core	lib	tests::mac_camera_manual	macos	manual-hw	-	k2-core	2026-12-10	needs physical camera
k2-core	lib	tests::perf_bench	any	bench	-	k2-core	2026-12-10	manual benchmark
k2-core	lib	tests::scripted_linux_case	linux	script	scripts/test/run-scripted.sh	-	-	run by run-scripted.sh
k2-daemon	lib	tests::tracked_known_bug	any	known-issue	-	k2-daemon	2026-12-10	tracked known bug
k2-daemon	test:kernel_it	kernel_it_case	linux	script	scripts/test/run-kernel-it.sh	-	-	run by run-kernel-it.sh
k2-sql	lib	tests::sql_legacy_gap	any	unscripted-legacy	-	k2-sql	2026-12-10	legacy gap to close
TSV
    echo "$d"
}

echo "1. clean fixture passes check-offline:"
fx="$(make_clean_fixture clean)"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"ignored-tests-gate: OK"* ]] && [[ "$out" != *"WARN: stale"* ]]; then
    pass "clean fixture passes check-offline with 0 warnings"
else
    fail "clean fixture" "rc=$rc $out"
fi

echo "2. unlisted #[ignore] in source fails loudly:"
fx="$(make_clean_fixture unlisted)"
cat >> "$fx/crates/alpha/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn sneaky_unlisted_test() {}
}
RS
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted ignored test in source: alpha lib tests::sneaky_unlisted_test"* ]]; then
    pass "unlisted #[ignore] fails loudly naming crate, target, and test"
else
    fail "unlisted test" "rc=$rc $out"
fi

echo "3. stale row in TSV fails loudly:"
fx="$(make_clean_fixture stale)"
python3 - "$fx/crates/k2-core/src/lib.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read().replace('#[ignore = "fixture generator"]\n', '')
open(p, "w").write(s)
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale manifest entry"* ]] && [[ "$out" == *"tests::dump_tool"* ]]; then
    pass "stale TSV row fails loudly when #[ignore] is removed from source"
else
    fail "stale row" "rc=$rc $out"
fi

echo "4. kind=script verification (missing script, wrong test, --skip only):"
fx="$(make_clean_fixture bad-script-missing)"
rm -f "$fx/scripts/test/run-scripted.sh"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"runner script does not exist: scripts/test/run-scripted.sh"* ]]; then
    pass "kind=script with missing script fails loudly"
else
    fail "missing script" "rc=$rc $out"
fi

fx="$(make_clean_fixture bad-script-unrelated)"
cat > "$fx/scripts/test/run-scripted.sh" <<'SH'
#!/usr/bin/env bash
# tests::scripted_linux_case (comment only!)
cargo test -p k2-core --lib tests::some_other_case -- --ignored
SH
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not appear to invoke tests::scripted_linux_case"* ]]; then
    pass "kind=script whose script does not invoke the test fails loudly"
else
    fail "unrelated script" "rc=$rc $out"
fi

fx="$(make_clean_fixture bad-script-skip)"
cat > "$fx/scripts/test/run-kernel-it.sh" <<'SH'
#!/usr/bin/env bash
cargo test -p k2-daemon --test kernel_it -- --ignored --skip kernel_it_case
SH
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"explicitly skips kernel_it_case"* ]]; then
    pass "kind=script that skips the test with --skip fails loudly"
else
    fail "skipped test in script" "rc=$rc $out"
fi

echo "5. kind=child-helper verification (missing parent, non-spawning parent, ignored parent):"
fx="$(make_clean_fixture bad-child-missing)"
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
txt = open(p).read()
open(p, "w").write(txt.replace("parent_spawns_helper", "no_such_parent"))
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"child-helper parent 'no_such_parent' not found"* ]]; then
    pass "kind=child-helper with missing parent fails loudly"
else
    fail "missing child parent" "rc=$rc $out"
fi

fx="$(make_clean_fixture bad-child-ignored-parent)"
python3 - "$fx/crates/k2-core/src/lib.rs" "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
rs_p, tsv_p = sys.argv[1], sys.argv[2]
rs = open(rs_p).read().replace(
    "    #[test]\n    fn parent_spawns_helper()",
    "    #[test]\n    #[ignore = \"unscripted parent\"]\n    fn parent_spawns_helper()",
)
open(rs_p, "w").write(rs)
rows = open(tsv_p).read().splitlines()
header, body = rows[0], rows[1:]
body.append("k2-core\tlib\ttests::parent_spawns_helper\tany\tunscripted-legacy\t-\tk2-core\t2026-12-10\tignored parent")
body.sort(key=lambda r: tuple(r.split("\t")[:3]))
open(tsv_p, "w").write("\n".join([header] + body) + "\n")
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 2 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"child-helper parent 'parent_spawns_helper' is itself #[ignore]"* ]]; then
    pass "kind=child-helper whose parent is #[ignore] (unscripted-legacy) fails loudly"
else
    fail "ignored child parent" "rc=$rc $out"
fi

fx="$(make_clean_fixture bad-child-nospawn)"
python3 - "$fx/crates/k2-core/src/lib.rs" <<'PY'
import sys
p = sys.argv[1]
old = '''    #[test]
    fn parent_spawns_helper() {
        let _ = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::helper_child", "--ignored"])
            .status();
    }'''
new = '''    #[test]
    fn parent_spawns_helper() {
        // tests::helper_child --ignored current_exe (comment only!)
        assert_eq!(1 + 1, 2);
    }'''
s = open(p).read()
assert old in s
open(p, "w").write(s.replace(old, new))
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not spawn 'helper_child' by string name"* ]]; then
    pass "kind=child-helper whose parent does not spawn the child (comment-only) fails loudly"
else
    fail "non-spawning child parent" "rc=$rc $out"
fi

echo "6. manual-hw / known-issue / bench missing owner or invalid last_run fails loudly:"
fx="$(make_clean_fixture bad-owner)"
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("manual-hw\t-\tk2-core\t2026-12-10\tneeds physical camera", "manual-hw\t-\t-\t2026-12-10\tneeds physical camera")
s = s.replace("known-issue\t-\tk2-daemon\t2026-12-10", "known-issue\t-\tk2-daemon\tnot-a-date")
s = s.replace("bench\t-\tk2-core\t2026-12-10", "bench\t-\t-\t2026-02-30")
open(p, "w").write(s)
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"kind=manual-hw requires a neutral owner name"* ]] \
    && [[ "$out" == *"kind=known-issue requires YYYY-MM-DD last_run"* ]] \
    && [[ "$out" == *"kind=bench has invalid calendar date"* ]]; then
    pass "missing owner and invalid last_run fail loudly across manual-hw, known-issue, and bench"
else
    fail "bad owner/last_run" "rc=$rc $out"
fi

echo "7. 60-day freshness check warns when >60d and stays quiet when <=60d:"
fx="$(make_clean_fixture freshness)"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2027-02-08 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" != *"WARN: stale"* ]]; then
    pass "last_run exactly 60 days old produces no warning (2026-12-10 -> 2027-02-08)"
else
    fail "freshness at 60d" "rc=$rc $out"
fi
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2027-02-09 --unscripted-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] \
    && [[ "$out" == *"WARN: stale (>60d): k2-core lib tests::mac_camera_manual (kind=manual-hw, owner=k2-core, last_run=2026-12-10, age=61d)"* ]] \
    && [[ "$out" == *"WARN: stale (>60d): k2-core lib tests::perf_bench (kind=bench, owner=k2-core, last_run=2026-12-10, age=61d)"* ]] \
    && [[ "$out" == *"WARN: stale (>60d): k2-daemon lib tests::tracked_known_bug (kind=known-issue, owner=k2-daemon, last_run=2026-12-10, age=61d)"* ]]; then
    pass "last_run 61 days old prints WARN naming test, kind, owner, last_run, and age"
else
    fail "freshness at 61d" "rc=$rc $out"
fi

echo "8. unscripted-legacy above ceiling fails loudly:"
fx="$(make_clean_fixture ceiling)"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unscripted-legacy count is 1, above ceiling 0"* ]]; then
    pass "unscripted-legacy row above ceiling fails loudly"
else
    fail "ceiling check" "rc=$rc $out"
fi

echo "9. check-compiled with synthetic nextest JSON:"
fx="$(make_clean_fixture compiled)"
# Linux default features: active rows in k2-core/k2-daemon/k2-sql/alpha:
#   k2-core lib: dump_tool, helper_child, perf_bench, scripted_linux_case
#   (skips: mac_camera_manual [macos], feature_gated_case [feature:opt-live], linux_only_cfg_attr [not-linux])
#   k2-daemon lib: tracked_known_bug
#   k2-daemon test:kernel_it: kernel_it_case
#   k2-sql lib: sql_legacy_gap
cat > "$fx/nextest-linux.json" <<'JSON'
{
  "rust-suites": {
    "k2-core": {
      "package-name": "k2-core",
      "binary-name": "k2-core",
      "kind": "lib",
      "testcases": {
        "tests::dump_tool": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::helper_child": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::perf_bench": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::scripted_linux_case": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::parent_spawns_helper": {"ignored": false, "filter-match": {"status": "mismatch", "reason": "ignored"}}
      }
    },
    "k2-daemon": {
      "package-name": "k2-daemon",
      "binary-name": "k2-daemon",
      "kind": "lib",
      "testcases": {
        "tests::tracked_known_bug": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-daemon::kernel_it": {
      "package-name": "k2-daemon",
      "binary-name": "kernel_it",
      "kind": "test",
      "testcases": {
        "kernel_it_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-sql": {
      "package-name": "k2-sql",
      "binary-name": "k2-sql",
      "kind": "lib",
      "testcases": {
        "tests::sql_legacy_gap": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "alpha": {
      "package-name": "alpha",
      "binary-name": "alpha",
      "kind": "lib",
      "testcases": {}
    }
  }
}
JSON
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/nextest-linux.json" --os linux --packages k2-core,k2-daemon,k2-sql,alpha 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"check-compiled: OK (4 package(s), 7 compiled ignored test(s) match manifest on linux)"* ]]; then
    pass "check-compiled passes on exact Linux match and skips macos/feature/not-linux rows"
else
    fail "check-compiled exact linux" "rc=$rc $out"
fi

# Unlisted compiled ignored test fails loudly
python3 - "$fx/nextest-linux.json" "$fx/nextest-unlisted.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["rust-suites"]["alpha"]["testcases"]["tests::mystery_ignored"] = {"ignored": True, "filter-match": {"status": "matches"}}
json.dump(d, open(sys.argv[2], "w"))
PY
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/nextest-unlisted.json" --os linux --packages k2-core,k2-daemon,k2-sql,alpha 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted compiled ignored test(s)"* ]] && [[ "$out" == *"tests::mystery_ignored"* ]]; then
    pass "check-compiled fails loudly on unlisted compiled ignored test"
else
    fail "check-compiled unlisted" "rc=$rc $out"
fi

# Stale manifest entry (compiled output lacks an active manifest row) fails loudly
python3 - "$fx/nextest-linux.json" "$fx/nextest-stale.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
del d["rust-suites"]["k2-core"]["testcases"]["tests::dump_tool"]
json.dump(d, open(sys.argv[2], "w"))
PY
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/nextest-stale.json" --os linux --packages k2-core,k2-daemon,k2-sql,alpha 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale manifest row(s)"* ]] && [[ "$out" == *"tests::dump_tool"* ]]; then
    pass "check-compiled fails loudly on stale manifest entry"
else
    fail "check-compiled stale" "rc=$rc $out"
fi

# Feature activation: passing --features k2-core/opt-live activates feature_gated_case
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/nextest-linux.json" --os linux --features k2-core/opt-live --packages k2-core,k2-daemon,k2-sql,alpha 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale manifest row(s)"* ]] && [[ "$out" == *"tests::feature_gated_case"* ]]; then
    pass "check-compiled activates feature-gated rows when --features is passed"
else
    fail "check-compiled feature activation" "rc=$rc $out"
fi

echo "10. check-gate-logs (scripts/test-gate-linux.sh integration):"
mkdir -p "$fx/logs"
cat > "$fx/logs/k2-core.log" <<'LOG'
running 5 tests
test tests::dump_tool ... ignored, fixture generator
test tests::helper_child ... ignored, child process helper
test tests::parent_spawns_helper ... ok
test tests::perf_bench ... ignored, manual benchmark
test tests::scripted_linux_case ... ignored, scripted linux test
LOG
cat > "$fx/logs/k2-sql.log" <<'LOG'
running 1 test
test tests::sql_legacy_gap ... ignored, real pg legacy gap
LOG
cat > "$fx/logs/k2-daemon.log" <<'LOG'
running 1 test
test tests::tracked_known_bug ... ignored, known broken test
LOG
cat > "$fx/logs/k2-daemon-integration-ignored.log" <<'LOG'
k2-daemon::kernel_it kernel_it_case
LOG

rc=0; out="$(python3 -B "$GATE" check-gate-logs --root "$fx" --logs "$fx/logs" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"check-gate-logs: OK (7 ignored tests match manifest)"* ]]; then
    pass "check-gate-logs passes on exact match across all 4 gate logs"
else
    fail "check-gate-logs exact" "rc=$rc $out"
fi

# Missing k2-sql.log must fail loudly!
mv "$fx/logs/k2-sql.log" "$fx/logs/k2-sql.log.bak"
rc=0; out="$(python3 -B "$GATE" check-gate-logs --root "$fx" --logs "$fx/logs" 2>&1)" || rc=$?
mv "$fx/logs/k2-sql.log.bak" "$fx/logs/k2-sql.log"
if [ "$rc" -eq 1 ] && [[ "$out" == *"missing required log(s)"* ]] && [[ "$out" == *"k2-sql.log"* ]]; then
    pass "check-gate-logs catches missing k2-sql.log loudly"
else
    fail "check-gate-logs missing k2-sql.log" "rc=$rc $out"
fi

# Unlisted ignored test in gate log fails loudly
printf 'test tests::surprise_new_ignored ... ignored\n' >> "$fx/logs/k2-daemon.log"
rc=0; out="$(python3 -B "$GATE" check-gate-logs --root "$fx" --logs "$fx/logs" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"ignored but NOT in manifest"* ]] && [[ "$out" == *"tests::surprise_new_ignored"* ]]; then
    pass "check-gate-logs fails loudly on unlisted ignored test in log"
else
    fail "check-gate-logs unlisted" "rc=$rc $out"
fi

# Stale entry (removed from log) fails loudly
cat > "$fx/logs/k2-daemon.log" <<'LOG'
running 0 tests
LOG
rc=0; out="$(python3 -B "$GATE" check-gate-logs --root "$fx" --logs "$fx/logs" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"in manifest but NOT ignored (stale)"* ]] && [[ "$out" == *"tests::tracked_known_bug"* ]]; then
    pass "check-gate-logs fails loudly on stale manifest row absent from log"
else
    fail "check-gate-logs stale" "rc=$rc $out"
fi

echo "11. real-Postgres drills-script gate rule:"
# Helper: add a real-Postgres test to k2-sql in a fixture and append a manifest row.
add_real_pg_case() {
    local fx_dir="$1" fn_name="$2" body="$3" kind="$4" runner="$5" owner="$6" last_run="$7"
    cat >> "$fx_dir/crates/k2-sql/src/lib.rs" <<RS

#[cfg(test)]
mod pg_extra {
    #[test]
    #[ignore = "real postgres drill"]
    fn ${fn_name}() {
        ${body}
    }
}
RS
    python3 - "$fx_dir/scripts/ci/ignored-tests.tsv" "$fn_name" "$kind" "$runner" "$owner" "$last_run" <<'PY'
import sys
tsv_p, fn_name, kind, runner, owner, last_run = sys.argv[1:7]
lines = open(tsv_p).read().splitlines()
header, body = lines[0], lines[1:]
body.append(f"k2-sql\tlib\tpg_extra::{fn_name}\tany\t{kind}\t{runner}\t{owner}\t{last_run}\treal postgres test")
body.sort(key=lambda r: tuple(r.split("\t")[:3]))
open(tsv_p, "w").write("\n".join([header] + body) + "\n")
PY
}

# 11a. Positive: real_pg_* test wired into a real drills script passes.
fx="$(make_clean_fixture realpg-script-ok)"
cat > "$fx/scripts/test/pg-drills.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
REALPG_NEW=1 cargo test -p k2-sql --lib pg_extra::real_pg_wired_drill -- --ignored
SH
chmod +x "$fx/scripts/test/pg-drills.sh"
add_real_pg_case "$fx" "real_pg_wired_drill" 'let _ = std::env::var("REALPG_NEW");' "script" "scripts/test/pg-drills.sh" "-" "-"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"ignored-tests-gate: OK"* ]] && [[ "$out" == *"unscripted-real-pg 0/0"* ]]; then
    pass "real_pg_* test wired into a checked-in drills script passes check-offline"
else
    fail "real_pg wired script" "rc=$rc $out"
fi

# 11b. Positive: real_pg_*_measured benchmark labeled bench passes.
fx="$(make_clean_fixture realpg-bench-measured-ok)"
add_real_pg_case "$fx" "real_pg_dump_measured" 'let _ = std::env::var("REALPG_DUMP_GB");' "bench" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"ignored-tests-gate: OK"* ]]; then
    pass "real_pg_*_measured benchmark passes check-offline as kind=bench"
else
    fail "real_pg measured bench" "rc=$rc $out"
fi

# 11c. Negative: new real_pg_* labeled unscripted-legacy fails even when general unscripted ceiling has headroom.
fx="$(make_clean_fixture realpg-unscripted-fail)"
add_real_pg_case "$fx" "real_pg_orphan_drill" 'let _ = std::env::var("REALPG_ORPHAN");' "unscripted-legacy" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 10 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unscripted real-Postgres drill count is 1, above ceiling 0"* ]] && [[ "$out" == *"real_pg_orphan_drill"* ]]; then
    pass "new unscripted real_pg_* test fails loudly above unscripted-real-pg ceiling"
else
    fail "real_pg unscripted ceiling" "rc=$rc $out"
fi

# 11d. Negative: real_pg_* labeled known-issue fails loudly.
fx="$(make_clean_fixture realpg-known-issue-fail)"
add_real_pg_case "$fx" "real_pg_broken_drill" 'let _ = std::env::var("REALPG_X");' "known-issue" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"real-Postgres test k2-sql pg_extra::real_pg_broken_drill must belong to a checked-in drills script (kind=script), not kind='known-issue'"* ]]; then
    pass "real_pg_* test labeled known-issue fails loudly"
else
    fail "real_pg known-issue" "rc=$rc $out"
fi

# 11e. Negative: real_pg_* labeled manual-hw fails loudly.
fx="$(make_clean_fixture realpg-manual-hw-fail)"
add_real_pg_case "$fx" "real_pg_manual_drill" 'let _ = std::env::var("REALPG_X");' "manual-hw" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"must belong to a checked-in drills script (kind=script), not kind='manual-hw'"* ]]; then
    pass "real_pg_* test labeled manual-hw fails loudly"
else
    fail "real_pg manual-hw" "rc=$rc $out"
fi

# 11f. Negative: non-measurement real_pg_* labeled bench fails loudly.
fx="$(make_clean_fixture realpg-bench-dodge-fail)"
add_real_pg_case "$fx" "real_pg_ordinary_drill" 'let _ = std::env::var("REALPG_X");' "bench" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"must belong to a checked-in drills script (kind=script), not kind='bench'"* ]]; then
    pass "non-measurement real_pg_* test labeled bench fails loudly"
else
    fail "real_pg bench dodge" "rc=$rc $out"
fi

# 11g. Negative: env-var-detected real-PG test (without real_pg in name) fails loudly when not kind=script.
fx="$(make_clean_fixture realpg-env-only-fail)"
add_real_pg_case "$fx" "custom_pg_check" 'let _ = std::env::var("REALPG_CUSTOM");' "manual-hw" "-" "k2-sql" "2026-12-20"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"real-Postgres test k2-sql pg_extra::custom_pg_check must belong to a checked-in drills script (kind=script), not kind='manual-hw'"* ]]; then
    pass "real-Postgres test detected via REALPG_* env guard fails loudly when not kind=script"
else
    fail "real_pg env-only detection" "rc=$rc $out"
fi

# 11h. Negative: real_pg_* with kind=script pointing to an echo-only script fails loudly.
fx="$(make_clean_fixture realpg-echo-script-fail)"
cat > "$fx/scripts/test/pg-fake.sh" <<'SH'
#!/usr/bin/env bash
# cargo test -p k2-sql --lib pg_extra::real_pg_fake_runner -- --ignored
echo "cargo test -p k2-sql --lib pg_extra::real_pg_fake_runner -- --ignored"
SH
chmod +x "$fx/scripts/test/pg-fake.sh"
add_real_pg_case "$fx" "real_pg_fake_runner" 'let _ = std::env::var("REALPG_FAKE");' "script" "scripts/test/pg-fake.sh" "-" "-"
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not invoke cargo or a test runner"* ]]; then
    pass "real_pg_* script that only comments/echoes cargo fails loudly"
else
    fail "real_pg echo-only script" "rc=$rc $out"
fi

echo "12. check-compiled workspace feature unification (k2-rest/testkit via k2-daemon dev-dependency):"
fx="$(make_clean_fixture feat-unify)"
mkdir -p "$fx/crates/k2-rest/src"
cat > "$fx/Cargo.toml" <<'TOML'
[workspace]
resolver = "2"
members = [
    "crates/k2-core",
    "crates/k2-sql",
    "crates/k2-daemon",
    "crates/k2-rest",
    "crates/alpha",
]
TOML
cat > "$fx/crates/k2-rest/Cargo.toml" <<'TOML'
[package]
name = "k2-rest"
version = "0.1.0"
edition = "2021"
[features]
testkit = []
TOML
cat > "$fx/crates/k2-rest/src/lib.rs" <<'RS'
#[cfg(all(test, feature = "testkit"))]
mod tests {
    #[test]
    #[ignore = "real postgres rest query"]
    fn real_pg_rest_query() {}
}
RS
cat >> "$fx/crates/k2-daemon/Cargo.toml" <<'TOML'

[dev-dependencies]
k2-rest = { path = "../k2-rest", features = ["testkit"] }
TOML
cat > "$fx/scripts/test/run-rest-drills.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
REALPG_COMPAT=1 cargo test -p k2-rest --features testkit real_pg_rest_query -- --ignored
SH
chmod +x "$fx/scripts/test/run-rest-drills.sh"
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
tsv_p = sys.argv[1]
lines = open(tsv_p).read().splitlines()
header, body = lines[0], lines[1:]
body.append("k2-rest\tlib\ttests::real_pg_rest_query\tfeature:testkit\tscript\tscripts/test/run-rest-drills.sh\t-\t-\treal postgres rest query")
body.sort(key=lambda r: tuple(r.split("\t")[:3]))
open(tsv_p, "w").write("\n".join([header] + body) + "\n")
PY

cat > "$fx/rest-default.json" <<'JSON'
{
  "rust-suites": {
    "k2-rest": {
      "package-name": "k2-rest",
      "binary-name": "k2-rest",
      "kind": "lib",
      "testcases": {}
    }
  }
}
JSON
cat > "$fx/rest-testkit.json" <<'JSON'
{
  "rust-suites": {
    "k2-rest": {
      "package-name": "k2-rest",
      "binary-name": "k2-rest",
      "kind": "lib",
      "testcases": {
        "tests::real_pg_rest_query": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    }
  }
}
JSON

# 12a. Single-crate k2-rest without testkit expects 0 ignored tests.
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/rest-default.json" --os linux --crates k2-rest 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"0 compiled ignored test(s) match manifest"* ]]; then
    pass "check-compiled --crates k2-rest (default features) expects 0 ignored tests"
else
    fail "k2-rest default" "rc=$rc $out"
fi

# 12b. Single-crate k2-rest without --features rejects unexpected testkit test.
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/rest-testkit.json" --os linux --crates k2-rest 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted compiled ignored test(s)"* ]] && [[ "$out" == *"tests::real_pg_rest_query"* ]]; then
    pass "check-compiled --crates k2-rest without --features rejects testkit test"
else
    fail "k2-rest default rejects testkit" "rc=$rc $out"
fi

# 12c. Single-crate k2-rest with --features testkit expects the testkit test.
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/rest-testkit.json" --os linux --crates k2-rest --features testkit 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"1 compiled ignored test(s) match manifest"* ]]; then
    pass "check-compiled --crates k2-rest --features testkit matches testkit test"
else
    fail "k2-rest --features testkit" "rc=$rc $out"
fi

# 12d. Single-crate k2-rest with --crate-features k2-rest:testkit expects the testkit test.
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/rest-testkit.json" --os linux --crates k2-rest --crate-features k2-rest:testkit 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"1 compiled ignored test(s) match manifest"* ]]; then
    pass "check-compiled --crates k2-rest --crate-features k2-rest:testkit matches testkit test"
else
    fail "k2-rest --crate-features" "rc=$rc $out"
fi

# 12e. Workspace mode automatically unifies k2-daemon dev-dependency -> k2-rest/testkit.
cat > "$fx/ws-linux.json" <<'JSON'
{
  "rust-suites": {
    "k2-core": {
      "package-name": "k2-core",
      "binary-name": "k2-core",
      "kind": "lib",
      "testcases": {
        "tests::dump_tool": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::helper_child": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::perf_bench": {"ignored": true, "filter-match": {"status": "matches"}},
        "tests::scripted_linux_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-daemon": {
      "package-name": "k2-daemon",
      "binary-name": "k2-daemon",
      "kind": "lib",
      "testcases": {
        "tests::tracked_known_bug": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-daemon::kernel_it": {
      "package-name": "k2-daemon",
      "binary-name": "kernel_it",
      "kind": "test",
      "testcases": {
        "kernel_it_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-rest": {
      "package-name": "k2-rest",
      "binary-name": "k2-rest",
      "kind": "lib",
      "testcases": {
        "tests::real_pg_rest_query": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-sql": {
      "package-name": "k2-sql",
      "binary-name": "k2-sql",
      "kind": "lib",
      "testcases": {
        "tests::sql_legacy_gap": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "alpha": {
      "package-name": "alpha",
      "binary-name": "alpha",
      "kind": "lib",
      "testcases": {}
    }
  }
}
JSON
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/ws-linux.json" --os linux --workspace 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"5 package(s), 8 compiled ignored test(s) match manifest on linux"* ]]; then
    pass "check-compiled --workspace unifies k2-daemon dev-dep -> k2-rest/testkit automatically"
else
    fail "workspace unification ok" "rc=$rc $out"
fi

# 12f. Workspace mode fails loudly if unified k2-rest/testkit test is missing from JSON.
python3 - "$fx/ws-linux.json" "$fx/ws-missing-rest.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
d["rust-suites"]["k2-rest"]["testcases"] = {}
json.dump(d, open(sys.argv[2], "w"))
PY
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/ws-missing-rest.json" --os linux --workspace 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale manifest row(s)"* ]] && [[ "$out" == *"tests::real_pg_rest_query"* ]]; then
    pass "check-compiled --workspace fails loudly when unified k2-rest/testkit test is absent"
else
    fail "workspace unification missing" "rc=$rc $out"
fi

# 12g. Multi-crate --crates k2-daemon,k2-rest unifies dev-dep features across selected crates.
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/ws-linux.json" --os linux --crates k2-daemon,k2-rest 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"2 package(s), 3 compiled ignored test(s) match manifest on linux"* ]]; then
    pass "check-compiled --crates k2-daemon,k2-rest unifies k2-rest/testkit across selected crates"
else
    fail "multi-crate unification" "rc=$rc $out"
fi

echo "13. script_runs_test hardening (cross-crate -p, :: boundary, quoted prose, echo):"
fx="$(make_clean_fixture script-harden)"

# 13a. Script referencing tests::real_pg::something must not satisfy real_pg_bypass_proof.
cat > "$fx/scripts/test/only-dotted.sh" <<'SH'
#!/usr/bin/env bash
cargo test -p k2-sql --lib tests::real_pg::something -- --ignored
SH
cat > "$fx/crates/k2-sql/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "real pg legacy gap"]
    fn sql_legacy_gap() {}

    #[test]
    #[ignore = "uninvoked real pg test"]
    fn real_pg_bypass_proof() {}
}
RS
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
row = "k2-sql\tlib\ttests::real_pg_bypass_proof\tany\tscript\tscripts/test/only-dotted.sh\t-\t-\treal pg test"
hdr = [l for l in lines if l.startswith("#") or l.startswith("crate\t")]
body = sorted([l for l in lines if l and not l.startswith("#") and not l.startswith("crate\t")] + [row])
open(p, "w").write("\n".join(hdr + body) + "\n")
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not appear to invoke tests::real_pg_bypass_proof"* ]]; then
    pass "script mentioning tests::real_pg::something does not satisfy real_pg_bypass_proof"
else
    fail "script :: boundary" "rc=$rc $out"
fi

# 13b. Script with -p other-crate ... real_pg must not leak onto k2-sql.
fx="$(make_clean_fixture script-cross)"
cat > "$fx/scripts/test/cross-crate.sh" <<'SH'
#!/usr/bin/env bash
cargo test -p k2-sql --lib other_only -- --ignored
cargo test -p k2-core --lib real_pg -- --ignored
SH
cat > "$fx/crates/k2-sql/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "real pg legacy gap"]
    fn sql_legacy_gap() {}

    #[test]
    #[ignore = "uninvoked real pg test"]
    fn real_pg_never_invoked_anywhere() {}
}
RS
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
row = "k2-sql\tlib\ttests::real_pg_never_invoked_anywhere\tany\tscript\tscripts/test/cross-crate.sh\t-\t-\treal pg test"
hdr = [l for l in lines if l.startswith("#") or l.startswith("crate\t")]
body = sorted([l for l in lines if l and not l.startswith("#") and not l.startswith("crate\t")] + [row])
open(p, "w").write("\n".join(hdr + body) + "\n")
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not appear to invoke tests::real_pg_never_invoked_anywhere"* ]]; then
    pass "script with -p k2-core ... real_pg does not satisfy k2-sql real_pg_never_invoked_anywhere"
else
    fail "cross-crate -p leak" "rc=$rc $out"
fi

# 13c. Script whose drill "..." prose contains "database" must not satisfy check_database_something.
fx="$(make_clean_fixture script-prose)"
cat > "$fx/scripts/test/prose-only.sh" <<'SH'
#!/usr/bin/env bash
drill "holds the database open for checks" -- cargo test -p k2-core --lib other_case -- --ignored
SH
cat >> "$fx/crates/k2-core/src/lib.rs" <<'RS'
#[test]
#[ignore = "uninvoked database test"]
fn check_database_something() {}
RS
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
row = "k2-core\tlib\tcheck_database_something\tany\tscript\tscripts/test/prose-only.sh\t-\t-\tdatabase check"
hdr = [l for l in lines if l.startswith("#") or l.startswith("crate\t")]
body = sorted([l for l in lines if l and not l.startswith("#") and not l.startswith("crate\t")] + [row])
open(p, "w").write("\n".join(hdr + body) + "\n")
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"does not appear to invoke check_database_something"* ]]; then
    pass "quoted drill prose containing database does not satisfy check_database_something"
else
    fail "quoted prose bypass" "rc=$rc $out"
fi

# 13d. Echo-only lines are ignored even for non-real-PG kind=script rows.
fx="$(make_clean_fixture script-echo)"
cat > "$fx/scripts/test/run-scripted.sh" <<'SH'
#!/usr/bin/env bash
echo "cargo test -p k2-core --lib scripted_linux_case -- --ignored"
SH
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"scripted_linux_case"* ]]; then
    pass "echo-only script fails loudly for non-real-PG kind=script rows"
else
    fail "echo-only non-real-PG script" "rc=$rc $out"
fi

echo "14. check-compiled rejects unknown crates and empty scope loudly:"
fx="$(make_clean_fixture compiled-scope)"
cat > "$fx/empty-suites.json" <<'JSON'
{"rust-suites": {}}
JSON
cat > "$fx/core-empty.log" <<'LOG'
LOG

rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/empty-suites.json" --os linux --packages k2-typo 2>&1)" || rc=$?
if [ "$rc" -eq 2 ] && [[ "$out" == *"unknown or non-shipped package(s) in --packages: k2-typo"* ]]; then
    pass "check-compiled --packages k2-typo fails loudly with exit 2"
else
    fail "unknown --packages" "rc=$rc $out"
fi

rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/empty-suites.json" --os linux --workspace --exclude-packages k2-typo 2>&1)" || rc=$?
if [ "$rc" -eq 2 ] && [[ "$out" == *"unknown or non-shipped package(s) in --exclude-packages: k2-typo"* ]]; then
    pass "check-compiled --exclude-packages k2-typo fails loudly with exit 2"
else
    fail "unknown --exclude-packages" "rc=$rc $out"
fi

rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --libtest-list "k2-typo:$fx/core-empty.log" --os linux 2>&1)" || rc=$?
if [ "$rc" -eq 2 ] && [[ "$out" == *"unknown or non-shipped package in --libtest-list: 'k2-typo'"* ]]; then
    pass "check-compiled --libtest-list k2-typo:... fails loudly with exit 2"
else
    fail "unknown --libtest-list" "rc=$rc $out"
fi

rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/empty-suites.json" --os linux 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"empty package scope"* ]]; then
    pass "check-compiled with empty rust-suites and no --packages/--workspace fails loudly"
else
    fail "empty rust-suites" "rc=$rc $out"
fi

echo "15. cfg_attr string scrubbing, per-target child-helper lookup, and default/optional feature unification:"
# 15a. #[cfg_attr(all(), doc = "... ignore ...")] is not treated as an ignored test.
fx="$(make_clean_fixture cfg-doc)"
cat >> "$fx/crates/k2-core/src/lib.rs" <<'RS'
#[test]
#[cfg_attr(all(), doc = "do not ignore this normal test")]
fn normal_test_with_doc_cfg_attr() {}
RS
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 1 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 0 ]; then
    pass "cfg_attr with ignore inside a doc string literal does not false-positive"
else
    fail "cfg_attr doc string" "rc=$rc $out"
fi

# 15b. child-helper parent lookup is scoped to (crate, target, fn_name), not just (crate, fn_name).
# test:a_it sorts before test:z_bench, so a target-blind map would overwrite
# a_it's unscripted-legacy parent with z_bench's bench parent of the same name.
fx="$(make_clean_fixture target-fn)"
mkdir -p "$fx/crates/k2-core/tests"
cat > "$fx/crates/k2-core/tests/a_it.rs" <<'RS'
#[test]
#[ignore = "unscripted parent in a_it"]
fn shared_parent_fn() {
    let _ = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "other_child", "--ignored"])
        .status();
}

#[test]
#[ignore = "child helper in a_it"]
fn other_child() {}
RS
cat > "$fx/crates/k2-core/tests/z_bench.rs" <<'RS'
#[test]
#[ignore = "benchmark with same fn name in another target"]
fn shared_parent_fn() {}
RS
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
extra = [
    "k2-core\ttest:a_it\tother_child\tany\tchild-helper\tshared_parent_fn\t-\t-\tchild in a_it",
    "k2-core\ttest:a_it\tshared_parent_fn\tany\tunscripted-legacy\t-\tk2-core\t2026-12-20\tunscripted parent in a_it",
    "k2-core\ttest:z_bench\tshared_parent_fn\tany\tbench\t-\tk2-core\t2026-12-20\tbench in z_bench",
]
hdr = [l for l in lines if l.startswith("#") or l.startswith("crate\t")]
body = sorted([l for l in lines if l and not l.startswith("#") and not l.startswith("crate\t")] + extra)
open(p, "w").write("\n".join(hdr + body) + "\n")
PY
rc=0; out="$(python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 --unscripted-ceiling 2 --unscripted-real-pg-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"other_child"* ]] && [[ "$out" == *"parent 'shared_parent_fn' is itself #[ignore]"* ]]; then
    pass "child-helper parent lookup scopes by (crate, target, fn_name) across targets"
else
    fail "per-target child-helper lookup" "rc=$rc $out"
fi

# 15c. default = ["crate/feat"] activates both implicit optional-dep feature and target crate feature.
fx="$(make_clean_fixture optfeat)"
mkdir -p "$fx/crates/k2-opt/src" "$fx/crates/k2-rest/src"
cat > "$fx/crates/k2-opt/Cargo.toml" <<'TOML'
[package]
name = "k2-opt"
version = "0.1.0"
edition = "2021"
[features]
default = ["k2-rest/testkit"]
[dependencies]
k2-rest = { path = "../k2-rest", optional = true }
TOML
cat > "$fx/crates/k2-opt/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[cfg(feature = "k2-rest")]
    #[ignore = "implicit optional dep feature test"]
    fn opt_dep_feature_case() {}
}
RS
cat > "$fx/crates/k2-rest/Cargo.toml" <<'TOML'
[package]
name = "k2-rest"
version = "0.1.0"
edition = "2021"
[features]
testkit = []
TOML
cat > "$fx/crates/k2-rest/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    #[cfg(feature = "testkit")]
    #[ignore = "rest testkit test"]
    fn rest_testkit_case() {}
}
RS
cat > "$fx/Cargo.toml" <<'TOML'
[workspace]
resolver = "2"
members = ["crates/k2-core", "crates/k2-sql", "crates/k2-daemon", "crates/alpha", "crates/k2-opt", "crates/k2-rest"]
TOML
python3 - "$fx/scripts/ci/ignored-tests.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
extra = [
    "k2-opt\tlib\ttests::opt_dep_feature_case\tfeature:k2-rest\ttool\t-\t-\t-\timplicit opt dep feature test",
    "k2-rest\tlib\ttests::rest_testkit_case\tfeature:testkit\ttool\t-\t-\t-\trest testkit test",
]
hdr = [l for l in lines if l.startswith("#") or l.startswith("crate\t")]
body = sorted([l for l in lines if l and not l.startswith("#") and not l.startswith("crate\t")] + extra)
open(p, "w").write("\n".join(hdr + body) + "\n")
PY
cat > "$fx/opt.json" <<'JSON'
{
  "rust-suites": {
    "k2-opt": {
      "package-name": "k2-opt",
      "binary-name": "k2-opt",
      "kind": "lib",
      "testcases": {
        "tests::opt_dep_feature_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    },
    "k2-rest": {
      "package-name": "k2-rest",
      "binary-name": "k2-rest",
      "kind": "lib",
      "testcases": {
        "tests::rest_testkit_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    }
  }
}
JSON
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/opt.json" --os linux --packages k2-opt,k2-rest 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"2 package(s), 2 compiled ignored test(s) match manifest on linux"* ]]; then
    pass "default crate/feat activates both implicit optional-dep feature and target crate feature"
else
    fail "default crate/feat unification" "rc=$rc $out"
fi

# 15d. default = ["dep:k2-rest"] activates optional dep's edge features without exposing feature:k2-rest.
cat > "$fx/crates/k2-opt/Cargo.toml" <<'TOML'
[package]
name = "k2-opt"
version = "0.1.0"
edition = "2021"
[features]
default = ["dep:k2-rest"]
[dependencies]
k2-rest = { path = "../k2-rest", optional = true, features = ["testkit"] }
TOML
cat > "$fx/crates/k2-rest/Cargo.toml" <<'TOML'
[package]
name = "k2-rest"
version = "0.1.0"
edition = "2021"
[features]
testkit = []
TOML
cat > "$fx/opt-dep.json" <<'JSON'
{
  "rust-suites": {
    "k2-opt": {
      "package-name": "k2-opt",
      "binary-name": "k2-opt",
      "kind": "lib",
      "testcases": {}
    },
    "k2-rest": {
      "package-name": "k2-rest",
      "binary-name": "k2-rest",
      "kind": "lib",
      "testcases": {
        "tests::rest_testkit_case": {"ignored": true, "filter-match": {"status": "matches"}}
      }
    }
  }
}
JSON
rc=0; out="$(python3 -B "$GATE" check-compiled --root "$fx" --nextest-json "$fx/opt-dep.json" --os linux --packages k2-opt,k2-rest 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"2 package(s), 1 compiled ignored test(s) match manifest on linux"* ]]; then
    pass "default dep:<crate> activates optional dep edge features without creating implicit feature"
else
    fail "default dep: unification" "rc=$rc $out"
fi

echo ""
echo "ignored-tests-gate: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
