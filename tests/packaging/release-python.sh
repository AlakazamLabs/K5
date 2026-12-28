#!/usr/bin/env bash
# scripts/lib/release-python.sh: release.sh stops at its very start on a
# python3 without tomllib, or takes a newer one it finds. No network; a
# stand-in python3 plays macOS's 3.9.
#
# Run with: bash tests/packaging/release-python.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/release-python.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
pass=0 fail=0
check() { if eval "$1"; then pass=$((pass + 1)); echo "  PASS: $2"; else fail=$((fail + 1)); echo "  FAIL: $2" >&2; printf '%s\n' "${3:-}" | sed 's/^/        /' >&2; fi; }

mkdir -p "$tmp/t" "$tmp/old" "$tmp/new" "$tmp/older"
for d in old older; do
    printf '#!/bin/sh\n[ "$1" = --version ] && { echo "Python 3.9.6"; exit 0; }\nexit 1\n' > "$tmp/$d/python3"
done
printf '#!/bin/sh\n[ "$1" = --version ] && echo "Python 3.12.9"\nexit 0\n' > "$tmp/new/python3"
chmod +x "$tmp"/*/python3
mkdir -p "$tmp/fine"; cp "$tmp/new/python3" "$tmp/fine/"
printf 'x\n' > "$tmp/new/git"; chmod +x "$tmp/new/git"   # something installed beside it
run() { # <PATH's first folder> <args…>: "<exit>|<python3 taken>|<what it said>"
    local first="$1"; shift
    PATH="$first:$PATH" TMPDIR="$tmp/t" bash -c 'set -euo pipefail; source "$1"; shift; rc=0; k2_release_python ${1+"$@"} 2>"$0" || rc=$?
        at="$(command -v python3)"; [ ! -L "$at" ] || at="link to $(readlink "$at")"
        case "$(command -v git)" in */new/git) at="$at AND ITS GIT" ;; esac
        echo "$rc|$at|$(cat "$0")"; [ -z "${K2_RELEASE_PYTHON_AT:-}" ] || ls "$K2_RELEASE_PYTHON_AT" > "$0.ls"
        k2_release_python_done; k2_release_python_done' "$tmp/said" "$ROOT/scripts/lib/release-python.sh" "$@"
}
got="$(run "$tmp/fine" "$tmp/older")"
check '[ "$got" = "0|$tmp/fine/python3|" ]' "a python3 with tomllib: nothing happens" "$got"
got="$(run "$tmp/old" "$tmp/older" "$tmp/none" "$tmp/new")"
check '[[ "$got" = "0|link to $tmp/new/python3|"*"3.12.9"*"3.9.6"* ]] && [ "$(cat "$tmp/said.ls")" = python3 ]' "an old one: a link to the first newer one goes first on PATH, nothing from beside it, and it says so" "$got"
check '[ -z "$(ls -A "$tmp/t")" ]' "the link's folder is gone afterwards" "$(ls -A "$tmp/t")"
got="$(run "$tmp/old" "$tmp/older" "$tmp/none")"
check '[[ "$got" = "1|$tmp/old/python3|FATAL: "*"3.11"*"Python 3.9.6"*"brew install python@3.12" ]] && [ "$(wc -l < "$tmp/said")" -eq 1 ]' "none: one line with the version found and where to get one, exit 1" "$got"

# No folders given: the fixed list, empty at the start (set -u; bash 3.2 calls
# "\$@" with nothing in it unbound, and macOS runs this with that bash).
got="$(HOME="$tmp/no-home" run "$tmp/old")"
check '[[ "$got" = "0|link to /"*"for this run"* || "$got" = "1|$tmp/old/python3|FATAL: "*"3.9.6"* ]]' "no folders given: the fixed list is looked through, under set -u" "$got"
check '! sed "s/\${1+\"\$@\"}//g; s/^ *#.*//" "$ROOT/scripts/lib/release-python.sh" | grep -q "\"\$@\""' "no bare \"\$@\" in it (bash 3.2)"
check '[ "$(grep -c "^ *trap .*EXIT$" "$ROOT/scripts/release.sh")" = "$(grep "^ *trap .*EXIT$" "$ROOT/scripts/release.sh" | grep -cE "k2_release_python_done|k2_arch_gate_on_exit")" ]' "every EXIT trap of release.sh removes it"

# release.sh asks before its lock, its timings file and everything after.
check 'python3 -I - "$ROOT/scripts/release.sh" <<PY
import sys
s = open(sys.argv[1]).read()
at = lambda t: s.index("\n" + t)
assert at("k2_release_python || exit 1") < min(at("k2rc_release_preflight"), at("_rt_init "), at("source \"\$(cd \"\$(dirname \"\$0\")\" && pwd)/release-lock.sh\""))
PY' "release.sh: asked before the lock and every step"

echo "release-python: $pass passed, $fail failed"
[ "$fail" = 0 ]
