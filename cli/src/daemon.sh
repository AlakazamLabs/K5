# ── Daemon lifecycle ─────────────────────────────────────────────────
# These verbs wrap `launchctl` directly because the daemon might not be
# running when they're invoked (so we can't go through its HTTP surface).
# `install` / `uninstall` live in the Tauri app's Settings pane — we do
# NOT duplicate that wiring here; the CLI only does start/stop/restart
# against an already-installed plist.

# dev.k2.daemon post-0.40; fall back to the pre-rename label when only
# the old plist is installed (machine not yet migrated).
_daemon_label="dev.k2.daemon"
_daemon_plist="$HOME/Library/LaunchAgents/${_daemon_label}.plist"
if [ ! -f "$_daemon_plist" ] && [ -f "$HOME/Library/LaunchAgents/com.k2so.k2so-daemon.plist" ]; then
    _daemon_label="com.k2so.k2so-daemon"
    _daemon_plist="$HOME/Library/LaunchAgents/${_daemon_label}.plist"
fi
_daemon_port_file="$K2_HOME/daemon.port"
_daemon_token_file="$K2_HOME/daemon.token"
_daemon_stdout_log="$K2_HOME/daemon.stdout.log"

# k2-ptyd S3 (prd-k2-ptyd-v1 §7.6, P54, P82): quitting the daemon ends its
# agents; restarting keeps them. A stop leaves a short-lived stop intent the
# daemon reads at shutdown (`$K2_HOME/run/stop-intent.json`, 0600, honoured
# for 120 s, deleted on read), so a supervisor's SIGTERM is known to be a
# stop and not a restart.
_daemon_write_stop_intent() {
    local by="${1:-cli}" name="${2:-stop-intent}" dir="$K2_HOME/run" now tmp
    now=$(date +%s)
    mkdir -p "$dir" 2>/dev/null || return 1
    chmod 700 "$dir" 2>/dev/null || true
    tmp="$dir/$name.json.tmp.$$"
    ( umask 077; printf '{"by":"%s","at":%s,"nonce":"%s-%s"}\n' "$by" "$now" "$$" "$now" > "$tmp" ) || return 1
    mv -f "$tmp" "$dir/$name.json"
}

# "<running slice> <unit's Slice=>" when they differ (box prep's cores floor
# moved the unit to k2cores.slice): systemd moves the daemon only at a
# reboot, and a start after a stop FAILS while the unit's processes from
# this run live (KillMode=process: k2-ptyd, agent sessions, frpc, published
# services). Nothing otherwise.
_daemon_slice_pending() {
    local scope="$1" unit="$2" want cg run
    want=$(_daemon_systemctl "$scope" show -p Slice --value "$unit" 2>/dev/null) || return 1
    cg=$(_daemon_systemctl "$scope" show -p ControlGroup --value "$unit" 2>/dev/null) || return 1
    [ -n "$want" ] && [ -n "$cg" ] || return 1
    run=${cg%/*}; run=${run##*/}
    [ -n "$run" ] || run="-.slice"
    [ "$run" != "$want" ] || return 1
    printf '%s %s\n' "$run" "$want"
}

# `k2 daemon stop --keep-agents` (Linux under systemd): a maintenance stop.
# The daemon stops; agents keep running in k2-ptyd and the next start adopts
# them, as after a restart. Needs the unit's KillMode=process (K2's units
# have it; with another, agents never ran in ptyd and end anyway).
_daemon_stop_keeping_agents() {
    if [ "$(_daemon_os)" != "linux" ]; then
        echo '{"error":"usage","hint":"--keep-agents is for Linux under systemd; on this machine k2 daemon restart keeps agents"}' >&2
        exit 2
    fi
    local su scope unit
    su=$(_daemon_linux_unit) || su=""
    if [ -z "$su" ]; then
        echo '{"error":"usage","hint":"--keep-agents needs the daemon'"'"'s systemd unit (none found); k2 daemon restart keeps agents"}' >&2
        exit 2
    fi
    scope=${su%% *}; unit=${su#* }
    local pend
    if pend=$(_daemon_slice_pending "$scope" "$unit"); then
        # The agents would outlive the stop, and the start after it fails.
        printf '{"error":"slice_pending","hint":"the daemon runs in %s but its unit says %s: a stop that keeps agents would leave its next start failing. Restart instead (k2 daemon restart keeps agents), and reboot the box to apply the new slice"}\n' "${pend%% *}" "${pend#* }" >&2
        exit 2
    fi
    rm -f "$K2_HOME/run/stop-intent.json"
    _daemon_write_stop_intent cli keep-intent || { echo "daemon stop: could not write $K2_HOME/run/keep-intent.json" >&2; exit 1; }
    if _daemon_systemctl "$scope" stop "$unit"; then
        echo "Daemon stopped ($unit). Its agents keep running; they can't reach K2 until it starts again: k2 daemon start."
        return 0
    fi
    if [ "$scope" = "system" ]; then
        echo "Stopping a system unit needs root. Within 2 minutes: sudo systemctl stop $unit (agents are kept)." >&2
    else
        rm -f "$K2_HOME/run/keep-intent.json"
    fi
    exit 1
}

# OS family for the daemon lifecycle verbs: macos | linux | windows.
_daemon_os() {
    case "$(uname -s)" in
        Darwin) echo macos ;;
        Linux) echo linux ;;
        MINGW*|MSYS*|CYGWIN*|Windows_NT) echo windows ;;
        *) echo other ;;
    esac
}

# Linux: "<scope> <unit>" of the K2 daemon's systemd unit (scope = user or
# system), or nothing. The running daemon's own cgroup names it (any unit
# name the provisioning used); otherwise the known names are tried, current
# before legacy.
_daemon_linux_unit() {
    local pid="" cg="" unit="" scope="system" u
    [ -f "$K2_HOME/daemon.lock" ] && pid=$(tr -dc '0-9' < "$K2_HOME/daemon.lock" 2>/dev/null)
    if [ -n "$pid" ] && [ -r "/proc/$pid/cgroup" ]; then
        cg=$(grep '^0::' "/proc/$pid/cgroup" 2>/dev/null | head -1)
        unit=$(printf '%s\n' "${cg#0::}" | tr '/' '\n' | grep '\.service$' | grep -v '^user@' | tail -1)
        case "$cg" in */user@*) scope=user ;; esac
        if [ -n "$unit" ]; then
            echo "$scope $unit"
            return 0
        fi
    fi
    command -v systemctl >/dev/null 2>&1 || return 1
    for u in k2-daemon.service k2so-daemon.service; do
        if systemctl --user cat "$u" >/dev/null 2>&1; then echo "user $u"; return 0; fi
    done
    for u in k2-daemon.service k2so-daemon.service; do
        if systemctl cat "$u" >/dev/null 2>&1; then echo "system $u"; return 0; fi
    done
    return 1
}

# _daemon_systemctl <scope> <args…>
_daemon_systemctl() {
    local scope="$1"; shift
    if [ "$scope" = "user" ]; then
        systemctl --user "$@"
    else
        systemctl "$@"
    fi
}

# The credential the lifecycle verbs send. In an agent's session (a
# passport: $SCOPED_TOKEN, from K5_HOOK_TOKEN / K2_HOOK_TOKEN) it is that
# passport, and daemon.token is never read: the daemon's route policy
# decides what the agent may do. Only a plain owner shell (no passport)
# uses the owner token on disk.
_daemon_credential() {
    if [ -n "${SCOPED_TOKEN:-}" ]; then
        printf '%s' "$SCOPED_TOKEN"
        return 0
    fi
    _k2_read_owner_token daemon.token | tr -d '[:space:]'
}

# POST a lifecycle route on the LOCAL daemon with _daemon_credential's
# credential (an Authorization header in curl's config, never argv or the
# query). Prints the body; returns curl's status.
_daemon_local_post() {
    local path="$1" token="" _K2_CFG=""
    token="$(_daemon_credential)"
    if [ -z "$token" ]; then
        echo "no owner token at $_daemon_token_file" >&2
        return 1
    fi
    _k2_cfg_add url "${BASE_URL}${path}"
    _k2_cfg_auth "$token"
    _k2_curl "$_K2_CFG" -s -X POST --connect-timeout 5 --max-time 30
}

# This machine's daemon's /boot-status (port $1): the full view on
# loopback, so no token is sent. Nothing when it doesn't answer.
_daemon_boot_status() {
    [ -n "$1" ] || return 0
    _K2_CURL_TRIES=1 _k2_curl "" -s --connect-timeout 2 --max-time 4 "http://127.0.0.1:${1}/boot-status" 2>/dev/null || true
}

# Why Threads refuse calls now (a full disk, a damaged store), from the
# /boot-status in $1; nothing while they work.
_daemon_status_threads() {
    printf '%s' "$1" | python3 -c '
import json, sys
try:
    b = json.loads(sys.stdin.read() or "null")
except Exception:
    sys.exit(0)
t = b.get("threadStore") if isinstance(b, dict) else None
if isinstance(t, dict) and isinstance(t.get("detail"), str):
    print(t["detail"].replace("\t", " ").replace("\n", " "))
' 2>/dev/null || true
}

# The k2-ptyd numbers `k2 daemon survive status` shows: whether agents
# survive restarts here, and how many came back at the last boot, from the
# /boot-status in $1. Prints "<ptyd line><TAB><adopted>", or nothing when
# it reports no ptyd (switch off and nothing adopted).
_daemon_status_ptyd() {
    printf '%s' "$1" | python3 -c '
import json, sys
try:
    b = json.loads(sys.stdin.read() or "null")
except Exception:
    sys.exit(0)
if isinstance(b, dict) and isinstance(b.get("ptyd"), str):
    a = b.get("adopted")
    print("%s\t%d" % (b["ptyd"].replace("\t", " "), a if isinstance(a, int) else 0))
' 2>/dev/null || true
}

# Print the two status lines for _daemon_status_ptyd's answer ($1).
_daemon_status_ptyd_lines() {
    [ -n "$1" ] || return 0
    echo "  Agents survive: ${1%%$'\t'*}  (k2-ptyd; k2 daemon survive status)"
    echo "  Came back at the last restart: ${1##*$'\t'}"
}

# _daemon_status_json KEY VALUE ...: one line of JSON, every value a string.
# Each value goes through _setup_jstr (pure bash, no python3), so a quote,
# backslash or newline in a path, a unit or the daemon's answer stays
# valid JSON. Plain values print byte for byte as before.
_daemon_status_json() {
    local out="" sep=""
    while [ $# -ge 2 ]; do
        _setup_jstr "$2"
        out="${out}${sep}\"$1\":${_SETUP_J}"
        sep=","
        shift 2
    done
    printf '{%s}\n' "$out"
}

# The daemon row's usage: on stderr for a word it has no arm for (exit 1),
# on stdout for -h or --help (exit 0).
_daemon_usage() {
    echo "Usage: k2 daemon <status|start|stop|restart|survive|host-restart|allow-host|log|install|uninstall>"
    echo ""
    echo "  survive [on|off|status]"
    echo "    On by default: agents keep running through K2 updates, restarts and crashes"
    echo "    (the daemon's terminal.ptyd setting; same as Settings → General → Advanced)."
    echo ""
    echo "  host-restart [status] [--wait <seconds>] [--anyway]"
    echo "    Restart the terminal host (k2-ptyd) so agents get this app's Accessibility"
    echo "    and Screen Recording. Ends every agent and terminal tab; main agents resume."
    echo ""
    echo "  allow-host [<address>] [--remove <address>]"
    echo "    K2_HOST=<address> sends commands to another address. For one that isn't"
    echo "    this computer's, you're asked once before this computer's key goes there;"
    echo "    a script can't be asked. Only when that address is this same server (from a"
    echo "    container, or with a shared home folder), allow it here first:"
    echo "    k2 daemon allow-host http://192.0.2.10:38471. No address: list them."
    echo ""
    echo "  install [--version <x.y.z>] [--bin-dir <dir>] [--manifest-url <url>]"
    echo "          [--no-service] [--dry-run]"
    echo "    Install the STANDALONE (headless, no-GUI) daemon binary from a"
    echo "    signed GitHub release. Minisign-verifies the binary against the"
    echo "    embedded updater pubkey, installs to ~/.local/bin by default, and"
    echo "    writes a systemd (Linux) / launchd (macOS) supervisor unit so a"
    echo "    crash respawns it. --dry-run prints the plan without downloading."
    echo ""
    echo "  stop"
    echo "    Quit the daemon. This ENDS its agent sessions. macOS: launchctl unload;"
    echo "    Linux: systemctl [--user] stop <unit>; Windows: POST /cli/daemon/stop."
    echo "  stop --keep-agents"
    echo "    Linux under systemd: a maintenance stop. The daemon stops, its agents keep"
    echo "    running and the next k2 daemon start takes them back (as a restart does)."
    echo "    Until then their k2 commands fail. A system unit: run the sudo systemctl"
    echo "    stop it prints within 2 minutes."
    echo ""
    echo "  restart [--sessions] [--host <base-url>] [--token-stdin | --token <token>] [--wait]"
    echo "    Default: restart the LOCAL daemon (macOS launchctl kickstart, Linux"
    echo "    systemctl restart). Agent sessions hosted by k2-ptyd keep running."
    echo "    --sessions: end the agent sessions too (they start fresh)."
    echo "    --host:  restart a REMOTE daemon with no GUI by POSTing"
    echo "             <base-url>/cli/daemon/restart (e.g. --host https://<sub>.$_K2_ZONE)."
    echo "             Authorizes with the owner token OR an Owner/Admin connect-user"
    echo "             session token. Without one: this computer's own, when the"
    echo "             address is this computer's or allowed (allow-host)."
    echo "    --token-stdin: read the token from stdin. A token on the command line"
    echo "             (--token <token>) is visible to other users on this machine."
    echo "    --wait:  after the restart is accepted, poll <base>/boot-status every"
    echo "             ~2s up to ~60s until phase=ready, then print the version it"
    echo "             came back on. Timeout → message + non-zero exit."
}

# k2 daemon allow-host [<address>] [--remove <address>]: the addresses the
# owner token may go to besides this computer (_k2_settle_owner_token). A
# person's choice: an agent's session can't make it.
cmd_daemon_allow_host() {
    local url="" remove=0 f
    while [ $# -gt 0 ]; do
        case "$1" in
            --remove) remove=1; shift ;;
            -*) echo "daemon allow-host: unknown argument: $1" >&2; exit 2 ;;
            *) [ -z "$url" ] || { echo "daemon allow-host: one address at a time" >&2; exit 2; }; url="$1"; shift ;;
        esac
    done
    f="$(_k2_owner_hosts_file)"
    if [ -z "$url" ]; then
        [ "$remove" = 0 ] || { echo "daemon allow-host: --remove needs an address" >&2; exit 2; }
        # Only lines that can be an address, whatever is in the file.
        if [ ! -f "$f" ] || [ -L "$f" ] || ! sed $'s/\r$//' "$f" | LC_ALL=C grep -E '^https?://[]a-z0-9._:[-]+$'; then
            echo "No address is allowed: this computer's key stays on this computer."
        fi
        return 0
    fi
    if _k2_in_agent_session; then
        echo "Error: which addresses get this computer's key is a person's choice, not an agent's session's." >&2
        exit 3
    fi
    _k2_address "$url" || { _k2_not_an_address "this"; exit 2; }
    if [ -f "$f" ] && [ ! -r "$f" ]; then echo "Error: couldn't read $f, so nothing was changed" >&2; exit 1; fi
    if [ "$remove" = 1 ]; then
        _k2_owner_host_allowed "$_K2_ADDR_KEY" || { echo "Not allowed before: $_K2_ADDR_KEY"; return 0; }
        _k2_owner_hosts_write remove "$_K2_ADDR_KEY" || { echo "Error: couldn't write $f" >&2; exit 1; }
        echo "Removed: $_K2_ADDR_KEY"
        return 0
    fi
    _k2_owner_hosts_write add "$_K2_ADDR_KEY" || { echo "Error: couldn't write $f" >&2; exit 1; }
    echo "Allowed: this computer's key may go to $_K2_ADDR_KEY"
}

cmd_daemon_status() {
    local as_json=0
    [ "${1:-}" = "--json" ] && as_json=1
    # With another server named, nobody reads this as that one's.
    _daemon_only_here "k2 daemon status"
    if [ "$(_daemon_os)" = "linux" ]; then
        _daemon_status_linux "$as_json"
        return $?
    fi

    local installed="no"
    [ -f "$_daemon_plist" ] && installed="yes"

    # launchctl `print` returns info on the loaded service, including
    # the PID when it's running. Extract just the PID for a clean one-
    # line summary.
    local uid pid="" running="no" last_exit_code=""
    uid=$(id -u)
    local print_output
    print_output=$(launchctl print "gui/${uid}/${_daemon_label}" 2>/dev/null || true)
    if [ -n "$print_output" ]; then
        # POSIX classes, not \s — macOS ships BWK awk where \s never
        # matches, which made "Running: no" while the daemon was up.
        pid=$(printf '%s\n' "$print_output" | awk -F'=' '/^[[:space:]]*pid[[:space:]]*=/{gsub(/ /,"",$2); print $2; exit}')
        last_exit_code=$(printf '%s\n' "$print_output" | awk -F'=' '/^[[:space:]]*last exit code[[:space:]]*=/{gsub(/^[ \t]+|[ \t]+$/,"",$2); print $2; exit}')
        [ -n "$pid" ] && [ "$pid" != "0" ] && running="yes"
    fi

    local port="" token_present="no" boot="" ptyd="" threads=""
    [ -f "$_daemon_port_file" ] && port=$(cat "$_daemon_port_file" 2>/dev/null | tr -d '[:space:]')
    [ -f "$_daemon_token_file" ] && [ -s "$_daemon_token_file" ] && token_present="yes"
    boot=$(_daemon_boot_status "$port")
    ptyd=$(_daemon_status_ptyd "$boot")
    threads=$(_daemon_status_threads "$boot")

    if [ "$as_json" = "1" ]; then
        _daemon_status_json installed "$installed" running "$running" pid "${pid:-}" port "${port:-}" \
            token "$token_present" last_exit_code "${last_exit_code:-}" plist "$_daemon_plist" log "$_daemon_stdout_log" \
            ptyd "$([ -n "$ptyd" ] && printf '%s' "${ptyd%%$'\t'*}")" adopted "$([ -n "$ptyd" ] && printf '%s' "${ptyd##*$'\t'}")" \
            ${threads:+threads} ${threads:+"$threads"}
        return 0
    fi

    echo "K2 Daemon"
    echo "  Installed:     $installed  ($_daemon_plist)"
    echo "  Running:       $running$([ "$running" = "yes" ] && echo "  (PID $pid)")"
    if [ "$running" = "yes" ]; then
        [ -n "$port" ] && echo "  Port:          $port"
        echo "  Auth token:    $([ "$token_present" = "yes" ] && echo "present" || echo "missing")"
    fi
    _daemon_status_ptyd_lines "$ptyd"
    [ -z "$threads" ] || echo "  Threads:       $threads"
    if [ -n "$last_exit_code" ] && [ "$last_exit_code" != "0" ]; then
        echo "  Last exit code: $last_exit_code  (launchd restarted after a non-zero exit)"
    fi
    echo "  Log file:      $_daemon_stdout_log"
    if [ "$installed" = "no" ]; then
        echo ""
        echo "  Daemon plist is not installed. Open K2 → Settings → General → Advanced → K2 server"
        echo "  to install the launch agent."
    fi
}

# P82: `k2 daemon status` on Linux (systemd user or system unit, or none).
_daemon_status_linux() {
    local as_json="$1" su="" scope="" unit="" active="unknown" pid="" port="" token_present="no"
    su=$(_daemon_linux_unit) || su=""
    if [ -n "$su" ]; then
        scope=${su%% *}; unit=${su#* }
        active=$(_daemon_systemctl "$scope" is-active "$unit" 2>/dev/null) || true
        pid=$(_daemon_systemctl "$scope" show -p MainPID --value "$unit" 2>/dev/null) || true
        [ "$pid" = "0" ] && pid=""
    fi
    [ -f "$_daemon_port_file" ] && port=$(tr -d '[:space:]' < "$_daemon_port_file" 2>/dev/null)
    [ -f "$_daemon_token_file" ] && [ -s "$_daemon_token_file" ] && token_present="yes"
    local boot ptyd threads
    boot=$(_daemon_boot_status "$port")
    ptyd=$(_daemon_status_ptyd "$boot")
    threads=$(_daemon_status_threads "$boot")
    if [ "$as_json" = "1" ]; then
        _daemon_status_json installed "$([ -n "$unit" ] && echo yes || echo no)" \
            running "$([ "$active" = "active" ] && echo yes || echo no)" \
            pid "${pid:-}" port "${port:-}" token "$token_present" unit "${unit:-}" scope "${scope:-}" log "$_daemon_stdout_log" \
            ptyd "$([ -n "$ptyd" ] && printf '%s' "${ptyd%%$'\t'*}")" adopted "$([ -n "$ptyd" ] && printf '%s' "${ptyd##*$'\t'}")" \
            ${threads:+threads} ${threads:+"$threads"}
        return 0
    fi
    echo "K2 Daemon"
    if [ -z "$unit" ]; then
        echo "  Unit:          none found (k2-daemon.service, user or system)"
    else
        echo "  Unit:          $unit ($scope)"
        echo "  State:         ${active:-unknown}$([ -n "$pid" ] && echo "  (PID $pid)")"
    fi
    [ -n "$port" ] && echo "  Port:          $port"
    echo "  Auth token:    $([ "$token_present" = "yes" ] && echo "present" || echo "missing")"
    _daemon_status_ptyd_lines "$ptyd"
    [ -z "$threads" ] || echo "  Threads:       $threads"
}

# `k2 daemon start` on Linux: the unit `k2 daemon status` finds. A user
# unit is started; a system unit needs root, so only the line to run is
# printed; with no unit, there is nothing to start until `k2 daemon install`.
_daemon_start_linux() {
    local su scope unit
    su=$(_daemon_linux_unit) || su=""
    if [ -z "$su" ]; then
        echo "daemon start: no systemd unit for the daemon (k2-daemon.service, user or system)." >&2
        echo "Install it first: k2 daemon install" >&2
        exit 1
    fi
    scope=${su%% *}; unit=${su#* }
    if [ "$scope" = "system" ]; then
        echo "Starting a system unit needs root: sudo systemctl start $unit" >&2
        exit 1
    fi
    if _daemon_systemctl user start "$unit"; then
        echo "Daemon started ($unit)."
        return 0
    fi
    exit 1
}

cmd_daemon_start() {
    if [ "$(_daemon_os)" = "linux" ]; then
        _daemon_start_linux
        return $?
    fi
    if [ ! -f "$_daemon_plist" ]; then
        echo "Daemon plist not installed at $_daemon_plist" >&2
        echo "Open K2 → Settings → General → Advanced → K2 server → Install." >&2
        exit 1
    fi
    # `launchctl load -w` is persistent across reboots. On an already-
    # loaded plist it returns a harmless "service already loaded" which
    # we swallow.
    local err
    err=$(launchctl load -w "$_daemon_plist" 2>&1) || true
    # The menu-bar icon's Quit daemon also unloads the icon's own job. Load
    # it again when the desktop app installed it on this Mac (never installs).
    local helper_plist="$HOME/Library/LaunchAgents/dev.k2.menubar.plist"
    if [ -f "$helper_plist" ]; then
        launchctl load -w "$helper_plist" >/dev/null 2>&1 || true
    fi
    if echo "$err" | grep -q "service already loaded\|Load failed: 37"; then
        echo "Daemon already running."
        return 0
    fi
    if [ -n "$err" ]; then
        echo "launchctl load: $err" >&2
    fi
    echo "Daemon started."
}

# _daemon_only_here WHAT: WHAT works on this computer's own service only. With
# K2_HOST naming another server nothing is done: the line, and exit 1.
_daemon_only_here() {
    [ -n "$_K2_ELSEWHERE" ] || return 0
    echo "Error: K2_HOST or K2_PORT names another server ($BASE_URL), and $1 works on this computer only, so nothing was done. For this computer, run it without them." >&2
    exit 1
}

# Quitting the daemon ENDS its agent sessions (prd-k2-ptyd-v1 L2); use
# `k2 daemon restart` to keep them running.
cmd_daemon_stop() {
    local keep=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --keep-agents) keep=1; shift ;;
            *) echo "{\"error\":\"usage\",\"hint\":\"k2 daemon stop [--keep-agents]\"}" >&2; exit 2 ;;
        esac
    done
    _daemon_only_here "k2 daemon stop"
    if [ "$keep" = "1" ]; then
        _daemon_stop_keeping_agents
        return $?
    fi
    case "$(_daemon_os)" in
        linux)
            local su scope unit pend
            su=$(_daemon_linux_unit) || su=""
            if [ -n "$su" ] && pend=$(_daemon_slice_pending "${su%% *}" "${su#* }"); then
                echo "Note: the daemon runs in ${pend%% *} but its unit says ${pend#* }. While processes from this run live (frpc, published services), k2 daemon start fails; reboot the box to start it in the new slice." >&2
            fi
            [ -n "$su" ] || _k2_hear_this_computer || exit 1
            _daemon_write_stop_intent cli || true
            if [ -z "$su" ]; then
                # No systemd unit (a supervisor-less box, dev): ask the daemon.
                if _daemon_local_post /cli/daemon/stop 2>/dev/null | grep -q '"stopping":true'; then
                    echo "Daemon stopped (its agents were ended)."
                    return 0
                fi
                rm -f "$K2_HOME/run/stop-intent.json"
                echo "Daemon was not running (no systemd unit, and nothing answered at $BASE_URL)."
                return 0
            fi
            scope=${su%% *}; unit=${su#* }
            if _daemon_systemctl "$scope" stop "$unit"; then
                echo "Daemon stopped ($unit; its agents were ended)."
                return 0
            fi
            rm -f "$K2_HOME/run/stop-intent.json"
            if [ "$scope" = "system" ]; then
                echo "Stopping a system unit needs root: sudo systemctl stop $unit" >&2
            fi
            exit 1
            ;;
        windows)
            _k2_hear_this_computer || exit 1
            if _daemon_local_post /cli/daemon/stop 2>/dev/null | grep -q '"stopping":true'; then
                echo "Daemon stopped (its agents were ended)."
                return 0
            fi
            echo "daemon stop: the daemon did not answer at $BASE_URL" >&2
            exit 1
            ;;
    esac
    if [ ! -f "$_daemon_plist" ]; then
        echo "Daemon plist not installed; nothing to stop."
        return 0
    fi
    _daemon_write_stop_intent cli || true
    local err
    err=$(launchctl unload -w "$_daemon_plist" 2>&1) || true
    if echo "$err" | grep -qi "Could not find\|No such"; then
        echo "Daemon was not running."
        return 0
    fi
    if [ -n "$err" ]; then
        echo "launchctl unload: $err" >&2
    fi
    echo "Daemon stopped."
}

# Poll <base>/boot-status until phase=ready (or timeout). On success prints
# "Daemon back up on <version>" and returns 0; on timeout prints a message
# and returns 1. boot-status answers without a token, but a remote host in
# ghost mode tells only a signed-in caller its version (PRD boot-status-
# ghost), so the token rides `Authorization: Bearer` (curl config on stdin,
# never argv) when one is given.
# Args: $1 = base URL (no trailing slash), $2 = token (optional).
# Polls every ~2s up to ~60s.
_daemon_wait_ready() {
    local base="$1" token="${2:-}"
    local attempt=0 max_attempts=30 status_json phase version _K2_CFG=""
    _k2_cfg_add url "${base}/boot-status"
    if [ -n "$token" ]; then
        _k2_cfg_add header "Authorization: Bearer ${token}"
    fi
    # Give the supervisor a moment to tear down the old process before the
    # first poll, so we don't immediately see the OUTGOING daemon as ready.
    sleep 2
    while [ "$attempt" -lt "$max_attempts" ]; do
        status_json=$(_k2_curl "$_K2_CFG" -s \
            --connect-timeout 3 --max-time 5 2>/dev/null) || true
        case "$status_json" in
            *'"phase":"ready"'*|*'"phase": "ready"'*)
                version=$(printf '%s' "$status_json" \
                    | grep -o '"version"[[:space:]]*:[[:space:]]*"[^"]*"' \
                    | head -1 \
                    | sed 's/.*"version"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/')
                if [ -n "$version" ]; then
                    echo "Daemon back up on ${version}"
                else
                    echo "Daemon back up (version unknown)"
                fi
                return 0
                ;;
        esac
        attempt=$((attempt + 1))
        sleep 2
    done
    echo "daemon restart --wait: timed out after ~60s waiting for ${base} to report phase=ready" >&2
    return 1
}

cmd_daemon_restart() {
    # Two modes:
    #   LOCAL  (default): launchctl kickstart the local launch agent.
    #   REMOTE (--host):  POST /cli/daemon/restart to a remote K2 daemon
    #                     (e.g. over K2 Connect at https://<sub>.k2.dev),
    #                     no GUI required. The remote route is supervisor-
    #                     agnostic — it triggers graceful shutdown and the
    #                     remote supervisor (launchd/systemd) respawns it.
    local host="" token="" token_stdin=0 wait=0 end_agents=0
    while [ $# -gt 0 ]; do
        case "$1" in
            # k2-ptyd P57: a restart keeps agent sessions running; with
            # --sessions they are ended and start fresh.
            --sessions) end_agents=1; shift ;;
            # A value flag with no word after it is a usage error (exit 2),
            # in the house line "Error: <flag> takes a value".
            --host)  [ $# -ge 2 ] || { echo "Error: --host takes a value" >&2; exit 2; }; host="$2"; shift 2 ;;
            --host=*) host="${1#--host=}"; shift ;;
            --token) [ $# -ge 2 ] || { echo "Error: --token takes a value" >&2; exit 2; }; token="$2"; shift 2 ;;
            --token=*) token="${1#--token=}"; shift ;;
            --token-stdin) token_stdin=1; shift ;;
            --wait) wait=1; shift ;;
            *) echo "daemon restart: unknown argument: $1" >&2; exit 2 ;;
        esac
    done
    # --token-stdin reads the token from stdin: a token on the command
    # line is visible to other users on this machine.
    if [ "$token_stdin" = 1 ]; then
        [ -z "$token" ] || { echo "daemon restart: --token-stdin or --token, not both" >&2; exit 2; }
        _cli_read_secret_stdin "Token: "
        token="$_K2_SECRET"; _K2_SECRET=""
        [ -n "$token" ] || { echo "daemon restart: --token-stdin: no token on stdin" >&2; exit 2; }
    fi

    # ── REMOTE restart ────────────────────────────────────────────────
    if [ -n "$host" ]; then
        # As it is named: a refused connection is never tried at another port.
        _K2_PORT_FIXED=1
        _k2_address "$host" || { _k2_not_an_address "--host"; exit 2; }
        # The owner token goes over plain http only to this computer (a
        # --host with no scheme is plain http too: curl guesses it).
        _k2_refuse_plain_http "$host" || exit 2
        # With no --token: an agent's session sends its passport (never
        # daemon.token); a plain owner shell the owner token on this
        # computer, where it may go (_k2_owner_token_for_url).
        if [ -z "$token" ]; then
            if [ -n "${SCOPED_TOKEN:-}" ]; then
                token="$SCOPED_TOKEN"
            elif _k2_in_agent_session; then
                # An agent's session never sends the owner token by itself.
                _k2_no_owner_token_for "$_K2_ADDR_KEY"
                exit 1
            else
                _k2_owner_token_for_url "$host" daemon.token || exit 1
                token="$_K2_OWNER_TOKEN"
                host="$_K2_OWNER_BASE"
            fi
        fi
        if [ -z "$token" ]; then
            echo "daemon restart --host: no owner token (pass --token-stdin or populate $_daemon_token_file)" >&2
            exit 1
        fi
        # Strip a trailing slash so we don't emit a double-slash URL.
        local base="${host%/}"
        # OWNER-ONLY route: the token rides an Authorization header, no body.
        local resp _K2_CFG=""
        local q=""
        [ "$end_agents" = "1" ] && q="?end_agents=1"
        _k2_cfg_add url "${base}/cli/daemon/restart${q}"
        _k2_cfg_auth "$token"
        resp=$(_k2_curl "$_K2_CFG" -s -X POST \
            --connect-timeout 5 --max-time 30 2>/dev/null) || true
        if [ -z "$resp" ]; then
            echo "daemon restart --host: no response from ${base} (unreachable, or the daemon exited before flushing)" >&2
            exit 1
        fi
        # Friendly parse: success when the JSON carries "restarting":true.
        case "$resp" in
            *'"restarting":true'*)
                echo "Remote daemon at ${base} is restarting."
                echo "$resp"
                if [ "$wait" = "1" ]; then
                    _daemon_wait_ready "$base" "$token" || exit 1
                fi
                return 0
                ;;
            *'"error"'*|*'403'*|*'405'*)
                echo "daemon restart --host: rejected by ${base}: $resp" >&2
                exit 1
                ;;
            *)
                echo "daemon restart --host: unexpected response from ${base}: $resp" >&2
                exit 1
                ;;
        esac
    fi

    # ── LOCAL restart ─────────────────────────────────────────────────
    # --sessions: the daemon's own route ends the agents, then the
    # supervisor respawns it (every OS).
    _daemon_only_here "k2 daemon restart"
    if [ "$end_agents" = "1" ]; then
        _k2_hear_this_computer || exit 1
        if _daemon_local_post "/cli/daemon/restart?end_agents=1" 2>/dev/null | grep -q '"restarting":true'; then
            echo "Daemon restarting; its agent sessions were ended."
            [ "$wait" = "1" ] && { _daemon_wait_ready "$BASE_URL" || exit 1; }
            return 0
        fi
        echo "daemon restart --sessions: the daemon did not answer at $BASE_URL" >&2
        exit 1
    fi
    case "$(_daemon_os)" in
        linux|windows)
            local su="" scope unit
            [ "$(_daemon_os)" = "linux" ] && { su=$(_daemon_linux_unit) || su=""; }
            if [ -n "$su" ]; then
                scope=${su%% *}; unit=${su#* }
                if ! _daemon_systemctl "$scope" restart "$unit"; then
                    [ "$scope" = "system" ] && echo "Restarting a system unit needs root: sudo systemctl restart $unit" >&2
                    exit 1
                fi
                echo "Daemon restarted ($unit)."
            elif ! _k2_hear_this_computer; then
                exit 1
            elif _daemon_local_post /cli/daemon/restart 2>/dev/null | grep -q '"restarting":true'; then
                echo "Daemon restarting."
            else
                echo "daemon restart: no systemd unit found and the daemon did not answer at $BASE_URL" >&2
                exit 1
            fi
            [ "$wait" = "1" ] && { _daemon_wait_ready "$BASE_URL" || exit 1; }
            return 0
            ;;
    esac
    local uid
    uid=$(id -u)
    # `launchctl kickstart -k` sends SIGTERM and respawns (thanks to
    # KeepAlive=true). Cleaner than unload+load because the plist
    # config stays untouched.
    local err
    err=$(launchctl kickstart -k "gui/${uid}/${_daemon_label}" 2>&1) || true
    if echo "$err" | grep -qi "Could not find"; then
        # Fall through to a plain start for users who called `restart`
        # before the daemon was ever loaded.
        cmd_daemon_start
        return $?
    fi
    if [ -n "$err" ]; then
        echo "launchctl kickstart: $err" >&2
    fi
    echo "Daemon restarted."
    if [ "$wait" = "1" ]; then
        # Local daemon's own base URL (PORT is resolved at CLI startup).
        _daemon_wait_ready "$BASE_URL" || exit 1
    fi
}

# k2-ptyd (prd-k2-ptyd-v1 P67; on by default since 0.46.5): `k2 daemon
# survive [on|off|status]`. With it on, NEW agent sessions run under k2-ptyd and
# keep running through daemon updates, restarts and crashes; quitting the
# daemon still ends them. The switch is the daemon's own `terminal.ptyd`
# setting (Settings → General → Advanced shows the same toggle).
_daemon_survive_help() {
    echo "Usage: k2 daemon survive [on|off|status]"
    echo "  On by default: agents keep running through K2 updates, restarts and"
    echo "  crashes (macOS and Linux). Quitting the daemon still ends them."
    echo "  'off' makes new sessions stop with the daemon again."
}

cmd_daemon_survive() {
    local sub="${1:-status}" resp
    case "$sub" in on|off|status) _daemon_only_here "k2 daemon survive"; _k2_hear_this_computer || exit 1 ;; esac
    case "$sub" in
        on|off)
            # 0.46.20: the setting before the change (unset, on and auto
            # all mean on since 0.46.5), so `on` says whether running
            # sessions change at all; "?" when it can't be read.
            local prev="?"
            if [ "$sub" = "on" ]; then
                prev=$(cli_request "/cli/settings/get" 2>/dev/null | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "null")
    print(str((d.get("terminal") or {}).get("ptyd") or "") if isinstance(d, dict) and not d.get("error") else "?")
except Exception:
    print("?")
' 2>/dev/null) || prev="?"
            fi
            resp=$(cli_post_json "/cli/settings/update" "{\"terminal\":{\"ptyd\":\"$sub\"}}")
            printf '%s' "$resp" | SV_WANT="$sub" SV_PREV="$prev" python3 -c '
import json, os, sys
try:
    d = json.loads(sys.stdin.read() or "null")
except Exception:
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
if not isinstance(d, dict) or d.get("error"):
    print("Error: %s" % (d.get("error") if isinstance(d, dict) else d), file=sys.stderr); sys.exit(3)
got = ((d.get("terminal") or {}).get("ptyd") or "off")
if got != os.environ["SV_WANT"]:
    print("Error: the daemon kept terminal.ptyd=%s" % got, file=sys.stderr); sys.exit(1)
if got == "on":
    print("Agents keep running through updates and restarts: on.")
    print({"off": "New agent sessions run under k2-ptyd; sessions already running stop at the next restart.", "?": "New agent sessions run under k2-ptyd; any session started while this was off stops at the next restart."}.get(os.environ.get("SV_PREV", "?").strip().lower(), "Nothing changes for running sessions: they already run under k2-ptyd."))
else:
    print("Agents keep running through updates and restarts: off. New sessions stop with the daemon.")
' || exit $?
            ;;
        status)
            resp=$(cli_request "/cli/settings/get")
            local boot _K2_CFG=""
            _k2_cfg_add url "${BASE_URL}/boot-status"
            _k2_cfg_auth "$TOKEN"
            boot=$(_k2_curl "$_K2_CFG" -s --connect-timeout 3 --max-time 5 2>/dev/null || true)
            printf '%s\n%s' "$resp" "$boot" | python3 -c '
import json, sys
lines = sys.stdin.read().split("\n", 1)
try:
    s = json.loads(lines[0])
except Exception:
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
setting = ((s.get("terminal") or {}).get("ptyd") or "")
effective = "off" if setting.strip().lower() == "off" else "on"
print("Setting:  terminal.ptyd = %s (%s)" % (setting or "unset", effective))
try:
    b = json.loads(lines[1]) if len(lines) > 1 and lines[1].strip() else {}
except Exception:
    b = {}
if "ptyd" in b:
    print("Backend:  %s" % b["ptyd"])
    print("Adopted at the last boot: %s" % b.get("adopted", 0))
'
            ;;
        -h|--help|help)
            _daemon_survive_help
            ;;
        *)
            echo "Usage: k2 daemon survive [on|off|status]" >&2
            exit 2
            ;;
    esac
}

# 0.47.6: `k2 daemon host-restart [status] [--wait <seconds>] [--anyway]`.
# On a Mac, agents get Accessibility and Screen Recording through the app
# that started the terminal host (k2-ptyd); one started by another app
# keeps them from agents until it restarts. GET /cli/daemon/host-restart
# says who started it; POST starts a planned restart in the daemon (agents
# get --wait seconds to end their turn, every session ends, a fresh host,
# each main agent resumes), then this polls the GET until it ends.
_daemon_host_restart_help() {
    echo "Usage: k2 daemon host-restart [status] [--wait <seconds>] [--anyway]"
    echo "  Restart the terminal host (k2-ptyd) from this daemon. On a Mac, agents get"
    echo "  Accessibility and Screen Recording through the app that started the host;"
    echo "  one started by another app (such as the app this one replaced) keeps them"
    echo "  from agents until it restarts."
    echo "  Every agent and terminal tab ends. Each workspace's main agent comes back"
    echo "  and resumes its conversation; other tabs come back when opened. Agents get"
    echo "  up to --wait seconds (default 30, at most 90) to finish their turn; a turn"
    echo "  still running then is cut."
    echo "  status    Who started the terminal host, and the last restart."
    echo "  --anyway  Restart it even when this app started it."
    echo "  The owner or an admin, from a terminal outside K2 (Settings → General →"
    echo "  Advanced has the same button)."
}

# The status lines for GET /cli/daemon/host-restart's answer (stdin).
_daemon_host_status_py='
import json, sys
try:
    d = json.loads(sys.stdin.read() or "null")
except Exception:
    d = None
if not isinstance(d, dict):
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
e = d.get("error")
if e:
    hint = e.get("hint") if isinstance(e, dict) else None
    print("Error: %s" % (hint or (e.get("code") if isinstance(e, dict) else e)), file=sys.stderr)
    sys.exit(3 if isinstance(e, dict) and e.get("code") in ("owner_only", "unauthorized") else 1)
origin = str(d.get("origin") or "unknown")
if d.get("restartNeeded") is True:
    print("Terminal host: started by another app (%s). Agents can'"'"'t get Accessibility or Screen Recording until it restarts: k2 daemon host-restart" % origin)
elif origin == "same_app":
    print("Terminal host: started by this app.")
elif origin == "no_host":
    print("Terminal host: not running (the next agent starts it).")
else:
    print("Terminal host: nothing to fix (%s)." % origin)
ax = d.get("agentsAccessibility")
if ax is True:
    print("Agents'"'"' Accessibility: allowed.")
elif ax is False:
    print("Agents'"'"' Accessibility: not allowed. In System Settings → Privacy & Security → Accessibility, turn on K2 Daemon.")
run = d.get("run")
if isinstance(run, dict) and run.get("state"):
    print("Last restart: %s (%d main agent(s) resumed, %d session(s) ended)." % (run.get("state"), len(run.get("resumed") or []), int(run.get("sessionsEnded") or 0)))
    for w in run.get("warnings") or []:
        print("Note: %s" % w)
'

# The end of a run (the GET's answer on stdin): what happened, its exit.
_daemon_host_done_py='
import json, sys
try:
    d = json.loads(sys.stdin.read() or "null")
except Exception:
    d = None
run = d.get("run") if isinstance(d, dict) else None
if not isinstance(run, dict):
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
if run.get("state") == "failed":
    print("Error: %s" % (run.get("error") or "the restart failed"), file=sys.stderr); sys.exit(1)
print("Done. The new terminal host is pid %s. %d main agent(s) resumed their conversation." % (run.get("newPtydPid") or "?", len(run.get("resumed") or [])))
cut = int(run.get("cutMidTurn") or 0)
if cut:
    print("%d turn(s) were cut; those agents resume the conversation, not the turn." % cut)
later = int(run.get("leftForLater") or 0)
if later:
    print("%d other session(s) come back when their tab opens or their heartbeat fires." % later)
for f in run.get("resumeFailed") or []:
    if isinstance(f, list) and len(f) == 2:
        print("Not resumed: %s: %s" % (f[0], f[1]))
for w in run.get("warnings") or []:
    print("Note: %s" % w)
'

cmd_daemon_host_restart() {
    local status=0 wait="30" anyway="false"
    while [ $# -gt 0 ]; do
        case "$1" in
            status) status=1 ;;
            --anyway) anyway="true" ;;
            --wait)
                [ $# -ge 2 ] || { echo "Error: --wait takes a number of seconds" >&2; exit 2; }
                wait="$2"; shift ;;
            *) echo "Usage: k2 daemon host-restart [status] [--wait <seconds>] [--anyway]" >&2; exit 2 ;;
        esac
        shift
    done
    case "$wait" in
        ''|*[!0-9]*) echo "Error: --wait takes a whole number of seconds from 0 to 90" >&2; exit 2 ;;
    esac
    if [ "${#wait}" -gt 2 ] || [ "$wait" -gt 90 ]; then
        echo "Error: --wait takes a whole number of seconds from 0 to 90" >&2; exit 2
    fi
    _daemon_only_here "k2 daemon host-restart"
    _k2_hear_this_computer || exit 1
    local resp
    if [ "$status" = "1" ]; then
        resp=$(cli_request "/cli/daemon/host-restart")
        printf '%s' "$resp" | python3 -c "$_daemon_host_status_py" || exit $?
        return 0
    fi
    resp=$(cli_post_json "/cli/daemon/host-restart" "{\"drainSeconds\":$((10#$wait)),\"anyway\":$anyway}")
    local rc=0
    printf '%s' "$resp" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "null")
except Exception:
    d = None
if not isinstance(d, dict):
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
e = d.get("error")
if isinstance(e, dict) and e.get("code") == "not_needed":
    print("Nothing to fix: this app started the terminal host. --anyway restarts it all the same."); sys.exit(10)
if e:
    hint = e.get("hint") if isinstance(e, dict) else None
    print("Error: %s" % (hint or (e.get("code") if isinstance(e, dict) else e)), file=sys.stderr)
    sys.exit(3 if isinstance(e, dict) and e.get("code") in ("owner_only", "unauthorized") else 1)
if d.get("started") is not True:
    print("Error: the K2 daemon gave no usable answer", file=sys.stderr); sys.exit(1)
print("Restarting the terminal host. Agents get up to %s s to finish their turn; then every agent and terminal tab ends." % d.get("drainSeconds"))
' || rc=$?
    [ "$rc" = "10" ] && return 0
    [ "$rc" = "0" ] || exit "$rc"
    # Poll the run until it ends: the drain, then up to 3 minutes.
    local deadline=$((SECONDS + 10#$wait + 180)) state=""
    while :; do
        resp=$(cli_request "/cli/daemon/host-restart" 2>/dev/null || true)
        state=$(printf '%s' "$resp" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "null")
    print("running" if d.get("running") else "ended")
except Exception:
    print("")
' 2>/dev/null || true)
        [ "$state" = "ended" ] && break
        if [ "$SECONDS" -ge "$deadline" ]; then
            echo "Error: no word on the restart after $((10#$wait + 180)) s (k2 daemon host-restart status)" >&2
            exit 1
        fi
        sleep 2
    done
    printf '%s' "$resp" | python3 -c "$_daemon_host_done_py" || exit $?
}

cmd_daemon_log() {
    local tail_n="200"
    local follow=0
    while [[ $# -gt 0 ]]; do
        case "$1" in
            # No word after it is a usage error, exit 2, and nothing runs
            # (0.46.17: it stopped on "$2: unbound variable").
            --tail|-n) [ $# -ge 2 ] || { echo "Error: $1 takes a number" >&2; exit 2; }; tail_n="$2"; shift 2 ;;
            --follow|-f) follow=1; shift ;;
            *) shift ;;
        esac
    done
    _daemon_only_here "k2 daemon log"
    if [ ! -f "$_daemon_stdout_log" ]; then
        echo "No daemon log yet at $_daemon_stdout_log"
        return 0
    fi
    if [ "$follow" = "1" ]; then
        tail -n "$tail_n" -f "$_daemon_stdout_log"
    else
        tail -n "$tail_n" "$_daemon_stdout_log"
    fi
}

# Whether the unit is down: `systemctl is-active` says inactive (or failed:
# its process ended with an error, so it is down too).
_daemon_unit_down() {
    local st
    st=$(_daemon_systemctl "$1" is-active "$2" 2>/dev/null) || true
    case "$st" in inactive|failed) return 0 ;; esac
    return 1
}

# Whether the unit is down and won't start again at boot (not enabled).
_daemon_unit_off() {
    _daemon_unit_down "$1" "$2" || return 1
    ! _daemon_systemctl "$1" is-enabled "$2" >/dev/null 2>&1
}

# Linux: `k2 daemon uninstall` takes the daemon's files away only once its
# unit (found as `k2 daemon status` finds it) is down. A user unit is
# stopped and disabled here, and checked. A system unit needs root: unless
# it is already down and disabled, the lines to run are printed and nothing
# is removed. Removing the port and token files under a running daemon
# leaves it running with no way for k2 to reach it.
cmd_daemon_uninstall() {
    local force=0 su="" scope="" unit="" a
    for a in "$@"; do
        case "$a" in --yes|-y) force=1 ;; esac
    done
    if [ "$(_daemon_os)" = "linux" ]; then
        su=$(_daemon_linux_unit) || su=""
        if [ -n "$su" ]; then
            scope=${su%% *}; unit=${su#* }
        fi
        if [ "$scope" = "system" ] && ! _daemon_unit_off system "$unit"; then
            echo "The daemon's unit is a system unit ($unit): stopping and disabling it needs root. Nothing was removed." >&2
            echo "Run:" >&2
            echo "  sudo systemctl stop $unit" >&2
            echo "  sudo systemctl disable $unit" >&2
            echo "then run k2 daemon uninstall again." >&2
            exit 1
        fi
    fi
    if [ "$force" != "1" ]; then
        if [ "$scope" = "user" ]; then
            echo "This will stop and disable the K2 daemon's systemd unit ($unit) and remove its port and token files."
        else
            echo "This will remove the K2 daemon launch agent and stop the daemon."
        fi
        echo "Your workspace data (~/$_K2_HOME_NAME database + agent files) is preserved."
        printf "Proceed? [y/N] "
        read -r answer
        case "$answer" in
            y|Y|yes|YES) ;;
            *) echo "Cancelled."; return 1 ;;
        esac
    fi
    if [ "$scope" = "user" ]; then
        # A stop, not a restart: its agents end (as `k2 daemon stop`).
        _daemon_write_stop_intent cli || true
        if ! _daemon_systemctl user stop "$unit"; then
            rm -f "$K2_HOME/run/stop-intent.json"
            echo "daemon uninstall: systemctl --user stop $unit failed. Nothing was removed." >&2
            exit 1
        fi
        if ! _daemon_systemctl user disable "$unit"; then
            echo "daemon uninstall: systemctl --user disable $unit failed. Nothing was removed." >&2
            exit 1
        fi
        if ! _daemon_unit_down user "$unit"; then
            rm -f "$K2_HOME/run/stop-intent.json"
            echo "daemon uninstall: $unit is still running after the stop. Nothing was removed." >&2
            exit 1
        fi
    fi
    if [ -f "$_daemon_plist" ]; then
        launchctl unload -w "$_daemon_plist" 2>/dev/null || true
        rm -f "$_daemon_plist"
    fi
    rm -f "$_daemon_port_file" "$_daemon_token_file"
    echo "Daemon uninstalled."
}

