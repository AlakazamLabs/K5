# final-run Rust job: runs tests from the archives build.sh left in this
# node's --cache (the job is sent with --cache-required, so it lands there).
#
# env FR_BRAND=k2|k5, FR_MODE=shard|retry|oneproc
#   shard:   FR_PART=I/N  every test of both archives in nextest's
#            hash:I/N partition, one process per test (profile ci); or
#            FR_FILTER=<nextest filterset> (a targeted run): only the tests it
#            names, from whichever archive has them.
#            Out: expected-<a>.txt (what nextest lists for this partition),
#            ignored-<a>.txt, junit-<a>.xml, "FR SUMMARY" lines.
#   retry:   FR_TESTS_B64 = base64 of lines "<archive>\t<binary-id>\t<test>":
#            each test alone (one test thread), twice. Out: "FR RETRY" lines
#            and retry.tsv.
#   oneproc: FR_BINARIES = binary ids or patterns ("k2-daemon k2-daemon::bin/*"):
#            each test binary started ONCE with all its tests in that one
#            process (as cargo test runs it), then every red test alone,
#            twice. Out: oneproc-*.tsv and "FR ONEPROC" lines.
CACHE="${K2_JOB_CACHE:-}"
# The shared lock first (the build holds it alone while it writes; wait up to 2 h), then the checks,
# so what is checked is what stays there while this job reads it.
[ -n "$CACHE" ] || fr_die "no finished build in this node's cache (no cache)"
[ -f "$CACHE/.lock" ] || fr_die "no finished build in this node's cache: it is empty ($(du -sh "$CACHE" 2>/dev/null | cut -f1)) (dropped by the node, e.g. over its disk share, or the job ran away from its build's node)"
exec 9< "$CACHE/.lock" && flock -s -w 7200 9 || fr_die "the cache's build still holds it after 2 h"
[ -f "$CACHE/DONE" ] || fr_die "no finished build in this node's cache (the build failed or is unfinished)"
[ "$(cat "$CACHE/COMMIT" 2>/dev/null)" = "$(git rev-parse HEAD)" ] || fr_die "the cache holds a build of $(cat "$CACHE/COMMIT" 2>/dev/null || echo 'no recorded commit'), not of this job's commit"
[ "$(cat "$CACHE/BRAND" 2>/dev/null)" = "${FR_BRAND:-}" ] || fr_die "the cache holds a build of brand $(cat "$CACHE/BRAND" 2>/dev/null || echo '(none recorded)'), not ${FR_BRAND:-}"
fr_brand "${FR_BRAND:?}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=2
# The pane's tests run the fake agent the build kept (as scripts/ci/checks.sh does).
[ -x "$CACHE/sib/k5-agent-fake" ] && export K5_AGENT_FAKE_BIN="$CACHE/sib/k5-agent-fake"
X="${TMPDIR:-/tmp}/fr-x"
PART=()
[ -n "${FR_PART:-}" ] && PART=(--partition "hash:$FR_PART")
[ -n "${FR_FILTER:-}" ] && PART=(-E "$FR_FILTER")

# extract <archive>: lays it out in $X/<archive> and sets REUSE to the
# nextest options that run from there without extracting again.
extract() {
    local a="$1" d="$X/$1" t=$SECONDS
    rm -rf "$d"; mkdir -p "$d"
    cargo nextest list --archive-file "$CACHE/$a.tar.zst" --workspace-remap "$FR_ROOT" --extract-to "$d" \
        ${PART[@]+"${PART[@]}"} --message-format oneline > "$FR_OUT/expected-$a.txt" 2> "$HOME/extract-$a.log" \
        || { tail -30 "$HOME/extract-$a.log"; fr_die "extract $a failed"; }
    local meta="$d/target/nextest"
    [ -f "$meta/binaries-metadata.json" ] && [ -f "$meta/cargo-metadata.json" ] \
        || { find "$d" -maxdepth 3 | head -20; fr_die "extract $a: no nextest metadata under $meta"; }
    # The paths compiled into the tests must be this cache's (see build.sh): else they name programs
    # this job can't see, or another build's.
    python3 -c 'import json,sys;t=json.load(open(sys.argv[1]))["rust-build-meta"]["target-directory"].rstrip("/");sys.exit(0 if t==sys.argv[2] else f"the archive was built in {t}, not in this cache ({sys.argv[2]})")' \
        "$meta/binaries-metadata.json" "$CACHE/target" || fr_die "extract $a: built outside this cache"
    REUSE=(--binaries-metadata "$meta/binaries-metadata.json" --cargo-metadata "$meta/cargo-metadata.json"
           --target-dir-remap "$d/target" --workspace-remap "$FR_ROOT")
    # The programs a daemon under test starts from beside itself.
    [ -d "$d/target/debug" ] && cp -n "$CACHE"/sib/* "$d/target/debug/" 2>/dev/null
    fr_say "EXTRACT $a $(wc -l < "$FR_OUT/expected-$a.txt") listed, $((SECONDS - t))s, $(du -sh "$d" | cut -f1)"
}

junit_of() { # copy the newest junit.xml nextest wrote for this run
    local f
    f=$(find "$X/$1" "$FR_ROOT/target" -name junit.xml -newer "$HOME/run-start" 2>/dev/null | head -1)
    [ -n "$f" ] && cp "$f" "$FR_OUT/junit-$1.xml"
}

case "${FR_MODE:?}" in
shard)
    ARCHIVES=$(cat "$CACHE/ARCHIVES" 2>/dev/null) || fr_die "the build left no ARCHIVES list"
    fr_say "ARCHIVES $ARCHIVES"
    for a in $ARCHIVES; do
        extract "$a"
        # None of this archive's tests in this partition (a small archive) or the filter: nothing to
        # run, said once; the counter checks every archive has tests across all its shards.
        if [ ! -s "$FR_OUT/expected-$a.txt" ]; then
            fr_say "SUMMARY $a none: no test of this archive in this ${FR_FILTER:+filter}${FR_FILTER:-partition}"; continue
        fi
        cargo nextest list "${REUSE[@]}" ${PART[@]+"${PART[@]}"} --run-ignored only --message-format oneline \
            > "$FR_OUT/ignored-$a.txt" 2>/dev/null || : > "$FR_OUT/ignored-$a.txt"
        touch "$HOME/run-start"; t=$SECONDS
        cargo nextest run "${REUSE[@]}" --profile ci ${PART[@]+"${PART[@]}"} --test-threads "$FR_CPUS" \
            --no-tests=pass --status-level pass --final-status-level fail > "$HOME/run-$a.log" 2>&1
        rc=$?
        [ "$rc" = 0 ] || fr_red
        junit_of "$a" || { fr_say "NO JUNIT $a"; fr_red; }
        sum=$(grep -E '^ *Summary \[' "$HOME/run-$a.log" | tail -1 | sed -E 's/^ +//')
        fr_say "SUMMARY $a rc=$rc secs=$((SECONDS - t)) | ${sum:-no summary line}"
        grep -E '^ *(FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGKILL|LEAK|ABORT) \[' "$HOME/run-$a.log" | sed -E 's/^ +//' | sort -u | sed "s/^/FR RED $a | /" | head -200
        [ "$rc" = 0 ] || [ "$rc" = 100 ] || tail -40 "$HOME/run-$a.log"
        cp "$HOME/run-$a.log" "$FR_OUT/run-$a.log"
    done
    ;;
retry)
    # Judged by nextest's own count ("1 test run: 1 passed"), never by an exit code.
    printf '%s' "${FR_TESTS_B64:-}" | base64 -d > "$HOME/tests.tsv" || fr_die "FR_TESTS_B64 is not base64"
    : > "$FR_OUT/retry.tsv"
    for a in $(cut -f1 "$HOME/tests.tsv" | sort -u); do
        extract "$a"
        while IFS=$'\t' read -r arch id name; do
            [ "$arch" = "$a" ] || continue
            res=()
            for n in 1 2; do
                cargo nextest run "${REUSE[@]}" --profile ci -E "binary_id(=$id) & test(=$name)" --test-threads 1 \
                    --no-tests=fail --status-level pass > "$HOME/r.log" 2>&1 </dev/null
                sum=$(grep -E '^ *Summary \[' "$HOME/r.log" | tail -1)
                if printf '%s' "$sum" | grep -qE ' 1 tests? run: 1 passed'; then res+=(pass)
                elif printf '%s' "$sum" | grep -qE ' 1 tests? run: '; then res+=(fail)
                else res+=(none); fi   # the test wasn't found or didn't run: not a result
                [ "${res[-1]}" = pass ] || grep -E '^ *(FAIL|TIMEOUT|SIG|LEAK)|panicked|Summary' "$HOME/r.log" | head -6 | sed "s/^/FR RETRYLOG $n | /"
            done
            [ "${res[0]} ${res[1]}" = "pass pass" ] || fr_red
            printf '%s\t%s\t%s\t%s\t%s\n' "$a" "$id" "$name" "${res[0]}" "${res[1]}" >> "$FR_OUT/retry.tsv"
            fr_say "RETRY $a | $id | $name | ${res[0]} ${res[1]}"
        done < "$HOME/tests.tsv"
    done
    ;;
oneproc)
    # FR_BINARIES: binary ids or bash patterns (k2-daemon::it_*); FR_EXCLUDE the
    # same, taken out. Every binary chosen says "FR ONEPROC-WANT" first, and the
    # counter fails the job unless each one then reports a result line and as
    # many tests as nextest lists for it.
    ARCHIVES=$(cat "$CACHE/ARCHIVES" 2>/dev/null) || fr_die "the build left no ARCHIVES list"
    : > "$HOME/bins.tsv"; : > "$HOME/expected.txt"
    for a in $ARCHIVES; do
        extract "$a"
        cat "$FR_OUT/expected-$a.txt" >> "$HOME/expected.txt"
        python3 - "$X/$a/target" >> "$HOME/bins.tsv" <<'PY' || fr_die "read binaries metadata of $a"
import json, os, sys
t = sys.argv[1]
b = json.load(open(t + "/nextest/binaries-metadata.json"))
m = json.load(open(t + "/nextest/cargo-metadata.json"))
pk = {p["id"]: p for p in m["packages"]}
old = b["rust-build-meta"]["target-directory"].rstrip("/")
for bid, x in sorted(b["rust-binaries"].items()):
    p = pk[x["package-id"]]
    path = x["binary-path"]
    if path.startswith(old):
        path = t + path[len(old):]
    # Every job checks out at the same folder, so the build's manifest paths hold here.
    print("\t".join([bid, path, os.path.dirname(p["manifest_path"]), p["name"], p["version"], os.path.basename(os.path.dirname(t))]))
PY
    done
    # A binary in several archives (a crate's extra feature sets) runs once, from its first archive
    # (the crate's own); its count is that archive's.
    awk -F'\t' '!seen[$1]++' "$HOME/bins.tsv" > "$HOME/bins1.tsv" && mv "$HOME/bins1.tsv" "$HOME/bins.tsv"
    CHOSEN=()
    set -f   # FR_BINARIES holds patterns: never expand them against the files here
    while IFS=$'\t' read -r bid _; do
        keep=0
        for w in ${FR_BINARIES:?}; do [[ "$bid" == $w ]] && keep=1; done
        for w in ${FR_EXCLUDE:-}; do [[ "$bid" == $w ]] && keep=0; done
        [ "$keep" = 1 ] && CHOSEN+=("$bid")
    done < "$HOME/bins.tsv"
    set +f
    [ ${#CHOSEN[@]} -gt 0 ] || fr_die "FR_BINARIES ($FR_BINARIES) names no binary of the archive"
    for bid in "${CHOSEN[@]}"; do
        arch=$(awk -F'\t' -v w="$bid" '$1==w {print $6}' "$HOME/bins.tsv")
        fr_say "ONEPROC-WANT $bid | $(awk -v b="$bid" '$1==b' "$FR_OUT/expected-$arch.txt" | wc -l | tr -d ' ')"
    done
    BUDGET="${FR_ONEPROC_BUDGET:-6000}"   # the job's whole time for runs, under its 2 h grant
    for bid in "${CHOSEN[@]}"; do
        IFS=$'\t' read -r _ path cwd pname pver _ <<< "$(awk -F'\t' -v w="$bid" '$1==w' "$HOME/bins.tsv" | head -1)"
        rm -f "$HOME/one.results"
        safe=$(printf '%s' "$bid" | tr -c 'A-Za-z0-9_.-' '_')
        left=$((BUDGET - SECONDS))
        if [ "$left" -lt 120 ]; then fr_say "ONEPROC $bid | NOT RUN: the job's time budget is spent"; fr_red; continue; fi
        lim="${FR_ONEPROC_LIMIT:-3600}"; [ "$lim" -gt "$left" ] && lim=$left
        t=$SECONDS
        ( cd "$cwd" && exec env CARGO="$(command -v cargo)" CARGO_MANIFEST_DIR="$cwd" CARGO_PKG_NAME="$pname" \
            CARGO_PKG_VERSION="$pver" CARGO_CRATE_NAME="${pname//-/_}" \
            timeout -k 30 "$lim" "$path" --test-threads "$FR_CPUS" --logfile "$HOME/one.results" ) > "$HOME/one.log" 2>&1 </dev/null
        rc=$?
        [ "$rc" = 0 ] || fr_red
        # libtest's own result file (--logfile: "ok <name>", "failed <name>", "ignored <name>"), never
        # the console, where a test's own output can run into the result lines.
        # A record: "ok <name>", "failed <name>", "failed: <message> <name>", "failed (time limit
        # exceeded) <name>", "ignored <name>", "ignored: <reason> <name>"; the name is the last word
        # (a test name has no spaces), a message may run over several lines.
        python3 - "$HOME/one.results" > "$FR_OUT/oneproc-$safe.tsv" <<'PY' || : > "$FR_OUT/oneproc-$safe.tsv"
import os, re, sys
p = sys.argv[1]
recs = []
for line in (open(p, errors="replace").read().split("\n") if os.path.exists(p) else []):
    m = re.match(r"^(ok|failed|ignored|bench)\b", line)
    if m:
        recs.append([m.group(1), line])
    elif recs and line:
        recs[-1][1] = line        # a message's continuation: the name ends the record's last line
st = {"ok": "ok", "failed": "FAILED", "ignored": "ignored", "bench": "ok"}
for kind, last in recs:
    name = last.split()[-1] if last.split() else ""
    print(f"{name}\t{st[kind]}")
PY
        rm -f "$HOME/one.results"
        res=$(grep -E '^test result:' "$HOME/one.log" | tail -1)
        ran=$(awk -F'\t' '$2=="ok"||$2=="FAILED"' "$FR_OUT/oneproc-$safe.tsv" | wc -l | tr -d ' ')
        fr_say "ONEPROC $bid | rc=$rc secs=$((SECONDS - t)) ran=$ran | ${res:-no result line (killed at the limit, or crashed)}"
        [ -n "$res" ] || tail -20 "$HOME/one.log" | cut -c1-240
        awk -F'\t' '$2=="FAILED"{print $1}' "$FR_OUT/oneproc-$safe.tsv" | while IFS= read -r name; do
            r=()
            for n in 1 2; do
                ( cd "$cwd" && exec env CARGO="$(command -v cargo)" CARGO_MANIFEST_DIR="$cwd" CARGO_PKG_NAME="$pname" \
                    CARGO_PKG_VERSION="$pver" CARGO_CRATE_NAME="${pname//-/_}" \
                    timeout -k 10 900 "$path" --exact "$name" --test-threads 1 ) > "$HOME/a.log" 2>&1 </dev/null
                if grep -qE '^test result: ok\. 1 passed' "$HOME/a.log"; then r+=(pass)
                elif grep -qE '^test result: FAILED\. 0 passed; 1 failed' "$HOME/a.log"; then r+=(fail)
                else r+=(none); fi
            done
            fr_say "ONEPROC-ALONE $bid | $name | ${r[0]} ${r[1]}"
            grep -A8 -E "^---- $name stdout ----" "$HOME/one.log" | head -10 | cut -c1-240 | sed 's/^/FR ONEPROC-WHY | /'
        done
    done
    ;;
*) fr_die "FR_MODE must be shard, retry or oneproc" ;;
esac
fr_say "JOB DONE $FR_MODE after ${SECONDS}s (exit $FR_RC)"
exit "$FR_RC"
