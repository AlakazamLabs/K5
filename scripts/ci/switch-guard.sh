#!/usr/bin/env bash
# The guard on switching between agents, in the built app on WebKit (the Mac app's engine): no key, paste or Enter
# reaches an agent that isn't on screen, a chat comes back as it was left, and a switch does no more work than it did.
#
# Needs a Mac with a graphics card (the terminals draw with WebGL), so it is no part of scripts/ci/checks.sh: the Linux
# nodes have neither. Started on a Mac mini, nightly and before a release:
#   k5 compute run <a Mac node> --sha <commit> --cpus 6 --mem 10G --stall-timeout off --needs node@22,bun \
#     -- bash scripts/ci/switch-guard.sh
# About 7 minutes. Exits non-zero on any failure; a failed random run prints the SWITCH_SEED that repeats it.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ "$(uname)" = Darwin ] || { echo "switch-guard: needs a Mac" >&2; exit 2; }
export K2_BRAND_DIR="${K2_BRAND_DIR:-$PWD/brand/k5}"
[ -d node_modules ] || bun install --frozen-lockfile >/dev/null
npx playwright install webkit >/dev/null
npx vite build --config tests/switch/vite.config.ts --logLevel error
# By name: the other specs here measure, they don't guard.
npx playwright test --config tests/switch/playwright.config.ts switching.spec.ts counts.spec.ts wrong-agent.spec.ts settings-covers-keys.spec.ts
