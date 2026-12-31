#!/usr/bin/env bash
# scripts/lib/window-names.sh: the window's tests under the asked brand's
# names. In a scratch checkout with the real names script and the repo's own
# brands: the names the command sees, its exit code, the files put back
# however it ends (green, red, interrupted), what it refuses, and that a
# command which leaves the checkout changed fails. Never runs vitest or bun
# (a stand-in bunx). Needs node, git and python3. No skips.
#
# Run with: bash tests/packaging/window-names.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
pass=0; fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export TMPDIR="$tmp/t"
mkdir -p "$TMPDIR" "$tmp/bin"

co="$tmp/co"
LIB=src/renderer/lib
mkdir -p "$co/scripts/lib" "$co/scripts/ci" "$co/$LIB"
cp "$ROOT/scripts/lib/window-names.sh" "$co/scripts/lib/"
cp "$ROOT/scripts/ci/vitest.sh" "$co/scripts/ci/"
cp "$ROOT/scripts/brand-values.mjs" "$co/scripts/"
cp -R "$ROOT/brand" "$co/brand"
echo "notes" > "$co/WHATS_NEW.md"
echo "a" > "$co/tracked.txt"
printf 'ignored/\n' > "$co/.gitignore"
# The committed names are another brand's than the asked one, whichever the repo commits.
(cd "$co" && node scripts/brand-values.mjs renderer --brand brand/k2 >/dev/null)
git -C "$co" init -q
git -C "$co" add -A
git -C "$co" -c user.email=t@t -c user.name=t commit -q -m names
SHA="$(git -C "$co" rev-parse HEAD)"
sum() { cat "$co/$LIB/brand.generated.ts" "$co/$LIB/hosts.generated.ts" | cksum; }
SUM="$(sum)"

# The command: says what it sees, then does what $DO says.
cat > "$tmp/cmd.sh" <<'CMD'
#!/usr/bin/env bash
echo "SEES $(sed -n "s/^export const BRAND_ID: string = '\(.*\)'.*/\1/p" src/renderer/lib/brand.generated.ts) hosts=$(cksum < src/renderer/lib/hosts.generated.ts | cut -d' ' -f1) env=$K2_BRAND_DIR args=$*" >> "$LOG"
eval "${DO:-:}"
CMD
RC=0
run() { # <name> [env…]; the command's log in $tmp/log-<name>, the output in $tmp/out-<name>, the code in RC
    local name="$1"; shift
    : > "$tmp/log-$name"
    RC=0
    (cd "$tmp" && env LOG="$tmp/log-$name" PATH="$tmp/bin:$PATH" "$@" bash "$co/scripts/lib/window-names.sh" bash "$tmp/cmd.sh" one "two three") > "$tmp/out-$name" 2>&1 || RC=$?
}
as_before() { [ "$(sum)" = "$SUM" ] && [ -z "$(git -C "$co" status --porcelain --untracked-files=all)" ] && [ "$(git -C "$co" rev-parse HEAD)" = "$SHA" ]; }
no_copies() { [ -z "$(ls -A "$TMPDIR")" ]; }
ran() { [ -s "$tmp/log-$1" ]; }
reset() { git -C "$co" reset -q --hard "$SHA"; git -C "$co" clean -fdq; rm -rf "$TMPDIR"; mkdir -p "$TMPDIR"; }
show() { echo "rc=$RC log=[$(cat "$tmp/log-$1")] out=[$(cat "$tmp/out-$1")] tree=[$(git -C "$co" status --porcelain -uall)]"; }

K5HOSTS="$(cd "$co" && node scripts/brand-values.mjs hosts --print --brand brand/k5 | cksum | cut -d' ' -f1)"
run green K2_BRAND_DIR=brand/k5
[ "$RC" = 0 ] && grep -qx "SEES k5 hosts=$K5HOSTS env=brand/k5 args=one two three" "$tmp/log-green" && grep -qx "window names: k5" "$tmp/out-green" \
    && pass "the command runs from the checkout's root under the asked brand's names, both files, and it says which" || fail "green" "$(show green)"
as_before && no_copies && pass "green: the committed files are back, the checkout as it was, no copy left" || fail "green after" "$(show green) $(ls "$TMPDIR")"
run same K2_BRAND_DIR=brand/k2
[ "$RC" = 0 ] && grep -q "^SEES k2 " "$tmp/log-same" && as_before && pass "the committed brand asked for: the same way" || fail "same" "$(show same)"
run abs K2_BRAND_DIR="$co/brand/k5"
[ "$RC" = 0 ] && grep -q "^SEES k5 " "$tmp/log-abs" && as_before && pass "an absolute brand folder" || fail "abs" "$(show abs)"
run red K2_BRAND_DIR=brand/k5 DO='exit 7'
[ "$RC" = 7 ] && as_before && no_copies && pass "a red command: its own exit code, the files back" || fail "red" "$(show red)"

echo "what it refuses, before the command:"
refused() { [ "$RC" = 2 ] && ! ran "$1" && grep -q -- "$2" "$tmp/out-$1"; }
run nobrand
refused nobrand "K2_BRAND_DIR is not set" && as_before && pass "no brand named" || fail "nobrand" "$(show nobrand)"
run badbrand K2_BRAND_DIR=brand/none
refused badbrand "has no brand.toml" && as_before && pass "a brand folder that isn't there" || fail "badbrand" "$(show badbrand)"
RC=0; (K2_BRAND_DIR=brand/k5 bash "$co/scripts/lib/window-names.sh") > "$tmp/out-nocmd" 2>&1 || RC=$?
[ "$RC" = 2 ] && grep -q "no command given" "$tmp/out-nocmd" && pass "no command" || fail "nocmd" "rc=$RC $(cat "$tmp/out-nocmd")"
echo b >> "$co/tracked.txt"
run dirty K2_BRAND_DIR=brand/k5
refused dirty "^ M tracked.txt" && [ "$(sum)" = "$SUM" ] && pass "a changed file, named" || fail "dirty" "$(show dirty)"
reset; mkdir -p "$co/new/deep"; echo x > "$co/new/deep/file.ts"
run untracked K2_BRAND_DIR=brand/k5
refused untracked "^?? new/deep/file.ts" && [ -f "$co/new/deep/file.ts" ] && pass "an untracked file, named and left alone" || fail "untracked" "$(show untracked)"
reset; (cd "$co" && node scripts/brand-values.mjs renderer --brand brand/k5 >/dev/null)
run leftover K2_BRAND_DIR=brand/k5
refused leftover "git checkout -- $LIB/brand.generated.ts" && pass "a killed run's names left behind: refused, with the way back" || fail "leftover" "$(show leftover)"
reset; mv "$co/.git" "$tmp/git-away"
run nogit K2_BRAND_DIR=brand/k5
mv "$tmp/git-away" "$co/.git"
refused nogit "git can't read this checkout" && as_before && pass "a checkout git can't read" || fail "nogit" "$(show nogit)"
# A names script that writes nothing, committed, so that the checkout is clean.
printf '// writes nothing\n' > "$co/scripts/brand-values.mjs"
git -C "$co" -c user.email=t@t -c user.name=t commit -qam nothing
run wrong K2_BRAND_DIR=brand/k5
refused wrong "says it is 'k2', asked for was 'k5'" && [ "$(sum)" = "$SUM" ] && pass "names that aren't the asked brand's" || fail "wrong" "$(show wrong)"
reset

echo "a command that leaves the checkout changed fails, green or not:"
run leaves K2_BRAND_DIR=brand/k5 DO='echo z >> tracked.txt; mkdir -p made; echo x > made/by-a-test.ts'
[ "$RC" = 3 ] && grep -q "^ M tracked.txt" "$tmp/out-leaves" && grep -q "^?? made/by-a-test.ts" "$tmp/out-leaves" && [ "$(sum)" = "$SUM" ] \
    && pass "a changed and a new file, named; the names are back" || fail "leaves" "$(show leaves)"
reset
run commits K2_BRAND_DIR=brand/k5 DO='git -c user.email=t@t -c user.name=t commit -q --allow-empty -m x'
[ "$RC" = 3 ] && grep -q "the commit moved" "$tmp/out-commits" && pass "a moved commit" || fail "commits" "$(show commits)"
reset
run ownnames K2_BRAND_DIR=brand/k5 DO="rm $LIB/hosts.generated.ts; echo x > $LIB/brand.generated.ts"
[ "$RC" = 0 ] && as_before && pass "the two names files are put back, whatever the command did to them" || fail "ownnames" "$(show ownnames)"
run ignored K2_BRAND_DIR=brand/k5 DO='mkdir -p ignored; echo x > ignored/cache'
[ "$RC" = 0 ] && as_before && pass "a file git ignores is no change" || fail "ignored" "$(show ignored)"
reset; echo "more notes" >> "$co/WHATS_NEW.md"
run notes K2_BRAND_DIR=brand/k5
[ "$RC" = 0 ] && grep -q "^SEES k5" "$tmp/log-notes" && grep -q "WHATS_NEW.md is not committed" "$tmp/out-notes" && ! grep -q WHATS_NEW "$tmp/out-green" && [ "$(git -C "$co" status --porcelain)" = " M WHATS_NEW.md" ] && [ "$(sum)" = "$SUM" ] \
    && pass "release notes written but not committed: it runs, says so, and they stay" || fail "notes" "$(show notes)"
run notes2 K2_BRAND_DIR=brand/k5 DO='echo z >> WHATS_NEW.md'
[ "$RC" = 3 ] && grep -q "left WHATS_NEW.md changed" "$tmp/out-notes2" && pass "but a command that changes them fails" || fail "notes2" "$(show notes2)"
reset

echo "a rehearsal carries uncommitted files along:"
R=(--rehearsal)
re_run() { local name="$1"; shift; : > "$tmp/log-$name"; RC=0; (cd "$tmp" && env LOG="$tmp/log-$name" "$@" bash "$co/scripts/lib/window-names.sh" "${R[@]}" bash "$tmp/cmd.sh") > "$tmp/out-$name" 2>&1 || RC=$?; }
re_run rclean K2_BRAND_DIR=brand/k5
[ "$RC" = 0 ] && ! grep -q REHEARSAL "$tmp/out-rclean" && as_before && pass "a clean tree: as always" || fail "rclean" "$(show rclean)"
echo b >> "$co/tracked.txt"; mkdir -p "$co/new"; echo x > "$co/new/file.ts"; T0="$(git -C "$co" status --porcelain -uall)"
re_run rdirty K2_BRAND_DIR=brand/k5
[ "$RC" = 0 ] && grep -q "^SEES k5" "$tmp/log-rdirty" && grep -q "REHEARSAL: what is tested is NOT the commit" "$tmp/out-rdirty" && grep -q "^ M tracked.txt" "$tmp/out-rdirty" && grep -q "^?? new/file.ts" "$tmp/out-rdirty" \
    && [ "$(git -C "$co" status --porcelain -uall)" = "$T0" ] && [ "$(sum)" = "$SUM" ] && pass "changed and new files: it runs, loudly, and they stay" || fail "rdirty" "$(show rdirty)"
for f in tracked.txt new/file.ts; do
    re_run rmore K2_BRAND_DIR=brand/k5 DO="echo z >> $f"
    [ "$RC" = 3 ] && grep -q "don't hold what they held" "$tmp/out-rmore" && pass "a command that changes one of them again ($f) fails" || fail "rmore $f" "$(show rmore)"
done
re_run rnew K2_BRAND_DIR=brand/k5 DO='echo z > another.ts'
[ "$RC" = 3 ] && grep -q "^?? another.ts" "$tmp/out-rnew" && pass "so does one that makes a new one" || fail "rnew" "$(show rnew)"
reset; (cd "$co" && node scripts/brand-values.mjs renderer --brand brand/k5 >/dev/null)
re_run rnames K2_BRAND_DIR=brand/k5
refused rnames "the names files are changed here" && pass "changed names files: refused in a rehearsal too" || fail "rnames" "$(show rnames)"
reset

echo "interrupted: everything the command started is ended, then the files go back:"
# Its child ignores TERM, as a hanging test worker may: ended all the same.
cat > "$tmp/hang.sh" <<'HANG'
#!/usr/bin/env bash
bash -c 'trap "" TERM HUP INT; echo $$ > "$1"; while :; do sleep 0.2; done' _ "$PIDS.child" &
while [ ! -s "$PIDS.child" ]; do sleep 0.05; done
grep -q "'k5'" src/renderer/lib/brand.generated.ts && echo $$ > "$PIDS"
sleep 300
HANG
alive() { kill -0 "$1" 2>/dev/null && [ "$(ps -o stat= -p "$1" 2>/dev/null | cut -c1)" != Z ]; }
for sig in TERM INT HUP; do
    case "$sig" in TERM) want=143 ;; INT) want=130 ;; HUP) want=129 ;; esac
    export PIDS="$tmp/pids-$sig"
    set -m # a group of its own: in a script's plain background job INT is ignored
    K2_BRAND_DIR=brand/k5 bash "$co/scripts/lib/window-names.sh" bash "$tmp/hang.sh" > "$tmp/out-$sig" 2>&1 &
    w=$!
    set +m
    i=0; while [ ! -s "$PIDS" ] && [ "$i" -lt 300 ]; do sleep 0.1; i=$((i + 1)); done
    [ -s "$PIDS" ] || fail "$sig: the command never started" "$(cat "$tmp/out-$sig")"
    kill -"$sig" "$w"
    RC=0; wait "$w" || RC=$?
    [ "$RC" = "$want" ] && as_before && no_copies && ! alive "$(cat "$PIDS")" && ! alive "$(cat "$PIDS.child")" \
        && pass "$sig: exit $want, no process left, the files back" || fail "$sig" "rc=$RC $(cat "$tmp/out-$sig") tree=[$(git -C "$co" status --porcelain)]"
done
export PIDS="$tmp/pids-left"
run left K2_BRAND_DIR=brand/k5 DO='bash -c "echo \$\$ > $PIDS; sleep 300" & while [ ! -s "$PIDS" ]; do sleep 0.05; done'
[ "$RC" = 0 ] && ! alive "$(cat "$PIDS")" && as_before && pass "a process the command left running is ended too" || fail "left" "$(show left)"

echo "with the gate's own command (scripts/ci/vitest.sh, a stand-in bunx): the second try sees the same names:"
cat > "$tmp/bin/bunx" <<'SH'
#!/usr/bin/env bash
echo "VITEST $(sed -n "s/^export const BRAND_ID: string = '\(.*\)'.*/\1/p" src/renderer/lib/brand.generated.ts) $*" >> "$LOG"
out=""; for a in "$@"; do case "$a" in --outputFile.json=*) out="${a#--outputFile.json=}" ;; esac; done
[ -n "$out" ] || exit "${ALONE:-1}"
printf '{"testResults":[{"name":"%s/src/a.test.ts","status":"failed","assertionResults":[{"status":"failed","fullName":"t","failureMessages":["boom"]}]}]}' "$PWD" > "$out"
exit 1
SH
chmod +x "$tmp/bin/bunx"
for alone in 0 1; do
    : > "$tmp/log-try"; RC=0
    (cd "$co" && env PATH="$tmp/bin:$PATH" LOG="$tmp/log-try" ALONE="$alone" K2_BRAND_DIR=brand/k5 \
        bash scripts/lib/window-names.sh env K2_VITEST_RERUN_ONE=1 bash scripts/ci/vitest.sh --minWorkers=1) > "$tmp/out-try" 2>&1 || RC=$?
    [ "$RC" = "$alone" ] && [ "$(grep -c '^VITEST k5 ' "$tmp/log-try")" = 2 ] && [ "$(grep -c . "$tmp/log-try")" = 2 ] && as_before \
        && pass "one file red, alone $([ "$alone" = 0 ] && echo green || echo red): both runs as k5, exit $alone, the files back" || fail "second try ($alone)" "$(show try)"
done

echo ""
echo "window-names: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
