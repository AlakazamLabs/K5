# shellcheck shell=bash
# Overlapped notarization for release.sh (0.46.13). k2-node's submission
# goes in beside the app's at Step 4 and is collected at Step 8.55, so its
# 3–5 min wait runs during the app's and the DMG's instead of after them.
#
#   k2_notary_submit_nowait FILE    submit without waiting; prints only the
#                                   submission id
#   k2_notary_wait_accepted ID LABEL
#                                   wait for it; 0 only when Apple says
#                                   Accepted (anything else prints Apple's
#                                   log and fails)
#   k2_notary_retry COMMAND…        run a notarytool command; again when it
#                                   fails for the line's or Apple's sake
#
# Every call goes through k2_notary_retry: a network that changes or drops
# for a few minutes doesn't end a release. Up to K2_NOTARY_TRIES (8) times,
# K2_NOTARY_RETRY_SECS (15) apart, then double, at most two minutes: about ten
# minutes in all. A refusal that a second try can't change (the credentials,
# an agreement, a file that isn't there, a request Apple calls wrong) ends it at once. A submission sent
# twice is two submissions at Apple; the one whose id came back counts.
#
# Needs notary_auth_args (release.sh: the App Store Connect API key, else
# the K2SO-notarize keychain profile). bash 3.2-safe. Tested with a stub
# xcrun by tests/packaging/release-mac-overlap.sh.

k2_notary_retry() {
    local try=1 tries="${K2_NOTARY_TRIES:-8}" wait_s="${K2_NOTARY_RETRY_SECS:-15}" o e rc
    o="$(mktemp "${TMPDIR:-/tmp}/k2-notary.XXXXXX")" && e="$(mktemp "${TMPDIR:-/tmp}/k2-notary.XXXXXX")" || return 1
    while :; do
        rc=0
        "$@" > "$o" 2> "$e" || rc=$?
        # Only the last try's answer goes to stdout: callers read its JSON.
        if [ "$rc" = 0 ] || [ "$try" -ge "$tries" ] \
            || grep -Eiq 'status code: 40[0-7]|invalid credentials|no keychain password item|agreement|(no such|not find|does not exist|no) file' "$o" "$e"; then
            cat "$o"; cat "$e" >&2
            rm -f "$o" "$e"
            return "$rc"
        fi
        echo "  Apple's notary service, try $try of $tries: $(cat "$o" "$e" | tail -c 300 | tr '\n' ' '); again in ${wait_s}s" >&2
        sleep "$wait_s"
        wait_s=$((wait_s * 2))
        [ "$wait_s" -le 120 ] || wait_s=120
        try=$((try + 1))
    done
}

k2_notary_submit_nowait() {
    local file="$1" out id a auth=()
    while IFS= read -r a; do auth+=("$a"); done < <(notary_auth_args)
    out="$(k2_notary_retry xcrun notarytool submit "$file" "${auth[@]}" --output-format json)" \
        || { echo "FATAL: notarytool submit $file failed: $out" >&2; return 1; }
    id="$(printf '%s\n' "$out" | grep -Eo '"id" *: *"[0-9a-fA-F-]{36}"' | grep -Eo '[0-9a-fA-F-]{36}' | head -1)"
    [ -n "$id" ] || { echo "FATAL: no submission id from notarytool submit $file: $out" >&2; return 1; }
    printf '%s\n' "$id"
}

k2_notary_wait_accepted() {
    local id="$1" label="$2" out a auth=()
    while IFS= read -r a; do auth+=("$a"); done < <(notary_auth_args)
    out="$(k2_notary_retry xcrun notarytool wait "$id" "${auth[@]}" --output-format json)" \
        || { echo "FATAL: notarytool wait $id ($label) failed: $out" >&2; return 1; }
    if ! grep -Eq '"status" *: *"Accepted"' <<<"$out"; then
        echo "FATAL: $label notarization $id did not end Accepted: $out" >&2
        xcrun notarytool log "$id" "${auth[@]}" >&2 || true
        return 1
    fi
    echo "  $label notarization $id: Accepted."
}
