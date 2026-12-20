#!/usr/bin/env bash
# `k2 model` end to end (0.47.7): an agent's way from "the model in this
# computer's Ollama" to a message answered in a Thread, with the real daemon
# and the real command line. Stand-ins: a model server (tests/fakes/model/
# ollama.py) and a terminal agent with Qwen Code's flags (qwen.py); nothing
# is downloaded.
#
#   bash tests/cli/model_e2e.sh            run the checks
#   bash tests/cli/model_e2e.sh --serve    stand it all up and keep it: prints
#                                          a line to paste that makes a shell
#                                          an agent's there (Ctrl-C ends it)
#   bash tests/cli/model_e2e.sh --real <folder> <program> [<LLM>]
#                                          the same way with a real program
#                                          (in <folder>) and the Ollama at
#                                          $OLLAMA_HOST: prints what an agent
#                                          and its person see
#                                          (tests/rigs/model-real.sh)
#
#   bash tests/cli/model_e2e.sh --cloud <folder> [<key file>]
#                                          Qwen Code (in <folder>) with a real
#                                          provider, $CLOUD_URL and $CLOUD_LLM:
#                                          no key, a wrong key, and with a key
#                                          file the real one, $REAL_MESSAGES
#                                          messages in a Thread (10). The key
#                                          is read from the file only
#
# Run against either CLI: K5_CLI_UNDER_TEST=<k5 binary> for the native one.
# Sandbox daemon under a temp HOME (worktree build), air-gapped.
# Build first: cargo build -p k2-daemon (CARGO_TARGET_DIR honoured).
# cli-parity-timeout: 1200
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v jq >/dev/null || { echo "FAIL: jq is required" >&2; exit 1; }
SERVE=0; [ "${1:-}" = --serve ] && SERVE=1
REAL=""; REAL_PROGRAM=""; REAL_LLM=""; REAL_OLLAMA="${OLLAMA_HOST:-}"
if [ "${1:-}" = --real ]; then
    REAL="${2:?--real takes the folder the program is in}"; REAL_PROGRAM="${3:?and the program}"; REAL_LLM="${4:-}"
    [ -n "$REAL_OLLAMA" ] || { echo "FAIL: --real needs OLLAMA_HOST" >&2; exit 1; }
fi
CLOUD=0; KEY_FILE=""
if [ "${1:-}" = --cloud ]; then
    CLOUD=1; REAL="${2:?--cloud takes the folder Qwen Code is in}"; KEY_FILE="${3:-}"; REAL_OLLAMA=127.0.0.1:9
    [ -z "$KEY_FILE" ] || [ -s "$KEY_FILE" ] || { echo "FAIL: no key in $KEY_FILE" >&2; exit 1; }
fi

# The test process's own K2 variables only (never a CLI call of ours).
for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO|K5)_' || true); do unset "$v"; done
export K2_AIRGAP=1

# Where an installer would put things. Not under /tmp: K2 treats a program
# there as anybody's to change, and asks the owner.
WORK="$(mktemp -d "${CARGO_TARGET_DIR:-$ROOT/target}/model-e2e-XXXXXX")"
BIN="$WORK/node_modules/.bin"
mkdir -p "$BIN" "$WORK/cli"
if [ -n "$REAL" ]; then cp -R "$REAL/." "$BIN/"; else
    # As npm installs it: a link to a program inside its package.
    mkdir -p "$BIN/../@qwen-code/qwen-code"
    cp "$ROOT/tests/fakes/model/qwen.py" "$BIN/../@qwen-code/qwen-code/cli.js"; chmod +x "$BIN/../@qwen-code/qwen-code/cli.js"
    printf '{"name":"@qwen-code/qwen-code","version":"0.30.6"}\n' >"$BIN/../@qwen-code/qwen-code/package.json"
    ln -s ../@qwen-code/qwen-code/cli.js "$BIN/qwen"
fi
printf '#!/bin/sh\ncase "$1" in --version|-v|version) echo 0.0.0-shim; exit 0 ;; esac\nenv >"%s/claude.env"\nexec cat\n' "$WORK" >"$BIN/claude"
chmod +x "$BIN"/*
for n in k2 k5; do ln -s "$K2_CLI" "$WORK/cli/$n"; done
# The ollama command, which `find` may say to run.
if [ -n "$REAL" ]; then ln -s "$BIN/ollama" "$WORK/cli/ollama"; else cp "$ROOT/tests/fakes/model/ollama.py" "$WORK/cli/ollama"; chmod +x "$WORK/cli/ollama"; fi
export PATH="$WORK/cli:$PATH" K2_TEST_AGENT_SHIM_DIR="$BIN"

OLLAMA_PID=""
# The daemon looks where OLLAMA_HOST says, as a person who moved theirs.
if [ -n "$REAL" ]; then
    export OLLAMA_HOST="$REAL_OLLAMA"
else
    python3 "$ROOT/tests/fakes/model/ollama.py" "$WORK/ollama.port" &
    OLLAMA_PID=$!
    for _ in $(seq 1 50); do [ -s "$WORK/ollama.port" ] && break; sleep 0.1; done
    [ -s "$WORK/ollama.port" ] || { echo "FAIL: the model server stand-in never started" >&2; exit 1; }
    OLLAMA_HOST="127.0.0.1:$(cat "$WORK/ollama.port")"
    export OLLAMA_HOST
fi

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; [ -z "$OLLAMA_PID" ] || kill "$OLLAMA_PID" 2>/dev/null || true; rm -rf "$WORK"' EXIT

k2() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_PORT="$K2SO_PORT" "$K2_CLI" "$@"
}
# A person's message as the app's compose bar sends it: typed to the agent.
# (`k5 thread` from a person's shell is only kept in the Thread.)
person_says() { # <addr> <text>
    jq -nc --arg a "$1" --arg t "$2" '{addr: $a, text: $t, via: "compose"}' |
        curl -sS --fail-with-body -X POST "http://127.0.0.1:$K2SO_PORT/cli/thread/post?token=$K2SO_TOKEN" -H 'content-type: application/json' -d @-
}
A="$SANDBOX_HOME/work/helper"
mkdir -p "$SANDBOX_HOME/work"
k2 agent hire "$A" --name "Helper" --json >"$WORK/hire.json" || { echo "FAIL: hire: $(cat "$WORK/hire.json")" >&2; exit 1; }
k2 agent restart "$A" --harness claude --json >/dev/null || { echo "FAIL: the agent's chat didn't start" >&2; exit 1; }
for _ in $(seq 1 100); do [ -s "$WORK/claude.env" ] && break; sleep 0.1; done
PASSPORT="$(sed -n 's/^K[25]_HOOK_TOKEN=//p' "$WORK/claude.env" | head -1)"
SID="$(sed -n 's/^K[25]_SESSION_ID=//p' "$WORK/claude.env" | head -1)"
[ -n "$PASSPORT" ] && [ -n "$SID" ] || { echo "FAIL: the agent's chat got no passport" >&2; exit 1; }
AGENT_ENV=(HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_SESSION_ID="$SID" K2_HOOK_SOCK="$WORK/not-a-socket.sock" K2_PROJECT_PATH="$A" OLLAMA_HOST="$OLLAMA_HOST" TERM="${TERM:-dumb}")

if [ "$SERVE" = 1 ]; then
    # One command that runs anything as the agent: a reader whose shell
    # forgets its environment between calls needs no more. Its PATH holds
    # this server's two names and the system, nothing of the person's.
    {
        printf '#!/bin/bash\ncd %q && exec env -i' "$A"
        printf ' %q' "${AGENT_ENV[@]}"
        printf ' PATH=%q' "$WORK/cli:/usr/bin:/bin:/usr/sbin:/sbin"
        printf ' "$@"\n'
    } >"$WORK/as-agent"
    printf '#!/bin/bash\n# answer <card> <Allow|Deny>\ncurl -sS --fail-with-body -X POST "http://127.0.0.1:%s/cli/thread/answer?token=%s" -H "content-type: application/json" -d "{\\"addr\\":\\"helper\\",\\"id\\":\\"$1\\",\\"answer\\":\\"$2\\"}"\n' "$K2SO_PORT" "$K2SO_TOKEN" >"$WORK/answer"
    chmod 700 "$WORK/as-agent" "$WORK/answer"
    printf 'READY: a throwaway server with a stand-in Ollama.\nThe agent, one command at a time:\n  %q k5 model --help\nThe owner, for a card it puts up:\n  %q <card> Allow\nCtrl-C (or kill %s) ends it and removes both.\n' "$WORK/as-agent" "$WORK/answer" "$$"
    while :; do sleep 1; done
fi

as_agent() { (cd "$A" && env -i "${AGENT_ENV[@]}" "$K2_CLI" "$@"); }
# The owner's Allow on a card of the helper's Thread: refused or unanswered fails.
allow() { # <card>
    [ -n "$1" ] && [ "$1" != null ] || fail "no card to allow"
    curl -sS --fail-with-body -X POST "http://127.0.0.1:$K2SO_PORT/cli/thread/answer?token=$K2SO_TOKEN" -H 'content-type: application/json' \
        -d "{\"addr\":\"helper\",\"id\":\"$1\",\"answer\":\"Allow\"}" >"$WORK/allow.json" || fail "the owner's Allow: $(cat "$WORK/allow.json")"
}
pass=0
fail() { echo "FAIL: $*" >&2; echo "--- daemon log tail" >&2; tail -40 "$SANDBOX_HOME/daemon.log" >&2; exit 1; }
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }
run() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
has() { grep -Fq -- "$2" <<<"$1" || fail "missing '$2' in: $1"; }
hasnt() { if grep -Fq -- "$2" <<<"$1"; then fail "unexpected '$2' in: $1"; fi; }
# Do what `find` says under "Next": the lines it prints, in the agent's shell.
# The last one is the draft. Sets $next to all of them, $id to its id.
follow() { # <what find printed>
    next="$(sed -n '/^Next: /,$p' <<<"$1" | sed -n -e 's/^Next: \(k[25] .*\)/\1/p' -e 's/^  \(printf .*\)/\1/p' -e 's/^  \(k[25] .*\)/\1/p')"
    id="$(sed -n 's/.* model draft \([^ ]*\) .*/\1/p' <<<"$next" | head -1)"
    [ -n "$id" ] || fail "find says nothing to run next: $1"
    printf '\n$ %s\n' "$next"
    run in_agents_shell "$next"
}
in_agents_shell() { (cd "$A" && env -i "${AGENT_ENV[@]}" bash -ec "$1"); }
show() { printf '$ %s\n%s\n(exit %s)\n\n' "$1" "$out" "$rc"; }

if [ "$CLOUD" = 1 ]; then
    URL="${CLOUD_URL:-https://openrouter.ai/api/v1}"; LLM="${CLOUD_LLM:-qwen/qwen3.7-flash}"
    # The key may stand nowhere but in the vault: not in what is printed, K2's
    # log, the Thread, or any other file of this server.
    nowhere() { # <key file> <what was printed>
        ! grep -Fq -f "$1" <<<"$2" || fail "the key is in what was printed"
        ! grep -Fq -f "$1" "$SANDBOX_HOME/daemon.log" || fail "the key is in K2's log"
        local threads; threads="$(k2 thread helper --json)" || fail "the helper's Thread can't be read"
        if [ -d "$SANDBOX_HOME/work/writer" ]; then threads+="$(k2 thread writer --json)" || fail "the writer's Thread can't be read"; fi
        ! grep -Fq -f "$1" <<<"$threads" || fail "the key is in a Thread"
        local at; at="$(grep -rlF -f "$1" "$SANDBOX_HOME" 2>/dev/null | head -5 || true)"
        [ -z "$at" ] || fail "the key is in: $at"
    }
    save_key() { k2 vault set OPENAI_API_KEY --scope ws:helper --delivery env <"$1" >"$WORK/vault.out" 2>&1 || fail "saving the key: $(cat "$WORK/vault.out")"; }
    run as_agent model draft cloud --from qwen-code "args=--auth-type openai --openai-base-url $URL --model $LLM" secret=OPENAI_API_KEY name=Cloud; show "model draft cloud"
    [ "$rc" = 0 ] || fail "draft"
    echo "--- no key yet"; run as_agent model test cloud --minutes 2; show "model test cloud"
    [ "$rc" = 1 ] || fail "no key: exit $rc"; has "$out" "it needs OPENAI_API_KEY"
    echo "--- a wrong key"; (umask 077; printf 'sk-or-v1-%s' "$(od -An -tx1 -N32 /dev/urandom | tr -d ' \n')" >"$WORK/wrong.key")
    save_key "$WORK/wrong.key"; run as_agent model test cloud --minutes 3; show "model test cloud"
    nowhere "$WORK/wrong.key" "$out"
    [ "$rc" = 1 ] || fail "a wrong key: exit $rc"; has "$out" "its provider refused the key"
    run as_agent model show cloud; [ "$rc" = 0 ] || fail "show: exit $rc: $out"; nowhere "$WORK/wrong.key" "$out"
    ok "a wrong key is told in one sentence, and stands nowhere"
    [ -n "$KEY_FILE" ] || { echo "model_e2e --cloud: no key file, so only the failures were tried"; exit 0; }

    echo "--- the real key"; save_key "$KEY_FILE"; passed=0
    for _ in $(seq 1 "${REAL_TESTS:-3}"); do run as_agent model test cloud --minutes 5; show "model test cloud"; [ "$rc" != 0 ] || passed=$((passed + 1)); nowhere "$KEY_FILE" "$out"; done
    echo "--- tests passed: $passed of ${REAL_TESTS:-3}"; [ "$passed" = "${REAL_TESTS:-3}" ] || fail "model test"
    run as_agent model add cloud --why "you asked for a cloud model"; show "model add cloud"; [ "$rc" = 0 ] || fail "add"
    card="$(k2 thread helper --json | jq -r '[.items[]?.doc | select(.choice.action.view != null)] | last | .id')"
    k2 thread helper --json | jq '[.items[]?.doc | select(.choice.action.view != null)] | last | .choice.action.view | {whatChanges, consequences, values}'
    allow "$card"
    k2 agent hire "$SANDBOX_HOME/work/writer" --name Writer --agent cloud --json >"$WORK/hire-c.json" || fail "hire on it: $(cat "$WORK/hire-c.json")"
    k2 vault set OPENAI_API_KEY --scope ws:writer --delivery env <"$KEY_FILE" >/dev/null 2>&1 || fail "the writer's key"
    printf 'kestrel is the code word\n' >"$SANDBOX_HOME/work/writer/notes.txt"
    k2 agent restart "$SANDBOX_HOME/work/writer" --json >"$WORK/restart.json" 2>&1 || fail "the writer's restart: $(cat "$WORK/restart.json")"
    from_writer() { k2 thread writer --json | jq "[.items[]?.doc | select(.choice == null and .author.kind != \"owner\")] | $1"; }
    right=0; asked=0; n="${REAL_MESSAGES:-10}"; need=$(((n * 9 + 9) / 10))
    while [ "$asked" -lt "$n" ] && [ $((right + n - asked)) -ge "$need" ]; do
        case $((asked % 3)) in
            0) ask="What is $((asked + 17)) plus 25? Answer with the number."; word="$((asked + 42))" ;;
            1) ask="What is the first word in the file notes.txt?"; word=kestrel ;;
            *) ask="Good morning! Are you there?"; word="" ;;
        esac
        before="$(from_writer length)"; t0=$SECONDS; person_says writer "$ask" >/dev/null || fail "a person's message"
        while [ "$(from_writer length)" -le "$before" ] && [ $((SECONDS - t0)) -lt 300 ]; do sleep 1; done
        said="$(from_writer ".[$before:] | map(.body) | join(\" / \")" | tr -d '"')"; asked=$((asked + 1))
        if [ -n "$said" ] && grep -qi -- "${word:-[a-z]}" <<<"$said"; then right=$((right + 1)); mark=right; else mark=WRONG; fi
        printf '%-5s %3d s  %s  ->  %s\n' "$mark" $((SECONDS - t0)) "$ask" "${said:0:160}"
    done
    k2 thread writer >/dev/null; nowhere "$KEY_FILE" "$said"
    echo "RESULT $LLM: $right of $asked right in the Thread, needs $need of $n"; [ "$right" -ge "$need" ] || fail "below the bar"
    ok "a cloud model answers in its Thread"; exit 0
fi

if [ -n "$REAL" ]; then
    say() { printf '\n\n%s $ k5 %s\n' "$(date +%H:%M:%S)" "$*"; }
    step() { say "$@"; run as_agent "$@"; printf '%s\n(exit %s)\n' "$out" "$rc"; }
    step model find
    if [ -n "$REAL_LLM" ]; then
        id=mine; step model draft mine --from "$REAL_PROGRAM" --llm "$REAL_LLM"
    else
        follow "$out"; printf '%s\n(exit %s)\n' "$out" "$rc"
    fi
    [ "$rc" = 0 ] || fail "draft"
    # What an LLM does differs from run to run: several tests say more than one.
    passed=0
    for _ in $(seq 1 "${REAL_TESTS:-1}"); do step model test "$id" --minutes 20; [ "$rc" != 0 ] || passed=$((passed + 1)); done
    printf '\n--- tests passed: %s of %s\n' "$passed" "${REAL_TESTS:-1}"
    [ "$passed" -gt 0 ] || fail "test"
    # The smaller sizes `find` gives a computer with less memory.
    for size in ${REAL_CONTEXTS:-}; do
        run in_agents_shell "printf 'FROM %s\nPARAMETER num_ctx %s\n' '$REAL_LLM_NAME' $size > Modelfile && ollama create size-$size -f Modelfile"
        [ "$rc" = 0 ] || fail "ollama create: $out"
        step model draft "size$size" --from "$REAL_PROGRAM" --llm "size-$size"; [ "$rc" = 0 ] || fail "draft with $size"
        n=0; for _ in $(seq 1 "${REAL_TESTS:-1}"); do step model test "size$size" --minutes 20; [ "$rc" != 0 ] || n=$((n + 1)); done
        printf '\n--- with %s tokens, tests passed: %s of %s\n' "$size" "$n" "${REAL_TESTS:-1}"
        as_agent model draft "size$size" --discard >/dev/null
    done
    step model add "$id" --why "you asked for your Ollama model"; [ "$rc" = 0 ] || fail "add"
    echo; echo "--- the card on the person's Thread"
    k2 thread helper --json | jq '[.items[]?.doc | select(.choice.action.view != null)] | last | .choice.action.view | {setting, whatChanges, consequences, values, why, approvers}'
    card="$(k2 thread helper --json | jq -r '[.items[]?.doc | select(.choice.action.view != null)] | last | .id')"
    echo "--- the owner clicks Allow on $card"; allow "$card"
    step model list; [ "$rc" = 0 ] || fail "list"
    B="$SANDBOX_HOME/work/writer"
    say agent hire writer --agent "$id" --launch
    k2 agent hire "$B" --name "Writer" --agent "$id" --launch || fail "hire on it"
    printf '\n--- the person writes to it: What is 17 plus 25? Answer with the number.\n'
    person_says writer "What is 17 plus 25? Answer with the number." || fail "a person's message"
    began=$SECONDS answered=0
    while [ $((SECONDS - began)) -lt 1200 ]; do
        [ "$(k2 thread writer --json | jq '[.items[]?.doc | select(.choice == null)] | length')" -ge 2 ] && { answered=1; break; }
        sleep 3
    done
    echo "--- the Thread, after $((SECONDS - began)) s"; k2 thread writer
    k2 thread writer --json | jq -c '.items[]?.doc | {from, body}'
    step model show "$id"; [ "$rc" = 0 ] || fail "show"
    [ "$answered" = 1 ] || fail "no answer in the writer's Thread in 1200 s"
    exit 0
fi

echo "== 1. find: what this computer has, and the line to run next =="
run as_agent model find; show "model find"
[ "$rc" = 0 ] || fail "find: exit $rc"
has "$out" "qwen-code   Qwen Code  installed ($BIN/qwen)"
has "$out" "opencode    OpenCode   not installed: npm install -g opencode-ai"
has "$out" "can run commands with goose; with more room also with qwen-code, opencode (it holds 4096 tokens now)"
has "$out" "too weak: it can't use tools"
has "$out" "Next: give qwen3:8b more room"
has "$out" "has passed K"; has "$out" "Expect its test to fail"
ok "the program, the LLMs, what a fresh Ollama lacks, and what to run next"

echo "== 2. a too-weak LLM is refused in words =="
run as_agent model draft chat --from qwen-code --llm gemma3:1b
[ "$rc" = 1 ] || fail "gemma3:1b: exit $rc: $out"
has "$out" "can't run a command or answer in a Thread"; has "$out" "No other LLM here would do"
run as_agent model draft chat --from qwen-code --llm gemma3:1b --anyway
[ "$rc" = 0 ] || fail "--anyway: $out"; has "$out" "never answers in a Thread"; hasnt "$out" "send-keys"
run as_agent model draft chat --discard
[ "$rc" = 0 ] || fail "discard: $out"
run as_agent model draft x --from qwen-code --llm no-such
[ "$rc" = 4 ] || fail "an LLM that isn't here: exit $rc: $out"; has "$out" "there are: qwen3:8b, gemma3:1b"
ok "refused with what would do instead; --anyway is a terminal to chat in"

echo "== 3. draft, and test: a real start, a real message =="
run as_agent model draft qwen-local --from qwen-code --llm qwen3:8b
[ "$rc" = 1 ] || fail "4096 tokens are too few for qwen-code: $out"; has "$out" "ollama create qwen3-8b-agent"
has "$out" "Goose would ask for more room itself, but it isn't installed here."; hasnt "$out" "--from goose"
run as_agent model find; follow "$out"; printf '%s\n' "$out"
[ "$rc" = 0 ] && [ "$id" = qwen-local ] || fail "draft: $out"
has "$out" "Nobody can use it yet"; has "$out" "LLM                 qwen3-8b-agent"
run as_agent model show qwen-local; [ "$rc" = 0 ] || fail "show: $out"
has "$out" "http://$OLLAMA_HOST/v1"; has "$out" "--model qwen3-8b-agent --exclude-tools tool_search,tool_call,"
run as_agent model find; [ "$rc" = 0 ] || fail "find: $out"
grep -Eq '^  qwen3-8b-agent +can run commands' <<<"$out" || fail "more room, and still not good: $out"
has "$out" "model draft qwen-local --from qwen-code --llm qwen3-8b-agent"
run as_agent model add qwen-local --why "you asked"
[ "$rc" = 1 ] || fail "add before a test: exit $rc: $out"; has "$out" "model test qwen-local"
run as_agent model test qwen-local; show "model test qwen-local"
[ "$rc" = 0 ] || fail "test: exit $rc"
for line in "Its LLM can use tools" "It starts" "It takes a message" "It answers in a Thread" "It can be stopped" "It reopens its chat"; do
    grep -Eq "^Works +$line" <<<"$out" || fail "'$line' isn't there as working: $out"
done
has "$out" "Result: it works. Next:"; has "$out" "doesn't count against this one"; hasnt "$out" "Fails"
# By the name it was found by, or by its real path once it was asked for.
leftover="$(pgrep -f "$WORK/node_modules/([.]bin/qwen|@qwen-code)" || true)"
[ -z "$leftover" ] || fail "the test left something running: $leftover"
run as_agent thread helper --json
[ "$rc" = 0 ] || fail "the helper's Thread: exit $rc: $out"
hasnt "$out" "17 plus 25"
ok "every check works, nothing is left running, and no Thread heard of it"

echo "== 4. what goes wrong is told with the setting to try =="
wrong() { # <kind> <what the line says> <what it tells to try>
    run as_agent model draft bad --from qwen-code --llm qwen3-8b-agent "env.FAKE_QWEN=$1" ${4:-}; [ "$rc" = 0 ] || fail "draft $1: $out"
    run as_agent model test bad --minutes "${WRONG_MINUTES:-1}"
    [ "$rc" = 1 ] || fail "$1: exit $rc: $out"
    has "$out" "$2"; [ -z "$3" ] || has "$out" "Try: "; has "$out" "$3"
    ok "$1: $2"
}
wrong closes "it closed after" ""
wrong two "typed, but not sent" 'send-keys="paste return return"'
wrong asks "asks before it runs a command" "auto-approve=--yolo" "auto-approve="
t0=$SECONDS
WRONG_MINUTES=5 wrong quiet "wrote its answer in its terminal" ""
[ $((SECONDS - t0)) -lt 100 ] || fail "an answer that stands in the terminal is told at once, not after $((SECONDS - t0)) s"
wrong stubborn "esc doesn't stop it" 'stop-key="esc esc"'
# Only to chat with: offered, never done by itself.
run as_agent model draft bad "env.FAKE_QWEN=quiet"; [ "$rc" = 0 ] || fail "draft quiet: $out"
run as_agent model test bad --minutes 5; [ "$rc" = 1 ] || fail "quiet: exit $rc: $out"; has "$out" "your person chooses that: k"; has "$out" "model draft bad send-keys="
run as_agent model draft bad send-keys=; [ "$rc" = 0 ] || fail "a terminal only: $out"
run as_agent model test bad --minutes 1
[ "$rc" = 0 ] || fail "only to chat with: $out"; has "$out" "a terminal only"; hasnt "$out" "It answers in a Thread  "
ok "one that answers only in its terminal can be kept to chat with, when the person wants that"
run as_agent model draft bad --discard; [ "$rc" = 0 ] || fail "discard: $out"
run as_agent model draft bad --from qwen-code --llm qwen3-8b-agent; [ "$rc" = 0 ] || fail "draft bad: $out"

# A key it needs and this agent hasn't got: named, with the line that asks for it.
run as_agent model draft keyed --from qwen-code secret=OPENAI_API_KEY; [ "$rc" = 0 ] || fail "draft keyed: $out"
run as_agent model test keyed --minutes 1
[ "$rc" = 1 ] || fail "no key: exit $rc: $out"; has "$out" "it needs OPENAI_API_KEY"; has "$out" "thread secret helper --name OPENAI_API_KEY --delivery env"
ok "a missing key is named, with how to ask for it"
run as_agent model draft keyed --discard; [ "$rc" = 0 ] || fail "discard keyed: $out"

# An answer near the end of the time it has still counts.
run as_agent model draft bad "env.FAKE_QWEN=late"; [ "$rc" = 0 ] || fail "draft late: $out"
run as_agent model test bad --minutes 1
[ "$rc" = 0 ] || fail "late: exit $rc: $out"; has "$out" "It answers in a Thread"
ok "late: a slow answer within the minutes it was given counts"
run as_agent model draft bad --discard; [ "$rc" = 0 ] || fail "discard: $out"

echo "== 5. add: one card, one click, and the agent carries on =="
run as_agent model add qwen-local --why "you asked for your Ollama model" --json
[ "$rc" = 0 ] || fail "add: exit $rc: $out"
card="$(jq -r .card <<<"$out")"; jq -r .text <<<"$out"
[ -n "$card" ] && [ "$card" != null ] || fail "no card: $out"
run as_agent model list; [ "$rc" = 0 ] || fail "list: $out"; has "$out" "asked, waiting for an answer"
answer() { curl -s -o "$WORK/answer.json" -w '%{http_code}' -X POST "http://127.0.0.1:$K2SO_PORT/cli/thread/answer?token=$1" -H 'content-type: application/json' -d "{\"addr\":\"helper\",\"id\":\"$2\",\"answer\":\"Allow\"}"; }
st="$(answer "$PASSPORT" "$card")"
[ "$st" = 403 ] || fail "the agent answered its own card: $st $(cat "$WORK/answer.json")"
st="$(answer "$K2SO_TOKEN" "$card")"
[ "$st" = 200 ] || fail "the owner's Allow: $st $(cat "$WORK/answer.json")"
run as_agent model list; show "model list"; [ "$rc" = 0 ] || fail "list: exit $rc"
grep -Eq '^  qwen-local +Qwen Code \(qwen3-8b-agent\) +Threads' <<<"$out" || fail "it isn't on the server: $out"
hasnt "$out" "Your drafts"
ok "the card adds it, and the agent can't answer its own"

echo "== 6. an agent on it answers in its Thread =="
B="$SANDBOX_HOME/work/writer"
k2 agent hire "$B" --name "Writer" --agent qwen-local --launch --json >"$WORK/hire-b.json" || fail "hire on it: $(cat "$WORK/hire-b.json")"
person_says writer "What is 17 plus 25? Answer with the number." >/dev/null || fail "a person's message"
got=""
for _ in $(seq 1 120); do
    got="$(k2 thread writer --json | jq -r '.items[]?.doc | select(.body == "42") | .from // .author.login // "?"' | head -1)"
    [ -n "$got" ] && break
    sleep 0.5
done
[ -n "$got" ] || fail "no answer in the Thread; its screen: $(k2 read writer --lines 30 2>&1 | tail -30)"
k2 thread writer
run as_agent model show qwen-local; show "model show qwen-local"; [ "$rc" = 0 ] || fail "show: exit $rc"
has "$out" "Set to it: writer."; has "$out" "Running on it now: 1 chat (writer)."
ok "a person's message is answered in the Thread by the new model"

echo "== 7. share, change, remove =="
as_agent model show qwen-local --file >"$WORK/shared.json" || fail "show --file: $(cat "$WORK/shared.json")"
jq -e '.program.find == ["qwen"]' "$WORK/shared.json" >/dev/null || fail "the shared file: $(cat "$WORK/shared.json")"
if grep -Fq "$SANDBOX_HOME" "$WORK/shared.json"; then fail "it names this computer"; fi
run as_agent model draft theirs --from "$WORK/shared.json"
[ "$rc" = 0 ] || fail "draft from a file: $out"
run as_agent model draft qwen-local start-wait=2s
[ "$rc" = 0 ] || fail "change: $out"
run as_agent model show qwen-local; [ "$rc" = 0 ] || fail "show: $out"; has "$out" "start-wait: auto -> 2s"
run as_agent model remove qwen-local --why "a better one came" --json
[ "$rc" = 0 ] || fail "remove: exit $rc: $out"
has "$(jq -r .text <<<"$out")" "Set to it: writer. After it is removed"
st="$(answer "$K2SO_TOKEN" "$(jq -r .card <<<"$out")")"
[ "$st" = 200 ] || fail "the owner's Allow: $st $(cat "$WORK/answer.json")"
run as_agent model list; [ "$rc" = 0 ] || fail "list: $out"
if grep -Eq '^  qwen-local +Qwen Code' <<<"$out"; then fail "still there: $out"; fi
ok "a file with no place in it, a change that shows itself, and a removal that names who it touches"

echo "== 8. the old name, and words that were meant otherwise =="
run as_agent preset find; [ "$rc" = 0 ] || fail "preset find: $out"; has "$out" "qwen3:8b"
run as_agent preset list; [ "$rc" = 0 ] || fail "preset list: $out"; has "$out" "SOURCE"
run as_agent model add theirs --why "--from=/nonexistent/x.json"; [ "$rc" = 1 ] || fail "a reason read as a file: exit $rc: $out"; has "$out" "model test theirs"
run as_agent model submit theirs; [ "$rc" = 2 ] || fail "submit: exit $rc: $out"; has "$out" "model add"
run as_agent model --help; [ "$rc" = 0 ] || fail "--help: $out"; has "$out" "ADD ONE"
ok "preset still works, and a wrong word names the right one"

echo "== 9. a retired agent's test ends, and no other starts =="
# A draft of its own, never asked for: it runs by the name it is found by,
# and the writer's model by its real path.
run as_agent model draft last --from "$WORK/shared.json" env.FAKE_QWEN=quiet; [ "$rc" = 0 ] || fail "draft last: $out"
testing() { pgrep -f "$BIN/qwen" >/dev/null; }
as_agent model test last --minutes 5 >"$WORK/last.out" 2>&1 & tester=$!
for _ in $(seq 1 100); do if testing; then break; fi; sleep 0.2; done
testing || fail "the test didn't start: $(cat "$WORK/last.out")"
sleep 4; testing || fail "it ended before the agent was retired: $(cat "$WORK/last.out")"
curl -sS --fail-with-body -X POST "http://127.0.0.1:$K2SO_PORT/cli/agent/retirement/set?token=$K2SO_TOKEN" -H 'content-type: application/json' \
    -d '{"q":"helper","note":"ask the owner"}' >"$WORK/retire.json" || fail "the retire: $(cat "$WORK/retire.json")"
for _ in $(seq 1 40); do if ! testing; then break; fi; sleep 0.25; done
if testing; then fail "its test still runs 10 s after the agent was retired"; fi
if wait "$tester"; then fail "the test of a retired agent passed: $(cat "$WORK/last.out")"; fi
run as_agent model test last --minutes 1; [ "$rc" != 0 ] || fail "a retired agent started a test: $out"
if testing; then fail "a retired agent's test started a program: $out"; fi
ok "the program goes with its agent, and nothing starts after"

echo "model_e2e: $pass passed"
