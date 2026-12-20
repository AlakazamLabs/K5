# ── k2 agent retire / unretire / status (0.47.7) ───────────────────────
# prd-retire-agent-v1 S1. Retiring keeps the agent's folder, Threads and
# history; nothing can wake it, and anyone who messages it is told it no
# longer works here (with the note and who to ask instead). The owner from
# their own terminal or an Owner/Admin login; an agent asks with a card.
# `k2 agent remove` is the old remove-and-archive flow.

# Render a refusal that a retired agent, an ambiguous name or a federated
# name caused, from a daemon answer ($1), on stderr. Returns 3 for
# agent_retired / ambiguous_name, 10 for resolved_remote (the address is in
# _K2_RESOLVED_REMOTE), 0 for anything else (the caller goes on).
_retired_render() {
    local out rc=0
    _K2_RESOLVED_REMOTE=""
    out="$(printf '%s' "${1:-}" | K2_CLI="$_K2_CLI_NAME" python3 -c '
import json, os, sys, datetime
cli = os.environ["K2_CLI"]
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    print("0"); sys.exit(0)
if not isinstance(d, dict):
    print("0"); sys.exit(0)
err = d.get("error") if isinstance(d.get("error"), dict) else {}
reason = d.get("reason") or err.get("code") or ""
def clean(s):
    return "".join(c for c in str(s or "") if c.isprintable())[:300]
if reason == "resolved_remote" and d.get("addr"):
    sys.stderr.write("\"%s\" -> %s\n" % (clean(d.get("name")), clean(d["addr"])))
    print("10\t" + clean(d["addr"])); sys.exit(0)
if reason == "ambiguous_name":
    sys.stderr.write("%s\n" % clean(err.get("hint") or d.get("hint") or "that name means more than one agent"))
    for c in d.get("candidates") or []:
        sys.stderr.write("  %s\n" % clean(c))
    sys.stderr.write("Send to one of these full addresses.\n")
    print("3"); sys.exit(0)
if reason != "agent_retired":
    print("0"); sys.exit(0)
r = d.get("retired") if isinstance(d.get("retired"), dict) else {}
agent = clean(r.get("agent") or "that agent")
at = r.get("at")
try:
    if int(at) <= 0:
        raise ValueError("no date")
    when = datetime.datetime.fromtimestamp(int(at) / 1000, datetime.timezone.utc).strftime("%Y-%m-%d")
except Exception:
    when = "earlier"
sys.stderr.write("%s no longer works here (retired %s).\n" % (agent, when))
if r.get("note"):
    # Plain text only: the note is shown as it is, never as markup or a link.
    sys.stderr.write("Note: %s\n" % clean(r["note"]))
succ = clean(r.get("successor"))
if succ:
    if r.get("successorConnected"):
        sys.stderr.write("Successor: %s (you are connected: %s msg %s \"...\")\n" % (succ, cli, succ))
    elif r.get("ask"):
        sys.stderr.write("Successor: %s (not connected). To ask for a connection: %s\n" % (succ, clean(r["ask"])))
    else:
        sys.stderr.write("Successor: %s (not connected). Ask your person to connect you (%s tickets ask ...).\n" % (succ, cli))
    sys.stderr.write("A successor is a suggestion: check a new address with your owner or coordinator before you send anything sensitive.\n")
if r.get("reportedBy"):
    sys.stderr.write("reported by %s\n" % clean(r["reportedBy"]))
print("3")
')" || out="0"
    case "$out" in
        10$'\t'*) _K2_RESOLVED_REMOTE="${out#*$'\t'}"; rc=10 ;;
        3) rc=3 ;;
        *) rc=0 ;;
    esac
    return "$rc"
}

# A daemon refusal on stderr, and its exit code.
_retire_fail() {
    local code="$1" body="$2"
    _permission_note "$body"
    K2_RB="$body" K2_RC="$code" python3 -c '
import json, os, sys
raw, code = os.environ["K2_RB"], os.environ["K2_RC"]
try:
    d = json.loads(raw)
except Exception:
    sys.stderr.write("error: HTTP %s: %s\n" % (code, raw.strip()[:300])); sys.exit(0)
e = d.get("error")
if isinstance(e, dict):
    sys.stderr.write(json.dumps({"error": {"code": e.get("code") or "error", "hint": e.get("hint") or ""}}) + "\n")
else:
    sys.stderr.write(json.dumps({"error": {"code": "daemon_error", "hint": str(e or ("HTTP " + code))}}) + "\n")
'
    case "$code" in
        400|413) return 2 ;;
        401|403|409) return 3 ;;
        404) return 4 ;;
        *) return 1 ;;
    esac
}

# Send a change. A person's step: in a session it goes with the session's
# passport (K2 refuses it with the card that asks: person_only), never with
# the owner token from disk, which _sidecar_send would use if the cell
# socket said it doesn't serve the route.
_retire_send() {
    _k2_session_tcp_token
    local TOKEN="$_K2_TCP_TOKEN"
    _sidecar_send "$@"
}

cmd_agent_retire() {
    if _wants_help "$@"; then cmd_help_agent_retire; exit 0; fi
    local name="" note="" successor="" dry_run=false yes=false as_json=false moved="" _dir=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --note) [ $# -ge 2 ] || { _agent_err "bad_usage" "--note takes one line of text"; exit 2; }; note="$2"; shift 2 ;;
            --successor) [ $# -ge 2 ] || { _agent_err "bad_usage" "--successor takes a handle or agent::host"; exit 2; }; successor="$2"; shift 2 ;;
            --dry-run) dry_run=true; shift ;;
            --yes|-y) yes=true; shift ;;
            --json) as_json=true; shift ;;
            # The old remove flow's flags: that flow is `k2 agent remove` now.
            --archive-to=*) _dir="${1#--archive-to=}"; moved="${moved} --archive-to ${_dir:-<dir>}"; shift ;;
            --archive-to)
                case "${2:-}" in
                    ""|-*) moved="${moved} --archive-to <dir>"; shift ;;
                    *) moved="${moved} --archive-to $2"; shift 2 ;;
                esac ;;
            --force) moved="${moved} --force"; shift ;;
            -*)
                _agent_err "bad_usage" "unknown flag '$1' — usage: k2 agent retire <name> [--note \"…\"] [--successor <handle|agent::host>] [--dry-run] [--yes] [--json]"
                exit 2 ;;
            *)
                if [ -z "$name" ]; then name="$1"; else
                    _agent_err "bad_usage" "unexpected extra argument '$1' — usage: k2 agent retire <name> [flags]"
                    exit 2
                fi
                shift ;;
        esac
    done
    if [ -n "$moved" ]; then
        echo "moved: ${_K2_CLI_NAME} agent remove ${name:-<name>}${moved}  (retire now keeps the agent's folder; remove archives it)" >&2
        exit 2
    fi
    if [ -z "$name" ]; then
        _agent_err "bad_usage" "missing <name> — usage: k2 agent retire <name> [flags]"
        exit 2
    fi
    # --json is for scripts: it never asks, so it needs --yes (or --dry-run).
    if [ "$as_json" = true ] && [ "$dry_run" != true ] && [ "$yes" != true ]; then
        _agent_err "bad_usage" "--json doesn't ask: add --yes to retire ${name}, or --dry-run to see the plan"
        exit 2
    fi
    local body raw code
    body="$(python3 -c 'import json,sys; print(json.dumps({"q": sys.argv[1], "note": sys.argv[2], "successor": sys.argv[3], "dryRun": sys.argv[4] == "true"}))' "$name" "$note" "$successor" "$dry_run")"
    if [ "$dry_run" != true ] && [ "$yes" != true ]; then
        # Show the plan first, then ask.
        local plan
        plan="$(_retire_send POST /cli/agent/retirement/set "$(python3 -c 'import json,sys; b=json.loads(sys.argv[1]); b["dryRun"]=True; print(json.dumps(b))' "$body")")"
        code="${plan##*$'\n'}"
        if [ "$code" != "200" ]; then
            _retire_fail "$code" "${plan%$'\n'*}"; exit $?
        fi
        _retire_print "${plan%$'\n'*}" false
        # Asked only when the input is a terminal: a pipe or a script never
        # waits on one.
        if [ ! -t 0 ]; then
            echo "k2 agent retire: nothing changed. Run it again with --yes to retire ${name} (no terminal here to ask)." >&2
            exit 2
        fi
        local answer=""
        printf 'Retire %s? The note and successor are shown to anyone who messages this agent, including agents on paired servers. [y/N] ' "$name" >&2
        read -r answer || answer=""
        case "$answer" in
            y|Y|yes|YES) ;;
            *) echo "Not retired." >&2; exit 1 ;;
        esac
    fi
    raw="$(_retire_send POST /cli/agent/retirement/set "$body")"
    code="${raw##*$'\n'}"
    if [ "$code" != "200" ]; then
        [ "$as_json" = true ] && printf '%s\n' "${raw%$'\n'*}"
        _retire_fail "$code" "${raw%$'\n'*}"; exit $?
    fi
    if [ "$as_json" = true ]; then
        printf '%s\n' "${raw%$'\n'*}"
        return 0
    fi
    _retire_print "${raw%$'\n'*}" true
}

# Print a retire answer ($1): the plan (dry run) or the steps, then the
# warnings, the Apps still serving and the credential checklist.
_retire_print() {
    K2_RB="$1" python3 -c '
import json, os
d = json.loads(os.environ["K2_RB"])
agent = d.get("agent") or "?"
if d.get("dryRun"):
    p = d.get("plan") or {}
    print("DRY RUN: nothing changed. Retiring %s would:" % agent)
    print("  refuse every wake (messages, Thread, project chat, heartbeats, reminders, jobs, paired servers)")
    print("  stop %d session(s) and %d terminal(s)" % (len(p.get("sessions") or []), len(p.get("legacyTerminals") or [])))
    print("  revoke its passports, %d compute grant(s), %d git grant(s); cancel its compute jobs; kill its job runs" % (len(p.get("computeGrants") or []), p.get("gitGrants") or 0))
    print("  turn off its switches (%d)" % len(p.get("switchesOff") or []))
    print("  disable %d heartbeat/reminder(s) and %d job(s)" % (len(p.get("heartbeats") or []), len(p.get("jobs") or [])))
    print("  answer its queued items (never deliver them)")
    print("  keep its folder, Threads, inbox and history")
else:
    print("%s is retired. Its folder, Threads and history are kept." % agent)
    for s in d.get("steps") or []:
        st = s.get("status")
        print("  %-9s %s" % ("[" + st + "]", s.get("step")))
if d.get("note"):
    print("Note: %s" % d["note"])
if d.get("successor"):
    print("Successor: %s" % d["successor"])
if d.get("shownToAnyone"):
    print(d["shownToAnyone"])
for w in d.get("warnings") or []:
    print("Warning: %s" % w)
apps = d.get("appsServing") or (d.get("plan") or {}).get("appsServing") or []
if apps:
    print("Apps it maintains keep serving: %s. Move them with: k2 app handover" % ", ".join(apps))
c = d.get("credentials") or {}
if c:
    print("")
    print(c.get("heading") or "Credentials:")
    for f in c.get("folderSecrets") or []:
        print("  folder: %s" % f)
    for k in c.get("sshKeys") or []:
        print("  ssh key: %s%s" % (k.get("path"), (" (" + k["fingerprint"] + ")") if k.get("fingerprint") else ""))
    for f in c.get("configEnvFiles") or []:
        print("  env file: %s" % f)
    for l in c.get("cliLogins") or []:
        print("  login: %s" % l)
    v = c.get("vaultItems")
    if isinstance(v, list):
        for n in v:
            print("  vault (this workspace): %s" % n)
    elif isinstance(v, dict) and v.get("unread"):
        print("  vault items not read: %s" % v["unread"])
'
}

cmd_agent_unretire() {
    if _wants_help "$@"; then cmd_help_agent_unretire; exit 0; fi
    local name="" as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=true; shift ;;
            -*) _agent_err "bad_usage" "unknown flag '$1' — usage: k2 agent unretire <handle> [--json]"; exit 2 ;;
            *)
                if [ -z "$name" ]; then name="$1"; else
                    _agent_err "bad_usage" "unexpected extra argument '$1' — usage: k2 agent unretire <handle> [--json]"; exit 2
                fi
                shift ;;
        esac
    done
    [ -n "$name" ] || { _agent_err "bad_usage" "missing <handle> — usage: k2 agent unretire <handle> [--json]"; exit 2; }
    local raw code
    raw="$(_retire_send POST /cli/agent/retirement/clear "$(python3 -c 'import json,sys; print(json.dumps({"q": sys.argv[1]}))' "$name")")"
    code="${raw##*$'\n'}"
    if [ "$code" != "200" ]; then
        [ "$as_json" = true ] && printf '%s\n' "${raw%$'\n'*}"
        _retire_fail "$code" "${raw%$'\n'*}"; exit $?
    fi
    if [ "$as_json" = true ]; then printf '%s\n' "${raw%$'\n'*}"; return 0; fi
    K2_RB="${raw%$'\n'*}" python3 -c '
import json, os
d = json.loads(os.environ["K2_RB"])
print("%s can work here again." % d.get("agent"))
print(d.get("nothingRestored") or "")
off = d.get("off") if isinstance(d.get("off"), dict) else {}
where = off.get("where") if isinstance(off.get("where"), dict) else {}
for key, label in (("heartbeats", "Heartbeats"), ("reminders", "Reminders"), ("jobs", "Jobs")):
    if off.get(key):
        print("  %s off: %s" % (label, ", ".join(off[key])))
        print("    %s" % where.get(key, ""))
if where.get("permissions"):
    print("  Permissions off: %s" % where["permissions"])'
}

cmd_agent_status() {
    if _wants_help "$@"; then cmd_help_agent_status; exit 0; fi
    local name="" as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=true; shift ;;
            -*) _agent_err "bad_usage" "unknown flag '$1' — usage: k2 agent status <handle> [--json]"; exit 2 ;;
            *)
                if [ -z "$name" ]; then name="$1"; else
                    _agent_err "bad_usage" "unexpected extra argument '$1' — usage: k2 agent status <handle> [--json]"; exit 2
                fi
                shift ;;
        esac
    done
    [ -n "$name" ] || { _agent_err "bad_usage" "missing <handle> — usage: k2 agent status <handle> [--json]"; exit 2; }
    local raw code
    raw="$(_sidecar_send GET "/cli/agent/retirement/status?q=$(urlencode "$name")" "")"
    code="${raw##*$'\n'}"
    if [ "$code" != "200" ]; then
        [ "$as_json" = true ] && printf '%s\n' "${raw%$'\n'*}"
        _retire_fail "$code" "${raw%$'\n'*}"; exit $?
    fi
    if [ "$as_json" = true ]; then printf '%s\n' "${raw%$'\n'*}"; return 0; fi
    K2_RB="${raw%$'\n'*}" python3 -c '
import json, os, datetime
d = json.loads(os.environ["K2_RB"])
def when(ms):
    try:
        if int(ms) <= 0:
            return "-"
        return datetime.datetime.fromtimestamp(int(ms) / 1000, datetime.timezone.utc).strftime("%Y-%m-%d %H:%M UTC")
    except Exception:
        return "-"
import unicodedata
def shown(v):
    # One line of plain text: no control, direction or invisible characters.
    return "".join(c for c in str(v or "") if c.isprintable() and unicodedata.category(c) != "Cf")[:200]
if not d.get("retired"):
    print("%s: working (not retired)" % shown(d.get("agent"))); raise SystemExit
print("%s: retired %s%s" % (shown(d.get("agent")), when(d.get("at")), (" by " + shown(d["retiredBy"])) if d.get("retiredBy") else ""))
if d.get("note"):
    print("Note: %s" % shown(d["note"]))
if d.get("successor"):
    print("Successor: %s" % shown(d["successor"]))
rs = d.get("refusals")
if isinstance(rs, list):
    if not rs:
        print("Nobody has tried to reach it since.")
    else:
        print("Who still calls it:")
        for r in rs:
            print("  %-40s %-10s %5d  last %s" % (shown(r.get("sender")), shown(r.get("path")), r.get("count") or 0, when(r.get("lastAt"))))'
}

_study_page_retire() {
    cat <<'EOF'
%include cli/text/study/retire.txt
EOF
}
