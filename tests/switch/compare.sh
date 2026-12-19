#!/usr/bin/env bash
# Before and after, back to back on one machine: builds the app at <base> and at <after> (here, unless
# SWITCH_AFTER=<commit>), then times both.
#   tests/switch/compare.sh <base commit> [playwright args, e.g. -g local]
# On a Mac: the engine of the app is WebKit, and Linux's draws without a graphics card.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
base=$1; shift
brand="${K2_BRAND_DIR:-$root/brand/k5}"

# build <commit> <out dir>: that commit's app, with this checkout's harness.
build() {
  local at; at=$(mktemp -d)
  git archive "$1" | tar -x -C "$at"
  ln -s "$root/node_modules" "$at/node_modules"
  rm -rf "$at/tests/switch"; cp -R tests/switch "$at/tests/switch"
  (cd "$at" && K2_BRAND_DIR="$at/brand/$(basename "$brand")" npx vite build --config tests/switch/vite.config.ts --outDir "$root/$2" 2>&1 | grep -E '✓ built|rror')
  rm -rf "$at"
}
build "$base" out/switch-base
if [ -n "${SWITCH_AFTER:-}" ]; then
  build "$SWITCH_AFTER" out/switch
else
  K2_BRAND_DIR="$brand" npx vite build --config tests/switch/vite.config.ts 2>&1 | grep -E '✓ built|rror'
fi
for round in before after; do
  dir=out/switch; [ "$round" = before ] && dir=out/switch-base
  echo "== $round ($dir)"
  SWITCH_APP_DIR="$PWD/$dir" SWITCH_OUT="$PWD/out/switch-$round.json" npx playwright test --config tests/switch/playwright.config.ts measure "$@" | grep -E '│|passed|failed|rror'
done
