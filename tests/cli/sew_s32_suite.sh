#!/usr/bin/env bash
# Sew S32 (K26/K27/K31) daemon + CLI checks in one run, for a compute node:
#   k2 compute run <node> --sha <sha> --needs rust@stable,cmake@3 --mem 7G -- tests/cli/sew_s32_suite.sh
# Builds k2-daemon, runs the hostchat shell tests (stub daemon + a sandbox
# daemon) and the integration tests the S32 code touches. Fails loudly on
# the first failure. Never touches the real ~/.k2 (each test uses a temp
# HOME).
#
# It builds into a folder of its own, sew-s32 in the target folder: the
# scripts that run after it use the programs in the target folder itself,
# of the brand their runner built. It builds the brand under test. The
# first run in a target folder builds everything, so it gets
# cli-parity-timeout: 5400

set -euo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
. tests/cli/_cli_under_test.sh
# The session's settings stay out, but for the program under test.
for v in $(env | grep -oE '^(K2|K2SO|K5)_[A-Za-z0-9_]+' | grep -vx K5_CLI_UNDER_TEST); do unset "$v"; done
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/sew-s32"
# The builds, the test programs and the scripts take the brand under test
# (each script started as itself, so the coverage gate sees which ones run).
brand_cargo() { K2_BRAND_DIR="$PWD/brand/$BRAND_CLI" cargo "$@"; }

brand_cargo build -p k2-ptyd -p k2-daemon
K2_BRAND_DIR="$PWD/brand/$BRAND_CLI" bash tests/cli/hostchat_headless_smoke.sh
K2_BRAND_DIR="$PWD/brand/$BRAND_CLI" bash tests/cli/hostchat_s32_cli.sh
K2_BRAND_DIR="$PWD/brand/$BRAND_CLI" bash tests/cli/hostchat_cli.sh
brand_cargo test -p k2-daemon --test grant_hook_integration
brand_cargo test -p k2-daemon --test it_chat -- chat_pass_mint_integration::
echo "sew S32 suite: all passed"
