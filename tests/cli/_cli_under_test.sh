# Which k2 a CLI test runs, and where the bash source lives.
#
# The bash CLI (cli/k2) is being replaced by a Rust binary, one family of
# verbs at a time. The tests in tests/cli are the parity contract: a test
# that runs the CLI should run the same way against either. So it takes the
# program from here instead of naming cli/k2 itself.
#
#   CLI_UNDER_TEST   the program to run: K5_CLI_UNDER_TEST when it is set
#                    and not empty (an empty value counts as unset), else
#                    this checkout's cli/k2.
#   CLI_BASH_SOURCE  this checkout's cli/k2, always. For a test that reads
#                    the bash itself (bash -n, grep or sed on the file). A
#                    binary can't stand in for that.
#   cli_page FILE    a cli/text page as both CLIs print it in the default
#                    brand: its {company}, {login}, {contact_email} and
#                    {repo} slots filled with ours, as scripts/build-cli.sh
#                    and the k5 build fill them
#                    (scripts/brand/page_slots.py). A test that compares
#                    what a CLI prints with a page reads the page this way.
#
#   cli_publish_port
#                    for a test whose stand-in server is named with K2_PORT
#                    alone: from here CLI_UNDER_TEST first writes that port to
#                    the home's heartbeat.port, as a real server does when it
#                    starts (a port nobody published isn't this computer's
#                    server, and gets no owner token), unless the test wrote one.
#                    Call it right after sourcing this file.
#
# Both are absolute paths. A relative K5_CLI_UNDER_TEST is taken from the
# current directory. Exits 1 with a message when the program is not an
# executable file or the bash source is missing.
#
# Usage (bash, after set -euo pipefail):
#   . "$SCRIPT_DIR/_cli_under_test.sh"
#   K2_CLI="$CLI_UNDER_TEST"

_cut_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CLI_BASH_SOURCE="$_cut_root/cli/k2"
if [ ! -f "$CLI_BASH_SOURCE" ]; then
    echo "FAIL: the bash CLI source is missing: $CLI_BASH_SOURCE" >&2
    exit 1
fi

if [ -n "${K5_CLI_UNDER_TEST:-}" ]; then
    case "$K5_CLI_UNDER_TEST" in
        /*) _cut_prog="$K5_CLI_UNDER_TEST" ;;
        *) _cut_prog="$PWD/$K5_CLI_UNDER_TEST" ;;
    esac
else
    _cut_prog="$CLI_BASH_SOURCE"
fi
if [ ! -f "$_cut_prog" ] || [ ! -x "$_cut_prog" ]; then
    echo "FAIL: the CLI under test is not an executable file: $_cut_prog" >&2
    exit 1
fi
CLI_UNDER_TEST="$_cut_prog"
CLI_PAGE_SLOTS="$_cut_root/scripts/brand/page_slots.py"
# The python3 on PATH now, before a test puts its stubs first.
CLI_PAGE_PYTHON="$(command -v python3 || true)"
unset _cut_root _cut_prog

cli_page() {
    if grep -qF -e '{company}' -e '{login}' -e '{contact_email}' -e '{repo}' -e '{downloads}' -e '{k5_cli_' "$1"; then
        [ -n "$CLI_PAGE_PYTHON" ] || { echo "FAIL: cli_page needs python3 for $1" >&2; return 1; }
        "$CLI_PAGE_PYTHON" "$CLI_PAGE_SLOTS" < "$1"
    else
        cat "$1"
    fi
}

cli_publish_port() {
    local dir f tmp
    dir="${TMPDIR:-/tmp}/k2-cli-publishing-port.$(id -u)"
    mkdir -p -m 700 "$dir"
    [ -d "$dir" ] && [ ! -L "$dir" ] && [ -O "$dir" ] || { echo "FAIL: cli_publish_port: $dir isn't this user's" >&2; exit 1; }
    f="$dir/$(printf '%s' "$CLI_UNDER_TEST" | cksum | tr ' ' '-')"
    tmp="$f.$$"
    {
        printf '#!/bin/bash\n_prog=%q\n' "$CLI_UNDER_TEST"
        cat <<'PUBLISH'
_home="${K2_HOME:-${HOME:-/nonexistent}/.k2}"
_port="${K5_PORT:-${K2_PORT:-${K2SO_PORT:-}}}"
if [ -n "$_port" ] && [ -d "$_home" ] && { [ -s "$_home/heartbeat.token" ] || [ -s "$_home/daemon.token" ]; } \
    && { [ ! -e "$_home/heartbeat.port" ] || [ -e "$_home/.test-published-port" ]; }; then
    printf '%s\n' "$_port" >"$_home/heartbeat.port"
    : >"$_home/.test-published-port"
fi
exec "$_prog" "$@"
PUBLISH
    } >"$tmp"
    chmod 700 "$tmp"; mv -f "$tmp" "$f"
    CLI_UNDER_TEST="$f"
}
