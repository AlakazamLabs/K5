#!/usr/bin/env bash
# Runs tests/linux/provision_k5_server_e2e.sh in a throwaway Ubuntu 24.04
# Lima VM, then deletes the VM. The VM has no mounts, so it sees nothing of
# this computer. No cargo: it installs a published K5 release.
#
#   K5_VERSION=0.47.5-rc.6 bash tests/linux/run_provision_k5_e2e_lima.sh
#
# Keep the VM for a look afterwards with KEEP_VM=1 (then: limactl delete -f <name>).
# On K2 Compute it needs a rootless systemd container, so a job with --userns
# on a node that grants it; see the test's header.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
V="${K5_VERSION:?set K5_VERSION to a published K5 release}"
NAME="k5-provision-it-$(date +%H%M%S)"
STAGE="$(mktemp -d)"
cleanup() {
	rm -rf "$STAGE"
	[ "${KEEP_VM:-}" = 1 ] || limactl delete -f "$NAME" >/dev/null 2>&1 || true
}
trap cleanup EXIT
mkdir -p "$STAGE/it/scripts/lib" "$STAGE/it/tests/linux"
cp "$ROOT/scripts/provision-k5-server.sh" "$ROOT/scripts/provision-k2-server.sh" "$STAGE/it/scripts/"
cp "$ROOT/scripts/lib/provision-k5-mode.sh" "$STAGE/it/scripts/lib/"
cp "$ROOT/tests/linux/provision_k5_server_e2e.sh" "$STAGE/it/tests/linux/"
# K5's copy of the root helper's installer from this tree: the published
# 0.47.5 test releases' copy stops on their -rc.N version (fixed here).
K2_BRAND_DIR="$ROOT/brand/k5" bash "$ROOT/scripts/brand/root-helper-copy.sh" "$STAGE/it/install-root-helper.sh"
COPYFILE_DISABLE=1 tar --no-xattrs -C "$STAGE" -czf "$STAGE/it.tgz" it

limactl create --name="$NAME" --tty=false --mount-none --cpus=2 --memory=4 --disk=15 template:ubuntu-24.04 >/dev/null
limactl start "$NAME" >/dev/null
limactl copy "$STAGE/it.tgz" "$NAME:/tmp/it.tgz"
limactl shell "$NAME" sudo bash -c 'rm -rf /root/it && tar -xzf /tmp/it.tgz -C /root && chown -R root:root /root/it'
limactl shell "$NAME" sudo env K5_VERSION="$V" K5_ROOT_HELPER_INSTALLER_FILE=/root/it/install-root-helper.sh bash /root/it/tests/linux/provision_k5_server_e2e.sh /root/it
