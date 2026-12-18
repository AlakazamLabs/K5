#!/usr/bin/env bash
# scripts/ci/install-minisign.sh, with stand-ins for curl and uname: it
# installs only bytes that match its pinned sums, says so loudly when they
# don't, leaves nothing half made, and writes only in the folder it is given.
# And checks.sh web calls it before the batch that needs it, only when the
# node has no minisign. No network, no skips.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="$ROOT/scripts/ci/install-minisign.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
pass=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ $# -lt 2 ] || printf '%s\n' "$2" >&2; exit 1; }
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }

mkdir -p "$T/bin" "$T/src/minisign-linux/x86_64" "$T/src/minisign-linux/aarch64"
cat >"$T/bin/uname" <<'SH'
#!/bin/sh
[ "$1" = -s ] && echo "${FAKE_S:-Linux}" || echo "${FAKE_M:-x86_64}"
SH
cat >"$T/bin/curl" <<'SH'
#!/bin/sh
echo "$*" >>"$CURL_LOG"
[ -z "${CURL_FAIL:-}" ] || { echo "curl: (22) 404" >&2; exit 22; }
while [ $# -gt 0 ]; do [ "$1" = -o ] && out="$2"; shift; done
cp "$SERVED" "$out"
SH
chmod 0755 "$T/bin/uname" "$T/bin/curl"
for a in x86_64 aarch64; do printf '#!/bin/sh\necho "stand-in %s"\n' "$a" >"$T/src/minisign-linux/$a/minisign"; done
COPYFILE_DISABLE=1 tar -czf "$T/good.tgz" -C "$T/src" minisign-linux
export CURL_LOG="$T/curl.log" SERVED="$T/good.tgz"
run() { # run <script> <dir>: $out, $rc
    : >"$CURL_LOG"
    rc=0; out="$(PATH="$T/bin:$PATH" bash "$1" "$2" 2>&1)" || rc=$?
}

# The script as it is: the stand-in's bytes are not the pinned release's.
run "$SCRIPT" "$T/d1"
{ [ "$rc" != 0 ] && printf '%s' "$out" | grep -q "sha256 mismatch for minisign-0.12-linux.tar.gz 0.12: got $(sha256 "$T/good.tgz"), pinned "; } || fail "a download with the wrong sha256 is refused (rc $rc)" "$out"
[ -z "$(ls -A "$T/d1")" ] || fail "a refused download left something" "$(ls -lA "$T/d1")"
ok "a download with the wrong sha256 is refused with both sums, and nothing is left"

# A copy whose pins are the stand-in's: the rest of the way.
pins() { # pins <out> <tarball sum> <x86_64 sum> <aarch64 sum>
    sed -e "s/^ASSET_SUM=.*/ASSET_SUM=$2/" -e "s/^\(    Linux-x86_64).*SUM=\)[0-9a-f]*/\1$3/" -e "s/^\(    Linux-aarch64).*SUM=\)[0-9a-f]*/\1$4/" "$SCRIPT" >"$1"
    [ "$(diff "$SCRIPT" "$1" | grep -c '^>')" = 3 ] || fail "the copy's three pins weren't set" "$(diff "$SCRIPT" "$1")"
}
X="$(sha256 "$T/src/minisign-linux/x86_64/minisign")"; A="$(sha256 "$T/src/minisign-linux/aarch64/minisign")"
pins "$T/pinned.sh" "$(sha256 "$T/good.tgz")" "$X" "$A"
for m in x86_64 aarch64; do
    FAKE_M="$m" run "$T/pinned.sh" "$T/d-$m"
    { [ "$rc" = 0 ] && [ "$("$T/d-$m/minisign")" = "stand-in $m" ] && [ "$(ls -A "$T/d-$m")" = minisign ]; } || fail "$m: not installed alone (rc $rc)" "$out"
    grep -q "https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-linux.tar.gz" "$CURL_LOG" || fail "$m: another address" "$(cat "$CURL_LOG")"
    ok "$m: its own binary, and nothing else in the folder"
done
run "$T/pinned.sh" "$T/d-x86_64"
{ [ "$rc" = 0 ] && [ ! -s "$CURL_LOG" ] && printf '%s' "$out" | grep -q "already at"; } || fail "a second run downloads again (rc $rc)" "$out"
ok "a second run checks what is there and downloads nothing"
echo tampered >>"$T/d-x86_64/minisign"
run "$T/pinned.sh" "$T/d-x86_64"
{ [ "$rc" = 0 ] && [ -s "$CURL_LOG" ] && [ "$(sha256 "$T/d-x86_64/minisign")" = "$X" ]; } || fail "a changed binary stays (rc $rc)" "$out"
ok "a binary that changed since is downloaded again"
pins "$T/badbin.sh" "$(sha256 "$T/good.tgz")" "$A" "$X"
run "$T/badbin.sh" "$T/d2"
{ [ "$rc" != 0 ] && printf '%s' "$out" | grep -q "sha256 mismatch for the x86_64 binary in"; } || fail "a wrong binary in the right tarball is installed (rc $rc)" "$out"
[ -z "$(ls -A "$T/d2")" ] || fail "a refused binary left something" "$(ls -lA "$T/d2")"
ok "a binary with the wrong sha256 is refused, and nothing is left"
CURL_FAIL=1 run "$T/pinned.sh" "$T/d3"
{ [ "$rc" != 0 ] && [ -z "$(ls -A "$T/d3")" ]; } || fail "a failed download passes (rc $rc)" "$out"
ok "a failed download fails, and nothing is left"
FAKE_S=Darwin FAKE_M=arm64 run "$T/pinned.sh" "$T/d4"
{ [ "$rc" != 0 ] && [ ! -s "$CURL_LOG" ] && printf '%s' "$out" | grep -q "no pinned build for Darwin-arm64"; } || fail "a system with no pin goes on (rc $rc)" "$out"
ok "a system with no pinned build is refused before any download"

# checks.sh web: web_tools, as it is in checks.sh, run alone.
fn="$(sed -n '/^web_tools() {$/,/^}$/p' "$ROOT/scripts/ci/checks.sh")"
[ -n "$fn" ] || fail "checks.sh has no web_tools"
mkdir -p "$T/root/scripts/ci" "$T/with" "$T/without"
printf '#!/bin/sh\necho called >>"%s/called"\nmkdir -p "$1"; printf "#!/bin/sh\\necho pinned\\n" >"$1/minisign"; chmod 755 "$1/minisign"\n' "$T" >"$T/root/scripts/ci/install-minisign.sh"
printf '#!/bin/sh\necho from-the-node\n' >"$T/with/minisign"; chmod 0755 "$T/with/minisign"
for t in bash sh mkdir chmod; do ln -s "$(command -v "$t")" "$T/without/$t"; done
web() { (cd "$T/root" && env -i PATH="$1" bash -c 'set -Eeuo pipefail; ROOT="$PWD"; step() { :; }; eval "$0"; web_tools; minisign' "$fn"); }
[ "$(web "$T/with:$T/without")" = from-the-node ] && [ ! -e "$T/called" ] || fail "checks.sh web installs one over the node's own"
ok "checks.sh web: the node's own minisign is used, nothing is downloaded"
[ "$(web "$T/without")" = pinned ] && [ "$(cat "$T/called")" = called ] || fail "checks.sh web: no minisign on PATH after web_tools"
ok "checks.sh web: with none on the node, the pinned one is on PATH"
python3 - "$ROOT/scripts/ci/checks.sh" <<'PY' || fail "checks.sh web doesn't call web_tools before the installer's test"
import sys
web = open(sys.argv[1]).read().split("\npart_web() {", 1)[1].split("\n}\n", 1)[0]
assert web.index("\n    web_tools\n") < web.index("tests/packaging/provision-k5-server.sh")
PY
ok "checks.sh web calls it before the installer's test"
echo "install-minisign: $pass passed"
