#!/usr/bin/env bash
# test-templates.sh: mk-templates.sh makes scratch without a journal and the
# cache with one. No root (mke2fs and dumpe2fs on plain files). ok or FAIL a
# row; exits 1 on any FAIL. Writes about 2.8 GB, in TMPDIR.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; bad=0
PATH=$PATH:/sbin:/usr/sbin bash "$here/mk-templates.sh" "$t" > /dev/null || { echo "FAIL mk-templates.sh"; exit 1; }
for f in scratch-s scratch-m scratch-l scratch-xl cache; do
  h=$(PATH=$PATH:/sbin:/usr/sbin dumpe2fs -h "$t/$f.ext4" 2>/dev/null)
  j=$(grep -c has_journal <<<"$(grep '^Filesystem features' <<<"$h")"); want=0; [ $f = cache ] && want=1
  [ "$j" = $want ] && ok=ok || { ok=FAIL; bad=1; }
  printf '%-4s %-10s journal %s (want %s); %s; %s\n' $ok $f $j $want "$(grep '^Filesystem volume name' <<<"$h" | tr -s ' ')" "$(grep -E '^Journal size' <<<"$h" | tr -s ' ' || echo 'no journal size')"
done
exit $bad
