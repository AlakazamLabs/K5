#!/usr/bin/env bash
# install-minisign.sh <dir> — put a pinned minisign release binary at
# <dir>/minisign after checking its sha256 against the values pinned here.
# Used by `scripts/ci/checks.sh web` when the node has no minisign: the K5
# server installer's test (tests/packaging/provision-k5-server.sh) signs its
# stand-in release with a throwaway key, and never skips. <dir> is the job's
# own folder; nothing on the system is touched.
#
# The release tarball holds both Linux builds, so one sum pins the download
# and one more pins each binary (what a second run finds is checked again).
# checks.sh web runs on Linux nodes only; any other system is refused.
#
# Bumping: take the new release's minisign-<version>-linux.tar.gz and its
# .minisig from https://github.com/jedisct1/minisign/releases, pick a release
# at least two weeks old, check it with
#   minisign -Vm <tarball> -P RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3
# (minisign's own published key), and replace VERSION and the three sums
# below in one commit.
#
# Needs the internet (github.com release download).
# Tests: tests/packaging/install-minisign.sh.
set -euo pipefail

DIR="${1:?usage: install-minisign.sh <dir>}"
VERSION="0.12"
ASSET="minisign-$VERSION-linux.tar.gz"
ASSET_SUM=9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)  ARCH=x86_64;  SUM=2c74dffcc1c9a5ee55957c60971998ace2b89f22585631594ec2152c588af8db ;;
    Linux-aarch64) ARCH=aarch64; SUM=cec9f88be8c975af76854a53b4d49c3d257feae38d916edb0d16fb55aacd3000 ;;
    *) echo "install-minisign: no pinned build for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac

sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
check() { # check <file> <what> <pinned sum>
    local got; got="$(sha256 "$1")"
    [ "$got" = "$3" ] || { echo "install-minisign: sha256 mismatch for $2 $VERSION: got $got, pinned $3" >&2; exit 1; }
}

mkdir -p "$DIR"
if [ -x "$DIR/minisign" ] && [ "$(sha256 "$DIR/minisign")" = "$SUM" ]; then
    echo "install-minisign: $VERSION already at $DIR/minisign"
    exit 0
fi
tmp="$(mktemp -d "$DIR/.minisign.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 3 --connect-timeout 20 -o "$tmp/$ASSET" "https://github.com/jedisct1/minisign/releases/download/$VERSION/$ASSET"
check "$tmp/$ASSET" "$ASSET" "$ASSET_SUM"
tar -xzf "$tmp/$ASSET" -C "$tmp" "minisign-linux/$ARCH/minisign"
check "$tmp/minisign-linux/$ARCH/minisign" "the $ARCH binary in $ASSET" "$SUM"
chmod 0755 "$tmp/minisign-linux/$ARCH/minisign"
mv "$tmp/minisign-linux/$ARCH/minisign" "$DIR/minisign"
echo "install-minisign: $VERSION ($ASSET, sha256 ok) at $DIR/minisign"
