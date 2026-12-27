#!/usr/bin/env bash
# Stop being a K2 compute node (Linux). Reverses install-node-linux.sh:
# stops the service (running jobs are killed), removes the unit, the user
# k2node and its home (key, ledger, job trees, mirrors, warm slots,
# toolchains), the binary and, unless --keep-config, /etc/k2-node and the
# k2nodectl group. Remove the node on the controller too:
#   k2 compute node remove <name>
set -euo pipefail
cd /

NODE_USER="k2node"
HOME_DIR="/var/lib/k2node"
CONFIG_DIR="/etc/k2-node"
BIN="/usr/local/libexec/k2-node"
UNIT="/etc/systemd/system/k2-node.service"
KEEP_CONFIG=0

die() { echo "uninstall-node-linux: $*" >&2; exit 1; }
while [ $# -gt 0 ]; do
    case "$1" in
        --keep-config) KEEP_CONFIG=1; shift ;;
        -h|--help) sed -n '2,7p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "unknown argument: $1" ;;
    esac
done
[ "$(uname -s)" = "Linux" ] || die "Linux only"
[ "$(id -u)" = "0" ] || die "run as root (sudo)"

# Folder $1 as a list of mounts has it: the parent's real path and its name.
real_path() {
    local d="${1%/*}/"
    case "$1/" in /|*//*|*/./*|*/../*|[!/]*) die "'$1' isn't a plain full path, so what is mounted there can't be looked up. Not deleted: $1" ;; esac
    [ ! -d "$d" ] || d="$(cd -P -- "$d" >/dev/null && pwd -P)/" || die "can't go into $d. Not deleted: $1"
    printf '%s\n' "${d%/}/${1##*/}"
}

# Something mounted at or below a folder would be emptied with it, so what
# is mounted there is looked up first (the system's list, places by their
# real path; a bind mount from the same disk stands in it too).
MOUNT_LIST=/proc/self/mountinfo
mounted_in() {
    local d list out=""
    list="$(cat "$MOUNT_LIST")" && [ -n "$list" ] || die "can't read $MOUNT_LIST, so what is mounted below $1 isn't known. Not deleted: $*"
    for d in "$@"; do
        d="$(real_path "$d")" || exit 1
        d="${d//\\/\\134}" d="${d// /\\040}" d="${d//$'\t'/\\011}" d="${d//$'\n'/\\012}" # as the kernel writes it
        out+="$(d="$d" awk '$5 == ENVIRON["d"] || index($5, ENVIRON["d"] "/") == 1 { gsub(/\\040/, " ", $5); gsub(/\\011/, "\t", $5); gsub(/\\134/, "\\", $5); print "    " $5 }' <<< "$list")"$'\n' ||
            die "can't read the list of mounts. Not deleted: $*"
    done
    sed '/^$/d' <<< "$out" | sort -u
}
UNMOUNT_HELP="What lies there would be deleted too. Stop the node (sudo systemctl stop k2-node), take each one off (sudo umount <place>), and its line out of /etc/fstab if it has one; then run this again. What was mounted there keeps its files."

# Only ever delete the paths this installer made, never through a mount.
safe_rm() {
    local m
    case "$1" in
        /var/lib/k2node|/etc/k2-node|/usr/local/libexec/k2-node|/var/lib/k2-node-admin|/run/k2-node-packages) ;;
        *) die "refusing to delete $1" ;;
    esac
    m="$(mounted_in "$1")" || exit 1
    [ -z "$m" ] || die "not deleted: $1, something is mounted there now:"$'\n'"$m"$'\n'"$UNMOUNT_HELP"
    rm -rf --one-file-system -- "$1"
}

DOOMED=("$HOME_DIR" "$BIN" /run/k2-node-packages)
[ "$KEEP_CONFIG" = "1" ] || DOOMED+=("$CONFIG_DIR" /var/lib/k2-node-admin)
MOUNTED="$(mounted_in "${DOOMED[@]}")" || exit 1
[ -z "$MOUNTED" ] || die "nothing was changed. Something is mounted in a folder this deletes:"$'\n'"$MOUNTED"$'\n'"$UNMOUNT_HELP"

if command -v systemctl >/dev/null; then
    systemctl disable --now k2-node.service 2>/dev/null || true
    systemctl disable --now k2-node-packages.path 2>/dev/null || true
    systemctl disable --now k2-node-admin.socket k2-node-admin.service 2>/dev/null || true
    rm -f /etc/systemd/system/k2-node-admin.socket /etc/systemd/system/k2-node-admin.service /run/k2-node-admin.sock
    rm -f "$UNIT" /etc/systemd/system/k2-node-packages.path /etc/systemd/system/k2-node-packages.service
    safe_rm /run/k2-node-packages
    systemctl daemon-reload || true
fi
pkill -KILL -u "$NODE_USER" 2>/dev/null || true
# Job units (0.46.3 wall) and the job user.
if command -v systemctl >/dev/null; then
    for u in $(systemctl list-units --all --plain --no-legend 'k2job-*.service' 2>/dev/null | awk '{print $1}'); do
        systemctl stop "$u" 2>/dev/null || true
        systemctl reset-failed "$u" 2>/dev/null || true
    done
fi
pkill -KILL -u k2job 2>/dev/null || true
if id -u k2job >/dev/null 2>&1; then
    userdel k2job || die "userdel k2job failed"
fi
getent group k2job >/dev/null && groupdel k2job 2>/dev/null || true
if id -u "$NODE_USER" >/dev/null 2>&1; then
    userdel "$NODE_USER" || die "userdel $NODE_USER failed"
fi
getent group "$NODE_USER" >/dev/null && groupdel "$NODE_USER" 2>/dev/null || true
safe_rm "$HOME_DIR"
safe_rm "$BIN"
# 0.46.18: K2's AppArmor profile for --userns job units (loaded only while
# one runs): unloaded, its file deleted.
if [ -e /etc/apparmor.d/k2-job-userns ] || [ -L /etc/apparmor.d/k2-job-userns ]; then
    if command -v apparmor_parser >/dev/null && grep -q '^k2-job-userns ' /sys/kernel/security/apparmor/profiles 2>/dev/null; then
        apparmor_parser -R /etc/apparmor.d/k2-job-userns || echo "uninstall-node-linux: couldn't unload AppArmor profile k2-job-userns" >&2
    fi
    rm -f /etc/apparmor.d/k2-job-userns
fi
rm -f "$BIN.prev" "$BIN.bad" "$BIN.new"
# The PATH link the installer made, only while it still points at $BIN.
[ "$(readlink /usr/local/bin/k2-node 2>/dev/null)" = "$BIN" ] && rm -f /usr/local/bin/k2-node
if [ "$KEEP_CONFIG" = "0" ]; then
    safe_rm "$CONFIG_DIR"
    rm -f /etc/k2-node-packages.toml /etc/k2-node-package-policy.toml
    safe_rm /var/lib/k2-node-admin
    getent group k2nodectl >/dev/null && groupdel k2nodectl || true
fi
echo "Removed the compute node. Also run on the controller: k2 compute node remove <name>"
