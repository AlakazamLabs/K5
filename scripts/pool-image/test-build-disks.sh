#!/usr/bin/env bash
# test-build-disks.sh: build-disks.py's downloads and its temp folder, with
# no network (file:// URLs) and no root. Prints ok or FAIL a row; exits 1 on
# any FAIL. The run stops at the root filesystem on purpose (the test tar has
# no dpkg status), which also shows the temp folder goes on an error.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd); t=$(mktemp -d); trap 'rm -rf "$t"' EXIT; bad=0
row() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; bad=1; fi; }
mkdir -p "$t/img" "$t/cache" "$t/tmp" "$t/src/etc"; cp "$here"/*.py "$here"/*.lock "$t/img/"; : > "$t/img/rootfs.lock"
echo hi > "$t/src/etc/hostname"; tar -C "$t/src" -cf "$t/base.tar" etc; good=$(python3 -c "import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],'rb').read()).hexdigest())" "$t/base.tar")
run() { # sha: the one pinned for the test tar
  grep -v '^BASE_' "$here/versions.env" > "$t/img/versions.env"; printf 'BASE_URL=file://%s\nBASE_SHA256=%s\n' "$t/base.tar" "$1" >> "$t/img/versions.env"
  TMPDIR=$t/tmp K5_IMAGE_CACHE=$t/cache python3 "$t/img/build-disks.py" 2026.01.01-1 /dev/null "$t/out" > "$t/log" 2>&1; }
wrong=$(printf '%064d' 0)
run "$wrong"; rc=$?
row "a download with the wrong sha256 is refused" '[ $rc != 0 ] && grep -q "pinned $wrong" "$t/log"'
row "  and never takes the cache's name" '[ ! -e "$t/cache/$wrong" ]'
row "  and leaves no part file" '[ -z "$(ls "$t/cache")" ]'
row "  and no temp folder" '[ -z "$(ls "$t/tmp")" ]'
run "$good"; rc=$?
row "the right sha256 lands in the cache (the run then stops: no dpkg status in the test tar)" '[ $rc != 0 ] && cmp -s "$t/base.tar" "$t/cache/$good"'
row "  with no part file beside it" '[ "$(ls "$t/cache")" = "$good" ]'
row "  and no temp folder after the error" '[ -z "$(ls "$t/tmp")" ]'
echo garbage > "$t/cache/$good"; run "$good"
row "a cached file gone bad is fetched again" 'grep -q "removed, fetched again" "$t/log" && cmp -s "$t/base.tar" "$t/cache/$good"'
# TERM mid-run: a download that never ends (a fifo nobody writes).
mkfifo "$t/never"
grep -v '^BASE_' "$here/versions.env" > "$t/img/versions.env"; printf 'BASE_URL=file://%s\nBASE_SHA256=%s\n' "$t/never" "$wrong" >> "$t/img/versions.env"; rm -f "$t/cache/$wrong"
TMPDIR=$t/tmp K5_IMAGE_CACHE=$t/cache python3 "$t/img/build-disks.py" 2026.01.01-1 /dev/null "$t/out" > "$t/log" 2>&1 & p=$!
for _ in $(seq 50); do [ -n "$(ls "$t/tmp")" ] && [ -n "$(ls "$t/cache" | grep part)" ] && break; sleep 0.1; done
kill -TERM $p; wait $p; rc=$?
row "TERM mid-download: exit 143, no temp folder, no part file" '[ $rc = 143 ] && [ -z "$(ls "$t/tmp")" ] && ! ls "$t/cache" | grep -q part'
exit $bad
