#!/usr/bin/env bash
# prd-retire-agent-v1 S1, headless (T15) on a bare k2-daemon: retire by
# curl with the owner token, then:
#   T3  the harness's whole process group is gone (its child ignores SIGHUP);
#   T5  a message gets agent_retired with the note and successor, by curl
#       and by the CLI (exit 3), and the pane open (a sidecar spawn) is 409;
#   T6  unretire restores nothing;
#   T14 `k2 agent retire --force` points at `k2 agent remove` (exit 2).
#
# Needs a test-build daemon: cargo build -p k2-daemon --features k2-core/test-util
# Sandbox daemon under a temp HOME (worktree build), air-gapped. Agent CLIs
# are shims, so nothing real runs.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v jq >/dev/null || { echo "FAIL: jq is required" >&2; exit 1; }

for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO)_' || true); do unset "$v"; done
export K2_AIRGAP=1
SHIM_DIR="$(mktemp -d -t k2-retire-shim-XXXXXX)"
LOG="$SHIM_DIR/starts.log"
: >"$LOG"
# Each shim ignores SIGHUP and starts a child that ignores it too (an MCP
# server, say): only a kill of the whole process group ends both.
for cli in claude codex grok gemini cursor-agent pi; do
    printf '#!/bin/sh\ncase "$1" in --version|-v|version) echo "0.0.0-shim"; exit 0 ;; esac\ntrap "" HUP\nsleep 600 &\necho "$$ $! $(pwd) $*" >>"%s"\nexec cat\n' "$LOG" >"$SHIM_DIR/$cli"
    chmod +x "$SHIM_DIR/$cli"
done
export K2_TEST_AGENT_SHIM_DIR="$SHIM_DIR"

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
ALL_PIDS=""
trap 'for p in $ALL_PIDS; do kill -9 "$p" 2>/dev/null || true; done; _sandbox_daemon_cleanup; rm -rf "$SHIM_DIR"' EXIT

k2() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 \
        K2_PORT="$K2SO_PORT" "$K2_CLI" "$@"
}
post() { # post <route> <json>
    curl -s -X POST -H 'Content-Type: application/json' --data "$2" \
        "http://127.0.0.1:${K2SO_PORT}$1?token=${K2SO_TOKEN}"
}
postcode() { # postcode <route> <json>: the HTTP status only
    curl -s -o /dev/null -w '%{http_code}' -X POST -H 'Content-Type: application/json' --data "$2" \
        "http://127.0.0.1:${K2SO_PORT}$1?token=${K2SO_TOKEN}"
}

pass=0
fail() { echo "FAIL: $*" >&2; cat "$LOG" >&2; echo "--- daemon log tail" >&2; tail -40 "$SANDBOX_HOME/daemon.log" >&2 || true; exit 1; }
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }

line_for() { # the shim log line containing <needle>; waits up to 5s
    local needle="$1" i l
    for i in $(seq 1 50); do
        l="$(grep -F -- "$needle" "$LOG" | tail -1 || true)"
        [ -n "$l" ] && { echo "$l"; return 0; }
        sleep 0.1
    done
    fail "no shim start matching '$needle'"
}
alive() { kill -0 "$1" 2>/dev/null; }
wait_dead() {
    local i
    for i in $(seq 1 50); do alive "$1" || return 0; sleep 0.1; done
    return 1
}

WORK="$SANDBOX_HOME/work"
mkdir -p "$WORK"
dir="$WORK/support-desk"
k2 agent hire "$dir" --name "Support Desk" --json >"$SANDBOX_HOME/hire.json" || fail "hire: $(cat "$SANDBOX_HOME/hire.json")"
pid="$(k2 agent conf "$dir" --json | jq -r '.id // empty')"
[ -n "$pid" ] || fail "no project id for $dir"
handle="$(k2 agent list --json | jq -r --arg id "$pid" '.agents[] | select(.id == $id) | .handle // empty')"
[ -n "$handle" ] || fail "no handle for $dir ($pid)"
resp="$(post /cli/workspace/ensure-pinned-chat "$(jq -nc --arg p "$dir" '{project:$p, harness:"claude"}')")"
[ "$(jq -r .sessionId <<<"$resp")" != null ] || fail "ensure-pinned-chat: $resp"
read -r pin kid _ < <(line_for "$dir --")
ALL_PIDS="$ALL_PIDS $pin $kid"
alive "$pin" || fail "the harness $pin isn't running"
alive "$kid" || fail "its child $kid isn't running"

echo "== T14: the old remove flags point at k2 agent remove =="
set +e
out="$(k2 agent retire "$handle" --archive-to /tmp/x --force 2>&1)"; rc=$?
set -e
[ "$rc" = 2 ] || fail "retire --force exited $rc: $out"
grep -q "moved: $BRAND_CLI agent remove $handle --archive-to /tmp/x --force" <<<"$out" || fail "no moved line: $out"
ok "retire --force: moved line, exit 2"

echo "== T16 by curl: a dry run changes nothing =="
resp="$(post /cli/agent/retirement/set "$(jq -nc --arg q "$handle" '{q:$q, dryRun:true}')")"
[ "$(jq -r .dryRun <<<"$resp")" = true ] || fail "dry run: $resp"
jq -e '.credentials.heading | startswith("Credentials this workspace could reach")' <<<"$resp" >/dev/null || fail "no checklist: $resp"
alive "$pin" || fail "a dry run stopped the harness"
ok "dry run: plan and checklist, nothing stopped"

echo "== T15 + T3: retire by curl; the whole process group goes =="
resp="$(post /cli/agent/retirement/set "$(jq -nc --arg q "$handle" '{q:$q, note:"ask support-desk::office.k2.dev for support work", successor:"support-desk::office.k2.dev"}')")"
[ "$(jq -r .retired <<<"$resp")" = true ] || fail "retire: $resp"
[ "$(jq -r .door <<<"$resp")" = "owner-token" ] || fail "door: $resp"
wait_dead "$pin" || fail "the harness $pin still runs after retire"
wait_dead "$kid" || fail "its SIGHUP-ignoring child $kid still runs after retire (the group wasn't killed)"
ok "harness $pin and its child $kid are gone"

echo "== T5: a message gets agent_retired (curl and CLI) =="
resp="$(curl -s -X POST --data-urlencode "workspace=$handle" --data-urlencode "text=hello" --data-urlencode "from=tester" \
    "http://127.0.0.1:${K2SO_PORT}/cli/workspace/msg?token=${K2SO_TOKEN}")"
[ "$(jq -r .reason <<<"$resp")" = agent_retired ] || fail "msg: $resp"
[ "$(jq -r .retired.successor <<<"$resp")" = "support-desk::office.k2.dev" ] || fail "successor: $resp"
[ "$(jq -r .retired.note <<<"$resp")" = "ask support-desk::office.k2.dev for support work" ] || fail "note: $resp"
set +e
err="$(k2 msg "$handle" "hello" 2>&1 >/dev/null)"; rc=$?
set -e
[ "$rc" = 3 ] || fail "$BRAND_CLI msg exited $rc: $err"
grep -q "no longer works here" <<<"$err" || fail "no retired line: $err"
grep -q "Successor: support-desk::office.k2.dev" <<<"$err" || fail "no successor line: $err"
ok "msg refused with the note and successor; CLI exit 3"
code="$(postcode /cli/sessions/v2/spawn "$(jq -nc --arg c "$dir" '{agent_name:"tab-retired-1", cwd:$c, command:"grok", args:["--k2-test-tab","x"]}')")"
[ "$code" = 409 ] || fail "pane open on a retired workspace: HTTP $code"
grep -q -- "--k2-test-tab x" "$LOG" && fail "a sidecar process started"
ok "the pane open is 409; nothing started"

echo "== the app's list says it is retired =="
resp="$(curl -s "http://127.0.0.1:${K2SO_PORT}/cli/projects/list?token=${K2SO_TOKEN}")"
[ "$(jq -r --arg id "$pid" '.[] | select(.id == $id) | .retired.successor' <<<"$resp")" = "support-desk::office.k2.dev" ] || fail "projects/list: $(head -c 600 <<<"$resp")"
ok "projects/list: retired, with who to ask instead"

echo "== status, then unretire: nothing restored =="
k2 agent status "$handle" >"$SANDBOX_HOME/status.out" 2>&1 || fail "status: $(cat "$SANDBOX_HOME/status.out")"
grep -q "retired" "$SANDBOX_HOME/status.out" || fail "status: $(cat "$SANDBOX_HOME/status.out")"
grep -q "owner  *msg" "$SANDBOX_HOME/status.out" || grep -q "msg" "$SANDBOX_HOME/status.out" || fail "no refusal count: $(cat "$SANDBOX_HOME/status.out")"
resp="$(post /cli/agent/retirement/clear "$(jq -nc --arg q "$handle" '{q:$q}')")"
[ "$(jq -r .unretired <<<"$resp")" = true ] || fail "unretire: $resp"
starts_before="$(wc -l <"$LOG")"
sleep 1
[ "$(wc -l <"$LOG")" = "$starts_before" ] || fail "unretire started a session by itself"
ok "unretired; no session started by itself"

echo ""
echo "Results: $pass passed, 0 failed"
