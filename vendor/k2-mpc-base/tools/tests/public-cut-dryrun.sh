# A public cut's dry run at a pre-cut commit, as a commands file for tools/job.sh:
#   k2 compute run --repo <repo> --sha <pre-cut> --cpus 2 --mem 4G \
#     -- sh tools/job.sh tools/tests/public-cut-dryrun.sh
# tools/cut-check.sh, whole: the cut made in a clone and every one of its rules, files only. It is the
# first part of a landing gate, and a red one ends the gate before anything is built
# (tools/gate-parts.txt). The release's real gate is tools/tests/public-cut-gate.sh, at the cut commit.
H=$(git rev-parse HEAD)
timed cut_check sh tools/cut-check.sh
if [ "$RC" -eq 0 ]; then echo "=== RESULT dry run: GREEN at $H"; else echo "=== RESULT dry run: RED (rc $RC) at $H"; fi
