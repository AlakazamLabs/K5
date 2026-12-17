#!/usr/bin/env bash
# check-third-party-notices.sh — the one third-party notices file holds what
# it must and ships with every K2 output: third-party licence notices must
# ship in every package.
#
#   scripts/check-third-party-notices.sh               the hand-kept inputs and
#                                                      the packaging (no build)
#   scripts/check-third-party-notices.sh --list F      a generated list (the
#                                                      release's, or any copy)
#   scripts/check-third-party-notices.sh --app D       a built app's resource
#                                                      folder (K2.app/Contents/
#                                                      Resources, or Tauri's
#                                                      resource dir on Windows
#                                                      or Linux)
#   scripts/check-third-party-notices.sh --deb F       a built k2-daemon .deb
#   scripts/check-third-party-notices.sh --web-out D   a web build's folder
#                                                      (out/web/app/<version>)
#   scripts/check-third-party-notices.sh --npm         the supplement's npm
#                                                      items against bun.lock
#                                                      and node_modules
#   scripts/check-third-party-notices.sh --set-tag V   release.sh Step 1: the
#                                                      links to K2's source in
#                                                      NOTICE.md and the
#                                                      supplement at tag vV
#   --placeholder-ok (with --app, --deb, --web-out)    a build given no list
#                                                      may carry the placeholder
#
# The file. scripts/notices/third-party-notices.sh generates
# THIRD-PARTY-NOTICES.txt into resources/third-party-notices.txt (git holds
# a placeholder there): the crates and the JavaScript with their licence
# files, the bundled C code's notices, then NOTICE.md as it is (section 7)
# and scripts/notices/supplement.md as it is (section 8), the hand-kept
# notices no package's own files supply (the libgit2 offer for earlier
# releases, the Public Suffix List, the fonts' licence and authors' files,
# Mermaid's bundled list). Each text is printed once.
#
# What is checked (scripts/notices/check_notices.py):
#   - the supplement: its FILE and COMMENTS blocks are the tree's bytes,
#     each file an IN THE GENERATED LIST line names is still there, every
#     licence file NOTICE.md points to is in the list, no copy of NOTICE.md
#     and no MPL-2.0 text in it, every .pptx font family's licence and
#     authors' files (or "No FONTLOG is provided by the font's authors");
#   - the release tag: release.sh Step 1 writes the release's version into
#     every link to K2's source at a tag (the Public Suffix List, the MPL-2.0
#     shiki grammars' files), in NOTICE.md and the supplement, in the
#     release commit (--set-tag); the check fails on the placeholder
#     v<version> or another version than package.json's (the build's);
#   - a list (--list, and every shipped copy that is not the placeholder):
#     the required lines, NOTICE.md and the supplement as they are,
#     the texts the supplement names in the generated part, the MPL-2.0 text
#     alone exactly once, each combined licence file once, DOMPurify's
#     column "Apache-2.0 OR MPL-2.0 (used under Apache-2.0)", and the MPL-2.0
#     source lines: every crate deny.toml lets in under MPL-2.0 at each
#     version Cargo.lock holds, and every strict MPL-2.0 row of
#     scripts/brand/mpl-files.tsv (when the tree has it; a row under
#     "MPL-2.0 OR" another licence is taken under that one);
#   - the outputs, each carrying resources/third-party-notices.txt and
#     nothing else as its notices:
#       desktop app   src-tauri/tauri.conf.json bundle.resources
#                     (Resources/_up_/resources/third-party-notices.txt on
#                     macOS; the same _up_ folder on Windows and Linux)
#       server .deb   scripts/package-daemon-deb.sh →
#                     /usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.txt
#       Arch package  packaging/arch/PKGBUILD →
#                     /usr/share/licenses/<pkgname>/THIRD-PARTY-NOTICES.txt
#       web app       vite.config.web.ts → scripts/notices/web-notices-plugin.mjs
#                     → out/web/app/<version>/notices/THIRD-PARTY-NOTICES.txt
#   A shipped copy is the tree's file byte for byte; the placeholder only
#   with --placeholder-ok (a build that was given no list says so).
#
# K2_NOTICES_ROOT overrides the tree it reads (tests/packaging/
# third-party-notices.sh points it at broken copies). Fails loudly: every
# problem is listed, and the exit code is 1.
set -euo pipefail

K2_NOTICES_ROOT="${K2_NOTICES_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
export K2_NOTICES_ROOT
# The release repo's names (Alakazam-211/K2 and, after the move,
# AlakazamLabs/K5): a link to K2's source may name either, so the move's
# link update is not a red check on either side of it. From this script's
# own tree, not K2_NOTICES_ROOT's (tests point that at a copy).
# shellcheck source=lib/release-repo.sh
source "$(cd "$(dirname "$0")" && pwd)/lib/release-repo.sh"
export K2_RELEASE_REPO_NAMES
exec python3 -I "$(cd "$(dirname "$0")" && pwd)/notices/check_notices.py" "$@"
