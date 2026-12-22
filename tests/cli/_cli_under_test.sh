# Which k2 a CLI test runs, and where the bash source lives.
#
# The bash CLI (cli/k2) is being replaced by a Rust binary, one family of
# verbs at a time. The tests in tests/cli are the parity contract: a test
# that runs the CLI should run the same way against either. So it takes the
# program from here instead of naming cli/k2 itself.
#
#   CLI_UNDER_TEST   the program to run: K5_CLI_UNDER_TEST when it is set
#                    and not empty (an empty value counts as unset), else
#                    the brand's shell command (cli_brand_shell).
#   CLI_BASH_SOURCE  this checkout's cli/k2, always. For a test that reads
#                    the bash itself (bash -n, grep or sed on the file). A
#                    binary can't stand in for that.
#   cli_page FILE    a cli/text page as both CLIs print it in the brand under
#                    test: its {company}, {login}, {contact_email} and
#                    {repo} slots filled, as scripts/build-cli.sh and the k5
#                    build fill them (scripts/brand/page_slots.py), and
#                    outside brand k2 the brand's words
#                    (scripts/brand/shell_words.py) and its zone for ours
#                    (the binary's pages name the brand's hosts). A test that compares
#                    what a CLI prints with a page reads the page this way.
#
# The brand under test, so one script runs in every brand of ours. It is the
# program's own (the first word of its --version, or a shell's _K2_CLI_NAME). With no K5_CLI_UNDER_TEST it
# is the one K2_BRAND_DIR names, as for a build, else k2.
#   BRAND_CLI        the command people type: k2 or k5
#   BRAND_NAME       the product in the text: K2 or K5
#   BRAND_HOME       the home folder's name in a user's home: .k2 or .k5. For
#                    a home the test makes itself. A workspace's own folder is
#                    .k2 in both.
#   BRAND_ZONE       the zone its servers' names are under: k2.dev or k5.dev
#   BRAND_AGENT      its launch agent on a Mac: dev.k2.daemon or dev.k5.daemon
#   BRAND_DOWNLOADS  where its releases' files are ([feeds] downloads)
#   BRAND_DAEMON_FEED
#                    its daemon's manifest ([feeds] daemon)
#   brand_mark       prints the brand mark a daemon of the brand carries
#                    (crates/k2-brand/src/mark.rs): K5's install takes a
#                    daemon only with its own. A test's stand-in daemon
#                    carries it on a line after its own words.
#   brand_shown_home HOME
#                    that home as the programs name it. A K5 server links
#                    ~/.k2 to its ~/.k5 and names it by the link.
#   cli_brand_shell  prints the path of the brand's shell command: cli/k2, or
#                    another brand's copy as scripts/build-cli.sh --brand
#                    writes it.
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
    _cut_prog=""
fi
if [ -n "$_cut_prog" ] && { [ ! -f "$_cut_prog" ] || [ ! -x "$_cut_prog" ]; }; then
    echo "FAIL: the CLI under test is not an executable file: $_cut_prog" >&2
    exit 1
fi

# The brand comes from the program under test, else K2_BRAND_DIR, else it
# is k2: never from a BRAND_CLI the caller's environment already holds.
BRAND_CLI=""
if [ -n "$_cut_prog" ]; then
    # No home and none of the session's settings: --version reads neither.
    BRAND_CLI="$(env -i PATH="$PATH" HOME=/nonexistent "$_cut_prog" --version 2>/dev/null </dev/null | head -n 1 | cut -d' ' -f1 || true)"
    # A shell script asks the server for its version: its own name says it.
    case "$BRAND_CLI" in k2|k5) ;; *) BRAND_CLI="$(sed -n 's/^_K2_CLI_NAME=\([a-z0-9]*\)$/\1/p' "$_cut_prog" 2>/dev/null | head -n 1 || true)" ;; esac
    case "$BRAND_CLI" in k2|k5) ;; *) echo "FAIL: the CLI under test names neither brand k2 nor k5 (its --version, or its _K2_CLI_NAME= line): $_cut_prog" >&2; exit 1 ;; esac
elif [ -n "${K2_BRAND_DIR:-}" ]; then
    case "$K2_BRAND_DIR" in /*) BRAND_CLI="$K2_BRAND_DIR" ;; *) BRAND_CLI="$_cut_root/$K2_BRAND_DIR" ;; esac
    BRAND_CLI="$(sed -n 's/^id = "\([a-z0-9-]*\)"$/\1/p' "$BRAND_CLI/brand.toml" 2>/dev/null || true)"
    case "$BRAND_CLI" in k2|k5) ;; *) echo "FAIL: K2_BRAND_DIR=$K2_BRAND_DIR is neither brand k2 nor k5" >&2; exit 1 ;; esac
fi
case "${BRAND_CLI:-}" in
    k5) BRAND_NAME=K5 BRAND_HOME=.k5 BRAND_ZONE=k5.dev BRAND_AGENT=dev.k5.daemon ;;
    k2|"") BRAND_CLI=k2 BRAND_NAME=K2 BRAND_HOME=.k2 BRAND_ZONE=k2.dev BRAND_AGENT=dev.k2.daemon ;;
esac
_cut_feed() { sed -n '/^\[feeds\]/,/^\[/s/^'"$1"' = "\(.*\)"$/\1/p' "$_cut_root/brand/$BRAND_CLI/brand.toml"; }
BRAND_DOWNLOADS="$(_cut_feed downloads)"
BRAND_DAEMON_FEED="$(_cut_feed daemon)"
[ -n "$BRAND_DOWNLOADS" ] && [ -n "$BRAND_DAEMON_FEED" ] || { echo "FAIL: no [feeds] downloads and daemon in brand/$BRAND_CLI/brand.toml" >&2; exit 1; }
unset -f _cut_feed
# A stub written in Python answers in the brand's words too.
export BRAND_CLI BRAND_NAME BRAND_HOME BRAND_ZONE BRAND_AGENT
_CUT_ROOT="$_cut_root"

cli_brand_shell() {
    local dir f tmp
    if [ "$BRAND_CLI" = k2 ]; then printf '%s\n' "$CLI_BASH_SOURCE"; return 0; fi
    dir="${TMPDIR:-/tmp}/k2-cli-brand-shell.$(id -u)"
    mkdir -p -m 700 "$dir"
    [ -d "$dir" ] && [ ! -L "$dir" ] && [ -O "$dir" ] || { echo "FAIL: cli_brand_shell: $dir isn't this user's" >&2; return 1; }
    f="$dir/$BRAND_CLI-$(cat "$CLI_BASH_SOURCE" "$_CUT_ROOT/brand/$BRAND_CLI/brand.toml" "$_CUT_ROOT"/scripts/brand/*.py "$_CUT_ROOT/scripts/build-cli.sh" | cksum | tr ' ' '-')"
    if [ ! -x "$f" ]; then
        tmp="$f.$$"
        bash "$_CUT_ROOT/scripts/build-cli.sh" --brand "$BRAND_CLI" --out "$tmp" >/dev/null || { echo "FAIL: cli_brand_shell: build-cli.sh --brand $BRAND_CLI" >&2; rm -f "$tmp"; return 1; }
        chmod 700 "$tmp"; mv -f "$tmp" "$f"
    fi
    printf '%s\n' "$f"
}
[ -n "$_cut_prog" ] || _cut_prog="$(cli_brand_shell)" || exit 1
if [ ! -f "$_cut_prog" ] || [ ! -x "$_cut_prog" ]; then
    echo "FAIL: the CLI under test is not an executable file: $_cut_prog" >&2
    exit 1
fi
CLI_UNDER_TEST="$_cut_prog"
CLI_PAGE_SLOTS="$_cut_root/scripts/brand/page_slots.py"
CLI_PAGE_WORDS="$_cut_root/scripts/brand/shell_words.py"
# The python3 on PATH now, before a test puts its stubs first.
CLI_PAGE_PYTHON="$(command -v python3 || true)"
unset _cut_root _cut_prog

brand_mark() {
    printf 'K5_BRAND_MARK=%s' "$BRAND_CLI"
    head -c $((32 - 14 - ${#BRAND_CLI})) /dev/zero
}

brand_shown_home() {
    if [ -e "$1/.k2" ]; then printf '%s\n' "$1/.k2"; else printf '%s\n' "$1/$BRAND_HOME"; fi
}

cli_page() {
    if [ "$BRAND_CLI" != k2 ]; then
        [ -n "$CLI_PAGE_PYTHON" ] || { echo "FAIL: cli_page needs python3 for $1" >&2; return 1; }
        # The sign-in's name as ours first, so the brand's words take it
        # with the rest of the line, as in the brand's copy of the shell.
        sed 's/{login}/K2 Connect/g' "$1" \
            | "$CLI_PAGE_PYTHON" "$CLI_PAGE_SLOTS" --brand "$_CUT_ROOT/brand/$BRAND_CLI" \
            | "$CLI_PAGE_PYTHON" "$CLI_PAGE_WORDS" --brand "$_CUT_ROOT/brand/$BRAND_CLI" \
            | sed "s/k2\.dev/$BRAND_ZONE/g"
        return
    fi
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
        printf '#!/bin/bash\n_prog=%q\n_home_name=%q\n' "$CLI_UNDER_TEST" "$BRAND_HOME"
        cat <<'PUBLISH'
_home="${K2_HOME:-${HOME:-/nonexistent}/$_home_name}"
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
