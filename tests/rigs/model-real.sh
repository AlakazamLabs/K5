#!/usr/bin/env bash
# `k2 model` with a real Ollama, a real LLM and a real terminal agent, from
# `find` to a message answered in a Thread (tests/cli/model_e2e.sh --real).
# It downloads all three from their makers, so it is run by hand on a compute
# node, never by a gate:
#
#   k2 compute run --needs cmake@3,node@22 --mem 24G --cpus 8 -- \
#     bash -c 'set -o pipefail; cargo build -p k2-daemon -p k5-cli && bash tests/rigs/model-real.sh qwen-code qwen3:8b'
#
# <program>: goose, opencode or qwen-code (the last two need node). It does
# what `model find` says to do next; REAL_TESTS=<n> tests the draft n times,
# and REAL_CONTEXTS="16384" tries that size too.
# Linux (x86_64, no graphics card: slow) and macOS (arm64, Metal).
set -euo pipefail
PROGRAM="${1:-goose}"; LLM="${2:-qwen3:4b}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
W="$(mktemp -d)"
asset() { curl -fsSL -H 'User-Agent: model-real' "https://api.github.com/repos/$1/releases/latest" | python3 -c 'import json, sys; print(next(a["browser_download_url"] for a in json.load(sys.stdin)["assets"] if a["name"] == sys.argv[1]))' "$2"; }
mkdir -p "$W/ollama" "$W/bin"
case "$(uname -s)" in
    Darwin) curl -fsSL "$(asset ollama/ollama ollama-darwin.tgz)" | tar -xz -C "$W/ollama"; goose_asset=goose-aarch64-apple-darwin.tar.gz ;;
    *) curl -fsSL "$(asset ollama/ollama ollama-linux-amd64.tar.zst)" | zstd -dc | tar -x -C "$W/ollama"; goose_asset=goose-x86_64-unknown-linux-gnu.tar.gz ;;
esac
OLLAMA_BIN="$(find "$W/ollama" -type f -name ollama | head -1)"
[ -x "$OLLAMA_BIN" ] || { echo "FAIL: no ollama program in what was downloaded" >&2; exit 1; }
printf '#!/bin/sh\nexec "%s" "$@"\n' "$OLLAMA_BIN" >"$W/bin/ollama"; chmod +x "$W/bin/ollama"
case "$PROGRAM" in
    goose) curl -fsSL "$(asset aaif-goose/goose "$goose_asset")" | tar -xz -C "$W/bin" ;;
    opencode|qwen-code)
        [ "$PROGRAM" = opencode ] && pkg=opencode-ai name=opencode || { pkg=@qwen-code/qwen-code; name=qwen; }
        HOME="$W" npm install --prefix "$W/npm" "$pkg" >/dev/null 2>&1 || { echo "FAIL: npm install $pkg" >&2; exit 1; }
        ln -s "$W/npm/node_modules/.bin/$name" "$W/bin/$name" ;;
    *) echo "usage: model-real.sh goose|opencode|qwen-code [<LLM>]" >&2; exit 2 ;;
esac
export OLLAMA_HOST=127.0.0.1:21434 OLLAMA_MODELS="$W/models" OLLAMA_KEEP_ALIVE=60m
HOME="$W" "$OLLAMA_BIN" serve >"$W/ollama.log" 2>&1 &
OLLAMA=$!
trap 'kill "$OLLAMA" 2>/dev/null || true; rm -rf "$W"' EXIT
for _ in $(seq 1 100); do curl -sf "http://$OLLAMA_HOST/api/version" >/dev/null && break; sleep 0.2; done
HOME="$W" "$OLLAMA_BIN" pull "$LLM" 2>&1 | tail -1
case "$PROGRAM" in
    goose) "$W/bin/goose" --version ;;
    opencode) "$W/bin/opencode" --version ;;
    qwen-code) "$W/bin/qwen" --version ;;
esac | sed "s/^/--- $PROGRAM /"
REAL_LLM_NAME="$LLM" bash "$ROOT/tests/cli/model_e2e.sh" --real "$W/bin" "$PROGRAM" || failed=1
if [ "$PROGRAM" = qwen-code ]; then
    echo "--- what the program itself sends with a two-word message (input tokens)"
    (mkdir -p "$W/empty" && cd "$W/empty" && HOME="$W" "$W/bin/qwen" --auth-type openai --openai-base-url "http://$OLLAMA_HOST/v1" --openai-api-key local --model "$LLM" --yolo -p "Say ok" --output-format json 2>&1 | grep -oE '"(input|prompt)_tokens": *[0-9]+' | head -2) || true
    grep -i 'truncat' "$W/ollama.log" | tail -5 || true
fi
echo "--- how it ran"; HOME="$W" "$OLLAMA_BIN" ps
exit "${failed:-0}"
