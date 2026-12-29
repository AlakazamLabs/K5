#!/usr/bin/env bash
# The Admin Agent's bell on a running server with the real Claude Code, Codex,
# Gemini and Grok programs: installs them into target/ (no login, no real key;
# their model is a script on 127.0.0.1,
# crates/k2-daemon/tests/data/bell/standin_clis.py), checks that all
# five ignored tests are there, then runs them one after the other.
#
# K2_BELL_ONLY=<pattern> runs only the tests it finds in their names.
#
# Needs: Linux or macOS, node and npm, python3, curl, the npm registry and
# x.ai, cargo and cargo-nextest. Another version: K2_BELL_CLAUDE=…,
# K2_BELL_CODEX=…, K2_BELL_GEMINI=… (Grok's installer gives its newest).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
PREFIX="$ROOT/target/k2-real-clis"
mkdir -p "$PREFIX/grok"
add() { npm install --prefix "$PREFIX/$1" --no-audit --no-fund --loglevel=error "$2" >/dev/null; }
add claude "@anthropic-ai/claude-code@${K2_BELL_CLAUDE:-2.1.358}"
add codex "@openai/codex@${K2_BELL_CODEX:-0.177.3}"
add gemini "@google/gemini-cli@${K2_BELL_GEMINI:-0.70.0}"
curl -fsSL https://x.ai/cli/install.sh -o "$PREFIX/grok.sh"
HOME="$PREFIX/grok" bash "$PREFIX/grok.sh" >/dev/null 2>&1
export K2_TEST_REAL_CLAUDE="$PREFIX/claude/node_modules/.bin/claude"
export K2_TEST_REAL_CODEX="$PREFIX/codex/node_modules/.bin/codex"
export K2_TEST_REAL_GEMINI="$PREFIX/gemini/node_modules/.bin/gemini"
K2_TEST_REAL_GROK="$(find "$PREFIX/grok" -name grok \( -type f -o -type l \) -print -quit)"
export K2_TEST_REAL_GROK
for p in "$K2_TEST_REAL_CLAUDE" "$K2_TEST_REAL_CODEX" "$K2_TEST_REAL_GEMINI" "$K2_TEST_REAL_GROK"; do
    echo "admin-agent-real-clis-run: $(basename "$p") $(HOME="$PREFIX/grok" "$p" --version | head -n 1)"
done
FILTER='test(admin_agent_hears_real_clis_integration::)'
listed="$(cargo nextest list --locked -p k2-daemon --test it_sessions --run-ignored only -E "$FILTER" --message-format human)"
n="$(grep -c '_rings_and_is_answered' <<<"$listed" || true)"
if [ "$n" -ne 5 ]; then
    echo "admin-agent-real-clis-run: $n of the 5 tests listed:"; printf '%s\n' "$listed"; exit 1
fi
[ -z "${K2_BELL_ONLY:-}" ] || FILTER="$FILTER and test(/$K2_BELL_ONLY/)"
cargo nextest run --locked -p k2-daemon --test it_sessions --run-ignored only -E "$FILTER" \
    --no-fail-fast --status-level all --final-status-level all --success-output final --test-threads "${K2_BELL_AT_ONCE:-1}"
