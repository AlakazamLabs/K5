#!/usr/bin/env bash
# What a brand's k5 binary prints, one file per command line, for the
# output judges (scripts/brand/output-judges.py).
#
#   bash scripts/brand/collect-outputs.sh <k5-cli binary> <brand folder> <out folder>
#
# Runs the binary under the brand's command name (a link named after it,
# so argv[0] is real) over every help and study form it answers: the
# forms of crates/k5-cli/src/help_native.txt and src/help_captured.txt,
# `study <topic>` for every cli/text/study page, and the bare command,
# --help, help, study, --schema and --version. Each form's stdout and
# stderr go to <out>/<form>.out and .err (the words joined by `+`).
#
# A scratch machine: a scratch HOME and, in it, the brand's own home
# folder (its [machine] home, else the default brand's: the folder the
# binary was built to read) with an owner token and a port on disk, a stub
# daemon on that port that answers every request with 200 and `{}`, stdin
# closed, and a PATH of one folder: the brand's link
# and the tools the binary's prelude check looks for before it prints a
# page (cat, dirname and sed: crates/k5-cli/src/offline.rs `need`), and
# nothing else, so no python3 and no bash. Without those tools every page
# would go to the shell. A form the binary hands to the shell CLI then
# stops with its no-Python line (exit 69) and runs nothing, or, in a build
# with no shell CLI (the brand file's cli.no_bash), with its refusal
# (exit 70) before that: either way its output is
# not the binary's, so it is left out of the corpus and listed in
# <out>/../fell-through.txt (a partner build comes only from a tag where
# none falls through: scripts/brand/ceiling-zero-gate.sh).
#
# Every form must print. The only forms allowed to fall through are the
# rows of scripts/brand/collect-outputs-unprinted.txt, each named with its
# reason; the binary must answer exactly the forms less those rows. Any
# other form that falls through, or a row whose form prints or is no
# longer a form, fails the run (exit 1). A token planted outside the
# brand's home makes most pages fall through, so it fails here.
#
# Runs the CLI in parallel across COLLECT_OUTPUTS_JOBS workers (canonical
# integer 1..16; default min(16, max(1, K2_JOB_CPUS or cpu count or 4))).
# On K2 Compute only, never on a developer's machine.
set -euo pipefail

[ $# = 3 ] || { echo "usage: collect-outputs.sh <k5-cli binary> <brand folder> <out folder>" >&2; exit 2; }
BIN="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
BRAND="$2"
OUT="$3"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
[ -x "$BIN" ] || { echo "collect-outputs: no binary at $BIN" >&2; exit 2; }

# Parallel worker count: explicit COLLECT_OUTPUTS_JOBS (canonical positive
# integer 1..16), else min(16, max(1, K2_JOB_CPUS or cpu count or 4)).
if [ -n "${COLLECT_OUTPUTS_JOBS+x}" ]; then
    case "$COLLECT_OUTPUTS_JOBS" in
        ''|0*|*[!0-9]*)
            echo "collect-outputs: COLLECT_OUTPUTS_JOBS must be an integer 1..16 (got '$COLLECT_OUTPUTS_JOBS')" >&2
            exit 2
            ;;
    esac
    if [ "${#COLLECT_OUTPUTS_JOBS}" -gt 2 ] || [ "$COLLECT_OUTPUTS_JOBS" -lt 1 ] || [ "$COLLECT_OUTPUTS_JOBS" -gt 16 ]; then
        echo "collect-outputs: COLLECT_OUTPUTS_JOBS must be an integer 1..16 (got '$COLLECT_OUTPUTS_JOBS')" >&2
        exit 2
    fi
    JOBS="$COLLECT_OUTPUTS_JOBS"
else
    raw_cpus="${K2_JOB_CPUS:-}"
    raw_cpus="${raw_cpus%%+*}"
    case "$raw_cpus" in
        ''|0*|*[!0-9]*)
            raw_cpus="$(python3 -B -c 'import os; print(os.cpu_count() or 4)')"
            ;;
    esac
    if [ "${#raw_cpus}" -gt 4 ]; then
        JOBS=16
    else
        JOBS="$raw_cpus"
        if [ "$JOBS" -lt 1 ]; then JOBS=1; fi
        if [ "$JOBS" -gt 16 ]; then JOBS=16; fi
    fi
fi

# The brand's command and its home folder, by the brand lint's reader. The
# home is the brand's [machine] home, else the default brand's (brand/k2),
# as the build reads it (crates/k2-brand).
values="$(python3 -B - "$ROOT/scripts/brand" "$BRAND" "$ROOT/brand/k2" <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
import lint
doc = lint.read_doc(sys.argv[2])
has_home, home = lint.field_value(doc, "machine.home")
if not has_home:
    home = lint.field_value(lint.read_doc(sys.argv[3]), "machine.home")[1]
bad = lint.shape_problem("home", home, False) if isinstance(home, str) else "a string"
if bad:
    sys.exit(f"collect-outputs: the brand's machine.home {home!r} is not {bad}")
print(doc["cli"]["name"])
print(home)
PY
)"
name="$(printf '%s\n' "$values" | sed -n 1p)"
khome="$(printf '%s\n' "$values" | sed -n 2p)"
[[ "$name" =~ ^[a-z][a-z0-9]{1,11}$ ]] || { echo "collect-outputs: the brand's command $name is not a command name" >&2; exit 2; }
[[ "$khome" =~ ^\.[a-z][a-z0-9-]*$ ]] || { echo "collect-outputs: the brand's home $khome is not a home folder's name" >&2; exit 2; }
UNPRINTED="$ROOT/scripts/brand/collect-outputs-unprinted.txt"
[ -f "$UNPRINTED" ] || { echo "collect-outputs: no $UNPRINTED" >&2; exit 2; }

S="$(mktemp -d)"
stub_pid=""
finished=0
cleanup() {
    local rc=$?
    trap - EXIT
    if [ -n "$stub_pid" ]; then
        kill "$stub_pid" 2>/dev/null || true
        wait "$stub_pid" 2>/dev/null || true
    fi
    rm -rf "$S"
    if [ "$finished" = 0 ] && [ "$rc" = 0 ]; then
        rc=1
    fi
    exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
# Where the token and the port go: the brand's own home, in the scratch HOME.
token_dir="$S/home/$khome"
mkdir -p "$token_dir" "$S/proj/.k2" "$S/tmp" "$S/bin" "$OUT"
ln -s "$BIN" "$S/bin/$name"

# The tools the binary's prelude check needs on PATH (offline.rs `need`).
PRELUDE_TOOLS="cat dirname sed"
for tool in $PRELUDE_TOOLS; do
    at="$(command -v "$tool" || true)"
    case "$at" in
        /*) ln -s "$at" "$S/bin/$tool" ;;
        *) echo "collect-outputs: needs $tool on this machine's PATH (the binary's prelude check looks for it); found none" >&2; exit 2 ;;
    esac
done
# Only the link and those tools: no python3 and no bash, so a form the
# binary hands to the shell shows as exit 69 (70 in a no-bash build).
for f in "$S/bin"/*; do
    case " $name $PRELUDE_TOOLS " in
        *" $(basename "$f") "*) ;;
        *) echo "collect-outputs: $f should not be on the corpus PATH" >&2; exit 2 ;;
    esac
done

# The stub daemon: 200 and `{}` for every request; it writes its port.
# Raise request_queue_size above the stdlib default (5) so parallel workers
# never hit ECONNREFUSED under concurrent bursts.
python3 -B - "$S/port" <<'PY' &
import http.server, os, sys
class H(http.server.BaseHTTPRequestHandler):
    def answer(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        body = b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = do_PUT = do_DELETE = do_PATCH = answer
    def log_message(self, *a):
        pass
class StubServer(http.server.ThreadingHTTPServer):
    request_queue_size = 128
    allow_reuse_address = True
    daemon_threads = True
s = StubServer(("127.0.0.1", 0), H)
with open(sys.argv[1] + ".tmp", "w") as f:
    f.write(str(s.server_address[1]))
os.rename(sys.argv[1] + ".tmp", sys.argv[1])
s.serve_forever()
PY
stub_pid=$!
for _ in $(seq 1 100); do [ -s "$S/port" ] && break; sleep 0.1; done
[ -s "$S/port" ] || { echo "collect-outputs: the stub daemon did not start" >&2; exit 1; }
# The token and the port go in the brand's own home: in any other folder
# the binary finds neither and hands its pages to the shell.
printf 'owner-tok-7171\n' > "$token_dir/heartbeat.token"
printf '%s\n' "$(cat "$S/port")" > "$token_dir/heartbeat.port"
echo "collect-outputs: the token and the port are in ~/${token_dir#"$S/home/"} (the brand's home: ~/$khome)"

# The forms, one per line, words separated by single spaces.
forms="$S/forms"
{
    printf '%s\n' "" "--help" "help" "study" "--schema" "--version"
    grep -v '^#' "$ROOT/crates/k5-cli/src/help_native.txt" | grep -v '^$' | cut -d'|' -f1
    grep -E '^[FCMZ]	' "$ROOT/crates/k5-cli/src/help_captured.txt" | cut -f2
    for f in "$ROOT"/cli/text/study/*.txt; do
        t="$(basename "$f" .txt)"
        case "$t" in _*) ;; *) printf 'study %s\n' "$t" ;; esac
    done
} | awk '!seen[$0]++' > "$forms"

fell="$(dirname "$OUT")/fell-through.txt"
: > "$fell"
python3 -B - "$forms" "$OUT" "$fell" "$S/bin/$name" "$name" "$S/proj" "$S/bin" "$S/home" "$S/tmp" "$JOBS" <<'PY'
import concurrent.futures
import os
import re
import subprocess
import sys
import threading

forms_path, out_dir, fell_path, exe_path, cmd_name, cwd, env_path, env_home, env_tmp, jobs_raw = sys.argv[1:11]
jobs = int(jobs_raw)

SAFE_BYTES = frozenset(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._+=-")

def sanitize_form(form: str) -> str:
    raw = (form if form else "_bare").encode("utf-8")
    out = bytearray()
    for b in raw:
        if b == 0x20:
            out.append(0x2B)
        elif b == 0x2F:
            out.append(0x5F)
        elif b in SAFE_BYTES:
            out.append(b)
        else:
            out.append(0x5F)
    return out.decode("ascii")

with open(forms_path, "r", encoding="utf-8") as fh:
    forms = fh.read().splitlines()

tasks = []
seen_files = {}
for idx, form in enumerate(forms):
    fname = sanitize_form(form)
    if fname in seen_files:
        sys.stderr.write(
            f"collect-outputs: filename collision: {seen_files[fname]!r} and {form!r} both map to {fname}\n"
        )
        sys.exit(1)
    seen_files[fname] = form
    tasks.append((idx, form, fname))

child_env = {
    "PATH": env_path,
    "HOME": env_home,
    "TMPDIR": env_tmp,
    "LANG": "C.UTF-8",
}

stop_event = threading.Event()

def run_one(task):
    idx, form, fname = task
    if stop_event.is_set():
        return (idx, form, "cancelled", 0)
    words = [w for w in re.split(r"[ \t\n]+", form) if w]
    try:
        proc = subprocess.run(
            [exe_path, *words],
            cwd=cwd,
            env=child_env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=20,
        )
    except subprocess.TimeoutExpired:
        stop_event.set()
        return (idx, form, "timeout", 124)
    rc = proc.returncode
    out_file = os.path.join(out_dir, f"{fname}.out")
    err_file = os.path.join(out_dir, f"{fname}.err")
    if rc in (69, 70):
        for p in (out_file, err_file):
            try:
                os.unlink(p)
            except FileNotFoundError:
                pass
        return (idx, form, "fell", rc)
    if rc in (124, 137, -9):
        stop_event.set()
        return (idx, form, "timeout", rc)
    with open(out_file, "wb") as f_out:
        f_out.write(proc.stdout)
    with open(err_file, "wb") as f_err:
        f_err.write(proc.stderr)
    return (idx, form, "kept", rc)

fell_rows = []
timed_out = None
with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
    futures = [pool.submit(run_one, t) for t in tasks]
    for fut in concurrent.futures.as_completed(futures):
        if fut.cancelled():
            continue
        idx, form, kind, _rc = fut.result()
        if kind == "timeout":
            if timed_out is None or idx < timed_out[0]:
                timed_out = (idx, form)
            for pending in futures:
                pending.cancel()
        elif kind == "fell":
            fell_rows.append((idx, form))

if timed_out is not None:
    sys.stderr.write(f"collect-outputs: {cmd_name} {timed_out[1]} ran past 20 s\n")
    sys.exit(1)

fell_rows.sort(key=lambda item: item[0])
with open(fell_path, "w", encoding="utf-8") as fh:
    for _idx, form in fell_rows:
        fh.write(form + "\n")
PY
n="$(wc -l < "$forms" | tr -d ' ')"
kept="$(find "$OUT" -name '*.out' | wc -l | tr -d ' ')"
echo "collect-outputs: $n forms, $kept printed by the binary, $(wc -l < "$fell" | tr -d ' ') fell through (listed in $fell)"

# The named exceptions: <form><TAB><reason>, one row each.
allowed="$S/unprinted"
: > "$allowed"
bad=0
while IFS=$'\t' read -r form reason; do
    case "$form" in '#'*|'') continue ;; esac
    if [ -z "${reason//[[:space:]]/}" ]; then
        echo "collect-outputs: $UNPRINTED: '$form' has no reason (<form><TAB><reason>)" >&2
        bad=1
    elif ! grep -qxF -- "$form" "$forms"; then
        echo "collect-outputs: $UNPRINTED: '$form' is not a form any more; take its row out" >&2
        bad=1
    elif grep -qxF -- "$form" "$allowed"; then
        echo "collect-outputs: $UNPRINTED: '$form' is named twice" >&2
        bad=1
    fi
    printf '%s\n' "$form" >> "$allowed"
done < "$UNPRINTED"
n_allowed="$(sort -u "$allowed" | grep -c . || true)"
expected=$((n - n_allowed))
echo "collect-outputs: the binary answered $kept of $n forms itself; expected $expected ($n forms less $n_allowed named in $(basename "$UNPRINTED"))"
unnamed=0
while IFS= read -r form; do
    grep -qxF -- "$form" "$allowed" && continue
    unnamed=$((unnamed + 1))
    [ "$unnamed" -gt 20 ] || echo "collect-outputs: '$name $form' fell through to the shell and is not named in $UNPRINTED" >&2
done < "$fell"
if [ "$unnamed" -gt 0 ]; then
    [ "$unnamed" -le 20 ] || echo "collect-outputs: and $((unnamed - 20)) more forms like those (all in $fell)" >&2
    bad=1
fi
while IFS= read -r form; do
    grep -qxF -- "$form" "$fell" || { echo "collect-outputs: '$name $form' printed, but $UNPRINTED still names it; take its row out" >&2; bad=1; }
done < <(sort -u "$allowed")
if [ "$kept" != "$expected" ]; then
    echo "collect-outputs: FAILED: the binary answered $kept forms, not the $expected expected" >&2
    bad=1
fi
[ "$bad" = 0 ] || exit 1
finished=1
