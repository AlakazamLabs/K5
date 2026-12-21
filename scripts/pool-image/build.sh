#!/usr/bin/env bash
# build.sh VERSION OUT_DIR: one pool guest image: vmlinux,
# rootfs.ext4, toolchain.ext4 and the unsigned manifest for k2sign's
# image-challenge. No root. VERSION is YYYY.MM.DD-N.
# KERNEL=<file>, INIT=<file>: use these instead of building them again (dev).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); repo=$(cd "$here/../.." && pwd)
ver=$1; out=$(mkdir -p "$2" && cd "$2" && pwd); . "$here/versions.env"
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT
export SOURCE_DATE_EPOCH LC_ALL=C.UTF-8 TZ=UTC; umask 022
if [ -n "${KERNEL:-}" ]; then cp "$KERNEL" "$out/vmlinux"; else "$here/build-kernel.sh" "$out"; fi
# The guest's PID 1: static, no path of this machine in it.
init=${INIT:-$w/target/x86_64-unknown-linux-gnu/release/k5-guest-init}
[ -n "${INIT:-}" ] || (cd "$repo" && CARGO_TARGET_DIR="$w/target" K5_GUEST_VERSION=$ver CARGO_INCREMENTAL=0 \
  RUSTFLAGS="-C target-feature=+crt-static -C relocation-model=static -C strip=symbols -C link-arg=-Wl,--build-id=none --remap-path-prefix=$repo=/k5 --remap-path-prefix=$w=/w --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  cargo build --locked --release -p k5-guest --target x86_64-unknown-linux-gnu)
# mke2fs, new enough to be reproducible.
"$here/buildtools.sh" "$w/bt"; . "$w/bt/env"
(cd "$w" && e=e2fsprogs-$E2FSPROGS_VERSION && curl -fsSLO --retry 3 "https://mirrors.edge.kernel.org/pub/linux/kernel/people/tytso/e2fsprogs/v$E2FSPROGS_VERSION/$e.tar.xz" \
  && echo "$E2FSPROGS_SHA256  $e.tar.xz" | sha256sum -c - && tar xf "$e.tar.xz" && cd "$e" \
  && ./configure -q --disable-nls --disable-fuse2fs --with-libarchive CPPFLAGS="$BT_CFLAGS" LDFLAGS="$BT_LDFLAGS" >/dev/null && make -s -j"${JOBS:-4}" libs >/dev/null 2>&1 && make -s -C misc mke2fs >/dev/null 2>&1)
export MKE2FS=$w/e2fsprogs-$E2FSPROGS_VERSION/misc/mke2fs; "$MKE2FS" -V 2>&1 | head -1
python3 "$here/build-disks.py" "$ver" "$init" "$out"
python3 - "$ver" "$out" "$repo" <<'P'
import hashlib, json, os, re, sys
ver, out, repo = sys.argv[1:]
cmd = re.search(r'pub const GUEST_CMDLINE: &str = "([^"]+)"', open(f'{repo}/crates/k2-node/src/admin/vmimage.rs').read()).group(1)
def h(f):
    s = hashlib.sha256()
    with open(f'{out}/{f}', 'rb') as r:
        while b := r.read(1 << 20): s.update(b)
    return {'size': os.path.getsize(f'{out}/{f}'), 'sha256': s.hexdigest()}
m = {'ver': ver, 'cmdline': cmd, 'kernel': h('vmlinux'), 'rootfs': h('rootfs.ext4'), 'toolchain': h('toolchain.ext4')}
json.dump(m, open(f'{out}/manifest.unsigned.json', 'w'), indent=1); print(json.dumps(m, indent=1))
P
