#!/usr/bin/env bash
# The node installers leave the config folder to `k2-node admin config-dir`,
# which works on the files it has open. The folder is its group's to write,
# so no line of theirs reads or changes a file in it by its path: removing a
# name is fine (a link goes as a link).
#
#   bash tests/compute/installer_config_dir.sh
set -euo pipefail
repo=$(cd "$(dirname "$0")/../.." && pwd)
fail=0
for os in linux macos; do
  f="$repo/scripts/node/install-node-$os.sh"
  bad=$(grep -nE '\$\{?CONFIG_DIR\}?"?/' "$f" | grep -vE '^[0-9]+: *(#|rm -f "\$CONFIG_DIR/[a-z.-]+"$)' || true)
  if [ -z "$bad" ]; then echo "ok   $os: nothing in the folder by its path"; else echo "FAIL $os:"; echo "$bad"; fail=1; fi
  n=$(grep -cE '^ *("\$BIN"|access="\$\("\$BIN") admin config-dir --config-dir "\$CONFIG_DIR"' "$f" || true)
  first=$(grep -nE 'admin (config-dir|init|job-user|level)' "$f" | grep -v '^[0-9]*: *#' | head -1)
  if [ "$n" -ge 1 ] && [[ "$first" == *"admin config-dir"* ]]; then echo "ok   $os: the program sets the folder up first"; else echo "FAIL $os: $n calls, first: $first"; fail=1; fi
done
[ "$fail" = 0 ] && echo "installer_config_dir: all ok" || { echo "installer_config_dir: FAILED"; exit 1; }
