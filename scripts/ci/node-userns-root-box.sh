#!/usr/bin/env bash
# node-userns-root-box.sh: the box half of the job wall's root tests. It
# runs ON a Linux box, as root, from a folder that holds it, the test
# binaries and their SHA256SUMS (scripts/ci/node-userns-root-e2e.sh builds
# that folder; it needs no ssh, no K5 CLI and no checkout on the box).
#
#   sudo bash node-userns-root-box.sh --check          is this box fit? changes nothing
#   sudo bash node-userns-root-box.sh                  check, run, restore
#   sudo bash node-userns-root-box.sh --only NAME[,NAME]   only these root
#                                                      tests of job_wall_linux
#   sudo bash node-userns-root-box.sh --tenant-tests   also the tenant wall
#                                                      test, which makes and
#                                                      wipes slot accounts
#
# WHERE IT RUNS: only on a box with NO tenant slot, paused, with no job
# unit running. Any sign of a tenant refuses it, before anything changes:
# a k2job-<1..> user, a k2t-<1..> group, a tenant line in jobs.toml, a
# slot above 0 in servers.toml, a folder under /var/lib/k2node-t. There is
# no flag past that. A question it can't answer (getent or systemctl
# fails) refuses too. (On 11-28 an earlier version's restore removed a real
# node's tenant users.)
#
# WHAT IT REMOVES: only what it made itself and wrote down as it made it:
#   - the user and group k2nodet, while the name still has the exact uid
#     and gid written down; never when it was there before;
#   - the packages its own apt runs added, and only if removing them takes
#     nothing else along;
#   - its work folder, /var/lib/k2-userns-e2e;
#   - Podman's own folders (/run/containers, /run/libpod, /run/podman,
#     /var/lib/containers), each only if it wasn't there before, this run
#     installed Podman and it is gone again, and nothing is mounted below;
#   - the AppArmor profile k2-job-userns, if it was neither loaded nor on
#     disk before and no job unit is running.
# It never upgrades a package that was here: that can't be put back, so if
# installing the test packages would, it refuses and says what to upgrade.
# Anything else that is new after the tests (an account, a unit, a network
# namespace, a folder) may be somebody else's: it is named and the run
# fails, but it is never removed.
#
# Exit: 0 the tests passed and the box is as it was; 1 not; 2 usage; 3 the
# box isn't fit, and nothing changed.
set -uo pipefail

usage() { echo "usage: node-userns-root-box.sh [--check] [--only NAME[,NAME]] [--tenant-tests]" >&2; exit 2; }
CHECK_ONLY=0
TENANT=0
ONLY=""
while [ $# -gt 0 ]; do
    case "$1" in
        --check) CHECK_ONLY=1 ;;
        --tenant-tests) TENANT=1 ;;
        --only) [ $# -ge 2 ] && [[ "$2" =~ ^[a-z0-9_]+(,[a-z0-9_]+)*$ ]] || usage; ONLY="${2//,/ }"; shift ;;
        *) usage ;;
    esac
    shift
done

HERE="$(cd "$(dirname "$0")" && pwd)"
CONFIG=/etc/k2-node
TENANTS_ROOT=/var/lib/k2node-t
WORK=/var/lib/k2-userns-e2e
PROFILE=/etc/apparmor.d/k2-job-userns
NODE_USER=k2nodet
BINS="k2-node job_wall_linux job_userns_linux tenant_wall_linux"
# What Podman makes on the machine when it is installed or run.
PODMAN_DIRS="/run/containers /run/libpod /run/podman /var/lib/containers"
switch() { cat "/proc/sys/kernel/$1" 2>/dev/null; }
# Both AppArmor switches on: a --userns job is refused here (another test
# proves that), so the tests that need one can't run, nor need their tools.
USERNS_JOBS=1
[ "$(switch apparmor_restrict_unprivileged_userns)" = 1 ] && [ "$(switch apparmor_restrict_unprivileged_unconfined)" = 1 ] && USERNS_JOBS=0
# Podman and Chrome: only for the one test that uses them.
NEED_PODMAN=$USERNS_JOBS
[ -z "$ONLY" ] || case " $ONLY " in *" a_userns_job_runs_rootless_podman_and_chromiums_sandbox "*) ;; *) NEED_PODMAN=0 ;; esac

# Every package the tests may install.
PKGS_BASE="acl ca-certificates curl python3 git iproute2"
PKGS_PODMAN="podman crun uidmap unzip"
# Chrome headless shell's libraries (the sound one is named per release).
PKGS_CHROME="libnss3 libatk-bridge2.0-0 libatk1.0-0 libcups2 libdrm2 libgbm1 libxkbcommon0 libxcomposite1 libxdamage1 libxrandr2 libxfixes3 libpango-1.0-0 libcairo2"

# ── is the box fit ───────────────────────────────────────────────────
# Prints each reason and returns 3 when it isn't.
check_box() {
    local bad=0 pw gr units state
    refuse() { echo "REFUSED: $*" >&2; bad=3; }
    pw="$(getent passwd)" && grep -q '^root:' <<<"$pw" || refuse "can't read this box's users, so it can't be shown to have no tenant"
    gr="$(getent group)" && grep -q '^root:' <<<"$gr" || refuse "can't read this box's groups, so it can't be shown to have no tenant"
    local n
    for n in $(cut -d: -f1 <<<"$pw" | grep -E '^k2job-[1-9][0-9]*(-[0-9]+)?$'); do refuse "this node has a tenant: user $n"; done
    for n in $(cut -d: -f1 <<<"$gr" | grep -E '^k2t-[1-9][0-9]*$'); do refuse "this node has a tenant: group $n"; done
    if [ -e "$CONFIG/jobs.toml" ]; then
        [ -r "$CONFIG/jobs.toml" ] || refuse "can't read $CONFIG/jobs.toml"
        grep -Eq '^[[:space:]]*(\[[[:space:]]*tenants[[:space:]]*\.|"?[1-9][0-9]*"?[[:space:]]*=|tenants[[:space:]]*[.=])' "$CONFIG/jobs.toml" && refuse "this node has a tenant: a tenant line in $CONFIG/jobs.toml"
    fi
    if [ -e "$CONFIG/servers.toml" ]; then
        [ -r "$CONFIG/servers.toml" ] || refuse "can't read $CONFIG/servers.toml"
        grep -Eq '(^|[,{[:space:]])"?slot"?[[:space:]]*=[[:space:]]*[1-9]' "$CONFIG/servers.toml" && refuse "this node has a tenant: a slot above 0 in $CONFIG/servers.toml"
    fi
    if [ -e "$TENANTS_ROOT" ]; then
        n="$(ls -A "$TENANTS_ROOT")" || refuse "can't read $TENANTS_ROOT"
        [ -z "$n" ] || refuse "this node has tenant folders: $TENANTS_ROOT/$(tr '\n' ' ' <<<"$n")"
    fi
    if units="$(systemctl list-units --plain --no-legend --state=active,activating,deactivating 'k2job-*')"; then
        units="$(awk '{print $1}' <<<"$units" | tr '\n' ' ')"
        [ -z "${units// /}" ] || refuse "job units are running ($units): pause the node and let its jobs end"
    else
        refuse "systemctl can't list the job units, so it can't be shown that no job runs"
    fi
    if [ -e "$CONFIG/jobs.toml" ] || [ -e "$CONFIG/admin.toml" ]; then
        state="$(sed -n -E 's/^[[:space:]]*state[[:space:]]*=[[:space:]]*"([a-z]*)".*/\1/p' "$CONFIG/control.toml" 2>/dev/null | head -1)"
        case "$state" in
            paused|stopped) ;;
            *) refuse "this compute node isn't paused (control: ${state:-active}): sudo k2-node pause" ;;
        esac
    fi
    [ ! -e "$WORK" ] || refuse "$WORK is there already (another run, or one that was cut off): look at it and remove it by hand"
    return $bad
}

apt_plan() { DEBIAN_FRONTEND=noninteractive apt-get install -s -y -q --no-install-recommends --no-upgrade "$@"; }
# The installed packages an apt plan (stdin) would upgrade: "Inst name
# [the version here] (the new one …)".
upgrades() { awk '$1 == "Inst" && $3 ~ /^\[/ {printf "%s%s", s, $2; s = " "}'; }
# With the package lists that are here: a first look, before any change. The
# run looks again after its apt-get update.
check_packages() {
    local want="$PKGS_BASE" plan up
    [ "$NEED_PODMAN" = 0 ] || want="$want $PKGS_PODMAN $PKGS_CHROME"
    # shellcheck disable=SC2086 # one word per package
    plan="$(apt_plan $want 2>/dev/null)" || { echo "NOTE: apt can't plan the test packages with the lists that are here; the run updates them and looks again"; return 0; }
    up="$(upgrades <<<"$plan")"
    [ -z "$up" ] || { echo "REFUSED: installing the test packages would upgrade packages that are here, which can't be put back: $up. Bring them up to date first: sudo apt-get update && sudo apt-get install --only-upgrade $up" >&2; return 3; }
}

[ "$(id -u)" = 0 ] || { echo "REFUSED: run it as root (sudo)" >&2; exit 3; }
check_box || { echo "node-userns-root-box: this box isn't fit for the root tests; nothing was changed" >&2; exit 3; }
check_packages || { echo "node-userns-root-box: this box isn't fit for the root tests; nothing was changed" >&2; exit 3; }
echo "box check: no tenant slot, no job running, paused (or not a compute node)"
if [ "$CHECK_ONLY" = 1 ]; then echo "node-userns-root-box: FIT (nothing was changed)"; exit 0; fi

( cd "$HERE" && sha256sum -c SHA256SUMS ) || { echo "REFUSED: a file here isn't the one that was built (SHA256SUMS); nothing was changed" >&2; exit 3; }

# The tenant wall test makes slot accounts with the node's own names. Hold
# the node's tenant lock so a real slot can't be made beside them.
if [ "$TENANT" = 1 ] && [ -d "$CONFIG" ]; then
    exec 9>>"$CONFIG/.tenant-ops.lock" && flock -n 9 || { echo "REFUSED: $CONFIG/.tenant-ops.lock is held (a tenant change is running); nothing was changed" >&2; exit 3; }
    check_box || { echo "node-userns-root-box: this box isn't fit any more; nothing was changed" >&2; exit 3; }
fi

# ── from here on the box changes ─────────────────────────────────────
mkdir -m 0755 "$WORK" || { echo "REFUSED: can't make $WORK; nothing was changed" >&2; exit 3; }
S="$WORK/state"
mkdir -m 0700 "$S"
: > "$S/made.packages"
rc=0
fatal() { echo "FATAL: $*" >&2; rc=1; }

snapshot() {
    getent passwd | cut -d: -f1,3,4 | sort > "$S/users.$1"
    getent group | cut -d: -f1,3 | sort > "$S/groups.$1"
    cat /proc/sys/user/max_user_namespaces > "$S/maxns.$1"
    systemctl list-units --all --plain --no-legend 'k2job-*' | awk '{print $1}' | sort > "$S/units.$1"
    ip netns list 2>/dev/null | awk '{print $1}' | sort > "$S/netns.$1"
    ls -d /var/lib/k2-nodesec-test-* /var/lib/k2-tenant-test-* /run/k2na-test-*.sock /run/k2na-tw-*.sock "$PROFILE" $PODMAN_DIRS 2>/dev/null | sort > "$S/paths.$1"
    { grep -o '^k2-job-userns ' /sys/kernel/security/apparmor/profiles 2>/dev/null || true; } > "$S/aaprofile.$1"
    installed | sort > "$S/packages.$1"
}
installed() { dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' 2>/dev/null | awk '$1 == "ii" {print $2, $3}'; }
is_installed() { [ "$(dpkg-query -W -f '${db:Status-Abbrev}' "$1" 2>/dev/null | tr -d ' ')" = ii ]; }

# Install the packages that are missing, and write down exactly the ones
# this apt run added (never one that was here, never an upgrade).
apt_install() {
    local p want="" plan up
    for p in "$@"; do is_installed "$p" || want="$want $p"; done
    [ -n "$want" ] || return 0
    # shellcheck disable=SC2086 # one word per package
    plan="$(apt_plan $want)" || return 1
    up="$(upgrades <<<"$plan")"
    if [ -n "$up" ]; then
        echo "REFUSED: installing$want would upgrade packages that are here, which can't be put back: $up. Nothing of it was installed. Bring them up to date first: sudo apt-get update && sudo apt-get install --only-upgrade $up" >&2
        return 1
    fi
    plan="$(awk '$1 == "Inst" && $3 !~ /^\[/ {print $2}' <<<"$plan")"
    for p in $plan; do is_installed "$p" || echo "$p" >> "$S/planned"; done
    # shellcheck disable=SC2086
    DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends --no-upgrade $want >/dev/null
    local st=$?
    for p in $(cat "$S/planned" 2>/dev/null); do
        is_installed "$p" && ! grep -qxF -- "$p" "$S/made.packages" && echo "$p" >> "$S/made.packages"
    done
    rm -f "$S/planned"
    return $st
}

restored=0
restore() {
    [ "$restored" = 0 ] || return 0
    restored=1
    trap '' INT TERM HUP # nothing cuts the restore short
    cd /
    echo "== restore (only what this run made)"
    snapshot after
    # The account this run made, while it is still that account.
    if [ -s "$S/made.account" ]; then
        local uid gid now
        read -r uid gid < "$S/made.account"
        now="$(getent passwd "$NODE_USER" | cut -d: -f3,4)"
        if [ "$now" = "$uid:$gid" ] && [ "$(getent group "$NODE_USER" | cut -d: -f3)" = "$gid" ]; then
            userdel "$NODE_USER" && echo "removed user $NODE_USER (uid $uid), made by this run"
            # userdel takes the user's own group along on most distros.
            if [ "$(getent group "$NODE_USER" | cut -d: -f3)" = "$gid" ]; then groupdel "$NODE_USER"; fi
            echo "removed group $NODE_USER (gid $gid), made by this run"
        else
            fatal "$NODE_USER isn't the account this run made ($uid:$gid then, ${now:-gone} now); left alone"
        fi
    fi
    # The profile k2-node loads for --userns units.
    if [ ! -s "$S/aaprofile.before" ] && ! grep -qxF -- "$PROFILE" "$S/paths.before" && { [ -s "$S/aaprofile.after" ] || [ -e "$PROFILE" ]; }; then
        if [ -z "$(systemctl list-units --plain --no-legend --state=active,activating,deactivating 'k2job-*')" ]; then
            { [ ! -s "$S/aaprofile.after" ] || apparmor_parser -R "$PROFILE"; } && rm -f -- "$PROFILE" && echo "unloaded and removed AppArmor profile k2-job-userns"
        else
            fatal "job units are running, so AppArmor profile k2-job-userns is left loaded"
        fi
    fi
    # The packages this run's apt added, if that takes nothing else along.
    if [ -s "$S/made.packages" ]; then
        local mine plan other
        mine="$(tr '\n' ' ' < "$S/made.packages")"
        # shellcheck disable=SC2086 # one word per package
        if plan="$(DEBIAN_FRONTEND=noninteractive apt-get purge -s -y -q $mine)"; then
            other="$(awk '$1 == "Remv" || $1 == "Purg" {print $2}' <<<"$plan" | sort -u | grep -vxF -f "$S/made.packages" | tr '\n' ' ')"
            if [ -n "${other// /}" ]; then
                fatal "removing this run's packages would also remove $other: all left installed: $mine"
            else
                # shellcheck disable=SC2086
                DEBIAN_FRONTEND=noninteractive apt-get purge -y -q $mine >/dev/null && echo "removed packages: $mine" || fatal "apt couldn't remove: $mine"
            fi
        else
            fatal "apt can't say what removing this run's packages would do; left installed: $mine"
        fi
    fi
    # Podman's folders, when this run brought Podman and took it away again.
    local d
    if grep -qxF podman "$S/made.packages" && ! is_installed podman; then
        for d in $PODMAN_DIRS; do
            [ -e "$d" ] || continue
            if grep -qxF -- "$d" "$S/paths.before"; then continue; fi
            if awk -v d="$d" 'index($5 "/", d "/") == 1 {f = 1} END {exit !f}' /proc/self/mountinfo; then
                fatal "something is mounted under $d; left alone"
            else
                rm -rf -- "$d" && echo "removed $d, made by this run's Podman"
            fi
        done
    fi
    snapshot restored
    local k
    for k in users groups maxns units netns paths packages aaprofile; do
        if ! cmp -s "$S/$k.before" "$S/$k.restored"; then
            fatal "$k differs from before the run (< before, > now). What is new isn't known to be this run's, so it is left alone; look at it and clean up by hand:"
            diff "$S/$k.before" "$S/$k.restored" >&2
        fi
    done
    cmp -s "$S/maxns.before" "$S/maxns.after" || fatal "the machine's max_user_namespaces changed during the run"
    rm -rf -- "$WORK" && echo "removed $WORK"
}
snapshot before
trap 'restore' EXIT
trap 'fatal "interrupted"; exit 1' INT TERM HUP

echo "== set up"
mkdir -m 0755 "$WORK/bin"
for b in $BINS; do install -m 0755 "$HERE/$b" "$WORK/bin/$b" || fatal "can't copy $b"; done
if getent passwd "$NODE_USER" >/dev/null || getent group "$NODE_USER" >/dev/null; then
    echo "NOTE: $NODE_USER was here before the run; it is used and stays"
elif useradd --system --user-group --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "$NODE_USER"; then
    getent passwd "$NODE_USER" | awk -F: '{print $3, $4}' > "$S/made.account"
    echo "made user and group $NODE_USER ($(tr ' ' ':' < "$S/made.account"))"
else
    fatal "useradd $NODE_USER"
fi
apt-get update -q >/dev/null || echo "NOTE: apt-get update failed; using the lists that are here"
# shellcheck disable=SC2086 # one word per package
apt_install $PKGS_BASE || fatal "can't install the test packages"
CHROME=""
if [ "$NEED_PODMAN" = 1 ]; then
# shellcheck disable=SC2086
apt_install $PKGS_PODMAN || fatal "can't install Podman"
# shellcheck disable=SC2086
apt_install $PKGS_CHROME || fatal "can't install Chrome's libraries"
apt_install libasound2t64 2>/dev/null || apt_install libasound2 || fatal "no libasound"
echo "packages this run added: $(tr '\n' ' ' < "$S/made.packages")"
# Chrome lives in the work folder: a job unit sees neither /tmp nor /home.
mkdir -m 0755 "$WORK/chrome"
url="$(curl -fsSL https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json \
    | python3 -c 'import json,sys
d = json.load(sys.stdin)["channels"]["Stable"]
print(next(x["url"] for x in d["downloads"]["chrome-headless-shell"] if x["platform"] == "linux64"))')"
[ -n "$url" ] || fatal "no Chrome headless shell download"
echo "chrome: $url"
curl -fsSL "$url" -o "$WORK/chrome/chs.zip" && unzip -q "$WORK/chrome/chs.zip" -d "$WORK/chrome" || fatal "Chrome download"
CHROME="$(find "$WORK/chrome" -name chrome-headless-shell -type f | head -1)"
chmod -R a+rX "$WORK/chrome"
if [ -z "$CHROME" ] || ldd "$CHROME" | grep 'not found' >&2; then fatal "Chrome's shell or its libraries are missing"; fi
fi
cd /

total=0
# run <how many tests must pass> <binary> <args...>: fails unless exactly
# that many passed (a name that matches no test "passes" 0).
run() {
    local want="$1" bin="$2" got st
    shift 2
    echo "== $bin $* ($want test(s))"
    env K2_NODE_ROOT_E2E=1 K2_NODE_E2E_BIN="$WORK/bin/k2-node" K2_E2E_CHROME="$CHROME" "$WORK/bin/$bin" "$@" --test-threads=1 --nocapture 2>&1 9>&- | tee "$S/run.log"
    st="${PIPESTATUS[0]}"
    got="$(sed -n -E 's/^test result: ok\. ([0-9]+) passed; 0 failed;.*/\1/p' "$S/run.log" | tail -1)"
    [ "$st" = 0 ] || fatal "$bin $*: exit $st"
    [ "$want" -gt 0 ] 2>/dev/null || fatal "$bin $*: no test matches"
    [ "${got:-none}" = "$want" ] || fatal "$bin $*: ${got:-no} test(s) passed, not $want"
    total=$((total + ${got:-0}))
}
count() { "$WORK/bin/$1" "${@:2}" --list 2>/dev/null 9>&- | grep -c ': test$'; }

if [ "$rc" = 0 ] && [ -n "$ONLY" ]; then
    for t in $ONLY; do run 1 job_wall_linux --ignored --exact "$t"; done
elif [ "$rc" = 0 ]; then
    run "$(count job_userns_linux --include-ignored)" job_userns_linux --include-ignored
    # Every root test of the job wall, but for the ones that need a --userns
    # job to run where none may.
    if [ "$USERNS_JOBS" = 1 ]; then
        run "$(count job_wall_linux --ignored)" job_wall_linux --ignored
    else
        NEED="a_userns_job_runs_rootless_podman_and_chromiums_sandbox only_a_userns_no_addr_filter_job_writes_proc_sys_net_and_only_its_own_namespaces"
        skips=()
        for t in $NEED; do
            skips+=(--skip "$t")
            echo "NOT RUN $t: both AppArmor switches are on here, so --userns jobs are refused. Run it on a box where they aren't both on"
        done
        run "$(count job_wall_linux --ignored "${skips[@]}")" job_wall_linux --ignored "${skips[@]}"
    fi
    if [ "$TENANT" = 1 ]; then
        run 1 tenant_wall_linux --ignored --exact userns_and_the_denylist_are_walled_for_team_own_and_owner_jobs
    else
        echo "NOT RUN tenant_wall_linux (it makes slot accounts; --tenant-tests runs it)"
    fi
    [ "$total" -gt 0 ] || fatal "no test ran"
fi

restore
trap - EXIT
if [ "$rc" = 0 ]; then
    [ "$USERNS_JOBS" = 1 ] || echo "node-userns-root-box: the tests that need a --userns job were NOT RUN here (see above)"
    echo "node-userns-root-box: OK: $total root tests passed, 0 failed; this box is as it was"
else
    echo "node-userns-root-box: FAILED (see FATAL above)" >&2
fi
exit "$rc"
