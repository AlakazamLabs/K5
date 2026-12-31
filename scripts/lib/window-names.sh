#!/usr/bin/env bash
# Run the window's tests under the names of the brand that is asked for
# (K2_BRAND_DIR): writes that brand's src/renderer/lib/brand.generated.ts and
# hosts.generated.ts, runs the command, and puts the committed files back.
#
#   K2_BRAND_DIR=brand/k5 bash scripts/lib/window-names.sh [--rehearsal] <command> [arguments...]
#
# Run by the release's vitest gate (scripts/lib/release-gates.sh), in the
# checkout this script is in. The command runs from its root. It stops,
# without running the command,
#   - with no K2_BRAND_DIR: a release says which names it is tested under;
#   - in a checkout with any change or untracked file: what is tested is the
#     commit, and the tree could not be proven unchanged afterwards. One file
#     may differ, the release notes (WHATS_NEW.md): a release may start with
#     them written but not committed (release.sh). They too must be the same
#     afterwards. --rehearsal (release.sh --dry-run, which carries a checkout's
#     uncommitted files along) lets every change through but one to the two
#     names files, says loudly what it tests, and compares all of it afterwards;
#   - when the names written are not the asked brand's.
# The files are put back however the command ends, interrupted too (its whole
# process group is ended first, so nothing still reads or writes them). Then
# the checkout must be as it was: a command that leaves a change behind fails
# here, with the files' names, even when its tests passed.
#
# Exits as the command does. Its own: 2 = it was never run; 3 = the checkout is not as
# it was; 129/130/143 = interrupted. Bash 3.2 (macOS) is enough. On a compute
# node the git folder can't be written, so git takes no locks here.
# Tests: tests/packaging/window-names.sh.
set -euo pipefail
export GIT_OPTIONAL_LOCKS=0
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

FILES="src/renderer/lib/brand.generated.ts src/renderer/lib/hosts.generated.ts"
stop() { echo "window names: $1" >&2; exit 2; }

rehearsal=0
if [ "${1:-}" = --rehearsal ]; then rehearsal=1; shift; fi
[ $# -gt 0 ] || stop "no command given (usage: K2_BRAND_DIR=brand/<id> window-names.sh <command> [arguments...])"
[ -n "${K2_BRAND_DIR:-}" ] || stop "K2_BRAND_DIR is not set: say which brand's names the tests run under (K2_BRAND_DIR=brand/k5)"
[ -f "$K2_BRAND_DIR/brand.toml" ] || stop "K2_BRAND_DIR=$K2_BRAND_DIR has no brand.toml"
id="$(sed -n 's/^id *= *"\([^"]*\)".*/\1/p' "$K2_BRAND_DIR/brand.toml" | head -n 1)"
[ -n "$id" ] || stop "$K2_BRAND_DIR/brand.toml names no id"

head0="$(git rev-parse HEAD)" || stop "git can't read this checkout"
# Every change but the release notes'; =all names each new file, not only its folder.
changes() {
    local all
    all="$(git status --porcelain --untracked-files=all)" || return 1
    printf '%s\n' "$all" | sed -E '/^$/d; /^(M | M|MM) WHATS_NEW\.md$/d'
}
# What the changed and the new files hold: git's status names them the same before and after.
content() { git diff --binary HEAD | cksum && git ls-files -z --others --exclude-standard | xargs -0 cksum /dev/null 2>&1; }
notes() { git diff HEAD -- WHATS_NEW.md; }
tree="$(changes)" || stop "git can't read this checkout"
notes0="$(notes)" || stop "git can't read this checkout"
content0="$(content)" || stop "git can't read this checkout"
if [ "$rehearsal" = 1 ] && [ -n "$tree" ]; then
    # shellcheck disable=SC2086
    [ -z "$(git status --porcelain -- $FILES)" ] || stop "the names files are changed here: git checkout -- $FILES"
    echo "window names: REHEARSAL: what is tested is NOT the commit ${head0:0:12} but these uncommitted files with it (a real release refuses them):"
    printf '%s\n' "$tree" | head -n 20
    [ "$(printf '%s\n' "$tree" | wc -l)" -le 20 ] || echo "  ... $(printf '%s\n' "$tree" | wc -l | tr -d ' ') in all"
elif [ -n "$tree" ]; then
    printf '%s\n' "$tree" | head -n 20 >&2
    stop "this checkout is not clean (above), and the tests run on the commit. (Only the two *.generated.ts files? An earlier run was killed: git checkout -- $FILES)"
fi

keep="$(mktemp -d "${TMPDIR:-/tmp}/k2-window-names.XXXXXX")"
child=""

# End the command's whole process group: TERM, then KILL after ~10 s.
end_group() {
    [ -n "$child" ] && kill -0 -- "-$child" 2>/dev/null || return 0
    kill -TERM -- "-$child" 2>/dev/null || true
    local i=0
    while [ "$i" -lt 50 ] && kill -0 -- "-$child" 2>/dev/null; do sleep 0.2; i=$((i + 1)); done
    kill -KILL -- "-$child" 2>/dev/null || true
}

put_back() {
    local f bad=0
    for f in $FILES; do
        [ -f "$keep/${f##*/}" ] || continue
        cmp -s "$keep/${f##*/}" "$f" && continue
        cp "$keep/${f##*/}" "$f" && cmp -s "$keep/${f##*/}" "$f" || { echo "window names: could not put $f back" >&2; bad=1; }
    done
    return "$bad"
}

finish() {
    local rc=$? now
    trap - EXIT
    trap '' HUP INT TERM
    end_group
    put_back || rc=3
    if ! now="$(changes)"; then
        echo "window names: git can't read this checkout any more, so nothing shows that it is as it was" >&2
        rc=3
    elif [ "$now" != "$tree" ]; then
        printf '%s\n' "$now" | head -n 20 >&2
        echo "window names: the command left this checkout changed (above)" >&2
        rc=3
    fi
    if [ "$(notes 2>/dev/null)" != "$notes0" ]; then
        echo "window names: the command left WHATS_NEW.md changed" >&2
        rc=3
    elif [ "$(content 2>/dev/null)" != "$content0" ]; then
        echo "window names: the files that differ from the commit don't hold what they held before the command" >&2
        rc=3
    fi
    if [ "$(git rev-parse HEAD 2>/dev/null)" != "$head0" ]; then
        echo "window names: the commit moved while the command ran" >&2
        rc=3
    fi
    # Its copies stay when the checkout isn't as it was.
    if [ "$rc" = 3 ]; then echo "window names: the committed files are kept in $keep" >&2; else rm -rf "$keep"; fi
    exit "$rc"
}

for f in $FILES; do cp "$f" "$keep/${f##*/}" || { rm -rf "$keep"; stop "can't read $f"; }; done
trap finish EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

node scripts/brand-values.mjs renderer >/dev/null || stop "could not write $id's names"
node scripts/brand-values.mjs renderer --check >/dev/null || stop "the names written are not $K2_BRAND_DIR's"
got="$(sed -n "s/^export const BRAND_ID: string = '\([^']*\)'.*/\1/p" src/renderer/lib/brand.generated.ts)"
[ "$got" = "$id" ] || stop "the window says it is '$got', asked for was '$id'"
echo "window names: $id"
[ -z "$notes0" ] || echo "window names: WHATS_NEW.md is not committed as it stands here; it must be the same afterwards"

# A process group of its own (set -m), so that an interruption ends all of it.
set -m
"$@" </dev/null &
child=$!
set +m
rc=0
wait "$child" || rc=$?
exit "$rc"
