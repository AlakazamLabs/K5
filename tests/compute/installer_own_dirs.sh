#!/usr/bin/env bash
# The node installers create subdirectories under the node's home (and the
# simulator host's) as that service user.
#
#   bash tests/compute/installer_own_dirs.sh          the scripts' lines (no root)
#   sudo bash tests/compute/installer_own_dirs.sh     and the lines run, in a
#        folder of the test's own under /var/tmp, with the system's user
#        `daemon` in the node user's place; makes no user, changes no setting
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
dir="$repo/scripts/node"
fail=0
ok() { echo "ok   $*"; }
bad() { echo "FAIL $*"; fail=1; }

# Lines that name something below the home. Allowed: the user's own step, a
# test for a file, text for the reader or a unit file, a wait for the socket.
# Each script has as many own_dir lines as it has such folders (the
# simulator's: run, and one line for the rest).
for want in install-node-linux.sh:3 install-node-macos.sh:1 install-sim-macos.sh:2; do
  f=${want%:*}; want=${want#*:}
  var=HOME_DIR; [ "$f" != install-sim-macos.sh ] || var=ROOT
  left=$(grep -nE "\\\$\\{?$var\\}?\"?/" "$dir/$f" \
    | grep -vE '^[0-9]+: *(#|own_dir "|if \[ -f "|\[ -S "|for p in "\$HOME_DIR"/\{|DirectoryNotEmpty=|(launchctl|\[).* \|\| die "[^"]*"$|(log|service): )' || true)
  if [ -z "$left" ]; then ok "$f: nothing else works below its \$$var"; else bad "$f:"; echo "$left"; fi
  n=$(grep -cE '^ *own_dir "' "$dir/$f" || true)
  if [ "$n" = "$want" ]; then ok "$f: $n own_dir lines"; else bad "$f: $n own_dir lines, expected $want"; fi
done

if [ "$(id -u)" != 0 ]; then
  echo "(not root: the lines were read, not run)"
else
  w=$(mktemp -d /var/tmp/k2-own-dirs.XXXXXX); trap 'rm -rf "$w"' EXIT
  chmod 755 "$w"
  who() { ls -ldn "$1" | awk '{print $1, $3, $4}'; }
  f=install-node-linux.sh; [ "$(uname -s)" = Linux ] || f=install-node-macos.sh
  # The installer's own functions and its lines for these folders, as they are.
  { echo 'set -euo pipefail; NODE_USER=daemon; die() { echo "STOPPED: $*" >&2; exit 1; }'
    sed -n '/^run_as_node() {/,/}$/p; /^own_dir() {/,/^}/p' "$dir/$f" | awk '!(/^run_as_node/ && seen++)'
    grep -E '^ *own_dir .*"\$HOME_DIR/' "$dir/$f"
  } > "$w/lines.sh"
  bash -n "$w/lines.sh" || { echo "FAIL the installer's lines don't run by themselves"; exit 1; }
  home() { # a fresh home of the user's, and a separate directory beside it
    rm -rf "${w:?}/home" "${w:?}/outside"
    mkdir "$w/home" "$w/outside"; chown daemon "$w/home"; chmod 750 "$w/home"; chmod 700 "$w/outside"
  }
  run() { HOME_DIR="$w/home" bash "$w/lines.sh" > "$w/out" 2>&1; }

  home
  if run && run; then ok "a first install and a second run"; else bad "the usual case: $(tail -1 "$w/out")"; fi
  uid=$(id -u daemon)
  for d in log run run/pkg-requests; do
    [ "$f" = install-node-linux.sh ] || [ "$d" = log ] || continue
    mode=drwxr-xr-x; [ "$d" != run/pkg-requests ] || mode=drwx------
    got=$(who "$w/home/$d"); case "$got" in "$mode"*" $uid "*) ok "$d: $got" ;; *) bad "$d: $got, wanted $mode of $uid" ;; esac

    home; mkdir -p "$w/home/$(dirname "$d")"; chown daemon "$w/home/$(dirname "$d")"
    ln -s "$w/outside" "$w/home/$d"
    before=$(who "$w/outside")
    if run; then rc=0; else rc=$?; fi
    after=$(who "$w/outside")
    if [ "$before" = "$after" ] && [ -z "$(ls -A "$w/outside")" ]; then ok "$d as a link: external target stays $after"; else bad "$d as a link: external target was $before, is $after"; fi
    if [ "$rc" != 0 ] && grep -q "STOPPED: .*$d can't be made or set by daemon (it is a link to $w/outside)" "$w/out"; then ok "$d as a link: said, and stopped"; else bad "$d as a link: rc $rc: $(tail -1 "$w/out")"; fi
    home; run || true
  done
fi
[ "$fail" = 0 ] && echo "installer_own_dirs: all ok" || { echo "installer_own_dirs: FAILED"; exit 1; }
