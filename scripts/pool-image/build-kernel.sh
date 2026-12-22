#!/usr/bin/env bash
# build-kernel.sh OUT_DIR: the pool guest's kernel, from kernel.org's
# tarball and the two configs here. Same bytes on any builder with the same
# compiler. No root. Writes OUT_DIR/vmlinux and vmlinux.config.
# Needs gcc, make, perl, bc, flex, bison and libelf's headers; a builder
# without the last three takes the .debs in buildtools.lock (no install).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); out=$(mkdir -p "$1" && cd "$1" && pwd)
. "$here/versions.env"
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT; cd "$w"
tb=linux-$KERNEL_VERSION.tar.xz
curl -fsSLO --retry 3 "https://cdn.kernel.org/pub/linux/kernel/v${KERNEL_VERSION%%.*}.x/$tb"
echo "$KERNEL_SHA256  $tb" | sha256sum -c -
tar xf "$tb"
"$here/buildtools.sh" "$w/bt"; . "$w/bt/env"
export KBUILD_BUILD_TIMESTAMP="@$SOURCE_DATE_EPOCH" KBUILD_BUILD_USER=k5 KBUILD_BUILD_HOST=compute KBUILD_BUILD_VERSION=1 LC_ALL=C
cd "linux-$KERNEL_VERSION"
cat "$here/kernel-base.config" "$here/kernel.config" > .config
mk() { make -s KCFLAGS="-ffile-prefix-map=$PWD=/linux" HOSTCFLAGS="${BT_CFLAGS:-}" HOSTLDFLAGS="${BT_LDFLAGS:-}" "$@"; }
# Its own failure stops the build; only its notes of our overrides are left out.
mk olddefconfig > "$w/olddefconfig.log" 2>&1 || { cat "$w/olddefconfig.log"; exit 1; }
grep -v "override: reassigning" "$w/olddefconfig.log" || true
# Every line of ours must have taken.
bad=0
while read -r l; do
  case $l in
    CONFIG_*) grep -qxF "$l" .config || { echo "didn't take: $l"; bad=1; } ;;
    "# CONFIG_"*" is not set") o=${l#\# }; o=${o%% *}; ! grep -q "^$o=" .config || { echo "still on: $o"; bad=1; } ;;
  esac
done < "$here/kernel.config"
[ "$bad" = 0 ]
mk -j"${JOBS:-$(nproc)}" vmlinux
# Symbols are for debugging; Firecracker boots the stripped ELF the same.
strip --strip-debug vmlinux -o "$out/vmlinux"
cp .config "$out/vmlinux.config"
gcc --version | head -1; ld --version | head -1
(cd "$out" && sha256sum vmlinux && ls -l vmlinux)
