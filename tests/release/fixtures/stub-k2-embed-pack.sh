#!/usr/bin/env bash
# The packaging tests' stand-in for the host k2-embed-pack (their stub
# cargo writes a k2-embed-pack that runs this). pack writes what the real
# packer writes for the helpers given, through helper_daemon.py pack: the
# __K2EMBED payload (K2_EMBED_V1 for exactly --ptyd and --export, else
# K2_EMBED_V2, --helper NAME=PATH as the real flag), in a Mach-O section for
# a Mach-O base, or after a shell base's own lines. verify checks each
# helper's sha256 is in the daemon; check-header says ok. Knobs:
#   STUB_PACK_FAIL_RC, STUB_PACK_FAIL_MSG      pack refuses with them
#   STUB_NO_EMBED, STUB_NO_EXPORT_EMBED,
#   STUB_NO_PANE_EMBED                         pack leaves out k2-ptyd,
#                                              k2-export, k5-agent (and
#                                              verify does not look for it)
#   STUB_HEADER_PAD_FAIL, STUB_HEADER_PAD_BAD_MAGIC   check-header refuses
set -euo pipefail
FIX="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
sub="${1:-}"; shift || true
daemon="" out="" req_cs=0 named=()
while [ $# -gt 0 ]; do
    case "$1" in
        --daemon) daemon="$2"; shift 2 ;;
        --ptyd) named+=("k2-ptyd=$2"); shift 2 ;;
        --export) named+=("k2-export=$2"); shift 2 ;;
        --helper) named+=("$2"); shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --require-codesign) req_cs=1; shift ;;
        *) echo "stub k2-embed-pack: unexpected argument $1" >&2; exit 2 ;;
    esac
done
dropped() {
    case "$1" in
        k2-ptyd) [ "${STUB_NO_EMBED:-0}" = 1 ] ;;
        k2-export) [ "${STUB_NO_EXPORT_EMBED:-0}" = 1 ] ;;
        k5-agent) [ "${STUB_NO_PANE_EMBED:-0}" = 1 ] ;;
        *) return 1 ;;
    esac
}
case "$sub" in
    pack)
        [ -f "$daemon" ] && [ -n "$out" ] || exit 1
        if [ -n "${STUB_PACK_FAIL_RC:-}" ]; then
            echo "${STUB_PACK_FAIL_MSG:-k2-embed-pack: error: stub pack refusal}" >&2
            exit "$STUB_PACK_FAIL_RC"
        fi
        keep=()
        for h in ${named[@]+"${named[@]}"}; do
            [ -f "${h#*=}" ] || { echo "stub k2-embed-pack: no file for $h" >&2; exit 1; }
            dropped "${h%%=*}" || keep+=("$h")
        done
        python3 -I "$FIX/helper_daemon.py" pack "$daemon" "$out" ${keep[@]+"${keep[@]}"}
        chmod +x "$out"
        echo "k2-embed-pack: packed $daemon -> $out (helpers=$(printf "%s\n" ${keep[@]+"${keep[@]}"} | cut -d= -f1 | sort | paste -sd, -))"
        ;;
    check-header)
        [ -f "$daemon" ] || exit 1
        if [ "${STUB_HEADER_PAD_FAIL:-0}" = 1 ]; then
            echo "k2-embed-pack: error: check-header $daemon failed: not enough Mach-O header padding before first section: need 840 bytes, have 768 bytes (link k2-daemon with -Wl,-headerpad,400)" >&2
            exit 65
        fi
        if [ "${STUB_HEADER_PAD_BAD_MAGIC:-0}" = 1 ]; then
            echo "k2-embed-pack: error: check-header $daemon failed: expected 64-bit little-endian Mach-O (0xfeedfacf), got 0xdeadbeef" >&2
            exit 1
        fi
        echo "k2-embed-pack: header-pad ok $daemon (available=4096B needed=840B slack=3256B)"
        ;;
    verify)
        [ -f "$daemon" ] && [ "$req_cs" = 1 ] || exit 1
        for h in ${named[@]+"${named[@]}"}; do
            dropped "${h%%=*}" && continue
            sha="$(python3 -I -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "${h#*=}")"
            grep -a -q "$sha" "$daemon" || { echo "k2-embed-pack: error: verify $daemon failed: no ${h%%=*} with sha256 $sha" >&2; exit 1; }
        done
        echo "k2-embed-pack: verified $daemon"
        ;;
    *) exit 2 ;;
esac
