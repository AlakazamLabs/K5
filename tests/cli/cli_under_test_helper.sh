#!/usr/bin/env bash
# tests/cli/_cli_under_test.sh picks the program a CLI test runs
# (CLI_UNDER_TEST) and names the bash source (CLI_BASH_SOURCE). Checks:
# the default is this checkout's cli/k2; K5_CLI_UNDER_TEST overrides the
# program but never the source; an empty value counts as unset; a relative
# value is made absolute; a missing or non-executable program fails loudly.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
HELPER="$SCRIPT_DIR/_cli_under_test.sh"
BASH_CLI="$PROJECT_ROOT/cli/k2"

T="$(mktemp -d -t k2-cli-under-test-XXXXXX)"
T="$(cd "$T" && pwd)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }

# picked [VAR=value...]: source the helper in a clean bash and print
# "<CLI_UNDER_TEST>|<CLI_BASH_SOURCE>". Runs in $T.
picked() {
    (cd "$T" && env -u K5_CLI_UNDER_TEST -u K2_BRAND_DIR -u BRAND_CLI "$@" bash -c '
        set -euo pipefail
        . "$1"
        printf "%s|%s\n" "$CLI_UNDER_TEST" "$CLI_BASH_SOURCE"
    ' _ "$HELPER")
}
want() {
    local name="$1" got="$2" wanted="$3"
    [ "$got" = "$wanted" ] || die "$name: got '$got', wanted '$wanted'"
    pass=$((pass + 1))
}

printf '#!/bin/sh\necho "k2 0.0.0"\n' > "$T/stand-in"
chmod +x "$T/stand-in"
printf '#!/bin/sh\n' > "$T/not-executable"

want "default" "$(picked)" "$BASH_CLI|$BASH_CLI"
want "override" "$(picked K5_CLI_UNDER_TEST="$T/stand-in")" "$T/stand-in|$BASH_CLI"
want "empty counts as unset" "$(picked K5_CLI_UNDER_TEST=)" "$BASH_CLI|$BASH_CLI"
want "relative is made absolute" "$(picked K5_CLI_UNDER_TEST=stand-in)" "$T/stand-in|$BASH_CLI"

# fails <name> <message part> VAR=value: the helper exits 1 and says why,
# and the script stops there.
fails() {
    local name="$1" part="$2" rc=0 out
    shift 2
    out="$(picked "$@" 2>&1)" || rc=$?
    [ "$rc" = 1 ] || die "$name: exit $rc, wanted 1 (output: $out)"
    case "$out" in
        *"$part"*) ;;
        *) die "$name: the message does not say '$part': $out" ;;
    esac
    case "$out" in
        *"|"*) die "$name: the script went on after the failure: $out" ;;
    esac
    pass=$((pass + 1))
}
fails "missing program" "not an executable file: $T/no-such-k2" K5_CLI_UNDER_TEST="$T/no-such-k2"
fails "not executable" "not an executable file: $T/not-executable" K5_CLI_UNDER_TEST="$T/not-executable"
fails "a directory" "not an executable file: $T" K5_CLI_UNDER_TEST="$T"

# The brand: the program's own word, else K2_BRAND_DIR's, else k2.
brand() {
    (cd "$T" && env -u K5_CLI_UNDER_TEST -u K2_BRAND_DIR -u BRAND_CLI "$@" bash -c '
        set -euo pipefail
        . "$1"
        printf "%s|%s|%s\n" "$BRAND_CLI" "$BRAND_NAME" "$BRAND_HOME"
    ' _ "$HELPER")
}
printf '#!/bin/sh\n[ "$1" = --version ] && echo "k5 1.2.3"\n' > "$T/says-k5"
printf '#!/bin/sh\n[ "$1" = --version ] && echo "k2 1.2.3"\n' > "$T/says-k2"
chmod +x "$T/says-k5" "$T/says-k2"
want "brand, default" "$(brand)" "k2|K2|.k2"
want "brand, the program says k5" "$(brand K5_CLI_UNDER_TEST="$T/says-k5")" "k5|K5|.k5"
want "brand, the program's word wins" "$(brand K5_CLI_UNDER_TEST="$T/says-k2" K2_BRAND_DIR="$PROJECT_ROOT/brand/k5")" "k2|K2|.k2"
want "brand, K2_BRAND_DIR" "$(brand K2_BRAND_DIR="$PROJECT_ROOT/brand/k5")" "k5|K5|.k5"
fails "a brand that isn't ours" "is neither brand k2 nor k5" K2_BRAND_DIR="$T"
want "brand, not from the caller's BRAND_CLI" "$(brand BRAND_CLI=k5)" "k2|K2|.k2"
want "brand, the program's word over the caller's BRAND_CLI" "$(brand BRAND_CLI=k5 K5_CLI_UNDER_TEST="$T/says-k2")" "k2|K2|.k2"
printf '#!/bin/sh\n[ "$1" = --version ] && echo "k9 1.2.3"\n' > "$T/says-k9"
printf '#!/bin/sh\nexit 0\n' > "$T/silent"
chmod +x "$T/says-k9" "$T/silent"
fails "a program that names no brand of ours" "names neither brand k2 nor k5" K5_CLI_UNDER_TEST="$T/says-k9"
fails "a program that answers nothing" "names neither brand k2 nor k5" K5_CLI_UNDER_TEST="$T/silent"

# Brand k5's shell command: its own words, and the default program there.
shell="$(picked K2_BRAND_DIR="$PROJECT_ROOT/brand/k5" TMPDIR="$T")"
[ "${shell#*|}" = "$BASH_CLI" ] || die "brand k5: the source is still cli/k2, got $shell"
grep -qx '_K2_CLI_NAME=k5' "${shell%%|*}" && pass=$((pass + 1)) || die "brand k5's shell command isn't K5's copy"
# A shell given as the program: its own name says the brand.
want "brand, a shell program" "$(brand K5_CLI_UNDER_TEST="${shell%%|*}")" "k5|K5|.k5"

# The home as the programs name it: by the link when there is one.
shown() { env -u K5_CLI_UNDER_TEST -u BRAND_CLI K2_BRAND_DIR="$PROJECT_ROOT/brand/k5" bash -c 'set -euo pipefail; . "$1"; brand_shown_home "$2"' _ "$HELPER" "$1"; }
mkdir -p "$T/h/.k5"
want "home, no link" "$(shown "$T/h")" "$T/h/.k5"
ln -s .k5 "$T/h/.k2"
want "home, the link" "$(shown "$T/h")" "$T/h/.k2"

echo "cli_under_test_helper: $pass checks passed"
