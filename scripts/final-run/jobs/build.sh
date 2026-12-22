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
# The cargo target is the node's warm slot, in a folder of its own per brand and
# group (the brand is compiled in; a group never shares objects or its tree file
# with another). Every job checks out at /work/src, so the paths compiled
# into the test binaries (env!("CARGO_MANIFEST_DIR")) hold in the jobs that
# run them.
CACHE="${K2_JOB_CACHE:-}"
[ -n "$CACHE" ] || fr_die "no --cache: the build has nowhere to stay"
fr_brand "${FR_BRAND:?}"
G="${FR_GROUP:?}"
case "$G" in daemon|k5cli|core) ;; *) fr_die "FR_GROUP must be daemon, k5cli or core" ;; esac
# The target is IN this build's cache (one cache per brand, group and replica), never the node's
# warm slot. Test binaries hold paths compiled in at build time (env!("CARGO_BIN_EXE_<name>"), the
# programs a test starts), and every later job of this build mounts the cache at the same path, so
# those paths name exactly these binaries. In a warm slot they named a folder that, in another
# job's slot, is missing or holds another build's programs (48 reds "No such file").
# The cache is never empty here (checked above), so the target can't fall back to /target.
export CARGO_TARGET_DIR="$CACHE/target"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS="${FR_BUILD_JOBS:-$FR_CPUS}"
# The build holds the cache alone (jobs that read it take a shared lock): a build never changes
# programs under a running test, and two builds never share one cache.
exec 9> "$CACHE/.lock" && flock -x -w 7200 9 || fr_die "the cache is held by another job"
# Cold: the whole cache goes. Warm (FR_WARM=1, a targeted run on an earlier build's cache): the
# target stays (the tree file below decides what cargo keeps); everything else goes.
if [ "${FR_WARM:-0}" = 1 ]; then
    find "$CACHE" -mindepth 1 -maxdepth 1 ! -name target ! -name .lock -exec rm -rf {} +
else
    find "$CACHE" -mindepth 1 -maxdepth 1 ! -name .lock -exec rm -rf {} +
fi
# Incremental builds (FR_WARM=1: only a targeted run asks, never a release final
# run). Cargo judges a workspace file by its mtime, and every job's checkout is
# new, so every file looks changed and the whole folder rebuilds. With
# FR_WARM=1 the folder's tree of its last finished build decides:
#   - the tree file's header must name this format, brand and group, else cold;
#   - a FILE whose index entry (mode, blob, stage; git ls-files -s -z, so no
#     path quoting) is the same as in that tree gets an old fixed mtime (cargo
#     keeps what it built from it); every other file keeps the checkout's
#     (rebuilt). Directories are never touched: they keep the checkout's mtime,
#     so a pure deletion inside a directory build.rs watches reruns it;
#   - any file that can't be set (an error, never hidden) stays new: rebuilt.
# The tree file is removed before anything compiles and written back (whole,
# then renamed) only after the build finished, so a build that stops half way
# leaves none and the next build in this folder rebuilds everything.
mkdir -p "$CARGO_TARGET_DIR"
TREE="$CARGO_TARGET_DIR/final-run-tree.txt"
HEAD_LINE="# final-run-tree v2 brand=$FR_BRAND group=$G commit=$(git rev-parse HEAD)"
git ls-files -s -z > "$HOME/tree.now" || fr_die "git ls-files"
if [ "${FR_WARM:-0}" = 1 ] && [ -s "$TREE" ]; then
    python3 - "$TREE" "$HOME/tree.now" "$FR_BRAND" "$G" <<'PY' || fr_say "WARM failed: building cold (every file new)"
import os, sys
tree_path, now_path, brand, group = sys.argv[1:5]
raw = open(tree_path, "rb").read()
head, _, body = raw.partition(b"\n")
want = f"# final-run-tree v2 brand={brand} group={group} commit=".encode()
if not head.startswith(want):
    print(f"FR WARM off: the folder's tree is for another format, brand or group ({head[:80].decode(errors='replace')}): building cold")
    sys.exit(0)
def entries(b):
    t = {}
    for e in b.split(b"\0"):
        if not e:
            continue
        meta, sep, path = e.partition(b"\t")
        if not sep:
            raise SystemExit(f"FR WARM bad tree entry {e[:80]!r}")
        t[path] = meta
    return t
old, now = entries(body), entries(open(now_path, "rb").read())
same = [p for p, m in now.items() if old.get(p) == m]
errors = 0
for p in same:
    try:
        os.utime(p, (946684800, 946684800), follow_symlinks=False)
    except OSError as e:
        errors += 1
        print(f"FR WARM could not set {p.decode(errors='replace')}: {e} (it stays new: rebuilt)")
print(f"FR WARM on: {len(same) - errors} unchanged files kept old; {len(now) - len(same)} new or changed, {len(set(old) - set(now))} gone since {head[len(want):].decode()[:12]}; {errors} errors")
PY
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
# Each archive is built as CI and the 0.47.7 final run test it: one cargo
# invocation per test set, so features unify only where they do there (a crate
# built with the whole workspace can get other crates' features, and its tests
# then run against another binary than its own suite does).
ARCH=""
arch() { # arch <name> <cargo args...>: one nextest archive
    local n="$1"; shift
    step "archive-$n" cargo nextest archive --locked "$@" --archive-file "$CACHE/$n.tar.zst"
    ARCH="$ARCH $n"
}
case "$G" in
    daemon) arch main -p k2-daemon ;;
    k5cli) arch main -p k5-cli ;;
    core)
        arch core -p k2-core
        # scripts/ci/checks.sh rust-test's default-feature batch, as it is there.
        CI_SET=(k2-client k2-brand k2-daemon-ctx k2-docs k2-sql k2-desktop k2-embed kessel-pty k2-ptyd kessel-grid kessel-wire
                k2-deskd-proto k2-deskd k2-release-keys k2-root-helper k2-node-proto k2-node k2-redact k2-app-engine k5-agent-proto k5-agent-link)
        arch ci $(printf -- '-p %s ' "${CI_SET[@]}")
        arch feat-hostile -p k2-export -p k2-deckrender -p k2-scenerender --features test-hostile
        arch feat-signer -p k2-root-proto --features test-signer
        arch feat-testkit -p k2-rest --features testkit
        # The pane, each crate on its own, against the fake agent its tests need (K5_AGENT_FAKE_BIN).
        step bins-agent-fake cargo build --locked -p k5-agent-fake
        keep sib k5-agent-fake
        PANE=(k5-agent-fake k5-agent-profiles k5-agent-acp k5-agent)
        for c in "${PANE[@]}"; do arch "pane-$c" -p "$c"; done
        # Every other crate of the workspace, each on its own (src-tauri, the daemon and k5-cli are other groups).
        cargo metadata --locked --no-deps --format-version 1 > "$HOME/meta.json" || fr_die "cargo metadata failed"
        OTHERS=$(python3 - "$HOME/meta.json" k2 k2-daemon k5-cli k2-core "${CI_SET[@]}" k2-export k2-deckrender k2-scenerender k2-root-proto k2-rest "${PANE[@]}" <<'PY'
import json, sys
m = json.load(open(sys.argv[1])); done = set(sys.argv[2:])
ws = set(m["workspace_members"])
for p in sorted(m["packages"], key=lambda p: p["name"]):
    if p["id"] in ws and p["name"] not in done:
        print(p["name"])
PY
)
        for c in $OTHERS; do arch "crate-$c" -p "$c"; done
        # Extra feature sets (feature-sets.tsv, sent as FR_FEATSETS_B64), each its own archive.
        printf '%s' "${FR_FEATSETS_B64:?}" | base64 -d > "$HOME/featsets.raw" || fr_die "FR_FEATSETS_B64 is not base64"
        { grep -vE '^#|^$' "$HOME/featsets.raw" || true; } > "$HOME/featsets.tsv"; [ -z "$(tail -c1 "$HOME/featsets.tsv")" ] || echo >> "$HOME/featsets.tsv"
        while IFS=$'\t' read -r crate name flags lanes; do
            [ "$flags" = - ] && flags=""
    case ",$lanes," in *,linux,*) ;; *) continue ;; esac
            if python3 -c 'import json,sys;m=json.load(open(sys.argv[1]));ws=set(m["workspace_members"]);sys.exit(0 if any(p["name"]==sys.argv[2] and p["id"] in ws for p in m["packages"]) else 1)' "$HOME/meta.json" "$crate"; then
                # shellcheck disable=SC2086
                arch "feat-$crate-$name" -p "$crate" $flags
            else
                fr_say "LEFTOUT $crate ($name): not a crate of this commit yet"
            fi
        done < "$HOME/featsets.tsv"
        ;;
esac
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
echo $ARCH > "$CACHE/ARCHIVES"
fr_say "ARCHIVES $ARCH"
if [ "${FR_WARM:-0}" = 1 ]; then
    # This build's tree, for the next build here: written whole, then renamed into place. A warm
    # cache keeps its whole target (tens of GB: a node whose share is smaller drops it).
    { echo "$HEAD_LINE"; cat "$HOME/tree.now"; } > "$TREE.tmp.$$" && mv -f "$TREE.tmp.$$" "$TREE"
else
    # A cold build keeps only what its readers need at the paths compiled into the tests: the
    # programs cargo put in target/debug/ (CARGO_BIN_EXE_<name> names them there) and an empty
    # target/tmp (CARGO_TARGET_TMPDIR). The test binaries are in the archives. The whole target
    # (37-75 GB) went over a shared node's disk share, and the node emptied the cache at once
    # (a 4 KB cache on the node that built it).
    mkdir -p "$CACHE/keep"
    find "$CARGO_TARGET_DIR/debug" -maxdepth 1 -type f -perm -u+x -exec mv {} "$CACHE/keep/" \; || fr_die "keep the programs"
    rm -rf "$CARGO_TARGET_DIR" && mkdir -p "$CARGO_TARGET_DIR/debug" "$CARGO_TARGET_DIR/tmp" && mv "$CACHE/keep/"* "$CARGO_TARGET_DIR/debug/" 2>/dev/null; rmdir "$CACHE/keep"
    fr_say "KEPT $(ls "$CARGO_TARGET_DIR/debug" | wc -l | tr -d ' ') programs in target/debug: $(ls "$CARGO_TARGET_DIR/debug" | tr '\n' ' ' | cut -c1-300)"
fi
ls -la "$CACHE" | sed 's/^/FR LS /'
fr_say "SIZE $(du -sh "$CACHE" | cut -f1) target $(du -sh "$CARGO_TARGET_DIR" 2>/dev/null | cut -f1)"
git rev-parse HEAD > "$CACHE/COMMIT"   # the jobs that read this cache check it is their commit's
echo "$FR_BRAND" > "$CACHE/BRAND"      # and their brand's
date -u +%FT%TZ > "$CACHE/DONE"
fr_say "BUILD DONE $FR_BRAND $G after ${SECONDS}s"
