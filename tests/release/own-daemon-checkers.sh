#!/usr/bin/env bash
# own-daemon-checkers.sh — this tree's own daemon passes every embedded-
# helper checker, whatever FIRST_RECORDED_VERSION says (the release dry run,
# scripts/lib/release-dry.sh; tests/release/embedded-helpers.sh runs it on a
# fixture). Each checker is told to require the records, as for a daemon at
# or above the constant, so a tree whose release isn't the one the constant
# names is caught here, before signing.
#
#   own-daemon-checkers.sh linux <k2-daemon-linux-ARCH> <x86_64|aarch64> <version>
#   own-daemon-checkers.sh macos <k2-daemon-macos-aarch64> <version>
#
# Linux: k2-signer's k2daemon (its k2daemon_check example: K2_SIGNER_CHECK
# names a built one, else cargo runs it), check-daemon-asset.py (the file
# k2sign runs for every Linux daemon), compute_release.py's helper checks
# and linux-ptyd-embed.sh's helper set. macOS (one scheme: the __K2EMBED
# payload k2-embed-pack packs; a K5_HELPER_REC record, or no payload, is
# refused): k2sign.py's helper finder (by payload entry and name mark;
# codesign is the signer's, at signing), then check-daemon-asset.py
# --macos-payload (its K2_EMBED_V2 set, pinned). Exit 0 only when every
# one passed; no check is skipped.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
platform="${1:-}"
case "$platform" in
    linux) [ $# = 4 ] || { echo "usage: $0 linux <daemon> <arch> <version>" >&2; exit 2; }; daemon="$2" arch="$3" version="$4" ;;
    macos) [ $# = 3 ] || { echo "usage: $0 macos <daemon> <version>" >&2; exit 2; }; daemon="$2" arch=aarch64 version="$3" ;;
    *) echo "usage: $0 linux|macos ..." >&2; exit 2 ;;
esac
[ -s "$daemon" ] || { echo "FAIL: no daemon at $daemon" >&2; exit 1; }
n=0
ok() { echo "  ✓ $1"; n=$((n + 1)); }
die() { echo "FAIL: $1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /' >&2; exit 1; }

if [ "$platform" = linux ]; then
    if [ -n "${K2_SIGNER_CHECK:-}" ]; then
        out="$("$K2_SIGNER_CHECK" --require-records "$daemon" "$arch" "$version" 2>&1)" || die "k2-signer refuses $daemon" "$out"
    else
        out="$(cd "$REPO" && cargo run --locked -q -p k2-signer --example k2daemon_check -- --require-records "$daemon" "$arch" "$version" 2>&1)" \
            || die "k2-signer refuses $daemon" "$out"
    fi
    [ "$out" = ok ] || die "k2-signer: $out"
    ok "k2-signer (k2daemon) passes it, records required"
    out="$(python3 -I "$REPO/scripts/lib/check-daemon-asset.py" --require-records "$daemon" "$arch" "$version" 2>&1)" \
        || die "check-daemon-asset.py refuses $daemon" "$out"
    ok "check-daemon-asset.py (and so k2sign's Linux check) passes it, records required: ${out#*: }"
    out="$(python3 -I - "$REPO/scripts/ci/compute_release.py" "$daemon" "$arch" <<'PY' 2>&1
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("compute_release", sys.argv[1])
cr = importlib.util.module_from_spec(spec); spec.loader.exec_module(cr)
b = open(sys.argv[2], "rb").read()
p = cr.helper_problems(b, cr.elf_programs(b, cr.ELF_MACHINE[sys.argv[3]]), cr.HELPERS_LINUX, "linux") + cr.linux_payload_problems(b)
print("\n".join(p) or "ok")
sys.exit(1 if p else 0)
PY
)" || die "compute_release.py refuses $daemon" "$out"
    ok "compute_release.py's helper and payload checks pass it"
    out="$(bash -c 'source "$1/scripts/linux-ptyd-embed.sh"; assert_daemon_helper_set "$2" linux' _ "$REPO" "$daemon" 2>&1)" \
        || die "linux-ptyd-embed.sh refuses $daemon" "$out"
    ok "linux-ptyd-embed.sh's helper set passes it"
else
    out="$(python3 -I - "$REPO/scripts/k2sign/k2sign.py" "$daemon" "$version" <<'PY' 2>&1
import importlib.util, sys
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
k = importlib.util.module_from_spec(spec); spec.loader.exec_module(k)
b = open(sys.argv[2], "rb").read()
try:
    found = k.mac_daemon_helpers(b, sys.argv[3], "SET-AT-LANDING", ())
except k.Refused as e:
    print(e); sys.exit(1)
print(", ".join("k2-%s as %s" % (n, i) for n, i, _ in found))
PY
)" || die "k2sign.py refuses $daemon" "$out"
    ok "k2sign.py finds its helpers by payload entry and name mark, the pane and marks required: $out"
    out="$(python3 -I "$REPO/scripts/lib/check-daemon-asset.py" --macos-payload --require-records "$daemon" "$version" 2>&1)" \
        || die "check-daemon-asset.py refuses the __K2EMBED payload of $daemon" "$out"
    ok "check-daemon-asset.py passes its __K2EMBED payload, the set pinned: ${out#*: }"
fi
echo "own-daemon-checkers: $platform $daemon v$version: $n checkers passed"
