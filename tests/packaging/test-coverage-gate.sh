#!/usr/bin/env bash
# Offline self-test for scripts/ci/test-coverage-gate.py and its manifests.
# Zero cargo, zero network, zero git calls.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$ROOT/scripts/ci/test-coverage-gate.py"

pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1

echo "0. real repository (without git):"
mkdir -p "$tmp/nogit"
printf '#!/bin/sh\necho "fatal: detected dubious ownership in repository" >&2\nexit 128\n' > "$tmp/nogit/git"
chmod +x "$tmp/nogit/git"
rc=0
out="$(cd / && PATH="$tmp/nogit:$PATH" python3 -B "$GATE" check-offline --root "$ROOT" --today 2026-12-21 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"test-coverage-gate: OK"* ]]; then
    pass "real repo passes check-offline without git ($out)"
else
    fail "real repo check-offline" "rc=$rc $out"
fi

# Helper: build a clean multi-crate scratch repo fixture exercising all 4 axes.
make_clean_fixture() {
    local d="$tmp/fx-$1"
    rm -rf "$d"
    mkdir -p "$d/crates/alpha/src" \
             "$d/crates/alpha/tests" \
             "$d/crates/beta/src" \
             "$d/crates/beta/tests" \
             "$d/crates/gamma/src" \
             "$d/crates/desk/src" \
             "$d/crates/ws-inc/src" \
             "$d/crates/ws-exc/src" \
             "$d/scripts/ci" \
             "$d/scripts/test" \
             "$d/tests/cli"

    cat > "$d/Cargo.toml" <<'TOML'
[workspace]
resolver = "2"
members = [
    "crates/alpha",
    "crates/beta",
    "crates/gamma",
    "crates/desk",
    "crates/ws-inc",
    "crates/ws-exc",
]
TOML

    cat > "$d/crates/alpha/Cargo.toml" <<'TOML'
[package]
name = "alpha"
version = "0.1.0"
edition = "2021"
[features]
default = ["def-feat"]
def-feat = []
test-util = []
opt-ci = []
opt-script = []
opt-manual = []
opt-unrun = []
TOML
    cat > "$d/crates/alpha/src/lib.rs" <<'RS'
#[cfg(test)]
mod tests {
    #[test]
    fn plain_test() {}

    #[cfg(feature = "def-feat")]
    #[test]
    fn default_feature_test() {}

    #[cfg(any(test, feature = "test-util"))]
    #[test]
    fn test_or_feature_test() {}

    #[cfg(any(target_os = "macos", test))]
    #[test]
    fn mac_or_test_runs_on_linux() {}

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn linux_or_mac_runs_on_linux() {}

    #[cfg(feature = "opt-ci")]
    #[test]
    fn opt_ci_case() {}

    #[cfg(feature = "opt-script")]
    #[test]
    fn opt_script_lib_case() {}

    #[cfg(feature = "opt-manual")]
    #[test]
    fn opt_manual_case() {}

    #[cfg(feature = "opt-unrun")]
    #[test]
    fn opt_unrun_case() {}

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_lib_case() {}

    #[cfg(windows)]
    #[test]
    fn win_lib_case() {}
}
RS
    cat > "$d/crates/alpha/tests/alpha_it.rs" <<'RS'
#[test]
fn plain_integration() {}

#[cfg(feature = "opt-script")]
#[test]
fn opt_script_it_case() {}

#[cfg(target_os = "macos")]
#[test]
fn mac_it_case() {}
RS

    cat > "$d/crates/beta/Cargo.toml" <<'TOML'
[package]
name = "beta"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/beta/src/lib.rs" <<'RS'
#[test]
fn beta_unit() {}
RS
    cat > "$d/crates/beta/tests/beta_it.rs" <<'RS'
#[test]
fn beta_it() {}
RS

    cat > "$d/crates/gamma/Cargo.toml" <<'TOML'
[package]
name = "gamma"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/gamma/src/lib.rs" <<'RS'
#[test]
fn gamma_unit() {}
RS

    cat > "$d/crates/desk/Cargo.toml" <<'TOML'
[package]
name = "desk"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/desk/src/lib.rs" <<'RS'
#[cfg(target_os = "macos")]
#[test]
fn desk_hw_mac() {}
RS

    cat > "$d/crates/ws-inc/Cargo.toml" <<'TOML'
[package]
name = "ws-inc"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/ws-inc/src/lib.rs" <<'RS'
#[test]
fn ws_inc_test() {}
RS

    cat > "$d/crates/ws-exc/Cargo.toml" <<'TOML'
[package]
name = "ws-exc"
version = "0.1.0"
edition = "2021"
TOML
    cat > "$d/crates/ws-exc/src/lib.rs" <<'RS'
#[test]
fn ws_exc_test() {}
RS

    cat > "$d/scripts/ci/checks.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo nextest run --profile ci -p alpha
cargo nextest run --profile ci -p alpha --features opt-ci
cargo nextest run --profile ci -p beta --test beta_it
bash tests/cli/ci_ok.sh
SH

    cat > "$d/scripts/test/run-opt.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo nextest run -p alpha --features opt-script --lib --test alpha_it
SH

    cat > "$d/scripts/test/run-mac.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo nextest run -p alpha
SH

    cat > "$d/scripts/test/run-ws.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo test --workspace --exclude beta --exclude gamma --exclude desk --exclude ws-exc
SH

    cat > "$d/scripts/test/run-cli-extra.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
bash tests/cli/scripted_cli.sh
SH

    cat > "$d/scripts/cli-parity.sh" <<'SH'
#!/usr/bin/env bash
NEEDS_A_TOOL=(
    "manual_box_cli.sh|root|manual box"
    "scripted_cli.sh|tool|run by run-cli-extra.sh"
)
SH

    cat > "$d/tests/cli/_shared_helper.sh" <<'SH'
# Sourced helper library.
HELPER_OK=1
SH
    cat > "$d/tests/cli/ci_ok.sh" <<'SH'
#!/usr/bin/env bash
source "$(dirname "$0")/_shared_helper.sh"
exit 0
SH
    cat > "$d/tests/cli/parity_ok.sh" <<'SH'
#!/usr/bin/env bash
exit 0
SH
    cat > "$d/tests/cli/scripted_cli.sh" <<'SH'
#!/usr/bin/env bash
exit 0
SH
    cat > "$d/tests/cli/manual_box_cli.sh" <<'SH'
#!/usr/bin/env bash
exit 0
SH
    cat > "$d/tests/cli/bash_only_legacy.sh" <<'SH'
#!/usr/bin/env bash
# bash-only
exit 0
SH

    cat > "$d/scripts/ci/test-coverage-crates.tsv" <<'TSV'
crate	status	runner	owner	last_verified	why
alpha	ci	scripts/ci/checks.sh	-	-	full crate tested in checks.sh
beta	partial-legacy	scripts/ci/checks.sh	alpha-team	2026-12-10	only beta_it runs in checks.sh
desk	desktop-only	-	desk-team	2026-12-10	macOS desktop helper crate
gamma	untested-legacy	-	gamma-team	2026-12-10	tracked untested crate
ws-exc	untested-legacy	-	gamma-team	2026-12-10	excluded from workspace run
ws-inc	script	scripts/test/run-ws.sh	-	-	covered by workspace run
TSV

    cat > "$d/scripts/ci/test-coverage-gated.tsv" <<'TSV'
axis	crate	selector	status	runner	owner	last_verified	why
feature	alpha	opt-ci	ci	scripts/ci/checks.sh	-	-	run in checks.sh
feature	alpha	opt-manual	manual-hw	-	alpha-team	2026-12-10	needs physical hardware
feature	alpha	opt-script	script	scripts/test/run-opt.sh	-	-	run by run-opt.sh
feature	alpha	opt-unrun	unrun-legacy	-	alpha-team	2026-12-10	tracked unrun feature group
os	alpha	macos	script	scripts/test/run-mac.sh	-	-	run by run-mac.sh
os	alpha	windows	unrun-legacy	-	alpha-team	2026-12-10	tracked unrun windows group
os	desk	macos	manual-hw	-	desk-team	2026-12-10	requires desktop hardware permissions
TSV

    cat > "$d/scripts/ci/test-coverage-cli.tsv" <<'TSV'
script	status	runner	owner	last_verified	why
bash_only_legacy.sh	unstarted-legacy	-	cli-team	2026-12-10	tracked bash-only legacy suite
manual_box_cli.sh	manual-box	-	cli-team	2026-12-10	requires disposable root box
scripted_cli.sh	script	scripts/test/run-cli-extra.sh	-	-	run by run-cli-extra.sh
TSV
    echo "$d"
}

run_fx() {
    local fx="$1"
    shift
    python3 -B "$GATE" check-offline --root "$fx" --today 2026-12-20 \
        --untested-crates-ceiling 2 \
        --partial-crates-ceiling 1 \
        --desktop-only-ceiling 1 \
        --unrun-feature-ceiling 1 \
        --manual-feature-ceiling 1 \
        --unrun-os-ceiling 1 \
        --manual-os-ceiling 1 \
        --unstarted-cli-ceiling 1 \
        --manual-cli-ceiling 1 \
        "$@"
}

echo "1. clean fixture passes check-offline with 0 warnings:"
fx="$(make_clean_fixture clean)"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"test-coverage-gate: OK"* ]] && [[ "$out" != *"WARN: stale"* ]]; then
    pass "clean fixture passes with 0 warnings and workspace --exclude handled cleanly"
else
    fail "clean fixture" "rc=$rc $out"
fi

echo "2. Rule 1 (crates): unlisted crate, ceilings, commented/check-only/partial runners, stale rows:"
fx="$(make_clean_fixture crate-unlisted)"
mkdir -p "$fx/crates/sneaky/src"
cat > "$fx/crates/sneaky/Cargo.toml" <<'TOML'
[package]
name = "sneaky"
version = "0.1.0"
edition = "2021"
TOML
echo "pub fn x() {}" > "$fx/crates/sneaky/src/lib.rs"
python3 - "$fx/Cargo.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace('"crates/ws-exc",', '"crates/ws-exc",\n    "crates/sneaky",'))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted shipped crate: sneaky"* ]]; then
    pass "new unlisted workspace crate fails loudly"
else
    fail "unlisted crate" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-ceilings)"
rc=0; out="$(run_fx "$fx" --untested-crates-ceiling 1 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"untested-legacy crate count is 2, above ceiling 1"* ]]; then
    pass "untested-legacy crate above ceiling fails loudly"
else
    fail "untested crate ceiling" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --partial-crates-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"partial-legacy crate count is 1, above ceiling 0"* ]]; then
    pass "partial-legacy crate above ceiling fails loudly"
else
    fail "partial crate ceiling" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --desktop-only-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"desktop-only crate count is 1, above ceiling 0"* ]]; then
    pass "desktop-only crate above ceiling fails loudly"
else
    fail "desktop-only crate ceiling" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-comment-only)"
cat >> "$fx/scripts/ci/checks.sh" <<'SH'
# cargo nextest run --profile ci -p gamma
cargo check -p gamma --all-targets # cargo test -p gamma
cargo nextest list -p gamma
cargo test --no-run -p gamma
SH
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("gamma\tuntested-legacy\t-\tgamma-team\t2026-12-10\t", "gamma\tci\tscripts/ci/checks.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"gamma is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "commented-out, inline-commented, cargo check, nextest list, and --no-run do not satisfy status=ci"
else
    fail "comment/check-only runner" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-partial-ci)"
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("beta\tpartial-legacy\tscripts/ci/checks.sh\talpha-team\t2026-12-10\t", "beta\tci\tscripts/ci/checks.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"beta is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "targeted-only --test beta_it refuses status=ci on multi-target crate"
else
    fail "partial ci crate" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-ws-exclude)"
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("ws-exc\tuntested-legacy\t-\tgamma-team\t2026-12-10\t", "ws-exc\tscript\tscripts/test/run-ws.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"ws-exc is marked status=script, but scripts/test/run-ws.sh does not run all default-feature targets"* ]]; then
    pass "cargo test --workspace --exclude ws-exc does not credit ws-exc"
else
    fail "ws exclude" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-stale-untested)"
echo "cargo nextest run --profile ci -p gamma" >> "$fx/scripts/ci/checks.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale untested-legacy row for gamma"* ]]; then
    pass "stale untested-legacy row fails loudly once crate gains a test call"
else
    fail "stale untested crate" "rc=$rc $out"
fi

fx="$(make_clean_fixture crate-stale-removed)"
echo -e "zeta\tuntested-legacy\t-\tteam\t2026-12-10\tghost crate" >> "$fx/scripts/ci/test-coverage-crates.tsv"
rc=0; out="$(run_fx "$fx" --untested-crates-ceiling 3 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale crate row 'zeta'"* ]]; then
    pass "stale manifest row for nonexistent crate fails loudly"
else
    fail "stale removed crate" "rc=$rc $out"
fi

echo "3. Rule 2 (feature-gated): nospace cfg, required-features, partial targets, stale, ceilings:"
fx="$(make_clean_fixture feat-nospace)"
cat >> "$fx/crates/alpha/src/lib.rs" <<'RS'
#[cfg(feature="nospace")]
#[test]
fn nospace_feature_case() {}
RS
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted gated test group: feature alpha nospace"* ]]; then
    pass "compact #[cfg(feature=\"nospace\")] is caught in Pass 1 and fails loudly"
else
    fail "nospace feature" "rc=$rc $out"
fi

fx="$(make_clean_fixture feat-req)"
cat >> "$fx/crates/alpha/Cargo.toml" <<'TOML'
req-feat = []
[[test]]
name = "req_it"
required-features = ["req-feat"]
TOML
echo -e "#[test]\nfn req_it_case() {}" > "$fx/crates/alpha/tests/req_it.rs"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unlisted gated test group: feature alpha req-feat"* ]]; then
    pass "Cargo.toml [[test]] required-features without manifest row fails loudly"
else
    fail "required-features" "rc=$rc $out"
fi

fx="$(make_clean_fixture feat-partial-target)"
cat > "$fx/scripts/test/run-opt.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo nextest run -p alpha --features opt-script --lib
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"feature:alpha:opt-script is marked status=script, but scripts/test/run-opt.sh does not cover target(s) ['test:alpha_it']"* ]]; then
    pass "feature runner invoking only --lib when test:alpha_it also exists fails loudly"
else
    fail "feature partial target" "rc=$rc $out"
fi

fx="$(make_clean_fixture feat-stale)"
python3 - "$fx/crates/alpha/src/lib.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace('#[cfg(feature = "opt-unrun")]\n    #[test]\n    fn opt_unrun_case() {}', ''))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale gated-test row feature:alpha:opt-unrun"* ]]; then
    pass "stale feature row fails loudly when gated test is removed"
else
    fail "stale feature row" "rc=$rc $out"
fi

fx="$(make_clean_fixture feat-ceilings)"
rc=0; out="$(run_fx "$fx" --unrun-feature-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unrun-legacy feature group count is 1, above ceiling 0"* ]]; then
    pass "unrun-legacy feature group above ceiling fails loudly"
else
    fail "unrun feature ceiling" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --manual-feature-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"manual feature group count is 1, above ceiling 0"* ]]; then
    pass "manual feature group above ceiling fails loudly"
else
    fail "manual feature ceiling" "rc=$rc $out"
fi

echo "4. Rule 3 (OS-only): target_vendor, not(unix), partial targets, stale, ceilings:"
fx="$(make_clean_fixture os-vendor-notunix)"
cat >> "$fx/crates/gamma/src/lib.rs" <<'RS'
#[cfg(target_vendor = "apple")]
#[test]
fn apple_vendor_case() {}

#[cfg(not(unix))]
#[test]
fn not_unix_case() {}
RS
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unlisted gated test group: os gamma apple"* ]] \
    && [[ "$out" == *"unlisted gated test group: os gamma windows"* ]]; then
    pass "#[cfg(target_vendor = \"apple\")] and #[cfg(not(unix))] are both caught and fail loudly"
else
    fail "target_vendor / not(unix)" "rc=$rc $out"
fi

fx="$(make_clean_fixture os-partial-target)"
cat > "$fx/scripts/test/run-mac.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
cargo nextest run -p alpha --lib
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/test/run-mac.sh does not cover target(s) ['test:alpha_it']"* ]]; then
    pass "OS runner invoking only --lib when test:alpha_it also has macOS tests fails loudly"
else
    fail "os partial target" "rc=$rc $out"
fi

fx="$(make_clean_fixture os-ceilings)"
rc=0; out="$(run_fx "$fx" --unrun-os-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unrun-legacy os group count is 1, above ceiling 0"* ]]; then
    pass "unrun-legacy OS group above ceiling fails loudly"
else
    fail "unrun os ceiling" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --manual-os-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"manual os group count is 1, above ceiling 0"* ]]; then
    pass "manual OS group above ceiling fails loudly"
else
    fail "manual os ceiling" "rc=$rc $out"
fi

echo "5. Rule 4 (tests/cli): unsourced _*.sh, unlisted bash-only/NEEDS_A_TOOL, stale, bad runner, ceilings:"
fx="$(make_clean_fixture cli-unsourced-helper)"
printf '#!/usr/bin/env bash\necho sneaky\n' > "$fx/tests/cli/_sneaky.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unsourced helper tests/cli/_sneaky.sh"* ]]; then
    pass "unsourced tests/cli/_sneaky.sh fails loudly with exit 1"
else
    fail "unsourced helper" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-unlisted-bashonly)"
printf '#!/usr/bin/env bash\n# bash-only\nexit 0\n' > "$fx/tests/cli/orphan_bash.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unstarted tests/cli/orphan_bash.sh"* ]]; then
    pass "unlisted # bash-only CLI script fails loudly"
else
    fail "unlisted bash-only" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-unlisted-needstool)"
printf '#!/usr/bin/env bash\nexit 0\n' > "$fx/tests/cli/orphan_tool.sh"
python3 - "$fx/scripts/cli-parity.sh" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace(')', '    "orphan_tool.sh|tool|missing"\n)'))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unstarted tests/cli/orphan_tool.sh"* ]]; then
    pass "unlisted NEEDS_A_TOOL CLI script fails loudly"
else
    fail "unlisted NEEDS_A_TOOL" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-stale-wired)"
echo "bash tests/cli/bash_only_legacy.sh" >> "$fx/scripts/ci/checks.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale row bash_only_legacy.sh (already run by scripts/ci/checks.sh"* ]]; then
    pass "stale CLI row fails loudly once script is wired into checks.sh"
else
    fail "stale CLI row" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-comment-runner)"
cat > "$fx/scripts/test/run-cli-extra.sh" <<'SH'
#!/usr/bin/env bash
# bash tests/cli/scripted_cli.sh
echo "scripted_cli.sh"
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"runner scripts/test/run-cli-extra.sh does not invoke scripted_cli.sh"* ]]; then
    pass "CLI status=script with only comment/echo reference fails loudly"
else
    fail "CLI comment runner" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-ceilings)"
rc=0; out="$(run_fx "$fx" --unstarted-cli-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"unstarted-legacy tests/cli count is 1, above ceiling 0"* ]]; then
    pass "unstarted-legacy CLI suite above ceiling fails loudly"
else
    fail "unstarted cli ceiling" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --manual-cli-ceiling 0 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"manual-box tests/cli count is 1, above ceiling 0"* ]]; then
    pass "manual-box CLI suite above ceiling fails loudly"
else
    fail "manual cli ceiling" "rc=$rc $out"
fi

echo "6. 60-day freshness warning across all 3 manifests:"
fx="$(make_clean_fixture freshness)"
rc=0; out="$(run_fx "$fx" --today 2027-02-08 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" != *"WARN: stale"* ]]; then
    pass "last_verified exactly 60 days old produces no warning (2026-12-10 -> 2027-02-08)"
else
    fail "freshness at 60d" "rc=$rc $out"
fi
rc=0; out="$(run_fx "$fx" --today 2027-02-09 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] \
    && [[ "$out" == *"WARN: stale (>60d): crates/desk (status=desktop-only, owner=desk-team, last_verified=2026-12-10, age=61d)"* ]] \
    && [[ "$out" == *"WARN: stale (>60d): feature:alpha:opt-manual (status=manual-hw, owner=alpha-team, last_verified=2026-12-10, age=61d)"* ]] \
    && [[ "$out" == *"WARN: stale (>60d): os:alpha:windows (status=unrun-legacy, owner=alpha-team, last_verified=2026-12-10, age=61d)"* ]] \
    && [[ "$out" == *"WARN: stale (>60d): tests/cli/manual_box_cli.sh (status=manual-box, owner=cli-team, last_verified=2026-12-10, age=61d)"* ]]; then
    pass "last_verified 61 days old prints WARN across crates, gated, and cli manifests"
else
    fail "freshness at 61d" "rc=$rc $out"
fi

echo "7. schema hygiene (unsorted TSV, missing owner, invalid date):"
fx="$(make_clean_fixture hygiene)"
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" "$fx/scripts/ci/test-coverage-cli.tsv" <<'PY'
import sys
p1, p2 = sys.argv[1], sys.argv[2]
lines = open(p1).read().splitlines()
# Swap last two rows to make unsorted.
lines[-2], lines[-1] = lines[-1], lines[-2]
open(p1, "w").write("\n".join(lines) + "\n")
s2 = open(p2).read()
s2 = s2.replace("cli-team\t2026-12-10\ttracked", "-\t2026-02-30\ttracked")
open(p2, "w").write(s2)
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unsorted row"* ]] \
    && [[ "$out" == *"requires a neutral owner name"* ]] \
    && [[ "$out" == *"has invalid calendar date '2026-02-30'"* ]]; then
    pass "unsorted TSV, missing owner, and invalid calendar date all fail loudly"
else
    fail "schema hygiene" "rc=$rc $out"
fi

echo "8. runner-parser hardening (--skip, command position, feature -E, OS alignment):"
fx="$(make_clean_fixture skip-filter)"
cat >> "$fx/scripts/ci/checks.sh" <<'SH'
cargo test -p gamma -- --skip ""
SH
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("gamma\tuntested-legacy\t-\tgamma-team\t2026-12-10\t", "gamma\tci\tscripts/ci/checks.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"gamma is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "cargo test -- --skip \"\" does not satisfy status=ci"
else
    fail "skip filter" "rc=$rc $out"
fi

fx="$(make_clean_fixture cmdpos)"
cat >> "$fx/scripts/ci/checks.sh" <<'SH'
rc "rightsize -- argv" 0 compute rightsize -- cargo nextest run -p gamma
grep -q "cargo test -p gamma" /dev/null || true
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 0 ] && [[ "$out" == *"test-coverage-gate: OK"* ]]; then
    pass "cargo after non-wrapper commands (rc/grep) is ignored and not misparsed"
else
    fail "cmd position" "rc=$rc $out"
fi

fx="$(make_clean_fixture feat-expr)"
python3 - "$fx/scripts/ci/checks.sh" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("cargo nextest run --profile ci -p alpha --features opt-ci", 'cargo nextest run --profile ci -p alpha --features opt-ci -E "none()"'))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"feature:alpha:opt-ci is marked status=ci, but scripts/ci/checks.sh does not cover target(s) ['lib']"* ]]; then
    pass "axis=feature rejects -E \"none()\""
else
    fail "feature -E none()" "rc=$rc $out"
fi

fx="$(make_clean_fixture os-align)"
python3 - "$fx/scripts/ci/test-coverage-gated.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("os\talpha\tmacos\tscript\tscripts/test/run-mac.sh\t-\t-\t", "os\talpha\tmacos\tscript\tscripts/ci/checks.sh\t-\t-\t")
s = s.replace("os\talpha\twindows\tunrun-legacy\t-\talpha-team\t2026-12-10\t", "os\talpha\twindows\tscript\tscripts/test/run-mac.sh\t-\t-\t")
open(p, "w").write(s)
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/ci/checks.sh does not cover target(s)"* ]] \
    && [[ "$out" == *"os:alpha:windows is marked status=script, but scripts/test/run-mac.sh does not cover target(s)"* ]]; then
    pass "axis=os rejects Linux runner for macOS and macOS runner for Windows"
else
    fail "OS alignment" "rc=$rc $out"
fi

echo "9. module walk, function-scoped vars, balanced -E, positional \$var, --test \$VAR, --no-default-features:"
fx="$(make_clean_fixture inline-mod)"
mkdir -p "$fx/crates/gamma/src/outer" "$fx/crates/gamma/src/custom"
cat >> "$fx/crates/gamma/src/lib.rs" <<'RS'
mod outer {
    mod nested;
}
#[path = "custom/mod.rs"]
mod alt;
RS
cat > "$fx/crates/gamma/src/outer/nested.rs" <<'RS'
#[cfg(feature = "deep-opt")]
#[test]
fn deep_nested_test() {}
RS
cat > "$fx/crates/gamma/src/custom/mod.rs" <<'RS'
mod leaf;
RS
cat > "$fx/crates/gamma/src/custom/leaf.rs" <<'RS'
#[cfg(target_os = "macos")]
#[test]
fn custom_mod_rs_leaf() {}
RS
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unlisted gated test group: feature gamma deep-opt"* ]] \
    && [[ "$out" == *"unlisted gated test group: os gamma macos"* ]]; then
    pass "inline mod bar { mod sub; } and #[path = \".../mod.rs\"] both reach nested gated tests"
else
    fail "inline mod" "rc=$rc $out"
fi

fx="$(make_clean_fixture shell-vars)"
cat > "$fx/scripts/test/run-mac.sh" <<'SH'
#!/usr/bin/env bash
stage_one() {
    filter="not (package(beta) & all())"
}
stage_two() {
    filter="none()" || return 1
    cargo nextest run -p alpha -E "$filter"
}
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/test/run-mac.sh does not cover target(s)"* ]]; then
    pass "shell_vars are function-scoped and capture assignments before || return 1"
else
    fail "shell_vars scoping" "rc=$rc $out"
fi

fx="$(make_clean_fixture balanced-expr)"
cat > "$fx/scripts/test/run-mac.sh" <<'SH'
#!/usr/bin/env bash
cargo nextest run -p alpha -E 'not (package(beta) & all()) & none()'
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/test/run-mac.sh does not cover target(s)"* ]]; then
    pass "unbalanced trailing '& none()' after not(package(other) & ...) is rejected"
else
    fail "balanced -E" "rc=$rc $out"
fi

fx="$(make_clean_fixture pos-var)"
cat >> "$fx/scripts/ci/checks.sh" <<'SH'
cargo test -p gamma -- "$filter"
SH
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("gamma\tuntested-legacy\t-\tgamma-team\t2026-12-10\t", "gamma\tci\tscripts/ci/checks.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"gamma is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "positional \$filter variable sets has_name_filter and fails status=ci"
else
    fail "positional var" "rc=$rc $out"
fi

fx="$(make_clean_fixture test-var)"
cat > "$fx/scripts/test/run-opt.sh" <<'SH'
#!/usr/bin/env bash
cargo nextest run -p alpha --features opt-script --lib --test "$TARGET_VAR"
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"feature:alpha:opt-script is marked status=script, but scripts/test/run-opt.sh does not cover target(s) ['test:alpha_it']"* ]]; then
    pass "--test \"\$TARGET_VAR\" outside mac-tests.sh fails closed (does not widen to tests:*)"
else
    fail "--test var" "rc=$rc $out"
fi

fx="$(make_clean_fixture no-default)"
python3 - "$fx/scripts/ci/checks.sh" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("cargo nextest run --profile ci -p alpha\n", "cargo nextest run --profile ci -p alpha --no-default-features\n")
s = s.replace("cargo nextest run --profile ci -p alpha --features opt-ci\n", "cargo nextest run --profile ci -p alpha --no-default-features --features opt-ci\n")
open(p, "w").write(s)
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"alpha is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "--no-default-features does not satisfy full default-feature coverage"
else
    fail "--no-default-features" "rc=$rc $out"
fi

echo "10. boolean cfg rules, future dates, CLI helper/runner hardening, stale unrun-legacy, and Cargo target fallbacks:"
fx="$(make_clean_fixture cfg-rules)"
cat >> "$fx/crates/alpha/src/lib.rs" <<'RS'
#[cfg(any(feature = "either-opt", target_os = "macos"))]
#[test]
fn either_feat_or_mac() {}

#[cfg(not(all(target_os = "linux", unix)))]
#[test]
fn not_all_linux_unix() {}

#[cfg(not(any(target_os = "linux", feature = "never-on")))]
#[test]
fn not_any_linux_feat() {}

#[cfg(not(feature = "def-feat"))]
#[test]
fn without_default_feature_case() {}

#[cfg(feature = "rstest-opt")]
#[rstest]
fn rstest_gated_case() {}
RS
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unlisted gated test group: feature alpha either-opt"* ]] \
    && [[ "$out" == *"unlisted gated test group: os alpha not-linux (2 test(s)"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha not:def-feat"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha rstest-opt"* ]]; then
    pass "any(feature,macos), not(all(linux,unix)), not(any(linux,feat)), not(default), and #[rstest] all caught"
else
    fail "cfg rules" "rc=$rc $out"
fi

fx="$(make_clean_fixture future-date)"
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("2026-12-10", "9999-12-31", 1))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"last_verified '9999-12-31' is in the future"* ]]; then
    pass "future last_verified date (9999-12-31) fails hard with exit 1"
else
    fail "future date" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-helper-cycle)"
printf '#!/usr/bin/env bash\nsource "$(dirname "$0")/_dead_b.sh"\n' > "$fx/tests/cli/_dead_a.sh"
printf '#!/usr/bin/env bash\nsource "$(dirname "$0")/_dead_a.sh"\n' > "$fx/tests/cli/_dead_b.sh"
printf '#!/usr/bin/env bash\n# only sourced by unstarted-legacy\n' > "$fx/tests/cli/_unstarted_only.sh"
printf 'source "$(dirname "$0")/_unstarted_only.sh"\n' >> "$fx/tests/cli/bash_only_legacy.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unsourced helper tests/cli/_dead_a.sh"* ]] \
    && [[ "$out" == *"unsourced helper tests/cli/_dead_b.sh"* ]] \
    && [[ "$out" == *"unsourced helper tests/cli/_unstarted_only.sh"* ]]; then
    pass "dead helper cycles and helpers sourced only by unstarted-legacy fail loudly"
else
    fail "helper reachability" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-bad-runners)"
cat > "$fx/scripts/test/run-cli-extra.sh" <<'SH'
#!/usr/bin/env bash
NAME="scripted_cli.sh"
cat <<'EOF'
bash tests/cli/scripted_cli.sh
EOF
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"runner scripts/test/run-cli-extra.sh does not invoke scripted_cli.sh"* ]]; then
    pass "bare VAR= assignment and heredoc body do not satisfy CLI status=script"
else
    fail "cli var/heredoc" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-self-and-inactive)"
python3 - "$fx/scripts/ci/test-coverage-cli.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("scripts/test/run-cli-extra.sh", "tests/cli/scripted_cli.sh")
s = s.replace("bash_only_legacy.sh\tunstarted-legacy\t-\tcli-team\t2026-12-10\t", "bash_only_legacy.sh\tscript\ttests/cli/manual_box_cli.sh\t-\t-\t")
open(p, "w").write(s)
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"scripted_cli.sh cannot list itself as runner"* ]] \
    && [[ "$out" == *"runner tests/cli/manual_box_cli.sh is itself inactive"* ]]; then
    pass "CLI status=script rejects self-reference and inactive manual-box runner"
else
    fail "cli self/inactive" "rc=$rc $out"
fi

fx="$(make_clean_fixture stale-unrun)"
echo "cargo nextest run --profile ci -p alpha --features opt-unrun" >> "$fx/scripts/ci/checks.sh"
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"stale unrun-legacy row feature:alpha:opt-unrun"* ]]; then
    pass "stale unrun-legacy row in test-coverage-gated.tsv fails loudly once covered"
else
    fail "stale unrun-legacy" "rc=$rc $out"
fi

fx="$(make_clean_fixture target-and-runner-checks)"
mkdir -p "$fx/crates/alpha/tests/dir_req"
cat >> "$fx/crates/alpha/Cargo.toml" <<'TOML'
dir-feat = []
[[test]]
name = "dir_req"
required-features = ["dir-feat"]
TOML
echo -e "#[test]\nfn dir_req_case() {}" > "$fx/crates/alpha/tests/dir_req/main.rs"
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("beta\tpartial-legacy\tscripts/ci/checks.sh\t", "beta\tpartial-legacy\tscripts/test/run-mac.sh,\t")
open(p, "w").write(s)
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unlisted gated test group: feature alpha dir-feat"* ]] \
    && [[ "$out" == *"empty comma segment in runner list"* ]] \
    && [[ "$out" == *"beta is marked partial-legacy, but scripts/test/run-mac.sh, has no cargo test invocation for it"* ]]; then
    pass "tests/<name>/main.rs fallback, empty comma segment, and partial-legacy cargo check all enforced"
else
    fail "target/runner checks" "rc=$rc $out"
fi

echo "11. redirection splits, nextest precedence, non-executing flags, and transitive feature expansion:"
fx="$(make_clean_fixture redir-and-flags)"
cat >> "$fx/scripts/ci/checks.sh" <<'SH'
cargo test -p gamma 2>&1 --no-run
cargo test -p gamma 2>&1 -- --skip ""
cargo nextest run -p gamma &>/dev/null -E "none()"
cargo test -p gamma --list
cargo test -p gamma -- --list
cargo test -p gamma --bench
cargo test -p gamma -- --bench
cargo test -p gamma --help
cargo nextest run -p gamma --default-filter "none()"
cargo nextest run -p gamma --partition count:1/4
SH
python3 - "$fx/scripts/ci/test-coverage-crates.tsv" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace("gamma\tuntested-legacy\t-\tgamma-team\t2026-12-10\t", "gamma\tci\tscripts/ci/checks.sh\t-\t-\t"))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"gamma is marked status=ci, but scripts/ci/checks.sh does not run all default-feature targets"* ]]; then
    pass "redirections before --no-run/--skip/-E plus --list/--bench/--help/--default-filter/--partition are rejected"
else
    fail "redirections and non-executing flags" "rc=$rc $out"
fi

fx="$(make_clean_fixture nextest-precedence)"
cat > "$fx/scripts/test/run-mac.sh" <<'SH'
#!/usr/bin/env bash
stage_prec() {
    local filter="not (package(beta) & all() | all())"
    cargo nextest run -p alpha -E "${filter}"
    cargo nextest run -p alpha -E 'not (package(beta) & all() or all())'
    cargo nextest run -p alpha -E 'not (package(beta) & all()'
}
SH
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/test/run-mac.sh does not cover target(s)"* ]]; then
    pass "depth-0 union inside not(package(other) & ...) and unclosed paren are rejected (with local + \${filter})"
else
    fail "nextest precedence" "rc=$rc $out"
fi

fx="$(make_clean_fixture nextest-expr-regex)"
python3 - "$fx/scripts/ci/checks.sh" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
bad_lines = (
    "cargo nextest run --profile ci -p alpha --features opt-ci -E 'test(/opt_ci/) - test(/opt_ci/)'\n"
    "cargo nextest run --profile ci -p alpha --features opt-ci -E 'test(/opt_ci/) + test(/opt_ci/)'\n"
    "cargo nextest run --profile ci -p alpha --features opt-ci -E 'test(/[unclosed/)'\n"
)
open(p, "w").write(s.replace("cargo nextest run --profile ci -p alpha --features opt-ci\n", bad_lines))
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"feature:alpha:opt-ci is marked status=ci"* ]] && [[ "$out" != *"Traceback"* ]]; then
    pass "nextest -E rejects set-difference/plus arms and invalid regex without crashing"
else
    fail "nextest expr regex" "rc=$rc $out"
fi

fx="$(make_clean_fixture transitive-features)"
cat >> "$fx/crates/alpha/Cargo.toml" <<'TOML'
def-alias = ["def-feat"]
TOML
cat >> "$fx/crates/alpha/src/lib.rs" <<'RS'
#[cfg(not(feature = "def-feat"))]
#[test]
fn without_def_feat_trans() {}
RS
cat > "$fx/scripts/test/run-nodef.sh" <<'SH'
#!/usr/bin/env bash
cargo test -p alpha --no-default-features --all-features
cargo test -p alpha --no-default-features --features default
cargo test -p alpha --no-default-features --features def-alias
SH
python3 - "$fx/scripts/ci/test-coverage-gated.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
header, body = lines[0], lines[1:]
body.append("feature\talpha\tnot:def-feat\tscript\tscripts/test/run-nodef.sh\t-\t-\tnodefs")
body.sort(key=lambda r: tuple(r.split("\t")[:3]))
open(p, "w").write("\n".join([header] + body) + "\n")
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] && [[ "$out" == *"feature:alpha:not:def-feat is marked status=script, but scripts/test/run-nodef.sh does not cover target(s) ['lib']"* ]]; then
    pass "--all-features, --features default, and transitive alias do not falsely satisfy not:<default>"
else
    fail "transitive features" "rc=$rc $out"
fi

echo "12. OS alignment, case-arm reset, uname guard, compound/multiline cfgs, and CLI cycle/path checks:"
fx="$(make_clean_fixture os-case-and-uname)"
cat >> "$fx/crates/gamma/src/lib.rs" <<'RS'
#[cfg(all(not(windows), not(target_os = "linux")))]
#[test]
fn gamma_unix_non_linux() {}
RS
cat > "$fx/scripts/test/run-win.ps1" <<'PS1'
cargo test -p gamma
PS1
cat > "$fx/scripts/test/run-leak.sh" <<'SH'
#!/usr/bin/env bash
# uname -s = Darwin (comment only)
if [ "$(uname -s)" = Darwin ]; then exit 1; fi
case "$1" in macos) true ;; esac
cargo test -p alpha
case "$1" in
    macos)
        true
        ;;
    *)
        cargo test -p alpha
        ;;
esac
SH
python3 - "$fx/scripts/ci/test-coverage-gated.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
header, body = lines[0], lines[1:]
body = [
    r.replace("scripts/test/run-mac.sh", "scripts/test/run-leak.sh") if r.startswith("os\talpha\tmacos\t") else r
    for r in body
]
body.append("os\tgamma\tunix-non-linux\tscript\tscripts/test/run-win.ps1\t-\t-\tbad win runner")
body.sort(key=lambda r: tuple(r.split("\t")[:3]))
open(p, "w").write("\n".join([header] + body) + "\n")
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"os:alpha:macos is marked status=script, but scripts/test/run-leak.sh does not cover target(s)"* ]] \
    && [[ "$out" == *"os:gamma:unix-non-linux is marked status=script, but scripts/test/run-win.ps1 does not cover target(s)"* ]]; then
    pass "case-arm reset, comment/Linux-guard uname, and Windows-rejected unix-non-linux all enforced"
else
    fail "os case and uname" "rc=$rc $out"
fi

fx="$(make_clean_fixture compound-and-multiline-cfgs)"
cat >> "$fx/crates/alpha/Cargo.toml" <<'TOML'
def-two = []
opt-a = []
opt-b = []
opt-c = []
multi-opt = []
TOML
python3 - "$fx/crates/alpha/Cargo.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
open(p, "w").write(s.replace('default = ["def-feat"]', 'default = ["def-feat", "def-two"]'))
PY
cat >> "$fx/crates/alpha/src/lib.rs" <<'RS'
#[cfg(any(feature = "opt-a", feature = "opt-b"))]
#[test]
fn any_two_opt_features() {}

#[cfg(all(target_os = "macos", not(feature = "def-feat")))]
#[test]
fn mac_without_def_feat() {}

#[cfg(all(not(feature = "def-feat"), not(feature = "def-two")))]
#[test]
fn without_both_defaults() {}

#[cfg(all(feature = "opt-c", not(feature = "def-feat")))]
#[test]
fn opt_c_without_def_feat() {}

#[cfg(all(test,
    feature = "multi-opt"))]
#[test]
fn multiline_opt_feature() {}
RS
cat >> "$fx/crates/gamma/src/lib.rs" <<'RS'
#[cfg(not(
    unix))]
#[test]
fn multiline_not_unix() {}
RS
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"unlisted gated test group: feature alpha opt-a"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha opt-b"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha opt-c"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha not:def-feat"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha not:def-two"* ]] \
    && [[ "$out" == *"unlisted gated test group: feature alpha multi-opt"* ]] \
    && [[ "$out" == *"unlisted gated test group: os gamma windows"* ]]; then
    pass "compound cfgs (any/all/not-defaults) and multiline cfgs are all caught"
else
    fail "compound/multiline cfgs" "rc=$rc $out"
fi

fx="$(make_clean_fixture cli-norm-and-cycle)"
mkdir -p "$fx/tests/packaging"
printf '#!/usr/bin/env bash\nbash tests/cli/scripted_cli.sh\n' > "$fx/tests/packaging/fake_pkg.sh"
printf '#!/usr/bin/env bash\n# bash-only\nsource "$(dirname "$0")/_dead_cycle_h.sh"\nbash tests/cli/dead_b.sh\n' > "$fx/tests/cli/dead_a.sh"
printf '#!/usr/bin/env bash\n# bash-only\nbash tests/cli/dead_a.sh\n' > "$fx/tests/cli/dead_b.sh"
printf '# dead helper only sourced by cycle\n' > "$fx/tests/cli/_dead_cycle_h.sh"
cat > "$fx/scripts/test/run-cli-extra.sh" <<'SH'
#!/usr/bin/env bash
cat <<\EOF
bash tests/cli/scripted_cli.sh
EOF
SH
python3 - "$fx/scripts/ci/test-coverage-cli.tsv" <<'PY'
import sys
p = sys.argv[1]
lines = open(p).read().splitlines()
header, body = lines[0], lines[1:]
body = [
    "bash_only_legacy.sh\tscript\t./tests/cli/manual_box_cli.sh\t-\t-\tbad relpath",
    "dead_a.sh\tscript\ttests/cli/dead_b.sh\t-\t-\tcycle a",
    "dead_b.sh\tscript\ttests/cli/dead_a.sh\t-\t-\tcycle b",
    "manual_box_cli.sh\tmanual-box\t-\tcli-team\t2026-12-10\trequires disposable root box",
    "scripted_cli.sh\tscript\t./tests/packaging/fake_pkg.sh\t-\t-\tbad pkg relpath",
]
open(p, "w").write("\n".join([header] + body) + "\n")
PY
rc=0; out="$(run_fx "$fx" 2>&1)" || rc=$?
if [ "$rc" -eq 1 ] \
    && [[ "$out" == *"runner tests/cli/manual_box_cli.sh is itself inactive"* ]] \
    && [[ "$out" == *"tests/packaging/fake_pkg.sh is a packaging/garden self-test"* ]] \
    && [[ "$out" == *"runner cycle or inactive chain for dead_a.sh"* ]] \
    && [[ "$out" == *"runner cycle or inactive chain for dead_b.sh"* ]] \
    && [[ "$out" == *"unsourced helper tests/cli/_dead_cycle_h.sh"* ]]; then
    pass "normalized ./ paths, dead CLI 2-cycles, and cycle-only helpers all fail loudly"
else
    fail "cli norm and cycle" "rc=$rc $out"
fi

echo ""
echo "test-coverage-gate: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
