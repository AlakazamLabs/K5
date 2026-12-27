#!/usr/bin/env bash
# The Admin Agent answering in another agent's terminal, with the real
# Claude Code program and a scripted model: installs a pinned Claude Code
# from npm into target/ (no login, no real key; its model is a script on
# 127.0.0.1,
# crates/k2-daemon/src/admin_agent/questions/standin_model.py), checks that
# all five ignored cases are there, then runs them:
# admin_agent::questions::terminal_tests::real_claude::real_claude_* (a yes,
# a no in a sidecar, a choice by arrows, a typed sentence, the switch off).
#
# Needs: Linux or macOS, node and npm on PATH, the npm registry, cargo and
# cargo-nextest.
#
#   scripts/ci/admin-agent-real-claude-run.sh [<claude-code version>]   (default: 2.1.358)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
VER="${1:-2.1.358}"
PREFIX="$ROOT/target/k2-admin-agent-real-claude"
mkdir -p "$PREFIX"
npm install --prefix "$PREFIX" --no-audit --no-fund --loglevel=error "@anthropic-ai/claude-code@$VER" >/dev/null
export K2_TEST_REAL_CLAUDE="$PREFIX/node_modules/.bin/claude"
export K2_TEST_STANDIN="$ROOT/crates/k2-daemon/src/admin_agent/questions/standin_model.py"
echo "admin-agent-real-claude-run: Claude Code $("$K2_TEST_REAL_CLAUDE" --version)"
FILTER='test(questions::terminal_tests::real_claude::)'
listed="$(cargo nextest list --locked -p k2-daemon --lib --run-ignored only -E "$FILTER" --message-format human)"
n="$(grep -c 'real_claude::real_claude_' <<<"$listed" || true)"
if [ "$n" -ne 5 ]; then
    echo "admin-agent-real-claude-run: $n of the 5 cases listed:"; printf '%s\n' "$listed"; exit 1
fi
cargo nextest run --locked -p k2-daemon --lib --run-ignored only -E "$FILTER" \
    --no-fail-fast --status-level all --final-status-level all --success-output final --test-threads 2
