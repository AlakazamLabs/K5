#!/usr/bin/env bash
# The shell CLI's two files in a workspace's own .k2, the Thread markdown
# hint's count (.thread-md-nudge, prelude.sh's _thread_md_nudge) and zen's
# once-per-workspace marker (.garden-changes-hint, zen-retired.sh's
# _zen_garden_changes_hint), go through _ws_dot_file: no link is followed
# on the way. The workspace is the agent's to write, so each form a planted
# name can take is tried, and each must leave everything outside the
# workspace as it was, make no file, and print no hint:
#   dot-link   .k2 itself a link to another folder: for the count, one
#              with a file under the name (unchanged afterwards); for the
#              marker, an empty one (no marker made there)
#   link       the name a link to somebody else's file
#   dangling   the name a link to nothing
#   hard       the name a hard link to somebody else's file (unchanged
#              afterwards: never emptied before the check)
#   fifo       the name a pipe (never waited on: under a timeout)
#   dir        a folder under the name
# And a plain file still counts (and a first marker is still made).
# No daemon: the functions are read out of cli/k2 and run on their own.
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"
command -v python3 >/dev/null || { echo "FAIL: python3 not found" >&2; exit 1; }
# timeout(1) without coreutils (a Mac): exit 124 when the command runs past
# its seconds, as timeout(1) does, its whole process group ended (a Python
# stuck on a pipe holds the output open otherwise).
TO=(python3 -I -c 'import os, signal, subprocess, sys
p = subprocess.Popen(sys.argv[2:], start_new_session=True)
try:
    sys.exit(p.wait(timeout=float(sys.argv[1])))
except subprocess.TimeoutExpired:
    os.killpg(p.pid, signal.SIGKILL)
    sys.exit(124)')

fns="$(sed -n '/^_ws_dot_dir()/,/^}/p; /^_ws_dot_file()/,/^}/p; /^_thread_md_nudge()/,/^}/p; /^_zen_garden_changes_hint()/,/^}/p' "$K2_CLI")"
for f in _ws_dot_dir _ws_dot_file _thread_md_nudge _zen_garden_changes_hint; do
    grep -q "^$f()" <<<"$fns" || { echo "FAIL: no $f in cli/k2" >&2; exit 1; }
done

T="$(cd "$(mktemp -d -t k2-ws-dot-file-XXXXXX)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1"; fail=$((fail + 1)); }

THEIRS_TEXT="the person's own"

# run_hint NAME WS: the hint's function for NAME in workspace WS, in a
# child bash with the functions, under a timeout; prints what it printed.
run_hint() {
    local which="$1" ws="$2"
    local call=_thread_md_nudge
    [ "$which" = .garden-changes-hint ] && call=_zen_garden_changes_hint
    HOME="$T/home" K2_HOME="$T/home/.k2" K2_PROJECT_PATH="$ws" PROJECT="$ws" \
        "${TO[@]}" 10 bash -c "$fns"$'\n'"$call" 2>&1
}

# plant FORM NAME BASE: a workspace BASE/ws with .k2 and the form under
# NAME; somebody else's file at BASE/theirs.txt.
plant() {
    local form="$1" name="$2" b="$3"
    mkdir -p "$b/ws/.k2" "$T/home"
    printf '%s\n' "$THEIRS_TEXT" > "$b/theirs.txt"
    case "$form" in
        link) ln -s "$b/theirs.txt" "$b/ws/.k2/$name" ;;
        dangling) ln -s "$b/not-there.txt" "$b/ws/.k2/$name" ;;
        hard) ln "$b/theirs.txt" "$b/ws/.k2/$name" ;;
        fifo) mkfifo "$b/ws/.k2/$name" ;;
        dir) mkdir "$b/ws/.k2/$name" ;;
        dot-link)
            # The count: a file of somebody else's under the name there (it
            # must stay as it is). The marker: nothing there (none may be
            # made in a folder outside the workspace).
            mkdir -p "$b/elsewhere"
            [ "$name" = .garden-changes-hint ] || printf '%s\n' "$THEIRS_TEXT" > "$b/elsewhere/$name"
            rmdir "$b/ws/.k2"
            ln -s "$b/elsewhere" "$b/ws/.k2"
            ;;
    esac
}

for name in .thread-md-nudge .garden-changes-hint; do
    echo "== $name =="
    b="$T/plain$name"; plant plain "$name" "$b"
    rc=0; out="$(run_hint "$name" "$b/ws")" || rc=$?
    case "$name" in
        .thread-md-nudge) want="1" ;;
        *) want="0.46.3" ;;
    esac
    if [ "$rc" = 0 ] && [ "$(tr -d '[:space:]' < "$b/ws/.k2/$name")" = "$want" ] && [ -n "$out" ]; then
        ok "$name plain: written, the hint printed"
    else bad "$name plain: rc=$rc file=$(cat "$b/ws/.k2/$name" 2>&1) out=$out"; fi

    for form in dot-link link dangling hard fifo dir; do
        b="$T/$form$name"; plant "$form" "$name" "$b"
        rc=0; out="$(run_hint "$name" "$b/ws")" || rc=$?
        why=""
        [ "$rc" = 124 ] && why="$why it hung;"
        [ "$rc" = 0 ] || [ "$rc" = 124 ] || why="$why exit $rc;"
        [ -z "$out" ] || why="$why printed $(printf %q "$out");"
        [ "$(cat "$b/theirs.txt")" = "$THEIRS_TEXT" ] || why="$why somebody else's file changed;"
        [ ! -e "$b/not-there.txt" ] || why="$why a dangling link made a file;"
        if [ "$form" = dot-link ] && [ "$name" = .garden-changes-hint ] && [ -e "$b/elsewhere/$name" ]; then why="$why a marker was made in the linked folder;"; fi
        if [ "$form" = dot-link ] && [ "$name" != .garden-changes-hint ] && [ "$(cat "$b/elsewhere/$name")" != "$THEIRS_TEXT" ]; then why="$why the linked folder's file changed;"; fi
        if [ -z "$why" ]; then ok "$name $form: left as it is, no hint"; else bad "$name $form:$why"; fi
    done
done

echo
echo "ws_dot_file_links: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
