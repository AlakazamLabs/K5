#!/usr/bin/env bash
# Provisioning keeps /usr/local/bin and every command in it root-owned:
# it gives none of them to the daemon's user. The root helper keeps the
# command current (helper cli-refresh).
#
# Fails, naming the line, when scripts/provision-k2-server.sh has a chown,
# chgrp or setfacl (comments aside) that touches /usr/local/bin to anyone
# but root, or an install -o/-g into it for anyone but root. It proves it bites first: on a scratch copy with such a line
# added it must fail. No network, no root. No skips.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
FILE="scripts/provision-k2-server.sh"
# The K5 mode it sources, and the front that hands over to it.
MORE="scripts/lib/provision-k5-mode.sh scripts/provision-k5-server.sh"

# check <file>: prints each bad line; exit 1 when there is any.
check() {
    awk -v F="$1" '
        /^[ \t]*#/ { next }
        /(^|[;&|( \t])(chown|chgrp|setfacl)[ \t]/ && /\/usr\/local\/bin/ {
            line = $0
            if (line ~ /(chown|chgrp)[ \t]+(-[A-Za-z]+[ \t]+)*root(:root)?[ \t]/) next
            print "NOT ROOT'"'"'S: " F ":" NR ":" line
            bad = 1
            next
        }
        # install -o <owner> / -g <group> into /usr/local/bin: root only.
        /(^|[;&|( \t])install[ \t]/ && /\/usr\/local\/bin/ && /[ \t]-[og][ \t]*[^ \t]/ {
            line = $0
            rest = line
            ok = 1
            while (match(rest, /[ \t]-[og][ \t]*[^ \t]+/)) {
                opt = substr(rest, RSTART, RLENGTH)
                sub(/^[ \t]-[og][ \t]*/, "", opt)
                if (opt != "root" && opt != "0") ok = 0
                rest = substr(rest, RSTART + RLENGTH)
            }
            if (!ok) {
                print "NOT ROOT'"'"'S: " F ":" NR ":" line
                bad = 1
            }
        }
        END { exit bad }
    ' "$1"
}

fail=0
if out="$(check "$ROOT/$FILE")"; then
    echo "PASS: $FILE gives nothing in /usr/local/bin to anyone but root"
else
    echo "FAIL: $FILE gives a command in /usr/local/bin to someone else:"
    echo "$out"
    fail=1
fi

for f in $MORE; do
    if out="$(check "$ROOT/$f")"; then
        echo "PASS: $f gives nothing in /usr/local/bin to anyone but root"
    else
        echo "FAIL: $f gives a command in /usr/local/bin to someone else:"
        echo "$out"
        fail=1
    fi
done

# It bites: lines that give the command or its folder to another user.
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
for bad in 'chown "$K2_RUN_USER:$K2_RUN_USER" /usr/local/bin/k2' \
           '	chgrp k2 /usr/local/bin && chmod g+w /usr/local/bin' \
           'setfacl -m u:k2:rwx /usr/local/bin' \
           'install -o "$K2_RUN_USER" -m 0755 cli/k2 /usr/local/bin/k2'; do
    cp "$ROOT/$FILE" "$scratch/p.sh"
    printf '%s\n' "$bad" >> "$scratch/p.sh"
    if check "$scratch/p.sh" >/dev/null; then
        echo "FAIL: the check passed a copy with: $bad"
        fail=1
    else
        echo "PASS: the check refuses: $bad"
    fi
done
# Root's own is fine.
cp "$ROOT/$FILE" "$scratch/p.sh"
printf '%s\n' 'chown root:root /usr/local/bin/k2' 'install -o root -g root -m 0755 cli/k2 /usr/local/bin/k2' >> "$scratch/p.sh"
if check "$scratch/p.sh" >/dev/null; then
    echo "PASS: root's own chown passes"
else
    echo "FAIL: the check refused chown root:root"
    fail=1
fi
exit "$fail"
