# BEGIN_CLI_ADMIN_AGENT
# ── `k2 admin-agent` — the K5 Admin Agent's switches (people) ────────
# An agent the owner lets manage other agents' permissions, never another
# admin agent and never itself. The daemon owns every rule; these are the
# people's verbs (/cli/admin-agent/{beta,switch,questions,list,setup,history,
# undo,rules,caps,release}) and the admin agent's own (/cli/admin-agent/{agents,
# show,set,pause,resume,hire,retire,refresh,connect,disconnect,cards,answer,
# records,limits,policy}).
#
# Hidden from whoever they aren't for. Then every surface prints what an
# unknown word prints: `k2 admin-agent …` is an unknown command, `k2 help`
# has no line for it, `k2 study admin-agent` is an unknown topic, and it is
# not in `k2 --schema`. Where the CLI learns it (one try, --max-time 1,
# cached per process; any failure = hidden):
#   - in a K2 session: GET /cli/admin-agent/me with the session's passport.
#     200 for an agent that is an admin agent now and for a person's own
#     shell tab ("on": the server switch); any other agent gets
#     what a route that does not exist answers.
#   - in a session with no passport: hidden, nothing asked.
#   - outside one (a person): /boot-status lists admin-agents-v1 (the
#     server switch reads on); `beta`, `on` and `setup` also when one GET
#     /cli/admin-agent/beta answers 200 (the switch can be turned on here);
#     `history` and `undo` also while the switch is off, where /boot-status
#     lists admin-agent-history-v1: what was done stays to be read and undone.
# This only hides words: the daemon decides who may do what.
#
# Owner only, both ways, from a terminal outside K2: on a Mac or Windows
# PC the daemon asks this computer's own check at once; otherwise it
# answers vault_presence_required with the check to get, which is asked
# here (the vault socket) and the verb is sent again with its token.

_K2_ADMIN_AGENTS_BOOT=""
# `yes`: the server has the second switch (`questions`), learned with the
# same answer (/boot-status admin-agent-questions-v1; "questions" on
# /cli/admin-agent/me). The help and the page name it only then.
_K2_ADMIN_AGENT_QUESTIONS=no
# Does this session answer other agents' questions ("answers" on
# /cli/admin-agent/me)? `yes` or `no` for an admin agent's own session,
# empty for anybody else.
_K2_ADMIN_AGENT_ANSWERS=""
# `yes`: the server keeps a history people can read (/boot-status
# admin-agent-history-v1, listed with the switch off too).
_K2_ADMIN_AGENT_HISTORY=no

# Is this shell a K2 session's (an agent's, or a person's own tab)?
_admin_agent_in_session() {
    [ -n "${SCOPED_TOKEN:-}" ] || _envn_any HOOK_SOCK HOOK_TOKEN
}

# GET /cli/admin-agent/me with the session's passport, the cell socket
# first (as _permission_probe): its body on a 200, else nothing.
_admin_agent_me() {
    local sock out="" _K2_CFG=""
    sock="$(_hook_sock)"
    if [ -n "$sock" ] && [ -S "$sock" ] && ! _cli_skip_uds; then
        _k2_cfg_add header "Authorization: Bearer ${SCOPED_TOKEN}"
        out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost/cli/admin-agent/me" \
            --connect-timeout 1 --max-time 1 -w $'\n%{http_code}' 2>/dev/null)" || out=""
    elif [ -n "${PORT:-}" ]; then
        _k2_cfg_auth "$SCOPED_TOKEN"
        local base
        _k2_daemon_base base; out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G "${base}/cli/admin-agent/me" \
            --connect-timeout 1 --max-time 1 -w $'\n%{http_code}' 2>/dev/null)" || out=""
    fi
    [[ "$out" == *$'\n200' ]] || return 1
    printf '%s' "${out%$'\n200'}"
}

# What /boot-status lists of this family (a person, outside a session), one
# word each: `on` (admin-agents-v1), `questions` (admin-agent-questions-v1),
# `history` (admin-agent-history-v1).
_admin_agents_boot() {
    [ -n "${PORT:-}" ] || return 1
    local base out _K2_CFG=""
    _k2_cfg_auth "${TOKEN:-}"
    _k2_daemon_base base; out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G "${base}/boot-status" \
        --connect-timeout 1 --max-time 1 2>/dev/null)" || return 1
    printf '%s' "$out" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
f = v.get("features") if isinstance(v, dict) else None
if not isinstance(f, list):
    sys.exit(1)
words = (("on", "admin-agents-v1"), ("questions", "admin-agent-questions-v1"), ("history", "admin-agent-history-v1"))
print(" ".join(w for w, k in words if k in f))
' 2>/dev/null
}

# Who this shell is to the admin commands, asked once: `on` (they are this
# caller's, and the server switch is on), `off` (a person's tab, the switch
# off: `beta` only) or `no`.
_admin_agents_seen() {
    if [ -z "$_K2_ADMIN_AGENTS_BOOT" ]; then
        _K2_ADMIN_AGENTS_BOOT=no
        local me listed
        if [ -n "${SCOPED_TOKEN:-}" ]; then
            if me="$(_admin_agent_me)"; then
                case "$me" in *'"on":true'*) _K2_ADMIN_AGENTS_BOOT=on ;; *) _K2_ADMIN_AGENTS_BOOT=off ;; esac
                case "$me" in *'"questions":true'*) _K2_ADMIN_AGENT_QUESTIONS=yes ;; esac
                case "$me" in *'"answers":true'*) _K2_ADMIN_AGENT_ANSWERS=yes ;; *'"answers":false'*) _K2_ADMIN_AGENT_ANSWERS=no ;; esac
            fi
        elif ! _admin_agent_in_session && listed="$(_admin_agents_boot)"; then
            case " $listed " in *" on "*) _K2_ADMIN_AGENTS_BOOT=on ;; esac
            case " $listed " in *" questions "*) _K2_ADMIN_AGENT_QUESTIONS=yes ;; esac
            case " $listed " in *" history "*) _K2_ADMIN_AGENT_HISTORY=yes ;; esac
        fi
    fi
    [ "$_K2_ADMIN_AGENTS_BOOT" = "$1" ]
}

_admin_agents_listed() { _admin_agents_seen on; }

# `beta`: the server switch can be turned on here (its status answers 200).
# Never asked from a session: there /cli/admin-agent/me says whose tab it is.
_admin_agents_available() {
    if _admin_agent_in_session; then _admin_agents_seen off; return; fi
    [ -n "${PORT:-}" ] || return 1
    local raw
    raw="$(_compute_send GET /cli/admin-agent/beta "" tcp 2>/dev/null)" || return 1
    _compute_split "$raw"
    [ "$_CP_STATUS" = "200" ]
}

_admin_agent_usage() {
    cat <<'EOF'
Usage: k2 admin-agent <command>

An admin agent manages your other agents' permissions with its own
judgement and what its person tells it. It never acts on itself or on
another admin agent, never reads or receives a secret, never touches
people's logins, roles, phones or money, and never turns a fence off.
Only the owner turns it on or off, with this computer's own check.

People (a terminal outside K2):
  k2 admin-agent beta on|off|status [--json]   the server switch; off is never held back
  k2 admin-agent on <workspace> [--json]       make an agent an admin agent (the owner)
  k2 admin-agent off <workspace> [--json]      turn one agent's switch off (the owner)
  k2 admin-agent setup [--json]                make the server's lead agent its admin agent (the owner)
  k2 admin-agent list [--json]                 every agent, on or off; the server's own agent first
  k2 admin-agent history [<admin agent>] [--agent <agent>] [--limit N] [--before <change>] [--json]
                                               what it did and why, newest first
  k2 admin-agent undo <change> [--json]        undo one change it made
  k2 admin-agent limits <admin agent> [--json] how much it may do in an hour or a day
  k2 admin-agent limits <admin agent> <limit> <number>   change one limit (the owner)
  k2 admin-agent release <handle> [--json]     free a folder and handle a retire held (the owner)
  k2 admin-agent policy <workspace> [--json]   its policy, rule by rule
  k2 admin-agent policy add <workspace> "<rule>" <scope>
  k2 admin-agent policy accept|reject|remove <workspace> <id>

The admin agent (its own session):
  k2 admin-agent agents [--json]               the agents it manages and their switches
  k2 admin-agent show <workspace> [--json]
  k2 admin-agent set <workspace> <switch> on|off --why "<one line>" [--source person|policy:<id>] [--core <core>]
  k2 admin-agent pause <workspace> --why "…" [--source …]      its heartbeats off, its session stopped
  k2 admin-agent resume <workspace> --why "…" --source …       the heartbeats your pause turned off, on again
  k2 admin-agent hire <dir> --why "…" --source …  [--template <stored>]   a new agent, no permissions
  k2 admin-agent retire <workspace> --why "…" [--source …]     never forced; its name stays held
  k2 admin-agent refresh <workspace> --why "…" --source … [--note "…"]   its Primary starts again
  k2 admin-agent connect <a> <b> --why "…" --source …          two agents you manage may message each other
  k2 admin-agent disconnect <a> <b> --why "…" [--source …]
  k2 admin-agent cards [--json]                open cards from the agents it manages
  k2 admin-agent answer <request id> allow|deny [--reason "…"]
  k2 admin-agent records [--workspace <ws>] [--tail N] [--json]
  k2 admin-agent limits [--json]               your limits, and what is left of each
  k2 admin-agent policy [--json]               its accepted and proposed rules
  k2 admin-agent policy propose "<rule>" <scope>   a rule for its person to accept
  <scope>: --effect allow|ask --switch <switches|*> --agents <agents|*> --direction on|off|both
EOF
    if [ "$_K2_ADMIN_AGENT_QUESTIONS" = yes ]; then
        cat <<'EOF'

Its second switch, off until the owner turns it on (a terminal outside K2):
  k2 admin-agent questions <workspace> on|off [--json]   it looks after the other agents' terminals for you

The admin agent, while that switch is on (its own session): K2 tells you
when an agent's or a sidecar's terminal needs you. Look at any time.
  k2 terminal read <agent>/<sidecar>           read that terminal
  k2 terminal write <agent>/<sidecar> "text" --why "…"   type in it (--keys down,enter for keys)
EOF
    fi
    cat <<'EOF'

Rules: k2 study admin-agent
EOF
}

# The people's verbs never run from inside a K2 terminal (an agent's
# session never carries the owner's check).
_admin_agent_people_only() {
    if _admin_agent_in_session; then
        echo "admin_agent_person_only: the owner does this from a terminal outside K2 (or Settings → Access → Permission Cards). Agents: don't run it; tell your owner." >&2
        exit 3
    fi
}

# POST a switch body; on vault_presence_required for an admin-agent step,
# take this computer's check over the vault socket and send it again.
_admin_agent_send_checked() {
    local path="$1" body="$2" raw sid act tok
    raw="$(_compute_send POST "$path" "$body" tcp)"
    _compute_split "$raw"
    if [ "$_CP_STATUS" != "200" ]; then
        read -r act sid < <(printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
e = d.get("error") if isinstance(d, dict) else None
c = d.get("confirm") if isinstance(d, dict) else None
ok = isinstance(e, dict) and e.get("code") == "vault_presence_required" and isinstance(c, dict) and c.get("action") in ("admin-agent", "admin-agents")
print((c.get("action") + " " + (c.get("secretId") or "")) if ok else "")')
        if [ -n "${act:-}" ] && [ -n "${sid:-}" ] && [ -S "$(_vault_sock)" ]; then
            tok="$(_vault_confirm_token "$act" "$sid" "")" || exit 3
            body="$(printf '%s' "$body" | K2_AA_TOK="$tok" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
v["confirmToken"] = os.environ["K2_AA_TOK"]
print(json.dumps(v))')"
            tok=""
            raw="$(_compute_send POST "$path" "$body" tcp)"
            body=""
            _compute_split "$raw"
        fi
    fi
    [ "$_CP_STATUS" = "200" ] || _compute_fail "$_CP_STATUS" "$_CP_BODY"
}

# k2 admin-agent beta on|off|status [--json]
_admin_agent_beta() {
    local mode="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$mode" ]; then mode="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    _admin_agent_people_only
    case "${mode:-status}" in
        status) _compute_call GET /cli/admin-agent/beta "" tcp ;;
        on|off) _admin_agent_send_checked /cli/admin-agent/beta "$(_compute_json K2_CJ_mode="$mode")" ;;
        *) echo "Error: the switch is on, off or status (got '$mode')" >&2; exit 2 ;;
    esac
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
state = "on" if v.get("on") else "off"
if "changed" in v and not v["changed"]:
    print("Admin agents were already %s on this server." % state)
else:
    print("Admin agents are %s on this server." % state)
s = v.get("suggested")
if v.get("on") and s and not s.get("on"):
    print("Suggested: %s, this server’s own agent: k2 admin-agent on %s" % (s.get("name"), s.get("handle")))'
}

# k2 admin-agent on|off <workspace> [--json]
_admin_agent_switch() {
    local mode="$1" ws="" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$ws" ] || { _admin_agent_usage >&2; exit 2; }
    _admin_agent_people_only
    # On takes the server switch with it, in one step: choosing the agent is
    # the whole choice, and no agent chosen earlier comes back with it.
    if [ "$mode" = on ]; then
        _admin_agent_send_checked /cli/admin-agent/switch "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_mode=on K2_CJ_server_b=1)"
    else
        _admin_agent_send_checked /cli/admin-agent/switch "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_mode=off)"
    fi
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_WS="$ws" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
ws = os.environ["K2_AA_WS"]
if not v.get("changed"):
    print("%s was already %s." % (ws, "an admin agent" if v.get("on") else "not an admin agent"))
elif v.get("on"):
    print("%s is an admin agent now. It manages your other agents’ permissions; you are told of every change." % ws)
else:
    print("%s is not an admin agent any more." % ws)'
    if [ "$mode" = on ]; then _admin_agent_about "$ws"; fi
}

# k2 admin-agent questions <workspace> on|off [--json]: the second switch.
_admin_agent_questions() {
    local ws="" mode="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; elif [ -z "$mode" ]; then mode="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    if [ -z "$ws" ] && [ -n "$_K2_ADMIN_AGENT_ANSWERS" ]; then
        echo "Error: 'questions' is the owner's switch. You are told when an agent needs you." >&2
        exit 2
    fi
    case "$mode" in on|off) ;; *) _admin_agent_usage >&2; exit 2 ;; esac
    _admin_agent_people_only
    _admin_agent_send_checked /cli/admin-agent/questions "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_mode="$mode")"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_WS="$ws" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
ws = os.environ["K2_AA_WS"]
already = "" if v.get("changed") else " already"
if v.get("on"):
    print("%s%s answers other agents’ questions for you, and tells you what it chose. Sign-ins, passwords and payments still come to you." % (ws, already))
else:
    print("%s%s doesn’t answer other agents’ questions. They come to you." % (ws, already))'
}

# What the switch says about this computer, after an on or a setup
# ($_CP_BODY, at the top or under adminAgent): who vouches for which agent
# is calling, the fence where it can be suggested (a setting of its own),
# and a refresh when its chat needs one first.
_admin_agent_about() {
    printf '%s' "$_CP_BODY" | K2_AA_WS="$1" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
v = v.get("adminAgent") or v
ws = os.environ["K2_AA_WS"] or v.get("workspace")
if v.get("knowsCaller") is True:
    print("On this server, the computer itself knows which agent is calling.")
elif v.get("knowsCaller") is False:
    print("On this computer, K2’s rules guide this agent like trusted staff; the computer itself can’t check which agent is calling.")
if v.get("refreshNeeded"):
    print("Refresh its chat first: it started before this server could tell its agents apart, so its admin commands wait for that.")
if v.get("fenceNextChat"):
    print("Its folder fence starts with its next chat: the one running now started before it.")
if v.get("fenceSuggested"):
    print("Its folder fence is off. That is a separate setting, if you want it: k2 agent isolation %s fence" % ws)'
}

# k2 admin-agent list [--json]
_admin_agent_list() {
    local json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _admin_agent_people_only
    _compute_call GET /cli/admin-agent/list "" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
agents = v.get("agents") or []
choices = v.get("choices")
print("Admin agents: %s on this server; %d agent(s)." % ("on" if v.get("on") else "off", len(agents)))
if choices is None:
    for a in agents:
        print("  %s" % a.get("workspace"))
else:
    # The server’s own agent first, then by name, as the daemon orders them.
    for c in choices:
        note = "  (suggested: this server’s own agent)" if c.get("suggested") else ""
        if c.get("answersQuestions"):
            note += "  (answers other agents’ questions)"
        print("  %-3s  %s%s" % ("on" if c.get("on") else "off", c.get("handle"), note))'
}

# ── the admin agent's own verbs (its live main session) ─────────────
# The daemon checks it is an admin agent's live main session; any other
# caller gets a plain 403. Sent the session's own way (the cell socket,
# else TCP with the passport), never with the owner token.

# A GET's query: each `key value` pair, URL-encoded.
_admin_agent_query() {
    python3 -c '
import sys, urllib.parse
a = sys.argv[1:]
print(urllib.parse.urlencode([(a[i], a[i + 1]) for i in range(0, len(a) - 1, 2) if a[i + 1]]))' "$@"
}

# Print the answer: --json as it came, else the reader's lines.
_admin_agent_show() {
    local json_out="$1" mode="$2"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_MODE="$mode" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
m = os.environ["K2_AA_MODE"]
def sw(s):
    on, unread = [], []
    for k, x in sorted((s or {}).items()):
        if x is True:
            on.append(k)
        elif x and isinstance(x, (list, str)):
            on.append("%s (%s)" % (k, x if isinstance(x, str) else ", ".join(x)))
        elif x is None:
            unread.append(k)
    return (", ".join(on) if on else "none on") + ("; not known: " + ", ".join(unread) if unread else "")
if m == "agents":
    a = v.get("agents") or []
    print("%d agent(s) you manage:" % len(a))
    for x in a:
        print("  %s: %s" % (x.get("handle"), sw(x.get("switches"))))
elif m == "show":
    print("%s: %s" % (v.get("handle"), sw(v.get("switches"))))
    for c in v.get("openCards") or []:
        print("  open card %s: %s" % (c.get("id"), c.get("action")))
elif m == "set":
    if v.get("already") or v.get("alreadyAsked"):
        print(v.get("words"))
    elif v.get("filed"):
        print("Filed a card for a person: %s (%s). Keep working; they answer it." % (v.get("card"), v.get("action")))
        if v.get("limit"):
            print("Why a card: %s." % v.get("limit"))
    else:
        print("Done: %s is %s for %s (change %s). Your person was told and can undo it." % (v.get("switch"), "on" if v.get("value") else "off", v.get("workspace"), v.get("action")))
elif m == "cards":
    c = v.get("cards") or []
    print("%d open card(s) from agents you manage:" % len(c))
    for x in c:
        print("  %s  %s  %s: %s" % (x.get("id"), x.get("workspace"), x.get("action"), x.get("why")))
elif m == "answer":
    print("Added to the card, which stays open for a person: %s" % v.get("note"))
elif m == "records":
    r = v.get("records") or []
    print("%d change(s):" % len(r))
    for x in r:
        print("  %s  %s %s %s=%s  %s%s" % (x.get("id"), x.get("kind"), x.get("target"), x.get("writer"), x.get("value"), x.get("outcome"), "  (self-reported)" if x.get("selfReported") else ""))
elif m == "limits":
    for x in v.get("limits") or []:
        left = x.get("left")
        print("  %s: %s%s" % (x.get("cap"), x.get("max"), "" if left is None else " (%s left)" % left))
elif m == "policy":
    r = v.get("rules") or []
    print("%d rule(s):" % len(r))
    for x in r:
        sc = x.get("scope") or {}
        print("  %s [%s] %s (%s %s for %s, %s)" % (x.get("id"), x.get("state"), x.get("text"), sc.get("effect", "?"), ",".join(sc.get("switches") or []), ",".join(sc.get("agents") or []), sc.get("direction", "?")))
elif m == "propose":
    print("Proposed as rule %s. It is your policy once your person accepts it." % v.get("id"))
else:
    print(json.dumps(v))'
}

# k2 admin-agent agents|cards [--json]
_admin_agent_get() {
    local verb="$1" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _compute_call GET "/cli/admin-agent/$verb" ""
    _admin_agent_show "$json_out" "$verb"
}

# k2 admin-agent show <workspace> [--json]
_admin_agent_show_one() {
    local ws="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$ws" ] || { _admin_agent_usage >&2; exit 2; }
    _compute_call GET /cli/admin-agent/show "$(_admin_agent_query workspace "$ws")"
    _admin_agent_show "$json_out" show
}

# k2 admin-agent set <workspace> <switch> on|off --why "…" [--source person|policy:<id>] [--core <core>] [--json]
_admin_agent_set() {
    local ws="" sw="" val="" why="" src="" core="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --why) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; why="$2"; shift 2 ;;
            --source) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; src="$2"; shift 2 ;;
            --core) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; core="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; elif [ -z "$sw" ]; then sw="$1"; elif [ -z "$val" ]; then val="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "$val" in on) val=true ;; off) val=false ;; *) echo "Error: the switch goes on or off (got '$val')" >&2; exit 2 ;; esac
    [ -n "$ws" ] && [ -n "$sw" ] && [ -n "$why" ] || { _admin_agent_usage >&2; exit 2; }
    local body
    body="$(K2_AA_WS="$ws" K2_AA_SW="$sw" K2_AA_VAL="$val" K2_AA_WHY="$why" K2_AA_SRC="$src" K2_AA_CORE="$core" python3 -c '
import json, os
e = os.environ
v = {"workspace": e["K2_AA_WS"], "switch": e["K2_AA_SW"], "value": e["K2_AA_VAL"] == "true", "why": e["K2_AA_WHY"]}
if e["K2_AA_SRC"]:
    v["source"] = e["K2_AA_SRC"]
if e["K2_AA_CORE"]:
    v["core"] = e["K2_AA_CORE"]
print(json.dumps(v))')"
    _compute_call POST /cli/admin-agent/set "$body"
    _admin_agent_show "$json_out" set
}

# k2 admin-agent answer <request id> allow|deny [--reason "…"] [--json]
_admin_agent_answer() {
    local id="" dec="" reason="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --reason) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; reason="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$id" ]; then id="$1"; elif [ -z "$dec" ]; then dec="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$id" ] && [ -n "$dec" ] || { _admin_agent_usage >&2; exit 2; }
    _compute_call POST /cli/admin-agent/answer "$(_compute_json K2_CJ_id="$id" K2_CJ_decision="$dec" K2_CJ_reason="$reason")"
    _admin_agent_show "$json_out" answer
}

# k2 admin-agent records [--workspace <ws>] [--tail N] [--json]
_admin_agent_records() {
    local ws="" tail="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --workspace) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; ws="$2"; shift 2 ;;
            --tail) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; tail="$2"; shift 2 ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _compute_call GET /cli/admin-agent/records "$(_admin_agent_query workspace "$ws" tail "$tail")"
    _admin_agent_show "$json_out" records
}

# k2 admin-agent policy [propose "<rule>"]            (the admin agent)
# k2 admin-agent policy <workspace> [--json]          (a person)
# k2 admin-agent policy add <workspace> "<rule>"      (the owner)
# k2 admin-agent policy accept|reject|remove <workspace> <id>
# A rule's body: its words and its scope (what it allows, or says to ask
# first about). Every field is sent; the daemon refuses a scope that names
# no switch, agent or direction. With a workspace: a person's add.
_admin_agent_rule_body() {
    K2_AA_TEXT="$1" K2_AA_WS="$2" K2_AA_EFFECT="$3" K2_AA_SW="$4" K2_AA_AG="$5" K2_AA_DIR="$6" python3 -c '
import json, os
e = os.environ
split = lambda v: [x.strip() for x in v.split(",") if x.strip()]
v = {"text": e["K2_AA_TEXT"], "scope": {"effect": e["K2_AA_EFFECT"], "switches": split(e["K2_AA_SW"]), "agents": split(e["K2_AA_AG"]), "direction": e["K2_AA_DIR"]}}
if e["K2_AA_WS"]:
    v["workspace"] = e["K2_AA_WS"]
    v["op"] = "add"
print(json.dumps(v))'
}

_admin_agent_policy() {
    local json_out=0 args=() effect="" switches="" agents="" direction=""
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --effect) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; effect="$2"; shift 2 ;;
            --switch|--switches) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; switches="$2"; shift 2 ;;
            --agents) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; agents="$2"; shift 2 ;;
            --direction) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; direction="$2"; shift 2 ;;
            *) args+=("$1"); shift ;;
        esac
    done
    set -- ${args[@]+"${args[@]}"}
    # In a session (a passport, or the session marker alone) nothing here
    # goes out with the owner key: only a person accepts a rule.
    if _admin_agent_in_session; then
        case "${1:-}" in
            '') _compute_call GET /cli/admin-agent/policy ""; _admin_agent_show "$json_out" policy ;;
            propose) [ $# -eq 2 ] && [ -n "$effect" ] && [ -n "$switches" ] && [ -n "$agents" ] && [ -n "$direction" ] || { _admin_agent_usage >&2; exit 2; }
                _compute_call POST /cli/admin-agent/policy/propose "$(_admin_agent_rule_body "$2" "" "$effect" "$switches" "$agents" "$direction")"
                _admin_agent_show "$json_out" propose ;;
            *) echo "admin_agent_person_only: only a person changes an admin agent's policy; propose a rule instead (k2 admin-agent policy propose \"…\")" >&2; exit 3 ;;
        esac
        return 0
    fi
    case "${1:-}" in
        add) [ $# -eq 3 ] && [ -n "$effect" ] && [ -n "$switches" ] && [ -n "$agents" ] && [ -n "$direction" ] || { _admin_agent_usage >&2; exit 2; }
            _compute_call POST /cli/admin-agent/rules/edit "$(_admin_agent_rule_body "$3" "$2" "$effect" "$switches" "$agents" "$direction")" tcp ;;
        accept|reject|remove) [ $# -eq 3 ] || { _admin_agent_usage >&2; exit 2; }
            case "$3" in *[!0-9]*|'') echo "Error: the rule's id is a number (got '$3')" >&2; exit 2 ;; esac
            _compute_call POST /cli/admin-agent/rules/edit "$(K2_AA_WS="$2" K2_AA_OP="$1" K2_AA_ID="$3" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_AA_WS"], "op": os.environ["K2_AA_OP"], "id": int(os.environ["K2_AA_ID"])}))')" tcp ;;
        '') _admin_agent_usage >&2; exit 2 ;;
        *) [ $# -eq 1 ] || { _admin_agent_usage >&2; exit 2; }
            _compute_call GET /cli/admin-agent/rules "$(_admin_agent_query workspace "$1")" tcp
            _admin_agent_show "$json_out" policy; return 0 ;;
    esac
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("Rule %s: %s." % (v.get("id"), "changed" if v.get("changed") else "nothing to change"))'
}

# k2 admin-agent undo <change id> [--json]   (a person)
_admin_agent_undo() {
    local id="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$id" ]; then id="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "$id" in *[!0-9]*|'') echo "Error: the change's id is a number (got '$id')" >&2; exit 2 ;; esac
    _admin_agent_people_only
    _compute_call POST /cli/admin-agent/undo "$(K2_AA_ID="$id" python3 -c 'import json, os; print(json.dumps({"action": int(os.environ["K2_AA_ID"])}))')" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
if v.get("words"):
    print(v["words"].rstrip(".") + ".")
elif v.get("asked"):
    print("Asked an Owner to undo change %s. Nothing is changed until they do it." % v.get("action"))
elif v.get("changed"):
    print("Undone: %s is %s for %s again." % (v.get("switch"), "on" if v.get("value") else "off", v.get("workspace")))
else:
    print("Change %s was already undone." % v.get("action"))'
}

# A person's reader of what the server says: names, reasons and commands in
# it come from agents, so each is printed on one line, with every character
# that can't be seen (escapes, direction marks, tags) taken out.
_K2_ADMIN_AGENT_PY='
import json, re, sys, time, unicodedata
def plain(s):
    s = re.sub(r"\x1b(\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)?|.)?", "", str("" if s is None else s))
    s = "".join(" " if c in "\t\r\n\u2028\u2029" else c for c in s)
    return "".join(c for c in s if unicodedata.category(c) not in ("Cc", "Cf", "Cs", "Co") and not "\ufe00" <= c <= "\ufe0f" and not "\U000e0100" <= c <= "\U000e01ef")
def at(t, form="%Y-%m-%d %H:%M"):
    return time.strftime(form, time.localtime(t)) if isinstance(t, (int, float)) else "?"
'

# k2 admin-agent history [<admin agent>] [--agent <a>] [--limit N] [--before <change>] [--json]   (a person)
_admin_agent_history() {
    local ws="" agent="" limit="" before="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --agent) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; agent="$2"; shift 2 ;;
            --limit) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; limit="$2"; shift 2 ;;
            --before) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; before="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "$limit" in *[!0-9]*) echo "Error: --limit is a number from 1 to 100 (got '$limit')" >&2; exit 2 ;; esac
    case "$before" in *[!0-9]*) echo "Error: --before is a change's number (got '$before')" >&2; exit 2 ;; esac
    _admin_agent_people_only
    _compute_call GET /cli/admin-agent/history "$(_admin_agent_query workspace "$ws" agent "$agent" limit "$limit" before "$before")" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c "$_K2_ADMIN_AGENT_PY"'
v = json.load(sys.stdin)
steps = v.get("steps") or []
if not steps:
    print("Nothing yet.")
for s in steps:
    print("%5s  %s  %s: %s" % (s.get("id"), at(s.get("at")), plain((s.get("admin") or {}).get("name")), plain(s.get("words"))))
    if s.get("command"):
        print("       command: %s" % plain(s["command"]))
    note = "from %s%s" % (plain(s.get("from")), ", self-reported" if s.get("selfReported") else "")
    print("       why: \"%s\" (%s)" % (plain(s["why"]), note) if s.get("why") else "       %s" % note)
    undo, undone = s.get("undo") or {}, s.get("undone")
    if undone:
        print("       undone by %s, %s" % (plain(undone.get("by")), at(undone.get("at"))))
    elif undo.get("can"):
        print("       %s: k2 admin-agent undo %s" % (plain(undo.get("label")), s.get("id")))
if v.get("more") and steps:
    print("Older ones: add --before %s" % steps[-1].get("id"))'
}

# k2 admin-agent limits [--json]                                 (the admin agent: its own)
# k2 admin-agent limits <admin agent> [<limit> <number>] [--json]  (a person)
_admin_agent_limits() {
    local ws="" key="" n="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; elif [ -z "$key" ]; then key="$1"; elif [ -z "$n" ]; then n="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    if [ -z "$ws" ]; then
        if ! _admin_agent_in_session; then echo "Error: name the admin agent: k2 admin-agent limits <admin agent>" >&2; exit 2; fi
        _compute_call GET /cli/admin-agent/limits ""
        _admin_agent_show "$json_out" limits
        return 0
    fi
    if [ -n "$key" ]; then
        case "$n" in *[!0-9]*|'') echo "Error: a limit is a whole number (got '$n'): k2 admin-agent limits <admin agent> <limit> <number>" >&2; exit 2 ;; esac
    fi
    _admin_agent_people_only
    if [ -n "$key" ]; then
        _compute_call POST /cli/admin-agent/caps "$(K2_AA_WS="$ws" K2_AA_KEY="$key" K2_AA_N="$n" python3 -c '
import json, os
e = os.environ
print(json.dumps({"workspace": e["K2_AA_WS"], "caps": {e["K2_AA_KEY"]: int(e["K2_AA_N"])}}))')" tcp
    else
        _compute_call GET /cli/admin-agent/caps "$(_admin_agent_query workspace "$ws")" tcp
    fi
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_WS="$ws" K2_AA_KEY="$key" python3 -c "$_K2_ADMIN_AGENT_PY"'
import os
v = json.load(sys.stdin)
if v.get("unreadable"):
    print("Its limits can’t be read, so it may do nothing of this until you set them.")
only = os.environ["K2_AA_KEY"]
for c in v.get("caps") or []:
    if only and c.get("key") != only:
        continue
    print("  %-20s %4s  (at most %s, used %s)  %s" % (c.get("key"), c.get("value"), c.get("max"), c.get("used"), plain(c.get("label"))))
if not only:
    print("Change one: k2 admin-agent limits %s <limit> <number>" % os.environ["K2_AA_WS"])'
}

# k2 admin-agent connect|disconnect <a> <b> --why "…" [--source person|policy:<id>] [--json]
_admin_agent_pair() {
    local verb="$1" a="" b="" why="" src="" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --why) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; why="$2"; shift 2 ;;
            --source) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; src="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$a" ]; then a="$1"; elif [ -z "$b" ]; then b="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$a" ] && [ -n "$b" ] && [ -n "$why" ] || { _admin_agent_usage >&2; exit 2; }
    _compute_call POST "/cli/admin-agent/$verb" "$(_compute_json K2_CJ_workspace="$a" K2_CJ_with="$b" K2_CJ_why="$why" K2_CJ_source="$src")"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
pair = "%s and %s" % (v.get("workspace"), v.get("with"))
on = v.get("connected")
if v.get("changed"):
    print("%s are %s now (change %s). Your person was told and can undo it." % (pair, "connected" if on else "not connected", v.get("action")))
else:
    print("%s %s." % (pair, "were connected already" if on else "were not connected"))'
}

# k2 admin-agent setup [--json]   (the owner: the server's Kessel, both switches, one check)
_admin_agent_setup() {
    local json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _admin_agent_people_only
    _admin_agent_send_checked /cli/admin-agent/setup "{}"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    echo "Your server's lead agent manages your other agents' permissions now. You can turn this off any time."
    _admin_agent_about ""
}

# k2 admin-agent pause|resume|retire|refresh <workspace> --why "…" [--source person|policy:<id>] [--note "…"] [--json]
# k2 admin-agent hire <dir> --why "…" --source person|policy:<id> [--template <stored>] [--json]
_admin_agent_act() {
    local verb="$1" target="" why="" src="" note="" tpl="" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --why) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; why="$2"; shift 2 ;;
            --source) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; src="$2"; shift 2 ;;
            --note) [ "$verb" = refresh ] && [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; note="$2"; shift 2 ;;
            --template) [ "$verb" = hire ] && [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; tpl="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$target" ]; then target="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$target" ] && [ -n "$why" ] || { _admin_agent_usage >&2; exit 2; }
    local body
    body="$(K2_AA_VERB="$verb" K2_AA_T="$target" K2_AA_WHY="$why" K2_AA_SRC="$src" K2_AA_NOTE="$note" K2_AA_TPL="$tpl" python3 -c '
import json, os
e = os.environ
v = {("dir" if e["K2_AA_VERB"] == "hire" else "workspace"): e["K2_AA_T"], "why": e["K2_AA_WHY"]}
for k, n in (("source", "K2_AA_SRC"), ("note", "K2_AA_NOTE"), ("template", "K2_AA_TPL")):
    if e[n]:
        v[k] = e[n]
print(json.dumps(v))')"
    _compute_call POST "/cli/admin-agent/$verb" "$body"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_VERB="$verb" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
verb = os.environ["K2_AA_VERB"]
if verb == "pause":
    print("Paused %s: %d heartbeat(s) off%s (change %s). Your person was told." % (v.get("workspace"), len(v.get("heartbeatsPaused") or []), ", its session stopped" if v.get("sessionStopped") else "", v.get("action")))
elif verb == "resume":
    left = v.get("leftOff") or []
    print("Resumed %s: heartbeats on again: %s (change %s).%s Your person was told and can undo it." % (v.get("workspace"), ", ".join(v.get("heartbeatsResumed") or []), v.get("action"), " Left as they are, changed since your pause: %s." % ", ".join(left) if left else ""))
elif verb == "hire":
    print("Hired %s at %s with no permissions%s (change %s). Your person was told." % (v.get("handle"), v.get("path"), ", fenced" if v.get("fenced") else "", v.get("action")))
elif verb == "retire":
    print("Retired %s; its folder and handle stay held until a person releases them (change %s). Your person was told." % (v.get("workspace"), v.get("action")))
else:
    print("Refreshed %s'"'"'s Primary (change %s). Your person was told." % (v.get("workspace"), v.get("action")))'
}

# k2 admin-agent release <handle|folder> [--json]   (the owner)
_admin_agent_release() {
    local name="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$name" ]; then name="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$name" ] || { _admin_agent_usage >&2; exit 2; }
    _admin_agent_people_only
    _compute_call POST /cli/admin-agent/release "$(_compute_json K2_CJ_name="$name")" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print(("Released %s." if v.get("released") else "%s was not held.") % v.get("name"))'
}

_study_page_admin_agent() {
    cat <<'EOF'
%include cli/text/study/_admin-agent.txt
EOF
    if [ "$_K2_ADMIN_AGENT_QUESTIONS" = yes ]; then _study_page_admin_agent_questions; fi
    if [ "$_K2_ADMIN_AGENT_ANSWERS" = yes ]; then _study_page_admin_agent_answering; fi
}

_study_page_admin_agent_questions() {
    cat <<'EOF'
%include cli/text/study/_admin-agent-questions.txt
EOF
}

# Only for the admin agent that answers now.
_study_page_admin_agent_answering() {
    cat <<'EOF'
%include cli/text/study/_admin-agent-answering.txt
EOF
}

# For `k2 study`: the topic exists only inside a K2 session (as the
# permissions topic: outside one, `k2 study` sends no request), for an
# admin agent or a person's own tab, while the switch reads on.
_admin_agent_study_on() {
    [ -n "${SCOPED_TOKEN:-}" ] && _admin_agents_listed
}

# Does this shell see `admin-agent <command>`? The three that turn it on
# show from the start (the switch can be turned on here), `history` and
# `undo` also after it went off (outside a session), the rest once it is on.
_admin_agent_shown() {
    _admin_agents_listed && return 0
    if [ "$_K2_ADMIN_AGENT_HISTORY" = yes ]; then case "$1" in history|undo) return 0 ;; esac; fi
    [[ " beta on setup " == *" $1 "* ]] && _admin_agents_available
}

cmd_admin_agent() {
    local sub="${1:-}"
    if ! _admin_agent_shown "$sub"; then
        echo "Unknown command: admin-agent" >&2
        cmd_help
        exit 1
    fi
    case "$sub" in
        beta) shift; _admin_agent_beta "$@" ;;
        ''|-h|--help|help) _admin_agent_usage ;;
        on|off) shift; _admin_agent_switch "$sub" "$@" ;;
        list) shift; _admin_agent_list "$@" ;;
        questions) shift; _admin_agent_questions "$@" ;;
        setup) shift; _admin_agent_setup "$@" ;;
        history) shift; _admin_agent_history "$@" ;;
        undo) shift; _admin_agent_undo "$@" ;;
        policy) shift; _admin_agent_policy "$@" ;;
        agents|cards) shift; _admin_agent_get "$sub" "$@" ;;
        limits) shift; _admin_agent_limits "$@" ;;
        show) shift; _admin_agent_show_one "$@" ;;
        set) shift; _admin_agent_set "$@" ;;
        pause|resume|hire|retire|refresh) shift; _admin_agent_act "$sub" "$@" ;;
        connect|disconnect) shift; _admin_agent_pair "$sub" "$@" ;;
        release) shift; _admin_agent_release "$@" ;;
        answer) shift; _admin_agent_answer "$@" ;;
        records) shift; _admin_agent_records "$@" ;;
        *) echo "Unknown admin-agent command: $sub" >&2; _admin_agent_usage >&2; exit 2 ;;
    esac
}
# END_CLI_ADMIN_AGENT
