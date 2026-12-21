#!/usr/bin/env bash
# buildtools.sh DIR: the build tools a node may lack (flex, bison, m4,
# libelf's headers; libarchive for mke2fs), unpacked from the pinned .debs in
# buildtools.lock. Nothing is installed. Writes DIR/env to source.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); d=$1; mkdir -p "$d/debs" "$d/root"; d=$(cd "$d" && pwd)
. "$here/versions.env"
while read -r sha path; do
  [ -n "$sha" ] && [ "${sha#\#}" = "$sha" ] || continue
  f=$d/debs/${path##*/}
  curl -fsSL --retry 3 -o "$f" "https://snapshot.ubuntu.com/ubuntu/$SNAPSHOT/$path"
  echo "$sha  $f" | sha256sum -c --quiet -
  dpkg-deb -x "$f" "$d/root"
done < "$here/buildtools.lock"
l=$d/root/usr/lib/x86_64-linux-gnu
cat > "$d/env" <<E
export PATH=$d/root/usr/bin:\$PATH M4=$d/root/usr/bin/m4 BISON_PKGDATADIR=$d/root/usr/share/bison
export LD_LIBRARY_PATH=$l
export BT_CFLAGS="-I$d/root/usr/include -I$d/root/usr/include/x86_64-linux-gnu" BT_LDFLAGS="-L$l -Wl,-rpath,$l"
E
