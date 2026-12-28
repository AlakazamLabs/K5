#!/usr/bin/env bash
# k2u_sign asks the signer once more when it says a file "is not notarized"
# (macOS's own look can fail once), and never for another refusal. The signer
# is a stub; no key, no macOS tool.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
for v in $(env | grep -E '^K2(SO|SIGN|U)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
n=0 bad=0
ok() { if eval "$1"; then echo "  ok: $2"; n=$((n + 1)); else echo "  FAIL: $2: $(cat "$tmp/out")" >&2; bad=1; fi; }
# run <answer 1> [<answer 2>]: k2u_sign with a signer that gives them in turn
# ("sig": a file that is no signature, so a run that gets one stops later).
run() {
    printf '%s\n' "$@" > "$tmp/answers"; : > "$tmp/calls"; rm -f "$tmp/sig"
    printf 'the bytes' > "$tmp/K5.dmg"
    (
        # shellcheck source=scripts/lib/sign-updater.sh
        source "$ROOT/scripts/lib/sign-updater.sh"
        k2u_backend() { echo k2sign; }
        k2u_pubkey() { echo pub; }
        k2u_key_id() { echo ID; }
        k2u_k2sign() {
            echo "$* <$(cat)>" >> "$tmp/calls"
            local a; a="$(sed -n "$(wc -l < "$tmp/calls" | tr -d ' ')p" "$tmp/answers")"
            [ "$a" = sig ] || { echo "k2sign: refused: $a" >&2; return 1; }
            printf 'untrusted comment: x\nAAAA\ntrusted comment: none\nBBBB\n'
        }
        K2U_SIGN_AGAIN_SECS=0 k2u_sign u2 "$tmp/K5.dmg" K5.dmg 1.0.0 "$tmp/sig" raw
    ) > "$tmp/out" 2>&1 && rc=0 || rc=$?
}
calls() { wc -l < "$tmp/calls" | tr -d ' '; }
run "K5.app is not notarized" sig
ok '[ "$(calls)" = 2 ] && grep -q "trusted comment .none. is not the expected form" "$tmp/out"' "not notarized once: asked again, and the second answer is the one that is checked"
ok '[ "$(sort -u "$tmp/calls")" = "sign u2 K5.dmg 1.0.0 raw <the bytes>" ]' "both times the same request and the same bytes"
ok 'grep -q "K5.dmg: the signer says: k2sign: refused: K5.app is not notarized" "$tmp/out"' "the first refusal is in the log"
run "K5.dmg is not notarized and stapled" "K5.dmg is not notarized and stapled" sig
ok '[ "$(calls)" = 2 ] && [ "$rc" = 1 ] && [ ! -e "$tmp/sig" ] && grep -q "the signer refused or failed: k2sign: refused: K5.dmg is not notarized" "$tmp/out"' "twice: refused, no third time"
run "the approval has expired" sig
ok '[ "$(calls)" = 1 ] && [ "$rc" = 1 ] && [ ! -e "$tmp/sig" ]' "another refusal: once"
echo "signer-second-look: $n ok"
exit "$bad"
