#!/usr/bin/env bash
# The brand's copy of the shell names the same hosts as the brand's k5
# command, on every help page.
#
# The k5 command prints its pages with the brand's hosts (brand_text's
# rename at build: <x>.k5.dev, relay.k5.dev, https://k5.dev/dashboard in
# brand k5). The shell copy the brand ships (scripts/build-cli.sh --brand)
# renames the same hosts on the same pages (k2_brand::bridge::shell_hosts),
# so a person who falls through to the shell reads what the command says.
#
# For every help page the command prints (one form of each page in
# crates/k5-cli/src/help_native.txt and help_captured.txt, and every study
# page), both run with no server; each host under k2.dev the shell prints
# must not be one the command prints under the brand's own zone instead.
# In brand k2 the copy is cli/k2 byte for byte and the two name the same
# hosts.
#
# The k5 command is K5_CLI_UNDER_TEST, else the target folder's k5-cli; its
# --version must name the run's brand. No daemon; a temp HOME; nothing is
# sent (a closed port). Run with: K5_CLI_UNDER_TEST=<k5> bash
# tests/cli/shell_hosts_brand.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
# The brand, from the shared helper: the program under test's, else
# K2_BRAND_DIR's, else k2.
. "$ROOT/tests/cli/_cli_under_test.sh"
BRAND="$BRAND_CLI"
# The brand's k5 command: the program under test when one is set, else the
# one in the target folder (a run on the shell compares the shell with it).
if [ -n "${K5_CLI_UNDER_TEST:-}" ]; then CMD="$CLI_UNDER_TEST"; else CMD="${CARGO_TARGET_DIR:-$ROOT/target}/debug/k5-cli"; fi
[ -x "$CMD" ] || { echo "FAIL: no k5 command to compare with at $CMD: build k5-cli or set K5_CLI_UNDER_TEST" >&2; exit 1; }
said="$(env -i PATH="$PATH" HOME=/nonexistent "$CMD" --version 2>/dev/null </dev/null | head -n 1 | cut -d' ' -f1 || true)"
[ "$said" = "$BRAND" ] || { echo "FAIL: $CMD is brand '$said', and this run is brand $BRAND" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

WORK="$(mktemp -d -t k2-shell-hosts-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/home"

SHELL_COPY="$WORK/shell"
bash "$ROOT/scripts/build-cli.sh" --brand "$BRAND" --out "$SHELL_COPY" >/dev/null
pass=0
fail=0
ok() { pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

if [ "$BRAND" = k2 ]; then
    cmp -s "$SHELL_COPY" "$CLI_BASH_SOURCE" && ok || bad "brand k2's copy is not cli/k2 byte for byte"
fi

# One form of each page: native rows are argv|file|..., captured form rows
# F<tab>argv<tab>page.
python3 - "$ROOT" >"$WORK/forms" <<'PY'
import os, sys
root = sys.argv[1]
seen, forms = set(), []
for line in open(os.path.join(root, "crates/k5-cli/src/help_native.txt"), encoding="utf-8"):
    if line.startswith("#") or "|" not in line:
        continue
    argv, page = line.split("|")[:2]
    if ("n", page) not in seen:
        seen.add(("n", page)); forms.append(argv)
for line in open(os.path.join(root, "crates/k5-cli/src/help_captured.txt"), encoding="utf-8"):
    cols = line.rstrip("\n").split("\t")
    if cols[0] in ("F", "C", "M", "Z") and len(cols) >= 3 and ("c", cols[2]) not in seen:
        seen.add(("c", cols[2])); forms.append(cols[1])
for f in sorted(os.listdir(os.path.join(root, "cli/text/study"))):
    if f.endswith(".txt"):
        forms.append("study " + f[:-4])
print("\n".join(forms))
PY
[ "$(wc -l <"$WORK/forms")" -gt 100 ] || { echo "FAIL: fewer than 100 help forms read" >&2; exit 1; }

# run <program> <words...>: both streams, no server (port 1), a temp HOME;
# at most 20 s each where timeout is there (stock macOS has none).
LIMIT=()
if command -v timeout >/dev/null; then LIMIT=(timeout 20); fi
run() {
    local prog="$1"; shift
    env -i PATH="$PATH" HOME="$WORK/home" K2_PORT=1 K2_HOOK_TOKEN=x.y LC_ALL=C.UTF-8 \
        ${LIMIT[@]+"${LIMIT[@]}"} "$prog" "$@" </dev/null 2>&1 || true
}
hosts() { grep -oE '[A-Za-z0-9<>*{}_.-]*\.k[25]\.dev' | sort -u || true; }

compared=0
with_hosts=0
while IFS= read -r form; do
    # shellcheck disable=SC2086 # the form's words
    sh_out="$(run bash "$SHELL_COPY" $form)"
    # shellcheck disable=SC2086
    cmd_out="$(run "$CMD" $form)"
    compared=$((compared + 1))
    sh_hosts="$(printf '%s\n' "$sh_out" | hosts)"
    cmd_hosts="$(printf '%s\n' "$cmd_out" | hosts)"
    [ -n "$sh_hosts$cmd_hosts" ] && with_hosts=$((with_hosts + 1))
    if [ "$BRAND" = k2 ]; then
        [ "$sh_hosts" = "$cmd_hosts" ] && ok || bad "'$form': the shell names $(printf '%s' "$sh_hosts" | tr '\n' ' '), the command $(printf '%s' "$cmd_hosts" | tr '\n' ' ')"
        continue
    fi
    # Brand k5: a k2.dev host the shell prints where the command prints it
    # under k5.dev.
    wrong=""
    while IFS= read -r h; do
        [ -n "$h" ] || continue
        case "$h" in *.k2.dev) ;; *) continue ;; esac
        twin="${h%.k2.dev}.k5.dev"
        if grep -qxF -- "$twin" <<<"$cmd_hosts" && ! grep -qxF -- "$h" <<<"$cmd_hosts"; then
            wrong="$wrong $h"
        fi
    done <<<"$sh_hosts"
    [ -z "$wrong" ] && ok || bad "'$form': the shell prints$wrong where $BRAND prints the k5.dev host"
done <"$WORK/forms"

[ "$with_hosts" -gt 20 ] || bad "only $with_hosts of $compared forms name a host: the runs printed no pages"
echo "shell_hosts_brand ($BRAND): $compared forms compared, $with_hosts with hosts; $pass passed, $fail failed"
[ "$fail" -eq 0 ]
