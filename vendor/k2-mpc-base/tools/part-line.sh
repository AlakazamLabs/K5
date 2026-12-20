#!/bin/sh
# One line of a part's log that tools/add-up.sh reads: where the part begins and where it ends,
# with what it ran on. tools/job.sh prints both for each commands file; a job that runs something
# else prints them itself, around it.
#
#   tools/part-line.sh begin PART            === begin PART commit SHA tree TREE changed N
#   tools/part-line.sh end PART RC STEPS     === end PART commit SHA tree TREE changed N rc RC steps STEPS
#
# Run from the checkout's root. TREE is the commit's whole tree. N counts the files that aren't
# the commit's: changed ones and added ones (not an ignored file, junit/, the runner's own copy of
# the test results, nor a root file named .mpc-*, the private word lists a gate job is sent).
# Outside a git checkout (a bundle) all three read `none`. Exit 0, 2 usage.
set -u
case ${1:-} in
  begin) [ $# -eq 2 ] || { echo "usage: part-line.sh begin PART" >&2; exit 2; } ;;
  end) [ $# -eq 4 ] || { echo "usage: part-line.sh end PART RC STEPS" >&2; exit 2; } ;;
  *) echo "usage: part-line.sh begin PART | end PART RC STEPS" >&2; exit 2 ;;
esac
# a job's checkout belongs to another user: git refuses it unless told it's safe
g() { git -c safe.directory='*' "$@" 2>/dev/null; }
c=none; t=none; n=none
if c=$(g rev-parse --verify 'HEAD^{commit}') && t=$(g rev-parse --verify 'HEAD^{tree}') && s=$(g status --porcelain --untracked-files=all); then
  n=$(printf '%s\n' "$s" | grep -cvE '^$|^\?\? (junit/|\.mpc-[^/]*$)')
else c=none; t=none; n=none; fi
l="=== $1 $2 commit $c tree $t changed $n"
[ "$1" = begin ] || l="$l rc $3 steps $4"
echo "$l"
