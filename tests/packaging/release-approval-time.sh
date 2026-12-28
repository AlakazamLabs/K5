#!/usr/bin/env bash
# One approval, asked for at the start: a session that would end during the run
# is renewed when the run starts, a forgotten K2_SIGN_MIN_TTL_SECS is named,
# and an unanswered request is reminded of after 5 and 10 minutes. The signer,
# the phone and the clock's seconds are stand-ins; nothing is ever sent.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
for v in $(env | grep -E '^K2(SO|SIGN|SA)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT
n=0 bad=0
ok() { if eval "$1"; then echo "  ok: $2"; n=$((n + 1)); else echo "  FAIL: $2: $(cat "$tmp/out" "$tmp/asked" 2>/dev/null)" >&2; bad=1; fi; }
export K2SA_NOTIFY=0
BASE=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa

# open <seconds left> [NAME=value…]: Step 1.55 with a session that has them.
open() {
    local left="$1"; shift
    : > "$tmp/asked"; rc=0
    env LEFT="$left" ASKED="$tmp/asked" BASE="$BASE" "$@" bash -c 'set -euo pipefail
        source "$1/scripts/lib/sign-approve.sh"
        k2u_k2sign() { python3 -I -c "
import json, sys, time
iso = lambda t: time.strftime(\"%Y-%m-%dT%H:%M:%SZ\", time.gmtime(t))
left = int(sys.argv[1]); now = int(time.time())
print(json.dumps({\"approval\": \"on\", \"unused\": False, \"session\": {\"base_commit\": sys.argv[2], \"assets\": [\"a\", \"setup.exe\"], \"windows\": True,
    \"approved\": iso(now + left - 43200), \"expires\": iso(now + left), \"valid\": left > 0, \"count\": 3}}))" "$LEFT" "$BASE"; }
        _k2sa_request_approval() { echo "reapprove=$5 replace=$6 windows=$4" >> "$ASKED"; return "${ANSWER:-0}"; }
        k2sa_settings_check || exit 3
        k2sa_min_ttl_warn
        k2sa_open_session 1.0.0 "$BASE" --windows a setup.exe' _ "$ROOT" > "$tmp/out" 2>&1 || rc=$?
}
asked() { [ "$(cat "$tmp/asked")" = "$1" ]; }
echo "a run that starts with an approval:"
open 20000 K2_SIGN_NEED_SECS=18000
ok '[ "$rc" = 0 ] && asked "" && grep -q "using 1.0.0.s approved signing session" "$tmp/out"' "enough left: used, nobody is asked"
open 17000 K2_SIGN_NEED_SECS=18000
ok '[ "$rc" = 0 ] && asked "reapprove=1 replace= windows=1" && grep -q "before this run is likely to be done (it may need 300m00s): asking to RE-APPROVE now" "$tmp/out"' "too little left: asked at once, for Windows too, before anything is built"
open 17000 K2_SIGN_NEED_SECS=18000 ANSWER=1
ok '[ "$rc" != 0 ] && asked "reapprove=1 replace= windows=1"' "no answer to that: the run stops at its start"
open 17000 K2_SIGN_NEED_SECS=0
ok '[ "$rc" = 0 ] && asked ""' "K2_SIGN_NEED_SECS=0: goes on with what is left"
open 17000
ok '[ "$rc" = 0 ] && asked ""' "not set (a script run by hand): as before"
open -5 K2_SIGN_NEED_SECS=0
ok 'asked "reapprove=1 replace= windows=1" && grep -q "signing session expired" "$tmp/out"' "an expired one is asked for as before"

echo "K2_SIGN_MIN_TTL_SECS:"
open 40000 K2_SIGN_MIN_TTL_SECS=21600
ok '[ "$rc" = 0 ] && grep -q "WARNING: K2_SIGN_MIN_TTL_SECS=21600: Step 8 will ask for a second approval when less than 360m00s is left" "$tmp/out"' "6 hours: named at the start, and what it does"
open 40000 K2_SIGN_MIN_TTL_SECS=3600
ok '! grep -q WARNING "$tmp/out"' "an hour: nothing to say"
open 40000
ok '! grep -q WARNING "$tmp/out"' "not set: nothing to say"
for c in K2_SIGN_NEED_SECS=soon K2_SIGN_NEED_SECS=-5 K2_SIGN_MIN_TTL_SECS=6h; do
    open 40000 "$c"
    ok '[ "$rc" = 3 ] && asked "" && grep -q "${c%%=*} must be a whole number of seconds (got .${c#*=}.)" "$tmp/out"' "$c: refused at the start, not hours later"
done
open 40000 K2_SIGN_REMIND_CMD="k2 msg somebody"
ok '[ "$rc" = 3 ] && grep -q "must name one program, without arguments" "$tmp/out"' "a reminder with arguments: refused at the start"
open 500 K2_SIGN_NEED_SECS=0900
ok 'asked "reapprove=1 replace= windows=1" && grep -q "it may need 15m00s" "$tmp/out"' "a number with a zero in front is that number"

echo "the notification:"
# k2sa_notify as it is, with a stand-in for osascript that shows what it was given.
sed "s#/usr/bin/osascript#$tmp/osascript#" "$ROOT/scripts/lib/sign-approve.sh" > "$tmp/lib.sh"
printf '#!/usr/bin/env bash\nprintf "<%%s>\\n" "$@" > "%s"\n' "$tmp/osa" > "$tmp/osascript"; chmod +x "$tmp/osascript"
SAY='for alex" & (do shell script "touch /tmp/x") & "\ -e quit'
env -u K2SA_NOTIFY -u K2SIGN_TEST_ROOT SAY="$SAY" bash -c '. "$1"; k2sa_notify "$SAY"' _ "$tmp/lib.sh" > "$tmp/out" 2>&1
ok '[ "$(tail -1 "$tmp/osa")" = "<$SAY>" ] && [ "$(grep -c "do shell script" "$tmp/osa")" = 1 ]' "a sentence with quotes and AppleScript in it is one argument, whole"
ok '[ "$(sed "\$d" "$tmp/osa" | tr "\n" " ")" = "<-e> <on run argv> <-e> <display notification (item 1 of argv) with title \"K2 release\"> <-e> <end run> <--> " ]' "and the program is the same whatever it says"

echo "a request nobody answers:"
cat > "$tmp/phone" <<'EOF'
#!/usr/bin/env bash
[ "$2" = request ] || exit 0
echo "Asked: req1. Waiting." >&2
exec sleep 3600.77
EOF
cat > "$tmp/remind" <<'EOF'
#!/usr/bin/env bash
[ $# = 1 ] && echo "$1" >> "$REMINDED"
EOF
chmod +x "$tmp/phone" "$tmp/remind"
: > "$tmp/asked"; export REMINDED="$tmp/reminded"; : > "$REMINDED"; rc=0
env K2SA_PHONE_CMD="$tmp/phone" K2_SIGN_REMIND_CMD="$tmp/remind" BASE="$BASE" bash -c 'set -euo pipefail
    source "$1/scripts/lib/sign-approve.sh"
    sleep() { :; }   # a second of the wait takes none
    k2u_k2sign() { printf "K2-SIGNED-APPROVAL-1\0{\"nonce\": \"n1\", \"approver\": \"alex\"}"; }
    k2sa_open_signed 1.0.0 "$BASE" false 1 1 "" "" a setup.exe' _ "$ROOT" > "$tmp/out" 2>&1 || rc=$?
for i in 1 2 3 4 5 6 7 8 9 10; do [ "$(wc -l < "$REMINDED")" -lt 2 ] || break; sleep 0.3; done
ok '[ "$rc" != 0 ] && grep -q "timed out after 15 min" "$tmp/out"' "it still ends after 15 minutes"
ok '[ "$(grep -c "Still waiting for a release approval" "$tmp/out")" = 2 ] && grep -q "approval (5 min)" "$tmp/out" && grep -q "approval (10 min)" "$tmp/out"' "two reminders, at 5 and at 10 minutes"
ok '[ "$(sort "$REMINDED" | cut -c1-49 | tr "\n" "|")" = "Still waiting for a release approval (10 min): RE|Still waiting for a release approval (5 min): RE-|" ] && grep -q "on your phone (the K2 app, Face ID), as alex" "$REMINDED"' "K2_SIGN_REMIND_CMD gets the sentence, as one argument"
ok '! pgrep -fx "sleep 3600.77" > /dev/null' "the request to the phone is stopped"
: > "$REMINDED"
env K2SA_PHONE_CMD="$tmp/phone" K2_SIGN_REMIND_CMD="$tmp/remind" K2_SIGN_APPROVE_TIMEOUT_MIN=5 BASE="$BASE" bash -c 'set -euo pipefail
    source "$1/scripts/lib/sign-approve.sh"
    sleep() { :; }
    k2u_k2sign() { printf "K2-SIGNED-APPROVAL-1\0{\"nonce\": \"n1\", \"approver\": \"alex\"}"; }
    k2sa_open_signed 1.0.0 "$BASE" false 1 "" "" "" a' _ "$ROOT" > "$tmp/out" 2>&1 || true
ok 'grep -q "timed out after 5 min" "$tmp/out" && ! grep -q "Still waiting" "$tmp/out"' "no reminder in the second it ends"

echo "release.sh:"
if python3 -I - "$ROOT/scripts/release.sh" <<'PY'
import re, sys
s = open(sys.argv[1]).read()
o = s.index('k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
need = s.index('if [ -z "${K2_SIGN_NEED_SECS:-}" ]; then')
assert s.index('K2_SIGN_ASSETS+=(--windows setup.exe "$K2RN_SETUP_EXE")') < need < s.index("    k2sa_settings_check || exit 1\n") < s.index("    k2sa_min_ttl_warn\n") < o, "the order at Step 1.55"
# One question at the start; the only other place that may ask is Step 8, below its limit.
assert s.count("k2sa_open_session ") == 1 and s.count('k2sa_ensure_session_ttl "$VERSION"') == 1
# Whatever is signed under U1 or U2 before the tag is named in the approval.
names = s[s.index("    K2_SIGN_ASSETS=("):need]
for a in ("$K2RN_APP_TARBALL", "k2-daemon-macos-aarch64", "k2-daemon-linux-x86_64", "k5-cli-linux-aarch64", "$K2RN_APP_TARBALL_X64", "k2-daemon-macos-x86_64",
          "web-bundle-manifest-k5.json", "k2-successor.json", "$K5_DMG_ASSET", "$K2RN_DMG_X64", "setup.exe", "$K2RN_SETUP_EXE"):
    assert a in names, a
PY
then echo "  ok: asked once, at Step 1.55, for every file, Windows' with it"; n=$((n + 1)); else bad=1; fi
# The rehearsal tests (Mac only) put stand-ins in sign-approve.sh's and
# compute-release.sh's place: each function release.sh calls there must be in them,
# or the whole rehearsal ends with "command not found" where nobody looks.
if python3 -I - "$ROOT" <<'PY'
import re, sys
root = sys.argv[1] + "/"
rel = "\n".join(l for l in open(root + "scripts/release.sh").read().split("\n") if not l.lstrip().startswith("#"))
fx = open(root + "tests/packaging/fixtures/release-dry-fixture.sh").read()
for lib in ("sign-approve.sh", "compute-release.sh"):
    real = set(re.findall(r"^(\w+)\(\) \{", open(root + "scripts/lib/" + lib).read(), re.M))
    stand = fx[fx.index("cat > scripts/lib/%s <<'EOF'\n" % lib):]
    stand = set(re.findall(r"^(\w+)\(\)", stand[:stand.index("\nEOF\n")], re.M))
    called = {f for f in real if re.search(r"(?<![\w-])%s(?![\w-])" % f, rel)}
    # A rehearsal never gets to these (its stand-in signer takes every build).
    missing = sorted(called - stand - {"k2cr_pins_report"})
    assert not missing, "%s's stand-in lacks %s" % (lib, ", ".join(missing))
PY
then echo "  ok: the rehearsal's stand-ins know every function release.sh calls"; n=$((n + 1)); else bad=1; fi
echo "release-approval-time: $n ok"
exit "$bad"
