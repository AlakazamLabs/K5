#!/usr/bin/env bash
# Open-ended sidecars end to end:
# a person's own harness on a local model becomes a sidecar like the eight
# built-in ones, with the real daemon and the real command line.
#
# Stand-ins, nothing downloaded: a model server (tests/fakes/model/ollama.py,
# two LLMs made on it with its `create`) and a harness of one's own
# (tests/fakes/model/harness.py: takes --session-id, --resume and --model,
# and logs what reached it to ~/.fake-harness/log.jsonl).
#
#   1. k5 model draft/test/add: my-local (chat-id-flag=--session-id,
#      reopen="--resume {id}", llm-flag=--model, stop-key="esc esc") and
#      my-fresh (no conversation part)
#   2. k5 sidecar harnesses lists both, and the eight built-ins
#   3. my-local: sidecar new (--model and the chat id reach it, the model
#      server's address reaches its env, the brief is delivered), sessions
#      set-label, msg (answered in its Thread), interrupt (its own stop key),
#      stop, list (also after a daemon restart), wake by msg and by new (the
#      same chat id passed back with --resume), archive
#   4. a we-choose@1 sidecar stopped before its id counted
#      (K2_SIDECAR_CONFIRM_SECS: 2 s at first, so the helper above counts;
#      600 s after the restart) reopens fresh with the same id:
#      startedFresh true, freshReason conversation_not_captured
#   5. my-fresh: new says it can't resume; reopen and wake start fresh
#      (startedFresh true, freshReason profile_no_conversation, the stderr
#      line), re-send the brief and deliver the message
#   6. approvals: a new draft whose env approves tool calls by itself
#      (GOOSE_MODE=auto) is refused, and an agent without skip power gets 403
#      opening a harness whose preset env sets it, and a shipped goose it
#      opens still asks (GOOSE_MODE=approve) after a v2/refresh
#   7. k5 sessions new --cli <a custom harness>
#   8. a harness at a path of the person's own, outside any shim folder
#
# Where the harness stands: a real person's harness is found by the full
# path they draft it with, wherever it is. A test daemon starts programs
# only from its shim folder (K2_TEST_AGENT_SHIM_DIR; with a temp HOME and
# no shim folder, only system programs: crates/k2-core/src/terminal/
# agent_spawn_guard.rs, resolve_program), so every step but the last keeps the harness in
# node_modules/.bin there, as tests/cli/model_e2e.sh does. The last restarts
# the daemon without the shim folder and with K2_TEST_ALLOW_REAL_AGENT=1,
# the guard's own switch for this, and runs a copy from a folder of its own.
# It ends with the PASS count of each step.
#
# In the brand under test: the one tests/cli/_cli_under_test.sh says (the
# CLI's own, else K2_BRAND_DIR's, else k2). The daemon must be a fresh build
# of that brand (K2_BRAND_DIR=brand/k5 cargo build -p k2-daemon -p k2-ptyd
# for k5); a daemon of another brand fails the run. Each run has its own temp
# HOME. Air-gapped. Fails at the first step that doesn't hold, and says which.
#
#   bash tests/cli/sidecar_open_ended_e2e.sh
#   K2_BRAND_DIR=brand/k5 bash tests/cli/sidecar_open_ended_e2e.sh
#   K5_CLI_UNDER_TEST=<k5 binary> bash tests/cli/sidecar_open_ended_e2e.sh
# cli-parity-timeout: 1500
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"
for tool in jq python3 curl; do
    command -v "$tool" >/dev/null || { echo "FAIL: $tool is required" >&2; exit 1; }
done

# ── the brand under test ─────────────────────────────────────────────
# _cli_under_test.sh says it (BRAND_CLI) once it knows brands; until then,
# the same way here: the CLI's own name, else K2_BRAND_DIR's, else k2.
if [ -z "${BRAND_CLI:-}" ]; then
    if [ -n "${K5_CLI_UNDER_TEST:-}" ]; then
        BRAND_CLI="$(env -i PATH="$PATH" HOME=/nonexistent "$CLI_UNDER_TEST" --version 2>/dev/null </dev/null | head -n 1 | cut -d' ' -f1 || true)"
        case "$BRAND_CLI" in k2|k5) ;; *) BRAND_CLI="$(sed -n 's/^_K2_CLI_NAME=\([a-z0-9]*\)$/\1/p' "$CLI_UNDER_TEST" 2>/dev/null | head -n 1 || true)" ;; esac
    elif [ -n "${K2_BRAND_DIR:-}" ]; then
        case "$K2_BRAND_DIR" in /*) _bd="$K2_BRAND_DIR" ;; *) _bd="$ROOT/$K2_BRAND_DIR" ;; esac
        BRAND_CLI="$(sed -n 's/^id = "\([a-z0-9-]*\)"$/\1/p' "$_bd/brand.toml" 2>/dev/null || true)"
    fi
    case "${BRAND_CLI:-k2}" in
        k5) BRAND_CLI=k5 BRAND_HOME=.k5 ;;
        k2) BRAND_CLI=k2 BRAND_HOME=.k2 ;;
        *) echo "FAIL: the brand under test is neither k2 nor k5: '$BRAND_CLI'" >&2; exit 1 ;;
    esac
fi
: "${BRAND_HOME:?_cli_under_test.sh set BRAND_CLI without BRAND_HOME}"

mkdir -p "${CARGO_TARGET_DIR:-$ROOT/target}"
# Under the build folder, not /tmp: a program in /tmp is anybody's to change.
WORK="$(mktemp -d "${CARGO_TARGET_DIR:-$ROOT/target}/sidecar-oe-XXXXXX")"
OLLAMA_PID=""
trap '[ -z "$OLLAMA_PID" ] || kill "$OLLAMA_PID" 2>/dev/null || true; rm -rf "$WORK"' EXIT

# The brand's command: the CLI under test when one was named, else the
# brand's shell (cli/k2 for k2; for k5 its copy, as the k5 program embeds it).
if [ -n "${K5_CLI_UNDER_TEST:-}" ] || [ "$BRAND_CLI" = k2 ]; then
    K2_CLI="$CLI_UNDER_TEST"
elif [ "$(type -t cli_brand_shell || true)" = function ]; then
    K2_CLI="$(cli_brand_shell)"
else
    bash "$ROOT/scripts/build-cli.sh" --brand "$BRAND_CLI" --out "$WORK/brand-shell" >/dev/null \
        || { echo "FAIL: build-cli --brand $BRAND_CLI wrote no copy" >&2; exit 1; }
    K2_CLI="$WORK/brand-shell"
fi
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }

# The test process's own K2/K5 variables only (every CLI call below names
# its server and token itself).
for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO|K5)_' || true); do unset "$v"; done
export K2_AIRGAP=1
# How long a we-choose@1 program runs before its id counts: short here, so
# the helper's counts; the restart below makes it long for the other side.
export K2_SIDECAR_CONFIRM_SECS=2
# Every program the daemon starts stands here, as npm would put it (a test
# daemon starts nothing outside it, and counts it as installed): the harness
# and the program the no-power agent of step 8 runs.
SHIM="$WORK/node_modules/.bin"
export K2_TEST_AGENT_SHIM_DIR="$SHIM"

# The harness, where a person would install it; k2 and k5 on the PATH the
# daemon (and every session it starts) has.
HARNESS="$SHIM/my-harness"
mkdir -p "$SHIM" "$WORK/cli"
# Goose, shipped: its program as npm would put it (a shim there counts as a
# system install), the harness standing in for it.
cp "$ROOT/tests/fakes/model/harness.py" "$SHIM/goose"
chmod 755 "$SHIM/goose"
# The no-power agent's own program (a claude Primary always runs with
# --dangerously-skip-permissions): says what it started with, then reads.
printf '#!/bin/sh\ncase "$1" in --version|-v|version) echo 0.0.0-shim; exit 0 ;; esac\nprintf "%%s\\n" "$@" >"%s/boss.argv"\nenv >"%s/boss.env"\nexec cat\n' "$WORK" "$WORK" >"$SHIM/boss-agent"
chmod 755 "$SHIM/boss-agent"
cp "$ROOT/tests/fakes/model/harness.py" "$HARNESS"
chmod 755 "$HARNESS"
for n in k2 k5; do ln -s "$K2_CLI" "$WORK/cli/$n"; done
export PATH="$WORK/cli:$PATH"

pass=0
STEPS=() COUNTS=()
step() { echo "== $* =="; STEPS+=("$*"); COUNTS+=(0); }
ok() {
    echo "  PASS: $*"; pass=$((pass + 1))
    COUNTS[${#COUNTS[@]} - 1]=$((COUNTS[${#COUNTS[@]} - 1] + 1))
}
counts() {
    local i
    [ "${#STEPS[@]}" -gt 0 ] || return 0
    echo "PASS count per step ($BRAND_CLI):"
    for i in "${!STEPS[@]}"; do printf '  %3d  %s\n' "${COUNTS[$i]}" "${STEPS[$i]}"; done
}
fail() {
    echo "FAIL ($BRAND_CLI): $*" >&2
    [ "${#STEPS[@]}" -eq 0 ] || echo "  in step: ${STEPS[${#STEPS[@]} - 1]}" >&2
    counts >&2
    if [ -n "${SANDBOX_HOME:-}" ]; then
        echo "--- daemon log tail" >&2; tail -40 "$SANDBOX_HOME"/daemon*.log >&2 2>/dev/null || true
        echo "--- harness log tail" >&2; tail -20 "$SANDBOX_HOME/.fake-harness/log.jsonl" >&2 2>/dev/null || echo "(none)" >&2
    fi
    exit 1
}
# run <cmd...>: $out (stdout + stderr) and $rc. run_split: $out (stdout),
# $err (stderr) and $rc.
run() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
run_split() { set +e; out="$("$@" 2>"$WORK/stderr")"; rc=$?; set -e; err="$(cat "$WORK/stderr")"; }
has() { grep -Fq -- "$2" <<<"$1" || fail "missing '$2' in: $1"; }
hasnt() { if grep -Fq -- "$2" <<<"$1"; then fail "unexpected '$2' in: $1"; fi; }
# json_is <what> <json> <jq expression that must be true>
json_is() { jq -e "$3" >/dev/null 2>&1 <<<"$2" || fail "$1: '$3' doesn't hold for: $2"; }

# ── the model server stand-in, and two LLMs made on it ───────────────
step "0. a model server with local-3b and local-7b, and a daemon of brand $BRAND_CLI"
python3 "$ROOT/tests/fakes/model/ollama.py" "$WORK/ollama.port" &
OLLAMA_PID=$!
for _ in $(seq 1 50); do [ -s "$WORK/ollama.port" ] && break; sleep 0.1; done
[ -s "$WORK/ollama.port" ] || fail "the model server stand-in never started"
OLLAMA_HOST="127.0.0.1:$(cat "$WORK/ollama.port")"
MODEL_URL="http://$OLLAMA_HOST/v1"
for llm in local-3b local-7b; do
    printf 'FROM qwen3:8b\nPARAMETER num_ctx 32768\n' >"$WORK/Modelfile"
    run env OLLAMA_HOST="$OLLAMA_HOST" python3 "$ROOT/tests/fakes/model/ollama.py" create "$llm" -f "$WORK/Modelfile"
    [ "$rc" = 0 ] && [ "$out" = success ] || fail "making $llm on the stand-in: $out"
done

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; [ -z "$OLLAMA_PID" ] || kill "$OLLAMA_PID" 2>/dev/null || true; rm -rf "$WORK"' EXIT
state="$(cd -P "$(_sandbox_state_dir)" && pwd)"
[ "$(basename "$state")" = "$BRAND_HOME" ] \
    || fail "the daemon ($SANDBOX_DAEMON_BIN) keeps its home in $(basename "$state"), and brand $BRAND_CLI's is $BRAND_HOME: build it for this brand"
ok "a daemon of brand $BRAND_CLI, its home $BRAND_HOME"

WS=sidews
WSP="$SANDBOX_HOME/work/$WS"
mkdir -p "$SANDBOX_HOME/work"
# workspace/create makes the folder itself.
resp="$(curl -sS -X POST "http://127.0.0.1:$K2SO_PORT/cli/workspace/create?token=$K2SO_TOKEN&path=$(jq -rn --arg p "$WSP" '$p|@uri')" --data-raw '')" \
    || fail "workspace create"
has "$resp" "$WS"; hasnt "$resp" '"error"'

# The owner at a terminal in the workspace (draft and test run in its folder).
owner() {
    (cd "$WSP" && env -i HOME="$SANDBOX_HOME" PATH="$PATH" TERM=dumb K2_AIRGAP=1 \
        K2_HOST=127.0.0.1 K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$K2SO_TOKEN" K2_PROJECT_PATH="$WSP" \
        K5_HOST=127.0.0.1 K5_PORT="$K2SO_PORT" K5_HOOK_TOKEN="$K2SO_TOKEN" K5_PROJECT_PATH="$WSP" \
        "$K2_CLI" "$@")
}

# ── the harness's log ────────────────────────────────────────────────
LOG="$SANDBOX_HOME/.fake-harness/log.jsonl"
mark() { if [ -f "$LOG" ]; then wc -l <"$LOG" | tr -d ' '; else echo 0; fi; }
# since <mark> <jq filter>: the log's events after the mark that pass the
# filter, one per line (a line still being written is skipped).
since() { [ -f "$LOG" ] || return 0; tail -n +"$(($1 + 1))" "$LOG" | jq -c -n -R "inputs | fromjson? | select($2)"; }
# await <mark> <jq filter> <seconds> <what>: the first such event, in $got.
await() {
    local until=$((SECONDS + $3))
    while :; do
        got="$(since "$1" "$2")" || fail "$4: the filter '$2' doesn't run"
        got="${got%%$'\n'*}"
        [ -n "$got" ] && return 0
        [ "$SECONDS" -lt "$until" ] || fail "$4: no '$2' in the harness's log after $3 s"
        sleep 0.25
    done
}
alive() { kill -0 "$1" 2>/dev/null; }
gone_within() { # <pid> <seconds> <what>
    local until=$((SECONDS + $2))
    while alive "$1"; do [ "$SECONDS" -lt "$until" ] || fail "$3: pid $1 still runs after $2 s"; sleep 0.25; done
}
thread_has() { # <addr> <text> <seconds>
    local until=$((SECONDS + $3)) bodies
    while :; do
        bodies="$(owner thread "$1" --json 2>&1 | jq -r '.items[]?.doc.body // empty' 2>/dev/null || true)"
        grep -Fq -- "$2" <<<"$bodies" && return 0
        [ "$SECONDS" -lt "$until" ] || fail "no '$2' in the Thread $1 after $3 s: $(owner thread "$1" 2>&1 | tail -10)"
        sleep 0.5
    done
}
row() { # <list json> <handle>: that sidecar's row, or nothing
    jq -c --arg h "$2" --arg a "$WS/$2" '.sidecars[] | select(.handle == $h or .address == $a)' <<<"$1"
}

# ── 1. two models of one's own ───────────────────────────────────────
step "1. draft, test and add my-local (resumable) and my-fresh (no conversation part)"
COMMON=("args=--model local-3b" "env.OPENAI_BASE_URL=$MODEL_URL" env.OPENAI_API_KEY=local "env.FAKE_HARNESS_CLI=$BRAND_CLI"
    llm-flag=--model start-wait=auto "send-keys=paste return" "stop-key=esc esc")
run owner model draft my-local --command "'$HARNESS'" "${COMMON[@]}" chat-id-flag=--session-id "reopen=--resume {id}" "name=My Local"
[ "$rc" = 0 ] || fail "draft my-local: exit $rc: $out"
has "$out" "Draft my-local saved"
run owner model draft my-fresh --command "'$HARNESS'" "${COMMON[@]}" "name=My Fresh"
[ "$rc" = 0 ] || fail "draft my-fresh: exit $rc: $out"
ok "both drafted"

m="$(mark)"
run owner model test my-local --minutes 4
printf '%s\n' "$out"
[ "$rc" = 0 ] || fail "test my-local: exit $rc"
for line in "Its LLM can use tools" "It starts" "It takes a message" "It answers in a Thread" "It can be stopped" "It reopens its chat"; do
    grep -Eq "^Works +$line" <<<"$out" || fail "test my-local: '$line' isn't there as working: $out"
done
hasnt "$out" "Fails"
await "$m" '.event == "start" and .session_id != null' 5 "test my-local's first start"
tid="$(jq -r .session_id <<<"$got")"
json_is "the test's first start" "$got" '.model == "local-3b" and .base_url == "'"$MODEL_URL"'" and .api_key_set and any(.served[]; . == "local-3b:latest")'
await "$m" '.event == "start" and .resume == "'"$tid"'"' 5 "test my-local reopening its chat"
ok "my-local's test: every line works, and its chat is reopened with --resume <the same id>"

run owner model test my-fresh --minutes 3
printf '%s\n' "$out"
[ "$rc" = 0 ] || fail "test my-fresh: exit $rc"
for line in "It starts" "It takes a message" "It answers in a Thread" "It can be stopped"; do
    grep -Eq "^Works +$line" <<<"$out" || fail "test my-fresh: '$line' isn't there as working: $out"
done
hasnt "$out" "It reopens its chat"; hasnt "$out" "Fails"
ok "my-fresh's test works, with no chat to reopen"

for id in my-local my-fresh; do
    run owner model add "$id" --why "the open-ended sidecar test"
    [ "$rc" = 0 ] || fail "add $id: exit $rc: $out"
done
run owner model list
[ "$rc" = 0 ] || fail "model list: exit $rc: $out"
grep -Eq '^  my-local ' <<<"$out" && grep -Eq '^  my-fresh ' <<<"$out" || fail "both aren't on the server: $out"
ok "both added by the owner"

# ── 2. k5 sidecar harnesses ──────────────────────────────────────────
step "2. sidecar harnesses: both models, and the eight built-ins"
run owner sidecar harnesses --json
[ "$rc" = 0 ] || fail "sidecar harnesses --json: exit $rc: $out"
json_is "harnesses" "$out" '.ok == true and (.harnesses | type) == "array" and (.terminalOnly | type) == "array"'
json_is "harnesses: every row's fields" "$out" '[.harnesses[] | has("id") and has("name") and has("source") and has("program") and has("installed") and has("resumable") and has("local") and has("modelFlag") and has("default")] | all'
json_is "harnesses: my-local" "$out" '[.harnesses[] | select(.id == "my-local")] | length == 1 and (.[0] | .source == "profile" and .installed == true and .resumable == true and .local == true and .modelFlag == true)'
json_is "harnesses: my-fresh" "$out" '[.harnesses[] | select(.id == "my-fresh")] | length == 1 and (.[0] | .source == "profile" and .installed == true and .resumable == false)'
json_is "harnesses: the eight built-ins" "$out" '[.harnesses[] | select(.source == "built-in")] | map(.id) == ["claude", "grok", "codex", "gemini", "cursor", "pi", "hermes", "agy"] and all(.resumable == true)'
json_is "harnesses: terminal only" "$out" 'any(.terminalOnly[]; . == "aider")'
json_is "harnesses: built-ins first" "$out" '[.harnesses[] | .source == "built-in"] | . == (sort | reverse)'
run owner sidecar harnesses
[ "$rc" = 0 ] || fail "sidecar harnesses: exit $rc: $out"
has "$out" "ID"; has "$out" "SOURCE"; has "$out" "RESUME"; has "$out" "my-local"; has "$out" "my-fresh"
ok "both listed as profiles: my-local resumable, local, with a model flag; my-fresh not resumable"

# ── 3. my-local as a sidecar ─────────────────────────────────────────
step "3. sidecar new helper --harness my-local --model local-7b"
m="$(mark)"
run_split owner sidecar new helper --harness my-local --model local-7b --brief-text "Check auth." --json
[ "$rc" = 0 ] || fail "sidecar new helper: exit $rc: $out $err"
NEW="$out"
json_is "new helper" "$NEW" '.ok == true and .address == "'"$WS/helper"'" and .source == "profile" and .resumable == true and .startedFresh == false and .freshReason == null and .resumed == false'
CID="$(jq -r '.conversationId // empty' <<<"$NEW")"
SID="$(jq -r '.sessionId // empty' <<<"$NEW")"
grep -Eq '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' <<<"$CID" || fail "new helper: its conversationId isn't a UUID: $NEW"
[ -n "$SID" ] || fail "new helper: no sessionId: $NEW"
await "$m" '.event == "start"' 20 "the helper's start"
json_is "the helper's start" "$got" '.session_id == "'"$CID"'" and .resume == null and .model == "local-7b" and (any(.argv[]; . == "local-3b") | not) and .base_url == "'"$MODEL_URL"'" and .api_key_set and .served_error == null and any(.served[]; . == "local-7b:latest")'
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and (.text | contains("You are '"$WS/helper"',")) and (.text | contains(".k2/sidecars/helper/BRIEF.md"))' 60 "the helper's brief pointer"
has "$(cat "$WSP/.k2/sidecars/helper/BRIEF.md")" "Check auth."
ok "--model local-7b (not the draft's local-3b), --session-id <its conversationId>, the model server in its env, the brief delivered"

run owner sessions set-label "$SID" "My Local Helper"
[ "$rc" = 0 ] || fail "sessions set-label: exit $rc: $out"
has "$out" "My Local Helper"
ok "sessions set-label names its tab"

step "4. msg, interrupt, stop"
m="$(mark)"
run owner msg "$WS/helper" "ping"
[ "$rc" = 0 ] || fail "msg ping: exit $rc: $out"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | test("\\bping\\b"))' 60 "the ping"
await "$m" '.event == "reply" and .pid == '"$HPID"'' 30 "the answer to ping"
json_is "the answer to ping" "$got" '.addr == "'"$WS/helper"'" and .rc == 0'
thread_has "$WS/helper" "pong" 30
ok "k5 msg reaches it, and it answers in its Thread with k5 thread"

m="$(mark)"
run owner msg "$WS/helper" "Write the numbers from 1 to 400, one on each line."
[ "$rc" = 0 ] || fail "msg (long work): exit $rc: $out"
await "$m" '.event == "working" and .pid == '"$HPID"'' 60 "the long work"
sleep 1
run owner sidecar interrupt helper --json
[ "$rc" = 0 ] || fail "sidecar interrupt: exit $rc: $out"
json_is "interrupt" "$out" '.interrupted == true and .key == "esc" and .state == "live"'
await "$m" '.event == "interrupted" and .pid == '"$HPID"'' 15 "the interrupt"
sleep 1
presses="$(since "$m" '(.event == "interrupted" or .event == "key") and .pid == '"$HPID"'' | jq -s '[.[] | .escapes // .count] | add')"
[ "$presses" = 2 ] || fail "interrupt: my-local's stop key is esc twice, and the harness got $presses esc: $(since "$m" '.pid == '"$HPID"'')"
alive "$HPID" || fail "interrupt closed the harness"
json_is "after interrupt" "$(owner sidecar list --json)" '.sidecars[] | select(.handle == "helper") | .state == "live"'
ok "interrupt presses the profile's stop key (esc twice); it stops its work and keeps running"

run owner sidecar stop helper
[ "$rc" = 0 ] || fail "sidecar stop: exit $rc: $out"
has "$out" "stopped $WS/helper"
gone_within "$HPID" 15 "stop"
LIST="$(owner sidecar list --json)" || fail "sidecar list: $LIST"
r="$(row "$LIST" helper)"
[ -n "$r" ] || fail "list after stop: no helper in $LIST"
json_is "list after stop" "$r" '.state == "asleep" and .conversationId == "'"$CID"'" and .resumable == true and .source == "profile"'
ok "stop: asleep, still listed, its conversation kept"

# From here a we-choose@1 id counts only after 600 s (step 6 needs that);
# the helper's counted already, at 2 s.
export K2_SIDECAR_CONFIRM_SECS=600
sandbox_daemon_restart daemon-2.log
LIST="$(owner sidecar list --json)" || fail "sidecar list after a restart: $LIST"
r="$(row "$LIST" helper)"
[ -n "$r" ] || fail "list after a daemon restart: no helper in $LIST"
json_is "list after a daemon restart" "$r" '.state == "asleep" and .conversationId == "'"$CID"'"'
ok "after a daemon restart it is still listed, asleep, with its conversation"

step "5. wake with resume: by msg, and by new"
m="$(mark)"
run owner msg "$WS/helper" "wake"
[ "$rc" = 0 ] || fail "msg wake: exit $rc: $out"
await "$m" '.event == "start"' 60 "the wake"
json_is "the wake's start" "$got" '.resume == "'"$CID"'" and .session_id == null and .model == "local-7b" and .resumed_messages > 0'
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | test("\\bwake\\b"))' 60 "the wake message"
thread_has "$WS/helper" "awake" 30
ok "k5 msg wakes it with --resume <the same id>, the old chat there, and the message delivered"
run owner sidecar stop helper
[ "$rc" = 0 ] || fail "stop after the wake: exit $rc: $out"
gone_within "$HPID" 15 "stop after the wake"

m="$(mark)"
run_split owner sidecar new helper --harness my-local --json
[ "$rc" = 0 ] || fail "new on the stopped helper: exit $rc: $out $err"
json_is "new on the stopped helper" "$out" '.ok == true and .resumed == true and .conversationId == "'"$CID"'" and .resumable == true and .startedFresh == false and .freshReason == null'
await "$m" '.event == "start"' 30 "the reopen"
json_is "the reopen's start" "$got" '.resume == "'"$CID"'" and .session_id == null'
HPID="$(jq -r .pid <<<"$got")"
ok "new on its name resumes it: resumed true, the same conversation"
run owner sidecar stop helper
[ "$rc" = 0 ] || fail "stop after the reopen: exit $rc: $out"
gone_within "$HPID" 15 "stop after the reopen"

run owner sidecar archive helper
[ "$rc" = 0 ] || fail "sidecar archive: exit $rc: $out"
has "$out" "archived $WS/helper"
LIST="$(owner sidecar list --json)" || fail "sidecar list after archive: $LIST"
[ -z "$(row "$LIST" helper)" ] || fail "archived, and still listed: $LIST"
ok "archive takes it off the list"

step "6. stopped before its id counted (600 s now): fresh, with the same id"
m="$(mark)"
run_split owner sidecar new quick --harness my-local --json
[ "$rc" = 0 ] || fail "new quick: exit $rc: $out $err"
json_is "new quick" "$out" '.ok == true and .resumable == true and .startedFresh == false and .freshReason == null'
QCID="$(jq -r '.conversationId // empty' <<<"$out")"
[ -n "$QCID" ] || fail "new quick: no conversationId: $out"
await "$m" '.event == "start" and .session_id == "'"$QCID"'"' 20 "quick's start"
HPID="$(jq -r .pid <<<"$got")"
run owner sidecar stop quick
[ "$rc" = 0 ] || fail "stop quick: exit $rc: $out"
gone_within "$HPID" 15 "stop quick"
m="$(mark)"
run_split owner sidecar new quick --harness my-local --json
[ "$rc" = 0 ] || fail "reopen quick --json: exit $rc: $out $err"
json_is "reopen quick" "$out" '.ok == true and .resumed == false and .resumable == true and .startedFresh == true and .freshReason == "conversation_not_captured" and .conversationId == "'"$QCID"'"'
await "$m" '.event == "start"' 30 "quick's fresh start"
json_is "quick's fresh start" "$got" '.session_id == "'"$QCID"'" and .resume == null and (any(.argv[]; . == "--resume") | not)'
HPID="$(jq -r .pid <<<"$got")"
ok "reopened before its id counted: startedFresh, conversation_not_captured, --session-id <the same id>, no --resume"
run owner sidecar stop quick
[ "$rc" = 0 ] || fail "stop quick again: exit $rc: $out"
gone_within "$HPID" 15 "stop quick again"
m="$(mark)"
run_split owner sidecar new quick --harness my-local
[ "$rc" = 0 ] || fail "reopen quick: exit $rc: $out $err"
has "$err" "started fresh $WS/quick"; has "$err" "its earlier conversation was not captured"
await "$m" '.event == "start"' 30 "quick's second fresh start"
HPID="$(jq -r .pid <<<"$got")"
ok "reopen without --json says on stderr that its earlier conversation was not captured"
run owner sidecar stop quick
[ "$rc" = 0 ] || fail "stop quick a third time: exit $rc: $out"
gone_within "$HPID" 15 "stop quick a third time"
run owner sidecar archive quick
[ "$rc" = 0 ] || fail "archive quick: exit $rc: $out"

# ── a profile without a conversation part ────────────────────────────
step "7. my-fresh: no conversation to resume, said plainly"
m="$(mark)"
run_split owner sidecar new oc --harness my-fresh --brief-text "Answer pings."
[ "$rc" = 0 ] || fail "new oc: exit $rc: $out $err"
[ "$out" = "$WS/oc" ] || fail "new oc prints its address on stdout, not: $out"
has "$err" "note: "; has "$err" "does not support resuming past conversations; stopping and reopening will start a fresh chat."
await "$m" '.event == "start"' 20 "oc's start"
json_is "oc's start" "$got" '.session_id == null and .resume == null'
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | contains(".k2/sidecars/oc/BRIEF.md"))' 60 "oc's brief pointer"
r="$(row "$(owner sidecar list --json)" oc)"
json_is "oc in the list" "$r" '.state == "live" and .resumable == false and .conversationId == null'
ok "opens, says on stderr that it won't resume, mints no conversation"
run owner sidecar stop oc
[ "$rc" = 0 ] || fail "stop oc: exit $rc: $out"
gone_within "$HPID" 15 "stop oc"

m="$(mark)"
run_split owner sidecar new oc --harness my-fresh --json
[ "$rc" = 0 ] || fail "reopen oc --json: exit $rc: $out $err"
json_is "reopen oc" "$out" '.ok == true and .address == "'"$WS/oc"'" and .resumed == false and .resumable == false and .startedFresh == true and .freshReason == "profile_no_conversation"'
await "$m" '.event == "start"' 30 "oc's fresh start"
json_is "oc's fresh start" "$got" '.session_id == null and .resume == null and .resumed_messages == 0'
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | contains("'"$WS/oc"'")) and (.text | contains(".k2/sidecars/oc/BRIEF.md"))' 60 "the brief re-sent on a fresh start"
ok "reopen: startedFresh true, freshReason profile_no_conversation, the brief re-sent"
run owner sidecar stop oc
[ "$rc" = 0 ] || fail "stop oc again: exit $rc: $out"
gone_within "$HPID" 15 "stop oc again"

# Without a brief of its own the line says it started fresh, and names no
# brief (the CLI says "brief re-sent" only for a brief this call brings);
# the old brief's pointer still reaches it.
m="$(mark)"
run_split owner sidecar new oc --harness my-fresh
[ "$rc" = 0 ] || fail "reopen oc: exit $rc: $out $err"
has "$err" "started fresh $WS/oc (my-fresh)"; has "$err" "does not resume past conversations."
hasnt "$err" "brief re-sent"
await "$m" '.event == "start"' 30 "oc's second fresh start"
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | contains(".k2/sidecars/oc/BRIEF.md"))' 60 "the old brief's pointer on a reopen without a brief"
ok "reopen without --json says on stderr that it started fresh, and its old brief is pointed at again"
run owner sidecar stop oc
[ "$rc" = 0 ] || fail "stop oc a third time: exit $rc: $out"
gone_within "$HPID" 15 "stop oc a third time"

# With a brief of its own: the same line ends "; brief re-sent.", and the
# new brief is the one it reads.
m="$(mark)"
run_split owner sidecar new oc --harness my-fresh --brief-text "Answer pings, and say pong."
[ "$rc" = 0 ] || fail "reopen oc with a brief: exit $rc: $out $err"
has "$err" "started fresh $WS/oc (my-fresh)"; has "$err" "does not resume past conversations; brief re-sent."
has "$(cat "$WSP/.k2/sidecars/oc/BRIEF.md")" "say pong."
await "$m" '.event == "start"' 30 "oc's fresh start with a brief"
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | contains(".k2/sidecars/oc/BRIEF.md"))' 60 "the new brief's pointer"
ok "reopen with --brief-text says on stderr that it started fresh and the brief was re-sent"
run owner sidecar stop oc
[ "$rc" = 0 ] || fail "stop oc a fourth time: exit $rc: $out"
gone_within "$HPID" 15 "stop oc a fourth time"

m="$(mark)"
run owner msg "$WS/oc" "ping"
[ "$rc" = 0 ] || fail "msg oc: exit $rc: $out"
await "$m" '.event == "start"' 60 "oc's wake"
json_is "oc's wake" "$got" '.session_id == null and .resume == null and .resumed_messages == 0'
HPID="$(jq -r .pid <<<"$got")"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | contains(".k2/sidecars/oc/BRIEF.md"))' 60 "the brief re-sent on a wake"
await "$m" '.event == "message" and .pid == '"$HPID"' and (.text | test("\\bping\\b"))' 60 "the message that woke it"
thread_has "$WS/oc" "pong" 30
ok "k5 msg wakes it fresh: the brief re-sent, then the message, answered in its Thread"
run owner sidecar stop oc
[ "$rc" = 0 ] || fail "stop oc after the wake: exit $rc: $out"
gone_within "$HPID" 15 "stop oc after the wake"
run owner sidecar archive oc
[ "$rc" = 0 ] || fail "archive oc: exit $rc: $out"
has "$out" "archived $WS/oc"

# ── approvals ────────────────────────────────────────────────────────
step "8. approvals: an env that approves by itself"
run owner model draft my-approver --command "'$HARNESS'" "${COMMON[@]}" env.GOOSE_MODE=auto
[ "$rc" != 0 ] || fail "a draft with GOOSE_MODE=auto in its env was saved: $out"
has "$out" "goose approves every tool call"
run owner model show my-approver
[ "$rc" != 0 ] || fail "the refused draft is there: $out"
ok "a new draft whose env approves tool calls by itself is refused, and nothing is saved"

# An agent without skip power: a Primary on a program of its own with no
# skip flag, allowed to manage its sidecars.
B="$SANDBOX_HOME/work/boss"
run owner preset add --id boss-agent --command boss-agent
[ "$rc" = 0 ] || fail "preset add boss-agent: exit $rc: $out"
run owner agent hire "$B" --name Boss --agent boss-agent --launch --json
[ "$rc" = 0 ] || fail "hire Boss: exit $rc: $out"
for _ in $(seq 1 100); do [ -s "$WORK/boss.env" ] && break; sleep 0.1; done
[ -s "$WORK/boss.env" ] || fail "Boss's program never started"
if grep -qx -e --dangerously-skip-permissions -e --yolo "$WORK/boss.argv"; then fail "Boss runs with skip power: $(tr '\n' ' ' <"$WORK/boss.argv")"; fi
PASSPORT="$(sed -n 's/^K[25]_HOOK_TOKEN=//p' "$WORK/boss.env" | head -1)"
ASID="$(sed -n 's/^K[25]_SESSION_ID=//p' "$WORK/boss.env" | head -1)"
[ -n "$PASSPORT" ] && [ -n "$ASID" ] || fail "Boss's program got no passport"
run owner sidecar access on --workspace boss
[ "$rc" = 0 ] || fail "sidecar access on for boss: exit $rc: $out"
as_boss() {
    (cd "$B" && env -i HOME="$SANDBOX_HOME" PATH="$PATH" TERM=dumb K2_AIRGAP=1 \
        K2_HOST=127.0.0.1 K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_SESSION_ID="$ASID" K2_PROJECT_PATH="$B" \
        K5_HOST=127.0.0.1 K5_PORT="$K2SO_PORT" K5_HOOK_TOKEN="$PASSPORT" K5_SESSION_ID="$ASID" K5_PROJECT_PATH="$B" \
        K2_HOOK_SOCK="$WORK/not-a-socket.sock" K5_HOOK_SOCK="$WORK/not-a-socket.sock" "$K2_CLI" "$@")
}
m="$(mark)"
run as_boss sidecar new plain --harness my-fresh --json
[ "$rc" = 0 ] || fail "Boss opens a my-fresh sidecar before its preset approves anything: exit $rc: $out"
await "$m" '.event == "start"' 20 "Boss's plain sidecar"
HPID="$(jq -r .pid <<<"$got")"
run owner sidecar stop plain --workspace boss
[ "$rc" = 0 ] || fail "stop Boss's plain sidecar: exit $rc: $out"
gone_within "$HPID" 15 "stop Boss's plain sidecar"
ok "an agent without skip power opens a sidecar of my-fresh as it is"

# A shipped goose the same agent opens asks before tool calls, and still
# does after a refresh (and its process is a new one).
m="$(mark)"
run as_boss sidecar new gz --harness goose --json
[ "$rc" = 0 ] || fail "Boss opens a goose sidecar: exit $rc: $out"
json_is "Boss's goose" "$out" '.ok == true and .source == "shipped" and .harness == "goose"'
GPG="$(jq -r '.paneGroupId // empty' <<<"$out")"
[ -n "$GPG" ] || fail "Boss's goose: no paneGroupId: $out"
await "$m" '.event == "start" and (.argv | index("session")) == 0' 20 "Boss's goose start"
json_is "Boss's goose start" "$got" '.goose_mode == "approve"'
GPID="$(jq -r .pid <<<"$got")"
m="$(mark)"
resp="$(curl -sS -X POST "http://127.0.0.1:$K2SO_PORT/cli/sessions/v2/refresh?token=$K2SO_TOKEN" -H 'content-type: application/json' \
    -d "$(jq -nc --arg a "tab-$GPG" --arg c "$B" '{agent_name: $a, cwd: $c}')")" || fail "v2/refresh of Boss's goose: $resp"
hasnt "$resp" '"error"'
await "$m" '.event == "start" and .pid != '"$GPID"'' 30 "the refreshed goose's start"
json_is "the refreshed goose" "$got" '.goose_mode == "approve"'
gone_within "$GPID" 15 "the goose before its refresh"
run owner sidecar stop gz --workspace boss
[ "$rc" = 0 ] || fail "stop Boss's goose: exit $rc: $out"
ok "a goose sidecar of an agent without skip power has GOOSE_MODE=approve, also after a v2/refresh"
run owner preset set my-fresh --env GOOSE_MODE=auto
[ "$rc" = 0 ] || fail "preset set my-fresh --env GOOSE_MODE=auto: exit $rc: $out"
m="$(mark)"
run as_boss sidecar new risky --harness my-fresh --json
[ "$rc" = 3 ] || fail "an agent without skip power opened a harness whose env approves by itself: exit $rc: $out"
has "$out" "GOOSE_MODE"; has "$out" "skips approvals"
[ -z "$(since "$m" '.event == "start"')" ] || fail "the refused sidecar started: $(since "$m" '.event == "start"')"
ok "with GOOSE_MODE=auto in its preset env, the same agent gets 403 and nothing starts"

# ── sessions new ─────────────────────────────────────────────────────
step "9. sessions new --cli <a custom harness>"
m="$(mark)"
run_split owner sessions new sn --cli my-local --json
[ "$rc" = 0 ] || fail "sessions new sn --cli my-local: exit $rc: $out $err"
json_is "sessions new sn" "$out" '.ok == true and .address == "'"$WS/sn"'" and .harness == "my-local" and .source == "profile"'
await "$m" '.event == "start" and .session_id != null' 20 "sn's start"
HPID="$(jq -r .pid <<<"$got")"
run owner sessions stop sn
[ "$rc" = 0 ] || fail "sessions stop sn: exit $rc: $out"
gone_within "$HPID" 15 "sessions stop sn"
ok "k5 sessions new --cli my-local opens it as a sidecar, and sessions stop stops it"

# ── a path of one's own ──────────────────────────────────────────────
step "10. a harness at a path of the person's own, outside the shim folder"
OWN="$WORK/tools/bin/own-harness"
mkdir -p "$(dirname "$OWN")"
cp "$ROOT/tests/fakes/model/harness.py" "$OWN"
chmod 755 "$OWN"
# With the guard lifted, any claude the daemon would start by name is this
# one: it answers the daemon's version probe, and says so for anything else
# (nothing of ours may start a claude here).
printf '#!/bin/sh\ncase "$1" in --version|-v|version) echo 0.0.0-stub; exit 0 ;; esac\necho "$@" >>"%s/claude-by-name"\nexit 1\n' "$WORK" >"$WORK/cli/claude"
chmod 755 "$WORK/cli/claude"
unset K2_TEST_AGENT_SHIM_DIR
export K2_TEST_ALLOW_REAL_AGENT=1
sandbox_daemon_restart daemon-3.log
run owner model draft my-own --command "'$OWN'" "${COMMON[@]}" chat-id-flag=--session-id "reopen=--resume {id}"
[ "$rc" = 0 ] || fail "draft my-own: exit $rc: $out"
m="$(mark)"
run owner model test my-own --minutes 4
printf '%s\n' "$out"
[ "$rc" = 0 ] || fail "test my-own (its program at $OWN): exit $rc"
hasnt "$out" "Fails"
await "$m" '.event == "start"' 5 "test my-own's start"
run owner model add my-own --why "a harness at a path of its own"
[ "$rc" = 0 ] || fail "add my-own: exit $rc: $out"
m="$(mark)"
run_split owner sidecar new own --harness my-own --json
[ "$rc" = 0 ] || fail "new own: exit $rc: $out $err"
json_is "new own" "$out" '.ok == true and .source == "profile" and .resumable == true and .startedFresh == false'
await "$m" '.event == "start"' 20 "own's start"
HPID="$(jq -r .pid <<<"$got")"
run owner sidecar stop own
[ "$rc" = 0 ] || fail "stop own: exit $rc: $out"
gone_within "$HPID" 15 "stop own"
[ ! -e "$WORK/claude-by-name" ] || fail "with the guard lifted the daemon started a claude by name: $(cat "$WORK/claude-by-name")"
ok "drafted by its full path outside any shim folder: tested, added and opened as a sidecar"

counts
echo "sidecar_open_ended_e2e ($BRAND_CLI): $pass passed"
