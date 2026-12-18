#!/usr/bin/env bash
# scripts/provision-k5-server.sh end to end, as root, on a FRESH Ubuntu 24.04
# box with systemd (a throwaway VM or systemd container; never a box that
# matters: it creates the k2 user, a system unit, the root helper and its
# sudoers line). It installs a REAL published K5 release from K5's feed
# (dl.k5.dev, else the GitHub fallback). There is no tunnel token, so
# nothing is paired and no name is claimed.
#
#   sudo K5_VERSION=0.47.5-rc.6 bash tests/linux/provision_k5_server_e2e.sh <checkout>
#
# <checkout> holds scripts/provision-k5-server.sh, scripts/provision-k2-server.sh
# and scripts/lib/provision-k5-mode.sh. Apps and Sew are skipped
# (K2_SKIP_APPS, K2_SKIP_SEW): they are provision-k2-server.sh's unchanged
# steps and need Podman and a large download.
#
# Checks, in order:
#  1. the dry run changes nothing (no user, unit, helper or command);
#  2. refused, nothing changed: K2's release (K5_VERSION=0.46.21, a real
#     K2 release on K2's feed), and a box whose service user has K2's ~/.k2;
#     then piped (bash <installer) from a folder with a provision-k2-server.sh
#     of its own, which must never run;
#  3. the real run: the system unit is active as User=k2 with K5's
#     description and the same hardening as K2's (KillMode=process,
#     RestartPreventExitStatus=77, OOMPolicy=continue, RuntimeDirectory);
#     /boot-status is ready at the release's version; the daemon and the k5
#     program carry K5's brand mark; the home is ~/.k5 and there is no ~/.k2;
#     the root helper is root:root 0755 with its sudoers line (0440,
#     visudo -c) and daemon.toml naming k2, k2-daemon.service and system
#     scope; /usr/local/bin/k5 is root's own copy of K5's command (0755, root's,
#     no link) and /usr/local/bin/k2 links to k5; `k2 --version` and `k5 --version` answer as
#     the daemon user (PATH without ~/.local/bin);
#  4. a second run converges (exit 0, still active, same files).
set -euo pipefail

CHECKOUT="${1:?usage: provision_k5_server_e2e.sh <checkout>}"
V="${K5_VERSION:?set K5_VERSION to a published K5 release (x.y.z or x.y.z-rc.N)}"
FRONT="$CHECKOUT/scripts/provision-k5-server.sh"
[ "$(id -u)" = 0 ] || { echo "FAIL: run as root on a throwaway box" >&2; exit 1; }
[ -f "$FRONT" ] || { echo "FAIL: no $FRONT" >&2; exit 1; }
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | tail -n 40 | sed 's/^/      | /' >&2; }
export K2_SKIP_APPS=1 K2_SKIP_SEW=1
unset K2_TUNNEL_TOKEN K2_SUBDOMAIN K2_CALLBACK_URL K2_VERSION

mark_of() {
	python3 -I -c '
import sys
d = open(sys.argv[1], "rb").read(); p = b"K5_BRAND_MARK="; ids = set(); i = 0
while (i := d.find(p, i)) >= 0:
    b = d[i:i + 32]; i += 1
    r = b[len(p):]; n = r.find(b"\0")
    if len(b) == 32 and n > 0 and not r[n:].strip(b"\0"):
        ids.add(r[:n].decode())
print(ids.pop() if len(ids) == 1 else "none")' "$1"
}
state() { # what a run may change, for "nothing changed"
	{ id k2 2>&1 || true; ls -la /etc/systemd/system/k2-daemon.service /usr/local/libexec/k2-root-helper \
		/etc/sudoers.d/k2-root-helper /usr/local/bin/k5 /usr/local/bin/k2 /home/k2 2>&1 || true; }
}

echo "== 1. the dry run =="
# The checks need curl, minisign and python3; a dry run installs nothing.
DEBIAN_FRONTEND=noninteractive apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl minisign python3 >/dev/null
before="$(state)"
OUT="$(K5_VERSION="$V" bash "$FRONT" --dry-run 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 0 ] && printf '%s' "$OUT" | grep -q "K5 $V for linux-.*: nothing was changed" && [ "$(state)" = "$before" ]; then
	ok "dry run: the plan, and nothing on the box changed"
else
	bad "dry run (exit $RC)"; show "$OUT"
fi

echo "== 2. refusals =="
OUT="$(K5_VERSION=0.46.21 bash "$FRONT" 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'a K2 release, not K5' && [ "$(state)" = "$before" ]; then
	ok "K2's release (0.46.21) is refused as a wrong feed, nothing changed"
else
	bad "K2 release (exit $RC)"; show "$OUT"
fi
id k2old >/dev/null 2>&1 || useradd --create-home --shell /bin/bash k2old
runuser -u k2old -- mkdir -p /home/k2old/.k2
OUT="$(K2_RUN_USER=k2old K5_VERSION="$V" bash "$FRONT" 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 1 ] && printf '%s' "$OUT" | grep -q 'daemon install --from-k2' && [ ! -e /etc/systemd/system/k2-daemon.service ]; then
	ok "a box with K2's ~/.k2 is refused (pointed at --from-k2), nothing changed"
else
	bad "K2 box (exit $RC)"; show "$OUT"
fi
userdel -r k2old >/dev/null 2>&1 || true

# Piped, as root, for real, from a folder where a provision-k2-server.sh
# lies: that one must never run. A release from before 0.47.7 has no K5
# provisioning at its tag, so the run stops there; from 0.47.7 on this is
# the real install, and step 3 is the second run.
D="$(mktemp -d)"; mkdir "$D/lib"; cp "$CHECKOUT/scripts/lib/provision-k5-mode.sh" "$D/lib/"
{ printf '#!/usr/bin/env bash\ntouch /var/tmp/k5-e2e-decoy-ran; exit 1\n'; cat "$CHECKOUT/scripts/provision-k2-server.sh"; } >"$D/provision-k2-server.sh"
rm -f /var/tmp/k5-e2e-decoy-ran
OUT="$(cd "$D" && K5_VERSION="$V" bash <"$FRONT" 2>&1)" && RC=0 || RC=$?
v="${V%%-*}"
if [ "$(printf '%s\n' "$v" 0.47.7 | sort -V | head -n1)" = 0.47.7 ]; then want=0; else want=1; fi
if [ "$RC" = "$want" ] && [ ! -e /var/tmp/k5-e2e-decoy-ran ] && ! printf '%s' "$OUT" | grep -qi 'unbound\|bash: line' \
	&& { [ "$want" = 0 ] || { printf '%s' "$OUT" | grep -q 'has no K5 provisioning' && [ "$(state)" = "$before" ]; }; }; then
	ok "piped: exit $want as it should for $V, the script in the current folder never ran"
else
	bad "piped (exit $RC, want $want; decoy: $(ls /var/tmp/k5-e2e-decoy-ran 2>&1))"; show "$OUT"
fi
rm -rf "$D"

echo "== 3. the real run =="
OUT="$(K5_VERSION="$V" bash "$FRONT" 2>&1)" && RC=0 || RC=$?
[ "$RC" = 0 ] && ok "provision-k5-server.sh K5_VERSION=$V: exit 0" || { bad "provision (exit $RC)"; show "$OUT"; }
printf '%s\n' "$OUT" >/var/log/k5-provision-e2e.log
U=/etc/systemd/system/k2-daemon.service
systemctl is-active --quiet k2-daemon && ok "k2-daemon.service is active" || { bad "unit not active"; show "$(systemctl status k2-daemon 2>&1)"; }
for line in "Description=K5 daemon (headless server)" "User=k2" "ExecStart=/home/k2/.local/bin/k2-daemon" "KillMode=process" \
	"RestartPreventExitStatus=77" "OOMPolicy=continue" "RuntimeDirectory=k2" "RuntimeDirectoryMode=0700" "WantedBy=multi-user.target"; do
	grep -qxF "$line" "$U" || bad "the unit lacks: $line"
done
grep -qxF "User=k2" "$U" && ok "a system unit with K2's provisioning hardening, K5's description"
{ [ -d /home/k2/.k5 ] && [ ! -L /home/k2/.k5 ]; } && { [ ! -e /home/k2/.k2 ] || [ "$(readlink /home/k2/.k2)" = /home/k2/.k5 ]; } \
	&& ok "the home is ~/.k5 (~/.k2 at most K5's own link to it)" || bad "home: $(ls -la /home/k2)"
PORT="$(cat /home/k2/.k5/daemon.port 2>/dev/null || true)"
BS="$(curl -fsS "http://127.0.0.1:${PORT:-0}/boot-status" 2>&1 || true)"
if printf '%s' "$BS" | python3 -I -c 'import json,sys; d=json.load(sys.stdin); sys.exit(0 if d.get("phase")=="ready" and d.get("version")==sys.argv[1] else 1)' "$V"; then
	ok "/boot-status: ready, version $V"
else
	bad "/boot-status"; show "$BS"
fi
[ "$(mark_of /home/k2/.local/bin/k2-daemon)" = k5 ] && [ "$(mark_of /home/k2/.local/bin/k5-cli)" = k5 ] \
	&& ok "the daemon and the k5 program carry K5's mark" || bad "marks: $(mark_of /home/k2/.local/bin/k2-daemon) $(mark_of /home/k2/.local/bin/k5-cli)"
[ "$(stat -c '%U:%G %a' /usr/local/libexec/k2-root-helper)" = "root:root 755" ] \
	&& [ "$(stat -c '%U:%G %a' /etc/sudoers.d/k2-root-helper)" = "root:root 440" ] && visudo -c >/dev/null 2>&1 \
	&& ok "the root helper: root:root 0755, sudoers 0440, visudo -c" || bad "root helper modes"
grep -q 'k2' /etc/k2-root-helper/daemon.toml && grep -q 'k2-daemon.service' /etc/k2-root-helper/daemon.toml && grep -q 'system' /etc/k2-root-helper/daemon.toml \
	&& ok "daemon.toml: k2, k2-daemon.service, system" || { bad "daemon.toml"; show "$(cat /etc/k2-root-helper/daemon.toml)"; }
if [ ! -L /usr/local/bin/k5 ] && [ "$(stat -c "%F %a %u:%g" /usr/local/bin/k5)" = "regular file 755 0:0" ] && [ "$(readlink /usr/local/bin/k2)" = /usr/local/bin/k5 ]; then
	ok "/usr/local/bin/k5 is root's own file (0755 root:root); /usr/local/bin/k2 -> k5"
else
	bad "the command"; show "$(ls -la /usr/local/bin/k5 /usr/local/bin/k2)"
fi
for c in k2 k5; do
	o="$(runuser -u k2 -- env -i HOME=/home/k2 PATH=/usr/local/bin:/usr/bin:/bin "$c" --version 2>&1 || true)"
	printf '%s' "$o" | grep -qF "$V" && ok "$c --version as the daemon user: $V" || { bad "$c --version"; show "$o"; }
done

echo "== 4. a second run converges =="
OUT="$(K5_VERSION="$V" bash "$FRONT" 2>&1)" && RC=0 || RC=$?
if [ "$RC" = 0 ] && systemctl is-active --quiet k2-daemon && [ "$(readlink /usr/local/bin/k2)" = /usr/local/bin/k5 ] \
	&& [ ! -L /usr/local/bin/k5 ] && [ "$(stat -c "%F %a %u:%g" /usr/local/bin/k5)" = "regular file 755 0:0" ]; then
	ok "a second run: exit 0, still active, the command still root's own"
else
	bad "second run (exit $RC)"; show "$OUT"
fi

echo
echo "provision_k5_server_e2e: $pass passed, $fail failed"
[ "$fail" = 0 ]
