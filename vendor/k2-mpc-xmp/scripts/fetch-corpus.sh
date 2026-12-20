#!/bin/sh
# Fetches the public raw files named in crates/xmp/tests/corpus/manifest.tsv into DIR, by
# checksum: nothing is committed, and a file whose checksum differs fails the run. CC0 entries
# of raw.pixls.us only. A neutral user agent; no account or personal data in any request.
#   scripts/fetch-corpus.sh DIR
set -eu
DIR=${1:?usage: fetch-corpus.sh DIR}
M=$(cd "$(dirname "$0")/.." && pwd)/crates/xmp/tests/corpus/manifest.tsv
mkdir -p "$DIR"
tab=$(printf '\t')
grep -v '^#' "$M" | while IFS="$tab" read -r name url lic sha; do
  [ -n "$name" ] || continue
  [ "$lic" = "CC0-1.0" ] || { echo "corpus: $name is not CC0 ($lic)" >&2; exit 1; }
  f="$DIR/$name"
  if [ -f "$f" ] && echo "$sha  $f" | sha256sum -c - >/dev/null 2>&1; then continue; fi
  rm -f "$f"
  curl -sSfL --retry 3 --max-time 600 -A 'xmp-corpus-fetch' -o "$f" "$url"
  echo "$sha  $f" | sha256sum -c -
done
echo "corpus: ok"
