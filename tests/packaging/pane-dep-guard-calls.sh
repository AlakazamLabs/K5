#!/usr/bin/env bash
# pane-dep-guard-calls.sh — scripts/ci/pane-dep-guard.sh calls
# (scripts/ci/pane_dep_calls.py) on this tree, and on copies of its tracked
# scripts changed back to what it must refuse: the bare `--bin k2-daemon
# --bin k2-node` call (it selects every workspace member, the pane's crates
# too), a workspace form missing an exclude, a build with no guard right
# before it, a guard with other arguments or the wrong pinned set, and a new
# script that builds the daemon in another spelling:
# --bin=, a quoted name, -pk2-daemon, an array, a variable it can't read,
# inside $( ). A guarded build has one form, `guard && cargo build ... ||
# exit 1` (PKGBUILD's brace group the one other form): a guard on the
# line before, `guard || true`, `;`, `||` or `|` between them, an echoed
# guard, cargo options before build, sh -c, backticks, eval, a changed or
# widened array, and a build that does not stop on a failed guard are all
# refused, and the form is run inside a function called from `if` to show
# a failed guard stops it. A debug build stays allowed. No cargo: calls
# only reads the files (release, which asks cargo, runs in
# pane-dep-guard.sh ci).
# Runs on macOS and Linux. No skips.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
EXC='--exclude k5-agent --exclude k5-agent-acp --exclude k5-agent-fake'

# A copy of every tracked file calls reads, plus the guard and its module,
# in a git index of its own (calls reads git ls-files).
base="$work/base"
mkdir -p "$base"
python3 -I - "$ROOT" "$base" <<'EOF'
import pathlib, shutil, subprocess, sys
sys.path.insert(0, sys.argv[1] + "/scripts/ci")
import pane_dep_calls as c
root, dst = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
files = subprocess.run(["git", "-C", str(root), "ls-files"], check=True, capture_output=True, text=True).stdout.split("\n")
keep = [f for f in files if f and (c.shellish(root, f) or f == "scripts/ci/pane_dep_calls.py")]
for f in keep:
    (dst / f).parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(root / f, dst / f)
print(len(keep), "files copied")
EOF
git -C "$base" init -q && git -C "$base" add -A
# tree <name>: a fresh copy of the base.
tree() { cp -R "$base" "$work/$1"; printf '%s' "$work/$1"; }
# edit <tree> <file> <python expression on s>: change one file.
edit() { python3 - "$1/$2" "$3" <<'EOF'
import sys
p, expr = sys.argv[1], sys.argv[2]
s = open(p).read()
t = eval(expr, {"s": s})
assert t != s, "the edit changed nothing"
open(p, "w").write(t)
EOF
}
# add <tree> <body>: a new tracked script.
add() { printf '#!/usr/bin/env bash\nset -euo pipefail\n%s\n' "$2" > "$1/scripts/new-build.sh"; git -C "$1" add scripts/new-build.sh; }
# refused <what> <reason> <tree>
refused() {
    local out rc=0
    out="$(bash "$3/scripts/ci/pane-dep-guard.sh" calls 2>&1)" || rc=$?
    [ "$rc" = 1 ] && [[ "$out" == *"$2"* ]] && pass "refused: $1" || fail "$1 (rc=$rc)" "$out"
}

echo "pane-dep-guard.sh calls:"
out="$(bash "$ROOT/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && [[ "$out" == *"release builds: 3 workspace form, 3 -p k2-daemon, 2 macOS array"* ]] \
    && pass "this tree: every daemon build classified, each release build guarded ($out)" || fail "this tree" "$out"
out="$(bash "$base/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "the copy passes as the tree does" || fail "the copy" "$out"

echo "the build files changed back to what must fail:"
t="$(tree old)"
edit "$t" scripts/ci/build-linux-bins.sh "s.replace(' --workspace $EXC', '')"
refused "the bare --bin call (and its guard) in build-linux-bins.sh" "names no package: a --bin selects every workspace member" "$t"
t="$(tree old-yml)"
edit "$t" .github/workflows/daemon-binaries.yml "s.replace('            --workspace $EXC \\\\\n', '')"
refused "the bare --bin call in daemon-binaries.yml" "names no package: a --bin selects every workspace member" "$t"
t="$(tree one-exclude)"
edit "$t" scripts/ci/build-linux-bins.sh "s.replace(' --exclude k5-agent-fake', '')"
refused "a workspace form that keeps one pane crate" "the workspace form excludes every pane crate (missing: k5-agent-fake)" "$t"
t="$(tree no-guard)"
edit "$t" scripts/package-daemon-deb.sh "s.replace('bash \"\$PROJECT_DIR/scripts/ci/pane-dep-guard.sh\" release --expect daemon --release -p k2-daemon --bin k2-daemon \\\\\n    && cargo', 'cargo')"
refused "a daemon build with no guard right before it" "does not come right after \`pane-dep-guard.sh release\` with the same arguments" "$t"
t="$(tree other-args)"
edit "$t" packaging/arch/PKGBUILD "s.replace('release --expect daemon --release -p k2-daemon --bin k2-daemon', 'release --expect daemon --release -p k2-daemon -p k2-node --bin k2-daemon')"
refused "a guard with other arguments than the build" "with the same arguments" "$t"
t="$(tree wrong-set)"
edit "$t" scripts/ci/build-linux-bins.sh "s.replace('release --expect workspace', 'release --expect daemon')"
refused "the workspace form checked against the -p set" "does not come right after \`pane-dep-guard.sh release --expect workspace\`" "$t"
t="$(tree no-set)"
edit "$t" scripts/package-daemon-deb.sh "s.replace('release --expect daemon ', 'release ')"
refused "a Linux -p k2-daemon build with no pinned set" "is guarded with --expect daemon (got None)" "$t"
t="$(tree array-pane)"
edit "$t" scripts/macos-daemon-helper-app.sh "s.replace('    -p k2-deskd --bin k2-deskd\n', '    -p k2-deskd --bin k2-deskd\n    -p k5-agent --bin k5-agent\n')"
refused "the pane in the macOS sidecar array" "builds a pane crate with the daemon's" "$t"
t="$(tree chain-no-guard)"
edit "$t" packaging/arch/PKGBUILD "s.replace('            && bash scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon \\\\\n', '')"
refused "PKGBUILD's && chain in its brace group with no guard before the daemon build" "does not come right after \`pane-dep-guard.sh release\` with the same arguments" "$t"
t="$(tree distributor-bare)"
edit "$t" templates/distributor/pipeline/driver.sh "s.replace('cargo build --locked --release --target \"\$target\" --workspace $EXC --bin', 'cargo build --locked --release --target \"\$target\" --bin')"
refused "the distributor's old bare --bin daemon build" "names no package: a --bin selects every workspace member" "$t"
t="$(tree distributor-no-guard)"
edit "$t" templates/distributor/pipeline/driver.sh "s.replace('    bash scripts/ci/pane-dep-guard.sh release --expect workspace --locked --release --target \"\$target\" --workspace $EXC --bin k2-daemon --bin k2-node \\\\\n        && cargo', '    cargo')"
refused "the distributor's daemon build with no guard before it" "does not come right after \`pane-dep-guard.sh release --expect workspace\`" "$t"

echo "a new script that builds the daemon in another spelling:"
spell() { # <what> <reason> <script body>
    local t; t="$(tree "spell-$((pass + fail))")"
    add "$t" "$3"
    refused "$1" "$2" "$t"
}
spell "--bin=k2-daemon" "names no package" 'cargo build --release --bin=k2-daemon'
spell "a quoted --bin \"k2-node\"" "names no package" 'cargo build --release --bin "k2-node"'
spell "-pk2-daemon with no guard" "does not come right after \`pane-dep-guard.sh release\`" 'cargo build --release -pk2-daemon'
spell "--package=k2-daemon with no guard" "does not come right after" 'cargo build --release --package=k2-daemon'
spell "an array holding the args" "names no package" 'ARGS=(--release --bin k2-daemon)
cargo build "${ARGS[@]}"'
spell "a variable it can't read" "unknown: \`cargo build --release \$FLAGS\` runs cargo build with \$FLAGS" 'cargo build --release $FLAGS'
spell "inside \$( )" "names no package" 'out="$(cargo build --release --bin k2-daemon 2>&1)"'
spell "after a wrapper and a subshell" "names no package" '(cd /tmp && FOO=1 cargo build --release --bin k2-node) || exit 1'
spell "inside a brace group" "names no package" '{ cargo build --release --bin k2-daemon; } || rc=$?'
spell "inside a brace group of its own lines" "names no package" '{
    cargo build --release --bin k2-daemon
} || rc=$?'
spell "a guard, then a brace group whose build is another" "with the same arguments" 'bash scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon
{
    cargo build --release -p k2-daemon --bin k2-daemon --features airgap
} || rc=$?'
spell "a guard on the line before a brace group of its own lines (not a form)" "does not come right after" 'bash scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon
{
    cargo build --release -p k2-daemon --bin k2-daemon
} || rc=$?'

echo "one guarded form: guard && cargo build ... || exit 1:"
G='bash scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon'
B='cargo build --release -p k2-daemon --bin k2-daemon'
NOGUARD="does not come right after \`pane-dep-guard.sh release\` with the same arguments"
t="$(tree one-form)"
add "$t" "$G \\
    && $B || exit 1
f() {
    $G && $B || return 1
}"
out="$(bash "$t/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "the form, with || exit 1 and with || return 1, passes" || fail "the one form" "$out"
spell "the guard on the line before (set -e alone)" "$NOGUARD" "$G
$B"
spell "guard || true on the line before" "$NOGUARD" "$G || true
$B || exit 1"
spell "guard || true && cargo build" "$NOGUARD" "$G || true && $B || exit 1"
spell "x || guard && cargo build (the guard may never run)" "$NOGUARD" "true || $G && $B || exit 1"
spell "guard; cargo build" "$NOGUARD" "$G; $B || exit 1"
spell "guard || cargo build (builds only when the guard fails)" "$NOGUARD" "$G || $B || exit 1"
spell "guard | cargo build" "$NOGUARD" "$G | $B || exit 1"
spell "an echoed guard" "$NOGUARD" "echo $G && $B || exit 1"
spell "a printed guard" "$NOGUARD" "printf '%s\\n' $G && $B || exit 1"
spell "no || exit after the guarded build (a failed && list does not stop set -e)" "is guarded but not followed by \`|| exit 1\`" "$G && $B"
spell "cargo +stable build" "puts +stable between cargo and build" "$G && cargo +stable build --release -p k2-daemon --bin k2-daemon || exit 1"
spell "cargo --locked build" "puts --locked between cargo and build" "$G && cargo --locked build --release -p k2-daemon --bin k2-daemon || exit 1"
spell "cargo --config ... build" "puts --config profile.release.lto=false between cargo and build" "$G && cargo --config profile.release.lto=false build --release -p k2-daemon --bin k2-daemon || exit 1"
spell "an absolute cargo path, no guard" "$NOGUARD" "/usr/bin/cargo build --release -p k2-daemon --bin k2-daemon || exit 1"
spell "a \$CARGO variable, no guard" "$NOGUARD" '"$CARGO" build --release -p k2-daemon --bin k2-daemon || exit 1'
spell "cargo b (the alias), no guard" "$NOGUARD" "cargo b --release -p k2-daemon --bin k2-daemon || exit 1"
spell "sh -c behind a guard" "$NOGUARD" "$G && sh -c '$B' || exit 1"
spell "bash -c behind a guard" "$NOGUARD" "$G && bash -c '$B' || exit 1"
spell "eval behind a guard" "$NOGUARD" "$G && eval $B || exit 1"
spell "backticks behind a guard" "$NOGUARD" "$G && x=\`$B\` || exit 1"
spell "a guarded array widened at the call (--all-features)" "adds --all-features to \"\${NEWARGS[@]}\"" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
cargo build --release "${NEWARGS[@]}" --all-features'
spell "a guarded array changed by NAME+=(...)" "changed by NAME+=(...) or NAME[i]=" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
NEWARGS+=(--features airgap)
cargo build --release "${NEWARGS[@]}"'
spell "a guarded array changed by NAME[i]=" "changed by NAME+=(...) or NAME[i]=" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
NEWARGS[2]=--features
cargo build --release "${NEWARGS[@]}"'
echo "six spellings the parser refuses:"
spell "-r, the short --release, with no package" "names no package" 'cargo build -r --bin k2-daemon'
spell "-r -p k2-daemon with no guard" "$NOGUARD" "cargo build -r -p k2-daemon --bin k2-daemon || exit 1"
spell "-rq (a cluster holding -r) with no guard" "$NOGUARD" "cargo build -rq -p k2-daemon --bin k2-daemon || exit 1"
spell "-rpk2-daemon (-r, then -p and its value) with no guard" "names no package" "cargo build -rpk2-daemon --bin k2-daemon || exit 1"
spell "a bare release build (no package: the default members)" "names no package" 'cargo build --release'
spell "a bare release build of the workspace" "the workspace form excludes every pane crate" 'cargo build --release --workspace || exit 1'
spell "a bare release build of every bin" "names no package" 'cargo build --release --bins'
spell "a release build of the daemon by its manifest" "names no package" 'cargo build --release --manifest-path crates/k2-daemon/Cargo.toml'
spell "guard && cargo build || exit 0" "is guarded but not followed by \`|| exit 1\`" "$G && $B || exit 0"
spell "guard && cargo build || return 0" "is guarded but not followed by \`|| exit 1\`" "f() {
    $G && $B || return 0
}"
spell "guard && cargo build || exit 256 (exits 0)" "is guarded but not followed by \`|| exit 1\`" "$G && $B || exit 256"
spell "guard && cargo build || exit \$rc" "is guarded but not followed by \`|| exit 1\`" "$G && $B || exit \$rc"
spell "guard && cargo build || (exit 1) (exits a subshell)" "is guarded but not followed by \`|| exit 1\`" "$G && $B || (exit 1)"
spell "x || (guard) && cargo build (the guard may never run)" "$NOGUARD" "true || ($G) && $B || exit 1"
spell "(guard && cargo build || exit 1) || true (the exit leaves a subshell)" "$NOGUARD" "($G && $B || exit 1) || true"
t="$(tree cross-file)"
add "$t" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
source scripts/new-lib.sh
cargo build --release "${NEWARGS[@]}"'
printf '#!/usr/bin/env bash
NEWARGS+=(--features airgap)
' > "$t/scripts/new-lib.sh"; git -C "$t" add scripts/new-lib.sh
refused "a guarded array changed by NAME+=(...) in another file" "changed by NAME+=(...) or NAME[i]=" "$t"
spell "a second array beside a guarded one" "expands \"\${EXTRA[@]}\" and \"\${NEWARGS[@]}\": one array per call" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
EXTRA=(--features airgap)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
cargo build --release "${EXTRA[@]}" "${NEWARGS[@]}"'
spell "a build after a comment that ends in a backslash" "$NOGUARD" "echo hi # \\
$B || exit 1"
spell "/bin/sh -c behind a guard" "$NOGUARD" "$G && /bin/sh -c '$B' || exit 1"
spell "bash -ec behind a guard" "$NOGUARD" "$G && bash -ec '$B' || exit 1"
spell "if eval \"...\" (a quoted build after a keyword)" "$NOGUARD" "if eval \"$B\"; then :; fi"
spell "! guard && cargo build (a negated guard)" "$NOGUARD" "! $G && $B || exit 1"
spell "a guard at another path ending in the same name" "$NOGUARD" "bash evil-scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon && $B || exit 1"
t="$(tree comment-ok)"
add "$t" "$G \\
    && $B || exit 1 # a comment after the form"
out="$(bash "$t/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "the form with a comment after it still passes" || fail "comment after the form" "$out"
t="$(tree array-ok)"
add "$t" 'NEWARGS=(-p k2-daemon --bin k2-daemon)
bash scripts/ci/pane-dep-guard.sh release --release "${NEWARGS[@]}" || exit 1
cargo build --release "${NEWARGS[@]}"'
out="$(bash "$t/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "a guarded array built with no word the guard lacks passes" || fail "array ok" "$out"
# The form at run time, in the one context errexit misses: a function
# called from `if`. A failing guard stops it; nothing is built and nothing
# after it runs. A passing guard builds.
rt="$work/runtime"; mkdir -p "$rt/scripts/ci" "$rt/bin"
printf '#!/usr/bin/env bash\necho guard "$@" >> "$RT/log"; exit "${GUARD_RC:-0}"\n' > "$rt/scripts/ci/pane-dep-guard.sh"
printf '#!/usr/bin/env bash\necho built "$@" >> "$RT/log"\n' > "$rt/bin/cargo"; chmod +x "$rt/bin/cargo"
cat > "$rt/site.sh" <<'EOS'
set -euo pipefail
build_daemon() {
    bash scripts/ci/pane-dep-guard.sh release --expect daemon --release -p k2-daemon --bin k2-daemon \
        && cargo build --release -p k2-daemon --bin k2-daemon || exit 1
    echo after >> "$RT/log"
}
if build_daemon; then echo ok >> "$RT/log"; fi
EOS
rc=0; (cd "$rt" && : > log && RT="$rt" GUARD_RC=1 PATH="$rt/bin:$PATH" bash site.sh) || rc=$?
[ "$rc" = 1 ] && [ "$(cat "$rt/log")" = "guard release --expect daemon --release -p k2-daemon --bin k2-daemon" ] \
    && pass "run inside a function called from if, a failing guard stops it: nothing built, nothing after (exit 1)" \
    || fail "the form under if with a failing guard (rc=$rc)" "$(cat "$rt/log")"
rc=0; (cd "$rt" && : > log && RT="$rt" GUARD_RC=0 PATH="$rt/bin:$PATH" bash site.sh) || rc=$?
[ "$rc" = 0 ] && grep -qx "built build --release -p k2-daemon --bin k2-daemon" "$rt/log" && grep -qx ok "$rt/log" \
    && pass "and a passing guard builds" || fail "the form under if with a passing guard (rc=$rc)" "$(cat "$rt/log")"
# The other shape (the guard on the line before) does not stop there: why it is refused.
sed -i.bak 's/ \\$//; s/^        && cargo/    cargo/; s/ || exit 1$//' "$rt/site.sh" && rm -f "$rt/site.sh.bak"
rc=0; (cd "$rt" && : > log && RT="$rt" GUARD_RC=1 PATH="$rt/bin:$PATH" bash site.sh) || rc=$?
grep -q "^built " "$rt/log" && pass "(the line-before shape builds after a failing guard in that context: why it is refused)" \
    || fail "the line-before shape under if" "rc=$rc $(cat "$rt/log")"
t="$(tree debug)"
add "$t" 'cargo build -p k2-daemon --bin k2-daemon
cargo build --bin=k2-node'
out="$(bash "$t/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "a debug build (no --release) stays allowed, whatever its spelling" || fail "debug build" "$out"
t="$(tree message)"
add "$t" 'echo "build it: cargo build --release --bin k2-daemon"
grep -q "cargo build --release --bin k2-daemon" README.md || true'
out="$(bash "$t/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && pass "a message that only names a build is no build" || fail "message" "$out"

echo "RUSTC_BOOTSTRAP only in the guard's own resolution query:"
spell "an export before a release build" "RUSTC_BOOTSTRAP is set for a script that runs a release build" 'export RUSTC_BOOTSTRAP=1
cargo build --release -p k2-node --bin k2-node'
spell "an assignment of its own before a release build" "RUSTC_BOOTSTRAP is set for a script that runs a release build" 'RUSTC_BOOTSTRAP=1
cargo build --release -p k2-node --bin k2-node'
spell "inline on a release build" "runs cargo build with RUSTC_BOOTSTRAP: allowed only in the guard's own resolution query" 'RUSTC_BOOTSTRAP=1 cargo build --release -p k2-node --bin k2-node'
spell "through env on a cargo build" "runs cargo build with RUSTC_BOOTSTRAP" 'env RUSTC_BOOTSTRAP=1 cargo build -p k2-node "$@"'
t="$(tree bootstrap-yml)"
printf 'on: push\njobs:\n  b:\n    runs-on: ubuntu-latest\n    env:\n      RUSTC_BOOTSTRAP: 1\n    steps:\n      - run: cargo build --release -p k2-node --bin k2-node\n' > "$t/.github/workflows/new.yml"
git -C "$t" add .github/workflows/new.yml
refused "a workflow env key on a job that runs a release build" "RUSTC_BOOTSTRAP is set for a script that runs a release build" "$t"
t="$(tree bootstrap-guard)"
edit "$t" scripts/ci/pane-dep-guard.sh "s.replace('CARGO_CACHE_RUSTC_INFO=0 RUSTC_BOOTSTRAP=1 \\\\', 'CARGO_CACHE_RUSTC_INFO=0 RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zx \\\\')"
refused "the guard's own line changed" "is not the line this check names" "$t"
out="$(bash "$base/scripts/ci/pane-dep-guard.sh" calls 2>&1)" && [[ "$out" == *"RUSTC_BOOTSTRAP only in the guard's own resolution query"* ]] \
    && pass "the guard's own resolution query is the one allowed use" || fail "guard line" "$out"

echo ""
echo "pane-dep-guard-calls: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
