#!/usr/bin/env bash
# Hermetic tests for parallel scripts/brand/collect-outputs.sh, hardlink bite
# helpers and symlinked bite brand assets in scripts/brand/xy-build.sh, and
# the day-to-day XY_BASH_BITE=0 default in scripts/ci/checks.sh.
# No cargo, no real CLI binary, no network.
set -euo pipefail
unset COLLECT_OUTPUTS_JOBS K2_JOB_CPUS || true
export PYTHONDONTWRITEBYTECODE=1

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
T="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$T"' EXIT

pass=0 fail=0
ok()  { pass=$((pass + 1)); }
bad() { echo "FAIL: $*" >&2; fail=$((fail + 1)); }

xy_home="$(python3 -B - "$ROOT/brand/xy/brand.toml" <<'PY'
import sys, tomllib
with open(sys.argv[1], "rb") as f:
    print(tomllib.load(f)["machine"]["home"])
PY
)"

make_tree() {
    local dst="$1"
    mkdir -p "$dst/scripts" "$dst/crates/k5-cli/src" "$dst/cli/text/study"
    cp -R "$ROOT/scripts/brand" "$dst/scripts/brand"
    ln -s "$ROOT/brand" "$dst/brand"
    cat > "$dst/crates/k5-cli/src/help_native.txt" <<'EOF'
# sample native help forms
msg|send a message
msg --help|help for msg
app list|list apps
app deploy --help|help for deploy
status|show status
status --json|json status
config/get|slash form
config:set|colon form
alpha=1|equals form
beta.2|dot form
gamma-3|dash form
fell69-a|falls through with 69
fell70-a|falls through with 70
rc2-form|non-zero kept form
EOF
    printf 'F\tcaptured-one\nF\tcaptured-two\nC\tfell69-b\nM\tfell70-b\n' \
        > "$dst/crates/k5-cli/src/help_captured.txt"
    for i in 01 02 03 04 05 06 07 08 09 10 11 12; do
        printf 'study topic %s\n' "$i" > "$dst/cli/text/study/topic-$i.txt"
    done
    : > "$dst/scripts/brand/collect-outputs-unprinted.txt"
}

# Stand-in CLI binary that strictly checks its sandboxed PATH and env on every
# invocation, prints deterministic stdout/stderr, and exercises rc=69, rc=70,
# and rc=2.
make_strict_bin() {
    local dst="$1"
    cat > "$dst" <<EOF
#!/bin/sh
# Must have token and port in the brand's own home.
[ -s "\$HOME/$xy_home/heartbeat.token" ] && [ -s "\$HOME/$xy_home/heartbeat.port" ] || exit 69
# Parent env secrets must not leak.
[ -z "\${K2_SECRET_LEAK:-}" ] || { echo "leaked K2_SECRET_LEAK" >&2; exit 91; }
# LANG must be C.UTF-8.
[ "\${LANG:-}" = "C.UTF-8" ] || { echo "bad LANG=\${LANG:-}" >&2; exit 92; }
# PATH must contain ONLY xy, cat, dirname, sed (no python3, no bash).
case "\$PATH" in
    *:*) echo "multi-entry PATH=\$PATH" >&2; exit 93 ;;
esac
if command -v python3 >/dev/null 2>&1; then
    echo "python3 found on child PATH" >&2
    exit 94
fi
if command -v bash >/dev/null 2>&1; then
    echo "bash found on child PATH" >&2
    exit 95
fi
for need in xy cat dirname sed; do
    if [ ! -e "\$PATH/\$need" ]; then
        echo "missing \$need in \$PATH" >&2
        exit 96
    fi
done
for entry in "\$PATH"/*; do
    base="\${entry##*/}"
    case " xy cat dirname sed " in
        *" \$base "*) ;;
        *) echo "unexpected tool \$base in \$PATH" >&2; exit 97 ;;
    esac
done
case "\$*" in
    fell69-a|fell69-b)
        echo "should not be kept (69): \$*"
        exit 69
        ;;
    fell70-a|fell70-b)
        echo "should not be kept (70): \$*" >&2
        exit 70
        ;;
    rc2-form)
        echo "usage out for rc2-form"
        echo "usage err for rc2-form" >&2
        exit 2
        ;;
esac
echo "out: \$*"
echo "err: \$*" >&2
exit 0
EOF
    chmod +x "$dst"
}

S1="$T/tree-main"
make_tree "$S1"
cat > "$S1/scripts/brand/collect-outputs-unprinted.txt" <<'EOF'
fell69-a	exits 69 in test
fell70-a	exits 70 in test
fell69-b	exits 69 in test
fell70-b	exits 70 in test
EOF
make_strict_bin "$T/fake-xy"

# 1. Parallel (4, 8) vs serial (1): byte-for-byte identical corpus and fell-through.txt.
for j in 1 4 8; do
    mkdir -p "$T/run-$j"
    rc=0
    K2_SECRET_LEAK=must-not-leak COLLECT_OUTPUTS_JOBS="$j" \
        bash "$S1/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-$j/corpus" \
        > "$T/run-$j/stdout" 2> "$T/run-$j/stderr" || rc=$?
    if [ "$rc" = 0 ]; then
        ok
    else
        bad "COLLECT_OUTPUTS_JOBS=$j failed (rc $rc): $(cat "$T/run-$j/stderr")"
    fi
done

if diff -ru "$T/run-1/corpus" "$T/run-4/corpus" >/dev/null 2>&1; then ok; else bad "corpus differs between JOBS=1 and JOBS=4"; fi
if diff -ru "$T/run-1/corpus" "$T/run-8/corpus" >/dev/null 2>&1; then ok; else bad "corpus differs between JOBS=1 and JOBS=8"; fi
if cmp -s "$T/run-1/fell-through.txt" "$T/run-4/fell-through.txt"; then ok; else bad "fell-through.txt differs between JOBS=1 and JOBS=4"; fi
if cmp -s "$T/run-1/fell-through.txt" "$T/run-8/fell-through.txt"; then ok; else bad "fell-through.txt differs between JOBS=1 and JOBS=8"; fi

printf 'fell69-a\nfell70-a\nfell69-b\nfell70-b\n' > "$T/want-fell.txt"
if cmp -s "$T/want-fell.txt" "$T/run-4/fell-through.txt"; then
    ok
else
    bad "fell-through.txt order mismatch: got $(tr '\n' ',' < "$T/run-4/fell-through.txt")"
fi

# None of the fell-through forms left .out or .err behind.
for f in fell69-a fell70-a fell69-b fell70-b; do
    if [ ! -e "$T/run-4/corpus/$f.out" ] && [ ! -e "$T/run-4/corpus/$f.err" ]; then
        ok
    else
        bad "fell-through form $f left output files behind"
    fi
done

# Non-zero other exit code (rc=2) is kept with both .out and .err.
if [ -f "$T/run-4/corpus/rc2-form.out" ] && [ -f "$T/run-4/corpus/rc2-form.err" ] \
    && grep -qxF "usage out for rc2-form" "$T/run-4/corpus/rc2-form.out" \
    && grep -qxF "usage err for rc2-form" "$T/run-4/corpus/rc2-form.err"; then
    ok
else
    bad "rc=2 form did not preserve .out and .err"
fi

# Bare form produces _bare.out and _bare.err; sanitized slash/colon forms match tr rules.
if [ -f "$T/run-4/corpus/_bare.out" ] && [ -f "$T/run-4/corpus/config_get.out" ] && [ -f "$T/run-4/corpus/config_set.out" ]; then
    ok
else
    bad "sanitized filenames missing (_bare, config_get, config_set)"
fi

# 2. Unlisted rc=69 and rc=70 forms fail loudly and still keep deterministic fell-through order.
S2="$T/tree-unlisted"
make_tree "$S2"
mkdir -p "$T/run-unlisted"
rc=0
COLLECT_OUTPUTS_JOBS=4 bash "$S2/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-unlisted/corpus" \
    > "$T/run-unlisted/stdout" 2> "$T/run-unlisted/stderr" || rc=$?
if [ "$rc" = 1 ] \
    && cmp -s "$T/want-fell.txt" "$T/run-unlisted/fell-through.txt" \
    && grep -qF "'xy fell69-a' fell through" "$T/run-unlisted/stderr" \
    && grep -qF "'xy fell70-b' fell through" "$T/run-unlisted/stderr"; then
    ok
else
    bad "unlisted 69/70 refusal failed (rc $rc): $(cat "$T/run-unlisted/stderr")"
fi

# 3. Timeout / rc=124 / rc=137 fails loudly without CancelledError tracebacks.
for bad_rc in 124 137; do
    cat > "$T/fake-rc-$bad_rc" <<EOF
#!/bin/sh
if [ "\$*" = "status" ]; then
    exit $bad_rc
fi
echo "ok: \$*"
EOF
    chmod +x "$T/fake-rc-$bad_rc"
    mkdir -p "$T/run-rc-$bad_rc"
    rc=0
    COLLECT_OUTPUTS_JOBS=4 bash "$S2/scripts/brand/collect-outputs.sh" "$T/fake-rc-$bad_rc" "$ROOT/brand/xy" "$T/run-rc-$bad_rc/corpus" \
        > "$T/run-rc-$bad_rc/stdout" 2> "$T/run-rc-$bad_rc/stderr" || rc=$?
    if [ "$rc" = 1 ] \
        && grep -qF "collect-outputs: xy status ran past 20 s" "$T/run-rc-$bad_rc/stderr" \
        && ! grep -q "CancelledError" "$T/run-rc-$bad_rc/stderr"; then
        ok
    else
        bad "rc=$bad_rc handling failed (rc $rc): $(cat "$T/run-rc-$bad_rc/stderr")"
    fi
done

# 4. Invalid COLLECT_OUTPUTS_JOBS values exit 2 loudly.
for bad_j in "" "0" "00" "04" "-1" "abc" "17" "99" "999999999999999999999"; do
    mkdir -p "$T/run-badj"
    rc=0
    COLLECT_OUTPUTS_JOBS="$bad_j" bash "$S1/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-badj/corpus" \
        > "$T/run-badj/stdout" 2> "$T/run-badj/stderr" || rc=$?
    if [ "$rc" = 2 ] && grep -qF "COLLECT_OUTPUTS_JOBS must be an integer 1..16" "$T/run-badj/stderr"; then
        ok
    else
        bad "invalid COLLECT_OUTPUTS_JOBS='$bad_j' did not exit 2 loudly (rc $rc): $(cat "$T/run-badj/stderr")"
    fi
    rm -rf "$T/run-badj"
done

# 5. Default worker count handles K2_JOB_CPUS edge values cleanly.
for cpus in "4" "4+2" "64" "abc" ""; do
    mkdir -p "$T/run-cpus"
    rc=0
    K2_JOB_CPUS="$cpus" bash "$S1/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-cpus/corpus" \
        > "$T/run-cpus/stdout" 2> "$T/run-cpus/stderr" || rc=$?
    if [ "$rc" = 0 ]; then
        ok
    else
        bad "K2_JOB_CPUS='$cpus' default run failed (rc $rc): $(cat "$T/run-cpus/stderr")"
    fi
    rm -rf "$T/run-cpus"
done

# 6. Filename collision detection fails loudly.
S3="$T/tree-collide"
make_tree "$S3"
printf 'dup/one|slash\ndup:one|colon\n' >> "$S3/crates/k5-cli/src/help_native.txt"
mkdir -p "$T/run-collide"
rc=0
COLLECT_OUTPUTS_JOBS=4 bash "$S3/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-collide/corpus" \
    > "$T/run-collide/stdout" 2> "$T/run-collide/stderr" || rc=$?
if [ "$rc" = 1 ] && grep -qF "filename collision" "$T/run-collide/stderr"; then
    ok
else
    bad "filename collision was not refused (rc $rc): $(cat "$T/run-collide/stderr")"
fi

# 7. Stub daemon backlog is raised above stdlib default (5).
if python3 -B - "$ROOT/scripts/brand/collect-outputs.sh" <<'PY'
import re, sys
text = open(sys.argv[1], encoding="utf-8").read()
m = re.search(r"request_queue_size\s*=\s*(\d+)", text)
assert m and int(m.group(1)) >= 64, f"bad request_queue_size: {m}"
PY
then
    ok
else
    bad "stub daemon request_queue_size is not >= 64"
fi

# 8. Hardlink helpers in scripts/brand/xy-build.sh never mutate the source corpus.
HELPERS="$T/xy-helpers.sh"
sed -n '/^xy_clone_corpus() {/,/^}/p; /^xy_reset_bite_file() {/,/^}/p' "$ROOT/scripts/brand/xy-build.sh" > "$HELPERS"
if grep -q '^xy_clone_corpus()' "$HELPERS" && grep -q '^xy_reset_bite_file()' "$HELPERS"; then
    ok
else
    bad "xy-build.sh is missing xy_clone_corpus or xy_reset_bite_file"
fi
mkdir -p "$T/hl-src"
printf 'original-a\n' > "$T/hl-src/a.out"
printf 'original-b\n' > "$T/hl-src/b.out"
(
    # shellcheck disable=SC1090
    source "$HELPERS"
    xy_clone_corpus "$T/hl-src" "$T/hl-dst"
    [ -f "$T/hl-dst/a.out" ] && [ -f "$T/hl-dst/b.out" ]
    # Force an explicit OS hardlink (works on both macOS and Linux) so the test
    # proves xy_reset_bite_file breaks hardlinks even when cp lacked -al.
    rm -f "$T/hl-dst/a.out"
    ln "$T/hl-src/a.out" "$T/hl-dst/a.out"
    python3 -B - "$T/hl-src/a.out" "$T/hl-dst/a.out" <<'PY'
import os, sys
s1, s2 = os.stat(sys.argv[1]), os.stat(sys.argv[2])
assert s1.st_ino == s2.st_ino and s1.st_nlink >= 2, (s1.st_ino, s2.st_ino, s1.st_nlink)
PY
    xy_reset_bite_file "$T/hl-src/a.out" "$T/hl-dst/a.out"
    printf 'planted-line\n' >> "$T/hl-dst/a.out"
)
if grep -qxF "original-a" "$T/hl-src/a.out" \
    && ! grep -qF "planted-line" "$T/hl-src/a.out" \
    && grep -qF "planted-line" "$T/hl-dst/a.out" \
    && python3 -B - "$T/hl-src/a.out" "$T/hl-dst/a.out" <<'PY'
import os, sys
s1, s2 = os.stat(sys.argv[1]), os.stat(sys.argv[2])
assert s1.st_ino != s2.st_ino and s1.st_nlink == 1, (s1.st_ino, s2.st_ino, s1.st_nlink)
PY
then
    ok
else
    bad "xy_reset_bite_file mutated source corpus or kept hardlink"
fi

# 9. checks.sh defaults XY_BASH_BITE to 0 while direct xy-build.sh defaults to 1.
if grep -qF 'XY_BASH_BITE="${XY_BASH_BITE:-0}" bash scripts/brand/xy-build.sh' "$ROOT/scripts/ci/checks.sh" \
    && grep -qF 'if [ "${XY_BASH_BITE:-1}" = 0 ]; then' "$ROOT/scripts/brand/xy-build.sh"; then
    ok
else
    bad "XY_BASH_BITE defaults in checks.sh (0) and xy-build.sh (1) do not match contract"
fi

# 10. xy-build.sh symlinks brand/xy assets into BITE_BRAND so check-no-mpl-touch
# proves compiled tray icons resolve inside the tree (not outside).
if grep -qF 'ln -s "$entry" "$BITE_BRAND/$(basename "$entry")"' "$ROOT/scripts/brand/xy-build.sh" \
    && ! grep -qF 'cp -R brand/xy/. "$BITE_BRAND/"' "$ROOT/scripts/brand/xy-build.sh"; then
    ok
else
    bad "xy-build.sh does not symlink brand/xy entries into BITE_BRAND"
fi
MPL_TREE="$T/mpl-tree"
mkdir -p "$MPL_TREE/brand/xy/assets/icons/menubar" "$MPL_TREE/scripts/brand" "$MPL_TREE/crates/k2-vault/data"
cp "$ROOT/brand/xy/brand.toml" "$MPL_TREE/brand/xy/brand.toml"
cp "$ROOT/brand/xy/assets/icons/menubar/xy-template-blocks-22@2x.png" \
    "$MPL_TREE/brand/xy/assets/icons/menubar/xy-template-blocks-22@2x.png"
cp "$ROOT/scripts/brand/check-no-mpl-touch.py" "$MPL_TREE/scripts/brand/check-no-mpl-touch.py"
printf 'psl\n' > "$MPL_TREE/crates/k2-vault/data/public_suffix_list.dat"
printf 'version = 4\n' > "$MPL_TREE/Cargo.lock"
printf 'crates/k2-vault/data/public_suffix_list.dat\tMPL-2.0\ttest\n' > "$MPL_TREE/scripts/brand/mpl-files.tsv"
git -C "$MPL_TREE" init -q
git -C "$MPL_TREE" config user.email t@example.invalid
git -C "$MPL_TREE" config user.name t
git -C "$MPL_TREE" add -A
git -C "$MPL_TREE" commit -qm base

MPL_COPY="$T/check-no-mpl-touch.py"
cp "$MPL_TREE/scripts/brand/check-no-mpl-touch.py" "$MPL_COPY"
python3 -B "$MPL_COPY" before --tree "$MPL_TREE" --list "$MPL_TREE/scripts/brand/mpl-files.tsv" \
    --state "$T/mpl-state.json" >/dev/null
MPL_SHA="$(python3 -B -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$T/mpl-state.json")"

# Symlinked assets (as xy-build.sh now builds BITE_BRAND): passes check-no-mpl-touch.
BITE_LINK="$T/bite-link"
mkdir -p "$BITE_LINK" "$T/target-link/debug/deps"
ln -s "$MPL_TREE/brand/xy/assets" "$BITE_LINK/assets"
printf '%s/target-link/debug/deps/libk2_brand-0123456789abcdef.rlib: %s/assets/icons/menubar/xy-template-blocks-22@2x.png\n' \
    "$T" "$BITE_LINK" > "$T/target-link/debug/deps/libk2_brand-0123456789abcdef.d"
rc=0
CARGO_HOME="$T/empty-cargo" python3 -B "$MPL_COPY" check --tree "$MPL_TREE" \
    --state "$T/mpl-state.json" --state-sha256 "$MPL_SHA" --target-dir "$T/target-link" \
    > "$T/mpl-link.out" 2>&1 || rc=$?
if [ "$rc" = 0 ]; then
    ok
else
    bad "check-no-mpl-touch refused symlinked bite assets (rc $rc): $(cat "$T/mpl-link.out")"
fi

# Copied assets (the old bug): refused by check-no-mpl-touch.
BITE_COPY="$T/bite-copy"
mkdir -p "$BITE_COPY" "$T/target-copy/debug/deps"
cp -R "$MPL_TREE/brand/xy/assets" "$BITE_COPY/assets"
printf '%s/target-copy/debug/deps/libk2_brand-0123456789abcdef.rlib: %s/assets/icons/menubar/xy-template-blocks-22@2x.png\n' \
    "$T" "$BITE_COPY" > "$T/target-copy/debug/deps/libk2_brand-0123456789abcdef.d"
rc=0
CARGO_HOME="$T/empty-cargo" python3 -B "$MPL_COPY" check --tree "$MPL_TREE" \
    --state "$T/mpl-state.json" --state-sha256 "$MPL_SHA" --target-dir "$T/target-copy" \
    > "$T/mpl-copy.out" 2>&1 || rc=$?
if [ "$rc" = 1 ] && grep -qF "xy-template-blocks-22@2x.png" "$T/mpl-copy.out"; then
    ok
else
    bad "check-no-mpl-touch did not refuse copied out-of-tree bite assets (rc $rc): $(cat "$T/mpl-copy.out")"
fi

# 11. collect-outputs.sh cleans up its scratch directory on both success and failure.
mkdir -p "$T/clean-tmp" "$T/run-clean-ok" "$T/run-clean-fail"
TMPDIR="$T/clean-tmp" COLLECT_OUTPUTS_JOBS=4 bash "$S1/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-clean-ok/corpus" >/dev/null 2>&1
if [ -z "$(ls -A "$T/clean-tmp")" ]; then ok; else bad "leftover scratch dir after pass: $(ls -A "$T/clean-tmp")"; fi
rc=0
TMPDIR="$T/clean-tmp" COLLECT_OUTPUTS_JOBS=4 bash "$S2/scripts/brand/collect-outputs.sh" "$T/fake-xy" "$ROOT/brand/xy" "$T/run-clean-fail/corpus" >/dev/null 2>&1 || rc=$?
if [ "$rc" = 1 ] && [ -z "$(ls -A "$T/clean-tmp")" ]; then ok; else bad "leftover scratch dir after fail (rc $rc): $(ls -A "$T/clean-tmp")"; fi

echo "collect-outputs-parallel: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
