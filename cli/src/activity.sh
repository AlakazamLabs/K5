# ── Phase 2.1: Renames (feed→activity, roster→who) ────────────────────

cmd_activity() {
    # 0.47.7: one agent's activity, or every agent's (cmd_activity_agents);
    # with none of its words, the workspace's feed.
    local a
    for a in "$@"; do
        case "$a" in
            -h|--help) cmd_help_activity; return 0 ;;
            --agent|--all|--today|--since) cmd_activity_agents "$@"; return $? ;;
        esac
    done
    # 0.39.0f Phase 2.1: feed → activity (PRD A5).
    # Same endpoint; renamed at the CLI layer.
    cmd_feed "$@"
}

cmd_help_activity() {
    cat <<'EOF'
%include cli/text/help/activity.txt
EOF
}

# k2 activity --agent <name> | --all [--today | --since <time>]
# [--limit N] [--json]: all one agent did, or every agent, from the
# daemon's own records (GET /cli/agent-activity).
cmd_activity_agents() {
    local agent="" all=0 today=0 since="" limit="" as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1; shift ;;
            --all) all=1; shift ;;
            --today) today=1; shift ;;
            --agent|--since|--limit)
                [ $# -ge 2 ] && [ -n "$2" ] || { echo "Error: $1 needs a value (k2 activity --help)" >&2; exit 2; }
                case "$1" in
                    --agent) agent="$2" ;;
                    --since) since="$2" ;;
                    --limit) limit="$2" ;;
                esac
                shift 2 ;;
            -*) echo "Error: unknown flag '$1' (k2 activity --help)" >&2; exit 2 ;;
            *) limit="$1"; shift ;;
        esac
    done
    case "$limit" in *[!0-9]*) echo "Error: the limit is a number, got '$limit' (k2 activity --help)" >&2; exit 2 ;; esac
    [ "$all" = 1 ] && [ -n "$agent" ] && { echo "Error: --agent or --all, not both (k2 activity --help)" >&2; exit 2; }
    [ "$today" = 1 ] && [ -n "$since" ] && { echo "Error: --today or --since, not both (k2 activity --help)" >&2; exit 2; }
    [ "$today" = 1 ] && since=today
    local q=()
    [ -n "$agent" ] && q+=("agent=$(urlencode "$agent")")
    [ "$all" = 1 ] && q+=("all=1")
    [ -n "$since" ] && q+=("since=$(urlencode "$since")")
    [ -n "$limit" ] && q+=("limit=$limit")
    # An agent reads its own activity: a refusal is the answer, never asked
    # again with the owner token (_cli_badge_refused).
    local _K2_BADGE=""
    cli_request "/cli/agent-activity" ${q[@]+"${q[@]}"} | _activity_agents_read "$as_json"
}

# _activity_agents_read <1 for --json>: print the daemon's answer.
_activity_agents_read() {
    AA_JSON="$1" python3 -c '
import json, os, sys
raw = sys.stdin.read()
try:
    d = json.loads(raw)
except Exception:
    print("Error: daemon answered: %s" % raw[:300], file=sys.stderr); sys.exit(1)
err = d.get("error") if isinstance(d, dict) else None
if err:
    code = err.get("code", "") if isinstance(err, dict) else ""
    hint = err.get("hint", "") if isinstance(err, dict) else "%s (this list needs a K2 server of 0.47.7 or later)" % err
    print("Error: %s%s" % ((code + ": ") if code else "", hint), file=sys.stderr)
    sys.exit({"not_found": 4, "usage": 2, "forbidden": 3}.get(code, 1))
if not isinstance(d, dict):
    print("Error: daemon answered: %s" % raw[:300], file=sys.stderr); sys.exit(1)
if os.environ.get("AA_JSON") == "1":
    print(json.dumps(d, indent=2)); sys.exit(0)
def f(m, k):
    v = m.get(k) if isinstance(m, dict) else None
    return "" if v is None else str(v)
items = d.get("items")
rows = [m for m in (items if isinstance(items, list) else []) if isinstance(m, dict)]
for m in rows:
    who, s = f(m.get("agent"), "handle") or "?", m.get("session")
    kind, name = f(s, "kind"), f(s, "name")
    if kind == "sidecar" and name:
        who += "/" + name
    elif kind not in ("", "main", "unknown"):
        who += " (%s)" % (kind + " " + name).strip()
    line = "%s  %s  %s" % (f(m, "time"), who, f(m, "what"))
    target = f(m, "target")
    if target:
        line += "  " + ("to " + target if f(m, "kind") == "message" else target)
    if f(m, "state"):
        line += "  (%s)" % f(m, "state").replace("_", " ")
    if f(m, "for"):
        line += "  for %s" % f(m, "for")
    if f(m, "rights") == "owner":
        line += "  [with the owner\x27s rights]"
    print(line)
if not rows:
    print("Nothing recorded since %s." % f(d, "sinceTime") if f(d, "sinceTime") else "Nothing recorded.")
if d.get("more") is True:
    print("Older ones match too: --limit N (up to 500) or --since <time>.")
missing = d.get("unavailable")
if isinstance(missing, list) and "vault" in missing:
    print("The vault is not open, so what was done with its secrets is missing here.")
'
}
