#!/usr/bin/env bash
# Stop being a K2 compute node (macOS). Reverses install-node-macos.sh:
# boots out the LaunchDaemon (running jobs are killed), removes the plist,
# the hidden user _k2node and its home /var/k2node, the iPhone service
# (dev.k2.simhost, the user _k2sim, /var/k2sim, the group k2simctl), the binary and,
# unless --keep-config, /etc/k2-node and the k2nodectl group. The
# human's home stays private (chmod 700) — that's yours to undo.
# Remove the node on the controller too: k2 compute node remove <name>
set -euo pipefail
cd /

NODE_USER="_k2node"
HOME_DIR="/var/k2node"
CONFIG_DIR="/etc/k2-node"
BIN_DIR="/Library/Application Support/K2/node"
PLIST="/Library/LaunchDaemons/dev.k2.node.plist"
KEEP_CONFIG=0

die() { echo "uninstall-node-macos: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
    case "$1" in
        --keep-config) KEEP_CONFIG=1; shift ;;
        -h|--help) sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done
[ "$(uname -s)" = "Darwin" ] || die "macOS only"
[ "$(id -u)" = "0" ] || die "run as root (sudo)"

# Folder $1 as a list of mounts has it: the parent's real path and its name.
real_path() {
    local d="${1%/*}/"
    case "$1/" in /|*//*|*/./*|*/../*|[!/]*) die "'$1' isn't a plain full path, so what is mounted there can't be looked up. Not deleted: $1" ;; esac
    [ ! -d "$d" ] || d="$(cd -P -- "$d" >/dev/null && pwd -P)/" || die "can't go into $d. Not deleted: $1"
    printf '%s\n' "${d%/}/${1##*/}"
}

# Something mounted at or below a folder would be emptied with it, so what
# is mounted there is looked up first (`mount`: "<what> on <place> (…)", by
# its real path: /var and /etc are links to /private).
mounted_in() {
    local d list out=""
    list="$(mount)" && [ -n "$list" ] || die "can't list the mounts, so what is mounted below $1 isn't known. Not deleted: $*"
    for d in "$@"; do
        d="$(real_path "$d")" || exit 1
        out+="$(grep -F -e " on $d (" -e " on $d/" -e " on /private$d (" -e " on /private$d/" \
            -e " on /System/Volumes/Data$d (" -e " on /System/Volumes/Data$d/" <<< "$list")"$'\n' ||
            [ "$?" = 1 ] || die "can't read the list of mounts. Not deleted: $*"
    done
    sed -e '/^$/d' -e 's/^/    /' <<< "$out" | sort -u
}
UNMOUNT_HELP="What lies there would be deleted too. Take each one off (sudo umount <place>); then run this again. What was mounted there keeps its files."

# Only ever delete the paths this installer made, never through a mount.
safe_rm() {
    local m
    case "$1" in
        /var/k2node|/var/k2sim|/etc/k2-node|"/Library/Application Support/K2/node"|/var/db/k2-node-admin) ;;
        *) die "refusing to delete $1" ;;
    esac
    m="$(mounted_in "$1")" || exit 1
    [ -z "$m" ] || die "not deleted: $1, something is mounted there now:"$'\n'"$m"$'\n'"$UNMOUNT_HELP"
    rm "$RM_FLAGS" -- "$1"
}

# Does this system's rm take -x (stay on the disk)? Tried on a folder of our
# own before anything is changed; without it the look above is what counts.
RM_FLAGS=-rfx
try="$(mktemp -d "${TMPDIR:-/tmp}/k2-node-uninstall.XXXXXX")" || die "can't make a temporary folder; nothing was changed"
mkdir "$try/x"
{ rm "$RM_FLAGS" -- "$try/x" 2>/dev/null && [ ! -e "$try/x" ]; } || RM_FLAGS=-rf
rm -rf -- "$try"

DOOMED=(/var/k2sim "$HOME_DIR" "$BIN_DIR")
[ "$KEEP_CONFIG" = "1" ] || DOOMED+=("$CONFIG_DIR" /var/db/k2-node-admin)
MOUNTED="$(mounted_in "${DOOMED[@]}")" || exit 1
[ -z "$MOUNTED" ] || die "nothing was changed. Something is mounted in a folder this deletes:"$'\n'"$MOUNTED"$'\n'"$UNMOUNT_HELP"

launchctl bootout system/dev.k2.simhost 2>/dev/null || true
rm -f /Library/LaunchDaemons/dev.k2.simhost.plist
pkill -KILL -u _k2sim 2>/dev/null || true
dscl . -read /Users/_k2sim >/dev/null 2>&1 && dscl . -delete /Users/_k2sim
dscl . -read /Groups/_k2sim >/dev/null 2>&1 && dscl . -delete /Groups/_k2sim
dscl . -read /Groups/k2simctl >/dev/null 2>&1 && dscl . -delete /Groups/k2simctl
safe_rm /var/k2sim
launchctl bootout system/dev.k2.node 2>/dev/null || true
launchctl bootout system/dev.k2.node-admin 2>/dev/null || true
rm -f "$PLIST" /Library/LaunchDaemons/dev.k2.node-admin.plist /var/run/k2-node-admin.sock
pkill -KILL -u "$NODE_USER" 2>/dev/null || true
dscl . -read "/Users/$NODE_USER" >/dev/null 2>&1 && dscl . -delete "/Users/$NODE_USER"
dscl . -read "/Groups/$NODE_USER" >/dev/null 2>&1 && dscl . -delete "/Groups/$NODE_USER"
safe_rm "$HOME_DIR"
safe_rm "$BIN_DIR"
if [ "$KEEP_CONFIG" = "0" ]; then
    safe_rm "$CONFIG_DIR"
    dscl . -read /Groups/k2nodectl >/dev/null 2>&1 && dscl . -delete /Groups/k2nodectl
    safe_rm /var/db/k2-node-admin
fi
echo "Removed the compute node. Also run on the controller: k2 compute node remove <name>"
