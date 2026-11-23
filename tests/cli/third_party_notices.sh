#!/usr/bin/env bash
# `k2 --third-party-notices`: the licences of the third-party code in the
# shipped programs, with no running daemon and no network.
#
# The bash CLI runs the daemon PROGRAM's own `k2-daemon
# --third-party-notices` and passes its output and exit status through.
# The k5 binary prints the copy it embeds. Each form (the bare flag and
# with extra words) runs two ways:
#   - a daemon program on PATH (a stub that prints
#     resources/third-party-notices.txt for --third-party-notices and
#     fails on anything else): both print that file byte for byte, exit 0,
#     nothing on stderr;
#   - no daemon program anywhere (PATH without one, a temp HOME): the
#     bash writes one line on stderr saying where the list is and exits 69;
#     the k5 binary still prints its copy and exits 0: scripts/cli-parity.sh
#     names that difference third-party-notices-daemon-missing.
# -h or --help after the flag prints the verb's help page and runs no
# program, both ways. Also: the bash finds the program inside a Mac app bundle beside the CLI
# it ships (Contents/Helpers/<x>.app/Contents/MacOS/k2-daemon) and in
# ~/.local/bin; and nothing is asked of a daemon or written under the K2
# home either way.
#
# Hermetic: env -i, a temp HOME, no K2_* but a dead port and a dummy
# token (and the no-port rows: none). Loud.
# Run with: bash tests/cli/third_party_notices.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
FILE="$ROOT/resources/third-party-notices.txt"
[ -f "$FILE" ] || { echo "FAIL: no $FILE" >&2; exit 1; }
IS_BINARY=""
[ "$CLI_UNDER_TEST" = "$CLI_BASH_SOURCE" ] || IS_BINARY=1

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-tpn-XXXXXX)"
# The exit status survives the clean-up. bash 3.2 hands this trap a 0
# after a set -u crash, so a run that stopped before its summary exits 1.
finished=0
trap 'rc=$?; rm -rf "$WORK"; [ "$rc" != 0 ] || [ "$finished" = 1 ] || rc=1; exit $rc' EXIT

# The stub daemon program.
STUB="$WORK/stub"
mkdir -p "$STUB"
cat >"$STUB/k2-daemon" <<EOF
#!/bin/sh
[ "\$*" = --third-party-notices ] || { echo "stub k2-daemon: \$*" >&2; exit 9; }
cat '$FILE'
EOF
chmod +x "$STUB/k2-daemon"

# This PATH with no k2-daemon on it: every program on it (the first of
# each name), linked into one folder, without k2-daemon.
NODAEMON="$WORK/nodaemon"
mkdir -p "$NODAEMON"
IFS=: read -r -a _dirs <<<"$PATH"
for d in "${_dirs[@]}"; do
    [ -d "$d" ] || continue
    for p in "$d"/*; do
        n="${p##*/}"
        [ "$n" != k2-daemon ] || continue
        [ -x "$p" ] && [ ! -d "$p" ] || continue
        [ -e "$NODAEMON/$n" ] || ln -s "$p" "$NODAEMON/$n"
    done
done
(PATH="$NODAEMON"; ! command -v k2-daemon >/dev/null 2>&1) || { echo "FAIL: k2-daemon is still on the PATH made without it" >&2; exit 1; }

# run <path> <home> <prog> <args...>: sets OUT (stdout file), ERR, RC.
run() {
    local path="$1" home="$2" prog="$3"; shift 3
    OUT="$WORK/out" ERR="$WORK/err"
    set +e
    env -i PATH="$path" HOME="$home" ${PORTS[@]+"${PORTS[@]}"} "$prog" "$@" >"$OUT" 2>"$ERR" </dev/null
    RC=$?
    set -e
}

expect_list() {
    local label="$1"
    [ "$RC" = 0 ] && ok "$label: exit 0" || bad "$label: exit $RC (want 0)"
    cmp -s "$OUT" "$FILE" && ok "$label: the list byte for byte" || bad "$label: stdout is not the list: $(head -c 200 "$OUT")"
    [ ! -s "$ERR" ] && ok "$label: nothing on stderr" || bad "$label: stderr: $(head -c 300 "$ERR")"
}

expect_where() {
    local label="$1"
    [ "$RC" = 69 ] && ok "$label: exit 69" || bad "$label: exit $RC (want 69)"
    [ ! -s "$OUT" ] && ok "$label: nothing on stdout" || bad "$label: stdout: $(head -c 200 "$OUT")"
    if [ "$(wc -l <"$ERR" | tr -d ' ')" = 1 ] && grep -q '^k2: no k2-daemon program was found here' "$ERR" \
        && grep -q 'k2-daemon --third-party-notices' "$ERR" && grep -q 'THIRD-PARTY-NOTICES.txt' "$ERR"; then
        ok "$label: one line saying where the list is"
    else
        bad "$label: stderr is not the where-to-find-it line: $(head -c 300 "$ERR")"
    fi
}

FORMS=("--third-party-notices" "--third-party-notices extra words")
for ports in dead none; do
    if [ "$ports" = dead ]; then PORTS=(K2_PORT=1 K2_HOOK_TOKEN=test-token); else PORTS=(); fi
    for form in "${FORMS[@]}"; do
        read -r -a words <<<"$form"
        H="$WORK/home-$ports"; mkdir -p "$H"
        run "$STUB:$NODAEMON" "$H" "$K2" "${words[@]}"
        expect_list "k2 $form, a daemon program on PATH, port $ports"
        run "$NODAEMON" "$H" "$K2" "${words[@]}"
        if [ -n "$IS_BINARY" ]; then
            # third-party-notices-daemon-missing (scripts/cli-parity.sh):
            # the binary needs no daemon program.
            expect_list "k2 $form, no daemon program, port $ports (the k5 binary: third-party-notices-daemon-missing)"
        else
            expect_where "k2 $form, no daemon program, port $ports"
        fi
        [ ! -e "$H/.k2" ] && ok "k2 $form, port $ports: nothing under the K2 home" || bad "k2 $form, port $ports: wrote under the K2 home"
    done
done
PORTS=(K2_PORT=1 K2_HOOK_TOKEN=test-token)

# -h or --help after the flag (before a bare --): the verb's help page
# (cli/text/help/third-party-notices.txt), exit 0, nothing on stderr, and
# no program run (the stub would print the list), with or without a daemon
# program. The k5 binary prints the same page (captured from the bash).
PAGE="$ROOT/cli/text/help/third-party-notices.txt"
expect_help() {
    local label="$1"
    [ "$RC" = 0 ] && ok "$label: exit 0" || bad "$label: exit $RC (want 0)"
    [ ! -s "$ERR" ] && ok "$label: nothing on stderr" || bad "$label: stderr: $(head -c 300 "$ERR")"
    if ! cmp -s "$OUT" "$FILE" && [ "$(wc -l <"$OUT")" = "$(wc -l <"$PAGE")" ] \
        && head -1 "$OUT" | grep -q ' --third-party-notices$' && tail -n +2 "$OUT" | cmp -s - <(tail -n +2 "$PAGE"); then
        ok "$label: the help page"
    else
        bad "$label: stdout is not the help page: $(head -c 300 "$OUT")"
    fi
}
for form in "--third-party-notices -h" "--third-party-notices --help" "--third-party-notices extra --help"; do
    read -r -a words <<<"$form"
    H="$WORK/home-help"; mkdir -p "$H"
    run "$STUB:$NODAEMON" "$H" "$K2" "${words[@]}"
    expect_help "k2 $form, a daemon program on PATH"
    run "$NODAEMON" "$H" "$K2" "${words[@]}"
    expect_help "k2 $form, no daemon program"
done

# Where the bash looks: a Mac app bundle beside the CLI it ships, and
# ~/.local/bin. The bash source only (a binary embeds its own copy).
if [ -z "$IS_BINARY" ]; then
    # The bash source where an app bundle ships it (Resources/_up_/cli/,
    # under its own name), found through a link to it.
    A="$WORK/App One.app/Contents"
    BUNDLED="$A/Resources/_up_/cli/$(basename "$CLI_BASH_SOURCE")"
    mkdir -p "$(dirname "$BUNDLED")" "$A/Helpers/X Daemon.app/Contents/MacOS"
    cp "$CLI_BASH_SOURCE" "$BUNDLED"
    cp "$STUB/k2-daemon" "$A/Helpers/X Daemon.app/Contents/MacOS/k2-daemon"
    ln -s "$BUNDLED" "$WORK/k2-link"
    H="$WORK/home-bundle"; mkdir -p "$H"
    run "$NODAEMON" "$H" bash "$WORK/k2-link" --third-party-notices
    expect_list "k2 --third-party-notices through a link into an app bundle"
    H="$WORK/home-local"; mkdir -p "$H/.local/bin"
    cp "$STUB/k2-daemon" "$H/.local/bin/k2-daemon"
    run "$NODAEMON" "$H" "$K2" --third-party-notices
    expect_list "k2 --third-party-notices with k2-daemon in ~/.local/bin"
fi

echo ""
finished=1
echo "third_party_notices: $pass passed, $fail failed ($([ -n "$IS_BINARY" ] && echo "the k5 binary" || echo "the bash CLI"))"
[ "$fail" = 0 ]
