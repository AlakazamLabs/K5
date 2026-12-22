# final-run build job (Linux): one group of one brand's test binaries, built
# once on this node, kept in this job's --cache for every job that runs on
# this node after it.
#
# env FR_BRAND=k2|k5, FR_GROUP=daemon|k5cli|core (the workspace in three
# groups, so no node builds all of it):
#   daemon  k2-daemon (lib, bins, its integration tests) and the programs
#           tests/cli starts (bins/, fakes/)
#   k5cli   k5-cli (its ~250 test binaries)
#   core    every other crate (src-tauri left out), and the feature-only
#           suites (test-hostile, test-signer, testkit) as a second archive
#   FR_BUILD_JOBS: cargo's parallel jobs (default the job's CPUs; fewer keeps
#           the links of many test binaries under the job's memory)
#
# In $K2_JOB_CACHE afterwards:
#   main.tar.zst      the group's nextest archive
#   features.tar.zst  (core) the feature-only suites
#   sib/              programs tests start from beside themselves (k2-ptyd ...)
#   bins/, fakes/     (daemon) what tests/cli runs
#   ARCHIVES          the archives' names; DONE written last (a job that finds
#                     no DONE stops)
#
# The cargo target is the node's warm slot, in a folder of its own per brand
# (the brand is compiled in, so one folder for both would rebuild everything
# on every switch). Every job checks out at /work/src, so the paths compiled
# into the test binaries (env!("CARGO_MANIFEST_DIR")) hold in the jobs that
# run them.
CACHE="${K2_JOB_CACHE:-}"
[ -n "$CACHE" ] || fr_die "no --cache: the build has nowhere to stay"
[ -n "${CARGO_TARGET_DIR:-}" ] || fr_die "no CARGO_TARGET_DIR from the node"
fr_brand "${FR_BRAND:?}"
export CARGO_TARGET_DIR="$CARGO_TARGET_DIR/final-run-$FR_BRAND"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS="${FR_BUILD_JOBS:-$FR_CPUS}"
G="${FR_GROUP:?}"
find "$CACHE" -mindepth 1 -maxdepth 1 -exec rm -rf {} +
# Incremental builds (FR_WARM=1, opt-in; a full run builds cold until the warm
# rule is reviewed). Cargo judges a workspace file by its mtime, and every job's
# checkout is new, so every file looks changed and the whole workspace
# rebuilds. With FR_WARM=1 the target folder's tree of its last build (git
# ls-files -s: mode, blob, path) decides: a path whose entry is the same gets an
# old fixed mtime (cargo keeps what it built from it); any other path keeps the
# checkout's (rebuilt). The tree file is removed before anything compiles and
# written back only after the whole build succeeded, so a build that stops half
# way leaves no tree, and the next build in that folder rebuilds everything.
# Without FR_WARM=1, or with no tree, every file keeps the checkout's mtime.
mkdir -p "$CARGO_TARGET_DIR"
TREE="$CARGO_TARGET_DIR/final-run-tree.txt"
git ls-files -s > "$HOME/tree.now" || fr_die "git ls-files"
if [ "${FR_WARM:-0}" = 1 ] && [ -s "$TREE" ]; then
    python3 - "$TREE" "$HOME/tree.now" > "$HOME/same.lst" <<'PY'
import sys
def tree(p):
    t = {}
    for l in open(p):
        meta, _, path = l.rstrip("\n").partition("\t")
        if not path.startswith("#"):
            t[path] = meta
    return t
old, now = tree(sys.argv[1]), tree(sys.argv[2])
same = [p for p, m in now.items() if old.get(p) == m]
print("\n".join(same))
print(f"FR WARM {len(now) - len(same)} path(s) new or changed, {len(set(old) - set(now))} gone, since the folder's last build ({open(sys.argv[1]).readline().strip()[2:] or 'unknown commit'})", file=sys.stderr)
PY
    tr '\n' '\0' < "$HOME/same.lst" | xargs -0 touch -h -d @946684800 2>/dev/null
    fr_say "WARM on: $(wc -l < "$HOME/same.lst" | tr -d ' ') unchanged files kept old"
else
    fr_say "WARM off: $([ "${FR_WARM:-0}" = 1 ] && echo "no tree recorded in this folder" || echo "not asked"); every file is new to cargo"
fi
rm -f "$TREE"
D="$CARGO_TARGET_DIR/debug"
step() {
    local name="$1" t=$SECONDS; shift
    if "$@" > "$HOME/step.log" 2>&1; then
        fr_say "STEP $name ok $((SECONDS - t))s"
    else
        fr_say "STEP $name FAILED $((SECONDS - t))s"
        grep -E '^(error|warning: unused)|^ *--> ' -A4 "$HOME/step.log" | head -80
        tail -30 "$HOME/step.log"
        exit 1
    fi
}
keep() { # keep <dir> <program>...
    local to="$CACHE/$1"; shift; mkdir -p "$to"
    for p in "$@"; do cp "$D/$p" "$to/" || fr_die "no $D/$p to keep"; done
}
case "$G" in
    daemon) MAIN=(-p k2-daemon) ;;
    k5cli) MAIN=(-p k5-cli) ;;
    core) MAIN=(--workspace --exclude k2 --exclude k2-daemon --exclude k5-cli) ;;
    *) fr_die "FR_GROUP must be daemon, k5cli or core" ;;
esac
ARCH=main
if [ "$G" = core ]; then
    FEAT=(-p k2-export -p k2-deckrender -p k2-scenerender -p k2-root-proto -p k2-rest
          --features k2-export/test-hostile,k2-deckrender/test-hostile,k2-scenerender/test-hostile,k2-root-proto/test-signer,k2-rest/testkit)
    step archive-features cargo nextest archive --locked "${FEAT[@]}" --archive-file "$CACHE/features.tar.zst"
    ARCH="main features"
fi
step archive-main cargo nextest archive --locked "${MAIN[@]}" --archive-file "$CACHE/main.tar.zst"
step sib-ptyd cargo build --locked -p k2-ptyd --bins
keep sib k2-ptyd k2-ptyd-test-agent
if [ "$G" = daemon ]; then
    # The programs a daemon under test starts from beside itself, and what tests/cli runs.
    step bins-cli cargo build --locked -p k5-cli --bin k5-cli
    step bins-node cargo build --locked -p k2-node --bin k2-node
    step bins-approve cargo build --locked -p k2-approve
    step bins-daemon cargo build --locked -p k2-daemon --bins
    keep sib k5-cli k2-node k2-daemon
    keep bins/debug k2-ptyd k2-ptyd-test-agent k5-cli k2-node k2-approve k2-daemon
    # tests/cli's export script wants the test-hostile k2-export beside the daemon.
    step bins-export cargo build --locked -p k2-export --features test-hostile
    keep bins/debug k2-export
    step fakes-provider cargo build --locked -p k2-provider-fakes
    step fakes-daemon cargo build --locked -p k2-daemon --bin k2-daemon --features provider-fakes
    keep fakes/debug k2-ptyd k5-cli k2-provider-fakes k2-daemon
    # Put the plain daemon back in the slot, so the next build here starts from it.
    step bins-daemon-again cargo build --locked -p k2-daemon --bins
fi
echo "$ARCH" > "$CACHE/ARCHIVES"
{ echo "# $(git rev-parse HEAD)"; cat "$HOME/tree.now"; } > "$TREE"   # this build's tree, for the next build here
ls -la "$CACHE" | sed 's/^/FR LS /'
fr_say "SIZE $(du -sh "$CACHE" | cut -f1) target $(du -sh "$CARGO_TARGET_DIR" 2>/dev/null | cut -f1)"
date -u +%FT%TZ > "$CACHE/DONE"
fr_say "BUILD DONE $FR_BRAND $G after ${SECONDS}s"
