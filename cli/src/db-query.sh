# ── k2 db query: one statement, its result, no psql ────────────────────
#
# The daemon runs it (POST /cli/db/sql) as the login `k2 db run` uses and
# answers the text to print; this reads the flags, the files and the values.

cmd_help_db_query() {
    cat <<'EOF'
%include cli/text/help/db/query.txt
EOF
}

# The words into the request: line 1 is "<json?> <seconds>", line 2 the
# body. A usage error is _db_err's line, exit 2.
IFS= read -r -d '' _DB_QUERY_BODY <<'PY' || true
import json, os, stat, sys

def stop(code, hint):
    sys.stderr.write(json.dumps({"error": {"code": code, "hint": hint}}, ensure_ascii=False, separators=(",", ":")) + "\n")
    sys.exit(2)

project, words = sys.argv[1], sys.argv[2:]
try:
    "".join(words).encode("utf-8")
except UnicodeEncodeError:
    stop("usage", "the command line isn't UTF-8 text")
body = {"project": project}
flags, values = {}, {}
sql, params, i = None, [], 0

def value(flag):
    global i
    if i + 1 >= len(words):
        stop("usage", "%s needs a value (k2 db query --help)" % flag)
    i += 1
    return words[i]

while i < len(words):
    w = words[i]
    name, eq, rest = w.partition("=")
    if w in ("--json", "--csv", "--write", "--dry-run", "--explain", "--analyze", "--test"):
        flags[w] = True
    elif w == "--param-null":
        params.append(("null", None))
    elif name in ("--param", "--param-file"):
        params.append((name, rest if eq else value(name)))
    elif name in ("--db", "--actor", "--file", "--limit", "--timeout"):
        v = rest if eq else value(name)
        if not v or (v.startswith("-") and (name, v) != ("--file", "-")):
            stop("usage", "%s needs a value (k2 db query --help)" % name)
        values[name] = v
    elif w.startswith("-") and len(w.split()) == 1:
        stop("usage", "SQL from stdin: --file -" if w == "-" else "unexpected '%s' (k2 db query --help)" % w)
    elif sql is not None:
        stop("usage", "unexpected '%s': the SQL is one word to your shell, in one pair of single quotes" % w)
    else:
        sql = w
    i += 1
src = values.get("--file")
if sql is None and src is None:
    stop("usage", "give the SQL in single quotes, or --file <path|-> (k2 db query --help)")
if sql is not None and src is not None:
    stop("usage", "the SQL and --file are two ways to give it: use one")
if "--json" in flags and "--csv" in flags:
    stop("usage", "--json and --csv are two outputs: use one")
numbers = {}
for name in ("--limit", "--timeout"):
    if name in values:
        v = values[name]
        if not (v.isascii() and v.isdigit()) or len(v) > 9:
            stop("usage", "%s takes a number" % name)
        numbers[name] = int(v)
if [src, *[v for k, v in params if k == "--param-file"]].count("-") > 1:
    stop("usage", "stdin can be read once: one - only")

MOST = 4 << 20  # what a request may carry

def read(path):
    if path == "-":
        raw = sys.stdin.buffer.read(MOST + 1)
    else:
        # A file, never a pipe or a device: opening one without waiting,
        # then asking what it is.
        try:
            fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as f:
                if not stat.S_ISREG(os.fstat(fd).st_mode):
                    stop("usage", "%s is not a file: give a file, or - for stdin" % path)
                raw = f.read(MOST + 1)
        except OSError:
            stop("not_found", "can't read the file: %s" % path)
    if len(raw) > MOST:
        stop("usage", "%s is over 4 MB, more than a query can carry. With psql: k2 db run -- psql" % ("stdin" if path == "-" else path))
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        stop("usage", "%s isn't UTF-8 text" % ("stdin" if path == "-" else path))

if "--db" in values:
    body["db"] = values["--db"]
if "--test" in flags:
    body["test"] = True
if "--actor" in values:
    body["actor"] = values["--actor"]
body["sql"] = sql if src is None else read(src)
if src is not None:
    body["file"] = True
given = []
for kind, v in params:
    if kind == "--param-file":
        v = read(v)
        v = v[:-2] if v.endswith("\r\n") else v[:-1] if v.endswith("\n") else v
    given.append(v)
if given:
    body["params"] = given
for flag, key in (("--write", "write"), ("--dry-run", "dryRun"), ("--explain", "explain"), ("--analyze", "analyze")):
    if flag in flags:
        body[key] = True
body["format"] = "json" if "--json" in flags else "csv" if "--csv" in flags else "table"
for name, key in (("--limit", "limit"), ("--timeout", "timeout")):
    if name in numbers:
        body[key] = numbers[name]
out = json.dumps(body, ensure_ascii=False, separators=(",", ":"))
if len(out.encode("utf-8")) > MOST:
    stop("usage", "the SQL and its values together are over 4 MB, more than a query can carry. With psql: k2 db run -- psql")
print("%d %d" % ("--json" in flags, max(120, min(numbers.get("--timeout", 30), 600) + 30)))
print(out)
PY

# The answer: its text on stdout, its notes on stderr, its exit code. An
# error in words (with --json: one line of JSON), as every db command's exit.
IFS= read -r -d '' _DB_QUERY_SHOW <<'PY' || true
import json, sys
status, as_json = sys.argv[1], sys.argv[2] == "1"
raw = sys.stdin.buffer.read().decode("utf-8", "replace")
try:
    v = json.loads(raw)
except ValueError:
    v = None
if status == "200" and isinstance(v, dict) and isinstance(v.get("text"), str):
    sys.stdout.buffer.write(v["text"].encode("utf-8"))
    sys.stdout.buffer.flush()
    for n in v.get("notes") or []:
        sys.stderr.buffer.write((n + "\n").encode("utf-8"))
    sys.exit(v.get("exit") or 0)
e = v.get("error") if isinstance(v, dict) else None
if not isinstance(e, dict):
    e = {"code": "error", "hint": e or (raw[:400] if raw.strip() else "no answer from the K2 daemon")}
code = e.get("code") or "error"
text, end = e.pop("text", None), e.pop("exit", None)
if text and not as_json:
    sys.stderr.buffer.write((text + "\n").encode("utf-8"))
else:
    sys.stderr.buffer.write((json.dumps({"error": e}, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8"))
sys.exit(end or (2 if code == "usage" else 3 if status in ("401", "403") else 1))
PY

# Is this `k2 db`'s line for query? The workspace may come first.
_db_query_line() {
    while [ $# -gt 0 ]; do
        case "$1" in
            query) return 0 ;;
            --workspace|--project) [ $# -ge 2 ] || return 1; shift 2 ;;
            --workspace=*|--project=*) shift ;;
            *) return 1 ;;
        esac
    done
    return 1
}

# k2 db query '<sql>' | --file <path|-> …
# One reading of the words: what follows a flag that takes a value is that
# value, never a flag, a workspace or a call for help.
_db_query() {
    local ws=() rest=() seen=0 help=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace|--project)
                ws+=("$1"); shift
                [ $# -eq 0 ] || { ws+=("$1"); shift; } ;;
            --workspace=*|--project=*) ws+=("$1"); shift ;;
            --param|--param-file|--db|--actor|--file|--limit|--timeout)
                rest+=("$1"); shift
                [ $# -eq 0 ] || { rest+=("$1"); shift; } ;;
            --help|-h) help=1; shift ;;
            *)
                if [ "$seen" = 0 ] && [ "$1" = query ]; then seen=1; else rest+=("$1"); fi
                shift ;;
        esac
    done
    if [ "$help" = 1 ]; then cmd_help_db_query; exit 0; fi
    _db_take_workspace_flags ${ws[@]+"${ws[@]}"}
    set -- ${rest[@]+"${rest[@]}"}
    if [ $# -eq 1 ] && [ "$1" = help ]; then cmd_help_db_query; exit 0; fi
    local made head
    made="$(python3 -c "$_DB_QUERY_BODY" "$(_compute_ws "")" "$@")" || exit $?
    head="${made%%$'\n'*}"
    _compute_split "$(K2_CP_MAX_TIME="${head#* }" _compute_send POST /cli/db/sql "${made#*$'\n'}" tcp)"
    printf '%s' "$_CP_BODY" | python3 -c "$_DB_QUERY_SHOW" "$_CP_STATUS" "${head%% *}"
    exit $?
}
