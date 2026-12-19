#!/usr/bin/env bash
# On Windows (Git Bash) python3 is a function that pipes the Python through
# `tr`. The header lines a command hands that Python (_K5_PY_HEADERS) can
# hold a session's passport and the owner token, so `tr` must not get them.
# Any Unix machine: a `uname` that says MINGW and a `tr` that notes its
# environment.
#
# bash-only: the k5 program has no Python of its own; the parity gate skips
# it for the binary.
# Run with: bash tests/cli/windows_python_headers_tr.sh
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"
K2="$CLI_BASH_SOURCE"
WORK="$(mktemp -d /tmp/k2wintr-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
real_tr="$(command -v tr)"
mkdir -p "$WORK/bin"
printf '#!/bin/sh\necho MINGW64_NT-10.0\n' >"$WORK/bin/uname"
printf '#!/bin/sh\nif env | grep -q "^_K5_PY_HEADERS="; then echo leak >>"%s"; fi\necho ran >>"%s"\nexec "%s" "$@"\n' "$WORK/leak" "$WORK/ran" "$real_tr" >"$WORK/bin/tr"
chmod +x "$WORK/bin/uname" "$WORK/bin/tr"
# The branch that makes the function, from the program itself.
block="$(awk '/^_K2_WINDOWS=""/,/^esac/' "$K2")"
case "$block" in *'python3() {'*) ;; *) echo "FAIL: the Windows python3 branch is not where this test reads it" >&2; exit 1 ;; esac
got="$(PATH="$WORK/bin:$PATH"; eval "$block"; _K5_PY_HEADERS="X-K2-Py-Badge: secret" python3 -c 'import os; print(os.environ["_K5_PY_HEADERS"] + "\r")')"
[ "$got" = "X-K2-Py-Badge: secret" ] || { echo "FAIL: the Python must still get the lines, without CR: $(printf %q "$got")" >&2; exit 1; }
[ -s "$WORK/ran" ] || { echo "FAIL: the stand-in tr never ran" >&2; exit 1; }
[ ! -e "$WORK/leak" ] || { echo "FAIL: tr got the header lines" >&2; exit 1; }
echo "PASS: tr never sees the Python's header lines"
