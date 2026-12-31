#!/bin/bash
# K2 CLI — Agent interface to K2 workspace orchestration
# This script communicates with the K2 daemon via HTTP.
# Works inside K2 terminals (auto-configured) and external terminals
# (auto-discovers connection from ~/.k2/heartbeat.{port,token}).
#
# NOTE (0.40.4+): each workspace's dot-dir was renamed `.k2so/` -> `.k2/`.
# Inbox/skills/prds/agent now live under `<workspace>/.k2/`. This CLI resolves
# either layout (`.k2/` preferred, `.k2so/` fallback) via `_ws_dot_dir()`, so
# agents should read/write `<workspace>/.k2/...` going forward.

K2_CLI_VERSION="0.47.8-rc.1"

# The GitHub repo releases come from (owner/name): every release URL this
# CLI fetches or prints is built from it. The repo moved from
# Alakazam-211/K2 to AlakazamLabs/K5 (a transfer and rename, which GitHub
# redirects): the new name. brand.test.ts
# keeps it equal to release_repo!() in crates/k2-client/src/brand.rs.
_K2_RELEASE_REPO="AlakazamLabs/K5"

set -euo pipefail
# Under POSIXLY_CORRECT too, a value set for one call (`NAME=value python3 …`)
# is that call's alone, a function's as a program's.
set +o posix

# The name this script was called by changes nothing it prints: every
# line carries the command's own name. An alias's notice or tombstone is
# the Rust front's job, from the brand file, so this script does not read
# $0's name or K5_CLI_CALLED_AS.
#
# The command's own name, for a line that names it from code rather than
# as typed text. Never $0's name: the Rust front runs this script as
# /dev/fd/N. The brand flip rewrites this one word with the rest.
_K2_CLI_NAME=k2
# The product's own name, for a line that names it from code (a daemon's
# hint template's {product}, _k2_hint_fill). The brand flip rewrites it.
_K2_PRODUCT_NAME="K2"
# The zone this copy's servers are under, as its k5 program names their
# hosts: ".k2.dev" in brand k2's copy; brand k5's says ".k5.dev" here (the
# copy's quoted-zone swap, scripts/brand/shell_words.py zone_pairs). A line
# the shell prints from code names a host with _K2_ZONE (its Python too).
_K2_ZONE_SUFFIX=".k2.dev"
export _K2_ZONE="${_K2_ZONE_SUFFIX#.}"
# The line after "It can't be requested." (0.46.18): with no card to raise,
# feedback to the product's team. Built from the two names above (the
# brand's), so a brand build says its own; the embedded Python blocks read
# it from the environment. k5's copy is transport::permission::NO_CARD_FEEDBACK.
_K2_NO_CARD_FEEDBACK="If you think this should be possible, tell the ${_K2_PRODUCT_NAME} team: ${_K2_CLI_NAME} send-feedback \"<what you were trying to do>\""
export _K2_NO_CARD_FEEDBACK

# What the Rust front sets when it hands a command to this script. Empty
# counts as unset.
#   K5_CLI_NOTICE_DONE  it already showed the notice that tells callers of
#                       k2 to use k5. Nothing here prints that notice yet;
#                       when something does, it skips it on _K5_NOTICE_DONE.
#   K5_CLI_VIA=rust     the call came through the front: every daemon
#                       request then says so (X-K5-Cli-Via: fallthrough,
#                       and the command's noun, from _k5_headers). Any
#                       other value is ignored.
_K5_NOTICE_DONE=""
if [ -n "${K5_CLI_NOTICE_DONE:-}" ]; then _K5_NOTICE_DONE=1; fi
_K5_CLI_VIA=""
if [ "${K5_CLI_VIA:-}" = "rust" ]; then _K5_CLI_VIA="rust"; fi
# The router's top-level word, for X-K5-Cli-Noun. The router sets it.
_K5_CLI_NOUN=""
# K5_CLI_WOULD_REFUSE=1: the front's passport rule would refuse this call
# (no passport inside an agent session). It only counts for now: with
# _K5_CLI_VIA=rust, every daemon request says so (X-K5-Would-Refuse: 1,
# from _k5_headers). Any other value is ignored.
_K5_WOULD_REFUSE=""
if [ "${K5_CLI_WOULD_REFUSE:-}" = "1" ]; then _K5_WOULD_REFUSE=1; fi
# Read once, here: none of them reaches a process this script starts, so a
# nested k2 or an agent's tool never claims the front's word as its own.
unset K5_CLI_CALLED_AS K5_CLI_NOTICE_DONE K5_CLI_VIA K5_CLI_WOULD_REFUSE

# The front runs this script from the file it opened and checked, as
# /dev/fd/N, so $0 names that open file and its folder says nothing. It
# passes the folder of the program people ran (links resolved) in
# K5_CLI_SCRIPT_DIR: files shipped beside the CLI (k2-approve,
# k2-widget-shot.mjs) are looked for there first, then beside $0. Empty
# counts as unset. It is for this run only: taken out of the environment,
# so a nested k2 or anything else this script starts never inherits it.
_K5_SCRIPT_DIR="${K5_CLI_SCRIPT_DIR:-}"
unset K5_CLI_SCRIPT_DIR
# bash reads the script through a copy of its own, so the front's N is
# closed here and the commands this script starts don't inherit it.
if [ "$_K5_CLI_VIA" = "rust" ]; then
    case "${0#/dev/fd/}" in
        "$0"|""|*[!0-9]*|0*|1|2) ;;
        *) eval "exec ${0#/dev/fd/}<&-" ;;
    esac
fi

# One env-name reader. A setting K2 hands this CLI is read under its newest
# name first: K5_<NAME>, then K2_<NAME>, then K2SO_<NAME>. Empty counts as
# unset, as `${K2_X:-${K2SO_X:-}}` always did. (The daemon's twin is
# k2_core::env_names.) A block or function a test extracts on its own
# spells the same three names inline: ${K5_X:-${K2_X:-${K2SO_X:-}}}.
#   _envn_into VAR NAME [default]   the value into $VAR (no subshell)
#   _envn NAME [default]            print it
#   _envn_any NAME...               true when any NAME is set, under any name
_envn_into() {
    local _envn_n _envn_v=""
    for _envn_n in "K5_$2" "K2_$2" "K2SO_$2"; do
        _envn_v="${!_envn_n:-}"
        [ -z "$_envn_v" ] || break
    done
    [ -n "$_envn_v" ] || _envn_v="${3:-}"
    printf -v "$1" '%s' "$_envn_v"
}
_envn() {
    local _envn_out
    _envn_into _envn_out "$@"
    printf '%s' "$_envn_out"
}
_envn_any() {
    local _envn_a _envn_n
    for _envn_a in "$@"; do
        for _envn_n in "K5_$_envn_a" "K2_$_envn_a" "K2SO_$_envn_a"; do
            [ -z "${!_envn_n:-}" ] || return 0
        done
    done
    return 1
}

# One port check for the ports this CLI hands to Python's urllib, which on
# Linux cuts a port above 65535 to 16 bits: K2_PORT, the saved
# heartbeat.port, the daemon.port it follows (_k2_follow_port_move spells
# the same rule out, as its block is also loaded on its own) and clone's
# server address.
# _k2_port_ok TEXT: true when TEXT is a number from 1 to 65535, written in
# digits only: no sign, no blank, not empty. A leading zero is refused
# too: the daemon never writes one, and bash reads 010 as 8 where curl and
# Python read 10, so a port has one spelling.
_k2_port_ok() {
    case "$1" in
        ''|0*|*[!0123456789]*) return 1 ;;
    esac
    [ "${#1}" -le 5 ] && [ "$1" -le 65535 ]
}
# _k2_port_refuse WHAT VALUE: the refusal for a port that isn't one: the
# line below on stderr and exit 2, before any request.
_k2_port_refuse() {
    printf 'Error: %s must be a number from 1 to 65535 (got: %s)\n' "$1" "$2" >&2
    exit 2
}

# Every python3 below runs with -I: its modules come from Python's own
# places, whatever folder the command is started in, and it reads no PYTHON*
# setting. The one that says how text is read goes by hand; what a command
# starts for the person gets their settings as they are. Only where there is
# a python3: `command -v python3` still tells.
# tests/cli/python_own_path_lint.sh finds a call that goes around this.
if type -P python3 >/dev/null 2>&1; then
    python3() {
        case "${PYTHONUTF8:-}" in
            0|1) command python3 -I -X "utf8=$PYTHONUTF8" "$@" ;;
            *) command python3 -I "$@" ;;
        esac
    }
fi

# Windows (Git Bash): `python3` is usually the Microsoft Store stub, and
# Python there writes CRLF to pipes. Use whichever real Python 3 answers
# (`python3`, `py -3`, `python`) and drop the CRs from its stdout, so every
# `$(python3 …)` below reads what it reads on macOS and Linux. Unix shells
# never enter this branch.
_K2_WINDOWS=""
case "$(uname -s 2>/dev/null)" in
    MINGW*|MSYS*|CYGWIN*)
        _K2_WINDOWS=1
        # Python on Windows writes pipes and opens files in the ANSI code
        # page (cp1252): "✓" crashed it and "—" came out as a non-UTF-8
        # byte. UTF-8 mode makes it read and write UTF-8, as on macOS/Linux
        # (-X utf8 below; the setting is for what a command starts).
        export PYTHONUTF8=1
        _k2_py=""
        for _k2_c in "command python3" "py -3" "python"; do
            if $_k2_c -I -c 'import sys; sys.exit(0 if sys.version_info[0] == 3 else 1)' >/dev/null 2>&1; then
                _k2_py="$_k2_c"
                break
            fi
        done
        if [ -n "$_k2_py" ]; then
            # The Python gets _K5_PY_HEADERS; tr gets a plain environment.
            eval "python3() { $_k2_py -I -X utf8=1 \"\$@\" | (unset _K5_PY_HEADERS; exec tr -d '\\r'); }"
        else
            # No real Python 3: say so where a command needs it, instead of
            # the Store stub's "Python was not found".
            python3() {
                echo "K2's command-line tools need Python 3 on Windows. Install it from https://www.python.org/downloads/windows/ (tick \"Add python.exe to PATH\"), then open a new terminal." >&2
                return 127
            }
        fi
        unset _k2_c
        ;;
esac

# Connection details (set by K2 when creating terminal sessions)
# Falls back to ~/.k2/heartbeat.{port,token} for external terminals
_envn_into PORT PORT
# A port setting that isn't a port is refused here, naming the variable it
# came from (the first set of K5_PORT, K2_PORT, K2SO_PORT).
if [ -n "$PORT" ] && ! _k2_port_ok "$PORT"; then
    for _k2_port_name in K5 K2 K2SO; do
        _k2_port_name="${_k2_port_name}_PORT"
        [ -z "${!_k2_port_name:-}" ] || break
    done
    _k2_port_refuse "$_k2_port_name" "$PORT"
fi
# A daemon on another computer (LAN or remote): K2_HOST=<name or address>
# is plain http, so the owner token crosses the network unencrypted. That
# works, with one warning line per run; it's fine on a private network such
# as a tailnet (a literal Tailscale address or *.ts.net name prints no
# warning), and K2_PLAIN_HTTP_OK=1 silences it. Elsewhere use
# K2_HOST=https://<name> (K2's TLS or K2 Connect in front of the daemon,
# K2_PORT that front's port). A password never goes over plain http to
# another computer. The default is today's loopback bind.
_envn_into HOST HOST 127.0.0.1
_envn_into TOKEN HOOK_TOKEN

# #58 Phase-1 close — capture the per-cell SCOPED token NOW, before any
# Open-tool disk-owner inversion (see _cli_apply_auth_for_verb) can clobber
# $TOKEN with the daemon owner token. The scoped token is what the per-cell
# UDS arm authenticates with (Bearer). For ID/locked tools we MUST keep this
# passport and never re-source ~/.k2/heartbeat.token (owner) — that COMPAT-58
# inversion is the agent elevation hole for ID verbs. Empty outside a scoped
# cell (the UDS arm is then skipped — see cli_send).
_envn_into SCOPED_TOKEN HOOK_TOKEN

# BEGIN_CLI_HEALED_PASSPORT
# A session's env can't change, so when a daemon restart finds the passport
# store lost it mints a new passport for this same session into the session's
# own secrets dir ($K2_SECRETS_DIR/.k2-passport, 0600, written only by the
# daemon's adoption). Used when it names this session and differs from the
# env's; never for another session, never for an owner token (no `.`).
_K2_PASSPORT_REFUSAL="Invalid or missing auth token"
_K2_PASSPORT_RETRIED=0
_cli_healed_passport() {
    local cur="${SCOPED_TOKEN:-}" sd="${K5_SECRETS_DIR:-${K2_SECRETS_DIR:-${K2SO_SECRETS_DIR:-}}}" f t=""
    f="$sd/.k2-passport"
    [ -n "$sd" ] && [[ "$cur" == *.* ]] || return 1
    [ -f "$f" ] && [ ! -L "$f" ] || return 1
    IFS= read -r t <"$f" 2>/dev/null || [ -n "$t" ] || return 1
    [[ "$t" =~ ^[A-Za-z0-9-]+\.[A-Za-z0-9]+$ ]] || return 1
    [ "$t" != "$cur" ] && [ "${t%%.*}" = "${cur%%.*}" ] || return 1
    printf '%s' "$t"
}
# Switch this run (and any k2 it starts) to the re-minted passport. False when
# there is none.
_cli_use_healed_passport() {
    local t
    t="$(_cli_healed_passport)" || return 1
    [ "${TOKEN:-}" = "${SCOPED_TOKEN:-}" ] && TOKEN="$t"
    SCOPED_TOKEN="$t"
    # Under the name children read first (K5_) and the current one; the
    # old K2SO_ name only when the session already had it.
    export K2_HOOK_TOKEN="$t" K5_HOOK_TOKEN="$t"
    if [ -n "${K2SO_HOOK_TOKEN:-}" ]; then export K2SO_HOOK_TOKEN="$t"; fi
    return 0
}
# A call refused its passport, started before the new one was written (the
# daemon was restarting): true once per shell when there is a new passport to
# try. A 403 ran no handler, so sending the request again is safe.
_cli_retry_with_healed_passport() {
    [ "$_K2_PASSPORT_RETRIED" = 0 ] || return 1
    [[ "${1:-}" == *"$_K2_PASSPORT_REFUSAL"* ]] || return 1
    _cli_use_healed_passport || return 1
    _K2_PASSPORT_RETRIED=1
}
_cli_use_healed_passport || true
# END_CLI_HEALED_PASSPORT

# Disk owner credential (if present). Used only for Open-tool TCP ergonomics
# and external (non-cell) terminals — never for ID/locked tools when a
# scoped session marker ($K2_HOOK_SOCK) is present.
DISK_OWNER_TOKEN=""

# Daemon home: ~/.k2 post-0.40 (the migration leaves ~/.k2so as a compat
# symlink, so either resolves to the same files — prefer the new name,
# fall back for a not-yet-migrated machine).
K2_HOME="${HOME}/.k2"
[ -d "$K2_HOME" ] || K2_HOME="${HOME}/.k2so"

# >>> k5-bridge: brand k2 only. crates/k5-cli/build.rs puts the one-line
# stand-in at the end of this section in its place for every other brand,
# so their builds carry none of it (scripts/build-cli.sh --brand writes
# that copy). Two things here are brand k2's: the guard for the switch to
# K5, and the downloads from K2's feeds (_k2_feed_guard, at the end).
#
# The switch to K5 (K2 0.46.20): the shell twin of k2_client::k5_bridge's
# first check, for the verbs that start a daemon here.

# The user's home from the system's user record, never from $HOME or any
# other variable (PRD 11.2): dscl on macOS, getent elsewhere. Empty when
# there is no record.
_k5_real_home() {
    local h=""
    if [ "$(uname -s)" = Darwin ]; then
        h="$(/usr/bin/dscl . -read "/Users/$(/usr/bin/id -un)" NFSHomeDirectory 2>/dev/null | /usr/bin/sed -n 's/^NFSHomeDirectory: //p' | /usr/bin/head -n 1)"
    elif command -v getent >/dev/null 2>&1; then
        h="$(getent passwd "$(id -u)" 2>/dev/null | cut -d: -f6)"
    fi
    case "$h" in /*) printf '%s\n' "$h" ;; *) ;; esac
}

# A switch to K5 is pending when anything is at takeover-pending.json in
# the real home's ~/.k2 or ~/.k5 (fail closed: a link, a folder, a file
# that doesn't parse all count).
_k5_pending_in() {
    local h="$1" f
    for f in "$h/.k2/takeover-pending.json" "$h/.k5/takeover-pending.json"; do
        if [ -e "$f" ] || [ -L "$f" ]; then
            return 0
        fi
    done
    return 1
}

# The home is K5's folder: ~/.k2 is a link into the real ~/.k5, or there is
# no ~/.k2 beside a ~/.k5 folder. A marker file alone never decides it (a
# marker in a real ~/.k2 is ignored), and nothing here makes, links or
# reads into either folder. Whether K5 confirmed the move (its signed
# daemon named in its marker) only changes what the daemon and the app do
# next; here both cases start nothing.
_k5_home_is_k5s() {
    local h="$1" a b
    if [ -L "$h/.k2" ]; then
        [ -d "$h/.k5" ] && [ ! -L "$h/.k5" ] || return 1
        a="$(cd "$h/.k2" 2>/dev/null && pwd -P)" || return 1
        b="$(cd "$h/.k5" 2>/dev/null && pwd -P)" || return 1
        [ "$a" = "$b" ]
        return
    fi
    [ ! -e "$h/.k2" ] && [ -d "$h/.k5" ] && [ ! -L "$h/.k5" ]
}

# Before `k2 daemon start|restart|install` on this computer: while a
# switch to K5 is pending, or when the home is K5's folder, start nothing
# (exit 77, the daemon's own code for it). The user record's home only.
_k5_home_guard() {
    local real
    real="$(_k5_real_home)"
    [ -n "$real" ] || return 0
    if _k5_pending_in "$real"; then
        echo "A switch to K5 is under way on this computer, so K2 starts no server. Open K5 to finish or undo it." >&2
        exit 77
    fi
    if _k5_home_is_k5s "$real"; then
        echo "This computer's home is K5's now, so K2 starts no server here. Open K5." >&2
        exit 77
    fi
    return 0
}

# K2's feeds: the shell's `daemon install` and `update` (--app, --list)
# download from K2's release repo (_DAEMON_DEFAULT_LATEST_URL, update.sh).
# That is brand k2's alone: every other brand's copy (k5's) gets the
# stand-in below, which refuses them before any request, so a fallback to
# the shell never puts K2's daemon on another product's computer (K5
# shares K2's update keys, so a signature can't tell them apart). The
# shell's own feed is branded in 0.48.0 (the Steward, 12-03).
_k2_feed_guard() { return 0; }
# The home's own name where the shell prints it (daemon uninstall), as
# k2_client::paths names it: ~/.k2 here; K5's ~/.k5, but on Windows ~/.k2.
_K2_HOME_NAME=.k2
# k5-bridge stand-in: _K2_HOME_NAME=.k2; [ -n "$_K2_WINDOWS" ] || _K2_HOME_NAME=.k5
# k5-bridge stand-in: _k5_home_guard() { return 0; }; _k2_feed_guard() { echo "Use the k5 command to install or update K5: this shell CLI doesn't download K5 or its daemon." >&2; exit 1; }
# k5-bridge stand-in: # The home (K2_HOME) is the k5 command's answer: K5_SHELL_HOME, set on every hand-off (fallthrough.rs, shell_home_here), taken only inside the user's home with links resolved. With no k5 command in the call (the owner's switch back to this script) it is the same rule as k2_client::k5_bridge::home_choice over $HOME (a server's kept K2 home, _k5_kept, is ~/.k2 in place), and a home on hold (a switch pending, or K2's home here with nothing chosen) writes nothing: the k5 command's line (command_line_hold_in), exit 77. In Git Bash the home is ~/.k2 and never on hold, as k2_client::paths has it on Windows.
# k5-bridge stand-in: _k5_dir() { (cd -P -- "$1" 2>/dev/null && pwd -P); }
# k5-bridge stand-in: _k5_resolve() { case "$1" in /*) ;; *) return 1 ;; esac; if [ -L "$1" ] || [ -e "$1" ]; then _k5_dir "$1"; return; fi; local d; d="$(_k5_dir "$(dirname -- "$1")")" || return 1; printf '%s/%s\n' "${d%/}" "$(basename -- "$1")"; }
# k5-bridge stand-in: _k5_fresh() { local f="$1/.local/state/dev.k5.app/start-fresh.json"; [ "$(uname -s)" = Darwin ] && f="$1/Library/Application Support/dev.k5.app/start-fresh.json"; [ -f "$f" ] && [ ! -L "$f" ]; }
# k5-bridge stand-in: _k5_kept() { local f="$1/.local/state/dev.k5.app/keep-k2-home.json"; [ "$(uname -s)" = Darwin ] && f="$1/Library/Application Support/dev.k5.app/keep-k2-home.json"; [ -f "$f" ] && [ ! -L "$f" ]; }
# k5-bridge stand-in: _k5_leftover() { local e; [ -r "$1" ] && [ -x "$1" ] || return 1; for e in "$1"/* "$1"/.[!.]* "$1"/..?*; do [ -e "$e" ] || [ -L "$e" ] || continue; [ -f "$e" ] && [ ! -L "$e" ] || return 1; case "${e##*/}" in .cli-install.lock) [ ! -s "$e" ] || return 1 ;; daemon.stdout.log | daemon.stderr.log) ;; *) return 1 ;; esac; done; return 0; }
# k5-bridge stand-in: _k5_home_rule() { local u="$1" k2="$1/.k2" k5="$1/.k5" f; _K5_HOLD=""; case "$(uname -s)" in MINGW* | MSYS*) K2_HOME="$k2"; return 0 ;; esac; for f in "$k2/takeover-pending.json" "$k5/takeover-pending.json"; do if [ -e "$f" ] || [ -L "$f" ]; then _K5_HOLD=pending; fi; done; if [ -d "$k2" ] && [ ! -L "$k2" ]; then if [ "$_K5_HOLD" = pending ]; then K2_HOME="$k2"; elif _k5_fresh "$u"; then K2_HOME="$k5"; elif _k5_kept "$u"; then K2_HOME="$k2"; elif _k5_leftover "$k2"; then K2_HOME="$k5"; else K2_HOME="$k5"; _K5_HOLD=undecided; fi; elif [ ! -e "$k2" ] && [ ! -L "$k2" ]; then K2_HOME="$k5"; elif [ -L "$k2" ] && [ -d "$k5" ] && [ ! -L "$k5" ] && [ "$(_k5_dir "$k2")" = "$(_k5_dir "$k5")" ]; then K2_HOME="$k2"; elif _k5_fresh "$u"; then K2_HOME="$k5"; elif _k5_kept "$u" && [ -L "$k2" ] && [ -d "$k2" ]; then K2_HOME="$k2"; else K2_HOME="$k5"; [ -n "$_K5_HOLD" ] || _K5_HOLD=undecided; fi; }
# k5-bridge stand-in: _k5_shell_home() { local root="" r=""; if [ -n "${K5_SHELL_HOME+x}" ]; then [ -n "${HOME:-}" ] && { root="$(_k5_dir "$HOME")" || root=""; }; r="$(_k5_resolve "$K5_SHELL_HOME")" || r=""; if [ -z "$root" ] || [ "$root" = / ] || [ -z "$r" ]; then r=""; fi; case "$r" in "$root"/?*) K2_HOME="$K5_SHELL_HOME"; unset K5_SHELL_HOME; return 0 ;; esac; echo "K5_SHELL_HOME ($K5_SHELL_HOME) isn't inside your home folder (${HOME:-not set}): refused." >&2; exit 1; fi; [ -n "${HOME:-}" ] || return 0; _k5_home_rule "$HOME"; case "$_K5_HOLD" in pending) echo "Finishing the switch to K5. Open K5 again." >&2; exit 77 ;; undecided) echo "K2 is on this computer and K5 isn't set up yet: open K5 and choose Switch from K2 or Start fresh. On a server: run the move to K5 again, as root (<release folder>/k5-cli-linux-<arch> daemon install --from-k2 <release folder>)." >&2; exit 77 ;; esac; }
# k5-bridge stand-in: _k5_shell_home; export K2_HOME
# <<< k5-bridge

# Air-gap: same polarity as k2_core::airgap (env wins; garbage → on;
# unset → persisted `airgap` in ~/.k2/settings.json; default off).
#
# The setting is read with the shell alone (tr and grep), so a box with no
# python3, or a python3 that only stands in for one, still sees it. The
# daemon writes it as a top-level `"airgap": true` or `"airgap": false`.
# _k2_airgap_state prints one word:
#   on          K2_AIRGAP is on (or garbage), or an "airgap" key is true
#   off         K2_AIRGAP is off; or no settings file; or every "airgap"
#               key is false; or the file has no "airgap" key (an older
#               file, which the daemon reads as off too)
#   unreadable  the file is there but can't be read, or an "airgap" key
#               has a value that is not true or false
# Any "airgap" key counts, wherever it sits: a stray true turns air-gap on
# rather than off.
_k2_airgap_state() {
    if [ "${K2_AIRGAP+x}" = "x" ]; then
        case "$(printf '%s' "$K2_AIRGAP" | tr '[:upper:]' '[:lower:]')" in
            0|false|off|no) echo off ;;
            *) echo on ;;
        esac
        return 0
    fi
    local f="${K2_HOME}/settings.json" body keys vals v n=0 on=0 bad=0
    if [ ! -e "$f" ] && [ ! -L "$f" ]; then
        echo off
        return 0
    fi
    if ! { body="$(tr -d '\n\r' <"$f")"; } 2>/dev/null; then
        echo unreadable
        return 0
    fi
    keys="$(printf '%s' "$body" | { grep -o '"airgap"' || true; } | wc -l)"
    if [ "$((keys))" -eq 0 ]; then
        echo off
        return 0
    fi
    vals="$(printf '%s' "$body" \
        | { grep -oE '"airgap"[[:space:]]*:[[:space:]]*[^[:space:],}]*' || true; } \
        | sed -E 's/^"airgap"[[:space:]]*:[[:space:]]*//')"
    if [ -n "$vals" ]; then
        while IFS= read -r v; do
            n=$((n + 1))
            case "$v" in
                true) on=1 ;;
                false) ;;
                *) bad=1 ;;
            esac
        done <<<"$vals"
    fi
    [ "$n" -eq "$((keys))" ] || bad=1
    if [ "$on" = 1 ]; then
        echo on
    elif [ "$bad" = 1 ]; then
        echo unreadable
    else
        echo off
    fi
}

# True when air-gap is on, or when its setting can't be read (fail closed).
_k2_airgap_enabled() {
    [ "$(_k2_airgap_state)" != "off" ]
}

_k2_refuse_if_airgap() {
    case "$(_k2_airgap_state)" in
        off) return 0 ;;
        unreadable)
            echo "Error: can't read the air-gap setting in ${K2_HOME}/settings.json (\"airgap\" must be true or false), so k2 treats air-gap as on. This command cannot phone Connect, GitHub, or other hosted services." >&2
            exit 1
            ;;
        *)
            echo "Error: air-gap is on (K2_AIRGAP=1). This command cannot phone Connect, GitHub, or other hosted services." >&2
            exit 1
            ;;
    esac
}

# A flag that takes a value, as the last word, is a usage error. Call it
# first in the flag's case arm, with the loop's words:
#   --to) _need_value "$@"; to="$2"; shift 2 ;;
# $1 is the flag as typed. With no word after it, this prints
# "Error: <flag> takes a value" and exits 2, before anything is sent
# (a plain `shift 2` there fails, and set -e ends the command on exit 1
# with nothing said). A word after the flag is its value, whatever it
# looks like: one that starts with - is still taken, as before.
_need_value() {
    if [ $# -ge 2 ]; then
        return 0
    fi
    echo "Error: ${1:-} takes a value" >&2
    exit 2
}

# Workspace dot-dir for a project root, by the daemon's rule
# (k2_core::workspace_dir::workspace_dot_dir): .k2/ when it is a folder,
# else .k2so/ when that is a folder (an older workspace keeps its name),
# else .k2/ for a workspace that has neither yet. A FILE named .k2 in the
# way gives .k2so/.
_ws_dot_dir() {
    if [ -d "$1/.k2" ]; then echo "$1/.k2"
    elif [ -d "$1/.k2so" ] || [ -e "$1/.k2" ]; then echo "$1/.k2so"
    else echo "$1/.k2"; fi
}

# A small file of the CLI's own in a workspace's dot folder, with no link
# followed on the way (the workspace is the agent's to write: its .k2, or a
# name in it, may be a link to a file of the person's, a hard link to one,
# a pipe or a folder). The same rules as k5's crate::ws_dot_file: the dot
# folder opened with O_DIRECTORY|O_NOFOLLOW in its parent's handle, the
# file in the dot folder's handle with O_NOFOLLOW|O_NONBLOCK; read only a
# plain file; write only a new file (0600) or a plain one of ours with one
# link, emptied after that check, never by O_TRUNC; create only where
# nothing is under the name. Where Python can't open relative to a folder
# without following a link (Windows), nothing is read or written.
#   _ws_dot_file read DOT NAME          prints at most 64 bytes
#   _ws_dot_file write DOT NAME TEXT
#   _ws_dot_file create DOT NAME TEXT
# Exit 0 done, 1 not (nothing changed).
_ws_dot_file() {
    python3 -I -c '
import os, stat, sys
mode, dot, name = sys.argv[1:4]
if not hasattr(os, "O_NOFOLLOW") or not hasattr(os, "O_DIRECTORY") or os.open not in os.supports_dir_fd:
    sys.exit(1)
NB = os.O_NOFOLLOW | os.O_NONBLOCK | getattr(os, "O_CLOEXEC", 0)
try:
    parent, base = os.path.split(os.path.normpath(dot))
    pfd = os.open(parent or ".", os.O_RDONLY | os.O_DIRECTORY)
    dfd = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=pfd)
    if mode == "read":
        fd = os.open(name, os.O_RDONLY | NB, dir_fd=dfd)
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            sys.exit(1)
        sys.stdout.buffer.write(os.read(fd, 64))
    elif mode in ("write", "create"):
        fd = os.open(name, os.O_WRONLY | os.O_CREAT | NB | (os.O_EXCL if mode == "create" else 0), 0o600, dir_fd=dfd)
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1 or st.st_uid != os.geteuid():
            sys.exit(1)
        os.ftruncate(fd, 0)
        os.write(fd, sys.argv[4].encode())
    else:
        sys.exit(1)
except OSError:
    sys.exit(1)
' "$@" 2>/dev/null
}

# One `note:` line about an address, on stderr (exit code unaffected).
# `_k2_addr_note old new [renamed]`: "is now" with `renamed` (a local
# rename; prd-thread-survives-tab-rename S5), "is" without (a synonym;
# prd-cli-addressing A7). Same name and shape as the CLI-addressing
# builder's helper (TR17), so the two branches print one way.
_k2_addr_note() {
    local old="${1:-}" new="${2:-}" how="${3:-}"
    if [ -z "$old" ] || [ -z "$new" ] || [ "$old" = "$new" ]; then
        return 0
    fi
    if [ "$how" = "renamed" ]; then
        printf 'note: %s is now %s\n' "$old" "$new" >&2
    else
        printf 'note: %s is %s\n' "$old" "$new" >&2
    fi
    return 0
}

# The rename note when a daemon response carries `movedFrom` (+ `addr`).
_k2_moved_from_note() {
    local pair
    pair=$(printf '%s' "$1" | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin)
except Exception:
    sys.exit(0)
if isinstance(d,dict) and d.get("movedFrom") and d.get("addr"):
    print("%s %s" % (d["movedFrom"], d["addr"]))' 2>/dev/null)
    [ -n "$pair" ] || return 0
    _k2_addr_note "${pair%% *}" "${pair#* }" renamed
}

# After a successful overlay write (not --json): first post, then every
# 10th. Agents forget Thread is markdown; help is not re-read. stderr
# so stdout stays the id/seq line. Best-effort — missing .k2 is a no-op.
_thread_md_nudge() {
    local root="${K5_PROJECT_PATH:-${K2_PROJECT_PATH:-${K2SO_PROJECT_PATH:-${PROJECT:-$PWD}}}}"
    local dot
    dot=$(_ws_dot_dir "$root")
    [ -d "$dot" ] || return 0
    local n=0
    n=$(_ws_dot_file read "$dot" .thread-md-nudge | tr -d '[:space:]' || true)
    case "$n" in
        ''|*[!0-9]*) n=0 ;;
    esac
    n=$((n + 1))
    _ws_dot_file write "$dot" .thread-md-nudge "$n"$'\n' || return 0
    if [ "$n" -eq 1 ] || [ $((n % 10)) -eq 0 ]; then
        echo "hint: Thread renders markdown — **bold**, lists, \`code\`, fences, links." >&2
    fi
}

# Same policy as k2_core::db::resolve_home_db_path.
# Stage B (0.46.6): the daemon renames k2so.db to k2.db at boot and leaves
# a k2so.db -> k2.db symlink, so this normally returns k2.db.
# Before that (or when the rename was deferred / refused): both real files
# → the one with more live workspaces (a stub k2.db cannot hide k2so.db);
# else k2.db if it exists, else k2so.db if it exists, else k2.db. Never
# creates either file.
#
# prd-k2-db-rename-v1 DB-A9: K2's database is only ever opened through
# _k2_db_uri (`file:…?mode=rw`): it opens an existing file and never
# creates a missing one (a plain `sqlite3 <missing>` mints a 0-byte stub,
# which is how a dev Mac got a stub k2.db). Not `-readonly`/`mode=ro`:
# the sqlite3 CLI refuses those on a WAL database once K2 has stopped and
# removed its -shm. Callers only read.
_k2_db_uri() {
    local p="$1"
    p="${p//%/%25}"; p="${p//\?/%3f}"; p="${p//#/%23}"
    printf 'file:%s?mode=rw' "$p"
}
_k2_home_db() {
    local new="$K2_HOME/k2.db"
    local old="$K2_HOME/k2so.db"
    if [ -f "$new" ] && [ ! -L "$new" ] && [ -f "$old" ] && [ ! -L "$old" ]; then
        local cn=0 co=0
        if command -v sqlite3 >/dev/null 2>&1; then
            cn=$(sqlite3 "$(_k2_db_uri "$new")" "SELECT count(*) FROM projects WHERE id NOT IN ('_orphan', '_broadcast');" 2>/dev/null || true)
            co=$(sqlite3 "$(_k2_db_uri "$old")" "SELECT count(*) FROM projects WHERE id NOT IN ('_orphan', '_broadcast');" 2>/dev/null || true)
        fi
        cn=$(( ${cn:-0} + 0 ))
        co=$(( ${co:-0} + 0 ))
        if [ "$co" -gt "$cn" ]; then
            echo "$old"
            return
        fi
        if [ "$cn" -gt "$co" ]; then
            echo "$new"
            return
        fi
        local ln=0 lo=0
        ln=$(wc -c < "$new" 2>/dev/null | tr -d '[:space:]')
        lo=$(wc -c < "$old" 2>/dev/null | tr -d '[:space:]')
        ln=$(( ${ln:-0} + 0 ))
        lo=$(( ${lo:-0} + 0 ))
        if [ "$lo" -gt $(( ln * 2 )) ] && [ "$lo" -gt 1000000 ]; then
            echo "$old"
            return
        fi
        if [ "$ln" -gt $(( lo * 2 )) ] && [ "$ln" -gt 1000000 ]; then
            echo "$new"
            return
        fi
        echo "$old"
        return
    fi
    if [ -e "$new" ] || [ ! -e "$old" ]; then
        echo "$new"
    else
        echo "$old"
    fi
}

# Can the CLI run `git` without side effects? On a fresh Mac `/usr/bin/git`
# is Apple's shim: until the Command Line Tools are installed every call
# fails AND opens Apple's install dialog, so `k2 <anything>` from a
# non-K2 folder used to pop it (0.46.4). Run git only when the git on PATH
# isn't that shim, or `xcode-select -p` names a developer folder with a
# real git in it (`xcode-select -p` never opens the dialog). Cached.
_K2_GIT_USABLE=""
_k2_git_usable() {
    if [ -z "$_K2_GIT_USABLE" ]; then
        _K2_GIT_USABLE=no
        local g dev
        g="$(command -v git 2>/dev/null || true)"
        if [ -n "$g" ]; then
            if [ "$(uname -s 2>/dev/null)" = Darwin ] && [ "$g" = /usr/bin/git ]; then
                dev="$(/usr/bin/xcode-select -p 2>/dev/null || true)"
                [ -n "$dev" ] && [ -x "$dev/usr/bin/git" ] && _K2_GIT_USABLE=yes
            else
                _K2_GIT_USABLE=yes
            fi
        fi
    fi
    [ "$_K2_GIT_USABLE" = yes ]
}

# Resolve project root: if K2_PROJECT_PATH is set, use it directly.
# Otherwise walk up from CWD to find a .k2/ or .k2so/ directory, skipping $HOME.
# Also handles git worktrees: if CWD is inside a worktree, resolve back to
# the main repo root where the workspace dot-dir lives.
_envn_into PROJECT PROJECT_PATH
[ -n "$PROJECT" ] || PROJECT="$(pwd)"
if ! _envn_any PROJECT_PATH; then
    _dir="$(pwd)"
    _found=""
    while [ "$_dir" != "/" ]; do
        if { [ -d "$_dir/.k2so" ] || [ -d "$_dir/.k2" ]; } && [ "$_dir" != "$HOME" ]; then
            _found="$_dir"
            break
        fi
        _dir="$(dirname "$_dir")"
    done
    if [ -z "$_found" ]; then
        # May be inside a git worktree — resolve to main repo root.
        # `|| true` is REQUIRED: from a non-git CWD, `git rev-parse` exits 128,
        # and under `set -euo pipefail` that failing command substitution would
        # abort the entire script before it ever reads the daemon port — a
        # silent exit 128 (GH #16). Swallow it so a non-git CWD just leaves
        # _main_root empty and we fall back to $PWD as PROJECT.
        _main_root=""
        if _k2_git_usable; then
            _main_root=$(git -C "$(pwd)" rev-parse --path-format=absolute --git-common-dir 2>/dev/null | sed 's|/.git$||' || true)
        fi
        if [ -n "$_main_root" ] && { [ -d "$_main_root/.k2so" ] || [ -d "$_main_root/.k2" ]; }; then
            _found="$_main_root"
        fi
    fi
    PROJECT="${_found:-$PROJECT}"
    unset _dir _found _main_root
fi

# Auto-discover connection from the daemon home if not in a K2 terminal.
# The port only: the owner token is read once the address is settled
# (_k2_settle_owner_token), so Open tools can still do the COMPAT-58 TCP
# inversion; ID/locked tools must not inherit the owner credential just
# because $K2_HOOK_SOCK is set.
_k2_port_saved=""
[ -n "$PORT" ] || _k2_port_saved=1
if [ -f "${K2_HOME}/heartbeat.port" ]; then
    PORT="${PORT:-$(cat "${K2_HOME}/heartbeat.port" 2>/dev/null)}"
fi
# The saved port, when it is the one used, is checked as the setting was.
if [ -n "$_k2_port_saved" ] && [ -n "$PORT" ] && ! _k2_port_ok "$PORT"; then
    _k2_port_refuse "the port in ${K2_HOME}/heartbeat.port" "$PORT"
fi
unset _k2_port_saved
# A K2 virtual desktop (prd-linux-virtual-desktop-v1 LD-10) runs every
# program with K2_NO_OWNER_FALLBACK=1: a terminal opened there has no
# session passport, and must never act as this server's owner by reading
# the owner token files. The connection gate below says why.
_k2_no_owner_fallback=""
if [ "$(_envn NO_OWNER_FALLBACK)" = "1" ]; then
    _k2_no_owner_fallback=1
fi
# _k2_read_owner_token [FILE…]: the owner token in $K2_HOME, from the first
# of FILE… that has one (heartbeat.token, then daemon.token: the same
# secret; a fresh headless box has daemon.token). The only reader of the two
# files (tests/cli/owner_token_one_reader.sh). A folder fence (Agent
# Isolation) can deny the read where -r says yes: no token then, never an
# exit under set -e. Nothing at all before the address this run talks to is
# settled (_k2_settle_owner_token in cli-tools-policy.sh, which every command
# line passes): a path that gets round it has no token to send.
_K2_OWNER_SETTLED=""
_k2_read_owner_token() {
    local f t
    [ -n "$_K2_OWNER_SETTLED" ] || return 0
    [ $# -gt 0 ] || set -- heartbeat.token daemon.token
    for f in "$@"; do
        [ -r "${K2_HOME}/$f" ] && [ ! -d "${K2_HOME}/$f" ] || continue
        t="$(cat "${K2_HOME}/$f" 2>/dev/null)" || t=""
        [ -z "$t" ] || { printf '%s' "$t"; return 0; }
    done
    return 0
}

