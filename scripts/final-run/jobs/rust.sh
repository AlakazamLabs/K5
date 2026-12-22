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
#   oneproc: FR_BINARIES = binary ids ("k2-daemon k2-daemon::bin/k2-daemon"):
#            each test binary started ONCE with all its tests in that one
#            process (as cargo test runs it), then every red test alone,
#            twice. Out: oneproc-*.tsv and "FR ONEPROC" lines.
CACHE="${K2_JOB_CACHE:-}"
[ -n "$CACHE" ] && [ -f "$CACHE/DONE" ] || fr_die "no finished build in this node's cache (the job ran away from its build's node, or the build failed)"
fr_brand "${FR_BRAND:?}"
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_BUILD_JOBS=2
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
    for a in main features; do
        extract "$a"
        if [ -n "${FR_FILTER:-}" ] && [ ! -s "$FR_OUT/expected-$a.txt" ]; then
            fr_say "SUMMARY $a none: no test of this archive matches the filter"; continue
        fi
        cargo nextest list "${REUSE[@]}" ${PART[@]+"${PART[@]}"} --run-ignored only --message-format oneline \
            > "$FR_OUT/ignored-$a.txt" 2>/dev/null || : > "$FR_OUT/ignored-$a.txt"
        touch "$HOME/run-start"; t=$SECONDS
        cargo nextest run "${REUSE[@]}" --profile ci ${PART[@]+"${PART[@]}"} --test-threads "$FR_CPUS" \
            --no-tests=pass --status-level fail --final-status-level fail > "$HOME/run-$a.log" 2>&1
        rc=$?
        junit_of "$a" || fr_say "NO JUNIT $a"
        sum=$(grep -E '^ *Summary \[' "$HOME/run-$a.log" | tail -1 | sed -E 's/^ +//')
        fr_say "SUMMARY $a rc=$rc secs=$((SECONDS - t)) | ${sum:-no summary line}"
        grep -E '^ *(FAIL|TIMEOUT|SIGSEGV|SIGABRT|SIGKILL|LEAK|ABORT) \[' "$HOME/run-$a.log" | sed -E 's/^ +//' | sort -u | sed "s/^/FR RED $a | /" | head -200
        [ "$rc" = 0 ] || [ "$rc" = 100 ] || tail -40 "$HOME/run-$a.log"
        cp "$HOME/run-$a.log" "$FR_OUT/run-$a.log"
    done
    ;;
retry)
    printf '%s' "${FR_TESTS_B64:-}" | base64 -d > "$HOME/tests.tsv" || fr_die "FR_TESTS_B64 is not base64"
    : > "$FR_OUT/retry.tsv"
    for a in $(cut -f1 "$HOME/tests.tsv" | sort -u); do
        extract "$a"
        while IFS=$'\t' read -r arch id name; do
            [ "$arch" = "$a" ] || continue
            res=()
            for n in 1 2; do
                cargo nextest run "${REUSE[@]}" --profile ci -E "binary_id(=$id) & test(=$name)" --test-threads 1 \
                    --no-tests=fail > "$HOME/r.log" 2>&1 </dev/null && res+=(pass) || res+=(fail)
                [ "${res[-1]}" = fail ] && grep -E '^ *(FAIL|TIMEOUT|SIG|LEAK)|panicked' "$HOME/r.log" | head -6 | sed "s/^/FR RETRYLOG $n | /"
            done
            printf '%s\t%s\t%s\t%s\t%s\n' "$a" "$id" "$name" "${res[0]}" "${res[1]}" >> "$FR_OUT/retry.tsv"
            fr_say "RETRY $a | $id | $name | ${res[0]} ${res[1]}"
        done < "$HOME/tests.tsv"
    done
    ;;
oneproc)
    extract main
    python3 - "$X/main/target" > "$HOME/bins.tsv" <<'PY' || fr_die "read binaries metadata"
import json, os, sys
t = sys.argv[1]
b = json.load(open(t + "/nextest/binaries-metadata.json"))
m = json.load(open(t + "/nextest/cargo-metadata.json"))
pk = {p["id"]: p for p in m["packages"]}
old = b["rust-build-meta"]["target-directory"].rstrip("/")
for bid, x in b["rust-binaries"].items():
    p = pk[x["package-id"]]
    path = x["binary-path"]
    if path.startswith(old):
        path = t + path[len(old):]
    print("\t".join([bid, path, os.path.dirname(p["manifest_path"]), p["name"], p["version"]]))
PY
    for want in ${FR_BINARIES:?}; do
        line=$(awk -F'\t' -v w="$want" '$1==w' "$HOME/bins.tsv")
        [ -n "$line" ] || { fr_say "ONEPROC $want | MISSING from the archive"; continue; }
        IFS=$'\t' read -r bid path cwd pname pver <<< "$line"
        safe=$(printf '%s' "$bid" | tr -c 'A-Za-z0-9_.-' '_')
        t=$SECONDS
        ( cd "$cwd" && exec env CARGO="$(command -v cargo)" CARGO_MANIFEST_DIR="$cwd" CARGO_PKG_NAME="$pname" \
            CARGO_PKG_VERSION="$pver" CARGO_CRATE_NAME="${pname//-/_}" \
            timeout -k 30 "${FR_ONEPROC_LIMIT:-6000}" "$path" --test-threads "$FR_CPUS" ) > "$HOME/one.log" 2>&1 </dev/null
        rc=$?
        sed -nE 's/^test (.+) \.\.\. (ok|FAILED|ignored.*)$/\1\t\2/p' "$HOME/one.log" | sed -E 's/\tignored.*/\tignored/' > "$FR_OUT/oneproc-$safe.tsv"
        res=$(grep -E '^test result:' "$HOME/one.log" | tail -1)
        fr_say "ONEPROC $bid | rc=$rc secs=$((SECONDS - t)) | ${res:-no result line (killed at the limit, or crashed)}"
        [ -n "$res" ] || tail -20 "$HOME/one.log"
        awk -F'\t' '$2=="FAILED"{print $1}' "$FR_OUT/oneproc-$safe.tsv" | while IFS= read -r name; do
            r=()
            for n in 1 2; do
                ( cd "$cwd" && exec env CARGO="$(command -v cargo)" CARGO_MANIFEST_DIR="$cwd" CARGO_PKG_NAME="$pname" \
                    CARGO_PKG_VERSION="$pver" CARGO_CRATE_NAME="${pname//-/_}" \
                    timeout -k 10 900 "$path" --exact "$name" --test-threads 1 ) > "$HOME/a.log" 2>&1 </dev/null
                grep -qE '^test result: ok\. 1 passed' "$HOME/a.log" && r+=(pass) || r+=(fail)
            done
            fr_say "ONEPROC-ALONE $bid | $name | ${r[0]} ${r[1]}"
            grep -A8 -E "^---- $name stdout ----" "$HOME/one.log" | head -10 | cut -c1-240 | sed 's/^/FR ONEPROC-WHY | /'
        done
    done
    ;;
*) fr_die "FR_MODE must be shard, retry or oneproc" ;;
esac
fr_say "JOB DONE $FR_MODE after ${SECONDS}s"
