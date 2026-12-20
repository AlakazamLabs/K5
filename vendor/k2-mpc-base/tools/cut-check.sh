#!/bin/sh
# Would the public cut of this commit be refused? Makes the cut of HEAD in a throwaway clone
# (tools/public-cut.sh --no-commit, whose last step is tools/check-public-cut.sh: the text, labels,
# names, tooling and every other rule) and prints each finding. It reads files and builds nothing:
# POSIX sh, git, awk, sed and grep, no cargo and no network, so it runs on any machine, macOS too.
#
#   sh tools/cut-check.sh      a few minutes; exit 0 clean, 1 findings, 2 it couldn't run
#
# Run it after the last commit and before sending a job: one word in a comment stops every part of a
# gate that makes the cut. A gate runs it first (the part public-cut-dryrun), before anything builds,
# and a red there ends the gate. It checks commits: a change not committed is said and left out.
# The private lists are found as the checks find them: MPC_PRIVATE_PATTERNS (or its file), and the
# engine's words (MPC_ENGINE_PROSE_WORDS_FILE), without which that one rule says it is off.
set -u
export LC_ALL=C
G=$(git -c safe.directory='*' rev-parse --path-format=absolute --git-common-dir) \
  && H=$(git -c safe.directory='*' rev-parse --verify 'HEAD^{commit}') || { echo "cut-check: not in a git checkout" >&2; exit 2; }
[ -z "$(git -c safe.directory='*' status --porcelain --untracked-files=no)" ] || echo "cut-check: NOT CHECKED: changes that aren't committed"
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT INT TERM
# an identity and the safe directory for the clone alone; the caller's own settings aren't read
GIT_CONFIG_GLOBAL=$D/gitconfig; export GIT_CONFIG_GLOBAL
git config --global --add safe.directory '*' && git config --global user.name cut && git config --global user.email cut@example.invalid \
  && git clone -q --shared --no-checkout "$G" "$D/c" && git -C "$D/c" checkout -q --detach "$H" || { echo "cut-check: no clone" >&2; exit 2; }
r=0; (cd "$D/c" && sh tools/public-cut.sh --no-commit) > "$D/log" 2>&1 || r=$?
grep -E '^(check-public-cut|check-private|check-windows-names|public-cut):' "$D/log"
if [ "$r" = 0 ] && grep -q '^check-public-cut: clean' "$D/log"; then echo "cut-check: clean at $H"; exit 0; fi
[ -n "$(grep '^check-public-cut: BLOCKED' "$D/log")" ] || tail -20 "$D/log"
echo "cut-check: RED at $H (exit $r)"; exit 1
