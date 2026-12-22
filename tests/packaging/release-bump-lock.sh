#!/usr/bin/env bash
# release.sh Step 1 (the version bump) brings Cargo.lock along with the five
# Cargo.toml it sets, before any later step runs cargo with --locked or
# --frozen (Step 1.7's cargo fetch --locked, cargo metadata --locked and
# cargo-about --frozen). Stubbed: k2_release_apply_version_bump is cut out
# of release.sh as written and run in a scratch tree, with a cargo on PATH
# that records its calls and checks the tree it is called in.
#
#  - cargo update --workspace --offline runs once, after the five
#    Cargo.toml carry the new version;
#  - a failed cargo update stops the bump (non-zero, a FATAL line), and
#    Step 1 and the resume path stop on it;
#  - Cargo.lock is in the files a stopped run puts back.
#
# Run with: bash tests/packaging/release-bump-lock.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

for v in $(compgen -e); do case "$v" in K2*|K5*) unset "$v" ;; esac; done
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# The bump as written.
python3 - "$REL" > "$tmp/bump.sh" <<'PY'
import sys
s = open(sys.argv[1]).read()
start = s.index("k2_release_apply_version_bump() {\n")
end = s.index("\n}\n", start) + 3
print(s[start:end])
PY

REAL_SED="$(command -v sed)"
TOMLS=(src-tauri/Cargo.toml crates/k2-core/Cargo.toml crates/k2-daemon/Cargo.toml crates/k2-menubar/Cargo.toml crates/k2-client/Cargo.toml)

# A scratch tree with the files the bump writes, at version 1.0.0.
mk_tree() {
    local d="$1" f
    rm -rf "$d"
    mkdir -p "$d/scripts" "$d/cli/src" "$d/src-tauri" "$d/bin"
    for f in "${TOMLS[@]}"; do
        mkdir -p "$d/$(dirname "$f")"
        printf '[package]\nname = "x"\nversion = "1.0.0"\n' > "$d/$f"
    done
    printf '{\n  "version": "1.0.0"\n}\n' > "$d/package.json"
    printf '{\n  "version": "1.0.0"\n}\n' > "$d/src-tauri/tauri.conf.json"
    printf 'K2_CLI_VERSION="1.0.0"\n' > "$d/cli/src/prelude.sh"
    printf 'echo "BUILD_CLI" >> "%s/calls"\n' "$d" > "$d/scripts/build-cli.sh"
    printf 'echo "NOTICES $*" >> "%s/calls"\n' "$d" > "$d/scripts/check-third-party-notices.sh"
    # cargo: records each call and, for update, which Cargo.toml still has
    # the old version when it runs. STUB_CARGO_FAIL=1: update fails.
    cat > "$d/bin/cargo" <<STUB
#!/usr/bin/env bash
old=""
for f in ${TOMLS[*]}; do grep -q '^version = "1.0.0"' "$d/\$f" && old="\$old \$f"; done
echo "CARGO \$* | old:\${old:- none}" >> "$d/calls"
if [ "\$1" = update ] && [ "\${STUB_CARGO_FAIL:-0}" = 1 ]; then echo "error: no matching package named k2-core found (offline)" >&2; exit 101; fi
exit 0
STUB
    chmod +x "$d/bin/cargo"
    # The bump is written for the release Mac's sed (-i ''). Where sed is GNU
    # (a Linux CI node), the same call goes through as GNU's -i.
    cat > "$d/bin/sed" <<STUB
#!/usr/bin/env bash
if "$REAL_SED" --version >/dev/null 2>&1 && [ "\$1" = -i ] && [ "\$2" = "" ]; then shift 2; exec "$REAL_SED" -i "\$@"; fi
exec "$REAL_SED" "\$@"
STUB
    chmod +x "$d/bin/sed"
    : > "$d/calls"
}

run_bump() {
    local d="$1"; shift
    ( cd "$d" && env "$@" PATH="$d/bin:$PATH" VERSION=2.0.0-rc.1 bash -c '. "$1"; k2_release_apply_version_bump' _ "$tmp/bump.sh" ) \
        >"$d/out" 2>&1
}

# 1. The bump runs cargo update --workspace --offline once, after the five Cargo.toml.
mk_tree "$tmp/a"
rc=0; run_bump "$tmp/a" || rc=$?
n="$(grep -c '^CARGO ' "$tmp/a/calls" || true)"
if [ "$rc" = 0 ] && [ "$n" = 1 ] && grep -qx 'CARGO update --workspace --offline | old: none' "$tmp/a/calls"; then
    pass "the bump updates Cargo.lock (cargo update --workspace --offline), once, after the five Cargo.toml"
else
    fail "bump: rc=$rc, cargo calls=$n" "$(cat "$tmp/a/calls" "$tmp/a/out")"
fi
bad=""
for f in "${TOMLS[@]}"; do grep -qx 'version = "2.0.0-rc.1"' "$tmp/a/$f" || bad="$bad $f"; done
[ -z "$bad" ] && pass "the five Cargo.toml carry the new version" || fail "Cargo.toml not bumped:$bad" "$(cat "$tmp/a/out")"
# The lock comes before the notices tag check and the CLI build (which run no cargo, but
# keep the order: the lock right after the Cargo.toml).
first="$(grep -m1 -E '^(CARGO|BUILD_CLI|NOTICES)' "$tmp/a/calls" | cut -d' ' -f1)"
[ "$first" = CARGO ] && pass "the lock update is the first thing after the Cargo.toml" || fail "order: first call is $first" "$(cat "$tmp/a/calls")"

# 2. A failed cargo update stops the bump with a FATAL line, before the CLI build.
mk_tree "$tmp/b"
rc=0; run_bump "$tmp/b" STUB_CARGO_FAIL=1 || rc=$?
if [ "$rc" != 0 ] && grep -q 'FATAL: cargo update --workspace --offline failed after the version bump' "$tmp/b/out" \
    && ! grep -q '^BUILD_CLI' "$tmp/b/calls"; then
    pass "a failed cargo update stops the bump (rc=$rc), with a FATAL line, before the CLI build"
else
    fail "failed update: rc=$rc" "$(cat "$tmp/b/calls" "$tmp/b/out")"
fi

# 3. Step 1 and the resume path stop when the bump fails; Cargo.lock is put back on a stopped run.
python3 - "$REL" <<'PY' && pass "Step 1 and the resume path stop on a failed bump; Cargo.lock is in the files a stopped run puts back" || fail "release.sh wiring" "see above"
import re, sys
s = open(sys.argv[1]).read()
calls = re.findall(r"^\s*k2_release_apply_version_bump\b(?!\(\)).*$", s, re.M)
assert len(calls) == 2, calls
step1 = 'echo "Step 1: Bumping version to ${VERSION}..."\nk2_release_apply_version_bump || exit 1\n'
assert s.count(step1) == 1, "Step 1 doesn't stop on a failed bump"
assert s.count("        k2_release_apply_version_bump || return 1\n") == 1, "the resume path doesn't stop on a failed bump"
files = s[s.index("RELEASE_BUMP_FILES=("):]
files = files[:files.index(")")]
assert "Cargo.lock" in files.split(), "Cargo.lock isn't put back"
PY

echo ""
echo "release-bump-lock: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
