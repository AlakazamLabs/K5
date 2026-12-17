#!/usr/bin/env bash
# The last lines of an install: what runs now, what doesn't yet, and the one
# next command, from scripts/install-daemon.sh (what `curl ... | sh` runs) and
# from `k2 daemon install`, in the same words:
#
#   a first install       not running yet; the start command, with
#                         loginctl enable-linger and why
#   an update over a      the version that still runs, and the restart command
#   running server        of the unit that runs it
#   the same version      nothing else to do
#   no minisign           what it is for, how to get it here, nothing installed
#
# Hermetic: env -i, a temp HOME, stand-ins first on PATH (uname: Linux x86_64;
# systemctl, minisign, curl: /boot-status only; id -un: a user who never
# lingers). Loud. Run with: bash tests/packaging/daemon-install-last-lines.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
# ends <what> <output> <want>: the output's last lines are exactly <want>.
ends() {
    case "$2" in
        *"
$3" | "$3") ok "$1" ;;
        *) bad "$1"; { echo "      want the end to be:"; printf '%s\n' "$3" | sed 's/^/      > /'; echo "      got:"; printf '%s\n' "$2" | tail -12 | sed 's/^/      | /'; } >&2 ;;
    esac
}
lacks() { case "$2" in *"$3"*) bad "$1 (has $(printf %q "$3"))" ;; *) ok "$1" ;; esac; }

WORK="$(mktemp -d -t k2-last-lines-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
STUBS="$WORK/stubs"
FIX="$WORK/feed"
mkdir -p "$STUBS" "$FIX"
REAL_UNAME="$(command -v uname)"
REAL_ID="$(command -v id)"
stub() { cat >"$STUBS/$1"; chmod +x "$STUBS/$1"; }
stub uname <<EOS
#!/bin/sh
case "\${1:-}" in -s) echo Linux ;; -m) echo x86_64 ;; *) exec "$REAL_UNAME" "\$@" ;; esac
EOS
# id: STUB_UID 0 makes the caller root; the daemon user alice is 1001.
stub id <<EOS
#!/bin/sh
if [ "\${STUB_UID:-}" = 0 ]; then
    case "\$*" in -u) echo 0; exit 0 ;; -un) echo root; exit 0 ;; "-u alice") echo 1001; exit 0 ;; esac
fi
[ "\${1:-}" = -un ] && { echo k2-test-nobody; exit 0; }
exec "$REAL_ID" "\$@"
EOS
stub getent <<'EOS'
#!/bin/sh
[ "$1 $2" = "passwd alice" ] && { echo "alice:x:1001:1001::$HOME:/bin/bash"; exit 0; }
exit 2
EOS
# runuser -u <user> -- <cmd>: runs <cmd> here.
stub runuser <<'EOS'
#!/bin/sh
while [ $# -gt 0 ] && [ "$1" != -- ]; do shift; done
shift
exec "$@"
EOS
stub minisign <<'EOS'
#!/bin/sh
printf 'timestamp:1\tfile:k2-daemon-linux-x86_64\tversion:0.46.7\n'
EOS
# systemctl: the unit in $STUB_UNIT ("user" or "system") exists and is active.
# With STUB_NEED_XDG=1 a --user call without XDG_RUNTIME_DIR finds no bus, as
# under root's runuser.
stub systemctl <<'EOS'
#!/bin/sh
scope=system
[ "${1:-}" = --user ] && { scope=user; shift; }
if [ "$scope" = user ] && [ "${STUB_NEED_XDG:-}" = 1 ] && [ -z "${XDG_RUNTIME_DIR:-}" ]; then
    echo "Failed to connect to bus: No medium found" >&2
    exit 1
fi
[ "$scope" = "${STUB_UNIT:-}" ] || exit 4
case "$1" in
    cat) [ "$2" = k2-daemon.service ] || exit 1; printf '[Service]\nExecStart=%s\n' "$HOME/.local/bin/k2-daemon" ;;
    *) exit 0 ;;
esac
EOS
stub curl <<'EOS'
#!/bin/sh
[ -n "${STUB_RUNNING:-}" ] && printf '{"ops":{"version":"1"},"phase":"ready","version":"%s"}' "$STUB_RUNNING" && exit 0
exit 7
EOS
printf 'new\n' >"$FIX/k2-daemon-linux-x86_64"
SHA="$(python3 -I -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$FIX/k2-daemon-linux-x86_64")"
printf 'untrusted comment: test\nRUQ-test\n' >"$FIX/d.sig2"
printf '{"version":"0.46.7","artifacts":{"linux-x86_64":{"url":"file://%s","sha256":"%s","sig2":"file://%s"}}}\n' \
    "$FIX/k2-daemon-linux-x86_64" "$SHA" "$FIX/d.sig2" >"$FIX/daemon-latest.json"

# run <reader> <home> [args...]: sets OUT, RC. UNIT and RUNNING are the stubs'.
UNIT=""
RUNNING=""
PROFILE=1
run() {
    local reader="$1"
    H="$WORK/$2"
    shift 2
    mkdir -p "$H/.k2"
    [ "$PROFILE" = 1 ] && echo 'PATH="$HOME/.local/bin:$PATH"' >"$H/.profile" || rm -f "$H/.profile"
    rm -f "$H/.k2/daemon.port"
    [ -n "$RUNNING" ] && echo 40999 >"$H/.k2/daemon.port" && chmod "${PORT_MODE:-644}" "$H/.k2/daemon.port"
    if [ "$reader" = installer ]; then
        set -- sh "$ROOT/scripts/install-daemon.sh" --no-root-helper "$@"
    else
        set -- bash "$ROOT/cli/k2" daemon install "$@"
    fi
    RC=0
    OUT="$(env -i PATH="$STUBS:${ONLY_PATH:-$PATH}" HOME="$H" TMPDIR="$WORK" STUB_UNIT="$UNIT" STUB_RUNNING="$RUNNING" \
        STUB_UID="${AS_ROOT:-}" STUB_NEED_XDG="${AS_ROOT:+1}" \
        K2_INSTALL_ROOT="$WORK/root" "$@" --manifest-url "file://$FIX/daemon-latest.json" 2>&1)" || RC=$?
}
no_old_words() { for w in PRD "legacy" "Standalone" "follow-up"; do lacks "$1: no \"$w\"" "$OUT" "$w"; done; }

START="systemctl --user daemon-reload && systemctl --user enable --now k2-daemon"
WHY="The last part, loginctl enable-linger, keeps K2 running when you log out and starts it again after a reboot. Without it, K2 stops when you log out."
STOPS="K2 also stops when you log out of this computer. To keep it running: loginctl enable-linger"
DONE="K2 0.46.7 is installed and running. There's nothing else to do."
STILL="K2 0.46.7 is installed, but 0.46.6 is still running until you restart it."
for reader in installer cli; do
    echo "== $reader =="
    next="Not set up yet: reaching K2 from your other devices. Once it runs, "
    if [ "$reader" = installer ]; then
        next="${next}log out and in again so this computer finds the k2 command, then run: k2 connect login"
    else
        next="${next}run: k2 connect login"
    fi
    run "$reader" "$reader-first"
    [ "$RC" = 0 ] && ok "$reader, first install: exit 0" || bad "$reader, first install: exit $RC"
    ends "$reader, first install" "$OUT" "K2 0.46.7 is installed. It isn't running yet.

Start it:
  $START && loginctl enable-linger

$WHY

$next"
    no_old_words "$reader, first install"
    run "$reader" "$reader-first"
    ends "$reader, again before the first start: no step for a first install" "$OUT" "$WHY"

    RUNNING=0.46.6
    UNIT=system
    run "$reader" "$reader-first" --no-service
    ends "$reader, an older one runs in a system unit" "$OUT" "$STILL

Restart it:
  sudo systemctl restart k2-daemon"
    UNIT=user
    run "$reader" "$reader-first" --no-service
    ends "$reader, an older one runs in a user unit" "$OUT" "$STILL

Restart it:
  systemctl --user $([ "$reader" = installer ] && echo "daemon-reload && systemctl --user restart k2-daemon" || echo "restart k2-daemon")

$STOPS"
    no_old_words "$reader, an update"
    UNIT=""
    run "$reader" "$reader-first"
    ends "$reader, an older one runs in no unit" "$OUT" "$STILL

Restart it the way you started it. No systemd unit of this computer runs it."
    RUNNING=0.46.7
    run "$reader" "$reader-first"
    ends "$reader, the same version runs" "$OUT" "$DONE"
    RUNNING='0.46.6$(reboot)'
    run "$reader" "$reader-first"
    lacks "$reader, an answer that is no version is not repeated" "$OUT" "\$(reboot)"
    RUNNING=""
    run "$reader" "$reader-noservice" --no-service
    ends "$reader, --no-service" "$OUT" "Start it from your own service. The program is:
  $H/.local/bin/k2-daemon"
done

echo "== the installer alone: finding the k2 command =="
PROFILE=0
run installer plain
ends "a profile without ~/.local/bin: where the command is" "$OUT" \
    "Not set up yet: reaching K2 from your other devices. Once it runs, run: k2 connect login (the k2 command is in ~/.local/bin)"
ONLY_PATH="$WORK/onpath/.local/bin:$PATH" run installer onpath
ends "~/.local/bin on PATH: no new login" "$OUT" \
    "Not set up yet: reaching K2 from your other devices. Once it runs, run: k2 connect login"
mkdir -p "$WORK/root/var/lib/systemd/linger"
: >"$WORK/root/var/lib/systemd/linger/k2-test-nobody"
run installer lingers
lacks "a user who lingers: not told to" "$OUT" "enable-linger"
rm -rf "$WORK/root"

echo "== k2 daemon install restarts the unit it finds =="
PROFILE=1
UNIT=system
run cli cli-sys
ends "a system unit" "$OUT" "$DONE"
UNIT=user
run cli cli-user
ends "a user unit, and its user doesn't linger" "$OUT" "$DONE

$STOPS"
UNIT=""

echo "== root installs for another user (--user alice) =="
AS_ROOT=0
UNIT=user
RUNNING=0.46.7
run installer root-alice --user alice
[ "$RC" = 0 ] && ok "root --user alice: exit 0" || bad "root --user alice: exit $RC"
ends "root, the same version in alice's user unit: alice's linger, by name" "$OUT" "$DONE

K2 also stops when alice logs out of this computer. To keep it running: loginctl enable-linger alice"
RUNNING=0.46.6
run installer root-alice --user alice
ends "root, an older one in alice's user unit (found through her own bus)" "$OUT" "$STILL

Restart it (log in as alice first):
  systemctl --user daemon-reload && systemctl --user restart k2-daemon

K2 also stops when alice logs out of this computer. To keep it running: loginctl enable-linger alice"
RUNNING=""
UNIT=""
run installer root-alice-first --user alice
ends "root, a first install for alice" "$OUT" "K2 0.46.7 is installed. It isn't running yet.

Start it (log in as alice first):
  $START && loginctl enable-linger

The last part, loginctl enable-linger, keeps K2 running when alice logs out and starts it again after a reboot. Without it, K2 stops when alice logs out.

Not set up yet: reaching K2 from your other devices. Once it runs, run: k2 connect login"
AS_ROOT=""

echo "== an unreadable daemon.port =="
if [ "$(id -u)" != 0 ]; then
    RUNNING=0.46.6
    PORT_MODE=000
    for reader in installer cli; do
        run "$reader" "$reader-noport"
        [ "$RC" = 0 ] && ok "$reader: exit 0" || { bad "$reader: exit $RC"; printf '%s\n' "$OUT" | tail -5 | sed 's/^/      | /' >&2; }
        lacks "$reader: no version it couldn't read" "$OUT" "still running"
    done
    PORT_MODE=""
    RUNNING=""
fi

echo "== the universe check, in each copy, under pipefail =="
# A fake /etc per layout; each copy's minisign_how runs against it in sh and in
# bash with set -euo pipefail (the bash CLI's own settings).
mkapt() { # <name> <file under etc/apt> <components line>
    local r="$WORK/apt-$1"
    mkdir -p "$r/etc/apt/sources.list.d"
    echo "ID=ubuntu" >"$r/etc/os-release"
    [ -z "$2" ] || printf '# universe is named in a comment\n%s\n' "$3" >"$r/etc/apt/$2"
    echo "$r"
}
copy_of() { # <file> <minisign function> <universe function> <root>
    sed -n "/^$3() {/,/^}/p;/^$2() {/,/^}/p" "$ROOT/$1" \
        | sed -e "s#/etc/os-release#$4/etc/os-release#" -e "s#! $3; then#! $3 \"$4\"; then#"
}
HAS="Install it:
  sudo apt-get update && sudo apt-get install -y minisign"
LEFT="It's in Ubuntu's \"universe\" packages, which this computer's package sources (/etc/apt) leave out. Add universe there, then:
  sudo apt-get update && sudo apt-get install -y minisign"
stub apt-get </dev/null
for layout in "sources-only|sources.list.d/ubuntu.sources|Components: main universe restricted|has" \
    "list-only|sources.list|deb http://archive.example.invalid noble main universe|has" \
    "list-d-only|sources.list.d/extra.list|deb http://archive.example.invalid noble universe|has" \
    "without|sources.list.d/ubuntu.sources|Components: main restricted|left" \
    "nothing|||left"; do
    IFS='|' read -r name file line want <<<"$layout"
    r="$(mkapt "$name" "$file" "$line")"
    [ "$want" = has ] && want="$HAS" || want="$LEFT"
    for c in "scripts/install-daemon.sh minisign_how apt_lists_universe" "cli/src/daemon-install.sh _daemon_minisign_how _daemon_apt_lists_universe"; do
        set -- $c
        copy_of "$1" "$2" "$3" "$r" >"$WORK/fn.sh"
        [ -s "$WORK/fn.sh" ] || { bad "$1: no $3"; continue; }
        for sh in "sh" "bash -c set\ -euo\ pipefail;\ .\ \"\$0\";\ $2"; do
            if [ "$sh" = sh ]; then
                got="$(PATH="$STUBS:$PATH" SVC_KIND=systemd sh -c ". \"\$0\"; $2" "$WORK/fn.sh" 2>&1)" || true
            else
                got="$(PATH="$STUBS:$PATH" SVC_KIND=systemd bash -c "set -euo pipefail; . \"\$0\"; $2" "$WORK/fn.sh" 2>&1)" || true
            fi
            label="${1##*/}, $name, $([ "$sh" = sh ] && echo sh || echo 'bash -euo pipefail')"
            [ "$got" = "$want" ] && ok "$label" || { bad "$label"; printf '%s\n' "$got" | sed 's/^/      | /' >&2; }
        done
    done
done
rm -f "$STUBS/apt-get"

echo "== no minisign =="
BARE="$WORK/bare"
mkdir -p "$BARE"
for d in /usr/bin /bin; do
    for f in "$d"/*; do
        b="${f##*/}"
        case "$b" in minisign | apt-get | dnf | pacman) continue ;; esac
        [ -e "$BARE/$b" ] || ln -s "$f" "$BARE/$b"
    done
done
for p in python3; do [ -e "$BARE/$p" ] || ln -s "$(command -v "$p")" "$BARE/$p"; done
mv "$STUBS/minisign" "$WORK/minisign-stub"
for tool in apt-get dnf pacman none; do
    rm -f "$STUBS/apt-get" "$STUBS/dnf" "$STUBS/pacman"
    case "$tool" in
        apt-get) want="  sudo apt-get update && sudo apt-get install -y minisign" ;;
        dnf) want="  sudo dnf install -y minisign" ;;
        pacman) want="  sudo pacman -S minisign" ;;
        none) want="Get it from https://jedisct1.github.io/minisign/" ;;
    esac
    [ "$tool" = none ] || stub "$tool" </dev/null
    for reader in installer cli; do
        ONLY_PATH="$BARE" run "$reader" "bare-$reader"
        [ "$RC" = 1 ] && ok "$reader, $tool: exit 1" || bad "$reader, $tool: exit $RC"
        again="$([ "$reader" = installer ] && echo line || echo command)"
        ends "$reader, $tool: how to get it" "$OUT" "$want
Then run the same $again again."
        case "$OUT" in
            *"minisign is required and isn't installed here. It checks that the download really comes from Alakazam Labs. Nothing was installed."*) ok "$reader, $tool: what it is for" ;;
            *) bad "$reader, $tool: what it is for" ;;
        esac
        [ ! -e "$H/.local/bin/k2-daemon" ] && ok "$reader, $tool: nothing installed" || bad "$reader, $tool: something was installed"
    done
done

echo
echo "daemon-install-last-lines: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
