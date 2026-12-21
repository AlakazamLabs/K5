#!/usr/bin/env bash
# The verbs that don't show the agent's badge yet, each with its reason.
# The list only shrinks.
#
# In an agent's session an everyday verb sends the session's passport, so
# what it does is recorded as that agent's (_cli_verb_shows_badge; also
# _cli_verb_sends_session_passport and _cli_tickets_sends_passport). A form
# that sends no request has no credential (_cli_verb_sends_nothing). Every
# other Open verb gets the owner token from disk from the router
# (COMPAT-58). This test walks every router form that is no alias and no
# help page (crates/k5-cli/tests/data/router_forms.tsv) through those
# functions, taken from cli/k2, and fails when:
#   1. a form gets the owner token and is not listed: a new verb. Show the
#      badge for it (its route takes a passport and answers the same), or
#      list it under its reason;
#   2. a listed form no longer gets the owner token, or is gone: take it off.
#
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary
# (the k5 program never sends the owner token beside a passport).
# Run with: bash tests/cli/passport_only_record_ratchet.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_BASH_SOURCE"
FORMS_FILE="$SCRIPT_DIR/../../crates/k5-cli/tests/data/router_forms.tsv"
[ -f "$FORMS_FILE" ] || { echo "FAIL: $FORMS_FILE is missing" >&2; exit 1; }
PY="$(command -v python3)" || { echo "FAIL: python3 is required" >&2; exit 1; }

policy="$(awk '/^# BEGIN_CLI_TOOL_POLICY/,/^# END_CLI_TOOL_POLICY/' "$K2")"
help_fn="$(awk '/^_wants_help\(\) \{/,/^}/' "$K2")"
[ -n "$policy" ] || { echo "FAIL: no BEGIN_CLI_TOOL_POLICY block in $K2" >&2; exit 1; }
[ -n "$help_fn" ] || { echo "FAIL: no _wants_help in $K2" >&2; exit 1; }
eval "$help_fn"
eval "$policy"
for fn in _cli_tool_id_for_args _cli_tool_default_mode _cli_verb_sends_session_passport \
    _cli_tickets_sends_passport _cli_verb_shows_badge _cli_verb_sends_nothing _cli_apply_auth_for_verb; do
    declare -F "$fn" >/dev/null || { echo "FAIL: $fn is gone from the tool policy" >&2; exit 1; }
done

WORK="$(mktemp -d -t k2-badge-ratchet-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

"$PY" -I - "$FORMS_FILE" >"$WORK/forms" <<'PY'
import sys
rows = [l.rstrip("\n").split("\t") for l in open(sys.argv[1]) if not l.startswith("#")]
assert rows[0][:3] == ["form", "argv", "alias_of"], rows[0]
for r in rows[1:]:
    if r[2] == "-":
        f = r[0] if r[1] == "-" else r[1]
        if not any(w == "help" or w.startswith("help-") for w in f.split()):
            print(f)
PY
total="$(wc -l <"$WORK/forms" | tr -d ' ')"
[ "$total" -gt 1000 ] || { echo "FAIL: only $total forms read from $FORMS_FILE" >&2; exit 1; }

# A form that sends nothing holds nothing: the router's own step takes the
# owner token and the passport away, in an agent's session and outside one.
for sock in "" "$WORK/hook.sock"; do
    held="$(unset K5_HOOK_SOCK K2SO_HOOK_SOCK; K2_HOOK_SOCK="$sock"
        TOKEN=owner-a DISK_OWNER_TOKEN=owner-b SCOPED_TOKEN=passport-c
        _cli_apply_auth_for_verb --third-party-notices
        printf '%s' "$TOKEN$DISK_OWNER_TOKEN$SCOPED_TOKEN")"
    [ -z "$held" ] || { echo "FAIL: --third-party-notices runs with a credential (session socket: '${sock:-none}')" >&2; exit 1; }
done

while IFS= read -r f; do
    # shellcheck disable=SC2086
    set -- $f
    _cli_verb_sends_nothing "$@" && continue
    id="$(_cli_tool_id_for_args "$@")"
    [ "$(_cli_tool_default_mode "$id")" = open ] || continue
    _cli_verb_sends_session_passport "$1" "${2:-}" && continue
    _cli_tickets_sends_passport "$@" && continue
    _cli_verb_shows_badge "$@" && continue
    printf '%s\n' "$f"
done <"$WORK/forms" | LC_ALL=C sort -u >"$WORK/now"

# A line starting with # is a reason; the forms under it, up to the next.
cat >"$WORK/list" <<'LIST'
# A person's step: K2 takes no passport for it (the owner, or an admin). The agent's way is its permission card.
agent hire-root set
agent remove
api on
approve keys
approve keys enrol
approve keys list
approve keys remove
commit
fed confirm
fed enable
fed pair-request
fed pair-start
git-tools install
hooks install
hooks uninstall
notifications
notifications email
notifications email address
notifications email address show
notifications email agent
notifications email agent list
notifications email log
notifications email relay
notifications email relay list
notifications email sender
notifications email sender list
notifications email status
notifications email suppressions
notifications email suppressions list
notifications email system-sender
notifications email system-sender show
notify email mute
preset add
preset remove
preset set
push device
push device e2e
push device remove
push e2e off
trust-folders
tunnel
tunnel boot-status
tunnel boot-status ghost
tunnel disable
tunnel enable
tunnel forget
tunnel release
tunnel start
tunnel status
tunnel stop
tunnel switch
workspace api-guest-policy set
workspace api-key
workspace api-skip-permissions set
workspace cleanup
workspace hold-messages
workspace host-session-cell-cap set
workspace remove
zen widget history
# Its answer is shorter for an agent (its own and its connected workspaces, its own Gardens): with the badge, rows an agent sees today would be gone.
agent hire-root
agent list
tunnel subdomains
zen widget list
# What it does depends on who asks: a session an agent starts begins by other rules (its role file's changes wait for a person).
agent restart
# Refused with the badge, it would put a card in front of a person, or a refusal in the audit log for a call that then works: a Garden or widget the agent isn't on the list of, a new look or Garden.
zen garden new
zen sync g1 preview
zen theme new
zen widget errors
# Already the agent's: the verb sends the passport itself, whatever the router hands it, or refuses an agent before anything is sent.
agent access
agent access set
agent hire
agent isolation
agent isolation kernel
agent isolation layout
agent retire
agent status
agent template add
agent template remove
agent template save
agent template upgrade
agent unretire
agent whois
approve agents
approve cancel
approve request
approve status
approve verify
clone approve
clone deny
clone from
clone here
clone preview
clone proposals
clone propose
clone to
clone withdraw
desktop
desktop allow
desktop allow on
desktop allow status
desktop ask
desktop audit
desktop disable
desktop displays
desktop enable
desktop grant
desktop grants
desktop kick
desktop list
desktop open
desktop policy
desktop revoke
desktop setup
desktop start
desktop status
desktop stop
desktop viewers
fed outbox
fed outbox dead
fed outbox drop
fed peers
fed pubkey
fed send
feedback template
hooks emit
notifications email address remove
notifications email address set
notifications email agent off
notifications email agent on
notifications email relay add
notifications email relay rm
notifications email relay test
notifications email sender add
notifications email sender check
notifications email sender resume
notifications email settings
notifications email system-sender clear
notifications email system-sender set
notifications email system-sender test
notify email
notify email off
permission
permission agent
permission approve
permission approvers
permission beta
permission beta on
permission beta status
permission cancel
permission general
permission general on
permission general status
permission general verify
permission list
permission pending
permission request
permission status
permission update
postal admins-may-accept off
postal admins-may-accept on
postal adopt
postal status
read
review
root-helper
root-helper install-command
root-helper rollback
root-helper status
root-helper update
send-feedback
send-feedback cancel
send-feedback list
send-feedback replies
send-feedback reply
send-feedback retry
send-feedback settings
send-feedback show
setup
setup agent-reports
setup hide
setup skip
study
workspace trust forget
workspace trust request
workspace trust reset
workspace trust status
zen agents-order
zen data admin
zen data delete
zen data export
zen data grant
zen data import
zen data list
zen data move
zen data restore
zen data revoke
zen data show
zen data unadmin
zen garden access
zen garden access g1 add
zen garden access g1 ask
zen garden delete
zen garden lock
zen garden put
zen garden rename
zen garden reorder
zen garden template
zen links forget
zen news seen
zen reset
zen theme next
zen theme set
zen sync g1 keep-previous
zen sync g1 on
zen sync g1 undo
zen widget apply
zen widget delete
zen widget grant
zen widget new
zen widget preview
zen widget put
zen widget sign
# Asks K2 nothing as typed here: a family's usage, a retired word, or work on this computer alone.
--schema
agent
agent create
agent delete
agent template
agentic
agents create
agents delete
agents generate-md
agents launch
agents list
agents lock
agents profile
agents reap
agents remove
agents running
agents status
agents triage
agents unlock
agents work
app-update
approve
checkin
cli
clone
commit-merge
companion
compliance
context
delegate
explain
fed
feed
feedback
hooks
mode
notify
onboarding
organization
postal
preset
push
roster
server-login
signal
state
status
sudo
update
version
whatsnew
who
wiki
work create
work done
work inbox
work move
work send
workspace
workspace api-guest-policy
workspace api-skip-permissions
workspace host-session-cell-cap
workspace preview
workspace trust
zen
zen data
zen garden
zen grant
zen guide
zen guide example
zen pages
zen theme
zen widget
LIST
grep -v '^#' "$WORK/list" | LC_ALL=C sort >"$WORK/listed"
[ -z "$(uniq -d "$WORK/listed")" ] || { echo "FAIL: listed twice: $(uniq -d "$WORK/listed")" >&2; exit 1; }
case "$(head -n 1 "$WORK/list")" in "# "*) ;; *) echo "FAIL: the list's first line is not a reason" >&2; exit 1 ;; esac

new="$(LC_ALL=C comm -23 "$WORK/now" "$WORK/listed")"
gone="$(LC_ALL=C comm -13 "$WORK/now" "$WORK/listed")"
fail=0
if [ -n "$new" ]; then
    echo "FAIL: these forms get the owner token in an agent's session and are not listed:" >&2
    printf '%s\n' "$new" | sed 's/^/  /' >&2
    echo "Show the badge for them (_cli_verb_shows_badge), or list them under their reason." >&2
    fail=1
fi
if [ -n "$gone" ]; then
    echo "FAIL: these listed forms no longer get the owner token (or are gone): take them off the list:" >&2
    printf '%s\n' "$gone" | sed 's/^/  /' >&2
    fail=1
fi
[ "$fail" = 0 ] || exit 1
asks="$(awk '/^# /{on = ($0 !~ /^# (Already|Asks)/)} !/^#/ && on' "$WORK/list" | wc -l | tr -d ' ')"
echo "  PASS: $asks of $total forms ask K2 as the owner in an agent's session, all listed with a reason; none new"
