# ── k2 llm pane / k2 agent pane — "Use the agent pane" (Beta, S8a) ──
# The switches that say which providers, and which workspaces, run their
# agent in the agent pane instead of the vendor's terminal app
# (§8). The daemon holds both and refuses what it
# can't run yet; these print what it answers.
#
#   k2 llm pane [--json]                          GET  /cli/pane/support
#   k2 llm pane <provider> [--json]               GET  /cli/pane/support provider=<p>
#   k2 llm pane <provider> on|off [--json]        POST /cli/pane/provider provider=<p> pane=<v>
#   k2 agent pane <workspace> [--json]            GET  /cli/pane/workspace workspace=<ws>
#   k2 agent pane <workspace> on|off|inherit [--json]
#                                                 POST /cli/pane/workspace workspace=<ws> pane=<v>
#
# Both ride `id` tools (`llm` is llm-accounts; `agent pane` is mapped onto
# agent-harness in _cli_tool_id_for_verb), so in a K2 terminal the request
# carries the session's passport: an agent reads (a workspace's state as
# for opening its terminals: not_connected otherwise), and its sets are refused (pane_needs_person, exit 3). The
# provider switch is the owner's or an Admin's; a shell tab gets
# pane_needs_owner_or_admin. An empty word is a usage error, exit 2. Each is one `cli_request` or
# `cli_request_post` over TCP into _pane_read; the k5 binary answers the
# same forms (crates/k5-cli/src/families/pane.rs) and hands every other form
# back here. -h, --help and the word `help` print the usage and send nothing.

_pane_llm_usage() {
    cat <<'EOF'
%include cli/text/help/llm/pane.txt
EOF
}

_pane_agent_usage() {
    cat <<'EOF'
%include cli/text/help/agent/pane.txt
EOF
}

_study_page_agent_pane() {
    cat <<'EOF'
%include cli/text/study/agent-pane.txt
EOF
}

# A usage error: one JSON line on stderr, exit 2. Nothing was sent.
_pane_usage_error() {
    printf '{"error":"usage","hint":"usage: %s %s"}\n' "$_K2_CLI_NAME" "$1" >&2
    exit 2
}

# The daemon's answer on stdin; $1 the form (list, one, provider, workspace,
# workspace-set), $2 1 for --json. Never raises: an answer it can't read is
# one line on stderr, exit 1. An error is {"error":<code>,"hint":<hint>} on
# stderr: not_found 4, usage 2, a refusal 3, anything else 1. --json prints
# the answer as it came. The k5 binary's families/pane.rs is this, line for line.
_pane_read() {
    python3 -c '
import json, sys
form, as_json = sys.argv[1], sys.argv[2] == "1"
raw = sys.stdin.buffer.read()
def out(line):
    sys.stdout.buffer.write((line + "\n").encode("utf-8", "replace"))
def unusable():
    sys.stderr.buffer.write(b"Error: the daemon gave no usable answer\n")
    sys.exit(1)
def text(v):
    return v if isinstance(v, str) else None
try:
    d = json.loads(raw.decode("utf-8"))
except Exception:
    d = None
if not isinstance(d, dict):
    unusable()
if "error" in d and d["error"] is not None:
    e = d["error"]
    if isinstance(e, dict):
        code, hint = text(e.get("code")), text(e.get("hint"))
    else:
        code, hint = text(e), text(d.get("hint"))
        if hint is None:
            hint = text(d.get("message"))
    code = code if code is not None else "error"
    hint = hint if hint is not None else ""
    sys.stderr.buffer.write((json.dumps({"error": code, "hint": hint}, separators=(",", ":")) + "\n").encode("ascii"))
    if code in ("not_found", "ambiguous_workspace"):
        sys.exit(4)
    if code == "usage":
        sys.exit(2)
    if code in ("pane_unsupported", "pane_needs_person", "pane_needs_owner_or_admin", "not_connected", "admin_only", "wrong_credential", "invalid_token", "role_required", "forbidden", "owner_only"):
        sys.exit(3)
    sys.exit(1)
if as_json:
    sys.stdout.buffer.write(raw if raw.endswith(b"\n") else raw + b"\n")
    sys.exit(0)
def row(p):
    if not isinstance(p, dict) or text(p.get("provider")) is None:
        return None
    line = "%s: %s" % (p["provider"], "on" if p.get("pane") is True else "off")
    note = text(p.get("note"))
    if p.get("supported") is not True:
        line += " (not supported yet)"
    elif note:
        line += " (%s)" % note
    return line
def saved(name):
    out("%s: %s" % (name, "saved" if d.get("changed") is True else "nothing changed (already so)"))
if form == "list":
    rows = d.get("providers")
    if not isinstance(rows, list):
        unusable()
    for p in rows:
        line = row(p)
        if line is not None:
            out(line)
elif form in ("one", "provider"):
    line = row(d)
    if line is None:
        unusable()
    if form == "provider":
        saved(d["provider"])
    out(line)
else:
    ws = text(d.get("workspace"))
    if ws is None:
        unusable()
    provider = text(d.get("provider"))
    override = d.get("override")
    source = d.get("source")
    if source == "workspace":
        why = "this workspace"
    elif source == "provider":
        why = "inherit: the %s default" % provider if provider else "inherit"
    else:
        why = "not supported yet for %s" % (provider if provider else "this workspace'"'"'s agent")
        if override is True or override is False:
            why += "; this workspace says %s" % ("on" if override else "off")
    if form == "workspace-set":
        saved(ws)
    out("%s: %s (%s)" % (ws, "on" if d.get("effective") is True else "off", why))
' "$@"
}

# `k2 llm pane [<provider> [on|off]] [--json]`.
cmd_llm_pane() {
    local usage="llm pane [<provider> [on|off]] [--json]"
    if _wants_help "$@" || [ "${1:-}" = "help" ]; then _pane_llm_usage; return 0; fi
    local as_json=0 provider="" value="" extra=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1 ;;
            -*) _pane_usage_error "$usage" ;;
            *)
                if [ -z "$provider" ] && [ -n "$1" ]; then provider="$1"
                elif [ -n "$provider" ] && [ -z "$value" ] && [ -n "$1" ]; then value="$1"
                else extra=1
                fi ;;
        esac
        shift
    done
    [ -z "$extra" ] || _pane_usage_error "$usage"
    if [ -z "$provider" ]; then
        cli_request /cli/pane/support | _pane_read list "$as_json"
        return
    fi
    if [ -z "$value" ]; then
        cli_request /cli/pane/support "provider=$(urlencode "$provider")" | _pane_read one "$as_json"
        return
    fi
    case "$value" in on|off) ;; *) _pane_usage_error "$usage" ;; esac
    cli_request_post /cli/pane/provider "provider=$(urlencode "$provider")" "pane=$value" | _pane_read provider "$as_json"
}

# `k2 agent pane <workspace> [on|off|inherit] [--json]`.
cmd_agent_pane() {
    local usage="agent pane <workspace> [on|off|inherit] [--json]"
    if _wants_help "$@" || [ "${1:-}" = "help" ]; then _pane_agent_usage; return 0; fi
    local as_json=0 ws="" value="" extra=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1 ;;
            -*) _pane_usage_error "$usage" ;;
            *)
                if [ -z "$ws" ] && [ -n "$1" ]; then ws="$1"
                elif [ -n "$ws" ] && [ -z "$value" ] && [ -n "$1" ]; then value="$1"
                else extra=1
                fi ;;
        esac
        shift
    done
    [ -n "$ws" ] && [ -z "$extra" ] || _pane_usage_error "$usage"
    if [ -z "$value" ]; then
        cli_request /cli/pane/workspace "workspace=$(urlencode "$ws")" | _pane_read workspace "$as_json"
        return
    fi
    case "$value" in on|off|inherit) ;; *) _pane_usage_error "$usage" ;; esac
    cli_request_post /cli/pane/workspace "workspace=$(urlencode "$ws")" "pane=$value" | _pane_read workspace-set "$as_json"
}
