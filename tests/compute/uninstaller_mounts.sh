#!/usr/bin/env bash
# The node uninstallers delete nothing while something is mounted at or
# below a folder they delete, and name the place.
#
#   bash tests/compute/uninstaller_mounts.sh
#
# The whole scripts run, but with a list of mounts made up here and with
# stand-ins for every command that changes something: each only writes down
# what it was asked. Nothing is deleted, stopped or mounted; no root.
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
w=$(mktemp -d "${TMPDIR:-/tmp}/uninstaller-mounts.XXXXXX"); trap 'rm -rf "${w:?}"' EXIT
fail=0
ok() { echo "ok   $*"; }
bad() { echo "FAIL $*"; fail=1; }

mkdir "$w/bin" "$w/tmp"
for c in rm systemctl pkill userdel groupdel launchctl dscl apparmor_parser; do
  printf '#!/bin/sh\necho "%s $*" >> "%s/did"\n' "$c" "$w" > "$w/bin/$c"
done
# rm: a folder of the script's own under its TMPDIR really goes; with
# $w/no-x there it refuses -x, as a system without it would.
cat > "$w/bin/rm" <<RM
#!/bin/sh
for last; do :; done
[ ! -e "$w/no-x" ] || case "\$1" in -*x*) echo "rm: illegal option -- x" >&2; exit 64;; esac
case "\$last" in "$w"/tmp/*) exec /bin/rm -rf -- "\$last";; esac
echo "rm \$*" >> "$w/did"
RM
# A mount that comes while the script works: made by the stand-in that runs
# before the first folder goes.
for c in systemctl launchctl; do echo "[ ! -e '$w/later' ] || cat '$w/later' >> '$w/mounts'" >> "$w/bin/$c"; done
# No user or group of the node is on "this machine"; root runs the script.
printf '#!/bin/sh\n[ "$*" = "-u" ] && echo 0\n' > "$w/bin/id"
printf '#!/bin/sh\nexit 2\n' > "$w/bin/getent"
printf '#!/bin/sh\ncat "%s/os"\n' "$w" > "$w/bin/uname"
printf '#!/bin/sh\ncat "%s/mounts"\n' "$w" > "$w/bin/mount"
chmod 755 "$w"/bin/*
sed "s|^MOUNT_LIST=.*|MOUNT_LIST='$w/mounts'|" "$repo/scripts/node/uninstall-node-linux.sh" > "$w/linux"
cp "$repo/scripts/node/uninstall-node-macos.sh" "$w/macos"
grep -qx "MOUNT_LIST='$w/mounts'" "$w/linux" || { echo "FAIL the script's list can't be replaced"; exit 1; }
# Every command that changes something is one of the stand-ins.
if grep -nE '(^|[;&|( ])(/usr)?/s?bin/|(^|[;&|] *)(mv|ln|chown|chmod|truncate|dd|find|umount|command rm)( |$)' "$w/linux" "$w/macos" | grep -vE ':[0-9]+: *#'; then
  echo "FAIL a command without a stand-in; nothing was run"; exit 1
fi

line() { # one line of the system's list for a mount at $1
  if [ "$os" = linux ]; then local p="${1//\\/\\134}"; p="${p//$'\t'/\\011}"; echo "91 28 8:1 /data/k5 ${p// /\\040} rw,relatime shared:1 - ext4 /dev/sda1 rw"; else echo "/dev/disk5s1 on $1 (apfs, local, journaled)"; fi
}
run() { # run <flags> with $w/mounts as it is; sets rc, out, did
  : > "$w/did"; rc=0
  out=$(PATH="$w/bin:/usr/bin:/bin" TMPDIR="$w/tmp" bash "$w/$os" "$@" 2>&1) || rc=$?
  did=$(cat "$w/did")
}
stops() { # stops <what> <place>: nothing at all was done, and the place is named
  if [ "$rc" != 0 ] && [ -z "$did" ] && [[ "$out" == *"nothing was changed"*"    "*"$2"* ]] && [[ "$out" == *"umount"* ]]; then ok "$os: $1"; else bad "$os: $1 (exit $rc)"; echo "$out"; echo "$did"; fi
}
goes() { # goes <what> <folder>...: to the end, and each folder went, staying on its disk
  local d x="-rf --one-file-system"; [ "$os" = linux ] || x="-rfx"; [ ! -e "$w/no-x" ] || x="-rf"
  for d in "${@:2}"; do grep -qxF "rm $x -- $d" <<< "$did" || { bad "$os: $1: $d stayed (exit $rc)"; echo "$out"; echo "$did"; return; }; done
  if [ "$rc" = 0 ] && [[ "$out" == *"Removed the compute node"* ]]; then ok "$os: $1"; else bad "$os: $1 (exit $rc)"; echo "$out"; fi
}

for os in linux macos; do
  if [ "$os" = linux ]; then
    echo Linux > "$w/os"; home=/var/lib/k2node; real=$(cd /var/lib 2>/dev/null && pwd -P || echo /var/lib)/k2node; conf=/etc/k2-node; all=("$home" /usr/local/libexec/k2-node /run/k2-node-packages /var/lib/k2-node-admin)
  else
    echo Darwin > "$w/os"; home=/var/k2node; real=/private/var/k2node; conf=/etc/k2-node; all=("$home" /var/k2sim "/Library/Application Support/K2/node" /var/db/k2-node-admin)
  fi
  : > "$w/mounts"; rm -f "$w/later"
  base() { line / > "$w/mounts"; line "$real-t/1/cache" >> "$w/mounts"; line "${real}2" >> "$w/mounts"; line "/data$real/cache" >> "$w/mounts"; }
  base; run; goes "nothing mounted there (others by a similar name): all goes" "${all[@]}" "$conf"
  base; line "$real" >> "$w/mounts"; run; stops "a mount on the home itself" "$real"
  base; line "$real/cache" >> "$w/mounts"; run; stops "a mount below the home" "$real/cache"
  base; line "$real/cache/a b/c" >> "$w/mounts"; line "$real/jobs" >> "$w/mounts"; run; stops "two, one with a space in its name" "$real/cache/a b/c"
  if [[ "$out" == *"$real/jobs"* ]]; then ok "$os: and the other one"; else bad "$os: the other one isn't named"; fi
  for d in "${all[@]:1}" "$conf"; do base; line "$d/x" >> "$w/mounts"; run; stops "a mount below $d" "$d/x"; done
  base; line "$conf/x" >> "$w/mounts"; run --keep-config; goes "a mount below the settings, which stay" "${all[@]:0:3}"
  if grep -q -- "$conf\$" <<< "$did"; then bad "$os: the settings went"; else ok "$os: the settings stayed"; fi
  : > "$w/mounts"; run; if [ "$rc" != 0 ] && [ -z "$did" ] && [[ "$out" == *"Not deleted"* ]]; then ok "$os: no list, nothing done"; else bad "$os: no list (exit $rc)"; echo "$out"; echo "$did"; fi
  base; line "$real/cache" > "$w/later"; run
  if [ "$rc" != 0 ] && ! grep -qE "^rm .*$home\$" <<< "$did" && [[ "$out" == *"not deleted: $home"*"$real/cache"* ]]; then ok "$os: a mount that comes in between: the home stays"; else bad "$os: a mount in between (exit $rc)"; echo "$out"; echo "$did"; fi
  rm -f "$w/later"
  if [ "$os" = macos ]; then
    base; touch "$w/no-x"; run; goes "a system whose rm has no -x: all goes with -rf" "${all[@]}" "$conf"
    line "$real/cache" >> "$w/mounts"; run; stops "and a mount still stops it" "$real/cache"; rm -f "$w/no-x"
  fi
  # The lookup alone: a parent that is a link to a place with a space, a tab
  # and a backslash in its name, and paths it can't look up.
  far="$w/far"$'\t'"a\\b c"; mkdir -p "$far/x" "$far/x2"; ln -sfn "$far" "$w/way"; far=$(cd "$far" && pwd -P)
  look() { ( set -euo pipefail; die() { echo "STOPPED: $*" >&2; exit 1; }; PATH="$w/bin:/usr/bin:/bin"
    eval "$(sed -n '/^MOUNT_LIST=/p;/^real_path() {/,/^}/p;/^mounted_in() {/,/^}/p' "$w/$os")"; mounted_in "$1" ) 2>&1 || true; }
  finds() { if [[ "$(look "$2")" == *"$3"* ]]; then ok "$os: $1"; else bad "$os: $1: $(look "$2")"; fi; }
  for at in "$far/x" "$far/x/in it"; do
    line "$at" > "$w/mounts"; finds "found through a linked parent" "$w/way/x" "    $(if [ "$os" = linux ]; then echo "$at"; fi)"
  done
  if [ -z "$(look "$w/way/x2")" ]; then ok "$os: nothing for the folder beside it"; else bad "$os: beside it: $(look "$w/way/x2")"; fi
  if [ "$os" = macos ]; then for f in "/System/Volumes/Data$far/x" "/System/Volumes/Data$far/x/y"; do line "$f" > "$w/mounts"; finds "found by its place on the data volume" "$w/way/x" "$f"; done; fi
  line "$far/x" > "$w/mounts"
  for p in "$w/way//x" "$w/way/x/" "$w/way/./x" "$w/way/../way/x" x ./x "" / //; do finds "'${p/"$w"/T}' stops" "$p" "Not deleted"; done
  if [ -z "$(ls -A "$w/tmp")" ]; then ok "$os: its own temporary folder is gone"; else bad "$os: left in its TMPDIR: $(ls -A "$w/tmp")"; fi
done
[ "$fail" = 0 ] && echo "uninstaller_mounts: all ok" || { echo "uninstaller_mounts: FAILED"; exit 1; }
