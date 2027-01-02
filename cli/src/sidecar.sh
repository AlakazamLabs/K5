# ── k2 sidecar v1 (prd-k2-sidecar-cli-v1) ────────────────────────────
# The daemon owns the job (SC2): POST /cli/sidecar/new|stop, GET
# /cli/sidecar/list, POST /cli/agent-access/set. `sidecar` is an `id`
# tool (SC35): inside a K2 terminal the request carries this session's
# passport (per-cell socket first, else TCP with the scoped token), never
# the owner token.

_sidecar_usage() {
    cat <<'EOF'
%include cli/text/help/sidecar.txt
EOF
}

# _sidecar_send <GET|POST> <path> <json-body|query> — prints the body, then
# a last line with the HTTP status. Per-cell socket first (scoped Bearer),
# else TCP ($TOKEN, already the scoped token inside a cell for id tools).
#
# 0.46.15: the send-once rule of _compute_send. A POST goes again over TCP
# after the cell socket only when the socket took none of it: the connect
# failed (curl 7) or the daemon answered "not served on cell socket". Any
# other failure may have run it, so it is not sent again:
# _cli_send_unanswered says so and ends the command with 1. GETs keep the
# fallback.
#
# _K2_SEND_MAX_TIME (seconds, default 120): a caller whose route answers
# only when a long step ends (k2 sudo: a root command's own timeout) sets
# it for its own call.
_sidecar_send() {
    local method="$1" path="$2" payload="${3:-}"
    local sock out="" _K2_CFG="" rc=0 t0="$SECONDS"
    # The payload (an API key for `k2 llm tokens add-key`) and the token
    # both ride the curl config on stdin — never curl's argv.
    sock="$(_hook_sock)"
    if [ -n "$sock" ] && [ -S "$sock" ] && ! _cli_skip_uds && [ -n "${SCOPED_TOKEN:-}" ]; then
        _K2_CFG=""
        _k2_cfg_add header "Authorization: Bearer ${SCOPED_TOKEN}"
        if [ "$method" = "GET" ]; then
            if [ -n "$payload" ]; then
                _k2_cfg_add data "$payload"
            fi
            out="$(_k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost${path}" \
                --connect-timeout 5 --max-time "${_K2_SEND_MAX_TIME:-120}" \
                -w $'\n%{http_code}' 2>/dev/null)" || rc=$?
        else
            _k2_cfg_add data-raw "$payload"
            out="$(_k2_curl "$_K2_CFG" -s -X POST --unix-socket "$sock" "http://localhost${path}" \
                --connect-timeout 5 --max-time "${_K2_SEND_MAX_TIME:-120}" \
                -H "Content-Type: application/json" \
                -w $'\n%{http_code}' 2>/dev/null)" || rc=$?
        fi
        if [ "$rc" -eq 0 ] && [ -n "$out" ] && [[ "$out" != *"not served on cell socket"* ]] && [[ "$out" != *$'\n000' ]]; then
            printf '%s' "$out"
            return 0
        fi
        # Soft callers (_K2_NOANSWER_SOFT=1) get status 000 back instead.
        if [ "$method" != "GET" ] && [ "$rc" -ne 7 ] && [[ "$out" != *"not served on cell socket"* ]]; then
            _cli_send_unanswered "$path" "$t0" 0 $'\n000'
            return
        fi
    fi
    # TCP: in a session whose cell socket failed, the passport, never the
    # owner token from disk (_k2_sock_fallback_token).
    local _K2_TCP_TOKEN="${TOKEN:-}"
    _k2_sock_fallback_token "$sock" "$out"
    _K2_CFG=""
    if [ "$method" = "GET" ]; then
        _k2_cfg_auth "$_K2_TCP_TOKEN"
        if [ -n "$payload" ]; then
            _k2_cfg_add data "$payload"
        fi
        _k2_curl "$_K2_CFG" -s -G "${BASE_URL}${path}" \
            --connect-timeout 5 --max-time "${_K2_SEND_MAX_TIME:-120}" \
            -w $'\n%{http_code}' 2>/dev/null || true
    else
        _k2_cfg_add url "${BASE_URL}${path}"
        _k2_cfg_auth "$_K2_TCP_TOKEN"
        _k2_cfg_add data-raw "$payload"
        _k2_curl "$_K2_CFG" -s -X POST \
            --connect-timeout 5 --max-time "${_K2_SEND_MAX_TIME:-120}" \
            -H "Content-Type: application/json" \
            -w $'\n%{http_code}' 2>/dev/null || true
    fi
}

# Exit code for an HTTP status (k2 study errors; PRD §5.6).
_sidecar_exit_for() {
    case "$1" in
        200) echo 0 ;;
        400|413) echo 2 ;;
        403) echo 3 ;;
        404) echo 4 ;;
        *) echo 1 ;;
    esac
}

# `<body>\n<status>` → _SC_BODY / _SC_STATUS.
_sidecar_split() {
    local raw="${1:-}"
    _SC_STATUS="${raw##*$'\n'}"
    _SC_BODY="${raw%$'\n'*}"
    if [ "$_SC_STATUS" = "$raw" ]; then
        _SC_BODY=""
    fi
    [ -z "$_SC_STATUS" ] && _SC_STATUS="000"
    return 0
}

# Print a refusal (`code: hint`) to stderr and exit with its code.
_sidecar_fail() {
    local status="$1" body="$2"
    local line=""
    if [ -n "$body" ]; then
        line="$(printf '%s' "$body" | python3 -c '
import json, sys
raw = sys.stdin.read()
try:
    v = json.loads(raw)
except Exception:
    print("daemon_error: " + raw[:200]); sys.exit(0)
e = v.get("error") if isinstance(v, dict) else None
if isinstance(e, dict):
    print("%s: %s" % (e.get("code", "error"), e.get("hint", "")))
elif e:
    print("error: %s" % e)
else:
    print("error: unexpected response")
' 2>/dev/null)"
    fi
    [ -z "$line" ] && line="daemon_unreachable: no answer from the K2 daemon (status ${status:-none})"
    echo "$line" >&2
    # Permission cards on: the refusal's closing "Ask with: …" line.
    _permission_note "$body"
    exit "$(_sidecar_exit_for "$status")"
}

# Render one verb's `<body>\n<status>` answer, then exit.
_sidecar_render() {
    local verb="$1" as_json="${2:-0}"
    _sidecar_split "${3:-}"
    if [ "$_SC_STATUS" != "200" ]; then
        _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
    fi
    if [ "$as_json" = "1" ]; then
        printf '%s\n' "$_SC_BODY"
        exit 0
    fi
    case "$verb" in
        new)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print(v["address"])
what = "resumed" if v.get("resumed") else "opened"
brief = v.get("brief") or {}
extra = (" with brief %s (%d bytes)" % (brief.get("path"), brief.get("bytes", 0))) if brief else ""
wt = v.get("worktree") or {}
if wt:
    extra += " in %s on branch %s" % (wt.get("dir"), wt.get("branch"))
    if wt.get("base"):
        extra += " (from %s %s)" % (wt.get("base"), (wt.get("baseSha") or "")[:10])
sys.stderr.write("%s %s (%s)%s. Message it: k2 msg %s \"...\"\n" % (what, v["address"], v.get("harness"), extra, v["address"]))
if v.get("startedFresh"):
    why = {"profile_no_conversation": "%s does not resume past conversations" % v.get("harness"),
           "conversation_not_captured": "its earlier conversation was not captured",
           "conversation_missing": "its earlier conversation is gone"}
    r = v.get("freshReason")
    sys.stderr.write("started fresh %s (%s) \u2014 %s%s.\n" % (v["address"], v.get("harness"), why.get(r, r), "; brief re-sent" if brief else ""))
elif v.get("resumable") is False:
    sys.stderr.write("note: %s does not support resuming past conversations; stopping and reopening will start a fresh chat.\n" % v.get("harness"))
'
            ;;
        harnesses)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
rows = v.get("harnesses") or []
fmt = "%-16s %-24s %-9s %-9s %-6s %s"
if rows:
    print(fmt % ("ID", "NAME", "SOURCE", "INSTALLED", "RESUME", "LOCAL"))
else:
    print("(no harnesses)")
default = None
for r in rows:
    print(fmt % (r.get("id") or "-", (r.get("name") or "-")[:24], r.get("source") or "-", "yes" if r.get("installed") else "no", "yes" if r.get("resumable") else "no", "yes" if r.get("local") else "no"))
    if r.get("default"):
        default = r.get("id")
if default:
    print("default: %s" % default)
t = v.get("terminalOnly") or []
if t:
    print("terminal only (they open as tabs, not sidecars): %s" % ", ".join(t))
'
            ;;
        stop)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print(("stopped %s" % v["address"]) if v.get("stopped") else ("%s was already asleep" % v["address"]))
'
            ;;
        rename)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, os, sys
v = json.load(sys.stdin)
now = v.get("address") or "the chat"
new = os.environ.get("K2_SC_NEW", "").strip()
old = v.get("previousAddress")
if old:
    print("renamed %s to %s (shown as %s). Its old addresses still reach it." % (old, now, new))
else:
    print("%s is shown as %s now; its address is the same" % (now, new))
'
            ;;
        archive)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
if v.get("address"):
    print("archived %s. Its conversation stays: k2 sidecar new %s --harness <the same harness> resumes it." % (v["address"], v["address"].split("/")[-1]))
    sys.exit(0)
n = v.get("count", 0)
print("archived %d stopped sidecar%s%s" % (n, "" if n == 1 else "s", (": " + ", ".join(v.get("archived") or [])) if n else ""))
for s in v.get("skipped") or []:
    print("not archived %s: %s" % (s.get("address"), s.get("hint")))
'
            ;;
        list)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys, time
v = json.load(sys.stdin)
rows = v.get("sidecars", [])
print("%s: %d live of %d (cap %d); its agent may open sidecars: %s" % (v.get("workspace"), v.get("live", 0), len(rows), v.get("cap", 0), "on" if v.get("agentsCanManage") else "off"))
if not rows:
    print("(no sidecars)"); sys.exit(0)
fmt = "%-28s %-20s %-8s %-7s %-14s %-16s %s"
print(fmt % ("ADDRESS", "NAME", "HARNESS", "STATE", "BY", "SINCE", "TASK"))
for r in rows:
    since = r.get("lastSeenAt") or 0
    when = time.strftime("%Y-%m-%d %H:%M", time.localtime(since)) if since else "-"
    wt = r.get("worktree") or {}
    task = "-"
    if wt:
        task = "%s %s" % (r.get("taskState") or "-", wt.get("branch") or "")
        if wt.get("ahead"):
            task += " +%d" % wt.get("ahead")
        if wt.get("dirty"):
            task += " (uncommitted)"
    print(fmt % (r.get("address") or "-", (r.get("name") or "-")[:20], r.get("harness") or "-",
                 r.get("state") or "-", (r.get("createdBy") or "app")[:14], when, task))
w = v.get("worktrees") or {}
if w.get("open"):
    print("worktree sidecars: %d of %d (retire one to free a slot)" % (w.get("open", 0), w.get("cap", 0)))
'
            ;;
        access)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("Let this agent manage its sidecars: %s for %s" % ("on" if v.get("agentsCanManage") else "off", v.get("workspace")))
'
            ;;
        interrupt)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
if v.get("interrupted"):
    print("interrupted %s (sent %s); it keeps running" % (v["address"], v.get("key")))
else:
    print("%s is asleep; nothing to interrupt" % v["address"])
'
            ;;
        review)
            _sidecar_print_review "$_SC_BODY"
            ;;
        land)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
n = v.get("count", 0)
print("landed %d commit%s from %s on %s (%s..%s)" % (n, "" if n == 1 else "s", v["address"], v.get("onto"), (v.get("from") or "")[:10], (v.get("to") or "")[:10]))
r = v.get("retired")
e = v.get("retireError")
if isinstance(r, dict):
    print("retired %s: worktree in the Trash%s" % (v["address"], ", branch deleted" if r.get("branchDeleted") else ""))
elif isinstance(e, dict):
    print("not retired: %s: %s" % (e.get("code"), e.get("hint")))
    print("retire it later: k2 sidecar retire %s" % v["address"])
'
            ;;
        retire)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("retired %s (%s): worktree in the Trash%s" % (v["address"], v.get("how"), ", branch deleted" if v.get("branchDeleted") else ", branch kept"))
dc = v.get("discardedCommits") or []
if dc:
    print("discarded %d commit(s); until git cleans up, git branch <name> %s brings them back" % (len(dc), dc[-1]["sha"][:10]))
'
            ;;
    esac
    exit 0
}

# Print a review answer (commits, files, uncommitted files, land or why not).
_sidecar_print_review() {
    printf '%s' "$1" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("%s  %s in %s  (%s)" % (v["address"], v.get("branch"), v.get("dir"), v.get("taskState")))
if v.get("retiredAt"):
    print("retired (%s); nothing to land" % v.get("retiredHow")); sys.exit(0)
commits = v.get("commits") or []
print("%d commit%s to land on %s (at %s):" % (len(commits), "" if len(commits) == 1 else "s", v.get("onto"), (v.get("ontoHead") or "-")[:10]))
for c in commits:
    print("  %s %s%s" % (c["sha"][:10], c.get("subject", ""), "  (merge)" if c.get("merge") else ""))
files = v.get("files") or []
if files:
    print("files:")
    for f in files:
        print("  %s %s" % (f.get("status"), f.get("path")))
dirty = v.get("dirty") or []
if dirty:
    print("uncommitted in the worktree (never landed): %s" % ", ".join(dirty))
why = {
    "wrong_branch": "the main checkout is on %s, not %s" % (v.get("mainBranch"), v.get("onto")),
    "main_has_uncommitted_changes": "the main checkout has uncommitted changes: %s" % ", ".join(v.get("mainDirty") or []),
    "operation_in_progress": "a merge, rebase or cherry-pick is in progress in the main checkout",
    "has_merge": "a merge commit is in range; rebase the branch first",
    "already_landed": "every commit is already on %s" % v.get("onto"),
    "stale": "the base or the branch is gone",
}
b = v.get("blocked")
print("land: ready (tip %s)" % (v.get("tip") or "")[:10] if not b else "land: not now (%s): %s" % (b, why.get(b, b)))
'
}

cmd_sidecar_new() {
    local name="" harness="" brief_file="" brief_text="" have_text=0 workspace="" model="" as_json=0
    local worktree=0 base=""
    while [ $# -gt 0 ]; do
        case "$1" in
            --worktree)
                worktree=1; shift
                # `--worktree <name>` names the sidecar too.
                if [ -z "$name" ] && [ $# -gt 0 ] && [[ "$1" != -* ]]; then
                    name="$1"; shift
                fi
                ;;
            --base) _need_value "$@"; base="${2:-}"; shift 2 ;;
            --harness) _need_value "$@"; harness="${2:-}"; shift 2 ;;
            --brief) _need_value "$@"; brief_file="${2:-}"; shift 2 ;;
            --brief-text) _need_value "$@"; brief_text="${2:-}"; have_text=1; shift 2 ;;
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --model) _need_value "$@"; model="${2:-}"; shift 2 ;;
            --json) as_json=1; shift ;;
            --) shift; break ;;
            -*) echo "usage: unknown flag '$1' (k2 sidecar --help)" >&2; exit 2 ;;
            *)
                if [ -z "$name" ]; then
                    name="$1"
                else
                    echo "usage: one name only; quote names with spaces (k2 sidecar --help)" >&2
                    exit 2
                fi
                shift ;;
        esac
    done
    if [ -z "$name" ] || [ -z "$harness" ]; then
        echo "usage: k2 sidecar new <name> --harness <preset> [--brief <file>|-] [--brief-text \"…\"] [--worktree [--base <ref>]]" >&2
        exit 2
    fi
    if [ -n "$base" ] && [ "$worktree" != "1" ]; then
        echo "usage: --base goes with --worktree (k2 sidecar --help)" >&2
        exit 2
    fi
    if [ -n "$brief_file" ] && [ "$have_text" = "1" ]; then
        echo "usage: pass --brief or --brief-text, not both" >&2
        exit 2
    fi
    local brief_src=""
    if [ -n "$brief_file" ]; then
        if [ "$brief_file" = "-" ]; then
            brief_src="$(mktemp -t k2-sidecar-brief-XXXXXX)"
            cat > "$brief_src"
        elif [ -f "$brief_file" ]; then
            brief_src="$brief_file"
        else
            echo "usage: brief file not found: $brief_file" >&2
            exit 2
        fi
    fi
    [ -z "$workspace" ] && workspace="$PROJECT"
    local body rc=0
    body="$(K2_SC_NAME="$name" K2_SC_HARNESS="$harness" K2_SC_WS="$workspace" K2_SC_MODEL="$model" \
        K2_SC_WORKTREE="$worktree" K2_SC_BASE="$base" \
        K2_SC_BRIEF_FILE="$brief_src" K2_SC_BRIEF_TEXT="$brief_text" K2_SC_HAVE_TEXT="$have_text" python3 -c '
import json, os, sys
b = {"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"],
     "harness": os.environ["K2_SC_HARNESS"]}
if os.environ.get("K2_SC_MODEL"):
    b["model"] = os.environ["K2_SC_MODEL"]
if os.environ.get("K2_SC_WORKTREE") == "1":
    b["worktree"] = True
    if os.environ.get("K2_SC_BASE"):
        b["base"] = os.environ["K2_SC_BASE"]
path = os.environ.get("K2_SC_BRIEF_FILE")
if path:
    raw = open(path, "rb").read()
    try:
        b["brief"] = raw.decode("utf-8")
    except UnicodeDecodeError:
        sys.stderr.write("brief_not_text: the brief is not UTF-8 text\n"); sys.exit(2)
elif os.environ.get("K2_SC_HAVE_TEXT") == "1":
    b["brief"] = os.environ.get("K2_SC_BRIEF_TEXT", "")
print(json.dumps(b))
')" || rc=$?
    [ "$brief_file" = "-" ] && rm -f "$brief_src"
    [ "$rc" -ne 0 ] && exit 2
    local raw
    raw="$(_sidecar_send POST /cli/sidecar/new "$body")" || true
    _sidecar_render new "$as_json" "$raw"
}

cmd_sidecar_list() {
    local workspace="" as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --json) as_json=1; shift ;;
            *) echo "usage: k2 sidecar list [--workspace <ws>] [--json]" >&2; exit 2 ;;
        esac
    done
    [ -z "$workspace" ] && workspace="$PROJECT"
    local raw
    raw="$(_sidecar_send GET /cli/sidecar/list "workspace=$(urlencode "$workspace")")" || true
    _sidecar_render list "$as_json" "$raw"
}

# k2 sidecar harnesses: every --harness id sidecar new takes here now
# (GET /cli/sidecar/harnesses), and the tools that stay terminal tabs.
cmd_sidecar_harnesses() {
    local workspace="" as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --json) as_json=1; shift ;;
            *) echo "usage: k2 sidecar harnesses [--workspace <ws>] [--json]" >&2; exit 2 ;;
        esac
    done
    [ -z "$workspace" ] && workspace="$PROJECT"
    local raw
    raw="$(_sidecar_send GET /cli/sidecar/harnesses "workspace=$(urlencode "$workspace")")" || true
    _sidecar_render harnesses "$as_json" "$raw"
}

cmd_sidecar_archive() {
    local usage="usage: k2 sidecar archive <name>|--all-stopped [--workspace <ws>] [--json]"
    local name="" workspace="" all=0 as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --all-stopped) all=1; shift ;;
            --json) as_json=1; shift ;;
            -*) echo "usage: unknown flag '$1' (k2 sidecar --help)" >&2; exit 2 ;;
            *)
                if [ -z "$name" ]; then
                    name="$1"
                else
                    echo "$usage" >&2
                    exit 2
                fi
                shift ;;
        esac
    done
    if { [ -z "$name" ] && [ "$all" = 0 ]; } || { [ -n "$name" ] && [ "$all" = 1 ]; }; then
        echo "$usage" >&2
        exit 2
    fi
    [ -z "$workspace" ] && workspace="$PROJECT"
    local body
    body="$(K2_SC_NAME="$name" K2_SC_WS="$workspace" K2_SC_ALL="$all" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"], "allStopped": os.environ["K2_SC_ALL"] == "1"}))
')"
    local raw
    raw="$(_sidecar_send POST /cli/sidecar/archive "$body")" || true
    _sidecar_render archive "$as_json" "$raw"
}

cmd_sidecar_stop() {
    local name="" workspace="" force=0 as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --force) force=1; shift ;;
            --json) as_json=1; shift ;;
            -*) echo "usage: unknown flag '$1' (k2 sidecar --help)" >&2; exit 2 ;;
            *)
                if [ -z "$name" ]; then
                    name="$1"
                else
                    echo "usage: k2 sidecar stop <name> [--workspace <ws>] [--force] [--json]" >&2
                    exit 2
                fi
                shift ;;
        esac
    done
    if [ -z "$name" ]; then
        echo "usage: k2 sidecar stop <name> [--workspace <ws>] [--force] [--json]" >&2
        exit 2
    fi
    [ -z "$workspace" ] && workspace="$PROJECT"
    local body
    body="$(K2_SC_NAME="$name" K2_SC_WS="$workspace" K2_SC_FORCE="$force" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"],
                  "force": os.environ["K2_SC_FORCE"] == "1"}))
')"
    local raw
    raw="$(_sidecar_send POST /cli/sidecar/stop "$body")" || true
    _sidecar_render stop "$as_json" "$raw"
}

# k2 sidecar rename <old> <new> (k2 sessions rename is the same): a chat's
# address and tab label change while it runs; its process is not touched.
# GET /cli/sessions/roster names the chat's conversation and the workspace's
# folder, POST /cli/chat/rename (the app's own rename) changes it and keeps
# every earlier address. The new name follows the rules of `sidecar new`.
cmd_sidecar_rename() {
    local usage="usage: k2 sidecar rename <name>|<number> <new-name> [--workspace <ws>] [--json]"
    local name="" new="" workspace="" as_json=0 n=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --json) as_json=1; shift ;;
            -*) echo "usage: unknown flag '$1' (k2 sidecar --help)" >&2; exit 2 ;;
            *)
                n=$((n + 1))
                case "$n" in
                    1) name="$1" ;;
                    2) new="$1" ;;
                    *) echo "$usage (a name with spaces goes in quotes)" >&2; exit 2 ;;
                esac
                shift ;;
        esac
    done
    if [ "$n" -ne 2 ] || [ -z "$name" ]; then
        echo "$usage" >&2
        exit 2
    fi
    [ -z "$workspace" ] && workspace="$PROJECT"
    local raw plan rc=0
    raw="$(_sidecar_send GET /cli/sessions/roster "workspace=$(urlencode "$workspace")&all=1")" || true
    _sidecar_split "$raw"
    [ "$_SC_STATUS" = "200" ] || _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
    # The chat, matched as stop matches it (or by its full id), and the new
    # name checked: the request's body, or the refusal and its exit code.
    plan="$(printf '%s' "$_SC_BODY" | K2_SC_NAME="$name" K2_SC_NEW="$new" python3 -c '
import json, os, re, sys
v = json.load(sys.stdin)
w = v.get("workspace") or {}
ws = (w.get("handle") or "").strip()
def no(code, text):
    sys.stderr.write(text + "\n"); sys.exit(code)
def slug(s):
    return "-".join(s.strip().lower().split())
tok = os.environ["K2_SC_NAME"].strip()
ids = tok
if "/" in tok:
    head, _, rest = tok.partition("/")
    if slug(head) == ws.lower():
        tok = rest
tok = slug(tok)
if tok in ("main", "primary") or (ws and tok == ws.lower()):
    no(2, "not renamed: that is the workspace\u0027s Primary; its address is the workspace\u0027s own (%s)" % (ws or "?"))
row = None
for r in v.get("sessions") or []:
    if r.get("role") not in ("sidecar", "worktree", "chat"):
        continue
    if tok == (r.get("handle") or "").lower() or ids in (r.get("conversationId"), r.get("sessionId")):
        row = r
        break
if row is None or not (row.get("conversationId") or row.get("paneGroupId")):
    no(4, "no_such_sidecar: no chat %s in %s (k2 sessions --all shows the names they have now); nothing was renamed" % (os.environ["K2_SC_NAME"], ws or "this workspace"))
new = os.environ["K2_SC_NEW"].strip()
want = slug(new)
if not new:
    no(2, "bad_name: give it a name")
if len(new) > 40:
    no(2, "bad_name: names are at most 40 characters")
if re.fullmatch(r"[0-9]+", want):
    no(2, "bad_name: a name made only of digits would hide a numbered sidecar; add a letter")
if not re.fullmatch(r"[a-z0-9]+(-[a-z0-9]+)*", want):
    no(2, "bad_name: %s is not a clean address; use letters, digits and single hyphens" % json.dumps(new, ensure_ascii=False))
if want in ("main", "primary"):
    no(2, "bad_name: %s means the workspace\u0027s Primary; pick another name" % want)
if want == ws.lower():
    no(2, "bad_name: %s is the workspace\u0027s own address; pick another name" % want)
print(json.dumps({"provider": row.get("cli") or "", "session_id": row.get("conversationId") or row.get("paneGroupId"),
                  "custom_name": new, "project_path": w.get("path") or ""}))
')" || rc=$?
    [ "$rc" -eq 0 ] || exit "$rc"
    raw="$(_sidecar_send POST /cli/chat/rename "$plan")" || true
    K2_SC_NEW="$new" _sidecar_render rename "$as_json" "$raw"
}

# The words a restarted sidecar is woken with (one line, no answer needed).
_SIDECAR_RESTART_TEXT="Your terminal was restarted; this is the same chat. No answer needed."

# k2 sidecar restart <name|number>: stop the sidecar's terminal
# (POST /cli/sidecar/stop, its refusals and exit codes) and wake it in the
# same chat with one short message (the k2 msg path, which wakes a
# sleeping sidecar). A sleeping one is only woken. Never leaves it asleep
# without saying so: a wake that fails exits 1 and names the command.
cmd_sidecar_restart() {
    local usage="usage: k2 sidecar restart <name>|<number> [--workspace <ws>] [--force] [--json]"
    local name="" workspace="" force=0 as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            --force) force=1; shift ;;
            --json) as_json=1; shift ;;
            -*) echo "usage: unknown flag '$1' (k2 sidecar --help)" >&2; exit 2 ;;
            *)
                if [ -z "$name" ]; then
                    name="$1"
                else
                    echo "$usage" >&2
                    exit 2
                fi
                shift ;;
        esac
    done
    if [ -z "$name" ]; then
        echo "$usage" >&2
        exit 2
    fi
    [ -z "$workspace" ] && workspace="$PROJECT"
    # The sidecar as the list has it, matched as stop matches it: a leading
    # "<workspace>/" of this workspace comes off, blanks become "-", and the
    # handle (or address) is compared; a number is only ever a number.
    local raw row
    raw="$(_sidecar_send GET /cli/sidecar/list "workspace=$(urlencode "$workspace")")" || true
    _sidecar_split "$raw"
    [ "$_SC_STATUS" = "200" ] || _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
    row="$(printf '%s' "$_SC_BODY" | K2_SC_NAME="$name" python3 -c '
import json, os, re, sys
v = json.load(sys.stdin)
ws = (v.get("workspace") or "").strip()
tok = os.environ["K2_SC_NAME"].strip()
if "/" in tok:
    head, _, rest = tok.partition("/")
    if head.strip().lower() == ws.lower():
        tok = rest
tok = re.sub(r"\s+", "-", tok.strip()).lower()
def out(*f):
    print("\x1f".join(f)); sys.exit(0)
if tok in ("main", "primary") or (ws and tok == ws.lower()):
    out("main", ws, "", "", "")
for r in v.get("sidecars") or []:
    addr = r.get("address") or ""
    handle = (r.get("handle") or addr.rpartition("/")[2]).lower()
    if tok == handle or tok == addr.lower():
        res = r.get("resumable")
        out("found", addr, r.get("harness") or "", handle, "" if res is None else ("yes" if res else "no"),
            r.get("sessionId") or "", r.get("conversationId") or "")
out("none", ws, "", "", "")
')" || row=$'none\x1f\x1f\x1f\x1f'
    local kind addr harness handle resumes row_sid row_cid
    IFS=$'\x1f' read -r kind addr harness handle resumes row_sid row_cid <<<"$row"
    local wsflag=""
    [ -n "$workspace" ] && [ "$workspace" != "$PROJECT" ] && wsflag=" --workspace $(printf '%q' "$workspace")"
    if [ "$kind" = "main" ]; then
        echo "not restarted: $name is the workspace's Primary, not a sidecar. Restart it with: k2 agent restart ${addr:-<name>}" >&2
        exit 2
    fi
    if [ "$kind" != "found" ]; then
        echo "no_such_sidecar: no sidecar $name in ${addr:-this workspace} (k2 sidecar list${wsflag}); nothing was stopped" >&2
        exit 4
    fi
    # A sidecar can't restart itself: its own stop would end this command
    # before the wake. Which one this is, by its ids: its terminal's (always
    # in the environment), or its conversation's. The name there is the one it
    # started with, and a rename doesn't reach it, so the name counts only
    # when a terminal's id is missing.
    local my_cell="" my_side="" my_prim="" my_pane="" my_sid="" itself=0
    _envn_into my_cell CELL
    _envn_into my_side SIDECAR_NAME
    _envn_into my_prim PRIMARY
    _envn_into my_pane PANE_ID
    _envn_into my_sid SESSION_ID
    if [ -n "$row_sid" ] && { [ "$my_pane" = "$row_sid" ] || [ "$my_sid" = "$row_sid" ]; }; then
        itself=1
    elif [ -n "$row_cid" ] && [ "$my_sid" = "$row_cid" ]; then
        itself=1
    elif [ "$my_cell" = "sidecar" ] && [ -n "$my_side" ] && { [ -z "$my_pane" ] || [ -z "$row_sid" ]; } \
        && [ "$(printf '%s' "$my_side" | tr '[:upper:]' '[:lower:]' | tr ' ' '-')" = "$handle" ] \
        && { [ -z "$my_prim" ] || [ "$(printf '%s' "$my_prim" | tr '[:upper:]' '[:lower:]')" = "$(printf '%s' "${addr%%/*}" | tr '[:upper:]' '[:lower:]')" ]; }; then
        itself=1
    fi
    if [ "$itself" = 1 ]; then
        echo "not restarted: a sidecar can't restart itself (its stop would end this command before the wake). Ask the agent that opened it, or a person, to run: k2 sidecar restart $addr" >&2
        exit 2
    fi
    # Whether its harness resumes its conversation: the list's own answer
    # (worked out for that sidecar's saved harness); an older server that
    # doesn't send it is asked through the harness list.
    if [ -z "$resumes" ] && [ -n "$harness" ]; then
        resumes="unknown"
        raw="$(_sidecar_send GET /cli/sidecar/harnesses "workspace=$(urlencode "$workspace")")" || true
        _sidecar_split "$raw"
        if [ "$_SC_STATUS" = "200" ]; then
            resumes="$(printf '%s' "$_SC_BODY" | K2_SC_H="$harness" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
for r in v.get("harnesses") or []:
    if r.get("id") == os.environ["K2_SC_H"]:
        print("yes" if r.get("resumable") else "no"); sys.exit(0)
print("unknown")
' 2>/dev/null)" || resumes="unknown"
        fi
    fi
    [ -z "$resumes" ] && resumes="unknown"
    if [ "$resumes" = "no" ]; then
        echo "not restarted: $addr runs ${harness:-a harness} that can't resume its conversation, so a restart would start a fresh chat. If that is what you want: k2 sidecar stop $handle${wsflag}, then k2 sidecar new $handle --harness ${harness:-<harness>}${wsflag}" >&2
        exit 1
    fi
    # 1. Stop the sidecar the list named (a refusal ends here, with its
    # code; nothing is woken).
    local body stopped saddr
    body="$(K2_SC_NAME="$handle" K2_SC_WS="$workspace" K2_SC_FORCE="$force" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"],
                  "force": os.environ["K2_SC_FORCE"] == "1"}))
')"
    raw="$(_sidecar_send POST /cli/sidecar/stop "$body")" || true
    _sidecar_split "$raw"
    [ "$_SC_STATUS" = "200" ] || _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
    IFS=$'\x1f' read -r saddr stopped < <(printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("%s\x1f%s" % (v.get("address") or "", "1" if v.get("stopped") else "0"))
')
    [ -n "$saddr" ] && addr="$saddr"
    # 2. Wake it in the same chat: one short message, the k2 msg path, with
    # time for a slow start.
    local wake_out wake_rc=0 outcome reason state
    wake_out="$(_K2_POST_MAX_TIME=120 cmd_msg -- "$addr" "$_SIDECAR_RESTART_TEXT" 2>/dev/null)" || wake_rc=$?
    IFS=$'\x1f' read -r outcome state reason < <(printf '%s' "$wake_out" | python3 -c '
import json, sys
d = None
for line in reversed(sys.stdin.read().splitlines()):
    line = line.strip()
    if line.startswith("{"):
        try:
            d = json.loads(line); break
        except ValueError:
            pass
if not isinstance(d, dict):
    print("noanswer\x1f\x1f"); sys.exit(0)
st = d.get("state") or ""
e = d.get("error")
why = ("%s: %s" % (e.get("code", "error"), e.get("hint", ""))) if isinstance(e, dict) else (str(e) if e else (d.get("state_reason") or ""))
if d.get("success") is True:
    if st in ("queued", "starting", "waiting_in_turn", "held_at_prompt") or d.get("woke") is False:
        print("held\x1f%s\x1f%s" % (st or "not yet woken", d.get("state_reason") or ""))
    else:
        print("woke\x1f%s\x1f" % st)
else:
    print("failed\x1f%s\x1f%s" % (st, why or "the wake was refused"))
' 2>/dev/null || printf 'noanswer\x1f\x1f\n')
    [ "$wake_rc" -ne 0 ] && [ "$outcome" = "woke" ] && outcome="failed"
    local note="" woke=0 ok=1 line=""
    [ "$resumes" = "unknown" ] && note="could not tell whether its harness resumes its conversation; if it started a fresh chat, its earlier one is in k2 sessions --past"
    local done_words
    if [ "$stopped" = "1" ]; then done_words="stopped $addr"; else done_words="$addr was asleep"; fi
    local wake_cmd="k2 msg -- $addr \"$_SIDECAR_RESTART_TEXT\""
    case "$outcome" in
        woke)
            woke=1
            if [ "$stopped" = "1" ]; then line="restarted $addr: a fresh terminal in the same chat"; else line="woke $addr (it was asleep): the same chat"; fi ;;
        held)
            line="$done_words; it is starting (the wake message is held: ${state}${reason:+, $reason})" ;;
        noanswer)
            ok=0; line="$done_words; the wake got no answer yet, so it may still be starting. Check with: k2 sidecar list${wsflag}; if it stays asleep, wake it with: $wake_cmd" ;;
        *)
            ok=0; line="$done_words, but it did not wake (${reason}): it is asleep now. Wake it with: $wake_cmd" ;;
    esac
    if [ "$as_json" = "1" ]; then
        K2_SC_ADDR="$addr" K2_SC_STOPPED="$stopped" K2_SC_WOKE="$woke" K2_SC_OK="$ok" K2_SC_OUTCOME="$outcome" K2_SC_STATE="$state" K2_SC_REASON="$reason" K2_SC_NOTE="$note" python3 -c '
import json, os
e = os.environ
v = {"ok": e["K2_SC_OK"] == "1", "address": e["K2_SC_ADDR"], "stopped": e["K2_SC_STOPPED"] == "1", "woke": e["K2_SC_WOKE"] == "1"}
if e["K2_SC_OUTCOME"] != "woke":
    v["wake"] = e["K2_SC_OUTCOME"]
    if e.get("K2_SC_STATE"):
        v["state"] = e["K2_SC_STATE"]
    if e.get("K2_SC_REASON"):
        v["reason"] = e["K2_SC_REASON"]
if e.get("K2_SC_NOTE"):
    v["note"] = e["K2_SC_NOTE"]
print(json.dumps(v))
'
        [ "$ok" = "1" ] || echo "$line" >&2
    elif [ "$ok" = "1" ]; then
        echo "$line"
    else
        echo "$line" >&2
    fi
    [ -n "$note" ] && [ "$as_json" != "1" ] && echo "note: $note" >&2
    [ "$ok" = "1" ] || exit 1
    exit 0
}

# One `<name>` plus flags for the Workbench verbs. Sets _SCW_NAME,
# _SCW_WS, _SCW_JSON, _SCW_YES and the verb's own flags in _SCW_FLAGS.
_sidecar_name_args() {
    local usage="$1"; shift
    _SCW_NAME="" _SCW_WS="" _SCW_JSON=0 _SCW_YES=0 _SCW_FLAGS=" "
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; _SCW_WS="${2:-}"; shift 2 ;;
            --json) _SCW_JSON=1; shift ;;
            --yes|-y) _SCW_YES=1; shift ;;
            --keep|--discard|--keep-branch) _SCW_FLAGS="${_SCW_FLAGS}$1 "; shift ;;
            -*) echo "usage: unknown flag '$1' ($usage)" >&2; exit 2 ;;
            *)
                if [ -z "$_SCW_NAME" ]; then
                    _SCW_NAME="$1"
                else
                    echo "usage: $usage" >&2
                    exit 2
                fi
                shift ;;
        esac
    done
    if [ -z "$_SCW_NAME" ]; then
        echo "usage: $usage" >&2
        exit 2
    fi
    [ -z "$_SCW_WS" ] && _SCW_WS="$PROJECT"
    return 0
}

_sidecar_flag() {
    case "$_SCW_FLAGS" in *" $1 "*) return 0 ;; esac
    return 1
}

# Ask a person y/N on the terminal (land, retire --discard). --yes skips it;
# without a terminal and without --yes, nothing happens.
_sidecar_confirm() {
    local question="$1"
    [ "$_SCW_YES" = "1" ] && return 0
    if ! { [ -t 0 ] && [ -t 2 ]; }; then
        echo "not done: no terminal to ask on; read the above, then run it again with --yes" >&2
        exit 2
    fi
    local ans=""
    printf '%s [y/N] ' "$question" >&2
    read -r ans || ans=""
    case "$ans" in y|Y|yes|YES) return 0 ;; esac
    echo "not done" >&2
    exit 1
}

cmd_sidecar_interrupt() {
    _sidecar_name_args "k2 sidecar interrupt <name> [--workspace <ws>] [--json]" "$@"
    local body raw
    body="$(K2_SC_NAME="$_SCW_NAME" K2_SC_WS="$_SCW_WS" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"]}))
')"
    raw="$(_sidecar_send POST /cli/sidecar/interrupt "$body")" || true
    _sidecar_render interrupt "$_SCW_JSON" "$raw"
}

cmd_sidecar_review() {
    _sidecar_name_args "k2 sidecar review <name> [--workspace <ws>] [--json]" "$@"
    local raw
    raw="$(_sidecar_send GET /cli/sidecar/review "workspace=$(urlencode "$_SCW_WS")&name=$(urlencode "$_SCW_NAME")")" || true
    _sidecar_render review "$_SCW_JSON" "$raw"
}

cmd_sidecar_land() {
    _sidecar_name_args "k2 sidecar land <name> [--keep] [--yes] [--workspace <ws>] [--json]" "$@"
    local raw tip onto blocked body
    raw="$(_sidecar_send GET /cli/sidecar/review "workspace=$(urlencode "$_SCW_WS")&name=$(urlencode "$_SCW_NAME")")" || true
    _sidecar_split "$raw"
    [ "$_SC_STATUS" = "200" ] || _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
    # What lands, shown before anything changes (stderr with --json).
    if [ "$_SCW_JSON" = "1" ]; then
        _sidecar_print_review "$_SC_BODY" >&2
    else
        _sidecar_print_review "$_SC_BODY"
    fi
    read -r tip onto blocked < <(printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print(v.get("tip") or "-", v.get("ontoHead") or "-", v.get("blocked") or "-")
')
    if [ "$blocked" = "already_landed" ] || [ "$blocked" = "sidecar_retired" ]; then
        echo "nothing to land" >&2
        exit 1
    fi
    _sidecar_confirm "Land these on the base now?"
    body="$(K2_SC_NAME="$_SCW_NAME" K2_SC_WS="$_SCW_WS" K2_SC_TIP="$tip" K2_SC_ONTO="$onto" \
        K2_SC_KEEP="$(_sidecar_flag --keep && echo 1 || echo 0)" python3 -c '
import json, os
b = {"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"], "expectTip": os.environ["K2_SC_TIP"],
     "retire": os.environ["K2_SC_KEEP"] != "1"}
if os.environ["K2_SC_ONTO"] != "-":
    b["expectOnto"] = os.environ["K2_SC_ONTO"]
print(json.dumps(b))
')"
    raw="$(_sidecar_send POST /cli/sidecar/land "$body")" || true
    _sidecar_render land "$_SCW_JSON" "$raw"
}

cmd_sidecar_retire() {
    _sidecar_name_args "k2 sidecar retire <name> [--discard] [--keep-branch] [--yes] [--workspace <ws>] [--json]" "$@"
    local discard=0 keep=0 body raw
    _sidecar_flag --discard && discard=1
    _sidecar_flag --keep-branch && keep=1
    if [ "$discard" = "1" ]; then
        raw="$(_sidecar_send GET /cli/sidecar/review "workspace=$(urlencode "$_SCW_WS")&name=$(urlencode "$_SCW_NAME")")" || true
        _sidecar_split "$raw"
        [ "$_SC_STATUS" = "200" ] || _sidecar_fail "$_SC_STATUS" "$_SC_BODY"
        _sidecar_print_review "$_SC_BODY" >&2
        _sidecar_confirm "Discard this work (commits deleted with the branch, files to the Trash)?"
    fi
    body="$(K2_SC_NAME="$_SCW_NAME" K2_SC_WS="$_SCW_WS" K2_SC_DISCARD="$discard" K2_SC_KEEP="$keep" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "name": os.environ["K2_SC_NAME"],
                  "discard": os.environ["K2_SC_DISCARD"] == "1", "keepBranch": os.environ["K2_SC_KEEP"] == "1"}))
')"
    raw="$(_sidecar_send POST /cli/sidecar/retire "$body")" || true
    _sidecar_render retire "$_SCW_JSON" "$raw"
}

cmd_sidecar_access() {
    local action="${1:-}" workspace=""
    shift 2>/dev/null || true
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; workspace="${2:-}"; shift 2 ;;
            *) echo "usage: k2 sidecar access on|off|status [--workspace <ws>]" >&2; exit 2 ;;
        esac
    done
    [ -z "$workspace" ] && workspace="$PROJECT"
    local raw
    case "$action" in
        on|off)
            local body
            body="$(K2_SC_WS="$workspace" K2_SC_ON="$action" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_SC_WS"], "toggle": "agents_manage",
                  "value": os.environ["K2_SC_ON"] == "on"}))
')"
            raw="$(_sidecar_send POST /cli/agent-access/set "$body")" || true
            _sidecar_render access 0 "$raw"
            ;;
        status)
            raw="$(_sidecar_send GET /cli/sidecar/list "workspace=$(urlencode "$workspace")")" || true
            _sidecar_render access 0 "$raw"
            ;;
        *)
            echo "usage: k2 sidecar access on|off|status [--workspace <ws>]" >&2
            exit 2
            ;;
    esac
}

cmd_sidecar() {
    local sub="${1:-}"
    case "$sub" in
        ""|help|--help|-h) _sidecar_usage; return 0 ;;
    esac
    shift
    if _wants_help "$@"; then
        _sidecar_usage
        return 0
    fi
    case "$sub" in
        new) cmd_sidecar_new "$@" ;;
        list|ls) cmd_sidecar_list "$@" ;;
        harnesses) cmd_sidecar_harnesses "$@" ;;
        stop) cmd_sidecar_stop "$@" ;;
        restart) cmd_sidecar_restart "$@" ;;
        rename) cmd_sidecar_rename "$@" ;;
        archive) cmd_sidecar_archive "$@" ;;
        access) cmd_sidecar_access "$@" ;;
        interrupt) cmd_sidecar_interrupt "$@" ;;
        review) cmd_sidecar_review "$@" ;;
        land) cmd_sidecar_land "$@" ;;
        retire) cmd_sidecar_retire "$@" ;;
        *)
            echo "usage: unknown sidecar verb '$sub' (new|list|harnesses|stop|restart|rename|archive|interrupt|review|land|retire|access — k2 sidecar --help)" >&2
            exit 2
            ;;
    esac
}

