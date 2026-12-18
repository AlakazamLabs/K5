#!/usr/bin/env bash
# The K5 mode's command step (scripts/lib/provision-k5-mode.sh,
# k5_install_command) with a release's REAL k5 program and root helper, on
# Linux, with no root: everything is in a temp folder. It holds the step to
# what the real helper does before any daemon runs, which a stand-in can get
# wrong: an earlier step asked it for `helper cli-refresh`, its stand-in
# agreed, and the real one refused on every fresh server.
#
#   K5_VERSION=0.47.6 bash tests/linux/provision_k5_command_real.sh
#   bash tests/linux/provision_k5_command_real.sh <k5 program> <root helper> <version>
#
# The first form downloads them from dl.k5.dev (checked by the sha256 file
# beside each).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ "$(uname -s)" = Linux ] || { echo "FAIL: Linux only" >&2; exit 1; }
W="$(mktemp -d)"; trap 'rm -rf "$W"' EXIT
if [ $# = 3 ]; then
	cp "$1" "$W/k5-cli"; cp "$2" "$W/helper"; V="$3"
else
	V="${K5_VERSION:?set K5_VERSION, or give <k5 program> <root helper> <version>}"
	for p in "k5-cli k5-cli" "k2-root-helper helper"; do
		f="${p% *}-linux-$(uname -m)"; u="https://dl.k5.dev/k5/releases/download/v$V/$f"
		curl -fsSL --retry 3 -o "$W/${p#* }" "$u"
		want="$(curl -fsSL --retry 3 "$u.sha256" | awk '{print $1; exit}')"
		[ "$want" = "$(sha256sum "$W/${p#* }" | awk '{print $1}')" ] || { echo "FAIL: $f isn't what its sha256 file says" >&2; exit 1; }
	done
fi
R="$W/root"; mkdir -p "$R/usr/local/libexec"
install -m 0755 "$W/helper" "$R/usr/local/libexec/k2-root-helper"
fail() { echo "  FAIL: $*" >&2; exit 1; }
out="$("$R/usr/local/libexec/k2-root-helper" helper cli-refresh 2>&1)" && fail "the real helper took cli-refresh with no daemon: $out"
echo "  PASS: the real helper refuses cli-refresh with no daemon running (${out##*: })"
step() { K2_INSTALL_ROOT="$R" K2_HOME=/home/k2 K2_RUN_USER=k2 K2_VERSION="$V" K5_CLI_BIN="$W/k5-cli" bash -c 'set -euo pipefail; log(){ echo "$*"; }; die(){ echo "DIE: $*"; exit 1; }; . "$1"; k5_install_command' _ "$ROOT/scripts/lib/provision-k5-mode.sh"; }
step || fail "the command step"
k5="$R/usr/local/bin/k5"
[ -f "$k5" ] && [ ! -L "$k5" ] && [ "$(stat -c %a "$k5")" = 755 ] || fail "k5: $(ls -la "$k5")"
bash -n "$k5" || fail "the command doesn't parse"
# (`k5 --version` asks the running server, so the file's own line is read;
# tests/linux/provision_k5_server_e2e.sh runs it on a whole server.)
got="$(sed -n 's/^K2_CLI_VERSION="\(.*\)"$/\1/p' "$k5" | head -n 1)"
[ "$got" = "$V" ] && echo "  PASS: root's own copy, 0755, at $V" || fail "its version line says '$got'"
was="$(sha256sum "$k5")"; step >/dev/null || fail "a second run"
[ "$was" = "$(sha256sum "$k5")" ] && echo "  PASS: a second run changes nothing"
echo "provision_k5_command_real: passed (K5 $V)"
