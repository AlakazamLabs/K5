# BEGIN_CLI_MODEL
# `k2 model list | find | draft | test | add | remove | show` (0.47.7): the AI
# models on this server, and an agent's way from a draft to a person's yes.
# The daemon reads the words (`model_words`) and answers with the text to
# print and the code to end with, so this hands them over as typed:
#   POST /cli/models/run {args, cwd, file?}
#        -> {ok, text, exit?, wait?, …} | {error{code, hint}, exit}
# `--from <path>` (a path with a / or ending in .json) is read here and its
# text sent. `wait` is a test that still runs: ask again with ["_wait", …] and
# print each new part.
# An `id` tool and locked: inside a K2 terminal it sends the session's
# passport, never the owner token, so an agent drafts as itself and adding
# is its person's card.
# Exit: 0 done (an agent's add: the card is up) · 1 it didn't work · 2 typed
# wrong · 3 not yours to do · 4 no such model.

cmd_help_model() {
    cat <<'EOF'
%include cli/text/help/model.txt
EOF
}

# The request body: the words, the folder, and the file `--from` names.
_model_body() {
    python3 -c '
import json, os, sys
args = sys.argv[1:]
body = {"args": args, "cwd": os.getcwd()}
v = None
# Read as the daemon reads the words: only draft takes --from, and the word
# after a flag of draft that takes a value is that value.
words = iter(args)
verb = next((w for w in words if w != "--json"), None)
if verb == "draft":
    for w in words:
        flag, eq, inline = w.partition("=")
        if not (eq and flag.startswith("--")):
            flag, inline = w, None
        if flag in ("--from", "--llm", "--command", "--server"):
            value = inline if inline is not None else next(words, None)
            if flag == "--from":
                v = value
if v and ("/" in v or v.endswith(".json")):
    try:
        with open(os.path.expanduser(v), "rb") as f:
            raw = f.read(65537)
        if len(raw) > 65536:
            raise ValueError("it is larger than 64 KB")
        body["file"] = raw.decode("utf-8")
    except (OSError, ValueError) as e:
        why = getattr(e, "strerror", None) or ("it is not text" if isinstance(e, UnicodeDecodeError) else str(e))
        print("Error (usage): %s: %s" % (v, why), file=sys.stderr)
        sys.exit(2)
print(json.dumps(body))
' "$@"
}

# Read "<body>\n<status>" on stdin. Prints the text (or the body with
# --json, once nothing more comes). Ends 100 while a test still runs, its
# next words on descriptor 3; else with the answer's own code.
_model_print() {
    MJ="$1" python3 -c '
import json, os, sys
raw = sys.stdin.read()
body, _, status = raw.rpartition("\n")
as_json = os.environ["MJ"] == "true"
def fail(code, hint, rc, whole=None):
    if as_json:
        print(whole or json.dumps({"error": {"code": code, "hint": hint}}), file=sys.stderr)
    else:
        print("Error (%s): %s" % (code, hint), file=sys.stderr)
    sys.exit(rc)
if status in ("", "000", "0"):
    fail("daemon_unreachable", "no answer from the K2 daemon", 1)
try:
    d = json.loads(body)
    if not isinstance(d, dict):
        raise ValueError
except ValueError:
    fail("daemon_error", "this server answered HTTP %s; is it older than this command?" % status, 1)
err = d.get("error")
if err or not status.startswith("2"):
    if isinstance(err, dict):
        code, hint = str(err.get("code") or "error"), str(err.get("hint") or err.get("message") or "")
    else:
        code, hint = "error", str(err or "HTTP %s" % status)
    if status == "404" and "exit" not in d:
        hint = "this server is older than this command: it has no k2 model"
    rc = d.get("exit")
    fail(code, hint, rc if isinstance(rc, int) else 3 if status in ("401", "403") else 1, body)
wait = d.get("wait")
if as_json:
    if not wait:
        print(body)
elif d.get("text"):
    print(d["text"])
sys.stdout.flush()
if wait:
    with os.fdopen(3, "w") as f:
        f.write("\n".join(str(w) for w in wait))
    sys.exit(100)
rc = d.get("exit")
sys.exit(rc if isinstance(rc, int) else 0)
'
}

cmd_model() {
    if _wants_help "$@" || [ "${1:-}" = help ]; then cmd_help_model; exit 0; fi
    local as_json=false a body raw rc next looking=false lost=0
    for a in "$@"; do [ "$a" = "--json" ] && as_json=true; done
    body="$(_model_body "$@")" || exit $?
    while :; do
        # A look changes nothing: unanswered, it is only asked again.
        raw="$($looking && _K2_NOANSWER_SOFT=1; cli_send_json POST /cli/models/run "$body")"
        # One lost look is not the end of the test, which goes on without it.
        case "${raw##*$'\n'}" in
            ""|0|000)
                if $looking && [ "$lost" -lt 5 ]; then lost=$((lost + 1)); sleep 1; continue; fi ;;
        esac
        lost=0 looking=true
        rc=0
        { next="$(printf '%s' "$raw" | _model_print "$as_json" 3>&1 >&4)" || rc=$?; } 4>&1
        [ "$rc" -eq 100 ] || exit "$rc"
        # Two words, one on each line: the run, and the lines seen.
        body="$(_model_body _wait "${next%%$'\n'*}" "${next#*$'\n'}")" || exit $?
    done
}
# END_CLI_MODEL

_study_page_models() {
    cat <<'EOF'
%include cli/text/study/models.txt
EOF
}
