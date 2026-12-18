#!/usr/bin/env bash
# scripts/ci/node-userns-root-box.sh on a fake box: it refuses any box with
# a tenant slot (or one it can't read) before it changes anything, and its
# restore removes only what the run itself made and wrote down, by exact
# name, uid and gid. No root, no network, no real account: the script's
# paths point into a temp folder, and getent, useradd, userdel, groupdel,
# systemctl, apt-get and the rest are stubs over small files there.
#
#   bash tests/packaging/node-userns-root-box.sh
#   OLD_E2E=<file> bash tests/packaging/node-userns-root-box.sh
#       the same scenarios against an earlier node-userns-root-e2e.sh,
#       whose box half was two heredocs (the bite: it removes a tenant)
# bash 3.2.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BOX="$ROOT/scripts/ci/node-userns-root-box.sh"
OLD_E2E="${OLD_E2E:-}"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/node-userns-root-box.XXXXXX")"
TMP="$(cd "$TMP" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT
pass=0; failed=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1"; failed=$((failed + 1)); [ -z "${OUT:-}" ] || printf '%s\n' "$OUT" | tail -12 | sed 's/^/      /'; }

# ── the stubs ────────────────────────────────────────────────────────
BIN="$TMP/bin"; mkdir -p "$BIN"
stub() { { echo '#!/bin/bash'; cat; } > "$BIN/$1"; chmod +x "$BIN/$1"; }
stub id <<'S'
echo 0
S
stub getent <<'S'
[ ! -e "$W/getent-fails" ] || exit 1
f="$W/db/$1"; [ $# -gt 1 ] || { cat "$f"; exit 0; }
grep "^$2:" "$f" || exit 2
S
stub useradd <<'S'
for n in "$@"; do :; done
echo "useradd $n" >> "$W/calls"
grep -q "^$n:" "$W/db/passwd" && exit 9
echo "$n:x:991:991::/nonexistent:/usr/sbin/nologin" >> "$W/db/passwd"; echo "$n:x:991:" >> "$W/db/group"
S
stub userdel <<'S'
echo "userdel $*" >> "$W/calls"
grep -q "^$1:" "$W/db/passwd" || exit 6
grep -v "^$1:" "$W/db/passwd" > "$W/db/p"; mv "$W/db/p" "$W/db/passwd"
grep -v "^$1:" "$W/db/group" > "$W/db/g"; mv "$W/db/g" "$W/db/group"
S
stub groupdel <<'S'
echo "groupdel $*" >> "$W/calls"
grep -q "^$1:" "$W/db/group" || exit 6
grep -v "^$1:" "$W/db/group" > "$W/db/g"; mv "$W/db/g" "$W/db/group"
S
stub systemctl <<'S'
[ ! -e "$W/systemctl-fails" ] || exit 1
cat "$W/units" 2>/dev/null; exit 0
S
stub dpkg-query <<'S'
# -W -f FORMAT [name]
if [ $# -gt 3 ]; then grep -qx "$4" "$W/db/packages" && echo "ii " || exit 1
elif [ "$3" = '${Package}\n' ]; then cat "$W/db/packages"
else while read -r n; do echo "ii  $n $([ -e "$W/db/upgraded" ] && grep -qx "$n" "$W/db/upgraded" && echo 1.1 || echo 1.0)"; done < "$W/db/packages"; fi
S
stub apt-get <<'S'
sim=0; verb=""; names=""
for a in "$@"; do case "$a" in -s) sim=1 ;; -*) ;; update) [ ! -e "$W/newer-after-update" ] || mv "$W/newer-after-update" "$W/newer"; exit 0 ;; install|purge) verb="$a" ;; *) names="$names $a" ;; esac; done
[ "$sim" = 1 ] || echo "apt-get $verb$names" >> "$W/calls"
# $W/newer: "<package> <one that is here>": installing the first upgrades
# the second, as apt does for a dependency (--no-upgrade or not).
if [ "$verb" = install ] && [ -s "$W/newer" ]; then
    read -r new old < "$W/newer"
    case "$names " in *" $new "*)
        if [ "$sim" = 1 ]; then echo "Inst $old [1.0] (1.1 test [amd64])"; else echo "$old" > "$W/db/upgraded"; fi ;;
    esac
fi
for n in $names; do
    if [ "$verb" = install ]; then
        grep -qx "$n" "$W/db/packages" && continue
        if [ "$sim" = 1 ]; then echo "Inst $n (1.0 test [amd64])"; else echo "$n" >> "$W/db/packages"; fi
        if [ "$sim" = 0 ] && [ "$n" = podman ]; then mkdir -p "$W/run/containers" "$W/run/libpod" "$W/run/podman" "$W/var/lib/containers"; fi
    elif [ "$sim" = 1 ]; then echo "Purg $n [1.0]"
    else grep -vx "$n" "$W/db/packages" > "$W/db/k"; mv "$W/db/k" "$W/db/packages"; fi
done
if [ "$verb" = purge ] && [ "$sim" = 1 ] && [ -e "$W/depends-on-podman" ]; then echo "Remv $(cat "$W/depends-on-podman") [1.0]"; fi
exit 0
S
stub curl <<'S'
out=""; while [ $# -gt 0 ]; do [ "$1" != -o ] || out="$2"; shift; done
[ -z "$out" ] || { echo zip > "$out"; exit 0; }
echo '{"channels":{"Stable":{"downloads":{"chrome-headless-shell":[{"platform":"linux64","url":"https://example.com/chs.zip"}]}}}}'
S
stub unzip <<'S'
echo shell > "$4/chrome-headless-shell"
S
stub ldd <<'S'
echo "libc.so.6 => /lib/libc.so.6"
S
stub ip <<'S'
exit 0
S
stub flock <<'S'
exit 0
S
stub apparmor_parser <<'S'
exit 0
S
if ! command -v sha256sum >/dev/null; then stub sha256sum <<'S'
exec shasum -a 256 "$@"
S
fi
# A test binary: lists 3 tests, makes k2nodet as the real ones do, lets a
# scenario change the box mid-run ($W/midrun), and passes.
stub test-binary <<'S'
echo "ran $(basename "$0") $*" >> "$W/ran"
for a in "$@"; do [ "$a" != --list ] || { printf 'a: test\nb: test\nc: test\n'; exit 0; }; done
getent passwd k2nodet >/dev/null || useradd --system k2nodet
if [ -e "$W/midrun" ]; then mv "$W/midrun" "$W/midrun.done"; . "$W/midrun.done"; fi
n=3; for a in "$@"; do [ "$a" != --exact ] || n=1; done
[ ! -e "$W/no-match" ] || n=0
[ ! -e "$W/tests-fail" ] || { echo "test result: FAILED. 2 passed; 1 failed; 0 ignored"; exit 101; }
echo "test result: ok. $n passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
S

# ── a fresh box ──────────────────────────────────────────────────────
# A paused compute node with no tenants, two people and its own job user.
new_box() {
    W="$TMP/box-$1"; export W; OUT=""
    mkdir -p "$W/db" "$W/etc/k2-node" "$W/etc/apparmor.d" "$W/var/lib/k2node" "$W/proc/sys/user" "$W/proc/sys/kernel" "$W/run" "$W/tmp"
    printf '%s\n' 'root:x:0:0::/root:/bin/bash' 'alice:x:1000:1000::/home/alice:/bin/bash' 'k2node:x:990:990::/var/lib/k2node:/usr/sbin/nologin' 'k2job:x:989:989::/nonexistent:/usr/sbin/nologin' 'k2job-0-1:x:60001:989::/nonexistent:/usr/sbin/nologin' > "$W/db/passwd"
    printf '%s\n' 'root:x:0:' 'alice:x:1000:' 'k2node:x:990:' 'k2job:x:989:' > "$W/db/group"
    printf '%s\n' bash curl python3 > "$W/db/packages"
    : > "$W/calls"
    echo 1000 > "$W/proc/sys/user/max_user_namespaces"
    mkdir -p "$W/proc/self"; echo "1 0 8:1 / / rw - ext4 /dev/sda1 rw" > "$W/proc/self/mountinfo"
    echo 'job_user = "k2job"' > "$W/etc/k2-node/jobs.toml"
    printf 'version = 1\nowner = "ab"\n\n[[server]]\nlabel = "owner.example"\nslot = 0\n' > "$W/etc/k2-node/servers.toml"
    printf '# Written by k2-node.\nstate = "paused"\n' > "$W/etc/k2-node/control.toml"
    # The script, its paths moved into the box.
    local s='s#/etc/k2-node#@W@/etc/k2-node#g;s#/etc/apparmor.d#@W@/etc/apparmor.d#g;s#/var/lib/#@W@/var/lib/#g;s#/proc/sys/#@W@/proc/sys/#g;s#/sys/kernel/security#@W@/sys/kernel/security#g;s#/run/k2na#@W@/run/k2na#g;s#/run/containers /run/libpod /run/podman#@W@/run/containers @W@/run/libpod @W@/run/podman#g;s#/proc/self/mountinfo#@W@/proc/self/mountinfo#g;s#/tmp/k2-node-userns-e2e#@W@/tmp/k2-node-userns-e2e#g'
    D="$W/tmp/k2-node-userns-e2e"; mkdir -p "$D"
    local b
    for b in k2-node job_wall_linux job_userns_linux tenant_wall_linux; do cp "$BIN/test-binary" "$D/$b"; done
    if [ -n "$OLD_E2E" ]; then
        sed -n "/<<'PREFLIGHT_SH'/,/^PREFLIGHT_SH/p" "$OLD_E2E" | sed '1d;$d' | sed "$s" | sed "s#@W@#$W#g" > "$D/preflight.sh"
        sed -n "/<<'REMOTE_SH'/,/^REMOTE_SH/p" "$OLD_E2E" | sed '1d;$d' | sed "$s" | sed "s#@W@#$W#g" > "$D/box.sh"
    else
        sed "$s" "$BOX" | sed "s#@W@#$W#g" > "$D/box.sh"
        (cd "$D" && PATH="$BIN:$PATH" sha256sum k2-node job_wall_linux job_userns_linux tenant_wall_linux box.sh > SHA256SUMS)
    fi
    cp -R "$W/db" "$W/db.before"
}
run_box() { OUT="$(PATH="$BIN:$PATH" bash "$D/box.sh" "$@" 2>&1)" && RC=0 || RC=$?; }
has_user() { grep -q "^$1:" "$W/db/passwd"; }
has_group() { grep -q "^$1:" "$W/db/group"; }
same_accounts() { cmp -s "$W/db.before/passwd" "$W/db/passwd" && cmp -s "$W/db.before/group" "$W/db/group"; }
untouched() { [ ! -s "$W/calls" ] && diff -r "$W/db.before" "$W/db" >/dev/null && [ ! -e "$W/var/lib/k2-userns-e2e" ] && [ ! -e "$W/var/lib/k2-userns-e2e-chrome" ]; }

echo "== a fit box: the tests run and the box is as it was =="
new_box fit; run_box
[ "$RC" = 0 ] && ok "exit 0" || bad "a fit box (exit $RC)"
same_accounts && ok "every account is as it was (k2nodet is gone)" || bad "accounts differ after a clean run"
cmp -s "$W/db.before/packages" "$W/db/packages" && ok "the packages are as they were" || bad "packages differ"
[ "$(grep -c '^userdel ' "$W/calls")" = 1 ] && grep -qx 'userdel k2nodet' "$W/calls" && ok "one account was removed: k2nodet" || bad "userdel calls: $(grep '^userdel' "$W/calls" | tr '\n' ';')"
[ "$(ls -A "$W/var/lib")" = k2node ] && ok "no folder is left" || bad "left in /var/lib: $(ls -A "$W/var/lib" | tr '\n' ' ')"
if [ -z "$OLD_E2E" ]; then
    case "$OUT" in *"OK: 6 root tests passed, 0 failed; this box is as it was"*) ok "the last line says so, with the count" ;; *) bad "no OK line" ;; esac
fi

echo "== any tenant slot refuses the box, before anything changes =="
refuses() { # <name> [args]: the box as set up is refused and untouched
    local what="$1"; shift
    run_box ${@+"$@"}
    [ "$RC" = 3 ] && untouched && ok "$what: refused, nothing changed" || bad "$what (exit $RC, calls: $(tr '\n' ';' < "$W/calls"))"
}
new_box t-user; echo 'k2job-3:x:61003:61003::/nonexistent:/usr/sbin/nologin' >> "$W/db/passwd"; cp "$W/db/passwd" "$W/db.before/"; refuses "a slot's user"
new_box t-pool; echo 'k2job-2-4:x:62004:61002::/nonexistent:/usr/sbin/nologin' >> "$W/db/passwd"; cp "$W/db/passwd" "$W/db.before/"; refuses "a slot's per-job user"
new_box t-group; echo 'k2t-5:x:61005:' >> "$W/db/group"; cp "$W/db/group" "$W/db.before/"; refuses "a slot's group"
new_box t-jobs1; printf '\n[tenants.1]\nuser = "k2job-1"\nuid = 61001\ngid = 61001\n' >> "$W/etc/k2-node/jobs.toml"; refuses "jobs.toml [tenants.1]"
new_box t-jobs2; printf '\n[tenants]\n1 = { user = "k2job-1", uid = 61001, gid = 61001 }\n' >> "$W/etc/k2-node/jobs.toml"; refuses "jobs.toml 1 = {…}"
new_box t-servers; printf '\n[[server]]\nlabel = "guest.example"\nstate = "pending"\nslot = 2\n' >> "$W/etc/k2-node/servers.toml"; refuses "servers.toml slot = 2"
new_box t-dir; mkdir -p "$W/var/lib/k2node-t/4"; refuses "a tenant folder"
new_box t-flag; echo 'k2job-3:x:61003:61003::/nonexistent:/usr/sbin/nologin' >> "$W/db/passwd"; cp "$W/db/passwd" "$W/db.before/"
if [ -n "$OLD_E2E" ]; then refuses "a slot's user, with the skip flag" 1; else
    run_box --skip-tenant-tests; [ "$RC" = 2 ] && untouched && ok "there is no flag past the check" || bad "--skip-tenant-tests (exit $RC)"; fi

echo "== a box it can't read is refused =="
new_box u-getent; touch "$W/getent-fails"; refuses "getent fails"
new_box u-systemctl; touch "$W/systemctl-fails"; refuses "systemctl fails"
new_box u-units; echo 'k2job-abc-g1.service loaded active running x' > "$W/units"; refuses "a job is running"
new_box u-active; sed 's/paused/active/' "$W/etc/k2-node/control.toml" > "$W/c"; mv "$W/c" "$W/etc/k2-node/control.toml"; refuses "the node isn't paused"

echo "== the restore removes only what the run made =="
new_box m-tenant
cat > "$W/midrun" <<'S'
echo 'k2job-2:x:61002:61002::/nonexistent:/usr/sbin/nologin' >> "$W/db/passwd"; echo 'k2t-2:x:61002:' >> "$W/db/group"
echo 'bob:x:1001:1001::/home/bob:/bin/bash' >> "$W/db/passwd"; echo 'bob:x:1001:' >> "$W/db/group"
S
run_box
has_user k2job-2 && has_group k2t-2 && ok "a tenant made by the node during the run stays" || bad "REMOVED a real tenant: $(grep 'del ' "$W/calls" | tr '\n' ';')"
has_user bob && has_group bob && ok "a person added during the run stays" || bad "REMOVED a person's account"
[ "$RC" != 0 ] && ok "and the run fails, naming what is new" || bad "the run passed with new accounts on the box"
! has_user k2nodet && ok "its own k2nodet is still removed" || bad "k2nodet is left"

new_box m-swap
cat > "$W/midrun" <<'S'
sed 's/^k2nodet:x:991:991:/k2nodet:x:1500:1500:/' "$W/db/passwd" > "$W/p"; mv "$W/p" "$W/db/passwd"
sed 's/^k2nodet:x:991:/k2nodet:x:1500:/' "$W/db/group" > "$W/p"; mv "$W/p" "$W/db/group"
S
run_box
has_user k2nodet && [ "$RC" != 0 ] && ok "k2nodet with another uid than the run made stays" || bad "removed k2nodet by its name alone (exit $RC)"

new_box m-there; echo 'k2nodet:x:700:700::/nonexistent:/usr/sbin/nologin' >> "$W/db/passwd"; echo 'k2nodet:x:700:' >> "$W/db/group"; cp "$W/db/passwd" "$W/db/group" "$W/db.before/"
run_box
same_accounts && [ "$RC" = 0 ] && ok "a k2nodet that was there before stays" || bad "an older k2nodet (exit $RC)"

new_box m-pkg; echo 'echo nginx >> "$W/db/packages"' > "$W/midrun"
run_box
grep -qx nginx "$W/db/packages" && ok "a package somebody else installed during the run stays" || bad "REMOVED somebody else's package"
! grep -qx podman "$W/db/packages" && ok "the run's own packages are removed" || bad "podman is left"
grep -qx curl "$W/db/packages" && ok "a package that was there before stays" || bad "removed curl"

new_box m-dep; echo 'echo homelab-tool >> "$W/db/packages"; echo homelab-tool > "$W/depends-on-podman"' > "$W/midrun"
run_box
! grep -q 'apt-get purge' "$W/calls" && [ "$RC" != 0 ] && ok "nothing is purged when that would take another package along" || bad "purged with a dependent package (exit $RC)"

new_box m-dir; echo 'mkdir -p "$W/var/lib/k2-tenant-test-other"' > "$W/midrun"
run_box
[ -d "$W/var/lib/k2-tenant-test-other" ] && [ "$RC" != 0 ] && ok "a folder the run didn't write down is named, not removed" || bad "removed a folder by its pattern (exit $RC)"

if [ -z "$OLD_E2E" ]; then
    echo "== Podman's folders =="
    new_box p-mine; run_box
    [ "$RC" = 0 ] && [ -z "$(ls -A "$W/run")" ] && [ ! -e "$W/var/lib/containers" ] && ok "the folders this run's Podman made are gone" || bad "left: $(ls -A "$W/run" "$W/var/lib" | tr '\n' ' ') (exit $RC)"
    new_box p-theirs; mkdir -p "$W/var/lib/containers/storage"; run_box
    [ -d "$W/var/lib/containers/storage" ] && [ ! -e "$W/run/libpod" ] && [ "$RC" = 0 ] && ok "one that was there before stays" || bad "an older Podman folder (exit $RC)"
    new_box p-mount; echo "2 1 8:1 / $W/var/lib/containers/storage/overlay rw - overlay o rw" >> "$W/proc/self/mountinfo"; run_box
    [ -d "$W/var/lib/containers" ] && [ "$RC" != 0 ] && ok "one with a mount below it stays, and the run fails" || bad "removed under a mount (exit $RC)"
    echo "== --only =="
    new_box o-two; run_box --only first_test,second_test
    [ "$RC" = 0 ] && [ "$(grep -vc -- --list "$W/ran")" = 2 ] && grep -q 'job_wall_linux --ignored --exact second_test' "$W/ran" && ! grep -q podman "$W/calls" && ok "only the named tests run, with no Podman for them" || bad "--only (exit $RC)"
    new_box o-bad; run_box --only 'x;reboot'; [ "$RC" = 2 ] && untouched && ok "--only takes test names alone" || bad "--only with another word (exit $RC)"
    echo "== a package that is here is never upgraded =="
    new_box g-known; echo 'libx11-6' >> "$W/db/packages"; cp "$W/db/packages" "$W/db.before/"; echo 'libxdamage1 libx11-6' > "$W/newer"; refuses "--check on a box with an upgrade waiting" --check
    case "$OUT" in *"would upgrade packages that are here"*": libx11-6. "*"--only-upgrade libx11-6"*) ok "it names the package and the way out" ;; *) bad "doesn't name it" ;; esac
    refuses "the run on that box"
    new_box g-only; echo 'libx11-6' >> "$W/db/packages"; cp "$W/db/packages" "$W/db.before/"; echo 'libxdamage1 libx11-6' > "$W/newer"; run_box --only first_test
    [ "$RC" = 0 ] && ok "tests that don't need that package still run there (--only)" || bad "--only refused for a package it doesn't install (exit $RC)"
    new_box g-late; echo 'libx11-6' >> "$W/db/packages"; cp "$W/db/packages" "$W/db.before/"; echo 'libxdamage1 libx11-6' > "$W/newer-after-update"; run_box
    [ "$RC" = 1 ] && [ ! -e "$W/db/upgraded" ] && cmp -s "$W/db.before/packages" "$W/db/packages" && same_accounts && ok "an upgrade only the fresh lists know of stops the run before it, and the box is as it was" || bad "upgraded a package that was here (exit $RC)"
    case "$OUT" in *"differs from before"*) bad "the restore found a difference" ;; *) ok "and the restore finds no difference" ;; esac
    echo "== both AppArmor switches on =="
    new_box a-both; echo 1 > "$W/proc/sys/kernel/apparmor_restrict_unprivileged_userns"; echo 1 > "$W/proc/sys/kernel/apparmor_restrict_unprivileged_unconfined"; run_box
    [ "$RC" = 0 ] && grep -q 'job_wall_linux --ignored --skip a_userns_job_runs.* --skip only_a_userns_no_addr_filter' "$W/ran" && ok "the two tests that need a --userns job are skipped, by name" || bad "both switches (exit $RC)"
    [ "$(printf '%s\n' "$OUT" | grep -c '^NOT RUN .*AppArmor')" = 2 ] && ok "and the run says each was not run" || bad "not said"
    ! grep -q podman "$W/calls" && ok "and Podman isn't installed for nothing" || bad "installed Podman"
fi

echo "== a run that proves nothing fails =="
new_box n-fail; touch "$W/tests-fail"; run_box
[ "$RC" != 0 ] && same_accounts && ok "a failing test fails the run, and the box is still restored" || bad "a failing test (exit $RC)"
new_box n-none; touch "$W/no-match"; run_box
[ "$RC" != 0 ] && ok "a run where no test matched fails" || bad "0 tests passed counted as a pass"
if [ -z "$OLD_E2E" ]; then
    new_box n-sum; echo '# changed' >> "$D/k2-node"; refuses "a binary that isn't the one built"
    new_box n-check; run_box --check
    [ "$RC" = 0 ] && untouched && ok "--check changes nothing" || bad "--check (exit $RC)"
fi

echo
echo "node-userns-root-box: $pass passed, $failed failed"
[ "$failed" = 0 ]
